//! The face of a plug-in, laid out from its catalog entry. Controls that
//! belong together stand together, and any entry gets a complete face.
use super::*;
use brotools_engine::plugins::{Insert, Param, Spec};
use curves::Law;
use skin::*;

const CELL: egui::Vec2 = vec2(66., 76.);
const PAD: f32 = 6.;
const HEAD: f32 = 18.;
const GAP: f32 = 6.;
const MARGIN: f32 = 8.;
/// Room for a graph, and for artwork where there is nothing to plot.
const GRAPH: f32 = 160.;
const ART: f32 = 64.;
const METER: f32 = 50.;
/// Widths to try, until the controls stand no higher than this.
const WIDTHS: [f32; 5] = [453., 560., 700., 850., 1000.];
const HIGH: f32 = 400.;
/// Wider ones, for faces that would not fit a screen otherwise. A face taller
/// than the limit scrolls. With the header the limit fits a screen of 900 points.
const WIDER: [f32; 3] = [1100., 1200., 1300.];
pub(super) const TALLEST: f32 = 740.;
/// The graph of an equalizer reaches this far up and down, in decibels.
const REACH: f64 = 24.;
/// The graph of a dynamics processor begins here.
const DEEP: f64 = 80.;
const AMBER: C = C::from_rgb(250, 188, 109);

struct Group {
    title: String,
    /// The switch of the whole group stands in its title.
    on: Option<&'static Param>,
    params: Vec<(&'static Param, String)>,
}
struct Cell {
    at: Rect,
    param: &'static Param,
    label: String,
}
struct Panel {
    area: Rect,
    title: String,
    on: Option<&'static Param>,
    cells: Vec<Cell>,
}
pub(super) struct Face {
    pub size: egui::Vec2,
    top: Rect,
    panels: Vec<Panel>,
}

fn switch(p: &Param) -> bool {
    p.choices == ["Off", "On"]
}
fn wide(p: &Param) -> bool {
    p.choices.iter().any(|c| c.chars().count() > 9)
}
/// A name without the remark in brackets, which the hover text still has.
fn short(name: &str) -> &str {
    name.split(" (").next().unwrap_or(name)
}
pub(super) fn capital(text: &str) -> String {
    let mut all = text.chars();
    let first = all.next().into_iter().flat_map(char::to_uppercase);
    first.chain(all).collect()
}
/// The words most of these names begin with, or one that most contain.
fn title(names: &[&str], id: &str) -> (String, bool) {
    let words = |n: &str| n.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let all = names.iter().map(|n| words(n)).collect::<Vec<_>>();
    let most = |count: usize| count >= 2 && count * 2 >= names.len();
    let longest = all.iter().map(Vec::len).max().unwrap_or(0);
    for length in (1..=longest).rev() {
        for lead in all.iter().filter(|w| w.len() >= length) {
            let same = all.iter().filter(|w| w.starts_with(&lead[..length]));
            if most(same.count()) {
                return (lead[..length].join(" "), true);
            }
        }
    }
    for word in all.iter().flatten().filter(|w| w.len() > 2) {
        if most(all.iter().filter(|w| w.contains(word)).count()) {
            return (capital(word), false);
        }
    }
    (capital(id), false)
}
fn groups(s: &Spec) -> Vec<Group> {
    let lead = |p: &Param| p.id.split('_').next().unwrap_or(p.id);
    let together = |id: &str| s.params.iter().filter(|p| lead(p) == id).count() > 1;
    let mut found: Vec<(&str, Vec<&'static Param>)> = vec![("", vec![])];
    for p in s.params.iter().filter(|p| !p.hidden) {
        let id = if together(lead(p)) { lead(p) } else { "" };
        match found.iter_mut().find(|g| g.0 == id) {
            Some(group) => group.1.push(p),
            None => found.push((id, vec![p])),
        }
    }
    // The bands of an equalizer go from low to high.
    let order = ["hp", "lf", "lmf", "mf", "hmf", "hf", "lp"];
    if let Some(first) = found.iter().position(|g| order.contains(&g.0)) {
        let rank = |id: &str| order.iter().position(|o| *o == id);
        let end = found.iter().rposition(|g| rank(g.0).is_some());
        let bands = &mut found[first..=end.unwrap_or(first)];
        if bands.iter().all(|g| rank(g.0).is_some()) {
            bands.sort_by_key(|g| rank(g.0));
        }
    }
    let filled = found.into_iter().filter(|g| !g.1.is_empty());
    filled
        .map(|(id, params)| {
            let names = params.iter().map(|p| short(p.name)).collect::<Vec<_>>();
            let (title, leads) = match id {
                "" => (String::new(), false),
                _ => title(&names, id),
            };
            let on = format!("{id}_on");
            let on = params.iter().find(|p| p.id == on && switch(p)).copied();
            let rest = params.iter().filter(|p| on.is_none_or(|o| o.id != p.id));
            let params = rest.map(|p| {
                let name = short(p.name);
                let own = name.strip_prefix(&title).map(str::trim);
                let own = own.filter(|n| leads && !n.is_empty());
                (*p, capital(own.unwrap_or(name)))
            });
            Group {
                params: params.collect(),
                title,
                on,
            }
        })
        .collect()
}
/// How many controls make up one of several numbered things in a row, such as
/// the pads of a drum kit.
fn unit<'a>(ids: impl Iterator<Item = &'a str>) -> Option<usize> {
    let number = |id: &str| id.split('_').find_map(|w| w.parse::<u32>().ok());
    let all = ids.map(number).collect::<Option<Vec<_>>>()?;
    let mut runs = all.chunk_by(|a, b| a == b).map(<[u32]>::len);
    let first = runs.next()?;
    (first > 1 && first < all.len() && runs.all(|r| r == first)).then_some(first)
}
/// Place the groups side by side and below each other in this width.
fn arrange(groups: Vec<Group>, width: f32, top: f32) -> (Vec<Panel>, f32) {
    let (left, right) = (MARGIN, width - MARGIN);
    let mut panels: Vec<Panel> = Vec::new();
    let (mut x, mut y, mut high) = (left, top, 0f32);
    let mut row = 0;
    let close = |row: &mut [Panel], high: f32| {
        for panel in row.iter_mut() {
            panel.area.max.y = panel.area.min.y + high;
        }
        // The last one reaches the edge, so rows end together.
        if let Some(last) = row.last_mut() {
            last.area.max.x = right;
        }
    };
    for group in groups {
        let wides = group.params.iter().map(|(p, _)| match wide(p) {
            true => CELL.x * 2.,
            false => CELL.x,
        });
        let heading = if group.title.is_empty() { PAD } else { HEAD };
        // A title needs room even above a single control.
        let named = group.title.chars().count() as f32 * 6. + 50.;
        let natural = wides.clone().sum::<f32>().max(named) + 2. * PAD;
        let natural = natural.min(right - left);
        if x > left && x + natural > right {
            close(&mut panels[row..], high);
            row = panels.len();
            (x, y, high) = (left, y + high + GAP, 0.);
        }
        let start = vec2(x + PAD, y + heading);
        // Rows of equal length, rather than one left over.
        let across = natural - 2. * PAD;
        let rows = (wides.clone().sum::<f32>() / across - 0.01).ceil().max(1.);
        let most = (group.params.len() as f32 / rows).ceil();
        // The switch that stands for the tempo takes what is left of a row, and none of
        // its own.
        let tempo = group.params.len() > 1 && group.params.last().is_some_and(|p| p.0.id == "sync");
        let most = if tempo { across } else { most * CELL.x };
        // Numbered things stay whole and stand below each other.
        let one = unit(group.params.iter().map(|p| p.0.id));
        let one = one.map(|n| wides.clone().take(n).sum::<f32>());
        let one = one.filter(|w| *w <= across);
        let most = one.map_or(most, |w| ((across + 0.5) / w).floor() * w);
        let (mut at, mut cells) = (start, Vec::new());
        for ((param, label), wide) in group.params.iter().zip(wides) {
            let full = at.x + wide > start.x + across + 0.5 || at.x - start.x >= most - 0.5;
            if at.x > start.x && full {
                at = vec2(start.x, at.y + CELL.y);
            }
            cells.push(Cell {
                at: Rect::from_min_size(at.to_pos2(), vec2(wide, CELL.y)),
                param,
                label: label.clone(),
            });
            at.x += wide;
        }
        let tall = if cells.is_empty() { 0. } else { CELL.y };
        let tall = at.y + tall - y + PAD;
        panels.push(Panel {
            area: Rect::from_min_size(pos2(x, y), vec2(natural, tall)),
            title: group.title,
            on: group.on,
            cells,
        });
        high = high.max(tall);
        x += natural + GAP;
    }
    close(&mut panels[row..], high);
    (panels, y + high + MARGIN)
}
impl Face {
    pub fn new(s: &Spec) -> Self {
        Self::for_channels(s, 2)
    }
    pub fn for_channels(s: &Spec, channels: usize) -> Self {
        let panels = || {
            let mut all = groups(s);
            if matches!(s.id, "fold" | "speakertrim") {
                all.truncate(1 + channels);
            }
            all
        };
        let plain = Insert::new(s.id);
        let drawn = curves::bands(s, &plain).is_some() || Law::new(s, &plain).is_some();
        let high = if drawn { GRAPH } else { ART };
        let top = MARGIN + high + GAP;
        let mut widths = WIDTHS.iter().map(|w| (*w, arrange(panels(), *w, top)));
        let mut best = widths.next().unwrap_or_default();
        // One control for all groups may have a row above them, beside which they would
        // no longer stand in line.
        let lone = panels()
            .first()
            .is_some_and(|g| g.title.is_empty() && g.params.len() == 1);
        let most = HIGH + if lone { CELL.y + 2. * PAD + GAP } else { 0. };
        for next in widths {
            if best.1.1 - top <= most {
                break;
            }
            best = next;
        }
        for width in WIDER {
            if best.1.1 <= TALLEST {
                break;
            }
            best = (width, arrange(panels(), width, top));
        }
        let (width, (panels, bottom)) = best;
        Self {
            size: vec2(width, bottom),
            top: Rect::from_min_size(pos2(MARGIN, MARGIN), vec2(width - 2. * MARGIN, high)),
            panels,
        }
    }
    /// Hit test before drawing so a shortcut never switches the parameter itself.
    pub fn automation_at(&self, ui: &egui::Ui, s: &Spec, insert: &Insert) -> Option<u32> {
        let shift = ui.next_widget_position().to_vec2();
        let index = |p: &Param| s.params.iter().position(|q| q.id == p.id).map(|n| n as u32);
        for panel in &self.panels {
            if let Some(on) = panel.on {
                let place =
                    Rect::from_min_size(panel.area.min + shift + vec2(PAD, 3.), vec2(26., 13.));
                if ui.rect_contains_pointer(place) {
                    return index(on);
                }
            }
            for cell in &panel.cells {
                if ui.rect_contains_pointer(cell.at.translate(shift)) {
                    return index(insert.linked_control(cell.param));
                }
            }
        }
        None
    }
    /// Shows everything and moves what the user moves. A control that changes
    /// the latency is handed back instead, once its new value is settled.
    pub fn show(
        &self,
        ui: &mut egui::Ui,
        s: &'static Spec,
        insert: &mut Insert,
        depth: f32,
        rate: u32,
    ) -> Option<(&'static Param, f32)> {
        let (all, _) = ui.allocate_exact_size(self.size, egui::Sense::hover());
        ui.painter().rect_filled(all, 0., WINDOW);
        let shift = all.min.to_vec2();
        let mut settled = None;
        self.display(ui, self.top.translate(shift), s, insert, depth, rate);
        for panel in &self.panels {
            let area = panel.area.translate(shift);
            ui.painter().rect_filled(area, 3., SHADE);
            let mut lit = true;
            if !panel.title.is_empty() {
                let mut left = area.left() + PAD + 2.;
                if let Some(on) = panel.on {
                    let at = Rect::from_min_size(area.min + vec2(PAD, 3.), vec2(26., 13.));
                    lit = insert.value(on) > 0.5;
                    let button = window::plate(
                        ui,
                        at,
                        Key::new(on.name, on.name).lit(lit, NUMBER_DIM),
                        "In",
                    );
                    if button.clicked() {
                        insert.turn(on, f32::from(!lit));
                    }
                    left = at.right() + 6.;
                }
                let ink = if lit { super::skin::HEAD } else { LABEL };
                let name = Rect::from_min_max(
                    pos2(left, area.top() + 2.),
                    pos2(area.right() - 4., area.top() + HEAD - 1.),
                );
                tracks::fitted(ui, name, 10., ink, &panel.title.to_uppercase());
            }
            for cell in &panel.cells {
                let at = cell.at.translate(shift);
                let id = ui.id().with((s.id, cell.param.id));
                // The tempo of the session has taken its place.
                let lit = lit && !insert.rests(cell.param);
                let change = ui
                    .push_id(id, |ui| {
                        control(ui, at, cell, insert, accent(s.family), lit)
                    })
                    .inner;
                if let Some(value) = change {
                    if cell.param.structural {
                        settled = Some((cell.param, value));
                    } else {
                        insert.turn(cell.param, value);
                    }
                }
            }
        }
        settled
    }
    fn display(
        &self,
        ui: &mut egui::Ui,
        mut at: Rect,
        s: &'static Spec,
        insert: &mut Insert,
        depth: f32,
        rate: u32,
    ) {
        if s.id == "pitch" {
            for (right, name, first) in [(false, "Left ratio", 1), (true, "Right ratio", 10)] {
                let [coarse, fine] =
                    [first, first + 1].map(|n| insert.linked_control(&s.params[n]));
                let mut percent = pitch_ratio(insert.value(coarse) + insert.value(fine) / 100.);
                let x = at.center().x
                    + if right {
                        at.width() / 4.
                    } else {
                        -at.width() / 4.
                    };
                let label = Rect::from_center_size(pos2(x, at.top() + 14.), vec2(160., 20.));
                caption(ui, label, name);
                let field = egui::DragValue::new(&mut percent)
                    .speed(0.1)
                    .range(pitch_ratio(-24.5)..=pitch_ratio(24.5))
                    .fixed_decimals(3)
                    .suffix("%")
                    .update_while_editing(false);
                if ui.put(label.translate(vec2(0., 25.)), field).changed() {
                    let (steps, cents) = pitch_parts(percent);
                    insert.turn(coarse, steps);
                    insert.turn(fine, cents);
                }
            }
            return;
        }
        if s.family == "dynamics" {
            let place = Rect::from_min_max(pos2(at.right() - METER, at.top()), at.max);
            reduction(ui, place, depth);
            at.max.x = place.left() - GAP;
        }
        let law = Law::new(s, insert);
        if let Some(law) = &law {
            let mut place = at;
            if curves::bands(s, insert).is_some() {
                place.min.x = at.right() - at.height();
                at.max.x = place.left() - GAP;
            }
            levels(ui, place, law, accent(s.family));
        }
        if curves::bands(s, insert).is_some() {
            response(ui, at, s, insert, rate);
        } else if law.is_none()
            && let Some(art) = icons::panel(ui.ctx(), s.family)
        {
            // As much of the picture as has the shape of the place.
            let part = (at.height() / at.width() / (art.size.y / art.size.x)).min(1.);
            let from = 0.54 - part / 2.;
            let from = from.clamp(0., 1. - part);
            let uv = Rect::from_min_max(pos2(0., from), pos2(1., from + part));
            ui.painter().image(art.id, at, uv, C::WHITE);
        }
    }
}
fn pitch_ratio(steps: f32) -> f32 {
    100. * (steps / 12.).exp2()
}
fn pitch_parts(percent: f32) -> (f32, f32) {
    let total = 12. * (percent / 100.).log2();
    let whole = total.round().clamp(-24., 24.);
    (whole, ((total - whole) * 100.).clamp(-50., 50.))
}
/// Every kind of processor has its own colour.
fn accent(family: &str) -> C {
    match family {
        "eq" => C::from_rgb(139, 181, 255),
        "dynamics" => AMBER,
        "reverb" => C::from_rgb(230, 162, 251),
        "delay" => C::from_rgb(155, 217, 248),
        "modulation" => C::from_rgb(120, 214, 190),
        "harmonic" => C::from_rgb(247, 139, 152),
        "pitch" => C::from_rgb(214, 214, 120),
        _ => NUMBER,
    }
}

/// Where a value lies between its ends, from 0 to 1, and back.
fn turn(p: &Param, value: f32) -> f32 {
    let value = value.clamp(p.min, p.max);
    let part = match p.log && p.min > 0. {
        true => (value / p.min).ln() / (p.max / p.min).ln(),
        false => (value - p.min) / (p.max - p.min),
    };
    if part.is_finite() { part } else { 0. }
}
fn value_at(p: &Param, part: f32) -> f32 {
    let part = part.clamp(0., 1.);
    let value = match p.log && p.min > 0. {
        // The ends are exact.
        true if part >= 1. => p.max,
        true => p.min * (p.max / p.min).powf(part),
        false => p.min + (p.max - p.min) * part,
    };
    p.tidy(value)
}
pub(super) fn written(p: &Param, value: f32) -> String {
    let (value, unit) = match p.unit {
        "Hz" if value >= 1000. => (value / 1000., "kHz"),
        "ms" if value >= 1000. => (value / 1000., "s"),
        unit => (value, unit),
    };
    let digits = match value.abs() {
        _ if unit == "dB" => 1,
        v if v >= 99.95 => 0,
        v if v >= 9.995 => 1,
        _ => 2,
    };
    let mut text = format!("{value:.digits$}");
    if digits > 0 && unit != "dB" {
        text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    if text.chars().all(|c| "-0.".contains(c)) {
        text = text.trim_start_matches('-').to_owned();
    }
    match unit {
        "" => text,
        ":1" | "%" | "x" => format!("{text}{unit}"),
        _ => format!("{text} {unit}"),
    }
}
/// A number as typed, with "k" for thousands.
fn understood(p: &Param, text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".").to_ascii_lowercase();
    let digits = |c: char| c.is_ascii_digit() || "+-.".contains(c);
    let end = text.find(|c| !digits(c)).unwrap_or(text.len());
    let number = text[..end].parse::<f64>().ok()?;
    let unit = text[end..].trim_start();
    Some(match p.unit {
        "ms" if unit == "s" => number * 1000.,
        _ if unit.starts_with('k') => number * 1000.,
        _ => number,
    })
}
/// The figure below a knob, to drag or to type.
fn figure(ui: &mut egui::Ui, at: Rect, p: &Param, value: &mut f32) {
    let old = *value;
    let speed = match p.log {
        true => f64::from(old.abs()).max(1e-3) * 0.01,
        false => f64::from(p.max - p.min) / 300.,
    };
    let shown = |v: f64| written(p, v as f32);
    ui.painter().rect_filled(at, 2., WELL);
    let touch = ui
        .scope(|ui| {
            tracks::numbers(ui);
            let field = egui::DragValue::new(value)
                .speed(speed)
                .range(p.min..=p.max)
                .clamp_existing_to_range(false)
                .update_while_editing(false)
                .custom_formatter(|v, _| shown(v))
                .custom_parser(|text| understood(p, text));
            ui.put(at, field)
        })
        .inner;
    // Leaving the field as it was must not round what lies behind it.
    if !touch.dragged() && written(p, *value) == written(p, old) {
        *value = old;
    }
}
fn control(
    ui: &mut egui::Ui,
    at: Rect,
    cell: &Cell,
    insert: &Insert,
    ink: C,
    lit: bool,
) -> Option<f32> {
    let p = cell.param;
    let old = insert.value(insert.linked_control(p));
    let mut value = old;
    let label = Rect::from_min_size(at.min + vec2(1., 0.), vec2(at.width() - 2., 23.));
    caption(ui, label, &cell.label);
    let low = Rect::from_min_size(
        pos2(at.left() + 3., at.bottom() - 19.),
        vec2(at.width() - 6., 16.),
    );
    let middle = Rect::from_center_size(
        pos2(at.center().x, at.top() + 40.),
        vec2(at.width() - 6., 18.),
    );
    if switch(p) {
        let on = value > 0.5;
        let place = Rect::from_center_size(middle.center(), vec2(40., 18.));
        let face = Key::new(p.name, p.name).lit(on, NUMBER_DIM);
        if window::plate(ui, place, face, if on { "On" } else { "Off" }).clicked() {
            value = f32::from(!on);
        }
    } else if !p.choices.is_empty() {
        let at = (value as usize).min(p.choices.len() - 1);
        let press = tracks::field(ui, middle, p.name, p.choices[at], lit);
        window::choices(&press, |ui| {
            for (n, name) in p.choices.iter().enumerate() {
                if ui.selectable_label(n == at, *name).clicked() {
                    value = n as f32;
                }
            }
        });
        press.on_hover_text(p.name);
    } else {
        // A control that prepares the session again waits for the release.
        let draft = ui.id().with("draft");
        if p.structural {
            value = ui.data(|d| d.get_temp(draft)).unwrap_or(value);
        }
        let place = Rect::from_center_size(pos2(at.center().x, at.top() + 40.), vec2(34., 32.));
        // It ends where more has no effect.
        let own = Param {
            max: insert.highest(p),
            default: p.start(&insert.plugin),
            ..*p
        };
        knob(ui, place, &own, &mut value, ink, lit);
        figure(ui, low, &own, &mut value);
        if p.structural {
            let held = ui.input(|i| i.pointer.primary_down());
            if held && value != old {
                ui.data_mut(|d| d.insert_temp(draft, value));
                return None;
            }
            ui.data_mut(|d| d.remove_temp::<f32>(draft));
        }
    }
    (value != old).then_some(value)
}
/// Up to two lines in the usual size, or three small ones.
fn caption(ui: &egui::Ui, at: Rect, words: &str) {
    let lay = |size: f32, rows: usize| {
        let font = FontId::proportional(size);
        let mut job = egui::text::LayoutJob::simple(words.into(), font, LABEL, at.width());
        job.wrap.max_rows = rows;
        job.halign = egui::Align::Center;
        ui.painter().layout_job(job)
    };
    let mut lines = lay(9.5, 2);
    if lines.elided {
        lines = lay(7.5, 3);
    }
    let top = at.center().y - lines.size().y / 2.;
    ui.painter().galley(pos2(at.center().x, top), lines, LABEL);
}
fn knob(ui: &mut egui::Ui, at: Rect, p: &Param, value: &mut f32, ink: C, lit: bool) {
    let touch = ui.interact(at, ui.id().with("knob"), egui::Sense::click_and_drag());
    let on = ui.is_enabled();
    touch.widget_info(|| egui::WidgetInfo::slider(on, f64::from(*value), p.name));
    if touch.double_clicked() || touch.clicked() && window::click_keys(&touch).alt {
        *value = p.default;
    } else if touch.dragged() {
        let moved = touch.drag_delta();
        // Fine moves with Ctrl or Cmd, as on the mixer.
        let speed = match ui.input(|i| i.modifiers.command) {
            true => 0.0005,
            false => 0.005,
        };
        let by = (moved.x - moved.y) * speed;
        if by != 0. {
            *value = value_at(p, turn(p, *value) + by);
        }
    }
    let over = touch.hovered() || touch.dragged();
    touch.on_hover_text(format!(
        "{}\nDrag to change · double-click for the default",
        p.name
    ));
    let painter = ui.painter();
    let (center, size) = (at.center(), 12.);
    let angle = |part: f32| (part * 1.5 - 1.25) * std::f32::consts::PI;
    let on = |part: f32, far: f32| center + egui::Vec2::angled(angle(part)) * far;
    let arc = |from: f32, to: f32| {
        let points = (0..=24).map(|n| on(from + (to - from) * n as f32 / 24., size + 3.));
        egui::Shape::line(points.collect(), Stroke::new(2_f32, EDGE))
    };
    painter.add(arc(0., 1.));
    let part = turn(p, *value);
    // Values on both sides of zero grow from there.
    let zero = if p.min < 0. && p.max > 0. {
        turn(p, 0.)
    } else {
        0.
    };
    let ink = if lit { ink } else { ink.gamma_multiply(0.4) };
    let points = (0..=24).map(|n| on(zero + (part - zero) * n as f32 / 24., size + 3.));
    let line = egui::Shape::line(points.collect(), Stroke::new(2_f32, ink));
    painter.add(line);
    painter.circle_filled(center, size, if over { FACE_OVER } else { FACE });
    painter.circle_stroke(center, size, Stroke::new(1_f32, RIM));
    let hand = Stroke::new(2_f32, if lit { C::WHITE } else { LABEL });
    painter.line_segment([on(part, 4.), on(part, size - 1.)], hand);
}
/// How far the processor turns the sound down right now.
fn reduction(ui: &egui::Ui, at: Rect, depth: f32) {
    let depth = depth.abs();
    let p = ui.painter();
    p.rect_filled(at, 3., WELL);
    let centered = |y: f32, ink: C, words: &str| {
        text(
            ui,
            pos2(at.center().x, y),
            Align2::CENTER_CENTER,
            9.,
            ink,
            words,
        );
    };
    centered(at.top() + 8., LABEL, "GR");
    let bar = Rect::from_min_max(
        pos2(at.right() - 17., at.top() + 17.),
        pos2(at.right() - 7., at.bottom() - 17.),
    );
    // The first decibels take the most room.
    let y = |db: f32| bar.top() + (db / 40.).clamp(0., 1.).sqrt() * bar.height();
    p.rect_filled(bar, 0., C::from_gray(38));
    if depth > 0.05 {
        let fill = Rect::from_x_y_ranges(bar.x_range(), bar.top()..=y(depth));
        p.rect_filled(fill, 0., AMBER);
    }
    // Low meters have room for fewer marks.
    let marks: &[f32] = match bar.height() > 80. {
        true => &[0., 1., 3., 6., 10., 20., 40.],
        false => &[0., 6., 40.],
    };
    for mark in marks {
        let place = pos2(bar.left() - 4., y(*mark));
        text(
            ui,
            place,
            Align2::RIGHT_CENTER,
            8.,
            LABEL,
            &mark.to_string(),
        );
    }
    centered(at.bottom() - 8., NUMBER, &format!("{depth:.1}"));
}
/// What leaves for every level that enters.
fn levels(ui: &egui::Ui, at: Rect, law: &Law, ink: C) {
    let p = ui.painter_at(at);
    p.rect_filled(at, 3., WELL);
    let x = |db: f64| at.right() + (db / DEEP) as f32 * at.width();
    let y = |db: f64| at.top() - (db / DEEP) as f32 * at.height();
    for mark in [-60i32, -40, -20] {
        let db = f64::from(mark);
        let line = Stroke::new(1_f32, C::from_gray(38));
        p.vline(x(db), at.y_range(), line);
        p.hline(at.x_range(), y(db), line);
        let place = pos2(at.left() + 3., y(db));
        text(ui, place, Align2::LEFT_CENTER, 8., LABEL, &mark.to_string());
    }
    let faint = Stroke::new(1_f32, C::from_gray(70));
    p.line_segment([at.left_bottom(), at.right_top()], faint);
    for level in law.thresholds() {
        p.vline(
            x(level),
            at.y_range(),
            Stroke::new(1_f32, C::from_gray(110)),
        );
    }
    let steps = 120;
    let points = (0..=steps).map(|n| {
        let level = -DEEP + DEEP * f64::from(n) / f64::from(steps);
        pos2(x(level), y(law.out(level)))
    });
    p.add(egui::Shape::line(points.collect(), Stroke::new(2_f32, ink)));
}
/// The response of an equalizer, with a handle on every band.
fn response(ui: &mut egui::Ui, at: Rect, s: &'static Spec, insert: &mut Insert, rate: u32) {
    let rate = f64::from(rate);
    let (low, high) = (20f64, curves::highest(rate).min(20_000.));
    let x = |hz: f64| at.left() + ((hz / low).ln() / (high / low).ln()) as f32 * at.width();
    let y = |db: f64| at.center().y - (db / REACH) as f32 * at.height() / 2.;
    let Some(bands) = curves::bands(s, insert) else {
        return;
    };
    let p = ui.painter_at(at);
    p.rect_filled(at, 3., WELL);
    let faint = Stroke::new(1_f32, C::from_gray(38));
    for (hz, name) in [
        (50., "50"),
        (100., "100"),
        (200., "200"),
        (500., "500"),
        (1_000., "1k"),
        (2_000., "2k"),
        (5_000., "5k"),
        (10_000., "10k"),
    ] {
        if hz >= high * 0.95 {
            continue;
        }
        p.vline(x(hz), at.y_range(), faint);
        let place = pos2(x(hz), at.bottom() - 6.);
        text(ui, place, Align2::CENTER_CENTER, 8., LABEL, name);
    }
    for db in [-18i32, -12, -6, 0, 6, 12, 18] {
        p.hline(at.x_range(), y(db.into()), faint);
        if db % 12 == 0 {
            let place = pos2(at.left() + 3., y(db.into()));
            text(
                ui,
                place,
                Align2::LEFT_CENTER,
                8.,
                LABEL,
                &if db == 0 {
                    "0".into()
                } else {
                    format!("{db:+}")
                },
            );
        }
    }
    let steps = (at.width() / 2.) as usize;
    let points = (0..=steps).map(|n| {
        let hz = low * (high / low).powf(n as f64 / steps as f64);
        let sum = bands.iter().filter(|b| b.on);
        let sum = sum.map(|b| b.response(hz, rate)).sum::<f64>();
        // Off the graph is off the graph, however deep.
        pos2(x(hz), y(sum.clamp(-2. * REACH, 2. * REACH)))
    });
    let line = Stroke::new(2_f32, C::from_gray(225));
    p.add(egui::Shape::line(points.collect(), line));
    for (n, band) in bands.iter().enumerate().filter(|b| b.1.on) {
        let (hz, db) = band.place(rate);
        let db = if band.gain.is_some() { db } else { 0. };
        let center = pos2(x(hz), y(db));
        let place = Rect::from_center_size(center, vec2(16., 16.));
        let touch = ui.interact(place, ui.id().with(("band", n)), egui::Sense::drag());
        if touch.dragged()
            && let Some(to) = touch.interact_pointer_pos()
        {
            let part = f64::from((to.x - at.left()) / at.width());
            let hz = low * (high / low).powf(part);
            insert.set(band.freq, hz as f32);
            if let Some(gain) = band.gain {
                let db = f64::from((at.center().y - to.y) / at.height()) * 2. * REACH;
                insert.set(gain, db as f32);
            }
        }
        let ink = PALETTE[n % PALETTE.len()];
        let over = touch.hovered() || touch.dragged();
        p.circle_filled(center, if over { 7. } else { 5. }, ink);
        p.circle_stroke(center, 7., Stroke::new(1_f32, WELL));
        touch.on_hover_text(band.freq.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::plugins::{CATALOG, spec};

    #[test]
    fn speaker_controls_show_only_present_channels() {
        for s in ["fold", "speakertrim"].map(|id| spec(id).unwrap()) {
            for channels in [2, 6, 8, 12] {
                let face = Face::for_channels(s, channels);
                assert_eq!(face.panels.len(), channels + 1);
                assert_eq!(
                    face.panels.iter().map(|p| p.cells.len()).sum::<usize>(),
                    3 * channels + 1
                );
                assert!(face.size.y <= TALLEST);
            }
        }
    }
    #[test]
    fn pitch_ratio_matches_whole_steps_and_cents() {
        for total in [-24.5, -12., -0.5, 0., 0.3, 12., 24.5] {
            let (whole, cents) = pitch_parts(pitch_ratio(total));
            assert!((whole + cents / 100. - total).abs() < 1e-4);
            assert!(whole.abs() <= 24. && cents.abs() <= 50.);
        }
        assert_eq!(pitch_parts(200.), (12., 0.));
        assert_eq!(pitch_parts(50.), (-12., 0.));
    }
    #[test]
    fn every_catalog_entry_gets_a_face_that_fits() {
        for s in CATALOG {
            let face = Face::for_channels(s, 12);
            let all = Rect::from_min_size(egui::Pos2::ZERO, face.size);
            let mut shown = vec![];
            for (n, panel) in face.panels.iter().enumerate() {
                assert!(all.contains_rect(panel.area), "{} {}", s.id, panel.title);
                assert!(panel.area.top() >= face.top.bottom());
                shown.extend(panel.on.map(|p| p.id));
                for other in &face.panels[n + 1..] {
                    assert!(!panel.area.shrink(1.).intersects(other.area), "{}", s.id);
                }
                for (n, cell) in panel.cells.iter().enumerate() {
                    let name = cell.param.name;
                    assert!(panel.area.contains_rect(cell.at), "{} {name}", s.id);
                    shown.push(cell.param.id);
                    let mut others = panel.cells[n + 1..].iter();
                    let at = cell.at.shrink(1.);
                    assert!(others.all(|o| !at.intersects(o.at)), "{} {name}", s.id);
                }
            }
            shown.sort_unstable();
            let seen = s.params.iter().filter(|p| !p.hidden);
            let mut wanted = seen.map(|p| p.id).collect::<Vec<_>>();
            wanted.sort_unstable();
            assert_eq!(shown, wanted, "{}", s.id);
        }
    }
    #[test]
    fn groups_take_their_names_from_their_controls() {
        let named = |id: &str| {
            let all = groups(spec(id).unwrap()).into_iter();
            all.map(|g| {
                (
                    g.title,
                    g.params.into_iter().map(|p| p.1).collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
        };
        let eq = named("eq7");
        assert_eq!(eq[0].1, ["Input", "Output", "Invert polarity"]);
        let mid = eq.iter().find(|g| g.0 == "Low mid").unwrap();
        assert_eq!(mid.1, ["Frequency", "Q", "Gain"]);
        let delay = named("moddelay");
        // What is for both sides comes first.
        assert_eq!((&*delay[1].0, &*delay[2].0), ("Left", "Right"));
        assert!(delay[1].1.iter().any(|name| name == "Invert"));
        assert_eq!(named("verb").len(), 1);
    }
    #[test]
    fn numbered_controls_stay_together() {
        let ids = |all: &[&'static str]| unit(all.iter().copied());
        assert_eq!(ids(&["pad_1", "pad_1_pan", "pad_2", "pad_2_pan"]), Some(2));
        assert_eq!(ids(&["er_1_time", "er_2_time"]), None);
        assert_eq!(ids(&["pad_1", "pad_1_pan", "level"]), None);
    }
    #[test]
    fn knobs_reach_both_ends_and_figures_read_back() {
        for p in CATALOG.iter().flat_map(|s| s.params) {
            if !p.choices.is_empty() {
                continue;
            }
            assert_eq!(value_at(p, 0.), p.min, "{}", p.id);
            assert_eq!(value_at(p, 1.), p.max, "{}", p.id);
            for part in [0., 0.13, 0.5, 0.99, 1.] {
                let value = value_at(p, part);
                assert!((turn(p, value) - part).abs() < 1e-3, "{}", p.id);
                let text = written(p, value);
                let back = understood(p, &text).unwrap() as f32;
                let near = (value.abs() * 0.01).max(0.06);
                assert!((back - value).abs() <= near, "{} {text}", p.id);
            }
        }
        let hz = spec("eq1").unwrap().params.iter();
        let hz = hz.clone().find(|p| p.id == "freq").unwrap();
        assert_eq!(understood(hz, "8k"), Some(8000.));
        assert_eq!(understood(hz, "1,2 kHz"), Some(1200.));
        assert_eq!(understood(hz, "loud"), None);
        assert_eq!(written(hz, 1250.), "1.25 kHz");
    }
}
