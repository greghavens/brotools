//! Controls of plug-ins that move over time.
//!
//! The points of a control belong to its insert and go by the id of the
//! control. They hold where it stands on its way from one end to the other, so
//! that a straight line is an even turn of a logarithmic control too. What an
//! insert is set to only matters where nothing moves it.
use super::*;
use crate::{
    Track,
    automation::{Curve, Points, valid},
};
use std::{borrow::Cow, collections::BTreeSet, ops::RangeInclusive};

/// Moves the bypass like a control. All above the middle is bypassed.
pub const BYPASS: &str = "bypass";
/// The points of each control that moves.
pub type Paths = BTreeMap<String, Points>;

impl Param {
    /// Where this value lies, from zero to one.
    pub fn spot(&self, value: f32) -> f32 {
        let [low, high, value] = [self.min, self.max, self.tidy(value)].map(f64::from);
        let part = match self.log && low > 0. {
            true => (value / low).ln() / (high / low).ln(),
            false => (value - low) / (high - low),
        };
        part.clamp(0., 1.) as f32
    }
    /// The value there.
    pub fn at(&self, spot: f32) -> f32 {
        if spot <= 0. {
            return self.min;
        }
        if spot >= 1. {
            return self.max;
        }
        let [low, high, spot] = [self.min, self.max, spot].map(f64::from);
        self.tidy(match self.log && low > 0. {
            true => low * (high / low).powf(spot),
            false => low + (high - low) * spot,
        } as f32)
    }
    /// It can move while the session plays.
    pub fn moves(&self) -> bool {
        !self.structural
    }
}
impl Insert {
    /// Whether anything of it moves by itself.
    pub fn is_ridden(&self) -> bool {
        self.moves.values().any(|p| !p.is_empty())
    }
    /// Where the control with this id stands on its own.
    pub(crate) fn resting(&self, id: &str) -> Option<f32> {
        if id == BYPASS {
            return Some(if self.bypass { 1. } else { 0. });
        }
        let p = spec(&self.plugin)?.params.iter().find(|p| p.id == id)?;
        Some(p.spot(self.value(p)))
    }
    /// Sets what moves to where it is at this frame. The points stay.
    pub fn settle(&mut self, frame: u64) {
        let Some(spec) = spec(&self.plugin) else {
            return;
        };
        let moves = std::mem::take(&mut self.moves);
        for (id, points) in moves.iter().filter(|m| !m.1.is_empty()) {
            let spot = Curve::new(points, frame).sample();
            if id == BYPASS {
                self.bypass = spot > 0.5;
            } else if let Some(p) = spec.params.iter().find(|p| p.id == id) {
                self.set(p, p.at(spot));
            }
        }
        self.moves = moves;
    }
    /// The same, standing still where it is at this frame.
    pub fn at(&self, frame: u64) -> Self {
        let mut own = self.clone();
        own.settle(frame);
        own.moves.clear();
        own
    }
    /// Without its points, so that it goes by its settings.
    pub fn still(&self) -> Cow<'_, Self> {
        if !self.is_ridden() {
            return Cow::Borrowed(self);
        }
        let mut own = self.clone();
        own.moves.clear();
        Cow::Owned(own)
    }
    /// Takes the points of its switches and of the bypass from here.
    pub(crate) fn keep_switches(&mut self, from: &Self) {
        let glides = |id: &str| {
            let mut all = spec(&self.plugin).into_iter().flat_map(|s| s.params);
            all.any(|p| p.id == id && p.choices.is_empty())
        };
        let switches = from.moves.iter().filter(|m| !glides(m.0));
        let switches = switches.map(|(id, p)| (id.clone(), p.clone()));
        self.moves.extend(switches.collect::<Vec<_>>());
    }
    /// Checks the points alone. What this version does not know stays as it is.
    pub(crate) fn check_moves(&self, track: &str) -> Result<()> {
        spec(&self.plugin).map_or(Ok(()), |spec| self.validate_moves(spec, track))
    }
    fn validate_moves(&self, spec: &Spec, track: &str) -> Result<()> {
        for (id, points) in &self.moves {
            let known = spec.params.iter().any(|p| p.id == id && p.moves());
            // Notes are changed before playback, where nothing can move.
            if spec.role == Role::Notes || !(known || id == BYPASS) {
                return Err(format!("{} on {track} cannot automate {id}", spec.name).into());
            }
            if !valid(points, 1.) {
                return Err(format!("invalid automation of {} {id} on {track}", spec.name).into());
            }
        }
        Ok(())
    }
}
impl Track {
    /// Whether a control of a plug-in moves by itself.
    pub fn has_moving_plugins(&self) -> bool {
        !self.is_automation_off() && self.inserts.iter().any(Insert::is_ridden)
    }
    /// A plug-in of this track as it plays, with its points if they count.
    pub fn insert_heard<'a>(&self, insert: &'a Insert) -> Cow<'a, Insert> {
        match self.is_automation_off() {
            true => insert.still(),
            false => Cow::Borrowed(insert),
        }
    }
    /// The same, standing where it is at this frame.
    pub fn insert_at<'a>(&self, insert: &'a Insert, frame: u64) -> Cow<'a, Insert> {
        match self.is_automation_off() || !insert.is_ridden() {
            true => insert.still(),
            false => Cow::Owned(insert.at(frame)),
        }
    }
}

/// What moves in one processor, for the audio thread.
#[derive(Default)]
pub(super) struct Lines(Vec<Line>);
struct Line {
    /// The place of a control among the others, or none for the bypass.
    place: Option<usize>,
    points: Points,
    /// It goes by its setting instead, for now.
    held: bool,
}
impl Lines {
    pub fn new(insert: &Insert, spec: &Spec) -> Self {
        let moving = insert.moves.iter().filter(|m| !m.1.is_empty());
        let line = |(id, points): (&String, &Points)| {
            let place = spec.params.iter().position(|p| p.id == id);
            (place.is_some() || id == BYPASS).then(|| Line {
                place,
                points: points.clone(),
                held: false,
            })
        };
        Self(moving.filter_map(line).collect())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Whether each of them is held.
    pub fn hold(&mut self, held: impl Fn(Option<usize>) -> bool) {
        for line in &mut self.0 {
            line.held = held(line.place);
        }
    }
    /// The same as in the lines of the same insert elsewhere.
    pub fn follow(&mut self, other: &Self) {
        for (line, other) in self.0.iter_mut().zip(&other.0) {
            line.held = other.held;
        }
    }
    /// Whether this control moves by itself, or the bypass without one.
    pub fn has(&self, place: Option<usize>) -> bool {
        self.0.iter().any(|l| !l.held && l.place == place)
    }
    /// The least and the most a control has in this span, or the bypass without
    /// one, if it moves. Goes through all its points.
    pub fn reach(&self, place: Option<usize>, span: &RangeInclusive<u64>) -> Option<[f32; 2]> {
        let line = self.0.iter().find(|l| l.place == place)?;
        let ends = [*span.start(), *span.end()];
        let ends = ends.map(|f| Curve::new(&line.points, f).sample());
        let inside = line.points.iter().filter(|p| span.contains(&p.frame));
        let all = inside.map(|p| p.gain).chain(ends);
        Some(all.fold([1., 0.], |[a, b], x| [f32::min(a, x), f32::max(b, x)]))
    }
    /// The frames at which to look at them, in order, to miss nothing that they do
    /// in this span: at and right ahead of every point, on the way between two, and
    /// from this frame on.
    pub fn moments(&self, span: RangeInclusive<u64>, from: u64) -> Vec<u64> {
        const PARTS: u64 = 16;
        let mut all = BTreeSet::from([*span.start(), from, *span.end()]);
        for line in &self.0 {
            let frames = line.points.iter().map(|p| p.frame);
            let frames = frames.filter(|f| span.contains(f)).collect::<Vec<_>>();
            all.extend(frames.iter().flat_map(|&f| [f.saturating_sub(1), f]));
            let starts = [*span.start()].into_iter().chain(frames.iter().copied());
            for (a, b) in starts.zip(frames.iter().copied().chain([*span.end()])) {
                all.extend((1..PARTS).map(|n| a + (b - a) / PARTS * n));
            }
        }
        all.into_iter().filter(|f| span.contains(f)).collect()
    }
    /// Where all of them are at this frame.
    pub fn read(&self, frame: u64, params: &[Param], want: &mut [f32], on: &mut bool) {
        for line in self.0.iter().filter(|l| !l.held) {
            let spot = Curve::new(&line.points, frame).sample();
            match line.place {
                Some(n) => want[n] = params[n].at(spot),
                None => *on = spot <= 0.5,
            }
        }
    }
}
