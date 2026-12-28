//! Staged stereo routing edits commit as a single undo step.
use super::*;
use brotools_engine::{Pan, Send as BusSend, Track};

/// Both sides where they came from.
const WIDE: Pan = Pan {
    left: -1.,
    right: Some(1.),
    center: -3.,
};

pub(super) struct Editor {
    draft: Session,
    name: String,
    error: String,
}

impl Studio {
    pub(super) fn open_routes(&mut self) {
        if let Some(doc) = &self.doc {
            self.routes = Some(Editor {
                draft: doc.clone(),
                name: String::new(),
                error: String::new(),
            });
        }
    }
    pub(super) fn routes_changed(&self) -> bool {
        self.routes
            .as_ref()
            .is_some_and(|r| Some(&r.draft) != self.doc.as_ref())
    }
    pub(super) fn routing_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.routes.take() else {
            return;
        };
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply = false;
        egui::Modal::new("mix-routing".into()).show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-110.).clamp(650.,960.));
            ui.horizontal(|ui| {
                ui.heading("Stereo routing");
                ui.separator();
                let field=ui.add(egui::TextEdit::singleline(&mut editor.name).hint_text("New bus name"));
                if ui.button("+ Auxiliary").clicked() || (field.lost_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter))) {
                    editor.add_aux();
                }
            });
            ui.label("Pre bypasses gain, pan and automation. Mute silences all sends. Apply stops playback.");
            ui.separator();
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height()-240.).max(150.)).show(ui, |ui|editor.strips(ui));
            ui.separator();
            ui.horizontal(|ui|{
                apply=ui.button("Apply routing").clicked();
                cancel|=ui.button("Cancel").clicked();
                ui.colored_label(C::LIGHT_RED,&editor.error);
            });
        });
        if cancel {
            return;
        }
        if apply {
            if self.doc.as_ref() == Some(&editor.draft) {
                return;
            }
            let Some(before) = self.doc.clone() else {
                return;
            };
            match self.refresh(editor.draft.clone(), self.path.clone(), self.pool.clone()) {
                Ok(()) => {
                    self.history.record(before);
                    self.status = "Routing applied · stereo master".into();
                    return;
                }
                Err(e) => editor.error = e.to_string(),
            }
        }
        self.routes = Some(editor);
    }
}

impl Editor {
    fn add_aux(&mut self) {
        let name = self.name.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("master")
            || self
                .draft
                .tracks
                .iter()
                .any(|t| t.routing.auxiliary && t.name == name)
        {
            self.error = "Choose a unique bus name other than Master".into();
            return;
        }
        self.draft.tracks.push(Track::auxiliary(name.into()));
        self.name.clear();
        self.error.clear();
    }
    fn strips(&mut self, ui: &mut egui::Ui) {
        let names: Vec<_> = self
            .draft
            .tracks
            .iter()
            .filter(|t| t.routing.auxiliary)
            .map(|t| t.name.clone())
            .collect();
        let mut remove = None;
        for (i, t) in self.draft.tracks.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                let possible = || {
                    names
                        .iter()
                        .filter(|name| !t.routing.auxiliary || **name != t.name)
                };
                ui.horizontal(|ui| {
                    ui.colored_label(
                        if t.routing.auxiliary { ACCENT } else { DIM },
                        format!(
                            "{:02}  {}",
                            i + 1,
                            if t.routing.auxiliary {
                                "AUX"
                            } else if t.midi.is_some() {
                                "MIDI"
                            } else {
                                "AUDIO"
                            }
                        ),
                    );
                    ui.add_sized([150., 22.], egui::Label::new(&t.name).truncate())
                        .on_hover_text(&t.name);
                    ui.label("Output");
                    egui::ComboBox::from_id_salt("output")
                        .width(135.)
                        .selected_text(t.routing.output.as_deref().unwrap_or("Master"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut t.routing.output, None, "Master");
                            for name in possible() {
                                ui.selectable_value(
                                    &mut t.routing.output,
                                    Some(name.clone()),
                                    name,
                                );
                            }
                        });
                    let mut own = t.pan.is_some();
                    if ui
                        .checkbox(&mut own, "Pan each side")
                        .on_hover_text("Places left and right on their own. Resets the pan.")
                        .changed()
                    {
                        t.balance = 0.;
                        t.pan = own.then_some(WIDE);
                        t.pan_points = Default::default();
                    }
                    if let Some(name) = possible().next()
                        && ui.button("+ Send").clicked()
                    {
                        t.routing.sends.push(BusSend {
                            bus: name.clone(),
                            ..Default::default()
                        });
                    }
                    if t.routing.auxiliary && ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                let mut drop_send = None;
                // A send starts where its track sits.
                let place = t.pan.unwrap_or(WIDE);
                for (index, send) in t.routing.sends.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(38.);
                        ui.colored_label(DIM, format!("Send {}", index + 1));
                        egui::ComboBox::from_id_salt(("send", index))
                            .width(120.)
                            .selected_text(&send.bus)
                            .show_ui(ui, |ui| {
                                for name in possible() {
                                    ui.selectable_value(&mut send.bus, name.clone(), name);
                                }
                            });
                        ui.add(
                            egui::Slider::new(&mut send.gain, 0.0..=4.0)
                                .text("Gain")
                                .fixed_decimals(3)
                                .clamping(egui::SliderClamping::Edits),
                        );
                        ui.checkbox(&mut send.pre_fader, "Pre");
                        let mut own = send.pan.is_some();
                        if ui
                            .checkbox(&mut own, "Own pan")
                            .on_hover_text("Off follows the track after the fader")
                            .changed()
                        {
                            send.pan = own.then_some(place);
                            send.pan_points = Default::default();
                        }
                        if let Some(pan) = &mut send.pan {
                            pan_dials(ui, pan, !send.pan_points.is_empty());
                        }
                        let moving = !send.gain_points.is_empty() || !send.pan_points.is_empty();
                        if moving
                            && ui
                                .button("Clear moves")
                                .on_hover_text("Removes the automation of this send")
                                .clicked()
                        {
                            send.gain_points = Default::default();
                            send.pan_points = Default::default();
                        }
                        if ui.button("Remove").clicked() {
                            drop_send = Some(index);
                        }
                    });
                }
                if let Some(index) = drop_send {
                    t.routing.sends.remove(index);
                }
                ui.separator();
            });
        }
        if let Some(i) = remove {
            let name = &self.draft.tracks[i].name;
            if self.draft.tracks.iter().any(|t| {
                t.routing.output.as_ref() == Some(name)
                    || t.routing.sends.iter().any(|s| s.bus == *name)
            }) {
                self.error = "Disconnect outputs and sends to this bus first".into();
            } else {
                self.draft.tracks.remove(i);
                self.error.clear();
            }
        }
    }
}
