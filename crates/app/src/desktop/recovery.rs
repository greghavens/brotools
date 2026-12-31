//! Non-destructive autosaves. Only the launching editor can retire its own snapshots.
use super::*;
use brotools_engine::file_sha256;
use brotools_session_import::Original;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

const DELAY: Duration = Duration::from_secs(3);
const SUFFIX: &str = ".autosave.brotools";

pub(super) fn root() -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|p| p.join("Library/Application Support"));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|p| p.join(".local/state")));
    Ok(base
        .filter(|p| p.is_absolute())
        .ok_or("no local state directory")?
        .join("Brotools/Recovery"))
}
pub(super) fn is_snapshot(p: &Path) -> bool {
    p.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.to_ascii_lowercase().ends_with(SUFFIX))
}
pub(super) fn available() -> bool {
    root()
        .ok()
        .and_then(|p| fs::read_dir(p).ok())
        .is_some_and(|mut entries| entries.any(|e| e.is_ok_and(|f| is_snapshot(&f.path()))))
}
struct Snapshot {
    path: PathBuf,
    digest: String,
    /// What a Pro Tools session needs to find back to its file.
    beside: Vec<(PathBuf, String)>,
    /// The plug-ins that did not say their state for it.
    silent: Vec<String>,
}
impl Snapshot {
    fn write(dir: &Path, doc: &Session, from: &Path, file: Option<&Original>) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let label: String = from
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .take(32)
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = dir.join(format!("{stamp}-{}-{label}{SUFFIX}", std::process::id()));
        let kept = file.map(|f| f.keep_beside(&path)).transpose()?;
        let beside = kept.into_iter().flatten();
        let beside = beside.map(|p| file_sha256(&p).map(|digest| (p, digest)));
        let beside = beside.collect::<Result<_>>()?;
        doc.save_recovery_copy(from, &path)?;
        let digest = file_sha256(&path)?;
        Ok(Self {
            path,
            digest,
            beside,
            silent: vec![],
        })
    }
    fn retire(&self) -> Result<()> {
        let own = std::iter::once((&self.path, &self.digest));
        let own = own.chain(self.beside.iter().map(|(path, digest)| (path, digest)));
        for (path, digest) in own {
            if path.try_exists()? {
                if !fs::symlink_metadata(path)?.is_file() || file_sha256(path)? != *digest {
                    // Someone edited it, and may need the rest.
                    break;
                }
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct Recovery {
    due: Option<Instant>,
    job: Option<thread::JoinHandle<std::result::Result<Snapshot, String>>>,
    last: Option<Snapshot>,
    pending: Vec<Snapshot>,
    pub(super) error: Option<String>,
    pub(super) cleanup_error: Option<String>,
}
impl Recovery {
    pub(super) fn changed(&mut self) {
        // Do not postpone indefinitely during continuous edits.
        self.within(DELAY);
    }
    /// A plug-in has another state, which it can have again and again.
    pub(super) fn changed_by_itself(&mut self) {
        self.within(DELAY * 10);
    }
    fn within(&mut self, time: Duration) {
        let due = Instant::now() + time;
        self.due = Some(self.due.map_or(due, |old| old.min(due)));
    }
    fn finish(&mut self) -> Result<()> {
        if let Some(job) = self.job.take() {
            let copy = job.join().map_err(|_| "autosave worker panicked")??;
            self.error = None;
            if let Some(previous) = self.last.replace(copy) {
                self.pending.push(previous);
            }
        }
        Ok(())
    }
    fn retry_cleanup(&mut self) {
        self.cleanup_with(Snapshot::retire);
    }
    fn cleanup_with(&mut self, mut retire: impl FnMut(&Snapshot) -> Result<()>) {
        self.pending.retain(|x| retire(x).is_err());
        self.cleanup_error = None;
        if !self.pending.is_empty() {
            self.cleanup_error = Some(format!(
                "Could not remove {} old autosave(s) · cleanup will retry",
                self.pending.len()
            ));
        }
    }
    pub(super) fn needs_cleanup(&self) -> bool {
        !self.pending.is_empty()
    }
    pub(super) fn clean(&mut self) {
        self.due = None;
        self.error = self
            .finish()
            .err()
            .map(|e| format!("Autosave worker failed · {e}"));
        if let Some(copy) = self.last.take() {
            self.pending.push(copy);
        }
        self.retry_cleanup();
    }
    fn start(
        &mut self,
        mut doc: Session,
        from: PathBuf,
        file: Option<Original>,
        plugs: Option<brotools_hosting::Plugs>,
    ) -> Result<()> {
        let dir = root()?;
        self.job = Some(
            thread::Builder::new()
                .name("session-autosave".into())
                .spawn(move || {
                    let plugs = plugs.filter(|p| p.plays(&doc));
                    let silent = plugs.map(|p| p.fetch(&mut doc, hosts::WAIT));
                    let made = Snapshot::write(&dir, &doc, &from, file.as_ref());
                    let mut made = made.map_err(|e| e.to_string())?;
                    made.silent = silent.unwrap_or_default();
                    Ok(made)
                })?,
        );
        self.due = None;
        Ok(())
    }
}
impl Studio {
    pub(super) fn recover(&mut self) -> Result<()> {
        if self.dirty() {
            return Err("save edits before recovering another session".into());
        }
        let dir = root()?;
        if !dir.is_dir() {
            return Err("no automatic recovery copies yet".into());
        }
        if let Some(path) = FileDialog::new()
            .set_directory(dir)
            .set_title("Open autosave · Save As to keep a new project")
            .add_filter("Bro Tools recovery", &["brotools"])
            .pick_file()
        {
            if !is_snapshot(&path) {
                return Err("choose an .autosave.brotools file".into());
            }
            self.run(Action::Open(path))?;
        }
        Ok(())
    }

    /// Writes an autosave the way the timer does. Returns its path.
    #[cfg(test)]
    pub(super) fn autosave_into(&self, dir: &Path) -> Result<PathBuf> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        Ok(Snapshot::write(dir, doc, &self.path, self.original.as_ref())?.path)
    }
    pub(super) fn poll_recovery(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.recovery.job {
            if !job.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(150));
                return;
            }
            if let Err(e) = self.recovery.finish() {
                self.recovery.error = Some(format!("Autosave failed · {e}"));
                self.recovery.due = Some(Instant::now() + Duration::from_secs(15));
            }
            let last = self.recovery.last.as_mut();
            let silent = last.map(|l| std::mem::take(&mut l.silent));
            if let Some(words) = silent.and_then(|s| hosts::silent(&s)) {
                self.status = format!("Autosaved · {words}");
            }
            self.recovery.retry_cleanup();
            ctx.request_repaint();
        }
        let Some(due) = self.recovery.due else { return };
        let remaining = due.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            ctx.request_repaint_after(remaining);
            return;
        }
        if !self.dirty() {
            self.recovery.clean();
        } else if let Some(doc) = &self.doc {
            let file = self.original.clone();
            if let Err(e) = self.recovery.start(
                doc.clone(),
                self.path.clone(),
                file,
                self.hosts.plugs().cloned(),
            ) {
                self.recovery.error = Some(format!("Autosave unavailable · {e}"));
                self.recovery.due = Some(Instant::now() + Duration::from_secs(15));
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_failure_retains_ownership_for_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("owned.brotools");
        fs::write(&path, b"snapshot")?;
        let mut state = Recovery {
            pending: vec![Snapshot {
                digest: file_sha256(&path)?,
                path: path.clone(),
                beside: vec![],
                silent: vec![],
            }],
            ..Default::default()
        };
        state.error = Some("write failed".into());
        state.cleanup_with(|_| Err("simulated temporary sharing violation".into()));
        assert!(state.needs_cleanup() && path.exists());
        assert_eq!(state.error.as_deref(), Some("write failed"));
        assert!(state.cleanup_error.is_some());
        state.clean();
        assert!(!path.exists());
        assert!(!state.needs_cleanup() && state.error.is_none());
        Ok(())
    }
    #[test]
    fn snapshots_preserve_offline_edits_and_other_windows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Project.brotools");
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        let doc = studio.doc.as_ref().unwrap();
        let other = Snapshot::write(dir.path(), doc, &path, None)?;
        let own = Snapshot::write(dir.path(), doc, &path, None)?;
        assert!(is_snapshot(&own.path));
        let mut restored = Studio::default();
        restored.run(Action::Open(own.path.clone()))?;
        assert!(restored.dirty() && restored.saved.is_none());
        assert!(restored.recovery.due.is_some());
        assert_eq!(restored.doc, studio.doc);
        let owned = own.path.clone();
        studio.recovery.last = Some(own);
        studio.saved = studio.doc.clone();
        studio.run(Action::Open(owned.clone()))?;
        assert!(owned.exists() && studio.recovery.due.is_some());
        studio.recovery.job = Some(thread::spawn(|| Err("write failed".into())));
        studio.recovery.clean();
        assert!(
            studio
                .recovery
                .error
                .as_ref()
                .unwrap()
                .contains("write failed")
        );
        assert!(!owned.exists());
        assert!(other.path.exists());
        fs::write(&other.path, "edited externally")?;
        let preserved = other.path.clone();
        other.retire()?;
        assert_eq!(fs::read_to_string(preserved)?, "edited externally");
        Ok(())
    }
}
