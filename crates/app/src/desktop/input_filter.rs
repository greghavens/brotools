//! A recording filter. Live monitoring and step entry keep hearing the keyboard.
use super::*;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    All,
    Only,
    Except,
}
const MODES: [(Mode, &str); 3] = [
    (Mode::All, "All"),
    (Mode::Only, "Only"),
    (Mode::Except, "All Except"),
];
const KINDS: [&str; 6] = [
    "Notes",
    "Polyphonic Aftertouch",
    "Control Changes",
    "Program Changes",
    "Channel Aftertouch",
    "Pitch Bend",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Filter {
    mode: Mode,
    selected: [bool; 6],
    controller: Option<u8>,
}
impl Filter {
    pub fn accepts(self, bytes: [u8; 3]) -> bool {
        let index = match bytes[0] >> 4 {
            8 | 9 => 0,
            n @ 10..=14 => usize::from(n - 9),
            _ => return true,
        };
        let selected =
            self.selected[index] && (index != 2 || self.controller.is_none_or(|cc| cc == bytes[1]));
        match self.mode {
            Mode::All => true,
            Mode::Only => selected,
            Mode::Except => !selected,
        }
    }
    pub fn read(value: &Value) -> Option<Self> {
        let (name, selected, controller): (String, [bool; 6], Option<u8>) =
            serde_json::from_value(value.clone()).ok()?;
        let mode = MODES.iter().find(|pair| pair.1 == name)?.0;
        if controller.is_some_and(|n| n > 127) {
            return None;
        }
        Some(Self {
            mode,
            selected,
            controller,
        })
    }
    pub fn write(self) -> Value {
        let name = MODES.iter().find(|pair| pair.0 == self.mode).unwrap().1;
        json!([name, self.selected, self.controller])
    }
}
impl Studio {
    pub(super) fn filter_window(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.inputs.filter_dialog.take() else {
            return;
        };
        let mut ok = false;
        let mut cancel = false;
        let area = egui::Modal::new("record input filter".into()).show(ctx, |ui| {
            ui.heading("MIDI Input Filter");
            ui.label("Applies to the next MIDI recording.");
            ui.horizontal(|ui| {
                for (mode, name) in MODES {
                    ui.radio_value(&mut draft.mode, mode, name);
                }
            });
            ui.add_enabled_ui(draft.mode != Mode::All, |ui| {
                for (i, name) in KINDS.iter().enumerate() {
                    ui.checkbox(&mut draft.selected[i], *name);
                    if i == 2 && draft.selected[i] {
                        ui.horizontal(|ui| {
                            let mut one = draft.controller.is_some();
                            if ui.checkbox(&mut one, "One controller").changed() {
                                draft.controller = one.then_some(1);
                            }
                            if let Some(cc) = &mut draft.controller {
                                ui.add(egui::DragValue::new(cc).range(0..=127));
                            }
                        });
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                ok = ui.button("OK").clicked();
            });
        });
        if ok {
            self.keep_filter(draft);
        } else if !cancel && !area.should_close() {
            self.inputs.filter_dialog = Some(draft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_classes_round_trip_on_every_channel() {
        for status in 0x80..=0xef {
            let bytes = [status, 65, 0];
            assert!(Filter::default().accepts(bytes));
            for (i, hi) in [9, 10, 11, 12, 13, 14].into_iter().enumerate() {
                let mut filter = Filter {
                    mode: Mode::Only,
                    ..Default::default()
                };
                filter.selected[i] = true;
                let selected = (status >> 4).max(9) == hi;
                assert_eq!(filter.accepts(bytes), selected);
                filter.mode = Mode::Except;
                assert_eq!(filter.accepts(bytes), !selected);
                assert_eq!(Filter::read(&filter.write()), Some(filter));
            }
        }
    }
}
