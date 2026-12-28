//! The mixer. Strips show the same tracks as the timeline, from the inserts at
//! the top to the fader and its meter at the bottom.
use super::*;
use brotools_engine::{
    Send as BusSend, Track,
    plugins::{CATALOG, MAX_INSERTS, spec},
};

const STRIP: f32 = 116.;
const SLOT: f32 = 19.;
const FADER: f32 = 210.;
/// Slots on show until a track uses more of them.
const SLOTS: usize = 5;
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
fn throw(gain: f32) -> f32 {
    if gain <= 0. {
        return 0.;
    }
    let law = (6. * gain.log2() + 192.) / 204.;
    law.max(0.).powi(8).min(1.)
}
fn gain_at(throw: f32) -> f32 {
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
fn written(gain: f32) -> String {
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
struct Meter {
    /// Ahead of the fader, then behind it.
    level: [[f32; 2]; 2],
    clipped: bool,
}
#[derive(Default)]
pub(super) struct Meters {
    strips: Vec<Meter>,
    /// Show what arrives at the fader instead of what leaves it.
    ahead: bool,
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
        }
    }
    /// A new stream starts with the lights off.
    pub fn clear(&mut self) {
        self.strips.clear();
    }
}

/// A change to the wiring, as opposed to a level that moves while playing.
enum Wire {
    Output(usize, Option<String>),
    Send(usize, String),
    /// A new auxiliary, and the track that sends to it.
    Bus(usize),
    Change(usize, usize, BusSend),
    Unsend(usize, usize),
    Insert(usize, &'static str),
}

/// A label in a well that acts as a button.
fn slot(ui: &mut egui::Ui, text: &str, lit: bool) -> egui::Response {
    let text = RichText::new(text).size(11.5);
    let button = egui::Button::new(if lit { text } else { text.color(DIM) })
        .truncate()
        .fill(if lit { C::from_rgb(45, 56, 69) } else { BG })
        .corner_radius(3.);
    ui.add_sized([ui.available_width(), SLOT], button)
}

impl Studio {
    pub(super) fn view_switch(&mut self, ui: &mut egui::Ui) {
        for (view, name) in [(View::Edit, "Edit"), (View::Mix, "Mix")] {
            let pick = ui.selectable_label(self.view == view, name);
            if pick
                .on_hover_text("Ctrl/Cmd = · switch between the Edit and Mix windows")
                .clicked()
            {
                self.view = view;
            }
        }
    }
    pub(super) fn mix_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            self.view_switch(ui);
            ui.separator();
            ui.checkbox(&mut self.meters.ahead, "Pre-fader metering");
            if ui
                .button("Clear clips")
                .on_hover_text("Turns off the red lights")
                .clicked()
            {
                let strips = self.meters.strips.iter_mut();
                strips.for_each(|m| m.clipped = false);
            }
        });
    }
    pub(super) fn mix_window(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.doc else {
            return self.timeline(ui);
        };
        let count = doc.tracks.len();
        let used = |f: fn(&Track) -> usize| {
            let most = doc.tracks.iter().map(f).max().unwrap_or(0);
            (most + 1).clamp(SLOTS, MAX_INSERTS)
        };
        let inserts = used(|t| t.inserts.len());
        let sends = used(|t| t.routing.sends.len());
        let buses = doc
            .tracks
            .iter()
            .filter(|t| t.routing.auxiliary)
            .map(|t| t.name.clone())
            .collect::<Vec<_>>();
        let mut wire = None;
        let mut rack = None;
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    for i in 0..count {
                        ui.push_id(("strip", i), |ui| {
                            egui::Frame::new()
                                .fill(PANEL)
                                .corner_radius(4.)
                                .inner_margin(6)
                                .show(ui, |ui| {
                                    ui.set_width(STRIP - 12.);
                                    // Rows line up only if every one is as high.
                                    let space = ui.spacing_mut();
                                    space.item_spacing = vec2(3., 2.);
                                    space.button_padding = vec2(4., 1.);
                                    space.interact_size = vec2(24., SLOT);
                                    ui.vertical(|ui| {
                                        self.racks(ui, i, inserts, &mut rack, &mut wire);
                                        self.sends(ui, i, sends, &buses, &mut wire);
                                        self.output_path(ui, i, &buses, &mut wire);
                                        self.controls(ui, i);
                                    });
                                });
                        });
                    }
                });
            });
        if !ui.input(|i| i.pointer.primary_down()) {
            self.commit_pending_mix();
        }
        if let Some((track, slot)) = rack {
            self.open_rack_at(track, slot);
        }
        if let Some(wire) = wire
            && let Err(e) = self.rewire(wire)
        {
            self.status = format!("Error · {e}");
        }
    }
    fn racks(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
        rows: usize,
        rack: &mut Option<(usize, usize)>,
        wire: &mut Option<Wire>,
    ) {
        ui.label(RichText::new("INSERTS").size(10.).color(DIM));
        let Some(doc) = &self.doc else { return };
        let list = &doc.tracks[i].inserts;
        let mut bypass = None;
        for n in 0..rows {
            let Some(insert) = list.get(n) else {
                // Chains have no gaps, so the first free row takes the next one.
                if n == list.len() {
                    ui.menu_button(RichText::new("+").size(11.5), |ui| {
                        for s in CATALOG {
                            if ui.button(s.name).clicked() {
                                *wire = Some(Wire::Insert(i, s.id));
                                ui.close();
                            }
                        }
                    })
                    .response
                    .on_hover_text("Add a plug-in");
                } else {
                    ui.allocate_space(vec2(ui.available_width(), SLOT));
                }
                continue;
            };
            let lit = !insert.bypass && spec(&insert.plugin).is_some();
            let title = insert.title().to_string();
            let press =
                slot(ui, &title, lit).on_hover_text(format!("{title}\nCtrl/Cmd-click to bypass"));
            if press.clicked() {
                if ui.input(|i| i.modifiers.command) {
                    bypass = Some(n);
                } else {
                    *rack = Some((i, n));
                }
            }
        }
        if let Some(n) = bypass
            && let Some(doc) = &mut self.doc
        {
            self.mix_before.get_or_insert_with(|| doc.clone());
            let insert = &mut doc.tracks[i].inserts[n];
            insert.bypass = !insert.bypass;
            self.recovery.changed();
            self.update_inserts();
        }
    }
    fn sends(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        rows: usize,
        buses: &[String],
        wire: &mut Option<Wire>,
    ) {
        ui.add_space(4.);
        ui.label(RichText::new("SENDS").size(10.).color(DIM));
        let Some(doc) = &self.doc else { return };
        let track = &doc.tracks[i];
        let own = |name: &String| track.routing.auxiliary && *name == track.name;
        for n in 0..rows {
            let Some(send) = track.routing.sends.get(n) else {
                if n == track.routing.sends.len() {
                    ui.menu_button(RichText::new("+").size(11.5), |ui| {
                        for bus in buses.iter().filter(|b| !own(b)) {
                            if ui.button(bus).clicked() {
                                *wire = Some(Wire::Send(i, bus.clone()));
                                ui.close();
                            }
                        }
                        if ui.button("New auxiliary").clicked() {
                            *wire = Some(Wire::Bus(i));
                            ui.close();
                        }
                    })
                    .response
                    .on_hover_text("Send to a bus");
                } else {
                    ui.allocate_space(vec2(ui.available_width(), SLOT));
                }
                continue;
            };
            let press = slot(ui, &send.bus, send.gain > 0.).on_hover_text(format!(
                "{} · {} dB",
                send.bus,
                written(send.gain)
            ));
            // The level is applied once, when the window closes or on release.
            let kept = ui.id().with(("send", n));
            egui::Popup::menu(&press)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    let mut draft = ui
                        .data(|d| d.get_temp::<BusSend>(kept))
                        .unwrap_or_else(|| send.clone());
                    ui.strong(&send.bus);
                    let mut at = throw(draft.gain);
                    let level = ui.horizontal(|ui| {
                        let slider = egui::Slider::new(&mut at, 0.0..=1.).show_value(false);
                        let slider = ui.add(slider);
                        ui.monospace(format!("{} dB", written(draft.gain)));
                        slider
                    });
                    let level = level.inner;
                    if level.changed() {
                        draft.gain = gain_at(at);
                    }
                    if ui.button("0 dB").clicked() {
                        draft.gain = 1.;
                    }
                    ui.checkbox(&mut draft.pre_fader, "Pre-fader");
                    let held = level.dragged() || level.is_pointer_button_down_on();
                    if held || draft == *send {
                        ui.data_mut(|d| match held {
                            true => d.insert_temp(kept, draft),
                            false => d.remove::<BusSend>(kept),
                        });
                    } else {
                        ui.data_mut(|d| d.remove::<BusSend>(kept));
                        *wire = Some(Wire::Change(i, n, draft));
                    }
                    if ui.button("Remove send").clicked() {
                        *wire = Some(Wire::Unsend(i, n));
                        ui.close();
                    }
                });
        }
    }
    fn output_path(&self, ui: &mut egui::Ui, i: usize, buses: &[String], wire: &mut Option<Wire>) {
        ui.add_space(4.);
        ui.label(RichText::new("OUTPUT").size(10.).color(DIM));
        let Some(doc) = &self.doc else { return };
        let track = &doc.tracks[i];
        let now = &track.routing.output;
        let name = now.as_deref().unwrap_or("Master");
        let press = slot(ui, name, true).on_hover_text(format!("Output · {name}"));
        egui::Popup::menu(&press).show(|ui| {
            if ui.selectable_label(now.is_none(), "Master").clicked() && now.is_some() {
                *wire = Some(Wire::Output(i, None));
            }
            let own = |name: &String| track.routing.auxiliary && *name == track.name;
            for bus in buses.iter().filter(|b| !own(b)) {
                let here = now.as_ref() == Some(bus);
                if ui.selectable_label(here, bus).clicked() && !here {
                    *wire = Some(Wire::Output(i, Some(bus.clone())));
                }
            }
        });
    }
    fn controls(&mut self, ui: &mut egui::Ui, i: usize) {
        let color = PALETTE[i % PALETTE.len()];
        let Some(doc) = &self.doc else { return };
        let mut track = doc.tracks[i].clone();
        ui.add_space(4.);
        match &mut track.pan {
            Some(pan) => pan_dials(ui, pan, !track.pan_points.is_empty()),
            None => {
                // The balance looks and types like any other pan.
                let mut pan = brotools_engine::Pan {
                    left: track.balance,
                    right: None,
                    center: 0.,
                };
                pan_dials(ui, &mut pan, false);
                track.balance = pan.left;
            }
        }
        let mut solo = false;
        ui.horizontal(|ui| {
            if track.routing.auxiliary {
                ui.colored_label(ACCENT, "AUX");
            } else {
                let pick = ui.selectable_label(self.solo == Some(i), "S");
                solo = pick.on_hover_text("Solo monitor").clicked();
            }
            let pick = ui.selectable_label(track.mute, "M");
            if pick.on_hover_text("Mute").clicked() {
                track.mute = !track.mute;
            }
            if !track.gain_points.is_empty() {
                ui.colored_label(DIM, "auto")
                    .on_hover_text("Volume automation multiplies this fader");
            }
        });
        let meter = self.meters.strips.get(i).copied().unwrap_or_default();
        let bars = meter.level[usize::from(!self.meters.ahead)];
        ui.horizontal(|ui| {
            fader(ui, &mut track.gain);
            if show_meter(ui, bars, meter.clipped)
                && let Some(m) = self.meters.strips.get_mut(i)
            {
                m.clipped = false;
            }
        });
        let level = egui::DragValue::from_get_set(|new| {
            if let Some(level) = new {
                track.gain = 10f32.powf(level as f32 / 20.).min(LOUDEST);
                if level <= -144. {
                    track.gain = 0.;
                }
            }
            f64::from(decibels(track.gain).max(-144.))
        })
        .speed(0.1)
        .range(-144.0..=12.04)
        .custom_formatter(|level, _| match level {
            l if l <= -144. => written(0.),
            l => written(10f32.powf(l as f32 / 20.)),
        })
        .custom_parser(|text| {
            let gain = understood(text)?;
            Some(f64::from(decibels(gain).max(-144.)))
        })
        .suffix(" dB");
        ui.add_sized([ui.available_width(), 20.], level)
            .on_hover_text("Volume");
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.), egui::Sense::hover());
        ui.painter().rect_filled(r, 2., color);
        ui.add_sized(
            [ui.available_width(), 18.],
            egui::Label::new(RichText::new(&track.name).strong()).truncate(),
        )
        .on_hover_text(&track.name);
        if solo {
            self.solo = (self.solo != Some(i)).then_some(i);
            self.mix();
        }
        let Some(doc) = &mut self.doc else { return };
        if track != doc.tracks[i] {
            self.mix_before.get_or_insert_with(|| doc.clone());
            doc.tracks[i] = track;
            self.recovery.changed();
            self.mix();
        }
    }
    /// Prepares the session with another wiring, as one undo step.
    fn rewire(&mut self, wire: Wire) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        match wire {
            Wire::Insert(i, id) => {
                let list = &mut next.tracks[i].inserts;
                list.push(brotools_engine::plugins::Insert::new(id));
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
            Wire::Change(i, n, send) => next.tracks[i].routing.sends[n] = send,
            Wire::Unsend(i, n) => {
                next.tracks[i].routing.sends.remove(n);
            }
        }
        // Keep the view where it was. A new session would reset it.
        let solo = self.solo;
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.solo = solo;
        self.history.record(before);
        Ok(())
    }
}

fn fader(ui: &mut egui::Ui, gain: &mut f32) {
    let (r, touch) = ui.allocate_exact_size(vec2(62., FADER), egui::Sense::click_and_drag());
    let track = Rect::from_min_max(
        pos2(r.right() - 20., r.top() + 9.),
        pos2(r.right() - 16., r.bottom() - 9.),
    );
    let y = |gain: f32| track.bottom() - throw(gain) * track.height();
    let held = ui.id().with("hold");
    if touch.double_clicked() || touch.clicked() && ui.input(|i| i.modifiers.alt) {
        *gain = 1.;
    } else if touch.drag_started()
        && let Some(from) = ui.input(|i| i.pointer.press_origin())
    {
        // The knob keeps its distance to the pointer that took hold of it.
        ui.data_mut(|d| d.insert_temp(held, (from.y, y(*gain))));
    }
    if touch.dragged()
        && let Some(at) = touch.interact_pointer_pos()
        && let Some((from, knob)) = ui.data(|d| d.get_temp::<(f32, f32)>(held))
    {
        // Fine moves with Ctrl or Cmd, as elsewhere on a console.
        let slow = if ui.input(|i| i.modifiers.command) {
            0.2
        } else {
            1.
        };
        let place = knob + (at.y - from) * slow;
        *gain = gain_at((track.bottom() - place) / track.height());
    }
    let touch = touch.on_hover_text("Double-click for 0 dB · Ctrl/Cmd-drag for fine moves");
    let p = ui.painter_at(r);
    for mark in [12i32, 6, 0, -5, -10, -20, -30, -40, -60] {
        let at = y(10f32.powf(mark as f32 / 20.));
        let line = Stroke::new(1_f32, DIM.gamma_multiply(0.5));
        p.hline(track.left() - 9.0..=track.left() - 3., at, line);
        p.text(
            pos2(track.left() - 12., at),
            Align2::RIGHT_CENTER,
            mark.abs(),
            FontId::proportional(10.),
            if mark == 0 { C::WHITE } else { DIM },
        );
    }
    p.rect_filled(track, 2., BG);
    let knob = Rect::from_center_size(pos2(track.center().x, y(*gain)), vec2(28., 16.));
    let lit = touch.hovered() || touch.dragged();
    p.rect_filled(knob, 3., C::from_gray(if lit { 205 } else { 176 }));
    p.hline(
        knob.x_range().shrink(3.),
        knob.center().y,
        Stroke::new(2_f32, BG),
    );
}
/// Returns whether the clip light was clicked.
fn show_meter(ui: &mut egui::Ui, bars: [f32; 2], clipped: bool) -> bool {
    let (r, touch) = ui.allocate_exact_size(vec2(20., FADER), egui::Sense::click());
    let p = ui.painter_at(r);
    let light = Rect::from_min_size(r.min, vec2(20., 6.));
    p.rect_filled(light, 2., if clipped { C::LIGHT_RED } else { BG });
    let scale = |level: f32| (1. + decibels(level) / FLOOR).clamp(0., 1.);
    for (side, level) in bars.into_iter().enumerate() {
        let left = r.left() + side as f32 * 11.;
        let well = Rect::from_min_max(pos2(left, r.top() + 9.), pos2(left + 9., r.bottom()));
        p.rect_filled(well, 1., BG);
        let mut from = 0.;
        // Green up to -12 dB, yellow up to -3 dB, then red.
        for (top, color) in [
            (0.251, ACCENT),
            (0.708, C::from_rgb(255, 207, 112)),
            (1., C::LIGHT_RED),
        ] {
            let to = scale(level.min(top));
            if to > from {
                let y = |at: f32| well.bottom() - at * well.height();
                let part = Rect::from_min_max(pos2(left, y(to)), pos2(left + 9., y(from)));
                p.rect_filled(part, 0., color);
            }
            from = scale(top);
        }
    }
    touch
        .on_hover_text("Click to clear the clip light")
        .clicked()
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
        let x = 6. + 62. - 18.;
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
