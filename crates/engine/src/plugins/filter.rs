//! Filter sections and small building blocks shared by the processors.
use std::f64::consts::{PI, SQRT_2};

/// Settle inaudible residue so recursive states cannot turn subnormal.
#[inline]
pub fn settle(x: f64) -> f64 {
    if x.abs() < 1e-18 { 0. } else { x }
}

/// Leave double precision for a stage's output without reaching infinity,
/// which no recursive stage behind it could recover from.
#[inline]
pub fn narrow(x: f64) -> f32 {
    x.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Low,
    High,
    Notch,
    Peak,
    /// Turns phase alone.
    All,
    LowShelf,
    HighShelf,
}
#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Order {
    #[default]
    Flat,
    First,
    Second,
}
/// State-variable section with trapezoidal integrators. Its states are the
/// integrator values themselves, so coefficients may move at any time without
/// the stored energy growing.
#[derive(Clone, Copy, Default, Debug)]
pub struct Section {
    order: Order,
    a: [f64; 3],
    mix: [f64; 3],
    z: [[f64; 2]; 2],
}
impl Section {
    pub fn design(&mut self, shape: Shape, hz: f64, q: f64, db: f64, rate: f64) {
        let mut g = (PI * hz.clamp(1., rate * 0.49) / rate).tan();
        let mut k = 1. / q.max(0.01);
        let a = 10f64.powf(db / 40.);
        self.mix = match shape {
            Shape::Low => [0., 0., 1.],
            Shape::High => [1., -k, -1.],
            Shape::Notch => [1., -k, 0.],
            Shape::All => [1., -2. * k, 0.],
            Shape::Peak => {
                k /= a;
                [1., k * (a * a - 1.), 0.]
            }
            Shape::LowShelf => {
                g /= a.sqrt();
                [1., k * (a - 1.), a * a - 1.]
            }
            Shape::HighShelf => {
                g *= a.sqrt();
                [a * a, k * (1. - a) * a, 1. - a * a]
            }
        };
        let first = 1. / (1. + g * (g + k));
        self.a = [first, g * first, g * g * first];
        self.order = Order::Second;
    }
    /// First-order section for odd slopes.
    pub fn one_pole(&mut self, high: bool, hz: f64, rate: f64) {
        let g = (PI * hz.clamp(1., rate * 0.49) / rate).tan();
        self.a = [g / (1. + g), 0., 0.];
        self.mix = if high { [1., 0., -1.] } else { [0., 0., 1.] };
        self.order = Order::First;
    }
    pub fn flat(&mut self) {
        self.order = Order::Flat;
    }
    #[inline]
    pub fn run(&mut self, ch: usize, x: f64) -> f64 {
        let z = &mut self.z[ch];
        let (band, low) = match self.order {
            Order::Flat => return x,
            Order::First => {
                let v = (x - z[0]) * self.a[0];
                let low = v + z[0];
                z[0] = settle(low + v);
                (0., low)
            }
            Order::Second => {
                let v = x - z[1];
                let band = self.a[0] * z[0] + self.a[1] * v;
                let low = z[1] + self.a[1] * z[0] + self.a[2] * v;
                *z = [settle(2. * band - z[0]), settle(2. * low - z[1])];
                (band, low)
            }
        };
        self.mix[0] * x + self.mix[1] * band + self.mix[2] * low
    }
    pub fn reset(&mut self) {
        self.z = [[0.; 2]; 2];
    }
    /// Frames until the response is sixty decibels down, from the slowest pole.
    pub fn ring(&self) -> f64 {
        if self.mix == [1., 0., 0.] {
            // A band at zero gain passes audio through.
            return 0.;
        }
        let pole = match self.order {
            Order::Flat => return 0.,
            Order::First => (1. - 2. * self.a[0]).abs(),
            Order::Second => {
                let product = 2. * (self.a[0] + self.a[2]) - 1.;
                let half = self.a[0] - self.a[2];
                let split = half * half - product;
                if split > 0. {
                    half.abs() + split.sqrt()
                } else {
                    product.max(0.).sqrt()
                }
            }
        };
        // The margin covers the first frames, where poles add up.
        4. + 7.6 / -pole.clamp(1e-3, 1. - 1e-9).ln()
    }
}

/// 6, 12, 18 or 24 dB per octave Butterworth cut.
#[derive(Clone, Copy, Default)]
pub struct Cut([Section; 2]);
impl Cut {
    pub fn design(&mut self, high: bool, hz: f64, order: u8, rate: f64) {
        let shape = if high { Shape::High } else { Shape::Low };
        let [a, b] = &mut self.0;
        match order {
            0 | 1 => {
                a.one_pole(high, hz, rate);
                b.flat();
            }
            2 => {
                a.design(shape, hz, 1. / SQRT_2, 0., rate);
                b.flat();
            }
            3 => {
                a.design(shape, hz, 1., 0., rate);
                b.one_pole(high, hz, rate);
            }
            _ => {
                a.design(shape, hz, 0.541_196_1, 0., rate);
                b.design(shape, hz, 1.306_563, 0., rate);
            }
        }
    }
    #[inline]
    pub fn run(&mut self, ch: usize, x: f64) -> f64 {
        let y = self.0[0].run(ch, x);
        self.0[1].run(ch, y)
    }
    pub fn reset(&mut self) {
        self.0.iter_mut().for_each(Section::reset);
    }
    /// Frames until the response is sixty decibels down.
    pub fn ring(&self) -> f64 {
        self.0.iter().map(Section::ring).sum()
    }
}

/// Fixed-capacity delay with a movable read point.
#[derive(Default)]
pub struct Line {
    data: Vec<f64>,
    at: usize,
    /// Entries written since the last reset. Older ones read as silence, which
    /// makes a reset constant time however long the line is.
    valid: usize,
}
impl Line {
    pub fn new(frames: usize) -> Self {
        Self {
            data: vec![0.; frames.max(1) + 1],
            at: 0,
            valid: 0,
        }
    }
    /// The value written `frames` pushes ago. Zero is the latest push.
    #[inline]
    pub fn tap(&self, frames: usize) -> f64 {
        let n = self.data.len();
        let frames = frames.min(n - 1);
        if frames >= self.valid {
            return 0.;
        }
        let i = self.at + n - frames;
        self.data[if i >= n { i - n } else { i }]
    }
    #[inline]
    pub fn tap_between(&self, frames: f64) -> f64 {
        let whole = frames.max(0.).floor();
        let t = frames.max(0.) - whole;
        let i = whole as usize;
        self.tap(i) * (1. - t) + self.tap(i + 1) * t
    }
    #[inline]
    pub fn push(&mut self, x: f64) {
        self.at += 1;
        if self.at >= self.data.len() {
            self.at = 0;
        }
        self.data[self.at] = settle(x);
        self.valid = (self.valid + 1).min(self.data.len());
    }
    pub fn reset(&mut self) {
        self.valid = 0;
    }
}

pub fn db(gain: f64) -> f64 {
    20. * gain.max(1e-9).log10()
}
pub fn gain(db: f64) -> f64 {
    10f64.powf(db / 20.)
}
/// One-pole coefficient reaching 1 - 1/e of a step in the given time.
pub fn pole(seconds: f64, rate: f64) -> f64 {
    (-1. / (seconds.max(1e-6) * rate)).exp()
}
