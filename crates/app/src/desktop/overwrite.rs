//! Destructive recording. The take goes into the recording that a clip plays,
//! in a new file, so that Undo can take it back. No file is ever changed.
use super::*;
use crate::{multitrack::TrackTake, record};
use brotools_engine::{Clip, Container, Depth, NewFile, Reserved, Side, WavTake};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

mod rendered;
pub(super) use rendered::Rendered;

/// The clip that each track played there, and the one that plays it with the
/// take in it, or why there is none.
pub(super) type Woven = BTreeMap<usize, (Clip, std::result::Result<(Clip, Made), String>)>;
/// The audible channel layout, established by the recording worker.
#[derive(Clone, Copy)]
enum Layout {
    Mono,
    Stereo,
}
/// Files of ours that go again, unless a clip got them.
#[derive(Default)]
pub(super) struct Made {
    layout: Option<Layout>,
    pub(super) files: Vec<NewFile>,
    pub used: Cell<bool>,
    pub originals: Vec<NewFile>,
}
impl Made {
    pub fn retire(&self) -> String {
        if self.originals.is_empty() || !self.used.get() {
            return String::new();
        }
        if self.files.is_empty()
            || self
                .files
                .iter()
                .chain(&self.originals)
                .any(|file| !file.ours(file))
        {
            return "Recording changed. Separate take retained.".into();
        }
        brotools_engine::discard(&self.originals, "".into()).to_string()
    }
}
impl Drop for Made {
    fn drop(&mut self) {
        if !self.used.get() {
            let _ = brotools_engine::discard(&self.files, "".into());
        }
    }
}

#[derive(Clone, Copy)]
struct Update<'a> {
    old: &'a Clip,
    new: &'a Clip,
    id: Option<[u32; 4]>,
}
type Updates<'a> = BTreeMap<&'a PathBuf, Option<Update<'a>>>;

// Each side may play one recording and use several more to find transients.
// Resolve all those identities before changing the clip or its analysis order.
fn live_update(c: &Clip, changes: &Updates<'_>) -> Option<Clip> {
    let warp = c.props.warp.as_ref()?;
    warp.live.as_ref()?;
    if c.props.lock.edit
        || c.props.lock.time
        || c.props.notes.is_some()
        || !c.props.groups.is_empty()
        || c.props.channel.is_some()
        || warp.media != c.media
        || warp.sha256 != c.sha256
        || warp.right != c.right
    {
        return None;
    }
    let sides = |clip: &Clip| {
        clip.files()
            .map(|(media, hash)| Side {
                media: media.into(),
                sha256: hash.map(str::to_owned),
            })
            .collect::<Vec<_>>()
    };
    let own = sides(c);
    let mut cuts = if warp.cuts.is_empty() && own.len() == 1 {
        own.clone()
    } else {
        warp.cuts.clone()
    };
    let distinct = cuts.iter().map(|s| &s.media).collect::<BTreeSet<_>>().len() == cuts.len();
    if !distinct || !own.iter().all(|s| cuts.contains(s)) {
        return None;
    }
    let mut changed = false;
    let mut next = c.clone();
    let mut audible = own.clone();
    let complete = cuts == own;
    for cut in &mut cuts {
        let Some(update) = changes.get(&cut.media) else {
            continue;
        };
        let Update { old, new, id } = (*update)?;
        let before = sides(old);
        let after = sides(new);
        let source = before.iter().position(|s| s == cut)?;
        if old.props.channel.is_some()
            || before
                .iter()
                .any(|s| !matches!(changes.get(&s.media),Some(Some(u)) if std::ptr::eq(u.old,old)))
        {
            return None;
        }
        changed = true;
        if before.len() != after.len() {
            // Only the complete stereo owner can change file layout.
            if before != own || !complete {
                return None;
            }
            audible = after.clone();
            cuts = after;
            if c.props.recorded_on != id {
                next.props.recorded_on = None;
            }
            break;
        }
        if let Some(index) = own.iter().position(|s| s == cut) {
            audible[index] = after[source].clone();
            if c.props.recorded_on != id {
                next.props.recorded_on = None;
            }
        }
        cut.clone_from(&after[source]);
    }
    if !changed {
        return None;
    }
    next.media.clone_from(&audible[0].media);
    next.sha256.clone_from(&audible[0].sha256);
    next.right = audible.get(1).cloned();
    let map = next.props.warp.as_mut()?;
    map.media.clone_from(&next.media);
    map.sha256.clone_from(&next.sha256);
    map.right.clone_from(&next.right);
    map.cuts = if cuts.len() == 1 { Vec::new() } else { cuts };
    Some(next)
}

fn follow_live(doc: &mut Session, changes: &Updates<'_>) {
    if changes.is_empty() {
        return;
    }
    let mut pairs = BTreeMap::new();
    for (t, track) in doc.tracks.iter_mut().enumerate() {
        if track.frozen.is_some() {
            continue;
        }
        for (i, clip) in track.clips.iter_mut().enumerate() {
            let Some(next) = live_update(clip, changes) else {
                continue;
            };
            if let Some(take) = track.take.filter(|p| p.side != 0) {
                // A locked, incomplete or incompatible partner blocks both sides.
                let pair = pairs
                    .entry((take.group, take.lane, i))
                    .or_insert([None, None]);
                if matches!(take.side, 1 | 2) {
                    pair[usize::from(take.side - 1)] = Some((t, next));
                }
            } else {
                *clip = next;
            }
        }
    }
    for ((_, _, i), pair) in pairs {
        let [Some((l, a)), Some((r, b))] = pair else {
            continue;
        };
        if (a.start, a.frames, a.offset, a.props.layer)
            != (b.start, b.frames, b.offset, b.props.layer)
            || a.right.is_some()
            || b.right.is_some()
            || a.props.warp.as_ref().map(|w| &w.cuts) != b.props.warp.as_ref().map(|w| &w.cuts)
        {
            continue;
        }
        doc.tracks[l].clips[i] = a;
        doc.tracks[r].clips[i] = b;
    }
    for clip in &mut doc.loose {
        if let Some(next) = live_update(clip, changes) {
            *clip = next;
        }
    }
}

fn source_updates<'a>(doc: &Session, inside: &BTreeSet<usize>, woven: &'a Woven) -> Updates<'a> {
    let mut updates = Updates::new();
    for i in inside {
        let Some((old, Ok((new, made)))) = woven.get(i) else {
            continue;
        };
        let id = doc.tracks[*i]
            .props
            .recording_id
            .filter(|&id| Some(id) == old.props.recorded_on);
        for media in std::iter::once(&old.media).chain(old.right.iter().map(|s| &s.media)) {
            updates
                .entry(media)
                .and_modify(|v| *v = None)
                .or_insert(made.layout.map(|_| Update { old, new, id }));
        }
    }
    updates
}

/// Explicitly follow one unambiguous full-source replacement in this
/// session only. The original bytes and the undo snapshot never change.
pub(super) fn follow(doc: &mut Session, inside: &BTreeSet<usize>, woven: &Woven) {
    let mut changes = BTreeMap::new();
    let updates = source_updates(doc, inside, woven);
    for i in inside {
        let Some((old, Ok((new, made)))) = woven.get(i) else {
            continue;
        };
        let id = doc.tracks[*i]
            .props
            .recording_id
            .filter(|&id| Some(id) == old.props.recorded_on);
        let replacement = made.layout.map(|layout| (old, new, layout, id));
        changes
            .entry(&old.media)
            .and_modify(|v| *v = None)
            .or_insert(replacement);
    }
    follow_live(doc, &updates);
    let clips = doc
        .tracks
        .iter_mut()
        .filter(|t| t.frozen.is_none())
        .flat_map(|t| &mut t.clips);
    for c in clips.chain(&mut doc.loose) {
        let Some(Some((old, new, layout, id))) = changes.get(&c.media) else {
            continue;
        };
        if c.props.lock.edit
            || c.props.lock.time
            || c.props.notes.is_some()
            || c.props.warp.is_some()
            || !c.props.groups.is_empty()
            || c.sha256 != old.sha256
            || c.right != old.right
        {
            continue;
        }
        let mut channel = None;
        let mut right = new.right.as_ref();
        let mut media = &new.media;
        let mut hash = &new.sha256;
        match (layout, old.props.channel, c.props.channel) {
            // A printed extract now has a mono file of its own.
            (Layout::Mono, a, b) if a == b => {}
            (Layout::Stereo, None, None) => {}
            (Layout::Stereo, None, Some(side @ (0 | 1))) if old.right.is_none() => {
                if let Some(other) = right.take() {
                    if side == 1 {
                        media = &other.media;
                        hash = &other.sha256;
                    }
                } else {
                    channel = Some(side);
                }
            }
            _ => continue,
        }
        c.media.clone_from(media);
        c.sha256.clone_from(hash);
        c.props.channel = channel;
        if c.props.recorded_on != *id {
            c.props.recorded_on = None;
        }
        c.right = right.cloned();
    }
}
fn end(c: &Clip) -> u64 {
    c.start.saturating_add(c.frames)
}
// Appending is limited to the unique last clip, never a gap between
// clips. The worker checks the recording's actual end and identity.
fn append_target(doc: &Session, t: usize, at: u64) -> Option<&Clip> {
    let row = doc.tracks.get(t)?;
    if row.frozen.is_some() || row.clips.iter().any(|c| end(c) > at) {
        return None;
    }
    let mut last = row.clips.iter().filter(|c| end(c) == at);
    let c = last.next()?;
    (last.next().is_none()
        && c.frames != 0
        && !c.muted
        && !c.props.lock.edit
        && !c.props.lock.time
        && c.props.groups.is_empty()
        && c.props.channel.is_none()
        && c.props.warp.is_none()
        && !c.holds_notes()
        && c.fades.is_none()
        && c.files().all(|(_, hash)| hash.is_some()))
    .then_some(c)
}

/// The clips that takes from `at` on go into. The sides of a pair go together.
pub(super) fn under(doc: &Session, tracks: &BTreeSet<usize>, at: u64) -> BTreeMap<usize, Clip> {
    let one = |t: usize| {
        // The same one that a click there takes.
        let clips = doc.tracks[t].clips.iter().enumerate();
        let here = clips.filter(|(_, c)| c.start <= at && at < end(c));
        let Some((_, top)) = here.max_by_key(|(n, c)| (c.props.layer, *n)) else {
            let last = append_target(doc, t, at)?;
            return doc.linked([t]).is_subset(tracks).then(|| last.clone());
        };
        let plain = !top.muted && !top.props.lock.edit && top.props.groups.is_empty();
        let plain = plain
            && top.props.warp.as_ref().is_none_or(|w| {
                w.live.is_none()
                    || (!top.props.lock.time
                        && top.props.channel.is_none()
                        && top.props.notes.is_none()
                        && doc.linked([t]).is_subset(tracks)
                        && doc.tracks[t].frozen.is_none()
                        && doc.tracks[t].props.elastic == Some(w.how))
            });
        plain.then(|| top.clone())
    };
    let place = |c: &Clip| (c.start, c.frames, c.offset);
    let mut found = BTreeMap::new();
    for &t in tracks {
        let sides = doc.linked([t]).into_iter().map(one);
        let Some(sides) = sides.collect::<Option<Vec<_>>>() else {
            continue;
        };
        if let Some(own) = one(t).filter(|own| {
            sides.iter().all(|s| {
                place(s) == place(own)
                    && (sides.len() == 1
                        || own.stretched().is_none() && s.stretched().is_none()
                        || (own.props.layer == s.props.layer
                            && own.right.is_none()
                            && s.right.is_none()
                            && own.stretched() == s.stretched()))
            })
        }) {
            found.insert(t, own);
        }
    }
    found
}
/// One file, frame by frame.
struct Source {
    samples: Box<dyn Iterator<Item = hound::Result<f32>>>,
    channels: usize,
    only: Option<u8>,
    depth: Depth,
    rate: u32,
    frames: u64,
}
impl Source {
    fn open(path: &Path, only: Option<u8>) -> Result<Self> {
        let wav = brotools_engine::open_audio(path)?;
        let (spec, frames) = (wav.spec(), u64::from(wav.duration()));
        let scale = 2f32.powi(1 - i32::from(spec.bits_per_sample));
        let whole = spec.sample_format == hound::SampleFormat::Int;
        let channels = usize::from(spec.channels);
        if channels > 2 && only.is_none() || only.is_some_and(|n| usize::from(n) >= channels) {
            return Err("its channels cannot be recorded over".into());
        }
        Ok(Self {
            samples: match whole {
                true => Box::new(
                    wav.into_samples::<i32>()
                        .map(move |x| Ok(x? as f32 * scale)),
                ),
                false => Box::new(wav.into_samples::<f32>()),
            },
            channels,
            only,
            depth: match spec.bits_per_sample {
                16 if whole => Depth::Int16,
                24 if whole => Depth::Int24,
                _ => Depth::Float,
            },
            rate: spec.sample_rate,
            frames,
        })
    }
    /// Nothing sounds behind its end.
    fn next(&mut self) -> Result<[f32; 2]> {
        let mut out = [0.; 2];
        for n in 0..self.channels {
            let x = self.samples.next().transpose()?.unwrap_or(0.);
            match self.only {
                Some(only) if usize::from(only) == n => out = [x; 2],
                Some(_) => {}
                None if n == 0 => out = [x; 2],
                None => out[1] = x,
            }
        }
        Ok(out)
    }
}
/// Both sides of what a clip plays.
struct Sides(Source, Option<Source>);
impl Sides {
    fn open(root: &Path, clip: &Clip) -> Result<Self> {
        let only = clip.props.channel;
        let right = clip.right.as_ref();
        let right = right.map(|r| Source::open(&root.join(&r.media), only));
        Ok(Self(
            Source::open(&root.join(&clip.media), only)?,
            right.transpose()?,
        ))
    }
    fn next(&mut self) -> Result<[f32; 2]> {
        let left = self.0.next()?;
        Ok(match &mut self.1 {
            Some(right) => [left[0], right.next()?[1]],
            None => left,
        })
    }
    fn depth(&self) -> Depth {
        let right = self.1.as_ref().map_or(self.0.depth, |r| r.depth);
        widest(self.0.depth, right)
    }
    fn wide(&self) -> bool {
        self.1.is_some() || self.0.channels > 1 && self.0.only.is_none()
    }
}
fn widest(a: Depth, b: Depth) -> Depth {
    if a.bytes() < b.bytes() { b } else { a }
}
/// Own all scratch files until every side of a live punch has been woven.
pub(super) struct Prints {
    session: Session,
    prepared: BTreeSet<usize>,
    scratch: Vec<Made>,
}

impl Prints {
    pub(super) fn new(mut session: Session, selected: &BTreeMap<usize, Clip>) -> Self {
        for (&track, clip) in selected {
            session.tracks[track].clips = vec![clip.clone()];
        }
        Self {
            session,
            prepared: BTreeSet::new(),
            scratch: Vec::new(),
        }
    }

    fn get(
        &mut self,
        track: usize,
        old: &Clip,
        project: &Path,
        reserved: &Reserved,
    ) -> Result<&Clip> {
        if !self.prepared.contains(&track) {
            let peers = self.session.linked([track]);
            // Isolate the exact top clips selected before the recording ended.
            // Both inputs must reach the very same Elastic Audio analysis.
            for &i in &peers {
                let lane = &mut self.session.tracks[i];
                lane.props.real_time = false;
            }
            self.scratch.push(Made {
                files: self.session.process_clips(
                    project,
                    &mut Default::default(),
                    &[(track, 0)],
                    reserved,
                    &Default::default(),
                )?,
                layout: None,
                originals: Vec::new(),
                used: Cell::new(false),
            });
            self.prepared.extend(peers);
        }
        let rendered = &self.session.tracks[track].clips[0];
        if rendered.props.warp.as_ref().is_none_or(|w| {
            w.live.is_some()
                || w.media != old.media
                || w.sha256 != old.sha256
                || w.right != old.right
        }) || rendered.media == old.media
            || (rendered.start, rendered.offset, rendered.frames)
                != (old.start, old.offset, old.frames)
        {
            return Err("the stretch could not be printed in place".into());
        }
        Ok(rendered)
    }
}

/// Writes the recording of `old` with what `new` plays of the take in its
/// place, and returns `old` playing that. It reaches as far as the take does.
pub(super) fn weave(
    session: Option<&mut Prints>,
    old: &Clip,
    new: &Clip,
    take: &TrackTake,
    project: &Path,
    reserved: &Reserved,
) -> Result<(Clip, Made)> {
    if new.start < old.start
        || new.start > end(old)
        || (new.start == end(old) && old.props.warp.is_some())
    {
        return Err("it began beside the clip".into());
    }
    if old
        .props
        .warp
        .as_ref()
        .is_some_and(|warp| warp.live.is_some())
    {
        let rendered = session
            .ok_or("missing stretch session")?
            .get(take.track, old, project, reserved)?;
        let (clip, mut made) = weave(None, rendered, new, take, project, reserved)?;
        // This recording uses output time. Other clips retain their source map.
        made.layout = None;
        return Ok((clip, made));
    }
    let root = project.parent().unwrap_or(Path::new(""));
    let (mut before, mut fresh) = (Sides::open(root, old)?, Sides::open(root, new)?);
    if before.0.rate != take.rate {
        return Err("the sample rates differ".into());
    }
    if new.start == end(old) {
        let full = |s: &Source| {
            old.offset.checked_add(old.frames) == Some(s.frames) && s.rate == take.rate
        };
        if !full(&before.0)
            || !before.1.as_ref().is_none_or(full)
            || before.wide() != fresh.wide()
            || old.props.channel.is_some()
            || old.props.lock.time
            || old.fades.is_some()
        {
            return Err("the last clip does not end at a matching recording boundary".into());
        }
        for (media, hash) in old.files() {
            if hash != Some(brotools_engine::file_sha256(&root.join(media))?.as_str()) {
                return Err("the recording changed before appending".into());
            }
        }
    }
    let split = new.right.is_some();
    let channels = if !split && (before.wide() || fresh.wide()) {
        2
    } else {
        1
    };
    let from = old.offset + (new.start - old.start);
    let own = from..from + new.frames;
    let length = before.0.frames.max(own.end);
    if length > record::riff_limit(channels) {
        return Err("both exceed one file".into());
    }
    let depth = widest(before.depth(), fresh.depth());
    let paths = std::iter::once(&take.path).chain(take.right.iter().filter(|_| split));
    let paths = paths.cloned().collect::<Vec<_>>();
    let temp = |path: &PathBuf| {
        let folder = path.parent().ok_or("no take directory")?;
        let ending = Container::of(path).unwrap_or_default().ending();
        Ok(tempfile::Builder::new()
            .prefix(".brotools-over-")
            .suffix(&format!(".{ending}"))
            .tempfile_in(folder)?)
    };
    let temps = paths.iter().map(temp).collect::<Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (path, temp) in paths.iter().zip(&temps) {
        let container = Container::of(path).unwrap_or_default();
        let file = temp.as_file();
        out.push(WavTake::within(
            container, file, channels, take.rate, depth,
        )?);
    }
    for _ in 0..new.offset {
        fresh.next()?;
    }
    for frame in 0..length {
        let mut x = before.next()?;
        if own.contains(&frame) {
            x = fresh.next()?;
        }
        match &mut out[..] {
            [left, right] => {
                left.write_sample(x[0])?;
                right.write_sample(x[1])?;
            }
            all => {
                for x in &x[..usize::from(channels)] {
                    all[0].write_sample(*x)?;
                }
            }
        }
    }
    for file in &mut out {
        file.finalize()?;
    }
    drop(out);
    // It begins when the old recording did.
    let time = brotools_engine::time_reference(&root.join(&old.media));
    let mut made = Made {
        layout: match (before.wide(), split || channels == 2) {
            (false, false) => Some(Layout::Mono),
            (true, true) => Some(Layout::Stereo),
            _ => None,
        },
        files: Vec::new(),
        used: Cell::new(false),
        originals: Vec::new(),
    };
    for (path, temp) in paths.iter().zip(temps) {
        if let Ok(Some(time)) = time {
            brotools_engine::stamp(temp.as_file(), time)?;
        }
        temp.as_file().sync_all()?;
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let ending = path.extension().unwrap_or_default().to_string_lossy();
        let name = path.with_file_name(format!("{stem} combined.{ending}"));
        let (path, file) = multitrack::settle(temp, &name, reserved);
        made.files.push(NewFile::made(path, file));
    }
    let mut names = made.files.iter().map(|f| f.to_path_buf());
    let whole = TrackTake {
        path: names.next().ok_or("no recording")?,
        right: names.next(),
        start: 0,
        lead: 0,
        span: u64::MAX,
        passes: None,
        ..take.clone()
    };
    let mut doc = whole.session(project)?;
    let file = doc.tracks.remove(0).clips.remove(0);
    let mut clip = Clip {
        media: file.media,
        sha256: file.sha256,
        right: file.right,
        frames: old.frames.max(end(new) - old.start),
        ..old.clone()
    };
    clip.props.channel = None;
    // It can only be stretched again from the new recording.
    clip.props.warp = None;
    // The take is heard as it was played, without the ramps that lay there.
    if let Some(fades) = &mut clip.fades {
        if own.start < fades.first + fades.fade_in {
            fades.fade_in = 0;
        }
        if own.end > fades.end - fades.fade_out {
            fades.fade_out = 0;
        }
        if fades.fade_in == 0 && fades.fade_out == 0 {
            clip.fades = None;
        }
    }
    Ok((clip, made))
}
/// Has the clips play the new files, and clears what else the takes cover.
/// Returns why it cannot be done, with the session as it was.
pub(super) fn put(
    doc: &mut Session,
    tracks: &BTreeSet<usize>,
    woven: &Woven,
    new: &[(usize, Vec<Clip>)],
) -> Result<()> {
    let mut next = doc.clone();
    let mut clips = Vec::new();
    for t in tracks {
        let (old, clip) = woven.get(t).ok_or("there is no clip")?;
        if new
            .iter()
            .any(|(row, takes)| row == t && takes.first().is_some_and(|c| c.start == end(old)))
            && append_target(doc, *t, end(old)) != Some(old)
        {
            return Err("the last clip changed before appending".into());
        }
        let place = next.tracks[*t].clips.iter().position(|c| c == old);
        next.tracks[*t]
            .clips
            .remove(place.ok_or("the clip is gone")?);
        let mut made = clip.as_ref().map_err(String::as_str)?.0.clone();
        // A punch into material recorded elsewhere has no single origin.
        if made.props.recorded_on != next.tracks[*t].props.recording_id {
            made.props.recorded_on = None;
        }
        clips.push((*t, made));
    }
    for (t, takes) in new.iter().filter(|(t, _)| tracks.contains(t)) {
        for take in takes {
            next.clear_range(&BTreeSet::from([*t]), take.start..end(take), false)?;
        }
    }
    for (t, clip) in clips {
        next.tracks[t].clips.push(clip);
    }
    *doc = next;
    Ok(())
}
