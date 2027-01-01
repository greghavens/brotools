//! Elastic Audio: clips that play a stretched copy of their recording. Warp markers
//! hold moments of the recording at places of the copy, and what lies between two of
//! them is stretched or squeezed to fit. The copy is a file of its own, made ahead of
//! playback, and the recording is only ever read. The pitch of a clip is shifted in the
//! same pass: it is stretched further, and played that much faster.
use super::*;
use render::{NewFile, Watch};
use std::collections::BTreeSet;
use stereo::Side;

/// How the time of a sound changes.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Elastic {
    /// Long grains, for chords and mixes.
    #[default]
    Polyphonic,
    /// Short grains, for drums.
    Rhythmic,
    /// Grains in between, for one voice.
    Monophonic,
    /// Like a tape: the pitch changes with the speed.
    Varispeed,
}
impl Elastic {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Polyphonic, "Polyphonic"),
        (Self::Rhythmic, "Rhythmic"),
        (Self::Monophonic, "Monophonic"),
        (Self::Varispeed, "Varispeed"),
    ];
    /// Milliseconds of a grain, and how far it may be put off to fit the last one.
    fn grain(self) -> (u32, u32) {
        match self {
            Self::Polyphonic => (90, 18),
            Self::Rhythmic => (30, 6),
            _ => (50, 14),
        }
    }
}
/// A frame of the recording, and the one of the clip's file where it is heard.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WarpMark {
    pub source: u64,
    pub at: u64,
}
/// What a warped clip was made from. Until something is stretched, the clip plays the
/// recording itself.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Warp {
    pub how: Elastic,
    pub media: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<Side>,
    /// In order. Ahead of the first and behind the last one nothing is stretched.
    pub marks: Vec<WarpMark>,
    /// How much higher it sounds, in hundredths of a semitone.
    #[serde(default, skip_serializing_if = "is_unshifted")]
    pub cents: i32,
}
fn is_unshifted(cents: &i32) -> bool {
    *cents == 0
}
/// Two octaves, up or down.
pub const MOST_CENTS: i32 = 2_400;
pub(super) fn is_shift(cents: i32) -> bool {
    (-MOST_CENTS..=MOST_CENTS).contains(&cents)
}
impl Clip {
    /// How much higher it sounds than its recording, in hundredths of a semitone.
    pub fn cents(&self) -> i32 {
        self.props.warp.as_ref().map_or(0, |w| w.cents)
    }
    /// How many frames of its recording it plays.
    pub fn recorded(&self) -> f64 {
        let marks = self.props.warp.as_ref().map_or(&[][..], |w| &w.marks);
        let map = Map::of(marks);
        map.source((self.offset + self.frames) as f64) - map.source(self.offset as f64)
    }
}
impl Warp {
    /// Every recording it was made from.
    pub(super) fn files(&self) -> impl Iterator<Item = (&Path, Option<&str>)> {
        let right = self.right.iter();
        let right = right.map(|r| (r.media.as_path(), r.sha256.as_deref()));
        std::iter::once((self.media.as_path(), self.sha256.as_deref())).chain(right)
    }
    pub(super) fn files_mut(
        &mut self,
    ) -> impl Iterator<Item = (&mut PathBuf, &mut Option<String>)> {
        let right = self.right.iter_mut().map(|r| (&mut r.media, &mut r.sha256));
        std::iter::once((&mut self.media, &mut self.sha256)).chain(right)
    }
}
/// What a hand does to the warp markers of a clip, on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WarpEdit {
    Add(u64),
    Remove(u64),
    /// From where to where. Without a marker there, a new one is moved. The ends of the
    /// clip hold still.
    Move(u64, u64),
    /// The start, or the end, goes there, and all of the clip is stretched.
    Stretch(bool, u64),
    /// It sounds so many hundredths of a semitone higher than its recording, and has
    /// this many frames.
    Tune(i32, u64),
    /// No marker is left, and nothing is stretched or shifted.
    Clear,
    /// All of it is made again like this.
    How(Elastic),
}
/// Most and least that a part can be stretched.
const FAR: f64 = 8.;

/// Places in the file of a clip, which can lie ahead of it while it is planned, and
/// what is heard there.
#[derive(Clone, Debug, PartialEq)]
struct Map(Vec<(i64, i64)>);
impl Map {
    fn of(marks: &[WarpMark]) -> Self {
        let own = marks.iter().map(|m| (m.source as i64, m.at as i64));
        Self(own.collect())
    }
    /// What is heard at a place.
    fn source(&self, at: f64) -> f64 {
        Self::through(&self.0, at, |m| (m.1, m.0))
    }
    /// Where something is heard.
    fn place(&self, source: f64) -> f64 {
        Self::through(&self.0, source, |m| *m)
    }
    fn through(all: &[(i64, i64)], x: f64, way: impl Fn(&(i64, i64)) -> (i64, i64)) -> f64 {
        let n = all.partition_point(|m| way(m).0 as f64 <= x);
        let beside = |m: &(i64, i64)| way(m).1 as f64 + x - way(m).0 as f64;
        match (n.checked_sub(1).and_then(|n| all.get(n)), all.get(n)) {
            (Some(a), Some(b)) => {
                let ((x0, y0), (x1, y1)) = (way(a), way(b));
                y0 as f64 + (x - x0 as f64) * (y1 - y0) as f64 / (x1 - x0) as f64
            }
            (Some(one), None) | (None, Some(one)) => beside(one),
            (None, None) => x,
        }
    }
    fn plain(&self) -> bool {
        self.0.windows(2).all(Self::straight)
    }
    /// Nothing is stretched between two markers.
    fn straight(m: &[(i64, i64)]) -> bool {
        m[1].0 - m[0].0 == m[1].1 - m[0].1
    }
    fn check(&self) -> Result<()> {
        for m in self.0.windows(2) {
            let (source, place) = (m[1].0 - m[0].0, m[1].1 - m[0].1);
            if source < 1 || place < 1 {
                return Err("a warp marker cannot pass another one".into());
            }
            let ratio = place as f64 / source as f64;
            // A frame or two are no matter.
            if source > 8 && !(1. / FAR..=FAR).contains(&ratio) {
                return Err("this is further than the audio can be stretched".into());
            }
        }
        Ok(())
    }
}

/// The clips of all sides as they will be, and what their new files have in common.
struct Plan {
    clips: Vec<Clip>,
    map: Map,
    /// How long those files are. None if the clips need no new ones.
    length: Option<u64>,
}
/// `length` is that of the shortest recording, and `more` what a file holds beside the
/// clips. All sides have the same place and the same markers.
fn plan(sides: &[&Clip], edit: WarpEdit, how: Elastic, length: u64, more: u64) -> Result<Plan> {
    let clip = *sides.first().ok_or("choose an audio clip")?;
    for side in sides {
        side.editable()?;
        if !side.props.groups.is_empty() {
            return Err("ungroup the clip first".into());
        }
    }
    let marks = clip.props.warp.as_ref().map_or(&[][..], |w| &w.marks);
    let cents = match edit {
        WarpEdit::Tune(cents, _) => cents,
        WarpEdit::Clear => 0,
        _ => clip.cents(),
    };
    if !is_shift(cents) {
        return Err("the pitch goes up or down by two octaves at most".into());
    }
    if cents != 0 && how == Elastic::Varispeed {
        let why = "with Varispeed the pitch follows the length. Set the pitch to 0, \
                   or choose another kind of Elastic Audio";
        return Err(why.into());
    }
    let old = Map::of(marks);
    let (first, last) = (clip.offset as i64, (clip.offset + clip.frames) as i64);
    let place = |at: u64| at as i64 - clip.start as i64 + first;
    let mut map = old.clone();
    let mark = |map: &mut Map, at: i64| {
        let n = map.0.partition_point(|m| m.1 < at);
        if map.0.get(n).is_none_or(|m| m.1 != at) {
            let source = old.source(at as f64).round() as i64;
            map.0.insert(n, (source, at));
        }
    };
    let inside = |at: i64| match first < at && at < last {
        true => Ok(()),
        false => Err("the ends of a clip hold still. Choose a place inside it"),
    };
    let mut start = clip.start;
    match edit {
        WarpEdit::Add(at) => {
            inside(place(at))?;
            mark(&mut map, place(at));
        }
        WarpEdit::Remove(at) => {
            inside(place(at))?;
            for at in [first, last] {
                mark(&mut map, at);
            }
            map.0.retain(|m| m.1 != place(at));
        }
        WarpEdit::Move(from, to) => {
            let (from, to) = (place(from), place(to));
            inside(from)?;
            inside(to)?;
            // What lies outside of the clip stays, and so do its ends.
            for at in [first, last, from] {
                mark(&mut map, at);
            }
            let own = map.0.iter_mut().find(|m| m.1 == from);
            own.ok_or("this warp marker is gone")?.1 = to;
        }
        WarpEdit::Tune(_, frames) if frames == clip.frames => {}
        WarpEdit::Stretch(..) | WarpEdit::Tune(..) => {
            let end = clip.start + clip.frames;
            let (ahead, to) = match edit {
                WarpEdit::Stretch(ahead, to) => (ahead, to),
                WarpEdit::Tune(_, frames) => (false, clip.start.saturating_add(frames)),
                _ => (false, end),
            };
            let frames = match ahead {
                true => end.checked_sub(to),
                false => to.checked_sub(clip.start),
            };
            let frames = frames.filter(|n| *n > 0).ok_or("nothing would be left")?;
            for at in [first, last] {
                mark(&mut map, at);
            }
            let scale = frames as f64 / clip.frames as f64;
            let by = frames as i64 - clip.frames as i64;
            for m in &mut map.0 {
                m.1 = match m.1 {
                    at if at <= first => at,
                    at if at >= last => at + by,
                    at => first + ((at - first) as f64 * scale).round() as i64,
                };
            }
            start = if ahead { to } else { start };
        }
        WarpEdit::Clear => map.0.clear(),
        WarpEdit::How(_) => {}
    }
    map.check()?;
    if cents != 0 && map.0.is_empty() {
        // It says where the file begins.
        mark(&mut map, first);
    }
    let stretched = !old.plain() || clip.props.warp.iter().any(|w| w.media != clip.media);
    let quiet = matches!(edit, WarpEdit::Add(_)) && stretched;
    let plain = map.plain() && !quiet && cents == 0;
    // Where anything of a clip goes that is heard with a moment of the recording.
    let along = |at: i64| match edit {
        WarpEdit::Add(_) | WarpEdit::How(_) => at,
        _ => map.place(old.source(at as f64)).round() as i64,
    };
    let (begin, end) = (along(first), along(last));
    // A file can hold what the recordings do, and no more.
    let reach = (
        map.place(0.).round() as i64,
        map.place(length as f64).round() as i64,
    );
    if begin < reach.0 || end > reach.1 || end <= begin {
        return Err("the recording does not reach that far".into());
    }
    let ramps = |f: &Fades| {
        [
            f.first,
            f.first + f.fade_in,
            f.end.saturating_sub(f.fade_out),
            f.end,
        ]
    };
    // They all begin at one place, whatever only one of them has.
    let mut far = (begin - more as i64, end + more as i64);
    for at in sides.iter().flat_map(|side| {
        let stored = side.props.bypassed.iter().flat_map(|b| b.line.iter());
        let line = side.props.line.iter().chain(stored).map(|p| p.frame);
        let fades = side.fades.iter().flat_map(ramps);
        line.chain(side.props.sync).chain(fades).collect::<Vec<_>>()
    }) {
        far = (far.0.min(along(at as i64)), far.1.max(along(at as i64)));
    }
    for m in &map.0 {
        far = (far.0.min(m.1), far.1.max(m.1));
    }
    let far = match (quiet, plain) {
        (true, _) => (0, 0),
        (_, true) => reach,
        _ => (far.0.max(reach.0), far.1.min(reach.1)),
    };
    let settle = |at: u64| u64::try_from(along(at as i64) - far.0).unwrap_or(0);
    let line = |line: &[GainPoint]| -> Arc<[GainPoint]> {
        let mut line = line.to_vec();
        line.iter_mut().for_each(|p| p.frame = settle(p.frame));
        // Of several that meet the last one counts on.
        line.dedup_by(|next, last| {
            let meet = next.frame <= last.frame;
            if meet {
                *last = GainPoint {
                    frame: last.frame,
                    ..*next
                };
            }
            meet
        });
        line.into()
    };
    let made = Map(map.0.iter().map(|m| (m.0, m.1 - far.0)).collect());
    let length = (!plain && !quiet).then_some((far.1 - far.0) as u64);
    let (first, last) = ((begin - far.0) as u64, (end - far.0) as u64);
    let mut marks = Vec::new();
    for m in &made.0 {
        marks.push(WarpMark {
            source: u64::try_from(m.0)?,
            at: u64::try_from(m.1)?,
        });
    }
    // Ends alone say nothing where nothing is stretched.
    if plain && marks.iter().all(|m| m.at == first || m.at == last) {
        marks.clear();
    }
    let turn = |side: &&Clip| {
        let mut new = (*side).clone();
        let mut warp = side.props.warp.as_deref().cloned().unwrap_or(Warp {
            how,
            media: side.media.clone(),
            sha256: side.sha256.clone(),
            right: side.right.clone(),
            marks: vec![],
            cents,
        });
        (warp.how, warp.marks, warp.cents) = (how, marks.clone(), cents);
        (new.start, new.offset, new.frames) = (start, first, last - first);
        new.fades = side.fades.map(|f| {
            let [from, high, low, to] = ramps(&f).map(settle);
            let ramp = |was: u64, now: u64| if was == 0 { 0 } else { now.max(1) };
            let to = to.min(length.unwrap_or(u64::MAX)).max(from + 1);
            Fades {
                first: from,
                end: to,
                fade_in: ramp(f.fade_in, high - from).min(to - from),
                fade_out: ramp(f.fade_out, to - low.min(to)).min(to - from),
                ..f
            }
        });
        new.props.sync = side.props.sync.map(settle);
        new.props.line = line(&side.props.line);
        if let Some(stored) = &mut new.props.bypassed {
            stored.line = line(&stored.line);
        }
        if plain {
            (new.media, new.sha256) = (warp.media.clone(), warp.sha256.clone());
            new.right.clone_from(&warp.right);
        }
        new.props.warp = (!marks.is_empty()).then(|| Box::new(warp));
        new
    };
    Ok(Plan {
        clips: sides.iter().map(turn).collect(),
        map: made,
        length,
    })
}

impl Session {
    /// Turns Elastic Audio on for these tracks, changes how it sounds, or turns it
    /// off. Then what is stretched stays as it is heard now, and can no longer be
    /// changed. Clips keep their files, which `warp_clips` makes anew.
    pub fn set_elastic(&mut self, tracks: &BTreeSet<usize>, how: Option<Elastic>) -> Result<()> {
        self.staged(|doc| {
            for t in doc.linked(tracks.iter().copied()) {
                let by_ticks = doc.timebase(t) == Timebase::Ticks;
                let track = &mut doc.tracks[t];
                if track.midi.is_some() || track.routing.auxiliary {
                    return Err("only audio tracks can be Elastic Audio tracks".into());
                }
                track.thawed()?;
                if how.is_some() && by_ticks {
                    return Err("give the track the timebase Samples first".into());
                }
                track.props.elastic = how;
                if how.is_none() {
                    track.clips.iter_mut().for_each(|c| c.props.warp = None);
                }
            }
            Ok(())
        })
    }
    /// The clip and those that go with it on the other sides of its track.
    fn sides_of(&self, (t, c): (usize, usize)) -> Result<Vec<(usize, usize)>> {
        let own = self.tracks.get(t).and_then(|t| t.clips.get(c));
        let own = own.ok_or("choose an audio clip")?;
        let place = |c: &Clip| (c.start, c.frames, c.offset, c.props.layer);
        let marks = |c: &Clip| c.props.warp.as_ref().map(|w| (w.marks.clone(), w.cents));
        let mut all = vec![(t, c)];
        for other in self.linked([t]).into_iter().filter(|o| *o != t) {
            let mut clips = self.tracks[other].clips.iter();
            let same = |c: &Clip| place(c) == place(own) && marks(c) == marks(own);
            let n = clips.position(same);
            all.push((other, n.ok_or("both sides of the clip have to be alike")?));
        }
        Ok(all)
    }
    /// Changes the warp markers of clips. New files go beside the recordings. This
    /// goes through all of the audio, so it is nothing for a window.
    pub fn warp_clips(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        edits: &[((usize, usize), WarpEdit)],
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let mut files = Vec::new();
        let done = self.staged(|doc| {
            for (n, (own, edit)) in edits.iter().enumerate() {
                watch.reach(n as f32 / edits.len() as f32)?;
                doc.warp_one(project, pool, *own, *edit, (reserved, watch), &mut files)?;
            }
            Ok(())
        });
        match done {
            Ok(()) => Ok(files),
            Err(e) => Err(render::discard(&files, e)),
        }
    }
    fn warp_one(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        own: (usize, usize),
        edit: WarpEdit,
        (reserved, watch): (&Reserved, &Watch),
        files: &mut Vec<NewFile>,
    ) -> Result<()> {
        let rate = self.sample_rate;
        let root = parent(project).canonicalize()?;
        let places = self.sides_of(own)?;
        for (t, _) in &places {
            self.tracks[*t].thawed()?;
        }
        let sides = places.iter().map(|(t, c)| &self.tracks[*t].clips[*c]);
        let sides = sides.collect::<Vec<_>>();
        let how = match edit {
            WarpEdit::How(how) => how,
            _ => self.tracks[own.0].props.elastic.unwrap_or_default(),
        };
        // The recordings of all sides, each once, which are stretched as one.
        let mut heard = Vec::<Heard>::new();
        for (n, clip) in sides.iter().enumerate() {
            let two = clip.props.warp.as_ref().is_some_and(|w| w.right.is_some());
            if two && clip.right.is_none() {
                return Err("this clip has one side and was stretched from two".into());
            }
            let from = match &clip.props.warp {
                Some(warp) => warp.files().map(owned).collect::<Vec<_>>(),
                None => clip.files().map(owned).collect(),
            };
            for (side, (media, sha256)) in from.into_iter().enumerate() {
                let path = root.join(&media).canonicalize()?;
                if let Some(known) = heard.iter_mut().find(|h| h.path == path) {
                    known.used.push((n, side));
                    match (&known.sha256, sha256) {
                        (Some(own), Some(other)) if *own != other => {
                            let shown = path.display();
                            return Err(format!("conflicting identities for {shown}").into());
                        }
                        (None, Some(given)) => {
                            known.audio = pool.resolve(path, rate, Some(&given), true)?;
                            known.sha256 = Some(given);
                        }
                        _ => {}
                    }
                    continue;
                }
                let audio = pool.resolve(path.clone(), rate, sha256.as_deref(), true)?;
                heard.push(Heard {
                    used: vec![(n, side)],
                    wide: pool.is_wide(path.clone(), rate)?,
                    path,
                    sha256,
                    audio,
                });
            }
        }
        let least = heard.iter().map(|h| h.audio.len() as u64).min();
        let Plan {
            mut clips,
            map,
            length,
        } = plan(&sides, edit, how, least.unwrap_or(0), u64::from(rate) * 5)?;
        if let Some(length) = length {
            for h in heard.iter_mut().filter(|h| h.sha256.is_none()) {
                // From now on only this says which recording it was.
                let found = file_sha256(&h.path)?;
                h.audio = pool.resolve(h.path.clone(), rate, Some(&found), true)?;
                h.sha256 = Some(found);
            }
            let audio = heard.iter().map(|h| h.audio.as_slice()).collect::<Vec<_>>();
            let long = usize::try_from(length)?;
            let cents = clips.first().map_or(0, Clip::cents);
            let made = match cents {
                0 => stretch(&audio, &map, long, how, rate, watch)?,
                _ => shift(&audio, &map, long, (how, cents), rate, watch)?,
            };
            for (h, audio) in heard.iter().zip(made) {
                let stem = clips[h.used[0].0].stem_of(&h.path);
                let file = write(h, &stem, &audio, rate, (reserved, watch))?;
                let media = portable_path(&file.canonicalize()?, &root);
                let sha256 = file_sha256(&file);
                files.push(file);
                let sha256 = Some(sha256?);
                for (n, side) in &h.used {
                    let (clip, media, sha256) = (&mut clips[*n], media.clone(), sha256.clone());
                    let warp = clip.props.warp.as_mut().ok_or("missing warp markers")?;
                    match (side, &mut warp.right) {
                        (0, _) => {
                            warp.sha256.clone_from(&h.sha256);
                            (clip.media, clip.sha256) = (media, sha256);
                        }
                        (_, Some(right)) => {
                            right.sha256.clone_from(&h.sha256);
                            clip.right = Some(Side { media, sha256 });
                        }
                        _ => return Err("the sides of the clip do not fit".into()),
                    }
                    if warp.right.is_none() {
                        clip.right = None;
                    }
                }
            }
        }
        for ((t, c), clip) in places.into_iter().zip(clips) {
            self.tracks[t].clips[c] = clip;
        }
        Ok(())
    }
}
/// A recording that is stretched, and which side of which clip plays it.
struct Heard {
    used: Vec<(usize, usize)>,
    wide: bool,
    path: PathBuf,
    sha256: Option<String>,
    audio: Arc<Vec<Frame>>,
}
/// The new file, beside the recording.
fn write(
    from: &Heard,
    stem: &str,
    audio: &[Frame],
    rate: u32,
    (reserved, watch): (&Reserved, &Watch),
) -> Result<NewFile> {
    let folder = parent(&from.path);
    let temp = tempfile::NamedTempFile::new_in(folder)?;
    let channels = if from.wide { 2 } else { 1 };
    let out = BufWriter::new(temp.as_file());
    let mut out = hound::WavWriter::new(out, render::float(channels, rate))?;
    for x in audio.iter().flat_map(|f| &f[..usize::from(channels)]) {
        out.write_sample(*x)?;
    }
    out.finalize()?;
    temp.as_file().sync_all()?;
    render::keep(temp, folder, &format!("{stem} Elastic"), (reserved, watch))
}
fn owned((media, sha256): (&Path, Option<&str>)) -> (PathBuf, Option<String>) {
    (media.to_owned(), sha256.map(str::to_owned))
}

/// What the map makes of these recordings, all with the same cuts so that they stay
/// in phase. Where nothing is stretched, it is the recording itself.
fn stretch(
    sides: &[&[Frame]],
    map: &Map,
    length: usize,
    how: Elastic,
    rate: u32,
    watch: &Watch,
) -> Result<Vec<Vec<Frame>>> {
    let mut out = vec![vec![[0f32; 2]; length]; sides.len()];
    if how == Elastic::Varispeed {
        for at in 0..length {
            if at.is_multiple_of(1 << 14) {
                watch.reach(at as f32 / length as f32)?;
            }
            let place = map.source(at as f64);
            let speed = map.source(at as f64 + 1.) - place;
            for (out, side) in out.iter_mut().zip(sides) {
                out[at] = between(side, place, speed);
            }
        }
        return Ok(out);
    }
    let (grain, off) = how.grain();
    let hop = (rate as usize * grain as usize / 2000).max(8);
    let off = (rate * off / 1000) as i64;
    let get = |side: &[Frame], at: i64| {
        let at = usize::try_from(at).ok();
        at.and_then(|at| side.get(at)).copied().unwrap_or([0.; 2])
    };
    let mono = |at: i64| {
        let all = sides.iter().map(|side| get(side, at));
        all.map(|f| f[0] + f[1]).sum::<f32>()
    };
    let parts = map.0.windows(2).filter(|m| !Map::straight(m));
    let parts = parts.map(|m| (m[0], m[1])).collect::<Vec<_>>();
    let mut done = 0;
    let whole = parts.iter().map(|(a, b)| b.1 - a.1).sum::<i64>().max(1);
    for (a, b) in parts {
        // Grains from marker to marker, one in the middle of each of them, so that
        // every marker holds its sound however near they are.
        let long = b.1 - a.1;
        let count = (long as usize).div_ceil(hop) as i64;
        let centre = |n: i64| a.1 + long * n / count;
        let half = (long / count).max(1);
        let mut last = (a.1, a.0);
        for n in 1..=count {
            if n % 64 == 1 {
                watch.reach((done + last.0 - a.1) as f32 / whole as f32)?;
            }
            let at = centre(n);
            let place = match n {
                // An attack stays whole on both sides of its marker.
                n if n >= count - 1 => b.0 + at - b.1,
                1 => a.0 + at - a.1,
                _ => {
                    // The one near its place that goes on best from the last one.
                    let place = map.source(at as f64).round() as i64;
                    let next = last.1 + at - last.0;
                    let fits = |by: i64, step: usize| {
                        let (mut both, mut own) = (0f32, 1e-9f32);
                        for i in (-half..half).step_by(step) {
                            let (a, b) = (mono(next + i), mono(place + by + i));
                            both += a * b;
                            own += b * b;
                        }
                        both / own.sqrt()
                    };
                    let best = |all: &mut dyn Iterator<Item = i64>, step| {
                        let all = all.map(|by| (by, fits(by, step)));
                        all.max_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |b| b.0)
                    };
                    let rough = best(&mut (-off..=off).step_by(8), 8);
                    place + best(&mut (rough - 7..=rough + 7), 4)
                }
            };
            // From the middle of the last grain to that of this one.
            for slot in last.0.max(0)..at.min(length as i64) {
                let part = (slot - last.0) as f64 / (at - last.0) as f64;
                let new = (0.5 - 0.5 * (std::f64::consts::PI * part).cos()) as f32;
                for (out, side) in out.iter_mut().zip(sides) {
                    let one = get(side, last.1 + slot - last.0);
                    let two = get(side, place + slot - at);
                    let mix = |n: usize| one[n] * (1. - new) + two[n] * new;
                    out[slot as usize] = [mix(0), mix(1)];
                }
            }
            last = (at, place);
        }
        done += long;
    }
    // All else is the recording itself.
    let mut parts = vec![(0, map.0.first().map_or(0, |m| m.1))];
    let straight = map.0.windows(2).filter(|m| Map::straight(m));
    parts.extend(straight.map(|m| (m[0].1, m[1].1)));
    parts.push((map.0.last().map_or(0, |m| m.1), length as i64));
    for at in parts.into_iter().flat_map(|(from, to)| from..to) {
        for (out, side) in out.iter_mut().zip(sides) {
            if let Some(slot) = out.get_mut(at as usize) {
                *slot = get(side, map.source(at as f64).round() as i64);
            }
        }
    }
    Ok(out)
}
/// The same with another pitch. The sound is made longer by as much as it goes up, and
/// then played that much faster.
fn shift(
    sides: &[&[Frame]],
    map: &Map,
    length: usize,
    (how, cents): (Elastic, i32),
    rate: u32,
    watch: &Watch,
) -> Result<Vec<Vec<Frame>>> {
    let long = (length as f64 * 2f64.powf(f64::from(cents) / 1200.)).round();
    // Something is always left of what is not empty.
    let long = long.max(length.min(1) as f64);
    let speed = long / (length as f64).max(1.);
    // All of it is stretched now, also ahead of the first marker and behind the last.
    let ends = [0, length as i64].map(|at| (map.source(at as f64).round() as i64, at));
    let mut wide = map.0.clone();
    wide.extend(ends);
    wide.sort_unstable_by_key(|m| m.1);
    wide.dedup_by_key(|m| m.1);
    let place = |at: i64| (at as f64 * speed).round() as i64;
    let mut wide = Map(wide.into_iter().map(|m| (m.0, place(m.1))).collect());
    // Going down, two that are neighbors can meet.
    wide.0.dedup_by_key(|m| m.1);
    let made = stretch(sides, &wide, long as usize, how, rate, watch)?;
    // Without what is too high for this speed.
    const WINGS: f64 = 16.;
    const FINE: f64 = 512.;
    let cut = (1. / speed).min(1.);
    let wing = WINGS / cut;
    let kernel = (0..=(wing * FINE) as usize + 1).map(|n| {
        let x = n as f64 / FINE;
        let turn = std::f64::consts::PI * x * cut;
        let sinc = if n == 0 { 1. } else { turn.sin() / turn };
        let window = 0.5 + 0.5 * (std::f64::consts::PI * (x / wing).min(1.)).cos();
        (sinc * window * cut) as f32
    });
    let kernel = kernel.collect::<Vec<_>>();
    let mut out = Vec::with_capacity(made.len());
    for side in &made {
        let mut own = Vec::with_capacity(length);
        for at in 0..length {
            if at.is_multiple_of(1 << 14) {
                watch.go_on()?;
            }
            let at = at as f64 * speed;
            let first = (at - wing).ceil().max(0.) as usize;
            let last = ((at + wing).floor() as usize + 1).min(side.len());
            let mut sum = [0f32; 2];
            for (i, frame) in (first..last).zip(&side[first.min(last)..last]) {
                let far = (i as f64 - at).abs() * FINE;
                let (n, part) = (far as usize, far.fract() as f32);
                let weight = kernel[n] + (kernel[n + 1] - kernel[n]) * part;
                sum = [sum[0] + frame[0] * weight, sum[1] + frame[1] * weight];
            }
            own.push(sum);
        }
        out.push(own);
    }
    Ok(out)
}
/// The recording between two samples, without what is too high for this speed.
fn between(side: &[Frame], at: f64, speed: f64) -> Frame {
    const WINGS: f64 = 16.;
    let cut = (1. / speed.max(1e-3)).min(1.);
    let wide = (WINGS / cut).min(WINGS * FAR);
    if (speed - 1.).abs() < 1e-12 && (at - at.round()).abs() < 1e-6 {
        let at = at.round();
        let own = (at >= 0.).then(|| side.get(at as usize)).flatten();
        return own.copied().unwrap_or([0.; 2]);
    }
    let (mut sum, mut all) = ([0f64; 2], 0f64);
    let first = (at - wide).ceil() as i64;
    for i in first..=(at + wide).floor() as i64 {
        let x = i as f64 - at;
        let turn = std::f64::consts::PI * x * cut;
        let sinc = if turn.abs() < 1e-9 {
            1.
        } else {
            turn.sin() / turn
        };
        let window = 0.5 + 0.5 * (std::f64::consts::PI * x / wide).cos();
        let weight = sinc * window;
        all += weight;
        if let Some(f) = usize::try_from(i).ok().and_then(|i| side.get(i)) {
            sum = [
                sum[0] + weight * f64::from(f[0]),
                sum[1] + weight * f64::from(f[1]),
            ];
        }
    }
    sum.map(|x| (x / all) as f32)
}
