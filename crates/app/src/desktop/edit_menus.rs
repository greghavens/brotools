//! What the Edit and Clip menus hold, and the shortcuts of their commands.
use super::*;
use brotools_engine::{Moves, Snap};
use clip_effects::Edit as Effect;
use edits::{Command, Cut, Select};
use egui::{Key, Modifiers};
use gain_commands::Gain;
use linking::Ends;
use riding::to::{Shot, Which};
use special::Special;

/// A command that is listed in its place and not built yet.
fn later(ui: &mut egui::Ui, names: &[&str]) {
    for name in names {
        ui.add_enabled(false, egui::Button::new(*name));
    }
}
#[derive(Clone)]
pub(super) enum Do {
    Act(Action),
    Ask(fn(&mut Studio)),
    /// Copy automation alone, or cut it.
    Special(Moves, bool),
}
impl From<Command> for Do {
    fn from(command: Command) -> Self {
        Self::Act(Action::Command(command))
    }
}
impl From<Select> for Do {
    fn from(how: Select) -> Self {
        Self::Act(Action::Select(how))
    }
}
/// Collects the item that was clicked.
struct Picked(Option<Do>);
impl Picked {
    fn item(&mut self, ui: &mut egui::Ui, on: bool, name: &str, keys: &str, what: impl Into<Do>) {
        let button = key_table::button(ui, name, keys);
        if ui.add_enabled(on, button).clicked() {
            self.0 = Some(what.into());
            ui.close();
        }
    }
}
impl From<Action> for Do {
    fn from(action: Action) -> Self {
        Self::Act(action)
    }
}
impl From<fn(&mut Studio)> for Do {
    fn from(ask: fn(&mut Studio)) -> Self {
        Self::Ask(ask)
    }
}

/// The keys, and from which on they go on while they are held. The longer combinations come
/// first, or the short ones take them.
pub(super) fn edit_keys() -> (Vec<(Modifiers, Key, Do)>, usize) {
    let all = Modifiers::COMMAND;
    let (alt, shift) = (Modifiers::ALT, Modifiers::SHIFT);
    let ask = |f: fn(&mut Studio)| Do::Ask(f);
    let mut keys: Vec<(Modifiers, Key, Do)> = vec![
        (all | alt, Key::Z, Select::Restore.into()),
        (all | alt, Key::G, Command::Group.into()),
        (all | alt, Key::U, Command::Ungroup { all: false }.into()),
        (all | alt, Key::R, Command::Regroup.into()),
        (all | alt, Key::L, ask(Studio::ask_loop)),
        (all | shift, Key::R, ask(Studio::ask_names)),
        (
            alt | shift,
            Key::Num7,
            Command::Trim(Cut::StartToInsertion).into(),
        ),
        (
            alt | shift,
            Key::Num8,
            Command::Trim(Cut::EndToInsertion).into(),
        ),
        (alt | shift, Key::X, Do::Special(Moves::All, true)),
        (alt | shift, Key::Num3, Command::Consolidate.into()),
        (alt | shift, Key::ArrowUp, Command::ToMain.into()),
        (all, Key::H, Command::Heal.into()),
        (all, Key::L, Command::EditLock.into()),
        (all, Key::K, ask(|s| s.rolls.switch())),
        (all, Key::U, ask(Studio::open_strip)),
        (all, Key::Num0, Command::Quantize.into()),
        (all, Key::Num8, ask(Studio::open_detective)),
        (all | alt, Key::Num0, ask(Studio::quantize_now)),
        (
            alt,
            Key::Num0,
            ask(|s| s.open_midi_ops(Some(midi_ops::Page::Quantize))),
        ),
        (alt, Key::R, ask(Studio::ask_repeat)),
        (all, Key::P, ask(Studio::ask_for_print)),
        (
            alt,
            Key::P,
            ask(|s| s.open_midi_ops(Some(midi_ops::Page::Duration))),
        ),
        (
            alt,
            Key::T,
            ask(|s| s.open_midi_ops(Some(midi_ops::Page::Transpose))),
        ),
        (
            alt,
            Key::Y,
            ask(|s| s.open_midi_ops(Some(midi_ops::Page::Pick))),
        ),
    ];
    let start = start::START;
    let far = all | alt | start;
    if cfg!(target_os = "macos") {
        // Elsewhere the list has these for Tab to Transients too.
        let thin = ask(|s| s.snapshot(Shot::Thin, Which::Current));
        keys.push((all | alt, Key::T, thin));
    }
    // With Shift the key is another one on some systems.
    for key in [Key::Slash, Key::Questionmark] {
        keys.extend([(
            alt | shift,
            key,
            ask(|s| s.snapshot(Shot::Glide, Which::Enabled)),
        )]);
    }
    keys.extend([
        (
            all,
            Key::Slash,
            ask(|s| s.snapshot(Shot::Write, Which::Current)),
        ),
        (
            all | alt,
            Key::Slash,
            ask(|s| s.snapshot(Shot::Write, Which::Enabled)),
        ),
        (
            alt,
            Key::Slash,
            ask(|s| s.snapshot(Shot::Glide, Which::Current)),
        ),
    ]);
    // The guide's keys with Start, which is Control on a Mac.
    keys.extend([
        (far | shift, Key::Quote, Select::Double.into()),
        (far | shift, Key::L, Select::Halve.into()),
        (far | shift, Key::D, Do::Act(Action::Extend)),
        (far, Key::R, ask(|s| s.show.ruler_lines ^= true)),
        (far, Key::F, ask(|s| s.show.folder_lines ^= true)),
        (far, Key::K, ask(Studio::point_rolls)),
        (alt | start, Key::P, Select::RemoveTop.into()),
        (alt | start, Key::Semicolon, Select::RemoveBottom.into()),
        (alt | start, Key::L, Command::TimeLock.into()),
        (
            alt | start,
            Key::Comma,
            Command::Snap(Snap::Previous).into(),
        ),
        (alt | start, Key::Period, Command::Snap(Snap::Next).into()),
        (
            all | start,
            Key::R,
            Command::Trim(Cut::File(true, false)).into(),
        ),
        (
            all | start,
            Key::Y,
            Command::Trim(Cut::File(false, true)).into(),
        ),
        (
            all | start,
            Key::T,
            Command::Trim(Cut::File(true, true)).into(),
        ),
        (all | start, Key::P, ask(Studio::turn_dynamic)),
        (alt, Key::OpenBracket, ask(Studio::play_edit)),
        (alt, Key::CloseBracket, ask(Studio::play_timeline)),
        (alt | shift, Key::U, ask(Studio::fit_to_timeline)),
        (alt | shift, Key::Num5, ask(|s| s.time_to_edit(Ends::Both))),
        (alt | shift, Key::Num6, ask(|s| s.edit_to_time(Ends::Both))),
        (shift, Key::Slash, ask(Studio::turn_link)),
        (shift, Key::Questionmark, ask(Studio::turn_link)),
        (
            alt | start | shift,
            Key::Num0,
            ask(|s| s.edit_to_time(Ends::Start)),
        ),
        (
            all | start | shift,
            Key::Num0,
            ask(|s| s.edit_to_time(Ends::End)),
        ),
        (
            alt | start | shift,
            Key::O,
            ask(|s| s.time_to_edit(Ends::Start)),
        ),
        (
            all | start | shift,
            Key::O,
            ask(|s| s.time_to_edit(Ends::End)),
        ),
        (all | start, Key::S, Do::Act(Action::Save(true))),
        (all | start, Key::F, Command::Crossfade.into()),
        (all | start, Key::B, ask(Studio::clear_whole)),
        (all | start, Key::D, ask(|s| s.on_clips(Action::Duplicate))),
        (
            all | start | shift,
            Key::E,
            ask(|s| s.on_clips(Command::Silence.into())),
        ),
        (alt | start, Key::V, Command::ToMain.into()),
        (all | start, Key::C, ask(|s| s.copy_whole(false))),
        (all | start, Key::X, ask(|s| s.copy_whole(true))),
        (
            all | start,
            Key::V,
            Command::Special(Special::ToCurrent).into(),
        ),
        (start, Key::Equals, ask(|s| s.turn_midi_editor(false))),
        (alt | start, Key::Equals, ask(|s| s.turn_midi_editor(true))),
        (start, Key::Enter, ask(Studio::go_to_song_start)),
        (start | shift, Key::Enter, ask(Studio::extend_to_song_start)),
        (
            start | shift,
            Key::R,
            ask(|s| s.clip_list_do(clip_list::Do::Batch)),
        ),
        (far, Key::ArrowUp, ask(Studio::fit_tracks)),
        (far, Key::ArrowDown, ask(Studio::fit_tracks)),
    ]);
    keys.extend(gain_keys().map(|(key, what)| (start | shift, key, what)));
    // Held down, only the steps and nudges from here on go on.
    let once = keys.len();
    keys.extend([
        (
            far | shift,
            Key::P,
            Select::SameKind {
                down: false,
                extend: true,
            }
            .into(),
        ),
        (
            far | shift,
            Key::Semicolon,
            Select::SameKind {
                down: true,
                extend: true,
            }
            .into(),
        ),
        (
            far,
            Key::P,
            Select::SameKind {
                down: false,
                extend: false,
            }
            .into(),
        ),
        (
            far,
            Key::Semicolon,
            Select::SameKind {
                down: true,
                extend: false,
            }
            .into(),
        ),
        (far, Key::Quote, Select::Right.into()),
        (far, Key::L, Select::Left.into()),
        (start | shift, Key::P, Select::ExtendUp.into()),
        (start | shift, Key::Semicolon, Select::ExtendDown.into()),
        (start, Key::P, Select::Up.into()),
        (start, Key::Semicolon, Select::Down.into()),
        (start, Key::ArrowUp, ask(|s| s.step_heights(true))),
        (start, Key::ArrowDown, ask(|s| s.step_heights(false))),
        (
            all | start,
            Key::ArrowRight,
            ask(|s| s.step_views(true, false)),
        ),
        (
            all | start,
            Key::ArrowLeft,
            ask(|s| s.step_views(false, false)),
        ),
        (far, Key::ArrowRight, ask(|s| s.step_views(true, true))),
        (far, Key::ArrowLeft, ask(|s| s.step_views(false, true))),
    ]);
    keys.extend(gain_steps().map(|(key, what)| (start | shift, key, what)));
    (keys, once)
}

/// What the keys of clip gain do with Start and Shift.
fn gain_keys() -> [(Key, Do); 6] {
    [
        (Key::B, Command::ClearGain.into()),
        (Key::X, Do::Ask(|s| s.copy_gain(true))),
        (Key::C, Do::Ask(|s| s.copy_gain(false))),
        (Key::Minus, Do::Ask(|s| s.clip_show.gain_line ^= true)),
        (Key::Equals, Do::Ask(|s| s.clip_show.gain_info ^= true)),
        (Key::E, Command::Gain(Gain::Point).into()),
    ]
}
/// Those that go on while they are held.
fn gain_steps() -> [(Key, Do); 6] {
    let gain = |how| Do::from(Command::Gain(how));
    [
        (Key::ArrowUp, gain(Gain::Nudge(true))),
        (Key::ArrowDown, gain(Gain::Nudge(false))),
        // The guide has Minus and Plus for these as well, which show and hide.
        (Key::M, gain(Gain::Slide(false))),
        (Key::Comma, gain(Gain::Slide(false))),
        (Key::Period, gain(Gain::Slide(true))),
        (Key::Slash, gain(Gain::Slide(true))),
    ]
}
impl Studio {
    pub(super) fn perform(&mut self, what: Do) {
        match what {
            Do::Act(action) => self.action(action),
            Do::Ask(ask) => ask(self),
            Do::Special(what, cut) => {
                if let Err(e) = self.copy_special(what, cut) {
                    self.status = format!("Error · {e}");
                }
            }
        }
    }
    /// Copies clips, or all automation where a lane is selected, or cuts them. Clips take
    /// their automation along while that follows edits.
    pub(super) fn copy_whole(&mut self, cut: bool) {
        self.perform(match self.chosen_lane().is_some() {
            true => Do::Special(Moves::All, cut),
            false => Do::Act(Action::Copy(cut)),
        });
    }
    fn clear_whole(&mut self) {
        let all = Command::Special(Special::Clear(Moves::All));
        self.perform(match self.chosen_lane().is_some() {
            true => all.into(),
            false => Do::Act(self.deletion()),
        });
    }
    /// What there is for clips alone, and would change a selected lane by itself.
    fn on_clips(&mut self, action: Action) {
        match self.chosen_lane().is_some() {
            true => self.status = format!("Error · {}", lane_edit::CLIPS),
            false => self.action(action),
        }
    }
    fn go_to_song_start(&mut self) {
        let song = self.doc.as_ref().and_then(|d| d.song.as_ref());
        let at = song.map_or(0, |s| s.start);
        self.action(Action::Seek(at));
    }
    /// The next height of the lane in use, or of the tracks with the cursor or the
    /// selection.
    fn step_heights(&mut self, up: bool) {
        // With notes these keys are for notes.
        let notes = &self.editors.edit;
        if !notes.chosen.is_empty() {
            return;
        }
        if let Some((track, lane, _)) = self.chosen_lane()
            && self.auto_lanes.is_below(track, lane)
        {
            return self.do_lanes(track, auto_lanes::Do::Step(lane, up));
        }
        for i in self.selected_rows() {
            let high = self.heights.get(&i).copied().unwrap_or(tracks::MEDIUM);
            self.heights.insert(i, tracks::stepped(high, up));
        }
    }
    /// The next view of the selected tracks, or of every one.
    fn step_views(&mut self, later: bool, every: bool) {
        let rows = match (every, &self.doc) {
            (true, Some(doc)) => doc.rows().collect(),
            _ => self.selected_rows(),
        };
        for i in rows {
            self.do_lanes(i, auto_lanes::Do::NextView(later));
        }
    }
    pub(super) fn edit_menu(&mut self, ui: &mut egui::Ui) {
        let open = self.doc.is_some();
        let ranged = self.ranged();
        let any = self.selection.is_some() || ranged;
        let mut p = Picked(None);
        p.item(ui, open, "Undo", "Ctrl+Z", Action::Undo(false));
        p.item(ui, open, "Redo", "Ctrl+Shift+Z", Action::Undo(true));
        let last = Select::Restore;
        p.item(ui, open, "Restore Last Selection", "Ctrl+Alt+Z", last);
        ui.separator();
        p.item(ui, any, "Cut", "Ctrl+X", Action::Copy(true));
        p.item(ui, any, "Copy", "Ctrl+C", Action::Copy(false));
        p.item(ui, open, "Paste", "Ctrl+V", Action::Paste);
        p.item(ui, any, "Clear", "Ctrl+B", self.deletion());
        let kinds = [
            ("All Automation", Moves::All),
            ("Pan Automation", Moves::Pan),
        ];
        ui.menu_button("Cut Special", |ui| {
            for (name, what) in kinds {
                let keys = if what == Moves::All {
                    "Alt+Shift+X"
                } else {
                    ""
                };
                p.item(ui, any, name, keys, Do::Special(what, true));
            }
            later(ui, &["Plugin Automation"]);
            let cut = Do::Ask(|s| s.copy_gain(true));
            p.item(ui, any, "Cut Clip Gain", "", cut);
            p.item(
                ui,
                any,
                "Cut Clip Effects",
                "",
                Do::Ask(|s| s.copy_effects(true)),
            );
        });
        ui.menu_button("Copy Special", |ui| {
            for (name, what) in kinds {
                p.item(ui, any, name, "", Do::Special(what, false));
            }
            later(ui, &["Plugin Automation"]);
            let copy = Do::Ask(|s| s.copy_gain(false));
            p.item(ui, any, "Copy Clip Gain", "", copy);
            p.item(
                ui,
                any,
                "Copy Clip Effects",
                "",
                Do::Ask(|s| s.copy_effects(false)),
            );
        });
        ui.menu_button("Paste Special", |ui| {
            p.item(
                ui,
                any && self.effects.copied.is_some(),
                "Paste Clip Effects",
                "",
                Effect::Paste.command(),
            );
            let notes = self.clipboard.as_ref().is_some_and(|c| c.has_notes());
            let merge = Command::Special(Special::Merge);
            p.item(ui, open && notes, "Merge MIDI", "", merge);
            let markers = self
                .clipboard
                .as_ref()
                .is_some_and(|c| !c.markers().is_empty());
            p.item(
                ui,
                open && markers,
                "Merge Markers",
                "",
                Command::Special(Special::Markers),
            );
            let on = any && self.holds_curves();
            let on = on || ranged && (self.holds_tune() || self.holds_points());
            let fill = Command::Special(Special::Paste { fill: true });
            p.item(ui, on, "Repeat to Fill Selection", "", fill);
            let on = self.holds_points() && self.chosen_lane().is_some();
            let current = Command::Special(Special::ToCurrent);
            p.item(ui, on, "To Current Automation Type", "", current);
        });
        ui.menu_button("Clear Special", |ui| {
            for (name, what) in kinds {
                p.item(ui, any, name, "", Command::Special(Special::Clear(what)));
            }
            later(ui, &["Plugin Automation"]);
            p.item(ui, any, "Clear Clip Gain", "", Command::ClearGain);
            p.item(ui, any, "Clear Clip Effects", "", Effect::Clear.command());
        });
        ui.separator();
        p.item(ui, open, "Select All", "Ctrl+A", Do::Ask(Self::select_all));
        ui.menu_button("Selection", |ui| {
            let apart = open && self.split.is_some();
            p.item(ui, open, "Play Edit", "Alt+[", Do::Ask(Self::play_edit));
            let play = Do::Ask(Self::play_timeline);
            p.item(ui, open, "Play Timeline", "Alt+]", play);
            let name = "Change Timeline to Match Edit";
            let ask = Do::Ask(|s| s.time_to_edit(Ends::Both));
            p.item(ui, apart, name, "Alt+Shift+5", ask);
            let name = "Change Edit to Match Timeline";
            let ask = Do::Ask(|s| s.edit_to_time(Ends::Both));
            p.item(ui, apart, name, "Alt+Shift+6", ask);
            ui.separator();
            p.item(ui, any, "Double Selection", "", Select::Double);
            p.item(ui, any, "Halve Selection", "", Select::Halve);
            let extend = Action::Extend;
            p.item(ui, any, "Duplicate and Extend Selection", "", extend);
            p.item(ui, any, "Move Edit Left", "", Select::Left);
            p.item(ui, any, "Move Edit Right", "", Select::Right);
            ui.separator();
            for (name, how) in [
                ("Move Edit Up", Select::Up),
                ("Move Edit Down", Select::Down),
                ("Extend Edit Up", Select::ExtendUp),
                ("Extend Edit Down", Select::ExtendDown),
                ("Remove Edit From Top", Select::RemoveTop),
                ("Remove Edit From Bottom", Select::RemoveBottom),
            ] {
                p.item(ui, open, name, "", how);
            }
        });
        ui.separator();
        p.item(ui, any, "Duplicate", "Ctrl+D", Action::Duplicate);
        p.item(ui, any, "Repeat…", "Alt+R", Do::Ask(Self::ask_repeat));
        p.item(ui, any, "Shift…", "", Do::Ask(Self::ask_shift));
        p.item(ui, any, "Space Clips…", "", Do::Ask(Self::ask_space));
        p.item(ui, ranged, "Insert Silence", "", Command::Silence);
        ui.menu_button("Snap To", |ui| {
            p.item(ui, any, "Next", "", Command::Snap(Snap::Next));
            p.item(ui, any, "Previous", "", Command::Snap(Snap::Previous));
        });
        ui.separator();
        ui.menu_button("Trim Clip", |ui| {
            for (on, name, keys, cut) in [
                (ranged, "To Selection", "", Cut::ToSelection),
                (
                    open,
                    "Start To Insertion",
                    "Alt+Shift+7",
                    Cut::StartToInsertion,
                ),
                (open, "End To Insertion", "Alt+Shift+8", Cut::EndToInsertion),
                (
                    ranged,
                    "Start To Fill Selection",
                    "",
                    Cut::Fill(true, false),
                ),
                (ranged, "End To Fill Selection", "", Cut::Fill(false, true)),
                (ranged, "To Fill Selection", "", Cut::Fill(true, true)),
                (any, "To File Start", "", Cut::File(true, false)),
                (any, "To File End", "", Cut::File(false, true)),
                (any, "To File Boundaries", "", Cut::File(true, true)),
            ] {
                p.item(ui, on, name, keys, Command::Trim(cut));
            }
        });
        ui.menu_button("Separate Clip", |ui| {
            p.item(ui, open, "At Selection", "Ctrl+E", self.separation());
            p.item(ui, ranged, "On Grid…", "", Do::Ask(Self::ask_grid));
            let ask = Do::Ask(Self::ask_transients);
            p.item(ui, any, "At Transients…", "", ask);
        });
        p.item(ui, ranged, "Heal Separation", "Ctrl+H", Command::Heal);
        let whole = Command::Consolidate;
        p.item(ui, any, "Consolidate Clip", "Alt+Shift+3", whole);
        p.item(ui, any, "Mute Clips", "Ctrl+M", Action::ToggleClipMute);
        ui.menu_button("Copy Selection To", |ui| {
            p.item(ui, any, "Main Playlist", "Alt+Shift+Up", Command::ToMain);
            later(ui, &["New Playlist", "Duplicate Playlist"]);
        });
        ui.separator();
        p.item(
            ui,
            any,
            "Strip Silence",
            "Ctrl+U",
            Do::Ask(Self::open_strip),
        );
        let fits = self.split.is_some() && self.timeline_range().is_some();
        let fits = fits && any && !self.in_lane();
        ui.menu_button("TCE Edit to", |ui| {
            let fit = Do::Ask(Self::fit_to_timeline);
            p.item(ui, fits, "Timeline Selection", "Alt+Shift+U", fit);
        });
        ui.menu_button("Automation", |ui| {
            p.item(ui, open, "Copy to Send…", "", Do::Ask(Self::ask_copy_send));
            let lane = self.chosen_lane().is_some();
            let thin = Do::Ask(|s| s.snapshot(Shot::Thin, Which::Current));
            p.item(ui, lane && ranged, "Thin", "", thin);
            p.item(ui, any, "Thin All", "", Command::Special(Special::Thin));
            ui.separator();
            let write = Do::Ask(|s| s.snapshot(Shot::Write, Which::Current));
            p.item(ui, lane, "Write to Current", "Ctrl+/", write);
            let write = Do::Ask(|s| s.snapshot(Shot::Write, Which::Enabled));
            p.item(ui, open, "Write to All Enabled", "Ctrl+Alt+/", write);
            let trim = Do::Ask(|s| s.snapshot(Shot::Trim, Which::Current));
            p.item(ui, lane && ranged, "Trim to Current", "", trim);
            let trim = Do::Ask(|s| s.snapshot(Shot::Trim, Which::Enabled));
            p.item(ui, ranged, "Trim to All Enabled", "", trim);
            let glide = Do::Ask(|s| s.snapshot(Shot::Glide, Which::Current));
            p.item(ui, lane && ranged, "Glide to Current", "Alt+/", glide);
            let glide = Do::Ask(|s| s.snapshot(Shot::Glide, Which::Enabled));
            p.item(ui, any, "Glide to All Enabled", "Alt+Shift+/", glide);
            let glide = Do::Ask(|s| s.snapshot(Shot::Glide, Which::Pans));
            p.item(ui, any, "Glide Pan Only", "", glide);
            ui.separator();
            for (name, how) in [
                (
                    "Convert Clip Gain to Volume Automation",
                    Gain::ToVolume(false),
                ),
                ("Convert Volume to Clip Gain", Gain::ToClips(false)),
                (
                    "Coalesce Clip Gain to Volume Automation",
                    Gain::ToVolume(true),
                ),
                ("Coalesce Volume to Clip Gain", Gain::ToClips(true)),
            ] {
                p.item(ui, any, name, "", Command::Gain(how));
            }
        });
        ui.menu_button("Fades", |ui| {
            p.item(
                ui,
                self.selection.is_some(),
                "Crossfade…",
                "",
                Do::Ask(Studio::ask_crossfade),
            );
            ui.separator();
            for (batch, label) in [(false, "Create"), (true, "Create on Track")] {
                for (shape, name) in usual::SHAPES {
                    let on = self.selection.is_some();
                    p.item(
                        ui,
                        on,
                        &format!("{label}, {name}"),
                        "",
                        Action::Crossfade {
                            batch,
                            shape,
                            outgoing: None,
                        },
                    );
                }
            }
        });
        if let Some(what) = p.0 {
            self.perform(what);
        }
    }
    pub(super) fn clip_menu(&mut self, ui: &mut egui::Ui) {
        let open = self.doc.is_some();
        let any = self.selection.is_some() || self.ranged();
        let mut p = Picked(None);
        p.item(ui, any, board::COPY_MIDI, "", Do::Ask(Self::ask_copy_midi));
        p.item(ui, any, "Mute/Unmute", "Ctrl+M", Action::ToggleClipMute);
        p.item(ui, any, "Edit Lock/Unlock", "Ctrl+L", Command::EditLock);
        p.item(ui, any, "Time Lock/Unlock", "", Command::TimeLock);
        let (by, start) = (self.nudge_value(), key_table::start_name());
        for (name, sign, earlier) in [
            ("Nudge Contents Earlier", "+", true),
            ("Nudge Contents Later", "-", false),
        ] {
            let keys = format!("{start}+Num {sign}");
            p.item(ui, any, name, &keys, Command::Slip(by, earlier));
        }
        p.item(ui, any, "Send to Back", "", Command::Front(false));
        p.item(ui, any, "Bring to Front", "", Command::Front(true));
        ui.separator();
        p.item(ui, any, "Group", "Ctrl+Alt+G", Command::Group);
        let one = Command::Ungroup { all: false };
        p.item(ui, any, "Ungroup", "Ctrl+Alt+U", one);
        p.item(ui, any, "Ungroup All", "", Command::Ungroup { all: true });
        p.item(ui, any, "Regroup", "Ctrl+Alt+R", Command::Regroup);
        ui.separator();
        p.item(ui, any, "Loop…", "Ctrl+Alt+L", Do::Ask(Self::ask_loop));
        p.item(ui, any, "Unloop…", "", Do::Ask(Self::ask_unloop));
        ui.separator();
        p.item(ui, any, "Rename…", "Ctrl+Shift+R", Do::Ask(Self::ask_names));
        p.item(ui, open, "Identify Sync Point", "", Command::Sync);
        p.item(ui, any, "Remove Sync Point", "", Command::Unsync);
        p.item(ui, any, "Quantize to Grid", "Ctrl+0", Command::Quantize);
        p.item(
            ui,
            any,
            "Elastic Properties…",
            "",
            Do::Ask(Self::ask_elastic),
        );
        p.item(
            ui,
            self.selection.is_some(),
            "Match Alternates…",
            "",
            Do::Ask(Self::ask_alternates),
        );
        p.item(
            ui,
            self.selection.is_some(),
            "Matching Field Recorder Channels…",
            "",
            Do::Ask(Self::ask_field),
        );
        ui.menu_button("Clip Effects", |ui| {
            p.item(
                ui,
                any,
                "Edit Clip Effects…",
                "",
                Do::Ask(Self::ask_effects),
            );
            p.item(
                ui,
                any,
                "Bypass/Unbypass Clip Effects",
                "",
                Effect::Bypass.command(),
            );
            p.item(
                ui,
                any,
                "Copy Clip Effects",
                "",
                Do::Ask(|s| s.copy_effects(false)),
            );
            p.item(
                ui,
                any && self.effects.copied.is_some(),
                "Paste Clip Effects",
                "",
                Effect::Paste.command(),
            );
            p.item(ui, any, "Clear Clip Effects", "", Effect::Clear.command());
            p.item(ui, any, "Render Clip Effects", "", Effect::Render.command());
        });
        ui.menu_button("Clip Gain", |ui| {
            p.item(ui, any, "Clear Clip Gain", "", Command::ClearGain);
            let copy = Do::Ask(|s| s.copy_gain(false));
            p.item(ui, any, "Copy Clip Gain", "", copy);
            let bypass = "Bypass/Unbypass Clip Gain";
            p.item(ui, any, bypass, "", Command::Gain(Gain::Bypass));
            p.item(ui, any, "Render Clip Gain", "", Command::Gain(Gain::Render));
            let line = match self.clip_show.gain_line {
                true => "Hide Clip Gain Line",
                false => "Show Clip Gain Line",
            };
            if ui.button(line).clicked() {
                ui.close();
                self.clip_show.gain_line ^= true;
            }
        });
        if let Some(what) = p.0 {
            self.perform(what);
        }
    }

    /// Runs the command of a pressed shortcut.
    pub(super) fn edit_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        let (mut keys, once) = edit_keys();
        // A quick press can be over before the frame is, so what counts is what
        // was held with the key. Exact, or a longer combination matches too.
        let hit = ctx.input_mut(|i| {
            let mut hit = None;
            i.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                let same = |k: &(Modifiers, Key, Do)| k.1 == *key && start::exact(*modifiers, k.0);
                if hit.is_none() {
                    hit = keys.iter().position(same).map(|n| (n, *repeat && n < once));
                    return hit.is_none();
                }
                true
            });
            hit.map(|(n, held)| (keys.swap_remove(n).2, held))
        });
        let Some((what, held)) = hit else {
            return false;
        };
        if self.doc.is_some() && !held {
            self.perform(what);
            self.show_copied(ctx);
        }
        true
    }
}
