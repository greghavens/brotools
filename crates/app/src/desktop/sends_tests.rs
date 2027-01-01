use super::*;
use brotools_engine::{PanPoint, Result};
use egui::Pos2;
use tools::tests::Window;

fn both(left: f32, right: f32) -> Pan {
    Pan {
        left,
        right: Some(right),
        center: 0.,
    }
}
/// Two sends on the first track and one on the second. The first has two sides.
fn window() -> Result<Window> {
    let mut window = Window::new()?;
    for track in [0, 0, 1] {
        window.studio.rewire(mix::Wire::Bus(track))?;
    }
    change(&mut window, |doc| {
        doc.tracks[0].routing.sends[0].pan = Some(both(-1., 1.));
    })?;
    window.frame(vec![]);
    Ok(window)
}
fn change(window: &mut Window, to: impl FnOnce(&mut Session)) -> Result<()> {
    let studio = &mut window.studio;
    let mut doc = studio.doc.clone().unwrap();
    to(&mut doc);
    studio.refresh(doc, studio.path.clone(), studio.pool.clone())
}
fn sent(window: &Window, track: usize, slot: usize) -> BusSend {
    window.studio.doc.as_ref().unwrap().tracks[track]
        .routing
        .sends[slot]
        .clone()
}
fn open(window: &Window) -> Vec<(usize, usize)> {
    let all = window.studio.sends.open.iter();
    all.map(|v| (v.track, v.slot)).collect()
}
fn click(window: &mut Window, x: f32, y: f32) {
    let at = window.spot(x, y);
    window.hit(at, egui::PointerButton::Primary);
}
fn drag(window: &mut Window, from: Pos2, far: f32) {
    window.frame(vec![egui::Event::PointerMoved(from)]);
    window.button(from, true);
    for n in 1..=4 {
        let to = from + vec2(far * n as f32 / 4., 0.);
        window.frame(vec![egui::Event::PointerMoved(to)]);
    }
}

#[test]
fn copy_mix_to_send_preserves_routing_and_refuses_partial_batches() -> Result<()> {
    let mut w = window()?;
    change(&mut w, |d| {
        let t = &mut d.tracks[0];
        t.gain = 0.5;
        t.gain_points = vec![
            brotools_engine::GainPoint {
                frame: 0,
                gain: 0.4,
                step: false,
            },
            brotools_engine::GainPoint {
                frame: 1000,
                gain: 0.8,
                step: false,
            },
        ]
        .into();
        t.mute = true;
        d.tracks[1].routing.sends[0].safe = true;
    })?;
    let before = w.studio.doc.clone().unwrap();
    let old = sent(&w, 0, 0);
    let mut options = CopyMix {
        number: 1,
        level: true,
        mute: true,
        pan: false,
        automation: true,
    };
    w.studio.span = Some(tools::Span::over(0..=1, &(1000..2000)));
    let mut pending = before.clone();
    pending.tracks[0].gain = 0.25;
    w.studio.mix_before = Some(pending.clone());
    let count = w.studio.history.done();
    assert!(w.studio.copy_mix(options).is_err());
    assert_eq!(w.studio.mix_before.as_ref(), Some(&pending));
    assert_eq!(w.studio.history.done(), count);
    assert_eq!(w.studio.doc.as_ref(), Some(&before));
    w.studio.span = Some(tools::Span::over(0..=0, &(1000..2000)));
    w.studio.copy_mix(options)?;
    let copied = sent(&w, 0, 0);
    assert_eq!(copied.bus, old.bus);
    assert_eq!(copied.pan, old.pan);
    assert_eq!(copied.pre_fader, old.pre_fader);
    assert!(copied.mute);
    assert_eq!(copied.gain_points, before.tracks[0].gain_points);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(w.studio.doc.as_ref(), Some(&before));
    options.automation = false;
    w.studio.span = Some(tools::Span::over(0..=0, &(1000..2000)));
    w.studio.copy_mix(options)?;
    let snapshot = sent(&w, 0, 0);
    assert_eq!(snapshot.gain, 0.4);
    assert!(snapshot.gain_points.is_empty());
    Ok(())
}
#[test]
fn named_send_track_keeps_mix_settings_and_is_one_edit() -> Result<()> {
    let mut w = window()?;
    let before = w.studio.doc.clone().unwrap();
    let old = sent(&w, 0, 0);
    let make = |slot, name: &str| mix::Wire::NewAux(0, slot, Some(name.into()));
    w.studio
        .answer(0, Ask::Wire(mix::Wire::NewAux(usize::MAX, Some(0), None)));
    assert!(matches!(
        w.studio.editing.dialog.take(),
        Some(edit_dialogs::Dialog::NewAux(0, Some(0), _))
    ));
    for bad in [" ", "a\nb", &old.bus, &before.tracks[0].name] {
        assert!(w.studio.rewire(make(None, bad)).is_err());
    }
    assert_eq!(w.studio.doc.as_ref(), Some(&before));
    w.studio.rewire(make(Some(0), "Vocal return"))?;
    let mut wanted = old.clone();
    wanted.bus = "Vocal return".into();
    assert_eq!(sent(&w, 0, 0), wanted);
    let new = w.studio.doc.as_ref().unwrap().tracks.last().unwrap();
    assert!(new.routing.auxiliary);
    assert_eq!(new.name, wanted.bus);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(w.studio.doc.as_ref(), Some(&before));
    w.studio.rewire(make(None, "Another return"))?;
    assert_eq!(sent(&w, 0, 2).bus, "Another return");
    assert_eq!(sent(&w, 0, 0), old);
    Ok(())
}
#[test]
fn the_target_takes_the_next_send() {
    let mut sends = Sends::default();
    sends.show(0, 0);
    sends.show(1, 0);
    assert_eq!(sends.open.len(), 1);
    // One beside it stays when the next one is shown.
    sends.beside(0, 1);
    sends.show(0, 0);
    let all = |s: &Sends| {
        let mut all = s.open.iter().map(|v| (v.track, v.slot)).collect::<Vec<_>>();
        all.sort();
        all
    };
    assert_eq!(all(&sends), [(0, 0), (0, 1)]);
    // No send has two windows.
    sends.beside(0, 1);
    assert_eq!(all(&sends), [(0, 0), (0, 1)]);
    sends.show(0, 1);
    assert_eq!(all(&sends), [(0, 1)]);
    // Without a target, each gets a window of its own.
    sends.target = None;
    sends.show(1, 0);
    assert_eq!(all(&sends), [(0, 1), (1, 0)]);
}
#[test]
fn a_window_goes_along_with_its_send() -> Result<()> {
    let mut window = window()?;
    window.studio.sends.show(0, 1);
    window.studio.sends.beside(1, 0);
    window.studio.rewire(mix::Wire::Unsend(0, 0))?;
    assert_eq!(open(&window), [(0, 0), (1, 0)]);
    change(&mut window, |doc| doc.tracks.swap(0, 1))?;
    assert_eq!(open(&window), [(1, 0), (0, 0)]);
    // It closes with its send, and the target with it.
    window.studio.rewire(mix::Wire::Unsend(1, 0))?;
    assert_eq!(open(&window), [(0, 0)]);
    assert_eq!(window.studio.sends.target, None);
    window.studio.run(Action::Undo(false))?;
    assert_eq!(open(&window), [(0, 0)]);
    Ok(())
}
#[test]
fn linked_sides_keep_their_distance() {
    let link = |inverse| Link { on: true, inverse };
    let origin = both(-0.5, 0.75);
    for (inverse, there) in [(false, 1.), (true, 0.25)] {
        let mut to = both(0., 0.75);
        link(inverse).join(origin, origin, &mut to);
        assert_eq!(to, both(0., there));
        // Back from the end, both stand where they stood.
        let (shown, mut back) = (to, both(-0.5, to.right.unwrap()));
        link(inverse).join(origin, shown, &mut back);
        assert_eq!(back, origin);
    }
    let mut to = both(-0.5, 0.25);
    link(false).join(origin, origin, &mut to);
    assert_eq!(to, both(-1., 0.25));
    let mut to = both(0., 0.75);
    Link::default().join(origin, origin, &mut to);
    assert_eq!(to, both(0., 0.75));
}
#[test]
fn both_sides_move_together_in_one_step() -> Result<()> {
    let mut window = window()?;
    window.send();
    let steps = window.studio.history.done();
    let pan = |w: &Window| {
        let pan = sent(w, 0, 0).pan.unwrap();
        (pan.left, pan.right.unwrap())
    };
    let [left, _] = window.knobs();
    drag(&mut window, left, 40.);
    window.button(left + vec2(40., 0.), false);
    window.frame(vec![]);
    let alone = pan(&window);
    assert!(alone.0 > -0.9 && alone.1 == 1., "{alone:?}");
    // Link, and then its mirror.
    click(&mut window, 198., 54.);
    click(&mut window, 220., 54.);
    assert_eq!(window.studio.history.done(), steps + 1);
    for escapes in [true, false] {
        drag(&mut window, left, 40.);
        let now = pan(&window);
        assert!(now.0 > alone.0 + 0.1, "{now:?}");
        assert!((now.0 - alone.0 + now.1 - alone.1).abs() < 1e-5, "{now:?}");
        assert_eq!(window.studio.history.done(), steps + 1);
        if escapes {
            window.frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
            assert_eq!(pan(&window), alone);
        }
        window.button(left + vec2(40., 0.), false);
        window.frame(vec![]);
        assert_eq!(pan(&window) == alone, escapes);
    }
    assert_eq!(window.studio.history.done(), steps + 2);
    window.studio.run(Action::Undo(false))?;
    assert_eq!(pan(&window), alone);
    Ok(())
}
#[test]
fn linked_sides_come_back_from_an_end_within_one_drag() -> Result<()> {
    let mut window = window()?;
    change(&mut window, |doc| {
        doc.tracks[0].routing.sends[0].pan = Some(both(-0.5, 0.95));
    })?;
    window.send();
    click(&mut window, 198., 54.);
    let [left, _] = window.knobs();
    drag(&mut window, left, 40.);
    let right = |w: &Window| sent(w, 0, 0).pan.unwrap().right.unwrap();
    assert_eq!(right(&window), 1.);
    for far in [30., 20., 10., 0.] {
        window.frame(vec![egui::Event::PointerMoved(left + vec2(far, 0.))]);
    }
    window.button(left, false);
    window.frame(vec![]);
    let pan = sent(&window, 0, 0).pan.unwrap();
    assert!((pan.left + 0.5).abs() < 1e-3, "{pan:?}");
    assert!((right(&window) - 0.95).abs() < 1e-3, "{pan:?}");
    Ok(())
}
#[test]
fn the_switches_change_only_what_they_say() -> Result<()> {
    let mut window = window()?;
    let points = [(0, -1.), (40_000, 1.)].map(|(frame, left)| PanPoint {
        frame,
        left,
        right: Some(1.),
        step: false,
    });
    change(&mut window, |doc| {
        let send = &mut doc.tracks[0].routing.sends[0];
        (send.gain, send.pan_points) = (0.5, points.to_vec().into());
    })?;
    window.send();
    let first = sent(&window, 0, 0);
    for (x, y, what) in [
        (65., 167., What::SendMute(0)),
        (181., 140., What::Send(0)),
        (36., 98., What::SendPan(0, PanSide::Left)),
        (94., 130., What::SendPan(0, PanSide::Right)),
        (65., 208., What::Send(0)),
    ] {
        let pos = window.spot(x, y);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::MAC_CMD | start::START,
        };
        window.frame(vec![egui::Event::PointerMoved(pos)]);
        window.frame(vec![button(true), button(false)]);
        assert_eq!(window.studio.auto_lanes.view(0), Some(what), "{pos:?}");
        assert_eq!(sent(&window, 0, 0), first);
    }
    // Ahead of the fader.
    click(&mut window, 191., 34.);
    let pre = sent(&window, 0, 0);
    assert_eq!(
        pre,
        BusSend {
            pre_fader: !first.pre_fader,
            ..first.clone()
        }
    );
    // The mute.
    click(&mut window, 65., 167.);
    assert!(sent(&window, 0, 0).mute);
    click(&mut window, 65., 167.);
    assert_eq!(sent(&window, 0, 0), pre);
    // The pan of the track takes over, and gives the send its own again.
    click(&mut window, 217., 34.);
    let main = sent(&window, 0, 0);
    assert!(main.pan.is_none() && main.pan_points.is_empty());
    assert_eq!((main.gain, main.pre_fader), (0.5, pre.pre_fader));
    let before = main.clone();
    // One knob in the middle shows it, and stays where it is.
    let only = window.spot(65., 98.);
    drag(&mut window, only, 40.);
    window.button(only + vec2(40., 0.), false);
    window.frame(vec![]);
    assert_eq!(sent(&window, 0, 0), before);
    click(&mut window, 217., 34.);
    assert!(sent(&window, 0, 0).pan.is_some());
    for _ in 0..2 {
        window.studio.run(Action::Undo(false))?;
    }
    assert_eq!(sent(&window, 0, 0), pre);
    Ok(())
}
#[test]
fn a_send_window_holds_nothing_while_a_dialog_is_open() -> Result<()> {
    let mut window = window()?;
    window.send();
    let (from, to) = (window.cap(0.3), window.cap(0.6));
    let field = window.spot(65., 208.);
    let before = sent(&window, 0, 0);
    let ctx = window.ctx.clone();
    let mut frame = |events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1_200., 600.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            window.studio.send_windows(ctx, false);
        });
    };
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(vec![egui::Event::PointerMoved(from)]);
    frame(vec![press(from, true)]);
    frame(vec![egui::Event::PointerMoved(to)]);
    frame(vec![egui::Event::PointerMoved(to)]);
    frame(vec![press(to, false)]);
    // Nor does a field take the keys of the dialog.
    frame(vec![egui::Event::PointerMoved(field)]);
    frame(vec![press(field, true)]);
    frame(vec![press(field, false)]);
    frame(vec![]);
    assert_eq!(ctx.memory(|m| m.focused()), None);
    assert!(!window.studio.sends.holding());
    assert_eq!(sent(&window, 0, 0), before);
    Ok(())
}
#[test]
fn another_session_closes_them() -> Result<()> {
    let mut window = window()?;
    window.send();
    let path = window.studio.path.clone();
    window.studio.run(Action::Save(false))?;
    let other = path.with_file_name("Other.brotools");
    std::fs::copy(&path, &other)?;
    window.studio.run(Action::Open(other))?;
    assert!(!window.studio.sends.any());
    Ok(())
}
/// A menu of one send must not act on the next.
#[test]
fn an_open_menu_does_not_pass_to_the_next_send() -> Result<()> {
    let mut window = window()?;
    window.send();
    click(&mut window, 91., 34.);
    window.frame(vec![]);
    assert!(window.word("no send").is_some());
    window.studio.sends.show(0, 1);
    for _ in 0..2 {
        window.frame(vec![]);
    }
    assert_eq!(open(&window), [(0, 1)]);
    assert!(window.word("no send").is_none());
    // Nor is it open again back at the first.
    window.studio.sends.show(0, 0);
    for _ in 0..2 {
        window.frame(vec![]);
    }
    assert!(window.word("no send").is_none());
    Ok(())
}
/// The two sends of a copied track have the marks of the first.
#[test]
fn a_copied_track_has_links_of_its_own() -> Result<()> {
    let mut window = window()?;
    change(&mut window, |doc| {
        let copy = doc.tracks[0].clone();
        doc.tracks.insert(1, copy);
    })?;
    let marks = |w: &Window, t: usize| {
        let track = &w.studio.doc.as_ref().unwrap().tracks[t];
        (track.props.mark.id(), track.routing.sends[0].mark.id())
    };
    let (first, copy) = (marks(&window, 0), marks(&window, 1));
    assert!(first.0 != copy.0 && first.1 == copy.1, "{first:?} {copy:?}");
    window.studio.sends.show(1, 0);
    for _ in 0..2 {
        window.frame(vec![]);
    }
    // Linked on the copy alone.
    click(&mut window, 198., 54.);
    window.studio.sends.show(0, 0);
    window.frame(vec![]);
    let right = |w: &Window, t| sent(w, t, 0).pan.unwrap().right.unwrap();
    let [left, _] = window.knobs();
    for (track, joined) in [(0, false), (1, true)] {
        window.studio.sends.show(track, 0);
        change(&mut window, |doc| {
            doc.tracks[track].routing.sends[0].pan = Some(both(-0.5, 0.25));
        })?;
        for _ in 0..2 {
            window.frame(vec![]);
        }
        drag(&mut window, left, 40.);
        window.button(left + vec2(40., 0.), false);
        window.frame(vec![]);
        assert_eq!(right(&window, track) != 0.25, joined, "track {track}");
    }
    // Nor does a menu of one stay open for the other.
    click(&mut window, 91., 34.);
    window.frame(vec![]);
    assert!(window.word("no send").is_some());
    window.studio.sends.show(0, 0);
    for _ in 0..2 {
        window.frame(vec![]);
    }
    assert!(window.word("no send").is_none());
    Ok(())
}
#[test]
fn the_free_slot_stays_where_it_is_shown() -> Result<()> {
    let mut window = window()?;
    // Two sends on the first track, one on the second.
    window.studio.sends.show(0, 2);
    window.frame(vec![]);
    let view = window.studio.sends.open[0];
    window.studio.grant_send(view, None, Wish::Track(1));
    assert_eq!(open(&window), [(1, 1)]);
    // The next one shows up there, and further ones do not move it.
    for _ in 0..2 {
        window.studio.rewire(mix::Wire::Bus(1))?;
        assert_eq!(open(&window), [(1, 1)]);
    }
    // The window of the same free slot gives way to this one.
    window.studio.sends.beside(0, 2);
    window.studio.sends.beside(0, 0);
    let view = window.studio.sends.open[0];
    window.studio.grant_send(view, None, Wish::Slot(3));
    let view = window.studio.sends.open[0];
    window.studio.grant_send(view, None, Wish::Track(0));
    assert_eq!(open(&window), [(0, 2), (0, 0)]);
    // One fewer before it takes the free slot along.
    window.studio.rewire(mix::Wire::Unsend(0, 1))?;
    assert_eq!(open(&window), [(0, 1), (0, 0)]);
    window.studio.rewire(mix::Wire::Bus(0))?;
    window.studio.rewire(mix::Wire::Bus(0))?;
    assert_eq!(open(&window), [(0, 1), (0, 0)]);
    Ok(())
}
#[test]
fn an_undo_leaves_one_window_on_each_send() -> Result<()> {
    let mut window = window()?;
    window.studio.rewire(mix::Wire::Unsend(0, 0))?;
    // The free slot, and beside it the send that is left.
    window.studio.sends.show(0, 1);
    window.studio.sends.beside(0, 0);
    window.studio.run(Action::Undo(false))?;
    assert_eq!(open(&window), [(0, 2), (0, 1)]);
    Ok(())
}

thread_local! {
    static HEARD: std::cell::RefCell<Vec<egui::Event>> = const { std::cell::RefCell::new(vec![]) };
}
/// The main window and a Send window of its own, each with its own input, in the
/// order of a real frame.
fn apart(window: &mut Window, events: Vec<egui::Event>) {
    HEARD.with(|h| *h.borrow_mut() = events);
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1_200., 600.))),
        ..Default::default()
    };
    let studio = &mut window.studio;
    let _ = window.ctx.run(input, |ctx| {
        studio.heed_escape(ctx);
        egui::CentralPanel::default().show(ctx, |ui| match studio.view {
            mix::View::Edit => studio.timeline(ui),
            mix::View::Mix => studio.mix_window(ui),
        });
        studio.send_windows(ctx, true);
        studio.surfaces(ctx, true);
    });
}
fn apart_window() -> Result<Window> {
    let window = {
        let mut window = window()?;
        window.studio.sends.show(0, 0);
        window
    };
    window.ctx.set_embed_viewports(false);
    egui::Context::set_immediate_viewport_renderer(|ctx, mut viewport| {
        let mut input = egui::RawInput {
            viewport_id: viewport.ids.this,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            events: HEARD.with(|h| std::mem::take(&mut *h.borrow_mut())),
            ..Default::default()
        };
        input
            .viewports
            .insert(viewport.ids.this, Default::default());
        let _ = ctx.run(input, |ctx| (viewport.viewport_ui_cb)(ctx));
    });
    Ok(window)
}
fn pressed(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}
fn escape() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}
#[test]
fn a_drag_beside_an_idle_surface_is_one_step() -> Result<()> {
    for escapes in [false, true] {
        let mut window = apart_window()?;
        window.studio.surfaces.occupy("Mackie", "Desk in");
        for _ in 0..3 {
            apart(&mut window, vec![]);
        }
        let first = sent(&window, 0, 0).gain;
        let steps = window.studio.history.done();
        let cap = |part| window.cap(part);
        let (from, spots) = (cap(0.3), [0.4, 0.5, 0.6, 0.7].map(cap));
        apart(&mut window, vec![egui::Event::PointerMoved(from)]);
        apart(&mut window, vec![pressed(from, true)]);
        for to in spots {
            apart(&mut window, vec![egui::Event::PointerMoved(to)]);
            assert_eq!(window.studio.history.done(), steps);
        }
        assert!(sent(&window, 0, 0).gain != first);
        if escapes {
            apart(&mut window, vec![escape()]);
            assert_eq!(sent(&window, 0, 0).gain, first);
        }
        apart(&mut window, vec![pressed(spots[3], false)]);
        for _ in 0..2 {
            apart(&mut window, vec![]);
        }
        assert_eq!(sent(&window, 0, 0).gain == first, escapes);
        let done = window.studio.history.done() - steps;
        assert_eq!(done, usize::from(!escapes));
    }
    Ok(())
}
#[test]
fn escape_and_the_release_count_in_their_order() -> Result<()> {
    for first_escape in [true, false] {
        let mut window = apart_window()?;
        for _ in 0..3 {
            apart(&mut window, vec![]);
        }
        let first = sent(&window, 0, 0).gain;
        let steps = window.studio.history.done();
        let (from, to, last) = (window.cap(0.3), window.cap(0.6), window.cap(0.8));
        apart(&mut window, vec![egui::Event::PointerMoved(from)]);
        apart(&mut window, vec![pressed(from, true)]);
        apart(&mut window, vec![egui::Event::PointerMoved(to)]);
        assert!(sent(&window, 0, 0).gain != first);
        let mut events = vec![egui::Event::PointerMoved(last)];
        match first_escape {
            true => events.extend([escape(), pressed(last, false)]),
            false => events.extend([pressed(last, false), escape()]),
        }
        apart(&mut window, events);
        for _ in 0..2 {
            apart(&mut window, vec![]);
        }
        assert_eq!(sent(&window, 0, 0).gain == first, first_escape);
        let done = window.studio.history.done() - steps;
        assert_eq!(done, usize::from(!first_escape));
        // The next drag moves it again.
        let before = sent(&window, 0, 0).gain;
        let (from, to) = match first_escape {
            true => (window.cap(0.3), window.cap(0.5)),
            false => (window.cap(0.8), window.cap(0.5)),
        };
        apart(&mut window, vec![egui::Event::PointerMoved(from)]);
        apart(&mut window, vec![pressed(from, true)]);
        apart(&mut window, vec![egui::Event::PointerMoved(to)]);
        apart(&mut window, vec![pressed(to, false)]);
        assert!(sent(&window, 0, 0).gain != before);
    }
    Ok(())
}
#[test]
fn a_send_is_made_safe_in_its_window() -> Result<()> {
    let mut window = window()?;
    window.send();
    let first = sent(&window, 0, 0);
    let done = window.studio.history.done();
    click(&mut window, 123., 54.);
    let safe = BusSend {
        safe: true,
        ..first.clone()
    };
    assert_eq!(sent(&window, 0, 0), safe);
    assert_eq!(window.studio.history.done(), done + 1);
    // It is there with every other change, and no other send has it.
    click(&mut window, 65., 167.);
    assert!(sent(&window, 0, 0).mute && sent(&window, 0, 0).safe);
    assert!(!sent(&window, 0, 1).safe);
    for _ in 0..2 {
        window.studio.run(Action::Undo(false))?;
    }
    assert_eq!(sent(&window, 0, 0), first);
    // The next click takes it off.
    click(&mut window, 123., 54.);
    click(&mut window, 123., 54.);
    assert_eq!(sent(&window, 0, 0), first);
    Ok(())
}
