//! The Delay Compensation view of the Mix window: what the inserts of a track take,
//! what it is moved by hand, and what it waits for the others.
use super::*;
use brotools_engine::{DelayProps, Timing, Track, Waits, delay_limit};
use skin::*;
use tracks::Ask;

pub(super) const HIGH: f32 = 63.;
const GRAY: C = C::from_rgb(120, 120, 120);

/// The delays of the session, worked out again after each change.
#[derive(Default)]
pub(super) struct Delays {
    seen: Option<(u64, brotools_engine::SourceStamp, bool)>,
    pub now: Timing,
    pub(super) over: bool,
    pub(super) unavailable: bool,
    pub draft: Option<Draft>,
}
/// An offset that a hand is on. It goes to its own track once the hand is gone,
/// whether that shows or not.
#[derive(Clone, Copy)]
pub(super) struct Draft {
    /// The mark of the track, which no other session has.
    pub track: Option<u64>,
    pub value: f64,
    /// It counts milliseconds.
    pub ms: bool,
    pub field: egui::Id,
}
/// What one strip needs to show its own.
#[derive(Clone, Copy)]
pub(super) struct View {
    pub waits: Waits,
    pub draft: Option<f64>,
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
    /// One step for all that a hand did to an offset.
    pub(super) fn settle_offset(&mut self, ctx: &egui::Context) {
        let Some(draft) = self.delays.draft else {
            return;
        };
        if ctx.input(|i| i.pointer.any_down()) || ctx.memory(|m| m.has_focus(draft.field)) {
            return;
        }
        self.delays.draft = None;
        let Some(doc) = self.doc.as_ref().filter(|_| draft.track.is_some()) else {
            return;
        };
        let mut tracks = doc.tracks.iter();
        let Some(i) = tracks.position(|t| t.props.mark.id() == draft.track) else {
            return;
        };
        let to = DelayProps {
            offset: match draft.ms {
                true => draft.value * f64::from(doc.sample_rate) / 1000.,
                false => draft.value,
            }
            .round() as i64,
            ..doc.tracks[i].props.delay
        };
        if to != doc.tracks[i].props.delay {
            self.action(edits::Command::Delay(i, to).into());
        }
    }
    pub(super) fn time_delays(&mut self) {
        let key = (self.edits, self.pool.sources(), self.pool.raw_keys);
        if self.delays.seen == Some(key) {
            return;
        }
        let made = self.doc.as_ref().map(|d| d.timing(&self.pool));
        // What cannot play says so elsewhere.
        self.delays.unavailable = made.as_ref().is_some_and(Result::is_err);
        self.delays.now = made.and_then(|t| t.ok()).unwrap_or_default();
        self.delays.over = self.doc.as_ref().is_some_and(|doc| {
            self.delays
                .now
                .tracks
                .iter()
                .zip(&doc.tracks)
                .any(|(waits, t)| {
                    waits.own > delay_limit(doc.sample_rate) && !t.props.delay.unreported
                })
        });
        self.delays.seen = Some(key);
    }
}
impl Delays {
    pub fn indicator(&self, on: bool) -> (C, &'static str) {
        if !on {
            (GRAY, "Delay Compensation off")
        } else if self.unavailable {
            (ORANGE, "Delay Compensation on · timing unavailable")
        } else if self.over {
            (RED, "Delay Compensation on · track delay exceeds limit")
        } else {
            (NUMBER, "Delay Compensation on")
        }
    }
    fn draft_of(&self, track: Option<&Track>, ms: bool) -> Option<f64> {
        let mark = track?.props.mark.id();
        let own = self.draft.filter(|d| mark.is_some() && d.track == mark);
        own.filter(|d| d.ms == ms).map(|d| d.value)
    }
    pub fn view(&self, doc: &Session, i: usize, ms: bool) -> View {
        let all = &self.now.tracks;
        let waits = all.get(i).copied().unwrap_or_default();
        View {
            waits,
            draft: self.draft_of(doc.tracks.get(i), ms),
            longest: waits.own > 0 && all.iter().all(|w| w.own <= waits.own),
            on: doc.is_compensated(),
            rate: doc.sample_rate,
            ms,
        }
    }
}
/// Draws it and returns what the hand asks for.
pub(super) fn show(
    ui: &mut egui::Ui,
    area: Rect,
    view: &View,
    own: DelayProps,
    monitor: Option<arm::Lamp>,
) -> Option<Ask> {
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
    // Control and Start, which are Command and Control on a Mac.
    let bypasses = |press: &egui::Response| {
        let held = window::click_keys(press);
        press.clicked() && held.mac_cmd && held.ctrl
    };
    let ink = match view.longest {
        true => ORANGE,
        false => NUMBER,
    };
    let press = number(ui, 0, "dly", color(own.unreported, ink), view.waits.own);
    to.unreported ^= bypasses(&press);
    press.context_menu(|ui| {
        ui.checkbox(&mut to.unreported, "Disable Plug-in Delay");
    });
    press.on_hover_text("Delay of the inserts · right-click to stop making up for it");

    let place = row(1);
    ui.painter().rect_filled(place, 2., WELL);
    let at = place.left_center() + vec2(3., 0.);
    text(ui, at, Align2::LEFT_CENTER, 8., GRAY, "+/–");
    let mut value = view.draft.unwrap_or(view.count(own.offset as f64));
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
    // Only what a hand changed is a draft.
    let drawn = edit.changed().then_some(Ask::Offset(value, edit.id));
    to.offset_off ^= bypasses(&edit);
    edit.context_menu(|ui| {
        ui.checkbox(&mut to.offset_off, "Bypass User Offset");
    });
    edit.on_hover_text("User offset · later, or earlier below zero");

    let bypass = monitor
        .is_some_and(|l| (l.input || l.on || l.now || l.punch) && (!l.aligned || l.hw_bypassed));
    let frames = if bypass { 0 } else { view.waits.held };
    let ink = if monitor.is_some_and(|l| l.aligned && !l.hw_bypassed) {
        toolbar::BLUE
    } else {
        NUMBER
    };
    let press = number(ui, 2, "cmp", color(bypass, ink), frames);
    if let Some(lamp) = monitor.filter(|l| view.on && !l.hw_bypassed) {
        let keys = window::click_keys(&press);
        let mut toggle = press.clicked() && keys.command && start::is_held(keys);
        press.context_menu(|ui| {
            let mut force = lamp.aligned;
            if ui
                .checkbox(&mut force, "Force Delay Compensation")
                .changed()
            {
                toggle = true;
                ui.close();
            }
        });
        if toggle {
            let reach = if keys.alt {
                arm::Reach::Every
            } else if keys.shift {
                arm::Reach::Picked
            } else {
                arm::Reach::One
            };
            return Some(Ask::Arm(arm::Press::Timing(reach)));
        }
    }
    press.on_hover_text("Delay that keeps the track in time with the others");
    (to != own).then_some(Ask::Delay(to)).or(drawn)
}
