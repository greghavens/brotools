//! Automation that goes along with the clips and notes of an edit. Like the
//! clips, it moves no further than the first locked clip.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Stretches of time by track, and how far each one moves.
pub type Moved = BTreeMap<usize, Vec<(Range<u64>, i64)>>;

impl Session {
    /// Take this time out of the automation, as closing the gap does with clips.
    pub fn close_along(&mut self, tracks: &BTreeSet<usize>, range: Range<u64>) -> Result<bool> {
        let length = range.end.saturating_sub(range.start);
        self.up_to_locks(tracks, range.end, |doc, own, stop| {
            if let Some(stop) = stop {
                let split = |c: &Clip| range.end <= c.start && c.start < stop && stop < c.end();
                let split = |t: &Track| t.clips.iter().any(split);
                if own
                    .iter()
                    .any(|&t| doc.tracks[t].rides() && split(&doc.tracks[t]))
                {
                    return Err("automation cannot move with a clip over a locked one".into());
                }
            }
            doc.close_automation(own, range.clone())?;
            if let Some(stop) = stop {
                doc.open_automation(own, stop - length, length)?;
            }
            Ok(())
        })
    }
    /// Put time into the automation, as making room does with clips.
    pub fn open_along(&mut self, tracks: &BTreeSet<usize>, at: u64, frames: u64) -> Result<bool> {
        if frames == 0 {
            return Ok(false);
        }
        self.up_to_locks(tracks, at, |doc, own, stop| {
            doc.open_automation(own, at, frames)?;
            if let Some(stop) = stop {
                let end = stop.checked_add(frames).ok_or("no time left to insert")?;
                doc.close_automation(own, stop..end)?;
            }
            Ok(())
        })
    }
    /// The stretches of automation that belong to clips which move. Silence
    /// between two of them, or at the ends of their group, goes along where
    /// nothing else plays and both move as far.
    pub fn carried(&self, moves: &ClipMoves) -> Moved {
        let mut out = Moved::new();
        for (t, track) in self.tracks.iter().enumerate() {
            let rows = track.clips.iter().enumerate();
            let rows = rows.map(|(c, clip)| (clip, moves.get(&(t, c))));
            let mut rows = rows.collect::<Vec<_>>();
            rows.sort_by_key(|r| (r.0.start, r.0.end()));
            let mut own = Vec::<(Range<u64>, i64)>::new();
            // How far the groups of the last stretch reach, how far the clips
            // play that stay, and how far anything does.
            let (mut reach, mut still, mut all) = (0, 0, 0);
            let widen = |last: Option<&mut (Range<u64>, i64)>, reach: u64, still, next: u64| {
                if let Some((range, _)) = last.filter(|l| still <= l.0.end) {
                    range.end = range.end.max(reach.min(next));
                }
            };
            for (clip, by) in rows {
                let (span, start, end) = (clip.span(), clip.start, clip.end());
                match (own.last_mut(), by) {
                    (Some(last), Some(by)) if still <= last.0.end && last.1 == *by => {
                        last.0.end = last.0.end.max(end);
                        reach = reach.max(span.end);
                    }
                    (last, Some(by)) => {
                        widen(last, reach, still, start);
                        own.push((span.start.max(all).min(start)..end, *by));
                        reach = span.end;
                    }
                    (last, None) => {
                        widen(last, reach, still, start);
                        still = still.max(end);
                    }
                }
                all = all.max(end);
            }
            widen(own.last_mut(), reach, still, u64::MAX);
            // In the order that the clips are laid over each other, so that what
            // is heard keeps its own.
            let mut first = BTreeMap::new();
            for (range, by) in &own {
                if let Some(to) = range.start.checked_add_signed(*by) {
                    let old = first.entry(*by).or_insert(to);
                    *old = to.min(*old);
                }
            }
            own.sort_by_key(|(range, by)| (first.get(by).copied(), *by, range.start));
            if !own.is_empty() {
                out.insert(t, own);
            }
        }
        out
    }
    /// Lay copies of the automation of a range over the time behind it. With
    /// `shuffle` that is new time, so the clips must not have moved yet. With
    /// `musical` each copy fits the tempo where it goes, as notes alone do.
    pub fn repeat_automation(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        after: Range<u64>,
        shuffle: bool,
        musical: bool,
    ) -> Result<bool> {
        self.staged(|doc| {
            let beats = musical.then(|| doc.beats_of(&range)).transpose()?;
            let mut parts = Vec::new();
            for &i in tracks {
                parts.push((i, doc.copy_automation(i, range.clone(), Moves::All)?));
            }
            let mut changed = false;
            if shuffle {
                let length = after.end.saturating_sub(after.start);
                changed = doc.open_along(tracks, after.start, length)?;
            }
            if parts.iter().all(|p| p.1.is_empty()) {
                return Ok(changed);
            }
            let Some(beats) = beats else {
                let rows = parts.iter().map(|(i, new)| (*i, new)).collect::<Vec<_>>();
                return Ok(changed | doc.paste_automation(&rows, after)?);
            };
            let mut at = after.start;
            while at < after.end {
                let end = beats.end(doc, at)?.clamp(at + 1, after.end);
                let fit =
                    |(i, new): &(usize, Automation)| Ok((*i, new.fitted(doc, &beats, at..end)?));
                let new = parts.iter().map(fit).collect::<Result<Vec<_>>>()?;
                let rows = new.iter().map(|(i, new)| (*i, new)).collect::<Vec<_>>();
                changed |= doc.paste_automation(&rows, at..end)?;
                at = end;
            }
            Ok(changed)
        })
    }
    /// Edit each track or pair, given where a locked clip holds what follows
    /// this position.
    fn up_to_locks(
        &mut self,
        tracks: &BTreeSet<usize>,
        from: u64,
        edit: impl Fn(&mut Self, &BTreeSet<usize>, Option<u64>) -> Result<()>,
    ) -> Result<bool> {
        self.staged(|doc| {
            let before = doc.clone();
            let mut done = BTreeSet::new();
            for &i in tracks {
                doc.tracks.get(i).ok_or("unknown track")?;
                let own = doc.sides(i);
                if done.contains(&i) {
                    continue;
                }
                let stops = own
                    .iter()
                    .map(|&t| ranges::stop(&doc.tracks[t].clips, from));
                let stop = stops.min().filter(|&s| s != u64::MAX);
                edit(doc, &own, stop)?;
                done.extend(own);
            }
            Ok(*doc != before)
        })
    }
}
