//! Identify Beat: says which bars and beats a selection is.
use super::*;
use brotools_engine::{Beat, Meter, Place};
use rulers::{Bars, Units};
use std::ops::Range;

pub(super) struct Ask {
    range: Range<u64>,
    /// The start and the end. A lone spot has no end.
    ends: [End; 2],
}
struct End {
    place: String,
    meter: Meter,
}
impl Ask {
    fn new(range: Range<u64>, bars: &Bars) -> Self {
        let end = |frame| {
            let (beats, unit) = bars.signature(frame);
            let unit = unit.min(64) as u8;
            End {
                place: rulers::show(Units::Bars, frame, bars),
                meter: Meter { beats, unit },
            }
        };
        Self {
            ends: [end(range.start), end(range.end)],
            range,
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let one = self.range.is_empty();
        let names = if one {
            ["Location", ""]
        } else {
            ["Start", "End"]
        };
        let grid = egui::Grid::new("beats").num_columns(3).spacing([10., 8.]);
        grid.show(ui, |ui| {
            for name in ["", "Location", "Time Signature"] {
                ui.label(name);
            }
            ui.end_row();
            let count = if one { 1 } else { 2 };
            for (n, end) in self.ends.iter_mut().take(count).enumerate() {
                ui.label(names[n]);
                let edit = egui::TextEdit::singleline(&mut end.place).desired_width(90.);
                let edit = ui.add(edit);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if n == 0 && ui.memory(|m| m.focused().is_none()) && !enter {
                    edit.request_focus();
                }
                meter_fields(ui, &mut end.meter, n);
                ui.end_row();
            }
        });
    }
}
pub(super) fn meter_fields(ui: &mut egui::Ui, meter: &mut Meter, n: usize) {
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut meter.beats).range(1..=99));
        ui.label("/");
        egui::ComboBox::from_id_salt(("unit", n))
            .width(44.)
            .selected_text(meter.unit.to_string())
            .show_ui(ui, |ui| {
                for unit in [1, 2, 4, 8, 16, 32, 64] {
                    let text = unit.to_string();
                    ui.selectable_value(&mut meter.unit, unit, text);
                }
            });
    });
}
/// Bars, beats and ticks as they were typed. The rest stands for what is left
/// out.
pub(super) fn parts(text: &str, rest: [u64; 3]) -> Result<[u64; 3]> {
    let error = "type bar|beat|tick";
    let parts = text.split('|').map(|p| p.trim().parse::<u64>());
    let mut parts = parts
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| error)?;
    if parts.len() < 3 {
        parts.extend(&rest[parts.len()..]);
    }
    Ok(parts.try_into().map_err(|_| error)?)
}
/// A bar, beat and tick, with the bar counted from 1 whatever its number is.
pub(super) fn spot(text: &str, bars: &Bars) -> Result<[u64; 3]> {
    let (bar, rest) = text.split_once('|').unwrap_or((text, "1|0"));
    let number = bar
        .trim()
        .parse::<i64>()
        .map_err(|_| "type bar|beat|tick")?;
    let bar = bars.numbered(number);
    let bar = bar.ok_or_else(|| format!("the first bar is number {}", bars.number(1)))?;
    parts(&format!("{bar}|{rest}"), [1, 1, 0])
}
pub(super) fn place(text: &str, bars: &Bars) -> Result<Place> {
    let [bar, beat, tick] = spot(text, bars)?;
    let (beat, tick) = (u32::try_from(beat)?, u32::try_from(tick)?);
    Ok(Place { bar, beat, tick })
}
impl End {
    fn read(&self, bars: &Bars) -> Result<Beat> {
        Ok(Beat {
            place: place(&self.place, bars)?,
            meter: self.meter,
        })
    }
}

impl Studio {
    pub(super) fn ask_beat(&mut self) {
        let Some(doc) = &self.doc else {
            self.status = "Error · open a session".into();
            return;
        };
        if let Err(e) = doc.require_conductor() {
            self.status = format!("Error · {e}");
            return;
        }
        let clip = || Some(self.area().ok()?.range);
        let range = self.time_range().or_else(clip);
        let range = range.unwrap_or_else(|| self.edited());
        let ask = Ask::new(range, &Bars::new(doc, &self.score));
        self.editing.dialog = Some(edit_dialogs::Dialog::Beat(ask));
    }
    /// The dialog stays open with what was typed if this fails.
    pub(super) fn identify(&mut self, ask: Ask) {
        if let Err(e) = self.identified(&ask)
            && !e.is::<elastic::Later>()
        {
            self.status = format!("Error · {e}");
            self.editing.dialog = Some(edit_dialogs::Dialog::Beat(ask));
        }
    }
    fn identified(&mut self, ask: &Ask) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let bars = Bars::new(doc, &self.score);
        let from = ask.ends[0].read(&bars)?;
        let to = match ask.range.is_empty() {
            true => from,
            false => ask.ends[1].read(&bars)?,
        };
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        next.identify_beat(ask.range.clone(), from, to)?;
        if next != before {
            self.refresh(next, self.path.clone(), self.pool.clone())?;
            self.history.record(before);
        }
        let bpm = 60_000_000. / f64::from(self.score.tempo_at_tick(self.tick_of(ask.range.start)));
        self.status = format!("Identified {} · {bpm:.2} BPM", ask.ends[0].place.trim());
        Ok(())
    }
    fn tick_of(&self, frame: u64) -> u64 {
        self.score.tick_at_frame(frame).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::tests::Window;
    use super::*;

    fn ask(w: &mut Window) -> &mut Ask {
        match &mut w.studio.editing.dialog {
            Some(edit_dialogs::Dialog::Beat(ask)) => ask,
            _ => panic!("the dialog is not open"),
        }
    }
    fn enter(w: &mut Window) {
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        w.frame(vec![key(true)]);
        w.frame(vec![key(false)]);
    }
    #[test]
    fn ctrl_i_opens_the_dialog() -> Result<()> {
        let mut w = Window::new()?;
        let key = |modifiers| egui::Event::Key {
            key: egui::Key::I,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        // Importing audio has its own key. That one opens a file dialog, so it
        // is not pressed here.
        w.frame(vec![key(egui::Modifiers::NONE)]);
        assert!(w.studio.editing.dialog.is_none());
        w.frame(vec![key(egui::Modifiers::COMMAND)]);
        ask(&mut w);
        Ok(())
    }
    #[test]
    fn a_selection_is_identified_in_one_step() -> Result<()> {
        let mut w = Window::new()?;
        let was = w.studio.doc.clone().unwrap();
        let mut span = tools::Span::new(0, 1_000);
        span.extend(0, 81_000);
        w.studio.span = Some(span);
        w.studio.ask_beat();
        w.frame(vec![]);
        ask(&mut w).ends[0].place = "1".into();
        ask(&mut w).ends[1].place = "two".into();
        enter(&mut w);
        assert!(w.studio.status.contains("bar|beat|tick"));
        assert_eq!(w.studio.doc.as_ref(), Some(&was));
        ask(&mut w).ends[1].place = "1|1".into();
        enter(&mut w);
        assert!(
            w.studio.status.contains("later beat"),
            "{}",
            w.studio.status
        );
        ask(&mut w).ends[1].place = "2|1|000".into();
        enter(&mut w);
        assert!(w.studio.editing.dialog.is_none(), "{}", w.studio.status);
        let doc = w.studio.doc.clone().unwrap();
        let bars = Bars::new(&doc, &w.studio.score);
        assert_eq!(bars.written(1_000), "1|1|000");
        assert_eq!(bars.written(81_000), "2|1|000");
        assert_eq!(doc.tracks, was.tracks);
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.doc.as_ref(), Some(&was));
        Ok(())
    }
    #[test]
    fn without_a_selection_it_is_the_cursor() -> Result<()> {
        let mut w = Window::new()?;
        (w.studio.span, w.studio.selection) = (None, None);
        w.studio.cursor = 7_000;
        w.studio.ask_beat();
        w.frame(vec![]);
        ask(&mut w).ends[0].place = "1|1|000".into();
        enter(&mut w);
        assert!(w.studio.editing.dialog.is_none(), "{}", w.studio.status);
        assert_eq!(
            w.studio.doc.as_ref().unwrap().song.as_ref().unwrap().start,
            7_000
        );
        Ok(())
    }
}
