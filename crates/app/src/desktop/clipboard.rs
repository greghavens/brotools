//! Session-local clipboard. Save As can rebase paths, so only keep references
//! inside the document whose root supplied them.
use super::*;
use brotools_engine::{Clip, Clips};
use std::collections::BTreeSet;

pub(super) enum Audio {
    /// One clip, or both sides of a stereo clip.
    Clip(Vec<Clip>),
    Range {
        frames: u64,
        lanes: Vec<Lane>,
        /// No other audio track lay between them.
        dense: bool,
    },
}
pub(super) struct Lane {
    /// The track it came from.
    name: String,
    /// Left or right side of a stereo track, or 0.
    side: u8,
    clips: Vec<Clip>,
}
/// What a pasted range took the place of.
pub(super) struct Pasted {
    /// Selects the same again, if any selection does.
    pub span: Option<tools::Span>,
    /// A clip that stands for all that was pasted, if they are one group.
    pub clip: Option<(usize, usize)>,
}
/// The audio tracks that show, from this one on.
fn below(doc: &Session, first: usize) -> impl Iterator<Item = usize> {
    let all = first..doc.tracks.len();
    all.filter(|&i| !board::reach(doc, [i]).is_empty())
}
fn dense(doc: &Session, tracks: &BTreeSet<usize>) -> bool {
    let first = tracks.first().copied().unwrap_or_default();
    below(doc, first)
        .take(tracks.len())
        .eq(tracks.iter().copied())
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
        if tracks.is_empty() {
            return Err("select a range on audio tracks".into());
        }
        let lanes = tracks.iter().map(|&i| {
            Ok(Lane {
                name: doc.tracks[i].name.clone(),
                side: side(&doc.tracks[i]),
                clips: doc.copy_range(i, range.clone())?,
            })
        });
        Ok(Self::Range {
            frames: range.end - range.start,
            lanes: lanes.collect::<Result<_>>()?,
            dense: dense(doc, &tracks),
        })
    }
    /// The selected clips alone, without others that play between them.
    pub fn members(doc: &Session, area: &edits::Area) -> Result<Self> {
        if area.tracks.is_empty() {
            return Err("choose a clip".into());
        }
        let lanes = area.tracks.iter().map(|&i| {
            let own = area.clips.iter().filter(|c| c.0 == i);
            let clips = own.map(|&(t, c)| {
                let mut clip = doc.tracks[t].clips[c].clone();
                clip.start -= area.range.start;
                clip
            });
            Lane {
                name: doc.tracks[i].name.clone(),
                side: side(&doc.tracks[i]),
                clips: clips.collect(),
            }
        });
        Ok(Self::Range {
            frames: area.range.end - area.range.start,
            lanes: lanes.collect(),
            dense: dense(doc, &area.tracks),
        })
    }
    pub fn is_range(&self) -> bool {
        matches!(self, Self::Range { .. })
    }
    /// The tracks that the lanes go to: the edit group of this track if it
    /// has as many, this track and the ones below it, or the tracks that the
    /// lanes came from.
    fn targets(&self, doc: &Session, track: usize) -> Result<BTreeSet<usize>> {
        let Self::Range { lanes, dense, .. } = self else {
            return Err("copy a range first".into());
        };
        let own = board::reach(doc, [track]);
        // A stereo track is pasted from its upper lane, whichever was clicked.
        let first = doc.linked([track]).first().copied();
        let first = first.filter(|i| own.contains(i));
        let first = first.ok_or("paste into an audio lane")?;
        let targets = match own.len() == lanes.len() {
            true => own,
            false if *dense => below(doc, first).take(lanes.len()).collect(),
            false => {
                let named = |name: &String| {
                    let mut all = doc.tracks.iter().enumerate();
                    let mut all = all.by_ref().filter(|(_, t)| t.name == *name);
                    let one = all.next().filter(|_| all.next().is_none())?.0;
                    (!board::reach(doc, [one]).is_empty()).then_some(one)
                };
                let old = lanes.iter().map(|l| named(&l.name));
                let old = old.collect::<Option<BTreeSet<_>>>();
                old.filter(|t| t.first() == Some(&first))
                    .unwrap_or_default()
            }
        };
        let mut rows = targets.iter().zip(lanes);
        let fits = rows.all(|(&i, l)| side(&doc.tracks[i]) == l.side);
        // Lone sides gain a twin here.
        if !fits || targets.len() != lanes.len() || doc.linked(targets.iter().copied()) != targets {
            return Err("the tracks here do not match the copied ones".into());
        }
        Ok(targets)
    }
    /// Puts a range in place of whatever plays there, silence included.
    pub fn replace(&self, doc: &mut Session, track: usize, at: u64) -> Result<Pasted> {
        let targets = self.targets(doc, track)?;
        self.put(doc, &targets, at)
    }
    /// The same on tracks that are known to fit.
    pub fn put(&self, doc: &mut Session, targets: &BTreeSet<usize>, at: u64) -> Result<Pasted> {
        let Self::Range { frames, lanes, .. } = self else {
            return Err("copy a range first".into());
        };
        let end = at.checked_add(*frames).ok_or("paste exceeds timeline")?;
        doc.clear_range(targets, at..end, false)?;
        let mut copies = lanes.iter().map(|l| l.clips.clone()).collect::<Vec<_>>();
        doc.renew_groups(copies.iter_mut().flatten())?;
        let mut clip = None;
        for (&i, clips) in targets.iter().zip(copies) {
            for mut new in clips {
                new.start += at;
                doc.tracks[i].clips.push(new);
                clip = Some((i, doc.tracks[i].clips.len() - 1));
            }
        }
        let count = lanes.iter().map(|l| l.clips.len()).sum::<usize>();
        let clip = clip.filter(|one| {
            let whole = doc.whole_clips(&Clips::from([*one]));
            whole.is_ok_and(|w| w.len() == count)
        });
        // A range must not take in tracks between or around them.
        let (first, last) = (targets.first(), targets.last());
        let spans = [(first, last), (first, first), (last, last)];
        let spans = spans.into_iter().filter_map(|(a, b)| {
            let mut span = tools::Span::new(*a?, at);
            span.extend(*b?, end);
            Some(span)
        });
        let span = spans
            .into_iter()
            .find(|s| board::reach(doc, s.tracks()) == *targets);
        Ok(Pasted { span, clip })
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
