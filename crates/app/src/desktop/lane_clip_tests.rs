use super::super::tools::tests::Window;
use super::*;
use brotools_engine::{GainPoint, Group, MutePoint, Pan, PanPoint, PanSide, Send};

const LEFT: What = What::Pan(PanSide::Left);
const RIGHT: What = What::Pan(PanSide::Right);

/// Two tracks with a clip of a second each, and lanes for these.
fn window(lanes: &[(usize, What)]) -> Result<Window> {
    let mut w = Window::new()?;
    w.studio.mode = tools::Mode::Slip;
    let mut doc = w.studio.doc.clone().unwrap();
    for track in &mut doc.tracks {
        track.pan = Some(Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        });
        track.routing.sends.push(Send {
            bus: "Room".into(),
            gain: 1.,
            ..Send::default()
        });
    }
    for name in ["Room", "Hall"] {
        doc.tracks
            .push(brotools_engine::Track::auxiliary(name.into()));
    }
    // Taking it over marks the sends.
    w.studio.put_curves(doc)?;
    w.studio.history = History::default();
    for &(i, what) in lanes {
        w.studio.do_lanes(i, auto_lanes::Do::Only(what));
    }
    w.frame(vec![]);
    Ok(w)
}
fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
fn curve(w: &mut Window, i: usize, all: &[(u64, f32)]) {
    let point = |&(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    };
    let points = all.iter().map(point).collect();
    w.studio.doc.as_mut().unwrap().tracks[i].gain_points = points;
}
fn frames(w: &Window, i: usize) -> Vec<u64> {
    let points = &doc(w).tracks[i].gain_points;
    points.iter().map(|p| p.frame).collect()
}
fn level(doc: &Session, i: usize, frame: u64) -> f32 {
    doc.tracks[i].level_at(frame)
}
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-3, "{a} {b}");
}
/// Selects in the lane that shows this.
fn choose(w: &mut Window, i: usize, what: What, range: Range<u64>) {
    let lane = w.studio.auto_lanes.id(i, what);
    assert!(lane.is_some());
    let span = tools::Span::over(i..=i, &range).in_lane(lane);
    w.studio.mark(span).unwrap();
    w.frame(vec![]);
}
fn on_track(w: &mut Window, i: usize, range: Range<u64>) {
    w.studio.mark(tools::Span::over(i..=i, &range)).unwrap();
    w.frame(vec![]);
}
fn act(w: &mut Window, a: impl Into<Action>) {
    w.studio.status.clear();
    w.studio.action(a.into());
    w.frame(vec![]);
}
fn fine(w: &Window, start: &str) {
    assert!(w.studio.status.starts_with(start), "{}", w.studio.status);
}
fn refused(w: &mut Window, a: impl Into<Action>, why: &str) {
    let (before, steps) = (doc(w).clone(), w.studio.history.done());
    act(w, a);
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert!(w.studio.status.contains(why), "{}", w.studio.status);
    assert_eq!((doc(w), w.studio.history.done()), (&before, steps));
}
fn current() -> Command {
    Command::Special(Special::ToCurrent)
}
fn fill() -> Command {
    Command::Special(Special::Paste { fill: true })
}
/// One edit group of the first tracks.
fn group(w: &mut Window, count: usize) {
    let doc = w.studio.doc.as_mut().unwrap();
    let mut group = Group::new(1, "Band");
    (group.edit, group.edit_on, group.mix, group.mix_on) = (true, true, false, false);
    doc.grouping.groups.push(group);
    for track in &mut doc.tracks[..count] {
        track.props.groups.insert(1);
    }
}
fn same_clips(w: &Window, before: &Session) {
    for (a, b) in doc(w).tracks.iter().zip(&before.tracks) {
        assert_eq!(a.clips, b.clips);
    }
}

#[test]
fn points_are_cut_and_pasted_and_come_back_with_undo() -> Result<()> {
    // Shuffle moves no clips here either.
    for mode in [tools::Mode::Slip, tools::Mode::Shuffle] {
        let mut w = window(&[(0, What::Volume), (1, What::Volume)])?;
        w.studio.mode = mode;
        curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
        curve(&mut w, 1, &[(0, 0.6)]);
        let first = doc(&w).clone();
        choose(&mut w, 0, What::Volume, 5_000..15_000);
        w.studio.status.clear();
        w.frame(vec![egui::Event::Cut]);
        fine(&w, "Cut automation · volume");
        let cut = doc(&w).clone();
        assert_eq!(frames(&w, 0), [0, 5_000, 15_000, 20_000]);
        near(level(&cut, 0, 10_000), 0.55);
        assert!(w.studio.chosen_lane().is_some());
        choose(&mut w, 1, What::Volume, 8_000..8_500);
        w.frame(vec![egui::Event::Paste("x".into())]);
        fine(&w, "Pasted automation · volume");
        let pasted = doc(&w).clone();
        for f in (0..48_000).step_by(499) {
            let goal = match (8_000..18_000).contains(&f) {
                true => level(&first, 0, f - 3_000),
                false => 0.6,
            };
            near(level(&pasted, 1, f), goal);
        }
        // What was pasted is selected, in its lane.
        assert_eq!(w.studio.span.as_ref().unwrap().range(), 8_000..18_000);
        assert_eq!(w.studio.chosen_lane().unwrap().0, 1);
        same_clips(&w, &first);
        assert_eq!(w.studio.history.done(), 2);
        for (redo, goal) in [
            (false, &cut),
            (false, &first),
            (true, &cut),
            (true, &pasted),
        ] {
            act(&mut w, Action::Undo(redo));
            assert_eq!(doc(&w), goal);
        }
        // Undo leaves the clipboard alone.
        assert!(w.studio.holds_points());
    }
    Ok(())
}
#[test]
fn a_deletion_leaves_no_points_at_the_ends() -> Result<()> {
    let ways: [fn(&mut Window); 4] = [
        |w| w.studio.action(Action::Delete),
        |w| w.studio.action(w.studio.deletion()),
        |w| w.studio.action(Command::Delete.into()),
        |w| w.studio.button(brotools_surface::Button::Delete),
    ];
    for way in ways {
        let mut w = window(&[(0, What::Volume)])?;
        curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
        let first = doc(&w).clone();
        choose(&mut w, 0, What::Volume, 5_000..15_000);
        way(&mut w);
        fine(&w, "Automation points deleted · volume");
        assert_eq!(frames(&w, 0), [0, 20_000]);
        assert!(w.studio.clipboard.is_none());
        same_clips(&w, &first);
        refused(&mut w, Action::Delete, "no automation points");
        // All of them, with the level that was there first.
        w.studio.select_all();
        assert!(w.studio.chosen_lane().is_some());
        way(&mut w);
        assert!(frames(&w, 0).is_empty());
        near(level(doc(&w), 0, 9), 1.);
        same_clips(&w, &first);
        act(&mut w, Action::Undo(false));
        act(&mut w, Action::Undo(false));
        assert_eq!(doc(&w), &first);
    }
    Ok(())
}
#[test]
fn a_lane_without_points_has_nothing_to_copy() -> Result<()> {
    let mut w = window(&[(0, What::Volume)])?;
    choose(&mut w, 0, What::Volume, 5_000..15_000);
    for a in [Action::Copy(false), Action::Copy(true), Action::Duplicate] {
        refused(&mut w, a, "no automation in this lane");
        assert!(w.studio.clipboard.is_none());
    }
    // Nor is there anything to paste.
    refused(&mut w, Action::Paste, NOTHING);
    refused(&mut w, fill(), NOTHING);
    refused(&mut w, current(), NOTHING);
    // A lone point at the start is copied, and a cut adds none.
    curve(&mut w, 0, &[(0, 0.5)]);
    let steps = w.studio.history.done();
    act(&mut w, Action::Copy(true));
    fine(&w, "Cut automation");
    assert_eq!((frames(&w, 0), w.studio.history.done()), (vec![0], steps));
    assert!(w.studio.holds_points());
    Ok(())
}
#[test]
fn clips_and_points_do_not_get_mixed_up() -> Result<()> {
    let mut w = window(&[(0, What::Volume), (1, What::Volume)])?;
    curve(&mut w, 0, &[(0, 1.), (20_000, 0.5)]);
    // Clips do not go into a lane.
    on_track(&mut w, 0, 0..10_000);
    act(&mut w, Action::Copy(false));
    choose(&mut w, 1, What::Volume, 5_000..9_000);
    refused(&mut w, Action::Paste, lane_edit::CLIPS);
    refused(&mut w, fill(), lane_edit::CLIPS);
    refused(&mut w, current(), NOTHING);
    // Points take their place, and leave the clips of a track alone.
    choose(&mut w, 0, What::Volume, 0..10_000);
    act(&mut w, Action::Copy(false));
    let first = doc(&w).clone();
    on_track(&mut w, 1, 5_000..9_000);
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation");
    same_clips(&w, &first);
    near(level(doc(&w), 1, 5_000), 1.);
    refused(&mut w, Command::Special(Special::Merge), "copy notes");
    // The clips are pasted again once they were copied again.
    on_track(&mut w, 0, 0..10_000);
    act(&mut w, Action::Copy(false));
    assert!(!w.studio.holds_points());
    on_track(&mut w, 1, 20_000..20_000);
    let old = doc(&w).clone();
    act(&mut w, Action::Paste);
    assert_ne!(doc(&w).tracks[1].clips, old.tracks[1].clips);
    // Automation from Copy Special still goes to the track.
    on_track(&mut w, 0, 0..10_000);
    w.studio.copy_special(brotools_engine::Moves::All, false)?;
    choose(&mut w, 1, What::Volume, 30_000..31_000);
    let old = doc(&w).clone();
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation");
    same_clips(&w, &old);
    near(level(doc(&w), 1, 30_000), 1.);
    // On the track itself all is about clips again.
    on_track(&mut w, 0, 0..10_000);
    let old = doc(&w).clone();
    act(&mut w, Action::ClearRange);
    assert_ne!(doc(&w).tracks[0].clips, old.tracks[0].clips);
    Ok(())
}
#[test]
fn a_group_is_edited_together() -> Result<()> {
    let mut w = window(&[(0, What::Volume), (1, What::Volume)])?;
    group(&mut w, 2);
    curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
    curve(&mut w, 1, &[(0, 0.3), (12_000, 0.9), (20_000, 0.1)]);
    let first = doc(&w).clone();
    // Each track gets its own back, from whichever lane.
    choose(&mut w, 1, What::Volume, 5_000..15_000);
    act(&mut w, Action::Copy(true));
    for (i, was) in [(0, 10_000), (1, 12_000)] {
        assert_eq!(frames(&w, i), [0, 5_000, 15_000, 20_000]);
        assert!((level(doc(&w), i, was) - level(&first, i, was)).abs() > 0.1);
    }
    choose(&mut w, 0, What::Volume, 30_000..31_000);
    act(&mut w, Action::Paste);
    for i in 0..2 {
        for f in (0..10_000).step_by(100) {
            near(level(doc(&w), i, 30_000 + f), level(&first, i, 5_000 + f));
        }
    }
    act(&mut w, Action::Undo(false));
    act(&mut w, Action::Undo(false));
    assert_eq!(doc(&w), &first);
    // One that is frozen stays as it is.
    let ice = brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: first.tracks[1].clips.clone(),
    };
    w.studio.doc.as_mut().unwrap().tracks[1].frozen = Some(Box::new(ice));
    choose(&mut w, 0, What::Volume, 5_000..15_000);
    act(&mut w, Action::Delete);
    assert!(w.studio.status.contains("1 track of the group"));
    assert_eq!(doc(&w).tracks[1].gain_points, first.tracks[1].gain_points);
    act(&mut w, Action::Undo(false));
    w.studio.doc.as_mut().unwrap().tracks[1].frozen = None;
    // Without the group only the track itself, with the curve of the lane.
    choose(&mut w, 1, What::Volume, 5_000..15_000);
    act(&mut w, Action::Copy(false));
    w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = false;
    choose(&mut w, 0, What::Volume, 30_000..31_000);
    let old = doc(&w).clone();
    act(&mut w, Action::Paste);
    near(level(doc(&w), 0, 37_000), 0.9);
    assert_eq!(doc(&w).tracks[1], old.tracks[1]);
    // And what one track has goes to all of a group.
    act(&mut w, Action::Copy(false));
    w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = true;
    act(&mut w, Action::Paste);
    near(level(doc(&w), 1, 37_000), 0.9);
    Ok(())
}
#[test]
fn a_paste_finds_its_own_curve_or_goes_to_the_selected_lane() -> Result<()> {
    let mut w = window(&[(0, What::Volume), (1, LEFT)])?;
    curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
    choose(&mut w, 0, What::Volume, 5_000..15_000);
    act(&mut w, Action::Copy(false));
    let first = doc(&w).clone();
    // Volume goes to the volume, whatever lane is selected.
    choose(&mut w, 1, LEFT, 1_000..2_000);
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation · volume");
    near(level(doc(&w), 1, 6_000), 0.2);
    assert!(doc(&w).tracks[1].pan_points.is_empty());
    act(&mut w, Action::Undo(false));
    // By its height in the lane as a pan, on this side only.
    choose(&mut w, 1, LEFT, 1_000..2_000);
    act(&mut w, current());
    fine(&w, "Pasted automation · pan left");
    let pan = doc(&w).tracks[1].place_at(6_000).unwrap();
    near(pan.left, 1. - 2. * mix::throw(0.2));
    assert_eq!(pan.right, Some(1.));
    near(doc(&w).tracks[1].place_at(500).unwrap().left, -1.);
    assert_eq!(doc(&w).tracks[1].gain_points, first.tracks[1].gain_points);
    // From one side to the other, and back to a volume.
    act(&mut w, Action::Copy(false));
    for (what, slot) in [(RIGHT, None), (What::Send(0), Some(0))] {
        w.studio.do_lanes(1, auto_lanes::Do::Only(what));
        choose(&mut w, 1, what, 20_000..21_000);
        act(&mut w, current());
        fine(&w, "Pasted automation");
        let track = &doc(&w).tracks[1];
        match slot {
            None => near(track.place_at(25_000).unwrap().right.unwrap(), pan.left),
            Some(n) => near(track.routing.sends[n].level_at(25_000), 0.2),
        }
    }
    // Never as a mute.
    w.studio
        .do_lanes(1, auto_lanes::Do::Only(What::SendMute(0)));
    choose(&mut w, 1, What::SendMute(0), 1_000..2_000);
    refused(&mut w, current(), "mutes");
    on_track(&mut w, 1, 1_000..2_000);
    refused(&mut w, current(), "click in an automation lane");
    Ok(())
}
#[test]
fn mutes_and_sends_go_to_their_own_kind() -> Result<()> {
    let mut w = window(&[(0, What::Mute), (1, What::SendMute(0))])?;
    let all = [(0, false), (8_000, true), (12_000, false)];
    let all = all.map(|(frame, mute)| MutePoint { frame, mute });
    w.studio.doc.as_mut().unwrap().tracks[0].mute_points = all.into();
    let first = doc(&w).clone();
    choose(&mut w, 0, What::Mute, 5_000..10_000);
    act(&mut w, Action::Copy(true));
    fine(&w, "Cut automation · mute");
    assert!(!doc(&w).tracks[0].mute_at(9_000) && !doc(&w).tracks[0].mute_at(10_500 - 501));
    assert!(doc(&w).tracks[0].mute_at(11_000));
    choose(&mut w, 1, What::SendMute(0), 20_000..21_000);
    act(&mut w, current());
    let send = |w: &Window, f| doc(w).tracks[1].routing.sends[0].mute_at(f);
    assert!(send(&w, 24_000) && !send(&w, 22_999) && !send(&w, 25_000));
    assert!(doc(&w).tracks[1].mute_points.is_empty());
    act(&mut w, Action::Delete);
    assert!(!send(&w, 24_000));
    act(&mut w, Action::Undo(false));
    act(&mut w, Action::Undo(false));
    act(&mut w, Action::Undo(false));
    assert_eq!(doc(&w), &first);
    // A send goes to the one with the same bus, and a track without it has none.
    w.studio.do_lanes(0, auto_lanes::Do::Only(What::Send(0)));
    let points = [(0, 0.5), (9_000, 0.1)].map(|(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    });
    let doc_ = w.studio.doc.as_mut().unwrap();
    doc_.tracks[0].routing.sends[0].gain_points = points.into();
    choose(&mut w, 0, What::Send(0), 0..10_000);
    act(&mut w, Action::Copy(false));
    on_track(&mut w, 1, 0..0);
    act(&mut w, Action::Paste);
    near(doc(&w).tracks[1].routing.sends[0].level_at(9_500), 0.1);
    w.studio.doc.as_mut().unwrap().tracks[1].routing.sends[0].bus = "Hall".into();
    refused(&mut w, Action::Paste, "does not fit");
    Ok(())
}
#[test]
fn one_side_of_a_pan_leaves_the_other_alone() -> Result<()> {
    for (what, other) in [(LEFT, RIGHT), (RIGHT, LEFT)] {
        let mut w = window(&[(0, what)])?;
        let all = [(0, -1., 1.), (10_000, 0.4, -0.6), (20_000, -0.2, 0.3)];
        let all = all.map(|(frame, left, right)| PanPoint {
            frame,
            left,
            right: Some(right),
            step: false,
        });
        w.studio.doc.as_mut().unwrap().tracks[0].pan_points = all.into();
        let first = doc(&w).clone();
        let side = |doc: &Session, what: What, f| match what {
            LEFT => doc.tracks[0].place_at(f).unwrap().left,
            _ => doc.tracks[0].place_at(f).unwrap().right.unwrap(),
        };
        for a in [
            Action::Copy(true),
            Action::Paste,
            Action::Duplicate,
            Action::Delete,
        ] {
            choose(&mut w, 0, what, 5_000..15_000);
            act(&mut w, a);
            assert!(!w.studio.status.starts_with("Error"), "{}", w.studio.status);
            for f in (0..48_000).step_by(333) {
                near(side(doc(&w), other, f), side(&first, other, f));
            }
        }
        assert_eq!(w.studio.history.done(), 4);
    }
    Ok(())
}
#[test]
fn copies_go_right_behind_the_selection() -> Result<()> {
    let mut w = window(&[(0, What::Volume)])?;
    curve(&mut w, 0, &[(0, 1.), (4_000, 0.2), (40_000, 0.2)]);
    let first = doc(&w).clone();
    choose(&mut w, 0, What::Volume, 0..4_000);
    act(&mut w, Action::Duplicate);
    fine(&w, "Duplicated automation");
    near(level(doc(&w), 0, 4_000), 1.);
    near(level(doc(&w), 0, 7_000), 0.4);
    near(level(doc(&w), 0, 8_000), 0.2);
    // The next one goes behind that.
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 4_000..8_000);
    assert!(w.studio.clipboard.is_none());
    w.studio.ask_repeat();
    assert!(w.studio.editing.dialog.take().is_some());
    act(&mut w, Command::Repeat(3));
    fine(&w, "Repeated automation");
    for at in [8_000, 12_000, 16_000] {
        near(level(doc(&w), 0, at), 1.);
    }
    near(level(doc(&w), 0, 20_000), 0.2);
    same_clips(&w, &first);
    // A range is filled, with the last copy cut short.
    choose(&mut w, 0, What::Volume, 0..4_000);
    act(&mut w, Action::Copy(false));
    choose(&mut w, 0, What::Volume, 30_000..36_000);
    act(&mut w, fill());
    near(level(doc(&w), 0, 34_000), 1.);
    near(level(doc(&w), 0, 35_999), 0.6);
    near(level(doc(&w), 0, 36_000), 0.2);
    on_track(&mut w, 0, 9..9);
    refused(&mut w, fill(), "select a range");
    Ok(())
}
#[test]
fn a_paste_can_go_past_the_end() -> Result<()> {
    let mut w = window(&[(0, What::Volume)])?;
    curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
    choose(&mut w, 0, What::Volume, 0..20_000);
    act(&mut w, Action::Copy(false));
    let end = w.studio.end;
    choose(&mut w, 0, What::Volume, end - 5_000..end - 1_000);
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation");
    // Nothing is lost, the session is as long as before, and all that was
    // pasted is selected.
    near(level(doc(&w), 0, end + 5_000), 0.2);
    assert_eq!(w.studio.end, end);
    let range = w.studio.span.as_ref().unwrap().range();
    assert_eq!(range, end - 5_000..end + 15_000);
    // There is an end to time itself.
    w.studio.span = Some(tools::Span::over(0..=0, &(u64::MAX - 9..u64::MAX - 5)));
    refused(&mut w, Action::Paste, "timeline");
    Ok(())
}
#[test]
fn what_cannot_be_edited_is_refused() -> Result<()> {
    let mut w = window(&[(0, What::Volume)])?;
    curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
    choose(&mut w, 0, What::Volume, 5_000..15_000);
    let ice = brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![],
    };
    w.studio.doc.as_mut().unwrap().tracks[0].frozen = Some(Box::new(ice));
    act(&mut w, Action::Copy(false));
    fine(&w, "Copied");
    for a in [
        Action::Copy(true),
        Action::Delete,
        Action::Paste,
        Action::Duplicate,
        fill().into(),
        current().into(),
    ] {
        refused(&mut w, a, "Unfreeze");
    }
    Ok(())
}
#[test]
fn points_are_saved_as_they_were_pasted() -> Result<()> {
    let mut w = window(&[(0, What::Volume)])?;
    curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
    choose(&mut w, 0, What::Volume, 5_000..15_000);
    act(&mut w, Action::Copy(true));
    choose(&mut w, 0, What::Volume, 30_000..31_000);
    act(&mut w, Action::Paste);
    w.studio.run(Action::Save(false))?;
    let saved = Session::load(&w.studio.path)?;
    assert_eq!(saved.tracks[0].gain_points, doc(&w).tracks[0].gain_points);
    Ok(())
}
#[test]
fn playback_goes_on_through_a_paste() -> Result<()> {
    let mut room = super::super::hear::tests::Room::new()?;
    let s = &mut room.studio;
    s.doc.as_mut().unwrap().tracks[0].gain_points = [(0, 0.), (20_000, 0.)]
        .map(|(frame, gain)| GainPoint {
            frame,
            gain,
            step: false,
        })
        .into();
    s.do_lanes(0, auto_lanes::Do::Only(What::Volume));
    let lane = s.auto_lanes.id(0, What::Volume);
    let span = |r: Range<u64>| tools::Span::over(0..=0, &r).in_lane(lane);
    room.play()?;
    room.step(10);
    let from = room.studio.cursor;
    for a in [
        Action::Copy(true),
        Action::Duplicate,
        Action::Paste,
        Action::Delete,
    ] {
        room.studio.mark(span(0..10_000))?;
        room.studio.run(a)?;
        room.step(4);
        assert!(room.studio.playback.is_some() && !room.studio.paused);
    }
    assert!(room.studio.cursor > from);
    Ok(())
}
#[test]
fn a_curve_that_a_fader_writes_is_left_alone() -> Result<()> {
    let mut room = super::super::hear::tests::Room::new()?;
    let mode = brotools_engine::AutomationMode::Touch;
    room.studio.set_automation(0, mode)?;
    let point = GainPoint {
        frame: 40_000,
        gain: 1.,
        step: false,
    };
    let mut next = room.studio.doc.clone().unwrap();
    next.tracks[0].gain_points = [point].into();
    room.studio.put_curves(next)?;
    room.studio.do_lanes(0, auto_lanes::Do::Only(What::Volume));
    let lane = room.studio.auto_lanes.id(0, What::Volume);
    let span = tools::Span::over(0..=0, &(39_000..41_000)).in_lane(lane);
    room.play()?;
    room.step(10);
    room.studio.mark(span)?;
    room.studio.run(Action::Copy(false))?;
    room.studio.touch(0, What::Volume);
    room.studio.turn_volume(0, 0.5)?;
    room.step(4);
    let steps = room.studio.history.done();
    for a in [
        Action::Copy(true),
        Action::Delete,
        Action::Paste,
        Action::Duplicate,
    ] {
        let why = room.studio.run(a).unwrap_err();
        assert_eq!(why.to_string(), lane_edit::TAKEN);
    }
    assert_eq!(room.studio.history.done(), steps);
    Ok(())
}
#[test]
fn a_click_says_where_to_paste() -> Result<()> {
    let mut w = window(&[(0, What::Volume), (1, What::Volume)])?;
    curve(&mut w, 0, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
    choose(&mut w, 0, What::Volume, 5_000..15_000);
    act(&mut w, Action::Copy(false));
    // As a click in the lane of the other track does.
    w.studio.choose_lane(1);
    act(&mut w, Action::Seek(20_000));
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation");
    near(level(doc(&w), 1, 25_000), 0.2);
    near(level(doc(&w), 1, 19_999), 1.);
    assert_eq!(frames(&w, 0), [0, 10_000, 20_000]);
    Ok(())
}
/// Two more tracks like the first two, in no group. Returns where they are.
fn copies(w: &mut Window) -> Result<Vec<usize>> {
    let mut new = BTreeSet::new();
    w.studio.rework("", |d, _, _| {
        new = d.duplicate_tracks(&[0, 1].into(), &Default::default())?;
        for &i in &new {
            d.tracks[i].props.groups.clear();
        }
        Ok(new.clone())
    })?;
    w.frame(vec![]);
    Ok(new.into_iter().collect())
}
fn send_level(w: &Window, i: usize, frame: u64) -> f32 {
    doc(w).tracks[i].routing.sends[0].level_at(frame)
}
/// Points for the first send of a track, from here down to nearly nothing.
fn send_curve(w: &mut Window, i: usize, from: f32) {
    let points = [(0, from), (10_000, 0.01)].map(|(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    });
    let doc = w.studio.doc.as_mut().unwrap();
    let send = &mut doc.tracks[i].routing.sends[0];
    (send.gain, send.gain_points) = (1., points.into());
}
#[test]
fn each_track_gets_the_send_of_its_own_piece() -> Result<()> {
    let mut w = window(&[])?;
    w.studio.rewire(mix::Wire::Unsend(1, 0))?;
    w.studio.rewire(mix::Wire::Send(1, "Hall".into()))?;
    let new = copies(&mut w)?;
    let old = (0..doc(&w).tracks.len()).filter(|i| !new.contains(i));
    let [a, b] = old.take(2).collect::<Vec<_>>()[..] else {
        panic!("two tracks");
    };
    let session = w.studio.doc.as_mut().unwrap();
    let mut band = Group::new(1, "Band");
    (band.edit, band.edit_on, band.mix, band.mix_on) = (true, true, false, false);
    session.grouping.groups.push(band);
    for i in [a, b] {
        session.tracks[i].props.groups.insert(1);
    }
    send_curve(&mut w, a, 1.);
    send_curve(&mut w, b, 0.5);
    w.studio.do_lanes(a, auto_lanes::Do::Only(What::Send(0)));
    choose(&mut w, a, What::Send(0), 0..5_000);
    act(&mut w, Action::Copy(false));
    // One of them has only Room and the other one only Hall.
    let both = tools::Span::over(new[0]..=new[1], &(20_000..21_000));
    w.studio.mark(both.clone())?;
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation");
    near(send_level(&w, new[0], 20_000), 1.);
    near(send_level(&w, new[1], 20_000), 0.5);
    // What cannot go to a track that was chosen refuses all of it.
    let session = w.studio.doc.as_mut().unwrap();
    session.tracks[new[1]].routing.sends[0].bus = "Room".into();
    w.studio.mark(both.clone())?;
    refused(&mut w, Action::Paste, "does not fit");
    // The same for a single one that is meant for both.
    w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = false;
    choose(&mut w, a, What::Send(0), 0..5_000);
    act(&mut w, Action::Copy(false));
    let session = w.studio.doc.as_mut().unwrap();
    session.tracks[new[1]].routing.sends[0].bus = "Hall".into();
    w.studio.mark(both)?;
    refused(&mut w, Action::Paste, "does not fit");
    // One that only follows in its group is left out, and told of.
    w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = true;
    let before = doc(&w).tracks[b].clone();
    w.studio.mark(tools::Span::over(a..=a, &(20_000..21_000)))?;
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation");
    assert!(w.studio.status.contains("1 track of the group"));
    assert_eq!(doc(&w).tracks[b], before);
    Ok(())
}
#[test]
fn a_basic_folder_gets_no_automation() -> Result<()> {
    let mut w = window(&[])?;
    // One track is in a folder that is in a group with the other one.
    w.studio.rework("", |d, _, _| {
        let at = d.move_to_new_folder(&[0].into(), "F", false, false)?;
        Ok([at].into())
    })?;
    let place = |w: &Window, name: &str| doc(w).tracks.iter().position(|t| t.name == name);
    let folder = place(&w, "F").unwrap();
    let (inside, lead) = (place(&w, "one").unwrap(), place(&w, "two").unwrap());
    let session = w.studio.doc.as_mut().unwrap();
    let mut band = Group::new(1, "Band");
    (band.edit, band.edit_on, band.mix, band.mix_on) = (true, true, false, false);
    session.grouping.groups.push(band);
    for i in [folder, lead] {
        session.tracks[i].props.groups.insert(1);
    }
    let points = [(0, false), (4_000, true)].map(|(frame, mute)| MutePoint { frame, mute });
    session.tracks[lead].mute_points = points.into();
    let bare = (
        doc(&w).tracks[folder].clone(),
        doc(&w).tracks[inside].clone(),
    );
    w.studio.do_lanes(lead, auto_lanes::Do::Only(What::Mute));
    for a in [
        Action::Copy(false),
        Action::Paste,
        Action::Duplicate,
        Command::Repeat(2).into(),
        fill().into(),
        current().into(),
        Action::Copy(true),
        Action::Paste,
        Action::Delete,
    ] {
        choose(&mut w, lead, What::Mute, 0..5_000);
        let what = format!("{:?}", std::mem::discriminant(&a));
        let copies = matches!(a, Action::Copy(false));
        act(&mut w, a);
        assert!(!w.studio.status.starts_with("Error"), "{}", w.studio.status);
        assert!(copies || w.studio.status.contains("1 track of the group"));
        assert_eq!(doc(&w).tracks[folder], bare.0, "{what}");
        assert_eq!(doc(&w).tracks[inside], bare.1, "{what}");
    }
    // One curve that is meant for all of the group.
    let band = |w: &mut Window, on| {
        w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = on;
    };
    band(&mut w, false);
    w.studio.doc.as_mut().unwrap().tracks[lead].mute_points = points.into();
    choose(&mut w, lead, What::Mute, 0..5_000);
    act(&mut w, Action::Copy(false));
    band(&mut w, true);
    for a in [Action::Paste, fill().into(), current().into()] {
        choose(&mut w, lead, What::Mute, 10_000..15_000);
        act(&mut w, a);
        fine(&w, "Pasted automation");
        assert!(w.studio.status.contains("1 track of the group"));
        assert_eq!(doc(&w).tracks[folder], bare.0);
        assert!(!doc(&w).is_muted(inside));
    }
    // Nor with the mouse, in a lane of the volume.
    w.studio.do_lanes(lead, auto_lanes::Do::Only(What::Volume));
    assert!(
        !others(doc(&w), lead, What::Volume, false)
            .0
            .contains(&folder)
    );
    assert_eq!(doc(&w).tracks[folder], bare.0);
    // Chosen by itself it has no lane at all.
    w.studio.do_lanes(lead, auto_lanes::Do::Only(What::Mute));
    w.studio.doc.as_mut().unwrap().tracks[lead].mute_points = points.into();
    choose(&mut w, lead, What::Mute, 0..5_000);
    act(&mut w, Action::Copy(false));
    on_track(&mut w, folder, 0..5_000);
    w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = false;
    refused(&mut w, Action::Paste, "does not have the control");
    Ok(())
}
#[test]
fn what_was_cut_from_a_group_fits_its_place_again() -> Result<()> {
    // The track of the lane has no automation, or the other one, or both have.
    for empty in [Some(0), Some(1), None] {
        let mut w = window(&[(0, What::Volume)])?;
        group(&mut w, 2);
        for i in (0..2).filter(|i| empty != Some(*i)) {
            curve(
                &mut w,
                i,
                &[(0, 1.), (10_000, 0.2 + i as f32 / 4.), (20_000, 0.8)],
            );
        }
        let old = doc(&w).clone();
        choose(&mut w, 0, What::Volume, 5_000..15_000);
        act(&mut w, Action::Copy(true));
        fine(&w, "Cut automation");
        assert_ne!(doc(&w), &old);
        assert_eq!(empty.is_some(), w.studio.status.contains("1 track"));
        act(&mut w, Action::Paste);
        fine(&w, "Pasted automation");
        assert_eq!(empty.is_some(), w.studio.status.contains("1 track"));
        for i in 0..2 {
            for f in (0..48_000).step_by(499) {
                near(level(doc(&w), i, f), level(&old, i, f));
            }
            let none = doc(&w).tracks[i].gain_points.is_empty();
            assert_eq!(none, empty == Some(i));
        }
        // Copies of it behave the same way.
        for a in [Action::Duplicate, Command::Repeat(2).into()] {
            choose(&mut w, 0, What::Volume, 5_000..15_000);
            act(&mut w, a);
            assert!(!w.studio.status.starts_with("Error"), "{}", w.studio.status);
        }
        if empty == Some(0) {
            // A track by itself would get nothing, and is told so.
            choose(&mut w, 0, What::Volume, 5_000..15_000);
            act(&mut w, Action::Copy(false));
            w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = false;
            choose(&mut w, 0, What::Volume, 5_000..15_000);
            refused(&mut w, Action::Paste, "nothing to paste");
        }
    }
    Ok(())
}
#[test]
fn select_all_and_delete_take_points_behind_the_end_too() -> Result<()> {
    for last in [None, Some(u64::MAX)] {
        let mut w = window(&[(0, What::Volume)])?;
        group(&mut w, 2);
        for i in 0..2 {
            curve(&mut w, i, &[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
        }
        choose(&mut w, 0, What::Volume, 0..20_000);
        act(&mut w, Action::Copy(false));
        let end = w.studio.end;
        choose(&mut w, 0, What::Volume, end - 5_000..end);
        act(&mut w, Action::Paste);
        if let Some(last) = last {
            // Only on the one that goes along, at the very last frame.
            let mut all = doc(&w).tracks[1].gain_points.to_vec();
            all.push(GainPoint {
                frame: last,
                gain: 0.1,
                step: false,
            });
            w.studio.doc.as_mut().unwrap().tracks[1].gain_points = all.into();
        }
        choose(&mut w, 0, What::Volume, 0..0);
        w.studio.select_all();
        act(&mut w, Action::Delete);
        fine(&w, "Automation points deleted");
        for i in 0..2 {
            assert!(frames(&w, i).is_empty(), "{last:?} {i}");
            near(level(doc(&w), i, 30_000), 1.);
        }
        assert_eq!(w.studio.end, end);
        // On a track it is the session, as before.
        on_track(&mut w, 0, 0..0);
        w.studio.select_all();
        assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..end);
    }
    Ok(())
}
#[test]
fn a_paste_goes_to_the_cursor_that_is_shown() -> Result<()> {
    for playing in [false, true] {
        for a in [Action::Paste, current().into()] {
            let mut room = super::super::hear::tests::Room::new()?;
            let mut next = room.studio.doc.clone().unwrap();
            next.tracks[0].gain_points = [(0, 0.5), (100, 0.3)]
                .map(|(frame, gain)| GainPoint {
                    frame,
                    gain,
                    step: false,
                })
                .into();
            room.studio.put_curves(next)?;
            room.studio.do_lanes(0, auto_lanes::Do::Only(What::Volume));
            let lane = room.studio.auto_lanes.id(0, What::Volume);
            let span = |r: &Range<u64>| tools::Span::over(0..=0, r).in_lane(lane);
            room.studio.mark(span(&(0..100)))?;
            room.studio.run(Action::Copy(false))?;
            room.studio.mark(span(&(1_000..1_000)))?;
            if playing {
                room.play()?;
                room.step(20);
                assert!(room.studio.playback.is_some());
                assert!(room.studio.cursor > 2_000);
            }
            room.studio.run(a)?;
            // It went where the cursor was when the command came.
            let points = &room.studio.doc.as_ref().unwrap().tracks[0].gain_points;
            let first = points.iter().find(|p| p.frame > 200 && p.gain == 0.5);
            let first = first.unwrap().frame;
            match playing {
                true => assert!(first > 2_000 && first <= room.studio.cursor, "{first}"),
                false => assert_eq!(first, 1_000),
            }
            assert_eq!(room.studio.span.as_ref().unwrap().range().start, first);
        }
    }
    Ok(())
}
/// Two tracks in a group, each with points for a send of its own, and two more in
/// no group. The first ones send to Room and to Hall.
fn sending() -> Result<(Window, [usize; 2], Vec<usize>)> {
    let mut w = window(&[])?;
    w.studio.rewire(mix::Wire::Unsend(1, 0))?;
    w.studio.rewire(mix::Wire::Send(1, "Hall".into()))?;
    let new = copies(&mut w)?;
    let mut old = (0..doc(&w).tracks.len()).filter(|i| !new.contains(i));
    let old = [old.next().unwrap(), old.next().unwrap()];
    let session = w.studio.doc.as_mut().unwrap();
    let mut band = Group::new(1, "Band");
    (band.edit, band.edit_on, band.mix, band.mix_on) = (true, true, false, false);
    session.grouping.groups.push(band);
    for i in old {
        session.tracks[i].props.groups.insert(1);
    }
    send_curve(&mut w, old[0], 1.);
    send_curve(&mut w, old[1], 0.5);
    Ok((w, old, new))
}
#[test]
fn a_chosen_track_without_the_control_refuses_the_paste() -> Result<()> {
    // The lane it was copied from is that of either track.
    for lead in 0..2 {
        for without in 0..2 {
            let (mut w, old, new) = sending()?;
            let what = What::Send(0);
            w.studio.do_lanes(old[lead], auto_lanes::Do::Only(what));
            choose(&mut w, old[lead], what, 0..5_000);
            act(&mut w, Action::Copy(false));
            // The one that is left has what the other row is for.
            let session = w.studio.doc.as_mut().unwrap();
            session.tracks[new[without]].routing.sends.clear();
            let bus = ["Room", "Hall"][lead];
            session.tracks[new[1 - without]].routing.sends[0].bus = bus.into();
            let both = tools::Span::over(new[0]..=new[1], &(20_000..21_000));
            w.studio.mark(both.clone())?;
            refused(&mut w, Action::Paste, "does not fit");
            refused(&mut w, fill(), "does not fit");
            // Neither does a single row skip a track that was chosen.
            w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = false;
            choose(&mut w, old[lead], what, 0..5_000);
            act(&mut w, Action::Copy(false));
            w.studio.mark(both)?;
            refused(&mut w, Action::Paste, "does not fit");
        }
    }
    // One that only goes along in its group is left out.
    let (mut w, old, _) = sending()?;
    let session = w.studio.doc.as_mut().unwrap();
    session.tracks[old[1]].routing.sends.clear();
    let bare = doc(&w).tracks[old[1]].clone();
    w.studio
        .do_lanes(old[0], auto_lanes::Do::Only(What::Send(0)));
    for a in [
        Action::Copy(false),
        Action::Paste,
        Action::Duplicate,
        Command::Repeat(2).into(),
        Action::Copy(true),
        Action::Paste,
    ] {
        choose(&mut w, old[0], What::Send(0), 0..5_000);
        let copies = matches!(a, Action::Copy(false));
        act(&mut w, a);
        assert!(!w.studio.status.starts_with("Error"), "{}", w.studio.status);
        assert!(copies || w.studio.status.contains("1 track of the group"));
        assert_eq!(doc(&w).tracks[old[1]], bare);
    }
    Ok(())
}
#[test]
fn a_paste_does_not_select_the_slot_of_another_track() -> Result<()> {
    let (mut w, old, new) = sending()?;
    let what = What::Send(0);
    // The lane that is copied is empty, and the other one goes to Hall.
    let session = w.studio.doc.as_mut().unwrap();
    session.tracks[old[0]].routing.sends[0].gain_points = Default::default();
    w.studio.do_lanes(old[0], auto_lanes::Do::Only(what));
    choose(&mut w, old[0], what, 0..5_000);
    act(&mut w, Action::Copy(false));
    // In the other group Hall is the second send of the track that follows, and
    // the second one of the first track goes elsewhere and has automation.
    let hall = |points: &[(u64, f32)]| Send {
        bus: "Hall".into(),
        gain: 1.,
        gain_points: points
            .iter()
            .map(|&(frame, gain)| GainPoint {
                frame,
                gain,
                step: false,
            })
            .collect(),
        ..Send::default()
    };
    let mut next = doc(&w).clone();
    let mut band = Group::new(2, "Other");
    (band.edit, band.edit_on, band.mix, band.mix_on) = (true, true, false, false);
    next.grouping.groups.push(band);
    for &i in &new {
        next.tracks[i].props.groups.insert(2);
    }
    let own = [(0, 0.9), (20_000, 0.3), (30_000, 0.6)];
    next.tracks[new[0]].routing.sends = vec![
        Send {
            bus: "Room".into(),
            ..hall(&[])
        },
        Send {
            bus: "Room".into(),
            ..hall(&own)
        },
    ];
    next.tracks[new[1]].routing.sends = vec![
        Send {
            bus: "Room".into(),
            ..hall(&[])
        },
        hall(&[]),
    ];
    w.studio.put_curves(next)?;
    for i in 0..2u8 {
        w.studio
            .do_lanes(new[0], auto_lanes::Do::Only(What::Send(i)));
        w.studio.do_lanes(new[0], auto_lanes::Do::All);
        let before = doc(&w).tracks[new[0]].clone();
        choose(&mut w, new[0], What::Send(i), 18_000..19_000);
        let (lane, span) = (w.studio.chosen_lane(), w.studio.span.clone());
        act(&mut w, Action::Paste);
        fine(&w, "Pasted automation");
        near(
            doc(&w).tracks[new[1]].routing.sends[1].level_at(18_000),
            0.5,
        );
        // Nothing went into this lane, so what is selected there stays.
        assert_eq!((w.studio.chosen_lane(), &w.studio.span), (lane, &span));
        assert_eq!(doc(&w).tracks[new[0]], before);
        act(&mut w, Action::Undo(false));
    }
    // Copies of an empty lane still go on behind each other in it.
    choose(&mut w, old[0], what, 0..5_000);
    act(&mut w, Action::Duplicate);
    fine(&w, "Duplicated automation");
    assert_eq!(
        w.studio.chosen_lane().map(|l| (l.0, l.2)),
        Some((old[0], what))
    );
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 5_000..10_000);
    Ok(())
}
/// Also behind the end of the session, where a lane can have points.
#[test]
fn the_end_of_a_range_in_a_lane_goes_on_with_every_nudge() -> Result<()> {
    let mut w = window(&[(0, What::Volume)])?;
    let end = w.studio.end;
    choose(&mut w, 0, What::Volume, end - 1_000..end);
    let by = nudge::Value::Samples(100);
    for n in 1..=3 {
        w.studio.nudge_range(nudge::What::End, true, by)?;
        let range = w.studio.span.as_ref().unwrap().range();
        assert_eq!(range, end - 1_000..end + n * 100);
    }
    Ok(())
}
#[test]
fn surround_rotation_lanes_are_stereo_only_and_undo_each_drag() -> Result<()> {
    use brotools_engine::{Axis, Surround};
    let mut w = window(&[])?;
    w.studio.doc.as_mut().unwrap().tracks[0].props.surround = Some(Box::new(Surround::default()));
    let before = doc(&w).clone();
    let mut mono = before.tracks[0].clone();
    mono.pan.as_mut().unwrap().right = None;
    for axis in Axis::ALL.into_iter().filter(|a| a.stereo_only()) {
        let what = What::Room(None, axis);
        assert!(what.has_lane(&before.tracks[0]));
        assert!(!what.has_lane(&mono));
        for spot in [0.25, 0.75] {
            w.studio.turn_control(0, what, spot)?;
            w.studio.mix();
        }
        w.studio.rest_mix();
        let pan = doc(&w).tracks[0].props.surround.as_ref().unwrap();
        near(pan.spot(axis), 0.75);
        assert_eq!(pan.spot(Axis::Front), 0.5);
        act(&mut w, Action::Undo(false));
        assert_eq!(doc(&w), &before);
    }
    Ok(())
}
#[test]
fn surround_macro_gestures_settle_all_three_controls_once() -> Result<()> {
    use brotools_engine::{Axis, Surround};
    let mut w = window(&[])?;
    w.studio.doc.as_mut().unwrap().tracks[0].props.surround = Some(Box::default());
    let before = doc(&w).clone();
    let original = before.tracks[0].props.surround.as_deref().unwrap();
    for axes in [
        [Axis::Front, Axis::Depth, Axis::Yaw],
        [Axis::Width, Axis::DepthScale, Axis::HeightScale],
    ] {
        for spot in [0.25, 0.75] {
            for axis in axes {
                w.studio.turn_control(0, What::Room(None, axis), spot)?;
            }
            w.studio.mix();
        }
        w.studio.rest_mix();
        let mut expected: Surround = original.clone();
        for axis in axes {
            expected.set_spot(axis, 0.75);
        }
        assert_eq!(doc(&w).tracks[0].props.surround.as_deref(), Some(&expected));
        act(&mut w, Action::Undo(false));
        assert_eq!(doc(&w), &before);
    }
    Ok(())
}
#[test]
fn a_manual_width_drag_settles_once() -> Result<()> {
    use brotools_engine::{Axis, Surround};
    let mut w = window(&[])?;
    w.studio.doc.as_mut().unwrap().tracks[0].props.surround = Some(Box::new(Surround::default()));
    let before = doc(&w).clone();
    for width in [0.25, 0.75] {
        w.studio
            .turn_control(0, What::Room(None, Axis::Width), width)?;
        w.studio.mix();
    }
    w.studio.rest_mix();
    near(
        doc(&w).tracks[0].props.surround.as_ref().unwrap().width,
        0.75,
    );
    act(&mut w, Action::Undo(false));
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn curves_of_plug_ins_and_of_surround_places_go_where_they_belong() -> Result<()> {
    use brotools_engine::{Axis, Surround, plugins::Insert};
    let mut w = window(&[])?;
    let place = |name| {
        let all = brotools_engine::plugins::spec("verb").unwrap().params;
        u32::try_from(all.iter().position(|p| p.id == name).unwrap()).unwrap()
    };
    let point = |&(frame, gain): &(u64, f32)| GainPoint {
        frame,
        gain,
        step: false,
    };
    let line = |all: &[(u64, f32)]| all.iter().map(point).collect::<std::sync::Arc<[_]>>();
    let curve = line(&[(0, 0.2), (10_000, 0.8), (20_000, 0.4)]);
    let doc_now = w.studio.doc.as_mut().unwrap();
    doc_now.tracks[0].inserts = vec![Insert::new("verb"), Insert::new("verb")];
    doc_now.tracks[0].inserts[1]
        .moves
        .insert("mix".into(), curve.clone());
    // The second copy is in another slot here, and its control is not enabled.
    doc_now.tracks[1].inserts = ["moddelay", "verb", "verb"].map(Insert::new).to_vec();
    for track in &mut doc_now.tracks[..2] {
        track.props.surround = Some(Box::new(Surround::default()));
    }
    let own = doc_now.tracks[0].props.surround.as_mut().unwrap();
    own.set_line(Axis::Depth, curve.clone());
    own.set_line(Axis::Width, curve.clone());
    let first = doc(&w).clone();
    let at = |doc: &Session, i: usize, slot: usize, frame| {
        brotools_engine::level_at((1., &doc.tracks[i].inserts[slot].moves["mix"]), frame)
    };
    let depth = |doc: &Session, i: usize, frame| {
        let own = doc.tracks[i].props.surround.as_ref().unwrap();
        brotools_engine::level_at((1., &own.line(Axis::Depth)), frame)
    };

    let mix = What::Plugin(1, place("mix"));
    w.studio.do_lanes(0, auto_lanes::Do::Only(mix));
    w.frame(vec![]);
    choose(&mut w, 0, mix, 5_000..15_000);
    act(&mut w, Action::Copy(true));
    fine(&w, "Cut automation");
    near(at(doc(&w), 0, 1, 4_000), at(&first, 0, 1, 4_000));
    near(at(doc(&w), 0, 1, 16_000), at(&first, 0, 1, 16_000));
    on_track(&mut w, 1, 30_000..30_500);
    act(&mut w, Action::Paste);
    fine(&w, "Pasted automation");
    let inserts = &doc(&w).tracks[1].inserts;
    assert!(inserts[0].moves.is_empty() && inserts[1].moves.is_empty());
    near(at(doc(&w), 1, 2, 35_000), 0.8);
    // Where nothing was pasted it is as it was: the mix stands at 100 %.
    near(at(doc(&w), 1, 2, 29_999), 1.);
    near(at(doc(&w), 1, 2, 40_000), 1.);
    // One step back for each.
    act(&mut w, Action::Undo(false));
    act(&mut w, Action::Undo(false));
    assert_eq!(doc(&w), &first);

    // No such plug-in, and a control that means something else.
    w.studio.do_lanes(0, auto_lanes::Do::Only(mix));
    w.frame(vec![]);
    on_track(&mut w, 2, 0..500);
    refused(&mut w, Action::Paste, "");
    let room = What::Room(None, Axis::Depth);
    w.studio.do_lanes(0, auto_lanes::Do::Only(room));
    w.frame(vec![]);
    choose(&mut w, 0, room, 5_000..15_000);
    refused(&mut w, current(), "another range or meaning");
    act(&mut w, Action::Copy(false));
    on_track(&mut w, 1, 30_000..30_500);
    act(&mut w, Action::Paste);
    near(depth(doc(&w), 1, 35_000), 0.8);
    let width = What::Room(None, Axis::Width);
    w.studio.do_lanes(0, auto_lanes::Do::Only(width));
    w.frame(vec![]);
    choose(&mut w, 0, width, 5_000..15_000);
    act(&mut w, Action::Copy(false));
    on_track(&mut w, 1, 30_000..30_500);
    act(&mut w, Action::Paste);
    near(
        doc(&w).tracks[1]
            .props
            .surround
            .as_ref()
            .unwrap()
            .now(35_000)
            .width,
        0.8,
    );
    near(depth(doc(&w), 1, 35_000), 0.8);

    // In a group each has the second copy changed, whatever slot it is in.
    w.studio.doc = Some(first.clone());
    let inserts = &mut w.studio.doc.as_mut().unwrap().tracks[1].inserts;
    for insert in &mut inserts[1..] {
        insert.moves.insert("mix".into(), curve.clone());
    }
    group(&mut w, 2);
    w.studio.do_lanes(0, auto_lanes::Do::Only(mix));
    w.frame(vec![]);
    choose(&mut w, 0, mix, 5_000..15_000);
    act(&mut w, Action::Copy(true));
    near(at(doc(&w), 1, 1, 10_000), 0.8);
    near(at(doc(&w), 1, 2, 10_000), 0.55);
    w.studio.paste_target = Some(0);
    act(&mut w, Action::Paste);
    near(at(doc(&w), 1, 1, 10_000), 0.8);
    near(at(doc(&w), 1, 2, 10_000), 0.8);

    // A range of the track takes both along.
    let held = first.copy_automation(0, 5_000..15_000, brotools_engine::Moves::All)?;
    let mut next = first.clone();
    let missing = held.missing(&next.tracks[1]);
    next.paste_automation(&[(1, &held)], 30_000..40_000)?;
    assert!(!missing.plugins && !missing.rooms);
    near(at(&next, 1, 2, 35_000), 0.8);
    near(depth(&next, 1, 35_000), 0.8);
    let missing = held.missing(&next.tracks[2]);
    assert!(missing.plugins && missing.rooms);
    Ok(())
}
