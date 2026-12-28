//! Convolution with a sound file of the user, in equal parts.
use super::{
    Frame, Process,
    filter::{Cut, Line, gain, narrow},
};
use std::f64::consts::TAU;

/// A complex number.
type Pair = [f64; 2];
fn times(a: Pair, b: Pair) -> Pair {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}
/// Fourier transform of a power of two, in place.
struct Transform {
    turns: Vec<Pair>,
}
impl Transform {
    fn new(size: usize) -> Self {
        let turn = |i: usize| {
            let (sin, cos) = (TAU * i as f64 / size as f64).sin_cos();
            [cos, -sin]
        };
        Self {
            turns: (0..size / 2).map(turn).collect(),
        }
    }
    fn run(&self, data: &mut [Pair]) {
        let size = data.len();
        let bits = size.trailing_zeros();
        for i in 0..size {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if i < j {
                data.swap(i, j);
            }
        }
        let mut half = 1;
        while half < size {
            let stride = size / 2 / half;
            for part in data.chunks_exact_mut(half * 2) {
                let (low, high) = part.split_at_mut(half);
                for (i, (a, b)) in low.iter_mut().zip(high).enumerate() {
                    let c = times(*b, self.turns[i * stride]);
                    *b = [a[0] - c[0], a[1] - c[1]];
                    *a = [a[0] + c[0], a[1] + c[1]];
                }
            }
            half *= 2;
        }
    }
}

/// Longest part of a file that sounds, in seconds.
pub const LONGEST: f64 = 10.;
const PRE: f64 = 0.5;
/// Frames in a part, about twenty milliseconds. This is also the latency.
pub fn part_frames(rate: f64) -> usize {
    ((rate * 0.016) as usize).next_power_of_two()
}
/// Spectra hold the left side and the right side, each with `size + 1` bins.
pub struct Space {
    rate: f64,
    size: usize,
    transform: Transform,
    parts: usize,
    response: Vec<[Pair; 2]>,
    past: Vec<[Pair; 2]>,
    /// Place of the latest spectrum, and how many have arrived.
    latest: usize,
    valid: usize,
    /// Sum for the next block, worked on evenly while this one plays.
    sum: Vec<[Pair; 2]>,
    done: usize,
    work: Vec<Pair>,
    input: Vec<Frame>,
    before: Vec<Frame>,
    output: Vec<Frame>,
    at: usize,
    wait: [Line; 2],
    late: usize,
    cuts: [Cut; 2],
    on: [bool; 2],
    mix: f64,
    level: f64,
}
impl Space {
    pub fn new(rate: f64) -> Self {
        let size = part_frames(rate);
        let line = || Line::new((PRE * rate) as usize + 2);
        Self {
            rate,
            size,
            transform: Transform::new(size * 2),
            parts: 0,
            response: vec![],
            past: vec![],
            latest: 0,
            valid: 0,
            sum: vec![[[0.; 2]; 2]; size + 1],
            done: 0,
            work: vec![[0.; 2]; size * 2],
            input: vec![[0.; 2]; size],
            before: vec![[0.; 2]; size],
            output: vec![[0.; 2]; size],
            at: 0,
            wait: [line(), line()],
            late: 0,
            cuts: Default::default(),
            on: [false; 2],
            mix: 0.,
            level: 1.,
        }
    }
    /// Spectra of the two sides from one transform of both.
    fn sides(work: &[Pair], bin: usize) -> [Pair; 2] {
        let (a, b) = (work[bin], work[(work.len() - bin) % work.len()]);
        [
            [(a[0] + b[0]) / 2., (a[1] - b[1]) / 2.],
            [(a[1] + b[1]) / 2., (b[0] - a[0]) / 2.],
        ]
    }
    /// Add earlier spectra to the coming block, up to this share of the work.
    fn gather(&mut self, until: usize) {
        let bins = self.size + 1;
        let parts = self.parts.min(self.valid + 1);
        // The first part needs sound that is still arriving.
        let all = parts.saturating_sub(1) * bins;
        let until = until.min(all);
        while self.done < until {
            let (part, from) = (self.done / bins + 1, self.done % bins);
            let to = bins.min(from + until - self.done);
            let place = (self.latest + self.parts + 1 - part) % self.parts;
            let h = &self.response[part * bins..][from..to];
            let x = &self.past[place * bins..][from..to];
            for ((sum, h), x) in self.sum[from..to].iter_mut().zip(h).zip(x) {
                for ch in 0..2 {
                    let y = times(h[ch], x[ch]);
                    sum[ch] = [sum[ch][0] + y[0], sum[ch][1] + y[1]];
                }
            }
            self.done += to - from;
        }
    }
    fn turn(&mut self) {
        let (size, bins) = (self.size, self.size + 1);
        self.gather(usize::MAX);
        for (work, f) in self
            .work
            .iter_mut()
            .zip(self.before.iter().chain(&self.input))
        {
            *work = f.map(f64::from);
        }
        self.before.copy_from_slice(&self.input);
        self.transform.run(&mut self.work);
        self.latest = (self.latest + 1) % self.parts;
        self.valid = (self.valid + 1).min(self.parts);
        for bin in 0..bins {
            let x = Self::sides(&self.work, bin);
            self.past[self.latest * bins + bin] = x;
            for (ch, x) in x.into_iter().enumerate() {
                let y = times(self.response[bin][ch], x);
                let sum = &mut self.sum[bin][ch];
                *sum = [sum[0] + y[0], sum[1] + y[1]];
            }
        }
        // Both sides go back through one transform. Swapping the halves of
        // every number turns the forward transform into the inverse.
        for bin in 0..size * 2 {
            let mirror = bin > size;
            let [l, r] = self.sum[if mirror { size * 2 - bin } else { bin }];
            let sign = if mirror { -1. } else { 1. };
            let (l, r) = ([l[0], l[1] * sign], [r[0], r[1] * sign]);
            self.work[bin] = [l[1] + r[0], l[0] - r[1]];
        }
        self.transform.run(&mut self.work);
        let scale = 1. / (size * 2) as f64;
        for (out, y) in self.output.iter_mut().zip(&self.work[size..]) {
            *out = [narrow(y[1] * scale), narrow(y[0] * scale)];
        }
        self.sum.fill([[0.; 2]; 2]);
        self.done = 0;
    }
}
impl Process for Space {
    // mix, level, pre-delay ms, low cut, high cut
    fn set(&mut self, p: &[f32]) {
        self.mix = f64::from(p[0]) / 100.;
        self.level = gain(p[1].into());
        self.late = (f64::from(p[2]) / 1000. * self.rate) as usize;
        self.on = [p[3] > 20., p[4] < 20_000.];
        self.cuts[0].design(true, p[3].into(), 2, self.rate);
        self.cuts[1].design(false, p[4].into(), 2, self.rate);
    }
    fn load(&mut self, file: &[Frame]) {
        let file = &file[..file.len().min((LONGEST * self.rate) as usize)];
        // Files of any level play equally loud.
        let sum = |ch: usize| file.iter().map(|f| f64::from(f[ch]).powi(2)).sum::<f64>();
        let energy = sum(0).max(sum(1));
        // A silent file is a silent space, not a missing one.
        let silent = energy == 0. || !energy.is_finite();
        let file = if silent { &[[0.; 2]] } else { file };
        let scale = if silent { 0. } else { energy.sqrt().recip() };
        let bins = self.size + 1;
        self.parts = file.len().div_ceil(self.size);
        self.response = Vec::with_capacity(self.parts * bins);
        for part in file.chunks(self.size) {
            self.work.fill([0.; 2]);
            for (work, f) in self.work.iter_mut().zip(part) {
                *work = f.map(|x| f64::from(x) * scale);
            }
            self.transform.run(&mut self.work);
            let work = &self.work;
            self.response
                .extend((0..bins).map(|bin| Self::sides(work, bin)));
        }
        self.past = vec![[[0.; 2]; 2]; self.parts * bins];
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let bins = self.size + 1;
        for f in audio {
            let dry = std::mem::replace(&mut self.input[self.at], *f).map(f64::from);
            let wet = self.output[self.at];
            self.at += 1;
            if self.parts > 0 {
                let work = self.parts.saturating_sub(1) * bins;
                self.gather((work * self.at).div_ceil(self.size));
            }
            if self.at == self.size {
                self.at = 0;
                if self.parts > 0 {
                    self.turn();
                }
            }
            if self.parts == 0 {
                // Without a file there is no space to hear.
                *f = dry.map(narrow);
                continue;
            }
            for ch in 0..2 {
                self.wait[ch].push(wet[ch].into());
                let mut y = self.wait[ch].tap(self.late) * self.level;
                for (cut, on) in self.cuts.iter_mut().zip(self.on) {
                    if on {
                        y = cut.run(ch, y);
                    }
                }
                f[ch] = narrow(dry[ch] * (1. - self.mix) + y * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        // Earlier spectra stay out of reach until they are written again.
        (self.valid, self.at, self.done) = (0, 0, 0);
        self.sum.fill([[0.; 2]; 2]);
        self.input.fill([0.; 2]);
        self.before.fill([0.; 2]);
        self.output.fill([0.; 2]);
        self.wait.iter_mut().for_each(Line::reset);
        self.cuts.iter_mut().for_each(Cut::reset);
    }
    fn latency(&self) -> usize {
        self.size
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. || self.parts == 0 {
            return 0.;
        }
        let rings = self.cuts.iter().zip(self.on).filter(|c| c.1);
        let ring = rings.map(|c| c.0.ring()).sum::<f64>();
        ((self.parts * self.size + self.late) as f64 + ring) / self.rate
    }
}
