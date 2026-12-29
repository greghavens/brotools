//! Faders on simulated streams in virtual time.
use super::{hear::tests::Room, *};
use brotools_engine::Group;

fn doc(room: &Room) -> &Session {
    room.studio.doc.as_ref().unwrap()
}
fn mode(room: &mut Room, i: usize, mode: AutomationMode) {
    room.studio.answer(i, tracks::Ask::Automation(mode));
    assert_eq!(doc(room).tracks[i].props.automation.mode, mode);
}
/// Moves the fader as the mixer does, with the hand still on it.
fn pull(room: &mut Room, i: usize, gain: f32) {
    let at = room.studio.cursor;
    let mut next = room.studio.riding.shown(doc(room), i, at).into_owned();
    next.gain = gain;
    room.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
}
/// The window lets go of the controls once no button is down.
fn release(room: &mut Room) {
    room.studio.settle_mix();
    room.studio.riding.let_go();
}
/// What the strip does to the sound, once it has settled.
fn heard(room: &mut Room, i: usize) -> f32 {
    room.step(4);
    room.studio.meters.clear();
    room.step(4);
    let [before, after] = room.level(i);
    after[0] / before[0]
}
#[track_caller]
fn near(is: f32, wanted: f32) {
    assert!((is - wanted).abs() < 0.01, "{is} instead of {wanted}");
}
fn shown(room: &Room, i: usize) -> f32 {
    room.studio.riding.fader(doc(room), i, room.studio.cursor)
}

#[test]
fn touch_writes_while_the_fader_is_held() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Touch);
    let steps = room.studio.history.done();
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    pull(&mut room, 0, 0.25);
    near(heard(&mut room, 0), 0.25);
    near(shown(&room, 0), 0.25);
    // Nothing is written yet, and the fader itself has not moved.
    assert_eq!(doc(&room).tracks[0].gain, 1.);
    let to = room.studio.cursor;
    release(&mut room);
    room.step(1);
    assert_eq!(room.studio.history.done(), steps + 1);
    let track = doc(&room).tracks[0].clone();
    near(track.level_at(from - 512), 1.);
    near(track.level_at((from + to) / 2), 0.25);
    // It glides back, which is heard and seen right away.
    let half = track.level_at(to + 6_000);
    assert!(0.4 < half && half < 0.9, "{half}");
    room.step(60);
    near(heard(&mut room, 0), 1.);
    near(shown(&room, 0), 1.);
    // The next stream has it in its own curves.
    room.studio.run(Action::Stop)?;
    room.studio.run(Action::Seek(from + 256))?;
    room.play()?;
    near(heard(&mut room, 0), 0.25);
    room.studio.run(Action::Stop)?;
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].gain_points.is_empty());
    Ok(())
}
#[test]
fn a_fader_that_is_only_touched_holds_its_level() -> Result<()> {
    let mut room = Room::new()?;
    let points = [(0, 1.), (48_000, 0.)].map(|(frame, gain)| brotools_engine::GainPoint {
        frame,
        gain,
        step: false,
    });
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points = points.to_vec().into();
    mode(&mut room, 0, AutomationMode::Touch);
    room.play()?;
    room.step(30);
    let level = shown(&room, 0);
    room.studio.answer(0, tracks::Ask::Touch);
    room.step(60);
    near(shown(&room, 0), level);
    near(heard(&mut room, 0), level);
    release(&mut room);
    room.step(1);
    let track = &doc(&room).tracks[0];
    near(track.level_at(room.studio.cursor - 1_024), level);
    Ok(())
}
#[test]
fn latch_writes_until_the_transport_stops() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Latch);
    let steps = room.studio.history.done();
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.step(20);
    pull(&mut room, 0, 0.25);
    release(&mut room);
    near(heard(&mut room, 0), 0.25);
    assert_eq!(room.studio.history.done(), steps);
    // A pause ends the pass too.
    room.studio.run(Action::Play)?;
    let to = room.studio.cursor;
    assert!(room.studio.paused);
    assert_eq!(room.studio.history.done(), steps + 1);
    let track = &doc(&room).tracks[0];
    near(track.level_at(20 * 256), 0.5);
    near(track.level_at(to - 512), 0.25);
    assert_eq!(track.props.automation.mode, AutomationMode::Latch);
    // While stopped the fader does not write, and says so.
    let before = doc(&room).clone();
    pull(&mut room, 0, 0.9);
    assert_eq!(doc(&room), &before);
    assert!(room.studio.status.contains("follows its volume automation"));
    // The paused stream has older curves, but goes on with the new ones.
    room.studio.run(Action::Seek(20 * 256))?;
    room.studio.run(Action::Play)?;
    let at = |room: &Room| doc(room).tracks[0].level_at(room.studio.cursor);
    let is = heard(&mut room, 0);
    near(is, at(&room));
    Ok(())
}
#[test]
fn write_covers_the_whole_pass_and_then_becomes_touch() -> Result<()> {
    let mut room = Room::new()?;
    let old = brotools_engine::GainPoint {
        frame: 8_000,
        gain: 0.1,
        step: true,
    };
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points = vec![old].into();
    room.studio.doc.as_mut().unwrap().tracks[0].gain = 0.5;
    mode(&mut room, 0, AutomationMode::Write);
    room.play()?;
    room.step(2);
    pull(&mut room, 0, 0.8);
    release(&mut room);
    near(heard(&mut room, 0), 0.8);
    room.step(50);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    // The old point in the middle of the pass is gone.
    near(track.level_at(9_000), 0.8);
    near(track.level_at(40_000), 0.05);
    assert_eq!(track.props.automation.mode, AutomationMode::Touch);
    // A pause is an end as well.
    mode(&mut room, 0, AutomationMode::Write);
    room.play()?;
    room.step(5);
    room.studio.run(Action::Play)?;
    assert!(room.studio.paused);
    let track = &doc(&room).tracks[0];
    assert_eq!(track.props.automation.mode, AutomationMode::Touch);
    Ok(())
}
#[test]
fn a_loop_ends_the_pass_and_plays_it() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Latch);
    room.studio.cycle.recall(Some(8_000..24_000));
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.25);
    release(&mut room);
    let from = room.studio.cursor;
    let mut last = 0;
    while last <= room.studio.cursor {
        last = room.studio.cursor;
        room.step(1);
    }
    let track = &doc(&room).tracks[0];
    assert!(!track.gain_points.is_empty());
    near(track.level_at(from + 2_000), 0.25);
    let written = doc(&room).clone();
    while room.studio.cursor < from + 2_000 {
        room.step(1);
    }
    near(heard(&mut room, 0), 0.25);
    assert_eq!(doc(&room), &written);
    Ok(())
}
#[test]
fn an_edit_in_the_middle_keeps_what_was_moved() -> Result<()> {
    // Once through a command, and once by one that asks for nothing.
    for quiet in [false, true] {
        let mut room = Room::new()?;
        mode(&mut room, 0, AutomationMode::Latch);
        let steps = room.studio.history.done();
        room.play()?;
        room.step(10);
        pull(&mut room, 0, 0.25);
        release(&mut room);
        room.step(20);
        let inside = room.studio.cursor - 1_024;
        if quiet {
            // The track also moves to another place.
            let mut next = doc(&room).clone();
            next.tracks.swap(0, 2);
            let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
            room.studio.refresh(next, path, pool)?;
        } else {
            room.studio.selection = Some((1, 0));
            room.studio.run(Action::Delete)?;
            assert_eq!(room.studio.history.done(), steps + 2);
            room.studio.run(Action::Undo(false))?;
        }
        let ridden = if quiet { 2 } else { 0 };
        near(doc(&room).tracks[ridden].level_at(inside), 0.25);
        assert!(room.studio.riding.held.is_empty());
    }
    Ok(())
}
#[test]
fn a_group_is_written_where_its_tracks_write() -> Result<()> {
    let mut room = Room::new()?;
    let session = room.studio.doc.as_mut().unwrap();
    session.grouping.groups.push(Group::new(1, "Band"));
    for track in &mut session.tracks {
        track.props.groups.insert(1);
    }
    session.tracks[1].gain = 0.5;
    session.tracks[0].props.automation.mode = AutomationMode::Touch;
    session.tracks[1].props.automation.mode = AutomationMode::Touch;
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.5);
    near(heard(&mut room, 0), 0.5);
    near(heard(&mut room, 1), 0.25);
    release(&mut room);
    room.step(1);
    let tracks = &doc(&room).tracks;
    assert!(!tracks[0].gain_points.is_empty() && !tracks[1].gain_points.is_empty());
    // One without a mode that writes has simply been moved.
    assert!(tracks[2].gain_points.is_empty());
    near(tracks[2].gain, 0.5);
    Ok(())
}
#[test]
fn a_vca_master_is_written_and_leads_its_group() -> Result<()> {
    let mut room = Room::new()?;
    let session = room.studio.doc.as_mut().unwrap();
    session.grouping.groups.push(Group::new(1, "Band"));
    session.tracks[0].props.groups.insert(1);
    let mut master = Track::auxiliary("VCA".into());
    master.routing.auxiliary = false;
    master.props.vca = Some(brotools_engine::Vca { group: Some(1) });
    session.tracks.push(master);
    let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
    let next = doc(&room).clone();
    room.studio.refresh(next, path, pool)?;
    mode(&mut room, 3, AutomationMode::Touch);
    room.play()?;
    room.step(10);
    pull(&mut room, 3, 0.5);
    near(heard(&mut room, 0), 0.5);
    near(shown(&room, 0), 0.5);
    release(&mut room);
    room.step(1);
    assert!(!doc(&room).tracks[3].gain_points.is_empty());
    assert!(doc(&room).tracks[0].gain_points.is_empty());
    Ok(())
}
#[test]
fn automation_goes_off_and_on_while_playing() -> Result<()> {
    let mut room = Room::new()?;
    let points = [(0, 0.5), (4_000, 0.5), (12_000, 0.1)];
    let points = points.map(|(frame, gain)| brotools_engine::GainPoint {
        frame,
        gain,
        step: false,
    });
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points = points.to_vec().into();
    room.play()?;
    room.step(8);
    near(heard(&mut room, 0), 0.5);
    room.studio.selection = Some((1, 0));
    mode(&mut room, 0, AutomationMode::Off);
    assert!(room.studio.playback.is_some());
    assert_eq!(room.studio.selection, Some((1, 0)));
    let still = shown(&room, 0);
    room.step(40);
    near(heard(&mut room, 0), still);
    // The fader is free meanwhile.
    pull(&mut room, 0, 0.8);
    release(&mut room);
    near(heard(&mut room, 0), 0.8);
    mode(&mut room, 0, AutomationMode::Read);
    near(heard(&mut room, 0), 0.1);
    near(shown(&room, 0), 0.1);
    Ok(())
}
