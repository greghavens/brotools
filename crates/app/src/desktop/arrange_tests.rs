//! The toolbars, driven with the mouse and the keys.
use super::*;
use egui::{Event, Key, Modifiers, PointerButton, RawInput};
use toolbar::{GROUPS, HIGH, Part};

struct Bar {
    ctx: egui::Context,
    studio: Studio,
    time: f64,
    mods: Modifiers,
    wide: f32,
}
type Words = Vec<(String, Pos2)>;
impl Grip {
    /// Whether a group is being moved.
    fn moves(&self) -> bool {
        self.hold.is_some_and(|h| h.moves)
    }
}
impl Bar {
    fn new(wide: f32) -> Self {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        studio.end = 60 * 48_000;
        studio.cursor = 480_000;
        let mut bar = Self {
            ctx: egui::Context::default(),
            studio,
            time: 0.,
            mods: Modifiers::NONE,
            wide,
        };
        tools::menus_first(&bar.ctx);
        bar.frame(vec![]);
        bar.frame(vec![]);
        bar
    }
    fn frame(&mut self, events: Vec<Event>) -> Words {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.wide, 540.))),
            time: Some(self.time),
            modifiers: self.mods,
            events,
            ..Default::default()
        };
        let studio = &mut self.studio;
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    if studio.view == mix::View::Edit {
                        studio.toolbar(ui);
                    } else {
                        // The Transport in its own window.
                        ui.push_id("window", |ui| {
                            studio.transport(ui, Pos2::ZERO, toolbar::Form::Full);
                        });
                    }
                });
        });
        let texts = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                t.visual_bounding_rect().center(),
            )),
            _ => None,
        });
        texts.collect()
    }
    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) -> Words {
        let modifiers = self.mods;
        self.frame(vec![Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }])
    }
    fn click_with(&mut self, pos: Pos2, button: PointerButton) -> Words {
        // No double click.
        self.time += 1.;
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, button, true);
        self.button(pos, button, false);
        self.frame(vec![])
    }
    fn click(&mut self, pos: Pos2) -> Words {
        self.click_with(pos, PointerButton::Primary)
    }
    /// Takes hold there and goes to the other place, without letting go.
    fn pull(&mut self, from: Pos2, to: Pos2) {
        self.time += 1.;
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, PointerButton::Primary, true);
        for n in 1..=4 {
            let at = from + (to - from) * (n as f32 / 4.);
            self.frame(vec![Event::PointerMoved(at)]);
        }
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.pull(from, to);
        self.button(to, PointerButton::Primary, false);
        self.frame(vec![]);
    }
    fn order(&self) -> Vec<&'static str> {
        let bar = &self.studio.toolbars.edit;
        bar.order.iter().map(|n| bar.all[*n].id).collect()
    }
    /// All that a control of the toolbar could change.
    fn state(&self) -> String {
        let s = &self.studio;
        let show = [s.show.grid, s.show.tracks, s.show.clips, s.show.inserts];
        format!(
            "{:?} {:?} {} {:?} {:?} {} {:?} {} {} {show:?} {} {} {} {:?} {} {}",
            s.mode,
            s.tool,
            s.cursor,
            s.grid,
            s.editors.entry,
            s.editors.silent,
            s.zooming.presets,
            s.zoom,
            s.cycle.enabled,
            s.editing.apart,
            s.view == mix::View::Edit,
            s.units == rulers::Units::default(),
            (&s.editing.midi_ops.settings, s.editing.midi_ops.open),
            s.playback.is_some(),
            egui::Popup::is_any_open(&self.ctx),
        )
    }
}
fn ctrl(bar: &mut Bar) {
    bar.mods = Modifiers::COMMAND;
}
const PLAIN: [&str; 13] = [
    "modes",
    "zoom",
    "tools",
    "counters",
    "grid",
    "quantize",
    "transport",
    "midi",
    "sync",
    "meters",
    "midi-input",
    "learn",
    "renderer",
];
/// Where groups begin by default, and the middle of the zoom buttons' group.
const LEFT: [f32; 8] = [0., 130., 238., 483., 817., 983., 1149., 1475.];
const PRESET: Pos2 = pos2(145., 60.);
const ZOOMER: Pos2 = pos2(263., 29.);
const REWIND: Pos2 = pos2(1250., 68.);
const VELOCITY: Pos2 = pos2(691., 66.);

#[test]
fn nothing_has_moved_by_default() {
    // How groups were laid out before they could be moved.
    let old = |sizes: &[f32], room: f32, high: f32| {
        let (mut x, mut y) = (0., 0.);
        let mut all = Vec::new();
        for wide in sizes {
            if x > 0. && x + wide > room {
                (x, y) = (0., y + high);
            }
            all.push(Rect::from_min_size(pos2(x, y), vec2(*wide, high)));
            x += wide;
        }
        all
    };
    let same = |places: Places, old: Vec<Rect>| {
        assert_eq!(places.high, old.last().unwrap().bottom());
        let new: Vec<_> = places.list.iter().map(|p| p.1).collect();
        assert_eq!(new, old);
    };
    let mut bars = Toolbars::default();
    let edit = [130., 108., 245., 334., 166., 326.];
    let with = [130., 108., 245., 334., 166., 166., 326.];
    for room in 0..2600 {
        let room = room as f32;
        // The Edit window is never narrower.
        if room >= 960. {
            bars.edit.shown[5] = true;
            let places = bars.edit.places(room, HIGH, toolbar::size);
            same(places, old(&with, room, HIGH));
            bars.edit.shown[5] = false;
            let places = bars.edit.places(room, HIGH, toolbar::size);
            same(places, old(&edit, room, HIGH));
        }
    }
    for wide in 520..2600 {
        for (tools, expanded) in [(457., true), (286., false)] {
            for (quantize, selection) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                let mut layout = Arrangement::new(midi_editor::GROUPS);
                (layout.shown[5], layout.shown[7]) = (quantize, selection);
                let mut midi = vec![106., 46., tools, 117., 165.];
                midi.extend(quantize.then_some(358.));
                midi.push(156.);
                midi.extend(selection.then_some(258.));
                let new = midi_editor::places(&layout, wide as f32, expanded);
                same(new, old(&midi, wide as f32 - 44., 37.));
            }
        }
    }
}
#[test]
fn a_group_moves_with_ctrl_and_the_mouse() {
    let mut bar = Bar::new(1920.);
    assert_eq!(bar.order(), PLAIN);
    // Without Ctrl nothing does.
    bar.drag(pos2(20., 78.), pos2(900., 40.));
    assert_eq!(bar.order(), PLAIN);
    ctrl(&mut bar);
    // In front of the counters.
    bar.drag(pos2(20., 78.), pos2(LEFT[3] + 20., 40.));
    let moved = [
        "zoom",
        "tools",
        "modes",
        "counters",
        "grid",
        "quantize",
        "transport",
        "midi",
        "sync",
        "meters",
        "midi-input",
        "learn",
        "renderer",
    ];
    assert_eq!(bar.order(), moved);
    // Behind the last one, also from the empty end of the row.
    bar.drag(pos2(20., 78.), pos2(1800., 40.));
    let moved = [
        "tools",
        "modes",
        "counters",
        "grid",
        "quantize",
        "transport",
        "zoom",
        "midi",
        "sync",
        "meters",
        "midi-input",
        "learn",
        "renderer",
    ];
    assert_eq!(bar.order(), moved);
    // Let go where it was, it stays.
    bar.drag(pos2(20., 78.), pos2(60., 78.));
    assert_eq!(bar.order(), moved);
}
#[test]
fn a_group_moves_between_rows() {
    let mut bar = Bar::new(960.);
    ctrl(&mut bar);
    // The second row has the grid and the transport.
    bar.drag(pos2(20., HIGH + 78.), pos2(20., 40.));
    let moved = [
        "grid",
        "modes",
        "zoom",
        "tools",
        "counters",
        "quantize",
        "transport",
        "midi",
        "sync",
        "meters",
        "midi-input",
        "learn",
        "renderer",
    ];
    assert_eq!(bar.order(), moved);
}
#[test]
fn a_move_given_up_changes_nothing() {
    let from = pos2(20., 78.);
    let to = pos2(900., 40.);
    let escape = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    for end in [
        escape,
        Event::PointerGone,
        Event::WindowFocused(false),
        Event::PointerButton {
            pos: to,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::COMMAND,
        },
    ] {
        let mut bar = Bar::new(1920.);
        ctrl(&mut bar);
        let before = bar.state();
        bar.pull(from, to);
        bar.frame(vec![end.clone()]);
        bar.frame(vec![Event::PointerMoved(to + vec2(3., 0.))]);
        bar.button(to, PointerButton::Secondary, false);
        bar.button(to, PointerButton::Primary, false);
        bar.frame(vec![]);
        assert_eq!(bar.order(), PLAIN, "{end:?}");
        if !matches!(end, Event::PointerButton { .. }) {
            assert_eq!(bar.state(), before, "{end:?}");
        }
        // The next one works.
        bar.drag(from, to);
        assert_ne!(bar.order(), PLAIN, "{end:?}");
    }
    // Let go below the toolbar, above it and beside the window.
    for out in [pos2(900., 300.), pos2(900., -30.), pos2(2300., 40.)] {
        let mut bar = Bar::new(1920.);
        ctrl(&mut bar);
        bar.drag(from, out);
        assert_eq!(bar.order(), PLAIN, "{out:?}");
    }
}
#[test]
fn a_move_works_no_control() {
    for wide in [1920., 960.] {
        let mut bar = Bar::new(wide);
        ctrl(&mut bar);
        let before = bar.state();
        let rows = if wide > 1400. { 1 } else { 2 };
        let mut moved = 0;
        for y in (3..HIGH as usize * rows).step_by(9) {
            for x in (3..LEFT[7].min(wide) as usize).step_by(13) {
                let from = pos2(x as f32, y as f32);
                let to = pos2(if x < 480 { 780. } else { 30. }, 40.);
                bar.drag(from, to);
                moved += usize::from(bar.order() != PLAIN);
                assert_eq!(bar.state(), before, "from {from:?}");
                bar.studio.toolbars = Toolbars::default();
            }
        }
        assert!(moved > 600, "{moved}");
    }
}
#[test]
fn a_click_with_ctrl_still_belongs_to_the_control() {
    let mut bar = Bar::new(1920.);
    ctrl(&mut bar);
    bar.studio.zoom = 3.;
    // Preset 1 is saved, with a mouse that is not quite still.
    let old = bar.studio.zooming.presets;
    bar.frame(vec![Event::PointerMoved(PRESET)]);
    bar.button(PRESET, PointerButton::Primary, true);
    bar.frame(vec![Event::PointerMoved(PRESET + vec2(3., 1.))]);
    bar.button(PRESET + vec2(3., 1.), PointerButton::Primary, false);
    bar.frame(vec![]);
    assert_ne!(bar.studio.zooming.presets[0], old[0]);
    assert_eq!(bar.studio.zooming.presets[1..], old[1..]);
    assert!(!egui::Popup::is_any_open(&bar.ctx));
    assert_eq!(bar.order(), PLAIN);
    // Held for long it opens no menu, as it may still become a move.
    bar.button(PRESET, PointerButton::Primary, true);
    bar.time += 2.;
    bar.frame(vec![]);
    assert!(!egui::Popup::is_any_open(&bar.ctx));
    bar.button(PRESET, PointerButton::Primary, false);
    // Nor does it after a move, or a press, that was given up.
    for far in [vec2(40., 0.), vec2(0., 0.)] {
        ctrl(&mut bar);
        bar.pull(PRESET, PRESET + far);
        bar.frame(vec![Event::PointerMoved(PRESET)]);
        bar.frame(vec![Event::WindowFocused(false)]);
        bar.mods = Modifiers::NONE;
        for _ in 0..3 {
            bar.time += 1.;
            bar.frame(vec![]);
        }
        assert!(!egui::Popup::is_any_open(&bar.ctx), "{far:?}");
        bar.button(PRESET, PointerButton::Primary, false);
    }
    // With Ctrl let go in time the press is the preset's.
    ctrl(&mut bar);
    bar.button(PRESET, PointerButton::Primary, true);
    bar.mods = Modifiers::NONE;
    for _ in 0..3 {
        bar.time += 1.;
        bar.frame(vec![]);
    }
    assert!(egui::Popup::is_any_open(&bar.ctx));
    bar.button(PRESET, PointerButton::Primary, false);
    bar.click(pos2(1000., 500.));
    assert!(!egui::Popup::is_any_open(&bar.ctx));
    ctrl(&mut bar);
    // The Zoomer shows everything.
    let zoom = bar.studio.zoom;
    bar.click(ZOOMER);
    assert_ne!(bar.studio.zoom, zoom);
    // Rewind goes one step, with Ctrl and without.
    for mods in [Modifiers::COMMAND, Modifiers::NONE] {
        bar.mods = mods;
        bar.studio.cursor = 480_000;
        let to = bar.studio.nudged(480_000, false);
        assert_ne!(to, 480_000);
        bar.click(REWIND);
        assert_eq!(bar.studio.cursor, to, "{mods:?}");
    }
}
#[test]
fn controls_work_as_before_without_ctrl() {
    let mut bar = Bar::new(1920.);
    let before = bar.studio.editors.entry.velocity;
    bar.drag(VELOCITY, VELOCITY + vec2(30., 0.));
    assert_ne!(bar.studio.editors.entry.velocity, before);
    assert_eq!(bar.order(), PLAIN);
    // They also do after a move, in their new place.
    ctrl(&mut bar);
    bar.drag(pos2(LEFT[6] + 5., 82.), pos2(20., 40.));
    assert_eq!(bar.order()[0], "transport");
    bar.mods = Modifiers::NONE;
    bar.click(REWIND - vec2(LEFT[6], 0.));
    assert!(bar.studio.cursor < 480_000);
}
fn place(words: &Words, name: &str) -> Pos2 {
    let found = words.iter().rfind(|w| w.0 == name);
    found.unwrap_or_else(|| panic!("no {name}")).1
}
#[test]
fn the_menu_hides_and_shows_groups() {
    let mut bar = Bar::new(1920.);
    let words = bar.frame(vec![]);
    place(&words, "DLY");
    let before = bar.studio.delays.indicator(true);
    let off = bar.studio.delays.indicator(false);
    assert_ne!(before.0, off.0);
    assert_eq!(off.1, "Delay Compensation off");
    let indicator = place(&words, "DLY");
    let delays = &mut bar.studio.delays;
    delays.unavailable = true;
    assert!(delays.indicator(true).1.contains("unavailable"));
    delays.unavailable = false;
    delays.over = true;
    assert!(delays.indicator(true).1.contains("exceeds"));
    delays.over = false;
    delays.now.system = 123;
    bar.frame(vec![Event::PointerMoved(indicator)]);
    let mut seen = false;
    for _ in 0..20 {
        let words = bar.frame(vec![]);
        seen |= words.iter().any(|(s, _)| s == "System delay · 123 samples");
    }
    assert!(seen, "cached system delay should appear on hover");
    let shown = bar.click(pos2(1920. - 7., 8.));
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("preferences.json");
    bar.studio.preferences.file = Some(file.clone());
    assert!(!bar.studio.preferences.compact_transport);
    bar.click(place(&shown, "Expanded Transport"));
    assert!(bar.studio.preferences.compact_transport);
    let mut read = preferences::Preferences {
        file: Some(file),
        ..Default::default()
    };
    read.load(&mut Default::default(), &mut false, &mut Default::default());
    assert!(read.compact_transport);
    let shown = bar.frame(vec![]);
    let zoom = place(&shown, "Zoom Controls");
    bar.click(zoom);
    assert!(!bar.studio.toolbars.edit.shows(Part::Zoom));
    // The menu stays open for more.
    let shown = bar.frame(vec![]);
    bar.click(place(&shown, "Transport"));
    assert!(!bar.studio.toolbars.edit.shows(Part::Transport));
    for (name, part) in [
        ("MIDI Controls", Part::Midi),
        ("Synchronization", Part::Sync),
        ("Output Meters", Part::Meters),
        ("MIDI Input Display", Part::Input),
        ("Learn", Part::Learn),
        ("Renderer", Part::Renderer),
    ] {
        let shown = bar.frame(vec![]);
        bar.click(place(&shown, name));
        assert!(bar.studio.toolbars.edit.shows(part));
    }
    bar.click(pos2(1000., 500.));
    // The tools have closed up to the modes.
    bar.click(ZOOMER - vec2(108., 0.));
    assert_eq!(bar.studio.tool, tools::Tool::Zoom);
    // Between the controls a right-click opens the same menu.
    let shown = bar.click_with(pos2(1500., 40.), PointerButton::Secondary);
    bar.click(place(&shown, "Zoom Controls"));
    assert!(bar.studio.toolbars.edit.shows(Part::Zoom));
    assert_eq!(bar.order(), PLAIN);
    bar.mods = Modifiers::CTRL | Modifiers::COMMAND | Modifiers::MAC_CMD | Modifiers::ALT;
    for on in [false, true] {
        let shown = bar.frame(vec![]);
        bar.click(place(&shown, "Zoom Controls"));
        for group in GROUPS {
            assert_eq!(
                bar.studio.toolbars.edit.shows(group.part),
                on || group.choice.is_none(),
                "{}",
                group.id
            );
        }
    }
    assert!(bar.studio.preferences.compact_transport);
    // View > Transport uses the floating Transport window's Parts menu.
    let ctx = egui::Context::default();
    let parts = &mut bar.studio.floats.parts;
    let mut frame = |events| {
        ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| parts.choices(ui));
            },
        )
    };
    let out = frame(vec![]);
    let pos = out
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Counters" => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .unwrap();
    frame(vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: bar.mods,
        }]);
    }
    assert!(parts.switches().into_iter().all(|(_, v)| *v));
    // What cannot be hidden is not in the menu.
    for name in ["Edit Modes", "Edit Tools", "Counters", "Grid"] {
        assert!(!shown.iter().any(|w| w.0 == name && w.1.y > HIGH));
    }
}
#[test]
fn every_group_fits_beside_the_menu_button() {
    for wide in [960., 1280., 1366., 1440., 1920.] {
        for last in 0..GROUPS.len() {
            // Each of them once at the end of the first row, just filling it.
            let mut bar = Bar::new(wide);
            let edit = &mut bar.studio.toolbars.edit;
            edit.shown.fill(true);
            edit.order.retain(|n| *n != last);
            edit.order.insert(0, last);
            let own = toolbar::size(edit.part(last));
            let places = edit.places(own.0 + own.1, HIGH, toolbar::size);
            assert_eq!(places.list[0].1.right(), own.0);
            let places = edit.places(wide, HIGH, toolbar::size);
            assert_eq!(places.list.len(), GROUPS.len());
            for (n, (_, r)) in places.list.iter().enumerate() {
                assert!(r.right() <= wide && r.bottom() <= places.high);
                let mut rest = places.list[n + 1..].iter();
                assert!(rest.all(|o| !o.1.shrink(0.1).intersects(r.shrink(0.1))));
            }
            let shown = bar.click(pos2(wide - 7., 8.));
            place(&shown, "Zoom Controls");
        }
    }
}
#[test]
fn a_group_that_reaches_the_menu_button_wraps() {
    for (n, group) in GROUPS.iter().enumerate().skip(1) {
        let mut bar = Arrangement::new(GROUPS);
        bar.shown[n] = true;
        bar.order.retain(|o| *o == 0 || *o == n);
        let wide = toolbar::size(Part::Modes).0 + toolbar::size(group.part).0;
        let places = bar.places(wide, HIGH, toolbar::size);
        let below = matches!(
            group.part,
            Part::Zoom
                | Part::Tools
                | Part::Counters
                | Part::Midi
                | Part::Sync
                | Part::Meters
                | Part::Input
                | Part::Learn
                | Part::Renderer
        );
        assert_eq!(places.list[1].1.top() > 0., below, "{}", group.id);
    }
}
#[test]
fn a_group_at_the_corner_leaves_the_button_free() {
    // The window is just as wide as the one group in the first row.
    for (n, group) in GROUPS.iter().enumerate() {
        let (own, corner) = toolbar::size(group.part);
        let mut bar = Bar::new(own + corner);
        let edit = &mut bar.studio.toolbars.edit;
        edit.order.retain(|o| *o != n);
        edit.order.insert(0, n);
        bar.frame(vec![]);
        let before = bar.state();
        let shown = bar.click(pos2(own + corner - 7., 8.));
        place(&shown, "Zoom Controls");
        let shut = |s: &str| s.rsplit_once(' ').unwrap().0.to_owned();
        assert_eq!(shut(&bar.state()), shut(&before), "{}", group.id);
    }
}
#[test]
fn a_saved_arrangement_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("toolbars.json");
    let open = || {
        let mut bars = Toolbars {
            file: Some(file.clone()),
            ..Default::default()
        };
        bars.load();
        bars
    };
    let mut bar = Bar::new(1920.);
    bar.studio.toolbars = open();
    ctrl(&mut bar);
    bar.drag(pos2(20., 78.), pos2(LEFT[3] + 20., 40.));
    bar.mods = Modifiers::NONE;
    let shown = bar.click(pos2(1920. - 7., 8.));
    bar.click(place(&shown, "Zoom Controls"));
    let back = open();
    assert_eq!(back.edit.order, bar.studio.toolbars.edit.order);
    assert_eq!(back.edit.order, [1, 2, 0, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    assert_eq!(
        back.edit.shown,
        [
            true, false, true, true, true, true, true, false, false, false, false, false, false
        ]
    );
    assert_eq!(back.midi.order, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
    // A file that is no arrangement is as good as none.
    for bad in ["", "{", "[]", "7", "null", r#"{"edit": 3, "midi": []}"#] {
        std::fs::write(&file, bad).unwrap();
        assert_eq!(
            open().edit.order,
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            "{bad}"
        );
    }
    // One that cannot be read is not written over.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |to| std::fs::set_permissions(&file, PermissionsExt::from_mode(to)).unwrap();
        std::fs::write(&file, "mine").unwrap();
        mode(0);
        // Root reads it all the same.
        if std::fs::read(&file).is_err() {
            assert!(open().save(Window::Edit).is_err());
            mode(0o600);
            assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        }
    }
}
#[test]
fn a_damaged_arrangement_keeps_what_it_can() {
    let read = |saved: Value| {
        let mut bar = Arrangement::new(GROUPS);
        bar.read(&saved);
        let ids: Vec<_> = bar.order.iter().map(|n| bar.all[*n].id).collect();
        (ids, bar.shown)
    };
    let all = vec![
        true, true, true, true, true, true, true, false, false, false, false, false, false,
    ];
    // Twice the same one, one nobody knows, and no name at all.
    let order = [
        json!("grid"),
        json!("grid"),
        json!("old"),
        json!(5),
        json!(null),
        json!("modes"),
        json!("tools"),
        json!("zoom"),
        json!("counters"),
        json!("transport"),
    ];
    let known = [
        "grid",
        "quantize",
        "modes",
        "tools",
        "zoom",
        "counters",
        "transport",
        "midi",
        "sync",
        "meters",
        "midi-input",
        "learn",
        "renderer",
    ];
    assert_eq!(read(json!({"order": order})), (known.to_vec(), all.clone()));
    // New ones go behind the one they follow by default, the first in front.
    let order = ["transport", "counters", "tools"];
    let filled = [
        "modes",
        "zoom",
        "transport",
        "midi",
        "sync",
        "meters",
        "midi-input",
        "learn",
        "renderer",
        "counters",
        "grid",
        "quantize",
        "tools",
    ];
    assert_eq!(
        read(json!({"order": order})),
        (filled.to_vec(), all.clone())
    );
    // What cannot be hidden never is, and only a yes or no counts.
    let shown = json!({"modes": false, "zoom": "no", "transport": false, "old": false});
    let mut some = all.clone();
    some[6] = false;
    assert_eq!(read(json!({"shown": shown})), (PLAIN.to_vec(), some));
    for junk in [json!(null), json!([1]), json!({"order": {}, "shown": []})] {
        assert_eq!(read(junk), (PLAIN.to_vec(), all.clone()));
    }
}

#[test]
fn a_group_added_later_starts_as_by_default() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("toolbars.json");
    let open = || {
        let mut bars = Toolbars {
            file: Some(file.clone()),
            ..Default::default()
        };
        bars.load();
        bars
    };
    // Saved before there were Quantize Controls.
    let edit = ["transport", "modes", "zoom", "tools", "counters", "grid"];
    let midi = ["grid", "switches", "notation", "tools", "modes", "cursor"];
    let mut midi = midi.to_vec();
    midi.push("selection");
    let old = json!({
        "edit": {"order": edit, "shown": {"zoom": false, "transport": true}},
        "midi": {"order": midi, "shown": {"selection": true}},
    });
    std::fs::write(&file, old.to_string()).unwrap();
    let mut bars = open();
    let ids = |v: Value| v["order"].clone();
    let new = [
        &edit[..1],
        &["midi", "sync", "meters", "midi-input", "learn", "renderer"],
        &edit[1..],
        &["quantize"],
    ]
    .concat();
    assert_eq!(ids(bars.edit.written()), json!(new));
    midi.insert(1, "quantize");
    let mut previous = old.clone();
    previous["midi"]["order"] = json!(midi);
    std::fs::write(&file, previous.to_string()).unwrap();
    let mut upgraded = open();
    midi.push("input");
    assert_eq!(ids(upgraded.midi.written()), json!(midi));
    assert!(!upgraded.midi.shows(midi_editor::Part::Input));
    upgraded.midi.shown[8] = true;
    upgraded.save(Window::Midi).unwrap();
    assert!(open().midi.shows(midi_editor::Part::Input));
    assert!(!bars.midi.shows(midi_editor::Part::Input));
    assert_eq!(ids(bars.midi.written()), json!(midi));
    assert!(bars.edit.shows(toolbar::Part::Quantize));
    assert!(!bars.edit.shows(toolbar::Part::Zoom));
    assert!(!bars.midi.shows(midi_editor::Part::Quantize));
    assert!(bars.midi.shows(midi_editor::Part::Selection));
    // From then on the saved choice wins.
    (bars.edit.shown[5], bars.midi.shown[5]) = (false, true);
    bars.save(Window::Edit).unwrap();
    bars.save(Window::Midi).unwrap();
    let bars = open();
    assert!(!bars.edit.shows(toolbar::Part::Quantize));
    assert!(bars.midi.shows(midi_editor::Part::Quantize));
}
#[test]
fn a_control_rests_until_the_button_is_up() {
    let rest = |bar: &mut Bar| {
        for _ in 0..3 {
            bar.time += 0.5;
            bar.frame(vec![]);
        }
    };
    let away = pos2(30., 40.);
    // Ctrl can be let go once the move has begun. Rewind does not start then.
    let mut bar = Bar::new(1920.);
    ctrl(&mut bar);
    let before = bar.state();
    bar.pull(REWIND, away);
    bar.mods = Modifiers::NONE;
    rest(&mut bar);
    assert_eq!(bar.state(), before);
    bar.button(away, PointerButton::Primary, false);
    assert_eq!(bar.order()[0], "transport");
    assert_eq!(bar.state(), before);
    // It does not start either after a move that was given up.
    let mut bar = Bar::new(1920.);
    ctrl(&mut bar);
    bar.pull(REWIND, away);
    bar.frame(vec![Event::PointerMoved(REWIND)]);
    bar.frame(vec![Event::WindowFocused(false)]);
    bar.mods = Modifiers::NONE;
    rest(&mut bar);
    bar.button(REWIND, PointerButton::Primary, false);
    bar.frame(vec![]);
    assert_eq!((bar.state(), bar.order()), (before.clone(), PLAIN.to_vec()));
    // Before it has begun, the press is that of the control.
    ctrl(&mut bar);
    bar.frame(vec![Event::PointerMoved(REWIND)]);
    bar.button(REWIND, PointerButton::Primary, true);
    bar.mods = Modifiers::NONE;
    rest(&mut bar);
    assert!(bar.studio.cursor < 480_000);
    bar.frame(vec![Event::PointerMoved(away)]);
    bar.button(away, PointerButton::Primary, false);
    assert_eq!(bar.order(), PLAIN);
}
#[test]
fn a_field_is_not_dragged_with_ctrl() {
    let mut bar = Bar::new(1920.);
    ctrl(&mut bar);
    let before = bar.state();
    bar.frame(vec![Event::PointerMoved(VELOCITY)]);
    bar.button(VELOCITY, PointerButton::Primary, true);
    // Held for long, a field takes the slightest move for a drag.
    for n in 0..8 {
        bar.time += 0.3;
        let by = vec2((n % 5) as f32, 0.);
        bar.frame(vec![Event::PointerMoved(VELOCITY + by)]);
        assert_eq!(bar.state(), before, "{n}");
    }
    bar.button(VELOCITY, PointerButton::Primary, false);
    assert_eq!(bar.order(), PLAIN);
}

#[test]
fn two_running_programs_keep_what_the_other_saved() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("toolbars.json");
    let open = || {
        let mut bars = Toolbars {
            file: Some(file.clone()),
            ..Default::default()
        };
        bars.load();
        bars
    };
    let (mut a, mut b) = (open(), open());
    a.edit.shown[1] = false;
    a.save(Window::Edit).unwrap();
    b.midi.order.swap(0, 1);
    b.save(Window::Midi).unwrap();
    let both = open();
    assert_eq!(
        both.edit.shown,
        [
            true, false, true, true, true, true, true, false, false, false, false, false, false
        ]
    );
    assert_eq!(both.midi.order, [1, 0, 2, 3, 4, 5, 6, 7, 8]);
    // What a newer version saved beside them stays there too.
    std::fs::write(&file, r#"{"score": 5}"#).unwrap();
    b.save(Window::Midi).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["score"], 5);
    assert_eq!(open().midi.order, b.midi.order);
    // One waits for another that is about to write, and keeps that too.
    let lock = std::fs::File::create(file.with_extension("lock")).unwrap();
    lock.lock().unwrap();
    std::thread::scope(|s| {
        let waits = s.spawn(|| b.save(Window::Midi).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!waits.is_finished());
        std::fs::write(&file, r#"{"score": 6}"#).unwrap();
        lock.unlock().unwrap();
    });
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["score"], 6);
    assert_eq!(open().midi.order, b.midi.order);
}
#[test]
fn a_move_ends_when_the_toolbar_goes_away() {
    let away = pos2(900., 40.);
    for down in [false, true] {
        let mut bar = Bar::new(1920.);
        ctrl(&mut bar);
        bar.pull(pos2(20., 78.), away);
        bar.studio.view = mix::View::Mix;
        bar.frame(vec![]);
        bar.button(away, PointerButton::Primary, false);
        if down {
            // Something of the other window is held on the way back.
            bar.button(away, PointerButton::Primary, true);
        }
        bar.mods = Modifiers::NONE;
        bar.studio.view = mix::View::Edit;
        bar.frame(vec![Event::PointerMoved(pos2(700., 40.))]);
        assert!(!bar.studio.toolbars.grip.moves());
        bar.button(pos2(700., 40.), PointerButton::Primary, false);
        bar.click(pos2(1500., 40.));
        assert_eq!(bar.order(), PLAIN, "{down}");
    }
}
#[test]
fn a_click_counts_once_whenever_ctrl_is_let_go() {
    let step = {
        let mut bar = Bar::new(1920.);
        bar.click(REWIND);
        480_000 - bar.studio.cursor
    };
    assert!(step > 0);
    for (first, last) in [(false, false), (false, true), (true, false), (true, true)] {
        let mods = |on| {
            if on {
                Modifiers::COMMAND
            } else {
                Modifiers::NONE
            }
        };
        let mut bar = Bar::new(1920.);
        for n in 1..=2 {
            bar.time += 1.;
            bar.mods = mods(first);
            bar.frame(vec![Event::PointerMoved(REWIND)]);
            bar.button(REWIND, PointerButton::Primary, true);
            bar.mods = mods(last);
            bar.button(REWIND, PointerButton::Primary, false);
            bar.frame(vec![]);
            assert_eq!(480_000 - bar.studio.cursor, n * step, "{first} {last}");
        }
        assert_eq!(bar.order(), PLAIN);
    }
}
#[test]
fn a_press_counts_as_soon_as_ctrl_goes_up() {
    let mut bar = Bar::new(1920.);
    let step = bar.studio.nudged(480_000, true) - 480_000;
    ctrl(&mut bar);
    bar.frame(vec![Event::PointerMoved(REWIND)]);
    bar.button(REWIND, PointerButton::Primary, true);
    assert_eq!(bar.studio.cursor, 480_000);
    bar.mods = Modifiers::NONE;
    bar.frame(vec![]);
    bar.frame(vec![]);
    assert_eq!(bar.studio.cursor, 480_000 - step);
    // Letting go of the button adds nothing.
    bar.button(REWIND, PointerButton::Primary, false);
    bar.frame(vec![]);
    assert_eq!(bar.studio.cursor, 480_000 - step);
}
#[test]
fn hidden_groups_stay_where_they_are() {
    let mut bar = Bar::new(1920.);
    bar.studio.toolbars.edit.shown[1] = false;
    ctrl(&mut bar);
    // On its own right half, and on the left half of the next one.
    for to in [100., 150.] {
        bar.drag(pos2(20., 78.), pos2(to, 78.));
        assert_eq!(bar.order(), PLAIN, "{to}");
    }
    // A real move still works.
    bar.drag(pos2(20., 78.), pos2(1800., 40.));
    let moved = [
        "zoom",
        "tools",
        "counters",
        "grid",
        "quantize",
        "transport",
        "modes",
        "midi",
        "sync",
        "meters",
        "midi-input",
        "learn",
        "renderer",
    ];
    assert_eq!(bar.order(), moved);
}

#[test]
fn every_click_with_ctrl_counts_within_one_frame() {
    let forward = REWIND + vec2(35., 0.);
    for (pos, back) in [(REWIND, true), (forward, false)] {
        for mods in [Modifiers::COMMAND, Modifiers::NONE] {
            let mut bar = Bar::new(1920.);
            let step = bar.studio.nudged(480_000, true) - 480_000;
            bar.mods = mods;
            let one = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: mods,
            };
            let mut clicks = 0;
            // The end of one click and all of the next, then two at once.
            for frame in [
                vec![Event::PointerMoved(pos)],
                vec![one(true)],
                vec![one(false), one(true), one(false)],
                vec![],
                vec![one(true), one(false), one(true), one(false)],
                vec![],
            ] {
                clicks += frame.iter().filter(|e| **e == one(true)).count() as u64;
                bar.frame(frame);
            }
            assert_eq!(clicks, 4);
            let went = 480_000u64.abs_diff(bar.studio.cursor);
            assert_eq!(went, clicks * step, "{back} {mods:?}");
            assert_eq!(bar.studio.cursor < 480_000, back);
            assert_eq!(bar.order(), PLAIN);
        }
    }
}
#[test]
fn a_long_press_with_ctrl_counts_and_one_that_moves_does_not() {
    let mut bar = Bar::new(1920.);
    ctrl(&mut bar);
    let to = bar.studio.nudged(480_000, false);
    bar.frame(vec![Event::PointerMoved(REWIND)]);
    bar.button(REWIND, PointerButton::Primary, true);
    bar.time += 3.;
    bar.frame(vec![]);
    assert_eq!(bar.studio.cursor, 480_000);
    bar.button(REWIND, PointerButton::Primary, false);
    assert_eq!(bar.studio.cursor, to);
    // Away and back again.
    bar.pull(REWIND, REWIND + vec2(12., 0.));
    bar.frame(vec![Event::PointerMoved(REWIND)]);
    bar.button(REWIND, PointerButton::Primary, false);
    bar.frame(vec![]);
    assert_eq!(bar.studio.cursor, to);
    // Let go in another window.
    bar.time += 1.;
    bar.button(REWIND, PointerButton::Primary, true);
    bar.studio.view = mix::View::Mix;
    bar.frame(vec![]);
    bar.button(REWIND, PointerButton::Primary, false);
    bar.studio.view = mix::View::Edit;
    bar.frame(vec![]);
    bar.mods = Modifiers::NONE;
    bar.frame(vec![]);
    assert_eq!(bar.studio.cursor, to);
}
#[test]
fn a_move_left_behind_does_not_reach_the_transport_window() {
    let (rewind, away) = (pos2(101., 26.), pos2(900., 40.));
    for mods in [Modifiers::COMMAND, Modifiers::NONE] {
        let mut bar = Bar::new(1920.);
        ctrl(&mut bar);
        bar.pull(pos2(20., 78.), away);
        bar.studio.view = mix::View::Mix;
        bar.frame(vec![]);
        bar.button(away, PointerButton::Primary, false);
        assert!(bar.studio.toolbars.grip.moves());
        bar.mods = mods;
        let to = bar.studio.nudged(480_000, false);
        bar.click(rewind);
        assert_eq!(bar.studio.cursor, to, "{mods:?}");
        // Held it goes on.
        bar.button(rewind, PointerButton::Primary, true);
        let before = bar.studio.cursor;
        (0..20).for_each(|_| _ = bar.frame(vec![]));
        assert!(bar.studio.cursor < before, "{mods:?}");
        bar.button(rewind, PointerButton::Primary, false);
        bar.studio.view = mix::View::Edit;
        bar.frame(vec![]);
        assert_eq!(bar.order(), PLAIN);
    }
}

#[test]
fn a_move_beside_an_open_menu_is_given_up_too() {
    let escape = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    let (from, to) = (pos2(20., 78.), pos2(900., 40.));
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::COMMAND,
    };
    // The move begins earlier or in the same frame, and so for its end.
    for (at_once, together) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut bar = Bar::new(1920.);
        bar.click(pos2(1920. - 7., 8.));
        ctrl(&mut bar);
        let mut events = vec![];
        if at_once {
            bar.frame(vec![Event::PointerMoved(from)]);
            events.extend([button(from, true), Event::PointerMoved(to)]);
        } else {
            bar.pull(from, to);
            assert!(bar.studio.toolbars.grip.moves());
        }
        assert!(egui::Popup::is_any_open(&bar.ctx));
        events.push(escape.clone());
        if !together {
            bar.frame(std::mem::take(&mut events));
        }
        events.push(button(to, false));
        bar.frame(events);
        bar.frame(vec![]);
        assert!(!egui::Popup::is_any_open(&bar.ctx));
        assert_eq!(bar.order(), PLAIN, "{at_once} {together}");
    }
}
#[test]
fn a_press_with_ctrl_that_was_given_up_does_nothing() {
    for end in [
        Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        },
        Event::WindowFocused(false),
        Event::PointerGone,
    ] {
        for ctrl_first in [false, true] {
            let mut bar = Bar::new(1920.);
            ctrl(&mut bar);
            bar.frame(vec![Event::PointerMoved(REWIND)]);
            bar.button(REWIND, PointerButton::Primary, true);
            bar.frame(vec![end.clone()]);
            if ctrl_first {
                bar.mods = Modifiers::NONE;
                bar.frame(vec![]);
            }
            bar.button(REWIND, PointerButton::Primary, false);
            bar.mods = Modifiers::NONE;
            bar.frame(vec![]);
            assert_eq!(bar.studio.cursor, 480_000, "{end:?} {ctrl_first}");
            // The next one counts again.
            bar.click(REWIND);
            assert!(bar.studio.cursor < 480_000);
        }
    }
}
#[test]
fn clicks_on_both_buttons_count_within_one_frame() {
    let forward = REWIND + vec2(35., 0.);
    for mods in [Modifiers::COMMAND, Modifiers::NONE] {
        for (first, second) in [(REWIND, forward), (forward, REWIND)] {
            let mut bar = Bar::new(1920.);
            bar.mods = mods;
            let one = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: mods,
            };
            bar.frame(vec![Event::PointerMoved(first)]);
            bar.frame(vec![one(first, true)]);
            bar.frame(vec![
                one(first, false),
                Event::PointerMoved(second),
                one(second, true),
            ]);
            bar.frame(vec![one(second, false)]);
            bar.frame(vec![]);
            assert_eq!(bar.studio.cursor, 480_000, "{first:?} {mods:?}");
            // At the start there is nothing to rewind, so the order shows.
            bar.studio.cursor = 0;
            let both = [first, second].map(|p| [one(p, true), one(p, false)]);
            bar.frame(vec![Event::PointerMoved(first)]);
            bar.frame(both.concat());
            bar.frame(vec![]);
            assert_eq!(bar.studio.cursor > 0, first == REWIND, "{mods:?}");
        }
    }
}
#[test]
fn both_ways_stop_at_the_end_of_the_session() {
    let forward = REWIND + vec2(35., 0.);
    for mods in [Modifiers::COMMAND, Modifiers::NONE] {
        for (first, second) in [(REWIND, forward), (forward, REWIND)] {
            let after = |together: bool| {
                let mut bar = Bar::new(1920.);
                bar.studio.cursor = bar.studio.end;
                bar.mods = mods;
                let one = |pos, pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: mods,
                };
                let [a, b] = [first, second].map(|p| vec![one(p, true), one(p, false)]);
                bar.frame(vec![Event::PointerMoved(first)]);
                if together {
                    bar.frame([a, b].concat());
                } else {
                    bar.frame(a);
                    bar.frame(vec![]);
                    bar.frame(b);
                }
                bar.frame(vec![]);
                (bar.studio.cursor, bar.studio.end)
            };
            let (at, end) = after(true);
            assert_eq!((at, end), after(false), "{first:?} {mods:?}");
            assert_eq!(at < end, second == REWIND);
        }
    }
}
#[test]
fn a_press_stays_with_its_control_when_the_rows_change() {
    // From the grid group, where the transport comes to lie.
    let mut bar = Bar::new(960.);
    ctrl(&mut bar);
    let at = pos2(101., HIGH + 68.);
    let on = |bar: &Bar, part| {
        let edit = &bar.studio.toolbars.edit;
        let places = edit.places(bar.wide, HIGH, toolbar::size).list;
        places
            .iter()
            .any(|p| edit.part(p.0) == part && p.1.contains(at))
    };
    assert!(on(&bar, toolbar::Part::Grid));
    bar.frame(vec![Event::PointerMoved(at)]);
    bar.button(at, PointerButton::Primary, true);
    bar.wide = 1280.;
    bar.frame(vec![]);
    assert!(on(&bar, toolbar::Part::Transport));
    bar.button(at, PointerButton::Primary, false);
    bar.frame(vec![]);
    assert_eq!(bar.studio.cursor, 480_000);
    // The one that was pressed counts, wherever it went.
    let mut bar = Bar::new(1920.);
    ctrl(&mut bar);
    bar.frame(vec![Event::PointerMoved(REWIND)]);
    bar.button(REWIND, PointerButton::Primary, true);
    bar.wide = 960.;
    bar.frame(vec![]);
    bar.button(REWIND, PointerButton::Primary, false);
    bar.frame(vec![]);
    assert!(bar.studio.cursor < 480_000);
}
/// Rewind and Fast Forward in the toolbar and in the Transport window.
const WINDS: [(&str, mix::View, [Pos2; 2]); 2] = [
    (
        "toolbar",
        mix::View::Edit,
        [REWIND, pos2(REWIND.x + 35., REWIND.y)],
    ),
    ("window", mix::View::Mix, [pos2(101., 25.), pos2(136., 25.)]),
];
impl Bar {
    fn wait(&mut self, frames: usize) -> u64 {
        for _ in 0..frames {
            self.frame(vec![]);
        }
        self.studio.cursor
    }
}
#[test]
fn winding_lasts_as_long_as_the_button() {
    let rate = 48_000;
    for (name, view, places) in WINDS {
        for (forward, at) in [false, true].into_iter().zip(places) {
            let mut bar = Bar::new(1920.);
            bar.studio.view = view;
            bar.studio.end = 600 * rate;
            let start = 300 * rate;
            bar.studio.cursor = start;
            bar.frame(vec![Event::PointerMoved(at)]);
            bar.button(at, PointerButton::Primary, true);
            let mut last = bar.wait(10);
            assert_ne!(last, start, "{name} {forward}");
            // Ten times the normal speed in every second, not only the first.
            for second in 0..4 {
                // Also away from the button, and back on it.
                let to = [at, at + vec2(300., 200.), at + vec2(35., 0.), at][second];
                bar.frame(vec![Event::PointerMoved(to)]);
                let now = bar.wait(19);
                let gone = now.abs_diff(last) as f64 / rate as f64;
                assert!((gone - 10.).abs() < 1., "{name} {forward} {second} {gone}");
                assert_eq!(now > last, forward);
                last = now;
            }
            // Letting go ends it, here away from the button.
            let away = at + vec2(300., 200.);
            bar.frame(vec![Event::PointerMoved(away)]);
            bar.button(away, PointerButton::Primary, false);
            let last = bar.studio.cursor;
            assert_eq!(bar.wait(20), last);
            // A press that began elsewhere does not wind.
            bar.button(away, PointerButton::Primary, true);
            bar.frame(vec![Event::PointerMoved(at)]);
            assert_eq!(bar.wait(30), last);
            bar.button(at, PointerButton::Primary, false);
            // Nor is a long press a click as well.
            assert_eq!(bar.wait(2), last);
        }
    }
}
#[test]
fn winding_is_as_fast_during_playback() {
    let rate = 48_000;
    for (name, view, places) in WINDS {
        for (forward, at) in [false, true].into_iter().zip(places) {
            let mut bar = Bar::new(1920.);
            bar.studio.view = view;
            bar.studio.end = 600 * rate;
            bar.studio.cursor = 300 * rate;
            bar.frame(vec![Event::PointerMoved(at)]);
            bar.button(at, PointerButton::Primary, true);
            let mut last = bar.wait(10);
            for second in 0..3 {
                for _ in 0..20 {
                    // What playback adds between two frames.
                    bar.studio.cursor += rate / 20;
                    bar.frame(vec![]);
                }
                let now = bar.studio.cursor;
                let gone = now.abs_diff(last) as f64 / rate as f64;
                assert!((gone - 10.).abs() < 0.1, "{name} {forward} {second} {gone}");
                assert_eq!(now > last, forward);
                last = now;
            }
            // The next one starts from where the cursor is by then.
            bar.button(at, PointerButton::Primary, false);
            bar.studio.cursor = 300 * rate;
            bar.button(at, PointerButton::Primary, true);
            let now = bar.wait(10);
            assert!(now.abs_diff(300 * rate) < 5 * rate, "{name} {forward}");
        }
    }
}
#[test]
fn another_button_does_not_end_winding() {
    let rate = 48_000;
    for (name, view, places) in WINDS {
        let at = places[1];
        let mut bar = Bar::new(1920.);
        bar.studio.view = view;
        bar.studio.end = 600 * rate;
        bar.frame(vec![Event::PointerMoved(at)]);
        bar.button(at, PointerButton::Primary, true);
        bar.wait(20);
        let away = at + vec2(300., 300.);
        bar.frame(vec![Event::PointerMoved(away)]);
        for pressed in [true, false] {
            bar.button(away, PointerButton::Secondary, pressed);
            let last = bar.studio.cursor;
            assert!(bar.wait(20) > last + 9 * rate, "{name} {pressed}");
        }
        // Let go and pressed again within one frame, away from it.
        let modifiers = Modifiers::NONE;
        let event = |pressed| Event::PointerButton {
            pos: away,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        bar.frame(vec![event(false), event(true)]);
        let last = bar.studio.cursor;
        assert_eq!(bar.wait(20), last, "{name}");
        bar.button(away, PointerButton::Primary, false);
        assert_eq!(bar.wait(20), last);
        // Nor does it begin with a button that came to it from elsewhere.
        bar.button(away, PointerButton::Primary, true);
        bar.frame(vec![Event::PointerMoved(at)]);
        bar.button(at, PointerButton::Secondary, true);
        assert_eq!(bar.wait(20), last, "{name}");
    }
}
#[test]
fn winding_ends_when_the_buttons_go_away() {
    // Let go and pressed elsewhere meanwhile, or held all along.
    for again in [true, false] {
        for (name, view, places) in WINDS {
            let at = places[1];
            let mut bar = Bar::new(1920.);
            bar.studio.view = view;
            bar.studio.end = 600 * 48_000;
            bar.frame(vec![Event::PointerMoved(at)]);
            bar.button(at, PointerButton::Primary, true);
            let start = bar.studio.cursor;
            assert!(bar.wait(20) > start, "{name}");
            bar.studio.view = match view {
                mix::View::Edit => mix::View::Mix,
                _ => mix::View::Edit,
            };
            let away = at + vec2(300., 300.);
            bar.frame(vec![Event::PointerMoved(away)]);
            if again {
                bar.button(away, PointerButton::Primary, false);
                bar.button(away, PointerButton::Primary, true);
            }
            let last = bar.studio.cursor;
            bar.studio.view = view;
            assert_eq!(bar.wait(20), last, "{name} {again}");
            bar.frame(vec![Event::PointerMoved(at)]);
            assert_eq!(bar.wait(20), last, "{name} {again}");
            // The next press on it winds again.
            bar.button(at, PointerButton::Primary, false);
            bar.button(at, PointerButton::Primary, true);
            assert!(bar.wait(20) > last, "{name} {again}");
        }
    }
}
#[test]
fn winding_stops_at_both_ends() {
    for (name, view, places) in WINDS {
        for (at, to) in places.into_iter().zip([0, 60 * 48_000]) {
            let mut bar = Bar::new(1920.);
            bar.studio.view = view;
            bar.studio.cursor = 30 * 48_000;
            bar.frame(vec![Event::PointerMoved(at)]);
            bar.button(at, PointerButton::Primary, true);
            assert_eq!(bar.wait(100), to, "{name}");
            assert_eq!(bar.wait(20), to);
            bar.button(at, PointerButton::Primary, false);
            assert_eq!(bar.wait(2), to);
        }
    }
}
#[test]
fn a_click_on_the_screen_ends_the_wind_of_a_surface() {
    for (name, view, [rewind, _]) in WINDS {
        let mut bar = Bar::new(1920.);
        bar.studio.view = view;
        bar.frame(vec![Event::PointerMoved(rewind)]);
        let event = brotools_surface::Event::Button {
            button: brotools_surface::Button::Forward,
            down: true,
        };
        bar.studio.heed(0, event, true);
        let before = bar.studio.cursor;
        // Down and up again within one frame.
        let click = [true, false].map(|pressed| Event::PointerButton {
            pos: rewind,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        bar.frame(click.into());
        let last = bar.wait(1);
        assert!(last < before, "{name}");
        // Until it is no tap any more.
        std::thread::sleep(std::time::Duration::from_millis(410));
        bar.studio.wind(&egui::Context::default(), true);
        assert_eq!(bar.wait(1), last, "{name}");
    }
}
#[test]
fn a_wind_ends_at_the_edge_of_a_loop_that_plays() -> Result<()> {
    const LOOP: std::ops::Range<u64> = 10_000..30_000;
    let ways = WINDS.map(Some).into_iter().chain([None]);
    for (way, forward) in ways.flat_map(|w| [(w, false), (w, true)]) {
        let told = format!("{:?} {forward}", way.map(|w| w.0));
        let mut room = hear::tests::Room::new()?;
        room.studio.cycle.recall(Some(LOOP));
        room.studio.run(Action::Seek(20_000))?;
        room.play()?;
        room.step(3);
        let mut bar = Bar::new(1920.);
        bar.studio = std::mem::take(&mut room.studio);
        // Without a place on the screen it is the button of a surface.
        let at = way.map(|(_, view, places)| {
            bar.studio.view = view;
            places[usize::from(forward)]
        });
        bar.frame(at.map(Event::PointerMoved).into_iter().collect());
        let turn = |bar: &mut Bar, down| match at {
            Some(at) => _ = bar.button(at, PointerButton::Primary, down),
            None => {
                let button = match forward {
                    true => brotools_surface::Button::Forward,
                    false => brotools_surface::Button::Rewind,
                };
                let event = brotools_surface::Event::Button { button, down };
                bar.studio.heed(0, event, true);
                // Until it is no tap any more.
                std::thread::sleep(std::time::Duration::from_millis(401));
            }
        };
        let hold = |bar: &mut Bar| {
            if at.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(2));
                bar.studio.wind(&egui::Context::default(), true);
            }
            bar.wait(1)
        };
        let mut goes_on = |bar: &mut Bar| {
            let last = bar.studio.cursor;
            for _ in 0..60 {
                assert_eq!(hold(bar), last, "{told}");
            }
            std::mem::swap(&mut room.studio, &mut bar.studio);
            room.step(4);
            std::mem::swap(&mut room.studio, &mut bar.studio);
            let now = bar.wait(1);
            // It can have gone round by then.
            assert!(LOOP.contains(&now) && now != last, "{told} {last} {now}");
            assert!(bar.studio.playback.is_some());
        };
        // A whole second leads out of the loop at once.
        bar.studio.units = rulers::Units::Minutes;
        let before = bar.studio.cursor;
        turn(&mut bar, true);
        let first = bar.wait(1);
        assert_eq!(first, if forward { before } else { LOOP.start }, "{told}");
        goes_on(&mut bar);
        turn(&mut bar, false);
        // A frame does not, and then the button is held.
        bar.studio.run(Action::Seek(15_000))?;
        bar.studio.units = rulers::Units::Timecode;
        turn(&mut bar, true);
        let mut last = bar.wait(1);
        assert!(last != 15_000 && (last > 15_000) == forward, "{told}");
        for _ in 0..60 {
            let now = hold(&mut bar);
            let on = if forward { now >= last } else { now <= last };
            assert!(on && LOOP.contains(&now), "{told} {last} {now}");
            last = now;
        }
        assert!(forward || last == LOOP.start, "{told} {last}");
        goes_on(&mut bar);
    }
    Ok(())
}
#[test]
fn alt_and_a_click_on_play_pauses_and_stop_ends_a_pause() -> Result<()> {
    let mut room = hear::tests::Room::new()?;
    let mut bar = Bar::new(1920.);
    bar.studio = std::mem::take(&mut room.studio);
    bar.frame(vec![]);
    let [stop, play] = [111., 146.].map(|x| pos2(REWIND.x + x, REWIND.y));
    bar.click(play);
    assert!(bar.studio.playback.is_some() && !bar.studio.paused);
    // Without Alt it stays as it is.
    bar.click(play);
    assert!(!bar.studio.paused);
    for paused in [true, false, true] {
        bar.mods = Modifiers::ALT;
        bar.click(play);
        bar.mods = Modifiers::NONE;
        assert_eq!(bar.studio.paused, paused);
        assert!(bar.studio.playback.is_some());
    }
    bar.click(stop);
    assert!(bar.studio.playback.is_none() && !bar.studio.paused);
    Ok(())
}
