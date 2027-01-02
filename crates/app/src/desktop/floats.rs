//! Windows that stay open beside the main one: the Transport, the Big Counter
//! and the Undo History.
use super::*;
use menus::later;
use rulers::Bars;
use skin::*;
use toolbar::{BLUE, Form, at};

/// What the Transport window shows beside the buttons.
pub(super) struct Parts {
    counters: bool,
    pub(super) midi: bool,
    meters: bool,
    expanded: bool,
    /// One of the window's menus is open.
    menu: bool,
}
impl Default for Parts {
    fn default() -> Self {
        Self {
            counters: false,
            midi: false,
            meters: false,
            expanded: true,
            menu: false,
        }
    }
}
/// Room for the button of the window's own menu.
const MENU: f32 = 20.;
/// Room for the longest menu under its button.
const MENU_HIGH: f32 = 190.;
impl Parts {
    fn widths(&self) -> [(bool, f32); 4] {
        [
            (true, 325.),
            (self.counters, 180.),
            (self.midi, if self.expanded { 163. } else { 160. }),
            (self.meters, if self.expanded { 48. } else { 46. }),
        ]
    }
    fn size(&self) -> egui::Vec2 {
        let shown = self.widths().into_iter().filter(|w| w.0);
        let wide = shown.map(|w| w.1).sum::<f32>() + MENU;
        vec2(wide, if self.expanded { 102. } else { 46. })
    }
    /// A menu cannot leave its window, so the window makes room for it.
    fn window(&self) -> egui::Vec2 {
        let least = if self.menu { MENU_HIGH } else { 0. };
        vec2(self.size().x, self.size().y.max(least))
    }
    /// What is stored of it in a window configuration.
    pub fn switches(&mut self) -> Vec<(&'static str, &mut bool)> {
        vec![
            ("counters", &mut self.counters),
            ("midi", &mut self.midi),
            ("meters", &mut self.meters),
            ("expanded", &mut self.expanded),
        ]
    }
    pub fn choices(&mut self, ui: &mut egui::Ui) {
        menus::checks(
            ui,
            &mut [
                (&mut self.counters, "Counters"),
                (&mut self.midi, "MIDI Controls"),
                (&mut self.meters, "Output Meters"),
                (&mut self.expanded, "Expanded"),
            ],
        );
        later(ui, &["Synchronization"]);
    }
}

#[derive(Default)]
pub(super) struct Floats {
    pub transport: bool,
    pub parts: Parts,
    pub counter: bool,
    pub undo: bool,
    pub automation: bool,
    /// All floating windows are hidden, and a command asked for one of them.
    pub hidden: bool,
    pub asked: bool,
    /// Show when each operation was made.
    times: bool,
    steps: Vec<brotools_engine::Step>,
    /// The state of the history that `steps` was read from.
    seen: Option<u64>,
}

fn float(
    ctx: &egui::Context,
    name: &str,
    size: egui::Vec2,
    least: egui::Vec2,
    add: impl FnMut(&mut egui::Ui),
) -> (bool, Option<Action>) {
    let id = egui::Id::new(name);
    let shell = window::Shell {
        id,
        title: name,
        size,
        least,
    };
    window::show(ctx, &shell, add)
}

impl Studio {
    /// `free` is false while a dialog or a recording holds the session. Returns
    /// whether a key that stops a recording was pressed in one of them then.
    /// Shows all floating windows again if they are hidden, for a command that is about one.
    /// Returns whether they were.
    pub(super) fn reveals(&mut self) -> bool {
        self.floats.asked |= self.floats.hidden;
        self.floats.hidden
    }
    /// Whether a window is open after the command that opens and closes it. One that is
    /// hidden only shows.
    pub(super) fn turned(&mut self, open: bool) -> bool {
        !open || self.reveals()
    }
    pub(super) fn floats(&mut self, ctx: &egui::Context, free: bool) -> bool {
        self.fit_grid();
        let mut act = None;
        let mut keys = [const { None }; 18];
        // It also stops a take on armed tracks.
        let open = free && !self.asked();
        if self.floats.transport {
            let size = self.floats.parts.window();
            (self.floats.transport, keys[0]) = float(ctx, "Transport", size, size, |ui| {
                self.transport_face(ui, open)
            });
        }
        // The Transport may just have started a take, or opened a dialog.
        // Sends go on being mixed during a take, as in the main window.
        let mixes = free && !self.asked();
        let free = free && !self.taken();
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
        keys[3] = self.plugin_windows(ctx, free);
        keys[5] = self.usage_window(ctx);
        keys[16] = self.master_meter_window(ctx);
        let paint;
        (keys[4], paint) = self.palette_window(ctx, free);
        let clock;
        (keys[6], clock) = self.setup_window(ctx, free);
        keys[7] = self.preferences_window(ctx);
        keys[13] = self.keys_window(ctx);
        keys[14] = self.memory_window(ctx, free);
        keys[15] = self.configuration_list(ctx, free);
        keys[11] = self.hardware_window(ctx, free);
        keys[17] = self.surround_window(ctx, free);
        let beats;
        (keys[8], beats) = self.detective_window(ctx, free);
        keys[9] = self.send_windows(ctx, mixes);
        keys[10] = self.automation_window(ctx, mixes);
        keys[12] = self.video_window(ctx);
        if !self.floats.undo {
            self.floats.seen = None;
            self.floats.steps.clear();
        }
        let mut key = keys.into_iter().flatten().next();
        if let Some(cancel) = key.take_if(|k| matches!(k, Action::Cancel)) {
            self.window_key(cancel, free);
        }
        let act = act.or(paint).or(clock).or(beats).filter(|_| free);
        act.or(key).is_some_and(|act| self.window_key(act, free))
    }
    fn transport_face(&mut self, ui: &mut egui::Ui, open: bool) {
        let size = self.floats.parts.window();
        let (all, back) = ui.allocate_exact_size(size, egui::Sense::click());
        ui.painter().rect_filled(all, 0., BAR);
        egui::Popup::context_menu(&back)
            .show(|ui| window::scrolled(ui, |ui| self.floats.parts.choices(ui)));
        let full = self.floats.parts.expanded;
        let form = if full { Form::Full } else { Form::Short };
        let mut o = all.min;
        for (n, (shown, wide)) in self.floats.parts.widths().into_iter().enumerate() {
            if !shown {
                continue;
            }
            match n {
                0 => _ = ui.add_enabled_ui(open, |ui| self.transport(ui, o, form)),
                1 => self.both_counters(ui, o, full),
                2 => self.midi_controls(ui, o, full),
                _ => self.output_meter(ui, o, full),
            }
            o.x += wide;
            divider(
                ui,
                o.x - 2.,
                all.top()..=all.top() + self.floats.parts.size().y,
            );
        }
        let place = at(o, 4., 2., 16., 16.);
        let press = ui.interact(place, ui.id().with("options"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Transport Window menu")
        });
        icons::mark(ui, place, "menu-round", LABEL);
        window::choices(&press, |ui| self.floats.parts.choices(ui));
        // Inside the main window a menu may leave this one.
        let alone = ui.ctx().viewport_id() != egui::ViewportId::ROOT;
        let menu = alone && egui::Popup::is_any_open(ui.ctx());
        if menu != self.floats.parts.menu {
            self.floats.parts.menu = menu;
            // The main window sets the size of this one.
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
    /// The main counter over the second one.
    fn both_counters(&mut self, ui: &mut egui::Ui, o: egui::Pos2, full: bool) {
        let top = if full { 11. } else { 4. };
        let sub = (57., "Sub counter units", &mut self.sub_units);
        let main = (top, "Counter units", &mut self.units);
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        for (top, name, units) in [main, sub].into_iter().take(1 + usize::from(full)) {
            well(ui, at(o, top, 9., 38., 161.));
            let value = rulers::show(*units, self.cursor, &bars);
            let spot = o + vec2(142., top + 19.);
            text(ui, spot, egui::Align2::RIGHT_CENTER, 20., NUMBER, &value);
            let place = at(o, top + 6., 150., 24., 13.);
            Self::unit_menu(ui, place, name, units);
        }
    }
    pub(super) fn midi_controls(&mut self, ui: &mut egui::Ui, o: egui::Pos2, full: bool) {
        use egui::Align2;
        if full {
            well(ui, at(o, 11., 8., 48., 145.));
            let empty = blank();
            let doc = self.doc.as_ref().unwrap_or(&empty);
            let bars = Bars::new(doc, &self.score);
            let (beats, unit) = bars.signature(self.cursor);
            let micros = self.score.tempo_at_tick(bars.tick(self.cursor));
            let tempo = 60_000_000. / f64::from(micros.max(1));
            let count = self.count_shown();
            let rows = [
                (34., "Meter", format!("{beats}/{unit}"), C::WHITE),
                (45., "Tempo", format!("{tempo:.4}"), C::WHITE),
            ];
            for (y, name, value, ink) in rows {
                text(ui, o + vec2(65., y), Align2::RIGHT_CENTER, 9., ink, name);
                let spot = o + vec2(143., y);
                text(ui, spot, Align2::RIGHT_CENTER, 11., NUMBER, &value);
            }
            icons::mark(ui, at(o, 39., 70., 12., 12.), "note-quarter", NUMBER);
            if doc.manual_tempo().is_some() {
                let place = at(o, 39., 8., 14., 137.);
                let turn = ui.interact(place, ui.id().with("manual bpm"), egui::Sense::click());
                if turn
                    .on_hover_text("Manual Tempo · click to enter BPM or tap a tempo")
                    .clicked()
                {
                    self.open_manual();
                }
            }
            self.count_field(ui, at(o, 18., 8., 11., 137.), &count);
        }
        let top = if full { 72. } else { 13. };
        let place = at(o, top, 46., 20., 31.);
        let on = self.click.on;
        let press = key(
            ui,
            place,
            Key::new("Metronome Click", "Metronome Click").lit(on, BLUE),
        );
        icons::mark(ui, place, "metronome", if on { C::WHITE } else { LABEL });
        if press.double_clicked() {
            // The first of both clicks has turned it over.
            self.turn_click();
            self.open_count();
        } else if press.clicked() {
            self.turn_click();
        }
        let place = at(o, top, 11., 20., 31.);
        let on = self.tape.wait.on;
        let lit = on && (!self.waiting() || arm::blink(ui));
        let help = "Wait for Note · recording starts with the first note · F11";
        let press = key(ui, place, Key::new(wait::NAME, help).lit(lit, BLUE));
        icons::mark(
            ui,
            place,
            "wait-for-note",
            if lit { C::WHITE } else { LABEL },
        );
        if press.clicked() && !self.refuse_take(&Action::Wait) {
            self.turn_wait();
        }
        let on = self.conductor();
        let help = if on {
            "Conductor · click to switch to Manual Tempo"
        } else {
            "Enable the Conductor to follow the tempo map"
        };
        let place = at(o, top, 116., 20., 31.);
        let can_change = self.doc.is_some() && !self.takes() && !self.waiting();
        let press = key(
            ui,
            place,
            Key::new("Tempo Ruler Enable", help)
                .lit(on, BLUE)
                .enabled(can_change),
        );
        icons::mark(ui, place, "conductor", if on { C::WHITE } else { LABEL });
        if press.clicked() && can_change {
            self.turn_conductor();
        }
        self.merge_key(ui, at(o, top, 81., 20., 31.));
    }
    pub(super) fn output_meter(&mut self, ui: &mut egui::Ui, o: egui::Pos2, full: bool) {
        let (area, bars) = match full {
            true => (at(o, 10., 8., 85., 30.), at(o, 18., 14., 68., 18.)),
            false => (at(o, 6., 8., 38., 30.), at(o, 9., 14., 32., 18.)),
        };
        well(ui, area);
        // A plain take has no output of its own.
        let (level, clipped) = match self.recording {
            Some(_) => Default::default(),
            None => self.meters.output,
        };
        if mix::show_meter(ui, bars, level, clipped).is_some() {
            self.meters.output.1 = [false; 2];
        }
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
        Self::unit_menu(ui, place, "Counter units", &mut self.units);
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
    fn start_and_space_pause_in_every_window() {
        use egui::{Key, Modifiers};
        for (held, wanted) in [(Modifiers::CTRL, true), (Modifiers::NONE, false)] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                modifiers: held,
                events: vec![egui::Event::Key {
                    key: Key::Space,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: held,
                }],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                let found = ctx.input_mut(window::tape_key);
                assert_eq!(matches!(found, Some(Action::Pause)), wanted);
                assert_eq!(found.is_some(), wanted);
                // The windows would take what is left for Play.
                let left = ctx.input(|i| i.key_pressed(Key::Space));
                assert_eq!(left, !wanted);
            });
        }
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
    /// The Transport alone in a window at the corner, and where its parts are.
    fn face(
        ctx: &egui::Context,
        studio: &mut Studio,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000., 700.))),
            time: Some(time),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            let frame = egui::Frame::NONE;
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                studio.transport_face(ui, true);
            });
        })
    }
    fn press(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        let button = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        vec![egui::Event::PointerMoved(pos), button]
    }
    #[test]
    fn conductor_switch_and_manual_taps_only_change_the_active_clock() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.floats.parts.midi = true;
        let mut doc = studio.doc.clone().unwrap();
        doc.set_tempo(0, Some(400_000))?;
        doc.set_tempo(960, Some(750_000))?;
        studio.refresh(doc, studio.path.clone(), studio.pool.clone())?;
        let events = studio.score.tempo_events();
        let ctx = egui::Context::default();
        face(&ctx, &mut studio, 0., vec![]);
        let button = pos2(325. + 130., 82.);
        face(&ctx, &mut studio, 0.1, press(button, true));
        face(&ctx, &mut studio, 0.2, press(button, false));
        assert!(!studio.conductor(), "{}", studio.status);
        assert_eq!(studio.score.tempo_events(), [(0, 0, 500_000)]);
        studio.open_tempo();
        assert!(studio.tempo.is_none());
        studio.ask_beat();
        assert!(studio.editing.dialog.is_none());
        studio.open_harmony(false);
        assert!(studio.tempo.take().is_some());
        face(&ctx, &mut studio, 0.3, vec![]);
        let field = pos2(325. + 114., 46.);
        face(&ctx, &mut studio, 0.4, press(field, true));
        face(&ctx, &mut studio, 0.5, press(field, false));
        assert!(studio.tempo.is_some());
        let key = |studio: &mut Studio, time, key, pressed| {
            let event = egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            };
            let input = egui::RawInput {
                time: Some(time),
                events: vec![event],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| studio.edit_tempo(ctx));
        };
        for now in [1., 1.75, 2.5] {
            key(&mut studio, now, egui::Key::T, true);
            key(&mut studio, now + 0.1, egui::Key::T, false);
        }
        key(&mut studio, 2.8, egui::Key::Enter, true);
        assert_eq!(studio.score.tempo_events(), [(0, 0, 750_000)]);
        studio.turn_conductor();
        assert_eq!(studio.score.tempo_events(), events);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.score.tempo_events(), [(0, 0, 750_000)]);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.score.tempo_events(), [(0, 0, 500_000)]);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.score.tempo_events(), events);
        Ok(())
    }
    #[test]
    fn every_form_of_the_transport_keeps_inside_its_window() -> Result<()> {
        for n in 0..16u8 {
            let on = |bit: u8| n & 1 << bit != 0;
            let (mut studio, _dir) = studio()?;
            studio.sub_units = rulers::Units::Samples;
            studio.cursor = 1234;
            studio.floats.parts = Parts {
                counters: on(0),
                midi: on(1),
                meters: on(2),
                expanded: on(3),
                menu: false,
            };
            let ctx = egui::Context::default();
            let _ = face(&ctx, &mut studio, 0., vec![]);
            let out = face(&ctx, &mut studio, 1., vec![]);
            let all = Rect::from_min_size(egui::Pos2::ZERO, studio.floats.parts.size());
            let mut words = Vec::new();
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape {
                    let place = Rect::from_min_size(t.pos, t.galley.size());
                    assert!(all.contains_rect(place), "{n}: {}", t.galley.text());
                    words.push(t.galley.text().to_owned());
                }
            }
            let shown = |word: &str| words.iter().any(|w| w == word);
            assert_eq!(shown("Pre-roll"), on(3));
            // The second counter needs the lower half.
            assert_eq!(shown("1234"), on(0) && on(3));
            assert_eq!(shown("4/4"), on(1) && on(3));
            assert_eq!(shown("120.0000"), on(1) && on(3));
        }
        Ok(())
    }
    #[test]
    fn the_transport_shows_what_is_selected_and_not_the_loop() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.units = rulers::Units::Samples;
        let mut span = tools::Span::new(0, 100);
        span.extend(0, 700);
        studio.span = Some(span);
        let ctx = egui::Context::default();
        for looped in [None, Some(5..9)] {
            studio.cycle.recall(looped);
            let out = face(&ctx, &mut studio, 0., vec![]);
            let words = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            });
            let words: Vec<_> = words.collect();
            for value in ["100", "700", "600"] {
                assert!(words.contains(&value), "{value} in {words:?}");
            }
        }
        Ok(())
    }
    #[test]
    fn the_small_transport_makes_room_for_its_menu() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.floats.parts.expanded = false;
        let ctx = egui::Context::default();
        let id = egui::ViewportId(egui::Id::new("Transport"));
        let least = studio.floats.parts.window();
        assert_eq!(least.y, 46.);
        let pos = egui::pos2(least.x - 10., 12.);
        let run = |studio: &mut Studio, events| {
            let mut input = egui::RawInput {
                viewport_id: id,
                // As the window manager follows the size asked for.
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    studio.floats.parts.window(),
                )),
                events,
                ..Default::default()
            };
            input.viewports.insert(id, Default::default());
            ctx.run(input, |ctx| {
                let frame = egui::Frame::NONE;
                egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                    studio.transport_face(ui, true);
                });
            })
        };
        let events = [vec![], vec![], press(pos, true), press(pos, false)];
        for events in events {
            let _ = run(&mut studio, events);
        }
        (0..4).for_each(|_| _ = run(&mut studio, vec![]));
        let out = run(&mut studio, vec![]);
        let last = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Expanded" => {
                Some((Rect::from_min_size(t.pos, t.galley.size()), s.clip_rect))
            }
            _ => None,
        });
        let (place, seen) = last.expect("the last choice");
        let all = Rect::from_min_size(egui::Pos2::ZERO, studio.floats.parts.window());
        assert!(seen.contains_rect(place) && all.contains_rect(place));
        let _ = run(&mut studio, press(place.center(), true));
        let _ = run(&mut studio, press(place.center(), false));
        assert!(studio.floats.parts.expanded);
        (0..3).for_each(|_| _ = run(&mut studio, vec![]));
        assert_eq!(studio.floats.parts.window().y, 102.);
        Ok(())
    }
    #[test]
    fn a_menu_of_the_main_window_leaves_the_transport_as_it_is() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.floats.parts.expanded = false;
        let ctx = egui::Context::default();
        egui::Popup::open_id(&ctx, egui::Id::new("some menu"));
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::Popup::open_id(ui.ctx(), egui::Id::new("some menu"));
                assert!(egui::Popup::is_any_open(ui.ctx()));
                studio.transport_face(ui, true);
            });
        });
        assert_eq!(studio.floats.parts.window().y, 46.);
        Ok(())
    }
    #[test]
    fn a_click_winds_one_step_and_holding_goes_on() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.end = 48_000 * 60;
        // Two seconds a bar.
        for (units, step) in [
            (rulers::Units::Bars, 96_000),
            (rulers::Units::Minutes, 48_000),
            (rulers::Units::Timecode, 1_600),
        ] {
            studio.units = units;
            studio.cursor = 200_000;
            let ctx = egui::Context::default();
            let (back, on) = (egui::pos2(101., 26.), egui::pos2(136., 26.));
            let mut time = 0.;
            let mut run = |studio: &mut Studio, events| {
                time += 0.05;
                let _ = face(&ctx, studio, time, events);
            };
            run(&mut studio, vec![]);
            run(&mut studio, vec![]);
            for (pos, want) in [
                (on, 200_000 + step),
                (back, 200_000),
                (back, 200_000 - step),
            ] {
                run(&mut studio, vec![egui::Event::PointerMoved(pos)]);
                run(&mut studio, press(pos, true));
                run(&mut studio, press(pos, false));
                run(&mut studio, vec![]);
                assert_eq!(studio.cursor, want);
            }
            // A quick hand goes down and up within one frame.
            let at = studio.cursor;
            run(&mut studio, vec![egui::Event::PointerMoved(on)]);
            let both = [press(on, true), press(on, false)].concat();
            run(&mut studio, both);
            run(&mut studio, vec![]);
            assert_eq!(studio.cursor, at + step);
            // The end of one click and all of the next.
            let at = studio.cursor;
            run(&mut studio, press(on, true));
            let rest = [press(on, false), press(on, true), press(on, false)].concat();
            run(&mut studio, rest);
            run(&mut studio, vec![]);
            assert_eq!(studio.cursor, at + 2 * step);
            let before = studio.cursor + step;
            run(&mut studio, press(on, true));
            assert_eq!(studio.cursor, before);
            (0..20).for_each(|_| run(&mut studio, vec![]));
            assert!(studio.cursor > before);
            let reached = studio.cursor;
            run(&mut studio, press(on, false));
            assert_eq!(studio.cursor, reached);
        }
        Ok(())
    }
    #[test]
    fn a_key_winds_one_step_whatever_the_other_buttons_do() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.end = 48_000 * 60;
        studio.units = rulers::Units::Minutes;
        let ctx = egui::Context::default();
        let on = egui::pos2(136., 26.);
        let _ = face(&ctx, &mut studio, 0., vec![]);
        let _ = face(&ctx, &mut studio, 0.1, vec![]);
        let id = ctx.viewport(|v| {
            let mut rects = v.prev_pass.widgets.layers().flat_map(|(_, all)| all);
            let button = rects.find(|r| r.rect.contains(on) && r.rect.width() < 40.);
            button.expect("Fast Forward").id
        });
        ctx.memory_mut(|m| m.request_focus(id));
        let _ = face(&ctx, &mut studio, 0.2, vec![egui::Event::PointerMoved(on)]);
        let other = |pressed| egui::Event::PointerButton {
            pos: on,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Default::default(),
        };
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let _ = face(&ctx, &mut studio, 0.3, vec![other(true)]);
        let _ = face(&ctx, &mut studio, 0.4, vec![other(false), enter]);
        assert_eq!(studio.cursor, 48_000);
        Ok(())
    }
    #[test]
    fn the_output_meter_falls_and_its_light_waits_for_a_click() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        studio.floats.parts.meters = true;
        studio.meters.hear(Some([1., 0.5]));
        assert_eq!(studio.meters.output, ([1., 0.5], [true, false]));
        studio.meters.hear(Some([0.; 2]));
        assert_eq!(studio.meters.output, ([0.9, 0.45], [true, false]));
        studio.meters.hear(None);
        assert_eq!(studio.meters.output, ([0.; 2], [true, false]));
        let ctx = egui::Context::default();
        let pos = egui::pos2(325. + 20., 40.);
        let events = [vec![], vec![], press(pos, true), press(pos, false)];
        for (n, events) in events.into_iter().enumerate() {
            let _ = face(&ctx, &mut studio, n as f64 * 0.05, events);
        }
        assert_eq!(studio.meters.output.1, [false; 2]);
        Ok(())
    }
}
