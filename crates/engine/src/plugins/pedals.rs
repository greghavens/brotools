//! Modulation, echo and drive in the manner of pedals. Original designs.
use super::{
    Ending, Frame, Process,
    filter::{Cut, Line, Section, Shape, gain, narrow, settle},
};
use std::f64::consts::{LN_2, TAU};

/// The area below the curve. This form also holds for large inputs.
fn area(x: f64) -> f64 {
    x.abs() + (-2. * x.abs()).exp().ln_1p() - LN_2
}
/// Soft clipping averaged between samples, which keeps new overtones from
/// folding back into the audible range.
#[derive(Clone, Copy, Default)]
pub(super) struct Soft {
    last: f64,
    area: f64,
}
impl Soft {
    /// At rest on this value, so a leaning curve starts without a step.
    pub fn at(x: f64) -> Self {
        Self {
            last: x,
            area: area(x),
        }
    }
    /// Lean from one resting value to another.
    pub fn lean(&mut self, from: f64, to: f64) {
        if from != to {
            *self = Self::at(self.last - from + to);
        }
    }
    #[inline]
    pub fn run(&mut self, x: f64) -> f64 {
        let area = area(x);
        let step = x - self.last;
        let y = if step.abs() < 1e-5 {
            ((x + self.last) / 2.).tanh()
        } else {
            (area - self.area) / step
        };
        (self.last, self.area) = (x, area);
        y
    }
}
pub(super) fn swing(phase: f64) -> f64 {
    0.5 - 0.5 * (TAU * phase).cos()
}
/// Seconds until repeats of this length and level are sixty decibels down.
pub(super) fn fade(seconds: f64, feedback: f64) -> f64 {
    match feedback.abs() {
        0. => seconds,
        f if f >= 1. => f64::INFINITY,
        f => seconds * (1. + (-3. / f.log10()).ceil()),
    }
}

const SWAY: f64 = 0.02;
/// Two gently detuned copies next to the dry sound, or the copies alone.
pub struct Chorus {
    rate: f64,
    lines: [Line; 2],
    phase: f64,
    step: f64,
    depth: f64,
    mix: f64,
}
impl Chorus {
    pub fn new(rate: f64) -> Self {
        let line = || Line::new((SWAY * rate) as usize + 2);
        Self {
            rate,
            lines: [line(), line()],
            phase: 0.,
            step: 0.,
            depth: 0.,
            mix: 0.,
        }
    }
}
impl Process for Chorus {
    // mix, mode, intensity, vibrato depth, vibrato rate
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let vibrato = p[1] > 0.5;
        let (hertz, millis) = if vibrato {
            (0.5 * 20f64.powf(v(4) / 10.), v(3) / 10. * 3.)
        } else {
            // More intensity sways further and a little slower.
            (1.2 - 0.06 * v(2), 0.5 + v(2) / 10. * 6.)
        };
        self.step = hertz / self.rate;
        self.depth = millis / 1000. * self.rate;
        self.mix = v(0) / 100.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let base = 0.003 * self.rate;
        for f in audio {
            self.phase = (self.phase + self.step).fract();
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x);
                self.lines[ch].push(dry);
                // The sides sway a quarter turn apart.
                let late = base + self.depth * swing(self.phase + 0.25 * ch as f64);
                let wet = self.lines[ch].tap_between(late);
                *x = narrow(dry * (1. - self.mix) + wet * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        self.phase = 0.;
    }
    fn tail(&self) -> f64 {
        if self.mix > 0. { SWAY } else { 0. }
    }
}

/// Short sweeping delay with feedback.
pub struct Flanger {
    rate: f64,
    lines: [Line; 2],
    last: [f64; 2],
    phase: f64,
    step: f64,
    base: f64,
    depth: f64,
    feedback: f64,
    mix: f64,
}
impl Flanger {
    pub fn new(rate: f64) -> Self {
        let line = || Line::new((0.04 * rate) as usize + 2);
        Self {
            rate,
            lines: [line(), line()],
            last: [0.; 2],
            phase: 0.,
            step: 0.,
            base: 0.,
            depth: 0.,
            feedback: 0.,
            mix: 0.,
        }
    }
}
impl Process for Flanger {
    // mix, speed, depth, feedback, pre-delay
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.mix = v(0) / 100.;
        self.step = v(1) / self.rate;
        self.depth = v(2) / 10. * 0.007 * self.rate;
        self.feedback = v(3) / 100.;
        self.base = v(4) / 1000. * self.rate;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            self.phase = (self.phase + self.step).fract();
            let late = self.base + self.depth * swing(self.phase);
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x);
                self.lines[ch].push(dry + self.last[ch] * self.feedback);
                let wet = self.lines[ch].tap_between(late);
                self.last[ch] = settle(wet);
                // Equal parts of both cut the deepest notches.
                *x = narrow(dry * (1. - self.mix / 2.) + wet * self.mix / 2.);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        (self.last, self.phase) = ([0.; 2], 0.);
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        fade((self.base + self.depth + 2.) / self.rate, self.feedback)
    }
}

/// Echoes that lose their edges and drift as a worn tape would.
pub struct Echo {
    rate: f64,
    lines: [Line; 2],
    soft: [Soft; 2],
    low: [Section; 2],
    tilt: Section,
    phase: [f64; 2],
    trims: [f64; 2],
    mix: f64,
    feedback: f64,
    delay: f64,
    record: f64,
    wow: f64,
    hiss: f64,
    noise: u32,
    ending: Ending,
    ring: f64,
    /// Highest gain of the tone control.
    boost: f64,
}
const LONGEST_ECHO: f64 = 2.6;
impl Echo {
    const SEED: u32 = 0x2545_f491;
    pub fn new(rate: f64) -> Self {
        let line = || Line::new((LONGEST_ECHO * 1.03 * rate) as usize + 2);
        Self {
            rate,
            lines: [line(), line()],
            soft: Default::default(),
            low: Default::default(),
            tilt: Section::default(),
            phase: [0.; 2],
            trims: [1.; 2],
            mix: 0.,
            feedback: 0.,
            delay: 1.,
            record: 1.,
            wow: 0.,
            hiss: 0.,
            noise: Self::SEED,
            ending: Ending::default(),
            ring: 0.,
            boost: 1.,
        }
    }
}
impl Process for Echo {
    // input, output, mix, delay ms, feedback, record level, wow, tilt, hiss
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.trims = [v(0), v(1)];
        self.mix = v(2) / 100.;
        self.delay = v(3) / 1000. * self.rate;
        // The top of the knob runs away, held back only by the tape.
        self.feedback = v(4) / 10. * 1.1;
        self.record = 10f64.powf((v(5) - 3.) / 10.);
        self.wow = v(6) / 100. * self.delay;
        self.low[0].design(Shape::High, 60., 0.707, 0., self.rate);
        self.low[1].design(Shape::Low, 6_500., 0.6, 0., self.rate);
        let tilt = (v(7) - 5.) * 1.6;
        self.tilt
            .design(Shape::HighShelf, 1_200., 0.5, tilt, self.rate);
        self.boost = gain(tilt.max(0.));
        self.hiss = if p[8] > 0.5 { 0.000_5 } else { 0. };
        let bands = [&self.low[0], &self.low[1], &self.tilt];
        self.ring = bands.map(Section::ring).iter().sum::<f64>() / self.rate;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        // Slow drift of the reels and quick flutter of the capstan.
        let steps = [0.7, 6.3].map(|hz| hz / self.rate);
        for f in audio {
            for (phase, step) in self.phase.iter_mut().zip(steps) {
                *phase = (*phase + step).fract();
            }
            let drift = swing(self.phase[0]) * 0.8 + swing(self.phase[1]) * 0.2;
            // The line holds past input, so the latest entry is one frame old.
            let late = (self.delay + self.wow * drift - 1.).max(0.);
            let level = self.hiss * self.ending.step();
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x) * self.trims[0];
                let mut wet = self.lines[ch].tap_between(late);
                wet = self.low[0].run(ch, wet);
                wet = self.low[1].run(ch, wet);
                wet = self.tilt.run(ch, wet);
                self.noise ^= self.noise << 13;
                self.noise ^= self.noise >> 17;
                self.noise ^= self.noise << 5;
                let hiss = (f64::from(self.noise) / f64::from(u32::MAX) - 0.5) * level;
                let into = (dry + wet * self.feedback) * self.record;
                self.lines[ch].push(self.soft[ch].run(into) / self.record + hiss);
                *x = narrow((dry * (1. - self.mix) + wet * self.mix) * self.trims[1]);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        self.low.iter_mut().for_each(Section::reset);
        self.tilt.reset();
        self.soft = Default::default();
        self.phase = [0.; 2];
        self.noise = Self::SEED;
    }
    fn ending(&mut self, ending: Ending) {
        self.ending = ending;
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        // Tone boosts count, since they can keep the loop alive.
        fade(
            (self.delay + self.wow) / self.rate + self.ring,
            self.feedback * self.boost,
        )
    }
}

/// Two voices of drive: a warm one that keeps its lows clean, and a hard one.
pub struct Drive {
    rate: f64,
    hard: bool,
    before: Section,
    tone: Cut,
    after: Section,
    soft: [Soft; 2],
    push: f64,
    level: f64,
    mix: f64,
    trims: [f64; 2],
}
impl Drive {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            hard: false,
            before: Section::default(),
            tone: Cut::default(),
            after: Section::default(),
            soft: Default::default(),
            push: 1.,
            level: 1.,
            mix: 1.,
            trims: [1.; 2],
        }
    }
}
impl Process for Drive {
    // voice, drive, tone, level, mix, input, output
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.hard = p[0] > 0.5;
        let tone = v(2) / 10.;
        // Only the band above this corner is driven. The hard voice drives more
        // of the lows, and its tone control darkens as it turns up.
        let (corner, most, bright) = if self.hard {
            (150., 60., 1. - tone)
        } else {
            (720., 40., tone)
        };
        self.before.one_pole(true, corner, self.rate);
        self.tone
            .design(false, 700. * 20f64.powf(bright), 1, self.rate);
        self.after.one_pole(true, 30., self.rate);
        self.push = 10f64.powf((6. + v(1) / 10. * (most - 6.)) / 20.);
        self.level = (v(3) / 5.).powi(2);
        self.mix = v(4) / 100.;
        self.trims = [v(5), v(6)];
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x) * self.trims[0];
                let high = self.before.run(ch, dry);
                let bent = self.soft[ch].run(high * self.push) * 0.4;
                let body = if self.hard { bent } else { bent + (dry - high) };
                let wet = self.after.run(ch, self.tone.run(ch, body)) * self.level;
                *x = narrow((dry * (1. - self.mix) + wet * self.mix) * self.trims[1]);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.before.reset();
        self.tone.reset();
        self.after.reset();
        self.soft = Default::default();
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        (self.before.ring() + self.tone.ring() + self.after.ring()) / self.rate
    }
}
