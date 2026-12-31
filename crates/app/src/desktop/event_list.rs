//! The MIDI Event List window: the events of one MIDI track as text. What is
//! selected in it is what is selected in the Edit window.
use super::*;
use brotools_engine::{
    Past, Release,
    midi::{Event, NoteEdit},
};
use event_rows::{Field, Filter, KINDS, Kind, NOTE, Row, Table, Way};
use rulers::{Bars, Units};
use skin::*;
use std::collections::BTreeSet;

const HEAD_HIGH: f32 = 24.;
const TITLES: f32 = 18.;
const ROW: f32 = 16.;
const GUTTER: f32 = 18.;
const EVENT: f32 = 119.;
const NAME: &str = "MIDI Event List";
/// The longest way to look for a value that is written in another way.
const FAR: i64 = 4_096;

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
/// A value with the keyboard.
struct Typing {
    at: usize,
    field: Field,
    /// What it showed at first, and what is there now.
    was: String,
    text: String,
    /// The track as it was, since the event is known by its place.
    seen: Arc<Vec<Event>>,
    /// Everything in it is still to be selected.
    fresh: bool,
    wrong: bool,
}
/// A note that is being entered.
struct Entry {
    /// In the order of `NOTE`.
    text: [String; 5],
    /// The start as it was shown, and the exact tick behind it.
    from: (String, u64),
    focus: usize,
    fresh: bool,
    wrong: Option<usize>,
}
enum Dialog {
    Go(Units, String, String),
    Filter(Filter),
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
    /// The note that was entered last, and its release velocity.
    last: Option<(NoteEdit, u8)>,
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
    fn turn_to(&mut self, track: Option<u64>) {
        if self.track != track {
            self.track = track;
            (self.table, self.typing) = (None, None);
            self.forget();
        }
    }
    /// The events went to other places.
    fn forget(&mut self) {
        self.others.clear();
        (self.anchor, self.head, self.played) = (None, None, None);
        self.dragging = false;
    }
    fn close(&mut self) {
        (self.open, self.table) = (false, None);
        (self.typing, self.entry, self.dialog) = (None, None, None);
        self.forget();
    }
}

/// What a key asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    /// So many lines on, and whether the others stay selected.
    Step(i64, bool),
    Side(bool),
    Nudge(i64),
    Done,
    Edit,
    Leave,
    Delete,
    All,
    Insert(bool),
    Go,
    Filter,
    Close,
}
/// Takes the keys of the window out of the input. `typing` is whether a value
/// has the keyboard, and `entry` whether it is one of a new note.
fn presses(i: &mut egui::InputState, typing: bool, entry: bool) -> Vec<Press> {
    use egui::{Event as E, Key as K};
    let mut all = Vec::new();
    i.events.retain(|event| {
        let E::Key {
            key,
            pressed: true,
            modifiers: m,
            ..
        } = event
        else {
            return true;
        };
        let press = match key {
            K::Equals if m.alt && !m.command && !m.ctrl => Press::Close,
            K::Escape if typing => Press::Leave,
            K::Enter if typing => Press::Done,
            K::Enter if m.command => Press::Edit,
            K::Tab if entry => Press::Side(!(m.shift || m.alt || m.command)),
            K::Tab if m.alt || m.command || m.ctrl => Press::Step(-1, m.shift),
            K::Tab => Press::Step(1, m.shift),
            K::ArrowUp if entry || m.alt && typing => Press::Nudge(1),
            K::ArrowDown if entry || m.alt && typing => Press::Nudge(-1),
            K::ArrowUp if !m.command && !m.alt => Press::Step(-1, m.shift),
            K::ArrowDown if !m.command && !m.alt => Press::Step(1, m.shift),
            K::ArrowLeft if typing && m.is_none() => Press::Side(false),
            K::ArrowRight if typing && m.is_none() => Press::Side(true),
            _ if typing => return true,
            K::Delete | K::Backspace if !m.command => Press::Delete,
            K::A if m.command => Press::All,
            K::N if m.command && !m.shift => Press::Insert(false),
            K::M if m.command && !m.shift && !m.alt => Press::Insert(true),
            K::G if m.command && !m.shift => Press::Go,
            K::F if m.command && !m.shift && !m.alt => Press::Filter,
            _ => return true,
        };
        all.push(press);
        false
    });
    all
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
        self.event_list.turn_to(id);
        (self.event_list.open, self.event_list.fresh) = (true, true);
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
        self.event_list.turn_to(id);
        at
    }
    /// Its lines as they are now. A value that was being typed goes with the
    /// events it was for.
    fn event_table(&mut self, track: usize) -> Option<Arc<Table>> {
        let doc = self.doc.as_ref()?;
        let events = &doc.tracks.get(track)?.midi.as_ref()?.events;
        let notes = self.score.notes.get(track)?;
        let list = &mut self.event_list;
        let same = |t: &&Arc<Table>| Arc::ptr_eq(&t.events, events);
        let old = list.table.as_ref().filter(same);
        if let Some(table) = old.filter(|t| t.filter == list.filter) {
            return Some(table.clone());
        }
        if old.is_none() {
            list.forget();
            self.editors.edit.watch(doc);
            if list.typing.take().is_some() {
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
    ) -> Option<impl Fn(&Row) -> bool + 'a> {
        let doc = self.doc.as_ref()?;
        let reached = |s: &&tools::Span| special::reach(doc, s.tracks()).contains(&track);
        let span = self.span.as_ref().filter(|_| self.ranged());
        let frames = span.filter(reached).map(tools::Span::range);
        let bars = Bars::new(doc, &self.score);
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
        let marks = self.event_marks(track, table);
        marks.map_or(vec![], |m| {
            table.rows.iter().filter(|r| m(r)).copied().collect()
        })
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
        if chose {
            self.event_list.others.clear();
            (self.event_list.anchor, self.event_list.head) = (None, None);
            if let Some(doc) = &self.doc {
                self.editors.edit.watch(doc);
            }
        }
        if !fresh && !self.event_list.target {
            return;
        }
        let mut to = track;
        if !fresh && (chose || target.is_some()) {
            to = self.event_choice(target).unwrap_or(track);
            if to != track {
                let id = self.surfaces.ids.get(to).copied();
                self.event_list.turn_to(id);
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
        let first = self
            .event_marks(track, &table)
            .and_then(|m| table.rows.iter().position(m));
        let near = || {
            let doc = self.doc.as_ref()?;
            table.near(self.cursor, &Bars::new(doc, &self.score))
        };
        self.event_list.goto = first.or_else(near).map(|r| (r, Goto::Show));
    }
    /// Select these lines in the Edit window too. `keep` leaves notes of other
    /// tracks selected. The insertion point goes to a tick, unless it plays.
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
        self.event_list.others = others.map(|r| r.at).collect();
        (self.selection, self.span) = (None, None);
        self.paste_target = Some(track);
        if let Some(tick) = go.filter(|_| self.stopped()) {
            self.insert_at(tick);
        }
        self.heed_events();
    }
    /// Move the insertion point to an exact tick.
    fn insert_at(&mut self, tick: u64) {
        let Some(doc) = &self.doc else { return };
        let frame = Bars::new(doc, &self.score).frame(tick);
        self.action(Action::Seek(frame));
        if self.tape.live.is_none() {
            self.editors.mark = Some((tick, self.cursor));
        }
    }
    /// Go so many lines on. Returns the line it came to.
    fn step_events(&mut self, track: usize, by: i64, more: bool) -> Option<usize> {
        let table = self.event_table(track)?;
        let last = table.rows.len().checked_sub(1)?;
        let marked = self.marked_events(track, &table);
        let from = self.event_list.head.and_then(|at| table.find(at));
        let from = from.or_else(|| table.find(marked.first()?.at));
        let to = match from {
            Some(from) => (from as i64 + by).clamp(0, last as i64) as usize,
            None => {
                let doc = self.doc.as_ref()?;
                table.near(self.cursor, &Bars::new(doc, &self.score))?
            }
        };
        let row = table.rows[to];
        let mut rows = if more { marked } else { vec![] };
        rows.push(row);
        let go = table.tick(to).filter(|_| !more);
        self.choose_events(track, &rows, more, go);
        self.event_list.head = Some(row.at);
        if !more {
            self.event_list.anchor = Some(row.at);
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
        self.event_list.anchor = Some(table.rows[from].at);
        let rows = &table.rows[from.min(to)..=from.max(to)];
        self.choose_events(track, rows, false, None);
        self.event_list.head = Some(row.at);
        self.event_list.goto = Some((to, Goto::Near));
    }

    /// Begin to type a value of an event.
    fn type_event(&mut self, track: usize, row: usize, field: Field) {
        if self.tape.live.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        let Some(table) = self.event_table(track) else {
            return;
        };
        let Some(&own) = table.rows.get(row) else {
            return;
        };
        let note = own.note.and_then(|n| self.score.notes[track].get(n));
        let all = event_rows::fields(&table.events[own.at], note);
        if !all.contains(&field) {
            self.status = "Error · This event can only be looked at.".into();
            return;
        }
        let Some(doc) = &self.doc else { return };
        let bars = Bars::new(doc, &self.score);
        let Some(text) = self.event_text((track, &table), own, field, &bars) else {
            return;
        };
        self.event_list.entry = None;
        self.event_list.typing = Some(Typing {
            at: own.at,
            field,
            was: text.clone(),
            text,
            seen: table.events.clone(),
            fresh: true,
            wrong: false,
        });
        self.event_list.goto = Some((row, Goto::Near));
    }
    /// A value as the list shows it.
    fn event_text(
        &self,
        (track, table): (usize, &Table),
        row: Row,
        field: Field,
        bars: &Bars,
    ) -> Option<String> {
        let doc = self.doc.as_ref()?;
        let event = &table.events[row.at];
        if field == Field::Start {
            return Some(event_rows::show_place(self.units, event.tick, bars));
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
        let how = (self.units, self.event_list.ends);
        Some(event_rows::show_note(field, &note, release, how, bars))
    }
    /// Write what was typed, if anything. Returns whether the value is done
    /// with. One that is refused stays there to be corrected.
    fn finish_value(&mut self, track: usize) -> bool {
        let Some(mut typing) = self.event_list.typing.take() else {
            return true;
        };
        self.event_list.head = Some(typing.at);
        // The counter rounds, so an untouched value stays exactly as it is.
        if typing.text.trim() == typing.was {
            return true;
        }
        match self.write_value(track, &typing) {
            Ok(at) => {
                if let Some(table) = self.event_table(track)
                    && let Some(row) = table.find(at)
                {
                    self.choose_events(track, &[table.rows[row]], false, None);
                    (self.event_list.head, self.event_list.anchor) = (Some(at), Some(at));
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
    /// Returns the place of the event afterwards.
    fn write_value(&mut self, track: usize, typing: &Typing) -> Result<usize> {
        let (at, text) = (typing.at, typing.text.as_str());
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let midi = doc.tracks.get(track).and_then(|t| t.midi.as_ref());
        let midi = midi.filter(|m| Arc::ptr_eq(&m.events, &typing.seen));
        let midi = midi.ok_or("the track changed")?;
        let event = midi.events.get(at).ok_or("this event is gone")?;
        let bars = Bars::new(doc, &self.score);
        let units = self.units;
        if let Some((kind, channel, value)) = event_rows::controller(event) {
            let old = event.tick;
            let (tick, value) = match typing.field {
                Field::Start => (event_rows::read_place(units, text, &bars)?, value),
                _ => (old, event_rows::read_value(kind, text)?),
            };
            self.edit_midi(|doc| {
                doc.change_point(track, at, Some((tick, value)))?;
                Ok(BTreeSet::new())
            })?;
            let doc = self.doc.as_ref().ok_or("open a session")?;
            let midi = doc.tracks[track].midi.as_ref().ok_or("unknown track")?;
            // It went behind the others of its moment.
            let points = midi.points(kind, channel);
            let moved = points.iter().rev().find(|p| (p.1, p.2) == (tick, value));
            let moved = moved.filter(|_| tick != old).map(|p| p.0);
            return Ok(moved.unwrap_or(at));
        }
        let note = roll::read(doc, &self.score, (track, at));
        let mut new = note.ok_or("this event can only be looked at")?;
        let mut ends = None;
        match typing.field {
            Field::Start => new.tick = event_rows::read_place(units, text, &bars)?,
            Field::Key => new.key = event_rows::read_key(text)?,
            Field::Attack | Field::Value => new.velocity = event_rows::read_velocity(text, 1)?,
            Field::Release => {
                let velocity = event_rows::read_velocity(text, 0)?;
                ends = Some(Release {
                    off: true,
                    velocity,
                });
            }
            Field::Long => {
                let shows = self.event_list.ends;
                new.length = event_rows::read_long(units, shows, text, new.tick, &bars)?;
            }
        }
        if Some(new) == note && ends.is_none() {
            return Ok(at);
        }
        let on = self.write_event_note(track, Some(at), new, ends)?;
        Ok(on)
    }
    /// The same command that the note editor uses. Returns the new place.
    fn write_event_note(
        &mut self,
        track: usize,
        old: Option<usize>,
        new: NoteEdit,
        ends: Option<Release>,
    ) -> Result<usize> {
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
        if self.tape.live.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        let Some(doc) = &self.doc else { return };
        let bars = Bars::new(doc, &self.score);
        let tick = self.editors.insertion(self.cursor, &bars);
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
            (note, 0)
        };
        let last = self.event_list.last.filter(|_| again);
        let (note, release) = last.unwrap_or_else(usual);
        let note = NoteEdit { tick, ..note };
        let how = (self.units, self.event_list.ends);
        let text = NOTE.map(|f| event_rows::show_note(f, &note, release, how, &bars));
        self.event_list.entry = Some(Entry {
            from: (text[0].clone(), tick),
            text,
            focus: 0,
            fresh: true,
            wrong: None,
        });
    }
    /// Write the note that was entered. A value that cannot be read is marked.
    fn finish_entry(&mut self, track: usize) {
        let Some(mut entry) = self.event_list.entry.take() else {
            return;
        };
        match self.read_entry(track, &entry) {
            Ok((note, velocity)) => {
                let ends = Some(Release {
                    off: true,
                    velocity,
                });
                match self.write_event_note(track, None, note, ends) {
                    Ok(on) => {
                        self.event_list.last = Some((note, velocity));
                        self.event_list.filter.admit_notes();
                        if let Some(table) = self.event_table(track)
                            && let Some(row) = table.find(on)
                        {
                            self.choose_events(track, &[table.rows[row]], false, None);
                            (self.event_list.head, self.event_list.anchor) = (Some(on), Some(on));
                            self.event_list.goto = Some((row, Goto::Show));
                        }
                        return;
                    }
                    Err(e) => self.status = format!("Error · {e}"),
                }
            }
            Err((n, e)) => {
                self.status = format!("Error · {e}");
                (entry.wrong, entry.focus, entry.fresh) = (Some(n), n, true);
            }
        }
        self.event_list.entry = Some(entry);
    }
    fn read_entry(
        &self,
        track: usize,
        entry: &Entry,
    ) -> std::result::Result<(NoteEdit, u8), (usize, String)> {
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let [start, key, attack, release, long] = &entry.text;
        fn told<T>(n: usize, read: Result<T>) -> std::result::Result<T, (usize, String)> {
            read.map_err(|e| (n, e.to_string()))
        }
        let tick = match start.trim() == entry.from.0 {
            true => entry.from.1,
            false => told(0, event_rows::read_place(self.units, start, &bars))?,
        };
        let ends = self.event_list.ends;
        let note = NoteEdit {
            channel: roll::voice(doc, &self.score, track),
            key: told(1, event_rows::read_key(key))?,
            velocity: told(2, event_rows::read_velocity(attack, 1))?,
            tick,
            length: 1,
        };
        let release = told(3, event_rows::read_velocity(release, 0))?;
        let length = event_rows::read_long(self.units, ends, long, tick, &bars);
        let length = told(4, length)?;
        Ok((NoteEdit { length, ..note }, release))
    }
    /// A value one step higher or lower. Counters go to the next tick that is
    /// written in another way.
    fn stepped(&self, field: Field, text: &str, by: i64, event: &Event) -> Option<String> {
        let doc = self.doc.as_ref()?;
        let bars = Bars::new(doc, &self.score);
        let (units, ends) = (self.units, self.event_list.ends);
        let small = |v: u8, least: u8| {
            let v = i64::from(v) + by;
            v.clamp(least.into(), 127) as u8
        };
        let steps = || (1..=FAR).map(|n| n * by);
        match field {
            Field::Start => {
                let tick = event_rows::read_place(units, text, &bars).ok()?;
                steps().find_map(|by| {
                    let to = event_rows::show_place(units, tick.checked_add_signed(by)?, &bars);
                    (to != text).then_some(to)
                })
            }
            Field::Long => {
                let tick = event.tick;
                let long = event_rows::read_long(units, ends, text, tick, &bars).ok()?;
                steps().find_map(|by| {
                    let long = long.checked_add_signed(by).filter(|l| *l > 0)?;
                    let to = event_rows::show_long(units, ends, (tick, long), &bars);
                    (to != text).then_some(to)
                })
            }
            Field::Key => {
                let key = small(event_rows::read_key(text).ok()?, 0);
                Some(midi_ops::key_name(key))
            }
            Field::Attack => {
                let v = event_rows::read_velocity(text, 1).ok()?;
                Some(small(v, 1).to_string())
            }
            Field::Release => {
                let v = event_rows::read_velocity(text, 0).ok()?;
                Some(small(v, 0).to_string())
            }
            Field::Value => {
                let (kind, ..) = event_rows::controller(event)?;
                let v = event_rows::read_value(kind, text).ok()?;
                let most = i64::from(kind.most()).max(127);
                let v = (i64::from(v) + by).clamp(0, most) as u16;
                Some(event_rows::show_value(kind, v))
            }
        }
    }
    fn nudge_event(&mut self, by: i64) {
        if let Some(mut entry) = self.event_list.entry.take() {
            let (n, start) = (entry.focus, self.entry_start(&entry));
            let event = Event {
                tick: start,
                status: 0x90,
                meta: None,
                data: vec![0, 1],
                was: None,
            };
            if let Some(text) = self.stepped(NOTE[n], &entry.text[n], by, &event) {
                (entry.text[n], entry.fresh) = (text, true);
            }
            self.event_list.entry = Some(entry);
        } else if let Some(mut typing) = self.event_list.typing.take() {
            let event = typing.seen[typing.at].clone();
            if let Some(text) = self.stepped(typing.field, &typing.text, by, &event) {
                (typing.text, typing.fresh) = (text, true);
            }
            self.event_list.typing = Some(typing);
        }
    }
    fn entry_start(&self, entry: &Entry) -> u64 {
        let read = |doc: &Session| {
            let bars = Bars::new(doc, &self.score);
            event_rows::read_place(self.units, &entry.text[0], &bars).ok()
        };
        self.doc.as_ref().and_then(read).unwrap_or(entry.from.1)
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
                let row = self.event_table(track).zip(self.event_list.head);
                let Some((table, at)) = row else { return };
                let Some(row) = table.find(at) else { return };
                let note = table.rows[row].note;
                let note = note.and_then(|n| self.score.notes[track].get(n));
                let all = event_rows::fields(&table.events[at], note);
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
                if let (Some(field), Some(row)) = (typing, row) {
                    self.type_near(track, row, field);
                }
            }
            Press::Edit => {
                let Some(table) = self.event_table(track) else {
                    return;
                };
                let head = self.event_list.head.or_else(|| {
                    let marked = self.marked_events(track, &table);
                    marked.first().map(|r| r.at)
                });
                if let Some(row) = head.and_then(|at| table.find(at)) {
                    self.type_event(track, row, Field::Start);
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
    /// The same value of another event, or its start if it has no such value.
    fn type_near(&mut self, track: usize, row: usize, field: Field) {
        let Some(table) = self.event_table(track) else {
            return;
        };
        let own = table.rows[row];
        let note = own.note.and_then(|n| self.score.notes[track].get(n));
        let all = event_rows::fields(&table.events[own.at], note);
        let same = all.iter().find(|f| **f == field).or(all.first());
        if let Some(&field) = same {
            self.type_event(track, row, field);
        }
    }
    fn ask_event_place(&mut self) {
        let Some(doc) = &self.doc else { return };
        let bars = Bars::new(doc, &self.score);
        let text = rulers::show(self.units, self.cursor, &bars);
        self.event_list.dialog = Some(Dialog::Go(self.units, text, String::new()));
    }
    /// Move the insertion point and the list to a place.
    fn go_to_event(&mut self, track: usize, units: Units, text: &str) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let bars = Bars::new(doc, &self.score);
        let tick = event_rows::read_place(units, text, &bars)?;
        self.choose_events(track, &[], false, None);
        self.insert_at(tick);
        self.heed_events();
        if let Some(table) = self.event_table(track) {
            // The end of the session can be ahead of it.
            let row = table
                .rows
                .partition_point(|r| table.events[r.at].tick < tick);
            let row = row.min(table.rows.len().saturating_sub(1));
            self.event_list.goto = Some((row, Goto::Top));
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
        self.event_table(track);
        self.follow_events(track);
        track = self.event_track().unwrap_or(track);
        let live = ui.is_enabled() && self.event_list.dialog.is_none();
        let mut swallow = false;
        if live {
            // Arrows and Tab go through the events, not through the buttons.
            let none = egui::FocusDirection::None;
            ui.ctx().memory_mut(|m| m.move_focus(none));
            swallow = self.leave_value(ui, track);
            let entry = self.event_list.entry.is_some();
            let typing = entry || self.event_list.typing.is_some();
            if keys || typing {
                let all = ui.input_mut(|i| presses(i, typing, entry));
                if !all.is_empty() {
                    // The Edit window was drawn already.
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
                for press in all {
                    self.press_event(track, press);
                }
            }
        }
        track = self.event_track().unwrap_or(track);
        let Some(table) = self.event_table(track) else {
            return;
        };
        let bar = all.with_max_y(all.top() + HEAD_HIGH);
        if let Some(to) = self.event_head(ui, bar, track, &table) {
            // Shown from here on.
            let id = self.surfaces.ids.get(to).copied();
            self.event_list.turn_to(id);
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
        self.event_dialog(ui.ctx(), track);
    }
    /// A press beside the value that is typed enters it. Returns whether that is
    /// all the press does, as the lines have moved or the value was refused.
    fn leave_value(&mut self, ui: &egui::Ui, track: usize) -> bool {
        let press = ui.input(|i| {
            let p = &i.pointer;
            p.primary_pressed().then(|| p.interact_pos()).flatten()
        });
        let beside = press.is_some_and(|at| !self.event_list.place.contains(at));
        if self.event_list.typing.is_none() || !beside {
            return false;
        }
        let before = self.event_list.table.clone();
        let done = self.finish_value(track);
        let after = self.event_table(track);
        let same = before.zip(after).is_some_and(|(a, b)| Arc::ptr_eq(&a, &b));
        !done || !same
    }
    fn event_did(&mut self, track: usize, did: Did) {
        let Some(table) = self.event_table(track) else {
            return;
        };
        match did {
            Did::Press(row, held) => {
                let own = table.rows[row];
                let tick = table.events[own.at].tick;
                if let (Some(entry), Some(doc)) = (&mut self.event_list.entry, &self.doc)
                    && entry.focus == 0
                {
                    // Its place is the one for the new note.
                    let bars = Bars::new(doc, &self.score);
                    let text = event_rows::show_place(self.units, tick, &bars);
                    entry.from = (text.clone(), tick);
                    (entry.text[0], entry.fresh) = (text, true);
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
                    self.choose_events(track, &[own], false, Some(tick));
                    (self.event_list.head, self.event_list.anchor) = (Some(own.at), Some(own.at));
                    self.event_list.dragging = true;
                }
            }
            Did::Reach(row) => self.reach_events(track, row),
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
        window::choices(&press, |ui| {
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
        window::choices(&press, |ui| asked = self.event_menu(ui));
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
        // What is being entered is written the other way.
        let mut ends = list.ends;
        ui.radio_value(&mut ends, false, "Show Note Length");
        ui.radio_value(&mut ends, true, "Show Note End Time");
        if ends != list.ends {
            (list.typing, list.entry, list.ends) = (None, None, ends);
        }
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
            let id = ui.id().with(("entry", n));
            let fresh = own && std::mem::take(&mut entry.fresh);
            let field = typed_field(ui, id, place, &mut entry.text[n], ink, own, fresh);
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
        let bars = Bars::new(doc, &self.score);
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
        let to = goto.and_then(|(row, how)| {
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
        let marks = self.event_marks(track, table);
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
            let (pressed, held, at) = ui.input(|i| {
                let p = &i.pointer;
                (p.primary_pressed(), i.modifiers, p.interact_pos())
            });
            if let Some(at) = at {
                if pressed && touch.is_pointer_button_down_on() {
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
                        let words = self.event_text((track, table), own, field, &bars);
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
                    let id = ui.id().with("value");
                    let fresh = std::mem::take(&mut t.fresh);
                    let field = typed_field(ui, id, place, &mut t.text, ink, true, fresh);
                    t.wrong &= !field.changed();
                }
            }
        });
        drop(marks);
        let list = &mut self.event_list;
        list.offset = out.state.offset.y;
        (list.typing, list.place, list.goto) = (typing, place, None);
        list.played = now.filter(|_| playing);
        if !ui.input(|i| i.pointer.primary_down()) {
            list.dragging = false;
        }
        did
    }
    fn event_dialog(&mut self, ctx: &egui::Context, track: usize) {
        let Some(mut dialog) = self.event_list.dialog.take() else {
            return;
        };
        let mut done = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("event list dialog".into()).show(ctx, |ui| {
            match &mut dialog {
                Dialog::Go(units, words, error) => {
                    ui.set_width(230.);
                    ui.heading("Go To");
                    let before = *units;
                    let now = Units::ALL.iter().find(|u| u.0 == before);
                    egui::ComboBox::from_label("Time Scale")
                        .selected_text(now.map_or("", |u| u.1))
                        .show_ui(ui, |ui| {
                            for (value, name) in Units::ALL {
                                ui.selectable_value(units, value, name);
                            }
                        });
                    if before != *units {
                        *words = self.place_again(words, before, *units);
                    }
                    ui.horizontal(|ui| {
                        ui.label("Location");
                        let field = egui::TextEdit::singleline(words).desired_width(120.);
                        let field = ui.add(field);
                        if ui.memory(|m| m.focused().is_none()) && !done {
                            field.request_focus();
                        }
                    });
                    if !error.is_empty() {
                        ui.colored_label(RED, error.as_str());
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
                Dialog::Go(units, words, error) => match self.go_to_event(track, *units, words) {
                    Ok(()) => return,
                    Err(e) => *error = e.to_string(),
                },
                Dialog::Filter(filter) => {
                    self.event_list.filter = filter.clone();
                    return self.scroll_to_events(track);
                }
            }
        }
        self.event_list.dialog = Some(dialog);
    }
    /// The same place on another time scale, or the insertion point.
    fn place_again(&self, words: &str, from: Units, to: Units) -> String {
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let frame = rulers::read(from, words, &bars).unwrap_or(self.cursor);
        rulers::show(to, frame, &bars)
    }
}
/// A field over the list. All of a fresh one is selected.
fn typed_field(
    ui: &mut egui::Ui,
    id: egui::Id,
    place: Rect,
    words: &mut String,
    ink: C,
    own: bool,
    fresh: bool,
) -> egui::Response {
    use egui::text::{CCursor, CCursorRange};
    if fresh {
        let mut state = egui::text_edit::TextEditState::default();
        let end = CCursor::new(words.chars().count());
        let all = CCursorRange::two(CCursor::new(0), end);
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
    }
    ui.painter().rect_filled(place, 0., WELL);
    let edit = egui::TextEdit::singleline(words)
        .id(id)
        .frame(false)
        .margin(egui::Margin::symmetric(4, 0))
        .font(FontId::proportional(11.))
        .text_color(ink);
    let edit = ui.put(place, edit);
    if own && !edit.has_focus() {
        edit.request_focus();
    }
    edit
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
