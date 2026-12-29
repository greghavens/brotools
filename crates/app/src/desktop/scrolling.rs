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
    pub playing: bool,
    /// The time that is selected.
    pub chosen: Option<Range<u64>>,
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
    /// Whether the playback cursor lies before or after the window.
    pub fn away(&self) -> Option<Side> {
        let start = self.hidden * f64::from(self.scroll);
        let at = self.cursor as f64;
        // The scroll bar is too coarse for single frames in a long session.
        let slack = self.visible / 1000.;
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
    /// Zoom, scroll and selection when the window was last drawn in playback.
    last: Option<(f32, f32, Option<Range<u64>>)>,
}
impl Scrolling {
    /// Follow the cursor again.
    pub fn resume(&mut self) {
        self.held = false;
        self.last = None;
    }
    /// Where the scroll bar belongs now.
    pub fn follow(&mut self, view: &View) -> f32 {
        if !view.playing {
            let ended = self.last.take().is_some();
            self.held = false;
            let show = ended && self.mode == Mode::After && view.away().is_some();
            return if show { view.centered() } else { view.scroll };
        }
        if let Some((zoom, scroll, chosen)) = &self.last {
            // Zooming moves the window too, but looks at the same place.
            let moved = *zoom == view.zoom && *scroll != view.scroll;
            let picked = view.chosen.is_some() && *chosen != view.chosen;
            self.held |= moved || picked;
        }
        let to = match self.mode {
            _ if self.held => view.scroll,
            Mode::Still | Mode::After => view.scroll,
            Mode::Page if view.away().is_some() => view.starting(view.cursor as f64),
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
            playing: true,
            chosen: None,
        }
    }
    fn first(scroll: f32) -> f64 {
        (f64::from(scroll) * 9000.).round()
    }
    fn with(mode: Mode) -> Scrolling {
        Scrolling {
            mode,
            ..Default::default()
        }
    }

    #[test]
    fn a_page_turns_when_the_cursor_leaves_it() {
        let mut s = with(Mode::Page);
        let mut v = view(990);
        assert_eq!(first(s.follow(&v)), 0.);
        v.cursor = 1010;
        v.scroll = s.follow(&v);
        assert_eq!(first(v.scroll), 1010.);
        v.cursor = 1900;
        assert_eq!(first(s.follow(&v)), 1010.);
        // A loop goes back to where it starts.
        v.cursor = 300;
        v.scroll = s.follow(&v);
        assert_eq!(first(v.scroll), 300.);
        // The last page stops at the end of the session.
        v.cursor = 9990;
        v.scroll = s.follow(&v);
        assert_eq!((first(v.scroll), v.away()), (9000., None));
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
            v.chosen = Some(2900..3100);
            v.cursor = 6000;
            assert_eq!((s.follow(&v), v.away()), (v.scroll, Some(Side::After)));
            // The next playback follows again.
            v.playing = false;
            assert_eq!(s.follow(&v), v.scroll);
            v.playing = true;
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
            v.playing = false;
            v.scroll = s.follow(&v);
            assert_eq!(first(v.scroll), start);
            // Only once.
            v.scroll = 0.;
            assert_eq!(s.follow(&v), 0.);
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
