//! Tape, preamplifier, amplifier and rectifier colors. Original designs.
use super::{
    Ending, Frame, Process,
    dynamics::{peak, rest},
    filter::{Cut, Section, Shape, db, gain, narrow, pole},
    pedals::{Soft, swing},
};

/// White noise that repeats from every reset.
#[derive(Clone, Copy)]
pub(super) struct Noise(u32);
impl Noise {
    pub const fn new(seed: u32) -> Self {
        Self(seed)
    }
    /// Another one for each number, and the same for zero.
    pub fn apart(self, number: u32) -> Self {
        Self((self.0 ^ number.wrapping_mul(0x85eb_ca6b)).max(1))
    }
    /// Evenly spread between minus one and one.
    #[inline]
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / f64::from(u32::MAX) * 2. - 1.
    }
}
/// Seconds a chain of sections rings on.
fn ring(sections: &[&Section], rate: f64) -> f64 {
    sections.iter().map(|s| s.ring()).sum::<f64>() / rate
}

/// Tape saturation between a record and a playback curve.
pub struct Tape {
    rate: f64,
    /// Low bump, bias tilt and the upper edge.
    bump: Section,
    tilt: Section,
    edge: Section,
    floor: Section,
    narrow_band: bool,
    soft: [Soft; 2],
    push: f64,
    level: f64,
    hiss: f64,
    noise: Noise,
    ending: Ending,
}
impl Tape {
    const SEED: Noise = Noise::new(0x1f12_3bb5);
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            bump: Section::default(),
            tilt: Section::default(),
            edge: Section::default(),
            floor: Section::default(),
            narrow_band: false,
            soft: Default::default(),
            push: 1.,
            level: 1.,
            hiss: 0.,
            noise: Self::SEED,
            ending: Ending::default(),
        }
    }
}
impl Process for Tape {
    // drive, output, machine, formula, speed, noise dB, bias, calibration
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let (machine, speed) = (p[2] as usize, p[4] as usize);
        // Slower tape bumps lower down and loses its top earlier.
        let (low, high) = [(45., 11_000.), (65., 19_000.), (110., 26_000.)][speed.min(2)];
        let lift = [1.2, 0.7, 0.][machine.min(2)];
        self.bump.design(Shape::Peak, low, 0.8, lift, self.rate);
        self.narrow_band = machine == 2;
        let top = if self.narrow_band { 4_500. } else { high };
        self.edge.design(Shape::Low, top, 0.7, 0., self.rate);
        self.floor.design(Shape::High, 140., 0.7, 0., self.rate);
        // Too much bias dulls and cleans, too little does the opposite.
        self.tilt
            .design(Shape::HighShelf, 7_000., 0.6, -0.5 * v(6), self.rate);
        let formula = if p[3] > 0.5 { -4. } else { 0. };
        let marks = [-3., 0., 3.][(p[7] as usize).min(2)];
        self.push = gain(v(0) + marks + formula - 0.4 * v(6) - 6.);
        self.level = gain(v(1));
        self.hiss = if v(5) <= -84. { 0. } else { gain(v(5)) };
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            let hiss = self.hiss * self.ending.step();
            for (ch, x) in f.iter_mut().enumerate() {
                let mut y = self.tilt.run(ch, f64::from(*x));
                if hiss > 0. {
                    y += self.noise.next() * hiss;
                }
                y = self.soft[ch].run(y * self.push) / self.push;
                y = self.edge.run(ch, self.bump.run(ch, y));
                if self.narrow_band {
                    y = self.floor.run(ch, y);
                }
                *x = narrow(y * self.level);
            }
        }
        0.
    }
    fn reset(&mut self) {
        for s in [
            &mut self.bump,
            &mut self.tilt,
            &mut self.edge,
            &mut self.floor,
        ] {
            s.reset();
        }
        self.soft = Default::default();
        self.noise = Self::SEED;
    }
    fn ending(&mut self, ending: Ending) {
        self.ending = ending;
    }
    fn tail(&self) -> f64 {
        let all = [&self.bump, &self.tilt, &self.edge, &self.floor];
        ring(&all[..if self.narrow_band { 4 } else { 3 }], self.rate)
    }
}

/// Two gain stages behind three voicing bands, then a speaker curve.
pub struct Preamp {
    rate: f64,
    voice: [Section; 3],
    first: [Soft; 2],
    second: [Soft; 2],
    block: Section,
    speaker: [Cut; 2],
    tone: [Section; 2],
    push: [f64; 2],
    level: f64,
}
/// Leans one half of the wave into the curve, which adds even harmonics.
const LEAN: f64 = 0.15;
impl Preamp {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            voice: Default::default(),
            first: Default::default(),
            second: [Soft::at(LEAN); 2],
            block: Section::default(),
            speaker: Default::default(),
            tone: Default::default(),
            push: [1.; 2],
            level: 1.,
        }
    }
}
impl Process for Preamp {
    // preamp, buzz, punch, crunch, drive, low dB, high dB, level
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let r = self.rate;
        let lift = |i: usize| (v(i) - 5.) * 2.4;
        self.voice[0].design(Shape::LowShelf, 180., 0.6, lift(1), r);
        self.voice[1].design(Shape::Peak, 750., 0.7, lift(2), r);
        self.voice[2].design(Shape::HighShelf, 2_800., 0.6, lift(3), r);
        self.push = [gain((v(0) - 5.) * 5.), gain(v(4) * 3.6)];
        self.block.design(Shape::High, 25., 0.7, 0., r);
        self.speaker[0].design(true, 75., 2, r);
        self.speaker[1].design(false, 5_200., 4, r);
        self.tone[0].design(Shape::LowShelf, 160., 0.6, v(5), r);
        self.tone[1].design(Shape::HighShelf, 2_200., 0.6, v(6), r);
        self.level = gain((v(7) - 5.) * 4.8);
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let mut y = f64::from(*x);
                for band in &mut self.voice {
                    y = band.run(ch, y);
                }
                y = self.first[ch].run(y * self.push[0]);
                y = self.second[ch].run(y * self.push[1] + LEAN) - LEAN.tanh();
                y = self.block.run(ch, y);
                for cut in &mut self.speaker {
                    y = cut.run(ch, y);
                }
                for band in &mut self.tone {
                    y = band.run(ch, y);
                }
                *x = narrow(y * self.level);
            }
        }
        0.
    }
    fn reset(&mut self) {
        let sections = self.voice.iter_mut().chain(&mut self.tone);
        sections.chain([&mut self.block]).for_each(Section::reset);
        self.speaker.iter_mut().for_each(Cut::reset);
        self.first = Default::default();
        self.second = [Soft::at(LEAN); 2];
    }
    fn tail(&self) -> f64 {
        let sections = self.voice.iter().chain(&self.tone).chain([&self.block]);
        let own = sections.map(Section::ring).sum::<f64>();
        (own + self.speaker.iter().map(Cut::ring).sum::<f64>()) / self.rate
    }
}

/// Speaker cabinets: low edge, resonance, its height, bite, its height, top.
const CABINETS: [[f64; 6]; 5] = [
    [95., 130., 3., 2_600., 5., 5_200.], // One small speaker
    [80., 115., 4., 2_300., 3., 5_600.], // Two in an open back
    [70., 105., 5., 2_900., 4., 4_900.], // Four in a closed box
    [75., 120., 3., 3_400., 6., 6_400.], // Four bright ones
    [40., 75., 4., 1_500., 2., 3_800.],  // Bass
];
/// Gain of both stages in dB, lean, and how far the middle dips.
const VOICES: [[f64; 4]; 4] = [
    [2., 0., 0.05, -6.],   // Clean
    [16., 6., 0.2, -3.],   // Edge
    [28., 12., 0.12, 2.],  // Crunch
    [42., 14., 0.08, -4.], // Lead
];
/// Gate, two stages with a tone stack between them, tremolo and a cabinet.
pub struct Amp {
    rate: f64,
    on: [bool; 2],
    trims: [f64; 2],
    threshold: f64,
    release: f64,
    open: f64,
    fall: f64,
    follow: f64,
    tight: Section,
    bright: Section,
    stages: [[Soft; 2]; 3],
    push: [f64; 3],
    lean: f64,
    block: Section,
    stack: [Section; 4],
    phase: f64,
    step: f64,
    depth: f64,
    cabinet: [Section; 4],
    cone: [Soft; 2],
    breakup: f64,
}
impl Amp {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            on: [true; 2],
            trims: [1.; 2],
            threshold: -90.,
            release: 0.,
            open: 0.,
            fall: pole(0.01, rate),
            follow: 0.,
            tight: Section::default(),
            bright: Section::default(),
            stages: Default::default(),
            push: [1.; 3],
            lean: 0.,
            block: Section::default(),
            stack: Default::default(),
            phase: 0.,
            step: 0.,
            depth: 0.,
            cabinet: Default::default(),
            cone: Default::default(),
            breakup: 0.,
        }
    }
    fn sections(&self) -> impl Iterator<Item = &Section> {
        let amp = [&self.tight, &self.bright, &self.block].into_iter();
        let amp = amp.chain(&self.stack).filter(|_| self.on[0]);
        amp.chain(self.cabinet.iter().filter(|_| self.on[1]))
    }
}
impl Process for Amp {
    // input, output, gate threshold, gate release ms, amp on, voice, gain 1, gain 2, bass,
    // middle, treble, presence, master, bright, tremolo depth, rate, cabinet on, cabinet, breakup
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        let r = self.rate;
        self.trims = [gain(v(0)), gain(v(1))];
        self.threshold = v(2);
        self.release = pole(v(3) / 1000., r);
        self.on = [p[4] > 0.5, p[16] > 0.5];
        let [first, second, lean, dip] = VOICES[(p[5] as usize).min(3)];
        let turn = |i: usize| (v(i) - 5.) * 3.;
        self.push = [
            gain(first + turn(6)),
            gain(second + turn(7)),
            gain((v(12) - 5.) * 2.4),
        ];
        let sides = [1., -1.];
        for (stage, side) in self.stages.iter_mut().zip(sides) {
            for s in stage {
                s.lean(self.lean * side, lean * side);
            }
        }
        self.lean = lean;
        self.tight.design(Shape::High, 60. + first * 2., 0.7, 0., r);
        let bright = if p[13] > 0.5 { 6. } else { 0. };
        self.bright.design(Shape::HighShelf, 1_800., 0.6, bright, r);
        self.block.design(Shape::High, 20., 0.7, 0., r);
        let tone = |i: usize| (v(i) - 5.) * 2.4;
        self.stack[0].design(Shape::LowShelf, 130., 0.6, tone(8), r);
        self.stack[1].design(Shape::Peak, 550., 0.6, tone(9) + dip, r);
        self.stack[2].design(Shape::HighShelf, 1_900., 0.6, tone(10), r);
        self.stack[3].design(Shape::HighShelf, 4_000., 0.7, tone(11) * 0.7, r);
        self.depth = v(14) / 10.;
        self.step = 0.5 * 24f64.powf(v(15) / 10.) / r;
        let [low, thump, high, bite, edge, top] = CABINETS[(p[17] as usize).min(4)];
        self.cabinet[0].design(Shape::High, low, 0.8, 0., r);
        self.cabinet[1].design(Shape::Peak, thump, 1.4, high, r);
        self.cabinet[2].design(Shape::Peak, bite, 1.2, edge, r);
        self.cabinet[3].design(Shape::Low, top, 0.9, 0., r);
        self.breakup = v(18) / 10. * 2.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let attack = pole(0.0005, self.rate);
        for f in audio {
            self.phase = (self.phase + self.step).fract();
            self.follow = peak(*f).max(rest(self.follow * self.fall));
            let heard = self.threshold <= -90. || db(self.follow) >= self.threshold;
            let (want, slow) = if heard {
                (1., attack)
            } else {
                (0., self.release)
            };
            self.open = rest(want + (self.open - want) * slow);
            let shake = self.trims[1] * (1. - self.depth * swing(self.phase));
            for (ch, x) in f.iter_mut().enumerate() {
                let mut y = f64::from(*x) * self.trims[0] * self.open;
                if self.on[0] {
                    y = self.bright.run(ch, self.tight.run(ch, y));
                    let bend = |s: &mut Soft, x: f64, lean: f64| s.run(x + lean) - lean.tanh();
                    y = bend(&mut self.stages[0][ch], y * self.push[0], self.lean);
                    y = bend(&mut self.stages[1][ch], y * self.push[1], -self.lean);
                    y = self.block.run(ch, y);
                    for band in &mut self.stack {
                        y = band.run(ch, y);
                    }
                    y = self.stages[2][ch].run(y * self.push[2]) * 0.5;
                }
                if self.on[1] {
                    if self.breakup > 0. {
                        y = self.cone[ch].run(y * (1. + self.breakup)) / (1. + self.breakup);
                    }
                    for s in &mut self.cabinet {
                        y = s.run(ch, y);
                    }
                }
                *x = narrow(y * shake);
            }
        }
        0.
    }
    fn reset(&mut self) {
        let sections = self.stack.iter_mut().chain(&mut self.cabinet);
        let single = [&mut self.tight, &mut self.bright, &mut self.block];
        sections.chain(single).for_each(Section::reset);
        let [a, b] = [self.lean, -self.lean].map(|x| [Soft::at(x); 2]);
        self.stages = [a, b, Default::default()];
        self.cone = Default::default();
        (self.open, self.follow, self.phase) = (0., 0., 0.);
    }
    fn tail(&self) -> f64 {
        self.sections().map(Section::ring).sum::<f64>() / self.rate
    }
}

/// Gentle console color: odd harmonics one way, even harmonics the other.
pub struct Warmth {
    rate: f64,
    soft: [Soft; 2],
    before: Section,
    after: Section,
    amount: f64,
    lean: f64,
}
impl Warmth {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            soft: Default::default(),
            before: Section::default(),
            after: Section::default(),
            amount: 0.,
            lean: 0.,
        }
    }
}
impl Process for Warmth {
    // drive, tone
    fn set(&mut self, p: &[f32]) {
        let (drive, tone) = (f64::from(p[0]), f64::from(p[1]));
        self.amount = drive.abs() / 6.;
        let side = if drive > 0. { 0.35 } else { 0. };
        for s in &mut self.soft {
            s.lean(self.lean, side);
        }
        self.lean = side;
        // The tone leans into the curve and back out, so level stays put.
        let lean = tone * 1.2;
        self.before
            .design(Shape::HighShelf, 1_500., 0.5, lean, self.rate);
        self.after
            .design(Shape::HighShelf, 1_500., 0.5, -lean, self.rate);
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        if self.amount == 0. {
            return 0.;
        }
        let push = 0.3 + self.amount * 0.9;
        let lean = self.lean;
        // The slope at rest, taken out again to keep quiet audio at its level.
        let slope = 1. - f64::tanh(lean).powi(2);
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let y = self.before.run(ch, f64::from(*x));
                let y = (self.soft[ch].run(y * push + lean) - lean.tanh()) / (push * slope);
                *x = narrow(self.after.run(ch, y));
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.soft = [Soft::at(self.lean); 2];
        self.before.reset();
        self.after.reset();
    }
    fn tail(&self) -> f64 {
        if self.amount == 0. {
            return 0.;
        }
        ring(&[&self.before, &self.after], self.rate)
    }
}

/// Folds or halves waves by turning them over between zero crossings.
pub struct Rectifier {
    rate: f64,
    before: Cut,
    after: Cut,
    open: [bool; 2],
    kind: u8,
    level: f64,
    mix: f64,
    last: [f64; 2],
    /// Half waves counted in pairs, and the peak of the latest upper half.
    turn: [bool; 2],
    top: [f64; 2],
}
const THRU: f32 = 22_000.;
impl Rectifier {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            before: Cut::default(),
            after: Cut::default(),
            open: [true; 2],
            kind: 0,
            level: 1.,
            mix: 1.,
            last: [0.; 2],
            turn: [false; 2],
            top: [0.; 2],
        }
    }
}
impl Process for Rectifier {
    // pre filter, kind, gain, post filter, mix
    fn set(&mut self, p: &[f32]) {
        self.open = [p[0] >= THRU, p[3] >= THRU];
        self.before.design(false, p[0].into(), 4, self.rate);
        self.after.design(false, p[3].into(), 4, self.rate);
        self.kind = p[1] as u8;
        self.level = gain(p[2].into());
        self.mix = f64::from(p[4]) / 100.;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let dry = f64::from(*x);
                let y = if self.open[0] {
                    dry
                } else {
                    self.before.run(ch, dry)
                };
                if y > 0. && self.last[ch] <= 0. {
                    self.turn[ch] = !self.turn[ch];
                    self.top[ch] = 0.;
                }
                self.last[ch] = y;
                self.top[ch] = self.top[ch].max(y);
                let side = if self.turn[ch] { 1. } else { -1. };
                let bent = match self.kind {
                    0 => y.abs(),
                    1 => -y.abs(),
                    2 => y.abs() * side,
                    // Holds the peak through the lower half. Silence lets go.
                    _ if y < 0. => self.top[ch] * side,
                    _ => y * side,
                } * self.level;
                let wet = if self.open[1] {
                    bent
                } else {
                    self.after.run(ch, bent)
                };
                *x = narrow(dry * (1. - self.mix) + wet * self.mix);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.before.reset();
        self.after.reset();
        self.last = [0.; 2];
        self.turn = [false; 2];
        self.top = [0.; 2];
    }
    fn tail(&self) -> f64 {
        if self.mix == 0. {
            return 0.;
        }
        let filters = [&self.before, &self.after].into_iter().zip(self.open);
        filters.filter(|f| !f.1).map(|f| f.0.ring()).sum::<f64>() / self.rate
    }
}
