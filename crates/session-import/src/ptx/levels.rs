//! The values of clip gain, and the line a clip plays them with.
//!
//! Inferred from five real sessions: that the list holds clip gain in decibels,
//! that the places of later points count from the first one, and that the first
//! and last value go on to both sides. Only one session has entries with more
//! than one point. That ramps are straight in decibels is taken from volume
//! automation, as neither the files nor the guide say so.
use super::container::Cursor;
use brotools_engine::{GainPoint, MAX_CLIP_GAIN, Result};
use std::sync::Arc;

/// Places in the recording and decibels there.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Level(Vec<(u64, f32)>);

/// The gain and the line of a clip.
pub(super) type Heard = (f32, Arc<[GainPoint]>);

/// More points than any real session has by far.
const MOST: usize = 100_000;
/// A straight line in level stays within 0.02 dB of one in decibels over this.
const PIECE: f64 = 1.;

/// The lowest decibels that are surely a value, not a mark for silence.
const LOWEST: f32 = -100.;

/// The number of points in an entry, if all ahead of them has the form of the real
/// ones and the entry is as long as they need.
pub(super) fn shape(r: &mut Cursor) -> Result<usize> {
    let odd = || "a clip gain has an unknown layout";
    if r.take(4)? != [1, 0x46, 1, 0] {
        return Err(odd().into());
    }
    let size = r.u32()? as usize;
    let base = r.u16()?;
    let count = r.u32()? as usize;
    let (width, more) = (r.u16()?, r.u16()?);
    let fits = (1..=MOST).contains(&count) && size == 14 + 8 * count;
    if !fits || (base, width) != (0, 4) || usize::from(more) != count - 1 {
        return Err(odd().into());
    }
    Ok(count)
}
/// One entry of the list. Any form that was not seen is refused.
pub(super) fn entry(r: &mut Cursor) -> Result<Level> {
    let odd = || "a clip gain has an unknown layout";
    let count = shape(r)?;
    let first = r.u64()?;
    let mut points = Vec::with_capacity(count);
    points.push((first, value(r)?));
    for _ in 1..count {
        let at = first.checked_add(r.u32()?.into()).ok_or_else(odd)?;
        if at < points[points.len() - 1].0 {
            return Err("a clip gain runs backwards".into());
        }
        points.push((at, value(r)?));
    }
    Ok(Level(points))
}
/// What the file holds for a gain. None if it is outside of what can be read.
fn decibels(value: f32) -> Option<f32> {
    // Decibels are rounded, so they cannot tell what is just outside.
    let db = (20. * f64::from(value).log10()) as f32;
    let read = gain(LOWEST.into())..=MAX_CLIP_GAIN;
    read.contains(&value).then_some(db.clamp(LOWEST, 36.))
}
/// The gain that a clip has once this one was written and read again.
pub(super) fn kept(value: f32) -> Option<f32> {
    decibels(value).map(|db| gain(db.into()))
}
/// An entry with one gain from a place on, in the form of the 23 real ones.
/// None if the gain is outside of what can be read.
pub(super) fn flat(from: u64, gain: f32) -> Option<Vec<u8>> {
    let db = decibels(gain)?;
    let mut row = vec![1, 0x46, 1, 0, 22, 0, 0, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0];
    row.extend(from.to_le_bytes());
    row.extend(db.to_le_bytes());
    Some(row)
}
fn value(r: &mut Cursor) -> Result<f32> {
    let db = f32::from_bits(r.u32()?);
    if !(LOWEST..=36.).contains(&db) {
        return Err("a clip gain has an unknown value".into());
    }
    Ok(db)
}
fn gain(db: f64) -> f32 {
    (10f64.powf(db / 20.) as f32).min(MAX_CLIP_GAIN)
}
/// A place in the recording, with the decibels up to it and from it on.
type Knot = (u64, f64, f64);
/// How many pieces a ramp to the next place takes, and whether a point has to
/// keep it up to the sample ahead of a jump there.
fn pieces(from: Knot, to: Knot) -> (u64, bool) {
    let span = to.0 - from.0;
    let change = (to.1 - from.2).abs() / PIECE;
    // Whole samples, so that no piece is longer than it may be.
    let most = (span as f64 / change).min(span as f64) as u64;
    let pieces = match change > 0. {
        true => span.div_ceil(most.max(1)).max(1),
        false => 1,
    };
    let last = from.0 + span * (pieces - 1) / pieces;
    (pieces, to.1 != to.2 && last + 1 < to.0)
}
impl Level {
    pub fn start(&self) -> u64 {
        self.0[0].0
    }
    /// Of more values at one place the first counts ahead of it, the last after.
    fn knots(&self) -> impl Iterator<Item = Knot> {
        let same = |a: &(u64, f32), b: &(u64, f32)| a.0 == b.0;
        let ends = |all: &[(u64, f32)]| (all[0].0, all[0].1, all[all.len() - 1].1);
        let all = self.0.chunk_by(same).map(ends);
        all.map(|(at, a, b)| (at, a.into(), b.into()))
    }
    fn is_flat(&self) -> bool {
        self.0.iter().all(|p| p.1 == self.0[0].1)
    }
    /// How many points the engine needs for it.
    pub fn points(&self) -> u64 {
        if self.is_flat() {
            return 0;
        }
        let mut last = None;
        let count = |knot: Knot| match last.replace(knot) {
            None => 1 + u64::from(knot.1 != knot.2 && knot.0 > 0),
            Some(from) => {
                let (pieces, keep) = pieces(from, knot);
                pieces + u64::from(keep)
            }
        };
        self.knots().map(count).sum()
    }
    /// What the engine plays. It goes straight in level from point to point, so
    /// ramps get more points than the session has.
    pub fn heard(&self) -> Heard {
        if self.is_flat() {
            return (gain(self.0[0].1.into()), Arc::default());
        }
        let mut out = Vec::<GainPoint>::new();
        let mut last = None;
        for to in self.knots() {
            match last.replace(to) {
                None if to.1 != to.2 && to.0 > 0 => out.push(point(to.0 - 1, to.1)),
                None => {}
                Some(from) => {
                    let span = to.0 - from.0;
                    let on = |frame: u64| {
                        let part = (frame - from.0) as f64 / span as f64;
                        point(frame, from.2 + (to.1 - from.2) * part)
                    };
                    let (pieces, keep) = pieces(from, to);
                    out.extend((1..pieces).map(|n| on(from.0 + span * n / pieces)));
                    out.extend(keep.then(|| on(to.0 - 1)));
                }
            }
            out.push(point(to.0, to.2));
        }
        (1., out.into())
    }
}
fn point(frame: u64, db: f64) -> GainPoint {
    GainPoint {
        frame,
        gain: gain(db),
        step: false,
    }
}
