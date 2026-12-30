//! Pans that are moved while the session plays, on the same simulated streams.
use super::super::hear::tests::Room;
use super::{
    tests::{change, doc, mode, release},
    *,
};
use brotools_engine::Group;

const TOUCH: AutomationMode = AutomationMode::Touch;
const LATCH: AutomationMode = AutomationMode::Latch;

fn at(left: f32) -> Pan {
    Pan {
        left,
        right: None,
        center: -3.,
    }
}
/// A room whose first two tracks have a pan at the center.
fn room() -> Result<Room> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        for track in &mut doc.tracks[..2] {
            track.pan = Some(at(0.));
        }
    })?;
    Ok(room)
}
/// Turns the knob as the mixer does, with the hand still on it.
fn turn(room: &mut Room, i: usize, left: f32) {
    let now = room.studio.cursor;
    let mut next = room.studio.riding.shown(doc(room), i, now).into_owned();
    next.pan.as_mut().unwrap().left = left;
    room.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
}
/// The strip sends its left input to both sides as this pan does.
#[track_caller]
fn sounds(room: &mut Room, i: usize, left: f32, gain: f32) {
    room.step(4);
    room.studio.meters.clear();
    room.step(4);
    let [before, after] = room.level(i);
    let [sides, _] = at(left).spread();
    for (is, side) in after.into_iter().zip(sides) {
        let (is, wanted) = (is / before[0], side * gain);
        assert!((is - wanted).abs() < 0.01, "{is} instead of {wanted}");
    }
}
#[track_caller]
fn near(is: Option<Pan>, wanted: f32) {
    let is = is.unwrap().left;
    assert!((is - wanted).abs() < 0.01, "{is} instead of {wanted}");
}
fn shown(room: &Room, i: usize) -> Option<Pan> {
    room.studio.riding.place(doc(room), i, room.studio.cursor)
}
fn path(all: &[(u64, f32)]) -> Arc<[PanPoint]> {
    let point = |&(frame, left): &(u64, f32)| PanPoint {
        frame,
        left,
        right: None,
        step: false,
    };
    all.iter().map(point).collect()
}

#[test]
fn touch_writes_a_pan_while_it_is_held() -> Result<()> {
    let mut room = room()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    turn(&mut room, 0, -0.8);
    sounds(&mut room, 0, -0.8, 1.);
    near(shown(&room, 0), -0.8);
    // It is written as it goes, and the knob itself has not moved.
    let track = &doc(&room).tracks[0];
    assert_eq!((track.pan, track.gain_points.len()), (Some(at(0.)), 0));
    near(track.place_at(from + 300), -0.8);
    let to = room.studio.cursor;
    release(&mut room);
    room.step(1);
    let track = doc(&room).tracks[0].clone();
    near(track.place_at(from - 512), 0.);
    near(track.place_at((from + to) / 2), -0.8);
    let half = track.place_at(to + 6_000).unwrap().left;
    assert!(-0.7 < half && half < -0.1, "{half}");
    room.step(60);
    sounds(&mut room, 0, 0., 1.);
    near(shown(&room, 0), 0.);
    // The next stream has it in its own path.
    room.studio.run(Action::Stop)?;
    room.studio.run(Action::Seek(from + 256))?;
    room.play()?;
    sounds(&mut room, 0, -0.8, 1.);
    room.studio.run(Action::Stop)?;
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].pan_points.is_empty());
    Ok(())
}
#[test]
fn a_hand_takes_over_from_a_pan_that_moves() -> Result<()> {
    let mut room = room()?;
    let old = path(&[(0, -1.), (40_000, 1.)]);
    change(&mut room, |doc| {
        doc.tracks[0].pan_points = old.clone();
        doc.tracks[0].props.automation.mode = LATCH;
    })?;
    room.play()?;
    room.step(20);
    let from = room.studio.cursor;
    turn(&mut room, 0, 0.9);
    release(&mut room);
    // Latched, so it stays after the hand has gone.
    sounds(&mut room, 0, 0.9, 1.);
    room.step(30);
    near(shown(&room, 0), 0.9);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    let was = |frame| pan_at(track.pan, &old, frame).unwrap().left;
    near(track.place_at(from / 2), was(from / 2));
    near(track.place_at(from + 4_096), 0.9);
    near(track.place_at(44_000), was(44_000));
    // While it stands still the knob does not write, and says so.
    let before = doc(&room).clone();
    turn(&mut room, 0, 0.);
    release(&mut room);
    assert_eq!(doc(&room), &before);
    let status = &room.studio.status;
    assert!(status.contains("follows its pan automation"), "{status}");
    Ok(())
}
#[test]
fn a_fader_and_a_pan_are_written_side_by_side() -> Result<()> {
    let mut room = room()?;
    mode(&mut room, 0, AutomationMode::TouchLatch);
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    turn(&mut room, 0, 0.6);
    let mut next = (*room.studio.riding.shown(doc(&room), 0, from)).clone();
    next.gain = 0.5;
    room.studio.answer(0, tracks::Ask::Mix(Box::new(next)));
    sounds(&mut room, 0, 0.6, 0.5);
    let to = room.studio.cursor;
    release(&mut room);
    // In this mode only the fader goes back by itself.
    room.step(60);
    sounds(&mut room, 0, 0.6, 1.);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!((track.level_at((from + to) / 2) - 0.5).abs() < 0.01);
    assert!((track.level_at(to + 14_000) - 1.).abs() < 0.01);
    near(track.place_at(to + 14_000), 0.6);
    Ok(())
}
#[test]
fn write_mode_covers_the_pan_too() -> Result<()> {
    let mut room = room()?;
    change(&mut room, |doc| {
        doc.tracks[0].pan = Some(at(-0.5));
        doc.tracks[0].pan_points = path(&[(0, -0.5), (8_000, 1.), (9_000, -0.5)]);
        // This one has a balance, which nothing writes.
        doc.tracks[2].props.automation.mode = AutomationMode::Write;
    })?;
    mode(&mut room, 0, AutomationMode::Write);
    room.play()?;
    room.step(50);
    room.studio.run(Action::Stop)?;
    let tracks = &doc(&room).tracks;
    near(tracks[0].place_at(8_000), -0.5);
    assert_eq!(tracks[0].props.automation.mode, TOUCH);
    assert!(tracks[2].pan.is_none() && tracks[2].pan_points.is_empty());
    Ok(())
}
#[test]
fn a_group_writes_its_pans_where_its_tracks_write() -> Result<()> {
    let mut room = room()?;
    change(&mut room, |doc| {
        let mut group = Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([Attribute::Pan]));
        doc.grouping.groups.push(group);
        for track in &mut doc.tracks {
            track.props.groups.insert(1);
        }
        doc.tracks[1].pan = Some(at(0.2));
        doc.tracks[0].props.automation.mode = TOUCH;
        doc.tracks[1].props.automation.mode = TOUCH;
    })?;
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    turn(&mut room, 0, 0.4);
    sounds(&mut room, 0, 0.4, 1.);
    near(shown(&room, 1), 0.6);
    release(&mut room);
    room.step(1);
    let tracks = &doc(&room).tracks;
    near(tracks[1].place_at(from + 600), 0.6);
    // The balance of the third one simply goes along.
    assert!((tracks[2].balance - 0.4).abs() < 1e-6);
    Ok(())
}
#[test]
fn a_knob_that_never_tells_lets_go_by_itself() -> Result<()> {
    let mut room = room()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    room.studio.riding.hand = Hand::Knob(0, 1);
    turn(&mut room, 0, -0.6);
    room.studio.riding.hand = Hand::Window;
    sounds(&mut room, 0, -0.6, 1.);
    // Neither the mouse nor another desk ends it.
    release(&mut room);
    room.step(1);
    assert!(room.studio.riding.open(0, What::Pan).is_some());
    thread::sleep(surfaces::REST + Duration::from_millis(20));
    room.step(1);
    assert!(room.studio.riding.open(0, What::Pan).is_none());
    room.step(60);
    sounds(&mut room, 0, 0., 1.);
    assert!(!doc(&room).tracks[0].pan_points.is_empty());
    Ok(())
}
#[test]
fn a_pan_with_its_automation_off_is_free_and_writes_nothing() -> Result<()> {
    let mut room = room()?;
    let old = path(&[(0, -1.), (40_000, 1.)]);
    change(&mut room, |doc| doc.tracks[0].pan_points = old.clone())?;
    mode(&mut room, 0, AutomationMode::Off);
    room.play()?;
    room.step(10);
    turn(&mut room, 0, 0.3);
    release(&mut room);
    sounds(&mut room, 0, 0.3, 1.);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert_eq!(track.pan_points, old);
    near(track.place(), 0.3);
    Ok(())
}
#[test]
fn an_edit_in_the_middle_keeps_a_pan_that_was_moved() -> Result<()> {
    let mut room = room()?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(10);
    turn(&mut room, 0, 0.8);
    release(&mut room);
    room.step(4);
    let inside = room.studio.cursor + 1_024;
    // The track also moves to another place.
    let mut next = doc(&room).clone();
    next.tracks.swap(0, 2);
    // The window sees nothing of what is played while the edit is prepared.
    room.stall(10);
    let (file, pool) = (room.studio.path.clone(), room.studio.pool.clone());
    room.studio.editing.carry = true;
    room.studio.refresh(next, file, pool)?;
    near(doc(&room).tracks[2].place_at(inside), 0.8);
    sounds(&mut room, 2, 0.8, 1.);
    room.studio.run(Action::Stop)?;
    near(doc(&room).tracks[2].place_at(inside + 3_072), 0.8);
    Ok(())
}
#[test]
fn the_knob_of_a_desk_keeps_its_own_hand() -> Result<()> {
    use brotools_surface::{Event, StripKey};
    for way in 0..3 {
        let mut room = room()?;
        if way == 2 {
            change(&mut room, |doc| doc.tracks[0].pan = Some(at(0.5)))?;
        }
        mode(&mut room, 0, TOUCH);
        room.play()?;
        room.step(10);
        let track = room.studio.surfaces.ids[0];
        let (event, wanted) = match way {
            0 => (Event::PanTo { track, at: -0.6 }, -0.6),
            1 => (Event::Pan { track, ticks: 20 }, 0.4),
            _ => {
                let key = StripKey::Pot;
                (Event::Strip { track, key }, 0.)
            }
        };
        room.studio.heed(0, event, true);
        near(shown(&room, 0), wanted);
        // The mouse was never on it, so that does not end it.
        release(&mut room);
        room.step(1);
        let hold = room.studio.riding.open(0, What::Pan).unwrap();
        let hands = hold.hands.keys().copied().collect::<Vec<_>>();
        assert_eq!(hands, [Hand::Knob(0, track)]);
        assert_eq!(room.studio.riding.hand, Hand::Window);
    }
    Ok(())
}
