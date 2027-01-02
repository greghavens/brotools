use super::tools::tests::Window;
use super::*;
use serde_json::json;

#[test]
fn alternate_filters_round_trip_and_ignore_invalid_preferences() -> Result<()> {
    use brotools_engine::{MatchCriteria, MatchTime};
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    let rules = MatchCriteria {
        recorded: true,
        time: MatchTime::Within,
        family: true,
        rating: true,
        name: false,
    };
    studio.keep_match_rules(rules);
    let mut read = Preferences {
        file: Some(file.clone()),
        ..Default::default()
    };
    read.load(&mut Default::default(), &mut false, &mut Default::default());
    assert_eq!(read.match_rules, rules);
    let preset = dir.path().join("Dialog.json");
    save_preset(&preset, &rules)?;
    assert_eq!(load_preset::<MatchCriteria>(&preset)?, rules);
    assert!(save_preset(&preset, &MatchCriteria::default()).is_err());
    let mut older = json!(rules);
    older.as_object_mut().unwrap().remove("recorded");
    let loaded: MatchCriteria = serde_json::from_value(older)?;
    assert!(!loaded.recorded);
    assert!(loaded.rating && loaded.family);
    let mut newer = json!(rules);
    newer["future"] = true.into();
    std::fs::write(&preset, newer.to_string())?;
    assert!(load_preset::<MatchCriteria>(&preset).is_err());
    std::fs::write(
        file,
        json!({"editing":{"match_alternates":newer}}).to_string(),
    )?;
    read.load(&mut Default::default(), &mut false, &mut Default::default());
    assert_eq!(read.match_rules, MatchCriteria::default());
    Ok(())
}
#[test]
fn rename_presets_keep_clip_order_and_isolate_bad_slots() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    let mut how = brotools_engine::BatchRename::default();
    how.extend.on = true;
    how.extend.prefix = Some("Gtr ".into());
    studio.keep_rename(0, (how.clone(), None));
    studio.keep_rename(7, (how.clone(), Some(false)));
    how.numbers.places = usize::MAX;
    studio.keep_rename(0, (how.clone(), Some(true)));
    let mut read = Preferences {
        file: Some(file),
        ..Default::default()
    };
    read.load(&mut Default::default(), &mut false, &mut Default::default());
    assert!(read.rename[0].is_none());
    let (saved, order) = read.rename[7].as_ref().ok_or("missing preset")?;
    assert_eq!(*order, Some(false));
    assert_eq!(saved.run(&["One"])?, ["Gtr One"]);
    Ok(())
}
fn draft(follows: bool) -> Draft {
    Draft {
        follows,
        marker: true,
        jump: false,
        disarms: false,
        mutes: false,
        scripts: false,
        keypad: Default::default(),
        monitor: false,
        send_meters: true,
        points: true,
        locations: Default::default(),
        insertion: false,
        delay_ms: false,
        zoom: Choices::default(),
        usual: Default::default(),
        coding: None,
    }
}
#[test]
fn input_delay_settings_load_independently_and_follow_live_offsets() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    std::fs::write(&file, br#"{"mixing":{"existing":"keep"}}"#)?;
    let load = || {
        let mut p = Preferences {
            file: Some(file.clone()),
            ..Default::default()
        };
        p.load(&mut Default::default(), &mut false, &mut Default::default());
        assert!(!p.usual.direct_style);
        (p.usual.compensate_keys, p.usual.compensate_inputs)
    };
    assert_eq!(load(), (true, true));
    let mut room = super::super::hear::tests::Room::new()?;
    room.studio.preferences.file = Some(file.clone());
    room.play()?;
    room.step(4);
    let mut was = draft(false);
    for (keys, inputs, offset) in [
        (false, true, 23),
        (true, true, 0),
        (true, false, 31),
        (false, false, 42),
    ] {
        let mut now = was;
        now.usual.compensate_keys = keys;
        now.usual.compensate_inputs = inputs;
        now.usual.midi_offset = offset;
        room.studio.take_preferences(was, now);
        room.step(4);
        let studio = &room.studio;
        assert_eq!(load(), (keys, inputs));
        assert_eq!(
            (studio.pool.raw_keys, studio.pool.raw_inputs),
            (!keys, !inputs)
        );
        assert_eq!(
            (studio.prepared.5, studio.prepared.6),
            (i64::from(offset), !keys)
        );
        assert!(studio.playback.is_some());
        was = now;
    }
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(stored["mixing"]["existing"], "keep");
    Ok(())
}
#[test]
fn dynamic_choices_survive_a_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    studio.turn_dynamic();
    let mut now = draft(false);
    now.jump = true;
    studio.take_preferences(draft(false), now);
    for enabled in [true, false] {
        let mut prefs = Preferences {
            file: Some(file.clone()),
            ..Default::default()
        };
        prefs.load(&mut Default::default(), &mut false, &mut Default::default());
        assert_eq!((prefs.dynamic, prefs.jump), (enabled, true));
        if enabled {
            studio.turn_dynamic();
        }
    }
    Ok(())
}
#[test]
fn what_is_chosen_comes_back_and_leaves_the_rest_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("new").join(FILE);
    let load = || {
        let mut read = (Preferences::default(), Choices::default());
        read.0.file = Some(file.clone());
        read.0
            .load(&mut read.1, &mut false, &mut Default::default());
        read
    };
    assert_eq!((load().0.follows, load().1), (false, Choices::default()));
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    let mut changed = draft(false);
    assert_eq!(load().0.locations, changed.locations);
    changed.locations = LocationOptions {
        auto: false,
        marker: false,
    };
    studio.take_preferences(draft(false), changed);
    assert_eq!(load().0.locations, changed.locations);
    studio.location_options(LocationOptions::default());
    assert_eq!(load().0.locations, LocationOptions::default());
    studio.follow_playback(true);
    assert!(load().0.follows, "{}", studio.status);
    // A newer version may know more than this one.
    let mut all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    all["operation"]["other"] = json!(7);
    all["later"] = json!([1]);
    std::fs::write(&file, all.to_string())?;
    let zoom = json!({
        "horizontal": "last used",
        "remove_range": true,
        "separate_grid": true,
        "follows_selection": true,
    });
    let mut choices = Choices::default();
    choices.read(&zoom);
    assert_ne!(choices, Choices::default());
    studio.keep_preference("editing", "zoom_toggle", choices.written());
    let (read, zoom) = load();
    assert!(read.follows && zoom == choices);
    let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(
        (&all["operation"]["other"], &all["later"]),
        (&json!(7), &json!([1]))
    );
    // What is no preference stands for none.
    for text in [
        "",
        "no",
        "[]",
        r#"{"operation": 3, "editing": {"zoom_toggle": 1}}"#,
    ] {
        std::fs::write(&file, text)?;
        let (read, zoom) = load();
        assert!(!read.follows && zoom == Choices::default(), "{text}");
        studio.status.clear();
        studio.follow_playback(true);
        assert!(load().0.follows, "{text} {}", studio.status);
    }
    Ok(())
}
#[test]
fn single_choices_are_kept_and_count_at_once() -> Result<()> {
    use brotools_engine::FadeShape::{Fast, SCurve, Slow};
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    studio.open_preferences();
    let (was, mut now) = studio.preferences.open.ok_or("not open")?;
    now.usual = Usual {
        coalesce: usual::Coalesce::Exit,
        direct_style: true,
        compensate_keys: false,
        compensate_inputs: false,
        copies: true,
        quality: brotools_engine::Quality::Best,
        tce_shift: true,
        tce_mode: brotools_engine::Elastic::Rhythmic,
        tips: false,
        latch: false,
        undo: 2,
        fades: [Fast, Slow, SCurve],
        punch: 0,
        quiet_sends: false,
        follow_pan: false,
        lights: usual::Lights::Never,
        f11: false,
        cache: 4096,
        scrubs: false,
        peaks: usual::Lights::Seconds,
        middle_c: brotools_engine::MiddleC::C5,
        midi_offset: -10_000,
        touch: 10,
        auto_match: 2_000,
        smooths: true,
        thin: None,
        backups: 3,
        gain_step: 13,
        effects_keys: true,
    };
    studio.take_preferences(was, now);
    assert_eq!(studio.preferences.usual, now.usual);
    let mut read = Preferences {
        file: Some(file),
        ..Default::default()
    };
    read.load(&mut Default::default(), &mut false, &mut Default::default());
    assert_eq!(read.usual, now.usual);
    // A light goes out, and only the last steps can be undone.
    let mut desk = Window::new()?;
    desk.studio.preferences.usual = now.usual;
    let doc = desk.studio.doc.clone().unwrap();
    (0..4).for_each(|_| desk.studio.history.record(doc.clone()));
    desk.studio.meters.hear(Some([1.; 2]));
    assert_eq!(desk.studio.meters.output.1, [true; 2]);
    desk.studio.poll_playback(&egui::Context::default());
    assert_eq!(desk.studio.history.done(), 2);
    assert_eq!(desk.studio.meters.output.1, [false; 2]);
    // Arming one track takes it from the other, and a send is heard at once.
    for i in 0..2 {
        desk.studio.arm(i, arm::Press::Record(arm::Reach::One));
    }
    assert!(!desk.studio.arm.has(0) && desk.studio.arm.has(1));
    desk.studio.rewire(mix::Wire::Bus(0))?;
    let send = desk.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0].clone();
    assert!(send.gain == 1. && send.pan.is_some());
    Ok(())
}
/// Names, colors, the time of notes, what a pass leaves and the backups.
#[test]
fn what_is_chosen_changes_what_it_is_for_and_nothing_else() -> Result<()> {
    use brotools_engine::{
        ClipCoding, Coding, GainPoint, MiddleC, Ride, Session, Thin, Track, TrackCoding,
        midi::{Event, MidiTrack},
    };
    let mut desk = Window::new()?;
    let studio = &mut desk.studio;
    let mut doc = studio.doc.clone().unwrap();
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let event = |tick, status: u8, data: &[u8]| Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
        was: None,
    };
    keys.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: vec![
            event(480, 0x90, &[60, 100]),
            event(960, 0x80, &[60, 0]),
            event(960, 0xff, &[]),
        ]
        .into(),
    });
    doc.tracks.iter_mut().for_each(|t| t.mute = true);
    doc.tracks.push(keys);
    let i = doc.tracks.len() - 1;
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
    let first = |studio: &mut Studio| -> Result<Option<usize>> {
        let doc = studio.doc.clone().unwrap();
        let mut player = doc.compile(&studio.path, &mut studio.pool)?;
        let mut out = vec![[0.; 2]; 2 * doc.sample_rate as usize];
        player.play();
        player.render(&mut out);
        Ok(out.iter().position(|f| f[0].abs() > 1e-4))
    };
    let color = |studio: &Studio| tracks::color(studio.doc.as_ref().unwrap(), i);
    let (at, own) = (first(studio)?.ok_or("silent")?, color(studio));
    assert_eq!(roll::key_name(60, false), "C3");
    let plain = serde_json::to_string(studio.doc.as_ref().unwrap())?;
    assert!(!plain.contains("coding"));
    let old: Session = serde_json::from_str(&plain)?;

    studio.preferences.file = Some(tempfile::tempdir()?.path().join(FILE));
    studio.open_preferences();
    let (was, mut now) = studio.preferences.open.ok_or("not open")?;
    now.usual.middle_c = MiddleC::C4;
    now.usual.midi_offset = 300;
    now.coding = Some(Coding {
        tracks: TrackCoding::None,
        clips: ClipCoding::Track,
    });
    studio.take_preferences(was, now);
    assert_eq!(roll::key_name(60, false), "C4");
    assert_eq!(midi_editor::key_number("c4"), Some(60));
    assert_eq!(first(studio)?, Some(at + 300));
    assert_ne!(color(studio), own);
    assert_ne!(studio.doc.as_ref(), Some(&old));
    studio.action(Action::Undo(false));
    assert_eq!((studio.doc.as_ref(), color(studio)), (Some(&old), own));

    // A hand that shakes between points that were there before.
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    let before = [0, 500, 90_000, 95_000].map(|n| point(n, 0.2 + n as f32 / 1e6));
    let mut ride = Ride::default();
    for n in 0..60u32 {
        let shakes = if n % 2 == 0 { 0.02 } else { -0.02 };
        ride.note(1_000 + u64::from(n) * 800, 0.5 + n as f32 / 200. + shakes);
    }
    let write =
        |ride: &Ride| brotools_engine::write(&(1., before.into()), ride, 1_000).map(|w| w.1);
    let raw = write(&ride)?;
    let mut smooth = ride.clone();
    smooth.smooth(4_800, None);
    let even = write(&smooth)?;
    smooth.smooth(4_800, Some(Thin::More));
    let thin = write(&smooth)?;
    let rough = |all: &[GainPoint]| {
        let inside = all.iter().filter(|p| (2_000..48_000).contains(&p.frame));
        let off = |p: &GainPoint| (p.gain - 0.5 - (p.frame - 1_000) as f32 / 160_000.).abs();
        inside.map(off).fold(0., f32::max)
    };
    assert!(rough(&even) < rough(&raw) / 2. && thin.len() < raw.len() / 4);
    for all in [&raw, &even, &thin] {
        assert!(before.iter().all(|p| all.contains(p)), "{all:?}");
    }

    // Only backups go that were made here and are still the same.
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Song.json");
    std::fs::write(dir.path().join("brotools-backup-abcdef.json"), "other")?;
    std::fs::write(&path, "0")?;
    let mut made = vec![];
    for n in 0..6 {
        let (old, new) = (n.to_string(), (n + 1).to_string());
        let (old, new) = (old.as_bytes(), new.as_bytes());
        made.push(brotools_engine::replace_keeping(
            &path, old, new, ".json", 2,
        )?);
        match n {
            // One is a session of its own by now, and another has a second name.
            0 => std::fs::write(&made[0], "A")?,
            1 => std::fs::hard_link(&made[1], dir.path().join("link"))?,
            _ => {}
        }
    }
    let left = made.iter().map(|p| std::fs::read_to_string(p).ok());
    let left = left.collect::<Vec<_>>();
    let is = |text: &str| Some(text.to_owned());
    assert_eq!(left, [is("A"), is("1"), None, None, is("4"), is("5")]);
    assert!(dir.path().join("brotools-backup-abcdef.json").exists());
    Ok(())
}
#[test]
fn midi_thru_stays_as_it_was_left() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = Some(dir.path().join(FILE));
    let load = |mut off: bool| {
        let mut read = Preferences {
            file: file.clone(),
            ..Default::default()
        };
        read.load(&mut Choices::default(), &mut off, &mut Default::default());
        off
    };
    assert!(!load(false) && load(true));
    let mut studio = Studio::default();
    studio.preferences.file = file.clone();
    for on in [false, true] {
        studio.choose_thru(on);
        assert!(studio.inputs.thru_off != on);
        assert!(load(false) != on && load(true) != on);
    }
    Ok(())
}
#[test]
fn two_windows_keep_what_the_other_has_changed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    std::fs::write(&file, r#"{"editing": {"zoom_toggle": {"later": 5}}}"#)?;
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(true);
    let mut both = [Studio::default(), Studio::default()];
    for studio in &mut both {
        studio.preferences.file = Some(file.clone());
        studio.open_preferences();
    }
    let changes: [fn(&mut Choices); 2] =
        [|c| c.collapse = !c.collapse, |c| c.own_grid = !c.own_grid];
    for (studio, change) in both.iter_mut().zip(changes) {
        let (was, mut now) = studio.preferences.open.ok_or("not open")?;
        change(&mut now.zoom);
        studio.take_preferences(was, now);
    }
    let mut zoom = Choices::default();
    let mut read = Preferences {
        file: Some(file.clone()),
        ..Default::default()
    };
    read.load(&mut zoom, &mut false, &mut Default::default());
    let mut wanted = Choices::default();
    changes.iter().for_each(|change| change(&mut wanted));
    assert_eq!(zoom, wanted);
    let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(all["editing"]["zoom_toggle"]["later"], 5);
    Ok(())
}
#[test]
fn a_preference_that_cannot_be_saved_still_counts_and_is_told() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut studio = Studio::default();
    // A folder is where the file should be.
    studio.preferences.file = Some(dir.path().to_owned());
    studio.follow_playback(true);
    assert!(studio.preferences.follows);
    assert!(studio.status.contains("not saved"), "{}", studio.status);
    Ok(())
}
#[test]
fn the_window_changes_what_was_changed_in_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut studio = Studio::default();
    studio.preferences.file = Some(dir.path().join(FILE));
    let ctx = egui::Context::default();
    // Seen as a window of its own in here.
    let at = |x: f32, y: f32| egui::pos2(x, y);
    let mut page = Page::Editing;
    let mut now = draft(false);
    let mut answers = vec![];
    // Operation, its box, Editing, OK.
    for pos in [
        at(124., 14.),
        at(22., 74.),
        at(202., 14.),
        at(160., 276.),
        at(160., 298.),
        at(502., SIZE.y - 23.),
    ] {
        for pressed in [true, false] {
            let input = egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
                ..Default::default()
            };
            for input in [Default::default(), input] {
                let _ = ctx.run(input, |ctx| {
                    let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                    panel.show(ctx, |ui| answers.extend(face(ui, &mut page, &mut now)));
                });
            }
        }
        if pos.y == 14. && pos.x < 200. {
            assert_eq!(page, Page::Operation);
        }
    }
    let mut expected = draft(true);
    expected.locations.auto = !expected.locations.auto;
    expected.locations.marker = !expected.locations.marker;
    assert_eq!((now, page), (expected, Page::Editing));
    assert_eq!(answers, [true]);
    Ok(())
}
#[test]
fn the_letter_n_belongs_to_it_only_with_keyboard_focus() -> Result<()> {
    let mut w = Window::new()?;
    let press = |w: &mut Window| {
        for pressed in [true, false] {
            w.frame(vec![egui::Event::Key {
                key: egui::Key::N,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
        w.studio.preferences.follows
    };
    assert!(!press(&mut w));
    w.studio.board.focus = focus::Focus::Commands;
    assert!(press(&mut w));
    assert!(!press(&mut w));
    Ok(())
}

#[test]
fn what_cannot_be_read_here_is_kept_to_the_letter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("preferences.json");
    let odd = r#"[18446744073709551617, 1e999, {"a, \"}": 0.10000000000000000001}]"#;
    let text = format!(
        r#" {{"operation": {{"later": {odd}, "insertion_follows_playback": false}},
        "later": {odd}, "empty": {{}}, "midi": 7}} "#
    );
    std::fs::write(&file, text)?;
    let start = || {
        let mut own = Preferences {
            file: Some(file.clone()),
            ..Default::default()
        };
        let (mut zoom, mut thru_off) = Default::default();
        own.load(&mut zoom, &mut thru_off, &mut Default::default());
        (own, thru_off)
    };
    let (own, _) = start();
    own.save("operation", "insertion_follows_playback", true.into())?;
    own.save("midi", "thru", false.into())?;
    let kept = std::fs::read_to_string(&file)?;
    assert_eq!(kept.matches(odd).count(), 2, "{kept}");
    assert!(kept.contains(r#""empty": {}"#), "{kept}");
    let (own, thru_off) = start();
    assert!(own.follows && thru_off);
    // Nonsense counts as empty.
    for bad in [
        "",
        "{",
        "{}}",
        r#"{"a": 1,}"#,
        r#"{"a" 1}"#,
        r#"{,"a": 1}"#,
        "[1]",
    ] {
        std::fs::write(&file, bad)?;
        own.save("midi", "thru", true.into())?;
        let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
        assert_eq!(all, json!({"midi": {"thru": true}}), "{bad}");
    }
    Ok(())
}
/// What a start with this file finds: the option, and whether MIDI Thru is off.
fn started(file: &Path) -> (bool, bool) {
    let mut read = Preferences {
        file: Some(file.to_owned()),
        ..Default::default()
    };
    let mut off = false;
    read.load(&mut Choices::default(), &mut off, &mut Default::default());
    (read.monitor, off)
}
#[test]
fn monitoring_the_selected_track_is_off_until_it_is_chosen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    assert!(!Studio::default().preferences.monitor);
    // No file, those of older versions, and nonsense.
    assert_eq!(started(&file), (false, false));
    for (text, off) in [
        (
            r#"{"operation": {"insertion_follows_playback": true}}"#,
            false,
        ),
        (r#"{"midi": {"thru": false}}"#, true),
        (r#"{"midi": 7}"#, false),
        (
            r#"{"midi": {"input_monitoring_follows_selected_track": "yes", "thru": false}}"#,
            true,
        ),
        (
            r#"{"midi": {"input_monitoring_follows_selected_track": null}}"#,
            false,
        ),
    ] {
        std::fs::write(&file, text)?;
        assert_eq!(started(&file), (false, off), "{text}");
        // Reading it writes nothing.
        assert_eq!(std::fs::read_to_string(&file)?, text);
    }
    Ok(())
}
#[test]
fn monitoring_the_selected_track_is_kept_beside_the_others() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let old = r#"{"operation": {"insertion_follows_playback": true}, "midi": {"thru": false, "later": 5}}"#;
    std::fs::write(&file, old)?;
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    for on in [true, false, true] {
        studio.follow_selected(on);
        assert_eq!(started(&file), (on, true), "{}", studio.status);
    }
    studio.choose_thru(true);
    assert_eq!(started(&file), (true, false));
    let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    let midi = json!({"thru": true, "later": 5, "input_monitoring_follows_selected_track": true});
    assert_eq!(
        all,
        json!({"operation": {"insertion_follows_playback": true}, "midi": midi})
    );
    // Another window that was open meanwhile changes only its own part.
    let mut other = Studio::default();
    other.preferences.file = Some(file.clone());
    other.open_preferences();
    let (was, mut now) = other.preferences.open.ok_or("not open")?;
    assert!(!was.monitor);
    now.follows = true;
    other.take_preferences(was, now);
    assert_eq!(started(&file), (true, false));
    // One that cannot be saved counts all the same, and that is told.
    studio.preferences.file = Some(dir.path().to_owned());
    studio.follow_selected(false);
    assert!(!studio.preferences.monitor && studio.status.contains("not saved"));
    Ok(())
}
#[test]
fn the_midi_page_takes_effect_with_ok_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    let ctx = egui::Context::default();
    let mut time = 0.;
    // Returns where this word is shown.
    let mut frame = |studio: &mut Studio, word: &str, events: Vec<egui::Event>| {
        time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200., 900.))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            studio.preferences_window(ctx);
        });
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == word => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
    };
    let mut click = |studio: &mut Studio, word: &str| {
        for _ in 0..3 {
            frame(studio, word, vec![]);
        }
        let pos = frame(studio, word, vec![]).unwrap_or_else(|| panic!("no {word}"));
        frame(studio, word, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let button = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(studio, word, vec![button]);
        }
    };
    let option = "MIDI Input Monitoring Follows Selected Track";
    for (answer, after) in [
        ("Cancel", false),
        ("OK", true),
        ("Cancel", true),
        ("OK", false),
    ] {
        studio.open_preferences();
        click(&mut studio, "MIDI");
        assert_eq!(studio.preferences.page, Page::Midi);
        let before = studio.preferences.monitor;
        click(&mut studio, option);
        let shown = |s: &Studio| s.preferences.open.map(|(_, now)| now.monitor);
        assert_eq!(shown(&studio), Some(!before));
        // Nothing has changed yet, and another page keeps it.
        assert_eq!(
            (studio.preferences.monitor, started(&file).0),
            (before, before)
        );
        click(&mut studio, "Editing");
        assert_eq!(shown(&studio), Some(!before));
        click(&mut studio, answer);
        assert_eq!(
            (studio.preferences.monitor, started(&file).0),
            (after, after)
        );
        assert!(studio.preferences.open.is_none());
    }
    Ok(())
}
#[test]
fn the_keypad_is_kept_and_starts_in_transport_mode() -> Result<()> {
    use keypad::{Choices as Keypad, Mode};
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let read = || {
        let mut own = Preferences {
            file: Some(file.clone()),
            ..Default::default()
        };
        let mut keypad = Keypad::default();
        own.load(&mut Choices::default(), &mut false, &mut keypad);
        (keypad, own.follows)
    };
    let first = Keypad {
        mode: Mode::Transport,
        apart: false,
        lock_percent: 800,
    };
    assert_eq!(read(), (first, false));
    std::fs::write(&file, r#"{"operation":{"numeric_keypad_mode":"shuttle"}}"#)?;
    assert_eq!(read().0.mode, Mode::Shuttle);
    // What a later version may know stays what it was here.
    std::fs::write(&file, r#"{"operation":{"numeric_keypad_mode":"future"}}"#)?;
    assert_eq!(read(), (first, false));
    let mut studio = Studio::default();
    studio.preferences.file = Some(file.clone());
    studio.follow_playback(true);
    let all: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(all["operation"]["numeric_keypad_mode"], "future");
    for bad in [49, 801] {
        std::fs::write(
            &file,
            serde_json::json!({"operation":{"shuttle_lock_percent":bad,"follows":true}})
                .to_string(),
        )?;
        assert_eq!(read().0, first);
    }
    std::fs::write(&file, all.to_string())?;
    let own = Keypad {
        mode: Mode::Classic,
        apart: true,
        lock_percent: 125,
    };
    studio.open_preferences();
    let (was, mut now) = studio.preferences.open.ok_or("not open")?;
    now.keypad = own;
    studio.take_preferences(was, now);
    assert_eq!(studio.keypad.choices, own);
    assert_eq!(read(), (own, true));
    Ok(())
}
#[test]
fn the_keypad_is_chosen_on_the_operation_page() {
    let ctx = egui::Context::default();
    let mut now = draft(false);
    let mut page = Page::Operation;
    let mut time = 0.;
    let mut click = |now: &mut Draft, word: &str| {
        let mut at = egui::Pos2::ZERO;
        for step in 0..5 {
            time += 0.05;
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let events = match step {
                2 => vec![egui::Event::PointerMoved(at)],
                3 => vec![button(true)],
                4 => vec![button(false)],
                _ => vec![],
            };
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                panel.show(ctx, |ui| {
                    face(ui, &mut page, now);
                });
            });
            let mut found = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == word => {
                    Some(t.pos + t.galley.size() / 2.)
                }
                _ => None,
            });
            // The heading of the page has one of the names too.
            at = found.next_back().unwrap_or(at);
        }
    };
    let keys = "Use Separate Play and Stop Keys";
    click(&mut now, keys);
    assert!(now.keypad.apart);
    click(&mut now, "Shuttle");
    assert!(now.keypad.mode == keypad::Mode::Shuttle);
    click(&mut now, "Classic");
    assert!(now.keypad.mode == keypad::Mode::Classic);
    // This is for Transport mode only.
    click(&mut now, keys);
    assert!(now.keypad.apart);
    click(&mut now, "Transport");
    assert!(now.keypad.mode == keypad::Mode::Transport);
}
