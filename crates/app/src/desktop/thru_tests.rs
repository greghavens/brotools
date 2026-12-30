//! Keyboards that are heard while they are played, on the simulated devices.
use super::*;
use brotools_engine::midi_heard::Listen;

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
    let ends: [(&str, bool, End); 13] = [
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
        ("play again", true, |k| k.room.studio.run(Action::Play)),
        ("pause", true, |k| k.room.studio.run(Action::Pause)),
        ("stop after a preview in a pause", true, |k| {
            k.room.studio.run(Action::Pause)?;
            k.room.studio.lend_output();
            k.room.step(4);
            k.play([0xb0, 64, 127]);
            k.play([0x90, 60, 100]);
            k.play([0x80, 60, 0]);
            assert!(k.sounds());
            k.room.studio.run(Action::Stop)
        }),
        ("seek after a preview in a pause", true, |k| {
            k.room.studio.run(Action::Pause)?;
            k.room.studio.lend_output();
            k.room.step(4);
            k.play([0xb0, 64, 127]);
            k.play([0x90, 60, 100]);
            k.play([0x80, 60, 0]);
            assert!(k.sounds());
            k.room.studio.run(Action::Seek(9000))
        }),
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
    assert_eq!(keys.room.open(), [true, false]);
    keys.room.press(keys.synth, arm::Press::Record);
    // The last frames follow each other at once, as many as fit in.
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(10) {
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
#[test]
fn a_track_that_plays_drives_the_plug_ins_of_a_keyboard() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    for armed in [true, false] {
        let mut keys = Keys::new()?;
        let doc = keys.room.studio.doc.as_mut().unwrap();
        // There is nothing to hear but what is played.
        for track in &mut doc.tracks {
            track.input = None;
        }
        (doc.tracks[0].mute, doc.tracks[0].gain) = (false, 0.);
        let mut comp = Insert::new("comp");
        for (id, value) in [("threshold", -60.), ("ratio", 10.)] {
            let params = spec("comp").unwrap().params;
            comp.set(params.iter().find(|p| p.id == id).unwrap(), value);
        }
        comp.key = Some("Backing".into());
        doc.tracks[keys.synth].inserts = vec![comp];
        keys.room.studio.ears.stale();
        let level = |k: &mut Keys| {
            k.room.step(20);
            let out = (0..10).flat_map(|_| k.room.step(1));
            out.fold(0f32, |a, x| a.max(x.abs()))
        };
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        let plain = level(&mut keys);
        assert!(plain > 0.);
        keys.play([0x80, 60, 0]);
        assert!(keys.silent());
        if !armed {
            keys.room.press(keys.synth, arm::Press::Record);
            keys.room.step(4);
        }
        keys.room.studio.selection = None;
        keys.room.play()?;
        keys.room.step(4);
        if !armed {
            keys.room.press(keys.synth, arm::Press::Record);
            keys.room.step(4);
        }
        keys.play([0x90, 60, 100]);
        let ducked = level(&mut keys);
        assert!(keys.room.studio.playback.is_some());
        assert!(ducked > 0. && ducked < plain * 0.8, "{ducked} {plain}");
    }
    Ok(())
}
#[test]
fn a_note_behind_a_jump_is_in_the_key_it_jumped_to() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    let mut keys = Keys::new()?;
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.minimum_frames = Some(20 * u64::from(RATE));
    // C major, and F sharp major from the fourth quarter on. It has no C.
    let event = doc.song.as_ref().unwrap().events[0].clone();
    let midi = doc.tracks[keys.synth].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    for (tick, sharps) in [(0, 0), (4 * 480, 6)] {
        let mut event = event.clone();
        (event.tick, event.meta, event.data) = (tick, Some(0x59), vec![sharps, 0]);
        events.push(event);
    }
    end.tick = 4 * 480;
    events.push(end);
    let mut scale = Insert::new("pitchcontrol");
    let params = spec("pitchcontrol").unwrap().params;
    scale.set(params.iter().find(|p| p.id == "mode").unwrap(), 3.);
    doc.tracks[keys.synth].inserts = vec![scale];
    keys.room.studio.end = 20 * u64::from(RATE);
    keys.room.studio.ears.stale();
    keys.room.studio.selection = None;
    keys.room.step(FADED);
    keys.room.play()?;
    keys.room.step(10);
    // How often the note swings in the same time.
    let pitch = |k: &mut Keys| {
        k.play([0x90, 60, 100]);
        let out = (0..200).flat_map(|_| k.room.step(1)).step_by(2);
        let out = out.collect::<Vec<_>>();
        k.play([0x80, 60, 0]);
        assert!(k.silent());
        out.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count()
    };
    let near = |a: usize, b: usize| a.abs_diff(b) <= 1;
    let low = pitch(&mut keys);
    let far = 8 * u64::from(RATE);
    // Struck ahead of the block that makes the jump, there and back.
    keys.room.studio.run(Action::Seek(far))?;
    let at_once = pitch(&mut keys);
    let later = pitch(&mut keys);
    assert!(near(at_once, later), "{at_once} {later}");
    assert!(later + 4 < low, "{later} {low}");
    keys.room.studio.run(Action::Seek(0))?;
    let back = pitch(&mut keys);
    assert!(near(back, low), "{back} {low}");
    assert!(keys.room.studio.playback.is_some());
    // Playback ends while the cursor is there. Its last blocks have not come
    // yet, or are under way.
    for blocks in [0, 1] {
        keys.room.studio.run(Action::Seek(far))?;
        keys.room.play()?;
        keys.room.step(10);
        keys.room.studio.end_playback("Stopped");
        keys.room.studio.cursor = far;
        keys.room.studio.turn_thru();
        keys.room.stall(blocks);
        let ending = pitch(&mut keys);
        assert!(keys.room.studio.playback.is_none());
        assert!(near(ending, later), "{blocks}: {ending} {later}");
    }
    // Something else is tried from its own start, too quiet to count here.
    let studio = &mut keys.room.studio;
    let doc = studio.doc.as_ref().unwrap();
    let mut small = Session {
        tracks: vec![doc.tracks[0].clone()],
        ..doc.clone()
    };
    small.tracks[0].mute = true;
    let player = small.audition(&studio.path, &mut studio.pool)?;
    let tried = studio.start_audition(player)?;
    keys.room.step(10);
    let beside = pitch(&mut keys);
    assert!(!tried.ctrl.done.load(Relaxed) && keys.room.studio.cursor == far);
    assert!(near(beside, later), "{beside} {later}");
    Ok(())
}
