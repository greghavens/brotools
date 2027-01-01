//! The real window, driven with the mouse and the keys.
use super::*;
use brotools_engine::{
    Controller,
    midi::{Note, NoteEdit},
};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};

struct Rig {
    studio: Studio,
    ed: Editor,
    ctx: egui::Context,
    time: f64,
    mods: Modifiers,
}
const PPQ: u64 = 480;

fn note(key: u8, tick: u64, length: u64) -> NoteEdit {
    NoteEdit {
        channel: 0,
        key,
        velocity: 90,
        tick,
        length,
    }
}
impl Rig {
    /// Two instruments. The first has these notes and is shown.
    fn new(notes: &[NoteEdit]) -> Self {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        studio.add_midi(None).unwrap();
        let edits = notes.iter().map(|n| (0, (None, Some(*n)))).collect();
        studio
            .edit_midi(|doc| midi_edit::write(doc, edits))
            .unwrap();
        studio.zoom = 1.;
        studio.history = History::default();
        studio.open_midi_editor(0);
        let ed = studio.editors.open.remove(0);
        let mut rig = Self {
            studio,
            ed,
            ctx: egui::Context::default(),
            time: 0.,
            mods: Modifiers::NONE,
        };
        tools::menus_first(&rig.ctx);
        rig.frame(vec![]);
        rig.frame(vec![]);
        rig
    }
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        // Far enough apart that no two clicks are a double click.
        self.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
            time: Some(self.time),
            modifiers: self.mods,
            events,
            ..Default::default()
        };
        let (studio, ed) = (&mut self.studio, &mut self.ed);
        self.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.midi_editor(ui, ed));
            studio.midi_editor_keys(ctx, ed);
            if let Some(action) = studio.editors.pending.take() {
                studio.action(action);
            }
        })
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
    fn click(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.time -= 0.45;
        self.button(pos, true);
        self.time -= 0.45;
        self.button(pos, false);
        self.frame(vec![]);
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, true);
        for n in 1..=8 {
            let at = from + (to - from) * (n as f32 / 8.);
            self.frame(vec![Event::PointerMoved(at)]);
        }
        self.button(to, false);
        self.frame(vec![]);
    }
    fn key(&mut self, key: Key, mods: Modifiers) {
        self.mods = mods;
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }]);
        self.mods = Modifiers::NONE;
        self.frame(vec![]);
    }
    /// The middle of the row of a key, at a tick.
    fn at(&self, tick: u64, key: u8) -> Pos2 {
        let keys = self.studio.keys(&self.ed);
        let row = keys.iter().position(|k| *k == key).unwrap() as f32;
        let top = 37. + 4. * RULER;
        pos2(self.x(tick), top + (row + 0.5 - self.ed.top) * self.ed.high)
    }
    fn x(&self, tick: u64) -> f32 {
        let left = LIST_WIDE + 4. + lanes::HEADER + 1.;
        left + ((tick as f64 - self.ed.from) / PPQ as f64) as f32 * self.ed.wide
    }
    /// A height in the only lane, from nothing to the largest value.
    fn value(&self, part: f32) -> f32 {
        let foot = 640. - BOTTOM;
        let high = self.ed.lanes[0].high;
        foot - 5. - part * (high - 10.)
    }
    fn notes(&self, track: usize) -> Vec<(u8, u64, u64, u8)> {
        let doc = self.studio.doc.as_ref().unwrap();
        let events = roll::events(doc, track);
        let read = |n: &Note| {
            let tick = events[n.on].tick;
            (n.key, tick, events[n.off.unwrap()].tick - tick, n.velocity)
        };
        self.studio.score.notes[track].iter().map(read).collect()
    }
    fn values(&self, kind: Controller) -> Vec<(u64, u16)> {
        let doc = self.studio.doc.as_ref().unwrap();
        doc.tracks[0].midi.as_ref().unwrap().values(kind, 0)
    }
    fn steps(&self) -> usize {
        self.studio.history.done()
    }
}

#[test]
fn dragging_a_note_moves_it_in_one_step() {
    let mut audition = Rig::new(&[note(60, 480, 480), note(64, 480, 480), note(67, 960, 480)]);
    let on = audition.studio.score.notes[0][0].on;
    audition
        .ed
        .hand
        .choose(audition.studio.doc.as_ref().unwrap(), [(0, on)].into());
    let selected = audition.ed.hand.chosen.clone();
    let original = audition.studio.doc.clone();
    let first = audition.at(700, 60);
    let second = audition.at(1100, 60);
    audition.key(Key::F9, Modifiers::NONE);
    assert_eq!(audition.ed.kit, Kit::Scrub);
    audition.frame(vec![Event::PointerMoved(first)]);
    audition.button(first, true);
    assert_eq!(
        audition.studio.editors.heard, 2,
        "{}",
        audition.studio.status
    );
    audition.frame(vec![Event::PointerMoved(first + vec2(2., 0.))]);
    assert_eq!(audition.studio.editors.heard, 2);
    audition.frame(vec![Event::PointerMoved(second)]);
    assert_eq!(audition.studio.editors.heard, 3);
    audition.frame(vec![Event::PointerMoved(first)]);
    assert_eq!(audition.studio.editors.heard, 5);
    audition.button(first, false);
    assert!(audition.ed.scrub.is_none());
    audition.studio.editors.silent = true;
    audition.drag(first, second);
    assert_eq!(audition.studio.editors.heard, 5);
    assert_eq!(audition.ed.hand.chosen, selected);
    assert_eq!(audition.studio.doc, original);
    assert_eq!(audition.steps(), 0);
    let mut rig = Rig::new(&[note(60, 480, 480), note(64, 480, 480)]);
    let from = rig.at(700, 60);
    let to = rig.at(700 + 250, 62);
    rig.drag(from, to);
    // The start lands on the grid of sixteenths.
    assert_eq!(rig.notes(0), [(64, 480, 480, 90), (62, 720, 480, 90)]);
    assert_eq!(rig.steps(), 1);
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    rig.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(rig.notes(0), [(60, 480, 480, 90), (64, 480, 480, 90)]);
}
#[test]
fn both_ends_of_a_note_trim() {
    let mut rig = Rig::new(&[note(60, 480, 960)]);
    let end = rig.at(1440, 60) - vec2(2., 0.);
    rig.drag(end, end + vec2(60., 0.));
    assert_eq!(rig.notes(0), [(60, 480, 1440, 90)]);
    let start = rig.at(480, 60) + vec2(2., 0.);
    rig.drag(start, start + vec2(30., 0.));
    assert_eq!(rig.notes(0), [(60, 720, 1200, 90)]);
    assert_eq!(rig.steps(), 2);
}
#[test]
fn the_pencil_writes_on_the_chosen_track_only() {
    let mut rig = Rig::new(&[]);
    rig.ed.shown.insert(1);
    rig.ed.pencil = BTreeSet::from([1]);
    rig.key(Key::F10, Modifiers::NONE);
    let place = rig.at(970, 60);
    rig.click(place);
    assert_eq!(rig.notes(1), [(60, 960, 480, 80)]);
    assert!(rig.notes(0).is_empty());
    assert_eq!(rig.steps(), 1);
    // Alt with the pencil erases.
    rig.mods = Modifiers::ALT;
    let place = rig.at(1100, 60);
    rig.click(place);
    rig.mods = Modifiers::NONE;
    assert!(rig.notes(1).is_empty());
}
#[test]
fn a_marquee_chooses_and_delete_removes() {
    let mut rig = Rig::new(&[note(60, 480, 240), note(62, 960, 240), note(70, 2400, 240)]);
    let (from, to) = (rig.at(200, 64), rig.at(1500, 58));
    rig.drag(from, to);
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    assert_eq!(rig.steps(), 0);
    rig.key(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.notes(0), [(70, 2400, 240, 90)]);
    assert_eq!(rig.steps(), 1);
}
#[test]
fn arrows_go_through_notes_and_change_them() {
    let mut rig = Rig::new(&[note(60, 480, 480), note(64, 960, 480)]);
    let place = rig.at(700, 60);
    rig.click(place);
    rig.key(Key::ArrowUp, Modifiers::NONE);
    rig.key(Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(rig.notes(0)[0], (49, 480, 480, 90));
    rig.key(Key::ArrowUp, Modifiers::COMMAND);
    rig.key(Key::ArrowLeft, Modifiers::ALT);
    assert_eq!(rig.notes(0)[0], (49, 480, 360, 95));
    assert_eq!(rig.steps(), 4);
    rig.key(Key::ArrowRight, Modifiers::NONE);
    rig.key(Key::ArrowUp, Modifiers::ALT);
    assert_eq!(rig.notes(0)[1..], [(64, 960, 480, 90), (65, 960, 480, 90)]);
    let mut rig = Rig::new(&[note(60, 480, 120), note(64, 960, 240)]);
    let grid = places(&rig.studio.toolbars.midi, 1130., rig.ed.expanded)
        .list
        .into_iter()
        .find(|(n, _)| *n == 4)
        .unwrap()
        .1
        .min;
    rig.click(grid + vec2(11., 18.));
    assert!(rig.ed.show_nudge);
    rig.click(pos2(1130. - 12., 18.));
    let entry = rig
        .frame(vec![])
        .shapes
        .into_iter()
        .find_map(|s| match s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Expanded Grid/Nudge Display" => Some(t.pos),
            _ => None,
        })
        .unwrap();
    rig.click(entry + vec2(3., 6.));
    assert!(rig.ed.both_steps);
    rig.key(Key::Escape, Modifiers::NONE);
    rig.studio
        .nudge
        .set(nudge::Value::Note(4, nudge::Feel::Straight));
    rig.key(Key::A, Modifiers::COMMAND);
    rig.key(Key::Minus, Modifiers::NONE);
    assert_eq!(rig.notes(0), [(60, 0, 120, 90), (64, 480, 240, 90)]);
    rig.key(Key::Minus, Modifiers::NONE);
    assert_eq!(rig.steps(), 1);
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    rig.key(Key::Plus, Modifiers::NONE);
    assert_eq!(rig.notes(0), [(60, 480, 120, 90), (64, 960, 240, 90)]);
    assert_eq!(rig.steps(), 2);
    rig.studio.run(Action::Undo(false)).unwrap();
    assert_eq!(rig.notes(0), [(60, 0, 120, 90), (64, 480, 240, 90)]);
    rig.key(Key::A, Modifiers::COMMAND);
    for _ in 0..2 {
        rig.frame(vec![Event::Key {
            key: Key::Plus,
            physical_key: Some(Key::Plus),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        rig.frame(vec![]);
    }
    assert_eq!(rig.notes(0), [(60, 960, 120, 90), (64, 1440, 240, 90)]);
}
#[test]
fn time_on_the_ruler_copies_notes_with_controllers() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 480, 240), note(64, 1920, 240)]);
    let wheel = Controller::Number(1);
    rig.studio
        .edit_midi(|doc| {
            doc.set_controller(0, wheel, 0, 0..960, &[(0, 10), (480, 90)])?;
            Ok(BTreeSet::new())
        })
        .unwrap();
    let from = pos2(rig.x(0) + 1., 45.);
    rig.drag(from, pos2(rig.x(960), 45.));
    assert_eq!(rig.ed.hand.span, Some(0..960));
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    rig.key(Key::D, Modifiers::COMMAND);
    // The copy begins where the selection ended and leaves the rest alone.
    let keys: Vec<_> = rig.notes(0).iter().map(|n| (n.0, n.1)).collect();
    assert_eq!(
        keys,
        [(60, 0), (62, 480), (60, 960), (62, 1440), (64, 1920)]
    );
    assert_eq!(
        rig.values(wheel),
        [(0, 10), (480, 90), (960, 10), (1440, 90)]
    );
    assert_eq!(rig.ed.hand.span, Some(960..1920));
    let done = rig.steps();
    rig.key(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.values(wheel), [(0, 10), (480, 90)]);
    assert_eq!((rig.notes(0).len(), rig.steps()), (3, done + 1));
}
#[test]
fn escape_on_the_ruler_leaves_the_cursor() {
    let mut r = Rig::new(&[note(60, 0, 1920)]);
    r.studio.turn_link();
    r.studio.put_insertion(12345);
    let cursor = r.studio.cursor;
    r.studio.insert_from_notes(&r.ed, Insert::Key);
    assert!(r.studio.tempo.take().is_some());
    r.studio.insert_from_notes(&r.ed, Insert::Chord);
    assert!(r.studio.tempo.take().is_some());
    r.studio.insert_from_notes(&r.ed, Insert::Meter);
    assert!(r.studio.editing.times.take().is_some());
    r.studio.insert_from_notes(&r.ed, Insert::Ruler);
    r.studio.insert_from_notes(&r.ed, Insert::Track);
    let doc = r.studio.doc.as_ref().unwrap();
    assert_eq!(doc.locations.len(), 2);
    assert!(doc.locations.iter().all(|l| l.start == 12345));
    assert_eq!(doc.locations[0].general.marker_track, None);
    assert_eq!(
        doc.locations[1].general.marker_track.as_ref(),
        Some(&doc.tracks[0].name)
    );
    let mut renamed = doc.clone();
    renamed
        .rename_tracks(&[(0, "Renamed".into())].into())
        .unwrap();
    assert_eq!(
        renamed.locations[1].general.marker_track.as_deref(),
        Some("Renamed")
    );
    let bytes = serde_json::to_vec(&doc.locations).unwrap();
    assert_eq!(
        serde_json::from_slice::<Vec<brotools_engine::Location>>(&bytes).unwrap(),
        doc.locations
    );
    assert_eq!(r.studio.cursor, cursor);
    r.studio.run(Action::Undo(false)).unwrap();
    assert_eq!(r.studio.doc.as_ref().unwrap().locations.len(), 1);

    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 1920, 240)]);
    let (from, to) = (pos2(rig.x(480), 45.), pos2(rig.x(1440), 45.));
    let before = rig.studio.cursor;
    rig.frame(vec![Event::PointerMoved(from)]);
    rig.button(from, true);
    rig.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
    rig.frame(vec![Event::PointerMoved(to)]);
    assert!(rig.ed.hand.span.is_some());
    rig.key(Key::Escape, Modifiers::NONE);
    rig.button(to, false);
    rig.frame(vec![]);
    assert_eq!(rig.studio.cursor, before);
    assert!(rig.ed.hand.span.is_none());
}
#[test]
fn pasting_on_another_track_uses_its_pencil() {
    let mut rig = Rig::new(&[note(60, 0, 240)]);
    let place = rig.at(100, 60);
    rig.click(place);
    rig.frame(vec![Event::Copy]);
    rig.ed.shown.insert(1);
    rig.ed.pencil = BTreeSet::from([1]);
    let place = pos2(rig.x(960), 45.);
    rig.click(place);
    rig.frame(vec![Event::Paste("notes".into())]);
    assert_eq!(rig.notes(1), [(60, 960, 240, 90)]);
    assert_eq!(rig.notes(0).len(), 1);
}
#[test]
fn stalks_and_pencil_change_velocities() {
    let mut rig = Rig::new(&[note(60, 480, 240), note(62, 960, 240), note(64, 1440, 240)]);
    let from = pos2(rig.x(480), rig.value(90. / 127.));
    rig.drag(from, pos2(from.x, rig.value(110. / 127.)));
    assert_eq!(rig.notes(0)[0].3, 110);
    assert_eq!(rig.steps(), 1);
    rig.ed.hand.let_go();
    rig.ed.kit = Kit::Pencil;
    rig.ed.shape = Shape::Line;
    let from = pos2(rig.x(480), rig.value(20. / 127.));
    rig.drag(from, pos2(rig.x(1440), rig.value(100. / 127.)));
    let loud: Vec<_> = rig.notes(0).iter().map(|n| n.3).collect();
    assert_eq!(loud, [20, 60, 100]);
    assert_eq!(rig.steps(), 2);
}
#[test]
fn escape_closes_a_menu_and_keeps_the_notes() {
    let mut rig = Rig::new(&[note(60, 0, 240)]);
    let place = rig.at(100, 60);
    rig.click(place);
    let chosen = rig.ed.hand.chosen.clone();
    assert!(!chosen.is_empty());
    rig.click(pos2(1118., 19.));
    assert!(egui::Popup::is_any_open(&rig.ctx));
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!egui::Popup::is_any_open(&rig.ctx));
    assert_eq!(rig.ed.hand.chosen, chosen);
    for mute in [true, false] {
        rig.studio.midi_command(&mut rig.ed, Do::Mute(mute));
        assert_eq!(rig.ed.hand.chosen, chosen);
        assert_eq!(rig.studio.notes_muted(&rig.ed), mute);
    }
    let width = rig.ed.wide;
    let bar = &mut rig.studio.toolbars.midi;
    bar.show(Part::Notation);
    let group = places(bar, 1130., rig.ed.expanded)
        .list
        .into_iter()
        .find(|p| bar.part(p.0) == Part::Notation)
        .unwrap();
    let at = group.1.min + vec2(19., 19.);
    for notation in [true, false] {
        rig.click(at);
        rig.frame(vec![]);
        assert_eq!(rig.ed.sheet.is_some(), notation);
        assert!(rig.ed.target && !rig.ed.score);
        assert_eq!(rig.ed.hand.chosen, chosen);
        if notation {
            rig.ed.magnify(1.25);
        }
    }
    assert_eq!(rig.ed.wide, width);
    // The next one is for the notes.
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(rig.ed.hand.chosen.is_empty());
}
#[test]
fn escape_gives_up_a_drawn_velocity() {
    let mut rig = Rig::new(&[note(60, 0, 480), note(64, 480, 480)]);
    rig.ed.kit = Kit::Pencil;
    let before = rig.notes(0);
    let y = |rig: &Rig, part| rig.value(part);
    let from = pos2(rig.x(0) - 3., y(&rig, 0.9));
    let to = pos2(rig.x(480) + 6., y(&rig, 0.2));
    rig.frame(vec![Event::PointerMoved(from)]);
    rig.button(from, true);
    rig.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
    rig.frame(vec![Event::PointerMoved(to)]);
    rig.key(Key::Escape, Modifiers::NONE);
    rig.button(to, false);
    rig.frame(vec![]);
    assert_eq!(rig.notes(0), before);
    assert_eq!(rig.steps(), 0);
}
#[test]
fn the_pencil_draws_controllers_and_the_trimmer_scales_them() {
    let mut rig = Rig::new(&[note(60, 0, 3840)]);
    let wheel = Controller::Number(1);
    rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
    rig.ed.kit = Kit::Pencil;
    rig.ed.shape = Shape::Line;
    let from = pos2(rig.x(480), rig.value(0.));
    rig.drag(from, pos2(rig.x(1440), rig.value(1.)));
    let drawn = rig.values(wheel);
    assert_eq!((drawn[0], *drawn.last().unwrap()), ((480, 0), (1440, 127)));
    assert!(drawn.is_sorted_by_key(|p| p.1) && drawn.len() > 60);
    assert_eq!(rig.steps(), 1);
    rig.ed.hand.span = Some(480..720);
    rig.ed.kit = Kit::Trim;
    let from = pos2(rig.x(600), rig.value(0.5));
    rig.drag(from, pos2(from.x, rig.value(0.5 + 20. / 127.)));
    let now = rig.values(wheel);
    assert_eq!(now[0], (480, 20));
    assert_eq!(now.last(), drawn.last());
    assert_eq!(rig.steps(), 2);
}
#[test]
fn a_drawn_pattern_turns_on_the_grid() {
    let mut rig = Rig::new(&[note(60, 0, 3840)]);
    let wheel = Controller::Number(1);
    rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
    rig.ed.kit = Kit::Pencil;
    rig.ed.shape = Shape::Square;
    rig.ed.grid = Value::new(4);
    let from = pos2(rig.x(480), rig.value(0.));
    rig.drag(from, pos2(rig.x(1680), rig.value(1.)));
    let drawn = rig.values(wheel);
    assert_eq!(drawn, [(480, 0), (960, 127), (1440, 0)]);
}
#[test]
fn a_stroke_that_the_view_carries_far_away_is_refused() {
    let mut rig = Rig::new(&[note(60, 0, 3840)]);
    let wheel = Controller::Number(1);
    for what in [What::Values(0, wheel, 0), What::Velocity] {
        for shape in [Shape::Square, Shape::Triangle] {
            rig.ed.lanes = vec![Lane::new(what)];
            rig.ed.kit = Kit::Pencil;
            rig.ed.shape = shape;
            rig.ed.grid = Value::new(16);
            (rig.ed.from, rig.studio.status) = (0., String::new());
            rig.frame(vec![]);
            let before = rig.studio.doc.clone();
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let (from, to) = (
                pos2(rig.x(480), rig.value(0.2)),
                pos2(rig.x(960), rig.value(0.8)),
            );
            rig.frame(vec![Event::PointerMoved(from)]);
            rig.frame(vec![button(from, true)]);
            rig.frame(vec![Event::PointerMoved(to)]);
            // The cursor goes on to a clip that is years away.
            rig.ed.from = 1e16;
            rig.frame(vec![Event::PointerMoved(to + vec2(1., 0.))]);
            rig.frame(vec![button(to, false)]);
            rig.frame(vec![]);
            assert_eq!(rig.studio.doc, before, "{shape:?}");
            assert!(
                rig.studio.status.contains("too long"),
                "{}",
                rig.studio.status
            );
        }
    }
}
fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
/// The view goes to the cursor, an hour away, while a stroke is drawn.
#[test]
fn a_stroke_ends_when_playback_jumps_the_view() -> Result<()> {
    let wheel = Controller::Number(1);
    let hour = 48_000 * 3_600;
    let mut rig = Rig::new(&[note(60, 0, 3840)]);
    rig.ed.scrolling = Scrolling::Follow;
    rig.studio.scrolling.mode = scrolling::Mode::Center;
    let middle = (LIST_WIDE + 4. + lanes::HEADER + 1. + 1130. - GUTTER) / 2.;
    for at in [0, rig.studio.end] {
        rig.studio.cursor = at;
        let shapes = rig.frame(vec![]).shapes;
        let tick = rig.studio.score.tick_at_frame(at)?;
        assert!((rig.x(tick) - middle).abs() < 0.1);
        assert!(shapes.iter().any(|s|matches!(&s.shape,egui::Shape::LineSegment{points,stroke} if stroke.color==C::from_rgb(82,150,255) && (points[0].x-middle).abs()<0.1)));
    }
    rig.studio.cursor = 0;
    rig.ed.kit = Kit::Pencil;
    rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
    rig.frame(vec![]);
    rig.click(rig.at(0, 64) - vec2(50., 0.));
    rig.click(pos2(middle - 50., rig.value(0.5)));
    assert_eq!(rig.steps(), 0);
    rig.studio.scrolling.mode = scrolling::Mode::Still;
    rig.ed.from = 100.;
    rig.frame(vec![]);
    assert_eq!(rig.ed.from, 100.);
    for (how, scrolling, plays) in [
        ("center", Scrolling::Center, true),
        ("follow page", Scrolling::Follow, true),
        ("page", Scrolling::Page, true),
        ("continuous", Scrolling::Continuous, true),
        ("after", Scrolling::After, false),
    ] {
        let mut rig = Rig::new(&[note(60, 0, 3840)]);
        rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
        (rig.ed.kit, rig.ed.shape) = (Kit::Pencil, Shape::Square);
        (rig.ed.grid, rig.ed.scrolling) = (Value::new(16), scrolling);
        rig.frame(vec![]);
        let before = rig.studio.doc.clone();
        let from = pos2(rig.x(480), rig.value(0.2));
        let to = pos2(rig.x(960), rig.value(0.8));
        rig.frame(vec![Event::PointerMoved(from)]);
        rig.frame(vec![button(from, true)]);
        rig.frame(vec![Event::PointerMoved(to)]);
        // Playback begins, or has just ended, where the cursor is.
        let doc = rig.studio.doc.clone().unwrap();
        let (mut out, _stage) = stage::Out::prepare("one".into(), 2, 0);
        let player = doc.metered(&rig.studio.path, &mut Default::default())?;
        rig.studio.playback = plays.then(|| out.play(player, None)).transpose()?;
        (rig.studio.cursor, rig.ed.played) = (hour, !plays);
        rig.frame(vec![Event::PointerMoved(to + vec2(1., 0.))]);
        assert!(rig.ed.from > 1e6, "{how} {}", rig.ed.from);
        rig.frame(vec![Event::PointerMoved(to + vec2(20., 0.))]);
        rig.frame(vec![button(to, false)]);
        rig.frame(vec![]);
        assert_eq!(rig.studio.doc, before, "{how}");
        // The next one is drawn where the view is now, also while it moves on.
        rig.frame(vec![Event::PointerMoved(from)]);
        rig.frame(vec![button(from, true)]);
        for n in 1..=4 {
            rig.studio.cursor += 800;
            rig.frame(vec![Event::PointerMoved(from.lerp(to, n as f32 / 4.))]);
        }
        rig.frame(vec![button(to, false)]);
        rig.frame(vec![]);
        let drawn = rig.values(wheel);
        assert!(!drawn.is_empty() && drawn[0].0 > 1_000_000, "{drawn:?}");
        rig.studio.playback = None;
    }
    Ok(())
}
/// Only the editing stops there.
#[test]
fn a_lane_is_drawn_beyond_the_last_tick() {
    let mut rig = Rig::new(&[note(60, 0, 3840)]);
    control(&mut rig, 0, &[(480, 64)]);
    rig.ed.lanes = vec![Lane::new(What::Values(0, Controller::Number(1), 0))];
    rig.frame(vec![]);
    let within = pos2(rig.x(960), rig.value(0.5));
    let mut lines = |at: Pos2| {
        rig.ed.from = u64::MAX as f64;
        rig.frame(vec![Event::PointerMoved(at)]);
        rig.ed.from = u64::MAX as f64;
        let all = rig.frame(vec![]).shapes.into_iter();
        let value = |s: &egui::Shape| match s {
            egui::Shape::LineSegment { stroke, .. } => stroke.width == 1.5,
            _ => false,
        };
        all.filter(|s| value(&s.shape)).count()
    };
    let away = lines(pos2(5., 5.));
    assert!(away > 0);
    assert_eq!(lines(within), away);
}
/// An older session can reach further than ticks do.
#[test]
fn nothing_is_put_beyond_the_last_tick() {
    let mut rig = Rig::new(&[note(60, 0, 3840)]);
    rig.ed.lanes = vec![
        Lane::new(What::Values(0, Controller::Number(1), 0)),
        Lane::new(What::Velocity),
    ];
    rig.frame(vec![]);
    let spots = [
        rig.at(960, 60),
        pos2(rig.x(960), rig.value(0.5)),
        pos2(rig.x(960), rig.value(0.5) - rig.ed.lanes[1].high),
    ];
    let before = rig.studio.doc.clone();
    for mode in [Mode::Slip, Mode::Grid] {
        rig.ed.mode = mode;
        for kit in [Kit::Pencil, Kit::Smart, Kit::Grab, Kit::Select, Kit::Trim] {
            rig.ed.kit = kit;
            for at in spots {
                rig.ed.from = u64::MAX as f64;
                rig.click(at);
                rig.ed.from = u64::MAX as f64;
                rig.drag(at, at + vec2(60., 10.));
                assert!(rig.ed.from > 1e19);
                assert_eq!(rig.studio.doc, before, "{kit:?}");
                let told = &rig.studio.status;
                assert!(!told.starts_with("Error"), "{kit:?} {told}");
            }
        }
    }
}
#[test]
fn an_impossible_edit_says_so_and_changes_nothing() {
    // One pitch cannot hold a note inside another.
    let mut rig = Rig::new(&[note(60, 0, 1920), note(62, 480, 240)]);
    let (from, to) = (rig.at(600, 62), rig.at(600, 60));
    let before = rig.studio.doc.clone();
    rig.drag(from, to);
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.steps(), 0);
    let out = rig.frame(vec![]);
    let shown = out.shapes.iter().any(|s| match &s.shape {
        egui::Shape::Text(t) => t.galley.text().contains("overlap"),
        _ => false,
    });
    assert!(shown, "{}", rig.studio.status);
}
#[test]
fn spot_mode_asks_for_the_place() {
    let mut rig = Rig::new(&[note(60, 480, 240)]);
    rig.key(Key::F3, Modifiers::NONE);
    let place = rig.at(600, 60);
    rig.click(place);
    assert!(rig.studio.editors.spot.is_some());
    rig.frame(vec![]);
    rig.key(Key::A, Modifiers::COMMAND);
    rig.frame(vec![Event::Text("3|1|000".into())]);
    rig.key(Key::Enter, Modifiers::NONE);
    assert_eq!(rig.notes(0), [(60, 2 * 1920, 240, 90)]);
    assert!(rig.studio.editors.spot.is_none());
    assert_eq!(rig.steps(), 1);
}
#[test]
fn notes_split_and_join() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    let place = pos2(rig.x(480), 45.);
    rig.click(place);
    rig.key(Key::E, Modifiers::COMMAND);
    assert_eq!(rig.notes(0), [(60, 0, 480, 90), (60, 480, 480, 90)]);
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    rig.studio.midi_command(&mut rig.ed, Do::Consolidate);
    assert_eq!(rig.notes(0), [(60, 0, 960, 90)]);
    assert_eq!(rig.steps(), 2);
}
#[test]
fn mute_and_solo_reach_every_shown_track() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    let record = pos2(19., 23.);
    rig.click(record);
    assert_eq!(rig.studio.arm.keys(), &[0].into());
    rig.ed.shown.insert(1);
    rig.click(record);
    assert_eq!(rig.studio.arm.keys(), &[0, 1].into());
    rig.ed.shown.remove(&0);
    rig.click(record);
    assert_eq!(rig.studio.arm.keys(), &[0].into());
    rig.studio
        .press_arm(1, arm::Press::Safe(arm::Reach::Isolated))
        .unwrap();
    rig.ed.shown.insert(0);
    rig.click(record);
    assert!(rig.studio.arm.keys().is_empty());
    rig.click(record);
    assert_eq!(rig.studio.arm.keys(), &[0].into());
    assert_eq!(rig.steps(), 0);
    rig.click(pos2(80., 23.));
    let muted = |rig: &Rig| {
        let doc = rig.studio.doc.as_ref().unwrap();
        doc.tracks.iter().map(|t| t.mute).collect::<Vec<_>>()
    };
    assert_eq!(muted(&rig), [true, true]);
    assert_eq!(rig.steps(), 1);
    rig.studio.solo.alone = true;
    rig.click(pos2(48., 23.));
    assert!(rig.studio.solo.has(0) && rig.studio.solo.has(1));
    rig.click(pos2(48., 23.));
    assert!(!rig.studio.solo.any());
}
#[test]
fn shrinking_the_dock_releases_focus_and_preserves_the_editor() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    rig.studio.dock_midi([0].into());
    let id = rig.studio.editors.open[0].id;
    for size in [vec2(1130., 720.), vec2(270., 130.), vec2(1130., 720.)] {
        rig.studio.editors.open[0].dock_focus = true;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        let _ = rig.ctx.run(input, |ctx| rig.studio.dock_panel(ctx, true));
        assert_eq!(rig.studio.editors.open[0].id, id);
        assert_eq!(rig.studio.editors.open[0].shown, [0].into());
        if size.x < 340. {
            assert!(!rig.studio.dock_focused());
        }
    }
}

#[test]
fn the_notes_menu_toggles_notation_only_in_a_roll() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    let menu = |rig: &mut Rig, pos| {
        rig.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            rig.time -= 0.45;
            rig.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        rig.frame(vec![])
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
                _ => None,
            })
            .collect::<std::collections::HashMap<_, _>>()
    };
    let pos = rig.at(480, 60);
    let wide = rig.ed.wide;
    rig.studio.open_score_editor(1);
    let words = menu(&mut rig, pos);
    rig.click(words["Display Notation"] + vec2(5., 5.));
    assert_eq!(rig.ed.roll_width, Some(wide));
    assert!(rig.ed.sheet.is_some());
    let words = menu(&mut rig, pos2(510., 280.));
    rig.click(words["Display Notation"] + vec2(5., 5.));
    assert!(rig.ed.sheet.is_none());
    assert_eq!(rig.ed.wide, wide);
    rig.ed = rig.studio.editors.open.remove(0);
    assert!(rig.ed.score && rig.ed.sheet.is_some());
    rig.frame(vec![]);
    let words = menu(&mut rig, pos2(510., 280.));
    assert!(words.contains_key("Open In MIDI Event List"));
    assert!(!words.contains_key("Display Notation"));
    assert_eq!(rig.ed.shown, [1].into());
}

#[test]
fn windows_open_once_and_close_with_their_session() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    rig.studio.open_midi_editor(0);
    rig.studio.open_midi_editor(1);
    assert_eq!(rig.studio.editors.open.len(), 1);
    assert_eq!(rig.studio.editors.open[0].shown, BTreeSet::from([1]));
    rig.studio.dock_midi([1].into());
    rig.studio.dock_midi([0, 1].into());
    assert_eq!(rig.studio.editors.open.len(), 2);
    assert!(rig.studio.editors.open[0].target);
    assert!(rig.studio.dock_open());
    assert!(!rig.studio.editors.open[1].target);
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 720.))),
        ..Default::default()
    };
    let _ = rig.ctx.run(input, |ctx| {
        rig.studio.dock_panel(ctx, true);
        assert!(ctx.available_rect().height() < 720.);
    });
    rig.studio.toggle_dock();
    assert!(!rig.studio.dock_open());
    rig.studio.toggle_dock();
    assert_eq!(rig.studio.editors.open[1].shown, [0, 1].into());
    rig.studio.editors.open[1].dock_focus = true;
    assert!(rig.studio.dock_focused());
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 720.))),
        events: vec![Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = rig.ctx.run(input, |ctx| rig.studio.dock_panel(ctx, true));
    assert!(!rig.studio.dock_focused());
    // A track in front of the others keeps every window on its own.
    let mut doc = rig.studio.doc.clone().unwrap();
    doc.tracks
        .insert(0, brotools_engine::Track::auxiliary("Verb".into()));
    let path = rig.studio.path.clone();
    rig.studio
        .refresh(doc, path.clone(), MediaPool::default())
        .unwrap();
    assert_eq!(rig.studio.editors.open[0].shown, BTreeSet::from([2]));
    assert_eq!(rig.studio.editors.open[1].shown, BTreeSet::from([1, 2]));
    let other = path.with_file_name("Other.brotools");
    rig.studio
        .refresh(blank(), other, MediaPool::default())
        .unwrap();
    assert!(rig.studio.editors.open.is_empty());
}
#[test]
fn notes_in_the_edit_window_move_too() {
    let mut rig = Rig::new(&[note(60, 960, 960)]);
    let whole = |rig: &mut Rig, events| {
        rig.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
            time: Some(rig.time),
            events,
            ..Default::default()
        };
        let studio = &mut rig.studio;
        rig.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.timeline(ui));
            studio.shortcuts(ctx);
        })
    };
    whole(&mut rig, vec![]);
    let left = rig.studio.show.header();
    let wide = 1130. - left - GUTTER;
    let (end, rate) = (rig.studio.end as f32, 48_000.);
    // Half a second is a quarter note.
    let x = |tick: f32| left + tick / PPQ as f32 * rate / 2. / end * wide;
    let y = rig.studio.show.rulers() + tracks::MEDIUM / 2.;
    let from = pos2(x(1440.), y);
    let to = pos2(x(1440. - 480.), y);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    whole(&mut rig, vec![Event::PointerMoved(from)]);
    whole(&mut rig, vec![press(from, true)]);
    whole(&mut rig, vec![Event::PointerMoved(from.lerp(to, 0.5))]);
    whole(&mut rig, vec![Event::PointerMoved(to)]);
    whole(&mut rig, vec![press(to, false)]);
    let moved = rig.notes(0);
    assert_eq!((moved[0].0, moved[0].2), (60, 960));
    assert!(moved[0].1.abs_diff(480) < 8, "{moved:?}");
    assert_eq!(rig.steps(), 1);
    assert!(rig.studio.span.is_none());
    let key = Event::Key {
        key: Key::Delete,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    whole(&mut rig, vec![key]);
    assert!(rig.notes(0).is_empty());
    assert_eq!(rig.steps(), 2);
}
#[test]
fn the_window_menu_opens_beside_its_button() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    let words = |out: egui::FullOutput| {
        let text = out.shapes.into_iter().filter_map(|s| match s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
            _ => None,
        });
        text.collect::<Vec<_>>()
    };
    rig.click(pos2(1130. - 12., 18.));
    let shown = words(rig.frame(vec![]));
    let find = |shown: &[(String, Pos2)], name: &str| {
        let found = shown.iter().find(|w| w.0 == name);
        found.map(|w| w.1 + vec2(4., 6.))
    };
    let place = find(&shown, "Selection Display").expect("the menu is open");
    rig.click(place);
    assert!(rig.studio.toolbars.midi.shows(Part::Selection));
    let place = find(&shown, "Track List").unwrap();
    rig.click(place);
    assert!(!rig.ed.list);
    rig.click(find(&shown, "MIDI Input Display").unwrap());
    assert!(rig.studio.toolbars.midi.shows(Part::Input));
    rig.key(Key::Escape, Modifiers::NONE);
    rig.ed.shown = [0].into();
    let listen = &mut rig.studio.doc.as_mut().unwrap().tracks[0].props.listen;
    listen.port = Some("Upper".into());
    listen.channel = Some(0);
    let play = |rig: &mut Rig, port: &str, bytes: [u8; 3]| {
        rig.studio.inputs.fake.push(
            brotools_surface::keys::Message::new(port, std::time::Instant::now(), &bytes).unwrap(),
        );
        rig.studio.inputs.hear();
    };
    play(&mut rig, "Lower", [0x90, 61, 90]);
    play(&mut rig, "Upper", [0x91, 62, 90]);
    for pitch in [60, 64, 67, 71] {
        play(&mut rig, "Upper", [0x90, pitch, 90]);
    }
    let shows = |rig: &mut Rig, name: &str| {
        let shown = words(rig.frame(vec![]));
        assert!(find(&shown, name).is_some(), "{name} in {shown:?}");
    };
    shows(&mut rig, "Cmaj7 · C3 E3 G3 B3");
    use brotools_engine::{MiddleC, call_middle_c};
    call_middle_c(MiddleC::C4);
    shows(&mut rig, "Cmaj7 · C4 E4 G4 B4");
    call_middle_c(MiddleC::Number);
    shows(&mut rig, "60 64 67 71");
    call_middle_c(MiddleC::C3);
    play(&mut rig, "Upper", [0x90, 71, 0]);
    shows(&mut rig, "C · C3 E3 G3");
    play(&mut rig, "Upper", [0x80, 60, 10]);
    shows(&mut rig, "E3 G3");
    play(&mut rig, "Upper", [0xb0, 123, 0]);
    shows(&mut rig, "Waiting…");
}

/// One frame of the Edit window with its keys.
fn edit_window(rig: &mut Rig, events: Vec<Event>) {
    rig.time += 0.5;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
        time: Some(rig.time),
        modifiers: rig.mods,
        events,
        ..Default::default()
    };
    let studio = &mut rig.studio;
    let _ = rig.ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| studio.timeline(ui));
        studio.shortcuts(ctx);
    });
}
fn control(rig: &mut Rig, track: usize, points: &[(u64, u16)]) {
    let wheel = Controller::Number(1);
    let end = points.last().unwrap().0 + 1;
    let done = rig.studio.edit_midi(|doc| {
        doc.set_controller(track, wheel, 0, 0..end, points)?;
        Ok(BTreeSet::new())
    });
    done.unwrap();
}
#[test]
fn shift_grows_chosen_time_from_the_notes_before_it() {
    let mut rig = Rig::new(&[note(60, 120, 120), note(62, 300, 60), note(64, 600, 120)]);
    let place = rig.at(180, 60);
    rig.click(place);
    rig.ed.kit = Kit::Select;
    rig.mods = Modifiers::SHIFT;
    let (from, to) = (rig.at(480, 70), rig.at(960, 70));
    rig.drag(from, to);
    rig.mods = Modifiers::NONE;
    assert_eq!(rig.ed.hand.span, Some(120..960));
    assert_eq!(rig.ed.hand.chosen.len(), 3);
    rig.key(Key::X, Modifiers::COMMAND);
    assert!(rig.notes(0).is_empty());
    rig.key(Key::V, Modifiers::COMMAND);
    let starts: Vec<_> = rig.notes(0).iter().map(|n| n.1).collect();
    assert_eq!(starts, [120, 300, 600]);
}
#[test]
fn a_spot_dialog_closes_when_its_track_changes() {
    let mut rig = Rig::new(&[note(60, 480, 240), note(64, 960, 240)]);
    rig.ed.mode = Mode::Spot;
    let place = rig.at(600, 60);
    rig.click(place);
    assert!(rig.studio.editors.spot.is_some());
    // Another window erases the note, so the next one takes its number.
    let on = rig.studio.score.notes[0][0].on;
    let gone = vec![(0, (Some(on), None))];
    rig.studio
        .edit_midi(|doc| midi_edit::write(doc, gone))
        .unwrap();
    rig.frame(vec![]);
    assert!(rig.studio.editors.spot.is_none());
    assert!(rig.studio.status.contains("Spot"), "{}", rig.studio.status);
    assert_eq!(rig.notes(0), [(64, 960, 240, 90)]);
}
#[test]
fn a_spot_dialog_keeps_ticks_the_counter_cannot_show() {
    let mut rig = Rig::new(&[]);
    rig.studio
        .edit_midi(|doc| {
            for track in &mut doc.tracks {
                track.midi.as_mut().unwrap().ppq = 1920;
            }
            midi_edit::write(doc, vec![(0, (None, Some(note(60, 1, 480))))])
        })
        .unwrap();
    rig.ed.mode = Mode::Spot;
    let id = (0, rig.studio.score.notes[0][0].on);
    let mut hand = Hand::default();
    let owner = Some(rig.ed.id);
    rig.studio.obey(&mut hand, owner, vec![Did::Spot(id, None)]);
    let before = rig.studio.doc.clone();
    rig.frame(vec![]);
    rig.key(Key::Enter, Modifiers::NONE);
    assert!(rig.studio.editors.spot.is_none());
    assert_eq!(rig.studio.doc, before);
}
#[test]
fn undo_from_a_window_keeps_it_on_its_track() {
    let mut bad = Rig::new(&[note(60, 0, 480), note(126, 480, 480)]);
    let unchanged = bad.studio.doc.clone();
    let invalid = brotools_engine::MidiProperties {
        transpose: 2,
        ..Default::default()
    };
    assert!(bad.studio.set_midi_properties(0, invalid, true).is_err());
    assert_eq!(bad.studio.doc, unchanged);
    assert_eq!(bad.steps(), 0);
    let mut preview = Rig::new(&[note(60, 0, 480)]);
    let controls = brotools_engine::MidiProperties {
        transpose: 7,
        ..Default::default()
    };
    preview
        .studio
        .set_midi_properties(0, controls.clone(), false)
        .unwrap();
    assert_eq!(preview.studio.score.notes[0][0].key, 60);
    let heard = preview.studio.doc.as_ref().unwrap().heard().unwrap();
    assert_eq!(
        brotools_engine::midi::Score::compile(&heard).unwrap().notes[0][0].key,
        67
    );
    preview
        .studio
        .set_midi_properties(0, controls, true)
        .unwrap();
    assert_eq!(preview.studio.score.notes[0][0].key, 67);
    assert!(!preview.studio.doc.as_ref().unwrap().has_midi_properties());
    preview.studio.action(Action::Undo(false));
    assert_eq!(preview.studio.score.notes[0][0].key, 60);
    assert!(preview.studio.doc.as_ref().unwrap().has_midi_properties());
    let mut rig = Rig::new(&[note(60, 0, 480)]);
    let before = rig.studio.doc.clone().unwrap();
    // B is the second track, and one in front of it moves it along.
    rig.studio.open_midi_editor(1);
    let mut doc = before.clone();
    let mut extra = doc.tracks[0].clone();
    extra.name = "Extra".into();
    doc.tracks.insert(1, extra);
    let path = rig.studio.path.clone();
    rig.studio.refresh(doc, path, MediaPool::default()).unwrap();
    rig.studio.history.record(before);
    assert_eq!(rig.studio.editors.open[0].shown, BTreeSet::from([2]));
    let key = Event::Key {
        key: Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
        modifiers: Modifiers::COMMAND,
        events: vec![key],
        ..Default::default()
    };
    // The keys arrive while the window is out of the list, as they do live.
    let studio = &mut rig.studio;
    let _ = egui::Context::default().run(input, |ctx| {
        let mut ed = studio.editors.open.remove(0);
        studio.midi_editor_keys(ctx, &mut ed);
        studio.editors.open.insert(0, ed);
    });
    let action = rig.studio.editors.pending.take().expect("undo waits");
    rig.studio.action(action);
    assert_eq!(rig.studio.doc.as_ref().unwrap().tracks.len(), 2);
    assert_eq!(rig.studio.editors.open[0].shown, BTreeSet::from([1]));
}
#[test]
fn copied_time_remembers_silent_tracks() {
    let mut rig = Rig::new(&[note(60, 1920, 240)]);
    rig.ed.shown.insert(1);
    rig.ed.pencil = BTreeSet::from([0]);
    let new = vec![(1, (None, Some(note(50, 0, 240))))];
    rig.studio
        .edit_midi(|doc| midi_edit::write(doc, new))
        .unwrap();
    rig.frame(vec![]);
    // The first track is silent here, the second one is not.
    let from = pos2(rig.x(0) + 1., 45.);
    rig.drag(from, pos2(rig.x(480), 45.));
    rig.key(Key::C, Modifiers::COMMAND);
    rig.click(pos2(rig.x(1920), 45.));
    rig.key(Key::V, Modifiers::COMMAND);
    assert!(rig.notes(0).is_empty(), "silence replaced the note");
    let keys: Vec<_> = rig.notes(1).iter().map(|n| (n.0, n.1)).collect();
    assert_eq!(keys, [(50, 0), (50, 1920)]);
}
#[test]
fn hidden_tracks_are_never_pasted_on() {
    let mut rig = Rig::new(&[note(60, 0, 240)]);
    rig.studio.add_midi(None).unwrap();
    let new = vec![(1, (None, Some(note(50, 0, 240))))];
    rig.studio
        .edit_midi(|doc| midi_edit::write(doc, new))
        .unwrap();
    rig.ed.shown = BTreeSet::from([0, 1]);
    rig.frame(vec![]);
    rig.key(Key::A, Modifiers::COMMAND);
    rig.key(Key::C, Modifiers::COMMAND);
    rig.ed.shown = BTreeSet::from([2]);
    rig.ed.hand.let_go();
    rig.frame(vec![]);
    let before = rig.studio.doc.clone();
    rig.key(Key::V, Modifiers::COMMAND);
    assert_eq!(rig.studio.doc, before);
    assert!(
        rig.studio.status.contains("2 tracks"),
        "{}",
        rig.studio.status
    );
}
#[test]
fn chosen_time_always_holds_its_notes() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 480, 240)]);
    control(&mut rig, 0, &[(0, 10), (480, 90)]);
    let from = pos2(rig.x(0) + 1., 45.);
    rig.drag(from, pos2(rig.x(960), 45.));
    // Another window changes a note on the same track.
    let on = rig.studio.score.notes[0][0].on;
    let louder = vec![(0, (Some(on), Some(note(61, 0, 240))))];
    rig.studio
        .edit_midi(|doc| midi_edit::write(doc, louder))
        .unwrap();
    rig.frame(vec![]);
    assert_eq!(rig.ed.hand.chosen.len(), 2);
    rig.key(Key::Delete, Modifiers::NONE);
    assert!(rig.notes(0).is_empty());
    assert!(rig.values(Controller::Number(1)).is_empty());
}
#[test]
fn points_at_one_moment_are_changed_one_by_one() {
    let mut rig = Rig::new(&[note(60, 0, 1920)]);
    control(&mut rig, 0, &[(480, 20), (480, 100)]);
    let wheel = Controller::Number(1);
    rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
    rig.frame(vec![]);
    let from = pos2(rig.x(480), rig.value(20. / 127.));
    rig.drag(from, pos2(from.x, rig.value(50. / 127.)));
    assert_eq!(rig.values(wheel), [(480, 50), (480, 100)]);
    rig.mods = Modifiers::ALT;
    rig.click(pos2(from.x, rig.value(100. / 127.)));
    rig.mods = Modifiers::NONE;
    assert_eq!(rig.values(wheel), [(480, 50)]);
}
#[test]
fn a_held_point_is_let_go_when_undo_changes_the_track() {
    let mut rig = Rig::new(&[note(60, 0, 1920)]);
    let wheel = Controller::Number(1);
    control(&mut rig, 0, &[(480, 64), (960, 64), (1440, 64)]);
    let before = rig.studio.doc.clone().unwrap();
    rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
    rig.frame(vec![]);
    let from = pos2(rig.x(960), rig.value(64. / 127.));
    rig.frame(vec![Event::PointerMoved(from)]);
    rig.button(from, true);
    rig.frame(vec![Event::PointerMoved(from - vec2(0., 10.))]);
    let mut other = before.clone();
    other.set_controller(0, wheel, 0, 480..481, &[]).unwrap();
    let path = rig.studio.path.clone();
    rig.studio
        .refresh(other.clone(), path, MediaPool::default())
        .unwrap();
    rig.frame(vec![Event::PointerMoved(from - vec2(0., 20.))]);
    rig.button(from - vec2(0., 20.), false);
    rig.frame(vec![]);
    assert_eq!(rig.studio.doc.as_ref(), Some(&other));
}
#[test]
fn a_pasted_note_ends_as_the_copied_one() {
    let mut rig = Rig::new(&[]);
    let ends = Some(brotools_engine::Release {
        off: true,
        velocity: 75,
    });
    rig.studio
        .edit_midi(|doc| {
            doc.edit_released(0, &[((None, Some(note(60, 480, 480))), ends)])?;
            Ok(BTreeSet::new())
        })
        .unwrap();
    let before = rig.studio.doc.clone();
    let place = rig.at(700, 60);
    rig.click(place);
    rig.key(Key::X, Modifiers::COMMAND);
    assert!(rig.notes(0).is_empty());
    rig.click(pos2(rig.x(480), 45.));
    rig.key(Key::V, Modifiers::COMMAND);
    assert_eq!(rig.studio.doc, before);
}
#[test]
fn a_refused_cut_keeps_the_clipboard() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(64, 960, 240)]);
    let place = rig.at(100, 60);
    rig.click(place);
    rig.key(Key::C, Modifiers::COMMAND);
    // A note without an end can be chosen, but not cut.
    rig.studio
        .edit_midi(|doc| {
            let midi = doc.tracks[0].midi.as_mut().unwrap();
            let events = Arc::make_mut(&mut midi.events);
            let off = events.iter().rposition(|e| e.status >> 4 == 8).unwrap();
            events.remove(off);
            Ok(BTreeSet::new())
        })
        .unwrap();
    let on = rig.studio.score.notes[0][1].on;
    let doc = rig.studio.doc.clone().unwrap();
    rig.ed.hand.choose(&doc, BTreeSet::from([(0, on)]));
    rig.mods = Modifiers::COMMAND;
    let out = rig.frame(vec![Event::Cut]);
    rig.mods = Modifiers::NONE;
    assert!(out.platform_output.commands.is_empty());
    assert!(rig.studio.status.starts_with("Error"));
    rig.ed.hand.let_go();
    rig.click(pos2(rig.x(1920), 45.));
    rig.key(Key::V, Modifiers::COMMAND);
    let doc = rig.studio.doc.as_ref().unwrap();
    let pasted = roll::begun(doc, &rig.studio.score, &[0], &(1920..1921));
    let id = *pasted.first().expect("the first phrase is still held");
    let read = roll::read(doc, &rig.studio.score, id).unwrap();
    assert_eq!((read.key, read.length), (60, 240));
}
#[test]
fn lanes_of_hidden_tracks_are_out_of_reach() {
    let mut rig = Rig::new(&[note(60, 0, 1920)]);
    let wheel = Controller::Number(1);
    control(&mut rig, 0, &[(480, 64)]);
    rig.ed.lanes = vec![Lane::new(What::Values(0, wheel, 0))];
    rig.ed.kit = Kit::Pencil;
    rig.ed.shown = BTreeSet::from([1]);
    rig.frame(vec![]);
    let from = pos2(rig.x(480), rig.value(0.2));
    rig.drag(from, pos2(rig.x(960), rig.value(0.8)));
    assert_eq!(rig.values(wheel), [(480, 64)]);
    // It comes back with its track.
    rig.ed.shown.insert(0);
    rig.frame(vec![]);
    let from = pos2(rig.x(480), rig.value(0.2));
    rig.drag(from, pos2(rig.x(960), rig.value(0.8)));
    assert!(rig.values(wheel).len() > 1);
}
#[test]
fn cut_notes_are_pasted_in_the_edit_window() {
    let mut rig = Rig::new(&[note(60, 480, 960)]);
    rig.studio.editors.open.clear();
    edit_window(&mut rig, vec![]);
    let left = rig.studio.show.header();
    let wide = 1130. - left - GUTTER;
    let end = rig.studio.end as f32;
    let x = |tick: f32| left + tick / PPQ as f32 * 24_000. / end * wide;
    let y = rig.studio.show.rulers() + tracks::MEDIUM / 2.;
    let place = pos2(x(960.), y);
    let press = |pressed| Event::PointerButton {
        pos: place,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    edit_window(&mut rig, vec![Event::PointerMoved(place)]);
    edit_window(&mut rig, vec![press(true), press(false)]);
    assert_eq!(rig.studio.editors.edit.chosen.len(), 1);
    edit_window(&mut rig, vec![Event::Cut]);
    assert!(rig.notes(0).is_empty());
    rig.studio.cursor = 0;
    edit_window(&mut rig, vec![Event::Paste("notes".into())]);
    assert_eq!(rig.notes(0), [(60, 0, 960, 90)]);
    assert_eq!(rig.steps(), 2);
}
/// Two instruments in view, with a note and the wheel on both.
fn pair() -> Rig {
    let mut rig = Rig::new(&[note(60, 0, 240)]);
    rig.ed.shown.insert(1);
    rig.ed.pencil = BTreeSet::from([0]);
    let new = vec![(1, (None, Some(note(50, 1920, 240))))];
    rig.studio
        .edit_midi(|doc| midi_edit::write(doc, new))
        .unwrap();
    control(&mut rig, 1, &[(1920, 64)]);
    rig.frame(vec![]);
    rig
}
fn wheel(rig: &Rig, track: usize) -> Vec<(u64, u16)> {
    let doc = rig.studio.doc.as_ref().unwrap();
    let midi = doc.tracks[track].midi.as_ref().unwrap();
    midi.values(Controller::Number(1), 0)
}
#[test]
fn pasted_time_covers_only_the_tracks_it_went_to() {
    let mut rig = pair();
    // Time is copied while only the first track is in view.
    rig.ed.shown = BTreeSet::from([0]);
    rig.frame(vec![]);
    let from = pos2(rig.x(0) + 1., 45.);
    rig.drag(from, pos2(rig.x(480), 45.));
    rig.key(Key::C, Modifiers::COMMAND);
    rig.ed.shown.insert(1);
    rig.ed.hand.let_go();
    rig.frame(vec![]);
    rig.click(pos2(rig.x(1920), 45.));
    rig.key(Key::V, Modifiers::COMMAND);
    assert_eq!(rig.notes(0).len(), 2);
    rig.frame(vec![]);
    assert!(rig.ed.hand.chosen.iter().all(|n| n.0 == 0));
    rig.key(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.notes(0).len(), 1);
    assert_eq!(rig.notes(1).len(), 1, "the neighbour stays");
    assert_eq!(wheel(&rig, 1), [(1920, 64)]);
    // A selection by hand means every track again.
    rig.drag(pos2(rig.x(1920), 45.), pos2(rig.x(2400), 45.));
    rig.key(Key::Delete, Modifiers::NONE);
    assert!(rig.notes(1).is_empty() && wheel(&rig, 1).is_empty());
}
#[test]
fn a_track_hidden_with_the_paste_is_left_alone() {
    let mut rig = pair();
    rig.key(Key::A, Modifiers::COMMAND);
    rig.ed.shown = BTreeSet::from([1]);
    rig.ed.hand.let_go();
    rig.frame(vec![]);
    rig.key(Key::A, Modifiers::COMMAND);
    rig.key(Key::C, Modifiers::COMMAND);
    rig.ed.shown = BTreeSet::from([0, 1]);
    rig.ed.pencil = BTreeSet::from([0]);
    rig.ed.hand.let_go();
    rig.frame(vec![]);
    let before = rig.studio.doc.as_ref().unwrap().tracks[0].clone();
    // The list hides the pencil's track after the window looked at it.
    rig.ed.shown.remove(&0);
    let mut ed = std::mem::replace(&mut rig.ed, Editor::new(9, 1));
    rig.studio.midi_command(&mut ed, Do::Paste);
    rig.ed = ed;
    assert_eq!(rig.studio.doc.as_ref().unwrap().tracks[0], before);
}
#[test]
fn chosen_time_in_the_edit_window_keeps_silent_tracks() {
    let mut rig = pair();
    // The second track has no note in this time, only the wheel.
    control(&mut rig, 1, &[(100, 90)]);
    rig.frame(vec![]);
    let from = pos2(rig.x(0) + 1., 45.);
    rig.drag(from, pos2(rig.x(480), 45.));
    rig.key(Key::C, Modifiers::COMMAND);
    rig.studio.editors.open.clear();
    rig.studio.paste_target = Some(0);
    rig.studio.cursor = 0;
    edit_window(&mut rig, vec![Event::Paste("notes".into())]);
    // Another window changes the first track.
    let more = vec![(0, (None, Some(note(72, 0, 120))))];
    rig.studio
        .edit_midi(|doc| midi_edit::write(doc, more))
        .unwrap();
    edit_window(&mut rig, vec![Event::Cut]);
    assert!(rig.notes(0).is_empty());
    assert!(wheel(&rig, 1).iter().all(|p| p.0 != 100));
}
#[test]
fn every_paste_goes_to_the_track_clicked_last() {
    let mut rig = pair();
    rig.key(Key::A, Modifiers::COMMAND);
    rig.ed.shown = BTreeSet::from([0]);
    rig.ed.hand.let_go();
    rig.frame(vec![]);
    let place = rig.at(100, 60);
    rig.click(place);
    rig.key(Key::X, Modifiers::COMMAND);
    assert!(rig.notes(0).is_empty());
    rig.studio.editors.open.clear();
    rig.studio.paste_target = Some(0);
    rig.studio.tool = tools::Tool::Select;
    edit_window(&mut rig, vec![]);
    let left = rig.studio.show.header();
    let y = rig.studio.show.rulers() + tracks::MEDIUM * 1.5;
    let place = pos2(left + 5., y);
    let press = |pressed| Event::PointerButton {
        pos: place,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    edit_window(&mut rig, vec![Event::PointerMoved(place)]);
    edit_window(&mut rig, vec![press(true), press(false)]);
    assert_eq!(rig.studio.paste_target, Some(1));
    // The Edit menu gives this action.
    rig.studio.action(Action::Paste);
    assert!(rig.notes(0).is_empty());
    assert_eq!(rig.notes(1).len(), 2, "{}", rig.studio.status);
    rig.studio.action(Action::Undo(false));
    rig.studio.paste_target = Some(1);
    edit_window(&mut rig, vec![Event::Paste("notes".into())]);
    assert_eq!(rig.notes(1).len(), 2);
}
#[test]
fn an_alt_click_among_notes_sets_the_pre_roll_and_a_drag_still_selects() {
    let mut rig = Rig::new(&[note(60, 960, 960)]);
    let whole = |rig: &mut Rig, events| {
        rig.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
            time: Some(rig.time),
            modifiers: Modifiers::ALT,
            events,
            ..Default::default()
        };
        let studio = &mut rig.studio;
        rig.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.timeline(ui));
        })
    };
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::ALT,
    };
    rig.studio.tool = tools::Tool::Select;
    whole(&mut rig, vec![]);
    let left = rig.studio.show.header();
    let wide = 1130. - left - GUTTER;
    let end = rig.studio.end as f32;
    // Half a second is a quarter note.
    let x = |tick: f32| left + tick / PPQ as f32 * 24_000. / end * wide;
    let y = rig.studio.show.rulers() + tracks::MEDIUM / 2.;
    let range = 48_000..72_000;
    rig.studio.span = Some(tools::Span::over(0..=0, &range));
    rig.studio.cursor = range.start;
    let at = pos2(x(480.), y);
    whole(&mut rig, vec![Event::PointerMoved(at)]);
    whole(&mut rig, vec![press(at, true)]);
    whole(&mut rig, vec![press(at, false)]);
    let rolls = &rig.studio.rolls;
    assert_eq!(rolls.on, [true, false]);
    assert!(
        rolls.amounts[0].abs_diff(24_000) < 400,
        "{:?}",
        rolls.amounts
    );
    assert_eq!(rig.studio.rolled(), range);
    assert_eq!(rig.studio.cursor, range.start);
    // Dragged across the note it chooses notes, and the amounts stay.
    let amounts = rig.studio.rolls.amounts;
    let to = pos2(x(2100.), y);
    whole(&mut rig, vec![press(at, true)]);
    whole(&mut rig, vec![Event::PointerMoved(at.lerp(to, 0.5))]);
    whole(&mut rig, vec![Event::PointerMoved(to)]);
    whole(&mut rig, vec![press(to, false)]);
    assert_eq!(rig.studio.editors.edit.chosen.len(), 1);
    assert_eq!(rig.studio.rolls.amounts, amounts);
}
/// Carry out an operation as its window does, with the editor in the list.
fn operate(rig: &mut Rig, change: midi_ops::Change) {
    rig.studio.note_turn(&mut rig.ed);
    let blank = Editor::new(99, 0);
    let ed = std::mem::replace(&mut rig.ed, blank);
    let id = ed.id;
    rig.studio.editors.open.push(ed);
    let command = edits::Command::Notes(change);
    rig.studio.action(Action::Command(command));
    let open = &mut rig.studio.editors.open;
    let at = open.iter().position(|e| e.id == id).unwrap();
    rig.ed = open.remove(at);
    rig.frame(vec![]);
}
fn octave() -> midi_ops::Change {
    midi_ops::Change::Transpose(brotools_engine::Pitch::By(12))
}
#[test]
fn operations_change_the_notes_chosen_last_and_keep_them() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 960, 240), note(64, 1920, 240)]);
    rig.click(rig.at(1000, 62));
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    operate(&mut rig, octave());
    let keys = |rig: &Rig| rig.notes(0).iter().map(|n| n.0).collect::<Vec<_>>();
    assert_eq!(keys(&rig), [60, 74, 64], "{}", rig.studio.status);
    // The same note is still chosen, so a second one goes on with it.
    operate(&mut rig, octave());
    assert_eq!(keys(&rig), [60, 86, 64]);
    assert_eq!(rig.steps(), 2);
    // A range laid down on the timeline later counts, and not the window.
    first_bar_of_the_timeline(&mut rig);
    operate(&mut rig, octave());
    assert_eq!(keys(&rig), [72, 86, 64]);
    // Until something is chosen in the window again.
    rig.click(rig.at(2000, 64));
    operate(&mut rig, octave());
    assert_eq!(keys(&rig), [72, 86, 76]);
}
/// Starts to a straight grid, with the clips if there are any.
fn quantize(note: u8) -> midi_ops::Change {
    let lines = brotools_engine::Lines {
        note,
        kind: brotools_engine::Shape::Straight,
        tuplet: None,
        offset: 0,
        swing: 0,
    };
    let to = brotools_engine::Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines,
        include: None,
        exclude: None,
        strength: 100,
        random: 0,
    };
    let (audio, seed) = (true, 1);
    midi_ops::Change::Quantize(midi_ops::Quantizing {
        to,
        groove: None,
        audio,
        seed,
    })
}
#[test]
fn quantized_notes_stay_chosen_in_the_window() {
    let mut rig = Rig::new(&[note(60, 10, 240), note(62, 1000, 240), note(64, 1930, 240)]);
    first_bar_of_the_timeline(&mut rig);
    let range = rig.studio.span.as_ref().unwrap().range();
    rig.click(rig.at(1100, 62));
    let starts = |rig: &Rig| rig.notes(0).iter().map(|n| n.1).collect::<Vec<_>>();
    operate(&mut rig, quantize(4));
    let line = starts(&rig)[1];
    assert_eq!(starts(&rig), [10, line, 1930], "{}", rig.studio.status);
    assert_ne!(line, 1000);
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    // Another grid goes on with the same note, and the timeline stays.
    operate(&mut rig, quantize(1));
    assert_ne!(starts(&rig), [10, line, 1930]);
    assert!(starts(&rig).contains(&10) && starts(&rig).contains(&1930));
    assert_eq!(rig.studio.span.as_ref().unwrap().range(), range);
}
#[test]
fn operations_open_from_the_window() {
    let mut rig = Rig::new(&[note(60, 0, 240)]);
    rig.key(Key::Num0, Modifiers::ALT);
    let window = &mut rig.studio.editing.midi_ops;
    assert!(std::mem::take(&mut window.open));
    assert!(window.page == midi_ops::Page::Quantize);
    rig.key(Key::T, Modifiers::ALT);
    let window = &mut rig.studio.editing.midi_ops;
    assert!(std::mem::take(&mut window.open));
    assert!(window.page == midi_ops::Page::Transpose);
    rig.key(Key::P, Modifiers::ALT);
    assert!(rig.studio.editing.midi_ops.open);
    assert!(rig.studio.editing.midi_ops.page == midi_ops::Page::Duration);
}
/// Lay down time in the window, as a drag along its ruler does.
fn lay(rig: &mut Rig, range: Range<u64>) {
    rig.ed.hand.time(Some(range));
    rig.frame(vec![]);
    rig.studio.note_turn(&mut rig.ed);
}
fn first_bar_of_the_timeline(rig: &mut Rig) {
    let mut span = tools::Span::new(0, 0);
    span.extend(0, 100);
    rig.studio.span = Some(span);
    rig.studio.picked();
}
#[test]
fn a_range_of_the_timeline_stays_the_last_choice_after_an_edit() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 960, 240)]);
    let keys = |rig: &Rig| rig.notes(0).iter().map(|n| n.0).collect::<Vec<_>>();
    lay(&mut rig, 900..1200);
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    first_bar_of_the_timeline(&mut rig);
    // The window finds its notes again after each one, which is no choice.
    for key in [72, 84] {
        operate(&mut rig, octave());
        assert_eq!(keys(&rig), [key, 62], "{}", rig.studio.status);
        assert_eq!(rig.ed.hand.chosen.len(), 1);
    }
}
#[test]
fn time_without_notes_in_the_window_leaves_older_notes_alone() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 1920, 240)]);
    first_bar_of_the_timeline(&mut rig);
    lay(&mut rig, 900..1200);
    assert!(rig.ed.hand.chosen.is_empty());
    let (before, steps) = (rig.notes(0), rig.steps());
    operate(&mut rig, octave());
    assert_eq!((rig.notes(0), rig.steps()), (before, steps));
    let status = &rig.studio.status;
    assert!(status.contains("no MIDI notes begin"), "{status}");
}
/// Press, drag and let go on the first track of the Edit window.
fn draw(rig: &mut Rig, reach: (f32, f32), held: Modifiers) {
    let up = stroke(rig, reach, held);
    rig.time -= 0.45;
    edit_window(rig, vec![up]);
    rig.mods = Modifiers::NONE;
    edit_window(rig, vec![]);
}
/// The same without letting go. Returns what would.
fn stroke(rig: &mut Rig, (from, to): (f32, f32), held: Modifiers) -> Event {
    let left = rig.studio.show.header();
    let wide = 1130. - left - GUTTER;
    let end = rig.studio.end as f32;
    let y = rig.studio.show.rulers() + tracks::MEDIUM / 2.;
    // Half a second is a quarter note.
    let x = |tick: f32| left + tick / PPQ as f32 * 24_000. / end * wide;
    let (from, to) = (pos2(x(from), y), pos2(x(to), y));
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: held,
    };
    rig.mods = held;
    edit_window(rig, vec![Event::PointerMoved(from)]);
    rig.time -= 0.45;
    edit_window(rig, vec![press(from, true)]);
    if from != to {
        edit_window(rig, vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        edit_window(rig, vec![Event::PointerMoved(to)]);
    }
    press(to, false)
}
fn pencil() -> Rig {
    // The last note keeps the session long enough to draw in.
    let mut rig = Rig::new(&[note(40, 7_200, 480)]);
    rig.studio.mode = tools::Mode::Grid;
    rig.studio.grid = brotools_engine::midi::Grid::Quarter;
    edit_window(&mut rig, vec![]);
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    edit_window(&mut rig, vec![key(Key::F10)]);
    assert_eq!(rig.studio.tool, tools::Tool::Pencil);
    assert_eq!(rig.studio.editors.shape, Shape::Free);
    rig
}
#[test]
fn the_pencil_of_the_edit_window_draws_and_erases_a_note() {
    let mut rig = pencil();
    draw(&mut rig, (500., 500.), Modifiers::NONE);
    let new = rig.notes(0)[0];
    assert_eq!((new.1, new.2), (480, 480));
    assert_eq!(rig.notes(1), []);
    // A drag sets the length.
    draw(&mut rig, (1_930., 3_340.), Modifiers::NONE);
    let long = rig.notes(0)[1];
    assert_eq!((long.1, long.2), (1_920, 1_440));
    assert_eq!(rig.steps(), 2);
    // A note that is alone lies in the middle of its track.
    let mut rig = pencil();
    draw(&mut rig, (7_400., 7_400.), Modifiers::ALT);
    assert_eq!(rig.notes(0), []);
}
#[test]
fn notes_drawn_in_the_edit_window_take_its_own_length_and_velocity() {
    let mut rig = pencil();
    let entry = &mut rig.studio.editors.entry;
    entry.velocity = 33;
    entry.set(roll::Value::new(8), false);
    draw(&mut rig, (500., 500.), Modifiers::NONE);
    let new = rig.notes(0)[0];
    assert_eq!((new.1, new.2, new.3), (480, 240, 33));
    // The window next to it draws with its own.
    rig.ed.kit = Kit::Pencil;
    rig.frame(vec![]);
    let place = rig.at(1_930, 45);
    rig.click(place);
    let own = rig.notes(0)[1];
    assert_eq!((own.1, own.2, own.3), (1_920, 480, 80));
    // A longer grid value fills it when the length follows.
    rig.studio.grid = brotools_engine::midi::Grid::Quarter;
    rig.studio.editors.entry.set(roll::Value::new(8), true);
    draw(&mut rig, (3_000., 3_000.), Modifiers::NONE);
    let new = rig.notes(0)[2];
    assert_eq!((new.1, new.2, new.3), (2_880, 480, 33));
}
#[test]
fn a_shape_of_the_pencil_draws_a_row_of_notes_in_the_edit_window() {
    let mut rig = pencil();
    let f10 = |pressed| Event::Key {
        key: Key::F10,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    for _ in 0..3 {
        edit_window(&mut rig, vec![f10(false)]);
        edit_window(&mut rig, vec![f10(true)]);
    }
    assert_eq!(rig.studio.editors.shape, Shape::Square);
    // A held key stays with its shape.
    edit_window(&mut rig, vec![f10(true)]);
    assert_eq!(rig.studio.editors.shape, Shape::Square);
    draw(&mut rig, (10., 1_600.), Modifiers::NONE);
    let new = &rig.notes(0)[..4];
    let begins: Vec<_> = new.iter().map(|n| (n.1, n.3)).collect();
    assert_eq!(begins, [(0, 80), (480, 127), (960, 80), (1_440, 127)]);
    assert!(new.iter().all(|n| n.0 == new[0].0 && n.2 == 480));
    assert_eq!(rig.steps(), 1);
}
#[test]
fn the_pencil_takes_the_grid_value_the_toolbar_shows_from_the_start() {
    let mut rig = pencil();
    // Nothing has been picked yet, which the toolbar shows as a quarter note.
    rig.studio.grid = brotools_engine::midi::Grid::default();
    rig.studio.editors.shape = Shape::Square;
    draw(&mut rig, (10., 1_600.), Modifiers::NONE);
    let begins: Vec<_> = rig.notes(0).iter().map(|n| n.1).collect();
    assert_eq!(begins[..4], [0, 480, 960, 1_440]);
}
fn row(rig: &Rig) -> Vec<u64> {
    let drawn = |n: &&(u8, u64, u64, u8)| n.0 != 40 || n.1 != 7_200;
    rig.notes(0).iter().filter(drawn).map(|n| n.1).collect()
}
#[test]
fn a_row_of_notes_follows_every_kind_of_grid() {
    use brotools_engine::midi::Grid;
    let code = brotools_engine::timecode::Timecode::default();
    for (grid, to, want) in [
        (Grid::Second(code), 3_000., vec![0, 960, 1_920, 2_880]),
        (Grid::Samples(12_000), 800., vec![0, 240, 480, 720]),
        (Grid::EighthTriplet, 500., vec![0, 160, 320, 480]),
    ] {
        let mut rig = pencil();
        rig.studio.grid = grid;
        rig.studio.editors.shape = Shape::Square;
        draw(&mut rig, (2., to), Modifiers::NONE);
        assert_eq!(row(&rig), want, "{grid:?}");
    }
    // A frame of timecode is not a whole number of ticks.
    let mut rig = pencil();
    rig.studio.grid = Grid::Frame(code);
    rig.studio.editors.shape = Shape::Square;
    draw(&mut rig, (2., 1_000.), Modifiers::NONE);
    let doc = rig.studio.doc.as_ref().unwrap();
    let bars = Bars::new(doc, &rig.studio.score);
    let mut want: Vec<_> = (0..200)
        .filter_map(|n| code.spot(code.start + n, 48_000))
        .map(|f| bars.tick(f))
        .collect();
    want.retain(|t| *t <= *row(&rig).last().unwrap());
    assert!(want.len() > 20);
    assert_eq!(row(&rig), want);
}
#[test]
fn a_row_of_notes_runs_through_short_bars_like_the_grid_it_is_drawn_on() {
    let mut rig = pencil();
    rig.studio
        .edit_midi(|doc| {
            let midi = doc.tracks[0].midi.as_mut().unwrap();
            let meter = brotools_engine::midi::Event {
                tick: 0,
                status: 0xff,
                meta: Some(0x58),
                data: vec![3, 3, 24, 8],
                was: None,
            };
            std::sync::Arc::make_mut(&mut midi.events).insert(0, meter);
            Ok(Default::default())
        })
        .unwrap();
    rig.studio.editors.shape = Shape::Square;
    draw(&mut rig, (2., 1_500.), Modifiers::NONE);
    assert_eq!(row(&rig), [0, 480, 960, 1_440]);
}
#[test]
fn escape_gives_up_a_stroke_with_nothing_chosen() {
    for shape in [Shape::Free, Shape::Square] {
        let mut rig = pencil();
        rig.studio.editors.shape = shape;
        let steps = rig.steps();
        let up = stroke(&mut rig, (10., 1_600.), Modifiers::NONE);
        assert!(rig.studio.editors.edit.dragging());
        let escape = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        edit_window(&mut rig, vec![escape]);
        edit_window(&mut rig, vec![up]);
        edit_window(&mut rig, vec![]);
        assert!(row(&rig).is_empty());
        assert_eq!(rig.steps(), steps);
    }
}
#[test]
fn escape_gives_up_a_drag_in_the_midi_editor_and_keeps_the_choice() {
    let mut rig = Rig::new(&[note(60, 0, 240)]);
    let from = rig.at(60, 60);
    rig.frame(vec![Event::PointerMoved(from)]);
    rig.button(from, true);
    for by in [60., 120.] {
        rig.frame(vec![Event::PointerMoved(from + vec2(by, 0.))]);
    }
    assert!(rig.ed.hand.dragging());
    let (before, steps) = (rig.notes(0), rig.steps());
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.ed.hand.dragging());
    rig.button(from + vec2(120., 0.), false);
    rig.frame(vec![]);
    assert_eq!((rig.notes(0), rig.steps()), (before, steps));
    assert_eq!(rig.ed.hand.chosen.len(), 1);
}
#[test]
fn a_quick_alt_click_still_erases() {
    let mut rig = pencil();
    let up = stroke(&mut rig, (7_400., 7_400.), Modifiers::ALT);
    // Alt is let go of in the frame the button comes up in.
    rig.mods = Modifiers::NONE;
    rig.time -= 0.45;
    edit_window(&mut rig, vec![up]);
    edit_window(&mut rig, vec![]);
    assert_eq!(rig.notes(0), []);
}
#[test]
fn another_held_key_does_not_stop_the_shapes() {
    let mut rig = pencil();
    let key = |key, pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    edit_window(&mut rig, vec![key(Key::F10, false), key(Key::F2, true)]);
    edit_window(&mut rig, vec![key(Key::F2, true), key(Key::F10, true)]);
    assert_eq!(rig.studio.editors.shape, Shape::ALL[1].0);
}
#[test]
fn a_long_row_is_whole_or_not_drawn_at_all() {
    let mut rig = pencil();
    rig.studio.grid = brotools_engine::midi::Grid::Samples(1);
    rig.studio.editors.shape = Shape::Square;
    draw(&mut rig, (0., 5_000.), Modifiers::NONE);
    let drawn = row(&rig);
    let last = *drawn.last().unwrap();
    assert!(last > 4_900, "{last}");
    assert_eq!(drawn, (0..=last).collect::<Vec<_>>());
    // Far more than one stroke may write.
    let mut rig = pencil();
    let far = NoteEdit {
        tick: 200_000,
        ..note(40, 0, 480)
    };
    rig.studio
        .edit_midi(|doc| midi_edit::write(doc, vec![(0, (None, Some(far)))]))
        .unwrap();
    rig.studio.grid = brotools_engine::midi::Grid::Samples(1);
    rig.studio.editors.shape = Shape::Square;
    // Refused, it leaves what was chosen elsewhere alone.
    rig.studio.span = Some(tools::Span::over(1..=1, &(100..900)));
    rig.studio.paste_target = Some(1);
    rig.studio.picked();
    edit_window(&mut rig, vec![]);
    let state = |rig: &Rig| {
        let s = &rig.studio;
        (s.span.clone(), s.paste_target, s.editors.edit.turn)
    };
    let chosen = state(&rig);
    let (before, steps) = (rig.notes(0), rig.steps());
    draw(&mut rig, (0., 150_000.), Modifiers::NONE);
    assert_eq!((rig.notes(0), rig.steps()), (before, steps));
    assert_eq!(state(&rig), chosen);
    assert!(rig.studio.status.contains("wider grid"));
}
#[test]
fn the_pencil_leaves_a_frozen_track_and_the_selection_alone() {
    let mut rig = pencil();
    rig.studio.doc.as_mut().unwrap().tracks[0].frozen = Some(Box::new(brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![],
    }));
    rig.studio.span = Some(tools::Span::new(1, 0));
    let before = rig.studio.cursor;
    draw(&mut rig, (500., 500.), Modifiers::NONE);
    draw(&mut rig, (500., 1_900.), Modifiers::NONE);
    assert_eq!(rig.notes(0).len(), 1);
    assert!(rig.studio.span.is_some());
    assert_eq!((rig.studio.cursor, rig.steps()), (before, 0));
}
#[test]
fn keyboard_lock_keeps_shapes_but_still_selects_the_pencil() {
    let key = |pressed| Event::Key {
        key: Key::F10,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    for locked in [true, false] {
        let mut rig = Rig::new(&[]);
        rig.studio.preferences.tool_lock = locked;
        let first = rig.ed.shape;
        let other = rig.studio.editors.shape;
        for _ in 0..2 {
            rig.frame(vec![key(true)]);
            rig.frame(vec![key(false)]);
        }
        assert_eq!(rig.ed.kit, Kit::Pencil);
        assert_eq!(rig.ed.shape == first, locked);
        for _ in 0..2 {
            edit_window(&mut rig, vec![key(true)]);
            edit_window(&mut rig, vec![key(false)]);
        }
        assert_eq!(rig.studio.tool, tools::Tool::Pencil);
        assert_eq!(rig.studio.editors.shape == other, locked);
    }
}
#[test]
fn a_held_f10_does_not_take_the_pencil_back() {
    let key = |key, pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let mut rig = pencil();
    edit_window(&mut rig, vec![key(Key::F8, true)]);
    assert_eq!(rig.studio.tool, tools::Tool::Grab);
    // F10 was never let go of, so this one is a repeat.
    edit_window(&mut rig, vec![key(Key::F10, true)]);
    assert_eq!(rig.studio.tool, tools::Tool::Grab);

    let mut rig = Rig::new(&[]);
    rig.frame(vec![key(Key::F10, true)]);
    assert_eq!(rig.ed.kit, Kit::Pencil);
    rig.frame(vec![key(Key::F8, true)]);
    rig.frame(vec![key(Key::F10, true)]);
    assert_eq!(rig.ed.kit, Kit::Grab);
    // Shift goes down behind the key, in the same frame.
    rig.frame(vec![key(Key::F10, false)]);
    rig.mods = Modifiers::SHIFT;
    rig.frame(vec![key(Key::F10, true)]);
    assert_eq!(rig.ed.kit, Kit::Pencil);
}
#[test]
fn a_long_row_counts_on_all_tracks_together() {
    let mut rig = Rig::new(&[]);
    rig.studio.add_midi(None).unwrap();
    rig.studio.add_midi(None).unwrap();
    rig.ed.shown = (0..4).collect();
    rig.ed.pencil = (0..4).collect();
    rig.ed.kit = Kit::Pencil;
    rig.ed.shape = Shape::Square;
    rig.ed.grid = Value::new(64);
    rig.ed.wide = 0.5;
    rig.frame(vec![]);
    let steps = rig.steps();
    // Each track alone would get fewer notes than one stroke may write.
    let from = rig.at(0, 60) + vec2(1., 0.);
    rig.drag(from, from + vec2(700., 0.));
    assert_eq!(rig.steps(), steps);
    assert!((0..4).all(|t| rig.notes(t).is_empty()));
    let status = &rig.studio.status;
    assert!(status.contains("wider grid"), "{status}");
}
#[test]
fn a_note_drawn_in_the_edit_window_is_the_latest_choice() {
    let mut rig = pencil();
    lay(&mut rig, 7_000..7_800);
    draw(&mut rig, (500., 500.), Modifiers::NONE);
    let drawn = rig.notes(0)[0].0;
    operate(&mut rig, octave());
    let keys: Vec<_> = rig.notes(0).iter().map(|n| n.0).collect();
    assert_eq!(keys, [drawn + 12, 40], "{}", rig.studio.status);
}
#[test]
fn notes_chosen_by_time_stay_chosen_when_they_leave_it() {
    let mut rig = Rig::new(&[note(60, 10, 240), note(62, 1000, 240), note(64, 3000, 240)]);
    first_bar_of_the_timeline(&mut rig);
    let range = rig.studio.span.as_ref().unwrap().range();
    lay(&mut rig, 900..1200);
    let start = |rig: &Rig| rig.notes(0).iter().find(|n| n.0 == 62).unwrap().1;
    // Time that still covers the note alone goes on.
    operate(&mut rig, quantize(4));
    assert_eq!((start(&rig), rig.ed.hand.chosen.len()), (960, 1));
    assert_eq!(rig.ed.hand.span, Some(900..1200));
    // Out of it, the note itself goes on.
    operate(&mut rig, quantize(1));
    assert_ne!(start(&rig), 960);
    assert!(!(900..1200).contains(&start(&rig)));
    assert_eq!((rig.ed.hand.chosen.len(), &rig.ed.hand.span), (1, &None));
    operate(&mut rig, octave());
    let keys = rig.notes(0).iter().map(|n| n.0).collect::<BTreeSet<_>>();
    assert_eq!(keys, BTreeSet::from([60, 74, 64]), "{}", rig.studio.status);
    assert_eq!(rig.studio.span.as_ref().unwrap().range(), range);
}
/// Drag along the ruler of the Edit window.
fn rule(rig: &mut Rig, from: f32, to: f32) {
    let left = rig.studio.show.header();
    let y = rig.studio.show.rulers() - 4.;
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let (from, to) = (pos2(left + from, y), pos2(left + to, y));
    edit_window(rig, vec![Event::PointerMoved(from)]);
    edit_window(rig, vec![press(from, true)]);
    for n in 1..=8 {
        let at = from + (to - from) * (n as f32 / 8.);
        edit_window(rig, vec![Event::PointerMoved(at)]);
    }
    edit_window(rig, vec![press(to, false)]);
}
#[test]
fn the_same_range_drawn_again_is_the_last_choice() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 960, 240)]);
    edit_window(&mut rig, vec![]);
    rule(&mut rig, 0., 8.);
    let first = rig.studio.span.as_ref().unwrap().range();
    assert!(!first.is_empty());
    rig.click(rig.at(1000, 62));
    let keys = |rig: &Rig| rig.notes(0).iter().map(|n| n.0).collect::<Vec<_>>();
    operate(&mut rig, octave());
    assert_eq!(keys(&rig), [60, 74], "{}", rig.studio.status);
    rule(&mut rig, 20., 60.);
    assert_ne!(rig.studio.span.as_ref().unwrap().range(), first);
    rule(&mut rig, 0., 8.);
    assert_eq!(rig.studio.span.as_ref().unwrap().range(), first);
    operate(&mut rig, octave());
    assert_eq!(keys(&rig), [72, 74], "{}", rig.studio.status);
}
#[test]
fn a_quick_quantize_key_in_the_window_keeps_its_modifiers() {
    let both = Modifiers {
        alt: true,
        // On a Mac the Control key is the Start key, and not held here.
        ctrl: cfg!(not(target_os = "macos")),
        mac_cmd: cfg!(target_os = "macos"),
        command: true,
        ..Modifiers::NONE
    };
    for left in [Modifiers::ALT, Modifiers::NONE] {
        let mut rig = Rig::new(&[note(60, 10, 240)]);
        // The keys are up again before the frame ends.
        let mut quick = |modifiers| {
            let press = |pressed| Event::Key {
                key: Key::Num0,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            rig.mods = left;
            rig.frame(vec![press(true), press(false)]);
            rig.mods = Modifiers::NONE;
            // The Edit window carries it out in its next frame.
            let ops = &mut rig.studio.editing.midi_ops;
            (std::mem::take(&mut ops.now), std::mem::take(&mut ops.open))
        };
        assert_eq!(quick(both), (true, false));
        assert_eq!(quick(Modifiers::ALT), (false, true));
    }
}
/// A note at 250 that commands brought to 240, a fourth up, to velocity 40
/// and from 90 to 100 ticks.
fn performed() -> Rig {
    use brotools_engine::{Duration, Length, Level, Lines, Pitch, Quantize, Shape, Velocity};
    let mut rig = Rig::new(&[note(60, 250, 90)]);
    let eighths = Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines: Lines {
            note: 8,
            kind: Shape::Straight,
            tuplet: None,
            offset: 0,
            swing: 0,
        },
        include: None,
        exclude: None,
        strength: 100,
        random: 0,
    };
    let softer = Velocity {
        on: true,
        off: true,
        how: Level::Set(40),
        limit: None,
        random: 0,
    };
    let longer = Duration {
        // The command counts 960 to a quarter note.
        how: Length::Set(200),
        limit: None,
        random: 0,
    };
    rig.studio
        .edit_midi(|doc| {
            let own = every(doc);
            let own = doc.change_duration(&own, longer, 0)?;
            let own = doc.quantize_notes(&own, &eighths, 0)?;
            let own = doc.change_velocity(&own, softer, 0)?;
            doc.transpose_notes(&own, Pitch::By(5))
        })
        .unwrap();
    rig.studio.history = History::default();
    rig.frame(vec![]);
    assert_eq!(rig.notes(0), [(65, 240, 100, 40)]);
    rig
}
fn every(doc: &Session) -> BTreeSet<(usize, usize)> {
    doc.notes_in(&BTreeSet::from([0]), 0..u64::MAX).unwrap()
}
/// What Restore Performance makes of every note.
fn restored(rig: &mut Rig) -> Vec<(u8, u64, u64, u8)> {
    let what = brotools_engine::Performed {
        timing: true,
        duration: true,
        velocity: true,
        pitch: true,
    };
    let done = rig
        .studio
        .edit_midi(|doc| doc.restore_notes(&every(doc), what));
    done.unwrap();
    // The release came along as well.
    let doc = rig.studio.doc.as_ref().unwrap();
    let m = doc.tracks[0].midi.as_ref().unwrap();
    for n in &rig.studio.score.notes[0] {
        assert_eq!(m.release(n.off.unwrap()).unwrap().velocity, 0);
    }
    rig.notes(0)
}
#[test]
fn copies_remember_how_the_note_was_played() {
    // Cut and pasted, duplicated, dragged and copied with the arrows.
    let first = (60, 250, 90, 90);
    let mut rig = performed();
    rig.key(Key::A, Modifiers::COMMAND);
    rig.ed.hand.time(None);
    let doc = rig.studio.doc.clone().unwrap();
    rig.ed.hand.choose(&doc, every(&doc));
    rig.studio.midi_command(&mut rig.ed, Do::Cut);
    assert_eq!(rig.notes(0), []);
    rig.studio.cursor = 36_000;
    rig.studio.editors.mark = Some((720, 36_000));
    rig.studio.midi_command(&mut rig.ed, Do::Paste);
    assert_eq!(rig.notes(0), [(65, 720, 100, 40)], "{}", rig.studio.status);
    assert_eq!(restored(&mut rig), [(60, 730, 90, 90)]);

    let mut rig = performed();
    rig.click(rig.at(290, 65));
    rig.studio.midi_command(&mut rig.ed, Do::Duplicate);
    assert_eq!(rig.notes(0).len(), 2);
    assert_eq!(restored(&mut rig), [first, (60, 350, 90, 90)]);

    let mut rig = performed();
    let from = rig.at(290, 65);
    rig.mods = Modifiers::ALT;
    rig.drag(from, rig.at(290, 67));
    rig.mods = Modifiers::NONE;
    assert_eq!(rig.notes(0).len(), 2, "{}", rig.studio.status);
    assert_eq!(rig.steps(), 1);
    assert_eq!(restored(&mut rig), [first, (62, 250, 90, 90)]);

    let mut rig = performed();
    rig.click(rig.at(290, 65));
    rig.key(Key::ArrowUp, Modifiers::ALT);
    assert_eq!(rig.notes(0).len(), 2);
    assert_eq!(restored(&mut rig), [first, (61, 250, 90, 90)]);
}
#[test]
fn parts_of_a_note_remember_all_but_its_length() {
    let mut rig = performed();
    rig.click(pos2(rig.x(280), 45.));
    // The click went to the grid.
    let at = 280;
    (rig.studio.cursor, rig.studio.editors.mark) = (14_000, Some((at, 14_000)));
    rig.key(Key::E, Modifiers::COMMAND);
    let (one, two) = (at - 240, 340 - at);
    assert_eq!(rig.notes(0), [(65, 240, one, 40), (65, at, two, 40)]);
    let split = rig.studio.doc.clone();
    let parts = [(60, 250, one, 90), (60, at + 10, two, 90)];
    assert_eq!(restored(&mut rig), parts);
    // Joined again, the whole is as long as it is now.
    let mut rig = performed();
    let put = |doc: &mut Session| {
        *doc = split.unwrap();
        Ok(BTreeSet::new())
    };
    rig.studio.edit_midi(put).unwrap();
    rig.frame(vec![]);
    let doc = rig.studio.doc.clone().unwrap();
    rig.ed.hand.choose(&doc, every(&doc));
    rig.studio.midi_command(&mut rig.ed, Do::Consolidate);
    assert_eq!(rig.notes(0), [(65, 240, 100, 40)], "{}", rig.studio.status);
    assert_eq!(restored(&mut rig), [(60, 250, 100, 90)]);
}
#[test]
fn a_zoom_click_on_a_track_leaves_the_last_choice_alone() {
    let mut rig = Rig::new(&[note(60, 10, 240), note(62, 1000, 240), note(64, 7_200, 480)]);
    edit_window(&mut rig, vec![]);
    let mut span = tools::Span::new(0, 0);
    span.extend(0, 2_000);
    rig.studio.span = Some(span);
    rig.studio.picked();
    rig.click(rig.at(1100, 62));
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    // The app notes this in the frame of the click.
    rig.studio.note_turn(&mut rig.ed);
    rig.studio.tool = tools::Tool::Zoom;
    let zoom = rig.studio.zoom;
    draw(&mut rig, (3_000., 3_000.), Modifiers::NONE);
    assert!(rig.studio.zoom > zoom);
    operate(&mut rig, quantize(4));
    let starts: Vec<_> = rig.notes(0).iter().map(|n| n.1).collect();
    assert_eq!(starts, [10, 960, 7_200], "{}", rig.studio.status);
}
fn escape() -> Event {
    Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}
#[test]
fn escape_on_a_zoom_button_leaves_the_last_choice_alone() {
    for button in [PointerButton::Primary, PointerButton::Secondary] {
        escape_while_zooming(button);
    }
}
fn escape_while_zooming(button: PointerButton) {
    let mut rig = Rig::new(&[note(60, 10, 240), note(62, 1000, 240), note(64, 7_200, 480)]);
    let mut span = tools::Span::new(0, 0);
    span.extend(0, 2_000);
    rig.studio.span = Some(span);
    rig.studio.picked();
    rig.click(rig.at(1100, 62));
    // The app notes this in the frame of the click.
    rig.studio.note_turn(&mut rig.ed);
    let (from, far) = (pos2(89., 29.), pos2(150., 29.));
    let press = |pressed| Event::PointerButton {
        pos: if pressed { from } else { far },
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let zoom = rig.studio.zoom;
    let mut most = zoom;
    for event in [
        Event::PointerMoved(from),
        press(true),
        Event::PointerMoved(from.lerp(far, 0.5)),
        Event::PointerMoved(far),
        escape(),
        press(false),
    ] {
        rig.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1130., 640.))),
            time: Some(rig.time),
            events: vec![event],
            ..Default::default()
        };
        let studio = &mut rig.studio;
        // The keys come ahead of the toolbar, as in the app.
        let _ = rig.ctx.run(input, |ctx| {
            studio.shortcuts(ctx);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.zooms(ui, Pos2::ZERO));
        });
        most = most.max(rig.studio.zoom);
    }
    assert!(most > zoom, "{button:?}");
    assert!((rig.studio.zoom - zoom).abs() < 0.001);
    assert!(rig.studio.span.is_some());
    operate(&mut rig, quantize(4));
    let starts: Vec<_> = rig.notes(0).iter().map(|n| n.1).collect();
    assert_eq!(starts, [10, 960, 7_200], "{}", rig.studio.status);
}
#[test]
fn escape_in_the_window_belongs_to_what_the_mouse_holds() {
    let mut rig = Rig::new(&[note(60, 0, 240), note(62, 960, 240)]);
    rig.click(rig.at(1000, 62));
    let turn = rig.ed.hand.turn;
    // The slider at the foot chooses nothing.
    let foot = pos2(600., 636.);
    rig.frame(vec![Event::PointerMoved(foot)]);
    rig.button(foot, true);
    rig.frame(vec![escape()]);
    rig.button(foot, false);
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    assert_eq!(rig.ed.hand.turn, turn);
    rig.frame(vec![escape()]);
    assert!(rig.ed.hand.chosen.is_empty());
}
#[test]
fn input_quantize_is_in_the_toolbar_at_every_size() {
    for size in [vec2(1130., 640.), vec2(520., 300.)] {
        let mut rig = Rig::new(&[note(60, 0, 480)]);
        rig.ed.expanded = false;
        // The Quantize Controls are shown when they are asked for.
        let bar = &mut rig.studio.toolbars.midi;
        bar.show(Part::Quantize);
        let all = places(bar, size.x, false).list;
        let group = all.iter().find(|p| bar.part(p.0) == Part::Quantize);
        let o = group.expect("the group is shown").1.min;
        let at = quantize_bar::input_spots(o)[1];
        assert!(at.x < size.x);
        let click = |rig: &mut Rig, button| {
            let press = |pressed| Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let mut words = vec![];
            for event in [
                Event::PointerMoved(at),
                press(true),
                press(false),
                Event::PointerMoved(at),
            ] {
                rig.time += 0.1;
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    time: Some(rig.time),
                    events: vec![event],
                    ..Default::default()
                };
                let (studio, ed) = (&mut rig.studio, &mut rig.ed);
                let out = rig.ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| studio.midi_editor(ui, ed));
                });
                words = out
                    .shapes
                    .into_iter()
                    .filter_map(|s| match s.shape {
                        egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect();
            }
            words
        };
        for on in [true, false, true] {
            click(&mut rig, PointerButton::Primary);
            let ops = &rig.studio.editing.midi_ops;
            assert_eq!(
                ops.input(1, brotools_engine::midi::Grid::Quarter).is_some(),
                on,
                "{size}"
            );
        }
        assert!(!rig.studio.editing.midi_ops.open);
        // The menu of the toolbar behind it stays shut.
        let words = click(&mut rig, PointerButton::Secondary);
        assert!(!words.iter().any(|w| w.contains("Expanded")), "{words:?}");
        let ops = &rig.studio.editing.midi_ops;
        assert!(ops.open && ops.page == midi_ops::Page::Input, "{size}");
    }
}

#[test]
fn a_group_of_the_toolbar_moves_in_every_window() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    rig.click(rig.at(480, 60));
    let chosen = rig.ed.hand.chosen.clone();
    assert_eq!(chosen.len(), 1);
    let order = |studio: &Studio| {
        let places = places(&studio.toolbars.midi, 9000., true);
        places.list.iter().map(|p| p.0).collect::<Vec<_>>()
    };
    // The solo button is in the first group, and the grid lies in the second row.
    let solo = pos2(52., 19.);
    rig.drag(solo, pos2(130., 19.));
    assert_eq!(order(&rig.studio), [0, 1, 2, 3, 4, 6]);
    rig.mods = Modifiers::COMMAND;
    // Escape gives the move up, and leaves alone what is chosen.
    rig.frame(vec![Event::PointerMoved(solo)]);
    rig.button(solo, true);
    rig.frame(vec![Event::PointerMoved(pos2(300., 19.))]);
    rig.key(Key::Escape, Modifiers::COMMAND);
    rig.button(pos2(300., 19.), false);
    rig.frame(vec![]);
    assert_eq!(order(&rig.studio), [0, 1, 2, 3, 4, 6]);
    assert_eq!(rig.ed.hand.chosen, chosen);
    rig.mods = Modifiers::COMMAND;
    rig.drag(solo, pos2(150., 19.));
    rig.mods = Modifiers::NONE;
    assert_eq!(order(&rig.studio), [1, 0, 2, 3, 4, 6]);
    assert!(!rig.studio.solo.any());
    assert_eq!(rig.ed.hand.chosen, chosen);
    // In its new place the button works.
    rig.click(solo + vec2(46., 0.));
    assert!(rig.studio.solo.any());
    // Another window has the same order, and its menu does not undo the move.
    rig.ed = Editor::new(7, 0);
    rig.frame(vec![]);
    rig.click(pos2(1130. - 12., 18.));
    let shown = rig.frame(vec![]).shapes;
    let entry = shown.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == "Selection Display" => Some(t.pos),
        _ => None,
    });
    rig.click(entry.expect("the menu is open") + vec2(4., 6.));
    assert_eq!(order(&rig.studio), [1, 0, 2, 3, 4, 6, 7]);
}
#[test]
fn quantize_controls_are_turned_on_in_the_menu() {
    let mut rig = Rig::new(&[note(60, 30, 200), note(64, 1000, 200)]);
    // The arrow, in the second row of a window this wide, and the gear.
    let (now, page) = (pos2(20., 37. + 20.), pos2(303., 37. + 20.));
    let shows = |rig: &Rig| rig.studio.toolbars.midi.shows(Part::Quantize);
    assert!(!shows(&rig));
    rig.click(rig.at(100, 60));
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    rig.click(pos2(1130. - 12., 18.));
    let shown = rig.frame(vec![]).shapes;
    let entry = shown.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == "Quantize Controls" => Some(t.pos),
        _ => None,
    });
    rig.click(entry.expect("the menu is open") + vec2(4., 6.));
    assert!(shows(&rig));
    // The same button closes the menu.
    rig.click(pos2(1130. - 12., 18.));
    assert_eq!(rig.ed.hand.chosen.len(), 1);
    rig.click(now);
    assert!(rig.studio.editing.midi_ops.now);
    // What the main window does with it.
    rig.studio.note_turn(&mut rig.ed);
    let ed = std::mem::replace(&mut rig.ed, Editor::new(99, 0));
    rig.studio.editors.open.push(ed);
    rig.studio.midi_ops_window(&rig.ctx.clone());
    rig.ed = rig.studio.editors.open.pop().unwrap();
    // Only the note that is chosen, in one step.
    let begins: Vec<_> = rig.notes(0).iter().map(|n| n.1).collect();
    assert_eq!(begins, [0, 1000]);
    assert_eq!(rig.studio.history.done(), 1);
    rig.click(page);
    let ops = &rig.studio.editing.midi_ops;
    assert!(ops.open && ops.page == midi_ops::Page::Quantize);
}
#[test]
fn a_space_that_is_held_down_counts_once() {
    let mut rig = Rig::new(&[note(60, 0, 960)]);
    window::space_once(&rig.ctx);
    for n in 0..3 {
        let input = egui::RawInput {
            events: vec![window::space_event()],
            ..Default::default()
        };
        let (studio, ed) = (&mut rig.studio, &mut rig.ed);
        let _ = rig.ctx.run(input, |ctx| studio.midi_editor_keys(ctx, ed));
        let pressed = matches!(studio.editors.pending.take(), Some(Action::Play));
        assert_eq!(pressed, n == 0);
    }
}
