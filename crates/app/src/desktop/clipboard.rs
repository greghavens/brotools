//! Session-local clipboard. Save As can rebase paths, so only keep references
//! inside the document whose root supplied them.
use super::*;
use brotools_engine::Clip;

pub(super) struct Audio {
    clips: Vec<Clip>,
}

impl Audio {
    pub fn copy(doc: &Session, track: usize, index: usize) -> Result<Self> {
        let mut members = clip_members(doc, track, index)?;
        members.sort_by_key(|&i| doc.tracks[i].take.map(|v| v.side));
        let clips = members
            .iter()
            .map(|&i| doc.tracks[i].clips[index].clone())
            .collect();
        Ok(Self { clips })
    }

    pub fn paste(&self, doc: &mut Session, destination: usize, at: u64) -> Result<(usize, usize)> {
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
        if tracks.len() != self.clips.len() {
            return Err("match the source and target stereo layouts".into());
        }
        let selected = (destination, track.clips.len());
        for (&i, source) in tracks.iter().zip(&self.clips) {
            at.checked_add(source.frames)
                .ok_or("paste exceeds timeline")?;
            let mut clip = source.clone();
            clip.start = at;
            doc.tracks[i].clips.push(clip);
        }
        Ok(selected)
    }
}
