use super::*;
use brotools_surface::{capture_level::Level, clock_source::Clock};

type Pending = std::thread::JoinHandle<std::result::Result<Vec<Level>, String>>;

#[derive(Default)]
pub(super) struct Panel {
    endpoint: String,
    pending: Option<Pending>,
    levels: Vec<Level>,
    selected: usize,
    value: i64,
    message: String,
}
impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.pending.as_ref().is_some_and(|j| !j.is_finished())
    }
    fn begin(&mut self, change: Option<Level>) {
        let endpoint = self.endpoint.clone();
        let value = self.value;
        self.message.clear();
        self.levels.clear();
        let job = std::thread::Builder::new()
            .name("capture mixer".into())
            .spawn(move || {
                match change {
                    None => Level::query(&endpoint),
                    Some(level) => level.apply(value),
                }
                .map_err(|e| e.to_string())
            });
        match job {
            Ok(job) => self.pending = Some(job),
            Err(e) => self.message = e.to_string(),
        }
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, id: &str, idle: bool) {
        if self.busy() {
            ui.spinner();
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if let Some(job) = self.pending.take() {
            match job
                .join()
                .unwrap_or_else(|_| Err("mixer worker stopped".into()))
            {
                Ok(levels) if levels.is_empty() => {
                    self.message = "No supported capture levels".into()
                }
                Ok(levels) => {
                    self.selected = self.selected.min(levels.len() - 1);
                    self.value = levels[self.selected].value();
                    self.levels = levels;
                }
                Err(e) => self.message = e,
            }
        }
        if self.endpoint != id {
            *self = Self {
                endpoint: id.into(),
                ..Default::default()
            };
        }
        if !Clock::available(id) {
            return;
        }
        ui.add_enabled_ui(idle, |ui| {
            if ui.button("Read capture levels").clicked() {
                self.begin(None);
            }
            if self.levels.is_empty() {
                return;
            }
            egui::ComboBox::from_id_salt("capture level")
                .selected_text(self.levels[self.selected].label())
                .show_ui(ui, |ui| {
                    for (n, level) in self.levels.iter().enumerate() {
                        if ui
                            .selectable_value(&mut self.selected, n, level.label())
                            .changed()
                        {
                            self.value = level.value();
                        }
                    }
                });
            let current = &self.levels[self.selected];
            ui.add(
                egui::Slider::new(&mut self.value, current.bounds())
                    .integer()
                    .text("Driver units"),
            );
            if self.value != current.value() {
                ui.label(format!(
                    "Current level is {}. Applies to every channel of this control.",
                    current.value()
                ));
                if ui.button("Apply capture level").clicked() {
                    self.begin(Some(current.clone()));
                }
            }
        });
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
    }
}
