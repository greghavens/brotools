//! Finds the CLAP, VST3, LV2 and Audio Unit plug-ins of this computer. A helper process of its own looks into
//! each file, so a bad one ends neither Bro Tools nor the search. What was found is
//! kept on disk, and a file that crashed or hung is left alone from then on.
//!
//! What is known of a file belongs to its contents and not to its name. An error on the
//! way, or a search that ends early, takes nothing from the list.
pub use super::clap::Found;
use super::{
    Helper, Result,
    clap::{AU, CLAP, COMPONENT, LONG, LV2, MOST, System, Told, VST3, fits, format, name, program},
    keep::Line,
    link,
    wire::{Answer, Inbox, TEXT, greeted},
};
use brotools_engine::plugins::Foreign;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::{self, File, TryLockError},
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::mpsc::{RecvTimeoutError, sync_channel},
    thread,
    time::{Duration, Instant},
};

/// How long a file may take. The helper ends by itself later than this.
pub const LIMIT: Duration = Duration::from_secs(20);
/// How long a file may take to be read, and all folders to be searched. Drives that
/// have gone away do not answer at all.
const READS: Duration = Duration::from_secs(60);
/// No folder for plug-ins is as deep or as full as this.
const DEEP: usize = 16;
const ENTRIES: usize = 200_000;
const FILES: usize = 4096;
/// The largest list that is written or read.
const STORE: usize = 256 << 20;
const VERSION: u32 = 2;
/// Goes up when more plug-ins can be opened than before. What was refused with a lower one
/// is looked at once more. What crashed or hung is not.
const ABLE: u32 = 2;
/// Ahead of what the first version of the list knew a file by.
const BEFORE: &str = "1:";

/// Where the plug-ins of a system are, those of the user first. `var` reads the
/// environment, with `HOME` for the folder of the user.
fn standard(system: System, var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let at = |base: &str, rest: &str| {
        let base = var(base).filter(|b| !b.is_empty())?;
        Some(PathBuf::from(base).join(rest))
    };
    let library = |format| format!("Library/Audio/Plug-Ins/{format}");
    let own = ["CLAP", "VST3", "LV2"].map(|format| {
        let small = format.to_lowercase();
        match system {
            System::Linux => [
                at("HOME", &format!(".{small}")),
                Some(Path::new("/usr/lib").join(small)),
            ],
            System::Windows => [
                at("LOCALAPPDATA", &format!("Programs/Common/{format}")),
                at("COMMONPROGRAMFILES", format),
            ],
            System::Mac => [
                at("HOME", &library(format)),
                Some(Path::new("/").join(library(format))),
            ],
        }
    });
    // What the user names comes first. The place where a program was started
    // decides nothing.
    let named = ["CLAP_PATH", "LV2_PATH"].map(|name| {
        let named = var(name).unwrap_or_default();
        let named = std::env::split_paths(&named).filter(|p| p.is_absolute());
        named.collect::<Vec<_>>()
    });
    // Others that are usual for some of them.
    let more = match system {
        System::Linux => [
            "/usr/local/lib/vst3",
            "/usr/lib64/lv2",
            "/usr/local/lib/lv2",
        ]
        .map(|p| Some(p.into()))
        .to_vec(),
        System::Windows => vec![at("APPDATA", "LV2")],
        System::Mac => vec![
            at("HOME", &library("Components")),
            Some(Path::new("/").join(library("Components"))),
            // Those of Apple.
            Some("/System/Library/Components".into()),
        ],
    };
    let own = own.into_iter().flatten().chain(more).flatten();
    named.into_iter().flatten().chain(own).collect()
}
/// The folders for plug-ins on this computer, there or not.
pub fn folders() -> Vec<PathBuf> {
    standard(System::HERE, |name| match name {
        "HOME" => std::env::home_dir().map(Into::into),
        _ => std::env::var_os(name),
    })
}

/// One path for each file, whatever ways lead there, and without loss where it is no
/// text.
fn key(place: &Path) -> String {
    match place.to_str() {
        Some(text) => text.into(),
        None => format!("{:?}", place.as_os_str()),
    }
}
#[derive(Default)]
struct Walk {
    /// In the order of the folders, and by name in each.
    files: Vec<(PathBuf, String)>,
    seen: BTreeSet<PathBuf>,
    entries: usize,
    /// There is more than can be searched, or something could not be read.
    cut: bool,
}
impl Walk {
    fn folder(&mut self, folder: &Path, deep: usize) {
        let gone = |e: &std::io::Error| e.kind() == ErrorKind::NotFound;
        // Most of these folders are not there.
        let place = match folder.canonicalize() {
            Ok(place) => place,
            Err(e) => {
                self.cut |= !gone(&e);
                return;
            }
        };
        if !self.seen.insert(place) {
            return;
        }
        let Ok(all) = fs::read_dir(folder) else {
            self.cut = true;
            return;
        };
        let room = ENTRIES.saturating_sub(self.entries);
        let all = all.take(room + 1).collect::<Vec<_>>();
        self.entries += all.len();
        self.cut |= all.len() > room || all.iter().any(|e| e.is_err());
        let mut all = all.into_iter().flatten().collect::<Vec<_>>();
        all.sort_by_key(|e| e.file_name());
        for path in all.into_iter().map(|e| e.path()) {
            // Links are followed. A pipe or a device is neither of the two.
            let there = match fs::metadata(&path) {
                Ok(there) => there,
                Err(e) => {
                    self.cut |= !gone(&e);
                    continue;
                }
            };
            let is = |end| {
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case(end))
            };
            let vst3 = is(VST3);
            let mac = System::HERE == System::Mac && (is(CLAP) || is(COMPONENT));
            let bundle = there.is_dir() && (vst3 || is(LV2) || mac);
            // Only on Windows VST3 has files without a folder of their own.
            let file = there.is_file() && (is(CLAP) || vst3 && System::HERE == System::Windows);
            if bundle || file {
                let Ok(place) = path.canonicalize() else {
                    self.cut = true;
                    continue;
                };
                if self.files.len() == FILES {
                    self.cut = true;
                    return;
                }
                let own = key(&place);
                if self.seen.insert(place) {
                    self.files.push((path, own));
                }
            } else if there.is_dir() {
                match deep < DEEP {
                    true => self.folder(&path, deep + 1),
                    false => self.cut = true,
                }
            }
        }
    }
}
/// Does this on a thread of its own, and waits no longer than this for it, or until `stop`
/// says why not to.
fn within<T: Send + 'static>(
    time: Duration,
    stop: &dyn Fn() -> Result<()>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    let (say, said) = sync_channel(1);
    let thread = thread::Builder::new().name("plug-in files".into());
    thread.spawn(move || {
        let _ = say.send(work());
    })?;
    let until = Instant::now() + time;
    loop {
        stop()?;
        let left = until.saturating_duration_since(Instant::now());
        match said.recv_timeout(left.min(Duration::from_millis(20))) {
            Ok(made) => return Ok(made),
            Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
            Err(_) => return Err("the drive does not answer".into()),
        }
    }
}

/// What a file is known by.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    size: u64,
    sha256: String,
}
/// Opens a file that is one. A pipe in its place would hold up whoever opens it.
fn open(path: &Path) -> Result<(File, u64)> {
    let mut how = File::options();
    how.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        how.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = how.open(path)?;
    let there = file.metadata()?;
    match there.is_file() {
        true => Ok((file, there.len())),
        false => Err("it is no file".into()),
    }
}
/// All of an open file, which stays as long as it is.
fn hash(file: &mut File, long: u64) -> Result<String> {
    hash_with_limit(file, long, long.saturating_add(1))
}
/// Per-listing LV2 budgets leave no room for even one extra byte. Check
/// metadata after reading to reject a file that outgrew the initial size.
pub(crate) fn asset_hash(file: &mut File, long: u64) -> Result<String> {
    hash_with_limit(file, long, long)
}
fn hash_with_limit(file: &mut File, long: u64, limit: u64) -> Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    // One that grows all the time has an end here too.
    let read = std::io::copy(&mut file.take(limit), &mut Taker(&mut hash))?;
    match read == long && file.metadata()?.len() == long {
        true => Ok(hex(&hash.finalize())),
        false => Err("it changes while it is read".into()),
    }
}
struct Taker<'a>(&'a mut Sha256);
impl Write for Taker<'_> {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.0.update(part);
        Ok(part.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn hex(all: &[u8]) -> String {
    all.iter().map(|b| format!("{b:02x}")).collect()
}
/// What a file or a bundle is known by, and whether it is for this computer. Both are
/// read from the same open file.
fn inspect(path: &Path) -> Result<(Identity, bool)> {
    let arm = cfg!(target_arch = "aarch64");
    if fs::metadata(path)?.is_file() {
        let (mut file, long) = open(path)?;
        let fits = fits(&mut file, long, System::HERE, arm)?;
        let sha256 = hash(&mut file, long)?;
        return Ok((Identity { size: long, sha256 }, fits));
    }
    let main = match program(path) {
        // The system keeps its own programs in another place, and they always fit.
        Err(_) if format(path) == AU && path.canonicalize()?.starts_with("/System") => None,
        main => Some(main?.canonicalize()?),
    };
    let (mut size, mut all) = (0u64, vec![]);
    let mut own = main.is_none().then_some(true);
    let mut folders = vec![(path.to_path_buf(), String::new())];
    let mut seen = BTreeSet::new();
    while let Some((folder, inside)) = folders.pop() {
        // A link can lead back here, and also to where the program is.
        if !seen.insert(folder.canonicalize()?) {
            continue;
        }
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let place = entry.path();
            let name = format!("{inside}/{}", key(Path::new(&entry.file_name())));
            // A link to nowhere is part of it as well.
            let Ok(there) = fs::metadata(&place) else {
                all.push((name, String::new()));
                continue;
            };
            if there.is_dir() {
                folders.push((place, name));
            } else if there.is_file() {
                let (mut file, long) = open(&place)?;
                if main
                    .as_ref()
                    .is_some_and(|m| place.canonicalize().is_ok_and(|p| p == *m))
                {
                    own = Some(fits(&mut file, long, System::HERE, arm)?);
                }
                size = size.saturating_add(long);
                all.push((name, hash(&mut file, long)?));
            }
            if all.len() + folders.len() > ENTRIES {
                return Err("it has too many files".into());
            }
        }
    }
    all.sort();
    let own = own.ok_or("its program lies elsewhere")?;
    let sha256 = hex(&Sha256::digest(serde_json::to_vec(&all)?));
    Ok((Identity { size, sha256 }, own))
}
fn inspect_soon(path: &Path, stop: &dyn Fn() -> Result<()>) -> Result<(Identity, bool)> {
    let path = path.to_path_buf();
    within(READS, stop, move || inspect(&path))?
}

/// What came of looking into a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Found(Vec<Found>),
    /// It is for another system or processor, and was not opened.
    Foreign,
    /// It could not be opened, and this is why. That can be over next time.
    Refused(String),
    Crashed,
    Hung,
}
impl Outcome {
    /// Whether the file is left alone until it changes or somebody asks.
    pub fn is_bad(&self) -> bool {
        matches!(self, Self::Crashed | Self::Hung)
    }
}
/// A file, on a Mac also a folder, that was looked into.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// See `key`.
    pub place: String,
    /// How it was found, for whoever reads the list and for the helper.
    pub file: String,
    pub size: u64,
    pub sha256: String,
    /// It was there the last time, and could be read. Only then it is offered.
    pub here: bool,
    pub outcome: Outcome,
    /// What the scan that looked into it could open, see `ABLE`.
    #[serde(default)]
    able: u32,
}
impl Entry {
    fn is(&self, own: &Identity) -> bool {
        let sha256 = self.before().unwrap_or(&self.sha256);
        (self.size, sha256) == (own.size, &own.sha256)
    }
    /// What the first version of the list knew it by. For a folder that was another
    /// number than now.
    fn before(&self) -> Option<&str> {
        self.sha256.strip_prefix(BEFORE)
    }
}
/// All that was found on this computer, in the order of the folders.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct List {
    version: u32,
    pub entries: Vec<Entry>,
    /// There were more files or folders than are searched, some could not be read, or
    /// the search ended early.
    pub cut: bool,
}
/// The file that a plug-in is in, as it was when it was looked into.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    id: String,
    file: PathBuf,
    own: Identity,
}
impl Placed {
    /// What a helper opens it by. An error if the file is another one by now, which
    /// nobody has looked into. Reads all of it.
    /// `stop` can end that.
    pub fn name(&self, stop: &dyn Fn() -> Result<()>) -> Result<String> {
        match inspect_soon(&self.file, stop)?.0 == self.own {
            true => name(&self.id, &self.file),
            false => Err("has changed on this computer. Look for plug-ins again".into()),
        }
    }
}
impl List {
    /// What the last scan has found. Nothing if there was none, or if the list
    /// cannot be read.
    pub fn load(store: &Path) -> Self {
        Self::read(store).ok().flatten().unwrap_or_default()
    }
    /// The first version of the list. What crashed or hung is still left alone, and all the
    /// rest is looked into again.
    fn first(bytes: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Old {
            file: String,
            size: u64,
            sha256: String,
            here: bool,
            outcome: Outcome,
        }
        #[derive(Deserialize)]
        struct First {
            version: u32,
            entries: Vec<Old>,
        }
        let old = serde_json::from_slice::<First>(bytes).ok();
        let old = old.filter(|o| o.version == 1)?.entries.into_iter();
        let bad = old.filter(|o| o.outcome.is_bad()).map(|o| Entry {
            place: o.file.clone(),
            file: o.file,
            size: o.size,
            sha256: format!("{BEFORE}{}", o.sha256),
            here: o.here,
            outcome: o.outcome,
            able: 0,
        });
        Some(Self {
            version: VERSION,
            entries: bad.collect(),
            cut: true,
        })
    }
    /// The same for whoever writes the next one. None if there is no list yet, or a
    /// damaged one, which is put aside. An error is no reason to forget it.
    fn read(store: &Path) -> Result<Option<Self>> {
        #[derive(Deserialize)]
        struct Head {
            version: u32,
        }
        let mut bytes = vec![];
        match File::open(store) {
            Ok(file) => file.take(STORE as u64 + 1).read_to_end(&mut bytes)?,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if bytes.len() > STORE {
            // It may well be a whole one, with files in it that are not to be opened.
            return Err("the list of plug-ins is too large to be read".into());
        }
        if let Ok(list) = serde_json::from_slice::<Self>(&bytes)
            && list.version == VERSION
        {
            return Ok(Some(list));
        }
        match serde_json::from_slice::<Head>(&bytes) {
            Ok(head) if head.version > VERSION => {
                Err("the list of plug-ins is of a newer Bro Tools".into())
            }
            _ => Ok(Self::first(&bytes)),
        }
    }
    /// In one step, so that a crash leaves the old or the new one.
    fn save(&self, store: &Path) -> Result<()> {
        let all = serde_json::to_vec_pretty(self)?;
        if all.len() > STORE {
            return Err("there are too many plug-ins for the list".into());
        }
        let folder = store.parent().ok_or("the list needs a folder")?;
        let mut temp = tempfile::NamedTempFile::new_in(folder)?;
        temp.write_all(&all)?;
        temp.as_file().sync_all()?;
        temp.persist(store)?;
        Ok(())
    }
    /// All plug-ins that can be opened, each with its file. One that is there twice
    /// is told twice, that of the first folder first.
    pub fn found(&self) -> impl Iterator<Item = (&Found, &Path)> {
        let here = self.entries.iter().filter(|e| e.here);
        here.flat_map(|e| {
            let all = match &e.outcome {
                Outcome::Found(all) => &all[..],
                _ => &[],
            };
            all.iter().map(|f| (f, Path::new(&e.file)))
        })
    }
    /// Where the plug-in of a session is. None if it is not on this computer.
    pub fn place(&self, kept: &Foreign) -> Option<Placed> {
        let same = |(own, file): &(&Found, &Path)| kept.format == format(file) && own.id == kept.id;
        // The version that the session was made with is the best.
        let all = self.found().filter(same).collect::<Vec<_>>();
        let best = all.iter().find(|(own, _)| own.version == kept.version);
        let (own, file) = best.or(all.first())?;
        let entry = self.entries.iter().find(|e| Path::new(&e.file) == *file)?;
        Some(Placed {
            id: own.id.clone(),
            file: file.to_path_buf(),
            own: Identity {
                size: entry.size,
                sha256: entry.sha256.clone(),
            },
        })
    }
}
/// Which files are opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which<'a> {
    /// New and changed ones, and those that said why they could not be opened.
    New,
    /// These and this one, whatever came of it before.
    Again(&'a Path),
    /// These and those that crashed or hung.
    Bad,
    All,
}
pub struct Scan<'a> {
    /// The program that looks into the files.
    pub helper: &'a Helper,
    pub folders: &'a [PathBuf],
    /// The file with the list. Its folder has to be there.
    pub store: &'a Path,
    /// See `LIMIT`.
    pub limit: Duration,
}
/// Lets the next scan begin. Closing the file is not enough, as a process that is
/// just being started has it open for a moment too.
struct Turn(File);
impl Turn {
    /// The file beside the list is never emptied and never replaced.
    fn take(store: &Path) -> Result<Self> {
        let mut name = store.file_name().ok_or("the list needs a name")?.to_owned();
        name.push(".lock");
        let mut how = File::options();
        let lock = how.create(true).truncate(false).write(true);
        let lock = lock.open(store.with_file_name(name))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self(lock)),
            Err(TryLockError::WouldBlock) => {
                Err("another window looks for plug-ins right now".into())
            }
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
/// A list that cannot be read is kept under a name that nothing has yet. Without a list
/// there is nothing to do.
fn put_aside(store: &Path) -> Result<()> {
    if fs::symlink_metadata(store).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Ok(());
    }
    let own = store.file_name().ok_or("the list needs a name")?;
    for n in 1..1000 {
        let mut name = own.to_owned();
        name.push(format!(".damaged-{n}"));
        let place = store.with_file_name(name);
        // Linking fails if there is one, and the list itself stays until it has worked.
        match fs::hard_link(store, &place) {
            Ok(()) => return Ok(fs::remove_file(store)?),
            Err(_) if fs::symlink_metadata(&place).is_ok() => {}
            // Not every drive has links.
            Err(_) => return Ok(fs::rename(store, place)?),
        }
    }
    Err("there are too many damaged lists of plug-ins".into())
}
/// What is known, and what this scan has seen of it.
struct Known {
    all: BTreeMap<String, Entry>,
    /// The files in their order.
    order: Vec<String>,
    /// Those that are not among them, and may still be there.
    rest: Vec<String>,
    cut: bool,
}
impl Known {
    /// `gone` are the entries that are not there any more.
    fn new(old: List, walk: &Walk, gone: &BTreeSet<String>) -> Self {
        let order = walk.files.iter().map(|f| f.1.clone()).collect::<Vec<_>>();
        let there = order.iter().collect::<BTreeSet<_>>();
        let mut all = BTreeMap::new();
        let mut rest = vec![];
        for mut entry in old.entries {
            if !there.contains(&entry.place) {
                // Bad ones are remembered when they are gone, and all others for as
                // long as nobody knows that they are.
                let gone = gone.contains(&entry.place);
                if gone && !entry.outcome.is_bad() {
                    continue;
                }
                entry.here &= walk.cut && !gone;
                rest.push(entry.place.clone());
            }
            all.insert(entry.place.clone(), entry);
        }
        Self {
            all,
            order,
            rest,
            cut: walk.cut,
        }
    }
    fn list(&self) -> List {
        let all = self.order.iter().chain(&self.rest);
        List {
            version: VERSION,
            entries: all.filter_map(|p| self.all.get(p).cloned()).collect(),
            cut: self.cut,
        }
    }
    /// What crashed or hung in another place, with the same contents.
    fn bad(&self, own: &Identity) -> Option<&Entry> {
        let mut bad = self.all.values().filter(|e| e.outcome.is_bad());
        bad.find(|e| e.is(own))
    }
}
impl Scan<'_> {
    /// Looks into one file after the other, and notes each at once. `each` hears
    /// which one is next, of how many, and ends the scan by returning false. That
    /// loses nothing. Takes a while, so it is not for the thread of the window.
    pub fn run(
        &self,
        which: Which,
        mut each: impl FnMut(&Path, usize, usize) -> bool,
    ) -> Result<List> {
        // Two at once would forget what the other has learnt.
        let _turn = Turn::take(self.store)?;
        let mut old = match List::read(self.store)? {
            Some(old) => old,
            None => {
                put_aside(self.store)?;
                List::default()
            }
        };
        let folders = self.folders.to_vec();
        let known = old
            .entries
            .iter()
            .map(|e| (e.place.clone(), e.file.clone()));
        let known = known.collect::<Vec<_>>();
        let first = old.entries.iter().filter(|e| e.before().is_some());
        let first = first.map(|e| e.file.clone()).collect::<Vec<_>>();
        let one = match which {
            Which::Again(one) => Some(one.to_path_buf()),
            _ => None,
        };
        // Everything that asks a drive is in here, or one that has gone away would keep
        // the lock for ever.
        let (walk, gone, asked, moved) = within(READS, &|| Ok(()), move || {
            // These were known by the way that led there.
            let moved = first.into_iter().filter_map(|file| {
                let there = Path::new(&file).canonicalize().ok()?;
                Some((file, key(&there)))
            });
            let moved = moved.collect::<BTreeMap<_, _>>();
            let mut walk = Walk::default();
            folders.iter().for_each(|f| walk.folder(f, 0));
            let there = walk.files.iter().map(|f| &f.1).collect::<BTreeSet<_>>();
            let known = known.into_iter().map(|(place, file)| {
                let place = moved.get(&place).cloned().unwrap_or(place);
                (place, file)
            });
            let missing = |file: &String| {
                let there = fs::symlink_metadata(file);
                there.is_err_and(|e| e.kind() == ErrorKind::NotFound)
            };
            let gone = known.filter(|k| !there.contains(&k.0));
            let gone = gone.filter(|k| missing(&k.1)).map(|k| k.0);
            let gone = gone.collect::<BTreeSet<_>>();
            (walk, gone, one.map(|one| one.canonicalize()), moved)
        })?;
        let asked = asked.transpose()?.map(|one| key(&one));
        for entry in &mut old.entries {
            if let Some(place) = moved.get(&entry.place) {
                entry.place.clone_from(place);
            }
        }
        let mut known = Known::new(old, &walk, &gone);
        for (n, (file, place)) in walk.files.iter().enumerate() {
            if !each(file, n, walk.files.len()) {
                known.cut = true;
                break;
            }
            let bad = known.all.get(place).is_some_and(|e| e.outcome.is_bad());
            let again = match which {
                Which::New => false,
                Which::Again(_) => asked.as_ref() == Some(place),
                Which::Bad => bad,
                Which::All => true,
            };
            let entry = self.look(file, place, &known, again)?;
            if known.all.get(place) != Some(&entry) {
                known.all.insert(place.clone(), entry);
                known.list().save(self.store)?;
            }
        }
        let list = known.list();
        list.save(self.store)?;
        Ok(list)
    }
    /// What is to be noted of a file. It is not opened if what is known of it
    /// still holds, unless somebody asks for it. An error is not that of the file.
    fn look(&self, file: &Path, place: &str, known: &Known, again: bool) -> Result<Entry> {
        let old = known.all.get(place);
        let entry = |own: Identity, outcome| Entry {
            place: place.into(),
            file: file.to_string_lossy().into(),
            size: own.size,
            sha256: own.sha256,
            here: true,
            outcome,
            able: ABLE,
        };
        // Nothing is known of it now, which is no news of what was.
        let unread = |why: String| match old {
            Some(old) => Entry {
                here: false,
                ..old.clone()
            },
            None => entry(
                Identity {
                    size: 0,
                    sha256: String::new(),
                },
                Outcome::Refused(why),
            ),
        };
        let (own, fits) = match inspect_soon(file, &|| Ok(())) {
            Ok(own) => own,
            Err(e) => return Ok(unread(e.to_string())),
        };
        if !again {
            // The number of a folder was made in another way before, so its size has to do.
            let as_before = |o: &Entry| o.before().is_some() && o.size == own.size;
            let same = old.filter(|o| o.is(&own) || as_before(o));
            let same = same.or_else(|| known.bad(&own));
            let again = |s: &Entry| match &s.outcome {
                Outcome::Refused(_) => true,
                Outcome::Foreign => s.able < ABLE,
                Outcome::Found(all) => s.able < ABLE && all.iter().any(|f| f.not.is_some()),
                _ => false,
            };
            if let Some(same) = same.filter(|s| !again(s)) {
                return Ok(Entry {
                    able: same.able,
                    ..entry(own, same.outcome.clone())
                });
            }
        }
        // One that cannot be named to a helper later is of no use now.
        let outcome = match name("a", file) {
            Err(e) => Outcome::Refused(e.to_string()),
            Ok(name) if name.len() + LONG > TEXT => Outcome::Refused("its path is too long".into()),
            Ok(_) if !fits => Outcome::Foreign,
            Ok(_) => self.open(file)?,
        };
        // Whatever came of it belongs to what was read before only if that is still
        // there.
        match inspect_soon(file, &|| Ok(())) {
            Ok((now, _)) if now == own => Ok(entry(own, outcome)),
            Ok(_) => Ok(unread("it changed while it was looked into".into())),
            Err(e) => Ok(unread(e.to_string())),
        }
    }
    /// Has a helper look into it. Only what happens once the helper has said that it is
    /// up, and turns to the file, is the fault of the file.
    fn open(&self, file: &Path) -> Result<Outcome> {
        let args = ["--list".as_ref(), file.as_os_str()];
        Ok(match look(self.helper, &args, self.limit)? {
            Looked::Told(all) => Self::told(&all),
            Looked::Hung => Outcome::Hung,
            Looked::Crashed => Outcome::Crashed,
        })
    }
    fn told(all: &[u8]) -> Outcome {
        match serde_json::from_slice(all) {
            Ok(Told::Found(all)) if all.len() <= MOST && all.iter().all(Found::is_sound) => {
                Outcome::Found(all)
            }
            Ok(Told::Refused(why)) => Outcome::Refused(why.chars().take(1000).collect()),
            _ => Outcome::Refused("what it tells of itself makes no sense".into()),
        }
    }
}

/// What has come of a helper that was to look into something.
pub(crate) enum Looked {
    Told(Vec<u8>),
    Hung,
    Crashed,
}
/// Has a helper do that, for this long at most.
pub(crate) fn look(helper: &Helper, args: &[&OsStr], limit: Duration) -> Result<Looked> {
    enum Step {
        Up,
        Told(Vec<u8>),
    }
    let until = Instant::now() + limit;
    let late = || match Instant::now() < until {
        true => Ok(()),
        false => Err("the helper for plug-ins does not start in time".into()),
    };
    let (child, stream) = link::begin(helper, args, &late)?;
    let line = Line::new(child, stream);
    let mut from = line.stream()?;
    let (say, said) = sync_channel(2);
    // It ends with the way, which is cut below whoever else holds the other end.
    let reader = thread::Builder::new().name("plug-in scan".into());
    reader.spawn(move || {
        if greeted(&mut from).is_err() || say.send(Step::Up).is_err() {
            return;
        }
        // Only now it turns to the file.
        if from.write_all(&[0]).is_err() {
            return;
        }
        if let Ok(Answer::Told(all)) = Inbox::default().read(&mut from) {
            let _ = say.send(Step::Told(all.to_vec()));
        }
    })?;
    let mut up = false;
    let outcome = loop {
        let left = until.saturating_duration_since(Instant::now());
        match said.recv_timeout(left) {
            Ok(Step::Up) => up = true,
            Ok(Step::Told(all)) => break Looked::Told(all),
            Err(RecvTimeoutError::Timeout) if up => break Looked::Hung,
            Err(RecvTimeoutError::Disconnected) if up => break Looked::Crashed,
            Err(RecvTimeoutError::Timeout) => late()?,
            Err(RecvTimeoutError::Disconnected) => {
                line.cut();
                return Err("the helper for plug-ins does not start".into());
            }
        }
    };
    line.cut();
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_asset_that_grew_stays_within_its_read_budget() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        file.write_all(b"abc")?;
        let original = file.metadata()?.len();
        let digest = asset_hash(&mut file, original)?;
        assert_eq!(digest, hash(&mut file, original)?);
        file.write_all(b"d")?;
        assert!(asset_hash(&mut file, original).is_err());
        assert_eq!(file.stream_position()?, original);
        Ok(())
    }

    #[test]
    fn every_system_has_its_folders() {
        let var = |name: &str| {
            let value = match name {
                "HOME" => "/home/a",
                "LOCALAPPDATA" => "/local",
                "COMMONPROGRAMFILES" => "/common",
                _ => return None,
            };
            Some(value.into())
        };
        let all = |system| standard(system, var);
        let paths = |all: &[&str]| all.iter().map(PathBuf::from).collect::<Vec<_>>();
        let [library, other, last] =
            ["CLAP", "VST3", "LV2"].map(|f| format!("/Library/Audio/Plug-Ins/{f}"));
        assert_eq!(
            all(System::Linux),
            paths(&[
                "/home/a/.clap",
                "/usr/lib/clap",
                "/home/a/.vst3",
                "/usr/lib/vst3",
                "/home/a/.lv2",
                "/usr/lib/lv2",
                "/usr/local/lib/vst3",
                "/usr/lib64/lv2",
                "/usr/local/lib/lv2"
            ])
        );
        assert_eq!(
            all(System::Mac),
            paths(&[
                &format!("/home/a{library}"),
                &library,
                &format!("/home/a{other}"),
                &other,
                &format!("/home/a{last}"),
                &last,
                "/home/a/Library/Audio/Plug-Ins/Components",
                "/Library/Audio/Plug-Ins/Components",
                "/System/Library/Components"
            ])
        );
        assert_eq!(
            all(System::Windows),
            paths(&[
                "/local/Programs/Common/CLAP",
                "/common/CLAP",
                "/local/Programs/Common/VST3",
                "/common/VST3",
                "/local/Programs/Common/LV2",
                "/common/LV2"
            ])
        );
        // What is not set is left out, and nothing is relative.
        assert_eq!(standard(System::Windows, |_| None), Vec::<PathBuf>::new());
        let here = std::env::temp_dir();
        let more = [here.clone(), "some/where".into(), here.join("b")];
        let named = std::env::join_paths(&more).unwrap();
        let var = |name: &str| (name == "CLAP_PATH").then(|| named.clone());
        let all = standard(System::Linux, var);
        let wanted = [
            here.clone(),
            here.join("b"),
            "/usr/lib/clap".into(),
            "/usr/lib/vst3".into(),
            "/usr/lib/lv2".into(),
            "/usr/local/lib/vst3".into(),
            "/usr/lib64/lv2".into(),
            "/usr/local/lib/lv2".into(),
        ];
        assert_eq!(all, wanted);
    }
    #[test]
    fn a_folder_is_known_by_all_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("A.clap");
        let inside = bundle.join("Contents/MacOS");
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("A"), "one").unwrap();
        fs::write(inside.join("../Info.plist"), "<dict/>").unwrap();
        let own = || inspect(&bundle).unwrap();
        let first = own();
        assert_eq!((first.0.size, first.1), (10, false));
        assert_eq!(first, own());
        fs::write(inside.join("A"), "One").unwrap();
        let second = own();
        assert_ne!(first.0, second.0);
        fs::write(inside.join("B"), "").unwrap();
        assert_ne!(second.0, own().0);
        // Also when its program is behind a link, and one leads back.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let far = dir.path().join("far");
            fs::rename(&inside, &far).unwrap();
            symlink(&far, &inside).unwrap();
            symlink(&bundle, far.join("back")).unwrap();
            let linked = own();
            fs::write(far.join("A"), "Two").unwrap();
            assert_ne!(linked.0, own().0);
        }
    }
    #[test]
    fn a_drive_that_does_not_answer_ends_nothing_else() {
        let since = Instant::now();
        let slow = within(Duration::from_millis(50), &|| Ok(()), || {
            thread::sleep(Duration::from_secs(5));
        });
        assert!(slow.is_err() && since.elapsed() < Duration::from_secs(2));
    }
    #[cfg(unix)]
    #[test]
    fn a_pipe_in_place_of_a_file_holds_nobody_up() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("a.clap");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let told = within(Duration::from_secs(5), &|| Ok(()), move || {
            open(&pipe).map(|_| ())
        });
        assert!(told.unwrap().unwrap_err().to_string().contains("no file"));
    }
    #[test]
    fn a_list_that_is_too_large_leaves_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("list");
        let entry = |size: usize| Entry {
            place: "/a".into(),
            file: "/a".into(),
            size: 1,
            sha256: String::new(),
            able: ABLE,
            here: true,
            outcome: Outcome::Refused("x".repeat(size)),
        };
        let list = |size| List {
            version: VERSION,
            entries: vec![entry(size)],
            cut: false,
        };
        list(1).save(&store).unwrap();
        assert!(list(STORE).save(&store).is_err());
        assert_eq!(List::load(&store), list(1));
    }
}
