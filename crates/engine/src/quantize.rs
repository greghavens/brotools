//! Notes and clips moved toward the lines of a grid that begins again with
//! every bar.
use super::*;
use midi::Score;
use performance::{Dice, Notes, PEDAL};
use phrases::Sheet;
use song::{Meter, meters};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Straight,
    Dotted,
    Triplet,
}
/// The lines to move to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    /// 1 for whole notes, up to 64.
    pub note: u8,
    pub kind: Shape,
    /// So many notes in the time of so many.
    pub tuplet: Option<(u8, u8)>,
    /// In ticks of the counter.
    pub offset: i64,
    /// In percent. 100 makes triplets of every other line, 300 is a whole step.
    pub swing: u16,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quantize {
    pub starts: bool,
    pub ends: bool,
    /// Move the other end of a note along, if only one is chosen.
    pub keep: bool,
    pub lines: Lines,
    /// Only what lies so near to a line, in percent of the area around it.
    pub include: Option<u8>,
    /// Only what does not.
    pub exclude: Option<u8>,
    /// How far to go, in percent.
    pub strength: u8,
    /// In percent, half of it ahead of the line and half behind it.
    pub random: u8,
}

impl Quantize {
    fn check(&self) -> Result<()> {
        let lines = &self.lines;
        let note = lines.note.is_power_of_two() && lines.note <= 64;
        let tuplet = lines.tuplet.is_none_or(|(n, of)| n > 0 && of > 0);
        if !note || !tuplet {
            return Err("choose a note value for the grid first".into());
        }
        let percent = |p: Option<u8>| p.is_none_or(|p| p <= 100);
        let near = percent(self.include) && percent(self.exclude);
        if lines.swing > 300 || !near || self.strength > 100 || self.random > 100 {
            return Err("a percentage of the quantization is out of range".into());
        }
        match lines.offset.unsigned_abs() <= 960_000 {
            true => Ok(()),
            false => Err("the offset of the grid is too large".into()),
        }
    }
}

/// A session's bars, with the lines in them. Places are in parts of a tick that
/// hold every line exactly, all on even ones.
struct Ruler {
    meters: BTreeMap<u64, Meter>,
    ppq: u16,
    /// Parts of a tick, of a 64th of one, and from line to line.
    tick: i128,
    fine: i128,
    step: i128,
    swing: i128,
    offset: i128,
}
/// A fixed seed per note makes preview, export preparation and Write agree.
pub(super) fn playback_grid(doc: &Session, p: MidiProperties) -> impl Fn(u64, u64) -> u64 + use<> {
    let to = Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines: Lines {
            note: p.grid,
            kind: Shape::Straight,
            tuplet: p.tuplet,
            offset: i64::from(p.grid_offset),
            swing: p.swing,
        },
        include: p.include,
        exclude: None,
        strength: p.strength,
        random: p.random,
    };
    let ruler = Ruler::new(doc, &to.lines);
    move |tick, seed| {
        let Some(line) = ruler.aim_tick(tick, &to) else {
            return tick;
        };
        let by = ruler.chance(&to, &mut Dice(seed)) as f64 / ruler.tick as f64;
        toward(tick, line, to.strength).saturating_add_signed(by.round() as i64)
    }
}
impl Ruler {
    fn new(doc: &Session, lines: &Lines) -> Self {
        let song = doc.gathered();
        let (more, less) = match lines.kind {
            Shape::Straight => (1, 1),
            Shape::Dotted => (3, 2),
            Shape::Triplet => (2, 3),
        };
        let (notes, of) = lines.tuplet.unwrap_or((1, 1));
        let ppq = i128::from(song.ppq);
        // A step is this many ticks, divided by `parts`.
        let long = 4 * ppq * more * i128::from(of);
        let parts = i128::from(lines.note) * less * i128::from(notes);
        let fine = parts * 600 * 960;
        Self {
            meters: meters(&song),
            ppq: song.ppq,
            tick: fine * 64,
            fine,
            step: long * 64 * 600 * 960,
            swing: long * 64 * 2 * 960 * i128::from(lines.swing),
            offset: i128::from(lines.offset) * ppq * 64 * parts * 600,
        }
    }
    /// The bar around a place, which a new meter can cut short. Ahead of the
    /// first bar there are more like it.
    fn bar(&self, place: i128) -> (i128, i128) {
        let tick = u64::try_from(place.div_euclid(self.tick)).unwrap_or(0);
        let own = self.meters.range(..=tick).next_back();
        let (at, meter) = own.map_or((0, Meter::default()), |(t, m)| (*t, *m));
        let at = i128::from(at) * self.tick;
        let long = i128::from(meter.bar(self.ppq)) * self.fine;
        let start = at + (place - at).div_euclid(long) * long;
        let next = match place < 0 {
            true => Some(0),
            false => self.meters.range(tick + 1..).next().map(|m| *m.0),
        };
        let next = next.map_or(i128::MAX, |t| i128::from(t) * self.tick);
        (start, next.min(start + long))
    }
    fn line(&self, bar: i128, n: i128) -> i128 {
        bar + n * self.step + n % 2 * self.swing + self.offset
    }
    /// The nearest line to a place, a later one if two are as near. None is
    /// ahead of `first`.
    fn near(&self, place: i128, first: i128) -> Option<i128> {
        let at = place - self.offset;
        let (start, end) = self.bar(at);
        // Swing brings a line as far as the next one.
        let around = |(start, end): (i128, i128), at: i128| {
            let last = (end - start + self.step - 1) / self.step - 1;
            let n = ((at - start) / self.step).clamp(0, last);
            let all = (n - 2).max(0)..=(n + 2).min(last);
            all.map(move |n| self.line(start, n))
        };
        let mut all = around((start, end), at).collect::<Vec<_>>();
        // Of a bar behind, the first line that is late enough.
        let mut ahead = end;
        loop {
            let bar = self.bar(ahead);
            all.extend(around(bar, ahead));
            if ahead + self.offset >= first {
                break;
            }
            ahead = bar.1;
        }
        // Swung lines can pass the end of their bar, and short bars behind it.
        let mut back = start;
        while back + self.swing > at - (end - start).max(self.step) {
            let bar = self.bar(back - 1);
            all.extend(around(bar, back - 1));
            back = bar.0;
        }
        let all = all.into_iter().filter(|line| *line >= first);
        all.min_by_key(|line| ((line - place).abs(), -line))
    }
    /// The line that something goes to, if it is meant to move.
    fn aim(&self, place: i128, first: i128, to: &Quantize) -> Option<i128> {
        let line = self.near(place, first)?;
        let far = (line - place).abs() * 200;
        let within = |percent: u8| far <= self.step * i128::from(percent);
        let out = to.include.is_some_and(|p| !within(p)) || to.exclude.is_some_and(within);
        (!out).then_some(line)
    }
    /// The same from tick to tick.
    fn aim_tick(&self, tick: u64, to: &Quantize) -> Option<u64> {
        let line = self.aim(i128::from(tick) * self.tick, 0, to)?;
        // Places between ticks are read from the next one on, as bars are.
        u64::try_from((line + self.tick - 1) / self.tick).ok()
    }
    /// Ticks from line to line, one at least.
    fn ticks(&self) -> u64 {
        u64::try_from((self.step / self.tick).max(1)).unwrap_or(u64::MAX)
    }
    /// How far chance moves something.
    fn chance(&self, to: &Quantize, dice: &mut Dice) -> i128 {
        match to.random {
            0 => 0,
            random => (dice.roll() * self.step as f64 * f64::from(random) / 200.) as i128,
        }
    }
}
/// A part of the way from here to there, to the nearest place.
pub(super) fn toward(from: u64, to: u64, strength: u8) -> u64 {
    let far = u128::from(from.abs_diff(to)) * u128::from(strength);
    let far = u64::try_from((far + 50) / 100).unwrap_or(u64::MAX);
    match to >= from {
        true => from.saturating_add(far),
        false => from.saturating_sub(far),
    }
}

/// The tick at which each note stops sounding, with the pedal.
fn silences(sheet: &Sheet) -> Vec<u64> {
    let mut stops = sheet.notes.iter().map(|n| n.stop).collect::<Vec<_>>();
    let mut down = [false; 16];
    let mut held: [Vec<usize>; 16] = Default::default();
    for (e, n) in &sheet.events {
        let channel = usize::from(e.status & 15);
        match (e.status >> 4, n) {
            (8 | 9, Some(n)) if !e.on() && down[channel] => held[channel].push(*n),
            (0xb, _) if e.data[0] == PEDAL => {
                down[channel] = e.data[1] >= 64;
                if !down[channel] {
                    for n in held[channel].drain(..) {
                        stops[n] = e.tick;
                    }
                }
            }
            _ => {}
        }
    }
    let last = sheet.events.last().map_or(0, |e| e.0.tick);
    for n in held.into_iter().flatten() {
        stops[n] = sheet.end.tick.max(last);
    }
    stops
}

/// Where notes begin and end.
type Spans = Vec<(u64, u64)>;
/// Where each note of a track is, and whether it is heard.
pub(super) fn heard(score: &Score, sheet: &Sheet) -> Result<(Spans, Vec<bool>)> {
    let all = sheet.notes.iter().zip(silences(sheet));
    let all = all.map(|(n, stop)| Ok(score.frame_at_tick(n.start)? < score.frame_at_tick(stop)?));
    let spans = sheet.notes.iter().map(|n| (n.start, n.stop));
    Ok((spans.collect(), all.collect::<Result<_>>()?))
}
/// Notes were moved from where they were. Of one key, ends give way to others where
/// they are `free` to, and a note goes back where nothing else will do. Returns how
/// many did, with those that were `held` already.
pub(super) fn settle(
    score: &Score,
    sheet: &mut Sheet,
    all: &BTreeSet<usize>,
    (old, before): (&Spans, &[bool]),
    mut free: BTreeSet<usize>,
    mut held: BTreeSet<usize>,
) -> Result<usize> {
    // The first end of a key is that of its first note, so none can
    // outlast a later one.
    loop {
        let mut order = (0..sheet.notes.len()).collect::<Vec<_>>();
        order.sort_by_key(|&n| {
            let note = &sheet.notes[n];
            (note.key, note.start, note.stop)
        });
        // The first end of the notes behind, and whose it is.
        let mut next: Option<((u8, u8), u64, usize)> = None;
        let mut stops = vec![];
        let mut back = BTreeSet::new();
        let moved = |sheet: &Sheet, n: usize| {
            let note = &sheet.notes[n];
            (note.start, note.stop) != old[n]
        };
        for &n in order.iter().rev() {
            let note = &sheet.notes[n];
            let behind = next.filter(|x| x.0 == note.key && x.1 < note.stop);
            match behind {
                Some((_, stop, other)) if free.contains(&n) => stops.push((n, stop, other)),
                // One of the two keeps its place for this end to stay.
                Some((_, _, other)) => {
                    back.extend([n, other].into_iter().find(|&n| moved(sheet, n)));
                }
                None => next = Some((note.key, note.stop, n)),
            }
        }
        if back.is_empty() {
            // Ends that meet at a tick can change places there, so only
            // the finished track tells what is heard.
            let mut made = sheet.clone();
            let mut other = BTreeMap::new();
            for (n, stop, whose) in stops {
                made.notes[n].stop = stop;
                other.insert(n, whose);
            }
            let stops = made.notes.iter().map(|n| n.stop).collect::<Vec<_>>();
            made.renew(all);
            let after = heard(score, &made)?.1;
            for n in (0..after.len()).filter(|&n| before[n] && !after[n]) {
                // Its own move, that of the one which cuts it short,
                // those that end with it, or all of its key.
                let own = [Some(n), other.get(&n).copied()].into_iter().flatten();
                if let Some(own) = own.into_iter().find(|&n| moved(sheet, n)) {
                    back.insert(own);
                    continue;
                }
                let key = sheet.notes[n].key;
                let same = |o: &usize| sheet.notes[*o].key == key && moved(sheet, *o);
                let beside = all.iter().copied().filter(same);
                let (tied, rest) = beside.partition::<Vec<_>, _>(|&o| stops[o] == stops[n]);
                back.extend(if tied.is_empty() { rest } else { tied });
            }
            if back.is_empty() {
                for (n, (note, stop)) in sheet.notes.iter_mut().zip(stops).enumerate() {
                    // Nothing is left of its move.
                    if note.stop != stop && (note.start, stop) == old[n] {
                        held.insert(n);
                    }
                    note.stop = stop;
                }
                return Ok(held.len());
            }
        }
        held.extend(&back);
        for n in back {
            (sheet.notes[n].start, sheet.notes[n].stop) = old[n];
            free.remove(&n);
        }
    }
}

impl Session {
    /// Move notes to the lines of a grid. Returns where they are now.
    pub fn quantize_notes(&mut self, notes: &Notes, to: &Quantize, seed: u64) -> Result<Notes> {
        Ok(self.quantize_counted(notes, to, seed)?.0)
    }
    /// Also tells how many notes stay as they were, although a line is near
    /// enough: another note of the key is in the way, or nothing would be left
    /// to hear.
    pub(super) fn quantize_counted(
        &mut self,
        notes: &Notes,
        to: &Quantize,
        seed: u64,
    ) -> Result<(Notes, usize)> {
        to.check()?;
        if !to.starts && !to.ends {
            return Err("choose note on or note off to quantize".into());
        }
        let ruler = Ruler::new(self, &to.lines);
        let mut dice = Dice(seed);
        let score = Score::compile(self)?;
        let mut stay = 0;
        let now = self.perform_on(notes, |_, _, sheet, all| {
            // The line, the place on the way to it and where chance puts that.
            let mut moved = |tick: u64| {
                let line = ruler.aim_tick(tick, to)?;
                let by = ruler.chance(to, &mut dice) as f64 / ruler.tick as f64;
                let place = toward(tick, line, to.strength);
                Some((line, place, place.saturating_add_signed(by.round() as i64)))
            };
            let (old, before) = heard(&score, sheet)?;
            // Notes whose ends can give way to others.
            let mut free = BTreeSet::new();
            let mut held = BTreeSet::new();
            for &n in all {
                let note = &mut sheet.notes[n];
                let long = note.stop - note.start;
                let start = to.starts.then(|| moved(note.start)).flatten();
                let stop = to.ends.then(|| moved(note.stop)).flatten();
                let far = "a note would go past the end of time";
                let (new, gives) = match (start, stop) {
                    (Some((_, _, start)), None) if to.keep && !to.ends => {
                        ((start, start.checked_add(long).ok_or(far)?), true)
                    }
                    (None, Some((_, _, stop))) if to.keep && !to.starts => {
                        // A note keeps its length and cannot begin ahead of all.
                        if stop < long && note.start == 0 {
                            held.insert(n);
                        }
                        let stop = stop.max(long);
                        ((stop - long, stop), true)
                    }
                    (Some(start), Some(stop)) => {
                        let new = match stop.2 > start.2 {
                            true => (start.2, stop.2),
                            // Both ends on one line would leave nothing to hear.
                            false if start.0 == stop.0 => {
                                (start.2, start.2.checked_add(ruler.ticks()).ok_or(far)?)
                            }
                            // Chance does not turn a note around.
                            false => (start.1, stop.1.max(start.1 + 1)),
                        };
                        (new, true)
                    }
                    // An end that is not meant to move does not make way.
                    (Some((_, _, start)), None) if start < note.stop => ((start, note.stop), false),
                    (None, Some((_, _, stop))) if stop > note.start => ((note.start, stop), true),
                    (None, None) => ((note.start, note.stop), false),
                    _ => {
                        held.insert(n);
                        ((note.start, note.stop), false)
                    }
                };
                (note.start, note.stop) = new;
                if gives {
                    free.insert(n);
                }
            }
            stay += settle(&score, sheet, all, (&old, &before), free, held)?;
            Ok(())
        })?;
        Ok((now, stay))
    }
    /// How far each clip goes to the lines of a grid, by its sync point if it
    /// has one.
    pub fn quantize_moves(&self, clips: &Clips, to: &Quantize, seed: u64) -> Result<ClipMoves> {
        to.check()?;
        let ruler = Ruler::new(self, &to.lines);
        let mut dice = Dice(seed);
        let clock = Score::compile(self)?.timing(self.sample_rate);
        let parts = ruler.tick.unsigned_abs();
        self.moves_to(clips, |at, ahead| {
            // A line that leaves room for what is ahead of a sync point.
            let first = clock.first_at(ahead, parts)?;
            let Some(line) = ruler.aim(clock.place(at, parts)?, first, to) else {
                return Ok(at);
            };
            let frame = clock.frame_at(line, parts)?.unwrap_or(0);
            let by = ruler.chance(to, &mut dice);
            let beside = clock.frame_at(line + by, parts)?.unwrap_or(0);
            let new = i128::from(toward(at, frame, to.strength));
            let new = new + i128::from(beside) - i128::from(frame);
            Ok(u64::try_from(new.max(ahead.into()))?)
        })
    }
    /// Where the sounds within clips on Elastic Audio tracks go, and how many stay
    /// although a line is near enough.
    pub fn quantize_events<T: AsRef<[Transient]>>(
        &self,
        area: (&Clips, &std::ops::Range<u64>),
        found: &BTreeMap<usize, Vec<Vec<T>>>,
        to: &Quantize,
        seed: u64,
    ) -> Result<(WarpMoves, usize)> {
        to.check()?;
        let ruler = Ruler::new(self, &to.lines);
        let mut dice = Dice(seed);
        let clock = Score::compile(self)?.timing(self.sample_rate);
        let parts = ruler.tick.unsigned_abs();
        self.events_to(area, found, |at| {
            let Some(line) = ruler.aim(clock.place(at, parts)?, 0, to) else {
                return Ok(None);
            };
            let frame = clock.frame_at(line, parts)?.unwrap_or(0);
            let by = ruler.chance(to, &mut dice);
            let beside = clock.frame_at(line + by, parts)?.unwrap_or(0);
            let new = i128::from(toward(at, frame, to.strength));
            let new = new + i128::from(beside) - i128::from(frame);
            Ok(Some((line, frame, u64::try_from(new.max(0))?)))
        })
    }
    pub fn quantize_audio(&mut self, clips: &Clips, to: &Quantize, seed: u64) -> Result<()> {
        self.displace_noted(&self.quantize_moves(clips, to, seed)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(note: u8) -> Lines {
        Lines {
            note,
            kind: Shape::Straight,
            tuplet: None,
            offset: 0,
            swing: 0,
        }
    }
    fn ruler(meters: &[(u64, u8, u8)], ppq: u16, lines: &Lines) -> Ruler {
        let mut track = Track::auxiliary("Keys".into());
        track.routing.auxiliary = false;
        let mut midi = midi::MidiTrack::empty(ppq, "Keys");
        let events = std::sync::Arc::make_mut(&mut midi.events);
        let mut end = events.pop().unwrap();
        for &(tick, beats, unit) in meters {
            events.push(midi::Event {
                tick,
                status: 0xff,
                meta: Some(0x58),
                data: vec![beats, unit.ilog2() as u8, 24, 8],
                was: None,
            });
            end.tick = tick;
        }
        events.push(end);
        track.midi = Some(midi);
        let doc = Session {
            version: 1,
            sample_rate: 48_000,
            locations: vec![],
            minimum_frames: None,
            tracks: vec![track],
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            song: None,
            split_stereo: false,
            bar_offset: 0,
        };
        Ruler::new(&doc, lines)
    }
    fn plain(lines: Lines) -> Quantize {
        Quantize {
            starts: true,
            ends: false,
            keep: false,
            lines,
            include: None,
            exclude: None,
            strength: 100,
            random: 0,
        }
    }
    #[test]
    fn lines_have_the_sizes_of_their_notes() {
        let to = |tick, lines: Lines| ruler(&[], 960, &lines).aim_tick(tick, &plain(lines));
        let of = |kind, note| Lines {
            kind,
            ..lines(note)
        };
        assert_eq!(to(250, lines(16)), Some(240));
        assert_eq!(to(360, lines(16)), Some(480), "a tie goes forward");
        assert_eq!(to(1_500, of(Shape::Dotted, 4)), Some(1_440));
        assert_eq!(to(330, of(Shape::Triplet, 8)), Some(320));
        // Five sixteenths in the time of four.
        let five = Lines {
            tuplet: Some((5, 4)),
            ..lines(16)
        };
        assert_eq!(to(200, five), Some(192));
        assert_eq!(to(380, five), Some(384));
        // The backbeats alone.
        let back = Lines {
            offset: 960,
            ..lines(2)
        };
        assert_eq!(to(100, back), Some(960));
        assert_eq!(to(2_000, back), Some(2_880));
        for (swing, at) in [(0, 480), (50, 560), (100, 640), (300, 960)] {
            let swung = Lines { swing, ..lines(8) };
            assert_eq!(to(at - 1, swung), Some(at), "{swing}");
            assert_eq!(to(1_921, swung), Some(1_920));
        }
    }
    #[test]
    fn only_what_is_near_or_far_enough_moves() {
        let quarter = lines(4);
        let ruler = ruler(&[], 960, &quarter);
        let mut to = plain(quarter);
        to.include = Some(50);
        assert_eq!(ruler.aim_tick(240, &to), Some(0));
        assert_eq!(ruler.aim_tick(241, &to), None);
        to = plain(quarter);
        to.exclude = Some(25);
        assert_eq!(ruler.aim_tick(120, &to), None);
        assert_eq!(ruler.aim_tick(121, &to), Some(0));
        assert_eq!(toward(121, 0, 50), 60);
        assert_eq!(toward(900, 960, 75), 945);
    }
    #[test]
    fn the_nearest_line_is_found_across_bars() {
        // Bars that whole and dotted notes do not fit, one of them cut short.
        let bars = [(0, 5, 8), (4_700, 7, 16), (10_000, 3, 4)];
        let mut dice = Dice(11);
        let mut roll = |n: u64| ((dice.roll() + 1.) / 2. * n as f64) as u64 % n;
        for _ in 0..3_000 {
            let own = Lines {
                note: 1 << roll(6),
                kind: [Shape::Straight, Shape::Dotted, Shape::Triplet][roll(3) as usize],
                tuplet: (roll(3) == 0).then(|| (1 + roll(9) as u8, 1 + roll(9) as u8)),
                offset: roll(3_000) as i64 - 1_500,
                swing: roll(301) as u16,
            };
            let ruler = ruler(&bars, 960, &own);
            let mut all = Vec::new();
            let mut start = -20_000 * ruler.tick;
            start = ruler.bar(start).0;
            while start < 40_000 * ruler.tick {
                let end = ruler.bar(start).1;
                let count = (end - start + ruler.step - 1) / ruler.step;
                all.extend((0..count).map(|n| ruler.line(start, n)));
                start = end;
            }
            for first in [0, -3_333 * ruler.tick] {
                all.retain(|line| *line >= first || first == 0);
                for _ in 0..5 {
                    let tick = roll(20_000);
                    let place = first + i128::from(tick) * ruler.tick + 12_345;
                    let own_lines = all.iter().filter(|line| **line >= first);
                    let near = own_lines.map(|line| (line - place).abs()).min();
                    let found = ruler.near(place, first).map(|line| (line - place).abs());
                    assert_eq!(found, near, "{tick} {own:?}");
                }
            }
        }
    }
}
