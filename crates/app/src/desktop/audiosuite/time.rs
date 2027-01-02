//! Destination samples are authoritative. Opening a control must never
//! round a nonintegral number of seconds, beats or timecode frames.
mod pitch;
mod shift;
use super::*;
use brotools_engine::audiosuite::{Command, Shift, TimeFit, Treatment};
use std::ops::Range;

pub(super) struct Form {
    pub(super) id: u64,
    pitch: Option<pitch::Pitch>,
    units: rulers::Units,
    bypass: bool,
    clipped: bool,
    source: Range<u64>,
    rate: u32,
    bpm: f64,
    pub(super) fit: TimeFit,
}
impl Form {
    fn new(source: Range<u64>, rate: u32, bpm: f64) -> Self {
        let fit = TimeFit::new(source.end - source.start);
        Self {
            id: 0,
            units: rulers::Units::Samples,
            bypass: false,
            clipped: false,
            pitch: None,
            source,
            rate,
            bpm,
            fit,
        }
    }
    pub(super) fn audition(&self, doc: &mut Session) -> AudioSuite {
        if let Some(pitch) = &self.pitch {
            let mut tone = Track::auxiliary("Reference pitch".into());
            tone.inserts.push(pitch.signal());
            doc.tracks.push(tone);
        }
        self.preview_job()
    }
    fn preview_job(&self) -> AudioSuite {
        Command::Time(if self.bypass {
            TimeFit::new(self.frames())
        } else {
            self.fit
        })
        .job()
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
        if let Treatment::Shift(settings) = self.fit.treatment {
            self.shift(ui, bars, settings);
            return;
        }
        let source = self.frames();
        if let Some(pitch) = &mut self.pitch {
            pitch.show(ui, source, &mut self.fit);
            return;
        }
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
        Self::quality(ui, &mut self.fit);
    }
    fn quality(ui: &mut egui::Ui, fit: &mut TimeFit) {
        ui.add(
            egui::Slider::new(&mut fit.crossfade_ms, 1..=100)
                .text("Crossfade")
                .suffix(" ms"),
        );
        ui.add(
            egui::Slider::new(&mut fit.min_pitch, 40..=1000)
                .text("Minimum pitch")
                .suffix(" Hz"),
        );
        ui.horizontal(|ui| {
            ui.label("Sound");
            ui.add(egui::Slider::new(&mut fit.rhythm, 0..=100).show_value(false));
            ui.label("Rhythm");
        });
    }
}
impl Studio {
    pub(super) fn open_time_shift(&mut self) -> Result<()> {
        self.open_time_fit(false)?;
        if let Some(form) = &mut self.suites.duration {
            form.fit.treatment = Treatment::Shift(Shift::default());
            form.fit.min_pitch = 40;
        }
        Ok(())
    }
    pub(super) fn open_time_fit(&mut self, pitch: bool) -> Result<()> {
        let target = self.audiosuite_target()?;
        if target.range.is_empty() {
            return Err("Select audio to stretch".into());
        }
        let doc = self.doc.as_ref().ok_or("Open a session")?;
        let bars = rulers::Bars::new(doc, &self.score);
        let bpm = 60_000_000. / f64::from(bars.pace(target.range.start).2.max(1));
        let mut form = Form::new(target.range, doc.sample_rate, bpm);
        form.id = self.suites.next;
        self.suites.next += 1;
        if pitch {
            form.pitch = Some(pitch::Pitch::default());
            form.fit = form.fit.pitch(form.frames(), 0, true, 0);
        }
        self.suites.duration = Some(form);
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
        let mut preview = false;
        let was_dry = form.bypass;
        let shift = matches!(form.fit.treatment, Treatment::Shift(_));
        let active = self.suites.preview.as_ref().filter(|p| p.owner == form.id);
        egui::Window::new(form.fit.title())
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
                if shift {
                    let peak = active.map_or(0., |p| p.levels[0].max(p.levels[1]));
                    form.clipped |= peak >= 1.;
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut form.bypass, "Bypass preview");
                        let db = 20. * peak.max(1e-5).log10();
                        ui.add(
                            egui::ProgressBar::new(((db + 60.) / 60.).clamp(0., 1.))
                                .desired_width(125.)
                                .text(format!("{db:.1} dBFS")),
                        );
                        if form.clipped && ui.button("Clip · clear").clicked() {
                            form.clipped = false;
                        }
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    preview = ui
                        .button(if active.is_some() { "Stop" } else { "Preview" })
                        .clicked();
                    for (label, dest) in
                        [("Render to Playlist", true), ("Render to Clip List", false)]
                    {
                        if ui.button(label).clicked() {
                            press = Some(dest);
                        }
                    }
                });
            });
        let job = form.preview_job();
        if let Some(playing) = active {
            if preview || press.is_some() || !keep || !valid || playing.job != job {
                self.quiet_audiosuite();
                preview = was_dry != form.bypass && press.is_none();
            } else if let Some(pitch) = &form.pitch
                && let Some(play) = &playing.play
            {
                if let Some(Some(live)) = play.inserts.last().and_then(|rack| rack.first()) {
                    live.update(&pitch.signal());
                } else {
                    self.quiet_audiosuite();
                    self.status = "Reference pitch unavailable · preview stopped".into();
                }
            }
        }
        if reload {
            let result = if shift {
                self.open_time_shift()
            } else {
                self.open_time_fit(form.pitch.is_some())
            };
            if let Err(e) = result {
                self.status = format!("Error · {e}")
            } else {
                return;
            }
        }
        if preview && valid && keep {
            let mut own = Suite::new(form.id, Choice::Own(spec("trim").expect("built-in trim")));
            own.handle = 0.;
            own.job = job;
            if let Err(e) = self.begin_audiosuite(&own, true) {
                self.status = format!("Error · {e}");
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
    fn time_shift_changes_units_and_preview_without_changing_the_print() {
        let doc: Session =
            serde_json::from_str(r#"{"version":1,"sample_rate":48000,"tracks":[]}"#).unwrap();
        let studio = Studio::default();
        let ctx = egui::Context::default();
        let mut form = Form::new(2400..50400, 48000, 120.);
        form.fit.treatment = Treatment::Shift(Shift::default());
        form.by_ratio(100. / 100.1);
        let exact = form.fit;
        assert_eq!(exact.frames, 47952);
        for (unit, _) in rulers::Units::ALL {
            form.units = unit;
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    form.controls(ui, &doc, &rulers::Bars::new(&doc, &studio.score))
                });
            });
            assert_eq!(form.fit, exact, "{unit:?}");
        }
        form.bypass = true;
        assert_eq!(form.preview_job(), Command::Time(TimeFit::new(48000)).job());
        assert_eq!(form.fit, exact);
        form.bypass = false;
        assert_eq!(form.preview_job(), Command::Time(exact).job());
    }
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
