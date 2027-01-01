use super::super::super::hear::tests::Room;
use super::*;
use brotools_engine::{Attribute, AutomationMode, Group, Result};
use egui::{Event, Modifiers, PointerButton, Pos2};
use mix::View;
use tools::tests::Window;

const BOTH: [View; 2] = [View::Edit, View::Mix];

fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
fn change(studio: &mut Studio, to: impl FnOnce(&mut Session)) -> Result<()> {
    let mut doc = studio.doc.clone().unwrap();
    to(&mut doc);
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())
}
fn sent(w: &Window, track: usize, slot: usize) -> &BusSend {
    &doc(w).tracks[track].routing.sends[slot]
}
fn gains(w: &Window) -> Vec<Vec<f32>> {
    let sends = |t: &Track| t.routing.sends.iter().map(|s| s.gain).collect();
    doc(w).tracks.iter().map(sends).collect()
}
fn pan(left: f32, right: f32) -> Option<Pan> {
    Some(Pan {
        left,
        right: Some(right),
        center: 0.,
    })
}
/// Two sends on the first track and one on the second, all to one bus.
fn window(view: View) -> Result<Window> {
    let mut w = Window::new()?;
    change(&mut w.studio, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        let send = BusSend {
            bus: "Verb".into(),
            gain: 0.5,
            pan: pan(-0.5, 0.5),
            ..Default::default()
        };
        doc.tracks[0].routing.sends = vec![send.clone(), send.clone()];
        doc.tracks[1].routing.sends = vec![send];
    })?;
    w.studio.view = view;
    rest(&mut w);
    Ok(w)
}
fn rest(w: &mut Window) {
    for _ in 0..3 {
        w.frame(vec![]);
    }
}
/// The corner of the first slot of a track, while no slot ahead of it is open.
fn slot(w: &Window, track: usize) -> Pos2 {
    match w.studio.view {
        View::Edit => {
            let top = w.studio.show.rulers() + track as f32 * tracks::MEDIUM;
            pos2(142. + 75. + 3., top + 4.)
        }
        View::Mix => pos2(79. * track as f32 + 5., 11. + 107. + 16.),
    }
}
/// On the controls that open below a slot at this place.
fn spot(slot: Pos2, x: f32, y: f32) -> Pos2 {
    slot + vec2(x - 2., BELOW + y)
}
/// On the fader, this part of the way up.
fn cap(slot: Pos2, part: f32) -> Pos2 {
    spot(slot, 9.5, 60. - 49. * part)
}
fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    }
}
// Preserve the press modifiers across frames, as the native wrapper does.
fn press_with(ctx: &egui::Context, at: Pos2, held: Modifiers) -> Vec<Event> {
    let mut input = egui::RawInput {
        events: vec![button(at, true, held)],
        ..Default::default()
    };
    start::tell(ctx, &mut input);
    input.events
}
fn click(w: &mut Window, at: Pos2, held: Modifiers) {
    w.run(vec![Event::PointerMoved(at)], held);
    w.run(press_with(&w.ctx, at, held), held);
    w.run(vec![button(at, false, held)], held);
    rest(w);
}
/// Takes hold and moves there, and does not let go.
fn pull(w: &mut Window, from: Pos2, to: Pos2) {
    w.frame(vec![Event::PointerMoved(from)]);
    w.frame(press_with(&w.ctx, from, Modifiers::NONE));
    for n in 1..=4 {
        w.frame(vec![Event::PointerMoved(from.lerp(to, n as f32 / 4.))]);
    }
}
fn escape() -> Event {
    Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}
fn opened(studio: &Studio) -> Vec<usize> {
    studio.sends.expanded.iter().copied().collect()
}
/// Clicks a line of a menu that is drawn by itself.
fn choose(studio: &mut Studio, word: &str) {
    let ctx = egui::Context::default();
    let mut at = Pos2::ZERO;
    for n in 0..5 {
        let events = match n {
            0 | 1 => vec![],
            2 => vec![Event::PointerMoved(at)],
            n => vec![button(at, n == 3, Modifiers::NONE)],
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 600.))),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| studio.expanded_menu(ui));
        });
        for shape in &out.shapes {
            if let egui::Shape::Text(t) = &shape.shape
                && t.galley.text() == word
            {
                at = t.pos + vec2(4., 6.);
            }
        }
    }
    assert_ne!(at, Pos2::ZERO, "{word}");
}

#[test]
fn the_menu_opens_one_all_or_none() -> Result<()> {
    let mut w = window(View::Mix)?;
    let (before, steps) = (doc(&w).clone(), w.studio.history.done());
    choose(&mut w.studio, "Send B");
    assert_eq!(opened(&w.studio), [1]);
    // A rack that was closed opens with it, in the window that is seen.
    assert!(!w.studio.mixer_show.more_sends);
    choose(&mut w.studio, "Send F");
    assert_eq!(opened(&w.studio), [1, 5]);
    assert!(w.studio.mixer_show.more_sends && !w.studio.show.more_sends);
    choose(&mut w.studio, "Send B");
    assert_eq!(opened(&w.studio), [5]);
    choose(&mut w.studio, "All");
    assert_eq!(opened(&w.studio), (0..10).collect::<Vec<_>>());
    choose(&mut w.studio, "None");
    assert!(opened(&w.studio).is_empty());
    // It is no part of the session.
    assert_eq!((doc(&w), w.studio.history.done()), (&before, steps));
    // All shows every rack that it opens sends in, also if none was seen.
    for view in BOTH {
        w.studio.view = view;
        let studio = &mut w.studio;
        (studio.show.sends, studio.show.more_sends) = (false, false);
        (studio.mixer_show.sends, studio.mixer_show.more_sends) = (false, false);
        choose(studio, "All");
        let edit = [studio.show.sends, studio.show.more_sends];
        let mix = [studio.mixer_show.sends, studio.mixer_show.more_sends];
        let here = |own| [view == own; 2];
        assert_eq!((edit, mix), (here(View::Edit), here(View::Mix)));
        choose(studio, "None");
    }
    choose(&mut w.studio, "Send A");
    let path = w.studio.path.clone();
    w.studio.run(Action::Save(false))?;
    let other = path.with_file_name("Other.brotools");
    std::fs::copy(&path, &other)?;
    w.studio.run(Action::Open(other))?;
    assert_eq!(opened(&w.studio), [0]);
    Ok(())
}
#[test]
fn clicks_on_a_selector_open_a_send_or_its_bank() -> Result<()> {
    for view in BOTH {
        let mut w = window(view)?;
        let command = Modifiers {
            ctrl: true,
            ..Modifiers::COMMAND
        };
        let all = Modifiers {
            alt: true,
            ..command
        };
        // Also on a track that has no send there.
        for track in [0, 2] {
            let at = slot(&w, track) + vec2(6., 8.);
            click(&mut w, at, command);
            assert_eq!(opened(&w.studio), [0]);
            click(&mut w, at, command);
            assert!(opened(&w.studio).is_empty());
            click(&mut w, at, all);
            assert_eq!(opened(&w.studio), [0, 1, 2, 3, 4]);
            click(&mut w, at, all);
            assert!(opened(&w.studio).is_empty());
            assert!(!egui::Popup::is_any_open(&w.ctx));
            // Alone, it offers the paths.
            click(&mut w, at, Modifiers::NONE);
            assert!(egui::Popup::is_any_open(&w.ctx) && !w.studio.sends.any());
            w.frame(vec![escape()]);
            rest(&mut w);
        }
        // The button beside it opens the window as before.
        let at = slot(&w, 0) + vec2(30., 8.);
        click(&mut w, at, Modifiers::NONE);
        assert!(w.studio.sends.any() && opened(&w.studio).is_empty());
    }
    Ok(())
}
#[test]
fn a_drag_is_one_step_and_takes_the_group_along() -> Result<()> {
    for view in BOTH {
        let mut w = window(view)?;
        change(&mut w.studio, |doc| {
            let mut group = Group::new(1, "G");
            group.attributes = Some([Attribute::SendLevel(0), Attribute::SendMute(0)].into());
            doc.put_group(group, &[0, 1].into(), None, true).unwrap();
        })?;
        w.studio.expand_sends(0..1, true);
        rest(&mut w);
        let (steps, at) = (w.studio.history.done(), slot(&w, 0));
        let (from, to) = (cap(at, 0.5), cap(at, 0.2));
        w.frame(vec![Event::PointerMoved(from)]);
        w.frame(press_with(&w.ctx, from, start::START));
        for part in [0.4, 0.7, 1.] {
            w.frame(vec![Event::PointerMoved(from.lerp(to, part))]);
        }
        w.button(to, false);
        rest(&mut w);
        let now = gains(&w);
        assert!(now[0][0] < 0.45 && now[1][0] == 0.5, "{now:?}");
        assert_eq!(w.studio.history.done(), steps + 1);
        w.studio.run(Action::Undo(false))?;
        assert_eq!(gains(&w), [vec![0.5; 2], vec![0.5], vec![]]);
        rest(&mut w);
        pull(&mut w, from, to);
        assert_eq!(w.studio.history.done(), steps);
        w.button(to, false);
        rest(&mut w);
        let now = gains(&w);
        assert!(now[0][0] < 0.45 && now[0][0] == now[1][0], "{now:?}");
        assert_eq!((now[0][1], w.studio.history.done()), (0.5, steps + 1));
        w.studio.run(Action::Undo(false))?;
        assert_eq!(gains(&w), [vec![0.5; 2], vec![0.5], vec![]]);
        // Escape gives a drag up, and the hand that stays moves nothing.
        rest(&mut w);
        pull(&mut w, from, to);
        w.frame(vec![escape()]);
        assert_eq!(gains(&w)[0][0], 0.5);
        for part in [0.3, 0.7] {
            w.frame(vec![Event::PointerMoved(cap(at, part))]);
            assert_eq!(gains(&w)[0][0], 0.5);
        }
        w.button(to, false);
        rest(&mut w);
        assert_eq!(gains(&w)[0][0], 0.5);
        // Alt-click sets it to 0 dB.
        click(&mut w, from, Modifiers::ALT);
        assert_eq!((gains(&w)[0][0], gains(&w)[1][0]), (1., 1.));
        let mute = spot(at, 44., 43.);
        click(&mut w, mute, start::START);
        assert!(sent(&w, 0, 0).mute && !sent(&w, 1, 0).mute);
        w.studio.run(Action::Undo(false))?;
        click(&mut w, mute, Modifiers::NONE);
        assert!(sent(&w, 0, 0).mute && sent(&w, 1, 0).mute && !sent(&w, 0, 1).mute);
        click(&mut w, spot(at, 62., 43.), Modifiers::NONE);
        assert!(sent(&w, 0, 0).pre_fader && !sent(&w, 1, 0).pre_fader);
    }
    Ok(())
}
#[test]
fn both_knobs_of_a_stereo_send_turn_alone_or_linked() -> Result<()> {
    for view in BOTH {
        let mut w = window(view)?;
        w.studio.expand_sends(0..1, true);
        rest(&mut w);
        let from = spot(slot(&w, 0), 43., 15.);
        let to = from + vec2(20., 0.);
        for linked in [false, true] {
            let mark = doc(&w).tracks[0].props.mark.id();
            let mark = mark.zip(sent(&w, 0, 0).mark.id()).unwrap();
            let link = Link {
                on: linked,
                inverse: false,
            };
            w.studio.sends.links.insert(mark, link);
            let was = sent(&w, 0, 0).pan.unwrap();
            pull(&mut w, from, to);
            w.button(to, false);
            rest(&mut w);
            let now = sent(&w, 0, 0).pan.unwrap();
            let far = now.left - was.left;
            assert!((0.1..0.25).contains(&far), "{was:?} {now:?}");
            let other = now.right.unwrap() - was.right.unwrap();
            assert!((other - if linked { far } else { 0. }).abs() < 1e-5);
            click(&mut w, from, Modifiers::ALT);
            assert_eq!(sent(&w, 0, 0).pan.unwrap().left, 0.);
            w.studio.run(Action::Undo(false))?;
            w.studio.run(Action::Undo(false))?;
        }
        // One that follows the track shows its pan and does not move.
        change(&mut w.studio, |doc| {
            doc.tracks[0].pan = pan(0.2, 0.4);
            doc.tracks[0].routing.sends[0].pan = None;
        })?;
        rest(&mut w);
        let before = doc(&w).clone();
        pull(&mut w, from, to);
        w.button(to, false);
        rest(&mut w);
        assert_eq!(doc(&w), &before);
    }
    Ok(())
}
#[test]
fn a_hand_does_not_pass_to_the_send_that_takes_the_place() -> Result<()> {
    for view in BOTH {
        for undo in [false, true] {
            let mut w = window(view)?;
            w.studio.expand_sends(0..2, true);
            change(&mut w.studio, |doc| {
                doc.tracks[0].routing.sends[1].gain = 0.25;
            })?;
            rest(&mut w);
            let at = slot(&w, 0);
            pull(&mut w, cap(at, 0.5), cap(at, 0.3));
            assert!(gains(&w)[0][0] < 0.5);
            let left = match undo {
                true => {
                    w.studio.run(Action::Undo(false))?;
                    vec![0.5, 0.25]
                }
                false => {
                    w.studio.rewire(mix::Wire::Unsend(0, 0))?;
                    vec![0.25]
                }
            };
            for part in [0.4, 0.8, 0.1] {
                w.frame(vec![Event::PointerMoved(cap(at, part))]);
                assert_eq!(gains(&w)[0], left, "{undo}");
            }
            w.button(cap(at, 0.1), false);
            rest(&mut w);
            assert_eq!(gains(&w)[0], left);
            // The next drag counts.
            pull(&mut w, cap(at, 0.5), cap(at, 0.2));
            w.button(cap(at, 0.2), false);
            rest(&mut w);
            assert!(gains(&w)[0][0] < left[0]);
        }
    }
    Ok(())
}
#[test]
fn a_slot_without_a_send_has_no_controls() -> Result<()> {
    for view in BOTH {
        let mut w = window(view)?;
        w.studio.expand_sends(0..1, true);
        rest(&mut w);
        let (before, at) = (doc(&w).clone(), slot(&w, 2));
        pull(&mut w, cap(at, 0.5), cap(at, 0.2));
        w.button(cap(at, 0.2), false);
        for (x, y) in [(43., 15.), (44., 43.), (62., 43.)] {
            click(&mut w, spot(at, x, y), Modifiers::NONE);
        }
        assert_eq!(doc(&w), &before);
    }
    Ok(())
}
#[test]
fn tracks_out_of_sight_open_too() -> Result<()> {
    for view in BOTH {
        let mut w = window(view)?;
        change(&mut w.studio, |doc| {
            for n in 0..30 {
                let mut track = Track::auxiliary(format!("More {n}"));
                track.routing.sends = doc.tracks[1].routing.sends.clone();
                doc.tracks.push(track);
            }
        })?;
        w.studio.expand_sends(0..1, true);
        let last = doc(&w).tracks.len() - 1;
        w.studio.reveal = Some(last);
        for _ in 0..40 {
            w.frame(vec![]);
        }
        // The last track ends at the edge of the window, or at its scroll bar.
        let before = gains(&w);
        let mut place = match view {
            View::Edit => pos2(220., 600. - tracks::MEDIUM + 4.),
            View::Mix => pos2(Window::WIDTH - 79. + 5., 134.),
        };
        for _ in 0..30 {
            pull(&mut w, cap(place, 0.5), cap(place, 0.2));
            w.button(cap(place, 0.2), false);
            rest(&mut w);
            if gains(&w) != before {
                break;
            }
            match view {
                View::Edit => place.y -= 2.,
                View::Mix => place.x -= 2.,
            }
        }
        let now = gains(&w);
        assert_eq!(now[..last], before[..last]);
        assert!(now[last][0] < before[last][0]);
    }
    Ok(())
}
#[test]
fn low_tracks_show_what_fits() -> Result<()> {
    let mut w = window(View::Edit)?;
    let level = |w: &mut Window, at: Pos2| {
        let before = gains(w)[0].clone();
        pull(w, cap(at, 0.5), cap(at, 0.3));
        w.button(cap(at, 0.3), false);
        rest(w);
        let now = gains(w)[0].clone();
        let moved = (0..2).filter(|&n| now[n] != before[n]).collect::<Vec<_>>();
        if !moved.is_empty() {
            w.studio.run(Action::Undo(false)).unwrap();
        }
        rest(w);
        moved
    };
    // Send B is ahead where it would have no room below send A.
    w.studio.expand_sends(1..2, true);
    rest(&mut w);
    let at = slot(&w, 0);
    assert_eq!(level(&mut w, at), [1]);
    let first = |w: &mut Window| {
        w.studio.sends.clear();
        rest(w);
        click(w, at + vec2(30., 8.), Modifiers::NONE);
        let slot = w.studio.sends.open[0].slot;
        w.studio.sends.clear();
        rest(w);
        slot
    };
    assert_eq!(first(&mut w), 1);
    w.studio.heights.insert(0, 193.);
    rest(&mut w);
    assert_eq!(first(&mut w), 0);
    assert_eq!(level(&mut w, at + vec2(0., ROW)), [1]);
    w.studio.expand_sends(0..1, true);
    rest(&mut w);
    assert_eq!(level(&mut w, at), [0]);
    assert_eq!(level(&mut w, at + vec2(0., OPEN)), [1]);
    // A low track keeps its slots.
    w.studio.heights.insert(0, 61.);
    rest(&mut w);
    let window = at + vec2(30., ROW + 8.);
    click(&mut w, window, Modifiers::NONE);
    let open = w.studio.sends.open.iter().map(|v| (v.track, v.slot));
    assert_eq!(open.collect::<Vec<_>>(), [(0, 1)]);
    Ok(())
}
#[test]
fn a_narrow_mix_has_all_controls() -> Result<()> {
    let mut w = window(View::Mix)?;
    w.studio.mixer_show.narrow = true;
    w.studio.expand_sends(0..1, true);
    rest(&mut w);
    let at = pos2(5., 134.);
    let (from, to) = (spot(at, 7.5, 35.), spot(at, 7.5, 50.));
    pull(&mut w, from, to);
    w.button(to, false);
    rest(&mut w);
    assert!(gains(&w)[0][0] < 0.5);
    for (y, right) in [(9., false), (25., true)] {
        let was = sent(&w, 0, 0).pan.unwrap();
        let (from, to) = (spot(at, 33., y), spot(at, 48., y));
        pull(&mut w, from, to);
        w.button(to, false);
        rest(&mut w);
        let now = sent(&w, 0, 0).pan.unwrap();
        assert_eq!(
            (now.left != was.left, now.right != was.right),
            (!right, right)
        );
    }
    click(&mut w, spot(at, 32., 43.), Modifiers::NONE);
    click(&mut w, spot(at, 32., 61.), Modifiers::NONE);
    assert!(sent(&w, 0, 0).mute && sent(&w, 0, 0).pre_fader);
    Ok(())
}
#[test]
fn a_hand_in_the_rack_writes_while_playing() -> Result<()> {
    let mut room = Room::new()?;
    change(&mut room.studio, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[0].routing.sends = vec![BusSend {
            bus: "Verb".into(),
            gain: 0.5,
            ..Default::default()
        }];
    })?;
    room.studio.view = View::Mix;
    room.studio.expand_sends(0..1, true);
    let ctx = egui::Context::default();
    let frame = |room: &mut Room, events: Vec<Event>| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 900.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            room.studio.heed_escape(ctx);
            let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
            panel.show(ctx, |ui| room.studio.mix_window(ui));
        });
    };
    let at = pos2(5., 134.);
    let press = |part, down| button(cap(at, part), down, Modifiers::NONE);
    let to = |part| vec![Event::PointerMoved(cap(at, part))];
    let send = |room: &Room| room.studio.doc.as_ref().unwrap().tracks[0].routing.sends[0].clone();
    room.studio
        .answer(0, Ask::Automation(AutomationMode::Touch));
    room.play()?;
    room.step(4);
    frame(&mut room, vec![]);
    frame(&mut room, to(0.5));
    let steps = room.studio.history.done();
    frame(&mut room, vec![press(0.5, true)]);
    let from = room.studio.cursor;
    for part in [0.4, 0.3, 0.2] {
        frame(&mut room, to(part));
        room.step(3);
    }
    let end = room.studio.cursor;
    // The fader shows what is written, and the meter what leaves.
    let level = room.studio.meters.sends[0][0].level[0];
    assert!(level > 0. && level < room.level(0)[1][0]);
    frame(&mut room, vec![press(0.2, false)]);
    room.step(60);
    let done = send(&room);
    let after = done.level_at(end + 13_000);
    assert!((after - 0.5).abs() < 0.01, "{after}");
    assert!(
        done.level_at(end - 512) < 0.3,
        "{}",
        done.level_at(end - 512)
    );
    assert!((done.level_at(from.saturating_sub(600)) - 0.5).abs() < 0.01);
    room.studio.run(Action::Stop)?;
    assert_eq!(room.studio.history.done(), steps + 1);
    room.studio.run(Action::Undo(false))?;
    assert!(send(&room).gain_points.is_empty());
    Ok(())
}
#[test]
fn meters_show_what_leaves_and_keep_their_light() -> Result<()> {
    let mut room = Room::new()?;
    let send = |gain, pre_fader| BusSend {
        bus: "Verb".into(),
        gain,
        pre_fader,
        ..Default::default()
    };
    change(&mut room.studio, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[0].gain = 0.5;
        doc.tracks[0].routing.sends = vec![
            send(0.5, false),
            send(0.5, true),
            BusSend {
                mute: true,
                ..send(1., true)
            },
            BusSend {
                pan: pan(-1., -1.),
                ..send(0.5, true)
            },
        ];
        doc.tracks[1].mute = true;
        doc.tracks[1].routing.sends = vec![send(0.5, false), send(0.5, true)];
    })?;
    room.play()?;
    room.step(4);
    let near = |is: f32, wanted: f32| assert!((is - wanted).abs() < 0.01, "{is} not {wanted}");
    let [before, _] = room.level(0);
    let levels = |room: &Room, i: usize| {
        let all = room.studio.meters.sends[i].iter();
        all.map(|s| s.level).collect::<Vec<_>>()
    };
    let first = levels(&room, 0);
    near(first[0][0], before[0] * 0.25);
    near(first[1][0], before[0] * 0.5);
    assert_eq!(first[2], [0.; 2]);
    assert!(first[3][0] > 0. && first[3][1] < 1e-4, "{first:?}");
    let second = levels(&room, 1);
    assert_eq!(second[0], [0.; 2]);
    assert!(second[1][0] > 0.);
    // The lights belong to their sends.
    let lights = |room: &Room| {
        let all = room.studio.meters.sends[0].iter();
        all.map(|s| s.clipped).collect::<Vec<_>>()
    };
    room.studio.meters.sends[0][1].clipped = true;
    room.step(2);
    assert_eq!(lights(&room), [false, true, false, false]);
    room.studio.rewire(mix::Wire::Unsend(0, 0))?;
    if room.studio.playback.is_none() {
        room.play()?;
    }
    room.step(2);
    assert_eq!(lights(&room), [false; 3]);
    for every in [false, true] {
        for meter in &mut room.studio.meters.sends[0] {
            meter.clipped = true;
        }
        let slot = 1;
        room.studio.answer(0, Ask::ClearSend { slot, every });
        assert_eq!(lights(&room), [!every, false, !every]);
    }
    room.studio.meters.sends[0][0].clipped = true;
    room.studio.meters.strips[1].clipped = true;
    room.studio.track_do(board::Do::ClearClips);
    assert_eq!(lights(&room), [false; 3]);
    assert!(!room.studio.meters.strips[1].clipped);
    // They fall once nothing plays.
    room.studio.run(Action::Stop)?;
    room.step(200);
    assert!(levels(&room, 0).iter().all(|l| *l == [0.; 2]));
    Ok(())
}
#[test]
fn an_input_that_is_heard_moves_the_meters_of_its_sends() -> Result<()> {
    use super::super::super::arm;
    let mut room = Room::new()?;
    change(&mut room.studio, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[2].routing.sends = vec![BusSend {
            bus: "Verb".into(),
            gain: 0.5,
            ..Default::default()
        }];
    })?;
    room.press(2, arm::Press::Record);
    room.step(20);
    let [_, after] = room.level(2);
    let level = room.studio.meters.sends[2][0].level;
    assert!(after[0] > 0. && (level[0] - after[0] / 2.).abs() < 1e-4);
    assert!(level[1] > level[0], "{level:?}");
    Ok(())
}
#[test]
fn a_click_puts_out_the_light_of_a_send() -> Result<()> {
    for view in BOTH {
        let mut w = window(view)?;
        w.studio.expand_sends(0..1, true);
        rest(&mut w);
        for (held, all) in [(Modifiers::NONE, false), (Modifiers::ALT, true)] {
            let lit = SendMeter {
                clipped: true,
                ..Default::default()
            };
            w.studio.meters.sends = vec![vec![lit; 2]; 3];
            let light = spot(slot(&w, 0), 25., 11.);
            click(&mut w, light, held);
            let lights = w.studio.meters.sends.iter().flatten();
            let lights = lights.map(|s| s.clipped).collect::<Vec<_>>();
            let mut wanted = vec![!all; lights.len()];
            wanted[0] = false;
            assert_eq!(lights, wanted);
        }
        // So does the key, for all of them.
        w.studio.meters.sends[1][0].clipped = true;
        w.frame(vec![Event::Key {
            key: egui::Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::ALT,
        }]);
        assert!(!w.studio.meters.sends[1][0].clipped);
    }
    Ok(())
}
#[test]
fn the_buttons_have_meters_unless_the_preference_says_no() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut w = window(View::Mix)?;
    w.studio.preferences.file = Some(dir.path().join("preferences.json"));
    // Segments have a width that nothing else has.
    let segments = |w: &mut Window| {
        let shapes = w.shapes(vec![]);
        let slim = |s: &&egui::Shape| matches!(s, egui::Shape::Rect(r) if r.rect.width() == 2.5);
        shapes.iter().filter(slim).count()
    };
    assert_eq!(segments(&mut w), 3 * 10);
    // An open send has its own.
    w.studio.expand_sends(0..1, true);
    rest(&mut w);
    assert_eq!(segments(&mut w), 10);
    w.studio.expand_sends(0..1, false);
    // On the meter of the first track, by its context menu.
    for on in [false, true] {
        let place = pos2(50., 11. + 107. * 2. + 51. + 235.);
        w.hit(place, PointerButton::Secondary);
        rest(&mut w);
        let word = w.word(preferences::SEND_METERS).expect("a menu");
        w.hit(word + vec2(3., 5.), PointerButton::Primary);
        rest(&mut w);
        assert_eq!(segments(&mut w), if on { 3 * 10 } else { 0 });
        let mut read = preferences::Preferences {
            file: w.studio.preferences.file.clone(),
            ..Default::default()
        };
        read.load(&mut Default::default(), &mut false, &mut Default::default());
        assert_eq!(read.bare_sends, !on);
    }
    Ok(())
}

/// A room whose first two tracks have a send each, and what is drawn of it.
struct Desk {
    room: Room,
    ctx: egui::Context,
    /// The controls stand in a Send window, and not in the rack.
    apart: bool,
}
impl Desk {
    fn new(apart: bool) -> Result<Self> {
        let mut room = Room::new()?;
        change(&mut room.studio, |doc| {
            doc.tracks.push(Track::auxiliary("Verb".into()));
            for track in &mut doc.tracks[..2] {
                track.routing.sends = vec![BusSend {
                    bus: "Verb".into(),
                    gain: 0.5,
                    pan: pan(-0.5, 0.5),
                    ..Default::default()
                }];
            }
        })?;
        room.studio.view = View::Mix;
        match apart {
            true => room.studio.sends.show(0, 0),
            false => room.studio.expand_sends(0..1, true),
        }
        let ctx = egui::Context::default();
        let mut desk = Self { room, ctx, apart };
        for _ in 0..3 {
            desk.frame(vec![]);
        }
        Ok(desk)
    }
    fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 900.))),
            events,
            ..Default::default()
        };
        let studio = &mut self.room.studio;
        let _ = self.ctx.run(input, |ctx| {
            studio.heed_escape(ctx);
            let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
            panel.show(ctx, |ui| studio.mix_window(ui));
            studio.send_windows(ctx, true);
        });
    }
    fn fader(&self, part: f32) -> Pos2 {
        match self.apart {
            true => self.room.studio.sends.area.unwrap().min + vec2(181., 335. - part * 244.),
            false => cap(pos2(5., 134.), part),
        }
    }
    fn left(&self) -> Pos2 {
        match self.apart {
            true => self.room.studio.sends.area.unwrap().min + vec2(36., 98.),
            false => spot(pos2(5., 134.), 43., 15.),
        }
    }
    fn send(&self, track: usize) -> BusSend {
        self.room.studio.doc.as_ref().unwrap().tracks[track]
            .routing
            .sends[0]
            .clone()
    }
    /// Goes on for so many blocks, and draws each.
    fn play(&mut self, blocks: usize) {
        for _ in 0..blocks {
            self.room.step(1);
            self.frame(vec![]);
        }
    }
    /// Presses there and moves on, heard all the way.
    fn pull(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![button(from, true, Modifiers::NONE)]);
        for part in [0.4, 0.7, 1.] {
            self.frame(vec![Event::PointerMoved(from.lerp(to, part))]);
            self.play(2);
        }
    }
}
/// Escape lets go of what is written, as the button does, though that stays down.
#[test]
fn escape_takes_the_hand_off_a_send_that_is_written() -> Result<()> {
    use AutomationMode::{Latch, Touch, Write};
    for apart in [false, true] {
        for mode in [Touch, Latch, Write] {
            for turns in [false, true] {
                let mut desk = Desk::new(apart)?;
                let point = |frame| brotools_engine::GainPoint {
                    frame,
                    gain: 0.5,
                    step: false,
                };
                let place = |frame| brotools_engine::PanPoint {
                    frame,
                    left: -0.5,
                    right: Some(0.5),
                    step: false,
                };
                change(&mut desk.room.studio, |doc| {
                    for track in &mut doc.tracks[..2] {
                        let send = &mut track.routing.sends[0];
                        send.gain = 1.;
                        send.gain_points = [0, 47_000].map(point).into();
                        send.pan_points = [0, 47_000].map(place).into();
                        track.props.automation.mode = mode;
                    }
                    let mut group = Group::new(1, "G");
                    group.attributes =
                        Some([Attribute::SendLevel(0), Attribute::SendPan(0)].into());
                    doc.put_group(group, &[0, 1].into(), None, true).unwrap();
                })?;
                let studio = &mut desk.room.studio;
                let track = &studio.doc.as_ref().unwrap().tracks[0];
                let mark = track.props.mark.id();
                let mark = mark.zip(track.routing.sends[0].mark.id()).unwrap();
                let link = Link {
                    on: true,
                    inverse: false,
                };
                studio.sends.links.insert(mark, link);
                desk.room.play()?;
                desk.play(4);
                let (from, to) = match turns {
                    true => (desk.left(), desk.left() + vec2(30., 0.)),
                    false => (desk.fader(0.5), desk.fader(0.2)),
                };
                // Both sides of the pan, or the level.
                let stands = |desk: &Desk, track: usize, at: u64| {
                    let send = desk.send(track);
                    match turns {
                        true => {
                            let pan = send.place_at(at).unwrap();
                            [pan.left, pan.right.unwrap()]
                        }
                        false => [send.level_at(at); 2],
                    }
                };
                let near = |a: [f32; 2], b: [f32; 2]| (0..2).all(|s| (a[s] - b[s]).abs() < 0.02);
                let rest = if turns { [-0.5, 0.5] } else { [0.5; 2] };
                desk.pull(from, to);
                desk.room.step(1);
                let gone = desk.room.studio.cursor;
                desk.frame(vec![escape()]);
                // The mouse goes on, and playback too.
                for n in 0..60 {
                    let far = from.lerp(to, n as f32 / 30.);
                    desk.frame(vec![Event::PointerMoved(far)]);
                    desk.room.step(1);
                }
                let why = format!("{mode:?} apart {apart} pan {turns}");
                for track in 0..2 {
                    let last = stands(&desk, track, gone);
                    assert!(!near(last, rest), "{why} {last:?}");
                    let later = stands(&desk, track, gone + 13_000);
                    match mode {
                        // It is back where it was a quarter of a second later.
                        Touch => assert!(near(later, rest), "{why} {later:?}"),
                        _ => assert!(near(later, last), "{why} {later:?} {last:?}"),
                    }
                }
                // The button goes up and down in one frame. That is a new hand.
                let again = desk.room.studio.cursor;
                desk.frame(vec![
                    button(to, false, Modifiers::NONE),
                    Event::PointerMoved(from),
                    button(from, true, Modifiers::NONE),
                ]);
                for _ in 0..3 {
                    desk.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
                    desk.room.step(1);
                }
                desk.frame(vec![Event::PointerMoved(from.lerp(to, 0.6))]);
                desk.play(4);
                let end = desk.room.studio.cursor;
                desk.frame(vec![button(to, false, Modifiers::NONE)]);
                desk.play(2);
                for track in 0..2 {
                    let now = stands(&desk, track, end);
                    let before = stands(&desk, track, again);
                    assert!(!near(now, before), "{why} {now:?} {before:?}");
                }
                desk.room.studio.run(Action::Stop)?;
            }
        }
    }
    Ok(())
}
/// Escape may come in the very frame in which the button goes down.
#[test]
fn escape_right_after_the_press_holds_nothing() -> Result<()> {
    for apart in [false, true] {
        let mut desk = Desk::new(apart)?;
        let studio = &mut desk.room.studio;
        studio.answer(0, Ask::Automation(AutomationMode::Touch));
        desk.room.play()?;
        desk.play(4);
        let at = desk.fader(0.5);
        desk.frame(vec![Event::PointerMoved(at)]);
        desk.frame(vec![button(at, true, Modifiers::NONE), escape()]);
        for part in [0.4, 0.2] {
            desk.frame(vec![Event::PointerMoved(desk.fader(part))]);
            desk.play(2);
        }
        desk.frame(vec![button(at, false, Modifiers::NONE)]);
        desk.room.studio.run(Action::Stop)?;
        let send = desk.send(0);
        assert!(send.gain_points.is_empty() && send.gain == 0.5, "{apart}");
    }
    Ok(())
}
/// Keys, which plays 0.3 and 0.4 from the inputs, with a send of this level.
fn keys(gain: f32) -> Result<Room> {
    let mut room = Room::new()?;
    change(&mut room.studio, |doc| {
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc.tracks[2].routing.sends = vec![BusSend {
            bus: "Verb".into(),
            gain,
            ..Default::default()
        }];
    })?;
    room.press(2, super::super::super::arm::Press::Record);
    room.step(12);
    Ok(room)
}
fn turn(room: &mut Room, gain: f32) {
    let send = room.studio.doc.as_ref().unwrap().tracks[2].routing.sends[0].clone();
    room.studio
        .answer(2, Ask::Send(0, BusSend { gain, ..send }));
    room.studio.rest_mix();
}
#[test]
fn a_light_stays_on_during_a_take() -> Result<()> {
    let mut room = keys(1.)?;
    let meter = |room: &Room| room.studio.meters.sends[2][0];
    room.studio.record()?;
    room.step(12);
    assert!(room.studio.tape.live.is_some());
    assert!(meter(&room).level[0] > 0.2 && !meter(&room).clipped);
    turn(&mut room, 4.);
    room.step(6);
    assert!(meter(&room).clipped);
    turn(&mut room, 0.);
    room.step(6);
    // The bars fall slowly, and the light stays.
    let fallen = meter(&room);
    assert!(
        fallen.clipped && fallen.level[0] > 0.1,
        "{:?}",
        fallen.level
    );
    room.step(120);
    assert!(meter(&room).clipped && meter(&room).level == [0.; 2]);
    room.studio.run(Action::Stop)?;
    let since = Instant::now();
    while room.studio.tape.live.is_some() {
        assert!(since.elapsed() < Duration::from_secs(20));
        room.step(1);
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
#[test]
fn a_new_send_starts_dark_in_the_place_of_one_that_clipped() -> Result<()> {
    for armed in [false, true] {
        let mut room = keys(if armed { 4. } else { 0. })?;
        if !armed {
            room.press(2, super::super::super::arm::Press::Record);
        }
        let light = SendMeter {
            level: [1.; 2],
            clipped: true,
            ..Default::default()
        };
        let shown = |room: &Room| {
            let all = room.studio.meters.sends[2].iter();
            all.map(|s| s.clipped).collect::<Vec<_>>()
        };
        room.studio.rewire(mix::Wire::Send(2, "Verb".into()))?;
        room.step(4);
        room.studio.meters.sends[2] = vec![SendMeter::default(), light];
        // Nothing looks at the meters in between.
        room.studio.rewire(mix::Wire::Unsend(2, 1))?;
        assert_eq!(shown(&room), [false]);
        room.studio.rewire(mix::Wire::Send(2, "Verb".into()))?;
        assert_eq!(shown(&room), [false; 2]);
        // The light goes along with its send to another slot, and not back.
        room.studio.meters.sends[2] = vec![SendMeter::default(), light];
        room.studio.rewire(mix::Wire::Unsend(2, 0))?;
        assert_eq!(shown(&room), [true]);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(shown(&room), [false, true]);
        room.studio.run(Action::Undo(false))?;
        assert_eq!(shown(&room), [false]);
        room.step(4);
        assert_eq!(shown(&room), [armed]);
    }
    Ok(())
}
#[test]
fn an_input_that_is_not_heard_leaves_no_level_behind() -> Result<()> {
    let mut room = keys(4.)?;
    let clipped = |room: &Room| room.studio.meters.sends[2][0].clipped;
    assert!(clipped(&room));
    // In Auto Input the recording takes its place.
    room.play()?;
    room.step(12);
    turn(&mut room, 0.);
    room.step(12);
    room.studio.track_do(board::Do::ClearClips);
    room.studio.run(Action::Stop)?;
    for _ in 0..20 {
        room.step(1);
        assert!(!clipped(&room));
    }
    Ok(())
}
/// An input and a recording on one bus with a send, which plays the same or the
/// opposite, and comes later if plug-ins delay it. Also how many frames later.
fn shared(same: bool, late: bool) -> Result<(Room, usize)> {
    let mut room = Room::new()?;
    // The same as the inputs, or the opposite.
    let wav = room.studio.path.with_file_name("Steady.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut file = hound::WavWriter::create(&wav, spec)?;
    let sign = if same { 1f32 } else { -1. };
    for n in 0..2 * 48_000 {
        file.write_sample(sign * [0.3, 0.4][n % 2])?;
    }
    file.finalize()?;
    let steady = Session::stems(&room.studio.path, &[wav])?.tracks.remove(0);
    change(&mut room.studio, |doc| {
        doc.tracks[0].clips = steady.clips;
        let mut group = Track::auxiliary("Group".into());
        group.routing.sends = vec![BusSend {
            bus: "Verb".into(),
            gain: 2.8,
            ..Default::default()
        }];
        doc.tracks.extend([group, Track::auxiliary("Verb".into())]);
        for i in [0, 2] {
            doc.tracks[i].routing.output = Some("Group".into());
        }
        // These let everything through, much later.
        for n in 0..if late { 4 } else { 0 } {
            let mut gate = brotools_engine::plugins::Insert::new("gate");
            let set = [("look_ahead".into(), 1.), ("range".into(), 0.)];
            gate.params.extend(set);
            let mut wait = Track::auxiliary(format!("Late {n}"));
            // Not in whole blocks.
            wait.inserts = vec![gate; if n == 3 { 9 } else { 10 }];
            wait.routing.output = doc.tracks[0].routing.output.take();
            doc.tracks[0].routing.output = Some(wait.name.clone());
            doc.tracks.push(wait);
        }
    })?;
    let doc = room.studio.doc.clone().unwrap();
    let player = doc.metered(&room.studio.path, &mut Default::default())?;
    Ok((room, player.latency()))
}
#[test]
fn a_shared_bus_tells_only_of_what_is_heard() -> Result<()> {
    for (same, late) in [(false, false), (true, false), (false, true)] {
        let (mut room, delay) = shared(same, late)?;
        room.press(2, super::super::super::arm::Press::Input);
        room.step(12);
        // Alone, the input clips on its right side.
        let meter = |room: &Room| room.studio.meters.sends[3][0];
        assert!(meter(&room).clipped);
        room.play()?;
        assert_eq!(delay > 3_500, late, "{delay}");
        room.step(4);
        room.studio.meters.darken();
        if late {
            // Until playback comes out of them, the input has the bus for itself.
            for _ in 0..8 {
                room.step(1);
                assert!((meter(&room).level[1] - 0.4 * 2.8).abs() < 0.01);
            }
            assert!(meter(&room).clipped);
            room.step(delay / 256);
            room.studio.meters.darken();
        }
        room.step(80);
        let now = meter(&room);
        let strip = room.level(3)[1];
        match same {
            true => assert!(now.clipped && (now.level[0] - 0.6 * 2.8).abs() < 0.01),
            false => assert!(!now.clipped && now.level[1] < 0.01, "{:?}", now.level),
        }
        let wanted = if same { 0.8 } else { 0. };
        assert!((strip[1] - wanted).abs() < 0.01, "{strip:?}");
        // The input has the bus for itself again.
        room.studio.run(Action::Stop)?;
        room.step(80);
        let alone = meter(&room);
        assert!(alone.clipped && (alone.level[1] - 0.4 * 2.8).abs() < 0.01);
    }
    Ok(())
}
/// A quick hand has let go of the keys by the time the frame is drawn, or has
/// already taken hold of others.
#[test]
fn a_click_goes_by_the_keys_that_were_held_then() -> Result<()> {
    let quick = |w: &mut Window, at: Pos2, held: Modifiers, later: Modifiers| {
        w.run(vec![Event::PointerMoved(at)], Modifiers::NONE);
        w.run(vec![button(at, true, held)], held);
        w.run(vec![button(at, false, held)], later);
        rest(w);
    };
    let command = Modifiers {
        ctrl: true,
        ..Modifiers::COMMAND
    };
    let mac = Modifiers {
        mac_cmd: true,
        ..Modifiers::COMMAND
    };
    let control = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let alt = |held| Modifiers { alt: true, ..held };
    for view in BOTH {
        let mut w = window(view)?;
        let selector = slot(&w, 0) + vec2(6., 8.);
        let name = slot(&w, 0) + vec2(30., 8.);
        for held in [command, mac] {
            quick(&mut w, selector, held, Modifiers::NONE);
            assert_eq!(opened(&w.studio), [0]);
            quick(&mut w, selector, held, alt(held));
            assert!(opened(&w.studio).is_empty());
            quick(&mut w, selector, alt(held), held);
            assert_eq!(opened(&w.studio).len(), 5);
            quick(&mut w, selector, alt(held), Modifiers::NONE);
            assert!(opened(&w.studio).is_empty());
            assert!(!egui::Popup::is_any_open(&w.ctx));
        }
        quick(&mut w, name, control, Modifiers::NONE);
        assert!(sent(&w, 0, 0).mute && sent(&w, 0, 1).mute && !sent(&w, 1, 0).mute);
        quick(&mut w, name, alt(control), Modifiers::NONE);
        assert!(!sent(&w, 0, 0).mute && !w.studio.sends.any());
        quick(&mut w, name, Modifiers::SHIFT, Modifiers::NONE);
        assert_eq!(
            (w.studio.sends.open.len(), w.studio.sends.target),
            (1, None)
        );
        w.studio.sends.clear();
        // Alone it opens the target, whatever is held next.
        quick(&mut w, name, Modifiers::NONE, Modifiers::SHIFT);
        assert!(w.studio.sends.target.is_some());
        w.studio.sends.clear();
        w.studio.expand_sends(0..1, true);
        rest(&mut w);
        let fader = cap(slot(&w, 0), 0.3);
        quick(&mut w, fader, Modifiers::ALT, Modifiers::NONE);
        assert_eq!(gains(&w)[0][0], 1.);
    }
    Ok(())
}
/// An undo ends a drag. The next one may begin in the frame that shows it first.
#[test]
fn a_drag_begins_in_the_frame_that_ends_one_that_was_undone() -> Result<()> {
    for apart in [false, true] {
        let mut desk = Desk::new(apart)?;
        let (from, to) = (desk.fader(0.5), desk.fader(0.2));
        desk.pull(from, to);
        assert!(desk.send(0).gain < 0.5);
        desk.room.studio.run(Action::Undo(false))?;
        assert_eq!(desk.send(0).gain, 0.5);
        desk.frame(vec![
            button(to, false, Modifiers::NONE),
            Event::PointerMoved(from),
            button(from, true, Modifiers::NONE),
        ]);
        for part in [0.5, 1.] {
            desk.frame(vec![Event::PointerMoved(from.lerp(to, part))]);
        }
        desk.frame(vec![button(to, false, Modifiers::NONE)]);
        assert!(desk.send(0).gain < 0.2, "{apart} {}", desk.send(0).gain);
    }
    Ok(())
}
/// Release, press and Escape come in one frame. Each counts for its own drag.
#[test]
fn escape_gives_up_the_drag_that_began_in_its_own_frame() -> Result<()> {
    for apart in [false, true] {
        let mut desk = Desk::new(apart)?;
        change(&mut desk.room.studio, |doc| {
            let point = |frame| brotools_engine::GainPoint {
                frame,
                gain: 0.5,
                step: false,
            };
            let send = &mut doc.tracks[0].routing.sends[0];
            (send.gain, send.gain_points) = (1., [0, 47_000].map(point).into());
            doc.tracks[0].props.automation.mode = AutomationMode::Touch;
        })?;
        desk.room.play()?;
        desk.play(4);
        let (from, to) = (desk.fader(0.5), desk.fader(0.2));
        desk.pull(from, to);
        let written = desk.room.studio.cursor;
        desk.frame(vec![
            button(to, false, Modifiers::NONE),
            Event::PointerMoved(from),
            button(from, true, Modifiers::NONE),
            escape(),
        ]);
        let gone = desk.room.studio.cursor;
        for n in 0..60 {
            desk.frame(vec![Event::PointerMoved(from.lerp(to, n as f32 / 60.))]);
            desk.room.step(1);
        }
        // What the first one wrote stays, and nothing holds the send after it.
        let send = desk.send(0);
        assert!(send.level_at(written) < 0.1, "{apart}");
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        for later in [13_000, 14_000, 15_000] {
            assert!(near(send.level_at(gone + later), 0.5), "{apart} {later}");
        }
        // The button that is still down does nothing until it is up.
        desk.frame(vec![button(to, false, Modifiers::NONE)]);
        let again = desk.room.studio.cursor;
        desk.pull(from, to);
        desk.frame(vec![button(to, false, Modifiers::NONE)]);
        desk.play(2);
        let end = desk.room.studio.cursor;
        assert!(desk.send(0).level_at((again + end) / 2) < 0.4, "{apart}");
        desk.room.studio.run(Action::Stop)?;
        // Without playback, the first drag is one step and the second is none.
        let mut desk = Desk::new(apart)?;
        let steps = desk.room.studio.history.done();
        let (from, to) = (desk.fader(0.5), desk.fader(0.3));
        desk.pull(from, to);
        let moved = desk.send(0).gain;
        desk.frame(vec![
            button(to, false, Modifiers::NONE),
            button(to, true, Modifiers::NONE),
            escape(),
        ]);
        for part in [0.5, 0.8] {
            desk.frame(vec![Event::PointerMoved(desk.fader(part))]);
        }
        desk.frame(vec![button(to, false, Modifiers::NONE)]);
        desk.frame(vec![]);
        assert!(moved < 0.5 && desk.send(0).gain == moved, "{apart}");
        assert_eq!(desk.room.studio.history.done(), steps + 1, "{apart}");
    }
    Ok(())
}
#[test]
fn a_level_belongs_to_what_was_heard_when_it_was_made() -> Result<()> {
    use super::super::super::arm::Press;
    let clipped = |room: &Room| room.studio.meters.sends[2][0].clipped;
    // Keyboards and punches do not wait for the next look.
    for at_once in [false, true] {
        let switch = |room: &mut Room| {
            room.press(2, Press::Input);
            if at_once {
                room.studio.open_inputs();
            }
        };
        // The input is switched off right after it was loud.
        let mut room = keys(0.)?;
        switch(&mut room);
        room.play()?;
        room.step(12);
        assert!(!clipped(&room));
        turn(&mut room, 4.);
        room.stall(2);
        switch(&mut room);
        turn(&mut room, 0.);
        room.step(1);
        assert!(clipped(&room), "{at_once}");
        // What was not heard does not show once it is switched on.
        let mut room = keys(0.)?;
        room.play()?;
        room.step(80);
        assert_eq!(room.level(2), [[0.; 2]; 2]);
        room.stall(2);
        switch(&mut room);
        room.step(1);
        assert_eq!(room.level(2), [[0.; 2]; 2], "{at_once}");
        room.step(2);
        assert!(room.level(2)[0][0] > 0.2);
    }
    // An edit comes between, which leaves the strip as it is, or takes it to
    // another place.
    for ahead in [false, true] {
        let mut room = keys(0.)?;
        turn(&mut room, 4.);
        room.stall(2);
        turn(&mut room, 0.);
        change(&mut room.studio, |doc| {
            let at = if ahead { 0 } else { doc.tracks.len() };
            doc.tracks.insert(at, Track::auxiliary("Other".into()));
            let sends = &mut doc.tracks[2 + usize::from(ahead)].routing.sends;
            let first = BusSend {
                bus: "Verb".into(),
                ..Default::default()
            };
            sends.insert(0, first);
        })?;
        room.step(1);
        let own = &room.studio.meters.sends[2 + usize::from(ahead)];
        let lights = own.iter().map(|s| s.clipped).collect::<Vec<_>>();
        assert_eq!(lights, [false, true], "{ahead}");
    }
    Ok(())
}
/// Something that is only tried plays into the master, and takes no output of the
/// session.
#[test]
fn a_bus_with_an_output_of_its_own_is_metered_during_a_preview() -> Result<()> {
    for out in [true, false] {
        let mut room = Room::new()?;
        change(&mut room.studio, |doc| {
            doc.outputs = vec![brotools_engine::HardwareOutput {
                name: "Phones".into(),
                first: 0,
                stereo: true,
                ..Default::default()
            }];
            let mut group = Track::auxiliary("Group".into());
            group.routing.output = out.then(|| "Phones".into());
            group.routing.sends = vec![BusSend {
                bus: "Verb".into(),
                gain: 0.5,
                ..Default::default()
            }];
            let mut verb = Track::auxiliary("Verb".into());
            verb.gain = 0.;
            doc.tracks.extend([group, verb]);
            doc.tracks[2].routing.output = Some("Group".into());
        })?;
        room.press(2, super::super::super::arm::Press::Record);
        room.step(20);
        let path = room.studio.path.clone();
        let wav = path.with_file_name("Backing.wav");
        let mut tried = Session::stems(&path, &[wav])?;
        tried.tracks[0].gain = 0.;
        tried.tracks[0].routing.output = Some("AudioSuite".into());
        tried.tracks.push(Track::auxiliary("AudioSuite".into()));
        let mut player = tried.metered(&path, &mut Default::default())?;
        player.set_loop(Some(0..player.end()))?;
        let _play = room.studio.start_audition(player)?;
        let sound = room.step(200);
        let [_, strip] = room.level(3);
        let send = room.studio.meters.sends[3][0].level;
        // Either way it goes on beside the preview.
        let wanted = [0.3, 0.4];
        for side in 0..2 {
            let near = |a: f32, b: f32| (a - b).abs() < 0.01;
            assert!(near(sound[side], wanted[side]), "{out} {:?}", &sound[..2]);
            assert!(near(strip[side], wanted[side]), "{out} {strip:?}");
            assert!(near(send[side], wanted[side] / 2.), "{out} {send:?}");
        }
    }
    Ok(())
}
#[test]
fn solo_gestures_in_edit_and_mix() -> Result<()> {
    for view in BOTH {
        let mut w = window(view)?;
        change(&mut w.studio, |doc| {
            let mut group = Group::new(1, "Solo");
            group.attributes = Some([Attribute::Solo].into());
            doc.put_group(group, &[0, 1].into(), None, true).unwrap();
        })?;
        let at = w
            .shapes(vec![])
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Text(t) if t.galley.text() == "S" => {
                    Some(t.pos + t.galley.size() / 2.)
                }
                _ => None,
            })
            .min_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)))
            .unwrap();
        click(&mut w, at, start::START);
        assert!(w.studio.solo.has(0) && !w.studio.solo.has(1));
        click(&mut w, at, start::START);
        assert!(!w.studio.solo.any());
        click(&mut w, at, Modifiers::NONE);
        assert!(w.studio.solo.has(0) && w.studio.solo.has(1));
        click(&mut w, at, Modifiers::NONE);
        w.studio.solo.momentary = true;
        let alt = Modifiers::ALT;
        w.run(vec![Event::PointerMoved(at)], alt);
        w.run(vec![button(at, true, alt)], alt);
        assert!(w.studio.solo.has(0) && w.studio.solo.has(1), "{at:?}");
        w.frame(vec![Event::WindowFocused(false)]);
        assert!(!w.studio.solo.any());
        w.frame(vec![button(at, false, Modifiers::NONE)]);
        click(&mut w, at, Modifiers::COMMAND);
        assert!(w.studio.solo.safe(0, &doc(&w).tracks[0]));
        assert!(!w.studio.solo.any());
        w.frame(vec![button(at, true, Modifiers::NONE)]);
        assert!(w.studio.solo.has(0));
        let away = pos2(500., 400.);
        w.frame(vec![
            Event::PointerMoved(away),
            button(away, false, Modifiers::NONE),
        ]);
        assert!(!w.studio.solo.any());
    }
    Ok(())
}
#[test]
fn momentary_solo_begins_on_press_without_a_release_click() {
    use super::super::super::{arm, solo};
    let track = Track::auxiliary("Verb".into());
    let ctx = egui::Context::default();
    let at = pos2(20., 20.);
    let mut asked = vec![];
    for events in [
        vec![Event::PointerMoved(at)],
        vec![button(at, true, Modifiers::NONE)],
        vec![],
        vec![button(at, false, Modifiers::NONE)],
    ] {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut places = [Rect::NOTHING; 4];
                places[2] = Rect::from_center_size(at, vec2(20., 20.));
                asked.extend(tracks::switches(
                    ui,
                    places,
                    &track,
                    (false, false, true),
                    arm::Lamp::default(),
                ));
            });
        });
    }
    assert!(matches!(&asked[..], [Ask::Solo(solo::Press::Hold(false))]));
}
/// The mouse let go of something else in the same frame, with other keys.
#[test]
fn a_click_by_the_keyboard_goes_by_the_keys_of_the_frame() {
    use super::super::super::arm;
    let track = Track::auxiliary("Verb".into());
    let ctx = egui::Context::default();
    let mut asked = vec![];
    let away = pos2(200., 200.);
    let enter = Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    for (n, events) in [
        vec![Event::PointerMoved(away)],
        vec![button(away, true, Modifiers::ALT)],
        vec![button(away, false, Modifiers::ALT), enter],
    ]
    .into_iter()
    .enumerate()
    {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 300.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let place = |n: f32| Rect::from_min_size(pos2(10. + 30. * n, 10.), vec2(20., 20.));
                let places = [Rect::NOTHING, Rect::NOTHING, place(0.), place(1.)];
                let lamp = arm::Lamp::default();
                if n == 1 {
                    ctx.memory_mut(|m| m.request_focus(ui.id().with("Mute")));
                }
                let away = Rect::from_center_size(away, vec2(20., 20.));
                ui.interact(away, ui.id().with("away"), egui::Sense::click());
                asked.extend(tracks::switches(
                    ui,
                    places,
                    &track,
                    (false, false, false),
                    lamp,
                ));
            });
        });
    }
    let [Ask::Mix(next)] = &asked[..] else {
        panic!("{} answers, or every track is muted", asked.len())
    };
    assert!(next.mute);
}
/// The window looks only after the player has taken over the bus.
#[test]
fn a_peak_right_before_playback_takes_the_bus_is_shown() -> Result<()> {
    // Before the block of the change, and in it.
    for ahead in [1, 0] {
        let (mut room, delay) = shared(false, true)?;
        // The input alone is loud enough.
        change(&mut room.studio, |doc| doc.tracks[0].gain = 0.)?;
        let turn = |room: &mut Room, gain: f32| {
            let send = room.studio.doc.as_ref().unwrap().tracks[3].routing.sends[0].clone();
            room.studio
                .answer(3, Ask::Send(0, BusSend { gain, ..send }));
            room.studio.rest_mix();
        };
        turn(&mut room, 0.);
        room.press(2, super::super::super::arm::Press::Input);
        room.step(20);
        room.play()?;
        room.step(4);
        assert!(!room.studio.meters.sends[3][0].clipped);
        let change = delay / 256;
        // Frames of the block of the change that come ahead of it.
        assert_eq!(delay % 256, 160);
        room.stall(change - 4 - ahead);
        turn(&mut room, 4.);
        room.stall(1);
        turn(&mut room, 0.);
        room.stall(4);
        room.step(1);
        let meter = room.studio.meters.sends[3][0];
        assert!(meter.clipped, "{ahead} {:?}", meter.level);
    }
    Ok(())
}
