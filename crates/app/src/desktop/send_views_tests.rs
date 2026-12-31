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
fn click(w: &mut Window, at: Pos2, held: Modifiers) {
    w.run(vec![Event::PointerMoved(at)], held);
    for pressed in [true, false] {
        w.run(vec![button(at, pressed, held)], held);
    }
    rest(w);
}
/// Takes hold and moves there, and does not let go.
fn pull(w: &mut Window, from: Pos2, to: Pos2) {
    w.frame(vec![Event::PointerMoved(from)]);
    w.button(from, true);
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
        click(&mut w, spot(at, 44., 43.), Modifiers::NONE);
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
        read.load(&mut Default::default(), &mut false);
        assert_eq!(read.bare_sends, !on);
    }
    Ok(())
}
