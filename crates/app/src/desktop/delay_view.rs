//! The Delay Compensation view of the Mix window: what the inserts of a track take,
//! what it is moved by hand, and what it waits for the others.
use super::*;
use brotools_engine::{DelayProps, Timing, Waits, delay_limit};
use skin::*;
use tracks::Ask;

pub(super) const HIGH: f32 = 63.;
const GRAY: C = C::from_rgb(120, 120, 120);

/// The delays of the session, worked out again after each change.
#[derive(Default)]
pub(super) struct Delays {
    seen: Option<(u64, u64)>,
    pub now: Timing,
}
/// What one strip needs to show its own.
#[derive(Clone, Copy)]
pub(super) struct View {
    pub waits: Waits,
    /// No track has a longer delay.
    pub longest: bool,
    pub on: bool,
    pub rate: u32,
    /// Show milliseconds.
    pub ms: bool,
}
impl View {
    fn count(&self, frames: f64) -> f64 {
        match self.ms {
            true => frames * 1000. / f64::from(self.rate),
            false => frames,
        }
    }
    pub fn written(&self, frames: f64) -> String {
        match self.ms {
            true => format!("{:.2}", self.count(frames)),
            false => format!("{frames:.0}"),
        }
    }
}
impl Studio {
    pub(super) fn time_delays(&mut self) {
        let key = (self.edits, self.pool.stamp());
        if self.delays.seen == Some(key) {
            return;
        }
        let made = self.doc.as_ref().map(|d| d.timing(&self.pool));
        // What cannot play says so elsewhere.
        self.delays.now = made.and_then(|t| t.ok()).unwrap_or_default();
        self.delays.seen = Some(key);
    }
}
impl Delays {
    pub fn view(&self, doc: &Session, i: usize, ms: bool) -> View {
        let all = &self.now.tracks;
        let waits = all.get(i).copied().unwrap_or_default();
        View {
            waits,
            longest: waits.own > 0 && all.iter().all(|w| w.own <= waits.own),
            on: doc.is_compensated(),
            rate: doc.sample_rate,
            ms,
        }
    }
}
/// Draws it and returns what the hand asks for.
pub(super) fn show(ui: &mut egui::Ui, area: Rect, view: &View, own: DelayProps) -> Option<Ask> {
    let row = |n: usize| {
        let top = area.min + vec2(0., 15. * n as f32);
        Rect::from_min_size(top, vec2(area.width(), 14.))
    };
    let mut to = own;
    let over = view.waits.own > delay_limit(view.rate) && !own.unreported;
    let color = |gray: bool, other: C| match (gray || !view.on, over) {
        (true, _) => GRAY,
        (_, true) => RED,
        _ => other,
    };
    let number = |ui: &mut egui::Ui, n: usize, name: &str, ink: C, frames: usize| {
        let place = row(n);
        ui.painter().rect_filled(place, 2., WELL);
        let at = place.left_center() + vec2(3., 0.);
        text(ui, at, Align2::LEFT_CENTER, 8., GRAY, name);
        let at = place.right_center() - vec2(3., 0.);
        let shown = view.written(frames as f64);
        text(ui, at, Align2::RIGHT_CENTER, 10., ink, &shown);
        ui.interact(place, ui.id().with(name), egui::Sense::click())
    };
    // Command, Control and a click on a Mac. Elsewhere the Start key cannot be read.
    let bypasses = |ui: &egui::Ui, press: &egui::Response| {
        press.clicked() && ui.input(|i| i.modifiers.mac_cmd && i.modifiers.ctrl)
    };
    let ink = match view.longest {
        true => ORANGE,
        false => NUMBER,
    };
    let press = number(ui, 0, "dly", color(own.unreported, ink), view.waits.own);
    to.unreported ^= bypasses(ui, &press);
    press.context_menu(|ui| {
        ui.checkbox(&mut to.unreported, "Disable Plug-in Delay");
    });
    press.on_hover_text("Delay of the inserts · right-click to stop making up for it");

    let place = row(1);
    ui.painter().rect_filled(place, 2., WELL);
    let at = place.left_center() + vec2(3., 0.);
    text(ui, at, Align2::LEFT_CENTER, 8., GRAY, "+/–");
    let id = ui.id().with("user offset");
    let held = ui.data(|d| d.get_temp::<f64>(id));
    let mut value = held.unwrap_or(view.count(own.offset as f64));
    let most = view.count(delay_limit(view.rate) as f64);
    let fine = ui.input(|i| i.modifiers.command);
    let speed = view.count(if fine { 0.1 } else { 1. });
    let places = if view.ms { 2 } else { 0 };
    let ink = match own.offset_off || !view.on {
        true => GRAY,
        false => NUMBER,
    };
    let field = Rect::from_min_max(place.min + vec2(18., 0.), place.max);
    let edit = ui.scope(|ui| {
        tracks::numbers(ui);
        ui.visuals_mut().override_text_color = Some(ink);
        let drag = egui::DragValue::new(&mut value)
            .speed(speed)
            .range(-most..=most)
            .custom_formatter(move |v, _| match v > 0. {
                true => format!("+{v:.places$}"),
                false => format!("{v:.places$}"),
            })
            .custom_parser(|t| t.trim().trim_start_matches('+').parse().ok());
        ui.put(field, drag)
    });
    let edit = edit.inner;
    let busy = edit.dragged() || edit.has_focus();
    if busy {
        ui.data_mut(|d| d.insert_temp(id, value));
    } else if held.is_some() || edit.changed() {
        // One step for all of it.
        ui.data_mut(|d| d.remove::<f64>(id));
        if value != view.count(own.offset as f64) {
            let frames = match view.ms {
                true => value * f64::from(view.rate) / 1000.,
                false => value,
            };
            to.offset = frames.round() as i64;
        }
    }
    to.offset_off ^= bypasses(ui, &edit);
    edit.context_menu(|ui| {
        ui.checkbox(&mut to.offset_off, "Bypass User Offset");
    });
    edit.on_hover_text("User offset · later, or earlier below zero");

    let press = number(ui, 2, "cmp", color(false, NUMBER), view.waits.held);
    press.on_hover_text("Delay that keeps the track in time with the others");
    (to != own).then_some(Ask::Delay(to))
}
