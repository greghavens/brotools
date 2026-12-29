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
    /// The one being typed, and what was typed so far.
    typed: Option<(usize, String)>,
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
        let middle = range.start.midpoint(range.end);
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
/// The shortest length from `from` on that shows as `text`, or as the next one
/// there is. Up to a day.
pub(super) fn read_length(units: Units, text: &str, from: u64, bars: &Bars) -> Option<u64> {
    let day = 86_400 * u64::from(bars.rate());
    let numbers = |text: &str, mark: char| {
        let parts = text.trim().split(mark).map(|p| p.trim().parse::<u64>());
        parts.collect::<std::result::Result<Vec<_>, _>>().ok()
    };
    let length = match units {
        Units::Samples => text.trim().parse().ok()?,
        Units::Minutes => {
            let (minutes, seconds) = text.trim().rsplit_once(':').unwrap_or(("0", text.trim()));
            let plain = |s: &str| s.bytes().all(|b| b.is_ascii_digit() || b == b'.');
            let seconds = seconds.parse::<f64>().ok().filter(|_| plain(seconds))?;
            let all = minutes.trim().parse::<u32>().ok()?;
            let all = f64::from(all) * 60. + seconds;
            (all * f64::from(bars.rate())).round() as u64
        }
        Units::Timecode => {
            let wanted = bars.code.rate.read(text)?;
            let at = |frame| bars.code.at(frame, bars.rate());
            shortest(day, |n| at(from + n) - at(from) >= wanted)
        }
        Units::Bars => {
            let mut wanted = numbers(text, '|').filter(|w| w.len() < 4)?;
            wanted.resize(3, 0);
            let first = shortest(day, |n| {
                let own = numbers(&bars.length(from, from + n), '|');
                own.is_some_and(|own| own >= wanted)
            });
            // Several frames share a tick, so this goes from tick to tick.
            let whole = |at| bars.frame(bars.tick(at));
            whole(from + first).saturating_sub(whole(from))
        }
    };
    Some(length.min(day))
}
fn shortest(most: u64, reached: impl Fn(u64) -> bool) -> u64 {
    let (mut low, mut high) = (0, most);
    while low < high {
        let mid = low.midpoint(high);
        match reached(mid) {
            true => high = mid,
            false => low = mid + 1,
        }
    }
    low
}

impl Studio {
    /// The selection, or the cursor by itself.
    pub(super) fn rolled(&self) -> std::ops::Range<u64> {
        let span = self.span.as_ref().map(tools::Span::range);
        span.unwrap_or(self.cursor..self.cursor)
    }
    /// Sets the pre-roll or the post-roll from the cursor.
    pub(super) fn point_rolls(&mut self) {
        let range = self.rolled();
        if (range.start..=range.end).contains(&self.cursor) {
            self.status = "The cursor is not before or after the selection".into();
            return;
        }
        self.rolls.point(&range, self.cursor);
    }
    /// The button and the amount of one of them in the transport.
    pub(super) fn roll_field(&mut self, ui: &mut egui::Ui, n: usize, button: Rect, value: Rect) {
        let name = NAMES[n];
        let on = self.rolls.on[n];
        let id = ui.id().with(name);
        let press = ui.interact(button, id, egui::Sense::click());
        press.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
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
        let from = if n == 0 { range.start } else { range.end };
        let empty = blank();
        let doc = self.doc.as_ref().unwrap_or(&empty);
        let bars = Bars::new(doc, &self.score);
        let shown = rulers::show_length(self.units, from, from + self.rolls.amounts[n], &bars);
        if self.rolls.typed.as_ref().is_none_or(|t| t.0 != n) {
            let press = ui.interact(value, id.with("amount"), egui::Sense::click());
            let ink = if on { skin::NUMBER } else { skin::NUMBER_DIM };
            write(ui, value, 11., ink, &shown);
            press.widget_info(|| {
                let words = format!("{name} amount");
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words)
            });
            if press.clicked() {
                self.type_roll(ui, n, shown);
            }
            press.on_hover_text(format!("{name} amount · click to type"));
            return;
        }
        let Some((_, mut text)) = self.rolls.typed.take() else {
            return;
        };
        let ink = match read_length(self.units, &text, from, &bars) {
            Some(_) => skin::NUMBER,
            None => skin::RED,
        };
        let edit = egui::TextEdit::singleline(&mut text)
            .id(id.with("typed"))
            .frame(false)
            .margin(egui::Margin::ZERO)
            .horizontal_align(egui::Align::RIGHT)
            .font(FontId::proportional(11.))
            .text_color(ink);
        let edit = ui.put(value, edit);
        let next = text.contains('/');
        text.retain(|c| c != '/');
        if !next && !edit.lost_focus() {
            self.rolls.typed = Some((n, text));
            return;
        }
        // The key that ends this must not move the cursor as well.
        let ended = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        ended(egui::Key::Enter);
        if ended(egui::Key::Escape) {
            return;
        }
        match read_length(self.units, &text, from, &bars) {
            Some(length) => self.rolls.amounts[n] = length,
            None => self.status = format!("Error · {text} is no length"),
        }
        if next {
            // The other one reads the same events in this frame.
            let slash = |e: &egui::Event| matches!(e, egui::Event::Text(t) if t.contains('/'));
            ui.input_mut(|i| i.events.retain(|e| !slash(e)));
            let other = 1 - n;
            let from = if n == 0 { range.end } else { range.start };
            let to = from + self.rolls.amounts[other];
            let shown = rulers::show_length(self.units, from, to, &bars);
            self.type_roll(ui, other, shown);
        }
    }
    /// Starts typing over what is shown.
    fn type_roll(&mut self, ui: &egui::Ui, n: usize, shown: String) {
        use egui::text::{CCursor, CCursorRange};
        let id = ui.id().with(NAMES[n]).with("typed");
        let mut state = egui::text_edit::TextEditState::default();
        let all = CCursorRange::two(CCursor::new(0), CCursor::new(shown.chars().count()));
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
        self.rolls.typed = Some((n, shown));
    }
}

#[cfg(test)]
#[path = "rolls_tests.rs"]
mod tests;
