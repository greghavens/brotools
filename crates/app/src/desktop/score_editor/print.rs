//! Print Score: the pages of the Score Editor as a PDF, which is saved or handed to the
//! printers of the system.
use super::*;
use brotools_engine::NewFile;
use std::{
    io::Write as _,
    process::{Command, Stdio},
    sync::mpsc,
};

type Told<T> = mpsc::Receiver<T>;
type Said<T = String> = std::result::Result<T, String>;
pub(super) struct Print {
    /// The printers, once the system has named them, or why it does not.
    printers: Option<Said<Vec<String>>>,
    asked: Told<Said<Vec<String>>>,
    /// One of them, or the system's own choice.
    chosen: Option<String>,
    copies: u32,
}
/// What works on a score beside the window, which has nothing to do with it until the end.
pub(in super::super) struct Job(Told<Done>);
enum Done {
    Over(Said),
    /// The whole file waits beside another one, which has the name.
    Meets(tempfile::NamedTempFile, PathBuf),
}
/// Runs it beside the window.
fn aside<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Told<T> {
    let ((tell, told), ctx) = (mpsc::channel(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tell.send(work());
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        ctx.request_repaint();
    });
    told
}
/// The names of the printers, where the system has a command that tells them.
fn printers() -> Said<Vec<String>> {
    if cfg!(windows) {
        return Ok(vec![]);
    }
    let mut command = Command::new("lpstat");
    let told = command.arg("-e").stdin(Stdio::null()).output();
    let told = told.map_err(|e| e.to_string())?;
    if !told.status.success() {
        return Err(String::from_utf8_lossy(&told.stderr).trim().to_owned());
    }
    let names = String::from_utf8_lossy(&told.stdout);
    Ok(names.lines().map(|l| l.trim().to_owned()).collect())
}
/// Opens a PDF in the program of the system that prints it. That reads the file after
/// this, so it stays in a folder of our own until the program has been started again.
fn hand_over(pdf: &[u8]) -> Result<String> {
    let folder = surfaces::settings("Printed Scores")?;
    std::fs::create_dir_all(&folder)?;
    static CLEARED: AtomicBool = AtomicBool::new(false);
    let old = match CLEARED.swap(true, Relaxed) {
        true => None,
        false => Some(std::fs::read_dir(&folder)?),
    };
    for old in old.into_iter().flatten().flatten() {
        let name = old.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("Score ") && name.ends_with(".pdf") {
            // One that is still open stays for the next time.
            let _ = std::fs::remove_file(old.path());
        }
    }
    let mut file = made().tempfile_in(&folder)?;
    file.write_all(pdf)?;
    // Until it is handed over it goes away by itself.
    let path = file.into_temp_path();
    Command::new("explorer").arg(&path).spawn()?;
    path.keep()?;
    Ok("The score is open in the program for PDFs. Print it there.".into())
}
fn made() -> tempfile::Builder<'static, 'static> {
    let mut file = tempfile::Builder::new();
    file.prefix("Score ").suffix(".pdf");
    file
}
/// Hands a PDF to a printer. The system keeps a copy of its own.
fn send(pdf: &[u8], (printer, copies): (Option<String>, u32), paper: &str) -> Result<String> {
    if cfg!(windows) {
        return hand_over(pdf);
    }
    let mut file = made().tempfile()?;
    file.write_all(pdf)?;
    let mut command = Command::new("lp");
    if let Some(printer) = printer {
        command.arg("-d").arg(printer);
    }
    command.args(["-t", "Score", "-n", &copies.to_string(), "-o"]);
    command.args([&format!("media={paper}"), "-o", "fit-to-page", "--"]);
    let done = command.arg(file.path()).stdin(Stdio::null()).output();
    let done = done.map_err(|e| format!("the system cannot print: {e}"))?;
    match done.status.success() {
        true => Ok("The score was sent to the printer.".into()),
        false => Err(String::from_utf8_lossy(&done.stderr).trim().into()),
    }
}
/// The whole file, beside the place where it is to be.
fn write(pdf: &[u8], path: &Path) -> Result<tempfile::NamedTempFile> {
    let folder = path.parent().ok_or("no folder")?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(pdf)?;
    file.as_file().sync_all()?;
    Ok(file)
}
/// Gives it its name, which no other file loses by that but the `old` one. That is there
/// until this one takes its place.
fn publish(file: tempfile::NamedTempFile, path: PathBuf, old: Option<NewFile>) -> Done {
    // What is known of the old one holds it open, and is gone by then.
    let done = match old.is_some_and(|old| old.ours(&path)) {
        true => file.persist(&path),
        false => file.persist_noclobber(&path),
    };
    match done {
        Ok(_) => Done::Over(Ok(format!("Saved {}", path.display()))),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Done::Meets(e.file, path),
        Err(e) => Done::Over(Err(format!("{}: {}", path.display(), e.error))),
    }
}
impl Studio {
    /// Brings up Print Score in the Score Editor.
    pub(in super::super) fn ask_for_print(&mut self) {
        let open = self.editors.open.iter_mut();
        let sheet = open.filter_map(|e| e.sheet.as_mut()).next();
        match sheet {
            Some(sheet) => sheet.asks[1] = true,
            None => self.status = "Error · Open the Score Editor first.".into(),
        }
    }
    /// Why nothing can be printed, or the settings for it.
    pub(super) fn ask_print(&mut self, ctx: &egui::Context, pages: &Pages) -> Option<Print> {
        if self.editors.printing.is_some() {
            self.status = "Error · The last score is still on its way.".into();
            return None;
        }
        if pages.cut || pages.staves.is_empty() {
            self.status = match pages.cut {
                true => format!(
                    "Error · A score has up to {MOST_BARS} bars, and this session has more."
                ),
                false => "Error · Show a track in the list first.".into(),
            };
            return None;
        }
        Some(Print {
            printers: None,
            asked: aside(ctx, printers),
            chosen: None,
            copies: 1,
        })
    }
    pub(super) fn print_score(&mut self, ctx: &egui::Context, sheet: &mut Sheet) {
        let Some(mut own) = sheet.print.take() else {
            return;
        };
        if let Ok(all) = own.asked.try_recv() {
            own.printers = Some(all);
        }
        let pages = sheet.pages.clone();
        let (paper, _) = pages.seen.setup.page();
        let mut press = None;
        egui::Modal::new("print score".into()).show(ctx, |ui| {
            ui.set_width(330.);
            ui.strong("Print Score");
            ui.label(format!("{} page(s) · {paper}", pages.count));
            let all = own.printers.as_ref();
            let why = all.and_then(|a| a.as_ref().err());
            let all = all.and_then(|a| a.as_ref().ok());
            let none = !cfg!(windows) && all.is_some_and(Vec::is_empty);
            if cfg!(windows) {
                ui.label("The score opens in the program for PDFs, which prints it.");
            } else if none {
                ui.label("The system has no printer. Save the score as a PDF instead.");
            } else {
                if let Some(why) = why {
                    let told = format!("The system does not name its printers: {why}");
                    ui.label(RichText::new(told).color(RED));
                }
                let usual = "The system's own choice";
                egui::ComboBox::from_label("Printer")
                    .selected_text(own.chosen.as_deref().unwrap_or(usual))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut own.chosen, None, usual);
                        for name in all.into_iter().flatten() {
                            ui.selectable_value(&mut own.chosen, Some(name.clone()), name);
                        }
                    });
                ui.horizontal(|ui| {
                    let label = ui.label("Copies");
                    let copies = egui::DragValue::new(&mut own.copies).range(1..=99);
                    ui.add(copies).labelled_by(label.id);
                });
            }
            ui.horizontal(|ui| {
                let print = if cfg!(windows) {
                    "Open to Print"
                } else {
                    "Print"
                };
                for (n, (name, on)) in [("Cancel", true), ("Save as PDF…", true), (print, !none)]
                    .into_iter()
                    .enumerate()
                {
                    if ui.add_enabled(on, Button::new(name)).clicked() {
                        press = Some(n);
                    }
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                press = Some(0);
            }
        });
        match press {
            None => sheet.print = Some(own),
            Some(0) => {}
            Some(1) => self.save_score(ctx, pages),
            Some(_) => {
                let job = move || {
                    let done = send(&pages.pdf(), (own.chosen, own.copies), paper);
                    Done::Over(done.map_err(|e| e.to_string()))
                };
                self.start_print(ctx, "Printing the score", job);
            }
        }
    }
    fn start_print(
        &mut self,
        ctx: &egui::Context,
        told: &str,
        work: impl FnOnce() -> Done + Send + 'static,
    ) {
        self.status = told.into();
        self.editors.printing = Some(Job(aside(ctx, work)));
    }
    fn save_score(&mut self, ctx: &egui::Context, pages: Arc<Pages>) {
        let dialog = FileDialog::new().add_filter("PDF", &["pdf"]);
        let Some(mut path) = dialog.set_file_name("Score.pdf").save_file() else {
            return;
        };
        let ending = path.extension();
        if !ending.is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            path.as_mut_os_string().push(".pdf");
        }
        let job = move || match write(&pages.pdf(), &path) {
            Ok(file) => publish(file, path, None),
            Err(e) => Done::Over(Err(format!("{}: {e}", path.display()))),
        };
        self.start_print(ctx, "Saving the score", job);
    }
    /// Tells what became of a score, or asks about the file that it meets.
    pub(in super::super) fn poll_print(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.editors.printing else {
            return;
        };
        let done = match job.0.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Done::Over(Err("the score could not be made".into())),
            Ok(done) => done,
        };
        self.editors.printing = None;
        match done {
            Done::Over(said) => self.status = said.unwrap_or_else(|e| format!("Error · {e}")),
            Done::Meets(file, path) => {
                // The one that is there now, and no other.
                let old = std::fs::File::open(&path).ok();
                let old = NewFile::made(path.clone(), old);
                let words = format!("{} exists already. Replace it?", path.display());
                if !old.ours(&path) {
                    let told = format!("Error · {} cannot be replaced.", path.display());
                    self.status = told;
                } else if picker::ask("Save Score", words) == rfd::MessageDialogResult::Yes {
                    let job = move || publish(file, path, Some(old));
                    self.start_print(ctx, "Saving the score", job);
                } else {
                    self.status = "The score was not saved.".into();
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::midi::NoteEdit;

    #[test]
    fn a_score_is_saved_whole_as_a_pdf_with_its_pages() -> Result<()> {
        let mut s = Studio::default();
        s.add_midi(None)?;
        s.add_midi(None)?;
        let note = |n: u64, key| NoteEdit {
            channel: 0,
            key,
            velocity: 90,
            tick: n * 240 + n / 7 * 120,
            length: [120, 240, 480, 720][n as usize % 4],
        };
        let keys = [60, 64, 67, 73, 42, 49, 55, 70];
        let edits = (0..600).map(|n| {
            let key = keys[n as usize % 8];
            (n as usize % 3 / 2, (None, Some(note(n, key))))
        });
        s.edit_midi(|doc| midi_edit::write(doc, edits.collect()))?;
        use brotools_engine::midi::Harmony;
        let song = s.doc.as_mut().ok_or("no session")?;
        song.set_harmony(
            0,
            false,
            Some(Harmony::Key {
                sharps: 2,
                minor: false,
            }),
        )?;
        song.set_harmony(240, true, Some(Harmony::Chord("Dmaj7".into())))?;
        song.set_harmony(241, true, Some(Harmony::Chord("G7<&>".into())))?;
        song.set_harmony(190000, true, Some(Harmony::Chord("Coda".into())))?;
        s.open_score_editor(0);
        s.open_score_editor(1);
        let setup = &mut s.doc.as_mut().ok_or("no session")?.grouping.score;
        (setup.title, setup.composer) = ("Größe (1) \u{266b}".into(), "B. Tools".into());
        (setup.long, setup.spacing.staff) = (Some(Long::Legal), 1_800);
        let mut ed = s.editors.open.remove(0);
        let ctx = egui::Context::default();
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("Song.pdf");
        let (yes, no) = (rfd::MessageDialogResult::Yes, rfd::MessageDialogResult::No);
        // The second one meets the first, which is to stay, and the third replaces it.
        for (answer, told) in [(&no, "Saved"), (&no, "not saved"), (&yes, "Saved")] {
            picker::FOLDER.set(Some(Some(path.with_extension(""))));
            _ = ctx.run(Default::default(), |ctx| {
                let all = egui::CentralPanel::default();
                all.show(ctx, |ui| s.midi_editor(ui, &mut ed));
            });
            let sheet = ed.sheet.as_ref().ok_or("no pages")?;
            assert_eq!(sheet.pages.bars[0].sharps, 2);
            assert_eq!(
                sheet.pages.bars[0].chords,
                [(240, "Dmaj7".to_string()), (241, "G7<&>".to_string())]
            );
            let xml = sheet.pages.music_xml();
            assert_eq!(xml.matches("<words>Dmaj7</words>").count(), 1);
            assert_eq!(xml.matches("<words>G7&lt;&amp;&gt;</words>").count(), 1);
            let offsets = xml
                .split("<offset>")
                .skip(1)
                .map(|x| x.split('<').next().unwrap().parse::<f64>())
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert_eq!(offsets.len(), 3);
            assert_eq!(xml.matches("<words>Coda</words>").count(), 1);
            assert!(offsets[0] > 0. && offsets[0] < offsets[1]);
            assert!((offsets[0] * 241. - offsets[1] * 240.).abs() < 0.00001);
            picker::ANSWER.set(Some(answer.clone()));
            s.save_score(&ctx, sheet.pages.clone());
            while s.editors.printing.is_some() {
                std::thread::sleep(Duration::from_millis(2));
                s.poll_print(&ctx);
            }
            assert!(s.status.contains(told), "{}", s.status);
        }
        let count = ed.sheet.as_ref().map_or(0, |s| s.pages.count);
        let file = std::fs::read(&path)?;
        let text = String::from_utf8_lossy(&file);
        assert!(count > 1 && text.contains(&format!("/Count {count} ")));
        assert!(text.contains("[0 0 612.000 1008.000]") && text.contains("/FontFile2"));
        // The list at the end leads to every object.
        let (_, end) = text.rsplit_once("startxref\n").ok_or("no end")?;
        let at = end.lines().next().ok_or("no place")?.parse::<usize>()?;
        let list = std::str::from_utf8(&file[at..])?.lines().skip(3);
        let places = list.map_while(|l| l.strip_suffix(" 00000 n ")?.parse::<usize>().ok());
        for (n, place) in places.enumerate() {
            let head = format!("{} 0 obj", n + 1);
            assert!(file[place..].starts_with(head.as_bytes()), "{head}");
        }
        Ok(())
    }
}
