//! Destination samples are authoritative. Opening a control must never
//! round a nonintegral number of seconds, beats or timecode frames.
use super::*;
use brotools_engine::audiosuite::{Command, TimeFit};
use std::ops::Range;

pub(super) struct Form {
    source: Range<u64>,
    rate: u32,
    bpm: f64,
    fit: TimeFit,
}
impl Form {
    fn new(source: Range<u64>, rate: u32, bpm: f64) -> Self {
        let fit = TimeFit::new(source.end - source.start);
        Self {
            source,
            rate,
            bpm,
            fit,
        }
    }
    fn frames(&self) -> u64 {
        self.source.end - self.source.start
    }
    fn ratio(&self) -> f64 {
        self.fit.frames as f64 / self.frames() as f64
    }
    fn tempo(&self) -> f64 {
        self.bpm / self.ratio()
    }
    fn limits(&self) -> Range<u64> {
        self.frames().div_ceil(4)
            ..self
                .frames()
                .saturating_mul(4)
                .min(u64::MAX - self.source.start)
    }
    fn length(&mut self, n: f64) {
        let limits = self.limits();
        self.fit.frames = (n.round() as u64).clamp(limits.start, limits.end)
    }
    fn by_tempo(&mut self, bpm: f64) {
        self.length(self.frames() as f64 * self.bpm / bpm)
    }
    fn by_ratio(&mut self, r: f64) {
        self.length(self.frames() as f64 * r)
    }
    fn grid(&mut self, ui: &mut egui::Ui, doc: &Session, bars: &rulers::Bars<'_>) {
        let (from, to) = (self.source.start, self.source.end);
        let hz = f64::from(self.rate);
        let limits = self.limits();

        ui.label("");
        ui.strong("Source");
        ui.strong("Destination");
        ui.end_row();
        ui.label("Samples");
        ui.label(self.frames().to_string());
        ui.add(egui::DragValue::new(&mut self.fit.frames).range(limits.start..=limits.end));
        ui.end_row();
        ui.label("Seconds");
        ui.label(format!("{:.6}", self.frames() as f64 / hz));
        let mut seconds = self.fit.frames as f64 / hz;
        if ui
            .add(
                egui::DragValue::new(&mut seconds)
                    .range(limits.start as f64 / hz..=limits.end as f64 / hz)
                    .speed(0.001)
                    .fixed_decimals(6),
            )
            .changed()
        {
            self.length(seconds * hz);
        }
        ui.end_row();
        ui.label("Bars | Beats");
        ui.label(bars.length(from, to));
        ui.label(bars.length(from, from + self.fit.frames));
        ui.end_row();
        ui.label("Start → Stop");
        let tc = &doc.timecode;
        ui.label(tc.show(from, self.rate));
        let mut stop = from + self.fit.frames;
        if ui
            .add(
                egui::DragValue::new(&mut stop)
                    .range((from + limits.start)..=(from + limits.end))
                    .speed(hz / f64::from(tc.rate.count()))
                    .custom_formatter(|value, _| tc.show(value.round() as u64, self.rate))
                    .custom_parser(|s| tc.sample(s, self.rate).map(|n| n as f64)),
            )
            .changed()
        {
            self.fit.frames = stop - from;
        }
        ui.end_row();
        ui.label("Tempo (BPM)");
        ui.add(
            egui::DragValue::new(&mut self.bpm)
                .speed(0.1)
                .fixed_decimals(3)
                .range(0.001..=60000000.)
                .clamp_existing_to_range(false),
        )
        .on_hover_text("Adjust the source tempo without changing the session tempo map.");
        let mut tempo = self.tempo();
        if ui
            .add(
                egui::DragValue::new(&mut tempo)
                    .speed(0.1)
                    .fixed_decimals(3)
                    .range(self.bpm / 4.0..=self.bpm * 4.),
            )
            .changed()
        {
            self.by_tempo(tempo);
        }
        ui.end_row();
    }
    fn controls(&mut self, ui: &mut egui::Ui, doc: &Session, bars: &rulers::Bars<'_>) {
        egui::Grid::new("time-fit")
            .spacing([18., 6.])
            .show(ui, |ui| self.grid(ui, doc, bars));
        ui.separator();
        let mut ratio = self.ratio() * 100.;
        if ui
            .add(
                egui::Slider::new(&mut ratio, 25.0..=400.)
                    .suffix("%")
                    .text("Duration ratio")
                    .max_decimals(5)
                    .clamping(egui::SliderClamping::Edits),
            )
            .changed()
        {
            self.by_ratio(ratio / 100.);
        }
        ui.add(
            egui::Slider::new(&mut self.fit.crossfade_ms, 1..=100)
                .text("Crossfade")
                .suffix(" ms"),
        );
        ui.add(
            egui::Slider::new(&mut self.fit.min_pitch, 40..=1000)
                .text("Minimum pitch")
                .suffix(" Hz"),
        );
        ui.horizontal(|ui| {
            ui.label("Sound");
            ui.add(egui::Slider::new(&mut self.fit.rhythm, 0..=100).show_value(false));
            ui.label("Rhythm");
        });
    }
}
impl Studio {
    pub(super) fn open_time_fit(&mut self) -> Result<()> {
        let target = self.audiosuite_target()?;
        if target.range.is_empty() {
            return Err("Select audio to stretch".into());
        }
        let doc = self.doc.as_ref().ok_or("Open a session")?;
        let bars = rulers::Bars::new(doc, &self.score);
        let bpm = 60_000_000. / f64::from(bars.pace(target.range.start).2.max(1));
        self.suites.duration = Some(Form::new(target.range, doc.sample_rate, bpm));
        Ok(())
    }
    pub(super) fn time_fit_window(&mut self, ctx: &egui::Context, free: bool) {
        let Some(mut form) = self.suites.duration.take() else {
            return;
        };
        let mut keep = true;
        let mut press = None;
        let Some(doc) = self.doc.as_ref() else { return };
        let current = self.audiosuite_target().ok().map(|t| t.range);
        let valid = current.as_ref() == Some(&form.source) && form.rate == doc.sample_rate;
        let mut reload = false;
        egui::Window::new("Time Compression and Expansion")
            .open(&mut keep)
            .resizable(false)
            .enabled(free && !self.suites.busy() && !self.taken())
            .show(ctx, |ui| {
                if !valid {
                    ui.label("The selected time has changed.");
                    reload = ui.button("Use current selection").clicked();
                    return;
                }
                form.controls(ui, doc, &rulers::Bars::new(doc, &self.score));
                ui.separator();
                ui.horizontal(|ui| {
                    for (label, dest) in
                        [("Render to Playlist", true), ("Render to Clip List", false)]
                    {
                        if ui.button(label).clicked() {
                            press = Some(dest);
                        }
                    }
                });
            });
        if reload {
            if let Err(e) = self.open_time_fit() {
                self.status = format!("Error · {e}")
            } else {
                return;
            }
        }
        if let Some(dest) = press {
            match self.print_command(Command::Time(form.fit), dest) {
                Ok(()) => keep = false,
                Err(e) => self.status = format!("Error · {e}"),
            }
        }
        if keep {
            self.suites.duration = Some(form);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_fit_reciprocal_edits_do_not_quantize_to_whole_seconds() {
        let mut form = Form::new(700..48700, 48000, 120.);
        form.by_tempo(96.);
        assert_eq!(form.fit.frames, 60000);
        assert_eq!(form.ratio(), 1.25);
        form.by_ratio(0.5);
        assert_eq!(form.tempo(), 240.);
        form.length(33007.);
        let tempo = form.tempo();
        form.by_tempo(tempo);
        assert_eq!(form.fit.frames, 33007);
    }
}
