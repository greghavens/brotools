//! Finds the CLAP plug-ins of this computer. A helper process of its own looks into
//! each file, so a bad one ends neither Bro Tools nor the search. What was found is
//! kept on disk, and a file that crashed or hung is left alone from then on.
pub use super::clap::Found;
use super::{
    Helper, Result,
    clap::{CLAP, HEAD, MOST, System, Told, fits, name},
    wire::TEXT,
};
use brotools_engine::{file_sha256, plugins::Foreign, sha256};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File, TryLockError},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::mpsc::sync_channel,
    thread,
    time::{Duration, Instant},
};

/// How long a file may take. The helper ends by itself later than this.
pub const LIMIT: Duration = Duration::from_secs(20);
/// How long the end of one that was ended is waited for.
const LEAVE: Duration = Duration::from_secs(2);
/// The most that a helper may say of a file, in bytes.
const SAYS: u64 = 4 << 20;
/// No folder for plug-ins is as deep or as full as this.
const DEEP: usize = 16;
const ENTRIES: usize = 200_000;
const FILES: usize = 4096;
/// The largest list that is read.
const STORE: u64 = 256 << 20;
const VERSION: u32 = 1;

/// Where the plug-ins of a system are, those of the user first. `var` reads the
/// environment, with `HOME` for the folder of the user.
fn standard(system: System, var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let at = |base: &str, rest: &str| {
        let base = var(base).filter(|b| !b.is_empty())?;
        Some(PathBuf::from(base).join(rest))
    };
    let library = "Library/Audio/Plug-Ins/CLAP";
    let own = match system {
        System::Linux => [at("HOME", ".clap"), Some("/usr/lib/clap".into())],
        System::Windows => [
            at("LOCALAPPDATA", "Programs/Common/CLAP"),
            at("COMMONPROGRAMFILES", "CLAP"),
        ],
        System::Mac => [at("HOME", library), Some(Path::new("/").join(library))],
    };
    // What the user names comes first. The place where a program was started
    // decides nothing.
    let named = var("CLAP_PATH").unwrap_or_default();
    let named = std::env::split_paths(&named).filter(|p| p.is_absolute());
    named.chain(own.into_iter().flatten()).collect()
}
/// The folders for CLAP plug-ins on this computer, there or not.
pub fn folders() -> Vec<PathBuf> {
    standard(System::HERE, |name| match name {
        "HOME" => std::env::home_dir().map(Into::into),
        _ => std::env::var_os(name),
    })
}

#[derive(Default)]
struct Walk {
    files: Vec<PathBuf>,
    /// Each place once, whatever ways lead there.
    seen: BTreeSet<PathBuf>,
    entries: usize,
    /// There is more than can be searched.
    cut: bool,
}
impl Walk {
    fn folder(&mut self, folder: &Path, deep: usize) {
        // Most of these folders are not there.
        let Ok(place) = folder.canonicalize() else {
            return;
        };
        if !self.seen.insert(place) {
            return;
        }
        let Ok(all) = fs::read_dir(folder) else {
            return;
        };
        let room = ENTRIES.saturating_sub(self.entries);
        let mut all = all.flatten().take(room + 1).collect::<Vec<_>>();
        self.entries += all.len();
        self.cut |= all.len() > room;
        all.sort_by_key(|e| e.file_name());
        for path in all.into_iter().map(|e| e.path()) {
            // Links are followed. A pipe or a device is neither of the two.
            let Ok(there) = fs::metadata(&path) else {
                continue;
            };
            let named = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("clap"));
            let bundle = named && there.is_dir() && System::HERE == System::Mac;
            if bundle || named && there.is_file() {
                if self.files.len() == FILES {
                    self.cut = true;
                    return;
                }
                let new = path.canonicalize().is_ok_and(|p| self.seen.insert(p));
                if new {
                    self.files.push(path);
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
    pub file: String,
    pub size: u64,
    pub sha256: String,
    /// It was there the last time. Bad ones are remembered when they are gone.
    pub here: bool,
    pub outcome: Outcome,
}
/// All that was found on this computer, by the path.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct List {
    version: u32,
    pub entries: Vec<Entry>,
    /// There were more files or folders than are searched.
    pub cut: bool,
}
impl List {
    /// What the last scan has found. Nothing if there was none, or if the list
    /// cannot be read. The next scan makes it anew then.
    pub fn load(store: &Path) -> Self {
        let read = || -> Result<Self> {
            let mut bytes = vec![];
            File::open(store)?.take(STORE).read_to_end(&mut bytes)?;
            Ok(serde_json::from_slice(&bytes)?)
        };
        let list = read().ok().filter(|l| l.version == VERSION);
        list.unwrap_or_default()
    }
    /// In one step, so that a crash leaves the old or the new one.
    fn save(&self, store: &Path) -> Result<()> {
        let folder = store.parent().ok_or("the list needs a folder")?;
        let mut temp = tempfile::NamedTempFile::new_in(folder)?;
        temp.write_all(&serde_json::to_vec_pretty(self)?)?;
        temp.as_file().sync_all()?;
        temp.persist(store)?;
        Ok(())
    }
    /// All plug-ins that can be opened, each with its file. One that is there twice
    /// is told twice.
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
    /// What a helper opens the plug-in of a session by. None if it is not on this
    /// computer.
    pub fn place(&self, kept: &Foreign) -> Option<String> {
        let same = |(own, _): &(&Found, &Path)| kept.format == CLAP && own.id == kept.id;
        // The version that the session was made with is the best.
        let all = self.found().filter(same).collect::<Vec<_>>();
        let best = all.iter().find(|(own, _)| own.version == kept.version);
        let (own, file) = best.or(all.first())?;
        name(&own.id, file).ok()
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
        let lock = File::create(self.store.with_extension("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err("another window looks for plug-ins right now".into());
            }
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        let _turn = Turn(lock);
        let old = List::load(self.store).entries.into_iter();
        let mut known = old.map(|e| (e.file.clone(), e)).collect::<BTreeMap<_, _>>();
        let mut walk = Walk::default();
        self.folders.iter().for_each(|f| walk.folder(f, 0));
        let there = walk.files.iter().map(|f| f.to_string_lossy());
        let there = there.collect::<BTreeSet<_>>();
        known.retain(|file, entry| {
            // What is not seen for want of room may well be there.
            entry.here = there.contains(&**file) || walk.cut && Path::new(file).exists();
            entry.here || entry.outcome.is_bad()
        });
        let list = |known: &BTreeMap<String, Entry>| List {
            version: VERSION,
            entries: known.values().cloned().collect(),
            cut: walk.cut,
        };
        for (n, file) in walk.files.iter().enumerate() {
            if !each(file, n, walk.files.len()) {
                break;
            }
            let name = file.to_string_lossy().into_owned();
            let bad = || known.get(&name).is_some_and(|e| e.outcome.is_bad());
            let asked = match which {
                Which::New => false,
                Which::Again(one) => one == file,
                Which::Bad => bad(),
                Which::All => true,
            };
            let entry = self.look(file, known.get(&name).filter(|_| !asked))?;
            if known.get(&name) != Some(&entry) {
                known.insert(name, entry);
                list(&known).save(self.store)?;
            }
        }
        let list = list(&known);
        list.save(self.store)?;
        Ok(list)
    }
    /// What is to be noted of a file. It is not opened if what is known of it
    /// still holds. An error is not that of the file.
    fn look(&self, file: &Path, known: Option<&Entry>) -> Result<Entry> {
        let entry = |(size, sha256), outcome| Entry {
            file: file.to_string_lossy().into(),
            size,
            sha256,
            here: true,
            outcome,
        };
        let own = match (identity(file), known) {
            (Ok(own), _) => own,
            // Nothing says that a bad one has changed.
            (Err(_), Some(known)) if known.outcome.is_bad() => return Ok(known.clone()),
            (Err(e), _) => return Ok(entry((0, String::new()), Outcome::Refused(e.to_string()))),
        };
        if let Some(known) = known
            && (known.size, &known.sha256) == (own.0, &own.1)
            && !matches!(known.outcome, Outcome::Refused(_))
        {
            return Ok(known.clone());
        }
        // One that cannot be named to a helper later is of no use now.
        let outcome = match name("a", file) {
            Err(e) => Outcome::Refused(e.to_string()),
            Ok(name) if name.len() + super::clap::LONG > TEXT => {
                Outcome::Refused("its path is too long".into())
            }
            Ok(_) if !is_for_here(file) => Outcome::Foreign,
            Ok(_) => self.open(file)?,
        };
        Ok(entry(own, outcome))
    }
    /// Has a helper look into it.
    fn open(&self, file: &Path) -> Result<Outcome> {
        let mut command = self.helper.command();
        command.arg("--list").arg(file).stdin(Stdio::null());
        let program = self.helper.program.display();
        let child = command.spawn();
        let mut child = Guard(child.map_err(|e| format!("cannot start {program}: {e}"))?);
        let out = child.0.stdout.take().ok_or("no pipe from the helper")?;
        let (say, said) = sync_channel(1);
        thread::Builder::new()
            .name("plug-in scan".into())
            .spawn(move || {
                let mut all = vec![];
                // Behind the limit the pipe is closed.
                let read = out.take(SAYS + 1).read_to_end(&mut all);
                let _ = say.send(read.map(|_| all));
            })?;
        let since = Instant::now();
        let end = loop {
            if let Some(end) = child.0.try_wait()? {
                break end;
            }
            if since.elapsed() > self.limit {
                return Ok(Outcome::Hung);
            }
            thread::sleep(Duration::from_millis(5));
        };
        // Something that it has started can keep the pipe open.
        let Ok(said) = said.recv_timeout(LEAVE) else {
            return Ok(Outcome::Hung);
        };
        let said = said.ok().filter(|s| s.len() as u64 <= SAYS);
        let told = said.and_then(|s| serde_json::from_slice(&s).ok());
        Ok(match (told, end.code()) {
            (Some(Told::Found(all)), Some(0))
                if all.len() <= MOST && all.iter().all(Found::is_sound) =>
            {
                Outcome::Found(all)
            }
            (Some(Told::Refused(why)), Some(1)) => {
                Outcome::Refused(why.chars().take(1000).collect())
            }
            // Whoever ends without a word did not mean to.
            _ => Outcome::Crashed,
        })
    }
}
/// Lets the next scan begin. Closing the file is not enough, as a process that is
/// just being started has it open for a moment too.
struct Turn(File);
impl Drop for Turn {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
/// Ends a helper that still runs, and does not wait forever for that.
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let since = Instant::now();
        let _ = self.0.kill();
        while matches!(self.0.try_wait(), Ok(None)) && since.elapsed() < LEAVE {
            thread::sleep(Duration::from_millis(2));
        }
    }
}
fn digest(file: &Path) -> Result<String> {
    file_sha256(file).map_err(|e| e.to_string().into())
}
/// The size and the SHA-256 of a file. For a folder it is that of a list of all
/// files in it.
fn identity(file: &Path) -> Result<(u64, String)> {
    if fs::metadata(file)?.is_file() {
        return Ok((fs::metadata(file)?.len(), digest(file)?));
    }
    let (mut size, mut all, mut folders) = (0u64, vec![], vec![file.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let path = entry.path();
            // A link to a folder could lead back here.
            if entry.file_type()?.is_dir() {
                folders.push(path);
            } else if fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                size = size.saturating_add(fs::metadata(&path)?.len());
                let name = path.strip_prefix(file)?.to_string_lossy().into_owned();
                all.push((name, digest(&path)?));
            }
            if all.len() + folders.len() > ENTRIES {
                return Err("it has too many files".into());
            }
        }
    }
    all.sort();
    Ok((size, sha256(&serde_json::to_vec(&all)?)))
}
fn is_for_here(file: &Path) -> bool {
    let fits = |file: &Path| {
        let mut head = vec![];
        let read = File::open(file).map(|f| f.take(HEAD as u64).read_to_end(&mut head));
        read.is_ok_and(|r| r.is_ok()) && fits(&head, System::HERE, cfg!(target_arch = "aarch64"))
    };
    if file.is_file() {
        return fits(file);
    }
    let inside = fs::read_dir(file.join("Contents/MacOS"));
    inside.is_ok_and(|all| {
        let mut files = all.flatten().map(|e| e.path()).filter(|p| p.is_file());
        files.any(|p| fits(&p))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let paths = |all: [&str; 2]| all.map(PathBuf::from).to_vec();
        let library = "/Library/Audio/Plug-Ins/CLAP";
        assert_eq!(
            all(System::Linux),
            paths(["/home/a/.clap", "/usr/lib/clap"])
        );
        assert_eq!(
            all(System::Mac),
            paths([&format!("/home/a{library}"), library])
        );
        assert_eq!(
            all(System::Windows),
            paths(["/local/Programs/Common/CLAP", "/common/CLAP"])
        );
        // What is not set is left out, and nothing is relative.
        assert_eq!(standard(System::Windows, |_| None), Vec::<PathBuf>::new());
        let here = std::env::temp_dir();
        let more = [here.clone(), "some/where".into(), here.join("b")];
        let named = std::env::join_paths(&more).unwrap();
        let var = |name: &str| (name == "CLAP_PATH").then(|| named.clone());
        let all = standard(System::Linux, var);
        let wanted = [here.clone(), here.join("b"), "/usr/lib/clap".into()];
        assert_eq!(all, wanted);
    }
    #[test]
    fn a_folder_is_known_by_all_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("A.clap/Contents/MacOS");
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("A"), "one").unwrap();
        fs::write(inside.join("../Info.plist"), "two").unwrap();
        let own = || identity(&dir.path().join("A.clap")).unwrap();
        let first = own();
        assert_eq!((first.0, &first), (6, &own()));
        fs::write(inside.join("A"), "One").unwrap();
        let second = own();
        assert_ne!(first.1, second.1);
        fs::rename(inside.join("A"), inside.join("B")).unwrap();
        assert_ne!(second.1, own().1);
    }
}
