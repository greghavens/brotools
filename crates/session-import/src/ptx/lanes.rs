//! Puts drawn volume and pan moves back into the lanes of the original mixer.
//! Points outside the part that changed keep their own record.
use super::{
    Clock, Position,
    desk::{frame, level},
    mixer::Lane,
    tree::Node,
};
use brotools_engine::{GainPoint, Pan, PanPoint, Result, Track};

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

/// How many points at either end two lanes share.
fn shared<T: PartialEq>(a: &[T], b: &[T]) -> (usize, usize) {
    let head = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let rest = a.len().min(b.len()) - head;
    let ends = a.iter().rev().zip(b.iter().rev()).take(rest);
    (head, ends.take_while(|(a, b)| a == b).count())
}

/// The changed part of a lane drawn from `now`, between what stays of `old`.
/// `draw` turns the points of a part into a line of its own.
fn splice<T: PartialEq + Clone>(
    old: &Lane,
    clock: &Clock,
    (before, now): (&[T], &[T]),
    at: fn(&T) -> u64,
    draw: impl Fn(&[T]) -> Option<Line>,
) -> Option<Vec<(Position, i32)>> {
    let musical = matches!(old.points.first(), Some((Position::Ticks(_), _)));
    let place = |frame: u64| match musical {
        true => clock.tick(frame).map(Position::Ticks),
        false => Some(Position::Samples(frame)),
    };
    let (head, tail) = shared(before, now);
    // The last shared point is where the change begins, and the first one
    // behind it is where it ends.
    let from = head.saturating_sub(1);
    let to = (now.len() - tail + 1).min(now.len());
    let first = head.checked_sub(1).map(|n| at(&now[n]));
    let last = (tail > 0).then(|| at(&now[now.len() - tail]));
    let mut kept = Vec::with_capacity(old.points.len());
    for &(position, value) in &old.points {
        kept.push((frame(position, clock).ok()?, position, value));
    }
    let mut out = Vec::new();
    for &(frame, position, value) in &kept {
        if first.is_some_and(|f| frame <= f) {
            out.push((position, value));
        }
    }
    let on = |edge: Option<u64>| edge.is_some_and(|e| kept.iter().any(|k| k.0 == e));
    // The edges have records of their own if the lane has a point there.
    let mut drawn = draw(&now[from..to])?;
    if on(last) {
        drawn.pop();
    }
    let ahead = usize::from(on(first)).min(drawn.len());
    for &(frame, value) in &drawn[ahead..] {
        out.push((place(frame)?, value));
    }
    // Several points on the last edge are a jump, and only its end is shared.
    let rest = last.map_or(kept.len(), |l| {
        let behind = kept.partition_point(|k| k.0 <= l);
        behind - usize::from(on(last))
    });
    out.extend(kept[rest..].iter().map(|k| (k.1, k.2)));
    (!out.is_empty()).then_some(out)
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
        let db = ends.map(|x| (20. * x.log10()).max(FLOOR));
        let span = next.frame - p.frame;
        let pieces = ((db[1] - db[0]).abs() / PIECE).ceil() as u64;
        for piece in 1..pieces.min(span) {
            // Even steps in decibels, placed where the level reaches them.
            let part = piece as f64 / pieces.min(span) as f64;
            let gain = 10f64.powf((db[0] + (db[1] - db[0]) * part) / 20.);
            let along = (gain - ends[0]) / (ends[1] - ends[0]);
            let ahead = (along * span as f64).round() as u64;
            // Rounded to a sample, the level is the one at that sample.
            let gain = ends[0] + (ends[1] - ends[0]) * (ahead as f64 / span as f64);
            let place = p.frame + ahead;
            if ahead > 0 && ahead < span && out.last().is_some_and(|l| l.0 < place) {
                out.push((place, tenths(gain as f32)?));
            }
        }
    }
    Some(out)
}
/// All levels moved by the same amount. A ramp to or from silence keeps its
/// slope, so it gets to the bottom sooner or stops short of it.
fn shifted(lane: &Lane, clock: &Clock, by: i32) -> Option<Vec<(Position, i32)>> {
    let mut out = Vec::with_capacity(lane.points.len());
    let mut last = None;
    for &(at, v) in &lane.points {
        let to = match v {
            LOWEST => LOWEST,
            v if v + by > HIGHEST => return None,
            v => (v + by).max(LOWEST),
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
/// The lane of a volume that changed, or None if the original cannot hold it.
pub(super) fn volume(
    lane: &Lane,
    clock: &Clock,
    before: &Track,
    now: &Track,
) -> Option<Vec<(Position, i32)>> {
    let start = lane.points.first().map_or(Position::Samples(0), |p| p.0);
    if now.gain_points.is_empty() {
        return Some(vec![(start, tenths(now.gain)?)]);
    }
    let same = before.gain == now.gain;
    if !same && before.gain_points == now.gain_points && !before.gain_points.is_empty() {
        // A fader on top of drawn moves shifts all of them.
        let by = tenths(now.gain)? - tenths(before.gain)?;
        return shifted(lane, clock, by);
    }
    // Without drawn moves so far, nothing of the lane needs to stay.
    let old = if same { &*before.gain_points } else { &[] };
    let draw = |points: &[GainPoint]| volumes(points, now.gain);
    splice(lane, clock, (old, &now.gain_points), |p| p.frame, draw)
}

/// One side of the panner. `rest` is where it sits without drawn moves.
pub(super) fn pan(
    lane: &Lane,
    clock: &Clock,
    (before, now): (&[PanPoint], &[PanPoint]),
    rest: Option<Pan>,
    side: fn(Pan) -> Option<f32>,
) -> Option<Vec<(Position, i32)>> {
    let spot = |p: &PanPoint| {
        let at = side(Pan {
            left: p.left,
            right: p.right,
            center: 0.,
        })?;
        (at.abs() <= 1.).then(|| (at * 100.).round() as i32)
    };
    if now.is_empty() {
        let start = lane.points.first().map_or(Position::Samples(0), |p| p.0);
        let at = side(rest?).filter(|x| x.abs() <= 1.)?;
        return Some(vec![(start, (at * 100.).round() as i32)]);
    }
    let draw = |points: &[PanPoint]| {
        let mut out = Line::new();
        for (n, p) in points.iter().enumerate() {
            out.push((p.frame, spot(p)?));
            if let Some(next) = points.get(n + 1).filter(|_| p.step) {
                out.push((next.frame, spot(p)?));
            }
        }
        Some(out)
    };
    splice(lane, clock, (before, now), |p| p.frame, draw)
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
        .flat_map(|f| [f.saturating_sub(1), f, f + 1]);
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
