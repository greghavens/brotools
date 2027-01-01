use super::super::{tools::tests::Window, tracks::MEDIUM};
use super::*;
use brotools_engine::{GainPoint, Pan, PanPoint, PanSide, Send, Track};
use egui::{Event, PointerButton};

fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
fn points(all: &[(u64, f32, bool)]) -> brotools_engine::Points {
    let point = |&(frame, gain, step)| GainPoint { frame, gain, step };
    all.iter().map(point).collect()
}
fn hit(w: &mut Window, pos: Pos2, button: PointerButton, modifiers: egui::Modifiers) {
    w.frame(vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        let event = Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        };
        w.run(vec![event], modifiers);
    }
    w.frame(vec![]);
}
fn click(w: &mut Window, pos: Pos2) {
    hit(w, pos, PointerButton::Primary, Default::default());
}
fn top() -> f32 {
    tracks::Show::default().rulers()
}
/// The button of a track, with so much height of lanes above it.
fn button(track: usize, lanes: f32) -> Pos2 {
    pos2(6., top() + (track + 1) as f32 * MEDIUM + lanes - 11.)
}
fn whats(w: &Window, i: usize) -> Vec<What> {
    w.studio
        .auto_lanes
        .shown(i)
        .iter()
        .map(|l| l.what)
        .collect()
}
/// Any edit but one that only shows or folds tracks takes this way.
fn edit(w: &mut Window, change: impl FnOnce(&mut Session) -> Result<()>) -> Result<()> {
    let mut next = doc(w).clone();
    change(&mut next)?;
    let studio = &mut w.studio;
    studio.refresh(next, studio.path.clone(), studio.pool.clone())
}
fn with_send(w: &mut Window) -> Result<()> {
    edit(w, |d| {
        d.tracks.push(Track::auxiliary("Verb".into()));
        let send = |bus: &str| Send {
            bus: bus.into(),
            gain: 0.5,
            ..Default::default()
        };
        d.tracks.push(Track::auxiliary("Echo".into()));
        d.tracks[0].routing.sends = vec![send("Verb"), send("Echo")];
        Ok(())
    })
}

#[test]
fn the_button_opens_and_closes_the_lanes() -> Result<()> {
    let mut w = Window::new()?;
    click(&mut w, button(0, 0.));
    assert_eq!(whats(&w, 0), [What::Volume]);
    assert_eq!(w.studio.auto_lanes.high(0), USUAL);
    // The next track is below them, and has lanes of its own.
    click(&mut w, button(1, USUAL));
    assert_eq!(whats(&w, 1), [What::Volume]);
    click(&mut w, button(0, 0.));
    assert!(whats(&w, 0).is_empty() && !whats(&w, 1).is_empty());
    assert_eq!(w.studio.auto_lanes.high(0), 0.);
    // Nothing of it is an edit.
    assert_eq!(w.studio.history.done(), 0);
    Ok(())
}
#[test]
fn suspended_lane_follows_the_control_across_views_and_undo() -> Result<()> {
    let mut w = Window::new()?;
    with_send(&mut w)?;
    edit(&mut w, |doc| {
        doc.grouping
            .groups
            .push(brotools_engine::Group::new(1, "Band"));
        for t in &mut doc.tracks[..2] {
            t.props.groups.insert(1);
        }
        Ok(())
    })?;
    click(&mut w, button(0, 0.));
    let name = pos2(54., top() + MEDIUM + 10.);
    let key = egui::Modifiers::COMMAND;
    let suspended = |w: &Window, i| What::Volume.suspended(&doc(w).tracks[i]);
    hit(&mut w, name, PointerButton::Primary, key);
    assert!(suspended(&w, 0) && suspended(&w, 1));
    assert!(!What::Send(0).suspended(&doc(&w).tracks[0]));
    w.studio.run(Action::Undo(false))?;
    assert!(!suspended(&w, 0) && !suspended(&w, 1));
    w.studio.run(Action::Undo(true))?;
    assert!(suspended(&w, 0) && suspended(&w, 1));
    w.studio.choose_track_view(0, Some(What::Volume));
    w.frame(vec![]);
    let view = pos2(54., top() + 47.);
    hit(&mut w, view, PointerButton::Primary, key);
    assert!(!suspended(&w, 0) && !suspended(&w, 1));
    let alone = egui::Modifiers {
        ctrl: true,
        mac_cmd: true,
        ..key
    };
    w.studio.suspend_lane(0, What::Volume, alone)?;
    assert!(suspended(&w, 0) && !suspended(&w, 1));
    w.studio
        .suspend_lane(0, What::Mute, key | egui::Modifiers::SHIFT)?;
    assert!(What::Send(1).suspended(&doc(&w).tracks[0]));
    w.studio
        .suspend_lane(0, What::Volume, key | egui::Modifiers::ALT)?;
    assert!(doc(&w).tracks.iter().all(|t| !What::Volume.suspended(t)));
    assert!(What::Mute.suspended(&doc(&w).tracks[1]));
    Ok(())
}
#[test]
fn the_buttons_of_a_lane_add_and_remove() -> Result<()> {
    let mut w = Window::new()?;
    with_send(&mut w)?;
    click(&mut w, button(0, 0.));
    let more = pos2(134., top() + MEDIUM + 10.);
    let less = more - vec2(14., 0.);
    for _ in 0..2 {
        click(&mut w, more);
    }
    let all = What::lanes(&doc(&w).tracks[0]);
    let shown = whats(&w, 0);
    assert_eq!(shown.len(), 3);
    let ids = |w: &Window| {
        w.studio
            .auto_lanes
            .shown(0)
            .iter()
            .map(|l| l.id)
            .collect::<Vec<_>>()
    };
    let before = ids(&w);
    let first = pos2(6., top() + MEDIUM + 8.);
    w.drag(first, pos2(6., top() + MEDIUM - 20.));
    assert_eq!(ids(&w), before);
    let taller = USUAL + 16.;
    w.studio.do_lanes(0, Do::High(Some(before[0]), taller));

    let last = pos2(6., top() + MEDIUM + 2. * USUAL + taller - 8.);
    w.drag(first, last);
    assert_eq!(ids(&w), [before[1], before[2], before[0]]);
    assert_eq!(w.studio.auto_lanes.shown(0)[2].high, taller);
    w.drag(last, first);
    w.studio.do_lanes(0, Do::High(Some(before[0]), USUAL));
    assert_eq!(ids(&w), before);
    assert!(shown.iter().all(|what| all.contains(what)));
    assert_eq!(shown.iter().filter(|w| **w == What::Volume).count(), 1);
    click(&mut w, less);
    assert_eq!(whats(&w, 0), shown[1..]);
    // One key hides those of the track, and another those of all.
    let (command, alt) = (egui::Modifiers::COMMAND, egui::Modifiers::ALT);
    let command = egui::Modifiers {
        ctrl: !cfg!(target_os = "macos"),
        ..command
    };
    hit(&mut w, less, PointerButton::Primary, command);
    assert!(whats(&w, 0).is_empty());
    click(&mut w, button(0, 0.));
    assert_eq!(whats(&w, 0), shown[1..]);
    click(&mut w, button(1, USUAL * 2.));
    hit(&mut w, less, PointerButton::Primary, alt);
    assert!(whats(&w, 0).is_empty() && whats(&w, 1).is_empty());
    Ok(())
}
#[test]
fn a_track_offers_what_it_has() -> Result<()> {
    let mut track = Track::auxiliary("Bus".into());
    track.pan = None;
    let mut lanes = Lanes::default();
    let mut session = blank();
    session.tracks = vec![track.clone()];
    lanes.initial_views(&session);
    assert_eq!(lanes.view(0), Some(What::Volume));
    lanes.act(&session, 0, Do::View(None), None)?;
    lanes.initial_views(&session);
    assert_eq!(lanes.view(0), None);
    assert_eq!(What::lanes(&track), [What::Volume, What::Mute]);
    let one = Pan {
        left: 0.,
        right: None,
        center: -3.,
    };
    track.pan = Some(one);
    let (left, right) = (What::Pan(PanSide::Left), What::Pan(PanSide::Right));
    assert_eq!(What::lanes(&track), [What::Volume, What::Mute, left]);
    assert_eq!(left.name(&track), "pan");
    track.pan = Some(Pan {
        right: Some(1.),
        ..one
    });
    assert_eq!(What::lanes(&track), [What::Volume, What::Mute, left, right]);
    assert_eq!(
        (left.name(&track), right.name(&track)),
        ("pan left".into(), "pan right".into())
    );
    let bus = "Verb".into();
    track.routing.sends = vec![Send {
        bus,
        pan: Some(one),
        ..Default::default()
    }];
    let (level, pan) = (What::Send(0), What::SendPan(0, PanSide::Left));
    let own = [What::Volume, What::Mute, left, right];
    let sent = [level, What::SendMute(0), pan];
    assert_eq!(What::lanes(&track), [&own[..], &sent].concat());
    assert_eq!(What::Mute.name(&track), "mute");
    assert_eq!(What::SendMute(0).name(&track), "A Verb mute");
    assert_eq!(
        (level.name(&track), pan.name(&track)),
        ("A Verb level".into(), "A Verb pan".into())
    );
    track.props.vca = Some(brotools_engine::Vca { group: None });
    assert_eq!(What::lanes(&track), [What::Volume, What::Mute]);
    Ok(())
}
#[test]
fn only_lanes_with_automation_are_chosen() -> Result<()> {
    let mut w = Window::new()?;
    with_send(&mut w)?;
    w.studio.do_lanes(0, Do::Automated);
    assert_eq!(w.studio.status, "There is no automation to show");
    assert!(whats(&w, 0).is_empty());
    let track = &mut w.studio.doc.as_mut().unwrap().tracks[0];
    track.gain_points = points(&[(10_000, 1., false), (20_000, 0.5, false)]);
    track.pan = Some(Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    });
    let side = |frame, left| PanPoint {
        frame,
        left,
        right: Some(1.),
        step: false,
    };
    track.pan_points = vec![side(0, -1.), side(4_000, 0.)].into();
    track.routing.sends[1].gain_points = points(&[(30_000, 1., false)]);
    w.studio.do_lanes(0, Do::Automated);
    // The right side never moves.
    let left = What::Pan(PanSide::Left);
    assert_eq!(whats(&w, 0), [What::Volume, left, What::Send(1)]);
    // A ramp counts where it has no point, and a level part does not.
    for (range, shown) in [
        (12_000..15_000, vec![What::Volume]),
        (1_000..2_000, vec![left]),
        (29_000..31_000, vec![What::Send(1)]),
    ] {
        w.studio.selection = None;
        w.studio.span = Some(tools::Span::over(0..=0, &range));
        w.studio.do_lanes(0, Do::Within);
        assert_eq!(whats(&w, 0), shown, "{range:?}");
    }
    w.studio.span = None;
    w.studio.do_lanes(0, Do::Within);
    assert_eq!(w.studio.status, "Select a range first");
    w.studio.do_lanes(0, Do::All);
    assert_eq!(whats(&w, 0), What::lanes(&doc(&w).tracks[0]));
    w.studio.do_lanes(0, Do::Only(What::Send(0)));
    assert_eq!(whats(&w, 0), [What::Send(0)]);
    Ok(())
}
#[test]
fn lanes_go_along_with_their_tracks_and_sends() -> Result<()> {
    let mut w = Window::new()?;
    with_send(&mut w)?;
    w.studio.do_lanes(0, Do::Only(What::Send(1)));
    w.studio.do_lanes(0, Do::High(None, 193.));
    w.studio.do_lanes(1, Do::Toggle);
    // The first send goes away, and the second one takes its place.
    edit(&mut w, |d| {
        d.tracks[0].routing.sends.remove(0);
        Ok(())
    })?;
    assert_eq!(whats(&w, 0), [What::Send(0)]);
    edit(&mut w, |d| {
        d.tracks.swap(0, 1);
        Ok(())
    })?;
    assert_eq!(
        (whats(&w, 0), whats(&w, 1)),
        (vec![What::Volume], vec![What::Send(0)])
    );
    assert_eq!(w.studio.auto_lanes.high(1), 193.);
    // Without its send there is nothing to show.
    edit(&mut w, |d| {
        d.tracks[1].routing.sends.clear();
        Ok(())
    })?;
    assert!(whats(&w, 1).is_empty());
    edit(&mut w, |d| {
        d.tracks.remove(0);
        Ok(())
    })?;
    assert!(whats(&w, 0).is_empty());
    w.frame(vec![]);
    // Another session begins without lanes.
    w.studio.do_lanes(0, Do::Toggle);
    let other = Window::new()?;
    let (next, pool) = (doc(&other).clone(), other.studio.pool.clone());
    w.studio.refresh(next, other.studio.path.clone(), pool)?;
    assert!(whats(&w, 0).is_empty());
    Ok(())
}
#[test]
fn a_curve_glides_and_jumps_where_its_points_say() -> Result<()> {
    let mut w = Window::new()?;
    let track = &mut w.studio.doc.as_mut().unwrap().tracks[0];
    track.gain = 0.5;
    track.gain_points = points(&[(100, 2., true), (200, 0., false), (300, 1., false)]);
    let lane = Rect::from_min_size(pos2(0., 0.), vec2(400., 100.));
    let line = |w: &Window| {
        let trace = w
            .studio
            .riding
            .trace(doc(w), 0, What::Volume, &Default::default())
            .unwrap();
        drawn(&trace, lane, &|f| f as f32, &|x| x as u64)
    };
    let (all, dots) = line(&w);
    let y = |gain: f32| height(lane, mix::throw(gain));
    assert_eq!(
        dots,
        [pos2(100., y(1.)), pos2(200., y(0.)), pos2(300., y(0.5))]
    );
    // It holds up to the second point and falls there.
    let at = all.iter().position(|p| *p == pos2(200., y(0.))).unwrap();
    assert_eq!(all[at - 1], pos2(200., y(1.)));
    assert_eq!((all[0].y, all.last().unwrap().y), (y(1.), y(0.5)));
    assert!(all.windows(2).all(|p| p[0].x <= p[1].x));
    // Many points cost no more than the lane is wide.
    let many = (0..200_000).map(|n| (n, (n % 2) as f32, false));
    let track = &mut w.studio.doc.as_mut().unwrap().tracks[0];
    track.gain_points = points(&many.collect::<Vec<_>>());
    let trace = w
        .studio
        .riding
        .trace(doc(&w), 0, What::Volume, &Default::default())
        .unwrap();
    let (all, dots) = drawn(&trace, lane, &|f| f as f32 / 500., &|x| (x * 500.) as u64);
    assert!(dots.is_empty() && all.len() < 5_000, "{}", all.len());
    Ok(())
}
#[test]
fn a_dragged_edge_changes_every_lane_of_the_track() -> Result<()> {
    let mut w = Window::new()?;
    with_send(&mut w)?;
    w.studio.do_lanes(0, Do::All);
    w.frame(vec![]);
    let count = whats(&w, 0).len() as f32;
    let first = top() + MEDIUM;
    w.drag(pos2(60., first + USUAL - 1.), pos2(60., first + 60.));
    assert_eq!(w.studio.auto_lanes.high(0), 61. * count);
    // The height of the track itself is another matter.
    assert!(w.studio.heights.is_empty());
    let id = w.studio.auto_lanes.shown(0)[0].id;
    w.studio.do_lanes(0, Do::High(Some(id), 23.));
    assert_eq!(w.studio.auto_lanes.high(0), 61. * (count - 1.) + 23.);
    Ok(())
}
#[test]
fn a_selection_is_drawn_across_the_lanes() -> Result<()> {
    let mut w = Window::new()?;
    click(&mut w, button(0, 0.));
    let to = w.at(0.6, 0, 1.) + vec2(0., USUAL / 2.);
    w.drag(w.at(0.3, 0, 0.2), to);
    let span = w.studio.span.clone().unwrap();
    assert_eq!(span.tracks().collect::<Vec<_>>(), [0]);
    let range = span.range();
    assert!(range.start.abs_diff(14_400) < 200 && range.end.abs_diff(28_800) < 200);
    w.drag(w.at(0.3, 0, 0.2), to + vec2(0., USUAL));
    let span = w.studio.span.clone().unwrap();
    assert_eq!(span.tracks().collect::<Vec<_>>(), [0, 1]);
    Ok(())
}
#[test]
fn a_view_that_fills_the_window_leaves_room_for_lanes() -> Result<()> {
    let mut w = Window::new()?;
    w.studio.do_lanes(0, Do::Toggle);
    w.frame(vec![]);
    w.drag(w.at(0.3, 0, 0.2), w.at(0.6, 0, 0.2));
    w.studio.toggle_zoom();
    let high = w.studio.heights[&0] + w.studio.auto_lanes.high(0);
    assert!((high - w.studio.zooming.deep).abs() < 1., "{high}");
    Ok(())
}
#[test]
fn a_track_is_dropped_below_the_lanes_of_the_last_one() -> Result<()> {
    let mut w = Window::new()?;
    let was = doc(&w).tracks[0].name.clone();
    w.studio.do_lanes(1, Do::Toggle);
    w.frame(vec![]);
    let name = pos2(60., top() + 9.);
    // Over the lanes it is still in the lower half of that track.
    w.drag(name, pos2(60., top() + MEDIUM * 2. + USUAL / 2.));
    assert_eq!(doc(&w).tracks[1].name, was);
    assert_eq!(whats(&w, 0), [What::Volume]);
    Ok(())
}
#[test]
fn a_track_is_dropped_on_lanes_whose_track_is_out_of_sight() -> Result<()> {
    let mut w = Window::new()?;
    edit(&mut w, |d| {
        let mut folder = Track::auxiliary("Folder".into());
        let id = 1;
        folder.props.folder = Some(brotools_engine::Folder { id, closed: false });
        d.tracks.truncate(1);
        d.tracks.insert(0, folder);
        d.tracks[1].props.within = Some(id);
        for name in ["Last", "Held"] {
            d.tracks.push(Track::auxiliary(name.into()));
        }
        Ok(())
    })?;
    w.studio.do_lanes(1, Do::Toggle);
    w.studio.do_lanes(1, Do::High(None, 577.));
    w.studio.reveal = Some(3);
    for _ in 0..3 {
        w.frame(vec![]);
    }
    // Only its lanes are left of the track in the folder. Below them are two rows.
    let foot = 600. - super::super::BOTTOM - 2. * MEDIUM;
    let pos = pos2(60., foot - 60.);
    // Nothing holds it, so it is let go right there.
    w.studio.board.drag = Some(3);
    w.frame(vec![Event::PointerMoved(pos)]);
    let names = doc(&w).tracks.iter().map(|t| t.name.clone());
    let at = names.into_iter().position(|n| n == "Held").unwrap();
    let folder = doc(&w).tracks[0].props.folder.unwrap().id;
    assert_eq!((at, doc(&w).tracks[at].props.within), (2, Some(folder)));
    Ok(())
}
#[test]
fn a_lower_edge_that_is_held_still_keeps_its_height() -> Result<()> {
    let mut w = Window::new()?;
    with_send(&mut w)?;
    w.studio.do_lanes(0, Do::All);
    w.frame(vec![]);
    let count = whats(&w, 0).len() as f32;
    let first = top() + MEDIUM;
    for (nth, to, high) in [(2., 122., 61.), (3., 3. * 43., 43.), (2., 194., 97.)] {
        let from = pos2(60., first + w.studio.auto_lanes.high(0) / count * nth - 1.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        w.frame(vec![Event::PointerMoved(from)]);
        w.frame(vec![button(from, true)]);
        let to = pos2(60., first + to);
        w.frame(vec![Event::PointerMoved(to)]);
        w.frame(vec![]);
        for _ in 0..6 {
            w.frame(vec![]);
            assert_eq!(w.studio.auto_lanes.high(0), high * count, "{nth}");
        }
        w.frame(vec![button(to, false)]);
    }
    Ok(())
}
#[test]
fn a_curve_is_right_at_every_zoom() -> Result<()> {
    let mut w = Window::new()?;
    let set = |w: &mut Window, all: &[(u64, f32, bool)]| {
        w.studio.doc.as_mut().unwrap().tracks[0].gain_points = points(all);
        let sums = riding::Sums::default();
        w.studio
            .riding
            .trace(doc(w), 0, What::Volume, &sums)
            .unwrap()
    };
    let lane = Rect::from_min_size(pos2(0., 0.), vec2(1_000., 100.));
    let y = |gain: f32| height(lane, mix::throw(gain));
    // Ten pixels for each frame, and a jump at the fiftieth.
    let trace = set(&mut w, &[(10, 1., true), (50, 0.25, false)]);
    let place = |x: f32| (x / 10.).round() as u64;
    let (all, _) = drawn(&trace, lane, &|f| f as f32 * 10., &place);
    assert!(all.windows(2).all(|p| p[0].x <= p[1].x));
    for p in &all {
        assert!(p.x >= 500. || p.y == y(1.), "{p:?}");
        assert!(p.x <= 500. || p.y == y(0.25), "{p:?}");
    }
    assert!(all[0].x <= 0. && all.last().unwrap().x >= 1_000.);
    // So many points that not all can be drawn still show how far they reach.
    let many = (0..16_000).map(|n| (n, (n % 2) as f32, false));
    let trace = set(&mut w, &many.collect::<Vec<_>>());
    let place = |x: f32| (x * 16.) as u64;
    let (all, _) = drawn(&trace, lane, &|f| f as f32 / 16., &place);
    assert!(all.len() < 9_000 && all.windows(2).all(|p| p[0].x <= p[1].x));
    for from in (0..998).step_by(2).map(|x| x as f32) {
        let part = all.iter().filter(|p| (from..from + 2.).contains(&p.x));
        let part = part.map(|p| p.y).collect::<Vec<_>>();
        assert!(part.contains(&y(0.)) && part.contains(&y(1.)), "{from}");
    }
    Ok(())
}
#[test]
fn a_jump_at_the_end_of_a_selection_is_not_in_it() -> Result<()> {
    let mut w = Window::new()?;
    for (step, inside) in [(true, false), (false, true)] {
        let track = &mut w.studio.doc.as_mut().unwrap().tracks[0];
        track.gain_points = points(&[(100, 1., step), (200, 0., false)]);
        let sums = riding::Sums::default();
        let track = &doc(&w).tracks[0];
        let there = |range| What::Volume.is_automated(track, Some(&range), &sums);
        assert_eq!(there(120..200), inside);
        assert!(there(120..201) && there(100..101) && !there(10..100) && !there(201..300));
    }
    Ok(())
}
#[test]
fn lanes_are_drawn_beside_outputs_that_tracks_play_into() -> Result<()> {
    let mut w = Window::new()?;
    edit(&mut w, |d| {
        let output = |name: &str, first| brotools_engine::HardwareOutput {
            name: name.into(),
            first,
            stereo: true,
            ..Default::default()
        };
        d.outputs = vec![output("Cans", 2), output("Desk", 4)];
        d.tracks[0].routing.sends = vec![Send {
            bus: "Cans".into(),
            gain: 0.5,
            pre_fader: true,
            ..Default::default()
        }];
        let last = d.tracks.len() - 1;
        d.tracks[last].routing.output = Some("Desk".into());
        Ok(())
    })?;
    let count = doc(&w).tracks.len();
    // As they play there are more of them than the session has.
    assert_eq!(doc(&w).heard()?.tracks.len(), count + 2);
    for i in 0..count {
        w.studio.do_lanes(i, Do::All);
    }
    w.frame(vec![]);
    let send = What::Send(0);
    assert!(whats(&w, 0).contains(&send));
    assert!(send.name(&doc(&w).tracks[0]).contains("Cans"));
    assert!((0..count).all(|i| w.studio.auto_lanes.high(i) > 0.));
    // There is no track behind the last one to open lanes for.
    w.studio.do_lanes(count, Do::All);
    w.frame(vec![]);
    assert_eq!(w.studio.auto_lanes.high(count), 0.);
    Ok(())
}
