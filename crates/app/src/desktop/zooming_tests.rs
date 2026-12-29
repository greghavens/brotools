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
