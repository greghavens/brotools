//! The Memory Locations window, the dialog for one of them, and what each recalls beside
//! its place: zoom, pre- and post-roll, shown tracks, track heights, groups and a window
//! configuration.
use super::*;
use brotools_engine::{General, HEIGHTS, Location, Zoom};
use skin::*;

/// What a location is, or has.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Has {
    Marker,
    Selection,
    Nothing,
    Zoom,
    Rolls,
    Tracks,
    Heights,
    Groups,
    Windows,
}
impl Has {
    /// With a letter for the window, where none of the icons says it.
    const ALL: [(Self, &str, &str); 9] = [
        (Self::Marker, "M", "Marker"),
        (Self::Selection, "S", "Selection"),
        (Self::Nothing, "–", "No Time Property"),
        (Self::Zoom, "Z", "Zoom Settings"),
        (Self::Rolls, "R", "Pre/Post Roll Times"),
        (Self::Tracks, "T", "Track Show/Hide"),
        (Self::Heights, "H", "Track Heights"),
        (Self::Groups, "G", "Group Enables"),
        (Self::Windows, "W", "Window Configuration"),
    ];
    /// Those that one can have beside its place.
    const GENERAL: usize = 3;
    pub fn of(self, l: &Location) -> bool {
        let g = &l.general;
        match self {
            Self::Marker => l.end.is_none() && !g.timeless,
            Self::Selection => l.end.is_some() && !g.timeless,
            Self::Nothing => g.timeless,
            Self::Zoom => g.zoom.is_some(),
            Self::Rolls => g.rolls.is_some(),
            Self::Tracks => g.hidden.is_some(),
            Self::Heights => g.heights.is_some(),
            Self::Groups => g.groups.is_some(),
            Self::Windows => g.windows.is_some(),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Default)]
enum Sort {
    #[default]
    Number,
    Name,
    Time,
}
#[derive(Default)]
pub(super) struct Memory {
    pub open: bool,
    /// The one that was recalled last.
    pub current: Option<u32>,
    pub dialog: Option<Draft>,
    last: Option<(Has, [bool; 6], Option<u8>)>,
    /// The window shows only those with one of these. All do without any.
    only: std::collections::BTreeSet<Has>,
    text: String,
    sort: Sort,
    descending: bool,
    plain: bool,
    counters: [bool; 2],
    comments: bool,
}
/// What the dialog has.
pub(super) struct Draft {
    /// The number of the one that is edited.
    old: Option<u32>,
    number: u32,
    name: String,
    comments: String,
    pub time: Has,
    captured: Option<u64>,
    marker_folder: Option<String>,
    marker_track: Option<String>,
    /// In the order of `Has::ALL`, without the first three.
    keeps: [bool; 6],
    windows: Option<u8>,
    /// The place and the rest are taken from the session as it is now.
    place: bool,
    general: bool,
    /// Said to be replaced in the last picture.
    warned: Option<u32>,
    error: String,
}
#[cfg(test)]
impl Draft {
    pub fn keep_all(&mut self, windows: u8) {
        (self.keeps, self.windows) = ([true; 6], Some(windows));
    }
}
/// What a click on a marker in the ruler asks for.
#[derive(Clone, Copy)]
pub(super) enum Press {
    Snap(u64),
    Recall,
    Edit,
    Delete,
}

impl Studio {
    /// Opens and closes the window.
    pub(super) fn turn_memory(&mut self) {
        self.memory.open = self.turned(self.memory.open);
    }
    /// The dialog for a new one at the Edit selection or the insertion.
    pub(super) fn new_location(&mut self) {
        let Some(doc) = &self.doc else { return };
        let used = |n: &u32| doc.locations.iter().any(|l| l.number == *n);
        let number = (1..=u32::MAX).find(|n| !used(n)).unwrap_or(1);
        let options = self.preferences.locations;
        let previous = (!options.marker).then_some(self.memory.last).flatten();
        let time = previous.map_or(Has::Marker, |p| p.0);
        let name = match time {
            Has::Marker => format!("Marker {number}"),
            Has::Selection => self.time_range().map_or_else(
                || format!("Selection {number}"),
                |r| rulers::show(self.units, r.start, &rulers::Bars::new(doc, &self.score)),
            ),
            _ => format!("Location {number}"),
        };
        self.memory.dialog = Some(Draft {
            old: None,
            number,
            name,
            comments: String::new(),
            marker_folder: None,
            marker_track: None,
            time,
            captured: None,
            keeps: previous.map_or([false; 6], |p| p.1),
            windows: previous
                .and_then(|p| p.2)
                .filter(|n| doc.grouping.configurations.iter().any(|c| c.number == *n))
                .or_else(|| doc.grouping.configurations.first().map(|c| c.number)),
            place: true,
            general: true,
            warned: None,
            error: String::new(),
        });
    }
    pub(super) fn keypad_location(&mut self) {
        if self.memory.dialog.is_some() {
            return;
        }
        let live = self.tape.live.as_ref();
        let playing = live.is_some() || self.playback.is_some() && !self.paused;
        let frame = live.map_or_else(
            || {
                self.playback
                    .as_ref()
                    .map_or(self.cursor, |p| p.ctrl.cursor())
            },
            |l| l.at,
        );
        let options = self.preferences.locations;
        if playing && !options.auto && live.is_some() {
            self.status = "Enable Auto-Name Memory Locations before a record pass".into();
            return;
        }
        self.new_location();
        let Some(mut draft) = self.memory.dialog.take() else {
            return;
        };
        draft.captured = Some(frame);
        if playing && !options.auto {
            self.memory.dialog = Some(draft);
            return;
        }
        let result = self.made(&draft).and_then(|one| {
            let mut all = self.doc.as_ref().ok_or("open a session")?.locations.clone();
            all.push(one);
            Location::validate(&all)?;
            self.commit_locations(all)
        });
        match result {
            Ok(()) => self.memory.last = Some((draft.time, draft.keeps, draft.windows)),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn edit_location(&mut self, number: u32) {
        let Some(doc) = &self.doc else { return };
        let Some(own) = doc.locations.iter().find(|l| l.number == number) else {
            return;
        };
        let all = Has::ALL.map(|h| h.0.of(own));
        let first = doc.grouping.configurations.first().map(|c| c.number);
        self.memory.dialog = Some(Draft {
            old: Some(number),
            captured: None,
            number,
            name: own.name.clone(),
            comments: own.comments.clone(),
            marker_folder: own.general.marker_folder.clone(),
            marker_track: own.general.marker_track.clone(),
            time: Has::ALL[all.iter().position(|on| *on).unwrap_or(0)].0,
            keeps: std::array::from_fn(|n| all[n + Has::GENERAL]),
            windows: own.general.windows.or(first),
            place: false,
            general: false,
            warned: None,
            error: String::new(),
        });
    }
    /// What the dialog asks for, with what the session shows now.
    fn made(&self, draft: &Draft) -> Result<Location> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let old = draft
            .old
            .and_then(|n| doc.locations.iter().find(|l| l.number == n));
        let was = old.map(|l| (*l.general).clone()).unwrap_or_default();
        let now = self.general_now(doc);
        // What it had stays, unless it is to be taken anew.
        fn keep<T>(on: bool, was: Option<T>, now: Option<T>, anew: bool) -> Option<T> {
            match on {
                true if anew => now,
                true => was.or(now),
                false => None,
            }
        }
        let [zoom, rolls, hidden, heights, groups, windows] = draft.keeps;
        let anew = draft.general;
        let timeless = draft.time == Has::Nothing;
        let range = self.time_range();
        let at = range.as_ref().map_or(self.insertion(), |r| r.start);
        // A range comes from one place, be it the old one or the selection.
        let held = old.filter(|l| {
            let whole = draft.time != Has::Selection || l.end.is_some();
            !draft.place && !l.general.timeless && whole
        });
        let at = if draft.time == Has::Marker {
            draft.captured.unwrap_or(at)
        } else {
            at
        };
        let start = held.map_or(at, |l| l.start);
        let end = match draft.time {
            Has::Selection => {
                let held = held.and_then(|l| l.end);
                let end = held.or(range.map(|r| r.end));
                Some(end.ok_or("select the range first that it is to recall")?)
            }
            _ => None,
        };
        Ok(Location {
            number: draft.number,
            name: draft.name.trim().to_owned(),
            start: if timeless { 0 } else { start },
            end,
            comments: draft.comments.clone(),
            general: Box::new(General {
                timeless,
                marker_track: if draft.time == Has::Marker {
                    draft.marker_track.clone()
                } else {
                    None
                },
                marker_folder: if draft.time == Has::Marker {
                    draft.marker_folder.clone()
                } else {
                    None
                },
                zoom: keep(zoom, was.zoom, now.zoom, anew),
                rolls: keep(rolls, was.rolls, now.rolls, anew),
                hidden: keep(hidden, was.hidden, now.hidden, anew),
                heights: keep(heights, was.heights, now.heights, anew),
                groups: keep(groups, was.groups, now.groups, anew),
                windows: draft.windows.filter(|_| windows),
            }),
        })
    }
    /// All that a location could recall of the session as it is now.
    fn general_now(&self, doc: &Session) -> General {
        let high = |i| {
            let own = self.heights.get(&i).copied().unwrap_or(tracks::MEDIUM);
            own.clamp(*HEIGHTS.start(), *HEIGHTS.end())
        };
        let rows = doc.rows().map(|i| (doc.tracks[i].name.clone(), high(i)));
        General {
            zoom: Some(Zoom {
                frames: self.density(),
                tall: self.zooming.tall,
            }),
            rolls: Some(self.rolls.amounts),
            heights: Some(rows.collect()),
            ..doc.general_now()
        }
    }
    /// All but the place. Playback goes on.
    pub(super) fn recall_general(&mut self, general: &General) -> Result<()> {
        if let Some(n) = general.windows.filter(|n| self.stored(*n).is_none()) {
            return Err(format!("there is no window configuration {n}").into());
        }
        self.commit_pending_mix();
        let mut next = self.doc.clone().ok_or("open a session")?;
        next.recall_general(general)?;
        if self.doc.as_ref() != Some(&next) {
            self.hide(|d| {
                *d = next;
                Ok(())
            })?;
            self.status = "Recalled a memory location".into();
        }
        if let (Some(heights), Some(doc)) = (&general.heights, &self.doc) {
            for i in doc.rows() {
                if let Some(high) = heights.get(&doc.tracks[i].name) {
                    self.heights.insert(i, *high);
                }
            }
        }
        if let Some(rolls) = general.rolls {
            self.rolls.amounts = rolls;
        }
        if let Some(zoom) = general.zoom {
            self.zoom_to(zoom.frames, zoom.tall);
        }
        if let Some(number) = general.windows {
            self.configure(configurations::Ask::Recall(number));
        }
        Ok(())
    }
    /// The one behind the last one that was recalled, or ahead of it, by number.
    pub(super) fn recall_beside(&mut self, back: bool, free: bool) {
        let Some(doc) = &self.doc else { return };
        let now = self.memory.current.unwrap_or(0);
        let numbers = || doc.locations.iter().map(|l| l.number);
        let next = match back {
            true => numbers().filter(|n| *n < now).max(),
            false => numbers().filter(|n| *n > now).min(),
        };
        match next {
            Some(number) => self.recall_number(&number.to_string(), free),
            None => self.status = "There is no further memory location".into(),
        }
    }
    /// A click on a marker, with what was held.
    pub(super) fn press_location(&mut self, number: u32, press: Press) {
        if self.holds_back(!self.dialog_open()) {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let own = doc.locations.iter().find(|l| l.number == number).cloned();
        match (press, own) {
            (Press::Recall, Some(own)) => self.recall(&own),
            (Press::Snap(at), Some(l)) if Has::Marker.of(&l) => {
                let mut all = doc.locations.clone();
                if let Some(marker) = all.iter_mut().find(|m| m.number == number) {
                    marker.start = at;
                    if let Err(e) = self.commit_locations(all) {
                        self.status = format!("Error · {e}");
                    }
                }
            }
            (Press::Edit, Some(_)) => self.edit_location(number),
            (Press::Delete, Some(_)) => self.drop_locations(|l| l.number != number),
            _ => {}
        }
    }
    fn drop_locations(&mut self, keep: impl Fn(&Location) -> bool) {
        let Some(doc) = &self.doc else { return };
        let mut all = doc.locations.clone();
        all.retain(keep);
        if let Err(e) = self.commit_locations(all) {
            self.status = format!("Error · {e}");
        }
    }
    pub(super) fn memory_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.memory.dialog.take() else {
            return;
        };
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let configurations = &doc.grouping.configurations;
        let other = |draft: &Draft| {
            let mut all = doc.locations.iter();
            let other = all.find(|l| l.number == draft.number);
            other.filter(|l| Some(l.number) != draft.old)
        };
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut done = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        egui::Modal::new("memory location".into()).show(ctx, |ui| {
            ui.set_width(380.);
            ui.heading(match draft.old {
                Some(_) => "Edit Memory Location",
                None => "New Memory Location",
            });
            ui.horizontal(|ui| {
                ui.label("Number:");
                ui.add(egui::DragValue::new(&mut draft.number).range(1..=u32::MAX));
                ui.label("Name:");
                let edit = egui::TextEdit::singleline(&mut draft.name).desired_width(200.);
                let edit = ui.add(edit);
                edit_dialogs::first(ui, &edit);
            });
            if let Some(other) = other(&draft) {
                ui.colored_label(YELLOW, format!("It takes the place of {}", other.name));
            }
            ui.separator();
            ui.label(RichText::new("Time Properties").strong());
            for (has, _, name) in &Has::ALL[..Has::GENERAL] {
                let name = if *has == Has::Nothing { "None" } else { name };
                radio_value(ui, &mut draft.time, *has, name);
            }
            let folders = doc.tracks.iter().filter(|t| t.props.folder.is_some());
            if draft.time == Has::Marker && !doc.tracks.is_empty() {
                egui::ComboBox::from_label("Marker line")
                    .selected_text(
                        draft
                            .marker_track
                            .as_deref()
                            .or(draft.marker_folder.as_deref())
                            .unwrap_or("Ruler"),
                    )
                    .show_ui(ui, |ui| {
                        let mut scope = (draft.marker_folder.clone(), draft.marker_track.clone());
                        ui.selectable_value(&mut scope, (None, None), "Ruler");
                        for folder in folders {
                            ui.selectable_value(
                                &mut scope,
                                (Some(folder.name.clone()), None),
                                format!("Folder · {}", folder.name),
                            );
                        }
                        for track in doc.tracks.iter().filter(|t| !t.props.aside) {
                            ui.selectable_value(
                                &mut scope,
                                (None, Some(track.name.clone())),
                                format!("Track · {}", track.name),
                            );
                        }
                        (draft.marker_folder, draft.marker_track) = scope;
                    });
            }
            if draft.old.is_some() && draft.time != Has::Nothing {
                let name = match draft.time {
                    Has::Selection => "Update Selection",
                    _ => "Update Position",
                };
                ui.checkbox(&mut draft.place, name);
            }
            ui.separator();
            ui.label(RichText::new("General Properties").strong());
            // With Alt all of them go along.
            let all = ui.input(|i| i.modifiers.alt);
            let mut turned = None;
            for (n, (_, _, name)) in Has::ALL[Has::GENERAL..].iter().enumerate() {
                let windows = n == draft.keeps.len() - 1;
                ui.add_enabled_ui(!windows || !configurations.is_empty(), |ui| {
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut draft.keeps[n], *name).changed() && all {
                            turned = Some(draft.keeps[n]);
                        }
                        if !windows {
                            return;
                        }
                        let shown = |c: &brotools_engine::Configuration| {
                            format!("{}: {}", c.number, c.name)
                        };
                        let now = configurations
                            .iter()
                            .find(|c| Some(c.number) == draft.windows);
                        egui::ComboBox::from_id_salt("configuration")
                            .width(150.)
                            .selected_text(now.map_or(String::new(), shown))
                            .show_ui(ui, |ui| {
                                for one in configurations {
                                    let own = Some(one.number);
                                    ui.selectable_value(&mut draft.windows, own, shown(one));
                                }
                            });
                    });
                });
            }
            if let Some(on) = turned {
                draft.keeps = [on; 6];
                draft.keeps[5] &= !configurations.is_empty();
            }
            if draft.old.is_some() {
                let help = "Otherwise those that were stored already stay as they were";
                ui.checkbox(&mut draft.general, "Update General Properties")
                    .on_hover_text(help);
            }
            ui.separator();
            ui.label("Comments:");
            let edit = egui::TextEdit::multiline(&mut draft.comments);
            let edit = ui.add(edit.desired_rows(2).desired_width(370.).char_limit(255));
            // There it begins a new line.
            done &= !edit.has_focus();
            ui.horizontal(|ui| {
                done |= ui.button("OK").clicked();
                cancel |= ui.button("Cancel").clicked();
                ui.colored_label(C::LIGHT_RED, &draft.error);
            });
        });
        if cancel {
            return;
        }
        // Nothing goes that was not named before OK.
        let gone = other(&draft).map(|l| l.number);
        let named = gone == draft.warned || gone.is_none();
        draft.warned = gone;
        if done && !named {
            draft.error = "Press OK again to replace it".into();
        } else if done {
            let made = self.made(&draft).and_then(|made| {
                let doc = self.doc.as_ref().ok_or("open a session")?;
                let mut all = doc.locations.clone();
                let gone = [draft.old, Some(made.number)];
                all.retain(|l| !gone.contains(&Some(l.number)));
                all.push(made);
                Location::validate(&all)?;
                self.commit_locations(all)
            });
            match made {
                Ok(()) => {
                    if draft.old.is_none() {
                        self.memory.last = Some((draft.time, draft.keeps, draft.windows));
                    }
                    return;
                }
                Err(e) => draft.error = e.to_string(),
            }
        }
        self.memory.dialog = Some(draft);
    }
    /// The floating window with all of them. Returns a key meant for the session.
    pub(super) fn memory_window(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        if !self.memory.open {
            return None;
        }
        let name = "Memory Locations";
        let shell = window::Shell {
            id: egui::Id::new(name),
            title: name,
            size: vec2(420., 360.),
            least: vec2(260., 140.),
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            egui::Frame::NONE.inner_margin(6).show(ui, |ui| {
                ui.add_enabled_ui(free, |ui| self.memory_list(ui));
            });
        });
        self.memory.open = open;
        key
    }
    fn memory_list(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.doc else { return };
        let all = doc.locations.len();
        let mut options = self.preferences.locations;
        let own = &mut self.memory;
        let current = own.current;
        let known = current.is_some_and(|n| doc.locations.iter().any(|l| l.number == n));
        let mut press = None;
        let (mut new, mut table, mut clear) = (false, false, false);
        ui.horizontal(|ui| {
            ui.menu_button("Options", |ui| {
                ui.menu_button("View Filter", |ui| {
                    let mut icons = !own.plain;
                    ui.checkbox(&mut icons, "Show Icons");
                    own.plain = !icons;
                    ui.checkbox(&mut own.counters[0], "Show Main Counter");
                    ui.checkbox(&mut own.counters[1], "Show Sub Counter");
                    ui.checkbox(&mut own.comments, "Show Comments");
                    ui.separator();
                    for (has, _, name) in Has::ALL {
                        let mut on = own.only.contains(&has);
                        if ui.checkbox(&mut on, name).changed() {
                            own.turn(has);
                        }
                    }
                    if ui.button("View All").clicked() {
                        own.only.clear();
                        own.text.clear();
                    }
                });
                ui.menu_button("Sort by", |ui| {
                    for (sort, name) in [
                        (Sort::Number, "Number"),
                        (Sort::Name, "Name"),
                        (Sort::Time, "Time"),
                    ] {
                        radio_value(ui, &mut own.sort, sort, name);
                    }
                    ui.separator();
                    radio_value(ui, &mut own.descending, false, "Ascending");
                    radio_value(ui, &mut own.descending, true, "Descending");
                });
                ui.separator();
                ui.checkbox(&mut options.marker, "Default To Marker");
                ui.checkbox(&mut options.auto, "Auto-Name Memory Locations");
                ui.separator();
                new = ui.button("New Memory Location…").clicked();
                let edit = ui.add_enabled(known, egui::Button::new("Edit…"));
                if let Some(n) = current.filter(|_| edit.clicked()) {
                    press = Some((n, Press::Edit));
                }
                let delete = ui.add_enabled(known, egui::Button::new("Clear"));
                if let Some(n) = current.filter(|_| delete.clicked()) {
                    press = Some((n, Press::Delete));
                }
                let delete = egui::Button::new("Delete All");
                clear = ui.add_enabled(all > 0, delete).clicked();
                ui.separator();
                table = ui.button("Edit in a Table…").clicked();
                if new || table || clear || press.is_some() {
                    ui.close();
                }
            });
            for (has, letter, name) in Has::ALL {
                let on = own.only.contains(&has);
                let button = egui::Button::new(letter).selected(on).small();
                let help = format!("Show those with: {name}");
                if ui.add(button).on_hover_text(help).clicked() {
                    own.turn(has);
                }
            }
            let edit = egui::TextEdit::singleline(&mut own.text).hint_text("Filter");
            ui.add(edit.desired_width(f32::INFINITY));
        });
        ui.separator();
        let bars = rulers::Bars::new(doc, &self.score);
        let words = own.text.to_lowercase();
        let has = |l: &&Location| own.only.is_empty() || own.only.iter().any(|h| h.of(l));
        let told = |l: &&Location| {
            let own = [&l.name, &l.comments].map(|t| t.to_lowercase());
            words.is_empty()
                || l.number.to_string() == words
                || own.iter().any(|t| t.contains(&words))
        };
        let mut shown = doc.locations.iter().filter(has).filter(told);
        let mut shown = shown.by_ref().collect::<Vec<_>>();
        shown.sort_by_key(|l| l.number);
        match own.sort {
            Sort::Number => {}
            Sort::Name => shown.sort_by_key(|l| l.name.to_lowercase()),
            // Those without a place come last.
            Sort::Time => shown.sort_by_key(|l| (l.general.timeless, l.start)),
        }
        if own.descending {
            shown.reverse();
        }
        let (units, sub) = (self.units, self.sub_units);
        let own = &self.memory;
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("locations").striped(true).show(ui, |ui| {
                for l in shown {
                    ui.colored_label(NUMBER, l.number.to_string());
                    if !own.plain {
                        let has = Has::ALL.iter().filter(|h| h.0.of(l));
                        let has = has.map(|h| h.1).collect::<Vec<_>>();
                        ui.weak(has.join(" "));
                    }
                    let name = RichText::new(&l.name);
                    let button = egui::Button::selectable(own.current == Some(l.number), name);
                    let help = "Click to recall · double-click to edit · Alt-click to clear";
                    let touch = ui.add(button).on_hover_text(help);
                    let held = window::click_keys(&touch);
                    let edits = touch.double_clicked();
                    egui::Popup::context_menu(&touch).show(|ui| {
                        for (name, what) in [
                            ("Recall", Press::Recall),
                            ("Edit…", Press::Edit),
                            ("Clear", Press::Delete),
                        ] {
                            if ui.button(name).clicked() {
                                ui.close();
                                press = Some((l.number, what));
                            }
                        }
                    });
                    if touch.clicked() {
                        let what = match (held.alt, edits || start::is_held(held)) {
                            (true, _) => Press::Delete,
                            (_, true) => Press::Edit,
                            _ => Press::Recall,
                        };
                        press = Some((l.number, what));
                    }
                    for (on, units) in own.counters.into_iter().zip([units, sub]) {
                        if on && l.general.timeless {
                            ui.label("");
                        } else if on {
                            ui.monospace(rulers::show(units, l.start, &bars));
                        }
                    }
                    if own.comments {
                        ui.weak(&l.comments);
                    }
                    ui.end_row();
                }
            });
        });
        if options != self.preferences.locations {
            self.location_options(options);
        }
        if new {
            self.new_location();
        }
        if table {
            self.open_locations();
        }
        if clear {
            self.drop_locations(|_| false);
        }
        if let Some((number, what)) = press {
            self.press_location(number, what);
        }
    }
}
impl Memory {
    /// Another session has other ones.
    pub fn reset(&mut self) {
        (self.current, self.dialog, self.last) = (None, None, None);
    }
    fn turn(&mut self, has: Has) {
        if !self.only.remove(&has) {
            self.only.insert(has);
        }
    }
}
