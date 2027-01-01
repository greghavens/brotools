//! Sounds within clips that go to the lines of a grid or to a groove, each with a warp
//! marker of its own.
use super::*;
use elastic::Map;
use std::collections::BTreeMap;
use transients::Transient;

/// A sound or a warp marker of a clip: where its recording has it, where it was on the
/// timeline and where it goes.
struct Held {
    source: i64,
    from: u64,
    to: u64,
    /// It was a warp marker before, or is an end of the clip.
    fixed: bool,
}
/// Where something goes: what line that is, where it lies, and the place on the way.
pub(super) type Aim = (i128, u64, u64);

impl Session {
    /// Of all sounds and warp markers in clips and a range the nearest to each line goes there, and
    /// what lies between is stretched. What would need more than that can do stays.
    /// Returns what moves for `move_warps`, and how many stay. `found` holds, for each
    /// track, the transients of the recordings of its clips.
    pub(super) fn events_to<T: AsRef<[Transient]>>(
        &self,
        (clips, range): (&Clips, &std::ops::Range<u64>),
        found: &BTreeMap<usize, Vec<Vec<T>>>,
        mut aim: impl FnMut(u64) -> Result<Option<Aim>>,
    ) -> Result<(WarpMoves, usize)> {
        let (mut out, mut stay, mut any) = (WarpMoves::new(), 0, false);
        for &(t, c) in clips {
            let track = self.tracks.get(t).ok_or("unknown track")?;
            let clip = track.clips.get(c).ok_or("this clip is gone")?;
            if track.props.elastic.is_none() || clip.holds_notes() {
                continue;
            }
            any = true;
            let sides = self.sides_of((t, c))?;
            if sides.iter().any(|s| s.0 < t && clips.contains(s)) {
                continue;
            }
            let marks = clip.props.warp.as_ref().map_or(&[][..], |w| &w.marks);
            let map = Map::of(marks);
            let (first, last) = (clip.offset, clip.offset + clip.frames);
            let inside = |at: &u64| first < *at && *at < last;
            let place = |at: u64| at - first + clip.start;
            let marks = marks.iter().map(|m| m.at).filter(inside).map(place);
            let marks = marks.collect::<Vec<_>>();
            let all = sides.iter().filter_map(|(t, c)| found.get(t)?.get(*c));
            let all = all.flatten().flat_map(|found| found.as_ref());
            let all = all.map(|t| clip.found(t.at)).filter(inside).map(place);
            let mut all = all.collect::<Vec<_>>();
            all.sort_unstable();
            transients::apart(&mut all, self.sample_rate, |at| *at);
            // One that has its marker goes with it.
            let near = u64::from(self.sample_rate) / 50;
            let bare = |at: &u64| {
                let n = marks.partition_point(|m| m < at);
                let beside = marks[n.saturating_sub(1)..].iter().take(2);
                beside.into_iter().all(|m| m.abs_diff(*at) > near)
            };
            all.retain(bare);
            transients::sensible(all.len() + marks.len(), &track.name)?;
            let all = all.into_iter().map(|at| (at, false));
            let mut all = all
                .chain(marks.iter().map(|m| (*m, true)))
                .collect::<Vec<_>>();
            all.sort_unstable();
            // What is nearest to each line.
            let mut best = BTreeMap::<i128, (u64, u64, u64)>::new();
            for (at, _) in &all {
                if range.contains(at)
                    && let Some((line, lies, to)) = aim(*at)?
                {
                    let new = (at.abs_diff(lies), *at, to);
                    let own = best.entry(line).or_insert(new);
                    *own = new.min(*own);
                }
            }
            let goes = best.into_values().map(|(_, from, to)| (from, to));
            let goes = goes.collect::<BTreeMap<_, _>>();
            let held = |from: u64, to: u64, fixed| Held {
                source: map.source((from - clip.start + first) as f64).round() as i64,
                from,
                to,
                fixed,
            };
            let mut line = vec![held(clip.start, clip.start, true)];
            for (at, mark) in all {
                match goes.get(&at) {
                    Some(to) => line.push(held(at, *to, mark)),
                    None if mark => line.push(held(at, at, true)),
                    None => {}
                }
            }
            line.push(held(clip.end(), clip.end(), true));
            // Until all fits, the one that goes further gives way.
            let mut n = 1;
            while n < line.len() {
                let pair = [&line[n - 1], &line[n]];
                let far = pair.map(|h| h.from.abs_diff(h.to));
                let marks = pair.map(|h| (h.source, h.to as i64));
                if far == [0, 0] || Map(marks.to_vec()).check().is_ok() {
                    n += 1;
                    continue;
                }
                let gone = if far[0] > far[1] { n - 1 } else { n };
                stay += 1;
                match line[gone].fixed {
                    true => line[gone].to = line[gone].from,
                    false => drop(line.remove(gone)),
                }
                n = gone.saturating_sub(1).max(1);
            }
            let ends = [clip.start, clip.end()];
            let moved = line.iter().filter(|h| !ends.contains(&h.from));
            let moved = moved.filter(|h| !h.fixed || h.from != h.to);
            let moved = moved.map(|h| (h.from, h.to)).collect::<Vec<_>>();
            if !moved.is_empty() {
                out.insert((t, c), moved);
            }
        }
        if !any {
            return Err("turn on Elastic Audio for the track of these clips first".into());
        }
        Ok((out, stay))
    }
}
