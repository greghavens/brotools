//! Which backups of a file were made here, written down beside them. Only those that are
//! still as they were made can be removed again. In doubt a file stays.
use super::{Result, assets::sha256, editor::turn, parent, render::mark};
use serde::{Deserialize, Serialize};
use std::{
    fs::Metadata,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Made {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    file: String,
    size: u64,
    /// When it was written last, in nanoseconds.
    time: String,
    /// What tells it from another file that is the same inside.
    id: String,
    hash: String,
}
fn nanos(at: SystemTime) -> Option<String> {
    let since = at.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some(since.as_nanos().to_string())
}
fn time(now: &Metadata) -> Option<String> {
    nanos(now.modified().ok()?)
}
/// Where the disk has it, and when it was made if that is known. None if the system
/// does not say where.
fn id(path: &Path, now: &Metadata) -> Option<String> {
    let (made, place) = mark(now, path);
    let (disk, file) = place?;
    Some(match made.and_then(nanos) {
        // Some disks get another number with each start of the system.
        Some(made) if cfg!(unix) => format!("{file} {made}"),
        made => format!("{disk} {file} {}", made.unwrap_or_default()),
    })
}
/// Nothing else leads to this file.
fn is_single(path: &Path, now: &Metadata) -> bool {
    #[cfg(unix)]
    let links = {
        let _ = path;
        Some(std::os::unix::fs::MetadataExt::nlink(now))
    };
    #[cfg(windows)]
    let links = {
        let _ = now;
        let file = std::fs::File::open(path).and_then(winapi_util::file::information);
        file.ok().map(|i| i.number_of_links())
    };
    links == Some(1)
}
impl Made {
    fn new(path: &Path, bytes: &[u8]) -> Option<Self> {
        let now = path.symlink_metadata().ok()?;
        Some(Self {
            file: path.file_name()?.to_str()?.into(),
            size: now.len(),
            time: time(&now)?,
            id: id(path, &now)?,
            hash: sha256(bytes),
            label: None,
        })
    }
    /// Where it is, unless it was changed, replaced or linked since.
    fn place(&self, home: &Path) -> Option<PathBuf> {
        let path = home.join(&self.file);
        // A name alone, whatever the list says.
        let named = path.file_name()?.to_str()? == self.file
            && self.file.starts_with("brotools-backup-")
            && path.parent() == Some(home);
        let now = path.symlink_metadata().ok()?;
        let same = now.is_file() && now.len() == self.size && time(&now)? == self.time;
        (named && same && id(&path, &now)? == self.id && is_single(&path, &now)).then_some(path)
    }
}
fn read(list: &Path) -> Result<Vec<Made>> {
    match list.symlink_metadata() {
        // What a list does not say plainly is not ours to remove, so a new one begins.
        Ok(now) if now.is_file() => {
            Ok(serde_json::from_slice(&std::fs::read(list)?).unwrap_or_default())
        }
        Ok(_) => Err("the list of backups is no file".into()),
        Err(_) => Ok(vec![]),
    }
}
fn write(list: &Path, all: &[Made]) -> Result<()> {
    let mut next = tempfile::Builder::new()
        .prefix(".brotools-saving-")
        .tempfile_in(parent(list))?;
    next.write_all(&serde_json::to_vec_pretty(all)?)?;
    next.persist(list)?;
    Ok(())
}
// A history entry gives no permission to remove its file. In particular, a
// backup made under unlimited retention never enters the pruning list here.
const HISTORY: &str = ".brotools-history";

fn index(project: &Path, suffix: &str) -> Result<PathBuf> {
    let file = project
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Missing project name")?;
    Ok(parent(project).join(format!(".{file}{suffix}")))
}

pub(super) fn remember(project: &Path, backup: &Path, bytes: &[u8]) -> Result<()> {
    let list = index(project, HISTORY)?;
    let mut all: Vec<Made> = match list.symlink_metadata() {
        Ok(now) if now.is_file() => serde_json::from_slice(&std::fs::read(&list)?)?,
        Ok(_) => return Err("Invalid revision history".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => read(&index(project, LIST)?)?,
        Err(e) => return Err(e.into()),
    };
    let newest = Made::new(backup, bytes).ok_or("Cannot index this backup")?;
    all.retain(|old| old.file != newest.file && old.place(parent(project)).is_some());
    all.push(newest);
    write(&list, &all)
}

pub struct Revision {
    project: PathBuf,
    home: PathBuf,
    entry: Made,
}
impl Revision {
    pub fn is_named_version(&self) -> bool {
        self.entry.file.starts_with("brotools-backup-version-")
    }
    pub fn label(&self) -> &str {
        self.entry.label.as_deref().unwrap_or_default()
    }
    pub fn set_label(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.chars().any(char::is_control) || name.chars().count() > 128 {
            return Err("Use up to 128 printable characters".into());
        }
        let _lock = turn(&self.project)?;
        self.bytes()?;
        let mut all = super::Session::revisions(&self.project)?
            .into_iter()
            .rev()
            .map(|r| r.entry)
            .collect::<Vec<_>>();
        let entry = all
            .iter_mut()
            .find(|e| {
                e.id == self.entry.id && e.file == self.entry.file && e.hash == self.entry.hash
            })
            .ok_or("Revision changed or no longer listed")?;
        if entry.label != self.entry.label {
            return Err("Revision name changed. Reopen Revision History".into());
        }
        let label = (!name.is_empty()).then(|| name.to_owned());
        entry.label.clone_from(&label);
        write(&index(&self.project, HISTORY)?, &all)?;
        self.entry.label = label;
        Ok(())
    }
    pub fn verified_source(&self) -> Result<(PathBuf, String)> {
        self.bytes()?;
        Ok((self.home.join(self.file()), self.entry.hash.clone()))
    }
    pub fn file(&self) -> &str {
        &self.entry.file
    }
    fn bytes(&self) -> Result<Vec<u8>> {
        let path = self
            .entry
            .place(&self.home)
            .ok_or("Revision is unavailable")?;
        let bytes = std::fs::read(path)?;
        if sha256(&bytes) != self.entry.hash {
            return Err("Revision changed on disk".into());
        }
        Ok(bytes)
    }
    pub fn inspect(&self) -> Result<super::Session> {
        let doc: super::Session = serde_json::from_slice(&self.bytes()?)?;
        if doc.version != 1 {
            return Err("Unsupported session version".into());
        }
        Ok(doc)
    }
    /// A sibling keeps the paths of all referenced media intact.
    pub fn restore_copy(&self, name: &str) -> Result<PathBuf> {
        let name = name.trim();
        if name.is_empty()
            || name.contains(['/', '\\', ':'])
            || name.chars().any(char::is_control)
            || matches!(name, "." | "..")
        {
            return Err("Enter a new session name without a path".into());
        }
        let path = self.home.join(format!("{name}.brotools"));
        let bytes = self.bytes()?;
        let doc: super::Session = serde_json::from_slice(&bytes)?;
        if doc.version != 1 {
            return Err("Unsupported session version".into());
        }
        let mut temp = tempfile::Builder::new()
            .prefix(".restoring-")
            .tempfile_in(&self.home)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&path)?;
        Ok(path)
    }
}
impl super::Session {
    /// Snapshot the last saved native document. Only automatic backups go
    /// into LIST, which alone grants permission to prune files.
    pub fn name_saved_version(project: &Path, name: &str) -> Result<Revision> {
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) || name.chars().count() > 128 {
            return Err("Enter a version name of up to 128 printable characters".into());
        }
        let _lock = turn(project)?;
        if !project.symlink_metadata()?.is_file() {
            return Err("Choose a saved native session".into());
        }
        let bytes = std::fs::read(project)?;
        let saved: Self = serde_json::from_slice(&bytes)?;
        if saved.version != 1 {
            return Err("Unsupported session version".into());
        }
        let mut all = Self::revisions(project)?
            .into_iter()
            .rev()
            .map(|r| r.entry)
            .collect::<Vec<_>>();
        if all
            .iter()
            .filter_map(|e| e.label.as_ref())
            .any(|s| s.eq_ignore_ascii_case(name))
        {
            return Err("That version name is already in use".into());
        }
        let home = parent(project);
        let mut temp = tempfile::Builder::new()
            .prefix("brotools-backup-version-")
            .suffix(".json")
            .tempfile_in(home)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        let path = temp.into_temp_path();
        let mut entry = Made::new(&path, &bytes).ok_or("Cannot index this version")?;
        entry.label = Some(name.to_owned());
        all.push(entry.clone());
        write(&index(project, HISTORY)?, &all)?;
        path.keep()?;
        Ok(Revision {
            project: project.to_owned(),
            home: home.to_owned(),
            entry,
        })
    }

    pub fn revisions(project: &Path) -> Result<Vec<Revision>> {
        let home = parent(project);
        let list = index(project, HISTORY)?;
        let entries = match list.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => read(&index(project, LIST)?)?,
            Err(e) => return Err(e.into()),
            Ok(now) if now.is_file() => serde_json::from_slice(&std::fs::read(&list)?)?,
            Ok(_) => return Err("Invalid revision history".into()),
        };
        Ok(entries
            .into_iter()
            .rev()
            .filter(|entry| entry.place(home).is_some())
            .map(|entry| Revision {
                project: project.to_owned(),
                home: home.to_owned(),
                entry,
            })
            .collect())
    }
}

const LIST: &str = ".brotools-backups";
/// A backup that is saved as a session is one of its own from now on. Call it before
/// the file itself is locked, as this locks the one that it was a backup of.
pub(super) fn strike(path: &Path) -> Result<()> {
    let own = path.file_name().and_then(|n| n.to_str());
    let Some(own) = own.filter(|n| n.starts_with("brotools-backup-")) else {
        return Ok(());
    };
    for list in std::fs::read_dir(parent(path))? {
        let list = list?.path();
        let of = list.file_name().and_then(|n| n.to_str());
        let of = of.and_then(|n| n.strip_prefix('.')?.strip_suffix(LIST));
        let Some(of) = of else { continue };
        let _turn = turn(&parent(path).join(of))?;
        let Ok(mut all) = read(&list) else { continue };
        let count = all.len();
        all.retain(|m| m.file != own);
        if all.len() < count {
            write(&list, &all)?;
        }
    }
    Ok(())
}
/// Notes the newest backup and removes the oldest ones, so that so many stay. Call it
/// while the file itself is locked.
pub(super) fn keep(path: &Path, newest: &Path, bytes: &[u8], most: usize) -> Result<()> {
    let home = parent(path);
    let own = path.file_name().ok_or("missing file name")?;
    let list = home.join(format!(".{}{LIST}", own.to_str().ok_or("no name")?));
    let mut all = read(&list)?;
    all.push(Made::new(newest, bytes).ok_or("the backup cannot be noted")?);
    all.retain(|m| m.place(home).is_some());
    let spare = all.len().saturating_sub(most.max(1));
    for old in all.drain(..spare) {
        let same = |at: &PathBuf| std::fs::read(at).is_ok_and(|now| sha256(&now) == old.hash);
        if let Some(at) = old.place(home).filter(same) {
            std::fs::remove_file(at)?;
        }
    }
    write(&list, &all)
}
