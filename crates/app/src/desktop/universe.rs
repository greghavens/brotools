//! The Universe view: the whole session in small, above the rulers.
use super::*;
use skin::*;

/// Height of a track.
const LINE: f32 = 6.;
/// Room for the arrows beside the tracks.
const SIDE: f32 = 16.;
/// The strip below, which changes the height.
const EDGE: f32 = 4.;
const LEAST: f32 = 24.;
const MOST: f32 = 300.;
/// What the tracks below keep at least.
const REST: f32 = 100.;

pub(super) struct Universe {
    pub open: bool,
    /// Without the strip below.
    tall: f32,
    /// How far the lines are scrolled up.
    up: f32,
    /// Top and height of what the tracks pane shows, from its first track.
    pane: [f32; 2],
    /// Where the pane goes with the next frame.
    jump: Option<f32>,
    mark: Option<Mark>,
}
/// The frame around what the pane shows. Its place in the picture is kept, as
/// the pane is drawn later.
struct Mark {
    p: egui::Painter,
    slot: egui::layers::ShapeIdx,
    lines: Rect,
    first: f32,
    rows: Rows,
}
impl Default for Universe {
    fn default() -> Self {
        Self {
            open: false,
            tall: 60.,
            up: 0.,
            pane: [0., f32::MAX],
            jump: None,
            mark: None,
        }
    }
}
impl Universe {
    /// How far the tracks were scrolled when they were last drawn.
    #[cfg(test)]
    pub fn top(&self) -> f32 {
        self.pane[0]
    }
    pub fn jump(&mut self) -> Option<f32> {
        self.jump.take()
    }
    /// Top and height of the pane as it was drawn, and the part of the session
    /// that is in it.
    pub fn seen(&mut self, top: f32, height: f32, part: std::ops::Range<f64>) {
        self.pane = [top, height];
        let Some(mark) = self.mark.take() else { return };
        let lines = mark.lines;
        let x = |part: f64| lines.left() + part as f32 * lines.width();
        let y = [top, top + height].map(|at| mark.first + mark.rows.small(at));
        let frame = Rect::from_x_y_ranges(x(part.start)..=x(part.end), y[0]..=y[1]);
        let white = Stroke::new(1_f32, C::from_gray(224));
        let shape = egui::Shape::rect_stroke(frame, 0., white, egui::StrokeKind::Inside);
        mark.p.set(mark.slot, shape);
    }
}
/// The tracks in view with their heights in the pane.
struct Rows(Vec<(usize, f32)>);
impl Rows {
    fn lines(&self) -> f32 {
        self.0.len() as f32 * LINE
    }
    /// From a place in the pane to one among the lines.
    fn small(&self, mut at: f32) -> f32 {
        let mut line = 0.;
        for &(_, high) in &self.0 {
            line += (at / high.max(1.)).clamp(0., 1.) * LINE;
            at -= high;
            if at <= 0. {
                break;
            }
        }
        line
    }
    /// The other way round.
    fn large(&self, mut line: f32) -> f32 {
        let mut at = 0.;
        for &(_, high) in &self.0 {
            at += (line / LINE).clamp(0., 1.) * high;
            line -= LINE;
            if line <= 0. {
                break;
            }
        }
        at
    }
    fn all(&self) -> f32 {
        self.0.iter().map(|r| r.1).sum()
    }
}
/// Joins what is less than a point apart, so that no more is drawn than shows.
fn join(parts: impl Iterator<Item = (f32, f32, C)>) -> Vec<(f32, f32, C)> {
    let mut out = Vec::<(f32, f32, C)>::new();
    for (from, to, ink) in parts {
        let to = to.max(from + 1.);
        match out.last_mut() {
            Some(last) if last.2 == ink && from >= last.0 && from <= last.1 + 1. => {
                last.1 = last.1.max(to);
            }
            _ => out.push((from, to, ink)),
        }
    }
    out
}

impl Studio {
    /// Drawn before the rulers. Moves the window when it is clicked.
    pub(super) fn universe(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = self.doc.as_ref().filter(|_| self.universe.open) else {
            return;
        };
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let room = ui.available_height() - self.show.rulers() - BOTTOM - EDGE - REST;
        let tall = self.universe.tall.min(room).max(LEAST);
        let size = vec2(ui.available_width(), tall + EDGE);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let lines = Rect::from_min_max(area.min, area.max - vec2(SIDE, EDGE));
        let own = |i| self.heights.get(&i).copied().unwrap_or(tracks::MEDIUM);
        let high = |i| own(i) + self.auto_lanes.high(i);
        let seen = (0..doc.tracks.len()).filter(|&i| board::seen(doc, i));
        let rows = Rows(seen.map(|i| (i, high(i))).collect());
        let more = (rows.lines() - lines.height()).max(0.);
        let end = self.end.max(1) as f64;
        let x = |frame: u64| lines.left() + (frame as f64 / end * f64::from(lines.width())) as f32;

        let p = ui.painter().clone();
        p.rect_filled(area, 0., C::from_gray(24));
        let side = Rect::from_min_max(pos2(lines.right(), area.top()), area.max);
        p.rect_filled(side, 0., PANEL);
        if more > 0. {
            for (n, sign) in ["⏶", "⏷"].into_iter().enumerate() {
                let middle = side.center().x;
                let y = [lines.top() + 8., lines.bottom() - 8.][n];
                let key = Rect::from_center_size(pos2(middle, y), vec2(SIDE, 14.));
                let press = ui.interact(key, ui.id().with(("universe", n)), egui::Sense::click());
                let name = ["Scroll Universe Up", "Scroll Universe Down"][n];
                press.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                });
                text(ui, key.center(), Align2::CENTER_CENTER, 9., LABEL, sign);
                if press.clicked() {
                    self.universe.up += [-LINE * 3., LINE * 3.][n];
                }
            }
            if ui.rect_contains_pointer(lines) {
                self.universe.up -= ui.input(|i| i.smooth_scroll_delta.y);
            }
        }
        self.universe.up = self.universe.up.clamp(0., more);
        let first = lines.top() - self.universe.up;

        let p = p.with_clip_rect(lines);
        let mut y = first;
        for &(i, _) in &rows.0 {
            let line = Rect::from_min_size(pos2(lines.left(), y), vec2(lines.width(), LINE));
            y += LINE;
            if !line.intersects(lines) {
                continue;
            }
            let span = |c: &brotools_engine::Clip, ink| {
                let to = c.start.saturating_add(c.frames);
                (x(c.start), x(to), ink)
            };
            let track = &doc.tracks[i];
            let clips = clip_view::order(track.sounding()).into_iter();
            let clips = clips.map(|j| span(&track.sounding()[j], tracks::clip_color(doc, i, j)));
            // A folder shows what is in it, as its lane does.
            let inside = match track.props.folder {
                Some(_) => board::inside(doc, i),
                None => Vec::new(),
            };
            let inside = inside.into_iter().flat_map(|i| {
                let clips = doc.tracks[i].sounding().iter();
                clips.map(move |c| span(c, tracks::color(doc, i)))
            });
            let notes = self.score.notes.get(i).into_iter().flatten();
            let ink = tracks::color(doc, i);
            let notes = notes.map(|n| (x(n.start), x(n.stop), ink));
            for (from, to, ink) in join(inside.chain(clips).chain(notes)) {
                let bar = Rect::from_x_y_ranges(from..=to, line.top() + 1.5..=line.bottom() - 1.5);
                p.rect_filled(bar, 0., ink);
            }
        }
        let slot = p.add(egui::Shape::Noop);
        let red = Stroke::new(1_f32, C::from_rgb(254, 60, 60));
        p.vline(x(self.cursor), lines.y_range(), red);

        let touch = ui.interact(
            lines,
            ui.id().with("universe"),
            egui::Sense::click_and_drag(),
        );
        touch.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Universe view")
        });
        if (touch.clicked() || touch.dragged())
            && let Some(at) = touch.interact_pointer_pos()
        {
            let visible = end / f64::from(self.zoom);
            let hidden = (end - visible).max(0.);
            let height = self.universe.pane[1];
            let part = f64::from((at.x - lines.left()) / lines.width()).clamp(0., 1.);
            if hidden > 0. {
                self.scroll = ((part * end - visible / 2.) / hidden).clamp(0., 1.);
            }
            let least = rows.large(at.y - first) - height / 2.;
            let most = (rows.all() - height).max(0.);
            self.universe.jump = Some(least.clamp(0., most));
        }
        let edge = Rect::from_min_max(pos2(area.left(), lines.bottom()), area.max);
        ui.painter().rect_filled(edge, 0., skin::FACE);
        let grip = ui.interact(
            edge,
            ui.id().with("universe edge"),
            egui::Sense::click_and_drag(),
        );
        if grip.hovered() || grip.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        if grip.dragged()
            && let Some(at) = grip.interact_pointer_pos()
        {
            self.universe.tall = (at.y - area.top()).clamp(LEAST, MOST.min(room.max(LEAST)));
        }
        self.universe.mark = Some(Mark {
            p,
            slot,
            lines,
            first,
            rows,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::tests::Window;
    use super::*;

    #[test]
    fn places_go_there_and_back() {
        let rows = Rows(vec![(0, 100.), (2, 200.)]);
        assert_eq!((rows.lines(), rows.all()), (12., 300.));
        for (large, small) in [(0., 0.), (50., 3.), (200., 9.), (300., 12.)] {
            assert_eq!(rows.small(large), small);
            assert_eq!(rows.large(small), large);
        }
        assert_eq!(rows.small(f32::MAX), 12.);
        assert_eq!(rows.large(99.), 300.);
    }
    #[test]
    fn close_parts_become_one() {
        let (red, blue) = (C::RED, C::BLUE);
        let all = [
            (0., 5., red),
            (5.5, 9., red),
            (9., 9.1, blue),
            (20., 30., blue),
        ];
        let joined = join(all.into_iter());
        assert_eq!(joined, [(0., 9., red), (9., 10., blue), (20., 30., blue)]);
        assert_eq!(
            join((0..100_000).map(|n| (n as f32 / 1e3, 0., red))).len(),
            1
        );
    }
    #[test]
    fn a_click_moves_the_window_there() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.universe.open = true;
        window.studio.zoom = 10.;
        window.frame(vec![]);
        let cursor = window.studio.cursor;
        let whole = Window::WIDTH - SIDE;
        window.click(pos2(whole / 2., 4.));
        assert!((window.studio.scroll - 0.5).abs() < 0.001);
        window.click(pos2(whole - 1., 4.));
        assert_eq!(window.studio.scroll, 1.);
        // Playback stays where it is, and so does the selection.
        assert_eq!(window.studio.cursor, cursor);
        assert!(window.studio.span.is_none() && window.studio.selection.is_none());
        Ok(())
    }
    #[test]
    fn a_click_shows_the_track_under_it() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.universe.open = true;
        for i in 0..2 {
            window.studio.heights.insert(i, 577.);
        }
        window.frame(vec![]);
        window.frame(vec![]);
        let [top, height] = window.studio.universe.pane;
        assert!(top == 0. && height < 577.);
        window.click(pos2(300., LINE * 1.5));
        window.frame(vec![]);
        let [top, _] = window.studio.universe.pane;
        assert!((top + height / 2. - 577. * 1.5).abs() < 2., "{top}");
        Ok(())
    }
    #[test]
    fn the_frame_is_where_the_pane_went_at_once() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.universe.open = true;
        window.studio.zoom = 10.;
        window.frame(vec![]);
        let whole = Window::WIDTH - SIDE;
        let at = pos2(whole / 2., 4.);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        window.frame(vec![egui::Event::PointerMoved(at), button(true)]);
        let shapes = window.shapes(vec![button(false)]);
        let white = C::from_gray(224);
        let frame = shapes.iter().find_map(|s| match s {
            egui::Shape::Rect(r) if r.stroke.color == white && r.rect.top() < 1. => Some(r.rect),
            _ => None,
        });
        let frame = frame.unwrap();
        assert!((frame.center().x - whole / 2.).abs() < 1., "{frame:?}");
        assert!((frame.width() - whole / 10.).abs() < 1., "{frame:?}");
        Ok(())
    }
    #[test]
    fn the_tracks_keep_room_in_a_small_window() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.universe.open = true;
        window.studio.universe.tall = 5_000.;
        window.frame(vec![]);
        let height = window.studio.universe.pane[1];
        assert!((height - REST).abs() < 2., "{height}");
        // A larger window gives the chosen height back.
        assert_eq!(window.studio.universe.tall, 5_000.);
        Ok(())
    }
    #[test]
    fn the_strip_below_changes_the_height() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.universe.open = true;
        window.frame(vec![]);
        window.drag(pos2(400., 62.), pos2(400., 122.));
        assert!((window.studio.universe.tall - 120.).abs() < 3.);
        window.drag(pos2(400., window.studio.universe.tall + 2.), pos2(400., 0.));
        assert_eq!(window.studio.universe.tall, LEAST);
        Ok(())
    }
}
