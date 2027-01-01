use super::super::{tools::tests::Window, tracks::MEDIUM};
use super::*;
use brotools_engine::{Group, Pan, PanSide, Points};
use egui::{Event, Modifiers, PointerButton};

const HIGH: f32 = tracks::HEIGHTS[1].1;
const COMMAND: Modifiers = Modifiers {
    ctrl: !cfg!(target_os = "macos"),
    ..Modifiers::COMMAND
};
/// A window with a volume lane under its first track.
fn window(tool: Tool) -> Result<Window> {
    let mut w = Window::new()?;
    w.studio.mode = tools::Mode::Slip;
    w.studio.tool = tool;
    w.studio.do_lanes(0, auto_lanes::Do::Only(What::Volume));
    w.frame(vec![]);
    Ok(w)
}
fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
/// The part of the first lane that has the curve, as high as it is.
fn lane() -> Rect {
    let top = tracks::Show::default().rulers() + MEDIUM;
    Rect::from_x_y_ranges(0. ..=1., top..=top + HIGH)
}
fn at(w: &Window, second: f32, part: f32) -> Pos2 {
    pos2(w.at(second, 0, 0.).x, height(lane(), part))
}
fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    let button = PointerButton::Primary;
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    }
}
fn click(w: &mut Window, pos: Pos2, keys: Modifiers) {
    w.run(vec![Event::PointerMoved(pos)], keys);
    w.run(vec![button(pos, true, keys)], keys);
    w.run(vec![button(pos, false, keys)], keys);
    w.frame(vec![]);
}
/// Everything but letting go.
fn pull(w: &mut Window, from: Pos2, to: Pos2, keys: Modifiers) {
    w.run(vec![Event::PointerMoved(from)], keys);
    w.run(vec![button(from, true, keys)], keys);
    for n in 1..=4 {
        w.run(
            vec![Event::PointerMoved(from.lerp(to, n as f32 / 4.))],
            keys,
        );
    }
}
fn drag(w: &mut Window, from: Pos2, to: Pos2, keys: Modifiers) {
    pull(w, from, to, keys);
    w.run(vec![button(to, false, keys)], keys);
    w.frame(vec![]);
}
fn frames(w: &Window, i: usize) -> Vec<u64> {
    doc(w).tracks[i]
        .gain_points
        .iter()
        .map(|p| p.frame)
        .collect()
}
fn level(w: &Window, i: usize, frame: u64) -> f32 {
    doc(w).tracks[i].level_at(frame)
}
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.02, "{a} {b}");
}
fn curve(w: &mut Window, i: usize, all: &[(u64, f32)]) {
    let point = |&(frame, gain)| brotools_engine::GainPoint {
        frame,
        gain,
        step: false,
    };
    let points: Points = all.iter().map(point).collect();
    w.studio.doc.as_mut().unwrap().tracks[i].gain_points = points;
    w.frame(vec![]);
}
/// Where the fader is for this level.
fn part(gain: f32) -> f32 {
    mix::throw(gain)
}

#[test]
fn a_track_shows_a_control_and_edits_it() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    let view = |w: &mut Window, what| {
        w.studio.answer(0, tracks::Ask::View(what));
        w.frame(vec![]);
        w.frame(vec![]);
    };
    view(&mut w, Some(What::Volume));
    let clips = doc(&w).tracks[0].clips.clone();
    // A click on the line makes a point, and the clip below stays.
    let row = w.at(0.5, 0, 0.);
    let lane = Rect::from_min_size(row, vec2(1., tracks::MEDIUM));
    let at = pos2(row.x, auto_lanes::height(lane, part(1.)));
    w.hit(at, egui::PointerButton::Primary);
    assert_eq!(
        doc(&w).tracks[0].gain_points.len(),
        1,
        "{}",
        w.studio.status
    );
    assert_eq!(doc(&w).tracks[0].clips, clips);
    w.studio.run(Action::Undo(false))?;
    assert!(doc(&w).tracks[0].gain_points.is_empty());
    assert_eq!(w.studio.auto_lanes.view(0), Some(What::Volume));
    // A selection is one of its points, for the clipboard of the lanes.
    curve(&mut w, 0, &[(12_000, 0.5), (36_000, 0.25)]);
    w.studio.tool = Tool::Select;
    let across = |w: &Window, second: f32| pos2(w.at(second, 0, 0.).x, at.y);
    let (from, to) = (across(&w, 0.1), across(&w, 0.5));
    drag(&mut w, from, to, Modifiers::NONE);
    assert_eq!(w.studio.chosen_lane().map(|l| l.2), Some(What::Volume));
    key(&mut w, egui::Key::C, COMMAND);
    w.studio.run(Action::Delete)?;
    assert_eq!(frames(&w, 0), [36_000]);
    assert_eq!(doc(&w).tracks[0].clips, clips);
    curve(&mut w, 0, &[]);
    // The key goes back to the view before, and once more to this one.
    let minus = [true, false].map(|pressed| Event::Key {
        key: egui::Key::Minus,
        physical_key: Some(egui::Key::Minus),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    w.studio.board.focus = focus::Focus::Commands;
    w.frame(minus.to_vec());
    assert_eq!(w.studio.auto_lanes.view(0), None);
    w.frame(minus.to_vec());
    assert_eq!(w.studio.auto_lanes.view(0), Some(What::Volume));
    w.studio.tool = Tool::Grab;
    view(&mut w, None);
    w.hit(at, egui::PointerButton::Primary);
    assert!(doc(&w).tracks[0].gain_points.is_empty());
    assert!(w.studio.selection.is_some());
    Ok(())
}
#[test]
fn points_are_added_moved_and_removed_by_the_mouse() -> Result<()> {
    for tool in [Tool::Grab, Tool::Pencil] {
        let mut w = window(tool)?;
        let one = at(&w, 0.3, part(1.));
        click(&mut w, one, Modifiers::NONE);
        assert_eq!((frames(&w, 0).len(), w.studio.history.done()), (1, 1));
        assert!(frames(&w, 0)[0].abs_diff(14_400) < 200);
        assert_eq!(level(&w, 0, 0), 1.);
        // Off the line nothing happens.
        let off = at(&w, 0.6, 0.1);
        click(&mut w, off, Modifiers::NONE);
        assert_eq!(w.studio.history.done(), 1);
        let to = at(&w, 0.5, 0.5);
        drag(&mut w, one, to, Modifiers::NONE);
        assert_eq!((frames(&w, 0).len(), w.studio.history.done()), (1, 2));
        assert!(frames(&w, 0)[0].abs_diff(24_000) < 300);
        near(part(level(&w, 0, 24_000)), 0.5);
        // Escape gives it up.
        let before = doc(&w).clone();
        let away = at(&w, 0.8, 0.2);
        pull(&mut w, to, away, Modifiers::NONE);
        assert!(w.studio.auto_lanes.hand.is_some());
        let escape = Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        w.frame(vec![escape]);
        w.frame(vec![button(away, false, Modifiers::NONE)]);
        assert!(w.studio.auto_lanes.hand.is_none());
        assert_eq!((doc(&w), w.studio.history.done()), (&before, 2));
        click(&mut w, to, Modifiers::ALT);
        assert_eq!((frames(&w, 0).len(), w.studio.history.done()), (0, 3));
        near(part(level(&w, 0, 0)), 0.5);
        w.studio.run(Action::Undo(false))?;
        assert_eq!(doc(&w).tracks[0].gain_points, before.tracks[0].gain_points);
    }
    Ok(())
}
#[test]
fn a_new_point_is_dragged_on_in_one_step() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    curve(&mut w, 0, &[(4_800, 1.), (43_200, 1.)]);
    let (from, to) = (at(&w, 0.4, part(1.)), at(&w, 0.4, 0.4));
    drag(&mut w, from, to, Modifiers::NONE);
    assert_eq!((frames(&w, 0).len(), w.studio.history.done()), (3, 1));
    near(part(level(&w, 0, frames(&w, 0)[1])), 0.4);
    // Up and down with the keys for it, a tenth as far and not sideways.
    let was = frames(&w, 0);
    let away = at(&w, 0.7, 0.9);
    let fine = Modifiers {
        shift: true,
        ..COMMAND
    };
    drag(&mut w, to, away, fine);
    assert_eq!(frames(&w, 0), was);
    near(part(level(&w, 0, was[1])), 0.45);
    Ok(())
}
#[test]
fn a_new_point_takes_the_value_of_the_next_or_the_last_one() -> Result<()> {
    let next = Modifiers {
        shift: true,
        ..Modifiers::ALT
    };
    let last = Modifiers {
        alt: true,
        ..COMMAND
    };
    for (keys, gain) in [(next, 0.25), (last, 1.)] {
        let mut w = window(Tool::Grab)?;
        curve(&mut w, 0, &[(4_800, 1.), (43_200, 0.25)]);
        let on = level(&w, 0, 24_000);
        let pos = at(&w, 0.5, part(on));
        click(&mut w, pos, keys);
        assert_eq!(frames(&w, 0).len(), 3);
        near(level(&w, 0, frames(&w, 0)[1]), gain);
    }
    Ok(())
}
#[test]
fn a_trim_moves_what_is_selected_or_the_clip() -> Result<()> {
    let mut w = window(Tool::Trim)?;
    curve(&mut w, 0, &[(0, 1.), (24_000, 1.), (47_000, 1.)]);
    w.studio.span = Some(tools::Span::over(0..=0, &(12_000..36_000)));
    let (from, to) = (at(&w, 0.5, 0.5), at(&w, 0.5, 0.3));
    let by = mix::gain_at(part(1.) - 0.2);
    drag(&mut w, from, to, Modifiers::NONE);
    for (frame, gain) in [(11_999, 1.), (12_000, by), (35_999, by), (36_000, 1.)] {
        near(level(&w, 0, frame), gain);
    }
    assert_eq!(w.studio.history.done(), 1);
    // What was chosen stays. Another range is trimmed without points at its ends.
    let chosen = w.studio.span.as_ref().map(tools::Span::range);
    assert_eq!(chosen, Some(12_000..36_000));
    w.studio.span = Some(tools::Span::over(0..=0, &(20_000..30_000)));
    let was = frames(&w, 0);
    drag(&mut w, to, from, Modifiers::ALT);
    assert_eq!((frames(&w, 0), w.studio.history.done()), (was, 2));
    near(part(level(&w, 0, 24_000)), part(1.));
    // Without a selection it is the clip under the mouse, or nothing.
    w.studio.span = None;
    let (start, _, long) = w.clips(0)[0];
    let old = level(&w, 0, start + long / 2);
    drag(&mut w, from, to, Modifiers::NONE);
    assert!(level(&w, 0, start + long / 2) < old * 0.9);
    w.studio.doc.as_mut().unwrap().tracks[0].clips.clear();
    drag(&mut w, from, to, Modifiers::NONE);
    assert_eq!(w.studio.history.done(), 3);
    assert!(w.studio.status.starts_with("Select a range"));
    Ok(())
}
#[test]
fn an_edit_group_goes_along() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    let session = w.studio.doc.as_mut().unwrap();
    let mut group = Group::new(1, "Band");
    (group.edit, group.edit_on, group.mix, group.mix_on) = (true, true, false, false);
    session.grouping.groups.push(group);
    session.tracks[1].gain = 0.5;
    for track in &mut session.tracks[..2] {
        track.props.groups.insert(1);
    }
    w.studio.answer(0, tracks::Ask::View(Some(What::Mute)));
    assert_eq!(w.studio.auto_lanes.view(1), Some(What::Mute));
    w.studio.doc.as_mut().unwrap().grouping.suspended = true;
    w.studio.answer(0, tracks::Ask::View(None));
    assert_eq!(w.studio.auto_lanes.view(1), Some(What::Mute));
    w.studio.doc.as_mut().unwrap().grouping.suspended = false;
    w.studio.doc.as_mut().unwrap().tracks[1].props.hidden = true;
    w.studio.answer(0, tracks::Ask::View(None));
    assert_eq!(w.studio.auto_lanes.view(1), Some(What::Mute));
    w.studio.doc.as_mut().unwrap().tracks[1].props.hidden = false;
    w.studio.answer(0, tracks::Ask::View(None));
    assert_eq!(w.studio.auto_lanes.view(1), None);
    for i in 0..2 {
        curve(&mut w, i, &[(24_000, 1.)]);
    }
    let (from, to) = (at(&w, 0.5, part(1.)), at(&w, 0.5, part(0.5)));
    pull(&mut w, from, to, Modifiers::NONE);
    // Nothing is changed before it is let go.
    assert_eq!(level(&w, 1, 0), 0.5);
    w.frame(vec![button(to, false, Modifiers::NONE)]);
    near(level(&w, 0, 0), 0.5);
    near(level(&w, 1, 0), 0.25);
    // A group that is off does not.
    w.studio.doc.as_mut().unwrap().grouping.groups[0].edit_on = false;
    drag(&mut w, to, from, Modifiers::NONE);
    near(level(&w, 0, 0), 1.);
    near(level(&w, 1, 0), 0.25);
    Ok(())
}
#[test]
fn one_side_of_a_pan_is_edited_in_its_lane() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    let pan = Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    };
    w.studio.doc.as_mut().unwrap().tracks[0].pan = Some(pan);
    w.studio
        .do_lanes(0, auto_lanes::Do::Only(What::Pan(PanSide::Left)));
    w.frame(vec![]);
    // Left is up.
    let (from, to) = (at(&w, 0.5, 1.), at(&w, 0.5, 0.25));
    drag(&mut w, from, to, Modifiers::NONE);
    let now = doc(&w).tracks[0].place_at(24_000).unwrap();
    near(now.left, 0.5);
    assert_eq!(now.right, Some(1.));
    Ok(())
}
#[test]
fn the_smart_tool_goes_by_the_part_of_the_lane() -> Result<()> {
    let mut w = window(Tool::Smart)?;
    curve(&mut w, 0, &[(24_000, 0.25)]);
    // The lower part selects, the point is grabbed and the top trims.
    let (a, b) = (at(&w, 0.1, 0.1), at(&w, 0.3, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    let range = w.studio.span.as_ref().unwrap().range();
    assert!(range.start.abs_diff(4_800) < 200 && range.end.abs_diff(14_400) < 200);
    assert_eq!(w.studio.history.done(), 0);
    let line = at(&w, 0.7, part(0.25));
    click(&mut w, line, Modifiers::NONE);
    assert_eq!(frames(&w, 0).len(), 1);
    click(&mut w, line, COMMAND);
    assert_eq!(frames(&w, 0).len(), 2);
    let (point, to) = (at(&w, 0.5, part(0.25)), at(&w, 0.5, 0.2));
    drag(&mut w, point, to, Modifiers::NONE);
    near(part(level(&w, 0, 24_000)), 0.2);
    let (top, down) = (at(&w, 0.2, 1.), at(&w, 0.2, 0.9));
    let old = level(&w, 0, 1_000);
    w.studio.span = Some(tools::Span::over(0..=0, &(0..20_000)));
    drag(&mut w, top, down, Modifiers::NONE);
    assert!(level(&w, 0, 1_000) < old);
    Ok(())
}
#[test]
fn a_lane_selects_and_places_the_cursor_as_its_track_does() -> Result<()> {
    let mut w = window(Tool::Select)?;
    let (a, b) = (at(&w, 0.2, 0.8), at(&w, 0.6, 0.8));
    drag(&mut w, a, b, Modifiers::NONE);
    let span = w.studio.span.clone().unwrap();
    assert_eq!(span.tracks(), 0..=0);
    assert!(span.range().start.abs_diff(9_600) < 200);
    assert!(span.range().end.abs_diff(28_800) < 200);
    let there = at(&w, 0.4, 0.8);
    click(&mut w, there, Modifiers::NONE);
    assert!(!w.studio.ranged() && w.studio.cursor.abs_diff(19_200) < 200);
    assert!(w.studio.in_lane());
    assert_eq!(
        (w.studio.paste_target, w.studio.history.done()),
        (Some(0), 0)
    );
    Ok(())
}
#[test]
fn a_change_of_the_session_takes_the_point_out_of_the_hand() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    let one = at(&w, 0.3, part(1.));
    click(&mut w, one, Modifiers::NONE);
    let to = at(&w, 0.5, 0.3);
    pull(&mut w, one, to, Modifiers::NONE);
    w.studio.run(Action::Undo(false))?;
    assert!(w.studio.auto_lanes.hand.is_none());
    w.frame(vec![Event::PointerMoved(one)]);
    w.frame(vec![button(one, false, Modifiers::NONE)]);
    assert_eq!((frames(&w, 0).len(), w.studio.history.done()), (0, 0));
    Ok(())
}
#[test]
fn a_view_that_follows_counts_the_lanes_of_both_tracks() -> Result<()> {
    for first in [0, 1] {
        let mut w = window(Tool::Select)?;
        w.studio.zooming.toggle.choices.follow = true;
        let choose = |w: &mut Window, i| {
            w.studio.choose_lane(i);
            w.studio.span = Some(tools::Span::over(i..=i, &(4_800..24_000)));
        };
        choose(&mut w, first);
        w.studio.toggle_zoom();
        w.frame(vec![]);
        choose(&mut w, 1 - first);
        w.studio.follow_zoom();
        let i = 1 - first;
        let high = w.studio.heights[&i] + w.studio.auto_lanes.high(i);
        assert!((high - w.studio.zooming.deep).abs() < 1., "{first} {high}");
    }
    Ok(())
}
#[test]
fn curves_of_a_session_that_is_gone_are_let_go_of() -> Result<()> {
    let mut w = window(Tool::Select)?;
    curve(&mut w, 0, &[(0, 1.), (24_000, 0.5)]);
    let kept = std::sync::Arc::downgrade(&doc(&w).tracks[0].gain_points);
    w.studio.auto_lanes.clear();
    curve(&mut w, 0, &[]);
    assert!(kept.upgrade().is_none());
    Ok(())
}
#[test]
fn a_frozen_track_shows_its_curve_and_keeps_it() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    w.studio.doc.as_mut().unwrap().tracks[0].frozen = Some(Box::new(brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![],
    }));
    let pos = at(&w, 0.3, part(1.));
    click(&mut w, pos, Modifiers::NONE);
    assert_eq!((frames(&w, 0).len(), w.studio.history.done()), (0, 0));
    assert!(w.studio.status.starts_with("Unfreeze"));
    Ok(())
}
#[test]
fn an_edit_is_heard_while_the_session_plays_on() -> Result<()> {
    let mut room = super::super::hear::tests::Room::new()?;
    room.play()?;
    let before = room.step(20);
    let loud = |all: &[f32]| all.iter().fold(0f32, |a, b| a.max(b.abs()));
    assert!(loud(&before) > 0.);
    let from = room.studio.cursor;
    let count = room.studio.doc.as_ref().unwrap().tracks.len();
    for track in 0..count {
        let hand = Hand {
            track,
            lane: 0,
            what: What::Volume,
            alone: true,
            from: Pos2::ZERO,
            kind: Kind::Point { frame: 0, part: 0. },
            edits: vec![PointEdit::Add {
                frame: 0,
                at: Some(0.),
            }],
            reads: String::new(),
        };
        room.studio.edit_lane(&hand)?;
        // The device goes on between two edits.
        room.step(4);
    }
    assert!(room.studio.playback.is_some() && !room.studio.paused);
    room.step(20);
    assert!(room.studio.cursor > from);
    assert!(loud(&room.step(5)) < 1e-4);
    assert_eq!(room.studio.history.done(), count);
    Ok(())
}
#[test]
fn only_the_left_button_takes_a_point() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    curve(&mut w, 0, &[(24_000, 1.)]);
    let (from, to) = (at(&w, 0.5, part(1.)), at(&w, 0.3, 0.3));
    for button in [PointerButton::Secondary, PointerButton::Middle] {
        let press = |pos, pressed| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        w.frame(vec![Event::PointerMoved(from)]);
        w.frame(vec![press(from, true)]);
        for n in 1..=4 {
            w.frame(vec![Event::PointerMoved(from.lerp(to, n as f32 / 4.))]);
            assert!(w.studio.auto_lanes.hand.is_none());
        }
        w.frame(vec![press(to, false)]);
        assert_eq!((frames(&w, 0), w.studio.history.done()), (vec![24_000], 0));
    }
    // Nor do they end what the left one does.
    let other = |pressed| Event::PointerButton {
        pos: to,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let last = at(&w, 0.7, 0.5);
    pull(&mut w, from, to, Modifiers::NONE);
    w.frame(vec![other(true)]);
    w.frame(vec![other(false)]);
    w.frame(vec![Event::PointerMoved(last)]);
    assert!(w.studio.auto_lanes.hand.is_some() && w.studio.history.done() == 0);
    w.frame(vec![button(last, false, Modifiers::NONE)]);
    assert_eq!(w.studio.history.done(), 1);
    assert!(frames(&w, 0)[0].abs_diff(33_600) < 300);
    near(part(level(&w, 0, 0)), 0.5);
    Ok(())
}
#[test]
fn what_counts_is_where_and_how_the_button_came_up() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    curve(&mut w, 0, &[(24_000, 1.)]);
    let from = at(&w, 0.5, part(1.));
    let (to, past) = (at(&w, 0.6, part(1.) - 0.4), at(&w, 0.9, 0.1));
    let fine = Modifiers {
        shift: true,
        ..COMMAND
    };
    pull(&mut w, from, to, fine);
    // The keys come up and the mouse goes on before the window is drawn.
    w.run(
        vec![button(to, false, fine), Event::PointerMoved(past)],
        Modifiers::NONE,
    );
    assert_eq!((frames(&w, 0), w.studio.history.done()), (vec![24_000], 1));
    near(part(level(&w, 0, 0)), part(1.) - 0.04);
    // The same for the ends of a trim.
    let mut w = window(Tool::Trim)?;
    curve(&mut w, 0, &[(24_000, 1.)]);
    w.studio.paste_target = Some(0);
    w.studio.span = Some(tools::Span::over(0..=0, &(12_000..36_000)));
    w.frame(vec![]);
    pull(&mut w, from, to, Modifiers::ALT);
    w.run(vec![button(to, false, Modifiers::ALT)], Modifiers::NONE);
    assert_eq!((frames(&w, 0), w.studio.history.done()), (vec![24_000], 1));
    Ok(())
}
#[test]
fn a_new_point_is_not_put_over_one_on_the_grid() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    w.studio.mode = tools::Mode::Grid;
    curve(&mut w, 0, &[(2_000, 1.), (24_000, 1.)]);
    let before = doc(&w).clone();
    let (from, to) = (at(&w, 0.35, part(1.)), at(&w, 0.35, 0.3));
    // With the value of the point before it.
    let last = Modifiers {
        alt: true,
        ..COMMAND
    };
    for keys in [Modifiers::NONE, last] {
        click(&mut w, from, keys);
        drag(&mut w, from, to, keys);
        assert_eq!((doc(&w), w.studio.history.done()), (&before, 0));
        assert_eq!(w.studio.status, THERE);
        w.studio.status.clear();
    }
    // Another track of the group has one there.
    let session = w.studio.doc.as_mut().unwrap();
    let mut group = Group::new(1, "Band");
    (group.edit, group.edit_on, group.mix, group.mix_on) = (true, true, false, false);
    session.grouping.groups.push(group);
    for track in &mut session.tracks[..2] {
        track.props.groups.insert(1);
    }
    curve(&mut w, 0, &[]);
    curve(&mut w, 1, &[(24_000, 0.5)]);
    let before = doc(&w).clone();
    drag(&mut w, from, to, Modifiers::NONE);
    assert_eq!((doc(&w), w.studio.status.as_str()), (&before, THERE_TOO));
    // Only on the line it changes nothing for that one.
    click(&mut w, from, Modifiers::NONE);
    assert_eq!((frames(&w, 0), w.studio.history.done()), (vec![24_000], 1));
    assert_eq!(doc(&w).tracks[1], before.tracks[1]);
    let told = "1 track of the group stays as it was";
    assert!(w.studio.status.ends_with(told));
    // One that has none is told of.
    curve(&mut w, 1, &[]);
    let point = at(&w, 0.5, part(1.));
    drag(&mut w, point, to, Modifiers::NONE);
    assert!(
        w.studio
            .status
            .ends_with("1 track of the group stays as it was")
    );
    Ok(())
}
#[test]
fn the_grid_goes_by_the_keys_of_the_release() -> Result<()> {
    let shift = Modifiers::SHIFT;
    // What is held at the release, and what at the end of the frame.
    for (held, later) in [(shift, Modifiers::NONE), (Modifiers::NONE, shift)] {
        let mut w = window(Tool::Grab)?;
        w.studio.mode = tools::Mode::Grid;
        w.frame(vec![]);
        let (from, to) = (at(&w, 0.35, part(1.)), at(&w, 0.65, part(1.)));
        let free = held.shift;
        let is_there = |w: &Window, on_grid: u64, off: u64| {
            let all = frames(w, 0);
            assert_eq!(all.len(), 1);
            match free {
                true => assert!(all[0].abs_diff(off) < 200, "{all:?}"),
                false => assert_eq!(all, [on_grid]),
            }
        };
        // Added by a click.
        w.run(vec![Event::PointerMoved(from)], held);
        w.run(vec![button(from, true, held)], held);
        w.run(vec![button(from, false, held)], later);
        w.frame(vec![]);
        is_there(&w, 24_000, 16_800);
        // Moved by a drag.
        curve(&mut w, 0, &[(16_800, 1.)]);
        pull(&mut w, from, to, held);
        w.run(vec![button(to, false, held)], later);
        w.frame(vec![]);
        is_there(&w, 24_000, 31_200);
        // Added and dragged on.
        curve(&mut w, 0, &[]);
        pull(&mut w, from, to, held);
        w.run(vec![button(to, false, held)], later);
        w.frame(vec![]);
        is_there(&w, 24_000, 31_200);
    }
    Ok(())
}
#[test]
fn a_new_point_of_a_pan_is_dragged_and_leaves_none_behind() -> Result<()> {
    let mut w = window(Tool::Grab)?;
    w.studio.doc.as_mut().unwrap().tracks[0].pan = Some(Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    });
    w.studio
        .do_lanes(0, auto_lanes::Do::Only(What::Pan(PanSide::Left)));
    w.frame(vec![]);
    let (from, to) = (at(&w, 0.3, 1.), at(&w, 0.6, 0.25));
    drag(&mut w, from, to, Modifiers::NONE);
    let points = &doc(&w).tracks[0].pan_points;
    assert_eq!((points.len(), w.studio.history.done()), (1, 1));
    assert!(points[0].frame.abs_diff(28_800) < 200);
    assert_eq!(points[0].right, Some(1.));
    Ok(())
}
#[test]
fn a_point_is_not_let_go_into_what_a_fader_writes() -> Result<()> {
    let mut room = super::super::hear::tests::Room::new()?;
    let mode = brotools_engine::AutomationMode::Touch;
    room.studio.set_automation(0, mode)?;
    let hand = Hand {
        track: 0,
        lane: 0,
        what: What::Volume,
        alone: true,
        from: Pos2::ZERO,
        kind: Kind::Point { frame: 0, part: 0. },
        edits: vec![PointEdit::Add {
            frame: 40_000,
            at: Some(0.1),
        }],
        reads: String::new(),
    };
    room.play()?;
    room.step(10);
    room.studio.touch(0, What::Volume);
    room.studio.turn_volume(0, 0.5)?;
    room.step(4);
    let steps = room.studio.history.done();
    let refused = room.studio.edit_lane(&hand).unwrap_err();
    assert_eq!(refused.to_string(), TAKEN);
    let has = |room: &super::super::hear::tests::Room| {
        let track = &room.studio.doc.as_ref().unwrap().tracks[0];
        track.gain_points.iter().any(|p| p.frame == 40_000)
    };
    assert!(!has(&room) && room.studio.history.done() == steps);
    // Once that is over it goes in.
    room.studio.let_go(|_, _| true);
    room.step(10);
    room.studio.run(Action::Stop)?;
    room.step(2);
    room.studio.edit_lane(&hand)?;
    assert!(has(&room));
    Ok(())
}
#[test]
fn selected_points_are_nudged_and_clips_are_not() -> Result<()> {
    let mut w = window(Tool::Select)?;
    w.studio.nudge.own = Some(rulers::Units::Samples);
    w.studio.nudge.set(nudge::Value::Samples(1000));
    let clips = doc(&w).tracks[0].clips.clone();
    curve(&mut w, 0, &[(9_600, 1.), (24_000, 0.5), (40_000, 1.)]);
    let key = |w: &mut Window, later: bool| {
        let by = w.studio.nudge_value();
        w.studio.nudge_selection(nudge::What::Clips, later, by);
        w.frame(vec![]);
    };
    let (a, b) = (at(&w, 0.45, 0.1), at(&w, 0.55, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    let was = w.studio.span.clone().unwrap().range();
    key(&mut w, true);
    key(&mut w, true);
    let now = w.studio.span.clone().unwrap().range();
    // The selection goes along, so they can go on from there.
    assert_eq!(now, was.start + 2000..was.end + 2000);
    let all = frames(&w, 0);
    assert!(all.contains(&26_000) && all.contains(&9_600) && all.contains(&40_000));
    assert_eq!((w.studio.history.done(), all.len()), (2, 5));
    assert_eq!(doc(&w).tracks[0].clips, clips);
    assert!(w.studio.status.ends_with("later"), "{}", w.studio.status);
    // Never over the next one.
    w.studio.nudge.set(nudge::Value::Samples(15_000));
    let before = doc(&w).clone();
    key(&mut w, true);
    assert_eq!((doc(&w), w.studio.history.done()), (&before, 2));
    assert!(w.studio.status.contains("in the way"));
    // A range without any points moves no clips either.
    curve(&mut w, 0, &[]);
    let before = doc(&w).clone();
    key(&mut w, true);
    assert_eq!(doc(&w), &before);
    w.studio.nudge.set(nudge::Value::Samples(1000));
    // The same range made on the track is about its clips.
    let row = |w: &Window, second| {
        let there = at(w, second, 0.5);
        pos2(there.x, lane().top() - MEDIUM / 4.)
    };
    let whole = clips[0].span();
    let (a, b) = (row(&w, 0.), row(&w, 1.));
    drag(&mut w, a, b, Modifiers::NONE);
    let range = w.studio.span.clone().unwrap().range();
    assert!(
        range.start <= whole.start && range.end >= whole.end,
        "{range:?}"
    );
    key(&mut w, true);
    assert_eq!(doc(&w).tracks[0].clips[0].start, whole.start + 1000);
    Ok(())
}
#[test]
fn a_double_click_selects_between_two_points_or_the_clip() -> Result<()> {
    for tool in [Tool::Select, Tool::Smart] {
        let mut w = window(tool)?;
        curve(&mut w, 0, &[(9_600, 1.), (24_000, 0.5), (40_000, 1.)]);
        let double = |w: &mut Window, second| {
            let there = at(w, second, 0.1);
            w.frame(vec![Event::PointerMoved(there)]);
            for pressed in [true, false, true, false] {
                // Quick enough for the second click to belong to the first.
                w.time -= 0.35;
                w.frame(vec![button(there, pressed, Modifiers::NONE)]);
            }
            let span = w.studio.span.clone().unwrap();
            assert_eq!(span.tracks(), 0..=0);
            // The next one is no third click.
            w.frame(vec![]);
            w.frame(vec![]);
            span.range()
        };
        let clip = doc(&w).tracks[0].clips[0].span();
        assert_eq!(double(&mut w, 0.3), 9_600..24_000);
        assert_eq!(double(&mut w, 0.1), 0..9_600);
        let end = w.studio.end;
        assert_eq!(double(&mut w, 0.9), 40_000..end);
        assert_eq!(double(&mut w, 0.3), 9_600..24_000);
        // Both ends of what it selected move, and the slope between them.
        w.studio.nudge.own = Some(rulers::Units::Samples);
        let by = nudge::Value::Samples(1000);
        w.studio.nudge_selection(nudge::What::Clips, true, by);
        assert_eq!(frames(&w, 0), [10_600, 25_000, 40_000]);
        w.studio.preferences.whole_clips = true;
        assert_eq!(double(&mut w, 0.3), clip);
        // Without any points it is the clip as well.
        w.studio.preferences.whole_clips = false;
        curve(&mut w, 0, &[]);
        assert_eq!(double(&mut w, 0.3), clip);
    }
    Ok(())
}
#[test]
fn a_nudge_is_refused_where_an_edit_is() -> Result<()> {
    let mut w = window(Tool::Select)?;
    curve(&mut w, 0, &[(24_000, 0.5)]);
    let (a, b) = (at(&w, 0.4, 0.1), at(&w, 0.6, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    w.studio.doc.as_mut().unwrap().tracks[0].frozen = Some(Box::new(brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![],
    }));
    let before = doc(&w).clone();
    let by = nudge::Value::Samples(100);
    w.studio.nudge_selection(nudge::What::Clips, true, by);
    assert_eq!(doc(&w), &before);
    assert!(w.studio.status.contains("Unfreeze"), "{}", w.studio.status);
    // Once its lane is closed the range is one of the track.
    w.studio.doc.as_mut().unwrap().tracks[0].frozen = None;
    assert!(w.studio.nudge_points(true, by)?);
    w.studio
        .do_lanes(0, auto_lanes::Do::Only(What::Pan(PanSide::Left)));
    assert!(!w.studio.nudge_points(true, by)?);
    Ok(())
}
/// Every command for the clips of a selection.
fn for_clips() -> Vec<Action> {
    use brotools_engine::{LoopTo, Snap, Unloop};
    use edits::{Command, Cut, Paint};
    let crossfade = Action::Crossfade {
        outgoing: None,
        batch: true,
        shape: brotools_engine::FadeShape::EqualPower,
    };
    let quantize = midi_ops::Change::Transpose(brotools_engine::Pitch::By(1));
    let mut all = vec![
        Action::Split,
        Action::SeparateRange,
        Action::ToggleClipMute,
        Action::Paste,
        Action::Extend,
        Action::CompTake(0),
        Action::AudioSuite(0),
        crossfade,
    ];
    let commands = [
        Command::EditLock,
        Command::TimeLock,
        Command::Front(true),
        Command::Mute,
        Command::Color(Paint::Clips, Some([1, 2, 3])),
        Command::Split,
        Command::SeparateOnGrid(0),
        Command::Heal,
        Command::Consolidate,
        Command::Trim(Cut::ToSelection),
        Command::Trim(Cut::StartToInsertion),
        Command::Fade(true),
        Command::Crossfade,
        Command::Snap(Snap::Next),
        Command::Shift(100),
        Command::Nudge(nudge::Value::Samples(100), true),
        Command::NudgeEnd(None, true, nudge::Value::Samples(100), true),
        Command::Silence,
        Command::Group,
        Command::Ungroup { all: true },
        Command::Regroup,
        Command::Loop(LoopTo::Count(2), None),
        Command::Unloop(Unloop::Remove),
        Command::Rename(vec![((0, 0), "New".into())]),
        Command::ClearGain,
        Command::Sync,
        Command::Unsync,
        Command::Quantize,
        Command::ToMain,
        Command::Notes(quantize),
        Command::Special(special::Special::Merge),
    ];
    all.extend(commands.map(Action::Command));
    all
}
#[test]
fn commands_for_clips_are_refused_in_a_lane() -> Result<()> {
    let mut w = window(Tool::Select)?;
    curve(&mut w, 0, &[(9_600, 1.), (24_000, 0.5), (40_000, 1.)]);
    // Something to paste, from the track.
    w.studio.mark(tools::Span::over(0..=0, &(0..12_000)))?;
    w.studio.run(Action::Copy(false))?;
    let (a, b) = (at(&w, 0.3, 0.1), at(&w, 0.6, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    let span = w.studio.span.clone();
    assert!(w.studio.chosen_lane().is_some());
    let (before, steps) = (doc(&w).clone(), w.studio.history.done());
    let stays = |w: &Window, what: &str| {
        assert_eq!(doc(w), &before, "{what}");
        assert_eq!(w.studio.history.done(), steps, "{what}");
        assert_eq!(w.studio.span, span);
        assert!(
            w.studio.status.contains(CLIPS),
            "{what}: {}",
            w.studio.status
        );
    };
    for (n, a) in for_clips().into_iter().enumerate() {
        let what = format!("number {n}");
        w.studio.status.clear();
        w.studio.action(a);
        stays(&w, &what);
    }
    // By the keys, a menu that asks first, and a surface.
    w.studio.status.clear();
    w.frame(vec![Event::Paste("x".into())]);
    stays(&w, "paste");
    type Ask = fn(&mut Studio);
    let asks: [Ask; 6] = [
        Studio::ask_shift,
        Studio::ask_loop,
        Studio::ask_unloop,
        Studio::ask_grid,
        Studio::ask_names,
        Studio::open_strip,
    ];
    for (n, ask) in asks.into_iter().enumerate() {
        w.studio.status.clear();
        ask(&mut w.studio);
        stays(&w, &format!("dialog {n}"));
        assert!(w.studio.editing.dialog.is_none() && w.studio.editing.strip.is_none());
    }
    w.studio.status.clear();
    w.studio.button(brotools_surface::Button::Separate);
    stays(&w, "surface");
    // What is not about clips goes on.
    w.studio.run(Action::Select(edits::Select::Halve))?;
    assert!(w.studio.chosen_lane().is_some());
    w.studio.run(Action::Seek(100))?;
    w.studio
        .run(edits::Command::Color(edits::Paint::Tracks, Some([1, 2, 3])).into())?;
    assert_ne!(doc(&w), &before);
    Ok(())
}
#[test]
fn commands_for_clips_work_again_on_the_track() -> Result<()> {
    for (n, a) in for_clips().into_iter().enumerate() {
        let mut w = window(Tool::Select)?;
        let (from, to) = (at(&w, 0.3, 0.1), at(&w, 0.6, 0.1));
        drag(&mut w, from, to, Modifiers::NONE);
        assert!(w.studio.chosen_lane().is_some());
        let row = |w: &Window, second| {
            let there = at(w, second, 0.5);
            pos2(there.x, lane().top() - MEDIUM / 4.)
        };
        let (from, to) = (row(&w, 0.3), row(&w, 0.6));
        drag(&mut w, from, to, Modifiers::NONE);
        let what = format!("number {n}");
        let before = doc(&w).clone();
        let changes = matches!(a, Action::SeparateRange);
        w.studio.action(a);
        assert!(!w.studio.status.contains(CLIPS), "{what}");
        assert!(!changes || doc(&w) != &before, "{what}");
    }
    Ok(())
}
#[test]
fn a_command_on_another_track_lets_go_of_the_lane() -> Result<()> {
    let mut w = window(Tool::Select)?;
    let (a, b) = (at(&w, 0.3, 0.1), at(&w, 0.6, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    w.studio.reselect(edits::Select::ExtendDown)?;
    // More than the track of the lane, so this is about clips.
    assert!(w.studio.chosen_lane().is_none());
    w.studio.run(Action::Duplicate)?;
    assert!(!w.studio.in_lane());
    Ok(())
}
#[test]
fn an_earlier_selection_comes_back_with_its_lane() -> Result<()> {
    let mut w = window(Tool::Select)?;
    curve(&mut w, 0, &[(9_600, 1.), (24_000, 0.5), (40_000, 1.)]);
    let (a, b) = (at(&w, 0.45, 0.1), at(&w, 0.55, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    w.frame(vec![]);
    let own = w.studio.span.clone();
    let row = |w: &Window, second| {
        let there = at(w, second, 0.5);
        pos2(there.x, lane().top() - MEDIUM / 4.)
    };
    let (a, b) = (row(&w, 0.1), row(&w, 0.8));
    drag(&mut w, a, b, Modifiers::NONE);
    w.frame(vec![]);
    assert!(!w.studio.in_lane());
    w.studio.reselect(edits::Select::Restore)?;
    w.frame(vec![]);
    assert_eq!(w.studio.span, own);
    w.studio.reselect(edits::Select::Restore)?;
    assert!(!w.studio.in_lane());
    Ok(())
}

/// The same part of the first track, in its lane or on the track itself.
fn choice(w: &Window, lane: bool) -> tools::Span {
    let own = w.studio.auto_lanes.id(0, What::Volume);
    let own = own.filter(|_| lane);
    assert_eq!(own.is_some(), lane);
    tools::Span::over(0..=0, &(12_000..36_000)).in_lane(own)
}
#[test]
fn undo_and_redo_bring_a_selection_back_with_its_lane() -> Result<()> {
    for lane in [true, false] {
        let mut w = window(Tool::Select)?;
        curve(&mut w, 0, &[(24_000, 0.5)]);
        // A step that changes clips, made with one of the two selected.
        w.studio.mark(choice(&w, lane))?;
        w.frame(vec![]);
        w.studio
            .run(Action::Edge(0, 0, tools::Zone::TrimStart, 1_000))?;
        w.studio.span = Some(choice(&w, lane));
        w.frame(vec![]);
        for back in [false, true] {
            // The other one is selected when it is undone or done again.
            w.studio.mark(choice(&w, !lane))?;
            w.frame(vec![]);
            w.studio.run(Action::Undo(back))?;
            assert_eq!(w.studio.span, Some(choice(&w, lane)), "{lane} {back}");
            assert_eq!(w.studio.in_lane(), lane);
        }
        // A closed lane does not leave its range to the clips.
        w.studio.mark(choice(&w, !lane))?;
        w.studio.do_lanes(0, auto_lanes::Do::Hide);
        w.frame(vec![]);
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.span.is_none(), lane);
    }
    Ok(())
}
#[test]
fn a_selection_that_cannot_come_back_leaves_the_lane_alone() -> Result<()> {
    let mut w = window(Tool::Select)?;
    w.studio.selection = Some((0, 0));
    w.frame(vec![]);
    w.studio.selection = None;
    w.studio.mark(choice(&w, true))?;
    w.frame(vec![]);
    w.studio.editing.lose();
    let own = w.studio.span.clone();
    assert!(w.studio.reselect(edits::Select::Restore).is_err());
    assert_eq!(w.studio.span, own);
    let before = doc(&w).clone();
    w.studio.action(Action::ClearRange);
    assert_eq!(doc(&w), &before);
    // Nor does the range of a closed lane come back as one of clips.
    w.studio.mark(tools::Span::over(1..=1, &(0..9_000)))?;
    w.frame(vec![]);
    w.studio.do_lanes(0, auto_lanes::Do::Hide);
    let own = w.studio.span.clone();
    assert!(w.studio.reselect(edits::Select::Restore).is_err());
    assert_eq!(w.studio.span, own);
    Ok(())
}
#[test]
fn the_same_time_in_a_lane_and_on_its_track_are_two_selections() -> Result<()> {
    let mut w = window(Tool::Select)?;
    for lane in [true, false] {
        w.studio.mark(choice(&w, lane))?;
        w.frame(vec![]);
    }
    for lane in [true, false] {
        w.studio.reselect(edits::Select::Restore)?;
        w.frame(vec![]);
        assert_eq!(w.studio.in_lane(), lane);
    }
    Ok(())
}
#[test]
fn a_closed_lane_does_not_take_its_selection_back() -> Result<()> {
    for close in [
        auto_lanes::Do::Toggle,
        auto_lanes::Do::Hide,
        auto_lanes::Do::HideAll,
    ] {
        let mut w = window(Tool::Select)?;
        w.studio.mark(choice(&w, true))?;
        w.studio.do_lanes(0, close);
        assert!(!w.studio.in_lane());
        w.studio.do_lanes(0, auto_lanes::Do::Toggle);
        w.frame(vec![]);
        assert!(w.studio.auto_lanes.id(0, What::Volume).is_some());
        assert!(!w.studio.in_lane());
    }
    let mut w = window(Tool::Select)?;
    w.studio.mark(choice(&w, true))?;
    let id = w.studio.auto_lanes.id(0, What::Volume).unwrap();
    w.studio.do_lanes(0, auto_lanes::Do::Remove(id));
    assert!(!w.studio.in_lane());
    Ok(())
}
#[test]
fn points_stay_in_the_session() -> Result<()> {
    let mut w = window(Tool::Select)?;
    let end = w.studio.end;
    curve(&mut w, 0, &[(9_600, 1.), (end - 100, 0.5)]);
    let id = w.studio.auto_lanes.id(0, What::Volume);
    let last = tools::Span::over(0..=0, &(end - 2_000..end)).in_lane(id);
    w.studio.mark(last.clone())?;
    let before = doc(&w).clone();
    let by = nudge::Value::Samples(1_000);
    assert!(w.studio.nudge_points(true, by).is_err());
    assert_eq!((doc(&w), &w.studio.span), (&before, &Some(last)));
    assert!(w.studio.nudge_points(false, by)?);
    // Back to the very end is still in it.
    assert!(w.studio.nudge_points(true, by)?);
    Ok(())
}
#[test]
fn only_the_notes_of_a_midi_editor_are_meant_beside_a_lane() -> Result<()> {
    use midi_ops::Change;
    let mut w = window(Tool::Select)?;
    w.studio.mark(choice(&w, true))?;
    let how = |starts, audio| {
        midi_ops::Settings::only(starts, audio, brotools_engine::midi::Grid::Samples(10_000))
    };
    let means = |change: Change| {
        let (own, sound, _) = change.both().unwrap();
        sound && !own
    };
    assert!(means(how(false, true)) && !means(how(true, true)) && !means(how(true, false)));
    // With a MIDI Editor used last.
    let track = w.studio.doc.as_ref().unwrap().tracks.len();
    let mut next = doc(&w).clone();
    let event = |tick, status: u8, data: &[u8]| brotools_engine::midi::Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
        was: None,
    };
    let mut keys = brotools_engine::Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(brotools_engine::midi::MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: vec![
            event(100, 0x90, &[60, 64]),
            event(300, 0x80, &[60, 0]),
            event(960, 0xff, &[]),
        ]
        .into(),
    });
    next.tracks.push(keys);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(next, path, pool)?;
    w.studio.mark(choice(&w, true))?;
    w.studio.open_midi_editor(track);
    let mut ed = w.studio.editors.open.pop().unwrap();
    ed.hand.time(Some(0..48_000));
    w.studio.note_turn(&mut ed);
    w.studio.editors.open.push(ed);
    assert!(matches!(
        w.studio.chosen_notes(),
        Some((midi_editor::Source::Window(_), _))
    ));
    assert!(w.studio.in_lane());
    let before = doc(&w).clone();
    w.studio
        .action(edits::Command::Notes(how(false, true)).into());
    assert!(w.studio.status.contains(CLIPS), "{}", w.studio.status);
    assert_eq!(doc(&w), &before);
    w.studio
        .action(edits::Command::Notes(how(true, false)).into());
    assert!(!w.studio.status.contains("Error"), "{}", w.studio.status);
    assert_eq!(doc(&w).tracks[..track], before.tracks[..track]);
    assert_ne!(doc(&w), &before);
    Ok(())
}
/// A lane that shows another control is another lane to an earlier selection.
#[test]
fn an_earlier_selection_does_not_move_points_of_another_control() -> Result<()> {
    let other = What::Mute;
    for undo in [false, true] {
        let mut w = window(Tool::Select)?;
        curve(&mut w, 0, &[(24_000, 0.5)]);
        w.studio.mark(choice(&w, true))?;
        w.frame(vec![]);
        if undo {
            w.studio
                .run(Action::Edge(0, 0, tools::Zone::TrimStart, 1_000))?;
            w.frame(vec![]);
        }
        w.studio.mark(tools::Span::over(1..=1, &(0..9_000)))?;
        w.frame(vec![]);
        let id = w.studio.auto_lanes.id(0, What::Volume).unwrap();
        w.studio.do_lanes(0, auto_lanes::Do::Turn(id, other));
        let now = w.studio.auto_lanes.id(0, other).unwrap();
        assert_ne!(now, id);
        match undo {
            true => w.studio.run(Action::Undo(false))?,
            false => assert!(w.studio.reselect(edits::Select::Restore).is_err()),
        }
        assert!(!w.studio.in_lane());
        // The same control again is no change.
        w.studio.do_lanes(0, auto_lanes::Do::Turn(now, other));
        assert_eq!(w.studio.auto_lanes.id(0, other), Some(now));
        // What is selected in a lane while it is turned stays there.
        let span = tools::Span::over(0..=0, &(12_000..36_000));
        w.studio.mark(span.in_lane(Some(now)))?;
        w.studio
            .do_lanes(0, auto_lanes::Do::Turn(now, What::Volume));
        let lane = w.studio.chosen_lane().unwrap();
        assert_eq!((lane.0, lane.2), (0, What::Volume));
        assert_ne!(lane.1, now);
    }
    Ok(())
}
#[test]
fn zoom_toggle_does_not_bring_back_the_range_of_a_closed_lane() -> Result<()> {
    for reopens in [false, true] {
        let mut w = window(Tool::Select)?;
        w.studio.zooming.toggle.choices.collapse = true;
        w.studio.mark(choice(&w, true))?;
        w.frame(vec![]);
        w.studio.toggle_zoom();
        // The insertion point is in the lane as well, until that is closed.
        assert!(w.studio.in_lane() && !w.studio.ranged());
        w.studio.do_lanes(0, auto_lanes::Do::Hide);
        assert!(!w.studio.in_lane());
        if reopens {
            w.studio.do_lanes(0, auto_lanes::Do::Toggle);
        }
        w.studio.toggle_zoom();
        let span = w.studio.span.clone().unwrap();
        assert_eq!(span.range(), 12_000..36_000);
        assert!(!w.studio.in_lane());
    }
    // With the lane open all along, it is one of points as before.
    let mut w = window(Tool::Select)?;
    w.studio.zooming.toggle.choices.collapse = true;
    w.studio.mark(choice(&w, true))?;
    w.studio.toggle_zoom();
    w.studio.toggle_zoom();
    assert!(w.studio.in_lane());
    Ok(())
}
#[test]
fn a_mute_is_not_edited_by_hand_in_its_lane() -> Result<()> {
    let mut w = window(Tool::Select)?;
    let id = w.studio.auto_lanes.id(0, What::Volume).unwrap();
    w.studio.do_lanes(0, auto_lanes::Do::Turn(id, What::Mute));
    let lane = w.studio.auto_lanes.id(0, What::Mute);
    w.studio.mark(choice_in(lane))?;
    let before = doc(&w).clone();
    let by = nudge::Value::Samples(100);
    let told = w.studio.nudge_points(true, by).unwrap_err().to_string();
    assert_eq!(told, MUTES);
    assert_eq!(doc(&w), &before);
    Ok(())
}
fn choice_in(lane: Option<u64>) -> tools::Span {
    tools::Span::over(0..=0, &(12_000..36_000)).in_lane(lane)
}
/// With a click in the volume lane of the first track.
fn clicked() -> Result<Window> {
    let mut w = window(Tool::Select)?;
    curve(&mut w, 0, &[(0, 1.), (24_000, 0.5), (40_000, 1.)]);
    let there = at(&w, 0.4, 0.1);
    click(&mut w, there, Modifiers::NONE);
    assert!(w.studio.chosen_lane().is_some() && !w.studio.ranged());
    assert!(w.studio.cursor.abs_diff(19_200) < 200);
    Ok(w)
}
/// A place on the track above the lane.
fn on_row(w: &Window, second: f32) -> Pos2 {
    pos2(at(w, second, 0.5).x, lane().top() - MEDIUM / 4.)
}
fn key(w: &mut Window, key: egui::Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        w.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }]);
    }
}
fn clips(w: &Window) -> Vec<Vec<brotools_engine::Clip>> {
    doc(w).tracks.iter().map(|t| t.clips.clone()).collect()
}
/// Select All and Delete, by the keys, change this and nothing else.
fn deletes_points(w: &mut Window, points: bool) {
    let (was, steps) = (clips(w), w.studio.history.done());
    let curves = frames(w, 0);
    assert_eq!(w.studio.in_lane(), points);
    key(w, egui::Key::A, COMMAND);
    assert!(w.studio.ranged());
    key(w, egui::Key::Delete, Modifiers::NONE);
    assert!(!w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert_eq!(clips(w) == was, points);
    assert_eq!(frames(w, 0).is_empty(), points && !curves.is_empty());
    assert_eq!(w.studio.history.done(), steps + 1);
}
#[test]
fn click_select_all_and_delete_take_the_points_and_no_clip() -> Result<()> {
    let mut w = clicked()?;
    let before = doc(&w).clone();
    deletes_points(&mut w, true);
    // Undo and redo stay in the lane as well.
    w.studio.action(Action::Undo(false));
    assert_eq!(doc(&w), &before);
    assert!(w.studio.in_lane());
    w.studio.action(Action::Undo(true));
    assert!(frames(&w, 0).is_empty() && w.studio.in_lane());
    // So does playback that has been and gone.
    let mut w = clicked()?;
    for a in [Action::Home, Action::Seek(9_000), Action::Stop] {
        w.studio.action(a);
        assert_eq!(
            w.studio.span.as_ref().unwrap().range().start,
            w.studio.cursor
        );
    }
    deletes_points(&mut w, true);
    Ok(())
}
#[test]
fn a_click_alone_deletes_nothing() -> Result<()> {
    let mut w = clicked()?;
    let before = doc(&w).clone();
    for a in [
        Action::Delete,
        Action::Copy(true),
        Action::Copy(false),
        Action::Duplicate,
        Action::Split,
        edits::Command::Delete.into(),
        edits::Command::Repeat(1).into(),
    ] {
        w.studio.status.clear();
        w.studio.action(a);
        assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
        assert_eq!((doc(&w), w.studio.history.done()), (&before, 0));
    }
    w.studio.ask_repeat();
    assert!(w.studio.editing.dialog.is_none());
    Ok(())
}
#[test]
fn a_paste_goes_where_the_lane_was_clicked() -> Result<()> {
    let mut w = clicked()?;
    let (a, b) = (at(&w, 0.45, 0.1), at(&w, 0.55, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    w.studio.action(Action::Copy(false));
    let was = clips(&w);
    for to_current in [false, true] {
        let there = at(&w, 0.1, 0.1);
        click(&mut w, there, Modifiers::NONE);
        let from = w.studio.cursor;
        w.studio.action(match to_current {
            true => edits::Command::Special(special::Special::ToCurrent).into(),
            false => Action::Paste,
        });
        near(level(&w, 0, from + 2_400), 0.5);
        assert!(w.studio.in_lane() && w.studio.span.as_ref().unwrap().range().start == from);
        w.studio.action(Action::Undo(false));
    }
    // Clips are not pasted there, and are again after a click on the track.
    let (a, b) = (on_row(&w, 0.1), on_row(&w, 0.2));
    drag(&mut w, a, b, Modifiers::NONE);
    w.studio.action(Action::Copy(false));
    let there = at(&w, 0.6, 0.1);
    click(&mut w, there, Modifiers::NONE);
    w.studio.action(Action::Paste);
    assert!(w.studio.status.contains(CLIPS) && clips(&w) == was);
    let there = on_row(&w, 0.6);
    click(&mut w, there, Modifiers::NONE);
    w.studio.selection = None;
    w.studio.action(Action::Paste);
    assert!(!w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert_ne!(clips(&w), was);
    Ok(())
}
#[test]
fn a_click_or_selection_elsewhere_leaves_the_lane() -> Result<()> {
    type Way = fn(&mut Window);
    let ways: [(&str, Way); 7] = [
        ("click on the track", |w| {
            let there = on_row(w, 0.4);
            click(w, there, Modifiers::NONE);
        }),
        ("range on the track", |w| {
            let (a, b) = (on_row(w, 0.2), on_row(w, 0.5));
            drag(w, a, b, Modifiers::NONE);
        }),
        ("clip", |w| {
            w.studio.tool = Tool::Grab;
            let there = on_row(w, 0.4);
            click(w, there, Modifiers::NONE);
        }),
        ("name of the track", |w| {
            w.studio.click_name(0, Modifiers::NONE);
        }),
        ("escape", |w| key(w, egui::Key::Escape, Modifiers::NONE)),
        ("lane closed", |w| {
            w.studio.do_lanes(0, auto_lanes::Do::Hide);
            // It does not come back with the lane.
            w.studio.do_lanes(0, auto_lanes::Do::Toggle);
        }),
        ("all lanes closed", |w| {
            w.studio.do_lanes(0, auto_lanes::Do::HideAll);
        }),
    ];
    for (what, way) in ways {
        let mut w = clicked()?;
        way(&mut w);
        w.frame(vec![]);
        assert!(!w.studio.in_lane(), "{what}");
        assert_eq!(w.studio.paste_target, Some(0), "{what}");
        let all = w.studio.span.is_some();
        deletes_points(&mut w, false);
        assert!(all || !w.studio.in_lane(), "{what}");
    }
    Ok(())
}
#[test]
fn a_command_works_again_after_a_click_on_the_track() -> Result<()> {
    for (n, a) in for_clips().into_iter().enumerate() {
        let mut w = clicked()?;
        let there = on_row(&w, 0.4);
        click(&mut w, there, Modifiers::NONE);
        w.studio.status.clear();
        w.studio.action(a);
        assert!(!w.studio.status.contains(CLIPS), "number {n}");
    }
    Ok(())
}
#[test]
fn the_arrows_leave_a_lane_and_tab_and_the_ruler_stay_in_it() -> Result<()> {
    // Tab only goes along the track.
    let mut w = clicked()?;
    let step = |back, extend| tabbing::Step { back, extend };
    w.studio.go_to(&[step(false, false)], vec![0, 30_000])?;
    assert!(w.studio.in_lane() && w.studio.cursor == 30_000);
    w.studio.go_to(&[step(true, true)], vec![0, 30_000])?;
    assert!(w.studio.in_lane() && w.studio.ranged());
    w.studio.go_to(&[step(false, false)], vec![0, 30_000])?;
    deletes_points(&mut w, true);
    // As does a click in the ruler, and a nudge.
    let mut w = clicked()?;
    let there = pos2(at(&w, 0.7, 0.).x, tracks::Show::default().rulers() / 2.);
    click(&mut w, there, Modifiers::NONE);
    assert!(w.studio.in_lane() && w.studio.cursor.abs_diff(33_600) < 200);
    let from = w.studio.cursor;
    let by = nudge::Value::Samples(100);
    w.studio.nudge_selection(nudge::What::Clips, true, by);
    assert_eq!(w.studio.cursor, from + 100);
    assert_eq!(frames(&w, 0), [0, 24_000, 40_000]);
    deletes_points(&mut w, true);
    // Another track is not this lane, nor is this one after it.
    let mut w = clicked()?;
    w.studio.action(Action::Select(edits::Select::Down));
    assert!(!w.studio.in_lane() && w.studio.paste_target == Some(1));
    w.studio.action(Action::Select(edits::Select::Up));
    assert!(!w.studio.in_lane() && w.studio.paste_target == Some(0));
    let mut w = clicked()?;
    w.studio.action(Action::Select(edits::Select::ExtendDown));
    assert!(!w.studio.in_lane());
    Ok(())
}
#[test]
fn a_clicked_lane_that_is_turned_goes_on_with_the_new_control() -> Result<()> {
    let mut w = clicked()?;
    let (_, id, _) = w.studio.chosen_lane().unwrap();
    w.studio.do_lanes(0, auto_lanes::Do::Turn(id, What::Mute));
    let (track, new, what) = w.studio.chosen_lane().unwrap();
    assert!((track, what) == (0, What::Mute) && new != id);
    let before = doc(&w).clone();
    // It has no points, and those of the volume are not meant.
    w.studio.select_all();
    w.studio.action(Action::Delete);
    assert!(w.studio.status.starts_with("Error"));
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn a_track_that_goes_takes_its_clicked_lane_along() -> Result<()> {
    let mut w = clicked()?;
    w.studio.hide(|d| d.set_hidden(&[0].into(), true))?;
    w.frame(vec![]);
    assert!(!w.studio.in_lane() && w.studio.chosen_lane().is_none());
    w.studio.hide(|d| d.set_hidden(&[0].into(), false))?;
    assert!(!w.studio.in_lane());
    // Another track that is hidden changes nothing.
    let mut w = clicked()?;
    w.studio.hide(|d| d.set_hidden(&[1].into(), true))?;
    assert!(w.studio.in_lane());
    let mut w = clicked()?;
    w.studio.rework("", |d, _, _| {
        d.delete_tracks(&[0].into(), false)?;
        Ok(Default::default())
    })?;
    w.frame(vec![]);
    assert!(!w.studio.in_lane() && w.studio.chosen_lane().is_none());
    // Opening another session, here the same file again.
    let mut w = clicked()?;
    w.studio.saved = w.studio.doc.clone();
    w.studio.run(Action::Open(w.studio.path.clone()))?;
    assert!(!w.studio.in_lane() && w.studio.span.is_none());
    Ok(())
}
#[test]
fn undo_and_restore_after_a_click_in_a_lane() -> Result<()> {
    // An edit of a clip, then a click in the lane, then undo and redo: each
    // goes back to what was selected at the time.
    let mut w = window(Tool::Select)?;
    let (a, b) = (on_row(&w, 0.2), on_row(&w, 0.4));
    drag(&mut w, a, b, Modifiers::NONE);
    w.studio.action(Action::SeparateRange);
    w.frame(vec![]);
    let there = at(&w, 0.6, 0.1);
    click(&mut w, there, Modifiers::NONE);
    assert!(w.studio.in_lane());
    w.studio.action(Action::Undo(false));
    assert!(!w.studio.in_lane() && w.studio.ranged());
    // Restore brings the range on the track back, and not the lane.
    click(&mut w, there, Modifiers::NONE);
    w.frame(vec![]);
    w.studio.reselect(edits::Select::Restore)?;
    assert!(!w.studio.in_lane() && w.studio.ranged());
    // A step made in the clicked lane does not bring a closed one back.
    let mut w = clicked()?;
    w.studio.select_all();
    w.studio.action(Action::Delete);
    w.studio.do_lanes(0, auto_lanes::Do::Hide);
    w.studio.action(Action::Undo(false));
    assert!(!w.studio.in_lane() && w.studio.chosen_lane().is_none());
    w.studio.action(Action::Undo(true));
    assert!(!w.studio.in_lane());
    Ok(())
}
#[test]
fn zoom_toggle_stays_in_a_clicked_or_turned_lane() -> Result<()> {
    for collapse in [false, true] {
        let mut w = clicked()?;
        w.studio.zooming.toggle.choices.collapse = collapse;
        w.studio.toggle_zoom();
        w.frame(vec![]);
        assert!(w.studio.in_lane());
        w.studio.toggle_zoom();
        w.frame(vec![]);
        deletes_points(&mut w, true);
    }
    // The range that was collapsed goes along when its lane is turned.
    let mut w = window(Tool::Select)?;
    w.studio.zooming.toggle.choices.collapse = true;
    w.studio.mark(choice(&w, true))?;
    w.studio.toggle_zoom();
    let (_, id, _) = w.studio.chosen_lane().unwrap();
    w.studio.do_lanes(0, auto_lanes::Do::Turn(id, What::Mute));
    w.studio.toggle_zoom();
    assert_eq!(w.studio.chosen_lane().unwrap().2, What::Mute);
    assert!(w.studio.ranged());
    // On the track a point left by a collapsed range is one of the track.
    let mut w = window(Tool::Select)?;
    w.studio.zooming.toggle.choices.collapse = true;
    w.studio.mark(choice(&w, false))?;
    w.studio.toggle_zoom();
    assert!(!w.studio.in_lane());
    Ok(())
}

#[path = "lane_use_tests.rs"]
mod lane_use;
/// Automation stays with the track, and so does what is selected in it.
#[test]
fn a_selection_in_a_lane_outlasts_another_playlist() -> Result<()> {
    let mut w = window(Tool::Select)?;
    curve(&mut w, 0, &[(9_600, 1.), (24_000, 0.5), (40_000, 1.)]);
    let (a, b) = (at(&w, 0.45, 0.1), at(&w, 0.55, 0.1));
    drag(&mut w, a, b, Modifiers::NONE);
    let was = w.studio.span.clone().unwrap();
    assert!(was.lane().is_some());
    let fresh = playlists::Act::Fresh {
        copy: false,
        every: false,
    };
    w.studio.track_do_on(0, board::Do::Playlist(fresh));
    assert!(doc(&w).tracks[0].clips.is_empty(), "{}", w.studio.status);
    assert_eq!(w.studio.span, Some(was));
    assert!(w.studio.chosen_lane().is_some());
    Ok(())
}
