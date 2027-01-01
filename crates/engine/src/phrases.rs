//! Notes and controllers of a stretch of time: copied, pasted, cleared or moved
//! along with an edit. A note belongs to the stretch it starts in and keeps its
//! length. Tempo, meter, markers and all other marks of the file stay.
use super::*;
use midi::{Event, Score};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ops::Range,
};

/// Notes and controllers taken from one track, in ticks from its start.
#[derive(Clone, Debug, PartialEq)]
pub struct Phrase {
    pub ticks: u64,
    ppq: u16,
    notes: Vec<Held>,
    /// In the order they were found, with the note that each begins or ends.
    events: Vec<Part>,
    /// How many events that stayed came ahead of each one at its tick.
    behind: Vec<usize>,
    /// The same in frames, and the place of each event.
    frames: u64,
    spots: Vec<u64>,
    /// The events that stayed at these ticks.
    around: BTreeMap<u64, Vec<Event>>,
}
impl Phrase {
    /// Its controllers alone.
    fn steering(&self) -> Self {
        let own = |(e, n): &Part| n.is_none() && Moves::All.steers(e);
        let ticks = self.events.iter().filter(|x| own(x)).map(|x| x.0.tick);
        let ticks = ticks.collect::<BTreeSet<_>>();
        // What is left out was beside them, among what stayed before.
        let (mut events, mut behind, mut spots) = (Vec::new(), Vec::new(), Vec::new());
        let mut around = BTreeMap::<u64, Vec<Event>>::new();
        let mut taken = BTreeMap::<u64, usize>::new();
        let all = self.events.iter().zip(&self.behind).zip(&self.spots);
        for ((x, count), spot) in all {
            let tick = x.0.tick;
            if !ticks.contains(&tick) {
                continue;
            }
            let there = around.entry(tick).or_default();
            let stayed = self.around.get(&tick).map_or(&[][..], |all| all);
            let from = taken.entry(tick).or_default();
            there.extend_from_slice(&stayed[*from..*count]);
            *from = *count;
            if own(x) {
                behind.push(there.len());
                spots.push(*spot);
                events.push(x.clone());
            } else {
                there.push(x.0.clone());
            }
        }
        for (tick, from) in taken {
            let rest = self.around.get(&tick).map_or(&[][..], |all| &all[from..]);
            around.entry(tick).or_default().extend_from_slice(rest);
        }
        around.retain(|_, all| !all.is_empty());
        Self {
            notes: vec![],
            events,
            behind,
            spots,
            around,
            ..*self
        }
    }
    /// The tick that an event goes by, which is the start of its note.
    fn begins(&self, (e, note): &Part) -> u64 {
        note.map_or(e.tick, |n| self.notes[n].start)
    }
    /// Every event counted from this tick.
    fn whole(&self, at: u64) -> Vec<Place> {
        vec![Some((at, 0)); self.events.len()]
    }
    /// How many ticks each event moves back in a range that audio takes up, which
    /// can lie between ticks, because it would start past the end by that alone.
    /// None for what the tempo puts there.
    fn early(&self, score: &Score, range: &Range<u64>) -> Result<Vec<Option<u64>>> {
        let (at, end) = (
            first_tick(score, range.start)?,
            first_tick(score, range.end)?,
        );
        let late = score.frame_at_tick(at)? - range.start;
        let last = end.saturating_sub(1).max(at);
        let edge = score.frame_at_tick(last)?;
        let mut starts = vec![None; self.notes.len()];
        let all = self.events.iter().zip(&self.spots).map(|(x, spot)| {
            // The start of a note, which comes first, stands for all of it.
            let spot = x.1.map_or(*spot, |n| *starts[n].get_or_insert(*spot));
            let tick = at.checked_add(self.begins(x)).ok_or(FAR)?;
            if tick < end || tick <= last {
                return Ok(Some(0));
            }
            let place = score.frame_at_tick(tick)?;
            let near = tick == last + 1 || place <= edge + 1;
            // Both places in time are rounded to a frame.
            let same = place - range.start <= spot + late + 2;
            let inside = place - late < range.end;
            Ok((same || near && inside).then_some(tick - last))
        });
        all.collect()
    }
    /// How far all of these move back together, so that what starts at once on
    /// several tracks still does, or none if there is no room ahead. Then the
    /// first start that stays past the end, which no later one may overtake.
    fn together(all: &[&Self], score: &Score, range: &Range<u64>) -> Result<(Option<u64>, u64)> {
        let mut starts = Vec::new();
        for new in all {
            let begins = new.events.iter().map(|x| new.begins(x));
            starts.extend(begins.zip(new.early(score, range)?));
        }
        let stays = starts.iter().filter(|s| s.1.is_none()).map(|s| s.0);
        let stays = stays.min().unwrap_or(u64::MAX);
        let moves = starts.iter().filter(|s| s.0 < stays).filter_map(|s| s.1);
        let most = moves.max().unwrap_or(0);
        let room = starts.iter().all(|s| s.0 >= most);
        Ok((room.then_some(most), stays))
    }
    /// Where the events go in a range that audio takes up. What starts past its
    /// end only because that lies between ticks moves back by a tick, with all
    /// the rest or, without room for that, alone. What a slower tempo puts
    /// there stays there: no note is left out.
    fn beside_audio(
        &self,
        score: &Score,
        range: &Range<u64>,
        (together, stays): (Option<u64>, u64),
    ) -> Result<Vec<Place>> {
        let at = first_tick(score, range.start)?;
        let moves = self.early(score, range)?.into_iter().zip(&self.events);
        let back = moves.map(|(own, x)| match own {
            _ if together.is_some() => together.unwrap_or(0),
            Some(own) if self.begins(x) < stays => own,
            _ => 0,
        });
        Ok(back.map(|back| Some((at, back))).collect())
    }
    /// Refuses more copies than one edit may make.
    pub fn fits(&self, times: u32) -> Result<()> {
        self.copies(times.into(), 1).map(drop)
    }
    /// How often this goes into a length, unless that makes too much.
    fn copies(&self, length: u64, own: u64) -> Result<u64> {
        if own == 0 {
            return Err("nothing was copied".into());
        }
        let times = length.div_ceil(own);
        let few = |each: usize, most: u64| {
            let all = times.checked_mul(each.max(1) as u64);
            all.is_some_and(|n| n <= most)
        };
        let bytes = self.events.iter().map(|(e, _)| e.data.len()).sum();
        match few(self.events.len(), MOST) && few(bytes, BYTES) {
            true => Ok(times),
            false => Err("the range holds too many copies".into()),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Held {
    pub start: u64,
    pub stop: u64,
    /// Channel and key.
    pub key: (u8, u8),
    pub velocity: u8,
    /// Status and velocity of its end.
    pub off: (u8, u8),
    pub was: Option<Box<midi::Played>>,
}
impl Held {
    /// Remember what a command changed since the note was like this.
    pub fn remember(&mut self, old: &Self) {
        let mut was = self.was.take().map_or_else(Default::default, |was| *was);
        let moved = i64::try_from(i128::from(old.start) - i128::from(self.start));
        let start = was.start.unwrap_or(0).saturating_add(moved.unwrap_or(0));
        was.start = Some(start).filter(|by| *by != 0);
        let key = was.key.unwrap_or(0);
        let key = key.saturating_add(i16::from(old.key.1) - i16::from(self.key.1));
        was.key = Some(key).filter(|by| *by != 0);
        let long = |n: &Self| n.stop - n.start;
        was.length = midi::first(was.length, long(old), &long(self)).filter(|n| *n > 0);
        was.velocity = midi::first(was.velocity, old.velocity, &self.velocity);
        was.release = midi::first(was.release, old.off.1, &self.off.1);
        self.was = was.boxed();
    }
    /// End it earlier. The length it was played with no longer says anything.
    pub fn shorten(&mut self, stop: u64) {
        self.stop = stop;
        if let Some(mut was) = self.was.take() {
            was.length = None;
            self.was = was.boxed();
        }
    }
    pub fn on(&self) -> Event {
        Event {
            tick: self.start,
            status: 0x90 | self.key.0,
            meta: None,
            data: vec![self.key.1, self.velocity],
            was: self.was.clone(),
        }
    }
    pub fn end(&self) -> Event {
        Event {
            tick: self.stop,
            status: self.off.0 | self.key.0,
            meta: None,
            data: vec![self.key.1, self.off.1],
            was: None,
        }
    }
}
/// What becomes of the notes where others are pasted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paste {
    Replace,
    Merge,
}

/// How far later notes move when time is taken out or put in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    Leave,
    /// By the ticks in the range.
    Gap,
    /// As far as audio moves, to the nearest tick. Refused if a change of
    /// tempo would part them.
    WithAudio,
}
/// Whether an event can change how others sound.
pub(super) fn sounds(e: &Event) -> bool {
    e.meta.is_none() && (0xa0..0xf0).contains(&e.status)
}

/// The tick that an event of a copy is counted from, and how far it moves back
/// from there. None for what is left out.
type Place = Option<(u64, u64)>;

/// The channel and kind of an event, with the number of a controller or key.
pub(super) fn kind(e: &Event) -> (u8, Option<u8>) {
    let numbered = matches!(e.status >> 4, 0xa | 0xb);
    (e.status, e.data.first().copied().filter(|_| numbered))
}
/// Whether an event means something only along with others of another kind:
/// banks and programs, numbered parameters, modes of a channel and system data.
/// Each time a pedal goes up it ends notes, whatever comes after.
fn chained(e: &Event) -> bool {
    let number = e.data.first().copied().unwrap_or(0);
    match e.status >> 4 {
        0xb => matches!(number, 0 | 6 | 32 | 38 | 64 | 66 | 69 | 96..=101 | 120..),
        high => matches!(high, 0xc | 0xf),
    }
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
            Self::Plugins => false,
        }
    }
}

const FAR: &str = "the notes go past the end of time";
const AHEAD: &str = "notes cannot begin ahead of the first bar. Choose a place behind it.";
const APART: &str = "the tempo changes later on, so notes and audio would no longer play together. \
                     Edit them one after the other, or in another edit mode.";
/// Notes and controllers one edit may make, and the bytes they may hold.
const MOST: u64 = 1_000_000;
const BYTES: u64 = 1 << 26;
/// Notes of one track that an edit may let sound at once.
const CHORD: usize = 1_000;

/// Ticks from one event of a file to the next.
const STEP: u64 = 0x0fff_ffff;

/// Where a new event goes among those that a track has at the same tick.
#[derive(Clone, Copy)]
enum Among {
    Before,
    /// Behind as many of them.
    Behind(usize),
    After,
}
/// An event with the number of the note it begins or ends.
pub(super) type Part = (Event, Option<usize>);
/// The events of one track, taken apart.
#[derive(Clone)]
pub(super) struct Sheet {
    pub notes: Vec<Held>,
    /// Each event with its number, and the note it begins or ends.
    pub events: Vec<Part>,
    /// The end of the track.
    pub end: Event,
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
                was: all[n.on].was.clone(),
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
    pub fn within(&self, (e, n): &Part, range: &Range<u64>) -> bool {
        match n {
            Some(n) => range.contains(&self.notes[*n].start),
            None => Self::plays(e) && range.contains(&e.tick),
        }
    }
    fn take(&self, range: &Range<u64>, ppq: u16, meant: impl Fn(&Part) -> bool) -> Phrase {
        let goes = |x: &Part| self.within(x, range) && meant(x);
        let own = self.events.iter().filter(|x| goes(x));
        let own = own.map(|x| x.0.tick).collect::<BTreeSet<_>>();
        let mut around = BTreeMap::<u64, Vec<Event>>::new();
        let mut behind = Vec::new();
        let mut ids = BTreeMap::new();
        let mut notes = Vec::new();
        let mut events = Vec::new();
        for x in &self.events {
            if !goes(x) {
                if own.contains(&x.0.tick) {
                    let tick = x.0.tick - range.start;
                    let event = Event {
                        tick,
                        ..x.0.clone()
                    };
                    around.entry(tick).or_default().push(event);
                }
                continue;
            }
            let there = around.get(&(x.0.tick - range.start));
            behind.push(there.map_or(0, Vec::len));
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
        Phrase {
            ticks: range.end - range.start,
            ppq,
            notes,
            events,
            behind,
            around,
            frames: 0,
            spots: vec![],
        }
    }
    fn clear(&mut self, range: &Range<u64>) {
        let mut events = std::mem::take(&mut self.events);
        events.retain(|x| !self.within(x, range));
        self.events = events;
    }
    /// Clear this range, but leave what the sound of later notes depends on.
    fn clear_sounds(&mut self, range: &Range<u64>) {
        let mut later = BTreeSet::new();
        let mut events = std::mem::take(&mut self.events);
        events.reverse();
        events.retain(|x| {
            let (e, n) = x;
            // The last of a kind counts. Some count for those behind them.
            let sets = n.is_none() && !matches!(e.status >> 4, 8 | 9);
            !self.within(x, range) || sets && (chained(e) || later.insert(kind(e)))
        });
        events.reverse();
        self.events = events;
    }
    /// Remove the events in this range that belong to no note and are meant.
    fn quiet(&mut self, range: &Range<u64>, meant: impl Fn(&Event) -> bool) {
        self.events.retain(|(e, n)| {
            n.is_some() || !Self::plays(e) || !range.contains(&e.tick) || !meant(e)
        });
    }
    /// Whether an event goes along when everything from this tick on moves.
    fn moves(&self, (e, n): &Part, from: u64) -> bool {
        Self::plays(e) && n.map_or(e.tick, |n| self.notes[n].start) >= from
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
    fn at(&self, tick: u64) -> impl Iterator<Item = &Part> {
        let first = self.events.partition_point(|(e, _)| e.tick < tick);
        let all = self.events[first..].iter();
        all.take_while(move |(e, _)| e.tick == tick)
    }
    /// Whether these are the events at a tick.
    fn holds(&self, tick: u64, all: Option<&Vec<Event>>) -> bool {
        let old = self.at(tick).map(|(e, _)| (e.status, e.meta, &e.data));
        all.is_some_and(|all| old.eq(all.iter().map(|e| (e.status, e.meta, &e.data))))
    }
    /// Put new events among the old ones, which keep their order.
    fn merge(&mut self, new: Vec<(Among, Part)>) {
        let old = std::mem::take(&mut self.events);
        // The old event that each new one goes ahead of.
        let place = |among, tick: u64| {
            let first = old.partition_point(|(e, _)| e.tick < tick);
            let last = old.partition_point(|(e, _)| e.tick <= tick);
            match among {
                Among::Before => first,
                Among::After => last,
                Among::Behind(count) => last.min(first + count),
            }
        };
        let new = new.into_iter();
        let new = new.map(|(among, x)| ((place(among, x.0.tick), 0), x));
        let mut all = new.collect::<Vec<_>>();
        all.extend(old.into_iter().enumerate().map(|(i, x)| ((i, 1), x)));
        all.sort_by_key(|(at, (e, _))| (e.tick, *at));
        self.events = all.into_iter().map(|x| x.1).collect();
    }
    /// Bring the events of these notes up to date. Those that keep their tick
    /// keep their place too. Others end notes ahead of what is at the new tick,
    /// and begin them behind it.
    pub fn renew(&mut self, notes: &BTreeSet<usize>) {
        let mut moved = Vec::new();
        let mut changed = BTreeSet::new();
        self.events.retain_mut(|(e, n)| {
            let Some(n) = n.filter(|n| notes.contains(n)) else {
                return true;
            };
            let on = e.on();
            let note = &self.notes[n];
            let old = e.tick;
            let new = if on { note.on() } else { note.end() };
            let key = |e: &Event| (e.tick, e.status & 15, e.data[0]);
            if key(e) != key(&new) {
                changed.insert(n);
            }
            *e = new;
            if e.tick != old {
                let among = if on { Among::After } else { Among::Before };
                moved.push((among, (e.clone(), Some(n))));
            }
            e.tick == old
        });
        self.merge(moved);
        self.pair(&changed);
    }
    /// The first end of a key is that of its first note. Where several of a key
    /// begin or end at one tick, put them in the order that says so.
    pub fn pair(&mut self, notes: &BTreeSet<usize>) {
        self.order(notes, true, false);
        self.order(notes, false, false);
    }
    /// Give the ends of these keys to their notes in the order a file is read,
    /// and move none.
    pub fn read_ends(&mut self, keys: &BTreeSet<(u8, u8)>) {
        let mut open = BTreeMap::<_, VecDeque<usize>>::new();
        for (e, n) in &mut self.events {
            let Some(id) = n.as_mut() else { continue };
            let key = self.notes[*id].key;
            if !keys.contains(&key) {
                continue;
            }
            let open = open.entry(key).or_default();
            if e.on() {
                open.push_back(*id);
            } else if let Some(first) = open.pop_front().filter(|first| first != id) {
                let note = &mut self.notes[first];
                if note.stop != e.tick {
                    note.shorten(e.tick);
                }
                note.off = (e.status & 0xf0, e.data[1]);
                *id = first;
            }
        }
    }
    /// The same for beginnings or for ends. Only these notes give way: others
    /// stay where they are among pedals and programs. So do these where such an
    /// event `bars` their way.
    pub fn order(&mut self, notes: &BTreeSet<usize>, on: bool, bars: bool) {
        let keys = notes.iter().map(|&n| self.notes[n].key);
        let keys = keys.collect::<BTreeSet<_>>();
        let mut rank = self.notes.iter().map(|n| n.stop).collect::<Vec<_>>();
        let mut all = BTreeMap::<_, Vec<(usize, usize)>>::new();
        let mut barred = [0; 16];
        for (i, (e, n)) in self.events.iter().enumerate() {
            if bars && sounds(e) {
                barred[usize::from(e.status & 15)] += 1;
            }
            let meant = |n: &usize| keys.contains(&self.notes[*n].key);
            let Some(n) = n.filter(meant) else {
                continue;
            };
            if !on && e.on() {
                rank[n] = i as u64;
            }
            if on == e.on() {
                let key = self.notes[n].key;
                let part = barred[usize::from(key.0)];
                let tied = all.entry((key, e.tick, part)).or_default();
                tied.push((i, n));
            }
        }
        let mut gone = BTreeSet::new();
        let (mut ahead, mut behind) = (BTreeMap::new(), BTreeMap::new());
        for tied in all.values_mut() {
            if tied.is_sorted_by_key(|x| rank[x.1]) {
                continue;
            }
            let places = tied.iter().map(|x| x.0).collect::<Vec<_>>();
            tied.sort_by_key(|x| rank[x.1]);
            let still = |x: &&(usize, usize)| !notes.contains(&x.1);
            let last = tied.iter().rfind(still).map(|x| x.0);
            let parts = tied.iter().map(|x| self.events[x.0].clone());
            let parts = parts.collect::<Vec<Part>>();
            let Some(last) = last else {
                for (i, part) in places.into_iter().zip(parts) {
                    self.events[i] = part;
                }
                continue;
            };
            for (k, part) in parts.into_iter().enumerate() {
                if still(&&tied[k]) {
                    continue;
                }
                gone.insert(tied[k].0);
                let all: &mut Vec<Part> = match tied[k..].iter().find(still) {
                    Some(next) => ahead.entry(next.0).or_default(),
                    None => behind.entry(last).or_default(),
                };
                all.push(part);
            }
        }
        if gone.is_empty() {
            return;
        }
        let old = std::mem::take(&mut self.events);
        for (i, part) in old.into_iter().enumerate() {
            self.events.extend(ahead.remove(&i).unwrap_or_default());
            if !gone.contains(&i) {
                self.events.push(part);
            }
            self.events.extend(behind.remove(&i).unwrap_or_default());
        }
    }
    /// Add events that keep their own order too. At one tick, those up to the
    /// last end of a note go ahead of what was there and the rest behind it.
    /// Those that find the events they came from take their old places.
    pub fn add(&mut self, notes: Vec<Held>, mut new: Vec<(Part, Option<usize>)>) {
        new.sort_by_key(|((e, _), _)| e.tick);
        // Events from several places can meet at one tick. Their own order
        // counts more than where each of them was among others.
        for all in new.chunk_by_mut(|a, b| a.0.0.tick == b.0.0.tick) {
            if !all.is_sorted_by_key(|x| x.1) || all[0].1.is_none() {
                all.iter_mut().for_each(|x| x.1 = None);
            }
        }
        let ends = |(e, n): &Part| !e.on() && n.is_some_and(|n| notes[n].start < notes[n].stop);
        let last = new.iter().enumerate().filter(|(_, x)| ends(&x.0));
        let last = last
            .map(|(i, x)| (x.0.0.tick, i))
            .collect::<BTreeMap<_, _>>();
        let own = self.notes.len();
        let new = new.into_iter().enumerate().map(|(i, ((e, n), behind))| {
            let among = match last.get(&e.tick).is_some_and(|last| i <= *last) {
                _ if behind.is_some() => Among::Behind(behind.unwrap_or(0)),
                true => Among::Before,
                false => Among::After,
            };
            (among, (e, n.map(|n| n + own)))
        });
        let new = new.collect();
        self.merge(new);
        self.notes.extend(notes);
    }
    /// Give notes without an end one each, which `pair` puts in order: the
    /// events that begin them, and where they stop.
    pub fn finish(&mut self, open: Vec<(usize, u64)>) -> BTreeSet<usize> {
        let first = self.notes.len();
        let mut ends = Vec::with_capacity(open.len());
        for (i, stop) in open {
            let id = self.notes.len();
            let (on, n) = &mut self.events[i];
            *n = Some(id);
            let note = Held {
                start: on.tick,
                stop,
                key: (on.status & 15, on.data[0]),
                velocity: on.data[1],
                off: (0x80, 64),
                was: on.was.clone(),
            };
            ends.push((Among::Before, (note.end(), Some(id))));
            self.notes.push(note);
        }
        self.merge(ends);
        (first..self.notes.len()).collect()
    }
    /// Cut the notes that sound across any of these ticks.
    fn cut(&mut self, at: &BTreeSet<u64>) -> Result<()> {
        let mut new = Vec::new();
        // The part of each cut note that takes over its end.
        let mut last = BTreeMap::new();
        for id in 0..self.notes.len() {
            let mut whole = self.notes[id].clone();
            if whole.start == whole.stop {
                continue;
            }
            // The parts have lengths of their own.
            if at.range(whole.start + 1..whole.stop).next().is_some()
                && let Some(mut was) = whole.was.take()
            {
                was.length = None;
                whole.was = was.boxed();
                self.notes[id].was.clone_from(&whole.was);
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
            let Some((id, part)) = n.and_then(|n| Some((n, *last.get(&n)?))) else {
                continue;
            };
            match e.on() {
                true => e.was.clone_from(&self.notes[id].was),
                false => *n = Some(part),
            }
        }
        self.merge(new);
        Ok(())
    }
    /// Puts the events back into the track.
    pub fn write(mut self, doc: &mut Session, track: usize) -> Result<Vec<Held>> {
        let last = self.events.last().map_or(0, |(e, _)| e.tick);
        self.end.tick = self.end.tick.max(last);
        let mut left = BTreeSet::new();
        let mut events = Vec::with_capacity(self.events.len() + 1);
        let mut previous = 0;
        for (event, note) in self.events.into_iter().chain([(self.end, None)]) {
            left.extend(note);
            // A file can only count so far from one event to the next. Empty
            // text bridges what was taken out.
            let steps = (event.tick - previous).saturating_sub(1) / STEP;
            let steps = 1..=if steps <= MOST { steps } else { 0 };
            events.extend(steps.map(|i| Event {
                tick: previous + i * STEP,
                status: 0xff,
                meta: Some(1),
                data: vec![],
                was: None,
            }));
            previous = event.tick;
            events.push(event);
        }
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
        self.phrase(track, range, |_| true)
    }
    fn phrase(
        &self,
        track: usize,
        range: Range<u64>,
        meant: impl Fn(&Part) -> bool,
    ) -> Result<Phrase> {
        let score = Score::compile(self)?;
        let ticks = ticks(&score, &range)?;
        let midi = &self.tracks.get(track).ok_or("unknown track")?.midi;
        let ppq = midi.as_ref().map_or(0, |m| m.ppq);
        let sheet = Sheet::new(self, &score, track)?;
        let mut all = sheet.take(&ticks, ppq, meant);
        let lead = lead(&score, &range)?;
        all.frames = range.end - range.start;
        let mut last = (0, first_frame(&score, ticks.start, &range)?);
        for (e, _) in &all.events {
            if e.tick != last.0 {
                last = (e.tick, first_frame(&score, ticks.start + e.tick, &range)?);
            }
            all.spots.push(last.1);
        }
        // Time ahead of bar 1 has no ticks of its own.
        if lead > 0 {
            all.ticks += lead;
            all.events.iter_mut().for_each(|(e, _)| e.tick += lead);
            for n in &mut all.notes {
                (n.start, n.stop) = (n.start + lead, n.stop + lead);
            }
            let around = std::mem::take(&mut all.around).into_iter();
            all.around = around.map(|(t, own)| (t + lead, own)).collect();
        }
        Ok(all)
    }
    /// Whether a range lasts a whole tick or longer, and so can hold notes.
    pub fn holds_ticks(&self, range: &Range<u64>) -> Result<bool> {
        let score = Score::compile(self)?;
        let range = range.start.max(score.start())..range.end;
        if range.is_empty() {
            return Ok(false);
        }
        // The tick that a frame is in, how far in, and how long that tick is.
        let place = |frame: u64| {
            let next = first_tick(&score, frame.checked_add(1).ok_or(FAR)?)?;
            let tick = next
                .checked_sub(1)
                .ok_or("a frame ahead of the first tick")?;
            let at = score.frame_at_tick(tick)?;
            let long = score.frame_at_tick(next)? - at;
            Ok::<_, Box<dyn std::error::Error>>((tick, u128::from(frame - at), u128::from(long)))
        };
        let (from, to) = (place(range.start)?, place(range.end)?);
        Ok(match to.0.saturating_sub(from.0) {
            0 => false,
            1 => to.1 * from.2 >= from.1 * to.2,
            _ => true,
        })
    }
    /// The range that one copy takes up here. It is as long as the one it came
    /// from, unless the tempo differs.
    pub fn phrase_range(&self, at: u64, new: &Phrase) -> Result<Range<u64>> {
        let score = Score::compile(self)?;
        landing(&score, at, new)?;
        let stop = first_tick(&score, at)?.checked_add(new.ticks).ok_or(FAR)?;
        let end = at.checked_add(new.frames).ok_or(FAR)?;
        if at < score.start() {
            // Silence has no place in the bars there.
            return Ok(at..end);
        }
        Ok(match first_tick(&score, end)? == stop {
            true => at..end,
            false => at..score.frame_at_tick(stop)?,
        })
    }
    /// The controllers in this range, without notes. Volume and pan stand for
    /// the controllers of that name.
    pub fn copy_controllers(&self, track: usize, range: Range<u64>, what: Moves) -> Result<Phrase> {
        self.phrase(track, range, |(e, n)| n.is_none() && what.steers(e))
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
    /// Put the controllers of a copy in this range, as often as it takes to
    /// fill it, in place of others of their kinds. Unlike notes they keep their
    /// distance in time, as automation does, whatever the tempo is here.
    pub fn paste_controllers(
        &mut self,
        track: usize,
        range: Range<u64>,
        new: &Phrase,
    ) -> Result<bool> {
        self.plays_notes(track)?;
        let score = Score::compile(self)?;
        landing(&score, range.start, new)?;
        let ticks = ticks(&score, &range)?;
        let new = new.steering();
        let times = new.copies(range.end - range.start, new.frames)?;
        let mut placed = Vec::new();
        for n in 0..times {
            let at = range.start + n * new.frames;
            let first = first_tick(&score, at)?;
            for (i, spot) in new.spots.iter().enumerate() {
                if *spot < range.end - at {
                    let same = first.checked_add(new.events[i].0.tick);
                    // Never ahead of the one before it, as they can play at once.
                    let last = placed.last().map_or(0, |p: &(u64, usize)| p.0);
                    let tick = near_tick(&score, at + spot, &ticks, same)?;
                    placed.push((tick.max(last), i));
                }
            }
        }
        let kinds = placed.iter().map(|(_, i)| kind(&new.events[*i].0));
        let kinds = kinds.collect::<BTreeSet<_>>();
        self.sheets(&BTreeSet::from([track]), |_, sheet| {
            sheet.quiet(&ticks, |e| kinds.contains(&kind(e)));
            let mut same = (None, false);
            let events = placed.iter().map(|&(tick, i)| {
                let own = &new.events[i].0;
                if same.0 != Some((tick, own.tick)) {
                    let around = new.around.get(&own.tick);
                    same = (Some((tick, own.tick)), sheet.holds(tick, around));
                }
                let event = Event {
                    tick,
                    ..own.clone()
                };
                ((event, None), same.1.then_some(new.behind[i]))
            });
            let events = events.collect();
            sheet.add(vec![], events);
            Ok(())
        })
    }
    fn plays_notes(&self, track: usize) -> Result<()> {
        let track = self.tracks.get(track).ok_or("unknown track")?;
        match track.midi {
            Some(_) => Ok(()),
            None => Err(format!("{} is no MIDI track", track.name).into()),
        }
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
        let score = Score::compile(self)?;
        landing(&score, range.start, new)?;
        let ticks = ticks(&score, &range)?;
        let times = new.copies(ticks.end - ticks.start, new.ticks)?;
        let copies = (0..times).map(|n| {
            let at = ticks.start + n * new.ticks;
            let begins = new.events.iter().map(|x| new.begins(x));
            begins
                .map(|b| (b < ticks.end - at).then_some((at, 0)))
                .collect()
        });
        let copies = copies.collect::<Vec<_>>();
        let gone = (how == Paste::Replace).then_some(ticks);
        self.put(track, gone.as_slice(), new, &copies)
    }
    /// Put one copy on each of these tracks along with audio, in place of what
    /// is in this range. Every note is kept, also those that a slower tempo puts
    /// past its end, among what plays there.
    pub fn paste_once(
        &mut self,
        rows: &[(usize, &Phrase)],
        range: Range<u64>,
        how: Paste,
    ) -> Result<bool> {
        let score = Score::compile(self)?;
        // At a slower tempo it can lie inside a single tick.
        let ticks = first_tick(&score, range.start)?..first_tick(&score, range.end)?;
        let gone = (how == Paste::Replace).then_some(ticks);
        let all = rows.iter().map(|r| r.1).collect::<Vec<_>>();
        for new in &all {
            landing(&score, range.start, new)?;
        }
        let back = Phrase::together(&all, &score, &range)?;
        self.staged(|doc| {
            let mut changed = false;
            for (track, new) in rows {
                let copy = new.beside_audio(&score, &range, back)?;
                changed |= doc.put(*track, gone.as_slice(), new, &[copy])?;
            }
            Ok(changed)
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
        landing(&score, at, new)?;
        let from = first_tick(&score, at)?;
        let to = match at < score.start() {
            true => first_tick(&score, at.checked_add(new.frames).ok_or(FAR)?)?,
            false => from.checked_add(new.ticks).ok_or(FAR)?,
        };
        let gone = (how == Paste::Replace).then_some(from..to);
        self.put(track, gone.as_slice(), new, &[new.whole(from)])
    }
    /// Put the same on these tracks at each of these places, along with clips of notes.
    pub fn paste_passes(
        &mut self,
        rows: &[(usize, &Phrase)],
        passes: &[NotePass],
        how: Paste,
    ) -> Result<()> {
        let score = Score::compile(self)?;
        // A note just ahead of a range is not in it, however near its tick is.
        let ticks = passes.iter().map(|p| {
            let end = p.at.checked_add(p.notes).ok_or(FAR)?;
            Ok(first_tick(&score, p.at)?..first_tick(&score, end)?)
        });
        let ticks = ticks.collect::<Result<Vec<_>>>()?;
        let gone = if how == Paste::Replace {
            &ticks[..]
        } else {
            &[]
        };
        for (track, new) in rows {
            if let Some(first) = passes.first() {
                landing(&score, first.at, new)?;
            }
            let copies = ticks.iter().map(|t| new.whole(t.start));
            self.put(*track, gone, new, &copies.collect::<Vec<_>>())?;
        }
        Ok(())
    }
    /// Put in copies, each given as the places of all its events.
    fn put(
        &mut self,
        track: usize,
        gone: &[Range<u64>],
        new: &Phrase,
        copies: &[Vec<Place>],
    ) -> Result<bool> {
        self.plays_notes(track)?;
        // Not more than one edit may make.
        new.copies(copies.len() as u64, 1)?;
        self.sheets(&BTreeSet::from([track]), |ppq, sheet| {
            if ppq != new.ppq {
                return Err("the copied notes have another resolution".into());
            }
            gone.iter().for_each(|ticks| sheet.clear(ticks));
            let (mut notes, mut events) = (Vec::new(), Vec::new());
            for copy in copies {
                let mut ids = BTreeMap::new();
                // Whether the events at a tick are those it was copied from.
                let mut same = (None, false);
                let all = new.events.iter().zip(&new.behind).zip(copy);
                for (((e, note), behind), at) in all {
                    let Some((at, back)) = *at else { continue };
                    // What moves back starts at least as far in.
                    let place = |tick: u64| {
                        Ok::<_, Box<dyn std::error::Error>>(
                            tick.checked_add(at).ok_or(FAR)?.saturating_sub(back),
                        )
                    };
                    let mut id = None;
                    let tick = place(e.tick)?;
                    if let Some(note) = *note {
                        if let std::collections::btree_map::Entry::Vacant(e) = ids.entry(note) {
                            let own = &new.notes[note];
                            e.insert(notes.len());
                            notes.push(Held {
                                start: place(own.start)?,
                                stop: place(own.stop)?,
                                ..own.clone()
                            });
                        }
                        id = Some(ids[&note]);
                    }
                    if same.0 != Some((tick, e.tick)) {
                        let around = new.around.get(&e.tick);
                        same = (Some((tick, e.tick)), sheet.holds(tick, around));
                    }
                    let behind = same.1.then_some(*behind);
                    events.push(((Event { tick, ..e.clone() }, id), behind));
                }
            }
            // A note that moved can pass the end of another.
            events.sort_by_key(|x: &(Part, _)| x.0.0.tick);
            sheet.add(notes, events);
            Ok(())
        })
    }
    /// Remove the notes that start in this range and its controllers.
    pub fn clear_notes(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        close: Close,
    ) -> Result<bool> {
        let ticks = ticks(&Score::compile(self)?, &range)?;
        if close != Close::Leave {
            return self.slide_notes(tracks, range, 0, close);
        }
        self.sheets(tracks, |_, sheet| {
            sheet.clear(&ticks);
            Ok(())
        })
    }
    /// Move the notes that start from this range on by its length.
    pub fn open_notes(&mut self, tracks: &BTreeSet<usize>, range: Range<u64>) -> Result<bool> {
        ticks(&Score::compile(self)?, &range)?;
        let length = range.end - range.start;
        self.slide_notes(tracks, range.start..range.start, length, Close::Gap)
    }
    /// Clear this range, which may be empty, and leave time of this length in
    /// its place. What starts later moves, all of it equally far.
    pub fn slide_notes(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        length: u64,
        how: Close,
    ) -> Result<bool> {
        let score = Score::compile(self)?;
        let ticks = first_tick(&score, range.start)?..first_tick(&score, range.end)?;
        let was = score.frame_at_tick(ticks.end)?;
        let to = match how {
            Close::Leave => ticks.end,
            Close::Gap => {
                let start = range.start.max(score.start());
                first_tick(&score, start.checked_add(length).ok_or(FAR)?)?
            }
            Close::WithAudio => {
                let start = was - (range.end - range.start);
                // None of them moves ahead of bar 1.
                let to = start.checked_add(length).ok_or(FAR)?;
                score.tick_at_frame(to.max(score.start()))?
            }
        };
        let place = |t: u64| (t - ticks.end).checked_add(to).ok_or(FAR);
        self.sheets(tracks, |_, sheet| {
            sheet.clear(&ticks);
            if how == Close::WithAudio {
                for (e, _) in sheet.events.iter().filter(|x| sheet.moves(x, ticks.end)) {
                    let from = score.frame_at_tick(e.tick)? - (range.end - range.start);
                    let wanted = from.checked_add(length).ok_or(FAR)?;
                    if wanted < score.start() {
                        return Err(AHEAD.into());
                    }
                    let off = |tick| {
                        let at = score.frame_at_tick(tick)?;
                        Ok::<_, Box<dyn std::error::Error>>(at.abs_diff(wanted))
                    };
                    // No tick may be closer to the audio, but for places that
                    // are rounded to frames before and after.
                    if off(place(e.tick)?)? > off(score.tick_at_frame(wanted)?)? + 2 {
                        return Err(APART.into());
                    }
                }
            }
            sheet.shift(ticks.start, |t| match t < ticks.end {
                true => Some(t.min(to)),
                false => place(t).ok(),
            })
        })
    }
    /// Clear these ticks on these MIDI tracks, and give what begins later other
    /// places in the same order. Cues, lyrics and keys go along, and the key
    /// that counts behind these ticks still does, as do the controllers. The
    /// keys can stay as they are, or go along on every track.
    pub(super) fn slide_ticks(
        &mut self,
        ticks: Range<u64>,
        place: impl Fn(u64) -> Result<u64>,
        notes: &BTreeSet<usize>,
        keys: bool,
    ) -> Result<bool> {
        if keys {
            self.last_key(&ticks);
        }
        let tracks = (0..self.tracks.len()).filter(|&i| self.tracks[i].midi.is_some());
        let tracks = tracks.collect();
        let shows = self.tracks.iter().map(Track::shows_note_clips);
        let shows = shows.collect::<Vec<_>>();
        let score = Score::compile(self)?;
        self.carry_windows(notes, &ticks, &place, &score)?;
        self.each_sheet(&tracks, |i, _, sheet| {
            let notes = notes.contains(&i);
            if notes {
                sheet.clear_sounds(&ticks);
            }
            if notes && shows[i] {
                // What a clip holds ends where time was cut out of it.
                let cut = |n: &Held| n.start < ticks.start && ticks.contains(&n.stop);
                let own = sheet.notes.iter().enumerate().filter(|(_, n)| cut(n));
                let own = own.map(|(id, _)| id).collect::<BTreeSet<_>>();
                own.iter()
                    .for_each(|&id| sheet.notes[id].shorten(ticks.start));
                sheet.renew(&own);
            }
            let marks = |e: &Event| notes && is_mark(e);
            let events = &mut sheet.events;
            let key = |e: &Event| keys && is_key(e);
            let own = |t: &u64| ticks.contains(t);
            let last = events
                .iter()
                .rposition(|(e, _)| key(e) && e.tick <= ticks.end);
            let last = last.filter(|&i| own(&events[i].0.tick));
            if let Some(i) = last {
                events[i].0.tick = ticks.end;
            }
            events.retain(|(e, _)| !(marks(e) || key(e)) || !own(&e.tick));
            for (e, _) in events.iter_mut() {
                // The first key counts for new time ahead of it as well.
                if (marks(e) || key(e) && e.tick > 0) && e.tick >= ticks.end {
                    e.tick = place(e.tick)?;
                }
            }
            if !notes {
                sheet.events.sort_by_key(|(e, _)| e.tick);
                return Ok(());
            }
            // Controllers ahead of these ticks stay where they are.
            sheet.shift(ticks.start, |t| match t < ticks.end {
                _ if t < ticks.start => Some(t),
                true => Some(ticks.start),
                false => place(t).ok(),
            })
        })
    }
    /// Gives the notes of one track the ticks that are at their time by the clock of a new
    /// score, which the session has by now. No note that was heard goes silent by that.
    pub(super) fn hold_sheet(&mut self, i: usize, old: &Score, new: &Score) -> Result<()> {
        let place = song::held(old, new)?;
        self.carry_windows(&[i].into(), &(0..0), &place, old)?;
        let mut sheet = Sheet::new(self, old, i)?;
        let long = sheet.notes.iter().map(|n| n.start < n.stop);
        let long = long.collect::<Vec<_>>();
        // Which note each one of a score is, as they can change their order.
        let begun = |sheet: &Sheet| {
            let all = sheet.events.iter().filter(|(e, _)| e.on());
            all.map(|(_, n)| *n).collect::<Vec<_>>()
        };
        let first = begun(&sheet);
        for (e, _) in sheet.events.iter_mut().filter(|(e, _)| is_mark(e)) {
            e.tick = place(e.tick)?;
        }
        sheet.shift(0, |t| place(t).ok())?;
        let mut short = BTreeSet::new();
        for (n, note) in sheet.notes.iter_mut().enumerate() {
            if long[n] && note.stop <= note.start {
                note.stop = note.start + 1;
                short.insert(n);
            }
        }
        sheet.renew(&short);
        let last = begun(&sheet);
        let wanted = sheet.write(self, i)?;
        let name = self.tracks[i].name.clone();
        let after = Score::compile(self)?;
        let mut made = Sheet::new(self, &after, i)?.notes;
        made.sort();
        if made != wanted {
            return Err(format!("a note on {name} would lie inside another of its key").into());
        }
        let heard = |s: &Score, ids: &[Option<usize>]| {
            let all = s.notes[i].iter().zip(ids);
            let all = all.filter(|(n, _)| n.start < n.stop);
            all.map(|(_, id)| *id).collect::<BTreeSet<_>>()
        };
        if !heard(old, &first).is_subset(&heard(&after, &last)) {
            return Err(format!("a note on {name} would become too short to be heard").into());
        }
        Ok(())
    }
    /// Whether each note lasts any sample, but for those that start in these ticks on
    /// these tracks.
    pub(super) fn lasting(
        &self,
        but: &Range<u64>,
        cut: &BTreeSet<usize>,
    ) -> Result<Vec<Vec<bool>>> {
        let score = Score::compile(self)?;
        let tracks = self.tracks.iter().zip(&score.notes).enumerate();
        let tracks = tracks.map(|(i, (track, notes))| {
            let Some(midi) = &track.midi else {
                return vec![];
            };
            let notes = notes.iter();
            let gone = |n: &midi::Note| but.contains(&midi.events[n.on].tick);
            let notes = notes.filter(|n| !cut.contains(&i) || !gone(n));
            notes.map(|n| n.start < n.stop).collect()
        });
        Ok(tracks.collect())
    }
    /// Of the keys in these ticks leave only the one that counts behind them,
    /// whatever track it is on. At one tick the later track counts.
    fn last_key(&mut self, ticks: &Range<u64>) {
        let key = is_key;
        let mut last = None;
        for (i, track) in self.tracks.iter().enumerate() {
            let events = track.midi.iter().flat_map(|m| m.events.iter().enumerate());
            for (n, e) in events.filter(|(_, e)| key(e)) {
                let at = (ticks.start..=ticks.end).contains(&e.tick);
                if at && last.is_none_or(|l| (e.tick, i, n) > l) {
                    last = Some((e.tick, i, n));
                }
            }
        }
        let Some(last) = last else { return };
        for (i, track) in self.tracks.iter_mut().enumerate() {
            let Some(midi) = &mut track.midi else {
                continue;
            };
            let goes =
                |n: usize, e: &Event| key(e) && ticks.contains(&e.tick) && (e.tick, i, n) != last;
            if midi.events.iter().enumerate().any(|(n, e)| goes(n, e)) {
                let mut n = 0;
                Arc::make_mut(&mut midi.events).retain(|e| {
                    n += 1;
                    !goes(n - 1, e)
                });
            }
        }
    }
    /// Put the notes of a range behind it, this often, in place of what starts
    /// there or, with `shuffle`, ahead of it. Along with audio every copy begins
    /// where that of the audio does. Returns the range of the copies.
    pub fn repeat_notes(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        times: u32,
        shuffle: bool,
        audio: bool,
    ) -> Result<Range<u64>> {
        let score = Score::compile(self)?;
        let own = ticks(&score, &range)?;
        let times = u64::from(times);
        if times == 0 || times > MOST {
            return Err("choose how often to repeat".into());
        }
        let length = range.end - range.start;
        // A copy takes the time ahead of bar 1 along.
        let long = own.end - own.start + lead(&score, &range)?;
        let until = long.checked_mul(times).and_then(|n| n.checked_add(own.end));
        let until = until.ok_or(FAR)?;
        let end = match audio {
            true => length
                .checked_mul(times)
                .and_then(|n| n.checked_add(range.end)),
            // Several ticks can share a frame, and the last one belongs to it.
            false => {
                let last = score.frame_at_tick(until - 1)?.checked_add(1);
                last.map(|last| last.max(score.frame_at_tick(until).unwrap_or(last)))
            }
        };
        let after = range.end..end.ok_or(FAR)?;
        let copies = tracks
            .iter()
            .map(|&i| Ok((i, self.copy_notes(i, range.clone())?)));
        let copies = copies.collect::<Result<Vec<_>>>()?;
        for (_, new) in &copies {
            landing(&score, range.end, new)?;
        }
        self.staged(|doc| {
            if !audio {
                doc.sheets(tracks, |_, sheet| {
                    if !shuffle {
                        sheet.clear(&(own.end..until));
                        return Ok(());
                    }
                    sheet.shift(own.end, |t| match t < own.end {
                        true => Some(t),
                        false => t.checked_add(until - own.end),
                    })
                })?;
            } else if shuffle {
                let by = after.end - after.start;
                doc.slide_notes(tracks, range.end..range.end, by, Close::WithAudio)?;
            } else {
                doc.clear_notes(tracks, after.clone(), Close::Leave)?;
            }
            let all = copies.iter().map(|c| &c.1).collect::<Vec<_>>();
            for new in &all {
                // Before all of them are laid out.
                new.copies(times, 1)?;
            }
            let places = (0..times).filter(|_| audio).map(|n| {
                let at = range.end + n * length;
                let own = at..at + length;
                Ok((Phrase::together(&all, &score, &own)?, own))
            });
            let places = places.collect::<Result<Vec<_>>>()?;
            for (i, new) in &copies {
                let beside = places
                    .iter()
                    .map(|(back, own)| new.beside_audio(&score, own, *back));
                let whole = (0..times).filter(|_| !audio);
                let whole = whole.map(|n| Ok(new.whole(own.end + n * new.ticks)));
                let all = beside.chain(whole).collect::<Result<Vec<_>>>()?;
                doc.put(*i, &[], new, &all)?;
            }
            Ok(())
        })?;
        Ok(after)
    }
    /// Cut the notes that sound across any of these places in two, at the
    /// first tick from there on, where a range begins too.
    pub fn separate_notes(&mut self, tracks: &BTreeSet<usize>, at: &[u64]) -> Result<bool> {
        if at.is_empty() {
            return Err("choose where to separate first".into());
        }
        let score = Score::compile(self)?;
        let all = at.iter().map(|&at| first_tick(&score, at));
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
        self.each_sheet(tracks, |_, ppq, sheet| edit(ppq, sheet))
    }
    /// The same, told which track it is.
    pub(super) fn each_sheet(
        &mut self,
        tracks: &BTreeSet<usize>,
        mut edit: impl FnMut(usize, u16, &mut Sheet) -> Result<()>,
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
                edit(i, ppq, &mut sheet)?;
                wanted.push((i, sheet.write(doc, i)?));
            }
            let after = Score::compile(doc)?;
            for (i, notes) in wanted {
                // The pedal holds notes too.
                let peak = |s: &Score| sounding(&s.notes[i]);
                if peak(&after) > peak(&score).max(CHORD) {
                    let name = &doc.tracks[i].name;
                    return Err(format!("too many notes at once on {name}").into());
                }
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

/// The most notes that sound at once.
fn sounding(notes: &[midi::Note]) -> usize {
    let ends = notes.iter().flat_map(|n| [(n.start, 1i64), (n.stop, -1)]);
    let mut ends = ends.collect::<Vec<_>>();
    // Ends come first, so notes in a row do not overlap.
    ends.sort_unstable();
    let count = ends.iter().scan(0i64, |now, (_, by)| {
        *now += by;
        Some(*now)
    });
    count.max().unwrap_or(0) as usize
}
/// The tick of these that is played closest to a frame. Several can play at
/// once, and then it is this one if it is among them.
fn near_tick(score: &Score, frame: u64, ticks: &Range<u64>, same: Option<u64>) -> Result<u64> {
    let next = first_tick(score, frame)?.clamp(ticks.start, ticks.end - 1);
    let last = next.saturating_sub(1).max(ticks.start);
    let same = same.filter(|tick| ticks.contains(tick));
    let mut best = (u64::MAX, next);
    for tick in same.into_iter().chain([next, last]) {
        let far = score.frame_at_tick(tick)?.abs_diff(frame);
        if far < best.0 {
            best = (far, tick);
        }
    }
    Ok(best.1)
}
/// Refuse notes that would begin ahead of the first tick.
fn landing(score: &Score, at: u64, new: &Phrase) -> Result<()> {
    match at < score.start() && !new.is_empty() {
        true => Err(AHEAD.into()),
        false => Ok(()),
    }
}
/// The ticks that the part of a range ahead of bar 1 would have at its tempo.
pub(super) fn lead(score: &Score, range: &Range<u64>) -> Result<u64> {
    let ahead = score.start().saturating_sub(range.start);
    Ok(stretch::tick_of(score, score.start() - ahead)?
        .abs()
        .round() as u64)
}
/// How far into a range a tick is played.
fn first_frame(score: &Score, tick: u64, range: &Range<u64>) -> Result<u64> {
    Ok(score.frame_at_tick(tick)? - range.start)
}
/// The first tick that is played at this frame or later.
pub(super) fn first_tick(score: &Score, frame: u64) -> Result<u64> {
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
/// A cue, marker or lyric. A text at the very start is about the track.
pub(super) fn is_mark(e: &Event) -> bool {
    matches!(e.meta, Some(5..=7)) || e.meta == Some(1) && e.tick > 0
}
/// A key that can be read. Others are kept as they are.
pub(super) fn is_key(e: &Event) -> bool {
    e.meta == Some(0x59) && e.data.len() == 2
}
