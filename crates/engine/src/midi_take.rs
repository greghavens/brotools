//! What a keyboard played, written into a MIDI track. A take never fails for
//! what was played or for what the track holds at the same keys.
use super::*;
use midi::{Event, Score};
use performance::Notes;
use phrases::{Held, Part, Sheet, first_tick, kind, sounds};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Those that hold notes: sustain, the middle one and hold 2.
const PEDALS: [u8; 3] = [64, 66, 69];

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
    /// Notes that ended ahead of bar 1 and are not in `played`.
    pub left_out: usize,
    /// Parts of the range where a take that merges replaces what is there.
    pub gone: Vec<Range<u64>>,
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
/// A new event and the frame at which it was played.
type Timed = (Part, i64);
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
/// What sets a kind at this tick before a note there depends on it, or before
/// a program takes the bank.
fn set_first(sheet: &Sheet, tick: u64) -> BTreeSet<Kind> {
    let from = sheet.events.partition_point(|x| x.0.tick < tick);
    let (mut played, mut chosen) = (BTreeSet::new(), BTreeSet::new());
    let mut all = BTreeSet::new();
    for x in sheet.events[from..].iter().take_while(|x| x.0.tick == tick) {
        let channel = x.0.status & 15;
        if x.0.meta.is_none() && is_note(x.0.status) {
            played.insert(channel);
        }
        let late = played.contains(&channel) || is_bank(&x.0) && chosen.contains(&channel);
        if steers(x) && !late {
            all.insert(kind(&x.0));
        }
        if x.0.status >> 4 == 0xc {
            chosen.insert(channel);
        }
    }
    all
}
fn is_bank(e: &Event) -> bool {
    e.status >> 4 == 0xb && matches!(e.data[0], 0 | 32)
}
/// The sound of a channel. A bank counts only once a program is chosen.
#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    /// For the next program.
    bank: [Option<u8>; 2],
    now: Option<([Option<u8>; 2], u8)>,
}
/// Instruments start with bank 0.
fn number(bank: [Option<u8>; 2]) -> [u8; 2] {
    bank.map(|b| b.unwrap_or(0))
}
/// The sound of every channel ahead of a tick.
fn voices(sheet: &Sheet, tick: u64) -> [Voice; 16] {
    let mut all = [Voice::default(); 16];
    for (e, _) in sheet.events.iter().take_while(|x| x.0.tick < tick) {
        let voice = &mut all[usize::from(e.status & 15)];
        if is_bank(e) {
            voice.bank[usize::from(e.data[0] == 32)] = Some(e.data[1]);
        } else if e.status >> 4 == 0xc {
            voice.now = Some((voice.bank, e.data[0]));
        }
    }
    all
}

/// The end of a note that waits for pedals.
struct Waits {
    note: usize,
    /// Its place among the new events.
    at: usize,
    /// Where the key was let go.
    near: u64,
    pedals: [u64; PEDALS.len()],
}
impl Waits {
    fn stop(&self, end: u64) -> u64 {
        let waits = self.pedals.into_iter().filter(|&p| p < end);
        waits.fold(self.near, u64::max).min(end)
    }
}

struct Writer<'a> {
    score: &'a Score,
    how: Overdub,
    /// Where wheels and pedals are.
    set: BTreeMap<Kind, Vec<u8>>,
    out: Written,
    /// The numbers of the notes that it wrote.
    own: BTreeSet<usize>,
    /// Ticks and channels where a part of the pass that was cleared begins with
    /// a value of its own.
    cleared: BTreeSet<(u64, u8)>,
    /// The ticks where such parts begin and end, and the frames meant. What was
    /// played before that frame can come to lie at the tick as well.
    edges: BTreeMap<u64, i64>,
}
impl Writer<'_> {
    fn turn(&mut self, bytes: [u8; 3]) {
        let e = event(0, bytes);
        if rest(kind(&e)).is_some() {
            self.set.insert(kind(&e), e.data);
        }
    }
    fn pass(&mut self, sheet: &mut Sheet, round: &Round, how: Overdub) -> Result<()> {
        self.cleared.clear();
        self.edges.clear();
        // A pass that replaces all it covers has no parts.
        let all = std::slice::from_ref(&round.range);
        self.how = match round.gone == all {
            true => Overdub::Replace,
            false => how,
        };
        self.round(sheet, round)
    }
    /// Take out what is there in a part of a pass that merges elsewhere. What
    /// the take has set by then counts on: what it `held` as the pass began, and
    /// what is `new`, where that has come to lie.
    fn clear(
        &mut self,
        sheet: &mut Sheet,
        held: &BTreeMap<Kind, Vec<u8>>,
        new: &[Timed],
        part: &Range<u64>,
        how: Overdub,
    ) -> Result<()> {
        let (room, _) = self.room(part)?;
        if room.is_empty() {
            return Ok(());
        }
        let edge = |frame: u64| i64::try_from(frame.max(self.score.start()));
        let (from, to) = (edge(part.start)?, edge(part.end)?);
        for (tick, frame) in [(room.start, from), (room.end, to)] {
            let last = self.edges.entry(tick).or_insert(frame);
            *last = frame.max(*last);
        }
        // The last value of each kind ahead of an edge, and when it was set.
        let own = |end: u64, edge: i64| {
            let all = held.iter().map(|x| (*x.0, (0, x.1.clone())));
            let mut all = all.collect::<BTreeMap<_, _>>();
            let ahead = |x: &&Timed| (x.0.0.tick, x.1) < (end, edge);
            for ((e, _), _) in new.iter().take_while(ahead).filter(|x| steers(&x.0)) {
                all.insert(kind(e), (e.tick, e.data.clone()));
            }
            all
        };
        let before = force(sheet, room.start);
        let now = own(room.start, from);
        let mut set = vec![];
        for (kind, (_, old)) in &before {
            if old.status >> 4 == 0xc || is_bank(old) {
                continue;
            }
            let data = now.get(kind).map(|x| x.1.clone()).or_else(|| rest(*kind));
            if let Some(data) = data.filter(|data| *data != old.data) {
                let event = Event {
                    tick: room.start,
                    data,
                    was: None,
                    ..old.clone()
                };
                set.push(((event, None), None));
            }
        }
        let was = (force(sheet, room.end), voices(sheet, room.end));
        let mut there = set_first(sheet, room.end);
        for (kind, (tick, _)) in own(room.end, to) {
            if kind.0 >> 4 == 0xc {
                // One of the track can have come after it.
                let last = before.get(&kind).map_or(0, |x| x.1.tick);
                if how != Overdub::Merge(Merge::Latch) && tick < room.start && tick < last {
                    continue;
                }
                there.extend([0, 32].map(|n| (0xb0 | kind.0 & 15, Some(n))));
            }
            there.insert(kind);
        }
        self.make_room(sheet, &room, room.end, &BTreeMap::new());
        let own = set.iter().map(|((e, _), _)| (e.tick, e.status & 15));
        self.cleared.extend(own);
        sheet.add(vec![], set);
        self.end(sheet, was, &there, room.end);
        Ok(())
    }
    /// The ticks of a range, and those that a pass over it can write to.
    fn room(&self, range: &Range<u64>) -> Result<(Range<u64>, Range<u64>)> {
        let from = range.start.max(self.score.start());
        if from >= range.end {
            return Ok((0..0, 0..0));
        }
        let room = first_tick(self.score, from)?..first_tick(self.score, range.end)?;
        // One between two ticks goes to the closest.
        let ticks = match room.is_empty() {
            true => {
                let near = self.score.tick_at_frame(from)?;
                near..near + 1
            }
            false => room.clone(),
        };
        Ok((room, ticks))
    }
    /// `was` is what counted at the end before anything was taken out.
    fn round(&mut self, sheet: &mut Sheet, round: &Round) -> Result<()> {
        let Range { start, end } = round.range;
        self.out.left_out += round.left_out;
        let from = start.max(self.score.start());
        let (room, ticks) = self.room(&round.range)?;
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
        // When it was struck, how, in which order, and how hard it is pressed.
        let mut down = BTreeMap::new();
        for (i, &(at, bytes)) in early.iter().enumerate() {
            let key = (bytes[0] & 15, bytes[1]);
            match bytes[0] >> 4 {
                8 | 9 => {
                    let gone = match bytes[2] {
                        1.. if bytes[0] >> 4 == 9 => down.insert(key, (at, bytes[2], i, None)),
                        _ => down.remove(&key),
                    };
                    let own = gone.is_some_and(|d| !inside(d.0, start));
                    self.out.left_out += usize::from(own);
                }
                0xa => {
                    if let Some(d) = down.get_mut(&key) {
                        d.3 = Some(bytes[2]);
                    }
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
        let was = (force(sheet, ticks.end), voices(sheet, ticks.end));
        // Pedals and wheels that are held count from the start.
        let mut held = self.set.clone();
        held.retain(|kind, data| rest(*kind).as_ref() != Some(data));
        let mut new = self.begin(&force(sheet, ticks.start), ticks.start);
        let mut notes = Vec::<Held>::new();
        // When each of the new events was played.
        let mut when = vec![];
        // The number of the note that each key plays.
        let mut on = BTreeMap::new();
        let mut down = down.into_iter().collect::<Vec<_>>();
        down.sort_by_key(|(_, d)| d.2);
        for (key, (_, velocity, _, pressure)) in down {
            on.insert(key, press(&mut notes, &mut new, key, ticks.start, velocity));
            if let Some(value) = pressure {
                let bytes = [0xa0 | key.0, key.1, value];
                new.push((event(ticks.start, bytes), None));
            }
        }
        // Where the last note of a channel ends that had to be made longer.
        let mut ends = [0; 16];
        // The earliest place for what comes behind each pedal that is pressed,
        // where that is in `new`, and what is taken out there again.
        let mut pedal = [[0; PEDALS.len()]; 16];
        let mut late: [[Vec<usize>; PEDALS.len()]; 16] = Default::default();
        let mut undone = BTreeSet::new();
        // The ends that have waited, and which of them wait for each pedal.
        let mut waiting: [[Vec<usize>; PEDALS.len()]; 16] = Default::default();
        let mut ended = Vec::<Waits>::new();
        // The last note of each key that was let go, and its end in `new`.
        let mut gone = BTreeMap::new();
        // Where the edges of cleared parts were meant, and the ticks they take.
        let mut edges = BTreeMap::new();
        if self.how != Overdub::Replace {
            for edge in round.gone.iter().flat_map(|part| [part.start, part.end]) {
                let edge = edge.max(self.score.start());
                edges.insert(i64::try_from(edge)?, first_tick(self.score, edge)?);
            }
        }
        // What is held counts from the start.
        let mut now = i64::try_from(from)?;
        for &(at, bytes) in played {
            when.resize(new.len(), now);
            now = at;
            let key = (bytes[0] & 15, bytes[1]);
            let channel = usize::from(key.0);
            // The closest tick, but none ahead of an edge that was there first.
            let near = self.score.tick_at_frame(u64::try_from(at)?)?;
            let edge = edges.range(..=at).next_back().map_or(0, |x| *x.1);
            let near = near.max(edge);
            let tick = near.clamp(ticks.start, ticks.end - 1);
            if !is_note(bytes[0]) {
                let mut tick = tick;
                let foot = PEDALS.iter().position(|p| *p == bytes[1]);
                let foot = foot.filter(|_| bytes[0] >> 4 == 0xb);
                if let Some(foot) = foot {
                    let (wait, all) = (&mut pedal[channel][foot], &mut late[channel][foot]);
                    if bytes[2] >= 64 {
                        let was = self.set.get(&(bytes[0], Some(bytes[1])));
                        if was.is_none_or(|data| data[1] < 64) {
                            // Or it would hold notes that were let go before.
                            *wait = ends[channel];
                        }
                        tick = tick.max(*wait);
                    } else {
                        // It goes up before it could go down.
                        undone.extend(all.drain(..).filter(|&i| new[i].0.tick > tick));
                        let never = std::mem::take(wait) > tick;
                        for i in waiting[channel][foot].drain(..) {
                            // What waited for it alone ends when it was let go.
                            if !never {
                                continue;
                            }
                            let end = &mut ended[i];
                            end.pedals[foot] = 0;
                            let least = self.least(notes[end.note].start)?;
                            let note = &mut notes[end.note];
                            note.stop = end.stop(ticks.end).max(least).min(note.stop);
                            new[end.at].0.tick = note.stop;
                        }
                    }
                    if tick < ticks.end {
                        all.push(new.len());
                    }
                }
                self.turn(bytes);
                if tick < ticks.end {
                    new.push((event(tick, bytes), None));
                }
                continue;
            }
            // Ends wait with the pedals. Strikes do not, or many short notes
            // would drive the channel further and further back.
            let strikes = bytes[0] >> 4 == 9 && bytes[2] > 0;
            if let Some(n) = on.remove(&key) {
                let off = match strikes {
                    true => (0x80, 64),
                    false => (bytes[0] & 0xf0, bytes[2]),
                };
                // It can last up to the end, where no other may begin.
                let stop = match strikes {
                    true => tick,
                    false => {
                        let end = Waits {
                            note: n,
                            at: new.len(),
                            near,
                            pedals: pedal[channel],
                        };
                        let stop = end.stop(ticks.end);
                        if stop > near {
                            for (all, wait) in waiting[channel].iter_mut().zip(end.pedals) {
                                if wait > near {
                                    all.push(ended.len());
                                }
                            }
                            ended.push(end);
                        }
                        stop
                    }
                };
                gone.insert(key, (n, new.len()));
                self.lift(&mut notes, &mut new, n, stop, off)?;
                let end = &mut ends[channel];
                *end = notes[n].stop.max(*end);
            }
            if strikes {
                if let Some((n, end)) = gone.remove(&key)
                    && notes[n].start < tick
                    && notes[n].stop > tick
                {
                    // It waited, but the key goes down once more.
                    notes[n].stop = tick.max(self.least(notes[n].start)?);
                    new[end].0.tick = notes[n].stop;
                }
                on.insert(key, press(&mut notes, &mut new, key, tick, bytes[2]));
            }
        }
        when.resize(new.len(), now);
        for n in on.into_values() {
            self.lift(&mut notes, &mut new, n, ticks.end, (0x80, 64))?;
        }
        self.out.notes += notes.len();
        when.resize(new.len(), i64::MAX);
        let new = new.into_iter().zip(when).enumerate();
        let new = new.filter(|(i, _)| !undone.contains(i)).map(|x| x.1);
        let mut new = new.collect::<Vec<Timed>>();
        // A channel that waits can be behind what others played after it.
        new.sort_by_key(|x| x.0.0.tick);
        let how = std::mem::replace(&mut self.how, Overdub::Replace);
        if how != Overdub::Replace {
            for part in &round.gone {
                self.clear(sheet, &held, &new, part, how)?;
            }
        }
        self.how = how;
        let there = set_first(sheet, ticks.end);
        let first = held.into_keys().map(|kind| (kind, ticks.start));
        let mut first = first.collect::<BTreeMap<_, _>>();
        for ((e, _), _) in new.iter().filter(|x| steers(&x.0)) {
            first.entry(kind(e)).or_insert(e.tick);
        }
        // What a cleared part begins with comes ahead of the take's own there.
        for (kind, tick) in &mut first {
            *tick += u64::from(self.cleared.contains(&(*tick, kind.0 & 15)));
        }
        self.make_room(sheet, &room, ticks.end, &first);
        let mut bounds = bounds(&new, notes.len());
        stay_between(sheet, &notes, &mut bounds);
        settle(self.score, sheet, &mut notes, &bounds)?;
        for ((e, n), _) in &mut new {
            if let Some(n) = *n {
                *e = if e.on() {
                    notes[n].on()
                } else {
                    notes[n].end()
                };
            }
        }
        let (mut new, ahead) = ends_first(new, &self.cleared, &self.edges);
        if self.how == Overdub::Merge(Merge::UntilNext) {
            new = again(sheet, new, &ahead);
        }
        let own = sheet.notes.len();
        let keys = notes.iter().map(|n| n.key).collect();
        let added = (own..own + notes.len()).collect();
        self.own.extend(own..own + notes.len());
        sheet.add(notes, new);
        // They get no end that would make them silent, nor pass a controller.
        sheet.order(&added, true, true);
        self.let_sound(sheet, own)?;
        sheet.read_ends(&keys);
        self.end(sheet, was, &there, ticks.end);
        Ok(())
    }
    /// The first end that lets a note be heard.
    fn least(&self, start: u64) -> Result<u64> {
        first_tick(self.score, self.score.frame_at_tick(start)? + 1)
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
        note.stop = tick.max(self.least(note.start)?);
        note.off = off;
        new.push((note.end(), Some(n)));
        Ok(())
    }
    /// A note of the track can stay behind a new one of its key and frame. Its
    /// end, which is the first, would leave the new one silent if it comes at
    /// once. Then the old one is silent too and can go ahead, unless a pedal
    /// holds it: then its end moves.
    fn let_sound(&self, sheet: &mut Sheet, own: usize) -> Result<()> {
        // For each key the first new strike of a frame, and the first tick
        // where an end lets it be heard.
        let mut first = BTreeMap::new();
        let mut open = BTreeMap::new();
        let (mut early, mut short) = (BTreeMap::new(), BTreeMap::new());
        let mut down = [[None; PEDALS.len()]; 16];
        for (i, (e, n)) in sheet.events.iter().enumerate() {
            let down = &mut down[usize::from(e.status & 15)];
            let Some(n) = *n else {
                let foot = PEDALS.iter().position(|p| e.data.first() == Some(p));
                if let Some(foot) = foot.filter(|_| e.meta.is_none() && e.status >> 4 == 0xb) {
                    let on = e.data[1] >= 64;
                    down[foot] = on.then(|| down[foot].unwrap_or(i));
                }
                continue;
            };
            let note = &sheet.notes[n];
            if !e.on() {
                if let Some((on, (at, least))) = open.remove(&n) {
                    // The middle pedal only holds what is down as it is pressed.
                    let [sustain, middle, hold] = *down;
                    if sustain.is_some() || hold.is_some() || middle.is_some_and(|i| i > on) {
                        short.insert(n, least);
                    } else {
                        early.insert(n, at);
                    }
                }
            } else if n >= own {
                if first
                    .get(&note.key)
                    .is_none_or(|x: &(usize, u64)| x.1 <= e.tick)
                {
                    first.insert(note.key, (i, self.least(e.tick)?));
                }
            } else if let Some(at) = first.get(&note.key).filter(|x| note.stop < x.1) {
                open.insert(n, (i, *at));
            }
        }
        let mut ahead = BTreeMap::<usize, Vec<Part>>::new();
        for (n, at) in &early {
            let start = sheet.events[*at].0.tick;
            let note = &mut sheet.notes[*n];
            if note.stop != start {
                (note.start, note.stop) = (start, start);
            }
            let pair = [(note.on(), Some(*n)), (note.end(), Some(*n))];
            ahead.entry(*at).or_default().extend(pair);
        }
        if !early.is_empty() {
            let old = std::mem::take(&mut sheet.events);
            for (i, x) in old.into_iter().enumerate() {
                sheet.events.extend(ahead.remove(&i).unwrap_or_default());
                if x.1.is_none_or(|n| !early.contains_key(&n)) {
                    sheet.events.push(x);
                }
            }
        }
        for (n, stop) in &short {
            sheet.notes[*n].shorten(*stop);
        }
        let short = short.into_keys().collect();
        // Their beginnings stay behind the programs they sound with.
        sheet.place(&short);
        sheet.order(&short, false, false);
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
    /// Take out what this take replaces: all in the room, or each kind from
    /// where the take first sets it.
    fn make_room(
        &self,
        sheet: &mut Sheet,
        room: &Range<u64>,
        end: u64,
        first: &BTreeMap<Kind, u64>,
    ) {
        let mut events = std::mem::take(&mut sheet.events);
        events.retain(|x| match self.how {
            Overdub::Replace => sets_up(&x.0) || !sheet.within(x, room),
            Overdub::Merge(Merge::Latch) => {
                let from = first.get(&kind(&x.0)).filter(|_| steers(x));
                from.is_none_or(|from| !(*from..end).contains(&x.0.tick))
            }
            Overdub::Merge(Merge::UntilNext) => true,
        });
        sheet.events = events;
    }
    /// What follows shall sound as it did before.
    fn end(
        &self,
        sheet: &mut Sheet,
        (was, sounds): (Force, [Voice; 16]),
        there: &BTreeSet<Kind>,
        tick: u64,
    ) {
        let next = self.how == Overdub::Merge(Merge::UntilNext);
        let now = force(sheet, tick);
        // The sounds come first, as a program can set other controllers.
        let mut back = BTreeMap::new();
        for (channel, now) in (0..16).zip(voices(sheet, tick)).filter(|_| !next) {
            let all = revoice(channel, sounds[usize::from(channel)], now, there);
            back.extend(
                all.into_iter()
                    .map(|(at, kind, data)| ((0, at, kind), data)),
            );
        }
        for kind in was.keys().chain(now.keys()) {
            let rest = rest(*kind);
            let sound = kind.0 >> 4 == 0xc || matches!(kind, (0xb0..=0xbf, Some(0 | 32)));
            if sound || next && rest.is_none() {
                continue;
            }
            let (at, data) = match (was.get(kind), rest) {
                (Some((at, e)), _) => (*at, e.data.clone()),
                (None, Some(rest)) => (usize::MAX, rest),
                // It was never set, so nobody knows what it was.
                (None, None) => continue,
            };
            if !there.contains(kind) && now.get(kind).is_none_or(|(_, e)| e.data != data) {
                back.insert((1, at, *kind), data);
            }
        }
        let back = back.into_iter().map(|((_, _, (status, _)), data)| {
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
/// The bank and program that bring a channel back to its sound, in order. What
/// is set there anyway is left out.
fn revoice(
    channel: u8,
    was: Voice,
    now: Voice,
    there: &BTreeSet<Kind>,
) -> Vec<(usize, Kind, Vec<u8>)> {
    let mut all = Vec::new();
    let mut bank = now.bank;
    let banks = [0, 32].map(|n| (0xb0 | channel, Some(n)));
    let program = (0xc0 | channel, None);
    let sounds = |v: Voice| v.now.map(|(bank, program)| (number(bank), program));
    if let Some((own, sound)) = was.now
        && sounds(was) != sounds(now)
        && !there.contains(&program)
    {
        for i in 0..2 {
            if own[i].or(bank[i]).is_some() {
                let value = own[i].unwrap_or(0);
                all.push((i, banks[i], vec![i as u8 * 32, value]));
                bank[i] = Some(value);
            }
        }
        all.push((2, program, vec![sound]));
    }
    for i in 0..2 {
        let value = was.bank[i].unwrap_or(0);
        if bank[i].unwrap_or(0) != value && !there.contains(&banks[i]) {
            all.push((3 + i, banks[i], vec![i as u8 * 32, value]));
        }
    }
    all
}
/// The tick of the last controller ahead of a note, and of the next one.
type Bounds = (Option<u64>, u64);
/// The ticks between which each note can begin without passing a controller of
/// the take.
fn bounds(new: &[Timed], count: usize) -> Vec<Bounds> {
    let mut all = vec![(None, u64::MAX); count];
    let mut last = None;
    for ((e, n), _) in new {
        match n {
            Some(n) if e.on() => all[*n].0 = last,
            Some(_) => {}
            None => last = Some(e.tick),
        }
    }
    let mut next = u64::MAX;
    for ((e, n), _) in new.iter().rev() {
        match n {
            Some(n) if e.on() => all[*n].1 = next,
            Some(_) => {}
            None => next = e.tick,
        }
    }
    all
}
/// Nor can it pass a controller of the track.
fn stay_between(sheet: &Sheet, notes: &[Held], bounds: &mut [Bounds]) {
    let all = sheet.events.iter().filter(|x| sounds(&x.0));
    let all = all.map(|(e, _)| (e.status & 15, e.tick));
    let all = all.collect::<BTreeSet<_>>();
    for (note, (last, next)) in notes.iter().zip(bounds) {
        let (channel, start) = (note.key.0, note.start);
        let ahead = all.range((channel, 0)..=(channel, start)).next_back();
        *last = ahead.map(|x| x.1).max(*last);
        let behind = all.range((channel, start)..=(channel, u64::MAX)).next();
        if let Some((_, tick)) = behind {
            *next = (*next).min(start.max(tick.saturating_sub(1)));
        }
    }
}
/// Behind all that a track has at a tick.
const LAST: usize = u32::MAX as usize;

/// Put the ends of notes ahead of all at their tick that makes no difference
/// to them, so that `add` can put them ahead of what is there. Pedals do make
/// one. Where they also hold what is struck at that tick, all that the channel
/// has goes behind what is there. So it does where a channel was `cleared`. At
/// the edge of a part, all that was played before it goes ahead: these are told
/// by their place in what is returned.
fn ends_first(
    mut new: Vec<Timed>,
    cleared: &BTreeSet<(u64, u8)>,
    edges: &BTreeMap<u64, i64>,
) -> (Vec<(Part, Option<usize>)>, BTreeSet<usize>) {
    new.sort_by_key(|x| x.0.0.tick);
    let mut all = Vec::with_capacity(new.len());
    let mut ahead = BTreeSet::new();
    for tick in new.chunk_by(|a, b| a.0.0.tick == b.0.0.tick) {
        let edge = edges.get(&tick[0].0.0.tick);
        let edge = edge.map_or(0, |edge| tick.iter().take_while(|x| x.1 < *edge).count());
        let (early, tick) = tick.split_at(edge);
        ahead.extend(all.len()..all.len() + edge);
        all.extend(early.iter().map(|x| (x.0.clone(), Some(0))));
        let Some(((e, _), _)) = tick.first() else {
            continue;
        };
        let at = e.tick;
        // For each channel: whether an end follows, and whether a pedal that
        // holds the keys that are down matters to it.
        let mut ends = [[false; 2]; 16];
        let mut first = vec![false; tick.len()];
        let mut behind = [false; 16];
        for (_, channel) in cleared.range((at, 0)..=(at, 15)) {
            behind[usize::from(*channel)] = true;
        }
        for (i, ((e, n), _)) in tick.iter().enumerate().rev() {
            let [end, held] = &mut ends[usize::from(e.status & 15)];
            if n.is_some() {
                behind[usize::from(e.status & 15)] |= e.on() && *held;
                first[i] = !e.on();
                *end |= !e.on();
            } else if e.status >> 4 == 0xb && matches!(e.data[0], 64 | 66 | 69 | 120..) {
                first[i] = *end;
                *held |= *end && !matches!(e.data[0], 64 | 69);
            }
        }
        for part in [true, false] {
            let goes = |(x, first): &(&Timed, &bool)| {
                (**first && !behind[usize::from(x.0.0.status & 15)]) == part
            };
            let own = tick.iter().zip(&first).filter(goes);
            // Without such a channel `add` finds the same places by itself.
            let place = if part { 0 } else { LAST };
            let place = (edge > 0 || behind.contains(&true)).then_some(place);
            all.extend(own.map(|x| (x.0.0.clone(), place)));
        }
    }
    (all, ahead)
}
/// Ends of notes go ahead of what is there at their tick, with the pedals that
/// matter to them. One that is there as well is set once more behind it, so
/// that the take counts as it does elsewhere. Those `ahead` were played before.
fn again(
    sheet: &Sheet,
    new: Vec<(Part, Option<usize>)>,
    ahead: &BTreeSet<usize>,
) -> Vec<(Part, Option<usize>)> {
    let mut last = BTreeMap::new();
    let mut set = BTreeMap::new();
    for (i, (x, behind)) in new.iter().enumerate() {
        if *behind == Some(LAST) || ahead.contains(&i) {
            continue;
        }
        if x.1.is_some() && !x.0.on() {
            last.insert(x.0.tick, i);
        } else if steers(x) {
            set.insert((x.0.tick, kind(&x.0)), i);
        }
    }
    let mut more = BTreeSet::new();
    for x in sheet.events.iter().filter(|x| steers(x)) {
        if let Some(last) = last.get(&x.0.tick)
            && let Some(own) = set.get(&(x.0.tick, kind(&x.0)))
            && own < last
        {
            more.insert((*last, *own));
        }
    }
    let mut all = Vec::with_capacity(new.len() + more.len());
    for (i, x) in new.iter().enumerate() {
        all.push(x.clone());
        let own = more.range((i, 0)..=(i, usize::MAX));
        all.extend(own.map(|x| {
            let (x, place) = &new[x.1];
            (x.clone(), place.map(|_| LAST))
        }));
    }
    all
}
/// Of two notes of one key the earlier one ends where the later one begins, as
/// on a keyboard. Those that begin in one frame are a tie, and all are heard.
/// Ends without a note, and notes without an end, would part the new ones.
fn settle(score: &Score, sheet: &mut Sheet, notes: &mut [Held], bounds: &[Bounds]) -> Result<()> {
    let mut own = BTreeMap::<_, Vec<usize>>::new();
    for (i, note) in notes.iter().enumerate() {
        own.entry(note.key).or_default().push(i);
    }
    let key = |e: &Event| (e.status & 15, e.data.first().copied().unwrap_or(0));
    let mut events = std::mem::take(&mut sheet.events);
    events.retain(|(e, n)| {
        if n.is_some() || !is_note(e.status) || e.on() {
            return true;
        }
        let Some(own) = own.get(&key(e)) else {
            return true;
        };
        let last = own.partition_point(|&i| notes[i].start <= e.tick);
        last == 0 || notes[own[last - 1]].stop < e.tick
    });
    let mut open = Vec::new();
    // The frame where the last note of a key began, and the last stop of those
    // that begin there.
    let mut tied = BTreeMap::new();
    for (i, (e, n)) in events.iter().enumerate().filter(|x| x.1.0.on()) {
        let Some(own) = own.get(&key(e)) else {
            continue;
        };
        let frame = score.frame_at_tick(e.tick)?;
        let last = tied.get(&key(e)).filter(|x: &&(u64, u64)| x.0 == frame);
        let last = last.map_or(0, |x| x.1);
        let stop = match n {
            Some(n) => sheet.notes[*n].stop,
            None => {
                // The first that does not begin in an earlier frame.
                let first = first_tick(score, frame)?;
                let next = own.partition_point(|&i| notes[i].start < first);
                let Some(&next) = own.get(next) else {
                    continue;
                };
                let next = &notes[next];
                let later = score.frame_at_tick(next.start)?;
                let stop = match later > frame {
                    // It is cut below, with the others, where that one begins.
                    true => first_tick(score, later + 1)?,
                    // No end goes ahead of that of an earlier note.
                    false => next.stop.max(last),
                };
                open.push((i, stop));
                stop
            }
        };
        tied.insert(key(e), (frame, stop.max(last)));
    }
    sheet.events = events;
    let ended = sheet.finish(open);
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
            let frame = score.frame_at_tick(note.start)?;
            let (first, next) = (first_tick(score, frame)?, first_tick(score, frame + 1)?);
            let start = |n: usize| sheet.notes[n].start;
            let ahead = old.partition_point(|&n| start(n) < first);
            let behind = old.partition_point(|&n| start(n) < next);
            if let Some(&next) = old.get(behind) {
                note.stop = note.stop.min(start(next));
            }
            // The first to begin is the first to end, so it goes between those
            // of its frame that end ahead of it and those that end behind it.
            let tied = &old[ahead..behind];
            let at = tied.partition_point(|&n| sheet.notes[n].stop <= note.stop);
            let mut to = note.start;
            if at > 0 {
                to = to.max(start(tied[at - 1]));
            }
            if let Some(&n) = tied.get(at) {
                to = to.min(start(n));
            }
            note.start = to.clamp(bounds[i].0.unwrap_or(0), bounds[i].1);
            // Those that began since the last one was struck.
            for &n in &old[from.min(ahead)..ahead] {
                if sheet.notes[n].stop > note.start {
                    sheet.notes[n].shorten(note.start);
                    cut.insert(n);
                }
            }
            from = ahead;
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
        Ok(self.write_take(track, take, how)?.0)
    }
    /// The same, with the notes of the take moved to the lines of a grid. What
    /// was there stays where it is, and Restore Performance brings back what was
    /// played. What cannot be moved is written as it was played, and the second
    /// value tells why.
    pub fn record_quantized(
        &mut self,
        track: usize,
        take: &[Round],
        how: Overdub,
        to: &Quantize,
        seed: u64,
    ) -> Result<(Written, Option<String>)> {
        let (out, notes) = self.write_take(track, take, how)?;
        if notes.is_empty() {
            return Ok((out, None));
        }
        let all = notes.len();
        let why = match self.quantize_counted(&notes, to, seed) {
            Ok((_, 0)) => None,
            Ok((_, 1)) => Some(format!(
                "1 of {all} notes stays as played, as the grid leaves no room for it"
            )),
            Ok((_, n)) => Some(format!(
                "{n} of {all} notes stay as played, as the grid leaves no room for them"
            )),
            Err(e) => Some(e.to_string()),
        };
        Ok((out, why))
    }
    /// Returns the notes of the take as well.
    fn write_take(
        &mut self,
        track: usize,
        take: &[Round],
        how: Overdub,
    ) -> Result<(Written, Notes)> {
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
            own: BTreeSet::new(),
            cleared: BTreeSet::new(),
            edges: BTreeMap::new(),
        };
        // Which of the strikes on the track are its own.
        let mut struck = BTreeSet::new();
        self.each_sheet(&BTreeSet::from([track]), |_, _, sheet| {
            let mut all = take.iter();
            all.try_for_each(|round| writer.pass(sheet, round, how))?;
            let on = sheet.events.iter().filter(|x| x.0.on()).enumerate();
            let on = on.filter(|(_, x)| x.1.is_some_and(|n| writer.own.contains(&n)));
            struck = on.map(|(i, _)| i).collect();
            Ok(())
        })?;
        // Filler can have come between them since.
        let midi = self.tracks[track].midi.as_ref();
        let events = midi.into_iter().flat_map(|m| m.events.iter()).enumerate();
        let on = events.filter(|(_, e)| e.on()).enumerate();
        let own = on.filter(|(i, _)| struck.contains(i));
        let notes = own.map(|(_, (at, _))| (track, at)).collect();
        Ok((writer.out, notes))
    }
}
