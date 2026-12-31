use super::*;
use crate::desktop::{mix::Wire, routes::Page, tools::tests::Window};
use brotools_engine::Send as BusSend;
use egui::{Event, PointerButton, Pos2, epaint::Shape};

fn out(name: &str, first: u16, stereo: bool) -> HardwareOutput {
    HardwareOutput {
        name: name.into(),
        first,
        stereo,
        ..Default::default()
    }
}
fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
/// A window whose session has these outputs, with a send of the first track to
/// the first of them.
fn window(outputs: Vec<HardwareOutput>) -> Result<Window> {
    let mut w = Window::new()?;
    let mut next = doc(&w).clone();
    let first = outputs.first().map(|o| o.name.clone());
    next.outputs = outputs;
    next.tracks[0]
        .routing
        .sends
        .extend(first.map(|bus| BusSend {
            bus,
            gain: 1.,
            pre_fader: true,
            ..Default::default()
        }));
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(next, path, pool)?;
    w.studio.io.scanned = true;
    w.studio.io.defaults = audio_io::Width {
        input: 2,
        output: 8,
    };
    Ok(w)
}
/// I/O Setup alone, as the window draws it.
fn setup(w: &mut Window, events: Vec<Event>) -> Vec<Shape> {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
        events,
        ..Default::default()
    };
    let studio = &mut w.studio;
    let all = w.ctx.run(input, |ctx| studio.routing_window(ctx));
    all.shapes.into_iter().map(|s| s.shape).collect()
}
fn press(w: &mut Window, pos: Pos2) {
    setup(w, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        let button = PointerButton::Primary;
        let event = Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Default::default(),
        };
        setup(w, vec![event]);
    }
    setup(w, vec![]);
}
/// Where every text like this is.
fn words(w: &mut Window, word: &str) -> Vec<Pos2> {
    // The window needs some frames to settle after its rows have changed.
    for _ in 0..2 {
        setup(w, vec![]);
    }
    let all = setup(w, vec![]);
    let at = |s: &Shape| match s {
        Shape::Text(t) if t.galley.text() == word => Some(t.pos + vec2(3., 5.)),
        _ => None,
    };
    all.iter().filter_map(at).collect()
}
fn click(w: &mut Window, word: &str) {
    let at = words(w, word);
    press(w, *at.first().unwrap_or_else(|| panic!("no {word}")));
}

#[test]
fn an_output_is_made_moved_and_taken_away_in_io_setup() -> Result<()> {
    let mut w = window(vec![])?;
    let steps = w.studio.history.done();
    w.studio.open_routes(Page::Output);
    click(&mut w, "New Path");
    click(&mut w, "New Path");
    // The master has the first pair.
    let rows = |w: &Window| {
        let rows = &w.studio.routes.as_ref().unwrap().outputs.rows;
        rows.iter().map(|r| r.1.clone()).collect::<Vec<_>>()
    };
    let made = [out("Out 3–4", 2, true), out("Out 5–6", 4, true)];
    assert_eq!(rows(&w), made);
    // The left side goes to the channel that is clicked, here the seventh.
    let seventh = words(&mut w, "7")[0];
    let row = words(&mut w, "Out 5–6")[0];
    press(&mut w, pos2(seventh.x, row.y));
    assert_eq!(rows(&w)[1], out("Out 5–6", 6, true));
    // A pair does not reach past the last one.
    let last = words(&mut w, "8")[0];
    press(&mut w, pos2(last.x, row.y));
    assert_eq!(rows(&w)[1].first, 6);
    assert!(w.studio.routes_changed());
    assert_eq!(doc(&w).outputs, []);
    // The one that was touched last goes.
    click(&mut w, "Delete Path");
    assert_eq!(rows(&w), made[..1]);
    click(&mut w, "Apply");
    assert!(w.studio.routes.is_none());
    assert_eq!(doc(&w).outputs, made[..1]);
    assert_eq!(w.studio.history.done(), steps + 1);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(doc(&w).outputs, []);
    Ok(())
}
#[test]
fn a_new_name_keeps_what_goes_to_an_output() -> Result<()> {
    let mut w = window(vec![out("Phones", 2, true), out("Desk", 4, false)])?;
    w.studio.open_routes(Page::Output);
    assert!(!w.studio.routes_changed());
    let editor = w.studio.routes.as_mut().unwrap();
    editor.outputs.rows[0].1.name = " Singer ".into();
    // The other page already knows it by that name.
    click(&mut w, "Bus");
    assert!(!words(&mut w, "Singer").is_empty());
    click(&mut w, "Apply");
    let now = doc(&w);
    assert_eq!(now.outputs[0], out("Singer", 2, true));
    assert_eq!(now.tracks[0].routing.sends[0].bus, "Singer");
    Ok(())
}
#[test]
fn a_name_that_is_taken_is_refused_and_nothing_is_lost() -> Result<()> {
    let mut w = window(vec![out("Phones", 2, true), out("Desk", 4, true)])?;
    let before = doc(&w).clone();
    w.studio.open_routes(Page::Output);
    let rows = &mut w.studio.routes.as_mut().unwrap().outputs.rows;
    (rows[0].1.name, rows[1].1.name) = (" Phones ".into(), "Phones".into());
    for button in ["Bus", "Apply"] {
        click(&mut w, button);
        let editor = w.studio.routes.as_ref().unwrap();
        assert!(editor.page == Page::Output && editor.error.contains("Phones"));
        assert_eq!(editor.outputs.rows.len(), 2);
        assert_eq!(editor.outputs.rows[0].1.name, " Phones ");
    }
    assert_eq!(doc(&w), &before);
    Ok(())
}
#[test]
fn a_deleted_output_says_what_it_takes_along() -> Result<()> {
    let mut w = window(vec![out("Phones", 2, true)])?;
    let mut next = doc(&w).clone();
    next.tracks[1].routing.output = Some("Phones".into());
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(next, path, pool)?;
    w.studio.open_routes(Page::Output);
    let draft = doc(&w).clone();
    let editor = w.studio.routes.as_mut().unwrap();
    assert_eq!(editor.outputs.cut_off(&draft), [0, 0]);
    editor.outputs.rows.clear();
    assert_eq!(editor.outputs.cut_off(&draft), [1, 1]);
    click(&mut w, "Apply");
    let now = doc(&w);
    assert!(now.tracks[0].routing.sends.is_empty());
    assert_eq!(now.tracks[1].routing.output, None);
    Ok(())
}
#[test]
fn default_gives_every_other_pair_a_path() -> Result<()> {
    let mut w = window(vec![out("Phones", 4, true), out("Odd", 3, false)])?;
    w.studio.io.output_pick = Some(Pick {
        first: 2,
        stereo: true,
    });
    w.studio.open_routes(Page::Output);
    click(&mut w, "Default");
    click(&mut w, "Apply");
    let now = doc(&w);
    let all = [("Out 1–2", 0), ("Out 5–6", 4), ("Out 7–8", 6)];
    assert_eq!(now.outputs, all.map(|(n, first)| out(n, first, true)));
    // It is still the same path.
    assert_eq!(now.tracks[0].routing.sends[0].bus, "Out 5–6");
    Ok(())
}
#[test]
fn an_output_far_away_or_beyond_the_interface_can_be_shown() -> Result<()> {
    let mut w = window(vec![out("Far", u16::MAX - 1, true), out("Near", 8, false)])?;
    w.studio.open_routes(Page::Output);
    let far = "Far: this interface has no output 65535–65536";
    for text in [far, "Near: this interface has no output 9"] {
        assert_eq!(words(&mut w, text).len(), 1, "{text}");
    }
    assert!(!w.studio.routes_changed());
    Ok(())
}
#[test]
fn default_leaves_every_path_in_use() -> Result<()> {
    // The first is not used, and one in use has no pair of its own.
    let all = [("Spare", 2, true), ("Phones", 2, true), ("Desk", 4, false)];
    let mut w = window(all.map(|(n, first, s)| out(n, first, s)).into())?;
    let mut next = doc(&w).clone();
    next.tracks[0].routing.sends[0].bus = "Phones".into();
    next.tracks[1].routing.output = Some("Desk".into());
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(next, path, pool)?;
    w.studio.open_routes(Page::Output);
    click(&mut w, "Default");
    let editor = w.studio.routes.as_ref().unwrap();
    assert_eq!(editor.outputs.warning(&editor.draft), None);
    click(&mut w, "Apply");
    let now = doc(&w);
    assert_eq!(now.tracks[0].routing.sends[0].bus, "Out 3–4");
    assert_eq!(now.tracks[1].routing.output.as_deref(), Some("Desk"));
    let names = now.outputs.iter().map(|o| o.name.as_str());
    let names = names.collect::<Vec<_>>();
    assert_eq!(names, ["Out 3–4", "Out 5–6", "Out 7–8", "Desk"]);
    Ok(())
}
#[test]
fn default_on_a_wide_interface_makes_room_for_what_is_used() -> Result<()> {
    let mut w = window(vec![out("Far", 101, false)])?;
    w.studio.io.defaults.output = 132;
    w.studio.open_routes(Page::Output);
    click(&mut w, "Default");
    click(&mut w, "Apply");
    let now = doc(&w);
    assert_eq!(now.outputs.len(), MOST_OUTPUTS);
    assert_eq!(now.outputs.last(), Some(&out("Far", 101, false)));
    assert_eq!(now.tracks[0].routing.sends[0].bus, "Far");
    Ok(())
}
#[test]
fn a_warning_stays_in_sight_below_many_paths() -> Result<()> {
    let many = (0..MOST_OUTPUTS as u16).map(|n| out(&format!("P{n}"), n, false));
    let mut w = window(many.collect())?;
    w.studio.open_routes(Page::Output);
    w.studio.routes.as_mut().unwrap().outputs.rows.remove(0);
    let apply = words(&mut w, "Apply")[0];
    let editor = w.studio.routes.as_ref().unwrap();
    let text = editor.outputs.warning(&editor.draft).unwrap();
    let warned = words(&mut w, &text)[0];
    assert!(warned.y < apply.y && apply.y - warned.y < 60. && apply.y < 800.);
    Ok(())
}
#[test]
fn an_interface_that_is_not_known_yet_says_so() -> Result<()> {
    let mut w = window(vec![])?;
    w.studio.open_routes(Page::Output);
    let text = "The channels of this interface are not known yet.";
    assert!(words(&mut w, text).is_empty());
    w.studio.io.scanned = false;
    assert_eq!(words(&mut w, text).len(), 1);
    Ok(())
}
/// Clicks a cell of the first track and then these entries.
fn choose(w: &mut Window, cell: Pos2, entries: &[&str]) {
    w.hit(cell, PointerButton::Primary);
    for entry in entries {
        let at = w.word(entry).unwrap_or_else(|| panic!("no {entry}"));
        w.hit(at + vec2(3., 5.), PointerButton::Primary);
    }
    w.frame(vec![]);
}
#[test]
fn tracks_and_sends_choose_outputs_and_buses_in_their_menus() -> Result<()> {
    let mut w = window(vec![out("Phones", 2, true)])?;
    let mut next = doc(&w).clone();
    next.tracks.push(Track::auxiliary("Hall".into()));
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(next, path, pool)?;
    w.studio.rewire(Wire::Unsend(0, 0))?;
    w.frame(vec![]);
    let top = tracks::Show::default().rulers();
    let send = pos2(142. + 75. + 30., top + 10.);
    // The word is found on the last track first.
    let cell = pos2(w.word("Master").ok_or("no output")?.x + 3., top + 30.);
    choose(&mut w, cell, &["output", "Phones"]);
    assert_eq!(doc(&w).tracks[0].routing.output.as_deref(), Some("Phones"));
    choose(&mut w, cell, &["bus", "Hall"]);
    assert_eq!(doc(&w).tracks[0].routing.output.as_deref(), Some("Hall"));
    let steps = w.studio.history.done();
    choose(&mut w, cell, &["output", "Master"]);
    assert_eq!(doc(&w).tracks[0].routing.output, None);
    assert_eq!(w.studio.history.done(), steps + 1);
    choose(&mut w, send, &["output", "Phones"]);
    let sends = &doc(&w).tracks[0].routing.sends;
    assert_eq!((sends.len(), sends[0].bus.as_str()), (1, "Phones"));
    Ok(())
}
