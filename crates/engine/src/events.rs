//! Sounds within clips that go to the lines of a grid or to a groove, each with a warp
//! marker of its own.
use super::*;
use elastic::Map;
use std::collections::{BTreeMap, BTreeSet};
use transients::Transient;

/// Where something goes: what line that is, where it lies, and the place on the way.
pub(super) type Aim = (i128, u64, u64);

impl Session {
    /// Of all sounds and warp markers in clips and a range the nearest to each line goes
    /// there, and what lies between is stretched. What would need more than that can do
    /// stays. A clip where nothing moves is not touched.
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
            let marks = clip.props.warp.as_ref().map_or(&[][..], |w| w.handles());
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
            all.extend(clip.props.events.iter().copied().filter(inside).map(place));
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
            // As places of its file. What has its marker where it goes stays as it is.
            let file = |at: u64| (at - clip.start + first) as i64;
            let mut goes = BTreeMap::new();
            for (_, from, to) in best.into_values() {
                if !(clip.start + 1..clip.end()).contains(&to) {
                    stay += 1;
                } else if from != to || marks.binary_search(&from).is_err() {
                    goes.insert(file(from), file(to));
                }
            }
            loop {
                // One that holds still is only needed beside one that moves.
                let all = goes.keys().copied().chain(marks.iter().map(|m| file(*m)));
                let all = all.collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
                let moves = |at: &i64| goes.get(at).is_some_and(|to| to != at);
                let bare = |n: usize| {
                    !all[n.saturating_sub(1)..all.len().min(n + 2)]
                        .iter()
                        .any(moves)
                };
                let idle = (0..all.len()).filter(|n| bare(*n)).map(|n| all[n]);
                let idle = idle.collect::<BTreeSet<_>>();
                goes.retain(|from, _| !idle.contains(from));
                // Until all fits, the one that goes further gives way.
                let from = goes.iter().map(|(from, to)| (*to, *from));
                let from = from.collect::<BTreeMap<_, _>>();
                let new = map.moved([first as i64, last as i64], &goes);
                let mut gone = BTreeSet::new();
                for pair in new.0.windows(2).filter(|m| Map::wrong(m).is_some()) {
                    let own = || pair.iter().filter_map(|m| Some((m.1, *from.get(&m.1)?)));
                    if own().any(|(_, from)| gone.contains(&from)) {
                        continue;
                    }
                    match own().max_by_key(|(to, from)| to.abs_diff(*from)) {
                        Some((_, from)) => drop(gone.insert(from)),
                        // The clip itself cannot be stretched as it is.
                        None => gone.extend(goes.keys()),
                    }
                }
                if gone.is_empty() {
                    break;
                }
                stay += gone.len();
                goes.retain(|from, _| !gone.contains(from));
            }
            if !goes.is_empty() {
                let place = |at: &i64| *at as u64 - first + clip.start;
                let moved = goes.iter().map(|(from, to)| (place(from), place(to)));
                out.insert((t, c), moved.collect());
            }
        }
        if !any {
            return Err("turn on Elastic Audio for the track of these clips first".into());
        }
        Ok((out, stay))
    }
}
