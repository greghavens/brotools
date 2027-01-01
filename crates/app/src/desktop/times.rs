//! The Time Operations window. It stays open and follows the selection.
use super::*;
use brotools_engine::{Along, Meter, Reach, Realign, Shifts};
use edits::Command;
use rulers::{Bars, Units};

/// What is typed into the field of a place. It stays for as long as it cannot be read.
pub(super) struct Typing {
    /// The scale and the text that it began with.
    units: Units,
    first: String,
    text: String,
    /// The field was left with it.
    wrong: bool,
}
impl Typing {
    pub fn told(&self) -> Option<String> {
        let told = || format!("{} is no place on the time scale", self.text);
        self.wrong.then(told)
    }
}
/// A place on the main time scale, to drag or to type in. One that nobody edits keeps what
/// its text leaves out.
pub(super) fn place_field(
    ui: &mut egui::Ui,
    place: &mut u64,
    typing: &mut Option<Typing>,
    (units, speed): (Units, f64),
    show: impl Fn(Units, u64) -> String,
    read: impl Fn(Units, &str) -> Option<u64>,
) {
    let id = ui.next_auto_id();
    if typing.is_none() && ui.memory(|m| m.has_focus(id)) {
        let first = show(units, *place);
        *typing = Some(Typing {
            units,
            text: first.clone(),
            first,
            wrong: false,
        });
    }
    let Some(own) = typing else {
        let field = egui::DragValue::new(place).speed(speed);
        ui.add(field.custom_formatter(|at, _| show(units, at as u64)));
        return;
    };
    let least = ui.spacing().interact_size;
    let field = egui::TextEdit::singleline(&mut own.text)
        .id(id)
        .clip_text(false)
        .min_size(least)
        .desired_width(least.x);
    own.wrong = !ui.add(field).has_focus();
    if !own.wrong {
        return;
    }
    let text = own.text.trim();
    if text != own.first {
        let Some(at) = read(own.units, text) else {
            return;
        };
        *place = at;
    }
    *typing = None;
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum To {
    Selection,
    End,
    Next,
}
impl To {
    const ALL: [(Self, &str); 3] = [
        (Self::Selection, "Selected Range"),
        (Self::End, "End of Session"),
        (Self::Next, "Until the Next Bar"),
    ];
}
/// What the window does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Page {
    Meter,
    Insert,
    Cut,
    Start,
}
impl Page {
    const ALL: [(Self, &str); 4] = [
        (Self::Meter, "Change Meter"),
        (Self::Insert, "Insert Time"),
        (Self::Cut, "Cut Time"),
        (Self::Start, "Move Song Start"),
    ];
}
pub(super) struct Window {
    page: Page,
    /// The start, end and length of the time that goes in or out.
    from: String,
    until: String,
    length: String,
    /// The same in samples, exact however it is written, and None for what
    /// cannot be read.
    frames: Option<std::ops::Range<u64>>,
    /// Start and end by themselves, unless what was typed there is unreadable.
    exact: [Option<u64>; 2],
    units: Units,
    shifts: Shifts,
    /// Whether the new time gets the meter.
    signed: bool,
    meter: Meter,
    to: To,
    bar: u64,
    /// Bars of the selection, and what they become.
    old: u64,
    new: u64,
    ruler_only: bool,
    samples: bool,
    /// Where the song start goes, and the scale that is typed in.
    start: String,
    scale: Option<Units>,
    /// The new number of its bar, if it gets one.
    number: (bool, i64),
    alone: bool,
    /// The scale, the song start and the number of its bar that were filled in.
    filled: Option<(Units, u64, i64)>,
    seen: Option<Seen>,
    film: brotools_engine::timecode::Film,
    clock: (brotools_engine::timecode::Timecode, u32),
    /// The next bar to get a meter, though the cursor may not go that far.
    next: Option<u64>,
    /// What the number of new bars was worked out for, and what came out.
    fitted: Option<(u64, u64, Meter, u64)>,
}
/// The selection that the bars were read from, and what gave them numbers.
#[derive(PartialEq)]
struct Seen {
    range: std::ops::Range<u64>,
    bars: (u64, u64),
    song: Option<Arc<brotools_engine::Song>>,
    manual: Option<u32>,
    links: Vec<[u64; 2]>,
    first: i64,
}
impl Seen {
    fn new(doc: &Session, bars: &Bars, range: std::ops::Range<u64>) -> Self {
        Self {
            bars: (bars.near(range.start), bars.near(range.end)),
            range,
            song: doc.song.clone(),
            manual: doc.manual_tempo(),
            links: doc.grouping.tempo_links.clone(),
            first: doc.first_bar(),
        }
    }
}
impl Default for Window {
    fn default() -> Self {
        Self {
            page: Page::Meter,
            from: String::new(),
            until: String::new(),
            length: String::new(),
            frames: None,
            exact: [None; 2],
            units: Units::Bars,
            shifts: Shifts {
                rulers: true,
                notes: true,
                samples: true,
            },
            signed: false,
            meter: Meter::default(),
            to: To::Selection,
            bar: 1,
            old: 1,
            new: 1,
            ruler_only: false,
            samples: true,
            start: String::new(),
            scale: None,
            number: (false, 1),
            alone: false,
            filled: None,
            seen: None,
            film: Default::default(),
            clock: Default::default(),
            next: None,
            fitted: None,
        }
    }
}
impl Window {
    fn follow(&mut self, doc: &Session, bars: &Bars, range: std::ops::Range<u64>, units: Units) {
        let seen = Seen::new(doc, bars, range);
        let moved = self.seen.as_ref() != Some(&seen);
        if moved {
            self.bar = self.next.take().unwrap_or(seen.bars.0);
            self.old = seen.bars.1.saturating_sub(seen.bars.0).max(1);
            self.fitted = None;
        }
        let film_changed = self.film != bars.film;
        self.film = bars.film;
        let clock = (bars.code, doc.sample_rate);
        let clock_changed = self.clock != clock;
        self.clock = clock;
        let changed = |scale| {
            (film_changed && scale == Units::Feet) || (clock_changed && scale == Units::Timecode)
        };
        if moved || self.units != units || changed(units) {
            self.units = units;
            let (from, mut to) = (seen.range.start, seen.range.end);
            if from == to {
                to = bars.turned(from, true);
            }
            let show = |at| rulers::show(units, at, bars);
            (self.from, self.until) = (show(from), show(to));
            self.length = rulers::show_length(units, from, to, bars);
            self.frames = Some(from..to);
            self.exact = [Some(from), Some(to)];
            self.seen = Some(seen);
        }
        let scale = *self.scale.get_or_insert(units);
        let start = doc.song.as_ref().map_or(0, |s| s.start);
        let now = (scale, start, bars.number(1));
        if self.filled != Some(now) || changed(scale) {
            self.start = rulers::show(scale, start, bars);
            self.filled = Some(now);
        }
        let new = doc.bars_for(self.bar, self.old, self.meter).unwrap_or(1);
        let now = (self.bar, self.old, self.meter, new);
        if self.fitted != Some(now) {
            (self.new, self.fitted) = (new, Some(now));
        }
    }
    /// A selection without length reaches as far as its meter does.
    fn ranged(&self) -> bool {
        self.seen.as_ref().is_some_and(|s| !s.range.is_empty())
    }
    fn command(&self, bars: &Bars) -> Result<Command> {
        if self.page == Page::Start {
            // What was not typed is as exact as before.
            let same = |f: &(Units, u64, i64)| self.start == rulers::show(f.0, f.1, bars);
            let to = match self.filled.filter(same) {
                Some((_, at, _)) => Some(at),
                None => rulers::read(self.scale.unwrap_or(self.units), &self.start, bars),
            };
            let along = match self.alone {
                true => Along::Nothing,
                false => Along::Bars {
                    samples: self.samples,
                },
            };
            let number = self.number.0.then_some(self.number.1);
            let to = to.ok_or("this place cannot be read")?;
            return Ok(Command::SongStart(to, along, number));
        }
        let range = self.frames.clone();
        if self.page != Page::Meter && range.is_none() {
            return Err("type the times again. One of them cannot be read".into());
        }
        if let Some(range) = range.filter(|_| self.units != Units::Bars && self.page != Page::Meter)
        {
            return Ok(match self.page {
                Page::Cut => Command::CutFrames(range, self.shifts),
                _ => Command::InsertFrames(range, self.shifts),
            });
        }
        let early = |r: &std::ops::Range<u64>| bars.ahead(r.start) > 0;
        if self.page != Page::Meter && self.frames.as_ref().is_some_and(early) {
            // Places in bars begin with the first one.
            let error = "this starts ahead of the first bar. Use another main counter for it";
            return Err(error.into());
        }
        let ends = || {
            Ok::<_, Box<dyn std::error::Error>>((
                beats::place(&self.from, bars)?,
                beats::place(&self.until, bars)?,
            ))
        };
        let reach = match self.to {
            To::End => Reach::End,
            To::Next => Reach::Bars { old: 1, new: 1 },
            To::Selection if !self.ranged() => Reach::Meter,
            To::Selection => Reach::Bars {
                old: self.old,
                new: self.new,
            },
        };
        let realign = match self.ruler_only {
            true => Realign::Meter,
            false => Realign::Bars {
                samples: self.samples,
            },
        };
        Ok(match self.page {
            Page::Meter => Command::Meter(self.bar, self.meter, reach, realign),
            Page::Insert => {
                let (from, to) = ends()?;
                Command::InsertTime(from, to, self.signed.then_some(self.meter), realign)
            }
            Page::Start => return Err("it moves no stretch of time".into()),
            Page::Cut => {
                let (from, to) = ends()?;
                Command::CutTime(from, to, realign)
            }
        })
    }
    /// Typing the length moves the end, and typing a place changes the length.
    fn typed(&mut self, bars: &Bars, start: bool, length: bool) {
        self.frames = None;
        let read = |text: &str| rulers::read(self.units, text, bars);
        // A place that was not typed is as exact as before.
        if start {
            self.exact[0] = read(&self.from);
        } else if !length {
            self.exact[1] = read(&self.until);
        }
        let Some(from) = self.exact[0] else { return };
        let to = if length {
            let long = match self.units {
                Units::Bars => {
                    let long = beats::parts(&self.length, [0; 3]).ok();
                    long.map(|l| bars.on(from, l).saturating_sub(from))
                }
                units => edit_dialogs::read_length(units, &self.length, from, true, bars),
            };
            long.and_then(|l| from.checked_add(l))
        } else {
            self.exact[1]
        };
        let Some(to) = to else { return };
        if length {
            self.until = rulers::show(self.units, to, bars);
            self.exact[1] = Some(to);
        } else {
            self.length = rulers::show_length(self.units, from, to.max(from), bars);
        }
        self.frames = Some(from..to);
    }
    fn places(&mut self, ui: &mut egui::Ui, bars: &Bars) {
        egui::Grid::new("stretch of time")
            .num_columns(2)
            .show(ui, |ui| {
                let mut row = |name, text: &mut String| {
                    ui.label(name);
                    let edit = egui::TextEdit::singleline(text).desired_width(90.);
                    let changed = ui.add(edit).changed();
                    ui.end_row();
                    changed
                };
                let start = row("Start:", &mut self.from);
                let end = row("End:", &mut self.until);
                let length = row("Length:", &mut self.length);
                if start || end || length {
                    self.typed(bars, start, length);
                }
                if self.page == Page::Insert && self.units == Units::Bars {
                    ui.checkbox(&mut self.signed, "Set Meter:");
                    ui.add_enabled_ui(self.signed, |ui| {
                        beats::meter_fields(ui, &mut self.meter, 0);
                    });
                    ui.end_row();
                }
            });
    }
    fn controls(&mut self, ui: &mut egui::Ui, bars: &Bars) -> bool {
        let shown = Page::ALL.iter().find(|p| p.0 == self.page);
        egui::ComboBox::from_id_salt("time operation")
            .selected_text(shown.map_or("", |p| p.1))
            .show_ui(ui, |ui| {
                for (page, name) in Page::ALL {
                    ui.selectable_value(&mut self.page, page, name);
                }
            });
        ui.separator();
        match self.page {
            Page::Meter => self.meters(ui, bars),
            Page::Start => self.song_start(ui),
            _ => self.places(ui, bars),
        }
        self.realigns(ui);
        ui.separator();
        ui.button("Apply").clicked()
    }
    fn song_start(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("song start").num_columns(2).show(ui, |ui| {
            ui.label("Timebase:");
            let scale = self.scale.get_or_insert(self.units);
            let shown = Units::ALL.iter().find(|u| u.0 == *scale);
            egui::ComboBox::from_id_salt("song start scale")
                .selected_text(shown.map_or("", |u| u.1))
                .show_ui(ui, |ui| {
                    for (units, name) in Units::ALL {
                        ui.selectable_value(scale, units, name);
                    }
                });
            ui.end_row();
            ui.label("Move Start To:");
            ui.add(egui::TextEdit::singleline(&mut self.start).desired_width(90.));
            ui.end_row();
            ui.checkbox(&mut self.number.0, "Renumber Song Start To:");
            let number = egui::DragValue::new(&mut self.number.1).range(-999_999..=999_999);
            ui.add_enabled(self.number.0, number);
            ui.end_row();
        });
    }
    fn meters(&mut self, ui: &mut egui::Ui, bars: &Bars) {
        egui::Grid::new("change meter")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("New Meter:");
                beats::meter_fields(ui, &mut self.meter, 0);
                ui.end_row();
                ui.label("Starting at Bar:");
                let (first, last) = (bars.number(1), bars.number(999_999));
                let mut number = bars.number(self.bar);
                ui.add(egui::DragValue::new(&mut number).range(first..=last));
                self.bar = bars.numbered(number).unwrap_or(1);
                ui.end_row();
                ui.label("Apply Change To:");
                let shown = To::ALL.iter().find(|t| t.0 == self.to).map_or("", |t| t.1);
                egui::ComboBox::from_id_salt("apply change to")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for (to, name) in To::ALL {
                            ui.selectable_value(&mut self.to, to, name);
                        }
                    });
                ui.end_row();
                ui.label("Change:");
                let counts = self.to == To::Selection && self.ranged();
                ui.add_enabled_ui(counts, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut self.old).range(1..=99_999));
                        ui.label("bars into");
                        ui.add(egui::DragValue::new(&mut self.new).range(1..=99_999));
                    });
                });
                ui.end_row();
            });
    }
    fn realigns(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        let start = self.page == Page::Start;
        ui.label(if start { "Move" } else { "Realign" });
        if !start && self.units != Units::Bars && self.page != Page::Meter {
            ui.checkbox(&mut self.shifts.rulers, "Meter, Tempo and Key Rulers");
            ui.checkbox(&mut self.shifts.notes, "MIDI Tracks");
            let name = "Audio Tracks and Memory Locations";
            ui.checkbox(&mut self.shifts.samples, name);
            return;
        }
        let (only, name) = match start {
            true => (&mut self.alone, "Song Start Only"),
            false => (&mut self.ruler_only, "Meter Ruler Only"),
        };
        skin::radio_value(ui, only, true, name);
        skin::radio_value(ui, only, false, "Tempo Rulers, MIDI Tracks and:");
        let along = !*only;
        ui.add_enabled_ui(along, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(20.);
                let shown = if self.samples { "All" } else { "No" };
                egui::ComboBox::from_id_salt("realign samples")
                    .width(50.)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.samples, true, "All");
                        ui.selectable_value(&mut self.samples, false, "No");
                    });
                ui.label("Audio Tracks and Memory Locations");
            });
        });
    }
}

impl Studio {
    /// Show the window, on this page or the last one.
    pub(super) fn open_times(&mut self, page: Option<Page>) {
        if self.doc.is_none() {
            self.status = "Error · open a session".into();
            return;
        }
        let window = self.editing.times.get_or_insert_default();
        window.page = page.unwrap_or(window.page);
    }
    pub(super) fn meter_at(&mut self, frame: u64) {
        let Some(doc) = &self.doc else { return };
        let bar = Bars::new(doc, &self.score).place(frame).0;
        self.open_times(Some(Page::Meter));
        if let Some(window) = &mut self.editing.times {
            window.seen = None;
            window.next = Some(bar);
        }
    }
    pub(super) fn times_window(&mut self, ctx: &egui::Context) {
        let Some(mut window) = self.editing.times.take() else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let bars = Bars::new(doc, &self.score);
        let clip = || Some(self.area().ok()?.range);
        let range = self.time_range().or_else(clip);
        window.follow(
            doc,
            &bars,
            range.unwrap_or_else(|| self.edited()),
            self.units,
        );
        let (mut open, mut apply) = (true, false);
        egui::Window::new("Time Operations")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(pos2(420., 300.))
            .show(ctx, |ui| {
                apply = window.controls(ui, &bars);
            });
        let command = window.command(&bars);
        if open {
            self.editing.times = Some(window);
        }
        if apply {
            match command {
                Ok(command) => self.action(Action::Command(command)),
                Err(e) => self.status = format!("Error · {e}"),
            }
        }
    }
    /// Ask which bar gets what number, beginning with the one at the cursor.
    pub(super) fn ask_number(&mut self) {
        let Some(doc) = &self.doc else {
            self.status = "Error · open a session".into();
            return;
        };
        let bars = Bars::new(doc, &self.score);
        let at = self.edited().start;
        let number = bars.number(bars.place(at).0);
        self.editing.dialog = Some(edit_dialogs::Dialog::Number(number, number));
    }
    /// The bar that a command gave a meter, once it has.
    pub(super) fn metered(&mut self, bar: u64) -> Result<()> {
        let Some(mut window) = self.editing.times.take() else {
            return Ok(());
        };
        window.seen = None;
        // The next bar is the next to get a meter.
        if window.to == To::Next
            && let Some(doc) = &self.doc
        {
            window.next = Some(bar + 1);
            let at = Bars::new(doc, &self.score).first(bar + 1);
            self.span = self.point_in_lane(at);
            self.selection = None;
            // The cursor goes no further than the session does.
            let at = at.min(self.end);
            self.editing.times = Some(window);
            return self.run(Action::Place(at));
        }
        self.editing.times = Some(window);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::tests::Window as Shown;
    use super::*;

    const THREE: Meter = Meter { beats: 3, unit: 4 };

    fn open(w: &mut Shown) {
        w.studio.open_times(Some(Page::Meter));
        w.frame(vec![]);
    }
    fn command(w: &Shown) -> Result<Command> {
        let bars = Bars::new(w.studio.doc.as_ref().unwrap(), &w.studio.score);
        w.studio.editing.times.as_ref().unwrap().command(&bars)
    }
    fn press(w: &mut Shown, set: impl FnOnce(&mut Window)) {
        let mut window = w.studio.editing.times.take().unwrap();
        set(&mut window);
        w.studio.editing.times = Some(window);
        // The number of bars follows the meter.
        w.frame(vec![]);
        let command = command(w).unwrap();
        w.studio.action(Action::Command(command));
        w.frame(vec![]);
    }
    fn meters(w: &Shown) -> Vec<(u64, u8)> {
        let song = w.studio.doc.as_ref().unwrap().song.as_ref().unwrap();
        let all = song.events.iter().filter(|e| e.meta == Some(0x58));
        all.map(|e| (e.tick / 960, e.data[0])).collect()
    }
    #[test]
    fn meters_go_in_bar_by_bar() -> Result<()> {
        let mut w = Shown::new()?;
        let was = w.studio.doc.clone();
        let rate = u64::from(was.as_ref().unwrap().sample_rate);
        // Closest to the second bar.
        w.studio.cursor = rate * 2 + 90;
        open(&mut w);
        assert_eq!(w.studio.editing.times.as_ref().unwrap().bar, 2);
        press(&mut w, |t| {
            (t.meter, t.to) = (THREE, To::Next);
            t.samples = false;
        });
        assert_eq!(meters(&w), [(4, 3), (7, 4)], "{}", w.studio.status);
        let window = w.studio.editing.times.as_ref().unwrap();
        assert_eq!((window.bar, window.to), (3, To::Next));
        press(&mut w, |t| t.meter.beats = 5);
        assert_eq!(meters(&w), [(4, 3), (7, 5), (12, 4)]);
        w.studio.run(Action::Undo(false))?;
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.doc, was);
        Ok(())
    }
    #[test]
    fn the_song_start_moves_and_gets_a_number() -> Result<()> {
        let mut w = Shown::new()?;
        let was = w.studio.doc.clone().unwrap();
        let rate = u64::from(was.sample_rate);
        w.studio.open_times(Some(Page::Start));
        w.frame(vec![]);
        press(&mut w, |t| {
            (t.scale, t.samples) = (Some(Units::Minutes), false);
            t.number = (true, 5);
        });
        // The scale alone leaves the start where it is.
        let doc = w.studio.doc.clone().unwrap();
        assert_eq!((doc.first_bar(), &doc.song), (5, &was.song));
        // The number that the window shows follows, so nothing moves now either.
        press(&mut w, |t| {
            (t.scale, t.number) = (Some(Units::Bars), (false, 1))
        });
        assert_eq!(w.studio.editing.times.as_ref().unwrap().start, "5|1|000");
        press(&mut w, |t| t.number = (true, 7));
        press(&mut w, |t| t.number = (true, 5));
        assert_eq!(w.studio.doc, Some(doc));
        w.studio.editing.times.as_mut().unwrap().scale = Some(Units::Minutes);
        w.frame(vec![]);
        press(&mut w, |t| t.start = "0:01.5".into());
        let doc = w.studio.doc.clone().unwrap();
        assert_eq!(
            doc.song.as_ref().unwrap().start,
            rate * 3 / 2,
            "{}",
            w.studio.status
        );
        assert_eq!(doc.tracks[0].clips, was.tracks[0].clips);
        let bars = Bars::new(&doc, &w.studio.score);
        assert_eq!(bars.written(rate * 3 / 2), "5|1|000");
        assert_eq!(rulers::read(Units::Bars, "6", &bars), Some(rate * 7 / 2));
        assert_eq!(rulers::read(Units::Bars, "4|1|0", &bars), None);
        w.studio.editing.times.as_mut().unwrap().start = "x".into();
        assert!(command(&w).is_err());
        Ok(())
    }
    #[test]
    fn bars_are_renumbered_in_one_step() -> Result<()> {
        let mut w = Shown::new()?;
        let was = w.studio.doc.clone();
        // Late in the first bar, it is still that one.
        w.studio.cursor = u64::from(was.as_ref().unwrap().sample_rate) * 7 / 4;
        w.studio.ask_number();
        let asked = w.studio.editing.dialog.take();
        assert!(matches!(asked, Some(edit_dialogs::Dialog::Number(1, 1))));
        w.studio.cursor = u64::from(was.as_ref().unwrap().sample_rate) * 2;
        w.studio.ask_number();
        w.frame(vec![]);
        let Some(edit_dialogs::Dialog::Number(2, to)) = &mut w.studio.editing.dialog else {
            panic!("the dialog is not open");
        };
        *to = 1;
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        w.frame(vec![key(true)]);
        w.frame(vec![key(false)]);
        let doc = w.studio.doc.clone().unwrap();
        assert_eq!(doc.first_bar(), 0, "{}", w.studio.status);
        let bars = Bars::new(&doc, &w.studio.score);
        assert_eq!(bars.written(0), "0|1|000");
        assert_eq!(bars.written(u64::from(doc.sample_rate) * 2), "1|1|000");
        assert_eq!(rulers::read(Units::Bars, "0", &bars), Some(0));
        // Places that are typed go by the new numbers.
        assert_eq!(beats::place("1|2", &bars)?.bar, 2);
        assert!(beats::place("-1", &bars).is_err());
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.doc, was);
        // Later bars can have higher numbers than the first may.
        w.studio
            .action(Action::Command(Command::Renumber(1, 999_999)));
        let high = w.studio.doc.clone();
        w.studio.cursor = u64::from(high.as_ref().unwrap().sample_rate) * 2;
        w.studio.ask_number();
        w.frame(vec![]);
        let Some(edit_dialogs::Dialog::Number(from, to)) = w.studio.editing.dialog else {
            panic!("the dialog is not open: {}", w.studio.status);
        };
        assert_eq!((from, to), (1_000_000, 1_000_000), "{}", w.studio.status);
        w.frame(vec![key(true)]);
        w.frame(vec![key(false)]);
        assert_eq!(w.studio.doc, high);
        Ok(())
    }
    #[test]
    fn all_pages_go_on_to_the_next_bar() -> Result<()> {
        let mut w = Shown::new()?;
        w.studio.cursor = u64::from(w.studio.doc.as_ref().unwrap().sample_rate) * 2;
        open(&mut w);
        let mut held = 0;
        for bar in 3..40 {
            // Other units in the main counter change no bar.
            w.studio.units = Units::Samples;
            w.frame(vec![]);
            w.studio.units = Units::Bars;
            press(&mut w, |t| {
                (t.meter, t.to, t.samples) = (THREE, To::Next, false);
            });
            let window = w.studio.editing.times.as_ref().unwrap();
            assert_eq!(window.bar, bar, "{}", w.studio.status);
            let bars = Bars::new(w.studio.doc.as_ref().unwrap(), &w.studio.score);
            let at = w.studio.cursor;
            // Insert and Cut Time start at the cursor, which stops at the end
            // of the session. The bar to get a meter goes on.
            assert_eq!(window.from, bars.written(at));
            assert_eq!(window.frames, Some(at..bars.turned(at, true)));
            assert_eq!(at, bars.first(bar).min(w.studio.end));
            held += u32::from(at == w.studio.end);
        }
        assert!(held > 1, "the end was not reached");
        Ok(())
    }
    #[test]
    fn time_goes_in_by_length_and_comes_out_again() -> Result<()> {
        let mut w = Shown::new()?;
        w.studio.cursor = 0;
        w.studio.open_times(Some(Page::Insert));
        w.frame(vec![]);
        let was = w.studio.doc.clone().unwrap();
        let bars = |w: &Shown| Bars::new(&was, &w.studio.score).first(3);
        let two = bars(&w);
        let mut window = w.studio.editing.times.take().unwrap();
        // One bar to begin with.
        assert_eq!((&*window.from, &*window.until), ("1|1|000", "2|1|000"));
        assert_eq!(window.length, "1|0|000");
        window.length = "2".into();
        window.typed(&Bars::new(&was, &w.studio.score), false, true);
        assert_eq!(window.until, "3|1|000");
        window.until = "2|3".into();
        window.typed(&Bars::new(&was, &w.studio.score), false, false);
        assert_eq!(window.length, "1|2|000");
        window.length = "2|0|0".into();
        window.typed(&Bars::new(&was, &w.studio.score), false, true);
        w.studio.editing.times = Some(window);
        let starts = |d: &Session| {
            d.tracks[0]
                .clips
                .iter()
                .map(|c| c.start)
                .collect::<Vec<_>>()
        };
        press(&mut w, |_| ());
        let doc = w.studio.doc.as_ref().unwrap();
        let later = starts(&was).iter().map(|s| s + two).collect::<Vec<_>>();
        assert_eq!(starts(doc), later, "{}", w.studio.status);
        press(&mut w, |t| {
            t.page = Page::Cut;
            t.until = "3|1|0".into();
        });
        assert_eq!(
            starts(w.studio.doc.as_ref().unwrap()),
            starts(&was),
            "{}",
            w.studio.status
        );
        for wrong in ["from", "until", "length"] {
            w.frame(vec![]);
            let mut window = w.studio.editing.times.take().unwrap();
            let bars = Bars::new(&was, &w.studio.score);
            assert!(window.command(&bars).is_ok());
            let text = match wrong {
                "from" => &mut window.from,
                "until" => &mut window.until,
                _ => &mut window.length,
            };
            *text = "x".into();
            window.typed(
                &Bars::new(&was, &w.studio.score),
                wrong == "from",
                wrong == "length",
            );
            // The places that can still be read are not used.
            let bars = Bars::new(&was, &w.studio.score);
            assert!(window.command(&bars).is_err(), "{wrong}");
            window.seen = None;
            w.studio.editing.times = Some(window);
        }
        w.studio.run(Action::Undo(false))?;
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.doc, Some(was));
        Ok(())
    }
    #[test]
    fn bars_cannot_take_time_from_ahead_of_the_first() -> Result<()> {
        let mut w = Shown::new()?;
        let doc = w.studio.doc.as_mut().unwrap();
        doc.song = Some(std::sync::Arc::new(brotools_engine::Song {
            ppq: 480,
            start: 144_000,
            events: vec![],
            spread: vec![],
            was: vec![],
        }));
        w.studio.score = brotools_engine::midi::Score::compile(doc)?;
        let doc = doc.clone();
        for page in [Page::Insert, Page::Cut] {
            w.studio.units = Units::Bars;
            w.studio.span = Some(tools::Span::over(0..=0, &(48_000..240_000)));
            w.studio.open_times(Some(page));
            w.frame(vec![]);
            let bars = Bars::new(&doc, &w.studio.score);
            let window = w.studio.editing.times.as_mut().unwrap();
            assert_eq!(window.length, "2|0|000");
            window.typed(&bars, false, true);
            assert_eq!(window.frames, Some(48_000..240_000));
            let error = window.command(&bars).unwrap_err().to_string();
            assert!(error.contains("ahead of the first bar"), "{error}");
            // Nothing that cannot be read on the way changes the start.
            for (length, text) in [(true, "2|0|000"), (false, "2|1|000")] {
                for text in ["", text] {
                    let field = match length {
                        true => &mut window.length,
                        false => &mut window.until,
                    };
                    *field = text.into();
                    window.typed(&bars, false, length);
                    assert!(window.command(&bars).is_err(), "{text}");
                }
                assert_eq!(window.frames, Some(48_000..240_000));
            }
            // An unreadable start is not replaced by what it was.
            window.from.clear();
            window.typed(&bars, true, false);
            window.typed(&bars, false, true);
            assert_eq!(window.frames, None);
            // From the first bar on it can.
            window.from = "1|1|000".into();
            window.typed(&bars, true, false);
            assert_eq!(window.frames, Some(144_000..240_000));
            assert!(window.command(&bars).is_ok());
            // Samples reach all of it.
            w.studio.editing.times = None;
            w.studio.units = Units::Samples;
            w.studio.open_times(Some(page));
            w.frame(vec![]);
            let range = match command(&w)? {
                Command::InsertFrames(range, _) | Command::CutFrames(range, _) => range,
                _ => panic!("no samples"),
            };
            assert_eq!(range, 48_000..240_000);
            w.studio.editing.times = None;
        }
        Ok(())
    }
    #[test]
    fn manual_clock_refreshes_a_selection_within_the_same_bar() -> Result<()> {
        let mut window = Window::default();
        let mut doc = blank();
        for tempo in [None, Some(1_000_000), None] {
            doc.set_manual_tempo(tempo)?;
            let score = brotools_engine::midi::Score::compile(&doc)?;
            let bars = Bars::new(&doc, &score);
            window.follow(&doc, &bars, 0..24_000, Units::Bars);
            assert_eq!(window.until, rulers::show(Units::Bars, 24_000, &bars));
            assert_eq!(window.frames, Some(0..24_000));
        }
        Ok(())
    }
    #[test]
    fn timecode_refreshes_without_moving_the_selection() {
        use brotools_engine::timecode::Rate;
        let mut win = Window::default();
        let mut doc = blank();
        let score = Default::default();
        for (index, start) in [(0, 0), (0, 100), (4, 100)] {
            doc.timecode.rate = Rate::ALL[index].0;
            doc.timecode.start = start;
            let bars = Bars::new(&doc, &score);
            win.follow(&doc, &bars, 1..32001, Units::Timecode);
            assert_eq!(win.from, rulers::show(Units::Timecode, 1, &bars));
            assert_eq!(win.until, rulers::show(Units::Timecode, 32001, &bars));
            assert_eq!(win.start, rulers::show(Units::Timecode, 0, &bars));
            assert_eq!(
                win.length,
                rulers::show_length(Units::Timecode, 1, 32001, &bars)
            );
            assert_eq!(win.frames, Some(1..32001));
        }
    }
    #[test]
    fn redefining_film_refreshes_an_open_time_window() {
        let mut win = Window::default();
        let mut doc = blank();
        let score = Default::default();
        for (offset, start) in [(0, "0+00"), (-1, "-0+01")] {
            doc.grouping.film.offset = offset;
            win.follow(&doc, &Bars::new(&doc, &score), 1..32001, Units::Feet);
            assert_eq!(win.from, start);
            assert_eq!(win.start, start);
            assert_eq!(win.length, "1+00");
            assert_eq!(win.frames, Some(1..32001));
        }
    }
    #[test]
    fn time_is_typed_in_the_units_of_the_main_scale() -> Result<()> {
        let mut w = Shown::new()?;
        let was = w.studio.doc.clone().unwrap();
        let rate = u64::from(was.sample_rate);
        // Not on a whole millisecond.
        w.studio.cursor = 1;
        for (units, text, long) in [
            (Units::Minutes, "0:01.500", rate * 3 / 2),
            (Units::Feet, "1+08", rate),
            (Units::Samples, "10007", 10_007),
        ] {
            w.studio.units = units;
            w.studio.open_times(Some(Page::Insert));
            w.frame(vec![]);
            let mut window = w.studio.editing.times.take().unwrap();
            window.length = text.into();
            window.typed(&Bars::new(&was, &w.studio.score), false, true);
            assert_eq!(window.frames, Some(1..1 + long));
            window.shifts = Shifts {
                rulers: false,
                notes: false,
                samples: true,
            };
            let command = window.command(&Bars::new(&was, &w.studio.score))?;
            window.length = "x".into();
            window.typed(&Bars::new(&was, &w.studio.score), false, true);
            let bars = Bars::new(&was, &w.studio.score);
            assert!(window.command(&bars).is_err());
            w.studio.editing.times = Some(window);
            w.studio.action(Action::Command(command));
            let last = |d: &Session| d.tracks[0].clips.iter().map(|c| c.start).max();
            let doc = w.studio.doc.as_ref().unwrap();
            assert_eq!(
                last(doc),
                last(&was).map(|s| s.max(1) + long),
                "{}",
                w.studio.status
            );
            w.studio.run(Action::Undo(false))?;
            assert_eq!(w.studio.doc.as_ref(), Some(&was));
        }
        Ok(())
    }
    #[test]
    fn a_selection_is_fitted_and_locks_ask_first() -> Result<()> {
        let mut w = Shown::new()?;
        let rate = u64::from(w.studio.doc.as_ref().unwrap().sample_rate);
        let mut span = tools::Span::new(0, 0);
        span.extend(0, rate * 4);
        w.studio.span = Some(span);
        open(&mut w);
        press(&mut w, |t| (t.meter, t.samples) = (THREE, false));
        // Two bars of four are closest to three of three.
        assert_eq!(meters(&w), [(0, 3), (9, 4)], "{}", w.studio.status);
        let mut doc = w.studio.doc.clone().unwrap();
        doc.tracks[0].clips.last_mut().unwrap().props.lock.edit = true;
        let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
        w.studio.refresh(doc.clone(), path, pool)?;
        (w.studio.span, w.studio.cursor) = (None, 0);
        w.frame(vec![]);
        press(&mut w, |t| {
            (t.meter.beats, t.to, t.samples) = (1, To::Next, true);
        });
        assert!(matches!(
            w.studio.editing.dialog,
            Some(edit_dialogs::Dialog::Locked(_))
        ));
        assert_eq!(w.studio.doc.as_ref(), Some(&doc));
        assert_eq!(w.studio.editing.times.as_ref().unwrap().bar, 1);
        // Once it is allowed the window goes on as well.
        let Some(edit_dialogs::Dialog::Locked(edit)) = w.studio.editing.dialog.take() else {
            panic!("no question");
        };
        w.studio.allow(*edit);
        w.frame(vec![]);
        assert_ne!(w.studio.doc.as_ref(), Some(&doc), "{}", w.studio.status);
        assert_eq!(w.studio.editing.times.as_ref().unwrap().bar, 2);
        Ok(())
    }
    #[test]
    fn the_bar_follows_undo_and_a_meter_that_was_there() -> Result<()> {
        let mut w = Shown::new()?;
        w.studio.cursor = 0;
        open(&mut w);
        let bar = |w: &Shown| w.studio.editing.times.as_ref().unwrap().bar;
        press(&mut w, |t| {
            (t.meter.beats, t.to, t.samples) = (1, To::Next, false);
        });
        assert_eq!(bar(&w), 2, "{}", w.studio.status);
        w.studio.run(Action::Undo(false))?;
        w.frame(vec![]);
        assert_eq!(bar(&w), 1);
        // It has this meter already, and the next bar comes up all the same.
        let was = w.studio.doc.clone();
        press(&mut w, |t| t.meter = Meter::default());
        assert_eq!(w.studio.doc, was);
        assert_eq!(bar(&w), 2, "{}", w.studio.status);
        Ok(())
    }
}
