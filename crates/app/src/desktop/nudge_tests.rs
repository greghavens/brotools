use super::super::tools::tests::Window;
use super::*;
use egui::Event;

fn press(w: &mut Window, key: Key, physical_key: Option<Key>, modifiers: Modifiers) {
    for pressed in [true, false] {
        w.frame(vec![Event::Key {
            key,
            physical_key,
            pressed,
            repeat: false,
            modifiers,
        }]);
    }
}
fn plus(w: &mut Window, held: Modifiers) {
    press(w, Key::Plus, Some(Key::Plus), held);
}
fn minus(w: &mut Window, held: Modifiers) {
    press(w, Key::Minus, Some(Key::Minus), held);
}
/// With 1 000 samples as the value, and the first clip 10 000 in.
fn window() -> Result<Window> {
    let mut w = Window::new()?;
    w.studio.nudge.own = Some(Units::Samples);
    w.studio.nudge.set(Value::Samples(1000));
    w.studio.arrange("", |d| {
        let clip = &mut d.tracks[0].clips[0];
        (clip.start, clip.offset, clip.frames) = (10_000, 5_000, 20_000);
        Ok(())
    })?;
    w.studio.pick_clip(0, 0);
    Ok(w)
}
const NONE: Modifiers = Modifiers::NONE;

#[test]
fn a_picked_clip_moves_by_the_value() -> Result<()> {
    let mut w = window()?;
    plus(&mut w, NONE);
    plus(&mut w, NONE);
    assert_eq!(w.clips(0), [(12_000, 5_000, 20_000)]);
    minus(&mut w, NONE);
    assert_eq!(w.clips(0), [(11_000, 5_000, 20_000)]);
    assert_eq!(w.studio.selection, Some((0, 0)));
    // The letters do the same, and two of them take the next larger value.
    w.studio.board.focus = focus::Focus::Commands;
    press(&mut w, Key::Period, None, NONE);
    assert_eq!(w.clips(0)[0].0, 12_000);
    press(&mut w, Key::Comma, None, NONE);
    press(&mut w, Key::Slash, None, NONE);
    assert_eq!(w.clips(0)[0].0, 21_000);
    press(&mut w, Key::M, None, NONE);
    assert_eq!(w.clips(0)[0].0, 11_000);
    // Never ahead of the session, and then not at all.
    let steps = w.studio.history.done();
    w.studio.nudge.set(Value::Samples(100_000));
    minus(&mut w, NONE);
    assert!(w.studio.status.contains("leaves the session"));
    assert_eq!(w.studio.history.done(), steps);
    Ok(())
}
#[test]
fn only_whole_clips_move_with_a_range() -> Result<()> {
    let mut w = window()?;
    let range = |w: &Window| w.studio.span.as_ref().unwrap().range();
    // The clip of the second track reaches beyond it.
    let own = tools::Span::over(0..=1, &(8_000..32_000));
    w.studio.selection = None;
    w.studio.span = Some(own);
    plus(&mut w, NONE);
    assert_eq!(w.clips(0), [(11_000, 5_000, 20_000)]);
    assert_eq!(w.clips(1), [(0, 0, 48_000)]);
    assert_eq!(range(&w), 9_000..33_000);
    // The range alone, and each end of it.
    let steps = w.studio.history.done();
    plus(&mut w, Modifiers::SHIFT);
    assert_eq!(range(&w), 10_000..34_000);
    minus(&mut w, Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(range(&w), 9_000..34_000);
    plus(&mut w, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(range(&w), 9_000..35_000);
    assert_eq!(w.studio.history.done(), steps);
    // Without a whole clip the range moves by itself.
    w.studio.span = Some(tools::Span::over(1..=1, &(8_000..32_000)));
    plus(&mut w, NONE);
    assert_eq!(range(&w), 9_000..33_000);
    assert_eq!(w.studio.history.done(), steps);
    Ok(())
}
#[test]
fn both_ends_of_a_clip_are_trimmed_by_the_value() -> Result<()> {
    let mut w = window()?;
    plus(&mut w, Modifiers::ALT);
    assert_eq!(w.clips(0), [(11_000, 6_000, 19_000)]);
    minus(&mut w, Modifiers::ALT);
    minus(&mut w, Modifiers::ALT);
    assert_eq!(w.clips(0), [(9_000, 4_000, 21_000)]);
    minus(&mut w, Modifiers::COMMAND);
    assert_eq!(w.clips(0), [(9_000, 4_000, 20_000)]);
    plus(&mut w, Modifiers::COMMAND);
    plus(&mut w, Modifiers::COMMAND);
    assert_eq!(w.clips(0), [(9_000, 4_000, 22_000)]);
    // No further than the recording goes.
    w.studio.nudge.set(Value::Samples(100_000));
    plus(&mut w, Modifiers::COMMAND);
    assert_eq!(w.clips(0), [(9_000, 4_000, 44_000)]);
    // A range keeps hold of the clip it trims.
    w.studio.nudge.set(Value::Samples(1000));
    w.studio.selection = None;
    w.studio.span = Some(tools::Span::over(0..=0, &(9_000..53_000)));
    minus(&mut w, Modifiers::ALT);
    minus(&mut w, Modifiers::ALT);
    assert_eq!(w.clips(0), [(7_000, 2_000, 46_000)]);
    Ok(())
}
#[test]
fn the_plus_of_the_letters_is_another_key() -> Result<()> {
    let mut w = window()?;
    press(&mut w, Key::Plus, Some(Key::Equals), Modifiers::SHIFT);
    assert_eq!(w.clips(0)[0].0, 10_000);
    assert_eq!(w.studio.selection, Some((0, 0)));
    Ok(())
}
#[test]
fn the_value_steps_through_its_menu() -> Result<()> {
    let mut w = window()?;
    let far = Modifiers::COMMAND | Modifiers::ALT;
    plus(&mut w, far);
    assert_eq!(w.studio.nudge_value(), Value::Samples(10_000));
    plus(&mut w, far);
    assert_eq!(w.studio.nudge_value(), Value::Samples(10_000));
    for _ in 0..9 {
        minus(&mut w, far);
    }
    assert_eq!(w.studio.nudge_value(), Value::Samples(1));
    // It is the main scale's again, with the value that scale had.
    w.studio.nudge.own = None;
    w.studio.units = Units::Bars;
    assert_eq!(w.studio.nudge_value(), Value::Note(4, Feel::Straight));
    minus(&mut w, far);
    assert_eq!(w.studio.nudge_value(), Value::Note(8, Feel::Straight));
    let code = Timecode::default();
    assert_eq!(Value::Samples(7).larger(code), Value::Samples(10));
    let note = Value::Note(2, Feel::Dotted);
    assert_eq!(note.larger(code), Value::Bars(1));
    Ok(())
}
/// Later and earlier again is the same place, on each scale.
#[test]
fn a_nudge_back_undoes_a_nudge() -> Result<()> {
    let w = Window::new()?;
    let doc = w.studio.doc.as_ref().unwrap();
    let bars = Bars::new(doc, &w.studio.score);
    let from = |v: Value, at, later| v.from(at, later, &bars);
    // A quarter lasts half a second without a tempo.
    let quarter = Value::Note(4, Feel::Straight);
    assert_eq!(from(quarter, 1_234, true), Some(25_234));
    assert_eq!(from(Value::Note(4, Feel::Dotted), 0, true), Some(36_000));
    assert_eq!(from(Value::Note(4, Feel::Triplet), 0, true), Some(16_000));
    assert_eq!(from(Value::Bars(2), 0, true), Some(192_000));
    assert_eq!(from(Value::Bars(1), 95_000, false), None);
    assert_eq!(from(Value::Millis(1), 0, true), Some(48));
    for units in Units::ALL {
        for value in values(units.0, doc.timecode, Feel::Straight) {
            for at in [800_000, 812_345] {
                let on = from(value, at, true).unwrap();
                assert!(on > at);
                let back = from(value, on, false).unwrap();
                assert!(back.abs_diff(at) <= 1, "{value:?} {at} {on} {back}");
            }
        }
    }
    Ok(())
}
