//! The menu bar. Every command keeps its usual menu, name and place.
use super::*;

/// A command that is listed in its place and not built yet.
fn later(ui: &mut egui::Ui, names: &[&str]) {
    for name in names {
        ui.add_enabled(false, egui::Button::new(*name));
    }
}

impl Studio {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let open = self.doc.is_some();
        let clip = self.selection.is_some();
        let ranged = self.ranged();
        let mut act = None;
        let mut item = |ui: &mut egui::Ui, on: bool, name: &str, keys: &str, action: Action| {
            let button = egui::Button::new(name).shortcut_text(keys);
            if ui.add_enabled(on, button).clicked() {
                act = Some(action);
                ui.close();
            }
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui
                    .add_enabled(true, egui::Button::new("New…").shortcut_text("Ctrl+N"))
                    .clicked()
                {
                    ui.close();
                    self.new_session();
                }
                if ui
                    .add(egui::Button::new("Open Session…").shortcut_text("Ctrl+O"))
                    .clicked()
                {
                    ui.close();
                    self.open();
                }
                ui.separator();
                item(ui, open, "Save", "Ctrl+S", Action::Save(false));
                item(ui, open, "Save As…", "Ctrl+Shift+S", Action::Save(true));
                item(ui, open, "Save Copy In…", "", Action::RecoveryCopy);
                later(ui, &["Save As Template…"]);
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
                ui.menu_button("Import", |ui| {
                    if ui
                        .add(egui::Button::new("Audio…").shortcut_text("Ctrl+Shift+I"))
                        .clicked()
                    {
                        ui.close();
                        self.import(false);
                    }
                    if ui.button("Audio at Original Time…").clicked() {
                        ui.close();
                        self.import(true);
                    }
                    later(ui, &["Session Data…", "Video…"]);
                });
                self.midi_menu(ui);
                self.media_menu(ui);
                ui.separator();
                if ui
                    .add(egui::Button::new("Exit").shortcut_text("Ctrl+Q"))
                    .clicked()
                {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                item(ui, open, "Undo", "Ctrl+Z", Action::Undo(false));
                item(ui, open, "Redo", "Ctrl+Shift+Z", Action::Undo(true));
                ui.separator();
                let any = clip || ranged;
                item(ui, any, "Cut", "Ctrl+X", Action::Copy(true));
                item(ui, any, "Copy", "Ctrl+C", Action::Copy(false));
                item(ui, open, "Paste", "Ctrl+V", Action::Paste);
                let clear = match ranged {
                    true => Action::ClearRange,
                    false => Action::Delete,
                };
                item(ui, any, "Clear", "Ctrl+B", clear);
                later(ui, &["Cut Special", "Copy Special", "Paste Special"]);
                ui.separator();
                if ui
                    .add_enabled(
                        open,
                        egui::Button::new("Select All").shortcut_text("Ctrl+A"),
                    )
                    .clicked()
                {
                    ui.close();
                    self.select_all();
                }
                later(ui, &["Selection"]);
                item(ui, any, "Duplicate", "Ctrl+D", Action::Duplicate);
                later(ui, &["Repeat…", "Shift…", "Insert Silence", "Snap To"]);
                later(ui, &["Trim Clip"]);
                let separate = match ranged {
                    true => Action::SeparateRange,
                    false => Action::Split,
                };
                item(ui, open, "Separate Clip", "Ctrl+E", separate);
                later(ui, &["Heal Separation", "Consolidate Clip"]);
                later(ui, &["Mute Clips", "Strip Silence", "TCE Edit to"]);
                later(ui, &["Automation"]);
                ui.menu_button("Fades", |ui| {
                    for (name, batch, linear) in [
                        ("Create, Equal Power", false, false),
                        ("Create, Linear", false, true),
                        ("Create on Track, Equal Power", true, false),
                        ("Create on Track, Linear", true, true),
                    ] {
                        item(ui, clip, name, "", Action::Crossfade { batch, linear });
                    }
                });
            });
            ui.menu_button("View", |ui| {
                ui.menu_button("Edit Window Views", |ui| {
                    ui.checkbox(&mut self.show.inserts, "Inserts A-E");
                    ui.checkbox(&mut self.show.more_inserts, "Inserts F-J");
                    ui.checkbox(&mut self.show.sends, "Sends A-E");
                    ui.checkbox(&mut self.show.more_sends, "Sends F-J");
                    ui.checkbox(&mut self.show.io, "I/O");
                    ui.checkbox(&mut self.show.color, "Track Color");
                });
                later(ui, &["Mix Window Views", "Narrow Mix"]);
                ui.menu_button("Rulers", |ui| {
                    ui.checkbox(&mut self.show.bars, "Bars|Beats");
                    ui.checkbox(&mut self.show.minutes, "Min:Secs");
                    ui.checkbox(&mut self.show.samples, "Samples");
                    ui.checkbox(&mut self.show.tempo, "Tempo");
                    ui.checkbox(&mut self.show.meter, "Meter");
                    ui.checkbox(&mut self.show.markers, "Markers");
                });
                ui.menu_button("Other Displays", |ui| {
                    ui.checkbox(&mut self.show.tracks, "Track List");
                    ui.checkbox(&mut self.show.clips, "Clip List");
                    later(ui, &["Universe", "MIDI Editor", "Clip Effects"]);
                });
                later(ui, &["Clip", "Waveforms", "Transport"]);
            });
            ui.menu_button("Track", |ui| {
                if ui
                    .add_enabled(
                        open,
                        egui::Button::new("New…").shortcut_text("Ctrl+Shift+N"),
                    )
                    .clicked()
                {
                    ui.close();
                    self.new_tracks();
                }
                if ui.button("New Instrument Track").clicked() {
                    ui.close();
                    if let Err(e) = self.add_midi(None) {
                        self.status = format!("Error · {e}");
                    }
                }
                later(ui, &["Group…", "Duplicate…", "Split Into Mono"]);
                later(ui, &["Make Inactive", "Delete…", "Freeze", "Commit…"]);
                later(ui, &["Bounce…"]);
                for (name, only) in [("Input Only", true), ("Auto Input", false)] {
                    let name = format!("Set Record Tracks to {name}");
                    let button = egui::Button::new(name).shortcut_text("Alt+K");
                    if ui.add_enabled(self.arm.any()[0], button).clicked() {
                        ui.close();
                        self.arm.set_input(only);
                    }
                }
                if ui
                    .add_enabled(
                        open,
                        egui::Button::new("Scroll To Track…").shortcut_text("Ctrl+Alt+F"),
                    )
                    .clicked()
                {
                    ui.close();
                    self.scroll_to_track();
                }
            });
            ui.menu_button("Clip", |ui| {
                item(ui, clip, "Mute/Unmute", "Ctrl+M", Action::ToggleClipMute);
                later(ui, &["Edit Lock/Unlock", "Time Lock/Unlock"]);
                later(ui, &["Send to Back", "Bring to Front"]);
                ui.separator();
                later(ui, &["Group", "Ungroup", "Regroup", "Loop…", "Unloop…"]);
                later(ui, &["Rename…", "Clip Gain", "Quantize to Grid"]);
            });
            ui.menu_button("Event", |ui| {
                if ui
                    .add_enabled(open, egui::Button::new("Tempo Operations…"))
                    .clicked()
                {
                    ui.close();
                    self.open_tempo();
                }
                later(ui, &["Time Operations", "Event Operations"]);
                later(ui, &["Beat Detective", "Identify Beat…"]);
                later(ui, &["Renumber Bars…", "All MIDI Notes Off"]);
            });
            ui.menu_button("AudioSuite", |ui| {
                later(ui, &["EQ", "Dynamics", "Pitch Shift", "Reverb", "Delay"]);
                later(ui, &["Modulation", "Harmonic", "Noise Reduction", "Other"]);
            });
            ui.menu_button("Options", |ui| {
                let playing = self.playback.is_some() && !self.paused;
                self.cycle.controls(ui, self.end, self.cursor, playing);
                ui.checkbox(&mut self.meters.ahead, "Pre-Fader Metering");
                ui.menu_button("Solo Mode", |ui| {
                    let mut on = true;
                    ui.radio_value(&mut on, true, "SIP (Solo In Place)");
                    later(ui, &["AFL (After Fader Listen)", "PFL (Pre Fader Listen)"]);
                    ui.separator();
                    self.solo.choices(ui);
                    later(ui, &["Momentary"]);
                });
                later(ui, &["Destructive Record"]);
                let mut on = self.tape.mode == live::Mode::Loop;
                let still = self.tape.live.is_none();
                let press = ui.add_enabled(still, egui::Checkbox::new(&mut on, "Loop Record"));
                if press.changed() {
                    self.tape.mode = if on {
                        live::Mode::Loop
                    } else {
                        live::Mode::Normal
                    };
                }
                later(ui, &["QuickPunch"]);
                later(ui, &["Pre/Post-Roll", "Dynamic Transport", "Click"]);
                later(ui, &["Link Timeline and Edit Selection", "MIDI Thru"]);
                later(ui, &["Edit Window Scrolling", "Delay Compensation"]);
            });
            ui.menu_button("Setup", |ui| {
                later(ui, &["Hardware…"]);
                if ui.button("Playback Engine…").clicked() {
                    ui.close();
                    self.setup_open = true;
                    self.io.scan();
                }
                if ui.add_enabled(open, egui::Button::new("I/O…")).clicked() {
                    ui.close();
                    self.open_routes();
                }
                later(ui, &["Session", "MIDI"]);
                if ui.button("Peripherals…").clicked() {
                    ui.close();
                    self.surfaces.open();
                }
                later(ui, &["Preferences…"]);
            });
            ui.menu_button("Window", |ui| {
                for (view, name) in [(mix::View::Mix, "Mix"), (mix::View::Edit, "Edit")] {
                    let shown = self.view == view;
                    let button = egui::Button::new(name).selected(shown);
                    if ui.add(button.shortcut_text("Ctrl+=")).clicked() {
                        ui.close();
                        self.view = view;
                    }
                }
                later(ui, &["MIDI Editor", "Score Editor"]);
                let transport = egui::Button::new("Transport");
                if ui.add(transport.selected(self.floats.transport)).clicked() {
                    ui.close();
                    self.floats.transport ^= true;
                }
                if ui
                    .add_enabled(open, egui::Button::new("Memory Locations"))
                    .clicked()
                {
                    ui.close();
                    self.open_locations();
                }
                later(ui, &["Workspace"]);
                let counter = egui::Button::new("Big Counter");
                if ui.add(counter.selected(self.floats.counter)).clicked() {
                    ui.close();
                    self.floats.counter ^= true;
                }
                later(ui, &["Automation"]);
                let undo = egui::Button::new("Undo History").selected(self.floats.undo);
                if ui.add(undo).clicked() {
                    ui.close();
                    self.floats.undo ^= true;
                }
                later(ui, &["System Usage", "Color Palette"]);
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
