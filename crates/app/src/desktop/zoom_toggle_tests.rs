use super::super::tools::tests::Window;
use super::*;
use egui::{Event, Key as Letter, Modifiers};
use zooming::Look;

fn press(w: &mut Window, key: Letter, modifiers: Modifiers) {
    for pressed in [true, false] {
        w.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }]);
    }
}
fn select(w: &mut Window, tracks: std::ops::RangeInclusive<usize>) {
    w.studio.selection = None;
    w.studio.span = Some(tools::Span::over(tracks, &(12_000..24_000)));
}
fn height(w: &Window, track: usize) -> f32 {
    w.studio
        .heights
        .get(&track)
        .copied()
        .unwrap_or(tracks::MEDIUM)
}
#[test]
fn the_key_goes_to_the_selection_and_back() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.look(Look::Closer(1.5));
    let was = w.studio.sight();
    w.studio.heights.insert(0, 43.);
    select(&mut w, 0..=0);
    // Without the focus the letter has no such meaning.
    press(&mut w, Letter::E, Modifiers::NONE);
    assert!(!w.studio.zooming.toggle.on());
    w.studio.board.focus_on(focus::Focus::Commands);
    press(&mut w, Letter::E, Modifiers::NONE);
    assert!(w.studio.zooming.toggle.on());
    assert!((w.studio.sight().visible() - 12_000.).abs() < 1.);
    assert_eq!(height(&w, 0), w.studio.zooming.deep);
    assert_eq!(height(&w, 1), tracks::MEDIUM);
    press(&mut w, Letter::E, Modifiers::NONE);
    assert!(!w.studio.zooming.toggle.on());
    assert!((w.studio.sight().visible() - was.visible()).abs() < 1.);
    assert_eq!((height(&w, 0), height(&w, 1)), (43., tracks::MEDIUM));
    // Alt does the same, and Alt and Shift stay in the new view.
    press(&mut w, Letter::E, Modifiers::ALT);
    assert!(w.studio.zooming.toggle.on());
    press(&mut w, Letter::E, Modifiers::ALT | Modifiers::SHIFT);
    assert!(!w.studio.zooming.toggle.on());
    assert!((w.studio.sight().visible() - 12_000.).abs() < 1.);
    assert_eq!(height(&w, 0), w.studio.zooming.deep);
    Ok(())
}
#[test]
fn the_last_state_is_kept_until_it_is_cleared() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices = Choices {
        across: Across::LastUsed,
        high: High::LastUsed,
        ..Default::default()
    };
    select(&mut w, 0..=0);
    // Nothing is stored yet, so nothing moves.
    let was = w.studio.sight();
    w.studio.toggle_zoom();
    assert_eq!(w.studio.sight(), was);
    w.studio.show_from(15_000., 6_000.);
    w.studio.heights.insert(0, 193.);
    w.studio.grid = Grid::Sixteenth;
    w.studio.toggle_zoom();
    assert_eq!(w.studio.sight(), was);
    assert_eq!((height(&w, 0), w.studio.grid), (tracks::MEDIUM, Grid::Slip));
    w.studio.toggle_zoom();
    assert!((w.studio.sight().visible() - 6_000.).abs() < 1.);
    assert_eq!((height(&w, 0), w.studio.grid), (193., Grid::Sixteenth));
    w.studio.toggle_out(false);
    w.studio.toggle_zoom();
    assert_eq!(w.studio.sight(), was);
    assert_eq!((height(&w, 0), w.studio.grid), (tracks::MEDIUM, Grid::Slip));
    // One grid for both, if that is wanted.
    w.studio.zooming.toggle.choices.own_grid = false;
    w.studio.grid = Grid::Quarter;
    w.studio.toggle_zoom();
    assert_eq!(w.studio.grid, Grid::Quarter);
    Ok(())
}
#[test]
fn heights_follow_the_selection_to_another_track() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.heights.insert(1, 61.);
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    let high = w.studio.zooming.deep;
    let zoom = w.studio.zoom;
    select(&mut w, 1..=1);
    w.frame(vec![]);
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, high));
    assert_eq!(w.studio.zoom, zoom);
    // A length alone changes nothing.
    w.studio.span = Some(tools::Span::over(1..=1, &(12_000..13_000)));
    w.frame(vec![]);
    assert_eq!(w.studio.zoom, zoom);
    // Tracks that would share the window stay as they are.
    select(&mut w, 0..=1);
    w.frame(vec![]);
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, high));
    w.studio.toggle_zoom();
    assert_eq!((height(&w, 0), height(&w, 1)), (tracks::MEDIUM, 61.));
    // Without the choice the first track stays high.
    w.studio.zooming.toggle.choices.follow = false;
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    select(&mut w, 1..=1);
    w.frame(vec![]);
    assert_eq!((height(&w, 0), height(&w, 1)), (high, 61.));
    Ok(())
}
#[test]
fn tracks_share_the_window() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 0..=1);
    w.studio.toggle_zoom();
    let half = w.studio.zooming.deep / 2.;
    assert_eq!((height(&w, 0), height(&w, 1)), (half, half));
    Ok(())
}
#[test]
fn a_removed_selection_comes_back() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices.collapse = true;
    select(&mut w, 0..=0);
    let own = w.studio.span.clone();
    w.studio.toggle_zoom();
    assert_eq!(
        w.studio.span.as_ref().map(tools::Span::range),
        Some(12_000..12_000)
    );
    w.studio.toggle_zoom();
    assert_eq!(w.studio.span, own);
    // Not over one that was made since.
    w.studio.toggle_zoom();
    let other = Some(tools::Span::over(0..=0, &(30_000..31_000)));
    w.studio.span = other.clone();
    w.studio.toggle_zoom();
    assert_eq!(w.studio.span, other);
    Ok(())
}
#[test]
fn another_session_keeps_the_choices_and_the_usual_grid() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.zooming.toggle.choices.high = High::Fixed("Large", 193.);
    select(&mut w, 0..=0);
    w.studio.toggle_zoom();
    w.studio.grid = Grid::Eighth;
    let path = w.studio.path.clone();
    w.studio.run(Action::Open(path))?;
    assert!(!w.studio.zooming.toggle.on());
    assert_eq!(w.studio.grid, Grid::Slip);
    assert_eq!(
        w.studio.zooming.toggle.choices.high,
        High::Fixed("Large", 193.)
    );
    Ok(())
}
#[test]
fn preferences_take_effect_with_ok_only() {
    let ctx = egui::Context::default();
    let mut draft = Choices::default();
    let mut answers = Vec::new();
    // The window ends 34 points below the row of the buttons.
    for left in [416., 502.] {
        for (n, pressed) in [None, Some(true), Some(false)].into_iter().enumerate() {
            let pos = pos2(left, SIZE.y - 23.);
            let mut events = vec![Event::PointerMoved(pos)];
            events.extend(pressed.map(|pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }));
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                time: Some(f64::from(left) + n as f64 * 0.1),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                panel.show(ctx, |ui| answers.extend(preferences_face(ui, &mut draft)));
            });
        }
    }
    assert_eq!(answers, [false, true]);
}
#[test]
fn a_track_that_fills_the_window_starts_at_its_top() -> Result<()> {
    let mut w = Window::new()?;
    select(&mut w, 1..=1);
    w.studio.toggle_zoom();
    for _ in 0..8 {
        w.frame(vec![]);
    }
    // The first track is one usual height above it.
    let seen = w.studio.universe.top();
    assert!((seen - tracks::MEDIUM).abs() < 0.5, "{seen}");
    Ok(())
}
