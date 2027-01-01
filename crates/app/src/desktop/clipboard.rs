//! Session-local clipboard. Save As can rebase paths, so only keep references
//! inside the document whose root supplied them.
use super::*;
use brotools_engine::{
    Automation, Beats, Clip, Clips, Close, Kind, Missing, Moves, NotePass, NoteRange, Paste, Phrase,
};
use std::{collections::BTreeSet, ops::Range};

pub(super) enum Audio {
    /// One clip, or both sides of a stereo clip, with their automation.
    Clip(Vec<Clip>, Vec<Curves>),
    Range {
        markers: Vec<brotools_engine::Location>,
        frames: u64,
        lanes: Vec<Lane>,
        /// No other audio track lay between them.
        dense: bool,
        tunes: Tunes,
        /// The automation of the lanes and then of the notes, or none.
        curves: Vec<Curves>,
        /// The musical positions, for notes without audio.
        beats: Option<Beats>,
        /// How long it is for MIDI clips, if it has any.
        ticks: Option<NoteRange>,
        /// Then the musical positions of all curves of MIDI tracks as well.
        parts: Vec<Vec<(NoteRange, Beats)>>,
    },
    /// Automation without its clips.
    Curves(special::Curves),
    /// The points of one automation lane.
    Points(lane_clip::Points),
    /// The gain of a clip.
    Gain(brotools_engine::CopiedGain),
}
/// The automation of a track in pieces, and where each one begins.
type Curves = Vec<(u64, Automation)>;
pub(super) struct Lane {
    /// The mark of the track it came from.
    from: Option<u64>,
    /// Left or right side of a stereo track, or 0.
    side: u8,
    /// It takes MIDI clips, be there any or not.
    notes: bool,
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
    /// What there was no place for its automation.
    pub missing: Missing,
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
                // A track that shows clips of notes takes part as one with clips.
                let notes = |t: &brotools_engine::Track| t.midi.is_some() && !t.shows_note_clips();
                all.retain(|&i| notes(&doc.tracks[i]));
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
pub(super) fn clear(
    doc: &mut Session,
    span: &tools::Span,
    close: bool,
    follow: bool,
) -> Result<bool> {
    let audio = Holds::Audio.reach(doc, span.tracks());
    let mut notes = tuned(doc, span, !audio.is_empty())?;
    let all = &audio | &notes;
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
    let gap = match close {
        true if audio.is_empty() => Close::Gap,
        true => Close::WithAudio,
        false => Close::Leave,
    };
    let mut changed = false;
    // Ahead of the clips, which must be where the locks hold them.
    if follow {
        changed |= match close {
            true => doc.close_along(&all, span.range())?,
            false => doc.clear_automation(&all, span.range(), Moves::All)?,
        };
    }
    if !audio.is_empty() {
        changed |= doc.clear_range(&audio, span.range(), close)?;
    }
    if !notes.is_empty() {
        changed |= doc.clear_notes(&notes, span.range(), gap)?;
    }
    Ok(changed)
}
/// Clear a range, which may be empty, and leave time of this length in its
/// place. Whatever follows moves.
fn make_room(
    doc: &mut Session,
    audio: &BTreeSet<usize>,
    notes: &BTreeSet<usize>,
    old: &Range<u64>,
    length: u64,
    follow: bool,
) -> Result<()> {
    if follow {
        let all = audio | notes;
        if !old.is_empty() {
            doc.close_along(&all, old.clone())?;
        }
        doc.open_along(&all, old.start, length)?;
    }
    if !notes.is_empty() {
        let how = match audio.is_empty() {
            true => Close::Gap,
            false => Close::WithAudio,
        };
        doc.slide_notes(notes, old.clone(), length, how)?;
    }
    if !audio.is_empty() {
        if !old.is_empty() {
            doc.clear_range(audio, old.clone(), true)?;
        }
        let end = old.start.checked_add(length);
        let end = end.ok_or("paste exceeds the timeline")?;
        doc.insert_silence(audio, old.start..end, true)?;
    }
    Ok(())
}
/// Put copies of the selected range behind it. Returns where they are.
pub(super) fn repeat(
    doc: &mut Session,
    span: &tools::Span,
    times: u32,
    shuffle: bool,
    follow: bool,
) -> Result<Range<u64>> {
    let audio = Holds::Audio.reach(doc, span.tracks());
    let notes = tuned(doc, span, !audio.is_empty())?;
    let (all, range) = (&notes | &audio, span.range());
    if let Ok(held) = Audio::range(doc, span, follow)
        && held.has_note_clips()
    {
        let on = [&audio, &notes].map(|all| all.iter().copied().collect::<Vec<_>>());
        return held.repeat(doc, &on, range.end, times, shuffle, follow);
    }
    if follow && !audio.is_empty() {
        repeat_curves(doc, &all, &range, times, shuffle)?;
    }
    let made = repeat_held(doc, span, times, shuffle)?;
    if follow && audio.is_empty() {
        doc.repeat_automation(&all, range, made.clone(), shuffle, Some(times))?;
    }
    Ok(made)
}
/// Put automation where that many copies of its clips will go.
pub(super) fn repeat_curves(
    doc: &mut Session,
    tracks: &BTreeSet<usize>,
    range: &Range<u64>,
    times: u32,
    shuffle: bool,
) -> Result<()> {
    let length = (range.end - range.start).checked_mul(times.into());
    let end = length.and_then(|n| range.end.checked_add(n));
    let after = range.end..end.ok_or("repeats exceed the timeline")?;
    if !after.is_empty() {
        doc.repeat_automation(tracks, range.clone(), after, shuffle, None)?;
    }
    Ok(())
}
fn repeat_held(
    doc: &mut Session,
    span: &tools::Span,
    times: u32,
    shuffle: bool,
) -> Result<Range<u64>> {
    let range = span.range();
    let audio = Holds::Audio.reach(doc, span.tracks());
    let notes = tuned(doc, span, !audio.is_empty())?;
    let mut full = false;
    for &i in &notes {
        full |= !doc.copy_notes(i, range.clone())?.is_empty();
    }
    if !full || notes.is_empty() {
        if audio.is_empty() {
            return Err("select clips or notes to repeat".into());
        }
        if notes.is_empty() {
            return doc.repeat_range(&audio, range, times, shuffle);
        }
    }
    let after = doc.repeat_notes(&notes, range.clone(), times, shuffle, !audio.is_empty())?;
    if audio.is_empty() {
        return Ok(after);
    }
    // Silence repeats too, along with notes.
    let mut silent = true;
    for &i in &audio {
        silent &= doc.copy_range(i, range.clone())?.is_empty();
    }
    if silent && full {
        doc.insert_silence(&audio, after.clone(), shuffle)?;
        return Ok(after);
    }
    doc.repeat_range(&audio, range, times, shuffle)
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

/// The automation of these tracks, if it goes along.
fn curves(
    doc: &Session,
    tracks: impl IntoIterator<Item = usize>,
    range: &Range<u64>,
    follow: bool,
) -> Result<Vec<Curves>> {
    let tracks = tracks.into_iter().filter(|_| follow);
    let all = tracks.map(|i| {
        let own = doc.copy_automation(i, range.clone(), Moves::All)?;
        Ok(vec![(0, own)])
    });
    all.collect()
}
/// Put copied automation on these tracks, for as long as it is and no longer
/// than this range, and as many copies as told, each this far behind the last.
/// Returns what they had no place for.
fn lay(
    doc: &mut Session,
    tracks: impl IntoIterator<Item = usize>,
    curves: &[Curves],
    range: &Range<u64>,
    (times, step): (u64, u64),
) -> Result<Missing> {
    let pieces = || curves.iter().flatten().map(|p| &p.1);
    if pieces().all(Automation::is_empty) {
        return Ok(Missing::default());
    }
    Automation::fits(pieces(), times)?;
    let mut rows = Vec::new();
    for (i, own) in tracks.into_iter().zip(curves) {
        for (at, new) in own {
            for n in 0..times {
                let start = n.checked_mul(step).and_then(|n| n.checked_add(*at));
                let start = start.and_then(|n| n.checked_add(range.start));
                let start = start.ok_or("the copies exceed the timeline")?;
                let end = range.end.min(start.saturating_add(new.frames));
                if start < end {
                    rows.push((i, start..end, new));
                }
            }
        }
    }
    put_curves(doc, &rows)
}
/// Put these on their tracks at once. A side of a pair that has none counts too, or it
/// would take the other's.
fn put_curves(doc: &mut Session, rows: &[(usize, Range<u64>, &Automation)]) -> Result<Missing> {
    let missing = rows.iter().map(|(i, _, new)| new.missing(&doc.tracks[*i]));
    let missing = missing.fold(Missing::default(), |all, own| all | own);
    if !rows.is_empty() {
        doc.paste_pieces(rows)?;
    }
    Ok(missing)
}

/// The musical length of a range, if there is a MIDI clip in it.
fn ticks(doc: &Session, lanes: &[Lane], range: &Range<u64>) -> Result<Option<NoteRange>> {
    let mut clips = lanes.iter().flat_map(|l| &l.clips);
    let any = clips.any(Clip::holds_notes);
    any.then(|| doc.note_range(range)).transpose()
}

impl Audio {
    pub fn copy(doc: &Session, track: usize, index: usize, follow: bool) -> Result<Self> {
        let mut members = clip_members(doc, track, index)?;
        members.sort_by_key(|&i| doc.tracks[i].take.map(|v| v.side));
        let clips = members
            .iter()
            .map(|&i| doc.tracks[i].clips[index].clone())
            .collect();
        let span = doc.tracks[track].clips[index].span();
        let curves = curves(doc, members, &span, follow)?;
        Ok(Self::Clip(clips, curves))
    }
    pub fn range(doc: &Session, span: &tools::Span, follow: bool) -> Result<Self> {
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
                notes: doc.tracks[i].midi.is_some(),
                clips: doc.copy_range(i, range.clone())?,
            })
        });
        let lanes = lanes.collect::<Result<Vec<_>>>()?;
        let rows = notes.iter().map(|&i| {
            let from = doc.tracks[i].props.mark.id();
            Ok((from, doc.copy_notes(i, range.clone())?))
        });
        let alone = follow && tracks.is_empty();
        let ticks = ticks(doc, &lanes, &range)?;
        let whole = match ticks.filter(|_| follow) {
            Some(own) => Some((own, doc.beats_of(&range)?)),
            None => None,
        };
        let notes_on = lanes
            .iter()
            .map(|l| l.notes)
            .chain(notes.iter().map(|_| true));
        let parts = notes_on.map(|on| whole.iter().filter(|_| on).cloned().collect());
        let parts = parts.collect();
        let markers = doc
            .locations
            .iter()
            .filter(|m| !m.general.timeless && m.end.is_none() && range.contains(&m.start))
            .cloned()
            .map(|mut m| {
                m.start -= range.start;
                m
            })
            .collect();
        Ok(Self::Range {
            markers,
            ticks,
            parts,
            beats: alone.then(|| doc.beats_of(&range)).transpose()?,
            frames: range.end - range.start,
            lanes,
            dense: Holds::Audio.dense(doc, &tracks),
            tunes: Tunes {
                rows: rows.collect::<Result<_>>()?,
                dense: Holds::Notes.dense(doc, &notes),
            },
            curves: curves(doc, tracks.iter().chain(&notes).copied(), &range, follow)?,
        })
    }
    /// The selected clips alone, without others that play between them.
    pub fn members(doc: &Session, area: &edits::Area, follow: bool) -> Result<Self> {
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
                notes: doc.tracks[i].midi.is_some(),
                clips: clips.collect(),
            }
        });
        let lanes = lanes.collect::<Vec<_>>();
        // Of the clips alone, too.
        let moved = match follow {
            true => doc.carried(&area.clips.iter().map(|&c| (c, 0)).collect()),
            false => Default::default(),
        };
        let pieces = |i: &usize| {
            let own = moved.get(i).into_iter().flatten();
            let own = own.map(|(span, _)| {
                let new = doc.copy_automation(*i, span.clone(), Moves::All)?;
                Ok((span.start - area.range.start, new))
            });
            own.collect::<Result<Curves>>()
        };
        let curves = area.tracks.iter().filter(|_| follow).map(pieces);
        let ticks = ticks(doc, &lanes, &area.range)?;
        let parts = area.tracks.iter().zip(&lanes).map(|(i, lane)| {
            let own = moved.get(i).filter(|_| ticks.is_some() && lane.notes);
            let own = own.into_iter().flatten();
            own.map(|(span, _)| Ok((doc.note_range(span)?, doc.beats_of(span)?)))
                .collect()
        });
        Ok(Self::Range {
            markers: vec![],
            ticks,
            parts: parts.collect::<Result<_>>()?,
            beats: None,
            frames: area.range.end - area.range.start,
            lanes,
            dense: Holds::Audio.dense(doc, &area.tracks),
            tunes: Tunes::default(),
            curves: curves.collect::<Result<_>>()?,
        })
    }
    pub fn markers(&self) -> &[brotools_engine::Location] {
        match self {
            Self::Range { markers, .. } => markers,
            _ => &[],
        }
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
            Self::Clip(..) | Self::Points(_) | Self::Gain(_) => false,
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
    /// Puts a range in place of whatever plays there, silence included. With
    /// `shuffle` it takes the place of this one, which may be empty, and what
    /// follows moves along.
    pub fn replace(
        &self,
        doc: &mut Session,
        track: usize,
        old: Range<u64>,
        shuffle: bool,
        follow: bool,
    ) -> Result<Pasted> {
        let at = old.start;
        let Self::Range {
            frames,
            lanes,
            dense,
            tunes,
            curves,
            beats,
            ..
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
        if self.has_note_clips() {
            let on = [targets, notes.iter().map(|n| n.0).collect()];
            let (range, clips, missing) = self.lay_out(doc, &on, old, 1, shuffle, follow)?;
            let [audio, own] = on.map(|all| all.into_iter().collect::<BTreeSet<_>>());
            return Ok(Pasted {
                span: again(doc, &audio, &own, range),
                clips,
                missing,
            });
        }
        // Notes alone take as long as they do at the tempo here. Along with audio
        // they take the place of what is in its range, and none is left out.
        let range = match notes.first() {
            Some((_, new)) if lanes.is_empty() => doc.phrase_range(at, new)?,
            _ => at..at.checked_add(*frames).ok_or("paste exceeds timeline")?,
        };
        let audio = targets.iter().copied().collect::<BTreeSet<_>>();
        let own = notes.iter().map(|n| n.0).collect::<BTreeSet<_>>();
        let mut how = Paste::Replace;
        if shuffle && old != range {
            make_room(doc, &audio, &own, &old, range.end - range.start, follow)?;
            how = Paste::Merge;
        }
        let clips = match lanes.is_empty() {
            true => Clips::new(),
            false => self.put(doc, &targets, at)?,
        };
        if !notes.is_empty() {
            doc.paste_once(&notes, range.clone(), how)?;
        }
        let mut missing = Missing::default();
        if follow {
            let rows = targets.iter().copied().chain(notes.iter().map(|n| n.0));
            missing = match beats {
                None => lay(doc, rows, curves, &range, (1, 0))?,
                Some(beats) => {
                    let fit = |(at, new): &(u64, Automation)| {
                        Ok((*at, new.fitted(doc, beats, range.clone())?))
                    };
                    let all = curves.iter().map(|own| own.iter().map(fit).collect());
                    let all = all.collect::<Result<Vec<Curves>>>()?;
                    lay(doc, rows, &all, &range, (1, 0))?
                }
            };
        }
        Ok(Pasted {
            span: again(doc, &audio, &own, range),
            clips,
            missing,
        })
    }
    /// Whether it holds MIDI clips, which go by ticks.
    pub fn has_note_clips(&self) -> bool {
        matches!(self, Self::Range { ticks: Some(_), .. })
    }
    /// Lay this many copies on the tracks that they came from, those of clips and then
    /// those of notes, from this place on. Returns where they are.
    pub fn repeat(
        &self,
        doc: &mut Session,
        on: &[Vec<usize>; 2],
        from: u64,
        times: u32,
        shuffle: bool,
        follow: bool,
    ) -> Result<Range<u64>> {
        Ok(self.lay_out(doc, on, from..from, times, shuffle, follow)?.0)
    }
    /// The same for a range with MIDI clips in place of another one. All places are known
    /// and allowed before anything changes. Then there is room for all copies at once.
    fn lay_out(
        &self,
        doc: &mut Session,
        [targets, tuned]: &[Vec<usize>; 2],
        old: Range<u64>,
        times: u32,
        shuffle: bool,
        follow: bool,
    ) -> Result<(Range<u64>, Clips, Missing)> {
        let Self::Range {
            frames,
            lanes,
            tunes,
            curves,
            parts,
            ticks: Some(own),
            ..
        } = self
        else {
            return Err("copy MIDI clips first".into());
        };
        let fits = targets.iter().zip(lanes);
        if !fits
            .clone()
            .all(|(&i, l)| doc.tracks[i].midi.is_some() == l.notes)
        {
            return Err(UNLIKE.into());
        }
        let alone = lanes.iter().all(|l| l.notes);
        let passes = doc.note_passes(own, old.start, times, alone)?;
        let clips = lanes.iter().map(|l| l.clips.clone()).collect::<Vec<_>>();
        let copies = doc.copies(&clips, passes.len())?;
        for (_, phrase) in &tunes.rows {
            phrase.fits(times)?;
        }
        if follow {
            self.fits(times)?;
        }
        // Each kind of lane takes the time that it needs.
        const FAR: &str = "paste exceeds timeline";
        let places = |notes: bool| {
            let long = |p: &NotePass| if notes { p.notes } else { *frames };
            let all = passes.iter();
            all.map(|p| Ok(p.at..p.at.checked_add(long(p)).ok_or(FAR)?))
                .collect::<Result<Vec<_>>>()
        };
        let of = |notes: bool| {
            let own = fits.clone().filter(|(_, l)| l.notes == notes);
            own.map(|(i, _)| *i).collect::<BTreeSet<_>>()
        };
        let tuned_on = tuned.iter().copied().collect::<BTreeSet<_>>();
        let none = BTreeSet::new();
        let mut range = old.start..old.start;
        let mut how = Paste::Replace;
        for (clips, tunes, notes) in [
            (&of(false), &none, false),
            (&of(true), &none, true),
            (&none, &tuned_on, true),
        ] {
            if clips.is_empty() && tunes.is_empty() {
                continue;
            }
            let places = places(notes)?;
            let end = places.last().map_or(old.start, |p| p.end);
            range.end = range.end.max(end);
            if shuffle && old != (old.start..end) {
                make_room(doc, clips, tunes, &old, end - old.start, follow)?;
                if !tunes.is_empty() {
                    how = Paste::Merge;
                }
                continue;
            }
            let mut taken = Vec::<Range<u64>>::new();
            for place in places.into_iter().filter(|_| !clips.is_empty()) {
                match taken.last_mut().filter(|t| t.end >= place.start) {
                    Some(last) => last.end = last.end.max(place.end),
                    None => taken.push(place),
                }
            }
            for taken in taken {
                doc.clear_range(clips, taken, false)?;
            }
        }
        let mut made = Clips::new();
        for (p, pass) in passes.iter().zip(copies) {
            for (&i, clips) in targets.iter().zip(pass) {
                for mut new in clips {
                    new.start = new.start.checked_add(p.at).ok_or(FAR)?;
                    new.carry_to(own, p);
                    // A copy is not the clip that it was made of.
                    new.props.mark = Default::default();
                    doc.tracks[i].clips.push(new);
                    made.insert((i, doc.tracks[i].clips.len() - 1));
                }
            }
        }
        if !tuned.is_empty() {
            let phrases = tuned.iter().copied().zip(tunes.rows.iter().map(|r| &r.1));
            doc.paste_passes(&phrases.collect::<Vec<_>>(), &passes, how)?;
        }
        if !follow || curves.iter().flatten().all(|c| c.1.is_empty()) {
            return Ok((range, made, Missing::default()));
        }
        let score = brotools_engine::midi::Score::compile(doc)?;
        let mut rows = Vec::new();
        for p in &passes {
            for ((&i, all), parts) in targets.iter().chain(tuned).zip(curves).zip(parts) {
                for (n, (at, new)) in all.iter().enumerate() {
                    rows.push(match parts.get(n) {
                        // That of notes goes by beats, as they do.
                        Some((part, beats)) => {
                            let to = p.part(&score, own, part, *at)?;
                            (i, to.clone(), new.fitted_at(&score, beats, to)?)
                        }
                        None => {
                            let from = p.at.checked_add(*at).ok_or(FAR)?;
                            let end = p.at.saturating_add(*frames);
                            let end = end.min(from.saturating_add(new.frames));
                            (i, from..end, new.clone())
                        }
                    });
                }
            }
        }
        let rows = rows.iter().filter(|r| !r.1.is_empty());
        let rows = rows.map(|(i, to, new)| (*i, to.clone(), new));
        Ok((range, made, put_curves(doc, &rows.collect::<Vec<_>>())?))
    }
    /// Refuses more copies of the automation than one edit may make.
    pub fn fits(&self, times: u32) -> Result<()> {
        match self {
            Self::Range { curves, .. } => {
                let pieces = || curves.iter().flatten().map(|p| &p.1);
                match pieces().all(Automation::is_empty) {
                    true => Ok(()),
                    false => Automation::fits(pieces(), times.into()),
                }
            }
            _ => Ok(()),
        }
    }
    /// Lay copies of the automation of audio alone, from this position on.
    pub fn lay(
        &self,
        doc: &mut Session,
        targets: &[usize],
        at: u64,
        times: u32,
    ) -> Result<Missing> {
        match self {
            Self::Range { curves, frames, .. } => {
                let copies = (times.into(), *frames);
                lay(
                    doc,
                    targets.iter().copied(),
                    curves,
                    &(at..u64::MAX),
                    copies,
                )
            }
            _ => Ok(Missing::default()),
        }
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
                // A copy is not the clip that it was made of.
                new.props.mark = Default::default();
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
        old: Range<u64>,
        shuffle: bool,
        follow: bool,
    ) -> Result<((usize, usize), Clips, Missing)> {
        let at = old.start;
        let Self::Clip(clips, curves) = self else {
            return Err("copy a clip first".into());
        };
        let track = doc
            .tracks
            .get(destination)
            .ok_or("click the target audio lane")?;
        if track.routing.auxiliary || track.midi.is_some() && !track.shows_note_clips() {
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
        if shuffle {
            let all = tracks.iter().copied().collect();
            let length = clips.iter().map(|c| c.frames).max().unwrap_or_default();
            make_room(doc, &all, &BTreeSet::new(), &old, length, follow)?;
        }
        let selected = (destination, doc.tracks[destination].clips.len());
        let mut copies = clips.clone();
        doc.renew_groups(&mut copies)?;
        let mut made = Clips::new();
        for (&i, mut clip) in tracks.iter().zip(copies) {
            at.checked_add(clip.frames)
                .ok_or("paste exceeds timeline")?;
            clip.start = at;
            clip.props.mark = Default::default();
            made.insert((i, doc.tracks[i].clips.len()));
            doc.tracks[i].clips.push(clip);
        }
        let missing = match follow {
            true => lay(doc, tracks, curves, &(at..u64::MAX), (1, 0))?,
            false => Missing::default(),
        };
        Ok((selected, made, missing))
    }
}
