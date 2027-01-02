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
    rate: u32,
}

fn valid(c: &Clip) -> bool {
    c.props.groups.is_empty() && c.props.warp.is_none() && c.frames > 0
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
            if guide.holds_notes() || guide.props.groups.iter().any(|group| group.pass.is_some()) {
                return Err("choose an audio clip outside a loop".into());
            }
            for (t, c) in self.whole_clips(&[at].into())? {
                let track = &self.tracks[t];
                track.thawed()?;
                track.clips[c].movable()?;
                if !self.is_shown(t) || track.take.is_some_and(|p| p.side != 0) {
                    return Err(
                        "show all group members and unlink side tracks before replacing a take"
                            .into(),
                    );
                }
            }
        }
        if guide.props.warp.is_some()
            || guide.frames == 0
            || !matches!(lane.kind(), Kind::Audio | Kind::Instrument)
            || guide.holds_notes() != (lane.kind() == Kind::Instrument)
            || lane.take.is_some_and(|t| t.lane != 0 || t.side != 0)
            || self.is_aside(at.0)
        {
            return Err(
                "choose audio or ungrouped MIDI on the main playlist without Elastic Audio".into(),
            );
        }
        let family = self.playlists(at.0);
        let original = guide.row();
        let mut out = vec![];
        let mut collect = |clip: &'a Clip, track: Option<&'a str>, start: Option<u64>| {
            if !valid(clip) || clip.holds_notes()!=guide.holds_notes()
                || (grouped && clip.frames!=guide.frames)
                // A move across tempo changes can resize a note window. Only copy
                // aligned clips so the destination cannot cover neighboring notes.
                || (guide.holds_notes() && (track.is_none() || clip.start!=guide.start || clip.frames!=guide.frames))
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
                rate: self.sample_rate,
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
        if self.clip.is_wide(project)? != self.guide.is_wide(project)? {
            return Err("the alternate has a different channel layout".into());
        }
        let end = self
            .guide
            .start
            .checked_add(self.clip.frames)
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
        let mut next = self.clip.clone();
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
                    if frames_at(frames, spec.sample_rate, self.rate) < fades.end {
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
