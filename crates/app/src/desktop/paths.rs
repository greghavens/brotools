//! Where tracks and sends can go: the outputs of the session and its buses.
use super::*;
use audio_io::Pick;
use brotools_engine::{HardwareOutput, Layout, MOST_OUTPUTS, MasterPath, Track};

/// The grid shows no more than this, also of a wider device.
pub(super) const COLUMNS: u16 = 128;
const CELL: f32 = 24.;
pub(super) const NAME: f32 = 190.;
pub(super) const FORMAT: f32 = 84.;
/// Where the channels begin.
const GRID: f32 = NAME + FORMAT + 16.;

#[derive(Default)]
pub(super) struct Names {
    outputs: Vec<String>,
    buses: Vec<String>,
    pub wide: std::collections::BTreeMap<String, brotools_engine::WideStrips>,
    /// What Master Faders can be for, with the channels of each and who has it.
    masters: Vec<brotools_engine::MasterWay>,
}
impl Names {
    pub fn of(doc: &Session) -> Self {
        let buses = doc.tracks.iter().filter(|t| t.routing.auxiliary);
        Self {
            outputs: doc.outputs.iter().map(|o| o.name.clone()).collect(),
            buses: buses.map(|t| t.name.clone()).collect(),
            wide: doc
                .outputs
                .iter()
                .enumerate()
                .filter_map(|(i, o)| {
                    o.wide
                        .map(|_| (o.name.clone(), brotools_engine::WideStrips::Output(i)))
                })
                .chain(doc.tracks.iter().enumerate().filter_map(|(i, t)| {
                    t.routing
                        .wide
                        .map(|_| (t.name.clone(), brotools_engine::WideStrips::Bus(i)))
                }))
                .collect(),
            masters: doc.master_ways(),
        }
    }
    pub fn track_menu(
        &self,
        ui: &mut egui::Ui,
        track: &Track,
        now: Option<&str>,
    ) -> Option<String> {
        let mut chosen = None;
        let targets = self
            .buses
            .iter()
            .filter(|name| !track.routing.auxiliary || **name != track.name);
        ui.add_enabled_ui(targets.clone().next().is_some(), |ui| {
            ui.menu_button("Track", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(420.)
                    .show(ui, |ui| {
                        for name in targets {
                            if ui
                                .selectable_label(Some(name.as_str()) == now, name)
                                .clicked()
                            {
                                chosen = Some(name.clone());
                                ui.close();
                            }
                        }
                    });
            });
        });
        chosen
    }
    pub fn all(&self) -> impl Iterator<Item = &String> {
        self.outputs.iter().chain(&self.buses)
    }
    /// Lets the user choose the path of a Master Fader, of those with its channels.
    pub fn master_menu(
        &self,
        ui: &mut egui::Ui,
        track: &Track,
        now: &MasterPath,
    ) -> Option<MasterPath> {
        let mut chosen = None;
        let all = self.masters.iter().filter(|w| w.fits(track));
        let all = all.map(|w| (&w.path, w.led && w.path != *now));
        egui::ScrollArea::vertical()
            .max_height(420.)
            .show(ui, |ui| {
                for (path, taken) in all.chain([(&MasterPath::Nothing, false)]) {
                    let line = egui::Button::selectable(path == now, path.name());
                    let press = ui.add_enabled(!taken, line);
                    let why = "Another Master Fader is for this path";
                    if press.on_disabled_hover_text(why).clicked() {
                        chosen = Some(path.clone());
                        ui.close();
                    }
                }
            });
        chosen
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
/// How many channels it has.
fn count(o: &HardwareOutput) -> u16 {
    let stereo = 1 + u16::from(o.stereo);
    o.wide.map_or(stereo, |w| w.speakers().len() as u16)
}
/// Whether any of its channels is one of these.
pub(super) fn covers(o: &HardwareOutput, p: Pick) -> bool {
    p.first < o.first.saturating_add(count(o)) && o.first <= p.last()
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
        // What is typed stays as it is until it is taken.
        let mut rows = self.rows.clone();
        for (_, o) in &mut rows {
            o.name = o.name.trim().into();
        }
        let was = std::mem::replace(&mut self.rows, rows);
        if self.changed(draft) {
            if let Err(e) = draft.set_outputs(self.rows.clone()) {
                self.rows = was;
                return Err(e);
            }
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
            let used = self.rows.iter().any(|(_, o)| covers(o, *p));
            !used && !meet(*p, main)
        };
        let Some(at) = (0..u16::MAX / 2).map(pair).find(free) else {
            return;
        };
        let new = HardwareOutput {
            name: self.fresh(draft, at),
            first: at.first,
            stereo: true,
            ..Default::default()
        };
        self.chosen = Some(self.rows.len());
        self.rows.push((None, new));
    }
    /// A pair for every two channels of the device beside those of the master.
    /// One that is there already stays, with all that goes to it. So does every
    /// other one that is in use, as it is.
    fn restore(&mut self, draft: &Session, main: Pick, wide: u16) {
        let used = |was: Option<usize>| {
            let name = was.and_then(|i| draft.outputs.get(i)).map(|o| &o.name);
            name.is_some_and(|name| uses(draft, |to| to == name) != [0; 2])
        };
        let (mut kept, spare) = std::mem::take(&mut self.rows)
            .into_iter()
            .partition::<Vec<_>, _>(|(was, _)| used(*was));
        self.chosen = None;
        let mut pairs = vec![];
        // A wide one that stays has all of its channels to itself.
        let rows = kept.iter().map(|(_, o): &(_, HardwareOutput)| o);
        let whole = rows.filter(|o| o.wide.is_some()).cloned();
        let whole = whole.collect::<Vec<_>>();
        let free = |p: &Pick| p.stereo && !meet(*p, main) && !whole.iter().any(|o| covers(o, *p));
        for at in Pick::all(wide, false).filter(free) {
            let same = |(_, o): &(_, HardwareOutput)| place(o) == at && o.wide.is_none();
            let was = match kept.iter().position(same) {
                Some(i) => kept.remove(i).0,
                None => spare.iter().find(|r| same(r)).and_then(|r| r.0),
            };
            pairs.push((was, at));
        }
        // Those in use come first where there is no room for all.
        while kept.len() + pairs.len() > MOST_OUTPUTS {
            let Some(i) = pairs.iter().rposition(|(was, _)| !used(*was)) else {
                break;
            };
            pairs.remove(i);
        }
        self.rows = kept;
        let kept = self.rows.len();
        for (was, at) in pairs {
            let new = HardwareOutput {
                name: self.fresh(draft, at),
                first: at.first,
                stereo: true,
                ..Default::default()
            };
            self.rows.push((was, new));
        }
        self.rows.rotate_left(kept);
    }
    /// How many tracks and sends of the draft go to outputs that are deleted.
    fn cut_off(&self, draft: &Session) -> [usize; 2] {
        uses(draft, |name| {
            let i = draft.outputs.iter().position(|o| o.name == name);
            i.is_some_and(|i| self.rows.iter().all(|(was, _)| *was != Some(i)))
        })
    }
    /// What goes away with them, for beside Apply, where it is always in sight.
    pub fn warning(&self, draft: &Session) -> Option<String> {
        let [tracks, sends] = self.cut_off(draft);
        (tracks + sends > 0).then(|| {
            format!(
                "A deleted path is still in use. Tracks that will play into Master: {tracks}. Sends that will be removed: {sends}."
            )
        })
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
    pub fn grid(&mut self, ui: &mut egui::Ui, main: Pick, wide: Option<u16>) {
        if wide.is_none() {
            let text = "The channels of this interface are not known yet.";
            ui.colored_label(DIM, text);
        }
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
            cells(ui, row, (main, None), columns, None);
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
        let lacks = |o: &&HardwareOutput| {
            let last = o.first.saturating_add(count(o));
            o.wide.is_some() && there.is_some_and(|n| place(o).last() < n && last > n)
        };
        for o in self.rows.iter().map(|(_, o)| o).filter(lacks) {
            let text = format!(
                "{}: this interface has fewer channels, so it plays folded down to outputs {}",
                o.name,
                place(o)
            );
            ui.colored_label(DIM, text);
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
                let list = list.selected_text(own.wide.map_or(kind(own.stereo), Layout::name));
                let list = list.show_ui(ui, |ui| {
                    for stereo in [false, true] {
                        let on = own.wide.is_none() && own.stereo == stereo;
                        if ui.selectable_label(on, kind(stereo)).clicked() {
                            (own.wide, own.stereo) = (None, stereo);
                        }
                    }
                    for (layout, name) in Layout::ALL {
                        if ui
                            .selectable_label(own.wide == Some(layout), name)
                            .clicked()
                        {
                            (own.wide, own.stereo) = (Some(layout), true);
                        }
                    }
                });
                touched |= list.response.clicked();
            },
        );
        if let Some(n) = cells(ui, row, (place(own), own.wide), columns, Some(i)) {
            // The right side of a pair needs a channel too.
            own.first = n.min(columns.saturating_sub(count(own)));
            touched = true;
        }
        if touched {
            self.chosen = Some(i);
        }
    }
}
/// How many tracks and sends go to one of these.
fn uses(draft: &Session, to: impl Fn(&str) -> bool) -> [usize; 2] {
    let tracks = draft.tracks.iter().map(|t| &t.routing);
    let sends = tracks.clone().flat_map(|r| &r.sends);
    [
        tracks
            .filter(|r| r.output.as_deref().is_some_and(&to))
            .count(),
        sends.filter(|s| to(&s.bus)).count(),
    ]
}
/// Room for one row of the grid.
pub(super) fn line(ui: &mut egui::Ui, columns: u16) -> Rect {
    let wide = GRID + f32::from(columns) * CELL;
    ui.allocate_exact_size(vec2(wide, 24.), egui::Sense::hover())
        .0
}
pub(super) fn part(row: Rect, from: f32, wide: f32) -> Rect {
    Rect::from_min_size(row.min + vec2(from, 1.), vec2(wide, row.height() - 2.))
}
pub(super) fn cell(row: Rect, n: u16) -> Rect {
    part(row, GRID + f32::from(n) * CELL, CELL)
}
pub(super) fn kind(stereo: bool) -> &'static str {
    match stereo {
        true => "Stereo",
        false => "Mono",
    }
}
/// The channels of a path, and the one that is clicked if it is one of the rows.
pub(super) fn cells(
    ui: &egui::Ui,
    row: Rect,
    (at, wide): (Pick, Option<Layout>),
    columns: u16,
    of: Option<usize>,
) -> Option<u16> {
    let mut clicked = None;
    for n in 0..columns {
        let place = cell(row, n);
        let last = wide.map_or(at.last(), |w| {
            at.first.saturating_add(w.speakers().len() as u16 - 1)
        });
        let on = (at.first..=last).contains(&n);
        let fill = match (on, of) {
            (true, Some(_)) => ACCENT,
            (true, None) => DIM,
            (false, Some(_)) => C::from_gray(24),
            (false, None) => C::from_gray(50),
        };
        ui.painter().rect_filled(place.shrink(1.), 1., fill);
        if !on && of.is_some() {
            let edge = egui::Stroke::new(1_f32, C::from_gray(95));
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(place.shrink(1.), 1., edge, inside);
        }
        if on {
            let side = match (at.stereo, n == at.first) {
                (false, _) => "M",
                (true, true) => "L",
                (true, false) => "R",
            };
            let speaker = wide.map(|w| &w.speakers()[usize::from(n - at.first)]);
            let side = speaker.map_or(side, |s| s.name);
            let size = if side.len() > 1 { 8. } else { 11. };
            let middle = place.center();
            skin::text(ui, middle, Align2::CENTER_CENTER, size, C::BLACK, side);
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
