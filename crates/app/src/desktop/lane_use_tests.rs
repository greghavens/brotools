//! The lane in use, and the track, through edits made elsewhere.
use super::*;
use edits::Command;
use mix::Wire;

type Edit = fn(&mut Studio) -> Result<()>;
/// Edits that leave the first track and its lanes where they are, or move them.
const EDITS: [(&str, Edit); 22] = [
    ("insert", |s| s.rewire(Wire::Insert(0, "trim"))),
    ("insert elsewhere", |s| s.rewire(Wire::Insert(1, "trim"))),
    ("new bus", |s| s.rewire(Wire::Bus(0))),
    ("send", |s| {
        s.rewire(Wire::Bus(1))?;
        s.rewire(Wire::Send(0, "Aux 1".into()))?;
        s.rewire(Wire::Unsend(0, 0))
    }),
    ("output", |s| {
        s.rewire(Wire::Bus(1))?;
        s.rewire(Wire::Output(0, Some("Aux 1".into())))
    }),
    ("name", |s| {
        s.arrange("Renamed", |d| {
            d.rename_tracks(&[(0, "Voice".into())].into())
        })
    }),
    ("name with a new graph", |s| {
        s.rework("Renamed", |d, _, _| {
            d.rename_tracks(&[(0, "Voice".into())].into())?;
            Ok([0].into())
        })
    }),
    ("color", |s| {
        s.run(Command::Color(edits::Paint::Tracks, Some([1, 2, 3])).into())
    }),
    ("group", |s| {
        s.arrange("Grouped", |d| {
            d.put_group(Group::new(1, "Band"), &[0, 1].into(), None, true)
                .map(|_| ())
        })
    }),
    ("inactive", |s| {
        s.rework("Made inactive", |d, _, _| {
            d.set_active(&[1].into(), false)?;
            Ok([1].into())
        })
    }),
    ("tempo", |s| {
        s.add_midi(None)?;
        let mut next = s.doc.clone().unwrap();
        next.set_tempo(0, Some(400_000))?;
        let before = s.doc.clone().unwrap();
        s.refresh(next, s.path.clone(), s.pool.clone())?;
        s.history.record(before);
        Ok(())
    }),
    ("time put in", |s| {
        let shifts = brotools_engine::Shifts {
            rulers: true,
            notes: true,
            samples: true,
        };
        s.run(Command::InsertFrames(0..1_000, shifts).into())
    }),
    ("clip moved", |s| s.run(Action::Move(1, 0, 5_000))),
    ("automation mode", |s| {
        s.set_automation(0, brotools_engine::AutomationMode::Off)
    }),
    ("moved behind the other", |s| {
        s.rework("Moved", |d, _, _| d.move_tracks(&[0].into(), 2, None))
    }),
    ("the other one moved ahead", |s| {
        s.rework("Moved", |d, _, _| d.move_tracks(&[1].into(), 0, None))
    }),
    ("the other one deleted", |s| {
        s.rework("Deleted", |d, _, _| {
            d.delete_tracks(&[1].into(), false)?;
            Ok(Default::default())
        })
    }),
    ("the other one hidden", |s| {
        s.hide(|d| d.set_hidden(&[1].into(), true))
    }),
    ("copy of the track", |s| {
        s.rework("Duplicated", |d, _, _| {
            d.duplicate_tracks(&[0].into(), &Default::default())
        })
    }),
    ("take", |s| s.run(Action::DuplicateTake(0))),
    ("imported file", |s| {
        let file = s.path.with_file_name("one.wav");
        s.run(Action::Import(vec![file], false))
    }),
    ("instrument", |s| s.add_midi(None)),
];
fn all_clips(w: &Window) -> Vec<Vec<brotools_engine::Clip>> {
    clips(w)
}
/// The track in use, by what tells it from all others.
fn mark(w: &Window) -> Option<u64> {
    let (i, ..) = w.studio.chosen_lane()?;
    doc(w).tracks[i].props.mark.id()
}
/// Select All and Delete go to the points of the lane in use.
fn only_points(w: &mut Window, what: &str) {
    let was = all_clips(w);
    let i = w.studio.chosen_lane().expect(what).0;
    key(w, egui::Key::A, COMMAND);
    key(w, egui::Key::Delete, Modifiers::NONE);
    assert!(!w.studio.status.starts_with("Error"), "{what}");
    assert!(frames(w, i).is_empty(), "{what}: {}", w.studio.status);
    assert_eq!(all_clips(w), was, "{what}");
}

#[test]
fn the_lane_in_use_outlasts_edits_with_undo_and_redo() -> Result<()> {
    for (what, edit) in EDITS {
        let mut w = clicked()?;
        let own = mark(&w);
        edit(&mut w.studio).map_err(|e| format!("{what}: {e}"))?;
        w.frame(vec![]);
        assert!(own.is_some() && mark(&w) == own, "{what}");
        assert_eq!(w.studio.paste_target, w.studio.chosen_lane().map(|l| l.0));
        let steps = w.studio.history.done();
        assert!(steps > 0, "{what}");
        for redo in [false, true] {
            w.studio.action(Action::Undo(redo));
            w.frame(vec![]);
            assert_eq!(mark(&w), own, "{what}, redo {redo}");
        }
        only_points(&mut w, what);
    }
    Ok(())
}
#[test]
fn a_range_in_a_lane_outlasts_edits_too() -> Result<()> {
    for (what, edit) in EDITS {
        let mut w = window(Tool::Select)?;
        curve(&mut w, 0, &[(0, 1.), (24_000, 0.5), (40_000, 1.)]);
        w.studio.mark(choice(&w, true))?;
        w.frame(vec![]);
        let own = mark(&w);
        edit(&mut w.studio).map_err(|e| format!("{what}: {e}"))?;
        w.frame(vec![]);
        assert!(own.is_some() && mark(&w) == own, "{what}");
        let range = w.studio.span.as_ref().unwrap().range();
        assert_eq!(range, 12_000..36_000, "{what}");
        let was = all_clips(&w);
        w.studio.action(Action::Delete);
        assert_eq!(all_clips(&w), was, "{what}");
    }
    Ok(())
}
#[test]
fn a_track_outlasts_edits_too() -> Result<()> {
    for (what, edit) in &EDITS[..13] {
        let mut w = window(Tool::Select)?;
        let there = on_row(&w, 0.4);
        click(&mut w, there, Modifiers::NONE);
        w.studio.selection = None;
        let own = doc(&w).tracks[0].props.mark.id();
        edit(&mut w.studio).map_err(|e| format!("{what}: {e}"))?;
        w.frame(vec![]);
        let Some(i) = w.studio.paste_target else {
            panic!("{what}: no track is chosen");
        };
        if *what == "inactive" {
            // It says itself which tracks are chosen.
            assert_eq!(i, 1);
            continue;
        }
        assert_eq!(doc(&w).tracks[i].props.mark.id(), own, "{what}");
        w.studio.select_all();
        let span = w.studio.span.clone().unwrap();
        assert_eq!(
            (span.tracks(), w.studio.in_lane()),
            (i..=i, false),
            "{what}"
        );
    }
    Ok(())
}
#[test]
fn a_lane_that_is_taken_away_leaves_nothing_to_delete_by_surprise() -> Result<()> {
    let ways: [(&str, Edit); 5] = [
        ("deleted", |s| {
            s.rework("Deleted", |d, _, _| {
                d.delete_tracks(&[0].into(), false)?;
                Ok(Default::default())
            })
        }),
        ("hidden", |s| s.hide(|d| d.set_hidden(&[0].into(), true))),
        ("hidden and inactive", |s| {
            s.track_do(board::Do::HideOff);
            Ok(())
        }),
        ("send removed", |s| s.rewire(Wire::Unsend(0, 0))),
        ("reverted", Studio::revert),
    ];
    for (what, way) in ways {
        let mut w = clicked()?;
        w.studio.rewire(Wire::Bus(0))?;
        w.studio.saved = w.studio.doc.clone();
        if what == "send removed" {
            w.studio.do_lanes(0, auto_lanes::Do::Only(What::Send(0)));
            let there = at(&w, 0.4, 0.1);
            w.frame(vec![]);
            click(&mut w, there, Modifiers::NONE);
        }
        assert!(w.studio.in_lane(), "{what}");
        way(&mut w.studio).map_err(|e| format!("{what}: {e}"))?;
        w.frame(vec![]);
        assert!(!w.studio.in_lane(), "{what}");
        let was = doc(&w).clone();
        // Again and again, and after a frame without anything.
        for _ in 0..2 {
            key(&mut w, egui::Key::A, COMMAND);
            assert!(w.studio.span.is_none(), "{what}");
            assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
            key(&mut w, egui::Key::Delete, Modifiers::NONE);
            assert_eq!(doc(&w), &was, "{what}");
        }
        // Choosing anything makes it clear what is meant.
        w.studio.pick(1);
        w.frame(vec![]);
        w.studio.select_all();
        assert_eq!(w.studio.span.as_ref().unwrap().tracks(), 1..=1, "{what}");
    }
    // Whoever did not work in a lane gets all tracks, as before.
    let mut w = window(Tool::Select)?;
    w.studio.rework("Deleted", |d, _, _| {
        d.delete_tracks(&[0].into(), false)?;
        Ok(Default::default())
    })?;
    w.studio.select_all();
    assert!(w.studio.ranged());
    Ok(())
}
#[test]
fn the_lane_in_use_outlasts_an_edit_during_playback() -> Result<()> {
    let mut room = hear::tests::Room::new()?;
    room.studio.do_lanes(0, auto_lanes::Do::Only(What::Volume));
    let lane = room.studio.auto_lanes.id(0, What::Volume);
    room.play()?;
    room.step(5);
    room.studio.choose_lane(0);
    room.studio.span = Some(tools::Span::new(0, 100).in_lane(lane));
    // One that goes on playing, and one that stops it.
    let mut next = room.studio.doc.clone().unwrap();
    next.tracks[0].gain = 0.5;
    next.tracks[0].mute_points = [brotools_engine::MutePoint {
        frame: 30_000,
        mute: false,
    }]
    .into();
    assert!(room.studio.put_curves(next)?);
    room.step(5);
    assert!(room.studio.playback.is_some() && room.studio.in_lane());
    room.studio.rewire(Wire::Insert(0, "trim"))?;
    room.step(5);
    assert_eq!(room.studio.chosen_lane().map(|l| l.0), Some(0));
    assert_eq!(room.studio.paste_target, Some(0));
    Ok(())
}
/// With a clip picked on the second track, and points in the lane of the first.
fn picked_elsewhere(tool: Tool) -> Result<Window> {
    let mut w = window(tool)?;
    curve(&mut w, 0, &[(0, 1.), (24_000, 0.5), (40_000, 1.)]);
    w.studio.pick_clip(1, 0);
    w.frame(vec![]);
    assert!(w.studio.selection == Some((1, 0)) && !w.studio.in_lane());
    Ok(w)
}
#[test]
fn a_press_anywhere_in_a_lane_puts_it_in_use() -> Result<()> {
    type Press = fn(&mut Window);
    let presses: [(&str, Tool, Press); 14] = [
        ("closer look", Tool::Zoom, |w| {
            let there = at(w, 0.5, part(0.5));
            click(w, there, Modifiers::NONE);
            assert!(w.studio.zoom > 1.);
        }),
        ("look from further away", Tool::Zoom, |w| {
            let there = at(w, 0.3, 0.1);
            click(w, there, Modifiers::ALT);
        }),
        ("drag with the Zoomer", Tool::Zoom, |w| {
            let (a, b) = (at(w, 0.3, 0.2), at(w, 0.6, 0.2));
            drag(w, a, b, Modifiers::NONE);
        }),
        ("click with the Pencil", Tool::Pencil, |w| {
            let there = at(w, 0.7, 0.02);
            click(w, there, Modifiers::NONE);
        }),
        ("drag beside the line", Tool::Grab, |w| {
            let (a, b) = (at(w, 0.7, 0.02), at(w, 0.8, 0.02));
            drag(w, a, b, Modifiers::NONE);
        }),
        ("point", Tool::Smart, |w| {
            let there = at(w, 0.5, part(0.5));
            click(w, there, Modifiers::NONE);
        }),
        ("point with the Grabber", Tool::Grab, |w| {
            let there = at(w, 0.5, part(0.5));
            click(w, there, Modifiers::NONE);
        }),
        ("new point", Tool::Grab, |w| {
            let there = at(w, 0., 1.);
            let (x, y) = (at(w, 0.9, 0.).x, at(w, 0., part(1.)).y);
            assert!(there.x < x);
            click(w, pos2(x, y), Modifiers::NONE);
            assert_eq!(frames(w, 0).len(), 4);
        }),
        ("point taken away", Tool::Pencil, |w| {
            let there = at(w, 0.5, part(0.5));
            click(w, there, Modifiers::ALT);
            assert_eq!(frames(w, 0).len(), 2);
        }),
        ("dragged point", Tool::Grab, |w| {
            let (a, b) = (at(w, 0.5, part(0.5)), at(w, 0.5, part(0.8)));
            drag(w, a, b, Modifiers::NONE);
            near(level(w, 0, 24_000), 0.8);
        }),
        ("held point", Tool::Grab, |w| {
            let (a, b) = (at(w, 0.5, part(0.5)), at(w, 0.5, part(0.8)));
            pull(w, a, b, Modifiers::NONE);
            assert!(w.studio.in_lane());
            w.run(vec![button(b, false, Modifiers::NONE)], Modifiers::NONE);
        }),
        ("trim", Tool::Trim, |w| {
            let (a, b) = (at(w, 0.3, 0.9), at(w, 0.3, 0.8));
            drag(w, a, b, Modifiers::NONE);
        }),
        ("trim without a move", Tool::Trim, |w| {
            let there = at(w, 0.3, 0.9);
            click(w, there, Modifiers::NONE);
        }),
        ("beside the line", Tool::Grab, |w| {
            let there = at(w, 0.7, 0.02);
            click(w, there, Modifiers::NONE);
        }),
    ];
    for (what, tool, press) in presses {
        let mut w = picked_elsewhere(tool)?;
        let (was, cursor) = (clips(&w), w.studio.cursor);
        press(&mut w);
        w.frame(vec![]);
        assert_eq!(w.studio.chosen_lane().map(|l| l.0), Some(0), "{what}");
        assert!(w.studio.selection.is_none(), "{what}");
        // The session does not play from elsewhere by that.
        assert_eq!(w.studio.cursor, cursor, "{what}");
        for a in [Action::Delete, Action::Copy(true), Action::Split] {
            w.studio.action(a);
            assert_eq!(clips(&w), was, "{what}");
        }
        only_points(&mut w, what);
    }
    Ok(())
}
#[test]
fn a_trim_keeps_its_range_and_takes_it_into_the_lane() -> Result<()> {
    let mut w = window(Tool::Trim)?;
    curve(&mut w, 0, &[(0, 1.), (24_000, 0.5), (40_000, 1.)]);
    for in_lane in [false, true] {
        w.studio.mark(choice(&w, in_lane))?;
        w.frame(vec![]);
        for _ in 0..2 {
            let (a, b) = (at(&w, 0.5, 0.6), at(&w, 0.5, 0.5));
            drag(&mut w, a, b, Modifiers::NONE);
            assert!(w.studio.in_lane());
            let range = w.studio.span.as_ref().unwrap().range();
            assert_eq!(range, 12_000..36_000);
        }
    }
    Ok(())
}
#[test]
fn a_lane_that_cannot_be_seen_does_not_come_back() -> Result<()> {
    type Hide = fn(&mut Studio) -> Result<()>;
    let ways: [(&str, Hide); 2] = [
        ("hidden", |s| s.hide(|d| d.set_hidden(&[1].into(), true))),
        ("folded", |s| {
            s.arrange("", |d| d.open_folders(&[0].into(), false))
        }),
    ];
    for (what, hide) in ways {
        let mut w = window(Tool::Select)?;
        curve(&mut w, 0, &[(0, 1.), (24_000, 0.5), (40_000, 1.)]);
        w.studio.rework("", |d, _, _| {
            let at = d.move_to_new_folder(&[0].into(), "F", false, false)?;
            Ok([at].into())
        })?;
        assert_eq!(w.studio.auto_lanes.what(1, 1), Some(What::Volume));
        w.studio.zooming.toggle.choices.collapse = true;
        for zoomed in [false, true] {
            let span = tools::Span::over(1..=1, &(12_000..36_000)).in_lane(Some(1));
            w.studio.mark(span.clone())?;
            w.frame(vec![]);
            if zoomed {
                w.studio.toggle_zoom();
            }
            hide(&mut w.studio)?;
            w.frame(vec![]);
            assert!(!w.studio.in_lane() && w.studio.lost_lane(), "{what}");
            let was = doc(&w).clone();
            if zoomed {
                w.studio.toggle_zoom();
            } else {
                assert!(w.studio.reselect(edits::Select::Restore).is_err());
            }
            assert!(!w.studio.ranged(), "{what} {zoomed}");
            // Not even if something puts it there.
            w.studio.span = Some(span);
            assert!(w.studio.run(Action::Delete).is_err());
            assert!(w.studio.span.is_none() && doc(&w) == &was, "{what}");
            // With its track it comes back by undo, and is lost again by redo.
            w.studio.action(Action::Undo(false));
            assert!(w.studio.in_lane(), "{what} {zoomed}");
            w.studio.action(Action::Undo(true));
            assert!(!w.studio.in_lane() && w.studio.lost_lane(), "{what}");
            w.studio.action(Action::Undo(false));
        }
    }
    Ok(())
}
#[test]
fn redo_knows_that_the_lane_was_lost() -> Result<()> {
    let mut w = clicked()?;
    // Another step first, to go through several at once.
    w.studio.rewire(Wire::Insert(1, "trim"))?;
    w.frame(vec![]);
    w.studio.rework("Deleted", |d, _, _| {
        d.delete_tracks(&[0].into(), false)?;
        Ok(Default::default())
    })?;
    w.frame(vec![]);
    let gone = |w: &mut Window| {
        assert!(w.studio.lost_lane());
        let was = doc(w).clone();
        key(w, egui::Key::A, COMMAND);
        key(w, egui::Key::Delete, Modifiers::NONE);
        assert_eq!(doc(w), &was);
    };
    gone(&mut w);
    for steps in [1, 2] {
        for _ in 0..steps {
            w.studio.action(Action::Undo(false));
            w.frame(vec![]);
        }
        let there = pos2(at(&w, 0.4, 0.).x, w.at(0.4, 1, 0.5).y);
        click(&mut w, there, Modifiers::NONE);
        w.studio.pick(1);
        w.frame(vec![]);
        assert!(!w.studio.lost_lane() && !w.studio.in_lane());
        match steps {
            1 => w.studio.action(Action::Undo(true)),
            _ => w.studio.action(Action::Recall(2)),
        }
        w.frame(vec![]);
        assert_eq!(doc(&w).tracks.len(), 1, "{}", w.studio.status);
        gone(&mut w);
    }
    // A choice that comes back ends it.
    w.studio.action(Action::Undo(false));
    w.studio.pick(1);
    w.frame(vec![]);
    w.studio.select_all();
    assert!(w.studio.ranged());
    Ok(())
}
#[test]
fn another_session_from_the_same_file_starts_afresh() -> Result<()> {
    let mut w = clicked()?;
    w.studio.hide(|d| d.set_hidden(&[0].into(), true))?;
    w.frame(vec![]);
    assert!(w.studio.lost_lane());
    w.studio.run(Action::Save(false))?;
    w.studio.run(Action::Open(w.studio.path.clone()))?;
    w.frame(vec![]);
    assert!(!w.studio.lost_lane());
    w.studio.select_all();
    assert!(w.studio.ranged(), "{}", w.studio.status);
    Ok(())
}
#[test]
fn a_closer_look_keeps_what_is_marked() -> Result<()> {
    for in_lane in [false, true] {
        for drags in [false, true] {
            let mut w = window(Tool::Zoom)?;
            curve(&mut w, 0, &[(0, 1.), (24_000, 0.5), (40_000, 1.)]);
            w.studio.mark(choice(&w, in_lane))?;
            w.frame(vec![]);
            let (a, b) = (at(&w, 0.5, 0.5), at(&w, 0.6, 0.5));
            match drags {
                true => drag(&mut w, a, b, Modifiers::NONE),
                false => click(&mut w, a, Modifiers::NONE),
            }
            assert!(w.studio.in_lane());
            let range = w.studio.span.as_ref().unwrap().range();
            assert_eq!(range, 12_000..36_000);
            let was = clips(&w);
            w.studio.action(Action::Delete);
            assert_eq!((clips(&w), frames(&w, 0)), (was, vec![0, 40_000]));
        }
    }
    Ok(())
}
#[test]
fn a_command_that_is_given_up_puts_back_that_the_lane_was_lost() -> Result<()> {
    type Ask = fn(&mut Studio);
    let asks: [(&str, Ask); 4] = [
        ("rename", |s| s.track_do_on(1, board::Do::Rename)),
        ("duplicate", |s| s.track_do_on(1, board::Do::Duplicate)),
        ("delete", |s| s.track_do_on(1, board::Do::Delete)),
        ("refused", |s| s.track_do_on(1, board::Do::Coalesce)),
    ];
    for lost in [true, false] {
        for (what, ask) in asks {
            let mut w = clicked()?;
            if lost {
                w.studio.hide(|d| d.set_hidden(&[0].into(), true))?;
            }
            w.frame(vec![]);
            assert_eq!(w.studio.lost_lane(), lost, "{what}");
            let was = doc(&w).clone();
            ask(&mut w.studio);
            assert_eq!(w.studio.board.dialog.is_none(), what == "refused");
            // It stays open for a while.
            for _ in 0..3 {
                w.frame(vec![]);
            }
            if what != "refused" {
                key(&mut w, egui::Key::Escape, Modifiers::NONE);
                w.frame(vec![]);
            }
            assert!(w.studio.board.dialog.is_none(), "{what}");
            assert_eq!(w.studio.lost_lane(), lost, "{what}");
            assert_eq!(w.studio.in_lane(), !lost, "{what}");
            key(&mut w, egui::Key::A, COMMAND);
            key(&mut w, egui::Key::Delete, Modifiers::NONE);
            for (a, b) in doc(&w).tracks.iter().zip(&was.tracks) {
                assert_eq!(a.clips, b.clips, "{what}");
            }
        }
    }
    Ok(())
}
#[test]
fn an_edit_puts_back_all_that_was_chosen() -> Result<()> {
    let mut w = clicked()?;
    let span = w.studio.span.clone();
    w.studio.board.chosen = [0, 1].into();
    let mut next = doc(&w).clone();
    next.tracks[1].gain_points = next.tracks[0].gain_points.clone();
    assert!(w.studio.put_curves(next)?);
    assert_eq!((w.studio.chosen(), &w.studio.span), ([0, 1].into(), &span));
    w.studio
        .set_automation(0, brotools_engine::AutomationMode::Off)?;
    assert_eq!((w.studio.chosen(), &w.studio.span), ([0, 1].into(), &span));
    // With the lane gone, too.
    w.studio.hide(|d| d.set_hidden(&[0].into(), true))?;
    w.studio
        .set_automation(0, brotools_engine::AutomationMode::Read)?;
    let mut next = doc(&w).clone();
    next.tracks[1].gain_points = Default::default();
    assert!(w.studio.put_curves(next)?);
    assert!(w.studio.lost_lane());
    Ok(())
}
#[test]
fn all_points_of_a_lane_are_no_more_time_than_the_session_has() -> Result<()> {
    let mut w = clicked()?;
    curve(&mut w, 0, &[(0, 1.), (24_000, 0.5), (u64::MAX, 1.)]);
    w.studio.select_all();
    let end = w.studio.end;
    let all = |w: &Window| w.studio.span.as_ref().unwrap().range();
    assert_eq!(all(&w), 0..u64::MAX);
    // Whoever asks for a time gets that of the session.
    let bounded = |w: &Window, what: &str| {
        let s = &w.studio;
        assert_eq!(s.time_range(), Some(0..end), "{what}");
        assert_eq!(s.loopable(), Some(0..end), "{what}");
        assert_eq!(s.rolled(), 0..end, "{what}");
        assert_eq!(s.area().unwrap().range, 0..end, "{what}");
        assert_eq!(s.place().1, Some(0..end), "{what}");
    };
    bounded(&w, "selected");
    // The windows that show it, and the views.
    w.studio.open_times(None);
    w.studio.ask_beat();
    w.frame(vec![]);
    w.studio.editing.dialog = None;
    for look in [zooming::Look::Selection, zooming::Look::Toggle] {
        w.studio.look(look);
        w.frame(vec![]);
        assert!(w.studio.zoom.is_finite() && w.studio.zoom >= 1.);
    }
    w.studio.look(zooming::Look::Toggle);
    w.frame(vec![]);
    bounded(&w, "zoomed");
    // Its ends and all of it are moved without running over.
    let by = nudge::Value::Samples(100);
    for what in [nudge::What::Clips, nudge::What::Start, nudge::What::End] {
        for later in [true, false] {
            w.studio.select_all();
            w.studio.nudge_selection(what, later, by);
            w.frame(vec![]);
            assert_eq!(frames(&w, 0).len(), 3);
        }
    }
    // Automation and controllers of the track go by the same selection.
    w.studio.select_all();
    w.studio
        .run(Command::Special(special::Special::Thin).into())?;
    // On the track itself nothing lies behind the end.
    let leaves: [fn(&mut Studio); 3] = [
        |s| s.do_lanes(0, auto_lanes::Do::Hide),
        |s| s.reselect(edits::Select::ExtendDown).unwrap(),
        |s| s.reselect(edits::Select::Down).unwrap(),
    ];
    for leave in leaves {
        let mut w = clicked()?;
        curve(&mut w, 0, &[(0, 1.), (u64::MAX, 1.)]);
        w.studio.select_all();
        leave(&mut w.studio);
        assert!(!w.studio.in_lane());
        assert_eq!(all(&w), 0..end);
    }
    // A range on tracks can still be put behind the end, to record there.
    w.studio
        .mark(tools::Span::over(1..=1, &(end..end + 9_000)))?;
    assert_eq!(w.studio.place().1, Some(end..end + 9_000));
    Ok(())
}
