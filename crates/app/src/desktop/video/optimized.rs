//! Choose the conversion explicitly. The helper writes only a new local movie.
use super::*;
use movie::optimize::{self, Prepared, Size};

pub(super) enum Dialog {
    Options(PathBuf, Size, bool),
    Running(Work),
}
pub(super) struct Work {
    stop: Arc<Stop>,
    from: Receiver<std::result::Result<Prepared, String>>,
}
impl Drop for Work {
    fn drop(&mut self) {
        self.stop.end();
    }
}
impl Work {
    fn new(input: PathBuf, target: PathBuf, size: Size, audio: bool) -> Result<Self> {
        let (say, from) = sync_channel(1);
        let stop = Arc::<Stop>::default();
        let worker = stop.clone();
        std::thread::Builder::new()
            .name("optimize movie".into())
            .spawn(move || {
                let done = optimize::prepare(&input, &target, size, audio, &worker);
                let _ = say.send(done.map_err(|e| e.to_string()));
            })?;
        Ok(Self { stop, from })
    }
}

impl Studio {
    pub(in crate::desktop) fn ask_optimized_movie(&mut self) {
        if self.original.is_some() {
            self.status = "Save this as a Bro Tools session before importing video".into();
            return;
        }
        if self.doc.is_none() || self.dialog_open() || self.tape.live.is_some() {
            return;
        }
        if movie::ffmpeg().is_none() {
            self.status = "Optimized Movie requires the local ffmpeg program".into();
            return;
        }
        if let Some(file) = FileDialog::new()
            .set_title("Choose Movie to Optimize")
            .add_filter("Movies", &["mov", "mp4", "m4v", "avi", "mxf"])
            .pick_file()
        {
            self.videos.destination = Destination::Main;
            self.videos.asked = Some(Asked::Optimize(Dialog::Options(file, Size::Original, true)));
        }
    }
}
impl Dialog {
    pub(super) fn poll(self, ctx: &egui::Context, status: &mut String) -> Option<Asked> {
        let mut cancel = false;
        match self {
            Self::Options(file, mut size, mut audio) => {
                let mut save = false;
                let dialog = egui::Modal::new("movie conversion".into()).show(ctx,|ui|{
                    ui.set_width(425.);
                    ui.heading("Optimized Movie");
                    ui.label(file.display().to_string());
                    ui.label("Create a new MOV with independent 8-bit PNG pictures using ffmpeg. This can require much more disk space. Only the first video and optional first audio stream are included.");
                    skin::radio_value(ui,&mut size, Size::Original, "Original size");
                    skin::radio_value(ui,&mut size, Size::Preview, "Preview · up to 720 lines");
                    ui.checkbox(&mut audio,"Include audio as 24-bit PCM when available");
                    ui.horizontal(|ui| {
                        cancel = ui.button("Cancel").clicked();
                        save = ui.button("Save New Movie…").clicked();
                    });
                });
                if cancel || dialog.should_close() {
                    return None;
                }
                if save {
                    let name = file.file_stem().unwrap_or_default().to_string_lossy();
                    let target = FileDialog::new()
                        .add_filter("QuickTime", &["mov"])
                        .set_file_name(format!("{name} Optimized.mov"))
                        .save_file();
                    if let Some(mut target) = target {
                        if target.extension().is_none() {
                            target.set_extension("mov");
                        }
                        match Work::new(file, target, size, audio) {
                            Ok(work) => return Some(Asked::Optimize(Self::Running(work))),
                            Err(e) => {
                                *status = format!("Conversion failed · {e}");
                                return None;
                            }
                        }
                    }
                }
                Some(Asked::Optimize(Self::Options(file, size, audio)))
            }
            Self::Running(work) => {
                let dialog = egui::Modal::new("movie progress".into()).show(ctx, |ui| {
                    ui.heading("Optimizing Movie…");
                    ui.spinner();
                    cancel = ui.button("Cancel").clicked();
                });
                if cancel || dialog.should_close() {
                    *status = "Movie conversion cancelled".into();
                    return None;
                }
                match work.from.try_recv() {
                    Ok(result) => {
                        match result.and_then(|copy| copy.publish().map_err(|e| e.to_string())) {
                            Ok(movie) => {
                                *status = format!("Saved {}", movie.path.display());
                                let sounds = movie.sound_late().is_some();
                                Some(Asked::Ready(Box::new(movie), Place::Start, sounds))
                            }
                            Err(e) => {
                                *status = format!("Movie conversion failed · {e}");
                                None
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(50));
                        Some(Asked::Optimize(Self::Running(work)))
                    }
                    Err(TryRecvError::Disconnected) => {
                        *status = "Movie conversion stopped".into();
                        None
                    }
                }
            }
        }
    }
}
