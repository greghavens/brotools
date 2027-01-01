//! Musical and clock positions, and the rulers above the tracks.
use super::*;
use brotools_engine::{
    midi::Score,
    timecode::{Film, Timecode},
};

/// Ticks in a quarter note on every counter, whatever the file uses.
const TICKS: u64 = 960;
/// The last tick and the last frame that anybody can type: hundreds of years, and
/// far from where sums stop working.
const LAST: u64 = 1 << 48;
const LAST_FRAME: u64 = 1 << 53;
/// Parts of a tick. The shortest beat is then whole at any resolution.
const FINE: u128 = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Units {
    #[default]
    Bars,
    Minutes,
    Timecode,
    Feet,
    Samples,
}
impl Units {
    pub const ALL: [(Self, &str); 5] = [
        (Self::Bars, "Bars|Beats"),
        (Self::Minutes, "Min:Secs"),
        (Self::Timecode, "Timecode"),
        (Self::Feet, "Feet+Frames"),
        (Self::Samples, "Samples"),
    ];
}

/// One time signature and the bar it begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Meter {
    tick: u64,
    /// Wider than ticks, as a bar can be shorter than one.
    bar: u128,
    pub beats: u8,
    pub unit: u32,
}
/// Bars and beats of a session. Without a tempo map it counts 4/4 at 120.
pub(super) struct Bars<'a> {
    score: &'a Score,
    rate: u32,
    ppq: u64,
    pub code: Timecode,
    pub film: Film,
    /// The number that the first bar has. Everything else counts from 1.
    first: i64,
    pub meters: Arc<[Meter]>,
}
/// The time signatures of a session. To find them, every event is looked at.
pub(super) struct Meters {
    ppq: u64,
    all: Arc<[Meter]>,
    /// What they were read from.
    song: Option<Arc<brotools_engine::Song>>,
    tracks: Vec<(u16, Arc<Vec<brotools_engine::midi::Event>>)>,
}
#[cfg(test)]
thread_local! {
    /// How often the events of a session were searched for time signatures.
    pub(super) static SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
impl Meters {
    pub fn read(doc: &Session) -> Self {
        #[cfg(test)]
        SEARCHED.set(SEARCHED.get() + 1);
        let mut ppq = TICKS;
        let mut found = std::collections::BTreeMap::from([(0, (4u8, 4u32))]);
        let song = doc.song.iter().map(|s| (s.ppq, &s.events));
        let tracks = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
        for (own, events) in song.chain(tracks.map(|m| (m.ppq, &*m.events))) {
            ppq = u64::from(own);
            for e in events.iter().filter(|e| e.meta == Some(0x58)) {
                // Beyond this no such note exists.
                found.insert(e.tick, (e.data[0], 1 << e.data[1].min(7)));
            }
        }
        let mut meters: Vec<Meter> = Vec::new();
        for (tick, (beats, unit)) in found {
            let bar = meters.last().map_or(1, |m| {
                // A signature inside a bar cuts that bar short.
                let more = (fine(tick) - fine(m.tick)).div_ceil(m.length(ppq));
                m.bar + more
            });
            meters.push(Meter {
                tick,
                bar,
                beats,
                unit,
            });
        }
        let tracks = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
        Self {
            ppq,
            all: meters.into(),
            song: doc.song.clone(),
            tracks: tracks.map(|m| (m.ppq, m.events.clone())).collect(),
        }
    }
    /// Whether the session still has the same events, without a look at them.
    pub fn fits(&self, doc: &Session) -> bool {
        let mut now = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
        let same = |(ppq, events): &(u16, Arc<Vec<_>>)| {
            now.next()
                .is_some_and(|m| m.ppq == *ppq && Arc::ptr_eq(&m.events, events))
        };
        // An edit of the tempo map makes another one, and all else shares it.
        let song = match (&self.song, &doc.song) {
            (Some(own), Some(now)) => Arc::ptr_eq(own, now),
            (own, now) => own.is_none() && now.is_none(),
        };
        song && self.tracks.iter().all(same) && now.next().is_none()
    }
}
impl<'a> Bars<'a> {
    pub fn new(doc: &Session, score: &'a Score) -> Self {
        Self::over(doc, score, &Meters::read(doc))
    }
    /// The same with time signatures that were read before.
    pub fn over(doc: &Session, score: &'a Score, meters: &Meters) -> Self {
        Self {
            score,
            rate: doc.sample_rate,
            ppq: meters.ppq,
            code: doc.timecode,
            film: doc.grouping.film,
            first: doc.first_bar(),
            meters: meters.all.clone(),
        }
    }
    pub fn rate(&self) -> u32 {
        self.rate
    }
    /// The number that a bar goes by.
    pub fn number(&self, bar: u64) -> i64 {
        numbered(self.first, bar)
    }
    /// The bar with a number.
    pub fn numbered(&self, number: i64) -> Option<u64> {
        let bar = number.checked_sub(self.first)?.checked_add(1)?;
        u64::try_from(bar).ok().filter(|b| *b > 0)
    }
    pub fn ppq(&self) -> u64 {
        self.ppq
    }
    /// Where a place goes that moves by this many ticks, given as a fraction,
    /// also ahead of the session. The first tempo also holds before the
    /// first bar. All of it is exact until the last rounding.
    pub fn reach(&self, at: u64, (many, parts): (u64, u32), later: bool) -> Option<i128> {
        if self.score.interpolates() {
            return self.score.curve_reach(at, many, parts, later);
        }
        let tempos = self.score.tempo_events();
        let own =
            |to: &dyn Fn(&(u64, u128, u32)) -> bool| tempos[tempos.partition_point(to).max(1) - 1];
        let (rate, parts) = (i128::from(self.rate), i128::from(parts));
        // A frame in the units of the clock, and the place since the first tick.
        let frame = i128::from(self.ppq) * 1_000_000;
        let first = i128::from(self.score.start()) * frame;
        let now = i128::from(at) * frame - first;
        let past = |base: u128| Some(i128::try_from(base).ok()? * rate);
        let (tick, base, tempo) = own(&|t| past(t.1).is_some_and(|p| p <= now));
        // In these parts of a tick the place and the distance are whole.
        let pace = i128::from(tempo) * rate;
        let whole = parts * pace;
        let by = i128::from(many).checked_mul(pace)?;
        let since = (now - past(base)?).checked_mul(parts)?;
        let place = i128::from(tick).checked_mul(whole)?.checked_add(since)?;
        let to = if later {
            place.checked_add(by)?
        } else {
            place - by
        };
        let (tick, base, tempo) = own(&|t| i128::from(t.0) * whole <= to);
        let since = (to - i128::from(tick) * whole).checked_mul(i128::from(tempo) * rate)?;
        let to = (first + past(base)?)
            .checked_mul(whole)?
            .checked_add(since)?;
        let unit = whole * frame;
        let (to, rest) = (to.div_euclid(unit), to.rem_euclid(unit));
        Some(to + i128::from(rest >= unit - rest))
    }
    /// Parts of a tick from here to the same place this many bars on or back,
    /// or to the end of a shorter bar. Before the first there are more like it,
    /// numbered down from zero.
    pub fn bars_away(&self, at: u64, by: u32, later: bool) -> (u64, u32) {
        let first = self.meters[0].length(self.ppq) as i128;
        let edge = |bar: i128| match u128::try_from(bar) {
            Ok(bar @ 1..) => self.edge(bar) as i128,
            _ => (bar - 1) * first,
        };
        let ahead = self.ahead(at);
        let (bar, place) = if ahead > 0 {
            let place = -(fine(ahead) as i128);
            (place.div_euclid(first) + 1, place)
        } else {
            let tick = self.tick(at);
            (self.bar(tick) as i128, fine(tick) as i128)
        };
        let by = i128::from(by);
        let to = if later { bar + by } else { bar - by };
        let there = (edge(to) + place - edge(bar)).min(edge(to + 1));
        (narrow((there - place).unsigned_abs()), FINE as u32)
    }
    /// Ticks from here to the first bar, to the nearest as behind it. The first
    /// tempo also holds before it.
    pub fn ahead(&self, frame: u64) -> u64 {
        let ahead = self.score.start().saturating_sub(frame);
        if ahead == 0 {
            return 0;
        }
        let tick = u128::from(self.score.tempo_events()[0].2) * u128::from(self.rate);
        let past = u128::from(ahead) * u128::from(self.ppq) * 1_000_000;
        narrow((past + tick / 2) / tick)
    }
    /// The frame of the tick closest to this one, also ahead of the first bar.
    pub fn whole(&self, frame: u64) -> u64 {
        match self.ahead(frame) {
            0 => self.frame(self.tick(frame)),
            ahead => self.before(ahead),
        }
    }
    /// The frame this many ticks ahead of the first bar.
    fn before(&self, ticks: u64) -> u64 {
        let own = |t: &(u64, u128, u32)| u128::from(t.2) * u128::from(self.rate);
        let past = self.score.tempo_events().first().map_or(0, own) * u128::from(ticks);
        let past = past / (u128::from(self.ppq) * 1_000_000);
        self.score.start().saturating_sub(narrow(past))
    }
    /// The last place that has a tick of its own. What lies beyond it can be seen,
    /// but nothing can be put there.
    pub const LAST: u64 = u64::MAX - 1;
    pub fn tick(&self, frame: u64) -> u64 {
        self.score.tick_at_frame(frame).unwrap_or_else(|_| {
            if self.score.has_clock() {
                // Later than any tick.
                return u64::MAX;
            }
            let second = u128::from(self.rate.max(1));
            let ticks = u128::from(frame) * u128::from(self.ppq) * 2;
            u64::try_from((ticks + second / 2) / second).unwrap_or(u64::MAX)
        })
    }
    pub fn frame(&self, tick: u64) -> u64 {
        self.score.frame_at_tick(tick).unwrap_or_else(|_| {
            if self.score.has_clock() {
                return u64::MAX;
            }
            let frames = u128::from(tick) * u128::from(self.rate) / (2 * u128::from(self.ppq));
            u64::try_from(frames).unwrap_or(u64::MAX)
        })
    }
    pub fn start(&self, meter: &Meter) -> u64 {
        self.frame(meter.tick)
    }
    /// The signature in force at a bar.
    fn meter(&self, bar: u128) -> &Meter {
        &self.meters[self.meters.partition_point(|m| m.bar <= bar).max(1) - 1]
    }
    /// Where a bar begins, in parts of a tick.
    fn edge(&self, bar: u128) -> u128 {
        let m = self.meter(bar);
        fine(m.tick) + bar.saturating_sub(m.bar) * m.length(self.ppq)
    }
    /// The bar that begins closest to a frame.
    pub fn near(&self, frame: u64) -> u64 {
        let bar = self.bar(self.tick(frame));
        let back = frame.saturating_sub(self.begins(bar));
        let nearer = self.begins(bar + 1).saturating_sub(frame) <= back;
        narrow(bar + u128::from(nearer))
    }
    pub fn first(&self, bar: u64) -> u64 {
        self.begins(bar.into())
    }
    fn begins(&self, bar: u128) -> u64 {
        self.frame(narrow(self.edge(bar).div_ceil(FINE)))
    }
    /// The bar at a tick.
    fn bar(&self, tick: u64) -> u128 {
        let m = &self.meters[self.meters.partition_point(|m| m.tick <= tick).max(1) - 1];
        m.bar + (fine(tick) - fine(m.tick)) / m.length(self.ppq)
    }
    /// The bar around a tick, from its first tick to the next bar's, or to the last
    /// tick there is.
    pub fn measure(&self, tick: u64) -> std::ops::Range<u64> {
        let bar = self.bar(tick);
        let first = |bar| narrow(self.edge(bar).div_ceil(FINE));
        let start = first(bar);
        start..first(bar + 1).max(start.saturating_add(1))
    }
    /// Bars, beats and ticks of a place that is given in ticks.
    pub fn written_tick(&self, tick: u64) -> String {
        let bar = self.bar(tick);
        let (beat, rest) = self.beats(self.meter(bar), fine(tick).saturating_sub(self.edge(bar)));
        format!("{bar}|{}|{rest:03}", beat.saturating_add(1))
    }
    /// The tick of a place written as bars, beats and ticks. Missing parts
    /// are the first beat and no ticks.
    pub fn read(&self, text: &str) -> Option<u64> {
        let mut parts = text.split(['|', ' ', '.']).map(|p| p.trim().parse::<u64>());
        let bar = parts.next()?.ok().filter(|b| *b > 0)?;
        let mut next = |other| parts.next().map_or(Some(other), |p| p.ok());
        let (beat, rest) = (next(1)?.checked_sub(1)?, next(0)?);
        let bar = u128::from(bar);
        let m = self.meter(bar);
        let beats = u128::from(beat) * m.beat(self.ppq);
        let rest = u128::from(rest) * u128::from(self.ppq) * FINE;
        // The first tick that is written like this.
        let at = self.edge(bar) + beats + rest.div_ceil(TICKS.into());
        u64::try_from(at.div_ceil(FINE))
            .ok()
            .filter(|t| self.holds(*t))
    }
    /// Whether a place can be worked with at all.
    pub fn holds(&self, tick: u64) -> bool {
        let frame = match self.score.has_clock() {
            true => self.score.frame_at_tick(tick).ok(),
            false => Some(self.frame(tick)),
        };
        tick <= LAST && frame.is_some_and(|f| f <= LAST_FRAME)
    }
    /// Whole beats and counter ticks in a distance under one signature.
    fn beats(&self, m: &Meter, distance: u128) -> (u64, u64) {
        let beat = m.beat(self.ppq);
        let rest = distance % beat * u128::from(TICKS) / (u128::from(self.ppq) * FINE);
        (narrow(distance / beat), narrow(rest))
    }
    pub fn place(&self, frame: u64) -> (u64, u64, u64) {
        let tick = self.tick(frame);
        let bar = self.bar(tick);
        let (beat, rest) = self.beats(self.meter(bar), fine(tick).saturating_sub(self.edge(bar)));
        (narrow(bar), beat.saturating_add(1), rest)
    }
    /// The same place one bar on or back, or the end of a shorter bar.
    pub fn turned(&self, frame: u64, forward: bool) -> u64 {
        let tick = self.tick(frame);
        let bar = self.bar(tick);
        if !forward && bar <= 1 {
            return 0;
        }
        let to = if forward { bar + 1 } else { bar - 1 };
        let place = self.edge(to) + (fine(tick).saturating_sub(self.edge(bar)));
        self.frame(narrow(place.min(self.edge(to + 1)).div_ceil(FINE)))
    }
    /// Whether tempo and meter stay the same between two frames. Tempos that
    /// were rounded to fit bars count as the same.
    pub fn even(&self, range: &std::ops::Range<u64>) -> bool {
        if self.score.changing_in(range) {
            return false;
        }
        let within = |tick: u64| {
            let at = self.frame(tick);
            range.start < at && at < range.end
        };
        let first = self.score.tempo_at_tick(self.tick(range.start));
        let own = self.score.tempo_events().into_iter();
        let own = own.filter(|t| within(t.0)).map(|t| t.2);
        let (least, most) = own.fold((first, first), |(a, b), t| (a.min(t), b.max(t)));
        // One right at the end can still cut the last bar short.
        let near = |tick: u64| within(tick) || self.frame(tick) == range.end;
        let mut meters = self.meters.windows(2).filter(|m| near(m[1].tick));
        most - least <= 2
            && meters.all(|m| {
                let long = fine(m[1].tick) - fine(m[0].tick);
                let whole = long.is_multiple_of(m[0].length(self.ppq));
                let same = (m[0].beats, m[0].unit) == (m[1].beats, m[1].unit);
                whole && (same || !within(m[1].tick))
            })
    }
    /// The signature in force at a frame.
    pub fn signature(&self, frame: u64) -> (u8, u32) {
        let m = self.meter(self.bar(self.tick(frame)));
        (m.beats, m.unit)
    }
    /// The last tick that falls on a frame or lies before it. The closest one
    /// can still be ahead, and others can share its frame.
    fn reached(&self, frame: u64) -> u64 {
        let near = self.tick(frame);
        let mut tick = near.saturating_sub(u64::from(self.frame(near) > frame));
        let more = |tick: u64, step| tick.checked_add(step).filter(|&t| self.frame(t) <= frame);
        let mut step = 1;
        while let Some(next) = more(tick, step) {
            (tick, step) = (next, step.saturating_mul(2));
        }
        while step > 1 {
            step /= 2;
            tick = more(tick, step).unwrap_or(tick);
        }
        tick
    }
    /// Beats of a bar, their unit, and microseconds of a quarter note, by the
    /// changes that have come at a frame.
    pub fn pace(&self, frame: u64) -> (u8, u32, u32) {
        let tick = self.reached(frame);
        let meter = self.meter(self.bar(tick));
        (meter.beats, meter.unit, self.score.tempo_at_tick(tick))
    }
    /// Beats of so many bars, and the frames they take, by the meter and the
    /// tempo of this place.
    pub fn lasting(&self, frame: u64, bars: u32) -> (u64, u64) {
        let (beats, unit, micros) = self.pace(frame);
        let beats = u64::from(bars) * u64::from(beats);
        let quarters = u128::from(beats) * 4;
        let time = quarters * u128::from(micros) * u128::from(self.rate);
        let whole = u128::from(unit.max(1)) * 1_000_000;
        (beats, narrow((time + whole / 2) / whole))
    }
    pub fn written(&self, frame: u64) -> String {
        let (bar, beat, tick) = self.place(frame);
        let bar = self.number(bar);
        format!("{bar}|{beat}|{tick:03}")
    }
    /// Bars that fit into a length, then what is left. It has no first bar.
    pub fn length(&self, from: u64, to: u64) -> String {
        let axis = self.axis(from);
        axis.length(axis.place(from), axis.place(to.max(from)))
    }
    /// The same between two ticks, whatever frames they fall on.
    pub fn length_ticks(&self, from: u64, to: u64) -> String {
        self.behind_start().length(fine(from), fine(to.max(from)))
    }
    /// The first tick that is this many bars, beats and ticks on, unless that is
    /// out of all bounds.
    pub fn on_ticks(&self, from: u64, [bars, beats, ticks]: [u64; 3]) -> Option<u64> {
        let axis = self.behind_start();
        let (from, bar) = (fine(from), self.bar(from));
        let to = bar + u128::from(bars);
        let (start, bar) = axis.along(to, from.saturating_sub(axis.edge(bar)));
        let beats = u128::from(beats) * axis.meter(bar).beat(self.ppq);
        let rest = u128::from(ticks) * u128::from(self.ppq) * FINE;
        let to = (start + beats + rest.div_ceil(TICKS.into())).div_ceil(FINE);
        u64::try_from(to).ok().filter(|t| self.holds(*t))
    }
    /// The bars alone, with none ahead of the first.
    fn behind_start(&self) -> Axis<'_, 'a> {
        Axis {
            bars: self,
            own: self.meters[0].length(self.ppq),
            more: 0,
            lead: 0,
        }
    }
    /// The frame of a place, whatever its bar has room for.
    pub fn at(&self, [bar, beat, tick]: [u64; 3]) -> u64 {
        let axis = self.axis(self.score.start());
        axis.onward(bar.into(), 0, beat.saturating_sub(1), tick)
    }
    /// The frame this many bars, beats and ticks on, which `length` tells.
    pub fn on(&self, from: u64, [bars, beats, ticks]: [u64; 3]) -> u64 {
        let axis = self.axis(from);
        let from = axis.place(from);
        let bar = axis.bar(from);
        axis.onward(
            bar + u128::from(bars),
            from.saturating_sub(axis.edge(bar)),
            beats,
            ticks,
        )
    }
    /// It begins at this frame or ahead of it.
    fn axis(&self, from: u64) -> Axis<'_, 'a> {
        let own = self.meters[0].length(self.ppq);
        let more = fine(self.ahead(from)).div_ceil(own);
        Axis {
            bars: self,
            own,
            more,
            lead: more * own,
        }
    }
    /// Bars in view, thinned so their numbers never touch.
    pub fn lines(&self, view: std::ops::Range<u64>, most: usize) -> Vec<(u64, u64)> {
        let bar = |frame| self.bar(self.tick(frame));
        let (first, last) = (bar(view.start), bar(view.end));
        let count = last.saturating_sub(first) + 1;
        let mut step = 1u128;
        while count / step > most.max(1) as u128 {
            step *= 2;
        }
        let from = first.saturating_sub(1) / step * step + 1;
        let every = (0..).map(|n: u128| from + n * step);
        every
            .take_while(|bar| *bar <= last)
            .map(|bar| (narrow(bar), self.begins(bar)))
            .collect()
    }
}
/// Parts of a tick across all bars. Ahead of the first there are more like it.
struct Axis<'b, 'a> {
    bars: &'b Bars<'a>,
    /// How long those are, how many, and all of them together.
    own: u128,
    more: u128,
    lead: u128,
}
impl Axis<'_, '_> {
    fn place(&self, frame: u64) -> u128 {
        (self.lead + fine(self.bars.tick(frame))).saturating_sub(fine(self.bars.ahead(frame)))
    }
    fn edge(&self, bar: u128) -> u128 {
        match bar.checked_sub(self.more) {
            Some(bar @ 1..) => self.lead + self.bars.edge(bar),
            _ => bar.saturating_sub(1) * self.own,
        }
    }
    fn bar(&self, place: u128) -> u128 {
        match place.checked_sub(self.lead) {
            Some(place) => self.more + self.bars.bar(narrow(place / FINE)),
            None => place / self.own + 1,
        }
    }
    fn meter(&self, bar: u128) -> &Meter {
        self.bars.meter(bar.saturating_sub(self.more))
    }
    /// Bars that fit between two places, then what is left.
    fn length(&self, from: u128, to: u128) -> String {
        let (first, last) = (self.bar(from), self.bar(to));
        let into = from.saturating_sub(self.edge(first));
        // The same place in a later bar, or the end of a shorter one.
        let along = |bar: u128| (self.edge(bar) + into).min(self.edge(bar + 1));
        let reached = if last > first && along(last) > to {
            last - 1
        } else {
            last
        };
        let left = to.saturating_sub(along(reached));
        // A shorter bar passes the rest on to the one behind it.
        let bar = reached + u128::from(along(reached) == self.edge(reached + 1));
        let (beats, ticks) = self.bars.beats(self.meter(bar), left);
        format!("{}|{beats}|{ticks:03}", reached.saturating_sub(first))
    }
    /// The place so far into a bar, and the bar it is in. A shorter bar passes
    /// the rest on to the one behind it.
    fn along(&self, bar: u128, into: u128) -> (u128, u128) {
        let (start, end) = (self.edge(bar) + into, self.edge(bar + 1));
        match start < end {
            true => (start, bar),
            false => (end, bar + 1),
        }
    }
    fn onward(&self, bar: u128, into: u128, beats: u64, ticks: u64) -> u64 {
        let (start, bar) = self.along(bar, into);
        let ppq = self.bars.ppq;
        let beat = u128::from(beats) * self.meter(bar).beat(ppq);
        let rest = u128::from(ticks) * u128::from(ppq) * FINE / u128::from(TICKS);
        let to = start + beat + rest;
        match to.checked_sub(self.lead) {
            Some(to) => self.bars.frame(narrow(to.div_ceil(FINE))),
            None => self.bars.before(narrow((self.lead - to) / FINE)),
        }
    }
}
impl Meter {
    fn beat(&self, ppq: u64) -> u128 {
        u128::from(ppq.max(1)) * 4 * FINE / u128::from(self.unit)
    }
    fn length(&self, ppq: u64) -> u128 {
        self.beat(ppq) * u128::from(self.beats.max(1))
    }
}
/// The number of a bar when the first one has this number.
pub(super) fn numbered(first: i64, bar: u64) -> i64 {
    first.saturating_add_unsigned(bar.saturating_sub(1))
}
fn fine(tick: u64) -> u128 {
    u128::from(tick) * FINE
}
fn narrow(n: u128) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

pub(super) fn minutes(frame: u64, rate: u32) -> String {
    let ms = u128::from(frame) * 1000 / u128::from(rate.max(1));
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}
pub(super) fn show(units: Units, frame: u64, bars: &Bars) -> String {
    match units {
        Units::Bars => bars.written(frame),
        Units::Minutes => minutes(frame, bars.rate),
        Units::Timecode => bars.code.show(frame, bars.rate),
        Units::Feet => Film::label(bars.film.at(frame, bars.rate)),
        Units::Samples => frame.to_string(),
    }
}
pub(super) fn show_length(units: Units, from: u64, to: u64, bars: &Bars) -> String {
    match units {
        Units::Bars => bars.length(from, to),
        Units::Feet => Film::label(bars.film.at(to, bars.rate) - bars.film.at(from, bars.rate)),
        // A length does not count from where the session starts.
        Units::Timecode => {
            let at = |sample| bars.code.at(sample, bars.rate);
            bars.code.rate.show(at(to) - at(from))
        }
        other => show(other, to.saturating_sub(from), bars),
    }
}
/// The frame of a place that is written like this. A length starts at zero.
pub(super) fn read(units: Units, text: &str, bars: &Bars) -> Option<u64> {
    match units {
        Units::Bars => Some(bars.at(beats::spot(text, bars).ok()?)),
        Units::Feet => bars.film.spot(Film::read(text)?, bars.rate),
        Units::Timecode => {
            let (code, day) = (bars.code, bars.code.rate.day());
            let frame = code.rate.read(text)?;
            // Past midnight, unless it is nearer to the time before the start.
            let next = (frame + day).saturating_sub(code.start) < day / 2;
            let frame = frame + if frame < code.start && next { day } else { 0 };
            code.spot(frame, bars.rate)
        }
        _ => edit_dialogs::read_length(units, text, 0, true, bars),
    }
}
/// Frame subdivisions, then whole feet. Anchor the spacing to reel zero
/// even if it is outside the visible session.
pub(super) fn feet(view: std::ops::Range<u64>, bars: &Bars, most: usize) -> Vec<(u64, String)> {
    let film = bars.film;
    let first = film.at(view.start, bars.rate);
    let last = film.at(view.end, bars.rate);
    let most = most.clamp(1, 4096) as i128;
    let mut step = 1i128;
    while (last - first) / step >= most {
        step *= 2;
    }
    let from = (first + step - 1).div_euclid(step);
    (from..=last.div_euclid(step))
        .filter_map(|i| {
            let frame = i * step;
            let sample = film.spot(frame, bars.rate)?;
            Some((sample, Film::label(frame)))
        })
        .collect()
}
/// Round timecodes in view. Those that drop frame skips give way to the next.
pub(super) fn timecodes(
    view: std::ops::Range<u64>,
    bars: &Bars,
    most: usize,
) -> Vec<(u64, String)> {
    let (code, rate, hz) = (bars.code, bars.code.rate, bars.rate);
    let (first, last) = (code.at(view.start, hz), code.at(view.end, hz));
    let most = most.max(1) as u64;
    let count = u64::from(rate.count());
    let place = |frame: u64| {
        let at = code.spot(frame, hz).filter(|_| frame <= last)?;
        Some((at, rate.show(frame)))
    };
    // Parts of a second that come out even.
    let mut parts = (1..count).filter(|n| count % n == 0);
    if let Some(step) = parts.find(|n| (last - first) / n <= most) {
        let even = |f: &u64| u64::from(rate.label(*f)[3]) % step == 0;
        return (first..=last).filter(even).filter_map(place).collect();
    }
    let (from, to) = (rate.second(first), rate.second(last));
    let steps = [1, 2, 5, 10, 30, 60, 300, 600, 3600, 10_800, 43_200];
    let fits = |n: &u64| (to - from) / n <= most;
    // Beyond a day, whole days, however long the timeline is.
    let days = || ((to - from) / most).div_ceil(86_400) * 86_400;
    let step = steps.into_iter().find(fits).unwrap_or_else(days);
    (from / step..=to / step)
        .filter_map(|k| place(rate.second_starts(k * step)?))
        .collect()
}
/// Round clock distances in view: whole seconds, or tenths when zoomed in.
pub(super) fn seconds(view: std::ops::Range<u64>, rate: u32, most: usize) -> Vec<(u64, String)> {
    // Wide enough for every time that fits a sample position.
    let rate = u128::from(rate.max(1));
    let (from, to) = (u128::from(view.start), u128::from(view.end.max(view.start)));
    let most = most.max(1) as u128;
    let steps = [
        (1, 1000),
        (1, 100),
        (1, 10),
        (1, 2),
        (1, 1),
        (2, 1),
        (5, 1),
        (10, 1),
        (30, 1),
        (60, 1),
        (300, 1),
        (600, 1),
        (3600, 1),
    ];
    let fits = |(n, d): &(u128, u128)| (to - from) * d / (rate * n) <= most;
    // Beyond that as many times ten hours as keep them apart.
    let long = || {
        (
            ((to - from) / (rate * most)).div_ceil(36_000).max(1) * 36_000,
            1,
        )
    };
    let (n, d) = steps.into_iter().find(fits).unwrap_or_else(long);
    let first = from * d / (rate * n);
    let last = to * d / (rate * n);
    (first..=last)
        .filter_map(|k| {
            let at = u64::try_from(k * n * rate / d).ok()?;
            let text = minutes(at.saturating_add(rate as u64 / 10_000), rate as u32);
            let short = if d == 1 {
                &text[..text.len() - 4]
            } else {
                &text
            };
            Some((at, short.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::midi::Event;

    fn session(signatures: &[(u64, u8, u8)]) -> Session {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        let mut doc = studio.doc.take().unwrap();
        let m = doc.tracks[0].midi.as_mut().unwrap();
        let events = std::sync::Arc::make_mut(&mut m.events);
        let last = signatures.last().map_or(0, |s| s.0);
        events.last_mut().unwrap().tick = last.max(100_000);
        for &(tick, beats, power) in signatures {
            let at = events.partition_point(|e| e.tick <= tick);
            let at = at.min(events.len() - 1);
            events.insert(
                at,
                Event {
                    tick,
                    status: 0xff,
                    meta: Some(0x58),
                    data: vec![beats, power, 24, 8],
                    was: None,
                },
            );
        }
        doc
    }
    #[test]
    fn a_stretch_is_even_without_changes_inside_it() {
        let ppq = u64::from(session(&[]).tracks[0].midi.as_ref().unwrap().ppq);
        // Quarter notes from where to where, and whether they are even.
        let of = |signs: &[(u64, u8, u8)], tempos: &[(u64, u32)], from: u64, to: u64| {
            let signs = signs.iter().map(|(at, b, u)| (at * ppq, *b, *u));
            let mut doc = session(&signs.collect::<Vec<_>>());
            let m = doc.tracks[0].midi.as_mut().unwrap();
            let events = std::sync::Arc::make_mut(&mut m.events);
            for (at, micros) in tempos {
                let n = events.partition_point(|e| e.tick <= at * ppq);
                let new = Event {
                    tick: at * ppq,
                    status: 0xff,
                    meta: Some(0x51),
                    data: micros.to_be_bytes()[1..].to_vec(),
                    was: None,
                };
                events.insert(n.min(events.len() - 1), new);
            }
            let score = Score::compile(&doc).unwrap();
            let bars = Bars::new(&doc, &score);
            bars.even(&(bars.frame(from * ppq)..bars.frame(to * ppq)))
        };
        assert!(of(&[], &[], 0, 32));
        // Half a bar faster and half a bar slower, as long as an even one.
        let there_and_back = [(0, 500_000), (8, 375_000), (10, 625_000), (12, 500_000)];
        assert!(!of(&[], &there_and_back, 0, 32));
        // Changes at both ends are not inside.
        assert!(of(&[], &there_and_back, 0, 8) && of(&[], &there_and_back, 8, 10));
        assert!(of(&[], &there_and_back, 12, 32));
        // Beats set by hand leave tempos that are a hair apart.
        assert!(of(&[], &[(0, 500_000), (3, 500_001)], 0, 32));
        // A meter that is another for one bar, and a bar that is cut short.
        assert!(!of(&[(0, 4, 2), (4, 3, 2), (7, 4, 2)], &[], 0, 15));
        assert!(of(&[(0, 4, 2), (4, 3, 2), (7, 4, 2)], &[], 4, 7));
        assert!(!of(&[(0, 4, 2), (6, 4, 2)], &[], 0, 14));
        assert!(of(&[(0, 4, 2), (8, 4, 2)], &[], 0, 16));
        // The same right at the end.
        assert!(!of(&[(0, 4, 2), (6, 3, 2)], &[], 0, 6));
        assert!(of(&[(0, 4, 2), (8, 3, 2)], &[], 0, 8));
    }
    #[test]
    fn a_length_ends_where_it_was_read() {
        let ppq = u64::from(session(&[]).tracks[0].midi.as_ref().unwrap().ppq);
        // Bars of four and two quarters, then six eighths.
        let sixth = [(0, 4, 2), (ppq * 4, 2, 2), (ppq * 6, 6, 3)];
        let doc = session(&sixth);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let (from, to) = (bars.at([1, 4, 0]), bars.at([3, 2, 0]));
        assert_eq!(bars.length(from, to), "1|1|000");
        assert_eq!(bars.on(from, [1, 1, 0]), to);
        // Here the second bar is cut short.
        let short = [(0, 4, 2), (ppq * 5, 6, 3), (ppq * 8, 3, 1)];
        for (signs, finer) in [(sixth, 1), (short, 1), (sixth, 4), (short, 4)] {
            let mut doc = session(&signs.map(|(tick, b, u)| (tick * finer, b, u)));
            let ppq = ppq * finer;
            doc.tracks[0].midi.as_mut().unwrap().ppq = ppq as u16;
            let score = Score::compile(&doc).unwrap();
            let bars = Bars::new(&doc, &score);
            for from in 0..20 {
                for to in from..60 {
                    let (from, to) = (bars.frame(from * ppq / 2), bars.frame(to * ppq / 2));
                    let long = beats::parts(&bars.length(from, to), [0; 3]).unwrap();
                    assert_eq!(bars.on(from, long), to, "{long:?}");
                    // The counter has 960 ticks. What lies between them is
                    // left out, as it is of every place.
                    if finer == 4 {
                        let odd = bars.frame(bars.tick(to) + 1);
                        assert_eq!(bars.length(from, odd), bars.length(from, to));
                    }
                }
            }
        }
    }
    #[test]
    fn a_length_ends_where_it_was_read_ahead_of_the_first_bar() {
        let ppq = u64::from(session(&[]).tracks[0].midi.as_ref().unwrap().ppq);
        for (start, number) in [(144_000, 0), (150_001, 0), (144_000, -8), (150_001, 41)] {
            // Bars of four, then of three.
            let mut doc = session(&[(0, 4, 2), (ppq * 4, 3, 2)]);
            let track = doc.tracks[0].midi.as_ref().unwrap();
            let events = track.events.iter().filter(|e| e.meta == Some(0x58));
            doc.song = Some(Arc::new(brotools_engine::Song {
                ppq: track.ppq,
                start,
                events: events.cloned().collect(),
                spread: vec![],
                was: vec![],
            }));
            // What the bars are called changes no length.
            doc.bar_offset = number;
            let score = Score::compile(&doc).unwrap();
            assert_eq!(score.start(), start);
            let bars = Bars::new(&doc, &score);
            if start == 144_000 {
                assert_eq!(bars.length(48_000, 240_000), "2|0|000");
                assert_eq!(bars.on(48_000, [2, 0, 0]), 240_000);
                assert_eq!(bars.on(48_000, [0, 1, 0]), 72_000);
            }
            let places = (0..60u64).map(|n| (start % 24_000) + n * 12_000);
            let places = places.collect::<Vec<_>>();
            for (n, &from) in places.iter().enumerate() {
                for &to in &places[n..] {
                    let long = beats::parts(&bars.length(from, to), [0; 3]).unwrap();
                    assert_eq!(bars.on(from, long), to, "{start} {from} {long:?}");
                }
            }
        }
    }
    #[test]
    fn typed_timecodes_pass_midnight() {
        use brotools_engine::timecode::Rate;
        let mut doc = session(&[]);
        let second = u64::from(doc.sample_rate);
        let score = Score::default();
        let rate = Rate::ALL[0].0;
        let mut at = |[h, m]: [u32; 2], text| {
            let start = rate.frame([h, m, 0, 0]).unwrap();
            doc.timecode = Timecode { rate, start };
            read(Units::Timecode, text, &Bars::new(&doc, &score))
        };
        let late = at([23, 59], "00:00:10:00").unwrap();
        assert!(late.abs_diff(70 * second) < second / 10, "{late}");
        assert_eq!(at([23, 59], "23:59:00:00"), Some(0));
        // These are ahead of the start, not a day behind it.
        assert_eq!(at([23, 59], "23:58:00:00"), None);
        assert_eq!(at([1, 0], "00:59:59:00"), None);
        assert_eq!(at([0, 0], "00:00:00:00"), Some(0));
    }
    #[test]
    fn film_rulers_and_counters_count_from_the_same_zero() {
        let mut doc = blank();
        let score = Default::default();
        doc.timecode.start = 108_000;
        doc.grouping.film.offset = -17;
        let bars = Bars::new(&doc, &score);
        assert_eq!(show(Units::Feet, 0, &bars), "-1+01");
        assert_eq!(show(Units::Feet, 34_000, &bars), "0+00");
        assert_eq!(read(Units::Feet, "-0+01", &bars), Some(32_000));
        assert_eq!(read(Units::Feet, "-1+02", &bars), None);
        assert_eq!(show_length(Units::Feet, 2_000, 36_000, &bars), "1+01");
        assert_eq!(
            feet(0..66_000, &bars, 4),
            [
                (2000, "-1+00".into()),
                (34_000, "0+00".into()),
                (66_000, "1+00".into())
            ]
        );
        for (sample, label) in feet(0..66000, &bars, 40) {
            assert_eq!(show(Units::Feet, sample, &bars), label);
            assert_eq!(read(Units::Feet, &label, &bars), Some(sample));
        }
    }
    #[test]
    fn timecodes_are_round_and_never_crowded() {
        use brotools_engine::timecode::Rate;
        let mut doc = session(&[]);
        let hz = doc.sample_rate;
        let second = u64::from(hz);
        for (rate, name) in Rate::ALL {
            // It passes midnight, a minute in.
            for start in [0, rate.day() - u64::from(rate.count()) * 60] {
                doc.timecode = Timecode { rate, start };
                let score = Score::default();
                let bars = Bars::new(&doc, &score);
                for from in [0, 59 * second, 3599 * second] {
                    for span in [1, second / 20, second, 90 * second, 86_400 * second] {
                        let marks = timecodes(from..from + span, &bars, 10);
                        assert!(marks.len() <= 12, "{name} {span}: {}", marks.len());
                        assert!(marks.is_sorted_by(|a, b| a.0 < b.0), "{name} {marks:?}");
                        for (at, word) in &marks {
                            assert_eq!(&doc.timecode.show(*at, hz), word, "{name}");
                        }
                        assert!(span < second || marks.len() > 1, "{name} {span}");
                    }
                }
            }
        }
        // A timeline of many centuries has no more marks than any other.
        let end = 100_000_000_000_000_000;
        let score = Score::default();
        assert!(timecodes(0..end, &Bars::new(&doc, &score), 20).len() <= 22);
        doc.timecode.rate = Rate::ALL[3].0;
        doc.timecode.start = 0;
        let bars = Bars::new(&doc, &score);
        let one = show_length(Units::Timecode, 3204, 4805, &bars);
        assert_eq!(one, "00:00:00:01");
        let rate = Rate::ALL[4].0;
        doc.timecode = Timecode { rate, start: 0 };
        let score = Score::default();
        let bars = Bars::new(&doc, &score);
        let marks = timecodes(0..180 * second, &bars, 3);
        let words = marks.iter().map(|m| &*m.1).collect::<Vec<_>>();
        assert_eq!(words, ["00:00:00;00", "00:01:00;02", "00:02:00;02"]);
        assert_eq!(
            show_length(Units::Timecode, second, second, &bars),
            "00:00:00;00"
        );
    }
    #[test]
    fn turning_a_bar_keeps_the_place_in_it() {
        // One bar of 4/4, then 3/4. Ticks are 480 to the beat at 120.
        let doc = session(&[(0, 4, 2), (1920, 3, 2)]);
        let score = Score::default();
        let bars = Bars::new(&doc, &score);
        let at = |tick| bars.frame(tick);
        assert_eq!(bars.signature(at(1919)), (4, 4));
        assert_eq!(bars.signature(at(1920)), (3, 4));
        assert_eq!(bars.turned(at(480), true), at(1920 + 480));
        assert_eq!(bars.turned(at(1920 + 480), false), at(480));
        // The fourth beat has no counterpart in three.
        assert_eq!(bars.turned(at(1440 + 240), true), at(1920 + 1440));
        assert_eq!(bars.turned(at(480), false), 0);
        assert_eq!(bars.turned(0, false), 0);
    }
    #[test]
    fn counts_from_bar_one_at_a_hundred_and_twenty() {
        let doc = session(&[]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let second = u64::from(doc.sample_rate);
        assert_eq!(bars.written(0), "1|1|000");
        assert_eq!(bars.written(second / 2), "1|2|000");
        assert_eq!(bars.written(second * 2), "2|1|000");
        assert_eq!(bars.written(second / 4), "1|1|480");
        assert_eq!(bars.length(0, second * 2), "1|0|000");
    }
    #[test]
    fn the_same_without_any_tempo_map() {
        let mut doc = session(&[]);
        doc.tracks.clear();
        let score = Score::default();
        let bars = Bars::new(&doc, &score);
        let second = u64::from(doc.sample_rate);
        assert_eq!(bars.written(second * 5 / 2), "2|2|000");
        assert_eq!(bars.first(3), second * 4);
    }
    #[test]
    fn a_new_signature_starts_a_new_bar() {
        let ppq = u64::from(session(&[]).tracks[0].midi.as_ref().unwrap().ppq);
        // Two bars of 4/4, then 6/8, whose beat is an eighth.
        let doc = session(&[(ppq * 8, 6, 3)]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let at = |quarters: u64| bars.frame(quarters * ppq);
        assert_eq!(bars.written(at(8)), "3|1|000");
        assert_eq!(bars.written(at(9)), "3|3|000");
        assert_eq!(bars.written(at(11)), "4|1|000");
        assert_eq!(bars.first(4), at(11));
    }
    #[test]
    fn lengths_follow_every_signature_they_cross() {
        let ppq = u64::from(session(&[]).tracks[0].midi.as_ref().unwrap().ppq);
        // A bar of 4/4, then 3/4, then 2/4 cutting the third bar short.
        let doc = session(&[(ppq * 4, 3, 2), (ppq * 8, 2, 2)]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let length = |a, b| bars.length(bars.frame(a * ppq), bars.frame(b * ppq));
        assert_eq!(length(0, 7), "2|0|000");
        assert_eq!(length(0, 8), "3|0|000");
        assert_eq!(length(0, 11), "4|1|000");
        assert_eq!(length(1, 5), "1|0|000");
        assert_eq!(length(1, 4), "0|3|000");
        assert_eq!(length(5, 5), "0|0|000");
    }
    /// Such times are in sessions from before there was a latest one.
    #[test]
    fn the_rulers_stay_in_order_as_far_as_time_goes() {
        let far = 1_000_000_000_000_000_000;
        // The clock, the length of a quarter, and the meter.
        for (ppq, micros, meter) in [
            (960u16, 1_000u32, (4, 2)),
            (1, 10, (1, 6)),
            (480, 1, (7, 3)),
        ] {
            let mut doc = session(&[(0, meter.0, meter.1)]);
            let m = doc.tracks[0].midi.as_mut().unwrap();
            m.ppq = ppq;
            let tempo = Event {
                tick: 0,
                status: 0xff,
                meta: Some(0x51),
                data: micros.to_be_bytes()[1..].to_vec(),
                was: None,
            };
            std::sync::Arc::make_mut(&mut m.events).insert(0, tempo);
            let score = Score::compile(&doc).unwrap();
            let bars = Bars::new(&doc, &score);
            let ends = [0, 1 << 53, far / 8 * 7, far, u64::MAX];
            let ticks = ends.map(|at| bars.tick(at));
            assert!(ticks.is_sorted(), "{ppq} {ticks:?}");
            // As far as ticks go, they keep to the tempo.
            let pace = u128::from(ppq) * 1_000_000;
            let wanted = |at: u64| u128::from(at) * pace / (48_000 * u128::from(micros));
            for (at, tick) in ends.into_iter().zip(ticks) {
                let wanted = u64::try_from(wanted(at)).unwrap_or(u64::MAX);
                assert!(tick.abs_diff(wanted) <= 1, "{at} {tick} {wanted}");
            }
            for pair in ends.windows(2) {
                assert!(bars.lines(pair[0]..pair[1], 20).len() <= 21);
                assert!(feet(pair[0]..pair[1], &bars, 20).len() <= 20);
                for (units, _) in Units::ALL {
                    show(units, pair[1], &bars);
                    show_length(units, pair[0], pair[1], &bars);
                }
                bars.near(pair[1]);
                bars.turned(pair[1], true);
                bars.turned(pair[1], false);
                bars.on(pair[1], [1, 1, 1]);
            }
        }
    }
    #[test]
    fn odd_resolutions_do_not_drift() {
        let mut doc = session(&[(0, 6, 3)]);
        let m = doc.tracks[0].midi.as_mut().unwrap();
        m.ppq = 101;
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        assert_eq!(bars.first(101), bars.frame(303 * 100));
        assert_eq!(bars.written(bars.frame(303 * 100)), "101|1|000");
        assert_eq!(bars.written(bars.frame(303 * 100 + 202)), "101|5|000");
    }
    #[test]
    fn lines_thin_out_and_stay_in_step() {
        let doc = session(&[]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let minute = u64::from(doc.sample_rate) * 60;
        let lines = bars.lines(0..minute, 10);
        assert!(lines.len() <= 11);
        assert_eq!(lines[0], (1, 0));
        assert_eq!((lines[1].0 - 1) % 4, 0);
        let marks = seconds(0..minute, doc.sample_rate, 10);
        assert_eq!(marks[1].1, "0:10");
    }
    #[test]
    fn a_ruler_has_few_marks_however_long_the_time_is() {
        for end in [
            1,
            48_000,
            1 << 40,
            1 << 53,
            1_000_000_000_000_000_000,
            u64::MAX,
        ] {
            for view in [0..end, end / 2..end] {
                let marks = seconds(view.clone(), 48_000, 20);
                assert!((1..=22).contains(&marks.len()), "{view:?} {}", marks.len());
                assert!(marks.windows(2).all(|m| m[0].0 < m[1].0));
                assert!(marks.last().unwrap().0 <= end);
            }
        }
    }
    #[test]
    fn a_clip_far_away_leaves_a_window_that_draws() -> Result<()> {
        let mut w = tools::tests::Window::new()?;
        for ruler in [&mut w.studio.show.samples, &mut w.studio.show.timecode] {
            *ruler = true;
        }
        // No edit takes it there, but an older session can have it.
        let mut doc = w.studio.doc.clone().unwrap();
        doc.tracks[0].clips[0].start = 1_000_000_000_000_000_000;
        w.studio
            .take_up(doc, w.studio.path.clone(), w.studio.pool.clone())?;
        assert!(w.clips(0)[0].0 > 1 << 59, "{}", w.studio.status);
        w.frame(vec![]);
        Ok(())
    }
}
