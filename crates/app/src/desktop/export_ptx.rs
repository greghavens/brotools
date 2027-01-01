//! File > Export > Pro Tools Session. The new session is written into a hidden folder
//! first, and gets its name once the user has seen what it will not have.
use super::*;
use brotools_session_import::{Export, export_pro_tools};

type Compacted = std::result::Result<(Session, Vec<brotools_engine::NewFile>), String>;
pub(super) enum Exporting {
    Compact(
        clip_list::Revision,
        thread::JoinHandle<Compacted>,
        &'static str,
    ),
    Writing(thread::JoinHandle<std::result::Result<Export, String>>),
    Asking(Export),
    Clips(thread::JoinHandle<std::result::Result<String, String>>),
}
impl Studio {
    pub(super) fn compact_rows(
        &mut self,
        rows: std::collections::BTreeSet<brotools_engine::Row>,
    ) -> Result<()> {
        if self.exporting.is_some() || self.recording.is_some() || self.tape.live.is_some() {
            return Err("finish the current job first".into());
        }
        if rows.is_empty() {
            return Err("select clips to compact".into());
        }
        self.audio_files()?;
        self.commit_pending_mix();
        let mut doc = self.doc.clone().ok_or("open a session")?;
        let project = self.path.clone();
        let reserved = self.history.reserved(&project, &doc);
        let revision = self.revision();
        let task = thread::Builder::new()
            .name("compact clips".into())
            .spawn(move || {
                doc.compact_listed(&project, &rows, &reserved)
                    .map(|files| (doc, files))
                    .map_err(|e| e.to_string())
            })?;
        self.exporting = Some(Exporting::Compact(revision, task, "Compacted"));
        Ok(())
    }
    pub(super) fn rename_recordings(
        &mut self,
        named: std::collections::BTreeMap<brotools_engine::Row, String>,
    ) -> Result<()> {
        if self.exporting.is_some() || self.recording.is_some() || self.tape.live.is_some() {
            return Err("finish the current job first".into());
        }
        self.audio_files()?;
        self.commit_pending_mix();
        let mut doc = self.doc.clone().ok_or("open a session")?;
        let project = self.path.clone();
        let reserved = self.history.reserved(&project, &doc);
        let revision = self.revision();
        let task = thread::Builder::new()
            .name("name recordings".into())
            .spawn(move || {
                doc.name_recordings(&project, &named, &reserved)
                    .map(|files| (doc, files))
                    .map_err(|e| e.to_string())
            })?;
        self.exporting = Some(Exporting::Compact(revision, task, "Renamed"));
        Ok(())
    }
    pub(super) fn ask_export(&mut self) {
        if self.exporting.is_some() || self.doc.is_none() {
            return;
        }
        if self.tape.live.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        let name = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let dialog = FileDialog::new()
            .set_title("Choose a name for the new session folder")
            .set_directory(self.path.parent().unwrap_or(Path::new(".")))
            .set_file_name(format!("{name} - Pro Tools"));
        if let Some(to) = dialog.save_file()
            && let Err(e) = self.export_to(to)
        {
            self.status = format!("Error · {e}");
        }
    }
    fn export_to(&mut self, to: PathBuf) -> Result<()> {
        self.commit_pending_mix();
        let doc = self.doc.clone().ok_or("open a session")?;
        let (project, pool) = (self.path.clone(), self.pool.clone());
        let job = move || export_pro_tools(&doc, (&project, &pool), &to).map_err(|e| e.to_string());
        let worker = thread::Builder::new().name("pro-tools-export".into());
        self.exporting = Some(Exporting::Writing(worker.spawn(job)?));
        Ok(())
    }
    pub(super) fn is_exporting(&self) -> bool {
        matches!(
            self.exporting,
            Some(Exporting::Writing(_) | Exporting::Clips(_) | Exporting::Compact(..))
        )
    }
    pub(super) fn export_window(&mut self, ctx: &egui::Context) {
        let fresh = self.is_exporting();
        let made = match self.exporting.take() {
            None => return,
            Some(Exporting::Compact(revision, job, operation)) => {
                if !job.is_finished() {
                    ctx.request_repaint_after(Duration::from_millis(50));
                    egui::Modal::new("compact clips".into()).show(ctx, |ui| {
                        ui.heading("Making audio copies…");
                    });
                    self.exporting = Some(Exporting::Compact(revision, job, operation));
                    return;
                }
                let apply = |s: &mut Studio| -> Result<String> {
                    let (next, files) = job.join().map_err(|_| "audio copy worker stopped")??;
                    let done = || -> Result<()> {
                        if revision != s.revision()
                            || s.recording.is_some()
                            || s.tape.live.is_some()
                        {
                            return Err("the session changed during copying".into());
                        }
                        let before = s.doc.clone().ok_or("open a session")?;
                        s.refresh(next, s.path.clone(), s.pool.clone())?;
                        s.history.record(before);
                        Ok(())
                    };
                    done().map_err(|e| brotools_engine::discard(&files, e))?;
                    Ok(format!(
                        "{operation} to {} new files · originals kept",
                        files.len()
                    ))
                };
                self.status = apply(self).unwrap_or_else(|e| format!("Error · {e}"));
                return;
            }
            Some(Exporting::Clips(job)) => {
                if job.is_finished() {
                    self.status = match job.join() {
                        Ok(Ok(message)) => message,
                        Ok(Err(error)) => format!("Error · {error}"),
                        Err(_) => "Error · clip export stopped".into(),
                    };
                } else {
                    ctx.request_repaint_after(Duration::from_millis(50));
                    egui::Modal::new("export clips".into()).show(ctx, |ui| {
                        ui.heading("Exporting clips…");
                    });
                    self.exporting = Some(Exporting::Clips(job));
                }
                return;
            }
            Some(Exporting::Writing(job)) if !job.is_finished() => {
                ctx.request_repaint_after(Duration::from_millis(50));
                egui::Modal::new("export".into()).show(ctx, |ui| {
                    ui.heading("Export Pro Tools Session");
                    ui.label("Copying the audio files and writing the session");
                });
                self.exporting = Some(Exporting::Writing(job));
                return;
            }
            Some(Exporting::Writing(job)) => {
                match job
                    .join()
                    .unwrap_or_else(|_| Err("the worker failed".into()))
                {
                    Ok(made) => made,
                    Err(e) => {
                        self.status = format!("Error · {e}");
                        return;
                    }
                }
            }
            Some(Exporting::Asking(made)) => made,
        };
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut save = false;
        egui::Modal::new("export".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(420., 720.));
            ui.heading("Export Pro Tools Session");
            ui.label("Such a file has not been opened in Pro Tools itself yet. Keep this session.");
            if made.missing.is_empty() {
                ui.label("Everything in this session goes along.");
            } else {
                ui.label("These will be missing or different. Nothing is exported yet.");
            }
            // Its rows end where it does.
            ui.visuals_mut().clip_rect_margin = 0.;
            ui.add_space(4.);
            let mut list = egui::ScrollArea::vertical().auto_shrink([false, true]);
            list = list.max_height(ctx.content_rect().height() * 0.45);
            if fresh {
                // Not where an earlier one was left.
                list = list.vertical_scroll_offset(0.);
            }
            list.show(ui, |ui| {
                for (n, (name, lines)) in made.missing.iter().enumerate() {
                    ui.strong(name);
                    ui.indent(n, |ui| lines.iter().for_each(|line| _ = ui.label(line)));
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                save = ui.button("Export").clicked();
                cancel |= ui.button("Cancel").clicked();
            });
        });
        if save {
            self.status = match made.finish() {
                Ok(path) => format!("Exported · {}", path.display()),
                Err(e) => format!("Error · {e}"),
            };
        } else if cancel {
            self.status = "Nothing was exported".into();
        } else {
            self.exporting = Some(Exporting::Asking(made));
        }
    }
}
