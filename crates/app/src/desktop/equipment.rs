//! Hardware inserts in the window: their menu, what is wrong with them, and the pages Input
//! and Insert of I/O Setup.
use super::*;
use audio_io::Pick;
use brotools_engine::{
    HardwarePath, MOST_OFFSET, MOST_PATHS,
    plugins::{Absent, Foreign, Hosted, Insert, Place},
};
use brotools_hosting::Plugs;
use gear::{Gear, Whom};
use multitrack::Inputs;
use std::sync::Mutex;

/// The way to equipment outside, for as long as an output is open.
pub(super) type Socket = Arc<Mutex<Option<Gear>>>;
fn there(socket: &Socket) -> Option<Gear> {
    socket.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
/// Where players get the plug-ins of others from, and equipment outside.
#[derive(Clone, Default)]
pub(super) struct Sources {
    pub plugs: Option<Plugs>,
    pub socket: Socket,
}
impl Sources {
    pub fn stamp(&self) -> brotools_engine::SourceStamp {
        use brotools_engine::plugins::Hosts;
        brotools_engine::SourceStamp {
            plugins: Hosts::stamp(self),
            hardware: self.hardware_stamp(),
        }
    }
}
impl brotools_engine::plugins::Hosts for Sources {
    fn stamp(&self) -> u64 {
        self.plugs.as_ref().map_or(0, Plugs::stamp)
    }
    fn hardware_stamp(&self) -> u32 {
        there(&self.socket).map_or(0, |g| g.stamp())
    }
    fn host(&self, kept: &Foreign, place: &Place) -> Hosted {
        match &self.plugs {
            Some(plugs) => plugs.host(kept, place),
            None => Absent::hosted(format!(
                "{} on {} is not available here",
                kept.name, place.track
            )),
        }
    }
    fn hardware(&self, path: &HardwarePath, place: &Place) -> Hosted {
        gear::host(there(&self.socket).as_ref(), path, place)
    }
}

#[test]
fn simultaneous_source_changes_have_distinct_player_identities() {
    struct Pair(u64, u32);
    impl brotools_engine::plugins::Hosts for Pair {
        fn host(&self, _: &Foreign, _: &Place) -> Hosted {
            unreachable!()
        }
        fn stamp(&self) -> u64 {
            self.0
        }
        fn hardware_stamp(&self) -> u32 {
            self.1
        }
    }
    let mut pool = MediaPool::default();
    let mut read = |high: u32| {
        let plugins = (u64::from(high) << 32) | 42;
        pool.hosts = Some(Arc::new(Pair(plugins, high)));
        pool.sources()
    };
    let (one, two) = (read(1), read(2));
    let former = |s: brotools_engine::SourceStamp| s.plugins ^ (u64::from(s.hardware) << 32);
    assert_eq!(former(one), former(two));
    assert_ne!(one, two);
    assert_eq!(two.plugins, pool.stamp());
    assert_eq!(two.hardware, 2);
}

fn menu_id() -> egui::Id {
    egui::Id::new("hardware inserts")
}
/// The paths of the session. Returns an insert that leads to the one that was chosen.
pub(super) fn menu(ui: &mut egui::Ui) -> Option<Insert> {
    let all = ui.data(|d| d.get_temp::<Arc<[String]>>(menu_id()))?;
    let mut chosen = None;
    ui.add_enabled_ui(!all.is_empty(), |ui| {
        let menu = ui.menu_button("I/O", |ui| {
            for name in all.iter() {
                if ui.button(name).clicked() {
                    chosen = Some(Insert::to_hardware(name));
                    ui.close();
                }
            }
        });
        let why = "Name the paths to your equipment in Setup > I/O, on the page Insert";
        menu.response.on_disabled_hover_text(why);
    });
    chosen
}
fn pick(p: &HardwarePath) -> Pick {
    Pick {
        first: p.first,
        stereo: p.stereo,
    }
}
/// What else plays on the outputs of this insert path.
fn others(doc: &Session, path: &HardwarePath, main: Pick) -> Vec<String> {
    let master = path.meets(main.first, main.last());
    let master = master.then(|| "Master".to_owned());
    let all = doc.outputs.iter();
    let all = all.filter(|o| paths::covers(o, pick(path)));
    master
        .into_iter()
        .chain(all.map(|o| o.name.clone()))
        .collect()
}
impl Studio {
    /// The paths of all inserts that play now.
    pub(super) fn gear_paths(&self) -> Vec<(usize, HardwarePath)> {
        let all = self.doc.iter().flat_map(|d| d.hardware_used());
        all.filter_map(|one| Some((one.track, one.path.ok()?)))
            .collect()
    }
    /// What the input has to have for them.
    pub(super) fn gear_inputs(&self) -> Vec<Inputs> {
        let all = self.gear_paths().into_iter();
        all.map(|(_, p)| pick(&p).into()).collect()
    }
    /// Tells the callback whose audio goes outside and where it comes back.
    pub(super) fn assign_gear(&mut self, gear: Option<Gear>, voiced: impl Fn(usize) -> bool) {
        let paths = self.gear_paths();
        if let Some(gear) = &gear {
            gear.assign(|n| {
                let own = paths.iter().find(|(_, p)| p.meets(n, n));
                let Some((track, _)) = own else {
                    return Whom::Nobody;
                };
                let bus = |d: &Session| d.tracks[*track].routing.auxiliary;
                match self.doc.as_ref().is_some_and(bus) {
                    _ if voiced(*track) => Whom::Voice,
                    true => Whom::Both,
                    false => Whom::Player,
                }
            });
        }
        let socket = self.hosts.socket();
        *socket.lock().unwrap_or_else(|e| e.into_inner()) = gear;
    }
    /// Why some of them are not heard, or not alone, for as long as it is so.
    pub(super) fn gear_words(&self) -> Vec<String> {
        let Some(doc) = &self.doc else { return vec![] };
        let used = doc.hardware_used();
        if used.is_empty() {
            return vec![];
        }
        let (gear, main) = (there(&self.hosts.socket()), self.main_pick());
        let mut out = vec![];
        for one in used {
            let track = &doc.tracks[one.track];
            let path = match one.path {
                Ok(path) => path,
                Err(why) => {
                    out.push(why);
                    continue;
                }
            };
            let named = |why: &str| format!("{} on {} {why}", path.name, track.name);
            match &gear {
                Some(gear) if !gear.reaches(&path) => out.push(named(
                    "is inactive, as the interface lacks its channels. Audio passes",
                )),
                Some(gear) if gear.trip().is_some() => {}
                _ => out.push(named("is silent until the interface is open")),
            }
            let others = others(doc, &path, main);
            if !others.is_empty() {
                let others = others.join(" and ");
                let at = path.channels();
                out.push(named(&format!("shares outputs {at} with {others}")));
            }
        }
        out
    }
    fn main_pick(&self) -> Pick {
        self.io.output_pick.unwrap_or(Pick::MAIN)
    }
    /// Whether a file has to be written in real time, as some audio goes outside.
    pub(super) fn needs_real_time(&self) -> bool {
        let Some(doc) = &self.doc else { return false };
        let used = doc.hardware_used();
        let insert = |u: &brotools_engine::HardwareUse| &doc.tracks[u.track].inserts[u.slot];
        used.iter()
            .any(|u| !insert(u).bypass || insert(u).is_ridden())
    }
    /// Ahead of everything that is drawn.
    pub(super) fn offer_hardware(&self, ctx: &egui::Context) {
        let all = self.doc.iter().flat_map(|d| &d.grouping.hardware.inserts);
        let all = all.filter(|p| !p.off).map(|p| p.name.clone());
        let all = all.collect::<Arc<[String]>>();
        ctx.data_mut(|d| d.insert_temp(menu_id(), all));
    }
}

const OFFSET: f32 = 92.;
/// The pages Input and Insert.
pub(super) struct Paths {
    /// Each with the place of the one it was in the draft.
    pub rows: Vec<(Option<usize>, HardwarePath)>,
    inserts: bool,
    chosen: Option<usize>,
}
impl Paths {
    pub fn of(all: &[HardwarePath], inserts: bool) -> Self {
        let rows = all.iter().cloned().enumerate();
        Self {
            rows: rows.map(|(i, p)| (Some(i), p)).collect(),
            inserts,
            chosen: None,
        }
    }
    pub fn changed(&self, all: &[HardwarePath]) -> bool {
        let same = |(i, (was, p)): (usize, &(Option<usize>, HardwarePath))| {
            *was == Some(i) && all.get(i) == Some(p)
        };
        self.rows.len() != all.len() || !self.rows.iter().enumerate().all(same)
    }
    /// The same without spaces around the names.
    pub fn tidy(&self) -> Vec<(Option<usize>, HardwarePath)> {
        let mut rows = self.rows.clone();
        rows.iter_mut()
            .for_each(|(_, p)| p.name = p.name.trim().into());
        rows
    }
    fn fresh(&self, at: Pick) -> HardwarePath {
        let kind = if self.inserts { "Insert" } else { "In" };
        let first = format!("{kind} {at}");
        let more = (2..).map(|n| format!("{kind} {at} ({n})"));
        let taken = |name: &String| self.rows.iter().any(|(_, p)| p.name == *name);
        let name = std::iter::once(first).chain(more).find(|n| !taken(n));
        HardwarePath {
            name: name.unwrap_or_default(),
            first: at.first,
            stereo: at.stereo,
            ..Default::default()
        }
    }
    pub fn buttons(&mut self, ui: &mut egui::Ui, main: Pick, width: u16) {
        // What comes back from equipment never goes to the speakers by default.
        let free = |p: &Pick| !self.inserts || p.first > main.last() || p.last() < main.first;
        let pair = |n: u16| Pick {
            first: n * 2,
            stereo: true,
        };
        let taken = |p: &Pick| self.rows.iter().any(|(_, o)| o.meets(p.first, p.last()));
        let next = (0..u16::MAX / 2).map(pair).find(|p| free(p) && !taken(p));
        let room = self.rows.len() < MOST_PATHS;
        let new = ui.add_enabled(room, egui::Button::new("New Path"));
        let next = next.filter(|_| new.clicked()).map(|at| self.fresh(at));
        let chosen = self.chosen.filter(|i| *i < self.rows.len());
        let delete = ui.add_enabled(chosen.is_some(), egui::Button::new("Delete Path"));
        let why = "A stereo path for every pair of the interface";
        let usual = ui.add_enabled(width > 1, egui::Button::new("Default"));
        let usual = usual.on_hover_text(why).clicked();
        let pairs = Pick::all(width, false).filter(|p| p.stereo && free(p));
        let pairs = pairs.take(MOST_PATHS).collect::<Vec<_>>();
        if let Some(new) = next {
            self.chosen = Some(self.rows.len());
            self.rows.push((None, new));
        } else if let Some(i) = chosen.filter(|_| delete.clicked()) {
            self.rows.remove(i);
            self.chosen = None;
        } else if usual {
            // Those with a name or an offset of their own stay.
            for at in pairs {
                let same = |r: &(_, HardwarePath)| pick(&r.1) == at;
                if !self.rows.iter().any(same) && self.rows.len() < MOST_PATHS {
                    self.rows.push((None, self.fresh(at)));
                }
            }
        }
    }
    pub fn grid(&mut self, ui: &mut egui::Ui, width: Option<u16>) {
        let there = width.filter(|n| *n > 0);
        if there.is_none() {
            let text = "The channels of this interface are not known yet.";
            ui.colored_label(DIM, text);
        }
        let most = self.rows.iter().map(|(_, p)| p.last() + 1).max();
        let columns = there.unwrap_or(8).max(most.unwrap_or(0));
        let columns = columns.clamp(2, paths::COLUMNS);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            if self.inserts {
                ui.horizontal(|ui| {
                    ui.label("Delay").on_hover_text(
                        "How late the equipment itself is. The round trip of the interface is measured",
                    );
                });
            }
            let head = paths::line(ui, columns);
            for n in 0..columns {
                let at = paths::cell(head, n).center();
                let text = (n + 1).to_string();
                skin::text(ui, at, Align2::CENTER_CENTER, 10., DIM, &text);
            }
            for i in 0..self.rows.len() {
                let row = paths::line(ui, columns);
                ui.push_id(i, |ui| self.row(ui, row, i, columns));
            }
        });
        for (_, p) in &self.rows {
            if there.is_some_and(|n| p.last() >= n) {
                let text = format!("{}: this interface lacks channels {}", p.name, p.channels());
                ui.colored_label(C::LIGHT_RED, text);
            }
        }
    }
    fn row(&mut self, ui: &mut egui::Ui, row: Rect, i: usize, columns: u16) {
        if self.chosen == Some(i) {
            ui.painter().rect_filled(row, 2., C::from_gray(70));
        }
        let own = &mut self.rows[i].1;
        let wide = if self.inserts {
            paths::NAME - OFFSET
        } else {
            paths::NAME - 22.
        };
        let mut on = !own.off;
        let tick = ui.put(
            paths::part(row, 0., 20.),
            egui::Checkbox::without_text(&mut on),
        );
        if tick.on_hover_text("Active").changed() {
            own.off = !on;
        }
        let field = egui::TextEdit::singleline(&mut own.name);
        let mut touched = ui.put(paths::part(row, 22., wide), field).has_focus();
        if self.inserts {
            let mut ms = f64::from(own.offset) / 1_000.;
            let most = f64::from(MOST_OFFSET) / 1_000.;
            let field = egui::DragValue::new(&mut ms).range(0. ..=most);
            let field = field.speed(0.05).max_decimals(2).suffix(" ms");
            let place = paths::part(row, 26. + wide, OFFSET - 26.);
            let press = ui.put(place, field);
            if press.changed() {
                own.offset = (ms * 1_000.).round() as u32;
            }
            touched |= press.has_focus();
        }
        let place = paths::part(row, paths::NAME + 8., paths::FORMAT);
        let builder = egui::UiBuilder::new().max_rect(place);
        ui.scope_builder(builder, |ui| {
            let list = egui::ComboBox::from_id_salt("format").width(paths::FORMAT - 4.);
            let list = list.selected_text(paths::kind(own.stereo));
            let list = list.show_ui(ui, |ui| {
                for stereo in [false, true] {
                    ui.selectable_value(&mut own.stereo, stereo, paths::kind(stereo));
                }
            });
            touched |= list.response.clicked();
        });
        if let Some(n) = paths::cells(ui, row, (pick(own), None), columns, Some(i)) {
            own.first = n.min(columns - 1 - u16::from(own.stereo));
            touched = true;
        }
        if touched {
            self.chosen = Some(i);
        }
    }
    /// What the outputs of these paths are used for besides.
    pub fn warning(&self, doc: &Session, main: Pick) -> Option<String> {
        let rows = self.rows.iter().filter(|(_, p)| self.inserts && !p.off);
        let told = rows.filter_map(|(_, p)| {
            let others = others(doc, p, main);
            let others = (!others.is_empty()).then(|| others.join(" and "))?;
            Some(format!(
                "{} shares outputs {} with {others}",
                p.name,
                p.channels()
            ))
        });
        let told = told.collect::<Vec<_>>().join(" · ");
        (!told.is_empty()).then_some(told)
    }
}
