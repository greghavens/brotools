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

/// One entry of the list. Any form that was not seen is refused.
pub(super) fn entry(r: &mut Cursor) -> Result<Level> {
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
fn value(r: &mut Cursor) -> Result<f32> {
    let db = f32::from_bits(r.u32()?);
    // The lowest value that is surely one, not a mark for silence.
    if !(-100.0..=36.).contains(&db) {
        return Err("a clip gain has an unknown value".into());
    }
    Ok(db)
}
fn gain(db: f64) -> f32 {
    (10f64.powf(db / 20.) as f32).min(MAX_CLIP_GAIN)
}
impl Level {
    /// What the engine plays. It goes straight in level from point to point, so
    /// ramps get more points than the session has.
    /// None if it takes more points than are left.
    pub fn heard(&self, left: usize) -> Option<Heard> {
        let first = self.0[0].1;
        if self.0.iter().all(|p| p.1 == first) {
            return Some((gain(first.into()), Arc::default()));
        }
        let mut out = Vec::<GainPoint>::new();
        let mut last = self.0[0];
        for (n, &(at, db)) in self.0.iter().enumerate() {
            let (from, to) = (f64::from(last.1), f64::from(db));
            let span = at - last.0;
            let pieces = match n {
                0 => 1,
                _ => (((to - from).abs() / PIECE).ceil().max(1.) as u64).min(span),
            };
            if out.len() + pieces as usize > left {
                return None;
            }
            for piece in 1..pieces {
                let frame = last.0 + span * piece / pieces;
                let part = (frame - last.0) as f64 / span as f64;
                out.push(point(frame, gain(from + (to - from) * part)));
            }
            // Of two values at one place the last one counts from there on.
            if out.last().is_some_and(|p| p.frame == at) {
                out.pop();
            }
            out.push(point(at, gain(to)));
            last = (at, db);
        }
        Some((1., out.into()))
    }
}
fn point(frame: u64, gain: f32) -> GainPoint {
    GainPoint {
        frame,
        gain,
        step: false,
    }
}
