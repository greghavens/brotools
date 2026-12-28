//! Edits of a stretch of time across several tracks.
use super::*;
use std::{collections::BTreeSet, ops::Range};

impl Session {
    /// These tracks and the other sides of any stereo pairs among them.
    /// Tracks without audio clips are left out.
    pub fn linked(&self, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        for i in tracks {
            let Some(track) = self.tracks.get(i) else {
                continue;
            };
            if track.routing.auxiliary || track.midi.is_some() {
                continue;
            }
            out.insert(i);
            if let Some(take) = track.take.filter(|t| t.side != 0) {
                let side = 3 - take.side;
                let other = Some(Take { side, ..take });
                out.extend(self.tracks.iter().position(|t| t.take == other));
            }
        }
        out
    }
    /// Remove whatever plays in this range. Clips reaching past it keep the
    /// rest, and with `close` everything later moves up to fill the gap.
    /// Returns whether anything changed.
    pub fn clear_range(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        close: bool,
    ) -> Result<bool> {
        self.replace(tracks, &range, |clip| {
            let mut kept = Vec::new();
            kept.extend(takes::portion(clip, 0..range.start)?);
            if let Some(mut after) = takes::portion(clip, range.end..u64::MAX)? {
                if close {
                    after.start -= range.end - range.start;
                }
                kept.push(after);
            }
            Ok(kept)
        })
    }
    /// Cut clips at both ends of the range without moving anything.
    pub fn separate_range(&mut self, tracks: &BTreeSet<usize>, range: Range<u64>) -> Result<bool> {
        self.replace(tracks, &range, |clip| {
            let parts = [0..range.start, range.clone(), range.end..u64::MAX];
            let mut kept = Vec::new();
            for part in parts {
                kept.extend(takes::portion(clip, part)?);
            }
            Ok(kept)
        })
    }
    /// What plays in this range on one track, counted from its start.
    pub fn copy_range(&self, track: usize, range: Range<u64>) -> Result<Vec<Clip>> {
        let track = self.tracks.get(track).ok_or("unknown track")?;
        let mut out = Vec::new();
        for clip in &track.clips {
            if let Some(mut part) = takes::portion(clip, range.clone())? {
                part.start -= range.start;
                out.push(part);
            }
        }
        Ok(out)
    }
    fn replace(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: &Range<u64>,
        edit: impl Fn(&Clip) -> Result<Vec<Clip>>,
    ) -> Result<bool> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        // Staged, so that a refused clip leaves every track as it was.
        let mut staged = Vec::new();
        for &i in tracks {
            let track = self.tracks.get(i).ok_or("unknown track")?;
            let mut clips = Vec::with_capacity(track.clips.len());
            for clip in &track.clips {
                clips.extend(edit(clip)?);
            }
            if clips != track.clips {
                staged.push((i, clips));
            }
        }
        let changed = !staged.is_empty();
        for (i, clips) in staged {
            self.tracks[i].clips = clips;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(start: u64, frames: u64) -> Clip {
        Clip {
            muted: false,
            sha256: None,
            media: "a.wav".into(),
            right: None,
            start,
            offset: 1_000 + start,
            frames,
            gain: 1.,
            fades: None,
        }
    }
    fn session() -> Session {
        let mut wide = Track::auxiliary("L".into());
        wide.routing.auxiliary = false;
        wide.take = Some(Take {
            group: 1,
            lane: 0,
            side: 1,
        });
        wide.clips = vec![clip(0, 100), clip(150, 50)];
        let mut other = wide.clone();
        other.name = "R".into();
        other.take.as_mut().unwrap().side = 2;
        Session {
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: 48_000,
            tracks: vec![wide, other, Track::auxiliary("Bus".into())],
        }
    }
    fn spans(track: &Track) -> Vec<(u64, u64, u64)> {
        let span = |c: &Clip| (c.start, c.offset, c.frames);
        track.clips.iter().map(span).collect()
    }

    #[test]
    fn ranges_reach_the_other_side_of_a_stereo_pair() {
        let doc = session();
        assert_eq!(doc.linked([1]), BTreeSet::from([0, 1]));
        assert_eq!(doc.linked([2, 9]), BTreeSet::new());
    }
    #[test]
    fn clearing_keeps_what_lies_outside_and_can_close_the_gap() {
        let mut doc = session();
        let tracks = doc.linked([0]);
        assert!(doc.clear_range(&tracks, 40..160, false).unwrap());
        for track in &doc.tracks[..2] {
            assert_eq!(spans(track), [(0, 1_000, 40), (160, 1_160, 40)]);
        }
        let mut doc = session();
        assert!(doc.clear_range(&tracks, 40..60, true).unwrap());
        let expected = [(0, 1_000, 40), (40, 1_060, 40), (130, 1_150, 50)];
        assert_eq!(spans(&doc.tracks[1]), expected);
        assert!(!doc.clear_range(&tracks, 90..120, false).unwrap());
        assert!(doc.clear_range(&tracks, 90..90, false).is_err());
    }
    #[test]
    fn separating_moves_nothing() {
        let mut doc = session();
        let tracks = doc.linked([0]);
        assert!(doc.separate_range(&tracks, 40..160).unwrap());
        let expected = [
            (0, 1_000, 40),
            (40, 1_040, 60),
            (150, 1_150, 10),
            (160, 1_160, 40),
        ];
        assert_eq!(spans(&doc.tracks[0]), expected);
        assert!(!doc.separate_range(&tracks, 40..160).unwrap());
    }
}
