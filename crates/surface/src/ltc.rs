//! Linear timecode: the code of SMPTE 12M as a sound, by what is published of it. Each
//! frame has 80 bits. The level changes at the start of every bit, and in the middle of
//! a one as well. All of it is arithmetic, without any device.
use crate::timecode::{Code, Kind, Label};

/// The last sixteen bits of a frame, which never come anywhere else in it. The first one
/// that is sent is the lowest.
const SYNC: u16 = 0b1011_1111_1111_1100;
const BITS: u32 = 80;
/// Where the numbers begin, how wide they are, and what they count: units and tens of
/// frames, seconds, minutes and hours.
const DIGITS: [(u32, u32); 8] = [
    (0, 4),
    (8, 2),
    (16, 4),
    (24, 3),
    (32, 4),
    (40, 3),
    (48, 4),
    (56, 2),
];
const DROP: u32 = 10;

/// One frame as it is sent, from the lowest bit on.
fn written(label: Label, kind: Kind) -> u128 {
    let [h, m, s, f] = label;
    let all = [f, s, m, h].into_iter().flat_map(|n| [n % 10, n / 10]);
    let mut word = u128::from(SYNC) << 64;
    for ((at, _), digit) in DIGITS.into_iter().zip(all) {
        word |= u128::from(digit) << at;
    }
    word |= u128::from(kind == 2) << DROP;
    // Makes the ones even, so that every frame begins with the same change.
    let even = if kind == 1 { 59 } else { 27 };
    word | u128::from(word.count_ones() % 2) << even
}
/// The place in a frame, and whether some of its numbers are left out.
fn read(word: u128) -> Option<(Label, bool)> {
    if (word >> 64) as u16 != SYNC {
        return None;
    }
    let digit = |(at, wide): (u32, u32)| ((word >> at) as u32) & ((1 << wide) - 1);
    let [a, b, c, d, e, f, g, h] = DIGITS.map(digit);
    let label = [h * 10 + g, f * 10 + e, d * 10 + c, b * 10 + a];
    let whole = [a, c, e, g].iter().all(|n| *n < 10);
    let fits = label[0] < 24 && label[1] < 60 && label[2] < 60 && label[3] < 30;
    (whole && fits).then_some((label, word >> DROP & 1 == 1))
}

/// One frame of the code as a wave between -1 and 1.
#[derive(Clone, Copy, Debug)]
pub struct Wave(u128);
impl Wave {
    pub fn new(label: Label, kind: Kind) -> Self {
        Self(written(label, kind))
    }
    /// The level over a stretch of the frame, from 0 to 1, that has one change at most.
    pub fn over(&self, from: f64, to: f64) -> f32 {
        let halves = f64::from(2 * BITS);
        let (from, to) = (from * halves, to * halves);
        let (a, b) = (from.floor(), to.floor());
        let level = |half: f64| f64::from(self.level(half.clamp(0., halves - 1.) as u32));
        if a == b || to <= from {
            return level(a) as f32;
        }
        let part = (b - from) / (to - from);
        (level(a) * part + level(b) * (1. - part)) as f32
    }
    fn level(&self, half: u32) -> f32 {
        let bit = half / 2;
        // One change for each bit that has begun, and one in the middle of each one.
        let middles = (self.0 & ((1 << bit) - 1)).count_ones();
        let own = half % 2 * (self.0 >> bit & 1) as u32;
        if (bit + middles + own).is_multiple_of(2) {
            1.
        } else {
            -1.
        }
    }
}

/// A whole frame was read, which has ended here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Word {
    pub code: Code,
    /// In samples since the reader began.
    pub end: f64,
}
/// Reads the code from samples, at any level above the noise and at speeds from a
/// quarter to four times its own. What runs backwards says nothing.
pub struct Reader {
    hz: f64,
    /// How many samples it has read.
    at: u64,
    /// The levels that the code swings between by now, and how fast they are forgotten.
    high: f32,
    low: f32,
    fade: f32,
    last: f32,
    above: bool,
    /// Where the level went through the middle since the last change that counts.
    middle: f64,
    /// Where it changed last, and how long a whole bit is.
    change: f64,
    bit: f64,
    /// The first half of a one has passed.
    half: bool,
    word: u128,
    count: u32,
    began: f64,
}
/// Quieter than -50 dB is no code.
const LEAST: f32 = 0.003;
impl Reader {
    pub fn new(hz: u32) -> Self {
        let hz = f64::from(hz);
        Self {
            hz,
            at: 0,
            high: 0.,
            low: 0.,
            // To a third in about six bits of the slowest code.
            fade: (1. / (hz * 0.01)) as f32,
            last: 0.,
            above: false,
            middle: 0.,
            change: 0.,
            bit: hz / 2_160.,
            half: false,
            word: 0,
            count: 0,
            began: 0.,
        }
    }
    /// Samples are missing here. Nothing goes on across them.
    pub fn skip(&mut self, count: u64) {
        self.at += count;
        self.lose();
        (self.change, self.middle) = (self.at as f64, self.at as f64);
    }
    fn lose(&mut self) {
        (self.half, self.word, self.count) = (false, 0, 0);
    }
    /// Takes the next sample. Gives back the frame that it ends, if it does.
    pub fn push(&mut self, x: f32) -> Option<Word> {
        let x = if x.is_finite() { x } else { 0. };
        let at = self.at as f64;
        self.at += 1;
        let mean = (self.high + self.low) / 2.;
        self.high = x.max(self.high + (mean - self.high) * self.fade);
        self.low = x.min(self.low + (mean - self.low) * self.fade);
        let (mean, swing) = ((self.high + self.low) / 2., (self.high - self.low) / 2.);
        let last = std::mem::replace(&mut self.last, x);
        if swing < LEAST {
            self.lose();
            return None;
        }
        if (x > mean) != (last > mean) && x != last {
            let part = f64::from((mean - last) / (x - last)).clamp(0., 1.);
            self.middle = at - 1. + part;
        }
        let far = swing * 0.3;
        let above = if self.above {
            x > mean - far
        } else {
            x > mean + far
        };
        if above == self.above {
            return None;
        }
        self.above = above;
        let long = self.middle - std::mem::replace(&mut self.change, self.middle);
        self.changed(long)
    }
    fn changed(&mut self, long: f64) -> Option<Word> {
        let usual = self.hz / 2_160.;
        if !(usual / 9. ..usual * 5.).contains(&long) {
            self.lose();
            return None;
        }
        // Another speed shows by what is neither a half nor a whole.
        let part = long / self.bit;
        let (whole, own) = match part {
            0.35..0.72 => (false, long * 2.),
            0.72..1.45 => (true, long),
            _ => {
                self.lose();
                self.bit = long;
                return None;
            }
        };
        self.bit += (own - self.bit) / 8.;
        let one = match (whole, self.half) {
            (true, false) => false,
            (false, true) => true,
            (false, false) => {
                self.half = true;
                return None;
            }
            (true, true) => {
                // What was taken for the middle of a bit is its start.
                self.lose();
                return None;
            }
        };
        self.half = false;
        self.word = self.word >> 1 | u128::from(one) << (BITS - 1);
        self.count = (self.count + 1).min(BITS);
        if (self.word >> 64) as u16 != SYNC {
            return None;
        }
        // Without a whole frame the first one only tells where it ends.
        let whole = std::mem::replace(&mut self.count, 0) == BITS;
        let began = std::mem::replace(&mut self.began, self.change);
        let (label, drop) = read(self.word).filter(|_| whole)?;
        let rate = self.hz / (self.change - began).max(1.);
        let kind = match rate {
            _ if drop => 2,
            ..24.5 => 0,
            24.5..27.4 => 1,
            _ => 3,
        };
        let code = Code {
            label,
            kind,
            // It is over, so the next one begins.
            quarters: 4,
            still: false,
        };
        let end = self.change;
        Some(Word { code, end })
    }
}
