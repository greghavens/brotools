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
        was: None,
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
    w.studio.picked();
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
    let grid = w.studio.grid_value();
    let change = w.studio.editing.midi_ops.change(page, 1, grid).unwrap();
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

/// Go on to the next field, or the nth one.
fn go(w: &mut Shown, n: usize) {
    let mut found = 0;
    for _ in 0..60 {
        key(w, Key::Tab, Modifiers::NONE);
        w.frame(vec![]);
        let at = w.ctx.memory(|m| m.focused());
        let field = at.and_then(|id| egui::text_edit::TextEditState::load(&w.ctx, id));
        found += usize::from(field.is_some());
        if found == n {
            return;
        }
    }
    panic!("no field to write in");
}
fn write(w: &mut Shown, n: usize, text: &str) {
    go(w, n);
    w.frame(vec![egui::Event::Text(text.into())]);
}
fn wrong(w: &Shown) -> bool {
    Typed::of(&w.ctx).unreadable().is_some()
}
/// What is written in the field that has the focus is replaced.
fn rewrite(w: &mut Shown, text: &str) {
    key(w, Key::A, Modifiers::COMMAND);
    w.frame(vec![egui::Event::Text(text.into())]);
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
    write(&mut w, 1, "1");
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
    // On the page of velocities the curve is ninth and chance the last.
    for (page, n, bad) in [
        (Page::Transpose, 1, "H3"),
        (Page::Duration, 1, "1|x"),
        (Page::Velocity, 1, "loud"),
        (Page::Velocity, 9, "bent"),
        (Page::Velocity, 12, "some"),
    ] {
        let mut w = window()?;
        mark(&mut w, 0..48_000, (2, 2));
        let before = w.studio.doc.clone();
        w.studio.editing.midi_ops.levels.set = 100;
        w.studio.open_midi_ops(Some(page));
        w.frame(vec![]);
        write(&mut w, n, bad);
        assert!(wrong(&w), "{bad}");
        // It stays there and says so, however often one tries.
        for _ in 0..2 {
            key(&mut w, Key::Enter, Modifiers::NONE);
            assert!(w.studio.status.contains("marked"), "{}", w.studio.status);
            assert!(w.studio.editing.midi_ops.open);
            assert_eq!(w.studio.doc, before);
            w.frame(vec![]);
            assert!(wrong(&w) && w.ctx.wants_keyboard_input());
        }
        rewrite(&mut w, "1");
        key(&mut w, Key::Enter, Modifiers::NONE);
        assert!(!w.studio.editing.midi_ops.open, "{}", w.studio.status);
        assert_eq!(w.studio.history.done(), 1);
        assert_ne!(w.studio.doc, before);
        // The old text is gone for good.
        w.studio.open_midi_ops(None);
        w.frame(vec![]);
        go(&mut w, n);
        assert!(!wrong(&w));
        key(&mut w, Key::Enter, Modifiers::NONE);
        assert!(!w.studio.editing.midi_ops.open, "{}", w.studio.status);
    }
    Ok(())
}
#[test]
fn a_marked_value_waits_on_its_page_and_gets_the_focus() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..48_000, (2, 2));
    let before = w.studio.doc.clone();
    w.studio.open_midi_ops(Some(Page::Duration));
    w.frame(vec![]);
    write(&mut w, 1, "1|x");
    // The next field can be read, but the first one still cannot.
    write(&mut w, 1, "1");
    key(&mut w, Key::Enter, Modifiers::NONE);
    w.frame(vec![]);
    assert!(w.studio.editing.midi_ops.open && wrong(&w));
    assert_eq!(
        w.ctx.memory(|m| m.focused()),
        Typed::of(&w.ctx).unreadable()
    );
    // Another page does not mind, and leaves it marked.
    w.studio.open_midi_ops(Some(Page::Transpose));
    w.frame(vec![]);
    assert!(!wrong(&w));
    write(&mut w, 1, "1");
    key(&mut w, Key::Enter, Modifiers::NONE);
    assert_eq!(w.studio.history.done(), 1, "{}", w.studio.status);
    assert!(!w.studio.editing.midi_ops.open);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.doc, before);
    w.studio.open_midi_ops(Some(Page::Duration));
    w.frame(vec![]);
    assert!(wrong(&w));
    // Backspace goes to the text, not to the clips.
    write(&mut w, 1, "2");
    key(&mut w, Key::Enter, Modifiers::NONE);
    w.frame(vec![]);
    key(&mut w, Key::Backspace, Modifiers::NONE);
    assert_eq!(w.studio.doc, before);
    assert!(w.studio.editing.midi_ops.open);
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
#[test]
fn a_page_chosen_in_the_window_shows_its_mark_at_once() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..48_000, (2, 2));
    w.studio.open_midi_ops(Some(Page::Duration));
    w.frame(vec![]);
    write(&mut w, 1, "1|x");
    key(&mut w, Key::Enter, Modifiers::NONE);
    w.studio.open_midi_ops(Some(Page::Transpose));
    w.frame(vec![]);
    assert!(!wrong(&w));
    // Through the list of pages, which comes ahead of all fields.
    for _ in 0..20 {
        for step in [Key::Tab, Key::Enter] {
            for pressed in [true, false] {
                w.frame(vec![egui::Event::Key {
                    key: step,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
                let ops = &mut w.studio.editing.midi_ops;
                if ops.page == Page::Duration {
                    assert!(wrong(&w));
                    return Ok(());
                }
                ops.open = true;
            }
        }
    }
    panic!("the page was not reached");
}
/// Where every note begins and ends.
fn times(w: &Shown) -> Vec<(u64, u64)> {
    let doc = w.studio.doc.as_ref().unwrap();
    let events = &doc.tracks[2].midi.as_ref().unwrap().events;
    let ons = events.iter().filter(|e| e.status == 0x90);
    ons.zip(notes(w))
        .map(|(e, n)| (e.tick, e.tick + n.2))
        .collect()
}
#[test]
fn quantize_moves_notes_with_a_page_or_a_key() -> Result<()> {
    use brotools_engine::{Groove, GrooveOptions};
    let mut owner = window()?;
    let dir = tempfile::tempdir()?;
    owner.studio.rack.shelf = presets::Shelf::at(dir.path());
    let ctx = egui::Context::default();
    owner.studio.offer_grooves(&ctx);
    let original: Groove = serde_json::from_str(
        r#"{"version":1,"bars":1,"beats":4,"unit":4,"step":3840,"comment":"original","hits":[{"offset":1,"velocity":90}]}"#,
    )?;
    let source = grooves::Chosen {
        name: grooves::CLIPBOARD.into(),
        path: None,
        groove: Arc::new(original),
    };
    let options = GrooveOptions {
        timing: (true, 200),
        duration: (true, 33),
        velocity: (false, 65),
        pre: true,
    };
    let mut saved = source.save_copy(&ctx, "Live/Tight", "annotated", options)?;
    assert_eq!(source.groove.comment, "original");
    assert_eq!(source.groove.options, None);
    saved.groove = Arc::new(grooves::read(saved.path.as_ref().unwrap())?);
    assert_eq!(saved.groove.comment, "annotated");
    let mut settings = Settings {
        groove: Some(saved),
        ..Default::default()
    };
    let defaults = settings.options();
    settings.recall_options();
    assert_eq!(settings.options(), defaults);
    settings.recall = true;
    settings.recall_options();
    assert_eq!(settings.options(), options);
    settings.groove = Some(source.clone());
    settings.recall_options();
    assert_eq!(settings.options(), options);
    let mut invalid = (*source.groove).clone();
    invalid.options = Some(GrooveOptions {
        velocity: (false, 201),
        ..options
    });
    assert!(invalid.check().is_err());
    owner.studio.groove_clipboard(Some(source.groove.clone()));
    owner.studio.offer_grooves(&ctx);
    let choose = |settings: &mut Settings, label: &str| {
        let mut draw = |events| {
            ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| settings.template_menu(ui));
                },
            )
        };
        let output = draw(vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("template name");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(vec![egui::Event::PointerMoved(pos), button(true)]);
        draw(vec![button(false)]);
    };
    let label = std::path::Path::new("Live").join("Tight.brogroove");
    let mut settings = Settings::default();
    choose(&mut settings, &label.to_string_lossy());
    assert_eq!(
        settings.groove.as_ref().unwrap().groove.comment,
        "annotated"
    );
    assert_eq!(settings.options(), defaults);
    settings.recall = true;
    choose(&mut settings, &label.to_string_lossy());
    assert_eq!(settings.options(), options);
    choose(&mut settings, grooves::CLIPBOARD);
    assert_eq!(settings.groove.as_ref().unwrap().groove.comment, "original");
    assert_eq!(settings.options(), options);
    let mut w = window()?;
    let before = w.studio.doc.clone();
    mark(&mut w, 0..48_000, (2, 2));
    key(&mut w, Key::Num0, Modifiers::ALT);
    let ops = &w.studio.editing.midi_ops;
    assert!(ops.open && ops.page == Page::Quantize);
    // To quarters: 240 is as near to 480 and goes there, 720 to 960.
    press(&mut w, Page::Quantize, |o| {
        o.settings.note = Some((4, Shape::Straight));
    });
    assert_eq!(w.studio.status, "Quantized 4 notes");
    let quarters = [(0, 120), (480, 600), (480, 600), (960, 1_080)];
    assert_eq!(times(&w), quarters);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.doc, before);
    // The key does the same with the window closed. Undo drops the selection.
    mark(&mut w, 0..48_000, (2, 2));
    w.studio.editing.midi_ops.open = false;
    key(&mut w, Key::Num0, Modifiers::COMMAND | Modifiers::ALT);
    assert_eq!(times(&w), quarters, "{}", w.studio.status);
    assert!(!w.studio.editing.midi_ops.open);
    assert_eq!(w.studio.history.done(), 1);
    Ok(())
}
#[test]
fn input_quantize_has_a_page_and_settings_of_its_own() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..48_000, (2, 2));
    let before = w.studio.doc.clone();
    let grid = Grid::Quarter;
    assert!(w.studio.editing.midi_ops.input(1, grid).is_none());
    w.studio.open_midi_ops(Some(Page::Input));
    w.frame(vec![]);
    w.studio.editing.midi_ops.input.0 = true;
    let sixteenths = w.studio.editing.midi_ops.input(1, grid).unwrap()?;
    assert_eq!((sixteenths.0.lines.note, sixteenths.1), (16, 1));
    // The first field is a tuplet of so many. Enter changes no note, and the
    // window stays.
    write(&mut w, 1, "5");
    key(&mut w, Key::Enter, Modifiers::NONE);
    assert!(w.studio.editing.midi_ops.open);
    assert_eq!(w.studio.doc, before);
    let ops = &mut w.studio.editing.midi_ops;
    let five = ops.input(1, grid).unwrap()?.0;
    assert_eq!(five.lines.tuplet, Some((5, 2)));
    assert_eq!(ops.settings.how(1, grid)?.to.lines.tuplet, None);
    // It can follow a grid of beats, and says so if there is none.
    ops.input.1.note = None;
    assert_eq!(ops.input(1, grid).unwrap()?.0.lines.note, 4);
    let wrong = ops.input(1, Grid::Samples(100)).unwrap().unwrap_err();
    assert!(wrong.to_string().contains("not in bars and beats"));
    Ok(())
}
#[test]
fn the_session_grid_has_to_be_in_beats() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..48_000, (2, 2));
    let before = w.studio.doc.clone();
    w.studio.editing.midi_ops.settings.note = None;
    w.studio.grid = Grid::Samples(100);
    key(&mut w, Key::Num0, Modifiers::COMMAND | Modifiers::ALT);
    assert!(w.studio.status.contains("not in bars and beats"));
    assert_eq!(w.studio.doc, before);
    w.studio.grid = Grid::Quarter;
    key(&mut w, Key::Num0, Modifiers::COMMAND | Modifiers::ALT);
    assert_eq!(times(&w)[1], (480, 600), "{}", w.studio.status);
    Ok(())
}
#[test]
fn a_marked_quantize_value_stops_the_key_too() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..48_000, (2, 2));
    let before = w.studio.doc.clone();
    w.studio.editing.midi_ops.settings.note = Some((4, Shape::Straight));
    w.studio.open_midi_ops(Some(Page::Quantize));
    w.frame(vec![]);
    write(&mut w, 1, "many");
    key(&mut w, Key::Enter, Modifiers::NONE);
    assert!(wrong(&w));
    w.studio.editing.midi_ops.open = false;
    w.frame(vec![]);
    w.studio.quantize_now();
    w.frame(vec![]);
    assert_eq!(w.studio.doc, before);
    assert!(w.studio.editing.midi_ops.open);
    assert!(w.studio.status.contains("marked"), "{}", w.studio.status);
    Ok(())
}
#[test]
fn quantize_takes_clips_and_notes_together() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let clip = &mut doc.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (20_000, 0, 2_000);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    mark(&mut w, 0..48_000, (0, 2));
    let set = |o: &mut Window| {
        o.settings.note = Some((4, Shape::Straight));
        o.settings.audio = true;
    };
    press(&mut w, Page::Quantize, set);
    let start = |w: &Shown| w.studio.doc.as_ref().unwrap().tracks[0].clips[0].start;
    assert_eq!(start(&w), 24_000, "{}", w.studio.status);
    assert_eq!(times(&w)[1], (480, 600));
    assert!(
        w.studio.status.ends_with("and 4 notes"),
        "{}",
        w.studio.status
    );
    assert_eq!(w.studio.history.done(), 1);
    w.studio.action(Action::Undo(false));
    // Only the clips are in this one.
    mark(&mut w, 0..48_000, (0, 0));
    press(&mut w, Page::Quantize, set);
    assert_eq!((start(&w), times(&w)[1]), (24_000, (240, 360)));
    Ok(())
}
#[test]
fn a_performance_comes_back_with_its_clips_or_is_kept() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let clip = &mut doc.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (20_000, 0, 2_000);
    // Edits only make a track longer.
    let midi = doc.tracks[2].midi.as_mut().unwrap();
    let events = std::sync::Arc::make_mut(&mut midi.events);
    events.last_mut().unwrap().tick = 2_000;
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc.clone(), path, pool)?;
    let start = |w: &Shown| w.studio.doc.as_ref().unwrap().tracks[0].clips[0].start;
    let quantize = |w: &mut Shown| {
        mark(w, 0..96_000, (0, 2));
        press(w, Page::Quantize, |o| {
            o.settings.note = Some((4, Shape::Straight));
            o.settings.audio = true;
        });
        mark(w, 0..96_000, (0, 2));
        assert_eq!((start(w), times(w)[1]), (24_000, (480, 600)));
    };
    quantize(&mut w);
    press(&mut w, Page::Restore, |_| ());
    assert_eq!(w.studio.status, "Restored 2 clips and 4 notes");
    assert_eq!(w.studio.doc, Some(doc));
    assert_eq!(w.studio.history.done(), 2);
    // Only the timing was changed.
    quantize(&mut w);
    press(&mut w, Page::Flatten, |o| o.performed.timing = false);
    assert_eq!(w.studio.status, "Nothing to change in the selection");
    press(&mut w, Page::Flatten, |o| o.performed.timing = true);
    assert_eq!(w.studio.status, "Flattened 2 clips and 4 notes");
    press(&mut w, Page::Restore, |_| ());
    assert_eq!((start(&w), times(&w)[1]), (24_000, (480, 600)));
    // Nothing is chosen.
    let window = &mut w.studio.editing.midi_ops;
    window.performed = Performed {
        timing: false,
        duration: false,
        velocity: false,
        pitch: false,
    };
    press(&mut w, Page::Restore, |_| ());
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    Ok(())
}
#[test]
fn notes_chosen_by_hand_are_quantized_without_clips() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let clip = &mut doc.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (20_000, 0, 2_000);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc.clone(), path, pool)?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    let set = |o: &mut Window| {
        o.settings.note = Some((4, Shape::Straight));
        o.settings.audio = true;
    };
    let start = |w: &Shown| w.studio.doc.as_ref().unwrap().tracks[0].clips[0].start;
    // The clip alone.
    press(&mut w, Page::Quantize, set);
    assert_eq!((start(&w), times(&w)[1]), (24_000, (240, 360)));
    w.studio.action(Action::Undo(false));
    // One note, which stays chosen.
    let notes = Notes::from([(2, 2)]);
    w.studio.selection = Some((0, 0));
    w.studio.editors.edit.choose(&doc, notes);
    press(&mut w, Page::Quantize, set);
    assert_eq!(w.studio.status, "Quantized 1 note");
    assert_eq!((start(&w), times(&w)[1]), (20_000, (480, 600)));
    assert_eq!(w.studio.picked_notes()?.len(), 1);
    assert!(w.studio.span.is_none());
    Ok(())
}
/// Choose the second note in a MIDI Editor.
fn choose_in_a_window(w: &mut Shown) {
    let doc = w.studio.doc.clone().unwrap();
    w.studio.open_midi_editor(2);
    let mut ed = w.studio.editors.open.pop().unwrap();
    ed.hand.choose(&doc, Notes::from([(2, 2)]));
    w.studio.note_turn(&mut ed);
    w.studio.editors.open.push(ed);
}
#[test]
fn only_the_user_makes_a_range_the_last_choice() -> Result<()> {
    type Step = fn(&mut Shown);
    let freeze: Step = |w| {
        for frozen in [true, false] {
            w.studio.press_render(0, freeze::Press::Toggle);
            for _ in 0..2_000 {
                w.frame(vec![]);
                if !w.studio.taken() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let doc = w.studio.doc.as_ref().unwrap();
            assert_eq!(doc.tracks[0].frozen.is_some(), frozen);
        }
    };
    let zoom: Step = |w| {
        w.studio.zooming.toggle.choices.collapse = true;
        w.studio.toggle_zoom();
        assert!(w.studio.span.as_ref().unwrap().range().is_empty());
        w.studio.toggle_zoom();
    };
    // The transport moves the insertion point between the two.
    let rolled: Step = |w| {
        w.studio.zooming.toggle.choices.collapse = true;
        w.studio.toggle_zoom();
        w.studio.cursor = 30_000;
        w.studio.settle_point();
        w.studio.toggle_zoom();
    };
    // A command from the menu of another track that does not work.
    let menu: Step = |w| {
        w.studio.track_do_on(1, board::Do::Rename);
        assert!(w.studio.board.before.is_some());
        w.studio.board.dialog = None;
        w.studio.choose_again();
    };
    for step in [freeze, zoom, rolled, menu] {
        let mut w = window()?;
        mark(&mut w, 0..5_000, (0, 2));
        choose_in_a_window(&mut w);
        let range = w.studio.span.clone();
        step(&mut w);
        assert_eq!(w.studio.span, range);
        let set = |o: &mut Window| o.settings.note = Some((1, Shape::Straight));
        press(&mut w, Page::Quantize, set);
        assert_eq!(w.studio.status, "Quantized 1 note");
        assert_ne!(times(&w), [(0, 120), (240, 360), (480, 600), (720, 840)]);
        // Drawn by hand, the same range comes first again. Its note is on a
        // line already, so nothing else moves.
        let now = times(&w);
        w.studio.mark(range.unwrap())?;
        w.studio.picked();
        press(&mut w, Page::Quantize, set);
        assert_eq!(times(&w), now, "{}", w.studio.status);
    }
    Ok(())
}
#[test]
fn edits_elsewhere_leave_notes_the_last_choice() -> Result<()> {
    type Step = fn(&mut Shown) -> Result<()>;
    let level: Step = |w| {
        let mut doc = w.studio.doc.clone().unwrap();
        doc.tracks[0].gain = 0.5;
        let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
        w.studio.refresh(doc, path, pool)
    };
    let inactive: Step = |w| {
        w.studio.rework("Made inactive", |d, _, _| {
            let one = std::collections::BTreeSet::from([0]);
            d.set_active(&one, false)?;
            Ok(one)
        })
    };
    // Only the clips are quantized, and the range goes along with them.
    let clips: Step = |w| {
        press(w, Page::Quantize, |o| {
            o.settings.note = Some((4, Shape::Straight));
            (o.settings.audio, o.settings.starts, o.settings.ends) = (true, false, false);
        });
        assert_eq!(w.studio.status, "Quantized 1 clip");
        Ok(())
    };
    let copied: Step = |w| {
        w.studio.action(Action::Duplicate);
        assert!(!w.studio.status.starts_with("Error"), "{}", w.studio.status);
        Ok(())
    };
    for step in [level, inactive, clips, copied] {
        let mut w = window()?;
        let mut doc = w.studio.doc.clone().unwrap();
        let clip = &mut doc.tracks[0].clips[0];
        (clip.start, clip.offset, clip.frames) = (20_000, 0, 2_000);
        let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
        w.studio.refresh(doc.clone(), path, pool)?;
        // A note in the Edit window, a range, and then the note in a window.
        w.studio.editors.edit.choose(&doc, Notes::from([(2, 0)]));
        mark(&mut w, 19_000..23_000, (0, 0));
        choose_in_a_window(&mut w);
        step(&mut w)?;
        let change = Change::Transpose(brotools_engine::Pitch::By(12));
        w.studio.action(Action::Command(Command::Notes(change)));
        let keys = notes(&w).into_iter().map(|n| n.0).collect::<Vec<_>>();
        assert_eq!(keys, [60, 74, 64, 65], "{}", w.studio.status);
    }
    Ok(())
}
/// Click so many times at one place, all within one frame.
fn click(w: &mut Shown, at: egui::Pos2, times: usize, modifiers: Modifiers) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    w.run(vec![egui::Event::PointerMoved(at)], modifiers);
    let clicks = (0..times).flat_map(|_| [button(true), button(false)]);
    w.run(clicks.collect(), modifiers);
    w.frame(vec![]);
}
fn octave_up(w: &mut Shown) -> Vec<u8> {
    let change = Change::Transpose(brotools_engine::Pitch::By(12));
    w.studio.action(Action::Command(Command::Notes(change)));
    notes(w).into_iter().map(|n| n.0).collect()
}
#[test]
fn a_flag_on_the_ruler_and_a_memory_location_are_choices() -> Result<()> {
    let location = |name: &str| brotools_engine::Location {
        number: 1,
        name: name.into(),
        start: 24_000,
        end: None,
        comments: String::new(),
        general: Default::default(),
    };
    for flag in [true, false] {
        let mut w = window()?;
        w.studio.doc.as_mut().unwrap().locations = vec![location("Verse")];
        w.studio.show.markers = true;
        w.frame(vec![]);
        let doc = w.studio.doc.clone().unwrap();
        (w.studio.span, w.studio.selection) = (None, None);
        w.studio.editors.edit.choose(&doc, Notes::from([(2, 0)]));
        choose_in_a_window(&mut w);
        if flag {
            // The markers are the last ruler.
            let y = w.studio.show.rulers() - 8.;
            let at = egui::pos2(w.at(0.5, 0, 0.).x, y);
            click(&mut w, at, 1, Modifiers::NONE);
        } else {
            w.studio.recall(&location("Verse"));
        }
        assert_eq!(w.studio.cursor, 24_000);
        assert_eq!(octave_up(&mut w), [72, 62, 64, 65], "{}", w.studio.status);
    }
    Ok(())
}
#[test]
fn a_click_that_changes_no_notes_still_chooses_the_track() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 0..5_000, (0, 2));
    choose_in_a_window(&mut w);
    w.studio.tool = tools::Tool::Trim;
    let at = w.at(0.95, 2, 0.5);
    click(&mut w, at, 1, Modifiers::NONE);
    assert_eq!(w.studio.paste_target, Some(2));
    assert_eq!(octave_up(&mut w), [72, 62, 64, 65], "{}", w.studio.status);
    Ok(())
}
#[test]
fn a_clip_opened_with_alt_held_is_the_last_choice() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let clip = &mut doc.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (19_000, 0, 4_000);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    (w.studio.span, w.studio.selection) = (None, None);
    choose_in_a_window(&mut w);
    w.studio.tool = tools::Tool::Select;
    let at = w.at(21_000. / 48_000., 0, 0.7);
    click(&mut w, at, 2, Modifiers::ALT);
    assert_eq!(w.studio.selection, Some((0, 0)));
    assert!(w.studio.inspector.take().is_some());
    let before = times(&w);
    press(&mut w, Page::Quantize, |o| {
        o.settings.note = Some((4, Shape::Straight));
        o.settings.audio = true;
    });
    assert_eq!(w.studio.status, "Quantized 1 clip");
    assert_eq!(times(&w), before);
    Ok(())
}
#[test]
fn a_clip_that_cannot_be_quantized_does_not_fall_back_on_older_notes() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    doc.group_clips(&std::collections::BTreeSet::from([0, 1]), 0..48_000, None)?;
    doc.tracks[1].props.hidden = true;
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    (w.studio.span, w.studio.selection) = (None, None);
    choose_in_a_window(&mut w);
    assert_eq!(w.studio.picked_notes()?.len(), 1);
    // The clip is chosen after the note.
    w.studio.picked();
    w.studio.selection = Some((0, 0));
    let before = times(&w);
    press(&mut w, Page::Quantize, |o| {
        o.settings.note = Some((4, Shape::Straight));
        o.settings.audio = true;
    });
    assert_eq!((times(&w), w.studio.history.done()), (before, 0));
    assert!(w.studio.status.contains("hidden"), "{}", w.studio.status);
    Ok(())
}
#[test]
fn quantized_notes_do_not_bring_other_clips_into_the_selection() -> Result<()> {
    for audio in [true, false] {
        let mut w = window()?;
        let mut doc = w.studio.doc.clone().unwrap();
        let clip = &mut doc.tracks[0].clips[0];
        (clip.start, clip.offset, clip.frames) = (18_100, 0, 800);
        let midi = doc.tracks[2].midi.as_mut().unwrap();
        let events = std::sync::Arc::make_mut(&mut midi.events);
        (events[2].tick, events[3].tick) = (400, 470);
        let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
        w.studio.refresh(doc, path, pool)?;
        mark(&mut w, 19_000..23_000, (0, 2));
        press(&mut w, Page::Quantize, |o| {
            o.settings.note = Some((16, Shape::Straight));
            o.settings.audio = audio;
        });
        assert_eq!(w.studio.status, "Quantized 1 note");
        // The note went ahead of the clip, to 18,000.
        assert_eq!(w.studio.picked_notes()?.len(), 1);
        let picked = w.studio.work().map_or(0, |a| a.clips.len());
        assert_eq!(picked, 0, "{:?}", w.studio.span);
    }
    Ok(())
}
#[test]
fn the_selection_goes_along_with_quantized_notes_and_clips() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let clip = &mut doc.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (20_000, 0, 2_000);
    // The second note begins where the clip does.
    let midi = doc.tracks[2].midi.as_mut().unwrap();
    let events = std::sync::Arc::make_mut(&mut midi.events);
    (events[2].tick, events[3].tick) = (400, 470);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    mark(&mut w, 19_000..23_000, (0, 2));
    w.studio.editing.midi_ops.settings.note = Some((4, Shape::Straight));
    // At quarters another note begins with it, so nothing stays selected.
    w.studio.editing.midi_ops.settings.audio = true;
    let picked = w.studio.picked_notes()?;
    assert_eq!(picked.len(), 1);
    press(&mut w, Page::Quantize, |_| ());
    assert_eq!(w.studio.status, "Quantized 1 clip and 1 note");
    assert!(w.studio.span.as_ref().is_none_or(|s| s.range().is_empty()));
    w.studio.action(Action::Undo(false));
    // At sixteenths they have a place of their own.
    mark(&mut w, 19_000..23_000, (0, 2));
    press(&mut w, Page::Quantize, |o| {
        o.settings.note = Some((16, Shape::Straight));
    });
    let start = w.studio.doc.as_ref().unwrap().tracks[0].clips[0].start;
    assert_eq!(start, 18_000, "{}", w.studio.status);
    let range = w.studio.span.as_ref().unwrap().range();
    assert!(range.start <= 18_000 && range.end >= 20_000, "{range:?}");
    assert_eq!(w.studio.picked_notes()?.len(), 1);
    // A range that still holds the same is left alone.
    mark(&mut w, 0..48_000, (2, 2));
    press(&mut w, Page::Quantize, |o| o.settings.audio = false);
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..48_000);
    Ok(())
}
/// Apply the page for picking notes with these settings.
fn pick(w: &mut Shown, set: impl FnOnce(&mut Picking)) {
    w.studio.open_midi_ops(Some(Page::Pick));
    set(&mut w.studio.editing.midi_ops.picking);
    w.frame(vec![]);
    w.studio.change_notes(Page::Pick);
    w.frame(vec![]);
}
fn chosen_keys(w: &Shown) -> Vec<u8> {
    let events = &w.studio.doc.as_ref().unwrap().tracks[2];
    let events = &events.midi.as_ref().unwrap().events;
    let chosen = w.studio.editors.edit.chosen.iter();
    chosen.map(|&(_, on)| events[on].data[0]).collect()
}
#[test]
fn picked_notes_are_what_the_next_operation_changes() -> Result<()> {
    let mut w = window()?;
    let steps = w.studio.history.done();
    mark(&mut w, 0..48_000, (2, 2));
    pick(&mut w, |p| {
        p.way = Way::Between;
        p.between = (62, 64);
    });
    assert_eq!(chosen_keys(&w), [62, 64], "{}", w.studio.status);
    assert_eq!(w.studio.status, "Selected 2 notes");
    // Only the selection changed.
    assert_eq!((w.studio.history.done(), &w.studio.span), (steps, &None));
    // Picking again goes on from what is selected.
    pick(&mut w, |p| {
        p.position = (true, (QUARTER + 900, 2 * QUARTER))
    });
    assert_eq!(chosen_keys(&w), [64], "{}", w.studio.status);
    press(&mut w, Page::Transpose, |p| {
        (p.way, p.to) = (Move::To, 70);
    });
    let keys: Vec<_> = notes(&w).iter().map(|n| n.0).collect();
    assert_eq!(keys, [60, 62, 70, 65]);
    // Nothing fits, so what is selected stays.
    pick(&mut w, |p| p.between = (1, 2));
    assert_eq!(chosen_keys(&w), [70]);
    assert!(w.studio.status.contains("no notes meet"));
    Ok(())
}
#[test]
fn a_track_that_was_clicked_gives_all_its_notes() -> Result<()> {
    let mut w = window()?;
    w.studio.paste_target = Some(2);
    pick(&mut w, |p| p.way = Way::Bottom);
    assert_eq!(chosen_keys(&w), [60, 62, 64, 65], "{}", w.studio.status);
    // Not beside a range, nor on an audio track.
    w.studio.editors.edit.let_go();
    mark(&mut w, 0..12_000, (2, 2));
    w.studio.paste_target = Some(2);
    pick(&mut w, |_| {});
    assert_eq!(chosen_keys(&w), [60]);
    w.studio.editors.edit.let_go();
    w.studio.paste_target = Some(0);
    pick(&mut w, |_| {});
    assert!(chosen_keys(&w).is_empty());
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    Ok(())
}
#[test]
fn notes_picked_in_a_midi_editor_stay_in_it() -> Result<()> {
    let mut w = window()?;
    choose_in_a_window(&mut w);
    let hand = |w: &Shown| w.studio.editors.open[0].hand.chosen.clone();
    let before = hand(&w);
    assert!(!before.is_empty());
    pick(&mut w, |_| {});
    assert_eq!(hand(&w), before, "{}", w.studio.status);
    assert!(w.studio.editors.edit.chosen.is_empty());
    assert!(w.studio.by_hand());
    Ok(())
}
#[test]
fn split_notes_go_to_the_clipboard_or_to_new_tracks() -> Result<()> {
    let mut w = window()?;
    let first = w.studio.doc.clone().unwrap();
    let steps = w.studio.history.done();
    let names = |w: &Shown| {
        let tracks = &w.studio.doc.as_ref().unwrap().tracks;
        tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>()
    };
    // Copied, and pasted again at the cursor.
    mark(&mut w, 0..48_000, (2, 2));
    pick(&mut w, |p| {
        (p.split, p.way, p.between) = (true, Way::Between, (62, 64));
    });
    assert_eq!(w.studio.status, "Copied 2 notes");
    assert_eq!(w.studio.doc.as_ref(), Some(&first));
    assert!(w.studio.editors.held.is_some());
    // Cut is one step.
    pick(&mut w, |p| p.cut = true);
    let keys = |w: &Shown| notes(w).iter().map(|n| n.0).collect::<Vec<_>>();
    assert_eq!(
        (keys(&w), w.studio.history.done()),
        (vec![60, 65], steps + 1)
    );
    w.studio.span = None;
    w.studio.selection = None;
    w.studio.cursor = 48_000;
    w.studio.paste_target = Some(2);
    w.studio.paste_notes()?;
    assert_eq!(keys(&w), [60, 65, 62, 64]);
    w.studio.action(Action::Recall(steps));
    assert_eq!(w.studio.doc.as_ref(), Some(&first));
    // A track for each pitch, again in one step.
    mark(&mut w, 0..48_000, (2, 2));
    pick(&mut w, |p| p.to = 2);
    assert_eq!(w.studio.history.done(), steps + 1);
    let all = names(&w);
    assert_eq!(
        all[2..],
        ["Keys", "Keys D3", "Keys E3"],
        "{}",
        w.studio.status
    );
    assert_eq!(keys(&w), [60, 65]);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.doc.as_ref(), Some(&first));
    Ok(())
}
#[test]
fn the_page_for_picking_has_its_key_and_reads_places() -> Result<()> {
    let mut w = window()?;
    key(&mut w, Key::Y, Modifiers::ALT);
    assert!(w.studio.editing.midi_ops.open);
    assert_eq!(w.studio.editing.midi_ops.page, Page::Pick);
    let page = &mut w.studio.editing.midi_ops.picking;
    page.position = (true, (QUARTER, 2 * QUARTER + 480));
    let (by, to) = page.what();
    assert_eq!((by.position, to), (Some(((1, 0), (2, 480))), None));
    Ok(())
}
#[test]
fn notes_that_could_not_be_pasted_are_not_cut() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let events = &mut doc.tracks[2].midi.as_mut().unwrap().events;
    let events = Arc::make_mut(events);
    let end = events.len() - 1;
    events[end].tick = 1_000;
    events.insert(end, event(980, 0x90, &[70, 64]));
    events.insert(end + 1, event(980, 0x80, &[70, 0]));
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc.clone(), path, pool)?;
    let steps = w.studio.history.done();
    for cut in [false, true] {
        w.studio.paste_target = Some(2);
        w.studio.span = None;
        pick(&mut w, |p| (p.split, p.cut) = (true, cut));
        assert!(w.studio.status.contains("one tick"), "{}", w.studio.status);
        assert_eq!(w.studio.doc.as_ref(), Some(&doc));
        assert_eq!(w.studio.history.done(), steps);
        assert!(w.studio.editors.held.is_none());
    }
    // Without that one it works.
    pick(&mut w, |p| p.duration = (true, (1, QUARTER)));
    assert_eq!(w.studio.status, "Cut 4 notes");
    Ok(())
}
#[test]
fn the_toolbar_turns_input_quantize_and_opens_its_page() -> Result<()> {
    use egui::{Event, PointerButton};
    for wide in [1_920., 1_200., 960.] {
        let mut w = window()?;
        let bar = &w.studio.toolbars.edit;
        let all = bar.places(wide, toolbar::HIGH, toolbar::size).list;
        let group = all
            .iter()
            .find(|p| bar.part(p.0) == toolbar::Part::Quantize);
        let at = quantize_bar::input_spots(group.expect("the group is shown").1.min)[0];
        let before = w.studio.doc.clone();
        let ctx = egui::Context::default();
        let mut time = 0.;
        let mut click = |studio: &mut Studio, button| {
            let press = |pressed| Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            for event in [Event::PointerMoved(at), press(true), press(false)] {
                time += 0.1;
                let size = egui::vec2(wide, 540.);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(time),
                    events: vec![event],
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| studio.toolbar(ui));
                });
            }
        };
        for on in [true, false, true] {
            click(&mut w.studio, PointerButton::Primary);
            assert_eq!(w.studio.editing.midi_ops.input.0, on, "{wide}");
        }
        assert!(!w.studio.editing.midi_ops.open);
        click(&mut w.studio, PointerButton::Secondary);
        let ops = &w.studio.editing.midi_ops;
        assert!(ops.open && ops.page == Page::Input && ops.input.0, "{wide}");
        assert_eq!(w.studio.doc, before);
    }
    Ok(())
}

#[test]
fn the_toolbar_tells_of_every_option_it_does_not_show() {
    let shown = Settings {
        strength: (true, 50),
        swing: (true, 50),
        note: None,
        ..Default::default()
    };
    assert!(!shown.has_more());
    let turn: [fn(&mut Settings); 5] = [
        |s| s.tuplet.0 = true,
        |s| s.offset.0 = true,
        |s| s.include.0 = true,
        |s| s.exclude.0 = true,
        |s| s.random.0 = true,
    ];
    for (n, turn) in turn.into_iter().enumerate() {
        let mut more = shown.clone();
        turn(&mut more);
        assert!(more.has_more(), "{n}");
    }
}

#[test]
fn a_field_left_with_its_page_or_window_keeps_what_was_written() -> Result<()> {
    // Another page, the window closed, and the key while it is written in.
    for how in 0..3 {
        let mut w = window()?;
        mark(&mut w, 12_000..36_000, (2, 2));
        w.studio.editing.midi_ops.settings.note = Some((1, Shape::Straight));
        w.studio.open_midi_ops(Some(Page::Quantize));
        w.studio.editing.midi_ops.settings.tuplet = (true, (3, 2));
        w.frame(vec![]);
        w.frame(vec![]);
        let before = w.studio.doc.clone();
        write(&mut w, 1, "many");
        match how {
            0 => w.studio.open_midi_ops(Some(Page::Transpose)),
            1 => w.studio.editing.midi_ops.open = false,
            _ => {}
        }
        if how < 2 {
            w.frame(vec![]);
            w.frame(vec![]);
        }
        w.studio.editing.midi_ops.now = true;
        w.frame(vec![]);
        assert_eq!(w.studio.doc, before, "{how}");
        assert!(w.studio.status.starts_with("Error"), "{how}");
        let ops = &w.studio.editing.midi_ops;
        assert!(ops.open && ops.page == Page::Quantize, "{how}");
        w.frame(vec![]);
        assert!(wrong(&w), "{how}");
        // The text is still there to be put right.
        if how < 2 {
            let all = Typed::of(&w.ctx).wrong;
            assert!(all.values().any(|w| w.0 == "many"), "{how}");
            go(&mut w, 1);
        }
        rewrite(&mut w, "5");
        key(&mut w, Key::Enter, Modifiers::NONE);
        w.frame(vec![]);
        assert!(!wrong(&w), "{how}");
        assert_eq!(w.studio.editing.midi_ops.settings.tuplet.1, (5, 2), "{how}");
    }
    // Escape takes it back, and a page left after that has nothing to keep.
    let mut w = window()?;
    w.studio.open_midi_ops(Some(Page::Quantize));
    w.studio.editing.midi_ops.settings.tuplet = (true, (3, 2));
    w.frame(vec![]);
    w.frame(vec![]);
    write(&mut w, 1, "many");
    key(&mut w, Key::Escape, Modifiers::NONE);
    w.studio.open_midi_ops(Some(Page::Transpose));
    w.frame(vec![]);
    w.studio.open_midi_ops(Some(Page::Quantize));
    w.frame(vec![]);
    w.frame(vec![]);
    assert!(!wrong(&w));
    assert_eq!(w.studio.editing.midi_ops.settings.tuplet.1, (3, 2));
    Ok(())
}

#[test]
fn a_take_is_not_quantized_with_a_value_that_cannot_be_read() -> Result<()> {
    let grid = Grid::default();
    // Left with Enter, still being written, and with the window or page gone.
    for how in 0..4 {
        let mut w = window()?;
        w.studio.open_midi_ops(Some(Page::Input));
        w.studio.editing.midi_ops.input.0 = true;
        w.frame(vec![]);
        w.frame(vec![]);
        let fine = |w: &Shown| w.studio.editing.midi_ops.input(1, grid).unwrap().is_ok();
        assert!(fine(&w));
        write(&mut w, 1, "many");
        if how > 0 {
            key(&mut w, Key::Enter, Modifiers::NONE);
            w.frame(vec![]);
        }
        assert!(wrong(&w) && !fine(&w), "{how}");
        match how {
            2 => w.studio.editing.midi_ops.open = false,
            3 => w.studio.open_midi_ops(Some(Page::Transpose)),
            _ => {}
        }
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(!fine(&w), "{how}");
        // It counts again once it is put right.
        w.studio.open_midi_ops(Some(Page::Input));
        w.frame(vec![]);
        if how > 0 {
            go(&mut w, 1);
        }
        rewrite(&mut w, "3");
        key(&mut w, Key::Enter, Modifiers::NONE);
        w.frame(vec![]);
        assert!(!wrong(&w) && fine(&w), "{how}");
        // Off is off.
        w.studio.editing.midi_ops.input.0 = false;
        assert!(w.studio.editing.midi_ops.input(1, grid).is_none());
    }
    Ok(())
}
#[test]
fn a_field_hidden_by_a_dialog_keeps_what_was_written() -> Result<()> {
    let mut w = window()?;
    mark(&mut w, 12_000..36_000, (2, 2));
    w.studio.editing.midi_ops.settings.note = Some((1, Shape::Straight));
    w.studio.editing.midi_ops.settings.tuplet = (true, (3, 2));
    w.studio.open_midi_ops(Some(Page::Quantize));
    w.frame(vec![]);
    w.frame(vec![]);
    let before = w.studio.doc.clone();
    write(&mut w, 1, "many");
    w.frame(vec![]);
    // It has the keyboard for as long as nothing hides it.
    assert!(Typed::of(&w.ctx).wrong.is_empty() && w.ctx.wants_keyboard_input());
    w.studio.choose([0, 1].into());
    w.studio.group_act(groups::Act::New)?;
    for _ in 0..4 {
        w.frame(vec![]);
    }
    assert!(w.studio.board.dialog.take().is_some());
    w.frame(vec![]);
    assert!(wrong(&w));
    // Writing in the second field of the tuplet leaves the first one marked.
    write(&mut w, 2, "5");
    mark(&mut w, 12_000..36_000, (2, 2));
    w.studio.quantize_now();
    w.frame(vec![]);
    assert_eq!(w.studio.doc, before);
    assert!(w.studio.status.starts_with("Error"));
    let all = Typed::of(&w.ctx).wrong;
    assert!(all.values().any(|w| w.0 == "many"));
    Ok(())
}
#[test]
fn another_session_starts_with_clean_fields() -> Result<()> {
    for revert in [false, true] {
        let mut w = window()?;
        w.studio.run(Action::Save(false))?;
        let path = w.studio.path.clone();
        w.studio.editing.midi_ops.settings.tuplet = (true, (3, 2));
        w.studio.open_midi_ops(Some(Page::Quantize));
        w.frame(vec![]);
        w.frame(vec![]);
        write(&mut w, 1, "many");
        w.studio.open_midi_ops(Some(Page::Transpose));
        w.frame(vec![]);
        assert!(Typed::of(&w.ctx).unread(Page::Quantize));
        match revert {
            true => w.studio.revert()?,
            false => w.studio.run(Action::Open(path))?,
        }
        w.frame(vec![]);
        w.frame(vec![]);
        mark(&mut w, 12_000..36_000, (2, 2));
        w.studio.editing.midi_ops.settings.note = Some((1, Shape::Straight));
        let before = w.studio.doc.clone();
        w.studio.quantize_now();
        w.frame(vec![]);
        assert_ne!(w.studio.doc, before, "{revert} {}", w.studio.status);
    }
    Ok(())
}
#[test]
fn a_mark_on_another_page_does_not_stop_the_quantize_key() -> Result<()> {
    for left in [false, true] {
        let mut w = window()?;
        mark(&mut w, 12_000..36_000, (2, 2));
        let before = w.studio.doc.clone();
        w.studio.editing.midi_ops.settings.note = Some((1, Shape::Straight));
        w.studio.open_midi_ops(Some(Page::Velocity));
        w.frame(vec![]);
        w.frame(vec![]);
        write(&mut w, 1, "many");
        if left {
            w.studio.editing.midi_ops.open = false;
            w.frame(vec![]);
        }
        w.studio.quantize_now();
        w.frame(vec![]);
        assert_ne!(w.studio.doc, before, "{left} {}", w.studio.status);
        // It still waits on its own page.
        w.studio.open_midi_ops(Some(Page::Velocity));
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(wrong(&w), "{left}");
    }
    Ok(())
}
#[test]
fn each_grid_value_has_its_own_symbol() {
    let mut to = Settings::default();
    for (part, name) in [
        (1, "note-whole"),
        (2, "note-half"),
        (4, "note-quarter"),
        (8, "note-eighth"),
        (16, "note-sixteenth"),
        (32, "note-thirtysecond"),
        (64, "note-sixtyfourth"),
    ] {
        for shape in [Shape::Straight, Shape::Dotted] {
            to.note = Some((part, shape));
            assert_eq!(to.grid_art(), Some(name));
        }
        assert!(icons::MARKS.iter().any(|(key, _)| *key == name), "{name}");
    }
}
