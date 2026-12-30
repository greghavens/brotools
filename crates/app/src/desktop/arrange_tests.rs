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
            studio.wind_on(ctx, true);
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
const PLAIN: [&str; 7] = [
    "modes",
    "zoom",
    "tools",
    "counters",
    "grid",
    "quantize",
    "transport",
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
    let shown = bar.click(pos2(1920. - 7., 8.));
    let zoom = place(&shown, "Zoom Controls");
    bar.click(zoom);
    assert!(!bar.studio.toolbars.edit.shows(Part::Zoom));
    // The menu stays open for more.
    let shown = bar.frame(vec![]);
    bar.click(place(&shown, "Transport"));
    assert!(!bar.studio.toolbars.edit.shows(Part::Transport));
    bar.click(pos2(1000., 500.));
    // The tools have closed up to the modes.
    bar.click(ZOOMER - vec2(108., 0.));
    assert_eq!(bar.studio.tool, tools::Tool::Zoom);
    // Between the controls a right-click opens the same menu.
    let shown = bar.click_with(pos2(1500., 40.), PointerButton::Secondary);
    bar.click(place(&shown, "Zoom Controls"));
    assert!(bar.studio.toolbars.edit.shows(Part::Zoom));
    assert_eq!(bar.order(), PLAIN);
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
        bar.order.retain(|o| *o == 0 || *o == n);
        let wide = toolbar::size(Part::Modes).0 + toolbar::size(group.part).0;
        let places = bar.places(wide, HIGH, toolbar::size);
        let below = matches!(group.part, Part::Zoom | Part::Tools | Part::Counters);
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
    assert_eq!(back.edit.order, [1, 2, 0, 3, 4, 5, 6]);
    assert_eq!(back.edit.shown, [true, false, true, true, true, true, true]);
    assert_eq!(back.midi.order, [0, 1, 2, 3, 4, 5, 6, 7]);
    // A file that is no arrangement is as good as none.
    for bad in ["", "{", "[]", "7", "null", r#"{"edit": 3, "midi": []}"#] {
        std::fs::write(&file, bad).unwrap();
        assert_eq!(open().edit.order, [0, 1, 2, 3, 4, 5, 6], "{bad}");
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
    let all = vec![true; 7];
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
    ];
    assert_eq!(read(json!({"order": order})), (known.to_vec(), all.clone()));
    // New ones go behind the one they follow by default, the first in front.
    let order = ["transport", "counters", "tools"];
    let filled = [
        "modes",
        "zoom",
        "transport",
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
    let new = [&edit[..], &["quantize"]].concat();
    assert_eq!(ids(bars.edit.written()), json!(new));
    midi.insert(1, "quantize");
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
    assert_eq!(both.edit.shown, [true, false, true, true, true, true, true]);
    assert_eq!(both.midi.order, [1, 0, 2, 3, 4, 5, 6, 7]);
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
/// Winding at the end of a long session, in one of the two places.
fn latched(view: mix::View, speed: u32) -> Bar {
    let mut bar = Bar::new(1920.);
    bar.studio.view = view;
    bar.studio.end = 6000 * 48_000;
    bar.studio.cursor = 3000 * 48_000;
    bar.studio.preferences.winding = winding::Choices { latch: true, speed };
    bar
}
#[test]
fn a_latched_wind_goes_on_until_something_else_is_asked_for() {
    let rate = 48_000;
    for (name, view, places) in WINDS {
        for (forward, at) in [false, true].into_iter().zip(places) {
            for speed in [100, 1000, 3200] {
                let mut bar = latched(view, speed);
                // A click is enough.
                bar.click(at);
                assert!(bar.studio.latched(forward), "{name} {forward}");
                let last = bar.wait(2);
                let now = bar.wait(20);
                let gone = now.abs_diff(last) as f64 / rate as f64;
                let wanted = f64::from(speed) / 100.;
                assert!((gone / wanted - 1.).abs() < 0.01, "{name} {speed} {gone}");
                assert_eq!(now > last, forward);
                // What playback adds between two frames makes no difference.
                bar.studio.cursor += rate;
                assert!(bar.wait(1).abs_diff(now) < 2 * rate);
                // The other button turns it round, and the same one does nothing.
                bar.click(at);
                assert!(bar.studio.latched(forward));
                bar.click(places[usize::from(!forward)]);
                assert!(bar.studio.latched(!forward) && !bar.studio.latched(forward));
                let now = bar.studio.cursor;
                assert_eq!(bar.wait(5) < now, forward);
            }
            // Held, it goes on after the button is let go.
            let mut bar = latched(view, 1000);
            bar.frame(vec![Event::PointerMoved(at)]);
            bar.button(at, PointerButton::Primary, true);
            bar.wait(20);
            // Stop counts although the button is still down.
            bar.studio.button(brotools_surface::Button::Stop);
            let last = bar.studio.cursor;
            assert_eq!(bar.wait(20), last, "{name} {forward}");
            bar.button(at, PointerButton::Primary, false);
            assert_eq!(bar.wait(20), last);
            bar.button(at, PointerButton::Primary, true);
            bar.wait(20);
            bar.button(at, PointerButton::Primary, false);
            let last = bar.studio.cursor;
            assert_ne!(bar.wait(5), last);
        }
    }
}
#[test]
fn a_press_that_was_answered_begins_no_other_wind() {
    use brotools_surface::Button as Desk;
    // Before a press counts as a hold, and after that.
    for early in [3, 12] {
        for (name, view, places) in WINDS {
            for (forward, at) in [false, true].into_iter().zip(places) {
                for other in [Desk::Stop, Desk::Play, Desk::Record, Desk::Forward] {
                    let mut bar = latched(view, 1000);
                    bar.frame(vec![Event::PointerMoved(at)]);
                    bar.button(at, PointerButton::Primary, true);
                    bar.wait(early);
                    let turned = matches!(other, Desk::Forward);
                    match turned {
                        true => bar.studio.latch_winding(!forward),
                        false => bar.studio.button(other),
                    }
                    let told = format!("{name} {early} {forward} {other:?}");
                    bar.wait(20);
                    assert!(!bar.studio.latched(forward), "{told}");
                    assert_eq!(bar.studio.latched(!forward), turned, "{told}");
                    // Letting go is a click only if it was no hold yet, and the
                    // next press counts again.
                    bar.button(at, PointerButton::Primary, false);
                    assert!(!bar.studio.latched(forward), "{told}");
                    bar.wait(20);
                    bar.button(at, PointerButton::Primary, true);
                    bar.wait(12);
                    assert!(bar.studio.latched(forward), "{told}");
                }
            }
        }
    }
}
/// A winding button on the screen or on a control surface.
#[derive(Clone, Copy)]
enum Hold {
    Screen(mix::View, Pos2),
    Desk,
}
impl Hold {
    fn name(self) -> &'static str {
        match self {
            Self::Screen(mix::View::Edit, _) => "toolbar",
            Self::Screen(..) => "window",
            Self::Desk => "surface",
        }
    }
    fn all(forward: bool) -> Vec<Self> {
        let screen =
            WINDS.map(|(_, view, places)| Self::Screen(view, places[usize::from(forward)]));
        screen.into_iter().chain([Self::Desk]).collect()
    }
    fn turn(self, bar: &mut Bar, forward: bool, down: bool) {
        use brotools_surface::{Button as Desk, Event as Told};
        match self {
            Self::Screen(view, at) => {
                bar.studio.view = view;
                bar.frame(vec![Event::PointerMoved(at)]);
                bar.button(at, PointerButton::Primary, down);
            }
            Self::Desk => {
                let button = if forward { Desk::Forward } else { Desk::Rewind };
                bar.studio.heed(0, Told::Button { button, down }, true);
                if let Some(held) = &mut bar.studio.surfaces.winding {
                    // It counts as a hold at once.
                    held.2 = std::time::Instant::now();
                }
            }
        }
    }
}
impl Bar {
    /// A frame of the window so many seconds after the last one, for the
    /// buttons of the screen and of the surfaces.
    fn tick(&mut self, seconds: f64) {
        if let Some(held) = &mut self.studio.surfaces.winding {
            let ago = std::time::Duration::from_secs_f64(seconds);
            held.2 = std::time::Instant::now() - ago;
        }
        let ctx = self.ctx.clone();
        self.studio.wind(&ctx, true);
        self.time += seconds - 0.05;
        self.frame(vec![]);
    }
}
/// The callbacks run while the studio is back in its room.
fn blocks(room: &mut hear::tests::Room, bar: &mut Bar, blocks: usize) {
    std::mem::swap(&mut room.studio, &mut bar.studio);
    room.step(blocks);
    std::mem::swap(&mut room.studio, &mut bar.studio);
}
#[test]
fn a_wind_ends_at_the_edge_of_a_loop_that_plays() -> Result<()> {
    for (latch, forward) in [(true, true), (true, false), (false, true), (false, false)] {
        for hold in Hold::all(forward) {
            let told = format!("{latch} {forward} {}", hold.name());
            let mut room = hear::tests::Room::new()?;
            room.studio.cycle.recall(Some(10_000..30_000));
            room.studio.run(Action::Seek(20_000))?;
            room.play()?;
            room.step(3);
            let mut bar = Bar::new(1920.);
            std::mem::swap(&mut room.studio, &mut bar.studio);
            bar.studio.preferences.winding = winding::Choices { latch, speed: 100 };
            // A click moves by so little that it stays in the loop.
            bar.studio.units = rulers::Units::Timecode;
            hold.turn(&mut bar, forward, true);
            let first = bar.studio.cursor;
            let mut last = first;
            // Until a tick would lead out of the loop.
            for _ in 0..60 {
                bar.tick(0.05);
                let now = bar.studio.cursor;
                let on = if forward { now >= last } else { now <= last };
                assert!(on && (10_000..30_000).contains(&now), "{told} {last} {now}");
                last = now;
            }
            let edge = if forward { 30_000 } else { 10_000 };
            assert!(
                last != first && last.abs_diff(edge) <= 2400,
                "{told} {last}"
            );
            // The button stays down. No tick winds again, however short, also
            // after playback has gone round.
            for _ in 0..3 {
                for seconds in [0.001, 0.1, 0.002, 0.05, 0.01] {
                    let last = bar.studio.cursor;
                    bar.tick(seconds);
                    assert_eq!(bar.studio.cursor, last, "{told} {seconds}");
                }
                blocks(&mut room, &mut bar, 30);
            }
            assert!(bar.studio.winding_is_over() && bar.studio.playback.is_some());
            // The next press winds again.
            hold.turn(&mut bar, forward, false);
            bar.studio.run(Action::Seek(20_000))?;
            hold.turn(&mut bar, forward, true);
            for _ in 0..10 {
                bar.tick(0.05);
            }
            let now = bar.studio.cursor;
            assert!(now != 20_000 && (now > 20_000) == forward, "{told} {now}");
        }
    }
    Ok(())
}
#[test]
fn only_the_latest_press_winds() {
    let rate = 48_000;
    for (latch, first) in [(false, true), (false, false), (true, true), (true, false)] {
        for second in [true, false] {
            for (name, view, places) in WINDS {
                for desk_first in [true, false] {
                    let told = format!("{latch} {first} {second} {name} {desk_first}");
                    let mut bar = latched(view, 100);
                    bar.studio.preferences.winding.latch = latch;
                    let hold = |desk, forward| match desk {
                        true => Hold::Desk,
                        false => Hold::Screen(view, places[usize::from(forward)]),
                    };
                    let (old, new) = (hold(desk_first, first), hold(!desk_first, second));
                    old.turn(&mut bar, first, true);
                    for _ in 0..12 {
                        bar.tick(0.05);
                    }
                    new.turn(&mut bar, second, true);
                    for _ in 0..12 {
                        bar.tick(0.05);
                    }
                    // One speed and one direction with both of them down.
                    let last = bar.studio.cursor;
                    for _ in 0..20 {
                        bar.tick(0.05);
                    }
                    let now = bar.studio.cursor;
                    let gone = now.abs_diff(last) as f64 / rate as f64;
                    assert!((gone - 1.).abs() < 0.05, "{told} {gone}");
                    assert_eq!(now > last, second, "{told}");
                    // The older one does not take over again.
                    new.turn(&mut bar, second, false);
                    if latch {
                        bar.studio.button(brotools_surface::Button::Stop);
                    }
                    let last = bar.studio.cursor;
                    for _ in 0..20 {
                        bar.tick(0.05);
                    }
                    assert_eq!(bar.studio.cursor, last, "{told}");
                }
            }
        }
    }
}
#[test]
fn whatever_ends_a_held_wind_spends_the_press() {
    type End = fn(&mut Bar);
    let ends: [(&str, End); 5] = [
        ("stop", |bar| {
            bar.studio.button(brotools_surface::Button::Stop)
        }),
        ("seek", |bar| _ = bar.studio.run(Action::Seek(48_000_000))),
        ("undo", |bar| _ = bar.studio.run(Action::Undo(false))),
        ("session", |bar| bar.studio.path = "other".into()),
        ("dialog", |bar| {
            bar.studio.confirm_close = true;
            let ctx = bar.ctx.clone();
            bar.studio.wind(&ctx, false);
            bar.frame(vec![]);
            bar.studio.confirm_close = false;
        }),
    ];
    for (what, end) in ends {
        for latch in [false, true] {
            for forward in [true, false] {
                for hold in Hold::all(forward) {
                    let told = format!("{what} {latch} {forward} {}", hold.name());
                    let mut bar = latched(mix::View::Edit, 100);
                    bar.studio.preferences.winding.latch = latch;
                    hold.turn(&mut bar, forward, true);
                    let last = bar.studio.cursor;
                    for _ in 0..12 {
                        bar.tick(0.05);
                    }
                    assert_ne!(bar.studio.cursor, last, "{told}");
                    end(&mut bar);
                    bar.tick(0.05);
                    let last = bar.studio.cursor;
                    for seconds in [0.001, 0.1, 0.05, 0.05, 0.1, 0.1, 0.1, 0.1, 0.1] {
                        bar.tick(seconds);
                    }
                    assert_eq!(bar.studio.cursor, last, "{told}");
                }
            }
        }
    }
}
#[test]
fn what_ends_a_latched_wind() -> Result<()> {
    let stays = |bar: &mut Bar, what: &str| {
        assert!(bar.studio.winding_is_over(), "{what}");
        let last = bar.studio.cursor;
        assert_eq!(bar.wait(10), last, "{what}");
    };
    // Return to Zero, Go to End and Stop beside the two.
    for (x, to) in [(-35., Some(0)), (70., Some(6000 * 48_000)), (111., None)] {
        let mut bar = latched(mix::View::Edit, 1000);
        bar.click(REWIND);
        let last = bar.wait(5);
        bar.click(REWIND + vec2(x, 0.));
        let to = to.map_or(last..=last, |to| to..=to);
        let near = to.start().saturating_sub(48_000 * 3)..=*to.end();
        assert!(near.contains(&bar.studio.cursor), "{x}");
        stays(&mut bar, &x.to_string());
    }
    // Either end.
    for (n, end) in [0, 6000 * 48_000].into_iter().enumerate() {
        let mut bar = latched(mix::View::Edit, 3200);
        bar.studio.cursor = end.max(48_000) - 48_000 * n as u64 + 24_000 * (1 - n as u64);
        bar.click(REWIND + vec2(35. * n as f32, 0.));
        assert_eq!(bar.wait(40), end);
        stays(&mut bar, "end");
    }
    // Whatever goes through the session, also if it fails, but not saving.
    let all = [
        Action::Play,
        Action::Pause,
        Action::Stop,
        Action::Home,
        Action::Seek(5),
        Action::Cancel,
        Action::Undo(false),
        Action::Delete,
    ];
    for a in all {
        let mut bar = latched(mix::View::Edit, 1000);
        bar.click(REWIND);
        _ = bar.studio.run(a);
        assert!(bar.studio.winding_is_over());
    }
    let mut bar = latched(mix::View::Edit, 1000);
    bar.click(REWIND);
    _ = bar.studio.run(Action::RecoveryCopy);
    bar.studio.drop_marker();
    assert!(bar.studio.latched(false));
    // A dialog, another session, and none.
    let changes: [fn(&mut Bar); 4] = [
        |bar| bar.studio.confirm_close = true,
        |bar| bar.studio.path = "other".into(),
        |bar| bar.studio.doc = None,
        |bar| {
            let ctx = bar.ctx.clone();
            _ = ctx.run(Default::default(), |ctx| {
                bar.studio.surfaces(ctx, false);
            });
        },
    ];
    for change in changes {
        let mut bar = latched(mix::View::Edit, 1000);
        bar.click(REWIND);
        assert!(bar.studio.latched(false));
        change(&mut bar);
        bar.wait(1);
        stays(&mut bar, "change");
    }
    Ok(())
}
#[test]
fn a_latched_wind_and_playback() -> Result<()> {
    let mut room = hear::tests::Room::new()?;
    let mut bar = Bar::new(1920.);
    bar.studio = std::mem::take(&mut room.studio);
    bar.studio.preferences.winding.latch = true;
    bar.frame(vec![]);
    let [forward, stop, play] = [35., 111., 146.].map(|x| pos2(REWIND.x + x, REWIND.y));
    bar.studio.end = 600 * 48_000;
    bar.studio.run(Action::Play)?;
    // Play ends the wind and not playback.
    bar.click(forward);
    let last = bar.studio.cursor;
    assert!(bar.wait(3) > last && bar.studio.playback.is_some());
    bar.click(play);
    assert!(bar.studio.winding_is_over() && bar.studio.playback.is_some());
    // Stop ends both.
    bar.click(forward);
    assert!(bar.studio.latched(true));
    bar.click(stop);
    assert!(bar.studio.winding_is_over() && bar.studio.playback.is_none());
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
