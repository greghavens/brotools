//! Edits of a stretch of time across several tracks.
use super::*;
use groups::Numbers;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

impl Session {
    /// These tracks and the other sides of any stereo pairs among them.
    /// Tracks without audio clips are left out, and so are playlists that are not
    /// showing. All commands on clips and ranges find their tracks here, so none
    /// can reach one, whatever lies between the tracks that were selected.
    pub fn linked(&self, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let mut out = self.paired(tracks);
        out.retain(|&i| !self.is_aside(i));
        out
    }
    /// The same with playlists aside, for what moves, copies or deletes whole lanes.
    pub(super) fn paired(&self, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        let mut others = Vec::new();
        for i in tracks {
            let Some(track) = self.tracks.get(i) else {
                continue;
            };
            if track.kind() != Kind::Audio && !track.shows_note_clips() {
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
        self.clear_with_groups(tracks, range, close, &BTreeSet::new())
    }
    pub(super) fn clear_with_groups(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        close: bool,
        carried: &BTreeSet<groups::Key>,
    ) -> Result<bool> {
        self.replace(tracks, &range, range.end, |clips, stop, numbers| {
            let mut kept = clips.to_vec();
            let hit = clips.iter().any(|c| c.overlaps(&range));
            let later = close && clips.iter().any(|c| c.start >= range.end);
            if !hit && !later {
                return Ok(kept);
            }
            for at in [range.start, range.end] {
                cut_except(&mut kept, at, close, numbers, carried)?;
            }
            let gone = |c: &Clip| range.start <= c.start && c.start < range.end;
            for clip in kept.iter().filter(|c| gone(c)) {
                clip.editable()?;
            }
            kept.retain(|c| !gone(c));
            if close {
                let length = range.end - range.start;
                carry_groups(&mut kept, carried, &range, false)?;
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
    /// Cut each of these tracks at all of its positions in one go, without
    /// moving anything. Both sides of a stereo pair are cut at the same places.
    pub fn separate_at(&mut self, cuts: &BTreeMap<usize, BTreeSet<u64>>) -> Result<bool> {
        let mut staged = Vec::new();
        let mut numbers = Numbers::new(self);
        for i in self.linked(cuts.keys().copied()) {
            let sides = self.linked([i]).into_iter();
            let all = sides.filter_map(|t| cuts.get(&t)).flatten().copied();
            let all = all.collect::<BTreeSet<_>>();
            let mut parts = Vec::new();
            for clip in &self.tracks[i].clips {
                let inside = all.range(clip.start..).take_while(|at| **at < clip.end());
                let mut rest = clip.clone();
                for &at in inside.filter(|at| **at > clip.start) {
                    clip.editable()?;
                    parts.extend(takes::portion(&rest, 0..at)?);
                    rest = takes::portion(&rest, at..u64::MAX)?.ok_or("empty clip")?;
                }
                parts.push(rest);
            }
            groups::part_groups_at(&mut parts, &all, &mut numbers)?;
            if parts != self.tracks[i].clips {
                staged.push((i, parts));
            }
        }
        self.put_clips(staged)
    }
    /// Move everything from this position on later, cutting clips there.
    pub(super) fn make_room(
        &mut self,
        tracks: &BTreeSet<usize>,
        at: u64,
        frames: u64,
    ) -> Result<bool> {
        self.room_with_groups(tracks, at, frames, &BTreeSet::new())
    }
    pub(super) fn room_with_groups(
        &mut self,
        tracks: &BTreeSet<usize>,
        at: u64,
        frames: u64,
        carried: &BTreeSet<groups::Key>,
    ) -> Result<bool> {
        let end = at.checked_add(frames).ok_or("no time left to insert")?;
        self.replace(tracks, &(at..end), at, |clips, stop, numbers| {
            let mut kept = clips.to_vec();
            cut_except(&mut kept, at, true, numbers, carried)?;
            carry_groups(&mut kept, carried, &(at..end), true)?;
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
    cut_except(clips, at, loops, numbers, &BTreeSet::new())
}
fn cut_except(
    clips: &mut Vec<Clip>,
    at: u64,
    loops: bool,
    numbers: &mut Numbers,
    carried: &BTreeSet<groups::Key>,
) -> Result<()> {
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
    let only = (!carried.is_empty()).then(|| {
        clips
            .iter()
            .flat_map(Clip::group_keys)
            .filter(|key| !carried.contains(key))
            .collect()
    });
    groups::part_groups(clips, at, loops, numbers, only.as_ref())
}

/// The MIDI windows keep a single group across a time edit. Move the
/// corners of that group on its audio members too, accounting for the
/// shift that shove will apply to the recording's origin next.
fn carry_groups(
    clips: &mut [Clip],
    carried: &BTreeSet<groups::Key>,
    range: &Range<u64>,
    insert: bool,
) -> Result<()> {
    if carried.is_empty() {
        return Ok(());
    }
    let at = i128::from(range.start);
    let length = i128::from(range.end - range.start);
    let place = |frame: i128, ends: bool| {
        if frame < at || (ends && frame == at) {
            frame
        } else if insert {
            frame + length
        } else {
            (frame - length).max(at)
        }
    };
    for clip in clips {
        if !clip.group_keys().any(|key| carried.contains(&key)) {
            continue;
        }
        let mut corners = clip.corners();
        let start = i128::from(clip.start);
        let by = place(start, false) - start;
        for (key, points) in clip.group_keys().zip(&mut corners) {
            if carried.contains(&key) {
                for (n, p) in points.iter_mut().enumerate() {
                    *p = place(*p, n == 1 || n == 2) - by;
                }
            }
        }
        clip.put_corners(&corners)?;
    }
    Ok(())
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
            video: None,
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
    fn many_cuts_at_once_are_the_same_as_one_by_one() {
        let mut doc = session();
        let pair = doc.linked([0]);
        doc.group_clips(&pair, 0..200, None).unwrap();
        let mut single = doc.clone();
        let mut at = [0, 30, 60, 100, 120, 170];
        for at in at {
            single.separate_range(&pair, at..u64::MAX).unwrap();
        }
        // One side is enough, and what falls between clips cuts the group.
        at.reverse();
        let before = doc.clone();
        let cuts = BTreeMap::from([(1, BTreeSet::from(at))]);
        assert!(doc.separate_at(&cuts).unwrap());
        for track in &doc.tracks[..2] {
            let wanted = [(0, 30), (30, 30), (60, 40), (150, 20), (170, 30)];
            let wanted = wanted.map(|(at, frames)| (at, 1_000 + at, frames));
            assert_eq!(spans(track), wanted);
        }
        assert_eq!(grouping(&doc), grouping(&single));
        // Nothing changes at the ends of clips, or with one of them locked.
        let mut again = doc.clone();
        assert!(!again.separate_at(&cuts).unwrap());
        assert_eq!(again, doc);
        let mut locked = before;
        locked.tracks[1].clips[1].props.lock.edit = true;
        let was = locked.clone();
        assert!(locked.separate_at(&cuts).is_err());
        assert_eq!(locked, was);
    }
    /// For each clip, where its groups play and which others are in them. The
    /// numbers themselves may differ.
    type Grouping = Vec<(u64, Vec<(Range<u64>, usize)>)>;
    fn grouping(doc: &Session) -> Grouping {
        let clips = doc.tracks.iter().flat_map(|t| &t.clips).collect::<Vec<_>>();
        let first = |key| clips.iter().position(|c| c.group_keys().any(|k| k == key));
        let of = |c: &&Clip| {
            let keys = c.group_keys().collect::<Vec<_>>();
            let own = keys.into_iter().enumerate();
            let own = own.map(|(n, k)| (c.level(n), first(k).unwrap()));
            (c.start, own.collect())
        };
        clips.iter().map(of).collect()
    }
    #[test]
    fn groups_part_by_all_the_cuts_of_each_track() {
        // Two tracks of their own in one group, each also in one of its own.
        let mut doc = session();
        doc.tracks.iter_mut().for_each(|t| t.take = None);
        let both = BTreeSet::from([0, 1]);
        doc.group_clips(&both, 0..200, None).unwrap();
        for (a, b, tails) in [
            (vec![30, 60], vec![60], false),
            (vec![60], vec![30, 60], false),
            (vec![30, 60], vec![30, 60], true),
        ] {
            let cuts = [(0, a), (1, b)].map(|(t, all)| (t, BTreeSet::from_iter(all)));
            let cuts = BTreeMap::from(cuts);
            let mut fast = doc.clone();
            assert!(fast.separate_at(&cuts).unwrap());
            // One by one, with the same numbers for the same cuts.
            let mut slow = doc.clone();
            let mut numbers = Numbers::new(&slow);
            for (&t, all) in &cuts {
                for &at in all {
                    cut(&mut slow.tracks[t].clips, at, true, &mut numbers).unwrap();
                }
            }
            assert_eq!(grouping(&fast), grouping(&slow));
            let last = |t: usize| fast.tracks[t].clips.last().unwrap().group_keys().next();
            assert_eq!(last(0) == last(1), tails);
        }
        // A lock without a group holds as well.
        let mut doc = session();
        doc.tracks[0].clips[1].props.lock.edit = true;
        let was = doc.clone();
        let cuts = BTreeMap::from([(0, BTreeSet::from([50, 170]))]);
        assert!(doc.separate_at(&cuts).is_err());
        assert_eq!(doc, was);
    }
    #[test]
    fn beats_cut_all_tracks_and_mark_the_attacks() {
        let mut doc = session();
        doc.tracks.push({
            let mut own = Track::auxiliary("Room".into());
            own.routing.auxiliary = false;
            own.clips = vec![clip(0, 200)];
            own
        });
        let cuts = beat_cuts([20, 60, 170], &(10..190), 10);
        let before = doc.clone();
        doc.separate_beats(&BTreeSet::from([1, 3]), &cuts).unwrap();
        for t in [0, 1] {
            let wanted = [(0, 10), (10, 40), (50, 50), (150, 10), (160, 30), (190, 10)];
            let wanted = wanted.map(|(at, frames)| (at, 1_000 + at, frames));
            assert_eq!(spans(&doc.tracks[t]), wanted);
        }
        for t in [0, 1, 3] {
            let marks = doc.tracks[t].clips.iter().filter_map(Clip::sync_point);
            assert_eq!(marks.collect::<Vec<_>>(), [20, 60, 170]);
        }
        // A clip that begins between the cut and the beat has the beat in it.
        let mut doc = before.clone();
        doc.tracks[3].clips = vec![clip(0, 55), clip(55, 145)];
        doc.separate_beats(&BTreeSet::from([3]), &cuts).unwrap();
        let marks = doc.tracks[3].clips.iter().filter_map(Clip::sync_point);
        assert_eq!(marks.collect::<Vec<_>>(), [20, 60, 170]);
        assert!(doc.tracks[3].clips.iter().any(|c| c.start == 55));
        // So has one that begins on the beat, whatever it had before.
        let mut doc = before.clone();
        doc.tracks[3].clips = vec![clip(0, 60), clip(60, 140)];
        doc.tracks[3].clips[1].props.sync = Some(doc.tracks[3].clips[1].offset + 30);
        doc.separate_beats(&BTreeSet::from([3]), &cuts).unwrap();
        let marks = doc.tracks[3].clips.iter().filter_map(Clip::sync_point);
        assert_eq!(marks.collect::<Vec<_>>(), [20, 60, 170]);
        // Clips of a group are cut, and keep having no sync point.
        let mut doc = before.clone();
        doc.group_clips(&BTreeSet::from([3]), 0..200, None).unwrap();
        doc.separate_beats(&BTreeSet::from([3]), &cuts).unwrap();
        assert_eq!(doc.tracks[3].clips.len(), 5);
        assert!(doc.tracks[3].clips.iter().all(|c| c.props.sync.is_none()));
        // With a lock on one of them, all tracks stay.
        let mut doc = before;
        doc.tracks[3].clips[0].props.lock.edit = true;
        let was = doc.clone();
        assert!(doc.separate_beats(&BTreeSet::from([0, 3]), &cuts).is_err());
        assert_eq!(doc, was);
        // Too many are refused before any is made.
        let most = (0..10_001).map(|at| (at, None)).collect();
        let error = doc.separate_beats(&BTreeSet::from([0]), &most).unwrap_err();
        assert!(error.to_string().contains("10000 is the most"), "{error}");
        assert_eq!(doc, was);
    }
    #[test]
    fn cuts_at_transients_keep_to_the_clip_the_range_and_the_limit() {
        let mut doc = session();
        doc.sample_rate = 1_000;
        // The recordings of the sides, with 20 ms as one sound.
        let sound = |all: &[u64]| {
            let all = all.iter().map(|&at| Transient { at, strength: 1. });
            vec![all.collect::<Vec<_>>()]
        };
        let found = BTreeMap::from([
            (
                0,
                vec![sound(&[1_000, 1_040, 1_080]), sound(&[1_155, 1_190])],
            ),
            (1, vec![sound(&[1_042, 1_083]), sound(&[1_150])]),
        ]);
        let at = |range: Range<u64>, ahead| {
            let cuts = doc.transient_cuts(&found, &range, ahead).unwrap();
            assert_eq!(cuts.get(&0), cuts.get(&1));
            cuts.get(&0).map_or(vec![], |c| c.iter().copied().collect())
        };
        assert_eq!(at(0..200, 0), [40, 80, 190]);
        assert_eq!(at(0..200, 10), [30, 70, 180]);
        assert_eq!(at(35..190, 10), [70]);
        assert_eq!(at(0..200, 60), [20]);
        assert_eq!(at(81..190, 0), Vec::<u64>::new());
        // One too many is refused before anything is cut.
        let mut long = Track::auxiliary("Hats".into());
        long.routing.auxiliary = false;
        long.clips = vec![clip(0, 30 * 20_000)];
        long.clips[0].offset = 0;
        doc.tracks.push(long);
        let hats = |count: u64| {
            let all = (0..count).map(|n| (n + 1) * 30).collect::<Vec<_>>();
            BTreeMap::from([(3, vec![sound(&all)])])
        };
        let most = doc.transient_cuts(&hats(10_000), &(0..600_000), 0);
        assert_eq!(most.unwrap()[&3].len(), 10_000);
        // As many as that in a clip group are cut in a moment.
        let cuts = doc.transient_cuts(&hats(10_000), &(0..600_000), 0).unwrap();
        let mut grouped = doc.clone();
        let hat = BTreeSet::from([3]);
        grouped.group_clips(&hat, 0..600_000, None).unwrap();
        let since = std::time::Instant::now();
        assert!(grouped.separate_at(&cuts).unwrap());
        assert!(since.elapsed() < std::time::Duration::from_secs(20));
        assert_eq!(grouped.tracks[3].clips.len(), 10_001);
        let more = doc.transient_cuts(&hats(10_001), &(0..600_000), 0);
        let error = more.unwrap_err().to_string();
        assert!(error.starts_with("Hats has 10001"), "{error}");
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
