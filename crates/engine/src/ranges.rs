//! Edits of a stretch of time across several tracks.
use super::*;
use groups::Numbers;
use std::{collections::BTreeSet, ops::Range};

impl Session {
    /// These tracks and the other sides of any stereo pairs among them.
    /// Tracks without audio clips are left out.
    pub fn linked(&self, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        let mut others = Vec::new();
        for i in tracks {
            let Some(track) = self.tracks.get(i) else {
                continue;
            };
            if track.kind() != Kind::Audio {
                continue;
            }
            out.insert(i);
            if let Some(take) = track.take.filter(|t| t.side != 0) {
                let side = 3 - take.side;
                others.push(Take { side, ..take });
            }
        }
        if others.is_empty() {
            return out;
        }
        // One look at all tracks, however many sides are missing.
        let key = |t: &Take| (t.group, t.lane, t.side);
        others.sort_unstable_by_key(key);
        others.dedup();
        let mut found = vec![false; others.len()];
        for (i, track) in self.tracks.iter().enumerate() {
            let at = track
                .take
                .and_then(|t| others.binary_search_by_key(&key(&t), key).ok());
            if at.is_some_and(|at| !std::mem::replace(&mut found[at], true)) {
                out.insert(i);
            }
        }
        out
    }
    /// Remove whatever plays in this range. Clips reaching past it keep the
    /// rest, and with `close` everything later moves up to fill the gap, as
    /// far as the first locked clip. Returns whether anything changed.
    pub fn clear_range(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        close: bool,
    ) -> Result<bool> {
        self.replace(tracks, &range, range.end, |clips, stop, numbers| {
            let mut kept = clips.to_vec();
            let hit = clips.iter().any(|c| c.overlaps(&range));
            let later = close && clips.iter().any(|c| c.start >= range.end);
            if !hit && !later {
                return Ok(kept);
            }
            for at in [range.start, range.end] {
                cut(&mut kept, at, close, numbers)?;
            }
            let gone = |c: &Clip| range.start <= c.start && c.start < range.end;
            for clip in kept.iter().filter(|c| gone(c)) {
                clip.editable()?;
            }
            kept.retain(|c| !gone(c));
            if close {
                let length = range.end - range.start;
                shove(&mut kept, range.end, stop, |start| Some(start - length))?;
            }
            Ok(kept)
        })
    }
    /// Cut clips, clip groups and loops at both ends of the range without
    /// moving anything.
    pub fn separate_range(&mut self, tracks: &BTreeSet<usize>, range: Range<u64>) -> Result<bool> {
        self.replace(tracks, &range, range.end, |clips, _, numbers| {
            let mut kept = clips.to_vec();
            for at in [range.start, range.end] {
                cut(&mut kept, at, true, numbers)?;
            }
            Ok(kept)
        })
    }
    /// Move everything from this position on later, cutting clips there.
    pub(super) fn make_room(
        &mut self,
        tracks: &BTreeSet<usize>,
        at: u64,
        frames: u64,
    ) -> Result<bool> {
        let end = at.checked_add(frames).ok_or("no time left to insert")?;
        self.replace(tracks, &(at..end), at, |clips, stop, numbers| {
            let mut kept = clips.to_vec();
            cut(&mut kept, at, true, numbers)?;
            if stop < end {
                return Err(NO_ROOM.into());
            }
            shove(&mut kept, at, stop, |start| start.checked_add(frames))?;
            Ok(kept)
        })
    }
    /// What plays in this range on one track, counted from its start.
    pub fn copy_range(&self, track: usize, range: Range<u64>) -> Result<Vec<Clip>> {
        let track = self.tracks.get(track).ok_or("unknown track")?;
        let mut out = Vec::new();
        for clip in &track.clips {
            if let Some(mut part) = takes::portion(clip, range.clone())? {
                part.crop_groups(&range)?;
                part.start -= range.start;
                out.push(part);
            }
        }
        Ok(out)
    }
    /// Runs an edit on each track. It also gets the first place from `later` on
    /// that a lock on either side of a stereo pair holds still.
    fn replace(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: &Range<u64>,
        later: u64,
        edit: impl Fn(&[Clip], u64, &mut Numbers) -> Result<Vec<Clip>>,
    ) -> Result<bool> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        // Staged, so that a refused clip leaves every track as it was.
        let mut staged = Vec::new();
        let mut numbers = Numbers::new(self);
        for i in self.linked(tracks.iter().copied()) {
            let track = &self.tracks[i];
            let sides = self.linked([i]).into_iter();
            let stops = sides.map(|t| stop(&self.tracks[t].clips, later));
            let held = stops.min().unwrap_or(u64::MAX);
            let clips = edit(&track.clips, held, &mut numbers)?;
            if clips != track.clips {
                staged.push((i, clips));
            }
        }
        self.put_clips(staged)
    }
    /// Give tracks other clips, all of them or none. Returns whether any did.
    pub(super) fn put_clips(&mut self, edits: Vec<(usize, Vec<Clip>)>) -> Result<bool> {
        for (i, _) in &edits {
            self.tracks[*i].thawed()?;
        }
        let changed = !edits.is_empty();
        for (i, clips) in edits {
            self.tracks[i].clips = clips;
        }
        Ok(changed)
    }
}

/// Cut every clip of a track that plays across this position, and the groups
/// around them. `loops` says whether loops end there too.
fn cut(clips: &mut Vec<Clip>, at: u64, loops: bool, numbers: &mut Numbers) -> Result<()> {
    if clips.iter().any(|c| c.holds(at)) {
        let mut parts = Vec::with_capacity(clips.len() + 1);
        for clip in clips.drain(..) {
            if !clip.holds(at) {
                parts.push(clip);
                continue;
            }
            clip.editable()?;
            parts.extend(takes::portion(&clip, 0..at)?);
            parts.extend(takes::portion(&clip, at..u64::MAX)?);
        }
        *clips = parts;
    }
    groups::part_groups(clips, at, loops, numbers, None)
}
/// Where the first locked clip plays from this position on.
pub(super) fn stop(clips: &[Clip], from: u64) -> u64 {
    let locked = clips.iter().filter(|c| c.end() > from && c.fixed());
    let starts = locked.map(|c| c.start.max(from));
    starts.min().unwrap_or(u64::MAX)
}
const NO_ROOM: &str = "a locked clip leaves no room here";
/// Move the clips from this position on, up to where a lock stops them.
pub(super) fn shove(
    clips: &mut [Clip],
    from: u64,
    stop: u64,
    to: impl Fn(u64) -> Option<u64>,
) -> Result<()> {
    for clip in clips.iter_mut() {
        if clip.start >= from && clip.start < stop {
            let was = clip.start;
            clip.start = to(was).ok_or("clips exceed the timeline")?;
            let end = clip.start.checked_add(clip.frames);
            if end.ok_or("clips exceed the timeline")? > stop && clip.start > was {
                return Err(NO_ROOM.into());
            }
        }
    }
    Ok(())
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
            props: Default::default(),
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
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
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
