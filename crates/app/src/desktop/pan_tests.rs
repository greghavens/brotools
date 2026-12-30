//! Pans that are moved while the session plays, on the same simulated streams.
use super::super::hear::tests::Room;
use super::{
    tests::{change, doc, mode, pull, release},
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
    assert!(
        room.studio
            .riding
            .open(0, What::Pan(PanSide::Left))
            .is_some()
    );
    thread::sleep(surfaces::REST + Duration::from_millis(20));
    room.step(1);
    assert!(
        room.studio
            .riding
            .open(0, What::Pan(PanSide::Left))
            .is_none()
    );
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
        let hold = room
            .studio
            .riding
            .open(0, What::Pan(PanSide::Left))
            .unwrap();
        let hands = hold.hands.keys().copied().collect::<Vec<_>>();
        assert_eq!(hands, [Hand::Knob(0, track)]);
        assert_eq!(room.studio.riding.hand, Hand::Window);
    }
    Ok(())
}
/// Both tracks have a pan with two sides, and the right one goes across.
fn wide(room: &mut Room) -> Result<Arc<[PanPoint]>> {
    let point = |frame, right| PanPoint {
        frame,
        left: -0.5,
        right: Some(right),
        step: false,
    };
    let old = Arc::<[PanPoint]>::from([point(0, 1.), point(40_000, -1.)]);
    change(room, |doc| {
        doc.tracks[0].pan = Some(Pan {
            right: Some(1.),
            ..at(-0.5)
        });
        doc.tracks[0].pan_points = old.clone();
    })?;
    Ok(old)
}
#[test]
fn one_side_is_written_and_the_other_goes_on() -> Result<()> {
    let mut room = room()?;
    let old = wide(&mut room)?;
    let still = doc(&room).tracks[0].pan;
    let right = |pan: Option<Pan>| pan.unwrap().right.unwrap();
    let was = |frame| right(pan_at(still, &old, frame));
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    for left in [0.1, 0.4, 0.7] {
        turn(&mut room, 0, left);
        room.step(6);
        let now = room.studio.cursor;
        near(shown(&room, 0), left);
        assert!((right(shown(&room, 0)) - was(now)).abs() < 0.01);
    }
    let holds = room.studio.riding.holds.iter().map(|h| h.what);
    assert_eq!(holds.collect::<Vec<_>>(), [What::Pan(PanSide::Left)]);
    let to = room.studio.cursor;
    release(&mut room);
    room.step(20);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    near(track.place_at(to), 0.7);
    for frame in (0..40_000).step_by(500) {
        assert!(
            (right(track.place_at(frame)) - was(frame)).abs() < 0.01,
            "{frame}"
        );
    }
    near(track.place_at(from - 600), -0.5);
    Ok(())
}
#[test]
fn both_sides_are_written_over_each_other() -> Result<()> {
    let mut room = room()?;
    wide(&mut room)?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(10);
    turn(&mut room, 0, 0.6);
    room.step(10);
    let now = room.studio.cursor;
    let mut next = room.studio.riding.shown(doc(&room), 0, now).into_owned();
    next.pan.as_mut().unwrap().right = Some(0.2);
    room.studio.answer(0, tracks::Ask::Mix(Box::new(next)));
    room.step(10);
    let between = room.studio.cursor;
    turn(&mut room, 0, -0.3);
    room.step(10);
    let last = room.studio.cursor;
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    for (frame, left) in [(now, 0.6), (between, 0.6), (last - 100, -0.3)] {
        near(track.place_at(frame), left);
    }
    for frame in [between, last - 100] {
        let right = track.place_at(frame).unwrap().right.unwrap();
        assert!((right - 0.2).abs() < 0.01, "{right}");
    }
    Ok(())
}
/// Holds both sides of a pan still, with so many edits of another track, and
/// returns where the hand let go.
fn hold_both(edits: usize) -> Result<(Room, u64)> {
    let mut room = room()?;
    change(&mut room, |doc| {
        doc.tracks[0].pan = Some(Pan {
            right: Some(0.),
            ..at(0.)
        });
    })?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    let mut next = doc(&room).tracks[0].clone();
    next.pan = Some(Pan {
        right: Some(0.8),
        ..at(-0.8)
    });
    room.studio.answer(0, tracks::Ask::Mix(Box::new(next)));
    // The window looks and writes after every block.
    for n in 0..40 {
        room.step(1);
        if n % 10 == 5 && n / 10 < edits {
            room.studio.editing.carry = true;
            change(&mut room, |doc| doc.tracks[1].name = format!("Edit {n}"))?;
        }
    }
    release(&mut room);
    let to = room.studio.cursor;
    room.studio.run(Action::Stop)?;
    Ok((room, to))
}
#[test]
fn both_sides_held_still_take_few_points_and_go_straight_back() -> Result<()> {
    for edits in 0..4 {
        let (room, to) = hold_both(edits)?;
        let track = &doc(&room).tracks[0];
        let count = track.pan_points.len();
        assert!(count < 12, "{edits}: {count}");
        for ahead in [3_000, 6_000, 9_000] {
            let is = track.place_at(to + ahead).unwrap();
            let far = 0.8 * (1. - ahead as f32 / 12_000.);
            for (is, was) in [(is.left, -far), (is.right.unwrap(), far)] {
                assert!((is - was).abs() < 0.05, "{edits} {ahead}: {is}, not {was}");
            }
        }
    }
    Ok(())
}
/// The first tracks pan together, in modes of their own.
fn band(room: &mut Room, change_more: impl FnOnce(&mut Session)) -> Result<()> {
    change(room, |doc| {
        let mut group = Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([Attribute::Pan]));
        doc.grouping.groups.push(group);
        for track in &mut doc.tracks {
            track.props.groups.insert(1);
        }
        change_more(doc);
    })
}
#[test]
fn a_right_knob_holds_no_mono_track_of_its_group() -> Result<()> {
    let mut room = room()?;
    wide(&mut room)?;
    band(&mut room, |doc| {
        doc.tracks[1].pan_points = path(&[(0, -1.), (40_000, 1.)]);
        for track in &mut doc.tracks[..2] {
            track.props.automation.mode = TOUCH;
        }
    })?;
    room.play()?;
    room.step(10);
    room.studio.touch(0, What::Pan(PanSide::Right));
    assert!(room.studio.riding.is_held(0, What::Pan(PanSide::Right)));
    assert!(room.studio.riding.holds.iter().all(|h| h.track == 0));
    // Nor does the desk that turns both sides hold them for a mono one.
    release(&mut room);
    room.step(4);
    assert!(!room.studio.riding.is_held(0, What::Pan(PanSide::Right)));
    room.studio.touch(1, What::Pan(PanSide::Right));
    assert!(!room.studio.riding.is_held(0, What::Pan(PanSide::Right)));
    Ok(())
}
#[test]
fn a_balance_leads_the_pans_that_are_written() -> Result<()> {
    let mut room = room()?;
    band(&mut room, |doc| {
        doc.tracks[0].pan_points = path(&[(0, 0.), (40_000, 0.)]);
        doc.tracks[0].props.automation.mode = TOUCH;
    })?;
    room.play()?;
    room.step(10);
    let mut next = doc(&room).tracks[2].clone();
    next.balance = 0.5;
    room.studio.answer(2, tracks::Ask::Mix(Box::new(next)));
    room.step(10);
    near(shown(&room, 0), 0.5);
    let at = room.studio.cursor;
    let tracks = &doc(&room).tracks;
    assert!((tracks[2].balance - 0.5).abs() < 1e-6);
    near(tracks[1].pan, 0.5);
    release(&mut room);
    room.studio.run(Action::Stop)?;
    near(doc(&room).tracks[0].place_at(at - 600), 0.5);
    Ok(())
}
#[test]
fn a_group_that_is_partly_written_is_one_step() -> Result<()> {
    let mut room = room()?;
    band(&mut room, |doc| {
        doc.tracks[0].props.automation.mode = LATCH;
    })?;
    let before = doc(&room).clone();
    room.play()?;
    room.step(10);
    turn(&mut room, 0, 0.4);
    room.step(10);
    release(&mut room);
    room.studio.rest_mix();
    room.step(20);
    room.studio.run(Action::Stop)?;
    near(doc(&room).tracks[1].pan, 0.4);
    assert!(!doc(&room).tracks[0].pan_points.is_empty());
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &before);
    Ok(())
}
#[test]
fn a_knob_that_turns_on_at_its_end_is_still_held() -> Result<()> {
    use brotools_surface::Event;
    let mut room = room()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    let track = room.studio.surfaces.ids[0];
    let held = |room: &Room| room.studio.riding.is_held(0, What::Pan(PanSide::Left));
    // A desk that repeats where the pan is has no hand on it.
    room.studio.heed(0, Event::PanTo { track, at: 0. }, true);
    assert!(!held(&room));
    for event in [
        Event::Pan { track, ticks: 60 },
        Event::PanTo { track, at: 1. },
    ] {
        room.studio.heed(0, event, true);
        for _ in 0..4 {
            thread::sleep(surfaces::REST / 2);
            room.studio.heed(0, event, true);
            room.step(1);
            assert!(held(&room));
        }
        near(shown(&room, 0), 1.);
    }
    thread::sleep(surfaces::REST + Duration::from_millis(20));
    room.step(1);
    assert!(!held(&room));
    Ok(())
}
/// Turns a balance as the window does.
fn lean(room: &mut Room, i: usize, to: f32) {
    let mut next = doc(room).tracks[i].clone();
    next.balance = to;
    room.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
}
#[test]
fn an_offset_at_the_end_is_in_the_step_of_its_group() -> Result<()> {
    let mut room = room()?;
    band(&mut room, |doc| {
        doc.tracks[0].props.automation.mode = LATCH;
        doc.tracks[1].pan = Some(at(1.));
        doc.tracks[2].balance = 1.;
    })?;
    let before = doc(&room).clone();
    room.play()?;
    room.step(10);
    turn(&mut room, 0, 0.4);
    room.step(10);
    release(&mut room);
    room.studio.rest_mix();
    room.step(20);
    room.studio.run(Action::Stop)?;
    near(doc(&room).tracks[1].pan, 1.);
    assert!(!doc(&room).tracks[1].props.over.is_empty());
    let after = doc(&room).clone();
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &before);
    room.studio.run(Action::Undo(true))?;
    assert_eq!(doc(&room), &after);
    Ok(())
}
#[test]
fn a_group_that_moves_before_the_first_block_is_one_step() -> Result<()> {
    for plays in [true, false] {
        let mut room = room()?;
        band(&mut room, |doc| {
            doc.tracks[0].props.automation.mode = LATCH;
            doc.tracks[0].pan_points = path(&[(0, 0.), (40_000, 0.1)]);
        })?;
        let before = doc(&room).clone();
        room.play()?;
        lean(&mut room, 2, 0.5);
        if plays {
            room.step(10);
        }
        release(&mut room);
        room.studio.rest_mix();
        if plays {
            room.step(20);
        }
        room.studio.run(Action::Stop)?;
        room.studio.commit_pending_mix();
        assert!((doc(&room).tracks[2].balance - 0.5).abs() < 1e-6);
        let same = doc(&room).tracks[0].pan_points == before.tracks[0].pan_points;
        assert_eq!(same, !plays);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&room), &before, "{plays}");
    }
    Ok(())
}
#[test]
fn a_desk_that_repeats_a_balance_still_holds_its_group() -> Result<()> {
    use brotools_surface::Event;
    let mut room = room()?;
    band(&mut room, |doc| {
        doc.tracks[0].props.automation.mode = TOUCH;
        doc.tracks[0].pan_points = path(&[(0, 0.), (40_000, 0.1)]);
    })?;
    room.play()?;
    room.step(10);
    let track = room.studio.surfaces.ids[2];
    let held = |room: &Room| room.studio.riding.is_held(0, What::Pan(PanSide::Left));
    let event = Event::PanTo { track, at: 0.5 };
    // Before it moves anything, a report holds nothing.
    room.studio.heed(0, Event::PanTo { track, at: 0. }, true);
    assert!(!held(&room));
    room.studio.heed(0, event, true);
    for _ in 0..4 {
        thread::sleep(surfaces::REST / 2);
        room.studio.heed(0, event, true);
        room.step(1);
        assert!(held(&room));
    }
    // Another knob does not keep it.
    let other = room.studio.surfaces.ids[1];
    for _ in 0..3 {
        thread::sleep(surfaces::REST / 2);
        let now = doc(&room).tracks[1].pan.unwrap().left;
        room.studio.heed(
            0,
            Event::PanTo {
                track: other,
                at: now,
            },
            true,
        );
        room.step(1);
    }
    assert!(!held(&room));
    Ok(())
}
#[test]
fn a_desk_that_repeats_a_wide_pan_holds_nothing() -> Result<()> {
    use brotools_surface::Event;
    let mut room = room()?;
    change(&mut room, |doc| {
        doc.tracks[0].pan = Some(Pan {
            right: Some(0.2),
            ..at(-0.8)
        });
    })?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    let track = room.studio.surfaces.ids[0];
    let sides = [PanSide::Left, PanSide::Right].map(What::Pan);
    let at = (-0.8f32 + 0.2) / 2.;
    room.studio.heed(0, Event::PanTo { track, at }, true);
    assert!(sides.iter().all(|&s| !room.studio.riding.is_held(0, s)));
    room.studio.heed(0, Event::PanTo { track, at: 0. }, true);
    assert!(sides.iter().all(|&s| room.studio.riding.is_held(0, s)));
    Ok(())
}
#[test]
fn a_group_let_go_early_is_one_step_with_what_write_mode_adds() -> Result<()> {
    for plays in [true, false] {
        let mut room = room()?;
        band(&mut room, |doc| {
            doc.tracks[0].props.automation.mode = AutomationMode::Write;
            doc.tracks[0].pan_points = path(&[(0, 0.), (40_000, 0.1)]);
        })?;
        let before = doc(&room).clone();
        room.play()?;
        lean(&mut room, 2, 0.5);
        release(&mut room);
        room.studio.rest_mix();
        if plays {
            room.step(20);
        }
        room.studio.run(Action::Stop)?;
        room.studio.commit_pending_mix();
        assert!((doc(&room).tracks[2].balance - 0.5).abs() < 1e-6);
        let same = doc(&room).tracks[0].pan_points == before.tracks[0].pan_points;
        assert_eq!(same, !plays);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&room), &before, "{plays}");
    }
    Ok(())
}
#[test]
fn a_stop_in_the_second_drag_of_a_group_keeps_the_pass_one_step() -> Result<()> {
    let mut room = room()?;
    band(&mut room, |doc| {
        doc.tracks[0].props.automation.mode = LATCH;
        doc.tracks[0].pan_points = path(&[(0, 0.), (40_000, 0.1)]);
    })?;
    let before = doc(&room).clone();
    room.play()?;
    room.step(10);
    lean(&mut room, 2, 0.3);
    room.step(10);
    release(&mut room);
    room.studio.rest_mix();
    room.step(10);
    lean(&mut room, 2, 0.6);
    room.step(10);
    room.studio.run(Action::Stop)?;
    release(&mut room);
    room.studio.rest_mix();
    room.studio.commit_pending_mix();
    let after = doc(&room).clone();
    assert!((after.tracks[2].balance - 0.6).abs() < 1e-6);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &before);
    room.studio.run(Action::Undo(true))?;
    assert_eq!(doc(&room), &after);
    Ok(())
}
#[test]
fn a_mute_in_a_pass_is_a_step_of_its_own() -> Result<()> {
    let mut room = room()?;
    mode(&mut room, 0, LATCH);
    let before = doc(&room).clone();
    room.play()?;
    room.step(10);
    turn(&mut room, 0, 0.5);
    room.step(10);
    let mut next = doc(&room).tracks[1].clone();
    next.mute = true;
    room.studio.answer(1, tracks::Ask::Mix(Box::new(next)));
    // The hand is still on the pan, so the mixer does not rest yet.
    turn(&mut room, 0, -0.5);
    room.step(10);
    release(&mut room);
    room.studio.rest_mix();
    room.studio.run(Action::Stop)?;
    room.studio.commit_pending_mix();
    let after = doc(&room).clone();
    assert!(after.tracks[1].mute);
    // Whatever was written before and after the mute, it comes off alone.
    while doc(&room).tracks[1].mute {
        room.studio.run(Action::Undo(false))?;
    }
    let written = doc(&room).tracks[0].pan_points.clone();
    assert!(!written.is_empty());
    for at in [0.5, -0.5] {
        assert!(written.iter().any(|p| p.left == at), "{at}");
    }
    let steps = room.studio.history.done();
    room.studio.run(Action::Undo(false))?;
    assert_eq!(room.studio.history.done(), steps - 1);
    assert_eq!(doc(&room), &before);
    Ok(())
}
#[test]
fn a_desk_that_only_repeats_does_not_keep_what_the_mouse_held() -> Result<()> {
    use brotools_surface::Event;
    let mut room = room()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    turn(&mut room, 0, 0.5);
    room.step(5);
    let track = room.studio.surfaces.ids[0];
    let repeat = Event::PanTo { track, at: 0.5 };
    room.studio.heed(0, repeat, true);
    assert!(room.studio.riding.is_held(0, What::Pan(PanSide::Left)));
    release(&mut room);
    room.step(1);
    room.studio.heed(0, repeat, true);
    assert!(!room.studio.riding.is_held(0, What::Pan(PanSide::Left)));
    Ok(())
}
#[test]
fn a_desk_gets_all_the_way_to_a_side_from_right_beside_it() -> Result<()> {
    use brotools_surface::Event;
    for end in [-1f32, 1.] {
        let mut room = room()?;
        let track = room.studio.surfaces.ids[0];
        for at in [end * 0.999_999_5, end] {
            room.studio.heed(0, Event::PanTo { track, at }, true);
            assert_eq!(doc(&room).tracks[0].pan.unwrap().left, at);
        }
    }
    Ok(())
}
#[test]
fn a_mute_before_the_first_block_keeps_what_is_written_then() -> Result<()> {
    for pans in [true, false] {
        let mut room = room()?;
        mode(&mut room, 0, TOUCH);
        change(&mut room, |doc| {
            doc.tracks[0].pan_points = Default::default();
            doc.tracks[0].gain_points = Default::default();
        })?;
        let before = doc(&room).clone();
        room.play()?;
        match pans {
            true => turn(&mut room, 0, 0.5),
            false => pull(&mut room, 0, 0.5),
        }
        let mut next = doc(&room).tracks[1].clone();
        next.mute = true;
        room.studio.answer(1, tracks::Ask::Mix(Box::new(next)));
        room.step(10);
        release(&mut room);
        room.studio.rest_mix();
        room.step(5);
        room.studio.run(Action::Stop)?;
        room.studio.commit_pending_mix();
        assert!(doc(&room).tracks[1].mute);
        while doc(&room).tracks[1].mute {
            room.studio.run(Action::Undo(false))?;
        }
        let track = &doc(&room).tracks[0];
        let (pan, gain) = (before.tracks[0].pan, before.tracks[0].gain);
        assert_eq!((track.pan, track.gain), (pan, gain), "{pans}");
        assert_eq!(track.pan_points.is_empty(), !pans);
        assert_eq!(track.gain_points.is_empty(), pans);
    }
    Ok(())
}
#[test]
fn a_track_in_write_mode_leaves_the_step_of_another_group_alone() -> Result<()> {
    let mut room = room()?;
    band(&mut room, |doc| {
        doc.tracks[0].props.automation.mode = TOUCH;
        doc.tracks[1].props.groups.clear();
        doc.tracks[1].props.automation.mode = AutomationMode::Write;
    })?;
    let before = doc(&room).clone();
    room.play()?;
    lean(&mut room, 2, 0.5);
    let moved = doc(&room).clone();
    release(&mut room);
    room.studio.rest_mix();
    room.step(20);
    room.studio.run(Action::Stop)?;
    let written = |room: &Room| !doc(room).tracks[1].gain_points.is_empty();
    assert!(written(&room));
    room.studio.run(Action::Undo(false))?;
    assert!(!written(&room));
    assert_eq!(doc(&room).tracks[2].balance, moved.tracks[2].balance);
    assert_ne!(before.tracks[2].balance, moved.tracks[2].balance);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &before);
    Ok(())
}
