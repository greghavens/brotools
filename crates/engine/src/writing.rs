//! Automation modes, and faders that are moved while the session plays.
use super::{
    GainPoint, Pan, Result, Session, Track,
    automation::{Curve, MAX_GAIN, Points},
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
        // The fader and its points together can be louder than either may be.
        self.gain.is_finite()
            && self.gain >= 0.
            && self.pan.map(sides) == like.map(sides)
            && self.pan.is_none_or(Pan::valid)
    }
}

/// What a fader did while it was written, in the fewest straight lines that
/// stay within 0.05 dB of it. Takes the same time for each level.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ride {
    /// Where the lines meet. The first is where it began.
    corners: Vec<(u64, f32)>,
    now: End,
    /// How it was before the last level, with so many corners.
    before: (usize, End),
}
/// The line that is still being drawn from the last corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct End {
    last: Option<(u64, f32)>,
    /// The slopes it may still have.
    slopes: Option<(f64, f64)>,
}
impl Ride {
    /// The fader is at this level from this frame on. Of several levels for
    /// one frame the last one counts, and nothing changes the past.
    pub fn note(&mut self, frame: u64, level: f32) {
        let mut next = (frame, level);
        if let Some(last) = self.now.last.filter(|l| frame <= l.0) {
            next.0 = last.0;
            self.corners.truncate(self.before.0);
            self.now = self.before.1;
        }
        self.before = (self.corners.len(), self.now);
        let (Some(&(mut from)), Some(last)) = (self.corners.last(), self.now.last) else {
            self.corners = vec![next];
            self.now.last = Some(next);
            return;
        };
        let slope = |from: (u64, f32), by: f64| {
            (f64::from(next.1) + by - f64::from(from.1)) / (next.0 - from.0) as f64
        };
        let any = (f64::NEG_INFINITY, f64::INFINITY);
        let (mut low, mut high) = self.now.slopes.unwrap_or(any);
        if !(low..=high).contains(&slope(from, 0.)) {
            self.corners.push(last);
            from = last;
            (low, high) = any;
        }
        let slack = match level {
            0. => 0.,
            level => f64::from(level * 0.006).max(1e-5),
        };
        self.now = End {
            last: Some(next),
            slopes: Some((low.max(slope(from, -slack)), high.min(slope(from, slack)))),
        };
    }
    /// Goes on from the last level as if it began there.
    pub fn restart(&mut self) {
        if let Some((frame, level)) = self.now.last {
            *self = Self::default();
            self.note(frame, level);
        }
    }
    pub fn last(&self) -> Option<(u64, f32)> {
        self.now.last
    }
    fn lines(&self) -> Vec<(u64, f32)> {
        let mut out = self.corners.clone();
        out.extend(self.now.last.filter(|l| self.corners.last() != Some(l)));
        out
    }
}
/// The volume of a track: its fader and the points that move it.
pub type Volume = (f32, Points);
/// The level at this frame.
pub fn level_at((gain, points): (f32, &[GainPoint]), frame: u64) -> f32 {
    gain * Curve::new(points, frame).sample()
}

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
            false => level_at((self.gain, &self.gain_points), frame),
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
        self.props.automation.mode = AutomationMode::Read;
        (self.gain, self.pan) = (still.gain, still.pan);
        (self.gain_points, self.pan_points) = Default::default();
        for send in &mut self.routing.sends {
            (send.gain_points, send.pan_points) = Default::default();
            if let Some(still) = send.still.take() {
                // Louder than the control alone can be, a point makes up for it.
                send.gain = still.gain.min(MAX_GAIN);
                if still.gain > MAX_GAIN {
                    send.gain_points = vec![GainPoint {
                        frame: 0,
                        gain: still.gain / MAX_GAIN,
                        step: true,
                    }]
                    .into();
                }
                send.pan = still.pan;
            }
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
            let gain = self.gain * Curve::new(&self.gain_points, frame).sample();
            for send in &mut self.routing.sends {
                let gain = send.gain * Curve::new(&send.gain_points, frame).sample();
                send.still = Some(Still {
                    gain,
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
    pub fn volume(&self) -> Volume {
        (self.gain, self.gain_points.clone())
    }
}
/// Put what a fader did into its volume. Ahead of it nothing changes. Behind it
/// what it is off by fades within `back` frames, and all moves that were there
/// stay.
pub fn write((own, old): &Volume, ride: &Ride, back: u64) -> Result<Volume> {
    let (own, ride) = (*own, ride.lines());
    let (Some(first), Some(last)) = (ride.first(), ride.last()) else {
        return Ok((own, old.clone()));
    };
    if !ride.iter().all(|r| r.1.is_finite() && r.1 >= 0.) {
        return Err("this fader move cannot be written".into());
    }
    let peak = match old.is_empty() {
        true => 1.,
        false => old.iter().map(|p| p.gain).fold(0., f32::max),
    };
    let most = ride.iter().map(|r| r.1).fold(0., f32::max);
    // The points multiply the fader, which may have to make room for that.
    let fits = own > 0. && most / own <= MAX_GAIN;
    let gain = match !old.is_empty() && fits {
        true => own,
        false => (peak * own / MAX_GAIN).max(most / MAX_GAIN).max(1.),
    };
    let scaled = |level: f32| match gain == own {
        true => level,
        false => (level * own / gain).min(MAX_GAIN),
    };
    let at = |frame| scaled(Curve::new(old, frame).sample());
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
    let moves = ride.iter();
    out.extend(moves.map(|&(frame, to)| point(frame, (to / gain).min(MAX_GAIN), false)));
    let rest = last.0.checked_add(back.max(1)).ok_or("position overflow")?;
    let end = (last.1 / gain).min(MAX_GAIN);
    let off = end - at(last.0);
    let fading = |frame: u64, level: f32| {
        let left = (rest - frame) as f64 / (rest - last.0) as f64;
        let level = f64::from(level) + f64::from(off) * left;
        point(frame, (level as f32).clamp(0., MAX_GAIN), false)
    };
    let mut held = old.iter().take_while(|p| p.frame <= last.0).last();
    let within = old.iter().filter(|p| last.0 < p.frame && p.frame < rest);
    let steps = |held: Option<&GainPoint>| held.filter(|p| p.step).map(|p| scaled(p.gain));
    for p in within {
        // What was held up to here fades as well.
        if let Some(level) = steps(held)
            && p.frame - 1 > out.last().map_or(0, |p| p.frame)
        {
            out.push(fading(p.frame - 1, level));
        }
        out.push(fading(p.frame, scaled(p.gain)));
        held = Some(p);
    }
    if let Some(level) = steps(held)
        && old.iter().any(|p| p.frame == rest)
        && rest - 1 > out.last().map_or(0, |p| p.frame)
    {
        out.push(fading(rest - 1, level));
    }
    let step = old.iter().take_while(|p| p.frame <= rest).last();
    out.push(point(rest, at(rest), step.is_some_and(|p| p.step)));
    let tail = old.iter().filter(|p| p.frame > rest);
    out.extend(tail.map(|p| point(p.frame, scaled(p.gain), p.step)));
    Ok((gain, out.into()))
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
#[cfg(test)]
#[path = "writing_tests.rs"]
mod tests;
