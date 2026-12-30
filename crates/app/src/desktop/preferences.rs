//! The Preferences window, and the file that keeps what is chosen there for
//! the next start. A page opens once one of its settings does something.
use super::*;
use serde_json::{Value, value::RawValue};
use skin::*;
use std::collections::BTreeMap;
use std::path::Path;
use zoom_toggle::{Choices, SIZE};

const FILE: &str = "preferences.json";
pub(super) const FOLLOWS: &str = "Insertion Follows Playback";
const MONITOR: &str = "input_monitoring_follows_selected_track";

/// An object with its values as they are written, which may be more than can be
/// read here. Empty if it is nonsense.
fn members(text: &str) -> BTreeMap<String, Box<RawValue>> {
    serde_json::from_str(text).unwrap_or_default()
}
/// What can be read, so many objects deep. The rest is null.
fn known(text: &str, deep: usize) -> Value {
    if deep == 0 || !text.trim_start().starts_with('{') {
        return serde_json::from_str(text).unwrap_or_default();
    }
    let all = members(text).into_iter();
    all.map(|(name, own)| (name, known(own.get(), deep - 1)))
        .collect()
}
/// The text with one value set, or those of a group. All others stay as they
/// are written.
fn put(text: &str, path: &[&str], value: &Value) -> Result<String> {
    let Some((name, path)) = path.split_first() else {
        return match value.as_object() {
            Some(group) => {
                let each = |text: String, (name, value): (&String, _)| put(&text, &[name], value);
                group.iter().try_fold(text.to_owned(), each)
            }
            None => Ok(value.to_string()),
        };
    };
    let mut all = members(text);
    let new = put(all.get(*name).map_or("", |own| own.get()), path, value)?;
    all.insert((*name).to_owned(), RawValue::from_string(new)?);
    Ok(serde_json::to_string_pretty(&all)?)
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Page {
    Operation,
    #[default]
    Editing,
    Midi,
}
/// The settings as they are being changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Draft {
    pub follows: bool,
    pub winding: winding::Choices,
    pub monitor: bool,
    pub zoom: Choices,
}
#[derive(Default)]
pub(super) struct Preferences {
    /// The cursor stays where playback stops, rather than going back to where
    /// it began.
    pub follows: bool,
    pub winding: winding::Choices,
    /// MIDI Input Monitoring Follows Selected Track.
    pub monitor: bool,
    pub page: Page,
    /// What the window opened with, and what it shows now.
    pub open: Option<(Draft, Draft)>,
    pub file: Option<PathBuf>,
}
impl Preferences {
    /// Reads what an earlier run kept. What cannot be read stays as it is.
    pub fn load(&mut self, zoom: &mut Choices, thru_off: &mut bool) {
        self.file = self.file.take().or_else(|| surfaces::settings(FILE).ok());
        let Some(Ok(bytes)) = self.file.as_ref().map(std::fs::read) else {
            return;
        };
        let saved = known(std::str::from_utf8(&bytes).unwrap_or_default(), 3);
        let follows = &saved["operation"]["insertion_follows_playback"];
        self.follows = follows.as_bool().unwrap_or(self.follows);
        let latch = &saved["operation"]["latch_forward_rewind"];
        self.winding.latch = latch.as_bool().unwrap_or(self.winding.latch);
        let speed = &saved["operation"]["forward_rewind_percent"];
        let speed = speed.as_u64().and_then(|s| u32::try_from(s).ok());
        if let Some(speed) = speed.filter(|s| winding::SPEEDS.contains(s)) {
            self.winding.speed = speed;
        }
        let monitor = &saved["midi"][MONITOR];
        self.monitor = monitor.as_bool().unwrap_or(self.monitor);
        *thru_off = !saved["midi"]["thru"].as_bool().unwrap_or(!*thru_off);
        zoom.read(&saved["editing"]["zoom_toggle"]);
    }
    /// Writes one setting, or those named of a group. The others stay as another running Bro Tools may
    /// have saved them. Leaves a file alone that is there and cannot be read.
    fn save(&self, page: &str, name: &str, value: Value) -> Result<()> {
        let file: &Path = self.file.as_deref().ok_or("no settings folder")?;
        std::fs::create_dir_all(file.parent().ok_or("no settings folder")?)?;
        // Another one that saves right now comes first.
        let lock = std::fs::File::create(file.with_extension("lock"))?;
        lock.lock()?;
        let saved = match std::fs::read(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            read => read.unwrap_or_default(),
        };
        let saved = std::str::from_utf8(&saved).unwrap_or_default();
        surfaces::write(file, put(saved, &[page, name], &value)?.as_bytes())
    }
}
impl Studio {
    fn keep_preference(&mut self, page: &str, name: &str, value: Value) {
        if let Err(e) = self.preferences.save(page, name, value) {
            self.status = format!("Error · the preference is not saved for the next start: {e}");
        }
    }
    /// Whether the cursor stays where playback stops.
    pub(super) fn follow_playback(&mut self, on: bool) {
        self.preferences.follows = on;
        self.keep_preference("operation", "insertion_follows_playback", on.into());
    }
    /// Whether armed MIDI tracks sound with what is played.
    pub(super) fn choose_thru(&mut self, on: bool) {
        self.inputs.thru_off = !on;
        self.keep_preference("midi", "thru", on.into());
    }
    /// Whether the selected track of notes is heard without being armed.
    pub(super) fn follow_selected(&mut self, on: bool) {
        self.preferences.monitor = on;
        self.keep_preference("midi", MONITOR, on.into());
    }
    pub(super) fn open_preferences(&mut self) {
        let now = Draft {
            follows: self.preferences.follows,
            winding: self.preferences.winding,
            monitor: self.preferences.monitor,
            zoom: self.zooming.toggle.choices,
        };
        self.preferences.open = Some((now, now));
    }
    fn take_preferences(&mut self, was: Draft, now: Draft) {
        // What was not touched here may have changed elsewhere since.
        if now.follows != was.follows {
            self.follow_playback(now.follows);
        }
        if now.winding.latch != was.winding.latch {
            self.preferences.winding.latch = now.winding.latch;
            // Nor does a button that is down take over from the other way.
            self.end_winding();
            self.surfaces.winding = None;
            let latch = now.winding.latch.into();
            self.keep_preference("operation", "latch_forward_rewind", latch);
        }
        if now.winding.speed != was.winding.speed {
            self.preferences.winding.speed = now.winding.speed;
            let speed = now.winding.speed.into();
            self.keep_preference("operation", "forward_rewind_percent", speed);
        }
        if now.monitor != was.monitor {
            self.follow_selected(now.monitor);
        }
        if now.zoom != was.zoom {
            self.zooming.toggle.choices = now.zoom;
            let mut new = now.zoom.written();
            if let (Some(new), old) = (new.as_object_mut(), was.zoom.written()) {
                new.retain(|name, value| old[name.as_str()] != *value);
            }
            self.keep_preference("editing", "zoom_toggle", new);
        }
    }
    /// The Preferences window. Returns a key meant for the session.
    pub(super) fn preferences_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        let (was, mut now) = self.preferences.open?;
        let mut page = self.preferences.page;
        let shell = window::Shell {
            id: egui::Id::new("Preferences"),
            title: "Preferences",
            size: SIZE,
            least: SIZE,
        };
        let mut answer = None;
        let (open, key) = window::show(ctx, &shell, |ui| {
            answer = face(ui, &mut page, &mut now).or(answer);
        });
        self.preferences.page = page;
        self.preferences.open = (open && answer.is_none()).then_some((was, now));
        if answer == Some(true) {
            self.take_preferences(was, now);
        }
        key
    }
}

/// Returns true for OK and false for Cancel.
pub(super) fn face(ui: &mut egui::Ui, page: &mut Page, draft: &mut Draft) -> Option<bool> {
    let (all, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
    let at = |top: f32, left: f32, h: f32, w: f32| {
        Rect::from_min_size(all.min + vec2(left, top), vec2(w, h))
    };
    ui.painter().rect_filled(all, 0., FACE);
    ui.painter().rect_filled(at(0., 0., 28., SIZE.x), 0., BAR);
    for (n, (name, own)) in [
        ("Display", None),
        ("Operation", Some(Page::Operation)),
        ("Editing", Some(Page::Editing)),
        ("Mixing", None),
        ("Metering", None),
        ("Processing", None),
        ("MIDI", Some(Page::Midi)),
    ]
    .into_iter()
    .enumerate()
    {
        let place = at(5., 8. + n as f32 * 78., 18., 76.);
        let on = own == Some(*page);
        let look = Key::new(name, name).lit(on, toolbar::BLUE);
        let press = window::plate(ui, place, look.enabled(own.is_some()), name);
        if let Some(own) = own.filter(|_| press.clicked()) {
            *page = own;
        }
    }
    match page {
        Page::Operation => {
            let head = at(40., 14., 16., 200.).left_center();
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, "Transport");
            let place = at(64., 14., 20., 530.);
            let name = "Timeline Insertion/Play Start Marker Follows Playback";
            check(ui, place, &mut draft.follows, name);
            let place = at(88., 14., 20., 530.);
            check(ui, place, &mut draft.winding.latch, "Latch Forward/Rewind");
            let place = at(112., 14., 20., 130.);
            let name = "Custom FF/REW Speed";
            text(
                ui,
                place.left_center(),
                Align2::LEFT_CENTER,
                11.,
                HEAD,
                name,
            );
            let speed = egui::DragValue::new(&mut draft.winding.speed);
            let speed = speed.range(winding::SPEEDS).speed(10.).suffix(" %");
            ui.put(at(112., 144., 20., 70.), speed);
        }
        Page::Editing => zoom_toggle::page(ui, all, &mut draft.zoom),
        Page::Midi => {
            let name = "MIDI Input Monitoring Follows Selected Track";
            check(ui, at(44., 14., 20., 420.), &mut draft.monitor, name);
        }
    }
    let mut answer = None;
    for (left, word, yes) in [(376., "Cancel", false), (462., "OK", true)] {
        let place = at(SIZE.y - 34., left, 22., 80.);
        if window::plate(ui, place, Key::new(word, word), word).clicked() {
            answer = Some(yes);
        }
    }
    answer
}
/// A box to tick, with its name.
pub(super) fn check(ui: &mut egui::Ui, place: Rect, on: &mut bool, name: &str) {
    ui.put(place, |ui: &mut egui::Ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            // The box would have the color of the window.
            let seen = &mut ui.visuals_mut().widgets;
            for state in [&mut seen.inactive, &mut seen.hovered, &mut seen.active] {
                state.bg_fill = WELL;
                state.bg_stroke = Stroke::new(1_f32, LABEL.gamma_multiply(0.6));
            }
            ui.checkbox(on, name)
        })
        .inner
    });
}

#[cfg(test)]
#[path = "preferences_tests.rs"]
mod tests;
