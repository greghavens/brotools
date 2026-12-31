//! The MIDI Event List window: the events of one MIDI track as text. What is
//! selected in it is what is selected in the Edit window.
use super::*;
use brotools_engine::{
    Past, Release,
    midi::{Event, NoteEdit},
};
use event_rows::{Field, Filter, How, KINDS, Kind, NOTE, Row, Table, Way};
use event_typing::{Press, Typed, ordered, press_of, type_into, typed_field};
use rulers::{Bars, Meters, Units};
use skin::*;
use std::collections::BTreeSet;

const HEAD_HIGH: f32 = 24.;
const TITLES: f32 = 18.;
const ROW: f32 = 16.;
const GUTTER: f32 = 18.;
const EVENT: f32 = 119.;
const NAME: &str = "MIDI Event List";

/// What is selected in the Edit window.
#[derive(Clone, Default, PartialEq)]
struct Seen {
    turn: u64,
    picks: u64,
    clip: Option<(usize, usize)>,
    span: Option<tools::Span>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Goto {
    /// Just into view, for a step to the next line.
    Near,
    /// Into the middle, unless it is in view.
    Show,
    Top,
}
/// Lines that are selected and are no notes, for Undo and Redo.
#[derive(Clone)]
pub(super) struct Picked {
    track: Option<u64>,
    /// The events they are places in.
    seen: Arc<Vec<Event>>,
    others: BTreeSet<usize>,
    anchor: Option<usize>,
    head: Option<usize>,
}
/// Tells two states of them apart.
pub(super) type Turn = (u64, Option<usize>, Option<usize>);

/// A value with the keyboard.
struct Typing {
    /// The number of the track it was opened on.
    track: Option<u64>,
    at: usize,
    field: Field,
    how: How,
    typed: Typed,
    /// The track as it was, since the event is known by its place.
    seen: Arc<Vec<Event>>,
    /// Everything in it is still to be selected.
    fresh: bool,
    wrong: bool,
}
/// A note that is being entered.
struct Entry {
    /// The number of the track it was opened on.
    track: Option<u64>,
    how: How,
    /// In the order of `NOTE`.
    typed: [Typed; 5],
    focus: usize,
    fresh: bool,
    wrong: Option<usize>,
}
enum Dialog {
    Go(Go),
    Filter(Filter),
}
struct Go {
    units: Units,
    typed: Typed,
    error: String,
    fresh: bool,
}
fn value_id() -> egui::Id {
    egui::Id::new("event list value")
}
fn entry_id(n: usize) -> egui::Id {
    egui::Id::new(("event list entry", n))
}
fn place_id() -> egui::Id {
    egui::Id::new("event list go to")
}
pub(super) struct EventList {
    pub open: bool,
    /// The number that stays with the track.
    track: Option<u64>,
    /// Follow the selection of the Edit window, and scroll to it.
    target: bool,
    follow: bool,
    /// Scroll during playback.
    page: bool,
    sub: bool,
    ends: bool,
    filter: Filter,
    table: Option<Arc<Table>>,
    /// Selected lines that are no notes. Notes are selected in the Edit window.
    others: BTreeSet<usize>,
    /// The events that a range begins at, and that was reached last.
    anchor: Option<usize>,
    head: Option<usize>,
    /// The events that all three are places in, and how often they changed.
    held: Option<Arc<Vec<Event>>>,
    turns: u64,
    /// What was selected when Undo or Redo brought them back.
    kept: Option<Seen>,
    /// The time signatures, read once for each state of the session.
    meters: Option<Meters>,
    /// Input that waits for what came before it to be drawn.
    later: Vec<egui::Event>,
    dragging: bool,
    seen: Seen,
    /// The track that was clicked, and the insertion point.
    target_seen: Option<usize>,
    cursor: Option<u64>,
    /// It was just opened.
    fresh: bool,
    /// How far it is scrolled down.
    offset: f32,
    goto: Option<(usize, Goto)>,
    /// The line that played last.
    played: Option<usize>,
    typing: Option<Typing>,
    /// Where the value that is typed was drawn.
    place: Rect,
    entry: Option<Entry>,
    /// The note that was entered last, its release velocity, and how many ticks
    /// a quarter had there.
    last: Option<(NoteEdit, u8, u64)>,
    dialog: Option<Dialog>,
}
impl Default for EventList {
    fn default() -> Self {
        Self {
            open: false,
            track: None,
            target: true,
            follow: true,
            page: true,
            sub: false,
            ends: false,
            filter: Filter::default(),
            table: None,
            others: BTreeSet::new(),
            anchor: None,
            head: None,
            held: None,
            turns: 0,
            kept: None,
            meters: None,
            later: vec![],
            dragging: false,
            seen: Seen::default(),
            target_seen: None,
            cursor: None,
            fresh: false,
            offset: 0.,
            goto: None,
            played: None,
            typing: None,
            place: Rect::NOTHING,
            entry: None,
            last: None,
            dialog: None,
        }
    }
}
impl EventList {
    /// Show another track. What is being entered belongs to the one it was
    /// begun on, so it ends here. Returns whether anything was.
    fn turn_to(&mut self, track: Option<u64>) -> bool {
        if self.track == track {
            return false;
        }
        let typed = self.typing.is_some() || self.entry.is_some();
        (self.track, self.table) = (track, None);
        (self.typing, self.entry, self.dialog) = (None, None, None);
        self.later.clear();
        self.forget();
        typed
    }
    /// The lines are not selected any more, or went to other places.
    fn forget(&mut self) {
        self.others.clear();
        (self.anchor, self.head, self.played) = (None, None, None);
        self.dragging = false;
        self.turns += 1;
    }
    fn close(&mut self) {
        (self.open, self.table, self.meters) = (false, None, None);
        (self.typing, self.entry, self.dialog) = (None, None, None);
        (self.held, self.kept) = (None, None);
        self.later.clear();
        self.forget();
    }
    /// Something in it waits for the keyboard.
    fn busy(&self) -> bool {
        self.typing.is_some() || self.entry.is_some() || self.dialog.is_some()
    }
    /// The field that has the keyboard.
    fn field(&self) -> Option<egui::Id> {
        let entry = self.entry.as_ref().map(|e| entry_id(e.focus));
        entry.or(self.typing.as_ref().map(|_| value_id()))
    }
    pub fn turn(&self) -> Turn {
        (self.turns, self.anchor, self.head)
    }
    pub fn picked(&self) -> Option<Arc<Picked>> {
        let seen = self.held.clone().filter(|_| self.open)?;
        Some(Arc::new(Picked {
            track: self.track,
            seen,
            others: self.others.clone(),
            anchor: self.anchor,
            head: self.head,
        }))
    }
}

/// What the mouse did in the lines.
enum Did {
    Press(usize, egui::Modifiers),
    Reach(usize),
    Open(usize, Field),
}
/// Where the columns are.
#[derive(Clone, Copy)]
struct Columns {
    start: Rect,
    sub: Rect,
    event: Rect,
    info: Rect,
}
impl Columns {
    fn new(row: Rect, sub: bool) -> Self {
        let counters = if sub { 2. } else { 1. };
        let start = ((row.width() - GUTTER - EVENT) * 0.6 / counters).clamp(84., 128.);
        let mut left = row.left() + GUTTER;
        let mut next = |wide: f32| {
            let place = Rect::from_x_y_ranges(left..=left + wide, row.y_range());
            left += wide;
            place
        };
        Self {
            start: next(start),
            sub: next(if sub { start } else { 0. }),
            event: next(EVENT),
            info: next((row.right() - left_of(row, start, sub)).max(40.)),
        }
    }
    /// Where a value stands. A controller has its value behind its name.
    fn field(&self, field: Field) -> Rect {
        let part = |from: f32, wide: f32| {
            let left = self.event.left() + from;
            Rect::from_x_y_ranges(left..=left + wide, self.event.y_range())
        };
        match field {
            Field::Start => self.start,
            Field::Key => part(18., 36.),
            Field::Attack => part(54., 32.),
            Field::Release => part(86., 32.),
            Field::Value => part(54., 64.),
            Field::Long => self.info,
        }
    }
}
fn left_of(row: Rect, start: f32, sub: bool) -> f32 {
    row.left() + GUTTER + EVENT + start * if sub { 2. } else { 1. }
}

impl Studio {
    /// Alt and =, or the Window menu.
    pub(super) fn turn_event_list(&mut self) {
        match self.event_list.open {
            true => self.event_list.close(),
            false => self.open_event_list(None),
        }
    }
    /// Show this track, or the chosen one.
    pub(super) fn open_event_list(&mut self, track: Option<usize>) {
        let midi = |t: &usize| self.instruments().contains(t);
        let Some(track) = track.filter(midi).or_else(|| self.midi_track()) else {
            self.status = "Error · Choose a MIDI or instrument track first.".into();
            return;
        };
        let id = self.surfaces.ids.get(track).copied();
        self.turn_events(id);
        (self.event_list.open, self.event_list.fresh) = (true, true);
    }
    fn turn_events(&mut self, track: Option<u64>) {
        if self.event_list.turn_to(track) {
            self.status = "Error · The track changed, so nothing was entered.".into();
        }
    }
    /// Why nothing can be changed now, if so.
    fn events_free(&self) -> Result<()> {
        if self.tape.live.is_some() || self.recording.is_some() {
            return Err(live::BUSY.into());
        }
        match self.asked() {
            true => Err("close the dialog first".into()),
            false => Ok(()),
        }
    }
    /// Whether this happened. If not, the status line says why.
    fn told<T>(&mut self, done: Result<T>) -> Option<T> {
        done.map_err(|e| self.status = format!("Error · {e}")).ok()
    }
    /// The time scales of the session. Its events are searched for signatures
    /// only after they changed.
    fn event_bars<'a>(&'a self, doc: &Session) -> Bars<'a> {
        match self.event_list.meters.as_ref().filter(|m| m.fits(doc)) {
            Some(meters) => Bars::over(doc, &self.score, meters),
            None => Bars::new(doc, &self.score),
        }
    }
    /// The insertion point as a tick. There is none ahead of the first bar.
    fn event_insertion(&self, bars: &Bars) -> Option<u64> {
        let marked = self.editors.mark.is_some_and(|m| m.1 == self.cursor);
        let there = marked || self.cursor >= bars.frame(0);
        there.then(|| self.editors.insertion(self.cursor, bars))
    }
    /// The line at the insertion point.
    fn event_near(&self, table: &Table) -> Option<usize> {
        let bars = self.event_bars(self.doc.as_ref()?);
        table.near(self.event_insertion(&bars).unwrap_or(0))
    }
    /// Undo and Redo bring back the lines that are no notes, if the list shows
    /// their track and that has the same events again.
    pub(super) fn recall_events(&mut self, was: Option<&Picked>) {
        let Some(was) = was.filter(|_| self.event_list.open) else {
            return;
        };
        let ids = &self.surfaces.ids;
        let at = ids.iter().position(|id| Some(*id) == was.track);
        let track = at.and_then(|t| self.doc.as_ref()?.tracks.get(t));
        let Some(midi) = track.and_then(|t| t.midi.as_ref()) else {
            return;
        };
        let now = midi.events.clone();
        if !Arc::ptr_eq(&now, &was.seen) && now != was.seen {
            return;
        }
        if self.event_list.track != was.track {
            let list = &self.event_list;
            if !list.target || list.busy() || was.others.is_empty() {
                return;
            }
            self.turn_events(was.track);
        }
        let list = &mut self.event_list;
        list.forget();
        list.others.clone_from(&was.others);
        (list.anchor, list.head) = (was.anchor, was.head);
        list.held = Some(now);
        self.event_list.kept = Some(self.event_seen());
    }
    /// `free` is false while a dialog or a recording holds the session. Returns
    /// whether a key that stops a recording was pressed then.
    pub(super) fn event_list_window(&mut self, ctx: &egui::Context, free: bool) -> bool {
        if !self.event_list.open {
            return false;
        }
        if self.doc.is_none() {
            self.event_list.close();
            return false;
        }
        self.note_choice();
        let free = free && !self.asked();
        let shell = window::Shell {
            id: egui::Id::new(NAME),
            title: NAME,
            size: vec2(492., 460.),
            least: vec2(380., 180.),
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            // Inside the main window its keys go to the timeline.
            let own = ui.ctx().viewport_id() != egui::ViewportId::ROOT;
            ui.add_enabled_ui(free, |ui| self.event_list(ui, own));
        });
        // Its edits are steps of their own.
        self.note_choice();
        if !open || !self.event_list.open {
            self.event_list.close();
        }
        key.is_some_and(|key| self.window_key(key, free))
    }
    /// The track it shows. Once that is gone, the chosen one or the first.
    fn event_track(&mut self) -> Option<usize> {
        let doc = self.doc.as_ref()?;
        let ids = &self.surfaces.ids;
        let own = |t: &usize| doc.tracks.get(*t).is_some_and(|t| t.midi.is_some());
        let at = self.event_list.track;
        let at = at.and_then(|id| ids.iter().position(|i| *i == id));
        let at = at.filter(own).or_else(|| self.midi_track());
        let id = at.and_then(|t| ids.get(t).copied());
        self.turn_events(id);
        at
    }
    /// Its lines as they are now. A value that was being typed goes with the
    /// events it was for.
    fn event_table(&mut self, track: usize) -> Option<Arc<Table>> {
        let doc = self.doc.as_ref()?;
        let events = &doc.tracks.get(track)?.midi.as_ref()?.events;
        let notes = self.score.notes.get(track)?;
        let list = &mut self.event_list;
        if !list.meters.as_ref().is_some_and(|m| m.fits(doc)) {
            list.meters = Some(Meters::read(doc));
        }
        let same = |t: &&Arc<Table>| Arc::ptr_eq(&t.events, events);
        let old = list.table.as_ref().filter(same);
        if let Some(table) = old.filter(|t| t.filter == list.filter) {
            return Some(table.clone());
        }
        if old.is_none() {
            // Undo can have brought back what was selected among these.
            if !list.held.as_ref().is_some_and(|h| Arc::ptr_eq(h, events)) {
                list.forget();
            }
            list.held = Some(events.clone());
            self.editors.edit.watch(doc);
            let own = |t: &mut Typing| !Arc::ptr_eq(&t.seen, events);
            if list.typing.take_if(own).is_some() {
                self.status = "Error · The track changed, so the value was not entered.".into();
            }
        }
        let table = Arc::new(Table::new(events, notes, &list.filter));
        list.table = Some(table.clone());
        Some(table)
    }
    /// Tells which lines are selected.
    fn event_marks<'a>(
        &'a self,
        track: usize,
        table: &'a Table,
        bars: &'a Bars<'a>,
    ) -> Option<impl Fn(&Row) -> bool + 'a> {
        let doc = self.doc.as_ref()?;
        let reached = |s: &&tools::Span| special::reach(doc, s.tracks()).contains(&track);
        let span = self.span.as_ref().filter(|_| self.ranged());
        let frames = span.filter(reached).map(tools::Span::range);
        let hand = &self.editors.edit;
        let ticks = hand.time_on(track);
        Some(move |row: &Row| {
            let tick = table.events[row.at].tick;
            if let Some(frames) = &frames {
                return frames.contains(&bars.frame(tick));
            }
            let timed = ticks.is_some_and(|t| t.contains(&tick));
            timed
                || match row.note {
                    Some(_) => hand.chosen.contains(&(track, row.at)),
                    None => self.event_list.others.contains(&row.at),
                }
        })
    }
    fn marked_events(&self, track: usize, table: &Table) -> Vec<Row> {
        let Some(doc) = &self.doc else { return vec![] };
        let bars = self.event_bars(doc);
        let marks = self.event_marks(track, table, &bars);
        marks.map_or(vec![], |m| {
            table.rows.iter().filter(|r| m(r)).copied().collect()
        })
    }
    /// The first selected line.
    fn first_event(&self, track: usize, table: &Table) -> Option<usize> {
        let bars = self.event_bars(self.doc.as_ref()?);
        let marks = self.event_marks(track, table, &bars)?;
        table.rows.iter().position(marks)
    }
    fn event_seen(&self) -> Seen {
        Seen {
            turn: self.editors.edit.turn,
            picks: self.editors.picks,
            clip: self.selection,
            span: self.span.clone(),
        }
    }
    /// Remember what is selected, so that a change by others is noticed.
    fn heed_events(&mut self) {
        self.event_list.seen = self.event_seen();
        self.event_list.target_seen = self.paste_target;
        self.event_list.cursor = self.stopped().then_some(self.cursor);
    }
    /// Go where the Edit window went.
    fn follow_events(&mut self, track: usize) {
        let list = &mut self.event_list;
        let (seen, target, cursor) = (list.seen.clone(), list.target_seen, list.cursor);
        let fresh = std::mem::take(&mut list.fresh);
        self.heed_events();
        let chose = seen != self.event_list.seen;
        let target = self.paste_target.filter(|t| Some(*t) != target);
        let moved = self.event_list.cursor.filter(|c| Some(*c) != cursor);
        let kept = self.event_list.kept.take() == Some(self.event_list.seen.clone());
        if chose {
            if !kept {
                self.event_list.forget();
            }
            if let Some(doc) = &self.doc {
                self.editors.edit.watch(doc);
            }
        }
        // Nobody is taken away from what is being entered.
        if !fresh && (!self.event_list.target || self.event_list.busy()) {
            return;
        }
        let mut to = track;
        if !fresh && (chose || target.is_some()) {
            to = self.event_choice(target).unwrap_or(track);
            if to != track {
                let id = self.surfaces.ids.get(to).copied();
                self.turn_events(id);
            }
        }
        if fresh || to != track || self.event_list.follow && (chose || moved.is_some()) {
            self.scroll_to_events(to);
        }
    }
    /// The track that notes or time were chosen on, or that was clicked.
    fn event_choice(&self, target: Option<usize>) -> Option<usize> {
        let doc = self.doc.as_ref()?;
        let midi = self.instruments();
        let tracks: BTreeSet<usize> = match self.span.as_ref().filter(|_| self.ranged()) {
            Some(span) => special::reach(doc, span.tracks()),
            None => self.editors.edit.chosen.iter().map(|n| n.0).collect(),
        };
        let mut tracks = tracks.into_iter().filter(|t| midi.contains(t)).peekable();
        if tracks.peek().is_none() {
            return target.filter(|t| midi.contains(t));
        }
        let shown = self.event_list.track;
        let own = |t: &usize| self.surfaces.ids.get(*t).copied() == shown;
        let all: Vec<usize> = tracks.collect();
        all.iter().copied().find(own).or(all.first().copied())
    }
    /// To the first selected line, or else to the insertion point.
    fn scroll_to_events(&mut self, track: usize) {
        let Some(table) = self.event_table(track) else {
            return;
        };
        let first = self.first_event(track, &table);
        let to = first.or_else(|| self.event_near(&table));
        self.event_list.goto = to.map(|r| (r, Goto::Show));
    }
    /// Select these lines in the Edit window too. `keep` leaves notes of other
    /// tracks selected. The insertion point goes to a tick, unless it plays.
    /// Where a step or a range begins is up to whoever chose them.
    fn choose_events(&mut self, track: usize, rows: &[Row], keep: bool, go: Option<u64>) {
        let Some(doc) = &self.doc else { return };
        let hand = &mut self.editors.edit;
        let mut notes: BTreeSet<roll::Id> = BTreeSet::new();
        if keep {
            notes.extend(hand.chosen.iter().filter(|n| n.0 != track));
        }
        let own = rows.iter().filter(|r| r.note.is_some());
        notes.extend(own.map(|r| (track, r.at)));
        hand.time(None);
        hand.choose(doc, notes);
        let others = rows.iter().filter(|r| r.note.is_none());
        self.event_list.forget();
        self.event_list.others = others.map(|r| r.at).collect();
        (self.selection, self.span) = (None, None);
        self.paste_target = Some(track);
        if let Some(tick) = go.filter(|_| self.stopped()) {
            self.insert_at(tick);
        }
        self.heed_events();
    }
    /// Select this one line, which the next step or range begins at.
    fn choose_event(&mut self, track: usize, row: Row, go: Option<u64>) {
        self.choose_events(track, &[row], false, go);
        (self.event_list.head, self.event_list.anchor) = (Some(row.at), Some(row.at));
    }
    /// Move the insertion point to an exact tick.
    fn insert_at(&mut self, tick: u64) {
        let Some(doc) = &self.doc else { return };
        let frame = self.event_bars(doc).frame(tick);
        self.action(Action::Seek(frame));
        if self.tape.live.is_none() {
            self.editors.mark = Some((tick, self.cursor));
        }
    }
    /// Go so many lines on. Returns the line it came to.
    fn step_events(&mut self, track: usize, by: i64, more: bool) -> Option<usize> {
        let table = self.event_table(track)?;
        let last = table.rows.len().checked_sub(1)?;
        let from = self.event_list.head.and_then(|at| table.find(at));
        let from = from.or_else(|| self.first_event(track, &table));
        let to = match from {
            Some(from) => (from as i64 + by).clamp(0, last as i64) as usize,
            None => self.event_near(&table)?,
        };
        let row = table.rows[to];
        if more {
            let anchor = self.event_list.anchor;
            let mut rows = self.marked_events(track, &table);
            rows.push(row);
            self.choose_events(track, &rows, true, None);
            (self.event_list.head, self.event_list.anchor) = (Some(row.at), anchor);
        } else {
            self.choose_event(track, row, table.tick(to));
        }
        self.event_list.goto = Some((to, Goto::Near));
        Some(to)
    }
    /// Select from the line where the range began to this one.
    fn reach_events(&mut self, track: usize, to: usize) {
        let Some(table) = self.event_table(track) else {
            return;
        };
        let Some(row) = table.rows.get(to).copied() else {
            return;
        };
        let from = self.event_list.anchor.and_then(|at| table.find(at));
        let from = from.unwrap_or(to);
        let rows = &table.rows[from.min(to)..=from.max(to)];
        self.choose_events(track, rows, false, None);
        self.event_list.anchor = Some(table.rows[from].at);
        self.event_list.head = Some(row.at);
        self.event_list.goto = Some((to, Goto::Near));
    }

    /// Begin to type a value of an event.
    fn type_event(&mut self, track: usize, row: usize, field: Field) {
        let free = self.events_free();
        if self.told(free).is_none() {
            return;
        }
        let Some(table) = self.event_table(track) else {
            return;
        };
        let Some(&own) = table.rows.get(row) else {
            return;
        };
        let note = own.note.and_then(|n| self.score.notes[track].get(n));
        let all = event_rows::fields(&table.events, own.at, note);
        if !all.contains(&field) {
            self.status = match all.is_empty() {
                true => "Error · This event can only be looked at.",
                false => "Error · This note has no length. Type one first.",
            }
            .into();
            return;
        }
        let Some(doc) = &self.doc else { return };
        let bars = self.event_bars(doc);
        let how = self.event_how();
        let Some(text) = self.event_text((track, &table), own, field, how, &bars) else {
            return;
        };
        let read = || Some(roll::read(doc, &self.score, (track, own.at))?.length);
        let exact = match field {
            Field::Start => Some(table.events[own.at].tick),
            Field::Long => read(),
            _ => None,
        };
        self.event_list.entry = None;
        self.event_list.place = Rect::NOTHING;
        self.event_list.typing = Some(Typing {
            track: self.event_list.track,
            at: own.at,
            field,
            how,
            typed: Typed::new(text, exact),
            seen: table.events.clone(),
            fresh: true,
            wrong: false,
        });
        self.event_list.goto = Some((row, Goto::Near));
    }
    /// The scale and the form that values are shown in now.
    fn event_how(&self) -> How {
        How {
            units: self.units,
            ends: self.event_list.ends,
        }
    }
    /// A value as the list shows it.
    fn event_text(
        &self,
        (track, table): (usize, &Table),
        row: Row,
        field: Field,
        how: How,
        bars: &Bars,
    ) -> Option<String> {
        let doc = self.doc.as_ref()?;
        let event = &table.events[row.at];
        if field == Field::Start {
            return Some(event_rows::show_place(how.units, event.tick, bars));
        }
        if let Some((kind, _, value)) = event_rows::controller(event) {
            return Some(event_rows::show_value(kind, value));
        }
        let own = self.score.notes.get(track)?.get(row.note?)?;
        // A note without an end has no more than these.
        if field == Field::Key {
            return Some(midi_ops::key_name(own.key));
        }
        if field == Field::Attack {
            return Some(own.velocity.to_string());
        }
        let note = roll::read(doc, &self.score, (track, row.at))?;
        let release = table.events[own.off?].data[1];
        Some(event_rows::show_note(field, &note, release, how, bars))
    }
    /// Write what was typed, if anything. Returns whether the value is done
    /// with. One that is refused stays there to be corrected.
    fn finish_value(&mut self, track: usize) -> bool {
        let Some(mut typing) = self.event_list.typing.take() else {
            return true;
        };
        self.event_list.head = Some(typing.at);
        // The counter rounds, so a value stays exactly as it is until it is
        // typed or stepped.
        if typing.typed.untouched() && self.same_value(track, &typing) {
            return true;
        }
        match self.write_value(track, &typing) {
            Ok(at) => {
                if let Some(table) = self.event_table(track)
                    && let Some(row) = table.find(at)
                {
                    self.choose_event(track, table.rows[row], None);
                    self.event_list.goto = Some((row, Goto::Near));
                }
                true
            }
            Err(e) => {
                self.status = format!("Error · {e}");
                typing.wrong = true;
                self.event_list.typing = Some(typing);
                false
            }
        }
    }
    /// Whether the exact ticks of a value are still those of its event.
    fn same_value(&self, track: usize, typing: &Typing) -> bool {
        let Some(exact) = typing.typed.exact() else {
            return true;
        };
        let doc = self.doc.as_ref();
        let note = || roll::read(doc?, &self.score, (track, typing.at));
        match typing.field {
            Field::Long => note().is_some_and(|n| n.length == exact),
            _ => typing.seen[typing.at].tick == exact,
        }
    }
    /// Returns the place of the event afterwards.
    fn write_value(&mut self, track: usize, typing: &Typing) -> Result<usize> {
        self.events_free()?;
        let (at, how, typed) = (typing.at, typing.how, &typing.typed);
        let text = typed.text.as_str();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let own = self.surfaces.ids.get(track).copied() == typing.track;
        let midi = doc.tracks.get(track).and_then(|t| t.midi.as_ref());
        let midi = midi.filter(|m| own && Arc::ptr_eq(&m.events, &typing.seen));
        let midi = midi.ok_or("the track changed")?;
        let event = midi.events.get(at).ok_or("this event is gone")?;
        let bars = self.event_bars(doc);
        if let Some((kind, _, value)) = event_rows::controller(event) {
            let to = match typing.field {
                Field::Start => (typed.place(how, &bars)?, value),
                _ => (event.tick, event_rows::read_value(kind, text)?),
            };
            self.note_choice();
            let mut moved = None;
            self.edit_midi(|doc| {
                moved = doc.change_point(track, at, Some(to))?;
                Ok(BTreeSet::new())
            })?;
            return Ok(moved.ok_or("nothing was written")?);
        }
        let note = roll::read(doc, &self.score, (track, at));
        let mut new = note.ok_or("this event can only be looked at")?;
        let mut ends = None;
        match typing.field {
            Field::Start => new.tick = typed.place(how, &bars)?,
            Field::Key => new.key = event_rows::read_key(text)?,
            Field::Attack | Field::Value => new.velocity = event_rows::read_velocity(text, 1)?,
            Field::Release => {
                let velocity = event_rows::read_velocity(text, 0)?;
                ends = Some(Release {
                    off: true,
                    velocity,
                });
            }
            Field::Long => new.length = typed.long(how, new.tick, &bars)?,
        }
        if Some(new) == note && ends.is_none() {
            return Ok(at);
        }
        self.write_event_note(track, Some(at), new, ends)
    }
    /// The same command that the note editor uses. Returns the new place.
    fn write_event_note(
        &mut self,
        track: usize,
        old: Option<usize>,
        new: NoteEdit,
        ends: Option<Release>,
    ) -> Result<usize> {
        self.events_free()?;
        // Undo comes back to what is selected right now.
        self.note_choice();
        let written = self.edit_midi(|doc| {
            let on = doc.write_notes(track, &[((old, Some(new)), ends, Past::Own)])?;
            Ok(on.into_iter().map(|on| (track, on)).collect())
        })?;
        Ok(written.first().ok_or("nothing was written")?.1)
    }
    /// Remove one line, or all that are selected. What the filter hides stays.
    fn delete_events(&mut self, track: usize, only: Option<usize>) {
        if let Err(e) = self.try_delete_events(track, only) {
            self.status = format!("Error · {e}");
        }
    }
    fn try_delete_events(&mut self, track: usize, only: Option<usize>) -> Result<()> {
        self.events_free()?;
        let table = self.event_table(track).ok_or("choose a MIDI track first")?;
        let rows = match only {
            Some(row) => vec![*table.rows.get(row).ok_or("this event is gone")?],
            None => self.marked_events(track, &table),
        };
        let (mut notes, mut others, mut left) = (vec![], BTreeSet::new(), 0);
        for row in &rows {
            let note = row.note.and_then(|n| self.score.notes[track].get(n));
            match event_rows::kind(&table.events[row.at]) {
                Some(Kind::Note) if note.is_some_and(|n| n.off.is_some()) => notes.push(row.at),
                Some(Kind::Note | Kind::Exclusive) | None => left += 1,
                _ => _ = others.insert(row.at),
            }
        }
        if notes.is_empty() && others.is_empty() {
            return match left {
                0 => Ok(()),
                _ => Err("these events can only be looked at".into()),
            };
        }
        self.note_choice();
        self.edit_midi(|doc| {
            if !others.is_empty() {
                doc.remove_events(track, &others)?;
            }
            // The notes have moved up by what was ahead of them.
            let ahead: Vec<usize> = others.iter().copied().collect();
            let now = |on: &usize| on - ahead.partition_point(|o| o < on);
            let gone = notes
                .iter()
                .map(|on| ((Some(now(on)), None), None, Past::Own));
            let gone: Vec<_> = gone.collect();
            if !gone.is_empty() {
                doc.write_notes(track, &gone)?;
            }
            Ok(BTreeSet::new())
        })?;
        self.event_table(track);
        self.choose_events(track, &[], false, None);
        if left > 0 {
            self.status = format!("{left} of the events can only be looked at, so they stay");
        }
        Ok(())
    }

    /// Open the fields for a new note, at the insertion point. `again` takes the
    /// values of the last one.
    fn enter_note(&mut self, again: bool) {
        let free = self.events_free();
        if self.told(free).is_none() {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let bars = self.event_bars(doc);
        let at = self.event_insertion(&bars);
        let tick = at.unwrap_or(0);
        let usual = || {
            let entry = &self.editors.entry;
            let length = entry.length(midi_track::note_value(self.grid));
            let note = NoteEdit {
                channel: 0,
                key: 60,
                velocity: entry.velocity,
                tick,
                length: length.ticks(&bars, tick),
            };
            (note, 0, bars.ppq())
        };
        // Ticks of another session can last longer or shorter.
        let last = self.event_list.last.filter(|l| again && l.2 == bars.ppq());
        let (note, release, _) = last.unwrap_or_else(usual);
        let note = NoteEdit { tick, ..note };
        let how = self.event_how();
        let mut typed = NOTE.map(|f| {
            let text = event_rows::show_note(f, &note, release, how, &bars);
            let exact = match f {
                Field::Start => Some(tick),
                Field::Long => Some(note.length),
                _ => None,
            };
            Typed::new(text, exact)
        });
        if at.is_none() {
            typed[0] = Typed::default();
            self.status = "Error · The cursor is ahead of the first bar. Type a start.".into();
        }
        self.event_list.entry = Some(Entry {
            track: self.event_list.track,
            how,
            typed,
            focus: 0,
            fresh: true,
            wrong: at.is_none().then_some(0),
        });
    }
    /// Write the note that was entered. A value that cannot be read is marked.
    fn finish_entry(&mut self, track: usize) {
        let Some(mut entry) = self.event_list.entry.take() else {
            return;
        };
        match self.read_entry(track, &entry) {
            Ok((note, velocity, ppq)) => {
                let ends = Some(Release {
                    off: true,
                    velocity,
                });
                let own = self.surfaces.ids.get(track).copied() == entry.track;
                let written = match own {
                    true => self.write_event_note(track, None, note, ends),
                    false => Err("the track changed".into()),
                };
                if let Some(on) = self.told(written) {
                    self.event_list.last = Some((note, velocity, ppq));
                    self.event_list.filter.admit_notes();
                    if let Some(table) = self.event_table(track)
                        && let Some(row) = table.find(on)
                    {
                        self.choose_event(track, table.rows[row], None);
                        self.event_list.goto = Some((row, Goto::Show));
                    }
                    return;
                }
            }
            Err((n, e)) => {
                self.status = format!("Error · {e}");
                (entry.wrong, entry.focus, entry.fresh) = (Some(n), n, true);
            }
        }
        self.event_list.entry = Some(entry);
    }
    /// The note, its release velocity, and the ticks of a quarter.
    fn read_entry(
        &self,
        track: usize,
        entry: &Entry,
    ) -> std::result::Result<(NoteEdit, u8, u64), (usize, String)> {
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = self.event_bars(doc);
        let [start, key, attack, release, long] = &entry.typed;
        fn told<T>(n: usize, read: Result<T>) -> std::result::Result<T, (usize, String)> {
            read.map_err(|e| (n, e.to_string()))
        }
        let tick = told(0, start.place(entry.how, &bars))?;
        let note = NoteEdit {
            channel: roll::voice(doc, &self.score, track),
            key: told(1, event_rows::read_key(&key.text))?,
            velocity: told(2, event_rows::read_velocity(&attack.text, 1))?,
            tick,
            length: 1,
        };
        let release = told(3, event_rows::read_velocity(&release.text, 0))?;
        let length = told(4, long.long(entry.how, tick, &bars))?;
        Ok((NoteEdit { length, ..note }, release, bars.ppq()))
    }
    /// A value one step higher or lower.
    fn stepped(
        &self,
        (field, how): (Field, How),
        typed: &Typed,
        by: i64,
        event: &Event,
    ) -> Option<Typed> {
        let doc = self.doc.as_ref()?;
        let bars = self.event_bars(doc);
        let text = typed.text.as_str();
        let small = |v: u8, least: u8| {
            let v = i64::from(v) + by;
            v.clamp(least.into(), 127) as u8
        };
        let next = match field {
            Field::Start | Field::Long => {
                return typed.step(field, how, event.tick, by, &bars);
            }
            Field::Key => midi_ops::key_name(small(event_rows::read_key(text).ok()?, 0)),
            Field::Attack => {
                let v = event_rows::read_velocity(text, 1).ok()?;
                small(v, 1).to_string()
            }
            Field::Release => {
                let v = event_rows::read_velocity(text, 0).ok()?;
                small(v, 0).to_string()
            }
            Field::Value => {
                let (kind, ..) = event_rows::controller(event)?;
                let v = event_rows::read_value(kind, text).ok()?;
                let most = i64::from(kind.most()).max(127);
                let v = (i64::from(v) + by).clamp(0, most) as u16;
                event_rows::show_value(kind, v)
            }
        };
        let mut new = typed.clone();
        new.text = next;
        Some(new)
    }
    fn nudge_event(&mut self, by: i64) {
        if let Some(mut entry) = self.event_list.entry.take() {
            let n = entry.focus;
            let event = Event {
                tick: self.entry_start(&entry).unwrap_or(0),
                status: 0x90,
                meta: None,
                data: vec![0, 1],
                was: None,
            };
            if let Some(typed) = self.stepped((NOTE[n], entry.how), &entry.typed[n], by, &event) {
                (entry.typed[n], entry.fresh) = (typed, true);
                entry.wrong = entry.wrong.filter(|w| *w != n);
            }
            self.event_list.entry = Some(entry);
            self.settle_entry();
        } else if let Some(mut typing) = self.event_list.typing.take() {
            let event = typing.seen[typing.at].clone();
            let what = (typing.field, typing.how);
            if let Some(typed) = self.stepped(what, &typing.typed, by, &event) {
                (typing.typed, typing.fresh, typing.wrong) = (typed, true, false);
            }
            self.event_list.typing = Some(typing);
        }
    }
    fn entry_start(&self, entry: &Entry) -> Option<u64> {
        let bars = self.event_bars(self.doc.as_ref()?);
        entry.typed[0].place(entry.how, &bars).ok()
    }
    /// A length that nobody typed is kept wherever the note goes, so how it is
    /// written follows the start.
    fn settle_entry(&mut self) {
        let Some(mut entry) = self.event_list.entry.take() else {
            return;
        };
        let start = self.entry_start(&entry);
        if let (Some(tick), Some(length), Some(doc)) = (start, entry.typed[4].exact(), &self.doc) {
            let text = event_rows::show_long(entry.how, (tick, length), &self.event_bars(doc));
            if text != entry.typed[4].text {
                entry.typed[4] = Typed::new(text, Some(length));
                entry.fresh |= entry.focus == 4;
            }
        }
        self.event_list.entry = Some(entry);
    }

    fn press_event(&mut self, track: usize, press: Press) {
        let entry = self.event_list.entry.is_some();
        let typing = self.event_list.typing.as_ref().map(|t| t.field);
        match press {
            Press::Close => self.event_list.open = false,
            Press::Leave => (self.event_list.entry, self.event_list.typing) = (None, None),
            Press::Done if entry => self.finish_entry(track),
            Press::Done => _ = self.finish_value(track),
            Press::Nudge(by) => self.nudge_event(by),
            Press::Side(later) if entry => {
                if let Some(entry) = &mut self.event_list.entry {
                    let to = entry.focus as i64 + if later { 1 } else { -1 };
                    (entry.focus, entry.fresh) = (to.clamp(0, 4) as usize, true);
                }
            }
            Press::Side(later) => {
                let Some(field) = typing.filter(|_| self.finish_value(track)) else {
                    return;
                };
                let head = self.event_list.head;
                let row = self.event_table(track).zip(head);
                let Some((table, at)) = row else { return };
                let Some(row) = table.find(at) else { return };
                let note = table.rows[row].note;
                let note = note.and_then(|n| self.score.notes[track].get(n));
                let all = event_rows::fields(&table.events, at, note);
                let now = all.iter().position(|f| *f == field).unwrap_or(0) as i64;
                let to = now + if later { 1 } else { -1 };
                let to = to.clamp(0, all.len() as i64 - 1).max(0) as usize;
                if let Some(&field) = all.get(to) {
                    self.type_event(track, row, field);
                }
            }
            Press::Step(by, more) => {
                if !self.finish_value(track) {
                    return;
                }
                let row = self.step_events(track, by, more);
                if let (Some(field), Some(row)) = (typing, row)
                    && self.can_type(track, row)
                {
                    self.type_near(track, row, field);
                }
            }
            Press::Edit => {
                let Some(table) = self.event_table(track) else {
                    return;
                };
                let head = self.event_list.head.and_then(|at| table.find(at));
                if let Some(row) = head.or_else(|| self.first_event(track, &table)) {
                    self.type_near(track, row, Field::Start);
                }
            }
            Press::Delete => self.delete_events(track, None),
            Press::All => {
                if let Some(table) = self.event_table(track) {
                    self.choose_events(track, &table.rows, false, None);
                }
            }
            Press::Insert(again) => self.enter_note(again),
            Press::Go => self.ask_event_place(),
            Press::Filter => {
                let filter = self.event_list.filter.clone();
                self.event_list.dialog = Some(Dialog::Filter(filter));
            }
        }
    }
    /// Whether anything of an event can be typed.
    fn can_type(&mut self, track: usize, row: usize) -> bool {
        self.event_table(track).is_some_and(|table| {
            let own = table.rows[row];
            let note = own.note.and_then(|n| self.score.notes[track].get(n));
            !event_rows::fields(&table.events, own.at, note).is_empty()
        })
    }
    /// The same value of another event, or its start if it has no such value.
    fn type_near(&mut self, track: usize, row: usize, field: Field) {
        let Some(table) = self.event_table(track) else {
            return;
        };
        let own = table.rows[row];
        let note = own.note.and_then(|n| self.score.notes[track].get(n));
        let all = event_rows::fields(&table.events, own.at, note);
        let same = all.iter().find(|f| **f == field).or(all.first());
        self.type_event(track, row, same.copied().unwrap_or(field));
    }
    fn ask_event_place(&mut self) {
        let Some(doc) = &self.doc else { return };
        let bars = self.event_bars(doc);
        let typed = match self.event_insertion(&bars) {
            Some(tick) => {
                let text = event_rows::show_place(self.units, tick, &bars);
                Typed::new(text, Some(tick))
            }
            None => Typed::default(),
        };
        self.event_list.dialog = Some(Dialog::Go(Go {
            units: self.units,
            typed,
            error: String::new(),
            fresh: true,
        }));
    }
    /// Move the insertion point and the list to a place.
    fn go_to_event(&mut self, track: usize, go: &Go) -> Result<()> {
        self.events_free()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let how = How {
            units: go.units,
            ends: false,
        };
        let tick = go.typed.place(how, &self.event_bars(doc))?;
        self.choose_events(track, &[], false, None);
        self.insert_at(tick);
        self.heed_events();
        if let Some(table) = self.event_table(track) {
            self.event_list.goto = table.near(tick).map(|row| (row, Goto::Top));
        }
        Ok(())
    }

    /// The whole window. `keys` is whether it has the keyboard.
    pub(super) fn event_list(&mut self, ui: &mut egui::Ui, keys: bool) {
        let (all, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        ui.painter().rect_filled(all, 0., BG);
        let Some(mut track) = self.event_track() else {
            let words = "There is no MIDI track.";
            text(ui, all.center(), Align2::CENTER_CENTER, 11., LABEL, words);
            return;
        };
        // The lines that somebody saw as the mouse went down.
        let before = self.event_list.table.clone();
        self.event_table(track);
        self.follow_events(track);
        track = self.event_track().unwrap_or(track);
        let live = ui.is_enabled() && self.event_list.dialog.is_none();
        let mut swallow = false;
        if live {
            // Arrows and Tab go through the events, not through the buttons.
            let none = egui::FocusDirection::None;
            ui.ctx().memory_mut(|m| m.move_focus(none));
            swallow = self.hear_events(ui, keys);
            self.settle_entry();
        } else if !ui.is_enabled() {
            self.event_list.later.clear();
        }
        track = self.event_track().unwrap_or(track);
        let Some(table) = self.event_table(track) else {
            return;
        };
        swallow |= !before.is_some_and(|b| Arc::ptr_eq(&b, &table));
        let bar = all.with_max_y(all.top() + HEAD_HIGH);
        if let Some(to) = self.event_head(ui, bar, track, &table) {
            // Shown from here on.
            let id = self.surfaces.ids.get(to).copied();
            self.turn_events(id);
            self.scroll_to_events(to);
            ui.ctx().request_repaint();
            return;
        }
        let mut top = bar.bottom();
        let titles = Rect::from_min_size(pos2(all.left(), top), vec2(all.width(), TITLES));
        self.event_titles(ui, titles);
        top += TITLES;
        if self.event_list.entry.is_some() {
            let place = Rect::from_min_size(pos2(all.left(), top), vec2(all.width(), TITLES));
            self.event_entry(ui, place);
            top += TITLES;
        }
        let mut body = Rect::from_min_max(pos2(all.left(), top), all.max);
        if self.status.starts_with("Error") {
            let foot = body.with_min_y(body.bottom() - TITLES);
            body.max.y = foot.top();
            ui.painter().rect_filled(foot, 0., PANEL);
            let at = foot.left_center() + vec2(6., 0.);
            let font = FontId::proportional(11.);
            let p = ui.painter_at(foot);
            p.text(at, Align2::LEFT_CENTER, &self.status, font, RED);
        }
        // The header can have changed what is shown.
        let table = self.event_table(track).unwrap_or(table);
        let did = self.event_lines(ui, body, track, &table);
        if live && !swallow {
            if !did.is_empty() {
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            for did in did {
                self.event_did(track, did);
            }
        }
        self.event_dialog(ui.ctx(), track, ui.is_enabled());
    }
    /// The keys, what they write and the presses of one frame, in their order.
    /// A press beside the value that is typed enters it. Returns whether that
    /// was refused, so that the press does nothing else.
    fn hear_events(&mut self, ui: &egui::Ui, keys: bool) -> bool {
        use egui::Event as E;
        let ctx = ui.ctx().clone();
        let drawn = self.event_list.field();
        let mut all = std::mem::take(&mut self.event_list.later);
        all.extend(ctx.input_mut(|i| std::mem::take(&mut i.events)));
        // What is left for others, and what the field has yet to be told.
        let (mut rest, mut told) = (vec![], vec![]);
        let (mut acted, mut refused) = (false, false);
        let mut all = all.into_iter();
        while let Some(event) = all.next() {
            let entry = self.event_list.entry.is_some();
            let typing = entry || self.event_list.typing.is_some();
            let key = match &event {
                E::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if keys || typing => Some((*key, *modifiers)),
                _ => None,
            };
            let press = key.and_then(|(key, held)| press_of(key, held, typing, entry));
            let track = self.event_track();
            if let (Some(press), Some(track)) = (press, track) {
                self.tell_field(&ctx, &mut told);
                self.press_event(track, press);
                acted = true;
                if self.event_list.dialog.is_none() && self.event_list.open {
                    continue;
                }
            } else if let E::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } = &event
            {
                self.tell_field(&ctx, &mut told);
                let beside = !self.event_list.place.contains(*pos);
                if self.event_list.typing.is_some()
                    && beside
                    && let Some(track) = track
                {
                    refused = !self.finish_value(track);
                }
                rest.push(event);
            } else if key.is_some() && (!typing || event_typing::of_the_shell(&event)) {
                self.tell_field(&ctx, &mut told);
                rest.push(event);
            } else {
                match typing && ordered(&event) {
                    true => told.push(event),
                    false => rest.push(event),
                }
                continue;
            }
            // Others act on this one, and what follows counts after that.
            let (later, now) = all.by_ref().partition(ordered);
            self.event_list.later = later;
            rest.extend::<Vec<_>>(now);
        }
        // The field takes the rest by itself, if it was there to be seen.
        let field = self.event_list.field();
        let hidden = self.event_list.typing.is_some() && self.event_list.place == Rect::NOTHING;
        if acted || hidden || field != drawn {
            self.tell_field(&ctx, &mut told);
        }
        rest.append(&mut told);
        ctx.input_mut(|i| i.events = rest);
        if let Some(old) = drawn.filter(|_| field.is_none()) {
            // Or the next key would still count as typed.
            ctx.memory_mut(|m| m.surrender_focus(old));
        }
        if acted || !self.event_list.later.is_empty() {
            // The Edit window was drawn already.
            ctx.request_repaint();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        refused
    }
    /// Writes what was typed into the field that has the keyboard.
    fn tell_field(&mut self, ctx: &egui::Context, told: &mut Vec<egui::Event>) {
        let events = std::mem::take(told);
        let Some(id) = self.event_list.field() else {
            return;
        };
        if let Some(entry) = &mut self.event_list.entry {
            let n = entry.focus;
            let text = &mut entry.typed[n].text;
            let before = text.clone();
            type_into(ctx, id, text, &mut entry.fresh, events);
            if *text != before {
                entry.wrong = entry.wrong.filter(|w| *w != n);
            }
            self.settle_entry();
        } else if let Some(typing) = &mut self.event_list.typing {
            let before = typing.typed.text.clone();
            type_into(ctx, id, &mut typing.typed.text, &mut typing.fresh, events);
            typing.wrong &= typing.typed.text == before;
        }
    }
    fn event_did(&mut self, track: usize, did: Did) {
        let Some(table) = self.event_table(track) else {
            return;
        };
        match did {
            Did::Press(row, held) => {
                let own = table.rows[row];
                let tick = table.events[own.at].tick;
                if let Some(mut entry) = self.event_list.entry.take_if(|e| e.focus == 0) {
                    // Its place is the one for the new note.
                    if let Some(doc) = &self.doc {
                        let bars = self.event_bars(doc);
                        let text = event_rows::show_place(entry.how.units, tick, &bars);
                        entry.typed[0] = Typed::new(text, Some(tick));
                    }
                    (entry.fresh, entry.wrong) = (true, entry.wrong.filter(|w| *w != 0));
                    self.event_list.entry = Some(entry);
                    self.settle_entry();
                } else if held.alt {
                    self.delete_events(track, Some(row));
                } else if held.command {
                    let mut rows = self.marked_events(track, &table);
                    match rows.iter().position(|r| *r == own) {
                        Some(n) => _ = rows.remove(n),
                        None => rows.push(own),
                    }
                    self.choose_events(track, &rows, true, None);
                    (self.event_list.head, self.event_list.anchor) = (Some(own.at), Some(own.at));
                } else if held.shift {
                    self.reach_events(track, row);
                    self.event_list.dragging = true;
                } else {
                    self.choose_event(track, own, Some(tick));
                    self.event_list.dragging = true;
                }
            }
            Did::Reach(row) => {
                self.reach_events(track, row);
                self.event_list.dragging = true;
            }
            Did::Open(row, field) => {
                if self.event_list.entry.is_none() && self.finish_value(track) {
                    self.type_event(track, row, field);
                }
            }
        }
    }

    /// The track selector, the count, the target and the menu. Returns another
    /// track that was chosen.
    fn event_head(
        &mut self,
        ui: &mut egui::Ui,
        bar: Rect,
        track: usize,
        table: &Table,
    ) -> Option<usize> {
        ui.painter().rect_filled(bar, 0., BAR);
        let doc = self.doc.as_ref()?;
        let mut chosen = None;
        let place = Rect::from_min_size(bar.min + vec2(6., 4.), vec2(130., 17.));
        well(ui, place);
        let name = &doc.tracks[track].name;
        let inner = place.shrink2(vec2(4., 0.));
        let press = midi_editor::popup(ui, inner, "Track", "The track that is shown", name);
        // A menu is no part of the window, so it has to be told of a dialog.
        let free = ui.is_enabled();
        let choices = |press: &egui::Response, add: &mut dyn FnMut(&mut egui::Ui)| {
            window::choices(press, |ui| ui.add_enabled_ui(free, |ui| add(ui)).inner);
        };
        choices(&press, &mut |ui| {
            for (i, t) in doc.tracks.iter().enumerate() {
                let indent = "    ".repeat(doc.depth(i));
                let folder = t.props.folder.is_some();
                let holds = |t: &usize| doc.tracks[*t].midi.is_some();
                if folder && doc.members(i).iter().any(holds) {
                    let words = RichText::new(format!("{indent}{}", t.name));
                    ui.add_enabled(false, egui::Button::new(words.italics()));
                } else if t.midi.is_some() {
                    let words = format!("{indent}{}", t.name);
                    if ui.selectable_label(i == track, words).clicked() {
                        chosen = Some(i);
                        ui.close();
                    }
                }
            }
        });
        let count = match table.count {
            1 => "1 Event".to_owned(),
            n => format!("{n} Events"),
        };
        text(ui, bar.center(), Align2::CENTER_CENTER, 11., HEAD, &count);
        let place = Rect::from_min_size(pos2(bar.right() - 40., bar.top() + 3.), vec2(17., 17.));
        let help = "Target · Follow the Edit window";
        let lit = RED.gamma_multiply(0.75);
        let target = Key::new("Target", help).lit(self.event_list.target, lit);
        let press = key(ui, place, target);
        for size in [6., 3.] {
            let line = Stroke::new(1.2_f32, C::WHITE);
            ui.painter().circle_stroke(place.center(), size, line);
        }
        if press.clicked() {
            self.event_list.target ^= true;
        }
        let place = place.translate(vec2(20., 0.));
        let press = key(
            ui,
            place,
            Key::new("MIDI Event List menu", "Window options"),
        );
        icons::mark(ui, place, "menu-round", LABEL);
        let mut asked = None;
        choices(&press, &mut |ui| asked = self.event_menu(ui));
        if let Some(asked) = asked {
            self.press_event(track, asked);
        }
        if self.event_list.fresh {
            // Scroll To Edit Selection.
            self.event_list.fresh = false;
            self.scroll_to_events(track);
        }
        chosen.filter(|t| *t != track)
    }
    fn event_menu(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let list = &mut self.event_list;
        let mut asked = None;
        let mut item = |ui: &mut egui::Ui, name: &str, keys: &str, press| {
            let button = egui::Button::new(name).shortcut_text(keys);
            if ui.add(button).clicked() {
                asked = Some(press);
                ui.close();
            }
        };
        ui.checkbox(&mut list.sub, "Show Sub Counter");
        ui.separator();
        item(ui, "Go To…", "Ctrl+G", Press::Go);
        if ui.button("Scroll To Edit Selection").clicked() {
            list.fresh = true;
            ui.close();
        }
        ui.checkbox(&mut list.page, "Page Scroll During Playback");
        ui.checkbox(&mut list.follow, "Scroll During Edit Selection");
        ui.separator();
        // What is being entered is written this way until it is done.
        let free = list.typing.is_none() && list.entry.is_none();
        ui.add_enabled_ui(free, |ui| {
            ui.radio_value(&mut list.ends, false, "Show Note Length");
            ui.radio_value(&mut list.ends, true, "Show Note End Time");
        });
        ui.separator();
        ui.menu_button("Insert", |ui| {
            item(ui, "Note", "Ctrl+N", Press::Insert(false));
            menus::later(
                ui,
                &[
                    "Pitch Bend",
                    "Program Change",
                    "Controller",
                    "Mono Aftertouch",
                    "Polyphonic Aftertouch",
                    "System Exclusive",
                ],
            );
            ui.separator();
            item(ui, "Another Note", "Ctrl+M", Press::Insert(true));
        });
        let mut on = true;
        ui.radio_value(&mut on, true, "Insert At Edit Location");
        menus::later(
            ui,
            &[
                "Insert At Playback Location",
                "Insert At Playback Location With Grid",
            ],
        );
        ui.separator();
        item(ui, "View Filter…", "Ctrl+F", Press::Filter);
        asked
    }
    fn event_titles(&self, ui: &egui::Ui, place: Rect) {
        ui.painter().rect_filled(place, 0., FACE);
        let sub = self.event_list.sub;
        let columns = Columns::new(place, sub);
        let last = match self.event_list.ends {
            true => "End/Info",
            false => "Length/Info",
        };
        for (column, name) in [
            (columns.start, "Start"),
            (columns.sub, if sub { "Sub Counter" } else { "" }),
            (columns.event, "Event"),
            (columns.info, last),
        ] {
            let at = column.left_center() + vec2(4., 0.);
            text(ui, at, Align2::LEFT_CENTER, 10., HEAD, name);
            divider(ui, column.left() - 1., place.y_range().into());
        }
    }
    /// The fields of a new note, above the list.
    fn event_entry(&mut self, ui: &mut egui::Ui, place: Rect) {
        let Some(mut entry) = self.event_list.entry.take() else {
            return;
        };
        ui.painter().rect_filled(place, 0., SHADE);
        let columns = Columns::new(place, self.event_list.sub);
        let icon = Rect::from_min_size(columns.event.min, vec2(16., TITLES));
        icons::mark(ui, icon, "note-quarter", NUMBER);
        for (n, field) in NOTE.into_iter().enumerate() {
            let place = columns.field(field).shrink2(vec2(2., 1.));
            let own = entry.focus == n;
            let ink = match entry.wrong == Some(n) {
                true => RED,
                false => NUMBER,
            };
            let id = entry_id(n);
            let fresh = own && std::mem::take(&mut entry.fresh);
            let field = typed_field(ui, id, place, &mut entry.typed[n].text, ink, own, fresh);
            if field.changed() {
                entry.wrong = entry.wrong.filter(|w| *w != n);
            }
            if field.clicked() {
                entry.focus = n;
            }
        }
        self.event_list.entry = Some(entry);
    }
    /// The lines in view, however many there are.
    fn event_lines(
        &mut self,
        ui: &mut egui::Ui,
        body: Rect,
        track: usize,
        table: &Table,
    ) -> Vec<Did> {
        let mut typing = self.event_list.typing.take();
        let armed = self.arm.any()[0];
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = self.event_bars(doc);
        let how = self.event_how();
        let playing = self.playback.is_some() && !self.paused;
        let now = table.reached(self.cursor, &bars);
        let high = body.height();
        let (offset, count) = (self.event_list.offset, table.rows.len());
        let shown = |row: usize| {
            let y = row as f32 * ROW;
            y >= offset && y + ROW <= offset + high
        };
        let busy = typing.is_some() || self.event_list.entry.is_some() || self.event_list.dragging;
        let mut goto = self.event_list.goto;
        if let Some(row) = now.filter(|_| playing && self.event_list.page && !busy)
            && self.event_list.played != now
            && !shown(row)
        {
            goto = Some((row, Goto::Top));
        }
        // The lines stay where they are under the mouse as it goes down.
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let to = goto.filter(|_| !pressed).and_then(|(row, how)| {
            let y = row.min(count.saturating_sub(1)) as f32 * ROW;
            match how {
                Goto::Top => Some(y),
                _ if shown(row) => None,
                Goto::Show => Some((y - high / 3.).max(0.)),
                Goto::Near if y < offset => Some(y),
                Goto::Near => Some((y + ROW - high).max(0.)),
            }
        });
        let mut did = Vec::new();
        let mut place = Rect::NOTHING;
        let marks = self.event_marks(track, table, &bars);
        let marked = |row: &Row| marks.as_ref().is_some_and(|m| m(row));
        let list = &self.event_list;
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body));
        inner.set_clip_rect(body.intersect(ui.clip_rect()));
        inner.spacing_mut().item_spacing.y = 0.;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("events")
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: false,
                ..Default::default()
            })
            .auto_shrink(false);
        if let Some(to) = to {
            scroll = scroll.vertical_scroll_offset(to);
        }
        let out = scroll.show_rows(&mut inner, ROW, count, |ui, range| {
            let (top, wide) = (ui.max_rect().min, ui.max_rect().width());
            let line = |row: usize| {
                let down = (row - range.start) as f32 * ROW;
                Rect::from_min_size(top + vec2(0., down), vec2(wide, ROW))
            };
            let size = vec2(wide, range.len() as f32 * ROW);
            ui.allocate_exact_size(size, egui::Sense::hover());
            let view = body.with_max_x(top.x + wide);
            let touch = ui.interact(view, ui.id().with("lines"), egui::Sense::click_and_drag());
            touch.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Event List")
            });
            let row_at = |y: f32| {
                let row = range.start as f32 + ((y - top.y) / ROW).floor();
                (row >= 0. && row < count as f32).then_some(row as usize)
            };
            let (held, at) = ui.input(|i| (i.modifiers, i.pointer.interact_pos()));
            if let Some(at) = at {
                if pressed && (touch.is_pointer_button_down_on() || touch.clicked()) {
                    did.extend(row_at(at.y).map(|row| Did::Press(row, held)));
                } else if list.dragging && touch.is_pointer_button_down_on() {
                    // Beyond an edge it goes on line by line.
                    let y = at.y.clamp(view.top() - ROW, view.bottom() + ROW - 1.);
                    let y = y.clamp(top.y - range.start as f32 * ROW, top.y + count as f32 * ROW);
                    let row = row_at(y).unwrap_or(count.saturating_sub(1));
                    if count > 0 && list.head != Some(table.rows[row].at) {
                        did.push(Did::Reach(row));
                        ui.ctx().request_repaint();
                    }
                }
                if touch.double_clicked()
                    && held.is_none()
                    && let Some(row) = row_at(at.y)
                {
                    let columns = Columns::new(line(row), list.sub);
                    let own = table.rows[row];
                    let note = own.note.map(|_| &NOTE[..]);
                    let all = note.unwrap_or(&[Field::Start, Field::Value]);
                    let hit = |f: &&Field| columns.field(**f).contains(at);
                    did.extend(all.iter().find(hit).map(|f| Did::Open(row, *f)));
                }
            }
            for row in range.clone() {
                let (place_of, own) = (line(row), table.rows[row]);
                let event = &table.events[own.at];
                let columns = Columns::new(place_of, list.sub);
                let on = marked(&own);
                if on {
                    ui.painter().rect_filled(place_of, 0., PICKED);
                }
                let ink = if on { C::WHITE } else { HEAD };
                let open = typing.as_ref().filter(|t| t.at == own.at).map(|t| t.field);
                let write = |ui: &egui::Ui, at: Rect, ink: C, words: &str| {
                    let p = ui.painter_at(at.intersect(ui.clip_rect()));
                    let spot = at.left_center() + vec2(4., 0.);
                    p.text(
                        spot,
                        Align2::LEFT_CENTER,
                        words,
                        FontId::proportional(11.),
                        ink,
                    );
                };
                if now == Some(row) {
                    let arrow = Rect::from_center_size(
                        pos2(place_of.left() + GUTTER / 2., place_of.center().y),
                        vec2(12., 12.),
                    );
                    let ink = if armed {
                        RED
                    } else {
                        C::from_rgb(120, 190, 255)
                    };
                    icons::mark(ui, arrow, "play", ink);
                }
                // Only the first of several at one place is bright.
                let first = row == 0 || table.tick(row - 1) != Some(event.tick);
                let start = if first { ink } else { ink.gamma_multiply(0.4) };
                if open != Some(Field::Start) {
                    let words = event_rows::show_place(self.units, event.tick, &bars);
                    write(ui, columns.start, start, &words);
                }
                if list.sub {
                    let words = event_rows::show_place(self.sub_units, event.tick, &bars);
                    write(ui, columns.sub, start.gamma_multiply(0.8), &words);
                }
                if own.note.is_some() {
                    let icon = Rect::from_min_size(columns.event.min, vec2(16., ROW));
                    icons::mark(ui, icon, "note-quarter", ink);
                    for field in NOTE.into_iter().skip(1).filter(|f| open != Some(*f)) {
                        let words = self.event_text((track, table), own, field, how, &bars);
                        let words = words.unwrap_or_else(|| "–".into());
                        write(ui, columns.field(field), ink, &words);
                    }
                } else {
                    let (name, value, info) = event_rows::words(event);
                    write(
                        ui,
                        columns.event.with_max_x(columns.event.left() + 54.),
                        ink,
                        &name,
                    );
                    if open != Some(Field::Value) {
                        write(ui, columns.field(Field::Value), ink, &value);
                    }
                    write(ui, columns.info, ink.gamma_multiply(0.7), &info);
                }
                if let Some(t) = typing.as_mut().filter(|t| t.at == own.at) {
                    place = columns.field(t.field);
                    let ink = if t.wrong { RED } else { NUMBER };
                    let fresh = std::mem::take(&mut t.fresh);
                    let text = &mut t.typed.text;
                    let field = typed_field(ui, value_id(), place, text, ink, true, fresh);
                    t.wrong &= !field.changed();
                }
            }
        });
        drop(marks);
        let list = &mut self.event_list;
        list.offset = out.state.offset.y;
        (list.typing, list.place) = (typing, place);
        list.goto = list.goto.filter(|_| pressed);
        list.played = now.filter(|_| playing);
        if !ui.input(|i| i.pointer.primary_down()) {
            list.dragging = false;
        }
        did
    }
    /// `free` is false while another dialog or a recording holds the session.
    fn event_dialog(&mut self, ctx: &egui::Context, track: usize, free: bool) {
        use egui::{Event as E, Key as K};
        let Some(mut dialog) = self.event_list.dialog.take() else {
            return;
        };
        let (mut done, mut close) = (false, false);
        if free {
            let mut later = std::mem::take(&mut self.event_list.later);
            ctx.input_mut(|i| {
                i.events.splice(0..0, later.drain(..));
                let ends = |e: &E| {
                    matches!(e, E::Key { key, pressed: true, .. }
                        if matches!(key, K::Enter | K::Escape))
                };
                if let Some(at) = i.events.iter().position(ends) {
                    // What follows is not for the dialog any more.
                    let (after, others): (Vec<_>, Vec<_>) =
                        i.events.drain(at + 1..).partition(ordered);
                    later = after;
                    i.events.extend(others);
                }
            });
            if !later.is_empty() {
                ctx.request_repaint();
            }
            self.event_list.later = later;
            done = ctx.input(|i| i.key_pressed(K::Enter));
            close = ctx.input(|i| i.key_pressed(K::Escape));
            if let Dialog::Go(go) = &mut dialog
                && (go.fresh || ctx.memory(|m| m.focused().is_none()))
            {
                // Its field has no keyboard yet, so it is told of this frame.
                if go.fresh {
                    event_typing::select_all(ctx, place_id(), &go.typed.text);
                }
                let own = |e: &mut E| {
                    ordered(e)
                        && !matches!(
                            e,
                            E::Key {
                                key: K::Enter | K::Escape,
                                ..
                            }
                        )
                };
                let told = ctx.input_mut(|i| i.events.extract_if(.., own).collect());
                type_into(ctx, place_id(), &mut go.typed.text, &mut go.fresh, told);
                go.fresh = false;
                ctx.memory_mut(|m| m.request_focus(place_id()));
            }
        }
        egui::Modal::new("event list dialog".into()).show(ctx, |ui| {
            if !free {
                ui.disable();
            }
            match &mut dialog {
                Dialog::Go(go) => {
                    ui.set_width(230.);
                    ui.heading("Go To");
                    let before = go.units;
                    let now = Units::ALL.iter().find(|u| u.0 == before);
                    egui::ComboBox::from_label("Time Scale")
                        .selected_text(now.map_or("", |u| u.1))
                        .show_ui(ui, |ui| {
                            for (value, name) in Units::ALL {
                                ui.selectable_value(&mut go.units, value, name);
                            }
                        });
                    if before != go.units {
                        self.go_by(before, go);
                    }
                    ui.horizontal(|ui| {
                        ui.label("Location");
                        let field = egui::TextEdit::singleline(&mut go.typed.text)
                            .id(place_id())
                            .desired_width(120.);
                        let field = ui.add(field);
                        if free && ui.memory(|m| m.focused().is_none()) && !done {
                            field.request_focus();
                        }
                    });
                    if !go.error.is_empty() {
                        ui.colored_label(RED, go.error.as_str());
                    }
                }
                Dialog::Filter(filter) => {
                    ui.set_width(360.);
                    ui.heading("MIDI Event List View Filter");
                    filter_choices(ui, filter);
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                close |= ui.button("Cancel").clicked();
                done |= ui.button("OK").clicked();
            });
        });
        if close {
            return;
        }
        if done {
            match &mut dialog {
                Dialog::Go(go) => match self.go_to_event(track, go) {
                    Ok(()) => return,
                    Err(e) => go.error = e.to_string(),
                },
                Dialog::Filter(filter) => {
                    self.event_list.filter = filter.clone();
                    return self.scroll_to_events(track);
                }
            }
        }
        self.event_list.dialog = Some(dialog);
    }
    /// Writes the same place on another time scale. One that cannot be read
    /// stays to be corrected.
    fn go_by(&self, from: Units, go: &mut Go) {
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = self.event_bars(doc);
        let how = How {
            units: from,
            ends: false,
        };
        if let Ok(tick) = go.typed.place(how, &bars) {
            let text = event_rows::show_place(go.units, tick, &bars);
            (go.typed, go.fresh) = (Typed::new(text, Some(tick)), true);
        }
    }
}
fn filter_choices(ui: &mut egui::Ui, filter: &mut Filter) {
    ui.radio_value(&mut filter.way, Way::All, "All");
    ui.radio_value(&mut filter.way, Way::Only, "Only");
    ui.radio_value(&mut filter.way, Way::Except, "All Except");
    ui.separator();
    ui.add_enabled_ui(filter.way != Way::All, |ui| {
        ui.columns(2, |sides| {
            for ((_, name), on) in KINDS.iter().zip(&mut filter.kinds) {
                sides[0].checkbox(on, *name);
            }
            for (on, number) in &mut filter.controls {
                sides[1].horizontal(|ui| {
                    ui.checkbox(on, "");
                    ui.add(egui::DragValue::new(number).range(0..=127));
                    let kind = brotools_engine::Controller::Number(*number);
                    ui.label(lanes::title(kind));
                });
            }
        });
    });
}

#[cfg(test)]
#[path = "event_list_tests.rs"]
mod tests;
