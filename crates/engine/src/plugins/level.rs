//! Expansion, limiting and compression in bands. Original designs.
use super::{
    Frame, Process, Rest,
    dynamics::{Compressor, Key, over, rest},
    filter::{Line, Section, Shape, db, gain, narrow, pole},
};
use std::f64::consts::FRAC_1_SQRT_2;

/// Frames of a look ahead in milliseconds.
pub fn ahead(rate: f64, ms: f32) -> usize {
    (rate * f64::from(ms) / 1000.).round() as usize
}

/// Expansion below or above a threshold, or ducking under a key.
pub struct Expander {
    rate: f64,
    trims: [f64; 2],
    dry: f64,
    threshold: f64,
    ratio: f64,
    knee: f64,
    attack: f64,
    release: f64,
    hold: u32,
    depth: f64,
    /// Expand below, expand above, duck.
    mode: u8,
    stick: f64,
    key: Key,
    lines: [Line; 2],
    heard: [Line; 2],
    ahead: usize,
    held: f64,
    aim: f64,
    wait: u32,
    open: bool,
}
impl Expander {
    pub fn new(rate: f64, ms: f32) -> Self {
        let ahead = ahead(rate, ms);
        let line = || Line::new(ahead);
        Self {
            rate,
            trims: [1.; 2],
            dry: 0.,
            threshold: 0.,
            ratio: 1.,
            knee: 0.,
            attack: 0.,
            release: 0.,
            hold: 0,
            depth: 0.,
            mode: 0,
            stick: 0.,
            key: Key::new(rate),
            lines: [line(), line()],
            heard: [line(), line()],
            ahead,
            held: 0.,
            aim: 0.,
            wait: 0,
            open: false,
        }
    }
    /// Gain change the level asks for.
    fn want(&mut self, level: f64) -> f64 {
        let gating = self.ratio >= 100.;
        // An open gate stays open a little below the threshold.
        let threshold = self.threshold - if self.open && gating { self.stick } else { 0. };
        self.open = level >= threshold;
        match self.mode {
            0 if gating => {
                if self.open {
                    0.
                } else {
                    -self.depth
                }
            }
            0 => over(
                2. * threshold - level,
                threshold,
                1. - self.ratio,
                self.knee,
            )
            .max(-self.depth),
            1 => {
                let slope = 1. - 1. / self.ratio;
                over(level, threshold, slope, self.knee).min(self.depth)
            }
            _ => over(level, threshold, 1. / self.ratio - 1., self.knee).max(-self.depth),
        }
    }
}
impl Expander {
    fn each(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
        beside: Option<Rest<'_>>,
    ) -> f32 {
        let mut most = 0f64;
        for (i, f) in audio.iter_mut().enumerate() {
            let x = f.map(|x| narrow(f64::from(x) * self.trims[0]));
            let [side, heard] = (self.key).run(key.map_or(x, |k| k[i]), own.map(|o| o[i]));
            let level = self.key.level(side, beside, i, self.trims[0]);
            let want = self.want(db(level));
            // Away from rest for the loud modes, towards it for the quiet one.
            let rising = if self.mode == 0 {
                want >= self.aim
            } else {
                want.abs() >= self.aim.abs()
            };
            if rising {
                (self.aim, self.wait) = (want, self.hold);
            } else if self.wait > 0 {
                self.wait -= 1;
            } else {
                self.aim = want;
            }
            let quick = if self.mode == 0 {
                self.aim >= self.held
            } else {
                self.aim.abs() >= self.held.abs()
            };
            let slow = if quick { self.attack } else { self.release };
            self.held = rest(self.aim + (self.held - self.aim) * slow);
            most = most.min(self.held);
            let g = gain(self.held) * (1. - self.dry) + self.dry;
            for ch in 0..2 {
                self.lines[ch].push(x[ch].into());
                self.heard[ch].push(heard[ch].into());
                f[ch] = narrow(if self.key.listen {
                    self.heard[ch].tap(self.ahead)
                } else {
                    self.lines[ch].tap(self.ahead) * g * self.trims[1]
                });
            }
        }
        most as f32
    }
}
impl Process for Expander {
    // input, output, dry %, threshold, ratio, knee, attack ms, release ms, hold ms, depth, mode,
    // hysteresis, look ahead ms, key
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.trims = [gain(v(0)), if v(1) <= -96. { 0. } else { gain(v(1)) }];
        self.dry = v(2) / 100.;
        self.threshold = v(3);
        self.ratio = v(4).max(1.);
        self.knee = v(5);
        self.attack = pole(v(6) / 1000., self.rate);
        self.release = pole(v(7) / 1000., self.rate);
        self.hold = (v(8) / 1000. * self.rate) as u32;
        self.depth = v(9);
        self.mode = p[10] as u8;
        self.stick = v(11);
        self.key.set(&p[13..16]);
    }
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32 {
        self.run_apart(audio, key, None)
    }
    fn run_apart(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
    ) -> f32 {
        self.each(audio, key, own, None)
    }
    fn link(&mut self, others: usize) -> bool {
        self.key.link(others)
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        self.each(audio, None, None, Some(beside))
    }
    fn reset(&mut self) {
        (self.held, self.aim, self.wait, self.open) = (0., 0., 0, false);
        self.key.reset();
        self.lines.iter_mut().for_each(Line::reset);
        self.heard.iter_mut().for_each(Line::reset);
    }
    fn latency(&self) -> usize {
        self.ahead
    }
    fn tail(&self) -> f64 {
        self.key.tail()
    }
}

const TAPS: usize = 12;
/// Peaks between samples, from three interpolated points a sample.
struct Between {
    taps: [[f64; TAPS]; 3],
    past: [[f64; TAPS]; 2],
}
impl Between {
    fn new() -> Self {
        let tap = |phase: usize, i: usize| {
            let x = i as f64 - (TAPS / 2 - 1) as f64 - (phase + 1) as f64 / 4.;
            let wide = std::f64::consts::PI * x;
            // A raised cosine ends the series.
            let window = 0.5 + 0.5 * (wide / (TAPS as f64 / 2. + 0.5)).cos();
            wide.sin() / wide * window
        };
        let taps = std::array::from_fn(|p| std::array::from_fn(|i| tap(p, i)));
        Self {
            taps,
            past: [[0.; TAPS]; 2],
        }
    }
    /// Largest value around the sample five frames back and up to the next.
    fn run(&mut self, f: [f64; 2]) -> f64 {
        let mut most = 0f64;
        for (past, x) in self.past.iter_mut().zip(f) {
            past.rotate_left(1);
            past[TAPS - 1] = x;
            most = most.max(past[TAPS / 2 - 1].abs());
            for taps in &self.taps {
                let y = taps.iter().zip(&*past).map(|(a, b)| a * b).sum::<f64>();
                most = most.max(y.abs());
            }
        }
        most
    }
}
/// Frames between a sample and the moment its peak is known.
const KNOWN: usize = TAPS / 2;
/// Smallest value of the latest frames.
struct Lowest {
    ring: Vec<(u64, f64)>,
    first: usize,
    count: usize,
    now: u64,
}
impl Lowest {
    fn new(span: usize) -> Self {
        Self {
            ring: vec![(0, 0.); span + 1],
            first: 0,
            count: 0,
            now: 0,
        }
    }
    fn run(&mut self, x: f64) -> f64 {
        let size = self.ring.len();
        // Larger values ahead of this one can never be the smallest again.
        while self.count > 0 && self.ring[(self.first + self.count - 1) % size].1 >= x {
            self.count -= 1;
        }
        if self.count > 0 && self.ring[self.first].0 + size as u64 <= self.now + 1 {
            self.first = (self.first + 1) % size;
            self.count -= 1;
        }
        self.ring[(self.first + self.count) % size] = (self.now, x);
        self.count += 1;
        self.now += 1;
        self.ring[self.first].1
    }
    fn reset(&mut self) {
        (self.first, self.count, self.now) = (0, 0, 0);
    }
}

/// Seconds the limiter looks ahead.
const LOOK: f64 = 0.0015;
pub fn limiter_frames(rate: f64) -> usize {
    (rate * LOOK).round() as usize + KNOWN
}
/// Gains are added up as whole numbers, so a long sum cannot drift.
const WHOLE: f64 = (1u64 << 40) as f64;
/// Brick wall limiter. The gain reaches each peak before the peak arrives.
pub struct Limiter {
    dither: super::tools::Dither,
    output: Option<f32>,
    rate: f64,
    span: usize,
    push: f64,
    ceiling: f64,
    character: f64,
    release: f64,
    auto: bool,
    mix: f64,
    listen: bool,
    between: Between,
    /// Those of other pairs of channels that count as well.
    more: Vec<Between>,
    lowest: Lowest,
    held: f64,
    slow: f64,
    box_: Vec<u64>,
    at: usize,
    sum: u64,
    lines: [Line; 2],
    dry: [Line; 2],
}
impl Limiter {
    pub fn new(rate: f64) -> Self {
        let span = limiter_frames(rate) - KNOWN;
        let line = || Line::new(span + KNOWN);
        Self {
            rate,
            span,
            dither: super::tools::Dither::new(),
            output: None,
            push: 1.,
            ceiling: 1.,
            character: 0.,
            release: 0.,
            auto: false,
            mix: 1.,
            listen: false,
            between: Between::new(),
            more: vec![],
            lowest: Lowest::new(span),
            held: 1.,
            slow: 1.,
            box_: vec![WHOLE as u64; span + 1],
            at: 0,
            sum: WHOLE as u64 * (span as u64 + 1),
            lines: [line(), line()],
            dry: [line(), line()],
        }
    }
}
impl Limiter {
    fn each(&mut self, audio: &mut [Frame], beside: Option<Rest<'_>>) -> f32 {
        let (fast, slow) = (pole(0.03, self.rate), pole(0.6, self.rate));
        let mut most = 1f64;
        for (i, f) in audio.iter_mut().enumerate() {
            for (line, x) in self.dry.iter_mut().zip(*f) {
                line.push(x.into());
            }
            let (push, character) = (self.push, self.character);
            let shape = |x| {
                let x = f64::from(x) * push;
                // Rounds off what comes near the ceiling, at unity below.
                let soft = x / (1. + x.abs().powi(3)).cbrt();
                x + (soft - x) * character
            };
            let x = f.map(shape);
            let mut peak = self.between.run(x);
            for (between, x) in self
                .more
                .iter_mut()
                .zip(beside.iter().flat_map(|b| b.at(i)))
            {
                peak = peak.max(between.run(x.map(shape)));
            }
            let need = 1. / peak.max(1.);
            let want = self.lowest.run(need);
            // Lasting reduction lets go slowly, short peaks at once.
            self.slow = want.min(want + (self.slow - want) * slow);
            let back = if !self.auto {
                self.release
            } else if self.slow < 0.9 && want > self.slow {
                (fast + slow) / 2.
            } else {
                fast
            };
            self.held = want.min(want + (self.held - want) * back);
            let whole = (self.held * WHOLE) as u64;
            self.sum = self.sum - std::mem::replace(&mut self.box_[self.at], whole) + whole;
            self.at = (self.at + 1) % self.box_.len();
            let g = self.sum as f64 / (WHOLE * self.box_.len() as f64);
            most = most.min(g);
            for ch in 0..2 {
                self.lines[ch].push(x[ch]);
                let late = self.lines[ch].tap(self.span + KNOWN);
                let wet = (late * g).clamp(-1., 1.) * self.ceiling;
                f[ch] = narrow(if self.listen {
                    late * (1. - g) * self.ceiling
                } else {
                    let dry = self.dry[ch].tap(self.span + KNOWN);
                    dry * (1. - self.mix) + wet * self.mix
                });
            }
        }
        if let Some(top) = self.output {
            self.dither.run(audio, None);
            if self.mix == 1. && !self.listen {
                for sample in audio.iter_mut().flatten() {
                    *sample = sample.clamp(-top, top);
                }
            }
        }
        if most < 1. - 1e-9 {
            db(most) as f32
        } else {
            0.
        }
    }
}
impl Process for Limiter {
    // threshold, ceiling, character %, release ms, auto, mix %, listen
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.push = gain(-v(0));
        self.ceiling = gain(v(1));
        self.character = v(2) / 100.;
        self.release = pole(v(3) / 1000., self.rate);
        self.auto = p[4] > 0.5;
        self.mix = v(5) / 100.;
        self.listen = p[6] > 0.5;
        let was = self.output.is_some();
        self.output = (p[8] > 0.5).then(|| {
            self.dither.set(&[p[10], p[9]]);
            let bits = [16, 18, 20, 24][(p[10] as usize).min(3)];
            let steps = f64::from(1u32 << (bits - 1));
            ((self.ceiling * steps).floor() / steps) as f32
        });
        if was && self.output.is_none() {
            self.dither.reset();
        }
    }
    fn seat(&mut self, pair: usize) {
        self.dither.seat(pair);
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        self.each(audio, None)
    }
    fn link(&mut self, others: usize) -> bool {
        self.more = (0..others).map(|_| Between::new()).collect();
        true
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        self.each(audio, Some(beside))
    }
    fn reset(&mut self) {
        self.dither.reset();
        for between in self.more.iter_mut().chain([&mut self.between]) {
            between.past = [[0.; TAPS]; 2];
        }
        self.lowest.reset();
        (self.held, self.slow, self.at) = (1., 1., 0);
        self.box_.fill(WHOLE as u64);
        self.sum = WHOLE as u64 * self.box_.len() as u64;
        self.lines.iter_mut().for_each(Line::reset);
        self.dry.iter_mut().for_each(Line::reset);
    }
    fn latency(&self) -> usize {
        self.span + KNOWN
    }
}

/// Bus compression with four ratios, built on the plain compressor.
pub struct Bus(Compressor);
impl Bus {
    pub fn new(rate: f64) -> Self {
        Self(Compressor::new(rate))
    }
}
impl Process for Bus {
    // threshold, ratio, attack ms, release ms, make-up, key
    fn set(&mut self, p: &[f32]) {
        let ratio = [2., 4., 10., 20.][(p[1] as usize).min(3)];
        let (knee, depth) = (6., 100.);
        self.0
            .set(&[p[0], ratio, p[2], p[3], knee, p[4], depth, p[5], p[6], p[7]]);
    }
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32 {
        self.run_apart(audio, key, None)
    }
    fn run_apart(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
    ) -> f32 {
        self.0.run_apart(audio, key, own)
    }
    fn link(&mut self, others: usize) -> bool {
        self.0.link(others)
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        self.0.run_linked(audio, beside)
    }
    fn reset(&mut self) {
        self.0.reset();
    }
    fn tail(&self) -> f64 {
        self.0.tail()
    }
}

/// Fourth-order halves that add up to a turn in phase alone.
#[derive(Default)]
struct Split {
    low: [Section; 2],
    high: [Section; 2],
}
impl Split {
    fn design(&mut self, hz: f64, rate: f64) {
        for s in &mut self.low {
            s.design(Shape::Low, hz, FRAC_1_SQRT_2, 0., rate);
        }
        for s in &mut self.high {
            s.design(Shape::High, hz, FRAC_1_SQRT_2, 0., rate);
        }
    }
    fn run(&mut self, ch: usize, x: f64) -> [f64; 2] {
        let pair = |s: &mut [Section; 2]| {
            let y = s[0].run(ch, x);
            s[1].run(ch, y)
        };
        [pair(&mut self.low), pair(&mut self.high)]
    }
    fn reset(&mut self) {
        self.low.iter_mut().for_each(Section::reset);
        self.high.iter_mut().for_each(Section::reset);
    }
}
#[derive(Clone, Copy, Default)]
struct Band {
    solo: bool,
    active: bool,
    flip: bool,
    threshold: f64,
    slope: f64,
    knee: f64,
    attack: f64,
    release: f64,
    level: f64,
    depth: f64,
    peak: f64,
    held: f64,
}
pub const BANDS: usize = 4;
/// Controls of one band.
pub const BAND: usize = 10;
/// Four bands, each compressed or expanded on its own.
pub struct Multiband {
    rate: f64,
    trims: [f64; 2],
    splits: [Split; 3],
    turns: [Section; 2],
    bands: [Band; BANDS],
    solo: bool,
}
impl Multiband {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            trims: [1.; 2],
            splits: Default::default(),
            turns: Default::default(),
            bands: Default::default(),
            solo: false,
        }
    }
}
impl Process for Multiband {
    // input, output, three splits, then per band: on, solo, threshold, slope %, knee, attack ms,
    // release ms, gain, depth, below
    fn set(&mut self, p: &[f32]) {
        self.trims = [gain(p[0].into()), gain(p[1].into())];
        let mut edges = [p[2], p[3], p[4]].map(f64::from);
        edges.sort_by(f64::total_cmp);
        for (split, hz) in self.splits.iter_mut().zip(edges) {
            split.design(hz, self.rate);
        }
        for (turn, hz) in self.turns.iter_mut().zip([edges[2], edges[0]]) {
            turn.design(Shape::All, hz, FRAC_1_SQRT_2, 0., self.rate);
        }
        for (band, p) in self.bands.iter_mut().zip(p[5..].as_chunks::<BAND>().0) {
            let v = |i: usize| f64::from(p[i]);
            *band = Band {
                active: p[0] > 0.5,
                solo: p[1] > 0.5,
                threshold: v(2),
                slope: v(3) / 100.,
                knee: v(4),
                attack: pole(v(5) / 1000., self.rate),
                release: pole(v(6) / 1000., self.rate),
                level: v(7),
                depth: v(8),
                flip: p[9] > 0.5,
                peak: band.peak,
                held: band.held,
            };
        }
        self.solo = self.bands.iter().any(|b| b.solo);
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let mut most = 0f64;
        for f in audio {
            let mut parts = [[0.; 2]; BANDS];
            for (ch, x) in f.iter().enumerate() {
                let [low, high] = self.splits[1].run(ch, f64::from(*x) * self.trims[0]);
                // Each half takes the turn of the split it does not pass.
                let low = self.turns[0].run(ch, low);
                let high = self.turns[1].run(ch, high);
                let [a, b] = self.splits[0].run(ch, low);
                let [c, d] = self.splits[2].run(ch, high);
                for (part, y) in parts.iter_mut().zip([a, b, c, d]) {
                    part[ch] = y;
                }
            }
            let mut out = [0.; 2];
            for (band, part) in self.bands.iter_mut().zip(parts) {
                let level = db(part[0].abs().max(part[1].abs()));
                // Full slope holds the band at the threshold. The depth says
                // how far and in which direction the band may move.
                let past = if band.flip {
                    over(
                        2. * band.threshold - level,
                        band.threshold,
                        band.slope,
                        band.knee,
                    )
                } else {
                    over(level, band.threshold, band.slope, band.knee)
                };
                let past = past.min(band.depth.abs());
                // Loud moments count at once and wear off with the release, so
                // the detector rides the peaks of a cycle. The attack follows.
                let eased = past + (band.peak - past) * band.release;
                band.peak = rest(if band.flip {
                    past.min(eased)
                } else {
                    past.max(eased)
                });
                let want = if band.active {
                    band.peak * band.depth.signum()
                } else {
                    0.
                };
                band.held = rest(want + (band.held - want) * band.attack);
                most = most.min(band.held);
                if self.solo && !band.solo {
                    continue;
                }
                let g = gain(band.held + band.level);
                for ch in 0..2 {
                    out[ch] += part[ch] * g;
                }
            }
            *f = out.map(|x| narrow(x * self.trims[1]));
        }
        most as f32
    }
    fn reset(&mut self) {
        self.splits.iter_mut().for_each(Split::reset);
        self.turns.iter_mut().for_each(Section::reset);
        for band in &mut self.bands {
            (band.peak, band.held) = (0., 0.);
        }
    }
    fn tail(&self) -> f64 {
        let ring = |s: &Split| s.low[0].ring() * 2.;
        let all = self.splits.iter().map(ring).sum::<f64>();
        all / self.rate
    }
}
