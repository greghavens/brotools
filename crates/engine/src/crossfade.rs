//! Crossfades use the existing source overlap. No recording moves or changes length.
use super::{Clip, Fades, Result, Track};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FadeShape {
    #[default]
    Linear,
    EqualPower,
    SCurve,
    Fast,
    Slow,
    Bent(i16),
    BentS(i16),
}
impl FadeShape {
    pub(super) fn linear(&self) -> bool {
        *self == Self::Linear
    }
    /// The outgoing ramp counts backwards, so swap early and late slopes.
    pub(super) fn reversed(self) -> Self {
        match self {
            Self::Fast => Self::Slow,
            Self::Slow => Self::Fast,
            Self::Bent(n) => Self::Bent(n.saturating_neg()),
            Self::BentS(n) => Self::BentS(n.saturating_neg()),
            other => other,
        }
    }
    pub(super) fn scale(self, x: f32) -> f32 {
        match self {
            Self::Linear => x,
            Self::EqualPower => x.sqrt(),
            Self::SCurve => x * x * (3. - 2. * x),
            Self::Slow => x * x,
            Self::Bent(n) | Self::BentS(n) => {
                // Interpolate from slow to fast without moving either endpoint.
                let x = f64::from(x);
                let t = x + f64::from(n.clamp(-1000, 1000)) * 0.001 * x * (1. - x);
                if matches!(self, Self::BentS(_)) {
                    (t * t * (3. - 2. * t)) as f32
                } else {
                    t as f32
                }
            }
            Self::Fast => x * (2. - x),
        }
    }
}

#[test]
fn adjustable_curves_preserve_endpoints_and_linked_levels() {
    for n in [i16::MIN, -1000, -250, 0, 370, 1000, i16::MAX] {
        for shape in [FadeShape::Bent(n), FadeShape::BentS(n)] {
            assert_eq!(shape.scale(0.), 0.);
            assert_eq!(shape.scale(1.), 1.);
            let mut last = 0.;
            for index in 0..=1024 {
                let x = index as f32 / 1024.;
                let level = shape.scale(x);
                assert!(level >= last && level <= 1.);
                assert!((level + shape.reversed().scale(1. - x) - 1.).abs() < 0.000001);
                last = level;
            }
        }
    }
    assert_eq!(FadeShape::Bent(500).scale(0.5), 0.625);
}

pub(super) fn edge(clip: &mut Clip, incoming: bool, length: u64, shape: FadeShape) -> Result<()> {
    let first = clip.offset;
    let end = first
        .checked_add(clip.frames)
        .ok_or("source range overflow")?;
    let mut fade = clip.fades.unwrap_or(Fades {
        first,
        end,
        fade_in: 0,
        fade_out: 0,
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
    });
    // The opposite edge may lie inside the very ramp we would replace.
    // Keep that envelope intact even if the other split half moved away.
    if (incoming && fade.first.saturating_add(fade.fade_in) > end && fade.fade_in > 0)
        || (!incoming && fade.end.saturating_sub(fade.fade_out) < first && fade.fade_out > 0)
    {
        return Err("cannot replace a ramp extending beyond the opposite split edge".into());
    }
    if incoming {
        fade.first = first;
        fade.fade_in = length;
        fade.in_shape = shape;
    } else {
        fade.end = end;
        fade.fade_out = length;
        fade.out_shape = shape;
    }
    clip.fades = Some(fade);
    Ok(())
}

/// What each channel of a clip plays.
fn sides(clip: &Clip) -> impl Iterator<Item = (usize, &std::path::Path)> {
    let right = clip.right.as_ref().map_or(&clip.media, |r| &r.media);
    [clip.media.as_path(), right].into_iter().enumerate()
}

impl Track {
    /// Apply one overlap at a cursor, or all unambiguous overlaps in the
    /// track. Stage both sides of every transition before committing any.
    pub fn crossfade(&mut self, cursor: Option<u64>, shape: FadeShape) -> Result<usize> {
        self.crossfade_curves(cursor, shape, shape)
    }

    /// The outgoing ramp can use a different curve. Both ramps span the same overlap.
    pub fn crossfade_curves(
        &mut self,
        cursor: Option<u64>,
        incoming: FadeShape,
        outgoing: FadeShape,
    ) -> Result<usize> {
        self.thawed()?;
        let mut spans = Vec::with_capacity(self.clips.len());
        let mut starts = BTreeSet::new();
        let mut ends = BTreeSet::new();
        for (i, c) in self.clips.iter().enumerate() {
            let last = c.offset.checked_add(c.frames).ok_or("source overflow")?;
            let end = c.start.checked_add(c.frames).ok_or("timeline overflow")?;
            for side in sides(c) {
                starts.insert((side, c.offset, c.start));
                ends.insert((side, last, end));
            }
            spans.push((
                c.start,
                c.start.checked_add(c.frames).ok_or("timeline overflow")?,
                i,
            ));
        }
        spans.sort_unstable();
        let mut staged = self.clips.clone();
        let mut touched = BTreeSet::new();
        let mut count = 0;
        let mut prior_end = 0;
        for (index, pair) in spans.windows(2).enumerate() {
            let [(start, end, left), (next, stop, right)] = *pair else {
                unreachable!()
            };
            let blocked = prior_end > next;
            prior_end = prior_end.max(end);
            if next >= end || cursor.is_some_and(|p| p < next || p >= end) {
                continue;
            }
            if start == next || stop <= end || end - next < 2 {
                return Err("need staggered clips with at least two frames of overlap".into());
            }
            if blocked || spans.get(index + 2).is_some_and(|s| s.0 < end) {
                return Err("three-way overlap requires manual fade editing".into());
            }
            let a = &self.clips[left];
            let b = &self.clips[right];
            if sides(a).any(|s| starts.contains(&(s, a.offset + a.frames, end)))
                || sides(b).any(|s| ends.contains(&(s, b.offset, next)))
            {
                return Err(
                    "overlap touches a continuous split. Edit the split envelopes manually".into(),
                );
            }
            a.editable()?;
            b.editable()?;
            touched.extend([left, right]);
            edge(&mut staged[left], false, end - next, outgoing)?;
            edge(&mut staged[right], true, end - next, incoming)?;
            count += 1;
        }
        if count == 0 {
            return Err("no matching overlap on this track".into());
        }
        // Check the final envelopes. A later pair may have shortened a
        // previously long ramp on the opposite edge of the middle clip.
        for i in touched {
            let f = staged[i].fades.ok_or("missing fade")?;
            let space = f
                .end
                .checked_sub(f.first)
                .ok_or("invalid source envelope")?;
            if f.fade_in
                .checked_add(f.fade_out)
                .is_none_or(|sum| sum > space)
            {
                return Err("crossfade would overlap an outer ramp".into());
            }
        }
        self.clips = staged;
        Ok(count)
    }
}
