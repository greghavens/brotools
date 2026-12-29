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

pub(super) struct Zooming {
    /// Frames to a point.
    pub presets: [f64; 5],
    /// How much the waveforms are drawn out.
    pub tall: f32,
    /// The zoom, scroll and waveform height ahead of the last change.
    before: Option<(f32, f64, f32)>,
    /// Points that the tracks had when they were last drawn.
    pub width: f32,
}
impl Default for Zooming {
    fn default() -> Self {
        Self {
            presets: [4096., 1024., 256., 64., 16.],
            tall: 1.,
            before: None,
            width: 1000.,
        }
    }
}
impl Zooming {
    /// Another session has no earlier view.
    pub fn reset(&mut self) {
        (self.tall, self.before) = (1., None);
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
    Selection,
    Overview,
    /// As it was before the last change.
    Back,
    Preset(usize),
}

impl Studio {
    /// Frames to a point.
    fn density(&self) -> f64 {
        self.end.max(1) as f64 / f64::from(self.zoom) / f64::from(self.zooming.width)
    }
    pub(super) fn remember_view(&mut self) {
        self.zooming.before = Some((self.zoom, self.scroll, self.zooming.tall));
    }
    pub(super) fn look(&mut self, how: Look) {
        let was = (self.zoom, self.scroll, self.zooming.tall);
        match how {
            Look::Closer(factor) => self.magnify(self.cursor, factor),
            Look::Taller(factor) => self.heighten(factor),
            Look::Whole(plain) => {
                (self.zoom, self.scroll) = (1., 0.);
                if plain {
                    self.zooming.tall = 1.;
                }
            }
            Look::Plain => self.zooming.tall = 1.,
            Look::Selection => {
                let range = self.span.as_ref().map(tools::Span::range);
                let range = range.or_else(|| Some(self.area().ok()?.span().range()));
                let Some(range) = range.filter(|r| !r.is_empty()) else {
                    self.status = "Select a range or a clip to zoom to".into();
                    return;
                };
                let long = (range.end - range.start) as f64;
                self.zoom = (self.end.max(1) as f64 / long) as f32;
                self.magnify(range.start + (range.end - range.start) / 2, 1.);
            }
            Look::Overview => self.set_density(OVERVIEW),
            Look::Preset(n) => self.set_density(self.zooming.presets[n]),
            Look::Back => {
                let Some(before) = self.zooming.before else {
                    return;
                };
                (self.zoom, self.scroll, self.zooming.tall) = before;
            }
        }
        if was != (self.zoom, self.scroll, self.zooming.tall) {
            self.zooming.before = Some(was);
        }
    }
    fn set_density(&mut self, frames: f64) {
        let visible = frames * f64::from(self.zooming.width);
        self.zoom = (self.end.max(1) as f64 / visible) as f32;
        self.magnify(self.cursor, 1.);
    }
    fn heighten(&mut self, factor: f32) {
        self.zooming.tall = (self.zooming.tall * factor).clamp(*TALL.start(), *TALL.end());
    }
    /// Zooms and keeps this moment in the middle of the window.
    pub(super) fn magnify(&mut self, center: u64, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(1., CLOSEST);
        let visible = self.end.max(1) as f64 / f64::from(self.zoom);
        let hidden = self.end as f64 - visible;
        let first = center as f64 - visible / 2.;
        self.scroll = match hidden > 0. {
            true => (first / hidden).clamp(0., 1.),
            false => 0.,
        };
    }
    /// The keys that change the view, whatever has the Keyboard Focus.
    pub(super) fn zoom_keys(&mut self, ctx: &egui::Context) -> bool {
        if self.doc.is_none() {
            return false;
        }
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
        ];
        // Only a Mac reports the key that these need.
        if let Some(start) = edit_menus::START {
            keys.extend([
                (all | start, closer, Look::Selection),
                (all | start, wider, Look::Whole(false)),
                (all | alt | start, wider, Look::Plain),
                (alt | start, Key::A, Look::Whole(false)),
                (alt | start, Key::F, Look::Selection),
            ]);
        }
        let find = |e: &egui::Event| {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = e
            else {
                return None;
            };
            let hit = keys
                .iter()
                .find(|k| k.1 == *key && modifiers.matches_exact(k.0));
            hit.map(|k| k.2)
        };
        let struck = ctx.input_mut(|i| {
            let all = i.events.iter().filter_map(find).collect::<Vec<_>>();
            i.events.retain(|e| find(e).is_none());
            all
        });
        for &how in &struck {
            self.look(how);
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
            self.zoom_pressed(ui, place, &press, Look::Taller(factor));
        }
        icons::mark(ui, whole, "zoom-audio", LABEL);
        let place = toolbar::at(o, 13., 54., 33., 22.);
        key(
            ui,
            place,
            Face::new("Notes higher", "MIDI zoom").enabled(false),
        );
        icons::mark(ui, place, "zoom-midi", LABEL.gamma_multiply(0.4));
        for n in 0..5 {
            let place = toolbar::at(o, 50., 6. + n as f32 * 19., 20., 18.);
            self.preset_button(ui, place, n);
        }
    }
    fn zoom_button(&mut self, ui: &mut egui::Ui, place: Rect, name: &str, help: &str, how: Look) {
        let press = key(ui, place, Face::new(name, help));
        self.zoom_pressed(ui, place, &press, how);
    }
    fn zoom_pressed(&mut self, ui: &egui::Ui, place: Rect, press: &egui::Response, how: Look) {
        if press.clicked() {
            let back = ui.input(|i| i.modifiers.alt);
            self.look(if back { Look::Back } else { how });
        }
        // Dragged, a button goes on without steps.
        let pull = ui.interact(place, press.id.with("pull"), egui::Sense::drag());
        if pull.drag_started() {
            self.remember_view();
        }
        let by = pull.drag_delta();
        if pull.dragged() && by != egui::Vec2::ZERO {
            match how {
                Look::Taller(_) => self.heighten(2_f32.powf(-by.y / 30.)),
                _ => self.magnify(self.cursor, 2_f32.powf((by.x - by.y) / 30.)),
            }
        }
    }
    fn preset_button(&mut self, ui: &mut egui::Ui, place: Rect, n: usize) {
        let (now, own) = (self.density(), self.zooming.presets[n]);
        let on = self.doc.is_some() && (now / own - 1.).abs() < 0.001;
        let word = (n + 1).to_string();
        let name = format!("Zoom preset {word}");
        let help = format!("Zoom preset {word} · Ctrl-click to save, hold for more");
        let press = window::plate(ui, place, Face::new(&name, &help).lit(on, BLUE), &word);
        let mut save = false;
        if press.clicked() {
            save = ui.input(|i| i.modifiers.command);
            if !save {
                self.look(Look::Preset(n));
            }
        }
        let mut held = press.secondary_clicked();
        if press.is_pointer_button_down_on() {
            let since = ui.input(|i| i.pointer.press_start_time().map(|t| i.time - t));
            held |= since.is_some_and(|t| t >= HOLD);
            let rest = (HOLD - since.unwrap_or(0.)).max(0.02);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(rest));
        }
        egui::Popup::menu(&press)
            .open_memory(held.then_some(egui::SetOpenCommand::Bool(true)))
            .show(|ui| {
                if ui.button("Recall Zoom Preset").clicked() {
                    self.look(Look::Preset(n));
                }
                save |= ui.button("Save Zoom Preset").clicked();
            });
        if save && self.doc.is_some() {
            self.zooming.presets[n] = self.density();
            self.status = format!("Zoom preset {word} saved");
        }
    }
    /// What a press on the Zoomer's button does, apart from choosing it.
    pub(super) fn zoomer_pressed(&mut self, press: &egui::Response) {
        let held = press.ctx.input(|i| i.modifiers);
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
