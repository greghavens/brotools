//! Sample-based memory locations independent of source media and tempo events.
use super::*;
use brotools_engine::Location;
use std::collections::BTreeSet;

pub(super) struct Editor {
    draft: Vec<Location>,
    error: String,
    /// What is typed into the start and the end of each.
    typed: Vec<[Option<times::Typing>; 2]>,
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
            general: Default::default(),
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
                typed: vec![],
            });
        }
    }
    pub(super) fn drop_marker(&mut self) {
        let frame = self
            .playback
            .as_ref()
            .map_or(self.cursor, |p| p.ctrl.cursor());
        self.marker_at(frame, None);
    }
    pub(super) fn marker_at(&mut self, frame: u64, track: Option<String>) {
        let Some(doc) = &self.doc else { return };
        let mut editor = Editor {
            draft: doc.locations.clone(),
            error: String::new(),
            typed: vec![],
        };
        editor.insert(frame, None);
        if editor.draft.len() == doc.locations.len() {
            return;
        }
        if let Some(last) = editor.draft.last_mut() {
            last.general.marker_track = track;
        }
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
        let far = location.start > self.end || location.end.is_some_and(|end| end > self.end);
        if far && !location.general.timeless {
            self.status = "Location is beyond the available session length".into();
            return;
        }
        if let Err(e) = self.go_to_location(location) {
            self.status = format!("Error · {e}");
        }
    }
    pub(super) fn go_to_location(&mut self, location: &Location) -> Result<()> {
        self.recall_general(&location.general)?;
        self.memory.current = (location.number > 0).then_some(location.number);
        if location.general.timeless {
            return Ok(());
        }
        // Apart from the Timeline nothing else is chosen.
        if self.split.is_none() {
            self.picked();
        }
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
            self.place_time(location.start)?;
        }
        if let Some(split) = &mut self.split {
            split.range = location.start..location.end.unwrap_or(location.start);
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
        // Bars cannot tell places ahead of the first one apart.
        let show = |units, at| match units {
            rulers::Units::Bars if at < bars.frame(0) => format!("{at} samples"),
            _ => rulers::show(units, at, &bars),
        };
        let read = |units, text: &str| match text.strip_suffix("samples") {
            Some(at) => at.trim().parse().ok(),
            None => rulers::read(units, text, &bars),
        };
        let speed = match units {
            rulers::Units::Samples => 1.,
            _ => f64::from(bars.rate()) / 1000.,
        };
        let field = |ui: &mut egui::Ui, at: &mut u64, typed: &mut Option<times::Typing>| {
            times::place_field(ui, at, typed, (units, speed), show, read);
        };
        editor
            .typed
            .resize_with(editor.draft.len(), Default::default);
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
                    let rows = editor.draft.iter_mut().zip(&mut editor.typed);
                    for (i, (l, typed)) in rows.enumerate() {
                        ui.push_id(i, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(ACCENT, format!("#{}", l.number));
                                ui.add(egui::TextEdit::singleline(&mut l.name).desired_width(160.));
                                ui.label("Start");
                                field(ui, &mut l.start, &mut typed[0]);
                                if let Some(end) = &mut l.end {
                                    ui.label("End");
                                    field(ui, end, &mut typed[1]);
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
                            ui.monospace(event_rows::show_place(units, cue.tick, &bars));
                            if ui.button("Go").clicked() {
                                go = Some(Location {
                                    number: 0,
                                    start: cue.frame,
                                    end: None,
                                    name: cue.name.clone(),
                                    comments: String::new(),
                                    general: Default::default(),
                                });
                                apply = true;
                            }
                        });
                    }
                });
            if let Some(i) = remove {
                editor.draft.remove(i);
                editor.typed.remove(i);
            }
            ui.horizontal(|ui| {
                apply |= ui.button("Apply").clicked();
                cancel |= ui.button("Cancel").clicked();
                let wrong = editor.typed.iter().flatten().flatten().next();
                // What cannot be read has to be put right first.
                apply &= wrong.is_none();
                let told = wrong.map_or(Some(editor.error.clone()), times::Typing::told);
                ui.colored_label(C::LIGHT_RED, told.unwrap_or_default());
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
            typed: vec![],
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
        let temp = tempfile::tempdir()?;
        let legacy = temp.path().join("Legacy.brotools");
        std::fs::write(&legacy,br#"{"version":1,"sample_rate":48000,"tracks":[],"grouping":{"suspended":true,"groups":[]}}"#)?;
        let old = Session::load(&legacy)?;
        assert!(old.grouping.suspended && old.grouping.project_notes.is_empty());
        let first = temp.path().join("First.brotools");
        let next = temp.path().join("Next.brotools");
        let doc = studio.doc.as_mut().unwrap();
        doc.tracks[0].props.comments = "Track only".into();
        doc.save_new(&first)?;
        assert!(!std::fs::read_to_string(&first)?.contains("project_notes"));
        let ctx = egui::Context::default();
        studio.open_project_notes();
        let notes = "Vocal down 1 dB\nCafé ☕";
        words(&mut studio, &ctx, vec![]);
        words(&mut studio, &ctx, vec![egui::Event::Paste(notes.into())]);
        assert!(studio.notes_changed());
        click(&mut studio, &ctx, "Apply");
        assert!(studio.project_notes.is_none());
        let saved = studio.doc.as_ref().unwrap();
        assert_eq!(saved.grouping.project_notes.as_ref(), notes);
        saved.save_new(&next)?;
        studio.run(Action::Undo(false))?;
        assert!(
            studio
                .doc
                .as_ref()
                .unwrap()
                .grouping
                .project_notes
                .is_empty()
        );
        studio.run(Action::Undo(true))?;
        studio.open_project_notes();
        assert_eq!(studio.project_notes.as_deref(), Some(notes));
        studio.project_notes.as_mut().unwrap().clear();
        click(&mut studio, &ctx, "Cancel");
        assert!(studio.project_notes.is_none());
        let back = Session::load(&next)?;
        assert_eq!(back.grouping.project_notes.as_ref(), notes);
        assert_eq!(back.tracks[0].props.comments, "Track only");
        assert_eq!(
            back.grouping.project_notes,
            studio.doc.as_ref().unwrap().grouping.project_notes
        );
        assert!(Session::load(&first)?.grouping.project_notes.is_empty());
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
            studio.project_notes_dialog(ctx);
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
    fn connecting_tempos_keeps_the_events_and_undo_restores_the_clock() -> Result<()> {
        let ctx = egui::Context::default();
        let mut studio = Studio::default();
        studio.add_midi(None)?;
        let mut doc = studio.doc.clone().unwrap();
        doc.set_tempo(0, Some(1_000_000))?;
        doc.set_tempo(1920, Some(500_000))?;
        studio.refresh(doc, studio.path.clone(), Default::default())?;
        let original = studio.score.tempo_events();
        studio.open_tempo();
        click(&mut studio, &ctx, "Connect to next");
        assert!(studio.score.interpolates(), "{}", studio.status);
        assert_eq!(studio.score.tempo_at_tick(960), 666_667);
        studio.open_tempo();
        click(&mut studio, &ctx, "Hold to next");
        assert_eq!(studio.score.tempo_events(), original);
        studio.run(Action::Undo(false))?;
        assert!(studio.score.interpolates());
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.score.tempo_events(), original);
        Ok(())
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
            general: Default::default(),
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
            click(&mut studio, &ctx, "Apply");
            assert!(studio.locations.is_some(), "{units:?}");
            click(&mut studio, &ctx, "x");
            let all = egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            };
            words(&mut studio, &ctx, vec![all]);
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
