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
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    ops::RangeInclusive,
};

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
        if let Some(own) = &self.foreign {
            let id = id.parse().ok()?;
            let control = own.automated.get(&id)?;
            return own.values.get(id).map(|v| control.spot(v));
        }
        let p = spec(&self.plugin)?.params.iter().find(|p| p.id == id)?;
        Some(p.spot(self.value(p)))
    }
    /// Takes its points away. One of others still has to be told where the controls stand
    /// that had some, as it may have been left anywhere.
    pub(crate) fn calm(&mut self) {
        match self.foreign {
            Some(_) => self.moves.values_mut().for_each(|p| *p = Points::default()),
            None => self.moves.clear(),
        }
    }
    /// Tells the kind of plug-in from others.
    pub fn kind(&self) -> String {
        match &self.foreign {
            Some(own) => format!("{}:{}", own.format, own.id),
            None => self.plugin.clone(),
        }
    }
    /// The controls of a plug-in of others that are enabled for automation.
    pub(super) fn others(&self) -> Vec<u32> {
        let own = self.foreign.iter().flat_map(|_| self.moves.keys());
        own.filter_map(|id| id.parse().ok()).collect()
    }
    pub(crate) fn rest_suspended(&mut self) {
        for id in std::mem::take(&mut self.suspended) {
            if let Some(points) = self.moves.get_mut(&id) {
                // Empty paths keep the control enabled for automation.
                *points = Default::default();
            }
        }
    }
    /// Sets what moves to where it is at this frame. The points stay.
    pub fn settle(&mut self, frame: u64) {
        if let Some(own) = &mut self.foreign {
            for (id, points) in self.moves.iter().filter(|m| !m.1.is_empty()) {
                if self.suspended.contains(id) {
                    continue;
                }
                let spot = Curve::new(points, frame).sample();
                if id == BYPASS {
                    self.bypass = spot > 0.5;
                } else if let Ok(id) = id.parse()
                    && let Some(control) = own.automated.get(&id)
                {
                    own.values.insert(id, control.at(spot));
                }
            }
            return;
        }
        let Some(spec) = spec(&self.plugin) else {
            return;
        };
        let moves = std::mem::take(&mut self.moves);
        for (id, points) in moves.iter().filter(|m| !m.1.is_empty()) {
            if self.suspended.contains(id) {
                continue;
            }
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
        own.calm();
        own
    }
    /// Without its points, so that it goes by its settings.
    pub fn still(&self) -> Cow<'_, Self> {
        if !self.is_ridden() {
            return Cow::Borrowed(self);
        }
        let mut own = self.clone();
        own.calm();
        Cow::Owned(own)
    }
    /// Takes the points of its switches and of the bypass from here.
    pub(crate) fn keep_switches(&mut self, from: &Self) {
        let glides = |id: &str| {
            if let Some(own) = &self.foreign {
                let id = id.parse().ok();
                return id
                    .and_then(|id: u32| own.automated.get(&id))
                    .is_some_and(|c| !c.steps);
            }
            let mut all = spec(&self.plugin).into_iter().flat_map(|s| s.params);
            all.any(|p| p.id == id && p.choices.is_empty())
        };
        let switches = from.moves.iter().filter(|m| !glides(m.0));
        let switches = switches.map(|(id, p)| (id.clone(), p.clone()));
        self.moves.extend(switches.collect::<Vec<_>>());
    }
    /// Checks the points alone. What this version does not know stays as it is.
    pub(crate) fn check_moves(&self, track: &str) -> Result<()> {
        if self.foreign.is_some() {
            for (id, points) in &self.moves {
                let known = id == BYPASS || id.parse::<u32>().is_ok_and(|n| n.to_string() == *id);
                if !known || !valid(points, 1.) {
                    let name = self.title();
                    return Err(format!("invalid automation of {name} {id} on {track}").into());
                }
            }
            return Ok(());
        }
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
            false if insert.suspended.is_empty() => Cow::Borrowed(insert),
            false => {
                let mut own = insert.clone();
                own.rest_suspended();
                Cow::Owned(own)
            }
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
pub(super) struct Lines {
    all: Vec<Line>,
    /// Which of them has each control, and the bypass last.
    by: Vec<Option<usize>>,
}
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
        let others = insert.others();
        // Each is looked up once, and by its number from here on.
        let ids = others.iter().enumerate().map(|(n, id)| (*id, n));
        let ids = ids.collect::<HashMap<_, _>>();
        let line = |(id, points): (&String, &Points)| {
            let place = match &insert.foreign {
                Some(_) => id.parse().ok().and_then(|id: u32| ids.get(&id).copied()),
                None => spec.params.iter().position(|p| p.id == id),
            };
            (place.is_some() || id == BYPASS).then(|| Line {
                place,
                points: points.clone(),
                held: false,
            })
        };
        let all = moving.filter_map(line).collect::<Vec<_>>();
        let mut by = vec![None; spec.params.len().max(others.len()) + 1];
        let bypass = by.len() - 1;
        for (n, line) in all.iter().enumerate() {
            by[line.place.unwrap_or(bypass)] = Some(n);
        }
        Self { all, by }
    }
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    /// Whether each of them is held.
    pub fn hold(&mut self, held: impl Fn(Option<usize>) -> bool) {
        for line in &mut self.all {
            line.held = held(line.place);
        }
    }
    /// The same as in the lines of the same insert elsewhere.
    pub fn follow(&mut self, other: &Self) {
        for (line, other) in self.all.iter_mut().zip(&other.all) {
            line.held = other.held;
        }
    }
    /// Whether this control moves by itself, or the bypass without one.
    pub fn has(&self, place: Option<usize>) -> bool {
        self.line(place).is_some_and(|l| !l.held)
    }
    fn line(&self, place: Option<usize>) -> Option<&Line> {
        let place = place.or(self.by.len().checked_sub(1))?;
        self.all.get((*self.by.get(place)?)?)
    }
    /// The least and the most a control has in this span, or the bypass without
    /// one, if it moves. Goes through all its points.
    pub fn reach(&self, place: Option<usize>, span: &RangeInclusive<u64>) -> Option<[f32; 2]> {
        let line = self.line(place)?;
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
        for line in &self.all {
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
        for line in self.all.iter().filter(|l| !l.held) {
            let spot = Curve::new(&line.points, frame).sample();
            match line.place {
                // Those of others say themselves what is there.
                Some(n) => want[n] = params.get(n).map_or(spot, |p| p.at(spot)),
                None => *on = spot <= 0.5,
            }
        }
    }
}
