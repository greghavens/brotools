//! Clips that are dragged to other tracks, or copied there.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Where dragged clips go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carry {
    /// The track that each of theirs goes to, which can be the same.
    pub onto: BTreeMap<usize, usize>,
    /// How much later they play.
    pub by: i64,
    /// The old ones stay.
    pub copy: bool,
    /// They change their tracks and not their time.
    pub still: bool,
    /// What they leave closes up, and room is made where `Session::landing` says. That
    /// takes clips of one track, or of the two sides of a pair.
    pub shuffle: bool,
    /// Their automation goes along.
    pub follow: bool,
    /// Those of the clips that are stereo.
    pub wide: Clips,
}

#[derive(Clone, Copy)]
enum Width {
    Same,
    Split(usize),
    Join,
}
impl Session {
    /// Does that with whole clips, all of it or nothing. Returns the clips at their new
    /// places, and what there was no place for of their automation.
    pub fn carry_clips(&mut self, clips: &Clips, how: &Carry) -> Result<(Clips, Missing)> {
        let whole = self.whole_clips(clips)?;
        let width = self.check_carry(&whole, how)?;
        let mut out = Default::default();
        self.staged(|doc| {
            out = doc.carry_whole(&whole, how, width)?;
            Ok(())
        })?;
        Ok(out)
    }
    /// Whether every track can take what it gets.
    fn check_carry(&self, whole: &Clips, how: &Carry) -> Result<Width> {
        let from = whole.iter().map(|c| c.0).collect::<BTreeSet<_>>();
        let mut targets = BTreeSet::new();
        let mut width = Width::Same;
        let plain = |t: &Track| t.take.is_none_or(|take| take.side == 0) && t.kind() == Kind::Audio;
        let convertible = !how.shuffle
            && whole.iter().all(|&(t, c)| {
                let track = &self.tracks[t];
                plain(track)
                    && !track.clips[c].holds_notes()
                    && track.clips[c].props.groups.is_empty()
            });
        for &t in &from {
            let to = *how.onto.get(&t).ok_or("there is no track there")?;
            let (old, new) = (&self.tracks[t], self.tracks.get(to));
            let new = new.ok_or("there is no track there")?;
            let name = &new.name;
            old.thawed()?;
            new.thawed()?;
            if !self.is_shown(to) || self.is_folded(to) {
                return Err(format!("{name} is hidden. Show it first.").into());
            }
            let mut own = whole.iter().filter(|c| c.0 == t);
            let notes = own.any(|c| old.clips[c.1].holds_notes());
            if !(if notes {
                new.shows_note_clips()
            } else {
                new.kind() == Kind::Audio
            }) {
                return Err(format!("{name} does not show clips of this kind").into());
            }
            let side = |t: &Track| t.take.map_or(0, |t| t.side);
            if !notes && side(old) != side(new) {
                return Err("the two sides do not fit the tracks there".into());
            }
            // Tracks of older sessions do not say how wide they are.
            let wide = new.pan.map(|p| p.right.is_some());
            if let Some(wide) = wide.filter(|_| !notes && side(new) == 0)
                && whole
                    .iter()
                    .any(|c| c.0 == t && how.wide.contains(c) != wide)
            {
                if convertible && from.len() == 1 && whole.is_subset(&how.wide) && !wide {
                    let other = (to + 1..self.tracks.len())
                        .find(|&i| self.is_shown(i) && !self.is_folded(i))
                        .ok_or("a stereo clip needs two mono tracks")?;
                    let right = &self.tracks[other];
                    right.thawed()?;
                    if !plain(right)
                        || !right.pan.is_some_and(|p| p.right.is_none())
                        || from.contains(&other)
                    {
                        return Err("a stereo clip needs two mono tracks".into());
                    }
                    targets.insert(other);
                    width = Width::Split(other);
                } else if convertible
                    && wide
                    && from.len() == 2
                    && whole.is_disjoint(&how.wide)
                    && from.iter().all(|t| how.onto.get(t) == Some(&to))
                {
                    width = Width::Join;
                } else {
                    let (clip, track) = if wide {
                        ("mono", "stereo")
                    } else {
                        ("stereo", "mono")
                    };
                    return Err(format!("this clip is {clip} and {name} is a {track} track").into());
                }
            }
            if !targets.insert(to) && !matches!(width, Width::Join) {
                return Err("two tracks cannot go to one".into());
            }
        }
        if self.linked(targets.iter().copied()) != targets {
            return Err("the two sides do not fit the tracks there".into());
        }
        Ok(width)
    }
    fn carry_whole(
        &mut self,
        whole: &Clips,
        how: &Carry,
        width: Width,
    ) -> Result<(Clips, Missing)> {
        let was = self.clone();
        let from = whole.iter().map(|c| c.0).collect::<BTreeSet<_>>();
        let own = |t: usize| whole.iter().filter(move |c| c.0 == t).copied();
        let still = was.carried(&whole.iter().map(|&c| (c, 0)).collect());
        let (by, block) = match how.shuffle {
            true => self.close_up(whole, &still, how)?,
            false => {
                let block = was.clip_range(whole)?;
                if !how.copy {
                    self.take_off(whole, &still, how.follow)?;
                }
                (how.by, block)
            }
        };
        let shifted = |at: u64| at.checked_add_signed(by).ok_or("move exceeds the timeline");
        // They move in time by themselves, where nothing is in their way.
        let mut air = was.clone();
        let mut flight = ClipMoves::new();
        for &t in &from {
            let clips = &mut air.tracks[t].clips;
            *clips = own(t)
                .map(|(_, c)| was.tracks[t].clips[c].clone())
                .collect();
            if how.copy {
                clips
                    .iter_mut()
                    .for_each(|c| c.props.lock = Lock::default());
            }
            flight.extend((0..clips.len()).map(|n| ((t, n), by)));
        }
        air.displace_block(&flight)?;
        // Notes take as long as they do at the tempo there, and their automation too.
        let score = midi::Score::compile(&was)?;
        let noted = |t: usize| own(t).any(|c| was.tracks[t].clips[c.1].holds_notes());
        let notes = still.iter().filter(|(t, _)| noted(**t));
        let notes = notes.flat_map(|(_, all)| all.iter().map(|(range, _)| range));
        let notes = notes
            .cloned()
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end));
        let pass = match &notes {
            Some(range) => {
                let of = was.note_range(range)?;
                let all = was.note_passes(&of, shifted(range.start)?, 1, true)?;
                Some((range.start, of, *all.first().ok_or("no place for them")?))
            }
            None => None,
        };
        let place = |t: usize, range: &Range<u64>| match pass.as_ref().filter(|_| noted(t)) {
            Some((start, of, pass)) => {
                let part = was.note_range(range)?;
                pass.part(&score, of, &part, range.start - start)
            }
            None => Ok(shifted(range.start)?..shifted(range.end)?),
        };
        let mut ends = Vec::new();
        for clip in from.iter().flat_map(|&t| &air.tracks[t].clips) {
            let mut clip = clip.clone();
            clip.settle_ticks(&score)?;
            ends.push(clip.end());
        }
        let end = ends.into_iter().max().unwrap_or(0);
        let mut pieces = Vec::new();
        for (&t, all) in still.iter().filter(|_| how.follow) {
            for (range, _) in all {
                let mut new = was.copy_automation(t, range.clone(), Moves::All)?;
                let to = place(t, range)?;
                if noted(t) {
                    new = new.fitted_at(&score, &was.beats_of(range)?, to.clone())?;
                }
                pieces.push((how.onto[&t], to, new));
            }
        }
        let mut targets = from.iter().map(|t| how.onto[t]).collect::<BTreeSet<_>>();
        match width {
            Width::Same => (),
            Width::Split(right) => {
                targets.insert(right);
                pieces.extend_from_within(..);
                let half = pieces.len() / 2;
                for piece in &mut pieces[half..] {
                    piece.0 = right;
                }
            }
            Width::Join => {
                let half = pieces.len() / 2;
                if pieces[..half] != pieces[half..] {
                    return Err("the two sides have different automation. Turn off Automation Follows Edit first".into());
                }
                pieces.truncate(half);
            }
        }
        if how.shuffle
            && let Some((&t, &to)) = from.first().zip(targets.first())
        {
            let room = place(t, &block)?;
            let grouped = |c: (usize, usize)| !was.tracks[t].clips[c.1].props.groups.is_empty();
            if noted(t) && own(t).any(grouped) && room.end - room.start != block.end - block.start {
                // Where such a group ends is known only once it is there.
                const WHY: &str = "Shuffle cannot take a group of MIDI clips to another tempo. \
                                   Ungroup it or use another edit mode.";
                return Err(WHY.into());
            }
            let (on, frames) = (BTreeSet::from([to]), room.end.max(end) - room.start);
            if how.follow {
                self.open_along(&on, room.start, frames)?;
            }
            self.make_room(&on, room.start, frames)?;
        }
        let mut rows = Vec::new();
        for &t in &from {
            rows.push(std::mem::take(&mut air.tracks[t].clips));
        }
        if how.copy {
            self.renew_groups(rows.iter_mut().flatten())?;
            for (&t, row) in from.iter().zip(&mut rows) {
                for (new, (_, c)) in row.iter_mut().zip(own(t)) {
                    new.props.lock = was.tracks[t].clips[c].props.lock;
                    // A copy is not the clip that it was made of.
                    new.props.mark = Default::default();
                }
            }
        }
        let mut destinations = from.iter().map(|t| how.onto[t]).collect::<Vec<_>>();
        match width {
            Width::Same => (),
            Width::Split(right) => {
                let mut others = Vec::new();
                for clip in &mut rows[0] {
                    let [mut l, mut r] = clip.halves();
                    if clip.right.is_none() {
                        l.props.channel = Some(0);
                        r.props.channel = Some(1);
                    }
                    *clip = l;
                    others.push(r);
                }
                rows.push(others);
                destinations.push(right);
            }
            Width::Join => {
                let right = rows.pop().unwrap();
                const WHY: &str = "choose matching left and right clips for a stereo track";
                if rows[0].len() != right.len() {
                    return Err(WHY.into());
                }
                for (l, r) in rows[0].iter_mut().zip(right) {
                    let joined = l.with_side(&r).ok_or(WHY)?;
                    if joined.right.is_none() && l.props.channel != Some(0) {
                        return Err(WHY.into());
                    }
                    *l = joined;
                }
                destinations.pop();
            }
        }
        let mut made = Clips::new();
        for (to, row) in destinations.into_iter().zip(rows) {
            let clips = &mut self.tracks[to].clips;
            made.extend((clips.len()..clips.len() + row.len()).map(|c| (to, c)));
            clips.extend(row);
        }
        for lane in self.lanes(&targets)? {
            let block = made.iter().filter(|c| c.0 == lane[0]).map(|c| c.1);
            self.cover(&lane, &block.collect(), &BTreeSet::new())?;
        }
        let mut all = targets.iter().flat_map(|&t| &self.tracks[t].clips);
        if end > LATEST || all.any(|c| c.end() > LATEST) {
            return Err("clips would end beyond the longest timeline".into());
        }
        let missing = pieces
            .iter()
            .map(|(t, _, new)| new.missing(&self.tracks[*t]));
        let missing = missing.fold(Missing::default(), |all, own| all | own);
        let pieces = pieces.iter().map(|(t, at, new)| (*t, at.clone(), new));
        let pieces = pieces.collect::<Vec<_>>();
        if !pieces.is_empty() {
            self.paste_pieces(&pieces)?;
        }
        Ok((made, missing))
    }
    /// Takes clips off their tracks, with their automation.
    fn take_off(&mut self, whole: &Clips, still: &Moved, follow: bool) -> Result<()> {
        for &(t, c) in whole {
            self.tracks[t].clips[c].editable()?;
        }
        for (&t, all) in still.iter().filter(|_| follow) {
            for (range, _) in all {
                self.clear_automation(&BTreeSet::from([t]), range.clone(), Moves::All)?;
            }
        }
        for &(t, c) in whole.iter().rev() {
            self.tracks[t].clips.remove(c);
        }
        Ok(())
    }
    /// Takes the stretch of these clips out of their track, unless they are copied.
    /// Returns how far they move to the edge that is nearest, and the stretch.
    fn close_up(&mut self, whole: &Clips, still: &Moved, how: &Carry) -> Result<(i64, Range<u64>)> {
        let lanes = self.lanes(&whole.iter().map(|c| c.0).collect())?;
        let [lane] = &lanes[..] else {
            return Err(
                "Shuffle moves clips of one track at a time. Use another edit mode.".into(),
            );
        };
        // One stretch on both sides, with nothing else in it.
        let mut block = self.clip_range(whole)?;
        for (range, _) in lane.iter().filter_map(|t| still.get(t)).flatten() {
            block = block.start.min(range.start)..block.end.max(range.end);
        }
        let mut others = lane.iter().flat_map(|&t| {
            let clips = self.tracks[t].clips.iter().enumerate();
            clips.filter(move |(c, _)| !whole.contains(&(t, *c)))
        });
        if others.any(|(_, clip)| clip.overlaps(&block)) {
            return Err("Shuffle cannot take clips that others overlap or lie between".into());
        }
        let to = how.onto[&lane[0]];
        let mut want = block.start.saturating_add_signed(how.by);
        if !how.copy {
            for &(t, c) in whole {
                self.tracks[t].clips[c].editable()?;
            }
            // What follows comes earlier, up to the first lock on either side.
            let stops = lane.iter();
            let stops = stops.map(|&t| ranges::stop(&self.tracks[t].clips, block.end));
            let stop = stops.min().unwrap_or(u64::MAX);
            let on = BTreeSet::from([lane[0]]);
            if how.follow {
                self.close_along(&on, block.clone())?;
            }
            self.clear_range(&on, block.clone(), true)?;
            if lane.contains(&to) && block.start < want && want < stop {
                want = want.max(block.end) - (block.end - block.start);
            }
        }
        let at = self.landing(to, want, true);
        if self
            .linked([to])
            .iter()
            .any(|&t| self.landing(t, want, true) != at)
        {
            return Err("the two tracks have no edge in common here".into());
        }
        if how.still && at != want {
            return Err("no clip on this track begins or ends at this time".into());
        }
        let by = i64::try_from(i128::from(at) - i128::from(block.start))?;
        Ok((by, block))
    }
}
