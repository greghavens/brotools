//! The Preferences window, and the file that keeps what is chosen there for
//! the next start. A page opens once one of its settings does something.
use super::*;
use serde_json::{Value, value::RawValue};
use skin::*;
use std::collections::BTreeMap;
use std::path::Path;
use usual::Usual;
use zoom_toggle::{Choices, SIZE};

/// Incoming curve, batch scope and optional independent outgoing curve.
/// Preserve the original two-element preset when the curves are linked.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct FadePreset(
    pub brotools_engine::FadeShape,
    pub bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub  Option<brotools_engine::FadeShape>,
);

const MAX_PRESET: u64 = 256 * 1024;

pub(super) fn save_preset(path: &Path, preset: &impl serde::Serialize) -> Result<()> {
    use std::io::Write;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Err("Use a .json file name for the preset".into());
    }
    let bytes = serde_json::to_vec_pretty(preset)?;
    if bytes.len() as u64 > MAX_PRESET {
        return Err("Preset exceeds 256 KiB".into());
    }
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("No preset folder")?)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    Ok(())
}

pub(super) fn load_preset<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    use std::io::Read;
    if !path.is_file() {
        return Err("Choose a preset file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_PRESET + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PRESET {
        return Err("Preset exceeds 256 KiB".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) fn preset_files<T: serde::Serialize + serde::de::DeserializeOwned>(
    ui: &mut egui::Ui,
    name: &str,
    current: impl FnOnce() -> T,
    status: &mut String,
) -> Option<T> {
    let file = || FileDialog::new().add_filter(name, &["json"]);
    ui.horizontal(|ui| {
        if ui.button("Save New…").clicked() {
            let mut path = file().set_file_name(format!("{name}.json")).save_file()?;
            if path.extension().is_none() {
                path.set_extension("json");
            }
            *status = match save_preset(&path, &current()) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(e) => format!("Cannot save {name} · {e}"),
            };
        }
        if ui.button("Load Preset…").clicked() {
            let path = file().pick_file()?;
            match load_preset(&path) {
                Ok(p) => {
                    *status = format!("Loaded {}", path.display());
                    return Some(p);
                }
                Err(e) => *status = format!("Cannot load {name} · {e}"),
            }
        }
        None
    })
    .inner
}

pub(super) fn preset_buttons(ui: &mut egui::Ui, occupied: [bool; 5]) -> Option<(usize, bool)> {
    use egui::Key;
    let mut choice = None;
    let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5];
    ui.horizontal(|ui| {
        ui.label("Presets");
        for (i, key) in keys.into_iter().enumerate() {
            let help = if occupied[i] {
                "Recall · Ctrl-click to replace"
            } else {
                "Empty · Ctrl-click to save"
            };
            if ui.button((i + 1).to_string()).on_hover_text(help).clicked() {
                choice = Some((i, start::pressed_with(ui.ctx()).command));
            }
            let shortcut = ui.input_mut(|s| {
                let mut recall = false;
                s.events.retain(|e| {
                    if let egui::Event::Key {
                        key: k,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } = e
                        && *k == key
                        && start::exact(*modifiers, start::START)
                    {
                        recall |= !repeat;
                        return false;
                    }
                    true
                });
                recall
            });
            if shortcut {
                choice = Some((i, false));
            }
        }
    });
    choice
}
const FILE: &str = "preferences.json";
pub(super) const FOLLOWS: &str = "Insertion Follows Playback";
pub(super) const SEND_METERS: &str = "Show Send Assignment Level Meter";
const DEVICES: &str = "playback_engine";
const SENDS: &str = "show_send_assignment_level_meter";
const LOCK_PERCENT: &str = "shuttle_lock_percent";
const KEYPAD: &str = "numeric_keypad_mode";
const APART: &str = "separate_play_and_stop_keys";
const KEYS: &str = "keyboard_shortcuts";
const DYNAMIC: &str = "dynamic_transport";
const JUMP: &str = "dynamic_follows_during_playback";
const MARKER: &str = "play_start_marker_follows_selection";
const SCRIPTS: &str = "answer_scripts";
const DISARMS: &str = "disable_input_when_disarming_track";
const MUTES: &str = "mute_record_armed_tracks_while_stopped";
const AUTO_NAME: &str = "auto_name_memory_locations";
const DEFAULT_MARKER: &str = "default_to_marker";
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LocationOptions {
    pub auto: bool,
    pub marker: bool,
}
impl Default for LocationOptions {
    fn default() -> Self {
        Self {
            auto: true,
            marker: true,
        }
    }
}
const POINTS: &str = "double_click_selects_automation_breakpoints";
const DELAY_MODE: &str = "delay_compensation_time_mode";
const INSERTION: &str = "record_online_at_insertion";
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
    Display,
    Operation,
    #[default]
    Editing,
    Mixing,
    Metering,
    Processing,
    Midi,
}
/// The settings as they are being changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Draft {
    pub follows: bool,
    /// The Play Start Marker goes along with the selection.
    pub marker: bool,
    pub jump: bool,
    /// Disable "Input" When Disarming Track.
    pub disarms: bool,
    /// Mute Record-Armed Tracks While Stopped.
    pub mutes: bool,
    /// Other programs of this user can work on the session.
    pub scripts: bool,
    pub keypad: keypad::Choices,
    pub monitor: bool,
    pub send_meters: bool,
    /// Double-Click Selects Automation Breakpoints.
    pub points: bool,
    pub locations: LocationOptions,
    /// Record Online at Insertion/Selection.
    pub insertion: bool,
    /// Delays are shown in milliseconds, not samples.
    pub delay_ms: bool,
    pub zoom: Choices,
    pub usual: Usual,
    /// Of the session that is open.
    pub coding: Option<brotools_engine::Coding>,
}
#[derive(Default)]
pub(super) struct Preferences {
    pub match_rules: brotools_engine::MatchCriteria,
    pub recent: Vec<PathBuf>,
    pub libraries: Vec<(String, PathBuf)>,
    pub sound_tags: std::sync::Arc<BTreeMap<PathBuf, String>>,
    /// The cursor stays where playback stops, rather than going back to where
    /// it began.
    pub follows: bool,
    /// The Play Start Marker does not go along with the selection.
    pub stays: bool,
    pub jump: bool,
    pub filter: input_filter::Filter,
    pub rename: names::Slots,
    pub bounce: [Option<freeze::Preset>; 5],
    pub effects: [Option<brotools_engine::ClipEffects>; 5],
    pub crossfades: [Option<FadePreset>; 5],
    pub dynamic: bool,
    pub tool_lock: bool,
    pub compact_transport: bool,
    /// Taking a track out of record enable while stopped ends its Input Only.
    pub disarms: bool,
    /// Armed tracks are not heard while stopped, but for those in Input Only.
    pub mutes: bool,
    /// Other programs of this user can work on the session.
    pub scripts: bool,
    /// MIDI Input Monitoring Follows Selected Track.
    pub monitor: bool,
    /// Without Show Send Assignment Level Meter.
    pub bare_sends: bool,
    /// A double-click in a lane selects a clip, and not between two points.
    pub whole_clips: bool,
    pub locations: LocationOptions,
    /// An online recording begins at the insertion, and not once the code is there.
    pub insertion: bool,
    /// Delays are shown in milliseconds, not samples.
    pub delay_ms: bool,
    pub usual: Usual,
    /// The keys of the user's own.
    pub keys: Arc<key_table::Own>,
    pub page: Page,
    /// What the window opened with, and what it shows now.
    pub open: Option<(Draft, Draft)>,
    pub file: Option<PathBuf>,
}
impl Preferences {
    /// The devices that an earlier run has chosen. Without a file there are none. One
    /// that cannot be read may have named some.
    pub fn load_devices(&self, io: &mut audio_io::Setup) {
        let Some(file) = &self.file else { return };
        let all = match std::fs::read(file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => None,
            Ok(bytes) => serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(&bytes).ok(),
        };
        io.read(&match all.as_ref().map(|all| all.get(DEVICES)) {
            None => false.into(),
            Some(None) => Value::Null,
            Some(Some(own)) => serde_json::from_str(own.get()).unwrap_or(false.into()),
        });
    }
    /// Reads what an earlier run kept. What cannot be read stays as it is.
    pub fn load(&mut self, zoom: &mut Choices, thru_off: &mut bool, keypad: &mut keypad::Choices) {
        self.file = self.file.take().or_else(|| surfaces::settings(FILE).ok());
        let Some(Ok(bytes)) = self.file.as_ref().map(std::fs::read) else {
            return;
        };
        let saved = known(std::str::from_utf8(&bytes).unwrap_or_default(), 3);
        self.match_rules = serde_json::from_value(saved["editing"]["match_alternates"].clone())
            .unwrap_or_default();
        self.sound_tags = std::sync::Arc::new(
            serde_json::from_value(saved["workspace"]["tags"].clone()).unwrap_or_default(),
        );
        self.libraries.clear();
        for entry in saved["workspace"]["libraries"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Ok((name, path)) = serde_json::from_value::<(String, PathBuf)>(entry.clone())
                && path.is_absolute()
                && !name.trim().is_empty()
                && !self
                    .libraries
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case(&name))
            {
                self.libraries.push((name, path));
            }
        }
        self.recent = saved["dashboard"]["recent"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|path| path.as_str())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .take(12)
            .collect();
        let follows = &saved["operation"]["insertion_follows_playback"];
        self.follows = follows.as_bool().unwrap_or(self.follows);
        let marker = &saved["operation"][MARKER];
        self.stays = !marker.as_bool().unwrap_or(!self.stays);
        let own = |name: &str, now| saved["operation"][name].as_bool().unwrap_or(now);
        for (i, slot) in self.effects.iter_mut().enumerate() {
            let value = saved["clip_effects"][&(i + 1).to_string()].clone();
            *slot = serde_json::from_value::<brotools_engine::ClipEffects>(value)
                .ok()
                .filter(|fx| fx.validate().is_ok());
        }
        for (i, slot) in self.crossfades.iter_mut().enumerate() {
            *slot = serde_json::from_value(saved["crossfades"][&(i + 1).to_string()].clone()).ok();
        }
        for (i, slot) in self.bounce.iter_mut().enumerate() {
            *slot = serde_json::from_value(saved["bounce"][&(i + 1).to_string()].clone()).ok();
        }
        for (i, slot) in self.rename.iter_mut().enumerate() {
            let value = &saved["batch_rename"][&(i + 1).to_string()];
            *slot = serde_json::from_value::<names::Rule>(value.clone())
                .ok()
                .filter(|(how, _)| {
                    let n = &how.numbers;
                    (1..=9).contains(&n.places)
                        && n.start <= 99999
                        && (1..=999).contains(&n.step)
                        && how.extend.at <= 999
                        && n.at <= 999
                        && how.shorten.start <= 999
                        && how.shorten.end <= 999
                        && (1..=999).contains(&how.shorten.from)
                        && (1..=999).contains(&how.shorten.to)
                });
        }
        self.filter =
            input_filter::Filter::read(&saved["midi"]["input_filter"]).unwrap_or_default();
        self.jump = own(JUMP, self.jump);
        self.dynamic = own(DYNAMIC, self.dynamic);
        self.tool_lock = own("tool_keyboard_lock", self.tool_lock);
        self.compact_transport = own("compact_edit_transport", self.compact_transport);
        self.disarms = own(DISARMS, self.disarms);
        self.mutes = own(MUTES, self.mutes);
        self.scripts = own(SCRIPTS, self.scripts);
        let named = |m: &&(keypad::Mode, &str)| saved["operation"][KEYPAD] == m.1;
        if let Some(mode) = keypad::Mode::ALL.iter().find(named) {
            keypad.mode = mode.0;
        }
        if let Some(value) = saved["operation"][LOCK_PERCENT]
            .as_u64()
            .filter(|n| (50..=800).contains(n))
        {
            keypad.lock_percent = value as u16;
        }
        let apart = &saved["operation"][APART];
        keypad.apart = apart.as_bool().unwrap_or(keypad.apart);
        let monitor = &saved["midi"][MONITOR];
        self.monitor = monitor.as_bool().unwrap_or(self.monitor);
        let meters = &saved["metering"][SENDS];
        self.bare_sends = !meters.as_bool().unwrap_or(!self.bare_sends);
        *thru_off = !saved["midi"]["thru"].as_bool().unwrap_or(!*thru_off);
        let insertion = &saved["operation"][INSERTION];
        self.insertion = insertion.as_bool().unwrap_or(self.insertion);
        self.locations.auto = saved["editing"][AUTO_NAME]
            .as_bool()
            .unwrap_or(self.locations.auto);
        self.locations.marker = saved["editing"][DEFAULT_MARKER]
            .as_bool()
            .unwrap_or(self.locations.marker);
        let points = &saved["editing"][POINTS];
        self.whole_clips = !points.as_bool().unwrap_or(!self.whole_clips);
        match saved["mixing"][DELAY_MODE].as_str() {
            Some("milliseconds") => self.delay_ms = true,
            Some("samples") => self.delay_ms = false,
            _ => {}
        }
        if let Ok((keys, _)) = key_table::Own::read(saved["editing"][KEYS].clone()) {
            self.keys = Arc::new(keys);
        }
        self.usual.read(&saved);
        brotools_engine::hold_recordings(self.usual.cache << 20);
        zoom.read(&saved["editing"]["zoom_toggle"]);
    }
    /// Writes one setting, or those named of a group. The others stay as another running Bro Tools may
    /// have saved them. Leaves a file alone that is there and cannot be read.
    pub(super) fn save(&self, page: &str, name: &str, value: Value) -> Result<()> {
        self.change(|_| serde_json::json!({ page: { name: value } }))
    }
    /// The same for whatever is made of the newest file, in one go.
    fn change(&self, make: impl FnOnce(&Value) -> Value) -> Result<()> {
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
        surfaces::write(file, put(saved, &[], &make(&known(saved, 3)))?.as_bytes())
    }
}
impl Studio {
    pub(super) fn keep_preference(&mut self, page: &str, name: &str, value: Value) {
        if let Err(e) = self.preferences.save(page, name, value) {
            self.status = format!("Error · the preference is not saved for the next start: {e}");
        }
    }
    pub(super) fn location_options(&mut self, options: LocationOptions) {
        let previous = self.preferences.locations;
        self.preferences.locations = options;
        if previous.auto != options.auto {
            self.keep_preference("editing", AUTO_NAME, options.auto.into());
        }
        if previous.marker != options.marker {
            self.keep_preference("editing", DEFAULT_MARKER, options.marker.into());
        }
    }
    pub(super) fn keep_rename(&mut self, i: usize, rule: names::Rule) {
        self.keep_preference(
            "batch_rename",
            &(i + 1).to_string(),
            serde_json::json!(rule),
        );
        self.preferences.rename[i] = Some(rule);
    }
    pub(super) fn keep_match_rules(&mut self, rules: brotools_engine::MatchCriteria) {
        self.preferences.match_rules = rules;
        self.keep_preference("editing", "match_alternates", serde_json::json!(rules));
    }
    pub(super) fn keep_filter(&mut self, filter: input_filter::Filter) {
        self.preferences.filter = filter;
        self.inputs.take.filter = filter;
        self.keep_preference("midi", "input_filter", filter.write());
    }
    pub(super) fn set_expanded_transport(&mut self, on: bool) {
        self.preferences.compact_transport = !on;
        self.keep_preference("operation", "compact_edit_transport", (!on).into());
    }
    pub(super) fn keep_tool_lock(&mut self) {
        self.keep_preference(
            "operation",
            "tool_keyboard_lock",
            self.preferences.tool_lock.into(),
        );
    }
    pub(super) fn keep_dynamic(&mut self) {
        if self.preferences.dynamic != self.dynamic.on {
            self.preferences.dynamic = self.dynamic.on;
            self.keep_preference("operation", DYNAMIC, self.dynamic.on.into());
        }
    }
    pub(super) fn keep_keys(&mut self, keys: key_table::Own) {
        self.keep_preference("editing", KEYS, keys.write());
        self.preferences.keys = Arc::new(keys);
    }
    /// Keeps what the user has changed about the devices, and nothing else.
    pub(super) fn keep_devices(&mut self) {
        let Some(mut new) = self.io.changes() else {
            return;
        };
        let chosen = [("input", &self.io.input), ("output", &self.io.output)];
        let kept = self.preferences.change(|saved| {
            for (way, id) in chosen {
                // Channels alone belong to the device that they were chosen for.
                let same = saved[DEVICES][way]["device"].as_str() == id.as_deref();
                if let Some(all) = new.as_object_mut()
                    && !same
                    && all.get(way).is_some_and(|own| own.get("device").is_none())
                {
                    all.remove(way);
                }
            }
            serde_json::json!({ DEVICES: new })
        });
        if let Err(e) = kept {
            self.status = format!("Error · the devices are not saved for the next start: {e}");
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
    /// Whether the buttons of sends show levels.
    pub(super) fn meter_sends(&mut self, on: bool) {
        self.preferences.bare_sends = !on;
        self.keep_preference("metering", SENDS, on.into());
    }
    pub(super) fn open_preferences(&mut self) {
        // What was changed there and not confirmed stays.
        if self.preferences.open.is_some() && self.reveals() {
            return;
        }
        let now = Draft {
            follows: self.preferences.follows,
            marker: !self.preferences.stays,
            jump: self.preferences.jump,
            disarms: self.preferences.disarms,
            mutes: self.preferences.mutes,
            scripts: self.preferences.scripts,
            keypad: self.keypad.choices,
            monitor: self.preferences.monitor,
            send_meters: !self.preferences.bare_sends,
            points: !self.preferences.whole_clips,
            locations: self.preferences.locations,
            insertion: self.preferences.insertion,
            delay_ms: self.preferences.delay_ms,
            zoom: self.zooming.toggle.choices,
            usual: self.preferences.usual,
            coding: self.doc.as_ref().map(|d| d.grouping.coding),
        };
        self.preferences.open = Some((now, now));
    }
    fn take_preferences(&mut self, was: Draft, now: Draft) {
        // What was not touched here may have changed elsewhere since.
        if now.follows != was.follows {
            self.follow_playback(now.follows);
        }
        if now.jump != was.jump {
            self.preferences.jump = now.jump;
            self.keep_preference("operation", JUMP, now.jump.into());
        }
        if now.marker != was.marker {
            self.preferences.stays = !now.marker;
            self.keep_preference("operation", MARKER, now.marker.into());
        }
        if now.scripts != was.scripts {
            self.preferences.scripts = now.scripts;
            self.keep_preference("operation", SCRIPTS, now.scripts.into());
        }
        if now.disarms != was.disarms {
            self.preferences.disarms = now.disarms;
            self.keep_preference("operation", DISARMS, now.disarms.into());
        }
        if now.mutes != was.mutes {
            self.preferences.mutes = now.mutes;
            self.keep_preference("operation", MUTES, now.mutes.into());
        }
        if now.keypad.mode != was.keypad.mode {
            self.keypad.choices.mode = now.keypad.mode;
            let own = keypad::Mode::ALL.iter().find(|m| m.0 == now.keypad.mode);
            self.keep_preference("operation", KEYPAD, own.map(|m| m.1).into());
        }
        if now.keypad.lock_percent != was.keypad.lock_percent {
            let value = now.keypad.lock_percent.clamp(50, 800);
            self.keypad.choices.lock_percent = value;
            self.keep_preference("operation", LOCK_PERCENT, value.into());
        }
        if now.keypad.apart != was.keypad.apart {
            self.keypad.choices.apart = now.keypad.apart;
            self.keep_preference("operation", APART, now.keypad.apart.into());
        }
        if now.monitor != was.monitor {
            self.follow_selected(now.monitor);
        }
        if now.send_meters != was.send_meters {
            self.meter_sends(now.send_meters);
        }
        if now.insertion != was.insertion {
            self.preferences.insertion = now.insertion;
            self.keep_preference("operation", INSERTION, now.insertion.into());
        }
        if now.locations != was.locations {
            self.location_options(now.locations);
        }
        if now.points != was.points {
            self.preferences.whole_clips = !now.points;
            self.keep_preference("editing", POINTS, now.points.into());
        }
        if now.delay_ms != was.delay_ms {
            self.preferences.delay_ms = now.delay_ms;
            let unit = match now.delay_ms {
                true => "milliseconds",
                false => "samples",
            };
            self.keep_preference("mixing", DELAY_MODE, unit.into());
        }
        for ((page, name, new), old) in now.usual.written().into_iter().zip(was.usual.written()) {
            if new != old.2 {
                let mut one = Value::default();
                one[page][name] = new.clone();
                self.preferences.usual.read(&one);
                self.keep_preference(page, name, new);
            }
        }
        brotools_engine::hold_recordings(self.preferences.usual.cache << 20);
        self.follow_usual();
        if let Some(coding) = now.coding.filter(|_| now.coding != was.coding) {
            self.action(edits::Command::Coding(coding).into());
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
    /// Has the notes play that much later, from now on also where they play already.
    fn offset_notes(&mut self, later: i64) {
        self.pool.midi_offset = later;
        let Some(end) = self.doc.as_ref().and_then(|d| d.heard_end(later).ok()) else {
            return;
        };
        self.end = end;
        self.cycle.resize(end);
        // Points in a lane can lie behind the end.
        self.span = self.span.take().and_then(|s| {
            let own = s.range();
            if own.end <= end || s.lane().is_some() {
                return Some(s);
            }
            (own.start < end).then(|| tools::Span::over(s.tracks(), &(own.start..end)))
        });
        let part = self.part.take().map(|p| p.start..p.end.min(end));
        self.part = part.filter(|p| !p.is_empty());
        let past = |p: &Playback| p.ctrl.reached() >= end;
        if self.alone_is_over() {
            self.leave_off("Stopped");
        } else if self.playback.as_ref().is_some_and(past) {
            self.cursor = end;
            self.end_playback("End of session");
        }
        self.cursor = self.cursor.min(end);
        self.clamp_split(end);
        self.dynamic.at = self.dynamic.at.min(end);
        self.ears.stale();
        self.prepare_again();
    }
    /// Tells those who work by these preferences.
    pub(super) fn follow_usual(&mut self) {
        let usual = self.preferences.usual;
        brotools_engine::call_middle_c(usual.middle_c);
        self.pool.backups = usual.backups.into();
        // A take and a render keep to what they began with.
        let busy = self.tape.live.is_some() || self.recording.is_some() || self.rendering();
        let flags = (!usual.compensate_keys, !usual.compensate_inputs);
        let changed = !busy && (self.pool.raw_keys, self.pool.raw_inputs) != flags;
        if changed {
            (self.pool.raw_keys, self.pool.raw_inputs) = flags;
            self.ears.stale();
        }
        let later = i64::from(usual.midi_offset);
        if self.pool.midi_offset != later && !busy {
            self.offset_notes(later);
        } else if changed {
            self.prepare_again();
        }
        self.riding.usual = usual;
        self.meters.hold = usual.peaks;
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
            self.follow_scripts(ctx);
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
        ("Display", Some(Page::Display)),
        ("Operation", Some(Page::Operation)),
        ("Editing", Some(Page::Editing)),
        ("Mixing", Some(Page::Mixing)),
        ("Metering", Some(Page::Metering)),
        ("Processing", Some(Page::Processing)),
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
    draft.usual.page(ui, all, *page);
    match page {
        Page::Display => usual::coding(ui, all, &mut draft.coding),
        Page::Operation => {
            let head = at(40., 14., 16., 200.).left_center();
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, "Transport");
            let place = at(62., 14., 20., 530.);
            let name = "Timeline Insertion/Play Start Marker Follows Playback";
            check(ui, place, &mut draft.follows, name);
            keypad::page(ui, all, &mut draft.keypad);
            let place = at(82., 14., 20., 400.);
            check(ui, place, &mut draft.marker, dynamic::FOLLOWS);
            check(
                ui,
                at(262., 14., 20., 530.),
                &mut draft.jump,
                "Dynamic Transport Follows Timeline Selection During Playback",
            );
            let name = "Disable \"Input\" When Disarming Track (In \"Stop\")";
            check(ui, at(188., 14., 20., 400.), &mut draft.disarms, name);
            let name = "Mute Record-Armed Tracks While Stopped";
            check(ui, at(208., 14., 20., 400.), &mut draft.mutes, name);
            let place = at(382., 14., 20., 340.);
            check(ui, place, &mut draft.scripts, scripts::NAME);
            let head = at(186., 318., 16., 200.).left_center();
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, "Online Options");
            for (n, (name, on)) in [
                ("Record Online at Timecode Lock", false),
                ("Record Online at Insertion/Selection", true),
            ]
            .into_iter()
            .enumerate()
            {
                let place = at(208. + 22. * n as f32, 318., 20., 240.);
                let button = skin::Radio::new(draft.insertion == on, name);
                if edit_dialogs::left(ui, place, button).clicked() {
                    draft.insertion = on;
                }
            }
        }
        Page::Editing => {
            zoom_toggle::page(ui, all, &mut draft.zoom);
            let head = at(246., 14., 16., 130.).left_center();
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, "Automation");
            let name = "Double-Click Selects Automation Breakpoints";
            check(ui, at(244., 152., 20., 380.), &mut draft.points, name);
            let head = at(268., 14., 16., 130.).left_center();
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, "Memory Locations");
            check(
                ui,
                at(266., 152., 20., 380.),
                &mut draft.locations.auto,
                "Auto-Name Memory Locations When Playing",
            );
            check(
                ui,
                at(288., 152., 20., 380.),
                &mut draft.locations.marker,
                "Default To Marker",
            );
        }
        Page::Mixing => {
            let head = at(120., 14., 16., 262.).left_center();
            let name = "Coalesce Trim Automation";
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, name);
            for (n, (mode, name)) in usual::Coalesce::ALL.into_iter().enumerate() {
                let place = at(142. + 22. * n as f32, 14., 20., 262.);
                let button = skin::Radio::new(draft.usual.coalesce == mode, name);
                if edit_dialogs::left(ui, place, button).clicked() {
                    draft.usual.coalesce = mode;
                }
            }
            let head = at(220., 14., 16., 262.).left_center();
            let name = "Delay Compensation Time Mode";
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, name);
            for (n, (name, ms)) in [("Milliseconds", true), ("Samples", false)]
                .into_iter()
                .enumerate()
            {
                let place = at(242. + 22. * n as f32, 14., 20., 262.);
                let on = skin::Radio::new(draft.delay_ms == ms, name);
                if edit_dialogs::left(ui, place, on).clicked() {
                    draft.delay_ms = ms;
                }
            }
        }
        Page::Metering => {
            let head = at(40., 14., 16., 200.).left_center();
            text(ui, head, Align2::LEFT_CENTER, 11., HEAD, "Display");
            let place = at(64., 14., 20., 420.);
            check(ui, place, &mut draft.send_meters, SEND_METERS);
        }
        Page::Processing => {}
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
