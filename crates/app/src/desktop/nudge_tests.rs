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
#[test]
fn both_sides_of_a_pair_are_trimmed_as_far_as_both_reach() -> Result<()> {
    let mut w = window()?;
    w.studio.arrange("", |d| {
        for (t, offset) in [(0, 5_000), (1, 6_000)] {
            let track = &mut d.tracks[t];
            track.take = Some(brotools_engine::Take {
                group: 1,
                lane: 0,
                side: t as u8 + 1,
            });
            let clip = &mut track.clips[0];
            (clip.start, clip.offset, clip.frames) = (10_000, offset, 20_000);
        }
        Ok(())
    })?;
    w.studio.pick_clip(0, 0);
    minus(&mut w, Modifiers::COMMAND);
    assert_eq!(w.clips(0), [(10_000, 5_000, 19_000)]);
    assert_eq!(w.clips(1), [(10_000, 6_000, 19_000)]);
    w.studio.nudge.set(Value::Samples(100_000));
    plus(&mut w, Modifiers::COMMAND);
    assert_eq!(w.clips(0), [(10_000, 5_000, 42_000)]);
    assert_eq!(w.clips(1), [(10_000, 6_000, 42_000)]);
    Ok(())
}
#[test]
fn a_nudge_starts_from_where_the_cursor_is_now() -> Result<()> {
    let mut w = window()?;
    w.studio.selection = None;
    w.studio.pick(1);
    w.studio.selection = None;
    w.studio.cursor = 1_000;
    plus(&mut w, NONE);
    assert_eq!(w.studio.cursor, 2_000);
    press(&mut w, Key::Enter, None, NONE);
    assert_eq!(w.studio.cursor, 0);
    plus(&mut w, NONE);
    assert_eq!(w.studio.cursor, 1_000);
    press(&mut w, Key::Home, None, NONE);
    assert_eq!(w.studio.cursor, 0);
    plus(&mut w, NONE);
    assert_eq!(w.studio.cursor, 1_000);
    // Beyond the end it stops there, and the point with it.
    w.studio.nudge.set(Value::Samples(1_000_000));
    plus(&mut w, NONE);
    let end = w.studio.end;
    assert_eq!(w.studio.cursor, end);
    assert_eq!(w.studio.span.as_ref().unwrap().range(), end..end);
    Ok(())
}
#[test]
fn a_longer_range_trims_no_other_clip() -> Result<()> {
    let mut w = window()?;
    w.studio.arrange("", |d| {
        let mut other = d.tracks[0].clips[0].clone();
        (other.start, other.offset, other.frames) = (9_500, 5_000, 1_200);
        let own = &mut d.tracks[0].clips[0];
        (own.start, own.offset, own.frames) = (11_000, 9_000, 8_000);
        d.tracks[0].clips.push(other);
        Ok(())
    })?;
    // As many steps as can be undone.
    for i in 0..130 {
        w.studio.selection = Some((1, 0));
        w.studio
            .nudge_selection(What::Clips, i % 2 == 0, Value::Samples(10));
    }
    w.studio.selection = None;
    w.studio.span = Some(tools::Span::over(0..=0, &(10_000..20_000)));
    for _ in 0..3 {
        minus(&mut w, Modifiers::ALT);
    }
    let clips = w.clips(0);
    assert!(clips.contains(&(8_000, 6_000, 11_000)), "{clips:?}");
    assert!(clips.contains(&(9_500, 5_000, 1_200)), "{clips:?}");
    // A selection of the user's own takes what lies in it.
    w.studio.span = Some(tools::Span::over(0..=0, &(7_000..20_000)));
    minus(&mut w, Modifiers::ALT);
    let clips = w.clips(0);
    assert!(clips.contains(&(8_500, 4_000, 2_200)), "{clips:?}");
    Ok(())
}
/// A change of meter alone leaves the clips and the selection as they were.
#[test]
fn a_change_of_meter_leaves_a_repeated_trim_its_clips() -> Result<()> {
    use brotools_engine::{Meter, Reach, Realign};
    for ruler_only in [true, false] {
        let mut w = window()?;
        w.studio.arrange("", |d| {
            let mut other = d.tracks[0].clips[0].clone();
            (other.start, other.offset, other.frames) = (9_500, 5_000, 1_200);
            let own = &mut d.tracks[0].clips[0];
            (own.start, own.offset, own.frames) = (11_000, 9_000, 8_000);
            d.tracks[0].clips.push(other);
            Ok(())
        })?;
        w.studio.selection = None;
        w.studio.span = Some(tools::Span::over(0..=0, &(10_000..20_000)));
        minus(&mut w, Modifiers::ALT);
        minus(&mut w, Modifiers::ALT);
        let before = w.clips(0);
        let realign = match ruler_only {
            true => Realign::Meter,
            false => Realign::Bars { samples: true },
        };
        let meter = Meter { beats: 3, unit: 4 };
        w.studio
            .command(edits::Command::Meter(1, meter, Reach::End, realign))?;
        if ruler_only {
            assert_eq!(w.clips(0), before);
            assert!(w.studio.editing.trims.is_some());
        }
        if w.clips(0) != before {
            assert!(w.studio.editing.trims.is_none());
            continue;
        }
        minus(&mut w, Modifiers::ALT);
        let clips = w.clips(0);
        assert!(clips.contains(&(8_000, 6_000, 11_000)), "{clips:?}");
        assert!(clips.contains(&(9_500, 5_000, 1_200)), "{clips:?}");
    }
    Ok(())
}
/// The lengths are exact where a tick is not, and before the first bar.
#[test]
fn notes_keep_their_length_at_any_resolution() -> Result<()> {
    let w = Window::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let mut score = brotools_engine::midi::Score::compile(&doc)?;
    let mut bars = Bars::new(&doc, &score);
    let short = Value::Note(64, Feel::Straight);
    assert_eq!(short.from(0, true, &bars), Some(1_500));
    assert_eq!(
        Value::Note(64, Feel::Triplet).from(0, true, &bars),
        Some(1_000)
    );
    // Low resolution, and a tempo that halves after one beat.
    let tempo = |tick, micros: u32| brotools_engine::midi::Event {
        tick,
        status: 255,
        meta: Some(0x51),
        data: micros.to_be_bytes()[1..].to_vec(),
    };
    let song = |start| brotools_engine::Song {
        ppq: 24,
        start,
        events: vec![tempo(0, 500_000), tempo(24, 1_000_000)],
        spread: vec![],
    };
    doc.song = Some(Box::new(song(0)));
    score = brotools_engine::midi::Score::compile(&doc)?;
    bars = Bars::new(&doc, &score);
    assert_eq!(short.from(0, true, &bars), Some(1_500));
    let quarter = Value::Note(4, Feel::Straight);
    assert_eq!(quarter.from(12_000, true, &bars), Some(48_000));
    assert_eq!(quarter.from(48_000, false, &bars), Some(12_000));
    // Ahead of the first bar the first tempo goes on.
    doc.song = Some(Box::new(song(96_000)));
    score = brotools_engine::midi::Score::compile(&doc)?;
    bars = Bars::new(&doc, &score);
    assert_eq!(quarter.from(72_000, false, &bars), Some(48_000));
    assert_eq!(quarter.from(84_000, true, &bars), Some(108_000));
    assert_eq!(quarter.from(20_000, false, &bars), None);
    assert_eq!(Value::Bars(1).from(96_000, false, &bars), Some(0));
    // So does its meter, into the bars that have another one.
    let mut own = song(96_000);
    own.events = vec![
        tempo(0, 500_000),
        brotools_engine::midi::Event {
            tick: 96,
            status: 255,
            meta: Some(0x58),
            data: vec![3, 2, 24, 8],
        },
    ];
    doc.song = Some(Box::new(own));
    score = brotools_engine::midi::Score::compile(&doc)?;
    bars = Bars::new(&doc, &score);
    assert_eq!(Value::Bars(2).from(48_000, true, &bars), Some(240_000));
    assert_eq!(Value::Bars(2).from(240_000, false, &bars), Some(48_000));
    // A tempo that begins between two samples.
    let mut own = song(0);
    own.events = vec![tempo(0, 500_000), tempo(1, 2_000_000)];
    doc.song = Some(Box::new(own));
    doc.sample_rate = 44_100;
    score = brotools_engine::midi::Score::compile(&doc)?;
    bars = Bars::new(&doc, &score);
    assert_eq!(quarter.from(0, true, &bars), Some(85_444));
    // One that ends half a sample on is rounded like the notes are.
    let mut own = song(0);
    own.events = vec![tempo(0, 500_000), tempo(10, 800_000)];
    doc.song = Some(Box::new(own));
    score = brotools_engine::midi::Score::compile(&doc)?;
    bars = Bars::new(&doc, &score);
    assert_eq!(quarter.from(0, true, &bars), Some(29_768));
    assert_eq!(score.frame_at_tick(24)?, 29_768);
    // As far as places are kept exactly.
    let mut own = song(0);
    (own.ppq, own.events) = (32_767, vec![tempo(0, 16_000_000)]);
    doc.song = Some(Box::new(own));
    doc.sample_rate = 384_000;
    score = brotools_engine::midi::Score::compile(&doc)?;
    bars = Bars::new(&doc, &score);
    let to = Value::Bars(1).from(3_981_312_000_000, true, &bars);
    assert_eq!(to, Some(3_981_336_576_000));
    Ok(())
}
/// The same range chosen again is a new selection.
#[test]
fn a_range_that_moved_away_and_back_trims_all_in_it() -> Result<()> {
    let mut w = window()?;
    w.studio.arrange("", |d| {
        let mut other = d.tracks[0].clips[0].clone();
        (other.start, other.offset, other.frames) = (9_500, 5_000, 1_200);
        let own = &mut d.tracks[0].clips[0];
        (own.start, own.offset, own.frames) = (11_000, 9_000, 8_000);
        d.tracks[0].clips.push(other);
        Ok(())
    })?;
    w.studio.selection = None;
    w.studio.span = Some(tools::Span::over(0..=0, &(10_000..20_000)));
    minus(&mut w, Modifiers::ALT);
    minus(&mut w, Modifiers::ALT);
    plus(&mut w, Modifiers::SHIFT);
    minus(&mut w, Modifiers::SHIFT);
    // It would take in the second clip now. So does a range drawn with the
    // mouse, though it ends up as the same.
    assert!(w.studio.editing.trims.is_none());
    w.studio.editing.trims = Some((w.studio.span.clone().unwrap(), vec![]));
    w.studio.drag = Some(tools::Drag::Select);
    w.studio.follow_selection();
    w.studio.drag = None;
    assert!(w.studio.editing.trims.is_none());
    minus(&mut w, Modifiers::ALT);
    let clips = w.clips(0);
    assert!(clips.contains(&(8_500, 4_000, 2_200)), "{clips:?}");
    Ok(())
}
