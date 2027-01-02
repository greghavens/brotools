//! Automation lanes: the curves of a track in rows of their own below it.
//! What a lane can show is listed in `riding::What`. Like track heights, the
//! lanes belong to the window and not to the session.
use super::*;
use egui::Pos2;
use lane_edit::{Ask, Hand};
use riding::{Trace, What};
use skin::*;
use std::collections::BTreeMap;
use std::ops::Range;

/// The height of a new lane.
const USUAL: f32 = tracks::HEIGHTS[1].1;
/// Room above and below a curve.
const RIM_ROOM: f32 = 4.;
/// A curve is worked out in steps this wide. Of more points than this in one
/// step only the ends and the lowest and highest are drawn.
const STEP: f32 = 2.;
const DENSE: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Lane {
    /// Its menus stay with it when others come and go.
    id: u64,
    what: What,
    high: f32,
}
#[derive(Clone, Debug, Default)]
struct Own {
    open: bool,
    lanes: Vec<Lane>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Do {
    Suspend(What, egui::Modifiers),
    TrimPoint(What, u64, Option<f32>),
    /// Opens the lanes, or closes them.
    Toggle,
    /// Closes those of every track.
    HideAll,
    Hide,
    /// One more below this one.
    Add(u64),
    Remove(u64),
    Move(u64, usize),
    Turn(u64, What),
    /// This one and no other.
    Only(What),
    All,
    Automated,
    /// Those with automation in the selection.
    Within,
    /// The height of one lane, or of all that the track has.
    High(Option<u64>, f32),
    /// The control that the track itself shows, or its clips.
    View(Option<What>),
    /// The one that it showed before.
    LastView,
    /// The next one in the menu, or the one ahead of it.
    NextView(bool),
    /// Makes this lane one step of the menu higher, or lower.
    Step(u64, bool),
}
/// What the timeline knows and every lane needs.
pub(super) struct Sight<'a> {
    pub doc: &'a Session,
    /// The same, with what the mouse is doing to a curve.
    pub drawn: &'a Session,
    pub tool: tools::Tool,
    /// A take is running.
    pub records: bool,
    /// Double-Click Selects Automation Breakpoints.
    pub by_points: bool,
    /// To the grid, by the keys of the mouse and not those held later.
    pub snap: &'a dyn Fn(u64, egui::Modifiers) -> u64,
    pub riding: &'a riding::Riding,
    pub cursor: u64,
    /// Where the timeline begins.
    pub left: f32,
    pub width: f32,
    pub x: &'a dyn Fn(u64) -> f32,
    pub frame: &'a dyn Fn(f32) -> u64,
    /// The bars and the grid.
    pub lines: Vec<f32>,
    pub divisions: &'a [f32],
}
#[derive(Default)]
pub(super) struct Lanes {
    own: BTreeMap<usize, Own>,
    /// What tracks show over their clips.
    views: BTreeMap<usize, Lane>,
    /// What each of them showed before that.
    before: BTreeMap<usize, Option<What>>,
    next: u64,
    sums: riding::Sums,
    /// What the mouse holds in one of them.
    pub hand: Option<Hand>,
    /// An edit took the lane in use away, and nothing was chosen since.
    pub lost: bool,
}
impl Lanes {
    /// What this lane shows, if it is there.
    pub fn what(&self, i: usize, id: u64) -> Option<What> {
        let mut all = self.shown(i).iter().chain(self.views.get(&i));
        all.find(|l| l.id == id).map(|l| l.what)
    }
    /// The lane that was made last, if it shows this.
    fn newest(&self, i: usize, what: What) -> Option<u64> {
        let mut all = self.shown(i).iter().chain(self.views.get(&i));
        all.find(|l| (l.id, l.what) == (self.next, what))
            .map(|l| l.id)
    }
    /// The first lane that shows this.
    pub fn id(&self, i: usize, what: What) -> Option<u64> {
        let mut all = self.shown(i).iter().chain(self.views.get(&i));
        all.find(|l| l.what == what).map(|l| l.id)
    }
    /// What the track itself shows in place of its clips.
    pub fn view(&self, i: usize) -> Option<What> {
        self.views.get(&i).map(|l| l.what)
    }
    /// The curve over the clips of a track.
    pub fn show_view(
        &self,
        ui: &egui::Ui,
        i: usize,
        body: Rect,
        sight: &Sight,
        marked: Option<&Range<u64>>,
    ) -> Option<Ask> {
        let view = self.views.get(&i)?;
        let trace = sight.riding.trace(sight.drawn, i, view.what, &self.sums);
        ui.painter_at(body)
            .rect_filled(body, 0., C::from_black_alpha(150));
        paint(
            ui,
            body,
            sight,
            (i, view.what),
            trace.as_ref(),
            marked,
            true,
        );
        let own = (i, view.id, view.what);
        lane_edit::show(ui, body, sight, own, &trace?, marked, self.hand.as_ref())
    }
    /// The lanes that a track shows.
    fn shown(&self, i: usize) -> &[Lane] {
        let own = self.own.get(&i).filter(|own| own.open);
        own.map_or(&[], |own| &own.lanes)
    }
    /// What they take below their track.
    pub fn high(&self, i: usize) -> f32 {
        self.shown(i).iter().map(|l| l.high).sum()
    }
    /// How it looks while the mouse does something to a curve.
    pub fn preview(&self, doc: &Session) -> Option<Session> {
        let hand = self.hand.as_ref().filter(|h| !h.edits.is_empty())?;
        hand.applied(doc).ok().map(|(next, _)| next)
    }
    /// Once a frame.
    pub fn tidy(&mut self) {
        self.sums.tidy();
    }
    pub fn clear(&mut self) {
        self.hand = None;
        self.lost = false;
        self.own.clear();
        self.views.clear();
        self.before.clear();
        // The window of the tracks, which tidies them, need not be shown.
        self.sums = Default::default();
    }
    /// The tracks have moved to other places, or are gone, and so have sends.
    pub fn follow(
        &mut self,
        old: &Session,
        new: &Session,
        places: &[Option<usize>],
        trail: Option<&plugins::Trail>,
    ) {
        self.hand = None;
        let all = std::mem::take(&mut self.own).into_iter();
        let place = |(i, mut own): (usize, Own)| {
            let to = places.get(i).copied().flatten()?;
            let (a, b) = (old.tracks.get(i)?, new.tracks.get(to)?);
            own.lanes.retain_mut(|lane| {
                let now = lane.what.moved(trail, i, a, b);
                lane.what = now.unwrap_or(lane.what);
                now.is_some_and(|what| what.is_there(b))
            });
            own.open &= !own.lanes.is_empty();
            Some((to, own))
        };
        self.own = all.filter_map(place).collect();
        let all = std::mem::take(&mut self.views).into_iter();
        let place = |(i, mut view): (usize, Lane)| {
            let to = places.get(i).copied().flatten()?;
            let (a, b) = (old.tracks.get(i)?, new.tracks.get(to)?);
            view.what = view
                .what
                .moved(trail, i, a, b)
                .filter(|what| what.is_there(b))?;
            Some((to, view))
        };
        self.views = all.filter_map(place).collect();
        let all = std::mem::take(&mut self.before).into_iter();
        let place = |(i, what): (usize, Option<What>)| {
            let to = places.get(i).copied().flatten()?;
            let (a, b) = (old.tracks.get(i)?, new.tracks.get(to)?);
            Some((to, what.and_then(|what| what.moved(trail, i, a, b))))
        };
        self.before = all.filter_map(place).collect();
    }
    pub fn initial_views(&mut self, doc: &Session) {
        use brotools_engine::Kind;
        for (i, track) in doc.tracks.iter().enumerate() {
            if matches!(track.kind(), Kind::Auxiliary | Kind::Vca)
                && !self.views.contains_key(&i)
                && !self.before.contains_key(&i)
            {
                let lane = self.lane(What::Volume, USUAL);
                self.views.insert(i, lane);
            }
        }
    }
    fn lane(&mut self, what: What, high: f32) -> Lane {
        self.next += 1;
        let id = self.next;
        Lane { id, what, high }
    }
    /// Whether this is a lane below the track, and not the track itself.
    pub fn is_below(&self, i: usize, id: u64) -> bool {
        self.own
            .get(&i)
            .is_some_and(|o| o.lanes.iter().any(|l| l.id == id))
    }
    /// Shows these, each as high as it was, or as high as the others.
    fn put(&mut self, i: usize, all: &[What]) {
        let was = self.own.get(&i).map(|o| o.lanes.clone());
        let was = was.unwrap_or_default();
        let usual = was.first().map_or(USUAL, |l| l.high);
        let mut lanes = Vec::new();
        for &what in all {
            lanes.push(match was.iter().find(|l| l.what == what) {
                Some(lane) => *lane,
                None => self.lane(what, usual),
            });
        }
        self.own.insert(i, Own { open: true, lanes });
    }
    /// `within` is the selection. Says what could not be done.
    fn act(
        &mut self,
        doc: &Session,
        i: usize,
        act: Do,
        within: Option<Range<u64>>,
    ) -> std::result::Result<(), &'static str> {
        let Some(track) = doc.tracks.get(i) else {
            return Ok(());
        };
        let can = What::lanes(track);
        match act {
            Do::TrimPoint(..) => return Err("edit the point in the session"),
            Do::Suspend(..) => return Err("Suspend the control in the session"),
            Do::Toggle => {
                let own = self.own.entry(i).or_default();
                own.open = !own.open;
                if own.lanes.is_empty() {
                    let first = can.first().copied();
                    self.put(i, first.as_slice());
                }
            }
            Do::HideAll => self.own.values_mut().for_each(|own| own.open = false),
            Do::Hide => {
                if let Some(own) = self.own.get_mut(&i) {
                    own.open = false;
                }
            }
            Do::Add(id) => {
                let lanes = self.shown(i).to_vec();
                let Some(at) = lanes.iter().position(|l| l.id == id) else {
                    return Ok(());
                };
                // The next one that is not there yet, from this one on.
                let from = can.iter().position(|w| *w == lanes[at].what);
                let mut rest = can.iter().cycle().skip(from.unwrap_or(0)).take(can.len());
                let what = rest.find(|w| lanes.iter().all(|l| l.what != **w));
                let what = *what.ok_or("Every automation lane is shown already")?;
                let lane = self.lane(what, lanes[at].high);
                if let Some(own) = self.own.get_mut(&i) {
                    own.lanes.insert(at + 1, lane);
                }
            }
            Do::Remove(id) => {
                if let Some(own) = self.own.get_mut(&i) {
                    match own.lanes.len() {
                        // The last one is there again when they open.
                        0 | 1 => own.open = false,
                        _ => own.lanes.retain(|l| l.id != id),
                    }
                }
            }
            Do::Move(id, at) => {
                if let Some(own) = self.own.get_mut(&i)
                    && let Some(from) = own.lanes.iter().position(|l| l.id == id)
                {
                    let lane = own.lanes.remove(from);
                    let to = at
                        .saturating_sub(usize::from(from < at))
                        .min(own.lanes.len());
                    own.lanes.insert(to, lane);
                }
            }
            Do::Turn(id, what) => {
                // Another control makes it another lane. An earlier selection of
                // points is not one of these.
                let next = self.next + 1;
                let own = self.own.get_mut(&i);
                let lane = own.and_then(|o| o.lanes.iter_mut().find(|l| l.id == id));
                if let Some(lane) = lane.filter(|l| l.what != what) {
                    (lane.id, lane.what) = (next, what);
                    self.next = next;
                }
            }
            Do::View(to) => {
                let was = self.view(i);
                if was != to {
                    self.before.insert(i, was);
                    self.views.remove(&i);
                }
                if let Some(what) = to.filter(|_| was != to) {
                    let lane = self.lane(what, USUAL);
                    self.views.insert(i, lane);
                }
            }
            Do::LastView => {
                // Of a track that had only one it is the volume or the clips.
                let usual = self.view(i).is_none().then_some(What::Volume);
                let last = self.before.get(&i).copied().unwrap_or(usual);
                let last = last.filter(|what| can.contains(what)).or(usual);
                if last.is_none_or(|what| can.contains(&what)) {
                    return self.act(doc, i, Do::View(last), None);
                }
            }
            Do::NextView(later) => {
                let all = std::iter::once(None).chain(can.iter().copied().map(Some));
                let all = all.collect::<Vec<_>>();
                let now = all.iter().position(|w| *w == self.view(i)).unwrap_or(0);
                let next = match later {
                    true => (now + 1) % all.len(),
                    false => (now + all.len() - 1) % all.len(),
                };
                return self.act(doc, i, Do::View(all[next]), None);
            }
            Do::Only(what) => self.put(i, &[what]),
            Do::All => self.put(i, &can),
            Do::Automated | Do::Within => {
                let range = match act {
                    Do::Within => Some(within.ok_or("Select a range first")?),
                    _ => None,
                };
                let moves = |w: &What| w.is_automated(track, range.as_ref(), &self.sums);
                let all = can.into_iter().filter(moves).collect::<Vec<_>>();
                if all.is_empty() {
                    return Err("There is no automation to show");
                }
                self.put(i, &all);
            }
            Do::Step(id, up) => {
                let own = self.own.get_mut(&i).into_iter();
                if let Some(lane) = own.flat_map(|o| &mut o.lanes).find(|l| l.id == id) {
                    lane.high = tracks::stepped(lane.high, up);
                }
            }
            Do::High(id, high) => {
                let own = self.own.get_mut(&i).into_iter();
                let lanes = own.flat_map(|o| &mut o.lanes);
                let lanes = lanes.filter(|l| id.is_none_or(|id| l.id == id));
                lanes.for_each(|l| l.high = high);
            }
        }
        Ok(())
    }
    /// The button in the controls of a track, on its strip of colour.
    pub fn button(&self, ui: &mut egui::Ui, header: Rect, doc: &Session, i: usize) -> Option<Do> {
        let track = &doc.tracks[i];
        let can = What::lanes(track);
        if can.is_empty() {
            return None;
        }
        let (name, art) = match self.shown(i).is_empty() {
            true => ("Show Automation Lanes", "disclose-closed"),
            false => ("Hide Automation Lanes", "disclose-open"),
        };
        // Clear of the edge that changes the height.
        let foot = header.left_bottom() - vec2(0., 17.);
        let place = Rect::from_min_size(foot, vec2(13., 13.));
        let press = key(ui, place, Key::new(name, name));
        icons::mark(ui, place, art, LABEL);
        let mut act = press.clicked().then_some(Do::Toggle);
        egui::Popup::context_menu(&press).show(|ui| {
            window::scrolled(ui, |ui| {
                for what in can {
                    if ui.button(named(what, track, &self.sums)).clicked() {
                        act = Some(Do::Only(what));
                    }
                }
            });
        });
        act
    }
    /// The lanes below a track. `marked` is what is selected on it.
    /// Tells whether the pointer is on them.
    pub fn show(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        sight: &Sight,
        marked: Option<Range<u64>>,
    ) -> (Option<Do>, Option<Ask>, bool) {
        let lanes = self.shown(i);
        if lanes.is_empty() {
            return (None, None, false);
        }
        let size = vec2(sight.width, self.high(i));
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let (mut act, mut ask) = (None, None);
        let mut top = area.top();
        for (n, lane) in lanes.iter().enumerate() {
            let row = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), lane.high));
            top += lane.high;
            if !ui.is_rect_visible(row) {
                continue;
            }
            let [head, body] = row.split_left_right_at_x(sight.left).into();
            let trace = sight.riding.trace(sight.drawn, i, lane.what, &self.sums);
            paint(
                ui,
                body,
                sight,
                (i, lane.what),
                trace.as_ref(),
                marked.as_ref(),
                false,
            );
            if let Some(trace) = &trace {
                let own = (i, lane.id, lane.what);
                let hand = self.hand.as_ref();
                let did = lane_edit::show(ui, body, sight, own, trace, marked.as_ref(), hand);
                ask = did.or(ask);
            }
            let own = ui.push_id(("lane", i, lane.id), |ui| {
                controls(ui, head, sight, i, (lane, n, area.top()), &self.sums)
            });
            act = own.inner.or(act);
            let strip = Rect::from_min_size(head.min, vec2(13., (head.height() - 3.).max(0.)));
            let drag = ui.interact(
                strip,
                ui.id().with(("move automation lane", i, lane.id)),
                egui::Sense::drag(),
            );
            if drag.hovered() || drag.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            let released = drag.drag_stopped_by(egui::PointerButton::Primary);
            if (drag.dragged_by(egui::PointerButton::Primary) || released)
                && let Some(pos) = drag.interact_pointer_pos()
                && area.contains(pos)
            {
                let mut y = area.top();
                let mut at = 0;
                for other in lanes {
                    if pos.y < y + other.high * 0.5 {
                        break;
                    }
                    y += other.high;
                    at += 1;
                }
                ui.painter().hline(area.x_range(), y, (2., NUMBER));
                if released {
                    act = Some(Do::Move(lane.id, at));
                }
            }
            drag.on_hover_text("Drag to reorder automation lanes");
        }
        let at = ui.input(|i| i.pointer.latest_pos());
        (act, ask, at.is_some_and(|p| area.y_range().contains(p.y)))
    }
}
/// The name in a menu, orange if the control has automation.
fn named(what: What, track: &brotools_engine::Track, sums: &riding::Sums) -> egui::RichText {
    let name = egui::RichText::new(what.name(track));
    if what.suspended(track) {
        return name.italics();
    }
    match what.is_automated(track, None, sums) {
        true => name.color(ORANGE),
        false => name,
    }
}
/// `nth` is the lane, how many of the track are above it, and where these begin.
fn controls(
    ui: &mut egui::Ui,
    area: Rect,
    sight: &Sight,
    i: usize,
    nth: (&Lane, usize, f32),
    sums: &riding::Sums,
) -> Option<Do> {
    let (lane, above, top) = nth;
    let track = &sight.doc.tracks[i];
    let at = |top: f32, left: f32, h: f32, w: f32| {
        Rect::from_min_size(area.min + vec2(left, top), vec2(w, h))
    };
    let back = ui.interact(area, ui.id().with("back"), egui::Sense::click());
    let p = ui.painter();
    p.rect_filled(area, 0., SHADE);
    let strip = at(0., 0., lane.high, 13.);
    p.rect_filled(strip, 0., tracks::color(sight.doc, i).gamma_multiply(0.45));
    p.hline(area.x_range(), area.bottom() - 0.5, (1., RIM));
    p.vline(area.right() - 1., area.y_range(), (1., EDGE));
    let mut act = None;
    let heights = |ui: &mut egui::Ui, act: &mut Option<Do>| {
        for (name, high) in tracks::HEIGHTS {
            if ui.selectable_label(lane.high == high, name).clicked() {
                *act = Some(Do::High(alone(ui).then_some(lane.id), high));
                ui.close();
            }
        }
    };
    egui::Popup::context_menu(&back).show(|ui| heights(ui, &mut act));

    let name = lane.what.name(track);
    // A long name takes more of the head, as long as there is room for the buttons.
    let font = egui::FontId::proportional(10.);
    let long = ui.painter().layout_no_wrap(name.clone(), font, LABEL);
    let most = (area.width() - 52.).max(95.);
    let wide = (long.size().x + 21.).clamp(95., most);
    let place = at(3., 17., 15., wide);
    let press = tracks::field(ui, place, "Automation Type", "", true);
    let ink = match lane.what.is_automated(track, None, sums) {
        true => ORANGE,
        false => C::WHITE,
    };
    let room = Rect::from_min_max(place.min, place.max - vec2(12., 0.));
    tracks::fitted_label(
        ui,
        room.shrink2(vec2(4., 0.)),
        10.,
        ink,
        &name,
        lane.what.suspended(track),
    );
    let arrow = Rect::from_min_max(pos2(room.right(), place.top()), place.max);
    icons::mark(ui, arrow, "dropdown-small", LABEL);
    let keys = window::click_keys(&press);
    if press.clicked() && keys.command {
        return Some(Do::Suspend(lane.what, keys));
    }
    let how = if lane.what.suspended(track) {
        "resume"
    } else {
        "suspend"
    };
    let key = if cfg!(target_os = "macos") {
        "Command"
    } else {
        "Ctrl"
    };
    press
        .clone()
        .on_hover_text(format!("{name} · {key}-click to {how} automation"));
    window::choices(&press, |ui| {
        if matches!(lane.what, What::Volume | What::Send(_)) {
            ui.menu_button("Trim point at insertion", |ui| {
                let at = sight.cursor;
                let (gain, points) = match lane.what.slot() {
                    None => (track.trim_at(at), track.trim_points()),
                    Some(slot) => {
                        let Some(send) = track.routing.sends.get(slot) else {
                            return;
                        };
                        (send.trim_at(at), send.trim_points())
                    }
                };
                ui.label(format!("This lane only · {} dB", mix::written(gain)));
                let found = points.binary_search_by_key(&at, |p| p.frame).is_ok();
                for (label, value, enabled) in [
                    ("Insert at current level", Some(gain), !found),
                    ("Raise 1 dB", Some(gain * 10f32.powf(0.05)), gain > 0.),
                    ("Raise 0.1 dB", Some(gain * 10f32.powf(0.005)), gain > 0.),
                    ("Lower 0.1 dB", Some(gain * 10f32.powf(-0.005)), gain > 0.),
                    ("Lower 1 dB", Some(gain * 10f32.powf(-0.05)), gain > 0.),
                    ("Set to 0 dB", Some(1.), true),
                    ("Remove point", None, found),
                ] {
                    if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                        act = Some(Do::TrimPoint(lane.what, at, value));
                        ui.close();
                    }
                }
            });
        }
        for what in What::lanes(track) {
            let own = what == lane.what;
            // On the colour of what is chosen, orange cannot be read.
            let name = match own {
                true if !what.suspended(track) => what.name(track).into(),
                _ => named(what, track, sums),
            };
            if ui.selectable_label(own, name).clicked() {
                act = Some(Do::Turn(lane.id, what));
            }
        }
        ui.separator();
        for (name, choice) in [
            ("All Automation Lanes", Do::All),
            ("Lanes with Automation", Do::Automated),
            ("Lanes with Automation within Selection", Do::Within),
            ("Hide All Automation Lanes", Do::Hide),
        ] {
            if ui.button(name).clicked() {
                act = Some(choice);
            }
        }
        ui.separator();
        ui.menu_button("Lane Height", |ui| heights(ui, &mut act));
    });
    let less = Key::new(
        "Remove Lane",
        "Remove this lane · Ctrl hides the lanes of this track, Alt those of all tracks",
    );
    if window::plate(ui, at(3., 19. + wide, 15., 12.), less, "−").clicked() {
        let held = zooming::clicked_with(ui.ctx());
        act = Some(match (held.alt, held.command) {
            (true, _) => Do::HideAll,
            (_, true) => Do::Hide,
            _ => Do::Remove(lane.id),
        });
    }
    let more = Key::new("Add Lane", "Add a lane");
    if window::plate(ui, at(3., 33. + wide, 15., 12.), more, "+").clicked() {
        act = Some(Do::Add(lane.id));
    }
    if lane.high >= USUAL
        && let Some(value) = sight.riding.reads(sight.doc, i, lane.what, sight.cursor)
    {
        tracks::fitted(ui, at(21., 21., 15., 91.), 10., NUMBER, &value);
    }
    let edge = Rect::from_min_max(pos2(area.left(), area.bottom() - 3.), area.max);
    let grip = ui.interact(edge, ui.id().with("edge"), egui::Sense::drag());
    if grip.hovered() || grip.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if grip.dragged()
        && ui.input(|i| i.pointer.is_decidedly_dragging())
        && let Some(at) = grip.interact_pointer_pos()
    {
        // The lanes above change as well, so what they have together counts.
        let want = match alone(ui) {
            true => at.y - area.top(),
            false => (at.y - top) / (above + 1) as f32,
        };
        let off = |h: &(&str, f32)| (h.1 - want).abs();
        let near = tracks::HEIGHTS.into_iter();
        let near = near.min_by(|a, b| off(a).total_cmp(&off(b)));
        act = near
            .map(|n| Do::High(alone(ui).then_some(lane.id), n.1))
            .or(act);
    }
    act
}
/// The Start key means this lane alone.
fn alone(ui: &egui::Ui) -> bool {
    let held = ui.input(window::mouse_keys);
    start::is_held(held) && !held.command
}
fn paint(
    ui: &egui::Ui,
    lane: Rect,
    sight: &Sight,
    (i, what): (usize, What),
    trace: Option<&Trace>,
    marked: Option<&Range<u64>>,
    over: bool,
) {
    let p = ui.painter_at(lane);
    if !over {
        p.rect_filled(lane, 0., C::from_gray(19));
    }
    for &at in &sight.lines {
        p.vline(at, lane.y_range(), Stroke::new(1_f32, C::from_gray(42)));
    }
    for &at in sight.divisions {
        p.vline(at, lane.y_range(), Stroke::new(1_f32, C::from_gray(34)));
    }
    let foot = Stroke::new(1_f32, C::from_gray(60));
    p.hline(lane.x_range(), lane.bottom() - 0.5, foot);
    if let Some(trace) = trace {
        let y = |part: f32| height(lane, part);
        for (part, word) in trace.marks() {
            p.hline(
                lane.x_range(),
                y(part),
                Stroke::new(1_f32, C::from_gray(52)),
            );
            if lane.height() >= tracks::HEIGHTS[2].1 {
                let align = match part {
                    p if p >= 1. => Align2::LEFT_TOP,
                    p if p <= 0. => Align2::LEFT_BOTTOM,
                    _ => Align2::LEFT_CENTER,
                };
                let at = pos2(lane.left() + 3., y(part));
                p.text(at, align, word, FontId::proportional(9.), DIM);
            }
        }
        let still =
            trace.suspended() || sight.doc.tracks[i].is_automation_off() || !sight.doc.is_active(i);
        let ink = match still {
            true if over => C::from_gray(170),
            true => C::from_gray(110),
            // It has to stand out from the clips.
            false if over => C::WHITE,
            false => tracks::color(sight.doc, i),
        };
        let visible = lane.intersect(p.clip_rect());
        if visible.is_positive() && trace.trim_levels((sight.frame)(visible.left())).is_some() {
            let mut paths = [vec![], vec![]];
            let samples = (visible.width().ceil() as usize).clamp(1, 8192);
            for i in 0..=samples {
                let x = egui::lerp(visible.x_range(), i as f32 / samples as f32);
                if let Some(parts) = trace.trim_levels((sight.frame)(x)) {
                    for (path, part) in paths.iter_mut().zip(parts) {
                        path.push(pos2(x, y(part)));
                    }
                }
            }
            let colors = [C::from_rgb(240, 184, 68), C::from_rgb(86, 217, 236)];
            for (path, color) in paths.into_iter().zip(colors) {
                let ink = if still {
                    color.gamma_multiply(0.48)
                } else {
                    color
                };
                p.add(egui::Shape::line(path, Stroke::new(1_f32, ink)));
            }
        }
        if visible.is_positive()
            && let Some((pan, axis)) = what.room(&sight.drawn.tracks[i])
            && let Some(mut sample) = pan.composite(axis)
        {
            let samples = (visible.width() / STEP).ceil().clamp(1., 4096.) as usize;
            let path = (0..=samples)
                .map(|n| {
                    let x = egui::lerp(visible.x_range(), n as f32 / samples as f32);
                    pos2(x, y(sample((sight.frame)(x))))
                })
                .collect();
            let color = C::from_rgb(86, 217, 236);
            let color = if still {
                color.gamma_multiply(0.48)
            } else {
                color
            };
            p.add(egui::Shape::line(path, Stroke::new(1_f32, color)));
        }
        let (line, dots) = drawn(trace, lane, sight.x, sight.frame);
        p.add(egui::Shape::line(line, Stroke::new(1.5_f32, ink)));
        for dot in dots {
            p.circle_filled(dot, 2.5, ink);
        }
    }
    if let Some(range) = marked {
        let part = (sight.x)(range.start)..=(sight.x)(range.end);
        let shade = C::from_rgba_unmultiplied(238, 242, 246, 56);
        p.rect_filled(Rect::from_x_y_ranges(part, lane.y_range()), 0., shade);
    }
    let white = Stroke::new(1_f32, C::WHITE);
    p.vline((sight.x)(sight.cursor), lane.y_range(), white);
}
/// The other way round.
pub(super) fn part_at(lane: Rect, y: f32) -> f32 {
    (lane.bottom() - RIM_ROOM - y) / (lane.height() - 2. * RIM_ROOM)
}
pub(super) fn height(lane: Rect, part: f32) -> f32 {
    lane.bottom() - RIM_ROOM - part * (lane.height() - 2. * RIM_ROOM)
}
/// The curve in a lane, and its points if they are far enough apart. The work
/// is bounded by the width of the lane, however many points there are.
fn drawn(
    trace: &Trace,
    lane: Rect,
    x: &dyn Fn(u64) -> f32,
    frame: &dyn Fn(f32) -> u64,
) -> (Vec<Pos2>, Vec<Pos2>) {
    let spot = |at: f32, part: f32| pos2(at, height(lane, part));
    let mut line = Vec::new();
    // Between two pixels can be less than a frame. Each frame is drawn where it
    // is, and one more at both sides.
    let mut first = frame(lane.left()).saturating_sub(1);
    let last = frame(lane.right()).saturating_add(1);
    let mut n = trace.before(first);
    let all = trace.before(last) - n;
    let few = all as f32 <= lane.width() / 8.;
    let mut dots = Vec::new();
    let mut from = lane.left();
    while from < lane.right() {
        let to = (from + STEP).min(lane.right());
        let next = match to < lane.right() {
            true => frame(to).max(first),
            false => last,
        };
        let end = trace.before(next).max(n);
        // A point that is right here is drawn below, with the jump to it.
        if next > first && (end == n || trace.point(n).0 != first) {
            line.push(spot(x(first), trace.at(first)));
        }
        let shown = match end - n > DENSE {
            false => (n..end).collect(),
            true => {
                let [low, high] = trace.ends(n..end);
                vec![n, low.min(high), low.max(high), end - 1]
            }
        };
        for k in shown {
            let (at, part) = trace.point(k);
            if let Some(held) = trace.held(k) {
                line.push(spot(x(at), held));
            }
            line.push(spot(x(at), part));
            if few {
                dots.push(spot(x(at), part));
            }
        }
        (n, from, first) = (end, to, next);
    }
    line.push(spot(x(last), trace.at(last)));
    (line, dots)
}
impl Studio {
    pub(super) fn answer_lane(&mut self, i: usize, ask: Ask) {
        match ask {
            Ask::Hold(hand) => {
                self.work_in_lane(i, hand.lane, hand.trims());
                self.auto_lanes.hand = Some(hand);
            }
            Ask::Done(hand) => {
                self.work_in_lane(i, hand.lane, hand.trims());
                self.auto_lanes.hand = None;
                if let Err(e) = self.edit_lane(&hand) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Select(lane, at) => {
                self.choose_lane(i);
                self.span = Some(tools::Span::new(i, at).in_lane(Some(lane)));
                self.drag = Some(tools::Drag::Select);
            }
            Ask::Between(lane, from, to) => {
                self.choose_lane(i);
                let range = from..to.unwrap_or(self.end).max(from);
                let span = tools::Span::over(i..=i, &range).in_lane(Some(lane));
                if let Err(e) = self.mark(span) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Touch(lane, why) => {
                self.work_in_lane(i, lane, None);
                if let Some(why) = why {
                    self.status = why;
                }
            }
            Ask::Look(lane) => self.look_in_lane(i, lane),
            // The window does these, as on a track.
            Ask::Seek(..) | Ask::Zoom(..) => {}
        }
    }
    /// As a press on the track itself.
    pub(super) fn choose_lane(&mut self, i: usize) {
        self.paste_target = Some(i);
        self.board.pick(i);
        self.editors.edit.let_go();
        self.selection = None;
        self.span = None;
    }
    pub(super) fn choose_track_view(&mut self, i: usize, view: Option<What>) {
        let Some(doc) = &self.doc else { return };
        let Some(source) = doc.tracks.get(i) else {
            return;
        };
        let rows = doc.edit_tracks(&[i].into());
        let peers = rows
            .into_iter()
            .filter_map(|j| {
                let track = &doc.tracks[j];
                if (j != i && !board::seen(doc, j)) || track.kind() == brotools_engine::Kind::Folder
                {
                    return None;
                }
                let next = match view {
                    Some(what) if j != i => Some(what.on(source, track)?),
                    _ => view,
                };
                next.is_none_or(|what| What::lanes(track).contains(&what))
                    .then_some((j, next))
            })
            .collect::<Vec<_>>();
        for (row, what) in peers {
            self.do_lanes(row, Do::View(what));
        }
    }
    fn suspend_lane(&mut self, i: usize, what: What, keys: egui::Modifiers) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let lead = doc.tracks.get(i).ok_or("choose a track")?;
        if !what.has_lane(lead) {
            return Err("choose an automation lane".into());
        }
        if what.is_frozen(lead) {
            return Err("Unfreeze the track first".into());
        }
        let on = !what.suspended(lead);
        let rows = if keys.alt {
            (0..doc.tracks.len()).collect()
        } else if start::is_held(keys) {
            [i].into()
        } else {
            doc.edit_tracks(&[i].into())
        };
        let mut changes = std::collections::BTreeSet::new();
        for row in rows {
            let track = &doc.tracks[row];
            let targets = if keys.shift {
                What::lanes(track)
            } else {
                let target = if row == i {
                    Some(what)
                } else {
                    what.on(lead, track)
                };
                target.filter(|w| w.has_lane(track)).into_iter().collect()
            };
            for w in targets {
                if !w.is_frozen(track) && w.suspended(track) != on {
                    changes.insert((row, w));
                }
            }
        }
        // End only the affected writes before rebuilding playback. Edits of the
        // underlying curves and other controls in the pass stay independent.
        self.hold_back(|_, _, row, w| changes.contains(&(row, w)));
        self.commit_pending_mix();
        let mut next = self.doc.clone().ok_or("open a session")?;
        for (row, w) in changes {
            w.set_suspended(&mut next.tracks[row], on);
        }
        if self.put_curves(next)? {
            self.riding.let_barred_go(self.doc.as_ref());
            self.ready_writes();
            self.status = if on {
                "Automation suspended"
            } else {
                "Automation resumed"
            }
            .into();
        }
        Ok(())
    }
    pub(super) fn do_lanes(&mut self, i: usize, act: Do) {
        if let Do::TrimPoint(what, frame, value) = act {
            if let Err(e) = self.edit_trim_point(i, what, frame, value) {
                self.status = format!("Error · {e}");
            }
            return;
        }
        if let Do::Suspend(what, keys) = act {
            if let Err(e) = self.suspend_lane(i, what, keys) {
                self.status = format!("Error · {e}");
            }
            return;
        }
        let drawn = self.span.as_ref().map(tools::Span::range);
        let drawn = drawn.filter(|r| !r.is_empty());
        let within = match act {
            Do::Within => drawn.or_else(|| Some(self.area().ok()?.span().range())),
            _ => None,
        };
        let Some(doc) = &self.doc else { return };
        let view = |all: &Lanes| all.views.get(&i).map(|l| l.id);
        let shown = view(&self.auto_lanes);
        if let Err(e) = self.auto_lanes.act(doc, i, act, within) {
            self.status = e.into();
        }
        if view(&self.auto_lanes) != shown {
            // Whatever the mouse holds belongs to what was there.
            self.hush_scrub();
            (self.drag, self.auto_lanes.hand) = (None, None);
            self.editors.edit.cancel();
            if let Some(detective) = &mut self.editing.detective {
                detective.let_go();
            }
        }
        // The lane that shows another control now.
        let turned = match act {
            Do::Turn(id, what) => Some((id, what)),
            Do::View(_) | Do::LastView | Do::NextView(_) => shown.zip(self.auto_lanes.view(i)),
            _ => None,
        };
        let was = self.span.clone();
        // What is selected now is in the lane that is turned, and stays there.
        if let (Some((id, what)), Some(span)) = (turned, &self.span)
            && (span.lane(), *span.tracks().start()) == (Some(id), i)
            && !self.lane_shown(Some(span))
        {
            let lane = self.auto_lanes.newest(i, what);
            self.span = self.span.take().map(|s| s.in_lane(lane));
        }
        // Once its lane is closed the range is one of the track, for good. So is
        // the one that Zoom Toggle brings back.
        if !self.lane_shown(self.span.as_ref()) {
            self.span = self.span.take().map(|s| s.leave_lane(self.end));
        }
        // The point that Zoom Toggle left is still the same one.
        if let Some((was, now)) = was.as_ref().zip(self.span.as_ref()) {
            self.zooming.toggle.carry_point(was, now);
        }
        if let Some(kept) = self.zooming.toggle.span()
            && !self.lane_shown(Some(kept))
        {
            let turned = match turned {
                Some((id, what)) if kept.lane() == Some(id) => {
                    self.auto_lanes.newest(*kept.tracks().start(), what)
                }
                _ => None,
            };
            self.zooming.toggle.move_lane(turned, self.end);
        }
    }
    /// Whether the lane that this was made in can be seen, if it was made in one.
    pub(super) fn lane_shown(&self, span: Option<&tools::Span>) -> bool {
        let own = span.and_then(|s| Some((*s.tracks().start(), s.lane()?)));
        let there = |(i, lane)| self.lane_at(self.doc.as_ref()?, i, lane);
        own.is_none_or(|own| there(own).is_some())
    }
}

#[cfg(test)]
#[path = "auto_lanes_tests.rs"]
mod tests;
