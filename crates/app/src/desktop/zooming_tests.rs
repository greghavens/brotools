use super::super::tools::tests::Window;
use super::*;
use egui::Event;

fn press(w: &mut Window, key: Key, modifiers: Modifiers) {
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
fn near(a: f64, b: f64) {
    assert!((a / b - 1.).abs() < 0.001, "{a} {b}");
}
#[test]
fn keys_zoom_and_go_back() -> Result<()> {
    let mut w = Window::new()?;
    let (all, alt) = (Modifiers::COMMAND, Modifiers::ALT);
    press(&mut w, Key::CloseBracket, all);
    press(&mut w, Key::CloseBracket, all);
    assert_eq!(w.studio.zoom, 4.);
    press(&mut w, Key::OpenBracket, all);
    assert_eq!(w.studio.zoom, 2.);
    // Back, and back again.
    press(&mut w, Key::E, all | alt);
    assert_eq!(w.studio.zoom, 4.);
    press(&mut w, Key::E, all | alt);
    assert_eq!(w.studio.zoom, 2.);
    // The waveforms have keys of their own.
    press(&mut w, Key::CloseBracket, all | alt);
    assert_eq!((w.studio.zoom, w.studio.zooming.tall), (2., STEP));
    press(&mut w, Key::OpenBracket, all | alt);
    assert!((w.studio.zooming.tall - 1.).abs() < 0.001);
    press(&mut w, Key::CloseBracket, all | alt);
    press(&mut w, Key::A, alt);
    let s = &w.studio;
    assert_eq!((s.zoom, s.scroll, s.zooming.tall), (1., 0., 1.));
    for _ in 0..40 {
        press(&mut w, Key::CloseBracket, all | alt);
    }
    assert_eq!(w.studio.zooming.tall, *TALL.end());
    Ok(())
}
#[test]
fn the_selection_fills_the_window() -> Result<()> {
    let mut w = Window::new()?;
    let end = w.studio.end;
    let range = end / 4..end / 2;
    w.studio.selection = None;
    w.studio.span = Some(tools::Span::over(0..=0, &range));
    press(&mut w, Key::F, Modifiers::ALT);
    let s = &w.studio;
    near(f64::from(s.zoom), end as f64 / (end / 2 - end / 4) as f64);
    let visible = end as f64 / f64::from(s.zoom);
    near(s.scroll * (end as f64 - visible), range.start as f64);
    // Without one, the view stays.
    let was = (s.zoom, s.scroll);
    w.studio.span = None;
    w.studio.selection = None;
    press(&mut w, Key::F, Modifiers::ALT);
    assert_eq!((w.studio.zoom, w.studio.scroll), was);
    assert!(w.studio.status.starts_with("Select"), "{}", w.studio.status);
    Ok(())
}
#[test]
fn a_preset_keeps_its_scale_at_any_length() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.board.focus = focus::Focus::Commands;
    // No preset shows more than the whole session.
    press(&mut w, Key::Num1, Modifiers::NONE);
    assert_eq!(w.studio.zoom, 1.);
    w.studio.end *= 10;
    press(&mut w, Key::Num4, Modifiers::NONE);
    near(w.studio.density(), 64.);
    press(&mut w, Key::Num5, Modifiers::NONE);
    near(w.studio.density(), 16.);
    w.studio.zooming.presets[0] = 32.;
    press(&mut w, Key::Num1, Modifiers::NONE);
    near(w.studio.density(), 32.);
    // The session grows, and the preset shows as many frames as before.
    w.studio.end *= 3;
    press(&mut w, Key::Num5, Modifiers::NONE);
    press(&mut w, Key::Num1, Modifiers::NONE);
    near(w.studio.density(), 32.);
    // Without the focus the digits do nothing here.
    w.studio.board.focus = focus::Focus::Off;
    press(&mut w, Key::Num5, Modifiers::NONE);
    near(w.studio.density(), 32.);
    Ok(())
}
/// First frame in view and how many there are.
fn shown(w: &Window) -> (f64, f64) {
    let view = w.studio.sight();
    (view.first, view.visible)
}
fn same(w: &Window, first: f64, visible: f64) {
    let (a, b) = shown(w);
    let near = (a - first).abs() < 0.01 * visible && (b - visible).abs() < 0.01 * visible;
    assert!(near, "{a} {b}, not {first} {visible}");
}
#[test]
fn any_selection_fits_exactly() -> Result<()> {
    let mut w = Window::new()?;
    // One frame, an odd number of them, and a short range in an hour.
    for (end, range) in [
        (48_000, 12_000..12_001),
        (48_000, 12_000..12_777),
        (172_800_000, 90_000_000..90_000_480),
        (172_800_000, 90_000_001..90_000_002),
    ] {
        w.studio.end = end;
        w.studio.selection = None;
        w.studio.span = Some(tools::Span::over(0..=0, &range));
        w.studio.look(Look::Selection);
        same(&w, range.start as f64, (range.end - range.start) as f64);
    }
    Ok(())
}
#[test]
fn the_view_before_is_a_part_of_the_session() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.end = 60 * 48_000;
    w.studio.show_from(30. * 48_000., 10. * 48_000.);
    w.studio.look(Look::Whole(true));
    // The session has grown since.
    w.studio.end *= 2;
    w.studio.look(Look::Back);
    same(&w, 30. * 48_000., 10. * 48_000.);
    // What changes nothing does not take its place.
    w.studio.look(Look::Whole(true));
    w.studio.look(Look::Closer(0.5));
    w.studio.look(Look::Back);
    same(&w, 30. * 48_000., 10. * 48_000.);
    Ok(())
}
#[test]
fn a_held_key_goes_back_once() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.look(Look::Closer(2.));
    let event = |key, repeat| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::COMMAND | Modifiers::ALT,
    };
    w.frame(vec![event(Key::E, false)]);
    w.frame(vec![event(Key::E, true)]);
    assert_eq!(w.studio.zoom, 1.);
    // Steps go on.
    w.frame(vec![event(Key::CloseBracket, false)]);
    w.frame(vec![event(Key::CloseBracket, true)]);
    assert!((w.studio.zooming.tall - 2.).abs() < 0.001);
    Ok(())
}
#[test]
fn playback_leaves_the_view_that_was_asked_for() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.end = 60 * 48_000;
    w.studio.show_from(0., 48_000.);
    w.studio.look(Look::Whole(true));
    let s = &mut w.studio;
    s.scrolling.mode = scrolling::Mode::Page;
    s.cursor = 40 * 48_000;
    s.scrolling.watch(true);
    let follow = |s: &mut Studio| {
        let view = s.sight();
        let sight = scrolling::View {
            zoom: s.zoom,
            scroll: s.scroll,
            visible: view.visible,
            hidden: s.end as f64 - view.visible,
            cursor: s.cursor,
            chosen: (None, None),
        };
        s.scroll = s.scrolling.follow(&sight);
    };
    follow(s);
    s.look(Look::Back);
    follow(s);
    same(&w, 0., 48_000.);
    Ok(())
}
fn button(pos: egui::Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    }
}
/// The middle of a button in the zoom part of the toolbar, which this window
/// draws in a frame of its own.
fn part(w: &mut Window, events: Vec<Event>) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 200.))),
        events,
        ..Default::default()
    };
    let (ctx, studio) = (w.ctx.clone(), &mut w.studio);
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| studio.zooms(ui, egui::Pos2::ZERO));
    });
}
fn click(w: &mut Window, at: egui::Pos2, with: Modifiers) {
    part(w, vec![Event::PointerMoved(at)]);
    part(w, vec![button(at, true, with)]);
    part(w, vec![button(at, false, with)]);
}
#[test]
fn every_zoom_button_takes_a_click() -> Result<()> {
    let mut w = Window::new()?;
    let none = Modifiers::NONE;
    click(&mut w, pos2(89., 29.), none);
    assert_eq!(w.studio.zoom, 2.);
    click(&mut w, pos2(17., 29.), none);
    assert_eq!(w.studio.zoom, 1.);
    // The upper and the lower half of the waveform button.
    click(&mut w, pos2(41., 21.), none);
    assert_eq!(w.studio.zooming.tall, STEP);
    click(&mut w, pos2(41., 38.), none);
    assert!((w.studio.zooming.tall - 1.).abs() < 0.001);
    // Alt goes back on any of them.
    click(&mut w, pos2(41., 38.), Modifiers::ALT);
    assert_eq!(w.studio.zooming.tall, STEP);
    Ok(())
}
#[test]
fn a_click_counts_with_what_was_held() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.end *= 100;
    w.studio.look(Look::Closer(8.));
    let own = w.studio.density();
    // Preset 4. Ctrl is up again before the frame ends.
    let at = pos2(6. + 3. * 19. + 9., 60.);
    click(&mut w, at, Modifiers::COMMAND);
    near(w.studio.zooming.presets[3], own);
    // Alt on a zoom button goes back.
    let was = w.studio.zoom;
    w.studio.look(Look::Closer(2.));
    click(&mut w, pos2(89., 29.), Modifiers::ALT);
    assert_eq!(w.studio.zoom, was);
    // Nothing to keep in an empty session.
    w.studio.end = 0;
    click(&mut w, at, Modifiers::COMMAND);
    near(w.studio.zooming.presets[3], own);
    Ok(())
}
#[test]
fn a_drag_that_changes_nothing_keeps_the_view_before() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.look(Look::Closer(4.));
    w.studio.look(Look::Whole(true));
    let from = pos2(17., 29.);
    let drag = |w: &mut Window, to| {
        part(w, vec![Event::PointerMoved(from)]);
        part(w, vec![button(from, true, Modifiers::NONE)]);
        part(w, vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        part(w, vec![Event::PointerMoved(to)]);
        part(w, vec![button(to, false, Modifiers::NONE)]);
    };
    drag(&mut w, pos2(-80., 29.));
    assert_eq!(w.studio.zoom, 1.);
    w.studio.look(Look::Back);
    assert_eq!(w.studio.zoom, 4.);
    // A drag is one change, however long it is.
    drag(&mut w, pos2(117., 29.));
    assert!(w.studio.zoom > 4.);
    w.studio.look(Look::Back);
    assert_eq!(w.studio.zoom, 4.);
    Ok(())
}
