//! Operator-initiated MOTU AVB control. No settings are loaded from sessions.
use brotools_surface::motu::{Change, Input, Settings};
use eframe::egui;
use std::{
    net::{IpAddr, SocketAddr},
    thread::JoinHandle,
};

#[derive(Default)]
pub(super) struct Preamps {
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
        if self.pending.is_some() {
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
