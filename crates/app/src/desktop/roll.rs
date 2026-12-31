//! Notes on a keyboard grid: where they are drawn and what the mouse does to
//! them. The MIDI Editor and the instrument tracks of the Edit window share it.
use super::*;
use brotools_engine::{
    NoteChange,
    midi::{Event, MidiTrack, Note, NoteEdit, Score},
};
use egui::Pos2;
use rulers::Bars;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// A note by its track and the event it begins with.
pub(super) type Id = (usize, usize);
pub(super) type Edits = Vec<(usize, NoteChange)>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Kit {
    #[default]
    Smart,
    Zoom,
    Trim,
    Select,
    Grab,
    Pencil,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Shape {
    #[default]
    Free,
    Line,
    Triangle,
    Square,
    Random,
}
impl Shape {
    pub const ALL: [(Self, &str); 5] = [
        (Self::Free, "Free Hand"),
        (Self::Line, "Line"),
        (Self::Triangle, "Triangle"),
        (Self::Square, "Square"),
        (Self::Random, "Random"),
    ];
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|s| s.0 == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()].0
    }
    /// The value at a tick of a stroke between two points. Patterns change
    /// with every grid step.
    /// The edges are where a pattern turns, from the first tick of the stroke
    /// to the first line behind it.
    pub fn value(self, from: (u64, f32), to: (u64, f32), edges: &[u64], tick: u64) -> f32 {
        let (first, last) = if from.0 <= to.0 {
            (from, to)
        } else {
            (to, from)
        };
        let along = tick.saturating_sub(first.0);
        // The part of the pattern around the tick, and how far into it.
        let part = edges.partition_point(|e| *e <= tick).saturating_sub(1);
        let start = edges.get(part).copied().unwrap_or(first.0);
        let end = edges.get(part + 1).copied().unwrap_or(u64::MAX);
        let (low, high) = (from.1, to.1);
        match self {
            Self::Free | Self::Line => {
                let whole = (last.0 - first.0).max(1) as f32;
                first.1 + (last.1 - first.1) * (along as f32 / whole).min(1.)
            }
            Self::Triangle => {
                let into = (tick.saturating_sub(start)) as f32 / (end - start).max(1) as f32;
                let up = part.is_multiple_of(2);
                low + (high - low) * if up { into } else { 1. - into }
            }
            Self::Square if part.is_multiple_of(2) => low,
            Self::Square => high,
            Self::Random => low + (high - low) * noise(start),
        }
    }
}
/// Most parts of a pattern in one stroke. In 64ths it can go on for hours.
const MOST_EDGES: usize = 1 << 21;
/// The same number for the same place, so that a stroke keeps its shape
/// while it is drawn.
fn noise(n: u64) -> f32 {
    let mut n = n.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5851_f42d_4c95_7f2d;
    n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((n ^ (n >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// A note value: a bar, or a part of a whole note.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Value {
    /// Zero is a bar.
    pub part: u8,
    pub dotted: bool,
    pub triplet: bool,
}
impl Value {
    pub const PARTS: [(u8, &str); 7] = [
        (0, "1 bar"),
        (2, "1/2 note"),
        (4, "1/4 note"),
        (8, "1/8 note"),
        (16, "1/16 note"),
        (32, "1/32 note"),
        (64, "1/64 note"),
    ];
    pub const fn new(part: u8) -> Self {
        Self {
            part,
            dotted: false,
            triplet: false,
        }
    }
    pub fn name(self) -> String {
        let name = Self::PARTS.iter().find(|p| p.0 == self.part);
        let name = name.map_or("", |p| p.1);
        match (self.dotted, self.triplet) {
            (true, _) => format!("{name}."),
            (_, true) => format!("{name} T"),
            _ => name.into(),
        }
    }
    /// Its symbol, to go with its name.
    pub fn art(self) -> Option<&'static str> {
        icons::note_beside(self.part.into(), self.dotted, self.triplet)
    }
    /// The next longer or shorter value.
    pub fn step(self, longer: bool) -> Self {
        let at = Self::PARTS.iter().position(|p| p.0 == self.part);
        let at = at.unwrap_or(2);
        let to = if longer {
            at.saturating_sub(1)
        } else {
            (at + 1).min(Self::PARTS.len() - 1)
        };
        Self {
            part: Self::PARTS[to].0,
            ..self
        }
    }
    /// As a fraction of ticks, so that no rounding adds up.
    fn size(self, ppq: u64, bar: &Range<u64>) -> (u128, u128) {
        let (mut n, mut d) = match self.part {
            0 => (u128::from(bar.end - bar.start), 1),
            part => (u128::from(ppq) * 4, u128::from(part)),
        };
        if self.dotted {
            (n, d) = (n * 3, d * 2);
        }
        if self.triplet {
            (n, d) = (n * 2, d * 3);
        }
        (n.max(1), d)
    }
    /// Whole ticks, at least one.
    pub fn ticks(self, bars: &Bars, at: u64) -> u64 {
        let (n, d) = self.size(bars.ppq(), &bars.measure(at));
        u64::try_from((n + d / 2) / d).unwrap_or(u64::MAX).max(1)
    }
    /// Where the grid divides a stroke: its first tick, every line inside and
    /// the next one behind it, so that a part never changes as it grows. None if
    /// there are more than anybody draws, as when the view has jumped far away.
    pub fn edges(self, stroke: &std::ops::RangeInclusive<u64>, bars: &Bars) -> Option<Vec<u64>> {
        let mut out = vec![*stroke.start()];
        let mut bar = bars.measure(*stroke.start());
        let (n, d) = self.size(bars.ppq(), &bar);
        let long = u128::from(stroke.end().saturating_sub(*stroke.start()));
        if self.part != 0 && long * d / n > MOST_EDGES as u128 {
            return None;
        }
        loop {
            let (n, d) = self.size(bars.ppq(), &bar);
            let along = u128::from(stroke.start().saturating_sub(bar.start));
            for count in along * d / n.. {
                let line = u64::try_from((count * n + d / 2) / d).unwrap_or(u64::MAX);
                let line = bar.start.saturating_add(line);
                let line = line.min(bar.end);
                if out.last().is_none_or(|last| line > *last) {
                    out.push(line);
                    if line > *stroke.end() {
                        return Some(out);
                    }
                    if out.len() > MOST_EDGES {
                        return None;
                    }
                }
                if line == bar.end {
                    break;
                }
            }
            let next = bars.measure(bar.end);
            // Bars that are too far away to be told apart do not go on.
            if next.start <= bar.start {
                return Some(out);
            }
            bar = next;
        }
    }
    /// The nearest line of the grid, which begins again with every bar.
    pub fn snap(self, tick: u64, bars: &Bars) -> u64 {
        let bar = bars.measure(tick);
        let (n, d) = self.size(bars.ppq(), &bar);
        let along = u128::from(tick.saturating_sub(bar.start));
        let count = (along * d + n / 2) / n;
        let line = |count: u128| {
            let line = u64::try_from((count * n + d / 2) / d).unwrap_or(u64::MAX);
            bar.start.saturating_add(line).min(bar.end)
        };
        let line = match line(count) {
            // There is none that late, so the one ahead of it counts.
            late if late > Bars::LAST && tick <= Bars::LAST => line(count.saturating_sub(1)),
            line => line,
        };
        // The last bar there is has none behind it.
        let next = bar.end.checked_sub(tick).filter(|_| bar.end <= Bars::LAST);
        match next.is_some_and(|away| away <= line.abs_diff(tick)) {
            true => bar.end,
            false => line,
        }
    }
    /// Lines in view that lie at least `least` ticks apart, first to last.
    pub fn lines(self, view: Range<u64>, least: u64, bars: &Bars) -> Vec<u64> {
        let mut out = Vec::new();
        let mut bar = bars.measure(view.start);
        while bar.start <= view.end && out.len() < 4096 {
            let (n, d) = self.size(bars.ppq(), &bar);
            let mut every = 1u128;
            while n * every < u128::from(least) * d {
                every *= 2;
            }
            for count in 0.. {
                let line = u64::try_from((count * every * n + d / 2) / d).unwrap_or(u64::MAX);
                let line = bar.start.saturating_add(line);
                if line >= bar.end || line > view.end || out.len() >= 4096 {
                    break;
                }
                if line >= view.start {
                    out.push(line);
                }
            }
            // Very long views skip the bars nobody could tell apart.
            let next = bars.measure(bar.end.max(bar.start.saturating_add(least)));
            if next.start <= bar.start {
                break;
            }
            bar = next;
        }
        out
    }
}

/// The keys in view, highest first.
pub(super) struct Rows {
    pub keys: Vec<u8>,
    pub high: f32,
    /// Where the first one begins.
    pub top: f32,
    /// A staff in place of the rows.
    pub staff: Option<Box<score_editor::Ruled>>,
}
impl Rows {
    pub fn y(&self, key: u8) -> Option<f32> {
        let n = self.keys.partition_point(|k| *k > key);
        let there = self.keys.get(n) == Some(&key);
        there.then_some(self.top + n as f32 * self.high)
    }
    fn row(&self, y: f32) -> usize {
        let n = ((y - self.top) / self.high).max(0.) as usize;
        n.min(self.keys.len().saturating_sub(1))
    }
    pub fn key(&self, y: f32) -> u8 {
        self.keys.get(self.row(y)).copied().unwrap_or(60)
    }
    /// The key this many rows further up.
    fn above(&self, key: u8, up: i64) -> Option<u8> {
        let n = self.keys.iter().position(|k| *k == key)? as i64 - up;
        self.keys.get(usize::try_from(n).ok()?).copied()
    }
}
pub(super) fn black(key: u8) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}
/// The name of a key, middle C being C3.
pub(super) fn key_name(key: u8, flats: bool) -> String {
    const SHARP: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    const FLAT: [&str; 12] = [
        "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
    ];
    let names = if flats { FLAT } else { SHARP };
    format!(
        "{}{}",
        names[usize::from(key % 12)],
        i16::from(key / 12) - 2
    )
}

/// Everything a pane needs to know to place notes and to read the mouse.
pub(super) struct Pane<'a> {
    pub doc: &'a Session,
    pub score: &'a Score,
    pub bars: &'a Bars<'a>,
    pub area: Rect,
    pub rows: &'a Rows,
    pub x: &'a dyn Fn(u64) -> f32,
    pub tick: &'a dyn Fn(f32) -> u64,
    pub tracks: &'a [usize],
    /// New notes go to these.
    pub pencil: &'a [usize],
    pub kit: Kit,
    pub shape: Shape,
    /// The nearest place the edit mode allows, when it asks for one.
    pub snap: Option<&'a dyn Fn(u64) -> u64>,
    /// Where notes may begin, if not anywhere.
    pub room: Option<Range<u64>>,
    /// The first line of the grid behind a place, whatever the mode.
    pub line: &'a dyn Fn(u64) -> u64,
    pub length: Value,
    pub velocity: u8,
}
/// The longest row of notes one stroke may write.
pub(super) const ROW: usize = 1 << 16;
impl Pane<'_> {
    fn events(&self, track: usize) -> &[Event] {
        events(self.doc, track)
    }
    pub fn edit(&self, (track, on): Id) -> Option<NoteEdit> {
        read(self.doc, self.score, (track, on))
    }
    /// Notes whose end is missing reach the end of their track.
    fn place(&self, track: usize, n: &Note) -> Option<Rect> {
        if let Some(staff) = &self.rows.staff {
            return staff.head((track, n.on));
        }
        let events = self.events(track);
        let end = n.off.or(events.len().checked_sub(1))?;
        let from = (self.x)(events.get(n.on)?.tick);
        let to = (self.x)(events.get(end)?.tick);
        self.rect(n.key, from, to)
    }
    fn rect(&self, key: u8, from: f32, to: f32) -> Option<Rect> {
        let y = self.rows.y(key)?;
        let least = if self.rows.high < 4. { 1. } else { 0. };
        Some(Rect::from_min_max(
            pos2(from, y),
            pos2(to.max(from + 3.), y + (self.rows.high - 1. + least).max(1.)),
        ))
    }
    /// The key at a height, for a note that begins at this tick.
    pub fn key(&self, y: f32, tick: u64) -> u8 {
        match &self.rows.staff {
            Some(staff) => staff.key(y, tick),
            None => self.rows.key(y),
        }
    }
    /// How many rows or steps it is up from one height to another.
    fn risen(&self, from: Pos2, to: Pos2) -> i64 {
        if let Some(staff) = &self.rows.staff {
            let [from, to] = [from, to].map(|p| staff.at(p.y, (self.tick)(p.x)));
            return i64::from(to - from);
        }
        self.rows.row(from.y) as i64 - self.rows.row(to.y) as i64
    }
    fn above(&self, track: usize, note: &NoteEdit, to: u64, up: i64) -> Option<u8> {
        match &self.rows.staff {
            Some(staff) => staff.moved(track, (note.key, note.tick), to, up),
            None => self.rows.above(note.key, up),
        }
    }
    /// The nearest place that the edit mode allows between these two, if there is one.
    fn between(&self, at: u64, free: bool, (first, last): (u64, u64)) -> Option<u64> {
        let fits = |t: &u64| (first..=last).contains(t);
        let near = self.near(at.max(first).min(last), free);
        let back = |n: u32| match near > last {
            true => last.checked_sub(1 << n),
            false => first.checked_add(1 << n),
        };
        let more = (0..63).filter_map(back).map(|t| self.near(t, free));
        std::iter::once(near).chain(more).find(fits)
    }
    /// Where a note begins that is drawn from here.
    fn onset(&self, x: f32, free: bool) -> u64 {
        let start = (self.tick)(x);
        match &self.room {
            Some(room) => {
                let ends = (room.start, room.end - 1);
                self.between(start, free, ends).unwrap_or(room.start)
            }
            None => self.near(start, free),
        }
    }
    fn ghost(&self, track: usize, e: &NoteEdit) -> Option<Rect> {
        if let Some(staff) = &self.rows.staff {
            return staff.ghost(track, e.key, e.tick, (self.x)(e.tick));
        }
        let end = e.tick.saturating_add(e.length);
        self.rect(e.key, (self.x)(e.tick), (self.x)(end))
    }
    /// The note under a point, the last one drawn first.
    pub fn hit(&self, at: Pos2) -> Option<(Id, Rect)> {
        if !self.area.contains(at) {
            return None;
        }
        self.tracks.iter().rev().find_map(|&t| {
            let notes = self.score.notes.get(t)?.iter().rev();
            notes
                .filter_map(|n| Some(((t, n.on), self.place(t, n)?)))
                .find(|(_, r)| r.contains(at))
        })
    }
    fn within(&self, found: impl Fn(Rect, u64) -> bool) -> BTreeSet<Id> {
        let mut out = BTreeSet::new();
        for &t in self.tracks {
            for n in self.score.notes.get(t).into_iter().flatten() {
                let tick = self.events(t)[n.on].tick;
                if self.place(t, n).is_some_and(|r| found(r, tick)) {
                    out.insert((t, n.on));
                }
            }
        }
        out
    }
    /// Notes that begin in a range.
    fn begun(&self, range: &Range<u64>) -> BTreeSet<Id> {
        self.within(|_, tick| range.contains(&tick))
    }
    fn aim(&self, at: Pos2, m: egui::Modifiers) -> (Aim, Option<Id>) {
        let hit = self.hit(at);
        let id = hit.map(|h| h.0);
        // Only a Mac tells Control and Command apart.
        let start = m.ctrl && !m.command;
        let kit = match self.kit {
            Kit::Smart if start => Kit::Pencil,
            kit => kit,
        };
        // On a staff a note is as wide as its head, however long it is.
        let staff = self.rows.staff.is_some();
        let edge = |r: Rect| {
            if staff {
                return None;
            }
            let near = (r.width() / 3.).min(6.);
            let (left, right) = (at.x < r.left() + near, at.x > r.right() - near);
            (left || right).then_some(right)
        };
        let aim = match (kit, hit) {
            (Kit::Zoom, _) => Aim::Zoom,
            (Kit::Select, _) if m.alt || staff => Aim::Notes,
            (Kit::Select, _) => Aim::Span,
            (Kit::Trim, Some((_, r))) => Aim::Trim(staff || at.x > r.center().x),
            (Kit::Trim, None) => Aim::Nothing,
            (Kit::Pencil, Some(_)) if m.alt => Aim::Erase,
            (Kit::Smart | Kit::Grab, Some(_)) if m.command => Aim::Velocity,
            (Kit::Smart | Kit::Pencil, Some((_, r))) => edge(r).map_or(Aim::Move(m.alt), Aim::Trim),
            (Kit::Grab, Some(_)) => Aim::Move(m.alt),
            (Kit::Pencil, None) => Aim::Draw,
            (Kit::Smart, None) if m.alt && at.y < self.area.center().y => Aim::Span,
            (Kit::Smart, None) if m.alt => Aim::Notes,
            (Kit::Smart | Kit::Grab, None) => Aim::Marquee,
        };
        (aim, id)
    }
    fn near(&self, tick: u64, free: bool) -> u64 {
        match self.snap {
            Some(snap) if !free => snap(tick),
            _ => tick,
        }
    }
    /// What an unfinished drag would write.
    fn proposal(
        &self,
        drag: &Drag,
        chosen: &BTreeSet<Id>,
        to: Pos2,
        m: egui::Modifiers,
        shown: bool,
    ) -> Edits {
        // The key that starts a velocity drag cannot also let go of the grid.
        let free = m.command;
        let (from_tick, now) = ((self.tick)(drag.from.x), (self.tick)(to.x));
        let raw = now as i64 - from_tick as i64;
        let notes: Vec<(Id, NoteEdit)> = chosen
            .iter()
            .filter_map(|id| Some((*id, self.edit(*id)?)))
            .collect();
        let held = drag.held.and_then(|id| self.edit(id));
        let mut out = Vec::new();
        match drag.aim {
            Aim::Move(copy) => {
                let Some(held) = held else { return out };
                let across = (to.x - drag.from.x).abs() >= (to.y - drag.from.y).abs();
                let (sideways, upright) = match m.shift {
                    true => (across, !across),
                    false => (true, true),
                };
                let first = notes.iter().map(|n| n.1.tick).min().unwrap_or(0);
                let mut by = 0;
                if sideways && (to.x - drag.from.x).abs() >= 3. {
                    let at = held.tick.saturating_add_signed(raw);
                    by = self.near(at, free) as i64 - held.tick as i64;
                    by = by.max(-(first as i64));
                    if let Some(room) = &self.room {
                        // All of them stay in it that are there now.
                        let there = notes.iter().map(|n| n.1.tick);
                        let there = there.filter(|t| room.contains(t));
                        let (low, high) =
                            there.fold((held.tick, held.tick), |(a, b), t| (a.min(t), b.max(t)));
                        let ends = (
                            // Nor does any other go ahead of the session.
                            held.tick - low.saturating_sub(room.start).min(first),
                            held.tick
                                .saturating_add((room.end - 1).saturating_sub(high)),
                        );
                        let to = self.between(at, free, ends);
                        by = to.map_or(0, |to| to as i64 - held.tick as i64);
                    }
                }
                let moved = |note: &NoteEdit| note.tick.saturating_add_signed(by);
                let mut up = 0;
                if upright {
                    up = self.risen(drag.from, to);
                    // A chord stops together at the last key.
                    let ends = |up| {
                        let mut all = notes.iter();
                        all.any(|((t, _), n)| self.above(*t, n, moved(n), up).is_none())
                    };
                    while up != 0 && ends(up) {
                        up -= up.signum();
                    }
                }
                if (by, up) == (0, 0) {
                    return out;
                }
                for ((track, on), note) in notes {
                    let new = NoteEdit {
                        tick: moved(&note),
                        key: self
                            .above(track, &note, moved(&note), up)
                            .unwrap_or(note.key),
                        ..note
                    };
                    out.push((track, ((!copy).then_some(on), Some(new))));
                }
            }
            Aim::Trim(end) => {
                let Some(held) = held else { return out };
                let edge = held.tick + if end { held.length } else { 0 };
                let by = self.near(edge.saturating_add_signed(raw), free) as i64 - edge as i64;
                for ((track, on), note) in notes {
                    out.push((track, (Some(on), Some(trimmed(note, end, by)))));
                }
            }
            Aim::Velocity => {
                let by = (drag.from.y - to.y).round() as i32;
                for ((track, on), note) in notes {
                    out.push((track, (Some(on), Some(louder(note, by)))));
                }
            }
            Aim::Draw => {
                for &track in self.pencil {
                    // One more than a stroke may write tells that it is too long.
                    let room = (ROW + 1).saturating_sub(out.len());
                    if room == 0 {
                        break;
                    }
                    let drawn = self.drawn(track, (drag.from, to), free, shown, room);
                    out.extend(drawn.into_iter().map(|n| (track, (None, Some(n)))));
                }
            }
            _ => {}
        }
        out.retain(|(track, (on, new))| on.is_none_or(|on| self.edit((*track, on)) != *new));
        out
    }
    /// One note, or a row of them, from a stroke of the pencil. A row that is
    /// only shown leaves out what would share a pixel. Never more than `room`.
    fn drawn(
        &self,
        track: usize,
        (from, to): (Pos2, Pos2),
        free: bool,
        shown: bool,
        room: usize,
    ) -> Vec<NoteEdit> {
        let start = self.onset(from.x, free);
        let snapped = self.snap.is_some() && !free;
        let length = self.length.ticks(self.bars, start);
        let mut note = NoteEdit {
            channel: voice(self.doc, self.score, track),
            key: self.key(from.y, start),
            velocity: self.velocity,
            tick: start,
            length,
        };
        let now = (self.tick)(to.x);
        if self.shape == Shape::Free {
            note.key = self.key(to.y, start);
            if (to.x - from.x).abs() >= 4. {
                let least = match snapped {
                    true => (self.line)(start) - start,
                    false => 1,
                };
                note.length = self.near(now, free).saturating_sub(start).max(least);
            }
            return vec![note];
        }
        let mut out = Vec::new();
        let mut tick = start;
        while (tick <= now || out.is_empty()) && out.len() < room {
            let n = out.len() as u64;
            // Up and down again in eight steps, or one after the other.
            let loud = match self.shape {
                Shape::Triangle => 1. - ((n % 8) as f32 - 4.).abs() / 4.,
                Shape::Square => (n % 2) as f32,
                Shape::Random => noise(start / self.bars.ppq() + n),
                _ => 0.,
            };
            let louder = 127. - f32::from(self.velocity);
            let mut next = (self.line)(tick);
            if n == 0 && !snapped {
                // A stroke that begins right ahead of a line leaves it out.
                let then = (self.line)(next);
                if then - next > (next - tick).saturating_mul(2) {
                    next = then;
                }
            }
            if shown {
                next = next.max((self.tick)((self.x)(tick) + 1.));
            }
            out.push(NoteEdit {
                tick,
                velocity: self.velocity + (loud * louder).round() as u8,
                length: length.min(next - tick),
                ..note
            });
            tick = next;
        }
        out
    }
    /// `tint` colours a note by its track and velocity.
    pub fn paint(
        &self,
        p: &egui::Painter,
        hand: &Hand,
        tint: &dyn Fn(usize, u8) -> C,
        label: &dyn Fn(u8, u8) -> String,
    ) {
        for &t in self.tracks {
            for n in self.score.notes.get(t).into_iter().flatten() {
                let Some(r) = self.place(t, n).filter(|r| r.intersects(self.area)) else {
                    continue;
                };
                let color = tint(t, n.velocity);
                let on = hand.chosen.contains(&(t, n.on));
                let (face, rim) = match on {
                    true => (C::from_gray(16), C::WHITE),
                    false => (color, color.gamma_multiply(0.45).to_opaque()),
                };
                p.rect_filled(r, 1., face);
                if on {
                    p.rect_filled(r.shrink2(vec2(2., 1.5)), 1., color);
                }
                if self.rows.high >= 5. {
                    let rim = Stroke::new(1_f32, rim);
                    p.rect_stroke(r, 1., rim, egui::StrokeKind::Inside);
                }
                let words = label(n.key, n.velocity);
                if !words.is_empty() && self.rows.high >= 9. && r.width() > 18. {
                    let dark = color.r() as u32 + color.g() as u32 * 2 + color.b() as u32 > 480;
                    p.with_clip_rect(r.intersect(p.clip_rect())).text(
                        r.left_center() + vec2(3., 0.),
                        Align2::LEFT_CENTER,
                        words,
                        FontId::proportional((self.rows.high - 3.).min(10.)),
                        if dark { C::BLACK } else { C::WHITE },
                    );
                }
            }
        }
    }
}
pub(super) fn trimmed(note: NoteEdit, end: bool, by: i64) -> NoteEdit {
    if end {
        let length = note.length.saturating_add_signed(by).max(1);
        return NoteEdit { length, ..note };
    }
    let last = note.tick + note.length;
    let tick = note.tick.saturating_add_signed(by);
    // A note without length stays one, which the engine refuses in words.
    let tick = tick.min(last.saturating_sub(1).max(note.tick));
    NoteEdit {
        tick,
        length: last - tick,
        ..note
    }
}
pub(super) fn louder(note: NoteEdit, by: i32) -> NoteEdit {
    let velocity = (i32::from(note.velocity) + by).clamp(1, 127) as u8;
    NoteEdit { velocity, ..note }
}
pub(super) fn events(doc: &Session, track: usize) -> &[Event] {
    let midi = doc.tracks.get(track).and_then(|t| t.midi.as_ref());
    midi.map_or(&[], |m| &m.events)
}
/// Notes of these tracks that begin in a range.
pub(super) fn begun(
    doc: &Session,
    score: &Score,
    tracks: &[usize],
    range: &Range<u64>,
) -> BTreeSet<Id> {
    let mut all = BTreeSet::new();
    for &t in tracks {
        let events = events(doc, t);
        let notes = score.notes.get(t).into_iter().flatten();
        let inside = notes.filter(|n| range.contains(&events[n.on].tick));
        all.extend(inside.map(|n| (t, n.on)));
    }
    all
}
/// A note as it can be written back. Notes without an end cannot be.
pub(super) fn read(doc: &Session, score: &Score, (track, on): Id) -> Option<NoteEdit> {
    let notes = score.notes.get(track)?;
    let n = &notes[notes.binary_search_by_key(&on, |n| n.on).ok()?];
    let events = events(doc, track);
    let tick = events.get(n.on)?.tick;
    Some(NoteEdit {
        channel: n.channel,
        key: n.key,
        velocity: n.velocity,
        tick,
        length: events.get(n.off?)?.tick - tick,
    })
}
/// The channel a track mostly speaks on.
pub(super) fn voice(doc: &Session, score: &Score, track: usize) -> u8 {
    let first = score.notes.get(track).and_then(|n| n.first());
    first.map(|n| n.channel).unwrap_or_else(|| {
        let midi = doc.tracks.get(track).and_then(|t| t.midi.as_ref());
        let all = midi.map(|m| m.controllers()).unwrap_or_default();
        all.first().map_or(0, |c| c.1)
    })
}

/// What the tool does at a place.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Aim {
    /// Whether the notes stay and copies move.
    Move(bool),
    /// Whether it is the end that moves.
    Trim(bool),
    Velocity,
    Erase,
    Draw,
    Marquee,
    /// Time with everything in it.
    Span,
    /// Time with notes only.
    Notes,
    Zoom,
    Nothing,
}
impl Aim {
    fn cursor(self) -> egui::CursorIcon {
        use egui::CursorIcon as I;
        match self {
            Self::Move(false) => I::Grab,
            Self::Move(true) => I::Copy,
            Self::Trim(true) => I::ResizeWest,
            Self::Trim(false) => I::ResizeEast,
            Self::Velocity => I::ResizeVertical,
            Self::Erase => I::NotAllowed,
            Self::Draw | Self::Marquee => I::Crosshair,
            Self::Span | Self::Notes => I::Text,
            Self::Zoom => I::ZoomIn,
            Self::Nothing => I::Default,
        }
    }
}
#[derive(Clone, Debug)]
struct Drag {
    aim: Aim,
    from: Pos2,
    held: Option<Id>,
    /// Chosen before the drag began, when it adds to that.
    before: BTreeSet<Id>,
    /// The time chosen before, or the time those notes begin in.
    since: Option<Range<u64>>,
}

/// What the mouse asked for.
#[derive(Debug)]
pub(super) enum Did {
    Edit(Edits),
    /// Write notes that are copies of these.
    Copy(Vec<(Id, NoteEdit)>),
    /// Notes of the pencil. Nothing of the stroke is chosen until they are there.
    Draw(Edits),
    Seek(u64),
    Sound(usize, u8, u8),
    /// Hear what the pencil is about to draw. Nothing is chosen yet.
    Preview(usize, u8, u8),
    /// Zoom in, or out, around this moment.
    Magnify(u64, bool),
    /// Fill the pane with this part.
    Frame(Range<u64>, Range<f32>),
    /// A note without an end was taken hold of.
    Endless,
    /// A stroke of the pencil would write more notes than one may.
    Crowd,
    /// The grabber took a note, or an end of it, while the mode asks for a place.
    Spot(Id, Option<bool>),
}

/// The notes and time chosen in one pane, and the drag in progress there.
#[derive(Clone, Default)]
pub(super) struct Hand {
    /// Grows whenever something else may be chosen.
    pub turn: u64,
    pub chosen: BTreeSet<Id>,
    /// Chosen time takes the controllers along.
    pub span: Option<Range<u64>>,
    /// The tracks chosen time was laid down on, or none for all in view.
    pub scope: Option<BTreeSet<usize>>,
    seen: BTreeMap<usize, Arc<Vec<Event>>>,
    drag: Option<Drag>,
    /// The key last sounded by a drag.
    rang: Option<u8>,
}
impl Hand {
    /// Forget what was chosen on tracks that changed by any other way.
    pub fn watch(&mut self, doc: &Session) {
        let seen = &self.seen;
        let count = self.chosen.len();
        self.chosen.retain(|(t, _)| {
            let now = doc.tracks.get(*t).and_then(|t| t.midi.as_ref());
            let old = seen.get(t);
            now.zip(old).is_some_and(|(n, o)| Arc::ptr_eq(&n.events, o))
        });
        if self.chosen.len() != count {
            self.drag = None;
        }
    }
    /// The notes chosen now, or that chosen time covers, that have an end.
    pub fn current(&self, doc: &Session, score: &Score, tracks: &[usize]) -> BTreeSet<Id> {
        let mut all = match &self.span {
            Some(span) => begun(doc, score, &self.covered(tracks), span),
            None => self.chosen.clone(),
        };
        let same = |t: usize| {
            let now = doc.tracks.get(t).and_then(|t| t.midi.as_ref());
            let old = self.seen.get(&t);
            now.zip(old).is_some_and(|(n, o)| Arc::ptr_eq(&n.events, o))
        };
        all.retain(|id| (self.span.is_some() || same(id.0)) && read(doc, score, *id).is_some());
        all
    }
    pub fn choose(&mut self, doc: &Session, chosen: BTreeSet<Id>) {
        self.turn += 1;
        self.hold(doc, chosen);
    }
    /// Choose notes that an operation changed. Chosen time goes on only if it
    /// still stands for them and no others.
    pub fn keep(&mut self, doc: &Session, score: &Score, tracks: &[usize], notes: BTreeSet<Id>) {
        let covers = |s| begun(doc, score, &self.covered(tracks), s) == notes;
        if !self.span.as_ref().is_some_and(covers) {
            (self.span, self.scope) = (None, None);
        }
        self.choose(doc, notes);
    }
    fn hold(&mut self, doc: &Session, chosen: BTreeSet<Id>) {
        self.seen.clear();
        for (t, _) in &chosen {
            if let Some(m) = doc.tracks.get(*t).and_then(|t| t.midi.as_ref()) {
                self.seen.entry(*t).or_insert_with(|| m.events.clone());
            }
        }
        self.chosen = chosen;
    }
    /// The same without a drag in progress.
    pub fn at_rest(&self) -> Self {
        Self {
            drag: None,
            rang: None,
            ..self.clone()
        }
    }
    /// Choose what was chosen in an earlier state of the session, which has
    /// come back. A note is known by its event, so on a track that has other
    /// events by now it would be another note.
    pub fn again(&mut self, was: &Self, doc: &Session, shown: impl Fn(usize) -> bool) {
        let turn = self.turn + 1;
        *self = Self {
            turn,
            span: was.span.clone(),
            scope: was.scope.clone(),
            ..Self::default()
        };
        let same = |t: &usize| {
            let now = doc.tracks.get(*t).and_then(|t| t.midi.as_ref());
            let same = |(n, o): (&MidiTrack, _)| Arc::ptr_eq(&n.events, o) || n.events == *o;
            shown(*t) && now.zip(was.seen.get(t)).is_some_and(same)
        };
        let tracks: BTreeSet<usize> = was.seen.keys().copied().filter(same).collect();
        let there = |(t, _): &&Id| tracks.contains(t);
        self.hold(doc, was.chosen.iter().filter(there).copied().collect());
    }
    /// Let go of chosen time on tracks that are not in view. `all` are those
    /// that it can cover.
    pub fn leave_hidden(&mut self, all: &[usize], seen: impl Fn(usize) -> bool) {
        let covered = self.covered(all);
        let left: BTreeSet<usize> = covered.iter().copied().filter(|t| seen(*t)).collect();
        if left.is_empty() {
            (self.span, self.scope) = (None, None);
        } else if left.len() < covered.len() && self.span.is_some() {
            self.scope = Some(left);
        }
    }
    /// Choose time by hand, which means every track in view.
    pub fn time(&mut self, range: Option<Range<u64>>) {
        self.turn += 1;
        self.span = range.filter(|r| !r.is_empty());
        self.scope = None;
    }
    /// Those of these tracks that chosen time covers.
    pub fn covered(&self, tracks: &[usize]) -> Vec<usize> {
        let scope = self.scope.as_ref().filter(|_| self.span.is_some());
        let inside = |t: &&usize| scope.is_none_or(|s| s.contains(t));
        tracks.iter().filter(inside).copied().collect()
    }
    /// Chosen time as one track sees it.
    pub fn time_on(&self, track: usize) -> Option<&Range<u64>> {
        let span = self.span.as_ref()?;
        (!self.covered(&[track]).is_empty()).then_some(span)
    }
    /// Chosen time stands for every note that begins in it, whatever happened
    /// to those tracks since. Commands never see one without the other. Nobody
    /// chose anything by that, so it is no turn.
    pub fn fill(&mut self, doc: &Session, score: &Score, tracks: &[usize]) {
        let Some(span) = self.span.clone() else {
            return;
        };
        let found = begun(doc, score, &self.covered(tracks), &span);
        if found != self.chosen {
            self.hold(doc, found);
        }
    }
    pub fn let_go(&mut self) {
        *self = Self {
            turn: self.turn + 1,
            ..Self::default()
        };
    }
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }
    /// Whether a stroke of the pencil is under way.
    pub fn drawing(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.aim == Aim::Draw)
    }
    /// Escape gives up a drag. Returns whether there was one.
    pub fn cancel(&mut self) -> bool {
        self.drag.take().is_some()
    }
    /// Whether a press here is about notes and not about the timeline.
    pub fn wants(&self, pane: &Pane, at: Pos2, m: egui::Modifiers) -> bool {
        self.drag.is_some() || !matches!(pane.aim(at, m).0, Aim::Span | Aim::Zoom)
    }
    /// Follow the mouse over one pane and draw what it would do.
    pub fn touch(
        &mut self,
        ui: &egui::Ui,
        press: &egui::Response,
        pane: &Pane,
        spot: bool,
    ) -> Vec<Did> {
        self.watch(pane.doc);
        let mut did = Vec::new();
        // Beyond the last tick there is no place to edit.
        let away = ui.input(|i| {
            i.pointer
                .latest_pos()
                .is_some_and(|p| (pane.tick)(p.x) > Bars::LAST)
        });
        if away && press.contains_pointer() {
            self.drag = None;
            return did;
        }
        let (m, began, origin, now) = ui.input(|i| {
            let p = &i.pointer;
            (
                i.modifiers,
                p.primary_pressed(),
                p.press_origin(),
                p.latest_pos(),
            )
        });
        if let Some(at) = press.hover_pos()
            && self.drag.is_none()
        {
            ui.ctx().set_cursor_icon(pane.aim(at, m).0.cursor());
        }
        if began
            && press.is_pointer_button_down_on()
            && let Some(at) = origin
        {
            self.rang = None;
            match pane.aim(at, m) {
                (Aim::Move(_) | Aim::Trim(_) | Aim::Velocity, Some(id)) => match pane.edit(id) {
                    Some(note) if !m.shift => {
                        self.rang = Some(note.key);
                        did.push(Did::Sound(id.0, note.key, note.velocity));
                    }
                    Some(_) => {}
                    None => did.push(Did::Endless),
                },
                (Aim::Draw, _) => {
                    let key = pane.key(at.y, pane.onset(at.x, m.command));
                    self.rang = Some(key);
                    let first = pane.pencil.iter().take(1);
                    did.extend(first.map(|t| Did::Preview(*t, key, pane.velocity)));
                }
                _ => {}
            }
        }
        if press.drag_started_by(egui::PointerButton::Primary)
            && let Some(from) = origin
        {
            let (aim, held) = pane.aim(from, m);
            let asks = spot && matches!(aim, Aim::Move(_) | Aim::Trim(_));
            let endless = held.is_some_and(|id| pane.edit(id).is_none());
            let moves = matches!(aim, Aim::Move(_) | Aim::Trim(_) | Aim::Velocity);
            if let Some(id) = held.filter(|id| moves && !self.chosen.contains(id)) {
                self.choose(pane.doc, BTreeSet::from([id]));
                self.time(None);
            }
            if !(aim == Aim::Nothing || aim == Aim::Erase || moves && (asks || endless)) {
                let before = match m.shift {
                    true => self.chosen.clone(),
                    false => Default::default(),
                };
                let starts = before
                    .iter()
                    .filter_map(|id| Some(pane.events(id.0).get(id.1)?.tick));
                let first = starts.clone().min();
                let noted = first.zip(starts.max()).map(|(a, b)| a..b + 1);
                let since = self.span.clone().filter(|_| m.shift).or(noted);
                self.drag = Some(Drag {
                    aim,
                    from,
                    held,
                    before,
                    since,
                });
            }
        }
        // What was held as the button came up, and not what is held by now.
        let m = match press.clicked() || press.drag_stopped() {
            true => zooming::clicked_with(ui.ctx()),
            false => m,
        };
        if press.clicked()
            && let Some(at) = press.interact_pointer_pos()
        {
            self.click(pane, at, m, spot, &mut did);
        }
        // egui ends a drag at Escape as if the button had come up. The keys of
        // the window give it up.
        if self.dragging() && tools::escaped(ui.ctx()) {
            return did;
        }
        if let Some(drag) = self.drag.clone() {
            let stopped = press.drag_stopped();
            if !stopped && !press.dragged() {
                // The release was never seen.
                self.drag = None;
                return did;
            }
            if let Some(to) = now {
                self.pull(ui, pane, &drag, to, m, stopped, &mut did);
            }
            if stopped {
                self.drag = None;
            }
        }
        did
    }
    fn click(&mut self, pane: &Pane, at: Pos2, m: egui::Modifiers, spot: bool, did: &mut Vec<Did>) {
        let (aim, id) = pane.aim(at, m);
        match (aim, id) {
            (Aim::Move(_) | Aim::Trim(_) | Aim::Velocity, Some(id)) => {
                let mut chosen = std::mem::take(&mut self.chosen);
                if !m.shift {
                    chosen = BTreeSet::from([id]);
                } else if !chosen.remove(&id) {
                    chosen.insert(id);
                }
                self.choose(pane.doc, chosen);
                self.time(None);
                if spot && !m.shift && pane.edit(id).is_some() {
                    let end = match aim {
                        Aim::Trim(end) => Some(end),
                        _ => None,
                    };
                    did.push(Did::Spot(id, end));
                }
            }
            (Aim::Erase, Some(id)) => match pane.edit(id) {
                Some(_) => did.push(Did::Edit(vec![(id.0, (Some(id.1), None))])),
                None => did.push(Did::Endless),
            },
            (Aim::Draw, _) => {
                let mut edits = Vec::new();
                for &track in pane.pencil {
                    let drawn = pane.drawn(track, (at, at), m.command, false, 1);
                    edits.extend(drawn.into_iter().map(|n| (track, (None, Some(n)))));
                }
                did.push(Did::Draw(edits));
            }
            (Aim::Marquee | Aim::Span | Aim::Notes, _) => {
                self.let_go();
                did.push(Did::Seek(pane.near((pane.tick)(at.x), m.command)));
            }
            (Aim::Zoom, _) => did.push(Did::Magnify((pane.tick)(at.x), !m.alt)),
            _ => {}
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn pull(
        &mut self,
        ui: &egui::Ui,
        pane: &Pane,
        drag: &Drag,
        to: Pos2,
        m: egui::Modifiers,
        stopped: bool,
        did: &mut Vec<Did>,
    ) {
        let p = ui.painter_at(pane.area);
        let inside = to.clamp(pane.area.min, pane.area.max);
        let line = Stroke::new(1_f32, C::WHITE);
        let reach = || {
            let ends = [drag.from.x, inside.x].map(|x| pane.near((pane.tick)(x), m.command));
            ends[0].min(ends[1])..ends[0].max(ends[1])
        };
        match drag.aim {
            Aim::Marquee | Aim::Zoom => {
                let area = Rect::from_two_pos(drag.from, inside);
                p.rect_filled(area, 0., C::from_white_alpha(28));
                p.rect_stroke(area, 0., line, egui::StrokeKind::Inside);
                if drag.aim == Aim::Marquee {
                    let mut found = pane.within(|r, _| r.intersects(area));
                    found.extend(&drag.before);
                    self.choose(pane.doc, found);
                    self.time(None);
                } else if stopped && area.width() >= 4. {
                    let ticks = (pane.tick)(area.left())..(pane.tick)(area.right());
                    did.push(Did::Frame(ticks, area.top()..area.bottom()));
                }
            }
            Aim::Span | Aim::Notes => {
                let mut range = reach();
                if let Some(since) = drag.since.as_ref().filter(|_| drag.aim == Aim::Span) {
                    // Chosen time has no holes, so it grows from what was there.
                    range = range.start.min(since.start)..range.end.max(since.end);
                }
                let mut found = pane.begun(&range);
                if drag.aim == Aim::Notes {
                    found.extend(&drag.before);
                }
                self.choose(pane.doc, found);
                self.time((drag.aim == Aim::Span).then(|| range.clone()));
                if stopped {
                    did.push(Did::Seek(range.start));
                }
            }
            _ => {
                let edits = pane.proposal(drag, &self.chosen, to, m, !stopped);
                if stopped && drag.aim == Aim::Draw && edits.len() > ROW {
                    did.push(Did::Crowd);
                    return;
                }
                let held = drag.held.and_then(|id| {
                    let same = |e: &&(usize, NoteChange)| {
                        e.0 == id.0 && (e.1.0 == Some(id.1) || e.1.0.is_none())
                    };
                    edits.iter().find(same)
                });
                let held = held.or(edits.first());
                if let Some((track, (_, Some(note)))) = held
                    && drag.aim != Aim::Velocity
                    && self.rang != Some(note.key)
                {
                    self.rang = Some(note.key);
                    let (track, key, velocity) = (*track, note.key, note.velocity);
                    did.push(match drag.aim {
                        Aim::Draw => Did::Preview(track, key, velocity),
                        _ => Did::Sound(track, key, velocity),
                    });
                }
                for (track, (_, new)) in &edits {
                    let Some(r) = new.as_ref().and_then(|n| pane.ghost(*track, n)) else {
                        continue;
                    };
                    p.rect_filled(r, 1., C::from_white_alpha(70));
                    p.rect_stroke(r, 1., line, egui::StrokeKind::Inside);
                }
                if let Some((_, (_, Some(note)))) = held {
                    let words = match drag.aim {
                        Aim::Velocity => note.velocity.to_string(),
                        _ => key_name(note.key, false),
                    };
                    let at = to + vec2(12., -12.);
                    let font = FontId::proportional(11.);
                    let galley = p.layout_no_wrap(words, font, C::WHITE);
                    let back = Rect::from_min_size(at, galley.size()).expand(2.);
                    p.rect_filled(back, 2., C::from_black_alpha(200));
                    p.galley(at, galley, C::WHITE);
                }
                if stopped && drag.aim == Aim::Move(true) {
                    let from = self.chosen.iter().filter(|id| pane.edit(**id).is_some());
                    let new = edits.into_iter().filter_map(|e| e.1.1);
                    let all: Vec<_> = from.copied().zip(new).collect();
                    did.extend((!all.is_empty()).then_some(Did::Copy(all)));
                } else if stopped && !edits.is_empty() {
                    did.push(match drag.aim {
                        Aim::Draw => Did::Draw(edits),
                        _ => Did::Edit(edits),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(meter: Option<(u8, u8)>) -> Session {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        let mut doc = studio.doc.take().unwrap();
        let m = doc.tracks[0].midi.as_mut().unwrap();
        if let Some((beats, power)) = meter {
            let event = Event {
                tick: 0,
                status: 0xff,
                meta: Some(0x58),
                data: vec![beats, power, 24, 8],
                was: None,
            };
            Arc::make_mut(&mut m.events).insert(0, event);
        }
        doc
    }
    #[test]
    fn the_grid_begins_again_with_every_bar() {
        let doc = session(Some((3, 2)));
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let half = Value::new(2);
        // Three quarters hold one half note and the rest of the bar.
        for (tick, line) in [
            (0, 0),
            (500, 960),
            (1_250, 1_440),
            (1_900, 1_440),
            (2_300, 2_400),
        ] {
            assert_eq!(half.snap(tick, &bars), line, "{tick}");
        }
        assert_eq!(
            half.lines(0..3_000, 1, &bars),
            [0, 960, 1_440, 2_400, 2_880]
        );
        let third = Value {
            triplet: true,
            ..Value::new(8)
        };
        assert_eq!(third.ticks(&bars, 0), 160);
        assert_eq!(third.snap(300, &bars), 320);
        assert_eq!(Value::new(0).ticks(&bars, 0), 1_440);
        // Far out, the lines thin out and never run away.
        assert!(
            Value::new(64)
                .lines(0..u64::MAX, u64::MAX / 100, &bars)
                .len()
                < 1_000
        );
    }
    /// A bar can be shorter than a tick, and there are more bars than ticks.
    fn short_bars() -> Session {
        let mut doc = session(Some((1, 6)));
        let m = doc.tracks[0].midi.as_mut().unwrap();
        m.ppq = 1;
        let tempo = Event {
            tick: 0,
            status: 0xff,
            meta: Some(0x51),
            data: vec![0, 0, 10],
            was: None,
        };
        Arc::make_mut(&mut m.events).insert(0, tempo);
        doc
    }
    #[test]
    fn the_grid_holds_as_far_as_ticks_go() {
        let doc = short_bars();
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let far = bars.tick(1_000_000_000_000_000_000);
        assert!(far > 1 << 60 && far < u64::MAX);
        for tick in [0, 5, 1 << 53, far, u64::MAX - 1, u64::MAX] {
            let bar = bars.measure(tick);
            assert!(bar.start <= tick && (tick < bar.end || bar.end == u64::MAX));
            for part in [0, 1, 4, 64] {
                let line = Value::new(part).snap(tick, &bars);
                assert!(line.abs_diff(tick) <= 4, "{part} {tick} {line}");
            }
        }
        // Where the last bar is cut off, nothing snaps to its end.
        let doc = session(None);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        for part in [0, 1, 4, 64] {
            for tick in [Bars::LAST, Bars::LAST - 10, Bars::LAST - 1_000] {
                let line = Value::new(part).snap(tick, &bars);
                assert!(line <= Bars::LAST, "{part} {tick}");
            }
        }
    }
    #[test]
    fn a_length_counts_every_bar_that_is_shorter_than_a_tick() {
        let doc = short_bars();
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        // Sixteen bars to a tick, however late.
        assert_eq!(bars.length(0, bars.frame(1_000)), "16000|0|000");
        let from = 1_000_000_000_000_000_000;
        assert_eq!(bars.length(from, from + bars.frame(1_000)), "16000|0|000");
        let on = bars.on(from, [16_000, 0, 0]);
        assert!(on.abs_diff(from + bars.frame(1_000)) <= 1, "{on}");
    }
    /// The view can jump far away while a stroke is drawn.
    #[test]
    fn a_stroke_across_the_whole_timeline_is_refused_at_once() {
        for meter in [None, Some((3, 2)), Some((1, 7))] {
            let doc = session(meter);
            let score = Score::compile(&doc).unwrap();
            let bars = Bars::new(&doc, &score);
            for end in [1 << 40, 1 << 60, u64::MAX] {
                assert_eq!(Value::new(16).edges(&(480..=end), &bars), None, "{end}");
                // The line behind a place is found wherever that is.
                let place = Value::new(16).edges(&(end..=end), &bars).unwrap();
                assert!(place.len() <= 2 && place[0] == end);
            }
            assert!(
                Value::new(16)
                    .lines(u64::MAX - 9_000..u64::MAX, 1, &bars)
                    .len()
                    < 4_097
            );
        }
    }
    #[test]
    fn a_stroke_is_divided_by_the_bars_it_crosses() {
        let doc = session(Some((3, 2)));
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let edges = |v: u8, stroke| Value::new(v).edges(&stroke, &bars).unwrap();
        assert_eq!(edges(0, 0..=3_000), [0, 1_440, 2_880, 4_320]);
        assert_eq!(edges(0, 100..=1_440), [100, 1_440, 2_880]);
        assert_eq!(edges(2, 1_000..=2_900), [1_000, 1_440, 2_400, 2_880, 3_840]);
        assert_eq!(edges(4, 7..=7), [7, 480]);
        assert_eq!(edges(4, 480..=480), [480, 960]);
        // A ramp is the same however far the stroke goes on.
        for end in [720, 960, 1_200] {
            let edges = edges(4, 0..=end);
            let v = Shape::Triangle.value((0, 0.), (end, 100.), &edges, 720);
            assert_eq!(v, 50., "{end}");
        }
        // The finest grid over the widest view keeps every line.
        let long = edges(64, 0..=30 * 1_100_000);
        assert_eq!(long.len(), 1_100_002);
        assert!(long.windows(2).all(|w| w[1] - w[0] == 30));
    }
    #[test]
    fn places_are_written_and_read_in_bars() {
        let doc = session(Some((3, 2)));
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        for tick in [0, 240, 1_439, 1_440, 5_000] {
            assert_eq!(bars.read(&bars.written_tick(tick)), Some(tick));
        }
        assert_eq!(bars.read("2"), Some(1_440));
        assert_eq!(bars.read("0|1|0"), None);
        assert_eq!(bars.read("1|x"), None);
    }
    #[test]
    fn notes_without_length_trim_without_a_crash() {
        let note = |tick, length| NoteEdit {
            channel: 0,
            key: 60,
            velocity: 90,
            tick,
            length,
        };
        for by in [-10, 0, 10] {
            assert_eq!(trimmed(note(0, 0), false, by), note(0, 0));
        }
        assert_eq!(trimmed(note(5, 0), false, -2), note(3, 2));
        assert_eq!(trimmed(note(5, 0), false, 9), note(5, 0));
        assert_eq!(trimmed(note(5, 4), false, 9), note(8, 1));
    }
    #[test]
    fn strokes_have_their_shapes() {
        let edges = [0, 100, 200, 300, 400, 401];
        let value = |s: Shape, t| s.value((0, 20.), (400, 100.), &edges, t);
        assert_eq!(value(Shape::Line, 200), 60.);
        assert_eq!(value(Shape::Triangle, 100), 100.);
        assert_eq!(value(Shape::Triangle, 200), 20.);
        assert_eq!(
            (value(Shape::Square, 50), value(Shape::Square, 150)),
            (20., 100.)
        );
        let wild = [0, 100, 200, 300].map(|t| value(Shape::Random, t));
        assert!(wild.iter().all(|v| (20.0..=100.).contains(v)));
        assert!(wild.windows(2).any(|w| w[0] != w[1]));
    }
}
