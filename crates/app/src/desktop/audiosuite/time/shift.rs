use super::*;
use brotools_engine::{Elastic, audiosuite::Shift};
use rulers::{Bars, Units};
impl Form {
    fn counter(&mut self, ui: &mut egui::Ui, bars: &Bars<'_>, end: bool) {
        let from = self.source.start;
        let units = self.units;
        let limits = self.limits();
        let mut length = self.fit.frames;
        let show = |frames: u64| {
            if end {
                rulers::show(units, from + frames, bars)
            } else {
                rulers::show_length(units, from, from + frames, bars)
            }
        };
        ui.label(if end { "End" } else { "Length" });
        ui.label(show(self.frames()));
        ui.add(
            egui::DragValue::new(&mut length)
                .range(limits.start..=limits.end)
                .speed(if units == Units::Samples {
                    1.
                } else {
                    f64::from(self.rate) / 1000.
                })
                .custom_formatter(|value, _| show(value.round() as u64))
                .custom_parser(|text| {
                    if end {
                        rulers::read(units, text, bars)?.checked_sub(from)
                    } else {
                        edit_dialogs::read_length(units, text, from, true, bars)
                    }
                    .map(|n| n as f64)
                }),
        );
        self.fit.frames = length;
        ui.end_row();
    }
    fn times(&mut self, ui: &mut egui::Ui, bars: &Bars<'_>) {
        ui.horizontal(|ui| {
            for (unit, label) in Units::ALL {
                ui.selectable_value(&mut self.units, unit, label);
            }
        });
        egui::Grid::new("shift times")
            .spacing([14., 4.])
            .show(ui, |ui| {
                ui.label("");
                ui.strong("Original");
                ui.strong("Processed");
                ui.end_row();
                ui.label("Start");
                let start = rulers::show(self.units, self.source.start, bars);
                ui.label(&start);
                ui.label(start);
                ui.end_row();
                self.counter(ui, bars, true);
                self.counter(ui, bars, false);
                ui.label("Tempo");
                ui.add(
                    egui::DragValue::new(&mut self.bpm)
                        .speed(0.1)
                        .max_decimals(6)
                        .range(0.001..=60000000.),
                );
                let mut tempo = self.tempo();
                if ui
                    .add(
                        egui::DragValue::new(&mut tempo)
                            .speed(0.1)
                            .max_decimals(6)
                            .range(self.bpm / 4.0..=self.bpm * 4.),
                    )
                    .changed()
                {
                    self.by_tempo(tempo);
                }
                ui.end_row();
            });
        let mut speed = 100. / self.ratio();
        if ui
            .add(
                egui::Slider::new(&mut speed, 25.0..=400.)
                    .text("Speed")
                    .suffix("%")
                    .logarithmic(true)
                    .max_decimals(10)
                    .clamping(egui::SliderClamping::Edits),
            )
            .changed()
        {
            self.by_ratio(100. / speed);
        }
    }
    pub(super) fn shift(&mut self, ui: &mut egui::Ui, bars: &Bars<'_>, mut shift: Shift) {
        ui.horizontal(|ui| {
            for (mode, label) in Elastic::ALL {
                if ui.selectable_value(&mut shift.mode, mode, label).changed() {
                    self.fit.min_pitch = if mode == Elastic::Monophonic { 80 } else { 40 };
                }
            }
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut shift.linked, false, "Mono");
            ui.selectable_value(&mut shift.linked, true, "Multi-Input");
            ui.separator();
            ui.label("Gain");
            scaled(ui, &mut shift.gain_tenths, -6.0..=0., 10., " dB");
        });
        if matches!(shift.mode, Elastic::Monophonic | Elastic::Polyphonic) {
            ui.horizontal(|ui| {
                ui.label("Range");
                for (pitch, title) in [(50, "Low"), (80, "Mid"), (160, "High"), (40, "Wide")] {
                    ui.selectable_value(&mut self.fit.min_pitch, pitch, title);
                }
            });
        }
        ui.separator();
        self.times(ui, bars);
        ui.separator();
        if shift.mode == Elastic::Varispeed {
            shift.cents = (-1200. * self.ratio().log2()).round().clamp(-2400., 2400.) as i16;
        }
        ui.horizontal(|ui| {
            ui.label("Transpose");
            let changed = scaled(ui, &mut shift.cents, -24.0..=24., 100., " st");
            let mut ratio = 100. * (f64::from(shift.cents) / 1200.).exp2();
            ui.label("Shift");
            let other = ui
                .add(
                    egui::DragValue::new(&mut ratio)
                        .speed(0.01)
                        .range(25.0..=400.)
                        .suffix("%")
                        .fixed_decimals(3),
                )
                .changed();
            if other {
                shift.cents = (1200. * (ratio / 100.).log2()).round() as i16;
            }
            if shift.mode == Elastic::Varispeed && (changed || other) {
                self.by_ratio((-f64::from(shift.cents) / 1200.).exp2());
            }
        });
        match shift.mode {
            Elastic::Monophonic => {
                ui.horizontal(|ui| {
                    ui.label("Formant shift");
                    scaled(ui, &mut shift.formant, -24.0..=24., 100., " st");
                });
            }
            Elastic::Polyphonic | Elastic::Rhythmic => {
                ui.horizontal(|ui| {
                    let mut enabled = shift.threshold.is_some();
                    if ui.checkbox(&mut enabled, "Transient threshold").changed() {
                        shift.threshold = enabled.then_some(-60);
                    }
                    if let Some(db) = &mut shift.threshold {
                        scaled(ui, db, -40.0..=0., 10., " dB");
                    }
                });
                if shift.mode == Elastic::Rhythmic {
                    ui.add(
                        egui::Slider::new(&mut shift.decay, 1..=100)
                            .suffix("%")
                            .text("Decay rate"),
                    );
                } else {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut shift.follow, "Follow");
                        ui.label("Window");
                        let mut size = shift.window_tenths as i16;
                        scaled(ui, &mut size, 6.0..=185., 10., " ms");
                        shift.window_tenths = size as u16;
                    });
                }
            }
            Elastic::Varispeed => {}
        }
        self.fit.treatment = Treatment::Shift(shift);
    }
}
fn scaled(
    ui: &mut egui::Ui,
    value: &mut i16,
    range: std::ops::RangeInclusive<f64>,
    scale: f64,
    suffix: &str,
) -> bool {
    let mut n = f64::from(*value) / scale;
    let changed = ui
        .add(
            egui::DragValue::new(&mut n)
                .range(range)
                .speed(1. / scale)
                .suffix(suffix)
                .fixed_decimals(if scale == 10. { 1 } else { 2 }),
        )
        .changed();
    if changed {
        *value = (n * scale).round() as i16;
    }
    changed
}
