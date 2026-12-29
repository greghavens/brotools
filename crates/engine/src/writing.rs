//! Automation modes, and faders that are moved while the session plays.
use super::{
    GainPoint, Pan, Result, Session, Track,
    automation::{Curve, MAX_GAIN},
    grouping::Attribute,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What the automation of a track does while the session plays.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutomationMode {
    /// Nothing moves by itself.
    Off,
    #[default]
    Read,
    /// Writes a control for as long as it is held.
    Touch,
    /// Writes a control from the first touch until playback stops.
    Latch,
    /// Touch for the volume and Latch for all others.
    TouchLatch,
    /// Writes every control for as long as the session plays.
    Write,
}
impl AutomationMode {
    pub const ALL: [(Self, &str); 6] = [
        (Self::Off, "off"),
        (Self::Read, "read"),
        (Self::Touch, "touch"),
        (Self::Latch, "latch"),
        (Self::TouchLatch, "touch/latch"),
        (Self::Write, "write"),
    ];
    pub fn name(self) -> &'static str {
        let found = Self::ALL.iter().find(|m| m.0 == self);
        found.map_or("", |m| m.1)
    }
    pub fn writes(self) -> bool {
        !matches!(self, Self::Off | Self::Read)
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Automated {
    pub mode: AutomationMode,
    /// Where the controls are while the automation is off. The automation
    /// itself stays as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still: Option<Still>,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Still {
    pub gain: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<Pan>,
}
impl Automated {
    pub(super) fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}
impl Still {
    pub(super) fn valid(self, like: Option<Pan>) -> bool {
        let sides = |p: Pan| p.right.is_some();
        (0.0..=MAX_GAIN).contains(&self.gain)
            && self.pan.map(sides) == like.map(sides)
            && self.pan.is_none_or(Pan::valid)
    }
}

/// Frames and levels of a fader while it was written.
pub type Ride = [(u64, f32)];

impl Track {
    pub fn is_automation_off(&self) -> bool {
        self.props.automation.still.is_some()
    }
    /// The fader without its automation.
    pub fn level(&self) -> f32 {
        self.props.automation.still.map_or(self.gain, |s| s.gain)
    }
    /// Set the fader where it stands without its automation.
    pub fn set_level(&mut self, level: f32) {
        match &mut self.props.automation.still {
            Some(still) => still.gain = level,
            None => self.gain = level,
        }
    }
    /// Take the volume automation away, with the fader at this level.
    pub fn stand(&mut self, level: f32) {
        self.set_level(level);
        self.gain_points = Default::default();
    }
    /// Where the automation has the fader at this frame.
    pub fn level_at(&self, frame: u64) -> f32 {
        match self.is_automation_off() {
            true => self.level(),
            false => self.gain * Curve::new(&self.gain_points, frame).sample(),
        }
    }
    /// The volume moves by itself.
    pub fn is_ridden(&self) -> bool {
        !self.is_automation_off() && !self.gain_points.is_empty()
    }
    /// Take automation that is off away, with the controls where they rest.
    pub fn rest(&mut self) {
        let Some(still) = self.props.automation.still.take() else {
            return;
        };
        (self.gain, self.pan) = (still.gain, still.pan);
        (self.gain_points, self.pan_points) = Default::default();
        for send in &mut self.routing.sends {
            if let Some(still) = send.still.take() {
                (send.gain, send.pan) = (still.gain, still.pan);
            }
            (send.gain_points, send.pan_points) = Default::default();
        }
    }
    fn set_mode(&mut self, mode: AutomationMode, frame: u64) {
        let own = &mut self.props.automation;
        let was = std::mem::replace(&mut own.mode, mode);
        if was == mode {
            return;
        }
        if mode == AutomationMode::Off {
            // Everything stays where it is right now.
            let pan = pan_at(self.pan, &self.pan_points, frame);
            let gain = (self.gain * Curve::new(&self.gain_points, frame).sample()).min(MAX_GAIN);
            for send in &mut self.routing.sends {
                let gain = send.gain * Curve::new(&send.gain_points, frame).sample();
                send.still = Some(Still {
                    gain: gain.min(MAX_GAIN),
                    pan: pan_at(send.pan, &send.pan_points, frame),
                });
            }
            self.props.automation.still = Some(Still { gain, pan });
            return;
        }
        let Some(still) = self.props.automation.still.take() else {
            return;
        };
        // What does not move by itself was simply set meanwhile.
        if self.gain_points.is_empty() {
            self.gain = still.gain;
        }
        if self.pan_points.is_empty() {
            self.pan = still.pan;
        }
        for send in &mut self.routing.sends {
            let Some(still) = send.still.take() else {
                continue;
            };
            if send.gain_points.is_empty() {
                send.gain = still.gain;
            }
            if send.pan_points.is_empty() {
                send.pan = still.pan;
            }
        }
    }
    /// Put what a fader did into the volume automation. Ahead of it nothing
    /// changes. Behind it the fader takes `back` frames to where it was.
    pub fn write_volume(&mut self, ride: &Ride, back: u64) -> Result<()> {
        let (Some(first), Some(last)) = (ride.first(), ride.last()) else {
            return Ok(());
        };
        let ordered = ride.windows(2).all(|w| w[0].0 < w[1].0);
        if !ordered || !ride.iter().all(|r| (0.0..=MAX_GAIN).contains(&r.1)) {
            return Err("this fader move cannot be written".into());
        }
        let old = self.gain_points.clone();
        let peak = old.iter().map(|p| p.gain).fold(0., f32::max);
        let most = ride.iter().map(|r| r.1).fold(0., f32::max);
        // The points multiply the fader, which may have to make room for that.
        let own = self.gain;
        let fits = own > 0. && most / own <= MAX_GAIN;
        let gain = match !old.is_empty() && fits {
            true => own,
            false if old.is_empty() => 1.,
            false => (peak * own / MAX_GAIN).max(1.),
        };
        let scaled = |level: f32| match gain == own {
            true => level,
            false => (level * own / gain).min(MAX_GAIN),
        };
        let at = |frame| scaled(Curve::new(&old, frame).sample());
        let point = |frame, gain, step| GainPoint { frame, gain, step };
        let lead = old.iter().take_while(|p| p.frame < first.0);
        let mut out = lead
            .map(|p| point(p.frame, scaled(p.gain), p.step))
            .collect::<Vec<_>>();
        let start = (first.1 / gain).min(MAX_GAIN);
        if let Some(before) = first.0.checked_sub(1)
            && at(first.0) != start
            && out.last().is_none_or(|p| p.frame < before)
        {
            out.push(point(before, at(before), false));
        }
        let moves = thin(ride).into_iter();
        out.extend(moves.map(|(frame, to)| point(frame, (to / gain).min(MAX_GAIN), false)));
        let rest = last.0.checked_add(back.max(1)).ok_or("position overflow")?;
        let held = old.iter().take_while(|p| p.frame <= rest).last();
        out.push(point(rest, at(rest), held.is_some_and(|p| p.step)));
        let tail = old.iter().filter(|p| p.frame > rest);
        out.extend(tail.map(|p| point(p.frame, scaled(p.gain), p.step)));
        (self.gain, self.gain_points) = (gain, out.into());
        Ok(())
    }
}
impl Session {
    /// The automation mode of a track, and of its group. `frame` is where the
    /// session is, for controls that stop there.
    pub fn set_automation(&mut self, track: usize, mode: AutomationMode, frame: u64) -> Result<()> {
        self.tracks.get(track).ok_or("unknown track")?;
        for i in self.followers(track, Attribute::AutomationMode) {
            self.tracks[i].set_mode(mode, frame);
        }
        Ok(())
    }
    /// A fader under its VCA masters, with every fader where `own` says.
    pub fn fader_with(&self, track: usize, own: impl Fn(usize) -> f32) -> f32 {
        let masters = self.masters(track);
        own(track) * masters.into_iter().map(own).product::<f32>()
    }
    /// The tracks whose sound a fader changes.
    pub fn led_by(&self, faders: &BTreeSet<usize>) -> BTreeSet<usize> {
        let led = |i: &usize| faders.contains(i) || !self.masters(*i).is_disjoint(faders);
        (0..self.tracks.len()).filter(led).collect()
    }
}
fn pan_at(pan: Option<Pan>, points: &[super::PanPoint], frame: u64) -> Option<Pan> {
    let still = pan?;
    let next = points.partition_point(|p| p.frame <= frame);
    let Some(from) = next.checked_sub(1).or((!points.is_empty()).then_some(0)) else {
        return pan;
    };
    let from = points[from];
    let to = points
        .get(next)
        .filter(|t| !from.step && t.frame > from.frame);
    let part = to.map_or(0., |t| {
        frame.saturating_sub(from.frame) as f64 / (t.frame - from.frame) as f64
    });
    let to = to.unwrap_or(&from);
    let mix = |a: f32, b: f32| (a + (b - a) * part as f32).clamp(-1., 1.);
    Some(Pan {
        left: mix(from.left, to.left),
        right: from.right.zip(to.right).map(|(a, b)| mix(a, b)),
        center: still.center,
    })
}
/// The fewest straight lines that stay within 0.05 dB of a move.
fn thin(ride: &Ride) -> Vec<(u64, f32)> {
    let slack = |level: f32| match level {
        0. => 0.,
        level => f64::from(level * 0.006).max(1e-5),
    };
    let Some((&first, more)) = ride.split_first() else {
        return vec![];
    };
    let mut out = vec![first];
    let (mut from, mut last) = (first, first);
    let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
    for &next in more {
        let slope = |from: (u64, f32), by: f64| {
            (f64::from(next.1) + by - f64::from(from.1)) / (next.0 - from.0) as f64
        };
        let to = slope(from, 0.);
        if !(low..=high).contains(&to) {
            out.push(last);
            from = last;
            (low, high) = (f64::NEG_INFINITY, f64::INFINITY);
        }
        let by = slack(next.1);
        (low, high) = (low.max(slope(from, -by)), high.min(slope(from, by)));
        last = next;
    }
    if last != first {
        out.push(last);
    }
    out
}

#[cfg(test)]
#[path = "writing_tests.rs"]
mod tests;
