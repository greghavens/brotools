//! Sends that are moved while the session plays, on the same simulated streams.
use super::super::hear::tests::Room;
use super::{
    tests::{change, doc, mode, points, release},
    *,
};
use brotools_engine::Group;

const TOUCH: AutomationMode = AutomationMode::Touch;
const LATCH: AutomationMode = AutomationMode::Latch;

fn to(bus: &str, gain: f32) -> BusSend {
    BusSend {
        bus: bus.into(),
        gain,
        ..Default::default()
    }
}
/// A room whose first two tracks play into an auxiliary, and its place.
fn room() -> Result<(Room, usize)> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[0].routing.sends = vec![to("Verb", 0.5)];
        doc.tracks[1].routing.sends = vec![to("Verb", 0.)];
    })?;
    let verb = doc(&room).tracks.len() - 1;
    Ok((room, verb))
}
fn shown(room: &Room, i: usize) -> BusSend {
    let track = room.studio.riding.shown(doc(room), i, room.studio.cursor);
    track.routing.sends[0].clone()
}
/// Turns a send as its menu does, with the hand still on it.
fn turn(room: &mut Room, i: usize, how: impl FnOnce(&mut BusSend)) {
    let mut send = groups::resting(&shown(room, i));
    how(&mut send);
    room.studio.answer(i, tracks::Ask::Send(0, send));
}
fn send(room: &Room, i: usize) -> &BusSend {
    &doc(room).tracks[i].routing.sends[0]
}
/// What comes in at the auxiliary next to what the first track plays.
#[track_caller]
fn sounds(room: &mut Room, verb: usize, wanted: f32) {
    room.step(4);
    room.studio.meters.clear();
    room.step(4);
    let ([_, from], [into, _]) = (room.level(0), room.level(verb));
    let is = into[0] / from[0];
    assert!((is - wanted).abs() < 0.01, "{is} instead of {wanted}");
}
#[track_caller]
fn near(is: f32, wanted: f32) {
    assert!((is - wanted).abs() < 0.01, "{is} instead of {wanted}");
}

#[test]
fn touch_writes_a_send_while_it_is_held() -> Result<()> {
    let (mut room, verb) = room()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    sounds(&mut room, verb, 0.5);
    let from = room.studio.cursor;
    turn(&mut room, 0, |s| s.gain = 0.1);
    sounds(&mut room, verb, 0.1);
    near(shown(&room, 0).gain, 0.1);
    near(send(&room, 0).level_at(from + 400), 0.1);
    assert!(doc(&room).tracks[0].gain_points.is_empty());
    let end = room.studio.cursor;
    release(&mut room);
    room.step(1);
    near(send(&room, 0).level_at(from - 512), 0.5);
    near(send(&room, 0).level_at((from + end) / 2), 0.1);
    room.step(60);
    sounds(&mut room, verb, 0.5);
    // The next stream has it in its own curve.
    room.studio.run(Action::Stop)?;
    room.studio.run(Action::Seek(from + 256))?;
    room.play()?;
    room.step(2);
    room.studio.meters.clear();
    near(send(&room, 0).level_at(room.studio.cursor), 0.1);
    room.studio.run(Action::Stop)?;
    room.studio.run(Action::Undo(false))?;
    assert_eq!(*send(&room, 0), to("Verb", 0.5));
    Ok(())
}
#[test]
fn deferred_send_trim_keeps_the_original_send_and_plays_once() -> Result<()> {
    let (mut room, verb) = room()?;
    room.studio.preferences.usual.coalesce = usual::Coalesce::Manual;
    room.studio.follow_usual();
    mode(&mut room, 0, TOUCH);
    room.studio.set_trim(0, true)?;
    room.play()?;
    sounds(&mut room, verb, 0.5);
    let from = room.studio.cursor;
    turn(&mut room, 0, |s| s.gain = 0.5);
    sounds(&mut room, verb, 0.25);
    room.step(15);
    release(&mut room);
    room.step(2);
    room.studio.run(Action::Stop)?;
    let at = from + 1_000;
    assert!(send(&room, 0).gain_points.is_empty());
    near(send(&room, 0).gain, 0.5);
    near(send(&room, 0).trim_at(at), 0.5);
    room.studio.run(Action::Seek(at))?;
    room.play()?;
    sounds(&mut room, verb, 0.25);
    room.studio.run(Action::Stop)?;
    room.studio.coalesce_trim(&[0].into())?;
    assert!(send(&room, 0).trim_points.is_empty());
    near(send(&room, 0).level_at(at), 0.25);
    room.studio.run(Action::Undo(false))?;
    near(send(&room, 0).trim_at(at), 0.5);
    Ok(())
}
#[test]
fn trim_write_on_stop_keeps_a_send_delta_to_the_end() -> Result<()> {
    let (mut room, verb) = room()?;
    room.studio.preferences.usual.coalesce = usual::Coalesce::Manual;
    room.studio.follow_usual();
    mode(&mut room, 0, LATCH);
    room.studio.set_trim(0, true)?;
    room.studio.riding.on_stop = Some((to::To::End, true));
    room.play()?;
    room.step(12);
    turn(&mut room, 0, |s| s.gain = 0.5);
    release(&mut room);
    sounds(&mut room, verb, 0.25);
    room.studio.run(Action::Stop)?;
    near(send(&room, 0).level_at(0), 0.5);
    near(send(&room, 0).level_at(50_000), 0.25);
    near(send(&room, 0).trim_at(50_000), 0.5);
    assert!(doc(&room).tracks[0].trim_points().is_empty());
    assert_eq!(room.studio.riding.on_stop, Some((to::To::End, true)));
    Ok(())
}
#[test]
fn a_hand_takes_over_from_a_send_that_moves() -> Result<()> {
    for mode in [LATCH, AutomationMode::TouchLatch] {
        let (mut room, verb) = room()?;
        let old = points(&[(0, 0.1, false), (40_000, 0.9, false)]);
        change(&mut room, |doc| {
            let send = &mut doc.tracks[0].routing.sends[0];
            (send.gain, send.gain_points) = (1., old.clone());
            doc.tracks[0].props.automation.mode = mode;
        })?;
        room.play()?;
        room.step(20);
        let from = room.studio.cursor;
        near(shown(&room, 0).gain, level_at((1., &old), from));
        turn(&mut room, 0, |s| s.gain = 0.7);
        release(&mut room);
        // Only the fader of the track goes back by itself.
        sounds(&mut room, verb, 0.7);
        room.studio.run(Action::Stop)?;
        let was = |frame| level_at((1., &old), frame);
        near(send(&room, 0).level_at(from / 2), was(from / 2));
        near(send(&room, 0).level_at(from + 1_024), 0.7);
        near(send(&room, 0).level_at(44_000), was(44_000));
        // While it stands still the send does not write, and says so.
        let before = doc(&room).clone();
        turn(&mut room, 0, |s| s.gain = 0.);
        release(&mut room);
        assert_eq!(doc(&room), &before);
        let status = &room.studio.status;
        assert!(status.contains("follows its send level"), "{status}");
    }
    Ok(())
}
#[test]
fn a_send_writes_its_level_and_both_sides_of_its_pan() -> Result<()> {
    let (mut room, _) = room()?;
    let center = Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    };
    change(&mut room, |doc| {
        doc.tracks[0].routing.sends[0].pan = Some(center);
        doc.tracks[0].pan = Some(center);
    })?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    turn(&mut room, 0, |s| s.pan.as_mut().unwrap().left = 0.5);
    turn(&mut room, 0, |s| s.gain = 0.25);
    room.step(10);
    turn(&mut room, 0, |s| s.pan.as_mut().unwrap().right = Some(-0.5));
    room.step(10);
    let now = shown(&room, 0);
    let pan = now.pan.unwrap();
    assert_eq!((now.gain, pan.left, pan.right), (0.25, 0.5, Some(-0.5)));
    release(&mut room);
    room.studio.run(Action::Stop)?;
    let written = send(&room, 0);
    let early = written.place_at(from + 1_024).unwrap();
    near(early.left, 0.5);
    near(early.right.unwrap(), 1.);
    near(written.level_at(from + 1_024), 0.25);
    // The pan of the track itself is another control.
    let track = &doc(&room).tracks[0];
    assert_eq!((track.pan, track.pan_points.len()), (Some(center), 0));
    room.studio.run(Action::Undo(false))?;
    assert!(send(&room, 0).pan_points.is_empty() && send(&room, 0).gain_points.is_empty());
    Ok(())
}
#[test]
fn write_mode_covers_the_sends_too() -> Result<()> {
    let (mut room, verb) = room()?;
    change(&mut room, |doc| {
        let send = &mut doc.tracks[0].routing.sends[0];
        send.gain_points = points(&[(0, 1., false), (9_000, 0.2, false), (30_000, 1., false)]);
    })?;
    mode(&mut room, 0, AutomationMode::Write);
    room.play()?;
    sounds(&mut room, verb, 0.5);
    room.step(40);
    let end = room.studio.cursor;
    room.studio.run(Action::Stop)?;
    near(send(&room, 0).level_at(end / 2), 0.5);
    Ok(())
}
#[test]
fn a_group_writes_its_sends_in_one_step() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        doc.tracks[1].routing.sends[0].gain = 0.2;
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
        }
        let mut group = Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([Attribute::SendLevel(0)]));
        doc.grouping.groups.push(group);
    })?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    let before = doc(&room).clone();
    let from = room.studio.cursor;
    turn(&mut room, 0, |s| s.gain = 0.25);
    room.step(10);
    release(&mut room);
    room.step(60);
    // The other one only reads, and was simply set.
    near(send(&room, 0).level_at(from + 1_024), 0.25);
    near(send(&room, 1).gain, 0.1);
    assert!(send(&room, 1).gain_points.is_empty());
    room.studio.run(Action::Stop)?;
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks, before.tracks);
    Ok(())
}
#[test]
fn escape_takes_back_what_was_set_and_not_what_is_written() -> Result<()> {
    for writes in [false, true] {
        let (mut room, _) = room()?;
        if writes {
            mode(&mut room, 0, TOUCH);
        }
        room.play()?;
        room.step(10);
        let from = room.studio.cursor;
        turn(&mut room, 0, |s| s.gain = 0.1);
        room.step(10);
        room.studio.give_up_send();
        room.step(10);
        release(&mut room);
        room.studio.run(Action::Stop)?;
        let wanted = if writes { 0.1 } else { 0.5 };
        near(send(&room, 0).level_at(from + 1_024), wanted);
        assert_eq!(send(&room, 0).gain_points.is_empty(), !writes);
    }
    Ok(())
}
#[test]
fn a_send_that_is_removed_while_it_is_held_leaves_the_next_one_alone() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Echo".into()));
        doc.tracks[0].routing.sends.push(to("Echo", 0.8));
    })?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(10);
    turn(&mut room, 0, |s| s.gain = 0.1);
    room.step(10);
    let wire = mix::Wire::Unsend(0, 0);
    room.studio.answer(0, tracks::Ask::Wire(wire));
    room.step(20);
    release(&mut room);
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room).tracks[0].routing.sends, [to("Echo", 0.8)]);
    // Undo has the send again, with all that was written until then.
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks[0].routing.sends.len(), 2);
    assert!(!send(&room, 0).gain_points.is_empty());
    assert_eq!(doc(&room).tracks[0].routing.sends[1], to("Echo", 0.8));
    Ok(())
}
#[test]
fn a_hand_that_rests_on_the_pan_of_a_send_is_told() {
    let mut told = vec![];
    for x in (4..160).step_by(4) {
        let ctx = egui::Context::default();
        let at = egui::pos2(x as f32, 10.);
        let mut pan = Pan {
            left: -0.5,
            right: Some(0.5),
            center: 0.,
        };
        let was = pan;
        let press = egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        let mut held = None;
        for events in [
            vec![],
            vec![egui::Event::PointerMoved(at)],
            vec![press],
            vec![],
        ] {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::Area::new("send".into())
                    .fixed_pos(egui::Pos2::ZERO)
                    .show(ctx, |ui| held = pan_dials(ui, &mut pan, [false; 2]));
            });
        }
        assert_eq!(pan, was);
        if told.last() != Some(&held) {
            told.push(held);
        }
    }
    told.retain(Option::is_some);
    assert_eq!(told, [Some(PanSide::Left), Some(PanSide::Right)]);
}
#[test]
fn a_hand_that_rests_on_a_send_stops_its_automation() -> Result<()> {
    let whats = [What::Send(0), What::SendPan(0, PanSide::Left)];
    for what in whats {
        let (mut room, _) = room()?;
        change(&mut room, |doc| {
            let send = &mut doc.tracks[0].routing.sends[0];
            send.gain_points = points(&[(0, 0.1, false), (40_000, 0.9, false)]);
            let at = |frame, left| PanPoint {
                frame,
                left,
                right: None,
                step: false,
            };
            send.pan = Some(Pan {
                left: 0.,
                right: None,
                center: 0.,
            });
            send.pan_points = vec![at(0, -1.), at(40_000, 1.)].into();
        })?;
        mode(&mut room, 0, TOUCH);
        room.play()?;
        room.step(10);
        room.studio.answer(0, tracks::Ask::Touch(what));
        room.step(1);
        let was = shown(&room, 0);
        room.step(10);
        let now = shown(&room, 0);
        let level = what == What::Send(0);
        assert_eq!(was.gain == now.gain, level);
        assert_eq!(was.pan == now.pan, !level);
    }
    Ok(())
}
fn sides(left: f32, right: f32) -> Option<Pan> {
    Some(Pan {
        left,
        right: Some(right),
        center: 0.,
    })
}
#[test]
fn a_send_that_goes_away_under_a_hand_is_let_go() -> Result<()> {
    // The stream may go on, and may have played what nobody has looked at yet.
    for carry in [true, false] {
        let (mut room, _) = room()?;
        change(&mut room, |doc| {
            doc.tracks.push(Track::auxiliary("Echo".into()));
            doc.tracks[0].routing.sends.push(to("Echo", 0.8));
        })?;
        mode(&mut room, 0, LATCH);
        room.play()?;
        room.step(10);
        turn(&mut room, 0, |s| s.gain = 0.1);
        room.step(4);
        room.stall(8);
        room.studio.editing.carry = carry;
        change(&mut room, |doc| {
            doc.tracks[0].routing.sends.remove(0);
        })?;
        room.step(20);
        release(&mut room);
        room.studio.run(Action::Stop)?;
        let sends = &doc(&room).tracks[0].routing.sends;
        assert_eq!(*sends, [to("Echo", 0.8)], "{carry}");
    }
    Ok(())
}
#[test]
fn a_hand_takes_over_from_the_pan_of_a_send() -> Result<()> {
    let (mut room, verb) = room()?;
    change(&mut room, |doc| {
        let send = &mut doc.tracks[0].routing.sends[0];
        send.pan = sides(-1., 1.);
        // The other side still moves later, so the path stays.
        let at = |frame, right| PanPoint {
            frame,
            left: -1.,
            right: Some(right),
            step: false,
        };
        send.pan_points = vec![at(0, 1.), at(30_000, 1.), at(40_000, 0.5)].into();
    })?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    let hear = |room: &mut Room| {
        room.step(4);
        room.studio.meters.clear();
        room.step(4);
        room.level(verb)[0]
    };
    let was = hear(&mut room);
    assert!(was[0] > 0.01 && was[1] > 0.01, "{was:?}");
    turn(&mut room, 0, |s| s.pan.as_mut().unwrap().left = 1.);
    let is = hear(&mut room);
    assert!(is[0] < was[0] * 0.01 && is[1] > was[1], "{was:?} {is:?}");
    Ok(())
}
#[test]
fn a_group_pans_its_sends_from_where_each_of_them_is() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        for (i, left) in [-1., -0.2].into_iter().enumerate() {
            let track = &mut doc.tracks[i];
            track.props.groups.insert(1);
            // The pan of the track is not that of the send.
            track.pan = sides(0.1, 0.9);
            track.routing.sends[0].pan = sides(left, 1.);
        }
        let mut group = Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([Attribute::SendPan(0)]));
        doc.grouping.groups.push(group);
    })?;
    turn(&mut room, 0, |s| s.pan.as_mut().unwrap().left = -0.5);
    for (i, left) in [-0.5, 0.3].into_iter().enumerate() {
        let pan = send(&room, i).pan.unwrap();
        near(pan.left, left);
        near(pan.right.unwrap(), 1.);
        assert_eq!(doc(&room).tracks[i].pan, sides(0.1, 0.9));
    }
    Ok(())
}
#[test]
fn a_track_and_its_send_that_move_alike_are_written_alike() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        doc.tracks[0].pan = sides(-1., 1.);
        doc.tracks[0].routing.sends[0].pan = sides(-1., 1.);
    })?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(10);
    for left in [0.5, -0.25, 0.75] {
        for what in [What::Pan(PanSide::Left), What::SendPan(0, PanSide::Left)] {
            room.studio.turn_control(0, what, left)?;
        }
        room.studio.mix();
        room.step(10);
    }
    release(&mut room);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(!track.pan_points.is_empty());
    assert_eq!(track.pan_points, track.routing.sends[0].pan_points);
    Ok(())
}
#[test]
fn escape_leaves_a_move_before_the_first_sound_in_one_step() -> Result<()> {
    let (mut room, _) = room()?;
    mode(&mut room, 0, TOUCH);
    room.studio.commit_pending_mix();
    let before = doc(&room).clone();
    room.play()?;
    turn(&mut room, 0, |s| s.gain = 0.1);
    room.step(10);
    room.studio.give_up_send();
    room.step(10);
    let at = room.studio.cursor;
    release(&mut room);
    room.studio.run(Action::Stop)?;
    near(send(&room, 0).level_at(at / 2), 0.1);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks, before.tracks);
    Ok(())
}
/// Turns the send in this slot, with the hand still on it.
fn turn_in(room: &mut Room, slot: usize, gain: f32) {
    let track = room.studio.riding.shown(doc(room), 0, room.studio.cursor);
    let mut send = groups::resting(&track.routing.sends[slot]);
    send.gain = gain;
    room.studio.answer(0, tracks::Ask::Send(slot, send));
}
#[test]
fn sends_to_one_bus_are_told_apart() -> Result<()> {
    for carry in [true, false] {
        for held in [0, 1] {
            let (mut room, _) = room()?;
            change(&mut room, |doc| {
                doc.tracks[0].routing.sends.push(to("Verb", 0.5));
            })?;
            mode(&mut room, 0, LATCH);
            room.play()?;
            room.step(10);
            turn_in(&mut room, held, 0.1);
            room.step(4);
            let from = room.studio.cursor;
            // Nobody has looked at this part yet.
            room.stall(8);
            room.studio.editing.carry = carry;
            change(&mut room, |doc| {
                doc.tracks[0].routing.sends.remove(0);
            })?;
            room.step(20);
            let until = room.studio.cursor;
            release(&mut room);
            room.studio.run(Action::Stop)?;
            let sends = &doc(&room).tracks[0].routing.sends;
            if held == 0 {
                assert_eq!(*sends, [to("Verb", 0.5)], "{carry}");
                continue;
            }
            // The one that is held goes on in the slot above.
            assert_eq!(sends.len(), 1);
            near(sends[0].level_at(from + 1_024), 0.1);
            if carry {
                near(sends[0].level_at(until - 1_024), 0.1);
            }
        }
    }
    Ok(())
}
#[test]
fn another_wiring_keeps_the_level_and_pan_under_their_automation() -> Result<()> {
    let (mut room, _) = room()?;
    let pan = |left| PanPoint {
        frame: 0,
        left,
        right: Some(1.),
        step: false,
    };
    change(&mut room, |doc| {
        doc.tracks[1].routing.sends[0].gain = 0.8;
        let send = &mut doc.tracks[0].routing.sends[0];
        send.gain = 1.;
        send.gain_points = points(&[(0, 0.25, false)]);
        send.pan = sides(-1., 1.);
        send.pan_points = vec![pan(0.5)].into();
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
        }
        let mut group = Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([
            Attribute::SendLevel(0),
            Attribute::SendPan(0),
        ]));
        doc.grouping.groups.push(group);
    })?;
    let mut wanted = doc(&room).tracks.clone();
    wanted[0].routing.sends[0].pre_fader = true;
    near(shown(&room, 0).gain, 0.25);
    turn(&mut room, 0, |s| s.pre_fader = true);
    assert_eq!(doc(&room).tracks, wanted);
    Ok(())
}
#[test]
fn a_send_louder_than_its_control_is_held_as_loud() -> Result<()> {
    let (mut room, verb) = room()?;
    change(&mut room, |doc| {
        let send = &mut doc.tracks[0].routing.sends[0];
        send.gain = 3.;
        send.gain_points = points(&[(0, 2., false)]);
    })?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    sounds(&mut room, verb, 6.);
    let from = room.studio.cursor;
    room.studio.answer(0, tracks::Ask::Touch(What::Send(0)));
    room.step(4);
    sounds(&mut room, verb, 6.);
    release(&mut room);
    room.step(40);
    sounds(&mut room, verb, 6.);
    room.studio.run(Action::Stop)?;
    for at in [0, from + 1_024, from + 40_000] {
        near(send(&room, 0).level_at(at), 6.);
    }
    Ok(())
}
#[test]
fn escape_in_a_group_that_writes_only_partly_leaves_one_step() -> Result<()> {
    // Another edit may come between, and has the move so far in its step.
    for between in [false, true] {
        let (mut room, _) = room()?;
        change(&mut room, |doc| {
            doc.tracks[1].routing.sends[0].gain = 0.2;
            for track in &mut doc.tracks[..2] {
                track.props.groups.insert(1);
            }
            let mut group = Group::new(1, "Band");
            group.attributes = Some(BTreeSet::from([Attribute::SendLevel(0)]));
            doc.grouping.groups.push(group);
        })?;
        mode(&mut room, 0, TOUCH);
        room.play()?;
        room.step(10);
        let before = doc(&room).clone();
        let done = room.studio.history.done();
        let from = room.studio.cursor;
        turn(&mut room, 0, |s| s.gain = 0.25);
        room.step(10);
        near(send(&room, 1).gain, 0.1);
        if between {
            change(&mut room, |doc| doc.tracks[2].name = "Other".into())?;
            room.step(4);
        }
        room.studio.give_up_send();
        room.step(10);
        release(&mut room);
        room.step(60);
        room.studio.run(Action::Stop)?;
        near(send(&room, 0).level_at(from + 1_024), 0.25);
        near(send(&room, 1).gain, 0.2);
        if between {
            continue;
        }
        assert_eq!(room.studio.history.done(), done + 1);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&room).tracks, before.tracks);
    }
    Ok(())
}
#[test]
fn escape_leaves_the_send_alone_that_took_the_place() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        doc.tracks[0].routing.sends.push(to("Verb", 0.3));
    })?;
    turn(&mut room, 0, |s| s.gain = 0.1);
    near(send(&room, 0).gain, 0.1);
    change(&mut room, |doc| {
        doc.tracks[0].routing.sends.remove(0);
    })?;
    room.studio.give_up_send();
    assert_eq!(doc(&room).tracks[0].routing.sends, [to("Verb", 0.3)]);
    Ok(())
}
#[test]
fn a_held_send_keeps_its_moves_on_another_bus() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Echo".into()));
    })?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    turn(&mut room, 0, |s| s.gain = 0.1);
    room.step(10);
    room.studio.editing.carry = true;
    let edit = room.studio.cursor;
    change(&mut room, |doc| {
        doc.tracks[0].routing.sends[0].bus = "Echo".into();
    })?;
    room.step(60);
    let until = room.studio.cursor;
    // Long enough to be back where it was, if it were let go.
    assert!(until > edit + 14_000, "{edit} {until}");
    release(&mut room);
    room.studio.run(Action::Stop)?;
    let send = send(&room, 0);
    assert_eq!(send.bus, "Echo");
    for at in [from + 1_024, until - 1_024] {
        near(send.level_at(at), 0.1);
    }
    Ok(())
}
#[test]
fn escape_finds_a_send_in_another_slot() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        doc.tracks[0].routing.sends = vec![to("Verb", 0.4), to("Verb", 0.5)];
    })?;
    turn_in(&mut room, 1, 0.1);
    change(&mut room, |doc| {
        doc.tracks[0].routing.sends.remove(0);
    })?;
    near(send(&room, 0).gain, 0.1);
    room.studio.give_up_send();
    assert_eq!(doc(&room).tracks[0].routing.sends, [to("Verb", 0.5)]);
    Ok(())
}
#[test]
fn escape_brings_back_all_that_a_group_moved_in_one_slot() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        doc.tracks[0].routing.sends = vec![to("Verb", 1.), to("Verb", 0.8)];
        doc.tracks[1].routing.sends = [0.4, 0.2, 0.3].map(|gain| to("Verb", gain)).into();
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
        }
        let mut group = Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([Attribute::SendLevel(1)]));
        doc.grouping.groups.push(group);
    })?;
    let gains = |room: &Room, i: usize| {
        let sends = doc(room).tracks[i].routing.sends.iter();
        sends.map(|s| s.gain).collect::<Vec<_>>()
    };
    turn_in(&mut room, 1, 0.4);
    near(gains(&room, 1)[1], 0.1);
    // Now another send of that track is in the slot that the group moves.
    change(&mut room, |doc| {
        doc.tracks[1].routing.sends.remove(0);
    })?;
    turn_in(&mut room, 1, 0.2);
    near(gains(&room, 1)[1], 0.15);
    room.studio.give_up_send();
    assert_eq!(gains(&room, 0), [1., 0.8]);
    assert_eq!(gains(&room, 1), [0.2, 0.3]);
    Ok(())
}
#[test]
fn group_offsets_stay_with_their_sends_when_one_goes() -> Result<()> {
    let (mut room, _) = room()?;
    change(&mut room, |doc| {
        let at = |left| BusSend {
            pan: Some(Pan {
                left,
                right: None,
                center: -3.,
            }),
            ..to("Verb", 0.5)
        };
        doc.tracks[0].routing.sends = vec![at(0.), at(0.)];
        doc.tracks[1].routing.sends = vec![at(0.), at(0.9), at(1.)];
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
        }
        let mut group = Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([Attribute::SendPan(1)]));
        doc.grouping.groups.push(group);
    })?;
    let lead = |room: &mut Room, left: f32| {
        let mut send = groups::resting(&doc(room).tracks[0].routing.sends[1]);
        send.pan.as_mut().unwrap().left = left;
        room.studio.answer(0, tracks::Ask::Send(1, send));
    };
    #[track_caller]
    fn pans(room: &Room, wanted: &[f32]) {
        let sends = &doc(room).tracks[1].routing.sends;
        assert_eq!(sends.len(), wanted.len());
        for (send, &wanted) in sends.iter().zip(wanted) {
            near(send.pan.unwrap().left, wanted);
        }
    }
    // The follower runs into its end and remembers how far it would be.
    lead(&mut room, 0.5);
    pans(&room, &[0., 1., 1.]);
    room.studio.rewire(mix::Wire::Unsend(1, 0))?;
    // The send that is in the slot now has no distance of its own yet.
    lead(&mut room, -0.2);
    pans(&room, &[1., 0.3]);
    room.studio.give_up_send();
    pans(&room, &[0.9, 1.]);
    lead(&mut room, -0.25);
    pans(&room, &[0.9, 0.75]);
    Ok(())
}
