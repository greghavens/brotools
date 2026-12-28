//! Track-relative gain applied at absolute session frames.
use super::{Frame, Pan, Result, plugins::Pad};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GainPoint {
    pub frame: u64,
    pub gain: f32,
    /// Hold until the following point instead of interpolating to it.
    #[serde(default)]
    pub step: bool,
}

pub(super) fn valid(points: &[GainPoint]) -> bool {
    points.iter().all(|p| (0.0..=4.0).contains(&p.gain))
        && points.windows(2).all(|w| w[0].frame < w[1].frame)
}

/// A seek costs one binary search. Strictly increasing frame indices mean
/// at most one new knot per subsequent frame.
pub(super) struct Curve<'a> {
    points: &'a [GainPoint],
    next: usize,
    frame: u64,
}
impl<'a> Curve<'a> {
    pub fn new(points: &'a [GainPoint], frame: u64) -> Self {
        Self {
            points,
            next: points.partition_point(|p| p.frame < frame),
            frame,
        }
    }
    #[inline]
    pub fn sample(&mut self) -> f32 {
        let Some(right) = self.points.get(self.next) else {
            return self.points.last().map_or(1., |p| p.gain);
        };
        let frame = self.frame;
        self.frame += 1;
        if frame == right.frame {
            self.next += 1;
            return right.gain;
        }
        if self.next == 0 {
            return right.gain;
        }
        let left = self.points[self.next - 1];
        if left.step {
            return left.gain;
        }
        let t = (frame - left.frame) as f64 / (right.frame - left.frame) as f64;
        ((1. - t) * f64::from(left.gain) + t * f64::from(right.gain)) as f32
    }
}

/// Where both sides of a strip or send sit from this frame on.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PanPoint {
    pub frame: u64,
    pub left: f32,
    /// Present exactly when the pan it moves places a right input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<f32>,
    /// Hold until the following point instead of moving to it.
    #[serde(default)]
    pub step: bool,
}
impl PanPoint {
    fn at(&self, center: f32) -> Pan {
        Pan {
            left: self.left,
            right: self.right,
            center,
        }
    }
}
pub(super) fn valid_pans(points: &[PanPoint], pan: Option<Pan>) -> bool {
    let Some(pan) = pan else {
        return points.is_empty();
    };
    let fits = |p: &PanPoint| p.right.is_some() == pan.right.is_some() && p.at(pan.center).valid();
    points.iter().all(fits) && points.windows(2).all(|w| w[0].frame < w[1].frame)
}

/// A value that audio is multiplied by, for the left and the right input.
type Spot = [Frame; 2];
#[derive(Clone, Copy)]
struct Knot {
    frame: u64,
    step: bool,
    spot: Spot,
}
/// Automation prepared for the audio thread. It is delayed with the audio it
/// belongs to. Nothing here allocates after preparation.
#[derive(Default)]
pub(super) struct Lane {
    knots: Vec<Knot>,
    next: usize,
    frame: u64,
    late: Option<[Pad; 2]>,
}
/// Straight pieces for a pan that moves all the way across.
const PIECES: f32 = 128.;
const MAX_KNOTS: usize = 4_000_000;
impl Lane {
    pub fn gain(points: &[GainPoint]) -> Self {
        let knot = |p: &GainPoint| Knot {
            frame: p.frame,
            step: p.step,
            spot: [[p.gain; 2]; 2],
        };
        Self {
            knots: points.iter().map(knot).collect(),
            ..Self::default()
        }
    }
    /// The pan law is curved, so long moves are laid out in short pieces.
    pub fn pan(points: &[PanPoint], center: f32) -> Result<Self> {
        let mut knots = Vec::with_capacity(points.len());
        for (n, p) in points.iter().enumerate() {
            let mut lay = |frame, left, right, step| {
                let pan = Pan {
                    left,
                    right,
                    center,
                };
                let spot = pan.spread();
                knots.push(Knot { frame, step, spot });
            };
            lay(p.frame, p.left, p.right, p.step);
            let Some(to) = points.get(n + 1).filter(|_| !p.step) else {
                continue;
            };
            let sides = p.right.zip(to.right);
            let far = (to.left - p.left)
                .abs()
                .max(sides.map_or(0., |(a, b)| (b - a).abs()));
            let span = to.frame - p.frame;
            let pieces = ((far / 2. * PIECES).ceil() as u64).min(span);
            for i in 1..pieces {
                let ahead = (u128::from(span) * u128::from(i) / u128::from(pieces)) as u64;
                let part = (ahead as f64 / span as f64) as f32;
                let mix = |a: f32, b: f32| (a + (b - a) * part).clamp(-1., 1.);
                let right = sides.map(|(a, b)| mix(a, b));
                lay(p.frame + ahead, mix(p.left, to.left), right, false);
            }
            if knots.len() > MAX_KNOTS {
                return Err("too much pan automation".into());
            }
        }
        Ok(Self {
            knots,
            ..Self::default()
        })
    }
    pub fn is_empty(&self) -> bool {
        self.knots.is_empty()
    }
    pub fn delay(&mut self, frames: usize) {
        if !self.is_empty() && frames > 0 {
            self.late = Some([Pad::new(frames), Pad::new(frames)]);
        }
    }
    pub fn reset(&mut self) {
        self.late.iter_mut().flatten().for_each(Pad::reset);
    }
    pub fn seek(&mut self, frame: u64) {
        self.next = self.knots.partition_point(|k| k.frame < frame);
        self.frame = frame;
    }
    /// The value ahead of any delay. None without automation.
    fn now(&mut self) -> Option<Spot> {
        let last = self.knots.last()?;
        let Some(right) = self.knots.get(self.next) else {
            return Some(last.spot);
        };
        let frame = self.frame;
        self.frame += 1;
        if frame == right.frame {
            self.next += 1;
            return Some(right.spot);
        }
        let Some(left) = self.next.checked_sub(1).map(|n| self.knots[n]) else {
            return Some(right.spot);
        };
        if left.step {
            return Some(left.spot);
        }
        let t = (frame - left.frame) as f64 / (right.frame - left.frame) as f64;
        let mix = |a: f32, b: f32| ((1. - t) * f64::from(a) + t * f64::from(b)) as f32;
        let side = |n: usize| [0, 1].map(|ch| mix(left.spot[n][ch], right.spot[n][ch]));
        Some([side(0), side(1)])
    }
    #[inline]
    pub fn sample(&mut self) -> Option<Spot> {
        let now = self.now()?;
        Some(match &mut self.late {
            Some([a, b]) => [a.step(now[0]), b.step(now[1])],
            None => now,
        })
    }
}

/// Time is counted in rendered frames, independently of timeline seeks.
#[derive(Clone, Copy)]
pub(super) struct Trim {
    from: Frame,
    to: Frame,
    elapsed: u32,
    length: u32,
}

impl Trim {
    pub fn fixed(value: Frame) -> Self {
        Self {
            from: value,
            to: value,
            elapsed: 0,
            length: 0,
        }
    }

    pub fn retarget(&mut self, target: Frame, length: u32) {
        if target != self.to {
            self.from = self.at(0);
            self.to = target;
            self.elapsed = 0;
            self.length = length;
        }
    }

    pub fn active(&self) -> bool {
        self.elapsed < self.length
    }

    pub fn advance(&mut self, frames: usize) {
        self.elapsed = self
            .elapsed
            .saturating_add(frames.min(self.length as usize) as u32)
            .min(self.length);
    }

    #[inline]
    pub fn at(&self, offset: usize) -> Frame {
        let remaining = (self.length - self.elapsed) as usize;
        if offset >= remaining {
            return self.to;
        }
        let f = (self.elapsed as usize + offset) as f32 / self.length as f32;
        [
            self.from[0] * (1. - f) + self.to[0] * f,
            self.from[1] * (1. - f) + self.to[1] * f,
        ]
    }
}
