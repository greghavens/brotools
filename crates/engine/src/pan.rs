//! Independent placement of both sides of a strip in the stereo field.
use super::Frame;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pan {
    /// Position of the left input. -1 is left and 1 is right.
    pub left: f32,
    /// Position of the right input. A mono strip leaves this out and plays
    /// its left input alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<f32>,
    /// Level at the center in decibels. Fully left or right stays at unity.
    pub center: f32,
}
impl Pan {
    pub(super) fn valid(self) -> bool {
        (-1.0..=1.0).contains(&self.left)
            && self.right.is_none_or(|r| (-1.0..=1.0).contains(&r))
            && (-6.1..=0.0).contains(&self.center)
    }
    /// Output of the left input, then of the right.
    pub(super) fn spread(self) -> [Frame; 2] {
        if !self.valid() {
            return [[0.; 2]; 2];
        }
        // At the center both sides sit at half power before the exponent.
        let shape = f64::from(self.center) / (10. * 0.5f64.log10());
        let place = |at: f32| {
            let side = |x: f64| ((x + 1.) / 2.).powf(shape * 0.5) as f32;
            // Equal power in between, exact at both ends.
            let angle = (f64::from(at) * std::f64::consts::FRAC_PI_2).sin();
            [side(-angle), side(angle)]
        };
        let zero = |at: f32, mut f: Frame| {
            // A flat law still has to silence the far side.
            if at == -1. {
                f = [1., 0.];
            } else if at == 1. {
                f = [0., 1.];
            }
            f
        };
        let spot = |at: f32| zero(at, place(at));
        [spot(self.left), self.right.map_or([0.; 2], spot)]
    }
}
/// Both inputs unchanged.
pub(super) const THROUGH: [Frame; 2] = [[1., 0.], [0., 1.]];

#[inline]
pub(super) fn place(x: Frame, [left, right]: [Frame; 2]) -> Frame {
    [
        x[0] * left[0] + x[1] * right[0],
        x[0] * left[1] + x[1] * right[1],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn law_sets_the_center_and_leaves_the_ends_at_unity() {
        for center in [0., -2.5, -3., -4.5, -6.] {
            let pan = |left| Pan {
                left,
                right: None,
                center,
            };
            assert_eq!(pan(-1.).spread(), [[1., 0.], [0.; 2]]);
            assert_eq!(pan(1.).spread(), [[0., 1.], [0.; 2]]);
            let [[l, r], _] = pan(0.).spread();
            assert!((20. * l.log10() - center).abs() < 1e-3 && l == r);
            let [[l, r], _] = pan(-0.5).spread();
            let [[a, b], _] = pan(0.5).spread();
            assert!((l - b).abs() < 1e-6 && (r - a).abs() < 1e-6 && l >= r);
        }
        let both = Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        };
        assert_eq!(both.spread(), THROUGH);
    }
}
