//! The lanes under the notes: velocities as stalks, controllers as steps.
use super::*;
use brotools_engine::{
    Controller,
    midi::{Event, Score},
};
use egui::Pos2;
use roll::{Edits, Hand, Id, Kit, Shape};
use rulers::Bars;
use skin::*;
use std::{collections::BTreeSet, ops::Range};

pub(super) const HEADER: f32 = 135.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum What {
    Velocity,
    /// One controller of one track, on one channel.
    Values(usize, Controller, u8),
}
#[derive(Clone)]
pub(super) struct Lane {
    pub what: What,
    pub high: f32,
    pull: Option<Pull>,
}
impl Lane {
    pub fn new(what: What) -> Self {
        Self {
            what,
            high: tracks::MEDIUM,
            pull: None,
        }
    }
    /// Whether its track is in view.
    pub fn shown(&self, tracks: &BTreeSet<usize>) -> bool {
        match self.what {
            What::Velocity => true,
            What::Values(t, ..) => tracks.contains(&t),
        }
    }
    pub fn cancel(&mut self) -> bool {
        self.pull.take().is_some()
    }
}
#[derive(Clone)]
struct Pull {
    way: Way,
    from: Pos2,
    /// Ticks and values the free hand went through.
    path: Vec<(u64, f32)>,
    /// The tracks in reach as they were. Points are known by their order.
    seen: Vec<(usize, Arc<Vec<Event>>)>,
}
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// The stalk or step that was taken hold of.
    Hold(usize),
    /// Everything chosen, up or down.
    Scale,
    Draw,
    Span,
    Nothing,
}

/// Values that take the place of everything in a range of ticks.
type Drawn = (Range<u64>, Vec<(u64, u16)>);

pub(super) enum LaneDid {
    Edit(Edits),
    Values(Range<u64>, Vec<(u64, u16)>),
    /// Move one controller event, or remove it.
    Point(usize, Option<(u64, u16)>),
    Seek(u64),
    /// A stroke turns more often than can be drawn.
    TooLong,
    /// Notes chosen by their stalk or by time.
    Choose(BTreeSet<Id>, Option<Range<u64>>),
    Remove,
    Add,
    Show(What),
}
/// What a lane needs to know of its window.
pub(super) struct Sight<'a> {
    pub doc: &'a Session,
    pub score: &'a Score,
    pub tracks: &'a [usize],
    pub x: &'a dyn Fn(u64) -> f32,
    pub tick: &'a dyn Fn(f32) -> u64,
    pub snap: &'a dyn Fn(u64) -> u64,
    pub grid: roll::Value,
    pub bars: &'a Bars<'a>,
    pub kit: Kit,
    pub shape: Shape,
    pub hand: &'a Hand,
    pub tint: &'a dyn Fn(usize, u8) -> C,
}

/// The names of controllers that have a common use.
pub(super) fn title(kind: Controller) -> String {
    let n = match kind {
        Controller::PitchBend => return "pitch bend".into(),
        Controller::Pressure => return "mono aftertouch".into(),
        Controller::Number(n) => n,
    };
    let name = match n {
        0 => "bank select",
        1 => "mod wheel",
        2 => "breath",
        4 => "foot controller",
        5 => "portamento time",
        7 => "volume",
        8 => "balance",
        10 => "pan",
        11 => "expression",
        64 => "sustain",
        65 => "portamento",
        66 => "sostenuto",
        67 => "soft pedal",
        71 => "resonance",
        74 => "brightness",
        _ => "controller",
    };
    format!("{name} ({n})")
}
pub(super) const USUAL: [Controller; 9] = [
    Controller::Number(7),
    Controller::Number(10),
    Controller::PitchBend,
    Controller::Pressure,
    Controller::Number(1),
    Controller::Number(2),
    Controller::Number(4),
    Controller::Number(11),
    Controller::Number(64),
];

/// Draw one lane and follow the mouse in it.
pub(super) fn show(ui: &mut egui::Ui, area: Rect, lane: &mut Lane, sight: &Sight) -> Vec<LaneDid> {
    let mut did = Vec::new();
    let head = Rect::from_min_size(area.min, vec2(HEADER, area.height()));
    header(ui, head, lane, sight, &mut did);
    let field = Rect::from_min_max(pos2(head.right() + 1., area.top()), area.max);
    let p = ui.painter_at(field);
    p.rect_filled(field, 0., C::from_gray(24));
    let inner = field.shrink2(vec2(0., 5.));
    let most = match lane.what {
        What::Velocity => 127.,
        What::Values(_, kind, _) => f32::from(kind.most()),
    };
    let y = |v: f32| inner.bottom() - inner.height() * v / most;
    let value = |y: f32| ((inner.bottom() - y) / inner.height() * most).clamp(0., most);
    p.hline(field.x_range(), y(most / 2.), (1., C::from_gray(44)));
    let chosen = match lane.what {
        What::Velocity => sight.hand.span.clone(),
        What::Values(track, ..) => sight.hand.time_on(track).cloned(),
    };
    if let Some(span) = &chosen {
        let across = (sight.x)(span.start)..=(sight.x)(span.end);
        let place = Rect::from_x_y_ranges(across, field.y_range());
        p.rect_filled(place, 0., C::from_white_alpha(40));
    }
    let editable = field.with_min_x(field.left().max((sight.x)(0)));
    let touch = ui.interact(
        editable,
        ui.id().with("values"),
        egui::Sense::click_and_drag(),
    );
    let (origin, now, m) = ui.input(|i| {
        let p = &i.pointer;
        (p.press_origin(), p.latest_pos(), window::mouse_keys(i))
    });
    // Everything that can be taken hold of, by where it is.
    let mut points: Vec<(Pos2, u64, f32, Id)> = Vec::new();
    match lane.what {
        What::Velocity => {
            for &t in sight.tracks {
                let events = roll::events(sight.doc, t);
                for n in sight.score.notes.get(t).into_iter().flatten() {
                    let (tick, v) = (events[n.on].tick, f32::from(n.velocity));
                    points.push((pos2((sight.x)(tick), y(v)), tick, v, (t, n.on)));
                }
            }
        }
        What::Values(t, kind, channel) => {
            let midi = sight.doc.tracks.get(t).and_then(|t| t.midi.as_ref());
            for (at, tick, v) in midi.map(|m| m.points(kind, channel)).unwrap_or_default() {
                let v = f32::from(v);
                points.push((pos2((sight.x)(tick), y(v)), tick, v, (t, at)));
            }
        }
    }
    let velocity = lane.what == What::Velocity;
    let seen = sources(lane.what, sight);
    if lane.pull.as_ref().is_some_and(|p| !same(&p.seen, &seen)) {
        // Undo or another window changed what was taken hold of.
        lane.pull = None;
    }
    let hit = |at: Pos2| {
        let near = points.iter().enumerate().filter_map(|(n, p)| {
            let away = at - p.0;
            // A stalk can be taken along its whole length.
            let on = away.x.abs() <= 4. && (away.y.abs() <= 6. || velocity && away.y > 0.);
            on.then_some((n, away.length()))
        });
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|n| n.0)
    };
    // Beyond the last tick there is no place to edit. The lane is still drawn.
    let beyond = now.is_some_and(|at| (sight.tick)(at.x) > Bars::LAST);
    let beyond = beyond && touch.contains_pointer();
    if beyond {
        lane.pull = None;
    }
    let start = start::is_held(m) && !m.command;
    let kit = if sight.kit == Kit::Smart && start {
        Kit::Pencil
    } else {
        sight.kit
    };
    let way = |at: Pos2| match (kit, hit(at)) {
        (Kit::Pencil, _) if !m.alt => Way::Draw,
        (Kit::Select, _) => Way::Span,
        (Kit::Trim, Some(n)) if velocity => Way::Hold(n),
        (Kit::Trim, _) if !velocity => Way::Scale,
        (Kit::Smart | Kit::Grab, Some(n)) => Way::Hold(n),
        (Kit::Smart, None) => Way::Span,
        _ => Way::Nothing,
    };
    if let Some(at) = touch.hover_pos()
        && lane.pull.is_none()
        && !beyond
    {
        use egui::CursorIcon as I;
        ui.ctx().set_cursor_icon(match way(at) {
            Way::Hold(_) | Way::Scale => I::ResizeVertical,
            Way::Draw => I::Crosshair,
            Way::Span => I::Text,
            Way::Nothing => I::Default,
        });
    }
    if touch.drag_started_by(egui::PointerButton::Primary)
        && let Some(from) = origin
        && !beyond
    {
        lane.pull = Some(Pull {
            way: way(from),
            from,
            path: vec![((sight.tick)(from.x), value(from.y))],
            seen,
        });
    }
    if touch.clicked()
        && let Some(at) = touch.interact_pointer_pos()
        && !beyond
    {
        click(
            lane,
            sight,
            &points,
            hit(at),
            at,
            (kit, m),
            value(at.y),
            &mut did,
        );
    }
    let mut edits = Edits::new();
    let mut drawn: Option<Drawn> = None;
    let mut long = false;
    let mut held: Option<(usize, (u64, u16))> = None;
    // The toolkit ends a drag on Escape as if the button had been let go.
    if tools::escaped(ui.ctx()) {
        lane.cancel();
    }
    if let Some(mut pull) = lane.pull.take()
        && (touch.dragged() || touch.drag_stopped())
        && let Some(to) = now
    {
        let to = to.clamp(field.min, field.max);
        let here = ((sight.tick)(to.x), value(to.y));
        if pull.path.last() != Some(&here) {
            pull.path.push(here);
        }
        let by = value(to.y) - value(pull.from.y);
        match (pull.way, lane.what) {
            (Way::Span, _) => {
                let ends = [pull.from.x, to.x].map(|x| (sight.snap)((sight.tick)(x)));
                let range = ends[0].min(ends[1])..ends[0].max(ends[1]);
                let inside = points.iter().filter(|p| range.contains(&p.1));
                let mut chosen: BTreeSet<Id> = inside.map(|p| p.3).collect();
                if !velocity {
                    chosen = roll::begun(sight.doc, sight.score, sight.tracks, &range);
                }
                did.push(LaneDid::Choose(chosen, Some(range.clone())));
                if touch.drag_stopped() {
                    did.push(LaneDid::Seek(range.start));
                }
            }
            (Way::Hold(n), What::Velocity) => {
                let own = points.get(n).map(|p| p.3);
                let mut chosen = sight.hand.chosen.clone();
                if let Some(id) = own.filter(|id| !chosen.contains(id)) {
                    chosen = BTreeSet::from([id]);
                    did.push(LaneDid::Choose(chosen.clone(), None));
                }
                for id in chosen {
                    let Some(note) = roll::read(sight.doc, sight.score, id) else {
                        continue;
                    };
                    let new = roll::louder(note, by.round() as i32);
                    if new != note {
                        edits.push((id.0, (Some(id.1), Some(new))));
                    }
                }
            }
            (Way::Draw, What::Velocity) => {
                let reach = reach(&pull.path);
                let turns = edges(sight, &reach);
                long = turns.is_none();
                let edges = turns.unwrap_or_default();
                for p in points.iter().filter(|p| !long && reach.contains(&p.1)) {
                    let id = p.3;
                    let only = &sight.hand.chosen;
                    if !only.is_empty() && !only.contains(&id) {
                        continue;
                    }
                    let Some(note) = roll::read(sight.doc, sight.score, id) else {
                        continue;
                    };
                    let v = stroke(sight, &pull.path, &edges, p.1)
                        .round()
                        .clamp(1., 127.) as u8;
                    if v != note.velocity {
                        let new = brotools_engine::midi::NoteEdit {
                            velocity: v,
                            ..note
                        };
                        edits.push((id.0, (Some(id.1), Some(new))));
                    }
                }
            }
            (Way::Hold(n), What::Values(..)) => {
                if let Some(p) = points.get(n) {
                    // A step stays between its neighbours, and with those that
                    // share its moment.
                    let low = n.checked_sub(1).map_or(0, |n| (points[n].1 + 1).min(p.1));
                    let high = points.get(n + 1);
                    let high = high.map_or(u64::MAX, |next| next.1.saturating_sub(1).max(p.1));
                    let along = here.0 as i64 - pull.path[0].0 as i64;
                    let mut at = (p.1).saturating_add_signed(along);
                    if m.command && m.shift || (to.x - pull.from.x).abs() < 3. {
                        at = p.1;
                    } else {
                        at = (sight.snap)(at);
                    }
                    let at = at.min(high).max(low);
                    let v = (p.2 + by).round().clamp(0., most) as u16;
                    held = Some((n, (at, v)));
                }
            }
            (Way::Scale, What::Values(..)) => {
                let range = chosen.clone().unwrap_or_else(|| {
                    // Without a selection, the step under the mouse.
                    let at = pull.path[0].0;
                    let n = points.partition_point(|p| p.1 <= at);
                    let p = n.checked_sub(1).map_or(0, |n| points[n].1);
                    p..p + 1
                });
                let moved: Vec<_> = points
                    .iter()
                    .filter(|p| range.contains(&p.1))
                    .map(|p| (p.1, (p.2 + by).round().clamp(0., most) as u16))
                    .collect();
                if !moved.is_empty() {
                    drawn = Some((range, moved));
                }
            }
            (Way::Draw, What::Values(..)) => {
                drawn = strokes(sight, &pull.path);
                long = drawn.is_none();
            }
            _ => {}
        }
        if touch.drag_stopped() {
            if long {
                did.push(LaneDid::TooLong);
            }
            if !edits.is_empty() {
                did.push(LaneDid::Edit(std::mem::take(&mut edits)));
            }
            if let Some((range, points)) = drawn.take() {
                did.push(LaneDid::Values(range, points));
            }
            if let Some((n, to)) = held.take()
                && to != (points[n].1, points[n].2 as u16)
            {
                did.push(LaneDid::Point(points[n].3.1, Some(to)));
            }
        } else {
            lane.pull = Some(pull);
        }
    }
    // The state as it would be after the drag.
    match lane.what {
        What::Velocity => {
            for (at, tick, v, id) in &points {
                if at.x < field.left() - 5. || at.x > field.right() + 5. {
                    continue;
                }
                let new = edits.iter().find(|e| e.0 == id.0 && e.1.0 == Some(id.1));
                let v = new
                    .and_then(|e| e.1.1)
                    .map_or(*v, |n| f32::from(n.velocity));
                let on = sight.hand.chosen.contains(id);
                let color = if on {
                    C::WHITE
                } else {
                    (sight.tint)(id.0, v as u8)
                };
                let top = pos2((sight.x)(*tick), y(v));
                p.vline(top.x, top.y..=field.bottom(), Stroke::new(1.5_f32, color));
                let gem = [vec2(0., -4.), vec2(3.5, 0.), vec2(0., 4.), vec2(-3.5, 0.)];
                let gem = gem.map(|o| top + o).to_vec();
                p.add(egui::Shape::convex_polygon(gem, color, Stroke::NONE));
            }
        }
        What::Values(t, kind, _) => {
            let mut all: Vec<(u64, f32)> = points.iter().map(|p| (p.1, p.2)).collect();
            if let Some((n, (tick, v))) = held {
                all[n] = (tick, f32::from(v));
            }
            if let Some((range, new)) = drawn {
                all.retain(|p| !range.contains(&p.0));
                all.extend(new.iter().map(|p| (p.0, f32::from(p.1))));
                all.sort_by_key(|p| p.0);
            }
            let color = tracks::color(sight.doc, t);
            let line = Stroke::new(1.5_f32, color);
            let mut from = pos2(field.left(), y(f32::from(kind.rest())));
            let dense = all.len() as f32 > field.width();
            for (tick, v) in all {
                let at = pos2((sight.x)(tick), y(v));
                if at.x > field.right() + 5. {
                    break;
                }
                if at.x >= field.left() {
                    p.hline(from.x..=at.x, from.y, line);
                    p.vline(at.x, from.y.min(at.y)..=from.y.max(at.y), line);
                    let on = chosen.as_ref().is_some_and(|s| s.contains(&tick));
                    if !dense {
                        p.circle_filled(at, 2.5, if on { C::WHITE } else { color });
                    }
                }
                from = pos2(at.x.max(field.left()), at.y);
            }
            p.hline(from.x..=field.right(), from.y, line);
        }
    }
    if lane.pull.is_some()
        && let Some(at) = now
    {
        let words = match lane.what {
            What::Values(_, Controller::PitchBend, _) => {
                format!("{:+}", value(at.y).round() as i32 - 8192)
            }
            _ => format!("{:.0}", value(at.y)),
        };
        let place = at.clamp(field.min, field.max) + vec2(12., -8.);
        p.text(
            place,
            Align2::LEFT_CENTER,
            words,
            FontId::proportional(11.),
            C::WHITE,
        );
    }
    ui.painter()
        .hline(area.x_range(), area.top() + 0.5, (1., RIM));
    did
}

#[allow(clippy::too_many_arguments)]
fn click(
    lane: &Lane,
    sight: &Sight,
    points: &[(Pos2, u64, f32, Id)],
    hit: Option<usize>,
    at: Pos2,
    (kit, m): (Kit, egui::Modifiers),
    value: f32,
    did: &mut Vec<LaneDid>,
) {
    let tick = (sight.tick)(at.x);
    let point = hit.map(|n| points[n]);
    match (lane.what, kit, point) {
        (What::Velocity, Kit::Pencil, Some((.., id))) => {
            if let Some(note) = roll::read(sight.doc, sight.score, id) {
                let velocity = value.round().clamp(1., 127.) as u8;
                let new = brotools_engine::midi::NoteEdit { velocity, ..note };
                did.push(LaneDid::Edit(vec![(id.0, (Some(id.1), Some(new)))]));
            }
        }
        (What::Velocity, Kit::Pencil, None) => {}
        (What::Velocity, _, Some((.., id))) => {
            let mut chosen = match m.shift {
                true => sight.hand.chosen.clone(),
                false => BTreeSet::new(),
            };
            if !(m.shift && chosen.remove(&id)) {
                chosen.insert(id);
            }
            did.push(LaneDid::Choose(chosen, None));
        }
        (What::Values(..), Kit::Smart | Kit::Grab | Kit::Pencil, Some((.., (_, at)))) if m.alt => {
            did.push(LaneDid::Point(at, None));
        }
        (What::Values(..), Kit::Grab | Kit::Pencil, _) if !m.alt => {
            let t = if kit == Kit::Pencil {
                tick
            } else {
                point.map_or((sight.snap)(tick), |p| p.1)
            };
            if kit == Kit::Pencil || point.is_none() {
                did.push(LaneDid::Values(t..t + 1, vec![(t, value.round() as u16)]));
            }
        }
        (_, Kit::Smart | Kit::Select, None) => {
            did.push(LaneDid::Choose(BTreeSet::new(), None));
            did.push(LaneDid::Seek((sight.snap)(tick)));
        }
        _ => {}
    }
}
/// The events a lane shows.
fn sources(what: What, sight: &Sight) -> Vec<(usize, Arc<Vec<Event>>)> {
    let tracks = match &what {
        What::Velocity => sight.tracks,
        What::Values(t, ..) => std::slice::from_ref(t),
    };
    let own = tracks.iter().filter_map(|&t| {
        let midi = sight.doc.tracks.get(t)?.midi.as_ref()?;
        Some((t, midi.events.clone()))
    });
    own.collect()
}
fn same(a: &[(usize, Arc<Vec<Event>>)], b: &[(usize, Arc<Vec<Event>>)]) -> bool {
    let mut both = a.iter().zip(b);
    a.len() == b.len() && both.all(|(a, b)| a.0 == b.0 && Arc::ptr_eq(&a.1, &b.1))
}
fn reach(path: &[(u64, f32)]) -> std::ops::RangeInclusive<u64> {
    let ticks = path.iter().map(|p| p.0);
    ticks.clone().min().unwrap_or(0)..=ticks.max().unwrap_or(0)
}
/// Where a pattern turns, unless that is too often. Other strokes do not turn.
fn edges(sight: &Sight, reach: &std::ops::RangeInclusive<u64>) -> Option<Vec<u64>> {
    match sight.shape {
        Shape::Free | Shape::Line => Some(vec![]),
        _ => sight.grid.edges(reach, sight.bars),
    }
}
/// The value of the pencil's stroke at a tick.
fn stroke(sight: &Sight, path: &[(u64, f32)], edges: &[u64], tick: u64) -> f32 {
    let (first, last) = (path[0], path[path.len() - 1]);
    if sight.shape != Shape::Free {
        return sight.shape.value(first, last, edges, tick);
    }
    // The last time the hand passed this place counts.
    let passed = |w: &&[(u64, f32)]| (w[0].0.min(w[1].0)..=w[0].0.max(w[1].0)).contains(&tick);
    let part = path.windows(2).rev().find(passed);
    part.map_or(last.1, |w| Shape::Line.value(w[0], w[1], &[], tick))
}
/// A stroke as steps close enough for the ear, without repeats.
fn strokes(sight: &Sight, path: &[(u64, f32)]) -> Option<Drawn> {
    let reach = reach(path);
    let ppq = sight.doc.tracks.iter().find_map(|t| t.midi.as_ref());
    // Ten milliseconds at 120 beats, or coarser on very long strokes.
    let fine = ppq.map_or(10, |m| u64::from(m.ppq) / 50).max(1);
    let step = fine.max((reach.end() - reach.start()) / 20_000);
    let edges = edges(sight, &reach)?;
    let mut turns = edges.iter().copied().peekable();
    let mut out: Vec<(u64, u16)> = Vec::new();
    let mut at = *reach.start();
    loop {
        let v = stroke(sight, path, &edges, at).round().max(0.) as u16;
        if out.last().is_none_or(|l| l.1 != v) {
            out.push((at, v));
        }
        if at >= *reach.end() {
            break;
        }
        while turns.next_if(|t| *t <= at).is_some() {}
        // Patterns turn on the line itself, not on the next step.
        let turn = turns.peek().copied().unwrap_or(u64::MAX);
        at = at.saturating_add(step).min(turn).min(*reach.end());
    }
    Some((*reach.start()..reach.end().saturating_add(1), out))
}

fn header(ui: &mut egui::Ui, area: Rect, lane: &Lane, sight: &Sight, did: &mut Vec<LaneDid>) {
    let p = ui.painter();
    p.rect_filled(area, 0., C::from_gray(73));
    let track = match lane.what {
        What::Values(t, ..) => Some(t),
        What::Velocity => None,
    };
    let strip = Rect::from_min_size(area.min, vec2(13., area.height()));
    let shade = track.map_or(FACE, |t| tracks::color(sight.doc, t));
    p.rect_filled(strip, 0., shade.gamma_multiply(0.8));
    let at = |top: f32, left: f32, high: f32, wide: f32| {
        Rect::from_min_size(area.min + vec2(left, top), vec2(wide, high))
    };
    for (name, sign, help, top, act) in [
        ("Remove Lane", "−", "Remove this lane", 2., LaneDid::Remove),
        ("Add Lane", "+", "Add a lane below", 16., LaneDid::Add),
    ] {
        let place = at(top, 0., 12., 13.);
        let press = key(ui, place, Key::new(name, help));
        text(
            ui,
            place.center(),
            Align2::CENTER_CENTER,
            11.,
            C::WHITE,
            sign,
        );
        if press.clicked() {
            did.push(act);
        }
    }
    let name = match lane.what {
        What::Velocity => "velocity".into(),
        What::Values(_, kind, _) => title(kind),
    };
    let place = at(3., 18., 17., 100.);
    let press = ui.interact(place, ui.id().with("lane type"), egui::Sense::click());
    press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Lane type"));
    let face = if press.hovered() { FACE_OVER } else { FACE };
    ui.painter().rect_filled(place, 2., face);
    let words = place.with_max_x(place.right() - 12.);
    let cut = ui.painter().with_clip_rect(words);
    cut.text(
        words.left_center() + vec2(4., 0.),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(10.),
        C::WHITE,
    );
    icons::mark(ui, at(3., 107., 17., 10.), "dropdown", LABEL);
    egui::Popup::menu(&press).show(|ui| types(ui, lane.what, sight, did));
    if let Some(t) = track.and_then(|t| sight.doc.tracks.get(t)) {
        let place = at(22., 18., 15., 100.);
        ui.painter().with_clip_rect(place).text(
            place.left_center(),
            Align2::LEFT_CENTER,
            &t.name,
            FontId::proportional(10.),
            HEAD,
        );
    }
    if area.height() > 60. {
        let most = match lane.what {
            What::Velocity => "127".into(),
            What::Values(_, Controller::PitchBend, _) => "+8191".into(),
            What::Values(_, kind, _) => kind.most().to_string(),
        };
        let low = match lane.what {
            What::Values(_, Controller::PitchBend, _) => "-8192",
            _ => "0",
        };
        let right = area.right() - 3.;
        for (y, words) in [(area.top() + 7., most.as_str()), (area.bottom() - 7., low)] {
            // The popup has the upper corner of narrow lanes.
            text(ui, pos2(right, y), Align2::RIGHT_CENTER, 8., LABEL, words);
        }
    }
    ui.painter().vline(area.right(), area.y_range(), (1., EDGE));
}
fn types(ui: &mut egui::Ui, now: What, sight: &Sight, did: &mut Vec<LaneDid>) {
    let mut pick = |ui: &mut egui::Ui, what: What, name: &str| {
        if ui.selectable_label(now == what, name).clicked() {
            did.push(LaneDid::Show(what));
            ui.close();
        }
    };
    pick(ui, What::Velocity, "velocity");
    for &t in sight.tracks {
        let Some(track) = sight.doc.tracks.get(t) else {
            continue;
        };
        ui.menu_button(&track.name, |ui| {
            let voice = roll::voice(sight.doc, sight.score, t);
            let found = track.midi.as_ref().map(|m| m.controllers());
            let found = found.unwrap_or_default();
            for kind in USUAL {
                pick(ui, What::Values(t, kind, voice), &title(kind));
            }
            let own = |c: &(Controller, u8)| *c != (c.0, voice) || !USUAL.contains(&c.0);
            for (kind, channel) in found.into_iter().filter(own) {
                let name = format!("{} · channel {}", title(kind), channel + 1);
                pick(ui, What::Values(t, kind, channel), &name);
            }
            ui.menu_button("controllers", |ui| {
                let area = egui::ScrollArea::vertical().max_height(360.);
                area.show(ui, |ui| {
                    for n in 0..120 {
                        let kind = Controller::Number(n);
                        pick(ui, What::Values(t, kind, voice), &title(kind));
                    }
                });
            });
            ui.separator();
            for name in ["volume automation", "pan automation"] {
                ui.add_enabled(false, egui::Button::new(name));
            }
        });
    }
}
