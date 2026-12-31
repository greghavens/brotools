//! The MIDI Event List while the session plays and records, on the simulated
//! interface.
use super::*;
use brotools_engine::midi::NoteEdit;

/// The track of notes behind those of the desk.
const KEYS: usize = 4;

fn desk() -> Result<Desk> {
    let mut desk = Desk::new()?;
    let studio = &mut desk.studio;
    studio.add_midi(None)?;
    let all = [60, 62].map(|key| {
        let note = NoteEdit {
            channel: 0,
            key,
            velocity: 90,
            tick: u64::from(key - 60) * 100,
            length: 100,
        };
        (KEYS, (None, Some(note)))
    });
    studio.edit_midi(|doc| midi_edit::write(doc, all.to_vec()))?;
    studio.history = History::default();
    studio.open_event_list(Some(KEYS));
    Ok(desk)
}
fn keys(desk: &Desk) -> Vec<u8> {
    let all = desk.studio.score.notes[KEYS].iter();
    all.map(|n| n.key).collect()
}
/// One frame of the list after another, with these keys.
fn press(desk: &mut Desk, ctx: &egui::Context, all: &[egui::Event]) {
    let events = all.iter().map(|e| vec![e.clone()]);
    for events in events.chain([vec![], vec![]]) {
        let held = events.iter().find_map(|e| match e {
            egui::Event::Key { modifiers, .. } => Some(*modifiers),
            _ => None,
        });
        let input = egui::RawInput {
            modifiers: held.unwrap_or_default(),
            events,
            ..Default::default()
        };
        _ = ctx.run(input, |ctx| {
            let panel = egui::CentralPanel::default();
            panel.show(ctx, |ui| desk.studio.event_list(ui, true));
        });
    }
}
fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}
/// Selects the first note, goes to its pitch and types another one.
fn retype(desk: &mut Desk, ctx: &egui::Context) {
    use egui::{Event::Text, Key, Modifiers};
    let none = Modifiers::NONE;
    let all = [
        key(Key::ArrowUp, none),
        key(Key::ArrowUp, none),
        key(Key::Enter, Modifiers::COMMAND),
        key(Key::ArrowRight, none),
        Text("50".into()),
        key(Key::Enter, none),
    ];
    press(desk, ctx, &all);
}

#[test]
fn an_edit_during_playback_does_what_the_note_editor_does() -> Result<()> {
    let mut plays = Vec::new();
    for by_list in [true, false] {
        let mut desk = desk()?;
        let ctx = egui::Context::default();
        press(&mut desk, &ctx, &[]);
        desk.studio.run(Action::Play)?;
        desk.step(10);
        assert!(desk.studio.playback.is_some());
        if by_list {
            // Selecting leaves the transport alone.
            let at = desk.studio.cursor;
            press(
                &mut desk,
                &ctx,
                &[key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            );
            assert!(desk.studio.playback.is_some() && desk.studio.cursor == at);
            retype(&mut desk, &ctx);
        } else {
            let doc = desk.studio.doc.as_ref().unwrap();
            let on = desk.studio.score.notes[KEYS][0].on;
            let note = roll::read(doc, &desk.studio.score, (KEYS, on)).unwrap();
            let new = NoteEdit { key: 50, ..note };
            let edit = vec![(KEYS, (Some(on), Some(new)))];
            desk.studio.edit_midi(|doc| midi_edit::write(doc, edit))?;
        }
        assert_eq!(keys(&desk), [50, 62], "{}", desk.studio.status);
        assert_eq!(desk.studio.history.done(), 1);
        plays.push(desk.studio.playback.is_some());
        desk.studio.run(Action::Undo(false))?;
        assert_eq!(keys(&desk), [60, 62]);
    }
    assert_eq!(plays[0], plays[1]);
    Ok(())
}
#[test]
fn nothing_is_edited_during_a_take() -> Result<()> {
    use egui::{Key, Modifiers};
    let mut desk = desk()?;
    let ctx = egui::Context::default();
    press(&mut desk, &ctx, &[]);
    // A value that was open when the take began.
    let none = Modifiers::NONE;
    let open = [
        key(Key::ArrowDown, none),
        key(Key::Enter, Modifiers::COMMAND),
        key(Key::ArrowRight, none),
        egui::Event::Text("50".into()),
    ];
    press(&mut desk, &ctx, &open);
    desk.arm(&[2]);
    desk.record()?;
    desk.step(20);
    let doc = desk.studio.doc.clone();
    press(&mut desk, &ctx, &[key(Key::Enter, none)]);
    assert!(desk.studio.status.ends_with(BUSY), "{}", desk.studio.status);
    press(&mut desk, &ctx, &[key(Key::Escape, none)]);
    let all = [
        key(Key::ArrowDown, none),
        key(Key::Enter, Modifiers::COMMAND),
        key(Key::N, Modifiers::COMMAND),
        key(Key::A, Modifiers::COMMAND),
        key(Key::Delete, none),
    ];
    for one in all {
        press(&mut desk, &ctx, &[one]);
        assert!(desk.studio.doc == doc && desk.studio.tape.live.is_some());
    }
    assert!(desk.studio.status.ends_with(BUSY));
    // The take goes on, and the list works again after it.
    desk.step(10);
    desk.studio.run(Action::Play)?;
    desk.land();
    assert_eq!(desk.studio.status, "Recorded 1 track");
    retype(&mut desk, &ctx);
    assert_eq!(keys(&desk), [50, 62], "{}", desk.studio.status);
    Ok(())
}
