//! Where tracks and sends can go: the outputs of the session and its buses.
use super::*;
use audio_io::Pick;
use brotools_engine::{HardwareOutput, MOST_OUTPUTS, Track};

/// The grid shows no more than this, also of a wider device.
const COLUMNS: u16 = 128;
const CELL: f32 = 24.;
const NAME: f32 = 190.;
const FORMAT: f32 = 84.;
/// Where the channels begin.
const GRID: f32 = NAME + FORMAT + 16.;

#[derive(Default)]
pub(super) struct Names {
    outputs: Vec<String>,
    buses: Vec<String>,
}
impl Names {
    pub fn of(doc: &Session) -> Self {
        let buses = doc.tracks.iter().filter(|t| t.routing.auxiliary);
        Self {
            outputs: doc.outputs.iter().map(|o| o.name.clone()).collect(),
            buses: buses.map(|t| t.name.clone()).collect(),
        }
    }
    pub fn all(&self) -> impl Iterator<Item = &String> {
        self.outputs.iter().chain(&self.buses)
    }
    /// Lets the user choose one for this track, where `None` is the master. That is
    /// among them for a track, not for a send. `now` is marked.
    pub fn menu(
        &self,
        ui: &mut egui::Ui,
        track: &Track,
        now: Option<Option<&str>>,
        master: bool,
    ) -> Option<Option<String>> {
        let mut chosen = None;
        let mut entry = |ui: &mut egui::Ui, to: Option<&String>| {
            let on = now == Some(to.map(String::as_str));
            let name = to.map_or("Master", String::as_str);
            if ui.selectable_label(on, name).clicked() {
                chosen = Some(to.cloned());
                ui.close();
            }
        };
        let list = |ui: &mut egui::Ui, body: &mut dyn FnMut(&mut egui::Ui)| {
            let area = egui::ScrollArea::vertical().max_height(420.);
            area.show(ui, |ui| body(ui));
        };
        ui.add_enabled_ui(master || !self.outputs.is_empty(), |ui| {
            ui.menu_button("output", |ui| {
                list(ui, &mut |ui| {
                    if master {
                        entry(ui, None);
                    }
                    self.outputs.iter().for_each(|o| entry(ui, Some(o)));
                });
            });
        });
        // An auxiliary does not play into itself.
        let own = |b: &&String| !track.routing.auxiliary || **b != track.name;
        ui.add_enabled_ui(self.buses.iter().any(|b| own(&b)), |ui| {
            ui.menu_button("bus", |ui| {
                list(ui, &mut |ui| {
                    let buses = self.buses.iter().filter(own);
                    buses.for_each(|b| entry(ui, Some(b)));
                });
            });
        });
        chosen
    }
}

/// The page of the outputs in I/O Setup.
pub(super) struct Outputs {
    /// Each with the place of the one it was in the draft.
    rows: Vec<(Option<usize>, HardwareOutput)>,
    chosen: Option<usize>,
}
fn place(o: &HardwareOutput) -> Pick {
    Pick {
        first: o.first,
        stereo: o.stereo,
    }
}
fn meet(a: Pick, b: Pick) -> bool {
    a.first <= b.last() && b.first <= a.last()
}
impl Outputs {
    pub fn of(doc: &Session) -> Self {
        let rows = doc.outputs.iter().cloned().enumerate();
        Self {
            rows: rows.map(|(i, o)| (Some(i), o)).collect(),
            chosen: None,
        }
    }
    pub fn changed(&self, draft: &Session) -> bool {
        let same = |(i, (was, o)): (usize, &(Option<usize>, HardwareOutput))| {
            *was == Some(i) && draft.outputs.get(i) == Some(o)
        };
        self.rows.len() != draft.outputs.len() || !self.rows.iter().enumerate().all(same)
    }
    pub fn settle(&mut self, draft: &mut Session) -> Result<()> {
        for (_, o) in &mut self.rows {
            o.name = o.name.trim().into();
        }
        if self.changed(draft) {
            draft.set_outputs(self.rows.clone())?;
            for (i, (was, _)) in self.rows.iter_mut().enumerate() {
                *was = Some(i);
            }
        }
        Ok(())
    }
    /// A name that neither another output nor a bus has.
    fn fresh(&self, draft: &Session, at: Pick) -> String {
        let taken = |name: &String| {
            let bus = |t: &Track| t.routing.auxiliary && t.name == *name;
            self.rows.iter().any(|(_, o)| o.name == *name) || draft.tracks.iter().any(bus)
        };
        let first = format!("Out {at}");
        let more = (2..).map(|n| format!("Out {at} ({n})"));
        let mut names = std::iter::once(first).chain(more);
        names.find(|n| !taken(n)).unwrap_or_default()
    }
    /// On the first pair that neither the master nor another output has.
    fn add(&mut self, draft: &Session, main: Pick) {
        let pair = |n: u16| Pick {
            first: n * 2,
            stereo: true,
        };
        let free = |p: &Pick| {
            let used = self.rows.iter().any(|(_, o)| meet(*p, place(o)));
            !used && !meet(*p, main)
        };
        let Some(at) = (0..u16::MAX / 2).map(pair).find(free) else {
            return;
        };
        let new = HardwareOutput {
            name: self.fresh(draft, at),
            first: at.first,
            stereo: true,
        };
        self.chosen = Some(self.rows.len());
        self.rows.push((None, new));
    }
    /// A pair for every two channels of the device beside those of the master.
    /// One that is there already stays, with all that goes to it.
    fn restore(&mut self, draft: &Session, main: Pick, wide: u16) {
        let old = std::mem::take(&mut self.rows);
        self.chosen = None;
        let pairs = Pick::all(wide, false).filter(|p| p.stereo && !meet(*p, main));
        for at in pairs.take(MOST_OUTPUTS) {
            let was = old.iter().find(|(_, o)| place(o) == at);
            let new = HardwareOutput {
                name: self.fresh(draft, at),
                first: at.first,
                stereo: true,
            };
            self.rows.push((was.and_then(|(i, _)| *i), new));
        }
    }
    /// How many tracks and sends of the draft go to outputs that are deleted.
    fn cut_off(&self, draft: &Session) -> [usize; 2] {
        let gone = |name: &str| {
            let i = draft.outputs.iter().position(|o| o.name == name);
            i.is_some_and(|i| self.rows.iter().all(|(was, _)| *was != Some(i)))
        };
        let tracks = draft.tracks.iter().map(|t| &t.routing);
        let sends = tracks.clone().flat_map(|r| &r.sends);
        [
            tracks
                .filter(|r| r.output.as_deref().is_some_and(gone))
                .count(),
            sends.filter(|s| gone(&s.bus)).count(),
        ]
    }
    pub fn buttons(&mut self, ui: &mut egui::Ui, draft: &Session, main: Pick, there: u16) {
        let room = self.rows.len() < MOST_OUTPUTS;
        let new = egui::Button::new("New Path");
        if ui.add_enabled(room, new).clicked() {
            self.add(draft, main);
        }
        let chosen = self.chosen.filter(|i| *i < self.rows.len());
        let delete = egui::Button::new("Delete Path");
        let delete = ui.add_enabled(chosen.is_some(), delete);
        if let Some(i) = chosen.filter(|_| delete.clicked()) {
            self.rows.remove(i);
            self.chosen = None;
        }
        let default = egui::Button::new("Default");
        let why = "A stereo path for every other pair of the interface";
        if ui
            .add_enabled(there > 0, default)
            .on_hover_text(why)
            .clicked()
        {
            self.restore(draft, main, there);
        }
    }
    pub fn grid(&mut self, ui: &mut egui::Ui, draft: &Session, main: Pick, wide: Option<u16>) {
        // A device that is not known is shown with a few channels.
        let there = wide.filter(|n| *n > 0);
        let columns = there.unwrap_or(8).max(main.last().saturating_add(1));
        let columns = columns.clamp(2, COLUMNS);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            let head = line(ui, columns);
            for n in 0..columns {
                let at = cell(head, n).center();
                let text = (n + 1).to_string();
                skin::text(ui, at, Align2::CENTER_CENTER, 10., DIM, &text);
            }
            let row = line(ui, columns);
            ui.put(part(row, 0., NAME), egui::Label::new("Master"))
                .on_hover_text("Its channels are chosen in Playback Engine");
            let format = egui::Label::new(kind(main.stereo));
            ui.put(part(row, NAME + 8., FORMAT), format);
            cells(ui, row, main, columns, None);
            for i in 0..self.rows.len() {
                let row = line(ui, columns);
                ui.push_id(i, |ui| self.row(ui, row, i, columns));
            }
        });
        let far = |o: &&HardwareOutput| there.is_some_and(|n| place(o).last() >= n);
        for o in self.rows.iter().map(|(_, o)| o).filter(far) {
            let text = format!("{}: this interface has no output {}", o.name, place(o));
            ui.colored_label(C::LIGHT_RED, text);
        }
        let [tracks, sends] = self.cut_off(draft);
        if tracks + sends > 0 {
            let text = format!(
                "A deleted path is still in use. Tracks that will play into Master: {tracks}. Sends that will be removed: {sends}."
            );
            ui.colored_label(C::LIGHT_RED, text);
        }
    }
    fn row(&mut self, ui: &mut egui::Ui, row: Rect, i: usize, columns: u16) {
        if self.chosen == Some(i) {
            ui.painter().rect_filled(row, 2., C::from_gray(70));
        }
        let own = &mut self.rows[i].1;
        let field = egui::TextEdit::singleline(&mut own.name);
        let mut touched = ui.put(part(row, 0., NAME), field).has_focus();
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(part(row, NAME + 8., FORMAT)),
            |ui| {
                let list = egui::ComboBox::from_id_salt("format").width(FORMAT - 4.);
                let list = list.selected_text(kind(own.stereo));
                let list = list.show_ui(ui, |ui| {
                    for stereo in [false, true] {
                        ui.selectable_value(&mut own.stereo, stereo, kind(stereo));
                    }
                });
                touched |= list.response.clicked();
            },
        );
        if let Some(n) = cells(ui, row, place(own), columns, Some(i)) {
            // The right side of a pair needs a channel too.
            own.first = n.min(columns - 1 - u16::from(own.stereo));
            touched = true;
        }
        if touched {
            self.chosen = Some(i);
        }
    }
}
/// Room for one row of the grid.
fn line(ui: &mut egui::Ui, columns: u16) -> Rect {
    let wide = GRID + f32::from(columns) * CELL;
    ui.allocate_exact_size(vec2(wide, 24.), egui::Sense::hover())
        .0
}
fn part(row: Rect, from: f32, wide: f32) -> Rect {
    Rect::from_min_size(row.min + vec2(from, 1.), vec2(wide, row.height() - 2.))
}
fn cell(row: Rect, n: u16) -> Rect {
    part(row, GRID + f32::from(n) * CELL, CELL)
}
fn kind(stereo: bool) -> &'static str {
    match stereo {
        true => "Stereo",
        false => "Mono",
    }
}
/// The channels of a path, and the one that is clicked if it is one of the rows.
fn cells(ui: &egui::Ui, row: Rect, at: Pick, columns: u16, of: Option<usize>) -> Option<u16> {
    let mut clicked = None;
    for n in 0..columns {
        let place = cell(row, n);
        let on = (at.first..=at.last()).contains(&n);
        let fill = match (on, of) {
            (true, Some(_)) => ACCENT,
            (true, None) => DIM,
            (false, Some(_)) => C::from_gray(24),
            (false, None) => C::from_gray(50),
        };
        ui.painter().rect_filled(place.shrink(1.), 1., fill);
        if !on && of.is_some() {
            let edge = egui::Stroke::new(1., C::from_gray(95));
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(place.shrink(1.), 1., edge, inside);
        }
        if on {
            let side = match (at.stereo, n == at.first) {
                (false, _) => "M",
                (true, true) => "L",
                (true, false) => "R",
            };
            let middle = place.center();
            skin::text(ui, middle, Align2::CENTER_CENTER, 11., C::BLACK, side);
        }
        if of.is_some() {
            let press = ui.interact(place, ui.id().with(n), egui::Sense::click());
            if press.clicked() {
                clicked = Some(n);
            }
        }
    }
    clicked
}
#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
