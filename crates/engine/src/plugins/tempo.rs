//! Musical time for plug-ins that follow the session. Where a frame lies in beats and
//! bars comes from that frame alone, never from what was played before it. All of it is
//! counted in whole numbers, so that a beat begins at its frame and not beside it.
use super::{Insert, Param, Spec};

/// The bars from one meter on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meter {
    /// Where it begins, and the beats and bars ahead of that.
    pub tick: u64,
    pub beats: u64,
    pub bars: u64,
    /// So many of these parts of a whole note, as a power of two, make a bar.
    pub count: u8,
    pub unit: u8,
    pub number: u32,
}
/// From this tick on the meter and tempo rule stay the same.
#[derive(Clone, Copy, Debug)]
pub struct Stretch {
    pub tick: u64,
    /// Microseconds up to there times the ticks of a quarter note.
    pub base: u128,
    /// Microseconds in a quarter note.
    pub tempo: u32,
    pub meter: Meter,
    pub(crate) curve: Option<crate::midi::Curve>,
}
/// All stretches of a session, in order and at least one.
#[derive(Clone, Debug)]
pub struct Map {
    /// The frame of the first tick, and frames in a second.
    pub start: i64,
    pub rate: u32,
    pub ppq: u16,
    pub all: Vec<Stretch>,
    /// The frame of the session that is counted as zero here.
    pub zero: i64,
}
impl PartialEq for Map {
    /// Everything lies where it does in the other, however fine the ticks of either are.
    fn eq(&self, other: &Self) -> bool {
        let [a, b] = [self, other].map(|m| u128::from(m.ppq));
        let alike = |(x, y): (&Stretch, &Stretch)| {
            let tick = |x: u64, y: u64| u128::from(x) * b == u128::from(y) * a;
            let bar = |m: &Meter| (m.beats, m.bars, m.count, m.unit);
            tick(x.tick, y.tick)
                && tick(x.meter.tick, y.meter.tick)
                && x.base * b == y.base * a
                && x.tempo == y.tempo
                && x.curve == y.curve
                && bar(&x.meter) == bar(&y.meter)
        };
        (self.start, self.rate, self.all.len()) == (other.start, other.rate, other.all.len())
            && self.all.iter().zip(&other.all).all(alike)
    }
}
impl Map {
    /// What a frame is worth, in the numbers that a stretch begins with times the rate.
    fn frame(&self) -> i128 {
        i128::from(self.ppq) * 1_000_000
    }
    fn begins(&self, s: &Stretch) -> i128 {
        s.base as i128 * i128::from(self.rate)
    }
    fn past(&self, frame: i64) -> i128 {
        (i128::from(frame) - i128::from(self.start)) * self.frame()
    }
    /// The stretch of a frame. What lies ahead of the first tick belongs to the first.
    pub fn stretch(&self, frame: i64) -> usize {
        let past = self.past(frame);
        let next = self.all.partition_point(|s| self.begins(s) <= past);
        next.saturating_sub(1)
    }
    /// The first frame of a stretch.
    pub fn first(&self, stretch: usize) -> Option<i64> {
        let begins = self.begins(self.all.get(stretch)?);
        let whole = (begins + self.frame() - 1).div_euclid(self.frame());
        i64::try_from(whole + i128::from(self.start)).ok()
    }
    /// Where this frame is, if each of the next lies so many frames further on.
    pub fn place(&self, frame: i64, step: i64) -> Place {
        let mut on = self.all[self.stretch(frame)];
        if let Some(curve) = on.curve {
            let bend = Bend {
                curve,
                rate: self.rate.max(1),
                elapsed: self.past(frame) - curve.base as i128 * i128::from(self.rate),
                step: self.frame() * i128::from(step),
            };
            let (tick, micros) = bend.at(0);
            on.tempo = micros.round() as u32;
            let past = i128::from(curve.tick) - i128::from(on.meter.tick);
            let quarter = i128::from(self.ppq) * PARTS;
            return Place {
                on,
                at: past * PARTS + tick,
                quarter,
                step: (bend.step as f64 * PARTS as f64 / f64::from(bend.rate) / micros).round()
                    as i128,
                bend: Some(bend),
            };
        }
        let tick = i128::from(on.tempo) * i128::from(self.rate);
        let ticks = i128::from(on.tick - on.meter.tick) * tick;
        Place {
            on,
            at: ticks + self.past(frame) - self.begins(&on),
            quarter: i128::from(self.ppq) * tick,
            step: self.frame() * i128::from(step),
            bend: None,
        }
    }
    /// The same map for what counts its frames from this one on.
    pub fn from(&self, frame: i64) -> Self {
        Self {
            start: self.start - frame,
            zero: self.zero + frame,
            ..self.clone()
        }
    }
    /// The frames at which that changes.
    pub fn changes(&self) -> impl Iterator<Item = i64> + '_ {
        (1..self.all.len()).filter_map(|n| self.first(n))
    }
}
// A fixed unit lets a synchronized oscillator resume at exactly the
// same phase regardless of how the host divides the audio into blocks.
const PARTS: i128 = 1 << 32;
#[derive(Clone, Copy, Debug)]
struct Bend {
    curve: crate::midi::Curve,
    elapsed: i128,
    rate: u32,
    step: i128,
}
impl Bend {
    fn at(self, after: u32) -> (i128, f64) {
        let elapsed = self.elapsed + self.step * i128::from(after);
        let time = elapsed as f64 / f64::from(self.rate);
        let tick = if elapsed < 0 {
            time / self.curve.micros(0.)
        } else {
            self.curve.ticks(time)
        };
        (
            (tick * PARTS as f64).round() as i128,
            self.curve.micros(tick),
        )
    }
}
/// A frame in its stretch, in parts of a tick behind the beginning of its meter.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub on: Stretch,
    bend: Option<Bend>,
    at: i128,
    quarter: i128,
    step: i128,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    /// A note of which so many make a quarter.
    Parts(u8),
    Beats(u8),
    Bars(u8),
}
/// Where the session is as a plug-in of others gets a sample, and what goes on there.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    place: Place,
    ppq: u16,
    frame: i64,
    plays: bool,
    records: bool,
    /// A hand moves the sound.
    hand: bool,
    /// Where a loop begins and ends, in frames and in quarter notes.
    cycle: Option<[(i64, f64); 2]>,
}
/// The same in the numbers that plug-ins go by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    /// Frames since the session begins, below zero ahead of that.
    pub frame: i64,
    /// Quarter notes since the first bar begins.
    pub quarter: f64,
    /// Quarter notes in a minute.
    pub tempo: f64,
    /// Where the bar begins, in quarter notes, and how many were before it.
    pub bar: f64,
    pub bars: i64,
    /// So many of these parts of a whole note make a bar.
    pub count: u8,
    pub unit: u32,
    pub plays: bool,
    pub records: bool,
    pub cycle: Option<[(i64, f64); 2]>,
}
impl Map {
    /// Quarter notes up to a frame.
    fn quarters(&self, frame: i64) -> f64 {
        self.place(frame, 1).quarters(self.ppq, 0)
    }
    pub fn bounds(&self, (from, to): (u64, u64)) -> [(i64, f64); 2] {
        [from, to].map(|f| (f as i64 + self.zero, self.quarters(f as i64)))
    }
    pub fn now(
        &self,
        (frame, place): (i64, Place),
        [plays, records, hand]: [bool; 3],
        cycle: Option<[(i64, f64); 2]>,
    ) -> Now {
        Now {
            place,
            ppq: self.ppq,
            frame: frame + self.zero,
            plays,
            records,
            hand,
            cycle,
        }
    }
}
/// A hand can move the sound that far in one sample. What goes further is a jump.
const HAND: u64 = 16;
impl Now {
    /// Whether `next` is where this has come to by so many samples. Under a hand it can be
    /// a little beside that, which is put right with the next block.
    pub fn leads_to(&self, next: &Self, after: u32) -> bool {
        let (a, b) = (&self.place.on, &next.place.on);
        let beside = if self.hand && next.hand { HAND } else { 0 };
        self.later(after).abs_diff(next.frame) <= beside
            && (a.tick, a.curve, a.meter) == (b.tick, b.curve, b.meter)
            && (a.curve.is_some() || a.tempo == b.tempo)
            && (self.plays, self.records, self.cycle) == (next.plays, next.records, next.cycle)
    }
    fn later(&self, after: u32) -> i64 {
        self.frame + i64::from(after) * self.place.step.signum() as i64
    }
    /// So many samples later, in the same stretch.
    pub fn spot(&self, after: u32) -> Spot {
        let (on, place) = (&self.place.on, &self.place);
        let meter = &on.meter;
        let whole = place.quarter * 4;
        let (at, micros) = place.position(after);
        let at = at << meter.unit;
        let bars = at.div_euclid(whole * i128::from(meter.count));
        let long = 4. * f64::from(meter.count) / f64::from(1u32 << meter.unit);
        let begins = meter.tick as f64 / f64::from(self.ppq);
        Spot {
            frame: self.later(after),
            quarter: place.quarters(self.ppq, after),
            tempo: 60e6 / micros,
            bar: begins + bars as f64 * long,
            bars: meter.bars as i64 + bars as i64,
            count: meter.count,
            unit: 1 << meter.unit,
            plays: self.plays,
            records: self.records,
            cycle: self.cycle,
        }
    }
}
/// How far something has gone around that takes so long.
#[derive(Clone, Copy, Debug)]
pub struct Wave {
    /// How often, and how far since.
    pub cycle: i128,
    bend: Option<(Bend, i128, i128)>,
    at: i128,
    length: i128,
    step: i128,
}
impl Wave {
    /// From zero up to one.
    pub fn phase(&self) -> f64 {
        self.at as f64 / self.length as f64
    }
    /// How much of it each sample is, whichever way it goes.
    pub fn pace(&self) -> f64 {
        self.step.unsigned_abs() as f64 / self.length as f64
    }
    pub fn go_on(&mut self) {
        if let Some((bend, share, last)) = &mut self.bend {
            bend.elapsed += bend.step;
            let (tick, _) = bend.at(0);
            self.step = (tick - *last) * *share;
            *last = tick;
        }
        self.at += self.step;
        if !(0..self.length).contains(&self.at) {
            self.cycle += self.at.div_euclid(self.length);
            self.at = self.at.rem_euclid(self.length);
        }
    }
}
impl Place {
    fn position(&self, after: u32) -> (i128, f64) {
        if let Some(bend) = self.bend {
            let (tick, tempo) = bend.at(after);
            let past = i128::from(bend.curve.tick) - i128::from(self.on.meter.tick);
            return (past * PARTS + tick, tempo);
        }
        (
            self.at + self.step * i128::from(after),
            f64::from(self.on.tempo),
        )
    }
    fn quarters(&self, ppq: u16, after: u32) -> f64 {
        let (at, _) = self.position(after);
        self.on.meter.tick as f64 / f64::from(ppq) + at as f64 / self.quarter as f64
    }
    pub fn wave(&self, unit: Unit) -> Wave {
        let meter = &self.on.meter;
        // Parts of a whole note can be shorter than a tick.
        let share = 1i128 << meter.unit;
        let whole = self.quarter * 4;
        let (at, length, share) = match unit {
            Unit::Parts(n) => (self.at * i128::from(n), self.quarter, i128::from(n)),
            Unit::Beats(n) => {
                let before = i128::from(meter.beats) * whole;
                (before + self.at * share, whole * i128::from(n), share)
            }
            Unit::Bars(n) => {
                let bar = whole * i128::from(meter.count);
                let before = i128::from(meter.bars) * bar;
                (before + self.at * share, bar * i128::from(n), share)
            }
        };
        Wave {
            cycle: at.div_euclid(length),
            bend: self.bend.map(|b| (b, share, b.at(0).0)),
            at: at.rem_euclid(length),
            length,
            step: self.step * share,
        }
    }
}

/// A delay time that comes from a note value while the tempo is followed, by the places
/// of its controls.
#[derive(Clone, Copy, Debug)]
pub struct Echo {
    pub time: usize,
    note: usize,
    feel: usize,
    groove: Option<usize>,
}
impl Insert {
    /// Goes by the tempo and the meter of the session.
    pub(crate) fn follows_tempo(&self) -> bool {
        let sync = |s: &Spec| s.params.iter().any(|p| p.id == SYNC && self.value(p) > 0.5);
        self.foreign.is_none()
            && (self.spec().is_some_and(sync) || self.sequence.as_ref().is_some_and(|s| s.on))
    }
    /// It is played elsewhere, where nobody knows what it goes by. So it is always told.
    pub(crate) fn is_told(&self) -> bool {
        self.foreign.is_some()
    }
    /// Another control has taken the place of this one for now.
    pub fn rests(&self, p: &Param) -> bool {
        if self.plugin == "strip" {
            match p.id {
                "gate_hysteresis" => {
                    return self.params.get("gate_ratio").is_none_or(|v| *v < 100.);
                }
                "output" => return self.params.get("fader_on").is_some_and(|v| *v <= 0.5),
                _ => {}
            }
        }
        if self.plugin == "pitch" && matches!(p.id, "formant" | "r_formant") {
            return self.params.get("audio_type").is_none_or(|v| *v <= 0.5);
        }
        if self.plugin == "click"
            && matches!(
                p.id,
                "accent_note" | "accent_feel" | "beat_note" | "beat_feel"
            )
        {
            return self.params.get("meter").is_none_or(|v| *v > 0.5);
        }
        if self.plugin == "adjuster" && p.id.starts_with("r_") {
            return self.params.get("split").is_none_or(|v| *v <= 0.5);
        }
        let own = match self.plugin.as_str() {
            "autopan" => p.id == "tempo",
            "moddelay" => matches!(p.id, "l_delay" | "r_delay"),
            "tapeecho" => p.id == "delay",
            _ => false,
        };
        own && self.follows_tempo()
    }
}
/// The switch that all of them have.
pub const SYNC: &str = "sync";
impl Echo {
    /// Those of a plug-in.
    pub fn all(spec: &Spec) -> Vec<Self> {
        let at = |id: &str| spec.params.iter().position(|p| p.id == id);
        let one = |side: &str| {
            Some(Self {
                time: at(&format!("{side}delay"))?,
                note: at(&format!("{side}note"))?,
                feel: at(&format!("{side}feel"))?,
                groove: at(&format!("{side}groove")),
            })
        };
        ["", "l_", "r_"].into_iter().filter_map(one).collect()
    }
    /// Milliseconds with these settings in this stretch. A note that is too long for the
    /// plug-in is halved until it is not, and stays on the beat.
    pub fn time(&self, set: &[f32], on: &Stretch, most: f32) -> f32 {
        let (more, less) = match set[self.feel] as u8 {
            0 => (1, 1),
            1 => (3, 2),
            _ => (2, 3),
        };
        // Microseconds, as a fraction.
        let time = u128::from(on.tempo) * 4 * more;
        let limit = (f64::from(most) * 1000.) as u128;
        let mut parts = less << (set[self.note] as u32).min(5);
        while time > limit * parts && parts < 1 << 64 {
            parts *= 2;
        }
        let time = time as f64 / parts as f64 / 1000.;
        // Parts of a quarter of the beat, which is a sixteenth in most meters.
        let beat = f64::from(on.tempo) * 4. / f64::from(1u32 << on.meter.unit) / 1000.;
        let groove = self.groove.map_or(0., |n| f64::from(set[n]) / 100.);
        (time + groove * beat / 4.).clamp(0., f64::from(most)) as f32
    }
}
