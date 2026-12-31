//! Sample-based memory locations independent of source media and tempo events.
use super::*;
use brotools_engine::Location;
use std::collections::BTreeSet;

pub(super) struct Editor {
    draft: Vec<Location>,
    error: String,
    /// What was typed last is no place. It is told before anything is saved.
    typed: String,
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
                typed: String::new(),
            });
        }
    }
    pub(super) fn drop_marker(&mut self) {
        let Some(doc) = &self.doc else { return };
        let mut editor = Editor {
            draft: doc.locations.clone(),
            error: String::new(),
            typed: String::new(),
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
        let empty = blank();
        let bars = rulers::Bars::new(self.doc.as_ref().unwrap_or(&empty), &self.score);
        let units = self.units;
        let show = |at| rulers::show(units, at, &bars);
        let speed = match units {
            rulers::Units::Samples => 1.,
            _ => f64::from(bars.rate()) / 1000.,
        };
        let field = |ui: &mut egui::Ui, at: &mut u64, typed: &mut String| {
            let read = |text: &str| rulers::read(units, text, &bars);
            times::place_field(ui, at, speed, show, read, typed);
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
            ui.label("End is exclusive · Go saves changes and recalls the location");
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
                                field(ui, &mut l.start, &mut editor.typed);
                                if let Some(end) = &mut l.end {
                                    ui.label("End");
                                    field(ui, end, &mut editor.typed);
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
                            ui.monospace(show(cue.frame));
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
                let told = match editor.typed.is_empty() {
                    true => &editor.error,
                    false => &editor.typed,
                };
                ui.colored_label(C::LIGHT_RED, told);
            });
        });
        if cancel {
            return;
        }
        if apply && !editor.typed.is_empty() {
            editor.error = std::mem::take(&mut editor.typed);
        } else if apply {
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
            typed: String::new(),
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
    /// What a frame of both windows writes, and where.
    fn words(
        studio: &mut Studio,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        fn texts(shape: egui::Shape, all: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Vec(own) => own.into_iter().for_each(|s| texts(s, all)),
                egui::Shape::Text(t) => {
                    let at = t.pos + t.galley.rect.center().to_vec2();
                    all.push((t.galley.job.text.clone(), at));
                }
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1_200., 600.))),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            studio.location_editor(ctx);
            studio.edit_tempo(ctx);
        });
        let mut all = vec![];
        for s in out.shapes {
            texts(s.shape, &mut all);
        }
        all
    }
    fn click(studio: &mut Studio, ctx: &egui::Context, on: &str) {
        words(studio, ctx, vec![]);
        let all = words(studio, ctx, vec![]);
        let found = all.iter().find(|w| w.0 == on);
        let pos = found.unwrap_or_else(|| panic!("no {on} in {all:?}")).1;
        words(studio, ctx, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let button = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            words(studio, ctx, vec![button]);
        }
        words(studio, ctx, vec![]);
    }
    #[test]
    fn places_are_in_the_main_time_scale_and_keep_what_nobody_edits() -> Result<()> {
        use rulers::Units;
        let ctx = egui::Context::default();
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        let mut doc = studio.doc.clone().unwrap();
        doc.set_tempo(961, Some(400_000))?;
        doc.locations = vec![Location {
            number: 1,
            start: 24_001,
            end: Some(96_007),
            name: "Verse".into(),
            comments: String::new(),
        }];
        studio.refresh(doc.clone(), studio.path.clone(), Default::default())?;
        for (units, typed, start) in [
            (Units::Minutes, "0:00.250", 12_000),
            (Units::Samples, "777", 777),
            (Units::Timecode, "00:00:00:10", 16_000),
            (Units::Bars, "1|1|480", 12_000),
        ] {
            studio.units = units;
            studio.refresh(doc.clone(), studio.path.clone(), Default::default())?;
            let bars = |s: &Studio, at| rulers::show(units, at, &rulers::Bars::new(&doc, &s.score));
            let (from, to) = (bars(&studio, 24_001), bars(&studio, 96_007));
            // Going into both fields and out again changes nothing.
            studio.open_locations();
            click(&mut studio, &ctx, &from);
            click(&mut studio, &ctx, &to);
            click(&mut studio, &ctx, "Apply");
            assert!(studio.locations.is_none());
            assert_eq!(studio.doc.as_ref().unwrap().locations, doc.locations);
            // What is no place is not saved, and what is one leaves the other.
            studio.open_locations();
            click(&mut studio, &ctx, &from);
            words(&mut studio, &ctx, vec![egui::Event::Text("x".into())]);
            click(&mut studio, &ctx, "Apply");
            assert!(studio.locations.is_some(), "{units:?}");
            click(&mut studio, &ctx, &from);
            words(&mut studio, &ctx, vec![egui::Event::Text(typed.into())]);
            click(&mut studio, &ctx, "Apply");
            let own = &studio.doc.as_ref().unwrap().locations[0];
            assert_eq!((own.start, own.end), (start, Some(96_007)), "{units:?}");
            // The tempo event keeps its tick as well.
            studio.open_tempo();
            studio.tempo.as_mut().unwrap().place(961);
            let bars = rulers::Bars::new(&doc, &studio.score);
            let place = event_rows::show_place(units, 961, &bars);
            click(&mut studio, &ctx, &place);
            click(&mut studio, &ctx, "Remove tempo");
            assert!(studio.tempo.is_none());
            assert_eq!(studio.score.tempo_events().len(), 1, "{units:?}");
        }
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
