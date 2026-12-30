//! What the Edit window's toolbar says about new notes.
use super::*;
use brotools_engine::midi::Grid;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput};

struct Bar {
    ctx: egui::Context,
    studio: Studio,
    time: f64,
}
impl Bar {
    fn new(notes: bool) -> Self {
        let mut studio = Studio::default();
        if notes {
            studio.add_midi(None).unwrap();
        }
        let mut bar = Self {
            ctx: egui::Context::default(),
            studio,
            time: 0.,
        };
        bar.frame(vec![]);
        bar
    }
    /// Returns every word on screen and where it is.
    fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
        self.time += 0.5;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400., 500.))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let studio = &mut self.studio;
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.toolbar(ui));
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
    fn click(&mut self, at: Pos2) -> Vec<(String, Pos2)> {
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(at)]);
        self.time -= 0.45;
        self.frame(vec![press(true)]);
        self.time -= 0.45;
        self.frame(vec![press(false)]);
        self.frame(vec![])
    }
    /// Open the menu and choose from it.
    fn choose(&mut self, words: &str) {
        let shown = self.click(DURATION);
        // The menu lies on top of the grid value, which can have the same name.
        let found = shown.iter().rfind(|t| t.0 == words);
        let at = found.unwrap_or_else(|| panic!("no {words} in {shown:?}")).1;
        self.click(at);
        // A value closes the menu, and a mark leaves it open.
        self.click(pos2(1200., 450.));
    }
    fn length(&self) -> Value {
        let grid = midi_track::note_value(self.studio.grid);
        self.studio.editors.entry.length(grid)
    }
}
/// The counters begin behind the modes, the zoom buttons and the tools.
const LEFT: f32 = 130. + 108. + 245.;
const DURATION: Pos2 = pos2(LEFT + 175., 66.);
const VELOCITY: Pos2 = pos2(LEFT + 208., 66.);
const SPEAKER: Pos2 = pos2(LEFT + 234., 66.);

#[test]
fn the_menu_sets_the_length_and_follows_the_grid() {
    let mut bar = Bar::new(true);
    assert_eq!(bar.length(), Value::new(4));
    bar.choose("1/8 note");
    assert_eq!(bar.length(), Value::new(8));
    bar.choose("Dotted");
    assert!(bar.length().dotted);
    bar.choose("Triplet");
    let triplet = Value {
        triplet: true,
        ..Value::new(8)
    };
    assert_eq!(bar.length(), triplet);
    bar.studio.grid = Grid::ThirtySecond;
    assert_eq!(bar.length(), triplet);
    bar.choose("Follow Grid");
    assert_eq!(bar.length(), Value::new(32));
    bar.studio.grid = Grid::Sixteenth;
    assert_eq!(bar.length(), Value::new(16));
    // Samples have no note value, so the one chosen before is used.
    bar.studio.grid = Grid::Samples(100);
    assert_eq!(bar.length(), triplet);
    // The value the grid has right now, but for good.
    bar.studio.grid = Grid::Sixteenth;
    bar.choose("1/16 note");
    bar.studio.grid = Grid::Quarter;
    assert_eq!(bar.length(), Value::new(16));
    // The MIDI Editor windows keep their own.
    bar.studio.open_midi_editor(0);
    let ed = &bar.studio.editors.open[0];
    assert_eq!(ed.entry, Entry::default());
}
#[test]
fn a_drag_sets_the_velocity_and_a_click_silences_edits() {
    let mut bar = Bar::new(true);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let there = VELOCITY - vec2(0., 20.);
    bar.frame(vec![Event::PointerMoved(VELOCITY)]);
    bar.frame(vec![press(VELOCITY, true)]);
    bar.frame(vec![Event::PointerMoved(VELOCITY - vec2(0., 10.))]);
    bar.frame(vec![Event::PointerMoved(there)]);
    bar.frame(vec![press(there, false)]);
    let louder = bar.studio.editors.entry.velocity;
    assert!((81..=127).contains(&louder), "{louder}");
    bar.click(SPEAKER);
    assert!(bar.studio.editors.silent);
    bar.click(SPEAKER);
    assert!(!bar.studio.editors.silent);
}
#[test]
fn a_length_without_a_symbol_is_written_out() {
    let value = |part, dotted, triplet| Value {
        part,
        dotted,
        triplet,
    };
    for (part, name) in [
        (0, "note-whole"),
        (2, "note-half"),
        (4, "note-quarter"),
        (64, "note-sixtyfourth"),
    ] {
        assert_eq!(symbol(Value::new(part)), Ok(name));
    }
    assert_eq!(symbol(value(8, false, true)), Ok("note-eighth-triplet"));
    for (value, words) in [
        (value(0, true, false), "1."),
        (value(2, false, true), "1/2T"),
        (value(64, true, false), "1/64."),
        (value(4, true, false), "1/4."),
        (value(16, false, true), "1/16T"),
    ] {
        assert_eq!(symbol(value), Err(words.into()));
        let mut bar = Bar::new(true);
        bar.studio.editors.entry.set(value, false);
        let shown = bar.frame(vec![]);
        let near = |t: &&(String, Pos2)| t.0 == words && (t.1 - DURATION).length() < 12.;
        assert!(shown.iter().any(|t| near(&t)), "{words}: {shown:?}");
    }
}
#[test]
fn nothing_answers_without_a_track_for_notes() {
    let mut bar = Bar::new(false);
    bar.click(SPEAKER);
    assert!(!bar.studio.editors.silent);
    let shown = bar.click(DURATION);
    assert!(!shown.iter().any(|t| t.0 == "Follow Grid"));
}
