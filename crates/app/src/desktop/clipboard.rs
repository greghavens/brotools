//! Session-local clipboard. Save As can rebase paths, so only keep references
//! inside the document whose root supplied them.
use super::*;
use brotools_engine::{Clip, Clips, Kind, Paste, Phrase};
use std::{collections::BTreeSet, ops::Range};

pub(super) enum Audio {
    /// One clip, or both sides of a stereo clip.
    Clip(Vec<Clip>),
    Range {
        frames: u64,
        lanes: Vec<Lane>,
        /// No other audio track lay between them.
        dense: bool,
        tunes: Tunes,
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
/// Notes and controllers of a range, by track.
#[derive(Default)]
pub(super) struct Tunes {
    rows: Vec<(Option<u64>, Phrase)>,
    dense: bool,
}
/// What a pasted range took the place of.
pub(super) struct Pasted {
    /// Selects the same again, if any selection does.
    pub span: Option<tools::Span>,
    pub clips: Clips,
}
/// What a track holds. Each kind goes to tracks of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Holds {
    Audio,
    Notes,
}
impl Holds {
    /// The tracks of this kind that a selection on these reaches.
    pub fn reach(self, doc: &Session, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        match self {
            Self::Audio => board::reach(doc, tracks),
            Self::Notes => {
                let mut all = special::reach(doc, tracks);
                all.retain(|&i| doc.tracks[i].midi.is_some());
                all
            }
        }
    }
    /// These with the other sides of pairs.
    fn whole(self, doc: &Session, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        match self {
            Self::Audio => doc.linked(tracks),
            Self::Notes => tracks.into_iter().collect(),
        }
    }
    /// The tracks of this kind that show, from this one on.
    fn below(self, doc: &Session, first: usize) -> impl Iterator<Item = usize> {
        let all = first..doc.tracks.len();
        all.filter(move |&i| {
            let folder = doc.tracks[i].kind() == Kind::Folder;
            !folder && self.reach(doc, [i]).contains(&i)
        })
    }
    fn dense(self, doc: &Session, tracks: &BTreeSet<usize>) -> bool {
        let first = tracks.first().copied().unwrap_or_default();
        let all = self.below(doc, first).take(tracks.len());
        all.eq(tracks.iter().copied())
    }
    /// The track that each row goes to, given where it came from and its side:
    /// the same, if that is the edit group of this track or begins with it,
    /// another edit group of as many tracks, or this track and the ones below
    /// it. What was copied along with the other kind may start further down.
    fn targets(
        self,
        doc: &Session,
        rows: &[(Option<u64>, u8)],
        dense: bool,
        mut track: usize,
        along: bool,
    ) -> Result<Vec<usize>> {
        let mut own = self.reach(doc, [track]);
        let folder = doc.tracks.get(track);
        let folder = folder.is_some_and(|t| t.kind() == Kind::Folder);
        if along && own.is_empty() {
            // Never past the end of a folder.
            if folder {
                return Err(UNLIKE.into());
            }
            track = self.below(doc, track).next().ok_or(UNLIKE)?;
            own = self.reach(doc, [track]);
        }
        // A stereo track is pasted from its upper lane, whichever was clicked.
        let first = self.whole(doc, [track]).first().copied();
        let first = first.filter(|i| own.contains(i));
        let first = first.or(own.first().copied().filter(|_| along || folder));
        let first = first.ok_or(match self {
            Self::Audio => "paste into an audio lane",
            Self::Notes => "paste into a MIDI or instrument track",
        })?;
        let old = rows.iter().map(|(from, _)| {
            let mut all = doc.tracks.iter();
            let i = all.position(|t| from.is_some() && t.props.mark.id() == *from)?;
            (!self.reach(doc, [i]).is_empty()).then_some(i)
        });
        let old = old.collect::<Option<Vec<_>>>().unwrap_or_default();
        let same = old.iter().copied().collect::<BTreeSet<_>>() == own;
        let targets = match own.len() == rows.len() {
            true if same => old,
            true => own.into_iter().collect(),
            // A closed folder does not lead on to what is below it.
            false if dense && self.below(doc, first).next() == Some(first) => {
                self.below(doc, first).take(rows.len()).collect()
            }
            false if old.first() == Some(&first) => old,
            false => vec![],
        };
        let all = targets.iter().copied().collect::<BTreeSet<_>>();
        let fits = targets.iter().zip(rows).all(|(&i, r)| match self {
            Self::Audio => side(&doc.tracks[i]) == r.1,
            Self::Notes => doc.tracks[i].midi.is_some(),
        });
        // Lone sides gain a twin here.
        let whole = self.whole(doc, targets.iter().copied());
        if !fits || all.len() != rows.len() || whole != all {
            return Err(UNLIKE.into());
        }
        Ok(targets)
    }
}
pub(super) const SHORT: &str = "the range is shorter than the smallest musical unit";
const APART: &str = "the tempo changes later on, so closing the gap would part notes from \
                     audio. Clear them one after the other, or in another edit mode.";
const UNLIKE: &str = "the tracks here do not match the copied ones";

/// The MIDI tracks that an edit of this range changes. A range too short for
/// notes leaves them alone where audio is edited too.
fn tuned(doc: &Session, span: &tools::Span, audio: bool) -> Result<BTreeSet<usize>> {
    let tracks = Holds::Notes.reach(doc, span.tracks());
    if tracks.is_empty() || doc.holds_ticks(&span.range())? {
        return Ok(tracks);
    }
    match audio {
        true => Ok(BTreeSet::new()),
        false => Err(SHORT.into()),
    }
}
/// Remove what plays in the selected range, notes included.
pub(super) fn clear(doc: &mut Session, span: &tools::Span, close: bool) -> Result<bool> {
    let audio = Holds::Audio.reach(doc, span.tracks());
    let mut notes = tuned(doc, span, !audio.is_empty())?;
    if !close {
        // What has nothing to clear may be frozen.
        let mut full = BTreeSet::new();
        for i in notes {
            if !doc.copy_notes(i, span.range())?.is_empty() {
                full.insert(i);
            }
        }
        notes = full;
    }
    let both = !audio.is_empty() && !notes.is_empty();
    if close && both && !doc.closes_evenly(&notes, &span.range())? {
        return Err(APART.into());
    }
    let mut changed = false;
    if !audio.is_empty() {
        changed |= doc.clear_range(&audio, span.range(), close)?;
    }
    if !notes.is_empty() {
        changed |= doc.clear_notes(&notes, span.range(), close)?;
    }
    Ok(changed)
}
/// Cut at both ends of the selected range. Notes stay whole where audio is
/// selected too.
pub(super) fn separate(doc: &mut Session, span: &tools::Span) -> Result<bool> {
    let audio = Holds::Audio.reach(doc, span.tracks());
    if !audio.is_empty() {
        return doc.separate_range(&audio, span.range());
    }
    let notes = tuned(doc, span, false)?;
    if notes.is_empty() {
        return Err("select a range on audio or MIDI tracks".into());
    }
    let range = span.range();
    doc.separate_notes(&notes, &[range.start, range.end])
}
fn side(track: &brotools_engine::Track) -> u8 {
    track.take.map_or(0, |t| t.side)
}
/// Selects these tracks again. A range must not take in others between or around
/// them.
fn again(
    doc: &Session,
    audio: &BTreeSet<usize>,
    notes: &BTreeSet<usize>,
    range: Range<u64>,
) -> Option<tools::Span> {
    let all = audio | notes;
    let (first, last) = (*all.first()?, *all.last()?);
    let spans = [(first, last), (first, first), (last, last)];
    let mut spans = spans.into_iter().map(|(a, b)| {
        let mut span = tools::Span::new(a, range.start);
        span.extend(b, range.end);
        span
    });
    spans.find(|s| {
        let own = |kind: Holds| kind.reach(doc, s.tracks());
        own(Holds::Audio) == *audio && own(Holds::Notes) == *notes
    })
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
    pub fn range(doc: &Session, span: &tools::Span) -> Result<Self> {
        let range = span.range();
        let tracks = Holds::Audio.reach(doc, span.tracks());
        let notes = tuned(doc, span, !tracks.is_empty())?;
        if tracks.is_empty() && notes.is_empty() {
            return Err("select a range on audio or MIDI tracks".into());
        }
        let lanes = tracks.iter().map(|&i| {
            Ok(Lane {
                from: doc.tracks[i].props.mark.id(),
                side: side(&doc.tracks[i]),
                clips: doc.copy_range(i, range.clone())?,
            })
        });
        let rows = notes.iter().map(|&i| {
            let from = doc.tracks[i].props.mark.id();
            Ok((from, doc.copy_notes(i, range.clone())?))
        });
        Ok(Self::Range {
            frames: range.end - range.start,
            lanes: lanes.collect::<Result<_>>()?,
            dense: Holds::Audio.dense(doc, &tracks),
            tunes: Tunes {
                rows: rows.collect::<Result<_>>()?,
                dense: Holds::Notes.dense(doc, &notes),
            },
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
            dense: Holds::Audio.dense(doc, &area.tracks),
            tunes: Tunes::default(),
        })
    }
    pub fn is_range(&self) -> bool {
        matches!(self, Self::Range { .. })
    }
    /// The track of a selection that a paste starts from, which is one that
    /// shows: a folder stands for what is in it.
    pub fn upper(&self, doc: &Session, span: &tools::Span) -> usize {
        let (audio, notes) = match self {
            Self::Range { lanes, tunes, .. } => (!lanes.is_empty(), !tunes.rows.is_empty()),
            _ => (true, false),
        };
        let kinds = [(Holds::Audio, audio), (Holds::Notes, notes)];
        let holds = |i: usize| {
            let own = |k: &(Holds, bool)| k.1 && !k.0.reach(doc, [i]).is_empty();
            kinds.iter().any(own)
        };
        let mut all = span.tracks();
        all.find(|&i| holds(i)).unwrap_or(*span.tracks().start())
    }
    /// Whether it holds notes and no audio.
    pub fn is_tune(&self) -> bool {
        matches!(self, Self::Range { lanes, tunes, .. } if lanes.is_empty() && !tunes.rows.is_empty())
    }
    /// Whether it holds notes or controllers.
    pub fn has_notes(&self) -> bool {
        match self {
            Self::Range { tunes, .. } => !tunes.rows.is_empty(),
            Self::Curves(all) => all.steers(),
            Self::Clip(_) => false,
        }
    }
    /// The track for each row of notes, from this one on.
    pub fn tunes(&self, doc: &Session, track: usize) -> Result<Vec<(usize, &Phrase)>> {
        let Self::Range { lanes, tunes, .. } = self else {
            return Err("copy notes first".into());
        };
        if tunes.rows.is_empty() {
            return Ok(vec![]);
        }
        let rows = tunes.rows.iter().map(|r| (r.0, 0)).collect::<Vec<_>>();
        let along = !lanes.is_empty();
        let targets = Holds::Notes.targets(doc, &rows, tunes.dense, track, along)?;
        Ok(targets
            .into_iter()
            .zip(tunes.rows.iter().map(|r| &r.1))
            .collect())
    }
    /// Puts a range in place of whatever plays there, silence included.
    pub fn replace(&self, doc: &mut Session, track: usize, at: u64) -> Result<Pasted> {
        let Self::Range {
            frames,
            lanes,
            dense,
            tunes,
        } = self
        else {
            return Err("copy a range first".into());
        };
        let notes = self.tunes(doc, track)?;
        let mut targets = vec![];
        if !lanes.is_empty() {
            let rows = lanes.iter().map(|l| (l.from, l.side)).collect::<Vec<_>>();
            let along = !tunes.rows.is_empty();
            targets = Holds::Audio.targets(doc, &rows, *dense, track, along)?;
        }
        // Notes alone take as long as they do at the tempo here. Along with audio
        // they stay inside its range.
        let range = match notes.first() {
            Some((_, new)) if lanes.is_empty() => doc.phrase_range(at, new)?,
            _ => at..at.checked_add(*frames).ok_or("paste exceeds timeline")?,
        };
        let clips = match lanes.is_empty() {
            true => Clips::new(),
            false => self.put(doc, &targets, at)?,
        };
        for (i, new) in &notes {
            doc.paste_once(*i, range.clone(), new, Paste::Replace)?;
        }
        let audio = targets.into_iter().collect::<BTreeSet<_>>();
        let notes = notes.iter().map(|n| n.0).collect::<BTreeSet<_>>();
        Ok(Pasted {
            span: again(doc, &audio, &notes, range),
            clips,
        })
    }
    /// The same on tracks that are known to fit.
    pub fn put(&self, doc: &mut Session, targets: &[usize], at: u64) -> Result<Clips> {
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
        Ok(made)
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
