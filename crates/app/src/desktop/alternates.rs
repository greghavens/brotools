//! A modal keeps the guide and the selected alternate stable until confirmation.
use super::*;
use brotools_engine::{MatchCriteria, MatchTime};

#[derive(Default)]
pub(super) struct Matches {
    dialog: Option<Dialog>,
}

struct Dialog {
    target: (usize, usize),
    member: Option<String>,
    linked: bool,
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
    fn alternate_target(&self) -> Result<(usize, usize)> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let target = self.selection.ok_or("select a clip")?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if self.ranged() || self.work()?.clips != doc.whole_clips(&[target].into())? {
            return Err("select a whole clip without additional edit tracks".into());
        }
        Ok(target)
    }
    fn list_alternates(&self, rules: MatchCriteria) -> Result<Dialog> {
        let target = self.alternate_target()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let found = doc.matching_alternates(target, rules)?;
        let rows = found
            .iter()
            .map(|m| {
                let source = m.track.unwrap_or("Clip List");
                let name = m.clip.listed_name();
                let other = m.partner().map_or_else(String::new, |p| {
                    format!(
                        " + {} on {}",
                        p.clip.listed_name(),
                        p.track.unwrap_or_default()
                    )
                });
                let start = m.start.map_or("unstamped".to_string(), |s| s.to_string());
                let rating = m
                    .clip
                    .props
                    .rating
                    .map_or(String::new(), |n| format!(" · {n}/5"));
                format!(
                    "{name} · {source}{other} · {start} · {} samples{rating}",
                    m.clip.frames
                )
            })
            .collect();
        let guide = &doc.tracks[target.0].clips[target.1];
        let member = (!guide.props.groups.is_empty()).then(|| {
            format!(
                "{} on {} at sample {}",
                guide.listed_name(),
                doc.tracks[target.0].name,
                guide.start
            )
        });
        Ok(Dialog {
            member,
            linked: doc.tracks[target.0].take.is_some_and(|p| p.side != 0),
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
        self.catch_up();
        self.commit_pending_mix();
        if dialog.revision != self.edits || dialog.target != self.alternate_target()? {
            return Err("the selected clip changed. Search again".into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (t, c) = dialog.target;
        let guide = doc.tracks[t].clips[c].clone();
        let found = doc.matching_alternates(dialog.target, self.preferences.match_rules)?;
        let choice = found.get(index).ok_or("choose a matching take")?;
        if dialog.linked {
            let pair = choice.linked_replacements(&self.path)?;
            let before = doc.clone();
            let mut session = before.clone();
            for (track, next) in pair {
                let old = &mut session.tracks[track].clips[c];
                // The engine validates every member, rejects loops and
                // rebases both group histories before either side changes.
                if old.props.groups.is_empty() {
                    edits::may_change(old, &next, false)?;
                } else if old.props.lock.edit || old.props.lock.time {
                    return Err("unlock both sides of the group member".into());
                }
                *old = next;
            }
            self.refresh(session, self.path.clone(), self.pool.clone())?;
            self.history.record(before);
            self.pick_clip(t, c);
            self.status = "Replaced both sides with a linked alternate take".into();
            return Ok(());
        }
        let next = choice.replacement(&self.path)?;
        if !guide.props.groups.is_empty() {
            // matching_alternates has checked all members. A replacement has
            // the same extent and carries the group's rebased source anchors.
            if guide.props.lock.edit || guide.props.lock.time {
                return Err("unlock the selected clip".into());
            }
            let before = doc.clone();
            let mut session = before.clone();
            session.tracks[t].clips[c] = next;
            self.refresh(session, self.path.clone(), self.pool.clone())?;
            self.history.record(before);
            self.pick_clip(t, c);
            self.status = "Replaced group member with alternate take".into();
            return Ok(());
        }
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
            if dialog.linked{ui.label("Both linked sides will be replaced with equal-length takes.");}
            if let Some(name)=&dialog.member{
                let subject=if dialog.linked {"the linked pair containing"}else{"only"};
                ui.label(format!("Replace {subject} {name}. Group members require equal-length takes."));
            }
            if let Some(saved) =
                preferences::preset_files(ui, "Match Alternates", || rules, &mut self.status)
            {
                rules = saved;
            }
            if ui.button("Reset Criteria").clicked() {
                rules = MatchCriteria::default();
            }

            ui.label("Every checked criterion must match.");
            ui.checkbox(&mut rules.recorded,"Same recording track ID");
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
                "MIDI takes must have the same length in ticks and follow the tempo at their destination. Audio crossfades keep the guide fades and require equal lengths. Shorter audio takes can leave a gap.",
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
    let mut grouped = before.clone();
    let original = grouped.tracks[0].clips[0].clone();
    let mut neighbor = original.clone();
    neighbor.start += original.frames;
    grouped.tracks[0].clips.push(neighbor);
    grouped.group_clips(&[0].into(), 0..original.frames * 2, Some("Scene"))?;
    s.refresh(grouped.clone(), s.path.clone(), s.pool.clone())?;
    s.pick_clip(0, 0);
    let dialog = s.list_alternates(Default::default())?;
    assert!(dialog.member.is_some());
    assert_eq!(dialog.rows.len(), 1);
    let steps = s.history.done();
    s.choose_alternate(&dialog, 0)?;
    let replaced = s.doc.as_ref().unwrap();
    assert_eq!(
        replaced.tracks[0].clips[0].media,
        before.tracks[1].clips[0].media
    );
    assert_eq!(replaced.tracks[0].clips[1], grouped.tracks[0].clips[1]);
    assert_eq!(replaced.whole_clips(&[(0, 0)].into())?.len(), 2);
    assert_eq!(s.history.done(), steps + 1);
    s.run(Action::Undo(false))?;
    assert_eq!(s.doc.as_ref(), Some(&grouped));
    let mut linked = before.clone();
    for (i, side) in [(0, 1), (1, 2)] {
        linked.tracks[i].take = Some(brotools_engine::Take {
            group: 12,
            lane: 0,
            side,
        });
        let mut alternate = linked.tracks[i].clips[0].clone();
        alternate.start += alternate.frames;
        alternate.props.name = Some(format!("Other {side}"));
        linked.tracks[i].clips.push(alternate);
    }
    s.refresh(linked.clone(), s.path.clone(), s.pool.clone())?;
    let before = s.doc.clone();
    s.pick_clip(1, 0);
    s.preferences.match_rules.time = MatchTime::Any;
    let dialog = s.list_alternates(s.preferences.match_rules)?;
    assert!(dialog.linked);
    assert_eq!(dialog.rows.len(), 1);
    let steps = s.history.done();
    s.choose_alternate(&dialog, 0)?;
    let now = s.doc.as_ref().unwrap();
    for t in 0..2 {
        assert_eq!(
            now.tracks[t].clips[0].props.name,
            linked.tracks[t].clips[1].props.name
        );
        assert_eq!(now.tracks[t].clips[1], linked.tracks[t].clips[1]);
    }
    assert_eq!(s.history.done(), steps + 1);
    s.run(Action::Undo(false))?;
    assert_eq!(s.doc, before);
    let length = linked.tracks[0].clips[0].frames;
    linked.group_clips(&[0].into(), 0..length, Some("Outer"))?;
    linked.group_clips(&[1].into(), 0..length, Some("Scene"))?;
    s.refresh(linked, s.path.clone(), s.pool.clone())?;
    let grouped = s.doc.clone().unwrap();
    s.pick_clip(1, 0);
    let dialog = s.list_alternates(s.preferences.match_rules)?;
    assert!(dialog.linked && dialog.member.is_some());
    assert_eq!(dialog.rows.len(), 1);
    let steps = s.history.done();
    s.choose_alternate(&dialog, 0)?;
    let now = s.doc.as_ref().unwrap();
    for t in [0, 1] {
        assert_eq!(
            now.tracks[t].clips[0].props.name,
            grouped.tracks[t].clips[1].props.name
        );
        assert_eq!(
            now.tracks[t].clips[0].props.groups,
            grouped.tracks[t].clips[0].props.groups
        );
        assert_eq!(now.tracks[t].clips[1], grouped.tracks[t].clips[1]);
    }
    assert_eq!(s.history.done(), steps + 1);
    s.run(Action::Undo(false))?;
    assert_eq!(s.doc, Some(grouped));
    Ok(())
}
