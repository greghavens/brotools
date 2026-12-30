use super::super::tabbing::tests::{near, window};
use super::super::tools::tests::Window;
use super::*;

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
fn doc(w: &mut Window) -> &mut Session {
    w.studio.doc.as_mut().unwrap()
}
/// Shows all it finds, down to the smallest parts.
fn all() -> Detective {
    Detective {
        sensitivity: 100,
        down_to: Pulse::SubBeat,
        ..Default::default()
    }
}
/// Until the search has ended and what it found is taken.
fn wait(w: &Window, d: &mut Detective) {
    let since = Instant::now();
    while d.job.as_ref().is_some_and(|j| !j.work.is_finished()) {
        assert!(since.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(1));
    }
    w.studio.follow_beats(d);
    assert!(d.job.is_none());
}
fn analyzed(w: &Window) -> Detective {
    let mut d = all();
    w.studio.capture(&mut d).unwrap();
    w.studio.analyze(&mut d).unwrap();
    wait(w, &mut d);
    d
}
fn shows(d: &Detective, wanted: &[usize]) {
    assert_eq!(d.shown.len(), wanted.len(), "{:?} {}", d.shown, d.message);
    for (beat, wanted) in d.shown.iter().zip(wanted) {
        near(beat.0, *wanted);
    }
}

#[test]
fn all_selected_tracks_are_cut_at_the_same_beats_in_one_step() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 1));
    let d = analyzed(&w);
    // The sounds at 10,000 and 10,300 are one beat, and the first counts.
    shows(&d, &[10_000, 20_000, 30_000, 40_000]);
    assert_eq!(d.tracks, BTreeSet::from([0, 1]));
    let cut = d.cuts(&w.studio).unwrap();
    w.studio.action(cut);
    assert_eq!(w.studio.status, "Separated at the beat triggers");
    assert_eq!(starts(&w, 0), starts(&w, 1));
    assert_eq!(starts(&w, 0).len(), 5);
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..48_000);
    w.studio.run(Action::Undo(false))?;
    assert_eq!((starts(&w, 0), starts(&w, 1)), (vec![0], vec![0]));
    Ok(())
}
#[test]
fn a_pad_cuts_ahead_and_keeps_the_beat_as_the_sync_point() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let mut d = analyzed(&w);
    d.pad = 10;
    let beats = d.shown.iter().map(|b| b.0).collect::<Vec<_>>();
    let cut = d.cuts(&w.studio).unwrap();
    w.studio.action(cut);
    assert_eq!(starts(&w, 0).len(), 4, "{}", w.studio.status);
    for beat in beats {
        let clips = &doc(&mut w).tracks[0].clips;
        let clip = clips.iter().find(|c| c.start == beat - 480).unwrap();
        assert_eq!(clip.props.sync, Some(clip.offset + 480));
    }
    Ok(())
}
#[test]
fn the_selection_gives_its_bars_and_beats() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 24_000..48_000, (0, 0));
    let mut d = Detective::default();
    w.studio.capture(&mut d)?;
    assert_eq!((d.start.as_str(), d.end.as_str()), ("1|2|000", "1|3|000"));
    assert_eq!((d.beats, d.unit), (4, 4));
    // What is typed counts for the next analysis, or is refused.
    d.end = "1|1".into();
    assert!(w.studio.analyze(&mut d).is_err() && d.job.is_none());
    d.end = "nonsense".into();
    assert!(w.studio.analyze(&mut d).is_err());
    Ok(())
}
#[test]
fn what_was_found_goes_when_the_selection_or_its_audio_changes() -> Result<()> {
    for how in 0..4 {
        for early in [true, false] {
            let mut w = window()?;
            select(&mut w, 0..48_000, (0, 0));
            let mut d = all();
            w.studio.capture(&mut d)?;
            w.studio.analyze(&mut d)?;
            if !early {
                wait(&w, &mut d);
                shows(&d, &[10_000, 20_000, 40_000]);
            }
            match how {
                0 => select(&mut w, 0..30_000, (0, 0)),
                1 | 2 => {
                    let before = doc(&mut w).clone();
                    let clips = &mut doc(&mut w).tracks[0].clips;
                    match how {
                        1 => (clips[0].offset, clips[0].frames) = (100, 47_900),
                        _ => clips.clear(),
                    }
                    w.studio.history.record(before);
                }
                _ => {
                    let path = w.studio.path.with_file_name("Copy.brotools");
                    doc(&mut w).clone().save_new(&path)?;
                    w.studio.run(Action::Open(path))?;
                    select(&mut w, 0..48_000, (0, 0));
                }
            }
            wait(&w, &mut d);
            assert!(d.shown.is_empty(), "{how} {early}");
            assert!(d.cuts(&w.studio).is_none());
        }
    }
    Ok(())
}
#[test]
fn a_place_that_makes_no_sense_says_so() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let mut d = analyzed(&w);
    let end = std::mem::replace(&mut d.end, "1|1".into());
    w.studio.follow_beats(&mut d);
    assert!(d.shown.is_empty() && d.cuts(&w.studio).is_none());
    assert!(d.fault.is_some());
    // Put right, they show again without another search.
    d.end = end;
    w.studio.follow_beats(&mut d);
    shows(&d, &[10_000, 20_000, 40_000]);
    assert!(d.fault.is_none());
    Ok(())
}
#[test]
fn a_session_opened_again_begins_without_beats() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let mut d = all();
    w.studio.capture(&mut d)?;
    w.studio.analyze(&mut d)?;
    let gone = d.job.as_ref().unwrap().gone.clone();
    w.studio.editing.detective = Some(d);
    let path = w.studio.path.clone();
    w.studio.run(Action::Open(path))?;
    assert!(w.studio.editing.detective.is_none() && gone.load(Relaxed));
    Ok(())
}
#[test]
fn cuts_leave_the_beats_as_they_are() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let mut d = analyzed(&w);
    let cut = d.cuts(&w.studio).unwrap();
    w.studio.action(cut);
    w.studio.follow_beats(&mut d);
    shows(&d, &[10_000, 20_000, 40_000]);
    // Other tracks can take the same beats, as from a kick to all drums.
    select(&mut w, 0..48_000, (0, 1));
    w.studio.follow_beats(&mut d);
    shows(&d, &[10_000, 20_000, 40_000]);
    let cut = d.cuts(&w.studio).unwrap();
    w.studio.action(cut);
    assert_eq!(starts(&w, 0), starts(&w, 1));
    // Back at the same selection, they show again.
    select(&mut w, 0..30_000, (0, 1));
    w.studio.follow_beats(&mut d);
    assert!(d.shown.is_empty());
    select(&mut w, 0..48_000, (0, 1));
    w.studio.follow_beats(&mut d);
    shows(&d, &[10_000, 20_000, 40_000]);
    Ok(())
}
#[test]
fn a_locked_clip_asks_before_it_is_cut() -> Result<()> {
    let mut w = window()?;
    doc(&mut w).tracks[0].clips[0].props.lock.edit = true;
    select(&mut w, 0..48_000, (0, 0));
    let cut = analyzed(&w).cuts(&w.studio).unwrap();
    w.studio.action(cut);
    assert_eq!(starts(&w, 0), [0]);
    let Some(edit_dialogs::Dialog::Locked(edit)) = w.studio.editing.dialog.take() else {
        panic!("no question");
    };
    w.studio.allow(*edit);
    assert_eq!(starts(&w, 0).len(), 4);
    Ok(())
}
#[test]
fn a_closed_window_ends_the_search() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let mut d = all();
    w.studio.capture(&mut d)?;
    w.studio.analyze(&mut d)?;
    let gone = d.job.as_ref().unwrap().gone.clone();
    drop(d);
    assert!(gone.load(Relaxed));
    Ok(())
}

/// The middle of a text that the window shows.
fn find(shapes: &[egui::epaint::ClippedShape], wanted: &str) -> Option<egui::Pos2> {
    fn within(shape: &egui::Shape, wanted: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == wanted => {
                Some(t.visual_bounding_rect().center())
            }
            egui::Shape::Vec(all) => all.iter().find_map(|s| within(s, wanted)),
            _ => None,
        }
    }
    shapes.iter().find_map(|s| within(&s.shape, wanted))
}
struct Screen(egui::Context, f64);
impl Screen {
    fn frame(
        &mut self,
        w: &mut Window,
        free: bool,
        events: Vec<egui::Event>,
    ) -> (Vec<egui::epaint::ClippedShape>, Option<Action>) {
        self.1 += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1_200., 800.))),
            time: Some(self.1),
            events,
            ..Default::default()
        };
        let mut act = None;
        let out = self.0.run(input, |ctx| {
            let new = w.studio.detective_window(ctx, free).1;
            act = act.take().or(new);
        });
        (out.shapes, act)
    }
    fn click(&mut self, w: &mut Window, free: bool, name: &str) -> Option<Action> {
        let (shapes, _) = self.frame(w, free, vec![]);
        let pos = find(&shapes, name).unwrap_or_else(|| panic!("no {name}"));
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(w, free, vec![egui::Event::PointerMoved(pos)]);
        self.frame(w, free, vec![button(true)]);
        self.frame(w, free, vec![button(false)]).1
    }
}
#[test]
fn its_buttons_capture_analyze_and_separate() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 1));
    w.studio.open_detective();
    let mut screen = Screen(egui::Context::default(), 0.);
    screen.frame(&mut w, true, vec![]);
    // Nothing can be pressed while a dialog or a recording holds the session.
    screen.click(&mut w, false, "Capture Selection");
    let start = |w: &Window| w.studio.editing.detective.as_ref().unwrap().start.clone();
    assert_eq!(start(&w), "1|1");
    screen.click(&mut w, true, "Capture Selection");
    assert_eq!(start(&w), "1|1|000");
    screen.click(&mut w, true, "Sub-Beats");
    screen.click(&mut w, true, "Analyze");
    let since = Instant::now();
    while w.studio.editing.detective.as_ref().unwrap().found.is_none() {
        assert!(since.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(1));
        screen.frame(&mut w, true, vec![]);
    }
    // At first no beats show, so there is nothing to cut.
    assert!(screen.click(&mut w, true, "Separate").is_none());
    w.studio.editing.detective.as_mut().unwrap().sensitivity = 100;
    let cut = screen.click(&mut w, true, "Separate").expect("no cuts");
    w.studio.action(cut);
    assert_eq!((starts(&w, 0).len(), starts(&w, 1).len()), (5, 5));
    Ok(())
}
#[test]
fn beats_show_on_the_selected_tracks_alone() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let d = analyzed(&w);
    let lines = |track| {
        let ctx = egui::Context::default();
        let out = ctx.run(Default::default(), |ctx| {
            let p = ctx.debug_painter();
            let lane = Rect::from_min_size(egui::Pos2::ZERO, vec2(480., 50.));
            d.show(&p, track, lane, |at| at as f32 / 100.);
        });
        let line =
            |s: &&egui::epaint::ClippedShape| matches!(s.shape, egui::Shape::LineSegment { .. });
        out.shapes.iter().filter(line).count()
    };
    assert_eq!((lines(0), lines(1)), (3, 0));
    Ok(())
}
