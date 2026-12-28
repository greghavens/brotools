//! Plug-in settings kept as files, the settings a new plug-in starts with, and
//! what the Compare button returns to.
use super::*;
use brotools_engine::plugins::{Insert, Param, Spec, spec};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
};

pub(super) type Params = BTreeMap<String, f32>;
const ENDING: &str = "bropreset";
const FOLDER: &str = "Plug-In Settings";
pub(super) const FACTORY: &str = "<factory default>";
pub(super) const USER: &str = "<user default>";
/// Settings that came with the session and match no file.
const OWN: &str = "<session settings>";
/// Nothing this large is one of our files.
const LARGEST: u64 = 1 << 20;
/// Files looked at in one folder tree, and how deep it goes.
const MOST: usize = 4000;
const DEEPEST: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Preset {
    /// None for the settings every plug-in is made with.
    pub path: Option<PathBuf>,
    pub name: String,
    /// Where it was found, to tell files of one name apart.
    pub folder: String,
    pub params: Params,
    pub locked: bool,
}
impl Preset {
    fn made(name: &str, params: Params) -> Self {
        Self {
            path: None,
            name: name.into(),
            folder: String::new(),
            params,
            locked: false,
        }
    }
}

/// The settings an insert came from, and the edits put aside to hear them.
#[derive(Clone)]
pub(super) struct Origin {
    pub preset: Preset,
    held: Option<Params>,
}
impl Origin {
    pub fn edited(&self, now: &Params) -> bool {
        *now != self.preset.params
    }
    pub fn comparable(&self, now: &Params) -> bool {
        self.edited(now) || self.held.is_some()
    }
    /// The settings to hear next.
    pub fn compare(&mut self, now: &Params) -> Params {
        if self.edited(now) {
            self.held = Some(now.clone());
            return self.preset.params.clone();
        }
        self.held.take().unwrap_or_else(|| now.clone())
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
    pub in_session: bool,
    /// For each plug-in, whether new ones use the settings kept here.
    defaults: BTreeMap<String, (bool, Params)>,
    copied: Option<(&'static str, Params)>,
    found: Option<Found>,
    /// By track, place and plug-in.
    origins: BTreeMap<(String, usize, String), Origin>,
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
    fs::File::open(path)?
        .take(LARGEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LARGEST {
        return Err("this is not a settings file".into());
    }
    let all: Value = serde_json::from_slice(&bytes)?;
    if all["version"] != 1 {
        return Err("this settings file needs another version of Bro Tools".into());
    }
    let id = all["plugin"].as_str().unwrap_or_default();
    if id != s.id {
        let name = spec(id).map_or("another plug-in", |s| s.name);
        return Err(format!("these settings are for {name}").into());
    }
    let params = values(&all["params"]).ok_or("this settings file is damaged")?;
    Ok(Preset {
        path: Some(path.into()),
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        folder: String::new(),
        params: tidy(s, &params)?,
        locked: all["locked"] == true,
    })
}
fn write(path: &Path, s: &Spec, params: &Params, locked: bool, replace: bool) -> Result<()> {
    let folder = path.parent().ok_or("no folder for settings")?;
    fs::create_dir_all(folder)?;
    let all = json!({"version": 1, "plugin": s.id, "locked": locked, "params": params});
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
fn usable(name: &str) -> bool {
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
fn gather(dir: &Path, folder: &str, deep: usize, s: &'static Spec, list: &mut Vec<Preset>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries = entries.flatten().take(MOST).collect::<Vec<_>>();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    let mut inside = Vec::new();
    for entry in entries {
        let (path, kind) = (entry.path(), entry.file_type());
        if kind.as_ref().is_ok_and(fs::FileType::is_dir) {
            inside.push(entry);
        } else if kind.is_ok_and(|k| k.is_file())
            && path.extension().is_some_and(|e| e == ENDING)
            && list.len() < MOST
            && let Ok(mut preset) = read(&path, s)
        {
            preset.folder = folder.into();
            list.push(preset);
        }
    }
    for entry in inside.into_iter().filter(|_| deep < DEEPEST) {
        let name = format!("{folder} / {}", entry.file_name().to_string_lossy());
        gather(&entry.path(), &name, deep + 1, s, list);
    }
}

impl Shelf {
    pub fn load(&mut self) {
        let home = std::env::home_dir().unwrap_or_default();
        let documents = home.join("Documents");
        let base = if documents.is_dir() { documents } else { home };
        self.root = base.join("Bro Tools").join(FOLDER);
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
        let mut insert = Insert::new(id);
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
        self.found = None;
        self.remember()
    }
    /// Look at the files again when they are next needed.
    pub fn look_again(&mut self) {
        self.found = None;
    }
    /// The defaults first, then the files of the root and session folders.
    pub fn list(&mut self, s: &'static Spec, session: Option<&Path>) -> &[Preset] {
        let current = |f: &Found| f.plugin == s.id && f.session.as_deref() == session;
        if !self.found.as_ref().is_some_and(current) {
            let mut list = vec![Preset::made(FACTORY, Params::new())];
            if let Some((_, params)) = self.defaults.get(s.id) {
                list.push(Preset::made(USER, params.clone()));
            }
            if self.root.is_absolute() {
                gather(&self.root.join(s.id), "Root Settings", 0, s, &mut list);
            }
            if let Some(folder) = session {
                let folder = folder.join(FOLDER).join(s.id);
                gather(&folder, "Session Settings", 0, s, &mut list);
            }
            self.found = Some(Found {
                plugin: s.id,
                session: session.map(Path::to_owned),
                list,
            });
        }
        self.found.as_ref().map_or(&[], |f| &f.list)
    }
    /// Where these settings came from, as far as it can be told.
    pub fn origin(
        &mut self,
        track: &str,
        slot: usize,
        insert: &Insert,
        session: Option<&Path>,
    ) -> Origin {
        let at = (track.to_owned(), slot, insert.plugin.clone());
        if let Some(origin) = self.origins.get(&at) {
            return origin.clone();
        }
        let own = || Preset::made(OWN, insert.params.clone());
        let preset = match spec(&insert.plugin) {
            Some(s) => {
                let mut list = self.list(s, session).iter();
                let same = list.find(|p| p.params == insert.params);
                same.cloned().unwrap_or_else(own)
            }
            None => own(),
        };
        let origin = Origin { preset, held: None };
        self.origins.insert(at, origin.clone());
        origin
    }
    pub fn came_from(&mut self, track: &str, slot: usize, plugin: &str, origin: Origin) {
        self.origins
            .insert((track.into(), slot, plugin.into()), origin);
    }
    /// The inserts of this track moved, or all of them belong to the past.
    pub fn forget(&mut self, track: Option<&str>) {
        self.origins
            .retain(|(name, ..), _| track.is_some_and(|t| t != name));
    }
    pub fn start(preset: Preset) -> Origin {
        Origin { preset, held: None }
    }
    pub fn copy(&mut self, s: &'static Spec, params: &Params) {
        self.copied = Some((s.id, params.clone()));
    }
    pub fn copied(&self, s: &Spec) -> Option<&Params> {
        self.copied.as_ref().filter(|c| c.0 == s.id).map(|c| &c.1)
    }
    /// Keep the settings under a new name.
    pub fn save_as(
        &mut self,
        s: &'static Spec,
        name: &str,
        params: &Params,
        session: Option<&Path>,
    ) -> Result<Preset> {
        let name = name.trim();
        if !usable(name) {
            return Err("this name cannot be used for a file".into());
        }
        let folder = match (self.in_session, session) {
            (true, Some(folder)) => folder.join(FOLDER),
            (true, None) => return Err("save the session first".into()),
            _ if self.root.is_absolute() => self.root.clone(),
            _ => return Err("no folder for settings".into()),
        };
        let path = folder.join(s.id).join(format!("{name}.{ENDING}"));
        write(&path, s, params, false, false)?;
        self.found = None;
        read(&path, s)
    }
    /// Replace the file these settings came from.
    pub fn save(&mut self, s: &'static Spec, old: &Preset, params: &Params) -> Result<Preset> {
        let path = old.path.as_ref().ok_or("these settings have no file")?;
        // Another window may have locked it since.
        if path.try_exists()? && read(path, s)?.locked {
            return Err("this settings file is locked".into());
        }
        write(path, s, params, false, true)?;
        self.found = None;
        read(path, s)
    }
    pub fn lock(&mut self, s: &'static Spec, old: &Preset, locked: bool) -> Result<Preset> {
        let path = old.path.as_ref().ok_or("these settings have no file")?;
        let now = read(path, s)?;
        write(path, s, &now.params, locked, true)?;
        self.found = None;
        read(path, s)
    }
    pub fn delete(&mut self, s: &'static Spec, old: &Preset) -> Result<()> {
        let path = old.path.as_ref().ok_or("these settings have no file")?;
        if read(path, s)?.locked {
            return Err("this settings file is locked".into());
        }
        fs::remove_file(path)?;
        self.found = None;
        Ok(())
    }
    /// Bring a file from elsewhere into the folder for new ones.
    pub fn import(
        &mut self,
        s: &'static Spec,
        from: &Path,
        session: Option<&Path>,
    ) -> Result<Preset> {
        let preset = read(from, s)?;
        let known = self.list(s, session).iter();
        let mut known = known.filter(|p| p.path.is_some() && p.name == preset.name);
        if let Some(same) = known.find(|p| p.params == preset.params) {
            return Ok(same.clone());
        }
        self.save_as(s, &preset.name, &preset.params, session)
    }
    #[cfg(test)]
    pub fn at(dir: &Path) -> Self {
        Self {
            file: Some(dir.join("plug-ins.json")),
            root: dir.join("Settings"),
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
        assert!(shelf.delete(s, &loud).is_err());
        let open = shelf.lock(s, &locked, false)?;
        let quiet = Params::from([("ratio".into(), 2.)]);
        assert_eq!(shelf.save(s, &open, &quiet)?.params, quiet);
        shelf.delete(s, &open)?;
        assert_eq!(names(&mut shelf), [FACTORY]);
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
        let mut origin = Shelf::start(Preset::made("A", base.clone()));
        assert!(!origin.comparable(&base));
        assert!(origin.comparable(&edited));
        assert_eq!(origin.compare(&edited), base);
        assert!(origin.comparable(&base));
        assert_eq!(origin.compare(&base), edited);
    }
}
