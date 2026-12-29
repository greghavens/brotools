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
    /// Automation without its clips.
    Curves(special::Curves),
}
pub(super) struct Lane {
    /// The mark of the track it came from.
    from: Option<u64>,
    /// Left or right side of a stereo track, or 0.
    side: u8,
    clips: Vec<Clip>,
}
/// What a pasted range took the place of.
pub(super) struct Pasted {
    /// Selects the same again, if any selection does.
    pub span: Option<tools::Span>,
    pub clips: Clips,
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
                from: doc.tracks[i].props.mark.id(),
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
                from: doc.tracks[i].props.mark.id(),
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
    /// The track that each lane goes to: where it came from, if that is the
    /// edit group of this track or begins with it, another edit group of as
    /// many tracks, or this track and the ones below it.
    fn targets(&self, doc: &Session, track: usize) -> Result<Vec<usize>> {
        let Self::Range { lanes, dense, .. } = self else {
            return Err("copy a range first".into());
        };
        let own = board::reach(doc, [track]);
        // A stereo track is pasted from its upper lane, whichever was clicked.
        let first = doc.linked([track]).first().copied();
        let first = first.filter(|i| own.contains(i));
        let first = first.ok_or("paste into an audio lane")?;
        let old = lanes.iter().map(|l| {
            let mut all = doc.tracks.iter();
            let i = all.position(|t| l.from.is_some() && t.props.mark.id() == l.from)?;
            (!board::reach(doc, [i]).is_empty()).then_some(i)
        });
        let old = old.collect::<Option<Vec<_>>>().unwrap_or_default();
        let same = old.iter().copied().collect::<BTreeSet<_>>() == own;
        let targets = match own.len() == lanes.len() {
            true if same => old,
            true => own.into_iter().collect(),
            false if *dense => below(doc, first).take(lanes.len()).collect(),
            false if old.first() == Some(&first) => old,
            false => vec![],
        };
        let all = targets.iter().copied().collect::<BTreeSet<_>>();
        let mut rows = targets.iter().zip(lanes);
        let fits = rows.all(|(&i, l)| side(&doc.tracks[i]) == l.side);
        // Lone sides gain a twin here.
        if !fits || all.len() != lanes.len() || doc.linked(targets.iter().copied()) != all {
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
    pub fn put(&self, doc: &mut Session, targets: &[usize], at: u64) -> Result<Pasted> {
        let Self::Range { frames, lanes, .. } = self else {
            return Err("copy a range first".into());
        };
        let end = at.checked_add(*frames).ok_or("paste exceeds timeline")?;
        let all = targets.iter().copied().collect::<BTreeSet<_>>();
        doc.clear_range(&all, at..end, false)?;
        let mut copies = lanes.iter().map(|l| l.clips.clone()).collect::<Vec<_>>();
        doc.renew_groups(copies.iter_mut().flatten())?;
        let mut made = Clips::new();
        for (&i, clips) in targets.iter().zip(copies) {
            for mut new in clips {
                new.start += at;
                doc.tracks[i].clips.push(new);
                made.insert((i, doc.tracks[i].clips.len() - 1));
            }
        }
        // A range must not take in tracks between or around them.
        let (first, last) = (all.first(), all.last());
        let spans = [(first, last), (first, first), (last, last)];
        let spans = spans.into_iter().filter_map(|(a, b)| {
            let mut span = tools::Span::new(*a?, at);
            span.extend(*b?, end);
            Some(span)
        });
        let span = spans
            .into_iter()
            .find(|s| board::reach(doc, s.tracks()) == all);
        Ok(Pasted { span, clips: made })
    }

    /// The new clip on this track, and all new ones.
    pub fn paste(
        &self,
        doc: &mut Session,
        destination: usize,
        at: u64,
    ) -> Result<((usize, usize), Clips)> {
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
        let mut made = Clips::new();
        for (&i, mut clip) in tracks.iter().zip(copies) {
            at.checked_add(clip.frames)
                .ok_or("paste exceeds timeline")?;
            clip.start = at;
            made.insert((i, doc.tracks[i].clips.len()));
            doc.tracks[i].clips.push(clip);
        }
        Ok((selected, made))
    }
}
