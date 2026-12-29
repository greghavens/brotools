//! How the Edit window moves along with playback.
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Mode {
    Still,
    /// Show the final place when playback ends.
    After,
    #[default]
    Page,
    /// Keep the playback cursor in the middle.
    Continuous,
}
impl Mode {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Still, "No Scrolling"),
        (Self::After, "After Playback"),
        (Self::Page, "Page"),
        (Self::Continuous, "Continuous"),
    ];
}
/// A selected clip and the selected time.
pub(super) type Chosen = (Option<(usize, usize)>, Option<Range<u64>>);
/// What the window shows of the session, in frames.
#[derive(Clone, Debug)]
pub(super) struct View {
    pub zoom: f32,
    /// Position of the scroll bar, 0 to 1.
    pub scroll: f32,
    pub visible: f64,
    /// Frames that do not fit into the window.
    pub hidden: f64,
    pub cursor: u64,
    pub chosen: Chosen,
}
impl View {
    fn starting(&self, at: f64) -> f32 {
        match self.hidden > 0. {
            true => (at / self.hidden).clamp(0., 1.) as f32,
            false => 0.,
        }
    }
    fn centered(&self) -> f32 {
        self.starting(self.cursor as f64 - self.visible / 2.)
    }
    /// The first frame in view, and how far off that can be, as the scroll bar
    /// is too coarse for single frames in a long session.
    fn start(&self) -> (f64, f64) {
        let start = self.hidden * f64::from(self.scroll);
        (start, self.hidden * f64::from(f32::EPSILON))
    }
    /// Whether the cursor is through with this page and there is another.
    fn through(&self) -> bool {
        let (start, slack) = self.start();
        let reached = self.cursor as f64 >= start + self.visible - slack;
        self.away().is_some() || reached && self.scroll < 1.
    }
    /// Whether the playback cursor lies before or after the window.
    pub fn away(&self) -> Option<Side> {
        let (start, slack) = self.start();
        let at = self.cursor as f64;
        if at < start - slack {
            Some(Side::Before)
        } else if at > start + self.visible + slack {
            Some(Side::After)
        } else {
            None
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side {
    Before,
    After,
}
#[derive(Default)]
pub(super) struct Scrolling {
    pub mode: Mode,
    /// The user looks elsewhere until the cursor is asked for.
    held: bool,
    playing: bool,
    /// Playback has ended and the window was not drawn since.
    ended: bool,
    /// Zoom, scroll and selection when the window was last drawn in playback.
    last: Option<(f32, f32, Chosen)>,
}
impl Scrolling {
    /// Follow the cursor again.
    pub fn resume(&mut self) {
        self.held = false;
        self.last = None;
    }
    /// Every frame, whichever window shows.
    pub fn watch(&mut self, playing: bool) {
        if playing != self.playing {
            self.resume();
            (self.playing, self.ended) = (playing, !playing);
        }
    }
    /// Where the scroll bar belongs now.
    pub fn follow(&mut self, view: &View) -> f32 {
        if !self.playing {
            let ended = std::mem::take(&mut self.ended);
            let show = ended && self.mode == Mode::After && view.away().is_some();
            return if show { view.centered() } else { view.scroll };
        }
        if let Some((zoom, scroll, chosen)) = &self.last {
            // Zooming moves the window too, but looks at the same place.
            let moved = *zoom == view.zoom && *scroll != view.scroll;
            // Dropping a selection is no new one.
            let clip = view.chosen.0.is_some() && chosen.0 != view.chosen.0;
            let time = view.chosen.1.is_some() && chosen.1 != view.chosen.1;
            let picked = clip || time;
            self.held |= moved || picked;
        }
        let to = match self.mode {
            _ if self.held => view.scroll,
            Mode::Still | Mode::After => view.scroll,
            Mode::Page if view.through() => view.starting(view.cursor as f64),
            Mode::Page => view.scroll,
            Mode::Continuous => view.centered(),
        };
        self.last = Some((view.zoom, to, view.chosen.clone()));
        to
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session of 10 000 frames with 1000 in view.
    fn view(cursor: u64) -> View {
        View {
            zoom: 10.,
            scroll: 0.,
            visible: 1000.,
            hidden: 9000.,
            cursor,
            chosen: Default::default(),
        }
    }
    fn first(scroll: f32) -> f64 {
        (f64::from(scroll) * 9000.).round()
    }
    fn with(mode: Mode) -> Scrolling {
        Scrolling {
            mode,
            playing: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_page_turns_when_the_cursor_leaves_it() {
        let mut s = with(Mode::Page);
        let mut v = view(990);
        assert_eq!(first(s.follow(&v)), 0.);
        // At the edge, not beyond it.
        v.cursor = 1000;
        assert_eq!(v.away(), None);
        v.scroll = s.follow(&v);
        assert_eq!(first(v.scroll), 1000.);
        v.cursor = 1900;
        assert_eq!(first(s.follow(&v)), 1000.);
        // A loop goes back to where it starts.
        v.cursor = 300;
        v.scroll = s.follow(&v);
        assert_eq!(first(v.scroll), 300.);
        // The last page stops at the end of the session.
        v.cursor = 9990;
        v.scroll = s.follow(&v);
        assert_eq!((first(v.scroll), v.away()), (9000., None));
        v.cursor = 10_000;
        assert_eq!((first(s.follow(&v)), v.away()), (9000., None));
        v.scroll = 0.;
        v.cursor = 1001;
        assert_eq!(v.away(), Some(Side::After));
    }
    #[test]
    fn the_cursor_stays_in_the_middle() {
        let mut s = with(Mode::Continuous);
        let mut v = view(100);
        assert_eq!(first(s.follow(&v)), 0.);
        for cursor in [600, 5000] {
            v.cursor = cursor;
            v.scroll = s.follow(&v);
            assert_eq!(first(v.scroll), cursor as f64 - 500.);
        }
    }
    #[test]
    fn looking_elsewhere_stops_the_window_until_it_is_asked_back() {
        for mode in [Mode::Page, Mode::Continuous] {
            // By scrolling.
            let mut s = with(mode);
            let mut v = view(600);
            v.scroll = s.follow(&v);
            v.scroll = 0.9;
            assert_eq!(s.follow(&v), 0.9);
            v.cursor = 3000;
            assert_eq!((s.follow(&v), v.away()), (0.9, Some(Side::Before)));
            s.resume();
            v.scroll = s.follow(&v);
            assert_ne!(v.scroll, 0.9);
            // By selecting, though not by dropping a selection.
            v.chosen.1 = Some(2900..3100);
            v.cursor = 6000;
            assert_eq!((s.follow(&v), v.away()), (v.scroll, Some(Side::After)));
            // The next playback follows again.
            s.watch(false);
            assert_eq!(s.follow(&v), v.scroll);
            s.watch(true);
            v.scroll = s.follow(&v);
            assert_eq!(v.away(), None);
            // A clip is a selection as well.
            (v.chosen, v.cursor) = ((Some((0, 1)), None), 6100);
            assert_eq!(s.follow(&v), v.scroll);
            v.cursor = 9500;
            assert_eq!(s.follow(&v), v.scroll);
            // Dropping it changes nothing.
            s.resume();
            v.scroll = s.follow(&v);
            (v.chosen, v.cursor) = (Default::default(), 3000);
            assert_ne!(s.follow(&v), v.scroll);
            // Zooming does not count.
            let mut s = with(mode);
            let mut v = view(4000);
            v.scroll = s.follow(&v);
            (v.zoom, v.scroll, v.visible, v.hidden) = (20., 0.4, 500., 9500.);
            v.scroll = s.follow(&v);
            v.cursor = 8000;
            v.scroll = s.follow(&v);
            assert_eq!(v.away(), None);
        }
    }
    #[test]
    fn the_final_place_shows_once_playback_ends() {
        for (mode, start) in [(Mode::After, 4500.), (Mode::Still, 0.)] {
            let mut s = with(mode);
            let mut v = view(5000);
            assert_eq!(s.follow(&v), 0.);
            s.watch(false);
            v.scroll = s.follow(&v);
            assert_eq!(first(v.scroll), start);
            // Only once.
            v.scroll = 0.;
            assert_eq!(s.follow(&v), 0.);
            // Played while another window showed.
            s.watch(true);
            s.watch(true);
            s.watch(false);
            assert_eq!(first(s.follow(&v)), start);
        }
    }
    #[test]
    fn a_click_on_the_marker_brings_the_cursor_back() {
        let mut window = super::super::tools::tests::Window::new().unwrap();
        window.studio.zoom = 10.;
        window.studio.cursor = 40_000;
        window.studio.scrolling.held = true;
        window.frame(vec![]);
        assert_eq!(window.studio.scroll, 0.);
        let at = window.at(1., 0, 0.);
        // The marker sits at the right edge of the topmost ruler.
        window.click(eframe::egui::pos2(
            at.x - 6.,
            super::super::tracks::RULER / 2.,
        ));
        let start = f64::from(window.studio.scroll) * 48_000. * 0.9;
        assert!((start - (40_000. - 2400.)).abs() < 2., "{start}");
        assert_eq!(window.studio.cursor, 40_000);
        assert!(!window.studio.scrolling.held);
    }
    #[test]
    fn a_session_that_fits_never_moves() {
        for (mode, _) in Mode::ALL {
            let mut v = view(9000);
            (v.visible, v.hidden) = (10_000., 0.);
            assert_eq!(with(mode).follow(&v), 0.);
            assert_eq!(v.away(), None);
        }
    }
}
