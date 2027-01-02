//! Plug-in settings kept as files, the settings a new plug-in starts with, and
//! what the Compare button returns to.
use super::*;
use brotools_engine::plugins::{Insert, Param, Sequence, Spec, spec};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    hash::{Hash, Hasher},
    io::{Read, Write},
    time::SystemTime,
};

pub(super) type Params = BTreeMap<String, f32>;
pub(super) const ENDING: &str = "bropreset";
const IN_ROOT: &str = "Root Settings";
const IN_SESSION: &str = "Session Settings";
const FOLDER: &str = "Plug-In Settings";
pub(super) const FACTORY: &str = "<factory default>";
pub(super) const USER: &str = "<user default>";
/// Settings that came with the session and match no file.
const OWN: &str = "<session settings>";
/// Nothing this large is one of our files.
const LARGEST: u64 = 1 << 20;
/// The state of a plug-in of somebody else can hold whole sounds.
pub(super) const LARGE: u64 = 1 << 26;
/// Entries looked at for one plug-in, and how deep the folders go.
const MOST: usize = 4000;
const DEEPEST: usize = 4;

/// Which file was read and what it held, to notice another in its place.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp {
    file: (u64, u64),
    made: Option<SystemTime>,
    changed: SystemTime,
    content: u64,
}
/// Drive and number of an open file.
#[cfg(unix)]
fn number(file: &fs::File) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let about = file.metadata()?;
    Ok((about.dev(), about.ino()))
}
#[cfg(windows)]
fn number(file: &fs::File) -> std::io::Result<(u64, u64)> {
    let about = winapi_util::file::information(file)?;
    Ok((about.volume_serial_number(), about.file_index()))
}
impl Stamp {
    fn new(file: (u64, u64), about: &fs::Metadata, bytes: &[u8]) -> Result<Self> {
        let mut hash = std::hash::DefaultHasher::new();
        bytes.hash(&mut hash);
        Ok(Self {
            file,
            made: about.created().ok(),
            changed: about.modified()?,
            content: hash.finish(),
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Preset {
    /// None for the settings every plug-in is made with.
    pub path: Option<PathBuf>,
    pub name: String,
    /// Where it was found, to tell files of one name apart.
    pub folder: String,
    /// The session whose folder it lies in, if any.
    home: Option<PathBuf>,
    stamp: Option<Stamp>,
    pub params: Params,
    pub sequence: Option<Box<Sequence>>,
    pub locked: bool,
}
impl Preset {
    #[cfg(test)]
    pub fn pretend() -> Self {
        Self::made("Loud", Params::default())
    }
    fn made(name: &str, params: Params) -> Self {
        Self {
            path: None,
            name: name.into(),
            folder: String::new(),
            home: None,
            stamp: None,
            params,
            sequence: None,
            locked: false,
        }
    }
    /// The same file or the same default, whatever it holds by now.
    pub fn same(&self, other: &Self) -> bool {
        match (&self.path, &other.path) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.name == other.name,
            _ => false,
        }
    }
    /// Keep the sound without a file to its name.
    pub fn detach(&mut self) {
        (self.path, self.home, self.stamp) = (None, None, None);
        (self.folder, self.locked) = (String::new(), false);
    }
    /// The file, as long as it still holds what was read from it.
    fn intact(&self, s: &'static Spec) -> Result<&Path> {
        let path = self.path.as_ref().ok_or("these settings have no file")?;
        if !path.try_exists()? {
            return Err("this settings file is gone".into());
        }
        let now = read(path, s)?;
        if (now.stamp, now.locked, &now.params) != (self.stamp, self.locked, &self.params) {
            return Err("this settings file has changed since it was loaded".into());
        }
        Ok(path)
    }
    /// Whether it lies in the folder of another session.
    pub fn foreign(&self, session: Option<&Path>) -> bool {
        self.home.is_some() && self.home.as_deref() != session
    }
    fn found_in(mut self, folder: &str, home: Option<&Path>) -> Self {
        self.folder = folder.into();
        self.home = home.map(Path::to_owned);
        self
    }
}

/// The settings an insert came from, and the edits put aside to hear them.
#[derive(Clone)]
pub(super) struct Origin {
    plugin: String,
    pub preset: Preset,
    /// The user chose or saved this file here. Settings that only look like
    /// those of a file never replace or delete it.
    pub loaded: bool,
    pub baseline: Option<Box<Sequence>>,
    held: Option<(Params, Option<Box<Sequence>>)>,
}
impl Origin {
    /// The file that belongs to these settings.
    pub fn file(&self) -> Option<&Preset> {
        Some(&self.preset).filter(|p| self.loaded && p.path.is_some())
    }
    pub fn edited(&self, now: &Params, steps: Option<&Sequence>) -> bool {
        *now != self.preset.params
            || self.baseline.as_deref().unwrap_or(&Sequence::default())
                != steps.unwrap_or(&Sequence::default())
    }
    pub fn comparable(&self, now: &Params, steps: Option<&Sequence>) -> bool {
        self.edited(now, steps) || self.held.is_some()
    }
    pub fn compare(
        &mut self,
        now: &Params,
        steps: &Option<Box<Sequence>>,
    ) -> (Params, Option<Box<Sequence>>) {
        if self.edited(now, steps.as_deref()) {
            self.held = Some((now.clone(), steps.clone()));
            return (self.preset.params.clone(), self.baseline.clone());
        }
        self.held
            .take()
            .unwrap_or_else(|| (now.clone(), steps.clone()))
    }
}

/// Files of one plug-in, as they were when last looked at.
struct Found {
    plugin: &'static str,
    session: Option<PathBuf>,
    list: Vec<Preset>,
}
#[derive(Default)]
pub(super) struct Shelf {
    /// Where choices are remembered. None until the application starts.
    file: Option<PathBuf>,
    root: PathBuf,
    /// Where groove templates are.
    pub grooves: PathBuf,
    pub in_session: bool,
    /// For each plug-in, whether new ones use the settings kept here.
    defaults: BTreeMap<String, (bool, Params)>,
    copied: Option<(&'static str, Params)>,
    found: Vec<Found>,
    /// By track and place.
    origins: BTreeMap<(usize, usize), Origin>,
}

/// Only values that differ from the default, as inserts keep them.
fn tidy(s: &'static Spec, params: &Params) -> Result<Params> {
    let mut insert = Insert::new(s.id);
    for (id, value) in params {
        let p = s.params.iter().find(|p| p.id == id);
        let p = p.ok_or_else(|| format!("{} has no control {id}", s.name))?;
        if p.tidy(*value) != *value {
            return Err(format!("{} is out of range", p.name).into());
        }
        insert.set(p, *value);
    }
    Ok(insert.params)
}
fn values(read: &Value) -> Option<Params> {
    let pairs = read.as_object()?.iter();
    pairs
        .map(|(id, v)| Some((id.clone(), v.as_f64()? as f32)))
        .collect()
}
pub(super) fn read(path: &Path, s: &'static Spec) -> Result<Preset> {
    let mut bytes = Vec::new();
    let file = fs::File::open(path)?;
    let (about, number) = (file.metadata()?, number(&file)?);
    file.take(LARGEST + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LARGEST {
        return Err("this is not a settings file".into());
    }
    let all: Value = serde_json::from_slice(&bytes)?;
    if all["version"] != 1 && all["version"] != 2 {
        return Err("this settings file needs another version of Bro Tools".into());
    }
    let id = all["plugin"].as_str().unwrap_or_default();
    if id != s.id {
        let name = spec(id).map_or("another plug-in", |s| s.name);
        return Err(format!("these settings are for {name}").into());
    }
    let params = values(&all["params"]).ok_or("this settings file is damaged")?;
    let sequence = match (all["version"].as_u64(), all.get("sequence")) {
        (Some(1), None) => None,
        (Some(2), Some(raw)) if s.id == "drums" => {
            let steps: Sequence = serde_json::from_value(raw.clone())?;
            if !steps.is_sound() {
                return Err("invalid drum pattern".into());
            }
            Some(Box::new(steps))
        }
        _ => return Err("unexpected or missing drum patterns".into()),
    };
    Ok(Preset {
        sequence,
        path: Some(path.into()),
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        folder: String::new(),
        home: None,
        stamp: Some(Stamp::new(number, &about, &bytes)?),
        params: tidy(s, &params)?,
        locked: all["locked"] == true,
    })
}
fn write(
    path: &Path,
    s: &Spec,
    params: &Params,
    sequence: Option<&Sequence>,
    locked: bool,
    replace: bool,
) -> Result<()> {
    let folder = path.parent().ok_or("no folder for settings")?;
    fs::create_dir_all(folder)?;
    let mut all = json!({"version": 1, "plugin": s.id, "locked": locked, "params": params});
    if let Some(steps) = sequence {
        if s.id != "drums" || !steps.is_sound() {
            return Err("invalid drum pattern".into());
        }
        all["version"] = json!(2);
        all["sequence"] = json!(steps);
    }
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), &all)?;
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path).map_err(|e| {
            match e.error.kind() == std::io::ErrorKind::AlreadyExists {
                true => "settings with this name exist already".to_owned(),
                false => e.error.to_string(),
            }
        })?;
    }
    Ok(())
}
/// A name every system accepts for a file.
pub(super) fn usable(name: &str) -> bool {
    let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let port = |kind: &str| {
        let n = stem.strip_prefix(kind);
        n.is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&&*stem) || port("COM") || port("LPT");
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(odd)
        && !device
}
/// Files of one plug-in in a folder and those inside, as far as `left` lasts.
fn gather(
    dir: &Path,
    folder: &str,
    deep: usize,
    s: &'static Spec,
    left: &mut usize,
    list: &mut Vec<Preset>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries = entries.flatten().take(*left).collect::<Vec<_>>();
    *left -= entries.len();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    let mut inside = Vec::new();
    for entry in entries {
        let (path, kind) = (entry.path(), entry.file_type());
        if kind.as_ref().is_ok_and(fs::FileType::is_dir) {
            inside.push(entry);
        } else if kind.is_ok_and(|k| k.is_file())
            && path.extension().is_some_and(|e| e == ENDING)
            && let Ok(mut preset) = read(&path, s)
        {
            preset.folder = folder.into();
            list.push(preset);
        }
    }
    for entry in inside.into_iter().filter(|_| deep < DEEPEST) {
        let name = format!("{folder} / {}", entry.file_name().to_string_lossy());
        gather(&entry.path(), &name, deep + 1, s, left, list);
    }
}

impl Shelf {
    pub fn load(&mut self) {
        let home = std::env::home_dir().unwrap_or_default();
        let documents = home.join("Documents");
        let base = if documents.is_dir() { documents } else { home };
        self.root = base.join("Bro Tools").join(FOLDER);
        self.grooves = base.join("Bro Tools").join("Grooves");
        let file = recovery::root().map(|r| r.with_file_name("plug-ins.json"));
        self.file = file.ok();
        self.recall();
    }
    fn recall(&mut self) {
        let Some(bytes) = self.file.as_ref().and_then(|f| fs::read(f).ok()) else {
            return;
        };
        let all = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
        self.in_session = all["in_session"] == true;
        if let Some(root) = all["root"].as_str().map(PathBuf::from)
            && root.is_absolute()
        {
            self.root = root;
        }
        for (id, kept) in all["defaults"].as_object().into_iter().flatten() {
            let params = values(&kept["params"]);
            // A plug-in that is missing today may be back tomorrow.
            let params = match spec(id) {
                Some(s) => params.and_then(|p| tidy(s, &p).ok()),
                None => params,
            };
            if let Some(params) = params {
                let on = kept["on"] == true;
                self.defaults.insert(id.clone(), (on, params));
            }
        }
    }
    fn remember(&self) -> Result<()> {
        let file = self.file.as_ref().ok_or("no settings folder")?;
        let folder = file.parent().ok_or("no settings folder")?;
        fs::create_dir_all(folder)?;
        let defaults = self.defaults.iter();
        let defaults = defaults
            .map(|(id, (on, params))| (id.clone(), json!({"on": on, "params": params})))
            .collect::<serde_json::Map<_, _>>();
        let all = json!({
            "in_session": self.in_session,
            "root": self.root.to_str(),
            "defaults": defaults,
        });
        let mut temp = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), &all)?;
        temp.as_file().sync_all()?;
        temp.persist(file)?;
        Ok(())
    }
    /// A new insert with the settings chosen for new ones.
    pub fn fresh(&self, id: &str) -> Insert {
        let mut insert = Insert::fresh(id);
        if let Some((true, params)) = self.defaults.get(id) {
            insert.params = params.clone();
        }
        insert
    }
    pub fn uses_own(&self, id: &str) -> Option<bool> {
        self.defaults.get(id).map(|d| d.0)
    }
    pub fn use_own(&mut self, id: &str, on: bool) -> Result<()> {
        if let Some(kept) = self.defaults.get_mut(id) {
            kept.0 = on;
        }
        self.remember()
    }
    pub fn set_own(&mut self, id: &str, params: &Params) -> Result<()> {
        let on = self.uses_own(id).unwrap_or(false);
        self.defaults.insert(id.into(), (on, params.clone()));
        self.remember()
    }
    pub fn save_in_session(&mut self, on: bool) -> Result<()> {
        self.in_session = on;
        self.remember()
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn set_root(&mut self, root: PathBuf) -> Result<()> {
        self.root = root;
        self.found.clear();
        self.remember()
    }
    /// Look at the files again when they are next needed.
    pub fn look_again(&mut self) {
        self.found.clear();
    }
    /// The defaults first, then the files of the session and root folders.
    pub fn list(&mut self, s: &'static Spec, session: Option<&Path>) -> &[Preset] {
        let current = |f: &Found| f.plugin == s.id && f.session.as_deref() == session;
        let at = self.found.iter().position(current).unwrap_or_else(|| {
            let mut list = vec![Preset::made(FACTORY, Insert::fresh(s.id).params)];
            if let Some((_, params)) = self.defaults.get(s.id) {
                list.push(Preset::made(USER, params.clone()));
            }
            if s.id == "tuner" {
                let tunings: &[(&str, &[u8])] = &[
                    ("Guitar Standard", &[40, 45, 50, 55, 59, 64]),
                    ("Guitar Drop D", &[38, 45, 50, 55, 59, 64]),
                    ("Guitar Open D", &[38, 45, 50, 54, 57, 62]),
                    ("Bass Standard", &[28, 33, 38, 43]),
                    ("Violin", &[55, 62, 69, 76]),
                    ("Cello", &[36, 43, 50, 57]),
                    ("Ukulele", &[67, 60, 64, 69]),
                ];
                for &(name, notes) in tunings {
                    let mut params =
                        Params::from([("chrm".into(), 0.), ("target".into(), f32::from(notes[0]))]);
                    for (n, key) in notes.iter().enumerate() {
                        params.insert(format!("in{:02}", n + 1), f32::from(*key));
                    }
                    list.push(Preset::made(name, params));
                }
            }
            let mut left = MOST;
            if let Some(folder) = session {
                let folder = folder.join(FOLDER).join(s.id);
                gather(&folder, IN_SESSION, 0, s, &mut left, &mut list);
                let own = list.iter_mut().filter(|p| p.path.is_some());
                own.for_each(|p| p.home = session.map(Path::to_owned));
            }
            if self.root.is_absolute() {
                gather(&self.root.join(s.id), IN_ROOT, 0, s, &mut left, &mut list);
            }
            self.found.push(Found {
                plugin: s.id,
                session: session.map(Path::to_owned),
                list,
            });
            self.found.len() - 1
        });
        &self.found[at].list
    }
    /// Where these settings came from, as far as it can be told.
    pub fn origin(
        &mut self,
        at: (usize, usize),
        insert: &Insert,
        session: Option<&Path>,
    ) -> Origin {
        if let Some(origin) = self.origins.get_mut(&at)
            && origin.plugin == insert.plugin
        {
            // Files in the folder of another session belong to that one.
            if origin.preset.foreign(session) {
                origin.preset.detach();
            }
            return origin.clone();
        }
        let own = || Preset {
            sequence: insert.sequence.clone(),
            ..Preset::made(OWN, insert.params.clone())
        };
        let preset = match spec(&insert.plugin) {
            Some(s) => {
                let mut list = self.list(s, session).iter();
                let same =
                    list.find(|p| p.params == insert.params && p.sequence == insert.sequence);
                same.cloned().unwrap_or_else(own)
            }
            None => own(),
        };
        let origin = Origin {
            loaded: false,
            ..Self::start(&insert.plugin, preset)
        };
        self.origins.insert(at, origin.clone());
        origin
    }
    pub fn came_from(&mut self, at: (usize, usize), origin: Origin) {
        self.origins.insert(at, origin);
    }
    /// Inserts moved. Those without a new place are forgotten.
    pub fn follow(&mut self, place: impl Fn(usize, usize) -> Option<(usize, usize)>) {
        let old = std::mem::take(&mut self.origins).into_iter();
        self.origins = old
            .filter_map(|((track, slot), o)| Some((place(track, slot)?, o)))
            .collect();
    }
    /// Another session begins.
    pub fn clear(&mut self) {
        self.origins.clear();
        self.found.clear();
    }
    pub fn start(plugin: &str, preset: Preset) -> Origin {
        Origin {
            plugin: plugin.into(),
            baseline: preset.sequence.clone(),
            preset,
            loaded: true,
            held: None,
        }
    }
    /// Tell every insert that came from this file what became of it.
    fn tell(&mut self, old: &Preset, news: impl Fn(&mut Preset)) {
        let all = self.origins.values_mut().map(|o| &mut o.preset);
        all.filter(|p| p.same(old) && p.stamp == old.stamp)
            .for_each(news);
        self.found.clear();
    }
    pub fn copy(&mut self, s: &'static Spec, params: &Params) {
        self.copied = Some((s.id, params.clone()));
    }
    pub fn copied(&self, s: &Spec) -> Option<&Params> {
        self.copied.as_ref().filter(|c| c.0 == s.id).map(|c| &c.1)
    }
    /// Keep the settings under a new name.
    #[cfg(test)]
    pub fn save_as(
        &mut self,
        s: &'static Spec,
        name: &str,
        params: &Params,
        session: Option<&Path>,
    ) -> Result<Preset> {
        self.add(s, name, params, None, false, session)
    }
    pub fn add(
        &mut self,
        s: &'static Spec,
        name: &str,
        params: &Params,
        sequence: Option<&Sequence>,
        locked: bool,
        session: Option<&Path>,
    ) -> Result<Preset> {
        let name = name.trim();
        if !usable(name) {
            return Err("this name cannot be used for a file".into());
        }
        let (folder, label, home) = match (self.in_session, session) {
            (true, Some(folder)) => (folder.join(FOLDER), IN_SESSION, session),
            (true, None) => return Err("save the session first".into()),
            _ if self.root.is_absolute() => (self.root.clone(), IN_ROOT, None),
            _ => return Err("no folder for settings".into()),
        };
        let path = folder.join(s.id).join(format!("{name}.{ENDING}"));
        write(&path, s, params, sequence, locked, false)?;
        self.found.clear();
        Ok(read(&path, s)?.found_in(label, home))
    }
    /// Replace the file these settings came from, unless it holds others now.
    #[cfg(test)]
    pub fn save(&mut self, s: &'static Spec, old: &Preset, params: &Params) -> Result<Preset> {
        self.replace(s, old, params, None)
    }
    pub fn replace(
        &mut self,
        s: &'static Spec,
        old: &Preset,
        params: &Params,
        sequence: Option<&Sequence>,
    ) -> Result<Preset> {
        let path = old.intact(s)?;
        if old.locked {
            return Err("this settings file is locked".into());
        }
        write(path, s, params, sequence, false, true)?;
        self.found.clear();
        Ok(read(path, s)?.found_in(&old.folder, old.home.as_deref()))
    }
    pub fn lock(&mut self, s: &'static Spec, old: &Preset, locked: bool) -> Result<Preset> {
        let path = old.intact(s)?;
        write(path, s, &old.params, old.sequence.as_deref(), locked, true)?;
        let now = read(path, s)?.found_in(&old.folder, old.home.as_deref());
        self.tell(old, |p| (p.locked, p.stamp) = (now.locked, now.stamp));
        Ok(now)
    }
    pub fn delete(&mut self, s: &'static Spec, old: &Preset) -> Result<()> {
        let path = old.intact(s)?;
        if old.locked {
            return Err("this settings file is locked".into());
        }
        fs::remove_file(path)?;
        self.tell(old, Preset::detach);
        Ok(())
    }
    /// Bring a file from elsewhere into the folder for new ones.
    pub fn import(
        &mut self,
        s: &'static Spec,
        from: &Path,
        session: Option<&Path>,
    ) -> Result<Preset> {
        let name = from.file_name().unwrap_or_default().to_string_lossy();
        let preset = read(from, s).map_err(|e| format!("{name}: {e}"))?;
        // Other programs may have changed what is there.
        self.found.clear();
        let known = self.list(s, session).iter();
        let mut known = known.filter(|p| p.path.is_some() && p.name == preset.name);
        if let Some(same) = known
            .find(|p| p.params == preset.params && p.sequence == preset.sequence)
            .cloned()
        {
            // A lock comes along, and one that is there stays.
            return match preset.locked && !same.locked {
                true => self.lock(s, &same, true),
                false => Ok(same),
            };
        }
        self.add(
            s,
            &preset.name,
            &preset.params,
            preset.sequence.as_deref(),
            preset.locked,
            session,
        )
    }
    #[cfg(test)]
    pub fn at(dir: &Path) -> Self {
        Self {
            file: Some(dir.join("plug-ins.json")),
            root: dir.join("Settings"),
            grooves: dir.join("Grooves"),
            ..Self::default()
        }
    }
}
/// Whether taking up these settings changes the latency.
pub(super) fn reshapes(s: &Spec, from: &Insert, to: &Params) -> bool {
    let value = |p: &Param| to.get(p.id).copied().unwrap_or(p.default);
    let mut all = s.params.iter().filter(|p| p.structural);
    all.any(|p| from.value(p) != value(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuner_targets_and_reference_return_with_the_preset() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut shelf = Shelf::at(dir.path());
        let s = spec("tuner").unwrap();
        let mut params = shelf
            .list(s, None)
            .iter()
            .find(|p| p.name == "Guitar Drop D")
            .unwrap()
            .params
            .clone();
        assert_eq!((params["in01"], params["in06"]), (38., 64.));
        params.insert("a440".into(), 442.);
        params.insert("in06".into(), 62.);
        params.insert("mode".into(), 1.);
        shelf.save_as(s, "Double Drop D", &params, None)?;
        let mut fresh = Shelf::at(dir.path());
        let preset = fresh
            .list(s, None)
            .iter()
            .find(|p| p.name == "Double Drop D")
            .unwrap();
        assert_eq!(preset.params, params);
        Ok(())
    }
    #[test]
    fn drum_files_keep_patterns_when_locked_imported_and_compared() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let mut shelf = Shelf::at(dir.path());
        let spec = spec("drums").unwrap();
        let mut steps = Sequence {
            on: true,
            swing: 85,
            ..Default::default()
        };
        steps.set(15, 10, 15, 123);
        let params = Params::new();
        let legacy = shelf.save_as(spec, "old", &params, None)?;
        assert!(legacy.sequence.is_none());
        let mut old = Shelf::start(spec.id, legacy);
        old.baseline = Some(Box::new(steps.clone()));
        let mut changed = steps.clone();
        changed.swing = 0;
        let edited = Some(Box::new(changed));
        assert!(old.comparable(&params, edited.as_deref()));
        let (_, back) = old.compare(&params, &edited);
        assert_eq!(back.as_deref(), Some(&steps));
        assert_eq!(old.compare(&params, &back).1, edited);
        let preset = shelf.add(spec, "beat", &params, Some(&steps), false, None)?;
        let locked = shelf.lock(spec, &preset, true)?;
        let mut dest = Shelf::at(other.path());
        let got = dest.import(spec, locked.path.as_deref().unwrap(), None)?;
        assert!(got.locked);
        assert_eq!(got.sequence.as_deref(), Some(&steps));
        let mut origin = Shelf::start(spec.id, got);
        let (_, loaded) = origin.compare(&params, &None);
        assert_eq!(loaded.as_deref(), Some(&steps));
        assert!(origin.compare(&params, &loaded).1.is_none());
        steps.swing = 101;
        assert!(
            dest.add(spec, "bad", &params, Some(&steps), false, None)
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn files_keep_every_setting_and_never_replace_each_other() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut shelf = Shelf::at(dir.path());
        let s = spec("comp").unwrap();
        let params = Params::from([("ratio".into(), 4.1), ("key_listen".into(), 1.)]);
        let loud = shelf.save_as(s, " Loud ", &params, None)?;
        assert_eq!((loud.name.as_str(), &loud.params), ("Loud", &params));
        assert!(shelf.save_as(s, "Loud", &Params::new(), None).is_err());
        for bad in ["", "a/b", "..", "CON", "com1.x", "end ."] {
            assert!(shelf.save_as(s, bad, &params, None).is_err(), "{bad}");
        }
        assert_eq!(read(loud.path.as_ref().unwrap(), s)?.params, params);
        assert!(read(loud.path.as_ref().unwrap(), spec("gate").unwrap()).is_err());
        let names = |shelf: &mut Shelf| {
            let list = shelf.list(s, None).iter();
            list.map(|p| p.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&mut shelf), [FACTORY, "Loud"]);
        let locked = shelf.lock(s, &loud, true)?;
        assert!(locked.locked && locked.params == params);
        // The old copy does not know about the lock.
        assert!(shelf.save(s, &loud, &Params::new()).is_err());
        assert!(shelf.save(s, &locked, &Params::new()).is_err());
        assert!(shelf.delete(s, &loud).is_err());
        let open = shelf.lock(s, &locked, false)?;
        let quiet = Params::from([("ratio".into(), 2.)]);
        let saved = shelf.save(s, &open, &quiet)?;
        assert_eq!(saved.params, quiet);
        shelf.delete(s, &saved)?;
        assert_eq!(names(&mut shelf), [FACTORY]);
        Ok(())
    }
    #[test]
    fn a_file_that_changed_or_moved_away_is_left_alone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut shelf = Shelf::at(dir.path());
        let s = spec("comp").unwrap();
        let ratio = |r: f32| Params::from([("ratio".into(), r)]);
        let first = shelf.save_as(s, "A", &ratio(2.), None)?;
        let second = shelf.save(s, &first, &ratio(3.5))?;
        // It keeps its place in the list, so stepping goes on from there.
        assert!(shelf.list(s, None).contains(&second));
        // A window that still holds the first version.
        assert!(shelf.save(s, &first, &ratio(5.)).is_err());
        assert!(shelf.lock(s, &first, true).is_err());
        assert!(shelf.delete(s, &first).is_err());
        assert_eq!(read(second.path.as_ref().unwrap(), s)?.params, ratio(3.5));
        // The same settings in a new file are another file.
        let path = second.path.clone().unwrap();
        fs::remove_file(&path)?;
        assert!(shelf.save(s, &second, &ratio(5.)).is_err() && !path.exists());
        let third = shelf.save_as(s, "A", &ratio(3.5), None)?;
        // Not even with the time of the first.
        let time = second.stamp.unwrap().changed;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(time)?;
        let third = Preset {
            stamp: read(&path, s)?.stamp,
            ..third
        };
        assert!(shelf.delete(s, &second).is_err() && path.exists());
        let second = third;
        // An imported lock stays, with a new copy and with one that is there.
        let locked = shelf.lock(s, &second, true)?;
        let from = locked.path.clone().unwrap();
        let mut other = Shelf::at(&dir.path().join("other"));
        assert!(other.import(s, &from, None)?.locked);
        let mut third = Shelf::at(&dir.path().join("third"));
        third.save_as(s, "A", &ratio(3.5), None)?;
        assert!(third.import(s, &from, None)?.locked);
        // Settings of one session are not files of the next.
        let (one, two) = (dir.path().join("One"), dir.path().join("Two"));
        shelf.save_in_session(true)?;
        let kept = shelf.save_as(s, "B", &ratio(7.), Some(&one))?;
        let mut insert = Insert::new("comp");
        insert.params = ratio(7.);
        shelf.came_from((0, 0), Shelf::start("comp", kept.clone()));
        let here = shelf.origin((0, 0), &insert, Some(&one)).preset;
        assert_eq!(here, kept);
        let there = shelf.origin((0, 0), &insert, Some(&two)).preset;
        assert!(there.path.is_none() && there.params == kept.params);
        // Looking like a file is not coming from it.
        let found = shelf.origin((0, 1), &insert, Some(&one));
        assert!(found.preset.path.is_some() && found.file().is_none());
        Ok(())
    }
    #[test]
    fn damaged_files_are_refused() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("x.bropreset");
        let s = spec("comp").unwrap();
        for text in [
            "",
            "{}",
            r#"{"version":2,"plugin":"comp","params":{}}"#,
            r#"{"version":1,"plugin":"comp"}"#,
            r#"{"version":1,"plugin":"comp","params":{"ratio":"4"}}"#,
            r#"{"version":1,"plugin":"comp","params":{"ratio":1e30}}"#,
            r#"{"version":1,"plugin":"comp","params":{"key_listen":0.5}}"#,
            r#"{"version":1,"plugin":"comp","params":{"nothing":0}}"#,
        ] {
            fs::write(&path, text)?;
            assert!(read(&path, s).is_err(), "{text}");
        }
        fs::write(
            &path,
            r#"{"version":1,"plugin":"comp","params":{"ratio":3}}"#,
        )?;
        // A value that is the default takes no place.
        assert!(read(&path, s)?.params.is_empty());
        Ok(())
    }
    #[test]
    fn new_plug_ins_start_with_the_chosen_default() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut shelf = Shelf::at(dir.path());
        let params = Params::from([("gain".into(), 3.)]);
        shelf.set_own("comp", &params)?;
        assert!(shelf.fresh("comp").params.is_empty());
        shelf.use_own("comp", true)?;
        shelf.save_in_session(true)?;
        let mut again = Shelf::at(dir.path());
        again.recall();
        assert_eq!(again.fresh("comp").params, params);
        assert!(again.in_session && again.fresh("eq7").params.is_empty());
        let s = spec("comp").unwrap();
        assert!(again.save_as(s, "x", &params, None).is_err());
        let session = dir.path().join("Song");
        let saved = again.save_as(s, "x", &params, Some(&session))?;
        assert!(saved.path.unwrap().starts_with(&session));
        assert_eq!(again.list(s, Some(&session)).len(), 3);
        Ok(())
    }
    #[test]
    fn compare_goes_back_and_forth() {
        let base = Params::from([("gain".into(), 3.)]);
        let edited = Params::from([("gain".into(), 5.)]);
        let mut origin = Shelf::start("comp", Preset::made("A", base.clone()));
        assert!(!origin.comparable(&base, None));
        assert!(origin.comparable(&edited, None));
        assert_eq!(origin.compare(&edited, &None).0, base);
        assert!(origin.comparable(&base, None));
        assert_eq!(origin.compare(&base, &None).0, edited);
    }
}
