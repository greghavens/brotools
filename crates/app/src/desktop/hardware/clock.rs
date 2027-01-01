use super::*;
use brotools_surface::clock_source::Clock;

type Pending = std::thread::JoinHandle<std::result::Result<Clock, String>>;

#[derive(Default)]
pub(super) struct Panel {
    endpoint: String,
    pending: Option<Pending>,
    clock: Option<Clock>,
    choice: usize,
    message: String,
}

impl Panel {
    fn begin(&mut self, change: Option<Clock>) {
        let endpoint = self.endpoint.clone();
        let choice = self.choice;
        self.clock = None;
        self.message.clear();
        let job = std::thread::Builder::new()
            .name("interface clock".into())
            .spawn(move || {
                match change {
                    None => Clock::query(&endpoint),
                    Some(old) => old.apply(choice),
                }
                .map_err(|e| e.to_string())
            });
        match job {
            Ok(job) => self.pending = Some(job),
            Err(e) => self.message = e.to_string(),
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, id: &str, idle: bool) {
        if self.pending.as_ref().is_some_and(|j| !j.is_finished()) {
            ui.spinner();
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if let Some(job) = self.pending.take() {
            match job
                .join()
                .unwrap_or_else(|_| Err("clock worker stopped".into()))
            {
                Ok(clock) => {
                    self.choice = clock.selected();
                    self.clock = Some(clock);
                }
                Err(e) => self.message = e,
            }
        }
        if self.endpoint != id {
            *self = Self {
                endpoint: id.to_owned(),
                ..Default::default()
            };
        }
        if !Clock::available(id) {
            return;
        }
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Read clock").clicked() {
                    self.begin(None);
                }
                if let Some(clock) = &self.clock {
                    egui::ComboBox::from_id_salt("clock source")
                        .selected_text(&clock.sources()[self.choice])
                        .show_ui(ui, |ui| {
                            for (n, name) in clock.sources().iter().enumerate() {
                                ui.selectable_value(&mut self.choice, n, name);
                            }
                        });
                }
            });
            if let Some(clock) = &self.clock
                && self.choice != clock.selected()
            {
                ui.label(format!(
                    "Current clock is {}. Changing it can interrupt audio.",
                    clock.sources()[clock.selected()]
                ));
                if ui.button("Apply clock to interface").clicked() {
                    self.begin(Some(clock.clone()));
                }
            }
        });
        if !idle {
            ui.weak("Stop transport to set the interface clock.");
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
    }
}
