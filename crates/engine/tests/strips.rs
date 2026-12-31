//! Live strips that others go on from, through the public API.
use brotools_engine::{
    MediaPool, Result, Send, Session, Strips, Track,
    midi::{MidiTrack, Patch, Wave},
    plugins::{Insert, spec},
};
use std::collections::BTreeSet;

type Frame = [f32; 2];
const RATE: u32 = 48_000;
const BLOCK: usize = 100;
/// The tracks of `band`, and its bus.
const HELD: usize = 0;
const OTHER: usize = 1;
const BUS: usize = 2;

fn keys(name: &str, wave: Wave) -> Track {
    let mut track = Track::auxiliary(name.into());
    track.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, name);
    midi.patch = Patch {
        wave,
        attack_ms: 2,
        release_ms: 5,
        ..Patch::default()
    };
    track.midi = Some(midi);
    track
}
/// Two instruments and a bus.
fn band() -> Session {
    Session {
        version: 1,
        sample_rate: RATE,
        locations: vec![],
        minimum_frames: Some(48_000),
        tracks: vec![
            keys("Held", Wave::Sine),
            keys("Other", Wave::Saw),
            Track::auxiliary("Bus".into()),
        ],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        container: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        outputs: vec![],
        loose: vec![],
        video: None,
    }
}
fn with(plugin: &str, values: &[(&str, f32)]) -> Insert {
    let mut insert = Insert::new(plugin);
    for (id, value) in values {
        let p = spec(plugin).unwrap().params.iter().find(|p| p.id == *id);
        insert.set(p.unwrap(), *value);
    }
    insert
}
fn sent(bus: &str) -> Send {
    Send {
        bus: bus.into(),
        gain: 0.5,
        pre_fader: false,
        ..Default::default()
    }
}
fn peak(out: &[Frame]) -> f32 {
    out.iter().flatten().fold(0., |m, x| x.abs().max(m))
}
/// The furthest that one sample is from the last.
fn jump(out: &[Frame]) -> f32 {
    let pairs = out.windows(2);
    pairs.fold(0., |m, w| (w[1][0] - w[0][0]).abs().max(m))
}
/// Changes over from one set of strips to the next, as an output does.
struct Live {
    strips: Strips,
    made: (Session, BTreeSet<usize>),
    set: u64,
    out: Vec<Frame>,
    /// Others whose sound goes into the key inputs, as that of a player does.
    player: Option<Box<Live>>,
}
impl Live {
    fn new(doc: &Session, heard: &[usize]) -> Result<Self> {
        let (mut strips, made) = Self::make(doc, heard)?;
        strips.start(|_| true);
        let out = vec![];
        Ok(Self {
            strips,
            made,
            set: 1,
            out,
            player: None,
        })
    }
    fn make(doc: &Session, heard: &[usize]) -> Result<(Strips, (Session, BTreeSet<usize>))> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.json");
        let heard = heard.iter().copied().collect();
        let made = doc.stripped(&heard);
        let strips = made
            .0
            .live_strips(&path, &mut MediaPool::default(), &heard, BLOCK)?;
        Ok((strips, made))
    }
    fn blocks(&mut self, count: usize) {
        for _ in 0..count {
            let (mut out, mut buses) = ([[0.; 2]; BLOCK], [[0.; 2]; BLOCK]);
            let keys = self.player.as_mut().map(|p| {
                p.blocks(1);
                &p.strips.feed
            });
            self.strips
                .render(&mut out, &mut buses, keys, |_| true, |_, _, _| {});
            let both = out.iter().zip(&buses);
            self.out
                .extend(both.map(|(a, b)| [a[0] + b[0], a[1] + b[1]]));
        }
    }
    /// The strips that are to follow, and what goes on there.
    fn next(&self, doc: &Session, heard: &[usize]) -> Result<(Self, BTreeSet<usize>)> {
        let (mut strips, made) = Self::make(doc, heard)?;
        let mut same = self.made.0.same_strips(&made.0);
        same.retain(|i| self.made.1.contains(i) && made.1.contains(i));
        let kept = strips.keep(&same, &self.strips.handle(), self.set);
        let (set, out) = (self.set + 1, vec![]);
        let next = Self {
            strips,
            made,
            set,
            out,
            player: None,
        };
        Ok((next, kept))
    }
    fn change(&mut self, doc: &Session, heard: &[usize]) -> Result<BTreeSet<usize>> {
        let (mut next, kept) = self.next(doc, heard)?;
        assert!(next.strips.follows(self.set));
        while !self.strips.make_way(&next.strips) {
            self.blocks(1);
        }
        next.strips.start(|_| true);
        next.strips.take_over(&mut self.strips);
        next.out = std::mem::take(&mut self.out);
        next.player = self.player.take();
        *self = next;
        Ok(kept)
    }
    fn hold(&mut self, track: usize, key: u8) {
        self.strips.play(track, 0, [0x90, key, 100]);
    }
}

/// Renders until this one is as far as the other.
fn catch_up(live: &mut Live, other: &Live) {
    live.blocks((other.out.len() - live.out.len()) / BLOCK);
}

#[test]
fn a_held_note_keeps_its_wave_whichever_track_comes_or_goes() -> Result<()> {
    let waves = [Wave::Sine, Wave::Triangle, Wave::Saw, Wave::Square];
    for (held, other) in waves.iter().flat_map(|a| waves.map(|b| (*a, b))) {
        let mut doc = band();
        doc.tracks = vec![
            keys("First", other),
            keys("Held", held),
            keys("Last", other),
        ];
        let mut alone = Live::new(&doc, &[1])?;
        let mut beside = Live::new(&doc, &[0, 1])?;
        for live in [&mut alone, &mut beside] {
            live.hold(1, 60);
            live.blocks(10);
        }
        for heard in [&[1][..], &[1, 2], &[0, 1, 2], &[0, 1], &[1]] {
            assert!(beside.change(&doc, heard)?.contains(&1));
            catch_up(&mut alone, &beside);
            // Another key is made of the same waves.
            for live in [&mut alone, &mut beside] {
                live.hold(1, 72);
                live.blocks(5);
                live.strips.play(1, 0, [0x80, 72, 0]);
                live.blocks(5);
            }
        }
        assert!(peak(&alone.out) > 0.05);
        assert!(alone.out == beside.out, "{held:?} {other:?}");
    }
    Ok(())
}
#[test]
fn a_bus_that_makes_a_sound_of_its_own_is_heard_once() -> Result<()> {
    let mut doc = band();
    doc.tracks[HELD].routing.sends = vec![sent("Bus")];
    doc.tracks[OTHER].routing.sends = vec![sent("Bus")];
    doc.tracks[BUS].inserts = vec![with("signal", &[])];
    let mut alone = Live::new(&doc, &[HELD])?;
    let mut beside = Live::new(&doc, &[HELD])?;
    for live in [&mut alone, &mut beside] {
        live.hold(HELD, 60);
        live.blocks(10);
    }
    for heard in [&[HELD, OTHER][..], &[HELD]].repeat(3) {
        let kept = beside.change(&doc, heard)?;
        assert!(kept.contains(&BUS) && kept.contains(&HELD));
        beside.blocks(10);
        catch_up(&mut alone, &beside);
    }
    assert!(peak(&alone.out) > 0.);
    assert!(alone.out == beside.out);
    Ok(())
}
#[test]
fn what_a_held_note_goes_through_changes_without_a_jump() -> Result<()> {
    for keyed in [false, true] {
        let mut doc = band();
        doc.tracks[HELD].gain = 0.5;
        if keyed {
            // Heard through the key input of another strip, and nowhere else.
            doc.tracks[HELD].gain = 0.;
            let mut comp = with("comp", &[("key_listen", 1.)]);
            comp.key = Some("Held".into());
            doc.tracks[OTHER].inserts = vec![comp];
        } else {
            doc.tracks[HELD].routing.output = Some("Bus".into());
        }
        let place = if keyed { OTHER } else { BUS };
        let mut other = doc.clone();
        other.tracks[place].inserts.push(with("trim", &[]));
        let heard = [HELD, OTHER];
        let mut live = Live::new(&doc, &heard)?;
        live.hold(HELD, 60);
        live.blocks(20);
        let usual = live.out[10 * BLOCK..].to_vec();
        for next in [&other, &doc, &other] {
            let from = live.out.len();
            let kept = live.change(next, &heard)?;
            assert!(kept.contains(&HELD) && !kept.contains(&place));
            live.blocks(20);
            let out = &live.out[from - BLOCK..];
            assert!(jump(out) < jump(&usual) * 1.2, "{keyed}: {}", jump(out));
            // It is as loud as before in the end.
            let end = &out[out.len() - 10 * BLOCK..];
            let share = peak(end) / peak(&usual);
            assert!((share - 1.).abs() < 0.05, "{keyed}: {share}");
        }
    }
    Ok(())
}
#[test]
fn only_what_waits_longer_is_interrupted() -> Result<()> {
    // One that all others wait for, and another that only the bus waits for.
    let mut doc = band();
    let slow = |name: &str, count: usize| {
        let mut track = keys(name, Wave::Saw);
        track.inserts = vec![Insert::new("limiter"); count];
        track
    };
    doc.tracks[OTHER] = slow("Other", 1);
    doc.tracks[OTHER].routing.output = Some("Bus".into());
    doc.tracks.push(slow("Slow", 2));
    let mut through = keys("Through", Wave::Sine);
    through.routing.output = Some("Bus".into());
    doc.tracks.push(through);
    let (few, all) = ([HELD, 3, 4], [HELD, OTHER, 3, 4]);
    let run = |arms: bool, played: usize| -> Result<Vec<Frame>> {
        let mut live = Live::new(&doc, &few)?;
        let late = live.strips.latency();
        live.hold(played, 60);
        live.blocks(20);
        for heard in [&all[..], &few, &all] {
            let from = live.out.len();
            if arms {
                let kept = live.change(&doc, heard)?;
                assert!(kept.contains(&HELD) && kept.contains(&4));
                assert_eq!(live.strips.latency(), late);
            }
            let left = 20 * BLOCK - (live.out.len() - from);
            live.blocks(left / BLOCK);
        }
        Ok(live.out)
    };
    // This one waits for the slowest as before.
    let alone = run(false, HELD)?;
    assert!(peak(&alone) > 0.05);
    assert!(alone == run(true, HELD)?);
    // That one has a gap, and comes back without a jump.
    let alone = run(false, 4)?;
    let beside = run(true, 4)?;
    assert!(alone != beside);
    assert!(jump(&beside) < jump(&alone) * 1.2);
    // In the end it waits as long as if it had never been otherwise.
    let mut fresh = Live::new(&doc, &all)?;
    fresh.hold(4, 60);
    fresh.blocks(beside.len() / BLOCK);
    let end = beside.len() - 5 * BLOCK;
    let pairs = beside[end..].iter().zip(&fresh.out[end..]);
    let furthest = pairs.fold(0f32, |m, (a, b)| m.max((a[0] - b[0]).abs()));
    assert!(furthest < peak(&fresh.out[end..]) * 0.01, "{furthest}");
    Ok(())
}
#[test]
fn a_key_that_a_player_plays_goes_on() -> Result<()> {
    let mut doc = band();
    doc.tracks.push(keys("Third", Wave::Square));
    // What comes ahead makes the key wait.
    let mut comp = with("comp", &[("key_listen", 1.)]);
    comp.key = Some("Other".into());
    doc.tracks[HELD].inserts = vec![Insert::new("limiter"), comp];
    let run = |arms: bool| -> Result<Vec<Frame>> {
        let mut live = Live::new(&doc, &[HELD])?;
        let mut player = Live::new(&doc, &[OTHER])?;
        player.hold(OTHER, 60);
        live.player = Some(Box::new(player));
        live.blocks(20);
        for heard in [&[HELD, 3][..], &[HELD]].repeat(2) {
            if arms {
                assert!(live.change(&doc, heard)?.contains(&HELD));
            }
            live.blocks(20);
        }
        live.blocks(10);
        Ok(live.out)
    };
    let (alone, beside) = (run(false)?, run(true)?);
    assert!(peak(&alone[10 * BLOCK..]) > 0.05);
    let count = alone.len().min(beside.len());
    assert!(alone[..count] == beside[..count]);
    Ok(())
}
#[test]
fn a_bus_that_moved_gets_nothing_meant_for_another() -> Result<()> {
    // One bus gets all of it and is mute, the other is heard and gets nothing.
    let mut doc = band();
    let mut slow = keys("Slow", Wave::Saw);
    slow.inserts = vec![Insert::new("limiter")];
    doc.tracks[OTHER] = slow;
    doc.tracks[BUS].mute = true;
    doc.tracks.push(Track::auxiliary("Open".into()));
    for track in [HELD, OTHER] {
        let mut silent = sent("Open");
        silent.gain = 0.;
        let routing = &mut doc.tracks[track].routing;
        (routing.output, routing.sends) = (Some("Bus".into()), vec![sent("Bus"), silent]);
    }
    let mut moved = doc.clone();
    moved.tracks.swap(BUS, 3);
    let mut live = Live::new(&doc, &[HELD, OTHER])?;
    live.hold(HELD, 60);
    live.blocks(20);
    for next in [&moved, &doc, &moved] {
        assert!(live.change(next, &[HELD, OTHER])?.contains(&HELD));
        live.blocks(20);
    }
    assert_eq!(peak(&live.out), 0.);
    // It was there all along.
    let bus = live.strips.handle().mixer.take_peaks(3);
    assert!(bus[0][0] > 0.05);
    Ok(())
}
#[test]
fn controls_and_meters_are_those_of_what_is_heard() -> Result<()> {
    let mut doc = band();
    doc.tracks[HELD].inserts = vec![with("trim", &[])];
    let mut live = Live::new(&doc, &[HELD, OTHER])?;
    live.hold(HELD, 60);
    live.blocks(20);
    let full = peak(&live.out);
    // These are not heard before the others have made way.
    let (next, kept) = live.next(&doc, &[HELD])?;
    assert!(kept.contains(&HELD));
    let handle = next.strips.handle();
    handle.mixer.take_peaks(HELD);
    live.blocks(1);
    assert!(handle.mixer.take_peaks(HELD)[0][0] > 0.);
    let mut loudest = |change: &dyn Fn()| {
        change();
        live.blocks(20);
        peak(&live.out[live.out.len() - 10 * BLOCK..])
    };
    let mut track = doc.tracks[HELD].clone();
    track.gain *= 0.1;
    assert!(loudest(&|| assert!(handle.mixer.set(HELD, &track))) < full * 0.2);
    assert!(loudest(&|| assert!(handle.mixer.set(HELD, &doc.tracks[HELD]))) > full * 0.8);
    let low = with("trim", &[("gain", -20.)]);
    let plug = handle.controls[HELD][0].as_ref().unwrap();
    assert!(loudest(&|| plug.update(&low)) < full * 0.2);
    Ok(())
}
