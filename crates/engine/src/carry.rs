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
    /// What they leave closes up, and room is made where `Session::landing` says.
    pub shuffle: bool,
    /// Their automation goes along.
    pub follow: bool,
}
const APART: &str = "these tracks have no edge in common here";

impl Session {
    /// Does that with whole clips, all of it or nothing. Returns the clips at their new
    /// places, and what there was no place for of their automation.
    pub fn carry_clips(&mut self, clips: &Clips, how: &Carry) -> Result<(Clips, Missing)> {
        let whole = self.whole_clips(clips)?;
        self.check_carry(&whole, how)?;
        let mut out = Default::default();
        self.staged(|doc| {
            out = doc.carry_whole(&whole, how)?;
            Ok(())
        })?;
        Ok(out)
    }
    /// Whether every track can take what it gets.
    fn check_carry(&self, whole: &Clips, how: &Carry) -> Result<()> {
        let from = whole.iter().map(|c| c.0).collect::<BTreeSet<_>>();
        let mut targets = BTreeSet::new();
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
            // Tracks of older sessions do not say how wide they are.
            let wide = |t: &Track| match side(t) {
                0 => t.pan.map(|p| p.right.is_some()),
                _ => Some(true),
            };
            let both = wide(old).zip(wide(new)).filter(|_| !notes);
            match both.filter(|(a, b)| a != b) {
                Some((true, _)) => {
                    return Err(format!("this clip is stereo and {name} is a mono track").into());
                }
                Some(_) => {
                    return Err(format!("this clip is mono and {name} is a stereo track").into());
                }
                None if !notes && side(old) != side(new) => {
                    return Err("the two sides do not fit the tracks there".into());
                }
                None => {}
            }
            if !targets.insert(to) {
                return Err("two tracks cannot go to one".into());
            }
        }
        if self.linked(targets.iter().copied()) != targets {
            return Err("the two sides do not fit the tracks there".into());
        }
        Ok(())
    }
    fn carry_whole(&mut self, whole: &Clips, how: &Carry) -> Result<(Clips, Missing)> {
        let was = self.clone();
        let from = whole.iter().map(|c| c.0).collect::<BTreeSet<_>>();
        let own = |t: usize| whole.iter().filter(move |c| c.0 == t).copied();
        let gaps = match how.copy {
            true => BTreeMap::new(),
            false => self.take_off(whole, how)?,
        };
        let mut moves = ClipMoves::new();
        let mut apart = BTreeMap::new();
        for &t in &from {
            let mut by = how.by;
            if how.shuffle {
                let (to, first) = (how.onto[&t], was.clip_range(&own(t).collect())?.start);
                let want = first.saturating_add_signed(by);
                // What was ahead of it there has closed up by now.
                let gone = gaps.get(&to).into_iter().flatten();
                let gone = gone.map(|g| g.end.min(want).saturating_sub(g.start));
                let at = self.landing(to, want - gone.sum::<u64>(), true);
                by = i64::try_from(i128::from(at) - i128::from(first))?;
            }
            for (t, c) in own(t) {
                let group = was.tracks[t].clips[c].outer();
                if group.is_some_and(|g| *apart.entry(g).or_insert(by) != by) {
                    return Err(APART.into());
                }
                moves.insert((t, c), by);
            }
            let mut sides = was.linked([t]).into_iter();
            if sides.any(|s| moves.iter().any(|(c, m)| c.0 == s && *m != by)) {
                return Err(APART.into());
            }
        }
        // They move in time by themselves first, where nothing is in their way.
        let mut air = was.clone();
        let moved = match how.follow {
            true => was.carried(&moves),
            false => Moved::new(),
        };
        air.carry_automation(&moved)?;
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
            flight.extend(own(t).enumerate().map(|(n, c)| ((t, n), moves[&c])));
        }
        air.displace_block(&flight)?;
        let all = from.iter().flat_map(|&t| &air.tracks[t].clips);
        if all.clone().any(|c| c.end() > LATEST) {
            return Err("the clip would end beyond the longest timeline".into());
        }
        let mut pieces = Vec::new();
        for (t, all) in &moved {
            for (range, by) in all {
                let shifted = |at: u64| at.checked_add_signed(*by).ok_or("move exceeds timeline");
                let range = shifted(range.start)?..shifted(range.end)?;
                let new = air.copy_automation(*t, range.clone(), Moves::All)?;
                pieces.push((how.onto[t], range, new));
            }
        }
        let targets = from.iter().map(|t| how.onto[t]).collect::<BTreeSet<_>>();
        if how.shuffle {
            for lane in self.lanes(&targets)? {
                let Some(&t) = from.iter().find(|t| how.onto[t] == lane[0]) else {
                    continue;
                };
                let span =
                    air.clip_range(&flight.keys().filter(|c| c.0 == t).copied().collect())?;
                let (on, frames) = (BTreeSet::from([lane[0]]), span.end - span.start);
                if how.follow {
                    self.open_along(&on, span.start, frames)?;
                }
                self.make_room(&on, span.start, frames)?;
            }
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
        let mut made = Clips::new();
        for (t, row) in from.iter().zip(rows) {
            let (to, clips) = (how.onto[t], &mut self.tracks[how.onto[t]].clips);
            made.extend((clips.len()..clips.len() + row.len()).map(|c| (to, c)));
            clips.extend(row);
        }
        for lane in self.lanes(&targets)? {
            let block = made.iter().filter(|c| c.0 == lane[0]).map(|c| c.1);
            self.cover(&lane, &block.collect(), &BTreeSet::new())?;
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
    /// Takes clips off their tracks. Returns what closed up, by track.
    fn take_off(&mut self, whole: &Clips, how: &Carry) -> Result<BTreeMap<usize, Vec<Range<u64>>>> {
        for &(t, c) in whole {
            self.tracks[t].clips[c].editable()?;
        }
        let mut gaps = BTreeMap::new();
        if !how.shuffle {
            if how.follow {
                for (t, all) in self.carried(&whole.iter().map(|&c| (c, 0)).collect()) {
                    for (range, _) in all {
                        self.clear_automation(&BTreeSet::from([t]), range, Moves::All)?;
                    }
                }
            }
            for &(t, c) in whole.iter().rev() {
                self.tracks[t].clips.remove(c);
            }
            return Ok(gaps);
        }
        for lane in self.lanes(&whole.iter().map(|c| c.0).collect())? {
            let own = |t: usize| whole.iter().filter(move |c| c.0 == t);
            let spans = own(lane[0]).map(|&(t, c)| self.tracks[t].clips[c].span());
            let mut spans = spans.collect::<Vec<_>>();
            spans.sort_by_key(|s| (s.start, s.end));
            let mut all = Vec::<Range<u64>>::new();
            for span in spans {
                match all.last_mut().filter(|last| span.start <= last.end) {
                    Some(last) => last.end = last.end.max(span.end),
                    None => all.push(span),
                }
            }
            for &t in &lane {
                let mut others = self.tracks[t].clips.iter().enumerate();
                let hit = |(c, clip): (usize, &Clip)| {
                    !whole.contains(&(t, c)) && all.iter().any(|r| clip.overlaps(r))
                };
                if others.any(hit) {
                    return Err("Shuffle cannot take a clip that overlaps another".into());
                }
            }
            let on = BTreeSet::from([lane[0]]);
            for range in all.iter().rev() {
                if how.follow {
                    self.close_along(&on, range.clone())?;
                }
                self.clear_range(&on, range.clone(), true)?;
            }
            gaps.extend(lane.iter().map(|&t| (t, all.clone())));
        }
        Ok(gaps)
    }
}
