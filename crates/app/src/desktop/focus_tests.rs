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
/// The cursor in the first clip, with the letters on the commands.
fn window(at: u64) -> Result<Window> {
    let mut w = Window::new()?;
    w.studio.board.focus = Focus::Commands;
    w.studio.pick(0);
    w.studio.selection = None;
    w.studio.span = None;
    w.studio.cursor = at;
    Ok(w)
}
fn ok(w: &Window) {
    let status = &w.studio.status;
    assert!(!status.starts_with("Error"), "{status}");
}
#[test]
fn one_part_has_the_focus_at_a_time() -> Result<()> {
    let mut w = Window::new()?;
    assert_eq!(w.studio.board.focus, Focus::Off);
    let far = Modifiers::COMMAND | Modifiers::ALT;
    for (key, on) in [
        (Key::Num1, Focus::Commands),
        (Key::Num2, Focus::Clips),
        (Key::Num3, Focus::Groups),
    ] {
        press(&mut w, key, far);
        assert_eq!(w.studio.board.focus, on);
    }
    let mut focus = Focus::Groups;
    focus.press(Focus::Commands);
    assert_eq!(focus, Focus::Commands);
    focus.press(Focus::Commands);
    assert_eq!(focus, Focus::Off);
    Ok(())
}
#[test]
fn the_button_beside_the_rulers_switches_it() -> Result<()> {
    let mut w = Window::new()?;
    let at = egui::pos2(Window::WIDTH - GUTTER - 15., tracks::RULER / 2.);
    let cursor = w.studio.cursor;
    w.click(at);
    assert_eq!(w.studio.board.focus, Focus::Commands);
    w.click(at);
    assert_eq!(w.studio.board.focus, Focus::Off);
    assert_eq!(w.studio.cursor, cursor);
    Ok(())
}
#[test]
fn letters_trim_to_the_cursor() -> Result<()> {
    let mut w = window(12_000)?;
    press(&mut w, Key::A, Modifiers::NONE);
    ok(&w);
    assert_eq!(w.clips(0), [(12_000, 12_000, 36_000)]);
    w.studio.cursor = 30_000;
    press(&mut w, Key::S, Modifiers::NONE);
    assert_eq!(w.clips(0), [(12_000, 12_000, 18_000)]);
    press(&mut w, Key::Z, Modifiers::NONE);
    assert_eq!(w.clips(0), [(12_000, 12_000, 36_000)]);
    press(&mut w, Key::Z, Modifiers::SHIFT);
    assert_eq!(w.clips(0), [(12_000, 12_000, 18_000)]);
    // The other track was never in it.
    assert_eq!(w.clips(1), [(0, 0, 48_000)]);
    Ok(())
}
#[test]
fn letters_fade_to_both_ends() -> Result<()> {
    let mut w = window(12_000)?;
    press(&mut w, Key::D, Modifiers::NONE);
    ok(&w);
    w.studio.cursor = 40_000;
    press(&mut w, Key::G, Modifiers::NONE);
    ok(&w);
    let fades = w.studio.doc.as_ref().unwrap().tracks[0].clips[0].fades;
    let fades = fades.unwrap();
    assert_eq!((fades.fade_in, fades.fade_out), (12_000, 8_000));
    w.studio.cursor = 48_000;
    let steps = w.studio.history.done();
    press(&mut w, Key::D, Modifiers::NONE);
    assert!(w.studio.status.contains("inside a clip"));
    assert_eq!(w.studio.history.done(), steps);
    Ok(())
}
#[test]
fn letters_go_to_edits_and_tracks() -> Result<()> {
    let mut w = window(20_000)?;
    press(&mut w, Key::B, Modifiers::NONE);
    assert_eq!(w.clips(0).len(), 2);
    w.studio.pick(0);
    w.studio.selection = None;
    for (key, to) in [
        (Key::L, 0),
        (Key::L, 0),
        (Key::Quote, 20_000),
        (Key::Quote, 48_000),
        (Key::Quote, 48_000),
        (Key::L, 20_000),
    ] {
        press(&mut w, key, Modifiers::NONE);
        ok(&w);
        assert_eq!(w.studio.cursor, to);
    }
    press(&mut w, Key::Semicolon, Modifiers::NONE);
    assert_eq!(w.studio.paste_target, Some(1));
    // The other track has no edit there.
    press(&mut w, Key::L, Modifiers::NONE);
    assert_eq!((w.studio.cursor, w.studio.paste_target), (0, Some(1)));
    press(&mut w, Key::P, Modifiers::SHIFT);
    assert_eq!(w.studio.span.as_ref().unwrap().tracks(), 0..=1);
    Ok(())
}
#[test]
fn letters_copy_paste_and_snap() -> Result<()> {
    let mut w = window(0)?;
    w.studio.pick_clip(0, 0);
    press(&mut w, Key::X, Modifiers::NONE);
    ok(&w);
    assert!(w.clips(0).is_empty());
    w.studio.cursor = 5_000;
    press(&mut w, Key::V, Modifiers::NONE);
    ok(&w);
    assert_eq!(w.clips(0), [(5_000, 0, 48_000)]);
    w.studio.pick_clip(0, 0);
    w.studio.cursor = 9_000;
    press(&mut w, Key::H, Modifiers::NONE);
    ok(&w);
    assert_eq!(w.clips(0), [(9_000, 0, 48_000)]);
    w.studio.pick_clip(0, 0);
    w.studio.cursor = 50_000;
    press(&mut w, Key::K, Modifiers::NONE);
    assert_eq!(w.clips(0), [(2_000, 0, 48_000)]);
    Ok(())
}
#[test]
fn letters_zoom_and_show_the_selection() -> Result<()> {
    let mut w = window(24_000)?;
    let zoom = w.studio.zoom;
    press(&mut w, Key::T, Modifiers::NONE);
    press(&mut w, Key::T, Modifiers::NONE);
    assert_eq!(w.studio.zoom, zoom * 4.);
    press(&mut w, Key::R, Modifiers::NONE);
    assert_eq!(w.studio.zoom, zoom * 2.);
    w.studio.span = Some(tools::Span::over(0..=0, &(0..48_000)));
    press(&mut w, Key::W, Modifiers::NONE);
    let end = w.studio.scroll;
    press(&mut w, Key::Q, Modifiers::NONE);
    assert!(w.studio.scroll < end, "{} {end}", w.studio.scroll);
    Ok(())
}
/// Without the focus some letters have another meaning, which must not run.
#[test]
fn no_letter_does_what_it_does_without_the_focus() -> Result<()> {
    let mut w = window(9_000)?;
    let steps = w.studio.history.done();
    for key in [Key::M, Key::U, Key::N, Key::E, Key::O] {
        press(&mut w, key, Modifiers::NONE);
        assert_eq!(w.studio.history.done(), steps);
    }
    press(&mut w, Key::L, Modifiers::NONE);
    press(&mut w, Key::R, Modifiers::NONE);
    assert!(w.studio.locations.is_none() && w.studio.routes.is_none());
    assert!(w.studio.doc.as_ref().unwrap().locations.is_empty());
    // Other combinations stay what they are.
    w.studio.cursor = 9_000;
    press(&mut w, Key::E, Modifiers::COMMAND);
    assert_eq!(w.clips(0).len(), 2);
    Ok(())
}
#[test]
fn a_name_selects_its_clip() -> Result<()> {
    let mut w = window(9_000)?;
    w.studio.board.focus = Focus::Clips;
    let steps = w.studio.history.done();
    let typed = |w: &mut Window, key, text: &str| {
        let down = Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        w.frame(vec![down, Event::Text(text.into())]);
    };
    typed(&mut w, Key::T, "t");
    typed(&mut w, Key::W, "w");
    assert_eq!(w.studio.selection, Some((1, 0)));
    w.time += 5.;
    typed(&mut w, Key::O, "o");
    assert_eq!(w.studio.selection, Some((0, 0)));
    // No letter edits.
    typed(&mut w, Key::B, "b");
    assert_eq!(w.studio.history.done(), steps);
    Ok(())
}
