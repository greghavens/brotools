//! Explicit MOTU AVB control and an isolated MIDI message preview.
#[path = "preamp_cc.rs"]
mod cc;

use brotools_surface::motu::{Change, Input, Settings};
use cc::Control;
use eframe::egui;
use std::{
    net::{IpAddr, SocketAddr},
    thread::JoinHandle,
};

struct Preview {
    channel: u8,
    input: u8,
    control: Control,
    value: u8,
}
impl Default for Preview {
    fn default() -> Self {
        Self {
            channel: 1,
            input: 1,
            control: Control::Source,
            value: 0,
        }
    }
}
impl Preview {
    fn show(&mut self, ui: &mut egui::Ui) {
        ui.strong("PRE emulation · offline MIDI preview");
        ui.label("No device connection. No messages are sent or received.");
        let previous = (self.channel, self.input, self.control);
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.channel)
                    .range(1..=16)
                    .prefix("MIDI channel "),
            );
            ui.add(
                egui::DragValue::new(&mut self.input)
                    .range(1..=8)
                    .prefix("Preamp input "),
            );
        });
        ui.horizontal_wrapped(|ui| {
            for (control, label) in [
                (Control::Source, "Source"),
                (Control::Pad, "Pad"),
                (Control::Phantom, "48 V"),
                (Control::Phase, "Invert phase"),
                (Control::HighPass, "High-pass"),
                (Control::Gain, "Gain"),
            ] {
                ui.selectable_value(&mut self.control, control, label);
            }
        });
        if previous != (self.channel, self.input, self.control) {
            self.value = 0;
        }
        ui.horizontal(|ui| match self.control {
            Control::Source => {
                for (value, label) in [(0, "Mic"), (1, "Line"), (2, "Instrument")] {
                    ui.selectable_value(&mut self.value, value, label);
                }
            }
            Control::Gain => {
                ui.add(egui::Slider::new(&mut self.value, 0..=23).text("Gain code"));
            }
            _ => {
                ui.selectable_value(&mut self.value, 0, "Off");
                ui.selectable_value(&mut self.value, 1, "On");
            }
        });
        if let Some([status, controller, data]) =
            cc::message(self.channel, self.input, self.control, self.value)
        {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Hex");
                ui.monospace(format!("{status:02X} {controller:02X} {data:02X}"));
                ui.label(format!("CC {controller} · Value {data}"));
            });
            if controller == 121 {
                ui.label("Instruments may interpret CC 121 as Reset All Controllers.");
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Preamps {
    offline: bool,
    preview: Preview,
    address: String,
    bank: u16,
    channel: u16,
    current: Option<Settings>,
    pending: Option<JoinHandle<Result<Settings, String>>>,
    confirm: Option<bool>,
    trim: i32,
    message: String,
}
impl Preamps {
    fn input(&self) -> Result<Input, String> {
        let text = self.address.trim();
        let address = text
            .parse::<SocketAddr>()
            .or_else(|_| text.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, 80)))
            .map_err(|_| "Enter the interface IP address or IP:port.")?;
        if address.port() == 0 || address.ip().is_unspecified() || address.ip().is_multicast() {
            return Err("Choose an individual interface address and port.".into());
        }
        Ok(Input {
            address,
            bank: self.bank,
            channel: self.channel,
        })
    }
    fn forget(&mut self) {
        self.current = None;
        self.confirm = None;
        self.message.clear();
    }
    pub(super) fn cancel(&mut self) {
        self.confirm = None;
    }
    fn start(&mut self, change: Option<Change>) {
        if self.offline || self.pending.is_some() {
            return;
        }
        if let Some(control) = change {
            let Some(s) = &self.current else { return };
            if let Change::Phantom(on) = control
                && (self.confirm != Some(on) || s.phantom != Some(!on))
            {
                return;
            }
        }
        self.forget();
        match self
            .input()
            .and_then(|input| input.request(change).map_err(|e| e.to_string()))
        {
            Ok(job) => self.pending = Some(job),
            Err(e) => self.message = e,
        }
    }
    fn poll(&mut self) {
        let Some(job) = self.pending.take_if(|job| job.is_finished()) else {
            return;
        };
        match job
            .join()
            .unwrap_or_else(|_| Err("Input worker stopped".into()))
        {
            Ok(s) => {
                self.trim = s.trim.unwrap_or_default();
                self.current = Some(s);
            }
            Err(e) => {
                self.message =
                    format!("Could not verify input settings · {e}. Read before retrying.")
            }
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui) {
        self.poll();
        let previous = self.offline;
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.offline, false, "MOTU AVB");
                ui.selectable_value(&mut self.offline, true, "MIDI preview");
            });
        });
        if previous != self.offline {
            self.forget();
            self.preview = Preview::default();
        }
        ui.separator();
        if self.offline {
            self.preview.show(ui);
            return;
        }
        ui.strong("MOTU AVB · experimental");
        ui.label("Enter the interface IP address on your trusted local network. Bank and channel start at zero.");
        if self.busy() {
            ui.spinner();
            ui.label("Waiting for the interface…");
            return;
        }
        ui.horizontal(|ui| {
            let mut changed = ui
                .add(
                    egui::TextEdit::singleline(&mut self.address)
                        .desired_width(155.)
                        .hint_text("IP address"),
                )
                .changed();
            changed |= ui
                .add(egui::DragValue::new(&mut self.bank).prefix("Bank "))
                .changed();
            changed |= ui
                .add(egui::DragValue::new(&mut self.channel).prefix("Channel "))
                .changed();
            if changed {
                self.forget();
            }
            if ui.button("Read input").clicked() {
                self.start(None);
            }
        });
        if !self.message.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, &self.message);
        }
        let Some(s) = &self.current else { return };
        ui.strong(&s.name);
        if let Some(on) = self.confirm {
            let action = if on { "Enable" } else { "Disable" };
            ui.label(format!(
                "{action} 48 V phantom power on {} · bank {} · channel {}?",
                self.address, self.bank, self.channel
            ));
            ui.label("Check the connected equipment before changing power.");
            if ui.button("Cancel").clicked() {
                self.cancel();
            } else if ui.button(format!("Confirm · {action} 48 V")).clicked() {
                self.start(Some(Change::Phantom(on)));
            }
            return;
        }
        let mut change = None;
        if let (Some(trim), Some((lo, hi))) = (s.trim, s.range) {
            ui.horizontal(|ui| {
                ui.label(format!("Trim {trim} dB"));
                ui.add(
                    egui::DragValue::new(&mut self.trim)
                        .range(lo..=hi)
                        .suffix(" dB"),
                );
                if ui
                    .add_enabled(self.trim != trim, egui::Button::new("Apply trim"))
                    .clicked()
                {
                    change = Some(Change::Trim(self.trim));
                }
            });
        } else if let Some(trim) = s.trim {
            ui.label(format!("Trim {trim} dB"));
        }
        for (name, value, control) in [
            ("Pad", s.pad, Change::Pad as fn(bool) -> Change),
            ("Invert phase", s.phase, Change::Phase),
        ] {
            if let Some(mut on) = value
                && ui.checkbox(&mut on, name).changed()
            {
                change = Some(control(on));
            }
        }
        if let Some(on) = s.phantom {
            ui.horizontal(|ui| {
                ui.strong(if on { "48 V · ON" } else { "48 V · OFF" });
                if ui
                    .button(if on {
                        "Disable 48 V…"
                    } else {
                        "Enable 48 V…"
                    })
                    .clicked()
                {
                    self.confirm = Some(!on);
                }
            });
        }
        if change.is_some() {
            self.start(change);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_is_isolated_from_live_controls() {
        let mut panel = Preamps {
            confirm: Some(true),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut time = 0.;
        let mut frame = |panel: &mut Preamps, events| {
            time += 0.1;
            ctx.run(
                egui::RawInput {
                    events,
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(560.);
                        panel.show(ui);
                    });
                },
            )
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.visual_bounding_rect().center(),
                )),
                _ => None,
            })
            .collect::<std::collections::BTreeMap<_, _>>()
        };
        let pos = frame(&mut panel, vec![])["MIDI preview"];
        frame(&mut panel, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                &mut panel,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }],
            );
        }
        assert!(panel.offline && panel.confirm.is_none());
        panel.preview = Preview {
            channel: 16,
            input: 8,
            control: Control::Gain,
            value: 23,
        };
        let labels = frame(&mut panel, vec![]);
        assert!(labels.contains_key("BF 79 17"));
        assert!(labels.contains_key("CC 121 · Value 23"));
        assert!(!labels.contains_key("Read input"));
        panel.start(None);
        panel.start(Some(Change::Phantom(true)));
        assert!(!panel.busy() && panel.message.is_empty() && panel.current.is_none());
    }

    #[test]
    fn a_change_of_target_or_cancel_revokes_power_confirmation() {
        let mut ui = Preamps {
            address: "127.0.0.1".into(),
            ..Default::default()
        };
        assert_eq!(ui.input().unwrap().address.port(), 80);
        ui.address = "http://localhost/redirect".into();
        assert!(ui.input().is_err());
        ui.address = "127.0.0.1:0".into();
        assert!(ui.input().is_err());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        ui.address = listener.local_addr().unwrap().to_string();
        ui.current = Some(Settings {
            name: "Mic".into(),
            phantom: Some(false),
            pad: None,
            phase: None,
            trim: None,
            range: None,
        });
        ui.start(Some(Change::Phantom(true)));
        assert!(!ui.busy());
        ui.confirm = Some(true);
        ui.cancel();
        ui.start(Some(Change::Phantom(true)));
        assert!(!ui.busy());
        ui.confirm = Some(true);
        ui.channel += 1;
        ui.forget();
        ui.start(Some(Change::Phantom(true)));
        assert!(!ui.busy() && ui.current.is_none() && ui.confirm.is_none());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
