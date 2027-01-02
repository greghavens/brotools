//! Prints a plug-in into new files. Sources are only ever read, and the work
//! happens on a copy of the session away from the audio callback.
mod shift;
pub use shift::Shift;
mod time;
use super::*;
use automation::Curve;
use clips::Layers;
use plugins::{Insert, Plan, Rack, Spec};
use routing::TILE;
use std::{
    collections::BTreeSet,
    ops::Range,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
pub use time::{TimeFit, Treatment, TrimEdge};

/// Longest handle, in seconds.
pub const MAX_HANDLE: f64 = 60.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files {
    /// A new file for every clip.
    Individual,
    /// One unbroken clip per track, blank space included.
    Continuous,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    /// The plug-in starts afresh for every clip.
    ClipByClip,
    /// The plug-in hears the selection in one go.
    Selection,
    /// A selection-wide edit with no live insert.
    Offline(Command),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Reverse,
    RemoveDc,
    Invert,
    Duplicate,
    Time(TimeFit),
    Gain {
        tenths: i16,
    },
    Normalize {
        tenths: i16,
        rms: bool,
        linked: bool,
    },
}
/// Magnitudes before any mixer processing. RMS includes selected silence.
#[derive(Clone, Copy, Default, Debug)]
pub struct Levels {
    pub peak: f64,
    squares: f64,
    count: u64,
}
impl Levels {
    fn add(&mut self, sample: f32) {
        let x = f64::from(sample);
        self.peak = self.peak.max(x.abs());
        self.squares += x * x;
        self.count += 1;
    }
    pub fn rms(self) -> f64 {
        (self.squares / self.count.max(1) as f64).sqrt()
    }
    fn magnitude(self, rms: bool) -> f64 {
        if rms { self.rms() } else { self.peak }
    }
    pub fn measure(
        doc: &Session,
        project: &Path,
        pool: &mut MediaPool,
        target: &Target,
        progress: &Progress,
    ) -> Result<Self> {
        let job = Command::Duplicate.job();
        let doc = prepared(doc, target)?;
        super::render::whole(None, || {
            let mut work = Work::new(&job, &doc, project, pool, target)?;
            let lanes = work.lanes(&target.tracks)?;
            work.measure(
                &lanes,
                &Share {
                    progress,
                    from: 0.,
                    size: 1.,
                },
            )
        })
    }
}
impl Command {
    pub fn title(self) -> &'static str {
        match self {
            Self::Reverse => "Reverse",
            Self::Invert => "Invert",
            Self::Duplicate => "Duplicate",
            Self::Time(fit) => fit.title(),
            Self::Gain { .. } => "Gain",
            Self::Normalize { .. } => "Normalize",
            Self::RemoveDc => "DC Offset Removal",
        }
    }
    pub fn job(self) -> AudioSuite {
        AudioSuite {
            pass: Pass::Offline(self),
            files: Files::Continuous,
            ..AudioSuite::new("trim")
        }
    }
    fn apply(self, audio: &mut [Frame], linked: Option<Levels>) {
        match self {
            Self::Reverse => audio.reverse(),
            Self::Invert => audio
                .iter_mut()
                .for_each(|frame| *frame = frame.map(|x| -x)),
            Self::Time(_) => unreachable!("duration edits replace the audio buffer"),
            Self::Duplicate => {}
            Self::Gain { tenths } | Self::Normalize { tenths, .. } => {
                let target = 10f64.powf(f64::from(tenths) / 200.);
                let mut scales = [target; 2];
                if let Self::Normalize { rms, .. } = self {
                    for (channel, scale) in scales.iter_mut().enumerate() {
                        let levels = linked.unwrap_or_else(|| {
                            let mut levels = Levels::default();
                            for frame in audio.iter() {
                                levels.add(frame[channel]);
                            }
                            levels
                        });
                        let measured = levels.magnitude(rms);
                        *scale = if measured == 0. {
                            1.
                        } else {
                            target / measured
                        };
                    }
                }
                for frame in audio {
                    for (x, scale) in frame.iter_mut().zip(scales) {
                        *x = (f64::from(*x) * scale) as f32;
                    }
                }
            }
            Self::RemoveDc if !audio.is_empty() => {
                let mut means = [0f64; 2];
                for frame in audio.iter() {
                    for (sum, x) in means.iter_mut().zip(frame) {
                        *sum += f64::from(*x);
                    }
                }
                let bias = means.map(|sum| sum / audio.len() as f64);
                for frame in audio {
                    for (x, mean) in frame.iter_mut().zip(bias) {
                        *x = (f64::from(*x) - mean) as f32;
                    }
                }
            }
            Self::RemoveDc => {}
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handles {
    Frames(u64),
    /// Everything the clip refers to. Only for individual files, clip by clip.
    WholeFile,
}
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSuite {
    /// One of others has what plays it in `outside`, which for a render is made for a file.
    pub insert: Insert,
    pub files: Files,
    pub pass: Pass,
    pub handles: Handles,
    /// Two channels go through the plug-in together, not one after the other.
    pub multi: bool,
    pub reverse: bool,
}
/// What was selected.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub tracks: BTreeSet<usize>,
    pub range: Range<u64>,
    /// Only this clip of each track. Others that overlap it are left alone.
    pub clip: Option<usize>,
}
/// Shared with whoever waits for a render.
#[derive(Default)]
pub struct Progress {
    done: AtomicU32,
    watch: Arc<Watch>,
}
impl Progress {
    /// From nothing to one.
    pub fn done(&self) -> f32 {
        f32::from_bits(self.done.load(Relaxed))
    }
    pub fn cancel(&self) {
        self.watch.cancel();
    }
    pub fn cancelled(&self) -> bool {
        self.watch.go_on().is_err()
    }
    /// For plug-ins of others, which give up with it at once.
    pub fn watch(&self) -> &Arc<Watch> {
        &self.watch
    }
}
/// The part of a job that is running now.
struct Share<'a> {
    progress: &'a Progress,
    from: f32,
    size: f32,
}
impl Share<'_> {
    fn part(&self, index: usize, count: usize) -> Share<'_> {
        let size = self.size / count.max(1) as f32;
        Share {
            progress: self.progress,
            from: self.from + size * index as f32,
            size,
        }
    }
    fn at(&self, part: f32) -> Result<()> {
        if self.progress.cancelled() {
            return Err("Rendering was cancelled.".into());
        }
        let done = self.from + self.size * part;
        self.progress.done.store(done.to_bits(), Relaxed);
        Ok(())
    }
}

/// Whether a plug-in turns audio into audio by itself. Others need the notes
/// or beats of the session, or a sound file.
pub fn suits(spec: &Spec) -> bool {
    spec.role == plugins::Role::Audio && !spec.impulse && spec.id != "tuner"
}

/// Effects that ring on, which can also be printed backwards.
pub fn rings(spec: &Spec) -> bool {
    matches!(spec.family, "reverb" | "delay")
}

/// What goes through the plug-in together.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lane {
    /// One track as it is, in mono or stereo.
    Whole(usize),
    /// One channel of a track that holds a side of a stereo pair.
    Side(usize, usize),
    /// Two tracks as left and right.
    Pair([usize; 2]),
}
impl Lane {
    fn tracks(self) -> Vec<(usize, Option<usize>)> {
        match self {
            Self::Whole(t) => vec![(t, None)],
            Self::Side(t, side) => vec![(t, Some(side))],
            Self::Pair([l, r]) => vec![(l, Some(0)), (r, Some(1))],
        }
    }
}
/// The same stretch of every track in a lane.
#[derive(Clone)]
struct Piece {
    clips: Vec<Clip>,
    /// Where each clip is heard, as higher layers can hide the rest.
    audible: Vec<Vec<Range<u64>>>,
    start: u64,
    end: u64,
}
/// Room around the audio of a piece, in the timeline and in the new file.
#[derive(Clone, Copy, Default)]
struct Room {
    /// Blank time the clip grows into, for echoes to end in.
    grow: [u64; 2],
    /// Audio printed beyond the ends of the clip.
    hidden: [u64; 2],
}

struct Work<'a> {
    timing: shift::Analysis,
    measuring: Option<Levels>,
    linked: Option<Levels>,
    job: &'a AudioSuite,
    doc: &'a Session,
    project: &'a Path,
    pool: &'a mut MediaPool,
    range: Range<u64>,
    only: Option<usize>,
    /// How long the plug-in rings, in frames, unless that depends on the tempo.
    ring: u64,
    /// The tempo and the meter of the session, if it goes by them, and one to ask how
    /// long it rings where.
    map: Option<(Arc<plugins::Map>, std::cell::RefCell<Rack>)>,
    /// The most blank time that echoes could run on into.
    blank: std::cell::Cell<u64>,
}

impl AudioSuite {
    fn linked_shift(&self) -> Option<Shift> {
        match self.pass {
            Pass::Offline(Command::Time(TimeFit {
                treatment: Treatment::Shift(shift),
                ..
            })) if shift.linked => Some(shift),
            _ => None,
        }
    }
    pub fn new(plugin: &str) -> Self {
        Self {
            insert: Insert::fresh(plugin),
            files: Files::Individual,
            pass: Pass::ClipByClip,
            handles: Handles::Frames(0),
            multi: true,
            reverse: false,
        }
    }
    /// The chosen handles, where this combination of modes has any.
    pub fn handles(&self) -> Option<Handles> {
        match (self.files, self.pass, self.handles) {
            (Files::Individual, Pass::Selection, _) => None,
            (Files::Continuous, _, Handles::WholeFile) => Some(Handles::Frames(0)),
            (_, _, handles) => Some(handles),
        }
    }
    /// Frames for which one of others rings on, by all that it has said so far.
    fn told(&self, rate: u32) -> u64 {
        let tail = self.insert.outside.as_ref().map_or(0., |o| o.0.tail());
        (tail.clamp(0., plugins::MAX_TAIL) * f64::from(rate)).ceil() as u64
    }
    /// An error if it has said more than was known of it when its room was laid out, and
    /// there is more room.
    fn rung_out(&self, rate: u32, (ring, blank): (u64, u64)) -> Result<()> {
        match self.insert.outside.is_some() && self.told(rate) > ring && blank > ring {
            true => Err(super::render::Longer.into()),
            false => Ok(()),
        }
    }
    fn check(&self, rate: u32) -> Result<&'static Spec> {
        if let Pass::Offline(command) = self.pass
            && *self != command.job()
        {
            return Err(
                "Offline commands require one continuous selection without handles or effects"
                    .into(),
            );
        }
        let spec = self.insert.spec().ok_or("choose a plug-in")?;
        if !suits(spec) {
            return Err(format!("{} does not work in AudioSuite", spec.name).into());
        }
        let mut lone = self.insert.clone();
        lone.bypass = false;
        Plan::new(&[lone], "AudioSuite", rate, &mut 0)?;
        // Nobody knows what kind of effect one of others is.
        if self.reverse && !rings(spec) && self.insert.outside.is_none() {
            return Err(format!("{} cannot be printed in reverse", spec.name).into());
        }
        Ok(spec)
    }
    /// Whether these clips may be replaced. An edit lock is reported as one,
    /// so that the user can be asked.
    pub fn may_render(doc: &Session, target: &Target) -> Result<()> {
        prepared(doc, target).map(drop)
    }
    /// The tracks of a preview that are heard, behind all of its gain. Each
    /// side may have one of its own.
    pub fn outputs(preview: &Session) -> impl Iterator<Item = usize> {
        let tracks = preview.tracks.iter().enumerate();
        let heard = |t: &Track| t.routing.auxiliary && t.routing.output.is_none() && !t.mute;
        tracks.filter(move |(_, t)| heard(t)).map(|(n, _)| n)
    }
    /// Process the clips of these tracks inside the range and put the results
    /// in their place. Returns the edited session and the files made for it.
    pub fn render(
        &self,
        doc: &Session,
        project: &Path,
        pool: &mut MediaPool,
        target: &Target,
        progress: &Progress,
    ) -> Result<(Session, Vec<PathBuf>)> {
        if project.as_os_str().is_empty() {
            return Err("Save the session first. New files go beside it.".into());
        }
        let folder = parent(project).canonicalize()?;
        if let Pass::Offline(Command::Time(fit)) = self.pass {
            fit.check(doc, target)?;
        }
        let doc = prepared(doc, target)?;
        super::render::whole(None, || {
            self.render_into(&folder, &doc, project, pool, target, progress)
        })
    }
    /// Keep these prints together so a future overwrite can exchange
    /// every member at once without moving unrelated session files.
    pub fn render_set(
        &self,
        doc: &Session,
        project: &Path,
        pool: &mut MediaPool,
        target: &Target,
        progress: &Progress,
    ) -> Result<(Session, Vec<PathBuf>)> {
        if project.as_os_str().is_empty()
            || self.pass != Pass::ClipByClip
            || self.files != Files::Individual
        {
            return Err("Save first, then render individual clips".into());
        }
        let doc = prepared(doc, target)?;
        let folder = tempfile::Builder::new()
            .prefix("AudioSuite-")
            .tempdir_in(parent(project).canonicalize()?)?
            .keep();
        let result = super::render::whole(None, || {
            self.render_into(&folder, &doc, project, pool, target, progress)
        });
        if !result.as_ref().is_ok_and(|(_, files)| !files.is_empty()) {
            let _ = std::fs::remove_dir(&folder);
        }
        result
    }
    fn render_into(
        &self,
        folder: &Path,
        doc: &Session,
        project: &Path,
        pool: &mut MediaPool,
        target: &Target,
        progress: &Progress,
    ) -> Result<(Session, Vec<PathBuf>)> {
        let mut work = Work::new(self, doc, project, pool, target)?;
        let lanes = work.lanes(&target.tracks)?;
        let share = Share {
            progress,
            from: 0.,
            size: 1.,
        };
        let share = if lanes.len() > 1 && self.linked_shift().is_some() {
            work.measure(&lanes, &share.part(0, 2))?;
            share.part(1, 2)
        } else if matches!(
            self.pass,
            Pass::Offline(Command::Normalize { linked: true, .. })
        ) {
            let levels = work.measure(&lanes, &share.part(0, 2))?;
            work.linked = Some(levels);
            share.part(1, 2)
        } else {
            share
        };
        let mut next = doc.clone();
        let mut files = Vec::new();
        let done = (|| {
            for (n, lane) in lanes.iter().enumerate() {
                let share = share.part(n, lanes.len());
                work.lane(&mut next, *lane, folder, &mut files, &share)?;
            }
            share.at(1.)?;
            self.rung_out(doc.sample_rate, (work.ring, work.blank.get()))?;
            // Nothing is handed over that could not be opened again.
            next.audition(project, work.pool)?;
            doc.check_frozen(&next)?;
            share.at(1.)
        })();
        if let Err(e) = done {
            // Only files made just now, which nothing refers to.
            for file in &files {
                let _ = std::fs::remove_file(file);
            }
            return Err(e);
        }
        Ok((next, files))
    }
    /// A small session that plays what a render would work on, with the
    /// plug-in live on its last track. It holds the first lane only, and the
    /// first clip only unless the selection is taken as one. In reverse the
    /// sound is printed into the folder first, and the plug-in is bypassed. The
    /// tracks ahead of the last one are then the print, followed by as many
    /// silent ones with the sound as it was.
    pub fn preview(
        &self,
        doc: &Session,
        project: &Path,
        pool: &mut MediaPool,
        target: &Target,
        folder: &Path,
        progress: &Progress,
    ) -> Result<Session> {
        let made = self.preview_at(doc, project, pool, target, folder, progress);
        made.map(|m| m.0)
    }
    /// The same, with the frame of the session that it begins at. Its player needs that
    /// for plug-ins that follow the tempo, see `Player::follow_tempo_of`.
    pub fn preview_at(
        &self,
        doc: &Session,
        project: &Path,
        pool: &mut MediaPool,
        target: &Target,
        folder: &Path,
        progress: &Progress,
    ) -> Result<(Session, u64)> {
        super::render::whole(None, || {
            match self.pass {
                Pass::Offline(Command::Time(fit)) if fit.trim.is_none() => {
                    if !folder.is_dir() {
                        return Err("Choose a time preview folder".into());
                    }
                    fit.check(doc, target)?;
                }
                Pass::Offline(_) => return Err("Render this offline command to hear it".into()),
                _ => {}
            }
            self.preview_once(doc, project, pool, target, folder, progress)
        })
    }
    fn preview_once(
        &self,
        doc: &Session,
        project: &Path,
        pool: &mut MediaPool,
        target: &Target,
        folder: &Path,
        progress: &Progress,
    ) -> Result<(Session, u64)> {
        // Listening changes nothing, so no lock is in its way.
        let mut open = doc.clone();
        open.allow_locked(|doc| {
            *doc = prepared(doc, target)?;
            Ok(())
        })?;
        let doc = &open;
        let work = Work::new(self, doc, project, pool, target)?;
        let lane = *work.lanes(&target.tracks)?.first().ok_or(NOTHING)?;
        let mut pieces = work.pieces(lane)?;
        let mut span = target.range.clone();
        let mut bus = Track::auxiliary("AudioSuite".into());
        let mut behind = Vec::new();
        // In mono mode only the first channel is played.
        let first =
            !self.multi && lane.tracks()[0].1.is_none() && work.wide(&pieces[0].clips[0])?;
        if (self.files, self.pass) == (Files::Individual, Pass::ClipByClip) {
            let room = work.room(&pieces, 0);
            pieces.truncate(1);
            let piece = &mut pieces[0];
            span = piece.start - room.grow[0]..piece.end + room.grow[1];
            if !self.reverse {
                behind = after(&mut bus, &mut piece.clips, &span, room.grow != [0; 2]);
            }
        }
        let known = (work.ring, work.blank.get());
        // What goes in, in the session and from the start of the preview.
        let sides = lane.tracks();
        let input = |n: usize| pieces.iter().map(move |p| p.clips[n].clone());
        let part = |name: String, side: Option<usize>, clips: Vec<Clip>| {
            let mut t = lone(name);
            t.routing.output = Some("AudioSuite".into());
            t.balance = match side {
                Some(0) if matches!(lane, Lane::Pair(_)) => -1.,
                Some(1) if matches!(lane, Lane::Pair(_)) => 1.,
                _ if first => -1.,
                _ => 0.,
            };
            t.clips = clips;
            t.clips.iter_mut().for_each(|c| c.start -= span.start);
            t
        };
        let mut insert = self.insert.clone();
        let mut list = Vec::new();
        let time = match self.pass {
            Pass::Offline(Command::Time(fit)) => Some(fit),
            _ => None,
        };
        if self.reverse || time.is_some() {
            // Nothing else that lies in the same place goes in with it.
            let mut one = doc.clone();
            let key = self.insert.key.as_ref();
            for track in one
                .tracks
                .iter_mut()
                .filter(|t| !key.is_some_and(|k| t.answers_to(k)))
            {
                track.clips.clear();
            }
            for (n, &(track, _)) in sides.iter().enumerate() {
                one.tracks[track].clips = input(n).collect();
            }
            let mut tracks = sides.iter().map(|t| t.0).collect();
            if self.linked_shift().is_some() {
                tracks = doc.linked(target.tracks.iter().copied());
                for &t in &tracks {
                    one.tracks[t].clips = work.heard(t)?;
                }
            }
            let lone = Target {
                tracks,
                range: span.clone(),
                clip: None,
            };
            let made = self.render_into(folder, &one, project, pool, &lone, progress)?;
            self.rung_out(doc.sample_rate, known)?;
            for (n, &(track, side)) in sides.iter().enumerate() {
                let clips = made.0.tracks[track].clips.clone();
                list.push(part(format!("Print {}", n + 1), side, clips));
            }
            insert.bypass = true;
        }
        // The print has it in it already.
        let heard = !self.reverse || insert.outside.is_none();
        for (n, &(_, side)) in sides.iter().enumerate().filter(|_| time.is_none()) {
            let mut t = part(format!("Part {}", n + 1), side, input(n).collect());
            if self.reverse {
                t.gain = 0.;
            }
            list.push(t);
        }
        if let Some(name) = &self.insert.key
            && !self.reverse
        {
            let mut key = lone("Key".into());
            key.clips = heard_as_is(&doc.tracks[key_track(doc, name)?], &span)?;
            // It drives the detector and is not heard itself.
            let mut sink = Track::auxiliary("Key sink".into());
            sink.mute = true;
            key.routing.output = Some(sink.name.clone());
            insert.key = Some(key.name.clone());
            list.extend([key, sink]);
        } else {
            insert.key = None;
        }
        bus.inserts = heard.then_some(insert).into_iter().collect();
        list.extend(behind);
        // Whoever plays it finds the plug-in at the end.
        list.push(bus);
        let made = Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            bar_offset: 0,
            version: doc.version,
            locations: vec![],
            minimum_frames: Some(time.map_or(span.end - span.start, |fit| fit.frames)),
            sample_rate: doc.sample_rate,
            tracks: list,
        };
        Ok((made, span.start))
    }
}
const NOTHING: &str = "Select the audio clips to process first.";

/// The session with clips, clip groups and loops cut at the ends of the range,
/// once nothing in it is frozen or locked.
fn prepared(doc: &Session, target: &Target) -> Result<Session> {
    // It would change what nobody sees or hears.
    if let Some(&i) = target.tracks.iter().find(|&&i| doc.is_aside(i)) {
        let name = &doc.tracks[i].name;
        return Err(format!("the playlist {name} is not showing").into());
    }
    let hit =
        |(n, c): &(usize, &Clip)| target.clip.is_none_or(|o| o == *n) && c.overlaps(&target.range);
    for t in doc.linked(target.tracks.iter().copied()) {
        let track = &doc.tracks[t];
        for (_, clip) in track.clips.iter().enumerate().filter(hit) {
            track.thawed()?;
            clip.editable()?;
        }
    }
    let mut next = doc.clone();
    if target.clip.is_none() && !target.range.is_empty() {
        next.separate_range(&target.tracks, target.range.clone())?;
    }
    Ok(next)
}
/// Move the gain that a print leaves on its clip behind the plug-in. The result
/// holds the buses that takes besides the one with the plug-in.
fn after(bus: &mut Track, clips: &mut [Clip], span: &Range<u64>, printed: bool) -> Vec<Track> {
    let mut sides = Vec::new();
    for clip in clips {
        let mut points = Arc::default();
        if !printed {
            let from = i128::from(clip.start) - i128::from(span.start) - i128::from(clip.offset);
            points = shifted(&clip.props.line, from);
            clip.props.line = Default::default();
        }
        // The line of a bus does not go as high as that of a clip.
        let peak = points.iter().map(|p| p.gain).fold(1., f32::max);
        let lower = points.iter().map(|p| GainPoint {
            gain: p.gain / peak,
            ..*p
        });
        sides.push((clip.gain * peak, lower.collect::<Arc<[_]>>()));
        clip.gain = 1.;
    }
    if sides.iter().all(|s| *s == sides[0]) {
        let (gain, points) = sides.swap_remove(0);
        return louder(bus, gain, points);
    }
    let mut out = Vec::new();
    for (n, (gain, points)) in sides.into_iter().enumerate() {
        let mut side = Track::auxiliary(format!("Side {}", n + 1));
        side.balance = if n == 0 { -1. } else { 1. };
        if n == 0 {
            bus.routing.output = Some(side.name.clone());
        } else {
            bus.routing.sends.push(Send {
                mark: Default::default(),
                bus: side.name.clone(),
                gain: 1.,
                mute: false,
                pre_fader: false,
                pan: None,
                gain_points: Arc::default(),
                pan_points: Arc::default(),
                mute_points: Arc::default(),
                surround: None,
                still: None,
                suspended: Default::default(),
                trim_points: Default::default(),
                safe: false,
            });
        }
        let more = louder(&mut side, gain, points);
        out.push(side);
        out.extend(more);
    }
    out
}
/// Set the gain of a bus. What is more than one fader gives comes from others
/// behind it.
fn louder(bus: &mut Track, gain: f32, points: Arc<[GainPoint]>) -> Vec<Track> {
    bus.gain = gain.min(automation::MAX_GAIN);
    bus.gain_points = points;
    let mut out = Vec::<Track>::new();
    let mut left = gain / automation::MAX_GAIN;
    while left > 1. {
        let mut next = Track::auxiliary(format!("{} gain {}", bus.name, out.len() + 1));
        next.gain = left.min(automation::MAX_GAIN);
        let last = out.last_mut().unwrap_or(&mut *bus);
        last.routing.output = Some(next.name.clone());
        out.push(next);
        left /= automation::MAX_GAIN;
    }
    out
}

/// The tempo and the meter, if the plug-in goes by them.
fn tempo_of(doc: &Session, insert: &Insert) -> Result<Option<Arc<plugins::Map>>> {
    if !insert.follows_tempo() && !insert.is_told() {
        return Ok(None);
    }
    let map = super::midi::Score::compile(doc)?.tempo_map(doc);
    Ok(Some(Arc::new(map)))
}
/// A plain audio track.
fn lone(name: String) -> Track {
    let mut track = Track::auxiliary(name);
    track.routing.auxiliary = false;
    track
}
/// Clips of a range, counted from its start. Processing takes mutes away.
fn heard(track: &Track, range: &Range<u64>, only: Option<usize>) -> Result<Vec<Clip>> {
    let mut out = Vec::new();
    let clips = track.clips.iter().enumerate();
    let clips = clips.filter(|(_, c)| !c.holds_notes());
    for (_, clip) in clips.filter(|(n, _)| only.is_none_or(|o| o == *n)) {
        if let Some(mut part) = takes::portion(clip, range.clone())? {
            part.start -= range.start;
            part.muted = false;
            out.push(part);
        }
    }
    Ok(out)
}
fn key_track(doc: &Session, name: &str) -> Result<usize> {
    let mut found = doc
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.answers_to(name));
    match (found.next(), found.next()) {
        (Some((_, t)), _) if t.routing.auxiliary || t.midi.is_some() => {
            Err(format!("The key input has to be an audio track, and {name} is not one.").into())
        }
        (Some((i, _)), None) => Ok(i),
        _ => Err(format!("The key input needs exactly one track named {name}.").into()),
    }
}

impl<'a> Work<'a> {
    fn new(
        job: &'a AudioSuite,
        doc: &'a Session,
        project: &'a Path,
        pool: &'a mut MediaPool,
        target: &Target,
    ) -> Result<Self> {
        let range = target.range.clone();
        if range.is_empty() {
            return Err(NOTHING.into());
        }
        let spec = job.check(doc.sample_rate)?;
        if let Some(name) = &job.insert.key {
            key_track(doc, name)?;
        }
        // Also loads every recording and checks the clips.
        doc.audition(project, pool)?;
        let mut insert = job.insert.clone();
        insert.bypass = false;
        let map = tempo_of(doc, &insert)?.map(|map| {
            let mut rack = Rack::default();
            if insert.outside.is_none() {
                (rack, _) = Rack::build(&[insert], doc.sample_rate, &mut 0, 0);
                rack.attach_tempo(&map);
            }
            (map, std::cell::RefCell::new(rack))
        });
        let mut ring = 0;
        if job.insert.outside.is_some() {
            ring = job.told(doc.sample_rate);
        }
        if rings(spec) && map.is_none() {
            let mut lone = job.insert.clone();
            lone.bypass = false;
            let (rack, _) = Rack::build(&[lone], doc.sample_rate, &mut 0, 0);
            ring = (rack.tail() * f64::from(doc.sample_rate)).ceil() as u64;
        }
        Ok(Self {
            timing: Default::default(),
            measuring: None,
            linked: None,
            job,
            doc,
            project,
            pool,
            range,
            only: target.clip,
            ring,
            map,
            blank: Default::default(),
        })
    }
    /// How long it rings on, in frames, behind input that ends at this frame of the
    /// session, or begins there if it goes in backwards.
    fn rings_at(&self, edge: i128) -> u64 {
        let Some((_, rack)) = self
            .map
            .as_ref()
            .filter(|_| self.job.insert.spec().is_some_and(rings))
        else {
            return self.ring;
        };
        let (hz, edge) = (self.doc.sample_rate, edge as i64);
        // The first place behind what goes in.
        let (next, step) = match self.job.reverse {
            true => (edge - 1, -1),
            false => (edge, 1),
        };
        let seconds = rack.borrow_mut().rings_from(next, step, hz);
        (seconds * f64::from(hz)).ceil() as u64
    }
    fn heard(&self, track: usize) -> Result<Vec<Clip>> {
        heard(&self.doc.tracks[track], &self.range, self.only)
    }
    fn wide(&self, clip: &Clip) -> Result<bool> {
        self.pool.wide(self.project, self.doc.sample_rate, clip)
    }
    fn lanes(&self, tracks: &BTreeSet<usize>) -> Result<Vec<Lane>> {
        let mut left = Vec::new();
        for t in self.doc.linked(tracks.iter().copied()) {
            if !self.heard(t)?.is_empty() {
                left.push(t);
            }
        }
        if left.is_empty() {
            return Err(NOTHING.into());
        }
        let spans = |t: usize| -> Result<Vec<_>> {
            let clips = self.heard(t)?;
            Ok(clips.iter().map(|c| (c.start, c.frames)).collect())
        };
        let mut lanes = Vec::new();
        while !left.is_empty() {
            let t = left.remove(0);
            let take = self.doc.tracks[t].take.filter(|v| v.side != 0);
            let own = match take {
                Some(take) => Lane::Side(t, usize::from(take.side) - 1),
                None => Lane::Whole(t),
            };
            if !self.job.multi {
                lanes.push(own);
                continue;
            }
            // The other side, or else the next mono track.
            let at = match take {
                Some(take) => {
                    let side = 3 - take.side;
                    let other = Some(Take { side, ..take });
                    left.iter().position(|&o| self.doc.tracks[o].take == other)
                }
                None if self.mono(t)? => match left.first() {
                    Some(&o) if self.mono(o)? => Some(0),
                    _ => None,
                },
                None => None,
            };
            let Some(at) = at else {
                lanes.push(own);
                continue;
            };
            if spans(t)? != spans(left[at])? {
                lanes.push(own);
                continue;
            }
            let other = left.remove(at);
            lanes.push(Lane::Pair(match take {
                Some(take) if take.side == 2 => [other, t],
                _ => [t, other],
            }));
        }
        Ok(lanes)
    }
    /// A mono track that is not a side of another one.
    fn mono(&self, t: usize) -> Result<bool> {
        let track = &self.doc.tracks[t];
        if track.take.is_some_and(|v| v.side != 0) {
            return Ok(false);
        }
        for clip in self.heard(t)? {
            if self.wide(&clip)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn pieces(&self, lane: Lane) -> Result<Vec<Piece>> {
        let mut out = Vec::<Piece>::new();
        for (n, (t, _)) in lane.tracks().into_iter().enumerate() {
            let mut clips = self.heard(t)?;
            for clip in &mut clips {
                clip.start += self.range.start;
            }
            let layers = Layers::new(&clips);
            let heard = (0..clips.len()).map(|i| layers.audible(i));
            let heard = heard.collect::<Vec<_>>();
            if n == 0 {
                let piece = |(c, heard): (Clip, _)| Piece {
                    start: c.start,
                    end: c.start + c.frames,
                    clips: vec![c],
                    audible: vec![heard],
                };
                out = clips.into_iter().zip(heard).map(piece).collect();
            } else {
                for (piece, (clip, heard)) in out.iter_mut().zip(clips.into_iter().zip(heard)) {
                    piece.clips.push(clip);
                    piece.audible.push(heard);
                }
            }
        }
        out.sort_by_key(|p| p.start);
        Ok(out)
    }
    /// The files that one long sound is cut into. Every moment of it goes to a
    /// single one.
    fn slices(&self, pieces: &[Piece]) -> Vec<Piece> {
        let mut end = 0;
        let mut kept = Vec::new();
        for piece in pieces {
            let mut piece = piece.clone();
            piece.start = piece.start.max(end);
            if piece.start < piece.end {
                end = piece.end;
                kept.push(piece);
            }
        }
        kept
    }
    /// Frames of the recordings ahead of a piece and behind it.
    fn spare(&self, piece: &Piece) -> [u64; 2] {
        let mut most = [0; 2];
        for clip in &piece.clips {
            let hz = self.doc.sample_rate;
            let length = self.pool.length(self.project, hz, clip).unwrap_or(0);
            most[0] = most[0].max(clip.offset);
            most[1] = most[1].max(length.saturating_sub(clip.offset + clip.frames));
        }
        most
    }
    fn hidden(&self, piece: &Piece) -> [u64; 2] {
        match self.job.handles() {
            None => [0; 2],
            Some(Handles::WholeFile) => self.spare(piece),
            Some(Handles::Frames(n)) => {
                let most = (f64::from(self.doc.sample_rate) * MAX_HANDLE) as u64;
                self.spare(piece).map(|spare| spare.min(n).min(most))
            }
        }
    }
    fn room(&self, pieces: &[Piece], index: usize) -> Room {
        let piece = &pieces[index];
        let mut room = Room {
            hidden: self.hidden(piece),
            ..Room::default()
        };
        let ring = self.rings_at(match self.job.reverse {
            true => piece.start.into(),
            false => piece.end.into(),
        });
        // Echoes run on into blank time, and backwards when reversed.
        if self.job.reverse {
            let ends = pieces.iter().map(|p| p.end).filter(|e| *e <= piece.start);
            let blank = piece.start - ends.max().unwrap_or(self.range.start);
            let covered = pieces.iter().enumerate();
            let mut covered = covered.filter(|(n, p)| *n != index && p.start < piece.start);
            if !covered.any(|(_, p)| p.end > piece.start) {
                self.blank.set(blank.max(self.blank.get()));
                room.grow[0] = blank.min(ring);
            }
        } else {
            let starts = pieces.iter().map(|p| p.start).filter(|s| *s >= piece.end);
            let blank = starts.min().unwrap_or(self.range.end) - piece.end;
            let covered = pieces.iter().enumerate();
            let mut covered = covered.filter(|(n, p)| *n != index && p.end > piece.end);
            if !covered.any(|(_, p)| p.start < piece.end) {
                self.blank.set(blank.max(self.blank.get()));
                room.grow[1] = blank.min(ring);
            }
        }
        for n in 0..2 {
            if room.grow[n] > 0 {
                room.hidden[n] = 0;
            }
        }
        room
    }
    fn measure(&mut self, lanes: &[Lane], share: &Share<'_>) -> Result<Levels> {
        self.measuring = Some(Levels::default());
        for (n, lane) in lanes.iter().enumerate() {
            let pieces = self.pieces(*lane)?;
            self.together(
                *lane,
                &pieces,
                Path::new(""),
                &mut Vec::new(),
                &share.part(n, lanes.len()),
            )?;
        }
        share.at(1.)?;
        self.measuring
            .take()
            .ok_or_else(|| "Missing measurement".into())
    }
    fn lane(
        &mut self,
        next: &mut Session,
        lane: Lane,
        folder: &Path,
        files: &mut Vec<PathBuf>,
        share: &Share<'_>,
    ) -> Result<()> {
        let pieces = self.pieces(lane)?;
        let mut made = vec![Vec::new(); lane.tracks().len()];
        if (self.job.files, self.job.pass) == (Files::Individual, Pass::ClipByClip) {
            for (n, piece) in pieces.iter().enumerate() {
                let share = share.part(n, pieces.len());
                let room = self.room(&pieces, n);
                let clips = self.apart(lane, piece, room, folder, files, &share)?;
                for (made, clip) in made.iter_mut().zip(clips) {
                    made.push(clip);
                }
            }
        } else {
            let clips = self.together(lane, &pieces, folder, files, share)?;
            for (made, clips) in made.iter_mut().zip(clips) {
                made.extend(clips);
            }
        }
        for ((t, _), mut made) in lane.tracks().into_iter().zip(made) {
            if let Pass::Offline(Command::Time(TimeFit { trim: Some(_), .. })) = self.job.pass {
                let old = self
                    .only
                    .and_then(|n| self.doc.tracks[t].clips.get(n))
                    .ok_or("Missing trim source")?;
                for clip in &mut made {
                    clip.muted = old.muted;
                }
            }
            let mut clips = Vec::new();
            for (n, clip) in self.doc.tracks[t].clips.iter().enumerate() {
                if self.only.is_some_and(|o| o != n) {
                    clips.push(clip.clone());
                    continue;
                }
                clips.extend(takes::portion(clip, 0..self.range.start)?);
                clips.extend(takes::portion(clip, self.range.end..u64::MAX)?);
            }
            clips.extend(made);
            clips.sort_by_key(|c| c.start);
            next.tracks[t].clips = clips;
        }
        Ok(())
    }
    /// One clip on its own. Its gain, gain line and fades stay on the new clip.
    fn apart(
        &mut self,
        lane: Lane,
        piece: &Piece,
        mut room: Room,
        folder: &Path,
        files: &mut Vec<PathBuf>,
        share: &Share<'_>,
    ) -> Result<Vec<Clip>> {
        let grows = room.grow != [0; 2];
        // A fade-out would silence echoes that follow it, so it goes in first,
        // and so does a gain line, which can end in silence too.
        // Other fades need the file to reach as far as their ramps do.
        if !grows {
            for clip in &piece.clips {
                let stop = clip.offset + clip.frames;
                if let Some(f) = clip.fades {
                    let [rising, falling] = ramps(clip, f);
                    let mut reach = clip.offset..stop;
                    if rising {
                        reach.start = reach.start.min(f.first);
                        reach.end = reach.end.max(f.first + f.fade_in);
                    }
                    if falling {
                        reach.start = reach.start.min(f.end - f.fade_out);
                        reach.end = reach.end.max(f.end);
                    }
                    room.hidden[0] = room.hidden[0].max(clip.offset - reach.start);
                    room.hidden[1] = room.hidden[1].max(reach.end - stop);
                }
            }
        }
        let front = room.grow[0] + room.hidden[0];
        let frames = piece.end - piece.start;
        let total = front + frames + room.grow[1] + room.hidden[1];
        let mut inputs = Vec::new();
        for clip in &piece.clips {
            let mut source = self.reach(clip, room.hidden);
            source.start = front - (clip.offset - source.offset);
            source.gain = 1.;
            if !grows {
                source.fades = None;
                source.props.line = Default::default();
            }
            inputs.push(vec![source]);
        }
        let wide = self.wide(&piece.clips[0])?;
        // Handles can start ahead of the session, where no key plays.
        let origin = i128::from(piece.start) - i128::from(front);
        let sound = self.sound(lane, inputs, wide, total, origin, share)?;
        let mut out = Vec::new();
        let sides = lane.tracks();
        for (n, clip) in piece.clips.iter().enumerate() {
            let side = sides[n].1;
            let file = self.write(clip, &sound, side, wide, folder, files)?;
            let mut new = clip.clone();
            new.start = piece.start - room.grow[0];
            new.frames = room.grow[0] + frames + room.grow[1];
            new.offset = room.hidden[0];
            new.fades = match clip.fades {
                Some(f) if !grows => moved(clip, f, room.hidden),
                _ => None,
            };
            if grows {
                new.props.line = Default::default();
            }
            rebase(&mut new, clip)?;
            attach(&mut new, file, self.project, sound.len(), false)?;
            out.push(new);
        }
        Ok(out)
    }
    /// A clip with more of its recording at both ends, as far as there is any.
    fn reach(&self, clip: &Clip, more: [u64; 2]) -> Clip {
        let mut out = clip.clone();
        let hz = self.doc.sample_rate;
        let length = self.pool.length(self.project, hz, clip).unwrap_or(0);
        let stop = clip.offset + clip.frames;
        out.offset = clip.offset - more[0].min(clip.offset);
        let end = stop + more[1].min(length.saturating_sub(stop));
        out.frames = end - out.offset;
        out
    }
    /// The selection as one sound, with gain and fades in it.
    fn together(
        &mut self,
        lane: Lane,
        pieces: &[Piece],
        folder: &Path,
        files: &mut Vec<PathBuf>,
        share: &Share<'_>,
    ) -> Result<Vec<Vec<Clip>>> {
        let range = self.range.clone();
        let mut hidden = [0; 2];
        for piece in pieces {
            let own = self.hidden(piece);
            if piece.start == range.start {
                hidden[0] = hidden[0].max(own[0]);
            }
            if piece.end == range.end {
                hidden[1] = hidden[1].max(own[1]);
            }
        }
        let total = hidden[0] + (range.end - range.start) + hidden[1];
        let origin = i128::from(range.start) - i128::from(hidden[0]);
        let mut wide = false;
        for piece in pieces {
            wide |= self.wide(&piece.clips[0])?;
        }
        let sides = lane.tracks();
        // Every piece in the place it has in the new file. Taken together, the
        // layers sort themselves out. Alone, a clip leaves out what is hidden.
        let alone = self.job.pass == Pass::ClipByClip;
        let mut inputs = Vec::new();
        for piece in pieces {
            let all = piece.start..piece.end;
            let mut lists = Vec::new();
            for (clip, audible) in piece.clips.iter().zip(&piece.audible) {
                let whole = std::slice::from_ref(&all);
                let parts = if alone { audible } else { whole };
                let mut list = Vec::new();
                for part in parts {
                    let edge = [
                        if part.start == range.start {
                            hidden[0]
                        } else {
                            0
                        },
                        if part.end == range.end { hidden[1] } else { 0 },
                    ];
                    let clip = takes::portion(clip, part.clone())?.ok_or(NOTHING)?;
                    let mut source = self.reach(&clip, edge);
                    let lead = clip.offset - source.offset;
                    source.start = hidden[0] + (part.start - range.start) - lead;
                    list.push(source);
                }
                lists.push(list);
            }
            inputs.push(lists);
        }
        let sound = if !alone {
            let mut lists = vec![Vec::new(); sides.len()];
            for piece in inputs {
                for (list, clips) in lists.iter_mut().zip(piece) {
                    list.extend(clips);
                }
            }
            self.sound(lane, lists, wide, total, origin, share)?
        } else {
            let mut sum = silence(total)?;
            for (n, mut lists) in inputs.into_iter().enumerate() {
                let share = share.part(n, pieces.len());
                let all = || lists.iter().flatten();
                // Hidden from its start to its end.
                let Some(start) = all().map(|c| c.start).min() else {
                    continue;
                };
                let end = all().map(|c| c.start + c.frames).max().unwrap_or(start);
                let blank = if self.job.reverse {
                    start
                } else {
                    total.saturating_sub(end)
                };
                self.blank.set(blank.max(self.blank.get()));
                let (from, to) = if self.job.reverse {
                    let ring = self.rings_at(origin + i128::from(start));
                    (start.saturating_sub(ring), end)
                } else {
                    let ring = self.rings_at(origin + i128::from(end));
                    (start, end.saturating_add(ring).min(total))
                };
                let every = lists.iter_mut().flatten();
                every.for_each(|clip| clip.start -= from);
                let origin = origin + i128::from(from);
                let part = self.sound(lane, lists, wide, to - from, origin, &share)?;
                for (sum, x) in sum[from as usize..to as usize].iter_mut().zip(part) {
                    sum[0] += x[0];
                    sum[1] += x[1];
                }
            }
            sum
        };
        if let Some(levels) = &mut self.measuring {
            let stereo = matches!(lane, Lane::Pair(_)) || matches!(lane, Lane::Whole(_)) && wide;
            if let Some(shift) = self.job.linked_shift() {
                self.timing.include(
                    &sound,
                    stereo,
                    shift,
                    self.doc.sample_rate,
                    share.progress.watch(),
                )?;
                return Ok(vec![]);
            }
            for frame in sound {
                levels.add(frame[0]);
                if stereo {
                    levels.add(frame[1]);
                }
            }
            return Ok(vec![]);
        }
        let slices = self.slices(pieces);
        let mut out = Vec::new();
        for (n, (_, side)) in sides.into_iter().enumerate() {
            let mut made = Vec::new();
            if self.job.files == Files::Continuous {
                let clip = &pieces[0].clips[n];
                let file = self.write(clip, &sound, side, wide, folder, files)?;
                let mut new = plain(clip);
                new.start = range.start;
                new.offset = hidden[0];
                new.frames = range.end - range.start;
                if pieces.len() == 1 {
                    rebase(&mut new, clip)?;
                } else {
                    // Names and sync points belong to one clip each.
                    new.props = Box::new(ClipProps {
                        layer: clip.props.layer,
                        color: clip.props.color,
                        lock: clip.props.lock,
                        ..Default::default()
                    });
                    new.props.groups = shared(&new, pieces, n)?;
                }
                if let Pass::Offline(Command::Time(fit)) = self.job.pass {
                    if pieces.len() == 1 {
                        fit.place(&mut new, clip, range.end - range.start);
                    } else {
                        new.frames = fit.frames;
                    }
                }
                attach(
                    &mut new,
                    file,
                    self.project,
                    sound.len(),
                    self.job.pass == Pass::Offline(Command::Reverse),
                )?;
                made.push(new);
            } else {
                for (index, piece) in slices.iter().enumerate() {
                    let grow = self.room(&slices, index).grow;
                    let (start, end) = (piece.start - grow[0], piece.end + grow[1]);
                    let part = (start - range.start) as usize..(end - range.start) as usize;
                    let clip = &piece.clips[n];
                    let file = self.write(clip, &sound[part], side, wide, folder, files)?;
                    let mut new = plain(clip);
                    new.start = start;
                    new.offset = 0;
                    new.frames = end - start;
                    rebase(&mut new, clip)?;
                    let len = new.frames as usize;
                    attach(&mut new, file, self.project, len, false)?;
                    made.push(new);
                }
            }
            out.push(made);
        }
        Ok(out)
    }
    /// Play these clips from frame zero and send them through the plug-in. The
    /// origin is where that frame lies in the session, for the key input.
    fn sound(
        &mut self,
        lane: Lane,
        inputs: Vec<Vec<Clip>>,
        wide: bool,
        total: u64,
        origin: i128,
        share: &Share<'_>,
    ) -> Result<Vec<Frame>> {
        let mut audio = Vec::new();
        for (n, clips) in inputs.into_iter().enumerate() {
            let own = self.gather(clips, total, share)?;
            match (lane, n) {
                (Lane::Side(_, side), _) => {
                    audio = own;
                    audio.iter_mut().for_each(|x| *x = [x[side]; 2]);
                }
                (Lane::Pair(_), 1) => {
                    for (x, right) in audio.iter_mut().zip(own) {
                        x[1] = right[1];
                    }
                }
                _ => audio = own,
            }
        }
        if let Pass::Offline(command) = self.job.pass {
            if self.measuring.is_none() {
                if let Command::Time(fit) = command {
                    audio = fit.process(
                        audio,
                        self.doc.sample_rate,
                        share.progress,
                        &mut self.timing,
                    )?;
                } else {
                    command.apply(&mut audio, self.linked);
                }
            }
            share.at(1.)?;
            return Ok(audio);
        }
        let mut key = None;
        if let Some(name) = &self.job.insert.key {
            let track = &self.doc.tracks[key_track(self.doc, name)?];
            let first = u64::try_from(origin.max(0))?;
            let last = u64::try_from((origin + i128::from(total)).max(0))?;
            let mut clips = heard_as_is(track, &(first..last))?;
            for clip in &mut clips {
                clip.start += u64::try_from(i128::from(first) - origin)?;
            }
            key = Some(self.gather(clips, total, share)?);
        }
        if self.job.reverse {
            audio.reverse();
            if let Some(key) = &mut key {
                key.reverse();
            }
        }
        let stereo = matches!(lane, Lane::Whole(_)) && wide;
        // Each sample keeps its place in the session, also backwards.
        let from = match self.job.reverse {
            true => (origin + i128::from(total) - 1, -1),
            false => (origin, 1),
        };
        let from = (i64::try_from(from.0)?, from.1);
        if stereo && !self.job.multi {
            let mut right = audio.clone();
            right.iter_mut().for_each(|x| x[0] = x[1]);
            audio.iter_mut().for_each(|x| x[1] = x[0]);
            self.process(&mut audio, key.as_deref(), from, &share.part(0, 2))?;
            self.process(&mut right, key.as_deref(), from, &share.part(1, 2))?;
            for (x, right) in audio.iter_mut().zip(right) {
                x[1] = right[0];
            }
        } else {
            self.process(&mut audio, key.as_deref(), from, share)?;
        }
        if self.job.reverse {
            audio.reverse();
        }
        Ok(audio)
    }
    /// What these clips play, with their gain and fades.
    fn gather(&mut self, clips: Vec<Clip>, total: u64, share: &Share<'_>) -> Result<Vec<Frame>> {
        let mut out = silence(total)?;
        let mut track = lone("AudioSuite".into());
        track.clips = clips;
        let doc = Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            bar_offset: 0,
            version: self.doc.version,
            locations: vec![],
            minimum_frames: Some(total),
            sample_rate: self.doc.sample_rate,
            tracks: vec![track],
        };
        let player = doc.audition(self.project, self.pool)?;
        player.blocks_in(0..total, |at, frames| {
            share.at(0.)?;
            out[at as usize..at as usize + frames.len()].copy_from_slice(frames);
            Ok(())
        })?;
        Ok(out)
    }
    /// `from` is the place of its first sample in the session and the step to the next,
    /// for what follows the tempo.
    fn process(
        &self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        (from, step): (i64, i64),
        share: &Share<'_>,
    ) -> Result<()> {
        let mut insert = self.job.insert.clone();
        insert.bypass = false;
        let rate = self.doc.sample_rate;
        let late = Plan::new(std::slice::from_ref(&insert), "AudioSuite", rate, &mut 0)?.latency;
        // One of others is opened again for each pass, and begins as it was captured.
        let (mut rack, _) = Rack::build(&[insert], rate, &mut 0, 0);
        if let Some((map, _)) = &self.map {
            rack.attach_tempo(map);
        }
        rack.reset(0);
        let mut tile = [[0.; 2]; TILE];
        let mut keys = [[[0.; 2]; TILE]];
        let last = audio.len() + late;
        let mut at = 0;
        while at < last {
            if at.is_multiple_of(TILE * 256) {
                share.at(at as f32 / last as f32)?;
            }
            let count = (last - at).min(TILE);
            for n in 0..count {
                tile[n] = audio.get(at + n).copied().unwrap_or_default();
                keys[0][n] = key.and_then(|k| k.get(at + n)).copied().unwrap_or_default();
            }
            rack.place((at..at + count).map(|n| from + n as i64 * step));
            rack.run(&mut tile[..count], &keys, &[], (at as u64, None));
            // The output trails what was read, so nothing is overwritten early.
            for (n, x) in tile[..count].iter().enumerate() {
                if let Some(to) = (at + n).checked_sub(late) {
                    audio[to] = *x;
                }
            }
            at += count;
            if let Some(why) = rack.failed() {
                return Err(why.into());
            }
        }
        Ok(())
    }
    /// Under the first free name after the clip and the plug-in.
    fn write(
        &self,
        clip: &Clip,
        sound: &[Frame],
        side: Option<usize>,
        wide: bool,
        folder: &Path,
        files: &mut Vec<PathBuf>,
    ) -> Result<PathBuf> {
        let stereo = side.is_none() && wide;
        let channels: u16 = if stereo { 2 } else { 1 };
        if sound.len() as u64 > (u64::from(u32::MAX) - 128) / (4 * u64::from(channels)) {
            return Err("The selection is too long for one WAV file.".into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(folder)
            .map_err(|e| format!("Unable to create a new audio file beside the session: {e}"))?;
        let mut writer = hound::WavWriter::new(
            BufWriter::new(temp.as_file_mut()),
            hound::WavSpec {
                channels,
                sample_rate: self.doc.sample_rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        let from = side.unwrap_or(0);
        for frame in sound {
            for x in &frame[from..from + usize::from(channels)] {
                if !x.is_finite() {
                    return Err("The result is too loud to write.".into());
                }
                writer.write_sample(*x)?;
            }
        }
        writer.finalize()?;
        temp.as_file().sync_all()?;
        let insert = &self.job.insert;
        let spec = insert.spec().ok_or("choose a plug-in")?;
        let name = match self.job.pass {
            Pass::Offline(command) => command.title(),
            _ => insert.foreign.as_ref().map_or(spec.name, |f| &f.name),
        };
        let code = name.chars().take(60).filter(|c| c.is_alphanumeric());
        let code = code.collect::<String>();
        let stem = clip.stem_of(&clip.media);
        let stem = stem.chars().take(100).collect::<String>();
        for n in 1..=MAX_FILES {
            let path = folder.join(format!("{stem}-{code}_{n:02}.wav"));
            match temp.persist_noclobber(&path) {
                Ok(_) => {
                    files.push(path.clone());
                    return Ok(path);
                }
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
                Err(e) => return Err(e.error.into()),
            }
        }
        Err("There is no free file name beside the session.".into())
    }
}
const MAX_FILES: u32 = 100_000;

fn silence(total: u64) -> Result<Vec<Frame>> {
    let total = usize::try_from(total)?;
    let mut out = Vec::new();
    out.try_reserve_exact(total)
        .map_err(|_| "The selection is too long for the memory of this computer.")?;
    out.resize(total, [0.; 2]);
    Ok(out)
}
/// As `heard`, but muted clips stay silent, since a key is only listened to.
fn heard_as_is(track: &Track, range: &Range<u64>) -> Result<Vec<Clip>> {
    let mut clips = Vec::new();
    for clip in track.clips.iter().filter(|c| !c.muted) {
        if let Some(mut part) = takes::portion(clip, range.clone())? {
            part.start -= range.start;
            clips.push(part);
        }
    }
    Ok(clips)
}
/// Whether the fades of a clip are still moving inside it.
fn ramps(clip: &Clip, f: Fades) -> [bool; 2] {
    let stop = clip.offset + clip.frames;
    [
        f.fade_in > 0 && clip.offset < f.first + f.fade_in,
        f.fade_out > 0 && stop > f.end - f.fade_out,
    ]
}
/// The same fades in a file that starts `hidden` frames ahead of the clip.
fn moved(clip: &Clip, f: Fades, hidden: [u64; 2]) -> Option<Fades> {
    let [rising, falling] = ramps(clip, f);
    if !rising && !falling {
        return None;
    }
    let base = |frame: u64| (frame + hidden[0]).saturating_sub(clip.offset);
    Some(Fades {
        first: if rising { base(f.first) } else { 0 },
        fade_in: if rising { f.fade_in } else { 0 },
        end: if falling {
            base(f.end)
        } else {
            hidden[0] + clip.frames + hidden[1]
        },
        fade_out: if falling { f.fade_out } else { 0 },
        ..f
    })
}
/// A clip whose gain, gain line and fades are in the audio already.
fn plain(clip: &Clip) -> Clip {
    let mut out = clip.clone();
    (out.gain, out.fades) = (1., None);
    out.props.line = Default::default();
    out
}
/// What a clip keeps by frames of its recording, on the clock of the new one.
fn rebase(new: &mut Clip, old: &Clip) -> Result<()> {
    let zero = |c: &Clip| i128::from(c.start) - i128::from(c.offset);
    let by = zero(old) - zero(new);
    let place = |at: &mut i64| -> Result<()> {
        *at = i64::try_from(i128::from(*at) + by).map_err(|_| "clip group exceeds the timeline")?;
        Ok(())
    };
    let props = &mut new.props;
    props.line = shifted(&props.line, by);
    if let Some(old) = &mut props.bypassed {
        old.line = shifted(&old.line, by);
    }
    let sync = props.sync.map(|at| u64::try_from(i128::from(at) + by).ok());
    props.sync = sync.flatten();
    props.events = props
        .events
        .iter()
        .filter_map(|&at| u64::try_from(i128::from(at) + by).ok())
        .collect();
    for group in props.groups.iter_mut().chain(&mut props.ungrouped) {
        place(&mut group.start)?;
        if let Some(from) = &mut group.cut_from {
            place(&mut from.start)?;
        }
    }
    Ok(())
}
/// The groups that all of these pieces are in and that reach over the clip made
/// from them, the outermost first.
fn shared(new: &Clip, pieces: &[Piece], side: usize) -> Result<Vec<ClipGroup>> {
    let mut common: Option<Vec<ClipGroup>> = None;
    for piece in pieces {
        let old = &piece.clips[side];
        let mut one = new.clone();
        one.props.groups.clone_from(&old.props.groups);
        rebase(&mut one, old)?;
        let mut groups = one.props.groups;
        if let Some(common) = &common {
            let same = groups.iter().zip(common).take_while(|(a, b)| a == b);
            groups.truncate(same.count());
        }
        common = Some(groups);
    }
    let mut groups = common.unwrap_or_default();
    let first = i128::from(new.offset);
    let covers = |g: &&ClipGroup| {
        let start = i128::from(g.start);
        start <= first && first + i128::from(new.frames) <= start + i128::from(g.frames)
    };
    groups.truncate(groups.iter().take_while(covers).count());
    Ok(groups)
}
/// The same line on a clock that starts this many frames earlier.
fn shifted(line: &[GainPoint], by: i128) -> Arc<[GainPoint]> {
    let first = u64::try_from(-by).unwrap_or(0);
    let gone = line.partition_point(|p| p.frame < first);
    let mut out = Vec::new();
    // The line goes on from where it was at the new beginning.
    if gone > 0 && line.get(gone).is_none_or(|p| p.frame > first) {
        out.push(GainPoint {
            frame: 0,
            gain: Curve::new(line, first).sample(),
            step: line[gone - 1].step,
        });
    }
    out.extend(line[gone..].iter().filter_map(|p| {
        let frame = u64::try_from(i128::from(p.frame) + by).ok()?;
        Some(GainPoint { frame, ..*p })
    }));
    out.into()
}
fn attach(clip: &mut Clip, file: PathBuf, project: &Path, len: usize, reverse: bool) -> Result<()> {
    // gather plays active effects before the offline operation. Keep
    // bypassed settings available because those were never printed.
    if clip.props.effects.as_ref().is_some_and(|fx| !fx.bypass) {
        clip.props.effects = None;
    }
    let printed =
        |at: u64| (at < len as u64).then(|| if reverse { len as u64 - 1 - at } else { at });
    clip.props.events = clip
        .props
        .events
        .iter()
        .copied()
        .filter_map(printed)
        .collect();
    clip.props.sync = clip.props.sync.and_then(printed);
    clip.sha256 = Some(file_sha256(&file)?);
    clip.media = portable_path(&file, &parent(project).canonicalize()?);
    clip.right = None;
    clip.muted = false;
    // The channel it played is all there is in the new file.
    clip.props.channel = None;
    clip.props.warp = None;
    Ok(())
}
