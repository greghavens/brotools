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
}
/// What the mouse holds in the toolbar of one window.
#[derive(Default)]
pub(super) struct Grip {
    hold: Option<Hold>,
    /// The last time the toolbar was drawn. A hold does not outlast a pause.
    drawn: u64,
    /// A press with Ctrl on Rewind (false) or Fast Forward that still counts,
    /// unless it becomes a move.
    waits: Option<(bool, Pos2)>,
}
impl Grip {
    /// How many of these presses and clicks on Rewind or Fast Forward count
    /// now. New ones only do if the button got them.
    pub fn clicks(&mut self, i: &egui::InputState, forward: bool, place: Rect, got: bool) -> usize {
        let mut waits = self.waits.filter(|w| w.0 == forward);
        let before = waits.is_some();
        let mut count = 0;
        for event in &i.events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } => {
                    let ours = got && place.contains(*pos);
                    count += usize::from(ours && !modifiers.command);
                    waits = (ours && modifiers.command).then_some((forward, *pos));
                }
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } => count += usize::from(waits.take().is_some()),
                egui::Event::PointerMoved(pos) => {
                    waits = waits.filter(|w| w.1.distance(*pos) <= FAR);
                }
                egui::Event::PointerGone => waits = None,
                _ => {}
            }
        }
        if !i.modifiers.command {
            count += usize::from(waits.take().is_some());
        }
        if before || waits.is_some() {
            self.waits = waits;
        }
        count
    }
    /// Whether a group is being moved.
    pub fn moves(&self) -> bool {
        self.hold.is_some_and(|h| h.moves)
    }
}
impl<T: Copy + PartialEq> Arrangement<T> {
    pub fn new(all: &'static [Group<T>]) -> Self {
        Self {
            all,
            order: (0..all.len()).collect(),
            shown: all.iter().map(|g| g.choice.is_none_or(|c| c.1)).collect(),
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
        let mut order = self.order.clone();
        order.retain(|n| *n != group);
        let at = order.iter().position(|n| *n == beside);
        let at = at.map_or(order.len(), |n| n + usize::from(behind));
        order.insert(at, group);
        // Where nothing moves in view, the hidden ones stay put as well.
        let seen = |all: &[usize]| {
            let all = all.iter().filter(|n| self.shown[**n]);
            all.copied().collect::<Vec<_>>()
        };
        if seen(&order) == seen(&self.order) {
            return false;
        }
        self.order = order;
        true
    }
    /// Moves a group with Ctrl and the mouse. This comes ahead of the controls,
    /// so none of them is dragged as well. True if the order was changed.
    pub fn follow(
        &mut self,
        grip: &mut Grip,
        ui: &mut egui::Ui,
        area: Rect,
        places: &Places,
    ) -> bool {
        let now = ui.ctx().cumulative_pass_nr();
        // The button may have been let go while the toolbar was not there.
        if std::mem::replace(&mut grip.drawn, now) + 1 < now {
            (grip.hold, grip.waits) = (None, None);
        }
        let events = ui.input(|i| i.events.clone());
        let mut changed = false;
        for event in events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if ui.is_enabled() => {
                    let ours = ui.ctx().layer_id_at(pos).is_none_or(|l| l == ui.layer_id());
                    let near = (pos - area.min).to_pos2();
                    let mut all = places.list.iter();
                    let found = all.find(|p| p.1.contains(near) && area.contains(pos));
                    grip.hold = found
                        .filter(|_| ours && modifiers.command)
                        .map(|(group, _)| Hold {
                            group: *group,
                            from: pos,
                            at: pos,
                            moves: false,
                        });
                }
                egui::Event::PointerMoved(pos) => {
                    if let Some(hold) = &mut grip.hold {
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
                    let hold = grip.hold.take();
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
                } => grip.hold = None,
                _ => {}
            }
        }
        // Without Ctrl a press belongs to the control, unless a move has begun.
        if !ui.input(|i| i.modifiers.command) {
            grip.hold = grip.hold.filter(|h| h.moves);
        }
        if grip.hold.is_some() {
            // No field below the mouse is dragged along.
            ui.ctx().stop_dragging();
        }
        changed
    }
    /// Marks the group that moves, and where it would go.
    pub fn mark(&self, grip: &Grip, ui: &egui::Ui, area: Rect, places: &Places) {
        let Some(hold) = grip.hold.filter(|h| h.moves) else {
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

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Window {
    Edit,
    Midi,
}
/// The arrangement of the Edit window, and the one all MIDI Editors share.
pub(super) struct Toolbars {
    pub edit: Arrangement<toolbar::Part>,
    pub midi: Arrangement<midi_editor::Part>,
    pub grip: Grip,
    pub file: Option<PathBuf>,
}
impl Default for Toolbars {
    fn default() -> Self {
        Self {
            edit: Arrangement::new(toolbar::GROUPS),
            midi: Arrangement::new(midi_editor::GROUPS),
            grip: Grip::default(),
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
    /// Writes the arrangement that was changed. The other one stays as another
    /// running Bro Tools may have saved it. Leaves a file alone that is there
    /// and cannot be read.
    fn save(&self, window: Window) -> Result<()> {
        let file: &Path = self.file.as_deref().ok_or("no settings folder")?;
        std::fs::create_dir_all(file.parent().ok_or("no settings folder")?)?;
        // Another one that saves right now comes first.
        let lock = std::fs::File::create(file.with_extension("lock"))?;
        lock.lock()?;
        let saved = match std::fs::read(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            read => read.unwrap_or_default(),
        };
        let mut all: Map<_, _> = serde_json::from_slice(&saved).unwrap_or_default();
        for (one, id, now) in [
            (Window::Edit, "edit", self.edit.written()),
            (Window::Midi, "midi", self.midi.written()),
        ] {
            if one == window || !all.contains_key(id) {
                all.insert(id.into(), now);
            }
        }
        surfaces::keep(file, &all.into())
    }
}
impl Studio {
    /// Keep the arrangement for the next start.
    pub(super) fn keep_toolbar(&mut self, window: Window) {
        if let Err(e) = self.toolbars.save(window) {
            self.status = format!("Error · the toolbar is not saved for the next start: {e}");
        }
    }
}

#[cfg(test)]
#[path = "arrange_tests.rs"]
mod tests;
