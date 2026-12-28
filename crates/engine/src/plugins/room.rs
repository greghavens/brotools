//! A hall with early sound of its own. Original design.
use super::{
    Frame, Process,
    dynamics::{peak, rest},
    filter::{Line, Section, Shape, db, gain, narrow, pole, settle},
    pedals::swing,
};
use std::f64::consts::PI;

const LANES: usize = 12;
/// Loop lengths as shares of the time sound takes across the room.
const SPREAD: [f64; LANES] = [
    0.61, 0.67, 0.73, 0.79, 0.83, 0.89, 0.97, 1.03, 1.09, 1.19, 1.27, 1.39,
];
/// Milliseconds of the stages that thicken the sound.
const DENSE: [f64; 4] = [3.13, 4.71, 7.37, 11.9];
/// Seconds sound takes for a meter.
const METER: f64 = 1. / 343.;
const LARGEST: f64 = 40.;
pub const EARLY: usize = 6;
/// Taps through which the late sound sets in, and their longest reach.
const SWELL: usize = 8;
const REACH: f64 = 0.15;
const BEFORE: f64 = 0.85;
/// Longest sway of a loop in seconds.
const SWAY: f64 = 0.0006;
/// Share a one-pole filter moves in a frame.
fn share(hz: f64, rate: f64) -> f64 {
    let g = (PI * hz.clamp(1., rate * 0.45) / rate).tan();
    g / (1. + g)
}
fn smooth(z: &mut f64, x: f64, share: f64) -> f64 {
    let v = (x - *z) * share;
    let y = v + *z;
    *z = settle(y + v);
    y
}

/// Early taps, a swelling onset and loops that decay by frequency.
pub struct Hall {
    rate: f64,
    before: [Line; 2],
    dense: [[Line; 4]; 2],
    spans: [usize; 4],
    lanes: Vec<Line>,
    lengths: [f64; LANES],
    /// States of the color edges and of the damping.
    states: [[f64; 3]; LANES],
    shares: [f64; 3],
    damped: bool,
    /// Loop gain by range, below and above the threshold.
    keep: [[[f64; 3]; LANES]; 2],
    mix: f64,
    width: f64,
    level: f64,
    seconds: f64,
    swell: [(usize, f64); SWELL],
    diffusion: f64,
    early: [(usize, f64); EARLY],
    threshold: f64,
    /// Follower, and the way from the quiet to the loud decay.
    follow: f64,
    loud: f64,
    glide: f64,
    phase: f64,
    step: f64,
    sway: f64,
    shelves: [Section; 2],
    cut: Section,
    middle: f64,
}
impl Hall {
    pub fn new(rate: f64) -> Self {
        let line = |t: f64| Line::new((t * rate) as usize + 4);
        let lanes = SPREAD.map(|s| line(s * LARGEST * METER + SWAY));
        Self {
            rate,
            before: [line(BEFORE), line(BEFORE)],
            dense: std::array::from_fn(|_| DENSE.map(|t| line(t / 1000.))),
            spans: DENSE.map(|t| ((t / 1000. * rate) as usize).max(1)),
            lanes: lanes.into(),
            lengths: [1.; LANES],
            states: [[0.; 3]; LANES],
            shares: [0.; 3],
            damped: false,
            keep: [[[0.; 3]; LANES]; 2],
            mix: 0.,
            width: 1.,
            level: 1.,
            seconds: 0.,
            swell: [(0, 0.); SWELL],
            diffusion: 0.,
            early: [(0, 0.); EARLY],
            threshold: 0.,
            follow: 0.,
            loud: 0.,
            glide: pole(0.05, rate),
            phase: 0.,
            step: 0.,
            sway: 0.,
            shelves: Default::default(),
            cut: Section::default(),
            middle: 1.,
        }
    }
}
impl Process for Hall {
    // mix, width, level %, time s, attack, spread, size m, diffusion %, pre-delay ms, high cut,
    // damping, early on, level %, spread %, delay ms, six levels dB, six times ms, ratio, threshold,
    // chorus depth %, rate, equalizer edges, three gains, color edges, three ratios
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let r = self.rate;
        [self.mix, self.width, self.level] = [0, 1, 2].map(|i| v(i) / 100.);
        let across = v(6) * METER;
        self.lengths = SPREAD.map(|s| (s * across * r).max(16.));
        let endless = v(3) >= 60.;
        let ratio = v(27);
        // The longer decay lies above the threshold, or below it for ratios
        // under one.
        let times = [v(3) / ratio.min(1.), v(3) * ratio.max(1.)];
        let colors = [v(38), v(39), v(40)];
        for (keep, seconds) in self.keep.iter_mut().zip(times) {
            for (keep, n) in keep.iter_mut().zip(self.lengths) {
                *keep = colors.map(|c| match endless {
                    true => 1.,
                    false => 10f64.powf(-3. * n / (seconds * c * r)),
                });
            }
        }
        let edges = [v(36).min(v(37)), v(37).max(v(36)), v(10)];
        self.shares = edges.map(|hz| share(hz, r));
        self.damped = !endless && p[10] < 24_000.;
        // Attack moves the weight of the onset later, spread stretches it.
        let (attack, reach) = (v(4) / 100., v(5) / 100. * REACH.min(across) * r);
        let wait = v(8) / 1000. * r;
        for (i, tap) in self.swell.iter_mut().enumerate() {
            // Uneven steps keep the taps from ringing on one pitch.
            let place = (i as f64 + 0.4 * ((i * 5 % 7) as f64 / 7.)) / SWELL as f64;
            let weight = (-(place - attack).powi(2) * 8.).exp();
            *tap = ((wait + place * reach) as usize, weight);
        }
        let sum = self.swell.iter().map(|t| t.1 * t.1).sum::<f64>().sqrt();
        self.swell.iter_mut().for_each(|t| t.1 /= sum);
        self.diffusion = v(7) / 100. * 0.7;
        let on = if p[11] > 0.5 { v(12) / 100. } else { 0. };
        for (i, tap) in self.early.iter_mut().enumerate() {
            let late = v(21 + i) * v(13) / 100. + v(14);
            let level = if p[15 + i] <= -54. {
                0.
            } else {
                gain(v(15 + i))
            };
            *tap = ((late / 1000. * r) as usize, level * on);
        }
        self.threshold = v(28);
        self.sway = v(29) / 100. * SWAY * r;
        self.step = v(30) / r;
        let (low, high) = (v(31).min(v(32)), v(32).max(v(31)));
        let [below, middle, above] = [v(33), v(34), v(35)];
        self.shelves[0].design(Shape::LowShelf, low, 0.6, below - middle, r);
        self.shelves[1].design(Shape::HighShelf, high, 0.6, above - middle, r);
        self.middle = gain(middle);
        if p[9] >= 24_000. {
            self.cut.flat();
        } else {
            self.cut.one_pole(false, v(9), r);
        }
        let last = |taps: &[(usize, f64)]| taps.iter().map(|t| t.0).max().unwrap_or(0) as f64 / r;
        let longest = colors.into_iter().fold(0., f64::max);
        let late = if endless {
            f64::INFINITY
        } else {
            times[0].max(times[1]) * longest + across * 2. + last(&self.swell) + 0.1
        };
        let late = if self.level > 0. { late } else { 0. };
        let ring = self.shelves.iter().map(Section::ring).sum::<f64>() + self.cut.ring();
        self.seconds = late.max(last(&self.early)) + ring / r;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            self.follow = peak(*f).max(rest(self.follow * self.glide));
            let want = f64::from(u8::from(db(self.follow) >= self.threshold));
            self.loud = rest(want + (self.loud - want) * self.glide);
            self.phase = (self.phase + self.step).fract();
            let mut early = [0.; 2];
            let mut x = [0.; 2];
            for ch in 0..2 {
                self.before[ch].push(f[ch].into());
                for (i, &(late, level)) in self.early.iter().enumerate() {
                    // Reflections arrive from one side, then from the other.
                    let far = if i % 2 == ch { 1. } else { 0.5 };
                    early[ch] += self.before[ch].tap(late) * level * far;
                }
                for &(late, weight) in &self.swell {
                    x[ch] += self.before[ch].tap(late) * weight;
                }
                for (line, &n) in self.dense[ch].iter_mut().zip(&self.spans) {
                    let past = line.tap(n - 1);
                    let into = x[ch] + past * self.diffusion;
                    line.push(into);
                    x[ch] = past - into * self.diffusion;
                }
            }
            let mut out = [0.; LANES];
            for (i, out) in out.iter_mut().enumerate() {
                let y = if self.sway > 0. {
                    let sway = self.sway * swing(self.phase + i as f64 / LANES as f64);
                    self.lanes[i].tap_between(self.lengths[i] - 1. + sway)
                } else {
                    self.lanes[i].tap(self.lengths[i] as usize - 1)
                };
                let [a, b, c] = &mut self.states[i];
                let low = smooth(a, y, self.shares[0]);
                let most = smooth(b, y, self.shares[1]);
                let [quiet, loud] = [0, 1].map(|k| self.keep[k][i]);
                let keep = |n: usize| quiet[n] + (loud[n] - quiet[n]) * self.loud;
                let y = low * keep(0) + (most - low) * keep(1) + (y - most) * keep(2);
                *out = if self.damped {
                    smooth(c, y, self.shares[2])
                } else {
                    y
                };
            }
            let mut late = [0.; 2];
            // Householder reflection keeps the loops lossless before decay.
            let sum = out.iter().sum::<f64>() * 2. / LANES as f64;
            for (i, y) in out.into_iter().enumerate() {
                self.lanes[i].push(x[i % 2] * 0.4 + y - sum);
                late[i % 2] += y * if i % 4 < 2 { 0.4 } else { -0.4 };
            }
            let mut wet = [0.; 2];
            for ch in 0..2 {
                let mut y = (late[ch] * self.level + early[ch]) * self.middle;
                for shelf in &mut self.shelves {
                    y = shelf.run(ch, y);
                }
                wet[ch] = self.cut.run(ch, y);
            }
            let (mid, side) = ((wet[0] + wet[1]) / 2., (wet[0] - wet[1]) / 2. * self.width);
            for (x, wet) in f.iter_mut().zip([mid + side, mid - side]) {
                *x = narrow(f64::from(*x) * (1. - self.mix) + wet * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        let lines = self.before.iter_mut().chain(&mut self.lanes);
        lines
            .chain(self.dense.iter_mut().flatten())
            .for_each(Line::reset);
        self.states = [[0.; 3]; LANES];
        (self.follow, self.loud, self.phase) = (0., 0., 0.);
        self.shelves.iter_mut().for_each(Section::reset);
        self.cut.reset();
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. { 0. } else { self.seconds }
    }
}
