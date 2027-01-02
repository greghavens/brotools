//! A helper whose signed output identifies each held key.
use super::*;
use crate::desktop::plugins::Change;
use brotools_engine::midi;
use brotools_hosting::{
    Unit,
    notes::{Strike, What},
    wire::BLOCK,
};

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
                if !matches!(how.name, "test/keys" | "test/audio") {
                    return Err("missing test instrument".into());
                }
                Ok(Box::new(Keys {
                    accepts: how.name == "test/keys",
                    level: 0.,
                    events: [None; BLOCK],
                }))
            },
        )
    };
    std::process::exit(i32::from(run().is_err()));
}
fn playing() -> Result<(Desk, Plugs)> {
    let mut desk = Desk::new()?;
    let mut helper = program()?;
    let path = module_path!().split_once("::").unwrap().1;
    helper.args[0] = format!("{path}::midi_helper").into();
    let plugs = Plugs::for_tests(helper);
    desk.studio.hosts.for_tests(plugs.clone());
    desk.studio.inputs.thru_off = true;
    desk.studio.arrange("Timeline notes", |doc| {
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
        Ok(())
    })?;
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
        audio.extend(out.chunks_exact(4).map(|f| f[0]));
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
    eprintln!("Serial handoff longest silence {silent} frames");
    assert!(silent <= (brotools_hosting::LEAD + 2) * BLOCK);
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
