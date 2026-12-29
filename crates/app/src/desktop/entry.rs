//! How long and how loud new notes are. The Edit window and every MIDI Editor
//! window have settings of their own.
use super::*;
use roll::Value;
use skin::NUMBER;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Entry {
    length: Value,
    /// Take the grid value instead. A grid that counts time has none.
    follow: bool,
    pub velocity: u8,
}
impl Default for Entry {
    fn default() -> Self {
        Self {
            length: Value::new(4),
            follow: false,
            velocity: 80,
        }
    }
}
impl Entry {
    pub fn length(self, grid: Option<Value>) -> Value {
        grid.filter(|_| self.follow).unwrap_or(self.length)
    }
    #[cfg(test)]
    pub fn set(&mut self, length: Value, follow: bool) {
        (self.length, self.follow) = (length, follow);
    }
    fn choices(&mut self, ui: &mut egui::Ui, grid: Option<Value>) {
        let mut now = self.length(grid);
        // Any value chosen here stops following, also the one the grid has.
        if midi_editor::values(ui, &mut now) {
            (self.length, self.follow) = (now, false);
        }
        ui.separator();
        ui.checkbox(&mut self.follow, "Follow Grid");
    }
    pub fn duration(&mut self, ui: &mut egui::Ui, place: Rect, grid: Option<Value>) {
        let now = self.length(grid);
        let tail = if self.follow {
            " · follows the grid"
        } else {
            ""
        };
        let help = format!("Default note duration · {}{tail}", now.name());
        let press = midi_editor::popup(ui, place, "Default Note Duration", &help, "");
        let field = place.with_max_x(place.right() - 9.);
        match symbol(now) {
            Ok(art) => icons::mark(ui, field, art, NUMBER),
            Err(words) => {
                let wide = |size| {
                    let font = FontId::proportional(size);
                    ui.painter().layout_no_wrap(words.clone(), font, NUMBER)
                };
                let size = 10. * (field.width() / wide(10.).size().x).min(1.);
                let line = wide(size);
                let at = field.center() - line.size() / 2.;
                ui.painter().galley(at, line, NUMBER);
            }
        }
        egui::Popup::menu(&press)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.choices(ui, grid));
    }
    pub fn loudness(&mut self, ui: &mut egui::Ui, place: Rect) {
        ui.scope(|ui| {
            tracks::numbers(ui);
            ui.put(
                place,
                egui::DragValue::new(&mut self.velocity).range(1..=127),
            )
            .on_hover_text("Default note on velocity");
        });
    }
}
/// The symbol of a note value, or how to write it if there is none.
fn symbol(value: Value) -> std::result::Result<&'static str, String> {
    Ok(match (value.part, value.dotted, value.triplet) {
        (4, false, false) => "note-quarter",
        (8, false, false) => "note-eighth",
        (8, false, true) => "note-eighth-triplet",
        (16, false, false) => "note-sixteenth",
        (32, false, false) => "note-thirtysecond",
        (part, dotted, triplet) => {
            let part = if part == 0 {
                "1".into()
            } else {
                format!("1/{part}")
            };
            let tail = match (dotted, triplet) {
                (true, _) => ".",
                (_, true) => "T",
                _ => "",
            };
            return Err(format!("{part}{tail}"));
        }
    })
}

#[cfg(test)]
#[path = "entry_tests.rs"]
mod tests;
