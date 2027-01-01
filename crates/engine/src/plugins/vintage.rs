//! Processors in the manner of classic hardware. Original designs, with
//! detectors and curves of our own.
use super::{
    Frame, Process, Rest, TILE,
    dynamics::{Compressor, over, peak, rest},
    filter::{Section, Shape, db, gain, narrow, pole},
};

/// Fast limiter driven by its input level against a fixed threshold.
pub struct Fet {
    rate: f64,
    drive: f64,
    level: f64,
    threshold: f64,
    slope: f64,
    knee: f64,
    attack: f64,
    release: [f64; 2],
    /// Reduction now, and the slower average that lengthens the release.
    held: f64,
    slow: f64,
}
impl Fet {
    /// Settings on the marks where quiet audio keeps its level.
    const UNITY: [f64; 2] = [-30., -18.];
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            drive: 1.,
            level: 1.,
            threshold: 0.,
            slope: 0.,
            knee: 0.,
            attack: 0.,
            release: [0.; 2],
            held: 0.,
            slow: 0.,
        }
    }
}
/// The bottom of a hardware knob is silence.
fn mark(at: f32, unity: f64) -> f64 {
    if at <= -60. {
        0.
    } else {
        gain(f64::from(at) - unity)
    }
}
impl Fet {
    fn each(&mut self, audio: &mut [Frame], beside: Option<Rest<'_>>) -> f32 {
        let mut most = 0f64;
        for (i, f) in audio.iter_mut().enumerate() {
            let others = beside.iter().flat_map(|b| b.at(i)).map(peak);
            let level = db(others.fold(peak(*f), f64::max) * self.drive);
            let want = over(level, self.threshold, self.slope, self.knee);
            if want < self.held {
                self.held = want + (self.held - want) * self.attack;
            } else {
                // Long passages of reduction let go more slowly than peaks.
                let floor = want.min(self.slow * 0.5);
                self.held = floor + (self.held - floor) * self.release[0];
            }
            self.held = rest(self.held);
            self.slow = rest(self.held + (self.slow - self.held) * self.release[1]);
            most = most.min(self.held);
            let g = gain(self.held) * self.drive * self.level;
            *f = f.map(|x| narrow(f64::from(x) * g));
        }
        most as f32
    }
}
impl Process for Fet {
    // input, output, attack us, release ms, ratio
    fn set(&mut self, p: &[f32]) {
        self.drive = mark(p[0], Self::UNITY[0]);
        self.level = mark(p[1], Self::UNITY[1]);
        self.attack = pole(f64::from(p[2]) / 1e6, self.rate);
        let release = f64::from(p[3]) / 1000.;
        self.release = [pole(release, self.rate), pole(release * 4., self.rate)];
        // Higher ratios start later and bend sooner. All buttons together
        // start early and clamp hard.
        let (ratio, threshold, knee) = [
            (4., -24., 8.),
            (8., -22., 5.),
            (12., -21., 3.),
            (20., -20., 2.),
            (16., -28., 0.),
        ][(p[4] as usize).min(4)];
        self.slope = 1. / ratio - 1.;
        self.threshold = threshold;
        self.knee = knee;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        self.each(audio, None)
    }
    fn link(&mut self, _: usize) -> bool {
        true
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        self.each(audio, Some(beside))
    }
    fn reset(&mut self) {
        (self.held, self.slow) = (0., 0.);
    }
}

/// Smooth leveler. Its release starts quickly and then takes seconds, longer
/// after heavy or lasting reduction.
pub struct Opto {
    rate: f64,
    threshold: f64,
    slope: f64,
    knee: f64,
    makeup: f64,
    attack: f64,
    fast: f64,
    /// Slow release after light and after heavy reduction.
    slow: [f64; 2],
    charge: f64,
    split: Section,
    /// Those of other pairs of channels that count as well.
    more: Vec<Section>,
    /// Share of the lows that still reaches the detector.
    lows: f64,
    quick: f64,
    glow: f64,
    memory: f64,
}
impl Opto {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            threshold: 0.,
            slope: 0.,
            knee: 0.,
            makeup: 1.,
            attack: 0.,
            fast: 0.,
            slow: [0.; 2],
            charge: 0.,
            split: Section::default(),
            more: vec![],
            lows: 1.,
            quick: 0.,
            glow: 0.,
            memory: 0.,
        }
    }
}
impl Opto {
    fn each(&mut self, audio: &mut [Frame], beside: Option<Rest<'_>>) -> f32 {
        let mut most = 0f64;
        for (i, f) in audio.iter_mut().enumerate() {
            let lows = self.lows;
            let hear = |split: &mut Section, f: Frame| {
                let mut heard = [0f32; 2];
                for ch in 0..2 {
                    let x = f64::from(f[ch]);
                    let low = split.run(ch, x);
                    heard[ch] = narrow(x - low * (1. - lows));
                }
                peak(heard)
            };
            let mut level = hear(&mut self.split, *f);
            for (split, x) in self
                .more
                .iter_mut()
                .zip(beside.iter().flat_map(|b| b.at(i)))
            {
                level = level.max(hear(split, x));
            }
            let want = over(db(level), self.threshold, self.slope, self.knee);
            // Half of the reduction lets go at once and half glows on.
            let half = want / 2.;
            let step = |now: f64, rate: f64| {
                let c = if half < now { self.attack } else { rate };
                rest(half + (now - half) * c)
            };
            let share = (-self.memory / 10.).clamp(0., 1.);
            let glow = self.slow[0] + (self.slow[1] - self.slow[0]) * share;
            self.quick = step(self.quick, self.fast);
            self.glow = step(self.glow, glow);
            let held = self.quick + self.glow;
            self.memory = rest(held + (self.memory - held) * self.charge);
            most = most.min(held);
            let g = gain(held) * self.makeup;
            *f = f.map(|x| narrow(f64::from(x) * g));
        }
        most as f32
    }
}
impl Process for Opto {
    // peak reduction, gain, limit, emphasis, speed
    fn set(&mut self, p: &[f32]) {
        self.threshold = 10. - 0.6 * f64::from(p[0]);
        self.makeup = if p[1] <= 0. {
            0.
        } else {
            gain(0.6 * (f64::from(p[1]) - 40.))
        };
        let limit = p[2] > 0.5;
        (self.slope, self.knee) = if p[0] <= 0. {
            (0., 0.)
        } else if limit {
            (1. / 10. - 1., 8.)
        } else {
            (1. / 3. - 1., 16.)
        };
        for split in self.more.iter_mut().chain([&mut self.split]) {
            split.one_pole(false, 1_000., self.rate);
        }
        self.lows = 1. - f64::from(p[3]) / 100.;
        let quick = p[4] > 0.5;
        let time = |a: f64, b: f64| pole(if quick { b } else { a }, self.rate);
        self.attack = time(0.01, 0.0015);
        self.fast = time(0.06, 0.04);
        self.slow = [time(0.6, 0.3), time(4., 1.5)];
        self.charge = time(1.5, 1.);
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        self.each(audio, None)
    }
    fn link(&mut self, others: usize) -> bool {
        self.more = vec![self.split; others];
        true
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        self.each(audio, Some(beside))
    }
    fn reset(&mut self) {
        self.more.iter_mut().for_each(Section::reset);
        self.split.reset();
        (self.quick, self.glow, self.memory) = (0., 0., 0.);
    }
}

/// Broad program equalizer. Boost and cut of the lows work side by side, so
/// using both lifts the bottom and dips just above it.
pub struct Program {
    rate: f64,
    bands: [Section; 4],
    /// Seconds the active bands ring on.
    ring: f64,
}
impl Program {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            bands: Default::default(),
            ring: 0.,
        }
    }
}
impl Process for Program {
    // low frequency, low boost, low cut, high frequency, bandwidth, high boost,
    // high cut, high cut frequency
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]) / 10.;
        let low = [20., 30., 60., 100.][(p[0] as usize).min(3)];
        let high = [3e3, 4e3, 5e3, 8e3, 10e3, 12e3, 16e3][(p[3] as usize).min(6)];
        let top = [5e3, 10e3, 20e3][(p[7] as usize).min(2)];
        let wide = v(4);
        // A broad peak reaches less far than a sharp one.
        let lift = v(5) * (18. - 8. * wide);
        let q = 2.5 * (0.4f64 / 2.5).powf(wide);
        // The boost feeds around the cut, so together they never cancel out.
        let dip = v(2) * -17.5 * (1. - 0.7 * v(1));
        self.ring = 0.;
        for (band, shape, hz, q, db) in [
            (0, Shape::LowShelf, low * 2., 0.5, v(1) * 13.5),
            (1, Shape::LowShelf, low * 5., 0.5, dip),
            (2, Shape::Peak, high, q, lift),
            (3, Shape::HighShelf, top, 0.5, v(6) * -16.),
        ] {
            self.bands[band].design(shape, hz, q, db, self.rate);
            self.ring += self.bands[band].ring() / self.rate;
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let y = f64::from(*x);
                *x = narrow(self.bands.iter_mut().fold(y, |y, b| b.run(ch, y)));
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.bands.iter_mut().for_each(Section::reset);
    }
    fn tail(&self) -> f64 {
        self.ring
    }
}

/// Compressor with trims and a blend of the dry signal.
pub struct Modern {
    comp: Compressor,
    trim: f64,
    level: f64,
    dry: f64,
    listen: bool,
    held: [Frame; TILE],
}
impl Modern {
    pub fn new(rate: f64) -> Self {
        Self {
            comp: Compressor::new(rate),
            trim: 1.,
            level: 1.,
            dry: 0.,
            listen: false,
            held: [[0.; 2]; TILE],
        }
    }
}
impl Modern {
    fn each(
        &mut self,
        audio: &mut [Frame],
        run: impl FnOnce(&mut Compressor, &mut [Frame]) -> f32,
    ) -> f32 {
        let count = audio.len();
        for (held, f) in self.held.iter_mut().zip(audio.iter_mut()) {
            *f = f.map(|x| narrow(f64::from(x) * self.trim));
            *held = *f;
        }
        let most = run(&mut self.comp, audio);
        if self.listen {
            // Only the detector is on show, so nothing is blended in.
            return most;
        }
        for (dry, f) in self.held[..count].iter().zip(audio) {
            for ch in 0..2 {
                let mix = f64::from(f[ch]) * (1. - self.dry) + f64::from(dry[ch]) * self.dry;
                f[ch] = narrow(mix * self.level);
            }
        }
        most
    }
}
impl Process for Modern {
    // input, output, dry, then the compressor's ten
    fn set(&mut self, p: &[f32]) {
        self.trim = gain(p[0].into());
        self.comp.trim = self.trim;
        self.level = gain(p[1].into());
        self.dry = f64::from(p[2]) / 100.;
        self.listen = p[12] > 0.5;
        self.comp.set(&p[3..13]);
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
        self.each(audio, |comp, audio| comp.run_apart(audio, key, own))
    }
    fn link(&mut self, others: usize) -> bool {
        self.comp.link(others)
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        self.each(audio, |comp, audio| comp.run_linked(audio, beside))
    }
    fn reset(&mut self) {
        self.comp.reset();
    }
    fn tail(&self) -> f64 {
        self.comp.tail()
    }
}
