//! The AudioSuite windows: a plug-in with everything that decides how it is
//! printed into new files, a preview, and the wait for a render.
mod time;
use super::*;
use brotools_engine::Track;
use brotools_engine::{
    audiosuite::{AudioSuite, Files, Handles, MAX_HANDLE, Pass, Progress, Target, rings, suits},
    plugins::{
        CATALOG, Foreign, Host, Hosted, Hosts as _, Insert, Outside, Place, Spec, Use, spec,
    },
};
use brotools_hosting::Plugs;
use egui::Pos2;
use skin::*;

const WIDE: f32 = 453.;
const HEAD: f32 = 84.;
const FOOT: f32 = 33.;
/// How high the controls of one of others are at first.
const OTHERS: f32 = 360.;
/// What was chosen in a menu: one of ours, or one of others.
pub(super) enum Choice {
    Own(&'static Spec),
    Other(Box<Insert>),
}
impl Choice {
    fn is(&self, insert: &Insert) -> bool {
        match (self, &insert.foreign) {
            (Self::Own(s), None) => insert.plugin == s.id,
            (Self::Other(own), Some(is)) => {
                let own = own.foreign.as_ref();
                own.is_some_and(|f| (&f.format, &f.id) == (&is.format, &is.id))
            }
            _ => false,
        }
    }
}
impl From<&'static Spec> for Choice {
    fn from(s: &'static Spec) -> Self {
        Self::Own(s)
    }
}
impl Choice {
    fn insert(self) -> Insert {
        match self {
            Self::Own(s) => Insert::fresh(s.id),
            Self::Other(insert) => *insert,
        }
    }
}
/// The track that plug-ins of others are on here, as they tell of themselves.
const TRACK: &str = "AudioSuite";
/// A session with nothing but these plug-ins of others, each on a track of its own.
fn bench(rate: u32, all: impl Iterator<Item = Insert>) -> Session {
    let track = |(n, insert): (usize, Insert)| {
        let name = if n == 0 {
            TRACK.into()
        } else {
            format!("{TRACK} {}", n + 1)
        };
        let mut track = Track::auxiliary(name);
        track.inserts = vec![insert];
        track
    };
    Session {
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
        version: 1,
        locations: vec![],
        minimum_frames: None,
        sample_rate: rate,
        tracks: all.enumerate().map(track).collect(),
    }
}
/// How it is played there. Does not wait.
fn hosted(
    plugs: &Plugs,
    (kept, keyed): (&Foreign, bool),
    rate: u32,
    how: Use,
    progress: &Progress,
) -> Hosted {
    plugs.host(
        kept,
        &Place {
            track: TRACK,
            rate,
            how,
            keyed,
            watch: Some(progress.watch()),
        },
    )
}
/// One of others, as long as it is known to ring in this preview.
struct Rings(Hosted, f64);
impl Host for Rings {
    fn latency(&self) -> usize {
        self.0.0.latency()
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        self.0.0.start(rate)
    }
    fn tail(&self) -> f64 {
        self.1
    }
    fn opens(&self) -> bool {
        self.0.0.opens()
    }
}
/// The controls of a plug-in and the size of a window around them.
fn sized(s: &brotools_engine::plugins::Spec) -> (faces::Face, egui::Vec2) {
    let face = faces::Face::new(s);
    let high = HEAD + face.size.y.min(faces::TALLEST) + FOOT;
    let size = vec2(face.size.x.max(WIDE), high);
    (face, size)
}

/// The size of a window for this, if it is there.
fn measured(insert: &Insert) -> Option<egui::Vec2> {
    match insert.foreign {
        Some(_) => Some(vec2(WIDE, HEAD + OTHERS + FOOT)),
        None => spec(&insert.plugin).map(|s| sized(s).1),
    }
}
/// Categories in the order of the menu, and the families they hold.
const CATEGORIES: [(&str, &str); 11] = [
    ("EQ", "eq"),
    ("Dynamics", "dynamics"),
    ("Pitch Shift", "pitch"),
    ("Reverb", "reverb"),
    ("Delay", "delay"),
    ("Modulation", "modulation"),
    ("Harmonic", "harmonic"),
    ("Noise Reduction", "restoration"),
    ("Sound Field", "spatial"),
    ("Instrument", "instruments"),
    ("Other", "utility"),
];
/// Plug-ins by category, and those of others by their makers. Categories without any do
/// not appear.
pub(super) fn choose(ui: &mut egui::Ui) -> Option<Choice> {
    let mut chosen = None;
    for (name, family) in CATEGORIES {
        let mut all: Vec<_> = CATALOG
            .iter()
            .filter(|s| s.family == family && suits(s))
            .collect();
        if all.is_empty() {
            continue;
        }
        all.sort_by_key(|s| s.name);
        ui.menu_button(name, |ui| {
            for s in all {
                if ui.button(s.name).clicked() {
                    chosen = Some(Choice::Own(s));
                    ui.close();
                }
            }
        });
    }
    let other = hosts::menu(ui, false).map(|i| Choice::Other(Box::new(i)));
    other.or(chosen)
}

#[derive(Default)]
pub(super) struct Suites {
    duration: Option<time::Form>,
    level_gain: f32,
    level_target: Option<f32>,
    rms: bool,
    independent: bool,
    pub(super) last_print: std::collections::BTreeMap<PathBuf, String>,
    open: Vec<Suite>,
    next: u64,
    work: Option<Work>,
    preview: Option<Preview>,
    /// Settings on their way to another window of the same plug-in.
    copied: Option<Insert>,
    /// What runs the plug-ins of others in these windows, apart from those of the session.
    plugs: Option<Plugs>,
    /// For a preview that is about to begin again, as it rings for longer.
    ring: f64,
}
struct Suite {
    id: u64,
    job: AudioSuite,
    /// Takes the next plug-in that is chosen in the menu.
    target: bool,
    overwrite: bool,
    playlist: bool,
    whole: bool,
    /// Seconds.
    handle: f64,
    /// Of the preview, in dB.
    volume: f32,
    bypass: bool,
    /// Settings put aside while the saved ones are compared.
    aside: Option<Insert>,
}
/// A render, or a preview that has to be printed first, on its own thread.
struct Work {
    thread: thread::JoinHandle<std::result::Result<Done, String>>,
    progress: Arc<Progress>,
    before: Session,
    path: PathBuf,
    /// The settings that it prints with are there. Until then the plug-in gets no others.
    taken: Arc<AtomicBool>,
}
#[derive(Clone, Copy)]
enum Destination {
    List,
    Playlist,
    Set,
    Replace(usize, usize, u64, u64),
}
enum Done {
    Levels(brotools_engine::audiosuite::Levels),
    Render(Session, Vec<PathBuf>, MediaPool, Destination),
    /// With the frame of the session that it begins at.
    Preview((Session, u64), MediaPool, tempfile::TempDir, u64),
}
struct Preview {
    owner: u64,
    play: Option<Playback>,
    doc: Session,
    job: AudioSuite,
    /// The state of the history it was made from.
    seen: (u64, PathBuf),
    /// What plays one of others, and the longest that it was known to ring here.
    other: Option<(Hosted, f64)>,
    levels: [f32; 2],
    _folder: Option<tempfile::TempDir>,
}
/// What a window asks of the program around it.
enum Ask {
    Render,
    Preview,
    Plugin(Choice),
    Target,
}

impl Suite {
    fn new(id: u64, plugin: Choice) -> Self {
        Self {
            id,
            job: AudioSuite {
                insert: plugin.insert(),
                ..AudioSuite::new("")
            },
            target: true,
            overwrite: false,
            playlist: true,
            whole: false,
            handle: 2.,
            volume: 0.,
            bypass: false,
            aside: None,
        }
    }
    fn load(&mut self, plugin: Choice) {
        self.job.insert = plugin.insert();
        self.job.reverse &= self.reverses();
        self.aside = None;
    }
    /// Nobody knows what kind of effect one of others is, so all of those can.
    fn reverses(&self) -> bool {
        let insert = &self.job.insert;
        insert.foreign.is_some() || spec(&insert.plugin).is_some_and(rings)
    }
    fn name(&self) -> String {
        let insert = &self.job.insert;
        let own = || spec(&insert.plugin).map_or("", |s| s.name).to_owned();
        insert.foreign.as_ref().map_or_else(own, |f| f.name.clone())
    }
    /// The same plug-in as it comes.
    fn factory(&self) -> Insert {
        let own = &self.job.insert;
        let Some(kept) = &own.foreign else {
            return Insert {
                key: own.key.clone(),
                ..Insert::fresh(&own.plugin)
            };
        };
        let mut new = own.clone();
        new.foreign = Some(Foreign {
            instance: 0,
            values: Default::default(),
            state: None,
            ..kept.clone()
        });
        new
    }
    /// Whether it was set to anything. What one of others keeps besides its controls only
    /// changes along with these here.
    fn is_changed(&self) -> bool {
        let own = &self.job.insert;
        match &own.foreign {
            Some(kept) => !kept.values.is_empty() || kept.state.is_some(),
            None => own.params != Insert::fresh(&own.plugin).params,
        }
    }
    /// Takes the settings of the same plug-in. One of others is opened anew with them.
    fn take(&mut self, from: &Insert) {
        let own = &mut self.job.insert;
        own.params.clone_from(&from.params);
        if let (Some(own), Some(new)) = (&mut own.foreign, &from.foreign) {
            (own.values, own.state) = (new.values.clone(), new.state.clone());
            own.instance = 0;
        }
    }
    fn import_settings(&mut self, path: &std::path::Path) -> Result<()> {
        let mut new = self.factory();
        if let Some(own) = &mut new.foreign {
            (own.values, own.state) = host_presets::bring_in(path, own)?;
        } else {
            let s = spec(&new.plugin).ok_or("unknown AudioSuite plug-in")?;
            new.params = presets::read(path, s)?.params;
        }
        self.take(&new);
        self.aside = None;
        Ok(())
    }
    fn has_handles(&self) -> bool {
        self.job.handles().is_some()
    }
    fn has_whole(&self) -> bool {
        (self.job.files, self.job.pass) == (Files::Individual, Pass::ClipByClip)
    }
    /// The job as it stands, for sessions of this rate.
    fn order(&self, rate: u32) -> AudioSuite {
        let mut job = self.job.clone();
        job.handles = if self.whole && self.has_whole() {
            Handles::WholeFile
        } else {
            Handles::Frames((self.handle.clamp(0., MAX_HANDLE) * f64::from(rate)).round() as u64)
        };
        job
    }
}
impl Suites {
    #[cfg(test)]
    pub fn keys(&self) -> impl Iterator<Item = Option<String>> + '_ {
        self.open.iter().map(|s| s.job.insert.key.clone())
    }
    #[cfg(test)]
    pub fn set_key(&mut self, name: &str) {
        self.open[0].job.insert.key = Some(name.into());
    }
    /// Key inputs go on listening to their tracks when those get other names.
    pub(super) fn follow_keys(
        &mut self,
        before: &Session,
        now: &Session,
        places: &[Option<usize>],
    ) {
        for suite in &mut self.open {
            let Some(key) = &mut suite.job.insert.key else {
                continue;
            };
            let mut rows = before.rows().filter(|&i| before.tracks[i].name == *key);
            let to = rows.next().and_then(|i| *places.get(i)?);
            if let Some(track) = to.and_then(|i| now.tracks.get(i)) {
                key.clone_from(&track.name);
            }
        }
    }
    pub fn busy(&self) -> bool {
        self.work.is_some()
    }
    /// Whether a preview is on.
    pub fn previews(&self) -> bool {
        self.preview.is_some()
    }
    /// Fade out the preview, if one plays.
    fn quiet(&mut self) -> Option<Playback> {
        let play = self.preview.take()?.play?;
        play.ctrl.retire.store(true, Relaxed);
        Some(play)
    }
}
fn project_folder(path: &std::path::Path) -> std::io::Result<PathBuf> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .canonicalize()
}

/// Only files made just now, which nothing refers to.
fn discard(files: &[PathBuf], destination: Destination) {
    for file in files {
        let _ = std::fs::remove_file(file);
    }
    if matches!(destination, Destination::Set)
        && let Some(dir) = files.first().and_then(|f| f.parent())
    {
        let _ = std::fs::remove_dir(dir);
    }
}
/// Range of contiguous sample bytes, excluding chunk padding and later metadata.
fn print_samples(
    data: impl std::io::Read + std::io::Seek,
    spec: hound::WavSpec,
    frames: u64,
) -> Result<std::ops::Range<usize>> {
    let no = "Expected a complete packed WAV print";
    use std::io::SeekFrom;
    let reader = hound::WavReader::new(data)?;
    if reader.spec() != spec
        || u64::from(reader.duration()) != frames
        || !matches!(spec.bits_per_sample, 16 | 24 | 32)
    {
        return Err(no.into());
    }
    let mut file = reader.into_inner();
    let start = usize::try_from(file.stream_position()?)?;
    file.seek(SeekFrom::Current(-4))?;
    let mut bytes = [0; 4];
    file.read_exact(&mut bytes)?;
    let size = u32::from_le_bytes(bytes);
    let stride = u64::from(spec.channels) * u64::from(spec.bits_per_sample / 8);
    let end = start.checked_add(usize::try_from(size)?).ok_or(no)?;
    if frames.checked_mul(stride) != Some(u64::from(size))
        || end as u64 > file.seek(SeekFrom::End(0))?
    {
        return Err(no.into());
    }
    Ok(start..end)
}

// Keep ordinary renders in their usual location. Only adjacent pieces can
// be overwritten as a set, so only these need an isolated print folder.
fn adjacent(clips: &[brotools_engine::Clip], range: &std::ops::Range<u64>) -> Option<Vec<usize>> {
    if range.is_empty() {
        return None;
    }
    let mut hits = clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.start < range.end && range.start < c.start.saturating_add(c.frames))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    hits.sort_by_key(|&i| clips[i].start);
    let first = &clips[*hits.first()?];
    if first.start > range.start {
        return None;
    }
    let mut at = first.start;
    for &i in &hits {
        let c = &clips[i];
        if c.start != at || c.frames == 0 {
            return None;
        }
        at = at.checked_add(c.frames)?;
    }
    (at >= range.end).then_some(hits)
}

// A cut in a print can make several references to one physical file.
// Require uninterrupted file order per source and no re-entry into a file.
fn print_run(clips: &[brotools_engine::Clip], range: &std::ops::Range<u64>) -> Option<Vec<usize>> {
    let hits = adjacent(clips, range)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut previous = &clips[hits[0]];
    seen.insert(&previous.media);
    for &i in &hits {
        let c = &clips[i];
        if c.media != previous.media {
            if !seen.insert(&c.media) {
                return None;
            }
        } else if i != hits[0]
            && (previous.offset.checked_add(previous.frames)? != c.offset
                || previous.sha256 != c.sha256)
        {
            return None;
        }
        if c.offset.checked_add(c.frames).is_none()
            || c.right.is_some()
            || !c.props.groups.is_empty()
            || c.props.warp.is_some()
            || c.props.notes.is_some()
            || c.props.channel.is_some()
            || (hits.len() > 1
                && (c.muted || c.props.lock.edit || c.props.lock.time || c.fades.is_some()))
        {
            return None;
        }
        previous = c;
    }
    Some(hits)
}

/// Where this clip is among the clips after a render: itself, or else the print
/// that has taken its place. Of clips that are all alike one is gone then.
fn successor(
    old: &brotools_engine::Clip,
    before: &[brotools_engine::Clip],
    clips: &[brotools_engine::Clip],
    files: &[PathBuf],
) -> Option<usize> {
    let printed = |c: &brotools_engine::Clip| files.iter().any(|f| f.ends_with(&c.media));
    let meets = |c: &brotools_engine::Clip| {
        c.start < old.start + old.frames && old.start < c.start + c.frames
    };
    let prints = clips.iter().enumerate();
    let prints = prints.filter(|(_, c)| printed(c) && meets(c));
    let near = prints.min_by_key(|(_, c)| c.start.abs_diff(old.start));
    let alike = |all: &[brotools_engine::Clip]| all.iter().filter(|c| *c == old).count();
    let stays = alike(clips) >= alike(before);
    let same = clips.iter().position(|c| stays && c == old);
    same.or(near.map(|(n, _)| n))
}
/// A reversed preview holds the print and then the sound as it was. Bypass
/// turns one of them down.
fn turned(doc: &Session, reverse: bool, bypass: bool) -> Vec<(usize, Track)> {
    let parts = doc.tracks.len() - 1;
    let mut out = Vec::new();
    for n in (0..parts).filter(|_| reverse) {
        let mut track = doc.tracks[n].clone();
        track.gain = if (n >= parts / 2) == bypass { 1. } else { 0. };
        out.push((n, track));
    }
    out
}
impl Drop for Work {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

impl Studio {
    pub(super) fn offline_commands(&mut self, ui: &mut egui::Ui) {
        use brotools_engine::audiosuite::Command;
        if ui.button("Time Compression and Expansion…").clicked() {
            ui.close();
            if let Err(e) = self.open_time_fit(false) {
                self.status = format!("Error · {e}");
            }
        }
        if ui.button("Time Shift…").clicked() {
            ui.close();
            if let Err(e) = self.open_time_shift() {
                self.status = format!("Error · {e}");
            }
        }
        if ui.button("Pitch Shift Legacy…").clicked() {
            ui.close();
            if let Err(e) = self.open_time_fit(true) {
                self.status = format!("Error · {e}");
            }
        }
        for normalize in [false, true] {
            ui.menu_button(if normalize { "Normalize" } else { "Gain" }, |ui| {
                if ui.button("Find Peak and RMS").clicked() {
                    ui.close();
                    if let Err(e) = self.find_levels() {
                        self.status = format!("Error · {e}");
                    }
                }
                let command = if normalize {
                    let level = self.suites.level_target.get_or_insert(-1.);
                    ui.add(
                        egui::Slider::new(level, -96.0..=0.)
                            .step_by(0.1)
                            .suffix(" dBFS")
                            .text("Target"),
                    );
                    let tenths = (*level * 10.).round() as i16;
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.suites.rms, false, "Peak");
                        ui.selectable_value(&mut self.suites.rms, true, "RMS");
                    });
                    if self.suites.rms {
                        ui.label("RMS targets can produce peaks above 0 dBFS.");
                    }
                    ui.checkbox(&mut self.suites.independent, "Scale channels independently");
                    Command::Normalize {
                        tenths,
                        rms: self.suites.rms,
                        linked: !self.suites.independent,
                    }
                } else {
                    ui.add(
                        egui::Slider::new(&mut self.suites.level_gain, -96.0..=36.)
                            .step_by(0.1)
                            .suffix(" dB")
                            .text("Gain"),
                    );
                    Command::Gain {
                        tenths: (self.suites.level_gain * 10.).round() as i16,
                    }
                };
                self.command_destinations(ui, command);
            });
        }
        for command in [
            Command::Reverse,
            Command::RemoveDc,
            Command::Invert,
            Command::Duplicate,
        ] {
            ui.menu_button(command.title(), |ui| self.command_destinations(ui, command));
        }
    }
    fn command_destinations(
        &mut self,
        ui: &mut egui::Ui,
        command: brotools_engine::audiosuite::Command,
    ) {
        for (label, playlist) in [("Render to Playlist", true), ("Render to Clip List", false)] {
            if ui.button(label).clicked() {
                ui.close();
                if let Err(e) = self.print_command(command, playlist) {
                    self.status = format!("Error · {e}");
                }
            }
        }
    }
    fn find_levels(&mut self) -> Result<()> {
        if self.suites.busy() {
            return Err("Wait for the current render".into());
        }
        let target = self.audiosuite_target()?;
        let before = self.doc.clone().ok_or("Open a session")?;
        let path = self.path.clone();
        let progress = Arc::new(Progress::default());
        let (doc, project, mut pool, told) = (
            before.clone(),
            path.clone(),
            self.pool.clone(),
            progress.clone(),
        );
        let thread = thread::Builder::new()
            .name("AudioSuite levels".into())
            .spawn(move || {
                brotools_engine::audiosuite::Levels::measure(
                    &doc, &project, &mut pool, &target, &told,
                )
                .map(Done::Levels)
                .map_err(|e| e.to_string())
            })?;
        self.suites.work = Some(Work {
            thread,
            progress,
            before,
            path,
            taken: Arc::new(AtomicBool::new(true)),
        });
        Ok(())
    }
    fn print_command(
        &mut self,
        command: brotools_engine::audiosuite::Command,
        playlist: bool,
    ) -> Result<()> {
        if self.suites.busy() {
            return Err("Wait for the current render".into());
        }
        let mut own = Suite::new(0, Choice::Own(spec("trim").ok_or("Trim unavailable")?));
        own.job = command.job();
        own.playlist = playlist;
        own.handle = 0.;
        self.begin_audiosuite(&own, false)
    }
    /// From the menu: into the targeted window, or into a new one.
    pub(super) fn open_audiosuite(&mut self, plugin: impl Into<Choice>) {
        let plugin = plugin.into();
        let hidden = self.reveals();
        let same = |s: &Suite| s.target && plugin.is(&s.job.insert);
        if hidden && self.suites.open.iter().any(same) {
            return;
        }
        if let Some(own) = self.suites.open.iter_mut().find(|s| s.target) {
            own.load(plugin);
            return;
        }
        let id = self.suites.next;
        self.suites.next += 1;
        self.suites.open.push(Suite::new(id, plugin));
    }
    /// Keeps the plug-ins of others in these windows open and in step with their
    /// controls, once a frame.
    fn tend_suites(&mut self) {
        let taken = |w: &Work| w.taken.load(Relaxed);
        if !self.suites.work.as_ref().is_none_or(taken) {
            return;
        }
        let of_others = |s: &&mut Suite| s.job.insert.foreign.is_some();
        if !self.suites.open.iter_mut().any(|s| of_others(&&mut *s)) {
            // They end with their windows.
            self.suites.plugs = None;
            return;
        }
        let Some(plugs) = &mut self.suites.plugs else {
            self.suites.plugs = self.hosts.plugs().map(Plugs::fresh);
            return;
        };
        let rate = self.doc.as_ref().map_or(48_000, |d| d.sample_rate);
        let all = self.suites.open.iter_mut().filter(of_others);
        let mut doc = bench(rate, all.map(|s| s.job.insert.clone()));
        plugs.settle(&mut doc, None);
        let all = self.suites.open.iter_mut().filter(of_others);
        for (own, track) in all.zip(&mut doc.tracks) {
            own.job.insert = track.inserts.remove(0);
            if let Some(kept) = &own.job.insert.foreign {
                // Opens it, if it is not.
                let keyed = own.job.insert.key.is_some();
                hosted(plugs, (kept, keyed), rate, Use::Look, &Progress::default());
            }
            track.inserts.push(own.job.insert.clone());
        }
        plugs.poll(&doc);
    }
    pub(super) fn quiet_audiosuite(&mut self) {
        if let Some(play) = self.suites.quiet() {
            self.editors.ringing.push((play, Instant::now()));
        }
    }
    /// Fade out everything that is heard beside the transport.
    pub(super) fn quiet_auditions(&mut self) {
        self.workspace.void();
        self.quiet_audiosuite();
        self.hush_scrub();
        self.editors.hush();
    }
    /// The clips or the range that a plug-in would process.
    fn audiosuite_target(&self) -> Result<Target> {
        let nothing = "Select the audio clips to process first.";
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if let Some((span, range)) = self.span.as_ref().zip(self.time_range()) {
            return Ok(Target {
                tracks: doc.linked(span.tracks()),
                range,
                clip: None,
            });
        }
        let (track, index) = self.selection.ok_or(nothing)?;
        let clip = &doc.tracks[track].clips[index];
        Ok(Target {
            tracks: clip_members(doc, track, index)?.into_iter().collect(),
            range: clip.start..clip.start + clip.frames,
            clip: Some(index),
        })
    }
    /// Render from an open window, on locked clips too once that was allowed.
    pub(super) fn render_audiosuite(&mut self, id: u64) -> Result<()> {
        let at = self.suites.open.iter().position(|s| s.id == id);
        let own = self.suites.open.remove(at.ok_or("the window is closed")?);
        let done = self.begin_audiosuite(&own, false);
        self.suites.open.insert(at.unwrap_or(0), own);
        done
    }
    /// The pointer identifies the trim target even if another clip or span is selected.
    pub(super) fn time_trim(
        &mut self,
        track: usize,
        index: usize,
        from_start: bool,
        to: u64,
    ) -> Result<()> {
        use brotools_engine::audiosuite::{Command, Shift, TimeFit, Treatment, TrimEdge};
        if self.suites.busy() {
            return Err("Wait for the current render".into());
        }
        let doc = self.doc.as_ref().ok_or("Open a session")?;
        let tracks = clip_members(doc, track, index)?;
        let c = &doc.tracks[track].clips[index];
        let end = c
            .start
            .checked_add(c.frames)
            .ok_or("Clip exceeds timeline")?;
        let length = if from_start {
            end.checked_sub(to)
        } else {
            to.checked_sub(c.start)
        };
        let length = length.filter(|&n| n > 0).ok_or("Keep some of the clip")?;
        if length == c.frames {
            return Ok(());
        }
        let target = Target {
            tracks: tracks.into_iter().collect(),
            range: c.start..end,
            clip: Some(index),
        };
        let mode = self.preferences.usual.tce_mode;
        let mut fit = TimeFit::new(length);
        fit.treatment = Treatment::Shift(Shift {
            mode,
            ..Default::default()
        });
        fit.min_pitch = if mode == brotools_engine::Elastic::Monophonic {
            80
        } else {
            40
        };
        fit.trim = Some(if from_start {
            TrimEdge::Start
        } else {
            TrimEdge::End
        });
        let mut own = Suite::new(0, Choice::Own(spec("trim").ok_or("Trim unavailable")?));
        own.job = Command::Time(fit).job();
        own.handle = 0.;
        self.begin_on(&own, false, Some(target))
    }
    fn begin_audiosuite(&mut self, own: &Suite, preview: bool) -> Result<()> {
        self.begin_on(own, preview, None)
    }
    fn begin_on(&mut self, own: &Suite, preview: bool, explicit: Option<Target>) -> Result<()> {
        let ring = std::mem::take(&mut self.suites.ring);
        if !preview && self.in_lane() {
            return Err(lane_edit::CLIPS.into());
        }
        self.commit_pending_mix();
        let target = match explicit {
            Some(t) => t,
            None => self.audiosuite_target()?,
        };
        let allow = self.allowed();
        if !preview {
            // Here a lock can still be asked about.
            let mut doc = self.doc.clone().ok_or("open a session")?;
            edits::permit(allow, &mut doc, |doc| AudioSuite::may_render(doc, &target))?;
            // It can be over before anyone looks.
            self.rest_rides();
        }
        let before = self.doc.clone().ok_or("open a session")?;
        let mut job = own.order(before.sample_rate);
        let path = self.path.clone();
        let rate = before.sample_rate;
        let other = job.insert.foreign.clone();
        let plugs = self.suites.plugs.clone().filter(|_| other.is_some());
        let part = bench(
            rate,
            other.is_some().then(|| job.insert.clone()).into_iter(),
        );
        if let Some(kept) = &other {
            let closed = "The plug-in is not open yet";
            let plugs = plugs.as_ref().ok_or(closed)?;
            let live = preview && !job.reverse;
            if !live {
                // The window may have been ahead of it.
                plugs.follow(&part);
            }
            let there = match live {
                true => plugs.fits(kept.instance, job.insert.key.is_some()),
                false => plugs.is_open(kept.instance),
            };
            if !there {
                let why = plugs.trouble(kept.instance);
                return Err(why.unwrap_or_else(|| closed.into()).into());
            }
        }
        if preview {
            self.lend_output();
            self.quiet_audiosuite();
            if !job.reverse && !matches!(job.pass, Pass::Offline(_)) {
                let folder = std::path::Path::new("");
                let quick = Progress::default();
                let (mut live, id) = (job.clone(), own.id);
                let mut own = None;
                if let (Some(plugs), Some(kept)) = (&plugs, &other) {
                    let hosting = plugs.hosting(kept.instance);
                    let ring = hosting.map_or(0., |h| h.rings()).max(ring);
                    let kept = (kept, job.insert.key.is_some());
                    let played = hosted(plugs, kept, rate, Use::Play, &quick);
                    live.insert.outside = Some(Hosted(Arc::new(Rings(played.clone(), ring))));
                    own = Some((played, ring));
                }
                let doc =
                    live.preview_at(&before, &path, &mut self.pool, &target, folder, &quick)?;
                return self.play_preview(id, job, doc, None, own);
            }
        }
        let progress = Arc::new(Progress::default());
        let (doc, mut pool, told, project) = (
            before.clone(),
            self.pool.clone(),
            progress.clone(),
            path.clone(),
        );
        let owner = own.id;
        let playlist = if !preview && own.overwrite {
            let no =
                "Overwrite needs adjacent prints on one track, clip by clip, with Use in Playlist";
            let &t = target.tracks.first().ok_or(no)?;
            if target.tracks.len() != 1 || !own.has_whole() || !own.playlist {
                return Err(no.into());
            }
            let c = if let Some(index) = target.clip {
                index
            } else {
                print_run(&doc.tracks[t].clips, &target.range).ok_or(no)?[0]
            };
            job.handles = Handles::Frames(0);
            Destination::Replace(t, c, target.range.start, target.range.end)
        } else if brotools_engine::PRINT_SET_EXCHANGE
            && own.playlist
            && own.has_whole()
            && !preview
            && target.clip.is_none()
            && target.tracks.len() == 1
            && let Some(&t) = target.tracks.first()
            && adjacent(&doc.tracks[t].clips, &target.range).is_some_and(|hits| hits.len() > 1)
        {
            Destination::Set
        } else if own.playlist {
            Destination::Playlist
        } else {
            Destination::List
        };
        // It prints with the sound that the plug-in has by now.
        let capture = self.hosts.capture_of(plugs.as_ref(), &part);
        let taken = Arc::new(AtomicBool::new(other.is_none()));
        let has = taken.clone();
        let thread = thread::Builder::new()
            .name("audiosuite".into())
            .spawn(move || {
                let run = || -> Result<Done> {
                    if let Some(plugs) = &plugs {
                        let mut part = part;
                        let silent = capture.fetch(&mut part, &|| told.watch().go_on());
                        has.store(true, Relaxed);
                        told.watch().go_on()?;
                        if let [name, ..] = &silent[..] {
                            return Err(format!("{name} did not say its settings").into());
                        }
                        job.insert = part.tracks.remove(0).inserts.remove(0);
                        let kept = job.insert.foreign.as_ref().ok_or("choose a plug-in")?;
                        let kept = (kept, job.insert.key.is_some());
                        let own = hosted(plugs, kept, rate, Use::Print, &told);
                        job.insert.outside = Some(own);
                    }
                    if preview {
                        let folder =
                            tempfile::tempdir_in(brotools_engine::audio_cache_directory()?)?;
                        let at = folder.path().canonicalize()?;
                        let made =
                            job.preview_at(&doc, &project, &mut pool, &target, &at, &told)?;
                        return Ok(Done::Preview(made, pool, folder, owner));
                    }
                    let mut made = doc;
                    let files = edits::permit(allow, &mut made, |doc| {
                        let (next, files) = if matches!(playlist, Destination::Set) {
                            job.render_set(doc, &project, &mut pool, &target, &told)?
                        } else {
                            job.render(doc, &project, &mut pool, &target, &told)?
                        };
                        *doc = next;
                        Ok(files)
                    })?;
                    Ok(Done::Render(made, files, pool, playlist))
                };
                run().map_err(|e| e.to_string())
            })?;
        self.suites.work = Some(Work {
            thread,
            progress,
            before,
            path,
            taken,
        });
        Ok(())
    }
    fn play_preview(
        &mut self,
        owner: u64,
        job: AudioSuite,
        (doc, from): (Session, u64),
        folder: Option<tempfile::TempDir>,
        other: Option<(Hosted, f64)>,
    ) -> Result<()> {
        let mut player = doc.metered(&self.path, &mut self.pool)?;
        if let Some(session) = &self.doc {
            player.follow_tempo_of(session, from)?;
        }
        player.set_loop(Some(0..player.end()))?;
        let play = if self.deaf() {
            None
        } else {
            self.editors.ringing.clear();
            Some(self.preview_audio(player)?)
        };
        self.suites.preview = Some(Preview {
            owner,
            play,
            doc,
            job,
            seen: (self.history.revision(), self.path.clone()),
            other,
            levels: [0.; 2],
            _folder: folder,
        });
        self.status.clear();
        Ok(())
    }
    /// Take in what the thread finished, and follow the preview.
    pub(super) fn poll_audiosuite(&mut self, ctx: &egui::Context) {
        self.tend_suites();
        let seen = (self.history.revision(), &self.path);
        if let Some(p) = &mut self.suites.preview {
            let over = p.play.as_ref().is_some_and(Playback::failed);
            // Something else took its place on the output.
            let gone = p.play.as_ref().is_some_and(|p| p.ctrl.done.load(Relaxed));
            let owned = self.suites.open.iter().any(|s| s.id == p.owner)
                || self
                    .suites
                    .duration
                    .as_ref()
                    .is_some_and(|s| s.id == p.owner);
            if over {
                self.status = "Error · Previewing has been aborted.".into();
            }
            if over || gone || !owned || (p.seen.0, &p.seen.1) != seen {
                self.quiet_audiosuite();
            } else {
                let mut peaks = [0_f32; 2];
                if let Some(play) = &p.play {
                    for n in AudioSuite::outputs(&p.doc) {
                        let now = play.mixer.take_peaks(n)[1];
                        peaks = [peaks[0].max(now[0]), peaks[1].max(now[1])];
                    }
                }
                for (level, now) in p.levels.iter_mut().zip(peaks) {
                    *level = now.max(*level * 0.9);
                }
                ctx.request_repaint_after(Duration::from_millis(30));
            }
        }
        let Some(work) = &self.suites.work else {
            return;
        };
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            work.progress.cancel();
        }
        ctx.request_repaint_after(Duration::from_millis(30));
        if work.thread.is_finished() {
            self.finish_audiosuite();
        }
    }
    /// A render that has ended, and that nobody has looked at.
    #[cfg(test)]
    pub(super) fn pretend_render_ends(&mut self) {
        let thread = thread::spawn(|| Err("nothing to render".into()));
        while !thread.is_finished() {
            thread::yield_now();
        }
        self.suites.work = Some(Work {
            thread,
            progress: Default::default(),
            before: self.doc.clone().unwrap(),
            path: self.path.clone(),
            taken: Default::default(),
        });
    }
    fn finish_audiosuite(&mut self) {
        let Some(work) = self.suites.work.take() else {
            return;
        };
        let cancelled = work.progress.cancelled();
        let (done, before, path) = work.join();
        let result = match done {
            // The thread may have finished before it saw the request.
            done if cancelled => {
                if let Ok(Done::Render(_, files, _, playlist)) = done {
                    discard(&files, playlist);
                }
                self.status = "Rendering cancelled · nothing was changed".into();
                return;
            }
            Err(e) => Err(e.into()),
            Ok(Done::Levels(levels)) => {
                if self.path != path || self.doc.as_ref() != Some(&before) {
                    self.status = "Session changed during level search".into();
                    return;
                }
                let db = |x: f64| {
                    if x > 0. {
                        format!("{:.2} dBFS", 20. * x.log10())
                    } else {
                        "−∞ dBFS".into()
                    }
                };
                self.status = format!(
                    "Selection peak {} · RMS {}",
                    db(levels.peak),
                    db(levels.rms())
                );
                Ok(())
            }
            Ok(Done::Preview(mut doc, pool, folder, owner)) => {
                let own = self.suites.open.iter().find(|s| s.id == owner);
                let job = own.map(|s| s.order(doc.0.sample_rate)).or_else(|| {
                    let form = self.suites.duration.as_ref().filter(|s| s.id == owner)?;
                    if self.path != path || self.doc.as_ref() != Some(&before) {
                        return None;
                    }
                    Some(form.audition(&mut doc.0))
                });
                self.pool = pool;
                job.map_or(Ok(()), |job| {
                    self.play_preview(owner, job, doc, Some(folder), None)
                })
            }
            Ok(Done::Render(doc, files, pool, playlist)) => {
                let result = self.place_render(&doc, &before, &path, pool, &files, playlist);
                if result.is_err() {
                    discard(&files, playlist);
                }
                result.map(|()| {
                    let s = if files.len() == 1 { "" } else { "s" };
                    if !matches!(playlist, Destination::Replace(..)) {
                        self.status = format!("Rendered {} new audio file{s}", files.len());
                        self.suites.last_print.clear();
                        if (matches!(playlist, Destination::Playlist) && files.len() == 1
                            || matches!(playlist, Destination::Set) && files.len() > 1)
                            && let Some(doc) = &self.doc
                            && let Ok(root) = project_folder(&self.path)
                        {
                            let mut pending =
                                files.iter().collect::<std::collections::BTreeSet<_>>();
                            for clip in doc.tracks.iter().flat_map(|t| &t.clips) {
                                let file = root.join(&clip.media);
                                if let Some(hash) = &clip.sha256
                                    && pending.remove(&file)
                                {
                                    self.suites.last_print.insert(file, hash.clone());
                                }
                            }
                            if self.suites.last_print.len() != files.len() {
                                self.suites.last_print.clear();
                            }
                        }
                    }
                })
            }
        };
        if let Err(e) = result {
            self.status = format!("Error · {e}");
        }
    }
    /// One undo step. Faders may have moved since, clips may not.
    fn place_render(
        &mut self,
        done: &Session,
        old: &Session,
        path: &PathBuf,
        pool: MediaPool,
        files: &[PathBuf],
        playlist: Destination,
    ) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let clips = |d: &Session| {
            let all = d.tracks.iter().map(|t| t.clips.clone());
            all.collect::<Vec<_>>()
        };
        if self.path != *path || clips(&before) != clips(old) {
            return Err("The session changed while rendering. Render again.".into());
        }
        let mut next = before.clone();
        if let Destination::Replace(t, c, start, end) = playlist {
            let result = self.replace_print(done, before, files, (t, c), start..end);
            if result.is_ok() {
                discard(files, playlist);
            }
            return result;
        }
        if matches!(playlist, Destination::List) {
            let root = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."))
                .canonicalize()?;
            let mut pending = files
                .iter()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            if pending.is_empty() {
                return Err("no files rendered".into());
            }
            let mut chosen = std::collections::BTreeSet::new();
            for (row, listed) in done.clip_list() {
                let owns = |p: &PathBuf| root.join(p);
                let left = owns(&row.media);
                if !files.contains(&left) {
                    continue;
                }
                pending.remove(&left);
                if let Some(right) = &row.right {
                    pending.remove(&owns(right));
                }
                next.loose.push(listed.clip.off_track());
                chosen.insert(row);
            }
            if !pending.is_empty() {
                return Err("could not identify all rendered files".into());
            }
            let span = self.span.clone();
            let selection = self.selection;
            self.refresh(next, self.path.clone(), pool)?;
            self.history.record(before);
            self.span = span;
            self.selection = selection;
            self.clip_list.chosen = chosen;
            return Ok(());
        }
        for (track, done) in next.tracks.iter_mut().zip(&done.tracks) {
            track.clips.clone_from(&done.clips);
        }
        let span = self.span.clone();
        let selection = self.selection.and_then(|(t, c)| {
            let all = &before.tracks.get(t)?.clips;
            let clip = all.get(c)?;
            Some((t, successor(clip, all, &next.tracks[t].clips, files)?))
        });
        self.refresh(next, self.path.clone(), pool)?;
        self.history.record(before);
        // The new clips stay selected for the next plug-in.
        self.span = span;
        self.selection = selection;
        Ok(())
    }
    fn replace_print(
        &mut self,
        done: &Session,
        mut before: Session,
        files: &[PathBuf],
        (t, c): (usize, usize),
        range: std::ops::Range<u64>,
    ) -> Result<()> {
        use brotools_engine::{open_audio, replace_wav};
        let no = "Select every unshared print from the last playlist render";
        let originals = &before.tracks[t].clips;
        let run = if files.len() > 1 {
            print_run(originals, &range).ok_or(no)?
        } else {
            vec![c]
        };
        if run.len() != files.len() || run.first() != Some(&c) {
            return Err(no.into());
        }
        let root = project_folder(&self.path)?;
        let groups = run
            .chunk_by(|&a, &b| originals[a].media == originals[b].media)
            .collect::<Vec<_>>();
        if groups.len() != self.suites.last_print.len() || self.history.is_open() {
            return Err(no.into());
        }
        if groups.len() > 1
            && (self.hosts.is_asking()
                || self.collection.is_some()
                || self.original.is_some()
                || self.unwritten.is_some())
        {
            return Err("Finish saving and use a native session for print sets".into());
        }
        let mut next = before.clone();
        let clips = &mut next.tracks[t].clips;
        clips.clone_from(&done.tracks[t].clips);
        let mut pending = files
            .iter()
            .map(PathBuf::as_path)
            .collect::<std::collections::BTreeSet<_>>();
        let mut prints = Vec::new();
        for (i, clip) in clips.iter().enumerate() {
            if let Some(file) = pending.take(root.join(&clip.media).as_path()) {
                prints.push((i, file));
            }
        }
        if !pending.is_empty()
            || prints.len() != run.len()
            || range.is_empty()
            || range.start < originals[c].start
        {
            return Err(no.into());
        }
        let index = prints[0].0;

        let check = |path: &std::path::Path| -> Result<_> {
            let meta = path.symlink_metadata()?;
            if !meta.is_file()
                || meta.permissions().readonly()
                || meta.len() > u64::from(u32::MAX) + 8
            {
                return Err("Overwrite requires a writable RIFF WAV print".into());
            }
            let reader = open_audio(path)?;
            Ok((reader.spec(), u64::from(reader.duration())))
        };
        let mut patches = Vec::new();
        let mut cursor = range.start;
        let mut rendered = prints.into_iter();
        for group in &groups {
            let old = &originals[group[0]];
            let source = root.join(&old.media);
            let digest = self.suites.last_print.get(&source).ok_or(no)?;
            if old.sha256.as_ref() != Some(digest)
                || old.right.is_some()
                || self.history.file_references(&before, &root, &source)? != group.len()
            {
                return Err(no.into());
            }
            if groups.len() > 1 {
                if source.parent().and_then(|dir| dir.parent()) != Some(root.as_path()) {
                    return Err(no.into());
                }
                for saved in self.saved.iter().chain(self.disk.iter()) {
                    if History::default().file_references(saved, &root, &source)? > 0 {
                        return Err(
                            "A saved session still needs this print set. Render new files first."
                                .into(),
                        );
                    }
                }
            }
            let (spec, total) = check(&source)?;
            let stride = u64::from(spec.channels) * u64::from(spec.bits_per_sample / 8);
            let data = |file: &std::path::Path, frames| -> Result<_> {
                let span = print_samples(std::fs::File::open(file)?, spec, frames)?;
                Ok(span.start as u64..span.end as u64)
            };
            let offset = old.offset.checked_add(cursor - old.start).ok_or(no)?;
            let mut parts = Vec::new();
            for &original in *group {
                let (i, printed) = rendered.next().ok_or(no)?;
                let prior = &originals[original];
                let new = &mut clips[i];
                let end = range
                    .end
                    .min(prior.start.checked_add(prior.frames).ok_or(no)?);
                if new.right.is_some()
                    || new.offset != 0
                    || new.start != cursor
                    || cursor < prior.start
                    || end <= cursor
                    || new.frames != end - cursor
                    || prior
                        .offset
                        .checked_add(prior.frames)
                        .is_none_or(|n| n > total)
                {
                    return Err(no.into());
                }
                if check(printed)? != (spec, new.frames) {
                    return Err("Overwrite requires the same channel and sample format".into());
                }
                let expected = done.tracks[t].clips[i].sha256.as_deref().ok_or(no)?;
                parts.push((printed, expected, data(printed, new.frames)?));
                new.offset = prior.offset.checked_add(cursor - prior.start).ok_or(no)?;
                new.media.clone_from(&old.media);
                cursor = end;
            }
            let at = data(&source, total)?.start + offset * stride;
            patches.push(brotools_engine::PrintPatch {
                path: source,
                known: digest.clone(),
                at,
                parts,
            });
        }
        if cursor != range.end {
            return Err(no.into());
        }
        let names = patches
            .iter()
            .map(|p| p.path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "Replace these files?\n{names}\nBackups will be kept. Undo plays the backups and leaves the replacements on disk. Earlier autosaves and other sessions may need relinking to the backups."
        );
        if picker::ask("Overwrite Files", prompt) != rfd::MessageDialogResult::Yes {
            self.status = "Overwrite cancelled".into();
            return Ok(());
        }
        let mut previous = None;
        let place = |updates: &[(PathBuf, String)]| -> Result<()> {
            // Only the selected clips and the two newly cut edges can refer
            // to these files. Move every old reference to its own backup.
            let identities = patches
                .iter()
                .zip(updates)
                .map(|(patch, (_, hash))| (patch.path.clone(), hash.clone()))
                .collect::<std::collections::BTreeMap<_, _>>();
            for part in &mut next.tracks[t].clips {
                if let Some(hash) = identities.get(&root.join(&part.media)) {
                    part.sha256 = Some(hash.clone());
                }
            }
            for (group, (backup, _)) in groups.iter().zip(updates) {
                let saved_media = backup.strip_prefix(&root).unwrap_or(backup);
                for &i in *group {
                    before.tracks[t].clips[i].media = saved_media.to_owned();
                }
            }
            // Never merge the worker cache. Its preview names become free again.
            let mut pool = self.pool.clone();
            for patch in &patches {
                pool.read(&patch.path, u64::MAX, &|| false)?;
            }
            previous = self.doc.replace(before.clone());
            self.refresh(next, self.path.clone(), pool)?;
            self.history.record(before);
            self.selection = Some((t, index));
            self.suites.last_print = identities;
            self.status = if updates.len() == 1 {
                format!(
                    "Overwrote {} · original at {}",
                    patches[0].path.display(),
                    updates[0].0.display()
                )
            } else {
                format!(
                    "Overwrote {} prints · originals in {}",
                    updates.len(),
                    updates[0].0.parent().unwrap_or(&updates[0].0).display()
                )
            };
            Ok(())
        };
        let result = if let [patch] = patches.as_slice() {
            let (backup, hash) = brotools_engine::replace_wav_parts(
                &patch.path,
                &patch.known,
                patch.at,
                &patch.parts,
            )?;
            place(&[(backup.clone(), hash.clone())]).map_err(|e| -> Box<dyn std::error::Error> {
                if replace_wav(&patch.path, &hash, &backup, &patch.known, None).is_ok() {
                    return format!("Placement failed ({e}). Restored the original file.").into();
                }
                format!(
                    "Placement and rollback failed ({e}). Original audio at {}",
                    backup.display()
                )
                .into()
            })
        } else {
            brotools_engine::replace_print_set(&patches, place)
        };
        if result.is_err() && previous.is_some() {
            if patches.iter().all(|patch| {
                brotools_engine::file_sha256(&patch.path).is_ok_and(|hash| hash == patch.known)
            }) {
                self.doc = previous;
            } else {
                self.suites.last_print.clear();
            }
        }
        result
    }
    /// The wait for a render.
    pub(super) fn audiosuite_progress(&mut self, ctx: &egui::Context) {
        let Some(work) = &self.suites.work else {
            return;
        };
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("audiosuite progress".into()).show(ctx, |ui| {
            ui.set_width(300.);
            ui.heading("Rendering…");
            ui.add(egui::ProgressBar::new(work.progress.done()).show_percentage());
            cancel |= ui.button("Cancel").clicked();
        });
        if cancel {
            work.progress.cancel();
        }
    }

    /// Every open window. Returns whether Space was pressed in one while a
    /// recording holds the session.
    pub(super) fn audiosuites(&mut self, ctx: &egui::Context, free: bool) -> bool {
        self.time_fit_window(ctx, free);
        let mut space = false;
        let mut n = 0;
        while n < self.suites.open.len() {
            let mut own = self.suites.open.remove(n);
            let mut act = None;
            let stays = self.audiosuite_viewport(ctx, &mut own, free, &mut act);
            if stays {
                self.suites.open.insert(n, own);
                n += 1;
            }
            if let Some(act) = act {
                space |= self.window_key(act, free);
            }
        }
        space
    }
    fn audiosuite_viewport(
        &mut self,
        ctx: &egui::Context,
        own: &mut Suite,
        free: bool,
        act: &mut Option<Action>,
    ) -> bool {
        let Some(size) = measured(&own.job.insert) else {
            return false;
        };
        let name = own.name();
        let title = format!("AudioSuite: {name}");
        let builder = egui::ViewportBuilder::default()
            .with_title(&title)
            .with_app_id("brotools")
            .with_inner_size(size)
            .with_min_inner_size(vec2(size.x, size.y.min(HEAD + 80. + FOOT)))
            .with_max_inner_size(vec2(size.x, 2_000.))
            .with_always_on_top();
        let id = egui::ViewportId::from_hash_of(("audiosuite", own.id));
        let Some(builder) = window::placed(ctx, id.0, size, builder) else {
            return true;
        };
        ctx.show_viewport_immediate(id, builder, |ctx, class| {
            if class == egui::ViewportClass::Embedded {
                let mut open = true;
                egui::Window::new(&title)
                    .id(egui::Id::new(("audiosuite", own.id)))
                    .open(&mut open)
                    .default_size(size)
                    .show(ctx, |ui| {
                        ui.add_enabled_ui(free, |ui| self.audiosuite(ui, own));
                    });
                return open;
            }
            start::tell_window(ctx);
            window::note_place(ctx, id.0, size);
            window::float_keys(ctx);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(BAR))
                .show(ctx, |ui| {
                    ui.add_enabled_ui(free, |ui| self.audiosuite(ui, own));
                });
            keypad::claim(ctx);
            *act = ctx.input_mut(window::tape_key);
            if act.is_none() && !ctx.wants_keyboard_input() {
                let place = window::place_key(ctx);
                *act = ctx.input(|i| {
                    if i.key_pressed(egui::Key::Space) {
                        Some(Action::Play)
                    } else if i.modifiers.command && i.key_pressed(egui::Key::Z) {
                        Some(Action::Undo(i.modifiers.shift))
                    } else {
                        place
                    }
                });
            }
            !ctx.input(|i| i.viewport().close_requested())
        })
    }
    /// The whole window.
    fn audiosuite(&mut self, ui: &mut egui::Ui, own: &mut Suite) {
        let Some(size) = measured(&own.job.insert) else {
            return;
        };
        let s = spec(&own.job.insert.plugin).filter(|_| own.job.insert.foreign.is_none());
        let (all, _) = ui.allocate_exact_size(
            vec2(size.x, ui.available_height().clamp(HEAD + FOOT, 2_000.)),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(all, 0., BAR);
        let mut asked = None;
        let keyed = match &own.job.insert.foreign {
            None => s.is_some_and(|s| s.keyed),
            Some(kept) => {
                let plugs = self.suites.plugs.as_ref();
                let hosting = plugs.and_then(|p| p.hosting(kept.instance));
                own.job.insert.key.is_some() || hosting.is_some_and(|h| h.key().is_some())
            }
        };
        self.audiosuite_head(ui, all.min, own, keyed, &mut asked);
        let foot = pos2(all.left(), all.bottom() - FOOT);
        let error = self.status.starts_with("Error");
        let mut body = Rect::from_min_max(all.min + vec2(0., HEAD), pos2(all.right(), foot.y));
        if error {
            body.max.y -= 18.;
            let place = Rect::from_min_max(body.left_bottom(), pos2(all.right(), foot.y));
            let p = ui.painter_at(place);
            let font = FontId::proportional(10.);
            let at = place.left_center() + vec2(6., 0.);
            p.text(at, Align2::LEFT_CENTER, &self.status, font, RED);
        }
        ui.painter().rect_filled(body, 0., SHADE);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body));
        inner.set_clip_rect(body.intersect(ui.clip_rect()));
        let rate = self.doc.as_ref().map_or(48_000, |d| d.sample_rate);
        let heard = self.suites.preview.as_ref().filter(|p| p.owner == own.id);
        let heard = heard.and_then(|p| p.play.as_ref()?.inserts.last()?.first()?.as_ref());
        let depth = heard.map_or(0., |l| l.take_reduction());
        let mut settled = None;
        egui::ScrollArea::vertical()
            .id_salt(("audiosuite", own.id))
            .auto_shrink(false)
            .show(&mut inner, |ui| match s {
                Some(s) => settled = sized(s).0.show(ui, s, &mut own.job.insert, depth, rate),
                None => {
                    hosts::sliders(ui, &mut own.job.insert, self.suites.plugs.as_ref());
                }
            });
        if let Some((p, value)) = settled {
            own.job.insert.set(p, value);
        }
        self.audiosuite_foot(ui, foot, own, &mut asked);
        self.follow_preview(own);
        match asked {
            Some(Ask::Render) => {
                if let Err(e) = self.begin_audiosuite(own, false) {
                    self.refused(Action::AudioSuite(own.id), e);
                }
            }
            Some(Ask::Preview) => {
                let plays = self.suites.preview.as_ref();
                if plays.is_some_and(|p| p.owner == own.id) {
                    self.quiet_audiosuite();
                } else {
                    self.workspace.void();
                    if let Err(e) = self.begin_audiosuite(own, true) {
                        self.status = format!("Error · {e}");
                    }
                }
            }
            Some(Ask::Plugin(s)) => own.load(s),
            Some(Ask::Target) => {
                own.target = !own.target;
                if own.target {
                    self.suites.open.iter_mut().for_each(|s| s.target = false);
                }
            }
            None => {}
        }
    }
    /// Controls reach a playing preview at once. What cannot starts it again,
    /// and a reversed one, which has to be printed, ends.
    fn follow_preview(&mut self, own: &Suite) {
        let at = self.audiosuite_target();
        let Some(preview) = self.suites.preview.as_mut() else {
            return;
        };
        if preview.owner != own.id {
            return;
        }
        let now = own.order(preview.doc.sample_rate);
        if let (Some(plugs), Some(kept)) = (&self.suites.plugs, &now.insert.foreign)
            && (plugs.is_opening(kept.instance)
                || !plugs.fits(kept.instance, now.insert.key.is_some()))
        {
            // What plays goes on until the one with the other settings is there.
            return;
        }
        // One of others was opened again, as it has another delay by now.
        if let (Some((played, ring)), Some(plugs), Some(kept)) =
            (&mut preview.other, &self.suites.plugs, &now.insert.foreign)
            && let Some(hosting) = plugs.hosting(kept.instance)
        {
            let rate = preview.doc.sample_rate;
            let kept = (kept, now.insert.key.is_some());
            let there = hosted(plugs, kept, rate, Use::Play, &Progress::default());
            let mut anew = there != *played;
            let tail = hosting.rings();
            if tail > *ring && now == preview.job {
                *ring = tail;
                let long = preview.doc.minimum_frames;
                let mut live = now.clone();
                live.insert.outside = Some(Hosted(Arc::new(Rings(there, tail))));
                if let (Ok(at), Some(doc)) = (at, &self.doc) {
                    let (nowhere, quick) = (std::path::Path::new(""), Progress::default());
                    let pool = &mut self.pool;
                    let made = live.preview_at(doc, &self.path, pool, &at, nowhere, &quick);
                    if made.is_ok_and(|m| m.0.minimum_frames != long) {
                        (anew, self.suites.ring) = (true, tail);
                    }
                }
            }
            if anew {
                self.quiet_audiosuite();
                if let Err(e) = self.begin_audiosuite(own, true) {
                    self.status = format!("Error · {e}");
                }
                return;
            }
        }
        if now != preview.job {
            let structural = |a: &Insert, b: &Insert| {
                let all = spec(&a.plugin).map_or(&[][..], |s| s.params);
                let mut moved = all.iter().filter(|p| p.structural);
                let kind = |i: &Insert| {
                    let own = i.foreign.as_ref();
                    own.map(|f| (f.format.clone(), f.id.clone(), f.instance))
                };
                let same = a.plugin == b.plugin && a.key == b.key && kind(a) == kind(b);
                !same || moved.any(|p| a.value(p) != b.value(p))
            };
            let fresh = structural(&now.insert, &preview.job.insert);
            let same = AudioSuite {
                insert: preview.job.insert.clone(),
                ..now.clone()
            } == preview.job;
            if now.reverse || !same || fresh {
                let again = !now.reverse;
                self.quiet_audiosuite();
                if !again {
                    self.status = "Press Preview to hear the new settings".into();
                } else if let Err(e) = self.begin_audiosuite(own, true) {
                    self.status = format!("Error · {e}");
                }
                return;
            }
            preview.job = now;
        }
        let last = preview.doc.tracks.len() - 1;
        if let Some(play) = &preview.play {
            for (n, track) in turned(&preview.doc, own.job.reverse, own.bypass) {
                play.mixer.set(n, &track);
            }
            let mut bus = preview.doc.tracks[last].clone();
            bus.gain *= 10f32.powf(own.volume / 20.);
            play.mixer.set(last, &bus);
            if let Some(Some(live)) = play.inserts[last].first() {
                let mut insert = own.job.insert.clone();
                insert.bypass = own.bypass || own.job.reverse;
                live.update(&insert);
            }
        }
    }
    fn audiosuite_head(
        &mut self,
        ui: &mut egui::Ui,
        o: Pos2,
        own: &mut Suite,
        keyed: bool,
        asked: &mut Option<Ask>,
    ) {
        let whole = Rect::from_min_size(o, vec2(WIDE, HEAD));
        ui.painter().rect_filled(whole, 0., BAR);
        let bar = Rect::from_min_size(o, vec2(WIDE, 16.));
        ui.painter().rect_filled(bar, 0., SHADE);
        for (left, words) in [(5., "Selection"), (305., "Preset")] {
            let at = o + vec2(left, 9.);
            text(ui, at, Align2::LEFT_CENTER, 10., LABEL, words);
        }
        for x in [300., 428.] {
            divider(ui, o.x + x, o.y + 1. ..=o.y + 59.);
        }
        let press = plate(
            ui,
            at(o, 20., 4., 17., 125.),
            "Plugin selector",
            &own.name(),
            true,
        );
        egui::Popup::menu(&press).show(|ui| {
            if let Some(s) = choose(ui) {
                *asked = Some(Ask::Plugin(s));
            }
        });
        let press = plate(
            ui,
            at(o, 20., 133., 17., 64.),
            "Selection Reference",
            "playlist",
            true,
        );
        egui::Popup::menu(&press.on_hover_text("Selection Reference")).show(|ui| {
            _ = ui.selectable_label(true, "playlist");
            ui.add_enabled(false, egui::Button::new("clip list"));
        });
        let place = at(o, 20., 200., 17., 98.);
        let help = "Use Processed Output In Playlist";
        let look = Key::new("USE IN PLAYLIST", help).lit(own.playlist, PICKED);
        if word(ui, place, look).clicked() {
            own.playlist = !own.playlist;
        }

        let files = if own.overwrite {
            "overwrite files"
        } else {
            match own.job.files {
                Files::Individual => "create individual files",
                Files::Continuous => "create continuous file",
            }
        };
        let press = plate(
            ui,
            at(o, 38., 4., 17., 125.),
            "Processing Output Mode",
            files,
            true,
        );
        egui::Popup::menu(&press.on_hover_text("Processing Output Mode")).show(|ui| {
            if ui
                .selectable_label(own.overwrite, "overwrite files")
                .clicked()
            {
                own.overwrite = true;
                own.playlist = true;
                own.job.files = Files::Individual;
                own.job.pass = Pass::ClipByClip;
                own.whole = false;
                own.handle = 0.;
            }
            if ui
                .selectable_label(
                    !own.overwrite && own.job.files == Files::Individual,
                    "create individual files",
                )
                .clicked()
            {
                own.overwrite = false;
                own.job.files = Files::Individual;
            }
            if ui
                .selectable_label(
                    !own.overwrite && own.job.files == Files::Continuous,
                    "create continuous file",
                )
                .clicked()
            {
                own.overwrite = false;
                own.job.files = Files::Continuous;
            }
        });
        let pass = match own.job.pass {
            Pass::ClipByClip => "clip by clip",
            Pass::Selection => "entire selection",
            Pass::Offline(command) => command.title(),
        };
        let press = plate(
            ui,
            at(o, 38., 133., 17., 165.),
            "Processing Input Mode",
            pass,
            true,
        );
        egui::Popup::menu(&press.on_hover_text("Processing Input Mode")).show(|ui| {
            ui.selectable_value(&mut own.job.pass, Pass::ClipByClip, "clip by clip");
            ui.selectable_value(&mut own.job.pass, Pass::Selection, "entire selection");
        });
        let mode = |multi| {
            if multi {
                "multi-input mode"
            } else {
                "mono mode"
            }
        };
        let place = at(o, 63., 5., 17., 125.);
        let press = plate(ui, place, "input mode", mode(own.job.multi), true);
        egui::Popup::menu(&press).show(|ui| {
            for multi in [false, true] {
                ui.selectable_value(&mut own.job.multi, multi, mode(multi));
            }
        });
        if keyed {
            self.audiosuite_key(ui, o, own);
        }
        self.audiosuite_presets(ui, o, own);
        // Lit while the menu changes this window.
        let look = Key::new("T", "Target button").lit(own.target, RED);
        if word(ui, at(o, 19., 432., 17., 17.), look).clicked() {
            *asked = Some(Ask::Target);
        }
    }
    /// The tracks that a key input can listen to.
    pub(super) fn key_names(&self) -> Vec<String> {
        let tracks = self.doc.iter();
        let tracks = tracks.flat_map(|d| d.rows().map(|i| &d.tracks[i]));
        let audio = tracks.filter(|t| t.midi.is_none() && !t.routing.auxiliary);
        audio.map(|t| t.name.clone()).collect()
    }
    fn audiosuite_key(&self, ui: &mut egui::Ui, o: Pos2, own: &mut Suite) {
        text(
            ui,
            o + vec2(147., 72.),
            Align2::CENTER_CENTER,
            8.,
            LABEL,
            "KEY",
        );
        let key = &mut own.job.insert.key;
        let names = self.key_names();
        if key.as_ref().is_some_and(|k| !names.contains(k)) {
            *key = None;
        }
        let shown = key.clone().unwrap_or("none".into());
        let press = plate(ui, at(o, 63., 161., 17., 137.), "key input", &shown, true);
        egui::Popup::menu(&press).show(|ui| {
            ui.selectable_value(key, None, "none");
            if names.is_empty() {
                ui.add_enabled(false, egui::Button::new("no tracks available"));
            }
            for name in names {
                ui.selectable_value(key, Some(name.clone()), name);
            }
        });
    }
    fn audiosuite_presets(&mut self, ui: &mut egui::Ui, o: Pos2, own: &mut Suite) {
        let place = at(o, 3., 410., 12., 12.);
        let menu = ui.interact(place, ui.id().with("settings menu"), egui::Sense::click());
        menu.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Settings Menu")
        });
        icons::mark(ui, place, "menu-round", LABEL);
        egui::Popup::menu(&menu.on_hover_text("Settings Menu")).show(|ui| {
            for name in ["Save Settings", "Save Settings As…"] {
                ui.add_enabled(false, egui::Button::new(name));
            }
            ui.separator();
            if ui.button("Copy Settings").clicked() {
                self.suites.copied = Some(own.job.insert.clone());
            }
            let kind = |i: &Insert| {
                let own = i.foreign.as_ref();
                (
                    i.plugin.clone(),
                    own.map(|f| (f.format.clone(), f.id.clone())),
                )
            };
            let held = self.suites.copied.as_ref();
            let held = held.filter(|c| kind(c) == kind(&own.job.insert));
            let paste = egui::Button::new("Paste Settings");
            if ui.add_enabled(held.is_some(), paste).clicked()
                && let Some(held) = held
            {
                own.take(held);
                own.aside = None;
            }
            ui.separator();
            if ui.button("Import Settings…").clicked() {
                ui.close();
                let mut extensions = vec![presets::ENDING];
                if let Some(ext) = own
                    .job
                    .insert
                    .foreign
                    .as_ref()
                    .and_then(host_presets::ending)
                {
                    extensions.push(ext);
                }
                let dialog = FileDialog::new()
                    .add_filter("Plug-in settings", &extensions)
                    .set_title("Import Settings");
                if let Some(path) = dialog.pick_file() {
                    self.status = match own.import_settings(&path) {
                        Ok(()) => format!("Imported settings for {}", own.name()),
                        Err(e) => format!("Error · {e}"),
                    };
                }
            }
        });
        let changed = own.is_changed();
        let place = at(o, 20., 304., 17., 121.);
        let press = plate(ui, place, "preset", "<factory default>", changed);
        egui::Popup::menu(&press).show(|ui| {
            if ui.selectable_label(!changed, "<factory default>").clicked() {
                own.take(&own.factory());
                own.aside = None;
            }
        });
        for (left, wide, sign, help) in [
            (304., 11., "−", "Previous setting"),
            (315., 11., "+", "Next setting"),
            (326., 17., "…", "Plugin Settings select"),
        ] {
            let look = Key::new(sign, help).enabled(false);
            word(ui, at(o, 38., left, 17., wide), look);
        }
        // Moving a control while comparing starts from the saved settings.
        if own.aside.is_some() && changed {
            own.aside = None;
        }
        let ready = changed || own.aside.is_some();
        let look = Key::new("COMPARE", "").lit(own.aside.is_some(), PICKED);
        if word(ui, at(o, 38., 344., 17., 81.), look.enabled(ready)).clicked() {
            match own.aside.take() {
                Some(held) => own.take(&held),
                None => {
                    own.aside = Some(own.job.insert.clone());
                    own.take(&own.factory());
                }
            }
        }
    }
    fn audiosuite_foot(
        &mut self,
        ui: &mut egui::Ui,
        o: Pos2,
        own: &mut Suite,
        asked: &mut Option<Ask>,
    ) {
        let whole = Rect::from_min_size(o, vec2(WIDE, FOOT));
        ui.painter().rect_filled(whole, 0., BAR);
        ui.painter()
            .hline(whole.x_range(), o.y, Stroke::new(1_f32, EDGE));
        let preview = self.suites.preview.as_ref().filter(|p| p.owner == own.id);
        let look = Key::new("PREVIEW", "Preview Processing").lit(preview.is_some(), PICKED);
        if word(ui, at(o, 8., 4., 17., 50.), look).clicked() {
            *asked = Some(Ask::Preview);
        }
        let amber = C::from_rgb(214, 132, 32);
        let look = Key::new("BYPASS", "").lit(own.bypass, amber);
        if word(ui, at(o, 8., 56., 17., 49.), look).clicked() {
            own.bypass = !own.bypass;
        }
        let place = at(o, 9., 107., 17., 31.);
        well(ui, place);
        let press = ui.interact(place, ui.id().with("volume"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Preview Volume")
        });
        let words = format!("{:.1}", own.volume);
        text(
            ui,
            place.center(),
            Align2::CENTER_CENTER,
            10.,
            NUMBER,
            &words,
        );
        egui::Popup::menu(&press.on_hover_text("Preview Volume"))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let fader = egui::Slider::new(&mut own.volume, -60.0..=12.)
                    .vertical()
                    .suffix(" dB");
                ui.add(fader);
            });
        let place = at(o, 10., 141., 15., 62.);
        well(ui, place);
        let levels = preview.map_or([0.; 2], |p| p.levels);
        for (n, level) in levels.into_iter().enumerate() {
            let lane = Rect::from_min_size(place.min + vec2(1., 1. + 7. * n as f32), vec2(60., 6.));
            // Sixty decibels from end to end.
            let part = (1. + 20. * level.max(1e-6).log10() / 60.).clamp(0., 1.);
            let color = if level >= 1. { RED } else { NUMBER };
            let bar = lane.with_max_x(lane.left() + lane.width() * part);
            ui.painter().rect_filled(bar, 0., color);
        }
        if own.reverses() {
            let help = "Reverse the selection, process it and reverse it again";
            let look = Key::new("REVERSE", help).lit(own.job.reverse, PICKED);
            if word(ui, at(o, 8., 208., 17., 52.), look).clicked() {
                own.job.reverse = !own.job.reverse;
            }
        }
        let can = own.has_whole() && !own.overwrite;
        let look = Key::new("WHOLE FILE", "Enable Whole File Processing");
        let look = look.lit(own.whole && can, PICKED).enabled(can);
        if word(ui, at(o, 8., 264., 17., 70.), look).clicked() {
            own.whole = !own.whole;
        }
        let place = at(o, 8., 337., 17., 46.);
        well(ui, place);
        let on = !own.overwrite && own.has_handles() && !(own.whole && can);
        let field = egui::DragValue::new(&mut own.handle)
            .range(0.0..=MAX_HANDLE)
            .speed(0.02)
            .fixed_decimals(2);
        ui.scope(|ui| {
            ui.style_mut().override_font_id = Some(FontId::proportional(10.));
            ui.spacing_mut().button_padding = vec2(2., 0.);
            ui.spacing_mut().interact_size = place.size();
            ui.visuals_mut().override_text_color = Some(if on { NUMBER } else { NUMBER_DIM });
            ui.add_enabled_ui(on, |ui| {
                ui.put(place, field)
                    .on_hover_text("Processing Handle Length in Seconds");
            });
        });
        if word(ui, at(o, 8., 387., 17., 61.), Key::new("RENDER", "")).clicked() {
            *asked = Some(Ask::Render);
        }
    }
}
impl Work {
    fn join(mut self) -> (std::result::Result<Done, String>, Session, PathBuf) {
        // Dropping cancels, which no longer matters.
        let idle = thread::spawn(|| Err(String::new()));
        let own = std::mem::replace(&mut self.thread, idle);
        let done = own.join();
        let done = done.unwrap_or_else(|_| Err("The render stopped unexpectedly.".into()));
        (done, self.before.clone(), self.path.clone())
    }
}

/// A place inside the window: top, left, height, width.
fn at(o: Pos2, top: f32, left: f32, high: f32, wide: f32) -> Rect {
    Rect::from_min_size(o + vec2(left, top), vec2(wide, high))
}
/// A button with its name on it.
fn word(ui: &mut egui::Ui, place: Rect, look: Key<'_>) -> egui::Response {
    let press = key(ui, place, look);
    let ink = match look.enabled {
        true => C::from_gray(225),
        false => LABEL.gamma_multiply(0.6),
    };
    text(
        ui,
        place.center(),
        Align2::CENTER_CENTER,
        9.,
        ink,
        look.name,
    );
    press
}
/// A dark plate with words and a triangle. Changed presets lean over.
fn plate(ui: &mut egui::Ui, place: Rect, name: &str, words: &str, on: bool) -> egui::Response {
    let press = ui.interact(place, ui.id().with(name), egui::Sense::click());
    press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name));
    let face = if press.hovered() { FACE } else { EDGE };
    let p = ui.painter();
    p.rect_filled(place, 2., face);
    p.rect_stroke(
        place,
        2.,
        Stroke::new(1_f32, EDGE),
        egui::StrokeKind::Outside,
    );
    let room = place.with_max_x(place.right() - 11.);
    let format = egui::TextFormat {
        font_id: FontId::proportional(10.),
        color: C::from_gray(225),
        italics: name == "preset" && on,
        ..Default::default()
    };
    let line = egui::text::LayoutJob::single_section(words.to_owned(), format);
    let line = p.layout_job(line);
    let top = room.center().y - line.size().y / 2.;
    ui.painter_at(room)
        .galley(pos2(room.left() + 4., top), line, C::WHITE);
    let arrow = place.with_min_x(place.right() - 10.);
    icons::mark(ui, arrow, "dropdown-small", LABEL);
    press
}

#[cfg(test)]
#[path = "audiosuite_tests.rs"]
mod tests;
#[cfg(test)]
impl Studio {
    /// A render that is over, but not yet noticed.
    pub(super) fn pretend_render(&mut self) {
        let thread = thread::spawn(|| Err("nothing to render".into()));
        while !thread.is_finished() {
            thread::yield_now();
        }
        self.suites.work = Some(Work {
            thread,
            progress: Default::default(),
            before: self.doc.clone().unwrap(),
            path: self.path.clone(),
            taken: Default::default(),
        });
    }
}
