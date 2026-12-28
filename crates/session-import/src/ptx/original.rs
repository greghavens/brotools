//! The Pro Tools file an open session came from, and goes back into.
use super::{Place, Sources, container, document::Document, local_audio, read};
use brotools_engine::{Result, Session, file_sha256, replace_file};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

/// A document with the edits of a session in it. Nothing is on disk yet.
pub struct Rewritten {
    pub bytes: Vec<u8>,
    /// Edits the document could not take, one per line.
    pub missing: Vec<String>,
    /// What opening the document shows.
    pub reopened: Session,
}
/// A session after its file was written to another place.
pub struct Moved {
    pub original: Original,
    pub session: Session,
    /// What opening the new file shows.
    pub reopened: Session,
    /// Recordings the document lists that were not there to copy.
    pub absent: Vec<String>,
}
#[derive(Clone)]
pub struct Original {
    path: PathBuf,
    /// The document as it was opened. Tracks know their place in this one, so
    /// every save starts from it.
    raw: Arc<Vec<u8>>,
    /// What this session last read from the file or wrote to it. Missing when
    /// the file held something else by the time a session was recovered.
    disk: Option<Arc<Vec<u8>>>,
    /// Folder the user picked for the recordings.
    audio: Option<PathBuf>,
    /// The native project that media paths are relative to.
    project: PathBuf,
}
/// Where a recovered session belongs.
#[derive(Serialize, Deserialize)]
struct Note {
    path: PathBuf,
    audio: Option<PathBuf>,
    project: PathBuf,
    opened: String,
    disk: Option<String>,
}

fn folder(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
/// Writes a file that must not exist yet, whole or not at all.
fn publish(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(folder(path))?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .map_err(|e| format!("{}: {}", path.display(), e.error))?;
    Ok(())
}

impl Original {
    pub(crate) fn new(path: &Path, raw: Vec<u8>, audio: Option<&Path>, project: &Path) -> Self {
        let raw = Arc::new(raw);
        Self {
            path: path.to_owned(),
            disk: Some(raw.clone()),
            raw,
            audio: audio.map(Path::to_owned),
            project: project.to_owned(),
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn project(&self) -> &Path {
        &self.project
    }
    /// Folder the user picked for the recordings.
    pub fn audio(&self) -> Option<&Path> {
        self.audio.as_deref()
    }
    fn recordings(&self) -> &Path {
        self.audio.as_deref().unwrap_or(folder(&self.path))
    }
    /// Puts the edits of a session into the document and reads the result.
    pub fn rewrite(&self, session: &Session) -> Result<Rewritten> {
        let picked = self.audio.is_some();
        super::save(&self.raw, self.recordings(), picked, &self.project, session)
    }
    /// Replaces the file, if it still is what it was. Returns the backup of it,
    /// or nothing if the file already holds these bytes.
    pub fn replace(&mut self, bytes: Vec<u8>) -> Result<Option<PathBuf>> {
        let known = self
            .disk
            .as_ref()
            .ok_or("the file changed on disk, use Save As")?;
        if bytes == **known && read(&self.path)? == bytes {
            return Ok(None);
        }
        let backup = replace_file(&self.path, known, &bytes, ".ptx")?;
        self.disk = Some(Arc::new(bytes));
        Ok(Some(backup))
    }
    /// Writes the document to a new file. In another folder, the recordings it
    /// lists come along into Audio Files.
    pub fn save_as(&self, path: &Path, out: Rewritten, session: &Session) -> Result<Moved> {
        if path.symlink_metadata().is_ok() {
            return Err(format!("{} exists already, choose a new name", path.display()).into());
        }
        let home = folder(path).canonicalize()?;
        let stays = folder(&self.project)
            .canonicalize()
            .is_ok_and(|old| old == home);
        let project = path.with_extension("brotools");
        let mut session = session.clone();
        let Rewritten {
            bytes,
            mut reopened,
            ..
        } = out;
        let mut absent = vec![];
        let mut audio = self.audio.clone();
        if !stays {
            let copies;
            (copies, absent) = self.copy_recordings(&home)?;
            for session in [&mut session, &mut reopened] {
                *session = session.rebase(&self.project, &project)?;
                let clips = session.tracks.iter_mut().flat_map(|t| &mut t.clips);
                for (media, _) in clips.flat_map(|c| c.files_mut()) {
                    if let Some(copy) = copies.get(&home.join(&*media)) {
                        *media = copy.strip_prefix(&home).unwrap_or(copy).to_owned();
                    }
                }
            }
            audio = None;
        }
        publish(path, |f| Ok(f.write_all(&bytes)?))?;
        let original = Self {
            path: path.to_owned(),
            raw: self.raw.clone(),
            disk: Some(Arc::new(bytes)),
            audio,
            project,
        };
        Ok(Moved {
            original,
            session,
            reopened,
            absent,
        })
    }
    /// Copies every recording the document lists, unless it is there already.
    /// Returns where each file went, and the names of those not found.
    fn copy_recordings(&self, home: &Path) -> Result<(BTreeMap<PathBuf, PathBuf>, Vec<String>)> {
        let doc = Document::decode(&self.raw)?;
        let sources = Sources {
            doc: &doc,
            local: local_audio(self.recordings())?,
            place: Place::Keep(&self.project),
            chosen: self.audio.is_some(),
            claimed: HashMap::new(),
            mapped: BTreeMap::new(),
        };
        let target = home.join("Audio Files");
        // A name that is taken would leave two recordings to choose from.
        let there = local_audio(home)?;
        let mut plan = Vec::new();
        let mut absent = Vec::new();
        for (n, media) in doc.media.iter().enumerate() {
            let Ok(from) = sources.locate(n) else {
                absent.push(media.name.clone());
                continue;
            };
            // Names come from the document. None may lead out of the folder.
            if Path::new(&media.name).file_name() != Some(media.name.as_ref()) {
                return Err(format!("{} is not a file name", media.name).into());
            }
            let sha256 = file_sha256(from)?;
            let known = there.get(&media.name.to_lowercase());
            let to = match known.map(Vec::as_slice) {
                None => target.join(&media.name),
                Some([one])
                    if one.file_name() == Some(media.name.as_ref())
                        && file_sha256(one)? == sha256 =>
                {
                    one.clone()
                }
                Some(_) => {
                    let name = &media.name;
                    return Err(format!("another {name} is in {}", home.display()).into());
                }
            };
            plan.push((from.canonicalize()?, to, sha256, known.is_none()));
        }
        if plan.iter().any(|p| p.3) && !target.is_dir() {
            fs::create_dir(&target)?;
        }
        let mut copies = BTreeMap::new();
        for (from, to, sha256, new) in plan {
            // The document can list one file twice.
            if new && !to.try_exists()? {
                publish(&to, |out| crate::copy_recording(&from, out))?;
                if file_sha256(&to)? != sha256 {
                    return Err(format!("{} changed while it was copied", from.display()).into());
                }
            }
            copies.insert(from, to);
        }
        Ok((copies, absent))
    }

    fn beside(snapshot: &Path) -> [PathBuf; 2] {
        [
            snapshot.with_extension("ptx"),
            snapshot.with_extension("ptx.json"),
        ]
    }
    /// Keeps the document next to an autosave, so that a recovered session can
    /// still be saved to its own file. Returns what was written.
    pub fn keep_beside(&self, snapshot: &Path) -> Result<Vec<PathBuf>> {
        let [document, note] = Self::beside(snapshot);
        publish(&document, |f| Ok(f.write_all(&self.raw)?))?;
        let digest = |bytes: &[u8]| -> Result<String> {
            let mut temp = tempfile::NamedTempFile::new_in(folder(snapshot))?;
            temp.write_all(bytes)?;
            file_sha256(temp.path())
        };
        let about = Note {
            path: std::path::absolute(&self.path)?,
            audio: self.audio.as_ref().map(std::path::absolute).transpose()?,
            project: std::path::absolute(&self.project)?,
            opened: file_sha256(&document)?,
            disk: self.disk.as_ref().map(|d| digest(d)).transpose()?,
        };
        publish(&note, |f| Ok(serde_json::to_writer_pretty(f, &about)?))?;
        Ok(vec![document, note])
    }
    /// The file an autosaved session belongs to, if it is a Pro Tools one.
    pub fn of_snapshot(snapshot: &Path) -> Result<Option<Self>> {
        let [document, note] = Self::beside(snapshot);
        if !note.try_exists()? {
            return Ok(None);
        }
        let about: Note = serde_json::from_slice(&fs::read(&note)?)?;
        if file_sha256(&document)? != about.opened {
            return Err(format!("{} changed", document.display()).into());
        }
        // Another program may have saved the file since. Only the version that
        // the autosave knew can be replaced.
        let same = about.disk.is_some() && file_sha256(&about.path).ok() == about.disk;
        let disk = match same {
            true => Some(Arc::new(read(&about.path)?)),
            false => None,
        };
        let raw = read(&document)?;
        container::Container::parse(&raw)?;
        Ok(Some(Self {
            path: about.path,
            raw: Arc::new(raw),
            disk,
            audio: about.audio,
            project: about.project,
        }))
    }
}
