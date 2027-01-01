//! Notes heard as they are played, through the public API.
use brotools_engine::{
    MediaPool, Result, Session, Strips, Track,
    midi::{Event, MidiTrack, Patch, Wave},
    plugins::{Insert, spec},
};
use std::sync::Arc;

type Frame = [f32; 2];
const RATE: u32 = 48_000;
/// A block, which is ten ticks at 120 BPM and 480 ticks.
const BLOCK: usize = 500;

fn event(tick: u64, bytes: &[u8]) -> Event {
    Event {
        tick,
        status: bytes[0],
        meta: None,
        data: bytes[1..].to_vec(),
        was: None,
    }
}
fn session(inserts: Vec<Insert>, events: &[(u64, &[u8])]) -> Session {
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.inserts = inserts;
    let mut midi = MidiTrack::empty(480, "Keys");
    let all = Arc::make_mut(&mut midi.events);
    let mut end = all.pop().unwrap();
    all.extend(events.iter().map(|(t, b)| event(*t, b)));
    end.tick = events.last().map_or(0, |e| e.0);
    all.push(end);
    // Lets go within a block, and never decays.
    midi.patch = Patch {
        wave: Wave::Saw,
        attack_ms: 2,
        release_ms: 5,
        ..Patch::default()
    };
    keys.midi = Some(midi);
    Session {
        version: 1,
        sample_rate: RATE,
        locations: vec![],
        minimum_frames: Some(100 * BLOCK as u64),
        tracks: vec![keys],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        song: None,
        split_stereo: false,
        bar_offset: 0,
    }
}
struct Live {
    _dir: tempfile::TempDir,
    strips: Strips,
}
impl Live {
    fn new(doc: &Session) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let heard = (0..doc.tracks.len()).collect();
        let bare = doc.stripped(&heard).0;
        let path = dir.path().join("mix.json");
        let mut strips = bare.live_strips(&path, &mut MediaPool::default(), &heard, BLOCK)?;
        strips.start(|_| true);
        Ok(Self { _dir: dir, strips })
    }
    fn play(&mut self, bytes: [u8; 3]) {
        self.strips.play(0, 0, bytes);
    }
    fn blocks(&mut self, count: usize) -> Vec<Frame> {
        let mut out = vec![[0.; 2]; count * BLOCK];
        for out in out.chunks_mut(BLOCK) {
            let mut buses = [[0.; 2]; BLOCK];
            self.strips
                .render(out, &mut buses, None, |_| true, |_, _, _| {});
        }
        out
    }
    /// How loud the next blocks are, once what was let go has faded.
    fn level(&mut self) -> f32 {
        self.blocks(20);
        let out = self.blocks(300);
        let power = out.iter().flatten().map(|x| x * x).sum::<f32>();
        (power / out.len() as f32).sqrt()
    }
}
fn peak(out: &[Frame]) -> f32 {
    out.iter().flatten().fold(0., |m, x| x.abs().max(m))
}
#[test]
fn live_drum_patterns_repeat_until_their_own_key_is_released() -> Result<()> {
    let mut drums = Insert::new("drums");
    let steps = drums.sequence.get_or_insert_with(Default::default);
    steps.on = true;
    steps.swing = 100;
    steps.set(1, 0, 1, 120);
    let mut live = Live::new(&session(vec![drums], &[]))?;
    live.play([0x90, 61, 90]);
    live.play([0x90, 60, 90]);
    live.play([0x80, 60, 0]);
    assert_eq!(peak(&live.blocks(16)), 0.);
    assert!(peak(&live.blocks(1)) > 0.001);
    live.blocks(191);
    assert!(peak(&live.blocks(1)) > 0.001);
    live.play([0x80, 61, 0]);
    live.blocks(191);
    assert!(peak(&live.blocks(1)) < 0.0001);
    live.play([0x90, 36, 100]);
    assert!(peak(&live.blocks(1)) > 0.001);
    Ok(())
}
fn timeline(doc: &Session, blocks: usize) -> Result<Vec<Frame>> {
    let dir = tempfile::tempdir()?;
    let mut player = doc.prepare(&dir.path().join("mix.json"))?;
    let mut out = vec![[0.; 2]; blocks * BLOCK];
    player.play();
    out.chunks_mut(BLOCK).for_each(|out| player.render(out));
    Ok(out)
}
fn furthest(a: &[Frame], b: &[Frame]) -> f32 {
    let pairs = a.iter().flatten().zip(b.iter().flatten());
    pairs.map(|(a, b)| (a - b).abs()).fold(0., f32::max)
}
fn with(plugin: &str, values: &[(&str, f32)]) -> Insert {
    let mut insert = Insert::new(plugin);
    for (id, value) in values {
        let p = spec(plugin).unwrap().params.iter().find(|p| p.id == *id);
        insert.set(p.unwrap(), *value);
    }
    insert
}

#[test]
fn a_note_sounds_as_it_does_on_the_timeline() -> Result<()> {
    // Its release comes within the note there, and behind the key here.
    let own = 240;
    for (inserts, late) in [
        (vec![], own),
        (vec![Insert::new("layers")], 0),
        (vec![Insert::new("solo")], 0),
        (vec![with("notestack", &[]), Insert::new("layers")], 0),
        (
            vec![
                with("velocitycontrol", &[]),
                with("pitchcontrol", &[]),
                Insert::new("grand"),
            ],
            0,
        ),
    ] {
        let name = inserts.iter().map(|i| i.plugin.clone()).collect::<Vec<_>>();
        let events: [(u64, &[u8]); 4] = [
            (100, &[0x90, 60, 100]),
            (200, &[0x90, 67, 50]),
            (300, &[0x80, 60, 0]),
            (400, &[0x80, 67, 0]),
        ];
        let mut doc = session(inserts, &events);
        if late > 0 {
            // Frames are not ticks, so the ends are put where they are heard.
            let midi = doc.tracks[0].midi.as_mut().unwrap();
            midi.patch.release_ms = 10;
            for e in Arc::make_mut(&mut midi.events).iter_mut() {
                e.tick += if e.tick >= 300 { 10 } else { 0 };
            }
        }
        let written = timeline(&doc, 60)?;
        let mut live = Live::new(&doc)?;
        let mut heard = vec![];
        for block in 0..60 {
            for (_, bytes) in events.iter().filter(|e| e.0 == block * 10) {
                live.play(bytes[..].try_into().unwrap());
            }
            heard.extend(live.blocks(1));
        }
        assert!(peak(&written) > 0.01, "{name:?} is silent");
        // The own sound lets go over 480 frames of the 500 in ten ticks.
        let (from, to) = if late > 0 {
            (0, 300 * 50)
        } else {
            (0, 60 * BLOCK)
        };
        let off = furthest(&written[from..to], &heard[from..to]);
        assert!(off < 1e-4, "{name:?} differs by {off}");
        assert!(peak(&heard[59 * BLOCK..]) <= peak(&heard));
    }
    Ok(())
}
#[test]
fn pedals_hold_what_was_let_go() -> Result<()> {
    for inserts in [vec![], vec![Insert::new("organ")]] {
        let mut live = Live::new(&session(inserts, &[]))?;
        live.play([0xb0, 64, 127]);
        live.play([0x90, 60, 100]);
        live.play([0x80, 60, 0]);
        assert!(live.level() > 0.01);
        // Another keyboard holds its own pedal on the same channel.
        live.strips.play(0, 1, [0xb0, 64, 100]);
        live.play([0xb0, 64, 0]);
        assert!(live.level() > 0.01);
        // Another channel is not concerned.
        live.play([0xb1, 64, 0]);
        assert!(live.level() > 0.01);
        live.strips.leave(0, 1);
        assert!(live.level() < 1e-4);
    }
    Ok(())
}
#[test]
fn a_keyboard_that_goes_ends_only_its_own_notes() -> Result<()> {
    for inserts in [vec![], vec![Insert::new("organ")]] {
        let mut live = Live::new(&session(inserts, &[]))?;
        live.strips.play(0, 1, [0x90, 60, 100]);
        let one = live.level();
        live.strips.play(0, 2, [0x90, 67, 100]);
        assert!(live.level() > one * 1.1);
        live.strips.leave(0, 2);
        assert!((live.level() - one).abs() < one * 0.1);
        // A release from elsewhere does not end it either.
        live.strips.play(0, 2, [0x80, 60, 0]);
        assert!(live.level() > one * 0.9);
        live.strips.leave(0, 1);
        assert!(live.level() < 1e-4);
    }
    Ok(())
}
#[test]
fn hushing_a_track_leaves_the_others() -> Result<()> {
    for plugin in [None, Some("organ")] {
        let inserts = || plugin.map(Insert::new).into_iter().collect::<Vec<_>>();
        let mut doc = session(inserts(), &[]);
        let mut other = session(inserts(), &[]).tracks.remove(0);
        other.name = "Other".into();
        doc.tracks.push(other);
        let mut live = Live::new(&doc)?;
        for track in 0..2 {
            live.strips.play(track, 0, [0xb0, 64, 127]);
            live.strips
                .play(track, 0, [0x90, 60 + track as u8 * 7, 100]);
        }
        let both = live.level();
        live.strips.hush(|track| track == 1);
        let one = live.level();
        assert!(one > 0.01 && one < both * 0.9, "{one} of {both}");
        // The pedal is forgotten too.
        live.play([0x90, 64, 100]);
        live.play([0x80, 64, 0]);
        assert!((live.level() - one).abs() < one * 0.1);
        live.strips.hush(|_| false);
        assert!(live.level() < 1e-4);
    }
    Ok(())
}
#[test]
fn all_notes_off_waits_for_the_pedal() -> Result<()> {
    let mut live = Live::new(&session(vec![Insert::new("organ")], &[]))?;
    live.play([0x90, 60, 100]);
    live.play([0xb0, 123, 0]);
    assert!(live.level() < 1e-4);
    live.play([0xb0, 64, 127]);
    live.play([0x90, 60, 100]);
    live.play([0xb0, 123, 0]);
    assert!(live.level() > 0.01);
    live.play([0xb0, 121, 0]);
    assert!(live.level() < 1e-4);
    live.play([0xb0, 64, 127]);
    live.play([0x90, 60, 100]);
    live.play([0xb0, 120, 0]);
    assert!(live.level() < 1e-4);
    Ok(())
}
/// They mean that all notes are off, as they do in a take.
#[test]
fn a_change_of_mode_ends_the_notes_of_its_channel() -> Result<()> {
    for mode in 124..=127 {
        let mut live = Live::new(&session(vec![Insert::new("organ")], &[]))?;
        live.play([0x90, 60, 100]);
        // Neither another keyboard nor another channel ends it.
        live.strips.play(0, 1, [0xb0, mode, 1]);
        live.play([0xb1, mode, 1]);
        assert!(live.level() > 0.01, "{mode}");
        live.play([0xb0, mode, 1]);
        assert!(live.level() < 1e-4, "{mode}");
        live.play([0xb0, 64, 127]);
        live.play([0x90, 60, 100]);
        live.play([0xb0, mode, 1]);
        assert!(live.level() > 0.01, "{mode}");
        live.play([0xb0, 64, 0]);
        assert!(live.level() < 1e-4, "{mode}");
    }
    Ok(())
}
#[test]
fn wheels_of_a_keyboard_that_goes_no_longer_count() -> Result<()> {
    type Played = (u16, [u8; 3]);
    let bend = |port, to| (port, [0xe0, 0, to]);
    let wheel = |port, to| (port, [0xb0, 1, to]);
    // What is played, and what is left of it once keyboard 1 has gone or has
    // sent back all its controllers.
    let cases: [(&[Played], &[Played]); 4] = [
        (&[bend(1, 127), wheel(1, 127)], &[]),
        (&[bend(2, 90), bend(1, 127)], &[bend(2, 90)]),
        (&[wheel(2, 60), wheel(1, 127)], &[wheel(2, 60)]),
        (&[bend(1, 127), bend(2, 90)], &[bend(2, 90)]),
    ];
    for (played, left) in cases {
        let mut heard = vec![];
        for (all, goes) in [(left, None), (played, Some(false)), (played, Some(true))] {
            let mut live = Live::new(&session(vec![Insert::new("layers")], &[]))?;
            for (port, bytes) in all {
                live.strips.play(0, *port, *bytes);
            }
            match goes {
                Some(true) => _ = live.strips.leave(0, 1),
                Some(false) => _ = live.strips.play(0, 1, [0xb0, 121, 0]),
                None => {}
            }
            live.strips.play(0, 2, [0x90, 60, 100]);
            heard.push(live.blocks(40));
        }
        assert!(peak(&heard[0]) > 0.01);
        assert_eq!(furthest(&heard[0], &heard[1]), 0., "{played:?} reset");
        assert_eq!(furthest(&heard[0], &heard[2]), 0., "{played:?} gone");
        let mut live = Live::new(&session(vec![Insert::new("layers")], &[]))?;
        live.strips.play(0, 1, [0xe0, 0, 127]);
        live.strips.play(0, 2, [0x90, 60, 100]);
        assert!(furthest(&heard[0], &live.blocks(40)) > 0.01);
    }
    Ok(())
}
