use super::*;

impl Studio {
    pub(super) fn audio_setup(&mut self, ctx: &egui::Context) {
        let before = self.io.kept();
        let io = &mut self.io;
        egui::Modal::new("audio-setup".into()).show(ctx, |ui| {
            ui.set_width(480.);
            ui.heading("Audio I/O");
            io.poll();
            if io.pending.is_some() {
                ui.ctx().request_repaint_after(Duration::from_millis(60));
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(io.pending.is_none(), egui::Button::new("Refresh"))
                    .clicked()
                {
                    io.scan();
                }
                ui.label(&io.status);
            });
            ui.label("Changes take effect on the next stream.");
            for (label, input) in [("Input", true), ("Output", false)] {
                let channels = io.channels(input);
                let chosen = if input { &io.input } else { &io.output };
                let mut text = chosen
                    .as_deref()
                    .map_or("System default".into(), |id| io.title(id));
                if io.misses(input) {
                    text += " (not there)";
                }
                let supported = |d: &&audio_io::Endpoint| if input { d.input } else { d.output };
                let all = io.endpoints.iter().filter(supported);
                let all = all.map(|d| (d.id.clone(), io.title(&d.id)));
                let all = all.collect::<Vec<_>>();
                let (selection, pick) = if input {
                    (&mut io.input, &mut io.input_pick)
                } else {
                    (&mut io.output, &mut io.output_pick)
                };
                let before = selection.clone();
                ui.label(label);
                egui::ComboBox::from_id_salt(label)
                    .width(400.)
                    .selected_text(text)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(selection, None, "System default");
                        for (id, name) in all {
                            ui.selectable_value(selection, Some(id), name);
                        }
                    });
                // Another device has other channels.
                if *selection != before {
                    *pick = None;
                }
                if channels > 1 {
                    let name = |p: &audio_io::Pick| format!("{label} {p}");
                    let text = pick.as_ref().map_or("First channels".into(), name);
                    egui::ComboBox::from_id_salt((label, "channels"))
                        .width(190.)
                        .selected_text(text)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(pick, None, "First channels");
                            for one in audio_io::Pick::all(channels, input) {
                                ui.selectable_value(pick, Some(one), name(&one));
                            }
                        });
                }
            }
            ui.label("Requested buffer · frames");
            let block = io
                .block
                .map_or_else(|| "Driver default".to_string(), |n| n.to_string());
            egui::ComboBox::from_id_salt("block")
                .width(190.)
                .selected_text(block)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut io.block, None, "Driver default");
                    for power in 4..=12 {
                        let n = 1 << power;
                        ui.selectable_value(&mut io.block, Some(n), n.to_string());
                    }
                });
            ui.label("Driver may adjust the request. Use Refresh after reconnecting.");
            if ui.button("Done").clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.setup_open = false;
            }
        });
        self.keep_devices(&before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, epaint::Shape};

    #[test]
    fn select_both_endpoints_and_block_in_the_dialog() {
        let ctx = egui::Context::default();
        let mut studio = Studio {
            setup_open: true,
            ..Default::default()
        };
        studio.io.endpoints.push(audio_io::Endpoint {
            id: "test:device".into(),
            name: "Interface".into(),
            input: true,
            output: true,
            width: audio_io::Width {
                input: 18,
                output: 20,
            },
            offers: Default::default(),
        });
        // Drive the rendered labels, independent of font and display scaling.
        let mut frame = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 850.))),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| studio.audio_setup(ctx))
        };
        let mut click = |label: &str| {
            frame(vec![]);
            let output = frame(vec![]);
            // What is open now lies above all else.
            let all = output.shapes.iter();
            let mut all: Box<dyn Iterator<Item = _>> = match label {
                "Interface" => Box::new(all.rev()),
                _ => Box::new(all),
            };
            let pos = all
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == label => Some(t.pos + vec2(3., 5.)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing dialog option {label}"));
            frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
        };
        for _ in 0..2 {
            click("System default");
            click("Interface");
        }
        for one in ["Input 3–4", "Output 5–6"] {
            click("First channels");
            click(one);
        }
        click("Driver default");
        click("128");
        click("Done");
        assert!(!studio.setup_open);
        assert_eq!(studio.io.input.as_deref(), Some("test:device"));
        assert_eq!(studio.io.output.as_deref(), Some("test:device"));
        assert_eq!(studio.io.block, Some(128));
        let picks = [studio.io.input_pick, studio.io.output_pick];
        assert_eq!(picks.map(|p| p.unwrap().to_string()), ["3–4", "5–6"]);
    }
}
