//! Mutes that are pressed while the session plays, on the same simulated streams.
use super::super::hear::tests::Room;
use super::{
    tests::{change, doc, mode, release},
    *,
};
use brotools_engine::{Group, MutePoint, Take};

const TOUCH: AutomationMode = AutomationMode::Touch;
const LATCH: AutomationMode = AutomationMode::Latch;

fn switches(all: &[(u64, bool)]) -> Arc<[MutePoint]> {
    let point = |&(frame, mute)| MutePoint { frame, mute };
    all.iter().map(point).collect()
}
/// Clicks the button of a track, as either window does.
fn press(room: &mut Room, i: usize) {
    let track = room.studio.riding.shown(doc(room), i, room.studio.cursor);
    let mut next = track.into_owned();
    next.mute = !next.mute;
    room.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
    release(room);
}
fn lit(room: &Room, i: usize) -> bool {
    room.studio.riding.mute(doc(room), i, room.studio.cursor)
}
#[track_caller]
fn sounds(room: &mut Room, i: usize, wanted: bool) {
    room.step(4);
    room.studio.meters.clear();
    room.step(4);
    let [_, out] = room.level(i);
    assert_eq!(out[0] > 0.001, wanted, "{out:?}");
}

#[test]
fn latch_writes_a_mute_until_playback_stops() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    sounds(&mut room, 0, true);
    let from = room.studio.cursor;
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    assert!(lit(&room, 0));
    let off = room.studio.cursor;
    press(&mut room, 0);
    sounds(&mut room, 0, true);
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(!track.mute && track.is_switched());
    assert!(!track.mute_at(from.saturating_sub(1)));
    assert!(track.mute_at(off - 1) && !track.mute_at(1 << 40));
    // Off, on, off, on, and off again behind it.
    let turns = track.mute_points.iter().map(|p| p.mute);
    assert!(turns.eq([false, true, false, true, false]));
    // It is one step.
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].mute_points.is_empty());
    Ok(())
}
#[test]
fn touch_writes_a_mute_up_to_the_next_one() -> Result<()> {
    let mut room = Room::new()?;
    let old = switches(&[(0, false), (20_000, false), (30_000, true), (35_000, false)]);
    change(&mut room, |doc| doc.tracks[0].mute_points = old.clone())?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(4);
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    while room.studio.cursor < 22_000 {
        room.step(1);
    }
    sounds(&mut room, 0, true);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute_at(19_999) && !track.mute_at(20_000));
    // What comes behind it is untouched.
    assert_eq!(track.mute_points[track.mute_points.len() - 2..], old[2..]);
    Ok(())
}
#[test]
fn a_mute_with_automation_stays_while_nothing_can_be_written() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks[0].mute_points = switches(&[(0, true), (9_000, false)]);
    })?;
    let before = doc(&room).clone();
    assert!(lit(&room, 0));
    press(&mut room, 0);
    assert_eq!(doc(&room), &before);
    let status = &room.studio.status;
    assert!(status.contains("follows its mute automation"), "{status}");
    // One without any is only its button.
    press(&mut room, 1);
    assert!(doc(&room).tracks[1].mute && doc(&room).tracks[1].mute_points.is_empty());
    Ok(())
}
#[test]
fn a_send_writes_its_own_mute() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        let send = |gain| BusSend {
            bus: "Verb".into(),
            gain,
            ..Default::default()
        };
        doc.tracks[0].routing.sends = vec![send(1.), send(0.5)];
        doc.tracks[1].routing.sends = vec![send(0.)];
    })?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(8);
    let at = room.studio.cursor;
    room.studio.mute_sends(&BTreeSet::from([0]), 0..1, true)?;
    room.step(8);
    let shown = room.studio.riding.shown(doc(&room), 0, room.studio.cursor);
    assert!(shown.routing.sends[0].mute && !shown.mute);
    drop(shown);
    room.studio.run(Action::Stop)?;
    let sends = &doc(&room).tracks[0].routing.sends;
    assert!(sends[0].mute_at(at + 1_024) && !sends[0].mute);
    assert!(sends[1].mute_points.is_empty() && !sends[1].mute);
    assert!(doc(&room).tracks[0].mute_points.is_empty());
    Ok(())
}
#[test]
fn a_group_writes_its_mutes_in_one_step() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.grouping.groups.push(Group::new(1, "Band"));
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
        }
        // This one is read only, and so it is just its button.
        doc.tracks[0].props.automation.mode = LATCH;
    })?;
    let before = doc(&room).clone();
    room.play()?;
    room.step(8);
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    sounds(&mut room, 1, false);
    room.studio.run(Action::Stop)?;
    let tracks = &doc(&room).tracks;
    assert!(tracks[0].is_switched() && !tracks[0].mute);
    assert!(tracks[1].mute && tracks[1].mute_points.is_empty());
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &before);
    Ok(())
}
#[test]
fn a_written_mute_does_not_choose_another_take() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        let lane = |lane| {
            Some(Take {
                group: 1,
                lane,
                side: 0,
            })
        };
        // The second lane is chosen.
        (doc.tracks[0].take, doc.tracks[1].take) = (lane(0), lane(1));
        doc.tracks[0].mute = true;
        for track in &mut doc.tracks[..2] {
            track.props.automation.mode = LATCH;
        }
    })?;
    room.play()?;
    sounds(&mut room, 1, true);
    press(&mut room, 1);
    sounds(&mut room, 1, false);
    sounds(&mut room, 0, false);
    room.studio.run(Action::Stop)?;
    let doc = doc(&room);
    assert_eq!(doc.chosen()[..2], [false, true]);
    assert!(doc.tracks[1].is_switched() && !doc.tracks[1].mute);
    assert!(doc.tracks[0].mute && doc.tracks[0].mute_points.is_empty());
    Ok(())
}
#[test]
fn write_mode_leaves_a_mute_that_nobody_pressed_to_its_button() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Write);
    room.play()?;
    room.step(20);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(!track.gain_points.is_empty() && track.mute_points.is_empty());
    Ok(())
}
#[test]
fn a_press_before_the_first_sound_is_only_the_button() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute && track.mute_points.is_empty());
    Ok(())
}
#[test]
fn latch_goes_over_the_mutes_it_meets() -> Result<()> {
    let mut room = Room::new()?;
    let old = switches(&[(0, false), (20_000, false), (30_000, true), (35_000, false)]);
    change(&mut room, |doc| doc.tracks[0].mute_points = old.clone())?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(4);
    press(&mut room, 0);
    while room.studio.cursor < 22_000 {
        room.step(1);
    }
    sounds(&mut room, 0, false);
    room.studio.run(Action::Stop)?;
    assert!(doc(&room).tracks[0].mute_at(20_000));
    Ok(())
}
#[test]
fn every_track_turns_to_what_the_pressed_one_shows() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        // Muted by its automation, while its button is open.
        doc.tracks[0].mute_points = switches(&[(0, true)]);
        doc.tracks[0].props.automation.mode = LATCH;
    })?;
    room.play()?;
    room.step(8);
    assert!(lit(&room, 0) && !lit(&room, 1));
    room.studio.answer(0, tracks::Ask::MuteAll(false));
    room.step(8);
    assert!(!lit(&room, 0) && !lit(&room, 1));
    room.studio.answer(0, tracks::Ask::MuteAll(true));
    room.step(8);
    assert!(lit(&room, 0) && lit(&room, 1));
    room.studio.run(Action::Stop)?;
    let tracks = &doc(&room).tracks;
    assert!(!tracks[0].mute && tracks[0].is_switched());
    assert!(tracks[1].mute && tracks[1].mute_points.is_empty());
    Ok(())
}
/// Two takes of one group in latch, muted by their buttons as given.
fn takes(mutes: [bool; 2], chosen: [bool; 2]) -> Result<Room> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        for (i, track) in doc.tracks[..2].iter_mut().enumerate() {
            track.take = Some(Take {
                group: 1,
                lane: i as _,
                side: 0,
            });
            track.mute = mutes[i];
            track.props.automation.mode = LATCH;
        }
        if mutes == [true; 2] {
            for (track, on) in doc.tracks.iter_mut().zip(chosen) {
                track.props.chosen = on;
            }
        }
    })?;
    assert_eq!(doc(&room).chosen()[..2], chosen);
    Ok(room)
}
#[test]
fn a_held_mute_keeps_the_other_take_closed() -> Result<()> {
    let mut room = takes([true, false], [false, true])?;
    room.play()?;
    room.step(8);
    press(&mut room, 1);
    room.step(8);
    // Pre-fader sends go by the choice alone.
    let heard = room.studio.riding.staged(doc(&room)).into_owned();
    assert!(heard.tracks[1].mute);
    assert_eq!(heard.chosen()[..2], [false, true]);
    Ok(())
}
#[test]
fn a_press_on_a_closed_take_chooses_it_and_writes_nothing() -> Result<()> {
    let mut room = takes([true, false], [false, true])?;
    room.play()?;
    room.step(8);
    press(&mut room, 0);
    room.step(8);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(!track.mute && track.mute_points.is_empty());
    assert!(doc(&room).chosen()[0]);
    Ok(())
}
#[test]
fn a_take_that_is_opened_by_hand_leaves_the_others_chosen() -> Result<()> {
    let mut room = takes([true, true], [true, true])?;
    room.play()?;
    room.step(8);
    press(&mut room, 0);
    room.step(8);
    assert!(!lit(&room, 0) && lit(&room, 1));
    assert_eq!(doc(&room).chosen()[..2], [true, true]);
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room).chosen()[..2], [true, true]);
    assert!(doc(&room).tracks[0].is_switched());
    Ok(())
}
#[test]
fn a_mute_before_the_first_sound_does_not_choose_another_take() -> Result<()> {
    let mut room = takes([true, false], [false, true])?;
    room.play()?;
    press(&mut room, 1);
    assert!(doc(&room).tracks[1].mute);
    assert_eq!(doc(&room).chosen()[..2], [false, true]);
    Ok(())
}
#[test]
fn write_mode_leaves_a_closed_take_alone() -> Result<()> {
    let mut room = takes([true, false], [false, true])?;
    let old = switches(&[(0, false), (2_000, true), (4_000, false)]);
    change(&mut room, |doc| {
        doc.tracks[0].mute_points = old.clone();
        doc.tracks[0].props.automation.mode = AutomationMode::Write;
    })?;
    room.play()?;
    while room.studio.cursor < 6_000 {
        room.step(1);
    }
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute && track.mute_points == old);
    Ok(())
}
#[test]
fn sends_turn_to_what_is_not_heard_now() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        // Muted by its automation, while its button is open.
        doc.tracks[0].routing.sends = vec![BusSend {
            bus: "Verb".into(),
            gain: 1.,
            mute_points: switches(&[(0, true)]),
            ..Default::default()
        }];
    })?;
    mode(&mut room, 0, LATCH);
    room.studio.pick(0);
    room.play()?;
    room.step(8);
    room.studio.track_do(board::Do::MuteSends(board::Bank::All));
    room.step(8);
    let shown = room.studio.riding.shown(doc(&room), 0, room.studio.cursor);
    assert!(!shown.routing.sends[0].mute, "{}", room.studio.status);
    Ok(())
}
#[test]
fn a_held_mute_leaves_the_buttons_and_the_choice() -> Result<()> {
    let mut room = takes([false, false], [true, true])?;
    let kept = |room: &Room| {
        let all = doc(room).tracks.iter();
        all.map(|t| (t.mute, t.props.chosen)).collect::<Vec<_>>()
    };
    let before = kept(&room);
    room.play()?;
    room.step(8);
    press(&mut room, 0);
    room.step(8);
    assert!(lit(&room, 0) && !lit(&room, 1));
    assert_eq!(kept(&room), before);
    Ok(())
}
