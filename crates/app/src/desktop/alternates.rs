//! A modal keeps the guide and the selected alternate stable until confirmation.
use super::*;
use brotools_engine::{MatchCriteria, MatchTime};

#[derive(Default)]
pub(super) struct Matches {
    dialog: Option<Dialog>,
}

struct Dialog {
    target: (usize, usize),
    revision: u64,
    rows: Vec<String>,
    selected: Option<usize>,
}

impl Matches {
    pub(super) fn open(&self) -> bool {
        self.dialog.is_some()
    }
}

impl Studio {
    fn list_alternates(&self, rules: MatchCriteria) -> Result<Dialog> {
        let target = self.one_guide()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let found = doc.matching_alternates(target, rules)?;
        let rows = found
            .iter()
            .map(|m| {
                let source = m.track.unwrap_or("Clip List");
                let name = m.clip.listed_name();
                let start = m.start.map_or("unstamped".to_string(), |s| s.to_string());
                let rating = m
                    .clip
                    .props
                    .rating
                    .map_or(String::new(), |n| format!(" · {n}/5"));
                format!(
                    "{name} · {source} · {start} · {} samples{rating}",
                    m.clip.frames
                )
            })
            .collect();
        Ok(Dialog {
            target,
            revision: self.edits,
            rows,
            selected: None,
        })
    }

    pub(super) fn ask_alternates(&mut self) {
        self.catch_up();
        self.commit_pending_mix();
        match self.list_alternates(self.preferences.match_rules) {
            Ok(dialog) => self.alternates.dialog = Some(dialog),
            Err(e) => self.status = format!("Error · {e}"),
        }
    }

    fn choose_alternate(&mut self, dialog: &Dialog, index: usize) -> Result<()> {
        if dialog.revision != self.edits || dialog.target != self.one_guide()? {
            return Err("the selected clip changed. Search again".into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (t, c) = dialog.target;
        let guide = doc.tracks[t].clips[c].clone();
        let found = doc.matching_alternates(dialog.target, self.preferences.match_rules)?;
        let choice = found.get(index).ok_or("choose a matching take")?;
        let next = choice.replacement(&self.path)?;
        self.exchange_clip(
            dialog.target,
            &guide,
            next,
            "Replaced clip with alternate take",
        )
    }

    pub(super) fn alternate_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.alternates.dialog.take() else {
            return;
        };
        if dialog.revision != self.edits || self.selection != Some(dialog.target) {
            self.status = "The selected clip changed. Search again.".into();
            return;
        }
        let mut rules = self.preferences.match_rules;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut replace = false;
        egui::Modal::new("matching-alternates".into()).show(ctx, |ui| {
            ui.set_width(510.);
            ui.heading("Match Alternates");
            if let Some(saved) =
                preferences::preset_files(ui, "Match Alternates", || rules, &mut self.status)
            {
                rules = saved;
            }
            if ui.button("Reset Criteria").clicked() {
                rules = MatchCriteria::default();
            }

            ui.label("Every checked criterion must match.");
            ui.checkbox(&mut rules.family, "Same track or one of its playlists");
            ui.checkbox(
                &mut rules.name,
                "Track or playlist name matches the clip root",
            );
            ui.checkbox(&mut rules.rating, "Same clip rating");
            ui.separator();
            ui.label("Compare times with the selected clip");
            ui.horizontal_wrapped(|ui| {
                for (rule, label) in [
                    (MatchTime::Overlap, "Overlaps"),
                    (MatchTime::Start, "Clip Start"),
                    (MatchTime::StartEnd, "Clip Start and End"),
                    (MatchTime::Within, "Within Selection"),
                    (MatchTime::Any, "None"),
                ] {
                    ui.radio_value(&mut rules.time, rule, label);
                }
            });
            ui.separator();
            ui.label(format!(
                "{} matches · clip, source, start and length",
                dialog.rows.len()
            ));
            let height = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().max_height(230.).show_rows(
                ui,
                height,
                dialog.rows.len(),
                |ui, rows| {
                    for i in rows {
                        ui.selectable_value(&mut dialog.selected, Some(i), &dialog.rows[i]);
                    }
                },
            );
            ui.label(
                "Replace the whole selected clip at its start. The alternate keeps its own \
                 length, gain, fades and effects. A shorter take can leave a gap.",
            );
            ui.horizontal(|ui| {
                cancel |= ui.button("Cancel").clicked();
                let ready = dialog.selected.is_some() && rules == self.preferences.match_rules;
                replace = ui
                    .add_enabled(ready, egui::Button::new("Replace Clip"))
                    .clicked();
            });
        });
        if cancel {
            return;
        }
        if self.preferences.match_rules != rules {
            self.keep_match_rules(rules);
            self.ask_alternates();
            ctx.request_repaint();
        } else if replace && let Some(i) = dialog.selected {
            if let Err(e) = self.choose_alternate(&dialog, i) {
                self.status = format!("Error · {e}");
            }
        } else {
            self.alternates.dialog = Some(dialog)
        }
    }
}

#[test]
fn choose_a_matching_take_and_undo() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    let s = &mut w.studio;
    s.pick_clip(0, 0);
    let before = s.doc.as_ref().unwrap().clone();
    s.ask_alternates();
    let _ = w.ctx.run(Default::default(), |ctx| s.alternate_window(ctx));
    let dialog = s.alternates.dialog.take().ok_or("missing matches")?;
    assert_eq!(dialog.rows.len(), 1);
    s.choose_alternate(&dialog, 0)?;
    let now = s.doc.as_ref().unwrap();
    assert_eq!(
        now.tracks[0].clips[0].media,
        before.tracks[1].clips[0].media
    );
    assert_eq!(now.tracks[1].clips, before.tracks[1].clips);
    assert!(s.choose_alternate(&dialog, 0).is_err());
    s.run(Action::Undo(false))?;
    assert_eq!(s.doc.as_ref(), Some(&before));
    Ok(())
}
