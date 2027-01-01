//! History refers to saved session files. Media is shared with the project.
use super::*;
use brotools_engine::Revision;
use std::sync::mpsc;

pub(super) struct Window {
    source: PathBuf,
    loading: Option<mpsc::Receiver<std::result::Result<Vec<Revision>, String>>>,
    files: Vec<Revision>,
    selected: Option<usize>,
    details: String,
    name: String,
    message: String,
}
impl Window {
    fn select(&mut self, i: usize) {
        self.selected = None;
        self.message.clear();
        self.details.clear();
        match self.files[i].inspect() {
            Ok(doc) => {
                self.details = format!(
                    "{} tracks · {} Hz\n\n{}",
                    doc.tracks.len(),
                    doc.sample_rate,
                    doc.grouping.project_notes
                );
                self.selected = Some(i);
            }
            Err(error) => self.message = error.to_string(),
        }
    }
}
impl Studio {
    pub(super) fn open_revisions(&mut self) {
        if self.unsaved || self.original.is_some() || self.doc.is_none() {
            self.status = "Save a native session first".into();
            return;
        }
        let path = self.path.clone();
        let (send, recv) = mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("revision index".into())
            .spawn(move || {
                let _ = send.send(Session::revisions(&path).map_err(|e| e.to_string()));
            })
        {
            self.status = error.to_string();
            return;
        }
        self.revisions = Some(Window {
            source: self.path.clone(),
            loading: Some(recv),
            files: Vec::new(),
            selected: None,
            details: String::new(),
            name: String::new(),
            message: String::new(),
        });
    }
    pub(super) fn revision_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.revisions.take() else {
            return;
        };
        if self.path != w.source || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        if let Some(load) = w.loading.take() {
            match load.try_recv() {
                Ok(Ok(files)) => {
                    w.files = files;
                    if !w.files.is_empty() {
                        w.select(0);
                    }
                }
                Ok(Err(e)) => w.message = e,
                Err(mpsc::TryRecvError::Empty) => {
                    w.loading = Some(load);
                    ctx.request_repaint_after(Duration::from_millis(80));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    w.message = "Could not read revision history".into()
                }
            }
        }
        let mut done = false;
        egui::Modal::new("revision history".into()).show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-60.).clamp(250.,720.));
            ui.heading("Revision History");
            ui.label("Previous saves, newest first. Restoring makes a new session beside this one and shares its media.");
            if w.loading.is_some(){ui.spinner();}
            else if w.files.is_empty() {ui.label("No indexed backups for this session.");}
            else {
                let mut select=None;
                let high=(ctx.content_rect().height()*0.4).clamp(80.,340.);
                ui.columns(2, |columns|{
                    egui::ScrollArea::vertical().id_salt("versions").max_height(high).show(&mut columns[0],|ui|{
                        for (i,file) in w.files.iter().enumerate(){
                            let label=format!("{} · {}",w.files.len()-i,file.file());
                            if ui.selectable_label(w.selected==Some(i),label).clicked(){select=Some(i);}
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("notes").max_height(high).show(&mut columns[1],|ui|{
                        ui.strong("Project Notes");
                        ui.add(egui::Label::new(&w.details).wrap().selectable(true));
                    });
                });
                if let Some(i)=select {w.select(i);}
                ui.add(egui::TextEdit::singleline(&mut w.name).hint_text("New session name"));
                if let Some(i)=w.selected && ui.add_enabled(!w.name.trim().is_empty(),egui::Button::new("Restore as Copy")).clicked(){
                    match w.files[i].restore_copy(&w.name){
                        Ok(path)=>{w.message=format!("Restored {}",path.display());w.name.clear();}
                        Err(error)=>w.message=error.to_string(),
                    }
                }
            }
            if !w.message.is_empty(){ui.label(&w.message);}
            done=ui.button("Done").clicked();
        });
        if !done {
            self.revisions = Some(w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revision_list_keeps_notes_order_and_restores_only_to_a_new_name() -> Result<()> {
        let mut room = super::super::tools::tests::Window::new()?;
        let studio = &mut room.studio;
        let mut doc = studio.doc.clone().unwrap();
        let path = studio.path.with_file_name("History.brotools");
        doc.save_new(&path)?;
        let mut pool = MediaPool::default();
        for name in ["first", "second"] {
            let before = doc.clone();
            doc.grouping.project_notes = name.into();
            doc.save_revision(&path, &before, &mut pool)?;
        }
        let files = Session::revisions(&path)?;
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].inspect()?.grouping.project_notes.as_ref(), "first");
        assert!(files[1].inspect()?.grouping.project_notes.is_empty());
        assert!(files[0].restore_copy("History").is_err());
        assert!(files[0].restore_copy("../elsewhere").is_err());
        let restored = files[0].restore_copy("Earlier")?;
        assert_eq!(
            Session::load(&restored)?.grouping.project_notes.as_ref(),
            "first"
        );
        assert_eq!(
            Session::load(&path)?.grouping.project_notes.as_ref(),
            "second"
        );
        std::fs::write(path.with_file_name(files[0].file()), b"changed")?;
        assert!(files[0].restore_copy("Changed").is_err());
        assert_eq!(Session::revisions(&path)?.len(), 1);
        Ok(())
    }
}
