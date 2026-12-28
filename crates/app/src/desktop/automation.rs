use super::*;
use brotools_engine::GainPoint;

pub(super) struct GainEditor {
    track: usize,
    points: Vec<GainPoint>,
    selected: Option<usize>,
    error: String,
}
impl GainEditor {
    pub fn new(track: usize, points: &[GainPoint]) -> Self {
        Self {
            track,
            points: points.to_vec(),
            selected: None,
            error: String::new(),
        }
    }

    fn insert(&mut self, frame: u64, gain: f32) {
        let i = self.points.partition_point(|p| p.frame < frame);
        if self.points.get(i).is_none_or(|p| p.frame != frame) {
            self.points.insert(
                i,
                GainPoint {
                    frame,
                    gain,
                    step: false,
                },
            );
        }
        self.selected = Some(i);
    }

    fn graph(&mut self, ui: &mut egui::Ui, end: u64, cursor: u64) {
        let span = end.max(1).max(self.points.last().map_or(0, |p| p.frame));
        let (outer, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 218.), egui::Sense::click());
        let paint = ui.painter_at(outer);
        paint.rect_filled(outer, 4., BG);
        let r = Rect::from_min_max(outer.min + vec2(50., 12.), outer.max - vec2(12., 12.));
        let x = |frame: u64| r.left() + r.width() * (frame as f64 / span as f64) as f32;
        let y = |gain: f32| r.bottom() - r.height() * gain / 4.;
        for v in 0..=4 {
            let at = y(v as f32);
            paint.hline(
                r.x_range(),
                at,
                Stroke::new(1_f32, if v == 1 { DIM } else { C::from_gray(56) }),
            );
            paint.text(
                pos2(r.left() - 9., at),
                Align2::RIGHT_CENTER,
                format!("{v}×"),
                FontId::monospace(12.),
                DIM,
            );
        }
        paint.vline(
            x(cursor.min(span)),
            r.y_range(),
            Stroke::new(1_f32, C::WHITE),
        );
        let line = Stroke::new(2_f32, ACCENT);
        let mut previous = pos2(r.left(), y(self.points.first().map_or(1., |p| p.gain)));
        let mut hold = false;
        let pointer = response
            .interact_pointer_pos()
            .filter(|_| response.clicked());
        let mut hit = None;
        for (i, point) in self.points.iter().enumerate() {
            let pt = pos2(x(point.frame), y(point.gain));
            if hold {
                paint.hline(previous.x..=pt.x, previous.y, line);
                previous.x = pt.x;
            }
            paint.line_segment([previous, pt], line);
            paint.circle_filled(
                pt,
                5.,
                if self.selected == Some(i) {
                    C::WHITE
                } else {
                    ACCENT
                },
            );
            if pointer.is_some_and(|p| p.distance(pt) <= 9.) {
                hit = Some(i);
            }
            previous = pt;
            hold = point.step;
        }
        paint.hline(previous.x..=r.right(), previous.y, line);
        if hit.is_some() {
            self.selected = hit;
        } else if let Some(pos) = pointer.filter(|p| r.contains(*p)) {
            let frame = (f64::from((pos.x - r.left()) / r.width()) * span as f64).round() as u64;
            let gain = ((r.bottom() - pos.y) / r.height() * 4.).clamp(0., 4.);
            self.insert(frame, gain);
        }
    }

    fn fields(&mut self, ui: &mut egui::Ui, cursor: u64) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Point at cursor").clicked() {
                self.insert(cursor, 1.);
            }
            if let Some(i) = self.selected {
                let min = if i == 0 {
                    0
                } else {
                    self.points[i - 1].frame + 1
                };
                let max = self.points.get(i + 1).map_or(u64::MAX, |p| p.frame - 1);
                let pt = &mut self.points[i];
                ui.label("Sample");
                ui.add(egui::DragValue::new(&mut pt.frame).range(min..=max));
                ui.label("Gain");
                ui.add(
                    egui::DragValue::new(&mut pt.gain)
                        .speed(0.005)
                        .range(0.0..=4.0)
                        .min_decimals(3),
                );
                ui.checkbox(&mut pt.step, "Hold to next");
                if ui.button("Delete point").clicked() {
                    self.points.remove(i);
                    self.selected = None;
                }
            }
        });
    }
}
impl Studio {
    pub(super) fn gain_draft_changed(&self) -> bool {
        self.gain_editor.as_ref().is_some_and(|draft| {
            self.doc
                .as_ref()
                .and_then(|d| d.tracks.get(draft.track))
                .is_none_or(|track| track.gain_points.as_ref() != draft.points)
        })
    }
    pub(super) fn gain_editor(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.gain_editor.take() else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let Some(track) = doc.tracks.get(editor.track) else {
            return;
        };
        let mut apply = false;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("gain-editor".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 120.).clamp(420., 960.));
            ui.horizontal(|ui| {
                ui.heading("Gain automation");
                ui.label(RichText::new(&track.name).color(ACCENT));
            });
            ui.label("Click to add or select a point. Gain multiplies the fader.");
            editor.graph(ui, self.end, self.cursor);
            editor.fields(ui, self.cursor);
            ui.horizontal(|ui| {
                apply = ui.button("Apply curve").clicked();
                cancel |= ui.button("Cancel").clicked();
                if ui.button("Clear points").clicked() {
                    editor.points.clear();
                    editor.selected = None;
                }
                ui.label(format!("{} points", editor.points.len()));
                if !editor.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &editor.error);
                }
            });
        });
        if cancel {
            return;
        }
        if apply {
            if track.gain_points.as_ref() == editor.points {
                return;
            }
            let before = doc.clone();
            let mut next = before.clone();
            next.tracks[editor.track].gain_points = editor.points.clone().into();
            match self.refresh(next, self.path.clone(), self.pool.clone()) {
                Ok(()) => {
                    self.history.record(before);
                    self.status = "Gain automation updated".into();
                    return;
                }
                Err(e) => editor.error = e.to_string(),
            }
        }
        self.gain_editor = Some(editor);
    }
}
