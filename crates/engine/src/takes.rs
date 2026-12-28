//! Editable take lanes. All changes operate on native clip references.
use super::{Clip, Result, Session, Track};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ops::Range};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Take {
    /// Session-local group, independent of track ordering and display names.
    pub group: u32,
    /// Zero denotes the comp destination.
    pub lane: u32,
    /// Zero denotes a single mono or interleaved lane. One and two form a pair.
    pub side: u8,
}

pub(super) fn validate(tracks: &[Track]) -> Result<()> {
    let mut groups = BTreeMap::<u32, BTreeMap<u32, u8>>::new();
    for track in tracks {
        let Some(take) = track.take else { continue };
        if take.group == 0 || take.side > 2 || track.routing.auxiliary || track.midi.is_some() {
            return Err("invalid audio take".into());
        }
        let mask = groups
            .entry(take.group)
            .or_default()
            .entry(take.lane)
            .or_default();
        let bit = 1 << take.side;
        if *mask & bit != 0 {
            return Err("duplicate take channel".into());
        }
        *mask |= bit;
    }
    for lanes in groups.values() {
        if !lanes.contains_key(&0) || lanes.values().any(|&mask| !matches!(mask, 1 | 6)) {
            return Err("missing main lane or incomplete stereo take".into());
        }
    }
    Ok(())
}

impl Session {
    /// Select a complete lane, retaining clip mute and original track controls.
    pub fn select_take(&mut self, index: usize) -> Result<()> {
        validate(&self.tracks)?;
        let chosen = self
            .tracks
            .get(index)
            .and_then(|t| t.take)
            .ok_or("choose a take lane")?;
        for track in &mut self.tracks {
            if let Some(take) = track.take
                && take.group == chosen.group
            {
                track.mute = take.lane != chosen.lane;
            }
        }
        Ok(())
    }

    /// Branch current clips without making another recording or copying samples.
    pub fn duplicate_take(&mut self, index: usize) -> Result<()> {
        self.staged(|doc| doc.branch_take(index, None))
    }
    /// The same with other clips. A split pair needs them for both sides.
    pub fn add_take(&mut self, index: usize, clips: &[(usize, Vec<Clip>)]) -> Result<()> {
        self.staged(|doc| doc.branch_take(index, Some(clips)))
    }
    fn branch_take(&mut self, index: usize, clips: Option<&[(usize, Vec<Clip>)]>) -> Result<()> {
        validate(&self.tracks)?;
        let source = self.tracks.get(index).ok_or("unknown source track")?;
        if source.routing.auxiliary || source.midi.is_some() {
            return Err("choose an audio track".into());
        }
        let group = match source.take {
            Some(t) => t.group,
            None => self
                .tracks
                .iter()
                .filter_map(|t| t.take.map(|v| v.group))
                .max()
                .unwrap_or_default()
                .checked_add(1)
                .ok_or("take group limit")?,
        };
        let lane = self
            .tracks
            .iter()
            .filter_map(|t| t.take.filter(|v| v.group == group).map(|v| v.lane))
            .max()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or("take number limit")?;
        let origin = source.take.unwrap_or(Take {
            group,
            lane: 0,
            side: 0,
        });
        self.tracks[index].take = Some(origin);
        let mut copies = Vec::<Track>::new();
        for (i, track) in self.tracks.iter().enumerate() {
            if let Some(take) = track.take
                && (take.group, take.lane) == (group, origin.lane)
            {
                let mut copy = track.clone();
                if let Some(all) = clips {
                    let own = all.iter().find(|(t, _)| *t == i);
                    copy.clips = own.ok_or("a side of the take is missing")?.1.clone();
                }
                // Key inputs find their source by name, so no two may match.
                let name = format!("{} · Take {lane}", track.name);
                let taken = |n: &str| self.tracks.iter().chain(&copies).any(|t| t.name == n);
                let more = (2..).map(|n| format!("{name} ({n})"));
                let mut names = std::iter::once(name.clone()).chain(more);
                copy.name = names.find(|n| !taken(n)).ok_or("track name limit")?;
                copy.mute = true;
                copy.take = Some(Take { lane, ..take });
                copies.push(copy);
            }
        }
        self.renew_groups(copies.iter_mut().flat_map(|t| &mut t.clips))?;
        self.tracks.extend(copies);
        Ok(())
    }

    /// Replace a half-open timeline selection on the main lane. Stage both
    /// sides before publication so an invalid second channel leaves no edit.
    pub fn comp_take(&mut self, index: usize, range: Range<u64>) -> Result<()> {
        validate(&self.tracks)?;
        let source = self
            .tracks
            .get(index)
            .and_then(|t| t.take)
            .filter(|t| t.lane != 0)
            .ok_or("choose an alternate take")?;
        if range.is_empty() {
            return Err("choose a positive comp range".into());
        }
        let mut edits = Vec::new();
        for track in &self.tracks {
            let Some(take) = track.take else { continue };
            if (take.group, take.lane) != (source.group, source.lane) {
                continue;
            }
            let (target, main) = self
                .tracks
                .iter()
                .enumerate()
                .find(|(_, t)| t.take == Some(Take { lane: 0, ..take }))
                .ok_or("main and alternate channel layouts differ")?;
            let mut replacement = Vec::new();
            let mut tail = Vec::new();
            for clip in &main.clips {
                if clip.overlaps(&range) {
                    clip.editable()?;
                }
                if let Some(before) = portion(clip, 0..range.start)? {
                    replacement.push(before);
                }
                if let Some(after) = portion(clip, range.end..u64::MAX)? {
                    tail.push(after);
                }
            }
            let kept = replacement.len();
            for clip in &track.clips {
                if let Some(mut piece) = portion(clip, range.clone())? {
                    // Groups of the alternate take stay with it.
                    piece.props.groups.clear();
                    piece.props.ungrouped.clear();
                    replacement.push(piece);
                }
            }
            if kept == replacement.len() {
                return Err("selection contains no alternate audio".into());
            }
            // Preserve source accumulation order within overlapping regions.
            // Retained main clips and inserted clips occupy disjoint intervals.
            replacement.extend(tail);
            edits.push((target, replacement));
        }
        for (target, clips) in edits {
            self.tracks[target].clips = clips;
        }
        Ok(())
    }
}

pub(crate) fn portion(clip: &Clip, range: Range<u64>) -> Result<Option<Clip>> {
    let start = clip.start.max(range.start);
    let end = clip
        .start
        .checked_add(clip.frames)
        .ok_or("take range overflow")?
        .min(range.end);
    if end <= start {
        return Ok(None);
    }
    let mut piece = clip.clone();
    piece.offset = clip
        .offset
        .checked_add(start - clip.start)
        .ok_or("take offset overflow")?;
    piece.start = start;
    piece.frames = end - start;
    Ok(Some(piece))
}
