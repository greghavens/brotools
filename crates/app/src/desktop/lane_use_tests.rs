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
