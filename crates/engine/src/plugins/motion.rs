//! Movement in pitch, place and tone. Original designs.
use super::{
    Frame, Process,
    dynamics::{peak, rest},
    filter::{Line, Section, db, gain, narrow, pole, settle},
    harmonic::Noise,
    pedals::{Soft, fade, swing},
    tempo::{Place, Unit},
};
use std::f64::consts::{FRAC_PI_2, TAU};

/// Zero to one and back in straight lines.
fn ramp(phase: f64) -> f64 {
    1. - (2. * phase.fract() - 1.).abs()
}

const LONGEST_VOICE: f64 = 0.06;
/// One swaying voice a side, with feedback.
pub struct Ensemble {
    rate: f64,
    lines: [Line; 2],
    last: [f64; 2],
    phase: f64,
    step: f64,
    base: f64,
    depth: f64,
    feedback: f64,
    straight: bool,
    offset: f64,
    mix: f64,
}
impl Ensemble {
    pub fn new(rate: f64) -> Self {
        let line = || Line::new((LONGEST_VOICE * rate) as usize + 2);
        Self {
            rate,
            lines: [line(), line()],
            last: [0.; 2],
            phase: 0.,
            step: 0.,
            base: 0.,
            depth: 0.,
            feedback: 0.,
            straight: false,
            offset: 0.,
            mix: 0.,
        }
    }
}
impl Process for Ensemble {
    // rate, depth ms, wave, phase degrees, feedback, pre-delay ms, mix
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.step = v(0) / self.rate;
        self.depth = v(1) / 1000. * self.rate;
        self.straight = p[2] > 0.5;
        self.offset = v(3) / 360.;
        self.feedback = v(4) / 100.;
        self.base = v(5) / 1000. * self.rate;
        self.mix = v(6) / 100.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            self.phase = (self.phase + self.step).fract();
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x);
                self.lines[ch].push(dry + self.last[ch] * self.feedback);
                let at = self.phase + self.offset * ch as f64;
                let sway = if self.straight { ramp(at) } else { swing(at) };
                let wet = self.lines[ch].tap_between(self.base + self.depth * sway);
                self.last[ch] = settle(wet);
                *x = narrow(dry * (1. - self.mix) + wet * self.mix);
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

/// Two chains of allpass sections whose outputs stay a quarter turn apart from
/// 15 Hz up. Pole places follow the published analog network of B. Hutchins.
#[derive(Clone, Copy, Default)]
struct Quadrature {
    a: [[f64; 6]; 2],
    z: [[[f64; 2]; 6]; 2],
}
impl Quadrature {
    fn design(rate: f64) -> Self {
        let poles = [
            [0.3609, 2.7412, 11.1573, 44.7581, 179.6242, 798.4578],
            [1.2524, 5.5671, 22.3423, 89.6271, 364.7914, 2770.1114],
        ];
        let turn = |p: f64| {
            let w = p * 15. * std::f64::consts::PI / (2. * rate);
            (w - 1.) / (w + 1.)
        };
        Self {
            a: poles.map(|chain| chain.map(turn)),
            z: Default::default(),
        }
    }
    #[inline]
    fn run(&mut self, x: f64) -> [f64; 2] {
        let mut out = [x; 2];
        for ((y, a), z) in out.iter_mut().zip(&self.a).zip(&mut self.z) {
            for (a, z) in a.iter().zip(z) {
                let new = a * (*y - z[1]) + z[0];
                *z = [*y, settle(new)];
                *y = new;
            }
        }
        out
    }
}

/// Moves every frequency by the same number of hertz.
pub struct Shifter {
    rate: f64,
    split: [Quadrature; 2],
    phase: f64,
    step: f64,
    mode: u8,
    feedback: f64,
    last: [f64; 2],
    mix: f64,
}
impl Shifter {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            split: [Quadrature::design(rate); 2],
            phase: 0.,
            step: 0.,
            mode: 0,
            feedback: 0.,
            last: [0.; 2],
            mix: 0.,
        }
    }
}
impl Process for Shifter {
    // mode, frequency, feedback, mix
    fn set(&mut self, p: &[f32]) {
        self.mode = p[0] as u8;
        self.step = f64::from(p[1]) / self.rate;
        // Two parts a quarter turn apart add up to the root of two at most.
        // Just short of that keeps every loop from growing.
        let most = if self.mode == 2 {
            1.
        } else {
            std::f64::consts::FRAC_1_SQRT_2
        };
        self.feedback = f64::from(p[2]) / 100. * 0.95 * most;
        self.mix = f64::from(p[3]) / 100.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            self.phase = (self.phase + self.step).fract();
            let (sin, cos) = (TAU * self.phase).sin_cos();
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x);
                let [a, b] = self.split[ch].run(dry + self.last[ch] * self.feedback);
                let (up, down) = (a * cos + b * sin, a * cos - b * sin);
                let wet = match (self.mode, ch) {
                    (0, _) | (3, 0) => up,
                    (1, _) | (3, _) => down,
                    _ => (up + down) * 0.5,
                };
                self.last[ch] = settle(wet);
                *x = narrow(dry * (1. - self.mix) + wet * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        for split in &mut self.split {
            split.z = Default::default();
        }
        (self.phase, self.last) = (0., [0.; 2]);
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        // The slowest section sits near three hertz.
        fade(0.5, self.feedback)
    }
}

const LONGEST_SIDE: f64 = 0.008;
/// Widens or narrows the difference between the sides, in three bands.
pub struct Width {
    rate: f64,
    mode: u8,
    bands: [f64; 3],
    split: [Section; 2],
    line: Line,
    turn: [Section; 3],
    late: usize,
    level: [f64; 2],
}
impl Width {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            mode: 0,
            bands: [1.; 3],
            split: Default::default(),
            line: Line::new((LONGEST_SIDE * rate) as usize + 2),
            turn: Default::default(),
            late: 0,
            level: [1.; 2],
        }
    }
}
impl Process for Width {
    // mode, width, low, mid, high, delay ms, level, pan
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.mode = p[0] as u8;
        let width = v(1) / 100.;
        self.bands = [2, 3, 4].map(|i| v(i) / 100. * width);
        self.split[0].one_pole(false, 300., self.rate);
        self.split[1].one_pole(true, 3_000., self.rate);
        for (s, hz) in self.turn.iter_mut().zip([250., 1_200., 5_000.]) {
            s.one_pole(false, hz, self.rate);
        }
        self.late = (v(5) / 1000. * self.rate).round() as usize;
        let pan = v(7) / 100.;
        self.level = [
            gain(v(6)) * (1. - pan.max(0.)),
            gain(v(6)) * (1. + pan.min(0.)),
        ];
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            let [left, right] = f.map(f64::from);
            let (mid, side) = ((left + right) / 2., (left - right) / 2.);
            // The other modes make a difference out of what both sides share.
            self.line.push(match self.mode {
                0 => side,
                1 => side + mid * 0.5,
                _ => {
                    let mut y = mid;
                    for s in &mut self.turn {
                        y = 2. * s.run(0, y) - y;
                    }
                    side + y * 0.5
                }
            });
            let late = self.line.tap(self.late);
            let low = self.split[0].run(0, late);
            let high = self.split[1].run(0, late);
            let [l, m, h] = self.bands;
            let side = low * l + (late - low - high) * m + high * h;
            f[0] = narrow((mid + side) * self.level[0]);
            f[1] = narrow((mid - side) * self.level[1]);
        }
        0.
    }
    fn reset(&mut self) {
        self.line.reset();
        self.split.iter_mut().for_each(Section::reset);
        self.turn.iter_mut().for_each(Section::reset);
    }
    fn tail(&self) -> f64 {
        let own = self.split.iter().chain(&self.turn).map(Section::ring);
        (own.sum::<f64>() + self.late as f64) / self.rate
    }
}

/// Places a sound by an oscillator or by its own loudness.
pub struct AutoPan {
    rate: f64,
    level: f64,
    width: f64,
    manual: f64,
    follow: bool,
    back: bool,
    step: f64,
    wave: u8,
    once: bool,
    trigger: bool,
    threshold: f64,
    attack: f64,
    release: f64,
    phase: f64,
    restart: Option<bool>,
    pending: bool,
    origin: f64,
    /// A single sweep has finished.
    done: bool,
    held: f64,
    armed: bool,
    noise: Noise,
    random: f64,
    place: f64,
    glide: f64,
    /// The session's tempo counts, and where its next sample lies once that is known.
    paced: bool,
    on: Option<Place>,
    /// That is to come, and everything waits for it.
    waits: bool,
    unit: Unit,
}
/// Anywhere between zero and one, the same each time for this cycle.
fn chance(cycle: i128, meter: u32) -> f64 {
    let mut n = (cycle as u64) ^ u64::from(meter) << 40 ^ 0x7a3d_91c5;
    n = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    n = (n ^ n >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    n = (n ^ n >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    (n ^ n >> 31) as f64 / u64::MAX as f64
}
impl AutoPan {
    const SEED: Noise = Noise::new(0x7a3d_91c5);
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            level: 1.,
            width: 1.,
            manual: 0.5,
            follow: false,
            back: false,
            step: 0.,
            wave: 0,
            once: false,
            trigger: false,
            threshold: 0.,
            attack: 0.,
            release: 0.,
            phase: 0.,
            done: false,
            restart: None,
            pending: false,
            origin: 0.,
            held: 0.,
            armed: true,
            noise: Self::SEED,
            random: 0.5,
            place: -1.,
            glide: pole(0.001, rate),
            paced: false,
            on: None,
            waits: false,
            unit: Unit::Bars(1),
        }
    }
}
/// Quarter notes in each duration.
const LENGTHS: [f64; 7] = [0.25, 0.5, 1., 2., 4., 8., 16.];
/// What they are in a session with other meters.
const UNITS: [Unit; 7] = [
    Unit::Parts(4),
    Unit::Parts(2),
    Unit::Beats(1),
    Unit::Beats(2),
    Unit::Bars(1),
    Unit::Bars(2),
    Unit::Bars(4),
];
impl Process for AutoPan {
    // output, width, manual, source, path, tempo, duration, wave, single, trigger,
    // threshold, attack, release, follow tempo
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.level = gain(v(0));
        self.width = v(1) / 100.;
        self.manual = v(2) / 100.;
        self.follow = p[3] > 0.5;
        self.back = p[4] > 0.5;
        let length = (p[6] as usize).min(6);
        self.step = v(5) / 60. / LENGTHS[length] / self.rate;
        (self.unit, self.paced) = (UNITS[length], p[13] > 0.5);
        self.wave = p[7] as u8;
        self.once = p[8] > 0.5;
        self.trigger = p[9] > 0.5;
        let restart = p[14] > 0.5;
        if self
            .restart
            .replace(restart)
            .is_some_and(|prior| prior != restart)
        {
            self.pending = true;
        }
        self.threshold = v(10);
        self.attack = pole(v(11) / 1000., self.rate);
        self.release = pole(v(12) / 1000., self.rate);
    }
    fn pace(&mut self, place: Option<&Place>) {
        (self.on, self.waits) = (place.copied(), place.is_none());
    }
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32 {
        if self.paced && self.waits {
            // Nothing has arrived yet, so nothing has begun.
            audio.fill([0.; 2]);
            return 0.;
        }
        let on = self.on.filter(|_| self.paced);
        // Only notes are counted from their meter on.
        let meter = match self.unit {
            Unit::Parts(_) => on.map_or(0, |on| on.on.meter.number),
            _ => 0,
        };
        let on = on.map(|on| on.wave(self.unit));
        // One that waits for its start runs by itself, at the tempo there is.
        let step = on.map_or(self.step, |on| on.pace());
        let mut on = on.filter(|_| !(self.once || self.trigger));
        if self.pending && !audio.is_empty() {
            self.pending = false;
            self.phase = 0.;
            self.done = false;
            self.origin = on.as_ref().map_or(0., |wave| wave.phase());
        }
        for (i, f) in audio.iter_mut().enumerate() {
            let over = db(peak(key.map_or(*f, |k| k[i]))) - self.threshold;
            // Twenty decibels over the threshold cross the whole field.
            let want = (over / 20.).clamp(0., 1.);
            let slow = if want > self.held {
                self.attack
            } else {
                self.release
            };
            self.held = rest(want + (self.held - want) * slow);
            if self.trigger && self.armed && over > 0. {
                (self.phase, self.done, self.armed) = (0., false, false);
            } else if self.held < 1e-3 && over <= 0. {
                self.armed = true;
            }
            if let Some(on) = &mut on {
                self.random = chance(on.cycle, meter);
                (self.phase, self.done) = ((on.phase() - self.origin).rem_euclid(1.), false);
                on.go_on();
            } else if !self.done {
                self.phase += step;
                if self.phase >= 1. {
                    self.phase = self.phase.fract();
                    self.random = self.noise.next() * 0.5 + 0.5;
                    if self.once {
                        (self.phase, self.done) = (0., true);
                    }
                }
            }
            let at = self.phase;
            let mut to = match self.wave {
                _ if self.follow => self.held,
                0 => swing(at),
                1 => ramp(at),
                2 => at,
                3 => 1. - at,
                4 => f64::from(u8::from(at >= 0.5)),
                _ => self.random,
            };
            if self.back {
                to = 1. - to;
            }
            let to = to * self.width + self.manual * (1. - self.width);
            // Corners of the wave are rounded over a millisecond.
            self.place = if self.place < 0. {
                to
            } else {
                to + (self.place - to) * self.glide
            };
            let x = (f64::from(f[0]) + f64::from(f[1])) / 2. * self.level;
            let (right, left) = (self.place * FRAC_PI_2).sin_cos();
            *f = [narrow(x * left), narrow(x * right)];
        }
        0.
    }
    fn reset(&mut self) {
        (self.phase, self.done, self.held) = (0., false, 0.);
        (self.armed, self.noise, self.random) = (true, Self::SEED, 0.5);
        (self.restart, self.pending, self.origin) = (None, false, 0.);
        self.place = -1.;
    }
}

/// Ring and frequency modulation or a tuned comb, moved by four sources.
pub struct Modular {
    rate: f64,
    level: f64,
    kind: u8,
    hertz: f64,
    amount: f64,
    source: u8,
    depth: f64,
    speed: f64,
    threshold: f64,
    slew: f64,
    phase: f64,
    slow: f64,
    held: f64,
    follow: f64,
    noise: Noise,
    lines: [Line; 2],
}
/// Longest sway of the frequency modulator, in seconds.
const BEND: f64 = 0.002;
/// Lowest note of the comb.
const COMB: f64 = 40.;
impl Modular {
    const SEED: Noise = Noise::new(0x3c6e_f372);
    pub fn new(rate: f64) -> Self {
        let line = || Line::new((rate / COMB) as usize + 4);
        Self {
            rate,
            level: 1.,
            kind: 0,
            hertz: 0.,
            amount: 0.,
            source: 0,
            depth: 0.,
            speed: 0.,
            threshold: 0.,
            slew: 0.,
            phase: 0.,
            slow: 0.,
            held: 0.,
            follow: 0.,
            noise: Self::SEED,
            lines: [line(), line()],
        }
    }
}
/// How much of the comb comes back around.
const RING: f64 = 0.85;
impl Process for Modular {
    // input, effect, frequency, amount, modulation, depth, rate, threshold, slewing
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.level = gain(v(0));
        self.kind = p[1] as u8;
        self.hertz = v(2);
        self.amount = v(3) / 100.;
        self.source = p[4] as u8;
        self.depth = v(5) / 100.;
        self.speed = v(6) / self.rate;
        self.threshold = v(7);
        self.slew = pole(0.002 * 250f64.powf(v(8) / 100.), self.rate);
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            let x = f.map(|x| f64::from(x) * self.level);
            let loud = x[0].abs().max(x[1].abs());
            self.follow = rest(loud + (self.follow - loud) * self.slew);
            self.slow += self.speed;
            if self.slow >= 1. {
                self.slow = self.slow.fract();
                let fresh = self.noise.next();
                if self.source == 2 || db(loud) >= self.threshold {
                    self.held = fresh;
                }
            }
            let sway = match self.source {
                0 => ramp(self.slow + 0.25) * 2. - 1.,
                1 => self.follow.min(1.),
                _ => self.held,
            };
            // Full depth moves the effect two octaves either way.
            let hertz = self.hertz * (sway * self.depth * 2.).exp2();
            let hertz = hertz.min(self.rate * 0.45);
            self.phase = (self.phase + hertz / self.rate).fract();
            let wave = (TAU * self.phase).sin();
            for (ch, x) in x.into_iter().enumerate() {
                let line = &mut self.lines[ch];
                let wet = match self.kind {
                    0 => {
                        line.push(x);
                        x * wave
                    }
                    1 => {
                        line.push(x);
                        line.tap_between(BEND * self.rate * (0.5 + 0.5 * wave))
                    }
                    n => {
                        let sign = if n == 2 { 1. } else { -1. };
                        let late = self.rate / hertz.max(COMB) - 1.;
                        let y = x * (1. - RING) + line.tap_between(late) * RING * sign;
                        line.push(y);
                        y * 2.
                    }
                };
                f[ch] = narrow(x * (1. - self.amount) + wet * self.amount);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        (self.phase, self.slow, self.held, self.follow) = (0., 0., 0., 0.);
        self.noise = Self::SEED;
    }
    fn tail(&self) -> f64 {
        match (self.amount > 0., self.kind) {
            (false, _) | (_, 0) => 0.,
            (_, 1) => BEND,
            // Two octaves below is the longest the comb gets.
            _ => {
                let low = self.hertz * (-2. * self.depth).exp2();
                fade(1. / low.max(COMB), RING)
            }
        }
    }
}

/// Four matched stages with resonance around them, moved by the envelope.
pub struct Ladder {
    rate: f64,
    cutoff: f64,
    around: f64,
    four: bool,
    sweep: f64,
    quick: [f64; 2],
    drive: f64,
    mix: f64,
    z: [[f64; 4]; 2],
    follow: f64,
}
impl Ladder {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            cutoff: 0.,
            around: 0.,
            four: true,
            sweep: 0.,
            quick: [0.; 2],
            drive: 1.,
            mix: 1.,
            z: [[0.; 4]; 2],
            follow: 0.,
        }
    }
}
impl Process for Ladder {
    // cutoff, resonance, poles, envelope, response, drive, mix
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.cutoff = v(0);
        // Resonance stops just short of an endless tone.
        self.around = v(1) / 10. * 3.9;
        self.four = p[2] > 0.5;
        self.sweep = v(3) / 10. * 5.;
        let times = if p[4] > 0.5 {
            [0.001, 0.05]
        } else {
            [0.02, 0.3]
        };
        self.quick = times.map(|t| pole(t, self.rate));
        self.drive = gain(v(5));
        self.mix = v(6) / 100.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            let loud = (peak(*f) * self.drive).min(1.);
            let slow = self.quick[usize::from(loud < self.follow)];
            self.follow = rest(loud + (self.follow - loud) * slow);
            let hz = self.cutoff * (self.sweep * self.follow).exp2();
            let g = (std::f64::consts::PI * hz.min(self.rate * 0.45) / self.rate).tan();
            let g1 = g / (1. + g);
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x);
                let z = &mut self.z[ch];
                // Solve the loop for the stage inputs, then bend what enters.
                let past = z.iter().fold(0., |sum, z| sum * g1 + z * (1. - g1));
                let four = g1.powi(4);
                let into = dry * self.drive * (1. + self.around * 0.5);
                let mut y = ((into - self.around * past) / (1. + self.around * four)).tanh();
                let mut taps = [0.; 4];
                for (z, tap) in z.iter_mut().zip(&mut taps) {
                    let step = (y - *z) * g1;
                    y = step + *z;
                    *z = settle(y + step);
                    *tap = y;
                }
                let wet = taps[if self.four { 3 } else { 1 }] / self.drive.max(1.);
                *x = narrow(dry * (1. - self.mix) + wet * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.z = [[0.; 4]; 2];
        self.follow = 0.;
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        // Resonance slows the decay by how close the loop comes to four.
        let left = 1. - (self.around / 4.).powf(0.25);
        7.6 / (std::f64::consts::TAU * self.cutoff * left.max(0.006)) + 0.001
    }
}

/// Up to twelve allpass stages that sweep together.
pub struct Phaser {
    rate: f64,
    stages: usize,
    center: f64,
    depth: f64,
    step: f64,
    phase: f64,
    feedback: f64,
    offset: f64,
    mix: f64,
    z: [[f64; 12]; 2],
    last: [f64; 2],
    soft: [Soft; 2],
}
impl Phaser {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            stages: 4,
            center: 0.,
            depth: 0.,
            step: 0.,
            phase: 0.,
            feedback: 0.,
            offset: 0.,
            mix: 0.,
            z: [[0.; 12]; 2],
            last: [0.; 2],
            soft: Default::default(),
        }
    }
}
impl Process for Phaser {
    // rate, depth, center, feedback, stages, spread degrees, mix
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.step = v(0) / self.rate;
        self.depth = v(1) / 100. * 2.;
        self.center = v(2);
        self.feedback = v(3) / 100.;
        self.stages = [4, 6, 8, 12][(p[4] as usize).min(3)];
        self.offset = v(5) / 360.;
        self.mix = v(6) / 100.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            self.phase = (self.phase + self.step).fract();
            for (ch, x) in f.iter_mut().enumerate() {
                let sway = swing(self.phase + self.offset * ch as f64) * 2. - 1.;
                let hz = (self.center * (self.depth * sway).exp2()).min(self.rate * 0.45);
                let t = (std::f64::consts::PI * hz / self.rate).tan();
                let g = t / (1. + t);
                let dry = f64::from(*x);
                // The curve only holds back what feeds around.
                let mut y = dry + self.soft[ch].run(self.last[ch]) * self.feedback;
                for z in &mut self.z[ch][..self.stages] {
                    let step = (y - *z) * g;
                    let low = step + *z;
                    *z = settle(low + step);
                    y = 2. * low - y;
                }
                self.last[ch] = settle(y);
                *x = narrow(dry * (1. - self.mix / 2.) + y * self.mix / 2.);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.z = [[0.; 12]; 2];
        (self.last, self.phase) = ([0.; 2], 0.);
        self.soft = Default::default();
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        let low = self.center * (-self.depth).exp2();
        fade(7.6 / (TAU * low), self.feedback)
    }
}

const TURN: f64 = 0.0012;
/// A horn and a drum that turn in front of two microphones.
pub struct Rotor {
    rate: f64,
    split: [Section; 2],
    lines: [Line; 2],
    phase: [f64; 2],
    speed: [f64; 2],
    want: [f64; 2],
    inertia: [f64; 2],
    spread: f64,
    balance: [f64; 2],
    drive: f64,
    soft: Soft,
    mix: f64,
    fresh: bool,
}
impl Rotor {
    pub fn new(rate: f64) -> Self {
        let line = || Line::new((TURN * 2. * rate) as usize + 4);
        Self {
            rate,
            split: Default::default(),
            lines: [line(), line()],
            phase: [0.; 2],
            speed: [0.; 2],
            want: [0.; 2],
            inertia: [0.; 2],
            spread: 0.,
            balance: [1.; 2],
            drive: 1.,
            soft: Soft::default(),
            mix: 1.,
            fresh: true,
        }
    }
}
impl Process for Rotor {
    // speed, slow Hz, fast Hz, change s, spread, balance, drive, mix
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let horn = [0., v(1), v(2)][(p[0] as usize).min(2)];
        // The heavy drum turns a little slower and takes longer to change.
        self.want = [horn / self.rate, horn * 0.86 / self.rate];
        self.inertia = [pole(v(3) / 3., self.rate), pole(v(3), self.rate)];
        for s in &mut self.split {
            s.design(super::filter::Shape::Low, 800., 0.5, 0., self.rate);
        }
        self.split[1].design(super::filter::Shape::High, 800., 0.5, 0., self.rate);
        self.spread = v(4) / 100. * 0.25;
        let tilt = v(5) / 100.;
        self.balance = [(1. + tilt).min(1.), (1. - tilt).min(1.)];
        self.drive = gain(v(6));
        self.mix = v(7) / 100.;
        if self.fresh {
            self.speed = self.want;
            self.fresh = false;
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            let mut x = (f64::from(f[0]) + f64::from(f[1])) / 2.;
            if self.drive > 1. {
                x = self.soft.run(x * self.drive) / self.drive.sqrt();
            }
            let bands = [-self.split[1].run(0, x), self.split[0].run(0, x)];
            for (i, band) in bands.into_iter().enumerate() {
                self.lines[i].push(band);
                let (want, now) = (self.want[i], &mut self.speed[i]);
                *now = want + (*now - want) * self.inertia[i];
                self.phase[i] = (self.phase[i] + *now).fract();
            }
            for (ch, out) in f.iter_mut().enumerate() {
                let mut wet = 0.;
                for i in 0..2 {
                    // Microphones stand apart around the cabinet.
                    let side = if ch == 0 { -1. } else { 1. };
                    let near = swing(self.phase[i] + self.spread * side + 0.5);
                    let (turn, shade) = if i == 0 { (1., 0.6) } else { (0.35, 0.35) };
                    let late = TURN * self.rate * (1. - near * turn);
                    let level = 1. - shade * (1. - near);
                    wet += self.lines[i].tap_between(late) * level * self.balance[i];
                }
                *out = narrow(f64::from(*out) * (1. - self.mix) + wet * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        self.split.iter_mut().for_each(Section::reset);
        (self.phase, self.speed) = ([0.; 2], self.want);
        self.soft = Soft::default();
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        TURN * 2. + self.split[0].ring() / self.rate
    }
}
