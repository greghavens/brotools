//! Notes belong to the open version of the session.
use super::*;
impl Studio {
    pub(super) fn open_project_notes(&mut self) {
        if let Some(doc) = &self.doc {
            self.project_notes = Some(doc.grouping.project_notes.to_string());
        }
    }
    pub(super) fn notes_changed(&self) -> bool {
        self.project_notes.as_ref().is_some_and(|text| {
            self.doc
                .as_ref()
                .is_none_or(|d| d.grouping.project_notes.as_ref() != text)
        })
    }
    pub(super) fn project_notes_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut text) = self.project_notes.take() else {
            return;
        };
        let mut apply = false;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("project notes".into()).show(ctx, |ui| {
            ui.set_width(490.);
            ui.heading("Project Notes");
            ui.label("Save the session in the native format to keep these notes.");
            egui::ScrollArea::vertical()
                .max_height(320.)
                .show(ui, |ui| {
                    let edit = ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(12)
                            .hint_text("Reminders, mix decisions or changes in this version"),
                    );
                    edit_dialogs::first(ui, &edit);
                });
            ui.horizontal(|ui| {
                apply = ui.button("Apply").clicked();
                cancel |= ui.button("Cancel").clicked();
            });
        });
        if cancel {
            return;
        }
        if !apply {
            self.project_notes = Some(text);
            return;
        }
        self.commit_pending_mix();
        if let Some(doc) = &mut self.doc
            && doc.grouping.project_notes.as_ref() != text
        {
            self.history.record(doc.clone());
            doc.grouping.project_notes = text.into();
            self.recovery.changed();
            self.status = "Project Notes updated".into();
        }
    }
}
