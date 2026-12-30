//! Keyboards that are heard while they are played, on the simulated devices.
use super::*;
use brotools_engine::{midi, midi_heard::Listen};

/// Blocks in which any note has faded, once it was let go.
const FADED: usize = 100;

struct Keys {
    room: Room,
    /// The track of notes, which is armed.
    synth: usize,
    port: Arc<str>,
}
impl Keys {
    fn new() -> Result<Self> {
        let mut room = Room::new()?;
        for track in &mut room.studio.doc.as_mut().unwrap().tracks {
            track.mute = true;
        }
        let synth = instrument(&mut room, 480)?;
        room.press(synth, arm::Press::Record);
        room.step(4);
        let port = "Upper".into();
        Ok(Self { room, synth, port })
    }
    fn play(&self, bytes: [u8; 3]) {
        self.room.studio.inputs.thru.play(&self.port, Some(bytes));
    }
    fn sounds(&mut self) -> bool {
        self.room.step(1).iter().any(|x| *x != 0.)
    }
    /// Whether it is silent once all that was let go has faded.
    fn silent(&mut self) -> bool {
        self.room.step(FADED);
        !self.sounds()
    }
    fn listen(&mut self, port: Option<&str>, channel: Option<u8>) {
        let port = port.map(Into::into);
        let doc = self.room.studio.doc.as_mut().unwrap();
        doc.tracks[self.synth].props.listen = Listen { port, channel };
    }
}

#[test]
fn an_armed_track_plays_what_a_keyboard_does() -> Result<()> {
    let mut keys = Keys::new()?;
    // Only the output is open for it, and it is silent.
    assert_eq!(keys.room.open(), [true, false]);
    assert!(!keys.sounds());
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds());
    // It goes on for as long as the key is down.
    assert!(!keys.silent());
    keys.play([0x80, 60, 0]);
    assert!(keys.silent());
    // The window hangs, and the keyboard is heard all the same.
    keys.play([0x90, 60, 100]);
    assert!(keys.room.stall(2).iter().any(|x| *x != 0.));
    keys.play([0x90, 60, 0]);
    keys.room.stall(FADED);
    assert!(keys.room.stall(1).iter().all(|x| *x == 0.));
    // Once it is not armed, nothing is heard and the output closes.
    keys.room.press(keys.synth, arm::Press::Record);
    keys.room.step(4);
    keys.play([0x90, 60, 100]);
    assert!(!keys.sounds());
    thread::sleep(REST);
    keys.room.step(3);
    thread::sleep(REST);
    keys.room.step(3);
    assert_eq!(keys.room.open(), [false; 2]);
    Ok(())
}
#[test]
fn a_track_hears_the_keyboard_and_channel_it_chose() -> Result<()> {
    let mut keys = Keys::new()?;
    for (port, channel, heard) in [
        (None, None, true),
        (Some("Upper"), None, true),
        (Some("Lower"), None, false),
        (None, Some(2), true),
        (Some("Upper"), Some(3), false),
    ] {
        keys.listen(port, channel);
        keys.room.step(4);
        keys.play([0x92, 60, 100]);
        assert_eq!(keys.sounds(), heard, "{port:?} {channel:?}");
        keys.play([0x82, 60, 0]);
        assert!(keys.silent());
    }
    // One that hears another from now on lets go of what it holds.
    keys.listen(None, None);
    keys.room.step(4);
    keys.play([0x92, 60, 100]);
    assert!(keys.sounds());
    keys.listen(Some("Lower"), None);
    assert!(keys.silent());
    Ok(())
}
#[test]
fn whatever_happens_no_note_and_no_pedal_is_left() -> Result<()> {
    type End = fn(&mut Keys) -> Result<()>;
    let ends: [(&str, bool, End); 10] = [
        ("the keyboard goes", false, |k| {
            k.room.studio.inputs.thru.play(&k.port, None);
            Ok(())
        }),
        ("disarmed and armed", false, |k| {
            k.room.press(k.synth, arm::Press::Record);
            k.room.step(4);
            k.room.press(k.synth, arm::Press::Record);
            Ok(())
        }),
        ("switched off and on", false, |k| {
            k.room.studio.inputs.thru_off = true;
            k.room.step(4);
            assert!(k.silent());
            k.play([0x90, 72, 100]);
            assert!(!k.sounds());
            k.room.studio.inputs.thru_off = false;
            Ok(())
        }),
        ("the output fails", false, |k| {
            k.room.studio.ears.out = None;
            Ok(())
        }),
        ("the session goes", false, |k| {
            let studio = &mut k.room.studio;
            studio.saved = studio.doc.clone();
            let path = k.room._dir.path().join("Next.brotools");
            k.room.studio.doc.as_ref().unwrap().save_new(&path)?;
            k.room.studio.run(Action::Open(path))?;
            k.room.step(4);
            assert!(!k.sounds());
            k.room.press(k.synth, arm::Press::Record);
            Ok(())
        }),
        ("the track changes", false, |k| {
            let doc = k.room.studio.doc.as_mut().unwrap();
            let gain = brotools_engine::plugins::Insert::new("trim");
            doc.tracks[k.synth].inserts.push(gain);
            k.room.studio.ears.stale();
            Ok(())
        }),
        ("stop", true, |k| k.room.studio.run(Action::Stop)),
        ("pause", true, |k| k.room.studio.run(Action::Play)),
        ("seek", true, |k| k.room.studio.run(Action::Seek(9000))),
        ("the end", true, |k| {
            k.room.step(RATE as usize / BLOCK + 8);
            assert!(k.room.studio.playback.is_none());
            Ok(())
        }),
    ];
    for (name, playing, end) in ends {
        let mut keys = Keys::new()?;
        if playing {
            keys.room.studio.selection = None;
            keys.room.play()?;
            keys.room.step(10);
        }
        // One is held by the key, the other by the pedal.
        keys.play([0xb0, 64, 127]);
        keys.play([0x90, 60, 100]);
        keys.play([0x90, 64, 100]);
        keys.play([0x80, 64, 0]);
        assert!(keys.sounds(), "{name}");
        end(&mut keys).map_err(|e| format!("{name}: {e}"))?;
        assert!(keys.silent(), "{name}: a note is left");
        // The end of playback would have done it as well.
        let plays = keys.room.studio.playback.is_some();
        assert_eq!(plays, matches!(name, "seek" | "pause"), "{name}");
        // It can be played again, and the pedal does not hold it.
        keys.play([0x90, 67, 100]);
        assert!(keys.sounds(), "{name}: {}", keys.room.studio.status);
        keys.play([0x80, 67, 0]);
        assert!(keys.silent(), "{name}: the pedal is left");
    }
    Ok(())
}
#[test]
fn an_end_that_finds_no_room_still_ends_the_note() -> Result<()> {
    for fill in [8100, 8191, 8192, 20_000] {
        let mut keys = Keys::new()?;
        keys.play([0x90, 60, 100]);
        assert!(keys.sounds());
        // The device stands still while all this is played.
        for n in 0..fill {
            keys.play([0xb0, 1, (n % 128) as u8]);
        }
        keys.play([0x80, 60, 0]);
        assert!(keys.silent(), "{fill}");
        keys.play([0x90, 62, 100]);
        assert!(keys.sounds(), "{fill}");
        keys.play([0x80, 62, 0]);
        assert!(keys.silent(), "{fill}");
    }
    Ok(())
}
#[test]
fn a_key_held_into_playback_goes_on() -> Result<()> {
    let mut keys = Keys::new()?;
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds());
    keys.room.studio.selection = None;
    keys.room.play()?;
    keys.room.step(20);
    assert!(keys.room.studio.playback.is_some());
    assert!(keys.sounds());
    keys.play([0x80, 60, 0]);
    keys.room.step(100);
    assert!(keys.room.studio.playback.is_some());
    assert!(!keys.sounds());
    Ok(())
}
#[test]
fn strips_that_cannot_be_made_anew_leave_no_note() -> Result<()> {
    let mut keys = Keys::new()?;
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds());
    // No such effect, so the strips in use stay where they are.
    let doc = keys.room.studio.doc.as_mut().unwrap();
    let wrong = brotools_engine::plugins::Insert::new("gone");
    doc.tracks[keys.synth].inserts.push(wrong);
    keys.room.studio.ears.stale();
    keys.room.step(4);
    assert!(keys.room.studio.ears.unmade.is_some());
    keys.play([0x80, 60, 0]);
    assert!(keys.silent());
    // It goes, and the keyboard is heard again.
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks[keys.synth].inserts.clear();
    keys.room.studio.ears.stale();
    keys.room.step(4);
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds());
    keys.play([0x80, 60, 0]);
    assert!(keys.silent());
    Ok(())
}
#[test]
fn an_effect_on_notes_is_heard_as_it_is_set_now() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    let mut keys = Keys::new()?;
    let slot = |k: &mut Keys, change: &dyn Fn(&mut Insert)| {
        let doc = k.room.studio.doc.as_mut().unwrap();
        change(&mut doc.tracks[k.synth].inserts[0]);
        // As its window does it.
        k.room.studio.update_inserts();
        k.room.step(FADED);
    };
    let heard = |k: &mut Keys| {
        k.play([0x90, 60, 100]);
        let heard = k.sounds();
        k.play([0x80, 60, 0]);
        assert!(k.silent());
        heard
    };
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks[keys.synth]
        .inserts
        .push(Insert::new("notestack"));
    keys.room.studio.ears.stale();
    keys.room.step(FADED);
    assert!(heard(&mut keys));
    // Without its only note it leaves nothing to hear.
    let first = &spec("notestack").unwrap().params[0];
    slot(&mut keys, &|i| i.set(first, 0.));
    assert!(!heard(&mut keys));
    slot(&mut keys, &|i| i.bypass = true);
    assert!(heard(&mut keys));
    slot(&mut keys, &|i| i.bypass = false);
    assert!(!heard(&mut keys));
    Ok(())
}
#[test]
fn an_input_is_tried_again_once_it_is_wanted_again() -> Result<()> {
    let mut keys = Keys::new()?;
    let hardware = keys.room.hardware.clone();
    hardware.fail.set(true);
    keys.room.press(1, arm::Press::Record);
    keys.room.step(20);
    // Once is enough while nothing changes, and the keyboard is heard.
    assert_eq!(keys.room.opened()[1], 1);
    assert_eq!(keys.room.open(), [true, false]);
    hardware.fail.set(false);
    keys.room.press(1, arm::Press::Record);
    keys.room.step(4);
    keys.room.press(1, arm::Press::Record);
    keys.room.step(4);
    assert_eq!(keys.room.open(), [true; 2]);
    // An output that cannot be opened is not tried on every frame.
    let mut keys = Keys::new()?;
    let tries = Rc::<Cell<usize>>::default();
    let count = tries.clone();
    let output = move |_: &Route| {
        count.set(count.get() + 1);
        Err("no such output".into())
    };
    keys.room.studio.ears.ports.as_mut().unwrap().output = Box::new(output);
    keys.room.studio.ears.shut();
    keys.room.step(20);
    assert_eq!(tries.get(), 1);
    Ok(())
}
#[test]
fn the_output_closes_without_anyone_touching_the_window() -> Result<()> {
    let mut keys = Keys::new()?;
    keys.room.press(keys.synth, arm::Press::Record);
    for _ in 0..200 {
        let (studio, ctx) = (&mut keys.room.studio, &keys.room.ctx);
        let out = ctx.run(Default::default(), |ctx| studio.poll_playback(ctx));
        let next = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        // The window draws only when it asked for that.
        if next > Duration::from_secs(1) {
            break;
        }
        let blocks = next.as_secs_f64() * f64::from(RATE) / BLOCK as f64;
        keys.room.stall(blocks.ceil() as usize);
        thread::sleep(next);
    }
    assert_eq!(keys.room.open(), [false; 2]);
    Ok(())
}
#[test]
fn a_held_note_goes_on_while_a_send_is_turned() -> Result<()> {
    type Begin = fn(&mut Room) -> Result<()>;
    let begins: [(&str, Begin); 3] = [
        ("stopped", |_| Ok(())),
        ("playing", |r| r.play()),
        ("recording", |r| r.studio.record()),
    ];
    for (name, begin) in begins {
        let mut keys = Keys::new()?;
        let doc = keys.room.studio.doc.as_mut().unwrap();
        // Longer than all that is turned below.
        doc.minimum_frames = Some(20 * u64::from(RATE));
        doc.tracks.push(Track::auxiliary("Echo".into()));
        doc.tracks[keys.synth].routing.sends = vec![brotools_engine::Send {
            bus: "Echo".into(),
            // Whether it has its own pan is a switch, and not turned.
            pan: Some(brotools_engine::Pan {
                left: -1.,
                right: Some(1.),
                center: 0.,
            }),
            ..Default::default()
        }];
        keys.room.studio.ears.stale();
        keys.room.studio.selection = None;
        begin(&mut keys.room)?;
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        keys.room.step(FADED);
        let sides = |k: &mut Keys| {
            let out = k.room.step(20);
            let side = |n| {
                out.iter()
                    .skip(n)
                    .step_by(2)
                    .fold(0f32, |m, x| m.max(x.abs()))
            };
            [side(0), side(1)]
        };
        let dry = sides(&mut keys);
        assert!(dry[0] > 0. && dry[1] > 0., "{name}");
        let turn = |k: &mut Keys, change: &dyn Fn(&mut brotools_engine::Send)| {
            let mut send = k.room.studio.doc.as_ref().unwrap().tracks[k.synth]
                .routing
                .sends[0]
                .clone();
            change(&mut send);
            k.room.studio.answer(k.synth, tracks::Ask::Send(0, send));
            // The session changed, which must not make the strips anew.
            k.room.studio.ears.stale();
            // The note never stops in between.
            for _ in 0..3 {
                let out = k.room.step(4);
                assert!(out.iter().any(|x| *x != 0.), "{name}");
            }
        };
        let strips = keys.room.studio.ears.gates().unwrap();
        for n in 1..=10 {
            turn(&mut keys, &|s| s.gain = n as f32 / 10.);
        }
        let both = sides(&mut keys);
        assert!(
            both[0] > dry[0] * 1.5 && both[1] > dry[1] * 1.5,
            "{name} {dry:?} {both:?}"
        );
        for n in 0..=10 {
            let right = Some(1. - n as f32 / 5.);
            turn(&mut keys, &|s| {
                s.pan = Some(brotools_engine::Pan {
                    left: -1.,
                    right,
                    center: 0.,
                })
            });
        }
        let left = sides(&mut keys);
        assert!(left[0] > dry[0] * 1.5, "{name} {dry:?} {left:?}");
        assert!(
            (left[1] - dry[1]).abs() < dry[1] * 0.1,
            "{name} {dry:?} {left:?}"
        );
        // One more key joins it, and what is written down changes nothing.
        keys.play([0x90, 64, 100]);
        keys.room.studio.rest_mix();
        keys.room.step(4);
        assert!(
            Arc::ptr_eq(&strips, &keys.room.studio.ears.gates().unwrap()),
            "{name}"
        );
        keys.play([0x80, 60, 0]);
        assert!(!keys.silent(), "{name}");
        keys.play([0x80, 64, 0]);
        assert!(keys.silent(), "{name}");
        // It really was playing or recording all along.
        let studio = &keys.room.studio;
        assert_eq!(studio.tape.live.is_some(), name == "recording", "{name}");
        assert_eq!(studio.playback.is_none(), name == "stopped", "{name}");
    }
    Ok(())
}
/// Input Monitor of a track that is not armed.
fn monitored() -> Result<Keys> {
    let mut keys = Keys::new()?;
    keys.room.press(keys.synth, arm::Press::Record);
    keys.room.studio.choose(BTreeSet::new());
    keys.room.step(4);
    keys.play([0x90, 60, 100]);
    assert!(!keys.sounds());
    Ok(keys)
}
#[test]
fn a_monitored_track_is_heard_without_being_armed() -> Result<()> {
    let mut keys = monitored()?;
    let before = keys.room.studio.doc.clone();
    let lamp = |k: &Keys| {
        let l = k.room.studio.arm.lamp(k.synth, None);
        (l.on, l.input)
    };
    keys.room.press(keys.synth, arm::Press::Input);
    keys.room.step(4);
    assert_eq!(lamp(&keys), (false, true));
    assert_eq!(keys.room.studio.arm.any(), [false, true]);
    // It is no track in Input Only, which would not play its recording.
    assert!(keys.room.studio.arm.only().is_empty());
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds() && !keys.silent());
    // MIDI Thru is the switch for all that is heard live.
    keys.room.studio.inputs.thru_off = true;
    assert!(keys.silent());
    keys.room.studio.inputs.thru_off = false;
    keys.room.step(4);
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds());
    // Switched off with the key down, no note is left.
    keys.room.press(keys.synth, arm::Press::Input);
    assert!(keys.silent());
    keys.play([0x90, 60, 100]);
    assert!(!keys.sounds());
    assert_eq!(lamp(&keys), (false, false));
    // None of it is part of the session, so Save has nothing to write.
    assert_eq!(keys.room.studio.doc, before);
    Ok(())
}
#[test]
fn armed_and_monitored_is_heard_once() -> Result<()> {
    let level = |arm: bool, monitor: bool, follow: bool| -> Result<Vec<f32>> {
        let mut keys = monitored()?;
        if arm {
            keys.room.press(keys.synth, arm::Press::Record);
        }
        if monitor {
            keys.room.press(keys.synth, arm::Press::Input);
        }
        keys.room.studio.inputs.follow = follow;
        keys.room.studio.choose([keys.synth].into());
        keys.room.step(4);
        let heard = keys.room.studio.thru_tracks();
        assert_eq!(heard.len(), 1, "{arm} {monitor} {follow}");
        keys.play([0x90, 60, 100]);
        Ok(keys.room.step(FADED))
    };
    let once = level(true, false, false)?;
    assert!(once.iter().any(|x| *x != 0.));
    for (arm, monitor, follow) in [
        (false, true, false),
        (true, true, false),
        (false, false, true),
        (true, true, true),
    ] {
        assert_eq!(
            level(arm, monitor, follow)?,
            once,
            "{arm} {monitor} {follow}"
        );
    }
    Ok(())
}
#[test]
fn monitoring_follows_the_selected_track() -> Result<()> {
    let mut keys = monitored()?;
    let first = keys.synth;
    let second = instrument(&mut keys.room, 480)?;
    keys.room.studio.doc.as_mut().unwrap().tracks[second].name = "Second".into();
    keys.room.studio.ears.stale();
    let heard = |k: &Keys| {
        let all = k.room.studio.thru_tracks();
        all.into_iter().map(|t| t.0).collect::<Vec<_>>()
    };
    let choose = |k: &mut Keys, tracks: &[usize]| {
        k.room.studio.choose(tracks.iter().copied().collect());
        k.room.step(4);
    };
    // It is off at first.
    choose(&mut keys, &[first]);
    assert!(heard(&keys).is_empty());
    keys.room.studio.inputs.follow = true;
    keys.room.step(4);
    assert_eq!(heard(&keys), [first]);
    // The topmost track of notes counts, whatever else is selected.
    choose(&mut keys, &[0, first, second]);
    assert_eq!(heard(&keys), [first]);
    choose(&mut keys, &[0]);
    assert!(heard(&keys).is_empty());
    // Its keyboard and channel are those of the track.
    for t in [first, second] {
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[t].props.listen.channel = Some((t - first) as u8);
    }
    choose(&mut keys, &[first]);
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds() && !keys.silent());
    // The key is still down, and the other track does not take it over.
    choose(&mut keys, &[second]);
    assert_eq!(heard(&keys), [second]);
    assert!(keys.silent());
    keys.play([0x80, 60, 0]);
    keys.play([0x91, 60, 100]);
    assert!(keys.sounds() && !keys.silent());
    choose(&mut keys, &[]);
    assert!(keys.silent());
    // What was switched on by hand stays, wherever the selection goes.
    keys.room.press(first, arm::Press::Input);
    choose(&mut keys, &[second]);
    assert_eq!(heard(&keys), [first, second]);
    // Step Input has the keyboard for itself while its page is there.
    keys.room.studio.editing.steps.pretend_shown(true);
    assert_eq!(heard(&keys), [first]);
    keys.room.studio.editing.steps.pretend_shown(false);
    assert_eq!(heard(&keys), [first, second]);
    // One that cannot play is passed over.
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks[second].props.inactive = true;
    assert_eq!(heard(&keys), [first]);
    Ok(())
}
#[test]
fn a_monitored_track_goes_on_playing_its_notes() -> Result<()> {
    let run = |monitor: bool, live: bool| -> Result<Vec<f32>> {
        let mut keys = monitored()?;
        let doc = keys.room.studio.doc.as_mut().unwrap();
        let new = midi::NoteEdit {
            channel: 0,
            key: 64,
            velocity: 100,
            tick: 0,
            length: 4 * 480,
        };
        midi_edit::write(doc, vec![(keys.synth, (None, Some(new)))])?;
        doc.minimum_frames = Some(4 * u64::from(RATE));
        if monitor {
            keys.room.press(keys.synth, arm::Press::Input);
        }
        keys.room.studio.selection = None;
        keys.room.step(4);
        keys.room.play()?;
        keys.room.step(20);
        if live {
            keys.play([0x90, 72, 100]);
        }
        Ok(keys.room.step(FADED))
    };
    let alone = run(false, false)?;
    assert!(alone.iter().any(|x| *x != 0.));
    assert_eq!(run(true, false)?, alone);
    assert_ne!(run(true, true)?, alone);
    Ok(())
}
