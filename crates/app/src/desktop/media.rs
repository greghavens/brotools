//! Collection works on a document snapshot without holding a UI or audio lock.
use super::*;
pub(super) type Job = thread::JoinHandle<std::result::Result<PathBuf, String>>;

impl Studio {
    fn collect(&mut self, from_disk: bool, relink: bool) -> Result<()> {
        let (mut doc, path) = if from_disk {
            let Some(path) = FileDialog::new()
                .add_filter("Native session", &["brotools", "json"])
                .pick_file()
            else {
                return Ok(());
            };
            (Session::load(&path)?, path)
        } else {
            (
                self.doc.clone().ok_or("open a project first")?,
                self.path.clone(),
            )
        };
        let search = if relink {
            let Some(dir) = FileDialog::new()
                .set_title("Folder containing original WAV copies")
                .pick_folder()
            else {
                return Ok(());
            };
            Some(dir)
        } else {
            None
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let Some(dest) = FileDialog::new()
            .set_title("Choose a new project folder name")
            .set_file_name(format!("{name} - Collected"))
            .save_file()
        else {
            return Ok(());
        };
        let pool = (!from_disk).then(|| self.pool.clone());
        let capture = (!from_disk).then(|| self.hosts.capture(&doc));
        let job = thread::Builder::new()
            .name("media-collection".into())
            .spawn(move || {
                // What is on the disk stays as it was written.
                if let Some(capture) = capture {
                    capture.note(&mut doc, "Collected");
                }
                doc.collect_with_pool(&path, &dest, search.as_deref(), pool.as_ref())
                    .map_err(|e| e.to_string())
            })?;
        self.collection = Some(job);
        self.status = "Collecting media · edits made after starting remain in this window".into();
        Ok(())
    }

    fn deliver(&mut self, stems: bool, selection: bool) -> Result<()> {
        let mut doc = self.doc.clone().ok_or("open a project first")?;
        let capture = self.hosts.capture(&doc);
        let project = self.path.clone();
        let mut pool = self.pool.clone();
        let range = if selection {
            Some(
                self.cycle
                    .active()
                    .ok_or("enable the playback loop first")?,
            )
        } else {
            None
        };
        let dialog = FileDialog::new();
        let dialog = if stems {
            dialog
                .set_title("Choose a new stem folder")
                .set_file_name("Stems")
        } else {
            dialog
                .set_title("Export loop range")
                .add_filter("WAV", &["wav"])
                .set_file_name("Selection.wav")
        };
        let Some(mut dest) = dialog.save_file() else {
            return Ok(());
        };
        self.collection = Some(thread::Builder::new().name("offline-render".into()).spawn(
            move || {
                capture.insist(&mut doc, None).map_err(|e| e.to_string())?;
                if stems {
                    doc.print_stems(&project, &dest, range, &mut pool)
                        .map_err(|e| e.to_string())
                } else {
                    if dest.extension().is_none() {
                        dest.set_extension("wav");
                    }
                    let range = range.ok_or("missing selection")?;
                    doc.bounce_file(&project, &mut pool, &dest, Some(range))
                        .map_err(|e| e.to_string())?;
                    Ok(dest)
                }
            },
        )?);
        self.status = "Rendering project snapshot · later edits excluded".into();
        Ok(())
    }

    pub(super) fn left_out_window(&mut self, ctx: &egui::Context) {
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("left out".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(420., 720.));
            ui.heading("Not everything came across");
            ui.label("The original session is unchanged. These edits differ here.");
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.45)
                .show_rows(ui, 18., self.left_out.len(), |ui, rows| {
                    for line in &self.left_out[rows] {
                        ui.add(egui::Label::new(line).truncate());
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                close |= ui.button("Close").clicked();
                if ui.button("Copy list").clicked() {
                    ctx.copy_text(self.left_out.join("\n"));
                }
            });
        });
        if close {
            self.left_out_open = false;
        }
    }

    pub(super) fn media_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Media", |ui| {
            if ui
                .add_enabled(
                    !self.left_out.is_empty(),
                    egui::Button::new("What was left out…"),
                )
                .clicked()
            {
                ui.close();
                self.left_out_open = true;
            }
            if ui.button("Recover autosave…").clicked() {
                ui.close();
                if let Err(e) = self.recover() {
                    self.status = e.to_string();
                }
            }
            if ui
                .add_enabled(self.scan.is_none(), egui::Button::new("Inspect WAV / BWF…"))
                .on_disabled_hover_text("Waiting for the previous scan to finish")
                .clicked()
            {
                ui.close();
                if let Some(files) = FileDialog::new()
                    .add_filter("WAV audio", &["wav", "bwf"])
                    .pick_files()
                {
                    match preflight::Scan::start(files) {
                        Ok(scan) => self.scan = Some(scan),
                        Err(error) => self.status = format!("Cannot start inspection · {error}"),
                    }
                }
            }
            ui.menu_button("Record loop passes…", |ui| {
                let range = self.cycle.active();
                let key = ui.id().with("record-passes");
                let mut count = ui.data(|d| d.get_temp::<u32>(key)).unwrap_or(3);
                ui.horizontal(|ui| {
                    ui.label("Passes");
                    ui.add(egui::DragValue::new(&mut count).range(1..=128));
                });
                ui.data_mut(|d| d.insert_temp(key, count));
                ui.label("Input only · playback stops · pass 1 audible");
                if let Some(span) = range {
                    let frames = span.end - span.start;
                    ui.label(format!(
                        "{} samples per pass · start {}",
                        frames, span.start
                    ));
                    if ui.button("Choose new WAV and record").clicked() {
                        ui.close();
                        if let Err(error) = self.begin_take(Some(record::Passes { frames, count }))
                        {
                            self.status = format!("Error · {error}");
                        }
                    }
                } else {
                    ui.label("Enable Loop to define the take length.");
                }
            });
            let available = self.doc.is_some();
            if ui
                .add_enabled(available, egui::Button::new("Save recovery copy…"))
                .on_hover_text("Preserve edits without copying or checking media")
                .clicked()
            {
                ui.close();
                self.action(Action::RecoveryCopy);
            }
            ui.separator();
            for (caption, disk, relink) in [
                ("Collect current project…", false, false),
                ("Relink and collect current project…", false, true),
                ("Relink an offline session…", true, true),
            ] {
                if ui
                    .add_enabled(
                        self.collection.is_none() && (disk || available),
                        egui::Button::new(caption),
                    )
                    .clicked()
                {
                    ui.close();
                    if let Err(e) = self.collect(disk, relink) {
                        self.status = e.to_string();
                    }
                }
            }
            ui.label("Relink matches exact file contents in one folder.");
            ui.label("Offline legacy projects bind reachable audio as found.");
            ui.separator();
            for (caption, stems, selection) in [
                ("Print master stems…", true, false),
                ("Print stems in loop…", true, true),
                ("Bounce WAV in loop…", false, true),
            ] {
                if ui
                    .add_enabled(
                        available
                            && self.collection.is_none()
                            && (!selection || self.cycle.enabled),
                        egui::Button::new(caption),
                    )
                    .clicked()
                {
                    ui.close();
                    if let Err(e) = self.deliver(stems, selection) {
                        self.status = e.to_string();
                    }
                }
            }
            ui.label("Enable Loop to export a sample range.");
        });
    }

    pub(super) fn poll_collection(&mut self, ctx: &egui::Context) {
        if let Some(job) = self.collection.take() {
            if job.is_finished() {
                self.status = match job.join() {
                    Ok(Ok(path)) => format!("Exported · {}", path.display()),
                    Ok(Err(e)) => format!("Export failed · {e}"),
                    Err(_) => "Export worker failed".into(),
                };
            } else {
                self.collection = Some(job);
                ctx.request_repaint_after(Duration::from_millis(100));
                if ctx.input(|i| i.viewport().close_requested()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.status = "Export still writing · close when it completes".into();
                }
            }
        }
    }
}
