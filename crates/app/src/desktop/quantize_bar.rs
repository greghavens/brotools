//! The Quantize Controls in the toolbars of the Edit window and the MIDI
//! Editors. They show and change the settings of the Quantize page itself.
use super::*;
use midi_ops::{Page, Settings};
use skin::*;

/// Where everything is in one of the toolbars.
struct Spots {
    well: Rect,
    grid: Rect,
    /// Each is a name that switches it on and off, and the value behind it.
    strength: (Rect, Rect),
    swing: (Rect, Rect),
    now: Rect,
    page: Rect,
    /// For what is recorded.
    input: Rect,
}
/// Room for the group in the Edit window, and in a MIDI Editor.
pub(super) const WIDE: f32 = 166.;
pub(super) const LONG: f32 = 358.;

impl Spots {
    fn edit(o: egui::Pos2) -> Self {
        let at = |top, left, high, wide| toolbar::at(o, top, left, high, wide);
        Self {
            well: at(7., 8., 45., 150.),
            grid: at(13., 46., 14., 108.),
            strength: (at(32., 13., 14., 45.), at(32., 58., 14., 30.)),
            swing: (at(32., 92., 14., 34.), at(32., 126., 14., 30.)),
            now: at(58., 8., 20., 48.),
            page: at(58., 59., 20., 48.),
            input: at(58., 110., 20., 48.),
        }
    }
    fn midi(o: egui::Pos2) -> Self {
        let at = |top, left, high, wide| toolbar::at(o, top, left, high, wide);
        Self {
            well: at(9., 38., 22., 248.),
            grid: at(13., 43., 14., 90.),
            strength: (at(13., 139., 14., 45.), at(13., 184., 14., 30.)),
            swing: (at(13., 219., 14., 34.), at(13., 253., 14., 30.)),
            now: at(10., 5., 20., 31.),
            page: at(10., 288., 20., 31.),
            input: at(10., 322., 20., 31.),
        }
    }
}
/// Where Input Quantize is in the group that begins at `o`.
#[cfg(test)]
pub(super) fn input_spots(o: egui::Pos2) -> [egui::Pos2; 2] {
    [Spots::edit(o), Spots::midi(o)].map(|s| s.input.center())
}
/// A name that switches a value on and off. A new value also turns it on.
/// Returns whether anything was changed.
fn switch<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    (name, field): (Rect, Rect),
    (on, value): &mut (bool, T),
    words: &str,
    range: std::ops::RangeInclusive<T>,
) -> bool {
    let press = ui.interact(
        name,
        ui.id().with(("quantize", words)),
        egui::Sense::click(),
    );
    let (enabled, lit) = (ui.is_enabled(), *on);
    let full = format!("Quantize {words}");
    press.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, lit, &full)
    });
    let ink = if lit { C::WHITE } else { LABEL };
    let (short, words) = (words, format!("{words}:"));
    text(
        ui,
        name.left_center(),
        Align2::LEFT_CENTER,
        10.,
        ink,
        &words,
    );
    let mut changed = press.clicked();
    *on ^= changed;
    press.on_hover_text(format!("{full} · Click to turn it on or off"));
    ui.scope(|ui| {
        tracks::numbers(ui);
        if !lit {
            ui.visuals_mut().override_text_color = Some(NUMBER_DIM);
        }
        let (value, new) = midi_ops::typed_in_bar(ui, field, short, value, range);
        if new {
            (*on, changed) = (true, true);
        }
        value.on_hover_text(full);
    });
    changed
}
fn values(ui: &mut egui::Ui, at: &Spots, to: &mut Settings) -> bool {
    let words = to.grid_name();
    let press = ui.interact(at.grid, ui.id().with("quantize grid"), egui::Sense::click());
    let enabled = ui.is_enabled();
    press.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, enabled, "Quantize Grid")
    });
    let art = at.grid.with_max_x(at.grid.left() + 14.);
    if let Some(name) = to.grid_art() {
        icons::mark(ui, art, name, NUMBER);
    }
    let end = at.grid.right_center() - vec2(11., 0.);
    text(ui, end, Align2::RIGHT_CENTER, 11., NUMBER, &words);
    let arrow = at.grid.with_min_x(at.grid.right() - 8.);
    icons::mark(ui, arrow, "dropdown-small", LABEL);
    let press = press.on_hover_text("Quantize Grid");
    let mut changed = false;
    window::choices(&press, |ui| changed = to.grids(ui));
    changed |= switch(ui, at.strength, &mut to.strength, "Strength", 0..=100);
    changed | switch(ui, at.swing, &mut to.swing, "Swing", 0..=300)
}
/// A button with its symbol in the middle.
fn button(ui: &mut egui::Ui, place: Rect, face: Key<'_>, art: &'static str) -> bool {
    let ink = if face.enabled {
        LABEL
    } else {
        LABEL.gamma_multiply(0.4)
    };
    let press = key(ui, place, face);
    let art_place = Rect::from_center_size(place.center(), vec2(31., 20.));
    icons::mark(ui, art_place, art, ink);
    press.clicked()
}
impl Studio {
    pub(super) fn edit_quantize(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        let spots = Spots::edit(o);
        well(ui, spots.well);
        let place = pos2(o.x + 13., spots.grid.center().y);
        text(ui, place, Align2::LEFT_CENTER, 10., C::WHITE, "Grid:");
        self.quantize_controls(ui, &spots);
    }
    pub(super) fn midi_quantize(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        let spots = Spots::midi(o);
        well(ui, spots.well);
        self.quantize_controls(ui, &spots);
    }
    fn quantize_controls(&mut self, ui: &mut egui::Ui, at: &Spots) {
        let settings = &mut self.editing.midi_ops.settings;
        let mut changed = values(ui, at, settings);
        let more = settings.has_more();
        let help = "Quantize with these settings · Ctrl+Alt+0";
        let now = Key::new("Quantize", help).enabled(self.doc.is_some());
        if button(ui, at.now, now, "quantize") {
            self.quantize_now();
            changed = true;
        }
        let help = match more {
            true => "Quantize Settings · Options are on that are not shown here · Alt+0",
            false => "Quantize Settings · Alt+0",
        };
        let page = Key::new("Quantize Settings", help).lit(more, toolbar::BLUE);
        if button(ui, at.page, page, "quantize-settings") {
            self.operations(ui.ctx(), Some(Page::Quantize));
        }
        if self.input_quantize(ui, at.input) {
            self.operations(ui.ctx(), Some(Page::Input));
        }
        if changed {
            // The other windows show the same.
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

#[cfg(test)]
#[path = "quantize_bar_tests.rs"]
mod tests;
