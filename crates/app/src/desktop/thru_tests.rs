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
    let ctx = egui::Context::default();
    let frame = |keys: &mut Keys, events: Vec<egui::Event>, focused: bool| {
        let raw = egui::RawInput {
            events,
            focused,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(960., 600.),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| keys.room.studio.inputs.perform(ctx, true));
        let heard = keys
            .room
            .studio
            .inputs
            .hear()
            .into_iter()
            .map(|m| m.bytes().to_vec())
            .collect::<Vec<_>>();
        (out, heard)
    };
    use egui::{Event, Key, Modifiers};
    let key = |key, pressed| Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: if key == Key::K {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        },
    };
    frame(&mut keys, vec![key(Key::K, true), key(Key::K, false)], true);
    assert!(keys.room.studio.inputs.keyboard.open);
    let (out, heard) = frame(&mut keys, vec![key(Key::A, true), key(Key::T, true)], true);
    assert_eq!(heard, [[0x90, 60, 100], [0x90, 66, 100]]);
    assert!(keys.sounds());
    let at = out
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "A" => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .unwrap();
    let (_, heard) = frame(
        &mut keys,
        vec![key(Key::X, true), key(Key::V, true), key(Key::A, false)],
        true,
    );
    assert_eq!(heard, [[0x80, 60, 0]]);
    let (_, heard) = frame(&mut keys, vec![Event::WindowFocused(false)], false);
    assert_eq!(heard, [[0x80, 66, 0]]);
    assert!(keys.silent());
    frame(
        &mut keys,
        vec![Event::WindowFocused(true), Event::PointerMoved(at)],
        true,
    );
    let mouse = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    assert_eq!(
        frame(&mut keys, vec![mouse(true)], true).1,
        [[0x90, 72, 101]]
    );
    assert!(keys.sounds());
    assert_eq!(
        frame(&mut keys, vec![mouse(false)], true).1,
        [[0x80, 72, 0]]
    );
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
fn the_first_note_finds_plug_ins_as_they_are_at_the_cursor() -> Result<()> {
    // The part plays by what is set, but its automation has it off here.
    for (moved, heard) in [(1., true), (0., false)] {
        let mut keys = Keys::new()?;
        keys.room.press(keys.synth, arm::Press::Record);
        keys.room.step(FADED);
        let mut part = brotools_engine::plugins::Insert::new("layers");
        let point = brotools_engine::GainPoint {
            frame: 0,
            gain: moved,
            step: true,
        };
        part.moves.insert("a_on".into(), vec![point].into());
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].inserts = vec![part];
        keys.room.press(keys.synth, arm::Press::Record);
        // It is played before the strips have sounded at all.
        let ctx = keys.room.ctx.clone();
        keys.room.studio.poll_playback(&ctx);
        keys.play([0x90, 60, 100]);
        let out = (0..8).flat_map(|_| keys.room.stall(1));
        assert_eq!(out.into_iter().any(|x| x != 0.), heard);
    }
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
fn midi_column_changes_track_playback_and_only_armed_input() -> Result<()> {
    let mut keys = monitored()?;
    let i = keys.synth;
    let studio = &mut keys.room.studio;
    let width = studio.show.header();
    studio.show.midi_properties = true;
    assert_eq!(studio.show.header(), width + tracks::PROPERTIES);
    studio.answer(i, tracks::Ask::PropertiesWindow);
    assert_eq!(studio.editors.properties, Some(i));
    studio.answer(
        i,
        tracks::Ask::Properties(brotools_engine::MidiProperties {
            transpose: 12,
            ..Default::default()
        }),
    );
    assert_eq!(
        studio.doc.as_ref().unwrap().tracks[i]
            .props
            .midi_properties
            .transpose,
        12
    );
    studio.preferences.monitor = true;
    studio.choose([i].into());
    let key = [0x90, 60, 100];
    assert_eq!(studio.monitor_settings(i).unwrap().apply(key), Some(key));
    keys.room.press(i, arm::Press::Record);
    assert_eq!(
        keys.room.studio.monitor_settings(i).unwrap().apply(key),
        Some([0x90, 72, 100])
    );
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
        keys.room.studio.preferences.monitor = follow;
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
    keys.room.studio.preferences.monitor = true;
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
/// All that is heard, and not only the last block.
fn whole(keys: &mut Keys, blocks: usize) -> Vec<f32> {
    (0..blocks).flat_map(|_| keys.room.step(1)).collect()
}
/// Another instrument, which is armed or not while the first one sounds.
fn second(keys: &mut Keys, inserts: Vec<brotools_engine::plugins::Insert>) -> usize {
    let doc = keys.room.studio.doc.as_mut().unwrap();
    let mut track = doc.tracks[keys.synth].clone();
    track.name = "Other".into();
    track.inserts = inserts;
    // It hears nobody, so only the first one is heard.
    track.props.listen = Listen {
        port: Some("Nobody".into()),
        channel: None,
    };
    doc.tracks.push(track);
    doc.tracks.len() - 1
}
#[test]
fn a_held_note_does_not_notice_that_another_track_is_armed() -> Result<()> {
    use brotools_engine::plugins::Insert;
    for (playing, late) in [(false, false), (true, false), (false, true)] {
        // With and without the other one, everything else being the same.
        let run = |arms: bool| -> Result<Vec<f32>> {
            let mut keys = Keys::new()?;
            // One that all others wait for, all the time.
            let limiter = late.then(|| Insert::new("limiter"));
            let slow = second(&mut keys, limiter.into_iter().collect());
            let other = second(&mut keys, vec![]);
            let doc = keys.room.studio.doc.as_mut().unwrap();
            doc.minimum_frames = Some(20 * u64::from(RATE));
            // Has a past of its own, which must come along.
            doc.tracks[keys.synth].inserts = vec![Insert::new("moddelay")];
            keys.room.studio.ears.stale();
            keys.room.press(slow, arm::Press::Record);
            keys.room.studio.selection = None;
            if playing {
                keys.room.play()?;
            }
            keys.room.step(FADED);
            keys.play([0xb0, 64, 127]);
            keys.play([0xe0, 0, 80]);
            keys.play([0x90, 60, 100]);
            keys.play([0x90, 67, 90]);
            let mut out = whole(&mut keys, 20);
            // Held by the pedal alone from here on.
            keys.play([0x80, 67, 0]);
            for _ in 0..3 {
                let before = keys.room.studio.ears.gates().unwrap();
                if arms {
                    keys.room.press(other, arm::Press::Record);
                }
                out.extend(whole(&mut keys, 30));
                let now = keys.room.studio.ears.gates().unwrap();
                // The strips really were made anew.
                assert_eq!(Arc::ptr_eq(&before, &now), !arms);
            }
            assert_eq!(keys.room.studio.playback.is_some(), playing);
            keys.play([0x80, 60, 0]);
            out.extend(whole(&mut keys, 10));
            assert!(keys.sounds());
            keys.play([0xb0, 64, 0]);
            keys.room.step(40 * FADED);
            assert!(whole(&mut keys, 4).iter().all(|x| x.abs() < 1e-3));
            Ok(out)
        };
        let (alone, beside) = (run(false)?, run(true)?);
        assert!(alone[alone.len() / 2..].iter().any(|x| x.abs() > 0.01));
        let first = alone.iter().zip(&beside).position(|(a, b)| a != b);
        assert_eq!(first, None, "playing {playing}, late {late}");
    }
    Ok(())
}
#[test]
fn an_input_that_opens_leaves_a_held_note_alone() -> Result<()> {
    let run = |arms: bool| -> Result<Vec<f32>> {
        let mut keys = Keys::new()?;
        keys.play([0x90, 60, 100]);
        let mut out = whole(&mut keys, 20);
        for open in [true, false] {
            if arms {
                keys.room.press(1, arm::Press::Record);
            }
            out.extend(whole(&mut keys, 30));
            if open {
                assert_eq!(keys.room.open(), [true, arms]);
            }
        }
        keys.play([0x80, 60, 0]);
        assert!(keys.silent());
        Ok(out)
    };
    assert_eq!(run(false)?, run(true)?);
    Ok(())
}
#[test]
fn what_went_on_still_follows_its_controls_and_its_keyboard() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    let mut keys = Keys::new()?;
    let other = second(&mut keys, vec![]);
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks[keys.synth].inserts = vec![Insert::new("trim")];
    keys.room.studio.ears.stale();
    keys.room.step(FADED);
    let loud = |k: &mut Keys| {
        k.room.step(FADED);
        whole(k, 20).iter().fold(0f32, |m, x| m.max(x.abs()))
    };
    keys.play([0x90, 60, 100]);
    let full = loud(&mut keys);
    assert!(full > 0.);
    for n in 0..4 {
        keys.room.press(other, arm::Press::Record);
        keys.room.step(FADED);
        // The plug-in, then the fader.
        let gain = spec("trim").unwrap().params.iter().find(|p| p.id == "gain");
        for db in [-12., 0.] {
            let doc = keys.room.studio.doc.as_mut().unwrap();
            doc.tracks[keys.synth].inserts[0].set(gain.unwrap(), db);
            keys.room.studio.update_inserts();
            let now = loud(&mut keys);
            assert!((now < full * 0.5) == (db < 0.), "{n} {db}: {now} {full}");
        }
        // One more key, and only that one ends.
        keys.play([0x90, 72, 100]);
        assert!(loud(&mut keys) > full * 1.1, "{n}");
        keys.play([0x80, 72, 0]);
        assert!((loud(&mut keys) - full).abs() < full * 0.05, "{n}");
    }
    // The track that sounds is the one that goes, beside one that stays.
    keys.room.press(other, arm::Press::Record);
    keys.room.step(FADED);
    assert!(keys.sounds());
    keys.room.press(keys.synth, arm::Press::Record);
    assert!(keys.silent());
    keys.room.press(keys.synth, arm::Press::Record);
    assert!(keys.silent());
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds());
    keys.play([0x80, 60, 0]);
    assert!(keys.silent());
    Ok(())
}
#[test]
fn a_control_that_was_turned_does_not_end_a_note_later() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    let run = |arms: bool| -> Result<Vec<f32>> {
        let mut keys = Keys::new()?;
        let other = second(&mut keys, vec![]);
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].inserts = vec![Insert::new("trim")];
        keys.room.studio.ears.stale();
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        // The plug-in and the fader, both while the note is held.
        let gain = spec("trim").unwrap().params.iter().find(|p| p.id == "gain");
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].inserts[0].set(gain.unwrap(), -6.);
        let mut next = doc.tracks[keys.synth].clone();
        next.gain *= 0.5;
        keys.room.studio.update_inserts();
        keys.room
            .studio
            .answer(keys.synth, tracks::Ask::Mix(Box::new(next)));
        let mut out = whole(&mut keys, 2 * FADED);
        for _ in 0..2 {
            if arms {
                keys.room.press(other, arm::Press::Record);
            }
            out.extend(whole(&mut keys, 30));
        }
        assert!(keys.sounds());
        Ok(out)
    };
    assert_eq!(run(false)?, run(true)?);
    Ok(())
}
#[test]
fn a_note_goes_on_behind_a_change_of_what_all_wait_for() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let mut keys = Keys::new()?;
    keys.room.press(keys.synth, arm::Press::Timing);
    // This one makes all others wait.
    let other = second(&mut keys, vec![Insert::new("limiter")]);
    keys.room.studio.ears.stale();
    keys.room.step(FADED);
    keys.play([0x90, 60, 100]);
    keys.room.step(FADED);
    for _ in 0..2 {
        keys.room.press(other, arm::Press::Record);
        let out = whole(&mut keys, FADED);
        // It fades to nothing and comes back from there, and nothing jumps.
        let usual = whole(&mut keys, FADED);
        let peak = |s: &[f32]| s.iter().fold(0f32, |m, x| m.max(x.abs()));
        let full = peak(&usual);
        let quiet = |s: &[f32]| s.windows(32).position(|w| peak(w) < full * 0.08);
        assert!(full > 0. && quiet(&usual).is_none());
        let from = quiet(&out).expect("no way down to silence");
        let rest = &out[from..];
        let back = rest.iter().position(|x| x.abs() >= full * 0.08).unwrap();
        assert!(peak(&out[from - 32..from]) < full * 0.3);
        assert!(peak(&rest[back..back + 32]) < full * 0.3);
    }
    keys.play([0x80, 60, 0]);
    assert!(keys.silent());
    Ok(())
}
#[test]
fn many_changes_at_once_leave_no_note_behind() -> Result<()> {
    let mut keys = Keys::new()?;
    let other = second(&mut keys, vec![]);
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks[other].props.listen = Listen::default();
    keys.room.studio.ears.stale();
    let mut seed = 7u32;
    let mut random = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % n
    };
    for _ in 0..400 {
        let key = 48 + random(12) as u8;
        match random(6) {
            0 => keys.room.press(other, arm::Press::Record),
            1 => keys.room.press(keys.synth, arm::Press::Record),
            2 | 3 => keys.play([0x90, key, 100]),
            4 => keys.play([0x80, key, 0]),
            _ => keys.play([0xb0, 64, random(2) as u8 * 127]),
        }
        // Often before the last strips have come in.
        let blocks = random(4) as usize;
        keys.room.step(blocks);
    }
    keys.play([0xb0, 64, 0]);
    for key in 48..60 {
        keys.play([0x80, key, 0]);
    }
    assert!(keys.silent());
    Ok(())
}
#[test]
fn what_is_on_its_way_while_strips_change_arrives() -> Result<()> {
    let mut keys = Keys::new()?;
    let other = second(&mut keys, vec![]);
    keys.room.studio.ears.stale();
    keys.room.step(FADED);
    for _ in 0..4 {
        // Played for the strips before, and taken by those that follow.
        keys.room.press(other, arm::Press::Record);
        keys.play([0x90, 60, 100]);
        keys.room.step(FADED);
        assert!(keys.sounds());
        keys.room.press(other, arm::Press::Record);
        keys.play([0x80, 60, 0]);
        assert!(keys.silent());
    }
    Ok(())
}
#[test]
fn an_input_is_heard_once_while_another_track_is_armed() -> Result<()> {
    let run = |arms: bool| -> Result<Vec<f32>> {
        let mut keys = Keys::new()?;
        let other = second(&mut keys, vec![]);
        keys.room.studio.doc.as_mut().unwrap().tracks[1].mute = false;
        keys.room.studio.ears.stale();
        keys.room.press(1, arm::Press::Record);
        keys.room.step(FADED);
        let mut out = vec![];
        for _ in 0..3 {
            if arms {
                keys.room.press(other, arm::Press::Record);
            }
            out.extend(whole(&mut keys, 30));
        }
        Ok(out)
    };
    let (alone, beside) = (run(false)?, run(true)?);
    assert!(alone.iter().all(|x| *x != 0.));
    assert_eq!(alone, beside);
    Ok(())
}
#[test]
fn a_held_note_waits_for_nobody_while_the_output_is_behind() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let run = |changes: bool| -> Result<Vec<f32>> {
        let mut keys = Keys::new()?;
        let other = second(&mut keys, vec![]);
        keys.room.studio.ears.stale();
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        let mut out = whole(&mut keys, 20);
        // More changes than can be on their way, with no block between them.
        for n in 0..6 {
            if changes {
                if n == 0 {
                    keys.room.press(other, arm::Press::Record);
                }
                let doc = keys.room.studio.doc.as_mut().unwrap();
                doc.tracks[other].inserts = vec![Insert::new("trim"); n % 3];
                keys.room.studio.ears.stale();
            }
            keys.room.studio.poll_playback(&keys.room.ctx.clone());
        }
        if changes {
            let sound = keys.room.studio.ears.sound.as_ref().unwrap();
            assert!(sound.stale && sound.right.contains(&keys.synth));
        }
        out.extend(whole(&mut keys, 2 * FADED));
        let sound = keys.room.studio.ears.sound.as_ref().unwrap();
        assert!(!sound.stale);
        keys.play([0x80, 60, 0]);
        assert!(keys.silent());
        Ok(out)
    };
    assert!(run(false)? == run(true)?);
    // A change of the track itself ends what it holds, even if there is no room
    // for its new strips and the window hangs from then on.
    let mut keys = Keys::new()?;
    let other = second(&mut keys, vec![]);
    keys.room.studio.ears.stale();
    keys.room.step(FADED);
    keys.play([0x90, 60, 100]);
    keys.room.step(20);
    keys.room.press(other, arm::Press::Record);
    for (track, count) in [(other, 1), (other, 2), (keys.synth, 1)] {
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[track].inserts = vec![Insert::new("trim"); count];
        keys.room.studio.ears.stale();
        keys.room.studio.poll_playback(&keys.room.ctx.clone());
    }
    assert!(keys.room.studio.ears.sound.as_ref().unwrap().stale);
    keys.room.stall(FADED);
    assert!(keys.room.stall(1).iter().all(|x| *x == 0.));
    Ok(())
}
#[test]
fn a_key_is_heard_at_once_while_another_track_leaves() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let run = |leaves: bool| -> Result<Vec<f32>> {
        let mut keys = Keys::new()?;
        // All others wait for this one, and what leaves has to come through.
        let slow = second(&mut keys, vec![Insert::new("limiter")]);
        let other = second(&mut keys, vec![]);
        keys.room.studio.ears.stale();
        for track in [slow, other] {
            keys.room.press(track, arm::Press::Record);
        }
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        let mut out = whole(&mut keys, 20);
        if leaves {
            keys.room.press(other, arm::Press::Record);
        }
        keys.room.studio.poll_playback(&keys.room.ctx.clone());
        keys.play([0x90, 67, 100]);
        keys.play([0x80, 60, 0]);
        out.extend(whole(&mut keys, FADED));
        keys.play([0x80, 67, 0]);
        assert!(keys.silent());
        Ok(out)
    };
    assert!(run(false)? == run(true)?);
    Ok(())
}
#[test]
fn a_track_that_waits_for_none_follows_its_controls_meanwhile() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    // Others wait for room, or their strips cannot be made at all.
    for fails in [false, true] {
        let mut keys = Keys::new()?;
        let other = second(&mut keys, vec![]);
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].inserts = vec![Insert::new("trim")];
        keys.room.studio.ears.stale();
        keys.room.press(other, arm::Press::Record);
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        keys.room.step(FADED);
        let loud = |k: &mut Keys| {
            k.room.stall(20);
            let out = (0..20).flat_map(|_| k.room.stall(1)).collect::<Vec<_>>();
            out.iter().fold(0f32, |m, x| m.max(x.abs()))
        };
        let full = loud(&mut keys);
        assert!(full > 0.01);
        let changes = if fails { vec!["gone"] } else { vec!["trim"; 3] };
        for name in changes {
            let doc = keys.room.studio.doc.as_mut().unwrap();
            doc.tracks[other].inserts.push(Insert::new(name));
            keys.room.studio.ears.stale();
            keys.room.studio.poll_playback(&keys.room.ctx.clone());
        }
        let sound = |k: &Keys| k.room.studio.ears.sound.as_ref().unwrap().stale;
        assert!(sound(&keys));
        assert_eq!(keys.room.studio.ears.unmade.is_some(), fails);
        // Its plug-in, its mute and its meter, while the note is held.
        let gain = spec("trim").unwrap().params.iter().find(|p| p.id == "gain");
        for db in [-20., 0.] {
            let doc = keys.room.studio.doc.as_mut().unwrap();
            doc.tracks[keys.synth].inserts[0].set(gain.unwrap(), db);
            keys.room.studio.update_inserts();
            assert_eq!(loud(&mut keys) < full * 0.5, db < 0., "{fails} {db}");
        }
        for mute in [true, false] {
            let doc = keys.room.studio.doc.as_mut().unwrap();
            doc.tracks[keys.synth].mute = mute;
            keys.room.studio.mix();
            assert_eq!(loud(&mut keys) == 0., mute, "{fails}");
        }
        assert!(sound(&keys));
        // It goes on once the others are there, or have been mended.
        if fails {
            let doc = keys.room.studio.doc.as_mut().unwrap();
            doc.tracks[other].inserts.clear();
            keys.room.studio.ears.stale();
        }
        keys.room.step(FADED);
        assert!(!sound(&keys) && keys.sounds());
        assert!(keys.room.level(keys.synth)[0][0] > 0.);
        keys.play([0x80, 60, 0]);
        assert!(keys.silent());
    }
    Ok(())
}
/// Two instruments that sound, the first of them with a note held, and whether
/// changes find no room or cannot be made at all.
fn waiting(change: &dyn Fn(&mut Session, usize), fails: bool) -> Result<(Keys, usize)> {
    use brotools_engine::plugins::Insert;
    let mut keys = Keys::new()?;
    let other = second(&mut keys, vec![]);
    let synth = keys.synth;
    change(keys.room.studio.doc.as_mut().unwrap(), synth);
    keys.room.studio.ears.stale();
    keys.room.press(other, arm::Press::Record);
    keys.room.step(FADED);
    keys.play([0x90, 60, 100]);
    keys.room.step(FADED);
    let changes = if fails { vec!["gone"] } else { vec!["trim"; 3] };
    for name in changes {
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[other].inserts.push(Insert::new(name));
        keys.room.studio.ears.stale();
        keys.room.studio.poll_playback(&keys.room.ctx.clone());
    }
    assert!(keys.room.studio.ears.sound.as_ref().unwrap().stale);
    Ok((keys, other))
}
/// How loud it is while the window does nothing.
fn hung(keys: &mut Keys) -> f32 {
    keys.room.stall(20);
    let out = (0..20).flat_map(|_| keys.room.stall(1)).collect::<Vec<_>>();
    out.iter().fold(0f32, |m, x| m.max(x.abs()))
}
#[test]
fn a_plug_in_turned_right_after_another_change_ends_no_note() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    let gain = spec("trim").unwrap().params.iter().find(|p| p.id == "gain");
    for fails in [false, true] {
        let trim =
            |d: &mut Session, synth: usize| d.tracks[synth].inserts = vec![Insert::new("trim")];
        let (mut keys, other) = waiting(&trim, fails)?;
        // No frame of the window comes between the two.
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[other].inserts.push(Insert::new("trim"));
        keys.room.studio.ears.stale();
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].inserts[0].set(gain.unwrap(), -20.);
        keys.room.studio.update_inserts();
        keys.room.studio.poll_playback(&keys.room.ctx.clone());
        let quiet = hung(&mut keys);
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].inserts[0].set(gain.unwrap(), 0.);
        keys.room.studio.update_inserts();
        let full = hung(&mut keys);
        assert!(quiet > 0. && quiet < full * 0.2, "{fails} {quiet} {full}");
        // So it is with settings that come with a whole session, as by undo.
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].inserts[0].set(gain.unwrap(), -20.);
        doc.tracks[other].inserts.clear();
        keys.room.studio.ears.stale();
        keys.room.step(FADED);
        let quiet = hung(&mut keys);
        assert!(quiet > 0. && quiet < full * 0.2, "{fails} {quiet} {full}");
        keys.play([0x80, 60, 0]);
        assert!(keys.silent());
    }
    Ok(())
}
#[test]
fn a_changed_bus_is_muted_while_its_strips_wait() -> Result<()> {
    use brotools_engine::plugins::Insert;
    for fails in [false, true] {
        let through = |doc: &mut Session, synth: usize| {
            doc.tracks.push(Track::auxiliary("Hall".into()));
            doc.tracks[synth].routing.output = Some("Hall".into());
        };
        let (mut keys, _) = waiting(&through, fails)?;
        assert!(hung(&mut keys) > 0.01);
        let doc = keys.room.studio.doc.as_mut().unwrap();
        let hall = doc.tracks.len() - 1;
        doc.tracks[hall].inserts = vec![Insert::new("trim")];
        doc.tracks[hall].mute = true;
        keys.room.studio.ears.stale();
        // Nothing may hold the change up for longer than it takes to make it.
        if !fails {
            for _ in 0..2 {
                let doc = keys.room.studio.doc.as_mut().unwrap();
                doc.tracks[hall].inserts.push(Insert::new("trim"));
                keys.room.studio.ears.stale();
                keys.room.studio.poll_playback(&keys.room.ctx.clone());
            }
        }
        keys.room.studio.poll_playback(&keys.room.ctx.clone());
        assert_eq!(hung(&mut keys), 0., "{fails}");
        // The note is still there.
        keys.room.studio.doc.as_mut().unwrap().tracks[hall].mute = false;
        keys.room.studio.mix();
        keys.room.step(FADED);
        assert!(hung(&mut keys) > 0.01, "{fails}");
        keys.play([0x80, 60, 0]);
        assert!(keys.silent());
    }
    Ok(())
}
#[test]
fn settings_never_reach_the_plug_in_that_had_the_place_before() -> Result<()> {
    use brotools_engine::plugins::{Insert, spec};
    let gain = spec("trim").unwrap().params.iter().find(|p| p.id == "gain");
    // Two on a bus, of which the first goes while others wait.
    let through = |doc: &mut Session, synth: usize| {
        let mut hall = Track::auxiliary("Hall".into());
        let mut low = Insert::new("trim");
        low.set(gain.unwrap(), -20.);
        hall.inserts = vec![Insert::new("trim"), low];
        doc.tracks.push(hall);
        doc.tracks[synth].routing.output = Some("Hall".into());
    };
    let (mut keys, _) = waiting(&through, true)?;
    let before = hung(&mut keys);
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks.last_mut().unwrap().inserts.remove(0);
    keys.room.studio.ears.stale();
    keys.room.studio.poll_playback(&keys.room.ctx.clone());
    keys.room.studio.update_inserts();
    let after = hung(&mut keys);
    assert!(
        before > 0. && (after / before - 1.).abs() < 0.05,
        "{before} {after}"
    );
    Ok(())
}
#[test]
fn a_track_never_gets_the_note_of_one_that_looks_the_same() -> Result<()> {
    let mut keys = Keys::new()?;
    let other = second(&mut keys, vec![]);
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks[other].name = doc.tracks[keys.synth].name.clone();
    doc.tracks[other].props.listen = Listen::default();
    doc.mark_tracks();
    keys.room.studio.ears.stale();
    keys.room.step(FADED);
    // Only the first of them is armed by now, and holds it.
    keys.play([0x90, 60, 100]);
    keys.room.step(FADED);
    keys.room.press(other, arm::Press::Record);
    keys.room.step(FADED);
    assert!(keys.sounds());
    // Nothing but their marks tells that they changed places.
    let doc = keys.room.studio.doc.as_mut().unwrap();
    doc.tracks.swap(keys.synth, other);
    keys.room.studio.ears.stale();
    assert!(keys.silent());
    Ok(())
}
#[test]
fn a_bus_is_muted_in_strips_whose_successors_are_on_their_way() -> Result<()> {
    use brotools_engine::plugins::Insert;
    // Blocks until the mute is through, alone and with changes on their way.
    let run = |changes: bool| -> Result<usize> {
        let mut keys = Keys::new()?;
        // Whatever leaves has to come through this one first.
        let slow = second(&mut keys, vec![Insert::new("limiter"); 8]);
        let other = second(&mut keys, vec![]);
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[slow].name = "Slow".into();
        doc.tracks.push(Track::auxiliary("Hall".into()));
        let hall = doc.tracks.len() - 1;
        doc.tracks[keys.synth].routing.output = Some("Hall".into());
        keys.room.studio.ears.stale();
        for track in [slow, other] {
            keys.room.press(track, arm::Press::Record);
        }
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        keys.room.step(FADED);
        if changes {
            // One track leaves, and another change is sent right behind.
            keys.room.press(other, arm::Press::Record);
            keys.room.studio.poll_playback(&keys.room.ctx.clone());
            keys.room.stall(1);
            let doc = keys.room.studio.doc.as_mut().unwrap();
            doc.tracks[hall].inserts = vec![Insert::new("trim")];
            keys.room.studio.ears.stale();
            keys.room.studio.poll_playback(&keys.room.ctx.clone());
            let ears = &keys.room.studio.ears;
            assert!(!ears.sound.as_ref().unwrap().stale && ears.past.len() > 1);
        }
        // The bus that sounds is not the last one that was made.
        assert!(keys.room.stall(1).iter().any(|x| *x != 0.));
        keys.room.studio.doc.as_mut().unwrap().tracks[hall].mute = true;
        keys.room.studio.mix();
        let sounds = |k: &mut Keys| k.room.stall(1).iter().any(|x| *x != 0.);
        let blocks = (0..FADED).take_while(|_| sounds(&mut keys)).count();
        assert!((0..FADED).all(|_| !sounds(&mut keys)));
        Ok(blocks)
    };
    let (alone, behind) = (run(false)?, run(true)?);
    assert!(alone > 0 && behind <= alone, "{alone} {behind}");
    Ok(())
}
#[test]
fn a_held_note_goes_on_for_as_long_as_anything_has_its_track_heard() -> Result<()> {
    use arm::Press;
    // Another track is followed, armed and monitored, and nobody plays on it.
    let run = |held: usize, changes: bool, playing: bool| -> Result<Vec<f32>> {
        let mut keys = monitored()?;
        let (synth, other) = (keys.synth, second(&mut keys, vec![]));
        keys.room.studio.ears.stale();
        keys.room.studio.preferences.monitor = true;
        let chosen = |on: &[usize]| on.iter().copied().collect::<BTreeSet<_>>();
        match held {
            0 => keys.room.press(synth, Press::Record),
            1 => keys.room.press(synth, Press::Input),
            _ => {}
        }
        keys.room.studio.choose(chosen(&[synth]));
        if playing {
            keys.room.studio.doc.as_mut().unwrap().minimum_frames = Some(20 * u64::from(RATE));
            keys.room.studio.end = 20 * u64::from(RATE);
            keys.room.play()?;
        }
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        let mut out = whole(&mut keys, 20);
        for n in 0..8 {
            if changes {
                match (n, held) {
                    // The selection goes and comes back. Without another switch
                    // it is what the note hangs on, and stays on its track.
                    (0 | 2, 0 | 1) => keys.room.studio.choose(chosen(&[other])),
                    (1 | 3, _) => keys.room.studio.choose(chosen(&[synth])),
                    (0 | 2, _) => keys.room.studio.choose(chosen(&[synth, other])),
                    // Whatever takes over from the last switch is heard as well.
                    (4, 0) => keys.room.press(synth, Press::Input),
                    (4, _) => keys.room.press(synth, Press::Record),
                    (5, 0) => keys.room.press(synth, Press::Record),
                    (5, 1) => keys.room.press(synth, Press::Input),
                    (5, _) => keys.room.studio.choose(chosen(&[other])),
                    (6, _) => keys.room.press(other, Press::Input),
                    _ => keys.room.press(other, Press::Record),
                }
            }
            out.extend(whole(&mut keys, 20));
        }
        assert_eq!(keys.room.studio.playback.is_some(), playing);
        if changes {
            // The last one goes, and the note with it.
            keys.room.studio.choose(chosen(&[]));
            let armed = keys.room.studio.arm.keys().contains(&synth);
            keys.room.step(4);
            assert!(keys.sounds());
            match armed {
                true => keys.room.press(synth, Press::Record),
                false => keys.room.press(synth, Press::Input),
            }
        } else {
            keys.play([0x80, 60, 0]);
        }
        assert!(keys.silent(), "{held}");
        Ok(out)
    };
    for playing in [false, true] {
        let alone = run(0, false, playing)?;
        assert!(alone.iter().any(|x| x.abs() > 0.01));
        for held in 0..3 {
            assert!(run(held, true, playing)? == alone, "{held} {playing}");
        }
    }
    Ok(())
}
#[test]
fn a_monitored_track_lets_go_like_an_armed_one() -> Result<()> {
    // Selected or monitored, with playback that stops, and another session.
    for follow in [false, true] {
        let mut keys = monitored()?;
        match follow {
            true => {
                keys.room.studio.preferences.monitor = true;
                keys.room.studio.choose([keys.synth].into());
            }
            false => keys.room.press(keys.synth, arm::Press::Input),
        }
        keys.room.play()?;
        keys.room.step(4);
        keys.play([0x90, 60, 100]);
        assert!(keys.sounds());
        keys.room.studio.end_playback("Stopped");
        assert!(keys.silent());
        // It is heard again with the next key.
        keys.play([0x90, 62, 100]);
        assert!(keys.sounds());
        // One that can play no more ends its note.
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[keys.synth].props.inactive = true;
        keys.room.studio.ears.stale();
        assert!(keys.silent());
        // Both kinds of switch start afresh, but not the option.
        keys.room.studio.arm.reset();
        assert_eq!(keys.room.studio.arm.any(), [false; 2]);
        assert_eq!(keys.room.studio.preferences.monitor, follow);
    }
    Ok(())
}
#[test]
fn two_monitored_tracks_hear_the_same_keyboard() -> Result<()> {
    let loud = |both: bool| -> Result<f32> {
        let mut keys = monitored()?;
        let other = second(&mut keys, vec![]);
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.tracks[other].props.listen = Listen::default();
        keys.room.studio.ears.stale();
        keys.room.press(keys.synth, arm::Press::Input);
        if both {
            keys.room.press(other, arm::Press::Input);
        }
        keys.room.step(FADED);
        keys.play([0x90, 60, 100]);
        keys.room.step(FADED);
        let out = whole(&mut keys, 20);
        Ok(out.iter().fold(0., |m, x| x.abs().max(m)))
    };
    let share = loud(true)? / loud(false)?;
    assert!((share - 2.).abs() < 0.02, "{share}");
    Ok(())
}
#[test]
fn opening_a_session_again_ends_its_monitoring() -> Result<()> {
    let mut keys = monitored()?;
    let path = keys.room._dir.path().join("Again.brotools");
    keys.room.studio.doc.as_ref().unwrap().save_new(&path)?;
    keys.room.studio.saved = keys.room.studio.doc.clone();
    keys.room.studio.run(Action::Open(path.clone()))?;
    keys.room.step(4);
    keys.room.press(keys.synth, arm::Press::Input);
    keys.room.step(4);
    keys.play([0x90, 60, 100]);
    assert!(keys.sounds() && !keys.silent());
    // An edit leaves it on.
    let doc = keys.room.studio.doc.clone().unwrap();
    let pool = keys.room.studio.pool.clone();
    keys.room.studio.refresh(doc, path.clone(), pool)?;
    assert!(keys.room.studio.arm.any()[1]);
    // It is the same file with the same tracks, and the key is still down.
    keys.room.studio.saved = keys.room.studio.doc.clone();
    keys.room.studio.run(Action::Open(path))?;
    keys.room.studio.choose(BTreeSet::new());
    assert!(!keys.room.studio.arm.any()[1]);
    assert!(keys.silent());
    keys.play([0x90, 62, 100]);
    assert!(!keys.sounds());
    Ok(())
}
#[test]
fn step_input_has_the_keyboard_from_its_first_frame() -> Result<()> {
    // The page comes, or it is there and Enable is ticked.
    for ticked in [false, true] {
        let mut keys = monitored()?;
        keys.room.studio.preferences.monitor = true;
        keys.room.studio.choose([keys.synth].into());
        keys.room.step(4);
        let ctx = keys.room.ctx.clone();
        if ticked {
            keys.room.studio.step_input(&ctx, None, false);
        }
        keys.play([0x90, 60, 100]);
        assert!(keys.sounds() && !keys.silent());
        keys.room.studio.editing.steps.pretend_on(true);
        keys.room.studio.step_input(&ctx, None, false);
        // No other frame comes in between.
        keys.play([0x90, 62, 100]);
        keys.room.stall(FADED);
        assert!(keys.room.stall(1).iter().all(|x| *x == 0.), "{ticked}");
        // Once it is off, the selected track has the keyboard again at once.
        keys.room.studio.editing.steps.pretend_on(false);
        keys.room.studio.step_input(&ctx, None, false);
        keys.play([0x90, 64, 100]);
        assert!(keys.room.stall(2).iter().any(|x| *x != 0.), "{ticked}");
    }
    Ok(())
}
#[test]
fn a_note_beside_the_switch_goes_to_one_place() -> Result<()> {
    // The page comes, or it is there and Enable is ticked.
    for ticked in [false, true] {
        let mut keys = monitored()?;
        let other = second(&mut keys, vec![]);
        let studio = &mut keys.room.studio;
        let (path, pool) = (studio.path.clone(), studio.pool.clone());
        studio.refresh(studio.doc.clone().unwrap(), path, pool)?;
        studio.preferences.monitor = true;
        studio.choose([keys.synth].into());
        keys.room.step(4);
        let ctx = keys.room.ctx.clone();
        let studio = &mut keys.room.studio;
        studio.editing.steps.pretend_to(studio.surfaces.ids[other]);
        if ticked {
            studio.step_input(&ctx, None, false);
        }
        let notes = |s: &Studio| {
            let midi = s.doc.as_ref().unwrap().tracks[other].midi.as_ref();
            let on = midi.unwrap().events.iter().filter(|e| e.status >> 4 == 9);
            on.count()
        };
        let message = |bytes: &[u8]| {
            let now = Instant::now();
            brotools_surface::keys::Message::new("Upper", now, bytes).unwrap()
        };
        let before = notes(studio);
        // The selected track has sounded these, and the window looks at them only now.
        let played = [message(&[0x90, 60, 100]), message(&[0x80, 60, 0])];
        studio.editing.steps.hear(played.into());
        studio.editing.steps.pretend_on(true);
        studio.step_input(&ctx, None, false);
        assert_eq!(notes(studio), before, "{ticked}");
        for bytes in [[0x90, 62, 100], [0x80, 62, 0]] {
            studio.editing.steps.hear(vec![message(&bytes)]);
            studio.step_input(&ctx, None, false);
        }
        assert_eq!(notes(studio), before + 1, "{ticked}");
        // The window goes on as usual, for longer than an idle output stays open.
        keys.room.step(4);
        thread::sleep(REST);
        keys.room.step(4);
        keys.room.studio.editing.steps.pretend_on(false);
        keys.room.studio.step_input(&ctx, None, false);
        keys.play([0x90, 64, 100]);
        assert!(keys.room.stall(2).iter().any(|x| *x != 0.), "{ticked}");
    }
    Ok(())
}
#[test]
fn a_recording_to_a_file_of_its_own_lets_go_of_the_keys() -> Result<()> {
    for press in [arm::Press::Input, arm::Press::Record] {
        let mut keys = monitored()?;
        keys.room.press(keys.synth, press);
        keys.room.step(4);
        keys.play([0x90, 60, 100]);
        assert!(keys.sounds() && !keys.silent());
        // The window does not poll the keyboards while it records.
        keys.room.studio.end_thru();
        keys.play([0x90, 62, 100]);
        keys.room.stall(FADED);
        assert!(keys.room.stall(1).iter().all(|x| *x == 0.));
        // Afterwards, or if it could not begin, the next key is heard.
        keys.room.step(4);
        assert!(!keys.sounds());
        keys.play([0x90, 64, 100]);
        assert!(keys.sounds());
    }
    Ok(())
}
#[test]
fn the_option_to_follow_can_change_at_any_time() -> Result<()> {
    type Begin = fn(&mut Room) -> Result<()>;
    let begins: [(&str, Begin); 3] = [
        ("stopped", |_| Ok(())),
        ("playing", |r| r.play()),
        ("recording", |r| r.studio.record()),
    ];
    for (name, begin) in begins {
        // The first track is armed and the second is only selected. Each has
        // a channel of its own.
        let mut keys = Keys::new()?;
        let armed = keys.synth;
        let second = instrument(&mut keys.room, 480)?;
        let doc = keys.room.studio.doc.as_mut().unwrap();
        doc.minimum_frames = Some(40 * u64::from(RATE));
        doc.tracks[armed].props.listen.channel = Some(0);
        doc.tracks[second].props.listen.channel = Some(1);
        doc.tracks[second].name = "Second".into();
        keys.room.studio.ears.stale();
        keys.room.studio.selection = None;
        keys.room.studio.choose([second].into());
        keys.room.step(4);
        begin(&mut keys.room)?;
        keys.room.step(FADED);
        keys.play([0x91, 60, 100]);
        assert!(!keys.sounds(), "{name}");
        keys.play([0x81, 60, 0]);
        // It is heard from now on.
        keys.room.studio.follow_selected(true);
        keys.room.step(4);
        keys.play([0x91, 60, 100]);
        assert!(keys.sounds() && !keys.silent(), "{name}");
        // Its note ends with the option.
        keys.room.studio.follow_selected(false);
        assert!(keys.silent(), "{name}");
        // A note of the armed track goes on, whether it is selected or not.
        keys.play([0x90, 60, 100]);
        assert!(keys.sounds(), "{name}");
        for chosen in [second, armed] {
            keys.room.studio.choose([chosen].into());
            for on in [true, false] {
                keys.room.studio.follow_selected(on);
                assert!(!keys.silent(), "{name} {chosen} {on}");
            }
        }
        keys.play([0x80, 60, 0]);
        assert!(keys.silent(), "{name}");
        // Neither playback nor the take minded any of it.
        let studio = &keys.room.studio;
        assert_eq!(studio.tape.live.is_some(), name == "recording", "{name}");
        assert_eq!(studio.playback.is_none(), name == "stopped", "{name}");
        assert_eq!(studio.arm.keys(), &[armed].into(), "{name}");
    }
    Ok(())
}
