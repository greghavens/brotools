//! A helper whose signed output identifies each held key.
use super::*;
use crate::desktop::plugins::Change;
use brotools_engine::midi;
use brotools_hosting::{
    Unit,
    notes::{Strike, What},
    wire::BLOCK,
};

const GATE: &str = "BROTOOLS_TEST_INSTRUMENT_GATE";
struct Keys {
    accepts: bool,
    level: f32,
    events: [Option<f32>; BLOCK],
}
impl Unit for Keys {
    fn accepts_notes(&self) -> bool {
        self.accepts
    }
    fn strike(&mut self, s: &Strike) {
        let value = match s.what {
            What::On if s.key == 60 => 0.25,
            What::On => -0.375,
            What::Off | What::Hush => 0.,
            _ => return,
        };
        let event = &mut self.events[s.at as usize];
        // Duplicate strikes in a single frame or on an already ringing
        // key must fail the audio assertions, even for a monophonic unit.
        *event = Some(if value != 0. && event.is_some_and(|v| v != 0.) {
            1.
        } else {
            value
        });
    }
    fn run(&mut self, audio: &mut [[f32; 2]; BLOCK]) -> brotools_hosting::Result<()> {
        for (sample, event) in audio.iter_mut().zip(&mut self.events) {
            if let Some(x) = event.take() {
                self.level = if x != 0. && self.level != 0. { 1. } else { x };
            }
            *sample = [self.level; 2];
        }
        Ok(())
    }
    fn reset(&mut self) {
        self.level = 0.;
        self.events.fill(None);
    }
}
#[test]
fn midi_helper() {
    if std::env::var_os(ASKED).is_none() {
        return;
    }
    let run = || {
        let to = brotools_hosting::link::join()?;
        brotools_hosting::helper::serve(
            to.try_clone()?,
            to,
            || std::process::exit(0),
            |how| {
                if how.name == "test/deferred" {
                    let gate = std::path::PathBuf::from(std::env::var_os(GATE).unwrap());
                    let since = Instant::now();
                    while !gate.exists() {
                        if since.elapsed() >= Duration::from_secs(3) {
                            return Err("test instrument timed out".into());
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                } else if !matches!(how.name, "test/keys" | "test/audio") {
                    return Err("missing test instrument".into());
                }
                Ok(Box::new(Keys {
                    accepts: how.name != "test/audio",
                    level: 0.,
                    events: [None; BLOCK],
                }))
            },
        )
    };
    std::process::exit(i32::from(run().is_err()));
}
fn playing() -> Result<(Desk, Plugs)> {
    playing_with(|_| Ok(()))
}
fn playing_with(setup: impl FnOnce(&mut Studio) -> Result<()>) -> Result<(Desk, Plugs)> {
    let mut desk = Desk::new()?;
    let mut helper = program()?;
    let path = module_path!().split_once("::").unwrap().1;
    helper.args[0] = format!("{path}::midi_helper").into();
    helper.env.push((
        GATE.into(),
        desk.dir.path().join("release").into_os_string(),
    ));
    let plugs = Plugs::for_tests(helper);
    desk.studio.hosts.for_tests(plugs.clone());
    desk.studio.inputs.thru_off = true;
    desk.studio.rework("Timeline notes", |doc, _, _| {
        let event = |tick, status, data: &[u8]| midi::Event {
            tick,
            status,
            data: data.to_vec(),
            meta: None,
            was: None,
        };
        let mut keys = Track::auxiliary("Keys".into());
        keys.routing.auxiliary = false;
        keys.midi = Some(midi::MidiTrack {
            format: 1,
            ppq: 480,
            patch: Default::default(),
            events: vec![
                event(0, 0x90, &[60, 110]),
                event(1920, 0x80, &[60, 0]),
                event(2016, 0x90, &[62, 110]),
                event(2112, 0x80, &[62, 0]),
                midi::Event {
                    meta: Some(0x2f),
                    ..event(4800, 0xff, &[])
                },
            ]
            .into(),
        });
        doc.tracks = vec![keys];
        doc.minimum_frames = Some(240000);
        Ok([0].into())
    })?;
    setup(&mut desk.studio)?;
    desk.studio.run(Action::Play)?;
    desk.until("built-in voice playing", |s| s.cursor > 4096);
    Ok((desk, plugs))
}
fn insert(desk: &mut Desk, id: &str) -> Result<()> {
    let mut instrument = echo(id);
    instrument.foreign.as_mut().unwrap().instrument = true;
    let before = desk.studio.playback.as_ref().unwrap().ctrl.clone();
    assert!(
        desk.studio
            .change_chain(0, Change::Found(None, Box::new(instrument)))?
    );
    assert!(
        desk.studio
            .playback
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(&p.ctrl, &before))
    );
    // Withhold the host poll. Even a slow opening must not replace the old
    // voice with a silent placeholder, nor stop the transport.
    let at = before.reached();
    for _ in 0..8 {
        assert!(desk.turn() > 0.001);
        desk.poll();
    }
    assert!(before.reached() > at);
    Ok(())
}
fn samples(d: &mut Desk, blocks: usize) -> Vec<f32> {
    let mut audio = Vec::new();
    for _ in 0..blocks {
        let out = d.rig.turn(
            |out, time, now| {
                d.ends
                    .borrow_mut()
                    .0
                    .as_mut()
                    .unwrap()
                    .render(out, time, now)
            },
            |_, _, _| {},
        );
        audio.extend(out.as_chunks::<4>().0.iter().map(|f| f[0]));
        d.poll();
        d.look();
        thread::sleep(Duration::from_millis(6));
    }
    audio
}
#[test]
fn a_held_note_joins_once_then_releases_on_time() -> Result<()> {
    let (mut desk, plugs) = playing()?;
    let before = desk.studio.playback.as_ref().unwrap().ctrl.clone();
    insert(&mut desk, "test/keys")?;
    let from = before.reached();
    let mut joining = Vec::new();
    let since = Instant::now();
    while !joining.ends_with(&[0.25; 256]) {
        assert!(
            since.elapsed() < LIMIT && desk.studio.playback.is_some() && desk.studio.cursor < 80000,
            "{}: {} at {} peak {:?}",
            desk.studio.status,
            desk.studio.playback_warning,
            desk.studio.cursor,
            joining.iter().copied().reduce(f32::max)
        );
        joining.extend(samples(&mut desk, 1));
    }
    assert!(plugs.is_open(desk.kept(0).instance));
    assert!(
        desk.studio
            .playback
            .as_ref()
            .is_some_and(|p| !Arc::ptr_eq(&p.ctrl, &before))
    );
    let silent = joining
        .split(|x| x.abs() > 1e-7)
        .map(|s| s.len())
        .max()
        .unwrap_or_default();
    // Individual zero crossings are expected. A muted block while the
    // hosted pipeline fills would leave a hole in the held key.
    eprintln!("Held-key handoff longest silence {silent} frames");
    assert!(silent <= 2, "silent for {silent} frames");
    let heard = desk.studio.playback.as_ref().unwrap().ctrl.reached()
        - (brotools_hosting::LEAD * BLOCK) as u64;
    assert_eq!(heard, from + joining.len() as u64);
    assert!(!desk.studio.rack.editing_chain);
    assert!(samples(&mut desk, 8).iter().all(|x| *x == 0.25));
    // A seek into a held key must chase it. Measure both edges of the
    // second note and the blank interval between these notes in samples.
    let release = desk.studio.score.frame_at_tick(1920)?;
    let on = desk.studio.score.frame_at_tick(2016)?;
    let off = desk.studio.score.frame_at_tick(2112)?;
    desk.studio.run(Action::Seek(release - 8192))?;
    let heard = samples(&mut desk, 96);
    let start = heard
        .iter()
        .position(|x| *x == -0.375)
        .expect("second note");
    let first_end = 8192 + brotools_hosting::LEAD * BLOCK;
    assert_eq!(start, first_end + (on - release) as usize);
    eprintln!(
        "First release {first_end}, next onset {start}, duration {} frames",
        off - on
    );
    let second_end = start + (off - on) as usize;
    assert!(heard[..first_end].ends_with(&[0.25; 256]));
    assert!(heard[first_end..start].iter().all(|x| *x == 0.));
    assert!(heard[start..second_end].iter().all(|x| *x == -0.375));
    assert!(heard[second_end..].iter().all(|x| *x == 0.));
    desk.studio.run(Action::Seek(24000))?;
    assert!(samples(&mut desk, 24).ends_with(&[0.25; 256]));
    desk.studio.run(Action::Stop)?;
    desk.step(12);
    desk.studio.run(Action::Seek(off + 5000))?;
    desk.studio.run(Action::Play)?;
    assert!(samples(&mut desk, 24).iter().all(|x| *x == 0.));
    Ok(())
}
#[test]
fn seeking_during_instrument_warmup_discards_the_first_held_key() -> Result<()> {
    use std::sync::atomic::Ordering::Acquire;
    let (mut desk, plugs) = playing()?;
    insert(&mut desk, "test/keys")?;
    desk.opened(&plugs, 0);
    let pending = desk.studio.playback.as_ref().unwrap().ctrl.clone();
    let _ = samples(&mut desk, 2);
    assert!(!pending.begun.load(Acquire));
    let past = desk.studio.score.frame_at_tick(2112)? + 5000;
    desk.studio.run(Action::Seek(past))?;
    let after = samples(&mut desk, 24);
    assert!(pending.begun.load(Acquire) && pending.reached() > past);
    assert!(after.ends_with(&[0.; 2048]));
    desk.studio.run(Action::Seek(24000))?;
    assert!(samples(&mut desk, 24).ends_with(&[0.25; 256]));
    Ok(())
}

#[test]
fn missing_and_cancelled_instruments_never_restart_playback() -> Result<()> {
    for missing in ["test/missing", "test/audio"] {
        let (mut failed, _) = playing()?;
        insert(&mut failed, missing)?;
        failed.until("missing instrument stopped", |s| s.playback.is_none());
        assert!(
            failed.studio.playback_warning.contains("MIDI input"),
            "{}",
            failed.studio.playback_warning
        );
    }
    let (mut changed, _) = playing()?;
    insert(&mut changed, "test/keys")?;
    changed.studio.inputs.thru_off = false;
    changed.look();
    assert!(changed.studio.playback.is_none());
    assert!(
        changed
            .studio
            .playback_warning
            .contains("changed while opening")
    );
    let (mut stopped, plugs) = playing()?;
    insert(&mut stopped, "test/keys")?;
    stopped.studio.run(Action::Stop)?;
    let id = stopped.kept(0).instance;
    stopped.until("opened after stop", |_| plugs.is_open(id));
    stopped.look();
    assert!(stopped.studio.playback.is_none());
    Ok(())
}

#[test]
fn undo_or_a_replacement_player_cancels_the_pending_handoff() -> Result<()> {
    let (mut undone, pending) = playing()?;
    insert(&mut undone, "test/deferred")?;
    let stale = undone.kept(0).instance;
    assert!(pending.is_asked_for(stale) && pending.is_opening(stale));
    undone.studio.run(Action::Undo(false))?;
    // The result arrives after Undo and before poll_hosts can prune
    // the old entry. Observe that result before dispatching it.
    std::fs::write(undone.dir.path().join("release"), [])?;
    let since = Instant::now();
    while pending.is_opening(stale) {
        assert!(since.elapsed() < LIMIT && pending.is_asked_for(stale));
        thread::sleep(Duration::from_millis(5));
    }
    assert!(pending.is_open(stale));
    assert!(
        undone.studio.doc.as_ref().unwrap().tracks[0]
            .inserts
            .is_empty()
    );
    // Play the built-in voice. A late answer cannot put the insert back
    // or swap its player under this one.
    if undone.studio.playback.is_none() {
        undone.step(12);
        undone.studio.run(Action::Play)?;
    }
    let active = undone.studio.playback.as_ref().unwrap().ctrl.clone();
    let heard = samples(&mut undone, 24);
    assert!(!pending.is_asked_for(stale));
    assert!(
        heard
            .as_chunks::<256>()
            .0
            .last()
            .unwrap()
            .iter()
            .any(|s| s.abs() > 0.001)
    );
    assert!(!heard.ends_with(&[0.25; 256]));
    assert!(Arc::ptr_eq(
        &undone.studio.playback.as_ref().unwrap().ctrl,
        &active
    ));
    assert!(
        undone.studio.doc.as_ref().unwrap().tracks[0]
            .inserts
            .is_empty()
    );

    let (mut replaced, plugs) = playing()?;
    insert(&mut replaced, "test/keys")?;
    let id = replaced.kept(0).instance;
    replaced.studio.run(Action::Stop)?;
    replaced.step(12);
    // Wait for the helper itself without dispatching the UI poll.
    // The new transport now has it from its very first block.
    let since = Instant::now();
    while !plugs.is_open(id) {
        assert!(since.elapsed() < LIMIT);
        thread::sleep(Duration::from_millis(5));
    }
    replaced.studio.run(Action::Seek(24000))?;
    replaced.studio.run(Action::Play)?;
    let fresh = replaced.studio.playback.as_ref().unwrap().ctrl.clone();
    assert!(samples(&mut replaced, 24).ends_with(&[0.25; 256]));
    assert!(Arc::ptr_eq(
        &replaced.studio.playback.as_ref().unwrap().ctrl,
        &fresh
    ));
    assert!(fresh.reached() > 24000);
    Ok(())
}

#[test]
fn empty_strip_slots_use_rack_handoffs_and_one_undo() -> Result<()> {
    use mix::{View, Wire};
    use tracks::Ask;
    for view in [View::Edit, View::Mix] {
        let (mut desk, plugs) = playing()?;
        let prior = desk.studio.playback.as_ref().unwrap().ctrl.clone();
        desk.studio.view = view;
        desk.studio.show.inserts = false;
        desk.studio.mixer_show.inserts = false;
        let wire = if view == View::Mix {
            let mut keys = echo("test/keys");
            keys.foreign.as_mut().unwrap().instrument = true;
            Wire::Found(usize::MAX, Box::new(keys))
        } else {
            Wire::Insert(usize::MAX, "trim")
        };
        desk.studio.answer(0, Ask::Wire(wire));
        assert_eq!(desk.studio.show.inserts, view == View::Edit);
        assert_eq!(desk.studio.mixer_show.inserts, view == View::Mix);
        assert_eq!(desk.studio.doc.as_ref().unwrap().tracks[0].inserts.len(), 1);
        if view == View::Mix {
            assert!(Arc::ptr_eq(
                &desk.studio.playback.as_ref().unwrap().ctrl,
                &prior
            ));
            desk.opened(&plugs, 0);
            assert!(samples(&mut desk, 24).ends_with(&[0.25; 256]));
        } else {
            desk.step(12);
            assert!(desk.turn() > 0.001);
        }
        let now = &desk.studio.playback.as_ref().unwrap().ctrl;
        assert!(!Arc::ptr_eq(now, &prior) && now.reached() > prior.reached());
        desk.studio.run(Action::Undo(false))?;
        assert!(
            desk.studio.doc.as_ref().unwrap().tracks[0]
                .inserts
                .is_empty()
        );
    }
    Ok(())
}
#[derive(Debug, Clone, Copy)]
enum Exclusion {
    Group,
    Send,
    BusOutput,
    LiveInput,
    Armed,
    Thru,
}
impl Exclusion {
    fn apply(self, studio: &mut Studio) -> Result<()> {
        match self {
            Self::Group => studio.arrange("Group Keys", |doc| {
                doc.grouping
                    .groups
                    .push(brotools_engine::Group::new(1, "Band"));
                doc.tracks[0].props.groups.insert(1);
                Ok(())
            }),
            Self::Send => studio.rewire(mix::Wire::Bus(0)),
            Self::BusOutput => studio.rework("Route to Room", |doc, _, _| {
                doc.tracks.push(Track::auxiliary("Room".into()));
                doc.tracks[0].routing.output = Some("Room".into());
                Ok([0].into())
            }),
            Self::LiveInput => studio.rework("Monitor input", |doc, _, _| {
                doc.tracks[0].input = Some(Input {
                    first: 0,
                    stereo: true,
                });
                Ok([0].into())
            }),
            Self::Armed => studio.press_arm(0, arm::Press::Record(arm::Reach::One)),
            Self::Thru => {
                studio.inputs.thru_off = false;
                Ok(())
            }
        }
    }
    fn present(self, studio: &Studio) -> bool {
        let t = &studio.doc.as_ref().unwrap().tracks[0];
        match self {
            Self::Group => t.props.groups.contains(&1),
            Self::Send => !t.routing.sends.is_empty(),
            Self::BusOutput => t.routing.output.as_deref() == Some("Room"),
            Self::LiveInput => t.input.is_some(),
            Self::Armed => studio.arm.ready(0),
            Self::Thru => !studio.inputs.thru_off,
        }
    }
}
#[test]
fn only_unmonitored_direct_tracks_may_wait_for_a_first_instrument() -> Result<()> {
    use Exclusion::*;
    for case in [Group, Send, BusOutput, LiveInput, Armed, Thru] {
        let (mut desk, plugs) = playing_with(|studio| case.apply(studio))?;
        assert!(case.present(&desk.studio), "{case:?}");
        let mut instrument = echo("test/keys");
        instrument.foreign.as_mut().unwrap().instrument = true;
        assert!(
            desk.studio
                .change_chain(0, Change::Found(None, Box::new(instrument)))?
        );
        assert!(desk.studio.playback.is_none(), "{case:?}");
        desk.opened(&plugs, 0);
        assert!(desk.studio.playback.is_none(), "{case:?}");
        assert!(case.present(&desk.studio), "{case:?}");

        // The same change while opening either stops the transport as
        // part of rewiring or disqualifies it on the next host poll.
        let (mut pending, plugs) = playing()?;
        insert(&mut pending, "test/deferred")?;
        case.apply(&mut pending.studio)?;
        assert!(case.present(&pending.studio), "{case:?}");
        let id = pending.kept(0).instance;
        assert!(plugs.is_asked_for(id) && plugs.is_opening(id));
        std::fs::write(pending.dir.path().join("release"), [])?;
        pending.opened(&plugs, 0);
        assert!(pending.studio.playback.is_none(), "{case:?}");
        assert!(case.present(&pending.studio), "{case:?}");
    }
    Ok(())
}
