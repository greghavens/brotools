//! Settings of plug-ins of other makers, kept as files like those of our own. Each
//! holds the state that the plug-in gave, and where its controls stand.
use super::presets::{ENDING, LARGE, usable};
use super::*;
use brotools_engine::plugins::{Foreign, Insert, Settings, State, Values};
use brotools_hosting::{
    Plugs,
    presets::{self, Preset},
    scan::{List, Placed},
    wire::{KNOBS, STATE},
};
use plugins::{Change, Question, Rack};
use skin::*;
use std::{fs, io::Read, io::Write as _, sync::OnceLock};
use window::plate;

const FACTORY: &str = "<factory default>";
const DEFAULT: &str = "user-default.json";
const HOSTED: &str = "Hosted";

/// What a sound is made of.
pub(super) type Sound = (Values, Option<State>);
fn sound(own: &Foreign) -> Sound {
    (own.values.clone(), own.state.clone())
}
/// Whether the helper opens a plug-in with this.
fn fits((values, state): &Sound) -> bool {
    let size = state.as_ref().map_or(0, |s| s.0.len());
    values.are_sound() && values.all().len() <= KNOBS && size <= STATE
}
/// What a window knows about the settings of its plug-in.
#[derive(Clone, Default)]
pub(super) struct Hosted {
    /// The plug-in that all of this is about, by its number in the session.
    of: u64,
    /// The file or the default that was taken up last, and what it held.
    name: String,
    path: Option<PathBuf>,
    /// Or the one of the plug-in's own, by its place among them.
    own: Option<usize>,
    locked: bool,
    kept: Option<Sound>,
    /// The edits that Compare has put aside.
    held: Option<Sound>,
}
#[derive(Clone, Debug)]
pub(super) enum Ask {
    Save,
    /// Under this name, or one that is asked for.
    SaveAs(Option<String>),
    Copy,
    Paste,
    Import,
    /// Into this file, or one that is asked for.
    Export(Option<PathBuf>),
    /// Has the file refuse to be replaced or deleted, or not any more.
    Lock(bool),
    /// The file goes, after a question.
    Delete,
    SetDefault,
    ClearDefault,
    Compare,
    /// A file, or the settings that the plug-in begins with.
    Take(Option<PathBuf>),
    /// One that the plug-in brings, and its place among them.
    Bring(usize, Arc<Told>),
    Step(isize),
    /// Yes to going on with the last known sound.
    GoOn,
}
/// What waits for that yes, as a plug-in did not answer.
#[derive(Clone)]
pub(super) struct Stale {
    now: Foreign,
    values: Values,
    ask: Ask,
}
impl Stale {
    pub fn asks(&self) -> String {
        let name = &self.now.name;
        format!("{name} did not answer. Go on with the sound it was last known to have?")
    }
}
/// Asks one plug-in how it sounds now, for what is to be done with that.
pub(super) struct Wanted {
    worker: thread::JoinHandle<(Session, std::result::Result<bool, String>)>,
    /// The window, and the plug-in.
    rack: u64,
    of: u64,
    values: Values,
    ask: Ask,
}
/// Finds out whether a plug-in can go on in a take with other settings.
pub(super) struct Trial {
    worker: thread::JoinHandle<std::result::Result<(), String>>,
    rack: u64,
    new: Sound,
    stale: Stale,
}
/// What one brings along, or why nobody knows that.
pub(super) type Named = std::result::Result<Vec<Preset>, String>;
/// What one brings along, with the list and the file that it was asked by.
#[derive(Debug)]
pub(super) struct Told {
    key: String,
    list: Arc<List>,
    place: Option<Placed>,
    named: OnceLock<Named>,
}
impl Told {
    pub fn named(&self) -> Option<&Named> {
        self.named.get()
    }
    /// Whether this plug-in is still found in the same way.
    fn is_of(&self, list: &Arc<List>, own: &Foreign) -> bool {
        Arc::ptr_eq(&self.list, list) && self.key == own.key() && self.place == list.place(own)
    }
}
/// What the plug-ins bring along. Each is asked once after a scan, beside the window.
#[derive(Clone, Default)]
pub(super) struct Brought(Vec<Arc<Told>>);
impl Brought {
    /// None while it is asked for that.
    pub fn of(&mut self, plugs: &Plugs, own: &Foreign) -> Option<Arc<Told>> {
        let list = plugs.list();
        self.0.retain(|t| Arc::ptr_eq(&t.list, &list));
        if let Some(there) = self.0.iter().find(|t| t.is_of(&list, own)) {
            return Some(there.clone()).filter(|t| t.named().is_some());
        }
        let made = Arc::new(Told {
            key: own.key(),
            place: list.place(own),
            list,
            named: OnceLock::new(),
        });
        self.0.push(made.clone());
        let (plugs, own) = (plugs.clone(), own.clone());
        let ask = thread::Builder::new().name("plug-in presets".into());
        let _ = ask.spawn(move || _ = made.named.set(plugs.presets(&made.list, &own)));
        None
    }
}
/// The ending of the files that other programs have for this format, if there is one.
fn ending(own: &Foreign) -> Option<&'static str> {
    match &*own.format {
        "vst3" => Some("vstpreset"),
        "au" => Some("aupreset"),
        _ => None,
    }
}
/// Settings in a file of ours or of the format. That one stays as it is.
fn bring_in(path: &Path, own: &Foreign) -> Result<Sound> {
    let kind = path.extension().and_then(|e| e.to_str());
    let kind = kind.map(str::to_lowercase).unwrap_or_default();
    let state = match ending(own) {
        Some(e) if *e == *kind => {
            let all = bytes(path)?;
            let state = match e {
                "vstpreset" => presets::read_vst(&all, &own.id),
                _ => presets::read_au(&all, &own.id),
            };
            state.map_err(|e| format!("“{}”: {e}", name_of(path)))?
        }
        _ => return read(path, own).map(|r| r.0),
    };
    let sound = (Values::default(), Some(State(state.into())));
    match fits(&sound) {
        true => Ok(sound),
        false => Err(format!("“{}” is too large", name_of(path)).into()),
    }
}
/// The folder of one kind of plug-in, whatever it is called.
fn folder(root: &Path, own: &Foreign) -> PathBuf {
    root.join(HOSTED).join(own.key())
}
fn name_of(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}
fn list(root: &Path, own: &Foreign) -> Vec<PathBuf> {
    let all = fs::read_dir(folder(root, own))
        .into_iter()
        .flatten()
        .flatten();
    let all = all.map(|e| e.path()).take(4_000);
    let mut all = all
        .filter(|p| p.extension().is_some_and(|e| e == ENDING))
        .collect::<Vec<_>>();
    all.sort_by_key(|p| name_of(p).to_lowercase());
    all
}
/// All of a file, unless it is too large to be one of ours.
fn bytes(path: &Path) -> Result<Vec<u8>> {
    let name = name_of(path);
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(|e| format!("“{name}”: {e}"))?;
    let read = file.take(LARGE + 1).read_to_end(&mut bytes);
    read.map_err(|e| format!("“{name}”: {e}"))?;
    if bytes.len() as u64 > LARGE {
        return Err(format!("“{name}” is no settings file").into());
    }
    Ok(bytes)
}
/// What is in a file of ours, and whether it is locked.
fn read(path: &Path, own: &Foreign) -> Result<(Sound, bool)> {
    let (name, bytes) = (name_of(path), bytes(path)?);
    let damaged = || format!("the settings file “{name}” is damaged");
    let file = serde_json::from_slice::<Settings>(&bytes).map_err(|_| damaged())?;
    if file.version != 1 {
        return Err(format!("“{name}” needs another version of Bro Tools").into());
    }
    if (&file.format, &file.id) != (&own.format, &own.id) {
        return Err(format!("the settings in “{name}” are for {}", file.plugin).into());
    }
    let sound = (file.values, file.state);
    match fits(&sound) {
        true => Ok((sound, file.locked)),
        false => Err(damaged().into()),
    }
}
/// Where the user default is or can be. One that is there has to be known for one of
/// this plug-in, whatever else is wrong with it.
fn default(root: &Path, own: &Foreign) -> Result<PathBuf> {
    let path = folder(root, own).join(DEFAULT);
    let there = path.symlink_metadata();
    if there.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(path);
    }
    let file = serde_json::from_slice::<serde_json::Value>(&bytes(&path)?);
    let same = file.is_ok_and(|f| f["format"] == own.format && f["id"] == own.id);
    match same {
        true => Ok(path),
        false => Err(format!("“{}” is not known to be of {}", name_of(&path), own.name).into()),
    }
}
fn write(path: &Path, own: &Foreign, replace: bool) -> Result<()> {
    write_as(path, own, replace, false)
}
fn write_as(path: &Path, own: &Foreign, replace: bool, locked: bool) -> Result<()> {
    if !fits(&sound(own)) {
        return Err("these settings are too large for a file".into());
    }
    let mut file = own.settings();
    file.locked = locked;
    put(path, &serde_json::to_vec(&file)?, replace)
}
/// All of it or nothing.
fn put(path: &Path, all: &[u8], replace: bool) -> Result<()> {
    let folder = path.parent().ok_or("no folder for settings")?;
    fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.as_file_mut().write_all(all)?;
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
        return Ok(());
    }
    match temp.persist_noclobber(path) {
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err("settings with this name exist already".into())
        }
        Err(e) => Err(e.error.into()),
        Ok(_) => Ok(()),
    }
}
/// A new one begins with the user default, if there is one.
pub(super) fn begin(root: &Path, insert: &mut Insert) -> Result<()> {
    let Some(own) = insert.foreign.as_mut().filter(|f| f.state.is_none()) else {
        return Ok(());
    };
    let path = folder(root, own).join(DEFAULT);
    if path.is_file() {
        ((own.values, own.state), _) = read(&path, own)?;
    }
    Ok(())
}
/// The controls in the header of its window.
pub(super) fn header(
    ui: &mut egui::Ui,
    all: Rect,
    root: &Path,
    own: &Foreign,
    now: &Hosted,
    (copied, brought): (bool, Option<&Arc<Told>>),
) -> Option<Ask> {
    let at = |top: f32, left: f32, high: f32, wide: f32| {
        Rect::from_min_size(all.min + vec2(left, top), vec2(wide, high))
    };
    let mut ask = None;
    let place = at(3., 240., 12., 12.);
    let press = key(
        ui,
        place,
        Key::new("Settings Menu", "Plug-In Settings menu"),
    );
    icons::mark(ui, place, "dropdown-small", C::WHITE);
    window::choices(&press, |ui| {
        let default = folder(root, own).join(DEFAULT).is_file();
        for (on, name, what) in [
            (true, "Save Settings", Ask::Save),
            (true, "Save Settings As…", Ask::SaveAs(None)),
            (true, "Copy Settings", Ask::Copy),
            (copied, "Paste Settings", Ask::Paste),
            (true, "Import Settings…", Ask::Import),
            (true, "Export Settings…", Ask::Export(None)),
            (
                now.path.is_some() && !now.locked,
                "Delete Current Settings File…",
                Ask::Delete,
            ),
            (
                now.path.is_some(),
                match now.locked {
                    true => "Unlock Settings File",
                    false => "Lock Settings File",
                },
                Ask::Lock(!now.locked),
            ),
            (true, "Set As User Default", Ask::SetDefault),
            (
                default,
                "Use Factory Default for New Ones",
                Ask::ClearDefault,
            ),
        ] {
            if ui.add_enabled(on, egui::Button::new(name)).clicked() {
                ask = Some(what);
            }
        }
    });
    let shown = match now.name.as_str() {
        "" => "<session settings>",
        name => name,
    };
    let press = tracks::field(ui, at(20., 140., 17., 112.), "Librarian", shown, true);
    window::choices(&press, |ui| {
        if ui.selectable_label(now.name == FACTORY, FACTORY).clicked() {
            ask = Some(Ask::Take(None));
        }
        for path in list(root, own) {
            let on = now.path.as_ref() == Some(&path);
            if ui.selectable_label(on, name_of(&path)).clicked() {
                ask = Some(Ask::Take(Some(path)));
            }
        }
        match brought.and_then(|b| b.named()) {
            Some(Ok(all)) if all.is_empty() => {}
            None => {
                ui.separator();
                ui.weak("Asking the plug-in…");
            }
            Some(Err(why)) => {
                ui.separator();
                ui.weak(why);
            }
            Some(Ok(all)) => {
                ui.separator();
                ui.weak(format!("From {}", own.name));
                for (n, preset) in all.iter().enumerate() {
                    let row = ui.push_id(n, |ui| {
                        let on = now.own == Some(n) && now.name == preset.name;
                        ui.selectable_label(on, &preset.name)
                    });
                    if row.inner.clicked() {
                        ask = brought.map(|b| Ask::Bring(n, b.clone()));
                    }
                }
            }
        }
    });
    for (x, name, word, by) in [
        (140., "Previous Setting", "−", -1),
        (156., "Next Setting", "+", 1),
    ] {
        if plate(ui, at(38., x, 17., 16.), Key::new(name, name), word).clicked() {
            ask = Some(Ask::Step(by));
        }
    }
    let help = "Switch between the saved and the edited settings";
    let face = Key::new("Compare", help).lit(now.held.is_some(), PICKED);
    let face = face.enabled(now.kept.is_some());
    if plate(ui, at(38., 191., 17., 60.), face, "Compare").clicked() {
        ask = Some(Ask::Compare);
    }
    ask
}
impl Hosted {
    /// Another plug-in is here, also after an undo.
    pub fn follow(&mut self, own: &Foreign) {
        if self.of != own.instance {
            *self = Self {
                of: own.instance,
                ..Self::default()
            };
        }
    }
    /// The edits that were put aside belong to a sound that is no more.
    pub fn forget(&mut self) {
        self.held = None;
    }
}
fn hosted(doc: Option<&Session>, of: u64) -> Option<(usize, usize, &Foreign)> {
    let all = doc?.tracks.iter().enumerate();
    let mut all = all.flat_map(|(i, t)| t.inserts.iter().enumerate().map(move |(n, p)| (i, n, p)));
    let own = |(i, n, p): (usize, usize, &'_ Insert)| Some((i, n, p.foreign.as_ref()?.instance));
    let (i, n, _) = all.find_map(|at| own(at).filter(|o| o.2 == of))?;
    Some((i, n, doc?.tracks[i].inserts[n].foreign.as_ref()?))
}
impl Studio {
    /// Opens the plug-in anew with these settings, as one step. `now` is how it sounds
    /// until then, for undo. Returns the number of the new one.
    fn take_hosted(&mut self, now: &Foreign, new: Sound) -> Result<u64> {
        if !fits(&new) {
            return Err("these settings are damaged".into());
        }
        let gone = "this plug-in is gone";
        let at = hosted(self.doc.as_ref(), now.instance).map(|o| (o.0, o.1));
        let (track, slot) = at.ok_or(gone)?;
        // A take goes on, so there it has to be known first that the plug-in does as well.
        let takes = self.tape.live.is_some() || self.recording.is_some();
        if takes && self.rack.tried.take().as_ref() != Some(&new) {
            self.rack.untried = Some(new);
            return Err("it is not known yet whether the take can go on with that".into());
        }
        self.end_hands(|of| of == now.instance);
        self.commit_pending_mix();
        let doc = self.doc.as_mut().ok_or(gone)?;
        let insert = &mut doc.tracks[track].inserts[slot];
        insert.foreign = Some(now.clone());
        let mut own = insert.clone();
        let foreign = own.foreign.as_mut().ok_or(gone)?;
        foreign.instance = 0;
        (foreign.values, foreign.state) = new;
        self.change_chain(track, Change::Hosted(slot, Box::new(own)))?;
        // Whatever was to come after a take is over with that.
        self.rack.later.remove(&now.instance);
        let own = self.doc.as_ref().and_then(|d| d.tracks.get(track));
        let own = own.and_then(|t| t.inserts.get(slot)?.foreign.as_ref());
        Ok(own.ok_or(gone)?.instance)
    }
    /// Begins what was asked for in this window. What needs the sound of the plug-in
    /// waits for its answer, and the window goes on.
    pub(super) fn answer_hosted(&mut self, rack: &mut Rack, ask: Ask) -> Result<()> {
        if self.rack.wanted.is_some() || self.rack.trial.is_some() {
            return Err("the plug-in is still being asked for its settings".into());
        }
        let root = self.rack.shelf.root().to_owned();
        if !root.is_absolute() {
            return Err("no folder for settings".into());
        }
        if matches!(ask, Ask::GoOn) {
            return match rack.question.take() {
                Some(Question::Stale(stale)) => self.try_hosted(rack, *stale),
                _ => Ok(()),
            };
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let track = doc.tracks.get(rack.track).ok_or("this track is gone")?;
        let insert = track.inserts.get(rack.slot);
        let own = insert.and_then(|i| i.foreign.as_ref());
        let own = own.ok_or("this plug-in is gone")?;
        let ask = match ask {
            Ask::Save if rack.hosted.path.is_none() => Ask::SaveAs(None),
            Ask::Import => {
                let all = [Some(ENDING), ending(own)].into_iter().flatten();
                let all = all.collect::<Vec<_>>();
                let dialog = FileDialog::new().add_filter("Plug-in settings", &all);
                let Some(file) = dialog.set_title("Import Settings").pick_file() else {
                    return Ok(());
                };
                let new = bring_in(&file, own)?;
                let path = folder(&root, own).join(format!("{}.{ENDING}", name_of(&file)));
                if !path.is_file() || read(&path, own)?.0 != new {
                    let mut own = own.clone();
                    (own.values, own.state) = new;
                    write(&path, &own, false)?;
                }
                Ask::Take(Some(path))
            }
            Ask::Export(None) => {
                let kind = ending(own).unwrap_or(ENDING);
                let name = match &*rack.hosted.name {
                    "" | FACTORY => &own.name,
                    name => name,
                };
                let dialog = FileDialog::new().add_filter("Plug-in settings", &[kind]);
                let dialog = dialog.set_file_name(format!("{name}.{kind}"));
                let Some(file) = dialog.set_title("Export Settings").save_file() else {
                    return Ok(());
                };
                Ask::Export(Some(match file.extension() {
                    Some(_) => file,
                    None => file.with_extension(kind),
                }))
            }
            Ask::Lock(_) | Ask::Delete => {
                let hosted = &rack.hosted;
                let path = hosted.path.clone().ok_or("load these settings first")?;
                let name = name_of(&path);
                // Only as long as it holds what was read from it.
                let now = read(&path, own)?;
                if (Some(&now.0), now.1) != (hosted.kept.as_ref(), hosted.locked) {
                    return Err("this settings file has changed since it was loaded".into());
                }
                if let Ask::Lock(locked) = ask {
                    let mut own = own.clone();
                    (own.values, own.state) = now.0;
                    write_as(&path, &own, true, locked)?;
                    rack.hosted.locked = locked;
                    self.status = format!("{} {name}", if locked { "Locked" } else { "Unlocked" });
                    return Ok(());
                }
                if now.1 {
                    return Err("this settings file is locked".into());
                }
                if !matches!(rack.question, Some(Question::Erase { .. })) {
                    let error = String::new();
                    rack.question = Some(Question::Erase { name, error });
                    return Ok(());
                }
                fs::remove_file(&path)?;
                // The sound stays, without a file to its name.
                (rack.question, rack.hosted.path) = (None, None);
                self.status = format!("Deleted {name}");
                return Ok(());
            }
            Ask::ClearDefault => {
                fs::remove_file(default(&root, own)?)?;
                self.status = format!("New ones of {} begin as it does", own.name);
                return Ok(());
            }
            ask => ask,
        };
        let ask = match (ask, &rack.question) {
            (Ask::SaveAs(None), Some(Question::Name { typed, .. })) => {
                let name = typed.trim().to_owned();
                if !usable(&name) {
                    return Err("this name cannot be used for a file".into());
                }
                Ask::SaveAs(Some(name))
            }
            (Ask::SaveAs(None), _) => {
                rack.question = Some(Question::Name {
                    typed: String::new(),
                    error: String::new(),
                });
                return Ok(());
            }
            (ask, _) => ask,
        };
        // Nobody but this one is asked.
        let (mut part, mut only) = (doc.clone(), track.clone());
        // It stays in its place, as those in frozen audio come first.
        for (n, other) in only.inserts.iter_mut().enumerate() {
            other.foreign.take_if(|_| n != rack.slot);
        }
        part.tracks = vec![only];
        let (capture, of) = (self.hosts.capture(&part), own.instance);
        let keyed = track.inserts[rack.slot].key.is_some();
        let exports = matches!(ask, Ask::Export(_)) && ending(own).is_some();
        let (whole, rate) = (self.hosts.plugs().cloned(), doc.sample_rate);
        let whole = whole.filter(|_| exports);
        let worker = thread::Builder::new().name("plug-in settings".into());
        self.rack.wanted = Some(Wanted {
            worker: worker.spawn(move || {
                let known = capture.answers(&mut part);
                let inserts = part.tracks.iter_mut().flat_map(|t| &mut t.inserts);
                let own = inserts.filter_map(|i| i.foreign.as_mut()).next();
                let (Some(plugs), Some(own)) = (whole, own) else {
                    return (part, Ok(known));
                };
                // Its file has nothing but the state.
                let state = plugs.whole(own, rate, keyed);
                let done = state.map(|state| own.state = Some(state));
                (part, done.map(|()| known))
            })?,
            rack: rack.id,
            of,
            values: own.values.clone(),
            ask,
        });
        Ok(())
    }
    /// Goes on with what waited for a plug-in, once a frame.
    pub(super) fn poll_hosted(&mut self, ctx: &egui::Context) {
        self.poll_trial(ctx);
        let Some(wanted) = &self.rack.wanted else {
            return;
        };
        let holds = self.rendering();
        if !wanted.worker.is_finished() || holds {
            ctx.request_repaint_after(Duration::from_millis(20));
            return;
        }
        let Some(wanted) = self.rack.wanted.take() else {
            return;
        };
        ctx.request_repaint();
        let mut open = self.rack.open.iter();
        let Some(mut rack) = open.find(|r| r.id == wanted.rack).cloned() else {
            return;
        };
        let done = self.finish_hosted(&mut rack, wanted);
        if let Err(e) = done {
            match &mut rack.question {
                Some(Question::Name { error, .. }) => *error = e.to_string(),
                _ => self.status = format!("Error · {e}"),
            }
        }
        self.put_rack(rack);
    }
    fn finish_hosted(&mut self, rack: &mut Rack, wanted: Wanted) -> Result<()> {
        let done = wanted.worker.join();
        let (part, known) = done.map_err(|_| "the plug-in was not asked")?;
        let known = known?;
        let now = hosted(Some(&part), wanted.of).ok_or("this plug-in is gone")?;
        let stale = Stale {
            now: now.2.clone(),
            values: wanted.values,
            ask: wanted.ask,
        };
        if !known {
            rack.question = Some(Question::Stale(Box::new(stale)));
            return Ok(());
        }
        self.try_hosted(rack, stale)
    }
    /// The same, but in a take it is tried first, and waits for its end if need be.
    fn try_hosted(&mut self, rack: &mut Rack, stale: Stale) -> Result<()> {
        self.rack.untried = None;
        let done = self.do_hosted(rack, stale.clone());
        let Some(new) = self.rack.untried.take() else {
            return done;
        };
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (track, slot, now) = hosted(Some(doc), stale.now.instance).ok_or("gone")?;
        let (rate, now) = (doc.sample_rate, now.clone());
        let keyed = doc.tracks[track].inserts[slot].key.is_some();
        let plugs = self
            .hosts
            .plugs()
            .cloned()
            .ok_or("the plug-in is not here")?;
        let mut want = now.clone();
        (want.values, want.state) = new.clone();
        let worker = thread::Builder::new().name("plug-in settings".into());
        self.rack.trial = Some(Trial {
            worker: worker.spawn(move || plugs.tries(&now, &want, rate, keyed))?,
            rack: rack.id,
            new,
            stale,
        });
        Ok(())
    }
    /// What has come of that, once a frame.
    fn poll_trial(&mut self, ctx: &egui::Context) {
        let takes = self.tape.live.is_some() || self.recording.is_some();
        if !takes
            && !self.rendering()
            && let Some((of, new)) = self.rack.later.pop_first()
        {
            if let Some(doc) = &mut self.doc {
                // Undo goes back to what it has by now.
                self.hosts.note(doc);
            }
            let now = hosted(self.doc.as_ref(), of).map(|o| o.2.clone());
            if let Some(now) = now {
                self.status = match self.take_hosted(&now, new) {
                    Ok(_) => format!("{} has the settings that waited for the take", now.name),
                    Err(e) => format!("Error · {e}"),
                };
            }
        }
        let Some(trial) = self.rack.trial.take_if(|t| t.worker.is_finished()) else {
            if self.rack.trial.is_some() || !self.rack.later.is_empty() {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            return;
        };
        ctx.request_repaint();
        let name = trial.stale.now.name.clone();
        let done = trial.worker.join();
        let done = done.unwrap_or_else(|_| Err("it could not be tried".into()));
        if let Err(why) = done {
            self.status = format!("{name} gets these settings once the take is over, as {why}");
            self.rack.later.insert(trial.stale.now.instance, trial.new);
            return;
        }
        // It is heard with them by now, whatever has come of the window since.
        self.rack.tried = Some(trial.new.clone());
        let mut all = self.rack.open.iter();
        let done = match all.find(|r| r.id == trial.rack).cloned() {
            Some(mut rack) => {
                let done = self.try_hosted(&mut rack, trial.stale);
                self.put_rack(rack);
                done
            }
            None => self.take_hosted(&trial.stale.now, trial.new).map(drop),
        };
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    fn put_rack(&mut self, rack: Rack) {
        if let Some(old) = self.rack.open.iter_mut().find(|r| r.id == rack.id) {
            *old = rack;
        }
    }
    /// Does what was asked for with the sound that the plug-in has.
    fn do_hosted(&mut self, rack: &mut Rack, wanted: Stale) -> Result<()> {
        let mut now = wanted.now;
        let own = hosted(self.doc.as_ref(), now.instance).ok_or("this plug-in is gone")?;
        if own.2.values != wanted.values {
            if matches!(wanted.ask, Ask::Export(_)) {
                // Its state is from before that.
                return self.answer_hosted(rack, wanted.ask);
            }
            // It was turned while it was asked.
            now.values.clone_from(&own.2.values);
        }
        let root = self.rack.shelf.root().to_owned();
        let hosted = |of: u64, name: String, path: Option<PathBuf>, kept: Sound| Hosted {
            of,
            name,
            path,
            own: None,
            locked: false,
            kept: Some(kept),
            held: None,
        };
        let of = now.instance;
        rack.hosted.follow(&now);
        let pick = match wanted.ask {
            Ask::Save => {
                let path = rack
                    .hosted
                    .path
                    .clone()
                    .ok_or("save it under a name first")?;
                // Somebody may have put another one there since.
                let (kept, locked) = read(&path, &now)?;
                if rack.hosted.kept.as_ref() != Some(&kept) {
                    return Err("this settings file has changed since it was loaded".into());
                }
                if locked {
                    return Err("this settings file is locked".into());
                }
                write(&path, &now, true)?;
                self.status = format!("Saved {}", name_of(&path));
                rack.hosted = hosted(of, name_of(&path), Some(path), sound(&now));
                return Ok(());
            }
            Ask::SaveAs(name) => {
                let name = name.ok_or("save it under a name first")?;
                let path = folder(&root, &now).join(format!("{name}.{ENDING}"));
                write(&path, &now, false)?;
                rack.question = None;
                self.status = format!("Saved {name}");
                rack.hosted = hosted(of, name, Some(path), sound(&now));
                return Ok(());
            }
            Ask::Copy => {
                self.status = format!("Copied the settings of {}", now.name);
                self.rack.hosted = Some(now);
                return Ok(());
            }
            Ask::SetDefault => {
                write(&default(&root, &now)?, &now, true)?;
                self.status = format!("Set the user default of {}", now.name);
                return Ok(());
            }
            Ask::Paste => {
                let own = self.rack.hosted.as_ref();
                let own = own.filter(|f| (&f.format, &f.id) == (&now.format, &now.id));
                let new = sound(own.ok_or("copy settings of this plug-in first")?);
                let of = self.take_hosted(&now, new)?;
                rack.hosted = Hosted {
                    of,
                    ..Hosted::default()
                };
                return Ok(());
            }
            Ask::Compare => {
                let kept = rack.hosted.kept.clone().ok_or("load settings first")?;
                let (new, held) = match rack.hosted.held.clone() {
                    Some(held) => (held, None),
                    None => (kept, Some(sound(&now))),
                };
                // Only once that has worked is it the other side.
                let of = self.take_hosted(&now, new)?;
                (rack.hosted.of, rack.hosted.held) = (of, held);
                return Ok(());
            }
            Ask::Export(file) => {
                let file = file.ok_or("choose a file first")?;
                let kind = file
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default();
                let state = now.state.as_ref().map(|s| &*s.0).unwrap_or_default();
                let all = match kind.to_lowercase().as_str() {
                    "vstpreset" if now.format == "vst3" => {
                        presets::write_vst(state, &now.id).map_err(|e| e.to_string())?
                    }
                    "aupreset" if now.format == "au" => {
                        presets::write_au(state, &now.id).map_err(|e| e.to_string())?
                    }
                    ENDING => serde_json::to_vec(&now.settings())?,
                    _ => return Err("this plug-in has no files with this ending".into()),
                };
                // It may belong to another program.
                put(&file, &all, false)?;
                self.status = format!("Exported {}", name_of(&file));
                return Ok(());
            }
            Ask::Take(path) => (path, None),
            Ask::Bring(n, told) => (None, Some((n, told))),
            Ask::Step(by) => {
                // The settings that it begins with come first, and those that it brings last.
                let files = list(&root, &now).into_iter().map(|p| (Some(p), None));
                let all = std::iter::once((None, None)).chain(files);
                let plugs = self.hosts.plugs();
                let told = plugs.and_then(|p| self.rack.brought.of(p, &now));
                let brought = told.iter().flat_map(|told| {
                    let count = told
                        .named()
                        .and_then(|n| n.as_ref().ok())
                        .map_or(0, Vec::len);
                    (0..count).map(move |n| (None, Some((n, told.clone()))))
                });
                let all = all.chain(brought);
                let all = all.collect::<Vec<_>>();
                let here = (&rack.hosted.path, rack.hosted.own);
                let old = all
                    .iter()
                    .position(|p| (&p.0, p.1.as_ref().map(|o| o.0)) == here);
                let next = old.unwrap_or(0) as isize + by;
                all[next.rem_euclid(all.len() as isize) as usize].clone()
            }
            Ask::Import | Ask::Lock(_) | Ask::Delete | Ask::ClearDefault | Ask::GoOn => {
                return Ok(());
            }
        };
        let (name, new, locked) = match &pick {
            (Some(path), _) => {
                let (new, locked) = read(path, &now)?;
                (name_of(path), new, locked)
            }
            (_, Some((n, told))) => {
                let list = self.hosts.plugs().map(|p| p.list());
                if !list.is_some_and(|l| told.is_of(&l, &now)) {
                    let name = &now.name;
                    let why = format!("{name} was looked for again meanwhile. Choose once more");
                    return Err(why.into());
                }
                let all = told.named().and_then(|a| a.as_ref().ok());
                let preset = all.and_then(|a| a.get(*n)).ok_or("no such preset")?;
                let new = (preset.values.clone(), preset.state.clone());
                (preset.name.clone(), new, false)
            }
            _ => (FACTORY.into(), Sound::default(), false),
        };
        let of = self.take_hosted(&now, new.clone())?;
        self.status = format!("Loaded {name}");
        rack.hosted = Hosted {
            own: pick.1.map(|own| own.0),
            locked,
            ..hosted(of, name, pick.0, new)
        };
        Ok(())
    }
}
