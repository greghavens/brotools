use super::super::tools::tests::Window;
use super::*;
use brotools_engine::{
    Track,
    midi::{Event, MidiTrack},
};

/// Two audio tracks, and four notes behind them, 240 ticks apart.
fn window() -> Result<Window> {
    let mut w = Window::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let event = |tick, status: u8, data: &[u8]| Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
        was: None,
    };
    let mut events = vec![];
    for (i, key) in [60, 62, 64, 65].into_iter().enumerate() {
        let at = i as u64 * 240;
        events.push(event(at, 0x90, &[key, 64]));
        events.push(event(at + 120, 0x80, &[key, 0]));
    }
    events.push(event(960, 0xff, &[]));
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: events.into(),
    });
    doc.tracks.push(keys);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    w.frame(vec![]);
    Ok(w)
}
fn mark(w: &mut Window, tracks: (usize, usize), range: std::ops::Range<u64>) {
    let span = tools::Span::over(tracks.0..=tracks.1, &range);
    w.studio.mark(span).unwrap();
    w.studio.picked();
    w.frame(vec![]);
}
fn act(w: &mut Window, action: Action) {
    w.studio.action(action);
    w.frame(vec![]);
}
fn range(w: &Window) -> Option<std::ops::Range<u64>> {
    w.studio.span.as_ref().map(tools::Span::range)
}
fn transpose(by: i16) -> Action {
    let to = brotools_engine::Pitch::By(by as _);
    Action::Command(edits::Command::Notes(midi_ops::Change::Transpose(to)))
}
fn keys(w: &Window) -> Vec<u8> {
    let events = &w.studio.doc.as_ref().unwrap().tracks[2];
    let events = &events.midi.as_ref().unwrap().events;
    let on = events.iter().filter(|e| e.status == 0x90);
    on.map(|e| e.data[0]).collect()
}

#[test]
fn a_range_comes_back_and_works_again() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, (2, 2), 0..20_000);
    act(&mut w, transpose(1));
    assert_eq!(keys(&w), [61, 63, 64, 65]);
    // Something else is selected before the undo.
    mark(&mut w, (0, 1), 30_000..31_000);
    act(&mut w, Action::Undo(false));
    assert_eq!(range(&w), Some(0..20_000));
    assert_eq!(w.studio.span.as_ref().unwrap().tracks(), 2..=2);
    assert_eq!(w.studio.cursor, 0);
    act(&mut w, transpose(2));
    assert_eq!(keys(&w), [62, 64, 64, 65], "{}", w.studio.status);
    act(&mut w, Action::Undo(false));
    act(&mut w, Action::Undo(true));
    assert_eq!(
        (keys(&w), range(&w)),
        (vec![62, 64, 64, 65], Some(0..20_000))
    );
    Ok(())
}
#[test]
fn a_clip_and_what_replaced_it_come_back() -> Result<()> {
    let mut w = window()?;
    w.studio.span = None;
    w.studio.selection = Some((1, 0));
    w.frame(vec![]);
    act(&mut w, Action::Duplicate);
    let after = (w.studio.selection, range(&w));
    assert_ne!(after, (Some((1, 0)), None));
    act(&mut w, Action::Undo(false));
    assert_eq!((w.studio.selection, range(&w)), (Some((1, 0)), None));
    act(&mut w, Action::Undo(true));
    assert_eq!((w.studio.selection, range(&w)), after);
    // The clip is gone after the redo, and so is its selection.
    act(&mut w, Action::Undo(false));
    act(&mut w, Action::Delete);
    assert!(w.studio.doc.as_ref().unwrap().tracks[1].clips.is_empty());
    act(&mut w, Action::Undo(false));
    assert_eq!(w.studio.selection, Some((1, 0)));
    act(&mut w, Action::Undo(true));
    assert_eq!(w.studio.selection, None);
    Ok(())
}
#[test]
fn chosen_notes_come_back_in_both_windows() -> Result<()> {
    let mut w = window()?;
    let doc = w.studio.doc.clone().unwrap();
    mark(&mut w, (0, 0), 1_000..2_000);
    let one = BTreeSet::from([(2, 2)]);
    w.studio.editors.edit.choose(&doc, one.clone());
    w.frame(vec![]);
    w.studio.span = None;
    act(&mut w, transpose(12));
    assert_eq!(keys(&w), [60, 74, 64, 65], "{}", w.studio.status);
    w.studio.editors.edit.let_go();
    act(&mut w, Action::Undo(false));
    assert_eq!(w.studio.editors.edit.chosen, one);
    // Now in a MIDI Editor, after a range.
    mark(&mut w, (2, 2), 0..5_000);
    w.studio.open_midi_editor(2);
    let mut ed = w.studio.editors.open.pop().unwrap();
    ed.hand.choose(w.studio.doc.as_ref().unwrap(), one);
    w.studio.note_turn(&mut ed);
    w.studio.editors.open.push(ed);
    act(&mut w, transpose(12));
    assert_eq!(keys(&w), [60, 74, 64, 65], "{}", w.studio.status);
    // The range is newer now, but was not when the edit was made.
    mark(&mut w, (2, 2), 0..5_000);
    act(&mut w, Action::Undo(false));
    assert_eq!(range(&w), Some(0..5_000));
    act(&mut w, transpose(1));
    assert_eq!(keys(&w), [60, 63, 64, 65], "{}", w.studio.status);
    Ok(())
}
#[test]
fn several_steps_at_once_go_to_the_right_selection() -> Result<()> {
    let mut w = window()?;
    let first = w.studio.history.done();
    let places = [0..5_000, 12_000..13_000, 24_000..25_000];
    for place in &places {
        mark(&mut w, (2, 2), place.clone());
        act(&mut w, transpose(1));
    }
    assert_eq!(keys(&w), [61, 63, 65, 65]);
    act(&mut w, Action::Recall(first));
    assert_eq!(range(&w), Some(places[0].clone()));
    act(&mut w, Action::Recall(first + 2));
    assert_eq!(range(&w), Some(places[1].clone()));
    // A new edit takes the place of the last one.
    mark(&mut w, (2, 2), 36_000..37_000);
    act(&mut w, transpose(1));
    mark(&mut w, (0, 0), 0..10);
    act(&mut w, Action::Undo(false));
    assert_eq!(range(&w), Some(36_000..37_000));
    act(&mut w, Action::Undo(false));
    assert_eq!(range(&w), Some(places[1].clone()));
    Ok(())
}
#[test]
fn a_full_history_keeps_steps_and_selections_together() -> Result<()> {
    let mut w = window()?;
    for n in 0..140_u64 {
        mark(&mut w, (2, 2), 0..5_000 + n);
        act(&mut w, transpose(if n % 2 == 0 { 1 } else { -1 }));
    }
    let done = w.studio.history.done();
    assert!(w.studio.history.full());
    assert_eq!(w.studio.choices.steps.len(), done);
    for n in (0..140).rev().take(done) {
        act(&mut w, Action::Undo(false));
        assert_eq!(range(&w), Some(0..5_000 + n));
    }
    assert_eq!(w.studio.history.done(), 0);
    act(&mut w, Action::Recall(done));
    assert_eq!(range(&w), Some(0..5_139));
    Ok(())
}
#[test]
fn levels_leave_the_selection_alone() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, (0, 0), 0..5_000);
    w.studio.arrange("Louder", |d| {
        d.tracks[0].gain = 0.5;
        Ok(())
    })?;
    w.frame(vec![]);
    mark(&mut w, (1, 1), 7_000..8_000);
    act(&mut w, Action::Undo(false));
    assert_eq!(w.studio.doc.as_ref().unwrap().tracks[0].gain, 1.);
    assert_eq!(range(&w), Some(7_000..8_000));
    Ok(())
}
#[test]
fn a_zoomed_view_still_gives_its_selection_back() -> Result<()> {
    let mut w = window()?;
    w.studio.zooming.toggle.choices.collapse = true;
    mark(&mut w, (2, 2), 0..5_000);
    act(&mut w, transpose(1));
    w.studio.toggle_zoom();
    w.frame(vec![]);
    assert!(range(&w).unwrap().is_empty());
    act(&mut w, Action::Undo(false));
    assert_eq!(range(&w), Some(0..5_000));
    w.studio.toggle_zoom();
    w.frame(vec![]);
    assert_eq!(range(&w), Some(0..5_000));
    Ok(())
}
