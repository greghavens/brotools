//! Track-relative gain applied at absolute session frames.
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

use super::Frame;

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
