//! The commands of the Edit and Clip menus. Each one is a single undo step,
//! and asks before it changes a clip that is edit locked.
use super::session_setup::{bits, container};
use super::*;
use brotools_engine::timecode::Timecode;
use brotools_engine::{
    Along, Clip, Clips, FadeShape, Locked, LoopTo, Meter, Naming, Place, Reach, Realign, Shifts,
    Silence, Snap, Strip, Trim, Unloop,
    midi::{Grid, Score},
};
use brotools_engine::{Container, Depth, PanDepth};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Command {
    EditLock,
    TimeLock,
    Front(bool),
    Mute,
    /// A color, or none for the usual one.
    Color(Paint, Option<[u8; 3]>),
    /// How the session counts frames, and whether clips keep their timecode.
    Clock(Timecode, bool),
    Reclock(i32),
    Depth(PanDepth),
    /// Delay Compensation, on or off.
    Compensate(bool),
    Saturation(brotools_engine::saturation::Master),
    StripSaturation(usize, brotools_engine::saturation::Channel),
    Coding(brotools_engine::Coding),
    /// What the video track shows.
    Video(brotools_engine::Cut),
    /// What a track does about its delay.
    Delay(usize, brotools_engine::DelayProps),
    /// What new recordings are written in.
    Bits(Depth),
    /// Whether they hold both sides of a stereo track in one file.
    Interleaved(bool),
    Container(Container),
    Delete,
    Split,
    /// Move the clip at this place of a track to a new start.
    Move(usize, usize, u64),
    /// Cut at every grid line, this many milliseconds ahead of it.
    SeparateOnGrid(u32),
    /// Cut all selected tracks here, each time with the beat that follows.
    SeparateBeats(BTreeMap<u64, Option<u64>>, brotools_engine::Triggers),
    /// Fit the bars to these beats, in this meter. Notes can stay where they are heard.
    MarkBeats(Vec<(u64, Place)>, Meter, bool),
    /// Take clips to the bars and beats that Beat Detective found for them.
    Conform(brotools_engine::ClipMoves),
    /// Fill the gaps between clips, and fade them over for so many frames.
    Smooth(Option<u64>),
    /// Cut each track at these places, which are its transients.
    SeparateAt(BTreeMap<usize, BTreeSet<u64>>),
    Heal,
    Consolidate,
    Trim(Cut),
    /// Fade each clip from its start to the cursor, or from there to its end.
    Fade(bool),
    /// Fade the clips that overlap at the cursor into each other.
    Crossfade,
    Space(u64),
    Snap(Snap),
    /// Frames, later or earlier.
    Shift(i64),
    /// Move the clips that are wholly selected by this value, later or not.
    Nudge(nudge::Value, bool),
    /// Play what the clips have that much later in their recordings, or earlier.
    Slip(nudge::Value, bool),
    /// Trim their starts by it, or else their ends, or do so with these.
    NudgeEnd(Option<Clips>, bool, nudge::Value, bool),
    Repeat(u32),
    Silence,
    Group,
    Ungroup {
        all: bool,
    },
    Regroup,
    Loop(LoopTo, Option<(u64, FadeShape)>),
    Unloop(Unloop),
    /// A new name for each clip or clip group.
    Rename(Vec<((usize, usize), String)>),
    ClearGain,
    /// The same as `Gain` for one clip, whatever is selected.
    GainOf((usize, usize), gain_commands::Gain),
    Gain(gain_commands::Gain),
    Sync,
    Unsync,
    Quantize,
    /// Copy the selection of an alternate take to the main one.
    ToMain,
    /// Automation without its clips.
    Special(special::Special),
    /// The MIDI notes of the selection.
    Notes(midi_ops::Change),
    /// A meter from this bar on.
    Meter(u64, Meter, Reach, Realign),
    InsertTime(Place, Place, Option<Meter>, Realign),
    CutTime(Place, Place, Realign),
    InsertFrames(Range<u64>, Shifts),
    CutFrames(Range<u64>, Shifts),
    /// Bar 1 at another sample, maybe with another number.
    SongStart(u64, Along, Option<i64>),
    /// The number of a bar and its new one.
    Renumber(i64, i64),
    /// Silences as the Strip Silence window found them.
    Strip(Vec<Silence>, Strip, Option<Naming>),
}
/// What a color goes to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Paint {
    #[default]
    Tracks,
    Clips,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Cut {
    ToSelection,
    StartToInsertion,
    EndToInsertion,
    /// Draw out the start, the end or both, as far as the selection reaches.
    Fill(bool, bool),
    /// The same as far as the recording reaches.
    File(bool, bool),
}
impl From<Command> for Action {
    fn from(command: Command) -> Self {
        Self::Command(command)
    }
}
impl Command {
    /// Whether it needs recordings, which clips of notes have none of.
    fn takes_audio(&self) -> bool {
        match self {
            Self::Consolidate | Self::Smooth(_) | Self::Fade(_) | Self::Crossfade => true,
            Self::ClearGain | Self::Gain(_) => true,
            Self::Strip(..) | Self::Conform(_) => true,
            Self::ToMain => true,
            Self::Loop(_, fade) => fade.is_some(),
            _ => false,
        }
    }
    /// Whether it adds, removes and reorders no clip.
    fn steady(&self, old: &Session, new: &Session) -> bool {
        match self {
            Self::EditLock | Self::TimeLock | Self::Front(_) | Self::Mute => true,
            Self::Color(..)
            | Self::Clock(..)
            | Self::Reclock(_)
            | Self::Depth(_)
            | Self::Compensate(_)
            | Self::Saturation(_)
            | Self::StripSaturation(..)
            | Self::Coding(_)
            | Self::Video(_)
            | Self::Delay(..)
            | Self::Special(_)
            | Self::Notes(_) => true,
            Self::Move(..) | Self::Snap(_) | Self::Space(_) | Self::Quantize => true,
            Self::Fade(_) | Self::Crossfade => true,
            Self::Rename(_) | Self::ClearGain | Self::Sync | Self::Unsync => true,
            Self::Gain(_) | Self::GainOf(..) => true,
            // It can only remove clips.
            Self::NudgeEnd(..) => true,
            Self::Slip(..) => true,
            Self::Trim(_) | Self::Nudge(..) => {
                let count = |d: &Session| d.tracks.iter().map(|t| t.clips.len()).sum::<usize>();
                count(old) == count(new)
            }
            _ => false,
        }
    }
}
/// Changes to the selection alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Select {
    Restore,
    Double,
    Halve,
    Left,
    Right,
    Up,
    Down,
    ExtendUp,
    ExtendDown,
    SameKind { down: bool, extend: bool },
    RemoveTop,
    RemoveBottom,
}

#[derive(Default)]
pub(super) struct Editing {
    pub dialog: Option<edit_dialogs::Dialog>,
    pub strip: Option<strip::Window>,
    pub detective: Option<detective::Detective>,
    /// The clip whose gain icon has its menu open.
    pub gain_icon: Option<(usize, usize)>,
    /// The selection that the last trim by nudging left, and its clips.
    pub trims: Option<(tools::Span, nudge::Held)>,
    pub times: Option<times::Window>,
    pub midi_ops: midi_ops::Window,
    /// The Groove Clipboard, for as long as the session is open.
    pub groove: Option<Arc<brotools_engine::Groove>>,
    pub steps: step_input::StepInput,
    /// The user allowed the edit under way to change locked clips.
    allow: bool,
    /// The selection as it is, and the one before it.
    seen: Option<Kept>,
    last: Option<Kept>,
    /// A range that an edit put around its clips. Any other one was drawn.
    pub made: Option<tools::Span>,
    /// Automation stays where it is when its clips and notes are edited.
    pub apart: bool,
    /// The edit under way leaves every clip its place in the list.
    pub steady: bool,
    /// The edit under way lets the session play on.
    pub carry: bool,
    /// The clips that the mouse holds.
    pub dragged: carry::Dragged,
    /// What comes next is no edit, but the session as it is in a file.
    pub replaces: bool,
    /// Something was copied, which the clipboard of the system has to show, or
    /// it sends no Paste.
    pub label: bool,
}
/// A selection to come back to.
#[derive(Clone)]
struct Kept {
    span: tools::Span,
    /// An edit made this range, the user did not draw it.
    made: bool,
    /// The clip, when one was picked instead of a range.
    clip: Option<(usize, usize)>,
    /// An edit since then may have removed that clip or moved its place.
    lost: bool,
}
impl Kept {
    fn same(&self, other: &Self) -> bool {
        self.span == other.span && self.clip == other.clip
    }
}
impl Editing {
    /// Earlier selections mean nothing once the tracks are others.
    pub fn forget(&mut self) {
        (self.seen, self.last, self.made) = (None, None, None);
        self.steps.forget();
    }
    /// Give up remembered clips on tracks that this edit changed, unless it is
    /// one that leaves every clip its place in the list. What a track held
    /// before and after does not tell, as clips can equal each other.
    pub fn follow(&mut self, old: &Session, new: &Session, steady: bool) {
        self.steps.follow(old, new);
        for kept in [&mut self.seen, &mut self.last].into_iter().flatten() {
            if let Some((t, _)) = kept.clip {
                let rows = old.tracks.get(t).zip(new.tracks.get(t));
                kept.lost |= !steady && !rows.is_some_and(|(a, b)| a.clips == b.clips);
            }
        }
    }
    /// Give up all remembered clips, as undo can pass over many edits.
    pub fn lose(&mut self) {
        for kept in [&mut self.seen, &mut self.last].into_iter().flatten() {
            kept.lost = true;
        }
    }
}
/// An edit that waits for leave, with the place it was meant for.
pub(super) struct Waiting {
    action: Action,
    doc: Option<Session>,
    cursor: u64,
    span: Option<tools::Span>,
    selection: Option<(usize, usize)>,
    target: Option<usize>,
}
/// What a command works on.
pub(super) struct Area {
    pub tracks: BTreeSet<usize>,
    /// The first and last track that were selected, without what edit groups
    /// and folders add.
    own: (usize, usize),
    pub range: Range<u64>,
    /// Clips that are selected as a whole.
    pub clips: Clips,
    /// Their groups go on in hidden tracks.
    hidden: bool,
}
/// Whether clips or the groups they are in lie on hidden tracks.
pub(super) fn hidden(doc: &Session, clips: &Clips) -> Result<bool> {
    if clips.is_empty() {
        return Ok(false);
    }
    let whole = doc.whole_clips(clips)?;
    Ok(whole.iter().any(|c| !doc.is_shown(c.0)))
}
pub(super) const HIDDEN: &str = "these clips go on in hidden tracks. Show those first.";
impl Area {
    /// Whether a clip of notes is meant.
    fn holds_notes(&self, doc: &Session) -> bool {
        let clip = |&(t, c): &(usize, usize)| doc.tracks.get(t).and_then(|t| t.clips.get(c));
        let touched = self.touched(doc);
        let mut all = self.clips.iter().chain(&touched).filter_map(clip);
        all.any(Clip::holds_notes)
    }
    /// Clips with any part in the range.
    pub(super) fn touched(&self, doc: &Session) -> Clips {
        let mut clips = Clips::new();
        for &t in &self.tracks {
            let rows = doc.tracks[t].clips.iter().enumerate();
            let hit = rows
                .filter(|(_, c)| c.start < self.range.end && self.range.start < c.start + c.frames);
            clips.extend(hit.map(|(j, _)| (t, j)));
        }
        clips
    }
    pub(super) fn whole(&self) -> Result<&Clips> {
        match self.clips.is_empty() {
            true => Err("select one or more whole clips first".into()),
            false if self.hidden => Err(HIDDEN.into()),
            false => Ok(&self.clips),
        }
    }
    pub(super) fn span(&self) -> tools::Span {
        let mut span = tools::Span::new(self.own.0, self.range.start);
        span.extend(self.own.1, self.range.end);
        span
    }
}
struct Done {
    status: String,
    /// What is selected now, unless the old selection stays.
    range: Option<Range<u64>>,
    /// A clip that was made and stands for them all.
    clip: Option<(usize, usize)>,
    /// Audio written for this step.
    files: Vec<PathBuf>,
}
impl From<&str> for Done {
    fn from(status: &str) -> Self {
        Self {
            status: status.into(),
            range: None,
            clip: None,
            files: vec![],
        }
    }
}

/// An edit-locked clip refused an edit made in the window.
#[derive(Debug)]
struct Held(String);
impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is edit locked", self.0)
    }
}
impl std::error::Error for Held {}

fn is_locked(e: &(dyn std::error::Error + 'static)) -> bool {
    e.is::<Locked>() || e.is::<Held>()
}
/// Run an engine edit, on locked clips too once the user allowed it.
pub(super) fn permit<T>(
    allow: bool,
    doc: &mut Session,
    edit: impl FnOnce(&mut Session) -> Result<T>,
) -> Result<T> {
    match allow {
        true => doc.allow_locked(edit),
        false => edit(doc),
    }
}
/// Whether one clip may be changed like this on its own.
pub(super) fn may_change(old: &Clip, new: &Clip, allow: bool) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if old.props.lock.edit && !allow {
        return Err(Box::new(Held(old.title())));
    }
    let place = |c: &Clip| i128::from(c.start) - i128::from(c.offset);
    if old.props.lock.time && place(old) != place(new) {
        return Err(format!("{} is time locked", old.title()).into());
    }
    if !old.props.groups.is_empty() {
        return Err("ungroup the clips to edit one of them".into());
    }
    Ok(())
}
/// Mute or unmute complete clip groups.
fn set_muted(doc: &mut Session, clips: &Clips, on: bool, allow: bool) -> Result<()> {
    for (t, c) in doc.whole_clips(clips)? {
        let clip = &mut doc.tracks[t].clips[c];
        if clip.muted != on && clip.props.lock.edit && !allow {
            return Err(Box::new(Held(clip.title())));
        }
        clip.muted = on;
    }
    Ok(())
}
/// Change only the mute of a clip in a group, which then goes for all of it.
/// Returns false when the edit is another one.
pub(super) fn mute_group(
    doc: &mut Session,
    (track, clip): (usize, usize),
    new: &Clip,
    allow: bool,
) -> Result<bool> {
    let old = &doc.tracks[track].clips[clip];
    let muted = Clip {
        muted: new.muted,
        ..old.clone()
    };
    if old.props.groups.is_empty() || old.muted == new.muted || muted != *new {
        return Ok(false);
    }
    let clips = Clips::from([(track, clip)]);
    if hidden(doc, &clips)? {
        return Err(HIDDEN.into());
    }
    set_muted(doc, &clips, new.muted, allow)?;
    Ok(true)
}
/// All that a picked clip stands for.
pub(super) fn picked(doc: &Session, one: (usize, usize)) -> Result<Clips> {
    let mut clips = doc.whole_clips(&Clips::from([one]))?;
    let tracks = clips.iter().map(|c| c.0).collect::<BTreeSet<_>>();
    // On the other tracks of an edit group, what lies inside its time.
    let others = &board::reach(doc, tracks.iter().copied()) - &tracks;
    if !others.is_empty() {
        let more = doc.clips_in(&others, &doc.clip_range(&clips)?);
        clips.extend(doc.whole_clips(&more)?);
    }
    Ok(clips)
}
/// Whether two sessions have the same tracks in the same order.
pub(super) fn same_tracks(a: &Session, b: &Session) -> bool {
    let row = |d: &Session| {
        let rows = d.tracks.iter().map(|t| (t.take, t.origin));
        rows.collect::<Vec<_>>()
    };
    let names = |d: &Session| d.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    row(a) == row(b)
        && match b.places_since(a) {
            Some(places) => places.iter().enumerate().all(|(i, p)| *p == Some(i)),
            None => names(a) == names(b),
        }
}
/// Where a clip went in an edit that may have added or removed others.
fn follow(
    old: &Session,
    new: &Session,
    (t, c): (usize, usize),
    steady: bool,
) -> Option<(usize, usize)> {
    let (before, after) = (&old.tracks.get(t)?.clips, &new.tracks.get(t)?.clips);
    let was = before.get(c)?;
    if steady || before == after {
        return Some((t, c));
    }
    let place = |c: &Clip| i128::from(c.start) - i128::from(c.offset);
    let part = |o: &Clip| {
        (&o.media, &o.sha256, &o.right) == (&was.media, &was.sha256, &was.right)
            && place(o) == place(was)
            && o.start < was.start + was.frames
            && was.start < o.start + o.frames
    };
    // Other clips can hold the same audio at the same place.
    let others = || before.iter().enumerate().filter(|(j, _)| *j != c);
    let unclear = others().any(|(_, o)| part(o) && !after.contains(o));
    let rows = after.iter().enumerate();
    // Clips that are alike in everything can stand in for each other, unless
    // the edit changed one of them.
    let alike = |clips: &[Clip]| clips.iter().filter(|o| *o == was).count();
    if alike(after) < alike(before) && alike(before) > 1 {
        return None;
    }
    let same = rows.clone().filter(|(_, o)| *o == was);
    let same = same.min_by_key(|(j, _)| j.abs_diff(c));
    let rest = || {
        rows.filter(|(_, o)| part(o) && !unclear && !others().any(|(_, b)| b == *o))
            .min_by_key(|(_, o)| (o.start != was.start, o.start))
    };
    same.or_else(rest).map(|(j, _)| (t, j))
}
/// The clip that is seen at a moment of a track. A clip group also counts
/// where it holds silence, but a clip there wins.
pub(super) fn top(clips: &[Clip], at: u64) -> Option<usize> {
    let rows = clips.iter().enumerate();
    let holds = |c: &Clip| c.start <= at && at < c.start + c.frames;
    rows.filter(|(_, c)| c.span().contains(&at))
        .max_by_key(|(j, c)| (holds(c), c.props.layer, *j))
        .map(|(j, _)| j)
}
/// An edge that goes there, or as far as each edge that moves along has room until the next
/// clip on its track.
pub(super) fn up_to_next(doc: &Session, own: (usize, usize), zone: tools::Zone, to: u64) -> u64 {
    let all = moving(doc, own, zone).unwrap_or_default();
    all.into_iter().fold(to, |to, (t, c)| {
        let clips = &doc.tracks[t].clips;
        let (start, end) = (clips[c].start, clips[c].start + clips[c].frames);
        let others = clips.iter();
        match zone {
            tools::Zone::TrimStart => {
                let ends = others.map(|c| c.start + c.frames);
                ends.filter(|e| *e <= start).fold(to, u64::max)
            }
            _ => {
                let starts = others.map(|c| c.start);
                starts.filter(|s| *s >= end).fold(to, u64::min)
            }
        }
    })
}
/// Where the edge of a clip is that is dragged by this part of it.
fn edge_of(zone: tools::Zone) -> fn(&Clip) -> u64 {
    match zone {
        tools::Zone::TrimStart | tools::Zone::FadeIn => |c| c.start,
        _ => |c| c.start + c.frames,
    }
}
/// The clips whose edge or fade moves with this one.
fn moving(doc: &Session, (t, c): (usize, usize), zone: tools::Zone) -> Result<Clips> {
    let edge = edge_of(zone);
    let own = doc.tracks.get(t).and_then(|t| t.clips.get(c));
    let from = edge(own.ok_or("choose a clip")?);
    let pair = |(t, c)| -> Result<Clips> {
        let sides = clip_members(doc, t, c)?.into_iter();
        Ok(sides.map(|t| (t, c)).collect())
    };
    let mut all = pair((t, c))?;
    for n in board::reach(doc, [t]) {
        if all.iter().any(|o| o.0 == n) {
            continue;
        }
        let rows = doc.tracks[n].clips.iter().enumerate();
        let same = rows.filter(|(_, c)| edge(c) == from);
        if let Some((c, _)) = same.max_by_key(|(c, o)| (o.props.layer, *c)) {
            all.extend(pair((n, c))?);
        }
    }
    Ok(all)
}

/// A dragged end or fade of a clip, with the clips that end or start with it
/// on the other tracks of its edit group. All ends move alike, as far as each
/// of them can go.
pub(super) fn edges(
    doc: &Session,
    (pool, path): (&MediaPool, &std::path::Path),
    (t, c): (usize, usize),
    zone: tools::Zone,
    to: u64,
) -> Result<Vec<((usize, usize), Clip)>> {
    use tools::Zone::{TrimEnd, TrimStart};
    let edge = edge_of(zone);
    let all = moving(doc, (t, c), zone)?;
    let from = edge(&doc.tracks[t].clips[c]);
    let drag = |to| {
        let one = |&(t, c): &(usize, usize)| {
            let clip = &doc.tracks[t].clips[c];
            let media = pool.length(path, doc.sample_rate, clip);
            // One that cannot be read is known to reach as far as it plays.
            let media = media.unwrap_or(clip.offset + clip.frames);
            Ok(((t, c), tools::drag_edge(clip, zone, to, Some(media))?))
        };
        all.iter().map(one).collect::<Result<Vec<_>>>()
    };
    let made = drag(to)?;
    if !matches!(zone, TrimStart | TrimEnd) {
        return Ok(made);
    }
    let ends = made.iter().map(|(_, c)| edge(c));
    let least = ends.min_by_key(|e| e.abs_diff(from));
    drag(least.unwrap_or(to))
}
/// Whether a range holds audio that an edit of these clips left as it was.
fn untouched(old: &Session, new: &Session, own: &Clips, span: &tools::Span) -> bool {
    let range = span.range();
    board::reach(new, span.tracks()).into_iter().any(|t| {
        let Some((old, new)) = old.tracks.get(t).zip(new.tracks.get(t)) else {
            return false;
        };
        let inside = |c: &&Clip| c.start < range.end && range.start < c.start + c.frames;
        new.clips.iter().filter(inside).any(|clip| {
            let mut rows = old.clips.iter().enumerate();
            rows.any(|(c, was)| was == clip && !own.contains(&(t, c)))
        })
    })
}
/// Whether other clips play inside the range of the selected ones.
fn strangers(doc: &Session, area: &Area) -> bool {
    area.tracks.iter().any(|&t| {
        let mut rows = doc.tracks[t].clips.iter().enumerate();
        rows.any(|(c, clip)| {
            !area.clips.contains(&(t, c))
                && clip.start < area.range.end
                && area.range.start < clip.start + clip.frames
        })
    })
}
/// Lay copies of the selected clips alone behind them.
fn repeat_members(doc: &mut Session, area: &Area, times: u32, follow: bool) -> Result<Range<u64>> {
    const MOST: u64 = 10_000;
    if times == 0 || (area.clips.len() as u64).saturating_mul(times.into()) > MOST {
        return Err("too many repeats".into());
    }
    area.whole()?;
    if follow {
        repeat_pieces(doc, area, times, false)?;
    }
    let audio = clipboard::Audio::members(doc, area, false)?;
    let tracks = area.tracks.iter().copied().collect::<Vec<_>>();
    let mut at = area.range.end;
    for _ in 0..times {
        audio.put(doc, &tracks, at)?;
        at = at
            .checked_add(area.range.end - area.range.start)
            .ok_or("the copies exceed the timeline")?;
    }
    Ok(area.range.end..at)
}
/// Put the automation of the selected clips where their copies will go.
fn repeat_pieces(doc: &mut Session, area: &Area, times: u32, shuffle: bool) -> Result<()> {
    let held = clipboard::Audio::members(doc, area, true)?;
    let tracks = area.tracks.iter().copied().collect::<Vec<_>>();
    let length = area.range.end - area.range.start;
    let all = length.checked_mul(times.into());
    let all = all.filter(|n| area.range.end.checked_add(*n).is_some());
    let all = all.ok_or("the copies exceed the timeline")?;
    held.fits(times)?;
    if shuffle {
        doc.open_along(&area.tracks, area.range.end, all)?;
    }
    held.lay(doc, &tracks, area.range.end, times)?;
    Ok(())
}
/// Grid lines inside a range. A line is found by going forward until the
/// nearest one is another.
fn grid_lines(score: &Score, rate: u32, grid: Grid, range: &Range<u64>) -> Result<Vec<u64>> {
    const MOST: usize = 4_096;
    let mut out = Vec::new();
    let mut at = score.snap(range.start, rate, grid);
    while at < range.end {
        if at > range.start {
            out.push(at);
        }
        if out.len() > MOST {
            return Err("the grid is too fine for this selection".into());
        }
        let mut step = 1u64;
        let next = loop {
            let near = score.snap(at.saturating_add(step), rate, grid);
            if near > at {
                break near;
            }
            step = step.checked_mul(2).ok_or("choose a grid value first")?;
        };
        at = next;
    }
    Ok(out)
}

impl Studio {
    /// The selected range, or the selected clip with all that belongs to it.
    pub(super) fn area(&self) -> Result<Area> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if let Some((span, range)) = self.span.as_ref().zip(self.time_range()) {
            let tracks = board::reach(doc, span.tracks());
            if tracks.is_empty() {
                return Err("select a range on audio tracks".into());
            }
            let own = span.tracks().into_inner();
            let clips = doc.clips_in(&tracks, &range);
            return Ok(Area {
                tracks,
                own,
                range,
                hidden: hidden(doc, &clips)?,
                clips,
            });
        }
        let one = self.selection.ok_or("select a clip or a range first")?;
        if !doc.is_shown(one.0) {
            return Err(HIDDEN.into());
        }
        let whole = doc.whole_clips(&Clips::from([one]))?;
        let own = whole.first().zip(whole.last());
        let own = own.map(|(a, b)| (a.0, b.0)).ok_or("choose a clip")?;
        let clips = picked(doc, one)?;
        Ok(Area {
            tracks: clips.iter().map(|c| c.0).collect(),
            own,
            range: doc.clip_range(&clips)?,
            hidden: hidden(doc, &clips)?,
            clips,
        })
    }
    /// The same for an edit. What belongs to a picked clip changes as one, so
    /// all of it has to show.
    pub(super) fn work(&self) -> Result<Area> {
        let area = self.area()?;
        match area.hidden && !self.ranged() {
            true => Err(HIDDEN.into()),
            false => Ok(area),
        }
    }
    /// Tracks of the selected range, or the ones that are chosen.
    pub(super) fn painted_tracks(&self) -> Option<BTreeSet<usize>> {
        let doc = self.doc.as_ref()?;
        let tracks: BTreeSet<_> = match &self.span {
            Some(span) => span.tracks().filter(|&t| board::seen(doc, t)).collect(),
            None => self.chosen(),
        };
        (!tracks.is_empty()).then_some(tracks)
    }
    /// Audio tracks that the cursor stands on.
    pub(super) fn under_cursor(&self) -> Result<BTreeSet<usize>> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let tracks = match (&self.span, self.selection) {
            (Some(span), _) => board::reach(doc, span.tracks()),
            (None, Some((i, _))) => board::reach(doc, [i]),
            (None, None) => board::reach(doc, self.paste_target),
        };
        if tracks.is_empty() {
            return Err("click in an audio track first".into());
        }
        Ok(tracks)
    }
    /// A timecode grid follows the rate and the start of the session.
    pub(super) fn fit_grid(&mut self) {
        let Some(doc) = &self.doc else { return };
        match &mut self.grid {
            Grid::Frame(code) | Grid::Second(code) => *code = doc.timecode,
            _ => {}
        }
    }
    /// The grid value in force. Without one the grid shows quarter notes.
    pub(super) fn grid_value(&self) -> Grid {
        match self.grid {
            Grid::Slip => Grid::Quarter,
            value => value,
        }
    }
    pub(super) fn frames_of(&self, ms: u32) -> u64 {
        let rate = self.doc.as_ref().map_or(48_000, |d| d.sample_rate);
        u64::from(ms) * u64::from(rate) / 1_000
    }
    /// Whether Duplicate lays a whole stretch behind itself.
    pub(super) fn repeats(&self) -> bool {
        let one = self.selection.zip(self.doc.as_ref());
        let clip = one.and_then(|((i, j), d)| d.tracks.get(i)?.clips.get(j));
        let more = |(i, j)| {
            let own = self.doc.as_ref().and_then(|d| clip_members(d, i, j).ok());
            let area = self.area().ok().zip(own);
            area.is_some_and(|(area, own)| area.clips.len() > own.len())
        };
        let grouped =
            clip.is_some_and(|c| !c.props.groups.is_empty()) || self.selection.is_some_and(more);
        self.ranged() || clip.is_some() && (grouped || self.mode == tools::Mode::Shuffle)
    }
    pub(super) fn allowed(&self) -> bool {
        self.editing.allow
    }

    /// Say why an action failed, or ask when only a lock is in the way.
    pub(super) fn refused(&mut self, again: Action, e: Box<dyn std::error::Error>) {
        if is_locked(e.as_ref()) && !self.editing.allow {
            self.editing.dialog = Some(edit_dialogs::Dialog::Locked(Box::new(Waiting {
                action: again,
                doc: self.doc.clone(),
                cursor: self.insertion(),
                span: self.span.clone(),
                selection: self.selection,
                target: self.paste_target,
            })));
        } else {
            self.status = format!("Error · {e}");
        }
    }
    /// Run an edit that was asked about, at the place it was asked for.
    pub(super) fn allow(&mut self, edit: Waiting) {
        if edit.doc != self.doc {
            self.status = "Error · the session has changed. Try the edit again.".into();
            return;
        }
        self.put_insertion(edit.cursor);
        self.span = edit.span;
        self.selection = edit.selection;
        self.paste_target = edit.target;
        self.editing.allow = true;
        self.action(edit.action);
        self.editing.allow = false;
    }

    pub(super) fn command(&mut self, command: Command) -> Result<()> {
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let mut pool = self.pool.clone();
        let done = permit(self.editing.allow, &mut next, |doc| {
            self.apply(doc, &mut pool, &command)
        })?;
        // A copy can be the same as what it takes the place of.
        let same = next == before;
        if same && !matches!(command, Command::Repeat(_)) {
            // All of it can be automation that there is no place for.
            if let Command::Special(special::Special::Paste { .. }) = command
                && let Some((_, why)) = done.status.split_once(follow::APART)
            {
                self.status = format!("Nothing pasted{}{why}", follow::APART);
                return Ok(());
            }
            self.status = match command {
                Command::Strip(..) => "No silence to strip in the selection",
                Command::Front(_) => "The clip overlaps no other",
                Command::Clock(..)
                | Command::Reclock(_)
                | Command::Depth(_)
                | Command::Bits(_)
                | Command::Interleaved(_)
                | Command::Container(_) => "Nothing to change",
                Command::Special(special::Special::Merge) => "Nothing to merge here",
                Command::Special(_) => "No automation to change in the selection",
                _ => "Nothing to change in the selection",
            }
            .into();
            return Ok(());
        }
        let area = self.area().ok();
        // One clip or group is selected again by any part of it.
        let first = area
            .as_ref()
            .and_then(|a| Some((a.clips.first().copied()?, &a.clips)));
        let first = first.filter(|(one, all)| {
            let whole = before.whole_clips(&Clips::from([*one]));
            whole.is_ok_and(|w| w == **all)
        });
        let first = self.selection.or(first.map(|f| f.0));
        let lined = match &command {
            Command::Notes(midi_ops::Change::Quantize(how)) => how.audio && !how.notes(),
            command => matches!(
                command,
                Command::Snap(_) | Command::Space(_) | Command::Quantize
            ),
        };
        let drawn = self.drawn() && !lined;
        let (span, selection) = (self.span.clone(), self.selection);
        let (target, chosen) = (self.paste_target, self.chosen());
        let steady = command.steady(&before, &next);
        self.editing.steady = steady;
        self.editing.carry = matches!(
            command,
            Command::Nudge(..)
                | Command::NudgeEnd(..)
                | Command::Slip(..)
                | Command::Gain(gain_commands::Gain::Effects(
                    clip_effects::Edit::Apply | clip_effects::Edit::Bypass
                ))
        );
        // The clips of the first of several trims stay the ones to trim.
        let trimmed = match &command {
            Command::NudgeEnd(clips, ..) => {
                let own = || area.as_ref().map(|a| a.clips.clone());
                clips.clone().or_else(own)
            }
            _ => None,
        };
        let shown = match same {
            true => Ok(()),
            false => self.refresh(next, self.path.clone(), pool),
        };
        self.editing.carry = false;
        if let Err(e) = shown {
            // Written a moment ago for this step, and nothing refers to it.
            for file in &done.files {
                let _ = std::fs::remove_file(file);
            }
            return Err(e);
        }
        self.paste_target = target;
        self.board.chosen = chosen;
        // A range the user drew stays one. Clips can lie among others, which a
        // range around them would take in.
        match (done.range, area) {
            (Some(range), Some(mut area)) => {
                area.range = range;
                let doc = self.doc.as_ref().ok_or("open a session")?;
                let span = area.span();
                if !drawn && untouched(&before, doc, &area.clips, &span) {
                    self.selection = match command {
                        Command::Repeat(_) => done.clip,
                        _ => first.and_then(|one| follow(&before, doc, one, steady)),
                    };
                } else {
                    self.editing.made = (!drawn).then(|| span.clone());
                    self.span = Some(span);
                }
            }
            // Notes have no clips to select again.
            (Some(range), None) if span.is_some() => {
                let tracks = span.as_ref().map(|s| s.tracks());
                self.span = tracks.map(|t| tools::Span::over(t, &range));
            }
            _ => {
                self.span = span;
                let doc = self.doc.as_ref();
                let kept = selection.filter(|_| !matches!(command, Command::Delete));
                self.selection = kept.and_then(|one| follow(&before, doc?, one, steady));
            }
        }
        if let Some(clips) = trimmed {
            self.editing.trims = self.span.clone().zip(self.held(clips));
        }
        self.settle_point();
        if !same {
            self.history.record(before);
        }
        if let Command::SeparateBeats(_, beats) = command {
            self.keep_beats(&beats);
        }
        self.status = done.status;
        Ok(())
    }
    fn apply(&self, doc: &mut Session, pool: &mut MediaPool, command: &Command) -> Result<Done> {
        let shuffle = self.mode == tools::Mode::Shuffle;
        let follow = !self.editing.apart;
        if command.takes_audio() && self.area().is_ok_and(|a| a.holds_notes(doc)) {
            return Err("this works on audio clips. Leave out the MIDI clips.".into());
        }
        Ok(match command {
            Command::Meter(bar, meter, reach, realign) => {
                doc.change_meter(*bar, *meter, *reach, *realign)?;
                let bar = rulers::numbered(doc.first_bar(), *bar);
                let status = format!("{}/{} from bar {bar}", meter.beats, meter.unit);
                status.as_str().into()
            }
            Command::InsertTime(from, to, meter, realign) => {
                doc.insert_time(*from, *to, *meter, *realign)?;
                let bar = rulers::numbered(doc.first_bar(), from.bar);
                let status = format!("Time inserted at {bar}|{}", from.beat);
                status.as_str().into()
            }
            Command::CutTime(from, to, realign) => {
                doc.cut_time(*from, *to, *realign)?;
                let bar = rulers::numbered(doc.first_bar(), from.bar);
                let status = format!("Time cut at {bar}|{}", from.beat);
                status.as_str().into()
            }
            Command::InsertFrames(range, shifts) => {
                doc.insert_frames(range.clone(), *shifts)?;
                "Time inserted".into()
            }
            Command::CutFrames(range, shifts) => {
                doc.cut_frames(range.clone(), *shifts)?;
                "Time cut".into()
            }
            Command::SongStart(to, along, number) => {
                doc.move_song_start(*to, *along, *number)?;
                "Song start moved".into()
            }
            Command::Renumber(from, to) => {
                doc.renumber_bars(*from, *to)?;
                let status = format!("Bar {from} is now bar {to}");
                status.as_str().into()
            }
            Command::Notes(change) if change.both().is_some() => {
                let (own, sound, what) = change.both().ok_or("choose what to change")?;
                // The selection that comes out keeps to the clips of this one,
                // whether they are meant or not.
                let area = self.work();
                let hand = self.by_hand();
                let beside = area
                    .as_ref()
                    .ok()
                    .map(|a| (a.tracks.clone(), a.clips.clone()));
                // Notes that were chosen themselves are meant alone. A clip that
                // was chosen after them is, too.
                let audio = sound && !(hand && own);
                let holds = |&(t, c): &(usize, usize)| doc.tracks[t].clips[c].holds_notes();
                // All of a clip or group that was chosen last is meant, whichever part of
                // it was clicked, and no notes that were chosen before.
                let clip = !hand && !self.ranged() && self.selection.is_some();
                let all = area.as_ref().map(|a| a.clips.clone()).unwrap_or_default();
                let inside = clip.then(|| doc.notes_of(&all)).transpose()?;
                let inside = inside.filter(|notes| audio || !notes.is_empty());
                let mut audio = audio.then_some(area).transpose();
                if let Ok(Some(area)) = &mut audio {
                    // The notes of MIDI clips change, and the clips stay where they are.
                    area.clips.retain(|one| !holds(one));
                    let whole = (!area.clips.is_empty()).then(|| doc.whole_clips(&area.clips));
                    if whole.transpose()?.is_some_and(|all| all.iter().any(holds)) {
                        return Err("a clip group here has audio and MIDI clips. Ungroup it, \
                                    or turn off Audio Clips"
                            .into());
                    }
                }
                // Either may be missing from a selection that has the other.
                // A clip without any asks for none.
                let none = inside.as_ref().is_some_and(|notes| notes.is_empty());
                let notes = (own && !none).then(|| inside.map_or_else(|| self.picked_notes(), Ok));
                let notes = notes.transpose();
                let (notes, audio) = match (notes, audio) {
                    (Err(e), Ok(None)) | (Ok(None), Err(e)) => return Err(e),
                    (notes, audio) => (notes.ok().flatten(), audio.ok().flatten()),
                };
                let audio = audio.filter(|a| notes.is_none() || !a.clips.is_empty());
                if notes.is_none() && audio.is_none() {
                    return Err("select notes or audio clips first".into());
                }
                let count = |n: usize, what| match n {
                    1 => format!("1 {what}"),
                    n => format!("{n} {what}s"),
                };
                let mut said = vec![];
                let mut range = None;
                if let Some(audio) = &audio {
                    let clips = audio.whole()?;
                    if follow {
                        let moves = change.moves(doc, clips)?;
                        let moved = doc.carried(&moves);
                        doc.carry_automation(&moved)?;
                    }
                    change.apply_audio(doc, clips)?;
                    said.push(count(clips.len(), "clip"));
                    if notes.is_none() && self.ranged() {
                        range = Some(doc.clip_range(clips)?);
                    }
                }
                if let Some(notes) = &notes {
                    let now = change.apply(doc, notes)?;
                    said.push(count(now.len(), "note"));
                    let beside = beside.as_ref().map(|(tracks, clips)| (tracks, clips));
                    if !hand && self.ranged() {
                        range = Some(self.around(doc, &now, beside)?);
                    }
                    self.editors.changed.replace(Some(now));
                }
                let mut done = Done::from(format!("{what} {}", said.join(" and ")).as_str());
                done.range = range;
                done
            }
            Command::Notes(change) => {
                let notes = change.apply(doc, &self.picked_notes()?)?;
                let what = match change {
                    midi_ops::Change::Velocity(..) => "Velocity",
                    midi_ops::Change::Duration(..) => "Duration",
                    midi_ops::Change::Transpose(_) => "Pitch",
                    _ => "Timing",
                };
                let plural = if notes.len() == 1 { "" } else { "s" };
                let status = format!("{what} of {} note{plural} changed", notes.len());
                self.editors.changed.replace(Some(notes));
                status.as_str().into()
            }
            Command::EditLock => {
                let on = doc.toggle_edit_lock(self.work()?.whole()?)?;
                if on { "Edit locked" } else { "Edit unlocked" }.into()
            }
            Command::TimeLock => {
                let on = doc.toggle_time_lock(self.work()?.whole()?)?;
                if on { "Time locked" } else { "Time unlocked" }.into()
            }
            Command::Front(true) => {
                doc.bring_to_front(self.work()?.whole()?)?;
                "Brought to front".into()
            }
            Command::Front(false) => {
                doc.send_to_back(self.work()?.whole()?)?;
                "Sent to back".into()
            }
            Command::Mute => {
                let whole = doc.whole_clips(self.work()?.whole()?)?;
                let on = whole.iter().any(|&(t, c)| !doc.tracks[t].clips[c].muted);
                set_muted(doc, &whole, on, self.editing.allow)?;
                if on { "Muted" } else { "Unmuted" }.into()
            }
            &Command::Reclock(ppm) => {
                doc.reclock(ppm, &self.path, pool)?;
                format!("Re-clocked session by {ppm:+} ppm · picture and timecode unchanged")
                    .as_str()
                    .into()
            }
            &Command::Clock(to, keep) => {
                doc.set_timecode(to, keep)?;
                let (start, rate) = (to.rate.show(to.start), to.rate.name());
                Done {
                    status: format!("Session starts at {start} at {rate} fps"),
                    range: None,
                    clip: None,
                    files: vec![],
                }
            }
            &Command::Depth(to) => {
                doc.set_pan_depth(to);
                Done {
                    status: format!("Pan depth {:.1} dB", to.decibels()),
                    range: None,
                    clip: None,
                    files: vec![],
                }
            }
            Command::Video(cut) => doc.cut_video(cut)?.into(),
            &Command::Saturation(master) => {
                doc.grouping.saturation = master;
                "Mixer Saturation changed".into()
            }
            &Command::StripSaturation(i, channel) => {
                let t = doc.tracks.get_mut(i).ok_or("Unknown track")?;
                if t.kind() != brotools_engine::Kind::Audio || t.props.aside || t.frozen.is_some() {
                    return Err("Choose an unfrozen audio track".into());
                }
                t.props.saturation = channel;
                "Track saturation changed".into()
            }
            &Command::Compensate(on) => {
                doc.compensate(on);
                let on = if on { "on" } else { "off" };
                format!("Delay Compensation is {on}").as_str().into()
            }
            &Command::Coding(to) => {
                doc.grouping.coding = to;
                "Color coding changed".into()
            }
            &Command::Delay(track, to) => {
                doc.set_delay(track, to)?;
                format!("Delay of {} changed", doc.tracks[track].name)
                    .as_str()
                    .into()
            }
            &Command::Bits(to) => {
                doc.bit_depth = to;
                Done {
                    status: format!("New recordings are {}", bits(to)),
                    range: None,
                    clip: None,
                    files: vec![],
                }
            }
            &Command::Container(to) => {
                doc.container = to;
                Done {
                    status: format!("New recordings are {}", container(to)),
                    range: None,
                    clip: None,
                    files: vec![],
                }
            }
            &Command::Interleaved(on) => {
                doc.split_stereo = !on;
                let how = match on {
                    true => "are interleaved",
                    false => "get a file for each side",
                };
                Done {
                    status: format!("New stereo recordings {how}"),
                    range: None,
                    clip: None,
                    files: vec![],
                }
            }
            &Command::Color(Paint::Tracks, color) => {
                let tracks = self.painted_tracks().ok_or("select a track first")?;
                if self.span.is_some() {
                    // The lanes in the range, without other takes of them.
                    let rows = &doc.linked(tracks.iter().copied()) | &tracks;
                    for t in rows {
                        doc.tracks[t].props.color = color;
                    }
                } else {
                    doc.set_color(&tracks, color)?;
                }
                "Colored the track".into()
            }
            &Command::Color(Paint::Clips, color) => {
                let clips = self.area()?.whole()?.clone();
                doc.color_clips(&clips, color)?;
                "Colored the clips".into()
            }
            Command::Delete => {
                let area = self.work()?;
                self.delete(doc, &area, shuffle, follow)?;
                "Cleared".into()
            }
            Command::Split => {
                // The picked clip on its own track, and on the others of the
                // edit group what the cursor stands on.
                let mut clips = Clips::from_iter(self.selection);
                let own = match clips.is_empty() {
                    true => Clips::new(),
                    false => doc.whole_clips(&clips)?,
                };
                for t in self.under_cursor()? {
                    if !own.iter().any(|c| c.0 == t) {
                        let hit = top(&doc.tracks[t].clips, self.insertion());
                        clips.extend(hit.map(|c| (t, c)));
                    }
                }
                if hidden(doc, &clips)? {
                    return Err(HIDDEN.into());
                }
                doc.separate_clips(&clips, self.insertion())?;
                "Separated at the cursor".into()
            }
            Command::Move(track, clip, to) => {
                let found = doc.tracks.get(*track).and_then(|t| t.clips.get(*clip));
                let from = found.ok_or("choose a clip")?.start;
                let by = i128::from(*to) - i128::from(from);
                let by = i64::try_from(by).map_err(
                    |_| "this is too far for one move, so take it half of the way first",
                )?;
                let one = (*track, *clip);
                let clips = match self.selection == Some(one) && !self.ranged() {
                    true => self.work()?.whole()?.clone(),
                    false => Clips::from([one]),
                };
                if hidden(doc, &clips)? {
                    return Err(HIDDEN.into());
                }
                follow::nudge(doc, &clips, by, follow)?;
                "Moved".into()
            }
            Command::SeparateOnGrid(ahead) => {
                let area = self.work()?;
                let rate = doc.sample_rate;
                let ahead = self.frames_of(*ahead);
                // The lines whose cuts come to lie inside the selection.
                let later = |at: u64| at.saturating_add(ahead);
                let reach = later(area.range.start)..later(area.range.end);
                let lines = grid_lines(&self.score, rate, self.grid_value(), &reach)?;
                let cuts = lines.into_iter().map(|l| l.saturating_sub(ahead));
                let mut cuts = cuts.collect::<Vec<_>>();
                cuts.retain(|c| area.range.start < *c && *c < area.range.end);
                for pair in cuts.chunks(2) {
                    // A lone cut at the end is paired with the end of time.
                    let end = pair.get(1).copied().unwrap_or(u64::MAX);
                    doc.separate_range(&area.tracks, pair[0]..end)?;
                }
                "Separated on the grid".into()
            }
            Command::SeparateBeats(cuts, _) => {
                let area = self.work()?;
                doc.separate_beats(&area.tracks, cuts)?;
                Done {
                    range: Some(area.range),
                    ..Done::from("Separated at the beat triggers")
                }
            }
            Command::MarkBeats(marks, meter, stay) => {
                doc.mark_beats(marks, *meter, *stay)?;
                let status = format!("{} bar|beat markers made", marks.len());
                status.as_str().into()
            }
            Command::Conform(moves) => {
                let area = self.work()?;
                area.whole()?;
                if follow {
                    let moved = doc.carried(moves);
                    doc.carry_automation(&moved)?;
                }
                doc.conform_clips(moves)?;
                Done {
                    range: Some(area.range),
                    ..Done::from("Conformed to the bars and beats")
                }
            }
            Command::Smooth(fade) => {
                let area = self.work()?;
                let range = area.range.clone();
                let done = doc.smooth_clips(&self.path, pool, &area.tracks, area.range, *fade)?;
                let status = match done {
                    true => "Smoothed the edits",
                    false => "There is nothing to smooth here",
                };
                Done {
                    range: Some(range),
                    ..Done::from(status)
                }
            }
            Command::SeparateAt(cuts) => {
                doc.separate_at(cuts)?;
                "Separated at transients".into()
            }
            Command::Heal => {
                let area = self.work()?;
                let count = doc.heal_separation(&area.tracks, area.range)?;
                let s = if count == 1 { "" } else { "s" };
                format!("Healed {count} separation{s}").as_str().into()
            }
            Command::Consolidate => {
                let area = self.work()?;
                let range = area.range.clone();
                let now = self.doc.as_ref().ok_or("open a session")?;
                let reserved = self.history.reserved(&self.path, now);
                let (path, tracks) = (&self.path, &area.tracks);
                let files = doc.consolidate_clips(path, pool, tracks, area.range, &reserved)?;
                Done {
                    status: format!("Consolidated into {} new files", files.len()),
                    range: Some(range),
                    clip: None,
                    files,
                }
            }
            Command::Trim(cut) => {
                match *cut {
                    Cut::ToSelection => {
                        let area = self.area()?;
                        if hidden(doc, &area.touched(doc))? {
                            return Err(HIDDEN.into());
                        }
                        doc.trim_clips(&area.tracks, Trim::To(area.range))?;
                    }
                    Cut::StartToInsertion | Cut::EndToInsertion => {
                        let tracks = self.under_cursor()?;
                        let hit = |&t: &usize| Some((t, doc.top_clip(t, self.insertion())?));
                        if hidden(doc, &tracks.iter().filter_map(hit).collect())? {
                            return Err(HIDDEN.into());
                        }
                        let to = match cut {
                            Cut::StartToInsertion => Trim::StartTo(self.insertion()),
                            _ => Trim::EndTo(self.insertion()),
                        };
                        doc.trim_clips(&tracks, to)?;
                    }
                    Cut::Fill(start, end) => {
                        let area = self.work()?;
                        let clips = area.touched(doc);
                        let reach = (start, end, area.range);
                        self.draw_out(doc, pool, &clips, &reach)?;
                    }
                    Cut::File(start, end) => {
                        let reach = (start, end, 0..u64::MAX);
                        self.draw_out(doc, pool, self.work()?.whole()?, &reach)?;
                    }
                }
                "Trimmed".into()
            }
            &Command::Fade(ahead) => {
                let tracks = self.under_cursor()?;
                let hit = |&t: &usize| Some((t, doc.top_clip(t, self.insertion())?));
                let clips = tracks.iter().filter_map(hit).collect::<Clips>();
                if clips.is_empty() {
                    return Err("place the cursor inside a clip".into());
                }
                if hidden(doc, &clips)? {
                    return Err(HIDDEN.into());
                }
                let zone = match ahead {
                    true => tools::Zone::FadeIn,
                    false => tools::Zone::FadeOut,
                };
                for (t, c) in clips {
                    clip_members(doc, t, c)?;
                    if doc.tracks[t].frozen.is_some() {
                        let name = &doc.tracks[t].name;
                        return Err(format!("{name} is frozen. Unfreeze it to edit it.").into());
                    }
                    let old = &mut doc.tracks[t].clips[c];
                    let mut new = tools::fade_to(old, zone, self.insertion())?;
                    self.preferences.usual.shape(old, &mut new);
                    may_change(old, &new, self.editing.allow)?;
                    *old = new;
                }
                "Faded".into()
            }
            Command::Crossfade => {
                let at = Some(self.insertion());
                let tracks = self.under_cursor()?;
                // Both sides of every pair, before either changes.
                for &t in &tracks {
                    if !doc.tracks[t].clips.is_empty() {
                        clip_members(doc, t, 0)?;
                    }
                }
                for t in tracks {
                    doc.tracks[t].crossfade(at, self.preferences.usual.fades[2])?;
                }
                "Crossfaded".into()
            }
            Command::Space(gap) => {
                let clips = self.work()?.whole()?.clone();
                if follow {
                    let moved = doc.carried(&doc.spacing_moves(&clips, *gap)?);
                    doc.carry_automation(&moved)?;
                }
                doc.space_clips(&clips, *gap)?;
                let mut done = Done::from("Spaced clips");
                if self.ranged() {
                    done.range = Some(doc.clip_range(&clips)?);
                }
                done
            }
            Command::Snap(to) => {
                let clips = self.work()?.whole()?.clone();
                if follow {
                    let moved = doc.carried(&doc.snap_moves(&clips, *to)?);
                    doc.carry_automation(&moved)?;
                }
                doc.snap_clips(&clips, *to)?;
                let mut done = Done::from("Snapped");
                // Tracks move apart, so a range no longer fits all of them.
                if self.ranged() {
                    let moved = doc.clip_range(&self.work()?.clips)?;
                    done.range = Some(moved);
                }
                done
            }
            Command::Shift(by) => {
                let mut done = Done::from("Shifted");
                let area = self.work()?;
                if self.ranged() {
                    let old = area.range.clone();
                    done.range = Some(doc.shift_range(&area.tracks, area.range, *by)?);
                    if follow {
                        let all = area.tracks.iter().map(|&t| (t, vec![(old.clone(), *by)]));
                        doc.carry_automation(&all.collect())?;
                    }
                } else {
                    follow::nudge(doc, area.whole()?, *by, follow)?;
                }
                done
            }
            &Command::Nudge(by, later) => {
                let area = self.work()?;
                let clips = area.whole()?;
                let by = self.nudge_by(doc, area.range.start, by, later)?;
                follow::nudge(doc, clips, by, follow)?;
                let mut done = Done::from("Nudged");
                if self.ranged() {
                    let to = |at: u64| at.checked_add_signed(by).ok_or("the nudge is too long");
                    done.range = Some(to(area.range.start)?..to(area.range.end)?);
                }
                done
            }
            &Command::Slip(by, later) => {
                let area = self.work()?;
                let clips = area.whole()?;
                // One step for all of them, from where the first one begins.
                let starts = clips.iter().map(|&(t, c)| doc.tracks[t].clips[c].start);
                let at = starts.min().unwrap_or(area.range.start);
                let to = by.reach(at, later, &rulers::Bars::new(doc, &self.score));
                let to = to.ok_or("the nudge is too long")?;
                let by = i64::try_from(to - i128::from(at))?;
                let (rate, path) = (doc.sample_rate, &self.path);
                let most = |c: &Clip| {
                    let known = pool.length(path, rate, c);
                    known.unwrap_or(c.offset + c.frames)
                };
                permit(self.allowed(), doc, |doc| doc.slip_clips(clips, by, most))?;
                let mut done = Done::from("Nudged what is in the clips");
                if self.ranged() {
                    done.range = Some(area.range.clone());
                }
                done
            }
            &Command::NudgeEnd(ref clips, start, by, later) => {
                let area = self.work()?;
                let clips = match clips {
                    Some(clips) => clips.clone(),
                    None => area.whole()?.clone(),
                };
                if hidden(doc, &clips)? {
                    return Err(HIDDEN.into());
                }
                self.nudge_ends(doc, pool, &clips, (start, by, later))?;
                let mut done = Done::from("Trimmed");
                // The clips stay wholly selected, for the next press.
                if self.ranged() {
                    let now = doc.clip_range(&clips)?;
                    done.range = Some(match start {
                        true => now.start.min(area.range.end)..area.range.end,
                        false => area.range.start..now.end,
                    });
                }
                done
            }
            Command::Repeat(times) if self.ranged() => {
                let span = self.span.as_ref().ok_or("select a range first")?;
                let made = clipboard::repeat(doc, span, *times, shuffle, follow)?;
                let first = self.area().ok().and_then(|a| a.clips.first().copied());
                Done {
                    clip: first.map(|c| (c.0, doc.tracks[c.0].clips.len() - 1)),
                    range: Some(made),
                    ..format!("Repeated {times} times").as_str().into()
                }
            }
            Command::Repeat(times) => {
                let area = self.work()?;
                let strangers = strangers(doc, &area);
                if strangers && shuffle {
                    return Err("shuffle needs a clip without others in its range".into());
                }
                let held = clipboard::Audio::members(doc, &area, follow)?;
                let made = if held.has_note_clips() {
                    let on = [area.tracks.iter().copied().collect(), vec![]];
                    held.repeat(doc, &on, area.range.end, *times, shuffle, follow)?
                } else if strangers {
                    repeat_members(doc, &area, *times, follow)?
                } else {
                    let range = area.range.clone();
                    if follow {
                        repeat_pieces(doc, &area, *times, shuffle)?;
                    }
                    doc.repeat_range(&area.tracks, range, *times, shuffle)?
                };
                // Copies are added behind the clips of their track.
                let clip = area
                    .clips
                    .first()
                    .map(|c| (c.0, doc.tracks[c.0].clips.len() - 1));
                Done {
                    clip,
                    range: Some(made),
                    ..format!("Repeated {times} times").as_str().into()
                }
            }
            Command::Silence => {
                let area = self.work()?;
                if follow {
                    follow::silence(doc, &area.tracks, area.range.clone(), shuffle)?;
                }
                doc.insert_silence(&area.tracks, area.range, shuffle)?;
                "Inserted silence".into()
            }
            Command::Group => {
                let area = self.work()?;
                doc.group_clips(&area.tracks, area.range.clone(), None)?;
                Done {
                    range: Some(area.range),
                    ..Done::from("Grouped")
                }
            }
            Command::Ungroup { all } => {
                doc.ungroup_clips(self.work()?.whole()?, *all)?;
                self.kept("Ungrouped")?
            }
            Command::Regroup => {
                let area = self.work()?;
                let clips = area.whole()?;
                doc.regroup_clips(clips)?;
                Done {
                    range: Some(doc.clip_range(clips)?),
                    ..Done::from("Regrouped")
                }
            }
            Command::Loop(to, fade) => {
                let area = self.work()?;
                let clips = area.whole()?;
                doc.loop_clips(clips, *to, *fade)?;
                // The first pass keeps its place among the clips.
                Done {
                    range: Some(doc.clip_range(clips)?),
                    ..Done::from("Looped")
                }
            }
            Command::Unloop(how) => {
                doc.unloop_clips(self.work()?.whole()?, *how)?;
                self.kept("Unlooped")?
            }
            Command::Rename(names) => {
                if hidden(doc, &names.iter().map(|n| n.0).collect())? {
                    return Err(HIDDEN.into());
                }
                for (clip, name) in names {
                    doc.rename_clips(&Clips::from([*clip]), name)?;
                }
                "Renamed".into()
            }
            Command::ClearGain => {
                let (said, _) = self.change_gain(doc, pool, gain_commands::Gain::Clear, None)?;
                said.as_str().into()
            }
            Command::Gain(_) | Command::GainOf(..) => {
                let (how, on) = match command {
                    Command::GainOf(clip, how) => (*how, Some(*clip)),
                    Command::Gain(how) => (*how, None),
                    _ => return Err("choose a command of clip gain".into()),
                };
                let (said, files) = self.change_gain(doc, pool, how, on)?;
                Done {
                    files,
                    ..said.as_str().into()
                }
            }
            Command::Sync => {
                doc.set_sync_point(&self.under_cursor()?, self.insertion())?;
                "Identified the sync point".into()
            }
            Command::Unsync => {
                doc.remove_sync_points(self.work()?.whole()?)?;
                "Removed the sync point".into()
            }
            Command::Quantize => {
                let clips = self.work()?.whole()?.clone();
                let grid = self.grid_value();
                if follow {
                    let moved = doc.carried(&doc.grid_moves(&clips, grid)?);
                    doc.carry_automation(&moved)?;
                }
                doc.quantize_clips(&clips, grid)?;
                let mut done = Done::from("Quantized to the grid");
                if self.ranged() {
                    done.range = Some(doc.clip_range(&self.work()?.clips)?);
                }
                done
            }
            Command::ToMain => {
                let area = self.work()?;
                let mut takes = std::collections::BTreeMap::new();
                for &t in &area.tracks {
                    if let Some(take) = doc.tracks[t].take.filter(|t| t.lane != 0) {
                        let row = takes.entry(take.group).or_insert((take.lane, t));
                        if row.0 != take.lane {
                            return Err("select one take of each track".into());
                        }
                    }
                }
                if takes.is_empty() {
                    return Err("select a range on an alternate take".into());
                }
                for (_, t) in takes.into_values() {
                    doc.comp_take(t, area.range.clone())?;
                }
                "Copied the selection to the main playlist".into()
            }
            Command::Special(how) => self.special(doc, *how)?.as_str().into(),
            Command::Strip(found, how, naming) => {
                doc.strip_silence(found, *how, naming.as_ref())?;
                self.kept(match how {
                    Strip::Strip => "Stripped silence",
                    Strip::Extract => "Extracted silence",
                    Strip::Separate => "Separated at silences",
                })?
            }
        })
    }
    /// The time that was selected stays so, though the clips in it changed.
    fn kept(&self, status: &str) -> Result<Done> {
        Ok(Done {
            range: Some(self.area()?.range),
            ..Done::from(status)
        })
    }
    fn delete(&self, doc: &mut Session, area: &Area, shuffle: bool, follow: bool) -> Result<()> {
        let whole = area.whole()?;
        for &(t, c) in whole {
            let clip = &doc.tracks[t].clips[c];
            if clip.props.lock.edit && !self.editing.allow {
                return Err(Box::new(Held(clip.title())));
            }
        }
        if !shuffle {
            if follow {
                follow::clear(doc, whole)?;
            }
            for &(t, c) in whole.iter().rev() {
                doc.tracks[t].clips.remove(c);
            }
            return Ok(());
        }
        const OVERLAPS: &str = "shuffle delete requires a clip without overlaps";
        let grouped = |&(t, c): &(usize, usize)| !doc.tracks[t].clips[c].props.groups.is_empty();
        if whole.iter().any(grouped) {
            // Only what the group covers may go along with it.
            if strangers(doc, area) {
                return Err(OVERLAPS.into());
            }
            if follow {
                doc.close_along(&area.tracks, area.range.clone())?;
            }
            doc.clear_range(&area.tracks, area.range.clone(), true)?;
            return Ok(());
        }
        // The two sides of a pair close up together.
        for (t, all) in follow::spans(doc, whole) {
            let own = BTreeSet::from([t]);
            for range in all {
                for side in doc.linked([t]) {
                    let clips = doc.tracks[side].clips.iter();
                    let hit = |c: &&Clip| c.start < range.end && range.start < c.start + c.frames;
                    if clips.filter(hit).count() != 1 {
                        return Err(OVERLAPS.into());
                    }
                }
                if follow {
                    doc.close_along(&own, range.clone())?;
                }
                doc.clear_range(&own, range, true)?;
            }
        }
        Ok(())
    }
    /// Move the ends of clips outwards, up to the next clip on the track and
    /// no further than the recording goes.
    fn draw_out(
        &self,
        doc: &mut Session,
        pool: &MediaPool,
        clips: &Clips,
        (start, end, reach): &(bool, bool, Range<u64>),
    ) -> Result<()> {
        if clips.is_empty() {
            return Err("select clips to trim".into());
        }
        let rate = doc.sample_rate;
        let mut done = Clips::new();
        for &(t, c) in clips {
            if done.contains(&(t, c)) {
                continue;
            }
            let members = clip_members(doc, t, c)?;
            done.extend(members.iter().map(|&m| (m, c)));
            let clip = doc.tracks[t].clips[c].clone();
            let last = clip.start + clip.frames;
            let rows = doc.tracks[t].clips.iter().enumerate();
            let others = rows.filter(|(j, _)| *j != c).map(|(_, o)| o);
            let (mut from, mut to) = (reach.start, reach.end);
            for other in others {
                let stop = other.start + other.frames;
                if other.start < clip.start {
                    from = from.max(stop);
                }
                if stop > last {
                    to = to.min(other.start);
                }
            }
            for &m in &members {
                let side = &doc.tracks[m].clips[c];
                let length = pool.length(&self.path, rate, side);
                let length = length.ok_or("the recording is not loaded")?;
                from = from.max(clip.start.saturating_sub(side.offset));
                let rest = length.saturating_sub(side.offset);
                to = to.min(clip.start.saturating_add(rest));
            }
            let mut edit = clip.clone();
            if *start {
                let to = from.min(clip.start);
                edit = tools::drag_edge(&edit, tools::Zone::TrimStart, to, None)?;
            }
            if *end {
                edit = tools::drag_edge(&edit, tools::Zone::TrimEnd, to.max(last), None)?;
            }
            for m in members {
                let side = &mut doc.tracks[m].clips[c];
                let new = match m == t {
                    true => edit.clone(),
                    false => paired_edit(&clip, &edit, side)?,
                };
                may_change(side, &new, self.editing.allow)?;
                *side = new;
            }
        }
        Ok(())
    }

    /// Whether the selected range is one that the user chose.
    fn drawn(&self) -> bool {
        self.ranged() && self.span != self.editing.made
    }
    /// Remember the selection that a new one takes the place of.
    pub(super) fn follow_selection(&mut self) {
        if let Some(drag) = &self.drag {
            if matches!(drag, tools::Drag::Select) {
                self.editing.trims = None;
                self.editing.made = None;
            }
            return;
        }
        let clip = || {
            let (t, c) = self.selection?;
            Some(Kept {
                span: self.area().ok()?.span(),
                made: false,
                clip: Some((t, c)),
                lost: false,
            })
        };
        let now = match &self.span {
            Some(span) if !span.range().is_empty() => Some(Kept {
                span: span.clone(),
                made: !self.drawn(),
                clip: None,
                lost: false,
            }),
            _ => clip(),
        };
        let trims = self.editing.trims.as_ref();
        if trims.is_some_and(|t| self.span.as_ref() != Some(&t.0)) {
            // The same range drawn again is a new one.
            self.editing.trims = None;
        }
        let same = match (&now, &self.editing.seen) {
            (Some(a), Some(b)) => a.same(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if let Some(old) = std::mem::replace(&mut self.editing.seen, now)
            && !same
        {
            self.editing.last = Some(old);
        }
    }
    pub(super) fn reselect(&mut self, how: Select) -> Result<()> {
        self.choose_time(how)?;
        self.picked();
        Ok(())
    }
    fn choose_time(&mut self, how: Select) -> Result<()> {
        self.follow_selection();
        let tracks = self.doc.as_ref().ok_or("open a session")?.tracks.len();
        if how == Select::Restore {
            let last = self.editing.last.clone();
            let last = last.filter(|k| *k.span.tracks().end() < tracks);
            let last = last.ok_or("there is no earlier selection")?;
            if !self.lane_shown(Some(&last.span)) {
                return Err("the automation lane of that selection is closed".into());
            }
            let Kept { span, made, .. } = last;
            let Some((t, c)) = last.clip else {
                self.editing.made = made.then(|| span.clone());
                return self.mark(span);
            };
            // The range around a clip that is gone would select others.
            if last.lost {
                return Err("the clips on the track of that selection have changed".into());
            }
            // It can have been moved or trimmed since, or hidden.
            let doc = self.doc.as_ref().ok_or("open a session")?;
            if !board::seen(doc, t) {
                return Err(HIDDEN.into());
            }
            self.pick_clip(t, c);
            let now = self.area()?.span();
            self.mark(now)?;
            self.pick_clip(t, c);
            return Ok(());
        }
        let moves = matches!(
            how,
            Select::SameKind { .. }
                | Select::Up
                | Select::Down
                | Select::ExtendUp
                | Select::ExtendDown
                | Select::RemoveTop
                | Select::RemoveBottom
        );
        let derived = self.selection.is_some() || self.ranged() && !self.drawn();
        // The insertion point can be moved between tracks as well.
        let point = self.paste_target.filter(|_| self.selection.is_none());
        let point = point.map(|t| tools::Span::new(t, self.insertion()));
        let now = match &self.span {
            Some(span) => span.clone(),
            None => match self.area() {
                Ok(area) => area.span(),
                Err(e) => point.filter(|_| moves).ok_or(e)?,
            },
        };
        let range = now.range();
        let length = range.end - range.start;
        if length == 0 && !moves {
            return Err("select a range first".into());
        }
        let (first, last) = now.tracks().into_inner();
        let far = "the selection would leave the session";
        // Hidden tracks are passed over.
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let above = |t: usize| (0..t).rev().find(|&i| board::seen(doc, i));
        let below = |t: usize| (t + 1..tracks).find(|&i| board::seen(doc, i));
        let (range, first, last) = match how {
            Select::Restore => return Ok(()),
            Select::Double => {
                let end = range.end.checked_add(length).ok_or(far)?;
                (range.start..end, first, last)
            }
            Select::Halve if length < 2 => return Err("the selection is too short".into()),
            Select::Halve => (range.start..range.start + length / 2, first, last),
            Select::Left => {
                let start = range.start.checked_sub(length).ok_or(far)?;
                (start..range.start, first, last)
            }
            Select::Right => {
                let end = range.end.checked_add(length).ok_or(far)?;
                (range.end..end, first, last)
            }
            Select::SameKind { down, extend } => {
                let edge = if down { last } else { first };
                let kind = doc.tracks.get(edge).ok_or(far)?.kind();
                let same = |i: &usize| board::seen(doc, *i) && doc.tracks[*i].kind() == kind;
                let next = if down {
                    (edge + 1..tracks).find(same)
                } else {
                    (0..edge).rev().find(same)
                }
                .ok_or("no further visible track of this kind")?;
                // A span is contiguous. Keep its visible height on a move and
                // the opposite boundary on an extension.
                let height = (first..=last)
                    .filter(|&i| board::seen(doc, i))
                    .count()
                    .saturating_sub(1);
                if down {
                    let top = if extend {
                        first
                    } else {
                        (0..=next)
                            .rev()
                            .filter(|&i| board::seen(doc, i))
                            .nth(height)
                            .ok_or(far)?
                    };
                    (range, top, next)
                } else {
                    let bottom = if extend {
                        last
                    } else {
                        (next..tracks)
                            .filter(|&i| board::seen(doc, i))
                            .nth(height)
                            .ok_or(far)?
                    };
                    (range, next, bottom)
                }
            }
            Select::Up => {
                let up = above(first).ok_or("there is no track above")?;
                (range, up, above(last).unwrap_or(up))
            }
            Select::ExtendUp => {
                let up = above(first).ok_or("there is no track above")?;
                (range, up, last)
            }
            Select::Down | Select::ExtendDown => {
                let down = below(last).ok_or("there is no track below")?;
                match how {
                    Select::Down => (range, below(first).unwrap_or(down), down),
                    _ => (range, first, down),
                }
            }
            Select::RemoveTop | Select::RemoveBottom if first == last => {
                return Err("only one track is selected".into());
            }
            Select::RemoveTop => (range, below(first).unwrap_or(last).min(last), last),
            Select::RemoveBottom => (range, first, above(last).unwrap_or(first).max(first)),
        };
        let mut span = tools::Span::new(first, range.start);
        span.extend(last, range.end);
        if now.lane().is_some() {
            span = span.in_lane(now.lane());
            if span.tracks() != now.tracks() {
                span = span.leave_lane(self.end);
            }
        }
        self.reveal = Some(
            if matches!(
                how,
                Select::ExtendDown | Select::SameKind { down: true, .. }
            ) {
                last
            } else {
                first
            },
        );
        // What starts from picked clips or an edit's range was not drawn either.
        self.editing.made = derived.then(|| span.clone());
        self.mark(span)
    }
    /// Select a range, with the insertion point and the target at its start.
    pub(super) fn mark(&mut self, span: tools::Span) -> Result<()> {
        let latest = brotools_engine::LATEST;
        if span.range().end > self.end.max(latest) {
            return Err(format!("there is nothing beyond {latest} samples to select").into());
        }
        self.selection = None;
        self.editing.trims = None;
        self.zooming.toggle.forget_span();
        let first = *span.tracks().start();
        self.paste_target = Some(first);
        self.board.pick(first);
        // While the session plays the cursor belongs to the playback.
        if self.rests() {
            self.run(Action::Place(span.range().start))?;
        }
        self.span = Some(span);
        self.settle_point();
        Ok(())
    }
    /// Where a paste goes: the range that is selected, or else the cursor, as it
    /// is drawn. While the session plays that moves on from where it was put.
    pub(super) fn paste_place(&self) -> Range<u64> {
        let still = self.rests();
        let range = self.span.as_ref().map(tools::Span::range);
        let range = range.filter(|r| still || !r.is_empty());
        range.unwrap_or(self.insertion()..self.insertion())
    }
    /// An empty selection is the insertion point, which is where the cursor
    /// is. While the session plays the cursor belongs to the playback.
    pub(super) fn settle_point(&mut self) {
        let still = self.rests();
        if let Some(span) = self.span.as_ref().filter(|_| still)
            && span.range().is_empty()
        {
            let at = self.insertion()..self.insertion();
            let to = tools::Span::over(span.tracks(), &at).in_lane(span.lane());
            self.zooming.toggle.carry_point(span, &to);
            self.span = Some(to);
        }
    }
    /// Copy the selection behind itself and select both.
    pub(super) fn duplicate_and_extend(&mut self) -> Result<()> {
        let old = self.doc.clone().ok_or("open a session")?;
        let own = self.span.clone().filter(|_| self.ranged());
        if let Some(own) = own.filter(|_| self.area().is_err()) {
            self.run(Action::Duplicate)?;
            let end = self
                .span
                .as_ref()
                .map_or(own.range().end, |s| s.range().end);
            let range = own.range().start..end;
            self.span = Some(tools::Span::over(own.tracks(), &range));
            return Ok(());
        }
        let (from, drawn) = (self.area()?, self.drawn());
        self.run(Action::Duplicate)?;
        let mut area = self.area()?;
        area.range.start = from.range.start;
        let span = area.span();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if !drawn && untouched(&old, doc, &from.clips, &span) {
            self.status = "Duplicated · Other clips lie between, so the copy is selected".into();
            return Ok(());
        }
        self.editing.made = (!drawn).then(|| span.clone());
        self.span = Some(span);
        self.selection = None;
        Ok(())
    }
}

#[cfg(test)]
#[path = "edits_tests.rs"]
mod tests;
