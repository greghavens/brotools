//! Dialogs of the File and Track menus: New, Revert to Saved, New Tracks and
//! Scroll To Track.
use super::session_setup::{bits, container};
use super::*;
use brotools_engine::midi::MidiTrack;
use brotools_engine::{Container, Depth, Layout, PanDepth};
use brotools_engine::{Folder, Pan, Timebase, Track, Vca};
use egui::Key;
use std::collections::BTreeSet;

pub(super) enum Dialog {
    Session(Fresh),
    Template(templates::Saving),
    Revert,
    Tracks(Vec<Row>),
    Scroll { typed: String, at: usize },
    Count(count::Count, click::Click),
}
pub(super) struct Fresh {
    name: String,
    folder: PathBuf,
    rate: u32,
    container: Container,
    depth: Depth,
    interleaved: bool,
    /// The template to begin from, while that option is on.
    from: Option<PathBuf>,
    group: String,
    shelf: templates::Shelf,
    /// It was opened over a session with changes, and has to ask what becomes of them.
    asks: bool,
    /// They may go once, for this template and as the session was then.
    discard: Option<(Option<PathBuf>, clip_list::Revision)>,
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
    Master,
    Vca,
    Routing,
    Folder,
}
impl Kind {
    fn timebase(self) -> Timebase {
        match self {
            Self::Instrument => Timebase::Ticks,
            _ => Timebase::Samples,
        }
    }
    const ALL: [(Self, &str, &str); 7] = [
        (Self::Audio, "Audio Track", "Audio"),
        (Self::Aux, "Aux Input", "Aux"),
        (Self::Instrument, "Instrument Track", "Inst"),
        (Self::Master, "Master Fader", "Master"),
        (Self::Vca, "VCA Master", "VCA"),
        (Self::Routing, "Routing Folder", "Folder"),
        (Self::Folder, "Basic Folder", "Folder"),
    ];
    fn words(self) -> (&'static str, &'static str) {
        let (_, long, short) = Self::ALL[self as usize];
        (long, short)
    }
}
/// What scripts call the kinds.
const WORDS: [(&str, Kind); 7] = [
    ("audio", Kind::Audio),
    ("aux", Kind::Aux),
    ("instrument", Kind::Instrument),
    ("master_fader", Kind::Master),
    ("vca", Kind::Vca),
    ("routing_folder", Kind::Routing),
    ("folder", Kind::Folder),
];
pub(super) fn kind_word(track: &Track) -> &'static str {
    use brotools_engine::Kind as Own;
    let kind = match track.kind() {
        Own::Audio => Kind::Audio,
        Own::Auxiliary => Kind::Aux,
        Own::Instrument => Kind::Instrument,
        Own::Master => Kind::Master,
        Own::Vca => Kind::Vca,
        Own::RoutingFolder => Kind::Routing,
        Own::Folder => Kind::Folder,
    };
    WORDS.iter().find(|w| w.1 == kind).map_or("", |w| w.0)
}
/// One line of the New Tracks dialog.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Row {
    count: usize,
    stereo: bool,
    /// More channels than that, for a bus.
    wide: Option<Layout>,
    kind: Kind,
    /// What is usual for its kind until another is chosen.
    timebase: Option<Timebase>,
    /// The usual name of its kind until something is typed.
    name: Option<String>,
}
impl Default for Row {
    fn default() -> Self {
        Self {
            count: 1,
            stereo: false,
            wide: None,
            kind: Kind::Audio,
            timebase: None,
            name: None,
        }
    }
}
impl Row {
    fn make(&self, name: String, ppq: u16, depth: PanDepth) -> Track {
        let mut track = Track::auxiliary(name);
        if self.kind == Kind::Master {
            let mono = !self.stereo && self.wide.is_none();
            track = Track::master_fader(&track.name, mono, self.wide);
            let usual = self.kind.timebase();
            track.props.timebase = self.timebase.filter(|own| *own != usual);
            return track;
        }
        track.routing.auxiliary = matches!(self.kind, Kind::Aux | Kind::Routing);
        track.routing.wide = self.wide.filter(|_| track.routing.auxiliary);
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
        let usual = self.kind.timebase();
        track.props.timebase = self.timebase.filter(|own| *own != usual);
        let sounds = !matches!(self.kind, Kind::Vca | Kind::Folder);
        track.pan = sounds.then_some(Pan {
            left: if self.stereo { -1. } else { 0. },
            right: self.stereo.then_some(1.),
            center: depth.decibels(),
        });
        track
    }
}
/// The tracks these rows ask for, named apart from each other and from `doc`.
fn tracks(doc: &Session, rows: &[Row]) -> Vec<Track> {
    let mut used: BTreeSet<_> = doc.tracks.iter().map(|t| t.name.clone()).collect();
    let ppq = doc.ppq();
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
            made.push(row.make(name, ppq.unwrap_or(480), doc.pan_depth));
        }
    }
    // The first stereo one is for the stereo master, unless that has one.
    let mut free = made.iter_mut().filter_map(|t| {
        let stereo = t.routing.wide.is_none();
        t.routing.master.as_mut().filter(|m| stereo && !m.mono)
    });
    if doc.master_of(&brotools_engine::MasterPath::Main).is_none()
        && let Some(master) = free.next()
    {
        master.path = brotools_engine::MasterPath::Main;
    }
    made
}

/// Audio tracks with these names or, where one is taken, with a number after it.
/// The names go with whether the track is stereo.
pub(super) fn audio_tracks(doc: &Session, named: &[(String, bool)]) -> Vec<Track> {
    let row = |(name, stereo): &(String, bool)| Row {
        stereo: *stereo,
        name: Some(name.clone()),
        ..Row::default()
    };
    tracks(doc, &named.iter().map(row).collect::<Vec<_>>())
}

impl Studio {
    pub(super) fn new_session(&mut self) {
        let folder = std::env::home_dir().unwrap_or_default();
        let documents = folder.join("Documents");
        let shelf = templates::shelf(self.rack.shelf.root());
        self.dialog = Some(Dialog::Session(Fresh {
            name: "Untitled".into(),
            folder: if documents.is_dir() {
                documents
            } else {
                folder
            },
            rate: 48_000,
            container: Container::Wav,
            depth: Depth::Int24,
            interleaved: true,
            from: None,
            group: shelf.keys().next().cloned().unwrap_or_default(),
            shelf,
            asks: false,
            discard: None,
            error: String::new(),
        }));
    }
    /// Opening a template begins a session from it.
    pub(super) fn new_from(&mut self, template: PathBuf) {
        self.new_session();
        if let Some(Dialog::Session(fresh)) = &mut self.dialog {
            let of = |(_, at): &(String, PathBuf)| *at == template;
            let known = fresh.shelf.iter().find(|(_, all)| all.iter().any(of));
            if let Some(group) = known.map(|(group, _)| group.clone()) {
                fresh.group = group;
            } else {
                let name = template.file_stem().unwrap_or_default();
                let one = (name.to_string_lossy().into_owned(), template.clone());
                fresh.group = "Opened".into();
                fresh.shelf.entry("Opened".into()).or_default().push(one);
            }
            fresh.from = Some(template);
            fresh.asks = self.workspace.discard;
        }
        if self.workspace.discard {
            self.allow_template();
        }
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
        if self.lost_lane() {
            self.status =
                "Error · the automation lane in use is gone. Click in a track or a lane first."
                    .into();
            return;
        }
        let lane = self.chosen_lane();
        let one = self.selection.map(|s| s.0).or(self.paste_target);
        let one = lane.map(|l| l.0).or(one);
        let (from, to) = one.filter(|&t| t <= last).map_or((0, last), |t| (t, t));
        // In a lane it is all of its points, and those of its group.
        let end = lane.map_or(self.end, |(i, _, what)| self.points_end(doc, i, what));
        let mut span = tools::Span::new(from, 0);
        span.extend(to, end);
        self.picked();
        self.selection = None;
        self.editing.made = None;
        self.span = Some(span.in_lane(lane.map(|l| l.1)));
    }
    fn allow_template(&mut self) {
        let now = self.revision();
        if let Some(Dialog::Session(fresh)) = &mut self.dialog {
            fresh.discard = Some((fresh.from.clone(), now));
        }
    }
    /// The changes may go for the template in the dialog.
    pub(super) fn leave_for_template(&mut self) {
        self.allow_template();
        self.create_asked();
    }
    /// Creates what the dialog says, or asks first what becomes of the changes. A yes
    /// counts for one attempt.
    fn create_asked(&mut self) {
        let mut fresh = match self.dialog.take() {
            Some(Dialog::Session(fresh)) => fresh,
            other => return self.dialog = other,
        };
        self.settle_owns();
        let now = (fresh.from.clone(), self.revision());
        let may = fresh.discard.take().is_some_and(|yes| yes == now);
        if fresh.asks && !may && self.dirty() {
            let name = PathBuf::from(&fresh.name);
            self.workspace.leaving = Some(fresh.from.clone().unwrap_or(name));
            self.dialog = Some(Dialog::Session(fresh));
            return;
        }
        self.workspace.discard = may;
        let made = self.create(&fresh);
        self.workspace.discard = false;
        if let Err(e) = made {
            fresh.error = e.to_string();
            self.dialog = Some(Dialog::Session(fresh));
        }
    }
    fn create(&mut self, fresh: &Fresh) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        if self.dirty() && !self.workspace.discard {
            return Err("save changes to the open session first".into());
        }
        let name = templates::file_name(&fresh.name)?;
        let folder = fresh.folder.join(name);
        if recovery::is_snapshot(&folder.join(format!("{name}.brotools"))) {
            return Err("names that end like this are kept for autosaves".into());
        }
        if let Some(template) = &fresh.from {
            let path = templates::begin(template, &folder, name)?;
            self.run(Action::Open(path))?;
            self.status = format!("Created {}", folder.display());
            self.tell_inputs();
            return Ok(());
        }
        std::fs::create_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let path = folder.join(format!("{name}.brotools"));
        let doc = Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: fresh.depth,
            song: None,
            split_stereo: !fresh.interleaved,
            bar_offset: 0,
            container: fresh.container,
            outputs: vec![],
            loose: vec![],
            video: None,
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
    pub(super) fn revert(&mut self) -> Result<()> {
        self.give_up_wait();
        self.settle_owns();
        self.commit_pending_mix();
        let in_lane = self.in_lane() || self.lost_lane();
        let known = if self.original.is_some() {
            self.reopen_ptx()?
        } else {
            let mut doc = Session::load(&self.path)?;
            // The tracks are the saved ones, whatever they are called now. If
            // another program wrote the file since, all of them are new.
            let same = self
                .disk
                .as_ref()
                .map_or_else(|| self.saved.as_ref() == Some(&doc), |d| *d == doc);
            let saved = self.saved.clone().filter(|_| same);
            let known = saved.is_some();
            let read = doc.clone();
            doc = saved.unwrap_or(doc);
            doc.mark_tracks();
            self.editing.replaces = true;
            self.take_up(doc, self.path.clone(), MediaPool::default())?;
            self.disk = Some(read).filter(|r| self.doc.as_ref() != Some(r));
            known
        };
        if !known {
            self.board.hidden = None;
        }
        self.saved = self.doc.clone();
        self.history = History::default();
        self.clipboard = None;
        self.editing = Default::default();
        self.forget_searches();
        self.recovery.clean();
        if in_lane {
            self.lose_lane();
        }
        self.status = "Reverted to the saved session".into();
        self.tell_inputs();
        Ok(())
    }
    /// React only to a double-click in the unoccupied part of a track pane.
    pub(super) fn aux_in_space(
        &mut self,
        ui: &egui::Ui,
        mut area: Rect,
        top: f32,
        id: &'static str,
    ) -> bool {
        area.min.y = area.min.y.max(top);
        if !area.is_positive() {
            return false;
        }
        let press = ui.interact(area, ui.id().with(("new aux", id)), egui::Sense::click());
        if !press.double_clicked() || !start::exact(window::click_keys(&press), start::START) {
            return false;
        }
        if self.holds_back(!self.dialog_open()) {
            return true;
        }
        let Some(doc) = self.doc.as_ref() else {
            return false;
        };
        let (stereo, wide) = self
            .last_width
            .filter(|_| !doc.tracks.is_empty())
            .unwrap_or((true, None));
        let row = Row {
            kind: Kind::Aux,
            stereo,
            wide,
            ..Default::default()
        };
        if let Err(e) = self.add_tracks(&[row]) {
            self.status = format!("Error · {e}");
        }
        true
    }
    /// New tracks follow the picked one, or come last.
    /// The same for one track, whose kind is a word of `kind_word`.
    pub(super) fn add_track_of(
        &mut self,
        name: Option<&str>,
        kind: &str,
        stereo: bool,
    ) -> Result<usize> {
        let kind = WORDS.iter().find(|w| w.0 == kind);
        let row = Row {
            stereo,
            kind: kind.ok_or("this is no kind of track")?.1,
            name: name.map(str::to_owned),
            ..Row::default()
        };
        let made = tracks(self.doc.as_ref().ok_or("open a session")?, &[row]);
        self.place_tracks(made)
    }
    fn add_tracks(&mut self, rows: &[Row]) -> Result<()> {
        let made = tracks(self.doc.as_ref().ok_or("open a session")?, rows);
        self.place_tracks(made).map(|_| ())
    }
    /// Returns where the first of them is.
    fn place_tracks(&mut self, mut made: Vec<Track>) -> Result<usize> {
        let before = self.doc.clone().ok_or("open a session")?;
        let count = made.len();
        let width = made.iter().rev().find_map(|t| {
            let stereo = t
                .pan
                .map(|p| p.right.is_some())
                .or_else(|| t.routing.master.as_ref().map(|m| !m.mono))?;
            Some((stereo, t.routing.wide))
        });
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
        self.last_width = width.or(self.last_width);
        self.choose_made(BTreeSet::from([at]));
        self.reveal = Some(at);
        self.status = match count {
            1 => "Created 1 track".into(),
            _ => format!("Created {count} tracks"),
        };
        Ok(at)
    }
    /// The mono Aux Input track that sounds the beats.
    pub(super) fn create_click(&mut self) -> Result<()> {
        let row = Row {
            kind: Kind::Aux,
            name: Some("Click".into()),
            ..Row::default()
        };
        let mut made = tracks(self.doc.as_ref().ok_or("open a session")?, &[row]);
        for track in &mut made {
            track
                .inserts
                .push(brotools_engine::plugins::Insert::new("click"));
        }
        let at = self.place_tracks(made)?;
        self.heights.insert(at, tracks::HEIGHTS[0].1);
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
                        ui.label("File Type:");
                        // A template has settings of its own.
                        if fresh.from.is_some() {
                            ui.disable();
                        }
                        let shown = container(fresh.container);
                        let shown = fresh.from.as_ref().map_or(shown, |_| "From template");
                        egui::ComboBox::from_id_salt("container")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                for to in Container::ALL {
                                    ui.selectable_value(&mut fresh.container, to, container(to));
                                }
                            });
                        ui.end_row();
                        ui.label("Sample Rate:");
                        let shown = RATES.iter().find(|r| r.0 == fresh.rate).map_or("", |r| r.1);
                        let shown = fresh.from.as_ref().map_or(shown, |_| "From template");
                        egui::ComboBox::from_id_salt("rate")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                for (rate, name) in RATES {
                                    ui.selectable_value(&mut fresh.rate, rate, name);
                                }
                            });
                        ui.end_row();
                        ui.label("Bit Depth:");
                        let shown = bits(fresh.depth);
                        let shown = fresh.from.as_ref().map_or(shown, |_| "From template");
                        egui::ComboBox::from_id_salt("depth")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                for depth in Depth::ALL {
                                    ui.selectable_value(&mut fresh.depth, depth, bits(depth));
                                }
                            });
                        ui.end_row();
                        ui.label("Interleaved:");
                        if fresh.from.is_none() {
                            ui.checkbox(&mut fresh.interleaved, "");
                        } else {
                            ui.label("From template");
                        }
                        ui.end_row();
                    });
                template_list(ui, fresh);
                if !fresh.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &fresh.error);
                }
                buttons(ui, "Create", &mut ok, &mut done);
            }
            Dialog::Template(saving) => {
                saving.show(ui);
                buttons(ui, "OK", &mut ok, &mut done);
            }
            Dialog::Count(count, click) => {
                ui.set_width(270.);
                ui.heading("Click/Countoff Options");
                click::form(click, ui);
                ui.separator();
                count.form(ui);
                buttons(ui, "OK", &mut ok, &mut done);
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
            Dialog::Session(_) => {
                self.dialog = Some(dialog);
                self.create_asked();
                Ok(())
            }
            Dialog::Template(saving) => {
                match self.write_template(saving) {
                    Ok(true) => {}
                    Ok(false) => self.dialog = Some(dialog),
                    Err(e) => {
                        saving.error = e.to_string();
                        self.dialog = Some(dialog);
                    }
                }
                Ok(())
            }
            Dialog::Count(count, click) => {
                // The transport may have turned it on or off meanwhile.
                count.on = self.count.on;
                self.count = count.clone();
                self.click.when = click.when;
                self.update_inserts();
                Ok(())
            }
            Dialog::Revert => self.revert(),
            Dialog::Tracks(rows) => self.add_tracks(rows),
            Dialog::Scroll { typed, at } => {
                let found = self.doc.as_ref().map_or(vec![], |d| matching(d, typed));
                if let Some((track, _)) = found.get(*at) {
                    self.picked();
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
/// Choose a template by its category.
fn template_list(ui: &mut egui::Ui, fresh: &mut Fresh) {
    let any = fresh.shelf.values().any(|all| !all.is_empty());
    let mut on = fresh.from.is_some();
    let first = |fresh: &Fresh| Some(fresh.shelf.get(&fresh.group)?.first()?.1.clone());
    let check = egui::Checkbox::new(&mut on, "Create From Template");
    let check = ui.add_enabled(any, check);
    if check
        .on_disabled_hover_text("File > Save As Template makes one")
        .changed()
    {
        // Begin with a category that has something in it.
        if first(fresh).is_none()
            && let Some((group, _)) = fresh.shelf.iter().find(|(_, all)| !all.is_empty())
        {
            fresh.group = group.clone();
        }
        fresh.from = first(fresh).filter(|_| on);
    }
    if !on {
        return;
    }
    let before = fresh.group.clone();
    egui::ComboBox::from_label("Template Group")
        .selected_text(&fresh.group)
        .show_ui(ui, |ui| {
            for (name, all) in &fresh.shelf {
                let row = egui::Button::selectable(*name == fresh.group, name);
                if ui.add_enabled(!all.is_empty(), row).clicked() {
                    fresh.group = name.clone();
                }
            }
        });
    if fresh.group != before {
        fresh.from = first(fresh);
    }
    let list = egui::ScrollArea::vertical().max_height(150.);
    list.auto_shrink([false, true]).show(ui, |ui| {
        for (name, at) in fresh.shelf.get(&fresh.group).into_iter().flatten() {
            let on = fresh.from.as_ref() == Some(at);
            if ui.selectable_label(on, name).clicked() {
                fresh.from = Some(at.clone());
            }
        }
    });
}
/// Tracks whose names begin with what was typed, in either case.
fn matching(doc: &Session, typed: &str) -> Vec<(usize, String)> {
    let typed = typed.to_lowercase();
    let all = doc.rows().map(|i| (i, &doc.tracks[i]));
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
    ui.set_width(830.);
    let (mut remove, mut add, mut swap) = (None, None, None);
    let count = rows.len();
    for (n, row) in rows.iter_mut().enumerate() {
        ui.push_id(n, |ui| {
            ui.horizontal(|ui| {
                ui.label("Create");
                ui.add(egui::DragValue::new(&mut row.count).range(1..=128));
                ui.label("new");
                let bus = matches!(row.kind, Kind::Aux | Kind::Routing | Kind::Master);
                row.wide.take_if(|_| !bus);
                let shown = match row.wide {
                    Some(wide) => wide.name(),
                    None if row.stereo => "Stereo",
                    None => "Mono",
                };
                let sounds = !matches!(row.kind, Kind::Vca | Kind::Folder);
                ui.add_enabled_ui(sounds, |ui| {
                    egui::ComboBox::from_id_salt("format")
                        .width(80.)
                        .selected_text(if sounds { shown } else { "" })
                        .show_ui(ui, |ui| {
                            let now = (row.stereo, row.wide);
                            let mut next = now;
                            ui.selectable_value(&mut next, (false, None), "Mono");
                            ui.selectable_value(&mut next, (true, None), "Stereo");
                            for (wide, name) in Layout::ALL.into_iter().filter(|_| bus) {
                                ui.selectable_value(&mut next, (true, Some(wide)), name);
                            }
                            (row.stereo, row.wide) = next;
                        });
                });
                egui::ComboBox::from_id_salt("type")
                    .width(120.)
                    .selected_text(row.kind.words().0)
                    .show_ui(ui, |ui| {
                        for (kind, name, _) in Kind::ALL {
                            ui.selectable_value(&mut row.kind, kind, name);
                        }
                        for name in ["MIDI Track", "Video Track"] {
                            ui.add_enabled(false, egui::Button::selectable(false, name));
                        }
                    });
                let mut now = row.timebase.unwrap_or(row.kind.timebase());
                let words = |t| match t {
                    Timebase::Samples => "Samples",
                    Timebase::Ticks => "Ticks",
                };
                egui::ComboBox::from_id_salt("timebase")
                    .width(80.)
                    .selected_text(words(now))
                    .show_ui(ui, |ui| {
                        for to in [Timebase::Samples, Timebase::Ticks] {
                            if ui.selectable_value(&mut now, to, words(to)).clicked() {
                                row.timebase = Some(to);
                            }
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
            asks: false,
            discard: None,
            name: name.into(),
            folder: dir.path().into(),
            rate: 96_000,
            container: Container::Wav,
            depth: Depth::Int16,
            interleaved: false,
            from: None,
            group: String::new(),
            shelf: Default::default(),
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
            wide: None,
            timebase: None,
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
