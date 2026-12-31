use super::super::tabbing::tests::*;
use super::super::tools::tests::Window;
use super::*;
use egui::{Key, Modifiers};

fn select(w: &mut Window, range: Range<u64>, tracks: (usize, usize)) {
    let span = tools::Span::over(tracks.0..=tracks.1, &range);
    w.studio.mark(span).unwrap();
}
/// Where the clips of a track begin.
fn starts(w: &Window, track: usize) -> Vec<u64> {
    let mut all = w.clips(track).iter().map(|c| c.0).collect::<Vec<_>>();
    all.sort_unstable();
    all
}
fn cut_at(w: &Window, track: usize, wanted: &[usize]) {
    let found = starts(w, track);
    assert_eq!(found.len(), wanted.len(), "{found:?} {}", w.studio.status);
    for (at, wanted) in found.iter().zip(wanted) {
        near(*at, *wanted);
    }
}
fn separate(w: &mut Window, ahead: u32) {
    w.studio.separate_at_transients(ahead);
    settle(w);
}

#[test]
fn every_track_is_cut_at_its_own_sounds_in_one_step() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 1));
    w.studio.ask_transients();
    w.frame(vec![]);
    let enter = egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    w.frame(vec![enter]);
    // The window goes on while the recordings are searched.
    assert_eq!(w.studio.status, tabbing::SEARCH);
    assert_eq!((starts(&w, 0), starts(&w, 1)), (vec![0], vec![0]));
    settle(&mut w);
    cut_at(&w, 0, &[0, 10_000, 20_000, 40_000]);
    cut_at(&w, 1, &[0, 10_300, 30_000]);
    assert_eq!(w.studio.status, "Separated at transients");
    let span = w.studio.span.as_ref().unwrap();
    assert_eq!((span.range(), span.tracks()), (0..48_000, 0..=1));
    // What is cut already needs no more cuts.
    separate(&mut w, 0);
    assert!(w.studio.status.starts_with("No transients"));
    w.studio.run(Action::Undo(false))?;
    assert_eq!((starts(&w, 0), starts(&w, 1)), (vec![0], vec![0]));
    Ok(())
}
#[test]
fn only_the_selection_is_cut_and_ahead_of_the_sounds() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 15_000..39_000, (0, 0));
    separate(&mut w, 10);
    cut_at(&w, 0, &[0, 20_000 - 480]);
    assert_eq!(starts(&w, 1), [0]);
    // The sound at the start of a clip does not cut the one before it.
    w.studio.run(Action::Undo(false))?;
    separate(&mut w, 0);
    let before = starts(&w, 0);
    separate(&mut w, 99);
    assert_eq!(starts(&w, 0), before);
    // Notes in the selection stay as they are.
    let mut w = with_notes()?;
    let notes = w.studio.doc.as_ref().unwrap().tracks[2].clone();
    select(&mut w, 0..48_000, (0, 2));
    separate(&mut w, 0);
    cut_at(&w, 0, &[0, 10_000, 20_000, 40_000]);
    assert!(w.studio.doc.as_ref().unwrap().tracks[2] == notes);
    Ok(())
}
#[test]
fn nothing_is_cut_once_the_selection_or_the_session_is_another() -> Result<()> {
    for how in 0..3 {
        let mut w = window()?;
        select(&mut w, 0..48_000, (0, 0));
        w.studio.separate_at_transients(0);
        assert!(w.studio.tabbing.cut.is_some());
        match how {
            0 => select(&mut w, 0..30_000, (0, 0)),
            1 => select(&mut w, 0..48_000, (0, 1)),
            _ => w.studio.doc.as_mut().unwrap().tracks[0].clips[0].gain = 0.5,
        }
        settle(&mut w);
        assert_eq!(starts(&w, 0), [0]);
        assert_eq!(w.studio.status, CHANGED);
        assert!(w.studio.tabbing.cut.is_none());
    }
    // A Tab that waits for the same search comes after the cuts.
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    select(&mut w, 0..30_000, (0, 0));
    let step = tabbing::Step {
        back: false,
        extend: false,
    };
    w.studio.tab(&[step]);
    w.studio.separate_at_transients(0);
    settle(&mut w);
    cut_at(&w, 0, &[0, 10_000, 20_000]);
    // So does one that needs no search, struck after the cuts were asked for.
    let mut w = window()?;
    select(&mut w, 0..30_000, (0, 0));
    w.studio.separate_at_transients(0);
    w.studio.tab(&[step]);
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..30_000);
    settle(&mut w);
    cut_at(&w, 0, &[0, 10_000, 20_000]);
    assert_eq!(w.studio.cursor, 48_000);
    Ok(())
}
#[test]
fn a_locked_clip_asks_before_it_is_cut() -> Result<()> {
    let mut w = window()?;
    w.studio.doc.as_mut().unwrap().tracks[0].clips[0]
        .props
        .lock
        .edit = true;
    select(&mut w, 0..48_000, (0, 0));
    w.studio.separate_at_transients(0);
    search(&mut w);
    assert_eq!(starts(&w, 0), [0]);
    let Some(edit_dialogs::Dialog::Locked(edit)) = w.studio.editing.dialog.take() else {
        panic!("no question");
    };
    w.studio.allow(*edit);
    cut_at(&w, 0, &[0, 10_000, 20_000, 40_000]);
    Ok(())
}
#[test]
fn the_most_cuts_at_once_take_no_long_time() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 1));
    let most = (1..=10_000).map(|n| n * 4).collect::<BTreeSet<u64>>();
    let cuts = [(0, most.clone()), (1, most)].into();
    let since = Instant::now();
    w.studio
        .action(Action::Command(edits::Command::SeparateAt(cuts)));
    w.frame(vec![]);
    assert_eq!(starts(&w, 1).len(), 10_001, "{}", w.studio.status);
    assert!(since.elapsed() < Duration::from_secs(60));
    Ok(())
}
/// Until the search has ended, without anything that comes of it.
fn searched(w: &Window) {
    let since = Instant::now();
    while !w.studio.tabbing.searched() {
        assert!(since.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn cuts_and_steps_wait_until_nothing_else_is_under_way() -> Result<()> {
    let step = tabbing::Step {
        back: false,
        extend: false,
    };
    // A dialog that knows the clips by their numbers.
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 1));
    w.studio.separate_at_transients(0);
    w.studio.ask_names();
    let ctx = w.ctx.clone();
    searched(&w);
    for _ in 0..3 {
        w.studio.poll_tabs(&ctx);
        assert_eq!((starts(&w, 0), starts(&w, 1)), (vec![0], vec![0]));
    }
    assert!(matches!(
        w.studio.editing.dialog,
        Some(edit_dialogs::Dialog::Rename { .. })
    ));
    w.studio.editing.dialog = None;
    w.studio.poll_tabs(&ctx);
    cut_at(&w, 0, &[0, 10_000, 20_000, 40_000]);
    cut_at(&w, 1, &[0, 10_300, 30_000]);
    // A mouse button that is held, for a step as well.
    for cut in [true, false] {
        let mut w = window()?;
        select(&mut w, 0..30_000, (0, 0));
        w.studio.tab_to_transients(true);
        match cut {
            true => w.studio.separate_at_transients(0),
            false => w.studio.tab(&[step]),
        }
        let before = w.studio.span.clone();
        let ctx = egui::Context::default();
        let button = |pressed| egui::RawInput {
            events: vec![egui::Event::PointerButton {
                pos: egui::pos2(5., 5.),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        };
        searched(&w);
        let _ = ctx.run(button(true), |ctx| w.studio.poll_tabs(ctx));
        assert!(starts(&w, 0) == [0] && w.studio.span == before);
        let _ = ctx.run(button(false), |ctx| w.studio.poll_tabs(ctx));
        assert!(starts(&w, 0) == [0] && w.studio.span == before);
        let _ = ctx.run(Default::default(), |ctx| w.studio.poll_tabs(ctx));
        assert_eq!(starts(&w, 0).len(), if cut { 3 } else { 1 });
        assert_eq!(w.studio.span == before, cut);
    }
    Ok(())
}
/// Drags in the first clip while cuts of it wait, and returns that clip.
fn dragged(from: (f32, f32), to: f32) -> Result<(u64, u64, u64)> {
    let mut w = window()?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    w.studio.separate_at_transients(0);
    searched(&w);
    let (from, to) = (w.at(from.0, 0, from.1), w.at(to, 0, from.1));
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let ctx = w.ctx.clone();
    for (n, event) in [
        egui::Event::PointerMoved(from),
        button(from, true),
        egui::Event::PointerMoved(from.lerp(to, 0.5)),
        egui::Event::PointerMoved(to),
        button(to, false),
    ]
    .into_iter()
    .enumerate()
    {
        // The pointer only goes over the clip before that. Then the search is
        // looked at first in each frame, as the window does.
        w.time += 0.4;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(Window::WIDTH, 600.),
            )),
            time: Some(w.time),
            events: vec![event],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            if n > 0 {
                w.studio.poll_tabs(ctx);
            }
            let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
            panel.show(ctx, |ui| w.studio.timeline(ui));
        });
    }
    let after = w.clips(0);
    assert_eq!(after.len(), 1, "{after:?}");
    // The clip is another now, so it is not cut any more.
    settle(&mut w);
    w.frame(vec![]);
    w.studio.poll_tabs(&ctx);
    assert_eq!((&w.clips(0), w.studio.status.as_str()), (&after, CHANGED));
    Ok(after[0])
}
#[test]
fn a_clip_trimmed_while_cuts_wait_stays_trimmed() -> Result<()> {
    let (start, _, frames) = dragged((0.998, 0.7), 0.75)?;
    assert!(
        start == 0 && frames.abs_diff(36_000) < 150,
        "{start} {frames}"
    );
    Ok(())
}
#[test]
fn a_clip_moved_while_cuts_wait_stays_moved() -> Result<()> {
    let (start, _, frames) = dragged((0.5, 0.7), 0.75)?;
    assert!(
        start.abs_diff(12_000) < 150 && frames == 48_000,
        "{start} {frames}"
    );
    Ok(())
}
#[test]
fn a_session_opened_again_is_left_alone() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    w.studio.separate_at_transients(0);
    let path = w.studio.path.clone();
    w.studio.run(Action::Open(path))?;
    select(&mut w, 0..48_000, (0, 0));
    settle(&mut w);
    assert_eq!(starts(&w, 0), [0]);
    Ok(())
}
#[test]
fn a_step_waits_for_the_answer_about_a_locked_clip() -> Result<()> {
    for yes in [true, false] {
        let mut w = window()?;
        w.studio.doc.as_mut().unwrap().tracks[0].clips[0]
            .props
            .lock
            .edit = true;
        select(&mut w, 0..30_000, (0, 0));
        w.studio.tab_to_transients(true);
        w.studio.separate_at_transients(0);
        let ctx = w.ctx.clone();
        w.studio.tab(&[tabbing::Step {
            back: false,
            extend: false,
        }]);
        search(&mut w);
        let span = w.studio.span.as_ref().unwrap().range();
        assert_eq!(span, 0..30_000);
        let Some(edit_dialogs::Dialog::Locked(edit)) = w.studio.editing.dialog.take() else {
            panic!("no question");
        };
        if yes {
            w.studio.allow(*edit);
        }
        assert_eq!(starts(&w, 0).len(), if yes { 3 } else { 1 });
        w.studio.poll_tabs(&ctx);
        near(w.studio.cursor, 40_000);
        assert!(w.studio.cursor > 30_000);
    }
    Ok(())
}
#[test]
fn a_picked_clip_is_cut_as_well() -> Result<()> {
    let mut w = window()?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    w.studio.ask_transients();
    assert!(w.studio.editing.dialog.take().is_some());
    separate(&mut w, 0);
    cut_at(&w, 0, &[0, 10_000, 20_000, 40_000]);
    assert_eq!(starts(&w, 1), [0]);
    Ok(())
}
#[test]
fn the_menu_offers_it_for_a_picked_clip() -> Result<()> {
    let mut w = window()?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    let ctx = egui::Context::default();
    let mut time = 0.;
    let mut frame = |w: &mut Window, events: Vec<egui::Event>| {
        time += 0.4;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1_200., 1_200.))),
            time: Some(time),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| w.studio.edit_menu(ui));
        })
    };
    for name in ["Separate Clip", "At Transients…"] {
        // Drawn once unseen, to find its size.
        frame(&mut w, vec![]);
        let shapes = frame(&mut w, vec![]).shapes;
        let at = shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect()),
            _ => None,
        });
        let pos = at.ok_or(name)?.center();
        frame(&mut w, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let click = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(&mut w, vec![click]);
        }
    }
    let dialog = &w.studio.editing.dialog;
    assert!(matches!(dialog, Some(edit_dialogs::Dialog::Transients(0))));
    Ok(())
}
