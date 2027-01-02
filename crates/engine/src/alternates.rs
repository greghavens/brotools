//! Whole-clip alternate takes. Searching uses in-session information only.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchTime {
    Overlap,
    Start,
    #[default]
    StartEnd,
    Within,
    Any,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchCriteria {
    /// Current track and all its playlists. A recording track ID is not inferred.
    pub family: bool,
    /// Both clips must have been recorded on the same known native track.
    #[serde(default)]
    pub recorded: bool,
    pub name: bool,
    pub rating: bool,
    pub time: MatchTime,
}

/// The source clip is borrowed. Only a copy can be placed on the main playlist.
pub struct Alternate<'a> {
    pub clip: &'a Clip,
    pub track: Option<&'a str>,
    pub start: Option<u64>,
    guide: &'a Clip,
    lane: &'a Track,
    target: usize,
    other: Option<Box<Alternate<'a>>>,
    session: &'a Session,
}

fn valid_side(c: &Clip, lane: &Track) -> bool {
    c.frames > 0 && c.right.is_none() && !c.holds_notes() && compatible_warp(c, lane)
}

// A replacement must still be one editable pair. Matching cuts include
// every recording that influenced analysis, in the original channel order.
fn paired_warps([a, b]: [&Clip; 2]) -> bool {
    match (a.props.warp.as_deref(), b.props.warp.as_deref()) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            a.offset == b.offset
                && x.right.is_none()
                && y.right.is_none()
                && x.how == y.how
                && x.live == y.live
                && x.marks == y.marks
                && x.handles() == y.handles()
                && x.cents == y.cents
                && x.formants == y.formants
                && x.cuts == y.cuts
                && (!x.cuts.is_empty() || x.media == y.media && x.sha256 == y.sha256)
        }
        _ => false,
    }
}

fn complete_cuts(w: &Warp) -> bool {
    if w.cuts.is_empty() {
        return w.right.is_none();
    }
    let mut seen = std::collections::HashSet::new();
    w.cuts.len() >= 2
        && w.cut_files().all(|(path, _)| seen.insert(path))
        && w.files().all(|own| w.cut_files().any(|cut| cut == own))
}

/// Each warp keeps its own recording and source coordinates.
/// Reusing one must leave its processing mode and timing intact.
fn compatible_warp(c: &Clip, lane: &Track) -> bool {
    c.props.warp.as_ref().is_none_or(|w| {
        !c.holds_notes()
            && complete_cuts(w)
            && lane.props.elastic == Some(w.how)
            && w.live.is_some() == lane.props.real_time
            && (w.live.is_none()
                || (w.media == c.media && w.sha256 == c.sha256 && w.right == c.right))
    })
}
fn root(name: &str) -> &str {
    // Keep channel suffixes such as .L. A numbered playlist has a .01 suffix.
    name.rsplit_once('.')
        .filter(|(base, n)| {
            !base.is_empty() && n.len() >= 2 && n.bytes().all(|b| b.is_ascii_digit())
        })
        .map_or(name, |s| s.0)
}

fn related(title: &str, clip: &str) -> bool {
    let stem = root(title);
    if title == clip || stem == clip {
        return true;
    }
    let Some(suffix) = clip
        .strip_prefix(stem)
        .and_then(|s| s.strip_prefix(['_', '-']))
    else {
        return false;
    };
    suffix
        .split('-')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

impl MatchCriteria {
    fn origin(self, guide: &Clip, clip: &Clip) -> bool {
        !self.recorded
            || (guide.props.recorded_on.is_some()
                && guide.props.recorded_on == clip.props.recorded_on)
    }
}
impl MatchTime {
    fn accepts(self, guide: &Clip, at: Option<u64>, frames: u64) -> bool {
        if self == Self::Any {
            return true;
        }
        let Some(start) = at else { return false };
        let Some(end) = start.checked_add(frames) else {
            return false;
        };
        match self {
            Self::Overlap => start < guide.end() && end > guide.start,
            Self::Start => start == guide.start,
            Self::StartEnd => start == guide.start && end == guide.end(),
            Self::Within => start >= guide.start && end <= guide.end(),
            Self::Any => true,
        }
    }
}

impl Session {
    // Pairing comes from playlist identity and clip placement, never filenames.
    fn pair_alternates(
        &self,
        at: (usize, usize),
        rule: MatchCriteria,
    ) -> Result<Vec<Alternate<'_>>> {
        let pairs = self.clip_pairs();
        let &(left, right) = pairs
            .iter()
            .find(|&&(l, r)| l == at.0 || r == at.0)
            .ok_or("the linked tracks disagree on placement")?;
        let target = [left, right];
        let guides = [self.clip((left, at.1))?, self.clip((right, at.1))?];
        // Compare group positions on the timeline, since the two source
        // recordings can have different offsets into the same group.
        let [a, b] = guides;
        let roots = |c: &Clip| {
            c.props
                .groups
                .iter()
                .map(|g| g.cut_from.map(|o| o.id))
                .collect::<Vec<_>>()
        };
        if !a.group_keys().eq(b.group_keys()) || a.corners() != b.corners() || roots(a) != roots(b)
        {
            return Err("the linked clips disagree on group membership or cut history".into());
        }
        if !paired_warps(guides) {
            return Err("the linked warp settings or analysis channels disagree".into());
        }
        for (t, guide) in target.into_iter().zip(guides) {
            let lane = &self.tracks[t];
            lane.thawed()?;
            guide.movable()?;
            if !self.is_shown(t)
                || lane.kind() != Kind::Audio
                || lane.take.is_none_or(|p| p.lane != 0)
                || !valid_side(guide, lane)
            {
                return Err("choose a visible linked pair on the main playlist with compatible Elastic Audio settings".into());
            }
        }
        let families = target.map(|t| self.playlists(t));
        let mut found = Vec::new();
        for (l, r) in pairs {
            let sources = [l, r];
            if sources
                .iter()
                .any(|&t| self.tracks[t].kind() != Kind::Audio)
                || rule.family && !families[0].iter().any(|p| p.lane == l)
            {
                continue;
            }
            for j in 0..self.tracks[l].clips.len() {
                let clips = sources.map(|t| &self.tracks[t].clips[j]);
                if !rule
                    .time
                    .accepts(guides[0], Some(clips[0].start), clips[0].frames)
                {
                    continue;
                }
                let eligible = |side: usize| {
                    let c = clips[side];
                    let guide = guides[side];
                    c.props.groups.is_empty()
                        && valid_side(c, &self.tracks[target[side]])
                        && c.props.warp.is_some() == guide.props.warp.is_some()
                        && c.frames == guide.frames
                        && rule.origin(guide, c)
                        && (!rule.rating
                            || (guide.props.rating.is_some()
                                && guide.props.rating == c.props.rating))
                        && (!rule.name
                            || related(&self.tracks[target[side]].name, &c.listed_name())
                            || families[side]
                                .iter()
                                .any(|p| related(&p.name, &c.listed_name())))
                };
                if !paired_warps(clips)
                    || !eligible(0)
                    || !eligible(1)
                    || (0..2).all(|side| clips[side].row() == guides[side].row())
                {
                    continue;
                }
                let make = |side: usize| Alternate {
                    clip: clips[side],
                    track: Some(&self.tracks[sources[side]].name),
                    start: Some(clips[side].start),
                    guide: guides[side],
                    lane: &self.tracks[target[side]],
                    target: target[side],
                    other: None,
                    session: self,
                };
                let side = usize::from(at.0 == right);
                let mut first = make(side);
                first.other = Some(Box::new(make(1 - side)));
                found.push(first);
            }
        }
        Ok(found)
    }
    pub fn matching_alternates<'a>(
        &'a self,
        at: (usize, usize),
        rule: MatchCriteria,
    ) -> Result<Vec<Alternate<'a>>> {
        let guide = self.clip(at)?;
        let lane = &self.tracks[at.0];
        lane.thawed()?;
        guide.movable()?;
        let grouped = !guide.props.groups.is_empty();
        if grouped {
            if guide.holds_notes() {
                return Err("choose an audio member of the group".into());
            }
            for (t, c) in self.whole_clips(&[at].into())? {
                let track = &self.tracks[t];
                track.thawed()?;
                track.clips[c].movable()?;
                let clip = &track.clips[c];
                if clip.outer() != guide.outer()
                    || clip.props.groups.iter().any(|g| g.pass.is_some())
                {
                    return Err("choose a complete clip group outside a loop".into());
                }
                if !self.is_shown(t) {
                    return Err("show all group members before replacing a take".into());
                }
            }
        }
        if lane.take.is_some_and(|p| p.side != 0) {
            return self.pair_alternates(at, rule);
        }
        if !compatible_warp(guide, lane)
            || guide.frames == 0
            || !matches!(lane.kind(), Kind::Audio | Kind::Instrument)
            || guide.holds_notes() != (lane.kind() == Kind::Instrument)
            || lane.take.is_some_and(|t| t.lane != 0 || t.side != 0)
            || self.is_aside(at.0)
        {
            return Err(
                "choose a main playlist clip with compatible Elastic Audio settings, or ungrouped MIDI".into(),
            );
        }
        let family = self.playlists(at.0);
        let duration = |clip: &Clip| {
            clip.props.notes.as_ref().map(|n| {
                let window = n.window_ticks();
                window.end - window.start
            })
        };
        let original = guide.row();
        let mut out = vec![];
        let mut collect = |clip: &'a Clip, track: Option<&'a str>, start: Option<u64>| {
            let warped = guide.props.warp.is_some();
            if !clip.props.groups.is_empty() || clip.frames==0 || clip.holds_notes()!=guide.holds_notes()
                || warped!=clip.props.warp.is_some()
                || (warped && (clip.frames!=guide.frames||!compatible_warp(clip,lane)))
                || !rule.origin(guide,clip)
                || (grouped && clip.frames!=guide.frames)
                // Equal tick windows can have different durations in samples.
                || (guide.holds_notes() && (track.is_none() || duration(clip)!=duration(guide)))
                || !rule.time.accepts(guide, start, clip.frames)
                || (rule.rating
                    && (guide.props.rating.is_none() || guide.props.rating != clip.props.rating))
            {
                return;
            }
            let row = clip.row();
            if row == original
                || (rule.name
                    && !related(&lane.name, &row.name)
                    && !family.iter().any(|t| related(&t.name, &row.name)))
            {
                return;
            }
            out.push(Alternate {
                clip,
                track,
                start,
                guide,
                lane,
                target: at.0,
                other: None,
                session: self,
            });
        };
        for (i, t) in self.tracks.iter().enumerate() {
            if t.kind() != lane.kind()
                || (guide.holds_notes() && t.frozen.is_some())
                || t.take.is_some_and(|take| take.side != 0)
                || rule.family && i != at.0 && !family.iter().any(|p| p.lane == i)
            {
                continue;
            }
            for clip in &t.clips {
                collect(clip, Some(&t.name), Some(clip.start));
            }
        }
        if !rule.family {
            let zero = self.timecode.origin(self.sample_rate);
            for clip in &self.loose {
                // A Clip List entry has no timeline placement. Only an explicit
                // user stamp supplies a position in the selected session day.
                let at = clip
                    .user_stamp(self.sample_rate)
                    .and_then(|t| t.checked_sub(zero));
                collect(clip, None, at);
            }
        }
        Ok(out)
    }
}

impl Alternate<'_> {
    /// Copy the take to the guide's start with its own edits. A longer
    /// alternate must not run over a later clip.
    pub fn replacement(&self, project: &Path) -> Result<Clip> {
        if self.lane.take.is_some_and(|p| p.side != 0) {
            return Err("replace both linked sides together".into());
        }
        self.build(project)
    }

    pub fn partner(&self) -> Option<&Self> {
        self.other.as_deref()
    }

    /// Both replacements must succeed before either can enter the playlist.
    pub fn linked_replacements(&self, project: &Path) -> Result<[(usize, Clip); 2]> {
        let other = self.partner().ok_or("choose a linked pair")?;
        Ok([
            (self.target, self.build(project)?),
            (other.target, other.build(project)?),
        ])
    }

    fn build(&self, project: &Path) -> Result<Clip> {
        let wide = self.clip.is_wide(project)?;
        if wide != self.guide.is_wide(project)?
            || wide && self.lane.take.is_some_and(|p| p.side != 0)
        {
            return Err("the alternate has a different channel layout".into());
        }
        let mut next = self.clip.clone();
        if self.guide.holds_notes() {
            let score = midi::Score::compile(self.session)?;
            next.start = self.guide.start;
            next.settle_ticks(&score)?;
            let window = |clip: &Clip| clip.props.notes.as_ref().map(|n| n.window_ticks());
            if next.start != self.guide.start
                || next.frames != self.guide.frames
                || window(&next) != window(self.guide)
            {
                return Err(
                    "the MIDI alternate would extend outside the selected note window".into(),
                );
            }
        }
        let end = self
            .guide
            .start
            .checked_add(next.frames)
            .filter(|x| *x <= LATEST)
            .ok_or("the alternate exceeds the timeline")?;
        if end > self.guide.end()
            && self
                .lane
                .clips
                .iter()
                .any(|c| c.overlaps(&(self.guide.end()..end)))
        {
            return Err("the longer take would overlap another clip".into());
        }

        // A live warp plays as far as its shortest analysis recording.
        // Check all members before placing either side, even without fades.
        if let Some(warp) = next.props.warp.as_deref().filter(|w| !w.cuts.is_empty()) {
            let mut shortest = u64::MAX;
            for (file, _) in warp.cut_files() {
                let (spec, frames) = wav::inspect(&parent(project).join(file))?;
                shortest = shortest.min(frames_at(
                    frames,
                    spec.sample_rate,
                    self.session.sample_rate,
                ));
            }
            if warp.live.is_some()
                && next.file_length(shortest)?
                    < next
                        .offset
                        .checked_add(next.frames)
                        .ok_or("warp source offset overflow")?
            {
                return Err("the shared analysis recordings are too short".into());
            }
        }

        if self
            .lane
            .clips
            .iter()
            .any(|c| !std::ptr::eq(c, self.guide) && self.guide.crossfades(c))
        {
            if next.frames != self.guide.frames {
                return Err("choose an equal-length take to preserve the crossfade".into());
            }
            let mut fades = self.guide.fades.ok_or("missing crossfade")?;
            // Ramps use source positions. A trimmed clip can be inside a
            // longer ramp, whose original slope and shape must survive.
            let by = i128::from(next.offset) - i128::from(self.guide.offset);
            let short = "the alternate lacks source audio for the full crossfade";
            let rebase = |at: u64| u64::try_from(i128::from(at) + by).map_err(|_| short);
            fades.first = rebase(fades.first)?;
            fades.end = rebase(fades.end)?;
            if !next.holds_notes() {
                for (file, _) in next.files() {
                    let (spec, frames) = wav::inspect(&parent(project).join(file))?;
                    if next.file_length(frames_at(
                        frames,
                        spec.sample_rate,
                        self.session.sample_rate,
                    ))? < fades.end
                    {
                        return Err(short.into());
                    }
                }
            }
            next.fades = Some(fades);
        }
        next.start = self.guide.start;
        next.muted = self.guide.muted;
        next.props.layer = self.guide.props.layer;
        next.props.mark = Default::default();
        next.props.lock = Default::default();
        next.props.ungrouped.clear();
        if !self.guide.props.groups.is_empty() {
            if next.frames != self.guide.frames {
                return Err("choose an equal-length group member replacement".into());
            }
            next.props.groups.clone_from(&self.guide.props.groups);
            next.props.ungrouped.clone_from(&self.guide.props.ungrouped);
            // Group starts (including the origin of a cut) use the clock
            // of each member's recording. Keep the timeline identity intact.
            let by = i128::from(next.offset) - i128::from(self.guide.offset);
            let rebase = |n: i64| {
                i64::try_from(i128::from(n) + by).map_err(|_| "clip group exceeds the timeline")
            };
            for group in next
                .props
                .groups
                .iter_mut()
                .chain(&mut next.props.ungrouped)
            {
                group.start = rebase(group.start)?;
                if let Some(origin) = &mut group.cut_from {
                    origin.start = rebase(origin.start)?;
                }
            }
        }
        next.props.moved = 0;
        Ok(next)
    }
}
