//! Moving clips in time and copying stretches of it.
//! A moved clip covers what it lands on. What lies below stays in the session.
use super::*;
use groups::{MAX_COPIES, Numbers, Object};
use midi::{Grid, Score};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// What selected clips are moved up against. Frames are timeline positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snap {
    /// End of the clip ahead of the selection, on each track.
    Previous,
    /// Start of the clip behind the selection, on each track.
    Next,
    Start(u64),
    /// The first clip's sync point, or its start without one.
    Sync(u64),
    End(u64),
}

/// How far each clip moves.
pub type ClipMoves = BTreeMap<(usize, usize), i64>;

fn between(from: u64, to: u64) -> Result<i64> {
    let by = i128::from(to) - i128::from(from);
    i64::try_from(by).map_err(|_| "move exceeds the timeline".into())
}

impl Session {
    /// Where the session ends. What frozen tracks hold counts as well.
    pub fn end(&self) -> Result<u64> {
        let last = self.tracks.iter().map(Track::last).max().unwrap_or(0);
        let least = self.minimum_frames.unwrap_or(0);
        let video = self
            .video
            .iter()
            .flat_map(|v| v.shots())
            .map(|s| s.end(self.sample_rate))
            .max()
            .unwrap_or(0);
        Ok(last.max(least).max(video).max(Score::compile(self)?.end))
    }
    /// Move clips by their own distance each. Expects complete groups.
    pub(super) fn displace(&mut self, moves: &ClipMoves) -> Result<()> {
        self.displace_as(moves, false)
    }
    /// The same for clips that move as one. Clips of notes among them stay as far apart
    /// as they are, at any tempo.
    pub(super) fn displace_block(&mut self, moves: &ClipMoves) -> Result<()> {
        self.staged(|doc| {
            doc.displace(moves)?;
            doc.carry_notes(moves.iter().map(|(&at, &by)| (at, (None, by))))
        })
    }
    /// Gives clips of notes with one key the distance in ticks of the first of them.
    fn carry_notes(
        &mut self,
        moved: impl Iterator<Item = ((usize, usize), (Option<groups::Key>, i64))>,
    ) -> Result<()> {
        let mut units = BTreeMap::<_, Vec<(u64, i128, (usize, usize))>>::new();
        let mut score = None;
        for ((t, c), key) in moved.filter(|m| m.1.1 != 0) {
            let clip = &self.tracks[t].clips[c];
            if clip.holds_notes() {
                if score.is_none() {
                    score = Some(Score::compile(self)?);
                }
                let from = score.as_ref().map(|s| clip.first_tick(s)).transpose()?;
                if let Some(from) = from.flatten() {
                    units
                        .entry(key)
                        .or_default()
                        .push((clip.start, from, (t, c)));
                }
            }
        }
        for unit in units.into_values() {
            let Some((&(start, from, _), score)) = unit.iter().min().zip(score.as_ref()) else {
                continue;
            };
            let by = i128::from(score.tick_at_frame(start)?) - from;
            for (_, _, (t, c)) in unit {
                self.tracks[t].clips[c].carry(by);
            }
        }
        Ok(())
    }
    /// The same for Quantize, which can be taken back later.
    pub(super) fn displace_noted(&mut self, moves: &ClipMoves) -> Result<()> {
        self.displace_as(moves, true)
    }
    fn displace_as(&mut self, moves: &ClipMoves, noted: bool) -> Result<()> {
        self.staged(|doc| {
            let mut tracks = BTreeSet::new();
            // Each clip group is one.
            let keys = moves.iter().filter_map(|(&(t, c), &by)| {
                let key = doc.tracks[t].clips[c].outer()?;
                Some(((t, c), (Some(key), by)))
            });
            let keys = keys.collect::<Vec<_>>();
            for (&(t, c), &by) in moves.iter().filter(|m| *m.1 != 0) {
                let clip = &mut doc.tracks[t].clips[c];
                clip.movable()?;
                let start = clip.start.checked_add_signed(by);
                clip.start = start.ok_or("clips cannot start before the session")?;
                let end = clip.start.checked_add(clip.frames);
                end.ok_or("clips exceed the timeline")?;
                if noted {
                    clip.props.moved = clip.props.moved.saturating_add(by);
                }
                tracks.insert(t);
            }
            doc.carry_notes(keys.into_iter())?;
            for lane in doc.lanes(&tracks)? {
                let row = moves.range((lane[0], 0)..(lane[0] + 1, 0));
                let mut blocks = BTreeMap::<i64, BTreeSet<usize>>::new();
                for (&(_, c), &by) in row.filter(|m| *m.1 != 0) {
                    blocks.entry(by).or_default().insert(c);
                }
                let clips = &doc.tracks[lane[0]].clips;
                let first = |b: &BTreeSet<usize>| b.iter().map(|&c| clips[c].start).min();
                let mut blocks = blocks.into_values().collect::<Vec<_>>();
                blocks.sort_by_key(first);
                for block in blocks {
                    doc.cover(&lane, &block, &BTreeSet::new())?;
                }
            }
            Ok(())
        })
    }
    /// Move whole clips by this many frames, earlier or later.
    pub fn nudge_clips(&mut self, clips: &Clips, by: i64) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        self.displace_block(&whole.into_iter().map(|c| (c, by)).collect())
    }
    /// Plays another part of their recordings, this many frames later in them or earlier, and
    /// leaves the clips where they are, with their fades. `length` is how much there is.
    pub fn slip_clips(
        &mut self,
        clips: &Clips,
        by: i64,
        length: impl Fn(&Clip) -> u64,
    ) -> Result<()> {
        let all = self.whole_clips(clips)?;
        for &own in &all {
            let clip = self.clip(own)?;
            if clip.holds_notes() {
                return Err("clips of notes are not slipped. Move their notes instead".into());
            }
            if clip.props.warp.is_some() {
                return Err("this clip has warp markers. Move those instead".into());
            }
        }
        self.staged(|doc| {
            for (t, c) in all {
                doc.tracks[t].thawed()?;
                let clip = &mut doc.tracks[t].clips[c];
                clip.movable()?;
                let long = length(clip);
                let most = long.saturating_sub(clip.frames);
                let offset = clip.offset.checked_add_signed(by);
                let offset = offset.filter(|o| *o <= most);
                let offset = offset.ok_or("the recording goes no further than that")?;
                let corners = clip.corners();
                clip.fades = clip.fades.and_then(|f| clip.seen_fades(f));
                clip.offset = offset;
                if let Some(fades) = &mut clip.fades {
                    // Of a ramp that is cut off, the hidden part needs its place as well.
                    let shift = |at: u64| at.checked_add_signed(by).filter(|a| *a <= long);
                    let ends = shift(fades.first).zip(shift(fades.end));
                    (fades.first, fades.end) = ends.ok_or("the fades leave the recording")?;
                }
                clip.put_corners(&corners)?;
            }
            Ok(())
        })
    }
    /// Move everything in a range, cutting clips at its ends. Returns where
    /// the range is now.
    pub fn shift_range(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        by: i64,
    ) -> Result<Range<u64>> {
        let to = |at: u64| at.checked_add_signed(by).ok_or("shift leaves the session");
        let moved = to(range.start)?..to(range.end)?;
        self.staged(|doc| {
            doc.separate_range(tracks, range.clone())?;
            let mut inside = BTreeMap::new();
            for t in doc.lanes(tracks)?.into_iter().flatten() {
                for (c, clip) in doc.tracks[t].clips.iter().enumerate() {
                    if range.start <= clip.start && clip.end() <= range.end {
                        inside.insert((t, c), by);
                    }
                }
            }
            if inside.is_empty() {
                return Err("select clips to shift".into());
            }
            doc.displace_block(&inside)
        })?;
        Ok(moved)
    }
    /// Distance to leave between selected objects on each track, in frames.
    pub fn spacing_moves(&self, clips: &Clips, gap: u64) -> Result<ClipMoves> {
        let mut units = Vec::new();
        for members in self.objects(clips)?.into_values() {
            units.push((self.clip_range(&members)?, members));
        }
        units.sort_by_key(|(span, members)| (span.start, members.first().copied()));
        let mut ends = BTreeMap::<usize, u64>::new();
        let mut moves = ClipMoves::new();
        let mut paired = false;
        for (span, members) in units {
            let mut target = None;
            for &at in &members {
                if let Some(end) = ends.get(&at.0) {
                    paired = true;
                    let offset = self.clip(at)?.start - span.start;
                    let next = end
                        .checked_add(gap)
                        .ok_or("gap exceeds the timeline")?
                        .saturating_sub(offset);
                    target = Some(next.max(target.unwrap_or(0)));
                }
            }
            let by = between(span.start, target.unwrap_or(span.start))?;
            let mut own = BTreeMap::<usize, u64>::new();
            for at in members {
                let end = self
                    .clip(at)?
                    .end()
                    .checked_add_signed(by)
                    .ok_or("clips exceed the timeline")?;
                own.entry(at.0)
                    .and_modify(|v| *v = (*v).max(end))
                    .or_insert(end);
                moves.insert(at, by);
            }
            ends.extend(own);
        }
        if !paired {
            return Err("select at least two clips on the same track".into());
        }
        Ok(moves)
    }
    pub fn space_clips(&mut self, clips: &Clips, gap: u64) -> Result<()> {
        self.displace(&self.spacing_moves(clips, gap)?)
    }
    /// Move a selection as a block, up against a neighbour or a position.
    pub fn snap_clips(&mut self, clips: &Clips, to: Snap) -> Result<()> {
        self.displace_block(&self.snap_moves(clips, to)?)
    }
    /// How far that moves each clip.
    pub fn snap_moves(&self, clips: &Clips, to: Snap) -> Result<ClipMoves> {
        let whole = self.whole_clips(clips)?;
        let span = self.clip_range(&whole)?;
        let all = match to {
            Snap::Start(at) => Some(between(span.start, at)?),
            Snap::End(at) => Some(between(span.end, at)?),
            Snap::Sync(at) => {
                let mut sync = None;
                for &c in &whole {
                    let clip = self.clip(c)?;
                    if clip.start == span.start {
                        sync = sync.or(clip.sync_point());
                    }
                }
                Some(between(sync.unwrap_or(span.start), at)?)
            }
            Snap::Previous | Snap::Next => None,
        };
        let mut moves = BTreeMap::new();
        let mut held = BTreeMap::new();
        for lane in self.lanes(&whole.iter().map(|c| c.0).collect())? {
            let own = whole.iter().filter(|c| c.0 == lane[0]);
            let own = own.map(|c| c.1).collect::<BTreeSet<_>>();
            let row = &self.tracks[lane[0]];
            let by = if let Some(by) = all {
                by
            } else {
                let own = own.iter().map(|&c| (lane[0], c)).collect();
                let span = self.clip_range(&own)?;
                let rest = row.clips.iter().enumerate();
                let rest = rest.filter(|(c, _)| !own.contains(&(lane[0], *c)));
                let rest = rest.map(|(_, c)| c.span());
                if to == Snap::Previous {
                    let near = rest.filter(|s| s.start < span.start);
                    let near = near.max_by_key(|s| (s.start, s.end));
                    let near = near.ok_or_else(|| format!("no earlier clip on {}", row.name))?;
                    between(span.start, near.end)?
                } else {
                    let near = rest.map(|s| s.start).filter(|s| *s > span.start).min();
                    let near = near.ok_or_else(|| format!("no later clip on {}", row.name))?;
                    between(span.end, near)?
                }
            };
            for t in lane {
                for &c in &own {
                    if let Some(key) = self.tracks[t].clips[c].outer()
                        && *held.entry(key).or_insert(by) != by
                    {
                        return Err("the tracks of the clip group would move apart".into());
                    }
                    moves.insert((t, c), by);
                }
            }
        }
        Ok(moves)
    }
    /// Move each clip to the nearest line of the grid, by its sync point if it
    /// has one.
    pub fn quantize_clips(&mut self, clips: &Clips, grid: Grid) -> Result<()> {
        self.displace_noted(&self.grid_moves(clips, grid)?)
    }
    /// How far that moves each clip.
    pub fn grid_moves(&self, clips: &Clips, grid: Grid) -> Result<ClipMoves> {
        if grid == Grid::Slip {
            return Err("choose a grid value first".into());
        }
        let score = Score::compile(self)?;
        self.moves_to(clips, |at, _| Ok(score.snap(at, self.sample_rate, grid)))
    }
    /// How far each clip goes if this says where its start or sync point goes,
    /// which has so many frames ahead of it.
    pub(super) fn moves_to(
        &self,
        clips: &Clips,
        mut to: impl FnMut(u64, u64) -> Result<u64>,
    ) -> Result<ClipMoves> {
        let mut moves = BTreeMap::new();
        for (object, members) in self.objects(clips)? {
            let start = self.clip_range(&members)?.start;
            let mut at = start;
            if matches!(object, Object::Clip(..)) {
                for &c in &members {
                    at = self.clip(c)?.sync_point().unwrap_or(at);
                }
            }
            let by = between(at, to(at, at - start)?)?;
            moves.extend(members.into_iter().map(|c| (c, by)));
        }
        Ok(moves)
    }

    /// Lay copies of a range behind it, in place of what plays there. With
    /// `shuffle` later clips make room. Returns the range of the copies.
    pub fn repeat_range(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        times: u32,
        shuffle: bool,
    ) -> Result<Range<u64>> {
        if range.is_empty() || times == 0 {
            return Err("select a range and repeat it at least once".into());
        }
        let length = range.end - range.start;
        let end = length.checked_mul(times.into());
        let end = end.and_then(|n| range.end.checked_add(n));
        let after = range.end..end.ok_or("repeats exceed the timeline")?;
        self.staged(|doc| {
            let mut copies = Vec::new();
            for t in doc.lanes(tracks)?.into_iter().flatten() {
                copies.push((t, doc.copy_range(t, range.clone())?));
            }
            let count = copies.iter().map(|c| c.1.len() as u64).sum::<u64>();
            if count == 0 {
                return Err("select clips to repeat".into());
            }
            if count.saturating_mul(times.into()) > MAX_COPIES {
                return Err("too many repeats".into());
            }
            if shuffle {
                doc.make_room(tracks, after.start, after.end - after.start)?;
            } else {
                doc.clear_range(tracks, after.clone(), false)?;
            }
            let mut numbers = Numbers::new(doc);
            for n in 0..u64::from(times) {
                let mut pass = copies.clone();
                numbers.renew(pass.iter_mut().flat_map(|c| &mut c.1))?;
                for (t, clips) in pass {
                    doc.tracks[t].clips.extend(clips.into_iter().map(|mut c| {
                        c.start += after.start + n * length;
                        c
                    }));
                }
            }
            Ok(after)
        })
    }
    /// Silence a range. With `shuffle` it is new time, and everything from its
    /// start on moves later. Returns whether anything changed.
    pub fn insert_silence(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        shuffle: bool,
    ) -> Result<bool> {
        if !shuffle {
            return self.clear_range(tracks, range, false);
        }
        if range.is_empty() {
            return Err("select a range first".into());
        }
        self.staged(|doc| doc.make_room(tracks, range.start, range.end - range.start))
    }
}
