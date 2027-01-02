use super::{
    Frame, Process,
    filter::{Cut, Section, Shape, gain, narrow},
};

/// Match the track balance law, with no transfer between channels.
pub struct Balance(Frame);
impl Balance {
    pub fn new() -> Self {
        Self([1.; 2])
    }
}
impl Process for Balance {
    fn set(&mut self, p: &[f32]) {
        self.0 = [1. - p[0].max(0.), 1. + p[0].min(0.)];
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for [left, right] in audio {
            *left *= self.0[0];
            *right *= self.0[1];
        }
        0.
    }
    fn reset(&mut self) {}
}

pub struct Trim(f32);
impl Trim {
    pub fn new() -> Self {
        Self(1.)
    }
}
impl Process for Trim {
    // gain dB, twelve dB range, invert, mute
    fn set(&mut self, p: &[f32]) {
        let top = [6., 12., 36.][(p[1] as usize).min(2)];
        let g = if p[0] <= -96. || p[3] > 0.5 {
            0.
        } else {
            gain(f64::from(p[0].min(top)))
        };
        self.0 = if p[2] > 0.5 { -g } else { g } as f32;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for x in audio.iter_mut().flatten() {
            *x = narrow(f64::from(*x) * f64::from(self.0));
        }
        0.
    }
    fn reset(&mut self) {}
}

/// One selectable filter: high pass, notch, high shelf, low shelf, peak, low pass.
pub struct Single {
    rate: f64,
    pre: f64,
    cut: Cut,
    band: Section,
    cuts: bool,
}
impl Single {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            pre: 1.,
            cut: Cut::default(),
            band: Section::default(),
            cuts: false,
        }
    }
}
impl Process for Single {
    // type, frequency, Q, gain, slope, input gain, invert
    fn set(&mut self, p: &[f32]) {
        self.pre = gain(p[5].into()) * if p[6] > 0.5 { -1. } else { 1. };
        let hz = f64::from(p[1]);
        let shape = match p[0] as u8 {
            1 => Shape::Notch,
            2 => Shape::HighShelf,
            3 => Shape::LowShelf,
            4 => Shape::Peak,
            n => {
                self.cuts = true;
                return self.cut.design(n == 0, hz, p[4] as u8 + 1, self.rate);
            }
        };
        self.cuts = false;
        self.band
            .design(shape, hz, p[2].into(), p[3].into(), self.rate);
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let y = f64::from(*x) * self.pre;
                *x = narrow(if self.cuts {
                    self.cut.run(ch, y)
                } else {
                    self.band.run(ch, y)
                });
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.cut.reset();
        self.band.reset();
    }
    fn tail(&self) -> f64 {
        let frames = if self.cuts {
            self.cut.ring()
        } else {
            self.band.ring()
        };
        frames / self.rate
    }
}

/// Two cut or notch bands and five gain bands.
pub struct Seven {
    rate: f64,
    levels: [f64; 2],
    cuts: [Cut; 2],
    notches: [Section; 2],
    bands: [Section; 5],
    /// Off, cut or notch for each outer band.
    outer: [u8; 2],
    on: [bool; 5],
}
impl Seven {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            levels: [1.; 2],
            cuts: Default::default(),
            notches: Default::default(),
            bands: Default::default(),
            outer: [0; 2],
            on: [false; 5],
        }
    }
}
impl Process for Seven {
    // in, out, invert, then on/notch/freq/Q/slope for both outer bands, then
    // on/peak/freq/Q/gain for the shelves and on/freq/Q/gain for the middle.
    fn set(&mut self, p: &[f32]) {
        self.levels = [
            gain(p[0].into()) * if p[2] > 0.5 { -1. } else { 1. },
            gain(p[1].into()),
        ];
        for i in 0..2 {
            let b = &p[3 + i * 5..][..5];
            self.outer[i] = if b[0] < 0.5 {
                0
            } else if b[1] < 0.5 {
                self.cuts[i].design(i == 0, b[2].into(), b[4] as u8 + 1, self.rate);
                1
            } else {
                self.notches[i].design(Shape::Notch, b[2].into(), b[3].into(), 0., self.rate);
                2
            };
        }
        for (i, (shape, b)) in [
            (Shape::LowShelf, &p[13..18]),
            (Shape::HighShelf, &p[18..23]),
        ]
        .into_iter()
        .enumerate()
        {
            let shape = if b[1] > 0.5 { Shape::Peak } else { shape };
            self.on[i] = b[0] > 0.5;
            self.bands[i].design(shape, b[2].into(), b[3].into(), b[4].into(), self.rate);
        }
        for i in 0..3 {
            let b = &p[23 + i * 4..][..4];
            self.on[i + 2] = b[0] > 0.5;
            self.bands[i + 2].design(
                Shape::Peak,
                b[1].into(),
                b[2].into(),
                b[3].into(),
                self.rate,
            );
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        for f in audio {
            for (ch, x) in f.iter_mut().enumerate() {
                let mut y = f64::from(*x) * self.levels[0];
                for i in 0..2 {
                    y = match self.outer[i] {
                        1 => self.cuts[i].run(ch, y),
                        2 => self.notches[i].run(ch, y),
                        _ => y,
                    };
                }
                for (band, on) in self.bands.iter_mut().zip(self.on) {
                    if on {
                        y = band.run(ch, y);
                    }
                }
                *x = narrow(y * self.levels[1]);
            }
        }
        0.
    }
    fn reset(&mut self) {
        self.cuts.iter_mut().for_each(Cut::reset);
        self.notches.iter_mut().for_each(Section::reset);
        self.bands.iter_mut().for_each(Section::reset);
    }
    fn tail(&self) -> f64 {
        let outer = (0..2).map(|i| match self.outer[i] {
            1 => self.cuts[i].ring(),
            2 => self.notches[i].ring(),
            _ => 0.,
        });
        let bands = self.bands.iter().zip(self.on);
        let bands = bands.filter(|b| b.1).map(|b| b.0.ring());
        outer.chain(bands).sum::<f64>() / self.rate
    }
}
