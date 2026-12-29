use super::super::tools::tests::Window as Shown;
use super::*;
use brotools_engine::{
    Track,
    midi::{Event, MidiTrack},
};
use egui::{Key, Modifiers};

fn event(tick: u64, status: u8, data: &[u8]) -> Event {
    Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
    }
}
/// Four notes, 240 ticks apart, on a track behind the two audio ones.
fn window() -> Result<Shown> {
    let mut w = Shown::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut events = vec![];
    for (i, key) in [60, 62, 64, 65].into_iter().enumerate() {
        let at = i as u64 * 240;
        events.push(event(at, 0x90, &[key, 64]));
        events.push(event(at + 120, 0x80, &[key, 0]));
    }
    events.push(event(960, 0xff, &[]));
    keys.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: events.into(),
    });
    doc.tracks.push(keys);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    Ok(w)
}
fn mark(w: &mut Shown, range: std::ops::Range<u64>, tracks: (usize, usize)) {
    let mut span = tools::Span::new(tracks.0, range.start);
    span.extend(tracks.1, range.end);
    w.studio.selection = None;
    w.studio.span = Some(span);
    w.frame(vec![]);
}
/// Key, velocity and length of every note.
fn notes(w: &Shown) -> Vec<(u8, u8, u64)> {
    let doc = w.studio.doc.as_ref().unwrap();
    let events = &doc.tracks[2].midi.as_ref().unwrap().events;
    let long = |i: &usize| {
        let (key, from) = (events[*i].data[0], events[*i].tick);
        let mut rest = events[*i..].iter();
        let end = rest.find(|e| e.status == 0x80 && e.data[0] == key);
        end.unwrap().tick - from
    };
    let all = (0..events.len()).filter(|&i| events[i].status == 0x90);
    all.map(|i| (events[i].data[0], events[i].data[1], long(&i)))
        .collect()
}
fn press(w: &mut Shown, page: Page, set: impl FnOnce(&mut Window)) {
    w.studio.open_midi_ops(Some(page));
    set(&mut w.studio.editing.midi_ops);
    w.frame(vec![]);
    let change = w.studio.editing.midi_ops.change(1).unwrap();
    w.studio.action(Action::Command(Command::Notes(change)));
    w.frame(vec![]);
}
fn key(w: &mut Shown, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        w.frame(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }]);
    }
}

/// Go to the first field and write there.
fn write(w: &mut Shown, text: &str) {
    for _ in 0..20 {
        key(w, Key::Tab, Modifiers::NONE);
        w.frame(vec![egui::Event::Text(text.into())]);
        if Typed::of(&w.ctx).editing.is_some() {
            return;
        }
    }
    panic!("no field to write in");
}

#[test]
fn each_page_changes_the_selected_notes_in_one_step() -> Result<()> {
    let mut w = window()?;
    let before = w.studio.doc.clone();
    // At 50 frames a tick the second and the third note begin in here.
    mark(&mut w, 12_000..36_000, (2, 2));
    press(&mut w, Page::Velocity, |o| o.levels.set = 100);
    assert_eq!(w.studio.status, "Velocity of 2 notes changed");
    press(&mut w, Page::Duration, |o| {
        (o.lengths.how, o.legato) = (How::Legato, (true, 40));
    });
    press(&mut w, Page::Transpose, |o| o.by = (1, -1));
    // The last chosen note has none behind it.
    let all = [(60, 64, 120), (73, 100, 260), (75, 100, 120), (65, 64, 120)];
    assert_eq!(notes(&w), all);
    assert_eq!(w.studio.history.done(), 3);
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 12_000..36_000);
    for _ in 0..3 {
        w.studio.action(Action::Undo(false));
    }
    assert_eq!(w.studio.doc, before);
    Ok(())
}
#[test]
fn what_cannot_be_changed_says_so() -> Result<()> {
    let mut w = window()?;
    let before = w.studio.doc.clone();
    for (range, tracks, said) in [
        (0..0, (2, 2), "select notes"),
        (0..24_000, (0, 1), "no MIDI notes"),
        (7_000..11_000, (2, 2), "no MIDI notes"),
    ] {
        mark(&mut w, range, tracks);
        press(&mut w, Page::Velocity, |_| ());
        assert!(w.studio.status.contains(said), "{}", w.studio.status);
    }
    mark(&mut w, 0..48_000, (2, 2));
    press(&mut w, Page::Transpose, |o| o.by = (10, 0));
    assert!(w.studio.status.contains("range of MIDI notes"));
    press(&mut w, Page::Transpose, |o| o.by = (0, 0));
    assert_eq!(w.studio.status, "Nothing to change in the selection");
    assert_eq!(w.studio.doc, before);
    assert_eq!(w.studio.history.done(), 0);
    Ok(())
}
#[test]
fn a_key_opens_it_and_enter_applies_and_closes() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..48_000, (2, 2));
    key(&mut w, Key::P, Modifiers::ALT);
    let ops = &w.studio.editing.midi_ops;
    assert!(ops.open && ops.page == Page::Duration);
    let was = w.studio.cursor;
    write(&mut w, "1");
    key(&mut w, Key::Enter, Modifiers::NONE);
    assert!(!w.studio.editing.midi_ops.open, "{}", w.studio.status);
    assert_eq!(w.studio.history.done(), 1);
    assert_eq!(w.studio.cursor, was);
    // The settings and the page are there again.
    w.studio.editing.midi_ops.lengths.set = 77;
    w.studio.open_midi_ops(None);
    let ops = &w.studio.editing.midi_ops;
    assert_eq!((ops.page, ops.lengths.set), (Page::Duration, 77));
    Ok(())
}
#[test]
fn pitches_and_lengths_are_typed() {
    for key in 0..128 {
        assert_eq!(read_key(&key_name(key)), Some(key));
        assert_eq!(read_key(&key.to_string()), Some(key));
    }
    assert_eq!((key_name(60), key_name(127)), ("C3".into(), "G8".into()));
    assert_eq!((read_key("bb2"), read_key("Cb3")), (Some(58), Some(59)));
    for wrong in ["", "H3", "C9", "G#8", "Cb-2", "128", "C", "C99999"] {
        assert_eq!(read_key(wrong), None, "{wrong}");
    }
    for ticks in [0, 1, 959, 960, 4_321] {
        assert_eq!(read_quarters(&quarters(ticks)), Some(ticks));
    }
    assert_eq!(read_quarters("2"), Some(1_920));
    assert_eq!(read_quarters("1|x"), None);
}
#[test]
fn transpose_has_its_key_whatever_is_selected() -> Result<()> {
    let mut w = window()?;
    w.studio.action(Action::DuplicateTake(0));
    let before = w.studio.doc.clone();
    // A clip of an alternate take, with a loop that could go to the main one.
    let tracks = &before.as_ref().unwrap().tracks;
    let other = tracks
        .iter()
        .position(|t| t.take.is_some_and(|t| t.lane != 0))
        .unwrap();
    w.studio.span = None;
    w.studio.selection = Some((other, 0));
    for held in [Modifiers::ALT, Modifiers::ALT | Modifiers::SHIFT] {
        w.studio.editing.midi_ops.open = false;
        key(&mut w, Key::T, held);
        assert_eq!(w.studio.doc, before);
        assert_eq!(w.studio.editing.midi_ops.open, !held.shift);
    }
    w.studio.open_midi_ops(None);
    assert_eq!(w.studio.editing.midi_ops.page, Page::Transpose);
    Ok(())
}
#[test]
fn a_value_that_cannot_be_read_applies_nothing() -> Result<()> {
    for (page, wrong) in [
        (Page::Transpose, "H3"),
        (Page::Duration, "1|x"),
        (Page::Velocity, "loud"),
    ] {
        let mut w = window()?;
        mark(&mut w, 0..48_000, (2, 2));
        let before = w.studio.doc.clone();
        w.studio.open_midi_ops(Some(page));
        w.frame(vec![]);
        write(&mut w, wrong);
        assert!(!Typed::of(&w.ctx).readable());
        // It stays there and says so, however often one tries.
        for _ in 0..2 {
            key(&mut w, Key::Enter, Modifiers::NONE);
            assert!(w.studio.status.contains("marked"), "{}", w.studio.status);
            assert!(w.studio.editing.midi_ops.open);
            assert_eq!(w.studio.doc, before);
            let kept = Typed::of(&w.ctx).wrong.into_values();
            assert_eq!(kept.collect::<Vec<_>>(), [(wrong.to_owned(), false)]);
            w.frame(vec![]);
        }
        for _ in 0..wrong.len() {
            key(&mut w, Key::Backspace, Modifiers::NONE);
        }
        w.frame(vec![egui::Event::Text("1".into())]);
        key(&mut w, Key::Enter, Modifiers::NONE);
        assert!(!w.studio.editing.midi_ops.open, "{}", w.studio.status);
        assert_eq!(w.studio.history.done(), 1);
        assert_ne!(w.studio.doc, before);
    }
    Ok(())
}
#[test]
fn enter_on_a_switch_only_turns_it() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..48_000, (2, 2));
    for _ in 0..20 {
        w.studio.open_midi_ops(Some(Page::Velocity));
        key(&mut w, Key::Tab, Modifiers::NONE);
        key(&mut w, Key::Enter, Modifiers::NONE);
        assert_eq!(w.studio.history.done(), 0);
        if w.studio.editing.midi_ops.off {
            assert!(w.studio.editing.midi_ops.open);
            return Ok(());
        }
    }
    panic!("the switch was not reached");
}
