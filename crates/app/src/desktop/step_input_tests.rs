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
    w.studio.editing.steps.hear(vec![]);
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
