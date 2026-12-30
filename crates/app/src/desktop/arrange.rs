//! The groups of controls in a toolbar: which of them are shown, in which
//! order, and moving one with the mouse. Every user has an own arrangement.
use super::*;
use egui::Pos2;
use serde_json::{Map, Value, json};
use std::path::Path;

const FILE: &str = "toolbars.json";
/// How far the mouse goes before a press on a control becomes a move.
const FAR: f32 = 6.;

/// A group as the program knows it.
pub(super) struct Group<T: 'static> {
    pub part: T,
    /// What a saved arrangement calls it.
    pub id: &'static str,
    /// Its entry in the menu, if it can be hidden, and whether it starts shown.
    pub choice: Option<(&'static str, bool)>,
}
/// A group that the mouse has taken hold of.
#[derive(Clone, Copy, Debug)]
struct Hold {
    group: usize,
    from: Pos2,
    at: Pos2,
    moves: bool,
}
/// Where the groups are, from the corner of the toolbar.
pub(super) struct Places {
    pub list: Vec<(usize, Rect)>,
    pub high: f32,
}
#[derive(Clone)]
pub(super) struct Arrangement<T: 'static> {
    all: &'static [Group<T>],
    /// Every group there is, also the hidden ones.
    order: Vec<usize>,
    shown: Vec<bool>,
    hold: Option<Hold>,
}
impl<T: Copy + PartialEq> Arrangement<T> {
    pub fn new(all: &'static [Group<T>]) -> Self {
        Self {
            all,
            order: (0..all.len()).collect(),
            shown: all.iter().map(|g| g.choice.is_none_or(|c| c.1)).collect(),
            hold: None,
        }
    }
    pub fn part(&self, group: usize) -> T {
        self.all[group].part
    }
    #[cfg(test)]
    pub fn shows(&self, part: T) -> bool {
        let all = self.all.iter().zip(&self.shown);
        all.into_iter().any(|(g, on)| *on && g.part == part)
    }
    /// An entry of the menu. True if it was changed.
    pub fn choice(&mut self, ui: &mut egui::Ui, part: T) -> bool {
        let found = self.all.iter().position(|g| g.part == part);
        let Some((n, (name, _))) = found.and_then(|n| Some((n, self.all[n].choice?))) else {
            return false;
        };
        ui.checkbox(&mut self.shown[n], name).changed()
    }
    /// Rows of groups in so much room. `corner` is what a group at the end of
    /// the first row leaves free there.
    pub fn places(&self, room: f32, high: f32, size: impl Fn(T) -> (f32, f32)) -> Places {
        let (mut x, mut y) = (0., 0.);
        let mut list = Vec::new();
        for &n in self.order.iter().filter(|n| self.shown[**n]) {
            let (wide, corner) = size(self.part(n));
            let room = if y == 0. { room - corner } else { room };
            if x > 0. && x + wide > room {
                (x, y) = (0., y + high);
            }
            let place = Rect::from_min_size(pos2(x, y), vec2(wide, high));
            list.push((n, place));
            x += wide;
        }
        Places {
            list,
            high: y + high,
        }
    }
    /// The shown group in front of which one would go at this place, or the
    /// last of the row behind which it goes.
    fn slot(places: &Places, at: Pos2) -> Option<(usize, bool)> {
        let row = |r: &Rect| r.y_range().contains(at.y);
        let mut row = places.list.iter().filter(|p| row(&p.1)).peekable();
        row.peek()?;
        let mut last = None;
        for (n, place) in row {
            if at.x < place.center().x {
                return Some((*n, false));
            }
            last = Some((*n, true));
        }
        last
    }
    fn shift(&mut self, group: usize, (beside, behind): (usize, bool)) -> bool {
        if group == beside {
            return false;
        }
        let before = self.order.clone();
        self.order.retain(|n| *n != group);
        let at = self.order.iter().position(|n| *n == beside);
        let at = at.map_or(self.order.len(), |n| n + usize::from(behind));
        self.order.insert(at, group);
        self.order != before
    }
    /// Moves a group with Ctrl and the mouse. This comes ahead of the controls,
    /// so none of them is dragged as well. True if the order was changed.
    pub fn follow(&mut self, ui: &mut egui::Ui, area: Rect, places: &Places) -> bool {
        let events = ui.input(|i| i.events.clone());
        let mut changed = false;
        for event in events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if self.hold.is_none() && ui.is_enabled() => {
                    let ours = ui.ctx().layer_id_at(pos).is_none_or(|l| l == ui.layer_id());
                    let near = (pos - area.min).to_pos2();
                    let mut all = places.list.iter();
                    let found = all.find(|p| p.1.contains(near) && area.contains(pos));
                    self.hold = found
                        .filter(|_| ours && modifiers.command)
                        .map(|(group, _)| Hold {
                            group: *group,
                            from: pos,
                            at: pos,
                            moves: false,
                        });
                }
                egui::Event::PointerMoved(pos) => {
                    if let Some(hold) = &mut self.hold {
                        hold.at = pos;
                        hold.moves |= hold.from.distance(pos) > FAR;
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    let hold = self.hold.take();
                    let moved = hold.filter(|h| h.moves && area.contains(pos));
                    let slot = Self::slot(places, (pos - area.min).to_pos2());
                    if let (Some(hold), Some(slot)) = (moved, slot) {
                        changed |= self.shift(hold.group, slot);
                    }
                }
                egui::Event::PointerButton { pressed: true, .. }
                | egui::Event::PointerGone
                | egui::Event::WindowFocused(false)
                | egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } => self.hold = None,
                _ => {}
            }
        }
        // Without Ctrl a press belongs to the control, unless a move has begun.
        if !ui.input(|i| i.modifiers.command) {
            self.hold = self.hold.filter(|h| h.moves);
        }
        if self.hold.is_some() {
            // No field below the mouse is dragged along.
            ui.ctx().stop_dragging();
        }
        changed
    }
    /// Marks the group that moves, and where it would go.
    pub fn mark(&self, ui: &egui::Ui, area: Rect, places: &Places) {
        let Some(hold) = self.hold.filter(|h| h.moves) else {
            return;
        };
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let line = Stroke::new(2_f32, C::WHITE);
        let place = |n: usize| {
            let found = places.list.iter().find(|p| p.0 == n)?;
            Some(found.1.translate(area.min.to_vec2()))
        };
        if let Some(own) = place(hold.group) {
            let own = own.shrink(2.);
            let line = Stroke::new(1_f32, C::WHITE);
            ui.painter()
                .rect_stroke(own, 2., line, egui::StrokeKind::Inside);
        }
        if !area.contains(hold.at) {
            return;
        }
        let slot = Self::slot(places, (hold.at - area.min).to_pos2());
        if let Some((n, behind)) = slot.filter(|s| s.0 != hold.group)
            && let Some(r) = place(n)
        {
            let x = if behind {
                r.right() - 1.
            } else {
                r.left() + 1.
            };
            ui.painter().vline(x, r.y_range().shrink(3.), line);
        }
    }
    fn written(&self) -> Value {
        let ids = self.order.iter().map(|n| self.all[*n].id);
        let all = self.all.iter().zip(&self.shown);
        let shown = all.filter(|(g, _)| g.choice.is_some());
        let shown = shown.map(|(g, on)| (g.id.to_owned(), json!(on)));
        json!({
            "order": ids.collect::<Vec<_>>(),
            "shown": shown.collect::<Map<_, _>>(),
        })
    }
    /// What can be understood of a saved arrangement. A group that is missing
    /// there goes behind the one it follows by default.
    fn read(&mut self, saved: &Value) {
        *self = Self::new(self.all);
        let mut order = Vec::new();
        for id in saved["order"].as_array().into_iter().flatten() {
            let found = self.all.iter().position(|g| Some(g.id) == id.as_str());
            order.extend(found.filter(|n| !order.contains(n)));
        }
        for n in 0..self.all.len() {
            if !order.contains(&n) {
                let ahead = n.checked_sub(1);
                let ahead = ahead.and_then(|a| order.iter().position(|o| *o == a));
                order.insert(ahead.map_or(0, |a| a + 1), n);
            }
        }
        self.order = order;
        for (n, group) in self.all.iter().enumerate() {
            if let (Some(_), Some(on)) = (group.choice, saved["shown"][group.id].as_bool()) {
                self.shown[n] = on;
            }
        }
    }
}

/// The arrangements of both windows. A MIDI Editor has one of its own, and the
/// last one that was changed is how the next opens.
pub(super) struct Toolbars {
    pub edit: Arrangement<toolbar::Part>,
    pub midi: Arrangement<midi_editor::Part>,
    pub file: Option<PathBuf>,
}
impl Default for Toolbars {
    fn default() -> Self {
        Self {
            edit: Arrangement::new(toolbar::GROUPS),
            midi: Arrangement::new(midi_editor::GROUPS),
            file: None,
        }
    }
}
impl Toolbars {
    pub fn load(&mut self) {
        self.file = self.file.take().or_else(|| surfaces::settings(FILE).ok());
        let Some(Ok(bytes)) = self.file.as_ref().map(std::fs::read) else {
            return;
        };
        let saved: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        self.edit.read(&saved["edit"]);
        self.midi.read(&saved["midi"]);
    }
    /// Leaves a file alone that is there and cannot be read.
    fn save(&self) -> Result<()> {
        let file: &Path = self.file.as_deref().ok_or("no settings folder")?;
        match std::fs::read(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => {
                let both = json!({"edit": self.edit.written(), "midi": self.midi.written()});
                surfaces::keep(file, &both)
            }
        }
    }
}
impl Studio {
    /// Keep the arrangement for the next start.
    pub(super) fn keep_toolbars(&mut self) {
        if let Err(e) = self.toolbars.save() {
            self.status = format!("Error · the toolbar is not saved for the next start: {e}");
        }
    }
}

#[cfg(test)]
#[path = "arrange_tests.rs"]
mod tests;
