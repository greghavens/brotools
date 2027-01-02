//! The Workspace browser: folders with their audio files and sessions, searched on a
//! thread of its own. It only reads, but for copies of files that a session takes in.
use super::*;
use crate::desktop::tracks::{list_head, row};
use brotools_engine::{
    Clip, History, Mixer, NewFile, Noted, Quality, Session, Track, Watch, convert_file, discard,
    file_sha256, frames_at,
};
use egui::{Key, Modifiers};
use skin::*;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::{atomic::AtomicBool, mpsc},
    time::SystemTime,
};

/// The most files that are listed, and that a search looks at on its way to them.
const MOST: usize = 10_000;
const VISITS: usize = 1_000_000;
/// How far below a folder a search goes.
const DEPTH: usize = 32;
/// A waveform in the list has so many columns.
const COLUMNS: usize = 80;
/// Source length representable by the audio reader. Disk pages keep
/// preview memory independent of the length of the decoded samples.
const LONGEST: u64 = u32::MAX as u64;
const PLACES: f32 = 130.;
const ROW: f32 = 16.;
/// A search has so many rows at most.
const LINES: usize = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Folder,
    Audio(&'static str),
    Session(&'static str),
}
impl Kind {
    fn of(path: &Path) -> Option<Self> {
        let end = path.extension()?.to_str()?.to_lowercase();
        Some(match end.as_str() {
            "wav" | "bwf" => Self::Audio("WAV File"),
            "aif" | "aiff" | "aifc" => Self::Audio("AIFF File"),
            "flac" => Self::Audio("FLAC File"),
            "mp3" => Self::Audio("MP3 File"),
            "brotools" => Self::Session("Bro Tools Session"),
            "ptx" => Self::Session("PTX Session"),
            "aaf" => Self::Session("AAF Sequence"),
            end if end == templates::SUFFIX => Self::Session("Session Template"),
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Audio(name) | Self::Session(name) => name,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
struct Facts {
    frames: u64,
    rate: u32,
    bits: u16,
    channels: u16,
}
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) enum Field {
    #[default]
    Name,
    Kind,
    Length,
    Rate,
    Depth,
    Channels,
    Date,
    Tags,
}
/// The columns behind the name, and how wide they are.
const FIELDS: [(Field, &str, f32); 8] = [
    (Field::Name, "Name", 0.),
    (Field::Kind, "Kind", 104.),
    (Field::Length, "Length", 58.),
    (Field::Rate, "Sample Rate", 68.),
    (Field::Depth, "Bit Depth", 54.),
    (Field::Channels, "Channels", 52.),
    (Field::Date, "Date Modified", 100.),
    (Field::Tags, "Tags", 90.),
];
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) enum How {
    #[default]
    Contains,
    Lacks,
    Begins,
    Is,
    AtLeast,
    AtMost,
}
const HOWS: [(How, &str); 6] = [
    (How::Contains, "Contains"),
    (How::Lacks, "Does Not Contain"),
    (How::Begins, "Starts With"),
    (How::Is, "Is"),
    (How::AtLeast, "Is At Least"),
    (How::AtMost, "Is At Most"),
];
#[derive(Clone, PartialEq, Debug)]
struct Entry {
    path: PathBuf,
    name: String,
    kind: Kind,
    date: String,
    changed: Option<SystemTime>,
    /// None for all but audio that can be read.
    facts: Option<Facts>,
    tags: String,
}
/// Minutes and seconds.
fn length(seconds: f64) -> String {
    let all = seconds as u64;
    format!("{}:{:02}", all / 60, all % 60)
}
impl Entry {
    fn new(path: PathBuf, kind: Kind, meta: &std::fs::Metadata) -> Self {
        let changed = meta.modified().ok();
        let date = changed.map(|at| {
            let at = chrono::DateTime::<chrono::Local>::from(at);
            at.format("%Y-%m-%d %H:%M").to_string()
        });
        Self {
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            kind,
            date: date.unwrap_or_default(),
            changed,
            facts: None,
            tags: String::new(),
            path,
        }
    }
    fn number(&self, field: Field) -> Option<f64> {
        let facts = self.facts?;
        Some(match field {
            Field::Length => facts.frames as f64 / f64::from(facts.rate.max(1)),
            Field::Rate => facts.rate.into(),
            // An MP3 is not made of whole numbers.
            Field::Depth if self.kind == Kind::Audio("MP3 File") => return None,
            Field::Depth => facts.bits.into(),
            Field::Channels => facts.channels.into(),
            Field::Name | Field::Kind | Field::Date | Field::Tags => return None,
        })
    }
    fn text(&self, field: Field) -> String {
        match (field, self.number(field)) {
            (Field::Name, _) => self.name.clone(),
            (Field::Tags, _) => self.tags.clone(),
            (Field::Kind, _) => self.kind.name().into(),
            (Field::Date, _) => self.date.clone(),
            (Field::Length, Some(n)) => length(n),
            (_, Some(n)) => n.to_string(),
            (_, None) => String::new(),
        }
    }
    fn order(&self, other: &Self, field: Field) -> Ordering {
        match field {
            Field::Name => Ordering::Equal,
            Field::Tags => self.tags.cmp(&other.tags),
            Field::Kind => self.kind.name().cmp(other.kind.name()),
            Field::Date => self.changed.cmp(&other.changed),
            _ => {
                let of = |e: &Self| e.number(field).unwrap_or(-1.);
                of(self).total_cmp(&of(other))
            }
        }
    }
}
#[derive(Clone, PartialEq, Debug)]
struct Sought {
    field: Field,
    how: How,
    word: String,
}
impl Sought {
    /// What was typed, as the column counts.
    fn number(&self) -> Option<f64> {
        let word = self.word.as_str();
        match self.field {
            Field::Length => word
                .split(':')
                .try_fold(0., |all, part| Some(all * 60. + part.parse::<f64>().ok()?)),
            Field::Rate => word
                .parse()
                .ok()
                .map(|n: f64| if n < 1_000. { n * 1_000. } else { n }),
            _ => word.parse().ok(),
        }
    }
    fn holds(&self, entry: &Entry) -> bool {
        let text = entry.text(self.field).to_lowercase();
        let word = self.word.as_str();
        match self.how {
            How::Contains => return text.contains(word),
            How::Lacks => return !text.contains(word),
            How::Begins => return text.starts_with(word),
            How::Is | How::AtLeast | How::AtMost => {}
        }
        let own = match self.field {
            // A day or a month is enough.
            Field::Date => text.get(..word.len()).map(|own| own.cmp(word)),
            Field::Name | Field::Kind | Field::Tags => Some(text.as_str().cmp(word)),
            field => {
                let whole = |n: f64| if field == Field::Length { n.floor() } else { n };
                let both = entry.number(field).zip(self.number());
                both.map(|(own, word)| whole(own).total_cmp(&whole(word)))
            }
        };
        own.is_some_and(|own| match self.how {
            How::AtLeast => own.is_ge(),
            How::AtMost => own.is_le(),
            _ => own.is_eq(),
        })
    }
}
/// One row of a search, as it is typed.
#[derive(Clone, PartialEq, Debug, Default)]
struct Line {
    field: Field,
    how: How,
    word: String,
}
/// What the rows ask for that have a word: all of it, or any.
#[derive(Clone, PartialEq, Debug)]
struct Search {
    lines: Vec<Sought>,
    any: bool,
}
impl Search {
    fn new(lines: &[Line], any: bool) -> Option<Self> {
        let sought = |l: &Line| Sought {
            field: l.field,
            how: l.how,
            word: l.word.trim().to_lowercase(),
        };
        let lines = lines.iter().map(sought).filter(|s| !s.word.is_empty());
        let lines = lines.collect::<Vec<_>>();
        (!lines.is_empty()).then_some(Self { lines, any })
    }
    fn holds(&self, entry: &Entry) -> bool {
        match self.any {
            true => self.lines.iter().any(|l| l.holds(entry)),
            false => self.lines.iter().all(|l| l.holds(entry)),
        }
    }
    /// Whether it is out already by what needs no look into the file.
    fn rules_out(&self, entry: &Entry) -> bool {
        let early = |s: &&Sought| {
            matches!(
                s.field,
                Field::Name | Field::Kind | Field::Date | Field::Tags
            )
        };
        match self.any {
            true => self.lines.iter().all(|l| early(&l) && !l.holds(entry)),
            false => self.lines.iter().filter(early).any(|l| !l.holds(entry)),
        }
    }
}
enum Found {
    Some(Vec<Entry>),
    /// Nothing more comes. Tells what is missing.
    End(String),
}
/// Lists a folder, or looks for files in it and below it. Links to folders are not
/// followed below it, so nothing goes in circles.
fn scan(
    tags: &SoundTags,
    folder: PathBuf,
    sought: Option<Search>,
    stop: &AtomicBool,
    out: &mpsc::Sender<Found>,
) {
    let (mut found, mut count, mut visits) = (Vec::new(), 0, 0);
    let mut sent = Instant::now();
    let mut told = String::new();
    let mut left = vec![(folder, 0)];
    'all: while let Some((folder, depth)) = left.pop() {
        if stop.load(Relaxed) {
            return;
        }
        let all = match std::fs::read_dir(&folder) {
            Ok(all) => all,
            Err(e) if depth == 0 => {
                told = format!("{}: {e}", folder.display());
                break;
            }
            // Folders of others are passed over.
            Err(_) => continue,
        };
        for one in all {
            visits += 1;
            if stop.load(Relaxed) {
                return;
            }
            if count == MOST || visits > VISITS {
                told = format!("Only {count} files are listed. Choose a smaller folder.");
                break 'all;
            }
            let Ok(one) = one else { continue };
            let path = one.path();
            let link = one.file_type().is_ok_and(|t| t.is_symlink());
            if one.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            let kind = match meta.is_dir() {
                true if sought.is_some() => {
                    if !link && depth < DEPTH {
                        left.push((path, depth + 1));
                    }
                    continue;
                }
                true => Kind::Folder,
                false => match Kind::of(&path).filter(|_| meta.is_file()) {
                    Some(kind) => kind,
                    None => continue,
                },
            };
            let mut entry = Entry::new(path, kind, &meta);
            if matches!(kind, Kind::Audio(_))
                && let Some(value) = tags.get(&entry.path)
            {
                entry.tags.clone_from(value);
            }
            if sought.as_ref().is_some_and(|s| s.rules_out(&entry)) {
                continue;
            }
            if let Kind::Audio(_) = kind {
                let stop = || stop.load(Relaxed);
                let read = brotools_engine::learn(&entry.path, &stop)
                    .and_then(|()| brotools_engine::inspect_wav(&entry.path));
                entry.facts = read.ok().map(|(spec, frames)| Facts {
                    frames,
                    rate: spec.sample_rate,
                    bits: spec.bits_per_sample,
                    channels: spec.channels,
                });
            }
            if sought.as_ref().is_some_and(|s| !s.holds(&entry)) {
                continue;
            }
            count += 1;
            found.push(entry);
            if sent.elapsed() > Duration::from_millis(100) {
                sent = Instant::now();
                if out.send(Found::Some(std::mem::take(&mut found))).is_err() {
                    return;
                }
            }
        }
    }
    let _ = out.send(Found::Some(found));
    let _ = out.send(Found::End(told));
}
/// The start of every volume that is there, and the folder of the user.
fn volumes() -> Vec<(String, PathBuf)> {
    let mut all = Vec::new();
    if let Some(home) = std::env::home_dir() {
        all.push(("Home".to_owned(), home));
    }
    if cfg!(windows) {
        let drives = ('A'..='Z').map(|d| (format!("{d}:"), PathBuf::from(format!("{d}:\\"))));
        all.extend(drives.filter(|d| d.1.is_dir()));
        return all;
    }
    all.push(("System".into(), "/".into()));
    let user = std::env::var("USER").unwrap_or_default();
    let mounts = match cfg!(target_os = "macos") {
        true => vec!["/Volumes".into()],
        false => vec![
            format!("/run/media/{user}"),
            format!("/media/{user}"),
            "/mnt".into(),
        ],
    };
    for folder in mounts {
        let inside = std::fs::read_dir(folder).into_iter().flatten().flatten();
        all.extend(inside.take(100).map(|one| {
            let name = one.file_name().to_string_lossy().into_owned();
            (name, one.path())
        }));
    }
    all
}
/// A thread that ends when nobody waits for it any more.
struct Job<T> {
    stop: Arc<AtomicBool>,
    from: mpsc::Receiver<T>,
}
impl<T: Send + 'static> Job<T> {
    fn new(work: impl FnOnce(&AtomicBool, &mpsc::Sender<T>) + Send + 'static) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (to, from) = mpsc::channel();
        let own = stop.clone();
        thread::Builder::new()
            .name("workspace".into())
            .spawn(move || work(&own, &to))?;
        Ok(Self { stop, from })
    }
}
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
type Outline = Vec<[f32; 2]>;
/// What plays one file, for how many seconds, and its strip.
/// A converted copy lies in the folder, for as long as it is played.
type Loaded = std::result::Result<(Player, f64, Track, Option<tempfile::TempDir>), String>;

/// How files are played from here.
struct Preview {
    gain: f32,
    looping: bool,
    /// One is heard as soon as it is selected.
    auto: bool,
    /// The space bar is for the files while a browser is in front.
    space: bool,
}
impl Default for Preview {
    fn default() -> Self {
        Self {
            gain: 1.,
            looping: false,
            auto: false,
            space: false,
        }
    }
}
impl Preview {
    fn prepare(&self, player: &mut Player) -> Result<()> {
        if self.looping {
            player.set_loop(Some(0..player.end()))?;
        }
        Ok(())
    }
}
/// One that is heard, with the fader that it goes through.
struct Heard {
    path: PathBuf,
    ctrl: Arc<Control>,
    mixer: Mixer,
    strip: Track,
    _aside: Option<tempfile::TempDir>,
}
impl Heard {
    fn fade(&mut self, gain: f32) {
        self.strip.gain = gain;
        self.mixer.fade(0, &self.strip);
    }
}
/// Files on their way into the folder of the session, and where their clips go then: on
/// this track, or on new ones, at a time, or to the Clip List alone.
struct Copying {
    job: thread::JoinHandle<std::result::Result<Brought, String>>,
    watch: Arc<Watch>,
    held: clip_list::Held,
    to: Landing,
}
pub(super) type Landing = Option<(Option<usize>, u64)>;
/// Clips of copies that were read and checked.
struct Brought {
    clips: Vec<(Clip, bool)>,
    files: Vec<NewFile>,
    pool: MediaPool,
}
/// The part of a copy that reads and writes. Only what was made here goes again if any of
/// it fails.
fn bring(
    one: &Session,
    held: &clip_list::Held,
    (copies, quality): (bool, Quality),
    (path, folder): (&Path, &Path),
    needed: &HashSet<PathBuf>,
    mut pool: MediaPool,
    watch: &Watch,
) -> Result<Brought> {
    std::fs::create_dir_all(folder)?;
    let wanted = one.loose.iter().map(|c| c.media.clone());
    // The others can stay where they are.
    let other = |media: &PathBuf| {
        let file = path.with_file_name(media);
        let form = brotools_engine::glance(&file);
        form.is_ok_and(|f| f.0 != one.sample_rate) || rates::is_packed(&file)
    };
    let wanted = wanted.filter(|m| copies || other(m)).collect();
    let reserved = History::resolved(needed);
    let to = (&reserved, watch);
    let convert = Some((None, quality));
    let made = one.fetch_converted((path, path), &wanted, Some(folder), to, convert)?;
    let mut check = || -> Result<_> {
        if let Some((file, why)) = made.missing.iter().next() {
            return Err(format!("{}: {why}", file.display()).into());
        }
        held.seen.iter().try_for_each(Noted::check)?;
        let mut clips = Vec::new();
        for ((old, wide), new) in held.clips.iter().zip(&made.session.loose) {
            watch.go_on()?;
            let (name, mut new) = (old.listed_name(), new.clone());
            let file = path.with_file_name(&new.media);
            let frames = brotools_engine::inspect_wav(&file)?.1;
            if frames != old.frames || new.is_wide(path)? != *wide {
                return Err(format!("{name} was changed meanwhile").into());
            }
            let identity = match new.sha256.take() {
                Some(known) => known,
                None => file_sha256(&file)?,
            };
            pool.bring(&file, one.sample_rate, &identity)?;
            new.sha256 = Some(identity);
            // Two that are the same inside share one file, and not its name.
            if new.listed_name() != name {
                new.props.name = Some(name);
            }
            clips.push((new, *wide));
        }
        watch.go_on()?;
        Ok(clips)
    };
    match check() {
        Ok(clips) => Ok(Brought {
            clips,
            files: made.files,
            pool,
        }),
        Err(e) => Err(discard(&made.files, e)),
    }
}
type SoundTags = std::sync::Arc<std::collections::BTreeMap<PathBuf, String>>;
enum LibraryChange {
    Add(String, PathBuf),
    Rename(usize, String),
    Move(usize, PathBuf),
    Remove(usize),
}
impl Studio {
    fn tag_audio(&mut self, paths: Vec<PathBuf>, text: &str) -> Result<()> {
        let mut tags = self.preferences.sound_tags.clone();
        let clean = text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if clean.len() > 512 || paths.is_empty() || (clean.is_empty() && !text.is_empty()) {
            return Err("Select audio and enter up to 512 bytes of tags".into());
        }
        let map = std::sync::Arc::make_mut(&mut tags);
        for path in paths {
            if !matches!(Kind::of(&path), Some(Kind::Audio(_))) || !path.is_absolute() {
                return Err("Select audio files only".into());
            }
            if clean.is_empty() {
                map.remove(&path);
            } else {
                map.insert(path, clean.clone());
            }
        }
        self.preferences
            .save("workspace", "tags", serde_json::to_value(map)?)?;
        self.preferences.sound_tags = tags.clone();
        for browser in &mut self.workspace.all {
            browser.tags = tags.clone();
            browser.search();
        }
        Ok(())
    }
    fn change_library(&mut self, action: LibraryChange) -> Result<()> {
        let mut entries = self.preferences.libraries.clone();
        match action {
            LibraryChange::Add(name, path) => entries.push((name.trim().to_owned(), path)),
            LibraryChange::Rename(i, name) => {
                entries.get_mut(i).ok_or("Unknown library")?.0 = name.trim().to_owned()
            }
            LibraryChange::Move(i, path) => entries.get_mut(i).ok_or("Unknown library")?.1 = path,
            LibraryChange::Remove(i) => {
                if i >= entries.len() {
                    return Err("Unknown library".into());
                }
                entries.remove(i);
            }
        }
        for (i, (name, path)) in entries.iter().enumerate() {
            if name.is_empty() {
                return Err("Enter a library name".into());
            }
            if !path.is_absolute() {
                return Err("Choose an absolute folder path".into());
            }
            if entries[..i]
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case(name))
            {
                return Err("Library name already in use".into());
            }
        }
        self.preferences
            .save("workspace", "libraries", serde_json::to_value(&entries)?)?;
        self.preferences.libraries = entries;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Workspace {
    pub open: bool,
    /// They are open and do not show.
    pub(super) behind: bool,
    all: Vec<Browser>,
    /// How many there have been.
    count: u64,
    /// The one that had the keys last, which lies on top of the others.
    last: Option<u64>,
    /// So many pictures until it is put there.
    raise: u8,
    places: Vec<(String, PathBuf)>,
    library_name: String,
    finding: Option<Job<Vec<(String, PathBuf)>>>,
    preview: Preview,
    /// A file on its way to be heard, and the one that was asked for since. There is
    /// never another one on its way, also while the window is closed. One that was
    /// told to stop is no longer heard.
    load: Option<(PathBuf, Job<Loaded>)>,
    next: Option<PathBuf>,
    heard: Option<Heard>,
    /// A session that waits for the answer what becomes of the changes.
    pub leaving: Option<PathBuf>,
    /// The next session may be opened over them.
    pub discard: bool,
    copying: Option<Copying>,
}
/// One window.
#[derive(Default)]
struct Browser {
    tags: SoundTags,
    pending_tags: String,
    id: u64,
    folder: PathBuf,
    lines: Vec<Line>,
    any: bool,
    sought: Option<Search>,
    rows: Vec<Entry>,
    chosen: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
    /// What the last click was on, with whatever keys.
    clicked: Option<PathBuf>,
    sort: Field,
    descending: bool,
    scan: Option<Job<Found>>,
    told: String,
    waves: HashMap<PathBuf, Option<Outline>>,
    /// One is drawn after the other.
    wave: Option<(PathBuf, Job<Option<Outline>>)>,
    /// Where the window is.
    area: Option<Rect>,
    layer: Option<egui::LayerId>,
    /// Whether it has the keys, while it is open.
    front: Option<bool>,
    /// The first row of the search is to have them.
    types: bool,
    /// The file that was just selected, by the mouse or a key.
    picked: Option<PathBuf>,
    /// What the list shows, from where and how high, and the row that it is to go to.
    seen: (f32, f32),
    reveal: Option<usize>,
}
enum Ask {
    Open(PathBuf),
    Hear(PathBuf),
    /// The same, unless that one is heard already.
    Follow(PathBuf),
    Take(Vec<PathBuf>),
    Guitar(Vec<PathBuf>),
    /// Another browser for this folder.
    New(PathBuf),
}
impl Workspace {
    /// Whatever is on its way to be heard comes too late.
    pub fn void(&mut self) {
        self.next = None;
        if let Some((_, job)) = &self.load {
            job.stop.store(true, Relaxed);
        }
    }
    /// Whether this file is on its way to be heard.
    fn brings(&self, path: &Path) -> bool {
        let coming = self.load.as_ref();
        let coming = coming.filter(|(_, job)| !job.stop.load(Relaxed));
        coming.is_some_and(|l| l.0 == path) || self.next.as_deref() == Some(path)
    }
    pub fn asks(&self) -> bool {
        self.leaving.is_some() || self.copies()
    }
    /// Files are being copied.
    pub fn copies(&self) -> bool {
        self.copying.is_some()
    }
    /// Whether a window lies over this place.
    pub fn covers(&self, at: egui::Pos2) -> bool {
        let mut areas = self.all.iter().filter_map(|b| b.area);
        areas.any(|area| area.contains(at))
    }
    /// The one that has the keys.
    fn front(&mut self) -> Option<&mut Browser> {
        let shown = self.open && !self.behind;
        let mut all = self.all.iter_mut().filter(|_| shown);
        all.find(|b| b.front == Some(true))
    }
    /// Gives the keys to one of them, which then lies on top: this one, or else the last
    /// that had them.
    fn lead(&mut self, id: Option<u64>) {
        let there = |id: &u64| self.all.iter().any(|b| b.id == *id);
        let id = id.or(self.last).filter(there);
        self.last = id.or(self.all.last().map(|b| b.id));
        for own in &mut self.all {
            own.front = Some(Some(own.id) == self.last);
        }
        self.raise = 2;
    }
    /// Whatever shows anew comes on top by itself, so the one with the keys follows in the
    /// next picture.
    fn lift(&mut self, ctx: &egui::Context) {
        if self.raise == 0 {
            return;
        }
        self.raise -= 1;
        let own = self.all.iter().find(|b| Some(b.id) == self.last);
        if let (0, Some(layer)) = (self.raise, own.and_then(|b| b.layer)) {
            ctx.move_to_top(layer);
        }
        ctx.request_repaint();
    }
    fn add(&mut self, folder: PathBuf, tags: SoundTags) {
        self.count += 1;
        let mut new = Browser {
            id: self.count,
            tags,
            lines: vec![Line::default()],
            ..Browser::default()
        };
        new.go(folder);
        self.all.push(new);
        self.lead(Some(self.count));
        (self.open, self.behind) = (true, false);
        let job = Job::new(|_, out| _ = out.send(volumes()));
        self.finding = job.ok();
    }
    fn follow(&mut self) {
        if let Some(Ok(all)) = self.finding.as_ref().map(|f| f.from.try_recv()) {
            (self.places, self.finding) = (all, None);
        }
        self.all.iter_mut().for_each(Browser::follow);
    }
    /// They stay open and show no more, and the keys are for the session.
    fn hide(&mut self) {
        self.behind = true;
        for own in &mut self.all {
            (own.area, own.front) = (None, Some(false));
        }
    }
    fn show(&mut self, ctx: &egui::Context) {
        self.behind = false;
        self.lead(None);
        for layer in self.all.iter().filter_map(|b| b.layer) {
            ctx.move_to_top(layer);
        }
    }
}
impl Browser {
    fn go(&mut self, folder: PathBuf) {
        self.folder = folder;
        self.lines.iter_mut().for_each(|l| l.word.clear());
        self.search();
    }
    /// Lists the folder anew, or what is sought in it.
    fn search(&mut self) {
        self.sought = Search::new(&self.lines, self.any);
        (self.rows, self.waves, self.wave) = Default::default();
        self.chosen.clear();
        (self.anchor, self.clicked, self.reveal) = (None, None, None);
        self.told.clear();
        let (folder, sought) = (self.folder.clone(), self.sought.clone());
        // The old one ends with this.
        let tags = self.tags.clone();
        let job = Job::new(move |stop, out| scan(&tags, folder, sought, stop, out));
        self.scan = job.map_err(|e| self.told = e.to_string()).ok();
    }
    /// Takes in what the threads found.
    fn follow(&mut self) {
        if let Some(job) = &self.scan {
            let all = job.from.try_iter().collect::<Vec<_>>();
            let mut over = false;
            for found in all {
                match found {
                    Found::Some(mut new) => self.rows.append(&mut new),
                    Found::End(told) => (self.told, over) = (told, true),
                }
                self.in_order();
            }
            if over {
                self.scan = None;
            }
        }
        if let Some((path, job)) = &self.wave {
            match job.from.try_recv() {
                Ok(wave) => {
                    self.waves.insert(path.clone(), wave);
                    self.wave = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.waves.insert(path.clone(), None);
                    self.wave = None;
                }
            }
        }
    }
    fn in_order(&mut self) {
        let (field, down) = (self.sort, self.descending);
        self.rows.sort_by_cached_key(|e| e.name.to_lowercase());
        if field == Field::Name && down {
            self.rows.reverse();
        }
        self.rows.sort_by(|a, b| {
            let folders = (b.kind == Kind::Folder).cmp(&(a.kind == Kind::Folder));
            let own = a.order(b, field);
            folders.then(if down { own.reverse() } else { own })
        });
    }
    fn busy(&self) -> bool {
        self.scan.is_some() || self.wave.is_some()
    }
    /// Every audio file that comes along with this one.
    fn along(&self, n: usize) -> Vec<PathBuf> {
        let own = &self.rows[n];
        let all = self
            .rows
            .iter()
            .filter(|e| match self.chosen.contains(&own.path) {
                true => self.chosen.contains(&e.path),
                false => e.path == own.path,
            });
        let audio = all.filter(|e| matches!(e.kind, Kind::Audio(_)));
        audio.map(|e| e.path.clone()).collect()
    }
    /// Selects a row, or takes that back, by the mouse or a key.
    fn press(&mut self, n: usize, keys: egui::Modifiers) {
        self.choose(n, keys);
        let own = &self.rows[n];
        let hears = matches!(own.kind, Kind::Audio(_)) && self.chosen.contains(&own.path);
        self.picked = hears.then(|| own.path.clone());
    }
    fn choose(&mut self, n: usize, keys: egui::Modifiers) {
        let path = self.rows[n].path.clone();
        self.clicked = Some(path.clone());
        if keys.shift {
            let from = self
                .rows
                .iter()
                .position(|e| Some(&e.path) == self.anchor.as_ref());
            let from = from.unwrap_or(n);
            let all = &self.rows[from.min(n)..=from.max(n)];
            self.chosen.extend(all.iter().map(|e| e.path.clone()));
            return;
        }
        if !keys.command {
            self.chosen.clear();
        }
        if !self.chosen.remove(&path) {
            self.chosen.insert(path.clone());
        }
        self.anchor = Some(path);
    }
    /// The file that a preview is for.
    fn target(&self) -> Option<&Path> {
        let audio = |e: &&Entry| self.chosen.contains(&e.path) && matches!(e.kind, Kind::Audio(_));
        let mut all = self.rows.iter().filter(audio);
        let last = all.clone().find(|e| Some(&e.path) == self.anchor.as_ref());
        last.or_else(|| all.next()).map(|e| e.path.as_path())
    }
    /// The folder that is selected.
    fn chosen_folder(&self) -> Option<PathBuf> {
        let on = |e: &&Entry| self.chosen.contains(&e.path) && e.kind == Kind::Folder;
        self.rows.iter().find(on).map(|e| e.path.clone())
    }
    /// Selects the row that is so many further down, and shows it.
    fn step(&mut self, by: isize, keys: Modifiers) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let now = self.clicked.as_ref().or(self.anchor.as_ref());
        let now = now.and_then(|own| self.rows.iter().position(|e| e.path == *own));
        let to = match now {
            Some(n) => n.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        if keys.shift {
            self.chosen.clear();
        }
        self.press(to, keys);
        self.reveal = Some(to);
    }
    /// From one row of a search to two, or back to the first.
    fn turn_search(&mut self) {
        match self.lines.len() {
            1 => self.lines.push(Line::default()),
            _ => {
                self.lines.truncate(1);
                self.search();
            }
        }
        self.types = true;
    }
    fn add_line(&mut self) {
        if self.lines.len() < LINES {
            self.lines.push(Line::default());
        }
    }
    fn drop_line(&mut self, n: usize) {
        if self.lines.len() > 1 && !self.lines.remove(n).word.trim().is_empty() {
            self.search();
        }
    }
    /// Starts and ends the preview of what is selected, and sets how loud it is.
    fn preview(&self, ui: &mut egui::Ui, own: &mut Preview, playing: Option<&Path>) -> Option<Ask> {
        let mut ask = None;
        let file = playing.or(self.target()).map(Path::to_owned);
        let sign = if playing.is_some() { "⏹" } else { "⏵" };
        let word = format!("{sign} Preview");
        let press = ui.add(egui::Button::new(word).selected(own.auto));
        let keys = zooming::clicked_with(ui.ctx());
        if press.clicked() && keys.command {
            own.auto ^= true;
        } else if press.clicked() {
            ask = file.map(Ask::Hear);
        }
        egui::Popup::context_menu(&press).show(|ui| {
            ui.checkbox(&mut own.looping, "Loop Preview");
            ui.checkbox(&mut own.auto, "Auto-Preview");
            ui.checkbox(&mut own.space, "Spacebar Toggles File Preview");
        });
        let mut at = mix::throw(own.gain);
        ui.spacing_mut().slider_width = 90.;
        let fader = ui.add(egui::Slider::new(&mut at, 0. ..=1.).show_value(false));
        let fader = fader.on_hover_text("Preview Volume");
        fader.widget_info(|| {
            egui::WidgetInfo::slider(true, f64::from(mix::throw(own.gain)), "Preview Volume")
        });
        if fader.clicked() && window::mouse_keys_of(ui.ctx()).alt {
            own.gain = 1.;
        } else if fader.changed() {
            own.gain = mix::gain_at(at);
        }
        let reads = format!("{} dB", mix::written(own.gain));
        ui.label(RichText::new(reads).size(11.).color(LABEL));
        ask
    }
    fn tools(
        &mut self,
        ui: &mut egui::Ui,
        preview: &mut Preview,
        playing: Option<&Path>,
    ) -> Option<Ask> {
        let mut ask = None;
        let mut go = None;
        let (mut again, mut clear) = (false, false);
        ui.horizontal(|ui| {
            let up = self.folder.parent().map(Path::to_owned);
            if ui
                .add_enabled(up.is_some(), egui::Button::new("Up"))
                .clicked()
            {
                go = up;
            }
            // The rest of the line is for the preview.
            let size = vec2(ui.available_width() - 270., ui.available_height());
            let row = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, row, |ui| {
                ui.set_min_width(size.x);
                let shown = self.folder.display().to_string();
                ui.add(egui::Label::new(RichText::new(shown).size(11.)).truncate());
            });
            ask = self.preview(ui, preview, playing);
        });
        let (mut more, mut less) = (false, None);
        let many = self.lines.len();
        for (n, line) in self.lines.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let was = (line.field, line.how);
                let name = FIELDS[line.field as usize].1;
                egui::ComboBox::from_id_salt(("workspace field", n))
                    .width(104.)
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (field, name, _) in FIELDS {
                            ui.selectable_value(&mut line.field, field, name);
                        }
                    });
                egui::ComboBox::from_id_salt(("workspace how", n))
                    .width(120.)
                    .selected_text(HOWS[line.how as usize].1)
                    .show_ui(ui, |ui| {
                        for (how, name) in HOWS {
                            ui.selectable_value(&mut line.how, how, name);
                        }
                    });
                let word = egui::TextEdit::singleline(&mut line.word)
                    .id_salt(("workspace word", n))
                    .hint_text("Search this folder and those in it")
                    .desired_width(200.);
                let word = ui.add(word);
                if n == 0 && std::mem::take(&mut self.types) {
                    word.request_focus();
                }
                let enter = word.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let turned = was != (line.field, line.how) && !line.word.trim().is_empty();
                again |= enter || turned && self.sought.is_some();
                let add = ui.add_enabled(many < LINES, egui::Button::new("+"));
                more |= add.on_hover_text("Add a row to the search").clicked();
                let drop = ui.add_enabled(many > 1, egui::Button::new("−"));
                if drop.on_hover_text("Remove this row").clicked() {
                    less = Some(n);
                }
                if n > 0 {
                    return;
                }
                if many > 1 {
                    let name = |any| if any { "Match Any" } else { "Match All" };
                    egui::ComboBox::from_id_salt("workspace any")
                        .width(80.)
                        .selected_text(name(self.any))
                        .show_ui(ui, |ui| {
                            for any in [false, true] {
                                let one = ui.selectable_value(&mut self.any, any, name(any));
                                again |= one.changed() && self.sought.is_some();
                            }
                        });
                }
                again |= ui.button("Search").clicked();
                let on = self.sought.is_some();
                clear = ui.add_enabled(on, egui::Button::new("Clear")).clicked();
                if self.scan.is_some() {
                    ui.spinner();
                }
                let count = audio_io::counted(self.rows.len(), "item");
                ui.label(RichText::new(count).size(11.).color(LABEL));
            });
        }
        if clear {
            self.lines.iter_mut().for_each(|l| l.word.clear());
            again = true;
        }
        if more {
            self.add_line();
        }
        if let Some(n) = less {
            self.drop_line(n);
        }
        if !self.told.is_empty() {
            ui.label(RichText::new(&self.told).size(11.).color(RED));
        }
        match go {
            Some(folder) => self.go(folder),
            None if again => self.search(),
            None => {}
        }
        ask
    }
    fn libraries(
        &self,
        ui: &mut egui::Ui,
        libraries: &[(String, PathBuf)],
        name: &mut String,
    ) -> Option<LibraryChange> {
        let mut change = None;
        ui.menu_button("Sound Libraries", |ui| {
            ui.set_max_width(340.);
            ui.label("Current folder");
            ui.label(self.folder.display().to_string());
            ui.add(egui::TextEdit::singleline(name).hint_text("Library name"));
            if ui.button("Add current folder").clicked() {
                change = Some(LibraryChange::Add(name.clone(), self.folder.clone()));
            }
            for (i, (label, path)) in libraries.iter().enumerate() {
                ui.separator();
                ui.strong(label);
                ui.small(path.display().to_string());
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Rename").clicked() {
                        change = Some(LibraryChange::Rename(i, name.clone()));
                    }
                    if ui.button("Use current folder").clicked() {
                        change = Some(LibraryChange::Move(i, self.folder.clone()));
                    }
                    if ui.button("Remove shortcut").clicked() {
                        change = Some(LibraryChange::Remove(i));
                    }
                });
            }
            if change.is_some() {
                ui.close();
            }
        });
        change
    }
    fn locations(
        &mut self,
        ui: &mut egui::Ui,
        session: Option<&Path>,
        places: &[(String, PathBuf)],
        libraries: &[(String, PathBuf)],
    ) -> Option<Ask> {
        list_head(ui, "LOCATIONS");
        let own = session.map(|p| ("Session Folder".to_owned(), p.to_owned()));
        let (mut go, mut new) = (None, None);
        egui::ScrollArea::vertical()
            .id_salt("workspace places")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for (n, (name, path)) in own.iter().chain(libraries).chain(places).enumerate() {
                    let on = *path == self.folder;
                    let (at, press) = row(ui, ("place", n), on);
                    name_in(ui, at, name);
                    press.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name)
                    });
                    let apart = zooming::clicked_with(ui.ctx()).command;
                    if apart && press.double_clicked() {
                        new = Some(Ask::New(path.clone()));
                    } else if press.clicked() && !apart {
                        go = Some(path.clone());
                    }
                }
            });
        if let Some(folder) = go {
            self.go(folder);
        }
        new
    }
    fn list(&mut self, ui: &mut egui::Ui, playing: Option<&Path>) -> Option<Ask> {
        ui.spacing_mut().item_spacing.y = 0.;
        let (head, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 18.), egui::Sense::hover());
        ui.painter().rect_filled(head, 0., FACE);
        // The bar for scrolling lies on the right.
        let columns = columns(head.with_max_x(head.right() - 12.));
        for ((field, name, _), at) in FIELDS.iter().zip(&columns) {
            let press = ui.interact(*at, ui.id().with(("sort", *name)), egui::Sense::click());
            let on = self.sort == *field;
            press.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, *name)
            });
            let sign = match (on, self.descending) {
                (false, _) => "",
                (_, false) => " ⏶",
                (_, true) => " ⏷",
            };
            name_in(ui, *at, &format!("{name}{sign}"));
            if press.clicked() {
                self.descending = on && !self.descending;
                self.sort = *field;
                self.in_order();
            }
        }
        let (mut ask, mut go, mut pressed) = (None, None, None);
        let mut missing = None;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("workspace files")
            .auto_shrink([false, false]);
        if let Some(n) = self.reveal.take() {
            let (top, high) = (n as f32 * ROW, self.seen.1);
            let to = self.seen.0.clamp((top + ROW - high).max(0.).min(top), top);
            area = area.vertical_scroll_offset(to);
        }
        let shown = area.show_rows(ui, ROW, self.rows.len(), |ui, seen| {
            for n in seen {
                let own = &self.rows[n];
                let on = self.chosen.contains(&own.path);
                let (all, press) = row(ui, ("file", &own.path), on);
                press.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &own.name)
                });
                for ((field, ..), at) in FIELDS.iter().zip(&columns) {
                    let at = Rect::from_x_y_ranges(at.x_range(), all.y_range());
                    name_in(ui, at, &own.text(*field));
                }
                if let Kind::Audio(_) = own.kind {
                    let sign = Rect::from_min_size(all.min, vec2(16., 16.));
                    let id = ui.id().with(("hear", &own.path));
                    let hear = ui.interact(sign, id, egui::Sense::click());
                    hear.widget_info(|| {
                        let name = format!("Preview {}", own.name);
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                    });
                    let sounds = playing == Some(own.path.as_path());
                    let sign_text = if sounds { "⏹" } else { "⏵" };
                    let ink = if sounds { NUMBER } else { LABEL };
                    text(
                        ui,
                        sign.center(),
                        Align2::CENTER_CENTER,
                        10.,
                        ink,
                        sign_text,
                    );
                    if hear.clicked() {
                        ask = Some(Ask::Hear(own.path.clone()));
                    }
                    let place =
                        Rect::from_min_size(all.min + vec2(18., 1.), vec2(COLUMNS as f32, 14.));
                    match self.waves.get(&own.path) {
                        Some(Some(wave)) => draw(ui, place, wave),
                        Some(None) => {}
                        None if own.facts.is_some() => {
                            missing.get_or_insert_with(|| own.path.clone());
                        }
                        None => {}
                    }
                }
                // Both clicks were on this one, wherever it lay.
                if press.double_clicked() && self.clicked.as_ref() == Some(&own.path) {
                    match own.kind {
                        Kind::Folder if zooming::clicked_with(ui.ctx()).command => {
                            ask = Some(Ask::New(own.path.clone()));
                        }
                        Kind::Folder => go = Some(own.path.clone()),
                        Kind::Session(_) => ask = Some(Ask::Open(own.path.clone())),
                        Kind::Audio(_) => {}
                    }
                } else if press.clicked() {
                    pressed = Some(n);
                }
                if press.drag_started() {
                    let along = self.along(n);
                    if !along.is_empty() {
                        ask = Some(Ask::Take(along));
                    }
                }
            }
        });
        self.seen = (shown.state.offset.y, shown.inner_rect.height());
        if let (Some(path), None) = (missing, &self.wave) {
            let file = path.clone();
            let job = Job::new(move |stop, out| {
                let wave = brotools_engine::outline(&file, COLUMNS, || stop.load(Relaxed));
                let _ = out.send(wave.ok());
            });
            match job {
                Ok(job) => self.wave = Some((path, job)),
                Err(_) => _ = self.waves.insert(path, None),
            }
        }
        if let Some(n) = pressed {
            self.press(n, zooming::clicked_with(ui.ctx()));
        }
        if let Some(folder) = go {
            self.go(folder);
        }
        ask
    }
}
fn name_in(ui: &egui::Ui, at: Rect, name: &str) {
    let p = ui.painter().with_clip_rect(at.intersect(ui.clip_rect()));
    let from = at.left_center() + vec2(4., 0.);
    p.text(
        from,
        Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(11.),
        C::WHITE,
    );
}
fn columns(all: Rect) -> Vec<Rect> {
    let rest = FIELDS.iter().map(|f| f.2).sum::<f32>();
    let mut left = all.left() + 20. + COLUMNS as f32;
    let name = (all.right() - left - rest).max(60.);
    let mut place = |wide: f32| {
        let wide = if wide == 0. { name } else { wide };
        left += wide;
        Rect::from_x_y_ranges(left - wide..=left, all.y_range())
    };
    FIELDS.iter().map(|f| place(f.2)).collect()
}
fn draw(ui: &egui::Ui, at: Rect, wave: &Outline) {
    for (n, [low, high]) in wave.iter().enumerate() {
        let y = |v: f32| at.center().y - v.clamp(-1., 1.) * at.height() / 2.;
        let line = y(*high)..=y(*low).max(y(*high) + 1.);
        ui.painter()
            .vline(at.left() + n as f32 + 0.5, line, Stroke::new(1_f32, NUMBER));
    }
}

impl Studio {
    /// Alt and ;, or the Window menu.
    pub(super) fn turn_workspace(&mut self) {
        let own = &mut self.workspace;
        if own.open && !own.behind {
            return self.close_workspace();
        }
        if own.all.is_empty() {
            return self.add_browser(None);
        }
        (own.open, own.behind) = (true, false);
        own.lead(None);
        own.all.iter_mut().for_each(Browser::search);
        let job = Job::new(|_, out| _ = out.send(volumes()));
        own.finding = job.ok();
    }
    /// Another browser for this folder, or else for that of the session.
    fn add_browser(&mut self, folder: Option<PathBuf>) {
        let own = self.path.parent().filter(|p| p.is_absolute());
        let home = || std::env::home_dir().unwrap_or_default();
        let folder = folder.unwrap_or_else(|| own.map_or_else(home, Path::to_owned));
        self.workspace
            .add(folder, self.preferences.sound_tags.clone());
    }
    /// The keys of the browsers, most of them for the one in front. In a field that is
    /// typed in only a few count. Returns whether there was one.
    pub(super) fn workspace_keys(&mut self, ctx: &egui::Context) -> bool {
        const ALT: Modifiers = Modifiers::ALT;
        const SHIFT: Modifiers = Modifiers::SHIFT;
        const ALL: Modifiers = Modifiers::COMMAND;
        let typing = ctx.wants_keyboard_input();
        let took = |held: Modifiers, key: Key| {
            ctx.input_mut(|i| {
                let count = i.events.len();
                i.events.retain(|e| {
                    !matches!(e, egui::Event::Key { key: own, pressed: true, modifiers, .. }
                        if *own == key && start::exact(*modifiers, held))
                });
                i.events.len() != count
            })
        };
        if !typing {
            if took(ALT, Key::I) {
                let front = self.workspace.front().map(|b| b.folder.clone());
                self.add_browser(front);
                return true;
            }
            if took(ALT, Key::O) {
                self.add_browser(None);
                return true;
            }
            let own = &mut self.workspace;
            if own.open && took(ALT, Key::J) {
                own.show(ctx);
                return true;
            }
            if own.open && took(ALT | SHIFT, Key::J) {
                own.hide();
                return true;
            }
        }
        let playing = self.file_heard().map(Path::to_owned);
        let space = self.workspace.preview.space;
        let count = self.workspace.all.len();
        let Some(own) = self.workspace.front() else {
            return false;
        };
        if took(ALL, Key::F) {
            own.types = true;
            return true;
        }
        if took(ALL | SHIFT, Key::F) {
            own.turn_search();
            return true;
        }
        let hears = took(ALL, Key::P) || !typing && space && took(Modifiers::NONE, Key::Space);
        if hears {
            if let Some(file) = playing.or(own.target().map(Path::to_owned)) {
                self.hear_file(file);
            }
            return true;
        }
        if typing {
            return false;
        }
        // It gives up what the mouse holds first.
        let free = self.held_clips.is_empty() && !ctx.input(tools::held);
        if free
            && (playing.is_some() || self.workspace.load.is_some())
            && took(Modifiers::NONE, Key::Escape)
        {
            self.hush_file();
            return true;
        }
        let Some(own) = self.workspace.front() else {
            return false;
        };
        let page = (own.seen.1 / ROW).max(1.) as isize;
        for (key, by) in [
            (Key::ArrowUp, -1),
            (Key::ArrowDown, 1),
            (Key::PageUp, -page),
            (Key::PageDown, page),
            (Key::Home, -(MOST as isize)),
            (Key::End, MOST as isize),
        ] {
            for held in [Modifiers::NONE, SHIFT] {
                if took(held, key) {
                    own.step(by, held);
                    return true;
                }
            }
        }
        if took(ALL, Key::ArrowUp) {
            if let Some(up) = own.folder.parent().map(Path::to_owned) {
                own.go(up);
            }
            return true;
        }
        if took(ALL, Key::ArrowDown) {
            if let Some(folder) = own.chosen_folder() {
                own.go(folder);
            }
            return true;
        }
        if took(ALL | ALT, Key::ArrowDown) || took(ALT, Key::ArrowDown) {
            if let Some(folder) = own.chosen_folder() {
                self.add_browser(Some(folder));
            }
            return true;
        }
        if took(SHIFT, Key::Plus) || took(SHIFT, Key::Equals) {
            own.add_line();
            return true;
        }
        if took(SHIFT, Key::Minus) {
            own.drop_line(own.lines.len() - 1);
            return true;
        }
        for (key, by) in [(Key::ArrowLeft, count - 1), (Key::ArrowRight, 1)] {
            if took(ALL, key) {
                let id = own.id;
                let all = &self.workspace.all;
                let now = all.iter().position(|b| b.id == id).unwrap_or(0);
                let next = all[(now + by) % count].id;
                self.workspace.lead(Some(next));
                return true;
            }
        }
        // They would change files there, and must not reach the clips of the session.
        let gone = [Key::Delete, Key::Backspace].into_iter().any(|key| {
            let held = [Modifiers::NONE, ALL, ALT];
            held.into_iter().any(|held| took(held, key))
        });
        if gone || took(ALL, Key::D) {
            self.status = "The Workspace deletes and duplicates no files".into();
            return true;
        }
        false
    }
    /// Letters that are typed while it is in front are no commands of the session.
    pub(super) fn claim_letters(&mut self, ctx: &egui::Context) {
        if self.workspace.front().is_some() {
            let letter = |e: &egui::Event| match e {
                egui::Event::Key { key, modifiers, .. } => {
                    let plain = !modifiers.command && !modifiers.ctrl && !modifiers.alt;
                    plain && (Key::A..=Key::Z).contains(key)
                }
                _ => false,
            };
            ctx.input_mut(|i| i.events.retain(|e| !letter(e)));
        }
    }
    fn close_workspace(&mut self) {
        let all = &mut self.workspace;
        (all.open, all.behind, all.finding) = (false, false, None);
        for own in &mut all.all {
            (own.scan, own.wave) = (None, None);
            (own.area, own.front) = (None, None);
        }
        self.hush_file();
    }
    /// They lie in the main window, as files are dragged from them to the tracks.
    pub(super) fn workspace_window(&mut self, ctx: &egui::Context, free: bool) {
        self.follow_file();
        if self.workspace.load.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if !self.workspace.open {
            return;
        }
        self.workspace.follow();
        let playing = self.file_heard().map(Path::to_owned);
        if self.workspace.behind {
            return;
        }
        self.workspace.lift(ctx);
        let session = self.path.parent().filter(|p| p.is_absolute());
        let session = session.map(Path::to_owned);
        let Workspace {
            all,
            places,
            library_name,
            preview,
            finding,
            last,
            ..
        } = &mut self.workspace;
        let mut change = None;
        let libraries = &self.preferences.libraries;
        let mut tagging = None;
        let (mut closed, mut asked) = (None, None);
        let was = preview.gain;
        let looped = preview.looping;
        let several = all.len() > 1;
        let mut busy = finding.is_some();
        for own in all.iter_mut() {
            let mut open = true;
            let mut ask = None;
            let name = own.folder.file_name().unwrap_or_default();
            let title = match several {
                true => format!("Workspace · {}", name.to_string_lossy()),
                false => "Workspace".into(),
            };
            let apart = ((own.id - 1) % 8) as f32 * 24.;
            let shown = egui::Window::new(title)
                .id(egui::Id::new(("workspace", own.id)))
                .open(&mut open)
                .collapsible(false)
                // The tracks stay in sight.
                .default_pos([150. + apart, 440. - apart])
                .default_size([860., 300.])
                .min_size([760., 200.])
                .show(ctx, |ui| {
                    ui.add_enabled_ui(free, |ui| {
                        ask = own.tools(ui, preview, playing.as_deref());
                        let all = ui.available_rect_before_wrap();
                        let (left, right) = all.split_left_right_at_x(all.left() + PLACES);
                        let mut part = |at, salt: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
                            let part = egui::UiBuilder::new().max_rect(at).id_salt(salt);
                            ui.scope_builder(part, |ui| add(ui));
                        };
                        part(left, "locations", &mut |ui| {
                            if let Some(action) = own.libraries(ui, libraries, library_name) {
                                change = Some(action);
                            }
                            if ui.add_enabled(session.is_some() && !own.chosen.is_empty(),egui::Button::new("Show Guitar Clips"))
                                .on_hover_text("Select current-session Bro Amp clips using these audio paths. Clears Clip List audio filters and sorts by amp voice.").clicked(){
                                let files=own.rows.iter().filter(|e|matches!(e.kind,Kind::Audio(_)) && own.chosen.contains(&e.path)).map(|e|e.path.clone()).collect();
                                ask=Some(Ask::Guitar(files));
                            }
                            ui.menu_button("Audio Tags", |ui| {
                                ui.label("Replace tags on selected audio");
                                ui.add(
                                    egui::TextEdit::singleline(&mut own.pending_tags)
                                        .hint_text("Drums, bright"),
                                );
                                if ui.button("Load from selection").clicked()
                                    && let Some(path) = own.chosen.iter().min()
                                {
                                    own.pending_tags =
                                        own.tags.get(path).cloned().unwrap_or_default();
                                }
                                let clear = ui.button("Clear tags").clicked();
                                if clear
                                    || (!own.pending_tags.trim().is_empty()
                                        && ui.button("Apply tags").clicked())
                                {
                                    let paths = own
                                        .rows
                                        .iter()
                                        .filter(|e| {
                                            matches!(e.kind, Kind::Audio(_))
                                                && own.chosen.contains(&e.path)
                                        })
                                        .map(|e| e.path.clone())
                                        .collect();
                                    tagging = Some((
                                        paths,
                                        if clear {
                                            String::new()
                                        } else {
                                            own.pending_tags.clone()
                                        },
                                    ));
                                    ui.close();
                                }
                            });
                            let new = own.locations(ui, session.as_deref(), places, libraries);
                            ask = new.or(ask.take());
                        });
                        let right = right.with_min_x(right.left() + 6.);
                        part(right, "files", &mut |ui| {
                            let new = own.list(ui, playing.as_deref());
                            ask = new.or(ask.take());
                        });
                        ui.allocate_rect(all, egui::Sense::hover());
                    });
                });
            own.layer = shown.as_ref().map(|s| s.response.layer_id);
            if window::leads(ctx, own.layer, &mut own.front) {
                *last = Some(own.id);
            }
            own.area = shown.map(|s| s.response.rect);
            busy |= own.busy();
            let picked = own.picked.take().filter(|_| preview.auto);
            asked = ask.or(picked.map(Ask::Follow)).or(asked);
            if !open {
                closed = Some(own.id);
            }
        }
        if busy || playing.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let restart = looped != preview.looping;
        let gain = preview.gain;
        if let Some(heard) = self.workspace.heard.as_mut().filter(|_| gain != was) {
            heard.fade(gain);
        }
        if let Some(id) = closed {
            if !several {
                return self.close_workspace();
            }
            let own = &mut self.workspace;
            own.all.retain(|b| b.id != id);
            if own.last == Some(id) {
                own.lead(None);
            }
        }
        if let Some((paths, tags)) = tagging
            && let Err(error) = self.tag_audio(paths, &tags)
        {
            self.status = format!("Audio Tags · {error}");
        }
        if let Some(action) = change {
            if let Err(error) = self.change_library(action) {
                self.status = format!("Sound Libraries · {error}");
            } else {
                self.workspace.library_name.clear();
            }
        }
        if restart
            && asked.is_none()
            && let Some(file) = &playing
        {
            self.hush_file();
            self.hear_file(file.clone());
        }
        match asked {
            Some(Ask::Guitar(files)) => self.show_guitar_clips(files),
            Some(Ask::Open(path)) => self.open_browsed(path),
            Some(Ask::Hear(path)) => self.hear_file(path),
            Some(Ask::Follow(path)) => {
                if playing.as_ref() == Some(&path) {
                    // Back on the one that plays, so no other is to follow.
                    self.workspace.void();
                } else if !self.workspace.brings(&path) {
                    self.hear_file(path);
                }
            }
            Some(Ask::New(folder)) => self.add_browser(Some(folder)),
            Some(Ask::Take(files)) => {
                self.commit_pending_mix();
                match self.grip_files(&files) {
                    Ok(held) => self.held_clips = held,
                    Err(e) => self.status = format!("Error · {e}"),
                }
            }
            None => {}
        }
    }
    /// Files on their way to the tracks or the Clip List, each as one clip. They are
    /// referred to where they are, as Import does, unless they are copied in the end.
    fn grip_files(&self, files: &[PathBuf]) -> Result<clip_list::Held> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        // Ahead of the first look into them.
        let seen = files.iter().map(|f| Noted::now(f)).collect::<Result<_>>()?;
        let (mut clips, mut converts) = (Vec::<Clip>::new(), false);
        for file in files {
            if !brotools_engine::is_learned(file) {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                return Err(format!("{name} has changed. Look at its folder again").into());
            }
            let new = Session::stems(&self.path, std::slice::from_ref(file))?;
            for mut clip in new.tracks.into_iter().flat_map(|t| t.clips) {
                // As long as its copy will be.
                converts |= new.sample_rate != doc.sample_rate || rates::is_packed(file);
                clip.frames = frames_at(clip.frames, new.sample_rate, doc.sample_rate);
                clips.push(clip);
            }
        }
        let mut held = self.grip(clips)?;
        (held.files, held.converts, held.seen) = (true, converts, seen);
        Ok(held)
    }
    /// Copies files into the folder of the session. Their clips then go where they were let
    /// go. Files that are there already, and the same, are not copied again.
    pub(super) fn copy_files(&mut self, held: &clip_list::Held, to: Landing) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let folder = self.audio_files()?;
        let how = (held.copies, self.preferences.usual.quality);
        let one = Session {
            loose: held.clips.iter().map(|c| c.0.clone()).collect(),
            sample_rate: doc.sample_rate,
            ..blank()
        };
        let needed = self.history.needed(&self.path, doc);
        let (own, pool) = (held.linked(), self.pool.clone());
        let (path, watch) = (self.path.clone(), Arc::new(Watch::default()));
        let seen = watch.clone();
        let job = move || {
            let places = (path.as_path(), folder.as_path());
            bring(&one, &own, how, places, &needed, pool, &seen).map_err(|e| e.to_string())
        };
        let worker = thread::Builder::new().name("workspace-copy".into());
        self.workspace.copying = Some(Copying {
            job: worker.spawn(job)?,
            watch,
            held: held.linked(),
            to,
        });
        Ok(())
    }
    /// Lays the clips once their files are there. Copies go again if nothing comes of it.
    fn follow_copies(&mut self) -> Result<()> {
        let done = self.workspace.copying.take_if(|c| c.job.is_finished());
        let Some(own) = done else { return Ok(()) };
        let made = own.job.join().map_err(|_| "the copy failed")??;
        let laid = own.watch.go_on().and_then(|()| {
            let before = self.pool.clone();
            self.pool.learn(made.pool);
            let laid = self.lay_copies(&own.held, made.clips, own.to);
            // Nothing is to be known of files that go again.
            laid.inspect_err(|_| self.pool = before)
        });
        laid.map_err(|e| discard(&made.files, e))?;
        let files = own.held.clips.iter();
        let files = files.map(|c| self.path.with_file_name(&c.0.media));
        self.tell_damage(files.collect::<Vec<_>>().iter());
        Ok(())
    }
    fn copy_window(&mut self, ctx: &egui::Context) {
        if let Some(own) = &self.workspace.copying {
            ctx.request_repaint_after(Duration::from_millis(50));
            egui::Modal::new("workspace copy".into()).show(ctx, |ui| {
                ui.set_width(360.);
                ui.heading("Import");
                ui.label(match own.held.converts {
                    true => "Converting the files for the session",
                    false => "Copying the files into the Audio Files folder of the session",
                });
                ui.add(egui::ProgressBar::new(own.watch.share()));
                let escape = ui.input(|i| i.key_pressed(Key::Escape));
                if ui.button("Cancel").clicked() || escape {
                    own.watch.cancel();
                }
            });
        }
        if let Err(e) = self.follow_copies() {
            self.status = format!("Error · {e}");
        }
    }
    fn open_browsed(&mut self, path: PathBuf) {
        // What the window has not seen yet counts too.
        self.follow_ride();
        self.settle_owns();
        match self.dirty() {
            true => self.workspace.leaving = Some(path),
            false => self.action(Action::Open(path)),
        }
    }
    pub(super) fn leave_window(&mut self, ctx: &egui::Context) {
        if self.workspace.copies() {
            return self.copy_window(ctx);
        }
        let Some(path) = self.workspace.leaving.clone() else {
            return;
        };
        let mut answer = None;
        egui::Modal::new("leave the session".into()).show(ctx, |ui| {
            ui.heading("Unsaved changes");
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            ui.label(format!("Open {name} and discard your changes?"));
            ui.horizontal(|ui| {
                if ui.button("Keep editing").clicked() {
                    answer = Some(false);
                }
                if ui.button("Discard and open").clicked() {
                    answer = Some(true);
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
        if let Some(discard) = answer {
            self.leave_for(discard);
        }
    }
    fn leave_for(&mut self, discard: bool) {
        let path = self.workspace.leaving.take();
        if self.dialog.is_some() {
            // A template goes on in its own dialog.
            if discard {
                self.leave_for_template();
            }
        } else if let Some(path) = path.filter(|_| discard) {
            self.workspace.discard = true;
            self.action(Action::Open(path));
            // It counts for this one alone, even if that was refused.
            self.workspace.discard = false;
        }
    }
    fn file_heard(&self) -> Option<&Path> {
        let Heard { path, ctrl, .. } = self.workspace.heard.as_ref()?;
        let sounds = !ctrl.done.load(Relaxed) && !ctrl.retire.load(Relaxed);
        sounds.then_some(path.as_path())
    }
    pub(super) fn hush_file(&mut self) {
        self.workspace.void();
        if let Some(heard) = self.workspace.heard.take() {
            heard.ctrl.retire.store(true, Relaxed);
        }
    }
    /// Plays a file by itself, or ends that.
    fn hear_file(&mut self, path: PathBuf) {
        if self.file_heard() == Some(&path) {
            return self.hush_file();
        }
        let same = self.workspace.brings(&path);
        self.workspace.void();
        if same {
            return;
        }
        if self.workspace.load.is_some() {
            // One after the other is read.
            self.workspace.next = Some(path);
            return;
        }
        // A device that does not play the rate of the file gets that of the session.
        let own = self.doc.as_ref().map(|d| d.sample_rate);
        let plays = self.io.output_rates();
        let (own, name) = (own.filter(|_| !plays.is_empty()), path.clone());
        let limit = self.pool.limit;
        let job = Job::new(move |stop, out| {
            let load = || -> Result<_> {
                brotools_engine::learn(&name, &|| stop.load(Relaxed))?;
                let (spec, frames) = brotools_engine::inspect_wav(&name)?;
                let other = own.filter(|_| !plays.contains(&spec.sample_rate));
                let (mut file, mut aside) = (name.clone(), None);
                if let Some(own) = other.filter(|own| *own != spec.sample_rate)
                    && frames_at(frames, spec.sample_rate, own) <= LONGEST
                {
                    let folder = tempfile::tempdir_in(brotools_engine::audio_cache_directory()?)?;
                    let (reserved, watch) = (Default::default(), Watch::default());
                    let how = (own, Quality::Good);
                    let made =
                        convert_file(&file, how, folder.path(), &reserved, (&watch, [0., 1.]))?;
                    (file, aside) = (made.file.to_path_buf(), Some(folder));
                }
                let project = file.with_extension("brotools");
                let mut one = Session::stems(&project, std::slice::from_ref(&file))?;
                let mut clip = one.tracks.remove(0).clips.remove(0);
                let mut pool = MediaPool::default();
                pool.limit = limit;
                let read = pool.read(&file, LONGEST, &|| stop.load(Relaxed))?;
                let (rate, frames, digest) = read;
                one.sample_rate = rate;
                (clip.frames, clip.sha256) = (frames, Some(digest));
                let one = clip_list::alone(&one, &project, &clip)?;
                let player = one.audition(&project, &mut pool)?;
                let strip = one.tracks.into_iter().next().ok_or("no audio")?;
                Ok((player, frames as f64 / f64::from(rate), strip, aside))
            };
            let _ = out.send(load().map_err(|e| e.to_string()));
        });
        match job {
            Ok(job) => self.workspace.load = Some((path, job)),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    /// Plays what was read, unless something else has been asked for.
    fn follow_file(&mut self) {
        let Some((path, job)) = &self.workspace.load else {
            return;
        };
        let loaded = match job.from.try_recv() {
            Ok(loaded) => loaded,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("the file could not be read".into()),
        };
        let (path, late) = (path.clone(), job.stop.load(Relaxed));
        self.workspace.load = None;
        if let Some(next) = self.workspace.next.take() {
            return self.hear_file(next);
        }
        if late {
            return;
        }
        let done = loaded.map_err(Box::<dyn std::error::Error>::from);
        let done = done.and_then(|(mut player, length, strip, aside)| {
            self.workspace.preview.prepare(&mut player)?;
            let mixer = player.mixer();
            let mut heard = (mixer, strip);
            heard.1.gain = self.workspace.preview.gain;
            heard.0.fade(0, &heard.1);
            Ok((self.play_alone(player, length)?, heard, aside))
        });
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.status = match done {
            Ok((ctrl, (mixer, strip), aside)) => {
                self.workspace.heard = ctrl.map(|ctrl| Heard {
                    path: path.clone(),
                    ctrl,
                    mixer,
                    strip,
                    _aside: aside,
                });
                format!("Playing {name}")
            }
            Err(e) => format!("Error · {name}: {e}"),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::tests::Window;
    use super::*;

    fn own(w: &mut Window) -> &mut Browser {
        w.studio.workspace.front().unwrap()
    }
    fn wait(w: &mut Window) {
        let end = Instant::now() + Duration::from_secs(20);
        while own(w).scan.is_some() && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
            w.studio.workspace.follow();
        }
        assert!(own(w).scan.is_none());
    }
    fn names(w: &mut Window) -> Vec<String> {
        let rows = &own(w).rows;
        rows.iter().map(|e| e.name.clone()).collect()
    }
    /// Files below a folder are found, come to the tracks and the Clip List, and a
    /// session opens once the changes may go.
    #[test]
    fn workspace_tags_are_local_and_searchable() -> Result<()> {
        let mut w = Window::new()?;
        let home = w.studio.path.parent().unwrap().to_owned();
        let file = home.join("settings.json");
        let one = home.join("one.wav");
        let two = home.join("two.wav");
        let before = std::fs::read(&one)?;
        w.studio.preferences.file = Some(file.clone());
        w.studio
            .tag_audio(vec![one.clone(), two.clone()], " Drums,  Bright ")?;
        w.studio.preferences.sound_tags = Default::default();
        w.studio
            .preferences
            .load(&mut Default::default(), &mut false, &mut Default::default());
        w.studio.turn_workspace();
        wait(&mut w);
        let browser = own(&mut w);
        browser.lines = vec![Line {
            field: Field::Tags,
            how: How::Contains,
            word: "BRIGHT".into(),
        }];
        browser.search();
        wait(&mut w);
        assert_eq!(names(&mut w), ["one.wav", "two.wav"]);
        assert_eq!(own(&mut w).rows[0].tags, "Drums, Bright");
        w.studio.preferences.file = Some(file.join("blocked"));
        assert!(w.studio.tag_audio(vec![one.clone()], "Changed").is_err());
        assert_eq!(w.studio.preferences.sound_tags[&one], "Drums, Bright");
        w.studio.preferences.file = Some(file);
        w.studio.tag_audio(vec![one.clone()], "")?;
        wait(&mut w);
        assert_eq!(names(&mut w), ["two.wav"]);
        assert_eq!(before, std::fs::read(&one)?);
        Ok(())
    }
    #[test]
    fn library_shortcuts_persist_and_never_move_media() -> Result<()> {
        let mut w = Window::new()?;
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_owned();
        let file = root.join("settings.json");
        let sample = root.join("take.wav");
        std::fs::write(&sample, b"untouched")?;
        let another = root.join("another");
        std::fs::create_dir(&another)?;
        let studio = &mut w.studio;
        studio.preferences.file = Some(file.clone());
        studio.change_library(LibraryChange::Add(" Drums ".into(), root.clone()))?;
        assert!(
            studio
                .change_library(LibraryChange::Add("DRUMS".into(), another.clone()))
                .is_err()
        );
        studio.change_library(LibraryChange::Add("Other".into(), another.clone()))?;
        assert!(
            studio
                .change_library(LibraryChange::Rename(0, " ".into()))
                .is_err()
        );
        studio.change_library(LibraryChange::Rename(0, "Hits".into()))?;
        studio.change_library(LibraryChange::Move(0, another.clone()))?;
        studio.preferences.libraries.clear();
        studio
            .preferences
            .load(&mut Default::default(), &mut false, &mut Default::default());
        assert_eq!(
            studio.preferences.libraries,
            vec![
                ("Hits".to_owned(), another.clone()),
                ("Other".to_owned(), another)
            ]
        );
        let expected = studio.preferences.libraries.clone();
        studio.preferences.file = Some(sample.join("impossible.json"));
        assert!(studio.change_library(LibraryChange::Remove(0)).is_err());
        assert_eq!(studio.preferences.libraries, expected);
        studio.preferences.file = Some(file);
        studio.change_library(LibraryChange::Remove(1))?;
        studio.change_library(LibraryChange::Remove(0))?;
        assert!(studio.preferences.libraries.is_empty());
        assert_eq!(std::fs::read(sample)?, b"untouched");
        Ok(())
    }
    #[test]
    fn workspace_preview_repeats_at_the_file_boundary() -> Result<()> {
        let w = Window::new()?;
        let path = &w.studio.path;
        let file = path.parent().unwrap().join("one.wav");
        let doc = Session::stems(path, &[file])?;
        let mut player = doc.audition(path, &mut MediaPool::default())?;
        Preview::default().prepare(&mut player)?;
        assert!(player.repeats().is_none());
        let preview = Preview {
            looping: true,
            ..Preview::default()
        };
        preview.prepare(&mut player)?;
        let end = player.end();
        assert_eq!(player.repeats(), Some(0..end));
        let mut audio = vec![[0.; 2]; end as usize * 2];
        player.render(&mut audio);
        let (one, two) = audio.split_at(end as usize);
        assert_eq!(one, two);
        Ok(())
    }
    #[test]
    fn the_workspace_finds_files_and_brings_them_to_the_session() -> Result<()> {
        let mut w = Window::new()?;
        let home = w.studio.path.parent().unwrap().to_owned();
        let deep = home.join("Drums/Loops");
        std::fs::create_dir_all(&deep)?;
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(deep.join("Snare.wav"), spec)?;
        for n in 0..192_000 {
            wav.write_sample(if n < 96_000 { 0 } else { 1 << 22 })?;
        }
        wav.finalize()?;
        std::fs::write(deep.join("Snare notes.txt"), "loud")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&home, deep.join("Back"))?;

        w.studio.turn_workspace();
        wait(&mut w);
        assert_eq!(
            names(&mut w),
            ["Drums", "one.wav", "tools.brotools", "two.wav"]
        );
        let front = own(&mut w);
        (front.sort, front.descending) = (Field::Length, false);
        let line = |field, how, word: &str| Line {
            field,
            how,
            word: word.into(),
        };
        front.lines = vec![line(Field::Kind, How::Is, "BRO TOOLS SESSION")];
        front.search();
        wait(&mut w);
        assert_eq!(names(&mut w), ["tools.brotools"]);
        let front = own(&mut w);
        front.lines = vec![line(Field::Channels, How::AtLeast, "2")];
        front.search();
        wait(&mut w);
        assert_eq!(names(&mut w), ["Snare.wav"]);
        let front = own(&mut w);
        front.lines = vec![line(Field::Name, How::Contains, "SNARE")];
        front.search();
        wait(&mut w);
        assert_eq!(names(&mut w), ["Snare.wav"]);
        let snare = own(&mut w).rows[0].clone();
        let shown = FIELDS.map(|f| snare.text(f.0));
        let wanted = ["Snare.wav", "WAV File", "0:02", "48000", "24", "2"];
        assert_eq!(shown[..6], wanted);
        let wave = brotools_engine::outline(&snare.path, 4, || false)?;
        assert_eq!(wave, [[0., 0.], [0., 0.], [0.5, 0.5], [0.5, 0.5]]);

        let along = own(&mut w).along(0);
        let held = w.studio.grip_files(&along)?;
        w.studio.list_files(&held)?;
        let doc = w.studio.doc.as_ref().unwrap();
        assert!(doc.loose[0].media.ends_with("Drums/Loops/Snare.wav"));
        assert!(doc.loose[0].sha256.is_some());
        let held = w.studio.grip_files(&along)?;
        w.studio.put_listed(&held, None, 24_000)?;
        let doc = w.studio.doc.as_ref().unwrap();
        let clip = &doc.tracks[2].clips[0];
        assert_eq!((clip.start, clip.frames), (24_000, 96_000));

        let path = w.studio.path.clone();
        w.studio.open_browsed(path.clone());
        assert!(w.studio.workspace.asks() && w.studio.dirty());
        w.studio.leave_for(false);
        assert!(w.studio.dirty());
        w.studio.open_browsed(path);
        w.studio.leave_for(true);
        assert!(!w.studio.dirty(), "{}", w.studio.status);
        Ok(())
    }
    /// Two browsers search by several rows, and what comes from one is copied.
    #[test]
    fn several_browsers_search_by_rows_and_files_are_copied() -> Result<()> {
        let mut w = Window::new()?;
        let home = w.studio.path.parent().unwrap().to_owned();
        let away = home.join("Library");
        std::fs::create_dir_all(&away)?;
        for name in ["Kick soft.wav", "Kick hard.wav", "Snare hard.wav"] {
            std::fs::copy(home.join("one.wav"), away.join(name))?;
        }
        let key = |w: &mut Window, key, modifiers| {
            w.frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
        };
        w.studio.turn_workspace();
        wait(&mut w);
        let first = own(&mut w).id;
        own(&mut w).chosen = [away.clone()].into();
        key(&mut w, Key::ArrowDown, Modifiers::ALT);
        assert_eq!(w.studio.workspace.all.len(), 2);
        assert!(own(&mut w).id != first && own(&mut w).folder == away);
        let line = |word: &str| Line {
            word: word.into(),
            ..Line::default()
        };
        own(&mut w).lines = vec![line("kick"), line("hard")];
        own(&mut w).search();
        wait(&mut w);
        assert_eq!(names(&mut w), ["Kick hard.wav"]);
        own(&mut w).any = true;
        own(&mut w).search();
        wait(&mut w);
        assert_eq!(names(&mut w).len(), 3);
        key(&mut w, Key::ArrowDown, Modifiers::NONE);
        assert_eq!(
            own(&mut w).target(),
            Some(away.join("Kick hard.wav").as_path())
        );

        let soft = away.join("Kick soft.wav");
        own(&mut w).chosen.insert(soft);
        let along = own(&mut w).along(0);
        let mut held = w.studio.grip_files(&along)?;
        held.copies = true;
        let count = w.studio.doc.as_ref().unwrap().tracks.len();
        w.studio.put_listed(&held, None, 1_000)?;
        let end = Instant::now() + Duration::from_secs(20);
        while w.studio.workspace.copies() && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
            w.studio.follow_copies()?;
        }
        let tracks = &w.studio.doc.as_ref().unwrap().tracks;
        let clip = &tracks[count].clips[0];
        // They are the same inside, and there once.
        let other = &tracks[count + 1].clips[0];
        assert_eq!(
            (other.listed_name(), &other.media),
            ("Kick soft".into(), &clip.media)
        );
        assert_eq!(clip.media, Path::new("Audio Files/Kick hard.wav"));
        assert_eq!(clip.start, 1_000);
        assert!(home.join(&clip.media).is_file() && along[0].is_file());
        key(&mut w, Key::ArrowLeft, Modifiers::COMMAND);
        assert_eq!(own(&mut w).id, first);
        Ok(())
    }
}
