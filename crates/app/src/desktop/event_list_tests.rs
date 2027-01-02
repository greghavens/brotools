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

#[test]
fn event_markers_follow_properties_even_when_the_notes_do_not_change() -> Result<()> {
    let mut rig = Rig::new(&[note(60, 480, 240)]);
    let played = |rig: &Rig| -> Result<String> {
        let doc = rig.studio.doc.as_ref().unwrap();
        let (played, _) = doc.as_played()?;
        let index = Score::compile(&played)?.notes[0][0].on;
        Ok(midi_projection::Values::read(doc, 0)?.row(index))
    };
    assert!(played(&rig)?.contains("Note 60"));
    assert!(!rig.shows("T"));
    rig.studio.set_midi_properties(
        0,
        brotools_engine::MidiProperties {
            transpose: 2,
            ..Default::default()
        },
        false,
    )?;
    assert!(rig.shows("T"));
    let row = played(&rig)?;
    assert!(
        row.contains("Note 62") && row.contains("Length 240 ticks"),
        "{row}"
    );
    assert_eq!(rig.studio.score.notes[0][0].key, 60);
    rig.studio.track_do_on(0, board::Do::NoteClips(true));
    rig.studio.edit_midi(|doc| {
        doc.tracks[0].clips[0].set_midi_override(Some(Default::default()))?;
        Ok(Default::default())
    })?;
    assert!(rig.shows("R"));
    assert!(played(&rig)?.contains("Note 60"));
    assert!(!rig.shows("T"));
    rig.studio.run(Action::Undo(false))?;
    assert!(rig.shows("T"));
    Ok(())
}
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
    // A click beside a good value enters it, and then does what it always does.
    rig.double(rig.at(0, Field::Key));
    rig.write("65");
    rig.click(rig.at(1, Field::Key), Modifiers::ALT);
    assert_eq!(rig.keys(), [65]);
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
        if *kind == Kind::Exclusive {
            rig.double(rig.at(row, Field::Value));
            let Some(Dialog::Message(mut message)) = rig.studio.event_list.dialog.take() else {
                panic!("no SysEx dialog")
            };
            assert_eq!(message.hex, "01 02");
            assert!(rig.studio.send_exclusive(0, &mut message).is_err());
            message.hex = "7D 12 7F".into();
            rig.studio.event_list.dialog = Some(Dialog::Message(message));
            rig.plain(K::Escape);
            assert_eq!(*rig.doc(), before);
            rig.studio.type_event(0, row, Field::Value);
            let Some(Dialog::Message(message)) = &mut rig.studio.event_list.dialog else {
                panic!("no edit dialog")
            };
            message.hex = "7D 12 7F".into();
            let mut expected = rig.events().to_vec();
            expected[table.rows[row].at].data = vec![0x7d, 0x12, 0x7f, 0xf7];
            rig.plain(K::Enter);
            assert_eq!(rig.events(), expected);
            rig.studio.action(Action::Undo(false));
            rig.shown();
            assert_eq!(*rig.doc(), before);
        }
        if off || matches!(kind, Kind::Poly | Kind::Program) {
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
fn event_message_insertion_keeps_channels_and_checks_exclusive_bytes() {
    for (kind, status, data) in [
        (Kind::Bend, 0xe2, vec![1, 64]),
        (Kind::Program, 0xc2, vec![1]),
        (Kind::Control(7), 0xb2, vec![7, 1]),
        (Kind::Mono, 0xd2, vec![1]),
        (Kind::Poly, 0xa2, vec![60, 1]),
        (Kind::Exclusive, 0xf0, vec![0x7d, 1, 0xf7]),
    ] {
        let mut rig = Rig::new(&[note(62, 0, 100)]);
        let before = rig.doc().clone();
        rig.studio.press_event(0, Press::Message(kind));
        let Some(Dialog::Message(message)) = &mut rig.studio.event_list.dialog else {
            panic!("no insert dialog")
        };
        message.channel = 3;
        message.tick = 0;
        message.value = 1;
        if kind == Kind::Exclusive {
            message.hex = "F0 01 F7".into();
            rig.plain(K::Enter);
            assert_eq!(rig.doc(), &before);
            let Some(Dialog::Message(message)) = &mut rig.studio.event_list.dialog else {
                panic!("no correction dialog")
            };
            assert!(!message.error.is_empty());
            message.hex = "7d 01".into();
        }
        rig.plain(K::Enter);
        assert!(
            rig.studio.event_list.dialog.is_none(),
            "{}",
            rig.studio.status
        );
        let index = rig
            .events()
            .iter()
            .position(|e| e.status == status && e.data == data)
            .unwrap();
        assert!(index < rig.studio.score.notes[0][0].on);
        assert_eq!(rig.studio.event_list.head, Some(index));
        rig.studio.run(Action::Undo(false)).unwrap();
        assert_eq!(rig.doc(), &before);
    }
}
#[test]
fn event_message_and_note_share_the_captured_playhead() {
    let mut rig = Rig::new(&[note(62, 0, 100)]);
    let q = rig.ppq();
    let s = &mut rig.studio;
    s.unlink();
    s.put_insertion(0);
    s.cursor = s.score.frame_at_tick(q * 3 / 4).unwrap();
    s.grid = brotools_engine::midi::Grid::Quarter;
    for (where_to, tick) in [
        (insert::Location::Edit, 0),
        (insert::Location::Playback, q * 3 / 4),
        (insert::Location::Grid, q),
    ] {
        s.event_list.location = where_to;
        s.enter_note(false);
        let entry = s.event_list.entry.take().unwrap();
        assert_eq!(s.entry_start(&entry), Some(tick));
        s.begin_message(Kind::Mono).unwrap();
        let Some(Dialog::Message(message)) = s.event_list.dialog.take() else {
            panic!()
        };
        assert_eq!(message.tick, tick);
    }
}
#[test]
fn go_to_moves_the_insertion_point() {
    let all: Vec<_> = (0..300).map(|n| note(60, n * 240, 100)).collect();
    let mut rig = Rig::new(&all);
    rig.key(K::G, Modifiers::COMMAND);
    rig.write("nowhere");
    rig.plain(K::Enter);
    let Some(Dialog::Go(go)) = &mut rig.studio.event_list.dialog else {
        panic!("it was closed");
    };
    assert!(!go.error.is_empty());
    go.typed.text = "9|1|0".into();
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

/// The input of one frame.
impl Rig {
    fn at_once(&mut self, events: Vec<egui::Event>) {
        self.frame(events, Modifiers::NONE);
        // What waits is heard in the frames after it.
        for _ in 0..6 {
            self.shown();
        }
        assert!(self.studio.event_list.later.is_empty());
    }
    fn keys(&self) -> Vec<u8> {
        self.notes().iter().map(|n| n.0).collect()
    }
    /// Puts another first track in place, at this resolution.
    fn remake(ppq: u16, notes: &[NoteEdit]) -> Self {
        let mut rig = Self::new(&[]);
        let mut doc = rig.doc().clone();
        for t in &mut doc.tracks {
            t.midi = Some(brotools_engine::midi::MidiTrack::empty(ppq, &t.name));
        }
        let edits = notes.iter().map(|n| (0, (None, Some(*n)))).collect();
        midi_edit::write(&mut doc, edits).unwrap();
        let studio = &mut rig.studio;
        let (path, pool) = (studio.path.clone(), studio.pool.clone());
        studio.refresh(doc, path, pool).unwrap();
        rig.shown();
        rig
    }
    fn text(words: &str) -> egui::Event {
        egui::Event::Text(words.into())
    }
}
fn down(key: K) -> egui::Event {
    struck(key, Modifiers::NONE)
}
fn ctrl(key: K) -> egui::Event {
    struck(key, Modifiers::COMMAND)
}
#[test]
fn a_moved_controller_is_not_mistaken_for_one_like_it() {
    let mut rig = Rig::new(&[note(60, 100, 100)]);
    // Behind the note, the same value as the one that comes.
    let mut doc = rig.doc().clone();
    let midi = doc.tracks[0].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let like = |tick| Event {
        tick,
        status: 0xb0,
        meta: None,
        data: vec![7, 100],
        was: None,
    };
    let on = events.iter().position(|e| e.status == 0x90).unwrap();
    events.insert(on + 1, like(100));
    events.insert(on, like(20));
    let studio = &mut rig.studio;
    let (path, pool) = (studio.path.clone(), studio.pool.clone());
    studio.refresh(doc, path, pool).unwrap();
    rig.shown();
    let tick = 100 * 960 / rig.ppq();
    rig.double(rig.at(0, Field::Start));
    rig.write(&format!("1|1|{tick}"));
    rig.plain(K::ArrowRight);
    rig.write("5");
    rig.plain(K::Enter);
    let own = rig.events().iter().filter(|e| e.tick == 100);
    let own: Vec<_> = own.map(|e| (e.status, e.data[1])).collect();
    assert_eq!(own, [(0xb0, 5), (0x90, 90), (0xb0, 100)]);
    rig.plain(K::Delete);
    let own = rig.events().iter().filter(|e| e.tick == 100);
    let own: Vec<_> = own.map(|e| (e.status, e.data[1])).collect();
    assert_eq!(own, [(0x90, 90), (0xb0, 100)]);
}
#[test]
fn a_draft_stays_with_its_track() {
    let mut rig = Rig::new(&[note(60, 0, 100)]);
    let other = vec![(1, (None, Some(note(50, 0, 10))))];
    let on = rig
        .studio
        .edit_midi(|d| midi_edit::write(d, other))
        .unwrap();
    rig.shown();
    let count = |rig: &Rig| {
        let all = &rig.studio.score.notes;
        [all[0].len(), all[1].len()]
    };
    // A choice elsewhere leaves it where it is.
    rig.key(K::N, Modifiers::COMMAND);
    rig.write("2|1|0");
    let doc = rig.studio.doc.clone().unwrap();
    rig.studio.editors.edit.choose(&doc, on);
    rig.shown();
    assert_eq!(rig.studio.event_track(), Some(0));
    // It goes along as its track moves.
    let mut doc = rig.doc().clone();
    doc.tracks.swap(0, 1);
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path.clone(), pool.clone()).unwrap();
    let track = rig.studio.event_track().unwrap();
    let before = count(&rig);
    rig.shown();
    rig.plain(K::Enter);
    let mut after = before;
    after[track] += 1;
    assert_eq!(count(&rig), after, "{}", rig.studio.status);
    assert_eq!(rig.studio.score.notes[track][0].key, 60);
    // Another track that is asked for ends it, and so does the last of it.
    for gone in [false, true] {
        rig.studio.open_event_list(Some(0));
        rig.shown();
        rig.key(K::N, Modifiers::COMMAND);
        rig.write("9|1|0");
        if gone {
            let mut doc = rig.doc().clone();
            doc.delete_tracks(&BTreeSet::from([0]), false).unwrap();
            rig.studio.refresh(doc, path.clone(), pool.clone()).unwrap();
        } else {
            rig.studio.open_event_list(Some(1));
        }
        let before = rig.doc().clone();
        rig.shown();
        assert!(rig.studio.event_list.entry.is_none());
        assert!(rig.studio.status.contains("nothing was entered"));
        rig.plain(K::Enter);
        assert!(*rig.doc() == before);
    }
}
#[test]
fn a_draft_does_not_go_to_another_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Other.brotools");
    Rig::new(&[note(40, 0, 100)]).doc().save_new(&path)?;
    let mut rig = Rig::new(&[note(60, 0, 100)]);
    rig.key(K::N, Modifiers::COMMAND);
    rig.write("2|1|0");
    rig.studio.saved = rig.studio.doc.clone();
    rig.studio.run(Action::Open(path))?;
    let before = rig.doc().clone();
    rig.shown();
    rig.plain(K::Enter);
    assert!(rig.studio.event_list.entry.is_none() && *rig.doc() == before);
    Ok(())
}
#[test]
fn the_input_of_one_frame_counts_in_its_order() {
    let start = || {
        let mut rig = Rig::new(&[note(60, 0, 100), note(62, 200, 100), note(64, 400, 100)]);
        rig.click(rig.at(0, Field::Key), Modifiers::NONE);
        rig
    };
    let text = Rig::text;
    // What is typed ahead of Enter, and what comes after it.
    let mut rig = start();
    rig.double(rig.at(0, Field::Attack));
    rig.at_once(vec![text("1"), text("2"), down(K::Enter)]);
    assert_eq!(rig.notes()[0].3, 12);
    let mut rig = start();
    rig.double(rig.at(0, Field::Key));
    rig.at_once(vec![
        text("6"),
        text("1"),
        down(K::ArrowDown),
        text("63x"),
        down(K::Backspace),
        down(K::Tab),
        text("65"),
        down(K::Enter),
    ]);
    assert_eq!(rig.keys(), [61, 63, 65]);
    // The key that opens a value makes the next one a key of that value.
    let mut rig = start();
    let steps = rig.studio.history.done();
    rig.at_once(vec![ctrl(K::Enter), down(K::Backspace)]);
    assert_eq!((rig.keys().len(), rig.studio.history.done()), (3, steps));
    let typing = rig.studio.event_list.typing.as_ref().unwrap();
    assert_eq!(typing.typed.text, "");
    // And once it is closed, Delete is for the event again.
    rig.at_once(vec![down(K::Escape), down(K::Delete)]);
    assert_eq!(rig.keys(), [62, 64]);
    // A whole note, which then goes again as two steps.
    let mut rig = start();
    rig.at_once(vec![
        ctrl(K::N),
        text("2|1|0"),
        down(K::Tab),
        text("D2"),
        down(K::Tab),
        egui::Event::Paste("33".into()),
        down(K::Enter),
        down(K::Delete),
    ]);
    assert_eq!(
        (rig.keys(), rig.studio.history.done()),
        (vec![60, 62, 64], 2)
    );
    rig.studio.action(Action::Undo(false));
    rig.shown();
    let new = rig.notes()[3];
    assert_eq!((new.0, new.1, new.3), (50, 4 * rig.ppq(), 33));
    assert_eq!(rig.marked(), [4 * rig.ppq()]);
    // Go To, then a step from there.
    let mut rig = start();
    rig.at_once(vec![
        ctrl(K::G),
        text("1|1|700"),
        down(K::Enter),
        down(K::ArrowDown),
    ]);
    assert!(rig.studio.event_list.dialog.is_none());
    assert_eq!(rig.marked(), [400]);
}
#[test]
fn a_press_counts_between_the_keys_around_it() {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let mut rig = Rig::new(&[note(60, 0, 100), note(62, 200, 100), note(64, 400, 100)]);
    // It enters what was typed just before it.
    rig.double(rig.at(0, Field::Key));
    let to = rig.at(1, Field::Key);
    rig.frame(vec![egui::Event::PointerMoved(to)], Modifiers::NONE);
    rig.at_once(vec![Rig::text("61"), button(to, true), button(to, false)]);
    assert_eq!(rig.keys(), [61, 62, 64]);
    assert!(rig.studio.event_list.typing.is_none());
    // A line is selected before the key behind it deletes.
    rig.time += 1.;
    rig.at_once(vec![button(to, true), down(K::Delete), button(to, false)]);
    assert_eq!(rig.keys(), [61, 64]);
}
#[test]
fn keys_for_the_session_keep_their_place_among_others() {
    let mut rig = Rig::new(&[note(60, 0, 100), note(62, 200, 100)]);
    rig.click(rig.at(0, Field::Key), Modifiers::NONE);
    let steps = rig.studio.history.done();
    // Undo comes between the two, so the first note is back for the step.
    rig.at_once(vec![
        down(K::Delete),
        ctrl(K::Z),
        down(K::ArrowDown),
        down(K::Delete),
    ]);
    assert_eq!(
        (rig.keys(), rig.studio.history.done()),
        (vec![60], steps + 1)
    );
}
#[test]
fn a_value_is_read_on_the_scale_it_was_opened_on() {
    let mut rig = Rig::new(&[note(60, 100, 100)]);
    rig.studio.units = Units::Samples;
    rig.add(&[(50, &[0xb0, 1, 5])]);
    let frame = |rig: &Rig, tick| rig.studio.score.frame_at_tick(tick).unwrap();
    let q = rig.ppq();
    // A controller, then the start and the length of a note.
    let long = frame(&rig, 2 * q).to_string();
    for (field, words) in [
        (Field::Start, &long),
        (Field::Start, &long),
        (Field::Long, &long),
    ] {
        rig.studio.units = Units::Samples;
        rig.shown();
        rig.double(rig.at(0, field));
        rig.write(words);
        rig.studio.units = Units::Minutes;
        rig.shown();
        rig.plain(K::Enter);
        assert!(
            rig.studio.event_list.typing.is_none(),
            "{}",
            rig.studio.status
        );
    }
    let midi = rig.doc().tracks[0].midi.as_ref().unwrap();
    assert_eq!(midi.values(Controller::Number(1), 0), [(2 * q, 5)]);
    assert_eq!((rig.notes()[0].1, rig.notes()[0].2), (2 * q, 2 * q));
    // A new note, with its end.
    (rig.studio.units, rig.studio.event_list.ends) = (Units::Samples, true);
    rig.key(K::N, Modifiers::COMMAND);
    rig.write(&frame(&rig, 8 * q).to_string());
    for words in ["70", "50", "0", &frame(&rig, 9 * q).to_string()] {
        rig.plain(K::ArrowRight);
        rig.write(words);
    }
    rig.studio.units = Units::Minutes;
    rig.studio.event_list.ends = false;
    rig.shown();
    rig.plain(K::Enter);
    assert_eq!(
        rig.notes()[1],
        (70, 8 * q, q, 50, 0),
        "{}",
        rig.studio.status
    );
}
#[test]
fn ticks_that_the_counter_rounds_are_kept() {
    // Twice as fine as the counter.
    let mut rig = Rig::remake(1920, &[note(60, 1, 3)]);
    // Down to the first tick, one at a time, and up again.
    rig.double(rig.at(0, Field::Start));
    rig.key(K::ArrowDown, Modifiers::ALT);
    rig.plain(K::Enter);
    assert_eq!((rig.notes()[0].1, rig.notes()[0].2), (0, 3));
    rig.double(rig.at(0, Field::Long));
    rig.key(K::ArrowUp, Modifiers::ALT);
    rig.plain(K::Enter);
    assert_eq!(rig.notes()[0].2, 4);
    // Another note like the last one, on every scale.
    for (n, length) in [3, 1, 1_921].into_iter().enumerate() {
        let from = 20_000 * (n as u64 + 1);
        rig.studio.event_list.last = Some((note(70, 0, length), 9, 1920));
        for (k, units) in [Units::Bars, Units::Minutes, Units::Timecode, Units::Samples]
            .into_iter()
            .enumerate()
        {
            for ends in [false, true] {
                (rig.studio.units, rig.studio.event_list.ends) = (units, ends);
                let tick = from + 2_000 * (k as u64 * 2 + u64::from(ends)) + 1;
                let count = rig.notes().len();
                rig.studio.insert_at(tick);
                rig.key(K::M, Modifiers::COMMAND);
                rig.plain(K::Enter);
                let all = rig.notes();
                let own = all.iter().find(|n| n.1 == tick);
                assert_eq!(all.len(), count + 1, "{}", rig.studio.status);
                assert_eq!(own.unwrap().2, length, "{units:?} {ends}");
            }
        }
    }
    // An end that nobody typed goes along with the start.
    (rig.studio.units, rig.studio.event_list.ends) = (Units::Bars, true);
    rig.key(K::M, Modifiers::COMMAND);
    rig.write("90|1|0");
    rig.plain(K::Enter);
    let last = *rig.notes().last().unwrap();
    assert_eq!((last.1, last.2), (89 * 4 * 1920, 1_921));
    // Go To, as it stands, moves nothing.
    rig.studio.insert_at(10_003);
    rig.key(K::G, Modifiers::COMMAND);
    rig.plain(K::Enter);
    assert_eq!(rig.studio.editors.mark.unwrap().0, 10_003);
}
#[test]
fn a_step_on_a_coarse_scale_changes_what_it_says() {
    let mut rig = Rig::new(&[note(60, 1_000, 400)]);
    rig.studio.units = Units::Timecode;
    let shown = |rig: &Rig| {
        rig.studio
            .event_list
            .typing
            .as_ref()
            .unwrap()
            .typed
            .text
            .clone()
    };
    rig.double(rig.at(0, Field::Start));
    let before = shown(&rig);
    rig.key(K::ArrowDown, Modifiers::ALT);
    assert_ne!(shown(&rig), before);
    for _ in 0..60 {
        rig.key(K::ArrowDown, Modifiers::ALT);
    }
    rig.plain(K::Enter);
    assert_eq!((rig.notes()[0].1, rig.notes()[0].2), (0, 400));
}
#[test]
fn an_open_dialog_waits_while_another_holds_the_session() {
    let all: Vec<_> = (0..30).map(|n| note(60, n * 240, 100)).collect();
    let mut rig = Rig::new(&all);
    rig.click(rig.at(3, Field::Key), Modifiers::NONE);
    rig.key(K::G, Modifiers::COMMAND);
    rig.write("2|1|0");
    let (cursor, chosen) = (rig.studio.cursor, rig.chosen());
    let window = |rig: &mut Rig, events| {
        rig.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 700.))),
            time: Some(rig.time),
            events,
            ..Default::default()
        };
        let studio = &mut rig.studio;
        _ = rig
            .ctx
            .run(input, |ctx| _ = studio.event_list_window(ctx, true));
    };
    rig.studio.setup_open = true;
    for events in [
        vec![],
        vec![down(K::Enter)],
        vec![Rig::text("9")],
        vec![down(K::Escape)],
    ] {
        window(&mut rig, events);
        assert!(rig.studio.event_list.dialog.is_some());
    }
    assert_eq!((rig.studio.cursor, rig.chosen()), (cursor, chosen));
    // Nor by any other way in.
    let go = Go {
        units: Units::Bars,
        typed: Typed::new("2|1|0".into(), None),
        error: String::new(),
        fresh: false,
    };
    assert!(rig.studio.go_to_event(0, &go).is_err());
    assert_eq!(rig.studio.cursor, cursor);
    rig.studio.setup_open = false;
    window(&mut rig, vec![]);
    window(&mut rig, vec![down(K::Enter)]);
    assert!(rig.studio.event_list.dialog.is_none());
    assert_eq!(rig.studio.editors.mark.unwrap().0, 4 * rig.ppq());
}
#[test]
fn a_step_after_go_to_begins_there() {
    let all: Vec<_> = (0..300).map(|n| note(60, n * 240, 100)).collect();
    let go = |rig: &mut Rig| {
        rig.click(rig.at(0, Field::Key), Modifiers::NONE);
        rig.key(K::G, Modifiers::COMMAND);
        rig.write("9|1|0");
        rig.plain(K::Enter);
        rig.shown();
        32 * rig.ppq()
    };
    let mut rig = Rig::new(&all);
    let tick = go(&mut rig).next_multiple_of(240);
    rig.plain(K::ArrowDown);
    assert_eq!(rig.marked(), [tick]);
    rig.plain(K::ArrowDown);
    assert_eq!(rig.marked(), [tick + 240]);
    // Nothing is left of the old place for the other keys either.
    let mut rig = Rig::new(&all);
    go(&mut rig);
    rig.key(K::Enter, Modifiers::COMMAND);
    assert!(rig.studio.event_list.typing.is_none());
    let row = (tick / 240) as usize + 2;
    rig.click(rig.at(row, Field::Key), Modifiers::SHIFT);
    assert_eq!(rig.marked(), [tick + 480]);
}
#[test]
fn undo_and_redo_bring_back_selected_controllers() {
    let mut rig = mixed();
    rig.studio.history = History::default();
    rig.studio.note_choice();
    rig.click(rig.at(1, Field::Start), Modifiers::NONE);
    rig.click(rig.at(3, Field::Start), Modifiers::SHIFT);
    let (before, list) = (rig.marked(), &rig.studio.event_list);
    let (head, anchor) = (list.head, list.anchor);
    assert_eq!((before.len(), list.others.len()), (3, 2));
    rig.plain(K::Delete);
    assert!(rig.marked().is_empty());
    rig.studio.action(Action::Undo(false));
    for _ in 0..3 {
        rig.shown();
        assert_eq!(rig.marked(), before);
    }
    let list = &rig.studio.event_list;
    assert_eq!((list.head, list.anchor), (head, anchor));
    rig.studio.action(Action::Undo(true));
    rig.shown();
    assert!(rig.marked().is_empty());
    rig.studio.action(Action::Undo(false));
    rig.shown();
    // The line of a value that was typed, both ways.
    rig.typed(0, Field::Value, "42");
    let own = rig.marked();
    for redo in [false, true, false, true] {
        rig.studio.action(Action::Undo(redo));
        rig.shown();
        assert_eq!(rig.marked(), own, "{redo}");
    }
    // On another track they are not selected.
    rig.studio.event_list.target = false;
    rig.studio.open_event_list(Some(1));
    rig.shown();
    rig.studio.action(Action::Undo(false));
    rig.shown();
    assert_eq!(rig.studio.event_track(), Some(1));
    assert!(rig.studio.event_list.others.is_empty());
}
#[test]
fn a_frame_without_a_change_searches_no_events() {
    let all: Vec<_> = (0..2_000).map(|n| note(60, n * 240, 100)).collect();
    let mut rig = Rig::new(&all);
    rig.click(rig.at(2, Field::Key), Modifiers::NONE);
    rig.shown();
    let searched = rulers::SEARCHED.get();
    for _ in 0..5 {
        rig.shown();
        rig.plain(K::ArrowDown);
    }
    rig.double(rig.at(9, Field::Start));
    rig.key(K::ArrowUp, Modifiers::ALT);
    rig.plain(K::Escape);
    assert_eq!(rulers::SEARCHED.get(), searched);
    // A new signature is seen at once.
    assert!(rig.shows("1|2|000") || rig.shows("1|3|000"));
    let mut doc = rig.doc().clone();
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let signature = Event {
        tick: 0,
        status: 0xff,
        meta: Some(0x58),
        data: vec![1, 2, 24, 8],
        was: None,
    };
    Arc::make_mut(&mut midi.events).insert(0, signature);
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    assert!(rig.shows("2|1|000"));
}
#[test]
fn no_note_is_entered_ahead_of_the_first_bar() {
    let mut rig = Rig::new(&[note(60, 4_000, 100)]);
    let mut doc = rig.doc().clone();
    let ppq = doc.tracks[0].midi.as_ref().unwrap().ppq;
    doc.song = Some(Arc::new(brotools_engine::Song {
        ppq,
        start: 90_000,
        events: vec![],
        spread: Default::default(),
        was: vec![],
    }));
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    rig.studio.event_list.last = Some((note(50, 0, 100), 0, ppq.into()));
    for key in [K::N, K::M] {
        rig.studio.action(Action::Seek(10_000));
        let before = rig.doc().clone();
        rig.key(key, Modifiers::COMMAND);
        rig.plain(K::Enter);
        assert!(*rig.doc() == before);
        assert_eq!(rig.studio.event_list.entry.as_ref().unwrap().wrong, Some(0));
        rig.plain(K::Escape);
        rig.key(K::G, Modifiers::COMMAND);
        rig.plain(K::Enter);
        assert!(rig.studio.event_list.dialog.is_some() && rig.studio.cursor == 10_000);
        rig.plain(K::Escape);
    }
    // At the bar itself it is as ever.
    rig.studio.action(Action::Seek(90_000));
    rig.key(K::M, Modifiers::COMMAND);
    rig.plain(K::Enter);
    assert_eq!(rig.notes()[0], (50, 0, 100, 90, 0));
}
#[test]
fn a_note_without_a_length_is_given_one_first() {
    for off in [[0x80, 60, 0], [0x90, 60, 0]] {
        let mut rig = Rig::new(&[]);
        rig.add(&[(100, &[0x90, 60, 80]), (100, &off)]);
        assert_eq!(rig.notes(), [(60, 100, 0, 80, 0)]);
        for field in [Field::Start, Field::Key, Field::Attack, Field::Release] {
            rig.double(rig.at(0, field));
            assert!(rig.studio.event_list.typing.is_none());
            assert!(rig.studio.status.contains("no length"));
        }
        // The keys go straight to what can be typed.
        rig.key(K::Enter, Modifiers::COMMAND);
        rig.write("0|1|0");
        rig.plain(K::Enter);
        assert_eq!(rig.notes(), [(60, 100, rig.ppq(), 80, 0)]);
        rig.typed(0, Field::Key, "61");
        assert_eq!(rig.keys(), [61]);
        rig.studio.action(Action::Undo(false));
        rig.studio.action(Action::Undo(false));
        rig.shown();
        rig.click(rig.at(0, Field::Key), Modifiers::ALT);
        assert!(rig.notes().is_empty());
    }
}

/// A press or a release at a place.
fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn click(pos: Pos2) -> [egui::Event; 2] {
    [button(pos, true), button(pos, false)]
}
fn three() -> Rig {
    let mut rig = Rig::new(&[note(60, 0, 100), note(62, 200, 100), note(64, 400, 100)]);
    rig.click(rig.at(0, Field::Key), Modifiers::NONE);
    rig.time += 1.;
    rig
}
#[test]
fn keys_and_presses_of_one_frame_keep_their_order() {
    let [f1, delete] = [K::F1, K::Delete].map(down);
    // A key of nobody's, then Delete, then a click on another note.
    let mut rig = three();
    let [press, up] = click(rig.at(1, Field::Key));
    rig.at_once(vec![f1.clone(), delete.clone(), press, up]);
    assert_eq!(rig.keys(), [62, 64]);
    assert_eq!(rig.chosen(), [200]);
    // The click first, whatever is struck around it.
    let mut rig = three();
    let [press, up] = click(rig.at(1, Field::Key));
    rig.at_once(vec![f1.clone(), press, up, f1, delete.clone()]);
    assert_eq!(rig.keys(), [60, 64]);
    // Several of each. The places are those of the lines on the screen.
    let mut rig = three();
    let [a, b] = [0, 2].map(|row| click(rig.at(row, Field::Key)));
    let mut all = b.to_vec();
    all.push(delete.clone());
    all.extend(a);
    all.push(delete.clone());
    rig.at_once(all);
    assert_eq!((rig.keys(), rig.studio.history.done()), (vec![62], 2));
    // Undo between two clicks changes what is there in a way nobody can follow.
    let mut rig = three();
    let [a, b] = [0, 2].map(|row| click(rig.at(row, Field::Key)));
    let mut all = b.to_vec();
    all.extend([delete.clone(), ctrl(K::Z)]);
    all.extend(a);
    all.push(delete);
    rig.at_once(all);
    assert_eq!(rig.keys(), [60, 62, 64]);
}
#[test]
fn a_click_that_enters_a_value_still_selects_its_line() {
    // Each value moves the events around in another way.
    for (field, words, left) in [
        (Field::Attack, "5", vec![60, 64]),
        (Field::Start, "9|1|0", vec![64, 60]),
        (Field::Start, "1|1|0", vec![60, 64]),
    ] {
        let mut rig = three();
        rig.double(rig.at(0, field));
        rig.time += 1.;
        let to = rig.at(1, Field::Key);
        let mut all = vec![Rig::text(words)];
        all.extend(click(to));
        all.push(down(K::Delete));
        rig.at_once(all);
        assert_eq!(rig.keys(), left, "{field:?} {words}");
        assert!(!rig.studio.event_list.unsure);
    }
    // The same with a controller, over a note and its end.
    let mut rig = mixed();
    rig.double(rig.at(0, Field::Start));
    rig.time += 1.;
    let table = rig.studio.event_table(0).unwrap();
    let row = table.rows.iter().rposition(|r| r.note.is_some()).unwrap();
    let mut all = vec![Rig::text("9|1|0")];
    all.extend(click(rig.at(row, Field::Key)));
    all.push(down(K::Delete));
    rig.at_once(all);
    assert_eq!(rig.keys(), [60]);
    let midi = rig.doc().tracks[0].midi.as_ref().unwrap();
    assert_eq!(midi.values(Controller::Number(1), 0).len(), 2);
}
#[test]
fn nothing_is_deleted_after_a_click_that_nobody_can_place() {
    // The track changed between the picture and the click.
    let mut rig = three();
    let to = rig.at(1, Field::Key);
    let new = vec![(0, (None, Some(note(50, 100, 10))))];
    rig.studio.edit_midi(|d| midi_edit::write(d, new)).unwrap();
    let doc = rig.studio.doc.clone().unwrap();
    let on = rig.studio.score.notes[0][0].on;
    rig.studio
        .editors
        .edit
        .choose(&doc, BTreeSet::from([(0, on)]));
    let mut all = click(to).to_vec();
    all.push(down(K::Delete));
    rig.at_once(all);
    rig.plain(K::Delete);
    rig.key(K::Enter, Modifiers::COMMAND);
    assert_eq!(rig.keys().len(), 4);
    assert!(rig.studio.event_list.typing.is_none());
    // Another choice, here or in the Edit window, and it works again.
    rig.click(rig.at(1, Field::Key), Modifiers::NONE);
    rig.plain(K::Delete);
    assert_eq!(rig.keys(), [60, 62, 64]);
    // A value that is refused keeps the click and all behind it from anything.
    let mut rig = three();
    rig.double(rig.at(0, Field::Key));
    let mut all = vec![Rig::text("Z")];
    all.extend(click(rig.at(1, Field::Key)));
    all.extend([
        down(K::Delete),
        Rig::text("9"),
        down(K::Escape),
        down(K::Delete),
    ]);
    rig.at_once(all);
    let typing = rig.studio.event_list.typing.as_ref().unwrap();
    assert!(typing.wrong && typing.typed.text == "Z" && rig.keys().len() == 3);
}
#[test]
fn what_follows_a_press_on_a_button_waits_as_a_whole() {
    let mut rig = three();
    let target = pos2(WIDE - 32., 12.);
    rig.frame(vec![egui::Event::PointerMoved(target)], Modifiers::NONE);
    let mut all = click(target).to_vec();
    all.push(down(K::Delete));
    all.extend(click(rig.at(1, Field::Key)));
    all.push(down(K::Delete));
    rig.frame(all, Modifiers::NONE);
    assert_eq!(
        (rig.keys().len(), rig.studio.event_list.later.len()),
        (3, 5)
    );
    for _ in 0..6 {
        rig.shown();
    }
    // The first note was selected, and the second was clicked after that.
    assert_eq!(rig.keys(), [64]);
    assert!(rig.studio.event_list.later.is_empty());
}
#[test]
fn go_to_leaves_the_keys_of_the_session_alone() {
    let keys = [down(K::F12), ctrl(K::Space)];
    for key in keys {
        for fresh in [true, false] {
            let mut rig = three();
            rig.studio.status.clear();
            let mut all = vec![ctrl(K::G), Rig::text("2|1|0")];
            if !fresh {
                rig.at_once(std::mem::take(&mut all));
            }
            all.push(key.clone());
            rig.at_once(all);
            // The recording was asked for, and says what it needs.
            assert!(
                rig.studio.status.contains("record-enable"),
                "{}",
                rig.studio.status
            );
            let Some(Dialog::Go(go)) = &rig.studio.event_list.dialog else {
                panic!("it was closed");
            };
            assert_eq!(go.typed.text, "2|1|0");
            // Undo is for the words while they are typed.
            let steps = rig.studio.history.done();
            rig.at_once(vec![ctrl(K::Z), down(K::Escape)]);
            assert_eq!(rig.studio.history.done(), steps);
            assert!(rig.studio.event_list.dialog.is_none());
        }
    }
}
#[test]
fn a_draft_does_not_survive_its_session_at_the_same_place() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let [path, other] = ["One", "Two"].map(|n| dir.path().join(format!("{n}.brotools")));
    let first = Rig::new(&[note(60, 0, 100)]);
    first.doc().save_new(&path)?;
    // Tracks of the same names, with something else on them.
    Rig::new(&[note(40, 0, 100)]).doc().save_new(&other)?;
    let ways: [fn(&mut Studio, PathBuf) -> Result<()>; 2] =
        [|s, path| s.run(Action::Open(path)), |s, _| s.revert()];
    for again in ways {
        for typing in [false, true] {
            let mut studio = Studio::default();
            studio.run(Action::Open(path.clone()))?;
            let mut rig = Rig::over(studio);
            let own = std::fs::read(&path)?;
            match typing {
                true => rig.double(rig.at(0, Field::Attack)),
                false => rig.key(K::N, Modifiers::COMMAND),
            }
            rig.write("7");
            std::fs::write(&path, std::fs::read(&other)?)?;
            again(&mut rig.studio, path.clone())?;
            std::fs::write(&path, own)?;
            let before = rig.doc().clone();
            assert_eq!(rig.keys(), [40]);
            // Even if the keys come before anything is drawn.
            rig.at_once(vec![down(K::Enter)]);
            assert!(*rig.doc() == before && !rig.studio.event_list.busy());
        }
        // A session that was read again is not the one of the old draft, even
        // if somebody still holds that.
        let mut studio = Studio::default();
        studio.run(Action::Open(path.clone()))?;
        let mut rig = Rig::over(studio);
        rig.key(K::N, Modifiers::COMMAND);
        let entry = rig.studio.event_list.entry.take();
        again(&mut rig.studio, path.clone())?;
        rig.shown();
        let before = rig.doc().clone();
        rig.studio.event_list.entry = entry;
        rig.studio.finish_entry(0);
        assert!(*rig.doc() == before && rig.studio.status.contains("the track changed"));
    }
    Ok(())
}
#[test]
fn a_step_on_a_scale_wider_than_any_search_stops_at_the_next_words() {
    let tempo = Event {
        tick: 0,
        status: 0xff,
        meta: Some(0x51),
        data: vec![0x00, 0xea, 0x60],
        was: None,
    };
    // A thousand beats a minute in very fine ticks: a frame of timecode is
    // more than ten thousand of them.
    let mut rig = Rig::remake(16_000, &[note(60, 16_000, 16_000)]);
    let mut doc = rig.doc().clone();
    let midi = doc.tracks[0].midi.as_mut().unwrap();
    Arc::make_mut(&mut midi.events).insert(0, tempo);
    doc.timecode.rate = brotools_engine::timecode::Rate::ALL
        .iter()
        .find(|r| r.1.starts_with("24"))
        .unwrap()
        .0;
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    rig.studio.units = Units::Timecode;
    rig.shown();
    let words = |rig: &Rig, tick| {
        let bars = Bars::new(rig.doc(), &rig.studio.score);
        event_rows::show_place(Units::Timecode, tick, &bars)
    };
    for (key, by) in [(K::ArrowDown, -1), (K::ArrowUp, 1)] {
        let from = rig.notes()[0].1;
        let old = words(&rig, from);
        rig.double(rig.at(0, Field::Start));
        rig.key(key, Modifiers::ALT);
        rig.plain(K::Enter);
        let to = rig.notes()[0].1;
        // The very next tick with other words, and no further.
        assert_ne!(words(&rig, to), old);
        assert_eq!(words(&rig, to.checked_add_signed(-by).unwrap()), old);
        rig.studio.action(Action::Undo(false));
        rig.shown();
        // The length goes the same way.
        rig.double(rig.at(0, Field::Long));
        let text = |rig: &Rig| {
            let typing = rig.studio.event_list.typing.as_ref().unwrap();
            typing.typed.text.clone()
        };
        let old = text(&rig);
        rig.key(key, Modifiers::ALT);
        assert_ne!(text(&rig), old);
        rig.plain(K::Enter);
        assert!(rig.notes()[0].2.abs_diff(16_000) < 14_000);
        rig.studio.action(Action::Undo(false));
        rig.shown();
    }
}
#[test]
fn places_beyond_all_bounds_are_refused_before_they_are_shown() {
    let mut rig = Rig::remake(1, &[]);
    let mut doc = rig.doc().clone();
    let signature = Event {
        tick: 0,
        status: 0xff,
        meta: Some(0x58),
        data: vec![1, 2, 24, 8],
        was: None,
    };
    let midi = doc.tracks[0].midi.as_mut().unwrap();
    Arc::make_mut(&mut midi.events).insert(0, signature);
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    let most = u64::MAX;
    let before = rig.doc().clone();
    for ends in [false, true] {
        for units in Units::ALL {
            (rig.studio.units, rig.studio.event_list.ends) = (units.0, ends);
            for words in [
                format!("1|{most}|000"),
                format!("{}|1|0", i64::MAX),
                format!("1|1|{most}"),
                format!("{most}"),
                format!("{}:00", u32::MAX),
                "281474976710657".into(),
            ] {
                for field in [0, 4] {
                    rig.key(K::N, Modifiers::COMMAND);
                    for _ in 0..field {
                        rig.plain(K::Tab);
                    }
                    rig.frame(vec![egui::Event::Paste(words.clone())], Modifiers::NONE);
                    rig.shown();
                    rig.key(K::ArrowUp, Modifiers::NONE);
                    rig.plain(K::Enter);
                    assert!(rig.studio.event_list.entry.is_some(), "{words} {field}");
                    rig.plain(K::Escape);
                }
                rig.key(K::G, Modifiers::COMMAND);
                rig.frame(vec![egui::Event::Paste(words.clone())], Modifiers::NONE);
                rig.plain(K::Enter);
                // As a number of samples the last one is far, but a place.
                let there = words.starts_with("2814") && units.0 == Units::Samples;
                assert_eq!(rig.studio.event_list.dialog.is_none(), there, "{words}");
                rig.plain(K::Escape);
            }
        }
    }
    assert!(*rig.doc() == before);
}
#[test]
fn undo_keeps_the_list_where_the_selection_is() {
    // A note of the first track, and a controller of the second.
    let mut rig = mixed();
    let mut doc = rig.doc().clone();
    let midi = doc.tracks[0].midi.clone();
    doc.tracks[1].midi = midi;
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    rig.studio.history = History::default();
    rig.shown();
    let row = {
        let table = rig.studio.event_table(0).unwrap();
        table.rows.iter().position(|r| r.note.is_some()).unwrap()
    };
    rig.click(rig.at(row, Field::Key), Modifiers::NONE);
    rig.studio.open_event_list(Some(1));
    rig.shown();
    rig.click(rig.at(0, Field::Start), Modifiers::COMMAND);
    assert_eq!(rig.studio.event_list.others.len(), 1);
    assert_eq!(rig.studio.editors.edit.chosen.len(), 1);
    rig.plain(K::Delete);
    rig.studio.action(Action::Undo(false));
    for _ in 0..3 {
        rig.shown();
        assert_eq!(rig.studio.event_track(), Some(1));
        assert_eq!(rig.studio.event_list.others.len(), 1);
    }
    // The next choice in the Edit window is followed as ever.
    let doc = rig.studio.doc.clone().unwrap();
    let on = rig.studio.score.notes[0][0].on;
    rig.studio
        .editors
        .edit
        .choose(&doc, BTreeSet::from([(0, on)]));
    rig.shown();
    assert_eq!(rig.studio.event_track(), Some(0));
}
#[test]
fn a_selection_comes_back_with_its_deleted_track() {
    let mut rig = mixed();
    rig.studio.history = History::default();
    // An edit of a controller, and then the whole track.
    rig.typed(0, Field::Value, "42");
    let own = rig.marked();
    let others = rig.studio.event_list.others.clone();
    assert_eq!((own.len(), others.len()), (1, 1));
    let before = rig.studio.doc.clone().unwrap();
    let mut doc = before.clone();
    doc.delete_tracks(&BTreeSet::from([0]), false).unwrap();
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    rig.studio.history.record(before);
    rig.shown();
    assert!(rig.shows("0 Events") && rig.studio.event_list.others.is_empty());
    rig.studio.action(Action::Undo(false));
    rig.shown();
    assert_eq!(rig.studio.event_track(), Some(0));
    assert_eq!(
        (rig.marked(), &rig.studio.event_list.others),
        (own, &others)
    );
    // The step before that, of the track that is there again.
    rig.studio.action(Action::Undo(false));
    rig.shown();
    assert_eq!(rig.studio.event_list.others, others);
}
#[test]
fn an_exact_place_is_lost_with_the_cursor_and_the_tempo() {
    let start = || Rig::new(&[note(60, 4_000, 100)]);
    // Beyond the end of the session, where the cursor cannot go.
    let mut rig = start();
    let far = 900_000;
    rig.studio.insert_at(far);
    let end = rig.studio.cursor;
    assert_eq!(rig.studio.end, end);
    let exact = |rig: &Rig| {
        let bars = Bars::new(rig.doc(), &rig.studio.score);
        rig.studio.event_insertion(&bars)
    };
    rig.shown();
    assert_eq!(exact(&rig), Some(far));
    // Away and back, and straight to the same place.
    let bars_end = |rig: &Rig| Bars::new(rig.doc(), &rig.studio.score).tick(end);
    rig.studio.action(Action::Seek(0));
    rig.studio.action(Action::Seek(end));
    assert_eq!(exact(&rig), Some(bars_end(&rig)));
    rig.studio.insert_at(far);
    rig.studio.action(Action::Seek(end));
    assert_eq!(exact(&rig), Some(bars_end(&rig)));
    // By something that sets it without a word.
    rig.studio.insert_at(far);
    rig.studio.cursor = 0;
    rig.shown();
    rig.studio.cursor = end;
    assert_eq!(exact(&rig), Some(bars_end(&rig)));
    // Another first bar, or another tempo.
    let song = |start, tempo: &[u8]| {
        Some(Arc::new(brotools_engine::Song {
            ppq: start_ppq(),
            start,
            events: vec![Event {
                tick: 0,
                status: 0xff,
                meta: Some(0x51),
                data: tempo.to_vec(),
                was: None,
            }],
            spread: vec![],
            was: vec![],
        }))
    };
    let usual = [0x07, 0xa1, 0x20];
    for new in [song(7_000, &usual), song(0, &[0x06, 0xa1, 0x20])] {
        let mut rig = start();
        rig.studio.insert_at(0);
        rig.studio.insert_at(4_000);
        let at = rig.studio.cursor;
        let mut doc = rig.doc().clone();
        doc.song = new;
        let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
        rig.studio.refresh(doc, path, pool).unwrap();
        rig.studio.cursor = at;
        assert!(rig.studio.editors.mark.is_none());
    }
    // Tick zero with the first bar moved behind the cursor.
    let mut rig = start();
    rig.studio.insert_at(0);
    let mut doc = rig.doc().clone();
    doc.song = song(7_000, &usual);
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    let before = rig.doc().clone();
    rig.key(K::N, Modifiers::COMMAND);
    rig.plain(K::Enter);
    assert!(*rig.doc() == before && rig.studio.event_list.entry.is_some());
}
fn start_ppq() -> u16 {
    Rig::new(&[]).ppq() as u16
}

#[test]
fn a_click_is_forgotten_with_its_selection() {
    // Beside every field, and on one, with the keyboard or a hand in between.
    for x in [6., 200.] {
        for by_key in [true, false] {
            let mut rig = three();
            let at = pos2(x, rig.at(0, Field::Key).y);
            rig.at_once(click(at).to_vec());
            if by_key {
                rig.at_once(vec![down(K::ArrowDown)]);
            } else {
                let doc = rig.studio.doc.clone().unwrap();
                let on = rig.studio.score.notes[0][1].on;
                let to = BTreeSet::from([(0, on)]);
                rig.studio.editors.edit.choose(&doc, to);
                rig.shown();
            }
            assert_eq!(rig.chosen(), [200]);
            // Within the time of a double click, which this is not.
            rig.time = rig.studio.event_list.click.map_or(rig.time, |c| c.0);
            let mut all = click(at).to_vec();
            all.push(down(K::Delete));
            rig.at_once(all);
            assert_eq!(rig.keys(), [62, 64], "{x} {by_key}");
        }
    }
    // Twice beside the fields selects the line as well.
    let mut rig = three();
    let at = pos2(6., rig.at(1, Field::Key).y);
    let twice = [click(at), click(at)].concat();
    rig.at_once([twice, vec![down(K::Delete)]].concat());
    assert_eq!(rig.keys(), [60, 64]);
}
#[cfg(debug_assertions)]
#[test]
fn a_frame_without_a_change_compares_no_tempo_maps() {
    let mut rig = three();
    let mut doc = rig.doc().clone();
    let events = (0..500).map(|n| Event {
        tick: n * 10,
        status: 0xff,
        meta: Some(0x51),
        data: vec![0x07, 0xa1, n as u8],
        was: None,
    });
    let song = brotools_engine::Song {
        ppq: rig.ppq() as u16,
        start: 0,
        events: events.collect(),
        spread: vec![],
        was: vec![],
    };
    doc.song = Some(Arc::new(song.clone()));
    let (path, pool) = (rig.studio.path.clone(), rig.studio.pool.clone());
    rig.studio.refresh(doc, path, pool).unwrap();
    rig.shown();
    let counts = || {
        let compared = brotools_engine::SONGS_COMPARED.get();
        (compared, rulers::SEARCHED.get())
    };
    let before = counts();
    let meters = |rig: &Rig| rig.studio.event_bars(rig.doc()).meters.clone();
    let own = meters(&rig);
    for _ in 0..5 {
        rig.shown();
        rig.frame(vec![down(K::ArrowDown)], Modifiers::NONE);
    }
    assert!(
        Arc::ptr_eq(&own, &meters(&rig)),
        "the signatures were copied"
    );
    assert_eq!(counts(), before);
    // One that is made anew is read once, and not compared either.
    rig.studio.doc.as_mut().unwrap().song = Some(Arc::new(song));
    for _ in 0..3 {
        rig.shown();
    }
    assert_eq!(counts(), (before.0, before.1 + 1));
}
