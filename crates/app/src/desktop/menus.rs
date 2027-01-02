//! The menu bar. Every command keeps its usual menu, name and place.
use super::*;

/// Modifier for applying the clicked state across one display menu.
pub(super) fn all(press: &egui::Response) -> bool {
    press.clicked()
        && start::exact(
            window::click_keys(press),
            start::START | egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        )
}
pub(super) fn checks(ui: &mut egui::Ui, entries: &mut [(&mut bool, &str)]) -> Option<bool> {
    let mut whole = None;
    for (value, name) in entries.iter_mut() {
        let press = ui.checkbox(value, *name);
        if all(&press) {
            whole = Some(**value);
        }
    }
    if let Some(on) = whole {
        for (value, _) in entries {
            **value = on;
        }
    }
    whole
}

/// A command that is listed in its place and not built yet.
pub(super) fn later(ui: &mut egui::Ui, names: &[&str]) {
    for name in names {
        ui.add_enabled(false, egui::Button::new(*name));
    }
}

impl Studio {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let open = self.doc.is_some();
        let mut act = None;
        let mut item = |ui: &mut egui::Ui, on: bool, name: &str, keys: &str, action: Action| {
            let button = key_table::button(ui, name, keys);
            if ui.add_enabled(on, button).clicked() {
                act = Some(action);
                ui.close();
            }
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Dashboard…").clicked() {
                    self.dashboard.open = open;
                    if !open {
                        self.view = mix::View::Edit;
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(true, key_table::button(ui, "New…", "Ctrl+N"))
                    .clicked()
                {
                    ui.close();
                    self.new_session();
                }
                if ui
                    .add(key_table::button(ui, "Open Session…", "Ctrl+O"))
                    .clicked()
                {
                    ui.close();
                    self.open();
                }
                ui.separator();
                item(ui, open, "Save", "Ctrl+S", Action::Save(false));
                item(ui, open, "Save As…", "Ctrl+Shift+S", Action::Save(true));
                item(ui, open, "Save Copy In…", "", Action::RecoveryCopy);
                if ui
                    .add_enabled(
                        open && !self.unsaved && self.original.is_none(),
                        egui::Button::new("Revision History…"),
                    )
                    .clicked()
                {
                    ui.close();
                    self.open_revisions();
                }
                let template = egui::Button::new("Save As Template…");
                if ui.add_enabled(open, template).clicked() {
                    ui.close();
                    self.save_as_template();
                }
                if ui
                    .add_enabled(
                        self.revertible(),
                        egui::Button::new("Revert to Saved…").shortcut_text(""),
                    )
                    .clicked()
                {
                    ui.close();
                    self.dialog = Some(dialogs::Dialog::Revert);
                }
                ui.separator();
                item(ui, open, "Bounce Mix…", "Ctrl+Alt+B", Action::Bounce);
                let video = self
                    .doc
                    .as_ref()
                    .and_then(|d| d.video.as_ref())
                    .is_some_and(|v| !v.offline);
                if ui
                    .add_enabled(open && video, egui::Button::new("Bounce Movie…"))
                    .on_hover_text("New QuickTime movie with PNG frames and the stereo master mix")
                    .clicked()
                {
                    ui.close();
                    self.ask_movie_bounce();
                }
                ui.menu_button("Import", |ui| {
                    if ui
                        .add(key_table::button(ui, "Audio…", "Ctrl+Shift+I"))
                        .clicked()
                    {
                        ui.close();
                        self.import(false);
                    }
                    if ui.button("Audio at Original Time…").clicked() {
                        ui.close();
                        self.import(true);
                    }
                    let data = key_table::button(ui, "Session Data…", "Shift+Alt+I");
                    if ui.add_enabled(open, data).clicked() {
                        ui.close();
                        self.ask_session_data();
                    }
                    let video = key_table::button(ui, "Video…", "Ctrl+Alt+Shift+I");
                    if ui.add_enabled(open, video).clicked() {
                        ui.close();
                        self.ask_video();
                    }
                    if ui
                        .add_enabled(open, egui::Button::new("Optimized Movie…"))
                        .clicked()
                    {
                        ui.close();
                        self.ask_optimized_movie();
                    }
                });
                ui.menu_button("Export", |ui| {
                    if ui.button("Down Mixer…").clicked() {
                        ui.close();
                        self.downmix = Some(Box::default());
                    }
                    let export = egui::Button::new("PTX Session…");
                    if ui.add_enabled(open, export).clicked() {
                        ui.close();
                        self.ask_export();
                    }
                });
                let score = self.editors.open.iter().any(|e| e.score);
                let print = key_table::button(ui, "Print Score…", "Ctrl+P");
                if ui.add_enabled(score, print).clicked() {
                    ui.close();
                    self.ask_for_print();
                }
                // One window shares, opens and shows what the others do.
                for name in ["Share Session…", "Open Shared Session…"] {
                    if ui.button(name).clicked() {
                        ui.close();
                        self.shared.open = true;
                    }
                }
                self.midi_menu(ui);
                self.media_menu(ui);
                ui.separator();
                if ui.add(key_table::button(ui, "Exit", "Ctrl+Q")).clicked() {
                    self.give_up_wait();
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| self.edit_menu(ui));
            ui.menu_button("View", |ui| {
                ui.menu_button("Edit Window Views", |ui| {
                    checks(
                        ui,
                        &mut [
                            (&mut self.show.inserts, "Inserts A-E"),
                            (&mut self.show.more_inserts, "Inserts F-J"),
                            (&mut self.show.sends, "Sends A-E"),
                            (&mut self.show.more_sends, "Sends F-J"),
                            (&mut self.show.midi_properties, "Real-Time Properties"),
                            (&mut self.show.io, "I/O"),
                            (&mut self.show.color, "Track Color"),
                        ],
                    );
                });
                ui.menu_button("Mix Window Views", |ui| {
                    let show = &mut self.mixer_show;
                    checks(
                        ui,
                        &mut [
                            (&mut show.inserts, "Inserts A-E"),
                            (&mut show.more_inserts, "Inserts F-J"),
                            (&mut show.sends, "Sends A-E"),
                            (&mut show.more_sends, "Sends F-J"),
                            (&mut show.io, "I/O"),
                            (&mut show.delays, "Delay Compensation"),
                            (&mut show.saturation, "Mixer Saturation"),
                            (&mut show.faders, "Meters and Faders"),
                        ],
                    );
                });
                ui.menu_button("Expanded Sends", |ui| self.expanded_menu(ui));
                let narrow = egui::Button::new("Narrow Mix").selected(self.mixer_show.narrow);
                if ui
                    .add(narrow.shortcut_text(key_table::shown(ui.ctx(), "", "Ctrl+Alt+M")))
                    .clicked()
                {
                    ui.close();
                    self.mixer_show.narrow ^= true;
                }
                ui.menu_button("Rulers", |ui| {
                    checks(
                        ui,
                        &mut [
                            (&mut self.show.bars, "Bars|Beats"),
                            (&mut self.show.minutes, "Min:Secs"),
                            (&mut self.show.timecode, "Timecode"),
                            (&mut self.show.feet, "Feet+Frames"),
                            (&mut self.show.samples, "Samples"),
                            (&mut self.show.tempo, "Tempo"),
                            (&mut self.show.keys, "Key Signatures"),
                            (&mut self.show.chords, "Chords"),
                            (&mut self.show.meter, "Meter"),
                            (&mut self.show.markers, "Markers"),
                        ],
                    );
                });
                ui.menu_button("Marker Displays", |ui| {
                    checks(
                        ui,
                        &mut [
                            (&mut self.show.ruler_lines, "Ruler Lines"),
                            (&mut self.show.folder_lines, "Folder Lines"),
                        ],
                    );
                });
                ui.menu_button("Other Displays", |ui| {
                    ui.checkbox(&mut self.show.tracks, "Track List");
                    ui.checkbox(&mut self.show.clips, "Clip List");
                    let universe = egui::Button::new("Universe").selected(self.universe.open);
                    if ui
                        .add(universe.shortcut_text(key_table::shown(ui.ctx(), "", "Alt+7")))
                        .clicked()
                    {
                        ui.close();
                        self.universe.open ^= true;
                    }
                    let docked = self.dock_open();
                    let button = egui::Button::new("MIDI Editor").selected(docked);
                    if ui
                        .add_enabled(docked || self.midi_track().is_some(), button)
                        .clicked()
                    {
                        self.toggle_dock();
                        ui.close();
                    }
                    if ui.button("Clip Effects").clicked() {
                        ui.close();
                        self.ask_effects();
                    }
                });
                ui.menu_button("Clip", |ui| self.clip_shows(ui));
                ui.menu_button("Waveforms", |ui| self.waves_menu(ui));
                ui.menu_button("Transport", |ui| self.floats.parts.choices(ui));
            });
            ui.menu_button("Track", |ui| self.track_menu(ui));
            ui.menu_button("Clip", |ui| self.clip_menu(ui));
            ui.menu_button("Event", |ui| {
                let conductor = self.conductor();
                let can_change = open && !self.takes() && !self.waiting();
                if ui
                    .add_enabled(
                        can_change,
                        egui::Button::new("Conductor").selected(conductor),
                    )
                    .clicked()
                {
                    ui.close();
                    self.turn_conductor();
                }
                if ui
                    .add_enabled(can_change, egui::Button::new("Manual Tempo…"))
                    .clicked()
                {
                    ui.close();
                    self.open_manual();
                }
                if ui
                    .add_enabled(conductor, egui::Button::new("Tempo Operations…"))
                    .clicked()
                {
                    ui.close();
                    self.open_tempo();
                }
                for (chords, name) in [(false, "Key Signatures…"), (true, "Chord Symbols…")] {
                    if ui.add_enabled(open, egui::Button::new(name)).clicked() {
                        ui.close();
                        self.open_harmony(chords);
                    }
                }
                ui.menu_button("Time Operations", |ui| {
                    for (name, page) in [
                        ("Time Operations Window", None),
                        ("Change Meter…", Some(times::Page::Meter)),
                        ("Insert Time…", Some(times::Page::Insert)),
                        ("Cut Time…", Some(times::Page::Cut)),
                        ("Move Song Start…", Some(times::Page::Start)),
                    ] {
                        if ui.add_enabled(open, egui::Button::new(name)).clicked() {
                            ui.close();
                            self.open_times(page);
                        }
                    }
                });
                let instrument = self.midi_track();
                if ui
                    .add_enabled(
                        instrument.is_some(),
                        egui::Button::new("MIDI Real-Time Properties…"),
                    )
                    .clicked()
                {
                    self.editors.properties = instrument;
                    ui.close();
                }
                if ui
                    .add_enabled(
                        instrument.is_some(),
                        egui::Button::new("MIDI Playback Values…"),
                    )
                    .clicked()
                {
                    if let Some(track) = instrument {
                        self.preview_midi(track);
                    }
                    ui.close();
                }
                ui.menu_button("MIDI Operations", |ui| {
                    let mut item = |ui: &mut egui::Ui, name, keys, page| {
                        let button = key_table::button(ui, name, keys);
                        if ui.add_enabled(open, button).clicked() {
                            ui.close();
                            self.open_midi_ops(page);
                        }
                    };
                    item(ui, "MIDI Operations Window", "", None);
                    let quantize = Some(midi_ops::Page::Quantize);
                    item(ui, "Quantize…", "Alt+0", quantize);
                    for (name, page) in [
                        ("Restore Performance…", midi_ops::Page::Restore),
                        ("Flatten Performance…", midi_ops::Page::Flatten),
                    ] {
                        item(ui, name, "", Some(page));
                    }
                    for (name, keys, page) in [
                        ("Change Velocity…", "", midi_ops::Page::Velocity),
                        ("Change Duration…", "Alt+P", midi_ops::Page::Duration),
                        ("Transpose…", "Alt+T", midi_ops::Page::Transpose),
                    ] {
                        item(ui, name, keys, Some(page));
                    }
                    let pick = Some(midi_ops::Page::Pick);
                    item(ui, "Select/Split Notes…", "Alt+Y", pick);
                    item(ui, "Input Quantize…", "", Some(midi_ops::Page::Input));
                    item(ui, "Step Input…", "", Some(midi_ops::Page::Step));
                });
                let beats = key_table::button(ui, "Beat Detective", "Ctrl+8");
                if ui.add_enabled(open, beats).clicked() {
                    ui.close();
                    self.open_detective();
                }
                let identify = key_table::button(ui, "Identify Beat…", "Ctrl+I");
                if ui.add_enabled(conductor, identify).clicked() {
                    ui.close();
                    self.ask_beat();
                }
                if ui
                    .add_enabled(open, egui::Button::new("Renumber Bars…"))
                    .clicked()
                {
                    ui.close();
                    self.ask_number();
                }
                if ui
                    .add(key_table::button(ui, "All MIDI Notes Off", "Ctrl+Shift+."))
                    .clicked()
                {
                    ui.close();
                    self.notes_off();
                }
            });
            ui.menu_button("AudioSuite", |ui| {
                self.offline_commands(ui);
                ui.separator();
                if let Some(plugin) = audiosuite::choose(ui) {
                    self.open_audiosuite(plugin);
                }
            });
            ui.menu_button("Options", |ui| {
                let playing = self.playback.is_some() && !self.paused;
                self.cycle.controls(ui, self.end, self.cursor, playing);
                ui.checkbox(&mut self.meters.ahead, "Pre-Fader Metering");
                if ui
                    .checkbox(
                        &mut self.preferences.tool_lock,
                        "Edit/Tool Mode Keyboard Lock",
                    )
                    .changed()
                {
                    self.keep_tool_lock();
                }
                let mut on = !self.editing.apart;
                if ui.checkbox(&mut on, follow::NAME).changed() {
                    self.editing.apart = !on;
                }
                ui.menu_button("Solo Mode", |ui| {
                    self.solo_modes(ui);
                    ui.separator();
                    self.solo.choices(ui);
                });
                let still = self.tape.live.is_none();
                for (mode, name) in [
                    (live::Mode::Destructive, "Destructive Record"),
                    (live::Mode::Loop, "Loop Record"),
                    (live::Mode::Quick, "QuickPunch"),
                    (live::Mode::Track, "TrackPunch"),
                ] {
                    let mut on = self.tape.mode == mode;
                    let press = ui.add_enabled(still, egui::Checkbox::new(&mut on, name));
                    if press.changed() {
                        self.tape.mode = if on { mode } else { live::Mode::Normal };
                    }
                }
                ui.add_enabled(still,egui::Checkbox::new(&mut self.tape.guitar_next,"Store Guitar Settings on Next Take"))
                    .on_hover_text("Normal or Loop Record with one armed audio track. Store Bro Amp and native pedals in the session.");
                if self.tape.mode==live::Mode::Destructive {
                    ui.add_enabled(still,egui::Checkbox::new(&mut self.tape.retire_destructive,"Remove Redundant Take Files"))
                        .on_hover_text("After a successful destructive take, remove its separate raw copy only if the entire recording is in the combined file.");
                    ui.add_enabled(still,egui::Checkbox::new(&mut self.tape.follow_destructive,"Update Other Clips of Recording"))
                        .on_hover_text("Use the combined recording for matching editable clips in this session, including the Clip List.");
                }
                let on = self.rolls.on == [true; 2];
                let both = egui::Button::new("Pre/Post-Roll").selected(on);
                if ui
                    .add(both.shortcut_text(key_table::shown(ui.ctx(), "", "Ctrl+K")))
                    .clicked()
                {
                    self.rolls.switch();
                }
                let mut on = self.dynamic.on;
                if ui.checkbox(&mut on, "Dynamic Transport").changed() {
                    self.turn_dynamic();
                }
                let mut on = self.click.on;
                if ui.checkbox(&mut on, "Click").changed() {
                    self.turn_click();
                }
                let mut on = self.preferences.follows;
                if ui.checkbox(&mut on, preferences::FOLLOWS).changed() {
                    self.follow_playback(on);
                }
                let mut on = self.split.is_none();
                if ui.checkbox(&mut on, linking::NAME).changed() {
                    self.turn_link();
                }
                let mut on = !self.inputs.thru_off;
                if ui.checkbox(&mut on, "MIDI Thru").changed() {
                    self.choose_thru(on);
                }
                ui.menu_button("Edit Window Scrolling", |ui| {
                    let mut choice = self.scrolling.mode;
                    for (mode, name) in scrolling::Mode::ALL {
                        skin::radio_value(ui, &mut choice, mode, name);
                    }
                    if choice != self.scrolling.mode {
                        self.choose_scrolling(choice);
                    }
                });
                let mut on = self.doc.as_ref().is_none_or(Session::is_compensated);
                let tick = egui::Checkbox::new(&mut on, "Delay Compensation");
                if ui.add_enabled(open, tick).changed() {
                    self.action(edits::Command::Compensate(on).into());
                }
            });
            ui.menu_button("Setup", |ui| {
                if ui.button("Hardware…").clicked() {
                    ui.close();
                    self.open_hardware();
                }
                if ui.button("Playback Engine…").clicked() {
                    ui.close();
                    self.setup_open = true;
                    self.io.scan();
                }
                if ui.add_enabled(open, egui::Button::new("I/O…")).clicked() {
                    ui.close();
                    self.open_routes(routes::Page::Output);
                }
                let setup = egui::Button::new("Session").selected(self.setup.open);
                if ui
                    .add_enabled(
                        open,
                        setup.shortcut_text(key_table::shown(ui.ctx(), "", "Ctrl+2")),
                    )
                    .clicked()
                {
                    ui.close();
                    self.setup.open = self.turned(self.setup.open);
                }
                if ui
                    .add_enabled(open, egui::Button::new("Current Feet+Frames Position…"))
                    .clicked()
                {
                    ui.close();
                    self.ask_film_position();
                }
                ui.menu_button("MIDI", |ui| {
                    if ui.button("Input Devices…").clicked() {
                        ui.close();
                        self.inputs.open(ui.ctx());
                    }
                    if ui.button("Output Devices…").clicked() {
                        ui.close();
                        self.open_midi_out();
                    }
                    if ui.button("Input Filter…").clicked() {
                        ui.close();
                        self.inputs.filter_dialog = Some(self.inputs.take.filter);
                    }
                    if ui.button("MIDI Beat Clock…").clicked() {
                        ui.close();
                        self.open_midi_out();
                    }
                });
                if ui.button("Click/Countoff…").clicked() {
                    ui.close();
                    self.open_count();
                }
                if ui.button("Peripherals…").clicked() {
                    ui.close();
                    self.surfaces.open(ui.ctx());
                }
                let keys = format!("{}+Shift+K", key_table::start_name());
                let keys = key_table::shown_as(ui.ctx(), "Win+Shift+K", keys);
                let button = egui::Button::new("Keyboard Shortcuts…").shortcut_text(keys);
                if ui.add(button).clicked() {
                    ui.close();
                    self.open_keys();
                }
                let keys = key_table::shown(ui.ctx(), "Preferences", "");
                let button = egui::Button::new("Preferences…").shortcut_text(keys);
                if ui.add(button).clicked() {
                    ui.close();
                    self.open_preferences();
                }
            });
            ui.menu_button("Window", |ui| {
                if ui.button("Clip Effects").clicked() {
                    ui.close();
                    self.ask_effects();
                }
                if ui
                    .add(key_table::button(ui, "Session Search", "Win+Shift+S"))
                    .clicked()
                {
                    ui.close();
                    self.open_search();
                }
                let hidden = window::hides(ui.ctx());
                let hide = egui::Button::new("Hide All Floating Windows").selected(hidden);
                let held = egui::Modifiers::ALT | egui::Modifiers::COMMAND;
                let held = ui.ctx().format_modifiers(held);
                let start = if cfg!(target_os = "macos") {
                    "Ctrl"
                } else {
                    "Win"
                };
                let hide = hide.shortcut_text(key_table::shown_as(
                    ui.ctx(),
                    "Ctrl+Alt+Win+W",
                    format!("{held}+{start}+W"),
                ));
                let some = hidden || window::any_floats(ui.ctx());
                if ui.add_enabled(some, hide).clicked() {
                    ui.close();
                    window::turn_floats(ui.ctx());
                }
                self.configuration_menu(ui);
                ui.separator();
                for (view, name) in [(mix::View::Mix, "Mix"), (mix::View::Edit, "Edit")] {
                    let shown = self.view == view;
                    let button = egui::Button::new(name).selected(shown);
                    if ui
                        .add(button.shortcut_text(key_table::shown(ui.ctx(), "", "Ctrl+=")))
                        .clicked()
                    {
                        ui.close();
                        self.view = view;
                    }
                }
                let shown = self.editors.open.iter().any(|ed| ed.target);
                let midi = self.midi_track();
                let button = egui::Button::new("MIDI Editor")
                    .shortcut_text(key_table::shown_as(
                        ui.ctx(),
                        "Win+=",
                        format!("{}+=", key_table::start_name()),
                    ))
                    .selected(shown);
                if ui.add_enabled(midi.is_some(), button).clicked() {
                    ui.close();
                    if let Some(track) = midi {
                        self.open_midi_editor(track);
                    }
                }
                let keyboard = egui::Button::new("MIDI Keyboard")
                    .selected(self.inputs.keyboard.open)
                    .shortcut_text("Shift+K");
                if ui.add_enabled(open, keyboard).clicked() {
                    self.inputs.keyboard.open = !self.inputs.keyboard.open;
                    ui.close();
                    ui.ctx().request_repaint();
                }
                let list = egui::Button::new("MIDI Event List").selected(self.event_list.open);
                let list = list.shortcut_text(key_table::shown(ui.ctx(), "", "Alt+="));
                if ui.add_enabled(midi.is_some(), list).clicked() {
                    ui.close();
                    self.turn_event_list();
                }
                let shown = self.editors.open.iter().any(|e| e.score);
                let score = egui::Button::new("Score Editor")
                    .shortcut_text(key_table::shown_as(
                        ui.ctx(),
                        "Alt+Win+=",
                        format!("Alt+{}+=", key_table::start_name()),
                    ))
                    .selected(shown);
                if ui.add_enabled(midi.is_some(), score).clicked() {
                    ui.close();
                    midi.into_iter().for_each(|t| self.open_score_editor(t));
                }
                let guitar=egui::Button::new("Guitar").selected(self.rack.guitar);
                if ui.add_enabled(open,guitar).clicked(){
                    ui.close();
                    self.rack.guitar=self.turned(self.rack.guitar);
                }
                let shown = egui::Button::new("Surround").selected(self.surround.open);
                if ui.add_enabled(open, shown).clicked() {
                    ui.close();
                    match self.surround.open {
                        true => self.surround.open = self.turned(true),
                        false => self.open_surround(),
                    }
                }
                let transport = key_table::button(ui, "Transport", "");
                if ui.add(transport.selected(self.floats.transport)).clicked() {
                    ui.close();
                    self.floats.transport = self.turned(self.floats.transport);
                }
                if ui
                    .add_enabled(
                        open,
                        key_table::button(ui, "Memory Locations", "").selected(self.memory.open),
                    )
                    .clicked()
                {
                    ui.close();
                    self.turn_memory();
                }
                if ui
                    .add_enabled(open, egui::Button::new("Project Notes"))
                    .clicked()
                {
                    ui.close();
                    self.open_project_notes();
                }
                let files = egui::Button::new("Workspace").selected(self.workspace.open);
                if ui
                    .add(files.shortcut_text(key_table::shown(ui.ctx(), "", "Alt+;")))
                    .clicked()
                {
                    ui.close();
                    self.turn_workspace();
                }
                let counter = key_table::button(ui, "Big Counter", "");
                if ui.add(counter.selected(self.floats.counter)).clicked() {
                    ui.close();
                    self.floats.counter = self.turned(self.floats.counter);
                }
                let automation = egui::Button::new("Automation").selected(self.floats.automation);
                let keys = format!(
                    "{}+Num 4",
                    ui.ctx().format_modifiers(egui::Modifiers::COMMAND)
                );
                if ui
                    .add(automation.shortcut_text(key_table::shown(ui.ctx(), "Automation", &keys)))
                    .clicked()
                {
                    ui.close();
                    self.floats.automation = self.turned(self.floats.automation);
                }
                let undo = key_table::button(ui, "Undo History", "").selected(self.floats.undo);
                if ui.add(undo).clicked() {
                    ui.close();
                    self.floats.undo = self.turned(self.floats.undo);
                }
                let video = egui::Button::new("Video").selected(self.videos.open);
                let there = self.has_video();
                if ui
                    .add_enabled(
                        there,
                        video.shortcut_text(key_table::shown(ui.ctx(), "", "Ctrl+9")),
                    )
                    .clicked()
                {
                    ui.close();
                    self.videos.open = self.turned(self.videos.open);
                }
                if ui
                    .add_enabled(
                        there,
                        egui::Button::new("Video Universe").selected(self.videos.universe),
                    )
                    .clicked()
                {
                    self.videos.universe ^= true;
                    ui.close();
                }
                if ui.add(egui::Button::new("Master Meter").selected(self.master_meter.open)).clicked() {
                    ui.close();
                    self.master_meter.open=self.turned(self.master_meter.open);
                }
                let usage = key_table::button(ui, "System Usage", "").selected(self.usage.open);
                if ui.add(usage).clicked() {
                    ui.close();
                    self.usage.open = self.turned(self.usage.open);
                }
                let colors = key_table::button(ui, "Color Palette", "").selected(self.palette.open);
                if ui.add(colors).clicked() {
                    ui.close();
                    self.palette.open = self.turned(self.palette.open);
                }
            });
            ui.menu_button("Help", |ui| {
                ui.hyperlink_to("Bro Tools Help", "https://greghavens.github.io/brotools/");
            });
        });
        if let Some(action) = act {
            self.action(action);
        }
    }
}
