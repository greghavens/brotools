//! File > Export > Pro Tools Session. The new session is written into a hidden folder
//! first, and gets its name once the user has seen what it will not have.
use super::*;
use brotools_session_import::{Export, export_pro_tools};

pub(super) enum Exporting {
    Writing(thread::JoinHandle<std::result::Result<Export, String>>),
    Asking(Export),
    Clips(thread::JoinHandle<std::result::Result<String, String>>),
}
impl Studio {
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
            Some(Exporting::Writing(_) | Exporting::Clips(_))
        )
    }
    pub(super) fn export_window(&mut self, ctx: &egui::Context) {
        let fresh = self.is_exporting();
        let made = match self.exporting.take() {
            None => return,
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
