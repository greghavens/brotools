//! The Strip Silence window. Its settings show at once on the timeline.
use super::*;
use brotools_engine::{Naming, Quiet, Silence, Strip};
use edits::Command;
use skin::*;

pub(super) struct Window {
    threshold: f32,
    least: u32,
    before: u32,
    after: u32,
    naming: Option<Naming>,
    /// Names while their dialog is open.
    draft: Option<Naming>,
    found: Vec<Silence>,
    /// What was searched last, and with which settings.
    searched: Option<Key>,
    /// A long search waits until the slider is let go.
    slow: bool,
    error: String,
}
type Key = (
    std::collections::BTreeSet<usize>,
    std::ops::Range<u64>,
    u64,
    [u32; 4],
);
impl Default for Window {
    fn default() -> Self {
        Self {
            threshold: -48.,
            least: 200,
            before: 0,
            after: 0,
            naming: None,
            draft: None,
            found: vec![],
            searched: None,
            slow: false,
            error: String::new(),
        }
    }
}
fn no_name() -> Naming {
    Naming {
        name: String::new(),
        first: 1,
        zeros: 1,
        suffix: String::new(),
    }
}

impl Studio {
    pub(super) fn open_strip(&mut self) {
        match self.area() {
            Ok(_) if self.editing.strip.is_none() => {
                self.editing.strip = Some(Window::default());
            }
            Ok(_) => {}
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    fn quiet(&self, window: &Window) -> Quiet {
        Quiet {
            below: 10f32.powf(window.threshold / 20.),
            least: self.frames_of(window.least),
            before: self.frames_of(window.before),
            after: self.frames_of(window.after),
        }
    }
    fn search(&mut self, window: &mut Window, held: bool) {
        let area = self.area().ok();
        let key = area.map(|a| {
            let set = [
                window.threshold.to_bits(),
                window.least,
                window.before,
                window.after,
            ];
            (a.tracks, a.range, self.history.revision(), set)
        });
        if key == window.searched || held && window.slow {
            return;
        }
        window.found.clear();
        window.error.clear();
        if let (Some((tracks, range, _, _)), Some(doc)) = (&key, &self.doc) {
            let quiet = self.quiet(window);
            let since = Instant::now();
            match doc.find_silence(&self.path, &mut self.pool, tracks, range, &quiet) {
                Ok(found) => window.found = found,
                Err(e) => window.error = e.to_string(),
            }
            window.slow = since.elapsed() > Duration::from_millis(60);
        }
        window.searched = key;
    }
    /// Returns whether its names dialog has the keyboard.
    pub(super) fn strip_window(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut window) = self.editing.strip.take() else {
            return false;
        };
        let mut open = true;
        let mut act = None;
        egui::Window::new("Strip Silence")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(pos2(420., 420.))
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(432., 168.), egui::Sense::hover());
                act = window.controls(ui, r);
            });
        let naming = window.draft.is_some();
        window.names(ctx);
        let held = ctx.input(|i| i.pointer.primary_down());
        self.search(&mut window, held);
        let command = act.map(|how| {
            let quiet = self.quiet(&window);
            Command::Strip(quiet, how, window.naming.clone())
        });
        if open {
            self.editing.strip = Some(window);
        }
        if let Some(command) = command {
            self.action(Action::Command(command));
        }
        naming
    }
}
impl Window {
    /// Outlines what a strip would leave and take away.
    pub fn show(&self, p: &egui::Painter, track: usize, lane: Rect, x: impl Fn(u64) -> f32) {
        for silence in self.found.iter().filter(|s| s.tracks().contains(&track)) {
            for span in silence.spans() {
                let part = x(span.start)..=x(span.end);
                let place = Rect::from_x_y_ranges(part, lane.y_range());
                if place.intersects(lane) {
                    p.rect_filled(place, 0., C::from_black_alpha(120));
                    let edge = Stroke::new(1_f32, C::WHITE);
                    p.rect_stroke(place, 0., edge, egui::StrokeKind::Inside);
                }
            }
        }
    }
    fn controls(&mut self, ui: &mut egui::Ui, r: Rect) -> Option<Strip> {
        let at = |top: f32, left: f32, high: f32, wide: f32| {
            Rect::from_min_size(r.min + vec2(left, top), vec2(wide, high))
        };
        let ms = |v: f32| format!("{} ms", v as u32);
        let db = |v: f32| format!("{} dB", v.round() as i32);
        let mut least = self.least as f32;
        let mut before = self.before as f32;
        let mut after = self.after as f32;
        type Row<'a> = (
            f32,
            &'a str,
            &'a mut f32,
            std::ops::RangeInclusive<f32>,
            String,
        );
        let threshold = db(self.threshold);
        let shown = [least, before, after].map(ms);
        let [a, b, c] = shown;
        let rows: [Row; 4] = [
            (
                20.,
                "Strip Threshold",
                &mut self.threshold,
                -96.0..=0.,
                threshold,
            ),
            (41., "Min Strip Duration", &mut least, 0.0..=4_000., a),
            (62., "Clip Start Pad", &mut before, 0.0..=4_000., b),
            (83., "Clip End Pad", &mut after, 0.0..=4_000., c),
        ];
        // Ctrl moves the sliders in finer steps.
        let fine = ui.input(|i| i.modifiers.command);
        for (top, name, value, range, shown) in rows {
            let place = at(top, 7., 16., 100.);
            text(
                ui,
                place.right_center(),
                Align2::RIGHT_CENTER,
                11.,
                HEAD,
                name,
            );
            let place = at(top, 112., 16., 226.);
            slider(ui, place, name, value, range, fine);
            let place = at(top, 347., 16., 66.);
            well(ui, place);
            let end = place.right_center() - vec2(5., 0.);
            text(ui, end, Align2::RIGHT_CENTER, 11., NUMBER, &shown);
        }
        (self.least, self.before, self.after) = (least as u32, before as u32, after as u32);
        if !self.error.is_empty() {
            let place = at(118., 12., 14., 400.);
            text(
                ui,
                place.left_center(),
                Align2::LEFT_CENTER,
                11.,
                RED,
                &self.error,
            );
        }
        let mut act = None;
        for (left, wide, name, how) in [
            (12., 100., "Rename…", None),
            (154., 84., "Extract", Some(Strip::Extract)),
            (245., 84., "Separate", Some(Strip::Separate)),
            (336., 84., "Strip", Some(Strip::Strip)),
        ] {
            let place = at(139., left, 17., wide);
            let press = key(ui, place, skin::Key::new(name, ""));
            text(ui, place.center(), Align2::CENTER_CENTER, 11., HEAD, name);
            if press.clicked() {
                match how {
                    Some(_) => act = how,
                    None => self.draft = Some(self.naming.clone().unwrap_or_else(no_name)),
                }
            }
        }
        act
    }
    /// The dialog behind Rename.
    fn names(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.draft else { return };
        let (mut ok, mut done, mut clear) = (false, false, false);
        egui::Modal::new("strip names".into()).show(ctx, |ui| {
            ui.heading("Rename Selected Clips");
            egui::Grid::new("strip names")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(180.));
                    ui.end_row();
                    ui.label("Number");
                    ui.add(egui::DragValue::new(&mut draft.first).range(0..=999_999));
                    ui.end_row();
                    ui.label("Zeros");
                    ui.add(egui::DragValue::new(&mut draft.zeros).range(0..=9));
                    ui.end_row();
                    ui.label("Suffix");
                    ui.add(egui::TextEdit::singleline(&mut draft.suffix).desired_width(180.));
                    ui.end_row();
                });
            ui.horizontal(|ui| {
                clear = ui.button("Clear").clicked();
                done = ui.button("Cancel").clicked();
                ok = ui.add(egui::Button::new("OK").fill(PICKED)).clicked();
            });
        });
        done |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        ok |= ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if clear {
            *draft = no_name();
        } else if done {
            self.draft = None;
        } else if ok {
            let plain = draft.name.is_empty() && draft.suffix.is_empty();
            self.naming = self.draft.take().filter(|_| !plain);
        }
    }
}
fn slider(
    ui: &mut egui::Ui,
    place: Rect,
    name: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    fine: bool,
) {
    let press = ui.interact(place, ui.id().with(name), egui::Sense::click_and_drag());
    let (low, high) = range.into_inner();
    let wide = place.width() - 10.;
    if press.dragged() && fine {
        *value += press.drag_delta().x / wide * (high - low) / 10.;
    } else if (press.dragged() || press.clicked())
        && let Some(at) = press.interact_pointer_pos()
    {
        *value = low + (at.x - place.left() - 5.) / wide * (high - low);
    }
    *value = value.clamp(low, high);
    press.widget_info(|| egui::WidgetInfo::slider(true, f64::from(*value), name));
    let p = ui.painter();
    p.rect_filled(place.shrink2(vec2(5., 6.)), 2., WELL);
    let x = place.left() + 5. + (*value - low) / (high - low) * wide;
    let knob = Rect::from_center_size(pos2(x, place.center().y), vec2(9., 14.));
    let lit = press.hovered() || press.dragged();
    p.rect_filled(knob, 2., if lit { FACE_OVER } else { FACE });
    p.rect_stroke(
        knob,
        2.,
        Stroke::new(1_f32, EDGE),
        egui::StrokeKind::Outside,
    );
}
