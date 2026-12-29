//! Dialogs of the File and Track menus: New, Revert to Saved, New Tracks and
//! Scroll To Track.
use super::*;
use brotools_engine::midi::MidiTrack;
use brotools_engine::{Folder, Pan, Track, Vca};
use egui::Key;
use std::collections::BTreeSet;

pub(super) enum Dialog {
    Session(Fresh),
    Revert,
    Tracks(Vec<Row>),
    Scroll { typed: String, at: usize },
}
pub(super) struct Fresh {
    name: String,
    folder: PathBuf,
    rate: u32,
    error: String,
}
const RATES: [(u32, &str); 6] = [
    (44_100, "44.1 kHz"),
    (48_000, "48 kHz"),
    (88_200, "88.2 kHz"),
    (96_000, "96 kHz"),
    (176_400, "176.4 kHz"),
    (192_000, "192 kHz"),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    Audio,
    Aux,
    Instrument,
    Vca,
    Routing,
    Folder,
}
impl Kind {
    const ALL: [(Self, &str, &str); 6] = [
        (Self::Audio, "Audio Track", "Audio"),
        (Self::Aux, "Aux Input", "Aux"),
        (Self::Instrument, "Instrument Track", "Inst"),
        (Self::Vca, "VCA Master", "VCA"),
        (Self::Routing, "Routing Folder", "Folder"),
        (Self::Folder, "Basic Folder", "Folder"),
    ];
    fn words(self) -> (&'static str, &'static str) {
        let (_, long, short) = Self::ALL[self as usize];
        (long, short)
    }
}
/// One line of the New Tracks dialog.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Row {
    count: usize,
    stereo: bool,
    kind: Kind,
    /// The usual name of its kind until something is typed.
    name: Option<String>,
}
impl Default for Row {
    fn default() -> Self {
        Self {
            count: 1,
            stereo: false,
            kind: Kind::Audio,
            name: None,
        }
    }
}
impl Row {
    fn make(&self, name: String, ppq: u16) -> Track {
        let mut track = Track::auxiliary(name);
        track.routing.auxiliary = matches!(self.kind, Kind::Aux | Kind::Routing);
        match self.kind {
            Kind::Vca => track.props.vca = Some(Vca::default()),
            // The number is given when it joins the session.
            Kind::Routing | Kind::Folder => {
                track.props.folder = Some(Folder {
                    id: 0,
                    closed: false,
                });
            }
            _ => {}
        }
        if self.kind == Kind::Instrument {
            track.midi = Some(MidiTrack::empty(ppq, &track.name));
        }
        let sounds = !matches!(self.kind, Kind::Vca | Kind::Folder);
        track.pan = sounds.then_some(Pan {
            left: if self.stereo { -1. } else { 0. },
            right: self.stereo.then_some(1.),
            center: -3.,
        });
        track
    }
}
/// The tracks these rows ask for, named apart from each other and from `doc`.
fn tracks(doc: &Session, rows: &[Row]) -> Vec<Track> {
    let mut used: BTreeSet<_> = doc.tracks.iter().map(|t| t.name.clone()).collect();
    let ppq = doc.tracks.iter().find_map(|t| Some(t.midi.as_ref()?.ppq));
    let mut made = Vec::new();
    for row in rows {
        let typed = row.name.as_deref().map(str::trim);
        let base = typed.unwrap_or(row.kind.words().1);
        // A single track with a name of its own needs no number.
        let mut plain = row.count == 1 && typed.is_some_and(|t| !t.is_empty());
        let mut number = 0;
        for _ in 0..row.count {
            let name = loop {
                let name = if std::mem::take(&mut plain) {
                    base.to_owned()
                } else {
                    number += 1;
                    format!("{base} {number}").trim().to_owned()
                };
                if used.insert(name.clone()) {
                    break name;
                }
            };
            made.push(row.make(name, ppq.unwrap_or(480)));
        }
    }
    made
}

impl Studio {
    pub(super) fn new_session(&mut self) {
        let folder = std::env::home_dir().unwrap_or_default();
        let documents = folder.join("Documents");
        self.dialog = Some(Dialog::Session(Fresh {
            name: "Untitled".into(),
            folder: if documents.is_dir() {
                documents
            } else {
                folder
            },
            rate: 48_000,
            error: String::new(),
        }));
    }
    pub(super) fn new_tracks(&mut self) {
        if self.doc.is_some() {
            self.dialog = Some(Dialog::Tracks(vec![Row::default()]));
        }
    }
    pub(super) fn scroll_to_track(&mut self) {
        if self.doc.is_some() {
            self.dialog = Some(Dialog::Scroll {
                typed: String::new(),
                at: 0,
            });
        }
    }
    /// Saved edits exist and the current ones differ from them.
    pub(super) fn revertible(&self) -> bool {
        self.saved.is_some() && !self.unsaved && self.dirty()
    }
    /// The picked track from one end to the other, or every track.
    pub(super) fn select_all(&mut self) {
        let Some(doc) = &self.doc else { return };
        let Some(last) = doc.tracks.len().checked_sub(1) else {
            return;
        };
        let one = self.selection.map(|s| s.0).or(self.paste_target);
        let (from, to) = one.filter(|&t| t <= last).map_or((0, last), |t| (t, t));
        let mut span = tools::Span::new(from, 0);
        span.extend(to, self.end);
        self.selection = None;
        self.editing.made = None;
        self.span = Some(span);
    }
    fn create(&mut self, fresh: &Fresh) -> Result<()> {
        if self.dirty() {
            return Err("save changes to the open session first".into());
        }
        let name = fresh.name.trim();
        let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
        if name.is_empty() || name.starts_with('.') || name.ends_with('.') || name.contains(odd) {
            return Err("this name cannot be used for a file".into());
        }
        let folder = fresh.folder.join(name);
        if recovery::is_snapshot(&folder.join(format!("{name}.brotools"))) {
            return Err("names that end like this are kept for autosaves".into());
        }
        std::fs::create_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let path = folder.join(format!("{name}.brotools"));
        let doc = Session {
            grouping: Default::default(),
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: fresh.rate,
            tracks: vec![],
        };
        doc.save_new(&path)?;
        self.run(Action::Open(path))?;
        self.status = format!("Created {}", folder.display());
        Ok(())
    }
    fn revert(&mut self) -> Result<()> {
        self.commit_pending_mix();
        let mut doc = Session::load(&self.path)?;
        // The tracks are the saved ones, whatever they are called now.
        let saved = self.saved.clone().filter(|s| *s == doc);
        let known = saved.is_some();
        doc = saved.unwrap_or(doc);
        self.refresh(doc, self.path.clone(), MediaPool::default())?;
        if !known {
            // Another program wrote the file since, so nothing tells.
            let count = self.doc.as_ref().map_or(0, |d| d.tracks.len());
            self.solo.reset();
            self.rack.clear();
            self.board.hidden = None;
            self.surfaces.follow(&[], count);
        }
        self.saved = self.doc.clone();
        self.history = History::default();
        self.clipboard = None;
        self.editing = Default::default();
        self.recovery.clean();
        self.status = "Reverted to the saved session".into();
        Ok(())
    }
    /// New tracks follow the picked one, or come last.
    fn add_tracks(&mut self, rows: &[Row]) -> Result<()> {
        let before = self.doc.clone().ok_or("open a session")?;
        let mut made = tracks(&before, rows);
        let count = made.len();
        let picked = self.selection.map(|s| s.0).or(self.paste_target);
        // Both sides of a linked pair stay together.
        let at = picked
            .filter(|&i| i < before.tracks.len())
            .map(|i| before.linked([i]).last().map_or(i, |&last| last.max(i)))
            .map_or(before.tracks.len(), |i| i + 1);
        let mut next = before.clone();
        if made.iter().any(|t| t.midi.is_some()) {
            for midi in next.tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
                midi.format = 1;
            }
        }
        // Behind the tracks of an open folder, and in the same one.
        let picked = picked.filter(|&i| i < before.tracks.len());
        let within = picked.and_then(|i| before.tracks[i].props.within);
        let last = picked.and_then(|i| before.members(i).last().copied());
        let at = last.map_or(at, |i| at.max(i + 1));
        let used = before.tracks.iter().filter_map(|t| t.props.folder);
        let mut top = used.map(|f| f.id).max().unwrap_or(0);
        for track in &mut made {
            track.props.within = within;
            if let Some(folder) = &mut track.props.folder {
                top = top.checked_add(1).ok_or("folder limit")?;
                folder.id = top;
            }
        }
        next.tracks.splice(at..at, made);
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        self.pick(at);
        self.reveal = Some(at);
        self.status = match count {
            1 => "Created 1 track".into(),
            _ => format!("Created {count} tracks"),
        };
        Ok(())
    }
    pub(super) fn dialog_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut done = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut ok = ctx.input(|i| i.key_pressed(Key::Enter));
        let id = egui::Id::new("dialog").with(std::mem::discriminant(&dialog));
        egui::Modal::new(id).show(ctx, |ui| match &mut dialog {
            Dialog::Session(fresh) => {
                ui.set_width(460.);
                ui.heading("New Session");
                egui::Grid::new("new session")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label("Name:");
                        let edit = egui::TextEdit::singleline(&mut fresh.name);
                        let edit = ui.add(edit.desired_width(340.));
                        if ui.memory(|m| m.focused().is_none()) && !ok {
                            edit.request_focus();
                        }
                        ui.end_row();
                        ui.label("Location:");
                        ui.horizontal(|ui| {
                            let shown = fresh.folder.display().to_string();
                            ui.add_sized([270., 18.], egui::Label::new(shown).truncate());
                            if ui.button("Browse…").clicked()
                                && let Some(folder) =
                                    FileDialog::new().set_directory(&fresh.folder).pick_folder()
                            {
                                fresh.folder = folder;
                            }
                        });
                        ui.end_row();
                        ui.label("Sample Rate:");
                        let shown = RATES.iter().find(|r| r.0 == fresh.rate).map_or("", |r| r.1);
                        egui::ComboBox::from_id_salt("rate")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                for (rate, name) in RATES {
                                    ui.selectable_value(&mut fresh.rate, rate, name);
                                }
                            });
                        ui.end_row();
                    });
                if !fresh.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &fresh.error);
                }
                buttons(ui, "Create", &mut ok, &mut done);
            }
            Dialog::Revert => {
                ui.heading("Revert to Saved");
                ui.label("Discard every change since this session was last saved?");
                buttons(ui, "Revert", &mut ok, &mut done);
            }
            Dialog::Tracks(rows) => {
                rows_editor(ui, rows);
                buttons(ui, "Create", &mut ok, &mut done);
            }
            Dialog::Scroll { typed, at } => {
                ui.set_width(340.);
                ui.label("Type the first letters of a track name:");
                let edit = ui.add(egui::TextEdit::singleline(typed).desired_width(332.));
                if ui.memory(|m| m.focused().is_none()) && !ok {
                    edit.request_focus();
                }
                if edit.changed() {
                    *at = 0;
                }
                let found = self.doc.as_ref().map_or(vec![], |d| matching(d, typed));
                let last = found.len().saturating_sub(1);
                let step = |key| ui.input(|i| i.key_pressed(key));
                let moved = step(Key::ArrowUp) || step(Key::ArrowDown);
                if step(Key::ArrowDown) {
                    *at += 1;
                }
                if step(Key::ArrowUp) {
                    *at = at.saturating_sub(1);
                }
                *at = (*at).min(last);
                let list = egui::ScrollArea::vertical().max_height(180.);
                list.auto_shrink([false, true]).show(ui, |ui| {
                    for (n, (_, name)) in found.iter().enumerate() {
                        let row = ui.selectable_label(n == *at, name);
                        if n == *at && moved {
                            row.scroll_to_me(None);
                        }
                        if row.clicked() {
                            *at = n;
                        }
                        ok |= row.double_clicked();
                    }
                });
                buttons(ui, "OK", &mut ok, &mut done);
            }
        });
        if done {
            self.choose_again();
            return;
        }
        if !ok {
            self.dialog = Some(dialog);
            return;
        }
        let result = match &mut dialog {
            Dialog::Session(fresh) => {
                if let Err(e) = self.create(fresh) {
                    fresh.error = e.to_string();
                    self.dialog = Some(dialog);
                }
                Ok(())
            }
            Dialog::Revert => self.revert(),
            Dialog::Tracks(rows) => self.add_tracks(rows),
            Dialog::Scroll { typed, at } => {
                let found = self.doc.as_ref().map_or(vec![], |d| matching(d, typed));
                if let Some((track, _)) = found.get(*at) {
                    self.pick(*track);
                    self.reveal = Some(*track);
                }
                Ok(())
            }
        };
        if let Err(e) = result {
            self.choose_again();
            self.status = format!("Error · {e}");
        }
        if self.dialog.is_none() {
            self.board.before = None;
        }
    }
}
/// Tracks whose names begin with what was typed, in either case.
fn matching(doc: &Session, typed: &str) -> Vec<(usize, String)> {
    let typed = typed.to_lowercase();
    let all = doc.tracks.iter().enumerate();
    all.filter(|(_, t)| t.name.to_lowercase().starts_with(&typed))
        .map(|(i, t)| (i, t.name.clone()))
        .collect()
}
pub(super) fn buttons(ui: &mut egui::Ui, name: &str, ok: &mut bool, done: &mut bool) {
    ui.separator();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let size = vec2(78., 17.);
        let main = egui::Button::new(name).fill(skin::PICKED).min_size(size);
        *ok |= ui.add(main).clicked();
        *done |= ui.add(egui::Button::new("Cancel").min_size(size)).clicked();
    });
}
fn rows_editor(ui: &mut egui::Ui, rows: &mut Vec<Row>) {
    ui.set_width(740.);
    let (mut remove, mut add, mut swap) = (None, None, None);
    let count = rows.len();
    for (n, row) in rows.iter_mut().enumerate() {
        ui.push_id(n, |ui| {
            ui.horizontal(|ui| {
                ui.label("Create");
                ui.add(egui::DragValue::new(&mut row.count).range(1..=128));
                ui.label("new");
                let shown = if row.stereo { "Stereo" } else { "Mono" };
                let sounds = !matches!(row.kind, Kind::Vca | Kind::Folder);
                ui.add_enabled_ui(sounds, |ui| {
                    egui::ComboBox::from_id_salt("format")
                        .width(80.)
                        .selected_text(if sounds { shown } else { "" })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut row.stereo, false, "Mono");
                            ui.selectable_value(&mut row.stereo, true, "Stereo");
                        });
                });
                egui::ComboBox::from_id_salt("type")
                    .width(120.)
                    .selected_text(row.kind.words().0)
                    .show_ui(ui, |ui| {
                        for (kind, name, _) in Kind::ALL {
                            ui.selectable_value(&mut row.kind, kind, name);
                        }
                        for name in ["Master Fader", "MIDI Track", "Video Track"] {
                            ui.add_enabled(false, egui::Button::selectable(false, name));
                        }
                    });
                ui.label("Name:");
                let mut name = row.name.clone().unwrap_or(row.kind.words().1.into());
                let edit = egui::TextEdit::singleline(&mut name).desired_width(150.);
                if ui.add(edit).changed() {
                    row.name = Some(name);
                }
                let minus = ui.add_enabled(count > 1, egui::Button::new("−"));
                if minus.on_hover_text("Remove row").clicked() {
                    remove = Some(n);
                }
                if ui.button("+").on_hover_text("Add row").clicked() {
                    add = Some(n + 1);
                }
                let up = ui.add_enabled(n > 0, egui::Button::new("⏶"));
                if up.on_hover_text("Move row up").clicked() {
                    swap = Some(n);
                }
            });
        });
    }
    if let Some(n) = remove {
        rows.remove(n);
    }
    if let Some(n) = add {
        rows.insert(n, Row::default());
    }
    if let Some(n) = swap {
        rows.swap(n - 1, n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(dir: &tempfile::TempDir, name: &str) -> Fresh {
        Fresh {
            name: name.into(),
            folder: dir.path().into(),
            rate: 96_000,
            error: String::new(),
        }
    }
    fn names(studio: &Studio) -> Vec<&str> {
        let doc = studio.doc.as_ref().unwrap();
        doc.tracks.iter().map(|t| t.name.as_str()).collect()
    }
    fn press(ctx: &egui::Context, studio: &mut Studio, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| studio.dialog_window(ctx));
    }
    fn key(key: Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]
    }

    #[test]
    fn a_new_session_gets_a_folder_and_never_replaces_one() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut studio = Studio::default();
        studio.create(&fresh(&dir, " Friday Night "))?;
        let path = dir
            .path()
            .join("Friday Night")
            .join("Friday Night.brotools");
        assert_eq!(studio.path, path);
        assert_eq!(Session::load(&path)?.sample_rate, 96_000);
        assert!(!studio.dirty());
        assert!(studio.create(&fresh(&dir, "Friday Night")).is_err());
        for bad in ["", "..", "a/b", "a\\b", "what?", "Friday.autosave"] {
            assert!(studio.create(&fresh(&dir, bad)).is_err(), "{bad}");
        }
        studio.add_tracks(&[Row::default()])?;
        assert!(studio.create(&fresh(&dir, "Other")).is_err());
        assert!(!dir.path().join("Other").exists());
        Ok(())
    }
    #[test]
    fn new_tracks_follow_the_picked_one_with_names_of_their_own() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut studio = Studio::default();
        studio.create(&fresh(&dir, "Tracks"))?;
        let audio = Row {
            count: 2,
            ..Row::default()
        };
        studio.add_tracks(std::slice::from_ref(&audio))?;
        assert_eq!(names(&studio), ["Audio 1", "Audio 2"]);
        studio.pick(0);
        let named = |kind, count, name: &str| Row {
            count,
            stereo: true,
            kind,
            name: Some(name.into()),
        };
        studio.add_tracks(&[
            named(Kind::Aux, 1, "Verb"),
            named(Kind::Instrument, 1, "Verb"),
            named(Kind::Audio, 2, ""),
        ])?;
        let wanted = ["Audio 1", "Verb", "Verb 1", "1", "2", "Audio 2"];
        assert_eq!(names(&studio), wanted);
        let doc = studio.doc.clone().unwrap();
        assert!(doc.tracks[1].routing.auxiliary && doc.tracks[2].midi.is_some());
        assert_eq!(doc.tracks[0].pan.unwrap().right, None);
        assert_eq!(doc.tracks[3].pan.unwrap().right, Some(1.));
        studio.pick(1);
        studio.add_tracks(&[named(Kind::Instrument, 1, "Keys")])?;
        assert_eq!(names(&studio)[..3], ["Audio 1", "Verb", "Keys"]);
        studio.run(Action::Undo(false))?;
        studio.run(Action::Save(false))?;
        assert_eq!(Session::load(&studio.path)?, doc);
        studio.run(Action::Undo(false))?;
        assert_eq!(names(&studio), ["Audio 1", "Audio 2"]);
        assert!(studio.revertible());
        studio.revert()?;
        assert_eq!(studio.doc, Some(doc));
        assert!(!studio.revertible());
        Ok(())
    }
    #[test]
    fn typing_finds_a_track_and_select_all_takes_the_picked_one() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut studio = Studio::default();
        studio.create(&fresh(&dir, "Scroll"))?;
        let row = |name: &str| Row {
            name: Some(name.into()),
            ..Row::default()
        };
        studio.add_tracks(&[row("Kick"), row("Vox Lead"), row("Bass"), row("Vox Double")])?;
        studio.paste_target = None;
        studio.select_all();
        assert_eq!(studio.span.as_ref().unwrap().tracks(), 0..=3);
        studio.scroll_to_track();
        let ctx = egui::Context::default();
        press(&ctx, &mut studio, vec![]);
        press(&ctx, &mut studio, vec![egui::Event::Text("vo".into())]);
        press(&ctx, &mut studio, key(Key::ArrowDown));
        press(&ctx, &mut studio, key(Key::Enter));
        assert!(studio.dialog.is_none());
        assert_eq!((studio.paste_target, studio.reveal), (Some(3), Some(3)));
        studio.select_all();
        assert_eq!(studio.span.as_ref().unwrap().tracks(), 3..=3);
        studio.new_tracks();
        press(&ctx, &mut studio, key(Key::Escape));
        assert!(studio.dialog.is_none());
        assert_eq!(names(&studio).len(), 4);
        Ok(())
    }
}
