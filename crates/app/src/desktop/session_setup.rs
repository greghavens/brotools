//! The Session Setup window: how the session counts time and stores audio.
use super::*;
use brotools_engine::timecode::{Film, Rate, Timecode};
use brotools_engine::{Container, Depth, PanDepth};
use edits::Command;
use skin::*;

pub(super) const SIZE: egui::Vec2 = vec2(647., 174.);

pub(super) fn bits(depth: Depth) -> &'static str {
    match depth {
        Depth::Int16 => "16 Bit",
        Depth::Int24 => "24 Bit",
        Depth::Float => "32 Bit Float",
    }
}

pub(super) fn container(container: Container) -> &'static str {
    match container {
        Container::Wav => "BWF (.WAV)",
        Container::Aiff => "AIFF",
    }
}

#[derive(Default)]
pub(super) struct Setup {
    pub open: bool,
    /// A session start under way, as typed, and an earlier one that waits for
    /// what the clips should keep. Both are for the clock beside them.
    typed: Option<(Timecode, String)>,
    ask: Option<(Timecode, Timecode)>,
    correction: Option<i32>,
}

impl Setup {
    /// Another session takes no answers that were meant for this one.
    pub fn forget(&mut self) {
        (self.typed, self.ask, self.correction) = (None, None, None);
    }
    #[cfg(test)]
    pub fn pretend(&mut self, asks: bool) {
        self.ask = asks.then(Default::default);
    }
    pub fn asks(&self) -> bool {
        self.ask.is_some() || self.correction.is_some()
    }
}

impl Studio {
    /// Only the film scale changes. Nothing playing needs to stop.
    pub(super) fn set_film(&mut self, film: Film) {
        self.commit_pending_mix();
        if let Some(doc) = &mut self.doc
            && doc.grouping.film != film
        {
            self.history.record(doc.clone());
            doc.grouping.film = film;
            self.recovery.changed();
            self.status = format!(
                "Feet+Frames · {} fps · session begins at {}",
                film.rate.name(),
                Film::label(film.offset.into())
            );
        }
    }
    /// Draw the window. Returns a key meant for the session and a change to it.
    pub(super) fn setup_window(
        &mut self,
        ctx: &egui::Context,
        free: bool,
    ) -> (Option<Action>, Option<Action>) {
        if !self.setup.open || self.doc.is_none() {
            self.setup = Setup::default();
            return (None, None);
        }
        let mut act = None;
        let shell = window::Shell {
            id: egui::Id::new("Session Setup"),
            title: "Session Setup",
            size: SIZE,
            least: SIZE,
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            ui.add_enabled_ui(free, |ui| act = self.setup_face(ui).or(act.take()));
        });
        self.setup.open = open;
        if !open {
            // Its question is gone with it.
            self.setup.forget();
        }
        (key, act)
    }
    fn setup_face(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        self.time_delays();
        let doc = self.doc.as_ref()?;
        let code = doc.timecode;
        self.setup.typed.take_if(|t| t.0 != code);
        self.setup.ask.take_if(|a| a.0 != code);
        let (all, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
        let at = |top: f32, left: f32, h: f32, w: f32| {
            Rect::from_min_size(all.min + vec2(left + 5., top + 5.), vec2(w, h))
        };
        ui.painter().rect_filled(all, 0., FACE);
        let head = at(0., 0., 22., 637.);
        ui.painter().rect_filled(head, 0., BAR);
        let place = head.left_center() + vec2(8., 0.);
        text(ui, place, Align2::LEFT_CENTER, 11., HEAD, "Session Format");
        let name = |ui: &egui::Ui, top: f32, left: f32, wide: f32, word: &str| {
            let place = at(top, left, 16., wide).right_center();
            text(ui, place, Align2::RIGHT_CENTER, 10., LABEL, word);
        };

        let view = self.delays.view(doc, 0, self.preferences.delay_ms);
        let unit = if view.ms { "ms" } else { "samples" };
        let delay = format!("{} {unit}", view.written(self.delays.now.system as f64));
        let called = self.path.file_stem().unwrap_or_default();
        let called = called.to_string_lossy().into_owned();
        let end = doc.end().unwrap_or(self.end);
        let length = rulers::minutes(end, doc.sample_rate);
        let hz = f64::from(doc.sample_rate) / 1000.;
        for (top, left, wide, spot, word, value) in [
            (36., 0., 87., 91., "Sample Rate:", format!("{hz} kHz")),
            (84., 200., 93., 297., "System Delay:", delay),
            (108., 0., 87., 91., "Session Name:", called),
            (60., 415., 110., 529., "Session Length:", length),
        ] {
            name(ui, top, left, wide, word);
            let broad = word == "Session Name:";
            let place = at(
                top,
                spot,
                17.,
                if broad {
                    309.
                } else if left > 400. {
                    93.
                } else {
                    103.
                },
            );
            well(ui, place);
            let font = FontId::proportional(10.);
            let spot = place.left_center() + vec2(5., 0.);
            // A long name ends with its well.
            let inside = ui.painter().with_clip_rect(place);
            inside.text(spot, Align2::LEFT_CENTER, value, font, NUMBER);
        }

        let mut act = None;
        name(ui, 60., 0., 87., "Bit Depth:");
        let face = Key::new("Bit Depth", "What new recordings are written in");
        let press = window::plate(ui, at(60., 91., 17., 103.), face, bits(doc.bit_depth));
        window::choices(&press, |ui| {
            for depth in Depth::ALL {
                let on = depth == doc.bit_depth;
                if ui.selectable_label(on, bits(depth)).clicked() {
                    act = Some(Command::Bits(depth));
                    ui.close();
                }
            }
        });
        name(ui, 36., 200., 93., "Audio Format:");
        let face = Key::new("Audio Format", "What new recordings are written as");
        let press = window::plate(ui, at(36., 297., 17., 103.), face, container(doc.container));
        window::choices(&press, |ui| {
            for to in Container::ALL {
                let on = to == doc.container;
                if ui.selectable_label(on, container(to)).clicked() {
                    act = Some(Command::Container(to));
                    ui.close();
                }
            }
        });
        name(ui, 60., 200., 93., "Interleaved:");
        let mut on = !doc.split_stereo;
        let told = "New stereo recordings hold both sides in one file";
        let tick = ui.put(
            at(60., 297., 17., 17.),
            egui::Checkbox::without_text(&mut on),
        );
        if tick.on_hover_text(told).changed() {
            act = Some(Command::Interleaved(on));
        }
        name(ui, 84., 0., 87., "Pan Depth:");
        let face = Key::new("Pan Depth", "Level of a sound that is panned to the center");
        let show = |depth: PanDepth| format!("{:.1} dB", depth.decibels());
        let press = window::plate(ui, at(84., 91., 17., 103.), face, &show(doc.pan_depth));
        window::choices(&press, |ui| {
            for depth in PanDepth::ALL {
                let on = depth == doc.pan_depth;
                if ui.selectable_label(on, show(depth)).clicked() {
                    act = Some(Command::Depth(depth));
                    ui.close();
                }
            }
        });
        name(ui, 84., 415., 110., "Timecode Rate:");
        let face = Key::new("Timecode Rate", "Frames per second of the session");
        let word = format!("{} fps", code.rate.name());
        let press = window::plate(ui, at(84., 529., 17., 93.), face, &word);
        window::choices(&press, |ui| {
            for (rate, name) in Rate::ALL {
                let on = rate == code.rate;
                if ui.selectable_label(on, format!("{name} fps")).clicked() {
                    // What was typed may not exist at the new rate.
                    self.setup.typed = None;
                    act = Some(Command::Clock(code.at_rate(rate), false));
                    ui.close();
                }
            }
        });

        name(ui, 108., 415., 110., "Feet+Frames Rate:");
        let film = doc.grouping.film;
        let face = Key::new(
            "Feet+Frames Rate",
            "Film projector speed, independent of timecode",
        );
        let press = window::plate(
            ui,
            at(108., 529., 17., 93.),
            face,
            &format!("{} fps", film.rate.name()),
        );
        let mut projector = None;
        window::choices(&press, |ui| {
            for (rate, name) in Rate::ALL.into_iter().filter(|(r, _)| !r.drops()) {
                if ui
                    .selectable_label(rate == film.rate, format!("{name} fps"))
                    .clicked()
                {
                    projector = Some(Film { rate, ..film });
                    ui.close();
                }
            }
        });
        name(ui, 36., 415., 110., "Session Start:");
        let shown = code.rate.show(code.start);
        let typed = self.setup.typed.clone();
        let mut typed = typed.map_or(shown, |t| t.1);
        let read = code.rate.read(&typed);
        let edit = egui::TextEdit::singleline(&mut typed)
            .id_salt("Session Start")
            .text_color(if read.is_some() { NUMBER } else { RED })
            .font(FontId::proportional(11.));
        let edit = ui.put(at(36., 528., 17., 94.), edit);
        if edit.changed() {
            self.setup.typed = Some((code, typed));
        } else if edit.lost_focus() {
            let given_up = ui.input(|i| i.key_pressed(egui::Key::Escape));
            // What cannot be read stays, in red, unless it is given up.
            if let Some(start) = read.filter(|_| !given_up) {
                self.setup.typed = None;
                let to = Timecode { start, ..code };
                if start < code.start && !doc.tracks.is_empty() {
                    self.setup.ask = Some((code, to));
                } else if to != code {
                    act = Some(Command::Clock(to, false));
                }
            } else if given_up {
                self.setup.typed = None;
            }
        }
        let button = window::plate(
            ui,
            at(137., 8., 21., 152.),
            Key::new(
                "Re-Clock Session",
                "Correct steady drift against picture or another reference",
            ),
            "Re-Clock Session…",
        );
        if button.clicked() && self.setup.ask.is_none() {
            self.setup.correction = Some(0);
        }
        if let Some(ppm) = &mut self.setup.correction {
            let mut done = false;
            let modal=egui::Modal::new(egui::Id::new("reclock session")).show(ui.ctx(),|ui|{
                ui.set_width(430.);
                ui.heading("Re-Clock Session");
                ui.label("Correct steady drift from sample zero. Picture, timecode and source files stay fixed. Positive values lengthen playback.");
                ui.horizontal(|ui|{
                    ui.label("Duration correction");
                    ui.add(egui::DragValue::new(ppm).range(-2000..=2000).suffix(" ppm"));
                });
                let change=(end as f64/f64::from(doc.sample_rate))*f64::from(*ppm)/1000.;
                ui.label(format!("At {end} samples the shift is {change:+.3} ms."));
                ui.label("Audio uses real-time Varispeed, so pitch follows speed. Automation, memory locations and active MIDI tempos follow the correction. MIDI tempos round to whole microseconds per beat.");
                ui.horizontal(|ui|{
                    if ui.add_enabled(*ppm!=0,egui::Button::new("Re-Clock")).clicked(){
                        act=Some(Command::Reclock(*ppm));
                        done=true;
                    }
                    done|=ui.button("Cancel").clicked();
                });
            });
            if done || modal.should_close() {
                self.setup.correction = None;
            }
        }
        if let Some((_, to)) = self.setup.ask {
            let mut done = false;
            let modal = egui::Modal::new(egui::Id::new("start choice")).show(ui.ctx(), |ui| {
                ui.set_width(420.);
                ui.label("The new start adds time ahead of the clips. What should they keep?");
                ui.horizontal(|ui| {
                    for (name, keep) in [
                        ("Maintain Timecode", true),
                        ("Maintain Relative Position", false),
                    ] {
                        if ui.button(name).clicked() {
                            act = Some(Command::Clock(to, keep));
                            done = true;
                        }
                    }
                    done |= ui.button("Cancel").clicked();
                });
            });
            if done || modal.should_close() {
                self.setup.ask = None;
            }
        }
        if let Some(film) = projector {
            self.set_film(film);
        }
        act.map(Action::Command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio() -> Result<(Studio, tempfile::TempDir)> {
        let dir = tempfile::tempdir()?;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let file = dir.path().join("Kick.wav");
        let mut wav = hound::WavWriter::create(&file, spec)?;
        (0..9600).try_for_each(|n| wav.write_sample((n % 90) as i16))?;
        wav.finalize()?;
        let mut studio = Studio::default();
        let path = dir.path().join("setup.brotools");
        Session::stems(&path, &[file])?.save_new(&path)?;
        studio.run(Action::Open(path))?;
        studio.setup.open = true;
        Ok((studio, dir))
    }
    /// Draw once. Returns all words with their places.
    fn frame(
        ctx: &egui::Context,
        studio: &mut Studio,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200., 700.))),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| _ = studio.floats(ctx, true));
        let words = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                t.visual_bounding_rect().center(),
            )),
            _ => None,
        });
        words.collect()
    }
    fn click(ctx: &egui::Context, studio: &mut Studio, word: &str) {
        frame(ctx, studio, vec![]);
        let words = frame(ctx, studio, vec![]);
        let found = words.iter().rev().find(|w| w.0 == word);
        let pos = found.unwrap_or_else(|| panic!("{word}: {words:?}")).1;
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(ctx, studio, vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, studio, vec![button(true)]);
        frame(ctx, studio, vec![button(false)]);
        frame(ctx, studio, vec![]);
    }
    fn press(ctx: &egui::Context, studio: &mut Studio, key: egui::Key, held: egui::Modifiers) {
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: held,
        };
        frame(ctx, studio, vec![event]);
        frame(ctx, studio, vec![]);
    }
    fn write(ctx: &egui::Context, studio: &mut Studio, from: &str, to: &str) {
        click(ctx, studio, from);
        press(ctx, studio, egui::Key::A, egui::Modifiers::COMMAND);
        frame(ctx, studio, vec![egui::Event::Text(to.into())]);
    }
    fn code(studio: &Studio) -> String {
        let doc = studio.doc.as_ref().unwrap();
        format!(
            "{} {}",
            doc.timecode.rate.name(),
            doc.timecode.show(0, 48_000)
        )
    }

    #[test]
    fn film_can_have_its_own_rate_and_zero() -> Result<()> {
        use edit_dialogs::Dialog;
        let (mut studio, dir) = studio()?;
        let ctx = egui::Context::default();
        click(&ctx, &mut studio, "24 fps");
        click(&ctx, &mut studio, "23.976 fps");
        assert_eq!(
            studio.doc.as_ref().unwrap().grouping.film.rate.name(),
            "23.976"
        );
        studio.setup.open = false;
        studio.cursor = 200;
        studio.span = Some(tools::Span::over(0..=0, &(3500..8000)));
        studio.ask_film_position();
        let submit = |studio: &mut Studio, key| {
            let event = egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            };
            let _ = ctx.run(
                egui::RawInput {
                    events: vec![event],
                    ..Default::default()
                },
                |ctx| studio.edit_dialog(ctx),
            );
        };
        let Some(Dialog::FilmPosition { sample, text }) = &mut studio.editing.dialog else {
            panic!()
        };
        assert_eq!((*sample, text.as_str()), (4004, "0+02"));
        *text = "0+16".into();
        submit(&mut studio, egui::Key::Enter);
        assert_eq!(studio.doc.as_ref().unwrap().grouping.film.offset, 0);
        let Some(Dialog::FilmPosition { text, .. }) = &mut studio.editing.dialog else {
            panic!()
        };
        *text = "-0+01".into();
        submit(&mut studio, egui::Key::Enter);
        let doc = studio.doc.as_ref().unwrap();
        assert_eq!(doc.grouping.film.offset, -3);
        let path = dir.path().join("reel.brotools");
        doc.save_new(&path)?;
        let restored = Session::load(&path)?;
        assert_eq!(restored.grouping.film, doc.grouping.film);
        assert_eq!(doc.tracks[0].clips[0].start, 0);
        assert_eq!(code(&studio), "30 00:00:00:00");
        assert_eq!(studio.cursor, 200);
        assert_eq!(studio.timeline_range(), Some(3500..8000));
        studio.span = None;
        studio.ask_film_position();
        let Some(Dialog::FilmPosition { sample, text }) = &mut studio.editing.dialog else {
            panic!()
        };
        assert_eq!((*sample, text.as_str()), (0, "-0+03"));
        *text = "0+00".into();
        submit(&mut studio, egui::Key::Escape);
        assert!(studio.editing.dialog.is_none());
        assert_eq!(studio.doc.as_ref().unwrap().grouping.film.offset, -3);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref().unwrap().grouping.film.offset, 0);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref().unwrap().grouping.film, Film::default());
        Ok(())
    }

    #[test]
    fn the_rate_and_the_start_change_and_undo_takes_them_back() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let ctx = egui::Context::default();
        let enter = (egui::Key::Enter, egui::Modifiers::NONE);
        studio.transport_status = "Playing".into();
        let peaks = studio.peaks.as_ptr();
        click(&ctx, &mut studio, "30 fps");
        click(&ctx, &mut studio, "29.97 drop fps");
        assert_eq!(code(&studio), "29.97 drop 00:00:00;00");
        // A later start asks nothing, and the clips stay.
        write(&ctx, &mut studio, "00:00:00;00", "1:00:00:00");
        assert_eq!(code(&studio), "29.97 drop 00:00:00;00");
        press(&ctx, &mut studio, enter.0, enter.1);
        assert_eq!(code(&studio), "29.97 drop 01:00:00;00");
        assert_eq!(studio.doc.as_ref().unwrap().tracks[0].clips[0].start, 0);
        // None of it loads anything again or stops the transport.
        assert_eq!(studio.peaks.as_ptr(), peaks);
        assert_eq!(studio.transport_status, "Playing");
        // A number that drop frame skips is no start.
        write(&ctx, &mut studio, "01:00:00;00", "01:01:00;00");
        press(&ctx, &mut studio, enter.0, enter.1);
        assert_eq!(code(&studio), "29.97 drop 01:00:00;00");
        press(&ctx, &mut studio, egui::Key::Escape, enter.1);
        studio.run(Action::Undo(false))?;
        assert_eq!(code(&studio), "29.97 drop 00:00:00;00");
        studio.run(Action::Undo(false))?;
        assert_eq!(code(&studio), "30 00:00:00:00");
        Ok(())
    }
    #[test]
    fn the_pan_depth_changes_the_center_of_all_tracks() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let pan = brotools_engine::Pan {
            left: 0.,
            right: None,
            center: -3.,
        };
        studio.doc.as_mut().unwrap().tracks[0].pan = Some(pan);
        let ctx = egui::Context::default();
        click(&ctx, &mut studio, "-3.0 dB");
        click(&ctx, &mut studio, "-6.0 dB");
        let doc = studio.doc.as_ref().unwrap();
        assert_eq!(doc.pan_depth, PanDepth::Mono);
        assert_eq!(doc.tracks[0].pan.unwrap().center, -6.);
        studio.run(Action::Undo(false))?;
        let doc = studio.doc.as_ref().unwrap();
        assert_eq!(doc.pan_depth, PanDepth::Power);
        assert_eq!(doc.tracks[0].pan, Some(pan));
        Ok(())
    }
    #[test]
    fn the_bit_depth_is_a_choice_that_can_be_undone() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let ctx = egui::Context::default();
        click(&ctx, &mut studio, "32 Bit Float");
        click(&ctx, &mut studio, "24 Bit");
        assert_eq!(studio.doc.as_ref().unwrap().bit_depth, Depth::Int24);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref().unwrap().bit_depth, Depth::Float);
        Ok(())
    }
    #[test]
    fn the_audio_format_is_a_choice_that_can_be_undone() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let ctx = egui::Context::default();
        click(&ctx, &mut studio, "BWF (.WAV)");
        click(&ctx, &mut studio, "AIFF");
        assert_eq!(studio.doc.as_ref().unwrap().container, Container::Aiff);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref().unwrap().container, Container::Wav);
        Ok(())
    }
    #[test]
    fn interleaving_can_be_turned_off_and_undone() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        for on in [false, true] {
            studio.run(Action::Command(Command::Interleaved(on)))?;
            assert_eq!(studio.doc.as_ref().unwrap().split_stereo, !on);
        }
        studio.run(Action::Undo(false))?;
        assert!(studio.doc.as_ref().unwrap().split_stereo);
        Ok(())
    }
    #[test]
    fn session_clock_correction_undo_restores_the_original_recording() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let before = studio.doc.clone().unwrap();
        studio.run(Action::Command(Command::Reclock(-1000)))?;
        let next = studio.doc.as_ref().unwrap();
        assert_eq!(next.tracks[0].clips[0].frames, 9590);
        assert_eq!(next.sample_rate, before.sample_rate);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref(), Some(&before));
        Ok(())
    }

    #[test]
    fn a_question_does_not_outlive_its_session() -> Result<()> {
        let (mut studio, dir) = studio()?;
        let rate = Rate::default();
        let hour = |h: u64| Timecode {
            rate,
            start: rate.day() / 24 * h,
        };
        studio.run(Action::Command(Command::Clock(hour(1), false)))?;
        let old = studio.doc.as_ref().unwrap().timecode;
        studio.setup.ask = Some((old, hour(0)));
        studio.setup.typed = Some((old, "00:59:00:00".into()));
        // Another session with the very same clock.
        let mut doc = studio.doc.clone().unwrap();
        doc.tracks.truncate(1);
        let other = dir.path().join("other.brotools");
        doc.save_new(&other)?;
        studio.saved = studio.doc.clone();
        studio.run(Action::Open(other))?;
        assert!(studio.setup.ask.is_none() && studio.setup.typed.is_none());
        // Undo and the like change the clock under a question.
        studio.setup.open = true;
        studio.setup.ask = Some((hour(5), hour(0)));
        frame(&egui::Context::default(), &mut studio, vec![]);
        assert!(studio.setup.ask.is_none());
        Ok(())
    }
    #[test]
    fn files_land_at_their_original_time_of_day() -> Result<()> {
        let (mut studio, dir) = studio()?;
        let rate = Rate::default();
        let start = rate.day() / 24;
        studio.run(Action::Command(Command::Clock(
            Timecode { rate, start },
            false,
        )))?;
        let take = |name: &str, time| -> Result<PathBuf> {
            let path = dir.path().join(name);
            let mut open = std::fs::File::options();
            let file = open.read(true).write(true).create_new(true).open(&path)?;
            let mut wav = brotools_engine::WavTake::new(&file, 1, 48_000)?;
            (0..480).try_for_each(|n| wav.write_sample((n % 9) as f32 / 9.))?;
            wav.flush()?;
            drop(wav);
            brotools_engine::stamp(&file, time)?;
            Ok(path)
        };
        let on_time = take("Take.wav", 172_800_700)?;
        studio.run(Action::Import(vec![on_time], true))?;
        let doc = studio.doc.clone().unwrap();
        assert_eq!(doc.tracks.last().unwrap().clips[0].start, 700);
        // Earlier than the session, so there is no place for it.
        let early = take("Early.wav", 172_799_999)?;
        let told = studio.run(Action::Import(vec![early], true)).unwrap_err();
        assert!(
            told.to_string()
                .contains("before the session starts at 01:00:00:00")
        );
        assert_eq!(studio.doc.unwrap().tracks.len(), doc.tracks.len());
        Ok(())
    }
    #[test]
    fn an_aiff_joins_the_open_session_as_it_is() -> Result<()> {
        let (mut studio, dir) = studio()?;
        // One channel at 48 kHz in 16 bits, and three frames.
        let mut file = b"FORM\0\0\0\x34AIFFCOMM\0\0\0\x12\0\x01\0\0\0\x03\0\x10".to_vec();
        file.extend(b"\x40\x0e\xbb\x80\0\0\0\0\0\0");
        file.extend(b"SSND\0\0\0\x0e\0\0\0\0\0\0\0\0\x40\0\xc0\0\x20\0");
        let path = dir.path().join("Horn.AIF");
        std::fs::write(&path, &file)?;
        let before = studio.doc.clone().unwrap().tracks.len();
        // Neither asks to save first, nor opens a session of its own.
        studio.run(Action::Open(path.clone()))?;
        let doc = studio.doc.clone().unwrap();
        assert_eq!(doc.tracks.len(), before + 1);
        let track = doc.tracks.last().unwrap();
        assert_eq!((track.name.as_str(), track.clips[0].frames), ("Horn", 3));
        assert!(track.clips[0].media.ends_with("Horn.AIF"));
        assert_eq!(std::fs::read(path)?, file);
        Ok(())
    }
    #[test]
    fn an_earlier_start_asks_what_the_clips_keep() -> Result<()> {
        let ctx = egui::Context::default();
        for (choice, start, clip) in [
            ("Maintain Timecode", "00:59:50:00", 480_000),
            ("Maintain Relative Position", "00:59:50:00", 0),
            ("Cancel", "01:00:00:00", 0),
        ] {
            let (mut studio, _dir) = studio()?;
            let code = Timecode {
                start: 108_000,
                ..Default::default()
            };
            studio.run(Action::Command(Command::Clock(code, false)))?;
            write(&ctx, &mut studio, "01:00:00:00", "00:59:50:00");
            press(&ctx, &mut studio, egui::Key::Enter, Default::default());
            click(&ctx, &mut studio, choice);
            let doc = studio.doc.as_ref().unwrap();
            assert_eq!(doc.timecode.show(0, 48_000), start, "{choice}");
            assert_eq!(doc.tracks[0].clips[0].start, clip, "{choice}");
            assert!(studio.setup.ask.is_none());
        }
        Ok(())
    }
}
