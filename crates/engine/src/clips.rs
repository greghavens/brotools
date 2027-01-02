//! What editing adds to a clip, and which clips one command reaches.
//! Frames kept with a clip count from the start of its recording, as fades do,
//! so they hold through moves, trims and splits.
use super::*;
use std::{collections::BTreeSet, ops::Range};

fn read_rating<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> std::result::Result<Option<u8>, D::Error> {
    let rating = Option::<u8>::deserialize(reader)?;
    if rating.is_some_and(|n| !(1..=5).contains(&n)) {
        return Err(serde::de::Error::custom("rating must be one to five stars"));
    }
    Ok(rating)
}

fn read_amp<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> std::result::Result<Option<std::sync::Arc<BTreeMap<String, f32>>>, D::Error> {
    let settings = Option::<std::sync::Arc<BTreeMap<String, f32>>>::deserialize(reader)?;
    if let Some(values) = &settings {
        check_amp(values).map_err(serde::de::Error::custom)?;
    }
    Ok(settings)
}

pub(super) fn check_amp(values: &BTreeMap<String, f32>) -> Result<()> {
    check_controls("amp", values)
}

fn check_controls(id: &str, values: &BTreeMap<String, f32>) -> Result<()> {
    let spec = plugins::spec(id).ok_or("guitar processor unavailable")?;
    for (name, value) in values {
        let param = spec
            .params
            .iter()
            .find(|p| p.id == name)
            .ok_or("unknown guitar control")?;
        if !value.is_finite() || param.tidy(*value) != *value {
            return Err("invalid guitar setting".into());
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pedal {
    pub slot: usize,
    pub plugin: String,
    pub bypass: bool,
    pub params: BTreeMap<String, f32>,
}
pub(super) fn check_pedals(chain: &[Pedal]) -> Result<()> {
    if chain.len() >= plugins::MAX_INSERTS || chain.windows(2).any(|w| w[0].slot >= w[1].slot) {
        return Err("invalid pedal order".into());
    }
    for pedal in chain {
        if pedal.slot > chain.len()
            || !matches!(
                pedal.plugin.as_str(),
                "tuner" | "drive" | "chorus" | "flanger" | "tapeecho"
            )
        {
            return Err("expected native guitar pedals or tuner alongside Bro Amp".into());
        }
        check_controls(&pedal.plugin, &pedal.params)?;
        if pedal.plugin == "tuner" && pedal.params.get("playing").is_some_and(|v| *v != 0.) {
            return Err("turn off the tuner test tone first".into());
        }
    }
    Ok(())
}
fn read_pedals<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> std::result::Result<Arc<[Pedal]>, D::Error> {
    let chain = Arc::<[Pedal]>::deserialize(reader)?;
    check_pedals(&chain).map_err(serde::de::Error::custom)?;
    Ok(chain)
}

/// Clips by track and place in it.
pub type Clips = BTreeSet<(usize, usize)>;

/// 36 dB, for the gain of a clip and its line together.
pub const MAX_CLIP_GAIN: f32 = 63.095_734;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ClipProps {
    #[serde(
        skip_serializing_if = "<[Pedal]>::is_empty",
        deserialize_with = "read_pedals"
    )]
    pub pedals: Arc<[Pedal]>,
    /// Clip List snapshot, never applied automatically during playback.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_amp")]
    pub amp: Option<std::sync::Arc<BTreeMap<String, f32>>>,
    /// Native recording track of this take. Never inferred from placement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_on: Option<[u32; 4]>,
    /// The recording gives the name until the clip gets its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Lock::is_open")]
    pub lock: Lock,
    /// Lines up with the grid in place of the start. Out of sight it is idle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<u64>,
    /// Sample time of day of the source origin, independent of placement and trim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_stamp: Option<u64>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_rating"
    )]
    pub rating: Option<u8>,
    /// After elastic processing and before clip gain and fades.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<Box<ClipEffects>>,
    /// Multiplies the clip gain over time.
    #[serde(skip_serializing_if = "<[GainPoint]>::is_empty")]
    pub line: Arc<[GainPoint]>,
    /// Clip gain that is kept and not heard. The clip plays at 0 dB meanwhile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypassed: Option<Box<Bypassed>>,
    /// The highest layer is heard alone where clips of a track overlap. Equal
    /// layers and both sides of a crossfade are summed.
    #[serde(skip_serializing_if = "bottom")]
    pub layer: i32,
    /// Plays only this channel of the recording, on both sides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// Clip groups and loops around this clip, the outermost first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ClipGroup>,
    /// Red, green and blue, once one was chosen in place of the track's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    /// The number of its color in the PTX file it came from, like that of a track.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_color: Option<i16>,
    /// How far Quantize has moved it, for Restore Performance.
    #[serde(skip_serializing_if = "still")]
    pub moved: i64,
    /// What the last Ungroup took away, for Regroup.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ungrouped: Vec<ClipGroup>,
    /// It is a clip of notes and has no recording.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Box<NoteClip>>,
    /// What it was stretched from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warp: Option<Box<elastic::Warp>>,
    /// Added transients, measured in the file the clip plays.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub events: BTreeSet<u64>,
    #[serde(skip)]
    pub mark: ClipMark,
}
/// Named controls use the same ranges and defaults as the built-in channel strip.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct ClipEffects {
    pub bypass: bool,
    pub controls: std::collections::BTreeMap<String, f32>,
}
impl ClipEffects {
    pub fn parameters() -> &'static [plugins::Param] {
        plugins::spec("strip")
            .expect("built-in channel strip")
            .params
    }
    pub fn value(&self, p: &plugins::Param) -> f32 {
        self.controls.get(p.id).copied().unwrap_or(p.default)
    }
    pub fn validate(&self) -> Result<()> {
        for (id, &value) in &self.controls {
            let p = Self::parameters().iter().find(|p| p.id == id);
            if !p.is_some_and(|p| p.tidy(value) == value) {
                return Err(format!("invalid Clip Effects control {id}").into());
            }
        }
        Ok(())
    }
}

impl Session {
    /// Replace the complete settings or clear them. Refuse the whole edit on a locked clip.
    pub fn set_clip_effects(
        &mut self,
        clips: &Clips,
        settings: Option<&ClipEffects>,
    ) -> Result<()> {
        if let Some(settings) = settings {
            settings.validate()?;
        }
        self.change_effects(clips, |slot| *slot = settings.cloned().map(Box::new))
    }
    pub fn bypass_clip_effects(&mut self, clips: &Clips) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        let off = whole.iter().any(|&(t, c)| {
            self.tracks[t].clips[c]
                .props
                .effects
                .as_ref()
                .is_some_and(|fx| !fx.bypass)
        });
        self.change_effects(clips, |slot| {
            if let Some(fx) = slot {
                fx.bypass = off;
            }
        })
    }
    fn change_effects(
        &mut self,
        clips: &Clips,
        change: impl Fn(&mut Option<Box<ClipEffects>>),
    ) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        for &at in &whole {
            let clip = self.clip(at)?;
            if clip.holds_notes() {
                return Err("select audio clips for Clip Effects".into());
            }
            clip.editable()?;
        }
        for (t, c) in whole {
            change(&mut self.tracks[t].clips[c].props.effects);
        }
        Ok(())
    }
}

/// Tells which clip this is while the program runs, whatever an edit does to it. Like
/// that of a track it is never saved, and all are equal, also in how they are shown.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct ClipMark(tracks::Mark);
impl ClipMark {
    pub(super) fn fresh() -> Self {
        Self(tracks::Mark::fresh())
    }
    /// None for one that nobody has marked yet, or for a copy.
    pub fn id(self) -> Option<u64> {
        self.0.id()
    }
}
impl std::fmt::Debug for ClipMark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClipMark")
    }
}
impl ClipProps {
    /// Nothing has been added, so the file does not mention it.
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}
fn bottom(layer: &i32) -> bool {
    *layer == 0
}
fn still(moved: &i64) -> bool {
    *moved == 0
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Lock {
    /// Refuses every change.
    pub edit: bool,
    /// Refuses to move.
    pub time: bool,
    /// An edit the user allowed is under way.
    #[serde(skip)]
    allowed: bool,
}
/// Leave to edit is no difference between two clips.
impl PartialEq for Lock {
    fn eq(&self, other: &Self) -> bool {
        (self.edit, self.time) == (other.edit, other.time)
    }
}
impl Eq for Lock {}
impl Lock {
    fn is_open(&self) -> bool {
        !self.edit && !self.time
    }
}
/// An edit-locked clip stopped the command. Ask, then use `allow_locked`.
#[derive(Debug)]
pub struct Locked(String);
impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is edit locked", self.0)
    }
}
impl std::error::Error for Locked {}

impl Clip {
    /// Its own name, or that of the recording.
    pub fn title(&self) -> String {
        let file = || self.media.file_stem().unwrap_or_default().to_string_lossy();
        let own = self.props.name.clone();
        own.unwrap_or_else(|| file().into_owned())
    }
    /// What files that are made from this recording of it begin with. One that came from a
    /// shared session is called by its hash, so the clip says what it is.
    pub fn stem_of(&self, media: &Path) -> String {
        let stem = media.file_stem().unwrap_or_default().to_string_lossy();
        match shared::is_hash(&stem) {
            true => render::safe(&self.title()),
            false => stem.into_owned(),
        }
    }
    /// Where the sync point plays, while the clip shows it.
    pub fn sync_point(&self) -> Option<u64> {
        let into = self.props.sync?.checked_sub(self.offset)?;
        (into < self.frames).then(|| self.start + into)
    }
    /// These fades without what the clip does not show of them.
    pub(super) fn seen_fades(&self, f: Fades) -> Option<Fades> {
        let (start, stop) = (self.offset, self.offset + self.frames);
        let rising = f.fade_in > 0 && start < f.first + f.fade_in;
        let falling = f.fade_out > 0 && stop > f.end - f.fade_out;
        // The ramp of one end can go on behind the other end of the clip.
        let first = start.min(f.end - f.fade_out);
        let end = stop.max(f.first + f.fade_in);
        let (first, fade_in) = if rising {
            (f.first, f.fade_in)
        } else {
            (first, 0)
        };
        let (end, fade_out) = if falling {
            (f.end, f.fade_out)
        } else {
            (end, 0)
        };
        (rising || falling).then_some(Fades {
            first,
            end,
            fade_in,
            fade_out,
            ..f
        })
    }
    /// One of the two hands over to the other in a crossfade.
    pub fn crossfades(&self, other: &Self) -> bool {
        joined(self, other)
    }
    pub(super) fn end(&self) -> u64 {
        self.start.saturating_add(self.frames)
    }
    pub(super) fn overlaps(&self, range: &Range<u64>) -> bool {
        self.start < range.end && range.start < self.end()
    }
    pub(super) fn holds(&self, at: u64) -> bool {
        self.start < at && at < self.end()
    }
    pub(super) fn editable(&self) -> Result<()> {
        if self.props.lock.edit && !self.props.lock.allowed {
            return Err(Box::new(Locked(self.title())));
        }
        Ok(())
    }
    /// Stays put while others close a gap or make room.
    pub(super) fn fixed(&self) -> bool {
        self.props.lock.time || self.editable().is_err()
    }
    pub(super) fn movable(&self) -> Result<()> {
        self.editable()?;
        if self.props.lock.time {
            return Err(format!("{} is time locked", self.title()).into());
        }
        Ok(())
    }
}

/// The two clips hand over to each other in a crossfade.
pub(super) fn joined(a: &Clip, b: &Clip) -> bool {
    hands_over(a, b) || hands_over(b, a)
}
/// The first clip fades out while the second fades in. Ramps are anchored in
/// the recording, so pieces cut from either side still match.
pub(super) fn hands_over(a: &Clip, b: &Clip) -> bool {
    let ramp = |c: &Clip, first: u64, frames: u64| {
        let start = i128::from(c.start) - i128::from(c.offset) + i128::from(first);
        (frames > 0).then_some((start, start + i128::from(frames)))
    };
    let falls = a.fades.and_then(|f| {
        let first = f.end.checked_sub(f.fade_out)?;
        ramp(a, first, f.fade_out)
    });
    let rises = b.fades.and_then(|f| ramp(b, f.first, f.fade_in));
    let start = i128::from(a.start.max(b.start));
    let end = i128::from(a.end().min(b.end()));
    start < end && falls == rises && falls.is_some_and(|(from, to)| from <= start && end <= to)
}

/// Finds the parts of clips that no higher layer hides.
pub(super) struct Layers<'a> {
    clips: &'a [Clip],
    /// Clips by start, each with the latest end up to there.
    order: Vec<(u64, u64, usize)>,
}
impl<'a> Layers<'a> {
    pub fn new(clips: &'a [Clip]) -> Self {
        let mut order = Vec::new();
        if clips.iter().any(|c| c.props.layer != 0) {
            order.extend(clips.iter().enumerate().map(|(i, c)| (c.start, c.end(), i)));
            order.sort_unstable();
            let mut latest = 0;
            for row in &mut order {
                latest = latest.max(row.1);
                row.1 = latest;
            }
        }
        Self { clips, order }
    }
    pub fn audible(&self, index: usize) -> Vec<Range<u64>> {
        let clip = &self.clips[index];
        let mut hidden = Vec::new();
        let near = self.order.partition_point(|r| r.0 < clip.end());
        for &(_, _, i) in self.order[..near]
            .iter()
            .rev()
            .take_while(|r| r.1 > clip.start)
        {
            let over = &self.clips[i];
            if over.props.layer > clip.props.layer && over.end() > clip.start && !joined(over, clip)
            {
                hidden.push((over.start, over.end()));
            }
        }
        hidden.sort_unstable();
        let mut out = Vec::new();
        let mut at = clip.start;
        for (start, end) in hidden {
            if start > at {
                out.push(at..start);
            }
            at = at.max(end);
        }
        if at < clip.end() {
            out.push(at..clip.end());
        }
        out
    }
}

impl super::Track {
    /// The parts of each clip that no higher layer hides, whatever that plays.
    pub fn audible_parts(&self) -> Vec<Vec<Range<u64>>> {
        let layers = Layers::new(&self.clips);
        (0..self.clips.len()).map(|i| layers.audible(i)).collect()
    }
}
impl Session {
    /// All of the edit or none of it.
    pub(super) fn staged<T>(&mut self, edit: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let mut next = self.clone();
        let out = edit(&mut next)?;
        next.end_views();
        next.end_masters();
        self.check_frozen(&next)?;
        next.check_manual_map(self)?;
        *self = next;
        Ok(out)
    }
    /// Run an edit that the user allowed on edit-locked clips. What is left of
    /// them stays locked.
    pub fn allow_locked<T>(&mut self, edit: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.staged(|doc| {
            let set = |doc: &mut Self, on: bool| {
                for clip in doc.tracks.iter_mut().flat_map(|t| &mut t.clips) {
                    clip.props.lock.allowed = on && clip.props.lock.edit;
                }
            };
            set(doc, true);
            let out = edit(doc)?;
            set(doc, false);
            Ok(out)
        })
    }
    pub(super) fn clip(&self, (track, clip): (usize, usize)) -> Result<&Clip> {
        let track = self.tracks.get(track).ok_or("unknown track")?;
        Ok(track.clips.get(clip).ok_or("choose a clip")?)
    }
    /// Audio tracks, with the sides of each stereo pair together. The sides
    /// hold the same clips in the same order, or nothing is edited.
    pub(super) fn lanes(&self, tracks: &BTreeSet<usize>) -> Result<Vec<Vec<usize>>> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::<usize>::new();
        for i in self.linked(tracks.iter().copied()) {
            if seen.contains(&i) {
                continue;
            }
            let lane = self.linked([i]).into_iter().collect::<Vec<_>>();
            seen.extend(&lane);
            let shape = |i: usize| {
                let clips = self.tracks[i].clips.iter();
                clips.map(|c| (c.start, c.frames, c.props.layer))
            };
            if !lane.iter().all(|&side| shape(side).eq(shape(lane[0]))) {
                return Err("linked stereo clips disagree on placement".into());
            }
            out.push(lane);
        }
        Ok(out)
    }
    /// These clips with everything that moves along: other sides, and the rest
    /// of their clip groups and loops.
    pub fn whole_clips(&self, clips: &Clips) -> Result<Clips> {
        if clips.is_empty() {
            return Err("select a clip first".into());
        }
        let mut out = Clips::new();
        let mut keys = BTreeSet::new();
        for &at in clips {
            out.insert(at);
            keys.extend(self.clip(at)?.outer());
        }
        if !keys.is_empty() {
            for t in self.rows() {
                for (c, clip) in self.tracks[t].clips.iter().enumerate() {
                    if clip.outer().is_some_and(|k| keys.contains(&k)) {
                        out.insert((t, c));
                    }
                }
            }
        }
        let tracks = out.iter().map(|c| c.0).collect();
        for lane in self.lanes(&tracks)? {
            let all = out.iter().filter(|c| lane.contains(&c.0));
            let all = all.map(|c| c.1).collect::<BTreeSet<_>>();
            for side in lane {
                out.extend(all.iter().map(|&c| (side, c)));
            }
        }
        Ok(out)
    }
    /// Clips that lie completely in this range, clip groups as a whole.
    pub fn clips_in(&self, tracks: &BTreeSet<usize>, range: &Range<u64>) -> Clips {
        let mut out = Clips::new();
        for t in self.linked(tracks.iter().copied()) {
            for (c, clip) in self.tracks[t].clips.iter().enumerate() {
                let span = clip.span();
                if range.start <= span.start && span.end <= range.end {
                    out.insert((t, c));
                }
            }
        }
        out
    }
    /// The time from the first to the last of these clips.
    pub fn clip_range(&self, clips: &Clips) -> Result<Range<u64>> {
        let mut out: Option<Range<u64>> = None;
        for &at in clips {
            let span = self.clip(at)?.span();
            out = Some(match out {
                Some(o) => o.start.min(span.start)..o.end.max(span.end),
                None => span,
            });
        }
        out.ok_or_else(|| "select a clip first".into())
    }
    /// The clip heard at a place inside it.
    pub fn top_clip(&self, track: usize, at: u64) -> Option<usize> {
        let clips = self.tracks[track].clips.iter().enumerate();
        let under = clips.filter(|(_, c)| {
            let span = c.span();
            span.start < at && at < span.end
        });
        // A group also counts where it holds silence, but a clip there wins.
        under
            .max_by_key(|(i, c)| (c.holds(at), c.props.layer, *i))
            .map(|(i, _)| i)
    }

    /// Lock clips against every change, or unlock them if all of them are.
    pub fn toggle_edit_lock(&mut self, clips: &Clips) -> Result<bool> {
        let whole = self.whole_clips(clips)?;
        let mut on = false;
        for &at in &whole {
            self.tracks[at.0].thawed()?;
            on |= !self.clip(at)?.props.lock.edit;
        }
        for (t, c) in whole {
            self.tracks[t].clips[c].props.lock.edit = on;
        }
        Ok(on)
    }
    /// Lock clips in time, or unlock them if all of them are.
    pub fn toggle_time_lock(&mut self, clips: &Clips) -> Result<bool> {
        let whole = self.whole_clips(clips)?;
        let mut on = false;
        for &at in &whole {
            self.tracks[at.0].thawed()?;
            let clip = self.clip(at)?;
            clip.editable()?;
            on |= !clip.props.lock.time;
        }
        for (t, c) in whole {
            self.tracks[t].clips[c].props.lock.time = on;
        }
        Ok(on)
    }
    /// Whether the other session differs, and only in the colors of tracks and
    /// clips, in what is Automation Safe or in how it counts timecode. It then
    /// sounds the same.
    pub fn recolored(&self, other: &Self) -> bool {
        let plain = |doc: &Self| {
            let mut doc = doc.clone();
            doc.timecode = Default::default();
            for track in &mut doc.tracks {
                track.props.color = None;
                track.unguard();
                for clip in &mut track.clips {
                    clip.props.color = None;
                }
            }
            doc
        };
        self != other && plain(self) == plain(other)
    }
    /// Without a color clips look like their track. Locked ones may have one,
    /// since it changes neither place nor sound.
    pub fn color_clips(&mut self, clips: &Clips, color: Option<[u8; 3]>) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        for &(t, _) in &whole {
            self.tracks[t].thawed()?;
        }
        for (t, c) in whole {
            self.tracks[t].clips[c].props.color = color;
        }
        Ok(())
    }
    /// Name clips, or the clip group they are in.
    pub fn rename_clips(&mut self, clips: &Clips, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err("type a name for the clip".into());
        }
        let whole = self.whole_clips(clips)?;
        for &at in &whole {
            self.tracks[at.0].thawed()?;
            self.clip(at)?.editable()?;
        }
        for (t, c) in whole {
            let props = &mut self.tracks[t].clips[c].props;
            match props.groups.iter_mut().find(|g| g.pass.is_none()) {
                Some(group) => group.name = name.into(),
                None => props.name = Some(name.into()),
            }
        }
        Ok(())
    }

    /// The clips of a gain edit that sets rather than scales.
    fn gained(&self, clips: &Clips) -> Result<Clips> {
        let whole = self.whole_clips(clips)?;
        for &at in &whole {
            let clip = self.clip(at)?;
            clip.editable()?;
            if clip.props.groups.iter().any(|g| g.pass.is_none()) {
                return Err("ungroup the clips to set the gain of one of them".into());
            }
        }
        Ok(whole)
    }
    /// Gain for the whole clip, as a factor. A line keeps its shape on top.
    pub fn set_clip_gain(&mut self, clips: &Clips, gain: f32) -> Result<()> {
        let whole = self.gained(clips)?;
        self.staged(|doc| {
            for (t, c) in whole {
                let clip = &mut doc.tracks[t].clips[c];
                clip.gain = gain;
                loud(clip)?;
            }
            Ok(())
        })
    }
    /// Raise or lower clips and clip groups together.
    pub fn scale_clip_gain(&mut self, clips: &Clips, by: f32) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        self.staged(|doc| {
            for (t, c) in whole {
                let clip = &mut doc.tracks[t].clips[c];
                clip.editable()?;
                clip.gain *= by;
                loud(clip)?;
            }
            Ok(())
        })
    }
    /// Draw the gain of one clip over time. Points count frames of the
    /// recording behind the given clip, and an empty line removes it.
    pub fn set_clip_gain_line(&mut self, clip: (usize, usize), line: &[GainPoint]) -> Result<()> {
        let whole = self.gained(&Clips::from([clip]))?;
        let from = self.clip(clip)?.offset;
        self.staged(|doc| {
            for (t, c) in whole {
                // The other side can sit elsewhere in its recording.
                let shift = i128::from(doc.clip((t, clip.1))?.offset) - i128::from(from);
                let moved = line.iter().map(|p| {
                    let frame = u64::try_from(i128::from(p.frame) + shift)
                        .map_err(|_| "the gain line starts before the recording")?;
                    Ok(GainPoint { frame, ..*p })
                });
                let clip = &mut doc.tracks[t].clips[c];
                clip.props.line = moved.collect::<Result<Arc<_>>>()?;
                loud(clip)?;
            }
            Ok(())
        })
    }
    /// Back to 0 dB, line included.
    pub fn clear_clip_gain(&mut self, clips: &Clips) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        for &at in &whole {
            self.clip(at)?.editable()?;
        }
        self.staged(|doc| {
            for (t, c) in whole {
                let clip = &mut doc.tracks[t].clips[c];
                clip.gain = 1.;
                clip.props.line = Default::default();
                clip.props.bypassed = None;
            }
            Ok(())
        })
    }

    /// Mark the place in a clip that lines up with the grid.
    pub fn set_sync_point(&mut self, tracks: &BTreeSet<usize>, at: u64) -> Result<()> {
        self.staged(|doc| {
            let mut found = false;
            for lane in doc.lanes(tracks)? {
                let clips = doc.tracks[lane[0]].clips.iter().enumerate();
                let under = clips.filter(|(_, c)| c.start <= at && at < c.end());
                let Some((c, _)) = under.max_by_key(|(i, c)| (c.props.layer, *i)) else {
                    continue;
                };
                for t in lane {
                    let clip = &mut doc.tracks[t].clips[c];
                    clip.editable()?;
                    if !clip.props.groups.is_empty() {
                        return Err("ungroup the clip to set its sync point".into());
                    }
                    clip.props.sync = Some(clip.offset + (at - clip.start));
                }
                found = true;
            }
            if !found {
                return Err("place the cursor inside a clip".into());
            }
            Ok(())
        })
    }
    pub fn remove_sync_points(&mut self, clips: &Clips) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        for &at in &whole {
            self.tracks[at.0].thawed()?;
            self.clip(at)?.editable()?;
        }
        for (t, c) in whole {
            self.tracks[t].clips[c].props.sync = None;
        }
        Ok(())
    }

    /// Let clips cover the ones they overlap. Returns whether any does.
    pub fn bring_to_front(&mut self, clips: &Clips) -> Result<bool> {
        self.staged(|doc| doc.stack(clips, true))
    }
    /// Let clips be covered by the ones they overlap.
    pub fn send_to_back(&mut self, clips: &Clips) -> Result<bool> {
        self.staged(|doc| doc.stack(clips, false))
    }
    fn stack(&mut self, clips: &Clips, front: bool) -> Result<bool> {
        let whole = self.whole_clips(clips)?;
        for &at in &whole {
            self.clip(at)?.editable()?;
        }
        let mut changed = false;
        for lane in self.lanes(&whole.iter().map(|c| c.0).collect())? {
            let row = &self.tracks[lane[0]].clips;
            // One entry per clip, or per clip group.
            let mut objects = BTreeMap::<_, Vec<usize>>::new();
            for &(_, c) in whole.iter().filter(|c| c.0 == lane[0]) {
                objects
                    .entry(self.object((lane[0], c))?)
                    .or_default()
                    .push(c);
            }
            let mut objects = objects.into_values().collect::<Vec<_>>();
            objects.sort_by_key(|o| std::cmp::Reverse(row[o[0]].span().start));
            let meets = |a: &[usize], k: usize| {
                let hit = |&m: &usize| {
                    row[m].overlaps(&(row[k].start..row[k].end())) && !joined(&row[m], &row[k])
                };
                a.iter().any(hit)
            };
            let several = objects.iter().enumerate().any(|(n, a)| {
                let rest = &objects[n + 1..];
                rest.iter().flatten().any(|&k| meets(a, k))
            });
            let mut layers = row.iter().map(|c| c.props.layer).collect::<Vec<_>>();
            for object in &objects {
                let start = row[object[0]].span().start;
                let chosen = |k: &usize| objects.iter().any(|o| o.contains(k));
                let mut near = (0..row.len())
                    .filter(|k| !object.contains(k) && meets(object, *k))
                    .filter(|k| several || !chosen(k))
                    .collect::<Vec<_>>();
                if several {
                    // Overlapping clips are each stacked against the next one.
                    near.retain(|&k| row[k].start >= start);
                    near.sort_by_key(|&k| (row[k].start, k));
                    near.truncate(1);
                }
                let mut by = 0i64;
                for k in near {
                    if front {
                        row[k].editable()?;
                    }
                    for &m in object.iter().filter(|&&m| meets(&[m], k)) {
                        let gap = i64::from(layers[k]) - i64::from(layers[m]);
                        by = if front {
                            by.max(gap + 1)
                        } else {
                            by.min(gap - 1)
                        };
                    }
                }
                for &m in object {
                    layers[m] = raised(layers[m], by)?;
                }
                changed |= by != 0;
            }
            for t in lane {
                for (clip, &layer) in self.tracks[t].clips.iter_mut().zip(&layers) {
                    clip.props.layer = layer;
                }
            }
        }
        Ok(changed)
    }
    /// Lift these clips above everything else they reach, `apart` excepted.
    /// They keep their order among themselves.
    pub(super) fn cover(
        &mut self,
        lane: &[usize],
        block: &BTreeSet<usize>,
        apart: &BTreeSet<usize>,
    ) -> Result<()> {
        let row = &self.tracks[lane[0]].clips;
        let mut by = 0i64;
        for (k, under) in row.iter().enumerate() {
            if block.contains(&k) || apart.contains(&k) {
                continue;
            }
            let span = under.start..under.end();
            for top in block.iter().map(|&m| &row[m]) {
                if top.overlaps(&span) && !joined(top, under) {
                    under.editable()?;
                    by = by.max(i64::from(under.props.layer) - i64::from(top.props.layer) + 1);
                }
            }
        }
        for &t in lane {
            for &m in block {
                let layer = &mut self.tracks[t].clips[m].props.layer;
                *layer = raised(*layer, by)?;
            }
        }
        Ok(())
    }
}
fn raised(layer: i32, by: i64) -> Result<i32> {
    i32::try_from(i64::from(layer) + by).map_err(|_| "too many layers of clips".into())
}
/// Refuses more gain than a clip can have.
pub(super) fn loud(clip: &Clip) -> Result<()> {
    if clip.holds_notes() {
        return Err("clips of notes have no clip gain".into());
    }
    let top = clip.props.line.iter().map(|p| p.gain).fold(1f32, f32::max);
    let most = clip.gain.abs() * top;
    // Room for the rounding of 36 dB.
    if !automation::valid(&clip.props.line, MAX_CLIP_GAIN * 1.0001)
        || !(0.0..=MAX_CLIP_GAIN * 1.0001).contains(&most)
    {
        return Err("clip gain ends at +36 dB, and a line needs its points in order".into());
    }
    Ok(())
}
