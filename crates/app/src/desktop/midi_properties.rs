//! Track settings are applied to a new plan on the UI thread.
use super::*;
use brotools_engine::MidiProperties;

impl Studio {
    pub(super) fn set_midi_properties(
        &mut self,
        track: usize,
        controls: MidiProperties,
        write: bool,
    ) -> brotools_engine::Result<()> {
        if self.takes() || self.waiting() {
            return Err(live::BUSY.into());
        }
        self.editing.carry = true;
        let changed = self.edit_midi(|doc| {
            let t = doc
                .tracks
                .get_mut(track)
                .filter(|t| t.midi.is_some())
                .ok_or("choose an instrument track")?;
            if t.frozen.is_some() {
                return Err("unfreeze this track first".into());
            }
            t.props.midi_properties = controls;
            if write {
                doc.write_midi_properties(track)
            } else {
                Ok(Default::default())
            }
        });
        self.editing.carry = false;
        changed.map(|_| ())
    }
    pub(super) fn properties_window(&mut self, ctx: &egui::Context) {
        let Some(mut track) = self.editors.properties else {
            return;
        };
        let Some(doc) = &self.doc else {
            self.editors.properties = None;
            return;
        };
        if doc.tracks.get(track).is_none_or(|t| t.midi.is_none()) {
            self.editors.properties = None;
            return;
        }
        let mut open = true;
        let mut change = None;
        egui::Window::new("MIDI Real-Time Properties")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ComboBox::from_label("Track")
                    .selected_text(&doc.tracks[track].name)
                    .show_ui(ui, |ui| {
                        for (i, t) in doc
                            .tracks
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| t.midi.is_some())
                        {
                            ui.selectable_value(&mut track, i, &t.name);
                        }
                    });
                let t = &doc.tracks[track];
                let mut controls = t.props.midi_properties;
                ui.add_enabled_ui(
                    t.frozen.is_none() && !self.takes() && !self.waiting(),
                    |ui| {
                        let grid = |n| {
                            if n == 0 {
                                String::from("Off")
                            } else {
                                format!("1/{n}")
                            }
                        };
                        egui::ComboBox::from_label("Quantize")
                            .selected_text(grid(controls.grid))
                            .show_ui(ui, |ui| {
                                for n in [0, 1, 2, 4, 8, 16, 32, 64] {
                                    ui.selectable_value(&mut controls.grid, n, grid(n));
                                }
                            });
                        ui.add(
                            egui::Slider::new(&mut controls.duration, 1..=400)
                                .text("Duration")
                                .suffix("%"),
                        );
                        ui.add(
                            egui::Slider::new(&mut controls.delay, -38400..=38400)
                                .text("Delay (ticks)"),
                        );
                        ui.add(
                            egui::Slider::new(&mut controls.velocity, -126..=126).text("Velocity"),
                        );
                        ui.add(
                            egui::Slider::new(&mut controls.transpose, -127..=127)
                                .text("Transpose"),
                        );
                        ui.label("960 ticks per quarter note");
                        ui.horizontal(|ui| {
                            if ui.button("Clear").clicked() {
                                controls = Default::default();
                            }
                            let write = ui
                                .add_enabled(
                                    !controls.is_plain(),
                                    egui::Button::new("Write to Track"),
                                )
                                .clicked();
                            if write || controls != t.props.midi_properties {
                                change = Some((controls, write));
                            }
                        });
                    },
                );
                if t.frozen.is_some() {
                    ui.label("Unfreeze this track to change its properties.");
                }
            });
        self.editors.properties = open.then_some(track);
        if let Some((controls, write)) = change
            && let Err(e) = self.set_midi_properties(track, controls, write)
        {
            self.status = format!("Error · {e}");
        }
    }
}
