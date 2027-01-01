//! The dialogs that rename tracks, and the keys that switch groups.
use super::*;
use brotools_engine::{BatchRename, SortBy, Spot};
use egui::{DragValue, Key, Modifiers, TextEdit};
use std::collections::{BTreeMap, BTreeSet};

/// Names and comments as they are typed, for every track that was visited.
pub(super) struct Naming {
    at: usize,
    typed: BTreeMap<usize, (String, String)>,
    fresh: bool,
}
impl Naming {
    pub fn new(doc: &Session, at: usize) -> Self {
        let mut new = Self {
            at,
            typed: BTreeMap::new(),
            fresh: true,
        };
        new.go(doc, at);
        new
    }
    /// Return went to the dialog and left the field.
    pub fn again(&mut self) {
        self.fresh = true;
    }
    fn go(&mut self, doc: &Session, at: usize) {
        (self.at, self.fresh) = (at, true);
        if let Some(t) = doc.tracks.get(at) {
            let own = || (t.name.clone(), t.props.comments.clone());
            self.typed.entry(at).or_insert_with(own);
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui, doc: &Session, ok: &mut bool, done: &mut bool) {
        let before = (0..self.at).rev().find(|&i| board::seen(doc, i));
        let after = (self.at + 1..doc.tracks.len()).find(|&i| board::seen(doc, i));
        let hit = |keys: [Key; 2]| {
            let mut hit = |key| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
            keys.into_iter().any(&mut hit)
        };
        let mut back = hit([Key::ArrowUp, Key::ArrowLeft]);
        let mut on = hit([Key::ArrowDown, Key::ArrowRight]);
        // Shift+Enter is a new line in the comments.
        *ok &= !ui.input(|i| i.modifiers.shift);
        ui.set_width(320.);
        ui.heading("Track Name");
        if let Some((name, comments)) = self.typed.get_mut(&self.at) {
            ui.label("Name the track:");
            let edit = ui.add(
                TextEdit::singleline(name)
                    .id_salt(("name", self.at))
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.fresh) {
                edit.request_focus();
            }
            ui.label("Comments:");
            let lines = egui::KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter);
            ui.add(
                TextEdit::multiline(comments)
                    .id_salt(("comments", self.at))
                    .desired_width(f32::INFINITY)
                    .desired_rows(4)
                    .return_key(lines),
            );
        }
        ui.horizontal(|ui| {
            let button = |ui: &mut egui::Ui, on: bool, name| {
                ui.add_enabled(on, egui::Button::new(name)).clicked()
            };
            back |= button(ui, before.is_some(), "Previous");
            on |= button(ui, after.is_some(), "Next");
        });
        dialogs::buttons(ui, "OK", ok, done);
        if let Some(to) = before.filter(|_| back).or(after.filter(|_| on)) {
            self.go(doc, to);
        }
    }
}

/// Of the text fields for a batch.
const WIDE: egui::Vec2 = vec2(230., 18.);
fn optional(ui: &mut egui::Ui, name: &str, text: &mut Option<String>) {
    let mut on = text.is_some();
    if ui.checkbox(&mut on, name).changed() {
        *text = on.then(String::new);
    }
    let mut none = String::new();
    let edit = TextEdit::singleline(text.as_mut().unwrap_or(&mut none));
    ui.add_enabled_ui(on, |ui| ui.add_sized(WIDE, edit));
}
pub(super) type Rule = (BatchRename, Option<bool>);
pub(super) type Slots = [Option<Rule>; 8];
/// The same dialog for tracks and for clips. Those have an `order` to be numbered in: that of
/// the timeline, or of the list.
pub(super) fn batch(
    ui: &mut egui::Ui,
    how: &mut BatchRename,
    mut order: Option<&mut bool>,
    slots: &Slots,
    save: &mut Option<(usize, Rule)>,
    ok: &mut bool,
    done: &mut bool,
) {
    ui.input_mut(|i| {
        for (key, on) in [
            (Key::R, &mut how.replace.on),
            (Key::T, &mut how.shorten.on),
            (Key::D, &mut how.extend.on),
            (Key::N, &mut how.numbers.on),
        ] {
            *on ^= i.consume_key(Modifiers::COMMAND, key);
        }
    });
    ui.set_width(420.);
    if order.is_none() {
        ui.heading("Batch Track Rename");
    }
    ui.horizontal(|ui| {
        ui.menu_button("Load Preset", |ui| {
            for (i, slot) in slots.iter().enumerate() {
                if ui
                    .add_enabled(
                        slot.is_some(),
                        egui::Button::new(format!("Preset {}", i + 1)),
                    )
                    .clicked()
                    && let Some((rule, timeline)) = slot
                {
                    how.clone_from(rule);
                    if let (Some(to), Some(from)) = (order.as_deref_mut(), timeline) {
                        *to = *from;
                    }
                    ui.close();
                }
            }
        });
        ui.menu_button("Save Preset", |ui| {
            for (i, slot) in slots.iter().enumerate() {
                let verb = if slot.is_some() { "Replace" } else { "Save" };
                if ui.button(format!("{verb} Preset {}", i + 1)).clicked() {
                    *save = Some((i, (how.clone(), order.as_deref().copied())));
                    ui.close();
                }
            }
        });
    });
    let r = &mut how.replace;
    ui.checkbox(&mut r.on, "Replace");
    ui.add_enabled_ui(r.on, |ui| {
        egui::Grid::new("replace").show(ui, |ui| {
            ui.label("Find:");
            ui.add_enabled_ui(!r.clear, |ui| {
                ui.add_sized(WIDE, TextEdit::singleline(&mut r.find))
            });
            ui.end_row();
            ui.label("Replace:");
            ui.add_sized(WIDE, TextEdit::singleline(&mut r.with));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut r.clear, "Clear Existing Name");
            let regex = egui::Checkbox::new(&mut r.regex, "Regular Expressions");
            ui.add_enabled(!r.clear, regex);
        });
    });
    ui.separator();
    let s = &mut how.shorten;
    ui.checkbox(&mut s.on, "Trim");
    ui.add_enabled_ui(s.on, |ui| {
        ui.add_enabled_ui(!s.range, |ui| {
            ui.horizontal(|ui| {
                ui.label("From Beginning:");
                ui.add(DragValue::new(&mut s.start).range(0..=999));
                ui.label("From End:");
                ui.add(DragValue::new(&mut s.end).range(0..=999));
            });
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.range, "Range");
            ui.add_enabled_ui(s.range, |ui| {
                ui.label("From:");
                ui.add(DragValue::new(&mut s.from).range(1..=999));
                ui.label("To:");
                ui.add(DragValue::new(&mut s.to).range(1..=999));
            });
        });
        ui.add_enabled_ui(s.range, |ui| {
            ui.horizontal(|ui| {
                skin::radio_value(ui, &mut s.from_end, false, "Count From Beginning");
                skin::radio_value(ui, &mut s.from_end, true, "Count From End");
            });
        });
    });
    ui.separator();
    let e = &mut how.extend;
    ui.checkbox(&mut e.on, "Add");
    ui.add_enabled_ui(e.on, |ui| {
        egui::Grid::new("add").show(ui, |ui| {
            optional(ui, "Prefix:", &mut e.prefix);
            ui.end_row();
            optional(ui, "Insert:", &mut e.insert);
            ui.label("At Index:");
            let index = DragValue::new(&mut e.at).range(0..=999);
            ui.add_enabled(e.insert.is_some(), index);
            ui.end_row();
            optional(ui, "Suffix:", &mut e.suffix);
            ui.end_row();
        });
    });
    ui.separator();
    let n = &mut how.numbers;
    ui.checkbox(&mut n.on, "Numbering");
    ui.add_enabled_ui(n.on, |ui| {
        ui.horizontal(|ui| {
            ui.label("Position:");
            skin::radio_value(ui, &mut n.spot, Spot::Beginning, "Beginning");
            skin::radio_value(ui, &mut n.spot, Spot::End, "End");
            skin::radio_value(ui, &mut n.spot, Spot::Index, "At Index");
            let index = DragValue::new(&mut n.at).range(0..=999);
            ui.add_enabled(n.spot == Spot::Index, index);
        });
        ui.horizontal(|ui| {
            let first = u32::from(n.letters);
            ui.label("Starting Number:");
            ui.add(DragValue::new(&mut n.start).range(first..=99_999));
            ui.label("Number of Places:");
            let places = DragValue::new(&mut n.places).range(1..=9);
            ui.add_enabled(!n.letters, places);
            ui.label("Increment:");
            ui.add(DragValue::new(&mut n.step).range(1..=999));
        });
        ui.horizontal(|ui| {
            let mut on = n.between.is_some();
            if ui.checkbox(&mut on, "Separate With:").changed() {
                n.between = on.then_some(' ');
            }
            let mut text = n.between.map(String::from).unwrap_or_default();
            let edit = TextEdit::singleline(&mut text).desired_width(20.);
            if ui.add_enabled(on, edit).changed() {
                n.between = text.chars().last().or(Some(' '));
            }
            ui.checkbox(&mut n.letters, "Use A..Z");
        });
    });
    if let Some(timeline) = order {
        ui.separator();
        ui.label("Process Order");
        skin::radio_value(
            ui,
            timeline,
            true,
            "Timeline Order (Left to Right, Top to Bottom)",
        );
        skin::radio_value(ui, timeline, false, "Clip List Sort Order");
    }
    dialogs::buttons(ui, "OK", ok, done);
}

impl Studio {
    pub(super) fn put_names(&mut self, naming: &Naming) -> Result<()> {
        self.arrange("Renamed", |d| {
            let mut names = BTreeMap::new();
            for (&i, (name, comments)) in &naming.typed {
                let track = d.tracks.get_mut(i).ok_or("this track is gone")?;
                track.props.comments.clone_from(comments);
                // Only what was typed counts, so an old name can stay.
                if track.name != *name {
                    names.insert(i, name.clone());
                }
            }
            d.rename_tracks(&names)
        })
    }
    pub(super) fn put_batch(&mut self, chosen: &BTreeSet<usize>, how: &BatchRename) -> Result<()> {
        self.arrange("Renamed", |d| d.batch_rename_tracks(chosen, how))
    }
    pub(super) fn sort_tracks(&mut self, by: SortBy) -> Result<()> {
        let chosen = self.chosen();
        self.rework("Sorted the tracks", |d, _, _| {
            let places = d.sort_tracks(by)?;
            Ok(chosen.iter().map(|&i| places[i]).collect())
        })
    }
    /// Letters switch groups and do nothing else, as they stand in the list:
    /// the ones past the first 26 have a number ahead.
    pub(super) fn group_keys(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.board.forget_typed(now);
        let bank = &mut self.board.typed;
        let mut ids = Vec::new();
        ctx.input_mut(|i| {
            let mut held = false;
            i.events.retain(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } => {
                    held = *repeat;
                    if !modifiers.is_none() {
                        return true;
                    }
                    let number = match key {
                        Key::Num2 => "2",
                        Key::Num3 => "3",
                        Key::Num4 => "4",
                        _ => "",
                    };
                    if !number.is_empty() {
                        if !held {
                            *bank = (number.into(), now);
                        }
                        return false;
                    }
                    let Some(letter) = letter(*key) else {
                        return true;
                    };
                    if !held {
                        let ahead = bank.0.parse::<u8>().map_or(0, |n| (n - 1) * 26);
                        ids.push(ahead + letter);
                        bank.0.clear();
                    }
                    false
                }
                // The group of all tracks has no letter of its own. Its text
                // follows the key that was pressed for it.
                egui::Event::Text(text) if text == "!" => {
                    if !held {
                        ids.push(0);
                    }
                    false
                }
                _ => true,
            });
        });
        for id in ids {
            if self.doc.as_ref().is_some_and(|d| d.group(id).is_some()) {
                self.track_do(board::Do::Group(groups::Act::Toggle(id)));
            }
        }
    }
}
/// The number of the group that a key stands for.
fn letter(key: Key) -> Option<u8> {
    let name = key.name().as_bytes();
    match name {
        [c @ b'A'..=b'Z'] => Some(c - b'A' + 1),
        _ => None,
    }
}
