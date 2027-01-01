//! The Color Palette: custom colors for the selected tracks and clips.
use super::*;
use edits::{Command, Paint};
use skin::*;
use std::collections::BTreeSet;

const COLUMNS: usize = 23;
const ROWS: usize = 3;
pub(super) const SIZE: egui::Vec2 = vec2(549., 100.);
/// What None gives, whatever kind of element it is.
const GRAY: [u8; 3] = [128; 3];

#[derive(Default)]
pub(super) struct Palette {
    pub open: bool,
    paint: Paint,
    hold: bool,
    /// The last color clicked while Hold is on, and None within for Default.
    held: Option<Option<[u8; 3]>>,
    /// What was selected in the frame before.
    seen: Option<Seen>,
}
struct Seen {
    /// The state of the session.
    revision: u64,
    targets: Vec<(usize, usize)>,
    /// The one track and clip that were clicked last, under any range.
    picked: (Option<usize>, Option<(usize, usize)>, BTreeSet<usize>),
}

/// Hues run across, with light, full and deep shades below each other.
fn shade(row: usize, column: usize) -> [u8; 3] {
    let (saturation, value) = [(0.42, 0.88), (0.68, 0.78), (0.72, 0.52)][row];
    let hue = column as f32 / COLUMNS as f32;
    let color = egui::ecolor::HsvaGamma {
        h: hue,
        s: saturation,
        v: value,
        a: 1.,
    };
    let [r, g, b, _] = C::from(color).to_array();
    [r, g, b]
}
pub(super) fn paint([r, g, b]: [u8; 3]) -> C {
    C::from_rgb(r, g, b)
}

impl Studio {
    /// What the palette would color, as tracks or as clips of a track.
    fn painted(&self) -> Vec<(usize, usize)> {
        match self.palette.paint {
            Paint::Tracks => {
                let tracks = self.painted_tracks().unwrap_or_default();
                tracks.into_iter().map(|t| (t, 0)).collect()
            }
            // A range in a lane is not about its clips.
            Paint::Clips if self.in_lane() => vec![],
            Paint::Clips => {
                let clips = self.area().map(|a| a.clips).unwrap_or_default();
                clips.into_iter().collect()
            }
        }
    }
    /// Color what was selected since the last frame. Edits, undo and opening a
    /// session move the selection too, and color nothing.
    fn hold_color(&mut self, still: bool) -> Option<Action> {
        if !still {
            return None;
        }
        let targets = self.painted();
        let now = Seen {
            revision: self.history.revision(),
            targets: targets.clone(),
            picked: (self.paste_target, self.selection, self.board.chosen.clone()),
        };
        let picked = now.picked.clone();
        let before = self.palette.seen.replace(now)?;
        let color = self.palette.held.filter(|_| self.palette.hold)?;
        // A range that goes away uncovers an earlier choice, which is not new.
        let chosen = self.span.is_some() || before.picked != picked;
        let same = before.revision == self.history.revision();
        let fresh = same && chosen && before.targets != targets && !targets.is_empty();
        fresh.then_some(Action::Command(Command::Color(self.palette.paint, color)))
    }
    /// Draw the window. Returns whether it stays open, a key for the session
    /// and a color to give.
    pub(super) fn palette_window(
        &mut self,
        ctx: &egui::Context,
        free: bool,
    ) -> (Option<Action>, Option<Action>) {
        if !self.palette.open {
            self.palette.seen = None;
            return (None, None);
        }
        let still = free && self.drag.is_none() && !ctx.input(|i| i.pointer.any_down());
        // Hidden, it colors nothing, and nothing later that was selected meanwhile.
        let mut act = match window::hides(ctx) {
            true => {
                self.palette.seen = None;
                None
            }
            false => self.hold_color(still),
        };
        let shell = window::Shell {
            id: egui::Id::new("Color Palette"),
            title: "Color Palette",
            size: SIZE,
            least: SIZE,
        };
        let (open, key) = window::show(ctx, &shell, |ui| {
            ui.add_enabled_ui(free, |ui| act = self.palette_face(ui).or(act.take()));
        });
        self.palette.open = open;
        (key, act)
    }
    fn palette_face(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let (all, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
        let at = |top: f32, left: f32, h: f32, w: f32| {
            Rect::from_min_size(all.min + vec2(left, top), vec2(w, h))
        };
        ui.painter().rect_filled(all, 0., FACE);
        let targets = self.painted();
        let any = !targets.is_empty();
        let mut chosen = None;

        let kinds = [
            (Some(Paint::Tracks), "Tracks"),
            (Some(Paint::Clips), "Clips in Tracks"),
            (None, "Clips in Clip List"),
            (None, "Groups"),
            (None, "Markers"),
        ];
        let current = kinds.iter().find(|k| k.0 == Some(self.palette.paint));
        let word = current.map_or("", |k| k.1);
        let face = Key::new("Apply to", "What the palette colors");
        let press = window::plate(ui, at(8., 7., 17., 149.), face, word);
        window::choices(&press, |ui| {
            for (kind, name) in kinds {
                let on = kind == Some(self.palette.paint);
                let row = egui::Button::new(name).selected(on);
                if ui.add_enabled(kind.is_some(), row).clicked() {
                    self.palette.paint = kind.unwrap_or_default();
                    // The other kind of element was not just selected.
                    self.palette.seen = None;
                    ui.close();
                }
            }
        });
        let hold = Key::new("Hold", "Give the same color to whatever is selected next");
        let hold = hold.lit(self.palette.hold, PICKED);
        if window::plate(ui, at(8., 343., 17., 66.), hold, "Hold").clicked() {
            self.palette.hold ^= true;
            self.palette.held = None;
        }
        let normal = Key::new("Default", "Return to the usual color").enabled(any);
        if window::plate(ui, at(8., 415., 17., 62.), normal, "Default").clicked() {
            chosen = Some(None);
        }
        let none = Key::new("None", "Take the color away, leaving gray").enabled(any);
        if window::plate(ui, at(8., 480., 17., 62.), none, "None").clicked() {
            chosen = Some(Some(GRAY));
        }

        well(ui, at(33., 7., 60., 535.));
        let worn = targets.first().and_then(|&(t, c)| {
            let track = self.doc.as_ref()?.tracks.get(t)?;
            match self.palette.paint {
                Paint::Tracks => track.props.color,
                Paint::Clips => track.clips.get(c)?.props.color,
            }
        });
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                let color = shade(row, column);
                let place = at(36. + 18. * row as f32, 10. + 23. * column as f32, 16., 21.);
                let sense = match any {
                    true => egui::Sense::click(),
                    false => egui::Sense::hover(),
                };
                let touch = ui.interact(place, ui.id().with(("swatch", row, column)), sense);
                let on = worn == Some(color);
                touch.widget_info(|| {
                    let name = format!("Color {}", row * COLUMNS + column + 1);
                    egui::WidgetInfo::selected(egui::WidgetType::Button, any, on, name)
                });
                let ink = match any {
                    true => paint(color),
                    false => paint(color).gamma_multiply(0.45),
                };
                let p = ui.painter();
                p.rect_filled(place, 0., ink);
                if on || any && touch.hovered() {
                    let line = Stroke::new(if on { 2_f32 } else { 1. }, C::WHITE);
                    p.rect_stroke(place, 0., line, egui::StrokeKind::Inside);
                }
                if touch.clicked() {
                    chosen = Some(Some(color));
                }
            }
        }
        let color = chosen?;
        if self.palette.hold {
            self.palette.held = Some(color);
        }
        Some(Action::Command(Command::Color(self.palette.paint, color)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio() -> Result<(Studio, tempfile::TempDir)> {
        let dir = tempfile::tempdir()?;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut files = vec![];
        for name in ["Kick.wav", "Snare.wav"] {
            let file = dir.path().join(name);
            let mut wav = hound::WavWriter::create(&file, spec)?;
            for _ in 0..4800 {
                wav.write_sample(800i16)?;
            }
            wav.finalize()?;
            files.push(file);
        }
        let path = dir.path().join("colors.brotools");
        Session::stems(&path, &files)?.save_new(&path)?;
        let mut studio = Studio::default();
        studio.run(Action::Open(path))?;
        studio.palette.open = true;
        Ok((studio, dir))
    }
    /// Draw a frame and return where the palette's window has its corner.
    fn frame(ctx: &egui::Context, studio: &mut Studio, events: Vec<egui::Event>) -> egui::Pos2 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000., 700.))),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| _ = studio.floats(ctx, true));
        let mut faces = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.rect.size() == SIZE => Some(r.rect.min),
            _ => None,
        });
        faces.next().unwrap_or_default()
    }
    fn click(ctx: &egui::Context, studio: &mut Studio, top: f32, left: f32) {
        frame(ctx, studio, vec![]);
        let pos = frame(ctx, studio, vec![]) + vec2(left, top);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(ctx, studio, vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, studio, vec![button(true)]);
        frame(ctx, studio, vec![button(false)]);
        frame(ctx, studio, vec![]);
    }
    fn track(studio: &Studio, i: usize) -> Option<[u8; 3]> {
        studio.doc.as_ref().unwrap().tracks[i].props.color
    }
    fn clip(studio: &Studio, i: usize) -> Option<[u8; 3]> {
        studio.doc.as_ref().unwrap().tracks[i].clips[0].props.color
    }

    #[test]
    fn a_click_colors_the_selection_and_undo_takes_it_back() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let ctx = egui::Context::default();
        let first = studio.doc.clone();
        studio.paste_target = None;
        studio.selection = None;
        click(&ctx, &mut studio, 44., 20.);
        assert_eq!(studio.doc, first);
        studio.pick(1);
        click(&ctx, &mut studio, 44., 20.);
        assert_eq!(
            (track(&studio, 0), track(&studio, 1)),
            (None, Some(shade(0, 0)))
        );
        assert_eq!(studio.paste_target, Some(1));
        click(&ctx, &mut studio, 16., 500.);
        assert_eq!(track(&studio, 1), Some(GRAY));
        click(&ctx, &mut studio, 16., 440.);
        assert_eq!(studio.doc, first);
        studio.palette.paint = Paint::Clips;
        studio.pick_clip(0, 0);
        click(&ctx, &mut studio, 62., 43.);
        assert_eq!(
            (clip(&studio, 0), clip(&studio, 1)),
            (Some(shade(1, 1)), None)
        );
        assert_eq!(track(&studio, 0), None);
        assert_eq!(studio.selection, Some((0, 0)));
        // Neither the color nor its undo loads anything again or stops the
        // transport, and what was selected stays selected.
        studio.transport_status = "Playing".into();
        let peaks = studio.peaks.as_ptr();
        studio.run(Action::Undo(false))?;
        assert_eq!(studio.doc, first);
        studio.run(Action::Undo(true))?;
        assert_eq!(studio.selection, Some((0, 0)));
        assert_eq!(studio.peaks.as_ptr(), peaks);
        assert_eq!(studio.transport_status, "Playing");
        assert!(studio.dirty());
        Ok(())
    }
    #[test]
    fn hold_colors_tracks_that_join_the_chosen_ones() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let ctx = egui::Context::default();
        studio.choose([0].into());
        click(&ctx, &mut studio, 16., 370.);
        click(&ctx, &mut studio, 44., 20.);
        frame(&ctx, &mut studio, vec![]);
        // As a shift click on its name does. The first one stays the anchor.
        studio.choose([0, 1].into());
        assert_eq!(studio.paste_target, Some(0));
        for _ in 0..2 {
            frame(&ctx, &mut studio, vec![]);
        }
        let red = Some(shade(0, 0));
        assert_eq!((track(&studio, 0), track(&studio, 1)), (red, red));
        studio.run(Action::Undo(false))?;
        for _ in 0..3 {
            frame(&ctx, &mut studio, vec![]);
        }
        assert_eq!((track(&studio, 0), track(&studio, 1)), (red, None));
        Ok(())
    }
    #[test]
    fn hold_colors_what_is_selected_next_but_not_after_undo() -> Result<()> {
        let (mut studio, _dir) = studio()?;
        let ctx = egui::Context::default();
        let first = studio.doc.clone();
        studio.pick(0);
        click(&ctx, &mut studio, 16., 370.);
        // Nothing was chosen to hold yet.
        studio.pick(1);
        frame(&ctx, &mut studio, vec![]);
        assert_eq!(studio.doc, first);
        studio.pick(0);
        click(&ctx, &mut studio, 44., 20.);
        studio.pick(1);
        frame(&ctx, &mut studio, vec![]);
        frame(&ctx, &mut studio, vec![]);
        let red = Some(shade(0, 0));
        assert_eq!((track(&studio, 0), track(&studio, 1)), (red, red));
        studio.run(Action::Undo(false))?;
        studio.pick(0);
        for _ in 0..3 {
            frame(&ctx, &mut studio, vec![]);
        }
        assert_eq!((track(&studio, 0), track(&studio, 1)), (red, None));
        // Drawing a range chooses, clearing it does not.
        let mut span = tools::Span::new(0, 0);
        span.extend(0, 100);
        studio.span = Some(span);
        for _ in 0..2 {
            frame(&ctx, &mut studio, vec![]);
        }
        studio.paste_target = Some(1);
        studio.palette.seen = None;
        frame(&ctx, &mut studio, vec![]);
        studio.span = None;
        for _ in 0..2 {
            frame(&ctx, &mut studio, vec![]);
        }
        assert_eq!(track(&studio, 1), None);
        // Off again, a selection stays as it is.
        click(&ctx, &mut studio, 16., 370.);
        studio.pick(1);
        frame(&ctx, &mut studio, vec![]);
        assert_eq!(track(&studio, 1), None);
        Ok(())
    }
}
