//! The Clip List: its rows, the menu at its head, and dragging clips from it
//! to tracks.
use super::*;
#[path = "fit_listed.rs"]
mod fit_listed;
use brotools_engine::{Clip, Laying, Noted, Row, Seat};
use egui::{Button, Key, RichText};
use skin::*;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
    rc::Rc,
};
use tracks::{list_head, row};

pub(super) const LOOSE: &str = "Drag this clip onto an audio track";
/// How long the files of the list are taken for what they were.
const WATCH: Duration = Duration::from_secs(3);
const CHANGED: &str = "the session changed meanwhile, so nothing was placed";
/// The name a clip has in the list.
pub(super) fn title(clip: &Clip) -> String {
    clip.listed_name()
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) enum By {
    #[default]
    Name,
    Length,
    Start,
    End,
    File,
    FileLength,
    Width,
    Original,
    User,
    Rating,
    Amp,
}
/// A row as it shows.
struct Shown {
    row: Row,
    original: Option<u64>,
    user: Option<u64>,
    rating: Option<u8>,
    amp: Option<&'static str>,
    /// Its name with all that tells it from others.
    label: String,
    /// The letters of it where others go on in another way.
    places: Vec<usize>,
    /// What fits in a column of this width.
    short: RefCell<Option<(f32, String)>>,
    /// Where it is on tracks.
    spots: Vec<(usize, usize)>,
    /// A track has it, be it on a playlist that does not show.
    used: bool,
    /// The time of the first of them, or the last one it had.
    start: u64,
    /// It plays a recording from one end to the other.
    whole: bool,
    /// How many channels its file has. None if a recording cannot be read.
    channels: Option<u16>,
    /// It is a MIDI clip.
    notes: bool,
}
/// What decides which rows show, and in which order.
#[derive(Clone, PartialEq, Default)]
struct View {
    /// The edits of the session, and how often the files were found changed.
    state: (Revision, u64),
    find: String,
    hide: [bool; 4],
    sort: (By, bool),
}
/// The state of a session: how often it was replaced or edited, and the steps of its
/// history. It is another one after every edit, of whatever kind.
pub(super) type Revision = (u64, u64);
/// When a file was changed, and how long it is.
type Stamp = Option<(std::time::SystemTime, u64)>;
/// Length and channels of a recording, or none if it cannot be read.
type Facts = Option<(u64, u16, Option<u64>)>;
/// Files that were looked at beside the window, and what changed.
type Looked = Vec<(PathBuf, (Stamp, Facts))>;
fn look(file: &Path) -> (Stamp, Facts) {
    let read = brotools_engine::inspect_wav(file).ok();
    (
        stamp(file),
        read.map(|(spec, frames)| {
            (
                frames,
                spec.channels,
                brotools_engine::time_reference(file).ok().flatten(),
            )
        }),
    )
}
fn stamp(file: &Path) -> Stamp {
    let meta = file.metadata().ok()?;
    Some((meta.modified().ok()?, meta.len()))
}
/// What the list shows, chooses and asks.
#[derive(Default)]
pub(super) struct Bin {
    pub chosen: BTreeSet<Row>,
    /// Where Shift begins to choose from.
    anchor: Option<Row>,
    find: String,
    hide_whole: bool,
    hide_parts: bool,
    hide_audio: bool,
    hide_notes: bool,
    sort: By,
    descending: bool,
    /// Dropped clips follow each other on one track.
    in_a_row: bool,
    pub dialog: Option<Dialog>,
    files: HashMap<PathBuf, (Stamp, Facts)>,
    /// They are looked at again now and then, by a thread of their own.
    watch: Option<thread::JoinHandle<Looked>>,
    watched: Option<Instant>,
    /// There is reason to do that at once.
    hurry: bool,
    /// The session these files are from.
    home: PathBuf,
    looked: u64,
    view: View,
    rows: Rc<Vec<Shown>>,
    /// The clip that was last played from the list.
    heard: Option<(Row, Arc<Control>)>,
}
/// A place to drop clips: a track or none, the time and the way.
type Goal = (Option<usize>, u64, Laying);
type Outline = std::result::Result<Vec<Seat>, String>;
/// Clips on their way from the list to tracks, and whether each is stereo. They
/// belong to the session as it was when they were taken up.
#[derive(Default)]
pub(super) struct Held {
    pub clips: Vec<(Clip, bool)>,
    /// Duration of the row where the drag began, before list ordering.
    anchor: Option<u64>,
    /// They are files that the session does not have yet.
    pub files: bool,
    /// The session is to have copies of these.
    pub copies: bool,
    /// Some of them are at another sample rate, and get converted copies.
    pub converts: bool,
    /// How these files were as they were taken up.
    pub seen: Arc<[Noted]>,
    from: Revision,
    /// Where they would go, for one place of the mouse.
    outline: Option<(Goal, Outline)>,
}
impl Held {
    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// The same to refer to where it is.
    pub fn linked(&self) -> Self {
        Self {
            clips: self.clips.clone(),
            anchor: self.anchor,
            files: self.files,
            copies: false,
            converts: self.converts,
            seen: self.seen.clone(),
            from: self.from,
            outline: None,
        }
    }
}
pub(super) enum Dialog {
    Find(String),
    Stamp {
        row: Box<Row>,
        original: Option<u64>,
        typed: String,
    },
    /// Whether everything unused goes, whatever is chosen.
    Clear(bool),
    Rename {
        left: Vec<(Row, String)>,
        named: Vec<(Row, String)>,
    },
    /// How, and whether numbers go by the timeline.
    Batch(Box<(brotools_engine::BatchRename, bool)>, bool),
    Spot {
        held: Held,
        onto: Option<usize>,
        typed: String,
    },
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Do {
    Find,
    ClearFind,
    All,
    Unused,
    /// Without whole files.
    UnusedParts,
    Offline,
    Clear,
    Rename,
    Batch,
    Stamp,
    SpotStamp(bool),
    Rate(Option<u8>),
    StoreRig,
    RecallRig,
    StoreAmp,
    RecallAmp,
    ClearAmp,
    Compact,
    CopyMidi,
    ExportAudio,
    ExportDefinitions,
}
fn rating_menu(ui: &mut egui::Ui, mut pick: impl FnMut(Do)) {
    ui.menu_button("Bro Amp", |ui| {
        for (label, action) in [
            ("Store from selected track", Do::StoreAmp),
            ("Recall on selected track", Do::RecallAmp),
            ("Store amp and pedals", Do::StoreRig),
            ("Recall amp and pedals", Do::RecallRig),
            ("Clear clip settings", Do::ClearAmp),
        ] {
            if ui.button(label).clicked() {
                pick(action);
                ui.close();
            }
        }
    });
    ui.menu_button("Rating", |ui| {
        for n in (0..=5).rev() {
            let label = match n {
                0 => "Clear Rating".to_owned(),
                1 => "1 star".to_owned(),
                _ => format!("{n} stars"),
            };
            if ui.button(label).clicked() {
                pick(Do::Rate((n != 0).then_some(n)));
                ui.close();
            }
        }
    });
}
impl Bin {
    /// Another session has other clips. How the list shows them stays.
    pub fn forget(&mut self) {
        self.chosen.clear();
        self.anchor = None;
        self.find.clear();
        self.dialog = None;
        self.look_again();
        // What was heard may no longer be there to be asked to end.
        if let Some((_, ctrl)) = self.heard.take() {
            ctrl.retire.store(true, Relaxed);
        }
    }
    /// Files can have come or gone.
    fn look_again(&mut self) {
        self.files.clear();
        self.watch = None;
        self.looked += 1;
    }
    fn facts(&mut self, project: &Path, file: &Path) -> Facts {
        if let Some((_, known)) = self.files.get(file) {
            return *known;
        }
        let found = look(&folder_of(project).join(file));
        self.files.insert(file.to_owned(), found);
        found.1
    }
    /// When the window should ask for what the thread found.
    fn next_look(&self) -> Duration {
        match self.watch.is_some() || self.hurry {
            true => Duration::from_millis(100),
            false => WATCH,
        }
    }
    /// Look at all files again from time to time, without holding up the window.
    fn watch(&mut self, project: &Path) {
        if self.watch.as_ref().is_some_and(|w| w.is_finished())
            && let Some(Ok(found)) = self.watch.take().map(|w| w.join())
            && !found.is_empty()
        {
            self.files.extend(found);
            self.looked += 1;
        }
        let since = self.watched.get_or_insert_with(Instant::now);
        if self.watch.is_some() || !self.hurry && since.elapsed() < WATCH || self.home != project {
            return;
        }
        self.watched = Some(Instant::now());
        self.hurry = false;
        let known = self.files.iter().map(|(f, k)| (f.clone(), *k));
        let known = known.collect::<Vec<_>>();
        let home = folder_of(project).to_owned();
        let work = move || {
            let changed = |(file, was): (PathBuf, (Stamp, Facts))| {
                let full = home.join(&file);
                // One that could not be read is always tried again.
                let same = was.1.is_some() && stamp(&full) == was.0;
                let now = if same { was } else { look(&full) };
                (now != was).then_some((file, now))
            };
            known.into_iter().filter_map(changed).collect()
        };
        // Without a thread it is tried again the next time.
        self.watch = thread::Builder::new().spawn(work).ok();
    }
    /// Bring the rows up to date. What does not show is not chosen either.
    fn sync(&mut self, project: &Path, doc: &Session, revision: Revision) {
        if self.home != project {
            self.home = project.to_owned();
            self.look_again();
        }
        let view = View {
            state: (revision, self.looked),
            find: self.find.to_lowercase(),
            hide: [
                self.hide_whole,
                self.hide_parts,
                self.hide_audio,
                self.hide_notes,
            ],
            sort: (self.sort, self.descending),
        };
        if self.view == view {
            return;
        }
        let mut rows = Vec::new();
        for (row, listed) in doc.clip_list() {
            let mut left = self.facts(project, &row.media);
            if listed.clip.holds_notes() {
                // It has no file that could be missing.
                left = Some((u64::MAX, 1, None));
            }
            let right = row.right.as_ref().map(|r| self.facts(project, r));
            let both = left.filter(|_| right != Some(None));
            let full = |f: (u64, u16, Option<u64>)| row.offset == 0 && row.frames == f.0;
            let amp = listed.clip.props.amp.as_ref().map(|p| {
                if p.get("amp_on") == Some(&0.) {
                    return "Off";
                }
                match p.get("voice").copied().unwrap_or(1.) as u8 {
                    0 => "Clean",
                    2 => "Crunch",
                    3 => "Lead",
                    _ => "Edge",
                }
            });
            rows.push(Shown {
                amp,
                user: listed.clip.user_stamp(doc.sample_rate),
                original: both
                    .and_then(|f| f.2)
                    .filter(|&n| {
                        n < 86400 * u64::from(doc.sample_rate)
                            && right.is_none_or(|f| f.and_then(|r| r.2) == Some(n))
                    })
                    .and_then(|stamp| stamp.checked_add(row.offset))
                    .map(|n| n % (86400 * u64::from(doc.sample_rate).max(1))),
                rating: listed.clip.props.rating,
                label: {
                    let mut title = match listed.clip.props.rating {
                        Some(n) => format!("{} [{n}/5]", row.name),
                        None => row.name.clone(),
                    };
                    if let Some(voice) = amp {
                        title.push_str(&format!(" [Bro Amp · {voice}]"));
                        for p in listed.clip.props.pedals.iter() {
                            let name =
                                brotools_engine::plugins::spec(&p.plugin).map_or("?", |s| s.name);
                            let bypass = if p.bypass { " off" } else { "" };
                            title.push_str(&format!(" [{}: {name}{bypass}]", p.slot + 1));
                        }
                    }
                    title
                },
                places: vec![],
                short: RefCell::default(),
                used: listed.is_used(),
                spots: listed.spots,
                start: listed.clip.start,
                whole: both.is_some_and(full) && right.flatten().is_none_or(full),
                channels: both.map(|f| f.1),
                notes: listed.clip.holds_notes(),
                row,
            });
        }
        name_apart(&mut rows, doc.sample_rate);
        mark_places(&mut rows);
        rows.retain(|shown| {
            shown.row.name.to_lowercase().contains(&view.find)
                && match (shown.notes, shown.whole) {
                    (true, _) => !self.hide_notes,
                    (_, whole) => {
                        let part = if whole {
                            self.hide_whole
                        } else {
                            self.hide_parts
                        };
                        !part && !self.hide_audio
                    }
                }
        });
        let files = &self.files;
        let key = |shown: &Shown| match self.sort {
            By::Original => shown.original.unwrap_or(u64::MAX),
            By::Rating => u64::from(shown.rating.unwrap_or(0)),
            By::User => shown.user.unwrap_or(u64::MAX),
            By::Length => shown.row.frames,
            By::Start => shown.row.offset,
            By::End => shown.row.offset.saturating_add(shown.row.frames),
            By::FileLength => files[&shown.row.media].1.map_or(0, |f| f.0),
            By::Width => u64::from(shown.is_wide()),
            By::Name | By::File | By::Amp => 0,
        };
        match self.sort {
            // The rows come by name. Whole files lead their parts.
            By::Name => rows.sort_by(|a, b| {
                let name = a.row.name.cmp(&b.row.name);
                name.then(b.whole.cmp(&a.whole))
            }),
            By::Amp => rows.sort_by_key(|s| s.amp),
            By::File => rows.sort_by(|a, b| a.row.media.file_name().cmp(&b.row.media.file_name())),
            _ => rows.sort_by_key(key),
        }
        if self.descending {
            rows.reverse();
        }
        if !self.chosen.is_empty() {
            let there = rows.iter().map(|s| &s.row).collect::<HashSet<_>>();
            self.chosen.retain(|row| there.contains(row));
        }
        (self.view, self.rows) = (view, rows.into());
    }
    /// The first row whose name begins like this, by name.
    pub fn begins(&self, word: &str) -> Option<Row> {
        let rows = self
            .rows
            .iter()
            .map(|s| (s.row.name.to_lowercase(), &s.row));
        let rows = rows.filter(|(name, _)| name.starts_with(word));
        let first = rows.reduce(|a, b| if b.0 < a.0 { b } else { a });
        first.map(|(_, row)| row.clone())
    }
    /// Whether a row is one of the selected ones, for the eye and for every command.
    fn is_on(&self, shown: &Shown, sought: Option<&Row>, spot: Option<(usize, usize)>) -> bool {
        match (self.chosen.is_empty(), sought) {
            (false, _) => self.chosen.contains(&shown.row),
            (_, Some(sought)) => *sought == shown.row,
            _ => spot.is_some_and(|s| shown.spots.contains(&s)),
        }
    }
    fn menu(&mut self, ui: &mut egui::Ui, any: bool) -> Option<Do> {
        let mut out = None;
        let mut item = |ui: &mut egui::Ui, on: bool, name: &str, what| {
            if ui.add_enabled(on, Button::new(name)).clicked() {
                ui.close();
                out = Some(what);
            }
        };
        ui.menu_button("Select", |ui| {
            item(ui, true, "All", Do::All);
            item(ui, true, "Unused", Do::Unused);
            let name = "Unused Audio Except Whole Files";
            item(ui, true, name, Do::UnusedParts);
            item(ui, true, "Offline", Do::Offline);
        });
        item(ui, true, "Find…", Do::Find);
        item(ui, !self.find.is_empty(), "Clear Find", Do::ClearFind);
        ui.menu_button("Show", |ui| {
            let mut filters = [
                (&mut self.hide_whole, "Whole File Clips"),
                (&mut self.hide_parts, "Subclips"),
                (&mut self.hide_audio, "Audio"),
                (&mut self.hide_notes, "MIDI"),
            ];
            let mut whole = None;
            for (hidden, name) in &mut filters {
                let mut on = !**hidden;
                let press = ui.checkbox(&mut on, *name);
                if press.changed() {
                    **hidden = !on;
                }
                if menus::all(&press) {
                    whole = Some(!on);
                }
            }
            if let Some(hide) = whole {
                for (hidden, _) in filters {
                    *hidden = hide;
                }
            }
            menus::later(ui, &["Video", "Groups", "Auto-Created", "File Name"]);
        });
        ui.menu_button("Sort by", |ui| {
            menus::later(ui, &["Clip Type"]);
            for (by, name) in [
                (By::Name, "Name"),
                (By::Rating, "Rating"),
                (By::Amp, "Bro Amp voice"),
                (By::Length, "Length"),
                (By::Start, "Start in Parent"),
                (By::End, "End in Parent"),
                (By::File, "File Name"),
                (By::FileLength, "File Length"),
                (By::Width, "Track Format/Width"),
                (By::Original, "Original Time Stamp"),
                (By::User, "User Time Stamp"),
            ] {
                skin::radio_value(ui, &mut self.sort, by, name);
            }
            menus::later(ui, &["Disk Name"]);
            ui.separator();
            skin::radio_value(ui, &mut self.descending, false, "Ascending");
            skin::radio_value(ui, &mut self.descending, true, "Descending");
        });
        ui.separator();
        item(ui, any, "Clear…", Do::Clear);
        item(ui, any, "Rename…", Do::Rename);
        item(ui, any, "Batch Rename…", Do::Batch);
        item(ui, any, board::COPY_MIDI, Do::CopyMidi);
        item(ui, any, "Export Clip Definitions…", Do::ExportDefinitions);
        item(ui, any, "Export Clips as Files…", Do::ExportAudio);
        item(ui, any, "Time Stamp…", Do::Stamp);
        item(ui, any, "Spot to Original Time Stamp", Do::SpotStamp(false));
        item(ui, any, "Spot to User Time Stamp", Do::SpotStamp(true));
        item(ui, any, "Compact to New Files", Do::Compact);
        ui.add_enabled_ui(any, |ui| rating_menu(ui, |d| out = Some(d)));
        let rest = ["Auto Rename…"];
        menus::later(ui, &rest);
        ui.separator();
        ui.menu_button("Timeline Drop Order", |ui| {
            skin::radio_value(ui, &mut self.in_a_row, false, "Top to Bottom");
            skin::radio_value(ui, &mut self.in_a_row, true, "Left to Right");
        });
        out
    }
}
fn definitions_to(project: &Path, rate: u32, clips: &[Clip], path: &Path) -> Result<()> {
    let parent = path.parent().ok_or("choose a folder")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    use std::io::Write;
    let mut out = std::io::BufWriter::new(temp.as_file_mut());
    out.write_all(br#"{"version":1,"sample_rate":"#)?;
    serde_json::to_writer(&mut out, &rate)?;
    out.write_all(br#","media_root":"#)?;
    serde_json::to_writer(&mut out, folder_of(project))?;
    out.write_all(br#","clips":"#)?;
    serde_json::to_writer_pretty(&mut out, clips)?;
    out.write_all(b"}")?;
    out.flush()?;
    drop(out);
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    Ok(())
}
fn folder_of(project: &Path) -> &Path {
    project.parent().unwrap_or(Path::new(""))
}
impl Shown {
    fn is_wide(&self) -> bool {
        let two = self.row.channel.is_none() && self.channels == Some(2);
        self.row.right.is_some() || two
    }
}
/// Rows of one name also show the folder, where they are of different recordings,
/// and otherwise which part of it they are.
fn name_apart(rows: &mut [Shown], rate: u32) {
    let mut same = HashMap::<_, (HashSet<_>, HashMap<_, usize>)>::new();
    for Shown { row, .. } in &*rows {
        let source = (row.media.clone(), row.right.clone());
        let named = same.entry(row.name.clone()).or_default();
        named.0.insert(source.clone());
        *named.1.entry((source, row.channel)).or_default() += 1;
    }
    for shown in rows {
        let row = &shown.row;
        let (files, parts) = &same[&row.name];
        if let Some(side) = row.channel {
            shown.label += if side == 0 { ".L" } else { ".R" };
        }
        if files.len() > 1 {
            let folders = std::iter::once(&row.media).chain(&row.right);
            let folders = folders.filter_map(|m| m.parent());
            let mut folders = folders
                .map(|f| f.display().to_string())
                .filter(|f| !f.is_empty())
                .collect::<Vec<_>>();
            folders.dedup();
            if !folders.is_empty() {
                shown.label += &format!(" ({})", folders.join(" + "));
            }
        }
        let source = (row.media.clone(), row.right.clone());
        if parts[&(source, row.channel)] > 1 && !shown.whole {
            let end = row.offset.saturating_add(row.frames);
            let [from, to] = [row.offset, end].map(|at| rulers::minutes(at, rate));
            shown.label += &format!(" ({from}–{to})");
        }
    }
}
/// Finds where each label parts from any other one: in the order of the alphabet, those
/// before it and those behind it.
fn mark_places(rows: &mut [Shown]) {
    let mut order = (0..rows.len()).collect::<Vec<_>>();
    order.sort_by(|a, b| rows[*a].label.cmp(&rows[*b].label));
    for _ in 0..2 {
        let (mut open, mut last) = (Vec::new(), None::<usize>);
        for &n in &order {
            if let Some(last) = last.replace(n) {
                let both = rows[last].label.chars().zip(rows[n].label.chars());
                let same = both.take_while(|(a, b)| a == b).count();
                open.retain(|at| *at < same);
                open.push(same);
            }
            rows[n].places.extend(&open);
        }
        order.reverse();
    }
}
/// Clips for new tracks: one for each, or all of a width together.
fn sets(clips: &[(Clip, bool)], in_a_row: bool) -> Vec<Vec<(Clip, bool)>> {
    if !in_a_row {
        return clips.iter().map(|c| vec![c.clone()]).collect();
    }
    let of = |wide| clips.iter().filter(move |c| c.1 == wide).cloned();
    let sets = [false, true].map(|wide| of(wide).collect::<Vec<_>>());
    sets.into_iter().filter(|w| !w.is_empty()).collect()
}
/// Puts clips on this track and those below it, or on new tracks behind all
/// others.
fn drop_on(doc: &mut Session, clips: &[(Clip, bool)], (onto, at, how): Goal) -> Result<Vec<Seat>> {
    if let Some(track) = onto {
        let plan = doc.plan_drop(clips, track, at, how)?;
        doc.lay(&plan)?;
        return Ok(plan.seats);
    }
    let mut seats = Vec::new();
    for set in sets(clips, how.in_a_row) {
        let name = title(&set[0].0);
        let name = name.strip_suffix(" (Stereo)").unwrap_or(&name).to_owned();
        let new = dialogs::audio_tracks(doc, &[(name, set[0].1)]);
        let to = doc.tracks.len();
        doc.tracks.extend(new);
        let plan = doc.plan_drop(&set, to, at, how)?;
        doc.lay(&plan)?;
        seats.extend(plan.seats);
    }
    Ok(seats)
}
/// Where `drop_on` puts them, tried on a copy of no more than the tracks that get
/// any.
fn outline(doc: &Session, clips: &[(Clip, bool)], goal: Goal) -> Result<Vec<Seat>> {
    if let (Some(track), at, how) = goal {
        let plan = doc.plan_drop(clips, track, at, how)?;
        doc.try_plan(&plan)?;
        return Ok(plan.seats);
    }
    // New tracks are alike in every session.
    let mut bare = Session {
        sample_rate: doc.sample_rate,
        pan_depth: doc.pan_depth,
        ..blank()
    };
    let mut seats = drop_on(&mut bare, clips, goal)?;
    for (track, _) in seats.iter_mut().flat_map(|s| &mut s.parts) {
        *track += doc.tracks.len();
    }
    Ok(seats)
}
/// A session with nothing but this clip, at its beginning.
pub(super) fn alone(doc: &Session, project: &Path, clip: &Clip) -> Result<Session> {
    let mut one = Session {
        sample_rate: doc.sample_rate,
        pan_depth: doc.pan_depth,
        ..blank()
    };
    let wide = clip.is_wide(project)?;
    one.tracks = dialogs::audio_tracks(&one, &[("Audition".into(), wide)]);
    one.lay_clip(project, clip, 0, 0, (false, false))?;
    Ok(one)
}
/// The most of a label that fits. Its beginning stays, and every word or time that tells
/// it from another one, or only the letter that does if there is no room for more.
pub(super) fn shortened(label: &str, places: &[usize], fits: &dyn Fn(&str) -> bool) -> String {
    if fits(label) {
        return label.into();
    }
    let letters = label.chars().collect::<Vec<_>>();
    let word = |n: &usize| letters[*n].is_alphanumeric() || ".:".contains(letters[*n]);
    let text = |stays: &[bool], first: usize| {
        let shows = |n: usize| n < first || stays.get(n).is_none_or(|s| *s);
        let mut out = String::new();
        for (n, letter) in letters.iter().enumerate() {
            // A gap of one letter would take as much room.
            match shows(n) || (n == 0 || shows(n - 1)) && shows(n + 1) {
                true => out.push(*letter),
                false if out.ends_with('…') => {}
                false => out.push('…'),
            }
        }
        out
    };
    let places = places.iter().copied().filter(|at| *at < letters.len());
    let places = places.collect::<BTreeSet<_>>();
    let mut stays = vec![false; letters.len()];
    places.iter().for_each(|at| stays[*at] = true);
    // Whole words, the last ones first, as long as some of the name is left.
    let mut tried = letters.len();
    for &at in places.iter().rev() {
        if at >= tried {
            // The same word again.
            continue;
        }
        let mut more = stays.clone();
        let before = (0..at).rev().take_while(word);
        tried = at - if word(&at) { before.clone().count() } else { 0 };
        let behind = (at + 1..letters.len()).take_while(word);
        before.chain(behind).for_each(|n| more[n] = true);
        if fits(&text(&more, 3)) {
            stays = more;
        }
    }
    let (mut low, mut high) = (1, letters.len() + 1);
    while high - low > 1 {
        let middle = (low + high) / 2;
        match fits(&text(&stays, middle)) {
            true => low = middle,
            false => high = middle,
        }
    }
    text(&stays, low)
}
/// The name of a row. Whole files are bold, and those that are missing slant.
fn name_row(ui: &egui::Ui, at: Rect, ink: C, shown: &Shown, offline: bool) {
    let format = egui::TextFormat {
        font_id: egui::FontId::proportional(11.),
        color: ink,
        italics: offline,
        ..Default::default()
    };
    let p = ui.painter();
    let lay = |text: &str, wide: f32| {
        let mut job = egui::text::LayoutJob::single_section(text.into(), format.clone());
        job.break_on_newline = false;
        job.wrap = egui::text::TextWrapping::truncate_at_width(wide);
        p.layout_job(job)
    };
    let room = at.width() - 0.5;
    let mut short = shown.short.borrow_mut();
    if short.as_ref().is_none_or(|s| s.0 != room) {
        let fits = |text: &str| lay(text, f32::INFINITY).size().x <= room;
        *short = Some((room, shortened(&shown.label, &shown.places, &fits)));
    }
    let galley = lay(short.as_ref().map_or("", |s| &s.1), room);
    let place = pos2(at.left(), at.center().y - galley.size().y / 2.);
    if shown.whole {
        // The font of the windows has no bold letters.
        p.galley(place + vec2(0.5, 0.), galley.clone(), ink);
    }
    p.galley(place, galley, ink);
}

impl Studio {
    /// The state of the session, for whatever was made from it.
    pub(super) fn revision(&self) -> Revision {
        (self.edits, self.history.revision())
    }
    /// Bring the list up to date with the session.
    pub(super) fn sync_list(&mut self) {
        let revision = self.revision();
        if let Some(doc) = &self.doc {
            self.clip_list.sync(&self.path, doc, revision);
        }
    }
    pub(super) fn show_guitar_clips(&mut self, files: Vec<std::path::PathBuf>) {
        let Some(doc) = &self.doc else { return };
        let home = self.path.parent().unwrap_or(Path::new(""));
        let files = files.into_iter().collect::<HashSet<_>>();
        let rows = doc
            .clip_list()
            .into_iter()
            .filter(|(row, listed)| {
                listed.clip.props.amp.is_some()
                    && row.notes.is_none()
                    && (files.contains(&home.join(&row.media))
                        || row
                            .right
                            .as_ref()
                            .is_some_and(|p| files.contains(&home.join(p))))
            })
            .map(|(row, _)| row)
            .collect::<BTreeSet<_>>();
        if rows.is_empty() {
            self.status = "No Bro Amp settings for these paths in the current session".into();
            return;
        }
        self.picked();
        self.selection = None;
        self.show.clips = true;
        let bin = &mut self.clip_list;
        bin.find.clear();
        bin.hide_audio = false;
        bin.hide_whole = false;
        bin.hide_parts = false;
        bin.sort = By::Amp;
        bin.anchor = None;
        bin.chosen = rows;
        bin.look_again();
        self.sync_list();
        self.status = format!(
            "Selected {} guitar clip(s) in the Clip List",
            self.clip_list.chosen.len()
        );
    }
    /// The rows a command is for: those that show as selected.
    fn listed_rows(&mut self) -> BTreeSet<Row> {
        self.sync_list();
        let sought = self.board.sought.as_ref().map(|s| &s.0);
        let rows = self.clip_list.rows.iter();
        let on = rows.filter(|s| self.clip_list.is_on(s, sought, self.selection));
        on.map(|s| s.row.clone()).collect()
    }
    /// Take up clips, for this session as it is now.
    pub(super) fn grip(&self, clips: Vec<Clip>) -> Result<Held> {
        self.doc.as_ref().ok_or("open a session")?;
        let with_width = |c: Clip| Ok((c.off_track(), c.is_wide(&self.path)?));
        Ok(Held {
            clips: clips.into_iter().map(with_width).collect::<Result<_>>()?,
            anchor: None,
            files: false,
            copies: false,
            converts: false,
            seen: Default::default(),
            from: self.revision(),
            outline: None,
        })
    }
    /// Whether nothing happened to the session that these clips and the places of
    /// its tracks were taken from.
    fn is_current(&self, held: &Held) -> bool {
        self.doc.is_some() && held.from == self.revision()
    }
    /// The clips of these rows, in the order of the list.
    fn clips_of_rows(&self, rows: &BTreeSet<Row>) -> Vec<Clip> {
        let Some(doc) = &self.doc else {
            return vec![];
        };
        let list = doc.clip_list();
        let shown = self.clip_list.rows.iter().filter(|s| rows.contains(&s.row));
        let clips = shown.filter_map(|s| Some(list.get(&s.row)?.clip.off_track()));
        clips.collect()
    }
    /// Every recording the session uses. Click one to go to it.
    pub(super) fn clip_list(&mut self, ui: &mut egui::Ui) {
        // Files from the Workspace come to the list where they are let go.
        let whole = ui.max_rect();
        let let_go = ui.input(zooming::released).map(|r| r.0);
        if self.held_clips.files
            && let_go.is_some_and(|at| whole.contains(at) && !self.workspace.covers(at))
        {
            let held = self.put_down(ui.ctx());
            if let Err(e) = self.list_files(&held) {
                self.status = format!("Error · {e}");
            }
        }
        let name = match self.clip_list.find.as_str() {
            "" => "CLIPS".into(),
            find => format!("CLIPS “{find}”"),
        };
        let head = list_head(ui, &name);
        let place = head.right_center() - vec2(36., 0.);
        let place = Rect::from_center_size(place, vec2(32., 12.));
        let on = self.board.focus == focus::Focus::Clips;
        if tracks::field(ui, place, "Clip List Keyboard Focus", "a–z", on).clicked() {
            self.board.press_focus(focus::Focus::Clips);
        }
        if self.doc.is_none() {
            return;
        }
        // A drive can have been connected while another window was in front.
        let back = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(true));
        if ui.input(|i| i.events.iter().any(back)) {
            self.clip_list.hurry = true;
        }
        let mut act = None;
        let place = Rect::from_min_max(pos2(head.right() - 18., head.top()), head.max);
        let press = ui.interact(place, ui.id().with("clips menu"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clip List menu")
        });
        icons::mark(ui, place, "menu-round", LABEL);
        if press.clicked() {
            self.clip_list.hurry = true;
        }
        if egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&press))
            || press.clicked()
        {
            let any = !self.listed_rows().is_empty();
            egui::Popup::menu(&press).show(|ui| act = self.clip_list.menu(ui, any));
        }
        self.clip_list.watch(&self.path);
        ui.ctx().request_repaint_after(self.clip_list.next_look());
        self.sync_list();
        let Some(doc) = &self.doc else { return };
        let rows = self.clip_list.rows.clone();
        let bin = &mut self.clip_list;
        let sought = self.board.sought.as_ref();
        let (seek, sought) = (sought.is_some_and(|s| s.1), sought.map(|s| &s.0));
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if seek && let Some(n) = rows.iter().position(|s| Some(&s.row) == sought) {
            area = area.vertical_scroll_offset(n as f32 * 16.);
        }
        // Which rows are seen goes by this too.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.);
        let (mut pressed, mut held) = (None, None);
        let selection = self.selection;
        area.show_rows(ui, 16., rows.len(), |ui, seen| {
            for n in seen {
                let shown = &rows[n];
                let on = bin.is_on(shown, sought, selection);
                let (r, press) = row(ui, n, on);
                let icon = Rect::from_min_size(r.min, vec2(18., r.height()));
                let spot = shown.spots.first();
                let ink = spot.map_or(LABEL, |&(i, j)| tracks::clip_color(doc, i, j));
                icons::mark(ui, icon, "track-audio", ink);
                let place = Rect::from_min_max(r.min + vec2(20., 0.), r.max);
                let offline = shown.channels.is_none();
                let ink = if offline { LABEL } else { C::WHITE };
                name_row(ui, place, ink, shown, offline);
                press.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &shown.label)
                });
                if press.clicked() {
                    pressed = Some(n);
                }
                if press.drag_started() {
                    held = Some((n, on));
                }
                egui::Popup::context_menu(&press).show(|ui| {
                    if !on {
                        bin.chosen = BTreeSet::from([shown.row.clone()]);
                    }
                    rating_menu(ui, |d| act = Some(d));
                    for (name, what) in [
                        ("Compact to New Files", Do::Compact),
                        ("Time Stamp…", Do::Stamp),
                        ("Spot to Original Time Stamp", Do::SpotStamp(false)),
                        ("Spot to User Time Stamp", Do::SpotStamp(true)),
                        ("Clear…", Do::Clear),
                        ("Rename…", Do::Rename),
                        ("Batch Rename…", Do::Batch),
                        (board::COPY_MIDI, Do::CopyMidi),
                        ("Export Clip Definitions…", Do::ExportDefinitions),
                        ("Export Clips as Files…", Do::ExportAudio),
                    ] {
                        if ui.button(name).clicked() {
                            ui.close();
                            act = Some(what);
                        }
                    }
                    menus::later(ui, &["Spot to Edit Insertion"]);
                });
            }
        });
        ui.spacing_mut().item_spacing.y = gap;
        if let Some((n, on)) = held {
            // All that is selected comes along, in the order of the list.
            let anchor = rows[n].row.frames;
            let along = match on {
                true => self.listed_rows(),
                false => BTreeSet::from([rows[n].row.clone()]),
            };
            // A fader that was moved is an edit of its own ahead of this.
            self.commit_pending_mix();
            match self.grip(self.clips_of_rows(&along)) {
                Ok(mut held) => {
                    held.anchor = Some(anchor);
                    self.held_clips = held;
                }
                Err(e) => self.status = format!("Error · {e}"),
            }
        }
        if let Some((_, first)) = &mut self.board.sought {
            *first = false;
        }
        if let Some(n) = pressed {
            let shown = &rows[n];
            let keys = zooming::clicked_with(ui.ctx());
            if keys.alt && start::is_held(keys) {
                self.spot_listed(&shown.row);
            } else if keys.alt {
                self.hear_listed(&shown.row);
            } else if keys.shift || keys.command {
                let mut chosen = self.listed_rows();
                if keys.shift {
                    let to = self.clip_list.anchor.as_ref();
                    let from = to.and_then(|a| rows.iter().position(|s| s.row == *a));
                    let range = from.map_or(n..=n, |from| from.min(n)..=from.max(n));
                    chosen.extend(rows[range].iter().map(|s| s.row.clone()));
                } else {
                    if !chosen.remove(&shown.row) {
                        chosen.insert(shown.row.clone());
                    }
                    self.clip_list.anchor = Some(shown.row.clone());
                }
                self.board.sought = None;
                self.selection = None;
                self.clip_list.chosen = chosen;
            } else {
                self.click_listed(&shown.row);
            }
        }
        if let Some(what) = act {
            self.clip_list_do(what);
        }
    }
    /// Select a row, and go to its clip.
    pub(super) fn search_clip(&mut self, row: &Row) {
        self.sync_list();
        if !self.clip_list.rows.iter().any(|s| s.row == *row) {
            let bin = &mut self.clip_list;
            bin.find.clear();
            bin.hide_whole = false;
            bin.hide_parts = false;
            bin.hide_audio = false;
            bin.hide_notes = false;
        }
        self.click_listed(row);
    }
    pub(super) fn click_listed(&mut self, row: &Row) {
        self.sync_list();
        let rows = self.clip_list.rows.clone();
        let Some(shown) = rows.iter().find(|s| s.row == *row) else {
            return;
        };
        self.picked();
        // A place that can be seen comes before one that is hidden.
        let seen = |s: &&(usize, usize)| self.doc.as_ref().is_some_and(|d| board::seen(d, s.0));
        match shown.spots.iter().find(seen).or(shown.spots.first()) {
            Some(&(i, j)) => {
                if self.doc.as_ref().is_some_and(|d| board::seen(d, i)) {
                    self.pick_clip(i, j);
                    self.reveal = Some(i);
                } else {
                    self.status = "This clip is on a hidden track".into();
                }
                self.action(Action::Place(shown.start));
            }
            None => {
                self.selection = None;
                self.board.sought = Some((row.clone(), false));
                self.status = LOOSE.into();
            }
        }
        self.clip_list.chosen = BTreeSet::from([row.clone()]);
        self.clip_list.anchor = Some(row.clone());
    }
    /// Play a clip by itself, or end that.
    pub(super) fn hear_listed(&mut self, row: &Row) {
        let sounds = |c: &Control| !c.done.load(Relaxed) && !c.retire.load(Relaxed);
        let heard = self.clip_list.heard.as_ref();
        if heard.is_some_and(|(own, ctrl)| own == row && sounds(ctrl)) {
            self.clip_list.heard = None;
            return self.quiet_auditions();
        }
        // Until this one plays, the other one does.
        match self.try_listed(row) {
            Ok(()) => self.status = format!("Playing {}", row.name),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    fn may_hear(&self) -> Result<()> {
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        if self.playback.is_some() && !self.paused {
            return Err("stop playback to hear a clip from the list".into());
        }
        Ok(())
    }
    fn try_listed(&mut self, row: &Row) -> Result<()> {
        self.may_hear()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let list = doc.clip_list();
        let clip = &list.get(row).ok_or("this clip is gone")?.clip;
        let one = alone(doc, &self.path, clip)?;
        let length = clip.frames as f64 / f64::from(one.sample_rate);
        drop(list);
        let player = one.audition(&self.path, &mut self.pool)?;
        let play = self.play_alone(player, length).map_err(|e| {
            format!("Cannot audition this clip. Check the output in Playback Engine. {e}")
        })?;
        self.clip_list.heard = play.map(|ctrl| (row.clone(), ctrl));
        Ok(())
    }
    /// Plays what `alone` made, so many seconds, in place of all that is heard beside
    /// the transport.
    pub(super) fn play_alone(
        &mut self,
        player: Player,
        length: f64,
    ) -> Result<Option<Arc<Control>>> {
        self.may_hear()?;
        self.quiet_auditions();
        self.clip_list.heard = None;
        if self.deaf() {
            return Ok(None);
        }
        let play = self.preview_audio(player)?;
        let ctrl = play.ctrl.clone();
        // It is swept away some seconds after it should be over.
        let over = Instant::now() + Duration::from_secs_f64(length);
        self.editors.ringing.push((play, over));
        Ok(Some(ctrl))
    }
    fn export_listed_rows(&mut self, rows: &BTreeSet<Row>, definitions: bool) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let clips = self.clips_of_rows(rows);
        if clips.is_empty() || clips.len() != rows.len() {
            return Err("choose visible clips in the Clip List".into());
        }
        if self.exporting.is_some() {
            return Err("an export is already running".into());
        }
        let chooser = FileDialog::new().set_directory(folder_of(&self.path));
        let path = if definitions {
            chooser
                .set_title("Bro Tools clip definitions without audio")
                .add_filter("JSON", &["json"])
                .set_file_name("Clip Definitions.json")
                .save_file()
        } else {
            chooser
                .set_title("Choose a folder for 32-bit float WAV files")
                .pick_folder()
        };
        let Some(path) = path else { return Ok(()) };
        let reserved = self.history.reserved(&self.path, doc);
        let project = self.path.clone();
        let doc = doc.clone();
        let job = move || -> Result<String> {
            if definitions {
                if reserved.contains(&path) {
                    return Err("this name belongs to session media".into());
                }
                definitions_to(&project, doc.sample_rate, &clips, &path)?;
                Ok(format!(
                    "Exported {} clip definitions to {}",
                    clips.len(),
                    path.display()
                ))
            } else {
                let files = doc.export_listed(&project, &clips, &path, &reserved)?;
                Ok(format!(
                    "Exported {} WAV files to {}",
                    files.len(),
                    path.display()
                ))
            }
        };
        let worker = thread::Builder::new().name("clip-export".into());
        let task = worker.spawn(move || job().map_err(|e| e.to_string()))?;
        self.exporting = Some(export_ptx::Exporting::Clips(task));
        Ok(())
    }
    fn time_listed(&mut self, rows: &BTreeSet<Row>, what: Do) -> Result<()> {
        let row = rows
            .first()
            .filter(|_| rows.len() == 1)
            .ok_or("select one audio clip")?;
        let shown = self
            .clip_list
            .rows
            .iter()
            .find(|s| &s.row == row && !s.notes)
            .ok_or("select one audio clip")?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if let Do::SpotStamp(user) = what {
            let stamp = if user { shown.user } else { shown.original }
                .ok_or("the clip has no such time stamp")?;
            let at = doc.timecode.place(stamp, doc.sample_rate)?;
            let onto = self.paste_target.ok_or("select a track first")?;
            let held = self.grip(self.clips_of_rows(rows))?;
            return self.put_listed(&held, Some(onto), at);
        }
        let typed = shown.user.map(|v| v.to_string()).unwrap_or_default();
        self.clip_list.dialog = Some(Dialog::Stamp {
            row: Box::new(row.clone()),
            original: shown.original,
            typed,
        });
        Ok(())
    }
    fn copy_midi_rows(&mut self, rows: &BTreeSet<Row>) -> Result<()> {
        let mut clips = Vec::new();
        let mut at = self.score.start();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let list = doc.clip_list();
        for row in self.clip_list.rows.iter().filter(|s| rows.contains(&s.row)) {
            let mut clip = list
                .get(&row.row)
                .ok_or("this clip is gone")?
                .clip
                .as_ref()
                .clone();
            clip.start = at;
            at = at
                .checked_add(clip.frames)
                .ok_or("clips are too long to copy together")?;
            clips.push(clip);
        }
        if clips.len() != rows.len() {
            return Err("the selected Clip List rows changed. Select the audio clips again".into());
        }
        self.ask_midi_for(clips);
        Ok(())
    }
    pub(super) fn clip_list_do(&mut self, what: Do) {
        if self.doc.is_none() {
            return;
        }
        // A refresh can remove stale rows. A MIDI copy must include every
        // explicit selection, even if only some remain visible after refresh.
        let requested = (matches!(
            what,
            Do::CopyMidi
                | Do::StoreRig
                | Do::RecallRig
                | Do::StoreAmp
                | Do::RecallAmp
                | Do::ClearAmp
        ) && !self.clip_list.chosen.is_empty())
        .then(|| self.clip_list.chosen.clone());
        self.clip_list.look_again();
        let rows = self.listed_rows();
        if requested.is_some_and(|was| was != rows) {
            self.status =
                "Error · the selected Clip List rows changed. Select the audio clips again".into();
            return;
        }
        let bin = &mut self.clip_list;
        match what {
            Do::CopyMidi => {
                if let Err(e) = self.copy_midi_rows(&rows) {
                    self.status = format!("Error · {e}");
                }
            }
            Do::StoreRig | Do::RecallRig | Do::StoreAmp | Do::RecallAmp | Do::ClearAmp => {
                let result = self.may_change_list().and_then(|()| {
                    if what == Do::ClearAmp {
                        return self.arrange("Cleared Bro Amp clip settings", |doc| {
                            doc.store_listed_amp(&rows, None)
                        });
                    }
                    if self.playback.is_some() {
                        return Err("stop playback to transfer Bro Amp settings".into());
                    }
                    let selected = self.chosen();
                    if selected.len() != 1 {
                        return Err("select one track with Bro Amp".into());
                    }
                    let track = *selected.first().unwrap();
                    if what == Do::StoreRig {
                        return self.arrange("Stored amp and pedals", |doc| {
                            doc.store_listed_rig(&rows, track)
                        });
                    }
                    if what == Do::StoreAmp {
                        return self.arrange("Stored Bro Amp clip settings", |doc| {
                            doc.store_listed_amp(&rows, Some(track))
                        });
                    }
                    if rows.len() != 1 {
                        return Err("choose one clip to recall Bro Amp".into());
                    }
                    if what == Do::RecallRig {
                        return self.arrange("Recalled amp and pedals", |doc| {
                            doc.recall_listed_rig(rows.first().unwrap(), track)
                        });
                    }
                    self.arrange("Recalled Bro Amp clip settings", |doc| {
                        doc.recall_listed_amp(rows.first().unwrap(), track)
                    })
                });
                if let Err(e) = result {
                    self.status = format!("Error · {e}");
                }
            }
            Do::Rate(rating) => {
                let result = self.may_change_list().and_then(|()| {
                    self.arrange("Changed clip ratings", |doc| doc.rate_listed(&rows, rating))
                });
                if let Err(e) = result {
                    self.status = format!("Error · {e}");
                }
            }
            Do::Compact => {
                if let Err(e) = self.compact_rows(rows) {
                    self.status = format!("Error · {e}");
                }
            }
            Do::Stamp | Do::SpotStamp(_) => {
                if let Err(e) = self.time_listed(&rows, what) {
                    self.status = format!("Error · {e}");
                }
            }
            Do::ExportAudio | Do::ExportDefinitions => {
                if let Err(error) = self.export_listed_rows(&rows, what == Do::ExportDefinitions) {
                    self.status = format!("Error · {error}");
                }
            }
            Do::Find => bin.dialog = Some(Dialog::Find(bin.find.clone())),
            Do::ClearFind => bin.find.clear(),
            Do::Clear => bin.dialog = Some(Dialog::Clear(false)),
            Do::Rename if rows.is_empty() => {}
            Do::Batch if rows.is_empty() => {
                self.status = "Error · select clips in the Clip List first".into();
            }
            Do::Batch => {
                bin.dialog = Some(Dialog::Batch(Box::new((Default::default(), true)), false))
            }
            Do::Rename => {
                let left = rows.into_iter().rev();
                let left = left.map(|row| (row.clone(), row.name));
                bin.dialog = Some(Dialog::Rename {
                    left: left.collect(),
                    named: vec![],
                });
            }
            Do::All | Do::Unused | Do::UnusedParts | Do::Offline => {
                let rows = bin.rows.iter().filter(|s| match what {
                    Do::Unused => !s.used,
                    Do::UnusedParts => !s.used && !s.whole,
                    Do::Offline => s.channels.is_none(),
                    _ => true,
                });
                let rows = rows.map(|s| s.row.clone()).collect::<BTreeSet<_>>();
                self.picked();
                self.selection = None;
                self.status = match rows.len() {
                    1 => "Selected 1 clip in the list".into(),
                    n => format!("Selected {n} clips in the list"),
                };
                self.clip_list.chosen = rows;
            }
        }
    }
    /// Take these rows off the list, or all that no track has.
    pub(super) fn clear_listed(&mut self, all: bool) -> Result<()> {
        self.may_change_list()?;
        let rows = self.listed_rows();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let list = doc.clip_list();
        let rows = match all {
            true => list.keys().cloned().collect(),
            false => rows,
        };
        let used = rows.iter().filter_map(|r| list.get(r));
        let used = used.filter(|l| l.is_used()).count();
        let gone = rows.len() - used;
        let mut done = match gone {
            1 => "Removed 1 clip from the list".into(),
            n => format!("Removed {n} clips from the list"),
        };
        if !all && used > 0 {
            if gone == 0 {
                return Err("clips on tracks stay in the list".into());
            }
            done += &format!(" · {used} on tracks stay");
        }
        self.arrange(&done, |doc| {
            doc.remove_listed(&rows);
            Ok(())
        })?;
        self.clip_list.chosen.clear();
        self.board.sought = None;
        Ok(())
    }
    /// A take that runs holds the session.
    fn may_change_list(&self) -> Result<()> {
        match self.recording.is_some() || self.tape.live.is_some() {
            true => Err(live::BUSY.into()),
            false => Ok(()),
        }
    }
    pub(super) fn rename_listed(&mut self, named: Vec<(Row, String)>) -> Result<()> {
        self.may_change_list()?;
        let count = named.len();
        let done = match count {
            1 => "Renamed 1 clip".into(),
            n => format!("Renamed {n} clips"),
        };
        let named = named.into_iter().collect::<BTreeMap<_, _>>();
        let mut chosen = BTreeSet::new();
        self.arrange(&done, |doc| {
            chosen = doc.rename_listed(&named)?;
            Ok(())
        })?;
        self.board.sought = None;
        self.clip_list.chosen = chosen;
        Ok(())
    }
    fn batch_listed(
        &mut self,
        how: &brotools_engine::BatchRename,
        timeline: bool,
        files: bool,
    ) -> Result<()> {
        let rows = self.listed_rows();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let clip = |&(t, c): &(usize, usize)| doc.tracks.get(t)?.clips.get(c);
        // Clip groups and what is in them keep their names, also on other playlists.
        let list = doc.clip_list();
        let grouped = |row: &Row| {
            list.get(row).is_some_and(|l| {
                let all = l.spots.iter().chain(&l.aside).filter_map(clip);
                let mut all = all.chain(l.loose.iter().filter_map(|n| doc.loose.get(*n)));
                // The passes of a loop are no clip group.
                all.any(|c| c.props.groups.iter().any(|g| g.pass.is_none()))
            })
        };
        let shown = self.clip_list.rows.iter();
        let shown = shown.filter(|s| rows.contains(&s.row) && !grouped(&s.row));
        let mut shown = shown.collect::<Vec<_>>();
        if shown.is_empty() {
            return Err("select clips that are in no clip group".into());
        }
        if timeline {
            // Those on no track come last, as they stand in the list.
            shown.sort_by_key(|s| {
                let place = |at: &(usize, usize)| Some((clip(at)?.start, at.0));
                let first = s.spots.iter().filter_map(place).min();
                (first.is_none(), first)
            });
        }
        let names = shown.iter().map(|s| s.row.name.as_str());
        let names = how.run(&names.collect::<Vec<_>>())?;
        let named = shown.iter().map(|s| s.row.clone()).zip(names);
        if files {
            self.rename_recordings(named.collect())
        } else {
            self.rename_listed(named.collect())
        }
    }
    pub(super) fn clip_list_dialog(&mut self, ctx: &egui::Context) {
        use edit_dialogs::{at, first, label, press, sized};
        let Some(mut dialog) = self.clip_list.dialog.take() else {
            return;
        };
        let mut save = None;
        let mut done = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut ok = ctx.input(|i| i.key_pressed(Key::Enter));
        let name = match dialog {
            Dialog::Find(_) => "Find Clips",
            Dialog::Clear(_) => "Clear Clips",
            Dialog::Rename { .. } => "Name",
            Dialog::Batch(..) => "Batch Clip Rename",
            Dialog::Stamp { .. } => "Time Stamp",
            Dialog::Spot { .. } => "Spot Dialog",
        };
        let (rows, units) = (self.listed_rows().len(), self.units);
        let id = egui::Id::new("clip list dialog").with(name);
        let frame = egui::Frame::popup(&ctx.style()).inner_margin(0);
        egui::Modal::new(id).frame(frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.vertical_centered(|ui| {
                ui.add_space(4.);
                ui.label(RichText::new(name).size(11.).color(HEAD));
                ui.add_space(3.);
            });
            let left = Align2::LEFT_CENTER;
            let field = |ui: &mut egui::Ui, place, salt: usize, value: &mut String| {
                let edit = egui::TextEdit::singleline(value)
                    .id_salt(("clip list", salt))
                    .font(egui::FontId::proportional(11.));
                let edit = ui.put(place, edit);
                first(ui, &edit);
            };
            match &mut dialog {
                Dialog::Find(find) => sized(ui, 110., 379., |ui| {
                    label(ui, at(ui, 19., 19., 17., 60.), left, "By name:");
                    field(ui, at(ui, 19., 84., 17., 276.), 0, find);
                    done |= press(ui, at(ui, 81., 202., 17., 79.), "Cancel", false);
                    ok |= press(ui, at(ui, 81., 288., 17., 79.), "OK", true);
                }),
                Dialog::Clear(all) => sized(ui, 118., 379., |ui| {
                    let what = match (*all, rows) {
                        (true, _) => "Clear all clips that no track has?".into(),
                        (_, 1) => "Clear the selected clip?".into(),
                        (_, n) => format!("Clear the {n} selected clips?"),
                    };
                    label(ui, at(ui, 14., 19., 17., 340.), left, &what);
                    let more = "Remove takes clips off the list. Audio files stay on the disk.";
                    label(ui, at(ui, 34., 19., 17., 340.), left, more);
                    let text = RichText::new("Automatically select all unused clips").size(11.);
                    ui.put(at(ui, 58., 17., 18., 230.), egui::Checkbox::new(all, text));
                    done |= press(ui, at(ui, 90., 116., 17., 79.), "Cancel", false);
                    let delete = Button::new(RichText::new("Delete").size(11.));
                    ui.scope(|ui| {
                        ui.disable();
                        ui.put(at(ui, 90., 202., 17., 79.), delete);
                    });
                    ok |= press(ui, at(ui, 90., 288., 17., 79.), "Remove", true);
                }),
                Dialog::Rename { left: rest, named } => sized(ui, 154., 316., |ui| {
                    label(ui, at(ui, 14., 19., 17., 183.), left, "Name the clip:");
                    if let Some((_, name)) = rest.last_mut() {
                        field(ui, at(ui, 34., 20., 17., 276.), named.len(), name);
                    }
                    for (top, on, name) in [
                        (59., true, "Name clip only"),
                        (78., false, "Name clip and disk file"),
                    ] {
                        let radio = skin::Radio::new(on, RichText::new(name).size(11.));
                        ui.scope(|ui| {
                            if !on {
                                ui.disable();
                            }
                            ui.put(at(ui, top, 14., 18., 160.), radio);
                        });
                    }
                    done |= press(ui, at(ui, 126., 140., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 126., 225., 17., 78.), "OK", true);
                }),
                Dialog::Batch(how, files) => {
                    let inner = egui::Frame::NONE.inner_margin(12);
                    inner.show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.;
                        ui.checkbox(files, "Rename audio files using copies · keep originals");
                        let (how, timeline) = &mut **how;
                        names::batch(
                            ui,
                            how,
                            Some(timeline),
                            &self.preferences.rename,
                            &mut save,
                            &mut ok,
                            &mut done,
                        );
                    });
                }
                Dialog::Stamp {
                    original, typed, ..
                } => sized(ui, 146., 398., |ui| {
                    label(
                        ui,
                        at(ui, 10., 12., 17., 370.),
                        left,
                        "Samples since midnight · clear the field to remove the user stamp",
                    );
                    let old = original.map_or_else(|| "None".to_owned(), |v| v.to_string());
                    label(
                        ui,
                        at(ui, 33., 12., 17., 370.),
                        left,
                        &format!("Original: {old}"),
                    );
                    label(ui, at(ui, 56., 12., 17., 60.), left, "User");
                    field(ui, at(ui, 56., 76., 17., 292.), 0, typed);
                    if let Some(n) = original
                        && press(ui, at(ui, 82., 12., 17., 105.), "Use Original", false)
                    {
                        *typed = n.to_string();
                    }
                    if let Some(n) = self
                        .doc
                        .as_ref()
                        .and_then(|d| d.timecode.stamp(self.insertion(), d.sample_rate))
                        && press(ui, at(ui, 82., 130., 17., 105.), "Use Insertion", false)
                    {
                        *typed = n.to_string();
                    }
                    done |= press(ui, at(ui, 116., 210., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 116., 300., 17., 78.), "OK", true);
                }),
                Dialog::Spot { typed, .. } => sized(ui, 96., 302., |ui| {
                    let scale = match units {
                        rulers::Units::Bars => "Bars|Beats",
                        rulers::Units::Minutes => "Min:Secs",
                        rulers::Units::Timecode => "Timecode",
                        rulers::Units::Feet => "Feet+Frames",
                        rulers::Units::Samples => "Samples",
                    };
                    let right = Align2::RIGHT_CENTER;
                    label(ui, at(ui, 12., 5., 17., 116.), right, "Time Scale:");
                    label(ui, at(ui, 12., 127., 17., 130.), left, scale);
                    label(ui, at(ui, 36., 5., 17., 116.), right, "Start:");
                    field(ui, at(ui, 36., 127., 17., 130.), 0, typed);
                    done |= press(ui, at(ui, 67., 126., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 67., 211., 17., 78.), "OK", true);
                }),
            }
        });
        if let Some((i, rule)) = save {
            self.keep_rename(i, rule);
        }
        if done {
            return;
        }
        if !ok {
            self.clip_list.dialog = Some(dialog);
            return;
        }
        let result = match dialog {
            Dialog::Find(find) => {
                self.clip_list.find = find.trim().into();
                Ok(())
            }
            Dialog::Clear(all) => self.clear_listed(all),
            Dialog::Batch(how, files) => {
                let done = self.batch_listed(&how.0, how.1, files);
                if done.is_err() {
                    self.clip_list.dialog = Some(Dialog::Batch(how, files));
                }
                done
            }
            Dialog::Rename {
                mut left,
                mut named,
            } => {
                let blank = left.last().is_some_and(|n| n.1.trim().is_empty());
                if !blank {
                    named.extend(left.pop());
                }
                if blank || !left.is_empty() {
                    if blank {
                        self.status = "Error · type a name for the clip".into();
                    }
                    self.clip_list.dialog = Some(Dialog::Rename { left, named });
                    return;
                }
                self.rename_listed(named)
            }
            Dialog::Stamp {
                row,
                original,
                typed,
            } => {
                let stamp = (!typed.trim().is_empty())
                    .then(|| typed.trim().parse::<u64>())
                    .transpose();
                let outcome = self.may_change_list().and_then(|()| {
                    let stamp = stamp.map_err(|_| "enter a whole number of samples")?;
                    self.arrange("Changed clip time stamp", |doc| {
                        doc.stamp_listed(&row, stamp)
                    })
                });
                if outcome.is_err() {
                    self.clip_list.dialog = Some(Dialog::Stamp {
                        row,
                        original,
                        typed,
                    });
                }
                outcome
            }
            Dialog::Spot { held, onto, typed } => {
                let doc = self.doc.as_ref();
                let bars = doc.map(|d| rulers::Bars::new(d, &self.score));
                let to = bars.and_then(|b| rulers::read(self.units, typed.trim(), &b));
                match to {
                    Some(to) => self.put_listed(&held, onto, to),
                    None => {
                        self.status = "Error · type the time as the counter shows it".into();
                        self.clip_list.dialog = Some(Dialog::Spot { held, onto, typed });
                        return;
                    }
                }
            }
        };
        if let Err(e) = result {
            self.status = format!("Error · {e}");
        }
    }
    /// Shows where clips from the Clip List land, and puts them there when they
    /// are let go. `rows` are the places of the tracks in view, and `end` is where
    /// all of them are over, with their lanes. `at` is where the mouse is, or was
    /// when it let go. `to` says that in time, also on screen, and how wide a sample
    /// is.
    pub(super) fn drop_clip(
        &mut self,
        ui: &egui::Ui,
        lanes: Rect,
        (rows, end): (&[(usize, Rect)], f32),
        at: egui::Pos2,
        to: (f32, u64, f64),
    ) {
        self.check_held(ui.ctx());
        if self.held_clips.is_empty() || !lanes.contains(at) || self.workspace.covers(at) {
            // `settle_drag` forgets clips that are let go anywhere else.
            return;
        }
        let first = rows.iter().find(|(_, r)| r.y_range().contains(at.y));
        // The lanes below a track take no clips. Below all of them is room for
        // new tracks.
        if first.is_none() && at.y < end {
            return;
        }
        let onto = first.map(|r| r.0);
        let keys = zooming::clicked_with(ui.ctx());
        let aligned = !self.held_clips.files && start::is_held(keys) && !keys.alt && !keys.shift;
        let refuse = |ui: &egui::Ui, studio: &mut Studio, why: &str| {
            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
            if ui.input(zooming::released).is_some() {
                studio.held_clips.clear();
                studio.status = format!("Error · {why}");
            }
        };
        let fit = if !self.held_clips.files
            && start::exact(keys, egui::Modifiers::COMMAND | egui::Modifiers::ALT)
        {
            match self.fit_plan(onto) {
                Ok(plan) => Some(plan),
                Err(e) => return refuse(ui, self, &e.to_string()),
            }
        } else {
            None
        };
        let landing = if let Some(plan) = &fit {
            plan.seats[0].at
        } else if aligned {
            let cursor = self.insertion();
            let selection = self.time_range().unwrap_or(cursor..cursor);
            if keys.command {
                let clips = &self.held_clips.clips;
                let mut lengths = clips.iter().map(|(c, _)| c.frames);
                let duration = if self.clip_list.in_a_row {
                    if onto.is_none() {
                        // New tracks group clips by width before laying them left to right.
                        let total = |wide| {
                            clips
                                .iter()
                                .filter(|c| c.1 == wide)
                                .try_fold(0_u64, |n, c| n.checked_add(c.0.frames))
                        };
                        total(false).zip(total(true)).map(|(a, b)| a.max(b))
                    } else {
                        lengths.try_fold(0_u64, u64::checked_add)
                    }
                } else {
                    lengths.max()
                };
                let Some(start) = duration.and_then(|n| selection.end.checked_sub(n)) else {
                    return refuse(ui, self, "The aligned clips would start before the session");
                };
                start
            } else {
                selection.start
            }
        } else {
            to.1
        };
        if fit.is_none() {
            self.plan_outline(onto, landing);
        }
        if aligned
            && self.mode == tools::Mode::Shuffle
            && let Some((_, Ok(seats))) = &self.held_clips.outline
            && (seats.first().is_some_and(|s| s.at != landing)
                || (!self.clip_list.in_a_row && seats.iter().any(|s| s.at != landing)))
        {
            return refuse(
                ui,
                self,
                "Shuffle would move these clips away from the insertion. Choose Slip to align them.",
            );
        }
        let count = self.doc.as_ref().map_or(0, |d| d.tracks.len());
        let p = ui.painter().with_clip_rect(lanes);
        let draw = |row: Rect, start: u64, frames: u64, ink: C| {
            let left = to.0 + ((start as f64 - to.1 as f64) * to.2) as f32;
            let width = (frames as f64 * to.2) as f32;
            let ghost = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
            let edge = Stroke::new(2_f32, ink);
            p.rect_stroke(ghost, 0., edge, egui::StrokeKind::Inside);
        };
        let outline = fit
            .as_ref()
            .map(|p| Ok(&p.seats))
            .or_else(|| self.held_clips.outline.as_ref().map(|o| o.1.as_ref()));
        match outline {
            Some(Ok(seats)) => {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                for seat in seats {
                    for &(track, _) in &seat.parts {
                        let row = rows.iter().find(|r| r.0 == track).map(|r| r.1);
                        let new = track.checked_sub(count).map(|n| {
                            let top = end + n as f32 * tracks::MEDIUM;
                            Rect::from_x_y_ranges(lanes.x_range(), top..=top + tracks::MEDIUM)
                        });
                        if let Some(row) = row.or(new) {
                            draw(row, seat.at, seat.frames, C::WHITE);
                        }
                    }
                }
            }
            // Nothing can land here. The status line says why once it is let go.
            Some(Err(_)) => {
                ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                if let (Some((_, row)), Some((clip, _))) = (first, self.held_clips.clips.first()) {
                    draw(*row, landing, clip.frames, C::from_rgb(220, 70, 60));
                }
            }
            None => {}
        }
        if ui.input(|i| zooming::released(i).is_none()) {
            return;
        }
        let held = self.put_down(ui.ctx());
        if let Some(plan) = fit {
            if let Err(e) = self.fit_listed(held, plan) {
                self.status = format!("Error · {e}");
            }
        } else {
            self.let_go_of(held, onto, landing);
        }
    }
    /// Escape gives up a drag, and so does an edit that took place meanwhile.
    fn check_held(&mut self, ctx: &egui::Context) {
        if self.held_clips.is_empty() {
            return;
        }
        if tools::escaped(ctx) {
            self.held_clips.clear();
        } else if !self.is_current(&self.held_clips) {
            self.held_clips.clear();
            self.status = format!("Error · {CHANGED}");
        }
    }
    fn laying(&self, onto: Option<usize>) -> Laying {
        Laying {
            shuffle: self.mode == tools::Mode::Shuffle && onto.is_some(),
            follow: !self.editing.apart,
            in_a_row: self.clip_list.in_a_row,
        }
    }
    /// Work the drop out, once for each place of the mouse. The outline knows of
    /// everything that would stand in its way.
    fn plan_outline(&mut self, onto: Option<usize>, at: u64) {
        let goal = (onto, at, self.laying(onto));
        let held = &mut self.held_clips;
        if held.outline.as_ref().is_some_and(|o| o.0 == goal) {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let made = outline(doc, &held.clips, goal).map_err(|e| e.to_string());
        held.outline = Some((goal, made));
    }
    /// Clips let go on the Track List get new tracks, from the start of the session.
    pub(super) fn drop_on_list(&mut self, ui: &egui::Ui, view: Rect) {
        self.check_held(ui.ctx());
        let let_go = ui.input(zooming::released);
        if let Some((at, _)) = let_go
            && view.contains(at)
            && !self.workspace.covers(at)
            && !self.held_clips.is_empty()
        {
            let held = self.put_down(ui.ctx());
            self.let_go_of(held, None, 0);
        }
    }
    /// What was dragged until now. Files are copied if that is preferred, or with Alt.
    fn put_down(&mut self, ctx: &egui::Context) -> Held {
        let mut held = std::mem::take(&mut self.held_clips);
        let alt = ctx.input(zooming::released).is_some_and(|r| r.1.alt);
        held.copies = held.files && (alt || self.preferences.usual.copies);
        held
    }
    fn let_go_of(&mut self, held: Held, onto: Option<usize>, at: u64) {
        if self.mode == tools::Mode::Spot
            && let Some(doc) = &self.doc
        {
            let bars = rulers::Bars::new(doc, &self.score);
            let typed = rulers::show(self.units, at, &bars);
            self.clip_list.dialog = Some(Dialog::Spot { held, onto, typed });
            return;
        }
        if let Err(e) = self.put_listed(&held, onto, at) {
            self.status = format!("Error · {e}");
        }
    }
    /// New files with what tells them from others, as Import has it.
    fn bound(&self, held: &Held) -> Result<Held> {
        let mut clips = held.clips.clone();
        if held.files {
            let mut one = Session {
                loose: clips.iter().map(|c| c.0.clone()).collect(),
                sample_rate: self.doc.as_ref().map_or(0, |d| d.sample_rate),
                ..blank()
            };
            // They can have changed since they were taken up.
            if let Some(bad) = one.check_loose(&self.path).into_iter().next() {
                return Err(bad.into());
            }
            one.bind_media(&self.path)?;
            for (own, new) in clips.iter_mut().zip(one.loose) {
                own.0 = new;
            }
        }
        Ok(Held {
            clips,
            ..held.linked()
        })
    }
    /// New files come to the list alone.
    pub(super) fn list_files(&mut self, held: &Held) -> Result<()> {
        self.may_change_list()?;
        if !self.is_current(held) {
            return Err(CHANGED.into());
        }
        if held.copies || held.converts {
            return self.copy_files(held, None);
        }
        let clips = self.bound(held)?.clips;
        self.list_clips(clips)
    }
    fn list_clips(&mut self, clips: Vec<(Clip, bool)>) -> Result<()> {
        let done = match clips.len() {
            1 => "Imported 1 file to the Clip List".into(),
            n => format!("Imported {n} files to the Clip List"),
        };
        self.arrange(&done, |doc| {
            doc.list_new(clips.into_iter().map(|c| c.0).collect())
        })
    }
    /// Put clips on this track and those below it, or on new ones after all others.
    pub(super) fn put_listed(&mut self, held: &Held, onto: Option<usize>, at: u64) -> Result<()> {
        self.may_change_list()?;
        if !self.is_current(held) {
            return Err(CHANGED.into());
        }
        for (clip, wide) in &held.clips {
            if clip.is_wide(&self.path)? != *wide {
                return Err(format!("the audio file of {} was changed", title(clip)).into());
            }
        }
        if held.copies || held.converts {
            return self.copy_files(held, Some((onto, at)));
        }
        self.lay_clips(&self.bound(held)?.clips, onto, at)
    }
    /// Copies that are there and were checked, for clips that were let go before.
    pub(super) fn lay_copies(
        &mut self,
        held: &Held,
        clips: Vec<(Clip, bool)>,
        to: workspace::Landing,
    ) -> Result<()> {
        self.may_change_list()?;
        if !self.is_current(held) {
            return Err(CHANGED.into());
        }
        match to {
            Some((onto, at)) => self.lay_clips(&clips, onto, at),
            None => self.list_clips(clips),
        }
    }
    fn lay_clips(&mut self, clips: &[(Clip, bool)], onto: Option<usize>, at: u64) -> Result<()> {
        let how = self.laying(onto);
        let done = match clips {
            [(clip, _)] => format!("Placed {}", title(clip)),
            all => format!("Placed {} clips", all.len()),
        };
        // What plays goes on with the new clips.
        self.editing.carry = onto.is_some();
        let out = self.rework(&done, |doc, _, _| {
            let seats = drop_on(doc, clips, (onto, at, how))?;
            let parts = seats.iter().flat_map(|s| &s.parts);
            Ok(parts.map(|p| p.0).collect())
        });
        self.editing.carry = false;
        out
    }
    /// Puts the clip of this row at the cursor, or all that are selected with it.
    fn spot_listed(&mut self, row: &Row) {
        let mut rows = self.listed_rows();
        if !rows.contains(row) {
            rows = BTreeSet::from([row.clone()]);
        }
        self.commit_pending_mix();
        let target = self.paste_target.ok_or("select a track first".into());
        let done = target.and_then(|onto| {
            let held = self.grip(self.clips_of_rows(&rows))?;
            self.put_listed(&held, Some(onto), self.insertion())
        });
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// A clip from the Clip List is let go wherever the button comes up, also
    /// where no track could take it.
    pub(super) fn settle_drag(&mut self, ctx: &egui::Context) {
        self.poll_scrub(ctx);
        let held = ctx.input(|i| i.pointer.primary_down() && zooming::released(i).is_none());
        if !held || self.view != mix::View::Edit {
            self.held_clips.clear();
        }
    }
    /// Says which files are out of order that only the Clip List uses.
    pub(super) fn tell_loose(&mut self) {
        let Some(doc) = &self.doc else { return };
        let bad = doc.check_loose(&self.path);
        if !bad.is_empty() {
            self.status = format!("{} · Clip List: {}", self.status, bad.join(", "));
        }
    }
}

#[cfg(test)]
#[path = "clip_list_tests.rs"]
mod tests;
