//! Controls of plug-ins that are written, on simulated streams.
use super::super::super::hear::tests::Room;
use super::super::tests::{doc, mode, release};
use super::*;

const GAIN: What = What::Plugin(0, 0);

/// A trim on the first track, with its gain enabled.
fn room() -> Result<Room> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].inserts = vec![Insert::new("trim")];
    room.studio.enable_plugs(0, &[GAIN], true)?;
    Ok(room)
}
/// As the window of the plug-in does, with the hand still on it.
fn turn(room: &mut Room, db: f32) {
    let studio = &mut room.studio;
    let mut next = studio
        .riding
        .insert_shown(doc_of(studio), 0, 0, studio.cursor)
        .unwrap();
    next.set(&spec("trim").unwrap().params[0], db);
    let rest = studio.turn_plugs(0, 0, &next);
    if rest != doc_of(studio).tracks[0].inserts[0] {
        studio.doc.as_mut().unwrap().tracks[0].inserts[0] = rest;
        studio.update_inserts();
    }
}
fn doc_of(studio: &Studio) -> &Session {
    studio.doc.as_ref().unwrap()
}
fn level(room: &mut Room) -> f32 {
    room.step(8);
    room.studio.meters.clear();
    room.step(4);
    room.level(0)[0][0]
}
fn written(room: &Room, frame: u64) -> f32 {
    let at = doc(room).tracks[0].inserts[0].at(frame);
    at.value(&spec("trim").unwrap().params[0])
}
#[track_caller]
fn near(is: f32, wanted: f32) {
    assert!((is - wanted).abs() < 0.2, "{is} instead of {wanted}");
}

#[test]
fn touch_and_latch_write_a_control() -> Result<()> {
    for how in [AutomationMode::Touch, AutomationMode::Latch] {
        let mut room = room()?;
        mode(&mut room, 0, how);
        let done = room.studio.history.done();
        room.play()?;
        let full = level(&mut room);
        turn(&mut room, -20.);
        let low = level(&mut room);
        assert!((low / full - 0.1).abs() < 0.01, "{low} of {full}");
        room.step(10);
        let to = room.studio.cursor;
        release(&mut room);
        room.step(70);
        near(written(&room, to - 512), -20.);
        let touch = how == AutomationMode::Touch;
        near(
            written(&room, room.studio.cursor - 512),
            if touch { 0. } else { -20. },
        );
        // What was written since the stream was made is heard with it.
        let now = level(&mut room);
        assert!((now / if touch { full } else { low } - 1.).abs() < 0.05);
        room.studio.run(Action::Stop)?;
        assert_eq!(room.studio.history.done(), done + 1);
        assert_eq!(doc(&room).tracks[0].inserts[0].params.get("gain"), None);
        // The next stream has it in its own points.
        room.studio.run(Action::Seek(to - 5_000))?;
        room.play()?;
        assert!((level(&mut room) / full - 0.1).abs() < 0.01);
        room.studio.run(Action::Stop)?;
        room.studio.run(Action::Undo(false))?;
        assert!(!doc(&room).tracks[0].inserts[0].is_ridden());
        let text = serde_json::to_string(doc(&room))?;
        assert_eq!(serde_json::from_str::<Session>(&text)?, *doc(&room));
    }
    Ok(())
}
