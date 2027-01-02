//! Session-wide tone and drive, with a separate processor per audio strip.
use crate::{
    Frame, Kind, Result, Track,
    plugins::{Process, Warmth},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Master {
    pub enabled: bool,
    pub bypass: bool,
    /// Signed hundredths of the full drive range.
    pub drive: i8,
    /// -100 (dark) through 100 (bright).
    pub tone: i8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Channel {
    pub bypass: bool,
    /// Run before the insert chain instead of after it.
    pub pre: bool,
}
impl Channel {
    pub(super) fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}
impl Master {
    pub(super) fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    pub(super) fn validate(self) -> Result<()> {
        if self.drive.unsigned_abs() > 100 || self.tone.unsigned_abs() > 100 {
            return Err("Mixer saturation drive and tone must be between -100 and 100".into());
        }
        Ok(())
    }
    pub(super) fn active(self, t: &Track) -> bool {
        self.enabled
            && !self.bypass
            && self.drive != 0
            && !t.props.saturation.bypass
            // Pre-insert processing is already present in frozen audio.
            // Post-insert processing follows the remaining live slots.
            && !(t.routing.frozen && t.props.saturation.pre)
            && !t.props.inactive
            && t.kind() == Kind::Audio
    }
    pub(super) fn build(self, t: &Track, rate: u32) -> Option<Box<Processor>> {
        if !self.active(t) {
            return None;
        }
        let mut color = Warmth::new(f64::from(rate));
        color.set(&[f32::from(self.drive) * 0.06, f32::from(self.tone) * 0.06]);
        Some(Box::new(Processor {
            pre: t.props.saturation.pre,
            color,
        }))
    }
}

pub(super) struct Processor {
    pub pre: bool,
    color: Warmth,
}
impl Processor {
    pub fn reset(&mut self) {
        self.color.reset();
    }
    pub fn tail(&self) -> f64 {
        self.color.tail()
    }
    pub fn run(&mut self, frames: &mut [Frame], meter: bool) -> f32 {
        if !meter || frames.is_empty() {
            self.color.run(frames, None);
            return 0.;
        }
        let mut dry = [[0.; 2]; crate::routing::TILE];
        let mut change = 0.;
        for block in frames.chunks_mut(dry.len()) {
            dry[..block.len()].copy_from_slice(block);
            self.color.run(block, None);
            for (a, b) in block.iter().flatten().zip(dry.iter().flatten()) {
                change += (f64::from(*a) - f64::from(*b)).abs();
            }
        }
        (change / (2 * frames.len()) as f64) as f32
    }
}
