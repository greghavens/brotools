//! Window configurations: which windows are open and where, and what the Edit, Mix and
//! Transport windows show. They are kept with the session.
use super::*;
use brotools_engine::{Configuration, MOST_CONFIGURATIONS};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What one can store, by the names it has in the file.
const PARTS: [(&str, &str); 4] = [
    ("layout", "Window Layout"),
    ("edit", "Edit Window Display Settings"),
    ("mix", "Mix Window Display Settings"),
    ("transport", "Transport Window Display Settings"),
];
type Parts = BTreeMap<String, Value>;
type Shown = fn(&mut Studio) -> &mut bool;
/// The windows that a layout has, by the names of their shells.
const WINDOWS: [(&str, Shown); 8] = [
    ("Transport", |s| &mut s.floats.transport),
    ("Big Counter", |s| &mut s.floats.counter),
    ("Undo History", |s| &mut s.floats.undo),
    ("Automation", |s| &mut s.floats.automation),
    ("Memory Locations", |s| &mut s.memory.open),
    ("Color Palette", |s| &mut s.palette.open),
    ("System Usage", |s| &mut s.usage.open),
    ("Session Setup", |s| &mut s.setup.open),
];
/// The lists beside the tracks.
const LISTS: [&str; 2] = ["track list", "clip list"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Ask {
    Recall(u8),
    /// As it was before the last recall, or back.
    Undo,
    /// All parts in this slot, whatever is there.
    Store(u8),
    Update(u8),
}
/// What the dialog has.
pub(super) struct Draft {
    old: Option<u8>,
    number: u8,
    name: String,
    comments: String,
    parts: [bool; 4],
    /// Said to be replaced in the last picture.
    warned: Option<u8>,
    error: String,
}
#[derive(Default)]
pub(super) struct Configurations {
    pub open: bool,
    pub dialog: Option<Draft>,
    /// The one whose layout was recalled or stored last, with its name, as another one can
    /// come by its number.
    active: Option<(u8, String)>,
    /// What the last recall changed, as it was before, and which one was active then.
    before: Option<(Parts, Option<(u8, String)>)>,
    /// They wait for the next picture, which knows where the windows are.
    asked: Vec<Ask>,
    chosen: Option<u8>,
    comments: bool,
}
impl Configurations {
    pub fn reset(&mut self) {
        (self.dialog, self.active, self.before, self.chosen) = (None, None, None, None);
        self.asked.clear();
    }
}
/// The switches of a window by their names, to read or to set them.
type Switches<'a> = Vec<(&'static str, &'a mut bool)>;
fn written(all: Switches) -> Value {
    all.into_iter()
        .map(|(name, on)| (name, json!(*on)))
        .collect()
}
fn set(all: Switches, from: &Value) {
    for (name, on) in all {
        *on = from[name].as_bool().unwrap_or(*on);
    }
}
/// To be stored: windows that are hidden do not show.
fn seen(mut parts: Parts) -> Parts {
    if let Some(layout) = parts.get_mut("layout") {
        if layout["hidden"] == true {
            layout["open"] = json!({});
        }
        if let Some(own) = layout.as_object_mut() {
            own.remove("hidden");
        }
    }
    parts
}
fn width(ctx: &egui::Context, list: &str) -> Option<f32> {
    let own = egui::containers::panel::PanelState::load(ctx, egui::Id::new(list));
    own.map(|p| p.rect.width())
}

impl Studio {
    pub(super) fn turn_configurations(&mut self) {
        self.configurations.open = self.turned(self.configurations.open);
    }
    pub(super) fn configure(&mut self, ask: Ask) {
        self.configurations.asked.push(ask);
    }
    fn edit_switches(&mut self) -> Switches<'_> {
        let s = &mut self.show;
        vec![
            ("inserts_a", &mut s.inserts),
            ("inserts_f", &mut s.more_inserts),
            ("sends_a", &mut s.sends),
            ("sends_f", &mut s.more_sends),
            ("io", &mut s.io),
            ("color", &mut s.color),
            ("grid", &mut s.grid),
            ("bars", &mut s.bars),
            ("minutes", &mut s.minutes),
            ("timecode", &mut s.timecode),
            ("feet_frames", &mut s.feet),
            ("samples", &mut s.samples),
            ("tempo", &mut s.tempo),
            ("meter", &mut s.meter),
            ("markers", &mut s.markers),
            ("ruler_lines", &mut s.ruler_lines),
            ("folder_lines", &mut s.folder_lines),
            ("track_list", &mut s.tracks),
            ("clip_list", &mut s.clips),
        ]
    }
    fn mix_switches(&mut self) -> Switches<'_> {
        let s = &mut self.mixer_show;
        vec![
            ("inserts_a", &mut s.inserts),
            ("inserts_f", &mut s.more_inserts),
            ("sends_a", &mut s.sends),
            ("sends_f", &mut s.more_sends),
            ("io", &mut s.io),
            ("delays", &mut s.delays),
            ("saturation", &mut s.saturation),
            ("faders", &mut s.faders),
            ("narrow", &mut s.narrow),
        ]
    }
    /// What the windows are like now.
    fn windows_now(&mut self, ctx: &egui::Context) -> Parts {
        let mut open = serde_json::Map::new();
        for (name, shown) in WINDOWS {
            if *shown(self) {
                let place = window::place_of(ctx, egui::Id::new(name));
                let place =
                    place.map(|(own, at, size)| json!([at.x, at.y, size.x, size.y, own.x, own.y]));
                open.insert(name.into(), place.unwrap_or(Value::Null));
            }
        }
        let main = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
        let main = main.0.zip(main.1);
        let main = main.map(|(o, i)| json!([o.min.x, o.min.y, i.width(), i.height()]));
        let mix = self.view == mix::View::Mix;
        let mut edit = written(self.edit_switches());
        for list in LISTS {
            if let Some(wide) = width(ctx, list) {
                edit[list] = json!(wide);
            }
        }
        let hides = window::hides(ctx);
        let layout = json!({"mix":mix,"main":main,"open":open,"hidden":hides});
        let transport = written(self.floats.parts.switches());
        let all = [layout, edit, written(self.mix_switches()), transport];
        PARTS.iter().map(|p| p.0.into()).zip(all).collect()
    }
    fn show_windows(&mut self, ctx: &egui::Context, parts: &Parts) {
        // A file can say anything, so only sound places count.
        let place = |v: &Value| {
            let n = |i: usize| v[i].as_f64().map(|n| n as f32).filter(|n| n.abs() < 1e5);
            let (at, size) = (pos2(n(0)?, n(1)?), vec2(n(2)?, n(3)?));
            (size.min_elem() >= 20.).then_some((at, size))
        };
        if let Some(layout) = parts.get("layout") {
            self.view = match layout["mix"].as_bool() {
                Some(true) => mix::View::Mix,
                Some(false) => mix::View::Edit,
                None => self.view,
            };
            if let Some(own) = place(&layout["main"]) {
                window::put_main(ctx, own);
            }
            for (name, shown) in WINDOWS {
                let own = layout["open"].get(name);
                *shown(self) = own.is_some();
                if let Some(own) = own
                    && let Some((at, size)) = place(own)
                {
                    // The size that the window asks for, which it had then.
                    let asked = |n: usize| own[n].as_f64().map(|n| n as f32);
                    let asked = asked(4).zip(asked(5)).map_or(size, |(x, y)| vec2(x, y));
                    window::put(ctx, egui::Id::new(name), (asked, at, size));
                }
            }
            // They show, unless this is how it was while they were hidden.
            match layout["hidden"] == true {
                true => {
                    let open = WINDOWS.iter().filter(|w| layout["open"].get(w.0).is_some());
                    window::conceal(ctx, open.map(|w| egui::Id::new(w.0)).collect());
                }
                false => self.floats.asked = true,
            }
        }
        if let Some(edit) = parts.get("edit") {
            set(self.edit_switches(), edit);
            for list in LISTS {
                let id = egui::Id::new(list);
                let wide = edit[list].as_f64().map(|w| w as f32);
                let wide = wide.filter(|w| (50.0..=1000.).contains(w));
                if let Some(wide) = wide
                    && let Some(mut own) = egui::containers::panel::PanelState::load(ctx, id)
                {
                    own.rect.set_width(wide);
                    ctx.data_mut(|d| d.insert_persisted(id, own));
                }
            }
        }
        if let Some(mix) = parts.get("mix") {
            set(self.mix_switches(), mix);
        }
        if let Some(transport) = parts.get("transport") {
            set(self.floats.parts.switches(), transport);
        }
        ctx.request_repaint();
    }
    pub(super) fn stored(&self, number: u8) -> Option<&Configuration> {
        let all = &self.doc.as_ref()?.grouping.configurations;
        all.iter().find(|c| c.number == number)
    }
    fn put_configuration(&mut self, done: &str, new: Configuration, old: Option<u8>) -> Result<()> {
        let own = (new.number, new.name.clone());
        let layout = new.parts.contains_key("layout");
        let active = self.active_configuration();
        self.arrange(done, |d| d.put_configuration(new, old))?;
        let state = &mut self.configurations;
        if let Some((_, saved)) = &mut state.before
            && saved
                .as_ref()
                .is_some_and(|s| s.0 == own.0 || Some(s.0) == old)
        {
            *saved = None;
        }
        state.chosen = Some(own.0);
        // What was stored before under another number is still the active one.
        let is = match old {
            Some(old) => active == Some(old),
            None => true,
        };
        if layout && is {
            state.active = Some(own);
        } else if active == old || active == Some(own.0) {
            state.active = None;
        }
        Ok(())
    }
    /// The number of the one that the windows are like, if it is still there.
    fn active_configuration(&self) -> Option<u8> {
        let (number, name) = self.configurations.active.as_ref()?;
        let own = self.stored(*number)?;
        (own.name == *name).then_some(*number)
    }
    fn drop_configurations(&mut self, keep: impl Fn(u8) -> bool) {
        let active = self.active_configuration();
        if active.is_some_and(|n| !keep(n)) {
            self.configurations.active = None;
        }
        if let Some((_, saved)) = &mut self.configurations.before
            && saved.as_ref().is_some_and(|s| !keep(s.0))
        {
            *saved = None;
        }
        self.configurations.chosen = self.configurations.chosen.filter(|n| keep(*n));
        let done = self.arrange("Cleared window configurations", |d| {
            d.keep_configurations(keep);
            Ok(())
        });
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// Does what was asked for since the last picture, in the main window.
    pub(super) fn run_configurations(&mut self, ctx: &egui::Context) {
        for ask in std::mem::take(&mut self.configurations.asked) {
            if let Err(e) = self.run_configuration(ctx, ask) {
                self.status = format!("Error · {e}");
            }
        }
    }
    fn run_configuration(&mut self, ctx: &egui::Context, ask: Ask) -> Result<()> {
        if self.doc.is_none() {
            return Ok(());
        }
        let mut now = self.windows_now(ctx);
        let known = |s: &Self, n: u8| {
            let own = s.stored(n).cloned();
            own.ok_or_else(|| format!("there is no window configuration {n}"))
        };
        match ask {
            Ask::Recall(n) => {
                let own = known(self, n)?;
                self.show_windows(ctx, &own.parts);
                let state = &mut self.configurations;
                now.retain(|name, _| own.parts.contains_key(name));
                (state.before, state.chosen) = (Some((now, state.active.clone())), Some(n));
                if own.parts.contains_key("layout") {
                    state.active = Some((n, own.name.clone()));
                }
                self.status = format!("Window configuration {n}: {}", own.name);
            }
            Ask::Undo => {
                let state = &mut self.configurations;
                let Some((before, active)) = state.before.take() else {
                    return Err("no window configuration was recalled yet".into());
                };
                now.retain(|name, _| before.contains_key(name));
                state.before = Some((now, state.active.clone()));
                if before.contains_key("layout") {
                    state.chosen = active.as_ref().map(|s| s.0);
                    state.active = active;
                }
                self.show_windows(ctx, &before);
            }
            Ask::Store(n) => {
                if !(1..=MOST_CONFIGURATIONS).contains(&n) {
                    return Err(format!("choose a number from 1 to {MOST_CONFIGURATIONS}").into());
                }
                let new = Configuration {
                    number: n,
                    name: format!("Window Configuration {n}"),
                    comments: String::new(),
                    parts: seen(now),
                };
                self.put_configuration("Stored a window configuration", new, None)?;
            }
            Ask::Update(n) => {
                let mut own = known(self, n)?;
                let now = seen(now);
                for (name, part) in &mut own.parts {
                    if let Some(now) = now.get(name) {
                        part.clone_from(now);
                    }
                }
                self.put_configuration("Updated a window configuration", own, None)?;
            }
        }
        Ok(())
    }
    fn new_configuration(&mut self) {
        let Some(doc) = &self.doc else { return };
        let all = &doc.grouping.configurations;
        let free = |n: &u8| all.iter().all(|c| c.number != *n);
        let number = (1..=MOST_CONFIGURATIONS).find(free).unwrap_or(1);
        self.configurations.dialog = Some(Draft {
            old: None,
            number,
            name: format!("Window Configuration {number}"),
            comments: String::new(),
            parts: [true; 4],
            warned: None,
            error: String::new(),
        });
    }
    fn edit_configuration(&mut self, number: u8) {
        let Some(own) = self.stored(number) else {
            return;
        };
        let draft = Draft {
            old: Some(number),
            number,
            name: own.name.clone(),
            comments: own.comments.clone(),
            parts: PARTS.map(|p| own.parts.contains_key(p.0)),
            warned: None,
            error: String::new(),
        };
        self.configurations.dialog = Some(draft);
    }
    pub(super) fn configuration_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.configurations.dialog.take() else {
            return;
        };
        let other = |draft: &Draft| {
            let other = self.stored(draft.number).map(|c| c.name.clone());
            other.filter(|_| draft.old != Some(draft.number))
        };
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut done = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        egui::Modal::new("window configuration".into()).show(ctx, |ui| {
            ui.set_width(360.);
            ui.heading(match draft.old {
                Some(_) => "Edit Window Configuration",
                None => "New Window Configuration",
            });
            ui.horizontal(|ui| {
                ui.label("Number:");
                let range = 1..=MOST_CONFIGURATIONS;
                ui.add(egui::DragValue::new(&mut draft.number).range(range));
                ui.label("Name:");
                let edit = egui::TextEdit::singleline(&mut draft.name).desired_width(190.);
                let edit = ui.add(edit);
                edit_dialogs::first(ui, &edit);
            });
            if let Some(other) = other(&draft) {
                let text = format!("It takes the place of {other}");
                ui.colored_label(skin::YELLOW, text);
            }
            ui.separator();
            for (on, (_, name)) in draft.parts.iter_mut().zip(PARTS) {
                ui.checkbox(on, name);
            }
            ui.separator();
            ui.label("Comments:");
            let edit = egui::TextEdit::multiline(&mut draft.comments);
            let edit = ui.add(edit.desired_rows(2).desired_width(350.));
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
        let gone = other(&draft).map(|_| draft.number);
        let named = gone == draft.warned || gone.is_none();
        draft.warned = gone;
        if done && !named {
            draft.error = "Press OK again to replace it".into();
        } else if done {
            match self.finish_configuration(ctx, &draft) {
                Ok(()) => return,
                Err(e) => draft.error = e.to_string(),
            }
        }
        self.configurations.dialog = Some(draft);
    }
    fn finish_configuration(&mut self, ctx: &egui::Context, draft: &Draft) -> Result<()> {
        if !draft.parts.contains(&true) {
            return Err("choose what it is to store".into());
        }
        let was = draft.old.and_then(|n| self.stored(n));
        let was = was.map(|c| c.parts.clone()).unwrap_or_default();
        let mut parts = seen(self.windows_now(ctx));
        // What was stored already stays as it was, until it is updated.
        parts.extend(was);
        let on = |name: &str| {
            PARTS
                .iter()
                .zip(draft.parts)
                .any(|(p, on)| p.0 == name && on)
        };
        parts.retain(|name, _| on(name));
        let new = Configuration {
            number: draft.number,
            name: draft.name.trim().to_owned(),
            comments: draft.comments.clone(),
            parts,
        };
        self.put_configuration("Stored a window configuration", new, draft.old)
    }
    /// The commands of the Window menu.
    pub(super) fn configuration_menu(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.doc else {
            ui.add_enabled(false, egui::Button::new("Configurations"));
            return;
        };
        let all = doc.grouping.configurations.iter();
        let all = all.map(|c| (c.number, c.name.clone())).collect::<Vec<_>>();
        let active = self.active_configuration();
        ui.menu_button("Configurations", |ui| {
            let list = key_table::button(ui, "Window Configuration List", "Ctrl+Alt+J");
            if ui.add(list.selected(self.configurations.open)).clicked() {
                ui.close();
                self.turn_configurations();
            }
            if ui.button("New Configuration…").clicked() {
                ui.close();
                self.new_configuration();
            }
            let update = egui::Button::new("Update Active Configuration");
            if ui.add_enabled(active.is_some(), update).clicked() {
                ui.close();
                active
                    .into_iter()
                    .for_each(|n| self.configure(Ask::Update(n)));
            }
            menus::later(ui, &["Auto-Update Active Configuration"]);
            ui.separator();
            for (n, name) in all {
                let line = egui::Button::selectable(active == Some(n), format!("{n}: {name}"));
                if ui.add(line).clicked() {
                    ui.close();
                    self.configure(Ask::Recall(n));
                }
            }
        });
    }
    /// The floating list of them. Returns a key meant for the session.
    pub(super) fn configuration_list(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        if !self.configurations.open {
            return None;
        }
        let name = "Window Configurations";
        let shell = window::Shell {
            id: egui::Id::new(name),
            title: name,
            size: vec2(300., 240.),
            least: vec2(200., 120.),
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            egui::Frame::NONE.inner_margin(6).show(ui, |ui| {
                ui.add_enabled_ui(free, |ui| self.configuration_rows(ui));
            });
        });
        self.configurations.open = open;
        key
    }
    fn configuration_rows(&mut self, ui: &mut egui::Ui) {
        let active = self.active_configuration();
        let Some(doc) = &self.doc else { return };
        let own = &mut self.configurations;
        let all = doc.grouping.configurations.clone();
        let chosen = own.chosen.filter(|n| all.iter().any(|c| c.number == *n));
        let (mut ask, mut new, mut edit, mut clear) = (None, false, None, None);
        ui.menu_button("Options", |ui| {
            ui.checkbox(&mut own.comments, "Show Comments");
            ui.separator();
            new = ui.button("New Configuration…").clicked();
            let item = |ui: &mut egui::Ui, name: &str| {
                let press = ui.add_enabled(chosen.is_some(), egui::Button::new(name));
                chosen.filter(|_| press.clicked())
            };
            ask = item(ui, "Update").map(Ask::Update);
            edit = item(ui, "Edit…");
            clear = item(ui, "Clear").map(Some);
            let delete = egui::Button::new("Delete All");
            if ui.add_enabled(!all.is_empty(), delete).clicked() {
                clear = Some(None);
            }
            if new || ask.is_some() || edit.is_some() || clear.is_some() {
                ui.close();
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for one in &all {
                    let mark = if active == Some(one.number) {
                        "◆"
                    } else {
                        "  "
                    };
                    let name = format!("{mark} {}   {}", one.number, one.name);
                    let line = egui::Button::selectable(chosen == Some(one.number), name);
                    let press = ui
                        .add(line)
                        .on_hover_text("Click to recall · double-click to edit");
                    if press.double_clicked() {
                        edit = Some(one.number);
                    } else if press.clicked() {
                        ask = Some(Ask::Recall(one.number));
                    }
                    if own.comments && !one.comments.is_empty() {
                        ui.weak(&one.comments);
                    }
                }
            });
        ask.into_iter().for_each(|ask| self.configure(ask));
        if new {
            self.new_configuration();
        }
        if let Some(n) = edit {
            self.edit_configuration(n);
        }
        if let Some(which) = clear {
            self.drop_configurations(|own| which.is_some_and(|n| own != n));
        }
    }
}
