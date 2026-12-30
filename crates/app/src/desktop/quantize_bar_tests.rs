//! The Quantize Controls of the Edit window, driven with the mouse.
use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput};

/// Where the group begins by default.
const LEFT: f32 = 983.;
const GRID: Pos2 = pos2(LEFT + 100., 20.);
const STRENGTH: Pos2 = pos2(LEFT + 30., 39.);
const STRONG: Pos2 = pos2(LEFT + 72., 39.);
const SWING: Pos2 = pos2(LEFT + 105., 39.);
const SWUNG: Pos2 = pos2(LEFT + 140., 39.);
const NOW: Pos2 = pos2(LEFT + 40., 68.);
const PAGE: Pos2 = pos2(LEFT + 120., 68.);

struct Desk {
    ctx: egui::Context,
    studio: Studio,
    time: f64,
    mods: Modifiers,
    high: f32,
    /// Whether the toolbar is drawn.
    bar: bool,
    /// Whether it is another window with that toolbar that gets the events.
    other: bool,
    /// Whether the one that gets no events is drawn as often, as in the app.
    both: bool,
    /// The keys that were lit in the last frame.
    lit: Vec<Rect>,
}
impl Desk {
    /// Notes close to every eighth.
    fn new() -> Self {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        let note = |n: u64| brotools_engine::midi::NoteEdit {
            channel: 0,
            key: 60 + n as u8,
            velocity: 90,
            tick: n * 240 + 30,
            length: 100,
        };
        let edits = (0..4).map(|n| (0, (None, Some(note(n))))).collect();
        studio
            .edit_midi(|doc| midi_edit::write(doc, edits))
            .unwrap();
        studio.history = History::default();
        let mut span = tools::Span::new(0, 0);
        span.extend(0, 48_000);
        studio.span = Some(span);
        studio.picked();
        let mut desk = Self {
            ctx: egui::Context::default(),
            studio,
            time: 0.,
            mods: Modifiers::NONE,
            high: 1_000.,
            bar: true,
            other: false,
            both: false,
            lit: vec![],
        };
        desk.frame(vec![]);
        desk.frame(vec![]);
        desk
    }
    fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
        if std::mem::take(&mut self.both) {
            self.other ^= true;
            self.frame(vec![]);
            self.other ^= true;
            let shown = self.frame(events);
            self.both = true;
            return shown;
        }
        self.time += 0.05;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1_920., self.high))),
            time: Some(self.time),
            modifiers: self.mods,
            events,
            ..Default::default()
        };
        let (studio, bar, other) = (&mut self.studio, self.bar, self.other);
        let second = egui::ViewportId::from_hash_of("other");
        if other {
            input.viewport_id = second;
            let window = input.viewports.entry(input.viewport_id).or_default();
            window.parent = Some(egui::ViewportId::ROOT);
        }
        let out = self.ctx.run(input, |ctx| {
            if !other {
                // It stays open, or it would lose its focus.
                ctx.set_embed_viewports(false);
                ctx.show_viewport_deferred(second, Default::default(), |_, _| ());
                studio.midi_ops_window(ctx);
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    if bar {
                        ui.push_id(other, |ui| studio.toolbar(ui));
                    }
                });
        });
        let lit = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.fill == toolbar::BLUE => Some(r.rect),
            _ => None,
        });
        self.lit = lit.collect();
        let texts = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => {
                let middle = t.visual_bounding_rect().center();
                Some((t.galley.text().to_owned(), middle))
            }
            _ => None,
        });
        texts.collect()
    }
    fn button(&mut self, pos: Pos2, pressed: bool) {
        let modifiers = self.mods;
        self.frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        }]);
    }
    fn click(&mut self, pos: Pos2) -> Vec<(String, Pos2)> {
        self.time += 1.;
        self.frame(vec![Event::PointerMoved(pos)]);
        self.button(pos, true);
        self.button(pos, false);
        self.frame(vec![])
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.time += 1.;
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, true);
        for n in 1..=4 {
            let at = from + (to - from) * (n as f32 / 4.);
            self.frame(vec![Event::PointerMoved(at)]);
        }
        self.button(to, false);
        self.frame(vec![]);
    }
    fn key(&mut self, key: egui::Key, modifiers: Modifiers) -> Vec<(String, Pos2)> {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
        self.frame(vec![])
    }
    fn scroll(&mut self, at: Pos2, by: f32) -> Vec<(String, Pos2)> {
        self.frame(vec![Event::PointerMoved(at)]);
        for _ in 0..20 {
            self.frame(vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., by),
                modifiers: Modifiers::NONE,
            }]);
        }
        for _ in 0..20 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }
    /// Writes over what is in a field.
    fn write(&mut self, at: Pos2, text: &str) {
        self.click(at);
        self.key(egui::Key::A, Modifiers::COMMAND);
        self.frame(vec![Event::Text(text.into())]);
    }
    /// Whether the command does nothing but open the page.
    fn blocked(&mut self) -> bool {
        self.studio.editing.midi_ops.open = false;
        self.studio.quantize_now();
        self.frame(vec![]);
        self.frame(vec![]);
        let ops = &self.studio.editing.midi_ops;
        let shown = ops.open && ops.page == Page::Quantize;
        shown && self.starts() == PLAYED && self.studio.history.done() == 0
    }
    fn settings(&mut self) -> &mut Settings {
        &mut self.studio.editing.midi_ops.settings
    }
    fn starts(&self) -> Vec<u64> {
        let doc = self.studio.doc.as_ref().unwrap();
        let events = doc.tracks[0].midi.as_ref().unwrap().events.iter();
        events
            .filter(|e| e.status == 0x90)
            .map(|e| e.tick)
            .collect()
    }
}
const PLAYED: [u64; 4] = [30, 270, 510, 750];

#[test]
fn the_toolbar_changes_the_settings_of_the_page() {
    let mut desk = Desk::new();
    assert_eq!(desk.settings().strength, (false, 75));
    desk.click(STRENGTH);
    desk.click(SWING);
    assert_eq!(desk.settings().strength, (true, 75));
    assert_eq!(desk.settings().swing, (true, 50));
    desk.click(STRENGTH);
    desk.click(SWING);
    assert_eq!(desk.settings().strength, (false, 75));
    assert_eq!(desk.settings().swing, (false, 50));
    // A new value also turns it on.
    desk.drag(STRONG, STRONG + vec2(20., 0.));
    desk.drag(SWUNG, SWUNG + vec2(20., 0.));
    let (on, strength) = desk.settings().strength;
    assert!(on && strength > 75, "{strength}");
    let (on, swing) = desk.settings().swing;
    assert!(on && swing > 50, "{swing}");
    let shown = desk.click(GRID);
    let entry = shown.iter().rfind(|w| w.0 == "1/8 triplet").unwrap().1;
    let shown = desk.click(entry);
    assert_eq!(desk.settings().grid_name(), "1/8 triplet");
    assert!(shown.iter().any(|w| w.0 == "1/8 triplet"));
    // What is set on the page is shown here.
    desk.settings().strength.1 = 33;
    desk.settings().swing.1 = 123;
    let shown = desk.frame(vec![]);
    for value in ["33%", "123%"] {
        assert!(shown.iter().any(|w| w.0 == value), "{value} {shown:?}");
    }
    // None of it changes the session.
    assert_eq!(desk.starts(), PLAYED);
    assert_eq!(desk.studio.history.done(), 0);
}
#[test]
fn a_value_can_be_typed() {
    let mut desk = Desk::new();
    for (text, value) in [("60", 60), ("45%", 45), ("250", 100), ("soft", 100)] {
        desk.click(STRONG);
        desk.frame(vec![Event::Text(text.into())]);
        for pressed in [true, false] {
            desk.frame(vec![Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
        desk.frame(vec![]);
        assert_eq!(desk.settings().strength, (true, value), "{text}");
    }
}
#[test]
fn an_unreadable_value_blocks_until_it_is_put_right() {
    let enter = |desk: &mut Desk| desk.key(egui::Key::Enter, Modifiers::NONE);
    for (field, on_page) in [
        (STRONG, false),
        (STRONG, true),
        (SWUNG, false),
        (SWUNG, true),
    ] {
        let mut desk = Desk::new();
        desk.write(field, "soft");
        // Also while it is still being written.
        assert!(desk.blocked());
        let shown = enter(&mut desk);
        assert!(desk.blocked());
        desk.studio.editing.midi_ops.open = false;
        desk.click(NOW);
        assert!(desk.studio.editing.midi_ops.open);
        assert_eq!(desk.starts(), PLAYED);
        // It stays as it was written, in the toolbar and on the page.
        assert!(shown.iter().any(|w| w.0 == "soft"));
        let shown = desk.frame(vec![]);
        let places: Vec<_> = shown.iter().filter(|w| w.0 == "soft").collect();
        assert_eq!(places.len(), 2, "{places:?}");
        let page = places.iter().find(|w| w.1.y > 100.).unwrap().1;
        desk.write(if on_page { page } else { field }, "40");
        enter(&mut desk);
        let shown = desk.frame(vec![]);
        assert!(!shown.iter().any(|w| w.0 == "soft"));
        let to = desk.settings();
        let value = if field == STRONG {
            (to.strength.0, to.strength.1.into())
        } else {
            to.swing
        };
        assert_eq!(value, (true, 40u16));
        // Enter on the page has applied it already.
        assert_eq!(desk.studio.history.done(), usize::from(on_page));
        if !on_page {
            desk.studio.quantize_now();
        }
        desk.frame(vec![]);
        assert_eq!(desk.studio.history.done(), 1, "{}", desk.studio.status);
    }
}
#[test]
fn a_value_given_up_or_left_behind_is_not_forgotten() {
    // Escape gives it up.
    let mut desk = Desk::new();
    desk.write(STRONG, "soft");
    desk.key(egui::Key::Escape, Modifiers::NONE);
    assert_eq!(desk.settings().strength, (false, 75));
    assert!(!desk.blocked());
    // The toolbar goes away while it is written, or it goes on in the other field.
    for away in [true, false] {
        let mut desk = Desk::new();
        desk.write(STRONG, "soft");
        if away {
            desk.bar = false;
        } else {
            desk.write(SWUNG, "20");
        }
        desk.frame(vec![]);
        assert!(desk.blocked(), "{away}");
        let shown = desk.frame(vec![]);
        assert!(shown.iter().any(|w| w.0 == "soft" && w.1.y > 100.));
    }
    // What is unreadable on the page is marked in the toolbar as well.
    let mut desk = Desk::new();
    desk.settings().strength.1 = 33;
    desk.click(PAGE);
    let shown = desk.frame(vec![]);
    let page = shown
        .iter()
        .find(|w| w.0 == "33%" && w.1.y > 100.)
        .unwrap()
        .1;
    desk.write(page, "soft");
    desk.click(SWING);
    desk.studio.editing.midi_ops.open = false;
    let shown = desk.frame(vec![]);
    assert!(shown.iter().any(|w| w.0 == "soft" && w.1.y < 100.));
    assert!(desk.blocked());
}
#[test]
fn a_value_left_for_another_window_is_not_forgotten() {
    // Each window has its own focus, so the first field does not lose it.
    let mut desk = Desk::new();
    desk.write(STRONG, "soft");
    desk.other = true;
    desk.write(SWUNG, "20");
    assert_eq!(desk.settings().swing, (true, 20));
    desk.other = false;
    assert!(desk.blocked());
    let shown = desk.frame(vec![]);
    assert!(shown.iter().any(|w| w.0 == "soft" && w.1.y < 100.));
}
#[test]
fn the_latest_text_counts_when_two_toolbars_write_one_value() {
    for first in [false, true] {
        for (old, text) in [("soft", "100"), ("soft", "60"), ("30", "100")] {
            let mut desk = Desk::new();
            desk.both = true;
            desk.settings().strength = (true, 60);
            desk.other = first;
            desk.write(STRONG, old);
            // The first field keeps the keyboard in its own window.
            desk.other = !first;
            desk.write(STRONG, text);
            for other in [first, !first] {
                desk.other = other;
                let shown = desk.frame(vec![]);
                assert!(!shown.iter().any(|w| w.0 == old), "{old} {text} {shown:?}");
            }
            // Leaving it does not bring its text back either.
            desk.other = first;
            desk.click(SWUNG);
            desk.other = false;
            desk.frame(vec![]);
            assert_eq!(desk.settings().strength, (true, text.parse().unwrap()));
            assert!(!desk.blocked(), "{old} {text}");
        }
        // A text that cannot be read is the one that is marked.
        let mut desk = Desk::new();
        desk.both = true;
        desk.other = first;
        desk.write(STRONG, "soft");
        desk.other = !first;
        desk.write(STRONG, "half");
        desk.click(SWUNG);
        for other in [first, !first] {
            desk.other = other;
            let shown = desk.frame(vec![]);
            assert!(shown.iter().any(|w| w.0 == "half"), "{shown:?}");
            assert!(!shown.iter().any(|w| w.0 == "soft"), "{shown:?}");
        }
        desk.other = false;
        assert!(desk.blocked());
    }
}
#[test]
fn a_text_that_comes_with_enter_counts_as_well() {
    // Both reach the field in one frame, so it has lost the keyboard by then.
    let enter = |desk: &mut Desk, at, text: &str| {
        desk.click(at);
        desk.key(egui::Key::A, Modifiers::COMMAND);
        let key = Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        desk.frame(vec![Event::Text(text.into()), key]);
    };
    let page = |desk: &mut Desk| {
        desk.settings().strength = (true, 60);
        desk.click(PAGE);
        let shown = desk.frame(vec![]);
        let value = shown.iter().find(|w| w.0 == "60%" && w.1.y > 100.);
        value.unwrap().1
    };
    for text in ["100", "60"] {
        // From one toolbar to the other, then from the page, then to it.
        for (from, to) in [
            ((false, false), (true, false)),
            ((true, false), (false, false)),
            ((false, true), (true, false)),
            ((true, false), (false, true)),
        ] {
            let mut desk = Desk::new();
            let field = page(&mut desk);
            desk.both = true;
            let at = |on_page| if on_page { field } else { STRONG };
            desk.other = from.0;
            desk.write(at(from.1), "soft");
            desk.other = to.0;
            enter(&mut desk, at(to.1), text);
            for other in [true, false] {
                desk.other = other;
                let shown = desk.frame(vec![]);
                let old = shown.iter().any(|w| w.0 == "soft");
                assert!(!old, "{from:?} {to:?} {text} {shown:?}");
            }
            let number = text.parse().unwrap();
            assert_eq!(desk.settings().strength, (true, number));
            assert!(!desk.blocked(), "{from:?} {to:?} {text}");
        }
    }
}
#[test]
fn apply_waits_for_what_is_being_written_in_a_toolbar() {
    for other in [false, true] {
        let mut desk = Desk::new();
        desk.settings().strength = (true, 50);
        desk.click(PAGE);
        let shown = desk.frame(vec![]);
        let apply = shown.iter().find(|w| w.0 == "Apply").unwrap().1;
        desk.other = other;
        desk.write(STRONG, "soft");
        desk.other = false;
        // Pressed and let go before the field in the toolbar has noticed.
        desk.time += 1.;
        let press = |pressed| Event::PointerButton {
            pos: apply,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for events in [
            vec![Event::PointerMoved(apply)],
            vec![press(true), press(false)],
        ] {
            desk.frame(events);
            // The other window is drawn as often, with the keyboard in its field.
            desk.other = other;
            desk.frame(vec![]);
            desk.other = false;
        }
        let shown = desk.frame(vec![]);
        assert_eq!(desk.starts(), PLAYED, "{other}");
        assert_eq!(desk.studio.history.done(), 0);
        assert!(desk.studio.status.starts_with("Error"));
        assert_eq!(shown.iter().filter(|w| w.0 == "soft").count(), 2);
        // The next keys go to the field on the page.
        desk.key(egui::Key::A, Modifiers::COMMAND);
        desk.frame(vec![Event::Text("100".into())]);
        desk.click(apply);
        assert_eq!(desk.starts(), [0, 240, 480, 720]);
    }
}
#[test]
fn the_latest_text_counts_when_two_windows_write_one_value() {
    let page = |desk: &mut Desk| {
        desk.settings().strength = (true, 60);
        desk.click(PAGE);
        let shown = desk.frame(vec![]);
        let value = shown.iter().find(|w| w.0 == "60%" && w.1.y > 100.);
        value.unwrap().1
    };
    // Both draw in turn, as in the app.
    let there = |desk: &mut Desk| {
        desk.other = true;
        let shown = desk.frame(vec![]);
        desk.other = false;
        shown
    };
    let pressed = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let has = |shown: &[(String, Pos2)], text| shown.iter().any(|w| w.0 == text);
    for (old, text, starts) in [
        ("soft", "half", PLAYED),
        ("soft", "100", [0, 240, 480, 720]),
        ("soft", "60", [12, 252, 492, 732]),
        ("30", "100", [0, 240, 480, 720]),
    ] {
        let mut desk = Desk::new();
        let field = page(&mut desk);
        desk.other = true;
        desk.write(STRONG, old);
        desk.other = false;
        for events in [vec![Event::PointerMoved(field)], vec![]] {
            desk.frame(events);
            there(&mut desk);
        }
        for pressed in [true, false] {
            desk.button(field, pressed);
            there(&mut desk);
        }
        desk.mods = Modifiers::COMMAND;
        desk.frame(vec![pressed(egui::Key::A, Modifiers::COMMAND)]);
        desk.mods = Modifiers::NONE;
        there(&mut desk);
        desk.frame(vec![Event::Text(text.into())]);
        there(&mut desk);
        desk.frame(vec![pressed(egui::Key::Enter, Modifiers::NONE)]);
        there(&mut desk);
        let shown = [desk.frame(vec![]), there(&mut desk)];
        assert_eq!(desk.starts(), starts, "{text}");
        assert!(!has(&shown[0], old) && !has(&shown[1], old), "{shown:?}");
        if text == "half" {
            assert!(has(&shown[0], text) && has(&shown[1], text), "{shown:?}");
            continue;
        }
        assert!(has(&shown[1], text), "{shown:?}");
        // Leaving the older field does not bring its text back.
        desk.other = true;
        desk.click(SWUNG);
        desk.other = false;
        assert_eq!(desk.settings().strength, (true, text.parse().unwrap()));
        assert!(!desk.blocked());
    }
    // And the other way round, from the page to a toolbar.
    for (old, text) in [("soft", "100"), ("soft", "60"), ("30", "100")] {
        let mut desk = Desk::new();
        let field = page(&mut desk);
        desk.write(field, old);
        desk.other = true;
        desk.write(STRONG, text);
        desk.other = false;
        let shown = desk.frame(vec![]);
        assert!(!has(&shown, old), "{old} {text} {shown:?}");
        desk.click(SWUNG);
        assert_eq!(desk.settings().strength, (true, text.parse().unwrap()));
        assert!(!desk.blocked(), "{old} {text}");
    }
    // A value that is dragged replaces a text as well.
    for on_page in [true, false] {
        let mut desk = Desk::new();
        let field = page(&mut desk);
        let (first, then) = if on_page {
            (field, STRONG)
        } else {
            (STRONG, field)
        };
        desk.other = !on_page;
        desk.write(first, "soft");
        // Both are drawn in turn.
        let mut turn = |events| {
            desk.other = on_page;
            desk.frame(events);
            desk.other = !on_page;
            desk.frame(vec![]);
            desk.other = false;
        };
        let press = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        turn(vec![Event::PointerMoved(then)]);
        turn(vec![press(then, true)]);
        for by in [10., 20.] {
            turn(vec![Event::PointerMoved(then + vec2(by, 0.))]);
        }
        turn(vec![press(then + vec2(20., 0.), false)]);
        let shown = [desk.frame(vec![]), there(&mut desk)];
        assert!(!shown.iter().any(|s| has(s, "soft")), "{on_page} {shown:?}");
        assert_ne!(desk.settings().strength.1, 60);
        assert!(!desk.blocked(), "{on_page}");
    }
    // A field that is only left has written nothing.
    let mut desk = Desk::new();
    let field = page(&mut desk);
    desk.click(field);
    desk.other = true;
    desk.write(STRONG, "soft");
    desk.other = false;
    desk.click(SWUNG);
    assert!(desk.blocked());
}
#[test]
fn escape_gives_up_a_marked_value_too() {
    for (field, on_page) in [
        (STRONG, false),
        (STRONG, true),
        (SWUNG, false),
        (SWUNG, true),
    ] {
        let mut desk = Desk::new();
        desk.click(PAGE);
        desk.write(field, "soft");
        desk.key(egui::Key::Enter, Modifiers::NONE);
        // A key for something else leaves it marked.
        desk.key(egui::Key::Escape, Modifiers::NONE);
        let shown = desk.frame(vec![]);
        let page = shown.iter().find(|w| w.0 == "soft" && w.1.y > 100.);
        let page = page.unwrap().1;
        desk.click(if on_page { page } else { field });
        desk.key(egui::Key::Escape, Modifiers::NONE);
        let shown = desk.frame(vec![]);
        assert!(!shown.iter().any(|w| w.0 == "soft"));
        assert_eq!(desk.settings().strength, (false, 75));
        assert_eq!(desk.settings().swing, (false, 50));
        assert!(!desk.blocked());
    }
}
#[test]
fn every_grid_can_be_reached_in_a_low_window() {
    let mut desk = Desk::new();
    desk.high = 300.;
    let shown = desk.click(GRID);
    let first = shown.iter().find(|w| w.0 == "1/1");
    let first = first.unwrap_or_else(|| panic!("{shown:?}")).1;
    assert!(first.y > 0. && first.y < 300., "{first}");
    let shown = desk.scroll(first, -100.);
    let last = shown.iter().find(|w| w.0 == "Follow Bars|Beats Grid");
    let last = last.unwrap_or_else(|| panic!("{shown:?}")).1;
    assert!(last.y < 300., "{last}");
    desk.click(last);
    assert_eq!(desk.settings().grid_name(), "Follow Grid");
    desk.click(GRID);
    let shown = desk.scroll(first, 100.);
    let first = shown.iter().find(|w| w.0 == "1/1").unwrap().1;
    desk.click(first);
    assert_eq!(desk.settings().grid_name(), "1/1 note");
    assert_eq!(desk.settings().grid_art(), Some("note-whole"));
    // The Quantize page and the toolbars take it from the same place as others.
    use brotools_engine::Shape;
    for part in [1, 2, 4, 8, 16, 32, 64] {
        for shape in [Shape::Straight, Shape::Dotted, Shape::Triplet] {
            desk.settings().note = Some((part, shape));
            let (dotted, triplet) = (shape == Shape::Dotted, shape == Shape::Triplet);
            let art = icons::note_beside(part.into(), dotted, triplet);
            assert!(art.is_some());
            assert_eq!(desk.settings().grid_art(), art);
        }
    }
}
#[test]
fn the_button_quantizes_with_these_settings_in_one_step() {
    let mut desk = Desk::new();
    desk.click(NOW);
    assert_eq!(desk.starts(), [0, 240, 480, 720], "{}", desk.studio.status);
    assert_eq!(desk.studio.history.done(), 1);
    desk.studio.action(Action::Undo(false));
    assert_eq!(desk.starts(), PLAYED);
    // Half of the way.
    desk.settings().strength.1 = 50;
    desk.click(STRENGTH);
    desk.click(NOW);
    assert_eq!(desk.starts(), [15, 255, 495, 735]);
    // Without a session there is nothing to press.
    let mut desk = Desk::new();
    desk.studio.doc = None;
    desk.frame(vec![]);
    desk.click(NOW);
    assert!(!desk.studio.editing.midi_ops.now);
}
#[test]
fn the_gear_opens_the_page_and_tells_of_more() {
    let mut desk = Desk::new();
    let ops = &mut desk.studio.editing.midi_ops;
    ops.page = Page::Transpose;
    desk.click(PAGE);
    let ops = &desk.studio.editing.midi_ops;
    assert!(ops.open && ops.page == Page::Quantize);
    assert!(!desk.settings().has_more());
    desk.settings().strength.0 = true;
    desk.settings().swing.0 = true;
    assert!(!desk.settings().has_more());
    // The gear is lit for as long as something else is on.
    for on in [false, true, false] {
        desk.settings().offset.0 = on;
        desk.frame(vec![]);
        assert_eq!(desk.lit.iter().any(|r| r.contains(PAGE)), on);
    }
}
#[test]
fn a_move_presses_nothing_in_the_group() {
    for from in [GRID, STRENGTH, STRONG, SWING, SWUNG, NOW, PAGE] {
        let mut desk = Desk::new();
        let before = format!("{:?}", desk.settings());
        desk.mods = Modifiers::COMMAND;
        desk.drag(from, pos2(20., 40.));
        desk.mods = Modifiers::NONE;
        assert_eq!(format!("{:?}", desk.settings()), before, "{from:?}");
        assert_eq!(desk.starts(), PLAYED, "{from:?}");
        assert!(!desk.studio.editing.midi_ops.open);
        // It is in front now, and works there.
        desk.click(NOW - vec2(LEFT, 0.));
        assert_eq!(desk.starts(), [0, 240, 480, 720], "{from:?}");
    }
}
