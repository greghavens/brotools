//! Collection works on a document snapshot without holding a UI or audio lock.
use super::*;
use brotools_engine::MixSource;
pub(super) type Job = thread::JoinHandle<std::result::Result<PathBuf, String>>;

type Scan = thread::JoinHandle<std::result::Result<Vec<brotools_engine::MediaCandidates>, String>>;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Match {
    #[default]
    Exact,
    Name,
    Both,
}
impl Match {
    fn accepts(self, name: bool, exact: bool) -> bool {
        match self {
            Self::Name => name,
            Self::Exact => exact,
            Self::Both => name && exact,
        }
    }
}
#[derive(Default)]
pub(super) struct Candidates {
    scan: Option<Scan>,
    rows: Vec<brotools_engine::MediaCandidates>,
    filter: Match,
    error: String,
}
impl Studio {
    fn find_candidates(&mut self) -> Result<()> {
        let Some(path) = FileDialog::new()
            .set_title("Choose a native session")
            .add_filter("Native session", &["brotools", "json"])
            .pick_file()
        else {
            return Ok(());
        };
        let Some(folder) = FileDialog::new()
            .set_title("Search this folder for audio copies")
            .pick_folder()
        else {
            return Ok(());
        };
        let scan = thread::Builder::new()
            .name("media candidates".into())
            .spawn(move || {
                Session::load(&path)
                    .and_then(|doc| doc.media_candidates(&path, &folder))
                    .map_err(|e| e.to_string())
            })?;
        self.candidates = Some(Candidates {
            scan: Some(scan),
            ..Default::default()
        });
        Ok(())
    }
    pub(super) fn candidates_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.candidates.take() else {
            return;
        };
        if let Some(scan) = w.scan.take() {
            if scan.is_finished() {
                match scan.join() {
                    Ok(Ok(rows)) => w.rows = rows,
                    Ok(Err(error)) => w.error = error,
                    Err(_) => w.error = "Media search stopped".into(),
                }
            } else {
                w.scan = Some(scan);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("media candidates".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(260., 680.));
            ui.heading("Find Missing Media");
            ui.label("Preview only. Relink and collect requires an exact copy.");
            if w.scan.is_some() {
                ui.spinner();
            } else if !w.error.is_empty() {
                ui.label(&w.error);
            } else if w.rows.is_empty() {
                ui.label("No missing or changed audio references.");
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut w.filter, Match::Exact, "Exact contents");
                    ui.radio_value(&mut w.filter, Match::Name, "Same filename");
                    ui.radio_value(&mut w.filter, Match::Both, "Both");
                });
                egui::ScrollArea::vertical()
                    .max_height(ctx.content_rect().height() * 0.55)
                    .show(ui, |ui| {
                        for row in &w.rows {
                            ui.strong(row.source.display().to_string());
                            let mut shown = false;
                            for path in &row.exact {
                                if w.filter.accepts(row.by_name.as_ref() == Some(path), true) {
                                    ui.label(format!("Exact · {}", path.display()));
                                    shown = true;
                                }
                            }
                            if w.filter.accepts(true, false)
                                && let Some(path) = &row.by_name
                                && !row.exact.contains(path)
                            {
                                ui.label(format!("Name only · {}", path.display()));
                                shown = true;
                            }
                            if !row.identified {
                                ui.weak("No stored identity. Restore the original first.");
                            } else if !shown {
                                ui.weak("No matching candidate");
                            }
                            ui.separator();
                        }
                    });
            }
            close |= ui.button("Done").clicked();
        });
        if !close {
            self.candidates = Some(w);
        }
    }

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

    fn deliver(&mut self, source: Option<MixSource>, selection: bool) -> Result<()> {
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
        let dialog = if source.is_some() {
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
                if let Some(source) = source {
                    doc.print_path_stems(&project, &dest, source, range, &mut pool)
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
            if ui
                .add_enabled(
                    self.collection.is_none(),
                    egui::Button::new("Find Missing Media…"),
                )
                .clicked()
            {
                ui.close();
                if let Err(e) = self.find_candidates() {
                    self.status = e.to_string();
                }
            }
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
                    if let Err(e) = self.deliver(stems.then_some(MixSource::Master), selection) {
                        self.status = e.to_string();
                    }
                }
            }
            if let Some(doc) = &self.doc {
                let paths = doc.mix_sources();
                if paths.len() > 1 {
                    ui.add_enabled_ui(available && self.collection.is_none(), |ui| {
                        ui.menu_button("Print path stems", |ui| {
                            for (source, name) in paths.into_iter().skip(1) {
                                let kind = if matches!(source, MixSource::Bus(_)) {
                                    "Bus"
                                } else {
                                    "Output"
                                };
                                ui.menu_button(format!("{kind} · {name}"), |ui| {
                                    for (title, selection) in
                                        [("Full session…", false), ("Loop range…", true)]
                                    {
                                        if ui
                                            .add_enabled(
                                                !selection || self.cycle.enabled,
                                                egui::Button::new(title),
                                            )
                                            .clicked()
                                        {
                                            ui.close();
                                            if let Err(e) =
                                                self.deliver(Some(source.clone()), selection)
                                            {
                                                self.status = e.to_string();
                                            }
                                        }
                                    }
                                });
                            }
                        });
                    });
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

#[cfg(test)]
mod candidate_tests {
    use super::*;
    #[test]
    fn name_matches_do_not_authorize_relinking() -> Result<()> {
        for (name, exact) in [(true, false), (false, true), (true, true), (false, false)] {
            assert_eq!(Match::Exact.accepts(name, exact), exact);
            assert_eq!(Match::Name.accepts(name, exact), name);
            assert_eq!(Match::Both.accepts(name, exact), name && exact);
        }
        let mut w = super::super::tools::tests::Window::new()?;
        let mut doc = w.studio.doc.take().unwrap();
        doc.tracks.truncate(1);
        doc.tracks[0].clips.truncate(1);
        let dir = tempfile::tempdir()?;
        let project = dir.path().join("Missing.brotools");
        let folder = dir.path().join("copies");
        std::fs::create_dir(&folder)?;
        let original = folder.join("Take.wav");
        std::fs::write(&original, b"unrelated")?;
        let clip = &mut doc.tracks[0].clips[0];
        clip.media = "Take.wav".into();
        clip.sha256 = Some(brotools_engine::sha256(b"wanted"));
        let before = doc.clone();
        let reports = doc.media_candidates(&project, &folder)?;
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].by_name.as_ref(), Some(&original));
        assert!(reports[0].exact.is_empty());
        let destination = dir.path().join("Collected");
        assert!(
            doc.collect_with_pool(&project, &destination, Some(&folder), None)
                .is_err()
        );
        assert!(!destination.exists());
        for name in ["new.wav", "also.BWF"] {
            std::fs::write(folder.join(name), b"wanted")?;
        }
        let reports = doc.media_candidates(&project, &folder)?;
        assert_eq!(
            reports[0].exact,
            [folder.join("also.BWF"), folder.join("new.wav")]
        );
        assert_eq!(doc, before);
        doc.tracks[0].clips[0].sha256 = None;
        let reports = doc.media_candidates(&project, &folder)?;
        assert!(!reports[0].identified && reports[0].exact.is_empty());
        assert_eq!(std::fs::read(original)?, b"unrelated");
        Ok(())
    }
}
