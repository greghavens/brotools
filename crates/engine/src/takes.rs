//! Editable take lanes. All changes operate on native clip references.
use super::{Clip, Kind, Result, Session, Track, groups::Numbers};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
};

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

/// What a saved document has to keep about takes and playlists.
pub(super) fn validate(tracks: &[Track]) -> Result<()> {
    validate_lanes(tracks)?;
    crate::playlists::validate(tracks)
}
/// The part of it that also holds for the tracks as they play.
pub(super) fn validate_lanes(tracks: &[Track]) -> Result<()> {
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

/// Lanes that are not chosen. Nothing of them is heard, while a chosen one that is
/// muted still feeds its sends ahead of the fader. An open lane is always chosen.
/// Without a note of the choice it is what is open, or else the main lane.
pub(super) fn shut(tracks: &[Track]) -> Vec<bool> {
    let groups = |of: fn(&Track) -> bool| {
        let all = tracks.iter().filter(|t| !t.props.aside && of(t));
        all.filter_map(|t| t.take.map(|t| t.group))
            .collect::<HashSet<_>>()
    };
    let (open, noted) = (groups(|t| !t.mute), groups(|t| t.props.chosen));
    // Opened by other than a mute button or a choice, which note it.
    let stale = groups(|t| !t.mute && !t.props.chosen);
    let shut = |t: &Track| {
        let lane = t.take.filter(|_| t.mute);
        t.props.aside
            || lane.is_some_and(|l| {
                if noted.contains(&l.group) && !stale.contains(&l.group) {
                    !t.props.chosen
                } else {
                    l.lane != 0 || open.contains(&l.group)
                }
            })
    };
    tracks.iter().map(shut).collect()
}
impl Session {
    /// Which tracks are heard but for mutes: all except take lanes that are not
    /// chosen.
    pub fn chosen(&self) -> Vec<bool> {
        shut(&self.tracks).into_iter().map(|s| !s).collect()
    }
    /// Have just these be chosen, whatever their buttons say. An open lane is
    /// always chosen.
    pub fn choose(&mut self, chosen: &[bool]) {
        note(&mut self.tracks, chosen);
    }
    /// Note them, so that a mute that is only held or written does not choose.
    pub fn note_chosen(&mut self) {
        remember(&mut self.tracks);
    }
}
/// Note which lanes are chosen, so that mutes written into them do not change it.
pub(super) fn remember(tracks: &mut [Track]) {
    let chosen = shut(tracks).into_iter().map(|s| !s).collect::<Vec<_>>();
    note(tracks, &chosen);
}
/// A choice of just the main lane needs no note.
fn note(tracks: &mut [Track], chosen: &[bool]) {
    let all = tracks.iter().zip(chosen);
    let other = all.filter_map(|(t, &on)| t.take.filter(|l| on != (l.lane == 0)));
    let other = other.map(|l| l.group).collect::<HashSet<_>>();
    for (t, &on) in tracks.iter_mut().zip(chosen) {
        t.props.chosen = on && t.take.is_some_and(|l| other.contains(&l.group));
    }
}
/// Set mutes as their buttons do, which also choose between lanes: a lane that is
/// opened joins the open ones, or takes the place of a choice that is all muted. One
/// that is muted next to an open one is no longer chosen. Only the takes of the
/// tracks that were `pressed` are chosen from. Others that follow in a mix group
/// keep their choice.
pub(super) fn press(tracks: &mut [Track], mutes: &[(usize, bool)], pressed: &[usize]) {
    let own = pressed.iter().filter_map(|&i| Some(tracks[i].take?.group));
    let own = own.collect::<HashSet<_>>();
    let mut chosen = shut(tracks).into_iter().map(|s| !s).collect::<Vec<_>>();
    let open = |tracks: &[Track]| {
        let all = tracks.iter().filter(|t| !t.mute && !t.props.aside);
        let all = all.filter_map(|t| t.take);
        all.map(|l| l.group).collect::<HashSet<_>>()
    };
    let before = open(tracks);
    let turned = mutes.iter().filter(|&&(i, on)| tracks[i].mute != on);
    let turned = turned.copied().collect::<Vec<_>>();
    for &(i, on) in &turned {
        tracks[i].mute = on;
    }
    let now = open(tracks);
    let mut replaced = HashSet::new();
    for &(i, on) in &turned {
        let Some(lane) = tracks[i].take.filter(|l| own.contains(&l.group)) else {
            continue;
        };
        if on {
            chosen[i] = !now.contains(&lane.group);
        } else if !chosen[i] && !before.contains(&lane.group) {
            replaced.insert(lane.group);
        }
    }
    for (t, chosen) in tracks.iter().zip(&mut chosen) {
        let gone = t.mute && t.take.is_some_and(|l| replaced.contains(&l.group));
        *chosen = !t.props.aside && (!t.mute || *chosen && !gone);
    }
    note(tracks, &chosen);
}
/// Those lanes, if they have inserts, which are not built until the lane is
/// chosen. A key input may still listen to one.
pub(super) fn asleep(tracks: &[Track]) -> Vec<bool> {
    let keys = tracks.iter().flat_map(|t| &t.inserts);
    let keys = keys.filter_map(|i| i.key.as_ref()).collect::<HashSet<_>>();
    let asleep = |t: &Track| t.routing.shut && !t.inserts.is_empty() && !keys.contains(&t.name);
    tracks.iter().map(asleep).collect()
}

/// What new lanes must not repeat, kept up as they are added.
struct Branches {
    names: HashSet<String>,
    /// Highest lane of each group.
    lanes: BTreeMap<u32, u32>,
    numbers: Numbers,
    /// For copies of frozen audio.
    stamp: u64,
}
impl Branches {
    fn new(doc: &Session) -> Result<Self> {
        let mut lanes = BTreeMap::new();
        for take in doc.tracks.iter().filter_map(|t| t.take) {
            let last = lanes.entry(take.group).or_insert(take.lane);
            *last = take.lane.max(*last);
        }
        Ok(Self {
            names: doc.tracks.iter().map(|t| t.name.clone()).collect(),
            lanes,
            numbers: Numbers::new(doc),
            stamp: doc.free_stamp()?,
        })
    }
    fn add(
        &mut self,
        doc: &mut Session,
        index: usize,
        clips: Option<&[(usize, Vec<Clip>)]>,
    ) -> Result<()> {
        let source = doc.tracks.get(index).ok_or("unknown source track")?;
        if source.kind() != Kind::Audio {
            return Err("choose an audio track".into());
        }
        let last = self.lanes.last_key_value().map_or(0, |(g, _)| *g);
        let origin = match source.take {
            Some(take) => take,
            None => Take {
                group: last.checked_add(1).ok_or("take group limit")?,
                lane: 0,
                side: 0,
            },
        };
        let lane = self.lanes.entry(origin.group).or_insert(0);
        *lane = lane.checked_add(1).ok_or("take number limit")?;
        let lane = *lane;
        doc.tracks[index].take = Some(origin);
        let mut copies = Vec::<Track>::new();
        for (i, track) in doc.tracks.iter().enumerate() {
            if let Some(take) = track.take
                && (take.group, take.lane) == (origin.group, origin.lane)
            {
                let own = match clips {
                    Some(all) => {
                        let own = all.iter().find(|(t, _)| *t == i);
                        &own.ok_or("a side of the take is missing")?.1
                    }
                    None => &track.clips,
                };
                // Key inputs find their source by name, so no two may match.
                let name = format!("{} · Take {lane}", track.name);
                let more = (2..).map(|n| format!("{name} ({n})"));
                let mut names = std::iter::once(name.clone()).chain(more);
                let name = names.find(|n| !self.names.contains(n));
                let name = name.ok_or("track name limit")?;
                self.names.insert(name.clone());
                let mut props = track.props.clone();
                (props.mark, props.chosen, props.playlist) = Default::default();
                let mut copy = Track {
                    name,
                    props,
                    clips: own.clone(),
                    mute: true,
                    take: Some(Take { lane, ..take }),
                    ..track.clone()
                };
                match clips {
                    // Another recording is not what was frozen.
                    Some(_) => copy.frozen = None,
                    None => copy.restamp(&mut self.stamp)?,
                }
                copies.push(copy);
            }
        }
        self.numbers
            .renew(copies.iter_mut().flat_map(|t| &mut t.clips))?;
        doc.tracks.extend(copies);
        Ok(())
    }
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
                && !track.props.aside
            {
                track.mute = take.lane != chosen.lane;
                track.props.chosen = !track.mute;
            }
        }
        remember(&mut self.tracks);
        Ok(())
    }

    /// Branch current clips without making another recording or copying samples.
    pub fn duplicate_take(&mut self, index: usize) -> Result<()> {
        self.staged(|doc| {
            validate(&doc.tracks)?;
            Branches::new(doc)?.add(doc, index, None)?;
            doc.arrange();
            Ok(())
        })
    }
    /// The same with other clips, many at once. Each pass names every track it
    /// has clips for, so a split pair is there with both sides.
    pub fn add_takes(&mut self, passes: &[Vec<(usize, Vec<Clip>)>]) -> Result<()> {
        self.staged(|doc| {
            validate(&doc.tracks)?;
            let mut branches = Branches::new(doc)?;
            for pass in passes {
                for (track, _) in pass {
                    // One call adds both sides of a pair.
                    if doc.linked([*track]).first() == Some(track) {
                        branches.add(doc, *track, Some(pass))?;
                    }
                }
            }
            // The passes name tracks by their old places until here.
            doc.arrange();
            Ok(())
        })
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
        self.put_clips(edits)?;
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
