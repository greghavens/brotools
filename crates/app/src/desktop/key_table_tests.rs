use super::*;
use tools::tests::Window;

fn press(held: Modifiers, key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: held,
    }
}
fn told(ctx: &egui::Context, event: Event) -> Vec<Event> {
    let mut events = vec![event];
    translate(ctx, egui::ViewportId::ROOT, &mut events);
    events
}

/// Every key is in the table once and stays as it is, and one of the user's own does what the
/// old one did, which then does nothing.
#[test]
fn keys_go_by_the_table() -> Result<()> {
    let (edits, _) = edit_menus::edit_keys();
    let looks = zooming::look_keys(false);
    let tracks = board::track_keys();
    let letters = [false, true].into_iter().flat_map(|shift| {
        let held = start::START
            | if shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
        let is_done = move |key: &&Key| focus::press(**key, shift).is_some();
        Key::ALL.iter().filter(is_done).map(move |k| (held, *k))
    });
    let all = edits.iter().map(|k| (k.0, k.1));
    let all = all.chain(looks.iter().map(|k| (k.0, k.1)));
    let all = all.chain(tracks.iter().map(|k| (k.0, k.1))).chain(letters);
    for (held, key) in all {
        // Start beside Control, as an event has them.
        let mac_cmd = held.command && held.ctrl;
        let chord = Chord::new(Modifiers { mac_cmd, ..held }, key);
        let fixed = chord.holder().is_some();
        let rows = ALL.iter().filter(|r| r.chord == Some(chord)).count();
        // Another key for a playlist, and no timecode.
        let other = held == start::START && key == Key::Backslash;
        assert!(rows == 1 || fixed && rows == 0 || other, "{chord:?} {rows}");
    }
    let ctx = egui::Context::default();
    for (n, row) in ALL.iter().enumerate() {
        let same = |r: &&Row| r.id() == row.id() || r.chord.is_some() && r.chord == row.chord;
        assert_eq!(ALL.iter().filter(same).count(), 1, "{}", row.id());
        let Some(chord) = row.chord else { continue };
        assert_eq!(Chord::read(&chord.plain()), Some(chord));
        assert_eq!(Chord::new(chord.modifiers(), chord.key), chord);
        let event = press(chord.modifiers(), chord.key, true);
        let after = told(&ctx, event.clone());
        told(&ctx, press(chord.modifiers(), chord.key, false));
        assert!(row.run.is_some() || after == [event], "{n} {}", row.id());
    }

    let find = |name: &str| {
        ALL.iter()
            .position(|r| r.name == name)
            .ok_or("no such command")
    };
    let (lock, rolls) = (find("Edit Lock/Unlock")?, find("Pre/Post-Roll")?);
    let own = Chord::read("Ctrl+Alt+Win+9").ok_or("no key")?;
    let mut keys = Own::default();
    keys.give(lock, Some(own));
    keys.give(rolls, Chord::read("F14"));
    keys.give(find("Transport")?, Chord::read("Ctrl+L"));
    keys.give(find("Nudge Contents Earlier")?, Chord::read("F13"));
    assert!(keys.clashes(lock).is_empty());
    let keys = Own::read(keys.write())?.0;
    let mut window = Window::new()?;
    window.studio.preferences.keys = Arc::new(keys);
    publish(&window.ctx, &window.studio.preferences.keys);
    assert_eq!(
        shown(&window.ctx, "Edit Lock/Unlock", "Ctrl+L"),
        own.shown()
    );
    let strike = |window: &mut Window, held, key| {
        for down in [true, false] {
            let events = told(&window.ctx, press(held, key, down));
            window.frame(events);
        }
    };
    window.studio.select_all();
    let locked = |w: &Window| {
        w.studio
            .doc
            .iter()
            .any(|d| d.tracks[0].clips[0].props.lock.edit)
    };
    strike(&mut window, own.modifiers(), own.key);
    assert!(locked(&window));
    // The old key has another command now.
    strike(
        &mut window,
        Chord::new(Modifiers::COMMAND, Key::L).modifiers(),
        Key::L,
    );
    assert!(locked(&window) && window.studio.floats.transport);
    let on = window.studio.rolls.on;
    strike(
        &mut window,
        Chord::new(Modifiers::COMMAND, Key::K).modifiers(),
        Key::K,
    );
    assert_eq!(window.studio.rolls.on, on);
    strike(&mut window, Modifiers::NONE, Key::F14);
    assert_ne!(window.studio.rolls.on, on);
    strike(&mut window, own.modifiers(), own.key);
    assert!(!locked(&window));
    // What is in a clip moves, and the clip with its fades stays.
    window.studio.nudge.own = Some(rulers::Units::Samples);
    window.studio.nudge.set(nudge::Value::Samples(1_000));
    window.studio.arrange("", |d| {
        let clip = &mut d.tracks[0].clips[0];
        (clip.start, clip.offset, clip.frames) = (10_000, 5_000, 42_000);
        clip.fades = Some(brotools_engine::Fades {
            first: 5_000,
            end: 47_000,
            fade_in: 100,
            fade_out: 200,
            in_shape: Default::default(),
            out_shape: Default::default(),
        });
        Ok(())
    })?;
    window.studio.pick_clip(0, 0);
    let places = |w: &Window| {
        let clip = w.studio.doc.iter().map(|d| &d.tracks[0].clips[0]);
        let all = clip.map(|c| (c.start, c.offset, c.frames, c.fades.map(|f| f.first)));
        all.collect::<Vec<_>>()
    };
    strike(&mut window, Modifiers::NONE, Key::F13);
    assert_eq!(places(&window), [(10_000, 6_000, 42_000, Some(6_000))]);
    // The recording ends there.
    strike(&mut window, Modifiers::NONE, Key::F13);
    assert_eq!(places(&window), [(10_000, 6_000, 42_000, Some(6_000))]);

    // One press is one decision, whatever is held or what the key is called as it ends.
    let chord = |text: &str| Chord::read(text).ok_or("no key");
    let mut keys = Own::default();
    let (cancel, save) = (find("Cancel Recording")?, find("Save")?);
    keys.give(cancel, Some(chord("F13")?));
    keys.give(save, Some(chord("Ctrl+.")?));
    publish(&ctx, &Arc::new(keys.clone()));
    let held = chord("Ctrl+.")?.modifiers();
    for (held, down) in [(held, true), (Modifiers::NONE, true), (held, false)] {
        let after = told(&ctx, press(held, Key::Period, down));
        let is_save =
            |e: &Event| matches!(e, Event::Key { key: Key::S, pressed, .. } if *pressed == down);
        assert!(after.len() == 1 && is_save(&after[0]), "{after:?}");
    }
    // While something is typed, a take is not given up by a key that is for another command.
    assert!(keys.fate(chord("Ctrl+.")?, true) == Fate::Nothing);
    assert!(keys.fate(chord("F13")?, true) == Fate::For(cancel));
    assert!(keys.fate(chord("Ctrl+S")?, true) == Fate::Same);
    // What a window has for itself is not given, and the window that waits for a key gets it.
    for taken in [
        "Ctrl+D",
        "Ctrl+Alt+]",
        "Alt+=",
        "Alt+E",
        "Ctrl+Up",
        "Ctrl+Shift+C",
        "Q",
    ] {
        assert!(chord(taken)?.holder().is_some(), "{taken}");
    }
    let shifted = press(chord("Ctrl+Shift+=")?.modifiers(), Key::Plus, true);
    told(&ctx, shifted);
    told(&ctx, press(Modifiers::NONE, Key::Equals, false));
    assert!(shared(&ctx, |s| s.down.is_empty()));
    shared(&ctx, |s| s.listens = Some(egui::ViewportId::ROOT));
    let paste = chord("Ctrl+Shift+V")?;
    let mut events = vec![
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0., -0.),
            modifiers: paste.modifiers(),
        },
        Event::Paste("words".into()),
        press(held, Key::Period, true),
    ];
    translate(&ctx, egui::ViewportId::ROOT, &mut events);
    assert!(events.is_empty());
    assert!(shared(&ctx, |s| s.caught.take()) == Some((paste, false)));
    // An exact key comes ahead of one that does not mind Shift, which Redo is for.
    let redo = chord("Ctrl+Alt+Shift+Z")?;
    keys.give(find("Restore Last Selection")?, None);
    assert!(keys.fate(redo, false) == Fate::Same);
    keys.give(find("Redo")?, None);
    assert!(keys.fate(redo, false) == Fate::Nothing);
    assert!(reached(chord("Ctrl+Shift+J")?) == Some(find("Video Track Online")?));
    let mut search = Window::new()?;
    let held = chord("Win+Shift+S")?.modifiers();
    let mut events = vec![press(held, Key::S, true), press(held, Key::S, false)];
    translate(&search.ctx, egui::ViewportId::ROOT, &mut events);
    search.frame(events);
    assert!(search.studio.search.is_some());
    search.frame(vec![]);
    search.frame(vec![Event::Text("window big counter".into())]);
    let before = search.studio.floats.counter;
    search.frame(vec![press(Modifiers::NONE, Key::Enter, true)]);
    assert!(search.studio.search.is_none());
    assert_ne!(search.studio.floats.counter, before);
    let twice = serde_json::json!([["File/Save", "F13"], ["File/Save", "F14"]]);
    assert!(Own::read(twice).is_err());
    Ok(())
}
