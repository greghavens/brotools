//! Session Search. Capture the choices once on opening, while the modal owns input.
use super::*;
use brotools_engine::{Row, audiosuite::suits, plugins::CATALOG};
use egui::Key;

enum Target {
    Run(fn(&mut Studio)),
    Action(Box<Action>),
    Edit(Box<edit_menus::Do>),
    Board(board::Do),
    Track(usize),
    Clip(Box<Row>),
    Location(u32),
    Group(u8),
    Effect(audiosuite::Choice),
}
struct Entry {
    label: String,
    folded: String,
    target: Target,
}
#[derive(Default)]
pub(super) struct Search {
    entries: Option<Vec<Entry>>,
    query: String,
    selected: usize,
}
fn entries(studio: &Studio, ctx: &egui::Context) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut add = |kind: &str, name: &str, target| {
        let label = format!("{kind}  ·  {name}");
        out.push(Entry {
            folded: label.to_lowercase(),
            label,
            target,
        });
    };
    for row in key_table::ALL.iter() {
        if let Some(run) = row.run
            && row.name != "Session Search"
        {
            add(row.place, row.name, Target::Run(run));
        }
    }
    if let Some(doc) = &studio.doc {
        let name_for = |held: egui::Modifiers, key| {
            let chord = key_table::Chord::new(
                egui::Modifiers {
                    mac_cmd: held.command && held.ctrl,
                    ..held
                },
                key,
            );
            key_table::ALL.iter().find(|r| {
                r.chord == Some(chord) && r.run.is_none() && !r.name.ends_with("second key")
            })
        };
        for (m, k, act, _) in board::track_keys() {
            if let Some(r) = name_for(m, k) {
                add(r.place, r.name, Target::Board(act));
            }
        }
        for (m, k, act) in edit_menus::edit_keys().0 {
            if let Some(r) = name_for(m, k) {
                add(r.place, r.name, Target::Edit(Box::new(act)));
            }
        }
        for (name, act) in [
            ("Undo", Action::Undo(false)),
            ("Redo", Action::Undo(true)),
            ("Play", Action::Play),
            ("Stop", Action::Stop),
            ("Pause", Action::Pause),
            ("Save", Action::Save(false)),
            ("Save As", Action::Save(true)),
            ("Bounce Mix", Action::Bounce),
        ] {
            add("Command", name, Target::Action(Box::new(act)));
        }
        for (i, track) in doc.tracks.iter().enumerate() {
            add(
                "Track",
                &format!("{}  ({})", track.name, i + 1),
                Target::Track(i),
            );
        }
        for (row, _) in doc.clip_list() {
            let name = row.name.clone();
            add("Clip", &name, Target::Clip(Box::new(row)));
        }
        for m in &doc.locations {
            add(
                "Memory Location",
                &format!("{}  ({})", m.name, m.number),
                Target::Location(m.number),
            );
        }
        for g in &doc.grouping.groups {
            add("Group", &g.name, Target::Group(g.id));
        }
        for spec in CATALOG.iter().filter(|s| suits(s)) {
            add("AudioSuite", spec.name, Target::Effect(spec.into()));
        }
        for (name, insert) in hosts::searchable_effects(ctx) {
            add(
                "AudioSuite",
                &name,
                Target::Effect(audiosuite::Choice::Other(Box::new(insert))),
            );
        }
    }
    out
}
impl Studio {
    pub(super) fn open_search(&mut self) {
        if !self.dialog_open() {
            self.search = Some(Search::default());
        }
    }
    pub(super) fn show_search(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.search.take() else {
            return;
        };
        let rows = state.entries.get_or_insert_with(|| entries(self, ctx));
        let mut picked = None;
        let cancel = ctx.input(|i| i.key_pressed(Key::Escape));
        let accept = ctx.input(|i| i.key_pressed(Key::Enter));
        let modal = egui::Modal::new("Session Search".into()).show(ctx, |ui| {
            ui.set_width(430.);
            ui.heading("Session Search");
            let edit =
                ui.add(egui::TextEdit::singleline(&mut state.query).desired_width(f32::INFINITY));
            edit.request_focus();
            if edit.changed() {
                state.selected = 0;
            }
            let query = state.query.to_lowercase();
            let words = query.split_whitespace().collect::<Vec<_>>();
            let matches = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| words.iter().all(|word| row.folded.contains(*word)))
                .collect::<Vec<_>>();
            if matches.is_empty() {
                ui.weak("No matches");
                return;
            }
            let delta = ui.input(|i| {
                i.key_pressed(Key::ArrowDown) as isize - i.key_pressed(Key::ArrowUp) as isize
            });
            state.selected = state
                .selected
                .saturating_add_signed(delta)
                .min(matches.len() - 1);
            if accept {
                picked = Some(matches[state.selected].0);
            }
            let height = ui.spacing().interact_size.y;
            let mut scroll = egui::ScrollArea::vertical().max_height(310.);
            if delta != 0 || edit.changed() {
                scroll = scroll.vertical_scroll_offset(
                    (state.selected.saturating_sub(6) as f32)
                        * (height + ui.spacing().item_spacing.y),
                );
            }
            scroll.show_rows(ui, height, matches.len(), |ui, range| {
                for n in range {
                    let (idx, row) = matches[n];
                    if ui
                        .add(egui::Button::selectable(n == state.selected, &row.label).truncate())
                        .clicked()
                    {
                        picked = Some(idx);
                    }
                }
            });
        });
        if cancel || modal.backdrop_response.clicked() {
            return;
        }
        let Some(at) = picked else {
            self.search = Some(state);
            return;
        };
        match rows.swap_remove(at).target {
            Target::Run(run) => run(self),
            Target::Edit(act) => self.perform(*act),
            Target::Board(act) => self.track_do(act),
            Target::Action(act) => self.action(*act),
            Target::Track(i) => {
                self.choose([i].into());
                self.reveal = Some(i);
            }
            Target::Clip(row) => self.search_clip(&row),
            Target::Location(number) => self.press_location(number, memory::Press::Recall),
            Target::Group(id) => {
                if let Err(error) = self.group_act(groups::Act::Toggle(id)) {
                    self.status = error.to_string();
                }
            }
            Target::Effect(effect) => self.open_audiosuite(effect),
        }
    }
}
