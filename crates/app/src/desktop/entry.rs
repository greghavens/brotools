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
        icons::mark(ui, place.with_max_x(place.right() - 9.), now.art(), NUMBER);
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

#[cfg(test)]
#[path = "entry_tests.rs"]
mod tests;
