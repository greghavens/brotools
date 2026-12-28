//! Windows that stay open beside the main one: the Transport, the Big Counter
//! and the Undo History.
use super::*;
use rulers::Bars;
use skin::*;

#[derive(Default)]
pub(super) struct Floats {
    pub transport: bool,
    pub counter: bool,
    pub undo: bool,
    /// Show when each operation was made.
    times: bool,
    steps: Vec<brotools_engine::Step>,
    /// The state of the history that `steps` was read from.
    seen: Option<u64>,
}

/// Show a window of its own, or one inside the main window where the system
/// has no others. Returns whether it stays open and a key meant for the session.
fn float(
    ctx: &egui::Context,
    name: &str,
    size: egui::Vec2,
    least: egui::Vec2,
    mut add: impl FnMut(&mut egui::Ui),
) -> (bool, Option<Action>) {
    let builder = egui::ViewportBuilder::default()
        .with_title(name)
        .with_app_id("brotools")
        .with_inner_size(size)
        .with_min_inner_size(least)
        .with_always_on_top();
    let id = egui::ViewportId::from_hash_of(name);
    ctx.show_viewport_immediate(id, builder, |ctx, class| {
        if class == egui::ViewportClass::Embedded {
            let mut open = true;
            egui::Window::new(name)
                .open(&mut open)
                .default_size(size)
                .min_size(least)
                .show(ctx, |ui| add(ui));
            return (open, None);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(LIST))
            .show(ctx, |ui| add(ui));
        ctx.input_mut(|i| {
            let key = if live::cancel_key(i) {
                Some(Action::Cancel)
            } else if live::record_key(i) {
                Some(Action::Record)
            } else if i.key_pressed(egui::Key::Space) {
                Some(Action::Play)
            } else if i.modifiers.command && i.key_pressed(egui::Key::Z) {
                Some(Action::Undo(i.modifiers.shift))
            } else {
                None
            };
            (!i.viewport().close_requested(), key)
        })
    })
}

impl Studio {
    /// `free` is false while a dialog or a recording holds the session. Returns
    /// whether a key that stops a recording was pressed in one of them then.
    pub(super) fn floats(&mut self, ctx: &egui::Context, free: bool) -> bool {
        let mut act = None;
        let mut keys = [None, None, None];
        if self.floats.transport {
            let size = vec2(317., 84.);
            (self.floats.transport, keys[0]) = float(ctx, "Transport", size, size, |ui| {
                let (all, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.add_enabled_ui(free, |ui| self.transport(ui, all.min));
            });
        }
        if self.floats.counter {
            (self.floats.counter, keys[1]) =
                float(ctx, "Big Counter", vec2(574., 86.), vec2(287., 43.), |ui| {
                    self.big_counter(ui)
                });
        }
        if self.floats.undo {
            (self.floats.undo, keys[2]) = float(
                ctx,
                "Undo History",
                vec2(300., 340.),
                vec2(150., 170.),
                |ui| {
                    egui::Frame::NONE.inner_margin(6).show(ui, |ui| {
                        ui.add_enabled_ui(free, |ui| act = self.undo_list(ui).or(act.take()));
                    });
                },
            );
        }
        if !self.floats.undo {
            self.floats.seen = None;
            self.floats.steps.clear();
        }
        let mut key = keys.into_iter().flatten().next();
        if matches!(key, Some(Action::Cancel))
            && let Some(action) = key.take()
        {
            // Even while a dialog holds the session.
            self.action(action);
        }
        if !free {
            return matches!(key, Some(Action::Play | Action::Record));
        }
        if let Some(action) = act.or(key) {
            self.action(action);
        }
        false
    }
    fn big_counter(&mut self, ui: &mut egui::Ui) {
        let (all, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        ui.painter().rect_filled(all, 0., WELL);
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let value = rulers::show(self.units, self.cursor, &Bars::new(doc, &self.score));
        let room = Rect::from_min_max(all.min + vec2(7., 5.), all.max - vec2(40., 6.));
        let lay = |size| {
            let font = FontId::proportional(size);
            ui.painter().layout_no_wrap(value.clone(), font, NUMBER)
        };
        // Whole sizes only, so that resizing makes few sets of glyphs.
        let tall = room.height().clamp(8., 400.);
        let wide = lay(tall).size().x.max(1.);
        let size = (tall * (room.width() / wide).min(1.)).floor().max(8.);
        let line = lay(size);
        let at = egui::Align2::RIGHT_CENTER.align_size_within_rect(line.size(), room);
        ui.painter().galley(at.min, line, NUMBER);
        let place = Rect::from_center_size(
            egui::pos2(all.right() - 17., all.center().y),
            vec2(24., 13.),
        );
        Self::unit_menu(ui, place, &mut self.units);
    }
    fn undo_list(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let current = self.doc.as_ref()?;
        let revision = self.history.revision();
        if self.floats.seen != Some(revision) {
            self.floats.steps = self.history.steps(current);
            self.floats.seen = Some(revision);
        }
        let done = self.history.done();
        let all = self.floats.steps.len();
        let mut act = None;
        let mut clear = false;
        ui.menu_button("Options", |ui| {
            ui.checkbox(&mut self.floats.times, "Show Creation Times");
            ui.separator();
            for (name, on, to) in [("Undo All", done > 0, 0), ("Redo All", done < all, all)] {
                if ui.add_enabled(on, egui::Button::new(name)).clicked() {
                    ui.close();
                    act = Some(Action::Recall(to));
                }
            }
            if ui
                .add_enabled(all > 0, egui::Button::new("Clear Undo Queue"))
                .clicked()
            {
                ui.close();
                clear = true;
            }
        });
        ui.separator();
        let full = self.history.full();
        let rows = egui::ScrollArea::vertical().auto_shrink(false);
        rows.stick_to_bottom(true).show(ui, |ui| {
            for (n, step) in self.floats.steps.iter().enumerate() {
                let undoable = n < done;
                let mut words = RichText::new(&step.name);
                words = match undoable {
                    // The next edit pushes this one out.
                    true if n == 0 && full => words.strong().color(RED),
                    true => words.strong(),
                    false => words.italics().color(LABEL),
                };
                let mut row = egui::Button::new(words).frame(false).truncate();
                if self.floats.times {
                    let time = chrono::DateTime::<chrono::Local>::from(step.at);
                    row = row.shortcut_text(time.format("%H:%M:%S").to_string());
                }
                let row = ui.add_sized([ui.available_width(), 18.], row);
                let help = match undoable {
                    true => "Undo this and everything after it",
                    false => "Redo everything up to and including this",
                };
                if row.on_hover_text(help).clicked() {
                    act = Some(Action::Recall(if undoable { n } else { n + 1 }));
                }
            }
        });
        if clear {
            self.commit_pending_mix();
            self.history.clear();
        }
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio() -> Result<(Studio, tempfile::TempDir)> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("Voice.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&file, spec)?;
        for _ in 0..4800 {
            wav.write_sample(800i16)?;
        }
        wav.finalize()?;
        let path = dir.path().join("floats.brotools");
        Session::stems(&path, &[file])?.save_new(&path)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        Ok((studio, dir))
    }
    fn frame(ctx: &egui::Context, studio: &mut Studio, free: bool, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000., 700.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| _ = studio.floats(ctx, free));
    }
    /// Click the middle of the words the window shows.
    fn click(ctx: &egui::Context, studio: &mut Studio, free: bool, words: &str) {
        let mut place = None;
        for _ in 0..3 {
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000., 700.))),
                    ..Default::default()
                },
                |ctx| _ = studio.floats(ctx, free),
            );
            place = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with(words) => {
                    Some(t.pos + t.galley.size() / 2.)
                }
                _ => None,
            });
        }
        let pos = place.expect("the words are shown");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(ctx, studio, free, vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, studio, free, vec![button(true)]);
        frame(ctx, studio, free, vec![button(false)]);
    }

    #[test]
    fn the_undo_history_returns_to_any_state() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let first = studio.doc.clone();
        studio.run(Action::Move(0, 0, 100))?;
        let moved = studio.doc.clone();
        studio.selection = Some((0, 0));
        studio.run(Action::ToggleClipMute)?;
        studio.cursor = 1000;
        studio.selection = Some((0, 0));
        studio.run(Action::Split)?;
        let last = studio.doc.clone();
        studio.floats.undo = true;
        let ctx = egui::Context::default();
        // Nothing changes while a dialog is open.
        click(&ctx, &mut studio, false, "Mute Clips");
        assert_eq!(studio.doc, last);
        click(&ctx, &mut studio, true, "Mute Clips");
        assert_eq!(studio.doc, moved);
        click(&ctx, &mut studio, true, "Separate Clips");
        assert_eq!(studio.doc, last);
        click(&ctx, &mut studio, true, "Move Clips");
        assert_eq!(studio.doc, first);
        studio.run(Action::Recall(3))?;
        assert_eq!(studio.doc, last);
        studio.history.clear();
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc, last);
        Ok(())
    }
    #[test]
    fn the_big_counter_fits_its_window() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.floats.counter = true;
        studio.units = rulers::Units::Samples;
        studio.cursor = 1234;
        let ctx = egui::Context::default();
        let mut seen = false;
        for _ in 0..3 {
            let out = ctx.run(Default::default(), |ctx| _ = studio.floats(ctx, true));
            seen = out.shapes.iter().any(|s| match &s.shape {
                egui::Shape::Text(t) => {
                    t.galley.text() == "1234"
                        && t.galley.size().y > 40.
                        && s.clip_rect.contains(t.pos)
                }
                _ => false,
            });
        }
        assert!(seen);
        Ok(())
    }
    fn press_in_windows(key: egui::Key, modifiers: egui::Modifiers) {
        // Every window but the main one receives the key.
        egui::Context::set_immediate_viewport_renderer(move |ctx, window| {
            let id = window.ids.this;
            let mut input = egui::RawInput {
                viewport_id: id,
                modifiers,
                ..Default::default()
            };
            input.viewports.insert(id, Default::default());
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
            let mut show = Some(window.viewport_ui_cb);
            let _ = ctx.run(input, |ctx| {
                if let Some(mut show) = show.take() {
                    show(ctx);
                }
            });
        });
    }
    #[test]
    fn space_in_a_window_of_its_own_reaches_a_recording() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.floats.counter = true;
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        press_in_windows(egui::Key::Space, Default::default());
        let mut heard = false;
        let _ = ctx.run(Default::default(), |ctx| heard = studio.floats(ctx, false));
        assert!(heard && studio.playback.is_none());
        studio.floats.counter = false;
        let _ = ctx.run(Default::default(), |ctx| heard = studio.floats(ctx, false));
        assert!(!heard);
        Ok(())
    }
    #[test]
    fn the_keys_that_record_work_in_a_window_of_its_own() -> Result<()> {
        for (key, held) in [
            (egui::Key::F12, egui::Modifiers::NONE),
            (egui::Key::Space, egui::Modifiers::COMMAND),
        ] {
            let (mut studio, _dir) = studio()?;
            studio.floats.transport = true;
            let ctx = egui::Context::default();
            ctx.set_embed_viewports(false);
            press_in_windows(key, held);
            let _ = ctx.run(Default::default(), |ctx| _ = studio.floats(ctx, true));
            // Nothing is armed, so no device is asked for.
            assert_eq!(studio.status, "Error · record-enable a track first");
            assert!(studio.playback.is_none());
        }
        Ok(())
    }
    #[test]
    fn a_long_jump_keeps_the_solos_of_tracks_with_one_name() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let mut doc = studio.doc.clone().unwrap();
        doc.tracks.push(doc.tracks[0].clone());
        let (path, pool) = (studio.path.clone(), studio.pool.clone());
        studio.refresh(doc.clone(), path, pool)?;
        studio.solo.press(&doc, 0, solo::Press::Toggle);
        studio.solo.press(&doc, 1, solo::Press::Safe);
        let ids = studio.surfaces.ids.clone();
        let kept = |studio: &Studio| {
            let doc = studio.doc.as_ref().unwrap();
            let hidden = |i: usize| studio.solo.hides(i, &doc.tracks[i]);
            let numbers = studio.surfaces.ids.get(..ids.len()) == Some(&ids[..]);
            numbers && studio.solo.has(0) && !hidden(0) && !hidden(1)
        };
        studio.selection = Some((0, 0));
        studio.run(Action::ToggleClipMute)?;
        studio.add_midi(None)?;
        assert!(kept(&studio));
        studio.run(Action::Recall(0))?;
        assert!(kept(&studio));
        studio.run(Action::Recall(2))?;
        assert!(kept(&studio));
        Ok(())
    }
}
