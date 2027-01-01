use super::*;

use brotools_engine::WavBatch;

/// Bound concurrent scans to one per window, even when a remote volume is slow.
/// A dismissed read may finish in the background, but cannot trigger import.
pub(super) struct Scan {
    pub(super) dismissed: bool,
    task: thread::JoinHandle<WavBatch>,
}

impl Scan {
    pub(super) fn start(files: Vec<PathBuf>) -> std::io::Result<Self> {
        let task = thread::Builder::new()
            .name("wav-inspection".into())
            .spawn(move || WavBatch::inspect(&files))?;
        Ok(Self {
            dismissed: false,
            task,
        })
    }
}

impl Studio {
    pub(super) fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(scan) = &self.scan else { return };
        if !scan.task.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(60));
            return;
        }
        if let Some(scan) = self.scan.take() {
            match scan.task.join() {
                Ok(batch) if !scan.dismissed => self.preflight = Some(batch),
                Ok(_) => {}
                Err(_) => self.status = "WAV inspection failed".into(),
            }
        }
    }

    pub(super) fn scan_window(&mut self, ctx: &egui::Context) {
        egui::Modal::new("reading wav headers".into()).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading WAV headers…");
            });
            if (ui.button("Dismiss and ignore results").clicked()
                || ctx.input(|i| i.key_pressed(egui::Key::Escape)))
                && let Some(scan) = &mut self.scan
            {
                scan.dismissed = true;
            }
        });
    }

    pub(super) fn preflight_window(&mut self, ctx: &egui::Context) {
        let Some(batch) = &self.preflight else { return };
        let rate = self.doc.as_ref().map(|d| d.sample_rate);
        let mut placement = None;
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("media preflight".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(420., 980.));
            ui.heading("Inspect WAV / BWF");
            let errors = batch.files.iter().filter(|f| f.audio_error.is_some()).count();
            let timed = batch.files.iter().filter(|f| f.spot_frame.is_some()).count();
            ui.label(format!("Files   {}     ·     Header issues   {errors}     ·     Usable timestamps   {timed}", batch.files.len()));
            if let Some(hz) = rate && batch.rates.iter().any(|r| *r != hz) {
                ui.label(format!("Files at another rate are converted to {hz} Hz as they are imported."));
            } else if batch.rates.len() > 1 {
                ui.colored_label(C::LIGHT_RED, "Mixed rates. Open or create a session first, and they are converted to its rate.");
            }
            egui::ScrollArea::both().max_height(ctx.content_rect().height() * 0.45).show(ui, |ui| {
                egui::Grid::new("wav headers").striped(true).show(ui, |ui| {
                    for title in ["File", "Format", "Frames", "BWF start (samples)"] {
                        ui.strong(title);
                    }
                    ui.end_row();
                    for file in &batch.files {
                        ui.label(file.path.file_name().unwrap_or_default().to_string_lossy()).on_hover_text(file.path.display().to_string());
                        if let Some(e) = &file.audio_error {
                            ui.colored_label(C::LIGHT_RED, e);
                        } else if let (Some(rate), Some(ch), Some(bits), Some(codec)) = (file.rate, file.channels, file.bits, file.encoding) {
                            ui.label(format!("{rate} Hz · {ch} ch · {bits} {codec}"));
                        }
                        ui.monospace(file.frames.map_or_else(|| "—".into(), |n| n.to_string()));
                        if let Some(e) = &file.spot_error {
                            ui.colored_label(PALETTE[3], e);
                        } else {
                            ui.monospace(file.spot_frame.map_or_else(|| "—".into(), |n| n.to_string()));
                        }
                        ui.end_row();
                    }
                });
            });
            ui.separator();
            ui.label("Headers only. Import checks audio and creates one track per file. Frame zero ignores all timestamps.");
            ui.horizontal(|ui| {
                for (spot, title) in [(true,"Spot all by BWF"),(false,"Import all at frame zero")] {
                    if ui.add_enabled(batch.compatible(rate,spot),egui::Button::new(title)).clicked() {
                        placement = Some(spot);
                    }
                }
                close |= ui.button("Cancel").clicked();
            });
        });
        if close {
            self.preflight = None;
        } else if let Some(spot) = placement {
            let files = batch.files.iter().map(|f| f.path.clone()).collect();
            self.preflight = None;
            self.offer_files(files, spot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismissed_inspection_never_publishes_or_changes_the_project() -> Result<()> {
        let ctx = egui::Context::default();
        let folder = tempfile::tempdir()?;
        for dismissed in [true, false] {
            let mut scan = Scan::start(vec![folder.path().join("offline.wav")])?;
            scan.dismissed = dismissed;
            let mut studio = Studio {
                scan: Some(scan),
                ..Default::default()
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            while studio.scan.is_some() {
                assert!(Instant::now() < deadline);
                studio.poll_scan(&ctx);
                thread::yield_now();
            }
            assert!(studio.doc.is_none());
            assert_eq!(studio.preflight.is_none(), dismissed);
            if let Some(batch) = studio.preflight {
                assert!(batch.files[0].audio_error.is_some());
            }
        }
        Ok(())
    }
}
