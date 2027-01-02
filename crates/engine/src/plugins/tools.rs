//! Measuring, aligning and counting. Original designs.
use super::{
    Act, Ending, Frame, Process,
    filter::{Cut, Line, gain, narrow, pole, settle},
    harmonic::Noise,
};
use std::f64::consts::{FRAC_PI_2, TAU};

/// Longest delay in samples.
pub const LONGEST: usize = 8_192;
/// Whole samples of delay, level and polarity. The delay is what the user
/// asked for, so it is not reported as latency.
pub struct Adjuster {
    lines: [Line; 2],
    late: [usize; 2],
    level: [f64; 2],
    rate: f64,
}
impl Adjuster {
    pub fn new(rate: f64) -> Self {
        Self {
            lines: [Line::new(LONGEST), Line::new(LONGEST)],
            late: [0; 2],
            level: [1.; 2],
            rate,
        }
    }
}
impl Process for Adjuster {
    // The first three values still apply to both sides of an older session.
    fn set(&mut self, p: &[f32]) {
        let right = if p[3] > 0.5 { &p[4..] } else { p };
        for (ch, values) in [p, right].into_iter().enumerate() {
            self.late[ch] = values[0].round() as usize;
            self.level[ch] = gain(values[1].into()) * if values[2] > 0.5 { -1. } else { 1. };
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, (line, x)) in self.lines.iter_mut().zip(f).enumerate() {
                line.push((*x).into());
                *x = narrow(line.tap(self.late[ch]) * self.level[ch]);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
    }
    fn tail(&self) -> f64 {
        self.late[0].max(self.late[1]) as f64 / self.rate
    }
}

/// Rounds the corner a step leaves between two samples.
fn corner(phase: f64, step: f64) -> f64 {
    if phase < step {
        let t = phase / step;
        2. * t - t * t - 1.
    } else if phase > 1. - step {
        let t = (phase - 1.) / step;
        t * t + 2. * t + 1.
    } else {
        0.
    }
}
/// Rising line from minus one to one without the step's folded overtones.
pub(super) fn saw(phase: f64, step: f64) -> f64 {
    2. * phase - 1. - corner(phase, step)
}
/// Pulse whose upper part takes this share of the cycle.
pub(super) fn pulse(phase: f64, step: f64, share: f64) -> f64 {
    let up = if phase < share { 1. } else { -1. };
    let late = if phase < share {
        phase + 1. - share
    } else {
        phase - share
    };
    up + corner(phase, step) - corner(late, step)
}
/// Test tones and noise in place of the input.
pub struct Signal {
    rate: f64,
    step: f64,
    phase: f64,
    wave: u8,
    level: f64,
    noise: Noise,
    pink: [f64; 6],
    ending: Ending,
}
impl Signal {
    const SEED: Noise = Noise::new(0x5bd1_e995);
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            step: 0.,
            phase: 0.,
            wave: 0,
            level: 0.,
            noise: Self::SEED,
            pink: [0.; 6],
            ending: Ending::default(),
        }
    }
}
impl Process for Signal {
    // frequency, level, wave, reference
    fn set(&mut self, p: &[f32]) {
        self.step = (f64::from(p[0]) / self.rate).min(0.499);
        self.wave = p[2] as u8;
        // Level of a full-scale wave beside a square one.
        let own = match self.wave {
            0 => 0.5f64.sqrt(),
            1 => 1.,
            2..=4 => (1f64 / 3.).sqrt(),
            _ => 0.25,
        };
        let level = gain(p[1].into());
        // No setting goes past full scale.
        self.level = if p[1] <= -95. {
            0.
        } else if p[3] > 0.5 {
            (level / own).min(1.)
        } else {
            level
        };
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        // Poles of a slope of three decibels an octave, spread over the range.
        const LAGS: [f64; 6] = [0.0159, 0.0032, 0.000_64, 0.000_13, 0.000_025, 0.000_005];
        let lags = LAGS.map(|t| pole(t, self.rate));
        for f in audio {
            let at = self.phase;
            let y = match self.wave {
                0 => (TAU * at).sin(),
                1 => pulse(at, self.step, 0.5),
                2 => saw(at, self.step),
                3 => 1. - 4. * ((at + 0.25).fract() - 0.5).abs(),
                4 => self.noise.next(),
                _ => {
                    let white = self.noise.next();
                    let mut sum = 0.;
                    for (z, k) in self.pink.iter_mut().zip(lags) {
                        *z = settle(white + (*z - white) * k);
                        sum += *z * (1. - k).sqrt().recip() * 0.25;
                    }
                    sum.clamp(-1., 1.)
                }
            };
            self.phase = (at + self.step).fract();
            *f = [narrow(y.clamp(-1., 1.) * self.level * self.ending.step()); 2];
        }
        0.
    }
    fn ending(&mut self, ending: Ending) {
        self.ending = ending;
    }
    fn reset(&mut self) {
        (self.phase, self.noise, self.pink) = (0., Self::SEED, [0.; 6]);
    }
}

/// Rounds to a word length after adding noise, with the error moved upwards.
pub struct Dither {
    steps: f64,
    shape: u8,
    noise: [Noise; 2],
    seeds: [Noise; 2],
    past: [[f64; 3]; 2],
}
impl Dither {
    const SEEDS: [Noise; 2] = [Noise::new(0x2545_f491), Noise::new(0x9e37_79b9)];
    pub fn new() -> Self {
        Self {
            steps: 1.,
            shape: 0,
            noise: Self::SEEDS,
            seeds: Self::SEEDS,
            past: [[0.; 3]; 2],
        }
    }
}
/// Error filters from flat to steep.
const SHAPES: [[f64; 3]; 4] = [
    [0., 0., 0.],
    [1., 0., 0.],
    [2., -1., 0.],
    [1.623, -0.982, 0.109],
];
impl Process for Dither {
    // bits, shaping
    fn set(&mut self, p: &[f32]) {
        let bits = [16, 18, 20, 24][(p[0] as usize).min(3)];
        self.steps = f64::from(1u32 << (bits - 1));
        self.shape = p[1] as u8;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let taps = SHAPES[usize::from(self.shape.min(3))];
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let past = &mut self.past[ch];
                let owed = taps.iter().zip(&*past).map(|(a, b)| a * b).sum::<f64>();
                let want = f64::from(*x) * self.steps - owed;
                let noise = (self.noise[ch].next() + self.noise[ch].next()) / 2.;
                let got = (want + noise).round().clamp(-self.steps, self.steps - 1.);
                // A clipped sample passes no error on.
                *past = [(got - want).clamp(-2., 2.), past[0], past[1]];
                *x = narrow(got / self.steps);
            }
        }
        0.
    }
    fn reset(&mut self) {
        (self.noise, self.past) = (self.seeds, [[0.; 3]; 2]);
    }
    fn seat(&mut self, pair: usize) {
        // No two channels get the same noise, or it would add up where they meet.
        self.seeds = Self::SEEDS.map(|seed| seed.apart(pair as u32));
        self.noise = self.seeds;
    }
}

/// Both sides on one channel.
pub struct Fold {
    sides: [f64; 12],
}
impl Fold {
    pub fn new() -> Self {
        Self { sides: [0.; 12] }
    }
}
/// Use the same speaker order and gain law as Down Mixer, but retain
/// each pair in place. Unseated stereo tracks use the front pair.
pub struct SpeakerTrim {
    levels: Fold,
    pair: usize,
}
impl SpeakerTrim {
    pub fn new() -> Self {
        Self {
            levels: Fold::new(),
            pair: 0,
        }
    }
}
impl Process for SpeakerTrim {
    fn set(&mut self, p: &[f32]) {
        self.levels.set(p);
    }
    fn seat(&mut self, pair: usize) {
        self.pair = pair;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let Some(&[left, right]) = self.levels.sides.as_chunks::<2>().0.get(self.pair) else {
            return 0.;
        };
        for [l, r] in audio {
            *l = narrow(f64::from(*l) * left);
            *r = narrow(f64::from(*r) * right);
        }
        0.
    }
    fn reset(&mut self) {}
}
impl Process for Fold {
    // per side: level, mute, invert; output
    fn set(&mut self, p: &[f32]) {
        self.sides = std::array::from_fn(|ch| {
            // The original stereo output level stays at position six.
            let i = 3 * ch + usize::from(ch >= 2);
            super::downmix::Trim {
                level: p[i],
                mute: p[i + 1] > 0.5,
                invert: p[i + 2] > 0.5,
            }
            .scale(p[6])
        });
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            let sum = f64::from(f[0]) * self.sides[0] + f64::from(f[1]) * self.sides[1];
            *f = [narrow(sum); 2];
        }
        0.
    }
    fn link(&mut self, others: usize) -> bool {
        others > 0
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: super::Rest<'_>) -> f32 {
        if beside.own != 0 {
            audio.fill([0.; 2]);
            return 0.;
        }
        for (i, f) in audio.iter_mut().enumerate() {
            let mut sum = [0.; 2];
            // Native order is L R, C LFE, surrounds, rears, then heights.
            for (pair, channels) in beside.all.iter().enumerate() {
                let input = channels[beside.from + i];
                let left = f64::from(input[0]) * self.sides[pair * 2];
                let right = f64::from(input[1]) * self.sides[pair * 2 + 1];
                if pair == 1 {
                    sum[0] += left + right;
                    sum[1] += left + right;
                } else {
                    sum[0] += left;
                    sum[1] += right;
                }
            }
            *f = sum.map(narrow);
        }
        0.
    }
    fn reset(&mut self) {}
}

const LONGEST_GRAIN: f64 = 0.042;
const LONGEST_ECHO: f64 = 1.;
/// Frames the middle of a grain lies behind the input.
pub fn grain_frames(rate: f64, ms: f32) -> usize {
    (f64::from(ms) / 2000. * rate).round() as usize
}
/// Keep attacks and the decay of the source aligned with the middle of a grain.
struct Tracker {
    rate: f64,
    low: Cut,
    high: Cut,
    band: u8,
    threshold: f64,
    follow: bool,
    decay: f64,
    peak: f64,
    envelope: [f64; 2],
    attack: f64,
}
impl Tracker {
    fn new(rate: f64) -> Self {
        Self {
            rate,
            low: Default::default(),
            high: Default::default(),
            band: 0,
            threshold: f64::INFINITY,
            follow: false,
            decay: pole(0.01, rate),
            peak: 0.,
            envelope: [0.; 2],
            attack: 0.,
        }
    }
    fn configure(&mut self, controls: &[f32]) {
        let active = self.follow || self.threshold.is_finite();
        self.threshold = if controls[0] < -40. {
            f64::INFINITY
        } else {
            gain(controls[0].into())
        };
        self.follow = controls[1] > 0.5;
        let band = controls[2].round() as u8;
        if self.band != band || (active && !self.follow && !self.threshold.is_finite()) {
            self.reset();
            self.band = band;
            self.low
                .design(false, if band == 1 { 300. } else { 3000. }, 2, self.rate);
            self.high
                .design(true, if band == 3 { 3000. } else { 300. }, 2, self.rate);
        }
    }
    fn reset(&mut self) {
        self.low.reset();
        self.high.reset();
        self.peak = 0.;
        self.envelope = [0.; 2];
        self.attack = 0.;
    }
    fn shape(&mut self, source: f64, shifted: f64) -> f64 {
        if !self.follow && !self.threshold.is_finite() {
            return shifted;
        }
        let mut result = shifted;
        for (ch, mut v) in [source, shifted].into_iter().enumerate() {
            if matches!(self.band, 1 | 2) {
                v = self.low.run(ch, v);
            }
            if matches!(self.band, 2 | 3) {
                v = self.high.run(ch, v);
            }
            if ch == 0 {
                // A sharp rise above the recent peak protects the original
                // attack. Use the same latency even when protection is on.
                if v.abs() - self.peak >= self.threshold {
                    self.attack = 1.;
                }
                self.peak = settle(v.abs().max(self.peak * self.decay));
            }
            let e = &mut self.envelope[ch];
            *e = settle(v * v + (*e - v * v) * self.decay);
        }
        if self.follow {
            // Only reduce excess energy. A boost in the feedback path
            // could make decaying echoes grow without bound.
            result *= ((self.envelope[0] + 1e-12) / (self.envelope[1] + 1e-12))
                .sqrt()
                .min(1.);
        }
        let wet = result + (source - result) * self.attack;
        self.attack = settle(self.attack * self.decay);
        wet
    }
}
pub fn voice_frames(rate: f64, p: &[f32]) -> usize {
    if p[21] > 0.5 {
        crate::warped::Voice::size(rate as u32)
    } else {
        0
    }
}
/// Two read points that take turns moving through the latest sound.
pub struct Pitch {
    rate: f64,
    grain: f64,
    middle: usize,
    extra: usize,
    voices: Option<Box<[crate::warped::Voice; 2]>>,
    trackers: [Tracker; 2],
    lines: [Line; 2],
    echoes: [Line; 2],
    dry: [Line; 2],
    tone: [Cut; 2],
    open: [bool; 2],
    phase: [f64; 2],
    step: [f64; 2],
    level: f64,
    sign: [f64; 2],
    late: [f64; 2],
    feedback: [f64; 2],
    mix: [f64; 2],
}
impl Pitch {
    pub fn new(rate: f64, ms: f32, extra: usize) -> Self {
        let grain = f64::from(ms.min(1000. * LONGEST_GRAIN as f32)) / 1000. * rate;
        let middle = grain_frames(rate, ms);
        let line = |n: f64| [Line::new(n as usize + 3), Line::new(n as usize + 3)];
        Self {
            rate,
            grain,
            middle,
            extra,
            voices: (extra != 0)
                .then(|| Box::new([(); 2].map(|_| crate::warped::Voice::new(rate as u32)))),
            trackers: [(); 2].map(|_| Tracker::new(rate)),
            lines: line(grain),
            echoes: line(LONGEST_ECHO * rate),
            dry: line((middle + extra) as f64),
            tone: Default::default(),
            open: [true; 2],
            phase: [0.; 2],
            step: [0.; 2],
            level: 1.,
            sign: [1.; 2],
            late: [0.; 2],
            feedback: [0.; 2],
            mix: [1.; 2],
        }
    }
}
impl Process for Pitch {
    // input, semitones, cents, grain ms, delay ms, feedback %, low pass, mix %
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.level = gain(v(0));
        for ch in 0..2 {
            let pitch = if ch == 1 && p[8] <= 0.5 { 10 } else { 1 };
            let effects = if ch == 1 && p[9] <= 0.5 { 12 } else { 4 };
            self.trackers[ch].configure(&p[18..21]);
            self.sign[ch] = if p[16 + ch] > 0.5 { -1. } else { 1. };
            let ratio = ((v(pitch) + v(pitch + 1) / 100.) / 12.).exp2();
            if let Some(voices) = self.voices.as_mut() {
                let target = if pitch == 1 { 22 } else { 23 };
                voices[ch].set(ratio, v(target));
            }
            self.step[ch] = (1. - ratio) / self.grain;
            self.late[ch] = v(effects) / 1000. * self.rate;
            self.feedback[ch] = v(effects + 1) / 100.;
            self.open[ch] = p[effects + 2] >= 20_000.;
            self.tone[ch].design(false, v(effects + 2), 1, self.rate);
            self.mix[ch] = v(effects + 3) / 100.;
        }
        if p[8] > 0.5 {
            self.phase[1] = self.phase[0];
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                self.phase[ch] = (self.phase[ch] + self.step[ch]).rem_euclid(1.);
                let sample = f64::from(*x) * self.sign[ch];
                let input = sample * self.level;
                self.dry[ch].push(sample);
                let past = self.echoes[ch].tap_between((self.late[ch] - 1.).max(0.));
                self.lines[ch].push(input + past * self.feedback[ch]);
                let mut y = if self.step[ch] == 0. {
                    self.lines[ch].tap(self.middle)
                } else {
                    let read = |phase: f64| {
                        let weight = (phase * 2. * FRAC_PI_2).sin().powi(2);
                        self.lines[ch].tap_between(phase * self.grain) * weight
                    };
                    read(self.phase[ch]) + read((self.phase[ch] + 0.5).fract())
                };
                y = self.trackers[ch].shape(self.dry[ch].tap(self.middle) * self.level, y);
                if !self.open[ch] {
                    y = self.tone[ch].run(ch, y);
                }
                self.echoes[ch].push(y);
                let wet = self.echoes[ch].tap_between(self.late[ch]);
                let wet = match self.voices.as_mut() {
                    None => wet,
                    Some(voices) => voices[ch].push(wet),
                };
                let dry = self.dry[ch].tap(self.middle + self.extra);
                *x = narrow(dry * (1. - self.mix[ch]) + wet * self.mix[ch]);
            }
        }
        0.
    }
    fn reset(&mut self) {
        let lines = self.lines.iter_mut().chain(&mut self.echoes);
        lines.chain(&mut self.dry).for_each(Line::reset);
        self.tone.iter_mut().for_each(Cut::reset);
        self.phase = [0.; 2];
        if let Some(voices) = self.voices.as_mut() {
            voices.iter_mut().for_each(crate::warped::Voice::reset);
        }
        self.trackers.iter_mut().for_each(Tracker::reset);
    }
    fn latency(&self) -> usize {
        self.middle + self.extra
    }
    fn tail(&self) -> f64 {
        let side = |ch: usize| {
            if self.mix[ch] == 0. {
                return 0.;
            }
            let tone = if self.open[ch] {
                0.
            } else {
                self.tone[ch].ring()
            };
            super::pedals::fade(
                (self.late[ch] + self.grain + tone) / self.rate,
                self.feedback[ch],
            ) + self.extra as f64 / self.rate
        };
        side(0).max(side(1))
    }
}

/// Pitches, share of noise and length of each sound.
const SOUNDS: [[f64; 4]; 5] = [
    [1_000., 1_000., 0., 0.045],  // Beep
    [1_250., 1_880., 0.05, 0.03], // Block
    [2_400., 3_700., 0.4, 0.012], // Stick
    [3_300., 5_100., 0.7, 0.004], // Click
    [560., 845., 0.02, 0.06],     // Bell
];
/// Longest click, to sixty decibels down.
const RING: f64 = 0.5;
/// Counts the beats of the session.
pub struct Click {
    rate: f64,
    levels: [f64; 2],
    sounds: [usize; 2],
    manual: Option<[u16; 2]>,
    pitch: [f64; 2],
    phase: [f64; 2],
    step: [f64; 2],
    rough: f64,
    now: f64,
    fall: f64,
    level: f64,
    noise: Noise,
}
impl Click {
    const SEED: Noise = Noise::new(0x6c07_8965);
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            levels: [1.; 2],
            sounds: [0; 2],
            manual: None,
            pitch: [1.; 2],
            phase: [0.; 2],
            step: [0.; 2],
            rough: 0.,
            now: 0.,
            fall: 0.,
            level: 1.,
            noise: Self::SEED,
        }
    }
}
impl Process for Click {
    // accent dB, beat dB, accent sound, beat sound, accent pitch, output
    fn set(&mut self, p: &[f32]) {
        let level = |x: f32| if x <= -60. { 0. } else { gain(x.into()) };
        self.levels = [level(p[0]), level(p[1])];
        self.sounds = [p[2], p[3]].map(|x| (x as usize).min(SOUNDS.len() - 1));
        self.pitch = [(f64::from(p[4]) / 12.).exp2(), 1.];
        self.level = gain(p[5].into());
        let bit = |n: usize| 1u16 << (p[n].round() as u32 + 5 * p[n + 1].round() as u32);
        self.manual = (p[6] <= 0.5).then(|| [bit(7), bit(9)]);
    }
    fn cue(&mut self, act: Act) {
        let Act::Beat { meter, divisions } = act else {
            return;
        };
        let i = match self.manual {
            Some([accent, _]) if divisions & accent != 0 => 0,
            Some([_, beat]) if divisions & beat != 0 => 1,
            None if meter.is_some() => usize::from(meter == Some(false)),
            _ => return,
        };
        let [low, high, rough, seconds] = SOUNDS[self.sounds[i]];
        self.step = [low, high].map(|hz| hz * self.pitch[i] / self.rate);
        // A quarter turn in, so the click starts at once.
        self.phase = [0.25; 2];
        self.rough = rough;
        self.fall = pole(seconds / 2., self.rate);
        self.now = self.levels[i] * 0.5;
        self.noise = Self::SEED;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            if self.now == 0. {
                return 0.;
            }
            let [a, b] = self.phase.map(|p| (TAU * p).sin());
            let tone = (a + b * 0.5) / 1.5;
            let y = tone * (1. - self.rough) + self.noise.next() * self.rough;
            let y = y * self.now * self.level;
            for (phase, step) in self.phase.iter_mut().zip(self.step) {
                *phase = (*phase + step).fract();
            }
            self.now *= self.fall;
            if self.now < 1e-6 {
                self.now = 0.;
            }
            *f = f.map(|x| narrow(f64::from(x) + y));
        }
        0.
    }
    fn hush(&mut self) {
        self.now = 0.;
    }
    fn reset(&mut self) {
        self.now = 0.;
    }
    fn tail(&self) -> f64 {
        RING
    }
}
