//! Automation modes, and faders that are moved while the session plays.
pub(super) mod breakpoints;
use super::{
    GainPoint, Pan, PanPoint, Result, Send, Session, Track,
    automation::{Curve, MAX_GAIN, MutePoint, Points, along, edges, mute_at, valid_pans},
    grouping::Attribute,
    stretch::Thin,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};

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
    #[serde(skip_serializing_if = "Suspended::is_empty")]
    pub suspended: Suspended,
    /// Where the controls are while the automation is off. The automation
    /// itself stays as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still: Option<Still>,
    /// No mode writes the volume, the pan or the mute.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub safe: bool,
    /// What is written of levels changes their automation by that much, and does
    /// not take its place.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trim: bool,
    /// Uncoalesced volume Trim, relative to the main fader (unity is 0 dB).
    #[serde(skip_serializing_if = "<[GainPoint]>::is_empty")]
    pub trim_points: Points,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Still {
    pub gain: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<Pan>,
}
/// Individual control lanes that rest without discarding their written moves.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Suspended {
    pub volume: bool,
    pub mute: bool,
    pub left: bool,
    pub right: bool,
}
impl Suspended {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    fn pan(self, fixed: Pan, mut moving: Pan) -> Pan {
        if self.left {
            moving.left = fixed.left;
        }
        if self.right {
            moving.right = fixed.right;
        }
        moving
    }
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
    /// How far off the lines may be. None is by level.
    slack: Option<f32>,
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
        // A pan all the way to a side silences the other one, however near to that
        // it was before.
        let end = |v: f32| self.slack.is_some() && v.abs() == 1.;
        let ends =
            (end(from.1) || end(last.1) || end(next.1)) && !(from.1 == last.1 && last.1 == next.1);
        if ends || !(low..=high).contains(&slope(from, 0.)) {
            self.corners.push(last);
            from = last;
            (low, high) = any;
        }
        let slack = match (self.slack, level) {
            (Some(slack), _) => f64::from(slack),
            (None, 0.) => 0.,
            (None, level) => f64::from(level * 0.006).max(1e-5),
        };
        self.now = End {
            last: Some(next),
            slopes: Some((low.max(slope(from, -slack)), high.min(slope(from, slack)))),
        };
    }
    /// Goes on from the last level as if it began there.
    pub fn restart(&mut self) {
        if let Some((frame, level)) = self.now.last {
            *self = Self {
                slack: self.slack,
                ..Self::default()
            };
            self.note(frame, level);
        }
    }
    pub fn first(&self) -> Option<(u64, f32)> {
        self.corners.first().copied().or(self.now.last)
    }
    pub fn last(&self) -> Option<(u64, f32)> {
        self.now.last
    }
    /// Evens out small steps that follow each other within `near` frames, and leaves
    /// out points that hardly change the rest. It begins and ends as before.
    pub fn smooth(&mut self, near: u64, degree: Option<Thin>) {
        // Silence, and a pan all the way to a side, are heard as they are.
        let field = self.slack.is_some();
        let ends = |v: f32| if field { v.abs() == 1. } else { v == 0. };
        let old = self.lines();
        let mut all = old.clone();
        for (w, own) in old.windows(3).zip(all.iter_mut().skip(1)) {
            let [a, b, c] = [w[0], w[1], w[2]];
            let close = b.0 - a.0 <= near && c.0 - b.0 <= near;
            if close && ![a, b, c].iter().any(|p| ends(p.1)) {
                own.1 = (b.1 + along(a.1, c.1, (b.0 - a.0, c.0 - a.0))) / 2.;
            }
        }
        if let Some(degree) = degree {
            all = all
                .chunk_by(|a, b| ends(a.1) == ends(b.1))
                .flat_map(|part| degree.thin(part, field))
                .collect();
        }
        self.before = (0, End::default());
        self.now = End {
            last: all.last().copied(),
            slopes: None,
        };
        self.corners = all;
    }
    fn lines(&self) -> Vec<(u64, f32)> {
        let mut out = self.corners.clone();
        out.extend(self.now.last.filter(|l| self.corners.last() != Some(l)));
        out
    }
}
/// A side of a pan. A mono strip has only the left one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PanSide {
    Left,
    Right,
}
impl PanSide {
    fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
    pub fn of(self, pan: Pan) -> Option<f32> {
        match self {
            Self::Left => Some(pan.left),
            Self::Right => pan.right,
        }
    }
    /// A pan without this side stays as it is.
    pub fn set(self, pan: &mut Pan, at: f32) {
        match self {
            Self::Left => pan.left = at,
            Self::Right => pan.right = pan.right.map(|_| at),
        }
    }
}
/// The same for one side of a pan, which stays within 0.005 of where it was.
#[derive(Clone, Debug, PartialEq)]
pub struct PanRide {
    ride: Ride,
    /// It was somewhere no pan can be, before the last frame or in it.
    wrong: [bool; 2],
}
impl PanRide {
    pub fn new(frame: u64, at: f32) -> Self {
        let mut ride = Self {
            ride: Ride {
                slack: Some(0.005),
                ..Ride::default()
            },
            wrong: [false; 2],
        };
        ride.note(frame, at);
        ride
    }
    pub fn note(&mut self, frame: u64, at: f32) {
        // Thinning may drop this one, so it is remembered here.
        if self.last().is_some_and(|last| last < frame) {
            self.wrong[0] |= self.wrong[1];
        }
        self.wrong[1] = !(-1.0..=1.0).contains(&at);
        self.ride.note(frame, at);
    }
    /// See `Ride::smooth`.
    pub fn smooth(&mut self, near: u64, degree: Option<Thin>) {
        self.ride.smooth(near, degree);
    }
    pub fn restart(&mut self) {
        self.ride.restart();
        self.wrong[0] = false;
    }
    pub fn last(&self) -> Option<u64> {
        self.ride.last().map(|l| l.0)
    }
}
/// What a mute did while it was written: every change, and how far it went.
#[derive(Clone, Debug, PartialEq)]
pub struct MuteRide {
    /// The first is where it began. Each one differs from the one before it.
    moves: Vec<(u64, bool)>,
    last: u64,
}
impl MuteRide {
    pub fn new(frame: u64, on: bool) -> Self {
        Self {
            moves: vec![(frame, on)],
            last: frame,
        }
    }
    /// It is like this from this frame on. Of several for one frame the last one
    /// counts, and nothing changes the past.
    pub fn note(&mut self, frame: u64, on: bool) {
        self.last = self.last.max(frame);
        if self.moves.len() > 1 {
            self.moves.pop_if(|m| m.0 == self.last);
        }
        match self.moves.last_mut() {
            Some(m) if m.0 == self.last => m.1 = on,
            Some(m) if m.1 == on => {}
            _ => self.moves.push((self.last, on)),
        }
    }
    /// What was noted behind this frame, or where it turned last, is not over yet.
    pub fn back_to(&mut self, frame: u64) {
        self.last = self.last.min(frame.max(self.turned()));
    }
    /// Goes on from the last one as if it began there.
    pub fn restart(&mut self) {
        let on = self.moves.last().is_some_and(|m| m.1);
        *self = Self::new(self.last, on);
    }
    pub fn last(&self) -> u64 {
        self.last
    }
    /// Where it became what it is now.
    pub fn turned(&self) -> u64 {
        self.moves.last().map_or(self.last, |m| m.0)
    }
}
/// The mute of a track or a send: its button and the points that move it instead.
pub type Mutes = (bool, Arc<[MutePoint]>);
/// Whether it is muted at this frame.
pub fn muted_at((button, points): (bool, &[MutePoint]), frame: u64) -> bool {
    match points.is_empty() {
        true => button,
        false => mute_at(points, frame),
    }
}
/// Put what a mute did into its points. Ahead of it and behind it all is as it was.
/// One that changed nothing leaves a mute without points to its button.
pub fn write_mutes((button, old): &Mutes, ride: &MuteRide) -> Result<Mutes> {
    let was = |frame| muted_at((*button, old), frame);
    let from = ride.moves[0].0;
    let rest = ride.last.checked_add(1).ok_or("position overflow")?;
    let same = |&(_, on): &(u64, bool)| on == *button;
    if old.is_empty() && ride.moves.iter().all(same) {
        return Ok((*button, old.clone()));
    }
    let lead = old.iter().take_while(|p| p.frame < from);
    let mut out = lead.copied().collect::<Vec<_>>();
    // The first point also covers everything ahead of it.
    if out.is_empty() && from > 0 {
        out.push(MutePoint {
            frame: 0,
            mute: was(0),
        });
    }
    let back = (rest, was(rest));
    for (frame, mute) in ride.moves.iter().copied().chain([back]) {
        if out.last().is_none_or(|p| p.mute != mute) {
            out.push(MutePoint { frame, mute });
        }
    }
    // One right behind the moves is there already, unless it changed nothing.
    let end = out.last().map_or(0, |p| p.frame);
    out.extend(old.iter().filter(|p| p.frame >= rest && p.frame > end));
    Ok((*button, out.into()))
}
/// Both values of a control at a frame. Those with one value have it twice.
type Knot = (u64, [f32; 2]);
/// A point of an old curve, and whether it is held until the next one.
type Held = (Knot, bool);
/// The volume of a track: its fader and the points that move it.
pub type Volume = (f32, Points);
/// The level at this frame.
pub fn level_at((gain, points): (f32, &[GainPoint]), frame: u64) -> f32 {
    gain * Curve::new(points, frame).sample()
}

/// A track and a send have a level and a pan alike, with points that move them
/// and a place where they rest while automation is off.
macro_rules! controls {
    ($of:ty, $($still:ident).+, $($paused:ident).+, $($trim:ident).+) => {
        impl $of {
            pub fn trim_points(&self) -> &Points {
                &self.$($trim).+
            }
            pub fn set_trim_points(&mut self, points: Points) {
                self.$($trim).+ = points;
            }
            pub fn trim_at(&self, frame: u64) -> f32 {
                Curve::new(self.trim_points(), frame).sample()
            }
            /// Merge only this fader's Trim, keeping other pending levels.
            pub fn coalesce_level_trim(&mut self) -> Result<()> {
                self.merge_trim(&mut crate::automation::Products::default())
            }
            pub(super) fn merge_trim(&mut self, made: &mut crate::automation::Products) -> Result<()> {
                if self.trim_points().is_empty() {
                    return Ok(());
                }
                if !crate::automation::valid(self.trim_points(), MAX_GAIN)
                    || !crate::automation::valid(&self.gain_points, MAX_GAIN)
                {
                    return Err("invalid volume or Trim automation".into());
                }
                let lanes = [&self.gain_points, self.trim_points()].into_iter()
                    .filter(|p| !p.is_empty()).cloned().collect();
                let (share, points) = made.of(lanes)?;
                let gain = self.gain * share;
                if !gain.is_finite() || gain > MAX_GAIN {
                    return Err("Trim exceeds the volume automation range".into());
                }
                (self.gain, self.gain_points) = (gain, points);
                self.set_trim_points(Points::default());
                Ok(())
            }
            pub fn suspended(&self) -> Suspended {
                self.$($paused).+
            }
            /// Apply suspension only to a working copy prepared for playback.
            fn rest_suspended(&mut self) {
                let paused = std::mem::take(&mut self.$($paused).+);
                if paused.volume || self.is_automation_off() {
                    self.set_trim_points(Points::default());
                }
                if paused.volume {
                    self.gain_points = Default::default();
                }
                if paused.mute {
                    self.mute_points = Default::default();
                }
                if (paused.left || paused.right) && let Some(pan) = self.pan {
                    if paused.left && (paused.right || pan.right.is_none()) {
                        self.pan_points = Default::default();
                    } else {
                        for point in Arc::make_mut(&mut self.pan_points) {
                            if paused.left {
                                point.left = pan.left;
                            }
                            if paused.right {
                                point.right = pan.right;
                            }
                        }
                    }
                }
            }
            fn resume(&mut self, still: Still) {
                if (self.gain_points.is_empty() && self.trim_points().is_empty()) || self.suspended().volume {
                    self.gain = still.gain;
                }
                if self.pan_points.is_empty() {
                    self.pan = still.pan;
                } else if let (Some(fixed), Some(moving)) = (still.pan, self.pan) {
                    self.pan = Some(self.suspended().pan(fixed,moving));
                }
            }
            pub fn is_automation_off(&self) -> bool {
                self.$($still).+.is_some()
            }
            /// The fader without its automation.
            pub fn level(&self) -> f32 {
                self.$($still).+.map_or(self.gain, |s| s.gain)
            }
            /// Set the fader where it stands without its automation.
            pub fn set_level(&mut self, level: f32) {
                match &mut self.$($still).+ {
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
                match self.is_automation_off() || self.suspended().volume {
                    true => self.level(),
                    false => level_at((self.gain, &self.gain_points), frame) * self.trim_at(frame),
                }
            }
            /// The pan without its automation.
            pub fn place(&self) -> Option<Pan> {
                self.$($still).+.map_or(self.pan, |s| s.pan)
            }
            /// Set the pan where it stands without its automation.
            pub fn set_place(&mut self, pan: Pan) {
                match &mut self.$($still).+ {
                    Some(still) => still.pan = Some(pan),
                    None => self.pan = Some(pan),
                }
            }
            /// Take the pan automation away, with the pan at this place.
            pub fn stand_at(&mut self, pan: Pan) {
                self.set_place(pan);
                self.pan_points = Default::default();
            }
            /// The same for one side of it. The other one keeps its own moves.
            pub fn stand_side(&mut self, side: PanSide, at: f32) {
                let Some(mut pan) = self.place() else { return };
                side.set(&mut pan, at);
                self.set_place(pan);
                if let Some(path) = self.path().filter(|p| !p.1.is_empty()) {
                    let (_, points) = with_side(&path, side, &[((0, [at; 2]), true)]);
                    let first = points[0];
                    let alike = |p: &PanPoint| (p.left, p.right) == (first.left, first.right);
                    self.pan_points = match points.iter().all(alike) {
                        true => {
                            self.set_place(first.at(pan.center));
                            Default::default()
                        }
                        false => points,
                    };
                }
            }
            /// Take one side of a path over, and leave the other one as it is.
            pub fn put_side(&mut self, side: PanSide, from: &Path) {
                if let (Some(own), Some(line)) = (self.path(), one_side(from, side)) {
                    let bare = own.1.is_empty() && from.1.is_empty();
                    match (bare, &mut self.pan) {
                        (true, Some(pan)) => side.set(pan, line[0].0.1[0]),
                        _ => self.pan_points = with_side(&own, side, &line).1,
                    }
                }
            }
            /// Where the automation has the pan at this frame.
            pub fn place_at(&self, frame: u64) -> Option<Pan> {
                match self.is_automation_off() {
                    true => self.place(),
                    false => {
                        let moving = pan_at(self.pan, &self.pan_points, frame)?;
                        Some(self.suspended().pan(self.pan?, moving))
                    }
                }
            }
            /// The volume moves by itself.
            pub fn is_ridden(&self) -> bool {
                !self.is_automation_off() && !self.suspended().volume
                    && !(self.gain_points.is_empty() && self.trim_points().is_empty())
            }
            /// It is muted and opened by automation, and not by its button.
            pub fn is_switched(&self) -> bool {
                !self.is_automation_off() && !self.suspended().mute && !self.mute_points.is_empty()
            }
            /// Muted all the time.
            pub fn stays_mute(&self) -> bool {
                self.mute && !self.is_switched()
            }
            /// Whether it is muted at this frame, by its button or by automation.
            pub fn mute_at(&self, frame: u64) -> bool {
                match self.is_switched() {
                    true => mute_at(&self.mute_points, frame),
                    false => self.mute,
                }
            }
            /// Its button with the points that move it.
            pub fn mutes(&self) -> Mutes {
                (self.mute, self.mute_points.clone())
            }
            /// Take the mute automation away, with the button like this.
            pub fn stand_mute(&mut self, on: bool) {
                (self.mute, self.mute_points) = (on, Default::default());
            }
            /// The pan moves by itself. While automation is off it rests, and can be set.
            pub fn is_panned(&self) -> bool {
                self.moving_sides().contains(&true)
            }
            /// The left and right sides can move independently on a shared path.
            pub fn moving_sides(&self) -> [bool; 2] {
                let paused = self.suspended();
                let moving = !self.is_automation_off() && !self.pan_points.is_empty();
                let stereo = self.pan.is_some_and(|p| p.right.is_some());
                [moving && !paused.left, moving && stereo && !paused.right]
            }
            pub fn volume(&self) -> Volume {
                (self.gain, self.gain_points.clone())
            }
            /// The pan with its points, if there is one.
            pub fn path(&self) -> Option<Path> {
                Some((self.pan?, self.pan_points.clone()))
            }
        }
    };
}
controls!(
    Track,
    props.automation.still,
    props.automation.suspended,
    props.automation.trim_points
);
controls!(Send, still, suspended, trim_points);

impl Send {
    /// Play at this level and nothing else. Louder than the control alone can be,
    /// a point makes up for it.
    pub fn hold(&mut self, level: f32) {
        (self.gain, self.gain_points) = (level, Default::default());
        if level > MAX_GAIN {
            self.gain = level / MAX_GAIN;
            self.gain_points = vec![GainPoint {
                frame: 0,
                gain: MAX_GAIN,
                step: true,
            }]
            .into();
        }
    }
}
impl Track {
    pub fn has_trim(&self) -> bool {
        !self.trim_points().is_empty()
            || self.routing.sends.iter().any(|s| !s.trim_points.is_empty())
    }
    /// Merge every level on a working copy. A failed send leaves the source intact.
    pub fn coalesce_trim(&mut self) -> Result<()> {
        if self.has_trim() {
            let mut next = self.clone();
            next.merge_trims(&mut crate::automation::Products::default())?;
            *self = next;
        }
        Ok(())
    }
    pub(super) fn merge_trims(&mut self, made: &mut crate::automation::Products) -> Result<()> {
        self.merge_trim(made)?;
        for send in &mut self.routing.sends {
            send.merge_trim(made)?;
        }
        Ok(())
    }
    pub fn has_suspended_lanes(&self) -> bool {
        !self.suspended().is_empty()
            || self.inserts.iter().any(|i| !i.suspended.is_empty())
            || self.props.surround.iter().any(|p| !p.suspended.is_empty())
            || self.routing.sends.iter().any(|s| {
                !s.suspended.is_empty() || s.surround.iter().any(|p| !p.suspended.is_empty())
            })
    }
    /// Resume every lane, retaining the automation itself.
    pub fn resume_lanes(&mut self) {
        self.props.automation.suspended = Default::default();
        self.inserts.iter_mut().for_each(|i| i.suspended.clear());
        self.props
            .surround
            .iter_mut()
            .for_each(|p| p.suspended.clear());
        for send in &mut self.routing.sends {
            send.suspended = Default::default();
            send.surround.iter_mut().for_each(|p| p.suspended.clear());
        }
    }
    /// Take automation that is off away, with the controls where they rest.
    pub fn rest(&mut self) {
        self.rest_suspended();
        self.inserts.iter_mut().for_each(|i| i.rest_suspended());
        self.props
            .surround
            .iter_mut()
            .for_each(|p| p.rest_suspended());
        for send in &mut self.routing.sends {
            send.rest_suspended();
            send.surround.iter_mut().for_each(|p| p.rest_suspended());
        }
        let Some(still) = self.props.automation.still.take() else {
            return;
        };
        self.props.automation.mode = AutomationMode::Read;
        (self.gain, self.pan) = (still.gain, still.pan);
        (self.gain_points, self.pan_points) = Default::default();
        self.mute_points = Default::default();
        self.inserts.iter_mut().for_each(|i| i.moves.clear());
        self.props.surround.iter_mut().for_each(|s| s.rest());
        for send in &mut self.routing.sends {
            send.surround.iter_mut().for_each(|s| s.rest());
            (send.gain_points, send.pan_points) = Default::default();
            send.mute_points = Default::default();
            if let Some(still) = send.still.take() {
                send.hold(still.gain);
                send.pan = still.pan;
            }
        }
    }
    pub(super) fn set_mode(&mut self, mode: AutomationMode, frame: u64) {
        let own = &mut self.props.automation;
        let was = std::mem::replace(&mut own.mode, mode);
        if was == mode {
            return;
        }
        if mode == AutomationMode::Off {
            // Everything stays where it is right now.
            let pan = self.place_at(frame);
            let gain = self.level_at(frame);
            self.mute = self.mute_at(frame);
            for send in &mut self.routing.sends {
                send.mute = send.mute_at(frame);
                send.still = Some(Still {
                    gain: send.level_at(frame),
                    pan: send.place_at(frame),
                });
            }
            // Frozen audio has what its plug-ins did, and guards them.
            let held = self.frozen.as_ref().map_or(0, |f| f.inserts);
            let open = self.inserts.iter_mut().skip(held);
            open.for_each(|i| i.settle(frame));
            let places = self.routing.sends.iter_mut().map(|s| &mut s.surround);
            let places = places.chain([&mut self.props.surround]).flatten();
            places.for_each(|s| s.settle(frame));
            self.props.automation.still = Some(Still { gain, pan });
            return;
        }
        let Some(still) = self.props.automation.still.take() else {
            return;
        };
        // What does not move by itself was simply set meanwhile.
        self.resume(still);
        for send in &mut self.routing.sends {
            if let Some(still) = send.still.take() {
                send.resume(still);
            }
        }
    }
}
/// Put what a fader did into its volume. Ahead of it nothing changes. Behind it
/// what it is off by fades within `back` frames, and all moves that were there
/// stay.
pub fn write((own, old): &Volume, ride: &Ride, back: u64) -> Result<Volume> {
    let (own, ride) = (*own, ride.lines());
    if ride.is_empty() {
        return Ok((own, old.clone()));
    }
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
    let at = |frame| [scaled(Curve::new(old, frame).sample()); 2];
    let knots = old.iter().map(|p| ((p.frame, [scaled(p.gain); 2]), p.step));
    let moves = ride
        .iter()
        .map(|&(at, to)| (at, [(to / gain).min(MAX_GAIN); 2]));
    let all = lay(
        &knots.collect::<Vec<_>>(),
        &moves.collect::<Vec<_>>(),
        back,
        at,
        (0., MAX_GAIN),
    )?;
    let point = |((frame, [gain, _]), step): Held| GainPoint { frame, gain, step };
    let out = all.into_iter().map(point).collect::<Vec<_>>();
    Ok((gain, out.into()))
}
/// Changes a volume by as much as a fader was moved from its middle. What was there
/// goes on below it, and behind it the change fades within `back` frames.
pub fn trim(old: &Volume, by: &Ride, back: u64) -> Result<Volume> {
    let lines = by.lines();
    let (Some(&(from, _)), Some(&(last, end))) = (lines.first(), lines.last()) else {
        return Ok(old.clone());
    };
    if lines.iter().all(|l| l.1 == 1.) {
        return Ok(old.clone());
    }
    let points = |line: &[(u64, f32)]| -> Points {
        let point = |&(frame, gain): &(u64, f32)| GainPoint {
            frame,
            gain,
            step: false,
        };
        line.iter().map(point).collect()
    };
    let behind = last.checked_add(back.max(1)).ok_or("position overflow")?;
    let mut fades = lines.clone();
    if end != 1. {
        fades.push((behind, 1.));
    }
    let to = fades.last().map_or(last, |l| l.0);
    let by = points(&fades);
    let mut frames = fades.iter().map(|l| l.0).collect::<BTreeSet<_>>();
    for p in old.1.iter().filter(|p| (from..=to).contains(&p.frame)) {
        // One frame ahead, as it can jump there.
        frames.extend([p.frame.saturating_sub(1).max(from), p.frame]);
    }
    let level = |frame| level_at((old.0, &old.1), frame) * level_at((1., &by), frame);
    // Between two of them both can move, and then the line is bent.
    const PARTS: u64 = 8;
    let mut ride = Ride::default();
    let mut before = None::<u64>;
    for frame in frames {
        if let Some(a) = before.filter(|a| frame - a > PARTS) {
            let moves = |line: &Volume| {
                level_at((line.0, &line.1), a) != level_at((line.0, &line.1), frame)
            };
            if moves(old) && moves(&(1., by.clone())) {
                (1..PARTS).for_each(|n| {
                    let at = a + (frame - a) * n / PARTS;
                    ride.note(at, level(at));
                });
            }
        }
        ride.note(frame, level(frame));
        before = Some(frame);
    }
    // The fader and its points can each take this much.
    if ride.lines().iter().any(|l| l.1 > MAX_GAIN * MAX_GAIN) {
        return Err("this change is louder than the automation can be".into());
    }
    write(old, &ride, 1)
}
/// The positions of a pan: where it stands and the points that move it instead.
pub type Path = (Pan, Arc<[PanPoint]>);
/// Put what one side of a pan did into its path, by the rules of `write`. That
/// side was moved over `old`, and the other one is as in `now`.
pub fn write_pan(old: &Path, now: &Path, side: PanSide, ride: &PanRide, back: u64) -> Result<Path> {
    let fine = |(own, points): &Path| own.valid() && valid_pans(points, Some(*own));
    let line = one_side(old, side).filter(|_| fine(old) && fine(now));
    let Some(line) = line.filter(|_| ride.wrong == [false; 2]) else {
        return Err("this pan move cannot be written".into());
    };
    let moves = ride.ride.lines();
    let moves = moves.iter().map(|&(frame, at)| (frame, [at; 2]));
    let at = |frame| [on_side(&line, frame); 2];
    let limits = (-1., 1.);
    let all = lay(&line, &moves.collect::<Vec<_>>(), back, at, limits)?;
    let other = one_side(now, side.other()).map(|line| thinned(line, &old.1));
    Ok((now.0, join(side, &all, other.as_deref())))
}
/// So near to a side of the field, all the way there is something else.
const END: f32 = 1. - 1e-5;
/// Without the points that change nothing. They are there for the other side,
/// which may be elsewhere by now. Those of `old` stay in any case.
fn thinned(line: Vec<Held>, old: &[PanPoint]) -> Vec<Held> {
    // How far off a point may be.
    const SLACK: f64 = 5e-7;
    let mut old = old.iter().map(|p| p.frame).peekable();
    let mut out = Vec::<Held>::with_capacity(line.len());
    // What was left out since the last one that stays: whether all of it is as
    // that one, and the slopes that lead by it.
    let any = (f64::NEG_INFINITY, f64::INFINITY);
    let (mut flat, mut slopes) = (true, any);
    for (n, &point) in line.iter().enumerate() {
        let ((frame, [at, _]), step) = point;
        while old.next_if(|&f| f < frame).is_some() {}
        let known = old.peek() == Some(&frame);
        let Some(&((from, [last, _]), held)) = out.last().filter(|_| !known) else {
            out.push(point);
            (flat, slopes) = (true, any);
            continue;
        };
        let slope =
            |to: u64, at: f32, by: f64| (f64::from(at) + by - f64::from(last)) / (to - from) as f64;
        let level = flat && at == last;
        let lines = (
            slopes.0.max(slope(frame, at, -SLACK)),
            slopes.1.min(slope(frame, at, SLACK)),
        );
        let spare = match line.get(n + 1) {
            None => level,
            Some(&((_, [next, _]), _)) if held || level && next == at => {
                // It stays there up to the next one, whatever that is.
                level && (next == at || step)
            }
            Some(&((to, [next, _]), _)) => {
                let straight = (lines.0..=lines.1).contains(&slope(to, next, 0.));
                straight && at.abs() < END && (!step || next == at)
            }
        };
        match spare {
            true => (flat, slopes) = (level, lines),
            false => {
                out.push(point);
                (flat, slopes) = (true, any);
            }
        }
    }
    out
}
/// The points of one side of a pan, or where it stands. None if it has no such
/// side.
fn one_side((own, points): &Path, side: PanSide) -> Option<Vec<Held>> {
    let still = side.of(*own)?;
    if points.is_empty() {
        return Some(vec![((0, [still; 2]), true)]);
    }
    let of = |p: &PanPoint| Some(((p.frame, [side.of(p.at(own.center))?; 2]), p.step));
    points.iter().map(of).collect()
}
/// Where such a side is at this frame.
fn on_side(line: &[Held], frame: u64) -> f32 {
    let next = line.partition_point(|p| p.0.0 <= frame);
    let Some(((from, [at, _]), step)) = line.get(next.saturating_sub(1)).copied() else {
        return 0.;
    };
    match line.get(next).filter(|_| !step && next > 0) {
        Some(((to, [goal, _]), _)) => along(at, *goal, (frame - from, to - from)),
        None => at,
    }
}
/// A path with one side of it as in `line`, and the other one as it is.
fn with_side(path: &Path, side: PanSide, line: &[Held]) -> Path {
    let other = one_side(path, side.other());
    (path.0, join(side, line, other.as_deref()))
}
/// The points of this side and of the other one, if there is one.
fn join(side: PanSide, line: &[Held], other: Option<&[Held]>) -> Arc<[PanPoint]> {
    let Some(other) = other else {
        let point = |&((frame, [left, _]), step): &Held| PanPoint {
            frame,
            left,
            right: None,
            step,
        };
        return line.iter().map(point).collect();
    };
    let point = |frame, at: [f32; 2], step| {
        let [left, right] = match side {
            PanSide::Left => at,
            PanSide::Right => [at[1], at[0]],
        };
        PanPoint {
            frame,
            left,
            right: Some(right),
            step,
        }
    };
    let both = [line, other];
    let mut frames = both.into_iter().flatten().map(|p| p.0.0).collect();
    loop {
        let out = lay_both(both, &frames, point);
        // Where a side is all the way over is heard, so it has to be there from
        // the same frame on.
        frames = out.iter().map(|p| p.frame).collect();
        let lost = both.map(|line| lost_ends(line, &frames));
        if lost.iter().all(Vec::is_empty) {
            return out.into();
        }
        frames.extend(lost.into_iter().flatten());
    }
}
/// The frames around those where a side reaches or leaves the end of the field,
/// as far as rounding moves them if the line has points at all of these.
fn lost_ends(line: &[Held], frames: &BTreeSet<u64>) -> Vec<u64> {
    let mut out = vec![];
    for w in line.windows(2) {
        let ((from, [at, _]), step) = w[0];
        let (to, [goal, _]) = w[1].0;
        if step {
            continue;
        }
        for turn in edges(at, goal, to - from).into_iter().flatten() {
            let turn = from + turn;
            let before = frames.range(..turn).next_back();
            let (Some(&a), Some(&b)) = (before, frames.range(turn..).next()) else {
                continue;
            };
            let part = [a, b].map(|f| ((f, [on_side(w, f); 2]), false));
            let same = |f| (on_side(&part, f).abs() == 1.) == (on_side(w, f).abs() == 1.);
            if !same(turn - 1) || !same(turn) {
                out.extend([turn - 1, turn]);
            }
        }
    }
    out
}
fn lay_both(
    both: [&[Held]; 2],
    frames: &BTreeSet<u64>,
    point: impl Fn(u64, [f32; 2], bool) -> PanPoint,
) -> Vec<PanPoint> {
    let frames = frames.iter().copied().collect::<Vec<_>>();
    let mut out = Vec::with_capacity(frames.len());
    for (n, &frame) in frames.iter().enumerate() {
        let at = both.map(|line| on_side(line, frame));
        // Held from here on up to the next point of its own.
        let held = both.map(|line| {
            let next = line.partition_point(|p| p.0.0 <= frame);
            next.checked_sub(1).is_none_or(|n| line[n].1) || next == line.len()
        });
        let step = both.iter().any(|line| {
            let next = line.partition_point(|p| p.0.0 <= frame);
            next.checked_sub(1).is_some_and(|n| line[n].1)
        });
        let Some(&next) = frames.get(n + 1) else {
            out.push(point(frame, at, step));
            break;
        };
        let to = both.map(|line| on_side(line, next));
        let still = [0, 1].map(|n| held[n] || at[n] == to[n]);
        if still == [true; 2] {
            out.push(point(frame, at, step));
            continue;
        }
        out.push(point(frame, at, false));
        // One side jumps at the next point while the other one moves up to it.
        if (0..2).any(|n| held[n] && at[n] != to[n]) && next - 1 > frame {
            let last = both.map(|line| on_side(line, next - 1));
            out.push(point(next - 1, last, false));
        }
    }
    out
}
/// Moves in place of a part of a curve. `at` tells what the curve is anywhere.
/// Behind the moves, what they are off by fades within `back` frames.
fn lay(
    old: &[Held],
    ride: &[Knot],
    back: u64,
    at: impl Fn(u64) -> [f32; 2],
    (least, most): (f32, f32),
) -> Result<Vec<Held>> {
    let (Some(&first), Some(&last)) = (ride.first(), ride.last()) else {
        return Ok(old.to_vec());
    };
    let rest = last.0.checked_add(back.max(1)).ok_or("position overflow")?;
    let lead = old.iter().take_while(|p| p.0.0 < first.0);
    let mut out = lead.copied().collect::<Vec<_>>();
    if let Some(before) = first.0.checked_sub(1)
        && at(first.0) != first.1
        && out.last().is_none_or(|p| p.0.0 < before)
    {
        out.push(((before, at(before)), false));
    }
    out.extend(ride.iter().map(|&knot| (knot, false)));
    let under = at(last.0);
    let fading = |frame: u64, value: [f32; 2]| {
        let left = (rest - frame) as f64 / (rest - last.0) as f64;
        let side = |n: usize| {
            let off = last.1[n] - under[n];
            f64::from(value[n]) + f64::from(off) * left
        };
        (frame, [side(0), side(1)])
    };
    // It may go beyond the limits here, and is cut off where it does.
    let mut fade = vec![(last.0, last.1.map(f64::from))];
    let mut held = old.iter().take_while(|p| p.0.0 <= last.0).last();
    let within = old.iter().filter(|p| last.0 < p.0.0 && p.0.0 < rest);
    let steps = |held: Option<&Held>| held.filter(|p| p.1).map(|p| p.0.1);
    for p in within {
        // What was held up to here fades as well.
        if let Some(value) = steps(held)
            && p.0.0 - 1 > fade.last().map_or(0, |p| p.0)
        {
            fade.push(fading(p.0.0 - 1, value));
        }
        fade.push(fading(p.0.0, p.0.1));
        held = Some(p);
    }
    if let Some(value) = steps(held)
        && old.iter().any(|p| p.0.0 == rest)
        && rest - 1 > fade.last().map_or(0, |p| p.0)
    {
        fade.push(fading(rest - 1, value));
    }
    fade.push((rest, at(rest).map(f64::from)));
    let limits = [least, most].map(f64::from);
    for w in fade.windows(2) {
        let within = |v: f64| v.clamp(limits[0], limits[1]) as f32;
        out.extend(crossings(w[0], w[1], limits).map(|(at, to)| ((at, to.map(within)), false)));
        if w[1].0 < rest {
            out.push(((w[1].0, w[1].1.map(within)), false));
        }
    }
    let step = old.iter().take_while(|p| p.0.0 <= rest).last();
    out.push(((rest, at(rest)), step.is_some_and(|p| p.1)));
    out.extend(old.iter().filter(|p| p.0.0 > rest));
    Ok(out)
}
/// The frames next to where a line between two knots goes over a limit.
fn crossings(
    from: (u64, [f64; 2]),
    to: (u64, [f64; 2]),
    limits: [f64; 2],
) -> impl Iterator<Item = (u64, [f64; 2])> {
    let span = to.0 - from.0;
    let on = move |ahead: u64| {
        let part = ahead as f64 / span as f64;
        [0, 1].map(|n| from.1[n] + (to.1[n] - from.1[n]) * part)
    };
    let mut frames = BTreeSet::new();
    for (a, b) in from.1.into_iter().zip(to.1) {
        for limit in limits {
            // Only one side of it is beyond.
            if (a - limit) * (b - limit) < 0. {
                let ahead = ((limit - a) / (b - a) * span as f64) as u64;
                let ahead = ahead.min(span - 1);
                frames.extend(
                    [ahead, ahead + 1]
                        .into_iter()
                        .filter(|&n| 0 < n && n < span),
                );
            }
        }
    }
    frames.into_iter().map(move |n| (from.0 + n, on(n)))
}
impl Session {
    /// The automation mode of a track, and of its group. `frame` is where the
    /// session is, for controls that stop there.
    pub fn set_automation(&mut self, track: usize, mode: AutomationMode, frame: u64) -> Result<()> {
        self.tracks.get(track).ok_or("unknown track")?;
        // A mute that is where a move left it does not choose between takes.
        let shut = crate::takes::shut(&self.tracks);
        crate::takes::remember(&mut self.tracks);
        for i in self.followers(track, Attribute::AutomationMode) {
            let button = self.tracks[i].mute;
            self.tracks[i].set_mode(mode, frame);
            if shut[i] {
                self.tracks[i].mute = button;
            }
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
pub fn pan_at(pan: Option<Pan>, points: &[PanPoint], frame: u64) -> Option<Pan> {
    let still = pan?;
    let next = points.partition_point(|p| p.frame <= frame);
    let Some(from) = next.checked_sub(1).or((!points.is_empty()).then_some(0)) else {
        return pan;
    };
    let from = points[from];
    let to = points
        .get(next)
        .filter(|t| !from.step && t.frame > from.frame);
    let part = to.map_or((0, 1), |t| {
        (frame.saturating_sub(from.frame), t.frame - from.frame)
    });
    let to = to.unwrap_or(&from);
    let mix = |a, b| along(a, b, part);
    Some(Pan {
        left: mix(from.left, to.left),
        right: from.right.zip(to.right).map(|(a, b)| mix(a, b)),
        center: still.center,
    })
}
#[cfg(test)]
#[path = "writing_tests.rs"]
mod tests;
