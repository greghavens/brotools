//! Files at another sample rate than that of the session, and those that are packed as FLAC or
//! MP3: what Import Audio offers for them, and the work of converting, which the window only watches. The files themselves stay as
//! they are. What the session gets is a copy in its Audio Files folder.
use super::*;
use brotools_engine::{Converted, Packing, Quality, Watch, convert_tracks, discard, glance, told};

type Made = std::result::Result<(Vec<PathBuf>, Vec<Option<Converted>>), String>;
/// Files that were chosen with Import Audio, some of them at another rate.
struct Offer {
    /// With the rate of each, and whether it is converted. One that is at another rate and
    /// is not stays away.
    files: Vec<(PathBuf, u32, bool)>,
    spot: bool,
    quality: Quality,
}
struct Work {
    job: thread::JoinHandle<Made>,
    watch: Arc<Watch>,
    files: Vec<PathBuf>,
    spot: bool,
    from: clip_list::Revision,
}
#[derive(Default)]
pub(super) struct Rates {
    offer: Option<Offer>,
    work: Option<Work>,
}
impl Rates {
    pub fn asks(&self) -> bool {
        self.offer.is_some() || self.works()
    }
    pub fn works(&self) -> bool {
        self.work.is_some()
    }
}
/// What an empty list of files would give as well as one that cannot be read is told by the
/// import itself.
fn rate_of(file: &Path) -> Option<u32> {
    glance(file).ok().map(|f| f.0)
}
/// One that is packed becomes another file at any rate.
pub(super) fn is_packed(file: &Path) -> bool {
    matches!(Packing::of(file), Ok(Some(_)))
}
impl Studio {
    /// The Audio Files folder of the session, which has to be there.
    pub(super) fn audio_files(&self) -> Result<PathBuf> {
        let home = self.path.parent().filter(|p| p.is_absolute());
        Ok(home.ok_or("save the session first")?.join("Audio Files"))
    }
    /// Whether the session is at another rate than one of these, or cannot have it as it is.
    pub(super) fn other_rate(&self, files: &[PathBuf]) -> Option<u32> {
        let own = self.doc.as_ref()?.sample_rate;
        let other = |f: &PathBuf| rate_of(f).is_some_and(|hz| hz != own || is_packed(f));
        files.iter().any(other).then_some(own)
    }
    /// What was chosen in the file dialog.
    pub(super) fn offer_files(&mut self, files: Vec<PathBuf>, spot: bool) {
        let own = self.other_rate(&files);
        // Nobody has to choose how a file is unpacked.
        let asks = |own: u32| files.iter().any(|f| rate_of(f).is_some_and(|hz| hz != own));
        let Some(own) = own.filter(|own| asks(*own)) else {
            return self.action(Action::Import(files, spot));
        };
        let known = files.into_iter().map(|f| {
            let rate = rate_of(&f).unwrap_or(own);
            (f, rate, rate != own)
        });
        self.rates.offer = Some(Offer {
            files: known.collect(),
            spot,
            quality: self.preferences.usual.quality,
        });
    }
    /// Converts those that need it, and then imports all of them.
    pub(super) fn convert(&mut self, files: Vec<PathBuf>, spot: bool, how: Quality) -> Result<()> {
        if self.rates.works() {
            return Err("files are being converted already".into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (folder, rate) = (self.audio_files()?, doc.sample_rate);
        std::fs::create_dir_all(&folder)?;
        let reserved = self.history.reserved(&self.path, doc);
        let watch = Arc::new(Watch::default());
        let (seen, all) = (watch.clone(), files.clone());
        let job = move || -> Made {
            let mut out = vec![];
            let mut names = vec![];
            for (n, file) in all.iter().enumerate() {
                if rate_of(file).is_none_or(|hz| hz == rate && !is_packed(file)) {
                    names.push(file.clone());
                    out.push(None);
                    continue;
                }
                let part = |n: usize| n as f32 / all.len() as f32;
                let span = (&*seen, [part(n), part(n + 1)]);
                match convert_tracks(file, (rate, how), &folder, &reserved, span) {
                    Ok(made) => {
                        let split = made.len() > 1;
                        for part in made {
                            names.push(if split {
                                part.file.to_path_buf()
                            } else {
                                file.clone()
                            });
                            out.push(Some(part));
                        }
                    }
                    Err(e) => {
                        let name = file.file_name().unwrap_or_default().to_string_lossy();
                        let e = format!("{name}: {e}").into();
                        return Err(drop_made(&out, e).to_string());
                    }
                }
            }
            Ok((names, out))
        };
        let worker = thread::Builder::new().name("sample-rate".into());
        self.rates.work = Some(Work {
            job: worker.spawn(job)?,
            watch,
            files,
            spot,
            from: self.revision(),
        });
        Ok(())
    }
    /// Imports what is there by now. The copies go again if nothing comes of it.
    pub(super) fn follow_rates(&mut self) {
        let done = self.rates.work.take_if(|w| w.job.is_finished());
        let Some(own) = done else { return };
        let made = own
            .job
            .join()
            .unwrap_or(Err("the conversion failed".into()));
        let done = made.map_err(Into::into).and_then(|(names, made)| {
            let done = own.watch.go_on().and_then(|()| {
                if self.revision() != own.from {
                    return Err("the session has changed meanwhile. Import the files again".into());
                }
                self.import_files(&names, own.spot, &made)
            });
            done.map_err(|e| drop_made(&made, e))
        });
        match &done {
            Ok(()) => self.tell_damage(own.files.iter()),
            Err(e) => self.status = format!("Error · {e}"),
        }
        self.end_script_import(done);
    }
    /// Names the files that came in with silence where they are damaged.
    pub(super) fn tell_damage<'a>(&mut self, files: impl Iterator<Item = &'a PathBuf>) {
        for what in files.filter_map(|f| told(f)) {
            self.status = format!("{} · {what}", self.status);
        }
    }
    /// Either of the two windows.
    pub(super) fn rates_window(&mut self, ctx: &egui::Context) {
        if let Some(own) = &self.rates.work {
            ctx.request_repaint_after(Duration::from_millis(50));
            egui::Modal::new("sample rate".into()).show(ctx, |ui| {
                ui.set_width(360.);
                ui.heading("Import Audio");
                ui.label("Converting the files for the session");
                ui.add(egui::ProgressBar::new(own.watch.share()));
                let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if ui.button("Cancel").clicked() || escape {
                    own.watch.cancel();
                }
            });
            return self.follow_rates();
        }
        let own = self.doc.as_ref().map_or(0, |d| d.sample_rate);
        let Some(offer) = &mut self.rates.offer else {
            return;
        };
        let mut answer = None;
        egui::Modal::new("import audio".into()).show(ctx, |ui| {
            ui.set_width(520.);
            ui.heading("Import Audio");
            ui.label(format!(
                "The session has {own} Hz. Files that are ticked are converted to it, as copies in its Audio Files folder."
            ));
            let list = egui::ScrollArea::vertical().max_height(260.);
            list.auto_shrink([false, true]).show(ui, |ui| {
                egui::Grid::new("rates").num_columns(3).striped(true).show(ui, |ui| {
                    for (file, rate, on) in &mut offer.files {
                        let name = file.file_name().unwrap_or_default().to_string_lossy();
                        ui.label(name).on_hover_text(file.display().to_string());
                        ui.label(format!("{rate} Hz"));
                        match *rate == own {
                            true => _ = ui.label("as it is"),
                            false => {
                                let tick = ui.checkbox(on, "Convert");
                                tick.on_hover_text("Without it the file is not imported");
                            }
                        }
                        ui.end_row();
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Conversion Quality:");
                quality(ui, &mut offer.quality);
            });
            ui.separator();
            let some = offer.files.iter().any(|f| f.1 == own || f.2);
            ui.horizontal(|ui| {
                if ui.add_enabled(some, egui::Button::new("Import")).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
        let Some(go) = answer else { return };
        let Some(offer) = self.rates.offer.take().filter(|_| go) else {
            return;
        };
        let files = offer.files.into_iter().filter(|f| f.1 == own || f.2);
        let files = files.map(|f| f.0).collect::<Vec<_>>();
        let done = match self.other_rate(&files) {
            Some(_) => self.convert(files, offer.spot, offer.quality),
            None => self.run(Action::Import(files, offer.spot)),
        };
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
}
pub(super) fn quality(ui: &mut egui::Ui, own: &mut Quality) {
    let named = |q: Quality| Quality::ALL.iter().find(|a| a.0 == q).map_or("", |a| a.1);
    egui::ComboBox::from_id_salt("conversion quality")
        .width(150.)
        .selected_text(named(*own))
        .show_ui(ui, |ui| {
            for (one, name) in Quality::ALL {
                ui.selectable_value(own, one, name);
            }
        });
}
fn drop_made(
    made: &[Option<Converted>],
    e: Box<dyn std::error::Error>,
) -> Box<dyn std::error::Error> {
    let files = made.iter().flatten().map(|m| m.file.clone());
    discard(&files.collect::<Vec<_>>(), e)
}

#[cfg(test)]
#[path = "rates_tests.rs"]
mod tests;
