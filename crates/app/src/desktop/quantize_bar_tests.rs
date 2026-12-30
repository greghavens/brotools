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
            lit: vec![],
        };
        desk.frame(vec![]);
        desk.frame(vec![]);
        desk
    }
    fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1_920., 1_000.))),
            time: Some(self.time),
            modifiers: self.mods,
            events,
            ..Default::default()
        };
        let studio = &mut self.studio;
        let out = self.ctx.run(input, |ctx| {
            studio.midi_ops_window(ctx);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.toolbar(ui));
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
