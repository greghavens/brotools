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
    let board = &mut w.studio.board;
    board.press_focus(Focus::Commands);
    assert_eq!(board.focus, Focus::Commands);
    board.press_focus(Focus::Commands);
    assert_eq!(board.focus, Focus::Off);
    // Going away and back ends what was typed.
    for on in [Focus::Clips, Focus::Groups] {
        board.focus_on(on);
        board.typed.0 = "2".into();
        board.press_focus(Focus::Commands);
        board.press_focus(on);
        assert_eq!(board.typed.0, "");
    }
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
    for key in [Key::U, Key::N, Key::E, Key::O] {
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
    // After a pause Space is no part of a name. It plays, every time.
    for _ in 0..2 {
        w.time += 5.;
        let word = w.studio.board.typed.0.clone();
        typed(&mut w, Key::Space, " ");
        assert!(!w.studio.board.typed.0.contains(' '), "{word}");
    }
    // Letting go of a letter takes nothing from another command.
    w.studio.span = None;
    let up = Event::Key {
        key: Key::O,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let all = Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    w.frame(vec![up, all]);
    assert!(w.studio.span.is_some());
    // No letter edits.
    typed(&mut w, Key::B, "b");
    assert_eq!(w.studio.history.done(), steps);
    Ok(())
}
#[test]
fn a_group_past_the_first_letters_has_a_number_ahead() -> Result<()> {
    let mut w = window(0)?;
    w.studio.board.focus = Focus::Groups;
    w.studio.arrange("", |d| {
        for id in [1, 27] {
            let group = brotools_engine::Group::new(id, "Some");
            d.put_group(group, &[0, 1].into(), None, true)?;
        }
        Ok(())
    })?;
    let on = |w: &Window| {
        let doc = w.studio.doc.as_ref().unwrap();
        [1, 27].map(|id| doc.group(id).unwrap().edit_on)
    };
    let was = on(&w);
    press(&mut w, Key::Num2, Modifiers::NONE);
    press(&mut w, Key::A, Modifiers::NONE);
    assert_eq!(on(&w), [was[0], !was[1]]);
    // Held on past its letter, the number counts no more.
    let down = |repeat| Event::Key {
        key: Key::Num2,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::NONE,
    };
    w.frame(vec![down(false)]);
    press(&mut w, Key::A, Modifiers::NONE);
    w.frame(vec![down(true)]);
    assert_eq!(w.studio.board.typed.0, "");
    assert_eq!(on(&w), was);
    w.frame(vec![Event::Key {
        key: Key::Num2,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    // The number counts for one letter, and not for long.
    press(&mut w, Key::A, Modifiers::NONE);
    assert_eq!(on(&w), [!was[0], was[1]]);
    press(&mut w, Key::Num2, Modifiers::NONE);
    w.time += 5.;
    press(&mut w, Key::A, Modifiers::NONE);
    assert_eq!(on(&w), was);
    Ok(())
}
#[test]
fn holding_the_key_of_all_tracks_switches_them_once() -> Result<()> {
    let mut w = window(0)?;
    w.studio.board.focus = Focus::Groups;
    let steps = w.studio.history.done();
    for repeat in [false, true, true] {
        let down = Event::Key {
            key: Key::Num1,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::SHIFT,
        };
        w.frame(vec![down, Event::Text("!".into())]);
    }
    assert_eq!(w.studio.history.done(), steps + 1);
    Ok(())
}
/// Each piece of a split keeps the ramp of the whole until it gets its own.
#[test]
fn a_fade_starts_at_the_edge_that_a_split_left() -> Result<()> {
    let mut w = window(10_000)?;
    press(&mut w, Key::D, Modifiers::NONE);
    w.studio.cursor = 20_000;
    press(&mut w, Key::B, Modifiers::NONE);
    w.studio.pick(0);
    w.studio.selection = None;
    w.studio.cursor = 30_000;
    let steps = w.studio.history.done();
    // As long as the ramp the piece came with.
    press(&mut w, Key::D, Modifiers::NONE);
    ok(&w);
    assert_eq!(w.studio.history.done(), steps + 1);
    let clips = &w.studio.doc.as_ref().unwrap().tracks[0].clips;
    let right = clips.iter().find(|c| c.start == 20_000).unwrap();
    let fades = right.fades.unwrap();
    assert_eq!((fades.first, fades.fade_in), (20_000, 10_000));
    assert!(fades.level(20_000) < 0.01 && fades.level(29_999) > 0.99);
    Ok(())
}
#[test]
fn sides_that_disagree_are_not_crossfaded() -> Result<()> {
    let mut w = window(0)?;
    let doc = w.studio.doc.as_mut().unwrap();
    for (t, starts) in [[0, 20_000], [0, 24_000]].into_iter().enumerate() {
        let track = &mut doc.tracks[t];
        track.take = Some(brotools_engine::Take {
            group: 1,
            lane: 0,
            side: t as u8 + 1,
        });
        let one = track.clips[0].clone();
        track.clips = starts
            .map(|start| brotools_engine::Clip {
                start,
                offset: start / 10,
                frames: 30_000,
                ..one.clone()
            })
            .to_vec();
    }
    w.studio.cursor = 26_000;
    let before = w.studio.doc.clone();
    let refused = w.studio.command(Command::Crossfade).unwrap_err();
    assert!(refused.to_string().contains("disagree"), "{refused}");
    assert_eq!(w.studio.doc, before);
    Ok(())
}

#[test]
fn number_keys_follow_the_preset_preference() -> Result<()> {
    let mut w = window(0)?;
    w.frame(vec![]);
    assert!(!w.studio.preferences.usual.effects_keys);
    let mut effect = brotools_engine::ClipEffects::default();
    effect.controls.insert("trim".into(), 3.);
    w.studio.preferences.effects[1] = Some(effect.clone());
    w.studio.zooming.presets[1] = 1.;
    let applied = |w: &Window| {
        w.studio.doc.as_ref().unwrap().tracks[0].clips[0]
            .props
            .effects
            .clone()
    };
    let both = Modifiers {
        ctrl: true,
        mac_cmd: true,
        command: true,
        ..Default::default()
    };
    for (focus, preferred, other) in [
        (Focus::Commands, Modifiers::NONE, Modifiers::COMMAND),
        (Focus::Clips, start::START, both),
        (Focus::Groups, start::START, both),
        (Focus::Off, start::START, both),
    ] {
        for effects in [false, true] {
            w.studio.board.focus = focus;
            w.studio.preferences.usual.effects_keys = effects;
            w.studio.pick_clip(0, 0);
            w.studio.zoom = 1.;
            let (zoom, fx) = if effects {
                (other, preferred)
            } else {
                (preferred, other)
            };
            press(&mut w, Key::Num2, zoom);
            assert!(w.studio.zoom > 1.);
            assert!(applied(&w).is_none());
            let zoomed = w.studio.zoom;
            press(&mut w, Key::Num2, fx);
            assert_eq!(applied(&w).as_deref(), Some(&effect), "{}", w.studio.status);
            assert_eq!(w.studio.zoom, zoomed);
            assert!(!w.studio.setup.open);
            w.studio.run(Action::Undo(false))?;
            assert!(applied(&w).is_none());
        }
    }
    press(&mut w, Key::Num4, start::START);
    assert!(w.studio.status.contains("empty"));
    assert!(applied(&w).is_none());
    Ok(())
}
