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
    translate(ctx, egui::ViewportId::ROOT, &mut events, false);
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
        let fixed = FIXED.iter().any(|f| Chord::read(f) == Some(chord));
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
        assert!(row.run.is_some() || after == [event], "{n} {}", row.id());
    }

    let find = |name: &str| {
        ALL.iter()
            .position(|r| r.name == name)
            .ok_or("no such command")
    };
    let (mute, rolls) = (find("Mute Clips")?, find("Pre/Post-Roll")?);
    let own = Chord::read("Ctrl+Alt+Win+9").ok_or("no key")?;
    let mut keys = Own::default();
    keys.give(mute, Some(own));
    keys.give(rolls, Chord::read("F14"));
    keys.give(find("Transport")?, Chord::read("Ctrl+M"));
    keys.give(find("Nudge Contents Earlier")?, Chord::read("F13"));
    assert!(keys.clashes(mute).is_empty());
    let keys = Own::read(keys.write())?;
    let mut window = Window::new()?;
    window.studio.preferences.keys = Arc::new(keys);
    publish(&window.ctx, &window.studio.preferences.keys);
    assert_eq!(shown(&window.ctx, "Mute", "Ctrl+M"), own.shown());
    let strike = |window: &mut Window, held, key| {
        for down in [true, false] {
            let events = told(&window.ctx, press(held, key, down));
            window.frame(events);
        }
    };
    window.studio.select_all();
    let muted = |w: &Window| w.studio.doc.iter().any(|d| d.tracks[0].clips[0].muted);
    strike(&mut window, own.modifiers(), own.key);
    assert!(muted(&window));
    // The old key has another command now.
    strike(
        &mut window,
        Chord::new(Modifiers::COMMAND, Key::M).modifiers(),
        Key::M,
    );
    assert!(muted(&window) && window.studio.floats.transport);
    let on = window.studio.rolls.on;
    strike(
        &mut window,
        Chord::new(Modifiers::COMMAND, Key::K).modifiers(),
        Key::K,
    );
    assert_eq!(window.studio.rolls.on, on);
    strike(&mut window, Modifiers::NONE, Key::F14);
    assert_ne!(window.studio.rolls.on, on);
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
    Ok(())
}
