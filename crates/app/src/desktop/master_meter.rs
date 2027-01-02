//! Read a short snapshot of the analyzer. No UI work occurs on the audio thread.
use super::*;
use brotools_engine::plugins::master_meter::{Event, LIMIT, Meter};
use stage::meter::{Link, Worker};
use std::fmt::Write as _;

#[derive(Default)]
struct History {
    live: [f32; 2],
    peak: [f32; 2],
    lights: [bool; 2],
    clear: [bool; 2],
    events: Vec<Event>,
}

#[derive(Default)]
pub(super) struct MasterMeter {
    pub open: bool,
    pub worker: Option<Worker>,
    history: [History; 2],
    threshold: f32,
    setting: f32,
    rate: u32,
    factor: u64,
    offset: i64,
    input: String,
    clock: bool,
    tab: usize,
    sort: usize,
    descending: bool,
    message: String,
}

fn db(value: f32) -> String {
    if value > 0. {
        format!("{:+.3}", 20. * value.log10())
    } else {
        "−∞".into()
    }
}
fn parse(text: &str, clock: bool, rate: u32) -> Result<i64> {
    let text = text.trim();
    if !clock {
        return Ok(text.parse()?);
    }
    let (minutes, seconds) = text
        .strip_prefix('-')
        .unwrap_or(text)
        .split_once(':')
        .ok_or("enter minutes:seconds")?;
    let seconds = seconds.parse::<f64>()?;
    if !(0.0..60.).contains(&seconds) {
        return Err("seconds must be below 60".into());
    }
    let samples = ((minutes.parse::<u32>()? as f64 * 60. + seconds) * rate as f64).round();
    Ok(if text.starts_with('-') {
        -(samples as i64)
    } else {
        samples as i64
    })
}

impl MasterMeter {
    pub fn bind(&mut self, link: &mut Link, rate: u32) {
        if !self.open {
            self.worker = None;
            if let Err(e) = link.close() {
                self.message = e.to_string();
            }
            return;
        }
        if self.rate != rate {
            self.offset = 0;
            self.rate = rate;
            self.input = self.time(0, 1);
            self.history = Default::default();
        }
        if let Err(e) = link.watch(rate, self.threshold, &mut self.worker) {
            self.message = e.to_string();
        }
    }

    fn disconnected_status(&self) -> &'static str {
        if self
            .history
            .iter()
            .any(|h| !h.events.is_empty() || h.peak != [0.; 2] || h.lights.contains(&true))
        {
            "Output closed · showing history"
        } else {
            "Waiting for the master output"
        }
    }

    fn read(&mut self, meter: &mut Meter) {
        self.factor = meter.factor();
        for (to, trace) in self
            .history
            .iter_mut()
            .zip([&mut meter.sample, &mut meter.reconstructed])
        {
            for (clear, light) in to.clear.iter_mut().zip(&mut trace.lights) {
                if std::mem::take(clear) {
                    *light = false;
                }
            }
            to.live = trace.take_live();
            to.peak = trace.peak;
            to.lights = trace.lights;
            to.events.clear();
            to.events.extend_from_slice(trace.events());
        }
    }

    fn time(&self, ticks: u64, scale: u64) -> String {
        let steps = i128::from(self.offset) * i128::from(scale) + i128::from(ticks);
        let sign = if steps < 0 { "-" } else { "" };
        let abs = steps.unsigned_abs();
        if !self.clock {
            let whole = abs / u128::from(scale);
            let part = (abs % u128::from(scale)) * 1000 / u128::from(scale);
            return if part == 0 {
                format!("{sign}{whole}")
            } else {
                format!("{sign}{whole}.{part:03}")
            };
        }
        let hz = u128::from(self.rate.max(1)) * u128::from(scale);
        let us = (abs * 1_000_000 + hz / 2) / hz;
        format!(
            "{sign}{}:{:02}.{:06}",
            us / 60_000_000,
            (us / 1_000_000) % 60,
            us % 1_000_000
        )
    }

    fn cells(&self, event: Event, tab: usize) -> [String; 5] {
        let scale = if tab == 0 { 1 } else { self.factor.max(1) };
        [
            if event.side == 0 {
                "L".into()
            } else {
                "R".into()
            },
            self.time(event.start, scale),
            self.time(event.end, scale),
            db(event.min),
            db(event.max),
        ]
    }

    fn export(&self) -> String {
        let unit = if self.clock { "min:sec" } else { "samples" };
        let mut text = format!(
            "Meter\tChannel\tStart ({unit})\tEnd ({unit}, exclusive)\tMinimum dBFS\tMaximum dBFS\n"
        );
        for (tab, name) in ["Sample", "Oversampled"].into_iter().enumerate() {
            for &event in &self.history[tab].events {
                let _ = writeln!(text, "{name}\t{}", self.cells(event, tab).join("\t"));
            }
        }
        text
    }

    fn browser(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (i, title) in ["Sample", "Oversampled"].into_iter().enumerate() {
                let n = self.history[i].events.len();
                ui.selectable_value(&mut self.tab, i, format!("{title} · {n} events"));
            }
            if self.history[self.tab].events.len() >= LIMIT {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "2,000-event limit · meters continue",
                );
            }
            if ui.button("Copy both logs").clicked() {
                ui.ctx().copy_text(self.export());
            }
        });
        let widths = [60., 130., 130., 110., 110.];
        ui.horizontal(|ui| {
            for (i, label) in ["Side", "Start", "End (excl.)", "Min dBFS", "Max dBFS"]
                .into_iter()
                .enumerate()
            {
                if ui
                    .add_sized([widths[i], 20.], egui::Button::new(label))
                    .clicked()
                {
                    self.descending = self.sort == i && !self.descending;
                    self.sort = i;
                }
            }
        });
        let rows = &mut self.history[self.tab].events;
        rows.sort_by(|a, b| {
            let order = match self.sort {
                0 => a.side.cmp(&b.side),
                2 => a.end.cmp(&b.end),
                3 => a.min.total_cmp(&b.min),
                4 => a.max.total_cmp(&b.max),
                _ => a.start.cmp(&b.start),
            };
            if self.descending {
                order.reverse()
            } else {
                order
            }
        });
        let n = rows.len();
        egui::ScrollArea::vertical()
            .id_salt(self.tab)
            .show_rows(ui, 18., n, |ui, range| {
                for i in range {
                    ui.horizontal(|ui| {
                        for (w, value) in widths
                            .into_iter()
                            .zip(self.cells(self.history[self.tab].events[i], self.tab))
                        {
                            ui.add_sized([w, 18.], egui::Label::new(value).truncate());
                        }
                    });
                }
            });
    }

    fn face(&mut self, ui: &mut egui::Ui) {
        let mut clear = false;
        ui.horizontal(|ui| {
            ui.label("Clip");
            ui.add(
                egui::DragValue::new(&mut self.setting)
                    .speed(0.1)
                    .range(-120.0..=0.)
                    .suffix(" dBFS"),
            );
            if ui
                .add_enabled(
                    self.setting != self.threshold,
                    egui::Button::new("Apply and clear"),
                )
                .clicked()
            {
                self.threshold = self.setting;
                clear = true;
            }
            clear |= ui.button("Clear").clicked();
            ui.label(format!("{} Hz · {}×", self.rate, self.factor));
        });
        if clear {
            self.worker = None;
            self.history = Default::default();
            self.message.clear();
        }
        ui.horizontal(|ui| {
            let old = self.clock;
            ui.radio_value(&mut self.clock, false, "Samples");
            ui.radio_value(&mut self.clock, true, "Min:sec");
            if old != self.clock {
                self.input = self.time(0, 1);
            }
            ui.label("Offset");
            let edit = ui.add(egui::TextEdit::singleline(&mut self.input).desired_width(128.));
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                match parse(&self.input, self.clock, self.rate) {
                    Ok(n) => {
                        self.offset = n;
                        self.message.clear();
                    }
                    Err(e) => self.message = e.to_string(),
                }
                self.input = self.time(0, 1);
            }
            ui.small("Enter to apply");
        });
        if !self.message.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.message);
        }
        if let Some(worker) = &self.worker {
            let n = worker.missed();
            if n > 0 {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("Incomplete analysis · {n} frames skipped"),
                );
            }
            if worker.finished() {
                ui.label("Output closed · showing history");
            }
        } else {
            ui.label(self.disconnected_status());
        }
        ui.separator();
        for (title, history) in ["Sample", "Oversampled"].into_iter().zip(&mut self.history) {
            ui.label(title);
            for (i, channel) in ["L", "R"].into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(channel);
                    let x = history.live[i];
                    ui.add(
                        egui::ProgressBar::new(((20. * x.log10() + 60.) / 66.).clamp(0., 1.))
                            .desired_width(290.)
                            .text(format!("{} dBFS", db(x))),
                    );
                    if ui
                        .add(egui::Button::new("Clip").selected(history.lights[i]))
                        .on_hover_text("Clear this indicator")
                        .clicked()
                    {
                        history.clear[i] = true;
                    }
                    ui.label(format!("Peak {} dBFS", db(history.peak[i])));
                });
            }
        }
        ui.separator();
        self.browser(ui);
    }
}

impl Studio {
    pub(super) fn master_meter_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        let panel = &mut self.master_meter;
        if !panel.open {
            return None;
        }
        if let Some(view) = panel.worker.as_ref().map(|w| w.display.clone())
            && let Ok(mut meter) = view.try_lock()
        {
            assert_eq!(panel.disconnected_status(), "Waiting for the master output");
            panel.read(&mut meter);
            assert_eq!(
                panel.disconnected_status(),
                "Output closed · showing history"
            );
        }
        ctx.request_repaint_after(Duration::from_millis(40));
        let shell = window::Shell {
            id: egui::Id::new("Master Meter"),
            title: "Master Meter",
            size: vec2(640., 490.),
            least: vec2(610., 350.),
        };
        let (open, action) = window::show(ctx, &shell, |ui| panel.face(ui));
        panel.open = open;
        action
    }
}

#[test]
fn sample_and_reconstructed_events_use_the_same_offset() -> Result<()> {
    let mut meter = Meter::new(48000, 0.)?;
    meter.push(&[[0., 1.2], [0., -1.5], [0., 0.]]);
    meter.gap(0);
    let mut panel = MasterMeter {
        rate: 48000,
        offset: 48000,
        ..Default::default()
    };
    panel.read(&mut meter);
    assert!(panel.export().contains("Sample\tR\t48000\t48002\t"));
    assert!(panel.export().contains("Oversampled\tR\t48000\t"));
    assert_eq!(panel.time(1, 8), "48000.125");
    panel.clock = true;
    panel.offset = parse("1:03.901", true, 48000)?;
    assert_eq!(panel.time(0, 1), "1:03.901000");
    assert!(parse("1:60", true, 48000).is_err());
    panel.offset = parse("-120", false, 48000)?;
    assert_eq!(panel.time(0, 1), "-0:00.002500");
    let ctx = egui::Context::default();
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| panel.face(ui));
    });
    Ok(())
}
