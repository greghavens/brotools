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
fn center_playhead_wheel_keeps_selection_at_both_edges() -> Result<()> {
    for forward in [false, true] {
        let mut w = Window::new()?;
        w.studio.choose_scrolling(scrolling::Mode::Center);
        w.studio.span = Some(tools::Span::over(0..=0, &(2000..12000)));
        let end = w.studio.end;
        w.studio.cursor = if forward { end - 1 } else { 1 };
        let at = w.at(0.5, 0, 0.5);
        w.frame(vec![Event::PointerMoved(at)]);
        w.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(if forward { -32. } else { 32. }, 0.),
            modifiers: Modifiers::NONE,
        }]);
        assert_eq!(w.studio.cursor, if forward { end } else { 0 });
        assert_eq!(w.studio.timeline_range(), Some(2000..12000));
    }
    Ok(())
}
#[test]
fn center_playhead_scroll_keeps_the_timeline_range() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.span = Some(tools::Span::over(0..=0, &(2000..12000)));
    w.studio.turn_dynamic();
    w.studio.choose_scrolling(scrolling::Mode::Center);
    assert!(!w.studio.dynamic.on);
    let selection = w.studio.timeline_range();
    assert_eq!(selection, Some(2000..12000));
    let mut at = w.at(0.65, 0, 0.);
    at.y = 600. - BOTTOM / 2.;
    w.frame(vec![Event::PointerMoved(at)]);
    w.button(at, true);
    w.button(at, false);
    assert!(w.studio.cursor > 24000, "{}", w.studio.cursor);
    assert_eq!(w.studio.timeline_range(), selection);
    w.studio.turn_dynamic();
    assert!(w.studio.dynamic.on);
    assert_eq!(w.studio.scrolling.mode, scrolling::Mode::Still);
    Ok(())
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
/// Scrolls as the timeline does in every frame.
fn follow(s: &mut Studio) {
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
}
fn part(w: &mut Window, events: Vec<Event>) {
    let now = w.ctx.input(|i| i.time);
    part_at(w, now + 0.02, events);
}
fn part_at(w: &mut Window, time: f64, events: Vec<Event>) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 200.))),
        time: Some(time),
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
/// The middle of preset 4.
const FOURTH: egui::Pos2 = pos2(6. + 3. * 19. + 9., 60.);
/// Lets time pass, as the window is drawn while a button is held.
fn wait(w: &mut Window, seconds: f64) {
    for _ in 0..(seconds / 0.05).round() as usize {
        let now = w.ctx.input(|i| i.time);
        part_at(w, now + 0.05, vec![]);
    }
}
fn hold(w: &mut Window, seconds: f64) {
    part(w, vec![Event::PointerMoved(FOURTH)]);
    part(w, vec![button(FOURTH, true, Modifiers::NONE)]);
    wait(w, seconds);
}
fn menu(w: &Window) -> bool {
    egui::Popup::is_any_open(&w.ctx)
}
/// The middle of an entry in the open menu. Its text is drawn there.
fn entry(w: &mut Window, text: &str) -> egui::Pos2 {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 200.))),
        time: Some(w.ctx.input(|i| i.time) + 0.02),
        ..Default::default()
    };
    let (ctx, studio) = (w.ctx.clone(), &mut w.studio);
    let out = ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| studio.zooms(ui, egui::Pos2::ZERO));
    });
    let found = out.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
        _ => None,
    });
    found.unwrap_or_else(|| panic!("no {text}"))
}
#[test]
fn a_held_preset_opens_its_menu() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.end *= 100;
    w.studio.look(Look::Closer(8.));
    let (own, zoom) = (w.studio.density(), w.studio.zoom);
    hold(&mut w, 0.7);
    assert!(!menu(&w));
    wait(&mut w, 0.3);
    assert!(menu(&w));
    // It stays when the button comes up, and nothing is chosen yet.
    wait(&mut w, 1.);
    part(&mut w, vec![button(FOURTH, false, Modifiers::NONE)]);
    wait(&mut w, 0.2);
    assert!(menu(&w));
    assert_eq!(w.studio.zoom, zoom);
    let at = entry(&mut w, "Save Zoom Preset");
    click(&mut w, at, Modifiers::NONE);
    near(w.studio.zooming.presets[3], own);
    assert!(!menu(&w));
    // A short press is still a click.
    w.studio.look(Look::Closer(2.));
    hold(&mut w, 0.3);
    part(&mut w, vec![button(FOURTH, false, Modifiers::NONE)]);
    near(w.studio.density(), own);
    wait(&mut w, 1.);
    assert!(!menu(&w));
    Ok(())
}
#[test]
fn a_held_preset_takes_the_entry_the_button_comes_up_on() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.end *= 100;
    w.studio.look(Look::Closer(8.));
    let own = w.studio.density();
    hold(&mut w, 1.);
    let at = entry(&mut w, "Save Zoom Preset");
    part(&mut w, vec![Event::PointerMoved(at)]);
    wait(&mut w, 0.2);
    part(&mut w, vec![button(at, false, Modifiers::NONE)]);
    near(w.studio.zooming.presets[3], own);
    part(&mut w, vec![]);
    assert!(!menu(&w));
    // Where it came up counts, not where the pointer went in the same frame.
    w.studio.look(Look::Closer(2.));
    hold(&mut w, 1.);
    let recall = entry(&mut w, "Recall Zoom Preset");
    part(&mut w, vec![Event::PointerMoved(recall)]);
    let up = button(recall, false, Modifiers::NONE);
    part(&mut w, vec![up, Event::PointerMoved(at)]);
    near(w.studio.density(), own);
    near(w.studio.zooming.presets[3], own);
    // Another press that comes up on an entry in the same frame is not the hold.
    w.studio.look(Look::Closer(2.));
    let away = FOURTH + vec2(300., 200.);
    hold(&mut w, 1.);
    let recall = entry(&mut w, "Recall Zoom Preset");
    part(&mut w, vec![Event::PointerMoved(recall)]);
    let events = vec![
        button(recall, false, Modifiers::NONE),
        Event::PointerMoved(away),
        button(away, true, Modifiers::NONE),
        Event::PointerMoved(at),
        button(at, false, Modifiers::NONE),
        Event::PointerMoved(away),
    ];
    part(&mut w, events);
    near(w.studio.density(), own);
    near(w.studio.zooming.presets[3], own);
    Ok(())
}
#[test]
fn a_press_that_leaves_a_preset_opens_nothing() -> Result<()> {
    let mut w = Window::new()?;
    hold(&mut w, 0.3);
    let away = FOURTH + vec2(150., 60.);
    part(&mut w, vec![Event::PointerMoved(away)]);
    wait(&mut w, 1.);
    assert!(!menu(&w));
    // Nor does a press that began elsewhere and comes to it.
    part(&mut w, vec![button(away, false, Modifiers::NONE)]);
    part(&mut w, vec![button(away, true, Modifiers::NONE)]);
    part(&mut w, vec![Event::PointerMoved(FOURTH)]);
    wait(&mut w, 1.5);
    assert!(!menu(&w));
    Ok(())
}
#[test]
fn a_preset_that_was_away_forgets_its_press() -> Result<()> {
    let mut w = Window::new()?;
    hold(&mut w, 0.3);
    // Another view, in which the button is let go and pressed again.
    let away = FOURTH + vec2(150., 60.);
    for pressed in [false, true] {
        let input = egui::RawInput {
            time: Some(w.ctx.input(|i| i.time) + 0.02),
            events: vec![
                Event::PointerMoved(away),
                button(away, pressed, Modifiers::NONE),
            ],
            ..Default::default()
        };
        let _ = w.ctx.clone().run(input, |_| {});
    }
    part(&mut w, vec![Event::PointerMoved(FOURTH)]);
    wait(&mut w, 1.5);
    assert!(!menu(&w));
    // The next press counts.
    part(&mut w, vec![button(FOURTH, false, Modifiers::NONE)]);
    hold(&mut w, 1.);
    assert!(menu(&w));
    Ok(())
}
#[test]
fn escape_closes_the_menu_of_a_preset_still_held() -> Result<()> {
    let mut w = Window::new()?;
    hold(&mut w, 1.);
    assert!(menu(&w));
    let escape = |pressed| Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    part(&mut w, vec![escape(true)]);
    part(&mut w, vec![escape(false)]);
    wait(&mut w, 2.);
    assert!(!menu(&w));
    let was = w.studio.zooming.presets;
    part(&mut w, vec![button(FOURTH, false, Modifiers::NONE)]);
    wait(&mut w, 0.2);
    assert!(!menu(&w));
    assert_eq!(w.studio.zooming.presets, was);
    // The next hold opens it again.
    hold(&mut w, 1.);
    assert!(menu(&w));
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
#[test]
fn a_drag_and_its_way_back_change_nothing() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.look(Look::Closer(4.));
    let was = w.studio.sight();
    for (from, far) in [
        (pos2(41., 21.), pos2(41., -400.)),
        (pos2(89., 29.), pos2(900., 29.)),
    ] {
        part(&mut w, vec![Event::PointerMoved(from)]);
        part(&mut w, vec![button(from, true, Modifiers::NONE)]);
        // It starts slowly, goes past the limit, and back in uneven steps.
        let slow = from + (far - from).normalized() * 4.;
        for at in [slow, far, from.lerp(far, 0.37), from.lerp(far, 0.011)] {
            part(&mut w, vec![Event::PointerMoved(at)]);
        }
        assert!(!w.studio.sight().alike(&was));
        // The last step comes together with the release, and the pointer goes
        // on after it.
        let last = [
            Event::PointerMoved(from),
            button(from, false, Modifiers::NONE),
            Event::PointerMoved(from.lerp(far, 0.2)),
        ];
        part(&mut w, last.into());
        assert!(w.studio.sight().alike(&was), "{:?}", w.studio.sight());
    }
    w.studio.look(Look::Back);
    assert_eq!((w.studio.zoom, w.studio.zooming.tall), (1., 1.));
    Ok(())
}
#[test]
fn escape_gives_up_a_dragged_zoom() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.look(Look::Closer(4.));
    let was = w.studio.sight();
    for (from, far) in [
        (pos2(41., 21.), pos2(41., -100.)),
        (pos2(89., 29.), pos2(150., 29.)),
    ] {
        part(&mut w, vec![Event::PointerMoved(from)]);
        part(&mut w, vec![button(from, true, Modifiers::NONE)]);
        part(&mut w, vec![Event::PointerMoved(from.lerp(far, 0.5))]);
        part(&mut w, vec![Event::PointerMoved(far)]);
        assert!(!w.studio.sight().alike(&was));
        let escape = Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        part(&mut w, vec![escape]);
        assert!(w.studio.sight().alike(&was));
        part(&mut w, vec![Event::PointerMoved(from.lerp(far, 0.7))]);
        part(&mut w, vec![button(far, false, Modifiers::NONE)]);
        assert!(w.studio.sight().alike(&was));
    }
    // The view before is still the one from ahead of the drags.
    w.studio.look(Look::Back);
    assert_eq!(w.studio.zoom, 1.);
    Ok(())
}
#[test]
fn playback_scrolls_on_after_escape() -> Result<()> {
    // The height, and the scale of time.
    for (from, far) in [
        (pos2(41., 21.), pos2(41., -100.)),
        (pos2(89., 29.), pos2(150., 29.)),
    ] {
        let mut w = Window::new()?;
        w.studio.end = 60 * 48_000;
        w.studio.show_from(0., 480_000.);
        w.studio.scrolling.mode = scrolling::Mode::Continuous;
        w.studio.scrolling.watch(true);
        w.studio.cursor = 20 * 48_000;
        let escape = Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for event in [
            Event::PointerMoved(from),
            button(from, true, Modifiers::NONE),
            Event::PointerMoved(from.lerp(far, 0.5)),
            Event::PointerMoved(far),
            escape,
            button(far, false, Modifiers::NONE),
        ] {
            follow(&mut w.studio);
            part(&mut w, vec![event]);
            w.studio.cursor += 48_000;
        }
        follow(&mut w.studio);
        assert!(!w.studio.scrolling.holds());
        let view = w.studio.sight();
        assert!((view.visible - 480_000.).abs() < 1., "{view:?}");
        let middle = view.first + view.visible / 2.;
        assert!((middle - w.studio.cursor as f64).abs() < 1., "{view:?}");
    }
    Ok(())
}
#[test]
fn escape_finds_the_place_again_at_the_closest_zoom() -> Result<()> {
    for playing in [false, true] {
        let mut w = Window::new()?;
        w.studio.end = 60 * 48_000;
        w.studio.look(Look::Closer(f32::MAX));
        let visible = w.studio.sight().visible;
        w.studio.cursor = 40 * 48_000;
        w.studio.show_from(480_000., visible);
        let was = w.studio.sight();
        w.studio.scrolling.mode = scrolling::Mode::Continuous;
        w.studio.scrolling.watch(playing);
        let (from, far) = (pos2(89., 29.), pos2(150., 29.));
        let escape = Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for event in [
            Event::PointerMoved(from),
            button(from, true, Modifiers::NONE),
            Event::PointerMoved(from.lerp(far, 0.5)),
            Event::PointerMoved(far),
            escape,
        ] {
            part(&mut w, vec![event]);
            follow(&mut w.studio);
        }
        assert!(!w.studio.scrolling.holds());
        // Playback has the cursor in the middle.
        let first = match playing {
            true => w.studio.cursor as f64 - visible / 2.,
            false => was.first,
        };
        let view = w.studio.sight();
        assert!((view.first - first).abs() < 1., "{view:?} {first}");
    }
    Ok(())
}
#[test]
fn zooming_out_does_not_lower_the_limit() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.end = 172_800_000;
    w.studio.show_from(90_000_000., 480.);
    w.studio.cursor = 90_000_240;
    w.studio.look(Look::Closer(0.5));
    w.studio.look(Look::Closer(2.));
    same(&w, 90_000_000., 480.);
    Ok(())
}
#[test]
fn a_height_alone_leaves_time_and_playback_as_they_are() -> Result<()> {
    let mut w = Window::new()?;
    let notes = Modifiers::COMMAND | Modifiers::SHIFT;
    press(&mut w, Key::CloseBracket, notes);
    assert_eq!(w.studio.zooming.notes.steps, 1);
    let fit = Modifiers {
        mac_cmd: true,
        ..notes | start::START
    };
    press(&mut w, Key::OpenBracket, fit);
    assert!(w.studio.zooming.notes.tight);
    assert_eq!(w.studio.zooming.notes.steps, 0);
    w.studio.look(Look::Back);
    assert_eq!(w.studio.zooming.notes.steps, 1);
    assert_eq!(w.studio.zooming.tall, 1.);

    w.studio.look(Look::Closer(8.));
    w.studio.look(Look::Taller(STEP));
    w.studio.scrolling.watch(true);
    w.studio.look(Look::Back);
    assert_eq!((w.studio.zoom, w.studio.zooming.tall), (8., 1.));
    assert!(!w.studio.scrolling.holds());
    w.studio.look(Look::Whole(true));
    w.studio.look(Look::Back);
    assert!(w.studio.scrolling.holds());
    // A session that was empty then has no part to go back to.
    let mut w = Window::new()?;
    let end = std::mem::take(&mut w.studio.end);
    w.studio.look(Look::Taller(STEP));
    w.studio.end = end;
    w.studio.look(Look::Back);
    assert_eq!((w.studio.zoom, w.studio.zooming.tall), (1., 1.));
    Ok(())
}
#[test]
fn alt_counts_as_it_was_when_a_track_was_clicked() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.tool = tools::Tool::Zoom;
    w.studio.look(Look::Closer(4.));
    let at = w.at(0.5, 0, 0.5);
    w.quick(vec![Event::PointerMoved(at)]);
    w.quick(vec![button(at, true, Modifiers::ALT)]);
    // The window no longer sees Alt when it is drawn.
    w.quick(vec![button(at, false, Modifiers::ALT)]);
    assert_eq!(w.studio.zoom, 2.);
    Ok(())
}
#[test]
fn one_frame_further_is_another_view() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.cursor = 0;
    w.studio.look(Look::Closer(2.));
    let end = w.studio.end;
    w.studio.selection = None;
    w.studio.span = Some(tools::Span::over(0..=0, &(1..end / 2 + 1)));
    w.studio.look(Look::Selection);
    assert!((w.studio.sight().first - 1.).abs() < 0.01);
    w.studio.look(Look::Back);
    assert_eq!((w.studio.zoom, w.studio.scroll), (2., 0.));
    Ok(())
}
