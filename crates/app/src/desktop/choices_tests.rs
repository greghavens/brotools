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
/// Two MIDI Editors on the notes.
fn editors(w: &mut Window) {
    for _ in 0..2 {
        for ed in &mut w.studio.editors.open {
            ed.target = false;
        }
        w.studio.open_midi_editor(2);
    }
    assert_eq!(w.studio.editors.open.len(), 2);
}
fn choose(w: &mut Window, editor: usize, on: usize) {
    let doc = w.studio.doc.clone().unwrap();
    let mut ed = w.studio.editors.open.remove(editor);
    ed.hand.choose(&doc, BTreeSet::from([(2, on)]));
    w.studio.note_turn(&mut ed);
    w.studio.editors.open.insert(editor, ed);
}
/// Only what the program does with MIDI Editors, as while the mixer shows.
fn mixing(w: &mut Window) {
    let ctx = w.ctx.clone();
    let _ = ctx.run(Default::default(), |ctx| {
        w.studio.midi_editors(ctx, true);
    });
}
/// Change the key of a note as a MIDI Editor does, without an action.
fn retune(w: &mut Window, editor: usize, on: usize, key: u8) {
    let doc = w.studio.doc.clone().unwrap();
    let note = roll::read(&doc, &w.studio.score, (2, on)).unwrap();
    let to = brotools_engine::midi::NoteEdit { key, ..note };
    let mut ed = w.studio.editors.open.remove(editor);
    w.studio.editors.away = true;
    let edits = vec![(2, (Some(on), Some(to)))];
    let did = vec![roll::Did::Edit(edits)];
    w.studio.obey(&mut ed.hand, Some(ed.id), did);
    w.studio.editors.away = false;
    w.studio.note_turn(&mut ed);
    w.studio.editors.open.insert(editor, ed);
}

#[test]
fn a_note_never_becomes_another_one() -> Result<()> {
    let mut w = window()?;
    editors(&mut w);
    choose(&mut w, 0, 0);
    mixing(&mut w);
    // The other window deletes that note, while the first has not looked yet.
    let mut ed = w.studio.editors.open.remove(1);
    w.studio.editors.away = true;
    let edits = vec![(2, (Some(0), None))];
    let did = vec![roll::Did::Edit(edits)];
    w.studio.obey(&mut ed.hand, Some(ed.id), did);
    w.studio.editors.away = false;
    w.studio.editors.open.insert(1, ed);
    w.studio.note_choice();
    assert_eq!(keys(&w), [62, 64, 65]);
    w.studio.action(Action::Undo(false));
    let chosen = |w: &Window| w.studio.editors.open[0].hand.chosen.clone();
    assert_eq!(chosen(&w), BTreeSet::from([(2, 0)]));
    w.studio.action(Action::Undo(true));
    assert_eq!(keys(&w), [62, 64, 65]);
    assert_eq!(chosen(&w), BTreeSet::new());
    Ok(())
}
#[test]
fn edits_beside_the_mixer_keep_their_own_notes() -> Result<()> {
    let mut w = window()?;
    editors(&mut w);
    w.studio.view = mix::View::Mix;
    for (on, key) in [(0, 50), (2, 52)] {
        choose(&mut w, 0, on);
        mixing(&mut w);
        retune(&mut w, 0, on, key);
        mixing(&mut w);
    }
    assert_eq!(keys(&w), [50, 52, 64, 65]);
    for on in [2, 0] {
        w.studio.action(Action::Undo(false));
        let hand = &w.studio.editors.open[0].hand;
        assert_eq!(hand.chosen, BTreeSet::from([(2, on)]));
    }
    assert_eq!(keys(&w), [60, 62, 64, 65]);
    Ok(())
}
#[test]
fn the_window_that_commands_go_to_comes_back() -> Result<()> {
    let mut w = window()?;
    editors(&mut w);
    choose(&mut w, 0, 0);
    // A clip is the newer choice, so that window is only the next best.
    w.studio.pick_clip(1, 0);
    w.studio.picked();
    w.frame(vec![]);
    act(&mut w, Action::Delete);
    choose(&mut w, 1, 4);
    w.frame(vec![]);
    let source = |w: &Window| w.studio.chosen_notes().map(|(_, notes)| notes);
    assert_eq!(source(&w), Some(BTreeSet::from([(2, 4)])));
    act(&mut w, Action::Undo(false));
    assert_eq!(w.studio.selection, Some((1, 0)));
    assert_eq!(source(&w), Some(BTreeSet::from([(2, 0)])));
    // Before any notes were chosen, there was no such window.
    let mut w = window()?;
    editors(&mut w);
    w.studio.pick_clip(1, 0);
    w.studio.picked();
    w.frame(vec![]);
    act(&mut w, Action::Delete);
    choose(&mut w, 1, 4);
    act(&mut w, Action::Undo(false));
    assert_eq!(w.studio.editors.open[1].hand.chosen, BTreeSet::new());
    assert_eq!(w.studio.recent_window(), None);
    Ok(())
}
#[test]
fn hidden_tracks_get_no_selection_back() -> Result<()> {
    let mut w = window()?;
    let hide = |w: &mut Window, hidden| {
        w.studio.arrange("Show", |d| {
            d.tracks[2].props.hidden = hidden;
            Ok(())
        })
    };
    hide(&mut w, true)?;
    w.frame(vec![]);
    hide(&mut w, false)?;
    w.frame(vec![]);
    let doc = w.studio.doc.clone().unwrap();
    let one = BTreeSet::from([(2, 0)]);
    w.studio.editors.edit.choose(&doc, one);
    w.frame(vec![]);
    act(&mut w, Action::Undo(false));
    assert!(!w.studio.doc.as_ref().unwrap().is_shown(2));
    assert_eq!(w.studio.editors.edit.chosen, BTreeSet::new());
    // A range over it and a track in view keeps the part in view.
    for (tracks, left) in [((1, 2), Some(1..=1)), ((2, 2), None)] {
        act(&mut w, Action::Undo(true));
        mark(&mut w, tracks, 0..5_000);
        w.studio.paste_target = Some(2);
        w.frame(vec![]);
        act(&mut w, Action::Undo(false));
        let span = w.studio.span.as_ref().map(tools::Span::tracks);
        assert_eq!(span, left);
        assert_eq!(w.studio.paste_target, None);
    }
    Ok(())
}
#[test]
fn the_same_notes_are_kept_once() -> Result<()> {
    let mut w = window()?;
    editors(&mut w);
    choose(&mut w, 0, 0);
    w.studio.note_choice();
    let first = w.studio.choices.now.clone();
    for cursor in 1..5 {
        w.studio.cursor = cursor * 100;
        w.studio.note_choice();
    }
    let now = &w.studio.choices.now;
    assert_eq!(now.key.cursor, Some(400));
    assert!(Arc::ptr_eq(&first.edit, &now.edit));
    let pairs = first.windows.iter().zip(&now.windows);
    assert!(pairs.clone().count() == 2 && pairs.clone().all(|(a, b)| Arc::ptr_eq(&a.1, &b.1)));
    choose(&mut w, 0, 2);
    w.studio.note_choice();
    let now = &w.studio.choices.now;
    assert!(!Arc::ptr_eq(&first.windows[0].1, &now.windows[0].1));
    assert!(Arc::ptr_eq(&first.windows[1].1, &now.windows[1].1));
    Ok(())
}
#[test]
fn keys_beside_the_mixer_need_no_midi_editor() -> Result<()> {
    let mut w = window()?;
    let doc = w.studio.doc.clone().unwrap();
    let first = BTreeSet::from([(2, 0)]);
    w.studio.editors.edit.choose(&doc, first.clone());
    w.frame(vec![]);
    w.studio.view = mix::View::Mix;
    let key = |w: &mut Window, key| {
        let ctx = w.ctx.clone();
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let input = egui::RawInput {
            events: vec![event],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            w.studio.shortcuts(ctx);
            w.studio.midi_editors(ctx, true);
        });
    };
    key(&mut w, egui::Key::ArrowUp);
    key(&mut w, egui::Key::ArrowRight);
    let second = w.studio.editors.edit.chosen.clone();
    assert_ne!(second, first);
    key(&mut w, egui::Key::ArrowUp);
    assert_eq!(keys(&w), [61, 63, 64, 65]);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.editors.edit.chosen, second);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.editors.edit.chosen, first);
    Ok(())
}
#[test]
fn chosen_time_on_hidden_tracks_stays_behind() -> Result<()> {
    // Time on every track in view, on that one, and on one that stays in view.
    for scope in [
        None,
        Some(BTreeSet::from([2])),
        Some(BTreeSet::from([2, 3])),
    ] {
        let mut w = window()?;
        // Taking up a session tells a copied track from the first.
        let mut d = w.studio.doc.clone().unwrap();
        d.tracks.push(d.tracks[2].clone());
        d.tracks[3].name = "More".into();
        d.tracks[2].props.hidden = true;
        let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
        w.studio.refresh(d, path, pool)?;
        w.frame(vec![]);
        w.studio.arrange("Show", |d| {
            d.tracks[2].props.hidden = false;
            Ok(())
        })?;
        w.frame(vec![]);
        let hand = &mut w.studio.editors.edit;
        hand.time(Some(0..300));
        hand.scope = scope.clone();
        w.frame(vec![]);
        act(&mut w, Action::Undo(false));
        assert!(!w.studio.doc.as_ref().unwrap().is_shown(2));
        let left = w.studio.editors.edit.covered(&w.studio.instruments());
        let any = scope != Some(BTreeSet::from([2]));
        assert_eq!(w.studio.editors.edit.span.is_some(), any);
        if any {
            assert_eq!(left, [3]);
        }
        let old = keys(&w);
        act(&mut w, transpose(1));
        assert_eq!(keys(&w), old);
        let doc = w.studio.doc.as_ref().unwrap();
        let events = &doc.tracks[3].midi.as_ref().unwrap().events;
        let first = events.iter().find(|e| e.status == 0x90).unwrap();
        assert_eq!(first.data[0], 60 + u8::from(any), "{}", w.studio.status);
    }
    Ok(())
}
#[test]
fn undoing_a_stroke_of_the_pencil_brings_the_selection_back() -> Result<()> {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    // A click, a drag that sets the length, and one that goes to another pitch,
    // over a clip and over a range.
    let ways = [None, Some(0.1), Some(0.9)];
    for (drag, clip) in ways.into_iter().flat_map(|w| [(w, false), (w, true)]) {
        let mut w = window()?;
        w.studio.tool = tools::Tool::Pencil;
        match clip {
            true => w.studio.selection = Some((1, 0)),
            false => mark(&mut w, (0, 1), 9_000..20_000),
        }
        w.studio.paste_target = Some(1);
        w.studio.picked();
        w.frame(vec![]);
        let state = |w: &Window| {
            let s = &w.studio;
            (s.selection, s.span.clone(), s.paste_target)
        };
        let before = state(&w);
        assert!(before.0.is_some() || before.1.is_some());
        let steps = w.studio.history.done();
        // Above the notes there are, with a frame for every move of the button.
        let from = w.at(0.2, 2, 0.1);
        if let Some(down) = drag {
            w.drag(from, w.at(0.23, 2, down));
        } else {
            w.frame(vec![egui::Event::PointerMoved(from)]);
            w.frame(vec![button(from, true)]);
            w.frame(vec![button(from, false)]);
            w.frame(vec![]);
        }
        let drawn = |w: &Window| {
            let s = &w.studio;
            let chosen = &s.editors.edit.chosen;
            chosen.len() == 1
                && chosen.iter().all(|n| n.0 == 2)
                && s.selection.is_none()
                && s.span.is_none()
        };
        assert_eq!(w.studio.history.done(), steps + 1, "{}", w.studio.status);
        assert!(drawn(&w));
        act(&mut w, Action::Undo(false));
        assert_eq!(state(&w), before);
        assert!(w.studio.editors.edit.chosen.is_empty());
        act(&mut w, Action::Undo(true));
        assert!(drawn(&w));
    }
    Ok(())
}
#[test]
fn a_stroke_that_is_given_up_leaves_the_selection_alone() -> Result<()> {
    let mut w = window()?;
    w.studio.tool = tools::Tool::Pencil;
    mark(&mut w, (0, 1), 9_000..20_000);
    w.studio.paste_target = Some(1);
    w.frame(vec![]);
    let state = |w: &Window| {
        let s = &w.studio;
        let turn = s.editors.edit.turn;
        (s.span.clone(), s.paste_target, turn, s.history.done())
    };
    let before = state(&w);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    let (from, to) = (w.at(0.2, 2, 0.1), w.at(0.23, 2, 0.9));
    w.frame(vec![egui::Event::PointerMoved(from)]);
    w.frame(vec![button(from, true)]);
    w.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
    w.frame(vec![egui::Event::PointerMoved(to)]);
    assert!(w.studio.editors.edit.drawing());
    w.frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }]);
    w.frame(vec![button(to, false)]);
    w.frame(vec![]);
    assert!(!w.studio.editors.edit.drawing());
    assert_eq!(state(&w), before);
    Ok(())
}
#[test]
fn a_refused_stroke_beside_a_held_fader_leaves_the_selection_alone() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, (0, 1), 9_000..20_000);
    w.studio.paste_target = Some(1);
    w.frame(vec![]);
    let state = |w: &Window| {
        let s = &w.studio;
        (s.span.clone(), s.paste_target, s.editors.edit.turn)
    };
    let (before, steps) = (state(&w), w.studio.history.done());
    // A fader that is still held becomes a step of its own with the next edit.
    let hold = |w: &mut Window, gain| {
        w.studio.mix_before = w.studio.doc.clone();
        w.studio.doc.as_mut().unwrap().tracks[0].gain = gain;
    };
    let note = |key| brotools_engine::midi::NoteEdit {
        channel: 0,
        key,
        velocity: 80,
        tick: 200,
        length: 300,
    };
    let stroke = |key| vec![roll::Did::Draw(vec![(2, (None, Some(note(key))))])];
    hold(&mut w, 0.5);
    // It would lie around the note of this pitch that is there.
    w.studio.track_notes_did(stroke(62));
    assert!(w.studio.status.contains("overlap"), "{}", w.studio.status);
    assert_eq!(w.studio.history.done(), steps + 1);
    assert_eq!(state(&w), before);
    // One that is written chooses its notes, and Undo gives the range back.
    w.frame(vec![]);
    hold(&mut w, 0.6);
    w.studio.track_notes_did(stroke(70));
    assert_eq!(w.studio.history.done(), steps + 3);
    assert_eq!((&w.studio.span, w.studio.paste_target), (&None, Some(2)));
    w.frame(vec![]);
    act(&mut w, Action::Undo(false));
    assert_eq!(
        (w.studio.span.clone(), w.studio.paste_target),
        (before.0, before.1)
    );
    Ok(())
}
