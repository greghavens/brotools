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
