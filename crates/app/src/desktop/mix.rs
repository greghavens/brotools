//! The mixer. Strips show the same tracks as the timeline, from the inserts at
//! the top to the fader and its meter at the bottom.
use super::*;
use brotools_engine::{Kind, Send as BusSend, Track, plugins::MAX_INSERTS};
use skin::*;
use tracks::Ask;

const STRIP: f32 = 79.;
/// Slots stand in groups of five, A-E and F-J.
const BANK: usize = 5;
const RACK: f32 = 107.;
const PATHS: f32 = 51.;
const MAIN: f32 = 519.;
/// The colour along the top.
const COLOR: f32 = 11.;
/// The engine takes gains up to 4, a hair above 12 dB.
const LOUDEST: f32 = 4.;
/// Meters begin here and end at full scale.
const FLOOR: f32 = 60.;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum View {
    #[default]
    Edit,
    Mix,
}

/// Where a gain sits along the fader, from 0 to 1. The throw widens towards the
/// top, as on a console, and leaves most of it to the levels people mix at.
pub(super) fn throw(gain: f32) -> f32 {
    if gain <= 0. {
        return 0.;
    }
    let law = (6. * gain.log2() + 192.) / 204.;
    law.max(0.).powi(8).min(1.)
}
pub(super) fn gain_at(throw: f32) -> f32 {
    if throw <= 0. {
        return 0.;
    }
    let gain = 2f32.powf((throw.min(1.).powf(0.125) * 204. - 192.) / 6.);
    // Far below hearing, the fader is closed.
    if gain < 1e-5 { 0. } else { gain.min(LOUDEST) }
}
fn decibels(gain: f32) -> f32 {
    20. * gain.log10()
}
pub(super) fn written(gain: f32) -> String {
    match gain {
        g if g <= 0. => "-∞".into(),
        g => {
            let shown = (decibels(g) * 10.).round() / 10.;
            // No minus sign in front of zero.
            format!("{:+.1}", shown + 0.).replace("+0.0", "0.0")
        }
    }
}
fn understood(text: &str) -> Option<f32> {
    let text = text.trim().trim_end_matches("dB").trim();
    if text.starts_with("-∞") || text.eq_ignore_ascii_case("-inf") {
        return Some(0.);
    }
    let level = text.replace(',', ".").parse::<f32>().ok()?;
    let gain = 10f32.powf(level / 20.);
    (!gain.is_nan()).then(|| gain.min(LOUDEST))
}

/// What the meters show. Bars fall slowly, and the light stays on.
#[derive(Clone, Copy, Default)]
pub(super) struct Meter {
    /// Ahead of the fader, then behind it.
    pub level: [[f32; 2]; 2],
    pub clipped: bool,
    /// The loudest moment behind the fader since the lights were put out.
    peak: f32,
}
#[derive(Default)]
pub(super) struct Meters {
    pub strips: Vec<Meter>,
    /// Show what arrives at the fader instead of what leaves it.
    pub ahead: bool,
}
impl Meters {
    pub fn listen(&mut self, mixer: Option<&brotools_engine::Mixer>, count: usize) {
        self.strips.resize(count, Meter::default());
        for (i, meter) in self.strips.iter_mut().enumerate() {
            let fresh = mixer.map(|m| m.take_peaks(i)).unwrap_or_default();
            let bars = meter.level.iter_mut().flatten();
            for (bar, peak) in bars.zip(fresh.into_iter().flatten()) {
                *bar = (*bar * 0.9).max(peak);
                if *bar < 1e-4 {
                    *bar = 0.;
                }
                meter.clipped |= peak >= 1.;
            }
            meter.peak = fresh[1].into_iter().fold(meter.peak, f32::max);
        }
    }
    /// A new stream starts with the lights off.
    pub fn clear(&mut self) {
        self.strips.clear();
    }
}

/// A change to the wiring, as opposed to a level that moves while playing.
pub(super) enum Wire {
    Output(usize, Option<String>),
    Send(usize, String),
    /// A new auxiliary, and the track that sends to it.
    Bus(usize),
    Change(usize, usize, BusSend),
    Unsend(usize, usize),
    Insert(usize, &'static str),
}

impl Wire {
    /// The same change on this track.
    pub fn on(self, i: usize) -> Self {
        match self {
            Self::Output(_, bus) => Self::Output(i, bus),
            Self::Send(_, bus) => Self::Send(i, bus),
            Self::Bus(_) => Self::Bus(i),
            Self::Change(_, n, send) => Self::Change(i, n, send),
            Self::Unsend(_, n) => Self::Unsend(i, n),
            Self::Insert(_, id) => Self::Insert(i, id),
        }
    }
}

impl Studio {
    pub(super) fn mix_window(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.doc else {
            return self.timeline(ui);
        };
        let banks = |f: fn(&Track) -> usize, most: usize| {
            let used = doc.tracks.iter().map(f).max().unwrap_or(0);
            // A free slot stays in reach for as long as one is allowed.
            (used + 1).min(most).div_ceil(BANK).max(1)
        };
        let inserts = banks(|t| t.inserts.len(), MAX_INSERTS);
        let sends = banks(|t| t.routing.sends.len(), usize::MAX);
        let buses = doc
            .tracks
            .iter()
            .filter(|t| t.routing.auxiliary)
            .map(|t| t.name.clone())
            .collect::<Vec<_>>();
        let high = COLOR + (inserts + sends) as f32 * RACK + PATHS + MAIN;
        let mut asked = None;
        let mut dark = None;
        let (chosen, folders) = (self.chosen(), board::Folders::new(doc));
        let mut rows = Vec::new();
        let view = ui.max_rect();
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let shown = (0..doc.tracks.len()).filter(|&i| board::seen(doc, i));
                let shown = shown.collect::<Vec<_>>();
                let size = vec2(STRIP * shown.len() as f32, high);
                let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                for (n, i) in shown.into_iter().enumerate() {
                    let track = &*groups::shown(doc, i);
                    let left = area.left() + n as f32 * STRIP;
                    let place = Rect::from_min_size(pos2(left, area.top()), vec2(STRIP, high));
                    if self.reveal == Some(i) {
                        self.reveal = None;
                        // Across only, or the strip's foot would come along.
                        let view = ui.clip_rect().y_range();
                        ui.scroll_to_rect(Rect::from_x_y_ranges(place.x_range(), view), None);
                    }
                    rows.push((i, place));
                    if !ui.is_rect_visible(place) {
                        continue;
                    }
                    let look = Strip {
                        doc,
                        track: i,
                        folders: &folders,
                        color: tracks::color(doc, i),
                        solo: self.solo.has(i),
                        safe: self.solo.safe(i, track),
                        picked: chosen.contains(&i),
                        meter: self.meters.strips.get(i).copied().unwrap_or_default(),
                        ahead: self.meters.ahead,
                        inserts,
                        sends,
                        buses: &buses,
                    };
                    let (ask, clear) = ui
                        .push_id(("strip", i), |ui| strip(ui, place, track, &look))
                        .inner;
                    if let Some(ask) = ask {
                        asked = Some((i, ask));
                    }
                    if clear {
                        dark = Some(i);
                    }
                }
            });
        self.drop_tracks(ui, view, &rows, true);
        if !ui.input(|i| i.pointer.primary_down()) {
            self.board.drag = None;
        }
        if let Some(meter) = dark.and_then(|i| self.meters.strips.get_mut(i)) {
            (meter.clipped, meter.peak) = (false, 0.);
        }
        if let Some((i, ask)) = asked {
            self.answer(i, ask);
        }
        if !ui.input(|i| i.pointer.primary_down()) && !self.holding() {
            self.commit_pending_mix();
        }
    }
    /// Carries out what a track's controls asked for, in either window.
    pub(super) fn answer(&mut self, i: usize, ask: Ask) {
        let Some(doc) = &mut self.doc else { return };
        match ask {
            Ask::Mix(next) => {
                let rack = next.inserts != doc.tracks[i].inserts;
                self.mix_before.get_or_insert_with(|| doc.clone());
                if let Err(e) = groups::set(doc, i, &next) {
                    self.status = format!("Error · {e}");
                }
                self.recovery.changed();
                if rack {
                    self.update_inserts();
                }
                self.mix();
            }
            Ask::Solo(how) => {
                self.solo.press(doc, i, how);
                self.mix();
            }
            Ask::MuteAll(mute) => {
                self.mix_before.get_or_insert_with(|| doc.clone());
                doc.tracks.iter_mut().for_each(|t| t.mute = mute);
                self.recovery.changed();
                self.mix();
            }
            Ask::High(size) => {
                self.heights.insert(i, size);
            }
            Ask::Every(size) => {
                self.heights = (0..doc.tracks.len()).map(|n| (n, size)).collect();
            }
            Ask::Pick(held) => self.click_name(i, held),
            Ask::Drag => self.board.drag = Some(i),
            Ask::Track(what) => self.track_do_on(i, what),
            Ask::Take(kind) => self.action(kind(i)),
            Ask::Rack(slot) => self.open_rack_at(i, slot),
            Ask::Another(slot) => self.rack.beside(i, slot),
            Ask::Routes => self.open_routes(),
            Ask::Wire(wire) => {
                if let Err(e) = self.rewire(wire.on(i)) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Roll => {
                if let Some(m) = &doc.tracks[i].midi {
                    self.roll = Some(notes::Roll::new(i, m.ppq));
                    self.selection = None;
                }
            }
            Ask::Curve => {
                let points = &doc.tracks[i].gain_points;
                self.gain_editor = Some(automation::GainEditor::new(i, points));
            }
        }
    }
    /// Prepares the session with another wiring, as one undo step.
    pub(super) fn rewire(&mut self, wire: Wire) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        match wire {
            Wire::Insert(i, id) => {
                next.tracks[i].inserts.push(self.rack.shelf.fresh(id));
            }
            Wire::Output(i, bus) => next.tracks[i].routing.output = bus,
            Wire::Send(i, bus) => next.tracks[i].routing.sends.push(BusSend {
                bus,
                ..Default::default()
            }),
            Wire::Bus(i) => {
                let taken = |name: &String| next.tracks.iter().any(|t| t.name == *name);
                let mut names = (1..).map(|n| format!("Aux {n}"));
                let bus = names.find(|n| !taken(n)).ok_or("no name left")?;
                next.tracks.push(Track::auxiliary(bus.clone()));
                next.tracks[i].routing.sends.push(BusSend {
                    bus,
                    ..Default::default()
                });
            }
            Wire::Change(i, n, send) => groups::set_send(&mut next, i, n, send)?,
            Wire::Unsend(i, n) => {
                next.tracks[i].routing.sends.remove(n);
            }
        }
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        Ok(())
    }
}

/// A volume in decibels, to drag or to type.
pub(super) fn decibel_field(gain: &mut f32) -> egui::DragValue<'_> {
    egui::DragValue::from_get_set(|new| {
        if let Some(level) = new {
            *gain = 10f32.powf(level as f32 / 20.).min(LOUDEST);
            if level <= -144. {
                *gain = 0.;
            }
        }
        f64::from(decibels(*gain).max(-144.))
    })
    .speed(0.1)
    .range(-144.0..=f64::from(decibels(LOUDEST)))
    .clamp_existing_to_range(false)
    .custom_formatter(|level, _| match level {
        l if l <= -144. => written(0.),
        l => written(10f32.powf(l as f32 / 20.)),
    })
    .custom_parser(|text| {
        let gain = understood(text)?;
        Some(f64::from(decibels(gain).max(-144.)))
    })
}
/// What a strip shows besides its track.
struct Strip<'a> {
    doc: &'a Session,
    track: usize,
    folders: &'a board::Folders,
    color: C,
    solo: bool,
    safe: bool,
    picked: bool,
    meter: Meter,
    ahead: bool,
    inserts: usize,
    sends: usize,
    buses: &'a [String],
}
/// One channel from top to bottom. Also tells whether to put out the light.
fn strip(ui: &mut egui::Ui, area: Rect, track: &Track, look: &Strip) -> (Option<Ask>, bool) {
    let mut ask = None;
    let left = area.left();
    let at = |top: f32, x: f32, h: f32, w: f32| {
        Rect::from_min_size(pos2(left + x, area.top() + top), vec2(w, h))
    };
    let p = ui.painter();
    p.rect_filled(area, 0., BAR);
    p.rect_filled(at(0., 1., COLOR - 1., STRIP - 2.), 0., look.color);
    p.vline(area.right() - 0.5, area.y_range(), Stroke::new(1_f32, EDGE));
    // A folder strip per level above the track's own color.
    let depth = look.doc.depth(look.track).min(4) as f32;
    p.hline(
        area.x_range(),
        area.top() + COLOR - 0.5,
        Stroke::new(depth, HEAD),
    );
    let kind = track.kind();
    let (folder, vca) = (kind == Kind::Folder, kind == Kind::Vca);
    let sounds = !folder && !vca;
    let mut y = COLOR;
    let head = |ui: &egui::Ui, top: f32, name: &str| {
        let place = at(top + 3., 3., 13., 73.);
        text(ui, place.center(), Align2::CENTER_CENTER, 9., LABEL, name);
    };
    let names = |bank: usize| {
        let first = bank * BANK;
        format!(
            "{}-{}",
            tracks::letter(first),
            tracks::letter(first + BANK - 1)
        )
    };
    for bank in 0..look.inserts {
        ui.painter()
            .rect_filled(at(y + 2., 3., 103., 73.), 2., SHADE);
        head(ui, y, &format!("INSERTS {}", names(bank)));
        for n in 0..BANK {
            let place = at(y + 16. + 18. * n as f32, 5., 17., 69.);
            if sounds {
                ask = tracks::insert(ui, place, track, bank * BANK + n).or(ask);
            }
        }
        y += RACK;
    }
    for bank in 0..look.sends {
        ui.painter()
            .rect_filled(at(y + 2., 3., 103., 73.), 2., SHADE);
        head(ui, y, &format!("SENDS {}", names(bank)));
        for n in 0..BANK {
            let place = at(y + 16. + 18. * n as f32, 5., 17., 69.);
            if sounds {
                ask = tracks::send(ui, place, track, bank * BANK + n, look.buses).or(ask);
            }
        }
        y += RACK;
    }
    ui.painter()
        .rect_filled(at(y + 2., 3., 49., 73.), 2., SHADE);
    head(ui, y, "I / O");
    if sounds {
        tracks::source(ui, at(y + 14., 5., 17., 69.), track);
        ask = tracks::output(ui, at(y + 32., 5., 17., 69.), track, look.buses).or(ask);
    }
    if vca {
        let place = at(y + 14., 5., 17., 69.);
        let act = groups::assignment(ui, place, look.doc, look.track);
        ask = act.map(Ask::Track).or(ask);
    }
    y += PATHS;

    ui.painter()
        .rect_filled(at(y + 2., 3., 31., 73.), 2., SHADE);
    head(ui, y, "AUTO");
    if !folder {
        ask = tracks::automated(ui, at(y + 14., 5., 17., 69.), track).or(ask);
    }
    ui.painter()
        .rect_filled(at(y + 37., 3., 475., 73.), 2., SHADE);
    let group = at(y + 78., 6., 17., 67.);
    let act = groups::indicator(ui, group, look.doc, look.track);
    ask = act.map(Ask::Track).or(ask);
    if sounds {
        ask = pans(ui, at(y + 98., 3., 65., 73.), track).or(ask);
    }
    if track.props.folder.is_some() {
        ask = tracks::disclosure(ui, at(y + 142., 27., 17., 25.), track, look.track).or(ask);
    }
    ask = tracks::switches(
        ui,
        [
            at(y + 166., 42., 20., 28.),
            at(y + 166., 10., 20., 28.),
            at(y + 191., 10., 20., 28.),
            at(y + 191., 42., 20., 28.),
        ],
        track,
        (look.solo, look.safe),
    )
    .or(ask);
    let mut gain = track.gain;
    if !folder {
        fader(ui, at(y + 215., 3., 246., 30.), &mut gain);
    }
    let bars = look.meter.level[usize::from(!look.ahead)];
    let mut dark = show_meter(ui, at(y + 218., 33., 234., 40.), bars, look.meter.clipped);
    let row = at(y + 461., 5., 17., 69.);
    ui.painter().rect_filled(row, 2., WELL);
    ui.scope(|ui| {
        tracks::numbers(ui);
        if folder {
            return;
        }
        let place = Rect::from_min_size(row.min, vec2(35., 17.));
        ui.put(place, decibel_field(&mut gain))
            .on_hover_text("Volume");
    });
    let peak = Rect::from_min_max(pos2(row.left() + 36., row.top()), row.max);
    let touch = ui.interact(peak, ui.id().with("peak"), egui::Sense::click());
    let shown = written(look.meter.peak);
    let ink = if look.meter.clipped { RED } else { NUMBER };
    text(ui, peak.center(), Align2::CENTER_CENTER, 10., ink, &shown);
    dark |= touch.on_hover_text("Peak level · click to clear").clicked();
    icons::mark(ui, at(y + 481., 57., 15., 16.), tracks::art(track), LABEL);
    let press = tracks::name(ui, at(y + 500., 3., 15., 73.), track, look.picked);
    ask = tracks::named(ui, &press, track, look.folders).or(ask);
    if !look.doc.is_active(look.track) {
        ui.painter().rect_filled(area, 0., BAR.gamma_multiply(0.55));
    }
    if gain != track.gain {
        ask = Some(Ask::Mix(Box::new(Track {
            gain,
            ..track.clone()
        })));
    }
    (ask, dark)
}
/// One knob, or one for each side, with their positions in numbers below.
fn pans(ui: &mut egui::Ui, area: Rect, track: &Track) -> Option<Ask> {
    let (mut balance, mut pan) = (track.balance, track.pan);
    let mut split = brotools_engine::Pan {
        left: balance,
        right: None,
        center: 0.,
    };
    let moving = !track.pan_points.is_empty();
    let sides = pan.as_mut().unwrap_or(&mut split);
    let both = sides.right.is_some();
    let knob = |x: f32| Rect::from_min_size(area.min + vec2(x, 5.), vec2(36., 36.));
    let field = Rect::from_min_size(area.min + vec2(2., 47.), vec2(69., 16.));
    ui.painter().rect_filled(field, 2., WELL);
    ui.scope(|ui| {
        tracks::numbers(ui);
        if moving {
            ui.disable();
        }
        dial(
            ui,
            knob(if both { 0. } else { 18. }),
            "Pan",
            &mut sides.left,
        );
        let half = vec2(if both { 34. } else { 69. }, 16.);
        let place = Rect::from_min_size(field.min, half);
        ui.put(place, tracks::pan_field(&mut sides.left));
        if let Some(right) = &mut sides.right {
            dial(ui, knob(37.), "Right pan", right);
            let place = place.translate(vec2(35., 0.));
            ui.put(place, tracks::pan_field(right));
        }
    });
    if pan.is_none() {
        balance = split.left;
    }
    ((balance, pan) != (track.balance, track.pan)).then(|| {
        Ask::Mix(Box::new(Track {
            balance,
            pan,
            ..track.clone()
        }))
    })
}
fn dial(ui: &mut egui::Ui, at: Rect, name: &str, value: &mut f32) {
    let touch = ui.interact(at, ui.id().with(name), egui::Sense::click_and_drag());
    let on = ui.is_enabled();
    touch.widget_info(|| egui::WidgetInfo::slider(on, f64::from(*value), name));
    if touch.double_clicked() || touch.clicked() && ui.input(|i| i.modifiers.alt) {
        *value = 0.;
    } else if touch.dragged() {
        let moved = touch.drag_delta();
        let speed = match ui.input(|i| i.modifiers.command) {
            true => 0.002,
            false => 0.01,
        };
        *value = (*value + (moved.x - moved.y) * speed).clamp(-1., 1.);
    }
    let lit = touch.hovered() || touch.dragged();
    let touch = touch.on_hover_text("Drag to pan · double-click for the center");
    let p = ui.painter();
    let (middle, size) = (touch.rect.center(), 13.);
    // Three quarters of a turn, as on hardware.
    let turn = |v: f32| (v * 0.75 - 0.5) * std::f32::consts::PI;
    let on = |v: f32, far: f32| middle + egui::Vec2::angled(turn(v)) * far;
    let arc = |from: f32, to: f32| {
        let points = (0..=24).map(|n| on(from + (to - from) * n as f32 / 24., size + 3.));
        points.collect::<Vec<_>>()
    };
    p.add(egui::Shape::line(arc(-1., 1.), Stroke::new(2_f32, EDGE)));
    p.add(egui::Shape::line(
        arc(0., *value),
        Stroke::new(2_f32, NUMBER),
    ));
    p.circle_filled(middle, size, if lit { FACE_OVER } else { FACE });
    p.circle_stroke(middle, size, Stroke::new(1_f32, RIM));
    p.line_segment(
        [on(*value, 4.), on(*value, size - 1.)],
        Stroke::new(2_f32, C::WHITE),
    );
}
/// The slot, its scale and the cap. Marks sit where the cap's line meets them.
fn fader(ui: &mut egui::Ui, area: Rect, gain: &mut f32) {
    let touch = ui.interact(area, ui.id().with("fader"), egui::Sense::click_and_drag());
    let level = f64::from(decibels(*gain).max(-144.));
    touch.widget_info(|| egui::WidgetInfo::slider(true, level, "Volume"));
    let slot = Rect::from_center_size(area.center(), vec2(4., area.height() - 34.));
    let y = |gain: f32| slot.bottom() - throw(gain) * slot.height();
    let held = ui.id().with("hold");
    if touch.double_clicked() || touch.clicked() && ui.input(|i| i.modifiers.alt) {
        *gain = 1.;
    } else if touch.drag_started()
        && let Some(from) = ui.input(|i| i.pointer.press_origin())
    {
        // The cap keeps its distance to the pointer that took hold of it.
        ui.data_mut(|d| d.insert_temp(held, (from.y, y(*gain))));
    }
    if touch.dragged()
        && let Some(at) = touch.interact_pointer_pos()
        && let Some((from, cap)) = ui.data(|d| d.get_temp::<(f32, f32)>(held))
    {
        // Fine moves with Ctrl or Cmd, as elsewhere on a console.
        let slow = match ui.input(|i| i.modifiers.command) {
            true => 0.2,
            false => 1.,
        };
        let place = cap + (at.y - from) * slow;
        *gain = gain_at((slot.bottom() - place) / slot.height());
    }
    let lit = touch.hovered() || touch.dragged();
    touch.on_hover_text("Double-click for 0 dB · Ctrl/Cmd-drag for fine moves");
    let p = ui.painter_at(area);
    for mark in [12i32, 6, 0, -5, -10, -15, -20, -30, -40, -60] {
        let at = y(10f32.powf(mark as f32 / 20.));
        let ink = if mark == 0 { C::WHITE } else { LABEL };
        for side in [-9., 5.] {
            let x = slot.center().x + side;
            p.hline(x..=x + 4., at, Stroke::new(1_f32, ink.gamma_multiply(0.6)));
        }
    }
    p.rect_filled(slot, 2., WELL);
    p.rect_stroke(
        slot,
        2.,
        Stroke::new(1_f32, EDGE),
        egui::StrokeKind::Outside,
    );
    let cap = Rect::from_center_size(pos2(slot.center().x, y(*gain)), vec2(20., 34.));
    p.rect_filled(cap.translate(vec2(1., 2.)), 3., C::from_black_alpha(110));
    let shade = |v: u8| C::from_gray(if lit { v.saturating_add(18) } else { v });
    p.rect_filled(cap, 3., shade(118));
    let (upper, lower) = cap.split_top_bottom_at_fraction(0.5);
    p.rect_filled(upper.shrink2(vec2(1., 3.)), 1., shade(146));
    p.rect_filled(lower.shrink2(vec2(1., 3.)), 1., shade(96));
    p.rect_stroke(cap, 3., Stroke::new(1_f32, EDGE), egui::StrokeKind::Outside);
    p.hline(cap.x_range(), cap.center().y, Stroke::new(2_f32, C::WHITE));
}
/// Returns whether the clip light was clicked.
fn show_meter(ui: &mut egui::Ui, area: Rect, bars: [f32; 2], clipped: bool) -> bool {
    let touch = ui.interact(area, ui.id().with("meter"), egui::Sense::click());
    let p = ui.painter_at(area);
    let scale = |level: f32| (1. + decibels(level) / FLOOR).clamp(0., 1.);
    let (top, bottom) = (area.top() + 9., area.bottom() - 2.);
    let y = |part: f32| bottom - part * (bottom - top);
    for mark in [0i32, 3, 6, 10, 15, 20, 30, 40, 50, 60] {
        p.text(
            pos2(area.left() + 14., y(1. - mark as f32 / FLOOR).max(top + 3.)),
            Align2::RIGHT_CENTER,
            mark,
            FontId::proportional(8.),
            LABEL,
        );
    }
    for (side, level) in bars.into_iter().enumerate() {
        let left = area.left() + 17. + side as f32 * 11.;
        let column = left..=left + 9.;
        let light = Rect::from_x_y_ranges(column.clone(), area.top()..=area.top() + 6.);
        p.rect_filled(light, 1., if clipped { RED } else { WELL });
        p.rect_filled(
            Rect::from_x_y_ranges(column.clone(), top..=bottom),
            0.,
            WELL,
        );
        let mut from = 0.;
        // Green up to -12 dB, yellow up to -3 dB, then red.
        for (limit, color) in [
            (0.251, NUMBER),
            (0.708, C::from_rgb(232, 196, 60)),
            (1., RED),
        ] {
            let to = scale(level.min(limit));
            if to > from {
                let bar = Rect::from_x_y_ranges(column.clone(), y(to)..=y(from));
                p.rect_filled(bar, 0., color);
                from = to;
            }
        }
    }
    touch.on_hover_text("Click to clear").clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Pos2;

    #[test]
    fn the_fader_reaches_every_level_and_reads_in_decibels() {
        for gain in [0., 0.001, 0.25, 1., 2., 4.] {
            let back = gain_at(throw(gain));
            assert!((back - gain).abs() <= gain * 1e-3, "{gain} became {back}");
        }
        assert!(throw(1.) > 0.55 && throw(1.) < 0.7);
        assert!((0..100).all(|n| gain_at(n as f32 / 100.) <= gain_at((n + 1) as f32 / 100.)));
        assert_eq!(gain_at(7.), LOUDEST);
        assert_eq!(
            [0., 1., 0.999_9, 2., 0.5].map(written),
            ["-∞", "0.0", "0.0", "+6.0", "-6.0"]
        );
        assert_eq!(understood("-inf"), Some(0.));
        assert_eq!(understood(" 0 dB"), Some(1.));
        assert_eq!(understood("40"), Some(LOUDEST));
        assert_eq!(understood("loud"), None);
        assert!((understood("-6,0").unwrap() - 0.501).abs() < 0.001);
    }
    #[test]
    fn meters_fall_and_the_clip_light_stays() {
        let mut meters = Meters::default();
        meters.listen(None, 1);
        meters.strips[0].level[1] = [1., 0.5];
        meters.strips[0].clipped = true;
        (0..200).for_each(|_| meters.listen(None, 1));
        assert_eq!(meters.strips[0].level[1], [0.; 2]);
        assert!(meters.strips[0].clipped);
    }

    struct Window {
        ctx: egui::Context,
        studio: Studio,
        time: f64,
        _dir: tempfile::TempDir,
    }
    impl Window {
        fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let file = dir.path().join("one.wav");
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut wav = hound::WavWriter::create(&file, spec)?;
            (0..4_800).try_for_each(|_| wav.write_sample(8_000i16))?;
            wav.finalize()?;
            let path = dir.path().join("mix.brotools");
            Session::stems(&path, &[file])?.save_new(&path)?;
            let mut studio = Studio::default();
            studio.run(Action::Open(path))?;
            let mut window = Self {
                ctx: egui::Context::default(),
                studio,
                time: 0.,
                _dir: dir,
            };
            window.frame(vec![]);
            window.frame(vec![]);
            Ok(window)
        }
        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 1.;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 700.))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let studio = &mut self.studio;
            let _ = self.ctx.run(input, |ctx| {
                let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                panel.show(ctx, |ui| studio.mix_window(ui));
            });
        }
        fn drag(&mut self, from: Pos2, to: Pos2) {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.frame(vec![button(from, true)]);
            self.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(vec![button(to, false)]);
            self.frame(vec![]);
        }
    }
    #[test]
    fn dragging_a_fader_is_one_undo_step() -> Result<()> {
        let mut window = Window::new()?;
        // Whatever is between, the fader is the only thing that moves the gain.
        let x = 3. + 15.;
        let gain = |w: &Window| w.studio.doc.as_ref().unwrap().tracks[0].gain;
        let mut y = 690.;
        while gain(&window) == 1. && y > 200. {
            window.drag(pos2(x, y), pos2(x, y + 40.));
            y -= 10.;
        }
        assert!(gain(&window) < 0.8, "{}", gain(&window));
        window.studio.run(Action::Undo(false))?;
        assert_eq!(gain(&window), 1.);
        Ok(())
    }
    #[test]
    fn showing_the_mixer_changes_nothing() -> Result<()> {
        let mut window = Window::new()?;
        for gain in [4., 9.5, 0.77777] {
            window.studio.doc.as_mut().unwrap().tracks[0].gain = gain;
            window.studio.saved = window.studio.doc.clone();
            window.frame(vec![]);
            window.frame(vec![]);
            let now = window.studio.doc.as_ref().unwrap().tracks[0].gain;
            assert_eq!(now, gain);
            assert!(!window.studio.dirty());
        }
        Ok(())
    }
    #[test]
    fn another_session_starts_with_dark_meters() -> Result<()> {
        let mut window = Window::new()?;
        let path = window.studio.path.clone();
        window.studio.meters.listen(None, 1);
        window.studio.meters.strips[0].clipped = true;
        window.studio.run(Action::Open(path))?;
        assert!(window.studio.meters.strips.iter().all(|m| !m.clipped));
        Ok(())
    }
    #[test]
    fn wiring_changes_are_undone_in_one_step_and_loops_refused() -> Result<()> {
        let mut window = Window::new()?;
        let studio = &mut window.studio;
        let before = studio.doc.clone();
        studio.rewire(Wire::Bus(0))?;
        let tracks = &studio.doc.as_ref().unwrap().tracks;
        assert_eq!(tracks[0].routing.sends[0].bus, "Aux 1");
        assert!(tracks[1].routing.auxiliary);
        let send = BusSend {
            bus: "Aux 1".into(),
            gain: 0.5,
            pre_fader: true,
            ..Default::default()
        };
        studio.rewire(Wire::Change(0, 0, send.clone()))?;
        studio.rewire(Wire::Output(0, Some("Aux 1".into())))?;
        let kept = studio.doc.clone();
        // A bus cannot feed itself.
        assert!(
            studio
                .rewire(Wire::Output(1, Some("Aux 1".into())))
                .is_err()
        );
        assert_eq!(studio.doc, kept);
        assert_eq!(kept.unwrap().tracks[0].routing.sends, [send]);
        for _ in 0..3 {
            studio.run(Action::Undo(false))?;
        }
        assert_eq!(studio.doc, before);
        Ok(())
    }
}
