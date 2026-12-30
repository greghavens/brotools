//! Puts drawn volume and pan moves back into the lanes of the original mixer.
//! Points outside the part that changed keep their own record.
use super::{
    Clock, Position,
    desk::{frame, level},
    mixer::Lane,
    tree::Node,
};
use brotools_engine::{GainPoint, MutePoint, PanPoint, Result, Session, Track};
use std::collections::{BTreeMap, BTreeSet};

const LOWEST: i32 = -1440;
const HIGHEST: i32 = 120;
/// Musical positions count from here.
const ORIGIN: u64 = 1_000_000_000_000;
/// Decibels a straight move in level may span before it is cut up, because the
/// original draws its moves straight in decibels.
const PIECE: f64 = 1.;
/// Below this level, in decibels, a move to silence is a single step.
const FLOOR: f64 = -80.;

/// A move of one control in frames, straight between its points.
type Line = Vec<(u64, i32)>;

fn tenths(gain: f32) -> Option<i32> {
    if gain <= 0. {
        return (gain == 0.).then_some(LOWEST);
    }
    let at = (200. * f64::from(gain).log10()).round();
    // Anything softer than the last step is silent to the original as well.
    (gain <= level(HIGHEST)).then_some((at as i32).max(LOWEST))
}

/// An edit that the lane cannot hold.
#[derive(Debug)]
pub(super) struct Refused;
/// The new points of a lane, or None if it can stay.
type Drawn = std::result::Result<Option<Vec<(Position, i32)>>, Refused>;

/// A stretch that changed, between two points that did not. Without one, it
/// goes on to that end.
struct Change<'a, T> {
    first: Option<u64>,
    last: Option<u64>,
    /// The new points, with both of those.
    now: &'a [T],
}
fn changes<'a, T: PartialEq>(old: &[T], now: &'a [T], at: fn(&T) -> u64) -> Vec<Change<'a, T>> {
    let mut out = Vec::new();
    let mut add = |from: Option<usize>, to: Option<usize>| {
        out.push(Change {
            first: from.map(|n| at(&now[n])),
            last: to.map(|n| at(&now[n])),
            now: &now[from.unwrap_or(0)..to.map_or(now.len(), |n| n + 1)],
        });
    };
    let (mut i, mut kept, mut changed) = (0, None, false);
    for (j, point) in now.iter().enumerate() {
        while old.get(i).is_some_and(|p| at(p) < at(point)) {
            (i, changed) = (i + 1, true);
        }
        if old.get(i) == Some(point) {
            if changed {
                add(kept, Some(j));
            }
            (i, kept, changed) = (i + 1, Some(j), false);
        } else {
            changed = true;
        }
    }
    if changed || i < old.len() {
        add(kept, None);
    }
    out
}
fn place(lane: &Lane, clock: &Clock, frame: u64) -> Option<Position> {
    match lane.musical {
        true => clock.tick(frame).map(Position::Ticks),
        false => Some(Position::Samples(frame)),
    }
}
/// Where a control that rests has its only point.
fn start(lane: &Lane, clock: &Clock) -> Option<Position> {
    let first = lane.points.first().map(|p| p.0);
    first.or_else(|| place(lane, clock, 0))
}

/// Draws the stretches that changed between what stays of the lane.
fn splice<T: PartialEq>(
    lane: &Lane,
    clock: &Clock,
    (before, now): (&[T], &[T]),
    at: fn(&T) -> u64,
    draw: impl Fn(&[T]) -> Option<Line>,
) -> Option<Vec<(Position, i32)>> {
    let mut own = Vec::with_capacity(lane.points.len());
    for &(position, value) in &lane.points {
        own.push((frame(position, clock).ok()?, position, value));
    }
    let on =
        |edge: Option<u64>| edge.is_some_and(|e| own.binary_search_by_key(&e, |k| k.0).is_ok());
    let mut out = Vec::new();
    let mut next = 0;
    for Change { first, last, now } in changes(before, now, at) {
        if let Some(first) = first {
            let end = own.partition_point(|k| k.0 <= first);
            out.extend(own[next..end.max(next)].iter().map(|k| (k.1, k.2)));
        }
        // The edges have records of their own if the lane has a point there.
        let mut drawn = draw(now)?;
        if on(last) {
            drawn.pop();
        }
        let ahead = usize::from(on(first)).min(drawn.len());
        for &(frame, value) in &drawn[ahead..] {
            out.push((place(lane, clock, frame)?, value));
        }
        // Several points on the last edge are a jump, and only its end stays.
        next = last.map_or(own.len(), |l| {
            own.partition_point(|k| k.0 <= l) - usize::from(on(last))
        });
    }
    out.extend(own[next..].iter().map(|k| (k.1, k.2)));
    let order = |p: &(Position, i32)| match p.0 {
        Position::Samples(n) => i128::from(n),
        Position::Ticks(n) => i128::from(n),
    };
    // Close points can swap places when they turn musical.
    (!out.is_empty() && out.is_sorted_by_key(order)).then_some(out)
}

/// A volume curve as straight moves in decibels.
fn volumes(points: &[GainPoint], gain: f32) -> Option<Line> {
    let mut out = Line::new();
    for (n, p) in points.iter().enumerate() {
        let here = p.gain * gain;
        out.push((p.frame, tenths(here)?));
        let Some(next) = points.get(n + 1) else {
            break;
        };
        if p.step {
            if next.frame - p.frame > 0 {
                out.push((next.frame, tenths(here)?));
            }
            continue;
        }
        let ends = [here, next.gain * gain].map(f64::from);
        let slope = (ends[1] - ends[0]) / (next.frame - p.frame) as f64;
        let floor = 10f64.powf(FLOOR / 20.);
        let step = 10f64.powf(PIECE / 20.);
        let mut at = p.frame;
        loop {
            let level = ends[0] + slope * (at - p.frame) as f64;
            let goal = match slope {
                s if s > 0. => (level * step).max(floor),
                s if s < 0. && level > floor => level / step,
                _ => break,
            };
            // The last sample that is within reach, or the very next one.
            let ahead = ((goal - level) / slope).min(next.frame as f64) as u64;
            at = at.saturating_add(ahead.max(1));
            if at >= next.frame {
                break;
            }
            let level = ends[0] + slope * (at - p.frame) as f64;
            out.push((at, tenths(level.max(0.) as f32)?));
        }
    }
    Some(out)
}
/// All levels moved by the same amount. A ramp to or from silence keeps its
/// slope, so it gets to the bottom sooner or stops short of it. None if a level is
/// beyond the faders, where nothing tells what it means.
fn shifted(lane: &Lane, clock: &Clock, by: i32) -> Option<Vec<(Position, i32)>> {
    if lane
        .points
        .iter()
        .any(|p| !(LOWEST..=HIGHEST).contains(&p.1))
    {
        return None;
    }
    let mut out = Vec::with_capacity(lane.points.len());
    let mut last = None;
    for &(at, v) in &lane.points {
        let to = match v {
            LOWEST => LOWEST,
            v if v.saturating_add(by) > HIGHEST => return None,
            v => v.saturating_add(by).max(LOWEST),
        };
        let from: Option<(Position, i32)> = last.replace((at, v));
        let Some((before, u)) = from.filter(|f| (f.1 == LOWEST) != (v == LOWEST)) else {
            out.push((at, to));
            continue;
        };
        let falls = v == LOWEST;
        let silent = if falls {
            (at, LOWEST)
        } else {
            (before, LOWEST)
        };
        let [a, b] = [frame(before, clock).ok()?, frame(at, clock).ok()?];
        if a == b {
            out.push((at, to));
        } else if by > 0 {
            // The ramp ends above silence and drops there, or starts so.
            let short = (silent.0, LOWEST + by);
            out.extend(if falls {
                [short, silent]
            } else {
                [short, (at, to)]
            });
        } else {
            // It crosses the bottom somewhere on the way.
            let part = f64::from(LOWEST - by - u) / f64::from(v - u);
            let place = a + ((b - a) as f64 * part.clamp(0., 1.)).round() as u64;
            let place = match at {
                Position::Ticks(_) => Position::Ticks(clock.tick(place)?),
                Position::Samples(_) => Position::Samples(place),
            };
            out.extend([(place, LOWEST), (at, to)]);
        }
    }
    Some(out)
}
/// The lane of a volume that changed.
pub(super) fn volume(lane: &Lane, clock: &Clock, before: &Track, now: &Track) -> Drawn {
    let heard = now.gain_points.iter().any(|p| p.gain > 0.);
    // The lane holds fader and curve in one. A closed fader would wipe out
    // the curve below it.
    if !lane.present || now.gain == 0. && heard {
        return Err(Refused);
    }
    let same = before.gain == now.gain;
    let points = if now.gain_points.is_empty() {
        let start = start(lane, clock);
        start.and_then(|at| Some(vec![(at, tenths(now.gain)?)]))
    } else if !same && before.gain_points == now.gain_points && before.gain > 0. {
        if now.gain == 0. {
            // No shift leads to silence. The curve can be silent over a lane that moves,
            // since a jump may hide a level.
            return Err(Refused);
        }
        // A fader on top of drawn moves shifts all of them.
        let by = 200. * (f64::from(now.gain) / f64::from(before.gain)).log10();
        shifted(lane, clock, by.round() as i32)
    } else {
        // With another fader, nothing of the lane needs to stay.
        let old = if same { &*before.gain_points } else { &[] };
        let draw = |points: &[GainPoint]| volumes(points, now.gain);
        splice(lane, clock, (old, &now.gain_points), |p| p.frame, draw)
    };
    points.map(Some).ok_or(Refused)
}

/// When a track is muted: at the start, and every change if there is one. Points that
/// change nothing are left out, and the button does not count while others do.
pub(super) fn switches(track: &Track) -> (bool, Vec<MutePoint>) {
    let mut points = track.mute_points.to_vec();
    points.dedup_by_key(|p| p.mute);
    match points[..] {
        [] => (track.mute, points),
        [one] => (one.mute, vec![]),
        [first, ..] => (first.mute, points),
    }
}
/// How the importer showed a volume with a mute that moves before it kept them apart:
/// as one curve on top of a gain of one.
fn folded(gain: f32, points: &[GainPoint], mutes: &[MutePoint]) -> Vec<GainPoint> {
    let point = |frame, gain, step| GainPoint { frame, gain, step };
    let value = |at: u64| {
        let after = points.partition_point(|p| p.frame <= at);
        match (after.checked_sub(1).map(|n| points[n]), points.get(after)) {
            (Some(a), Some(b)) => {
                let part = (at - a.frame) as f32 / (b.frame - a.frame) as f32;
                a.gain + (b.gain - a.gain) * part
            }
            (Some(a), None) => a.gain,
            (None, Some(b)) => b.gain,
            (None, None) => gain,
        }
    };
    let mut out = Vec::new();
    for (n, p) in mutes.iter().enumerate() {
        let from = if n == 0 { 0 } else { p.frame };
        let until = mutes.get(n + 1).map_or(u64::MAX, |p| p.frame);
        if p.mute {
            out.push(point(from, 0., true));
            continue;
        }
        out.push(point(from, value(from), false));
        let inside = points
            .iter()
            .skip(points.partition_point(|p| p.frame <= from));
        out.extend(inside.take_while(|p| p.frame < until).copied());
        if until != u64::MAX && out.last().is_some_and(|p| p.frame < until - 1) {
            out.push(point(until - 1, value(until - 1), false));
        }
    }
    out
}
type Level<'a> = (f32, &'a [GainPoint], bool, &'a [MutePoint]);
/// The fader of `now` without that, if it still has all of the curve that a control
/// of the document was shown with.
fn unfolded((gain, points, mute, mutes): Level, now: Level) -> Option<f32> {
    let still = [MutePoint { frame: 0, mute }];
    let mutes = if mutes.is_empty() { &still } else { mutes };
    if now.1.is_empty() || !now.3.is_empty() {
        return None;
    }
    let old = folded(gain, points, mutes);
    let same = |(a, b): (&GainPoint, &GainPoint)| {
        (a.frame, a.step) == (b.frame, b.step) && (a.gain - b.gain).abs() <= 1e-6
    };
    (old.len() == now.1.len() && old.iter().zip(now.1).all(same)).then_some(now.0 * gain)
}
/// Whether a volume still has a mute of the document in it, in a session of an earlier
/// version whose curve was changed since. Which part was which cannot be told.
pub(super) fn is_mixed(before: &Track, now: &Track) -> bool {
    let starts = before.mute_points.iter().filter(|p| p.mute);
    let starts = starts.map(|p| p.frame).chain([0]).collect::<BTreeSet<_>>();
    let shut = |p: &GainPoint| p.step && p.gain == 0. && starts.contains(&p.frame);
    !before.mute_points.is_empty() && now.mute_points.is_empty() && now.gain_points.iter().any(shut)
}
/// Takes the mutes of a session of an earlier version, such as an autosave, out of
/// its volumes again.
pub(super) fn part_mutes(now: &mut Session, before: &Session) {
    let known = before.tracks.iter().filter_map(|t| Some((t.origin?, t)));
    let known = known.collect::<BTreeMap<_, _>>();
    for t in &mut now.tracks {
        let Some(old) = t.origin.and_then(|o| known.get(&o)) else {
            continue;
        };
        let was = (old.gain, &*old.gain_points, old.mute, &*old.mute_points);
        if let Some(gain) = unfolded(was, (t.gain, &t.gain_points, t.mute, &t.mute_points)) {
            (t.gain, t.gain_points) = (gain, old.gain_points.clone());
            // The button was open while a mute moved, so the user has muted it all.
            if !t.mute {
                (t.mute, t.mute_points) = (old.mute, old.mute_points.clone());
            }
        }
        let mut seen = BTreeMap::<String, usize>::new();
        for s in &mut t.routing.sends {
            let nth = seen.entry(s.bus.clone()).or_default();
            let mut same = old.routing.sends.iter().filter(|o| o.bus == s.bus);
            let old = same.nth(std::mem::replace(nth, *nth + 1));
            let Some(old) = old else { continue };
            let was = (old.gain, &*old.gain_points, old.mute, &*old.mute_points);
            if let Some(gain) = unfolded(was, (s.gain, &s.gain_points, s.mute, &s.mute_points)) {
                (s.gain, s.gain_points) = (gain, old.gain_points.clone());
                if !s.mute {
                    (s.mute, s.mute_points) = (old.mute, old.mute_points.clone());
                }
            }
        }
    }
}
/// The lane of the mute, for these `switches`.
pub(super) fn mute(
    lane: &Lane,
    clock: &Clock,
    before: &[MutePoint],
    (first, now): (bool, &[MutePoint]),
) -> Drawn {
    if !lane.present {
        return Err(Refused);
    }
    let points = if now.is_empty() {
        start(lane, clock).map(|at| vec![(at, i32::from(first))])
    } else {
        let value = |p: &MutePoint| (p.frame, i32::from(p.mute));
        let draw = |points: &[MutePoint]| Some(points.iter().map(value).collect());
        splice(lane, clock, (before, now), |p| p.frame, draw)
    };
    points.map(Some).ok_or(Refused)
}

/// The moves of one side of a panner.
type Side = Vec<(u64, f32, bool)>;
fn side(track: &Track, right: bool) -> Option<Side> {
    let of = |p: &PanPoint| {
        let at = if right { p.right? } else { p.left };
        (at.abs() <= 1.).then_some((p.frame, at, p.step))
    };
    if track.pan_points.is_empty() {
        let pan = track.pan?;
        let at = if right { pan.right? } else { pan.left };
        return (at.abs() <= 1.).then(|| vec![(0, at, false)]);
    }
    track.pan_points.iter().map(of).collect()
}
fn side_at(points: &Side, at: u64) -> f32 {
    let after = points.partition_point(|p| p.0 <= at);
    match (after.checked_sub(1).map(|n| points[n]), points.get(after)) {
        (Some((a, x, false)), Some(&(b, y, _))) => {
            (f64::from(x) + f64::from(y - x) * ((at - a) as f64 / (b - a) as f64)) as f32
        }
        (Some((_, x, _)), _) | (None, Some(&(_, x, _))) => x,
        (None, None) => 0.,
    }
}
/// The lane of one side of the panner. Our points hold both sides, so a side
/// can have new points and still not move.
pub(super) fn pan(lane: &Lane, clock: &Clock, before: &Track, now: &Track, right: bool) -> Drawn {
    let new = side(now, right).ok_or(Refused)?;
    let old = side(before, right).unwrap_or_default();
    let same = |at| (side_at(&old, at) - side_at(&new, at)).abs() <= 1e-4;
    if !old.is_empty() && edges(old.iter().chain(&new).map(|p| p.0)).all(same) {
        return Ok(None);
    }
    if !lane.present {
        return Err(Refused);
    }
    let spot = |at: f32| (at * 100.).round() as i32;
    let points = if now.pan_points.is_empty() {
        start(lane, clock).map(|at| vec![(at, spot(new[0].1))])
    } else {
        // A side at rest has nothing to keep.
        let old = if before.pan_points.is_empty() {
            &[]
        } else {
            &*old
        };
        let draw = |points: &[(u64, f32, bool)]| {
            let mut out = Line::new();
            for (n, &(frame, at, step)) in points.iter().enumerate() {
                out.push((frame, spot(at)));
                if let Some(next) = points.get(n + 1).filter(|_| step) {
                    out.push((next.0, spot(at)));
                }
            }
            Some(out)
        };
        splice(lane, clock, (old, &new), |p| p.0, draw)
    };
    points.map(Some).ok_or(Refused)
}

/// Writes points into a lane that has an own size, timebase and value width.
pub(super) fn write(lane: &mut Node, points: &[(Position, i32)]) -> Result<()> {
    let wrong = || "an automation lane has an unknown layout";
    let body = lane.flat()?;
    let head = body.get(..18).ok_or_else(wrong)?;
    let musical = head[8..10] == [1, 0];
    let width = usize::from(u16::from_le_bytes([head[14], head[15]]));
    if !matches!(width, 2 | 4) {
        return Err(wrong().into());
    }
    let mut raw = Vec::with_capacity(points.len());
    for &(at, value) in points {
        let at = match at {
            Position::Samples(n) if !musical => n,
            Position::Ticks(n) if musical => ORIGIN.checked_add_signed(n).ok_or_else(wrong)?,
            _ => return Err(wrong().into()),
        };
        if raw.last().is_some_and(|&(last, _)| at < last) {
            return Err("automation points are out of order".into());
        }
        raw.push((at, value));
    }
    // Points follow the first one of their run while they stay within reach.
    let mut runs = Vec::<&[(u64, i32)]>::new();
    let mut left = raw.as_slice();
    while let Some(first) = left.first() {
        let near = |p: &(u64, i32)| u32::try_from(p.0 - first.0).is_ok();
        let long = left
            .iter()
            .take(usize::from(u16::MAX))
            .take_while(|p| near(p));
        let (run, rest) = left.split_at(long.count());
        runs.push(run);
        left = rest;
    }
    let mut out = head[..10].to_vec();
    out.extend(u32::try_from(raw.len())?.to_le_bytes());
    out.extend((width as u16).to_le_bytes());
    let more = |run: Option<&&[(u64, i32)]>| run.map_or(0, |r| r.len() as u16 - 1).to_le_bytes();
    out.extend(more(runs.first()));
    for (n, run) in runs.iter().enumerate() {
        let base = run[0].0;
        for (place, &(at, value)) in run.iter().enumerate() {
            match place {
                0 => out.extend(base.to_le_bytes()),
                _ => out.extend(((at - base) as u32).to_le_bytes()),
            }
            out.extend(&value.to_le_bytes()[..width]);
        }
        out.extend(more(runs.get(n + 1)));
    }
    // The size leaves out itself, what is ahead of it and the timebase.
    let size = u32::try_from(out.len() - 10)?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    *body = out;
    Ok(())
}

/// Whether two volume curves sound alike. The original is coarser than ours.
pub(super) fn alike(a: &Track, b: &Track) -> bool {
    let near = |x: f32, y: f32| (x - y).abs() <= 0.012 * x.max(y) + 1.5e-4;
    let (p, q) = (&*a.gain_points, &*b.gain_points);
    if p.is_empty() || q.is_empty() {
        // One of them rests, so the other one has to rest there too.
        let (line, still) = if p.is_empty() { (b, a) } else { (a, b) };
        let mut all = line.gain_points.iter();
        return all.all(|p| near(p.gain * line.gain, still.gain));
    }
    let value = |t: &Track, at: u64| at_frame(&t.gain_points, at) * t.gain;
    edges(p.iter().chain(q).map(|p| p.frame)).all(|at| near(value(a, at), value(b, at)))
}
fn at_frame(points: &[GainPoint], at: u64) -> f32 {
    let after = points.partition_point(|p| p.frame <= at);
    match (after.checked_sub(1).map(|n| points[n]), points.get(after)) {
        (Some(a), Some(b)) if !a.step => {
            let part = (at - a.frame) as f64 / (b.frame - a.frame) as f64;
            (f64::from(a.gain) + f64::from(b.gain - a.gain) * part) as f32
        }
        (Some(a), _) => a.gain,
        (None, Some(b)) => b.gain,
        (None, None) => 1.,
    }
}
/// Every point, the samples around it and the middle of what lies between.
fn edges(frames: impl Iterator<Item = u64>) -> impl Iterator<Item = u64> {
    let mut all = frames.collect::<Vec<_>>();
    all.sort_unstable();
    all.dedup();
    let middles = all.windows(2).map(|w| w[0].midpoint(w[1]));
    let middles = middles.collect::<Vec<_>>();
    let around = all
        .into_iter()
        .flat_map(|f| [f.saturating_sub(1), f, f.saturating_add(1)]);
    around.chain(middles)
}
/// The same for the moves of a panner.
pub(super) fn alike_pans(a: &Track, b: &Track) -> bool {
    let near = |x: f32, y: f32| (x - y).abs() <= 0.0101;
    let value = |t: &Track, at: u64| -> [f32; 2] {
        let points = &t.pan_points;
        let both = |p: &PanPoint| [p.left, p.right.unwrap_or(0.)];
        let after = points.partition_point(|p| p.frame <= at);
        match (after.checked_sub(1).map(|n| points[n]), points.get(after)) {
            (Some(x), Some(y)) if !x.step => {
                let part = (at - x.frame) as f64 / (y.frame - x.frame) as f64;
                let (x, y) = (both(&x), both(y));
                [0, 1].map(|n| (f64::from(x[n]) + f64::from(y[n] - x[n]) * part) as f32)
            }
            (Some(x), _) => both(&x),
            (None, Some(y)) => both(y),
            (None, None) => t.pan.map_or([0.; 2], |p| [p.left, p.right.unwrap_or(0.)]),
        }
    };
    let sides = |t: &Track| t.pan.map(|p| p.right.is_some());
    let mut all = edges(a.pan_points.iter().chain(&*b.pan_points).map(|p| p.frame));
    sides(a) == sides(b)
        && all.all(|at| {
            let (x, y) = (value(a, at), value(b, at));
            near(x[0], y[0]) && near(x[1], y[1])
        })
}
