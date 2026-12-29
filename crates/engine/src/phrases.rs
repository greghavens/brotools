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
    loose: Vec<Event>,
}
impl Phrase {
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.loose.is_empty()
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
    fn moved(&self, by: u64) -> Result<Self> {
        let far = "the notes go past the end of time";
        Ok(Self {
            start: self.start.checked_add(by).ok_or(far)?,
            stop: self.stop.checked_add(by).ok_or(far)?,
            ..self.clone()
        })
    }
}
/// What becomes of the notes where others are pasted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paste {
    Replace,
    Merge,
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
    fn take(&self, range: &Range<u64>) -> (Vec<Held>, Vec<Event>) {
        let notes = self.notes.iter().filter(|n| range.contains(&n.start));
        let notes = notes.map(|n| Held {
            start: n.start - range.start,
            stop: n.stop - range.start,
            ..n.clone()
        });
        let loose = self
            .events
            .iter()
            .filter(|(e, n)| n.is_none() && Self::plays(e));
        let loose = loose.filter(|(e, _)| range.contains(&e.tick));
        let loose = loose.map(|(e, _)| Event {
            tick: e.tick - range.start,
            ..e.clone()
        });
        (notes.collect(), loose.collect())
    }
    fn clear(&mut self, range: &Range<u64>) {
        let notes = &self.notes;
        self.events.retain(|(e, n)| match n {
            Some(n) => !range.contains(&notes[*n].start),
            None => !Self::plays(e) || !range.contains(&e.tick),
        });
    }
    /// Give what plays other places. The order in time stays the same.
    fn shift(&mut self, place: impl Fn(u64) -> Option<u64>) -> Result<()> {
        let far = "the notes go past the end of time";
        for (e, _) in self.events.iter_mut().filter(|(e, _)| Self::plays(e)) {
            e.tick = place(e.tick).ok_or(far)?;
        }
        for n in &mut self.notes {
            (n.start, n.stop) = (place(n.start).ok_or(far)?, place(n.stop).ok_or(far)?);
        }
        self.events.sort_by_key(|(e, _)| e.tick);
        self.end.tick = place(self.end.tick).ok_or(far)?;
        Ok(())
    }
    /// Ends come first and starts last among the events of one tick.
    fn add(&mut self, notes: Vec<Held>, loose: Vec<Event>) {
        let old = std::mem::take(&mut self.events);
        let mut all = old.into_iter().map(|x| (1, x)).collect::<Vec<_>>();
        all.extend(loose.into_iter().map(|e| (2, (e, None))));
        for note in notes {
            let id = Some(self.notes.len());
            let end = if note.start < note.stop { 0 } else { 3 };
            all.push((3, (note.on(), id)));
            all.push((end, (note.end(), id)));
            self.notes.push(note);
        }
        // What was there keeps its order.
        all.sort_by_key(|(rank, (e, _))| (e.tick, *rank));
        self.events = all.into_iter().map(|x| x.1).collect();
    }
    /// Where a note begins and ends inside another of the same key, no file can
    /// tell which end belongs to which. The outer one then ends at the inner.
    fn part_nested(&mut self) {
        let mut keys = BTreeMap::<_, Vec<usize>>::new();
        for (e, n) in &self.events {
            if let Some(n) = n.filter(|_| e.on()) {
                keys.entry(self.notes[n].key).or_default().push(n);
            }
        }
        let mut cut = Vec::new();
        for all in keys.values() {
            for (at, &outer) in all.iter().enumerate() {
                let own = &self.notes[outer];
                let later = all[at + 1..].iter().map(|&n| &self.notes[n]);
                let mut later = later.take_while(|n| n.start < own.stop);
                if let Some(inner) = later.find(|n| n.stop < own.stop) {
                    cut.push((outer, inner.start.max(own.start)));
                }
            }
        }
        for (n, stop) in cut {
            let gone = |(e, id): &(Event, Option<usize>)| *id == Some(n) && !e.on();
            self.events.retain(|x| !gone(x));
            self.notes[n].stop = stop;
            let end = self.notes[n].end();
            let on = self.events.iter().position(|x| x.1 == Some(n));
            let first = self.events.partition_point(|(e, _)| e.tick < stop);
            let at = on.map_or(first, |on| first.max(on + 1));
            self.events.insert(at, (end, Some(n)));
        }
    }
    /// Puts the events back into the track.
    fn write(mut self, doc: &mut Session, track: usize) -> Result<Vec<Held>> {
        self.part_nested();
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
        let mut notes = left
            .into_iter()
            .map(|n| self.notes[n].clone())
            .collect::<Vec<_>>();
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
        let (notes, loose) = Sheet::new(self, &score, track)?.take(&ticks);
        let ppq = self.tracks[track].midi.as_ref().map_or(0, |m| m.ppq);
        Ok(Phrase {
            ticks: ticks.end - ticks.start,
            ppq,
            notes,
            loose,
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
        self.sheets(&BTreeSet::from([track]), &range, |ppq, sheet, ticks| {
            if ppq != new.ppq || new.ticks == 0 {
                return Err("the copied notes have another resolution".into());
            }
            let length = ticks.end - ticks.start;
            let many = (new.notes.len() + new.loose.len()).max(1) as u64;
            let times = length.div_ceil(new.ticks);
            if times.checked_mul(many).is_none_or(|n| n > MOST) {
                return Err("the range holds too many copies".into());
            }
            if how == Paste::Replace {
                sheet.clear(ticks);
            }
            let (mut notes, mut loose) = (Vec::new(), Vec::new());
            for n in 0..times {
                let at = ticks.start + n * new.ticks;
                let fits = |tick: u64| tick < ticks.end - at;
                for note in new.notes.iter().filter(|n| fits(n.start)) {
                    notes.push(note.moved(at)?);
                }
                let own = new.loose.iter().filter(|e| fits(e.tick));
                loose.extend(own.map(|e| Event {
                    tick: e.tick + at,
                    ..e.clone()
                }));
            }
            sheet.add(notes, loose);
            Ok(())
        })
    }
    /// The same for one copy that begins here.
    pub fn paste_phrase(
        &mut self,
        track: usize,
        at: u64,
        new: &Phrase,
        how: Paste,
    ) -> Result<bool> {
        let score = Score::compile(self)?;
        let from = score.tick_at_frame(at)?;
        let to = from.checked_add(new.ticks);
        let to = to.ok_or("the notes go past the end of time")?;
        let range = score.frame_at_tick(from)?..score.frame_at_tick(to)?;
        self.paste_notes(track, range, new, how)
    }
    /// Remove the notes that start in this range and its controllers. With
    /// `close` everything later moves up.
    pub fn clear_notes(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        close: bool,
    ) -> Result<bool> {
        self.sheets(tracks, &range, |_, sheet, ticks| {
            sheet.clear(ticks);
            if close {
                let length = ticks.end - ticks.start;
                // Notes from before the range end no later than it began.
                sheet.shift(|t| match t < ticks.end {
                    true => Some(t.min(ticks.start)),
                    false => Some(t - length),
                })?;
            }
            Ok(())
        })
    }
    /// Move the notes that start from this range on by its length.
    pub fn open_notes(&mut self, tracks: &BTreeSet<usize>, range: Range<u64>) -> Result<bool> {
        self.sheets(tracks, &range, |_, sheet, ticks| {
            let length = ticks.end - ticks.start;
            let (held, played) = {
                let notes = sheet.notes.iter().enumerate();
                let early = notes.filter(|(_, n)| n.start < ticks.start);
                let held = early.map(|(i, _)| i).collect::<BTreeSet<_>>();
                (held, ticks.start)
            };
            // A note that goes on across this point keeps its length.
            let ends = sheet.events.extract_if(.., |(e, n)| {
                !e.on() && n.is_some_and(|n| held.contains(&n)) && e.tick >= played
            });
            let ends = ends.collect::<Vec<_>>();
            let notes = sheet.notes.clone();
            sheet.shift(|t| match t < ticks.start {
                true => Some(t),
                false => t.checked_add(length),
            })?;
            for (end, note) in ends {
                let at = sheet.events.partition_point(|(e, _)| e.tick < end.tick);
                // Behind its own start, if both are at one tick.
                let on = sheet.events.iter().position(|x| x.1 == note);
                let at = on.map_or(at, |on| at.max(on + 1));
                sheet.events.insert(at, (end, note));
                if let Some(n) = note {
                    sheet.notes[n] = notes[n].clone();
                }
            }
            Ok(())
        })
    }
    /// Cut the notes that sound across any of these places in two.
    pub fn separate_notes(&mut self, tracks: &BTreeSet<usize>, at: &[u64]) -> Result<bool> {
        let (Some(first), Some(last)) = (at.iter().min(), at.iter().max()) else {
            return Err("choose where to separate first".into());
        };
        // Only so that there is a range at all.
        let second = u64::from(self.sample_rate);
        let score = Score::compile(self)?;
        let all = at.iter().map(|&at| score.tick_at_frame(at));
        let all = all.collect::<Result<BTreeSet<_>>>()?;
        self.sheets(
            tracks,
            &(*first..last.saturating_add(second)),
            |_, sheet, _| {
                let mut parts = Vec::new();
                let mut gone = BTreeSet::new();
                for (id, whole) in sheet.notes.iter().enumerate() {
                    if whole.start == whole.stop {
                        continue;
                    }
                    let mut cuts = all.range(whole.start + 1..whole.stop).copied().peekable();
                    if cuts.peek().is_none() {
                        continue;
                    }
                    gone.insert(id);
                    let mut from = whole.start;
                    for to in cuts.chain([whole.stop]) {
                        parts.push(Held {
                            start: from,
                            stop: to,
                            ..whole.clone()
                        });
                        from = to;
                    }
                    if parts.len() as u64 > MOST {
                        return Err("too many notes".into());
                    }
                }
                sheet
                    .events
                    .retain(|x| x.1.is_none_or(|n| !gone.contains(&n)));
                sheet.add(parts, vec![]);
                Ok(())
            },
        )
    }
    /// Edit the notes of these tracks, all or none, and see that every one came
    /// out as meant.
    fn sheets(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: &Range<u64>,
        edit: impl Fn(u16, &mut Sheet, &Range<u64>) -> Result<()>,
    ) -> Result<bool> {
        let score = Score::compile(self)?;
        let ticks = ticks(&score, range)?;
        let before = self.clone();
        self.staged(|doc| {
            let mut wanted = Vec::new();
            for &i in tracks {
                let track = doc.tracks.get(i).ok_or("unknown track")?;
                track.thawed()?;
                let Some(midi) = &track.midi else { continue };
                let ppq = midi.ppq;
                let mut sheet = Sheet::new(doc, &score, i)?;
                edit(ppq, &mut sheet, &ticks)?;
                wanted.push((i, sheet.write(doc, i)?));
            }
            let after = Score::compile(doc)?;
            for (i, notes) in wanted {
                let mut made = Sheet::new(doc, &after, i)?.notes;
                made.sort();
                if made != notes {
                    let name = &doc.tracks[i].name;
                    return Err(format!("overlapping notes on {name} are in the way").into());
                }
            }
            let same = |(a, b): (&Track, &Track)| a.midi == b.midi;
            Ok(!before.tracks.iter().zip(&doc.tracks).all(same))
        })
    }
}
/// Notes and controllers one edit may make.
const MOST: u64 = 1_000_000;

fn ticks(score: &Score, range: &Range<u64>) -> Result<Range<u64>> {
    if range.is_empty() {
        return Err("select a range first".into());
    }
    let ticks = score.tick_at_frame(range.start)?..score.tick_at_frame(range.end)?;
    if ticks.is_empty() {
        return Err("the range is shorter than the smallest musical unit".into());
    }
    Ok(ticks)
}
