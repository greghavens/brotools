//! The Workspace browser: folders with their audio files and sessions, searched on a
//! thread of its own. It only reads.
use super::*;
use crate::desktop::tracks::{list_head, row};
use brotools_engine::Clip;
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
/// The longest file that is played, which takes a gigabyte of memory.
const LONGEST: u64 = 1 << 27;
const PLACES: f32 = 130.;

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
            "brotools" => Self::Session("Bro Tools Session"),
            "ptx" => Self::Session("Pro Tools Session"),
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
}
/// The columns behind the name, and how wide they are.
const FIELDS: [(Field, &str, f32); 7] = [
    (Field::Name, "Name", 0.),
    (Field::Kind, "Kind", 104.),
    (Field::Length, "Length", 58.),
    (Field::Rate, "Sample Rate", 68.),
    (Field::Depth, "Bit Depth", 54.),
    (Field::Channels, "Channels", 52.),
    (Field::Date, "Date Modified", 100.),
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
            path,
        }
    }
    fn number(&self, field: Field) -> Option<f64> {
        let facts = self.facts?;
        Some(match field {
            Field::Length => facts.frames as f64 / f64::from(facts.rate.max(1)),
            Field::Rate => facts.rate.into(),
            Field::Depth => facts.bits.into(),
            Field::Channels => facts.channels.into(),
            Field::Name | Field::Kind | Field::Date => return None,
        })
    }
    fn text(&self, field: Field) -> String {
        match (field, self.number(field)) {
            (Field::Name, _) => self.name.clone(),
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
            Field::Name | Field::Kind => Some(text.as_str().cmp(word)),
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
enum Found {
    Some(Vec<Entry>),
    /// Nothing more comes. Tells what is missing.
    End(String),
}
/// Lists a folder, or looks for files in it and below it. Links to folders are not
/// followed below it, so nothing goes in circles.
fn scan(folder: PathBuf, sought: Option<Sought>, stop: &AtomicBool, out: &mpsc::Sender<Found>) {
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
            let early = |s: &&Sought| matches!(s.field, Field::Name | Field::Kind | Field::Date);
            // What needs no look into the file comes first.
            if sought
                .as_ref()
                .filter(early)
                .is_some_and(|s| !s.holds(&entry))
            {
                continue;
            }
            if let Kind::Audio(_) = kind {
                let read = brotools_engine::inspect_wav(&entry.path).ok();
                entry.facts = read.map(|(spec, frames)| Facts {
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
/// What plays one file, and for how many seconds.
type Loaded = std::result::Result<(Player, f64), String>;

#[derive(Default)]
pub(super) struct Workspace {
    pub open: bool,
    folder: PathBuf,
    word: String,
    field: Field,
    how: How,
    sought: Option<Sought>,
    rows: Vec<Entry>,
    chosen: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
    /// What the last click was on, with whatever keys.
    clicked: Option<PathBuf>,
    sort: Field,
    descending: bool,
    scan: Option<Job<Found>>,
    told: String,
    places: Vec<(String, PathBuf)>,
    finding: Option<Job<Vec<(String, PathBuf)>>>,
    waves: HashMap<PathBuf, Option<Outline>>,
    /// One is drawn after the other.
    wave: Option<(PathBuf, Job<Option<Outline>>)>,
    /// A file on its way to be heard, and the one that was asked for since. There is
    /// never another one on its way, also while the window is closed. One that was
    /// told to stop is no longer heard.
    load: Option<(PathBuf, Job<Loaded>)>,
    next: Option<PathBuf>,
    heard: Option<(PathBuf, Arc<Control>)>,
    /// Where the window is.
    area: Option<Rect>,
    /// Whether it has the keys, while it is open.
    front: Option<bool>,
    /// A session that waits for the answer what becomes of the changes.
    pub leaving: Option<PathBuf>,
    /// The next session may be opened over them.
    pub discard: bool,
}
enum Ask {
    Open(PathBuf),
    Hear(PathBuf),
    Take(Vec<PathBuf>),
}
impl Workspace {
    /// Whatever is on its way to be heard comes too late.
    pub fn void(&mut self) {
        self.next = None;
        if let Some((_, job)) = &self.load {
            job.stop.store(true, Relaxed);
        }
    }
    pub fn asks(&self) -> bool {
        self.leaving.is_some()
    }
    /// Whether the window lies over this place.
    pub fn covers(&self, at: egui::Pos2) -> bool {
        self.area.is_some_and(|area| area.contains(at))
    }
    fn go(&mut self, folder: PathBuf) {
        self.folder = folder;
        self.word.clear();
        self.search();
    }
    /// Lists the folder anew, or what is sought in it.
    fn search(&mut self) {
        let word = self.word.trim().to_lowercase();
        self.sought = (!word.is_empty()).then_some(Sought {
            field: self.field,
            how: self.how,
            word,
        });
        (self.rows, self.waves, self.wave) = Default::default();
        self.chosen.clear();
        (self.anchor, self.clicked) = (None, None);
        self.told.clear();
        let (folder, sought) = (self.folder.clone(), self.sought.clone());
        // The old one ends with this.
        let job = Job::new(move |stop, out| scan(folder, sought, stop, out));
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
        if let Some(Ok(all)) = self.finding.as_ref().map(|f| f.from.try_recv()) {
            (self.places, self.finding) = (all, None);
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
        self.scan.is_some() || self.finding.is_some() || self.wave.is_some()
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
    fn press(&mut self, n: usize, keys: egui::Modifiers) {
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
    fn tools(&mut self, ui: &mut egui::Ui) {
        let mut go = None;
        let mut again = false;
        ui.horizontal(|ui| {
            let up = self.folder.parent().map(Path::to_owned);
            if ui
                .add_enabled(up.is_some(), egui::Button::new("Up"))
                .clicked()
            {
                go = up;
            }
            let shown = self.folder.display().to_string();
            ui.add(egui::Label::new(RichText::new(shown).size(11.)).truncate());
        });
        ui.horizontal(|ui| {
            let was = (self.field, self.how);
            let name = FIELDS[self.field as usize].1;
            egui::ComboBox::from_id_salt("workspace field")
                .width(104.)
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (field, name, _) in FIELDS {
                        ui.selectable_value(&mut self.field, field, name);
                    }
                });
            egui::ComboBox::from_id_salt("workspace how")
                .width(120.)
                .selected_text(HOWS[self.how as usize].1)
                .show_ui(ui, |ui| {
                    for (how, name) in HOWS {
                        ui.selectable_value(&mut self.how, how, name);
                    }
                });
            let word = egui::TextEdit::singleline(&mut self.word)
                .hint_text("Search this folder and those in it")
                .desired_width(200.);
            let word = ui.add(word);
            let enter = word.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            again |= enter || (was != (self.field, self.how) && self.sought.is_some());
            if ui.button("Search").clicked() {
                again = true;
            }
            let on = self.sought.is_some();
            if ui.add_enabled(on, egui::Button::new("Clear")).clicked() {
                self.word.clear();
                again = true;
            }
            if self.scan.is_some() {
                ui.spinner();
            }
            let count = self.rows.len();
            ui.label(
                RichText::new(audio_io::counted(count, "item"))
                    .size(11.)
                    .color(LABEL),
            );
        });
        if !self.told.is_empty() {
            ui.label(RichText::new(&self.told).size(11.).color(RED));
        }
        match go {
            Some(folder) => self.go(folder),
            None if again => self.search(),
            None => {}
        }
    }
    fn locations(&mut self, ui: &mut egui::Ui, session: Option<&Path>) {
        list_head(ui, "LOCATIONS");
        let own = session.map(|p| ("Session Folder".to_owned(), p.to_owned()));
        let mut go = None;
        egui::ScrollArea::vertical()
            .id_salt("workspace places")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for (n, (name, path)) in own.iter().chain(&self.places).enumerate() {
                    let on = *path == self.folder;
                    let (at, press) = row(ui, ("place", n), on);
                    name_in(ui, at, name);
                    press.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name)
                    });
                    if press.clicked() {
                        go = Some(path.clone());
                    }
                }
            });
        if let Some(folder) = go {
            self.go(folder);
        }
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
        let area = egui::ScrollArea::vertical()
            .id_salt("workspace files")
            .auto_shrink([false, false]);
        area.show_rows(ui, 16., self.rows.len(), |ui, seen| {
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
        self.workspace.open ^= true;
        if self.workspace.open {
            let job = Job::new(|_, out| _ = out.send(volumes()));
            self.workspace.finding = job.ok();
            if self.workspace.folder.as_os_str().is_empty() {
                let own = self.path.parent().filter(|p| p.is_absolute());
                let home = || std::env::home_dir().unwrap_or_default();
                let folder = own.map_or_else(home, Path::to_owned);
                self.workspace.go(folder);
            } else {
                self.workspace.search();
            }
        } else {
            self.close_workspace();
        }
    }
    /// Letters that are typed while it is in front are no commands of the session.
    pub(super) fn claim_letters(&self, ctx: &egui::Context) {
        if self.workspace.front == Some(true) {
            let letter = |e: &egui::Event| match e {
                egui::Event::Key { key, modifiers, .. } => {
                    let plain = !modifiers.command && !modifiers.ctrl && !modifiers.alt;
                    plain && (egui::Key::A..=egui::Key::Z).contains(key)
                }
                _ => false,
            };
            ctx.input_mut(|i| i.events.retain(|e| !letter(e)));
        }
    }
    fn close_workspace(&mut self) {
        let own = &mut self.workspace;
        own.open = false;
        (own.scan, own.finding, own.wave) = (None, None, None);
        (own.area, own.front) = (None, None);
        self.hush_file();
    }
    /// It lies in the main window, as files are dragged from it to the tracks.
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
        let session = self.path.parent().filter(|p| p.is_absolute());
        let session = session.map(Path::to_owned);
        let own = &mut self.workspace;
        let (mut open, mut ask) = (true, None);
        let shown = egui::Window::new("Workspace")
            .open(&mut open)
            .collapsible(false)
            // The tracks stay in sight.
            .default_pos([150., 440.])
            .default_size([860., 300.])
            .min_size([640., 200.])
            .show(ctx, |ui| {
                ui.add_enabled_ui(free, |ui| {
                    own.tools(ui);
                    let all = ui.available_rect_before_wrap();
                    let (left, right) = all.split_left_right_at_x(all.left() + PLACES);
                    let mut part = |at, salt: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
                        let part = egui::UiBuilder::new().max_rect(at).id_salt(salt);
                        ui.scope_builder(part, |ui| add(ui));
                    };
                    part(left, "locations", &mut |ui| {
                        own.locations(ui, session.as_deref())
                    });
                    let right = right.with_min_x(right.left() + 6.);
                    part(right, "files", &mut |ui| {
                        ask = own.list(ui, playing.as_deref())
                    });
                    ui.allocate_rect(all, egui::Sense::hover());
                });
            });
        let layer = shown.as_ref().map(|s| s.response.layer_id);
        window::leads(ctx, layer, &mut own.front);
        own.area = shown.map(|s| s.response.rect);
        if own.busy() || playing.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if !open {
            return self.close_workspace();
        }
        match ask {
            Some(Ask::Open(path)) => self.open_browsed(path),
            Some(Ask::Hear(path)) => self.hear_file(path),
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
    /// referred to where they are, as Import does.
    fn grip_files(&self, files: &[PathBuf]) -> Result<clip_list::Held> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let new = Session::stems(&self.path, files)?;
        if new.sample_rate != doc.sample_rate {
            return Err("match the session sample rate before import".into());
        }
        let clips = new.tracks.into_iter().flat_map(|t| t.clips);
        let mut held = self.grip(clips.collect::<Vec<Clip>>())?;
        held.files = true;
        Ok(held)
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
        let (path, ctrl) = self.workspace.heard.as_ref()?;
        let sounds = !ctrl.done.load(Relaxed) && !ctrl.retire.load(Relaxed);
        sounds.then_some(path.as_path())
    }
    pub(super) fn hush_file(&mut self) {
        self.workspace.void();
        if let Some((_, ctrl)) = self.workspace.heard.take() {
            ctrl.retire.store(true, Relaxed);
        }
    }
    /// Plays a file by itself, or ends that.
    fn hear_file(&mut self, path: PathBuf) {
        if self.file_heard() == Some(&path) {
            return self.hush_file();
        }
        let own = &self.workspace;
        let coming = own.load.as_ref().filter(|(_, job)| !job.stop.load(Relaxed));
        let same = coming.is_some_and(|l| l.0 == path) || own.next.as_ref() == Some(&path);
        self.workspace.void();
        if same {
            return;
        }
        if self.workspace.load.is_some() {
            // One after the other is read.
            self.workspace.next = Some(path);
            return;
        }
        let file = path.clone();
        let job = Job::new(move |stop, out| {
            let load = || -> Result<_> {
                let project = file.with_extension("brotools");
                let mut one = Session::stems(&project, std::slice::from_ref(&file))?;
                let mut clip = one.tracks.remove(0).clips.remove(0);
                let mut pool = MediaPool::default();
                let read = pool.read(&file, LONGEST, &|| stop.load(Relaxed))?;
                let (rate, frames, digest) = read;
                one.sample_rate = rate;
                (clip.frames, clip.sha256) = (frames, Some(digest));
                let one = clip_list::alone(&one, &project, &clip)?;
                let player = one.audition(&project, &mut pool)?;
                Ok((player, frames as f64 / f64::from(rate)))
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
        let done = loaded.map_err(Into::into);
        let done = done.and_then(|(player, length)| self.play_alone(player, length));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.status = match done {
            Ok(ctrl) => {
                self.workspace.heard = ctrl.map(|ctrl| (path.clone(), ctrl));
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

    fn wait(w: &mut Window) {
        let end = Instant::now() + Duration::from_secs(20);
        while w.studio.workspace.scan.is_some() && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
            w.studio.workspace.follow();
        }
        assert!(w.studio.workspace.scan.is_none());
    }
    fn names(w: &Window) -> Vec<String> {
        let rows = &w.studio.workspace.rows;
        rows.iter().map(|e| e.name.clone()).collect()
    }
    /// Files below a folder are found, come to the tracks and the Clip List, and a
    /// session opens once the changes may go.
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
        assert_eq!(names(&w), ["Drums", "one.wav", "tools.brotools", "two.wav"]);
        let own = &mut w.studio.workspace;
        (own.sort, own.descending) = (Field::Length, false);
        (own.field, own.how, own.word) = (Field::Channels, How::AtLeast, "2".into());
        own.search();
        wait(&mut w);
        assert_eq!(names(&w), ["Snare.wav"]);
        let own = &mut w.studio.workspace;
        (own.field, own.how, own.word) = (Field::Name, How::Contains, "SNARE".into());
        own.search();
        wait(&mut w);
        assert_eq!(names(&w), ["Snare.wav"]);
        let snare = w.studio.workspace.rows[0].clone();
        let shown = FIELDS.map(|f| snare.text(f.0));
        let wanted = ["Snare.wav", "WAV File", "0:02", "48000", "24", "2"];
        assert_eq!(shown[..6], wanted);
        let wave = brotools_engine::outline(&snare.path, 4, || false)?;
        assert_eq!(wave, [[0., 0.], [0., 0.], [0.5, 0.5], [0.5, 0.5]]);

        let along = w.studio.workspace.along(0);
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
}
