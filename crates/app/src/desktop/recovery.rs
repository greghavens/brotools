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
type Job = thread::JoinHandle<std::result::Result<Snapshot, String>>;
#[derive(Default)]
pub(super) struct Recovery {
    due: Option<Instant>,
    job: Option<Job>,
    last: Option<Snapshot>,
    pending: Vec<Snapshot>,
    /// Those of a session that needs none any more, still being written.
    retiring: Vec<Job>,
    /// The window closes once these are gone.
    closes: bool,
    /// How often in a row only a plug-in has changed.
    alone: u32,
    pub(super) error: Option<String>,
    /// Counts every change of the session, whatever made it.
    pub(super) revision: u64,
    pub(super) cleanup_error: Option<String>,
}
impl Recovery {
    pub(super) fn changed(&mut self) {
        self.alone = 0;
        self.revision += 1;
        // Do not postpone indefinitely during continuous edits.
        self.within(DELAY);
    }
    /// A plug-in has another state, which it can have again and again.
    pub(super) fn changed_by_itself(&mut self) {
        self.revision += 1;
        // From half a minute up to a quarter of an hour, or a plug-in that never rests
        // would have the session written all the time.
        self.within(DELAY * 10 * (1 << self.alone.min(5)));
    }
    /// Those that nobody needs any more are removed once they are there. Returns whether
    /// any is still to come.
    fn drain(&mut self) -> bool {
        let (done, rest) = std::mem::take(&mut self.retiring)
            .into_iter()
            .partition::<Vec<_>, _>(|j| j.is_finished());
        self.retiring = rest;
        let any = !done.is_empty();
        let made = done.into_iter().filter_map(|j| j.join().ok()?.ok());
        self.pending.extend(made);
        if any {
            self.retry_cleanup();
        }
        !self.retiring.is_empty()
    }
    /// Whether closing has to wait for the last autosave. The window closes by itself
    /// then.
    pub(super) fn close_later(&mut self, ctx: &egui::Context) -> bool {
        self.closes = self.drain();
        if self.closes {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        self.closes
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
        (self.due, self.alone, self.error) = (None, 0, None);
        // One that is still being written can wait for a plug-in, and nobody waits
        // for that.
        match self.job.take() {
            Some(job) if !job.is_finished() => self.retiring.push(job),
            job => {
                self.job = job;
                let failed = self.finish().err();
                self.error = failed.map(|e| format!("Autosave worker failed · {e}"));
            }
        }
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
        capture: hosts::Capture,
    ) -> Result<()> {
        let dir = root()?;
        self.job = Some(
            thread::Builder::new()
                .name("session-autosave".into())
                .spawn(move || {
                    capture.note(&mut doc, "Autosaved");
                    let made = Snapshot::write(&dir, &doc, &from, file.as_ref());
                    made.map_err(|e| e.to_string())
                })?,
        );
        self.due = None;
        self.alone += 1;
        Ok(())
    }
}
/// The program as the window holds it. However that ends, what is not saved yet is written
/// once more on the way out.
pub(super) struct Kept(pub Studio);
impl eframe::App for Kept {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
        let done = catch_unwind(AssertUnwindSafe(|| self.0.update(ctx, frame)));
        start::forget_lost();
        if let Err(why) = done {
            // At once, as the system can end the program while the rest is taken apart.
            self.0.keep_unsaved();
            resume_unwind(why);
        }
    }
}
impl Drop for Kept {
    fn drop(&mut self) {
        self.0.keep_unsaved();
    }
}
impl Studio {
    /// Writes an autosave now if the last edits have none yet. Closing in the usual way has
    /// asked before, and leaves nothing to do here.
    fn keep_unsaved(&mut self) {
        let owed = self.recovery.due.take().is_some() | self.recovery.job.take().is_some();
        let doc = self.doc.as_ref().filter(|_| owed && !self.allow_close);
        let Some(doc) = doc.filter(|_| self.dirty()) else {
            return;
        };
        let written =
            root().and_then(|dir| Snapshot::write(&dir, doc, &self.path, self.original.as_ref()));
        match written {
            Ok(own) => eprintln!("Autosaved to {}", own.path.display()),
            Err(e) => eprintln!("Autosave failed: {e}"),
        }
    }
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
        if self.recovery.drain() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if std::mem::take(&mut self.recovery.closes) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(job) = &self.recovery.job {
            if !job.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(150));
                return;
            }
            if let Err(e) = self.recovery.finish() {
                self.recovery.error = Some(format!("Autosave failed · {e}"));
                self.recovery.due = Some(Instant::now() + Duration::from_secs(15));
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
                self.hosts.capture(doc),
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
        let failed = thread::spawn(|| Err("write failed".into()));
        while !failed.is_finished() {
            thread::sleep(Duration::from_millis(1));
        }
        studio.recovery.job = Some(failed);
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
    #[test]
    fn one_that_is_still_written_holds_nobody_up_and_leaves_nothing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Project.brotools");
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        let own = Snapshot::write(dir.path(), studio.doc.as_ref().unwrap(), &path, None)?;
        let file = own.path.clone();
        studio.recovery.job = Some(thread::spawn(move || {
            thread::sleep(Duration::from_millis(600));
            Ok(own)
        }));
        let since = Instant::now();
        studio.recovery.clean();
        assert!(since.elapsed() < Duration::from_millis(300));
        let ctx = egui::Context::default();
        assert!(studio.recovery.close_later(&ctx) && file.exists());
        while studio.recovery.drain() {
            assert!(since.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!file.exists() && !studio.recovery.needs_cleanup());
        Ok(())
    }
    #[test]
    fn a_plug_in_that_never_rests_is_saved_more_and_more_seldom() {
        let mut own = Recovery::default();
        let left = |own: &Recovery| own.due.unwrap() - Instant::now();
        let mut last = Duration::ZERO;
        for _ in 0..5 {
            own.changed_by_itself();
            assert!(left(&own) > last);
            last = left(&own);
            (own.due, own.alone) = (None, own.alone + 1);
        }
        assert!(last > Duration::from_secs(400));
        // An edit is still saved as soon as any.
        own.changed_by_itself();
        own.changed();
        assert!(left(&own) <= DELAY);
        own.changed_by_itself();
        assert!(left(&own) <= DELAY);
    }
}
