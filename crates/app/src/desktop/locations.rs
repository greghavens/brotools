//! Sample-based memory locations independent of source media and tempo events.
use super::*;
use brotools_engine::Location;
use std::collections::BTreeSet;

pub(super) struct Editor {
    draft: Vec<Location>,
    error: String,
}
impl Editor {
    fn insert(&mut self, start: u64, end: Option<u64>) {
        let used = self.draft.iter().map(|l| l.number).collect::<BTreeSet<_>>();
        let Some(number) = (1..=u32::MAX).find(|n| !used.contains(n)) else {
            return;
        };
        let kind = if end.is_some() { "Range" } else { "Marker" };
        self.draft.push(Location {
            number,
            start,
            end,
            name: format!("{kind} {number}"),
            comments: String::new(),
        });
    }
}
impl Studio {
    pub(super) fn locations_changed(&self) -> bool {
        self.locations.as_ref().is_some_and(|editor| {
            self.doc
                .as_ref()
                .is_none_or(|doc| doc.locations != editor.draft)
        })
    }
    pub(super) fn open_locations(&mut self) {
        if let Some(doc) = &self.doc {
            self.locations = Some(Editor {
                draft: doc.locations.clone(),
                error: String::new(),
            });
        }
    }
    pub(super) fn drop_marker(&mut self) {
        let Some(doc) = &self.doc else { return };
        let mut editor = Editor {
            draft: doc.locations.clone(),
            error: String::new(),
        };
        let frame = self
            .playback
            .as_ref()
            .map_or(self.cursor, |p| p.ctrl.cursor());
        editor.insert(frame, None);
        if let Err(e) = self.commit_locations(editor.draft) {
            self.status = format!("Error · {e}");
        }
    }
    pub(super) fn commit_locations(&mut self, mut draft: Vec<Location>) -> Result<()> {
        self.commit_pending_mix();
        let Some(doc) = &mut self.doc else {
            return Ok(());
        };
        if draft == doc.locations {
            return Ok(());
        }
        Location::check_latest(&doc.locations, &draft)?;
        draft.sort_by_key(|l| (l.start, l.number));
        self.history.record(doc.clone());
        doc.locations = draft;
        self.recovery.changed();
        self.status = format!("{} memory locations", doc.locations.len());
        Ok(())
    }
    pub(super) fn recall(&mut self, location: &Location) {
        if location.start > self.end || location.end.is_some_and(|end| end > self.end) {
            self.status = "Location is beyond the available session length".into();
            return;
        }
        if let Err(e) = self.go_to_location(location) {
            self.status = format!("Error · {e}");
        }
    }
    pub(super) fn go_to_location(&mut self, location: &Location) -> Result<()> {
        self.picked();
        if location.end.is_some()
            || self
                .cycle
                .active()
                .is_some_and(|r| !r.contains(&location.start))
        {
            // A pause goes on from the location.
            self.lend_output();
            self.cycle
                .recall(location.end.map(|end| location.start..end));
        }
        if self.dynamic.on {
            self.run(Action::Place(location.start))?;
        }
        self.run(Action::Seek(location.start))?;
        if self.zoom > 1. {
            let visible = self.end as f64 / self.zoom as f64;
            self.scroll = ((location.start as f64 - visible / 2.)
                / (self.end as f64 - visible).max(1.))
            .clamp(0., 1.);
        }
        Ok(())
    }
    pub(super) fn location_editor(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.locations.take() else {
            return;
        };
        let mut apply = false;
        let mut go = None;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("memory-locations".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.).clamp(730., 1000.));
            ui.horizontal(|ui| {
                ui.heading("Memory locations");
                if ui.button("+ At cursor").clicked() {
                    editor.insert(self.cursor, None);
                }
                if let Some(range) = self.cycle.active()
                    && ui.button("+ From loop").clicked()
                {
                    editor.insert(range.start, Some(range.end));
                }
            });
            ui.label(
                "Times in samples · End is exclusive · Go saves changes and recalls the location",
            );
            ui.separator();
            let mut remove = None;
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 230.).max(160.))
                .show(ui, |ui| {
                    for (i, l) in editor.draft.iter_mut().enumerate() {
                        ui.push_id(i, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(ACCENT, format!("#{}", l.number));
                                ui.add(egui::TextEdit::singleline(&mut l.name).desired_width(160.));
                                ui.label("Start");
                                ui.add(egui::DragValue::new(&mut l.start));
                                if let Some(end) = &mut l.end {
                                    ui.label("End");
                                    ui.add(egui::DragValue::new(end));
                                }
                                if ui.button("Go").clicked() {
                                    go = Some(l.clone());
                                    apply = true;
                                }
                                if ui.button("Remove").clicked() {
                                    remove = Some(i);
                                }
                            });
                            ui.add(
                                egui::TextEdit::singleline(&mut l.comments)
                                    .hint_text("Comments")
                                    .desired_width(540.),
                            );
                            ui.separator();
                        });
                    }
                    for cue in &self.score.cues {
                        ui.horizontal(|ui| {
                            ui.colored_label(DIM, "MIDI");
                            ui.label(&cue.name);
                            ui.monospace(cue.frame.to_string());
                            if ui.button("Go").clicked() {
                                go = Some(Location {
                                    number: 0,
                                    start: cue.frame,
                                    end: None,
                                    name: cue.name.clone(),
                                    comments: String::new(),
                                });
                                apply = true;
                            }
                        });
                    }
                });
            if let Some(i) = remove {
                editor.draft.remove(i);
            }
            ui.horizontal(|ui| {
                apply |= ui.button("Apply").clicked();
                cancel |= ui.button("Cancel").clicked();
                ui.colored_label(C::LIGHT_RED, &editor.error);
            });
        });
        if cancel {
            return;
        }
        if apply {
            let done = Location::validate(&editor.draft);
            match done.and_then(|()| self.commit_locations(editor.draft.clone())) {
                Ok(()) => {
                    if let Some(location) = go {
                        self.recall(&location);
                    }
                    return;
                }
                Err(e) => editor.error = e.to_string(),
            }
        }
        self.locations = Some(editor);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_ranges_recall_transport_and_marker_history() -> Result<()> {
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        studio.end = 48000;
        studio.cursor = 120;
        studio.drop_marker();
        let mut editor = Editor {
            draft: studio.doc.as_ref().unwrap().locations.clone(),
            error: String::new(),
        };
        editor.insert(1000, Some(4000));
        let range = editor.draft[1].clone();
        studio.commit_locations(editor.draft)?;
        studio.recall(&range);
        assert_eq!(studio.cursor, 1000);
        assert_eq!(studio.cycle.active(), Some(1000..4000));
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref().unwrap().locations.len(), 1);
        studio.run(Action::Undo(true))?;
        assert_eq!(studio.doc.as_ref().unwrap().locations[1], range);
        Ok(())
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    #[test]
    fn marker_inside_fader_drag_keeps_history_chronological() -> Result<()> {
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        let initial = studio.doc.clone();
        studio.mix_before = studio.doc.clone();
        studio.doc.as_mut().unwrap().tracks[0].gain = 0.5;
        studio.drop_marker();
        assert!(studio.mix_before.is_none());
        studio.mix_before = studio.doc.clone();
        studio.doc.as_mut().unwrap().tracks[0].gain = 0.25;
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc.as_ref().unwrap().tracks[0].gain, 0.5);
        assert_eq!(studio.doc.as_ref().unwrap().locations.len(), 1);
        studio.run(Action::Undo(false))?;
        assert!(studio.doc.as_ref().unwrap().locations.is_empty());
        assert_eq!(studio.doc.as_ref().unwrap().tracks[0].gain, 0.5);
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc, initial);
        Ok(())
    }
}
