//! Print Score: the pages of the Score Editor as a PDF, which is saved or handed to the
//! printers of the system.
use super::*;
use std::{
    io::Write as _,
    process::{Command, Stdio},
    sync::mpsc,
};

type Told<T> = mpsc::Receiver<T>;
pub(super) struct Print {
    /// The printers, once the system has named them.
    printers: Option<Vec<String>>,
    asked: Told<Vec<String>>,
    /// One of them, or the system's own choice.
    chosen: Option<String>,
    copies: u32,
    /// The print that is on its way.
    sent: Option<Told<std::result::Result<String, String>>>,
}
/// Runs it beside the window.
fn aside<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Told<T> {
    let ((tell, told), ctx) = (mpsc::channel(), ctx.clone());
    std::thread::spawn(move || {
        let _ = tell.send(work());
        ctx.request_repaint();
    });
    told
}
/// The names of the printers, where the system has a command that tells them.
fn printers() -> Vec<String> {
    let told = Command::new("lpstat")
        .arg("-e")
        .stdin(Stdio::null())
        .output();
    let told = told.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let told = told.unwrap_or_default();
    told.lines().map(|l| l.trim().to_owned()).collect()
}
/// Hands a PDF to a printer. The system keeps a copy of its own.
fn send(
    pdf: &[u8],
    (printer, copies): (Option<String>, u32),
    paper: &str,
) -> std::result::Result<String, String> {
    let mut file = tempfile::Builder::new()
        .prefix("Score ")
        .suffix(".pdf")
        .tempfile()
        .map_err(|e| e.to_string())?;
    let written = file.write_all(pdf).and_then(|()| file.flush());
    written.map_err(|e| e.to_string())?;
    if cfg!(windows) {
        // The program for PDFs has to read it after this, so it stays there.
        let (_, path) = file.keep().map_err(|e| e.to_string())?;
        let shown = Command::new("explorer").arg(&path).spawn();
        shown.map_err(|e| e.to_string())?;
        return Ok("The score is open in the program for PDFs. Print it there.".into());
    }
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
        false => Err(String::from_utf8_lossy(&done.stderr).trim().to_owned()),
    }
}
/// The file appears once it is whole. One that is there already is replaced only if the
/// question for the name has told of it, and it was there by then.
fn save(pdf: &[u8], path: &Path, known: bool) -> Result<()> {
    let folder = path.parent().ok_or("no folder")?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(pdf)?;
    file.as_file().sync_all()?;
    match known {
        true => file.persist(path)?,
        false => file.persist_noclobber(path)?,
    };
    Ok(())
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
            asked: aside(ctx, if cfg!(windows) { Vec::new } else { printers }),
            chosen: None,
            copies: 1,
            sent: None,
        })
    }
    pub(super) fn print_score(&mut self, ctx: &egui::Context, sheet: &mut Sheet) {
        let Some(mut own) = sheet.print.take() else {
            return;
        };
        if let Some(done) = own.sent.as_ref().and_then(|s| s.try_recv().ok()) {
            self.status = done.unwrap_or_else(|e| format!("Error · {e}"));
            return;
        }
        if let Ok(all) = own.asked.try_recv() {
            own.printers = Some(all);
        }
        let pages = &sheet.pages;
        let (paper, _) = pages.seen.setup.page();
        let mut press = None;
        egui::Modal::new("print score".into()).show(ctx, |ui| {
            ui.set_width(330.);
            ui.strong("Print Score");
            ui.label(format!("{} page(s) · {paper}", pages.count));
            let all = own.printers.as_deref();
            let none = !cfg!(windows) && all.is_some_and(<[_]>::is_empty);
            if cfg!(windows) {
                ui.label("The score opens in the program for PDFs, which prints it.");
            } else if none {
                ui.label("The system has no printer. Save the score as a PDF instead.");
            } else {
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
                let free = own.sent.is_none();
                for (n, (name, on)) in [
                    ("Cancel", true),
                    ("Save as PDF…", free),
                    (print, free && !none),
                ]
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
            Some(0) => return,
            Some(1) => return self.save_score(pages),
            Some(_) => {
                let how = (own.chosen.clone(), own.copies);
                let (pdf, paper) = (pages.pdf(), paper);
                own.sent = Some(aside(ctx, move || send(&pdf, how, paper)));
            }
            None => {}
        }
        sheet.print = Some(own);
    }
    fn save_score(&mut self, pages: &Pages) {
        let dialog = FileDialog::new().add_filter("PDF", &["pdf"]);
        let Some(mut path) = dialog.set_file_name("Score.pdf").save_file() else {
            return;
        };
        // The question was about the name as it was typed.
        let whole = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        if !whole {
            path.as_mut_os_string().push(".pdf");
        }
        let known = whole && path.exists();
        self.status = match save(&pages.pdf(), &path, known) {
            Ok(()) => format!("Saved {}", path.display()),
            Err(e) => format!("Error · {}: {e}", path.display()),
        };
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
        s.open_score_editor(0);
        s.open_score_editor(1);
        let setup = &mut s.doc.as_mut().ok_or("no session")?.grouping.score;
        (setup.title, setup.composer) = ("Größe (1) \u{266b}".into(), "B. Tools".into());
        (setup.long, setup.spacing.staff) = (Some(Long::Legal), 1_800);
        let mut ed = s.editors.open.remove(0);
        let ctx = egui::Context::default();
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("Song.pdf");
        for _ in 0..2 {
            picker::FOLDER.set(Some(Some(path.with_extension(""))));
            _ = ctx.run(Default::default(), |ctx| {
                let all = egui::CentralPanel::default();
                all.show(ctx, |ui| s.midi_editor(ui, &mut ed));
            });
            let sheet = ed.sheet.as_ref().ok_or("no pages")?;
            s.save_score(&sheet.pages);
        }
        // The second one met the first, which nobody was asked about.
        assert!(s.status.starts_with("Error"), "{}", s.status);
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
