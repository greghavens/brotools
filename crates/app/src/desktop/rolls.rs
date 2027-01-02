//! What plays before a take or a selection, and after it.
use super::*;
use egui::{Align2, FontId};
use rulers::{Bars, Units};

pub(super) const NAMES: [&str; 2] = ["Pre-roll", "Post-roll"];

#[derive(Default)]
pub(super) struct Rolls {
    /// Frames before and after.
    pub amounts: [u64; 2],
    pub on: [bool; 2],
    typed: Option<Typed>,
}
/// An amount with the keyboard.
struct Typed {
    n: usize,
    units: Units,
    /// What it showed at first, and what was typed so far.
    was: String,
    text: String,
    /// What was typed before the field was there to take it.
    early: Vec<egui::Event>,
}
impl Rolls {
    /// Frames that play before and after, as far as that is wanted.
    pub fn active(&self) -> [u64; 2] {
        [0, 1].map(|n| if self.on[n] { self.amounts[n] } else { 0 })
    }
    /// Where both flags stand around this range.
    pub fn flags(&self, range: &std::ops::Range<u64>) -> [u64; 2] {
        let [before, after] = self.amounts;
        [
            range.start.saturating_sub(before),
            range.end.saturating_add(after),
        ]
    }
    /// Moves a flag, and sets the other as far away if `both`.
    pub fn drag(&mut self, n: usize, range: &std::ops::Range<u64>, to: u64, both: bool) {
        let away = match n {
            0 => range.start.saturating_sub(to),
            _ => to.saturating_sub(range.end),
        };
        self.amounts[n] = away;
        if both {
            self.amounts = [away; 2];
        }
    }
    /// Outside the range this sets and enables one of them. Within, it disables
    /// the nearer one and sets it to nothing.
    pub fn point(&mut self, range: &std::ops::Range<u64>, at: u64) {
        let middle = range.start + (range.end - range.start).div_ceil(2);
        let n = usize::from(at >= middle);
        let outside = at < range.start || at > range.end;
        match outside {
            true => self.drag(n, range, at, false),
            false => self.amounts[n] = 0,
        }
        self.on[n] = outside;
    }
    /// Both off if both are on, and otherwise both on.
    pub fn switch(&mut self) {
        self.on = [self.on != [true; 2]; 2];
    }
}
/// How the counter writes a roll at this place. A pre-roll is measured up to
/// it, as bars differ in length, or on from it if the session starts too late.
fn written(units: Units, n: usize, at: u64, amount: u64, bars: &Bars) -> String {
    let from = at.checked_sub(amount).filter(|_| n == 0);
    let from = from.unwrap_or(at);
    rulers::show_length(units, from, from.saturating_add(amount), bars)
}
/// Reads the same again. Up to a day.
fn read(units: Units, n: usize, at: u64, text: &str, bars: &Bars) -> Option<u64> {
    let length = |later| edit_dialogs::read_length(units, text, at, later, bars);
    let found = match n {
        // Without room for it there, it takes all there is at least.
        0 => length(false).or_else(|| Some(length(true)?.max(at))),
        _ => length(true),
    };
    Some(found?.min(86_400 * u64::from(bars.rate())))
}

impl Studio {
    /// The Timeline selection, or the cursor by itself.
    pub(super) fn rolled(&self) -> std::ops::Range<u64> {
        // An empty one stays behind when the cursor moves.
        let range = self.timeline_range();
        // Apart from the Edit selection a point is where playback comes back to.
        let at = self.began.filter(|_| self.split.is_some());
        let at = at.unwrap_or(self.cursor);
        range.unwrap_or(at..at)
    }
    /// Sets the pre-roll or the post-roll from the cursor.
    pub(super) fn point_rolls(&mut self) {
        let range = self.rolled();
        if (range.start..=range.end).contains(&self.insertion()) {
            self.status = "The cursor is not before or after the selection".into();
            return;
        }
        self.rolls.point(&range, self.insertion());
    }
    /// The button and the amount of one of them in the transport.
    pub(super) fn roll_field(&mut self, ui: &mut egui::Ui, n: usize, button: Rect, value: Rect) {
        let name = NAMES[n];
        let on = self.rolls.on[n];
        let id = ui.id().with(name);
        let press = ui.interact(button, id, egui::Sense::click());
        super::skin::describe(&press, || {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name)
        });
        if on {
            ui.painter().rect_filled(button, 2., arm::GREEN);
        }
        let ink = if on { C::BLACK } else { skin::NUMBER_DIM };
        let write = |ui: &egui::Ui, place: Rect, size: f32, ink: C, text: &str| {
            let spot = pos2(place.right() - 2., place.center().y);
            let font = FontId::proportional(size);
            ui.painter()
                .text(spot, Align2::RIGHT_CENTER, text, font, ink);
        };
        write(ui, button, 9., ink, name);
        if press.clicked() {
            self.rolls.on[n] = !on;
        }
        press.on_hover_text(format!("{name} · click to turn on or off"));
        let range = self.rolled();
        let places = [range.start, range.end];
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let amounts = self.rolls.amounts;
        let shown = |n: usize| written(self.units, n, places[n], amounts[n], &bars);
        let Some(mut typed) = self.rolls.typed.take_if(|t| t.n == n) else {
            let shown = shown(n);
            let press = ui.interact(value, id.with("amount"), egui::Sense::click());
            let ink = if on { skin::NUMBER } else { skin::NUMBER_DIM };
            write(ui, value, 11., ink, &shown);
            super::skin::describe(&press, || {
                let words = format!("{name} amount");
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words)
            });
            if press.clicked() {
                self.type_roll(ui, n, shown, Vec::new());
            }
            press.on_hover_text(format!("{name} amount · click to type"));
            return;
        };
        let length = read(typed.units, n, places[n], &typed.text, &bars);
        let ink = match length {
            Some(_) => skin::NUMBER,
            None => skin::RED,
        };
        // A slash goes on to the other one, and so does what follows it.
        let slash = |e: &egui::Event| matches!(e, egui::Event::Text(t) if t == "/");
        let typing = |e: &egui::Event| {
            use egui::Event::{Copy, Cut, Key, Paste, Text};
            matches!(e, Copy | Cut | Key { .. } | Paste(_) | Text(_))
        };
        let mut next = None;
        // In its first frame the field could not tell that a key ended it.
        let ready = ui.memory(|m| m.had_focus_last_frame(id.with("typed")));
        ui.input_mut(|i| {
            if ready {
                i.events.splice(0..0, typed.early.drain(..));
            }
            i.events.retain(|e| match &mut next {
                None if slash(e) => {
                    next = Some(Vec::new());
                    false
                }
                Some(rest) if typing(e) => {
                    rest.push(e.clone());
                    false
                }
                _ => true,
            });
        });
        let edit = egui::TextEdit::singleline(&mut typed.text)
            .id(id.with("typed"))
            .frame(false)
            .margin(egui::Margin::ZERO)
            .horizontal_align(egui::Align::RIGHT)
            .font(FontId::proportional(11.))
            .text_color(ink);
        let edit = ui.put(value, edit);
        if next.is_none() && !edit.lost_focus() {
            self.rolls.typed = Some(typed);
            return;
        }
        let escaped = next.is_none() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        // None of these keys may do anything else as well.
        ui.input_mut(|i| i.events.retain(|e| !typing(e)));
        if escaped {
            return;
        }
        let other = shown(1 - n);
        // What is shown is rounded, so an untouched amount stays as it is.
        if typed.text != typed.was {
            match read(typed.units, n, places[n], &typed.text, &bars) {
                Some(length) => self.rolls.amounts[n] = length,
                None => self.status = format!("Error · {} is no length", typed.text),
            }
        }
        if let Some(early) = next {
            self.type_roll(ui, 1 - n, other, early);
        }
    }
    /// Starts typing over what is shown.
    fn type_roll(&mut self, ui: &egui::Ui, n: usize, shown: String, early: Vec<egui::Event>) {
        use egui::text::{CCursor, CCursorRange};
        let id = ui.id().with(NAMES[n]).with("typed");
        let mut state = egui::text_edit::TextEditState::default();
        let all = CCursorRange::two(CCursor::new(0), CCursor::new(shown.chars().count()));
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
        self.rolls.typed = Some(Typed {
            n,
            units: self.units,
            was: shown.clone(),
            text: shown,
            early,
        });
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
#[path = "rolls_tests.rs"]
mod tests;
