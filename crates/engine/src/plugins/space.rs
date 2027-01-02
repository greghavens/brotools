use super::{
    Frame, Process,
    filter::{Cut, Line, gain, narrow, pole, settle},
    harmonic::Noise,
};
use std::f64::consts::TAU;

/// Independent left and right modulated delays with filtered feedback.
pub struct ModDelay {
    rate: f64,
    lines: [Line; 2],
    tone: [Cut; 2],
    open: [bool; 2],
    set: [[f64; 7]; 2],
    /// Seconds the low pass rings on, to sixty decibels down.
    settle: [f64; 2],
    phase: [f64; 2],
}
const LONGEST: f64 = 5.;
const SWEEP: f64 = 0.01;
impl ModDelay {
    pub fn new(rate: f64) -> Self {
        let frames = ((LONGEST + SWEEP) * rate) as usize + 2;
        Self {
            rate,
            lines: [Line::new(frames), Line::new(frames)],
            tone: Default::default(),
            open: [true; 2],
            set: [[0.; 7]; 2],
            settle: [0.; 2],
            phase: [0.; 2],
        }
    }
}
impl Process for ModDelay {
    // per side: delay ms, feedback %, low pass, rate, depth %, mix %, output dB; then inverts
    fn set(&mut self, p: &[f32]) {
        for ch in 0..2 {
            let source = if p[23] > 0.5 {
                self.phase[ch] = self.phase[0];
                0
            } else {
                ch
            };
            let b = &p[source * 7..][..7];
            let v = |i: usize| f64::from(b[i]);
            let delay = v(0) / 1000. * self.rate;
            self.open[ch] = b[2] >= 22_000.;
            self.tone[ch].design(false, v(2), 1, self.rate);
            self.settle[ch] = if self.open[ch] {
                0.
            } else {
                self.tone[ch].ring() / self.rate
            };
            self.set[ch] = [
                delay,
                v(1) / 100.,
                v(3) / self.rate,
                v(4) / 100. * delay.min(SWEEP * self.rate),
                v(5) / 100.,
                gain(f64::from(p[ch * 7 + 6])),
                if p[14 + ch] > 0.5 { -1. } else { 1. },
            ];
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let [delay, feedback, step, depth, mix, level, sign] = self.set[ch];
                let dry = f64::from(*x) * sign;
                self.phase[ch] = (self.phase[ch] + step).fract();
                let swing = depth * 0.5 * (1. - (TAU * self.phase[ch]).cos());
                // The line holds past input, so the latest entry is one frame old.
                let late = delay - swing;
                let wet = if late < 1. {
                    dry * (1. - late.max(0.)) + self.lines[ch].tap(0) * late.max(0.)
                } else {
                    self.lines[ch].tap_between(late - 1.)
                };
                let toned = if self.open[ch] {
                    wet
                } else {
                    self.tone[ch].run(0, wet)
                };
                self.lines[ch].push(dry + toned * feedback);
                *x = narrow((dry * (1. - mix) + toned * mix) * level);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        self.tone.iter_mut().for_each(Cut::reset);
        self.phase = [0.; 2];
    }
    fn tail(&self) -> f64 {
        let side = |ch: usize| {
            let [delay, feedback, _, _, mix, ..] = self.set[ch];
            if mix == 0. {
                return 0.;
            }
            if delay == 0. && feedback == 0. {
                return self.settle[ch];
            }
            // Repeats until sixty decibels down. Full feedback never ends.
            let repeats = match feedback.abs() {
                0. => 1.,
                f if f >= 1. => return f64::INFINITY,
                f => 1. + (-3. / f.log10()).ceil(),
            };
            (delay / self.rate + self.settle[ch]) * repeats
        };
        side(0).max(side(1))
    }
}

const LANES: usize = 8;
/// Mutually prime-ish base lengths in milliseconds.
const BASE: [f64; LANES] = [29.7, 34.1, 37.9, 41.3, 47.3, 53.9, 61.1, 68.7];
const DIFFUSE: [f64; 4] = [4.77, 3.59, 12.73, 9.31];
/// Length scale, high frequency brightness and early diffusion per algorithm.
const SPACES: [[f64; 3]; 7] = [
    [1.0, 0.8, 1.0],  // Hall
    [1.6, 0.6, 1.1],  // Church
    [0.55, 1.0, 1.2], // Plate
    [0.6, 0.85, 0.9], // Room 1
    [0.35, 1.0, 0.8], // Room 2
    [0.25, 0.9, 0.7], // Ambient
    [0.5, 0.9, 1.0],  // Nonlinear
];
const TAPS: usize = 48;

/// Feedback delay network with allpass input diffusion.
pub struct Reverb {
    rate: f64,
    before: [Line; 2],
    allpass: [[Line; 4]; 2],
    lanes: [Line; LANES],
    burst: [Line; 2],
    damp: [f64; LANES],
    tone: Cut,
    mix: f64,
    level: f64,
    wait: usize,
    diffusion: f64,
    spread: [usize; 4],
    lengths: [usize; LANES],
    decay: [f64; LANES],
    keep: f64,
    toned: bool,
    gated: Option<usize>,
    /// Audible length after the input stops.
    seconds: f64,
}
impl Reverb {
    pub fn new(rate: f64) -> Self {
        let ms = |t: f64| (t / 1000. * rate) as usize + 2;
        let line = |t: f64| Line::new(ms(t));
        Self {
            rate,
            before: [line(300.), line(300.)],
            allpass: std::array::from_fn(|_| DIFFUSE.map(|t| line(t * 2.))),
            lanes: BASE.map(|t| line(t * 1.6 * 1.5)),
            burst: [line(1000.), line(1000.)],
            damp: [0.; LANES],
            tone: Cut::default(),
            mix: 0.,
            level: 1.,
            wait: 0,
            diffusion: 0.,
            spread: [1; 4],
            lengths: [1; LANES],
            decay: [0.; LANES],
            keep: 0.,
            toned: false,
            gated: None,
            seconds: 0.,
        }
    }
}
impl Process for Reverb {
    // gain, mix %, algorithm, size, diffusion %, decay s, pre-delay ms, HF cut, low pass
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let algorithm = (p[2] as usize).min(SPACES.len() - 1);
        let [scale, bright, dense] = SPACES[algorithm];
        let size = scale * [0.6, 1., 1.5][(p[3] as usize).min(2)];
        self.level = gain(v(0));
        self.mix = v(1) / 100.;
        self.diffusion = (v(4) / 100. * 0.7 * dense).min(0.78);
        self.wait = (v(6) / 1000. * self.rate) as usize;
        let frames = |ms: f64| ((ms / 1000. * self.rate) as usize).max(1);
        self.spread = DIFFUSE.map(|t| frames(t * (0.5 + size / 2.)));
        self.lengths = BASE.map(|t| frames(t * size));
        let seconds = v(5);
        // The longest setting holds the tail indefinitely.
        self.decay = self.lengths.map(|n| {
            if seconds >= 60. {
                1.
            } else {
                10f64.powf(-3. * n as f64 / (seconds * self.rate))
            }
        });
        self.keep = if p[7] >= 20_000. && bright >= 1. || seconds >= 60. {
            0.
        } else {
            (-TAU * (v(7) * bright).min(self.rate * 0.45) / self.rate).exp()
        };
        self.seconds = v(6) / 1000.
            + match (algorithm, seconds >= 60.) {
                (6, _) => seconds.min(1.) + 0.1,
                (_, true) => f64::INFINITY,
                _ => seconds + 0.1,
            };
        self.toned = p[8] < 20_000.;
        self.tone.design(false, v(8), 1, self.rate);
        if self.toned {
            self.seconds += self.tone.ring() / self.rate;
        }
        self.gated = (algorithm == 6).then(|| frames(seconds.min(1.) * 1000.));
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            let mut x = [0.; 2];
            for ch in 0..2 {
                self.before[ch].push(f64::from(f[ch]) * self.level);
                x[ch] = self.before[ch].tap(self.wait);
                for (line, &n) in self.allpass[ch].iter_mut().zip(&self.spread) {
                    let past = line.tap(n - 1);
                    let into = x[ch] + past * self.diffusion;
                    line.push(into);
                    x[ch] = past - into * self.diffusion;
                }
            }
            let mut wet = [0.; 2];
            if let Some(length) = self.gated {
                for ch in 0..2 {
                    self.burst[ch].push(x[ch]);
                    // Uneven spacing with alternating signs and a hard end.
                    for t in 0..TAPS {
                        let place = (t as f64 + 0.31 * ((t * 7 + ch * 3) % 5) as f64) / TAPS as f64;
                        let sign = if (t * 5 + ch) % 3 == 0 { -1. } else { 1. };
                        let swell = 0.5 + 0.5 * place.min(1.);
                        wet[ch] +=
                            self.burst[ch].tap((place * length as f64) as usize) * sign * swell;
                    }
                    wet[ch] *= 0.25;
                }
            } else {
                let mut out = [0.; LANES];
                for i in 0..LANES {
                    let y = self.lanes[i].tap(self.lengths[i] - 1);
                    self.damp[i] = settle(y + (self.damp[i] - y) * self.keep);
                    out[i] = self.damp[i] * self.decay[i];
                    wet[i % 2] += out[i] * if i % 4 < 2 { 0.5 } else { -0.5 };
                }
                // Householder reflection keeps the loop lossless before decay.
                let sum = out.iter().sum::<f64>() * 2. / LANES as f64;
                for i in 0..LANES {
                    self.lanes[i].push(x[i % 2] * 0.5 + out[i] - sum);
                }
            }
            for ch in 0..2 {
                let tail = if self.toned {
                    self.tone.run(ch, wet[ch])
                } else {
                    wet[ch]
                };
                f[ch] = narrow(f64::from(f[ch]) * (1. - self.mix) + tail * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.before.iter_mut().for_each(Line::reset);
        self.allpass.iter_mut().flatten().for_each(Line::reset);
        self.lanes.iter_mut().for_each(Line::reset);
        self.burst.iter_mut().for_each(Line::reset);
        self.damp = [0.; LANES];
        self.tone.reset();
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. { 0. } else { self.seconds }
    }
}

/// Sample rate and bit depth reduction with saturation.
pub struct Crush {
    rate: f64,
    hold: [f64; 2],
    clock: f64,
    step: f64,
    levels: f64,
    drive: f64,
    clip: f64,
    smooth: Cut,
    filtered: bool,
    follow: f64,
    power: [f64; 2],
    amount: f64,
    seeds: [Noise; 2],
    noise: [Noise; 2],
}
impl Crush {
    const SEEDS: [Noise; 2] = [Noise::new(0x34f1_58ad), Noise::new(0x7c15_aabc)];
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            hold: [0.; 2],
            clock: 1.,
            step: 1.,
            levels: 0.,
            drive: 0.,
            clip: 0.,
            smooth: Cut::default(),
            filtered: false,
            follow: 1. - pole(0.005, rate),
            power: [0.; 2],
            amount: 0.,
            seeds: Self::SEEDS,
            noise: Self::SEEDS,
        }
    }
}
impl Process for Crush {
    // sample rate, bits, anti-alias, distortion, saturation, noise
    fn set(&mut self, p: &[f32]) {
        self.step = (f64::from(p[0]) / self.rate).min(1.);
        self.levels = if p[1] >= 24. {
            0.
        } else {
            2f64.powf(f64::from(p[1]) - 1.)
        };
        self.filtered = p[2] > 0.5 && self.step < 1.;
        self.smooth
            .design(false, f64::from(p[0]) * 0.45, 4, self.rate);
        self.clip = f64::from(p[3]) / 100.;
        self.drive = f64::from(p[4]) / 100.;
        // Uniform noise over [-1, 1] has a mean square of one third.
        self.amount = f64::from(p[5]) * 3f64.sqrt() / 100.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            self.clock += self.step;
            let take = self.clock >= 1.;
            if take {
                self.clock -= 1.;
            }
            for (ch, x) in f.iter_mut().enumerate() {
                let mut y = f64::from(*x);
                let power = &mut self.power[ch];
                *power = settle(*power + self.follow * (y * y - *power));
                if self.filtered {
                    y = self.smooth.run(ch, y);
                }
                if take {
                    self.hold[ch] = y;
                }
                y = self.hold[ch];
                if self.levels > 0. {
                    y = (y * self.levels).round() / self.levels;
                }
                if self.drive > 0. {
                    let k = 1. + self.drive * 9.;
                    y = (y * k).tanh() / k.tanh();
                }
                if self.clip > 0. {
                    let top = 1. - self.clip * 0.9;
                    y = y.clamp(-top, top) / top;
                }
                if self.amount > 0. {
                    y += self.noise[ch].next() * power.sqrt() * self.amount;
                }
                *x = narrow(y);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.hold = [0.; 2];
        self.clock = 1.;
        self.smooth.reset();
        self.noise = self.seeds;
        self.power = [0.; 2];
    }
    fn seat(&mut self, pair: usize) {
        self.seeds = Self::SEEDS.map(|s| s.apart(pair as u32));
        self.noise = self.seeds;
    }
    fn tail(&self) -> f64 {
        if self.amount > 0. { 0.21 } else { 0. }
    }
}
