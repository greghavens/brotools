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
    // Each press is a step.
    let last = |room: &Room| doc(room).tracks[0].mute_at(1 << 40);
    room.studio.run(Action::Undo(false))?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute_at(off - 1) && !last(&room));
    let turns = track.mute_points.iter().map(|p| p.mute);
    assert!(turns.eq([false, true, false]));
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].mute_at(off - 1));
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
#[test]
fn takes_that_are_muted_together_stay_chosen_while_one_is_written() -> Result<()> {
    let mut room = takes([false, false], [true, true])?;
    mode(&mut room, 1, AutomationMode::Read);
    room.play()?;
    room.step(8);
    let all = |d: &mut Session| {
        d.set_mutes(true);
        Ok(())
    };
    room.studio.press_mutes(true, all)?;
    room.step(8);
    assert!(lit(&room, 0) && lit(&room, 1));
    // The button of the first stays open, as its mute is written.
    let buttons = doc(&room).tracks[..2].iter().map(|t| t.mute);
    assert_eq!(buttons.collect::<Vec<_>>(), [false, true]);
    assert_eq!(doc(&room).chosen()[..2], [true, true]);
    Ok(())
}
#[test]
fn a_take_that_follows_a_written_mute_loses_the_choice_to_an_open_one() -> Result<()> {
    let mut room = takes([false, false], [true, true])?;
    mode(&mut room, 1, AutomationMode::Read);
    change(&mut room, |doc| {
        let mut third = doc.tracks[1].clone();
        third.name = "Third".into();
        third.take = Some(Take {
            group: 1,
            lane: 2,
            side: 0,
        });
        doc.tracks.push(third);
        doc.grouping.groups.push(Group::new(1, "Band"));
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
        }
    })?;
    let last = doc(&room).tracks.len() - 1;
    room.play()?;
    room.step(8);
    press(&mut room, 0);
    room.step(8);
    // The first is written and keeps its button. The second is closed by its own,
    // next to the third, which nobody pressed.
    let doc = doc(&room);
    assert!(!doc.tracks[0].mute && doc.tracks[1].mute && !doc.tracks[last].mute);
    let chosen = doc.chosen();
    assert_eq!([chosen[0], chosen[1], chosen[last]], [true, false, true]);
    Ok(())
}
/// The largest sample of a block.
fn peak(out: &[f32]) -> f32 {
    out.iter().fold(0., |a: f32, x| a.max(x.abs()))
}
#[test]
fn a_mute_in_touch_ends_in_time_while_the_window_hangs() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks[1].mute = true;
        doc.tracks[0].mute_points = switches(&[(0, false), (20_000, false)]);
    })?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(4);
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    let left = (20_000 - room.studio.cursor) as usize / 256;
    assert_eq!(peak(&room.stall(left - 8)), 0.);
    // The window has seen nothing of what comes now.
    assert!(peak(&room.stall(20)) > 0.001);
    room.step(2);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute_at(19_999) && !track.mute_at(20_000));
    Ok(())
}
#[test]
fn a_loop_that_wraps_right_behind_the_next_mute_keeps_it() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks[0].mute_points = switches(&[(0, false), (23_900, false)]);
    })?;
    mode(&mut room, 0, TOUCH);
    room.studio.cycle.recall(Some(0..24_000));
    room.play()?;
    room.step(4);
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    // The point and the end of the turn go by between two looks.
    let left = (23_800 - room.studio.cursor) as usize / 256;
    room.step(left - 4);
    room.stall(12);
    room.step(4);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute_at(23_899) && !track.mute_at(23_900));
    assert!(!track.mute_at(23_999));
    Ok(())
}
#[test]
fn a_mute_is_written_on_what_keys_hear_while_it_plays() -> Result<()> {
    for how in [LATCH, TOUCH] {
        let mut room = Room::new()?;
        change(&mut room, |doc| {
            let mut comp = brotools_engine::plugins::Insert::new("comp");
            let spec = brotools_engine::plugins::spec("comp").unwrap();
            for (id, value) in [("threshold", -60.), ("ratio", 10.), ("release", 5.)] {
                let param = spec.params.iter().find(|p| p.id == id).unwrap();
                comp.set(param, value);
            }
            comp.key = Some("Backing".into());
            doc.tracks[2].inserts = vec![comp];
            // The key is heard ahead of this fader.
            doc.tracks[0].gain = 0.;
            doc.tracks[1].mute = true;
        })?;
        mode(&mut room, 0, how);
        room.press(2, arm::Press::Input);
        room.step(12);
        room.play()?;
        let left = |out: Vec<f32>| peak(&out.into_iter().step_by(2).collect::<Vec<_>>());
        assert!(left(room.step(40)) < 0.25);
        press(&mut room, 0);
        assert!(room.studio.playback.is_some());
        assert!(left(room.step(60)) > 0.29);
        press(&mut room, 0);
        assert!(room.studio.playback.is_some());
        assert!(left(room.step(40)) < 0.25);
    }
    Ok(())
}
#[test]
fn a_press_before_the_first_sound_in_write_is_only_the_button() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Write);
    room.play()?;
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute && track.mute_points.is_empty());
    Ok(())
}
#[test]
fn a_held_unmute_ends_once_another_take_is_chosen() -> Result<()> {
    let mut room = takes([true, true], [false, true])?;
    room.play()?;
    room.step(8);
    press(&mut room, 1);
    sounds(&mut room, 1, true);
    press(&mut room, 0);
    let chosen = |room: &Room| {
        let heard = room.studio.riding.staged(doc(room)).into_owned();
        [heard.chosen()[0], heard.chosen()[1]]
    };
    assert_eq!(chosen(&room), [true, false]);
    sounds(&mut room, 0, true);
    sounds(&mut room, 1, false);
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room).chosen()[..2], [true, false]);
    Ok(())
}
#[test]
fn muting_all_reaches_the_takes_that_write_nothing() -> Result<()> {
    let mut room = takes([false, false], [true, true])?;
    mode(&mut room, 1, AutomationMode::Off);
    room.play()?;
    room.step(8);
    room.studio.answer(0, tracks::Ask::MuteAll(true));
    sounds(&mut room, 0, false);
    sounds(&mut room, 1, false);
    let heard = room.studio.riding.staged(doc(&room)).into_owned();
    assert_eq!(heard.chosen()[..2], [true, true]);
    room.studio.run(Action::Stop)?;
    let tracks = &doc(&room).tracks;
    assert!(!tracks[0].mute && tracks[0].is_switched());
    assert!(tracks[1].mute && tracks[1].mute_points.is_empty());
    Ok(())
}
#[test]
fn write_mode_leaves_the_mutes_of_a_take_that_was_only_chosen() -> Result<()> {
    let mut room = takes([true, false], [false, true])?;
    let old = switches(&[(0, false), (6_000, true), (9_000, false)]);
    change(&mut room, |doc| {
        doc.tracks[0].mute_points = old.clone();
        doc.tracks[0].props.automation.mode = AutomationMode::Write;
    })?;
    room.play()?;
    room.step(4);
    press(&mut room, 0);
    assert!(doc(&room).chosen()[0]);
    while room.studio.cursor < 12_000 {
        room.step(1);
    }
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room).tracks[0].mute_points, old);
    Ok(())
}
/// Presses in the last block ahead of 20,000 until it shows this. The stream has no
/// room for the last one, so that is heard behind that point.
fn press_too_late(room: &mut Room, wanted: bool) {
    mode(room, 1, LATCH);
    while room.studio.now() < 19_744 {
        room.step(1);
    }
    while room.studio.ears.room_for(2) {
        press(room, 0);
    }
    // The last one that has room is the other one.
    press(room, usize::from(lit(room, 0) != wanted));
    assert!(lit(room, 0) != wanted && !room.studio.riding.late);
    press(room, 0);
    assert!(lit(room, 0) == wanted && room.studio.riding.late);
    assert!(room.studio.now() < 20_000);
}
#[test]
fn a_press_that_is_heard_behind_the_next_mute_counts_from_there() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks[0].mute_points = switches(&[(0, false), (20_000, true)]);
    })?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    press_too_late(&mut room, false);
    assert!(!lit(&room, 0));
    sounds(&mut room, 0, true);
    assert!(!lit(&room, 0));
    let at = room.studio.now();
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(at > 21_000 && !track.mute_at(at - 1));
    Ok(())
}
#[test]
fn a_second_press_right_at_the_next_mute_is_not_lost() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks[0].mute_points = switches(&[(0, false), (20_000, false)]);
    })?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(4);
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    press_too_late(&mut room, true);
    sounds(&mut room, 0, false);
    assert!(lit(&room, 0));
    let at = room.studio.now();
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(at > 21_000 && track.mute_at(19_000) && track.mute_at(at - 1));
    Ok(())
}
#[test]
fn a_mute_is_written_on_what_the_keys_of_a_playing_track_hear() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        let mut comp = brotools_engine::plugins::Insert::new("comp");
        let spec = brotools_engine::plugins::spec("comp").unwrap();
        for (id, value) in [("threshold", -60.), ("ratio", 10.), ("release", 5.)] {
            let param = spec.params.iter().find(|p| p.id == id).unwrap();
            comp.set(param, value);
        }
        comp.key = Some("Backing".into());
        doc.tracks[1].inserts = vec![comp];
        // The key is heard ahead of this fader.
        doc.tracks[0].gain = 0.;
    })?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    let quiet = peak(&room.step(20));
    press(&mut room, 0);
    let loud = peak(&room.step(40));
    assert!(quiet > 0. && loud > 2. * quiet, "{quiet} {loud}");
    press(&mut room, 0);
    let again = peak(&room.step(20));
    assert!(again < 1.5 * quiet, "{quiet} {again}");
    assert!(room.studio.playback.is_some());
    Ok(())
}
/// A compressor on the track that is heard, keyed by the first one.
fn keyed(doc: &mut Session) {
    let mut comp = brotools_engine::plugins::Insert::new("comp");
    let spec = brotools_engine::plugins::spec("comp").unwrap();
    for (id, value) in [("threshold", -60.), ("ratio", 10.), ("release", 5.)] {
        let param = spec.params.iter().find(|p| p.id == id).unwrap();
        comp.set(param, value);
    }
    comp.key = Some("Backing".into());
    doc.tracks[1].inserts = vec![comp];
    // The key is heard ahead of this fader.
    doc.tracks[0].gain = 0.;
}
/// The second change comes before the player has taken the first.
#[test]
fn a_mute_reaches_keys_when_another_follows_at_once() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        keyed(doc);
        let keys = &mut doc.tracks[2];
        keys.routing.auxiliary = true;
        keys.input = None;
    })?;
    for i in [0, 2] {
        mode(&mut room, i, LATCH);
    }
    room.play()?;
    let quiet = peak(&room.step(20));
    press(&mut room, 0);
    press(&mut room, 2);
    let loud = peak(&room.step(40));
    assert!(quiet > 0. && loud > 2. * quiet, "{quiet} {loud}");
    // Once it was taken, nothing is brought again.
    press(&mut room, 2);
    assert_eq!(room.studio.riding.owed.len(), 1);
    assert!(!room.studio.riding.owed[0].1.gates.contains(&0));
    press(&mut room, 0);
    press(&mut room, 2);
    let again = peak(&room.step(20));
    assert!(again < 1.5 * quiet, "{quiet} {again}");
    Ok(())
}
/// The player takes the press late, and the loop comes round before the window
/// looks again.
#[test]
fn a_press_that_is_taken_late_in_a_loop_is_written_as_the_next_turn_plays() -> Result<()> {
    for looks in [0, 4] {
        let mut room = Room::new()?;
        change(&mut room, |doc| {
            doc.tracks[1].mute = true;
            doc.tracks[0].mute_points = switches(&[(0, false), (23_900, false)]);
        })?;
        mode(&mut room, 0, TOUCH);
        room.studio.cycle.recall(Some(0..24_000));
        room.play()?;
        while room.studio.now() < 4_000 {
            room.step(1);
        }
        let from = room.studio.now();
        press(&mut room, 0);
        let wait = room.studio.ears.change();
        assert!(peak(&room.step(looks)) > 0.001 || looks == 0);
        assert!(peak(&room.stall(8 - looks)) > 0.001);
        drop(wait);
        assert_eq!(peak(&room.stall(2)), 0.);
        // Round, and up to just ahead of the press. Then right behind it.
        let blocks = (24_000 / 256) - 10;
        room.stall(blocks);
        assert!(peak(&room.stall(1)) > 0.001);
        room.stall(3);
        assert_eq!(peak(&room.stall(1)), 0.);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        assert!(!track.mute_at(from - 1) && track.mute_at(from), "{track:?}");
        assert!(track.mute_at(23_899) && !track.mute_at(23_900));
    }
    Ok(())
}
#[test]
fn a_take_that_is_chosen_ahead_of_the_first_sound_keeps_its_mutes() -> Result<()> {
    let old = switches(&[(0, false), (6_000, true), (9_000, false)]);
    for pauses in [false, true] {
        let mut room = takes([true, false], [false, true])?;
        change(&mut room, |doc| {
            doc.tracks[0].mute_points = old.clone();
            doc.tracks[0].props.automation.mode = AutomationMode::Write;
        })?;
        room.play()?;
        if pauses {
            room.step(4);
            room.studio.run(Action::Pause)?;
            room.step(4);
        } else {
            // As a count-off does.
            let play = room.studio.playback.as_ref().unwrap();
            play.ctrl.waits.store(1_000, Relaxed);
            assert!(!room.studio.rides());
        }
        press(&mut room, 0);
        assert!(doc(&room).chosen()[0]);
        match pauses {
            true => room.studio.run(Action::Pause)?,
            false => {
                let play = room.studio.playback.as_ref().unwrap();
                play.ctrl.waits.store(0, Relaxed);
            }
        }
        while room.studio.cursor < 12_000 {
            room.step(1);
        }
        room.studio.run(Action::Stop)?;
        assert_eq!(doc(&room).tracks[0].mute_points, old, "{pauses}");
    }
    Ok(())
}
#[test]
fn presses_in_one_block_are_steps_of_their_own() -> Result<()> {
    let mut room = Room::new()?;
    for i in [0, 1] {
        mode(&mut room, i, LATCH);
    }
    room.play()?;
    room.step(8);
    let steps = room.studio.history.done();
    press(&mut room, 0);
    press(&mut room, 1);
    sounds(&mut room, 0, false);
    sounds(&mut room, 1, false);
    room.studio.run(Action::Stop)?;
    let written = |room: &Room| [0, 1].map(|i| doc(room).tracks[i].is_switched());
    assert_eq!(written(&room), [true, true]);
    assert_eq!(room.studio.history.done(), steps + 2);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(written(&room), [true, false]);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(written(&room), [false, false]);
    // The two tracks of a group are one press.
    change(&mut room, |doc| {
        doc.grouping.groups.push(Group::new(1, "Both"));
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
        }
    })?;
    room.play()?;
    room.step(8);
    let steps = room.studio.history.done();
    press(&mut room, 0);
    room.step(8);
    room.studio.run(Action::Stop)?;
    assert_eq!(written(&room), [true, true]);
    assert_eq!(room.studio.history.done(), steps + 1);
    Ok(())
}
/// The same for one that ends a mute, which the window has followed meanwhile.
#[test]
fn a_second_press_that_is_taken_late_in_a_loop_counts_from_where_it_was_made() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks[1].mute = true;
        doc.tracks[0].mute_points = switches(&[(0, false), (23_900, false)]);
    })?;
    mode(&mut room, 0, TOUCH);
    room.studio.cycle.recall(Some(0..24_000));
    room.play()?;
    room.step(8);
    press(&mut room, 0);
    sounds(&mut room, 0, false);
    let from = room.studio.now();
    press(&mut room, 0);
    let wait = room.studio.ears.change();
    assert_eq!(peak(&room.step(4)), 0.);
    drop(wait);
    room.stall(2);
    assert!(peak(&room.stall(1)) > 0.001);
    room.stall(24_000 / 256);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.mute_at(from - 1) && !track.mute_at(from), "{track:?}");
    Ok(())
}
/// The window has seen where a late press was heard, and hangs through the wrap.
#[test]
fn a_late_press_that_was_seen_is_played_from_there_in_the_next_turn() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks[1].mute = true;
        doc.tracks[0].mute_points = switches(&[(0, false), (23_900, false)]);
    })?;
    mode(&mut room, 0, TOUCH);
    room.studio.cycle.recall(Some(0..24_000));
    room.play()?;
    while room.studio.now() < 4_000 {
        room.step(1);
    }
    let from = room.studio.now();
    press(&mut room, 0);
    let wait = room.studio.ears.change();
    assert!(peak(&room.stall(8)) > 0.001);
    drop(wait);
    room.step(2);
    assert_eq!(peak(&room.step(1)), 0.);
    // Round to just ahead of the press, and on to where it was heard.
    room.stall((24_000 - 11 * 256) / 256);
    room.stall(2);
    assert!(peak(&room.stall(4)) > 0.001);
    assert!(peak(&room.stall(1)) > 0.001);
    room.stall(3);
    assert_eq!(peak(&room.stall(1)), 0.);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    let heard = track.mute_points.iter().find(|p| p.mute).unwrap().frame;
    assert!(
        heard >= from + 7 * 256 && heard <= from + 10 * 256,
        "{heard} {from}"
    );
    Ok(())
}
/// Write mode needs a stream of its own after a pause, and the pass is the same.
#[test]
fn a_take_that_is_chosen_in_a_pause_keeps_its_mutes_in_a_new_stream() -> Result<()> {
    let old = switches(&[(0, false), (6_000, true), (9_000, false)]);
    for (lent, key) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut room = takes([true, false], [false, true])?;
        change(&mut room, |doc| {
            doc.tracks[0].mute_points = old.clone();
            // Only that take is heard, as the other one can stay open.
            doc.tracks[1].gain = 0.;
            doc.tracks[2..].iter_mut().for_each(|t| t.mute = true);
        })?;
        room.play()?;
        room.step(4);
        room.studio.run(Action::Pause)?;
        room.step(4);
        mode(&mut room, 0, AutomationMode::Write);
        if lent {
            room.studio.lend_output();
            assert!(room.studio.playback.is_none() && room.studio.aside);
        }
        match key {
            true => room.studio.run(Action::ChooseTake(0))?,
            false => press(&mut room, 0),
        }
        assert!(doc(&room).chosen()[0]);
        room.studio.run(Action::Pause)?;
        let mut sounds = [false; 3];
        while room.studio.cursor < 12_000 {
            let heard = peak(&room.step(1)) > 0.001;
            // Before the mute, in it, and behind it, but for the fades.
            let parts = [2_000..5_500, 6_600..8_700, 9_600..12_000];
            for (part, sounds) in parts.iter().zip(&mut sounds) {
                *sounds |= heard && part.contains(&room.studio.cursor);
            }
        }
        assert_eq!(sounds, [true, false, true], "{lent} {key}");
        room.studio.run(Action::Stop)?;
        assert_eq!(doc(&room).tracks[0].mute_points, old, "{lent} {key}");
        // Playback that starts anew writes it as any other.
        mode(&mut room, 0, AutomationMode::Write);
        room.studio.run(Action::Seek(0))?;
        room.play()?;
        while room.studio.cursor < 12_000 {
            room.step(1);
        }
        room.studio.run(Action::Stop)?;
        assert_ne!(doc(&room).tracks[0].mute_points, old, "{lent} {key}");
    }
    Ok(())
}
/// Nobody has looked between the presses and the edit.
#[test]
fn presses_that_an_edit_finds_in_one_block_are_steps_of_their_own() -> Result<()> {
    // Playback stops for one of the edits, and goes on through the other.
    for rolls in [false, true] {
        let mut room = Room::new()?;
        for i in [0, 1] {
            mode(&mut room, i, LATCH);
        }
        room.play()?;
        room.step(8);
        let steps = room.studio.history.done();
        press(&mut room, 0);
        press(&mut room, 1);
        room.stall(8);
        let before = doc(&room).clone();
        room.studio.editing.carry = rolls;
        change(&mut room, |doc| doc.tracks[1].clips[0].start += 100)?;
        room.studio.history.record(before);
        assert_eq!(room.studio.history.done(), steps + 3, "{rolls}");
        room.step(8);
        room.studio.run(Action::Stop)?;
        let written = |room: &Room| [0, 1].map(|i| doc(room).tracks[i].is_switched());
        assert_eq!(written(&room), [true, true]);
        // What was still written after the edit is a step on top.
        while doc(&room).tracks[1].clips[0].start > 0 {
            room.studio.run(Action::Undo(false))?;
        }
        assert_eq!(written(&room), [true, true], "{rolls}");
        assert_eq!(room.studio.history.done(), steps + 2, "{rolls}");
        room.studio.run(Action::Undo(false))?;
        assert_eq!(written(&room), [true, false], "{rolls}");
        room.studio.run(Action::Undo(false))?;
        assert_eq!(written(&room), [false, false], "{rolls}");
    }
    Ok(())
}
