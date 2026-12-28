//! Session-local clipboard. Save As can rebase paths, so only keep references
//! inside the document whose root supplied them.
use super::*;
use brotools_engine::Clip;

pub(super) enum Audio {
    /// One clip, or both sides of a stereo clip.
    Clip(Vec<Clip>),
    Range {
        frames: u64,
        lanes: Vec<Lane>,
    },
}
pub(super) struct Lane {
    /// Tracks below the first one.
    below: usize,
    /// Left or right side of a stereo track, or 0.
    side: u8,
    clips: Vec<Clip>,
}
fn side(track: &brotools_engine::Track) -> u8 {
    track.take.map_or(0, |t| t.side)
}

impl Audio {
    pub fn copy(doc: &Session, track: usize, index: usize) -> Result<Self> {
        let mut members = clip_members(doc, track, index)?;
        members.sort_by_key(|&i| doc.tracks[i].take.map(|v| v.side));
        let clips = members
            .iter()
            .map(|&i| doc.tracks[i].clips[index].clone())
            .collect();
        Ok(Self::Clip(clips))
    }
    pub fn range(
        doc: &Session,
        tracks: impl IntoIterator<Item = usize>,
        range: std::ops::Range<u64>,
    ) -> Result<Self> {
        let tracks = doc.linked(tracks);
        let first = *tracks.first().ok_or("select a range on audio tracks")?;
        let lanes = tracks.iter().map(|&i| {
            Ok(Lane {
                below: i - first,
                side: side(&doc.tracks[i]),
                clips: doc.copy_range(i, range.clone())?,
            })
        });
        Ok(Self::Range {
            frames: range.end - range.start,
            lanes: lanes.collect::<Result<_>>()?,
        })
    }
    /// The selected clips alone, without others that play between them.
    pub fn members(doc: &Session, area: &edits::Area) -> Result<Self> {
        let first = *area.tracks.first().ok_or("choose a clip")?;
        let lanes = area.tracks.iter().map(|&i| {
            let own = area.clips.iter().filter(|c| c.0 == i);
            let clips = own.map(|&(t, c)| {
                let mut clip = doc.tracks[t].clips[c].clone();
                clip.start -= area.range.start;
                clip
            });
            Lane {
                below: i - first,
                side: side(&doc.tracks[i]),
                clips: clips.collect(),
            }
        });
        Ok(Self::Range {
            frames: area.range.end - area.range.start,
            lanes: lanes.collect(),
        })
    }
    pub fn is_range(&self) -> bool {
        matches!(self, Self::Range { .. })
    }
    /// Puts a range in place of whatever plays there, silence included. Also
    /// says whether tracks between its own ones hold audio there.
    pub fn replace(&self, doc: &mut Session, track: usize, at: u64) -> Result<(tools::Span, bool)> {
        let Self::Range { frames, lanes } = self else {
            return Err("copy a range first".into());
        };
        let end = at.checked_add(*frames).ok_or("paste exceeds timeline")?;
        // A stereo track is pasted from its upper lane, whichever was clicked.
        let first = *doc
            .linked([track])
            .first()
            .ok_or("paste into an audio lane")?;
        let targets = lanes
            .iter()
            .map(|l| first + l.below)
            .collect::<std::collections::BTreeSet<_>>();
        let fits = lanes.iter().all(|l| {
            let track = doc.tracks.get(first + l.below);
            track.is_some_and(|t| side(t) == l.side)
        });
        // Auxiliaries and instruments drop out here, and lone sides gain a twin.
        if !fits || doc.linked(targets.iter().copied()) != targets {
            return Err("the tracks here do not match the copied ones".into());
        }
        doc.clear_range(&targets, at..end, false)?;
        let mut copies = lanes.iter().map(|l| l.clips.clone()).collect::<Vec<_>>();
        doc.renew_groups(copies.iter_mut().flatten())?;
        for (lane, clips) in lanes.iter().zip(copies) {
            let clips = clips.into_iter().map(|mut clip| {
                clip.start += at;
                clip
            });
            doc.tracks[first + lane.below].clips.extend(clips);
        }
        let mut span = tools::Span::new(first, at);
        span.extend(first + lanes.last().map_or(0, |l| l.below), end);
        let between = span.tracks().filter(|t| !targets.contains(t));
        let mut clips = between.flat_map(|t| &doc.tracks[t].clips);
        let mixed = clips.any(|c| c.start < end && at < c.start + c.frames);
        Ok((span, mixed))
    }
    /// A clip that stands for all that was just pasted, if they are one group.
    pub fn pasted(&self, doc: &Session, track: usize) -> Option<(usize, usize)> {
        let Self::Range { lanes, .. } = self else {
            return None;
        };
        let first = *doc.linked([track]).first()?;
        let lane = lanes.iter().find(|l| !l.clips.is_empty())?;
        let count = lanes.iter().map(|l| l.clips.len()).sum::<usize>();
        // Pasted clips come behind the others of their track.
        let one = (
            first + lane.below,
            doc.tracks[first + lane.below].clips.len() - 1,
        );
        let whole = doc.whole_clips(&brotools_engine::Clips::from([one])).ok()?;
        (whole.len() == count).then_some(one)
    }

    pub fn paste(&self, doc: &mut Session, destination: usize, at: u64) -> Result<(usize, usize)> {
        let Self::Clip(clips) = self else {
            return Err("copy a clip first".into());
        };
        let track = doc
            .tracks
            .get(destination)
            .ok_or("click the target audio lane")?;
        if track.routing.auxiliary || track.midi.is_some() {
            return Err("paste into an audio lane".into());
        }
        let mut tracks = vec![destination];
        if let Some(take) = track.take.filter(|t| t.side != 0) {
            let counterpart = brotools_engine::Take {
                side: 3 - take.side,
                ..take
            };
            let partner = doc
                .tracks
                .iter()
                .position(|t| t.take == Some(counterpart))
                .ok_or("missing linked channel")?;
            if take.side == 2 {
                tracks.insert(0, partner);
            } else {
                tracks.push(partner);
            }
        }
        if tracks.len() != clips.len() {
            return Err("match the source and target stereo layouts".into());
        }
        let selected = (destination, track.clips.len());
        let mut copies = clips.clone();
        doc.renew_groups(&mut copies)?;
        for (&i, mut clip) in tracks.iter().zip(copies) {
            at.checked_add(clip.frames)
                .ok_or("paste exceeds timeline")?;
            clip.start = at;
            doc.tracks[i].clips.push(clip);
        }
        Ok(selected)
    }
}
