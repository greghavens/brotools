use super::*;

pub(super) struct Pitch {
    coarse: i16,
    fine: i16,
    gain: f32,
    corrected: bool,
    reference: bool,
    note: i16,
    detune: i16,
    level: f32,
}
impl Default for Pitch {
    fn default() -> Self {
        Self {
            coarse: 0,
            fine: 0,
            gain: 0.,
            corrected: true,
            reference: false,
            note: 69,
            detune: 0,
            level: -24.,
        }
    }
}
fn note_name(note: i16) -> String {
    let names = [
        "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
    ];
    format!("{}{}", names[note as usize % 12], note / 12 - 1)
}
impl Pitch {
    fn cents(&self) -> i16 {
        self.coarse * 100 + self.fine
    }
    fn ratio(&self) -> f64 {
        (f64::from(self.cents()) / 1200.).exp2()
    }
    fn set_ratio(&mut self, ratio: f64) {
        let cents = (ratio.log2() * 1200.).round().clamp(-1200., 1200.) as i16;
        self.coarse = cents / 100;
        self.fine = cents % 100;
    }
    fn hz(&self) -> f32 {
        440. * (f32::from((self.note - 69) * 100 + self.detune) / 1200.).exp2()
    }
    pub(super) fn signal(&self) -> Insert {
        let mut tone = Insert::fresh("signal");
        let signal = spec("signal").expect("built-in sine generator");
        tone.set(&signal.params[0], self.hz());
        tone.set(
            &signal.params[1],
            if self.reference { self.level } else { -95. },
        );
        tone
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, source: u64, fit: &mut TimeFit) {
        ui.add(
            egui::Slider::new(&mut self.gain, -96.0..=12.)
                .step_by(0.1)
                .suffix(" dB")
                .text("Input gain"),
        );
        ui.add(egui::Slider::new(&mut self.coarse, -12..=12).text("Coarse (semitones)"));
        let room = match self.coarse {
            12 => -99..=0,
            -12 => 0..=99,
            _ => -99..=99,
        };
        self.fine = self.fine.clamp(*room.start(), *room.end());
        ui.add(egui::Slider::new(&mut self.fine, room).text("Fine (cents)"));
        let mut ratio = self.ratio();
        if ui
            .add(
                egui::Slider::new(&mut ratio, 0.5..=2.)
                    .logarithmic(true)
                    .fixed_decimals(5)
                    .text("Pitch ratio"),
            )
            .changed()
        {
            self.set_ratio(ratio);
        }
        ui.checkbox(&mut self.corrected, "Time correction");
        *fit = fit.pitch(
            source,
            self.cents(),
            self.corrected,
            (self.gain * 10.).round() as i16,
        );
        ui.label(format!(
            "Source {source} samples    Output {} samples",
            fit.frames
        ));
        ui.add_enabled_ui(self.corrected, |ui| Form::quality(ui, fit));
        ui.separator();
        ui.checkbox(&mut self.reference, "Reference pitch (preview only)");
        ui.horizontal(|ui| {
            ui.label("Note");
            ui.add(
                egui::DragValue::new(&mut self.note)
                    .range(21..=103)
                    .custom_formatter(|n, _| note_name(n as i16))
                    .custom_parser(|text| {
                        (21..=103)
                            .find(|&n| {
                                note_name(n).eq_ignore_ascii_case(&text.trim().replace('#', "♯"))
                            })
                            .map(f64::from)
                    }),
            );
            ui.label("Detune");
            ui.add(
                egui::DragValue::new(&mut self.detune)
                    .range(-99..=99)
                    .suffix(" ct"),
            );
            ui.label(format!("{:.2} Hz", self.hz()));
        });
        ui.add(
            egui::Slider::new(&mut self.level, -95.0..=0.)
                .step_by(0.1)
                .suffix(" dB")
                .text("Reference level"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pitch_ratio_and_detuned_reference_are_independent() {
        let mut p = Pitch::default();
        for cents in [-1200, -1199, -100, -99, -1, 0, 1, 99, 100, 1199, 1200] {
            let ratio = (f64::from(cents) / 1200.).exp2();
            p.set_ratio(ratio);
            assert_eq!(p.cents(), cents);
            assert_eq!(p.ratio(), ratio);
        }
        p.set_ratio(1.5);
        assert_eq!((p.coarse, p.fine), (7, 2));
        let signal = spec("signal").unwrap();
        assert_eq!(p.signal().value(&signal.params[1]), -95.);
        p.reference = true;
        p.note = 57;
        p.detune = 50;
        let tone = p.signal();
        assert!((tone.value(&signal.params[0]) - 226.4465).abs() < 0.001);
        assert_eq!(tone.value(&signal.params[1]), -24.);
        assert_eq!(p.cents(), 702);
    }
}
