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
    /// The stretches of automation that belong to clips which move. The time
    /// between two of them goes along if both move as far and nothing else plays
    /// between them.
    pub fn carried(&self, moves: &ClipMoves) -> Moved {
        let mut out = Moved::new();
        for (t, track) in self.tracks.iter().enumerate() {
            let rows = track.clips.iter().enumerate();
            let rows = rows.map(|(c, clip)| (clip.span(), moves.get(&(t, c))));
            let mut rows = rows.collect::<Vec<_>>();
            rows.sort_by_key(|r| (r.0.start, r.0.end));
            let mut own = Vec::<(Range<u64>, i64)>::new();
            let mut next = false;
            for (span, by) in rows {
                match (own.last_mut(), by) {
                    (Some(last), Some(by)) if next && last.1 == *by => {
                        last.0.end = last.0.end.max(span.end);
                    }
                    (_, Some(by)) => own.push((span, *by)),
                    _ => {}
                }
                next = by.is_some();
            }
            if !own.is_empty() {
                out.insert(t, own);
            }
        }
        out
    }
    /// Lay copies of the automation of a range over the time behind it. With
    /// `shuffle` that is new time.
    pub fn repeat_automation(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        after: Range<u64>,
        shuffle: bool,
    ) -> Result<bool> {
        self.staged(|doc| {
            let mut parts = Vec::new();
            for &i in tracks {
                parts.push((i, doc.copy_automation(i, range.clone(), Moves::All)?));
            }
            let mut changed = false;
            if shuffle {
                let length = after.end.saturating_sub(after.start);
                changed = doc.open_along(tracks, after.start, length)?;
            }
            let rows = parts.iter().filter(|p| !p.1.is_empty());
            let rows = rows.map(|(i, new)| (*i, new)).collect::<Vec<_>>();
            Ok(changed | doc.paste_automation(&rows, after)?)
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
