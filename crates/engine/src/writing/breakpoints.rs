//! Single points of a curve: added, moved, taken away, or trimmed together.
pub(crate) mod pieces;
use super::*;
use crate::{Control, stretch};
use pieces::{CurveOf, Placed, placed};
use std::ops::Range;

/// One change to the points of a volume or of one side of a pan. Levels are
/// those of the whole control, with its fader.
#[derive(Clone, Debug, PartialEq)]
pub enum PointEdit {
    /// On the curve, or at this value.
    Add {
        frame: u64,
        at: Option<f32>,
    },
    /// It stays between the points beside it.
    Move {
        from: u64,
        to: u64,
        at: f32,
    },
    Remove {
        frame: u64,
    },
    /// A volume is multiplied and a pan is moved by this. Points at both ends
    /// keep the rest as it was, unless they are not wanted.
    Trim {
        range: Range<u64>,
        by: f32,
        anchors: bool,
    },
    /// All points from the first to the last of these frames go this much
    /// later, with the curve between them. No point outside gives way.
    Nudge {
        from: u64,
        to: u64,
        by: i64,
    },
}
const GONE: &str = "this automation point is gone";
const WRONG: &str = "this automation cannot be edited";

const NONE: &str = "there are no automation points in the selection";
const EARLY: &str = "the automation would begin ahead of the session";
const MEETS: &str = "another automation point is in the way";
const THERE: &str = "there is an automation point here already";
const THERE_TOO: &str = "another track of the group has a point here already";
const SHUT: &str = "the fader is all the way down, raise it to edit its automation";
const LOUD: &str = "without this point it could not be as loud as it is";
const NO_SHARE: &str =
    "a level that is all the way down cannot take its group along, suspend the group to raise it";
/// So quiet that no share of it tells how far the others go.
const FLOOR: f32 = 1e-6;
/// A little over is only what a division left.
const OVER: f32 = 1. + 1e-6;

/// Which points an edit touches. All others stay as they are, to the last digit.
#[derive(Clone, Debug)]
enum Place {
    Add(u64),
    Move(u64, u64),
    Remove(u64),
    Trim(Range<u64>, bool),
    Nudge(u64, u64, i64),
    /// Those from the first to the last of these frames go. The curve then goes
    /// straight between the ones that stay.
    Delete(u64, u64),
    /// Those in this range go, with new ones at its ends that keep the rest.
    Cut(Range<u64>),
    /// These come in place of what is in this range.
    Lay(Range<u64>, Vec<Held>),
    /// Those in this range go that lie this close to the line between the others.
    Thin(Range<u64>, f64),
}
/// What becomes of the values of these points.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    Same,
    /// The level or the place of the whole control.
    To(f32),
    /// A level this many times, a pan this much further.
    By(f32),
}
impl PointEdit {
    fn parts(&self) -> (Place, Turn) {
        match *self {
            Self::Add { frame, at } => (Place::Add(frame), at.map_or(Turn::Same, Turn::To)),
            Self::Move { from, to, at } => (Place::Move(from, to), Turn::To(at)),
            Self::Remove { frame } => (Place::Remove(frame), Turn::Same),
            Self::Trim {
                ref range,
                by,
                anchors,
            } => (Place::Trim(range.clone(), anchors), Turn::By(by)),
            Self::Nudge { from, to, by } => (Place::Nudge(from, to, by), Turn::Same),
        }
    }
}
fn find(line: &[Held], frame: u64) -> std::result::Result<usize, usize> {
    line.binary_search_by_key(&frame, |p| p.0.0)
}
/// The value here. `still` is where the control is without any points.
fn value(line: &[Held], still: f32, frame: u64) -> f32 {
    match line.is_empty() {
        true => still,
        false => on_side(line, frame),
    }
}
/// Puts a point on the curve, unless one is here. A pan is still all the way over
/// for as long as it was.
fn put(line: &mut Vec<Held>, still: f32, frame: u64, pans: bool) {
    if let Err(n) = find(line, frame) {
        if let Some(from) = n.checked_sub(1).filter(|&n| pans && n + 1 < line.len()) {
            let (from, to) = (line[from].0.0, line[n].0.0);
            let guards = |p: &[Placed]| {
                let mut all = stretch::guards(p, from, frame);
                all.extend(stretch::guards(p, frame, to));
                all
            };
            let guards = placed(line, guards);
            if !guards.is_empty() {
                let own = [on_side(line, frame); 2];
                line.extend(guards);
                line.push(((frame, own), false));
                line.sort_by_key(|p| p.0.0);
                return;
            }
        }
        let own = [value(line, still, frame); 2];
        // Between two points it goes on as it was, held or not.
        let held = n.checked_sub(1).is_some_and(|n| line[n].1);
        line.insert(n, ((frame, own), held));
    }
}
/// How far a point can go to both sides without meeting another one.
fn room(frames: &[u64], n: usize) -> (u64, u64) {
    let low = n.checked_sub(1).map_or(0, |n| frames[n] + 1);
    (low, frames.get(n + 1).map_or(u64::MAX, |f| f - 1))
}
/// `pans` tells that 1 and -1 are the ends of a field. Outside of what an edit is
/// for these are left and reached at the same frames as before.
fn edited(
    line: &[Held],
    still: f32,
    place: &Place,
    new: &dyn Fn(f32) -> f32,
    pans: bool,
) -> Result<Vec<Held>> {
    let mut out = line.to_vec();
    match *place {
        Place::Add(frame) => {
            if find(&out, frame).is_ok() {
                return Err(THERE.into());
            }
            let own = value(&out, still, frame);
            // One that goes elsewhere takes the curve beside it along.
            put(&mut out, still, frame, pans && new(own) == own);
            let n = find(&out, frame).map_err(|_| GONE)?;
            out[n].0.1 = [new(own); 2];
        }
        Place::Move(from, to) => {
            let n = find(&out, from).map_err(|_| GONE)?;
            let frames = out.iter().map(|p| p.0.0).collect::<Vec<_>>();
            let (low, high) = room(&frames, n);
            out[n].0 = (to.clamp(low, high), [new(out[n].0.1[0]); 2]);
        }
        Place::Remove(frame) => {
            out.remove(find(&out, frame).map_err(|_| GONE)?);
        }
        Place::Trim(ref range, anchors) => {
            if range.is_empty() {
                return Err(WRONG.into());
            }
            if anchors {
                // Only the last frame ahead and the first one behind.
                if let Some(before) = range.start.checked_sub(1) {
                    put(&mut out, still, before, pans);
                }
                for frame in [range.start, range.end, range.end - 1] {
                    put(&mut out, still, frame, pans);
                }
            }
            for ((_, at), _) in out.iter_mut().filter(|p| range.contains(&p.0.0)) {
                *at = [new(at[0]); 2];
            }
        }
        Place::Nudge(from, to, by) => {
            let within = |line: &[Held]| {
                let first = line.partition_point(|p| p.0.0 < from);
                first..line.partition_point(|p| p.0.0 <= to)
            };
            let own = within(&out);
            if from > to || own.is_empty() {
                return Err(NONE.into());
            }
            // A slope that the selection cuts goes along as far as it is in it.
            let slopes = |a: usize, b: usize| {
                let (a, b) = (out.get(a), out.get(b));
                a.zip(b).is_some_and(|(a, b)| !a.1 && a.0.1 != b.0.1)
            };
            let before = own.start > 0 && slopes(own.start - 1, own.start);
            let behind = slopes(own.end - 1, own.end);
            let ends = [before.then_some(from), behind.then_some(to)];
            for frame in ends.into_iter().flatten() {
                put(&mut out, still, frame, pans);
            }
            let own = within(&out);
            for n in own.clone() {
                let at = out[n].0.0.checked_add_signed(by).ok_or(EARLY)?;
                out[n].0.0 = at;
            }
            let ahead = own.start.checked_sub(1).map(|n| out[n].0.0);
            let next = out.get(own.end).map(|p| p.0.0);
            let is_free = ahead.is_none_or(|f| f < out[own.start].0.0)
                && next.is_none_or(|f| f > out[own.end - 1].0.0);
            if !is_free {
                return Err(MEETS.into());
            }
        }
        Place::Delete(from, to) => {
            out.retain(|p| !(from..=to).contains(&p.0.0));
            if out.len() == line.len() {
                return Err(NONE.into());
            }
        }
        Place::Thin(ref range, share) => {
            out = match pans {
                true => placed(&out, |p| stretch::thinned(p, range, share)),
                false => stretch::thinned(&out, range, share),
            };
        }
        Place::Cut(ref range) => {
            out = match pans {
                true => placed(&out, |p| stretch::cleared(p, range)),
                false => stretch::cleared(&out, range),
            };
        }
        Place::Lay(ref range, ref new) => {
            let rest = ((0, [still; 2]), false);
            out = match pans {
                true => {
                    let new = new.iter().map(|&p| Placed(p)).collect();
                    let pieces = [(range.clone(), new)];
                    placed(&out, |p| stretch::woven(p, &pieces, Placed(rest)))
                }
                false => stretch::woven(&out, &[(range.clone(), new.clone())], rest),
            };
        }
    }
    Ok(out)
}
/// Changes the points of a volume.
pub fn edit_volume(old: &Volume, edit: &PointEdit) -> Result<Volume> {
    let (place, turn) = edit.parts();
    turn_volume(old, &place, turn)
}
fn turn_volume((own, old): &Volume, place: &Place, turn: Turn) -> Result<Volume> {
    let line = |p: &GainPoint| ((p.frame, [p.gain; 2]), p.step);
    let line = old.iter().map(line).collect::<Vec<_>>();
    let mut own = *own;
    // The points multiply the fader, also while it is all the way down. Then
    // they are kept for when it comes up again.
    let still = 1.;
    let most = if own > 0. { MAX_GAIN / own } else { MAX_GAIN };
    let new: Box<dyn Fn(f32) -> f32> = match turn {
        Turn::Same => Box::new(|at| at),
        Turn::To(goal) => {
            let peak = line.iter().map(|p| p.0.1[0] * own).fold(MAX_GAIN, f32::max);
            if !(0.0..=peak * OVER).contains(&goal) {
                return Err(WRONG.into());
            }
            let now = match *place {
                Place::Add(frame) | Place::Move(frame, _) => own * value(&line, still, frame),
                _ => return Err(WRONG.into()),
            };
            if goal == now {
                Box::new(|at| at)
            } else if own > 0. {
                Box::new(move |_| goal / own)
            } else {
                let touched = |p: &&Held| !matches!(*place, Place::Move(from, _) if from == p.0.0);
                if line.iter().filter(touched).any(|p| p.0.1[0] > 0.) {
                    return Err(SHUT.into());
                }
                // Nothing is lost if the fader goes up and the points stay down.
                own = 1.;
                Box::new(move |_| goal)
            }
        }
        Turn::By(by) => {
            if !(0.0..f32::INFINITY).contains(&by) {
                return Err(WRONG.into());
            }
            // One that is louder already is not pulled down by a push up.
            Box::new(move |at| (at * by).min(most.max(at)))
        }
    };
    let out = edited(&line, still, place, &new, false)?;
    if out.is_empty() {
        let last = own * line.first().map_or(still, |p| p.0.1[0]);
        if last > MAX_GAIN * OVER {
            return Err(LOUD.into());
        }
        return Ok((last.min(MAX_GAIN), Points::default()));
    }
    let peak = out.iter().map(|p| p.0.1[0]).fold(0., f32::max);
    let share = (peak / MAX_GAIN).max(1.);
    let point = |&((frame, [at, _]), step): &Held| GainPoint {
        frame,
        gain: match share > 1. {
            true => (at / share).min(MAX_GAIN),
            false => at,
        },
        step,
    };
    Ok((own * share, out.iter().map(point).collect()))
}
/// Changes the points of a control of a plug-in, which stands at `rest` without any.
/// Each value lies between zero and one, and a trim moves it. A new point of a
/// `switch` holds until the next one.
pub fn edit_spots(old: &[GainPoint], rest: f32, switch: bool, edit: &PointEdit) -> Result<Points> {
    let (place, turn) = edit.parts();
    turn_spots(old, (rest, switch), &place, turn)
}
fn turn_spots(
    old: &[GainPoint],
    (rest, switch): (f32, bool),
    place: &Place,
    turn: Turn,
) -> Result<Points> {
    let line = |p: &GainPoint| ((p.frame, [p.gain; 2]), p.step);
    let line = old.iter().map(line).collect::<Vec<_>>();
    let new = |at: f32| match turn {
        Turn::Same => at,
        Turn::To(goal) => goal.clamp(0., 1.),
        Turn::By(by) => (at + by).clamp(0., 1.),
    };
    let out = edited(&line, rest, place, &new, false)?;
    let point = |&((frame, [gain, _]), step): &Held| {
        let known = find(&line, frame).is_ok();
        GainPoint {
            frame,
            gain,
            step: step || switch && !known && matches!(place, Place::Add(_)),
        }
    };
    Ok(out.iter().map(point).collect())
}
/// While its automation is `off` the button is what counts, also once the points
/// are gone.
fn turn_mutes((button, old): &Mutes, off: bool, place: &Place) -> Result<Mutes> {
    let on = |mute| f32::from(u8::from(mute));
    let line = old.iter().map(|p| ((p.frame, [on(p.mute); 2]), true));
    let line = line.collect::<Vec<_>>();
    let out = edited(&line, on(*button), place, &|at| at, false)?;
    let Some(first) = old.first().filter(|_| out.is_empty()) else {
        let point = |&((frame, [at, _]), _): &Held| MutePoint {
            frame,
            mute: at > 0.5,
        };
        return Ok((*button, out.iter().map(point).collect()));
    };
    Ok((if off { *button } else { first.mute }, Default::default()))
}
/// Changes the points of one side of a pan. The other side stays where it is.
pub fn edit_pan(path: &Path, side: PanSide, edit: &PointEdit) -> Result<Path> {
    let (place, turn) = edit.parts();
    turn_pan(path, side, &place, turn)
}
fn turn_pan(path: &Path, side: PanSide, place: &Place, turn: Turn) -> Result<Path> {
    let (own, points) = path;
    let still = side.of(*own).filter(|_| own.valid()).ok_or(WRONG)?;
    if !valid_pans(points, Some(*own)) {
        return Err(WRONG.into());
    }
    let line = match points.is_empty() {
        true => Vec::new(),
        false => one_side(path, side).ok_or(WRONG)?,
    };
    let new = |at: f32| match turn {
        Turn::Same => at,
        Turn::To(goal) => goal,
        Turn::By(by) => (at + by).clamp(-1., 1.),
    };
    let fits = match turn {
        Turn::Same => true,
        Turn::To(goal) => (-1.0..=1.).contains(&goal),
        Turn::By(by) => by.is_finite(),
    };
    if !fits {
        return Err(WRONG.into());
    }
    let mut out = edited(&line, still, place, &new, true)?;
    let bare = out.is_empty();
    // A side that stands still has one point, and what comes behind it later
    // does not begin with a jump.
    if bare {
        let last = line.first().map_or(still, |p| p.0.1[0]);
        out.push(((0, [last; 2]), false));
    }
    let mut other = match points.is_empty() {
        // It has no point of its own, so it takes part in the first new one.
        true => side
            .other()
            .of(*own)
            .map(|at| vec![((out[0].0.0, [at; 2]), false)]),
        false => one_side(path, side.other()),
    };
    // Both sides have a point where one of them needs it. The one that went away
    // here goes there as well, if it changes nothing there.
    if let Some(other) = &mut other {
        let gone = |f| find(&out, f).is_err() && find(&line, f).is_ok();
        let mut kept: Vec<Held> = Vec::with_capacity(other.len());
        for (n, &own) in other.iter().enumerate() {
            let next = other.get(n + 1).copied();
            if !gone(own.0.0) || !is_spare(kept.last().copied(), own, next) {
                kept.push(own);
            }
        }
        if let ([only], Some(new)) = (&mut kept[..], out.first())
            && gone(only.0.0)
        {
            // A side that stands still shares any point there is.
            only.0.0 = new.0.0;
        }
        *other = kept;
    }
    let all = join(side, &out, other.as_deref());
    let first = all[0].at(own.center);
    let alike = |p: &PanPoint| p.at(own.center) == first;
    match bare && all.iter().all(alike) {
        true => Ok((first, Default::default())),
        false => Ok((*own, all)),
    }
}
/// The frames from which on this line is all the way over to a side, or is so no
/// longer.
fn turns(line: &[Held]) -> BTreeSet<u64> {
    let mut out = line.iter().map(|h| h.0.0).collect::<BTreeSet<_>>();
    for w in line.windows(2) {
        let ((from, [at, _]), step) = w[0];
        let (to, [goal, _]) = w[1].0;
        if !step {
            let ends = edges(at, goal, to - from).into_iter().flatten();
            out.extend(ends.map(|n| from + n));
        }
    }
    let over = |f| on_side(line, f).abs() == 1.;
    out.retain(|&f| f > 0 && over(f) != over(f - 1));
    out
}
/// The line is the same without this point, which lies between these two. Only
/// they matter, so a long line is gone through once.
fn is_spare(last: Option<Held>, own: Held, next: Option<Held>) -> bool {
    let line = |own| [last, own, next].into_iter().flatten().collect::<Vec<_>>();
    let (with, less) = (line(Some(own)), line(None));
    if less.is_empty() {
        return false;
    }
    // Where a side leaves the edge or gets there can count to the frame, however
    // close the two lines are.
    if turns(&with) != turns(&less) {
        return false;
    }
    let at = own.0.0;
    let to = next.map_or(at.saturating_add(1), |p| p.0.0 - 1);
    // All the way to a side is something else than nearly there.
    let same = |f| {
        let (a, b) = (on_side(&with, f), on_side(&less, f));
        (a - b).abs() <= 5e-7 && (a.abs() == 1.) == (b.abs() == 1.)
    };
    [at.saturating_sub(1), at, to].into_iter().all(same)
}

impl Session {
    /// Changes the points of a control on a track, and those of the others in
    /// relation to it: a level by the same share, a pan by the same way. Only a
    /// point at the same place goes away or moves in time with it, and no
    /// further than all of them can. A track without the control or the point
    /// takes no part, as in a mix group. Returns how many did not. If one of the
    /// others cannot go along, nothing changes at all.
    pub fn edit_points(
        &mut self,
        track: usize,
        others: &BTreeSet<usize>,
        control: Control,
        edit: &PointEdit,
    ) -> Result<usize> {
        let lead = self.tracks.get(track).ok_or("unknown track")?;
        let old = Own::of(lead, control.into()).ok_or("this track has no such control")?;
        let (mut place, turn) = edit.parts();
        let mut apart = 0;
        let mut group = Vec::new();
        for &i in others.iter().filter(|&&i| i != track) {
            let own = self.tracks.get(i).and_then(|t| Own::of(t, control.into()));
            match own.filter(|own| match place {
                Place::Move(from, _) | Place::Remove(from) => own.has(from),
                Place::Nudge(from, to, _) => own.has_any(from, to),
                _ => true,
            }) {
                Some(own) => group.push((i, own)),
                None => apart += 1,
            }
        }
        // What is together stays together.
        if let Place::Move(from, to) = &mut place {
            for own in std::iter::once(&old).chain(group.iter().map(|g| &g.1)) {
                let (low, high) = own.room(*from).ok_or(GONE)?;
                *to = (*to).clamp(low, high);
            }
        }
        // How the others go along.
        let along = match (turn, &place) {
            (Turn::To(goal), &Place::Add(frame) | &Place::Move(frame, _)) => {
                let was = old.at(frame);
                match old {
                    _ if goal == was => Turn::Same,
                    Own::Side(..) | Own::Spot(_) => Turn::By(goal - was),
                    Own::Level(_) if was <= FLOOR && !group.is_empty() => {
                        return Err(NO_SHARE.into());
                    }
                    Own::Level(_) => Turn::By(goal / was),
                    // A switch is not one of these controls.
                    Own::Switch(..) => return Err(WRONG.into()),
                }
            }
            _ => turn,
        };
        let mut done = vec![(track, old.turned(&place, turn)?)];
        for (i, own) in group {
            if let Place::Add(frame) = place
                && own.has(frame)
            {
                if along == Turn::Same {
                    apart += 1;
                    continue;
                }
                return Err(THERE_TOO.into());
            }
            done.push((i, own.turned(&place, along)?));
        }
        for (i, own) in done {
            own.put(&mut self.tracks[i], control.into());
        }
        Ok(apart)
    }
    /// Whether this control has a point at exactly this frame.
    pub fn has_point(&self, track: usize, control: Control, frame: u64) -> bool {
        let own = self
            .tracks
            .get(track)
            .and_then(|t| Own::of(t, control.into()));
        own.is_some_and(|own| own.has(frame))
    }
}
/// The points of one control.
enum Own {
    Level(Volume),
    Side(PanSide, Path),
    /// And whether its automation is off.
    Switch(Mutes, bool),
    Spot(Spot),
}
/// A control of a plug-in or of a surround panner, from zero to one.
struct Spot {
    /// The id of a plug-in's control.
    id: String,
    rest: f32,
    switch: bool,
    points: Points,
}
impl Own {
    fn of(track: &Track, curve: CurveOf) -> Option<Self> {
        let send = |n: u8| track.routing.sends.get(usize::from(n));
        let side = |path: Option<Path>, side: PanSide| {
            let path = path.filter(|p| side.of(p.0).is_some())?;
            Some(Self::Side(side, path))
        };
        let control = match curve {
            CurveOf::Mute => {
                return Some(Self::Switch(track.mutes(), track.is_automation_off()));
            }
            CurveOf::SendMute(n) => {
                let send = send(n)?;
                return Some(Self::Switch(send.mutes(), send.is_automation_off()));
            }
            CurveOf::Control(control) => control,
            CurveOf::Plugin(slot, place) => {
                let insert = track.inserts.get(usize::from(slot))?;
                let own = pieces::knob(insert, place)?;
                let points = insert.moves.get(&own.id).cloned().unwrap_or_default();
                // Nobody may know yet where it rests.
                let first = points.first().map(|p| p.gain);
                return Some(Self::Spot(Spot {
                    rest: own.rest.or(first)?,
                    switch: own.scale.steps.is_some(),
                    id: own.id,
                    points,
                }));
            }
            CurveOf::Room(place, axis) => {
                let own = pieces::surround(track, place)?;
                return Some(Self::Spot(Spot {
                    id: String::new(),
                    rest: own.spot(axis),
                    switch: axis == crate::Axis::Object,
                    points: own.line(axis),
                }));
            }
        };
        match control {
            Control::Volume => Some(Self::Level(track.volume())),
            Control::SendLevel(n) => Some(Self::Level(send(n)?.volume())),
            Control::Left => side(track.path(), PanSide::Left),
            Control::Right => side(track.path(), PanSide::Right),
            Control::SendLeft(n) => side(send(n)?.path(), PanSide::Left),
            Control::SendRight(n) => side(send(n)?.path(), PanSide::Right),
        }
    }
    fn turned(&self, place: &Place, turn: Turn) -> Result<Self> {
        Ok(match self {
            Self::Level(own) => Self::Level(turn_volume(own, place, turn)?),
            Self::Side(side, own) => Self::Side(*side, turn_pan(own, *side, place, turn)?),
            Self::Switch(own, off) => Self::Switch(turn_mutes(own, *off, place)?, *off),
            Self::Spot(own) => Self::Spot(Spot {
                id: own.id.clone(),
                points: turn_spots(&own.points, (own.rest, own.switch), place, turn)?,
                ..*own
            }),
        })
    }
    fn at(&self, frame: u64) -> f32 {
        match self {
            Self::Level((own, points)) => level_at((*own, points), frame),
            Self::Side(side, (own, points)) => {
                let pan = pan_at(Some(*own), points, frame);
                pan.and_then(|p| side.of(p)).unwrap_or(0.)
            }
            Self::Switch((on, points), _) => f32::from(u8::from(muted_at((*on, points), frame))),
            Self::Spot(own) if own.points.is_empty() => own.rest,
            Self::Spot(own) => level_at((1., &own.points), frame),
        }
    }
    fn frames(&self) -> Vec<u64> {
        match self {
            Self::Level((_, p)) => p.iter().map(|p| p.frame).collect(),
            Self::Side(_, (_, p)) => p.iter().map(|p| p.frame).collect(),
            Self::Switch((_, p), _) => p.iter().map(|p| p.frame).collect(),
            Self::Spot(own) => own.points.iter().map(|p| p.frame).collect(),
        }
    }
    fn has(&self, frame: u64) -> bool {
        self.frames().binary_search(&frame).is_ok()
    }
    fn has_any(&self, from: u64, to: u64) -> bool {
        let frames = self.frames();
        let next = frames.partition_point(|&f| f < from);
        frames.get(next).is_some_and(|&f| f <= to)
    }
    /// Where the point here can go without meeting another one.
    fn room(&self, frame: u64) -> Option<(u64, u64)> {
        let frames = self.frames();
        Some(room(&frames, frames.binary_search(&frame).ok()?))
    }
    fn put(self, track: &mut Track, curve: CurveOf) {
        if let (Self::Spot(own), CurveOf::Plugin(slot, _)) = (&self, curve) {
            // With that it is enabled too.
            let moves = &mut track.inserts[usize::from(slot)].moves;
            moves.insert(own.id.clone(), own.points.clone());
            return;
        }
        let send = curve.slot().and_then(|n| track.routing.sends.get_mut(n));
        match (self, send) {
            (Self::Level(own), None) => (track.gain, track.gain_points) = own,
            (Self::Level(own), Some(send)) => (send.gain, send.gain_points) = own,
            (Self::Side(_, (pan, points)), None) => {
                (track.pan, track.pan_points) = (Some(pan), points);
            }
            (Self::Side(_, (pan, points)), Some(send)) => {
                (send.pan, send.pan_points) = (Some(pan), points);
            }
            (Self::Spot(own), send) => {
                let place = match send {
                    None => track.props.surround.as_deref_mut(),
                    Some(send) => send.surround.as_deref_mut(),
                };
                if let (Some(place), CurveOf::Room(_, axis)) = (place, curve) {
                    place.set_line(axis, own.points);
                }
            }
            (Self::Switch(own, _), None) => (track.mute, track.mute_points) = own,
            (Self::Switch(own, _), Some(send)) => (send.mute, send.mute_points) = own,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(own: f32, all: &[(u64, f32, bool)]) -> Volume {
        let point = |&(frame, gain, step)| GainPoint { frame, gain, step };
        (own, all.iter().map(point).collect())
    }
    fn at(v: &Volume, frame: u64) -> f32 {
        level_at((v.0, &v.1), frame)
    }
    fn frames(v: &Volume) -> Vec<u64> {
        v.1.iter().map(|p| p.frame).collect()
    }
    fn add(frame: u64, at: Option<f32>) -> PointEdit {
        PointEdit::Add { frame, at }
    }
    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-5, "{a} {b}");
    }

    #[test]
    fn a_new_point_leaves_the_curve_as_it_is() -> Result<()> {
        // Held at first, then a ramp, and nothing moves behind it.
        let old = volume(0.5, &[(100, 1., true), (200, 0., false), (300, 2., false)]);
        for frame in [0, 50, 99, 101, 150, 250, 301, 900] {
            let new = edit_volume(&old, &add(frame, None))?;
            assert!(frames(&new).contains(&frame));
            for f in 0..1_000 {
                close(at(&new, f), at(&old, f));
            }
        }
        // Without any points it stands where the fader is.
        let new = edit_volume(&volume(0.5, &[]), &add(70, None))?;
        assert_eq!(
            (frames(&new), at(&new, 0), at(&new, 99)),
            (vec![70], 0.5, 0.5)
        );
        // At a value of its own.
        let new = edit_volume(&old, &add(250, Some(0.25)))?;
        close(at(&new, 250), 0.25);
        close(at(&new, 200), 0.);
        Ok(())
    }
    #[test]
    fn a_moved_point_stays_between_the_ones_beside_it() -> Result<()> {
        let old = volume(1., &[(100, 1., false), (200, 0.5, false), (300, 1., false)]);
        for (to, lands) in [(150, 150), (0, 101), (100, 101), (900, 299), (299, 299)] {
            let new = edit_volume(
                &old,
                &PointEdit::Move {
                    from: 200,
                    to,
                    at: 0.2,
                },
            )?;
            assert_eq!(frames(&new), [100, lands, 300]);
            assert_eq!(
                (at(&new, lands), at(&new, 100), at(&new, 300)),
                (0.2, 1., 1.)
            );
        }
        let far = PointEdit::Move {
            from: 300,
            to: u64::MAX,
            at: 0.,
        };
        assert_eq!(frames(&edit_volume(&old, &far)?), [100, 200, u64::MAX]);
        let gone = PointEdit::Move {
            from: 201,
            to: 5,
            at: 1.,
        };
        assert_eq!(edit_volume(&old, &gone).unwrap_err().to_string(), GONE);
        for at in [f32::NAN, f32::INFINITY, -0.1, 4.1] {
            assert!(
                edit_volume(
                    &old,
                    &PointEdit::Move {
                        from: 200,
                        to: 200,
                        at
                    }
                )
                .is_err()
            );
            assert!(edit_volume(&old, &add(5, Some(at))).is_err());
        }
        Ok(())
    }
    #[test]
    fn a_level_above_what_points_can_do_moves_the_fader() -> Result<()> {
        let old = volume(0.1, &[(100, 1., false), (200, 2., false)]);
        let new = edit_volume(
            &old,
            &PointEdit::Move {
                from: 200,
                to: 200,
                at: 4.,
            },
        )?;
        assert!(new.1.iter().all(|p| p.gain <= MAX_GAIN));
        close(at(&new, 200), 4.);
        close(at(&new, 100), 0.1);
        // One that is this loud already can go to another place.
        let old = volume(4., &[(10, 4., false), (90, 1., false)]);
        let new = edit_volume(
            &old,
            &PointEdit::Move {
                from: 10,
                to: 20,
                at: 16.,
            },
        )?;
        assert_eq!(new, volume(4., &[(20, 4., false), (90, 1., false)]));
        Ok(())
    }
    #[test]
    fn a_curve_below_a_fader_that_is_down_is_kept() -> Result<()> {
        let old = volume(0., &[(100, 0.5, false), (300, 2., false)]);
        let new = edit_volume(&old, &add(200, None))?;
        assert_eq!((new.0, frames(&new)), (0., vec![100, 200, 300]));
        // As it is heard once the fader is up.
        for f in 0..400 {
            close(at(&(1., new.1.clone()), f), at(&(1., old.1.clone()), f));
        }
        let moved = |from, to, at| PointEdit::Move { from, to, at };
        let new = edit_volume(&old, &moved(100, 150, 0.))?;
        assert_eq!(new, volume(0., &[(150, 0.5, false), (300, 2., false)]));
        let trim = |by, anchors| PointEdit::Trim {
            range: 120..200,
            by,
            anchors,
        };
        assert_eq!(edit_volume(&old, &trim(0.5, false))?, old);
        let new = edit_volume(&old, &trim(0.5, true))?;
        for f in 0..400 {
            let by = if (120..200).contains(&f) { 0.5 } else { 1. };
            close(
                at(&(1., new.1.clone()), f),
                at(&(1., old.1.clone()), f) * by,
            );
        }
        // To raise a point would cost the others.
        for edit in [moved(100, 100, 0.5), add(200, Some(0.5))] {
            assert_eq!(edit_volume(&old, &edit).unwrap_err().to_string(), SHUT);
        }
        // With nothing to lose it can.
        let one = edit_volume(&volume(0., &[]), &add(50, None))?;
        assert_eq!((one.0, frames(&one)), (0., vec![50]));
        let new = edit_volume(&one, &moved(50, 60, 0.5))?;
        assert_eq!(new, volume(1., &[(60, 0.5, false)]));
        Ok(())
    }
    #[test]
    fn a_point_is_never_put_over_another_one() {
        let old = volume(1., &[(100, 0.5, false), (300, 2., false)]);
        for at in [None, Some(0.5), Some(1.)] {
            let refused = edit_volume(&old, &add(300, at)).unwrap_err();
            assert_eq!(refused.to_string(), THERE);
        }
    }
    #[test]
    fn the_last_point_leaves_the_control_where_it_was() -> Result<()> {
        let old = volume(0.5, &[(100, 0.5, false), (200, 1., false)]);
        let one = edit_volume(&old, &PointEdit::Remove { frame: 200 })?;
        assert_eq!((frames(&one), at(&one, 999)), (vec![100], 0.25));
        let none = edit_volume(&one, &PointEdit::Remove { frame: 100 })?;
        assert_eq!(none, volume(0.25, &[]));
        assert!(edit_volume(&none, &PointEdit::Remove { frame: 100 }).is_err());
        // Louder than a fader goes, it needs the point.
        let old = volume(4., &[(100, 4., false)]);
        let refused = edit_volume(&old, &PointEdit::Remove { frame: 100 });
        assert_eq!(refused.unwrap_err().to_string(), LOUD);
        let old = volume(2., &[(100, 2., false)]);
        let none = edit_volume(&old, &PointEdit::Remove { frame: 100 })?;
        assert_eq!(none, volume(4., &[]));
        Ok(())
    }
    #[test]
    fn a_trim_changes_its_range_and_nothing_else() -> Result<()> {
        let old = volume(
            1.,
            &[
                (100, 1., false),
                (200, 0., true),
                (300, 0.5, false),
                (400, 1., false),
            ],
        );
        let trim = |range, by, anchors| PointEdit::Trim { range, by, anchors };
        for range in [150..350, 0..250, 100..400, 220..240, 500..600] {
            let new = edit_volume(&old, &trim(range.clone(), 0.5, true))?;
            for f in 0..1_000 {
                let by = if range.contains(&f) { 0.5 } else { 1. };
                close(at(&new, f), at(&old, f) * by);
            }
        }
        // Without them only the points in it move.
        let new = edit_volume(&old, &trim(250..350, 0.5, false))?;
        assert_eq!((frames(&new), at(&new, 300)), (frames(&old), 0.25));
        // It ends at the loudest a control can be.
        let new = edit_volume(&old, &trim(0..1_000, 100., true))?;
        assert_eq!(at(&new, 400), MAX_GAIN);
        for (range, by) in [(5..5, 1.), (5..9, f32::NAN), (5..9, -1.)] {
            assert!(edit_volume(&old, &trim(range, by, true)).is_err());
        }
        Ok(())
    }
    fn nudge(from: u64, to: u64, by: i64) -> PointEdit {
        PointEdit::Nudge { from, to, by }
    }
    #[test]
    fn selected_points_move_with_the_curve_between_them() -> Result<()> {
        let slope = [(100, 0., false), (200, 1., false), (300, 0., false)];
        let old = volume(1., &slope);
        // All of them: nothing has to be added.
        for (from, to, by) in [(100, 300, 50), (0, 900, -100)] {
            let new = edit_volume(&old, &nudge(from, to, by))?;
            assert_eq!(new.1.len(), 3);
            for f in 100..=300_u64 {
                close(at(&new, f.strict_add_signed(by)), at(&old, f));
            }
        }
        // A slope that is cut goes along as far as it is selected.
        for by in [10, -10] {
            let new = edit_volume(&old, &nudge(150, 250, by))?;
            let to = |f: u64| f.strict_add_signed(by);
            assert_eq!(frames(&new), [100, to(150), to(200), to(250), 300]);
            for f in 150..=250 {
                close(at(&new, to(f)), at(&old, f));
            }
            for f in [0, 100, 300, 900] {
                close(at(&new, f), at(&old, f));
            }
        }
        // Where it is level or jumps there is nothing to keep.
        let old = volume(1., &[(100, 1., true), (200, 0.5, true), (300, 0.5, false)]);
        let new = edit_volume(&old, &nudge(150, 250, 10))?;
        assert_eq!(
            new,
            volume(1., &[(100, 1., true), (210, 0.5, true), (300, 0.5, false)])
        );
        Ok(())
    }
    #[test]
    fn a_nudge_never_goes_over_another_point() {
        let old = volume(1., &[(100, 0., false), (200, 1., false), (300, 0., false)]);
        // Onto it, past it, ahead of the session, and with nothing selected.
        for (from, to, by) in [
            (200, 200, 100),
            (200, 200, 150),
            (200, 200, -100),
            (100, 300, -101),
            (100, 300, i64::MIN),
            (210, 290, 5),
            (250, 210, 5),
        ] {
            let new = edit_volume(&old, &nudge(from, to, by));
            assert!(new.is_err(), "{from} {to} {by}");
        }
    }
    #[test]
    fn a_long_pan_is_nudged_at_once() -> Result<()> {
        let own = Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        };
        // The right side goes up and down now and then, the left one all along.
        let count = 200_000;
        let turn = |n: u64| {
            if (n / 1_000).is_multiple_of(2) {
                0.5
            } else {
                0.25
            }
        };
        let point = |n: u64| PanPoint {
            frame: 10 + n * 4,
            left: -((n % 10) as f32) / 10.,
            right: Some(turn(n)),
            step: false,
        };
        let old: Path = (own, (0..count).map(point).collect());
        let since = std::time::Instant::now();
        let new = edit_pan(&old, PanSide::Left, &nudge(0, u64::MAX, 1))?;
        assert!(since.elapsed().as_secs() < 20, "{:?}", since.elapsed());
        let side = |p: &Path, side: PanSide, f| side.of(pan_at(Some(p.0), &p.1, f).unwrap());
        for f in (0..count * 4).step_by(997) {
            let two = [&old, &new].map(|p| side(p, PanSide::Right, f).unwrap());
            close(two[0], two[1]);
            let two = [(&old, f), (&new, f + 1)].map(|(p, f)| side(p, PanSide::Left, f).unwrap());
            close(two[0], two[1]);
        }
        Ok(())
    }
    #[test]
    fn a_nudged_side_of_a_pan_leaves_the_other_alone() -> Result<()> {
        let own = Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        };
        let (left, right) = (PanSide::Left, PanSide::Right);
        let side =
            |p: &Path, side: PanSide, f| side.of(pan_at(Some(p.0), &p.1, f).unwrap()).unwrap();
        let mut path = (own, Default::default());
        for (frame, to) in [(100, -1.), (200, 0.)] {
            path = edit_pan(&path, left, &add(frame, Some(to)))?;
        }
        let new = edit_pan(&path, left, &nudge(100, 200, 40))?;
        assert_eq!(
            new.1.iter().map(|p| p.frame).collect::<Vec<_>>(),
            [140, 240]
        );
        // One that the other side needs stays there for it.
        path = edit_pan(&path, right, &add(150, Some(0.2)))?;
        path = edit_pan(&path, right, &add(180, Some(0.8)))?;
        let new = edit_pan(&path, left, &nudge(100, 200, 40))?;
        for f in 0..400 {
            close(side(&new, right, f), side(&path, right, f));
            close(side(&new, left, f + 40), side(&path, left, f));
        }
        Ok(())
    }
    #[test]
    fn the_only_point_of_a_pan_leaves_nothing_behind() -> Result<()> {
        let own = Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        };
        let moved = |from, to, at| PointEdit::Move { from, to, at };
        for (side, rest) in [
            (PanSide::Left, PanSide::Right),
            (PanSide::Right, PanSide::Left),
        ] {
            // Added and dragged on, then dragged back past where it began.
            let mut path = edit_pan(&(own, Default::default()), side, &add(100, None))?;
            for (from, to, at) in [(100, 200, 0.5), (200, 50, 0.25), (50, 50, 0.)] {
                path = edit_pan(&path, side, &moved(from, to, at))?;
                let all = path.1.iter().map(|p| p.frame).collect::<Vec<_>>();
                assert_eq!(all, [to]);
                for f in [0, 50, 100, 200, 900] {
                    let now = pan_at(Some(path.0), &path.1, f).ok_or(GONE)?;
                    assert_eq!((side.of(now), rest.of(now)), (Some(at), rest.of(own)));
                }
            }
        }
        Ok(())
    }
    #[test]
    fn one_side_of_a_pan_moves_and_the_other_stays() -> Result<()> {
        let own = Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        };
        let side =
            |p: &Path, side: PanSide, f| side.of(pan_at(Some(p.0), &p.1, f).unwrap()).unwrap();
        let (left, right) = (PanSide::Left, PanSide::Right);
        let mut path = (own, Default::default());
        for (frame, at) in [(100, -1.), (200, 0.), (300, 0.5)] {
            path = edit_pan(&path, left, &add(frame, Some(at)))?;
        }
        assert_eq!(
            path.1.iter().map(|p| p.frame).collect::<Vec<_>>(),
            [100, 200, 300]
        );
        // No point stays behind where it was.
        path = edit_pan(
            &path,
            left,
            &PointEdit::Move {
                from: 200,
                to: 250,
                at: 0.2,
            },
        )?;
        assert_eq!(
            path.1.iter().map(|p| p.frame).collect::<Vec<_>>(),
            [100, 250, 300]
        );
        assert!((0..400).all(|f| side(&path, right, f) == 1.));
        // The other side needs its own one, and keeps it.
        path = edit_pan(
            &path,
            right,
            &PointEdit::Move {
                from: 250,
                to: 250,
                at: 0.,
            },
        )?;
        let before = path.clone();
        path = edit_pan(
            &path,
            left,
            &PointEdit::Move {
                from: 250,
                to: 150,
                at: -0.5,
            },
        )?;
        for f in 0..400 {
            close(side(&path, right, f), side(&before, right, f));
        }
        assert_eq!(side(&path, left, 150), -0.5);
        let trim = PointEdit::Trim {
            range: 100..300,
            by: 5.,
            anchors: true,
        };
        let new = edit_pan(&path, left, &trim)?;
        assert_eq!(
            (side(&new, left, 200), side(&new, left, 300)),
            (1., side(&path, left, 300))
        );
        assert!(edit_pan(&path, left, &add(5, Some(1.5))).is_err());
        // Down to none of them.
        let one = edit_pan(&(own, Default::default()), right, &add(70, Some(0.25)))?;
        let none = edit_pan(&one, right, &PointEdit::Remove { frame: 70 })?;
        assert_eq!(
            none,
            (
                Pan {
                    right: Some(0.25),
                    ..own
                },
                Default::default()
            )
        );
        // One new point after another makes a ramp, and the other side stays.
        for begin in [None, Some(right)] {
            let mut path = (own, Default::default());
            if let Some(side) = begin {
                // Also when a side has just lost its last point.
                path = edit_pan(&path, side, &add(70, Some(0.25)))?;
                path = edit_pan(&path, left, &PointEdit::Remove { frame: 70 })?;
            }
            let stays = |p: &Path, f| side(p, right, f);
            let before = path.clone();
            path = edit_pan(&path, left, &add(100, Some(-1.)))?;
            path = edit_pan(&path, left, &add(300, Some(1.)))?;
            close(side(&path, left, 200), 0.);
            assert!((0..400).all(|f| stays(&path, f) == stays(&before, f)));
        }
        // A mono strip has one side.
        let mono = (Pan { right: None, ..own }, Default::default());
        assert!(edit_pan(&mono, right, &add(5, None)).is_err());
        assert_eq!(edit_pan(&mono, left, &add(5, None))?.1.len(), 1);
        Ok(())
    }
}
