//! The Clip List: its rows, the menu at its head, and dragging clips from it
//! to tracks.
use super::*;
use brotools_engine::{Clip, Laying, Listed, Row};
use egui::{Button, Key, RichText};
use skin::*;
use std::collections::{BTreeSet, HashMap};
use tracks::{list_head, row};

pub(super) const LOOSE: &str = "Drag this clip onto an audio track";
/// The name a clip has in the list.
pub(super) fn title(clip: &Clip) -> String {
    clip.listed_name()
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) enum By {
    #[default]
    Name,
    Length,
    Start,
    End,
    File,
    FileLength,
    Width,
}
/// What the list shows, chooses and asks.
#[derive(Default)]
pub(super) struct Bin {
    pub chosen: BTreeSet<Row>,
    /// Where Shift begins to choose from.
    anchor: Option<Row>,
    find: String,
    hide_whole: bool,
    hide_parts: bool,
    sort: By,
    descending: bool,
    /// Dropped clips follow each other on one track.
    in_a_row: bool,
    pub dialog: Option<Dialog>,
    /// Length and channels of each recording, or none if it cannot be read.
    files: HashMap<PathBuf, Option<(u64, u16)>>,
    /// The session these files are from.
    home: PathBuf,
    /// The clip that was last played from the list.
    heard: Option<Row>,
}
pub(super) enum Dialog {
    Find(String),
    /// Whether everything unused goes, whatever is chosen.
    Clear(bool),
    Rename {
        left: Vec<(Row, String)>,
        named: Vec<(Row, String)>,
    },
    Spot {
        clips: Vec<Clip>,
        onto: Option<Vec<usize>>,
        typed: String,
    },
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Do {
    Find,
    ClearFind,
    All,
    Unused,
    /// Without whole files.
    UnusedParts,
    Offline,
    Clear,
    Rename,
}
impl Bin {
    fn facts(&mut self, project: &std::path::Path, file: &std::path::Path) -> Option<(u64, u16)> {
        if self.home != project {
            self.files.clear();
            self.home = project.to_owned();
        }
        if let Some(known) = self.files.get(file) {
            return *known;
        }
        let full = project.parent().unwrap_or(std::path::Path::new(""));
        let read = brotools_engine::inspect_wav(&full.join(file)).ok();
        let facts = read.map(|(spec, frames)| (frames, spec.channels));
        self.files.insert(file.to_owned(), facts);
        facts
    }
    fn is_offline(&mut self, project: &std::path::Path, clip: &Clip) -> bool {
        let mut files = clip.files();
        files.any(|(file, _)| self.facts(project, file).is_none())
    }
    /// The clip plays a recording from one end to the other.
    fn is_whole(&mut self, project: &std::path::Path, clip: &Clip) -> bool {
        let facts = self.facts(project, &clip.media);
        clip.offset == 0 && facts.is_some_and(|f| f.0 == clip.frames)
    }
    /// The rows that show, in their order.
    fn shown<'a>(&mut self, project: &std::path::Path, doc: &'a Session) -> Vec<(Row, Listed<'a>)> {
        let mut rows = doc.clip_list().into_iter().collect::<Vec<_>>();
        let find = self.find.to_lowercase();
        rows.retain(|(row, listed)| {
            row.0.to_lowercase().contains(&find)
                && (!self.hide_whole || !self.is_whole(project, &listed.clip))
                && (!self.hide_parts || self.is_whole(project, &listed.clip))
        });
        let sort = self.sort;
        let mut key = |clip: &Clip| match sort {
            By::Length => clip.frames,
            By::Start => clip.offset,
            By::End => clip.offset + clip.frames,
            By::FileLength => self.facts(project, &clip.media).map_or(0, |f| f.0),
            By::Width => {
                let two = |f: (u64, u16)| f.1 == 2 && clip.props.channel.is_none();
                let wide = self.facts(project, &clip.media).is_some_and(two);
                u64::from(clip.right.is_some() || wide)
            }
            By::Name | By::File => 0,
        };
        match sort {
            // The rows come by name.
            By::Name => {}
            By::File => rows.sort_by(|a, b| a.0.1.file_name().cmp(&b.0.1.file_name())),
            _ => rows.sort_by_cached_key(|(_, listed)| key(&listed.clip)),
        }
        if self.descending {
            rows.reverse();
        }
        rows
    }
    fn menu(&mut self, ui: &mut egui::Ui, any: bool) -> Option<Do> {
        let mut out = None;
        let mut item = |ui: &mut egui::Ui, on: bool, name: &str, what| {
            if ui.add_enabled(on, Button::new(name)).clicked() {
                ui.close();
                out = Some(what);
            }
        };
        ui.menu_button("Select", |ui| {
            item(ui, true, "All", Do::All);
            item(ui, true, "Unused", Do::Unused);
            let name = "Unused Audio Except Whole Files";
            item(ui, true, name, Do::UnusedParts);
            item(ui, true, "Offline", Do::Offline);
        });
        item(ui, true, "Find…", Do::Find);
        item(ui, !self.find.is_empty(), "Clear Find", Do::ClearFind);
        ui.menu_button("Show", |ui| {
            for (hidden, name) in [
                (&mut self.hide_whole, "Whole File Clips"),
                (&mut self.hide_parts, "Subclips"),
            ] {
                let mut on = !*hidden;
                if ui.checkbox(&mut on, name).changed() {
                    *hidden = !on;
                }
            }
            menus::later(
                ui,
                &[
                    "Audio",
                    "MIDI",
                    "Video",
                    "Groups",
                    "Auto-Created",
                    "File Name",
                ],
            );
        });
        ui.menu_button("Sort by", |ui| {
            menus::later(ui, &["Clip Type"]);
            for (by, name) in [
                (By::Name, "Name"),
                (By::Length, "Length"),
                (By::Start, "Start in Parent"),
                (By::End, "End in Parent"),
                (By::File, "File Name"),
                (By::FileLength, "File Length"),
                (By::Width, "Track Format/Width"),
            ] {
                ui.radio_value(&mut self.sort, by, name);
            }
            menus::later(ui, &["Original Time Stamp", "User Time Stamp", "Disk Name"]);
            ui.separator();
            ui.radio_value(&mut self.descending, false, "Ascending");
            ui.radio_value(&mut self.descending, true, "Descending");
        });
        ui.separator();
        item(ui, any, "Clear…", Do::Clear);
        item(ui, any, "Rename…", Do::Rename);
        let rest = [
            "Auto Rename…",
            "Time Stamp…",
            "Compact…",
            "Export Clip Definitions…",
            "Export Clips as Files…",
        ];
        menus::later(ui, &rest);
        ui.separator();
        ui.menu_button("Timeline Drop Order", |ui| {
            ui.radio_value(&mut self.in_a_row, false, "Top to Bottom");
            ui.radio_value(&mut self.in_a_row, true, "Left to Right");
        });
        out
    }
}
/// A session with nothing but this clip, at its beginning.
fn alone(doc: &Session, project: &std::path::Path, clip: &Clip) -> Result<Session> {
    let mut one = Session {
        sample_rate: doc.sample_rate,
        pan_depth: doc.pan_depth,
        ..blank()
    };
    let wide = clip.is_wide(project)?;
    one.tracks = dialogs::audio_tracks(&one, &[("Audition".into(), wide)]);
    one.lay_clip(project, clip, 0, 0, (false, false))?;
    Ok(one)
}
/// The name of a row. Whole files are bold, and those that are missing slant.
fn name_row(ui: &egui::Ui, at: Rect, ink: C, value: &str, whole: bool, offline: bool) {
    let format = egui::TextFormat {
        font_id: egui::FontId::proportional(11.),
        color: ink,
        italics: offline,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(value.into(), format);
    job.break_on_newline = false;
    job.wrap = egui::text::TextWrapping::truncate_at_width(at.width() - 0.5);
    let p = ui.painter();
    let galley = p.layout_job(job);
    let place = pos2(at.left(), at.center().y - galley.size().y / 2.);
    if whole {
        // The font of the windows has no bold letters.
        p.galley(place + vec2(0.5, 0.), galley.clone(), ink);
    }
    p.galley(place, galley, ink);
}

impl Studio {
    /// The rows a command is for: the chosen ones, or else the one that shows as
    /// selected.
    fn listed_rows(&self) -> BTreeSet<Row> {
        let Some(doc) = &self.doc else {
            return BTreeSet::new();
        };
        let (chosen, sought) = (&self.clip_list.chosen, self.board.sought.as_ref());
        let list = doc.clip_list().into_iter().filter(|(row, listed)| {
            if !chosen.is_empty() {
                return chosen.contains(row);
            }
            match sought {
                Some(s) => s.0 == *row,
                None => self.selection.is_some_and(|s| listed.spots.contains(&s)),
            }
        });
        list.map(|(row, _)| row).collect()
    }
    /// Every recording the session uses. Click one to go to it.
    pub(super) fn clip_list(&mut self, ui: &mut egui::Ui) {
        let name = match self.clip_list.find.as_str() {
            "" => "CLIPS".into(),
            find => format!("CLIPS “{find}”"),
        };
        let head = list_head(ui, &name);
        let place = head.right_center() - vec2(36., 0.);
        let place = Rect::from_center_size(place, vec2(32., 12.));
        let on = self.board.focus == focus::Focus::Clips;
        if tracks::field(ui, place, "Clip List Keyboard Focus", "a–z", on).clicked() {
            self.board.press_focus(focus::Focus::Clips);
        }
        if self.doc.is_none() {
            return;
        }
        let found = self.board.sought.is_some() || self.selection.is_some();
        let any = found || !self.clip_list.chosen.is_empty();
        let mut act = None;
        let place = Rect::from_min_max(pos2(head.right() - 18., head.top()), head.max);
        let press = ui.interact(place, ui.id().with("clips menu"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clip List menu")
        });
        icons::mark(ui, place, "menu-round", LABEL);
        egui::Popup::menu(&press).show(|ui| act = self.clip_list.menu(ui, any));
        let Some(doc) = &self.doc else { return };
        let (project, bin) = (self.path.as_path(), &mut self.clip_list);
        let names = bin.shown(project, doc);
        // Recordings of the same name also show their folder.
        let mut same = HashMap::<&str, usize>::new();
        for (row, _) in &names {
            // The sides of one recording are told apart by themselves.
            if row.3 != Some(1) {
                *same.entry(&row.0).or_default() += 1;
            }
        }
        let label = |n: usize| {
            let (name, media, right, side) = &names[n].0;
            let twins = same.get(name.as_str()).is_some_and(|n| *n > 1);
            let name = &match side {
                Some(side) => format!("{name}.{}", ["L", "R"][usize::from(*side != 0)]),
                None => name.clone(),
            };
            let files = std::iter::once(media).chain(right);
            let folders = files.filter_map(|m| m.parent());
            let mut folders = folders
                .map(|f| f.display().to_string())
                .filter(|f| !f.is_empty())
                .collect::<Vec<_>>();
            folders.dedup();
            match (twins && !folders.is_empty()).then(|| folders.join(" + ")) {
                Some(folders) => format!("{name} ({folders})"),
                None => name.clone(),
            }
        };
        let sought = self.board.sought.as_ref();
        let is_sought = |n: usize| sought.is_some_and(|s| s.0 == names[n].0);
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if sought.is_some_and(|s| s.1)
            && let Some(n) = (0..names.len()).find(|n| is_sought(*n))
        {
            area = area.vertical_scroll_offset(n as f32 * 16.);
        }
        // Which rows are seen goes by this too.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.);
        let (mut pressed, mut held) = (None, None);
        let selection = self.selection;
        let is_on = |bin: &Bin, n: usize| {
            let (row, listed) = &names[n];
            let selected = selection.is_some_and(|s| listed.spots.contains(&s));
            is_sought(n) || bin.chosen.contains(row) || bin.chosen.is_empty() && selected
        };
        area.show_rows(ui, 16., names.len(), |ui, seen| {
            for n in seen {
                let listed = &names[n].1;
                let (spot, clip) = (listed.spots.first(), &*listed.clip);
                let name = &label(n);
                let on = is_on(bin, n);
                let (r, press) = row(ui, n, on);
                let icon = Rect::from_min_size(r.min, vec2(18., r.height()));
                let ink = spot.map_or(LABEL, |&(i, j)| tracks::clip_color(doc, i, j));
                icons::mark(ui, icon, "track-audio", ink);
                let place = Rect::from_min_max(r.min + vec2(20., 0.), r.max);
                let offline = bin.is_offline(project, clip);
                let whole = bin.is_whole(project, clip);
                let ink = if offline { LABEL } else { C::WHITE };
                name_row(ui, place, ink, name, whole, offline);
                press.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name)
                });
                if press.clicked() {
                    pressed = Some(n);
                }
                if press.drag_started() {
                    // All that is chosen comes along, in the order of the list.
                    let along = |k: &usize| match bin.chosen.contains(&names[n].0) {
                        true => bin.chosen.contains(&names[*k].0),
                        false => *k == n,
                    };
                    let all = (0..names.len()).filter(along);
                    let all = all.map(|k| names[k].1.clip.clone().into_owned());
                    held = Some(all.collect::<Vec<_>>());
                }
                egui::Popup::context_menu(&press).show(|ui| {
                    if !on {
                        bin.chosen = BTreeSet::from([names[n].0.clone()]);
                    }
                    for (name, what) in [("Clear…", Do::Clear), ("Rename…", Do::Rename)] {
                        if ui.button(name).clicked() {
                            ui.close();
                            act = Some(what);
                        }
                    }
                    menus::later(
                        ui,
                        &["Batch Rename…", "Time Stamp…", "Spot to Edit Insertion"],
                    );
                    menus::later(ui, &["Compact…", "Export Clip Definitions…"]);
                    menus::later(ui, &["Export Clips as Files…"]);
                });
            }
        });
        ui.spacing_mut().item_spacing.y = gap;
        // What a click does, taken out of the rows that borrow the session.
        let click = pressed.map(|n| {
            let (row, listed) = &names[n];
            let to = bin.anchor.as_ref();
            let from = to.and_then(|a| names.iter().position(|(r, _)| r == a));
            let range = from.map_or(n..=n, |from| from.min(n)..=from.max(n));
            let range = names[range].iter().map(|(r, _)| r.clone());
            (
                row.clone(),
                listed.spots.first().copied(),
                listed.clip.clone().into_owned(),
                range.collect::<BTreeSet<_>>(),
            )
        });
        if let Some(held) = held {
            self.held_clips = held;
        }
        if let Some((_, first)) = &mut self.board.sought {
            *first = false;
        }
        if let Some((row, spot, clip, range)) = click {
            let keys = zooming::clicked_with(ui.ctx());
            if keys.alt {
                self.hear_listed(row, &clip);
            } else if keys.shift || keys.command {
                let mut chosen = self.listed_rows();
                match keys.shift {
                    true => chosen.extend(range),
                    false if !chosen.remove(&row) => _ = chosen.insert(row.clone()),
                    false => {}
                }
                self.board.sought = None;
                self.selection = None;
                self.clip_list.chosen = chosen;
                if !keys.shift {
                    self.clip_list.anchor = Some(row);
                }
            } else {
                self.click_listed(row, spot, clip.start);
            }
        }
        if let Some(what) = act {
            self.clip_list_do(what);
        }
    }
    fn click_listed(&mut self, row: Row, spot: Option<(usize, usize)>, start: u64) {
        self.picked();
        match spot {
            Some((i, j)) => {
                if self.doc.as_ref().is_some_and(|d| board::seen(d, i)) {
                    self.pick_clip(i, j);
                    self.reveal = Some(i);
                } else {
                    self.status = "This clip is on a hidden track".into();
                }
                self.action(Action::Seek(start));
            }
            None => {
                self.selection = None;
                self.board.sought = Some((row.clone(), false));
                self.status = LOOSE.into();
            }
        }
        self.clip_list.chosen = BTreeSet::from([row.clone()]);
        self.clip_list.anchor = Some(row);
    }
    /// Play a clip by itself, or end that.
    fn hear_listed(&mut self, row: Row, clip: &Clip) {
        let sounds = !self.editors.ringing.is_empty();
        if self.clip_list.heard.take().is_some_and(|h| h == row) && sounds {
            return self.quiet_auditions();
        }
        match self.try_listed(clip) {
            Ok(()) => {
                self.status = format!("Playing {}", row.0);
                self.clip_list.heard = Some(row);
            }
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    fn try_listed(&mut self, clip: &Clip) -> Result<()> {
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        if self.playback.is_some() && !self.paused {
            return Err("stop playback to hear a clip from the list".into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let one = alone(doc, &self.path, clip)?;
        let player = one.audition(&self.path, &mut self.pool)?;
        self.quiet_auditions();
        if self.deaf() {
            return Ok(());
        }
        let length = clip.frames as f64 / f64::from(one.sample_rate);
        let play = self.start_audition(player)?;
        // It is swept away some seconds after it should be over.
        let over = Instant::now() + Duration::from_secs_f64(length);
        self.editors.ringing.push((play, over));
        Ok(())
    }
    pub(super) fn clip_list_do(&mut self, what: Do) {
        let Some(doc) = &self.doc else { return };
        // Files can have come or gone since.
        self.clip_list.files.clear();
        let bin = &mut self.clip_list;
        match what {
            Do::Find => bin.dialog = Some(Dialog::Find(bin.find.clone())),
            Do::ClearFind => bin.find.clear(),
            Do::Clear => bin.dialog = Some(Dialog::Clear(false)),
            Do::Rename => {
                let left = self.listed_rows().into_iter().rev();
                let left = left.map(|row| (row.clone(), row.0));
                self.clip_list.dialog = Some(Dialog::Rename {
                    left: left.collect(),
                    named: vec![],
                });
            }
            Do::All | Do::Unused | Do::UnusedParts | Do::Offline => {
                let mut rows = bin.shown(&self.path, doc);
                rows.retain(|(_, l)| match what {
                    Do::Unused => l.spots.is_empty(),
                    Do::UnusedParts => l.spots.is_empty() && !bin.is_whole(&self.path, &l.clip),
                    Do::Offline => bin.is_offline(&self.path, &l.clip),
                    _ => true,
                });
                let rows = rows.into_iter().map(|(row, _)| row);
                let rows = rows.collect::<BTreeSet<_>>();
                self.picked();
                self.selection = None;
                self.status = match rows.len() {
                    1 => "Selected 1 clip in the list".into(),
                    n => format!("Selected {n} clips in the list"),
                };
                self.clip_list.chosen = rows;
            }
        }
    }
    /// Take these rows off the list, or all that no track has.
    pub(super) fn clear_listed(&mut self, all: bool) -> Result<()> {
        self.may_change_list()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let rows = match all {
            true => doc.clip_list().into_keys().collect(),
            false => self.listed_rows(),
        };
        let list = doc.clip_list();
        let used = rows.iter().filter_map(|r| list.get(r));
        let used = used.filter(|l| !l.spots.is_empty()).count();
        let gone = rows.len() - used;
        let mut done = match gone {
            1 => "Removed 1 clip from the list".into(),
            n => format!("Removed {n} clips from the list"),
        };
        if !all && used > 0 {
            if gone == 0 {
                return Err("clips on tracks stay in the list".into());
            }
            done += &format!(" · {used} on tracks stay");
        }
        self.arrange(&done, |doc| {
            doc.remove_listed(&rows);
            Ok(())
        })?;
        self.clip_list.chosen.clear();
        self.board.sought = None;
        Ok(())
    }
    /// A take that runs holds the session.
    fn may_change_list(&self) -> Result<()> {
        match self.recording.is_some() || self.tape.live.is_some() {
            true => Err(live::BUSY.into()),
            false => Ok(()),
        }
    }
    pub(super) fn rename_listed(&mut self, named: Vec<(Row, String)>) -> Result<()> {
        self.may_change_list()?;
        let count = named.len();
        let done = match count {
            1 => "Renamed 1 clip".into(),
            n => format!("Renamed {n} clips"),
        };
        let mut chosen = BTreeSet::new();
        self.arrange(&done, |doc| {
            for (row, name) in &named {
                if row.0 != name.trim() {
                    doc.rename_listed(&BTreeSet::from([row.clone()]), name)?;
                }
                chosen.insert((name.trim().to_owned(), row.1.clone(), row.2.clone(), row.3));
            }
            Ok(())
        })?;
        self.board.sought = None;
        self.clip_list.chosen = chosen;
        Ok(())
    }
    pub(super) fn clip_list_dialog(&mut self, ctx: &egui::Context) {
        use edit_dialogs::{at, first, label, press, sized};
        let Some(mut dialog) = self.clip_list.dialog.take() else {
            return;
        };
        let mut done = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut ok = ctx.input(|i| i.key_pressed(Key::Enter));
        let name = match dialog {
            Dialog::Find(_) => "Find Clips",
            Dialog::Clear(_) => "Clear Clips",
            Dialog::Rename { .. } => "Name",
            Dialog::Spot { .. } => "Spot Dialog",
        };
        let (rows, units) = (self.listed_rows().len(), self.units);
        let id = egui::Id::new("clip list dialog").with(name);
        let frame = egui::Frame::popup(&ctx.style()).inner_margin(0);
        egui::Modal::new(id).frame(frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.vertical_centered(|ui| {
                ui.add_space(4.);
                ui.label(RichText::new(name).size(11.).color(HEAD));
                ui.add_space(3.);
            });
            let left = Align2::LEFT_CENTER;
            let field = |ui: &mut egui::Ui, place, salt: usize, value: &mut String| {
                let edit = egui::TextEdit::singleline(value)
                    .id_salt(("clip list", salt))
                    .font(egui::FontId::proportional(11.));
                let edit = ui.put(place, edit);
                first(ui, &edit);
            };
            match &mut dialog {
                Dialog::Find(find) => sized(ui, 110., 379., |ui| {
                    label(ui, at(ui, 19., 19., 17., 60.), left, "By name:");
                    field(ui, at(ui, 19., 84., 17., 276.), 0, find);
                    done |= press(ui, at(ui, 81., 202., 17., 79.), "Cancel", false);
                    ok |= press(ui, at(ui, 81., 288., 17., 79.), "OK", true);
                }),
                Dialog::Clear(all) => sized(ui, 118., 379., |ui| {
                    let what = match (*all, rows) {
                        (true, _) => "Clear all clips that no track has?".into(),
                        (_, 1) => "Clear the selected clip?".into(),
                        (_, n) => format!("Clear the {n} selected clips?"),
                    };
                    label(ui, at(ui, 14., 19., 17., 340.), left, &what);
                    let more = "Remove takes clips off the list. Audio files stay on the disk.";
                    label(ui, at(ui, 34., 19., 17., 340.), left, more);
                    let text = RichText::new("Automatically select all unused clips").size(11.);
                    ui.put(at(ui, 58., 17., 18., 230.), egui::Checkbox::new(all, text));
                    done |= press(ui, at(ui, 90., 116., 17., 79.), "Cancel", false);
                    let delete = Button::new(RichText::new("Delete").size(11.));
                    ui.scope(|ui| {
                        ui.disable();
                        ui.put(at(ui, 90., 202., 17., 79.), delete);
                    });
                    ok |= press(ui, at(ui, 90., 288., 17., 79.), "Remove", true);
                }),
                Dialog::Rename { left: rest, named } => sized(ui, 154., 316., |ui| {
                    label(ui, at(ui, 14., 19., 17., 183.), left, "Name the clip:");
                    if let Some((_, name)) = rest.last_mut() {
                        field(ui, at(ui, 34., 20., 17., 276.), named.len(), name);
                    }
                    for (top, on, name) in [
                        (59., true, "Name clip only"),
                        (78., false, "Name clip and disk file"),
                    ] {
                        let radio = egui::RadioButton::new(on, RichText::new(name).size(11.));
                        ui.scope(|ui| {
                            if !on {
                                ui.disable();
                            }
                            ui.put(at(ui, top, 14., 18., 160.), radio);
                        });
                    }
                    done |= press(ui, at(ui, 126., 140., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 126., 225., 17., 78.), "OK", true);
                }),
                Dialog::Spot { typed, .. } => sized(ui, 96., 302., |ui| {
                    let scale = match units {
                        rulers::Units::Bars => "Bars|Beats",
                        rulers::Units::Minutes => "Min:Secs",
                        rulers::Units::Timecode => "Timecode",
                        rulers::Units::Samples => "Samples",
                    };
                    let right = Align2::RIGHT_CENTER;
                    label(ui, at(ui, 12., 5., 17., 116.), right, "Time Scale:");
                    label(ui, at(ui, 12., 127., 17., 130.), left, scale);
                    label(ui, at(ui, 36., 5., 17., 116.), right, "Start:");
                    field(ui, at(ui, 36., 127., 17., 130.), 0, typed);
                    done |= press(ui, at(ui, 67., 126., 17., 78.), "Cancel", false);
                    ok |= press(ui, at(ui, 67., 211., 17., 78.), "OK", true);
                }),
            }
        });
        if done {
            return;
        }
        if !ok {
            self.clip_list.dialog = Some(dialog);
            return;
        }
        let result = match dialog {
            Dialog::Find(find) => {
                self.clip_list.find = find.trim().into();
                Ok(())
            }
            Dialog::Clear(all) => self.clear_listed(all),
            Dialog::Rename {
                mut left,
                mut named,
            } => {
                let blank = left.last().is_some_and(|n| n.1.trim().is_empty());
                if !blank {
                    named.extend(left.pop());
                }
                if blank || !left.is_empty() {
                    if blank {
                        self.status = "Error · type a name for the clip".into();
                    }
                    self.clip_list.dialog = Some(Dialog::Rename { left, named });
                    return;
                }
                self.rename_listed(named)
            }
            Dialog::Spot { clips, onto, typed } => {
                let doc = self.doc.as_ref();
                let bars = doc.map(|d| rulers::Bars::new(d, &self.score));
                let to = bars.and_then(|b| rulers::read(self.units, typed.trim(), &b));
                match to {
                    Some(to) => self.put_listed(&clips, onto, to),
                    None => {
                        self.status = "Error · type the time as the counter shows it".into();
                        self.clip_list.dialog = Some(Dialog::Spot { clips, onto, typed });
                        return;
                    }
                }
            }
        };
        if let Err(e) = result {
            self.status = format!("Error · {e}");
        }
    }
    /// Shows where clips from the Clip List land, and puts them there when they
    /// are let go. `rows` are the places of the tracks, and `at` is where the mouse
    /// is, or was when it let go. `to` says that in time, also on screen, and how
    /// wide a sample is.
    pub(super) fn drop_clip(
        &mut self,
        ui: &egui::Ui,
        lanes: Rect,
        rows: &[(usize, Rect)],
        at: egui::Pos2,
        to: (f32, u64, f64),
    ) {
        if tools::escaped(ui.ctx()) {
            self.held_clips.clear();
        }
        if self.held_clips.is_empty() || !lanes.contains(at) {
            // `settle_drag` forgets clips that are let go anywhere else.
            return;
        }
        let first = rows.iter().position(|(_, r)| r.y_range().contains(at.y));
        let end = rows
            .last()
            .map_or(lanes.top(), |(i, r)| r.bottom() + self.auto_lanes.high(*i));
        // The lanes below a track take no clips. Below all of them is room for
        // new tracks.
        if first.is_none() && at.y < end {
            return;
        }
        let below = first.map_or(&[][..], |n| &rows[n..]);
        let shuffle = self.mode == tools::Mode::Shuffle;
        let in_a_row = self.clip_list.in_a_row;
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let p = ui.painter().with_clip_rect(lanes);
        let mut left = to.0;
        for (n, clip) in self.held_clips.iter().enumerate() {
            let place = match in_a_row {
                true => below.first(),
                false => below.get(n),
            };
            let row = match (place, first) {
                (Some(row), _) => row.1,
                (None, Some(_)) => break,
                (None, None) => {
                    let down = if in_a_row { 0. } else { n as f32 };
                    let top = end + down * tracks::MEDIUM;
                    Rect::from_x_y_ranges(lanes.x_range(), top..=top + tracks::MEDIUM)
                }
            };
            let mut from = left;
            if let Some((track, _)) = place.filter(|_| n == 0 || !in_a_row)
                && let Some(doc) = &self.doc
            {
                let lands = doc.landing(*track, to.1, shuffle);
                from += ((lands as f64 - to.1 as f64) * to.2) as f32;
            }
            let width = (clip.frames as f64 * to.2) as f32;
            let ghost = Rect::from_min_size(pos2(from, row.top()), vec2(width, row.height()));
            let edge = Stroke::new(2_f32, C::WHITE);
            p.rect_stroke(ghost, 0., edge, egui::StrokeKind::Inside);
            if in_a_row {
                left = from + width;
            }
        }
        if ui.input(|i| zooming::released(i).is_none()) {
            return;
        }
        let clips = std::mem::take(&mut self.held_clips);
        // Also those further down that are out of sight.
        let onto = first.zip(self.doc.as_ref()).map(|(n, doc)| {
            let all = rows[n].0..doc.tracks.len();
            all.filter(|&i| board::seen(doc, i)).collect::<Vec<_>>()
        });
        self.let_go_of(clips, onto, to.1);
    }
    /// Clips let go on the Track List get new tracks, from the start of the session.
    pub(super) fn drop_on_list(&mut self, ui: &egui::Ui, view: Rect) {
        if tools::escaped(ui.ctx()) {
            self.held_clips.clear();
        }
        let let_go = ui.input(zooming::released);
        if let Some((at, _)) = let_go
            && view.contains(at)
            && !self.held_clips.is_empty()
        {
            let clips = std::mem::take(&mut self.held_clips);
            if let Err(e) = self.put_listed(&clips, None, 0) {
                self.status = format!("Error · {e}");
            }
        }
    }
    fn let_go_of(&mut self, clips: Vec<Clip>, onto: Option<Vec<usize>>, at: u64) {
        if self.mode == tools::Mode::Spot
            && let Some(doc) = &self.doc
        {
            let bars = rulers::Bars::new(doc, &self.score);
            let typed = rulers::show(self.units, at, &bars);
            self.clip_list.dialog = Some(Dialog::Spot { clips, onto, typed });
            return;
        }
        if let Err(e) = self.put_listed(&clips, onto, at) {
            self.status = format!("Error · {e}");
        }
    }
    /// Put clips on these tracks, or on new ones after all others.
    pub(super) fn put_listed(
        &mut self,
        clips: &[Clip],
        onto: Option<Vec<usize>>,
        at: u64,
    ) -> Result<()> {
        self.may_change_list()?;
        let how = Laying {
            shuffle: self.mode == tools::Mode::Shuffle && onto.is_some(),
            follow: !self.editing.apart,
            in_a_row: self.clip_list.in_a_row,
        };
        let done = match clips {
            [clip] => format!("Placed {}", title(clip)),
            _ => format!("Placed {} clips", clips.len()),
        };
        // What plays goes on with the new clips.
        self.editing.carry = onto.is_some();
        let out = self.rework(&done, |doc, path, _| {
            if let Some(onto) = &onto {
                return doc.lay_clips(path, clips, onto, at, how);
            }
            let mut widths = [vec![], vec![]];
            for clip in clips {
                widths[usize::from(clip.is_wide(path)?)].push(clip.clone());
            }
            // One track for each clip, or one for all of a width.
            let sets = match how.in_a_row {
                true => widths.into_iter().filter(|w| !w.is_empty()).collect(),
                false => clips.iter().map(|c| vec![c.clone()]).collect::<Vec<_>>(),
            };
            let mut made = BTreeSet::new();
            for set in sets {
                let name = title(&set[0]);
                let name = name.strip_suffix(" (Stereo)").unwrap_or(&name).to_owned();
                let new = dialogs::audio_tracks(doc, &[(name, set[0].is_wide(path)?)]);
                let to = doc.tracks.len();
                doc.tracks.extend(new);
                doc.lay_clips(path, &set, &[to], at, how)?;
                made.insert(to);
            }
            Ok(made)
        });
        self.editing.carry = false;
        out
    }
    /// A clip from the Clip List is let go wherever the button comes up, also
    /// where no track could take it.
    pub(super) fn settle_drag(&mut self, ctx: &egui::Context) {
        let held = ctx.input(|i| i.pointer.primary_down() && zooming::released(i).is_none());
        if !held || self.view != mix::View::Edit {
            self.held_clips.clear();
        }
    }
    /// Says which files are out of order that only the Clip List uses.
    pub(super) fn tell_loose(&mut self) {
        let Some(doc) = &self.doc else { return };
        let bad = doc.check_loose(&self.path);
        if !bad.is_empty() {
            self.status = format!("{} · Clip List: {}", self.status, bad.join(", "));
        }
    }
}

#[cfg(test)]
#[path = "clip_list_tests.rs"]
mod tests;
