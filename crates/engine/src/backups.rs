//! Which backups of a file were made here, written down beside them. Only those that are
//! still as they were made can be removed again. In doubt a file stays.
use super::{Result, assets::sha256, parent};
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
    file: String,
    size: u64,
    /// When it was written last, in nanoseconds.
    time: String,
    hash: String,
}
fn time(now: &Metadata) -> Option<String> {
    let since = now.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH);
    Some(since.ok()?.as_nanos().to_string())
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
            hash: sha256(bytes),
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
        (named && same && is_single(&path, &now)).then_some(path)
    }
}
/// Notes the newest backup and removes the oldest ones, so that so many stay. Call it
/// while the file itself is locked.
pub(super) fn keep(path: &Path, newest: &Path, bytes: &[u8], most: usize) -> Result<()> {
    let home = parent(path);
    let own = path.file_name().ok_or("missing file name")?;
    let list = home.join(format!(
        ".{}.brotools-backups",
        own.to_str().ok_or("no name")?
    ));
    let mut all: Vec<Made> = match list.symlink_metadata() {
        Ok(now) if now.is_file() => serde_json::from_slice(&std::fs::read(&list)?)?,
        Ok(_) => return Err("the list of backups is no file".into()),
        Err(_) => vec![],
    };
    all.push(Made::new(newest, bytes).ok_or("the backup cannot be noted")?);
    all.retain(|m| m.place(home).is_some());
    let spare = all.len().saturating_sub(most.max(1));
    for old in all.drain(..spare) {
        let same = |at: &PathBuf| std::fs::read(at).is_ok_and(|now| sha256(&now) == old.hash);
        if let Some(at) = old.place(home).filter(same) {
            std::fs::remove_file(at)?;
        }
    }
    let mut next = tempfile::Builder::new()
        .prefix(".brotools-saving-")
        .tempfile_in(home)?;
    next.write_all(&serde_json::to_vec_pretty(&all)?)?;
    next.persist(&list)?;
    Ok(())
}
