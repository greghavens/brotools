//! Independent placement of both sides of a strip in the stereo field.
use super::{Frame, Session};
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
    pub fn spread(self) -> [Frame; 2] {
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
/// How much quieter each side is at the center than fully left or right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PanDepth {
    #[serde(rename = "-2.5")]
    Early,
    #[default]
    #[serde(rename = "-3")]
    Power,
    #[serde(rename = "-4.5")]
    British,
    #[serde(rename = "-6")]
    Mono,
}
impl PanDepth {
    pub const ALL: [Self; 4] = [Self::Early, Self::Power, Self::British, Self::Mono];

    pub fn decibels(self) -> f32 {
        match self {
            Self::Early => -2.5,
            Self::Power => -3.,
            Self::British => -4.5,
            Self::Mono => -6.,
        }
    }
    pub(super) fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}
impl Session {
    /// Give all pans another center. One that does not follow the session, such
    /// as a mono signal held on both sides, keeps its own.
    pub fn set_pan_depth(&mut self, to: PanDepth) {
        let from = std::mem::replace(&mut self.pan_depth, to).decibels();
        for track in &mut self.tracks {
            let change = |pan: &mut Option<Pan>, still: &mut Option<crate::Still>| {
                // Also where it rests while the automation is off.
                let still = still.as_mut().and_then(|s| s.pan.as_mut());
                for pan in pan.iter_mut().chain(still) {
                    if pan.center == from {
                        pan.center = to.decibels();
                    }
                }
            };
            change(&mut track.pan, &mut track.props.automation.still);
            for send in &mut track.routing.sends {
                change(&mut send.pan, &mut send.still);
            }
        }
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
    #[test]
    fn the_depth_moves_every_pan_that_follows_the_session() {
        let read = |text: &str| serde_json::from_str::<Session>(text).unwrap();
        let mut doc = read(r#"{"version":1,"sample_rate":48000,"tracks":[]}"#);
        let pan = |center| {
            Some(Pan {
                left: 0.,
                right: None,
                center,
            })
        };
        for center in [-3., 0.] {
            let mut track = crate::Track::auxiliary(format!("{center}"));
            track.pan = pan(center);
            track.routing.sends.push(crate::Send {
                pan: pan(center),
                ..Default::default()
            });
            doc.tracks.push(track);
        }
        doc.tracks.push(crate::Track::auxiliary("Plain".into()));
        let first = doc.clone();
        assert!(!serde_json::to_string(&doc).unwrap().contains("pan_depth"));
        for depth in PanDepth::ALL {
            doc.set_pan_depth(depth);
            let level = depth.decibels();
            for (track, center) in doc.tracks.iter().zip([pan(level), pan(0.), None]) {
                assert_eq!(track.pan, center);
                assert!(track.routing.sends.iter().all(|s| s.pan == center));
            }
            let text = serde_json::to_string(&doc).unwrap();
            assert_eq!(read(&text), doc);
        }
        doc.set_pan_depth(PanDepth::default());
        assert_eq!(doc, first);
    }
}
