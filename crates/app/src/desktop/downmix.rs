//! Offline downmix is independent of the open session and its transport.
use super::{FileDialog, egui};
use brotools_engine::{
    Result, Watch,
    plugins::downmix::{LAYOUTS, Peaks, Plan},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

struct Job {
    watch: Arc<Watch>,
    task: thread::JoinHandle<std::result::Result<Peaks, String>>,
    path: PathBuf,
}

pub(super) struct Window {
    layout: usize,
    split: bool,
    plan: Plan,
    job: Option<Job>,
    peaks: Option<Peaks>,
    message: String,
}

impl Default for Window {
    fn default() -> Self {
        Self::new(0, false)
    }
}

fn pick(ui: &mut egui::Ui, name: &str, path: &mut PathBuf) -> bool {
    let label: std::borrow::Cow<'_, str> = path
        .file_name()
        .map_or_else(|| "Choose WAV…".into(), |n| n.to_string_lossy());
    if ui
        .add_sized([145., 20.], egui::Button::new(label.as_ref()).truncate())
        .on_hover_text(path.display().to_string())
        .clicked()
        && let Some(selected) = FileDialog::new()
            .set_title(format!("Choose {name}"))
            .add_filter("WAV", &["wav"])
            .pick_file()
    {
        *path = selected;
        true
    } else {
        false
    }
}

fn meter(ui: &mut egui::Ui, sample: f32) {
    let db = 20. * sample.log10();
    let label = if sample > 0. {
        format!("{db:+.1} dBFS")
    } else {
        "−∞ dBFS".to_owned()
    };
    let mut bar = egui::ProgressBar::new(((db + 60.) / 60.).clamp(0., 1.))
        .desired_width(104.)
        .text(label);
    if sample > 1. {
        bar = bar.fill(ui.visuals().error_fg_color);
    }
    ui.add(bar);
}

impl Window {
    fn new(layout: usize, split: bool) -> Self {
        let (name, speakers) = LAYOUTS[layout];
        Self {
            layout,
            split,
            plan: Plan {
                layout: name.into(),
                files: vec![PathBuf::new(); if split { speakers.len() } else { 1 }],
                trims: Default::default(),
                output: -6.,
            },
            job: None,
            peaks: None,
            message: String::new(),
        }
    }

    fn start(&mut self, path: PathBuf) -> Result<()> {
        let output = path.clone();
        let plan = self.plan.clone();
        let watch = Arc::new(Watch::default());
        let progress = watch.clone();
        let task = thread::Builder::new()
            .name("downmix".into())
            .spawn(move || {
                plan.render(Path::new("."), &output, &progress)
                    .map_err(|e| e.to_string())
            })?;
        self.peaks = None;
        self.message.clear();
        self.job = Some(Job { task, watch, path });
        Ok(())
    }

    fn finish(&mut self) {
        if let Some(job) = self.job.take_if(|j| j.task.is_finished()) {
            match job.task.join() {
                Ok(Ok(peaks)) => {
                    self.message =
                        format!("Saved {} frames to {}", peaks.frames, job.path.display());
                    self.peaks = Some(peaks);
                }
                Ok(Err(e)) => self.message = e,
                Err(_) => self.message = "Down Mixer worker stopped unexpectedly".into(),
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        let (mut layout, mut split) = (self.layout, self.split);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("Down Mixer layout")
                .selected_text(LAYOUTS[layout].0)
                .show_ui(ui, |ui| {
                    for (i, (name, _)) in LAYOUTS.iter().enumerate() {
                        ui.selectable_value(&mut layout, i, *name);
                    }
                });
            ui.radio_value(&mut split, false, "Interleaved WAV");
            ui.radio_value(&mut split, true, "Separate mono files");
        });
        if (layout, split) != (self.layout, self.split) {
            *self = Self::new(layout, split);
        }
        let speakers = LAYOUTS[layout].1;
        let mut changed = false;
        if !split {
            ui.horizontal(|ui| {
                changed |= pick(ui, "interleaved audio", &mut self.plan.files[0]);
                ui.label(format!("File order · {}", speakers.join(" ")));
            });
            ui.small("WAV channel masks are ignored. Confirm the input order before printing.");
        } else {
            ui.small("Use aligned mono WAVs with matching sample rates and lengths.");
        }
        egui::ScrollArea::both().max_height(320.).show(ui, |ui| {
            egui::Grid::new("speaker trims")
                .striped(true)
                .show(ui, |ui| {
                    ui.label("Input");
                    if split {
                        ui.label("File");
                    }
                    for title in ["Level", "Mute", "Invert", "Input peak"] {
                        ui.label(title);
                    }
                    ui.end_row();
                    for (i, &speaker) in speakers.iter().enumerate() {
                        ui.label(speaker);
                        if split {
                            changed |= pick(ui, speaker, &mut self.plan.files[i]);
                        }
                        let t = self.plan.trims.entry(speaker.into()).or_default();
                        changed |= ui
                            .add(egui::Slider::new(&mut t.level, -45.0..=12.).suffix(" dB"))
                            .changed();
                        changed |= ui.checkbox(&mut t.mute, "").changed();
                        changed |= ui.checkbox(&mut t.invert, "").changed();
                        if let Some(peaks) = &self.peaks {
                            meter(ui, peaks.input[speaker]);
                        } else {
                            ui.label("—");
                        }
                        ui.end_row();
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label(if speakers.len() == 2 {
                "Mono output"
            } else {
                "Stereo output"
            });
            changed |= ui
                .add(egui::Slider::new(&mut self.plan.output, -45.0..=12.).suffix(" dB"))
                .changed();
            if let Some(peaks) = &self.peaks {
                let labels: &[&str] = if peaks.output.len() == 1 {
                    &["Mono"]
                } else {
                    &["L", "R"]
                };
                for (&label, &v) in labels.iter().zip(&peaks.output) {
                    ui.label(label);
                    meter(ui, v);
                }
            }
        });
        if changed {
            self.peaks = None;
            self.message.clear();
        }
        ui.small("Meters show the last print. Inputs are measured before level and mute.");
        if self
            .peaks
            .as_ref()
            .is_some_and(|p| p.output.iter().any(|&v| v > 1.))
        {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Output exceeds full scale. Lower the output level to add headroom.",
            );
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> bool {
        self.finish();
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut close = false;
        egui::Modal::new("downmix".into()).show(ctx, |ui| {
            ui.set_width(600.);
            ui.heading("Down Mixer");
            if let Some(job) = &self.job {
                ui.label(job.path.display().to_string());
                ui.add(egui::ProgressBar::new(job.watch.share()).show_percentage());
                if escape || ui.button("Cancel").clicked() {
                    job.watch.cancel();
                }
                ctx.request_repaint_after(Duration::from_millis(60));
                return;
            }
            self.controls(ui);
            if !self.message.is_empty() {
                ui.label(&self.message);
            }
            ui.horizontal(|ui| {
                close = escape || ui.button("Close").clicked();
                let ready = self.plan.files.iter().all(|p| !p.as_os_str().is_empty());
                if !close
                    && ui
                        .add_enabled(ready, egui::Button::new("Print WAV…"))
                        .clicked()
                    && let Some(mut dest) = FileDialog::new()
                        .set_title("Print to a new 32-bit float WAV")
                        .set_file_name("Downmix.wav")
                        .add_filter("WAV", &["wav"])
                        .save_file()
                {
                    if dest.extension().is_none() {
                        dest.set_extension("wav");
                    }
                    if let Err(e) = self.start(dest) {
                        self.message = e.to_string();
                    }
                }
            });
        });
        close
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.watch.cancel();
            let _ = job.task.join();
        }
    }
}

#[test]
fn printed_peaks_follow_speaker_assignments() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let mut panel = Window::new(1, true);
    let ctx = egui::Context::default();
    let _ = ctx.run(Default::default(), |ctx| {
        assert!(!panel.show(ctx));
    });
    let format = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    for (i, file) in panel.plan.files.iter_mut().enumerate() {
        *file = folder.path().join(format!("channel-{i}.wav"));
        let mut out = hound::WavWriter::create(&*file, format)?;
        out.write_sample(8192i16)?;
        out.finalize()?;
    }
    panel.plan.output = 0.;
    panel.plan.trims.get_mut("C").unwrap().invert = true;
    panel.plan.trims.get_mut("R").unwrap().mute = true;
    let wait = |panel: &mut Window| {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while panel.job.is_some() {
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(2));
            panel.finish();
        }
    };
    let input = panel.plan.files[0].clone();
    let original = std::fs::read(&input)?;
    panel.start(input.clone())?;
    wait(&mut panel);
    assert!(panel.message.contains("new output filename"));
    assert!(panel.peaks.is_none());
    assert_eq!(std::fs::read(input)?, original);
    let dest = folder.path().join("result.wav");
    panel.start(dest.clone())?;
    wait(&mut panel);
    let _ = ctx.run(Default::default(), |ctx| {
        assert!(!panel.show(ctx));
    });
    let peaks = panel.peaks.as_ref().expect(&panel.message);
    assert_eq!(peaks.output, [0., 0.25]);
    assert_eq!(peaks.input["R"], 0.25);
    let mut reader = hound::WavReader::open(dest)?;
    assert_eq!(
        reader.samples::<f32>().collect::<hound::Result<Vec<_>>>()?,
        [0., -0.25]
    );
    Ok(())
}
