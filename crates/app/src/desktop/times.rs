//! The Time Operations window. It stays open and follows the selection.
use super::*;
use brotools_engine::{Meter, Reach, Realign};
use edits::Command;
use rulers::Bars;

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
pub(super) struct Window {
    meter: Meter,
    to: To,
    bar: u64,
    /// Bars of the selection, and what they become.
    old: u64,
    new: u64,
    ruler_only: bool,
    samples: bool,
    seen: Option<Seen>,
    /// What the number of new bars was worked out for, and what came out.
    fitted: Option<(u64, u64, Meter, u64)>,
}
/// The selection that the bars were read from, and what gave them numbers.
#[derive(PartialEq)]
struct Seen {
    range: std::ops::Range<u64>,
    bars: (u64, u64),
    song: Option<Box<brotools_engine::Song>>,
}
impl Seen {
    fn new(doc: &Session, bars: &Bars, range: std::ops::Range<u64>) -> Self {
        Self {
            bars: (bars.near(range.start), bars.near(range.end)),
            range,
            song: doc.song.clone(),
        }
    }
}
impl Default for Window {
    fn default() -> Self {
        Self {
            meter: Meter::default(),
            to: To::Selection,
            bar: 1,
            old: 1,
            new: 1,
            ruler_only: false,
            samples: true,
            seen: None,
            fitted: None,
        }
    }
}
impl Window {
    fn follow(&mut self, doc: &Session, bars: &Bars, range: std::ops::Range<u64>) {
        let seen = Seen::new(doc, bars, range);
        if self.seen.as_ref() != Some(&seen) {
            self.bar = seen.bars.0;
            self.old = seen.bars.1.saturating_sub(self.bar).max(1);
            (self.seen, self.fitted) = (Some(seen), None);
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
    fn command(&self) -> Command {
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
        Command::Meter(self.bar, self.meter, reach, realign)
    }
    fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        egui::Grid::new("change meter")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("New Meter:");
                beats::meter_fields(ui, &mut self.meter, 0);
                ui.end_row();
                ui.label("Starting at Bar:");
                ui.add(egui::DragValue::new(&mut self.bar).range(1..=999_999));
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
        ui.separator();
        ui.label("Realign");
        ui.radio_value(&mut self.ruler_only, true, "Meter Ruler Only");
        ui.radio_value(
            &mut self.ruler_only,
            false,
            "Tempo Rulers, MIDI Tracks and:",
        );
        ui.add_enabled_ui(!self.ruler_only, |ui| {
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
        ui.separator();
        ui.button("Apply").clicked()
    }
}

impl Studio {
    pub(super) fn open_times(&mut self) {
        if self.doc.is_none() {
            self.status = "Error · open a session".into();
            return;
        }
        self.editing.times.get_or_insert_default();
    }
    pub(super) fn times_window(&mut self, ctx: &egui::Context) {
        let Some(mut window) = self.editing.times.take() else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let bars = Bars::new(doc, &self.score);
        let span = self.span.as_ref().map(|s| s.range());
        let clip = || Some(self.area().ok()?.range);
        let range = span.filter(|r| !r.is_empty()).or_else(clip);
        window.follow(doc, &bars, range.unwrap_or(self.cursor..self.cursor));
        let (mut open, mut apply) = (true, false);
        egui::Window::new("Time Operations")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(pos2(420., 300.))
            .show(ctx, |ui| {
                ui.label("Change Meter");
                ui.separator();
                apply = window.controls(ui);
            });
        let command = window.command();
        if open {
            self.editing.times = Some(window);
        }
        if apply {
            self.action(Action::Command(command));
        }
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
            window.bar = bar + 1;
            let at = Bars::new(doc, &self.score).first(window.bar);
            (self.span, self.selection) = (None, None);
            // The cursor goes no further than the session does.
            let at = at.min(self.end);
            let seen = Seen::new(doc, &Bars::new(doc, &self.score), at..at);
            (window.seen, window.fitted) = (Some(seen), None);
            self.editing.times = Some(window);
            return self.run(Action::Seek(at));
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
        w.studio.open_times();
        w.frame(vec![]);
    }
    fn press(w: &mut Shown, set: impl FnOnce(&mut Window)) {
        let mut window = w.studio.editing.times.take().unwrap();
        set(&mut window);
        w.studio.editing.times = Some(window);
        // The number of bars follows the meter.
        w.frame(vec![]);
        let command = w.studio.editing.times.as_ref().unwrap().command();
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
