//! How closely the Edit window looks at the session: zoom, its presets, and
//! the height of the waveforms.
use super::*;
use egui::{Key, Modifiers};
use skin::{Key as Face, LABEL, key};
use toolbar::BLUE;

/// The closest that the tracks can be looked at.
const CLOSEST: f32 = 65_536.;
/// The least and the most that waveforms are drawn out.
const TALL: std::ops::RangeInclusive<f32> = 0.125..=64.;
/// One step of the height of waveforms.
const STEP: f32 = std::f32::consts::SQRT_2;
/// Frames to a point at which whole recordings are kept ready.
const OVERVIEW: f64 = 256.;
/// A button held this long opens its menu. A shorter press is a click.
const HOLD: f64 = 0.85;

/// A part of the session, which stays the same when the session grows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    first: f64,
    visible: f64,
    tall: f32,
    notes: Notes,
}
impl View {
    pub(super) fn visible(&self) -> f64 {
        self.visible
    }
    /// The first frame in view.
    pub(super) fn first(&self) -> f64 {
        self.first
    }
    /// The same part of the session, apart from rounding.
    fn beside(&self, other: &Self) -> bool {
        // A step of one frame counts, unless it is less than the zoom can tell.
        let near = |a: f64, b: f64| (a - b).abs() <= 2e-7 * self.visible + 1e-6;
        near(self.first, other.first) && near(self.visible, other.visible)
    }
    fn alike(&self, other: &Self) -> bool {
        self.notes == other.notes
            && self.beside(other)
            && (self.tall / other.tall - 1.).abs() < 1e-5
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Notes {
    pub tight: bool,
    pub steps: i8,
}
type Scales = std::collections::BTreeMap<usize, f32>;
struct Stretch {
    from: View,
    origin: egui::Pos2,
    frame: u64,
    vertical: Option<bool>,
    tracks: Vec<usize>,
    original: Scales,
}
pub(super) struct Zooming {
    stretch: Option<Stretch>,
    scales: Scales,
    previous_scales: Option<Scales>,
    pub notes: Notes,
    /// Frames to a point.
    pub presets: [f64; 5],
    /// How much the waveforms are drawn out.
    pub tall: f32,
    /// The view ahead of the last change.
    before: Option<View>,
    /// The view when the drag of a button began, and where it was pressed.
    dragged: Option<(View, egui::Pos2)>,
    /// Points that the tracks had when they were last drawn.
    pub width: f32,
    /// The height that all the tracks share.
    pub deep: f32,
    pub toggle: zoom_toggle::Toggle,
}
impl Default for Zooming {
    fn default() -> Self {
        Self {
            stretch: None,
            scales: Scales::new(),
            previous_scales: None,
            notes: Notes::default(),
            presets: [4096., 1024., 256., 64., 16.],
            tall: 1.,
            before: None,
            dragged: None,
            width: 1000.,
            deep: 400.,
            toggle: Default::default(),
        }
    }
}
impl Zooming {
    /// Another session has no earlier view.
    pub fn reset(&mut self) {
        (self.tall, self.before, self.dragged) = (1., None, None);
        self.stretch = None;
        self.scales.clear();
        self.previous_scales = None;
        self.toggle.reset();
    }
    pub fn waveform(&self, i: usize) -> f32 {
        (self.tall * self.scales.get(&i).copied().unwrap_or(1.)).clamp(*TALL.start(), *TALL.end())
    }
    pub fn follow(&mut self, places: &[Option<usize>]) {
        self.stretch = None;
        for scales in std::iter::once(&mut self.scales).chain(&mut self.previous_scales) {
            *scales = scales
                .iter()
                .filter_map(|(&i, &v)| Some((places.get(i).copied().flatten()?, v)))
                .collect();
        }
    }
}

/// What a key or a button does to the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Look {
    /// This much closer, around the cursor.
    Closer(f32),
    /// The waveforms this much higher.
    Taller(f32),
    /// The whole session, with the waveforms at their usual height or as they are.
    Whole(bool),
    /// The waveforms at their usual height.
    Plain,
    Notes(i8),
    Selection,
    Overview,
    /// As it was before the last change.
    Back,
    Preset(usize),
    /// To the view of Zoom Toggle, or back.
    Toggle,
    /// Stay in it for good.
    Settle,
}

/// Where the mouse button came up in this frame, and what was held then.
/// Both can have changed again before the window is drawn.
fn releases(i: &egui::InputState) -> impl DoubleEndedIterator<Item = (egui::Pos2, Modifiers)> + '_ {
    i.events.iter().filter_map(|e| match e {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        } => Some((*pos, *modifiers)),
        _ => None,
    })
}
pub(super) fn released(i: &egui::InputState) -> Option<(egui::Pos2, Modifiers)> {
    releases(i).next_back()
}
pub(super) fn clicked_with(ctx: &egui::Context) -> Modifiers {
    ctx.input(|i| released(i).map_or(i.modifiers, |r| r.1))
}

/// The keys for it, with those that go by the Keyboard Focus on the commands.
pub(super) fn look_keys(commands: bool) -> Vec<(Modifiers, Key, Look)> {
    let (all, alt) = (Modifiers::COMMAND, Modifiers::ALT);
    let (closer, wider) = (Key::CloseBracket, Key::OpenBracket);
    let mut keys = vec![
        (all, closer, Look::Closer(2.)),
        (all, wider, Look::Closer(0.5)),
        (all | alt, closer, Look::Taller(STEP)),
        (all | alt, wider, Look::Taller(1. / STEP)),
        (all | alt, Key::E, Look::Back),
        (alt, Key::A, Look::Whole(true)),
        (alt, Key::F, Look::Selection),
        (alt | Modifiers::SHIFT, Key::E, Look::Settle),
    ];
    // There is one view of each track, so this leaves nothing out yet.
    if commands {
        keys.push((alt, Key::E, Look::Toggle));
    }
    let start = start::START;
    let notes = all | Modifiers::SHIFT;
    keys.extend([
        (notes, closer, Look::Notes(1)),
        (notes, wider, Look::Notes(-1)),
        (notes | start, wider, Look::Notes(0)),
    ]);
    keys.extend([
        (all | start, closer, Look::Selection),
        (all | start, wider, Look::Whole(false)),
        (all | alt | start, wider, Look::Plain),
        (alt | start, Key::A, Look::Whole(false)),
        (alt | start, Key::F, Look::Selection),
        (alt | start, Key::E, Look::Toggle),
    ]);
    keys
}
impl Studio {
    /// Frames to a point.
    pub(super) fn density(&self) -> f64 {
        self.end.max(1) as f64 / f64::from(self.zoom) / f64::from(self.zooming.width)
    }
    /// What the window shows now.
    pub(super) fn sight(&self) -> View {
        // An empty session shows no part of itself.
        let visible = self.end as f64 / f64::from(self.zoom);
        View {
            first: self.scroll * (self.end as f64 - visible).max(0.),
            visible,
            tall: self.zooming.tall,
            notes: self.zooming.notes,
        }
    }
    /// A single frame can fill the window, however long the session is.
    fn closest(&self) -> f32 {
        CLOSEST.max(self.end as f32)
    }
    /// Show this much from here on, as far as the session allows.
    pub(super) fn show_from(&mut self, first: f64, visible: f64) {
        let end = self.end.max(1) as f64;
        self.zoom = ((end / visible) as f32).clamp(1., self.closest());
        let hidden = self.end as f64 - end / f64::from(self.zoom);
        self.scroll = match hidden > 0. {
            true => (first / hidden).clamp(0., 1.),
            false => 0.,
        };
    }
    /// Keep this earlier view to go back to, unless nothing has changed since.
    pub(super) fn keep_view(&mut self, was: View) {
        if !was.alike(&self.sight()) {
            self.zooming.previous_scales = None;
            self.zooming.before = Some(was);
        }
    }
    /// The direction is chosen once, when the pointer passes the drag threshold.
    pub(super) fn drag_zoom(
        &mut self,
        ctx: &egui::Context,
        begin: Option<(usize, egui::Pos2, u64)>,
    ) {
        if begin.is_none() && self.zooming.stretch.is_none() {
            return;
        }
        let (at, down) = ctx.input(|i| {
            (
                released(i).map(|r| r.0).or(i.pointer.latest_pos()),
                i.pointer.primary_down(),
            )
        });
        if let Some((i, origin, frame)) = begin
            && let Some(doc) = &self.doc
        {
            let tracks = doc.edit_tracks(&[i].into()).into_iter().collect();
            self.zooming.stretch = Some(Stretch {
                from: self.sight(),
                origin,
                frame,
                tracks,
                vertical: None,
                original: self.zooming.scales.clone(),
            });
        }
        let Some(mut drag) = self.zooming.stretch.take() else {
            return;
        };
        if tools::escaped(ctx)
            || self.tool != tools::Tool::Zoom
            || at.is_none()
            || !ctx.input(|i| i.focused)
        {
            self.zooming.scales = drag.original;
            if drag.vertical == Some(false) {
                self.show_view(drag.from);
            }
            return;
        }
        let way = at.unwrap() - drag.origin;
        if drag.vertical.is_none() && way.length_sq() < 9. {
            if down {
                self.zooming.stretch = Some(drag);
            }
            return;
        }
        let vertical = *drag.vertical.get_or_insert(way.y.abs() > way.x.abs());
        if vertical {
            let factor = 2_f32.powf(-way.y / 30.);
            for &i in &drag.tracks {
                let old = drag.original.get(&i).copied().unwrap_or(1.);
                let value = if factor == 1. {
                    old
                } else {
                    (self.zooming.tall * old * factor).clamp(*TALL.start(), *TALL.end())
                        / self.zooming.tall
                };
                if value == 1. {
                    self.zooming.scales.remove(&i);
                } else {
                    self.zooming.scales.insert(i, value);
                }
            }
        } else if drag.from.visible > 0. {
            self.show_from(drag.from.first, drag.from.visible);
            if way.x != 0. {
                self.magnify(drag.frame, 2_f32.powf(way.x / 30.));
                self.scrolling.hold();
            }
        }
        ctx.request_repaint();
        if down {
            self.zooming.stretch = Some(drag);
        } else if vertical {
            if self.zooming.scales != drag.original {
                self.zooming.before = Some(self.sight());
                self.zooming.previous_scales = Some(drag.original);
            }
        } else {
            self.keep_view(drag.from);
        }
    }
    pub(super) fn look(&mut self, how: Look) {
        let was = self.sight();
        let prior = match how {
            Look::Whole(true) | Look::Plain if !self.zooming.scales.is_empty() => {
                Some(std::mem::take(&mut self.zooming.scales))
            }
            Look::Back => self
                .zooming
                .previous_scales
                .take()
                .map(|old| std::mem::replace(&mut self.zooming.scales, old)),
            _ => None,
        };
        match how {
            Look::Closer(factor) => self.magnify(self.insertion(), factor),
            Look::Taller(factor) => self.heighten(factor),
            Look::Whole(plain) => {
                (self.zoom, self.scroll) = (1., 0.);
                if plain {
                    self.zooming.tall = 1.;
                }
            }
            Look::Plain => self.zooming.tall = 1.,
            Look::Notes(0) => {
                self.zooming.notes = Notes {
                    tight: true,
                    steps: 0,
                }
            }
            Look::Notes(step) => {
                let n = &mut self.zooming.notes;
                n.steps = (n.steps + step).clamp(-14, 14);
            }

            Look::Selection => {
                let range = self.time_range();
                let range = range.or_else(|| Some(self.area().ok()?.span().range()));
                let Some(range) = range.filter(|r| !r.is_empty()) else {
                    self.status = "Select a range or a clip to zoom to".into();
                    return;
                };
                self.show_from(range.start as f64, (range.end - range.start) as f64);
                // Playback does not scroll away from what was asked for.
                self.scrolling.hold();
            }
            Look::Overview => self.set_density(OVERVIEW),
            Look::Preset(n) => self.set_density(self.zooming.presets[n]),
            Look::Toggle => self.toggle_zoom(),
            Look::Settle => self.settle_zoom(),
            Look::Back => {
                let Some(before) = self.zooming.before else {
                    return;
                };
                self.zooming.tall = before.tall;
                self.zooming.notes = before.notes;
                // Playback goes on scrolling if only the height has changed.
                if before.visible > 0. && !before.beside(&was) {
                    self.show_from(before.first, before.visible);
                    self.scrolling.hold();
                }
            }
        }
        if let Some(prior) = prior {
            self.zooming.before = Some(was);
            self.zooming.previous_scales = Some(prior);
        } else {
            self.keep_view(was);
        }
    }
    /// A view from before, as far as the session still has it.
    pub(super) fn show_view(&mut self, view: View) {
        self.zooming.tall = view.tall;
        self.zooming.notes = view.notes;
        if view.visible > 0. && !view.beside(&self.sight()) {
            self.show_from(view.first, view.visible);
            self.scrolling.hold();
        }
    }
    fn set_density(&mut self, frames: f64) {
        let visible = frames * f64::from(self.zooming.width);
        self.show_from(self.insertion() as f64 - visible / 2., visible);
    }
    /// The view of a memory location.
    pub(super) fn zoom_to(&mut self, frames: f64, tall: f32) {
        let was = self.sight();
        self.set_density(frames);
        self.zooming.tall = tall.clamp(*TALL.start(), *TALL.end());
        self.keep_view(was);
    }
    fn heighten(&mut self, factor: f32) {
        self.zooming.tall = (self.zooming.tall * factor).clamp(*TALL.start(), *TALL.end());
    }
    /// Zooms and keeps this moment in the middle of the window.
    pub(super) fn magnify(&mut self, center: u64, factor: f32) {
        let zoom = (self.zoom * factor).clamp(1., self.closest());
        let visible = self.end.max(1) as f64 / f64::from(zoom);
        self.show_from(center as f64 - visible / 2., visible);
    }
    /// The keys that change the view, whatever has the Keyboard Focus.
    pub(super) fn zoom_keys(&mut self, ctx: &egui::Context) -> bool {
        if self.doc.is_none() {
            return false;
        }
        let keys = look_keys(self.board.focus == focus::Focus::Commands);
        let find = |e: &egui::Event| {
            let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = e
            else {
                return None;
            };
            let hit = keys
                .iter()
                .find(|k| k.1 == *key && start::exact(*modifiers, k.0));
            hit.map(|k| (k.2, *repeat))
        };
        let struck = ctx.input_mut(|i| {
            let all = i.events.iter().filter_map(find).collect::<Vec<_>>();
            i.events.retain(|e| find(e).is_none());
            all
        });
        for &(how, repeat) in &struck {
            // Only steps go on while a key is held.
            if !repeat || matches!(how, Look::Closer(_) | Look::Taller(_)) {
                self.look(how);
            }
        }
        !struck.is_empty()
    }
    /// The zoom buttons, with the presets below them.
    pub(super) fn zooms(&mut self, ui: &mut egui::Ui, o: egui::Pos2) {
        for (left, art, name, help, factor) in [
            (6., "zoom-out-h", "Zoom out", "Zoom out · Ctrl+[", 0.5),
            (78., "zoom-in-h", "Zoom in", "Zoom in · Ctrl+]", 2.),
        ] {
            let place = toolbar::at(o, 13., left, 33., 22.);
            self.zoom_button(ui, place, name, help, Look::Closer(factor));
            icons::mark(ui, place, art, LABEL);
        }
        // Higher in the upper half, lower in the other.
        let whole = toolbar::at(o, 13., 30., 33., 22.);
        let (up, down) = whole.split_top_bottom_at_fraction(0.5);
        key(ui, whole, Face::new("Waveform height", "Waveform height"));
        for (place, name, help, factor) in [
            (
                up,
                "Waveforms higher",
                "Higher waveforms · Ctrl+Alt+]",
                STEP,
            ),
            (
                down,
                "Waveforms lower",
                "Lower waveforms · Ctrl+Alt+[",
                1. / STEP,
            ),
        ] {
            let press = ui.interact(place, ui.id().with(name), egui::Sense::click());
            press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
            let press = press.on_hover_text(help);
            self.zoom_pressed(&press, Look::Taller(factor));
        }
        icons::mark(ui, whole, "zoom-audio", LABEL);
        let place = toolbar::at(o, 13., 54., 33., 22.);
        key(ui, place, Face::new("MIDI zoom", "MIDI zoom"));
        let (up, down) = place.split_top_bottom_at_fraction(0.5);
        for (area, step, help) in [
            (up, 1, "Higher MIDI notes · Ctrl+Shift+]"),
            (down, -1, "Lower MIDI notes · Ctrl+Shift+["),
        ] {
            let response = ui
                .interact(area, ui.id().with(help), egui::Sense::click())
                .on_hover_text(help);
            if response.clicked() {
                self.look(Look::Notes(step));
            }
        }
        icons::mark(ui, place, "zoom-midi", LABEL);
        for n in 0..5 {
            let place = toolbar::at(o, 50., 6. + n as f32 * 19., 20., 18.);
            self.preset_button(ui, place, n);
        }
    }
    fn zoom_button(&mut self, ui: &mut egui::Ui, place: Rect, name: &str, help: &str, how: Look) {
        let press = key(ui, place, Face::new(name, help));
        self.zoom_pressed(&press, how);
    }
    fn zoom_pressed(&mut self, press: &egui::Response, how: Look) {
        // One area for both: a second one on top would take the clicks away.
        let press = press.interact(egui::Sense::drag());
        if press.clicked() {
            let back = clicked_with(&press.ctx).alt;
            self.look(if back { Look::Back } else { how });
        }
        // Dragged, a button goes on without steps.
        let ends = press.drag_stopped();
        let (origin, now) = press.ctx.input(|i| {
            let up = released(i).filter(|_| ends).map(|r| r.0);
            (i.pointer.press_origin(), up.or(i.pointer.latest_pos()))
        });
        if press.drag_started() {
            self.zooming.dragged = origin.map(|at| (self.sight(), at));
        }
        // The toolkit ends a drag on Escape as if the button had been let go.
        if ends && tools::escaped(&press.ctx) {
            if let Some((was, _)) = self.zooming.dragged.take() {
                self.zooming.tall = was.tall;
                let time = !matches!(how, Look::Taller(_));
                if time && was.visible > 0. && !was.beside(&self.sight()) {
                    self.show_from(was.first, was.visible);
                    self.scrolling.moved();
                }
            }
            return;
        }
        // The last movement can come in the frame that ends the drag.
        if (press.dragged() || ends)
            && let (Some((from, origin)), Some(now)) = (self.zooming.dragged, now)
        {
            // Always from where it began, so the way back leads there again.
            let way = now - origin;
            match how {
                Look::Taller(_) => {
                    self.zooming.tall = from.tall;
                    self.heighten(2_f32.powf(-way.y / 30.));
                }
                _ if from.visible > 0. => {
                    self.show_from(from.first, from.visible);
                    let factor = 2_f32.powf((way.x - way.y) / 30.);
                    if factor != 1. {
                        self.magnify(self.insertion(), factor);
                    }
                }
                _ => {}
            }
        }
        if ends && let Some((was, _)) = self.zooming.dragged.take() {
            self.keep_view(was);
        }
    }
    fn preset_button(&mut self, ui: &mut egui::Ui, place: Rect, n: usize) {
        let (now, own) = (self.density(), self.zooming.presets[n]);
        let on = self.doc.is_some() && self.end > 0 && (now / own - 1.).abs() < 0.001;
        let word = (n + 1).to_string();
        let name = format!("Zoom preset {word}");
        let help = format!("Zoom preset {word} · Ctrl-click to save, hold for more");
        let press = window::plate(ui, place, Face::new(&name, &help).lit(on, BLUE), &word);
        let mut save = false;
        if press.clicked() {
            save = clicked_with(ui.ctx()).command;
            if !save {
                self.look(Look::Preset(n));
            }
        }
        // Held long enough, a press opens the menu once. Escape may close it
        // while the button is still down.
        let opened = press.id.with("held open");
        let mut open = press.secondary_clicked();
        let held = tools::held_on(&press);
        let was = ui.data(|d| d.get_temp(opened).unwrap_or(false));
        // The first release ends the hold. A later one is of another press.
        let let_go = ui.input(|i| releases(i).next()).filter(|_| was);
        let mut from_hold = was && let_go.is_none();
        if let Some(since) = held.filter(|_| !from_hold) {
            // With Ctrl the press may be for moving the group.
            let free = !self.toolbars.grip.keeps() && !ui.input(|i| i.modifiers.command);
            if since >= HOLD && free && press.contains_pointer() {
                (open, from_hold) = (true, true);
            }
            let rest = (HOLD - since).max(0.02);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(rest));
        }
        ui.data_mut(|d| match held {
            Some(_) => d.insert_temp(opened, from_hold),
            None => d.remove::<bool>(opened),
        });
        // Letting go over an entry chooses it, as a click there does.
        egui::Popup::menu(&press)
            .open_memory(open.then_some(egui::SetOpenCommand::Bool(true)))
            .show(|ui| {
                let mut entry = |text| {
                    let entry = ui.button(text);
                    let over = let_go.is_some_and(|r| entry.interact_rect.contains(r.0));
                    if over {
                        ui.close();
                    }
                    entry.clicked() || over
                };
                if entry("Recall Zoom Preset") {
                    self.look(Look::Preset(n));
                }
                save |= entry("Save Zoom Preset");
            });
        // An empty session has no scale to keep.
        if save && self.doc.is_some() && self.end > 0 {
            self.zooming.presets[n] = self.density();
            self.status = format!("Zoom preset {word} saved");
        }
    }
    /// What a press on the Zoomer's button does, apart from choosing it.
    pub(super) fn zoomer_pressed(&mut self, press: &egui::Response) {
        let held = clicked_with(&press.ctx);
        if press.double_clicked() {
            self.look(Look::Whole(true));
        } else if press.clicked() && held.alt {
            self.look(Look::Selection);
        } else if press.clicked() && held.command {
            self.look(Look::Overview);
        }
    }
}

#[cfg(test)]
#[path = "zooming_tests.rs"]
mod tests;
