use super::super::tools::tests::Window as Shown;
use super::*;
use brotools_engine::{
    Track,
    midi::{Event, MidiTrack},
};
use egui::Modifiers;

/// Two audio tracks, then two empty MIDI tracks at 120 BPM.
fn window() -> Result<Shown> {
    let mut w = Shown::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    for name in ["Keys", "Bass"] {
        let mut track = Track::auxiliary(name.into());
        track.routing.auxiliary = false;
        let end = Event {
            tick: 0,
            status: 0xff,
            meta: Some(0x2f),
            data: vec![],
            was: None,
        };
        track.midi = Some(MidiTrack {
            patch: Default::default(),
            format: 1,
            ppq: 480,
            events: vec![end].into(),
        });
        doc.tracks.push(track);
    }
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    w.studio.open_midi_ops(Some(midi_ops::Page::Step));
    w.frame(vec![]);
    w.studio.editing.steps.on = true;
    Ok(w)
}
fn play(w: &mut Shown, all: &[&[u8]]) {
    let new = |b: &&[u8]| Message::new("Keys", Instant::now(), b).unwrap();
    w.studio.editing.steps.hear(all.iter().map(new).collect());
    w.frame(vec![]);
}
fn strike(w: &mut Shown, key: u8) {
    play(w, &[&[0x90, key, 100], &[0x80, key, 0]]);
}
fn hit(w: &mut Shown, key: Key) {
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    w.frame(vec![event(true)]);
    w.frame(vec![event(false)]);
}
/// Tick, key, velocity and length.
fn notes(w: &Shown, track: usize) -> Vec<(u64, u8, u8, u64)> {
    let doc = w.studio.doc.as_ref().unwrap();
    let all = w.studio.score.notes[track].iter();
    let all = all.map(|n| roll::read(doc, &w.studio.score, (track, n.on)).unwrap());
    all.map(|n| (n.tick, n.key, n.velocity, n.length)).collect()
}

#[test]
fn chords_are_entered_step_by_step() -> Result<()> {
    let mut virtual_keys = window()?;
    virtual_keys.studio.inputs.keyboard.open = true;
    let ctx = egui::Context::default();
    for pressed in [true, false] {
        let event = egui::Event::Key {
            key: Key::T,
            physical_key: Some(Key::T),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let _ = ctx.run(
            egui::RawInput {
                events: vec![event],
                ..Default::default()
            },
            |ctx| virtual_keys.studio.inputs.perform(ctx, true),
        );
        let played = virtual_keys.studio.inputs.hear();
        virtual_keys.studio.editing.steps.hear(played);
        virtual_keys.frame(vec![]);
    }
    assert_eq!(notes(&virtual_keys, 2), [(0, 66, 100, 240)]);
    let mut w = window()?;
    play(&mut w, &[&[0x90, 60, 90], &[0x90, 64, 70]]);
    assert!(notes(&w, 2).is_empty(), "they are still held");
    play(&mut w, &[&[0x90, 60, 0], &[0x80, 64, 0]]);
    assert_eq!(notes(&w, 2), [(0, 60, 90, 240), (0, 64, 70, 240)]);
    assert_eq!(w.studio.cursor, 12_000);
    let steps = &mut w.studio.editing.steps;
    (steps.note, steps.length, steps.fixed, steps.velocity) = (4, 50, true, 33);
    strike(&mut w, 62);
    assert_eq!(notes(&w, 2)[2], (240, 62, 33, 240));
    assert_eq!(w.studio.cursor, 36_000);
    // One step of history for a chord.
    w.studio.action(Action::Undo(false));
    assert_eq!(notes(&w, 2).len(), 2);
    w.studio.action(Action::Undo(false));
    assert!(notes(&w, 2).is_empty() && notes(&w, 3).is_empty());
    Ok(())
}
#[test]
fn steps_go_on_from_the_cursor_and_on_the_chosen_track() -> Result<()> {
    let mut w = window()?;
    strike(&mut w, 60);
    w.studio.action(Action::Seek(48_000));
    strike(&mut w, 61);
    let ids = w.studio.surfaces.ids.clone();
    w.studio.editing.steps.to = Some(ids[3]);
    strike(&mut w, 40);
    assert_eq!(notes(&w, 2), [(0, 60, 100, 240), (960, 61, 100, 240)]);
    assert_eq!(notes(&w, 3), [(1_200, 40, 100, 240)]);
    Ok(())
}
#[test]
fn a_step_can_be_undone_and_redone() -> Result<()> {
    let mut w = window()?;
    w.studio.editing.steps.keypad = true;
    strike(&mut w, 60);
    hit(&mut w, Key::Enter);
    strike(&mut w, 62);
    let both = notes(&w, 2);
    assert_eq!(both, [(0, 60, 100, 240), (480, 62, 100, 240)]);
    hit(&mut w, Key::Num0);
    assert_eq!((notes(&w, 2).len(), w.studio.cursor), (1, 24_000));
    hit(&mut w, Key::Num0);
    assert_eq!((notes(&w, 2).len(), w.studio.cursor), (1, 12_000));
    for _ in 0..2 {
        w.studio.step_press(Press::Redo)?;
    }
    assert_eq!((notes(&w, 2), w.studio.cursor), (both, 36_000));
    // Taken back by Undo already, so only the place goes back.
    w.studio.action(Action::Undo(false));
    w.studio.step_press(Press::Undo)?;
    assert_eq!((notes(&w, 2).len(), w.studio.cursor), (1, 24_000));
    Ok(())
}
#[test]
fn the_keypad_changes_a_held_note() -> Result<()> {
    let mut w = window()?;
    w.studio.editing.steps.keypad = true;
    play(&mut w, &[&[0x90, 60, 100]]);
    hit(&mut w, Key::Num4);
    hit(&mut w, Key::Enter);
    hit(&mut w, Key::Num6);
    hit(&mut w, Key::Period);
    hit(&mut w, Key::Enter);
    hit(&mut w, Key::Enter);
    hit(&mut w, Key::Num0);
    play(&mut w, &[&[0x80, 60, 0]]);
    assert_eq!(notes(&w, 2), [(0, 60, 100, 240 + 480 + 180)]);
    hit(&mut w, Key::Num3);
    assert!(w.studio.editing.steps.tuplet.0);
    // Without the switch the keys belong to the rest of the window.
    w.studio.editing.steps.keypad = false;
    hit(&mut w, Key::Num1);
    assert_eq!(w.studio.editing.steps.note, 16);
    Ok(())
}
#[test]
fn a_held_enter_goes_on_stepping() -> Result<()> {
    let mut w = window()?;
    super::super::prepare(&w.ctx);
    w.studio.editing.steps.keypad = true;
    let from = w.studio.cursor;
    let down = || egui::Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    w.frame(vec![down()]);
    let step = w.studio.cursor - from;
    assert!(step > 0);
    w.frame(vec![down()]);
    w.frame(vec![down()]);
    assert_eq!(w.studio.cursor, from + 3 * step);
    Ok(())
}
#[test]
fn a_pad_can_trigger_the_buttons() -> Result<()> {
    let mut w = window()?;
    w.studio.editing.steps.learning = Some((1, None));
    play(&mut w, &[&[0x99, 36, 80], &[0x89, 36, 0]]);
    assert_eq!(
        w.studio.editing.steps.triggers[1], None,
        "not confirmed yet"
    );
    hit(&mut w, Key::Enter);
    w.studio.editing.steps.learning = Some((0, None));
    play(&mut w, &[&[0xb0, 20, 127]]);
    hit(&mut w, Key::Enter);
    assert!(notes(&w, 2).is_empty());
    strike(&mut w, 60);
    play(&mut w, &[&[0x99, 36, 5], &[0x89, 36, 0]]);
    assert_eq!(w.studio.cursor, 24_000);
    // Only its extreme value counts.
    play(&mut w, &[&[0xb0, 20, 64]]);
    assert_eq!(w.studio.cursor, 24_000);
    play(&mut w, &[&[0xb0, 20, 127]]);
    play(&mut w, &[&[0xb0, 20, 127]]);
    assert!(notes(&w, 2).is_empty() && w.studio.cursor == 0);
    w.studio.editing.steps.learning = Some((0, None));
    hit(&mut w, Key::Backspace);
    assert_eq!(w.studio.editing.steps.triggers[0], None);
    Ok(())
}
#[test]
fn nothing_is_entered_unless_it_is_enabled_and_shown() -> Result<()> {
    let mut w = window()?;
    w.studio.editing.steps.on = false;
    strike(&mut w, 60);
    w.studio.editing.steps.on = true;
    play(&mut w, &[&[0x90, 60, 100]]);
    assert!(w.studio.editing.steps.holds());
    w.studio.editing.midi_ops.page = midi_ops::Page::Transpose;
    play(&mut w, &[&[0x80, 60, 0], &[0x90, 61, 100]]);
    assert!(!w.studio.editing.steps.holds());
    w.studio.editing.midi_ops.open = false;
    strike(&mut w, 62);
    assert!(notes(&w, 2).is_empty());
    Ok(())
}
#[test]
fn a_key_let_go_at_any_time_is_not_held() -> Result<()> {
    let mut w = window()?;
    play(&mut w, &[&[0x90, 60, 100]]);
    w.studio.editing.steps.learning = Some((0, None));
    play(&mut w, &[&[0x80, 60, 0]]);
    assert_eq!(
        (notes(&w, 2).len(), w.studio.editing.steps.holds()),
        (1, false)
    );
    hit(&mut w, Key::Escape);
    // Switched off, or behind a dialog, nobody knows what is still down.
    play(&mut w, &[&[0x90, 62, 100]]);
    w.studio.editing.steps.on = false;
    w.frame(vec![]);
    assert!(!w.studio.editing.steps.holds());
    w.studio.editing.steps.on = true;
    play(&mut w, &[&[0x90, 64, 100]]);
    assert!(w.studio.editing.steps.holds());
    w.studio.editing.steps.hear(vec![]);
    w.studio.editing.steps.hear(vec![]);
    assert!(!w.studio.editing.steps.holds());
    assert_eq!(notes(&w, 2).len(), 1);
    Ok(())
}
#[test]
fn a_step_that_cannot_be_written_is_not_taken() -> Result<()> {
    let mut w = window()?;
    w.studio.editing.steps.note = 2;
    strike(&mut w, 60);
    // Inside another of its key it could not be told apart.
    w.studio.action(Action::Seek(12_000));
    w.studio.editing.steps.note = 8;
    strike(&mut w, 60);
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert_eq!((notes(&w, 2).len(), w.studio.cursor), (1, 12_000));
    strike(&mut w, 61);
    assert_eq!(notes(&w, 2)[1], (240, 61, 100, 240));
    Ok(())
}
/// Plays to nowhere. No device is opened.
fn silent(w: &mut Shown) {
    w.studio.ears.ports = Some(hear::Ports {
        output: Box::new(|_| Ok(Out::prepare("one".into(), 2, 0).0)),
        input: Box::new(|_, _, _| Err("no input".into())),
    });
}
fn draw(w: &mut Shown, track: usize, tick: u64, key: u8) {
    let new = NoteEdit {
        channel: 0,
        key,
        velocity: 100,
        tick,
        length: 240,
    };
    let edits = vec![(track, (None, Some(new)))];
    let done = w.studio.edit_midi(|doc| midi_edit::write(doc, edits));
    done.unwrap();
}
fn undo_step(w: &mut Shown) {
    w.studio.step_press(Press::Undo).unwrap();
    w.frame(vec![]);
}

#[test]
fn undo_step_leaves_notes_of_others_alone() -> Result<()> {
    let mut w = window()?;
    strike(&mut w, 60);
    w.studio.action(Action::Undo(false));
    // The same in every respect, but drawn.
    draw(&mut w, 2, 0, 60);
    undo_step(&mut w);
    assert_eq!((notes(&w, 2).len(), w.studio.cursor), (1, 0));
    // Other edits do not take away what is ours.
    let mut w = window()?;
    strike(&mut w, 60);
    draw(&mut w, 2, 960, 72);
    draw(&mut w, 3, 0, 60);
    undo_step(&mut w);
    assert_eq!(notes(&w, 2), [(960, 72, 100, 240)]);
    assert_eq!(notes(&w, 3).len(), 1);
    Ok(())
}
#[test]
fn nothing_is_entered_during_playback() -> Result<()> {
    let mut w = window()?;
    silent(&mut w);
    strike(&mut w, 60);
    w.studio.action(Action::Seek(0));
    play(&mut w, &[&[0x90, 64, 100]]);
    w.studio.run(Action::Play)?;
    assert!(!w.studio.stopped());
    play(&mut w, &[&[0x80, 64, 0]]);
    strike(&mut w, 65);
    assert!(w.studio.status.contains("stop playback"));
    w.studio.editing.steps.keypad = true;
    hit(&mut w, Key::Num0);
    assert!(!w.studio.stopped(), "it plays on");
    w.studio.end_playback("Stopped");
    w.frame(vec![]);
    assert_eq!(notes(&w, 2).len(), 1);
    strike(&mut w, 65);
    assert_eq!(notes(&w, 2).len(), 2);
    Ok(())
}
#[test]
fn a_value_that_cannot_be_read_ends_the_chord() -> Result<()> {
    let mut w = window()?;
    play(&mut w, &[&[0x90, 60, 100]]);
    let new = Message::new("Keys", Instant::now(), &[0x80, 60, 0]).unwrap();
    w.studio.editing.steps.hear(vec![new]);
    let ctx = w.ctx.clone();
    w.studio.step_input(&ctx, None, true);
    assert!(!w.studio.editing.steps.holds());
    w.frame(vec![]);
    assert!(notes(&w, 2).is_empty() && w.studio.cursor == 0);
    Ok(())
}
#[test]
fn a_step_can_go_past_the_end() -> Result<()> {
    let mut w = window()?;
    // The music ends at one second, in the middle of the last step.
    w.studio.action(Action::Seek(36_000));
    w.studio.editing.steps.note = 2;
    w.studio.editing.steps.length = 50;
    for (key, tick) in [(60, 720), (62, 1_680)] {
        strike(&mut w, key);
        assert_eq!(notes(&w, 2).last(), Some(&(tick, key, 100, 480)));
    }
    assert_eq!(w.studio.cursor, 36_000 + 96_000);
    w.studio.step_press(Press::Next)?;
    w.frame(vec![]);
    assert_eq!(w.studio.cursor, 36_000 + 144_000);
    strike(&mut w, 64);
    assert_eq!(notes(&w, 2)[2].0, 720 + 3 * 960);
    Ok(())
}
#[test]
fn another_place_begins_a_new_history() -> Result<()> {
    for track in [false, true] {
        let mut w = window()?;
        strike(&mut w, 60);
        match track {
            true => w.studio.editing.steps.to = Some(w.studio.surfaces.ids[3]),
            false => w.studio.action(Action::Seek(24_000)),
        }
        let at = w.studio.cursor;
        w.frame(vec![]);
        w.studio.editing.steps.keypad = true;
        hit(&mut w, Key::Num0);
        assert_eq!((notes(&w, 2).len(), w.studio.cursor), (1, at));
    }
    Ok(())
}
#[test]
fn pressure_on_a_key_is_a_trigger() -> Result<()> {
    let mut w = window()?;
    for pressure in [&[0xa0, 60, 64][..], &[0xd0, 64]] {
        w.studio.editing.steps.learning = Some((1, None));
        play(&mut w, &[pressure]);
        hit(&mut w, Key::Enter);
        let learned = w.studio.editing.steps.triggers[1].clone().unwrap();
        assert_eq!(learned, pressure);
        assert!(told(&learned).to_lowercase().contains("pressure 64"));
        let at = w.studio.cursor;
        play(&mut w, &[pressure]);
        assert_eq!(w.studio.cursor, at + 12_000);
    }
    Ok(())
}
#[test]
fn closing_the_window_enters_nothing() -> Result<()> {
    let mut w = window()?;
    play(&mut w, &[&[0x90, 60, 100]]);
    let id = egui::Id::new("MIDI Operations");
    let area = w.ctx.memory(|m| m.area_rect(id)).unwrap();
    let cross = area.right_top() + vec2(-15., 16.);
    let button = |pressed| egui::Event::PointerButton {
        pos: cross,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    w.frame(vec![egui::Event::PointerMoved(cross)]);
    let new = Message::new("Keys", Instant::now(), &[0x80, 60, 0]).unwrap();
    // The note is still held when the frame begins that closes the window.
    w.studio.editing.steps.hear(vec![new]);
    w.frame(vec![button(true), button(false)]);
    assert!(!w.studio.editing.midi_ops.open, "missed the button");
    assert!(notes(&w, 2).is_empty() && w.studio.cursor == 0);
    Ok(())
}
#[test]
fn a_jump_through_the_history_ends_what_is_ours() -> Result<()> {
    let mut w = window()?;
    draw(&mut w, 2, 0, 60);
    let on = w.studio.score.notes[2][0].on;
    let gone = vec![(2, (Some(on), None))];
    w.studio.edit_midi(|doc| midi_edit::write(doc, gone))?;
    strike(&mut w, 60);
    // Back to the one that was drawn, over a time without any.
    w.studio.travel(1)?;
    w.studio.action(Action::Seek(12_000));
    w.frame(vec![]);
    assert_eq!(notes(&w, 2).len(), 1);
    undo_step(&mut w);
    assert_eq!(notes(&w, 2).len(), 1);
    Ok(())
}
#[test]
fn notes_that_begin_alike_are_nobodys() -> Result<()> {
    let mut w = window()?;
    draw(&mut w, 2, 0, 60);
    w.studio.editing.steps.note = 2;
    strike(&mut w, 60);
    assert_eq!(notes(&w, 2).len(), 2, "{}", w.studio.status);
    assert!(w.studio.editing.steps.walk.as_ref().unwrap().own.is_empty());
    // The same if the other one comes later.
    let mut w = window()?;
    w.studio.editing.steps.note = 16;
    strike(&mut w, 60);
    let own = |w: &Shown| w.studio.editing.steps.walk.as_ref().unwrap().own.len();
    assert_eq!(own(&w), 1);
    draw(&mut w, 2, 0, 60);
    assert_eq!((notes(&w, 2).len(), own(&w)), (2, 0));
    Ok(())
}
#[test]
fn a_rest_past_the_end_makes_the_session_longer() -> Result<()> {
    let mut w = window()?;
    silent(&mut w);
    let music = w.studio.end;
    w.studio.run(Action::Play)?;
    w.studio.run(Action::Pause)?;
    assert!(w.studio.paused && w.studio.playback.is_some());
    w.studio.action(Action::Seek(music - 100));
    let ctx = w.ctx.clone();
    w.studio.poll_playback(&ctx);
    w.studio.cursor = music - 100;
    let least = |w: &Shown| w.studio.doc.as_ref().unwrap().minimum_frames;
    for _ in 0..2 {
        w.studio.step_press(Press::Next)?;
        w.studio.poll_playback(&ctx);
        w.frame(vec![]);
    }
    assert!(w.studio.playback.is_none());
    let at = w.studio.cursor;
    assert!(at > music + 20_000, "{at}");
    assert_eq!((w.studio.end, least(&w)), (at, Some(at)));
    // All of it can be played, also as a loop.
    w.studio.cycle = Default::default();
    w.studio.cycle.resize(at);
    w.studio.cycle.enabled = true;
    w.studio.action(Action::Seek(music));
    w.studio.run(Action::Play)?;
    assert!(w.studio.playback.is_some(), "{}", w.studio.status);
    w.studio.end_playback("Stopped");
    w.studio.cycle.enabled = false;
    w.studio.action(Action::Seek(at));
    // Undo takes them back.
    w.studio.run(Action::Undo(false))?;
    w.studio.run(Action::Undo(false))?;
    assert_eq!(w.studio.end, music);
    Ok(())
}
#[test]
fn a_rest_moves_a_pause_along() -> Result<()> {
    for lent in [false, true] {
        let mut w = window()?;
        silent(&mut w);
        w.studio.run(Action::Play)?;
        w.studio.run(Action::Pause)?;
        if lent {
            w.studio.lend_output();
        }
        let end = w.studio.end;
        w.studio.step_press(Press::Next)?;
        let at = w.studio.cursor;
        assert!(at > 0 && w.studio.end == end, "{lent}");
        assert!(w.studio.aside && w.studio.playback.is_none(), "{lent}");
        w.studio.run(Action::Stop)?;
        assert_eq!(w.studio.cursor, at);
    }
    Ok(())
}
#[test]
fn a_note_and_the_rest_of_its_step_are_one_edit() -> Result<()> {
    let mut w = window()?;
    let music = w.studio.end;
    let before = w.studio.doc.clone().unwrap();
    w.studio.editing.steps.length = 50;
    w.studio.action(Action::Seek(music));
    let done = w.studio.history.done();
    strike(&mut w, 60);
    assert_eq!(notes(&w, 2).len(), 1, "{}", w.studio.status);
    assert_eq!(w.studio.history.done(), done + 1);
    let long = w.studio.end;
    assert!(long > music && w.studio.cursor == long);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(
        (w.studio.doc.as_ref(), w.studio.end),
        (Some(&before), music)
    );
    w.studio.run(Action::Undo(true))?;
    assert_eq!(w.studio.end, long);
    // Longer notes need no such help.
    w.studio.editing.steps.length = 100;
    w.studio.action(Action::Seek(long));
    strike(&mut w, 62);
    w.studio.step_press(Press::Next)?;
    strike(&mut w, 64);
    let doc = w.studio.doc.as_ref().unwrap();
    // The rest between them had to be added, the last note did not.
    assert!(doc.minimum_frames.is_some_and(|n| n < w.studio.end));
    assert_eq!(w.studio.end, w.studio.cursor);
    Ok(())
}
fn at_least(w: &mut Shown, frames: Option<u64>) -> Result<()> {
    let mut doc = w.studio.doc.clone().unwrap();
    doc.minimum_frames = frames;
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)
}
#[test]
fn undoing_a_rest_takes_a_selection_in_it_along() -> Result<()> {
    let mut w = window()?;
    let music = w.studio.end;
    w.studio.action(Action::Seek(music));
    w.frame(vec![]);
    w.studio.step_press(Press::Next)?;
    w.frame(vec![]);
    let long = w.studio.end;
    w.studio.span = Some(tools::Span::over(0..=0, &(music + 1_000..long)));
    w.studio.picked();
    w.frame(vec![]);
    w.studio.run(Action::Undo(false))?;
    w.frame(vec![]);
    assert_eq!((w.studio.end, w.studio.cursor), (music, music));
    assert!(w.studio.span.is_none());
    w.studio.run(Action::Undo(true))?;
    assert_eq!((w.studio.end, w.studio.cursor), (long, long));
    Ok(())
}
#[test]
fn no_step_makes_the_session_shorter() -> Result<()> {
    let mut w = window()?;
    let music = w.studio.end;
    let least = |w: &Shown| w.studio.doc.as_ref().unwrap().minimum_frames;
    w.studio.action(Action::Seek(music));
    w.studio.step_press(Press::Next)?;
    let long = w.studio.end;
    w.studio.step_press(Press::Undo)?;
    assert_eq!((w.studio.cursor, w.studio.end), (music, long));
    // Another edit asks for the same length. It keeps that.
    at_least(&mut w, None)?;
    at_least(&mut w, Some(long))?;
    w.studio.cursor = music;
    for press in [Press::Redo, Press::Undo] {
        w.studio.step_press(press)?;
        assert_eq!(least(&w), Some(long));
    }
    Ok(())
}
#[test]
fn a_step_that_fails_leaves_a_pause_alone() -> Result<()> {
    let mut w = window()?;
    silent(&mut w);
    w.studio.editing.steps.note = 2;
    strike(&mut w, 60);
    w.studio.action(Action::Seek(12_000));
    w.studio.run(Action::Play)?;
    w.studio.run(Action::Pause)?;
    let ctx = w.ctx.clone();
    w.studio.poll_playback(&ctx);
    w.studio.cursor = 12_000;
    w.studio.editing.steps.note = 8;
    let (end, done) = (w.studio.end, w.studio.history.done());
    strike(&mut w, 60);
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert!(w.studio.paused && w.studio.playback.is_some());
    assert_eq!((w.studio.end, w.studio.history.done()), (end, done));
    Ok(())
}
#[test]
fn steps_go_back_to_the_very_frame() -> Result<()> {
    let mut w = window()?;
    // Closer to the tick behind it.
    let end = w.studio.end + 99;
    at_least(&mut w, Some(end))?;
    let before = w.studio.doc.clone();
    w.studio.action(Action::Seek(end));
    w.studio.step_press(Press::Next)?;
    assert!(w.studio.end > end + 1_000);
    w.studio.step_press(Press::Undo)?;
    assert_eq!(w.studio.cursor, end);
    w.studio.run(Action::Undo(false))?;
    assert!(w.studio.doc == before);
    Ok(())
}
#[test]
fn a_new_destination_counts_at_once() -> Result<()> {
    for held in [false, true] {
        let mut w = window()?;
        strike(&mut w, 60);
        if held {
            play(&mut w, &[&[0x90, 64, 100]]);
        }
        w.studio.editing.steps.triggers[0] = Some(vec![0xb0, 20, 127]);
        let bytes = [[0xb0, 20, 127], [0x80, 64, 0]];
        let new = bytes.map(|b| Message::new("Keys", Instant::now(), &b).unwrap());
        w.studio
            .editing
            .steps
            .hear(new[usize::from(held)..][..1].to_vec());
        // As the list does while the page is drawn.
        w.studio.editing.steps.to = Some(w.studio.surfaces.ids[3]);
        let ctx = w.ctx.clone();
        w.studio.step_input(&ctx, None, false);
        assert_eq!((notes(&w, 2).len(), notes(&w, 3).len()), (1, 0));
        assert!(!w.studio.editing.steps.holds());
    }
    Ok(())
}
#[test]
fn a_wait_for_a_note_forgets_the_keys_that_are_down() -> Result<()> {
    let mut w = window()?;
    play(&mut w, &[&[0x90, 60, 90]]);
    w.studio.doc.as_mut().unwrap().tracks[0].input = Some(brotools_engine::Input {
        first: 0,
        stereo: false,
    });
    w.studio.arm(0, arm::Press::Record(arm::Reach::One));
    w.studio.inputs.pretend("Keys");
    w.studio.begin_wait(true)?;
    w.studio.run(Action::Stop)?;
    assert!(!w.studio.waiting());
    // Its end was heard by the wait alone.
    strike(&mut w, 62);
    assert_eq!(notes(&w, 2), [(0, 62, 100, 240)]);
    // One that was struck before the wait, but is only heard now.
    let at = |bytes: &[u8]| Message::new("Keys", Instant::now(), bytes).unwrap();
    let down = at(&[0x90, 64, 90]);
    w.studio.begin_wait(true)?;
    let up = at(&[0x80, 64, 0]);
    w.studio.run(Action::Stop)?;
    let [_, rest] = w.studio.part_played(vec![down, up]);
    w.studio.editing.steps.hear(rest);
    w.frame(vec![]);
    assert!(!w.studio.editing.steps.holds());
    strike(&mut w, 65);
    assert_eq!(notes(&w, 2).len(), 2);
    // A pad that undoes a step does so, although a key is down with it and
    // neither of them goes up before the wait.
    w.studio.editing.steps.triggers[0] = Some(vec![0x99, 36]);
    let both = vec![at(&[0x99, 36, 90]), at(&[0x90, 67, 90])];
    w.studio.begin_wait(true)?;
    w.studio.run(Action::Stop)?;
    let [_, rest] = w.studio.part_played(both);
    w.studio.editing.steps.hear(rest);
    w.frame(vec![]);
    assert_eq!(notes(&w, 2).len(), 1);
    // It may have gone up before the wait and only be late.
    assert!(w.studio.editing.steps.holds());
    // Struck after it, a key is whole in the same batch.
    let old = at(&[0x90, 70, 90]);
    w.studio.begin_wait(true)?;
    w.studio.run(Action::Stop)?;
    let new = [at(&[0x90, 71, 90]), at(&[0x80, 71, 0])];
    let [_, rest] = w.studio.part_played([&[old][..], &new].concat());
    w.studio.editing.steps.hear(rest);
    w.frame(vec![]);
    let keys = notes(&w, 2).iter().map(|n| n.1).collect::<Vec<_>>();
    assert_eq!(keys, [62, 71]);
    // One that is held for longer after it is not cut by it.
    for bytes in [[0x90, 72, 90], [0x80, 72, 0]] {
        let [_, rest] = w.studio.part_played(vec![at(&bytes)]);
        w.studio.editing.steps.hear(rest);
        w.frame(vec![]);
    }
    assert_eq!(notes(&w, 2).len(), 3);
    Ok(())
}
/// What the window hears in one frame.
fn hears(w: &mut Shown, played: Vec<Message>) {
    let [_, rest] = w.studio.part_played(played);
    w.studio.editing.steps.hear(rest);
    w.frame(vec![]);
}
#[test]
fn a_note_from_before_a_wait_is_whole_and_one_from_within_it_is_lost() -> Result<()> {
    let at = |bytes: &[u8]| Message::new("Keys", Instant::now(), bytes).unwrap();
    // The key goes up before the wait and is heard after it began, in the same
    // frame as the key that went down, in one of its own, or after a Stop.
    for (alone, stop) in [(false, false), (true, false), (true, true)] {
        let mut w = window()?;
        w.studio.doc.as_mut().unwrap().tracks[0].input = Some(brotools_engine::Input {
            first: 0,
            stereo: false,
        });
        w.studio.arm(0, arm::Press::Record(arm::Reach::One));
        w.studio.inputs.pretend("Keys");
        let (down, up) = (at(&[0x90, 60, 90]), at(&[0x80, 60, 0]));
        if alone {
            hears(&mut w, vec![down.clone()]);
        }
        w.studio.begin_wait(true)?;
        if stop {
            w.studio.run(Action::Stop)?;
        }
        hears(&mut w, if alone { vec![up] } else { vec![down, up] });
        assert_eq!(notes(&w, 2).len(), 1, "{alone} {stop}");
        assert!(!w.studio.editing.steps.holds());
        // A key that is still down as a wait begins is dropped once anything
        // later is heard, even if the wait keeps that.
        hears(&mut w, vec![at(&[0x90, 62, 90])]);
        if !stop {
            assert!(!w.studio.editing.steps.holds());
        } else {
            w.studio.begin_wait(true)?;
            hears(&mut w, vec![]);
            assert!(w.studio.editing.steps.holds());
            hears(&mut w, vec![at(&[0x80, 62, 0])]);
            assert!(!w.studio.editing.steps.holds());
        }
        let late = [at(&[0x90, 64, 90]), at(&[0x80, 64, 0])];
        w.studio.run(Action::Stop)?;
        // However late, and whatever came in between, that was not for it.
        std::thread::sleep(Duration::from_millis(1100));
        hears(&mut w, vec![]);
        hears(&mut w, vec![late[0].clone()]);
        hears(&mut w, vec![late[1].clone()]);
        assert_eq!(notes(&w, 2).len(), 1);
        strike(&mut w, 65);
        assert_eq!(notes(&w, 2).len(), 2);
    }
    Ok(())
}
#[test]
fn a_key_from_before_a_wait_never_joins_a_later_chord() -> Result<()> {
    let at = |bytes: &[u8]| Message::new("Keys", Instant::now(), bytes).unwrap();
    let mut w = window()?;
    w.studio.doc.as_mut().unwrap().tracks[0].input = Some(brotools_engine::Input {
        first: 0,
        stereo: false,
    });
    w.studio.arm(0, arm::Press::Record(arm::Reach::One));
    w.studio.inputs.pretend("Keys");
    let old = at(&[0x90, 60, 90]);
    let gone = at(&[0x80, 64, 0]);
    w.studio.begin_wait(true)?;
    w.studio.run(Action::Stop)?;
    hears(&mut w, vec![at(&[0x90, 64, 90])]);
    // Another keyboard was slower.
    hears(&mut w, vec![old, gone]);
    assert!(w.studio.editing.steps.holds());
    hears(&mut w, vec![at(&[0x80, 64, 0])]);
    let keys = notes(&w, 2).iter().map(|n| n.1).collect::<Vec<_>>();
    assert_eq!(keys, [64]);
    // A button counts as later too.
    hears(&mut w, vec![at(&[0x90, 67, 90])]);
    w.studio.begin_wait(true)?;
    w.studio.run(Action::Stop)?;
    w.studio.step_input(&w.ctx.clone(), Some(0), false);
    assert!(!w.studio.editing.steps.holds());
    assert!(notes(&w, 2).is_empty());
    Ok(())
}
#[test]
fn a_button_comes_after_the_note_from_before_the_wait() -> Result<()> {
    let at = |bytes: &[u8]| Message::new("Keys", Instant::now(), bytes).unwrap();
    // Whether the key went up before the wait, and both halves come with it.
    for (up, together) in [(true, false), (true, true), (false, false)] {
        let mut w = window()?;
        w.studio.doc.as_mut().unwrap().tracks[0].input = Some(brotools_engine::Input {
            first: 0,
            stereo: false,
        });
        w.studio.arm(0, arm::Press::Record(arm::Reach::One));
        w.studio.inputs.pretend("Keys");
        // One step is as long as a note.
        strike(&mut w, 59);
        let one = w.studio.cursor;
        let down = at(&[0x90, 60, 90]);
        let mut queue = vec![down];
        if !together {
            hears(&mut w, std::mem::take(&mut queue));
        }
        let gone = at(&[0x80, 60, 0]);
        w.studio.begin_wait(true)?;
        queue.push(if up { gone } else { at(&[0x80, 60, 0]) });
        let [_, rest] = w.studio.part_played(queue);
        w.studio.editing.steps.hear(rest);
        w.studio.step_input(&w.ctx.clone(), Some(1), false);
        let keys = notes(&w, 2).iter().map(|n| n.1).collect::<Vec<_>>();
        // The step of the button follows that of the note.
        let (all, steps) = if up { (vec![59, 60], 3) } else { (vec![59], 2) };
        assert_eq!(
            (keys, w.studio.cursor),
            (all, steps * one),
            "{up} {together}"
        );
        assert!(!w.studio.editing.steps.holds());
    }
    Ok(())
}
#[test]
fn a_step_from_before_the_wait_takes_it_along_unless_a_range_is_lost() -> Result<()> {
    let at = |bytes: &[u8]| Message::new("Keys", Instant::now(), bytes).unwrap();
    for ranged in [false, true] {
        let mut w = window()?;
        w.studio.doc.as_mut().unwrap().tracks[0].input = Some(brotools_engine::Input {
            first: 0,
            stereo: false,
        });
        w.studio.arm(0, arm::Press::Record(arm::Reach::One));
        w.studio.inputs.pretend("Keys");
        hears(&mut w, vec![at(&[0x90, 60, 90])]);
        let up = at(&[0x80, 60, 0]);
        let from = w.studio.cursor;
        let range = from..from + 100_000;
        w.studio.span = ranged.then(|| tools::Span::over(0..=0, &range));
        w.studio.begin_wait(true)?;
        hears(&mut w, vec![up]);
        assert_eq!(notes(&w, 2).len(), 1);
        assert!(w.studio.cursor > from);
        w.studio.part_played(vec![]);
        assert_eq!(w.studio.waiting(), !ranged);
        // A step of a button is a change like any other.
        w.studio.span = None;
        w.studio.begin_wait(true)?;
        w.studio.step_input(&w.ctx.clone(), Some(1), false);
        w.studio.part_played(vec![]);
        assert!(!w.studio.waiting());
    }
    Ok(())
}
/// Ready to record the first audio track, with a pad that undoes a step.
fn ready() -> Result<Shown> {
    let mut w = window()?;
    w.studio.doc.as_mut().unwrap().tracks[0].input = Some(brotools_engine::Input {
        first: 0,
        stereo: false,
    });
    w.studio.arm(0, arm::Press::Record(arm::Reach::One));
    w.studio.inputs.pretend("Keys");
    w.studio.editing.steps.triggers[0] = Some(vec![0x99, 36]);
    Ok(w)
}
#[test]
fn a_trigger_from_before_the_wait_leaves_later_steps_alone() -> Result<()> {
    let at = |bytes: &[u8]| Message::new("Keys", Instant::now(), bytes).unwrap();
    for later in [false, true] {
        let mut w = ready()?;
        strike(&mut w, 60);
        let pad = at(&[0x99, 36, 90]);
        w.studio.begin_wait(true)?;
        w.studio.run(Action::Stop)?;
        if later {
            hears(&mut w, vec![at(&[0x90, 62, 90]), at(&[0x80, 62, 0])]);
        }
        // Another keyboard was slower. In time it still undoes the step.
        let count = if later { 2 } else { 0 };
        hears(&mut w, vec![pad.clone()]);
        assert_eq!(notes(&w, 2).len(), count, "{later}");
        // Nor is it learned any more.
        if later {
            w.studio.editing.steps.learning = Some((2, None));
            hears(&mut w, vec![pad]);
            assert_eq!(w.studio.editing.steps.learning, Some((2, None)));
            hears(&mut w, vec![at(&[0x99, 37, 90])]);
            let learned = Some((2, Some(vec![0x99, 37])));
            assert_eq!(w.studio.editing.steps.learning, learned);
        }
    }
    Ok(())
}
#[test]
fn the_buttons_say_what_they_do_after_a_wait() -> Result<()> {
    let at = |bytes: &[u8]| Message::new("Keys", Instant::now(), bytes).unwrap();
    let shown = |w: &mut Shown, name: &str| {
        let all = w.shapes(vec![]);
        all.iter().find_map(|s| match s {
            egui::Shape::Text(t) if t.galley.text() == name => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
    };
    for longer in [false, true] {
        let mut w = ready()?;
        strike(&mut w, 60);
        hears(&mut w, vec![at(&[0x90, 64, 90])]);
        if longer {
            w.studio.step_press(Press::Next)?;
        }
        assert!(shown(&mut w, "Decrement").is_some());
        assert!(shown(&mut w, "Undo Step").is_none());
        w.studio.begin_wait(true)?;
        w.studio.run(Action::Stop)?;
        assert!(shown(&mut w, "Decrement").is_none());
        assert!(shown(&mut w, "Increment").is_none());
        assert!(shown(&mut w, "Next Step").is_some());
        let undo = shown(&mut w, "Undo Step").unwrap();
        w.frame(vec![egui::Event::PointerMoved(undo)]);
        for pressed in [true, false] {
            w.frame(vec![egui::Event::PointerButton {
                pos: undo,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert!(notes(&w, 2).is_empty(), "{longer}");
        // The next one is held as another wait begins.
        hears(&mut w, vec![at(&[0x90, 64, 90])]);
        w.studio.begin_wait(true)?;
        w.studio.run(Action::Stop)?;
        let redo = shown(&mut w, "Redo Step").unwrap();
        w.frame(vec![egui::Event::PointerMoved(redo)]);
        for pressed in [true, false] {
            w.frame(vec![egui::Event::PointerButton {
                pos: redo,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert_eq!(notes(&w, 2).len(), 1, "{longer}");
    }
    Ok(())
}
#[test]
fn the_page_keeps_the_keyboard_from_the_selected_track() -> Result<()> {
    let mut w = window()?;
    w.studio.preferences.monitor = true;
    w.studio.choose([2].into());
    let mut follows = |page, on| {
        w.studio.open_midi_ops(Some(page));
        w.studio.editing.steps.on = on;
        // As in the app, each frame begins with what was played.
        play(&mut w, &[]);
        play(&mut w, &[]);
        w.studio.follows()
    };
    assert_eq!(follows(midi_ops::Page::Step, true), None);
    assert_eq!(follows(midi_ops::Page::Step, false), Some(2));
    assert_eq!(follows(midi_ops::Page::Step, true), None);
    // Nothing is entered while another page is there.
    assert_eq!(follows(midi_ops::Page::Quantize, true), Some(2));
    assert_eq!(follows(midi_ops::Page::Step, true), None);
    w.studio.editing.midi_ops.open = false;
    play(&mut w, &[]);
    play(&mut w, &[]);
    assert_eq!(w.studio.follows(), Some(2));
    Ok(())
}
#[test]
fn step_input_has_the_keypad_beside_a_button_with_the_focus() -> Result<()> {
    let mut w = window()?;
    let ctx = egui::Context::default();
    prepare(&ctx);
    let studio = &mut w.studio;
    studio.arm(0, arm::Press::Record(arm::Reach::One));
    studio.editing.midi_ops.open = true;
    studio.editing.midi_ops.page = midi_ops::Page::Step;
    let steps = &mut studio.editing.steps;
    (steps.on, steps.keypad, steps.note) = (true, true, 1);
    let mut time = 1.;
    let mut frame = |studio: &mut Studio, events| {
        time += 0.1;
        keypad::tests::frame(&ctx, studio, time, events);
    };
    let tab = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    for _ in 0..2 {
        frame(studio, vec![]);
    }
    // Also in the very frame in which the button gets the focus.
    frame(studio, vec![tab.clone(), keypad::tests::key('3')]);
    let button = ctx.memory(|m| m.focused()).expect("a button");
    assert!(egui::TextEdit::load_state(&ctx, button).is_none());
    // What has it shows in the next one.
    frame(studio, vec![]);
    assert!(studio.editing.steps.tuplet.0);
    frame(studio, vec![]);
    frame(studio, vec![keypad::tests::key('3')]);
    assert!(!studio.editing.steps.tuplet.0);
    // The row of numbers waits for a new focus in the same way.
    let three = egui::Event::Key {
        key: egui::Key::Num3,
        physical_key: Some(egui::Key::Num3),
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    let text = egui::Event::Text("3".into());
    ctx.memory_mut(|m| m.surrender_focus(button));
    frame(studio, vec![]);
    frame(studio, vec![tab, three, text]);
    assert_eq!(ctx.memory(|m| m.focused()), Some(button));
    assert!(!studio.editing.steps.tuplet.0, "it waits");
    frame(studio, vec![]);
    assert!(studio.editing.steps.tuplet.0);
    let at = studio.cursor;
    frame(studio, vec![keypad::tests::key('0')]);
    frame(studio, vec![]);
    assert!(studio.tape.live.is_none() && studio.playback.is_none());
    assert!(!studio.status.starts_with("Error"), "{}", studio.status);
    assert_eq!(studio.cursor, at);
    Ok(())
}
#[test]
fn step_input_comes_before_the_transport_on_the_keypad() -> Result<()> {
    let mut w = window()?;
    let ctx = egui::Context::default();
    let studio = &mut w.studio;
    studio.editing.midi_ops.open = true;
    studio.editing.midi_ops.page = midi_ops::Page::Step;
    studio.click.on = false;
    let steps = &mut studio.editing.steps;
    (steps.on, steps.keypad, steps.note) = (true, true, 1);
    let mut time = 1.;
    let mut press = |studio: &mut Studio, name| {
        time += 0.1;
        keypad::tests::frame(&ctx, studio, time, vec![keypad::tests::key(name)]);
    };
    press(studio, '5');
    press(studio, '7');
    assert_eq!(studio.editing.steps.note, 32);
    press(studio, '.');
    assert!(studio.editing.steps.dotted);
    assert!(studio.tape.mode == live::Mode::Normal && !studio.click.on);
    let (at, places) = (studio.cursor, studio.doc.as_ref().unwrap().locations.len());
    press(studio, 'E');
    assert!(studio.cursor > at, "a step");
    assert_eq!(studio.doc.as_ref().unwrap().locations.len(), places);
    // It has no use for this one.
    let merge = studio.inputs.take.merge;
    press(studio, '9');
    assert_ne!(studio.inputs.take.merge, merge);
    // Nor is one of them typed as part of a clip's name.
    studio.board.focus = focus::Focus::Clips;
    let input = egui::RawInput {
        time: Some(5.),
        events: vec![keypad::tests::key('4'), egui::Event::Text("4".into())],
        ..Default::default()
    };
    let mut own = eframe::Frame::_new_kittest();
    let _ = ctx.run(input, |ctx| eframe::App::update(studio, ctx, &mut own));
    assert!(studio.editing.steps.note != 32 && studio.board.typed.0.is_empty());
    studio.board.focus = focus::Focus::Off;
    studio.editing.steps.keypad = false;
    press(studio, '7');
    assert!(studio.click.on);
    Ok(())
}
