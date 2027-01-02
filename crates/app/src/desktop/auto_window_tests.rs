//! What may be written, on simulated streams and in the window itself.
use super::super::hear::tests::Room;
use super::super::riding::Hand;
use super::super::riding::tests::{change, doc, mode, points, pull, release};
use super::*;
use brotools_engine::{AutomationMode, Group, Pan, PanSide, Send, Track};
use tools::tests::Window;

const VOLUME: Part = Part::Output;

#[track_caller]
fn near(is: f32, wanted: f32) {
    assert!((is - wanted).abs() < 0.01, "{is} instead of {wanted}");
}
fn only(off: &[Type]) -> Writing {
    let all = off.iter();
    all.fold(Writing::default(), |w, &one| w.turned(one, false))
}
fn suspended() -> Writing {
    Writing {
        suspended: true,
        ..Default::default()
    }
}
fn shown(room: &Room, i: usize) -> f32 {
    room.studio.riding.fader(doc(room), i, room.studio.cursor)
}
fn steps(room: &Room) -> usize {
    room.studio.history.done()
}
type Set = fn(&mut Studio, bool);
/// Ways to bar the volume of the first track, and to let it be again.
fn bars() -> [(&'static str, Set); 3] {
    [
        ("enable", |s, on| {
            s.set_writing(if on { only(&[Type::Volume]) } else { only(&[]) })
        }),
        ("suspend", |s, on| {
            s.set_writing(if on { suspended() } else { only(&[]) })
        }),
        ("safe", |s, on| s.set_safe(0, VOLUME, on).unwrap()),
    ]
}

#[test]
fn capture_all_can_remember_read_but_normal_punch_cannot_write_it() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Read);
    room.studio
        .recall_automation(Recall::Capture, egui::Modifiers::ALT);
    assert!(room.studio.riding.memory.captured());
    let before = doc(&room).tracks[0].clone();
    room.studio
        .recall_automation(Recall::PunchCapture, egui::Modifiers::NONE);
    assert_eq!(doc(&room).tracks[0], before);
    mode(&mut room, 0, AutomationMode::Touch);
    room.studio
        .recall_automation(Recall::Preview, egui::Modifiers::NONE);
    pull(&mut room, 0, 0.5);
    release(&mut room);
    near(shown(&room, 0), 0.5);
    room.studio
        .recall_automation(Recall::PunchCapture, egui::Modifiers::NONE);
    near(shown(&room, 0), 1.);
    Ok(())
}
#[test]
fn barring_a_control_cancels_audition_and_blocks_recall() -> Result<()> {
    for (_, bar) in bars() {
        let mut room = Room::new()?;
        mode(&mut room, 0, AutomationMode::Latch);
        let none = egui::Modifiers::NONE;
        room.studio.recall_automation(Recall::Preview, none);
        pull(&mut room, 0, 0.5);
        release(&mut room);
        room.studio.recall_automation(Recall::Capture, none);
        bar(&mut room.studio, true);
        room.studio.recall_automation(Recall::PunchCapture, none);
        assert!(!room.studio.riding.memory.previewed());
        bar(&mut room.studio, false);
        near(shown(&room, 0), 1.);
    }
    Ok(())
}
#[test]
fn preview_write_to_only_affects_isolated_controls() -> Result<()> {
    for to in [To::All, To::End, To::Start, To::Punch, To::Next] {
        let mut room = Room::new()?;
        mode(&mut room, 0, AutomationMode::Touch);
        mode(&mut room, 1, AutomationMode::Latch);
        let before = doc(&room).clone();
        room.studio.cursor = 1000;
        room.studio
            .recall_automation(Recall::Preview, egui::Modifiers::NONE);
        pull(&mut room, 0, 0.5);
        release(&mut room);
        pull(&mut room, 1, 0.25);
        release(&mut room);
        room.studio.answer(1, tracks::Ask::ReleasePreview);
        near(shown(&room, 1), 1.);
        near(shown(&room, 0), 0.5);
        room.studio.cursor = 3000;
        room.studio.write_to(to, false);
        assert!(room.studio.riding.memory.auditioning());
        assert_eq!(doc(&room).tracks[1], before.tracks[1]);
        let track = &doc(&room).tracks[0];
        for at in [500, 2000, 3500] {
            let writes = match to {
                To::Start => at < 3000,
                To::End => at >= 3000,
                To::All => true,
                To::Punch => (1000..3000).contains(&at),
                To::Next => false,
            };
            near(track.level_at(at), if writes { 0.5 } else { 1. });
        }
        if to != To::Next {
            room.studio.run(Action::Undo(false))?;
        }
        assert_eq!(doc(&room), &before);
    }
    Ok(())
}
#[test]
fn preview_keeps_the_session_until_punch() -> Result<()> {
    let none = egui::Modifiers::NONE;
    for primed in [false, true] {
        let mut room = Room::new()?;
        mode(&mut room, 0, AutomationMode::Touch);
        let before = doc(&room).clone();
        let undo = steps(&room);
        room.studio.recall_automation(Recall::Preview, none);
        pull(&mut room, 0, 0.5);
        release(&mut room);
        near(shown(&room, 0), 0.5);
        room.studio.recall_automation(Recall::Capture, none);
        pull(&mut room, 0, 0.25);
        release(&mut room);
        near(shown(&room, 0), 0.25);
        room.studio
            .recall_automation(Recall::Preview, egui::Modifiers::COMMAND);
        near(shown(&room, 0), 1.);
        room.studio.recall_automation(Recall::PunchCapture, none);
        near(shown(&room, 0), 0.5);
        assert_eq!(doc(&room), &before);
        assert_eq!(steps(&room), undo);
        if primed {
            room.studio.recall_automation(Recall::Preview, none);
            room.studio.recall_automation(Recall::PunchCapture, none);
        }
        room.play()?;
        room.step(10);
        room.studio.meters.clear();
        room.step(5);
        let [start, end] = room.level(0);
        assert!(
            (shown(&room, 0) - 0.5).abs() < 0.01,
            "primed={primed} previewed={} input={start:?} output={end:?}",
            room.studio.riding.memory.previewed()
        );
        let staged = room.studio.riding.staged(doc(&room));
        near(staged.tracks[0].level_at(room.studio.cursor), 0.5);
        assert!(
            (end[0] / start[0] - 0.5).abs() < 0.01,
            "primed={primed} input={start:?} output={end:?}"
        );

        if !primed {
            assert_eq!(doc(&room), &before);
            assert!(!room.studio.riding.writes_now(|_| true));
            room.studio.recall_automation(Recall::PunchPreview, none);
        }
        room.step(20);
        let last = room.studio.cursor;
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        assert_eq!(track.props.automation.mode, AutomationMode::Latch);
        near(track.level_at(last - 512), 0.5);
        near(track.level_at(128), if primed { 0.5 } else { 1. });
        room.studio.run(Action::Undo(false))?;
        assert_eq!(
            doc(&room).tracks[0].gain_points,
            before.tracks[0].gain_points
        );
    }
    Ok(())
}
#[test]
fn a_held_fader_is_written_only_until_it_is_barred() -> Result<()> {
    for (name, bar) in bars() {
        for how in [AutomationMode::Touch, AutomationMode::Latch] {
            let mut room = Room::new()?;
            mode(&mut room, 0, how);
            room.play()?;
            room.step(10);
            pull(&mut room, 0, 0.25);
            room.step(20);
            assert!(room.studio.riding.writes_now(|w| w == What::Volume));
            bar(&mut room.studio, true);
            let to = room.studio.cursor;
            assert!(!room.studio.riding.writes_now(|_| true), "{name}");
            // The hand is still there, and what it does is not written.
            room.step(60);
            let kept = doc(&room).clone();
            near(shown(&room, 0), 1.);
            room.studio.answer(0, tracks::Ask::Touch(What::Volume));
            pull(&mut room, 0, 0.5);
            room.step(20);
            assert_eq!(doc(&room), &kept, "{name}");
            assert!(room.studio.status.contains("follows its volume"), "{name}");
            let track = &kept.tracks[0];
            near(track.level_at(to - 256), 0.25);
            near(track.level_at(to + 14_000), 1.);
            // It can be taken up again in the same pass.
            bar(&mut room.studio, false);
            pull(&mut room, 0, 0.5);
            room.step(20);
            near(shown(&room, 0), 0.5);
            release(&mut room);
            room.studio.run(Action::Stop)?;
            near(doc(&room).tracks[0].level_at(to - 256), 0.25);
            let own = &doc(&room).tracks[0].props.automation;
            assert!(own.mode == how && !own.safe);
        }
    }
    Ok(())
}
#[test]
fn write_mode_leaves_out_what_is_barred_and_goes_on_with_the_rest() -> Result<()> {
    for (name, bar) in bars() {
        let mut room = Room::new()?;
        let line = points(&[(0, 1., false), (48_000, 0.5, false)]);
        change(&mut room, |doc| {
            doc.tracks[0].gain_points = line.clone();
            doc.tracks[0].mute_points = vec![brotools_engine::MutePoint {
                frame: 0,
                mute: false,
            }]
            .into();
        })?;
        mode(&mut room, 0, AutomationMode::Write);
        bar(&mut room.studio, true);
        room.play()?;
        room.step(40);
        assert_eq!(doc(&room).tracks[0].gain_points, line, "{name}");
        near(
            shown(&room, 0),
            doc(&room).tracks[0].level_at(room.studio.cursor),
        );
        // Let in, it is written from here on.
        let from = room.studio.cursor;
        bar(&mut room.studio, false);
        room.step(20);
        pull(&mut room, 0, 0.1);
        room.step(20);
        let to = room.studio.cursor;
        bar(&mut room.studio, true);
        room.step(40);
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        near(
            track.level_at(from - 512),
            1. - (from as f32 - 512.) / 96_000.,
        );
        near(track.level_at(to - 512), 0.1);
        near(track.level_at(47_000), 0.51);
        // The pass has written it, so another one does not erase that.
        assert_eq!(track.props.automation.mode, AutomationMode::Touch, "{name}");
    }
    Ok(())
}
#[test]
fn a_track_that_is_all_barred_waits_in_write_mode() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Write);
    room.studio.set_writing(suspended());
    assert!(!room.studio.writes_next());
    let (before, done) = (doc(&room).clone(), steps(&room));
    room.play()?;
    room.step(20);
    room.studio.run(Action::Stop)?;
    assert_eq!((doc(&room), steps(&room)), (&before, done));
    // Safe is about the output, and the sends are written still.
    room.studio.set_writing(Default::default());
    room.studio.set_safe(0, VOLUME, true)?;
    assert!(!room.studio.writes_next());
    change(&mut room, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[0].routing.sends = vec![Send {
            bus: "Verb".into(),
            gain: 0.5,
            ..Default::default()
        }];
    })?;
    assert!(room.studio.writes_next());
    room.play()?;
    room.step(20);
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(track.gain_points.is_empty() && track.mute_points.is_empty());
    assert_eq!(track.props.automation.mode, AutomationMode::Touch);
    Ok(())
}
#[test]
fn object_writes_obey_their_own_enable() -> Result<()> {
    use brotools_engine::{Axis, Surround};
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        let mut pan = Surround::default();
        pan.keep(Axis::Object, 0, 0.);
        pan.keep(Axis::Object, 60_000, 1.);
        doc.tracks[0].props.surround = Some(Box::new(pan));
    })?;
    mode(&mut room, 0, AutomationMode::Latch);
    let what = What::Room(None, Axis::Object);
    let line = |room: &Room| {
        doc(room).tracks[0]
            .props
            .surround
            .as_ref()
            .unwrap()
            .line(Axis::Object)
    };
    let before = line(&room);
    for disabled in [true, false] {
        room.studio
            .set_writing(only(&[if disabled { Type::Object } else { Type::Pan }]));
        room.play()?;
        room.step(5);
        room.studio.turn_control(0, what, 1.)?;
        room.studio.mix();
        release(&mut room);
        room.step(10);
        room.studio.run(Action::Stop)?;
        if disabled {
            assert_eq!(line(&room), before);
        } else {
            let written = line(&room);
            assert_ne!(written, before);
            assert!(written.iter().all(|p| p.step));
            room.studio.run(Action::Undo(false))?;
            assert_eq!(line(&room), before);
        }
    }
    Ok(())
}
#[test]
fn each_type_and_each_part_is_barred_by_itself() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room, |doc| {
        let pan = Some(Pan {
            left: 0.,
            right: None,
            center: 0.,
        });
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[0].pan = pan;
        doc.tracks[0].props.automation.mode = AutomationMode::Latch;
        let send = Send {
            bus: "Verb".into(),
            gain: 0.5,
            pan,
            ..Default::default()
        };
        doc.tracks[0].routing.sends = vec![send.clone(), send];
    })?;
    let left = PanSide::Left;
    let all = [
        (What::Volume, Type::Volume, VOLUME),
        (What::Pan(left), Type::Pan, VOLUME),
        (What::Mute, Type::Mute, VOLUME),
        (What::Send(0), Type::SendLevel, Part::Send(0)),
        (What::SendPan(0, left), Type::SendPan, Part::Send(0)),
        (What::SendMute(0), Type::SendMute, Part::Send(0)),
        (What::Send(1), Type::SendLevel, Part::Send(1)),
    ];
    for (_, one, own) in all {
        room.studio.set_writing(only(&[one]));
        let bar = |what| room.studio.riding.bar(doc(&room), 0, what);
        for (what, other, _) in all {
            let wanted = (other == one).then_some(Bar::Disabled);
            assert_eq!(bar(what), wanted, "{what:?} without {one:?}");
        }
        room.studio.set_writing(Default::default());
        room.studio.set_safe(0, own, true)?;
        let bar = |what| room.studio.riding.bar(doc(&room), 0, what);
        for (what, _, part) in all {
            let wanted = (part == own).then_some(Bar::Safe);
            assert_eq!(bar(what), wanted, "{what:?} with {own:?}");
        }
        room.studio.set_safe(0, own, false)?;
    }
    Ok(())
}
#[test]
fn a_safe_member_stays_while_its_group_is_written() -> Result<()> {
    let mut room = Room::new()?;
    let line = points(&[(0, 0.5, false)]);
    change(&mut room, |doc| {
        doc.grouping.groups.push(Group::new(1, "Band"));
        for track in &mut doc.tracks {
            track.props.groups.insert(1);
            track.props.automation.mode = AutomationMode::Touch;
        }
        doc.tracks[1].gain_points = line.clone();
    })?;
    room.studio.set_safe(1, VOLUME, true)?;
    room.studio.set_safe(2, VOLUME, true)?;
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.5);
    room.step(20);
    // It says why one of them stays.
    assert!(room.studio.status.contains("Automation Safe"));
    release(&mut room);
    room.step(4);
    room.studio.run(Action::Stop)?;
    let tracks = &doc(&room).tracks;
    assert!(!tracks[0].gain_points.is_empty());
    assert_eq!(tracks[1].gain_points, line);
    // One without automation is simply moved, as in read mode.
    assert!(tracks[2].gain_points.is_empty());
    near(tracks[2].gain, 0.5);
    // One that is safe itself moves none of them if it cannot move.
    let before = doc(&room).clone();
    pull(&mut room, 1, 0.1);
    assert_eq!(doc(&room), &before);
    Ok(())
}
#[test]
fn a_loop_goes_round_without_what_is_barred() -> Result<()> {
    for (name, bar) in bars() {
        let mut room = Room::new()?;
        mode(&mut room, 0, AutomationMode::Write);
        room.studio.cycle.recall(Some(8_000..40_000));
        room.play()?;
        room.step(10);
        pull(&mut room, 0, 0.25);
        room.step(10);
        let to = room.studio.cursor;
        bar(&mut room.studio, true);
        for _ in 0..200 {
            room.step(1);
        }
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        near(track.level_at(to - 512), 0.25);
        near(track.level_at(39_900), 1.);
        assert_eq!(track.props.automation.mode, AutomationMode::Touch, "{name}");
    }
    Ok(())
}
#[test]
fn undo_takes_back_safe_and_then_what_was_written_before_it() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Latch);
    let done = steps(&room);
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.25);
    room.step(20);
    room.studio.set_safe(0, VOLUME, true)?;
    assert_eq!(steps(&room), done + 2);
    let written = doc(&room).tracks[0].gain_points.clone();
    assert!(!written.is_empty());
    room.step(5);
    // It is heard as before, so the session plays on.
    room.studio.run(Action::Undo(false))?;
    assert!(room.studio.playback.is_some());
    let track = &doc(&room).tracks[0];
    assert!(!track.is_safe(VOLUME));
    assert_eq!(track.gain_points, written);
    room.studio.run(Action::Undo(true))?;
    assert!(doc(&room).tracks[0].is_safe(VOLUME));
    room.studio.run(Action::Undo(false))?;
    room.studio.run(Action::Undo(false))?;
    assert!(doc(&room).tracks[0].gain_points.is_empty());
    assert_eq!(steps(&room), done);
    // What is safe already makes no step.
    room.studio.set_safe(0, VOLUME, false)?;
    assert_eq!(steps(&room), done);
    Ok(())
}
#[test]
fn an_undo_after_suspend_takes_the_pass_back() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Write);
    let before = doc(&room).clone();
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.25);
    room.step(20);
    room.studio.set_writing(suspended());
    room.step(5);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room), &before);
    // The switches of the window are no edits.
    assert_eq!(room.studio.riding.writing, suspended());
    room.studio.run(Action::Stop)?;
    assert_eq!(doc(&room), &before);
    Ok(())
}
#[test]
fn a_desk_writes_no_more_than_the_screen() -> Result<()> {
    for (name, bar) in bars() {
        let mut room = Room::new()?;
        change(&mut room, |doc| {
            doc.tracks[0].gain_points = points(&[(0, 1., false)]);
        })?;
        mode(&mut room, 0, AutomationMode::Touch);
        room.play()?;
        room.step(10);
        room.studio.riding.hand = Hand::Desk(0, 0);
        pull(&mut room, 0, 0.25);
        room.step(10);
        assert!(room.studio.riding.writes_now(|_| true));
        bar(&mut room.studio, true);
        let kept = doc(&room).tracks[0].clone();
        pull(&mut room, 0, 0.5);
        room.step(60);
        assert!(!room.studio.riding.writes_now(|_| true), "{name}");
        assert_eq!(doc(&room).tracks[0].gain_points, kept.gain_points, "{name}");
        near(shown(&room, 0), 1.);
        room.studio.riding.hand = Hand::Window;
    }
    Ok(())
}
#[test]
fn a_mute_is_pressed_without_being_written() -> Result<()> {
    for (off, part) in [(vec![Type::Mute], None), (vec![], Some(VOLUME))] {
        let mut room = Room::new()?;
        mode(&mut room, 0, AutomationMode::Latch);
        room.studio.set_writing(only(&off));
        if let Some(part) = part {
            room.studio.set_safe(0, part, true)?;
        }
        room.play()?;
        room.step(10);
        room.studio.press_mutes(true, |d| d.set_mute(0, true))?;
        room.step(10);
        let track = &doc(&room).tracks[0];
        assert!(track.mute && track.mute_points.is_empty());
        // One that moves stays as it is.
        change(&mut room, |doc| {
            doc.tracks[0].mute_points = vec![brotools_engine::MutePoint {
                frame: 0,
                mute: false,
            }]
            .into();
        })?;
        let before = doc(&room).clone();
        room.studio.press_mutes(true, |d| d.set_mute(0, true))?;
        assert_eq!(doc(&room), &before);
    }
    Ok(())
}
#[test]
fn another_session_begins_with_all_of_it_on() -> Result<()> {
    let mut room = Room::new()?;
    room.studio.set_writing(suspended());
    room.studio.run(Action::Open(room.studio.path.clone()))?;
    assert_eq!(room.studio.riding.writing, Writing::default());
    Ok(())
}
#[test]
fn a_dialog_ends_a_write_pass_that_was_suspended() -> Result<()> {
    let mut room = Room::new()?;
    mode(&mut room, 0, AutomationMode::Write);
    room.play()?;
    room.step(20);
    room.studio.set_writing(suspended());
    room.step(5);
    room.studio.rest_rides();
    let own = &doc(&room).tracks[0].props.automation;
    assert_eq!(own.mode, AutomationMode::Touch);
    Ok(())
}

/// The window alone, in place of the whole screen.
fn click(window: &mut Window, at: egui::Pos2, modifiers: egui::Modifiers) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    let moved = egui::Event::PointerMoved(at);
    for events in [vec![moved], vec![button(true)], vec![button(false)]] {
        window.time += 0.4;
        let input = egui::RawInput {
            modifiers,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
            time: Some(window.time),
            events,
            ..Default::default()
        };
        let studio = &mut window.studio;
        let _ = window.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let (all, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
                    let now = studio.riding.writing;
                    let next = face(ui, all, now, [false; Type::ALL.len()]);
                    if let Some((act, keys)) = recall_buttons(ui, all, &studio.riding.memory) {
                        studio.recall_automation(act, keys);
                    }
                    if let Some(manual) = join_button(ui, all, studio.riding.auto_join) {
                        studio.auto_join(manual);
                    }
                    if next != now {
                        studio.set_writing(next);
                    }
                });
        });
    }
}
#[test]
fn the_buttons_turn_what_they_name() -> Result<()> {
    let mut window = Window::new()?;
    window.ctx = egui::Context::default();
    let none = egui::Modifiers::NONE;
    for (one, [x, y, wide], ..) in Type::ALL {
        let at = egui::pos2(x + wide / 2., y + 8.);
        click(&mut window, at, none);
        assert_eq!(window.studio.riding.writing, only(&[one]));
        click(&mut window, at, none);
        assert_eq!(window.studio.riding.writing, Writing::default());
        // With Alt the others go along.
        click(&mut window, at, egui::Modifiers::ALT);
        assert_eq!(window.studio.riding.writing.off, [true; Type::ALL.len()]);
        click(&mut window, at, egui::Modifiers::ALT);
        assert_eq!(window.studio.riding.writing, Writing::default());
    }
    let suspend = egui::pos2(50., 16.);
    click(&mut window, suspend, none);
    assert_eq!(window.studio.riding.writing, suspended());
    let join = egui::pos2(40., 266.);
    click(&mut window, join, none);
    assert!(window.studio.riding.auto_join);
    click(&mut window, join, egui::Modifiers::COMMAND);
    assert!(window.studio.riding.auto_join);
    assert!(window.studio.status.contains("previous Latch"));
    click(&mut window, join, none);
    assert!(!window.studio.riding.auto_join);
    let preview = egui::pos2(40., 306.);
    click(&mut window, preview, none);
    assert!(window.studio.riding.memory.enabled);
    click(&mut window, preview, egui::Modifiers::COMMAND);
    assert!(window.studio.riding.memory.suspended);
    click(&mut window, preview, none);
    assert!(!window.studio.riding.memory.enabled);
    for y in [160., 180., 220., 240., 286.] {
        click(&mut window, egui::pos2(40., y), none);
        assert_eq!(window.studio.riding.writing, suspended());
    }
    click(&mut window, suspend, none);
    assert_eq!(window.studio.riding.writing, Writing::default());
    Ok(())
}

#[test]
fn trim_write_to_extends_the_factor_over_the_original_curve_exactly_once() -> Result<()> {
    use riding::to::To;
    for policy in [usual::Coalesce::Pass, usual::Coalesce::Manual] {
        let mut room = Room::new()?;
        room.studio.preferences.usual.coalesce = policy;
        room.studio.follow_usual();
        let ramp = points(&[(0, 1., false), (40_000, 0.5, false), (48_000, 0.8, false)]);
        change(&mut room, |doc| {
            let track = &mut doc.tracks[0];
            track.gain_points = ramp.clone();
            if policy == usual::Coalesce::Manual {
                track.set_trim_points(points(&[(0, 1., false), (40_000, 1., false)]));
            }
        })?;
        let old = doc(&room).tracks[0].clone();
        mode(&mut room, 0, AutomationMode::Latch);
        room.studio.set_trim(0, true)?;
        let step = steps(&room);
        room.play()?;
        room.step(10);
        let punched = room.studio.cursor;
        pull(&mut room, 0, 0.75);
        release(&mut room);
        room.step(12);
        pull(&mut room, 0, 0.5);
        release(&mut room);
        room.step(6);
        room.studio.write_to(To::Punch, false);
        near(doc(&room).tracks[0].level_at(0), old.level_at(0));
        near(
            doc(&room).tracks[0].level_at(punched + 1_000),
            0.5 * old.level_at(punched + 1_000),
        );
        room.step(4);
        room.studio.write_to(To::Start, false);
        near(doc(&room).tracks[0].level_at(0), 0.5);
        assert!(room.studio.riding.writes_now(|w| w == What::Volume));
        room.step(4);
        room.studio.write_to(To::Next, false);
        assert!(!room.studio.riding.writes_now(|w| w == What::Volume));
        room.studio.run(Action::Stop)?;
        let track = &doc(&room).tracks[0];
        for frame in [0, 512, punched + 1_000, 20_000, 39_999, 40_000, 46_000] {
            let factor = if frame < 40_000 { 0.5 } else { 1. };
            near(track.level_at(frame), old.level_at(frame) * factor);
        }
        assert_eq!(track.has_trim(), policy == usual::Coalesce::Manual);
        if track.has_trim() {
            assert_eq!(track.gain_points, ramp);
        }
        assert_eq!(steps(&room), step + 1);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&room).tracks[0].gain_points, ramp);
    }
    Ok(())
}
#[test]
fn direct_trim_rejects_invalid_values_and_respects_open_ranges() -> Result<()> {
    use brotools_engine::lay_trim;
    let mut track = Track::auxiliary("Trim".into());
    let empty = points(&[]);
    track.set_trim_points(lay_trim(&empty, (10..30, false), 0.5)?);
    near(track.trim_at(0), 1.);
    near(track.trim_at(15), 0.5);
    near(track.trim_at(31), 1.);
    let old = points(&[(0, 1., false), (100, 0.75, false)]);
    track.set_trim_points(lay_trim(&old, (10..30, true), 0.5)?);
    for at in [10, 20, 30, 100, 1000] {
        near(track.trim_at(at), 0.5);
    }
    assert!(lay_trim(&empty, (5..5, false), 0.5).is_err());
    for value in [f32::NAN, -0.1, f32::INFINITY] {
        assert!(lay_trim(&empty, (0..8, true), value).is_err());
        assert!(lay_trim(&points(&[(0, value, false)]), (0..8, true), 1.).is_err());
    }
    Ok(())
}
#[test]
fn trim_write_all_on_stop_stays_within_the_selection() -> Result<()> {
    use riding::to::To;
    let mut room = Room::new()?;
    let ramp = points(&[(0, 1., false), (48_000, 0.5, false)]);
    change(&mut room, |doc| doc.tracks[0].gain_points = ramp.clone())?;
    let old = doc(&room).tracks[0].clone();
    mode(&mut room, 0, AutomationMode::Latch);
    room.studio.set_trim(0, true)?;
    room.studio.riding.on_stop = Some((To::All, false));
    room.play()?;
    room.step(12);
    pull(&mut room, 0, 0.75);
    release(&mut room);
    room.step(10);
    let range = 1000..35000;
    room.studio.mark(tools::Span::over(0..=0, &range))?;
    room.studio.run(Action::Stop)?;
    let track = &doc(&room).tracks[0];
    assert!(!track.has_trim());
    for frame in [0, 999, 1_000, 20_000, 34_999, 35_000, 45_000] {
        let by = if range.contains(&frame) { 0.75 } else { 1. };
        near(track.level_at(frame), old.level_at(frame) * by);
    }
    assert_eq!(room.studio.riding.on_stop, None);
    Ok(())
}
#[test]
fn what_is_written_goes_on_to_the_start_and_the_next_point_and_over_a_selection() -> Result<()> {
    use riding::to::{Shot, To, Which};
    let mut room = Room::new()?;
    let ramp = points(&[(0, 1., false), (40_000, 0.5, false), (48_000, 0.8, false)]);
    let pan = |at| Pan {
        left: at,
        right: None,
        center: 0.,
    };
    change(&mut room, |doc| {
        let track = &mut doc.tracks[0];
        track.gain_points = ramp.clone();
        track.pan = Some(pan(-0.5));
        track.pan_points = [(0, -0.5), (48_000, 0.5)]
            .map(|(frame, left)| brotools_engine::PanPoint {
                frame,
                left,
                right: None,
                step: false,
            })
            .into();
    })?;
    let first = doc(&room).clone();
    mode(&mut room, 0, AutomationMode::Latch);
    let done = steps(&room);
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.25);
    release(&mut room);
    room.step(20);
    // It goes on being written after the one, and no longer after the other.
    // What was written ahead of a selection stays.
    let punched = room.studio.cursor - 4_000;
    let late = punched + 2_000..47_000;
    room.studio.mark(tools::Span::over(0..=0, &late))?;
    room.studio.write_to(To::Start, false);
    near(doc(&room).tracks[0].level_at(punched), 0.25);
    near(doc(&room).tracks[0].level_at(0), 1.);
    room.studio.span = None;
    room.studio.write_to(To::Start, false);
    near(doc(&room).tracks[0].level_at(0), 0.25);
    assert!(room.studio.riding.writes_now(|w| w == What::Volume));
    room.step(10);
    room.studio.write_to(To::Next, false);
    assert!(!room.studio.riding.writes_now(|_| true));
    let at = room.studio.cursor;
    assert!(at < 39_000, "{at}");
    room.step(4);
    near(shown(&room, 0), 0.25);
    room.studio.run(Action::Stop)?;
    let track = doc(&room).tracks[0].clone();
    for frame in (0..40_000).step_by(999) {
        near(track.level_at(frame), 0.25);
    }
    for frame in [40_000, 44_000, 48_000, 60_000] {
        near(track.level_at(frame), first.tracks[0].level_at(frame));
    }
    assert_eq!(track.pan_points, first.tracks[0].pan_points);
    assert_eq!(steps(&room), done + 1);
    room.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&room).tracks[0].gain_points, ramp);
    // Once a pass is over, from where it ends on.
    room.studio.riding.on_stop = Some((To::End, false));
    room.play()?;
    room.step(10);
    pull(&mut room, 0, 0.3);
    release(&mut room);
    room.step(10);
    room.studio.run(Action::Stop)?;
    near(
        doc(&room).tracks[0].level_at(100),
        first.tracks[0].level_at(100),
    );
    near(doc(&room).tracks[0].level_at(60_000), 0.3);
    assert_eq!(room.studio.riding.on_stop, None);
    room.studio.run(Action::Undo(false))?;

    let read = |room: &Room| -> Result<Track> {
        let mut doc = doc(room).clone();
        doc.set_automation(0, AutomationMode::Read, 0)?;
        Ok(doc.tracks[0].clone())
    };
    // While its automation is off the controls can be set to what is to be there.
    mode(&mut room, 0, AutomationMode::Off);
    let mut next = doc(&room).tracks[0].clone();
    next.gain = 0.1;
    room.studio.answer(0, tracks::Ask::Mix(Box::new(next)));
    room.studio.commit_pending_mix();
    let range = 10_000..20_000;
    room.studio.mark(tools::Span::over(0..=0, &range))?;
    room.studio.set_writing(only(&[Type::Pan]));
    room.studio.snapshot(Shot::Write, Which::Enabled);
    assert!(
        room.studio.status.contains("1 control left"),
        "{}",
        room.studio.status
    );
    room.studio.set_writing(only(&[]));
    let heard = read(&room)?;
    for frame in (0..60_000).step_by(499) {
        let old = first.tracks[0].level_at(frame);
        near(
            heard.level_at(frame),
            if range.contains(&frame) { 0.1 } else { old },
        );
    }
    assert_eq!(heard.pan_points, first.tracks[0].pan_points);
    room.studio.run(Action::Undo(false))?;
    change(&mut room, |doc| {
        doc.tracks[0].mute_points = vec![brotools_engine::MutePoint {
            frame: 14000,
            mute: true,
        }]
        .into();
        doc.tracks[0].set_place(pan(0.2));
    })?;
    let old = doc(&room).clone();
    room.studio.mark(tools::Span::over(0..=0, &range))?;
    room.studio.snapshot(Shot::Trim, Which::Enabled);
    let heard = read(&room)?;
    assert_eq!(heard.mute_points, old.tracks[0].mute_points);
    let source = |frame| first.tracks[0].place_at(frame).unwrap().left;
    let delta = 0.2 - source(range.start);
    for frame in [9999, 10000, 13500, 19999, 20000] {
        near(
            heard.place_at(frame).unwrap().left,
            source(frame) + if range.contains(&frame) { delta } else { 0. },
        );
    }
    let scale = 0.1 / first.tracks[0].level_at(range.start);
    for frame in [9999, 10000, 13500, 19999, 20000, 21000] {
        let original = first.tracks[0].level_at(frame);
        near(
            heard.level_at(frame),
            if range.contains(&frame) {
                original * scale
            } else {
                original
            },
        );
    }
    room.studio.run(Action::Undo(false))?;
    room.studio.snapshot(Shot::Glide, Which::Enabled);
    let heard = read(&room)?;
    near(heard.level_at(10_000), first.tracks[0].level_at(10_000));
    near(heard.level_at(20_000), 0.1);
    // It stays there up to the next point.
    near(heard.level_at(39_999), 0.1);
    near(heard.level_at(40_000), 0.5);
    room.studio.run(Action::Undo(false))?;
    change(&mut room, |doc| {
        doc.tracks[1].gain_points = points(&[(0, 0., false)]);
        doc.set_automation(1, AutomationMode::Off, 0).unwrap();
        doc.tracks[1].set_level(0.5);
    })?;
    room.studio.mark(tools::Span::over(0..=1, &range))?;
    let before = doc(&room).clone();
    room.studio.snapshot(Shot::Trim, Which::Enabled);
    assert!(
        room.studio.status.contains("silence"),
        "{}",
        room.studio.status
    );
    assert_eq!(doc(&room), &before);
    Ok(())
}
