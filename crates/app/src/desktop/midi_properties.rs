//! Track settings are applied to a new plan on the UI thread.
use super::*;
use brotools_engine::MidiProperties;

pub(super) fn pitch(ui: &mut egui::Ui, p: &mut MidiProperties) {
    use brotools_engine::MidiPitch::*;
    ui.horizontal(|ui| {
        ui.label("Transpose");
        for (active, mode, name) in [
            (p.pitch == By, By, "By"),
            (matches!(p.pitch, To(_)), To(60), "To"),
            (matches!(p.pitch, InKey(_)), InKey(0), "In key"),
        ] {
            if ui.selectable_label(active, name).clicked() && !active {
                p.pitch = mode;
                p.transpose = 0;
            }
        }
    });
    match &mut p.pitch {
        By => ui.add(egui::Slider::new(&mut p.transpose, -127..=127).text("Semitones")),
        To(key) => ui.add(egui::Slider::new(key, 0..=127).text("MIDI note")),
        InKey(steps) => ui.add(egui::Slider::new(steps, -74..=74).text("Scale steps")),
    };
}
pub(super) fn delay(ui: &mut egui::Ui, p: &mut MidiProperties) {
    ui.horizontal(|ui| {
        let mut ms = p.delay_ms.is_some();
        if ui
            .checkbox(&mut ms, "Milliseconds")
            .on_hover_text("Changing units resets Delay")
            .changed()
        {
            p.delay = 0;
            p.delay_ms = ms.then_some(0);
        }
        if let Some(ms) = &mut p.delay_ms {
            ui.add(egui::Slider::new(ms, -2000..=2000).text("Delay (ms)"));
        } else {
            ui.add(egui::Slider::new(&mut p.delay, -38400..=38400).text("Delay (ticks)"));
        }
    });
}

pub(super) fn duration(ui: &mut egui::Ui, p: &mut MidiProperties) {
    use brotools_engine::MidiLength::*;
    egui::ComboBox::from_label("Duration mode")
        .selected_text(p.length_mode.label())
        .show_ui(ui, |ui| {
            for mode in [Scale, Set, Add, Subtract, Gap, Overlap] {
                ui.selectable_value(&mut p.length_mode, mode, mode.label());
            }
        });
    if p.length_mode == Scale {
        ui.add(
            egui::Slider::new(&mut p.duration, 1..=400)
                .text("Duration")
                .suffix("%"),
        );
    } else {
        ui.add(
            egui::DragValue::new(&mut p.length_ticks)
                .range(u32::from(p.length_mode == Set)..=u32::MAX)
                .suffix(" ticks"),
        );
    }
    ui.collapsing("Duration limits", |ui| {
        let bound = |ui: &mut egui::Ui, label: &str, value: &mut Option<u32>, low, high| {
            ui.horizontal(|ui| {
                let mut on = value.is_some();
                if ui.checkbox(&mut on, label).changed() {
                    *value = on.then_some(960u32.clamp(low, high));
                }
                if let Some(ticks) = value {
                    ui.add(
                        egui::DragValue::new(ticks)
                            .range(low..=high)
                            .suffix(" ticks"),
                    );
                }
            });
        };
        bound(
            ui,
            "Minimum",
            &mut p.minimum_ticks,
            1,
            p.maximum_ticks.unwrap_or(u32::MAX),
        );
        bound(
            ui,
            "Maximum",
            &mut p.maximum_ticks,
            p.minimum_ticks.unwrap_or(1),
            u32::MAX,
        );
    });
}
pub(super) enum Batch {
    Apply(MidiProperties),
    Clear,
    Write,
}

impl Studio {
    fn property_targets(&self, clips: bool) -> Vec<(usize, Option<usize>)> {
        let Some(doc) = &self.doc else { return vec![] };
        if clips {
            let Ok(area) = self.work() else { return vec![] };
            let Ok(whole) = area.whole() else {
                return vec![];
            };
            whole
                .iter()
                .filter(|&&(t, c)| doc.tracks[t].clips[c].holds_notes())
                .map(|&(t, c)| (t, Some(c)))
                .collect()
        } else {
            self.painted_tracks()
                .unwrap_or_default()
                .into_iter()
                .filter(|&t| doc.tracks[t].midi.is_some() && doc.is_shown(t))
                .map(|t| (t, None))
                .collect()
        }
    }

    pub(super) fn batch_properties(
        &mut self,
        clips: bool,
        action: Batch,
    ) -> brotools_engine::Result<()> {
        if self.takes() || self.waiting() {
            return Err(live::BUSY.into());
        }
        let targets = self.property_targets(clips);
        let selected = (self.span.clone(), self.selection);
        if targets.is_empty() {
            return Err("select MIDI tracks or whole note clips".into());
        }
        self.editing.carry = true;
        let result = self.edit_midi(|doc| {
            let mut written = std::collections::BTreeSet::new();
            for (t, c) in targets {
                let track = &mut doc.tracks[t];
                if track.frozen.is_some() {
                    return Err("unfreeze the selected MIDI tracks first".into());
                }
                match (&action, c) {
                    (Batch::Write, Some(c)) => {
                        written.extend(doc.write_midi_clip_properties(t, c)?)
                    }
                    (Batch::Write, None) => written.extend(doc.write_midi_properties(t)?),
                    (Batch::Apply(p), Some(c)) => {
                        track.clips[c].set_midi_override(Some(p.clone()))?
                    }
                    (Batch::Clear, Some(c)) => track.clips[c].set_midi_override(None)?,
                    (Batch::Apply(p), None) => track.props.midi_properties = p.clone(),
                    (Batch::Clear, None) => track.props.midi_properties = Default::default(),
                }
            }
            Ok(written)
        });
        self.editing.carry = false;
        if result.is_ok() {
            (self.span, self.selection) = selected;
        }
        result.map(|_| ())
    }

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
    fn set_clip_properties(
        &mut self,
        track: usize,
        index: usize,
        value: Option<MidiProperties>,
    ) -> brotools_engine::Result<()> {
        if self.takes() || self.waiting() {
            return Err(live::BUSY.into());
        }
        self.editing.carry = true;
        let result = self.edit_midi(|doc| {
            let t = doc
                .tracks
                .get_mut(track)
                .filter(|t| t.midi.is_some() && t.frozen.is_none())
                .ok_or("choose an unfrozen MIDI track")?;
            let clip = t.clips.get_mut(index).ok_or("choose a MIDI clip")?;
            clip.set_midi_override(value)?;
            Ok(Default::default())
        });
        self.editing.carry = false;
        result.map(|_| ())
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
        self.offer_grooves(ctx);
        let mut problem = None;
        let mut open = true;
        let mut change = None;
        let mut clip_change = None;
        let mut write_clip = None;
        let mut batch = None;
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
                let selected =
                    self.selection
                        .filter(|(i, _)| *i == track)
                        .and_then(|(_, index)| {
                            let notes = t.clips.get(index)?.props.notes.as_ref()?;
                            Some((index, notes.properties.as_ref()))
                        });
                let current = selected
                    .and_then(|s| s.1)
                    .unwrap_or(&t.props.midi_properties);
                let mut controls = current.clone();
                ui.add_enabled_ui(
                    t.frozen.is_none() && !self.takes() && !self.waiting(),
                    |ui| {
                        if let Some((index, properties)) = selected {
                            let mut enabled = properties.is_some();
                            if ui
                                .checkbox(&mut enabled, "Override track for selected clip")
                                .changed()
                            {
                                clip_change = Some((index, enabled.then(|| current.clone())));
                            }
                        }
                        ui.label(if selected.is_some_and(|s| s.1.is_some()) {
                            "Selected clip"
                        } else {
                            "Track settings"
                        });
                        let grid = |n| {
                            if n == 0 {
                                String::from("Off")
                            } else {
                                format!("1/{n}")
                            }
                        };
                        egui::ComboBox::from_label("Quantize")
                            .selected_text(controls.groove.as_ref().map_or_else(
                                || grid(controls.grid),
                                |g| format!("Groove · {}", g.about()),
                            ))
                            .show_ui(ui, |ui| {
                                for n in [0, 1, 2, 4, 8, 16, 32, 64] {
                                    if ui
                                        .selectable_label(
                                            controls.groove.is_none() && controls.grid == n,
                                            grid(n),
                                        )
                                        .clicked()
                                    {
                                        controls.grid = n;
                                        controls.groove = None;
                                    }
                                }
                                ui.separator();
                                let mut chosen = None;
                                if let Some(error) = grooves::menu(ui, &mut chosen) {
                                    problem = Some(error);
                                }
                                if let Some(chosen) = chosen {
                                    controls.grid = 0;
                                    controls.groove = Some(chosen.groove);
                                }
                            });
                        if controls.grid != 0 {
                            ui.collapsing("Grid options", |ui| {
                                let mut tuple = controls.tuplet.is_some();
                                if ui.checkbox(&mut tuple, "Tuplet").changed() {
                                    controls.tuplet = tuple.then_some((3, 2));
                                }
                                if let Some((n, of)) = &mut controls.tuplet {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::DragValue::new(n).range(1..=255));
                                        ui.label("in the time of");
                                        ui.add(egui::DragValue::new(of).range(1..=255));
                                    });
                                }
                                ui.add(
                                    egui::Slider::new(&mut controls.swing, 0..=300)
                                        .text("Swing")
                                        .suffix("%"),
                                );
                                ui.add(
                                    egui::Slider::new(&mut controls.grid_offset, -2000..=2000)
                                        .text("Grid offset (ticks)"),
                                );
                                ui.add(
                                    egui::Slider::new(&mut controls.strength, 0..=100)
                                        .text("Strength")
                                        .suffix("%"),
                                );
                                let mut include = controls.include.is_some();
                                if ui
                                    .checkbox(&mut include, "Include nearby notes only")
                                    .changed()
                                {
                                    controls.include = include.then_some(100);
                                }
                                if let Some(range) = &mut controls.include {
                                    ui.add(
                                        egui::Slider::new(range, 0..=100)
                                            .text("Include")
                                            .suffix("%"),
                                    );
                                }
                                ui.add(
                                    egui::Slider::new(&mut controls.random, 0..=100)
                                        .text("Randomize")
                                        .suffix("%"),
                                );
                            });
                        }
                        duration(ui, &mut controls);
                        delay(ui, &mut controls);
                        ui.add(
                            egui::Slider::new(&mut controls.velocity, -127..=127).text("Velocity"),
                        );
                        ui.collapsing("Velocity options", |ui| {
                            let d = &mut controls.dynamics;
                            ui.add(
                                egui::Slider::new(&mut d.percent, 0..=200)
                                    .text("Dynamics")
                                    .suffix("%"),
                            );
                            ui.add(
                                egui::Slider::new(&mut d.minimum, 1..=d.maximum).text("Minimum"),
                            );
                            ui.add(
                                egui::Slider::new(&mut d.maximum, d.minimum..=127).text("Maximum"),
                            );
                        });
                        pitch(ui, &mut controls);
                        ui.label("960 ticks per quarter note");
                        for (clips, label) in [(true, "whole MIDI clips"), (false, "MIDI tracks")] {
                            let n = self.property_targets(clips).len();
                            if n == 0 || (n == 1 && !clips) {
                                continue;
                            }
                            ui.horizontal(|ui| {
                                ui.label(format!("{n} selected {label}"));
                                if ui.button("Apply shown").clicked() {
                                    batch = Some((clips, Batch::Apply(controls.clone())));
                                }
                                if ui.button("Clear selected").clicked() {
                                    batch = Some((clips, Batch::Clear));
                                }
                                if ui
                                    .button("Write selected")
                                    .on_hover_text("Bake each selection’s own settings")
                                    .clicked()
                                {
                                    batch = Some((clips, Batch::Write));
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            if let Some((index, _)) = selected
                                && ui
                                    .add_enabled(
                                        !current.is_plain(),
                                        egui::Button::new("Write to Clip"),
                                    )
                                    .clicked()
                            {
                                write_clip = Some(index);
                            }
                            if ui.button("Clear").clicked() {
                                controls = Default::default();
                            }
                            if let Some((index, Some(_))) = selected {
                                if &controls != current {
                                    clip_change = Some((index, Some(controls)));
                                }
                            } else if &controls != current {
                                change = Some((controls, false));
                            }
                            if ui
                                .add_enabled(
                                    !t.props.midi_properties.is_plain() || t.has_clip_properties(),
                                    egui::Button::new("Write to Track"),
                                )
                                .on_hover_text(
                                    "Apply track settings and all clip overrides to the notes",
                                )
                                .clicked()
                            {
                                change = Some((t.props.midi_properties.clone(), true));
                            }
                        });
                    },
                );
                if t.frozen.is_some() {
                    ui.label("Unfreeze this track to change its properties.");
                }
            });
        if let Some(error) = problem {
            self.status = error;
        }
        self.editors.properties = open.then_some(track);
        if let Some((clips, action)) = batch {
            if let Err(error) = self.batch_properties(clips, action) {
                self.status = format!("Error · {error}");
            }
        } else if let Some(index) = write_clip {
            self.editing.carry = true;
            let result = self.edit_midi(|doc| doc.write_midi_clip_properties(track, index));
            self.editing.carry = false;
            if let Err(error) = result {
                self.status = format!("Error · {error}");
            }
        } else if let Some((index, properties)) = clip_change {
            if let Err(e) = self.set_clip_properties(track, index, properties) {
                self.status = format!("Error · {e}");
            }
        } else if let Some((controls, write)) = change
            && let Err(e) = self.set_midi_properties(track, controls, write)
        {
            self.status = format!("Error · {e}");
        }
    }
}
