//! The count-off: bars that pass before playback or a recording begins.
use super::*;
use rulers::Bars;

pub(super) const TOLD: &str = "Count Off";
/// The most bars there can be.
const MOST: u32 = 99;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Count {
    pub on: bool,
    pub bars: u32,
    /// Playback alone begins at once.
    pub recording: bool,
}
impl Default for Count {
    fn default() -> Self {
        Self {
            on: false,
            bars: 2,
            recording: false,
        }
    }
}
impl Count {
    /// Beats to wait before what begins at `at`, and their frames, by the
    /// meter and the tempo that hold there.
    pub fn beats(&self, at: u64, records: bool, bars: &Bars) -> (u64, u64) {
        match self.on && (records || !self.recording) {
            true => bars.lasting(at, self.bars),
            false => (0, 0),
        }
    }
    /// The settings in their dialog.
    pub fn form(&mut self, ui: &mut egui::Ui) {
        ui.set_width(270.);
        ui.heading("Click/Countoff Options");
        ui.label("Countoff");
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.recording, "Only During Record");
            let bars = egui::DragValue::new(&mut self.bars).range(1..=MOST);
            ui.add(bars);
            ui.label("Bars");
        });
    }
}

impl Studio {
    /// Frames to wait before the session plays from `at`.
    pub(super) fn count_off(&mut self, doc: &Session, at: u64, records: bool) -> u64 {
        self.counted = self.count.beats(at, records, &Bars::new(doc, &self.score));
        self.counted.1
    }
    pub(super) fn open_count(&mut self) {
        // It would be in the way of a take, which has begun with these already.
        if !self.taken() {
            self.dialog = Some(dialogs::Dialog::Count(self.count.clone()));
        }
    }
    /// Tells once the bars of a count-off have passed.
    pub(super) fn follow_count(&mut self) {
        let left = |p: &Playback| p.ctrl.waits.load(Relaxed);
        if self.tape.live.is_none()
            && self.transport_status == TOLD
            && self.playback.as_ref().is_some_and(|p| left(p) == 0)
        {
            self.transport_status = "Playing".into();
        }
    }
    /// The bars of the count-off in the transport, or the beats that are left.
    pub(super) fn count_field(&mut self, ui: &mut egui::Ui, place: Rect, bars: &Shown) {
        let on = self.count.on;
        let press = ui.interact(place, ui.id().with(TOLD), egui::Sense::click());
        press.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, TOLD));
        if on {
            let name = Rect::from_min_max(place.min, pos2(place.left() + 60., place.bottom()));
            ui.painter().rect_filled(name, 2., arm::GREEN);
        }
        let ink = if on { C::BLACK } else { skin::NUMBER_DIM };
        let write = |x: f32, size: f32, ink: C, text: &str| {
            let spot = pos2(x, place.center().y);
            let font = FontId::proportional(size);
            ui.painter()
                .text(spot, Align2::RIGHT_CENTER, text, font, ink);
        };
        write(place.left() + 57., 9., ink, TOLD);
        let ink = if on || bars.counting {
            skin::NUMBER
        } else {
            skin::NUMBER_DIM
        };
        write(place.right() - 2., 11., ink, &bars.text);
        if press.double_clicked() {
            // The first of both clicks has turned it over.
            self.count.on = !on;
            self.open_count();
        } else if press.clicked() {
            self.count.on = !on;
        }
        press.on_hover_text("Count Off · click to turn on or off, double-click for its options");
    }
    /// What the transport writes beside it.
    pub(super) fn count_shown(&self) -> Shown {
        let playing = self.playback.as_ref().filter(|_| !self.paused);
        let left = playing.map_or(0, |p| p.ctrl.waits.load(Relaxed));
        // As it began, wherever the cursor has gone since.
        let (beats, whole) = self.counted;
        let beats = u128::from(left) * u128::from(beats);
        Shown {
            counting: left > 0,
            text: match left {
                0 if self.count.bars == 1 => "1 bar".into(),
                0 => format!("{} bars", self.count.bars),
                _ => format!("-{}", beats.div_ceil(u128::from(whole.max(1)))),
            },
        }
    }
}
pub(super) struct Shown {
    counting: bool,
    pub text: String,
}

#[cfg(test)]
#[path = "count_tests.rs"]
mod tests;
