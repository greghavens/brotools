//! The window as it is drawn, with the mouse and the keys.
use super::*;
use brotools_engine::{Controller, midi::Score};
use egui::{Key as K, Modifiers, PointerButton, Pos2};

pub(crate) struct Rig {
    pub studio: Studio,
    ctx: egui::Context,
    time: f64,
}
const WIDE: f32 = 492.;
const HIGH: f32 = 460.;

fn note(key: u8, tick: u64, length: u64) -> NoteEdit {
    NoteEdit {
        channel: 0,
        key,
        velocity: 90,
        tick,
        length,
    }
}
fn struck(key: K, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}
fn texts(shape: &egui::Shape, all: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(t) => all.push(t.galley.text().to_owned()),
        egui::Shape::Vec(more) => more.iter().for_each(|s| texts(s, all)),
        _ => {}
    }
}
impl Rig {
    /// Two instruments at 120 BPM. The first has these notes and is shown.
    fn new(notes: &[NoteEdit]) -> Self {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        studio.add_midi(None).unwrap();
        let edits = notes.iter().map(|n| (0, (None, Some(*n)))).collect();
        studio
            .edit_midi(|doc| midi_edit::write(doc, edits))
            .unwrap();
        studio.history = History::default();
        Self::over(studio)
    }
    pub fn over(mut studio: Studio) -> Self {
        studio.open_event_list(Some(0));
        let mut rig = Self {
            studio,
            ctx: egui::Context::default(),
            time: 0.,
        };
        rig.frame(vec![], Modifiers::NONE);
        rig.frame(vec![], Modifiers::NONE);
        rig
    }
    fn frame(&mut self, events: Vec<egui::Event>, modifiers: Modifiers) -> Vec<String> {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIDE, HIGH))),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let studio = &mut self.studio;
        let out = self.ctx.run(input, |ctx| {
            let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
            studio.note_choice();
            panel.show(ctx, |ui| studio.event_list(ui, true));
            studio.note_choice();
        });
        let mut all = vec![];
        out.shapes.iter().for_each(|s| texts(&s.shape, &mut all));
        all
    }
    fn shown(&mut self) -> Vec<String> {
        self.frame(vec![], Modifiers::NONE)
    }
    fn shows(&mut self, words: &str) -> bool {
        self.shown().iter().any(|w| w == words)
    }
    fn button(&mut self, pos: Pos2, pressed: bool, modifiers: Modifiers) {
        let button = egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        self.frame(vec![egui::Event::PointerMoved(pos), button], modifiers);
    }
    fn click(&mut self, pos: Pos2, modifiers: Modifiers) {
        // Far enough from the last one that it is no double click.
        self.time += 1.;
        self.button(pos, true, modifiers);
        self.button(pos, false, modifiers);
        self.frame(vec![], Modifiers::NONE);
    }
    fn double(&mut self, pos: Pos2) {
        self.time += 1.;
        for pressed in [true, false, true, false] {
            self.button(pos, pressed, Modifiers::NONE);
        }
        self.frame(vec![], Modifiers::NONE);
    }
    fn key(&mut self, key: K, modifiers: Modifiers) {
        self.frame(vec![struck(key, modifiers)], modifiers);
        self.frame(vec![], Modifiers::NONE);
    }
    fn plain(&mut self, key: K) {
        self.key(key, Modifiers::NONE);
    }
    fn write(&mut self, words: &str) {
        self.frame(vec![egui::Event::Text(words.into())], Modifiers::NONE);
    }
    /// A value of a line in view.
    fn at(&self, row: usize, field: Field) -> Pos2 {
        let entry = if self.studio.event_list.entry.is_some() {
            TITLES
        } else {
            0.
        };
        let down = HEAD_HIGH + TITLES + entry + row as f32 * ROW - self.studio.event_list.offset;
        let line = Rect::from_min_size(pos2(0., down), vec2(WIDE - 12., ROW));
        let place = Columns::new(line, self.studio.event_list.sub).field(field);
        place.left_center() + vec2(12., 0.)
    }
    fn typed(&mut self, row: usize, field: Field, words: &str) {
        self.double(self.at(row, field));
        assert!(self.studio.event_list.typing.is_some(), "{field:?}");
        self.write(words);
        self.plain(K::Enter);
    }
    fn doc(&self) -> &Session {
        self.studio.doc.as_ref().unwrap()
    }
    fn events(&self) -> &[Event] {
        roll::events(self.doc(), 0)
    }
    /// Key, tick, length, velocity and release.
    fn notes(&self) -> Vec<(u8, u64, u64, u8, u8)> {
        let score = Score::compile(self.doc()).unwrap();
        let events = self.events();
        let read = |n: &brotools_engine::midi::Note| {
            let (tick, off) = (events[n.on].tick, &events[n.off.unwrap()]);
            (n.key, tick, off.tick - tick, n.velocity, off.data[1])
        };
        score.notes[0].iter().map(read).collect()
    }
    /// Ticks of the selected lines.
    fn marked(&mut self) -> Vec<u64> {
        let table = self.studio.event_table(0).unwrap();
        let rows = self.studio.marked_events(0, &table);
        rows.iter().map(|r| table.events[r.at].tick).collect()
    }
    /// Notes selected in the Edit window.
    fn chosen(&self) -> Vec<u64> {
        let all = self.studio.editors.edit.chosen.iter();
        all.map(|n| roll::events(self.doc(), n.0)[n.1].tick)
            .collect()
    }
    fn ppq(&self) -> u64 {
        self.doc().tracks[0].midi.as_ref().unwrap().ppq.into()
    }
    /// Puts events of other kinds on the first track.
    fn add(&mut self, all: &[(u64, &[u8])]) {
        let mut doc = self.doc().clone();
        let midi = doc.tracks[0].midi.as_mut().unwrap();
        let events = Arc::make_mut(&mut midi.events);
        let mut end = events.pop().unwrap();
        events.extend(all.iter().map(|(tick, bytes)| Event {
            tick: *tick,
            status: bytes[0],
            meta: None,
            data: bytes[1..].to_vec(),
            was: None,
        }));
        events.sort_by_key(|e| e.tick);
        end.tick = events.last().unwrap().tick.max(end.tick);
        events.push(end);
        let studio = &mut self.studio;
        studio
            .refresh(doc, studio.path.clone(), studio.pool.clone())
            .unwrap();
        self.shown();
    }
}

#[test]
fn every_value_of_a_note_is_typed_and_undone() {
    let mut rig = Rig::new(&[]);
    let q = rig.ppq();
    rig.studio
        .edit_midi(|d| midi_edit::write(d, vec![(0, (None, Some(note(60, q, q))))]))
        .unwrap();
    rig.studio.history = History::default();
    let shown = rig.shown();
    for words in ["1 Event", "1|2|000", "C3", "90", "0", "0|1|000"] {
        assert!(shown.iter().any(|w| w == words), "{words} in {shown:?}");
    }
    let mut now = (60, q, q, 90, 0);
    for (field, words, want) in [
        (Field::Start, "2|1|0", (60, 4 * q, q, 90, 0)),
        (Field::Key, "F#2", (54, 4 * q, q, 90, 0)),
        (Field::Attack, "17", (54, 4 * q, q, 17, 0)),
        (Field::Release, "33", (54, 4 * q, q, 17, 33)),
        (Field::Long, "0|2|480", (54, 4 * q, 2 * q + q / 2, 17, 33)),
    ] {
        let steps = rig.studio.history.done();
        rig.typed(0, field, words);
        assert_eq!(rig.notes(), [want], "{field:?}");
        assert!(rig.studio.event_list.typing.is_none());
        // One step of its own, back and forth.
        assert_eq!(rig.studio.history.done(), steps + 1);
        rig.studio.action(Action::Undo(false));
        rig.shown();
        assert_eq!(rig.notes(), [now]);
        rig.studio.action(Action::Undo(true));
        rig.shown();
        assert_eq!(rig.notes(), [want]);
        assert_eq!(rig.marked(), [want.1]);
        now = want;
    }
    // By its end instead.
    rig.studio.event_list.ends = true;
    rig.typed(0, Field::Long, "2|2|0");
    assert_eq!(rig.notes()[0].2, q);
    // What was not changed is no step.
    let steps = rig.studio.history.done();
    for field in NOTE {
        rig.double(rig.at(0, field));
        rig.plain(K::Enter);
    }
    assert_eq!(rig.studio.history.done(), steps);
}
#[test]
fn a_wrong_value_stays_to_be_corrected() {
    let mut rig = Rig::new(&[note(60, 0, 100), note(62, 200, 100)]);
    let before = rig.doc().clone();
    for (field, words) in [
        (Field::Start, "0|1|0"),
        (Field::Start, "99999999999999999|1|0"),
        (Field::Key, "Z9"),
        (Field::Attack, "0"),
        (Field::Attack, "128"),
        (Field::Release, "x"),
        (Field::Long, "0|0|0"),
        (Field::Long, ""),
    ] {
        rig.double(rig.at(0, field));
        if words.is_empty() {
            rig.plain(K::Backspace);
        } else {
            rig.write(words);
        }
        rig.plain(K::Enter);
        let typing = rig.studio.event_list.typing.as_ref();
        assert!(typing.is_some_and(|t| t.wrong), "{field:?} {words}");
        assert!(rig.studio.status.starts_with("Error"));
        // Neither the arrows nor a click elsewhere loses it.
        rig.plain(K::ArrowDown);
        rig.click(rig.at(1, Field::Key), Modifiers::NONE);
        assert!(rig.studio.event_list.typing.is_some());
        assert!(*rig.doc() == before);
        rig.plain(K::Escape);
        assert!(rig.studio.event_list.typing.is_none());
    }
    assert_eq!(rig.studio.history.done(), 0);
    // A click beside a good value enters it, and does nothing else.
    rig.double(rig.at(0, Field::Key));
    rig.write("65");
    rig.click(rig.at(1, Field::Key), Modifiers::ALT);
    assert_eq!(
        rig.notes().iter().map(|n| n.0).collect::<Vec<_>>(),
        [65, 62]
    );
}
#[test]
fn keys_go_from_value_to_value() {
    let mut rig = Rig::new(&[note(60, 0, 100), note(62, 200, 100), note(64, 400, 100)]);
    rig.click(rig.at(0, Field::Key), Modifiers::NONE);
    rig.key(K::Enter, Modifiers::COMMAND);
    let field = |rig: &Rig| {
        let list = &rig.studio.event_list;
        let table = list.table.as_ref().unwrap();
        let typing = list.typing.as_ref();
        typing.map(|t| (table.find(t.at).unwrap(), t.field))
    };
    assert_eq!(field(&rig), Some((0, Field::Start)));
    rig.plain(K::ArrowLeft);
    assert_eq!(field(&rig), Some((0, Field::Start)));
    rig.plain(K::ArrowRight);
    rig.write("61");
    rig.plain(K::ArrowDown);
    assert_eq!(field(&rig), Some((1, Field::Key)));
    // The next value but one, with a step of the value.
    rig.key(K::ArrowUp, Modifiers::ALT);
    rig.plain(K::ArrowRight);
    assert_eq!(field(&rig), Some((1, Field::Attack)));
    rig.plain(K::Tab);
    rig.plain(K::Tab);
    assert_eq!(field(&rig), Some((2, Field::Attack)));
    rig.key(K::Tab, Modifiers::COMMAND);
    assert_eq!(field(&rig), Some((1, Field::Attack)));
    rig.plain(K::Escape);
    let keys: Vec<_> = rig.notes().iter().map(|n| n.0).collect();
    assert_eq!(keys, [61, 63, 64]);
    // Without a value the same keys select, and Shift adds.
    rig.plain(K::ArrowDown);
    assert_eq!(rig.marked(), [400]);
    rig.key(K::ArrowUp, Modifiers::SHIFT);
    assert_eq!(rig.marked(), [200, 400]);
    rig.key(K::A, Modifiers::COMMAND);
    assert_eq!(rig.chosen(), [0, 200, 400]);
    // A start that is typed takes its line along.
    rig.typed(0, Field::Start, "2|1|0");
    assert_eq!(rig.marked(), [4 * rig.ppq()]);
    rig.plain(K::ArrowUp);
    assert_eq!(rig.marked(), [400]);
}
#[test]
fn both_windows_share_one_selection() {
    let mut all: Vec<_> = (0..200).map(|n| note(60, n * 100, 50)).collect();
    all.push(note(70, 300, 20));
    let mut rig = Rig::new(&all);
    rig.click(rig.at(2, Field::Start), Modifiers::NONE);
    assert_eq!(rig.chosen(), [200]);
    let doc = rig.studio.doc.clone().unwrap();
    let score = rig.studio.score.clone();
    let bars = Bars::new(&doc, &score);
    assert_eq!(rig.studio.cursor, bars.frame(200));
    assert_eq!(rig.studio.paste_target, Some(0));
    rig.click(rig.at(5, Field::Start), Modifiers::SHIFT);
    assert_eq!(rig.chosen(), [200, 300, 300, 400]);
    rig.click(rig.at(5, Field::Start), Modifiers::COMMAND);
    rig.click(rig.at(8, Field::Start), Modifiers::COMMAND);
    assert_eq!(rig.chosen(), [200, 300, 300, 700]);
    // Dragged upwards.
    rig.time += 1.;
    rig.button(rig.at(6, Field::Key), true, Modifiers::NONE);
    let to = rig.at(1, Field::Key);
    rig.frame(vec![egui::Event::PointerMoved(to)], Modifiers::NONE);
    rig.button(to, false, Modifiers::NONE);
    assert_eq!(rig.chosen(), [100, 200, 300, 300, 400, 500]);
    // Chosen in the Edit window, far below.
    assert_eq!(rig.studio.event_list.offset, 0.);
    let on = rig.studio.score.notes[0][150].on;
    rig.studio
        .editors
        .edit
        .choose(&doc, BTreeSet::from([(0, on)]));
    rig.shown();
    rig.shown();
    let offset = rig.studio.event_list.offset;
    assert!((150. * ROW - offset).clamp(0., HIGH) == 150. * ROW - offset && offset > 0.);
    assert_eq!(rig.marked().len(), 1);
    // A range of time on the track. The list goes back up to it.
    let span = tools::Span::over(0..=0, &(bars.frame(100)..bars.frame(301)));
    rig.studio.span = Some(span);
    rig.shown();
    rig.shown();
    assert_eq!(rig.marked(), [100, 200, 300, 300]);
    assert!(rig.studio.event_list.offset <= ROW);
    // Without the target it stays where it is.
    rig.studio.event_list.target = false;
    rig.studio.span = None;
    rig.studio
        .editors
        .edit
        .choose(&doc, BTreeSet::from([(0, on)]));
    rig.shown();
    rig.shown();
    assert!(rig.studio.event_list.offset <= ROW && rig.marked().len() == 1);
}
#[test]
fn it_shows_the_track_that_is_chosen() {
    let mut rig = Rig::new(&[note(60, 0, 100)]);
    let new = vec![(1, (None, Some(note(50, 0, 10))))];
    let on = rig.studio.edit_midi(|d| midi_edit::write(d, new)).unwrap();
    rig.shown();
    let doc = rig.studio.doc.clone().unwrap();
    rig.studio.editors.edit.choose(&doc, on.clone());
    rig.shown();
    assert!(rig.shows("D2"));
    assert_eq!(rig.studio.event_track(), Some(1));
    rig.studio.paste_target = Some(0);
    rig.studio.editors.edit.let_go();
    rig.shown();
    assert_eq!(rig.studio.event_track(), Some(0));
    rig.studio.event_list.target = false;
    rig.studio.editors.edit.choose(&doc, on);
    rig.shown();
    assert_eq!(rig.studio.event_track(), Some(0));
}
#[test]
fn two_notes_at_one_place_stay_two() {
    let mut rig = Rig::new(&[note(60, 100, 100), note(64, 100, 100)]);
    // Each is changed by itself.
    rig.typed(1, Field::Attack, "11");
    rig.typed(0, Field::Release, "22");
    assert_eq!(rig.notes(), [(60, 100, 100, 90, 22), (64, 100, 100, 11, 0)]);
    // The start is dimmed on the second line, and still typed there.
    rig.double(rig.at(1, Field::Start));
    rig.key(K::ArrowDown, Modifiers::ALT);
    rig.plain(K::Enter);
    let ticks = rig.notes();
    assert!(ticks[0].0 == 64 && ticks[0].1 < 100 && ticks[1].1 == 100);
    rig.studio.action(Action::Undo(false));
    rig.shown();
    // One key can begin twice at once, if the ends keep their order.
    rig.typed(1, Field::Key, "60");
    assert_eq!(rig.notes().len(), 2);
    assert!(rig.notes().iter().all(|n| n.0 == 60 && n.1 == 100));
    // Another length would swap the ends, which is refused in words.
    let before = rig.doc().clone();
    rig.double(rig.at(0, Field::Long));
    rig.write("1|0|0");
    rig.plain(K::Enter);
    assert!(
        rig.studio.status.contains("overlap"),
        "{}",
        rig.studio.status
    );
    assert!(*rig.doc() == before && rig.studio.event_list.typing.is_some());
}
/// Notes, controllers and what no command writes.
fn mixed() -> Rig {
    let mut rig = Rig::new(&[note(60, 100, 100), note(64, 400, 100)]);
    rig.add(&[
        (50, &[0xb0, 1, 5]),
        (100, &[0xb0, 1, 6]),
        (150, &[0xe0, 0, 64]),
        (160, &[0xd0, 9]),
        (170, &[0xa0, 60, 7]),
        (180, &[0xc0, 3]),
        (190, &[0xf0, 1, 2, 0xf7]),
        (450, &[0x80, 10, 0]),
    ]);
    rig
}
#[test]
fn controllers_are_typed_and_the_rest_is_only_shown() {
    let mut rig = mixed();
    let shown = rig.shown();
    for words in [
        "CC 1",
        "mod wheel (1)",
        "Bend",
        "Touch",
        "Poly",
        "Prog",
        "SysEx",
        "Off",
    ] {
        assert!(shown.iter().any(|w| w == words), "{words} in {shown:?}");
    }
    let table = rig.studio.event_table(0).unwrap();
    assert_eq!((table.rows.len(), table.count), (10, 10));
    rig.typed(0, Field::Value, "99");
    rig.typed(0, Field::Start, "1|1|400");
    let wheel = |rig: &Rig| {
        let midi = rig.doc().tracks[0].midi.as_ref().unwrap();
        midi.values(Controller::Number(1), 0)
    };
    let to = 400 * rig.ppq() / 960;
    let mut wanted = vec![(100, 6), (to, 99)];
    wanted.sort_unstable();
    assert_eq!(wheel(&rig), wanted);
    assert_eq!(rig.marked(), [to]);
    let before = rig.doc().clone();
    let kinds: Vec<_> = {
        let table = rig.studio.event_table(0).unwrap();
        let kind = |r: &Row| event_rows::kind(&table.events[r.at]).unwrap();
        table.rows.iter().map(kind).collect()
    };
    for (row, kind) in kinds.iter().enumerate() {
        let table = rig.studio.event_table(0).unwrap();
        let off = table.rows[row].note.is_none() && *kind == Kind::Note;
        if off || matches!(kind, Kind::Poly | Kind::Program | Kind::Exclusive) {
            for field in [Field::Start, Field::Value] {
                rig.double(rig.at(row, field));
                assert!(rig.studio.event_list.typing.is_none(), "{kind:?}");
                assert!(rig.studio.status.contains("only be looked at"));
            }
        }
    }
    assert!(*rig.doc() == before);
}
#[test]
fn what_is_selected_is_deleted_but_not_what_is_hidden() {
    let mut rig = mixed();
    let before = rig.events().to_vec();
    rig.studio.history = History::default();
    // Every line. What no command removes stays, and is told.
    rig.key(K::A, Modifiers::COMMAND);
    rig.plain(K::Delete);
    let left: Vec<_> = rig.events().iter().filter(|e| e.meta.is_none()).collect();
    assert_eq!(
        left.iter().map(|e| e.status).collect::<Vec<_>>(),
        [0xf0, 0x80]
    );
    assert!(rig.studio.status.contains("2 of the events"));
    assert_eq!(rig.studio.history.done(), 1);
    rig.studio.action(Action::Undo(false));
    rig.shown();
    assert_eq!(rig.events(), before);
    // The filter protects the notes.
    rig.studio.event_list.filter.way = Way::Except;
    rig.studio.event_list.filter.kinds[0] = true;
    rig.key(K::A, Modifiers::COMMAND);
    rig.plain(K::Backspace);
    assert_eq!(rig.notes().len(), 2);
    let table = rig.studio.event_table(0).unwrap();
    assert_eq!((table.rows.len(), table.count), (1, 4));
    rig.studio.action(Action::Undo(false));
    rig.studio.event_list.filter = Filter::default();
    rig.shown();
    // One line with Alt, whatever is selected.
    let row = {
        let table = rig.studio.event_table(0).unwrap();
        table.rows.iter().position(|r| r.note.is_some()).unwrap()
    };
    rig.click(rig.at(row, Field::Start), Modifiers::ALT);
    assert_eq!(rig.notes(), [(64, 400, 100, 90, 0)]);
    // Nothing selected deletes nothing.
    let steps = rig.studio.history.done();
    rig.studio.choose_events(0, &[], false, None);
    rig.plain(K::Delete);
    assert_eq!(rig.studio.history.done(), steps);
}
#[test]
fn a_note_is_entered_at_the_insertion_point() {
    let mut rig = Rig::new(&[note(60, 0, 100)]);
    let q = rig.ppq();
    let row = |t, l| (62, t, l, 101, 9);
    rig.key(K::N, Modifiers::COMMAND);
    // The place of another event, by a click on it.
    rig.click(rig.at(0, Field::Key), Modifiers::NONE);
    rig.write("3|1|0");
    for words in ["D3", "101", "9", "1|0|0"] {
        rig.plain(K::ArrowRight);
        rig.write(words);
    }
    rig.studio.event_list.filter.way = Way::Except;
    rig.studio.event_list.filter.kinds[0] = true;
    rig.plain(K::Enter);
    assert!(
        rig.studio.event_list.entry.is_none(),
        "{}",
        rig.studio.status
    );
    // It lies behind the end of the session as it was.
    assert_eq!(rig.notes()[1], row(8 * q, 4 * q));
    assert_eq!((rig.marked(), rig.chosen()), (vec![8 * q], vec![8 * q]));
    // Another one, with the same values.
    rig.studio.insert_at(16 * q);
    rig.key(K::M, Modifiers::COMMAND);
    rig.plain(K::Enter);
    assert_eq!(rig.notes()[2], row(16 * q, 4 * q));
    rig.studio.action(Action::Undo(false));
    rig.shown();
    assert_eq!(rig.notes().len(), 2);
    // A wrong value is marked, and nothing is written.
    rig.key(K::N, Modifiers::COMMAND);
    rig.plain(K::Tab);
    rig.write("nothing");
    rig.plain(K::Enter);
    assert_eq!(rig.studio.event_list.entry.as_ref().unwrap().wrong, Some(1));
    assert_eq!(rig.notes().len(), 2);
    rig.write("D3");
    rig.key(K::Tab, Modifiers::SHIFT);
    // Inside another note of its key.
    rig.write("3|2|0");
    rig.plain(K::Enter);
    assert!(rig.studio.event_list.entry.is_some() && rig.studio.status.contains("overlap"));
    rig.plain(K::Escape);
    assert!(rig.studio.event_list.entry.is_none() && rig.notes().len() == 2);
}
#[test]
fn a_track_that_is_deleted_takes_its_value_along() {
    let mut rig = Rig::new(&[note(60, 0, 100)]);
    rig.double(rig.at(0, Field::Key));
    rig.write("70");
    let before = rig.studio.doc.clone().unwrap();
    let mut doc = before.clone();
    doc.delete_tracks(&BTreeSet::from([0]), false).unwrap();
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path.clone(), pool.clone()).unwrap();
    rig.studio.history.record(before);
    // The other track is shown instead, and nothing is written on it.
    assert!(rig.shows("0 Events"));
    rig.plain(K::Enter);
    assert!(rig.studio.event_list.typing.is_none() && rig.notes().is_empty());
    for key in [K::ArrowDown, K::Delete, K::Tab] {
        rig.plain(key);
    }
    rig.studio.action(Action::Undo(false));
    rig.shown();
    assert_eq!(rig.notes(), [(60, 0, 100, 90, 0)]);
    let mut none = rig.studio.doc.clone().unwrap();
    none.tracks.clear();
    if rig.studio.refresh(none, path, pool).is_ok() {
        assert!(rig.shows("There is no MIDI track."));
        rig.plain(K::Delete);
        rig.key(K::N, Modifiers::COMMAND);
    }
}
#[test]
fn an_undo_elsewhere_ends_what_is_typed() {
    let mut rig = Rig::new(&[note(60, 0, 100), note(62, 200, 100)]);
    rig.typed(0, Field::Key, "61");
    rig.double(rig.at(1, Field::Key));
    rig.write("99");
    rig.studio.action(Action::Undo(false));
    rig.shown();
    assert!(rig.studio.event_list.typing.is_none());
    assert!(rig.studio.status.contains("was not entered"));
    rig.plain(K::Enter);
    let keys: Vec<_> = rig.notes().iter().map(|n| n.0).collect();
    assert_eq!(keys, [60, 62]);
}
#[test]
fn places_are_exact_on_both_sides_of_a_tempo_change() {
    let mut rig = Rig::new(&[]);
    let q = rig.ppq();
    // The first note sounds across the change.
    let all = [note(60, 3 * q, 2 * q), note(62, 5 * q + 1, q)];
    let edits = all.iter().map(|n| (0, (None, Some(*n)))).collect();
    rig.studio
        .edit_midi(|d| {
            midi_edit::write(d, edits)?;
            d.set_tempo(4 * q, Some(314_159))?;
            Ok(BTreeSet::new())
        })
        .unwrap();
    assert!(rig.shows("2 Events") && rig.shows("1|4|000") && rig.shows("0|2|000"));
    let tempo = rig.studio.score.tempo_events();
    rig.typed(0, Field::Long, "0|3|0");
    rig.typed(1, Field::Start, "3|1|120");
    let later = 8 * q + q / 8;
    assert_eq!(
        rig.notes(),
        [(60, 3 * q, 3 * q, 90, 0), (62, later, q, 90, 0)]
    );
    rig.typed(1, Field::Start, "1|1|0");
    assert_eq!(rig.notes()[0], (62, 0, q, 90, 0));
    assert_eq!(rig.studio.score.tempo_events(), tempo);
    // On a scale of time as well.
    rig.studio.units = Units::Samples;
    let frame = rig.studio.score.frame_at_tick(6 * q).unwrap();
    rig.typed(0, Field::Start, &frame.to_string());
    assert_eq!(rig.notes()[1], (62, 6 * q, q, 90, 0));
}
#[test]
fn go_to_moves_the_insertion_point() {
    let all: Vec<_> = (0..300).map(|n| note(60, n * 240, 100)).collect();
    let mut rig = Rig::new(&all);
    rig.key(K::G, Modifiers::COMMAND);
    if let Some(Dialog::Go(_, words, _)) = &mut rig.studio.event_list.dialog {
        *words = "nowhere".into();
    }
    rig.plain(K::Enter);
    let Some(Dialog::Go(_, words, error)) = &mut rig.studio.event_list.dialog else {
        panic!("it was closed");
    };
    assert!(!error.is_empty());
    *words = "9|1|0".into();
    rig.plain(K::Enter);
    assert!(rig.studio.event_list.dialog.is_none());
    rig.shown();
    let tick = 32 * rig.ppq();
    assert_eq!(rig.studio.editors.mark.unwrap().0, tick);
    let row = rig.studio.event_list.offset / ROW;
    assert_eq!(row as u64, tick.div_ceil(240));
    // The filter, with its keys.
    rig.key(K::F, Modifiers::COMMAND);
    if let Some(Dialog::Filter(filter)) = &mut rig.studio.event_list.dialog {
        filter.way = Way::Only;
    }
    rig.plain(K::Enter);
    assert_eq!(rig.studio.event_table(0).unwrap().rows.len(), 0);
    assert!(rig.shows("300 Events"));
    rig.plain(K::ArrowDown);
}
#[test]
fn many_thousand_events_cost_no_more_than_those_in_view() {
    let mut rig = Rig::new(&[]);
    let mut doc = rig.doc().clone();
    let midi = doc.tracks[0].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    for n in 0..50_000u64 {
        let key = 36 + (n % 48) as u8;
        for (tick, status) in [(n * 60, 0x90), (n * 60 + 30, 0x80)] {
            events.push(Event {
                tick,
                status,
                meta: None,
                data: vec![key, 80],
                was: None,
            });
        }
        end.tick = n * 60 + 30;
    }
    events.push(end);
    let studio = &mut rig.studio;
    studio
        .refresh(doc, studio.path.clone(), studio.pool.clone())
        .unwrap();
    assert!(rig.shows("50000 Events"));
    let words = rig.shown().len();
    assert!(words < 200, "{words}");
    let table = rig.studio.event_table(0).unwrap();
    // Nothing is made again as long as the track stays.
    for _ in 0..3 {
        rig.shown();
        assert!(Arc::ptr_eq(&table, &rig.studio.event_table(0).unwrap()));
    }
    rig.studio.event_list.goto = Some((49_999, Goto::Near));
    rig.shown();
    rig.click(rig.at(49_999, Field::Start), Modifiers::NONE);
    assert_eq!(rig.marked(), [49_999 * 60]);
    rig.typed(49_999, Field::Attack, "5");
    assert_eq!(rig.events()[rig.events().len() - 3].data[1], 5);
    rig.key(K::A, Modifiers::COMMAND);
    let since = Instant::now();
    for _ in 0..20 {
        rig.shown();
    }
    println!(
        "a frame with 50,000 selected notes: {:?}",
        since.elapsed() / 20
    );
    let since = Instant::now();
    rig.plain(K::Delete);
    println!("all deleted after {:?}", since.elapsed());
    assert!(rig.notes().is_empty() && rig.studio.history.done() == 2);
}
#[test]
fn the_menus_open_and_the_sub_counter_shows() {
    let mut rig = mixed();
    rig.studio.sub_units = Units::Samples;
    rig.click(pos2(WIDE - 12., 12.), Modifiers::NONE);
    let shown = rig.shown();
    for words in [
        "Go To…",
        "Show Sub Counter",
        "View Filter…",
        "Insert At Edit Location",
    ] {
        assert!(shown.iter().any(|w| w == words), "{words} in {shown:?}");
    }
    rig.plain(K::Escape);
    rig.studio.event_list.sub = true;
    let frame = rig.studio.score.frame_at_tick(400).unwrap();
    assert!(rig.shows(&frame.to_string()));
    rig.click(pos2(60., 12.), Modifiers::NONE);
    let name = rig.doc().tracks[1].name.clone();
    assert!(rig.shown().iter().any(|w| w.trim() == name));
}
#[test]
fn what_was_typed_is_saved() -> Result<()> {
    let mut rig = mixed();
    rig.typed(0, Field::Value, "77");
    rig.key(K::N, Modifiers::COMMAND);
    rig.plain(K::ArrowRight);
    rig.write("20");
    rig.plain(K::Enter);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Events.brotools");
    rig.doc().save_new(&path)?;
    let mut studio = Studio::default();
    studio.run(Action::Open(path))?;
    let midi = |s: &Studio| s.doc.as_ref().unwrap().tracks[0].midi.clone();
    assert!(midi(&studio) == midi(&rig.studio) && midi(&studio).is_some());
    // The list of the other session has no lines of this one.
    let mut again = Rig::over(studio);
    assert!(again.shows("11 Events"));
    Ok(())
}
#[test]
fn alt_and_the_equals_sign_open_and_close_it() -> Result<()> {
    let mut window = tools::tests::Window::new()?;
    let keys = |w: &mut tools::tests::Window| w.frame(vec![struck(K::Equals, Modifiers::ALT)]);
    keys(&mut window);
    // It needs a track with notes.
    assert!(!window.studio.event_list.open);
    assert!(window.studio.status.contains("MIDI or instrument track"));
    window.studio.add_midi(None)?;
    keys(&mut window);
    assert!(window.studio.event_list.open);
    keys(&mut window);
    assert!(!window.studio.event_list.open);
    let last = window.studio.doc.as_ref().unwrap().tracks.len() - 1;
    window.studio.track_do_on(last, board::Do::Events);
    assert!(window.studio.event_list.open);
    assert_eq!(window.studio.event_track(), Some(last));
    // The window itself, inside the main one.
    let ctx = egui::Context::default();
    for _ in 0..3 {
        _ = ctx.run(Default::default(), |ctx| {
            assert!(!window.studio.event_list_window(ctx, true));
        });
    }
    assert!(window.studio.event_list.open);
    Ok(())
}
