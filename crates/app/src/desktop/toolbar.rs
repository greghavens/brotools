//! The strip above the tracks: edit modes, zoom, tools, counters, grid and
//! transport. Every part has a fixed place, so hands learn where it is.
use super::*;
use brotools_engine::midi::Grid;
use rulers::{Bars, Units};
use skin::*;

pub(super) const HIGH: f32 = 84.;
const SOLOS: &str = "Clear Solos";
pub(super) const BLUE: C = C::from_rgb(47, 121, 163);
const GREEN: C = C::from_rgb(63, 150, 82);
const AMBER: C = C::from_rgb(196, 128, 40);

const GRIDS: [(Grid, &str, Option<&str>); 5] = [
    (Grid::Quarter, "1/4 note", icons::note(4, false, false)),
    (Grid::Eighth, "1/8 note", icons::note(8, false, false)),
    (
        Grid::EighthTriplet,
        "1/8 triplet",
        icons::note(8, false, true),
    ),
    (Grid::Sixteenth, "1/16 note", icons::note(16, false, false)),
    (
        Grid::ThirtySecond,
        "1/32 note",
        icons::note(32, false, false),
    ),
];

/// One group of controls. They wrap to a second line in a narrow window.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    Modes,
    Zoom,
    Tools,
    Counters,
    Grid,
    Quantize,
    Transport,
    Midi,
    Sync,
    Meters,
    Input,
    Learn,
    Renderer,
}
const fn group(
    part: Part,
    id: &'static str,
    choice: Option<(&'static str, bool)>,
) -> arrange::Group<Part> {
    arrange::Group { part, id, choice }
}
pub(super) const GROUPS: &[arrange::Group<Part>] = &[
    group(Part::Modes, "modes", None),
    group(Part::Zoom, "zoom", Some(("Zoom Controls", true))),
    group(Part::Tools, "tools", None),
    group(Part::Counters, "counters", None),
    group(Part::Grid, "grid", None),
    group(
        Part::Quantize,
        "quantize",
        Some(("Quantize Controls", true)),
    ),
    group(Part::Transport, "transport", Some(("Transport", true))),
    group(Part::Midi, "midi", Some(("MIDI Controls", false))),
    group(Part::Sync, "sync", Some(("Synchronization", false))),
    group(Part::Meters, "meters", Some(("Output Meters", false))),
    group(
        Part::Input,
        "midi-input",
        Some(("MIDI Input Display", false)),
    ),
    group(Part::Learn, "learn", Some(("Learn", false))),
    group(Part::Renderer, "renderer", Some(("Renderer", false))),
];
/// The button of the toolbar's own menu, in its upper right corner.
const CORNER: f32 = 13.;
/// How wide a group is, and what it leaves free below that button.
pub(super) fn size(part: Part) -> (f32, f32) {
    match part {
        Part::Modes => (130., 0.),
        Part::Zoom => (108., CORNER),
        Part::Tools => (245., CORNER),
        Part::Counters => (334., CORNER),
        Part::Grid => (166., 0.),
        Part::Quantize => (quantize_bar::WIDE, 0.),
        Part::Transport => (326., 0.),
        Part::Midi => (162., CORNER),
        Part::Sync => (116., CORNER),
        Part::Meters => (48., CORNER),
        Part::Input => (176., CORNER),
        Part::Learn => (72., CORNER),
        Part::Renderer => (98., CORNER),
    }
}

/// How the transport is laid out: in the toolbar, or in its own window with or
/// without the readouts.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Form {
    Bar,
    Full,
    Short,
}

/// A place inside a group: top, left, height, width.
pub(super) fn at(o: egui::Pos2, top: f32, left: f32, high: f32, wide: f32) -> Rect {
    Rect::from_min_size(o + vec2(left, top), vec2(wide, high))
}

/// Marks the press of a winding button whose wind is over, until it is let go.
const SPENT: &str = "spent";
impl Studio {
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        let wide = ui.available_width();
        let places = self.toolbars.edit.places(wide, HIGH, size);
        let (area, _) = ui.allocate_exact_size(vec2(wide, places.high), egui::Sense::hover());
        ui.painter().rect_filled(area, 0., BAR);
        let bars = &mut self.toolbars;
        let mut changed = bars.edit.follow(&mut bars.grip, ui, area, &places);
        // The groups lie on top of it and have menus of their own.
        let back = ui.interact(area, ui.id().with("toolbar"), egui::Sense::click());
        egui::Popup::context_menu(&back)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| changed |= self.toolbar_menu(ui));
        for (n, place) in &places.list {
            let o = area.min + place.min.to_vec2();
            match self.toolbars.edit.part(*n) {
                Part::Modes => self.modes(ui, o),
                Part::Zoom => self.zooms(ui, o),
                Part::Tools => self.tools(ui, o),
                Part::Counters => self.counters(ui, o),
                Part::Grid => self.grids(ui, o),
                Part::Quantize => self.edit_quantize(ui, o),
                Part::Transport => self.transport(ui, o, Form::Bar),
                Part::Midi => {
                    let count = self.count_shown();
                    well(ui, at(o, 12., 8., 24., 144.));
                    self.count_field(ui, at(o, 18., 8., 11., 137.), &count);
                    self.midi_controls(ui, o + vec2(0., 34.), false);
                }
                Part::Meters => self.output_meter(ui, o + vec2(0., 17.), false),
                Part::Renderer => {
                    let place = at(o, 29., 7., 26., 82.);
                    let press = key(
                        ui,
                        place,
                        Key::new("Renderer", "Render surround objects to a speaker WAV")
                            .enabled(self.doc.is_some()),
                    );
                    text(
                        ui,
                        place.center(),
                        Align2::CENTER_CENTER,
                        11.,
                        LABEL,
                        "Renderer",
                    );
                    egui::Popup::menu(&press).show(|ui| self.renderer_menu(ui));
                }
                Part::Learn => {
                    let place = at(o, 29., 7., 26., 56.);
                    let press = key(ui, place, Key::new("Learn", "Teach a MIDI controller"));
                    text(
                        ui,
                        place.center(),
                        Align2::CENTER_CENTER,
                        11.,
                        LABEL,
                        "Learn",
                    );
                    if press.clicked() {
                        self.surfaces.learn_controller(ui.ctx());
                    }
                }
                Part::Input => {
                    let place = at(o, 14., 7., 54., 160.);
                    well(ui, place);
                    let (port, message) = self
                        .inputs
                        .display()
                        .unwrap_or_else(|| ("MIDI Input", "Waiting…".into()));
                    let clipped = ui
                        .painter()
                        .with_clip_rect(ui.clip_rect().intersect(place.shrink(4.)));
                    for (y, value, color) in
                        [(30., port, NUMBER_DIM), (51., message.as_str(), NUMBER)]
                    {
                        clipped.text(
                            o + vec2(15., y),
                            Align2::LEFT_CENTER,
                            value,
                            egui::FontId::proportional(11.),
                            color,
                        );
                    }
                    ui.interact(place, ui.id().with("last midi"), egui::Sense::hover())
                        .on_hover_text(port);
                }
                Part::Sync => {
                    let word = |ui: &mut egui::Ui, place: Rect, look: Key<'_>| {
                        let press = key(ui, place, look);
                        text(
                            ui,
                            place.center(),
                            Align2::CENTER_CENTER,
                            10.,
                            LABEL,
                            look.name,
                        );
                        press
                    };
                    let help = self.online_words();
                    let lit = self.sync.online && (self.follows_code() || arm::blink(ui));
                    let look = Key::new("Online", &help)
                        .lit(lit, BLUE)
                        .enabled(self.doc.is_some());
                    let button = word(ui, at(o, 15., 10., 22., 94.), look);
                    if button.clicked() {
                        self.turn_online();
                    }
                    button.context_menu(|ui| self.transport_choice(ui));
                    let name = if self.sync.machine().is_some() {
                        "MMC"
                    } else {
                        "Bro Tools"
                    };
                    let master = word(
                        ui,
                        at(o, 44., 10., 22., 94.),
                        Key::new(name, "Transport Master"),
                    );
                    egui::Popup::menu(&master).show(|ui| self.transport_choice(ui));
                }
            }
            divider(ui, o.x + place.width() - 2., o.y + 4.0..=o.y + HIGH - 4.);
        }
        let place = at(area.right_top(), 2., -CORNER, 12., 12.);
        let name = "Edit window toolbar menu";
        let press = ui.interact(place, ui.id().with(name), egui::Sense::click());
        press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        icons::mark(ui, place, "menu-round", LABEL);
        let press = press.on_hover_text("Choose what the toolbar shows · Ctrl-drag moves a group");
        egui::Popup::menu(&press)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| changed |= self.toolbar_menu(ui));
        let bars = &self.toolbars;
        bars.edit.mark(&bars.grip, ui, area, &places);
        if changed {
            self.keep_toolbar(arrange::Window::Edit);
        }
    }
    /// What is shown beside the groups that always are. True if the
    /// arrangement was changed.
    fn toolbar_menu(&mut self, ui: &mut egui::Ui) -> bool {
        let bar = &mut self.toolbars.edit;
        let mut changed = bar.choice(ui, Part::Zoom);
        changed |= bar.choice(ui, Part::Quantize);
        changed |= bar.choice(ui, Part::Transport);
        for part in [
            Part::Midi,
            Part::Sync,
            Part::Meters,
            Part::Input,
            Part::Learn,
            Part::Renderer,
        ] {
            changed |= bar.choice(ui, part);
        }
        menus::later(ui, &["Ableton Link", "EUCON"]);
        let mut expanded = !self.preferences.compact_transport;
        if ui
            .add_enabled(
                bar.shows(Part::Transport),
                egui::Checkbox::new(&mut expanded, "Expanded Transport"),
            )
            .changed()
        {
            self.set_expanded_transport(expanded);
        }
        ui.checkbox(&mut self.universe.open, "Universe");
        ui.checkbox(&mut self.show.tracks, "Track List");
        ui.checkbox(&mut self.show.clips, "Clip List");
        menus::later(ui, &["Lower Dock"]);
        changed
    }
    fn modes(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        use tools::Mode;
        well(ui, at(o, 17., 7., 50., 114.));
        for (mode, name, top, left, color) in [
            (Mode::Shuffle, "SHUFFLE", 21., 11., C::from_rgb(178, 52, 48)),
            (Mode::Spot, "SPOT", 21., 65., AMBER),
            (Mode::Slip, "SLIP", 43., 11., GREEN),
            (Mode::Grid, "GRID", 43., 65., BLUE),
        ] {
            let place = at(o, top, left, 20., 52.);
            let help = Mode::ALL.iter().find(|m| m.0 == mode).map_or("", |m| m.2);
            let name = if mode == Mode::Grid && self.relative_grid {
                "REL GRID"
            } else {
                name
            };
            let on = self.mode == mode;
            let press = key(ui, place, Key::new(name, help).lit(on, color));
            let ink = if on { C::WHITE } else { LABEL };
            text(ui, place.center(), Align2::CENTER_CENTER, 10., ink, name);
            if mode == Mode::Grid {
                press.context_menu(|ui| {
                    for (relative, label) in [(false, "Absolute Grid"), (true, "Relative Grid")] {
                        if ui
                            .selectable_label(self.relative_grid == relative, label)
                            .clicked()
                        {
                            self.relative_grid = relative;
                            self.mode = mode;
                            ui.close();
                        }
                    }
                });
            }
            if press.clicked() {
                self.mode = mode;
            }
        }
    }
    fn tools(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        use tools::Tool;
        let help = |t: Tool| Tool::ALL.iter().find(|e| e.0 == t).map_or("", |e| e.2);
        let smart = self.tool == Tool::Smart;
        // The Smart Tool is the frame around the three tools it combines.
        let frame = at(o, 6., 46., 41., 122.);
        let press = key(
            ui,
            frame,
            Key::new("Smart Tool", help(Tool::Smart)).lit(smart, BLUE),
        );
        if press.clicked() {
            self.tool = Tool::Smart;
        }
        for (tool, name, art, left) in [
            (Tool::Zoom, "Zoom", "tool-zoom", 6.),
            (Tool::Trim, "Trim", "tool-trim", 50.),
            (Tool::Select, "Select", "tool-selector", 88.),
            (Tool::Grab, "Grab", "tool-grabber", 126.),
        ] {
            let place = at(o, 13., left, 33., 38.);
            let on = self.tool == tool || smart && tool != Tool::Zoom;
            let press = key(ui, place, Key::new(name, help(tool)).lit(on, BLUE));
            let tce = tool == Tool::Trim && self.warps.tce;
            let art = if tce {
                "tool-trim-tce"
            } else if tool == Tool::Trim && self.warps.scrub_trim {
                "tool-scrubber"
            } else {
                art
            };
            icons::mark(ui, place, art, if on { C::WHITE } else { LABEL });
            if tool == Tool::Grab {
                egui::Popup::context_menu(&press).show(|ui| {
                    for (separate, name) in [(false, "Time"), (true, "Separation")] {
                        if skin::radio(ui, self.separation == separate, name).clicked() {
                            (self.separation, self.tool) = (separate, tool);
                            ui.close();
                        }
                    }
                });
            }
            if tool == Tool::Trim {
                egui::Popup::context_menu(&press).show(|ui| {
                    for (tce, scrub, name) in [
                        (false, false, "Standard"),
                        (true, false, "TCE"),
                        (false, true, "Scrub"),
                    ] {
                        let on = (self.warps.tce, self.warps.scrub_trim) == (tce, scrub);
                        if skin::radio(ui, on, name).clicked() {
                            (self.warps.tce, self.warps.scrub_trim, self.tool) = (tce, scrub, tool);
                            ui.close();
                        }
                    }
                });
            }
            if tool == Tool::Zoom {
                self.zoomer_pressed(&press);
            }
            if press.clicked() {
                self.tool = tool;
            }
        }
        let place = at(o, 13., 170., 33., 34.);
        let on = self.tool == Tool::Scrub;
        let press = key(
            ui,
            place,
            Key::new("Scrubber", help(Tool::Scrub)).lit(on, BLUE),
        );
        icons::mark(
            ui,
            place,
            "tool-scrubber",
            if on { C::WHITE } else { LABEL },
        );
        if press.clicked() {
            self.tool = Tool::Scrub;
        }
        let place = at(o, 13., 208., 33., 34.);
        let on = self.tool == Tool::Pencil;
        let press = key(
            ui,
            place,
            Key::new("Pencil", help(Tool::Pencil)).lit(on, BLUE),
        );
        let art = match self.editors.shape {
            roll::Shape::Free => "tool-pencil",
            _ => "tool-pencil-line",
        };
        icons::mark(ui, place, art, if on { C::WHITE } else { LABEL });
        if press.clicked() {
            self.tool = Tool::Pencil;
        }
        egui::Popup::context_menu(&press).show(|ui| {
            if midi_editor::pencils(ui, &mut self.editors.shape) {
                self.tool = Tool::Pencil;
            }
        });
        self.toggle_button(ui, at(o, 55., 6., 20., 31.));
        let place = at(o, 55., 114., 20., 31.);
        let on = self.view == mix::View::Mix;
        let press = key(
            ui,
            place,
            Key::new("Mix Window", "Mix window · Ctrl+=").lit(on, BLUE),
        );
        icons::mark(ui, place, "open-mix-window", LABEL);
        if press.clicked() {
            self.view = if on { mix::View::Edit } else { mix::View::Mix };
        }
        let place = at(o, 55., 42., 20., 31.);
        let range = self.loopable();
        let idle = self.playback.is_none() || self.paused;
        let on = self.cycle.enabled;
        let press = key(
            ui,
            place,
            Key::new("Loop Playback", "Loop the selection during playback")
                .lit(on, BLUE)
                .enabled(idle && (on || range.is_some())),
        );
        icons::mark(ui, place, "play-loop", LABEL);
        if press.clicked() {
            self.turn_loop();
        }
        // Lit in either state, in a color of its own.
        let place = at(o, 55., 78., 20., 31.);
        let on = !self.editing.apart;
        let color = if on { BLUE } else { AMBER };
        let help = "Edits of clips and notes take automation along";
        let press = key(ui, place, Key::new(follow::NAME, help).lit(true, color));
        icons::mark(ui, place, "automation-follows-edit", C::WHITE);
        if press.clicked() {
            self.editing.apart = on;
        }
        let place = at(o, 55., 150., 20., 31.);
        let on = self.preferences.follows;
        let help = "The cursor stays where playback stops · N with Keyboard Focus";
        let press = key(
            ui,
            place,
            Key::new(preferences::FOLLOWS, help).lit(on, BLUE),
        );
        let ink = if on { C::WHITE } else { LABEL };
        icons::mark(ui, place, "insertion-follows-playback", ink);
        if press.clicked() {
            self.follow_playback(!on);
        }
        let place = at(o, 55., 186., 20., 31.);
        let on = self.tabbing.on;
        let help = match cfg!(target_os = "macos") {
            true => "Tab goes to the next sound or note · Command+Option+Tab",
            false => "Tab goes to the next sound or note · Ctrl+Alt+T",
        };
        let press = key(ui, place, Key::new(tabbing::NAME, help).lit(on, BLUE));
        let ink = if on { C::WHITE } else { LABEL };
        icons::mark(ui, place, "tab-to-transient", ink);
        if press.clicked() {
            self.tab_to_transients(!on);
        }
        self.link_button(ui, at(o, 55., 222., 20., 20.));
    }
    /// In the Edit window and every MIDI and Score Editor.
    pub(super) fn link_button(&mut self, ui: &mut egui::Ui, place: Rect) {
        let on = self.split.is_none();
        let help = "What is selected to be edited also plays · Shift+/";
        let press = key(ui, place, Key::new(linking::NAME, help).lit(on, BLUE));
        let ink = if on { C::WHITE } else { LABEL };
        icons::mark(ui, place, "link-timeline-edit", ink);
        if press.clicked() {
            self.turn_link();
        }
    }
    pub(super) fn unit_menu(ui: &mut egui::Ui, place: Rect, name: &str, units: &mut Units) {
        let press = ui.interact(place, ui.id().with(name), egui::Sense::click());
        press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        icons::mark(ui, place, "dropdown", LABEL);
        window::choices(&press, |ui| {
            for (value, name) in Units::ALL {
                if ui.selectable_label(*units == value, name).clicked() {
                    *units = value;
                }
            }
        });
    }
    fn counters(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        well(ui, at(o, 7., 8., 72., 316.));
        Self::unit_menu(
            ui,
            at(o, 13., 166., 24., 13.),
            "Counter units",
            &mut self.units,
        );
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let read = |frame| rulers::show(self.units, frame, &bars);
        text(
            ui,
            o + vec2(162., 25.),
            Align2::RIGHT_CENTER,
            20.,
            NUMBER,
            &read(self.cursor),
        );
        let hover = self.hover.map(read).unwrap_or_default();
        if self.doc.is_some() {
            self.time_delays();
            if let Some(doc) = self.doc.as_ref() {
                let (ink, status) = self.delays.indicator(doc.is_compensated());
                let place = at(o, 38., 14., 13., 32.);
                text(ui, place.center(), Align2::CENTER_CENTER, 9., ink, "DLY");
                let info = ui.interact(place, ui.id().with("delay status"), egui::Sense::hover());
                info.on_hover_ui(|ui| {
                    ui.label(status);
                    if self.delays.now.tracks.len() == doc.tracks.len() && !doc.tracks.is_empty() {
                        let ms = self.preferences.delay_ms;
                        let unit = if ms { "ms" } else { "samples" };
                        let shown = self
                            .delays
                            .view(doc, 0, ms)
                            .written(self.delays.now.system as f64);
                        ui.label(format!("System delay · {shown} {unit}"));
                    }
                });
            }
        }
        for (n, name) in linking::FIELDS.into_iter().enumerate() {
            let y = 14. + 12. * n as f32;
            text(
                ui,
                o + vec2(227., y),
                Align2::RIGHT_CENTER,
                9.,
                C::WHITE,
                name,
            );
            self.time_field(ui, n + 3, at(o, y - 6., 231., 12., 85.));
        }
        ui.painter().hline(
            o.x + 14.0..=o.x + 318.,
            o.y + 53.,
            Stroke::new(1_f32, C::from_gray(50)),
        );
        let y = 66.;
        text(
            ui,
            o + vec2(17., y),
            Align2::LEFT_CENTER,
            9.,
            C::WHITE,
            "Cursor",
        );
        text(
            ui,
            o + vec2(134., y),
            Align2::RIGHT_CENTER,
            10.,
            NUMBER,
            &hover,
        );
        self.note_entry(ui, o);
        let muted = self
            .doc
            .as_ref()
            .is_some_and(|d| (0..d.tracks.len()).any(|i| self.riding.mute(d, i, self.cursor)));
        for (left, art, on, color) in [
            (282., "status-solo", self.solo.any(), AMBER),
            (300., "status-mute", muted, AMBER),
        ] {
            let ink = if on { color } else { C::from_gray(60) };
            icons::mark(ui, at(o, 60., left, 12., 12.), art, ink);
        }
        self.global_freeze(ui, at(o, 60., 264., 12., 12.));
        let place = at(o, 60., 282., 12., 12.);
        let press = ui.interact(place, ui.id().with(SOLOS), egui::Sense::click());
        press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, SOLOS));
        if press.clicked() {
            self.solo.clear();
            self.mix();
        }
        egui::Popup::context_menu(&press).show(|ui| self.solo.choices(ui));
        press.on_hover_text("Click to clear every solo · right-click for how solos add up");
    }
    /// How new notes are drawn on the tracks, and whether edits are heard.
    fn note_entry(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        ui.scope(|ui| {
            // They need a track with notes.
            if self.instruments().is_empty() {
                ui.disable();
            }
            ui.painter().vline(
                o.x + 145.,
                o.y + 58.0..=o.y + 74.,
                Stroke::new(1_f32, C::from_gray(50)),
            );
            icons::mark(ui, at(o, 60., 148., 12., 12.), "tool-pencil", LABEL);
            let grid = midi_track::note_value(self.grid);
            let entry = &mut self.editors.entry;
            entry.duration(ui, at(o, 59., 162., 14., 32.), grid);
            entry.loudness(ui, at(o, 59., 196., 14., 24.));
            let place = at(o, 59., 226., 14., 16.);
            let name = "Play MIDI Notes When Editing";
            let press = ui.interact(place, ui.id().with(name), egui::Sense::click());
            let (on, loud) = (ui.is_enabled(), !self.editors.silent);
            press.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, on, loud, name)
            });
            let ink = if loud { NUMBER } else { C::from_gray(60) };
            icons::mark(ui, place, "tool-scrubber", ink);
            if press.clicked() {
                self.editors.silent = loud;
            }
            press.on_hover_text("Play MIDI notes when editing");
        });
    }
    /// Loops the selection, or ends that.
    fn turn_loop(&mut self) {
        let range = self.loopable().filter(|_| !self.cycle.enabled);
        if range.is_some() || self.cycle.enabled {
            self.cycle.recall(range);
        }
    }
    /// The next larger grid value of the menu, or the next smaller one.
    pub(super) fn step_grid(&mut self, larger: bool) {
        let at = GRIDS.iter().position(|g| g.0 == self.grid);
        let at = match (at, larger) {
            (Some(at), true) => at.saturating_sub(1),
            (Some(at), false) => (at + 1).min(GRIDS.len() - 1),
            // One that is no note has none beside it.
            (None, _) => return self.status = "Choose a note value for the grid first".into(),
        };
        self.grid = GRIDS[at].0;
    }
    fn grids(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        well(ui, at(o, 17., 8., 50., 149.));
        let place = at(o, 26., 14., 14., 36.);
        let press = key(
            ui,
            place,
            Key::new("Show Grid", "Show grid lines").lit(self.show.grid, NUMBER_DIM),
        );
        let ink = if self.show.grid { C::WHITE } else { LABEL };
        text(ui, place.center(), Align2::CENTER_CENTER, 9., ink, "Grid");
        if press.clicked() {
            self.show.grid = !self.show.grid;
        }
        let known = GRIDS.iter().find(|g| g.0 == self.grid);
        let (name, art) = match (known, self.grid) {
            (Some(g), _) => (g.1.to_owned(), g.2),
            (None, Grid::Samples(n)) => (format!("{n} samples"), Some("timebase-samples")),
            (None, Grid::Frame(_)) => ("1 frame".into(), Some("timebase-samples")),
            (None, Grid::Second(_)) => ("1 second".into(), Some("timebase-samples")),
            _ => (GRIDS[0].1.to_owned(), GRIDS[0].2),
        };
        let place = at(o, 26., 54., 14., 98.);
        let press = ui.interact(place, ui.id().with("grid value"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Grid value")
        });
        if let Some(art) = art {
            icons::mark(ui, at(o, 26., 54., 14., 14.), art, NUMBER);
        }
        text(
            ui,
            pos2(place.right() - 13., place.center().y),
            Align2::RIGHT_CENTER,
            11.,
            NUMBER,
            &name,
        );
        icons::mark(ui, at(o, 26., 142., 14., 9.), "dropdown", LABEL);
        let press = press.on_hover_text("Grid value · Hold Shift to move freely in Grid mode");
        egui::Popup::menu(&press)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                for (value, name, _) in GRIDS {
                    if ui.selectable_label(self.grid == value, name).clicked() {
                        self.grid = value;
                        ui.close();
                    }
                }
                let code = self.doc.as_ref().map(|d| d.timecode);
                let code = code.unwrap_or_default();
                for (value, name) in [
                    (Grid::Frame(code), "1 frame"),
                    (Grid::Second(code), "1 second of timecode"),
                ] {
                    if ui.selectable_label(self.grid == value, name).clicked() {
                        self.grid = value;
                        ui.close();
                    }
                }
                let mut step = match self.grid {
                    Grid::Samples(n) => n,
                    _ => 100,
                };
                ui.horizontal(|ui| {
                    let on = matches!(self.grid, Grid::Samples(_));
                    let pick = ui.selectable_label(on, "Samples").clicked();
                    let value = egui::DragValue::new(&mut step).range(1..=u32::MAX);
                    if ui.add(value).changed() || pick {
                        self.grid = Grid::Samples(step);
                    }
                });
            });
        // The Nudge value below it.
        let row = 45.;
        let left = at(o, row, 14., 14., 36.);
        text(
            ui,
            left.center(),
            Align2::CENTER_CENTER,
            9.,
            C::WHITE,
            "Nudge",
        );
        let value = self.nudge_value();
        let place = at(o, row, 54., 14., 98.);
        let press = ui.interact(place, ui.id().with("nudge value"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Nudge value")
        });
        if let Some(art) = value.art() {
            icons::mark(ui, at(o, row, 54., 14., 14.), art, NUMBER);
        }
        text(
            ui,
            pos2(place.right() - 13., place.center().y),
            Align2::RIGHT_CENTER,
            11.,
            NUMBER,
            &value.name(),
        );
        icons::mark(ui, at(o, row, 142., 14., 9.), "dropdown", LABEL);
        let press = press.on_hover_text("Nudge value · Ctrl+Alt with Plus or Minus changes it");
        egui::Popup::menu(&press)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.nudge_menu(ui));
    }
    /// Pre-roll, the timeline selection and their lengths.
    fn readouts(&mut self, ui: &mut egui::Ui, o: egui::Pos2, form: Form) {
        let (area, first, step, columns) = match form {
            Form::Bar => (at(o, 7., 10., 45., 300.), 16., 13., [80., 152., 204., 302.]),
            Form::Full => (
                at(o, 48., 10., 48., 290.),
                59.,
                12.,
                [81., 152., 199., 290.],
            ),
            Form::Short => return,
        };
        well(ui, area);
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let none = rulers::show_length(self.units, 0, 0, &bars);
        let rolls = [rolls::NAMES[0], rolls::NAMES[1], "Fade-in"];
        for (n, (roll, name)) in rolls.into_iter().zip(linking::FIELDS).enumerate() {
            let y = first + step * n as f32;
            for (x, size, ink, words) in [
                (columns[0], 9., NUMBER_DIM, roll),
                (columns[1], 11., NUMBER_DIM, &*none),
                (columns[2], 9., C::WHITE, name),
            ] {
                if n < 2 && x != columns[2] {
                    continue;
                }
                text(ui, o + vec2(x, y), Align2::RIGHT_CENTER, size, ink, words);
            }
            let wide = columns[3] - columns[2] - 2.;
            let value = at(o, y - step / 2., columns[2] + 4., step, wide);
            self.time_field(ui, n, value);
            if n < 2 {
                let row = |from: f32, to: f32| at(o, y - step / 2., from, step, to - from);
                let button = row(columns[0] - 38., columns[0] + 2.);
                self.roll_field(ui, n, button, row(columns[0] + 4., columns[1] + 2.));
            }
        }
    }
    pub(super) fn transport(&mut self, ui: &mut egui::Ui, o: egui::Pos2, form: Form) {
        self.catch_up();
        let compact = form == Form::Bar && self.preferences.compact_transport;
        if !compact {
            self.readouts(ui, o, form);
        }
        let (top, start, high, wide) = match form {
            Form::Bar => (if compact { 32. } else { 58. }, 10., 20., 31.),
            Form::Full => (10., 9., 33., 33.),
            Form::Short => (8., 9., 33., 33.),
        };
        let spot = |left: f32| at(o, top, start + left, high, wide);
        let open = self.doc.is_some();
        let rolling = self.tape.live.is_some();
        let machine = self.sync.machine().map(|m| (m.state, m.ready));
        let rolls = machine.is_some_and(|m| m.0 != machine::State::Rests);
        let playing = rolls || rolling || (self.playback.is_some() && !self.paused);
        let rate = self.doc.as_ref().map_or(48_000, |d| d.sample_rate.max(1));
        let (mut act, mut far) = (None, None);
        let mut winds = vec![];
        // Where a wind goes from here, and the button that is spent once it is over.
        let mut wind = None;
        let from = self.whence();
        for (left, name, art, help, action) in [
            (
                41.,
                "Return to Zero",
                "return-to-zero",
                "Return to zero · Enter",
                Some(Action::Seek(0)),
            ),
            (76., "Rewind", "rewind", "Rewind · hold to keep going", None),
            (
                111.,
                "Fast Forward",
                "fast-forward",
                "Fast forward · hold to keep going",
                None,
            ),
            (
                146.,
                "Go to End",
                "go-to-end",
                "Go to end · Ctrl+Enter",
                Some(Action::Seek(self.end)),
            ),
        ] {
            let place = spot(left);
            let press = key(ui, place, Key::new(name, help).enabled(open));
            icons::mark(ui, place, art, LABEL);
            match action {
                Some(action) if press.clicked() => {
                    let held = window::mouse_keys_of(ui.ctx());
                    match (start::is_held(held), held.shift, name) {
                        (false, ..) => act = Some(action),
                        (_, true, _) => far = Some(riding::to::To::All),
                        (.., "Go to End") => far = Some(riding::to::To::End),
                        _ => far = Some(riding::to::To::Start),
                    }
                }
                None => {
                    let forward = name == "Fast Forward";
                    // In the toolbar a press with Ctrl may become a move of the
                    // group, so the grip tells which ones count.
                    let bar = form == Form::Bar;
                    let ctrl = bar && ui.input(|i| i.modifiers.command);
                    let kept = bar && self.toolbars.grip.keeps();
                    let down = press.is_pointer_button_down_on();
                    // It goes on for as long as the button is down, wherever
                    // the pointer is.
                    let since = tools::held_on(&press).filter(|_| open && press.enabled());
                    let held = since.is_some() && !kept && !ctrl;
                    let clicked = press.clicked();
                    let (presses, long, spent) = ui.input(|i| {
                        let spent = f64::from(i.stable_dt.min(0.1));
                        // Every press counts, also several within one frame.
                        let presses = i.events.iter().filter(|e| {
                            matches!(e, egui::Event::PointerButton {
                                pos, button: egui::PointerButton::Primary, pressed: true, ..
                            } if place.contains(*pos))
                        });
                        let presses = if clicked && !down && !i.pointer.primary_released() {
                            // A key pressed the button.
                            1
                        } else if bar || !down && !clicked {
                            0
                        } else {
                            presses.count()
                        };
                        (presses, held && since > Some(0.4), spent)
                    });
                    if bar {
                        winds.push((place, forward, press.id));
                    }
                    if since.is_none_or(|time| time <= 0.) {
                        // Let go, or pressed anew.
                        ui.data_mut(|d| d.remove::<bool>(press.id.with(SPENT)));
                    }
                    let spent_press = ui.data(|d| d.get_temp(press.id.with(SPENT)));
                    let long = long && spent_press != Some(true);
                    let name = press.id.with("winds to");
                    if !long {
                        ui.data_mut(|d| d.remove::<u64>(name));
                    }
                    if presses > 0 {
                        // The latest press winds, and no older one on a surface.
                        self.surfaces.winding = None;
                        let to = (0..presses).fold(from, |at, _| self.nudged(at, forward));
                        wind = Some((from, to, forward, press.id));
                    } else if long {
                        // Ten times the normal speed for as long as it is held.
                        let step = (spent * 10. * f64::from(rate)) as u64;
                        // From where it was itself: the cursor may play on.
                        let at = ui.data(|d| d.get_temp(name)).unwrap_or(from);
                        let to = match forward {
                            true => (at + step).min(self.end),
                            false => at.saturating_sub(step),
                        };
                        ui.data_mut(|d| d.insert_temp(name, to));
                        wind = Some((at, to, forward, press.id));
                    }
                    if held {
                        ui.ctx().request_repaint();
                    }
                }
                Some(_) => {}
            }
        }
        // Both ways in the order in which they were pressed.
        let clicks = self.toolbars.grip.clicks.iter().filter_map(|pos| {
            let found = winds.iter().find(|w| open && w.0.contains(*pos));
            found.map(|w| (w.1, w.2))
        });
        let clicks: Vec<_> = clicks.collect();
        if let Some((forward, last)) = clicks.last() {
            self.surfaces.winding = None;
            let to = clicks
                .iter()
                .fold(from, |at, (to, _)| self.nudged(at, *to).min(self.end));
            // Several at once go where all of them lead together.
            let forward = if to == from { *forward } else { to > from };
            wind = Some((from, to, forward, *last));
        }
        if let Some(to) = far {
            self.write_to(to, false);
        }
        let place = spot(0.);
        let (words, on) = (self.online_words(), self.sync.online);
        // It blinks until the code is there.
        let lit = on && (self.follows_code() || arm::blink(ui));
        let look = Key::new("Online", &words).lit(lit, BLUE).enabled(open);
        let press = key(ui, place, look);
        if press.clicked() {
            self.turn_online();
        }
        press.context_menu(|ui| self.transport_choice(ui));
        icons::mark(ui, place, "online", if lit { C::WHITE } else { LABEL });
        let place = spot(187.);
        let press = key(ui, place, Key::new("Stop", "Stop · Space").enabled(open));
        icons::mark(ui, place, "stop", LABEL);
        if press.clicked() && !self.drives_machine(&Action::Stop) {
            self.sync.hand();
            self.tape.ready = false;
            self.quiet_auditions();
            if self.playback.is_some() || self.aside || rolling {
                act = Some(Action::Stop);
            }
        }
        let place = spot(222.);
        let art = match self.cycle.enabled {
            true => "play-loop",
            false => "play",
        };
        let lit = playing || self.waiting() && arm::blink(ui);
        let press = key(
            ui,
            place,
            Key::new("Play", "Play · Space · Alt-click to pause")
                .lit(lit, GREEN)
                .enabled(open),
        );
        icons::mark(ui, place, art, if lit { C::WHITE } else { NUMBER });
        press.context_menu(|ui| {
            let mut dynamic = self.dynamic.on;
            if ui
                .add_enabled(
                    !rolling,
                    egui::Checkbox::new(&mut dynamic, "Dynamic Transport"),
                )
                .changed()
            {
                self.turn_dynamic();
            }
            let mut repeat = self.cycle.enabled;
            let enabled = !rolling && !playing && (repeat || self.loopable().is_some());
            if ui
                .add_enabled(enabled, egui::Checkbox::new(&mut repeat, "Loop Playback"))
                .changed()
            {
                self.turn_loop();
            }
        });
        // Play also ends a running take.
        let held = zooming::clicked_with(ui.ctx());
        if press.clicked() && start::is_held(held) {
            if self.playback.is_none() || self.paused {
                self.turn_loop();
            }
        } else if press.clicked() {
            let alt = held.alt && !rolling;
            act = match (alt, playing && !rolling) {
                (true, _) => Some(Action::Pause),
                (_, true) => act,
                _ => Some(Action::Play),
            };
        }
        let place = spot(257.);
        // Flashes until it records.
        let live = self.tape.live.as_ref();
        let records = live.is_some_and(live::Live::records_now)
            || machine.is_some_and(|m| m.0 == machine::State::Records);
        let track = self.tape.mode == live::Mode::Track;
        let waits = match (live, track) {
            (Some(live), true) => live.button(),
            (Some(_), false) => true,
            _ => self.tape.ready || machine.is_some_and(|m| m.1),
        };
        let blue = track && !self.arm.punchable().is_empty();
        let color = match (records, waits) {
            (true, _) => RED,
            (_, true) if blue => arm::flash(ui, BLUE),
            (_, true) if track => arm::flash(ui, C::from_gray(110)),
            (_, true) => arm::flash(ui, arm::DARK),
            _ => BLUE,
        };
        let lit = records || waits || blue;
        let press = key(
            ui,
            place,
            Key::new(
                "Record",
                "Record · Play then starts it · F12 or Ctrl+Space at once",
            )
            .lit(lit, color),
        );
        icons::mark(ui, place, "record", if lit { C::WHITE } else { RED });
        let letter = self.tape.mode.letter();
        if !letter.is_empty() {
            let spot = place.right_top() + vec2(-3., 2.);
            let ink = if lit { C::WHITE } else { LABEL };
            let font = FontId::proportional(8.);
            ui.painter()
                .text(spot, Align2::RIGHT_TOP, letter, font, ink);
        }
        if !rolling {
            press.context_menu(|ui| {
                for (mode, name) in live::Mode::ALL {
                    if skin::radio(ui, self.tape.mode == mode, name).clicked() {
                        self.tape.mode = mode;
                        ui.close();
                    }
                }
            });
        }
        if press.clicked() && start::is_held(window::click_keys(&press)) {
            if !rolling {
                self.tape.mode = self.tape.mode.next();
            }
        } else if press.clicked()
            && let Err(e) = self.press_record()
        {
            self.status = format!("Error · {e}");
        }
        let mut any = self.arm.any();
        any[0] |= !self.arm.keys().is_empty();
        any[1] |= self.follows().is_some();
        for (n, (name, art, help, color)) in [
            (
                "Track Record Enabled",
                "status-record-enabled",
                "Lit while a track is record-enabled",
                RED,
            ),
            (
                "Input Monitor On",
                "status-input-monitor",
                "Lit while Input Monitor is on for a track",
                arm::GREEN,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let place = match form {
                Form::Bar => at(o, top + 10. * n as f32, 300., 10., 14.),
                _ => at(o, top + 3. + 15. * n as f32, 304., 14., 14.),
            };
            let ink = if any[n] {
                color
            } else {
                LABEL.gamma_multiply(0.4)
            };
            icons::mark(ui, place, art, ink);
            let touch = ui.interact(place, ui.id().with(name), egui::Sense::hover());
            touch.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Label, true, any[n], name)
            });
            touch.on_hover_text(help);
        }
        if let Some(action) = act {
            self.action(action);
        } else if let Some((at, to, forward, button)) = wind
            && !self.wind_to(at, to, forward)
        {
            ui.data_mut(|d| d.insert_temp(button.with(SPENT), true));
        }
    }
    /// Winds from one place to another. A loop that plays is not left: at its edge playback
    /// goes on, and the wind is over. Returns whether it can go on.
    pub(super) fn wind_to(&mut self, at: u64, to: u64, forward: bool) -> bool {
        // What follows timecode plays without the loop.
        let playing = self.playback.is_some() && !self.paused && !self.sync.leads();
        // Dynamic Transport can play outside its loop, and winds there as well.
        let inside = |r: &std::ops::Range<u64>| !self.dynamic.on || r.contains(&at);
        let looped = self.prepared.0.as_ref().filter(|r| playing && inside(r));
        let over = |r: &&std::ops::Range<u64>| !r.contains(&to) || !forward && to == r.start;
        let Some(start) = looped.filter(over).map(|r| r.start) else {
            self.action(Action::Seek(to));
            return true;
        };
        if start != at && (start > at) == forward {
            self.action(Action::Seek(start));
        }
        false
    }
    /// One step of the main time scale away: a bar, frame, foot or second.
    pub(super) fn nudged(&self, at: u64, forward: bool) -> u64 {
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        if self.units == Units::Bars {
            return Bars::new(doc, &self.score).turned(at, forward);
        }
        let hz = doc.sample_rate.max(1);
        if self.units == Units::Feet {
            return doc
                .grouping
                .film
                .step(at, if forward { 16 } else { -16 }, hz)
                .unwrap_or(if forward { at } else { 0 });
        }
        if self.units == Units::Timecode {
            let n = doc.timecode.at(at, hz);
            let to = if forward { n + 1 } else { n.saturating_sub(1) };
            return doc.timecode.spot(to, hz).unwrap_or(0);
        }
        let second = u64::from(hz);
        match forward {
            true => at + second,
            false => at.saturating_sub(second),
        }
    }
}
