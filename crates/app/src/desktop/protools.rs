//! A session opened from a Pro Tools file is saved back into that file.
use super::*;
use brotools_session_import::{Choices, Copies, Original, Rewritten, Second, Stale, Strips};

const WRONG: &str = "Mixer strips: track numbers are wrong and were not repaired. \
    A copy from before the first moved or deleted track can have the right ones: \
    a brotools-backup-….ptx next to the file, or the original after Save As";

const SHARE: &str = "two different values, not repaired. An earlier edit can have \
    left the second one behind, but a VCA master can be part of it too. A copy from before the \
    fader was moved can have the right one: a brotools-backup-….ptx next to the file, or the \
    original after Save As";

const MARKERS: &str = "Markers: they have entries for more tracks than the file has, and were not \
    repaired. If tracks were deleted, a copy from before that can have the right ones: \
    a brotools-backup-….ptx next to the file, or the original after Save As";

const PATHS: &str = "Paths: some name a track that is not in the file, and were not repaired. \
    If that track was deleted, a copy from before that can still have it: \
    a brotools-backup-….ptx next to the file, or the original after Save As";

/// What to do with track numbers that look wrong.
#[derive(Clone, Copy, PartialEq)]
enum Numbers {
    Ask,
    Keep,
    Repair,
}
type Shown = (Vec<Second>, bool);
/// A save that would lose something and waits for an answer.
pub(super) struct Unwritten {
    doc: Session,
    out: Rewritten,
    /// Another file to write. None for the one that is open.
    to: Option<Target>,
    numbers: Numbers,
    /// Old second values that the user saw, and whether to repair them.
    seconds: Option<Shown>,
    /// Everything that will be missing, one per line.
    lines: Vec<String>,
}
impl Unwritten {
    /// What stays wrong in the file. The user is told on every save.
    fn wrong(&self) -> Vec<String> {
        wrong(&self.out)
    }
    /// The question in one line, for whoever cannot answer it.
    pub fn says(&self) -> String {
        let mut all = self.wrong();
        all.extend(self.rows());
        let all = all.join("; ");
        format!("saving to the Pro Tools file needs an answer in the window: {all}")
    }
    /// The volumes that stay as they are and the edits that get lost, one per line.
    fn rows(&self) -> Vec<String> {
        let stuck = self.out.seconds.stuck.iter();
        let stuck = stuck.map(|s| format!("{} keeps two different values", s.name));
        stuck.chain(self.lines.iter().cloned()).collect()
    }
}
struct Target {
    path: PathBuf,
    copies: Copies,
}
pub(super) struct Recovered {
    pub session: Session,
    pub project: PathBuf,
    pub original: Option<Original>,
    pub note: String,
}

/// Leads an autosave back to the Pro Tools file it belongs to.
pub(super) fn recovered(snapshot: &Path, session: Session) -> Recovered {
    let found = Original::of_snapshot(snapshot).and_then(|original| {
        original
            .map(|o| {
                let session = session.rebase(snapshot, o.project())?;
                Ok((session, o))
            })
            .transpose()
    });
    let note = match found {
        Ok(Some((session, original))) => {
            let name = name(original.path());
            let note = match original.replaceable() {
                true => format!("Autosave opened · Save puts the recovered edits into {name}"),
                false => format!(
                    "Autosave opened · {name} is gone or was changed since, so Save asks for a new file"
                ),
            };
            return Recovered {
                session,
                project: original.project().to_owned(),
                note,
                original: Some(original),
            };
        }
        Ok(None) => "Autosave opened · Save As to keep recovered edits".into(),
        Err(e) => {
            format!("Autosave opened without its Pro Tools file ({e}) · Save As to keep edits")
        }
    };
    Recovered {
        session,
        project: snapshot.to_owned(),
        original: None,
        note,
    }
}
fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}
/// Tells the tracks of a session that was read again which ones they are. Their
/// place in the file says so. A track that was made up when the file was opened
/// has none, and there its role and the track it plays into have to agree. What
/// several tracks share says nothing.
fn keep_marks(read: &mut Session, known: &Session) {
    fn only<T>(mut all: impl Iterator<Item = T>) -> Option<T> {
        all.next().filter(|_| all.next().is_none())
    }
    /// Buses are named after the track they play into, and that name can go to
    /// another track. None while nobody knows which track that is. What is left
    /// of a name starts with a space, which no whole name does, so two buses of
    /// one session never get the same role.
    fn role(doc: &Session, i: usize) -> Option<(&str, Option<u64>)> {
        let track = doc.tracks.get(i).filter(|t| t.origin.is_none())?;
        if doc.is_aside(i) {
            // It is in no file, whatever it is called.
            return None;
        }
        let output = track.routing.output.as_ref();
        let Some(to) = output.and_then(|o| doc.tracks.iter().find(|t| t.name == *o)) else {
            return Some((&track.name, None));
        };
        let own = track.name.strip_prefix(&to.name);
        let own = own.filter(|o| o.starts_with(' ')).unwrap_or(&track.name);
        Some((own, Some(to.props.mark.id()?)))
    }
    fn roles(doc: &Session) -> Vec<Option<(&str, Option<u64>)>> {
        (0..doc.tracks.len()).map(|i| role(doc, i)).collect()
    }
    for track in read.tracks.iter_mut().filter(|t| t.origin.is_some()) {
        let same = known.tracks.iter().filter(|t| t.origin == track.origin);
        if let Some(same) = only(same) {
            track.props.mark = same.props.mark;
        }
    }
    // Such buses can play into each other. Each round reaches one further.
    loop {
        let (here, there) = (roles(read), roles(known));
        let open = |i: &usize| read.tracks[*i].props.mark.id().is_none();
        let found = (0..here.len()).filter(open).filter_map(|i| {
            let own = here[i]?;
            only(here.iter().filter(|r| **r == Some(own)))?;
            let same = (0..there.len()).filter(|&n| there[n] == Some(own));
            let mark = known.tracks[only(same)?].props.mark;
            mark.id().map(|_| (i, mark))
        });
        let found = found.collect::<Vec<_>>();
        if found.is_empty() {
            return;
        }
        for (i, mark) in found {
            read.tracks[i].props.mark = mark;
        }
    }
}
/// What looks wrong in the strips, and what the answers do.
fn numbers_text(file: &str, tracks: bool, stale: Stale) -> Vec<String> {
    let (what, repair) = match tracks {
        true => (
            "The track numbers in the mixer strips of {file} do not follow the order of the strips.",
            "Repair gives the tracks numbers in the order of the strips, and those of their \
             other playlists follow.",
        ),
        false => (
            "The mixer strips of {file} have the right track numbers, but the numbers of other \
             playlists lead behind the last one.",
            "Repair changes only these playlist numbers, so that they lead to the playlists \
             behind the tracks.",
        ),
    };
    let why = "An earlier version of Bro Tools left them like this when tracks were moved or \
        deleted, but another program can have meant them.";
    let without = "Other places in the file that name tracks by number are not checked. Without \
        it all numbers stay as they are. Moved or deleted tracks cannot be saved in either case. \
        Nothing is saved yet.";
    // After a repair nothing in the file shows this any more.
    let markers = match stale {
        Stale { markers: true, .. } => Some(
            "The markers of the file are wrong as well: they have entries for more tracks than \
             there are. Repair does not change them, and they stay wrong.",
        ),
        Stale { marked: true, .. } => Some(
            "The markers of the file have an entry for each track, and these can be wrong as well \
             if tracks were moved. That cannot be checked. Repair does not change them, and \
             afterwards nothing in the file shows it any more.",
        ),
        _ => None,
    };
    let mut all = vec![
        format!("{} {why}", what.replace("{file}", file)),
        format!("{repair} {without}"),
    ];
    all.extend(markers.map(str::to_owned));
    all
}
fn wrong(out: &Rewritten) -> Vec<String> {
    let numbers = (out.strips == Strips::Wrong).then(|| WRONG.to_owned());
    // Names can be long, and the window has them in its list.
    let shares = match out.seconds.stuck.len() {
        0 => None,
        1 => Some(format!("1 volume has {SHARE}")),
        n => Some(format!("{n} volumes have {SHARE}")),
    };
    let markers = out.stale.markers.then(|| MARKERS.to_owned());
    let paths = out.stale.paths.then(|| PATHS.to_owned());
    let back = (!out.returning.is_empty()).then(|| {
        let all = out.returning.join(", ");
        format!(
            "The sustain pedal or modulation wheel of {all} is not in this session, as an earlier version made it. It stays in the file and plays when you open that"
        )
    });
    let all = numbers.into_iter().chain(markers).chain(paths).chain(back);
    all.chain(shares).collect()
}
/// The answer, once one is clicked. None in it is to cancel. Enter clicks the button
/// that has the focus, and that is no answer about the file.
fn repair_buttons(ui: &mut egui::Ui) -> Option<Option<bool>> {
    let mut answer = None;
    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
    ui.horizontal(|ui| {
        for (label, with) in [
            ("Cancel", None),
            ("Repair and save", Some(true)),
            ("Save without repairing", Some(false)),
        ] {
            if ui.button(label).clicked() && !(enter && with.is_some()) {
                answer = Some(with);
            }
        }
    });
    answer
}
/// What looks wrong in the controls of a strip, and what the answers do.
fn seconds_text(file: &str) -> [String; 2] {
    [
        format!(
            "{file} holds every fader, mute and pan twice. These have two values that differ. An \
             earlier version of Bro Tools can have left the second one behind when the control was \
             changed, but another program can have meant both."
        ),
        "Repair sets the second value to the first, which is also where the automation of the \
         control starts in the file. It is not known which one Pro Tools reads. Without it both \
         stay as they are. Nothing is saved yet."
            .into(),
    ]
}
fn is_pro_tools(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ptx") || e.eq_ignore_ascii_case("ptxt"))
}

impl Studio {
    /// Save keeps the file. Save As asks for another one, or for a project of
    /// our own if the user picks that.
    pub(super) fn save_pro_tools(&mut self, copy: bool) -> Result<()> {
        let Some(original) = &self.original else {
            return Ok(());
        };
        if !copy && original.replaceable() {
            return self.write_pro_tools(None);
        }
        let open = original.path();
        let mut dialog = FileDialog::new()
            .add_filter("Pro Tools session", &["ptx"])
            .add_filter("Bro Tools session", &["brotools"])
            .set_file_name(name(open));
        if let Some(folder) = open.parent().filter(|p| !p.as_os_str().is_empty()) {
            dialog = dialog.set_directory(folder);
        }
        match dialog.save_file() {
            Some(path) => self.save_pro_tools_as(path),
            None => Ok(()),
        }
    }
    fn save_pro_tools_as(&mut self, mut path: PathBuf) -> Result<()> {
        if path.extension().is_none() {
            path.set_extension("ptx");
        }
        if is_pro_tools(&path) {
            return self.write_pro_tools(Some(path));
        }
        // The user asked for a project of our own, which stands alone.
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut next = doc.rebase(&self.path, &path)?;
        next.tracks.iter_mut().for_each(|t| t.origin = None);
        self.save_native(next, path)?;
        self.original = None;
        self.origins.clear();
        self.saved = self.doc.clone();
        self.recovery.clean();
        Ok(())
    }
    /// Writes the edits, or asks first if some of them cannot be written.
    fn write_pro_tools(&mut self, to: Option<PathBuf>) -> Result<()> {
        let original = self.original.as_ref().ok_or("no Pro Tools file is open")?;
        // Choosing the open file again is a plain save.
        let same = |p: &PathBuf| {
            let there = p.canonicalize().ok();
            there.is_some() && there == original.path().canonicalize().ok()
        };
        let to = to.filter(|p| !same(p));
        self.write_strips(to, Numbers::Ask, None)
    }
    /// The same when it is settled whether this is another file. An answer is for
    /// that one, whatever is found under its name by then.
    fn write_strips(
        &mut self,
        to: Option<PathBuf>,
        numbers: Numbers,
        seconds: Option<Shown>,
    ) -> Result<()> {
        let doc = self.doc.clone().ok_or("open a session")?;
        let original = self.original.as_ref().ok_or("no Pro Tools file is open")?;
        let mut out = match numbers {
            Numbers::Repair => original.rewrite_repaired(&doc)?,
            Numbers::Ask | Numbers::Keep => original.rewrite(&doc)?,
        };
        // An answer is for what was shown, and the session can have changed since.
        if let Some((_, repair)) = seconds.as_ref().filter(|s| s.0 == out.seconds.open) {
            out.answer_seconds(*repair)?;
        }
        let mut lines = out.missing.clone();
        let to = match to {
            Some(path) => {
                let copies = original.plan_copies(&path, &out)?;
                lines.extend(copies.absent.iter().cloned());
                Some(Target { path, copies })
            }
            None => None,
        };
        let asked = Unwritten {
            doc,
            out,
            to,
            numbers,
            seconds,
            lines,
        };
        let numbers = self.asks_numbers(&asked);
        let seconds = !asked.out.seconds.open.is_empty();
        if asked.lines.is_empty() && asked.wrong().is_empty() && !numbers && !seconds {
            return self.finish_pro_tools(asked);
        }
        if self.scripts.quiet {
            return Err(asked.says().into());
        }
        let file = name(asked.to.as_ref().map_or(original.path(), |t| &t.path));
        let reasons = asked.out.missing.len() - asked.out.edits;
        self.status = match asked.lines.len() - reasons {
            _ if numbers => format!("Not saved yet · Track numbers in {file} look wrong"),
            _ if seconds => format!("Not saved yet · Controls in {file} have two different values"),
            0 if asked.out.strips == Strips::Wrong => {
                format!("Not saved yet · Track numbers in {file} are wrong")
            }
            0 if asked.out.stale.markers || asked.out.stale.paths => {
                format!("Not saved yet · {file} has entries for tracks it does not have")
            }
            0 if !asked.out.returning.is_empty() => {
                format!("Not saved yet · {file} has controllers that this session does not have")
            }
            0 => format!("Not saved yet · Volumes in {file} have two different values"),
            1 => format!("Not saved yet · 1 thing cannot go into {file}"),
            n => format!("Not saved yet · {n} things cannot go into {file}"),
        };
        self.unwritten = Some(asked);
        Ok(())
    }
    /// Whether the question is what to do with track numbers that look wrong. It
    /// comes ahead of the lost edits, which depend on the answer.
    fn asks_numbers(&self, asked: &Unwritten) -> bool {
        let kept = self.original.as_ref().is_some_and(Original::numbers_kept);
        let wrong = matches!(asked.out.strips, Strips::Repairable { .. });
        wrong && asked.numbers == Numbers::Ask && !kept
    }
    /// Repairs them or not, and saves. None does neither.
    fn answer_numbers(&mut self, repair: Option<bool>) -> Result<()> {
        let Some(asked) = self.unwritten.take() else {
            return Ok(());
        };
        let Some(repair) = repair else {
            self.status = "Nothing was saved".into();
            return Ok(());
        };
        self.commit_pending_mix();
        let numbers = match repair {
            true => Numbers::Repair,
            false => Numbers::Keep,
        };
        self.write_strips(asked.to.map(|t| t.path), numbers, None)
    }
    /// Whether the question is what to do with old second values. It comes after the
    /// one about track numbers, and ahead of the lost edits.
    fn asks_seconds(&self, asked: &Unwritten) -> bool {
        !self.asks_numbers(asked) && !asked.out.seconds.open.is_empty()
    }
    /// Repairs them or not, and saves. None does neither.
    fn answer_seconds(&mut self, repair: Option<bool>) -> Result<()> {
        let Some(asked) = self.unwritten.take() else {
            return Ok(());
        };
        let Some(repair) = repair else {
            self.status = "Nothing was saved".into();
            return Ok(());
        };
        self.commit_pending_mix();
        let shown = (asked.out.seconds.open, repair);
        self.write_strips(asked.to.map(|t| t.path), asked.numbers, Some(shown))
    }
    fn seconds_window(&mut self, ctx: &egui::Context, file: &str, names: &[String]) {
        let mut answer = None;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            answer = Some(None);
        }
        egui::Modal::new("second values".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(420., 720.));
            ui.heading("Some controls have two different values");
            let [what, repair] = seconds_text(file);
            ui.label(what);
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.45)
                .show_rows(ui, 18., names.len(), |ui, rows| {
                    for name in &names[rows] {
                        ui.add(egui::Label::new(name).truncate());
                    }
                });
            ui.label(repair);
            ui.separator();
            answer = answer.or(repair_buttons(ui));
        });
        if let Some(Err(e)) = answer.map(|a| self.answer_seconds(a)) {
            self.status = format!("Error · {e}");
        }
    }
    fn numbers_window(&mut self, ctx: &egui::Context, file: &str, tracks: bool, stale: Stale) {
        let mut answer = None;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            answer = Some(None);
        }
        egui::Modal::new("strip numbers".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(420., 720.));
            ui.heading("Track numbers look wrong");
            for text in numbers_text(file, tracks, stale) {
                ui.label(text);
            }
            ui.separator();
            answer = answer.or(repair_buttons(ui));
        });
        if let Some(Err(e)) = answer.map(|a| self.answer_numbers(a)) {
            self.status = format!("Error · {e}");
        }
    }
    fn finish_pro_tools(&mut self, asked: Unwritten) -> Result<()> {
        let Unwritten {
            doc,
            out,
            to,
            numbers,
            ..
        } = asked;
        let original = self.original.as_mut().ok_or("no Pro Tools file is open")?;
        let lost = out.edits;
        let places = out.numbers.clone();
        let mut said = match lost {
            0 => "Saved".to_owned(),
            1 => "Saved without 1 edit, which is still open here".to_owned(),
            n => format!("Saved without {n} edits, which are still open here"),
        };
        said += &match out.strips {
            Strips::Fine => String::new(),
            Strips::Repaired => " · Track numbers in the mixer strips were repaired".into(),
            Strips::Repairable { .. } => {
                " · Track numbers in the mixer strips were not repaired".into()
            }
            Strips::Wrong => String::new(),
        };
        if !out.seconds.repaired.is_empty() {
            said += " · Second values of controls were repaired";
        }
        if !out.seconds.left.is_empty() {
            said += " · Second values of controls were not repaired";
        }
        for wrong in wrong(&out) {
            said += &format!(" · {wrong}");
        }
        let (mut doc, mut reopened) = match to {
            None => {
                let reopened = out.reopened.clone();
                let backup = original.replace_keeping(out, self.pool.backups)?;
                if let Some(backup) = backup {
                    said += &format!(" · Previous version in {}", backup.display());
                }
                (doc, reopened)
            }
            Some(Target { path, copies }) => {
                let moved = original.save_as(&path, out, &copies, &doc)?;
                said += &format!(" · {}", path.display());
                if !copies.absent.is_empty() {
                    said += &format!(" · {} recordings not copied", copies.absent.len());
                }
                // Undo steps name the recordings of the old folder.
                let known = self.history.media(&doc).all(|(m, is)| moved.keeps(m, is));
                if moved.session != doc || !known {
                    said += " · Undo history reset for new media paths";
                    self.history = History::default();
                }
                if moved.left_folder() {
                    self.clipboard = None;
                }
                self.path = moved.original.project().to_owned();
                self.original = Some(moved.original);
                (moved.session, moved.reopened)
            }
        };
        // Only now, because nothing was decided about a save that did not happen.
        if let (Some(original), Numbers::Keep) = (&mut self.original, numbers) {
            original.keep_numbers();
        }
        // New tracks are known by a number from now on. That is no edit.
        for (at, origin) in places {
            doc.tracks[at].origin = Some(origin);
            let mark = doc.tracks[at].props.mark.id();
            self.origins.extend(mark.map(|m| (m, origin)));
        }
        keep_marks(&mut reopened, &doc);
        // Read back from the file, but still the same tracks. Those of the last
        // save are the ones in the file, even if they are deleted here.
        keep_marks(&mut reopened, self.saved.as_ref().unwrap_or(&doc));
        reopened.mark_tracks();
        self.saved = Some(if lost == 0 { doc.clone() } else { reopened });
        doc.mark_clips();
        self.doc = Some(doc);
        self.edits += 1;
        if lost == 0 {
            self.recovery.clean();
        } else {
            // The edits exist nowhere else.
            self.recovery.changed();
        }
        self.status = said;
        Ok(())
    }
    /// Opens the file again, dropping every edit since the last save. False if
    /// another program wrote it since, which makes all of its tracks new.
    pub(super) fn reopen_pro_tools(&mut self) -> Result<bool> {
        let original = self.original.as_ref().ok_or("no Pro Tools file is open")?;
        let choices = Choices {
            audio: original.audio().map(Path::to_owned),
            main_only: false,
        };
        let mut opened = brotools_session_import::open(original.path(), &choices)?;
        let read = opened.original.as_ref();
        let known = read.is_some_and(|read| read.same_version(original));
        if let (Some(saved), Some(read), true) = (&self.saved, read, known) {
            let mut saved = saved.clone();
            read.adopt(&mut saved, original)?;
            keep_marks(&mut opened.session, &saved);
        }
        opened.session.mark_tracks();
        self.editing.replaces = true;
        self.take_up(opened.session, opened.project, MediaPool::default())?;
        self.original = opened.original;
        // It counts its tracks anew.
        self.origins.clear();
        self.left_out = opened.left_out;
        Ok(known)
    }
    /// Tracks of a step from before a save are still the ones that it wrote.
    pub(super) fn know_origins(&mut self) {
        let tracks = self.doc.iter_mut().flat_map(|d| &mut d.tracks);
        for track in tracks.filter(|t| t.origin.is_none()) {
            let mark = track.props.mark.id();
            track.origin = mark.and_then(|m| self.origins.get(&m).copied());
        }
    }

    pub(super) fn unwritten_window(&mut self, ctx: &egui::Context) {
        let Some(asked) = &self.unwritten else { return };
        let (lines, wrong, rows) = (&asked.lines, asked.wrong(), asked.rows());
        let open = self.original.as_ref().map(|o| o.path());
        let file = asked
            .to
            .as_ref()
            .map(|t| &*t.path)
            .or(open)
            .map(name)
            .unwrap_or_default();
        if self.asks_numbers(asked) {
            let tracks = asked.out.strips == Strips::Repairable { tracks: true };
            return self.numbers_window(ctx, &file, tracks, asked.out.stale);
        }
        if self.asks_seconds(asked) {
            let open = asked.out.seconds.open.iter();
            let names = open.map(|s| s.name.clone()).collect::<Vec<_>>();
            return self.seconds_window(ctx, &file, &names);
        }
        let numbers = asked.out.strips == Strips::Wrong;
        let stale = asked.out.stale.markers || asked.out.stale.paths;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let (mut save, mut native) = (false, false);
        egui::Modal::new("unwritten".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(420., 720.));
            let missing = !lines.is_empty();
            ui.heading(match missing {
                true => "Not everything can be saved",
                false if numbers => "The file has wrong track numbers",
                false if stale => "The file has entries for tracks it does not have",
                false if !asked.out.returning.is_empty() => {
                    "The file has controllers that this session does not have"
                }
                false => "Some volumes have two different values",
            });
            for wrong in &wrong {
                ui.label(format!("{wrong}."));
            }
            ui.label(match missing {
                true => format!("These edits will be missing from {file}. Nothing is saved yet."),
                false => format!("Your edits can go into {file}. Nothing is saved yet."),
            });
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.45)
                .show_rows(ui, 18., rows.len(), |ui, seen| {
                    for line in &rows[seen] {
                        ui.add(egui::Label::new(line).truncate());
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                cancel |= ui.button("Cancel").clicked();
                let label = match missing {
                    true => "Save without these",
                    false => "Save anyway",
                };
                save = ui.button(label).clicked();
                native = ui.button("Save as a Bro Tools session…").clicked();
                if ui.button("Copy list").clicked() {
                    let all = wrong.iter().chain(&rows).map(|l| &**l);
                    ctx.copy_text(all.collect::<Vec<_>>().join("\n"));
                }
            });
        });
        if native {
            self.unwritten = None;
            let mut dialog = FileDialog::new().add_filter("Bro Tools session", &["brotools"]);
            if let Some(name) = self.path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
            if let Some(mut path) = dialog.save_file() {
                path.set_extension("brotools");
                if let Err(e) = self.save_pro_tools_as(path) {
                    self.status = format!("Error · {e}");
                }
            }
        } else if save {
            if let Err(e) = self.save_without() {
                self.status = format!("Error · {e}");
            }
        } else if cancel {
            self.unwritten = None;
            self.status = "Nothing was saved".into();
        }
    }
    /// The user saw what gets lost. A control surface can have changed the
    /// session since, and then the question is asked again.
    fn save_without(&mut self) -> Result<()> {
        let Some(asked) = self.unwritten.take() else {
            return Ok(());
        };
        self.commit_pending_mix();
        if self.doc.as_ref() != Some(&asked.doc) {
            // What was decided about track numbers and old values stays decided.
            return self.write_strips(asked.to.map(|t| t.path), asked.numbers, asked.seconds);
        }
        self.finish_pro_tools(asked)
    }
}

#[cfg(test)]
#[path = "../../../session-import/src/ptx/tests/check/index.rs"]
mod block_index;
/// The importer has a reading of its own for tests, apart from its code.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../session-import/src/ptx/tests/check/source.rs"]
mod source;

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn block(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0x5a, 1, 0];
        out.extend((body.len() as u32 + 2).to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(body);
        out
    }
    fn text(s: &str) -> Vec<u8> {
        [&(s.len() as u32).to_le_bytes()[..], s.as_bytes()].concat()
    }
    /// A generated document with one clip on one track.
    pub(in crate::desktop) fn document() -> Vec<u8> {
        document_with(None)
    }
    fn document_with(more: Option<Vec<u8>>) -> Vec<u8> {
        let one = 1u32.to_le_bytes();
        let names = [&one[..], &[2, 0, 0, 0, 0], &text("Tone.wav"), &[0; 4]].concat();
        let mut info = 48_000u32.to_le_bytes().to_vec();
        info.extend([1, 16]);
        info.extend(1000u64.to_le_bytes());
        info.extend([0; 17]);
        let record = block(0x1003, &block(0x1001, &info));
        let media = [&one[..], &block(0x103a, &names), &record].concat();
        let mut span = text("tone");
        span.extend([0, 0x80, 0x80, 0, 0]);
        span.extend([100u64, 500].map(u64::to_le_bytes).concat());
        let clip = [&block(0x2628, &span)[..], &[0; 48]].concat();
        let mut place = vec![0; 7];
        place.extend(2000u64.to_le_bytes());
        place.extend([0; 20]);
        let event = [&block(0x104f, &place)[..], &[0, 1, 1]].concat();
        let list = [&text("Tone")[..], &one, &block(0x1050, &event)].concat();
        let track = [&text("Tone")[..], &[0], &one, &[0; 14]].concat();
        let mut format = vec![3, 24];
        format.extend(48_000u32.to_le_bytes());
        format.extend([0; 20]);
        let row = |kind, body: &[u8]| [&one[..], &block(kind, body)].concat();
        let mut tables = vec![
            block(0x1028, &format),
            block(0x1004, &media),
            block(0x262a, &row(0x2629, &clip)),
            block(0x1054, &row(0x1052, &list)),
            block(0x1015, &row(0x1014, &track)),
        ];
        tables.extend(more);
        let mut raw = b"\x030010111100101011\0\x05\0".to_vec();
        // The first block says where the last one starts, and that one where the
        // others do.
        let mut index = (tables.len() as u32).to_le_bytes().to_vec();
        let mut start = raw.len() as u32 + 11;
        for table in &tables {
            index.extend([&one[..], &table[7..9], &[255; 4], &[0; 5], &one].concat());
            index.extend([1, 4, 0, 1, 0]);
            index.extend(start.to_le_bytes());
            index.extend([0; 6]);
            start += table.len() as u32;
        }
        raw.extend([0x5a, 1, 0, 4, 0, 0, 0]);
        raw.extend(start.to_le_bytes());
        raw.extend(tables.concat());
        raw.extend(block(2, &index));
        assert!(raw.len() < 4096, "one page needs no mask");
        raw
    }
    struct Song {
        dir: tempfile::TempDir,
        path: PathBuf,
        raw: Vec<u8>,
        studio: Studio,
    }
    fn song() -> Result<Song> {
        song_of(document())
    }
    fn song_of(raw: Vec<u8>) -> Result<Song> {
        let dir = tempfile::tempdir()?;
        let home = dir.path().join("Song");
        std::fs::create_dir_all(home.join("Audio Files"))?;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(home.join("Audio Files/Tone.wav"), spec)?;
        for n in 0..1000i16 {
            wav.write_sample(n)?;
        }
        wav.finalize()?;
        let path = home.join("Song.ptx");
        std::fs::write(&path, &raw)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path.clone()))?;
        Ok(Song {
            dir,
            path,
            raw,
            studio,
        })
    }
    fn at(studio: &Studio) -> u64 {
        studio.doc.as_ref().unwrap().tracks[0].clips[0].start
    }
    /// The clip position a fresh window finds in a file. Its block
    /// index has to be right as well.
    fn stored(path: &Path) -> Result<u64> {
        if path.extension().is_some_and(|e| e == "ptx") {
            let raw = std::fs::read(path)?;
            block_index::follow(&source::Source::new(&raw).d)?;
        }
        let mut other = Studio::default();
        other.run(Action::Open(path.to_owned()))?;
        Ok(at(&other))
    }
    /// An edit the format has no words for.
    fn lose(studio: &mut Studio) -> Result<()> {
        let before = studio.doc.clone().unwrap();
        let mut next = before.clone();
        next.tracks[0].clips[0].props.name = Some("Verse".into());
        studio.refresh(next, studio.path.clone(), studio.pool.clone())?;
        studio.history.record(before);
        Ok(())
    }
    fn title(studio: &mut Studio) -> String {
        let ctx = egui::Context::default();
        let out = ctx.run(Default::default(), |ctx| studio.window_title(ctx));
        let commands = out.viewport_output.into_values().flat_map(|v| v.commands);
        let mut titles = commands.filter_map(|c| match c {
            egui::ViewportCommand::Title(t) => Some(t),
            _ => None,
        });
        titles.next().unwrap()
    }

    #[test]
    fn a_pro_tools_session_is_saved_into_its_own_file() -> Result<()> {
        let Song {
            dir,
            path,
            raw,
            mut studio,
        } = song()?;
        assert!(!studio.dirty() && !studio.revertible());
        assert_eq!(title(&mut studio), "Edit: Song - Bro Tools");
        studio.run(Action::Move(0, 0, 3000))?;
        assert_eq!(title(&mut studio), "Edit: Song * - Bro Tools");
        studio.run(Action::Save(false))?;
        assert!(!studio.dirty() && studio.status.contains("Previous version in"));
        assert_eq!(stored(&path)?, 3000);
        // No project of ours appears, and the previous file is kept.
        let home = path.parent().unwrap();
        let mut kept = 0;
        for file in std::fs::read_dir(home)? {
            let file = file?.path();
            assert!(file.extension().is_none_or(|e| e != "brotools"));
            if name(&file).starts_with("brotools-backup-") {
                assert!(std::fs::read(file)? == raw);
                kept += 1;
            }
        }
        assert_eq!(kept, 1);

        // Undo reaches behind the save, and saving that brings the file back.
        studio.run(Action::Undo(false))?;
        assert!(studio.dirty() && studio.revertible() && at(&studio) == 2000);
        studio.run(Action::Save(false))?;
        assert!(std::fs::read(&path)? == raw && !studio.dirty());
        studio.run(Action::Undo(true))?;
        assert_eq!(at(&studio), 3000);
        studio.revert()?;
        assert!(at(&studio) == 2000 && !studio.dirty() && studio.original.is_some());
        drop(dir);
        Ok(())
    }

    #[test]
    fn a_deleted_clip_does_not_hold_up_a_save() -> Result<()> {
        let Song {
            dir,
            path,
            mut studio,
            ..
        } = song()?;
        let before = studio.doc.clone().unwrap();
        let clips = before.tracks[0].clips.len();
        for _ in 0..clips {
            studio.selection = Some((0, 0));
            studio.run(Action::Delete)?;
        }
        let kept = studio.doc.as_ref().unwrap().loose.clone();
        assert!(!kept.is_empty());
        // The file lists the clip already.
        studio.run(Action::Save(false))?;
        assert!(
            studio.unwritten.is_none() && !studio.dirty(),
            "{}",
            studio.status
        );
        assert_eq!(studio.doc.as_ref().unwrap().loose, kept);
        // A name that it does not know there is told before anything is lost.
        let row = kept[0].row();
        studio.rename_listed(vec![(row, "Elsewhere".into())])?;
        let saved = std::fs::read(&path)?;
        studio.run(Action::Save(false))?;
        let asked = studio.unwritten.as_ref().ok_or("no question")?;
        assert_eq!(asked.rows(), ["Clips without a track"]);
        assert!(std::fs::read(&path)? == saved);
        studio.unwritten = None;
        // Placed again, it is written like any other.
        let clip = studio.doc.as_ref().unwrap().loose[0].clone();
        studio.run(Action::Undo(false))?;
        let held = studio.grip(vec![clip])?;
        studio.put_listed(&held, Some(0), 4_000)?;
        assert_eq!(at(&studio), 4_000);
        drop(dir);
        Ok(())
    }

    #[test]
    fn a_reverted_file_has_the_tracks_that_were_saved() -> Result<()> {
        let Song {
            dir: _dir,
            path,
            raw,
            mut studio,
        } = song()?;
        let mark = |s: &Studio| s.doc.as_ref().unwrap().tracks[0].props.mark.id();
        let first = mark(&studio);
        assert!(first.is_some());
        studio.answer(0, tracks::Ask::Solo(solo::Press::Toggle));
        studio.run(Action::Move(0, 0, 3000))?;
        studio.revert()?;
        assert!(at(&studio) == 2000 && mark(&studio) == first && studio.solo.has(0));

        // A save that leaves something out knows the track as well.
        lose(&mut studio)?;
        studio.run(Action::Save(false))?;
        studio.save_without()?;
        studio.revert()?;
        let clips = &studio.doc.as_ref().unwrap().tracks[0].clips;
        assert!(clips[0].props.name.as_deref() != Some("Verse"));
        assert!(!studio.dirty() && mark(&studio) == first && studio.solo.has(0));

        // Another program wrote the file, so its tracks are others.
        studio.run(Action::Move(0, 0, 3000))?;
        studio.run(Action::Save(false))?;
        std::fs::write(&path, &raw)?;
        studio.board.hidden = Some(Default::default());
        studio.revert()?;
        assert!(at(&studio) == 2000 && mark(&studio).is_some());
        assert!(mark(&studio) != first && !studio.solo.any());
        assert!(studio.board.hidden.is_none());
        Ok(())
    }

    #[test]
    fn refused_deletions_and_made_up_tracks_keep_their_identity() -> Result<()> {
        // A steady 90 beats per minute, for which opening makes up a track.
        let mut beat = b"TMS\x01\0".to_vec();
        beat.extend([0; 14]);
        beat.extend(1_000_000_000_000u64.to_le_bytes());
        beat.extend([0; 2]);
        beat.extend(90f64.to_le_bytes());
        beat.extend([0; 8]);
        let raw = document_with(Some(block(0x2028, &beat)));
        let Song {
            dir: _dir,
            path: _,
            raw: _,
            mut studio,
        } = song_of(raw)?;
        let marks = |s: &Studio| {
            let tracks = s.doc.as_ref().unwrap().tracks.iter();
            tracks
                .map(|t| (t.name.clone(), t.props.mark.id().unwrap()))
                .collect::<Vec<_>>()
        };
        let first = marks(&studio);
        assert_eq!([&*first[0].0, &*first[1].0], ["Tone", "Tempo"]);
        assert_eq!(studio.doc.as_ref().unwrap().tracks[1].origin, None);
        studio.answer(1, tracks::Ask::Solo(solo::Press::Toggle));
        studio.run(Action::Move(0, 0, 3000))?;
        studio.revert()?;
        assert!(marks(&studio) == first && studio.solo.has(1));

        // The file keeps the deleted track, and so does what was saved.
        studio.rework("", |d, _, _| {
            d.delete_tracks(&[0].into(), false)?;
            Ok(Default::default())
        })?;
        studio.run(Action::Save(false))?;
        let asked = studio.unwritten.as_ref().unwrap();
        assert_eq!(asked.out.missing, ["Tone: removed track", STAY[1]]);
        studio.save_without()?;
        studio.run(Action::Undo(false))?;
        assert_eq!(marks(&studio), first);
        studio.answer(0, tracks::Ask::Solo(solo::Press::Toggle));
        studio.run(Action::Move(0, 0, 3000))?;
        studio.revert()?;
        assert!(marks(&studio) == first && at(&studio) == 2000);
        assert!(studio.solo.has(0) && studio.solo.has(1));
        Ok(())
    }

    #[test]
    fn made_up_buses_are_known_by_what_they_play_into() {
        // The buses that opening makes for auxiliaries which take one channel.
        let opened = |names: [&str; 2]| {
            let mut doc = Session {
                grouping: Default::default(),
                timecode: Default::default(),
                pan_depth: Default::default(),
                bit_depth: Default::default(),
                song: None,
                split_stereo: false,
                bar_offset: 0,
                container: Default::default(),
                outputs: vec![],
                loose: vec![],
                video: None,
                version: 1,
                locations: vec![],
                minimum_frames: None,
                sample_rate: 48_000,
                tracks: vec![],
            };
            let mut add = |name: String, origin, to: Option<String>| {
                let mut track = brotools_engine::Track::auxiliary(name);
                (track.origin, track.routing.output) = (origin, to);
                doc.tracks.push(track);
            };
            for (n, name) in (1..).zip(names) {
                add(name.into(), Some(n), None);
                let right = format!("{name} right in");
                add(format!("{right} right only"), None, Some(right.clone()));
                add(right, None, Some(name.into()));
                add(format!("{name} left in"), None, Some(name.into()));
            }
            add("Output left only".into(), None, None);
            doc
        };
        let marks = |d: &Session| {
            let all = d.tracks.iter().map(|t| t.props.mark.id());
            all.collect::<Vec<_>>()
        };
        let mut known = opened(["A", "B"]);
        known.mark_tracks();
        for names in [["A", "B"], ["B", "A"], ["C", "A"]] {
            let mut read = opened(names);
            keep_marks(&mut read, &known);
            assert_eq!(marks(&read), marks(&known), "{names:?}");
        }
        // Key inputs all end in one silent bus, whatever they are called.
        let mut keyed = opened(["A", "B"]);
        for name in [
            "No output",
            "Kick key",
            "No outputKick key",
            "No output Kick key",
        ] {
            let mut bus = keyed.tracks[8].clone();
            bus.name = name.into();
            bus.routing.output = (name != "No output").then(|| "No output".into());
            keyed.tracks.push(bus);
        }
        let mut read = keyed.clone();
        keyed.mark_tracks();
        keep_marks(&mut read, &keyed);
        assert_eq!(marks(&read), marks(&keyed));
        // Whatever plays into another track is another bus.
        let mut read = opened(["A", "B"]);
        read.tracks[0].origin = Some(9);
        keep_marks(&mut read, &known);
        assert_eq!(marks(&read)[..4], [None; 4]);
        assert_eq!(marks(&read)[4..], marks(&known)[4..]);
        // Two that look the same are not told apart.
        let mut read = opened(["A", "B"]);
        read.tracks.push(read.tracks[8].clone());
        keep_marks(&mut read, &known);
        assert_eq!(marks(&read)[8..], [None; 2]);
    }

    #[test]
    fn nothing_is_replaced_before_the_losses_are_accepted() -> Result<()> {
        let Song {
            dir: _dir,
            path,
            raw,
            mut studio,
        } = song()?;
        studio.run(Action::Move(0, 0, 3000))?;
        studio.run(Action::Save(false))?;
        let first = std::fs::read(&path)?;
        lose(&mut studio)?;
        studio.run(Action::Save(false))?;
        let asked = studio.unwritten.as_ref().unwrap();
        assert_eq!(asked.out.missing, ["Tone: clips"]);
        assert!(std::fs::read(&path)? == first && studio.dirty());
        // The window names the edit and Escape leaves everything as it was.
        let ctx = egui::Context::default();
        let input = |events| egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input(vec![]), |ctx| studio.unwritten_window(ctx));
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let _ = ctx.run(input(vec![escape]), |ctx| studio.unwritten_window(ctx));
        assert!(studio.unwritten.is_none() && std::fs::read(&path)? == first);

        // Edits made while the question was open bring up a new one.
        studio.run(Action::Save(false))?;
        studio.doc.as_mut().unwrap().tracks[0].name = "Other".into();
        studio.save_without()?;
        let asked = studio.unwritten.as_ref().unwrap();
        assert_eq!(asked.out.missing, ["Other: name", "Other: clips"]);
        assert!(std::fs::read(&path)? == first);
        studio.save_without()?;
        // What was saved before stays in the file.
        assert!(std::fs::read(&path)? == first && stored(&path)? == 3000);
        assert!(first != raw);
        // What is missing stays open and marked.
        assert!(studio.dirty() && studio.status.contains("without 2 edits"));
        assert_eq!(studio.doc.as_ref().unwrap().tracks[0].name, "Other");
        Ok(())
    }

    #[test]
    fn a_playlist_aside_is_not_taken_for_a_bus_of_its_name() {
        use brotools_engine::Track;
        let mut known = blank();
        known.tracks = vec![Track::auxiliary("Band".into()); 2];
        known.tracks[1].routing.auxiliary = false;
        known.tracks[1].props.aside = true;
        known.mark_tracks();
        let mut read = blank();
        read.tracks = vec![Track::auxiliary("Band".into())];
        keep_marks(&mut read, &known);
        let marks = [&read, &known].map(|d| d.tracks[0].props.mark.id());
        assert!(marks[0].is_some() && marks[0] == marks[1]);
    }

    #[test]
    fn playlists_that_are_not_showing_are_named_and_stay_open() -> Result<()> {
        let Song {
            dir,
            path,
            raw,
            mut studio,
        } = song()?;
        let copy = playlists::Act::Fresh {
            copy: true,
            every: false,
        };
        studio.track_do_on(0, board::Do::Playlist(copy));
        // The file has the name of the track in no strip, so that stays as well.
        studio.doc.as_mut().unwrap().tracks[0].name = "Tone".into();
        studio.doc.as_mut().unwrap().tracks[1].name = "First".into();
        studio.run(Action::Move(0, 0, 3000))?;
        studio.run(Action::Save(false))?;
        let asked = studio.unwritten.as_ref().unwrap();
        assert_eq!(asked.out.missing, ["Tone: alternate playlist First"]);
        assert!(std::fs::read(&path)? == raw);
        studio.save_without()?;
        assert!(stored(&path)? == 3000 && studio.dirty());
        assert!(studio.status.contains("without 1 edit"));
        let lists = |s: &Studio| s.doc.as_ref().unwrap().playlists(0);
        assert_eq!(lists(&studio).len(), 2);
        // Another folder has the recordings of both, and they are named again.
        let away = dir.path().join("Away");
        std::fs::create_dir(&away)?;
        studio.write_pro_tools(Some(away.join("Copy.ptx")))?;
        assert!(studio.unwritten.is_some());
        studio.save_without()?;
        assert_eq!(lists(&studio).len(), 2);
        let doc = studio.doc.clone().unwrap();
        for lane in lists(&studio) {
            let media = &doc.tracks[lane.lane].clips[0].media;
            assert!(away.join(media).is_file(), "{media:?}");
        }
        // The other one can be shown and saved in its place.
        let lane = lists(&studio)[0].lane;
        studio.track_do_on(0, board::Do::Playlist(playlists::Act::Show(lane)));
        assert_eq!(at(&studio), 2000);
        // A Bro Tools session holds all of them.
        let own = away.join("Own.brotools");
        studio.save_pro_tools_as(own.clone())?;
        assert_eq!(Session::load(&own)?.playlists(0).len(), 2);
        Ok(())
    }

    /// Sessions of the importer's tests. In the first, tracks moved without the
    /// numbers in their strips. The second also has a playlist of a deleted track.
    const OLD: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/old-numbers.dat");
    const LOST: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/lost-numbers.dat");
    /// The last track went, an audio track, so only a playlist has an old number.
    const LAST: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/old-playlist.dat");
    const OLD_ORDER: Strips = Strips::Repairable { tracks: true };
    fn numbered(raw: &[u8]) -> Result<Song> {
        let dir = tempfile::tempdir()?;
        let home = dir.path().join("Song");
        std::fs::create_dir_all(home.join("Audio Files"))?;
        for (name, channels, frames) in [("Mono", 1, 96_000), ("Wide", 2, 48_000)] {
            let spec = hound::WavSpec {
                channels,
                sample_rate: 48_000,
                bits_per_sample: 24,
                sample_format: hound::SampleFormat::Int,
            };
            let path = home.join(format!("Audio Files/{name}.wav"));
            let mut wav = hound::WavWriter::create(path, spec)?;
            for _ in 0..frames * u32::from(channels) {
                wav.write_sample(0)?;
            }
            wav.finalize()?;
        }
        let path = home.join("Song.ptx");
        std::fs::write(&path, raw)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path.clone()))?;
        Ok(Song {
            dir,
            path,
            raw: raw.to_vec(),
            studio,
        })
    }
    /// What a fresh window finds: the first name and the numbers in the strips.
    fn found(path: &Path) -> Result<(String, Strips)> {
        let mut other = Studio::default();
        other.run(Action::Open(path.to_owned()))?;
        let doc = other.doc.as_ref().unwrap();
        let strips = other.original.as_ref().unwrap().rewrite(doc)?.strips;
        Ok((doc.tracks[0].name.clone(), strips))
    }
    fn rename(studio: &mut Studio, name: &str) {
        studio.doc.as_mut().unwrap().tracks[0].name = name.into();
    }
    /// Every text that the question draws.
    fn shown(studio: &mut Studio) -> Vec<String> {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(all) => all.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        // The size of a window is known in its second frame.
        let ctx = egui::Context::default();
        let mut run = || ctx.run(Default::default(), |ctx| studio.unwritten_window(ctx));
        run();
        let mut out = vec![];
        run().shapes.iter().for_each(|s| texts(&s.shape, &mut out));
        out
    }
    /// What a save says that cannot move tracks.
    const STAY: [&str; 2] = [
        "Track order",
        "Tracks cannot be moved or removed yet in a Pro Tools file",
    ];
    fn asked(studio: &Studio) -> bool {
        let asked = studio.unwritten.as_ref();
        asked.is_some_and(|asked| studio.asks_numbers(asked))
    }

    #[test]
    fn old_track_numbers_are_repaired_if_the_user_says_so() -> Result<()> {
        let mut song = numbered(OLD)?;
        let studio = &mut song.studio;
        studio.run(Action::Save(false))?;
        assert!(asked(studio) && std::fs::read(&song.path)? == song.raw);
        // Enter chooses nothing.
        let ctx = egui::Context::default();
        for pressed in [false, true, false, true] {
            let enter = egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            };
            let input = egui::RawInput {
                events: vec![enter],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| studio.unwritten_window(ctx));
        }
        assert!(asked(studio) && std::fs::read(&song.path)? == song.raw);
        studio.answer_numbers(Some(true))?;
        assert!(studio.unwritten.is_none() && !studio.dirty());
        assert!(studio.status.contains("strips were repaired"));
        assert_eq!(found(&song.path)?.1, Strips::Fine);
        // Nothing is asked or told again.
        rename(studio, "New");
        studio.run(Action::Save(false))?;
        assert!(studio.unwritten.is_none() && !studio.status.contains("numbers"));
        assert_eq!(found(&song.path)?, ("New".into(), Strips::Fine));
        // Tracks can still not move or go, and only that is not saved.
        let saved = std::fs::read(&song.path)?;
        studio.doc.as_mut().unwrap().tracks.rotate_left(1);
        studio.run(Action::Save(false))?;
        assert!(!asked(studio));
        assert!(studio.status.contains("1 thing cannot go"));
        assert_eq!(studio.unwritten.as_ref().unwrap().lines, STAY);
        studio.save_without()?;
        assert!(studio.status.starts_with("Saved without 1 edit,"));
        assert!(std::fs::read(&song.path)? == saved);
        studio.revert()?;
        let last = studio.doc.as_mut().unwrap().tracks.pop().unwrap().name;
        studio.run(Action::Save(false))?;
        let lines = &studio.unwritten.as_ref().unwrap().lines;
        assert!(
            lines.contains(&format!("{last}: removed track")),
            "{lines:?}"
        );
        assert_eq!(lines.last().unwrap(), STAY[1]);
        studio.save_without()?;
        assert!(std::fs::read(&song.path)? == saved);
        Ok(())
    }

    #[test]
    fn old_track_numbers_stay_if_the_user_says_so() -> Result<()> {
        let mut song = numbered(OLD)?;
        let studio = &mut song.studio;
        studio.run(Action::Save(false))?;
        studio.answer_numbers(Some(false))?;
        assert!(studio.unwritten.is_none() && std::fs::read(&song.path)? == song.raw);
        assert!(studio.status.contains("strips were not repaired"));
        // Other edits are saved, and the question does not come again.
        rename(studio, "New");
        studio.run(Action::Save(false))?;
        assert!(studio.unwritten.is_none() && !studio.dirty());
        assert!(studio.status.contains("strips were not repaired"));
        assert_eq!(found(&song.path)?, ("New".into(), OLD_ORDER));
        let copy = song.path.with_file_name("Copy.ptx");
        studio.save_pro_tools_as(copy.clone())?;
        assert!(studio.unwritten.is_none());
        assert_eq!(found(&copy)?.1, OLD_ORDER);
        // Tracks cannot move.
        studio.doc.as_mut().unwrap().tracks.rotate_left(1);
        studio.run(Action::Save(false))?;
        assert!(!asked(studio));
        let lines = &studio.unwritten.as_ref().unwrap().lines;
        assert_eq!(*lines, STAY);
        studio.unwritten = None;
        // Opened again, it is asked again.
        studio.revert()?;
        studio.run(Action::Save(false))?;
        assert!(asked(studio));
        Ok(())
    }

    #[test]
    fn nothing_is_saved_without_an_answer_about_track_numbers() -> Result<()> {
        let mut song = numbered(OLD)?;
        let studio = &mut song.studio;
        rename(studio, "New");
        for _ in 0..2 {
            studio.run(Action::Save(false))?;
            assert!(asked(studio));
            studio.answer_numbers(None)?;
            assert!(studio.unwritten.is_none() && studio.dirty());
            assert_eq!(studio.status, "Nothing was saved");
            assert!(std::fs::read(&song.path)? == song.raw);
        }
        // The answer goes for the file that was chosen.
        let copy = song.path.with_file_name("Copy.ptx");
        studio.save_pro_tools_as(copy.clone())?;
        assert!(asked(studio) && !copy.exists());
        studio.answer_numbers(Some(true))?;
        assert_eq!(found(&copy)?, ("New".into(), Strips::Fine));
        assert!(std::fs::read(&song.path)? == song.raw);
        Ok(())
    }

    #[test]
    fn a_repair_stays_chosen_while_lost_edits_are_asked_about() -> Result<()> {
        let mut song = numbered(OLD)?;
        let studio = &mut song.studio;
        let tracks = &mut studio.doc.as_mut().unwrap().tracks;
        let first = tracks.iter().position(|t| !t.clips.is_empty()).unwrap();
        tracks.swap(0, first);
        lose(studio)?;
        studio.run(Action::Save(false))?;
        assert!(asked(studio));
        studio.answer_numbers(Some(true))?;
        assert!(!asked(studio) && !studio.unwritten.as_ref().unwrap().lines.is_empty());
        assert!(std::fs::read(&song.path)? == song.raw);
        // An edit from a surface makes the save start again.
        rename(studio, "New");
        studio.save_without()?;
        assert!(!asked(studio) && studio.unwritten.is_some());
        studio.save_without()?;
        assert_eq!(found(&song.path)?.1, Strips::Fine);
        // The file keeps the order of its tracks.
        let mut other = Studio::default();
        other.run(Action::Open(song.path.clone()))?;
        let tracks = &other.doc.as_ref().unwrap().tracks;
        assert!(tracks[0].name != "New" && tracks.iter().any(|t| t.name == "New"));
        Ok(())
    }

    #[test]
    fn an_answer_for_a_copy_never_reaches_the_open_file() -> Result<()> {
        for link in [false, true] {
            for repair in [false, true] {
                let mut song = numbered(OLD)?;
                let studio = &mut song.studio;
                let copy = song.path.with_file_name("Copy.ptx");
                studio.save_pro_tools_as(copy.clone())?;
                assert!(asked(studio));
                // Something gets that name while the question is open.
                match link {
                    #[cfg(unix)]
                    true => std::os::unix::fs::symlink(&song.path, &copy)?,
                    _ => std::fs::write(&copy, "other")?,
                }
                assert!(studio.answer_numbers(Some(repair)).is_err());
                assert!(std::fs::read(&song.path)? == song.raw);
                assert!(link || std::fs::read(&copy)? == b"other");
                // The answer went with the save that failed.
                studio.run(Action::Save(false))?;
                assert!(asked(studio));
            }
        }
        Ok(())
    }

    #[test]
    fn a_canceled_save_forgets_the_answer_about_track_numbers() -> Result<()> {
        let mut song = numbered(OLD)?;
        let studio = &mut song.studio;
        studio.doc.as_mut().unwrap().tracks.rotate_left(1);
        let copy = song.path.with_file_name("Copy.ptx");
        for to in [None, Some(copy.clone())] {
            studio.write_pro_tools(to)?;
            studio.answer_numbers(Some(false))?;
            assert!(!asked(studio));
            assert_eq!(studio.unwritten.take().unwrap().lines, STAY);
        }
        studio.run(Action::Save(false))?;
        assert!(asked(studio) && !copy.exists());
        // The move cannot be saved with the repair either.
        studio.answer_numbers(Some(true))?;
        assert_eq!(studio.unwritten.as_ref().unwrap().lines, STAY);
        studio.save_without()?;
        assert_eq!(found(&song.path)?.1, Strips::Fine);
        Ok(())
    }

    #[test]
    fn the_question_says_if_only_playlists_have_old_numbers() -> Result<()> {
        for (raw, tracks) in [(OLD, true), (LAST, false)] {
            let mut song = numbered(raw)?;
            let studio = &mut song.studio;
            studio.run(Action::Save(false))?;
            assert!(asked(studio));
            let strips = studio.unwritten.as_ref().unwrap().out.strips;
            assert_eq!(strips, Strips::Repairable { tracks });
            let shown = shown(studio);
            let stale = studio.unwritten.as_ref().unwrap().out.stale;
            let all = numbers_text("Song.ptx", tracks, stale);
            let (what, repair) = (&all[0], &all[1]);
            assert_eq!(what.contains("right track numbers"), !tracks);
            assert_eq!(repair.contains("only these playlist numbers"), !tracks);
            assert!(what.contains("Song.ptx"));
            assert!(all.iter().all(|text| shown.contains(text)));
            for label in ["Cancel", "Repair and save", "Save without repairing"] {
                assert!(shown.iter().any(|s| s == label), "{label}");
            }
            studio.answer_numbers(Some(true))?;
            assert_eq!(found(&song.path)?.1, Strips::Fine);
        }
        Ok(())
    }

    #[test]
    fn track_numbers_that_cannot_be_told_are_named_on_every_save() -> Result<()> {
        let mut song = numbered(LOST)?;
        let studio = &mut song.studio;
        for name in ["One", "Two"] {
            rename(studio, name);
            let before = std::fs::read(&song.path)?;
            studio.run(Action::Save(false))?;
            assert!(studio.unwritten.is_some() && !asked(studio));
            assert!(std::fs::read(&song.path)? == before);
            assert!(studio.status.contains("numbers in Song.ptx are wrong"));
            let ctx = egui::Context::default();
            let _ = ctx.run(Default::default(), |ctx| studio.unwritten_window(ctx));
            studio.save_without()?;
            assert!(!studio.dirty() && studio.status.contains(WRONG));
            assert_eq!(found(&song.path)?, (name.into(), Strips::Wrong));
        }
        Ok(())
    }

    /// Markers and paths with entries of deleted tracks. In the second session the
    /// numbers in the strips are old too, and only the markers have such entries.
    const LEFT: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/old-markers.dat");
    const ROWS: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/old-rows.dat");

    #[test]
    fn entries_of_deleted_tracks_are_named_on_every_save() -> Result<()> {
        let mut song = numbered(LEFT)?;
        let studio = &mut song.studio;
        for name in ["One", "Two"] {
            rename(studio, name);
            let before = std::fs::read(&song.path)?;
            studio.run(Action::Save(false))?;
            assert!(studio.unwritten.is_some() && !asked(studio));
            assert!(std::fs::read(&song.path)? == before);
            assert!(
                studio
                    .status
                    .contains("has entries for tracks it does not have")
            );
            let shown = shown(studio);
            // Whether a track was deleted is not known.
            let heading = "The file has entries for tracks it does not have";
            assert!(shown.iter().any(|s| s == heading), "{shown:?}");
            for text in [MARKERS, PATHS] {
                assert!(shown.contains(&format!("{text}.")), "{shown:?}");
            }
            studio.save_without()?;
            assert!(!studio.dirty());
            assert!(studio.status.contains(MARKERS) && studio.status.contains(PATHS));
            assert_eq!(found(&song.path)?.0, name);
        }
        Ok(())
    }
    #[test]
    fn the_question_about_numbers_says_what_stays_wrong_in_markers() -> Result<()> {
        for (raw, markers) in [(OLD, false), (ROWS, true)] {
            let mut song = numbered(raw)?;
            let studio = &mut song.studio;
            studio.run(Action::Save(false))?;
            assert!(asked(studio));
            let shown = shown(studio).join("\n");
            assert_eq!(shown.contains("they stay wrong"), markers);
            assert_eq!(shown.contains("That cannot be checked"), !markers);
            studio.answer_numbers(Some(true))?;
            // The repair leaves them, and the save says so once more.
            assert_eq!(studio.unwritten.is_some(), markers);
            if markers {
                studio.save_without()?;
                assert!(studio.status.contains(MARKERS));
            }
            assert_eq!(found(&song.path)?.1, Strips::Fine);
        }
        let none = Stale::default();
        assert_eq!(numbers_text("Song.ptx", true, none).len(), 2);
        Ok(())
    }

    #[test]
    fn a_rounded_level_stays_saved_after_a_partial_save() -> Result<()> {
        let mut song = song()?;
        let studio = &mut song.studio;
        studio.run(Action::Move(0, 0, 3000))?;
        studio.run(Action::Save(false))?;
        let clean = studio.doc.clone();
        lose(studio)?;
        studio.run(Action::Save(false))?;
        studio.save_without()?;
        assert!(studio.dirty());
        // Without the edit that had no place, the session is the saved one.
        studio.run(Action::Undo(false))?;
        assert!(studio.doc == clean && !studio.dirty());
        Ok(())
    }

    #[test]
    fn a_surface_waits_for_the_answer_too() -> Result<()> {
        use brotools_surface::{Button, Event};
        let mut song = song()?;
        let studio = &mut song.studio;
        studio.run(Action::Move(0, 0, 3000))?;
        lose(studio)?;
        let before = studio.doc.clone();
        let press = |button| (0, Event::Button { button, down: true });
        let all = [Button::Save, Button::Undo, Button::Record];
        studio.heed_all(all.map(press).into(), true);
        assert!(studio.unwritten.is_some() && studio.doc == before);
        assert!(studio.recording.is_none() && studio.dialog.is_none());
        Ok(())
    }

    #[test]
    fn closing_asks_about_unsaved_edits_and_open_questions() -> Result<()> {
        let mut song = song()?;
        let studio = &mut song.studio;
        let ctx = egui::Context::default();
        let close = |studio: &mut Studio| {
            let mut input = egui::RawInput::default();
            let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            root.events.push(egui::ViewportEvent::Close);
            let out = ctx.run(input, |ctx| studio.closing(ctx));
            let stays = out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::CancelClose);
            stays && std::mem::take(&mut studio.confirm_close)
        };
        assert!(!close(studio));
        studio.run(Action::Move(0, 0, 3000))?;
        assert!(close(studio));
        studio.run(Action::Save(false))?;
        assert!(!close(studio) && !studio.taken());
        lose(studio)?;
        studio.run(Action::Save(false))?;
        assert!(studio.taken() && close(studio));
        // What the file does not have is still unsaved.
        studio.save_without()?;
        assert!(!studio.taken() && close(studio));
        Ok(())
    }

    #[test]
    fn a_recovered_session_keeps_the_exact_saved_level() -> Result<()> {
        let mut song = song()?;
        let studio = &mut song.studio;
        studio.run(Action::Move(0, 0, 3000))?;
        studio.run(Action::Save(false))?;
        lose(studio)?;
        let autosave = studio.autosave_into(&song.dir.path().join("Recovery"))?;
        let mut other = Studio::default();
        other.run(Action::Open(autosave))?;
        other.run(Action::Save(false))?;
        other.save_without()?;
        assert!(other.dirty());
        other.doc.as_mut().unwrap().tracks[0].clips[0].props.name = None;
        assert!(!other.dirty());
        Ok(())
    }

    #[test]
    fn media_only_an_undo_step_knows_resets_the_history_elsewhere() -> Result<()> {
        let mut song = song()?;
        let studio = &mut song.studio;
        let audio = song.path.with_file_name("Audio Files");
        std::fs::copy(audio.join("Tone.wav"), audio.join("Extra.wav"))?;
        let before = studio.doc.clone().unwrap();
        let mut next = before.clone();
        next.tracks[0].clips[0].media = "Audio Files/Extra.wav".into();
        next.tracks[0].clips[0].sha256 = None;
        studio.refresh(next, studio.path.clone(), studio.pool.clone())?;
        studio.history.record(before);
        studio.run(Action::Undo(false))?;
        let away = song.dir.path().join("Away");
        std::fs::create_dir(&away)?;
        studio.save_pro_tools_as(away.join("Song.ptx"))?;
        // Extra.wav is not part of the document and was not copied.
        assert!(!away.join("Audio Files/Extra.wav").exists());
        assert!(studio.status.contains("Undo history reset"));
        assert!(
            studio.clipboard.is_none()
                && studio
                    .history
                    .steps(&studio.doc.clone().unwrap())
                    .is_empty()
        );
        Ok(())
    }

    #[test]
    fn edits_that_change_sizes_leave_a_right_index() -> Result<()> {
        let Song {
            dir,
            path,
            raw,
            mut studio,
        } = song()?;
        for place in [9000, 20_000] {
            studio.rework("", |d, _, _| {
                let clips = &mut d.tracks[0].clips;
                let mut next = clips[0].clone();
                next.start = place;
                clips.push(next);
                Ok(Default::default())
            })?;
        }
        studio.run(Action::Save(false))?;
        assert!(studio.unwritten.is_none() && !studio.dirty());
        assert!(std::fs::read(&path)?.len() > raw.len());
        assert_eq!(stored(&path)?, 2000);
        let away = dir.path().join("Away");
        std::fs::create_dir(&away)?;
        for next in [path.with_file_name("Mix 2.ptx"), away.join("Song.ptx")] {
            studio.save_pro_tools_as(next.clone())?;
            assert_eq!(stored(&next)?, 2000);
        }
        Ok(())
    }

    #[test]
    fn save_as_stays_a_pro_tools_file_unless_another_kind_is_chosen() -> Result<()> {
        let Song {
            dir,
            path,
            raw,
            mut studio,
        } = song()?;
        studio.run(Action::Move(0, 0, 3000))?;
        studio.save_pro_tools_as(path.with_file_name("Mix 2"))?;
        let next = path.with_file_name("Mix 2.ptx");
        assert_eq!(stored(&next)?, 3000);
        assert!(std::fs::read(&path)? == raw && !studio.dirty());
        assert_eq!(title(&mut studio), "Edit: Mix 2 - Bro Tools");
        studio.run(Action::Undo(false))?;
        assert_eq!(at(&studio), 2000);
        studio.run(Action::Undo(true))?;
        assert!(studio.save_pro_tools_as(path.clone()).is_err());

        let away = dir.path().join("Away");
        std::fs::create_dir(&away)?;
        studio.save_pro_tools_as(away.join("Song.ptx"))?;
        assert!(away.join("Audio Files/Tone.wav").is_file());
        // The recordings lie the same way there, so undo still works.
        studio.run(Action::Undo(false))?;
        assert_eq!(at(&studio), 2000);
        studio.run(Action::Move(0, 0, 4000))?;
        studio.run(Action::Save(false))?;
        assert_eq!(stored(&away.join("Song.ptx"))?, 4000);
        assert_eq!(stored(&next)?, 3000);

        // Asked for, the session becomes one of ours and stays that way.
        let own = away.join("Song.brotools");
        studio.save_pro_tools_as(own.clone())?;
        assert!(studio.original.is_none() && !studio.dirty());
        let before = std::fs::read(away.join("Song.ptx"))?;
        studio.run(Action::Move(0, 0, 5000))?;
        studio.run(Action::Save(false))?;
        assert_eq!(stored(&own)?, 5000);
        assert!(std::fs::read(away.join("Song.ptx"))? == before);
        Ok(())
    }

    #[test]
    fn a_wait_for_a_note_ends_when_save_as_goes_elsewhere() -> Result<()> {
        let Song {
            dir,
            path,
            mut studio,
            ..
        } = song()?;
        studio.doc.as_mut().unwrap().tracks[0].input = Some(brotools_engine::Input {
            first: 0,
            stereo: false,
        });
        studio.saved = studio.doc.clone();
        studio.arm(0, arm::Press::Record(arm::Reach::One));
        studio.inputs.pretend("Keys");
        let away = dir.path().join("Away");
        std::fs::create_dir(&away)?;
        for (next, stays) in [
            (None, true),
            (Some(path.clone()), true),
            (Some(path.with_file_name("Mix 2.ptx")), false),
            (Some(away.join("Song.ptx")), false),
            (Some(away.join("Song.brotools")), false),
        ] {
            studio.begin_wait(true)?;
            let told = format!("{next:?}");
            super::super::picker::FOLDER.set(Some(next));
            studio.run(Action::Save(true))?;
            studio.part_played(vec![]);
            // The file cannot hold the input, so the save asks first.
            if studio.unwritten.is_some() {
                assert!(studio.waiting(), "{told}");
                studio.save_without()?;
                studio.part_played(vec![]);
            }
            assert_eq!(studio.waiting(), stays, "{told}");
            studio.give_up_wait();
        }
        Ok(())
    }

    #[test]
    fn a_recovered_session_still_belongs_to_its_file() -> Result<()> {
        let Song {
            dir,
            path,
            raw,
            mut studio,
        } = song()?;
        studio.run(Action::Move(0, 0, 3000))?;
        studio.run(Action::Save(false))?;
        studio.run(Action::Move(0, 0, 4000))?;
        let autosave = studio.autosave_into(&dir.path().join("Recovery"))?;

        let mut other = Studio::default();
        other.run(Action::Open(autosave.clone()))?;
        assert!(other.dirty() && at(&other) == 4000);
        assert_eq!(title(&mut other), "Edit: Song * - Bro Tools");
        assert!(other.status.contains("Song.ptx"));
        assert_eq!(other.doc, studio.doc);
        other.run(Action::Save(false))?;
        assert!(!other.dirty() && stored(&path)? == 4000);

        // Recovered once more, the file is not the one the autosave knew.
        let mut late = Studio::default();
        late.run(Action::Open(autosave.clone()))?;
        assert!(late.status.contains("asks for a new file"));
        assert!(late.original.as_ref().is_some_and(|o| !o.replaceable()));
        late.save_pro_tools_as(path.with_file_name("Late.ptx"))?;
        assert_eq!(stored(&path.with_file_name("Late.ptx"))?, 4000);
        late.run(Action::Save(false))?;

        // The first window does not know that version, so it must not win.
        studio.run(Action::Move(0, 0, 5000))?;
        assert!(studio.run(Action::Save(false)).is_err());
        assert!(stored(&path)? == 4000 && studio.dirty());

        // Without its document an autosave still opens.
        std::fs::write(autosave.with_extension("ptx"), &raw[1..])?;
        let mut plain = Studio::default();
        plain.run(Action::Open(autosave))?;
        assert!(plain.original.is_none() && plain.dirty() && at(&plain) == 4000);
        assert_eq!(title(&mut plain), "Edit: Untitled - Bro Tools");
        Ok(())
    }

    /// Sessions of the importer's tests whose controls have old second values. In the
    /// second one, the volume belongs to a strip below a VCA master.
    const SECONDS: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/old-seconds.dat");
    const SHARED: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/old-share.dat");
    const NAMES: [&str; 6] = [
        "Mono: volume",
        "Mono: mute",
        "Wide: left pan",
        "Wide: right pan",
        "Hall: volume",
        "Keys: mute",
    ];
    fn asked_seconds(studio: &Studio) -> bool {
        let asked = studio.unwritten.as_ref();
        asked.is_some_and(|asked| studio.asks_seconds(asked))
    }
    /// How many a fresh window asks about, and how many cannot be told.
    fn old_values(path: &Path) -> Result<[usize; 2]> {
        let mut other = Studio::default();
        other.run(Action::Open(path.to_owned()))?;
        let doc = other.doc.as_ref().unwrap();
        let seconds = other.original.as_ref().unwrap().rewrite(doc)?.seconds;
        Ok([seconds.open.len(), seconds.stuck.len()])
    }

    #[test]
    fn old_values_of_controls_are_repaired_if_the_user_says_so() -> Result<()> {
        let mut song = numbered(SECONDS)?;
        let studio = &mut song.studio;
        for _ in 0..2 {
            studio.run(Action::Save(false))?;
            assert!(asked_seconds(studio) && studio.status.starts_with("Not saved yet"));
            // The window names them all.
            let shown = shown(studio);
            for text in NAMES.iter().copied().chain(["Cancel", "Repair and save"]) {
                assert!(shown.iter().any(|s| s == text), "{text}: {shown:?}");
            }
            for text in seconds_text("Song.ptx") {
                assert!(shown.contains(&text));
            }
            studio.answer_seconds(None)?;
            assert_eq!(studio.status, "Nothing was saved");
            assert!(std::fs::read(&song.path)? == song.raw);
        }
        studio.run(Action::Save(false))?;
        studio.answer_seconds(Some(true))?;
        assert!(studio.unwritten.is_none() && !studio.dirty());
        assert!(studio.status.contains("controls were repaired"));
        assert_eq!(old_values(&song.path)?, [0, 0]);
        // Told once, and not undone by the next save.
        rename(studio, "New");
        studio.run(Action::Save(false))?;
        assert!(studio.unwritten.is_none() && !studio.status.contains("Second values"));
        assert_eq!(old_values(&song.path)?, [0, 0]);
        Ok(())
    }

    #[test]
    fn enter_and_escape_do_not_repair_old_values() -> Result<()> {
        let mut song = numbered(SECONDS)?;
        let studio = &mut song.studio;
        studio.run(Action::Save(false))?;
        let ctx = egui::Context::default();
        let press = |studio: &mut Studio, key| {
            for pressed in [true, false] {
                let event = egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                };
                let input = egui::RawInput {
                    events: vec![event],
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| studio.unwritten_window(ctx));
            }
        };
        press(studio, egui::Key::Enter);
        press(studio, egui::Key::Enter);
        assert!(asked_seconds(studio));
        press(studio, egui::Key::Escape);
        assert!(studio.unwritten.is_none() && studio.status == "Nothing was saved");
        assert!(std::fs::read(&song.path)? == song.raw);
        Ok(())
    }

    #[test]
    fn enter_repairs_nothing_when_a_button_has_the_focus() -> Result<()> {
        for raw in [SECONDS, OLD] {
            for (tabs, key, open) in [
                (1, egui::Key::Enter, false),
                (2, egui::Key::Enter, true),
                (3, egui::Key::Enter, true),
                // The focus is really there.
                (2, egui::Key::Space, false),
                (3, egui::Key::Space, false),
            ] {
                let mut song = numbered(raw)?;
                let studio = &mut song.studio;
                studio.run(Action::Save(false))?;
                assert!(asked(studio) || asked_seconds(studio));
                let ctx = egui::Context::default();
                let keys = std::iter::repeat_n(egui::Key::Tab, tabs).chain([key]);
                let _ = ctx.run(Default::default(), |ctx| studio.unwritten_window(ctx));
                for (key, pressed) in keys.flat_map(|k| [(k, true), (k, false)]) {
                    let event = egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Default::default(),
                    };
                    let input = egui::RawInput {
                        events: vec![event],
                        ..Default::default()
                    };
                    let _ = ctx.run(input, |ctx| studio.unwritten_window(ctx));
                }
                assert_eq!(studio.unwritten.is_some(), open, "{tabs} {key:?}");
                let canceled = studio.status == "Nothing was saved";
                assert_eq!(canceled, tabs == 1);
                if key == egui::Key::Enter {
                    assert!(std::fs::read(&song.path)? == song.raw);
                } else {
                    assert!(studio.status.contains("repaired"), "{}", studio.status);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn many_long_names_leave_the_buttons_in_the_smallest_window() -> Result<()> {
        let mut song = numbered(SHARED)?;
        let studio = &mut song.studio;
        studio.run(Action::Save(false))?;
        let names = |second: &Second| -> Vec<Second> {
            let long = |n| {
                let mut second = second.clone();
                second.name = format!("{} {n}: volume", "Long ".repeat(800));
                second
            };
            (0..60).map(long).collect()
        };
        let screen = egui::Rect::from_min_size(Default::default(), egui::vec2(960., 540.));
        for stuck in [false, true] {
            let asked = studio.unwritten.as_mut().unwrap();
            if stuck {
                let all = names(&asked.out.seconds.stuck[0]);
                asked.out.seconds.stuck = all;
                asked.out.seconds.open.clear();
                // The other warning that can be there takes the most room.
                asked.out.strips = Strips::Wrong;
                asked.lines = vec!["Mono: fader".into()];
            } else {
                asked.out.seconds.open = names(&asked.out.seconds.open[0]);
            }
            let ctx = egui::Context::default();
            let mut shapes = vec![];
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                shapes = ctx.run(input, |ctx| studio.unwritten_window(ctx)).shapes;
            }
            let seen = |label: &str| {
                shapes.iter().any(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        let place = t.galley.rect.translate(t.pos.to_vec2());
                        s.clip_rect.intersect(screen).contains_rect(place)
                    }
                    _ => false,
                })
            };
            let buttons = match stuck {
                true => ["Cancel", "Save without these", "Copy list"],
                false => ["Cancel", "Repair and save", "Save without repairing"],
            };
            for label in buttons {
                assert!(seen(label), "{label}");
            }
        }
        let asked = studio.unwritten.as_ref().unwrap();
        assert_eq!(asked.rows().len(), 61);
        assert!(asked.wrong()[1].starts_with("60 volumes have"));
        Ok(())
    }

    #[test]
    fn old_values_stay_if_the_user_says_so() -> Result<()> {
        let mut song = numbered(SECONDS)?;
        let studio = &mut song.studio;
        rename(studio, "New");
        studio.run(Action::Save(false))?;
        studio.answer_seconds(Some(false))?;
        assert!(studio.unwritten.is_none() && !studio.dirty());
        assert!(studio.status.contains("controls were not repaired"));
        assert_eq!(old_values(&song.path)?, [6, 0]);
        rename(studio, "Newer");
        studio.run(Action::Save(false))?;
        assert!(studio.unwritten.is_none() && !studio.dirty());
        // Opened again, it is asked again.
        studio.revert()?;
        studio.run(Action::Save(false))?;
        assert!(asked_seconds(studio));
        Ok(())
    }

    #[test]
    fn an_answer_about_old_values_counts_once_the_save_is_done() -> Result<()> {
        for repair in [false, true] {
            let mut song = numbered(SECONDS)?;
            let studio = &mut song.studio;
            // An edit that cannot be saved asks another question after this one.
            studio.doc.as_mut().unwrap().tracks.rotate_left(1);
            studio.run(Action::Save(false))?;
            studio.answer_seconds(Some(repair))?;
            assert!(!asked_seconds(studio));
            assert_eq!(studio.unwritten.as_ref().unwrap().lines, STAY);
            assert!(std::fs::read(&song.path)? == song.raw);
            studio.unwritten = None;
            studio.run(Action::Save(false))?;
            assert!(asked_seconds(studio), "the save was cancelled");
            // A session that changed meanwhile keeps the answer.
            studio.answer_seconds(Some(repair))?;
            rename(studio, "New");
            studio.save_without()?;
            assert!(!asked_seconds(studio));
            studio.save_without()?;
            assert_eq!(old_values(&song.path)?, [if repair { 0 } else { 6 }, 0]);
            studio.run(Action::Save(false))?;
            assert!(!asked_seconds(studio));
        }
        Ok(())
    }

    #[test]
    fn an_answer_is_only_for_the_old_values_that_were_shown() -> Result<()> {
        let mut song = numbered(SECONDS)?;
        let studio = &mut song.studio;
        let muted = |studio: &mut Studio| {
            let doc = studio.doc.as_mut().unwrap();
            let mono = doc.tracks.iter_mut().find(|t| t.name == "Mono").unwrap();
            mono.mute ^= true;
        };
        muted(studio);
        studio.run(Action::Save(false))?;
        assert!(asked_seconds(studio));
        muted(studio);
        studio.answer_seconds(Some(true))?;
        // One more is old now, so nothing is saved yet.
        assert!(asked_seconds(studio) && std::fs::read(&song.path)? == song.raw);
        studio.answer_seconds(Some(true))?;
        assert_eq!(old_values(&song.path)?, [0, 0]);
        Ok(())
    }

    #[test]
    fn old_volumes_below_a_vca_master_are_told_on_every_save() -> Result<()> {
        let mut song = numbered(SHARED)?;
        let studio = &mut song.studio;
        studio.run(Action::Save(false))?;
        assert!(asked_seconds(studio));
        studio.answer_seconds(Some(true))?;
        for name in ["Mono", "New"] {
            let told = format!("1 volume has {SHARE}");
            let row = format!("{name}: volume keeps two different values");
            assert!(!asked_seconds(studio));
            assert_eq!(studio.unwritten.as_ref().unwrap().wrong(), [&*told]);
            assert!(studio.status.contains("two different values"));
            let shown = shown(studio);
            assert!(shown.contains(&"Some volumes have two different values".into()));
            assert!(shown.contains(&format!("{told}.")), "{shown:?}");
            assert!(shown.contains(&row), "{shown:?}");
            studio.save_without()?;
            assert!(studio.unwritten.is_none() && studio.status.contains(&told));
            assert_eq!(old_values(&song.path)?, [0, 1]);
            rename(studio, "New");
            studio.run(Action::Save(false))?;
        }
        Ok(())
    }

    /// Old track numbers and an old mute in one file.
    const BOTH: &[u8] = include_bytes!("../../../session-import/src/ptx/tests/old-both.dat");
    #[test]
    fn track_numbers_and_old_values_are_decided_one_after_the_other() -> Result<()> {
        for (numbers, seconds) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut song = numbered(BOTH)?;
            let studio = &mut song.studio;
            studio.run(Action::Save(false))?;
            assert!(asked(studio) && !asked_seconds(studio));
            assert!(shown(studio).contains(&"Track numbers look wrong".into()));
            studio.answer_numbers(Some(numbers))?;
            assert!(!asked(studio) && asked_seconds(studio));
            assert!(shown(studio).contains(&"Some controls have two different values".into()));
            assert!(std::fs::read(&song.path)? == song.raw);
            studio.answer_seconds(Some(seconds))?;
            assert!(studio.unwritten.is_none() && !studio.dirty());
            let strips = if numbers { Strips::Fine } else { OLD_ORDER };
            assert_eq!(found(&song.path)?.1, strips);
            assert_eq!(old_values(&song.path)?, [usize::from(!seconds), 0]);
            // Neither is asked again.
            rename(studio, "New");
            studio.run(Action::Save(false))?;
            assert!(studio.unwritten.is_none() && !studio.dirty());
        }
        Ok(())
    }
}
