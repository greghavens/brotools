//! Notes and controllers of a stretch of time: copied, pasted, cleared or moved
//! along with an edit. A note belongs to the stretch it starts in and keeps its
//! length. Tempo, meter, markers and all other marks of the file stay.
use super::*;
use midi::{Event, Score};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Notes and controllers taken from one track, in ticks from its start.
#[derive(Clone, Debug, PartialEq)]
pub struct Phrase {
    pub ticks: u64,
    ppq: u16,
    notes: Vec<Held>,
    /// In the order they were found, with the note that each begins or ends.
    events: Vec<(Event, Option<usize>)>,
}
impl Phrase {
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Held {
    start: u64,
    stop: u64,
    /// Channel and key.
    key: (u8, u8),
    velocity: u8,
    /// Status and velocity of its end.
    off: (u8, u8),
}
impl Held {
    fn on(&self) -> Event {
        Event {
            tick: self.start,
            status: 0x90 | self.key.0,
            meta: None,
            data: vec![self.key.1, self.velocity],
        }
    }
    fn end(&self) -> Event {
        Event {
            tick: self.stop,
            status: self.off.0 | self.key.0,
            meta: None,
            data: vec![self.key.1, self.off.1],
        }
    }
}
/// What becomes of the notes where others are pasted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paste {
    Replace,
    Merge,
    /// Only the controllers of the kinds that are pasted go.
    Controllers,
}

/// The channel and kind of an event, with the number of a controller or key.
fn kind(e: &Event) -> (u8, Option<u8>) {
    let numbered = matches!(e.status >> 4, 0xa | 0xb);
    (e.status, e.data.first().copied().filter(|_| numbered))
}
impl Moves {
    /// Whether this event is a controller that is meant.
    fn steers(self, e: &Event) -> bool {
        let first = e.data.first().copied();
        let number = |high: u8| first == Some(high) || first == Some(high + 32);
        match self {
            Self::All => matches!(e.status >> 4, 0xa | 0xb | 0xd | 0xe),
            Self::Volume => e.status >> 4 == 0xb && number(7),
            Self::Pan => e.status >> 4 == 0xb && number(10),
        }
    }
}

const FAR: &str = "the notes go past the end of time";
/// Notes and controllers one edit may make, and the bytes they may hold.
const MOST: u64 = 1_000_000;
const BYTES: u64 = 1 << 26;
/// Notes of one track that an edit may lay over each other.
const CHORD: usize = 1_000;

/// Where a new event goes among those that a track has at the same tick.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Among {
    Before,
    Old,
    After,
}
/// The events of one track, taken apart.
struct Sheet {
    notes: Vec<Held>,
    /// Each event with its number, and the note it begins or ends.
    events: Vec<(Event, Option<usize>)>,
    /// The end of the track.
    end: Event,
}
impl Sheet {
    fn new(doc: &Session, score: &Score, track: usize) -> Result<Self> {
        let midi = doc.tracks[track].midi.as_ref().ok_or("not a MIDI track")?;
        let (end, all) = midi.events.split_last().ok_or("missing end of track")?;
        let mut events = all.iter().map(|e| (e.clone(), None)).collect::<Vec<_>>();
        let mut notes = Vec::new();
        for n in &score.notes[track] {
            // One that never ends is left as it was found.
            let Some(off) = n.off else { continue };
            let last = &all[off];
            for i in [n.on, off] {
                events[i].1 = Some(notes.len());
            }
            notes.push(Held {
                start: all[n.on].tick,
                stop: last.tick,
                key: (n.channel, n.key),
                velocity: n.velocity,
                off: (last.status & 0xf0, last.data[1]),
            });
        }
        Ok(Self {
            notes,
            events,
            end: end.clone(),
        })
    }
    /// Whether an event is played, and is no mark of the file.
    fn plays(event: &Event) -> bool {
        event.meta.is_none()
    }
    /// Whether an event goes with this range, as its note does.
    fn within(&self, (e, n): &(Event, Option<usize>), range: &Range<u64>) -> bool {
        match n {
            Some(n) => range.contains(&self.notes[*n].start),
            None => Self::plays(e) && range.contains(&e.tick),
        }
    }
    fn take(&self, range: &Range<u64>) -> (Vec<Held>, Vec<(Event, Option<usize>)>) {
        let mut ids = BTreeMap::new();
        let mut notes = Vec::new();
        let mut events = Vec::new();
        for x in self.events.iter().filter(|x| self.within(x, range)) {
            let id = x.1.map(|n| {
                *ids.entry(n).or_insert_with(|| {
                    let own = &self.notes[n];
                    notes.push(Held {
                        start: own.start - range.start,
                        stop: own.stop - range.start,
                        ..own.clone()
                    });
                    notes.len() - 1
                })
            });
            let tick = x.0.tick - range.start;
            events.push((
                Event {
                    tick,
                    ..x.0.clone()
                },
                id,
            ));
        }
        (notes, events)
    }
    fn clear(&mut self, range: &Range<u64>) {
        let mut events = std::mem::take(&mut self.events);
        events.retain(|x| !self.within(x, range));
        self.events = events;
    }
    /// Remove the events in this range that belong to no note and are meant.
    fn quiet(&mut self, range: &Range<u64>, meant: impl Fn(&Event) -> bool) {
        self.events.retain(|(e, n)| {
            n.is_some() || !Self::plays(e) || !range.contains(&e.tick) || !meant(e)
        });
    }
    /// Give what plays other places, in the same order. Notes that began ahead
    /// of this tick stay where they are, with their ends.
    fn shift(&mut self, from: u64, place: impl Fn(u64) -> Option<u64>) -> Result<()> {
        let stays = |notes: &[Held], n: &Option<usize>| n.is_some_and(|n| notes[n].start < from);
        for (e, n) in self.events.iter_mut().filter(|(e, _)| Self::plays(e)) {
            if !stays(&self.notes, n) {
                e.tick = place(e.tick).ok_or(FAR)?;
            }
        }
        for n in self.notes.iter_mut().filter(|n| n.start >= from) {
            (n.start, n.stop) = (place(n.start).ok_or(FAR)?, place(n.stop).ok_or(FAR)?);
        }
        self.events.sort_by_key(|(e, _)| e.tick);
        self.end.tick = place(self.end.tick).ok_or(FAR)?;
        Ok(())
    }
    /// Put new events among the old ones, which keep their order.
    fn merge(&mut self, new: Vec<(Among, (Event, Option<usize>))>) {
        let old = std::mem::take(&mut self.events);
        let mut all = old.into_iter().map(|x| (Among::Old, x)).collect::<Vec<_>>();
        all.extend(new);
        all.sort_by_key(|(among, (e, _))| (e.tick, *among));
        self.events = all.into_iter().map(|x| x.1).collect();
    }
    /// Add events that keep their own order too. At one tick, those up to the
    /// last end of a note go ahead of what was there and the rest behind it.
    fn add(&mut self, notes: Vec<Held>, mut new: Vec<(Event, Option<usize>)>) {
        new.sort_by_key(|(e, _)| e.tick);
        let ends = |(e, n): &(Event, Option<usize>)| {
            !e.on() && n.is_some_and(|n| notes[n].start < notes[n].stop)
        };
        let last = new.iter().enumerate().filter(|(_, x)| ends(x));
        let last = last.map(|(i, x)| (x.0.tick, i)).collect::<BTreeMap<_, _>>();
        let own = self.notes.len();
        let new = new.into_iter().enumerate().map(|(i, (e, n))| {
            let among = match last.get(&e.tick).is_some_and(|last| i <= *last) {
                true => Among::Before,
                false => Among::After,
            };
            (among, (e, n.map(|n| n + own)))
        });
        let new = new.collect();
        self.merge(new);
        self.notes.extend(notes);
    }
    /// Cut the notes that sound across any of these ticks.
    fn cut(&mut self, at: &BTreeSet<u64>) -> Result<()> {
        let mut new = Vec::new();
        // The part of each cut note that takes over its end.
        let mut last = BTreeMap::new();
        for id in 0..self.notes.len() {
            let whole = self.notes[id].clone();
            if whole.start == whole.stop {
                continue;
            }
            let mut part = id;
            for &to in at.range(whole.start + 1..whole.stop) {
                self.notes[part].stop = to;
                new.push((Among::Before, (self.notes[part].end(), Some(part))));
                part = self.notes.len();
                self.notes.push(Held {
                    start: to,
                    ..whole.clone()
                });
                new.push((Among::After, (self.notes[part].on(), Some(part))));
                if new.len() as u64 > MOST {
                    return Err("too many notes".into());
                }
            }
            if part != id {
                last.insert(id, part);
            }
        }
        for (e, n) in &mut self.events {
            if let Some(part) = n.and_then(|n| last.get(&n)).filter(|_| !e.on()) {
                *n = Some(*part);
            }
        }
        self.merge(new);
        Ok(())
    }
    /// The most notes that sound at once.
    fn chord(&self) -> usize {
        let (mut now, mut most) = (0usize, 0);
        for (e, _) in self.events.iter().filter(|x| x.1.is_some()) {
            if e.on() {
                now += 1;
                most = most.max(now);
            } else {
                now = now.saturating_sub(1);
            }
        }
        most
    }
    /// Puts the events back into the track.
    fn write(mut self, doc: &mut Session, track: usize) -> Result<Vec<Held>> {
        let last = self.events.last().map_or(0, |(e, _)| e.tick);
        self.end.tick = self.end.tick.max(last);
        let mut left = BTreeSet::new();
        let mut events = Vec::with_capacity(self.events.len() + 1);
        for (event, note) in self.events {
            left.extend(note);
            events.push(event);
        }
        events.push(self.end);
        let midi = doc.tracks[track].midi.as_mut().ok_or("not a MIDI track")?;
        if *midi.events != events {
            midi.events = Arc::new(events);
        }
        let notes = left.into_iter().map(|n| self.notes[n].clone());
        let mut notes = notes.collect::<Vec<_>>();
        notes.sort();
        Ok(notes)
    }
}

impl Session {
    /// The notes that start in this range, and the controllers in it.
    pub fn copy_notes(&self, track: usize, range: Range<u64>) -> Result<Phrase> {
        let score = Score::compile(self)?;
        let ticks = ticks(&score, &range)?;
        self.tracks.get(track).ok_or("unknown track")?;
        let (notes, events) = Sheet::new(self, &score, track)?.take(&ticks);
        let ppq = self.tracks[track].midi.as_ref().map_or(0, |m| m.ppq);
        Ok(Phrase {
            ticks: ticks.end - ticks.start,
            ppq,
            notes,
            events,
        })
    }
    /// The controllers in this range, without notes. Volume and pan stand for
    /// the controllers of that name.
    pub fn copy_controllers(&self, track: usize, range: Range<u64>, what: Moves) -> Result<Phrase> {
        let mut all = self.copy_notes(track, range)?;
        all.notes.clear();
        all.events.retain(|(e, n)| n.is_none() && what.steers(e));
        Ok(all)
    }
    /// Remove the controllers in this range and leave the notes.
    pub fn clear_controllers(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        what: Moves,
    ) -> Result<bool> {
        let ticks = ticks(&Score::compile(self)?, &range)?;
        self.sheets(tracks, |_, sheet| {
            sheet.quiet(&ticks, |e| what.steers(e));
            Ok(())
        })
    }
    /// Put notes in this range, as often as it takes to fill it. Those that
    /// would start after its end are left out. Returns whether anything changed.
    pub fn paste_notes(
        &mut self,
        track: usize,
        range: Range<u64>,
        new: &Phrase,
        how: Paste,
    ) -> Result<bool> {
        let ticks = ticks(&Score::compile(self)?, &range)?;
        self.put(track, ticks, new, how)
    }
    /// The same for one copy that begins here.
    pub fn paste_phrase(
        &mut self,
        track: usize,
        at: u64,
        new: &Phrase,
        how: Paste,
    ) -> Result<bool> {
        let from = first_tick(&Score::compile(self)?, at)?;
        let to = from.checked_add(new.ticks).ok_or(FAR)?;
        self.put(track, from..to, new, how)
    }
    fn put(&mut self, track: usize, ticks: Range<u64>, new: &Phrase, how: Paste) -> Result<bool> {
        let target = self.tracks.get(track).ok_or("unknown track")?;
        if target.midi.is_none() {
            return Err(format!("{} is no MIDI track", target.name).into());
        }
        self.sheets(&BTreeSet::from([track]), |ppq, sheet| {
            if ppq != new.ppq || new.ticks == 0 {
                return Err("the copied notes have another resolution".into());
            }
            let times = (ticks.end - ticks.start).div_ceil(new.ticks);
            let few = |each: usize, most: u64| {
                let all = times.checked_mul(each.max(1) as u64);
                all.is_some_and(|n| n <= most)
            };
            let bytes = new.events.iter().map(|(e, _)| e.data.len()).sum();
            if !few(new.events.len(), MOST) || !few(bytes, BYTES) {
                return Err("the range holds too many copies".into());
            }
            match how {
                Paste::Replace => sheet.clear(&ticks),
                Paste::Merge => {}
                Paste::Controllers => {
                    let loose = new.events.iter().filter(|x| x.1.is_none());
                    let kinds = loose.map(|(e, _)| kind(e)).collect::<BTreeSet<_>>();
                    sheet.quiet(&ticks, |e| kinds.contains(&kind(e)));
                }
            }
            let (mut notes, mut events) = (Vec::new(), Vec::new());
            for n in 0..times {
                let at = ticks.start + n * new.ticks;
                let mut ids = BTreeMap::new();
                for (e, note) in &new.events {
                    let begins = note.map_or(e.tick, |n| new.notes[n].start);
                    if begins >= ticks.end - at {
                        continue;
                    }
                    let mut id = None;
                    if let Some(note) = *note {
                        if let std::collections::btree_map::Entry::Vacant(e) = ids.entry(note) {
                            let own = &new.notes[note];
                            e.insert(notes.len());
                            notes.push(Held {
                                start: own.start.checked_add(at).ok_or(FAR)?,
                                stop: own.stop.checked_add(at).ok_or(FAR)?,
                                ..own.clone()
                            });
                        }
                        id = Some(ids[&note]);
                    }
                    let tick = e.tick.checked_add(at).ok_or(FAR)?;
                    events.push((Event { tick, ..e.clone() }, id));
                }
            }
            sheet.add(notes, events);
            Ok(())
        })
    }
    /// Remove the notes that start in this range and its controllers. With
    /// `close` everything later moves up.
    pub fn clear_notes(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        close: bool,
    ) -> Result<bool> {
        let ticks = ticks(&Score::compile(self)?, &range)?;
        self.sheets(tracks, |_, sheet| {
            sheet.clear(&ticks);
            if close {
                sheet.shift(ticks.start, |t| match t < ticks.end {
                    true => Some(t.min(ticks.start)),
                    false => Some(t - (ticks.end - ticks.start)),
                })?;
            }
            Ok(())
        })
    }
    /// Move the notes that start from this range on by its length.
    pub fn open_notes(&mut self, tracks: &BTreeSet<usize>, range: Range<u64>) -> Result<bool> {
        let ticks = ticks(&Score::compile(self)?, &range)?;
        self.sheets(tracks, |_, sheet| {
            sheet.shift(ticks.start, |t| match t < ticks.start {
                true => Some(t),
                false => t.checked_add(ticks.end - ticks.start),
            })
        })
    }
    /// Cut the notes that sound across any of these places in two.
    pub fn separate_notes(&mut self, tracks: &BTreeSet<usize>, at: &[u64]) -> Result<bool> {
        if at.is_empty() {
            return Err("choose where to separate first".into());
        }
        let score = Score::compile(self)?;
        let all = at.iter().map(|&at| score.tick_at_frame(at));
        let all = all.collect::<Result<BTreeSet<_>>>()?;
        self.sheets(tracks, |_, sheet| sheet.cut(&all))
    }
    /// Edit the notes of these tracks, all or none, and see that every one came
    /// out as meant.
    fn sheets(
        &mut self,
        tracks: &BTreeSet<usize>,
        edit: impl Fn(u16, &mut Sheet) -> Result<()>,
    ) -> Result<bool> {
        let score = Score::compile(self)?;
        let before = self.clone();
        self.staged(|doc| {
            let mut wanted = Vec::new();
            for &i in tracks {
                let track = doc.tracks.get(i).ok_or("unknown track")?;
                let Some(midi) = &track.midi else { continue };
                track.thawed()?;
                let ppq = midi.ppq;
                let mut sheet = Sheet::new(doc, &score, i)?;
                let most = sheet.chord().max(CHORD);
                edit(ppq, &mut sheet)?;
                if sheet.chord() > most {
                    let name = &doc.tracks[i].name;
                    return Err(format!("too many notes at once on {name}").into());
                }
                wanted.push((i, sheet.write(doc, i)?));
            }
            let after = Score::compile(doc)?;
            for (i, notes) in wanted {
                // Of two notes of one key, the first end is always that of the
                // first note. No file can say that one lies inside another.
                let mut made = Sheet::new(doc, &after, i)?.notes;
                made.sort();
                if made != notes {
                    let name = &doc.tracks[i].name;
                    return Err(
                        format!("a note on {name} would lie inside another of its key").into(),
                    );
                }
            }
            let same = |(a, b): (&Track, &Track)| a.midi == b.midi;
            if before.tracks.iter().zip(&doc.tracks).all(same) {
                return Ok(false);
            }
            doc.check_less(&before)?;
            Ok(true)
        })
    }
}

/// The first tick that is played at this frame or later.
fn first_tick(score: &Score, frame: u64) -> Result<u64> {
    let (mut low, mut high) = (0, score.tick_at_frame(frame)?.checked_add(1).ok_or(FAR)?);
    while low < high {
        let middle = low + (high - low) / 2;
        match score.frame_at_tick(middle)? < frame {
            true => low = middle + 1,
            false => high = middle,
        }
    }
    Ok(low)
}
fn ticks(score: &Score, range: &Range<u64>) -> Result<Range<u64>> {
    if range.is_empty() {
        return Err("select a range first".into());
    }
    let ticks = first_tick(score, range.start)?..first_tick(score, range.end)?;
    if ticks.is_empty() {
        return Err("the range is shorter than the smallest musical unit".into());
    }
    Ok(ticks)
}
