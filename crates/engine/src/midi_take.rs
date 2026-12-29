//! What a keyboard played, written into a MIDI track. A take never fails for
//! what was played or for what the track holds at the same keys.
use super::*;
use midi::{Event, Score};
use phrases::{Held, Part, Sheet, first_tick, kind};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// A message of one channel at a frame of the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Struck {
    pub frame: i64,
    pub bytes: [u8; 3],
}
/// One pass over a part of the timeline. What was played ahead of the range
/// comes first and tells which keys and pedals are down where it starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Round {
    pub range: Range<u64>,
    /// In the order it was played.
    pub played: Vec<Struck>,
}
/// What becomes of the notes and controllers that are there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overdub {
    Replace,
    Merge(Merge),
}
/// How long the last value of a controller counts in a merged take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Merge {
    /// Until recording ends, in place of what is there.
    #[default]
    Latch,
    /// Until the next value that is there.
    UntilNext,
}
/// What came of a take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub notes: usize,
    /// Notes that ended ahead of bar 1, where there is no place for them.
    pub left_out: usize,
}

type Kind = (u8, Option<u8>);
/// The last event of every kind ahead of a tick, with its number.
type Force = BTreeMap<Kind, (usize, Event)>;

fn event(tick: u64, [status, first, second]: [u8; 3]) -> Event {
    let data = match status >> 4 {
        0xc | 0xd => vec![first],
        _ => vec![first, second],
    };
    Event {
        tick,
        status,
        meta: None,
        data,
        was: None,
    }
}
fn is_note(status: u8) -> bool {
    matches!(status >> 4, 8 | 9)
}
/// Where the wheels, pedals and pressure go when they are let go.
fn rest((status, number): Kind) -> Option<Vec<u8>> {
    match (status >> 4, number) {
        (0xb, Some(n @ (1 | 64..=69))) => Some(vec![n, 0]),
        (0xd, _) => Some(vec![0]),
        (0xe, _) => Some(vec![0, 64]),
        _ => None,
    }
}
/// Numbered parameters, modes of a channel and system data. They set up an
/// instrument, and only mean something in their own order.
fn sets_up(e: &Event) -> bool {
    let number = e.data.first().copied().unwrap_or(0);
    e.status >> 4 == 0xf || e.status >> 4 == 0xb && matches!(number, 6 | 38 | 96..=101 | 120..)
}
/// Whether this value counts until the next one.
fn steers((e, note): &Part) -> bool {
    note.is_none() && e.meta.is_none() && !is_note(e.status) && !sets_up(e)
}
fn force(sheet: &Sheet, tick: u64) -> Force {
    let all = sheet.events.iter().enumerate();
    let all = all.take_while(|(_, x)| x.0.tick < tick);
    let all = all.filter(|(_, x)| steers(x));
    all.map(|(i, (e, _))| (kind(e), (i, e.clone()))).collect()
}
/// Bank and program, which belong together.
fn sounds(channel: u8) -> [Kind; 3] {
    let bank = 0xb0 | channel;
    [(bank, Some(0)), (bank, Some(32)), (0xc0 | channel, None)]
}

struct Writer<'a> {
    score: &'a Score,
    how: Overdub,
    /// Where wheels and pedals are.
    set: BTreeMap<Kind, Vec<u8>>,
    out: Written,
}
impl Writer<'_> {
    fn turn(&mut self, bytes: [u8; 3]) {
        let e = event(0, bytes);
        if rest(kind(&e)).is_some() {
            self.set.insert(kind(&e), e.data);
        }
    }
    fn round(&mut self, sheet: &mut Sheet, round: &Round) -> Result<()> {
        let Range { start, end } = round.range;
        let from = start.max(self.score.start());
        let ticks = match from < end {
            true => first_tick(self.score, from)?..first_tick(self.score, end)?,
            false => 0..0,
        };
        // Clocks of several keyboards can differ a little.
        let mut last = i64::MIN;
        let played = round.played.iter().map(|m| {
            last = last.max(m.frame);
            (last, m.bytes)
        });
        let inside = |at: i64, edge: u64| i128::from(at) < i128::from(edge);
        let played = played.filter(|m| inside(m.0, end)).collect::<Vec<_>>();
        let early = played.partition_point(|m| inside(m.0, from) || ticks.is_empty());
        let (early, played) = played.split_at(early);
        let mut down = BTreeMap::new();
        for &(at, bytes) in early {
            let key = (bytes[0] & 15, bytes[1]);
            match bytes[0] >> 4 {
                9 if bytes[2] > 0 => {
                    down.insert(key, (at, bytes[2]));
                }
                8 | 9 => {
                    let gone = down.remove(&key);
                    let own = gone.is_some_and(|(at, _)| !inside(at, start));
                    self.out.left_out += usize::from(own);
                }
                _ => self.turn(bytes),
            }
        }
        if ticks.is_empty() {
            let own = down.values().filter(|d| !inside(d.0, start));
            self.out.left_out += own.count();
            played.iter().for_each(|m| self.turn(m.1));
            return Ok(());
        }
        let was = force(sheet, ticks.end);
        let mut new = self.begin(&force(sheet, ticks.start), ticks.start);
        let mut notes = Vec::<Held>::new();
        // The number of the note that each key plays.
        let mut on = BTreeMap::new();
        for (key, (_, velocity)) in down {
            on.insert(key, press(&mut notes, &mut new, key, ticks.start, velocity));
        }
        for &(at, bytes) in played {
            let near = self.score.tick_at_frame(u64::try_from(at)?)?;
            let tick = near.clamp(ticks.start, ticks.end - 1);
            let key = (bytes[0] & 15, bytes[1]);
            if !is_note(bytes[0]) {
                self.turn(bytes);
                new.push((event(tick, bytes), None));
                continue;
            }
            let strikes = bytes[0] >> 4 == 9 && bytes[2] > 0;
            if let Some(n) = on.remove(&key) {
                let off = match strikes {
                    true => (0x80, 64),
                    false => (bytes[0] & 0xf0, bytes[2]),
                };
                // It can last up to the end, where no other may begin.
                let stop = if strikes { tick } else { near.min(ticks.end) };
                self.lift(&mut notes, &mut new, n, stop, off)?;
            }
            if strikes {
                on.insert(key, press(&mut notes, &mut new, key, tick, bytes[2]));
            }
        }
        for n in on.into_values() {
            self.lift(&mut notes, &mut new, n, ticks.end, (0x80, 64))?;
        }
        self.out.notes += notes.len();
        self.make_room(sheet, &ticks, &new);
        settle(sheet, &mut notes)?;
        for (e, n) in &mut new {
            if let Some(n) = n.filter(|_| !e.on()) {
                *e = notes[n].end();
            }
        }
        let own = sheet.notes.len();
        let count = notes.len();
        sheet.add(notes, new.into_iter().map(|x| (x, None)).collect());
        sheet.pair(&(own..own + count).collect());
        self.end(sheet, &was, ticks.end);
        Ok(())
    }
    /// End a note, but let it be heard.
    fn lift(
        &self,
        notes: &mut [Held],
        new: &mut Vec<Part>,
        n: usize,
        tick: u64,
        off: (u8, u8),
    ) -> Result<()> {
        let note = &mut notes[n];
        let least = self.score.frame_at_tick(note.start)? + 1;
        note.stop = tick.max(first_tick(self.score, least)?);
        note.off = off;
        new.push((note.end(), Some(n)));
        Ok(())
    }
    /// Wheels and pedals as they are at the beginning.
    fn begin(&self, was: &Force, tick: u64) -> Vec<Part> {
        let mut now = self.set.clone();
        if self.how == Overdub::Replace {
            for kind in was.keys() {
                if let Some(rest) = rest(*kind) {
                    now.entry(*kind).or_insert(rest);
                }
            }
        }
        let differs = |kind: Kind, data: &Vec<u8>| match was.get(&kind) {
            Some((_, e)) => e.data != *data,
            None => rest(kind).as_ref() != Some(data),
        };
        // One that rests says nothing about a merged take.
        let counts = |kind: Kind, data: &Vec<u8>| {
            self.how == Overdub::Replace || rest(kind).as_ref() != Some(data)
        };
        let now = now.into_iter();
        let now = now.filter(|(kind, data)| differs(*kind, data) && counts(*kind, data));
        let now = now.map(|((status, _), data)| {
            let second = data.get(1).copied().unwrap_or(0);
            (event(tick, [status, data[0], second]), None)
        });
        now.collect()
    }
    /// Take out what this take replaces.
    fn make_room(&self, sheet: &mut Sheet, ticks: &Range<u64>, new: &[Part]) {
        let mut first = BTreeMap::new();
        for (e, _) in new.iter().filter(|x| steers(x)) {
            first.entry(kind(e)).or_insert(e.tick);
        }
        let mut events = std::mem::take(&mut sheet.events);
        events.retain(|x| match self.how {
            Overdub::Replace => sets_up(&x.0) || !sheet.within(x, ticks),
            Overdub::Merge(Merge::Latch) => {
                let from = first.get(&kind(&x.0)).filter(|_| steers(x));
                from.is_none_or(|from| !(*from..ticks.end).contains(&x.0.tick))
            }
            Overdub::Merge(Merge::UntilNext) => true,
        });
        sheet.events = events;
    }
    /// What follows shall sound as it did before.
    fn end(&self, sheet: &mut Sheet, was: &Force, tick: u64) {
        let now = force(sheet, tick);
        let there = sheet
            .events
            .iter()
            .filter(|x| x.0.tick == tick && steers(x));
        let there = there.map(|x| kind(&x.0)).collect::<BTreeSet<_>>();
        let mut back = BTreeMap::new();
        for kind in was.keys().chain(now.keys()) {
            let old = was.get(kind);
            let rest = rest(*kind);
            if self.how == Overdub::Merge(Merge::UntilNext) && rest.is_none() {
                continue;
            }
            let (at, data) = match (old, rest) {
                (Some((at, e)), _) => (*at, e.data.clone()),
                (None, Some(rest)) => (usize::MAX, rest),
                // It was never set, so nobody knows what it was.
                (None, None) => continue,
            };
            if there.contains(kind) || now.get(kind).is_some_and(|(_, e)| e.data == data) {
                continue;
            }
            let own = sounds(kind.0 & 15);
            if own.contains(kind) {
                // A bank counts only with the program behind it.
                for kind in own.iter().filter(|kind| !there.contains(kind)) {
                    if let Some((at, e)) = was.get(kind) {
                        back.insert((*at, *kind), e.data.clone());
                    }
                }
            } else {
                back.insert((at, *kind), data);
            }
        }
        let back = back.into_iter().map(|((_, (status, _)), data)| {
            let event = Event {
                tick,
                status,
                meta: None,
                data,
                was: None,
            };
            ((event, None), Some(0))
        });
        sheet.add(vec![], back.collect());
    }
}
fn press(
    notes: &mut Vec<Held>,
    new: &mut Vec<Part>,
    key: (u8, u8),
    tick: u64,
    velocity: u8,
) -> usize {
    let note = Held {
        start: tick,
        stop: tick,
        key,
        velocity,
        off: (0x80, 64),
        was: None,
    };
    new.push((note.on(), Some(notes.len())));
    notes.push(note);
    notes.len() - 1
}
/// Of two notes of one key the earlier one ends where the later one begins, as
/// on a keyboard. Ends without a note, and notes without an end, would part
/// the new ones.
fn settle(sheet: &mut Sheet, notes: &mut [Held]) -> Result<()> {
    let mut own = BTreeMap::<_, Vec<usize>>::new();
    for (i, note) in notes.iter().enumerate() {
        own.entry(note.key).or_default().push(i);
    }
    let key = |e: &Event| (e.status & 15, e.data.first().copied().unwrap_or(0));
    let mut open = Vec::new();
    let mut events = std::mem::take(&mut sheet.events);
    events.retain(|(e, n)| {
        let Some(own) = own
            .get(&key(e))
            .filter(|_| n.is_none() && is_note(e.status))
        else {
            return true;
        };
        if e.on() {
            let next = own.partition_point(|&i| notes[i].start < e.tick);
            if let Some(&next) = own.get(next) {
                let next = &notes[next];
                let stop = if next.start > e.tick {
                    next.start
                } else {
                    next.stop
                };
                open.push((e.clone(), stop));
            }
            return true;
        }
        let last = own.partition_point(|&i| notes[i].start <= e.tick);
        last == 0 || notes[own[last - 1]].stop < e.tick
    });
    sheet.events = events;
    let open = open.into_iter();
    let ended = open.filter_map(|(e, stop)| sheet.finish(&e, stop));
    let ended = ended.collect::<BTreeSet<_>>();
    let there = sheet.events.iter().filter(|x| x.0.on());
    let mut old = BTreeMap::<_, Vec<usize>>::new();
    for n in there.filter_map(|x| x.1) {
        old.entry(sheet.notes[n].key).or_default().push(n);
    }
    let mut cut = BTreeSet::new();
    for (key, own) in own {
        let old = old.remove(&key).unwrap_or_default();
        let mut from = 0;
        for i in own {
            let note = &mut notes[i];
            // Those that began since the last one was struck.
            let ahead = old.partition_point(|&n| sheet.notes[n].start < note.start);
            for &n in &old[from..ahead] {
                if sheet.notes[n].stop > note.start {
                    sheet.notes[n].shorten(note.start);
                    cut.insert(n);
                }
            }
            from = ahead;
            let next = old.partition_point(|&n| sheet.notes[n].start <= note.start);
            if let Some(&next) = old.get(next) {
                note.stop = note.stop.min(sheet.notes[next].start);
            }
        }
    }
    sheet.renew(&cut);
    // Together, as several of a key can end at one tick now.
    sheet.pair(&(&ended | &cut));
    Ok(())
}

impl Session {
    /// Write a take into a MIDI track, one pass after the other. A key that was
    /// down where a pass starts begins there, and one that is still down where
    /// it ends ends there.
    pub fn record_midi(&mut self, track: usize, take: &[Round], how: Overdub) -> Result<Written> {
        let row = self.tracks.get(track).ok_or("unknown track")?;
        if row.midi.is_none() {
            return Err(format!("{} is no MIDI track", row.name).into());
        }
        let score = Score::compile(self)?;
        let mut writer = Writer {
            score: &score,
            how,
            set: BTreeMap::new(),
            out: Written::default(),
        };
        self.each_sheet(&BTreeSet::from([track]), |_, _, sheet| {
            let mut all = take.iter();
            all.try_for_each(|round| writer.round(sheet, round))
        })?;
        Ok(writer.out)
    }
}
