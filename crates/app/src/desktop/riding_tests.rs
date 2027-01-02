//! Faders on simulated streams in virtual time.
use super::{hear::tests::Room, *};
use brotools_engine::Group;

pub(in crate::desktop) fn doc(room: &Room) -> &Session {
    room.studio.doc.as_ref().unwrap()
}
pub(in crate::desktop) fn mode(room: &mut Room, i: usize, mode: AutomationMode) {
    room.studio.answer(i, tracks::Ask::Automation(mode));
    assert_eq!(doc(room).tracks[i].props.automation.mode, mode);
}
/// Moves the fader as the mixer does, with the hand still on it.
pub(in crate::desktop) fn pull(room: &mut Room, i: usize, gain: f32) {
    let at = room.studio.cursor;
    let mut next = room.studio.riding.shown(doc(room), i, at).into_owned();
    next.gain = gain;
    room.studio.answer(i, tracks::Ask::Mix(Box::new(next)));
}
/// The window lets go of the controls once no button is down.
pub(in crate::desktop) fn release(room: &mut Room) {
    room.studio.rest_mix();
    room.studio.let_go(|hand, _| hand == Hand::Window);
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
fn trim_changes_the_curve_that_is_there() -> Result<()> {
    let mut room = Room::new()?;
    let ramp = points(&[(0, 1., false), (48_000, 0.5, false)]);
    change(&mut room, |doc| doc.tracks[0].gain_points = ramp.clone())?;
    let old = doc(&room).tracks[0].clone();
    mode(&mut room, 0, AutomationMode::Touch);
    room.studio.answer(0, tracks::Ask::Trim(true));
    let done = room.studio.history.done();
    room.play()?;
    room.step(10);
    // The fader shows the change alone.
    assert_eq!(shown(&room, 0), 1.);
    pull(&mut room, 0, 0.5);
    let from = room.studio.cursor;
    let is = heard(&mut room, 0);
    near(is, 0.5 * old.level_at(room.studio.cursor));
    near(shown(&room, 0), 0.5);
    room.step(20);
    let to = room.studio.cursor;
    release(&mut room);
    room.step(60);
    assert_eq!(shown(&room, 0), 1.);
    let is = heard(&mut room, 0);
    near(is, old.level_at(room.studio.cursor));
    room.studio.run(Action::Stop)?;
    let track = doc(&room).tracks[0].clone();
    for (at, by) in [
        (from - 512, 1.),
        (from + 2_000, 0.5),
        (to - 512, 0.5),
        (40_000, 1.),
    ] {
        near(track.level_at(at), by * old.level_at(at));
    }
    // It is saved with its mode, and is one step.
    let text = serde_json::to_string(doc(&room))?;
    assert_eq!(serde_json::from_str::<Session>(&text)?, *doc(&room));
    assert_eq!(room.studio.history.done(), done + 1);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks[0].gain_points, ramp);
    // Every turn of a loop is a pass, and the next one has it below.
    room.studio.cycle.recall(Some(8_000..24_000));
    room.play()?;
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.step(2);
    while room.studio.cursor < 20_000 {
        room.step(1);
    }
    while room.studio.cursor > 12_000 {
        room.step(1);
    }
    near(shown(&room, 0), 1.);
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room).tracks[0].level_at(40_000), old.level_at(40_000));
    Ok(())
}
#[test]
fn deferred_trim_preserves_the_main_curve_until_exit_or_a_manual_merge() -> Result<()> {
    let mut edit = Room::new()?;
    let main = doc(&edit).tracks[0].gain_points.clone();
    edit.studio.edit_trim_point(0, What::Volume, 0, Some(1.))?;
    edit.studio
        .edit_trim_point(0, What::Volume, 500, Some(0.5))?;
    let track = &doc(&edit).tracks[0];
    near(track.trim_at(0), 1.);
    near(track.trim_at(500), 0.5);
    assert_eq!(track.gain_points, main);
    edit.studio.edit_trim_point(0, What::Volume, 500, None)?;
    near(doc(&edit).tracks[0].trim_at(500), 1.);
    edit.studio.run(Action::Undo(false))?;
    near(doc(&edit).tracks[0].trim_at(500), 0.5);
    for policy in [usual::Coalesce::Manual, usual::Coalesce::Exit] {
        let mut room = Room::new()?;
        room.studio.preferences.usual.coalesce = policy;
        room.studio.follow_usual();
        let ramp = points(&[(0, 1., false), (48_000, 0.5, false)]);
        change(&mut room, |doc| doc.tracks[0].gain_points = ramp.clone())?;
        mode(&mut room, 0, AutomationMode::Touch);
        room.studio.set_trim(0, true)?;
        room.play()?;
        room.step(10);
        let from = room.studio.cursor;
        pull(&mut room, 0, 0.5);
        let is = heard(&mut room, 0);
        let expected = |at: u64| level_at((1., &ramp), at) * 0.5;
        near(is, expected(room.studio.cursor));
        assert!(room.studio.coalesce_trim(&[0].into()).is_err());
        room.step(20);
        release(&mut room);
        room.step(3);
        room.studio.run(Action::Stop)?;
        let at = from + 2_000;
        let track = &doc(&room).tracks[0];
        assert!(track.has_trim());
        assert_eq!(track.gain_points, ramp);
        near(track.level_at(at), expected(at));
        near(track.trim_at(at), 0.5);
        let trace = room
            .studio
            .riding
            .trace(doc(&room), 0, What::Volume, &Sums::default())
            .unwrap();
        let [relative, combined] = trace.trim_levels(at).unwrap();
        near(relative, mix::throw(0.5));
        near(combined, mix::throw(track.level_at(at)));
        near(trace.at(at), mix::throw(level_at((1., &ramp), at)));
        assert_eq!(
            serde_json::from_str::<Session>(&serde_json::to_string(doc(&room))?)?,
            *doc(&room)
        );
        room.studio.run(Action::Seek(at))?;
        near(shown(&room, 0), 0.5);
        room.play()?;
        let is = heard(&mut room, 0);
        near(is, expected(room.studio.cursor));
        room.studio.run(Action::Stop)?;
        room.studio.set_trim(0, false)?;
        if policy == usual::Coalesce::Manual {
            assert!(doc(&room).tracks[0].has_trim());
            room.studio.track_do_on(0, board::Do::CoalesceTrim);
        }
        let track = &doc(&room).tracks[0];
        assert!(!track.has_trim());
        near(track.level_at(at), expected(at));
        near(track.trim_at(at), 1.);
        room.studio.run(Action::Undo(false))?;
        let track = &doc(&room).tracks[0];
        assert!(track.has_trim());
        assert_eq!(track.gain_points, ramp);
        assert_eq!(track.props.automation.trim, policy == usual::Coalesce::Exit);
        room.studio.run(Action::Undo(true))?;
        assert!(!doc(&room).tracks[0].has_trim());
    }
    Ok(())
}
#[test]
fn a_new_trim_pass_replaces_the_previous_factor_and_can_merge_on_release() -> Result<()> {
    for policy in [usual::Coalesce::Pass, usual::Coalesce::Manual] {
        let mut room = Room::new()?;
        room.studio.preferences.usual.coalesce = policy;
        room.studio.follow_usual();
        change(&mut room, |doc| {
            let own = &mut doc.tracks[0];
            own.gain = 0.8;
            own.set_trim_points(points(&[(0, 0.5, false)]));
        })?;
        mode(&mut room, 0, AutomationMode::Touch);
        room.studio.set_trim(0, true)?;
        room.play()?;
        near(heard(&mut room, 0), 0.4);
        near(shown(&room, 0), 0.5);
        let at = room.studio.cursor + 1000;
        pull(&mut room, 0, 0.75);
        near(heard(&mut room, 0), 0.6);
        release(&mut room);
        room.step(8);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        near(track.level_at(0), 0.4);
        near(track.level_at(at), 0.6);
        assert_eq!(track.has_trim(), policy == usual::Coalesce::Manual);
        near(track.level_at(40_000), 0.4);
    }
    Ok(())
}
#[test]
fn trim_exit_coalesces_only_followers_in_one_history_step() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.preferences.usual.coalesce = usual::Coalesce::Exit;
    room.studio.follow_usual();
    change(&mut room, |doc| {
        doc.grouping.groups.push(Group::new(1, "Band"));
        for (n, track) in doc.tracks.iter_mut().enumerate() {
            if n < 2 {
                track.props.groups.insert(1);
            }
            track.props.automation.trim = true;
            track.set_trim_points(points(&[(0, 0.5, true)]));
        }
    })?;
    room.studio.set_trim(0, false)?;
    let tracks = &doc(&room).tracks;
    assert!(!tracks[0].has_trim() && !tracks[1].has_trim() && tracks[2].has_trim());
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks.iter().all(Track::has_trim));
    room.studio.coalesce_trim(&[0, 2].into())?;
    let tracks = &doc(&room).tracks;
    assert!(!tracks[0].has_trim() && tracks[1].has_trim() && !tracks[2].has_trim());
    assert!(tracks[0].props.automation.trim);
    near(shown(&room, 0), 1.);
    Ok(())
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
    // It is written as it goes, and the fader itself has not moved.
    let track = &doc(&room).tracks[0];
    assert_eq!(track.gain, 1.);
    near(track.level_at(from + 300), 0.25);
    let to = room.studio.cursor;
    release(&mut room);
    room.step(1);
    // The step ends with the pass.
    assert_eq!(room.studio.history.done(), steps);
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
    room.studio.answer(0, tracks::Ask::Touch(What::Volume));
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
    room.studio.run(Action::Pause)?;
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
fn auto_join_restarts_only_previously_latched_and_still_writable_controls() -> Result<()> {
    for manual in [false, true] {
        let mut room = Room::new()?;
        room.studio.riding.auto_join = !manual;
        for i in 0..2 {
            mode(&mut room, i, AutomationMode::Latch);
        }
        room.play()?;
        room.step(10);
        pull(&mut room, 0, 0.25);
        release(&mut room);
        pull(&mut room, 1, 0.5);
        release(&mut room);
        room.step(20);
        room.studio.run(Action::Stop)?;
        let marker = room.studio.riding.join.as_ref().unwrap().frame;
        assert_eq!(
            room.studio.riding.join_marker(),
            (!manual).then_some(marker)
        );
        room.studio
            .set_safe(1, brotools_engine::Part::Output, true)?;
        room.studio.run(Action::Seek(marker + 512))?;
        room.play()?;
        room.step(5);
        assert!(!room.studio.riding.writes_now(|_| true));
        room.studio.run(Action::Stop)?;
        room.studio.run(Action::Seek(0))?;
        let previous = doc(&room).clone();
        room.play()?;
        room.step(4);
        assert!(room.studio.cursor < marker);
        assert!(!room.studio.riding.writes_now(|_| true));
        if manual {
            room.studio.join_pass();
            room.step(5);
            assert!(room.studio.cursor < marker);
        } else {
            room.step(32);
            assert!(room.studio.cursor > marker);
        }
        assert!(room.studio.riding.is_held(0, What::Volume));
        assert!(!room.studio.riding.is_held(1, What::Volume));
        assert_eq!(room.studio.riding.join_marker(), None);
        near(heard(&mut room, 0), 0.25);
        room.step(40);
        room.studio.run(Action::Stop)?;
        near(doc(&room).tracks[0].level_at(marker + 3_000), 0.25);
        assert_eq!(doc(&room).tracks[1], previous.tracks[1]);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(
            doc(&room).tracks[0].gain_points,
            previous.tracks[0].gain_points
        );
        room.studio.riding.forget();
        assert!(room.studio.riding.join.is_none() && !room.studio.riding.auto_join);
    }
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
    room.studio.run(Action::Pause)?;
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
            room.studio.editing.carry = true;
            room.studio.refresh(next, path, pool)?;
            assert!(room.studio.playback.is_some());
        } else {
            room.studio.selection = Some((1, 0));
            room.studio.run(Action::Delete)?;
            assert_eq!(room.studio.history.done(), steps + 2);
            room.studio.run(Action::Undo(false))?;
        }
        let ridden = if quiet { 2 } else { 0 };
        near(doc(&room).tracks[ridden].level_at(inside), 0.25);
        if !quiet {
            // The edit has stopped playback.
            room.studio.run(Action::Seek(inside - 2_048))?;
            room.play()?;
        }
        // The fader stays where it was put, on the track wherever it went.
        near(heard(&mut room, ridden), 0.25);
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

const TOUCH: AutomationMode = AutomationMode::Touch;
const LATCH: AutomationMode = AutomationMode::Latch;
const WRITE: AutomationMode = AutomationMode::Write;
pub(in crate::desktop) fn points(all: &[(u64, f32, bool)]) -> Points {
    let point =
        |&(frame, gain, step): &(u64, f32, bool)| brotools_engine::GainPoint { frame, gain, step };
    all.iter().map(point).collect()
}
pub(in crate::desktop) fn change(room: &mut Room, change: impl FnOnce(&mut Session)) -> Result<()> {
    let mut next = doc(room).clone();
    change(&mut next);
    let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
    room.studio.refresh(next, path, pool)
}
#[test]
fn a_ride_counts_as_a_change_before_playback_stops() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    room.studio.commit_pending_mix();
    room.studio.saved = room.studio.doc.clone();
    room.play()?;
    room.step(4);
    assert!(!room.studio.dirty());
    pull(&mut room, 0, 0.5);
    assert!(room.studio.dirty());
    release(&mut room);
    // The first block has it, and the window sees that with the next frame.
    room.step(2);
    assert!(room.studio.dirty());
    assert!(!doc(&room).tracks[0].gain_points.is_empty());
    Ok(())
}
#[test]
fn a_refused_edit_leaves_the_ride_alone() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.step(2);
    let refused = change(&mut room, |doc| {
        doc.tracks[2].routing.output = Some("Nowhere".into());
    });
    assert!(refused.is_err());
    near(heard(&mut room, 0), 0.5);
    let to = room.studio.cursor;
    room.studio.run(Action::Stop)?;
    near(doc(&room).tracks[0].level_at(to - 512), 0.5);
    Ok(())
}
#[test]
fn an_edit_during_a_pass_is_a_step_of_its_own() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    let steps = room.studio.history.done();
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.step(10);
    let inside = room.studio.cursor - 512;
    // This one asks for nothing before it.
    let before = doc(&room).clone();
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("New".into()))
    })?;
    room.studio.history.record(before);
    assert_eq!(room.studio.history.done(), steps + 2);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks.len(), 3);
    near(doc(&room).tracks[0].level_at(inside), 0.5);
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].gain_points.is_empty());
    Ok(())
}
#[test]
fn a_dialog_ends_the_ride_and_finds_all_of_it() -> Result<()> {
    for writes in [false, true] {
        let mut room = Room::new()?;
        mode(&mut room, 0, if writes { WRITE } else { LATCH });
        let steps = room.studio.history.done();
        room.play()?;
        room.step(4);
        pull(&mut room, 0, 0.5);
        release(&mut room);
        room.step(10);
        room.studio.open_routes(routes::Page::Bus);
        let draft = doc(&room).clone();
        let to = room.studio.cursor;
        room.step(20);
        // Nothing is written behind it, and the window can stay open too.
        assert_eq!(doc(&room), &draft);
        assert!(room.studio.riding.holds.is_empty());
        near(draft.tracks[0].level_at(to - 300), 0.5);
        room.studio.confirm_close = true;
        room.step(1);
        room.studio.confirm_close = false;
        assert_eq!(doc(&room), &draft);
        // Playback goes on through all of that, and ends behind it too.
        room.studio.run(Action::Play)?;
        assert_eq!(doc(&room), &draft);
        change(&mut room, |doc| {
            *doc = draft.clone();
            doc.tracks[1].name = "Snare".into();
        })?;
        room.studio.routes = None;
        room.step(2);
        let now = doc(&room);
        assert_eq!(now.tracks[0].gain_points, draft.tracks[0].gain_points);
        assert_eq!(now.tracks[1].name, "Snare");
        let after = if writes { TOUCH } else { LATCH };
        assert_eq!(now.tracks[0].props.automation.mode, after);
        assert!(!room.studio.riding.waits() && !room.studio.history.is_open());
        assert!(room.studio.history.done() > steps);
    }
    Ok(())
}
#[test]
fn write_stays_armed_until_a_pass_and_through_edits_in_it() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[1].gain_points = points(&[(0, 0.5, false)]);
    mode(&mut room, 0, WRITE);
    // Nothing plays, so no pass is over.
    change(&mut room, |doc| {
        doc.tracks[2].props.comments = "later".into()
    })?;
    room.studio.end_playback("Stopped");
    assert_eq!(doc(&room).tracks[0].props.automation.mode, WRITE);
    room.play()?;
    room.step(6);
    pull(&mut room, 0, 0.5);
    release(&mut room);
    // Playback goes on through this.
    mode(&mut room, 1, AutomationMode::Off);
    room.step(10);
    let to = room.studio.cursor;
    near(heard(&mut room, 0), 0.5);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert_eq!(track.props.automation.mode, TOUCH);
    near(track.level_at(to), 0.5);
    Ok(())
}
#[test]
fn saving_and_other_tracks_do_not_end_a_ride() -> Result<()> {
    for how in 0..2 {
        let mut room = Room::new()?;
        let doc_ = room.studio.doc.as_mut().unwrap();
        doc_.tracks[0].gain_points = points(&[(0, 1., false)]);
        mode(&mut room, 0, LATCH);
        room.play()?;
        room.step(4);
        pull(&mut room, 0, 0.25);
        release(&mut room);
        room.step(2);
        match how {
            0 => room.studio.commit_pending_mix(),
            _ => mode(&mut room, 1, TOUCH),
        }
        room.step(80);
        near(heard(&mut room, 0), 0.25);
        near(shown(&room, 0), 0.25);
    }
    Ok(())
}
#[test]
fn every_turn_of_a_loop_ends_a_pass_however_short() -> Result<()> {
    // The transport stands at the same frame after each of these blocks.
    for (range, stall) in [(8_000..8_256, 1), (8_000..8_128, 1), (8_000..12_000, 60)] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.5, false), (40_000, 0.5, false)]);
        mode(&mut room, 0, WRITE);
        room.studio.cursor = range.start;
        room.studio.cycle.recall(Some(range.clone()));
        room.play()?;
        room.stall(stall);
        room.step(1);
        room.stall(stall);
        room.step(2);
        let track = &doc(&room).tracks[0];
        assert_eq!(track.props.automation.mode, TOUCH, "{range:?}");
        // To the last frame, and from the first.
        let inside = track.gain_points.iter().map(|p| p.frame);
        let inside = inside.collect::<Vec<_>>();
        assert!(inside.contains(&range.start), "{inside:?}");
        assert!(inside.contains(&(range.end - 1)), "{inside:?}");
        assert!(room.studio.riding.holds.is_empty());
    }
    Ok(())
}
#[test]
fn a_hand_stays_on_through_turns_that_nobody_saw() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    room.studio.cycle.recall(Some(8_000..12_000));
    room.studio.cursor = 8_000;
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.25);
    room.stall(60);
    room.step(1);
    let track = &doc(&room).tracks[0];
    for frame in [8_000, 8_100, 10_000, 11_999] {
        near(track.level_at(frame), 0.25);
    }
    near(heard(&mut room, 0), 0.25);
    let held = |room: &Room| {
        let mut open = room.studio.riding.holds.iter().filter(|h| h.open);
        open.any(|h| h.hands.contains_key(&Hand::Window))
    };
    assert!(held(&room));
    release(&mut room);
    assert!(!held(&room));
    Ok(())
}
#[test]
fn a_stop_counts_what_the_window_has_not_seen() -> Result<()> {
    // It stops before the window looks for the first time, and right after a
    // turn of the loop.
    for (seen, unseen) in [(0, 6), (4, 14)] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.5, false), (40_000, 1., false)]);
        mode(&mut room, 0, WRITE);
        room.studio.cycle.recall(Some(8_000..12_000));
        room.studio.cursor = 8_000;
        room.play()?;
        room.step(seen);
        room.stall(unseen);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        assert_eq!(track.props.automation.mode, TOUCH);
        let frames = track.gain_points.iter().map(|p| p.frame);
        let frames = frames.collect::<Vec<_>>();
        assert!(frames.contains(&8_000), "{frames:?}");
        assert_eq!(frames.contains(&11_999), seen > 0, "{frames:?}");
    }
    Ok(())
}
#[test]
fn moves_that_the_stream_had_no_room_for_follow() -> Result<()> {
    let (mut room, before) = ramps()?;
    crowd(&mut room, 1)?;
    pull(&mut room, 0, 0.9);
    release(&mut room);
    assert!(room.studio.riding.late);
    let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.step(100);
    assert!(!room.studio.riding.late);
    // However short it was, it is heard, and written on its way back.
    let track = &doc(&room).tracks[0];
    assert!(track.level_at(from + 2_000) > 0.6);
    near(
        track.level_at(from + 14_000),
        before.level_at(from + 14_000),
    );
    let level = heard(&mut room, 0);
    near(level, before.level_at(room.studio.cursor));
    Ok(())
}
#[test]
fn a_short_selection_is_written_from_end_to_end() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
        points(&[(0, 0., false), (48_000, 1., false)]);
    mode(&mut room, 0, WRITE);
    room.studio.span = Some(tools::Span::over(0..=0, &(24_000..26_000)));
    room.studio.cursor = 24_000;
    room.play()?;
    // It is over before the window looks for the first time.
    room.stall(100);
    room.step(2);
    assert!(room.studio.playback.is_none());
    let track = &doc(&room).tracks[0];
    near(track.level_at(24_000), 0.5);
    near(track.level_at(25_999), 0.5);
    near(track.level_at(23_000), 23. / 48.);
    assert_eq!(track.props.automation.mode, TOUCH);
    Ok(())
}
#[test]
fn each_fader_goes_with_its_own_hand() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    mode(&mut room, 1, TOUCH);
    room.play()?;
    room.step(4);
    for (n, i) in [(1, 0), (2, 1)] {
        room.studio.riding.hand = Hand::Desk(0, n);
        pull(&mut room, i, 0.25);
        room.studio.riding.holds[i]
            .hands
            .insert(Hand::Desk(0, n), None);
    }
    room.studio.riding.hand = Hand::Window;
    room.step(10);
    let to = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.studio.let_go(|hand, _| hand == Hand::Desk(0, 1));
    release(&mut room);
    room.step(80);
    near(shown(&room, 0), 1.);
    near(shown(&room, 1), 0.25);
    // Not a frame longer than it was held.
    let track = &doc(&room).tracks[0];
    let quarter = track.gain_points.iter().filter(|p| p.gain < 0.3);
    assert_eq!(quarter.map(|p| p.frame).max(), Some(to));
    Ok(())
}
#[test]
fn a_fader_that_may_not_move_moves_nothing() -> Result<()> {
    let mut room = Room::new()?;
    let session = room.studio.doc.as_mut().unwrap();
    session.grouping.groups.push(Group::new(1, "Band"));
    for track in &mut session.tracks {
        track.props.groups.insert(1);
    }
    session.tracks[0].gain_points = points(&[(0, 0.5, false)]);
    session.tracks[1].props.automation.mode = TOUCH;
    room.play()?;
    room.step(4);
    let before = doc(&room).clone();
    pull(&mut room, 0, 0.1);
    room.step(4);
    release(&mut room);
    room.step(4);
    assert_eq!(doc(&room), &before);
    assert!(room.studio.status.contains("follows its volume automation"));
    Ok(())
}
#[test]
fn what_follows_a_ride_plays_while_the_window_hangs() -> Result<()> {
    for member in [false, true] {
        let mut room = Room::new()?;
        let session = room.studio.doc.as_mut().unwrap();
        session.tracks[1].mute = true;
        // A short silence, well after the fader is back.
        let gap = [(0, 1., true), (24_000, 0., true), (30_000, 1., true)];
        session.tracks[0].gain_points = points(&gap);
        session.grouping.groups.push(Group::new(1, "Band"));
        session.tracks[0].props.groups.insert(1);
        let mut master = Track::auxiliary("VCA".into());
        master.routing.auxiliary = false;
        master.props.vca = Some(brotools_engine::Vca { group: Some(1) });
        session.tracks.push(master);
        change(&mut room, |_| ())?;
        let ridden = if member { 3 } else { 0 };
        mode(&mut room, ridden, TOUCH);
        room.play()?;
        room.step(10);
        pull(&mut room, ridden, 0.5);
        room.step(4);
        if !member {
            release(&mut room);
        }
        room.step(2);
        let loud = |out: &[f32]| out.iter().any(|x| *x != 0.);
        let at = room.studio.cursor.div_ceil(256) as usize;
        assert!(loud(&room.stall(90 - at)));
        // The master is still held, and the gap is there all the same.
        assert!(!loud(&room.stall(10)));
        assert!(loud(&room.stall(30)));
    }
    Ok(())
}
#[test]
fn an_input_follows_the_hand_too() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 1, TOUCH);
    room.studio.arm(1, arm::Press::Record(arm::Reach::One));
    room.studio.arm(1, arm::Press::Input(arm::Reach::One));
    room.studio.doc.as_mut().unwrap().tracks[0].mute = true;
    room.studio.mix();
    room.play()?;
    room.step(20);
    let out = room.step(1);
    near(out[0], 0.1);
    pull(&mut room, 1, 0.5);
    room.step(10);
    near(room.step(1)[0] * 10., 0.5);
    release(&mut room);
    room.step(10);
    near(room.step(1)[0] * 10., 1.);
    Ok(())
}
#[test]
fn two_touches_are_one_step() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    let steps = room.studio.history.done();
    room.play()?;
    for level in [0.5, 0.25] {
        room.step(6);
        pull(&mut room, 0, level);
        room.step(6);
        release(&mut room);
        room.step(60);
    }
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.history.done(), steps + 1);
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].gain_points.is_empty());
    Ok(())
}
#[test]
fn a_routing_folder_is_written_like_any_strip() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.add_folder("Bus", 0, true).unwrap();
        doc.add_folder("Plain", 0, false).unwrap();
        for track in &mut doc.tracks {
            track.props.automation.mode = WRITE;
        }
    })?;
    room.play()?;
    room.step(4);
    room.studio.run(Action::Stop)?;
    for track in &doc(&room).tracks {
        let bare = track.kind() == Kind::Folder;
        assert_eq!(track.gain_points.is_empty(), bare, "{}", track.name);
    }
    Ok(())
}
#[test]
fn only_what_changed_in_a_send_is_set() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[0].routing.sends = vec![brotools_engine::Send {
            bus: "Verb".into(),
            gain: 1.,
            gain_points: points(&[(0, 0.25, false)]),
            ..Default::default()
        }];
    })?;
    mode(&mut room, 0, AutomationMode::Off);
    let mut next = groups::resting(&doc(&room).tracks[0].routing.sends[0]);
    assert_eq!(next.gain, 0.25);
    next.pre_fader = true;
    let mut set = doc(&room).clone();
    groups::set_send(&mut set, 0, 0, next)?;
    let send = &set.tracks[0].routing.sends[0];
    assert_eq!((send.gain, send.still.unwrap().gain), (1., 0.25));
    assert!(send.pre_fader);
    Ok(())
}
#[test]
fn sends_are_heard_as_they_are_turned() -> Result<()> {
    for recording in [false, true] {
        let mut room = Room::new()?;
        change(&mut room, |doc| {
            doc.tracks.push(Track::auxiliary("Verb".into()));
            // One that is recorded, whose sends the live side plays.
            doc.tracks[2].routing.sends = vec![brotools_engine::Send {
                bus: "Verb".into(),
                gain: 0.5,
                ..Default::default()
            }];
            for (track, gain) in doc.tracks[..2].iter_mut().zip([0.5, 1e-3]) {
                track.props.groups.insert(1);
                track.routing.sends = vec![brotools_engine::Send {
                    bus: "Verb".into(),
                    gain,
                    ..Default::default()
                }];
            }
            let mut group = brotools_engine::Group::new(1, "Band");
            group.attributes = Some(BTreeSet::from([Attribute::SendLevel(0)]));
            doc.grouping.groups.push(group);
        })?;
        let levels = |room: &Room| {
            let send = |t: &Track| t.routing.sends[0].gain;
            [send(&doc(room).tracks[0]), send(&doc(room).tracks[1])]
        };
        if recording {
            room.press(2, arm::Press::Record);
            room.studio.record()?;
        } else {
            room.play()?;
        }
        room.step(4);
        let before = doc(&room).clone();
        let steps = room.studio.history.done();
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        let turn = |room: &mut Room, gain: f32| {
            let mut send = doc(room).tracks[0].routing.sends[0].clone();
            send.gain = gain;
            room.studio.answer(0, tracks::Ask::Send(0, send));
        };
        // Silence leaves nothing to tell how loud the other one was.
        turn(&mut room, 0.);
        turn(&mut room, 0.25);
        assert_eq!(levels(&room)[0], 0.25);
        assert_eq!(room.studio.history.done(), steps);
        room.studio.give_up_send();
        assert_eq!(*doc(&room), before);
        room.studio.rest_mix();
        assert_eq!(room.studio.history.done(), steps);
        turn(&mut room, 0.25);
        turn(&mut room, 0.1);
        assert!(
            (levels(&room)[1] - 2e-4).abs() < 1e-6,
            "{:?}",
            levels(&room)
        );
        room.step(4);
        room.studio.rest_mix();
        assert_eq!(room.studio.history.done(), steps + 1);
        // The very same stream plays on, with the new levels.
        let play = room.studio.playback.as_ref().unwrap();
        assert!(Arc::ptr_eq(&play.ctrl, &ctrl));
        assert_eq!(room.studio.tape.live.is_some(), recording);
        let heard = doc(&room).heard()?;
        assert!(play.mixer.fits(0, &heard.tracks[0]));
        // The track of the take can be turned too.
        let mut next = doc(&room).tracks[2].clone();
        next.gain = 0.4;
        room.studio.answer(2, tracks::Ask::Mix(Box::new(next)));
        let mut send = doc(&room).tracks[2].routing.sends[0].clone();
        send.gain = 0.3;
        let strips = room.studio.ears.gates();
        room.studio.answer(2, tracks::Ask::Send(0, send));
        // Its input is heard through the very same strips.
        room.studio.ears.stale();
        room.step(4);
        let now = room.studio.ears.gates();
        assert_eq!(now.is_some(), recording);
        assert!(strips.zip(now).is_none_or(|(a, b)| Arc::ptr_eq(&a, &b)));
        assert_eq!(doc(&room).tracks[2].gain, 0.4);
        assert_eq!(doc(&room).tracks[2].routing.sends[0].gain, 0.3);
        // Whatever a take cannot do would take the mute back.
        for mute in [true, false] {
            let mut next = doc(&room).tracks[2].clone();
            next.mute = mute;
            room.studio.answer(2, tracks::Ask::Mix(Box::new(next)));
            assert_eq!(doc(&room).tracks[2].mute, mute);
        }
        // Other wiring needs another stream, which a take cannot have.
        let mut send = doc(&room).tracks[0].routing.sends[0].clone();
        send.pre_fader = true;
        let kept = doc(&room).clone();
        room.studio.answer(0, tracks::Ask::Send(0, send));
        assert_eq!(*doc(&room) == kept, recording);
        if recording {
            room.studio.run(Action::Cancel)?;
            for _ in 0..2_000 {
                room.step(1);
                if room.studio.tape.live.is_none() {
                    break;
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
    Ok(())
}
#[test]
fn a_track_that_starts_silent_keeps_the_sends_it_is_held_at() -> Result<()> {
    for punched in [false, true] {
        let mut room = Room::new()?;
        change(&mut room, |doc| {
            doc.tracks.push(Track::auxiliary("Verb".into()));
            doc.tracks[1].routing.sends = vec![brotools_engine::Send {
                bus: "Verb".into(),
                gain: 1.,
                pre_fader: true,
                ..Default::default()
            }];
        })?;
        mode(&mut room, 1, AutomationMode::Off);
        let mut send = groups::resting(&doc(&room).tracks[1].routing.sends[0]);
        send.gain = 0.;
        room.studio.answer(1, tracks::Ask::Send(0, send));
        room.studio.rest_mix();
        let send = &doc(&room).tracks[1].routing.sends[0];
        assert_eq!((send.gain, send.still.unwrap().gain), (1., 0.));
        let solo = |room: &mut Room| {
            room.studio
                .answer(0, tracks::Ask::Solo(solo::Press::Toggle))
        };
        if punched {
            room.press(1, arm::Press::Record);
            room.studio.tape.mode = live::Mode::Quick;
            room.studio.press_record()?;
            // One block is played before the levels are set, and none between
            // that and the punch out.
            room.play_into_take();
            room.play()?;
            assert!(room.studio.replaced(1));
            room.studio.press_record()?;
        } else {
            solo(&mut room);
            room.play()?;
            room.step(6);
            assert!(room.studio.solo.hides(1, &doc(&room).tracks[1]));
            solo(&mut room);
        }
        assert_eq!(room.studio.tape.live.is_some(), punched);
        assert!(!room.studio.replaced(1));
        // Nothing gets to the reverb, not even as the track is heard again.
        for _ in 0..4 {
            room.step(1);
            assert_eq!(room.level(3), [[0.; 2]; 2], "{punched}");
        }
        assert!(room.level(1)[1][0] > 0.);
        if punched {
            room.studio.run(Action::Cancel)?;
            for _ in 0..2_000 {
                room.step(1);
                if room.studio.tape.live.is_none() {
                    break;
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
    Ok(())
}
#[test]
fn a_fader_that_moves_while_a_send_is_given_up_keeps_its_group() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        for (track, gain) in doc.tracks[..2].iter_mut().zip([1., 0.25]) {
            track.gain = gain;
            track.props.groups.insert(1);
            let send = |gain| brotools_engine::Send {
                bus: "Verb".into(),
                gain,
                ..Default::default()
            };
            track.routing.sends = vec![send(gain), send(gain)];
        }
        let mut group = brotools_engine::Group::new(1, "Band");
        let all = [Attribute::Volume, Attribute::SendLevel(0)];
        group.attributes = Some(BTreeSet::from(all));
        doc.grouping.groups.push(group);
    })?;
    let turn = |room: &mut Room, track: usize, gain: f32| {
        let mut send = doc(room).tracks[track].routing.sends[0].clone();
        send.gain = gain;
        room.studio.answer(track, tracks::Ask::Send(0, send));
    };
    // Both ways round: the follower is told apart from silence by its offset.
    turn(&mut room, 0, 0.);
    pull(&mut room, 0, 0.);
    let gains = |room: &Room| [0, 1].map(|i| doc(room).tracks[i].gain);
    assert_eq!(gains(&room), [0.; 2]);
    room.studio.give_up_send();
    let sends = [0, 1].map(|i| doc(&room).tracks[i].routing.sends[0].gain);
    assert_eq!((sends, gains(&room)), ([1., 0.25], [0.; 2]));
    pull(&mut room, 0, 1.);
    assert!((gains(&room)[1] - 0.25).abs() < 1e-6, "{:?}", gains(&room));
    // The send has no offset left from the move that was given up.
    turn(&mut room, 0, 0.5);
    let sent = |room: &Room, i: usize| doc(room).tracks[i].routing.sends[0].gain;
    assert!((sent(&room, 1) - 0.125).abs() < 1e-6);
    // One that ran into its end returns to where it would have been before
    // the move that was given up, not after it.
    turn(&mut room, 1, 2.);
    room.studio.rest_mix();
    let top = sent(&room, 0);
    assert!(top < 6., "{top}");
    turn(&mut room, 1, 1.5);
    assert_eq!(sent(&room, 0), top);
    room.studio.give_up_send();
    assert_eq!([0, 1].map(|i| sent(&room, i)), [top, 2.]);
    turn(&mut room, 1, 0.5);
    assert!((sent(&room, 0) - 2.).abs() < 1e-5, "{}", sent(&room, 0));
    Ok(())
}
#[test]
fn a_send_can_be_given_up_after_the_transport_was_used() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        for (track, gain) in doc.tracks[..2].iter_mut().zip([1., 0.25]) {
            track.gain = gain;
            track.props.groups.insert(1);
            track.routing.sends = vec![brotools_engine::Send {
                bus: "Verb".into(),
                gain,
                ..Default::default()
            }];
        }
        let mut group = brotools_engine::Group::new(1, "Band");
        let all = [Attribute::Volume, Attribute::SendLevel(0)];
        group.attributes = Some(BTreeSet::from(all));
        doc.grouping.groups.push(group);
    })?;
    let turn = |room: &mut Room, gain: f32| {
        let mut send = doc(room).tracks[0].routing.sends[0].clone();
        send.gain = gain;
        room.studio.answer(0, tracks::Ask::Send(0, send));
    };
    // The follower has an offset for either control, and the send comes first.
    turn(&mut room, 0.);
    room.studio.rest_mix();
    pull(&mut room, 0, 0.);
    release(&mut room);
    let offsets = doc(&room).tracks[1].props.over.clone();
    assert!(matches!(
        offsets[..],
        [(Knob::SendLevel(0), _), (Knob::Volume, _)]
    ));
    let (before, steps) = (doc(&room).clone(), room.studio.history.done());
    for uses in [
        &[][..],
        &[Action::Play, Action::Stop],
        &[Action::Play, Action::Seek(12_000), Action::Play],
    ] {
        turn(&mut room, 0.5);
        for action in uses {
            room.studio.run(action.clone())?;
            room.step(2);
            turn(&mut room, 0.6);
        }
        room.studio.give_up_send();
        assert_eq!(*doc(&room), before);
        release(&mut room);
        assert_eq!(room.studio.history.done(), steps);
        room.studio.run(Action::Stop)?;
    }
    // An edit makes a step of the move so far, and Escape still takes it back.
    turn(&mut room, 0.5);
    room.studio.commit_pending_mix();
    assert_eq!(room.studio.history.done(), steps + 1);
    room.studio.give_up_send();
    assert_eq!(*doc(&room), before);
    release(&mut room);
    assert_eq!(room.studio.history.done(), steps + 2);
    // One that was let go is an edit like any other.
    turn(&mut room, 0.5);
    release(&mut room);
    room.studio.give_up_send();
    assert_eq!(doc(&room).tracks[0].routing.sends[0].gain, 0.5);
    assert_eq!(room.studio.history.done(), steps + 3);
    // Undo during a drag takes it back, and Escape leaves what Undo did.
    turn(&mut room, 0.25);
    room.studio.run(Action::Undo(false))?;
    room.studio.run(Action::Undo(false))?;
    let undone = doc(&room).clone();
    assert_ne!(undone.tracks[0].routing.sends[0].gain, 0.5);
    room.studio.give_up_send();
    assert_eq!(*doc(&room), undone);
    release(&mut room);
    room.studio.run(Action::Undo(true))?;
    assert_eq!(doc(&room).tracks[0].routing.sends[0].gain, 0.5);
    // Another session has nothing of the drag.
    turn(&mut room, 0.25);
    let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
    let mut other = doc(&room).clone();
    other.tracks[0].routing.sends[0].gain = 0.75;
    room.studio.editing.replaces = true;
    room.studio.take_up(other.clone(), path, pool)?;
    room.studio.give_up_send();
    assert_eq!(doc(&room).tracks[0].routing.sends[0].gain, 0.75);
    Ok(())
}
#[test]
fn a_send_that_is_given_up_leaves_all_offsets_as_they_were() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        for (track, gain) in doc.tracks[..2].iter_mut().zip([1., 0.25]) {
            track.gain = gain;
            track.props.groups.insert(1);
            track.routing.sends = vec![brotools_engine::Send {
                bus: "Verb".into(),
                gain,
                ..Default::default()
            }];
        }
        let mut group = brotools_engine::Group::new(1, "Band");
        let all = [Attribute::Volume, Attribute::SendLevel(0)];
        group.attributes = Some(BTreeSet::from(all));
        doc.grouping.groups.push(group);
    })?;
    let turn = |room: &mut Room, gain: f32| {
        let mut send = doc(room).tracks[0].routing.sends[0].clone();
        send.gain = gain;
        room.studio.answer(0, tracks::Ask::Send(0, send));
    };
    pull(&mut room, 0, 0.);
    release(&mut room);
    // The follower gets an offset of its send only from what is given up.
    let before = doc(&room).clone();
    assert_eq!(before.tracks[1].props.over.len(), 1);
    turn(&mut room, 0.);
    assert_eq!(doc(&room).tracks[1].props.over.len(), 2);
    room.studio.give_up_send();
    assert_eq!(*doc(&room), before);
    // Now it has both, that of the send last.
    turn(&mut room, 0.);
    release(&mut room);
    let before = doc(&room).clone();
    turn(&mut room, 0.5);
    room.studio.give_up_send();
    assert_eq!(*doc(&room), before);
    Ok(())
}
#[test]
fn a_take_writes_nothing_even_as_it_ends() -> Result<()> {
    for cancel in [false, true] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.2, false), (40_000, 1., false)]);
        // A playback before it is not to be mixed up with it.
        room.play()?;
        room.step(4);
        room.studio.run(Action::Stop)?;
        room.step(4);
        mode(&mut room, 0, WRITE);
        let before = doc(&room).tracks[0].clone();
        let clips = doc(&room).tracks[2].clips.len();
        room.press(2, arm::Press::Record);
        room.studio.record()?;
        room.step(40);
        assert!(room.studio.tape.live.is_some());
        assert!(room.studio.playback.is_some() && room.studio.ridden().is_none());
        let stop = if cancel { Action::Cancel } else { Action::Stop };
        room.studio.run(stop)?;
        for _ in 0..2_000 {
            room.step(1);
            if room.studio.tape.live.is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        assert!(room.studio.tape.live.is_none());
        room.step(2);
        let now = &doc(&room).tracks[0];
        assert_eq!(now.gain_points, before.gain_points);
        assert_eq!(now.props.automation.mode, WRITE);
        assert_eq!(
            doc(&room).tracks[2].clips.len(),
            clips + usize::from(!cancel)
        );
    }
    Ok(())
}
#[test]
fn another_session_is_not_written_by_the_last_one() -> Result<()> {
    let mut room = Room::new()?;
    let mut other = doc(&room).clone();
    other.tracks[0].gain_points = points(&[(0, 0.2, false), (40_000, 1., false)]);
    other.tracks[0].props.automation.mode = WRITE;
    let path = room.studio.path.with_file_name("Other.brotools");
    other.save_new(&path)?;
    let other = Session::load(&path)?;
    room.play()?;
    room.step(20);
    room.stall(4);
    room.studio.run(Action::Open(path))?;
    room.step(4);
    assert_eq!(
        doc(&room).tracks[0].gain_points,
        other.tracks[0].gain_points
    );
    assert_eq!(doc(&room).tracks[0].props.automation.mode, WRITE);
    assert!(!room.studio.dirty());
    Ok(())
}
#[test]
fn undoing_an_edit_leaves_all_of_the_ride_before_it() -> Result<()> {
    // Playback stops for one of the edits, and goes on through the other.
    for rolls in [false, true] {
        let mut room = Room::new()?;
        mode(&mut room, 0, LATCH);
        let steps = room.studio.history.done();
        room.play()?;
        room.step(4);
        pull(&mut room, 0, 0.5);
        release(&mut room);
        room.step(4);
        // The window has not seen the end of it yet.
        room.stall(12);
        let to = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        let before = doc(&room).clone();
        room.studio.editing.carry = rolls;
        change(&mut room, |doc| doc.tracks[1].clips[0].start += 100)?;
        room.studio.history.record(before);
        assert_eq!(room.studio.history.done(), steps + 2);
        near(doc(&room).tracks[0].level_at(to - 256), 0.5);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&room).tracks[1].clips[0].start, 0);
        near(doc(&room).tracks[0].level_at(to - 256), 0.5);
        room.studio.run(Action::Undo(false))?;
        if !rolls {
            assert!(doc(&room).tracks[0].gain_points.is_empty());
        }
    }
    Ok(())
}
#[test]
fn a_save_in_the_middle_makes_no_step() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    let steps = room.studio.history.done();
    room.play()?;
    for gain in [0.5, 0.25] {
        room.step(4);
        pull(&mut room, 0, gain);
        room.step(4);
        release(&mut room);
        room.studio.run(Action::Save(false))?;
        assert!(Session::load(&room.studio.path)?.tracks[0].is_ridden());
    }
    room.studio.run(Action::Pause)?;
    assert!(room.studio.paused);
    assert_eq!(room.studio.history.done(), steps + 1);
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].gain_points.is_empty());
    Ok(())
}
#[test]
fn a_refused_mode_leaves_the_ride_alone() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.step(4);
    // Its recording is gone, so the session cannot be prepared again.
    let doc_ = room.studio.doc.as_mut().unwrap();
    doc_.tracks[1].gain_points = points(&[(0, 0.5, false)]);
    let path = room.studio.path.clone();
    room.studio.path = path.with_file_name("none").join("Room.brotools");
    assert!(room.studio.set_automation(0, AutomationMode::Off).is_err());
    room.studio.path = path;
    room.step(8);
    near(heard(&mut room, 0), 0.5);
    near(shown(&room, 0), 0.5);
    assert_eq!(doc(&room).tracks[0].props.automation.mode, LATCH);
    Ok(())
}
#[test]
fn an_edit_hides_no_turn_of_a_loop() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, WRITE);
    let range = 8_000..12_000;
    room.studio.cycle.recall(Some(range.clone()));
    room.studio.cursor = range.start;
    room.play()?;
    room.step(4);
    // The edit takes a whole turn to prepare, and the old stream plays on.
    let mut next = doc(&room).clone();
    next.tracks[1].clips[0].start += 100;
    let seen = room.studio.riding.place;
    let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
    room.studio.editing.carry = true;
    room.studio.refresh(next, path, pool)?;
    let old = &room.studio.retiring.as_ref().unwrap().0.ctrl;
    let now = room.studio.playback.as_ref().unwrap().ctrl.moment();
    // It has not taken over yet, so this is still that of the old one.
    assert_eq!(now, old.moment());
    assert!(seen.is_some());
    room.stall(1);
    let now = room
        .studio
        .playback
        .as_ref()
        .unwrap()
        .ctrl
        .moment()
        .unwrap();
    assert_eq!((now.began, now.turns), (range.start, 0));
    room.stall(17);
    // Another edit right after the turn.
    room.studio.editing.carry = true;
    let mut next = doc(&room).clone();
    next.tracks[1].clips[0].start += 100;
    let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
    room.studio.refresh(next, path, pool)?;
    room.stall(1);
    let now = room
        .studio
        .playback
        .as_ref()
        .unwrap()
        .ctrl
        .moment()
        .unwrap();
    assert_eq!((now.began, now.turns), (range.start, 1));
    room.step(1);
    assert_eq!(doc(&room).tracks[0].props.automation.mode, TOUCH);
    Ok(())
}
#[test]
fn a_write_pass_sounds_as_it_is_written_from_the_first_frame() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[1].mute = true;
    let ramp = points(&[(0, 0., false), (48_000, 1., false)]);
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points = ramp;
    let play = |room: &mut Room| -> Result<Vec<f32>> {
        room.studio.cursor = 24_000;
        room.play()?;
        // The window looks away all the time.
        Ok((0..20).flat_map(|_| room.stall(1)).collect())
    };
    mode(&mut room, 0, WRITE);
    let first = play(&mut room)?;
    room.studio.run(Action::Stop)?;
    // What was playing fades out first.
    room.stall(4);
    assert!(!doc(&room).tracks[0].gain_points.is_empty());
    let again = play(&mut room)?;
    assert!(first.iter().any(|x| x.abs() > 0.01));
    for (n, (a, b)) in first.iter().zip(&again).enumerate() {
        assert!((a - b).abs() < 1e-4, "{n}: {a} {b}");
    }
    Ok(())
}
#[test]
fn a_pass_that_never_begins_writes_nothing() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, WRITE);
    let before = doc(&room).clone();
    room.play()?;
    assert!(!room.studio.riding.holds.is_empty() && !room.studio.riding.waits());
    room.studio.run(Action::Stop)?;
    room.step(1);
    assert_eq!(doc(&room), &before);
    Ok(())
}
#[test]
fn a_turn_behind_a_dialog_ends_no_later_ride() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    let range = 8_000..40_000;
    room.studio.cycle.recall(Some(range.clone()));
    room.studio.cursor = range.start;
    room.play()?;
    room.step(4);
    room.studio.open_routes(routes::Page::Bus);
    // Once round, and a little further.
    room.step(130);
    room.studio.routes = None;
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.step(4);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    let first = track.gain_points.iter().find(|p| p.gain == 0.5).unwrap();
    assert!((range.start..12_000).contains(&first.frame));
    near(track.level_at(range.end - 1), 1.);
    Ok(())
}
#[test]
fn suspended_lane_ignores_its_points_and_leaves_other_writes_running() -> Result<()> {
    let mut room = Room::new()?;
    let ramp = points(&[(0, 0.25, false), (48_000, 0.5, false)]);
    change(&mut room, |doc| doc.tracks[0].gain_points = ramp.clone())?;
    let command = tracks::Ask::Suspend(What::Volume, egui::Modifiers::COMMAND);
    room.studio.answer(0, command);
    mode(&mut room, 0, WRITE);
    room.play()?;
    room.step(6);
    assert!(room.studio.riding.open(0, What::Volume).is_none());
    assert!(room.studio.riding.open(0, What::Mute).is_some());
    near(heard(&mut room, 0), 1.);
    pull(&mut room, 0, 0.75);
    release(&mut room);
    near(heard(&mut room, 0), 0.75);
    assert_eq!(doc(&room).tracks[0].gain_points, ramp);
    room.studio.answer(
        0,
        tracks::Ask::Suspend(What::Volume, egui::Modifiers::COMMAND),
    );
    room.step(8);
    assert!(room.studio.riding.open(0, What::Volume).is_some());
    room.studio.answer(
        0,
        tracks::Ask::Suspend(What::Volume, egui::Modifiers::COMMAND),
    );
    room.step(4);
    assert!(room.studio.riding.open(0, What::Volume).is_none());
    assert!(room.studio.riding.open(0, What::Mute).is_some());
    let kept = doc(&room).tracks[0].gain_points.clone();
    room.step(8);
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room).tracks[0].gain_points, kept);
    Ok(())
}
#[test]
fn a_track_that_goes_off_in_a_write_pass_keeps_its_curve() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
        points(&[(0, 0.2, false), (40_000, 1., false)]);
    mode(&mut room, 0, WRITE);
    mode(&mut room, 1, WRITE);
    room.play()?;
    room.step(10);
    room.stall(4);
    mode(&mut room, 0, AutomationMode::Off);
    let kept = doc(&room).tracks[0].gain_points.clone();
    assert!(!kept.is_empty());
    room.step(40);
    assert_eq!(doc(&room).tracks[0].gain_points, kept);
    // The other one is still written.
    assert!(
        room.studio.riding.open(1, What::Volume).is_some()
            && room.studio.riding.open(0, What::Volume).is_none()
    );
    mode(&mut room, 0, AutomationMode::Read);
    room.step(4);
    assert_eq!(doc(&room).tracks[0].gain_points, kept);
    Ok(())
}
#[test]
fn an_edit_of_a_curve_loses_nothing_of_the_ride() -> Result<()> {
    for (rolls, touch) in [(true, false), (true, true), (false, false)] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 1., false), (47_000, 1., false)]);
        mode(&mut room, 0, if touch { TOUCH } else { LATCH });
        room.play()?;
        room.step(4);
        pull(&mut room, 0, 0.5);
        room.step(4);
        let before = doc(&room).clone();
        let from = room.studio.riding.place.unwrap().0;
        // The edit moves the curve while the fader goes on.
        let mut next = before.clone();
        let moved = next.tracks[0].gain_points.iter();
        let moved = moved
            .map(|p| (p.frame + 100, p.gain, p.step))
            .collect::<Vec<_>>();
        next.tracks[0].gain_points = points(&moved);
        room.stall(11);
        room.studio.advance();
        room.stall(1);
        let to = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        room.studio.cursor = to;
        pull(&mut room, 0, 0.25);
        room.stall(12);
        let end = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        room.studio.editing.carry = rolls;
        let (path, pool) = (room.studio.path.clone(), room.studio.pool.clone());
        room.studio.refresh(next.clone(), path, pool)?;
        room.studio.history.record(before.clone());
        // Ahead of what it had not seen, the edit stays as it is.
        let alike = |room: &Room, other: &Session| {
            for at in (0..from).step_by(20) {
                near(
                    doc(room).tracks[0].level_at(at),
                    other.tracks[0].level_at(at),
                );
            }
        };
        alike(&room, &next);
        let right = |room: &Room| {
            let track = &doc(room).tracks[0];
            for at in [from + 200, to - 300] {
                near(track.level_at(at), 0.5);
            }
            for at in [to + 300, end - 300] {
                near(track.level_at(at), 0.25);
            }
        };
        right(&room);
        if rolls {
            room.step(4);
            right(&room);
            near(doc(&room).tracks[0].level_at(end + 300), 0.25);
            release(&mut room);
            room.step(4);
            right(&room);
            alike(&room, &next);
            // What was moved after the edit is a step of its own.
            room.studio.run(Action::Undo(false))?;
            alike(&room, &next);
        }
        room.studio.run(Action::Undo(false))?;
        right(&room);
        alike(&room, &before);
    }
    Ok(())
}
#[test]
fn a_session_that_is_opened_again_is_that_of_the_file() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, WRITE);
    room.studio.run(Action::Save(false))?;
    let path = room.studio.path.clone();
    let saved = Session::load(&path)?;
    let alike = |room: &Room| {
        let (a, b) = (&doc(room).tracks[0], &saved.tracks[0]);
        assert_eq!(a.volume(), b.volume());
        assert_eq!(a.props.automation, b.props.automation);
    };
    room.play()?;
    // The window has seen nothing of this.
    room.stall(20);
    assert!(room.studio.run(Action::Open(path.clone())).is_err());
    assert!(room.studio.dirty());
    room.studio.revert()?;
    alike(&room);
    assert!(room.studio.playback.is_none() && !room.studio.dirty());
    // And nothing of what comes while the file is read.
    room.play()?;
    room.stall(20);
    room.studio.editing.replaces = true;
    let pool = room.studio.pool.clone();
    room.studio.take_up(saved.clone(), path, pool)?;
    room.step(4);
    alike(&room);
    Ok(())
}
#[test]
fn write_mode_chosen_in_a_pause_sounds_as_it_is_written() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[1].mute = true;
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
        points(&[(0, 0., false), (48_000, 1., false)]);
    room.play()?;
    room.step(60);
    room.studio.run(Action::Pause)?;
    assert!(room.studio.paused);
    room.step(4);
    let from = room.studio.cursor;
    mode(&mut room, 0, WRITE);
    let play = |room: &mut Room| -> Result<Vec<f32>> {
        room.play()?;
        Ok((0..20).flat_map(|_| room.stall(1)).collect())
    };
    let first = play(&mut room)?;
    room.studio.run(Action::Stop)?;
    room.stall(4);
    let track = &doc(&room).tracks[0];
    near(track.level_at(from + 3_000), track.level_at(from));
    room.studio.cursor = from;
    let again = play(&mut room)?;
    assert!(first.iter().any(|x| x.abs() > 0.01));
    for (n, (a, b)) in first.iter().zip(&again).enumerate() {
        assert!((a - b).abs() < 1e-4, "{n}: {a} {b}");
    }
    Ok(())
}
#[test]
fn a_pause_that_the_stream_never_saw_ends_no_later_ride() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    let range = 8_000..40_000;
    room.studio.cycle.recall(Some(range.clone()));
    room.studio.cursor = range.start;
    room.play()?;
    // Once round, and a little further.
    room.step(134);
    room.studio.run(Action::Pause)?;
    assert!(room.studio.paused);
    room.play()?;
    pull(&mut room, 0, 0.5);
    room.step(1);
    release(&mut room);
    room.step(4);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    let first = track.gain_points.iter().find(|p| p.gain == 0.5).unwrap();
    assert!((range.start..12_000).contains(&first.frame));
    near(track.level_at(range.end - 1), 1.);
    Ok(())
}
#[test]
fn a_render_ends_the_ride_however_short_it_is() -> Result<()> {
    for cancel in [false, true] {
        let mut room = Room::new()?;
        mode(&mut room, 0, LATCH);
        room.play()?;
        room.step(4);
        pull(&mut room, 0, 0.5);
        release(&mut room);
        room.step(4);
        let verb = brotools_engine::plugins::spec("verb").ok_or("no plug-in")?;
        room.studio.open_audiosuite(verb);
        room.studio.selection = Some((0, 0));
        room.stall(4);
        let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        room.studio.render_first(cancel)?;
        assert!(room.studio.riding.holds.is_empty());
        let kept = doc(&room).tracks[0].volume();
        near(doc(&room).tracks[0].level_at(from - 300), 0.5);
        // The session plays on without the window until it is done.
        let since = Instant::now();
        while room.studio.suites.busy() {
            assert!(since.elapsed() < Duration::from_secs(60));
            thread::sleep(Duration::from_millis(5));
            room.stall(4);
            room.studio.poll_audiosuite(&egui::Context::default());
        }
        room.step(8);
        assert_eq!(doc(&room).tracks[0].volume(), kept);
        assert!(!doc(&room).tracks[0].clips[0].muted);
    }
    Ok(())
}
#[test]
fn a_freeze_ends_the_ride_as_it_starts() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.stall(8);
    let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.studio.press_render(1, freeze::Press::Toggle);
    assert!(room.studio.rendering(), "{}", room.studio.status);
    assert!(room.studio.riding.holds.is_empty());
    near(doc(&room).tracks[0].level_at(from - 300), 0.5);
    Ok(())
}
/// How playback has come to the point before its first block.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    Fresh,
    Paused,
    /// The stream has not even noticed the pause.
    Blink,
}
const STARTS: [Start; 3] = [Start::Fresh, Start::Paused, Start::Blink];
fn begin(room: &mut Room, start: Start) -> Result<u64> {
    room.play()?;
    if start != Start::Fresh {
        room.step(20);
        room.studio.run(Action::Pause)?;
        if start == Start::Paused {
            room.step(4);
        }
        room.play()?;
    }
    Ok(room.studio.playback.as_ref().unwrap().ctrl.cursor())
}
#[test]
fn a_fader_moved_before_anything_plays_writes_nothing() -> Result<()> {
    let ramp = points(&[(0, 0.2, false), (40_000, 1., false)]);
    for (start, latch) in STARTS.into_iter().flat_map(|s| [(s, false), (s, true)]) {
        for goes_on in [false, true] {
            let mut room = Room::new()?;
            room.studio.doc.as_mut().unwrap().tracks[0].gain_points = ramp.clone();
            mode(&mut room, 0, if latch { LATCH } else { TOUCH });
            let before = doc(&room).clone();
            begin(&mut room, start)?;
            pull(&mut room, 0, 0.5);
            release(&mut room);
            if goes_on {
                room.step(20);
            }
            room.studio.run(Action::Stop)?;
            room.step(1);
            assert_eq!(doc(&room), &before, "{start:?} {latch} {goes_on}");
        }
    }
    Ok(())
}
#[test]
fn a_desk_that_lets_go_before_anything_plays_writes_nothing() -> Result<()> {
    let ramp = points(&[(0, 0.2, false), (40_000, 1., false)]);
    for (start, latch) in STARTS.into_iter().flat_map(|s| [(s, false), (s, true)]) {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points = ramp.clone();
        mode(&mut room, 0, if latch { LATCH } else { TOUCH });
        let before = doc(&room).clone();
        begin(&mut room, start)?;
        let own = Hand::Desk(0, 0);
        room.studio.riding.hand = own;
        room.studio.touch(0, What::Volume);
        pull(&mut room, 0, 0.5);
        room.studio.riding.hand = Hand::Window;
        // Another control is still held, so the mixer settles much later.
        room.studio.let_go(|hand, _| hand == own);
        room.step(20);
        room.studio.settle_mix();
        room.studio.run(Action::Stop)?;
        room.step(1);
        assert_eq!(doc(&room), &before, "{start:?} {latch}");
    }
    Ok(())
}
#[test]
fn a_fader_held_from_before_the_first_block_is_written_as_held() -> Result<()> {
    let ramp = points(&[(0, 0.2, false), (47_000, 1., false)]);
    for start in STARTS {
        for ridden in [false, true] {
            let mut room = Room::new()?;
            if ridden {
                room.studio.doc.as_mut().unwrap().tracks[0].gain_points = ramp.clone();
            }
            mode(&mut room, 0, TOUCH);
            let before = doc(&room).tracks[0].clone();
            let from = begin(&mut room, start)?;
            pull(&mut room, 0, 0.5);
            // The window sees none of this before the hand is gone.
            room.stall(8);
            let to = room.studio.playback.as_ref().unwrap().ctrl.cursor();
            assert_eq!(to, from + 8 * 256);
            release(&mut room);
            room.studio.run(Action::Stop)?;
            room.step(1);
            let track = &doc(&room).tracks[0];
            for at in [from + 1, from + 1_000, to - 1] {
                near(track.level_at(at), 0.5);
            }
            // It returns from there, and nothing else has changed.
            assert!((track.level_at(to + 6_000) - 0.5).abs() > 0.01);
            for at in [from.saturating_sub(600), 47_500] {
                if at != from {
                    near(track.level_at(at), before.level_at(at));
                }
            }
        }
    }
    Ok(())
}
#[test]
fn a_pre_roll_is_written_from_where_it_starts() -> Result<()> {
    // The hand is there before the first block, or comes before the window has
    // seen it.
    for late in [false, true] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 1., false), (47_000, 1., false)]);
        mode(&mut room, 0, TOUCH);
        room.studio.rolls.on = [true, false];
        room.studio.rolls.amounts = [4_000; 2];
        room.studio.cursor = 20_000;
        room.play()?;
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        assert_eq!(ctrl.cursor(), 16_000);
        if late {
            room.stall(1);
        }
        let from = ctrl.cursor();
        pull(&mut room, 0, 0.5);
        room.stall(8);
        let to = ctrl.cursor();
        release(&mut room);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        near(track.level_at(from - 100), 1.);
        for at in [from + 1, from + 1_000, to - 1] {
            near(track.level_at(at), 0.5);
        }
        near(track.level_at(to + 12_100), 1.);
    }
    Ok(())
}
#[test]
fn a_group_moved_before_anything_plays_is_one_step() -> Result<()> {
    // Let go, or cut short by a command.
    let ways = [(TOUCH, false), (TOUCH, true), (WRITE, false), (WRITE, true)];
    for (how, cut) in ways {
        let mut room = Room::new()?;
        let session = room.studio.doc.as_mut().unwrap();
        session.grouping.groups.push(Group::new(1, "Both"));
        // Each keeps its own mode.
        session.grouping.globals.remove(&Attribute::AutomationMode);
        for track in &mut session.tracks[..2] {
            track.props.groups.insert(1);
        }
        mode(&mut room, 0, how);
        assert_eq!(
            doc(&room).tracks[1].props.automation.mode,
            AutomationMode::Read
        );
        let steps = room.studio.history.done();
        room.play()?;
        pull(&mut room, 0, 0.5);
        if !cut {
            release(&mut room);
            // The next frame of the window.
            room.studio.rest_mix();
        }
        room.studio.run(Action::Stop)?;
        let levels = |room: &Room| [0, 1].map(|i| doc(room).tracks[i].gain);
        assert_eq!(levels(&room), [0.5; 2], "{how:?} {cut}");
        assert_eq!(room.studio.history.done(), steps + 1);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(levels(&room), [1.; 2]);
    }
    Ok(())
}
#[test]
fn a_fader_let_go_before_anything_plays_is_heard_as_it_was() -> Result<()> {
    let mut levels = vec![];
    for pulled in [false, true] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.2, false), (40_000, 1., false)]);
        mode(&mut room, 0, TOUCH);
        room.play()?;
        if pulled {
            pull(&mut room, 0, 0.9);
            release(&mut room);
        }
        room.step(4);
        levels.push(heard(&mut room, 0));
    }
    near(levels[1], levels[0]);
    Ok(())
}
#[test]
fn a_desk_that_feels_no_hand_keeps_the_fader_for_a_while() -> Result<()> {
    for ridden in [false, true] {
        let mut room = Room::new()?;
        if ridden {
            room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
                points(&[(0, 0.2, false), (47_000, 1., false)]);
        }
        mode(&mut room, 0, TOUCH);
        let before = doc(&room).tracks[0].clone();
        room.play()?;
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        let from = ctrl.cursor();
        // It goes back to where it stood before both.
        nudge(&mut room, 0, 0.7);
        nudge(&mut room, 0, 0.5);
        room.step(20);
        let to = ctrl.cursor();
        room.studio.run(Action::Stop)?;
        room.step(1);
        let track = &doc(&room).tracks[0];
        for at in [from + 1, from + 1_000, to - 1] {
            near(track.level_at(at), 0.5);
        }
        near(track.level_at(47_500), before.level_at(47_500));
    }
    Ok(())
}
#[test]
fn a_hand_that_leaves_early_does_not_end_write() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
        points(&[(0, 0.2, false), (40_000, 1., false)]);
    mode(&mut room, 0, WRITE);
    room.play()?;
    pull(&mut room, 0, 0.5);
    release(&mut room);
    room.step(20);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.is_ridden());
    for at in [0, 1_000, 5_000] {
        near(track.level_at(at), 0.5);
    }
    Ok(())
}
#[test]
fn a_plain_fader_let_go_before_anything_plays_stays_there() -> Result<()> {
    for start in STARTS {
        let mut room = Room::new()?;
        mode(&mut room, 0, TOUCH);
        let steps = room.studio.history.done();
        begin(&mut room, start)?;
        pull(&mut room, 0, 0.5);
        near(shown(&room, 0), 0.5);
        release(&mut room);
        room.studio.rest_mix();
        room.step(4);
        let track = &doc(&room).tracks[0];
        assert!(track.gain == 0.5 && track.gain_points.is_empty());
        near(heard(&mut room, 0), 0.5);
        assert_eq!(room.studio.history.done(), steps + 1);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&room).tracks[0].gain, 1.);
    }
    Ok(())
}
/// A desk that cannot tell when it is let go moves this fader, and the mixer
/// comes to rest.
fn nudge(room: &mut Room, i: usize, gain: f32) {
    room.studio.riding.hand = Hand::Desk(0, 0);
    pull(room, i, gain);
    room.studio.riding.hand = Hand::Window;
    // Longer than a test can take.
    let until = Instant::now() + std::time::Duration::from_secs(600);
    for hold in &mut room.studio.riding.holds {
        hold.hands.values_mut().for_each(|u| *u = Some(until));
    }
    room.studio.rest_mix();
}
#[test]
fn an_early_move_that_became_an_edit_stays_one() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    let steps = room.studio.history.done();
    room.play()?;
    nudge(&mut room, 0, 0.5);
    // As every command does.
    room.studio.commit_pending_mix();
    assert_eq!(room.studio.history.done(), steps + 1);
    room.step(20);
    room.studio.run(Action::Stop)?;
    room.step(1);
    for at in [0, 1_000, 47_500] {
        near(doc(&room).tracks[0].level_at(at), 0.5);
    }
    Ok(())
}
#[test]
fn a_command_finds_what_the_window_has_not_seen_yet() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
    let from = ctrl.cursor();
    nudge(&mut room, 0, 0.5);
    room.stall(8);
    let to = ctrl.cursor();
    // As a save does.
    room.studio.commit_pending_mix();
    let saved = doc(&room).tracks[0].clone();
    for at in [from + 1, to - 1] {
        near(saved.level_at(at), 0.5);
    }
    near(saved.level_at(47_500), 1.);
    room.step(4);
    room.studio.run(Action::Stop)?;
    near(doc(&room).tracks[0].level_at(47_500), 1.);
    Ok(())
}
#[test]
fn an_undo_is_not_overtaken_by_the_first_block() -> Result<()> {
    for how in [TOUCH, WRITE] {
        let mut room = Room::new()?;
        mode(&mut room, 1, TOUCH);
        mode(&mut room, 0, how);
        let (before, steps) = (doc(&room).clone(), room.studio.history.done());
        room.play()?;
        nudge(&mut room, 0, 0.5);
        // What the command does, with a slow machine in between.
        room.studio.commit_pending_mix();
        room.studio.break_rides();
        room.stall(8);
        room.studio.travel(steps)?;
        room.step(4);
        assert_eq!(doc(&room), &before, "{how:?}");
        assert_eq!(room.studio.history.done(), steps);
        room.studio.run(Action::Undo(true))?;
        assert_eq!(doc(&room).tracks[0].gain, 0.5, "{how:?}");
    }
    Ok(())
}
#[test]
fn an_undo_with_nothing_to_undo_frees_the_faders() -> Result<()> {
    // Before anything was played, and in the middle of a pass.
    for (how, blocks) in [(TOUCH, 0), (LATCH, 8), (WRITE, 8)] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.2, false), (47_000, 0.2, false)]);
        mode(&mut room, 0, how);
        room.play()?;
        nudge(&mut room, 0, 0.9);
        room.step(blocks);
        room.studio.run(Action::Undo(true))?;
        // A written fader takes a quarter of a second to go back.
        room.step(60);
        near(heard(&mut room, 0), 0.2);
    }
    Ok(())
}
#[test]
fn a_jump_before_the_first_block_writes_nothing_on_the_way() -> Result<()> {
    for (how, blocks) in [(WRITE, 0), (WRITE, 4), (TOUCH, 0)] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.2, false), (47_000, 1., false)]);
        mode(&mut room, 0, how);
        let before = doc(&room).tracks[0].clone();
        room.play()?;
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        room.step(blocks);
        let left = ctrl.cursor();
        room.studio.run(Action::Seek(24_000))?;
        if how == TOUCH {
            // While the jump is still on its way.
            nudge(&mut room, 0, 0.5);
        }
        room.step(8);
        assert_eq!(ctrl.cursor(), 24_000 + 8 * 256);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        // A pass that ends returns within a quarter of a second.
        for at in [left + 12_100, 18_000, 23_900] {
            near(track.level_at(at), before.level_at(at));
        }
        let there = match (how, blocks) {
            (TOUCH, _) => 0.5,
            (_, 0) => before.level_at(24_000),
            // It has been written once, and goes on in touch mode.
            _ => before.level_at(25_000),
        };
        near(track.level_at(25_000), there);
    }
    Ok(())
}
#[test]
fn an_undo_before_anything_plays_takes_back_the_early_move() -> Result<()> {
    for how in [TOUCH, LATCH, WRITE] {
        let mut room = Room::new()?;
        mode(&mut room, 1, TOUCH);
        mode(&mut room, 0, how);
        let (before, steps) = (doc(&room).clone(), room.studio.history.done());
        room.play()?;
        nudge(&mut room, 0, 0.5);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&room), &before, "{how:?}");
        assert_eq!(room.studio.history.done(), steps);
        room.studio.run(Action::Undo(true))?;
        assert_eq!(doc(&room).tracks[0].gain, 0.5);
        assert!(!doc(&room).tracks[0].is_ridden());
        assert_eq!(room.studio.history.done(), steps + 1);
    }
    Ok(())
}
#[test]
fn a_dialog_before_anything_plays_keeps_the_early_move() -> Result<()> {
    let mut room = Room::new()?;
    let session = room.studio.doc.as_mut().unwrap();
    session.grouping.groups.push(Group::new(1, "Both"));
    session.grouping.globals.remove(&Attribute::AutomationMode);
    for track in &mut session.tracks[..2] {
        track.props.groups.insert(1);
    }
    mode(&mut room, 0, TOUCH);
    let (before, steps) = (doc(&room).clone(), room.studio.history.done());
    room.play()?;
    nudge(&mut room, 0, 0.5);
    let found = doc(&room).clone();
    assert_eq!([0, 1].map(|i| found.tracks[i].gain), [0.5; 2]);
    room.studio.open_routes(routes::Page::Bus);
    room.step(10);
    // It has the session as it was when it came up.
    assert_eq!(doc(&room), &found);
    near(heard(&mut room, 0), 0.5);
    room.studio.routes = None;
    room.step(10);
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room), &found);
    assert_eq!(room.studio.history.done(), steps + 1);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &before);
    Ok(())
}
#[test]
fn a_jump_in_a_new_stream_does_not_begin_in_the_old_one() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
        points(&[(0, 0.2, false), (47_000, 1., false)]);
    mode(&mut room, 0, TOUCH);
    let before = doc(&room).tracks[0].clone();
    room.play()?;
    room.step(8);
    // Playback goes on in another stream, which has not begun yet.
    room.studio.editing.carry = true;
    change(&mut room, |doc| doc.tracks[1].clips[0].start += 100)?;
    assert!(room.studio.playback.is_some());
    room.studio.run(Action::Seek(24_000))?;
    nudge(&mut room, 0, 0.5);
    room.step(8);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    for at in [1_000, 3_000, 12_000, 23_900] {
        near(track.level_at(at), before.level_at(at));
    }
    near(track.level_at(25_000), 0.5);
    Ok(())
}
#[test]
fn a_jump_out_of_the_loop_writes_only_what_is_played() -> Result<()> {
    for how in [TOUCH, WRITE] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.2, false), (47_000, 1., false)]);
        mode(&mut room, 0, how);
        let before = doc(&room).tracks[0].clone();
        room.studio.cycle.recall(Some(8_000..24_000));
        room.studio.cursor = 12_000;
        room.play()?;
        room.studio.run(Action::Seek(0))?;
        nudge(&mut room, 0, 0.9);
        room.step(8);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        for at in [0, 4_000, 7_900] {
            near(track.level_at(at), before.level_at(at));
        }
        near(track.level_at(9_000), 0.9);
    }
    Ok(())
}
#[test]
fn a_write_pass_is_heard_as_written_from_a_jump_on() -> Result<()> {
    // A jump, and a mode that is chosen in the middle of a pass.
    for jump in [true, false] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0., false), (47_000, 1., false)]);
        if jump {
            mode(&mut room, 0, WRITE);
        }
        room.play()?;
        if jump {
            room.studio.run(Action::Seek(24_000))?;
        } else {
            room.step(8);
            room.studio.set_automation(0, WRITE)?;
        }
        let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        // The window sees none of this. Strips need a moment to settle.
        room.stall(4);
        room.studio.meters.clear();
        room.stall(20);
        room.step(1);
        let [before, after] = room.level(0);
        let level = after[0] / before[0];
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        for at in [from + 1_100, from + 5_000] {
            near(track.level_at(at), level);
        }
    }
    Ok(())
}
#[test]
fn a_track_that_comes_in_write_mode_is_not_written_before_it_is_seen() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
        points(&[(0, 0.2, false), (47_000, 1., false)]);
    let before = doc(&room).tracks[0].clone();
    room.play()?;
    room.step(8);
    // An edit brings the mode along, and playback goes on through it.
    room.studio.editing.carry = true;
    change(&mut room, |doc| {
        doc.tracks[0].props.automation.mode = WRITE;
        doc.tracks[1].clips[0].start += 100;
    })?;
    // What plays now follows the curve, as nobody has made it ready.
    room.stall(20);
    let seen = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.step(20);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    for at in [1_000, seen - 2_000, seen - 300] {
        near(track.level_at(at), before.level_at(at));
    }
    near(track.level_at(seen + 4_000), before.level_at(seen));
    Ok(())
}
/// Takes in what the meters saw, and leaves all else as it is.
fn listen(room: &mut Room) {
    let studio = &mut room.studio;
    let mixer = studio.playback.as_ref().map(|p| &p.mixer);
    studio.meters.listen(mixer, 3, &BTreeSet::new());
}
/// Changes the curve of a track until there is room for no more.
fn crowd(room: &mut Room, i: usize) -> Result<()> {
    for how in [WRITE, AutomationMode::Read].into_iter().cycle() {
        if !room.studio.ears.room_for(1) {
            break;
        }
        room.studio.set_automation(i, how)?;
    }
    assert!(!room.studio.riding.late);
    Ok(())
}
/// Plays a ramp on the first two tracks.
fn ramps() -> Result<(Room, Track)> {
    let (mut room, before) = ramped()?;
    room.play()?;
    room.step(8);
    Ok((room, before))
}
fn ramped() -> Result<(Room, Track)> {
    let mut room = Room::new()?;
    for track in &mut room.studio.doc.as_mut().unwrap().tracks[..2] {
        track.gain_points = points(&[(0, 0.2, false), (47_000, 1., false)]);
    }
    let before = doc(&room).tracks[0].clone();
    mode(&mut room, 0, TOUCH);
    mode(&mut room, 1, TOUCH);
    Ok((room, before))
}
#[test]
fn what_the_stream_had_no_room_for_is_not_written_as_heard() -> Result<()> {
    for how in [WRITE, TOUCH] {
        let (mut room, before) = ramps()?;
        crowd(&mut room, 1)?;
        match how {
            WRITE => room.studio.set_automation(0, how)?,
            _ => pull(&mut room, 0, 0.9),
        }
        assert!(room.studio.riding.late, "{how:?}");
        // This plays by one of the earlier curves.
        room.stall(30);
        let seen = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        room.step(1);
        assert!(!room.studio.riding.late);
        room.step(30);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        near(track.level_at(seen - 300), before.level_at(seen - 300));
        let held = track.level_at(seen + 1_000);
        near(track.level_at(seen + 7_000), held);
        assert!((held - before.level_at(seen + 7_000)).abs() > 0.05);
    }
    Ok(())
}
#[test]
fn a_full_queue_holds_up_all_that_was_set() -> Result<()> {
    let (mut room, _) = ramps()?;
    // This one is held from before.
    pull(&mut room, 1, 0.2);
    room.step(4);
    crowd(&mut room, 0)?;
    let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.studio.set_automation(0, WRITE)?;
    pull(&mut room, 1, 0.5);
    assert!(room.studio.riding.late);
    let ratio = |room: &mut Room, i| {
        listen(room);
        let [before, after] = room.level(i);
        after[0] / before[0]
    };
    // Nothing of it is heard by itself, and a jump would tear it apart too.
    let cursor = room.studio.cursor;
    assert!(room.studio.run(Action::Seek(24_000)).is_err());
    assert_eq!(room.studio.cursor, cursor);
    room.stall(20);
    listen(&mut room);
    room.studio.meters.clear();
    room.stall(1);
    near(ratio(&mut room, 1), 0.2);
    let seen = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.step(24);
    assert!(!room.studio.riding.late);
    near(heard(&mut room, 1), 0.5);
    room.studio.run(Action::Seek(24_000))?;
    let track = &doc(&room).tracks[1];
    for at in [from - 300, from + 300, seen - 1] {
        near(track.level_at(at), 0.2);
    }
    for at in [seen, from + 8_000] {
        near(track.level_at(at), 0.5);
    }
    Ok(())
}
#[test]
fn a_held_fader_is_written_only_as_far_as_it_is_heard() -> Result<()> {
    let (mut room, before) = ramps()?;
    pull(&mut room, 1, 0.2);
    room.step(4);
    crowd(&mut room, 0)?;
    room.studio.set_automation(0, WRITE)?;
    let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    pull(&mut room, 1, 0.5);
    room.stall(9);
    let to = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[1];
    for at in [from, from + 300, to - 1] {
        near(track.level_at(at), 0.2);
    }
    near(track.level_at(to + 20_000), before.level_at(to + 20_000));
    Ok(())
}
#[test]
fn a_jump_in_the_middle_of_a_fade_brings_no_older_curve_back() -> Result<()> {
    for blocks in 1..6 {
        let (mut room, _) = ramps()?;
        pull(&mut room, 0, 0.9);
        room.step(blocks);
        room.studio.run(Action::Seek(12_000))?;
        for blocks in [1, 8, 16] {
            room.stall(blocks);
            listen(&mut room);
            room.studio.meters.clear();
            let at = room.studio.playback.as_ref().unwrap().ctrl.cursor();
            room.stall(1);
            listen(&mut room);
            let [before, after] = room.level(0);
            near(after[0] / before[0], doc(&room).tracks[0].level_at(at));
        }
    }
    Ok(())
}
#[test]
fn a_touch_goes_by_one_look_at_the_stream() -> Result<()> {
    let (mut room, _) = ramps()?;
    room.studio.run(Action::Seek(20_000))?;
    // The window knows of nothing that was played there.
    assert_eq!(room.studio.now(), 20_000);
    room.stall(1);
    assert!(!room.studio.begun());
    room.studio.now();
    assert!(room.studio.begun());
    Ok(())
}
#[test]
fn a_block_in_the_middle_of_a_jump_stays_where_it_was() -> Result<()> {
    let (mut room, _) = ramps()?;
    mode(&mut room, 0, WRITE);
    room.step(4);
    let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
    let at = ctrl.cursor();
    room.play_into_seek();
    room.studio.run(Action::Seek(24_000))?;
    // It went on with the levels it had, and jumps with the next one.
    assert_eq!(ctrl.position.load(Relaxed), at + 256);
    assert_eq!(ctrl.cursor(), 24_000);
    room.stall(1);
    assert_eq!(ctrl.position.load(Relaxed), 24_256);
    Ok(())
}
#[test]
fn a_move_begins_with_the_block_that_has_it() -> Result<()> {
    let (mut room, before) = ramps()?;
    // Blocks run into the change, long after the window looked at the stream.
    let together = room.studio.ears.change();
    room.studio.set_automation(0, WRITE)?;
    room.stall(20);
    let seen = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    room.studio.mix();
    drop(together);
    room.step(20);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    for at in [seen - 4_000, seen - 1] {
        near(track.level_at(at), before.level_at(at));
    }
    let held = track.level_at(seen);
    assert_eq!(track.level_at(seen + 4_000), held);
    assert!((held - before.level_at(seen - 1)).abs() > 0.05);
    Ok(())
}
#[test]
fn a_hand_that_waits_stays_on_through_the_loop() -> Result<()> {
    let (mut room, before) = ramped()?;
    room.studio.cycle.recall(Some(8_000..24_000));
    room.studio.cursor = 20_000;
    room.play()?;
    room.step(4);
    crowd(&mut room, 1)?;
    pull(&mut room, 0, 0.9);
    assert!(room.studio.riding.late);
    room.stall(20);
    let seen = room.studio.playback.as_ref().unwrap().ctrl.cursor();
    assert!((8_000..12_000).contains(&seen));
    // Nothing of the turn before is written, where this was not heard yet.
    room.step(3);
    let track = &doc(&room).tracks[0];
    for at in [seen - 300, 23_300, 23_900] {
        near(track.level_at(at), before.level_at(at));
    }
    near(track.level_at(seen + 300), 0.9);
    room.step(20);
    near(heard(&mut room, 0), 0.9);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    near(track.level_at(seen + 2_000), 0.9);
    Ok(())
}
#[test]
fn a_vca_master_is_heard_on_all_its_tracks_or_on_none() -> Result<()> {
    for seen in [false, true] {
        let (mut room, _) = ramped()?;
        let session = room.studio.doc.as_mut().unwrap();
        session.grouping.groups.push(Group::new(1, "Band"));
        for track in &mut session.tracks[1..3] {
            track.props.groups.insert(1);
        }
        let mut master = Track::auxiliary("VCA".into());
        master.routing.auxiliary = false;
        master.props.vca = Some(brotools_engine::Vca { group: Some(1) });
        session.tracks.push(master);
        change(&mut room, |_| ())?;
        mode(&mut room, 3, TOUCH);
        room.play()?;
        room.step(8);
        crowd(&mut room, 0)?;
        // One of its tracks waits for a curve, and the other needs none.
        pull(&mut room, 1, 0.9);
        assert!(room.studio.riding.late);
        let from = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        pull(&mut room, 3, 0.5);
        room.stall(20);
        let at = room.studio.playback.as_ref().unwrap().ctrl.cursor();
        room.step(if seen { 20 } else { 0 });
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[3];
        near(track.level_at(from), 1.);
        near(track.level_at(at - 1), 1.);
        near(track.level_at(at + 1_000), if seen { 0.5 } else { 1. });
        near(track.level(), 1.);
    }
    Ok(())
}
#[test]
fn a_move_that_a_later_turn_has_first_begins_in_that() -> Result<()> {
    // With the window back soon, and only after two more turns.
    for (turns, from) in [(1, 8_500), (3, 12_000)] {
        let (mut room, before) = ramped()?;
        room.studio.cycle.recall(Some(8_000..24_000));
        room.studio.cursor = 22_000;
        room.play()?;
        room.step(4);
        let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
        let until = |room: &mut Room, turn, from| loop {
            room.stall(1);
            let now = ctrl.moment().unwrap();
            assert!(now.turns <= turn);
            if now.turns == turn && now.at >= from {
                return now.at;
            }
        };
        let together = room.studio.ears.change();
        pull(&mut room, 0, 0.9);
        let seen = until(&mut room, 1, from);
        drop(together);
        match turns {
            1 => _ = room.stall(4),
            _ => _ = until(&mut room, turns, 9_000),
        }
        room.step(1);
        release(&mut room);
        room.step(4);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        near(track.level_at(seen + 300), 0.9);
        for at in [seen - 300, 23_900] {
            // Two turns later it is that of a whole one.
            let whole = if turns == 1 { before.level_at(at) } else { 0.9 };
            if turns > 1 || at < seen {
                near(track.level_at(at), whole);
            }
        }
        // Nothing of the first turn, which played the old curve to its end.
        if turns == 1 {
            near(track.level_at(23_990), before.level_at(23_990));
        }
    }
    Ok(())
}
#[test]
fn an_undo_takes_back_a_move_that_nobody_has_heard() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(8);
    room.studio.editing.carry = true;
    let before = doc(&room).clone();
    change(&mut room, |doc| doc.tracks[1].clips[0].start += 100)?;
    room.studio.history.record(before);
    room.step(8);
    let edited = doc(&room).clone();
    pull(&mut room, 0, 0.5);
    room.studio.run(Action::Undo(false))?;
    // It was the last thing done, so the edit ahead of it stays.
    assert_eq!(doc(&room), &edited);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks[1].clips[0].start, 0);
    Ok(())
}
#[test]
fn a_latch_let_go_unheard_ends_with_the_turn_that_has_it() -> Result<()> {
    // One that is written already has a turn of its own end first.
    [false, true].into_iter().try_for_each(latch_unheard)
}
fn latch_unheard(written: bool) -> Result<()> {
    let (mut room, before) = ramped()?;
    mode(&mut room, 0, LATCH);
    room.studio.cycle.recall(Some(8_000..24_000));
    room.studio.cursor = 22_000;
    room.play()?;
    room.step(4);
    let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
    let until = |room: &mut Room, turn, from| loop {
        room.stall(1);
        let now = ctrl.moment().unwrap();
        assert!(now.turns <= turn);
        if now.turns == turn && now.at >= from {
            return now.at;
        }
    };
    if written {
        pull(&mut room, 0, 0.4);
        room.step(2);
    }
    let together = room.studio.ears.change();
    pull(&mut room, 0, 0.9);
    release(&mut room);
    let seen = until(&mut room, 1, 12_000);
    drop(together);
    until(&mut room, 3, 9_000);
    room.step(4);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    for at in [8_100, seen - 300] {
        near(track.level_at(at), before.level_at(at));
    }
    for at in [seen + 1, 23_900] {
        near(track.level_at(at), 0.9);
    }
    Ok(())
}
#[test]
fn a_stop_finds_what_was_heard_while_the_callback_is_held_up() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(8);
    let ctrl = room.studio.playback.as_ref().unwrap().ctrl.clone();
    let from = ctrl.cursor();
    pull(&mut room, 0, 0.5);
    room.stall(8);
    let to = ctrl.cursor();
    let whole = ctrl.moment();
    // The system lets something else run while it tells where it is.
    let next = (ctrl.moment.load(Relaxed) + 1) % 2;
    for part in &ctrl.moments[next as usize] {
        part.store(u64::MAX, Relaxed);
    }
    assert_eq!(ctrl.moment(), whole);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    for at in [from + 1, to - 1] {
        near(track.level_at(at), 0.5);
    }
    Ok(())
}
#[test]
fn a_moment_is_read_again_if_another_one_is_told() {
    let ctrl = Control::default();
    let tell = |at| {
        let now = Moment {
            began: 0,
            at,
            turns: at,
        };
        ctrl.publish(now, None, |_| ());
        now
    };
    tell(1);
    let mut left = 2;
    let mut last = None;
    let now = ctrl.moment_with(&mut |_| {
        if left > 0 {
            left -= 1;
            // Both sides are other ones by now.
            tell(left + 10);
            last = Some(tell(left + 20));
        }
    });
    assert_eq!((now, left), (last, 0));
}
#[test]
fn nothing_of_a_stream_is_read_before_it_begins() -> Result<()> {
    let mut room = Room::new()?;
    room.play()?;
    room.step(8);
    let old = room.studio.playback.as_ref().unwrap().ctrl.clone();
    room.studio.editing.carry = true;
    change(&mut room, |doc| doc.tracks[1].clips[0].start += 100)?;
    let next = room.studio.playback.as_ref().unwrap().ctrl.clone();
    assert!(!Arc::ptr_eq(&old, &next));
    let mut reads = 0;
    let now = next.moment_with(&mut |_| reads += 1);
    assert_eq!((now, reads), (old.moment(), 0));
    room.stall(2);
    assert!(next.moment_with(&mut |_| reads += 1).is_some());
    assert_eq!(reads, 1);
    Ok(())
}
#[test]
fn a_jump_right_after_the_start_takes_all_curves_along() -> Result<()> {
    let (mut room, _) = ramped()?;
    mode(&mut room, 0, WRITE);
    room.play()?;
    // Nothing was played yet, and each of these sends curves.
    room.studio.set_automation(1, WRITE)?;
    room.studio.run(Action::Seek(24_000))?;
    let mut levels = vec![];
    for blocks in [2, 24] {
        room.stall(blocks);
        listen(&mut room);
        room.studio.meters.clear();
        room.stall(1);
        listen(&mut room);
        levels.push([0, 1].map(|i| {
            let [before, after] = room.level(i);
            after[0] / before[0]
        }));
    }
    room.step(1);
    room.studio.run(Action::Stop)?;
    let later = levels.pop().unwrap();
    let pairs = levels[0].into_iter().zip(later);
    for ((first, later), track) in pairs.zip(&doc(&room).tracks) {
        // The ramp would have gone up by now.
        near(later, first);
        near(track.level_at(24_100), first);
        near(track.level_at(29_000), first);
    }
    Ok(())
}
/// Moves a held fader after the stream went on since the window last looked.
fn slip(room: &mut Room, i: usize, gain: f32) {
    let riding = &mut room.studio.riding;
    riding.marks += 1;
    let mark = riding.marks;
    let mut open = riding.holds.iter_mut().filter(|h| h.open);
    let hold = open.find(|h| h.track == i).unwrap();
    hold.waits.push((mark, At::Level(gain)));
    hold.level = At::Level(gain);
    room.studio.mix();
}
#[test]
fn a_level_that_was_heard_between_two_looks_is_written() -> Result<()> {
    let (mut room, _) = ramps()?;
    pull(&mut room, 1, 0.2);
    room.step(4);
    let at = room.studio.cursor;
    pull(&mut room, 1, 0.5);
    room.stall(16);
    slip(&mut room, 1, 0.9);
    room.stall(16);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[1];
    near(track.level_at(at - 300), 0.2);
    for at in [at + 300, at + 3_800] {
        near(track.level_at(at), 0.5);
    }
    for at in [at + 4_400, at + 7_900] {
        near(track.level_at(at), 0.9);
    }
    Ok(())
}
#[test]
fn what_the_last_stream_played_is_written_too() -> Result<()> {
    // The next one may not even begin before all is over.
    for (blocks, moves) in [(0, false), (8, false), (0, true), (8, true)] {
        let (mut room, _) = ramps()?;
        pull(&mut room, 1, 0.2);
        room.step(4);
        let at = room.studio.cursor;
        pull(&mut room, 1, 0.5);
        let mut next = doc(&room).clone();
        next.tracks[0].name = "Lead".into();
        if moves {
            next.tracks.swap(1, 2);
        }
        let studio = &mut room.studio;
        studio.carry_rides(&mut next, true);
        // The old one plays on while the next one is made ready.
        room.stall(16);
        let studio = &mut room.studio;
        let places = if moves { [0, 2, 1] } else { [0, 1, 2] };
        studio.riding.follow(&places.map(Some));
        let mut old = studio.playback.take().unwrap();
        studio.cursor = old.ctrl.reached();
        let (player, looped) = studio.successor(&next)?;
        studio.doc = Some(next);
        studio.roll(player, Some(&mut old), Default::default(), looped)?;
        studio.retiring = Some((old, Instant::now()));
        room.stall(blocks);
        room.studio.follow_ride();
        // Once the next one plays, the last one has nothing more to tell.
        let streams = room.studio.riding.streams.len();
        assert_eq!(streams, if blocks > 0 { 1 } else { 2 });
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[places[1]];
        near(track.level_at(at - 300), 0.2);
        for at in [at + 300, at + 3_900] {
            near(track.level_at(at), 0.5);
        }
    }
    Ok(())
}
#[test]
fn a_first_move_just_before_an_edit_leaves_all_before_it_alone() -> Result<()> {
    // The last stream has ended by the next look, and so has the one after it.
    for edits in [1, 2] {
        for heard in [0, 1, 4] {
            let (mut room, before) = ramps()?;
            room.step(60);
            let at = room.studio.cursor;
            pull(&mut room, 0, 0.1);
            room.stall(heard);
            for n in 0..edits {
                room.studio.editing.carry = true;
                change(&mut room, |doc| doc.tracks[2].name = format!("Edit {n}"))?;
            }
            room.stall(24);
            room.studio.follow_ride();
            assert!(room.studio.playback.is_some());
            room.studio.run(Action::Stop)?;
            let track = &doc(&room).tracks[0];
            for at in [0, at / 4, at / 2, at - 300] {
                near(track.level_at(at), before.level_at(at));
            }
            for at in [at + 600, at + 3_000] {
                near(track.level_at(at), 0.1);
            }
        }
    }
    Ok(())
}
#[test]
fn a_jump_to_the_end_before_anything_plays_writes_nothing() -> Result<()> {
    for how in [WRITE, LATCH, TOUCH] {
        let mut room = Room::new()?;
        room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
            points(&[(0, 0.2, false), (47_000, 1., false)]);
        mode(&mut room, 0, how);
        let before = doc(&room).tracks[0].clone();
        room.play()?;
        let end = room.studio.end;
        room.studio.run(Action::Seek(end))?;
        if how != WRITE {
            pull(&mut room, 0, 0.5);
        }
        room.step(8);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        assert_eq!(track.gain_points, before.gain_points, "{how:?}");
        assert_eq!(track.props.automation.mode, how);
    }
    Ok(())
}
#[test]
fn a_level_that_waits_through_an_edit_of_the_curve_is_written() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.doc.as_mut().unwrap().tracks[0].gain_points =
        points(&[(0, 1., false), (47_000, 1., false)]);
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.5);
    room.step(8);
    let at = room.studio.cursor;
    pull(&mut room, 0, 0.25);
    room.studio.editing.carry = true;
    change(&mut room, |doc| {
        doc.tracks[0].gain_points = points(&[(100, 0.8, false), (47_100, 0.8, false)]);
    })?;
    room.stall(16);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    for at in [at + 600, at + 2_000, at + 3_900] {
        near(track.level_at(at), 0.25);
    }
    Ok(())
}
#[test]
fn an_undo_takes_back_an_unheard_move_of_a_latched_fader() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, LATCH);
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.2);
    release(&mut room);
    room.step(8);
    room.studio.editing.carry = true;
    let before = doc(&room).clone();
    change(&mut room, |doc| doc.tracks[1].clips[0].start += 100)?;
    room.studio.history.record(before);
    let edited = doc(&room).clone();
    pull(&mut room, 0, 0.5);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &edited);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks[1].clips[0].start, 0);
    Ok(())
}
#[test]
fn an_undo_takes_back_a_move_that_waits_through_a_turn() -> Result<()> {
    let (mut room, _) = ramped()?;
    mode(&mut room, 0, LATCH);
    room.studio.cycle.recall(Some(8_000..24_000));
    room.studio.cursor = 22_000;
    room.play()?;
    room.step(4);
    pull(&mut room, 0, 0.4);
    room.step(2);
    let together = room.studio.ears.change();
    pull(&mut room, 0, 0.9);
    release(&mut room);
    room.stall(12);
    room.studio.follow_ride();
    let passed = doc(&room).clone();
    near(passed.tracks[0].level_at(23_900), 0.4);
    assert!(room.studio.dirty());
    room.studio.run(Action::Undo(false))?;
    drop(together);
    // The pass before it stays.
    assert_eq!(doc(&room), &passed);
    Ok(())
}
#[test]
fn a_send_that_is_given_up_keeps_what_an_edit_did_meanwhile() -> Result<()> {
    let mut room = Room::new()?;
    let ramp = points(&[(0, 1., false), (9_000, 0.5, false), (20_000, 1., false)]);
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        for track in &mut doc.tracks[..2] {
            track.routing.sends = vec![brotools_engine::Send {
                bus: "Verb".into(),
                gain: 0.5,
                gain_points: ramp.clone(),
                pan: Some(brotools_engine::Pan {
                    left: 0.,
                    right: None,
                    center: 0.,
                }),
                ..Default::default()
            }];
        }
    })?;
    let turn = |room: &mut Room, gain: f32| {
        let mut send = doc(room).tracks[0].routing.sends[0].clone();
        send.gain = gain;
        room.studio.answer(0, tracks::Ask::Send(0, send));
    };
    turn(&mut room, 0.75);
    room.studio.commit_pending_mix();
    // Another send in the same slot, whose level moves too.
    change(&mut room, |doc| {
        for track in &mut doc.tracks[..2] {
            track.routing.sends[0].gain_points = Default::default();
        }
        doc.tracks[0].routing.sends[0].pan.as_mut().unwrap().left = 0.3;
        doc.tracks[1].routing.sends[0].gain = 0.1;
    })?;
    room.studio.give_up_send();
    let sends = [0, 1].map(|i| doc(&room).tracks[i].routing.sends[0].clone());
    assert_eq!(sends.each_ref().map(|s| s.gain), [0.5, 0.1]);
    assert_eq!(sends[0].pan.unwrap().left, 0.3);
    assert!(sends.iter().all(|s| s.gain_points.is_empty()));
    Ok(())
}
#[test]
fn a_track_that_joins_a_drag_of_sends_is_given_up_too() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        for track in &mut doc.tracks[..2] {
            track.props.groups.insert(1);
            track.routing.sends = vec![brotools_engine::Send {
                bus: "Verb".into(),
                gain: 0.25,
                ..Default::default()
            }];
        }
        let mut group = brotools_engine::Group::new(1, "Band");
        group.attributes = Some(BTreeSet::from([Attribute::SendLevel(0)]));
        group.mix_on = false;
        doc.grouping.groups.push(group);
    })?;
    let turn = |room: &mut Room, gain: f32| {
        let mut send = doc(room).tracks[0].routing.sends[0].clone();
        send.gain = gain;
        room.studio.answer(0, tracks::Ask::Send(0, send));
    };
    let gains = |room: &Room| [0, 1].map(|i| doc(room).tracks[i].routing.sends[0].gain);
    turn(&mut room, 0.5);
    assert_eq!(gains(&room), [0.5, 0.25]);
    room.studio
        .doc
        .as_mut()
        .unwrap()
        .switch_group(1, None, Some(true))?;
    turn(&mut room, 1.);
    turn(&mut room, 2.);
    assert_eq!(gains(&room), [2., 1.]);
    room.studio.give_up_send();
    assert_eq!(gains(&room), [0.25; 2]);
    // The group stays on.
    assert!(doc(&room).group(1).unwrap().mix_on);
    Ok(())
}
#[test]
fn a_fader_is_let_go_though_another_button_stays_down() -> Result<()> {
    use egui::PointerButton::{Middle, Primary};
    let mut room = Room::new()?;
    mode(&mut room, 0, TOUCH);
    room.play()?;
    room.step(10);
    let ctx = egui::Context::default();
    let press = |room: &mut Room, button, pressed| {
        let events = vec![egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button,
            pressed,
            modifiers: Default::default(),
        }];
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| room.studio.release_faders(ctx));
    };
    press(&mut room, Primary, true);
    pull(&mut room, 0, 0.25);
    near(heard(&mut room, 0), 0.25);
    press(&mut room, Middle, true);
    near(heard(&mut room, 0), 0.25);
    press(&mut room, Primary, false);
    room.step(60);
    near(heard(&mut room, 0), 1.);
    Ok(())
}
#[test]
fn a_solo_leaves_early_sends_of_others_from_the_first_block_on() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Phones".into()));
        doc.tracks[1].routing.sends = vec![brotools_engine::Send {
            bus: "Phones".into(),
            gain: 1.,
            pre_fader: true,
            ..Default::default()
        }];
    })?;
    let solo = tracks::Ask::Solo(solo::Press::Toggle);
    room.studio.answer(0, solo);
    let safe = tracks::Ask::Solo(solo::Press::Safe);
    room.studio.answer(3, safe);
    room.play()?;
    room.step(3);
    let first = room.level(3);
    assert!(first[0][0] > 0.01, "{first:?}");
    // Its own fader is shut by the solo.
    assert_eq!(room.level(1)[1], [0.; 2]);
    // Setting the faders again changes nothing.
    room.studio.mix();
    room.step(3);
    assert!(room.level(3)[0][0] > 0.01);
    // With its input in place of the recording it is silent there too.
    let levels = |room: &Room| room.studio.levels(doc(room));
    assert_eq!(levels(&room)?[1].routing, doc(&room).tracks[1].routing);
    room.press(1, arm::Press::Input);
    assert!(room.studio.replaced(1));
    assert_ne!(levels(&room)?[1].routing, doc(&room).tracks[1].routing);
    Ok(())
}
#[test]
fn a_lane_shows_moves_as_they_are_written() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Latch);
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    pull(&mut room, 0, 0.25);
    room.step(20);
    let trace = |room: &Room| {
        let doc = room.studio.doc.as_ref().unwrap();
        room.studio
            .riding
            .trace(doc, 0, What::Volume, &Sums::default())
            .unwrap()
    };
    let part = trace(&room).at(from + 2_000);
    assert!((part - mix::throw(0.25)).abs() < 0.01, "{part}");
    let doc = room.studio.doc.as_ref().unwrap();
    let words = room
        .studio
        .riding
        .reads(doc, 0, What::Volume, room.studio.cursor);
    assert_eq!(words.as_deref(), Some("-12.0 dB"));
    Ok(())
}
#[test]
fn outputs_beside_the_master_take_part_in_playback() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        let output = |name: &str, first| brotools_engine::HardwareOutput {
            name: name.into(),
            first,
            stereo: true,
            ..Default::default()
        };
        doc.outputs = vec![output("Cans", 2), output("Desk", 4)];
        doc.tracks[0].routing.output = Some("Desk".into());
        doc.tracks[1].routing.sends = vec![brotools_engine::Send {
            bus: "Cans".into(),
            gain: 1.,
            pre_fader: true,
            ..Default::default()
        }];
    })?;
    let count = doc(&room).tracks.len();
    for press in [solo::Press::Toggle, solo::Press::Safe] {
        room.studio.answer(1, tracks::Ask::Solo(press));
        room.play()?;
        room.step(3);
        let levels = room.studio.levels(doc(&room))?;
        assert_eq!(levels.len(), count + 2);
        assert!(levels[count..].iter().all(|t| !t.mute && t.gain == 1.));
        // Faders and mutes are followed without a stop.
        let mut next = doc(&room).tracks[1].clone();
        (next.gain, next.mute) = (0.5, !next.mute);
        room.studio.answer(1, tracks::Ask::Mix(Box::new(next)));
        room.step(3);
        assert!(room.studio.playback.is_some(), "{}", room.studio.status);
        room.studio.run(Action::Stop)?;
        room.step(2);
    }
    Ok(())
}
#[test]
fn the_ends_of_a_curve_are_found_without_a_look_at_all_of_it() -> Result<()> {
    let mut seed = 7_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as f32 / 65_536.
    };
    let point = |frame| PanPoint {
        frame,
        left: next() * 2. - 1.,
        right: Some(1.),
        step: false,
    };
    let points = (0..9_000).map(point).collect::<Arc<[_]>>();
    let pan = Pan {
        left: 0.,
        right: Some(1.),
        center: -3.,
    };
    let line = |side| Line::Pan(side, (pan, points.clone()));
    let left = line(PanSide::Left);
    let sums = Sums::default();
    let sum = sums.of(&left);
    for (a, b) in [
        (0, 9_000),
        (0, 1),
        (15, 17),
        (16, 32),
        (255, 4_097),
        (1_000, 8_999),
        (8_990, 9_000),
    ] {
        let all = points[a..b].iter().map(|p| p.left);
        let ends = [all.clone().fold(2., f32::min), all.fold(-2., f32::max)];
        let found = sum.over(&left, PanSide::Left, a..b);
        assert!(found.iter().all(|n| (a..b).contains(n)));
        assert_eq!(found.map(|n| points[n].left), ends, "{a}..{b}");
    }
    // Both sides have the same one, for as long as the points are the same.
    let right = line(PanSide::Right);
    assert!(Rc::ptr_eq(&sum, &sums.of(&right)));
    assert!(left.moves(&sum, None) && !right.moves(&sum, None));
    let other = Line::Volume((
        1.,
        vec![brotools_engine::GainPoint {
            frame: 0,
            gain: 1.,
            step: false,
        }]
        .into(),
    ));
    assert!(!Rc::ptr_eq(&sum, &sums.of(&other)));
    // It keeps no points that everything else has let go of.
    drop((left, right, points));
    sums.of(&Line::Volume((
        1.,
        vec![brotools_engine::GainPoint {
            frame: 0,
            gain: 1.,
            step: false,
        }]
        .into(),
    )));
    assert_eq!(sums.0.borrow().len(), 2);
    Ok(())
}
