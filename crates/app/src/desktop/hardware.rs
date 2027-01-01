//! The Hardware Setup window: the audio devices that were found, and what each
//! of them says it can do.
use super::*;
use skin::*;

#[cfg(target_os = "linux")]
mod clock;
#[cfg(target_os = "linux")]
mod levels;

const SIZE: egui::Vec2 = vec2(620., 300.);

#[derive(Default)]
pub(super) struct Hardware {
    pub open: bool,
    chosen: Option<String>,
    #[cfg(target_os = "linux")]
    clock: clock::Panel,
    #[cfg(target_os = "linux")]
    levels: levels::Panel,
}
fn khz(rate: u32) -> String {
    format!("{}", f64::from(rate) / 1000.)
}
impl Studio {
    pub(super) fn open_hardware(&mut self) {
        if self.hardware.open && self.reveals() {
            return;
        }
        self.hardware.open = true;
        self.look_for_hardware();
    }
    /// It may open devices, which no recording should notice.
    fn look_for_hardware(&mut self) {
        #[cfg(target_os = "linux")]
        if self.hardware.levels.busy() {
            return;
        }
        if self.tape.live.is_none() && self.recording.is_none() {
            self.io.scan();
        }
    }
    /// Returns a key meant for the session.
    pub(super) fn hardware_window(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        if !self.hardware.open {
            return None;
        }
        let shell = window::Shell {
            id: egui::Id::new("Hardware Setup"),
            title: "Hardware Setup",
            size: SIZE,
            least: SIZE,
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            ui.add_enabled_ui(free, |ui| self.hardware_face(ui));
        });
        self.keep_devices();
        self.hardware.open = open;
        key
    }
    fn hardware_face(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
            let across = egui::Layout::left_to_right(egui::Align::TOP);
            ui.allocate_ui_with_layout(vec2(604., 250.), across, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(230.);
                    ui.strong("Peripherals");
                    #[cfg(target_os = "linux")]
                    if self.hardware.levels.busy() {
                        ui.disable();
                    }
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for d in &self.io.endpoints {
                            let on = self.hardware.chosen.as_ref() == Some(&d.id);
                            let name = egui::Button::selectable(on, &d.name).truncate();
                            if ui.add(name).on_hover_text(&d.id).clicked() {
                                self.hardware.chosen = Some(d.id.clone());
                            }
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("hardware details")
                    .show(ui, |ui| {
                        ui.vertical(|ui| self.hardware_details(ui));
                    });
            });
            ui.horizontal(|ui| {
                let still = self.tape.live.is_none() && self.recording.is_none();
                let ready = still && self.io.pending.is_none();
                #[cfg(target_os = "linux")]
                let ready = ready && !self.hardware.levels.busy();
                if ui
                    .add_enabled(ready, egui::Button::new("Refresh"))
                    .clicked()
                {
                    self.look_for_hardware();
                }
                ui.label(RichText::new(&self.io.status).size(11.).color(HEAD));
            });
        });
    }
    fn hardware_details(&mut self, ui: &mut egui::Ui) {
        #[cfg(target_os = "linux")]
        let idle = self.playback.is_none()
            && !self.takes()
            && !self.waiting()
            && self.io.pending.is_none();
        let io = &mut self.io;
        let chosen = self.hardware.chosen.as_ref();
        let Some(d) = io.endpoints.iter().find(|d| Some(&d.id) == chosen) else {
            ui.label("Choose a device on the left.");
            return;
        };
        #[cfg(target_os = "linux")]
        let clock_id = d.id.clone();
        ui.strong(&d.name);
        let used = [(&io.input, "Input"), (&io.output, "Output")];
        let used = used.into_iter().filter(|u| u.0.as_ref() == Some(&d.id));
        let used = used.map(|u| u.1).collect::<Vec<_>>();
        let channels = |n: u16| match n {
            0 => "None".into(),
            n => format!("{n}"),
        };
        let mut rows = vec![
            (
                "Driver",
                d.id.split(':').next().unwrap_or("").to_uppercase(),
            ),
            ("Inputs", channels(d.width.input)),
            ("Outputs", channels(d.width.output)),
        ];
        let rates = d.offers.rates();
        if !rates.is_empty() {
            let rates = rates.into_iter().map(khz);
            let rates = rates.collect::<Vec<_>>().join(", ");
            rows.push(("Sample Rates", format!("{rates} kHz")));
        }
        let blocks = d.offers.blocks();
        if !blocks.is_empty() {
            let blocks = blocks.into_iter().map(|(a, b)| format!("{a} to {b}"));
            let blocks = blocks.collect::<Vec<_>>().join(", ");
            rows.push(("Buffer Sizes", format!("{blocks} samples")));
        }
        if !used.is_empty() {
            rows.push(("Chosen for", used.join(" and ")));
        }
        if let Some(doc) = &self.doc {
            rows.push(("Session", format!("{} kHz", khz(doc.sample_rate))));
        }
        egui::Grid::new("hardware").num_columns(2).show(ui, |ui| {
            for (name, value) in rows {
                ui.label(RichText::new(name).color(LABEL));
                ui.label(value);
                ui.end_row();
            }
            // It is one setting for all devices, so it shows where it counts.
            if used.is_empty() {
                return;
            }
            let label = ui.label(RichText::new("H/W Buffer Size").color(LABEL));
            let name = |n: Option<u32>| match n {
                Some(n) => format!("{n} samples"),
                None => "Driver default".into(),
            };
            let menu = egui::ComboBox::from_id_salt("buffer").selected_text(name(io.block));
            let menu = menu.show_ui(ui, |ui| {
                let rate = self.doc.as_ref().map(|d| d.sample_rate);
                let sizes = (4..=12).map(|power| 1 << power);
                let sizes = sizes.filter(|n| io.takes(*n, rate)).collect::<Vec<_>>();
                let mut block = io.block;
                for size in std::iter::once(None).chain(sizes.into_iter().map(Some)) {
                    ui.selectable_value(&mut block, size, name(size));
                }
                io.choose_block(block);
            });
            menu.response.labelled_by(label.id);
            ui.end_row();
        });
        #[cfg(target_os = "linux")]
        self.hardware.clock.show(ui, &clock_id, idle);
        #[cfg(target_os = "linux")]
        self.hardware.levels.show(ui, &clock_id, idle);
        ui.label("Choose the devices to play and record with in Setup > Playback Engine.");
    }
}
