use super::*;
use std::ops::Range;

#[derive(Default)]
pub(super) struct Cycle {
    pub enabled: bool,
    range: Range<u64>,
}

impl Cycle {
    pub fn recall(&mut self, range: Option<Range<u64>>) {
        self.enabled = range.is_some();
        if let Some(r) = range {
            self.range = r;
        }
    }
    /// Whether it is a part of the session that somebody has chosen.
    pub fn kept(&self, end: u64) -> bool {
        !self.range.is_empty() && self.range != (0..end)
    }
    pub fn active(&self) -> Option<Range<u64>> {
        self.enabled.then(|| self.range.clone())
    }
    pub fn resize(&mut self, end: u64) {
        if self.range.end > end || self.range.is_empty() {
            self.range = 0..end;
            self.enabled = false;
        }
    }
    pub fn controls(&mut self, ui: &mut egui::Ui, end: u64, cursor: u64, playing: bool) {
        let title = if self.enabled { "Loop •" } else { "Loop" };
        ui.menu_button(title, |ui| {
            ui.label("Playback loop · samples");
            if playing {
                ui.label("Pause to change the loop.");
            }
            ui.add_enabled_ui(!playing && end > 0, |ui| {
                ui.checkbox(&mut self.enabled, "Repeat during playback");
                ui.horizontal(|ui| {
                    ui.label("In");
                    ui.add(
                        egui::DragValue::new(&mut self.range.start)
                            .range(0..=self.range.end.saturating_sub(1)),
                    );
                    if ui
                        .add_enabled(cursor < self.range.end, egui::Button::new("Set at cursor"))
                        .clicked()
                    {
                        self.range.start = cursor;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Out");
                    ui.add(
                        egui::DragValue::new(&mut self.range.end)
                            .range((self.range.start + 1).min(end)..=end),
                    );
                    if ui
                        .add_enabled(
                            cursor > self.range.start && cursor <= end,
                            egui::Button::new("Set at cursor"),
                        )
                        .clicked()
                    {
                        self.range.end = cursor;
                    }
                });
                if ui.button("Whole timeline").clicked() {
                    self.range = 0..end;
                }
                ui.label("Out is exclusive. Enable Loop for range exports in Media.");
            });
        });
    }
}
