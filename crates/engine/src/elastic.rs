//! Elastic Audio: clips that play a stretched copy of their recording. Warp markers
//! hold moments of the recording at places of the copy, and what lies between two of
//! them is stretched or squeezed to fit. The copy is a file of its own, made ahead of
//! playback, and the recording is only ever read.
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
    /// From where to where. Without a marker there, a new one is moved.
    Move(u64, u64),
    /// The start, or the end, goes there, and all of the clip is stretched.
    Stretch(bool, u64),
    /// No marker is left, and nothing is stretched.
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
        self.0
            .windows(2)
            .all(|m| m[1].0 - m[0].0 == m[1].1 - m[0].1)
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

/// A clip as it will be, and from where to where its new file reaches.
struct Plan {
    clip: Clip,
    map: Map,
    /// None if nothing is stretched, so that the clip plays the recording.
    file: Option<std::ops::Range<i64>>,
}
/// `length` is that of the recording, and `more` what its file holds beside the clip.
fn plan(clip: &Clip, edit: WarpEdit, how: Elastic, length: u64, more: u64) -> Result<Plan> {
    clip.editable()?;
    if !clip.props.groups.is_empty() {
        return Err("ungroup the clip first".into());
    }
    let mut warp = clip.props.warp.as_deref().cloned().unwrap_or(Warp {
        how,
        media: clip.media.clone(),
        sha256: clip.sha256.clone(),
        right: clip.right.clone(),
        marks: vec![],
    });
    warp.how = how;
    let old = Map::of(&warp.marks);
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
        false => Err("choose a place inside the clip"),
    };
    let mut new = clip.clone();
    let (mut scale, mut bare) = (1., false);
    match edit {
        WarpEdit::Add(at) => {
            inside(place(at))?;
            mark(&mut map, place(at));
        }
        WarpEdit::Remove(at) => {
            map.0.retain(|m| m.1 != place(at));
            // Without any the clip still begins with the same sound.
            bare = map.0.is_empty();
            if bare {
                mark(&mut map, first);
            }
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
        WarpEdit::Stretch(start, to) => {
            let end = clip.start + clip.frames;
            let frames = match start {
                true => end.checked_sub(to),
                false => to.checked_sub(clip.start),
            };
            let frames = frames.filter(|n| *n > 0).ok_or("nothing would be left")?;
            for at in [first, last] {
                mark(&mut map, at);
            }
            scale = frames as f64 / clip.frames as f64;
            let by = frames as i64 - clip.frames as i64;
            for m in &mut map.0 {
                m.1 = match m.1 {
                    at if at <= first => at,
                    at if at >= last => at + by,
                    at => first + ((at - first) as f64 * scale).round() as i64,
                };
            }
            (new.start, new.frames) = (if start { to } else { clip.start }, frames);
        }
        WarpEdit::Clear => map.0.clear(),
        WarpEdit::How(_) => {}
    }
    map.check()?;
    // Moments of the clip itself go along with all of it, or with what is heard.
    let clear = edit == WarpEdit::Clear;
    let along = |at: u64| match () {
        () if clear => old.source(at as f64).round() as i64,
        () if at as i64 <= first => at as i64,
        () => first + ((at as i64 - first) as f64 * scale).round() as i64,
    };
    let plain = map.plain();
    if clear {
        let (from, to) = (along(clip.offset), along(clip.offset + clip.frames));
        new.frames = u64::try_from(to - from)?.max(1);
        new.offset = from as u64;
    }
    // The file can begin with the first frame of the recording at the earliest.
    let start = map.place(0.).round() as i64;
    let end = map.place(length as f64).floor() as i64;
    let begin = along(clip.offset);
    if begin < start || begin >= end {
        return Err("the recording does not reach that far".into());
    }
    new.frames = new.frames.min((end - begin) as u64);
    let from = match plain {
        true => start,
        false => {
            let mut all = vec![begin - more as i64, map.0[0].1];
            all.extend(clip.fades.map(|f| along(f.first)));
            all.extend(clip.props.line.first().map(|p| along(p.frame)));
            all.extend(clip.props.sync.map(along));
            all.into_iter().min().unwrap_or(start).max(start)
        }
    };
    let whole = match plain {
        true => None,
        false => {
            let far = map.0.last().map_or(end, |m| m.1);
            let reach = begin + new.frames as i64 + more as i64;
            Some(from..far.max(reach).min(end))
        }
    };
    let settle = |at: u64| u64::try_from(along(at) - from).unwrap_or(0);
    new.offset = settle(clip.offset);
    if let Some(f) = &mut new.fades {
        let ramp = |frames: u64| ((frames as f64 * scale).round() as u64).max(1);
        (f.first, f.end) = (settle(f.first), settle(f.end));
        (f.fade_in, f.fade_out) = (ramp(f.fade_in), ramp(f.fade_out));
        let most = f.end.saturating_sub(f.first);
        (f.fade_in, f.fade_out) = (f.fade_in.min(most), f.fade_out.min(most));
        if clip.fades.is_some_and(|f| f.fade_in == 0) {
            f.fade_in = 0;
        }
        if clip.fades.is_some_and(|f| f.fade_out == 0) {
            f.fade_out = 0;
        }
    }
    new.props.sync = new.props.sync.map(settle);
    let mut line = clip.props.line.to_vec();
    line.iter_mut().for_each(|p| p.frame = settle(p.frame));
    line.dedup_by_key(|p| p.frame);
    new.props.line = line.into();
    for m in &mut map.0 {
        m.1 -= from;
    }
    let marks = map.0.iter().map(|m| {
        Ok(WarpMark {
            source: u64::try_from(m.0)?,
            at: u64::try_from(m.1)?,
        })
    });
    warp.marks = marks.collect::<Result<_>>()?;
    if bare {
        warp.marks.clear();
    }
    if plain {
        (new.media, new.sha256) = (warp.media.clone(), warp.sha256.clone());
        new.right.clone_from(&warp.right);
    }
    let whole = whole.map(|r| 0..r.end - r.start);
    let same = clip.props.warp.as_ref();
    let stretched = same.is_some_and(|w| w.media != clip.media);
    // One more marker that nothing is moved by changes no sound.
    let quiet = matches!(edit, WarpEdit::Add(_)) && stretched;
    if quiet {
        let mut own = clip.clone();
        let mut warp = warp.clone();
        let mut held = old.clone();
        if let WarpEdit::Add(at) = edit {
            mark(&mut held, place(at));
        }
        warp.marks = held
            .0
            .iter()
            .map(|m| WarpMark {
                source: m.0 as u64,
                at: m.1 as u64,
            })
            .collect();
        own.props.warp = Some(Box::new(warp));
        return Ok(Plan {
            clip: own,
            map: held,
            file: None,
        });
    }
    new.props.warp = (!warp.marks.is_empty()).then(|| Box::new(warp));
    Ok(Plan {
        clip: new,
        map,
        file: whole,
    })
}

impl Session {
    /// Turns Elastic Audio on for these tracks, changes how it sounds, or turns it
    /// off. Then what is stretched stays as it is heard now, and can no longer be
    /// changed. Clips keep their files, which `warp_clips` makes anew.
    pub fn set_elastic(&mut self, tracks: &BTreeSet<usize>, how: Option<Elastic>) -> Result<()> {
        self.staged(|doc| {
            for t in doc.linked(tracks.iter().copied()) {
                let track = &mut doc.tracks[t];
                if track.midi.is_some() || track.routing.auxiliary {
                    return Err("only audio tracks can be Elastic Audio tracks".into());
                }
                track.thawed()?;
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
        let marks = |c: &Clip| c.props.warp.as_ref().map(|w| w.marks.clone());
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
        let mut plans = Vec::new();
        // The recordings of all sides, which are stretched as one.
        let mut heard = Vec::new();
        for (t, c) in self.sides_of(own)? {
            self.tracks[t].thawed()?;
            let clip = &self.tracks[t].clips[c];
            let how = match edit {
                WarpEdit::How(how) => how,
                _ => self.tracks[t].props.elastic.unwrap_or_default(),
            };
            let from = clip.props.warp.as_ref();
            let from = from.map_or_else(
                || clip.files().map(owned).collect::<Vec<_>>(),
                |w| w.files().map(owned).collect(),
            );
            let mut least = u64::MAX;
            for (media, sha256) in from {
                let path = root.join(&media).canonicalize()?;
                let audio = pool.resolve(path.clone(), rate, sha256.as_deref(), true)?;
                least = least.min(audio.len() as u64);
                heard.push((plans.len(), pool.is_wide(path.clone(), rate)?, path, audio));
            }
            let plan = plan(clip, edit, how, least, u64::from(rate) * 5)?;
            plans.push(((t, c), how, plan));
        }
        let Some((_, how, first)) = plans.first() else {
            return Ok(());
        };
        let mut made = Vec::new();
        if let Some(range) = &first.file {
            let sides = heard.iter().map(|h| h.3.as_slice()).collect::<Vec<_>>();
            let length = usize::try_from(range.end)?;
            made = stretch(&sides, &first.map, length, *how, rate, watch)?;
        }
        for ((n, wide, path, _), audio) in heard.iter().zip(made) {
            let folder = parent(path);
            let temp = tempfile::NamedTempFile::new_in(folder)?;
            let channels = if *wide { 2 } else { 1 };
            let out = BufWriter::new(temp.as_file());
            let mut out = hound::WavWriter::new(out, render::float(channels, rate))?;
            for frame in &audio {
                for x in &frame[..usize::from(channels)] {
                    out.write_sample(*x)?;
                }
            }
            out.finalize()?;
            temp.as_file().sync_all()?;
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let name = format!("{stem} Elastic");
            let file = render::keep(temp, folder, &name, (reserved, watch))?;
            let media = portable_path(&file.canonicalize()?, &root);
            let sha256 = Some(file_sha256(&file)?);
            files.push(file);
            let clip = &mut plans[*n].2.clip;
            let first = heard.iter().position(|h| h.0 == *n);
            if first.is_some_and(|f| heard[f].2 == *path) {
                (clip.media, clip.sha256) = (media, sha256);
            } else {
                clip.right = Some(Side { media, sha256 });
            }
        }
        for ((t, c), _, plan) in plans {
            self.tracks[t].clips[c] = plan.clip;
        }
        Ok(())
    }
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
    let half = hop as i64;
    let mut last = None::<i64>;
    let count = length / hop + 2;
    for n in 0..count {
        if n.is_multiple_of(64) {
            watch.reach(n as f32 / count as f32)?;
        }
        // The middle of the grain.
        let at = n as i64 * half;
        let wanted = exact(map, at, half);
        let place = match (wanted, last) {
            (Ok(place), _) => place,
            (Err(place), None) => place,
            // The one near its place that goes on best from the last one.
            (Err(place), Some(last)) => {
                let next = last + half;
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
        last = Some(place);
        for i in -half..half {
            let Some(slot) = usize::try_from(at + i).ok().filter(|s| *s < length) else {
                continue;
            };
            let weight = 0.5 + 0.5 * (std::f64::consts::PI * i as f64 / half as f64).cos();
            for (out, side) in out.iter_mut().zip(sides) {
                let frame = get(side, place + i);
                out[slot][0] += frame[0] * weight as f32;
                out[slot][1] += frame[1] * weight as f32;
            }
        }
    }
    // Sums of the same samples differ from them in the last bit.
    let mut parts = vec![(0, map.0.first().map_or(0, |m| m.1))];
    let straight = map.0.windows(2);
    let straight = straight.filter(|m| m[1].0 - m[0].0 == m[1].1 - m[0].1);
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
/// The middle of what a grain here plays: exactly that where nothing is stretched, and
/// around a marker, so that the attack of its sound stays whole. Or about where.
fn exact(map: &Map, at: i64, half: i64) -> std::result::Result<i64, i64> {
    let near = map.0.iter().min_by_key(|m| (m.1 - at).abs());
    let about = map.source(at as f64).round() as i64;
    if let Some(m) = near.filter(|m| (m.1 - at).abs() <= half) {
        return Ok(m.0 + at - m.1);
    }
    let n = map.0.partition_point(|m| m.1 <= at);
    let straight = match (n.checked_sub(1).map(|n| map.0[n]), map.0.get(n)) {
        (Some(a), Some(b)) => b.0 - a.0 == b.1 - a.1,
        _ => true,
    };
    if straight { Ok(about) } else { Err(about) }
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
