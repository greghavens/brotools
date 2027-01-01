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
    let busy = |j: &Job| j.work.as_ref().is_some_and(|w| !w.is_finished());
    while d.job.as_ref().is_some_and(busy) {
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
        near(beat.at, *wanted);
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
    let beats = d.shown.iter().map(|b| b.at).collect::<Vec<_>>();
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
/// Changes the session as an edit does.
fn edit(w: &mut Window, how: impl FnOnce(&mut Session)) {
    let before = doc(w).clone();
    how(doc(w));
    doc(w).mark_tracks();
    w.studio.history.record(before);
}
#[test]
fn a_copy_of_the_audio_does_not_stand_in_for_it() -> Result<()> {
    let mut w = window()?;
    edit(&mut w, |doc| {
        let mut copy = doc.tracks[0].clone();
        copy.name = "Copy".into();
        doc.tracks.push(copy);
    });
    select(&mut w, 0..48_000, (0, 0));
    let mut d = analyzed(&w);
    shows(&d, &[10_000, 20_000, 40_000]);
    // The track may go elsewhere and get another name.
    edit(&mut w, |doc| {
        doc.tracks.swap(0, 1);
        doc.tracks[1].name = "Drum".into();
    });
    w.studio.follow_beats(&mut d);
    shows(&d, &[10_000, 20_000, 40_000]);
    edit(&mut w, |doc| {
        let clip = &mut doc.tracks[1].clips[0];
        (clip.offset, clip.frames) = (100, 47_900);
    });
    w.studio.follow_beats(&mut d);
    assert!(d.found.is_none() && d.shown.is_empty() && d.message == CHANGED);
    Ok(())
}
#[test]
fn another_kind_of_analysis_needs_a_new_search() -> Result<()> {
    for early in [true, false] {
        let mut w = window()?;
        select(&mut w, 0..48_000, (0, 0));
        let mut d = all();
        w.studio.capture(&mut d)?;
        w.studio.analyze(&mut d)?;
        if !early {
            wait(&w, &mut d);
            assert!(!d.shown.is_empty());
        }
        d.how = Emphasis::Low;
        w.studio.follow_beats(&mut d);
        assert!(d.job.is_none() && d.found.is_none() && d.cuts(&w.studio).is_none());
    }
    Ok(())
}
#[test]
fn a_search_ends_with_the_selection_it_was_for() -> Result<()> {
    for how in 0..3 {
        let mut w = window()?;
        select(&mut w, 0..48_000, (0, 0));
        let mut d = all();
        w.studio.capture(&mut d)?;
        w.studio.analyze(&mut d)?;
        let gone = d.job.as_ref().unwrap().gone.clone();
        match how {
            0 => select(&mut w, 0..30_000, (0, 0)),
            1 => select(&mut w, 0..48_000, (0, 1)),
            _ => w.studio.span = None,
        }
        w.studio.follow_beats(&mut d);
        assert!(d.job.is_none() && gone.load(Relaxed), "{how}");
        // The old selection does not bring it back.
        select(&mut w, 0..48_000, (0, 0));
        w.studio.follow_beats(&mut d);
        assert!(d.found.is_none() && d.shown.is_empty());
    }
    Ok(())
}
#[test]
fn a_cut_within_a_crossfade_changes_nothing_that_is_heard() -> Result<()> {
    let mut w = window()?;
    let range = 0..48_000;
    let one = doc(&mut w).tracks[0].clone();
    let whole = heard(&one, &range);
    assert_eq!(whole.len(), 1);
    // Two recordings that play together, cut at one place, in any order. Then
    // one that plays twice.
    let tape = |name: &str| (PathBuf::from(name), None, None, 0, None);
    let of = |name: &str, start, frames| Clip {
        media: name.into(),
        start,
        offset: start,
        frames,
        ..one.clips[0].clone()
    };
    let audible = |t: &brotools_engine::Track| {
        let all = heard(t, &range).into_iter().map(|h| h.0);
        all.collect::<Vec<_>>()
    };
    for name in ["b.wav", "a.wav"] {
        let mut both = one.clone();
        both.clips = vec![of("a.wav", 0, 30_000), of(name, 20_000, 20_000)];
        let before = audible(&both);
        let mut parted = Session::clone(doc(&mut w));
        parted.tracks[0] = both;
        parted.separate_beats(
            &BTreeSet::from([0]),
            &[(10_000, None), (25_000, None)].into(),
        )?;
        assert!(parted.tracks[0].clips.len() > 3);
        assert_eq!(audible(&parted.tracks[0]), before);
        // In any order of the clips.
        parted.tracks[0].clips.reverse();
        assert_eq!(audible(&parted.tracks[0]), before);
        assert!(before.len() == 2 && before.iter().any(|s| s.1 == tape(name)));
    }
    Ok(())
}
#[test]
fn thousands_of_clips_are_looked_through_in_a_moment() -> Result<()> {
    let mut w = window()?;
    let mut track = doc(&mut w).tracks[0].clone();
    let clip = track.clips[0].clone();
    // None of them goes on in the next one.
    let own = |n: u64| Clip {
        start: n * 100,
        offset: 40_000 - n * 4,
        frames: 50,
        ..clip.clone()
    };
    track.clips = (0..10_000).map(own).collect();
    let since = Instant::now();
    assert_eq!(heard(&track, &(0..1_000_000)).len(), 10_000);
    assert!(since.elapsed() < Duration::from_secs(20));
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
    // Only where it is not cut off.
    let seen = |s: &egui::epaint::ClippedShape| {
        within(&s.shape, wanted).filter(|at| s.clip_rect.contains(*at))
    };
    shapes.iter().find_map(seen)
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
    // What went wrong can be read.
    let end = std::mem::replace(
        &mut w.studio.editing.detective.as_mut().unwrap().end,
        "1|1".into(),
    );
    screen.frame(&mut w, true, vec![]);
    let (shapes, _) = screen.frame(&mut w, true, vec![]);
    let detective = w.studio.editing.detective.as_mut().unwrap();
    assert!(find(&shapes, detective.fault.as_ref().unwrap()).is_some());
    detective.end = end;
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
    let bars = Bars::new(w.studio.doc.as_ref().unwrap(), &w.studio.score);
    let lines = |track| {
        let ctx = egui::Context::default();
        let out = ctx.run(Default::default(), |ctx| {
            let p = ctx.debug_painter();
            let lane = Rect::from_min_size(egui::Pos2::ZERO, vec2(480., 50.));
            d.show(&p, track, lane, |at| at as f32 / 100., &bars);
        });
        let line =
            |s: &&egui::epaint::ClippedShape| matches!(s.shape, egui::Shape::LineSegment { .. });
        out.shapes.iter().filter(line).count()
    };
    assert_eq!((lines(0), lines(1)), (3, 0));
    Ok(())
}

/// Lines at 10,000, 20,000 and 40,000 on the first track, with the Grabber.
fn lined() -> Result<Window> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let d = analyzed(&w);
    shows(&d, &[10_000, 20_000, 40_000]);
    w.studio.editing.detective = Some(d);
    w.studio.tool = tools::Tool::Grab;
    w.frame(vec![]);
    Ok(w)
}
fn own(w: &mut Window) -> &mut Detective {
    w.studio.editing.detective.as_mut().unwrap()
}
fn lines(w: &mut Window) -> Vec<u64> {
    own(w).shown.iter().map(|l| l.at).collect()
}
/// Each within what the mouse can tell.
fn about(found: Vec<u64>, wanted: &[u64]) {
    let near = |(a, b): (&u64, &u64)| a.abs_diff(*b) < 150;
    let all = found.len() == wanted.len() && found.iter().zip(wanted).all(near);
    assert!(all, "{found:?} {wanted:?}");
}
fn at(w: &Window, frame: u64) -> egui::Pos2 {
    w.at(frame as f32 / 48_000., 0, 0.7)
}
fn click(w: &mut Window, frame: u64, modifiers: egui::Modifiers, times: usize) {
    let pos = at(w, frame);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    w.frame(vec![egui::Event::PointerMoved(pos)]);
    // Each in a frame of its own, as a hand does it.
    for n in 0..2 * times {
        if n > 0 {
            w.time -= 0.35;
        }
        w.frame(vec![button(n % 2 == 0)]);
    }
    w.frame(vec![]);
}
const PLAIN: egui::Modifiers = egui::Modifiers::NONE;

#[test]
fn the_grabber_inserts_moves_and_removes_lines() -> Result<()> {
    let mut w = lined()?;
    let before = w.clips(0);
    click(&mut w, 30_000, PLAIN, 1);
    about(lines(&mut w), &[10_000, 20_000, 30_000, 40_000]);
    // Close to one, that one goes there.
    click(&mut w, 30_700, PLAIN, 1);
    about(lines(&mut w), &[10_000, 20_000, 30_700, 40_000]);
    let (from, to) = (at(&w, 20_000), at(&w, 24_000));
    w.drag(from, to);
    about(lines(&mut w), &[10_000, 24_000, 30_700, 40_000]);
    // None passes the one beside it, on either side.
    let (from, to) = (at(&w, 24_000), at(&w, 4_000));
    w.drag(from, to);
    let now = lines(&mut w);
    assert_eq!((now.len(), now[1]), (4, now[0] + 1));
    let (from, to) = (at(&w, 30_700), at(&w, 46_000));
    w.drag(from, to);
    let now = lines(&mut w);
    assert_eq!((now.len(), now[2] + 1), (4, now[3]));
    click(&mut w, 40_000, egui::Modifiers::ALT, 1);
    assert_eq!(lines(&mut w).len(), 3);
    // Beside a line those keys do nothing.
    for held in [egui::Modifiers::ALT, egui::Modifiers::COMMAND] {
        click(&mut w, 44_000, held, 1);
        assert_eq!(lines(&mut w).len(), 3);
    }
    // The clips stay, and so does the selection, and nothing is to be undone.
    let from = at(&w, 5_000);
    let to = at(&w, 45_000);
    w.drag(from, to);
    assert_eq!(w.clips(0), before);
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..48_000);
    assert_eq!(w.studio.history.done(), 0);
    // What is separated is what shows.
    let cut = own(&mut w).shown.iter().map(|l| l.at).collect::<Vec<_>>();
    let act = w.studio.editing.detective.as_ref().unwrap();
    let act = act.cuts(&w.studio).unwrap();
    w.studio.action(act);
    assert_eq!(starts(&w, 0)[1..], cut);
    Ok(())
}
#[test]
fn a_drag_given_up_leaves_the_line_where_it_was() -> Result<()> {
    let mut w = lined()?;
    let before = lines(&mut w);
    let (from, to) = (at(&w, 20_000), at(&w, 24_000));
    let button = |pressed| egui::Event::PointerButton {
        pos: if pressed { from } else { to },
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    w.frame(vec![egui::Event::PointerMoved(from)]);
    w.frame(vec![button(true)]);
    w.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
    w.frame(vec![egui::Event::PointerMoved(to)]);
    assert!(own(&mut w).drag.is_some_and(|d| d.1 > d.0 + 3_000));
    w.frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: PLAIN,
    }]);
    w.frame(vec![button(false)]);
    assert_eq!(lines(&mut w), before);
    assert!(own(&mut w).drag.is_none());
    Ok(())
}
#[test]
fn other_tools_tracks_and_places_keep_their_clips() -> Result<()> {
    // The tool that selects does so, over lines too.
    let mut w = lined()?;
    w.studio.tool = tools::Tool::Select;
    let (from, to) = (at(&w, 20_000), at(&w, 30_000));
    w.drag(from, to);
    let range = w.studio.span.as_ref().unwrap().range();
    assert!(range.start.abs_diff(20_000) < 150 && range.end.abs_diff(30_000) < 150);
    // A track without lines can be grabbed.
    let mut w = lined()?;
    let (from, to) = (w.at(0.4, 1, 0.7), w.at(0.6, 1, 0.7));
    w.drag(from, to);
    assert!(w.clips(1)[0].0.abs_diff(9_600) < 150);
    // So can this one with the window closed, or with no line in view.
    for closed in [true, false] {
        let mut w = lined()?;
        match closed {
            true => w.studio.editing.detective = None,
            false => own(&mut w).shown.clear(),
        }
        let (from, to) = (at(&w, 19_200), at(&w, 28_800));
        w.drag(from, to);
        assert!(w.clips(0)[0].0.abs_diff(9_600) < 150, "{closed}");
    }
    Ok(())
}
#[test]
fn outside_of_the_selection_clips_are_grabbed() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..30_000, (0, 0));
    let d = analyzed(&w);
    shows(&d, &[10_000, 20_000]);
    w.studio.editing.detective = Some(d);
    w.studio.tool = tools::Tool::Grab;
    w.frame(vec![]);
    let (from, to) = (at(&w, 34_000), at(&w, 43_600));
    w.drag(from, to);
    assert!(w.clips(0)[0].0.abs_diff(9_600) < 150);
    Ok(())
}
#[test]
fn a_drag_that_ends_out_of_sight_changes_nothing() -> Result<()> {
    let mut w = lined()?;
    let before = lines(&mut w);
    let (from, to) = (at(&w, 20_000), at(&w, 24_000));
    let button = |pressed| egui::Event::PointerButton {
        pos: if pressed { from } else { to },
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    for wide in [false, true] {
        w.frame(vec![egui::Event::PointerMoved(from)]);
        w.frame(vec![button(true)]);
        w.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        w.frame(vec![egui::Event::PointerMoved(to)]);
        assert!(own(&mut w).drag.is_some());
        if wide {
            // Another analysis takes the place of this one.
            let mut d = w.studio.editing.detective.take().unwrap();
            w.studio.analyze(&mut d)?;
            assert!(d.drag.is_none() && d.chosen.is_none());
            wait(&w, &mut d);
            w.studio.editing.detective = Some(d);
            w.frame(vec![button(false)]);
        } else {
            // The button is let go while the window does not show the tracks.
            w.time += 0.4;
            let input = egui::RawInput {
                time: Some(w.time),
                events: vec![button(false)],
                ..Default::default()
            };
            let _ = w.ctx.clone().run(input, |_| {});
        }
        w.frame(vec![]);
        assert!(own(&mut w).drag.is_none());
        assert_eq!(lines(&mut w), before);
    }
    Ok(())
}
#[test]
fn a_line_that_is_kept_outlasts_a_lower_sensitivity() -> Result<()> {
    let mut w = lined()?;
    click(&mut w, 20_000, egui::Modifiers::COMMAND, 1);
    let mut d = w.studio.editing.detective.take().unwrap();
    d.down_to = Pulse::Bar;
    w.studio.follow_beats(&mut d);
    shows(&d, &[20_000]);
    d.sensitivity = 0;
    w.studio.follow_beats(&mut d);
    assert!(d.shown.is_empty());
    // A new analysis begins anew.
    d.sensitivity = 100;
    w.studio.analyze(&mut d)?;
    wait(&w, &mut d);
    assert!(d.shown.is_empty());
    Ok(())
}
#[test]
fn a_double_click_asks_for_the_bar_and_beat() -> Result<()> {
    let mut w = lined()?;
    // The click that makes a line does not ask about it.
    click(&mut w, 30_000, PLAIN, 2);
    assert!(w.studio.editing.dialog.is_none());
    assert_eq!(lines(&mut w).len(), 4);
    click(&mut w, 20_000, PLAIN, 2);
    let Some(edit_dialogs::Dialog::Trigger { at, .. }) = w.studio.editing.dialog.take() else {
        panic!("no question");
    };
    near(at, 20_000);
    w.studio.set_trigger(at, "1|2".into());
    assert!(w.studio.editing.dialog.is_none(), "{}", w.studio.status);
    let bars = Bars::new(w.studio.doc.as_ref().unwrap(), &w.studio.score);
    let shown = &w.studio.editing.detective.as_ref().unwrap().shown;
    let line = shown.iter().find(|l| l.at == at).unwrap();
    assert_eq!(
        (written(line, &bars).as_str(), line.pulse),
        ("1|2|000", Pulse::Beat)
    );
    // One that cannot be is asked for again, and changes nothing.
    let before = shown.clone();
    for wrong in ["1|3", "7|1", "x"] {
        w.studio.set_trigger(at, wrong.into());
        assert!(w.studio.status.starts_with("Error"));
        assert!(w.studio.editing.dialog.take().is_some());
        assert!(own(&mut w).shown == before);
    }
    // A click close by takes it along with its bar and beat.
    click(&mut w, 20_900, PLAIN, 1);
    assert_eq!(own(&mut w).shown[1].place.beat, 2);
    about(lines(&mut w), &[10_000, 20_900, 30_000, 40_000]);
    // One right at the start of the selection cannot go behind that, and says so.
    click(&mut w, 40, PLAIN, 1);
    let first = lines(&mut w)[0];
    own(&mut w).change(|all, passage| all.shift(first, 0, passage));
    w.studio.set_trigger(0, "1|1".into());
    assert!(w.studio.editing.dialog.is_none(), "{}", w.studio.status);
    let before = lines(&mut w);
    let (from, to) = (w.at(0., 0, 0.7), w.at(4_000. / 48_000., 0, 0.7));
    w.drag(from + vec2(1., 0.), to);
    assert_eq!(lines(&mut w), before);
    assert!(own(&mut w).message.contains("do not fit"));
    Ok(())
}
#[test]
fn scroll_next_goes_from_line_to_line() -> Result<()> {
    let mut w = lined()?;
    w.studio.show_from(0., 4_000.);
    let mut d = w.studio.editing.detective.take().unwrap();
    let mut next = |w: &mut Window, back| {
        w.studio.next_beat(&mut d, back);
        let sight = w.studio.sight();
        (sight.first() + sight.visible() / 2.) as usize
    };
    for (back, wanted) in [
        (false, 10_000),
        (false, 20_000),
        (false, 40_000),
        (false, 40_000),
        (true, 20_000),
        (true, 10_000),
        (true, 10_000),
    ] {
        let middle = next(&mut w, back);
        assert!(middle.abs_diff(wanted) < 20, "{middle} {wanted}");
    }
    assert!((w.studio.sight().visible() - 4_000.).abs() < 20.);
    // One right at the start is the first, and a new analysis begins anew.
    d.change(|all, _| {
        all.insert(0, 1);
        Ok(())
    });
    w.studio.show_from(0., 4_000.);
    w.studio.analyze(&mut d)?;
    assert!(d.chosen.is_none());
    wait(&w, &mut d);
    d.change(|all, _| {
        all.insert(0, 1);
        Ok(())
    });
    w.studio.next_beat(&mut d, false);
    assert_eq!(d.chosen, Some(0));
    Ok(())
}
#[test]
fn tapping_along_finds_the_end() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let mut d = Detective {
        start: "3|2".into(),
        ..Default::default()
    };
    assert!(w.studio.tap(&mut d, 10.).is_err());
    // Four beats in the second that is selected, tapped not quite evenly.
    for at in [10.24, 10.51, 10.75, 11.01] {
        w.studio.tap(&mut d, at)?;
    }
    assert_eq!(d.end, "4|2|000");
    // After a pause it begins anew, here with two beats.
    assert!(w.studio.tap(&mut d, 20.).is_err());
    w.studio.tap(&mut d, 20.5)?;
    assert_eq!(d.end, "3|4|000");
    Ok(())
}
/// The bars of the session go by the beats, and notes stay or move along.
#[test]
fn the_bars_of_the_session_go_by_the_beats() -> Result<()> {
    for stay in [true, false] {
        let mut w = window()?;
        let mut track = brotools_engine::Track::auxiliary("Notes".into());
        track.routing.auxiliary = false;
        let note = |tick, status| brotools_engine::midi::Event {
            tick,
            status,
            meta: None,
            data: vec![60, 100],
            was: None,
        };
        let end = brotools_engine::midi::Event {
            meta: Some(0x2f),
            data: vec![],
            ..note(1_000, 0xff)
        };
        track.midi = Some(brotools_engine::midi::MidiTrack {
            patch: Default::default(),
            format: 1,
            ppq: 960,
            events: Arc::new(vec![note(700, 0x90), note(1_000, 0x80), end]),
        });
        edit(&mut w, |doc| doc.tracks.push(track));
        select(&mut w, 0..48_000, (0, 1));
        let mut d = analyzed(&w);
        d.mode = Mode::Mark;
        w.studio.follow_beats(&mut d);
        let shown = d.shown.iter().map(|l| l.at).collect::<Vec<_>>();
        let before = w.studio.doc.clone().unwrap();
        let heard = |w: &Window| {
            let doc = w.studio.doc.as_ref().unwrap();
            let score = brotools_engine::midi::Score::compile(doc).unwrap();
            score.notes.last().unwrap()[0].start
        };
        let was = heard(&w);
        assert!(w.studio.beat_marks(&d)?.is_none());
        let asked = w.studio.editing.dialog.take();
        let Some(edit_dialogs::Dialog::Realign(marks, meter, true)) = asked else {
            panic!("it asks about the notes");
        };
        let command = Command::MarkBeats(marks, meter, stay);
        w.studio.run(Action::Command(command))?;
        let now = w.studio.doc.clone().unwrap();
        let bars = Bars::new(&now, &w.studio.score);
        let places = shown.iter().map(|at| bars.written(*at)).collect::<Vec<_>>();
        let wanted = ["1|1|480", "1|1|720", "1|2|240", "1|2|720"];
        assert_eq!(places, wanted);
        assert_eq!(bars.written(0), "1|1|000");
        assert_eq!(bars.written(48_000), "1|3|000");
        for (old, new) in before.tracks.iter().zip(&now.tracks) {
            assert_eq!(old.clips, new.clips);
        }
        let notes = |s: &Session| s.tracks.last().unwrap().midi.as_ref().unwrap().events[0].tick;
        match stay {
            true => assert!(heard(&w).abs_diff(was) <= 25 && notes(&now) != 700),
            false => assert!(heard(&w).abs_diff(was) > 100 && notes(&now) == 700),
        }
        w.studio.run(Action::Undo(false))?;
        assert!(w.studio.doc == Some(before));
    }
    Ok(())
}
/// Clips that Beat Detective has cut go to the bars and beats they stand for.
#[test]
fn separated_clips_are_conformed_to_the_beats() -> Result<()> {
    // The sounds are 10,000 frames apart, and a 16th note has 6,000.
    let conformed = |change: fn(&mut Detective)| -> Result<Vec<u64>> {
        let mut w = window()?;
        select(&mut w, 0..48_000, (0, 1));
        let mut d = analyzed(&w);
        w.studio.action(d.cuts(&w.studio).unwrap());
        let before = w.studio.doc.clone();
        (d.mode, d.contains) = (Mode::Conform, 16);
        change(&mut d);
        let moves = w.studio.conform(&d)?;
        w.studio.run(Action::Command(Command::Conform(moves)))?;
        assert_eq!(starts(&w, 0), starts(&w, 1));
        assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..48_000);
        let done = starts(&w, 0);
        // One step, unless every clip has stayed.
        if w.studio.doc != before {
            w.studio.run(Action::Undo(false))?;
        }
        assert!(w.studio.doc == before);
        Ok(done)
    };
    let check = |now: Vec<u64>, wanted: &[usize]| {
        assert_eq!(now.len(), wanted.len(), "{now:?}");
        now.iter().zip(wanted).for_each(|(n, w)| near(*n, *w));
    };
    check(conformed(|_| ())?, &[0, 12_000, 18_000, 30_000, 42_000]);
    check(
        conformed(|d| d.strength = Some(50))?,
        &[0, 11_000, 19_000, 30_000, 41_000],
    );
    // All are within two thirds of half the way to the next line.
    check(
        conformed(|d| d.exclude = Some(70))?,
        &[0, 10_000, 20_000, 30_000, 40_000],
    );
    // The second eighth of each beat comes where a triplet has its third.
    check(
        conformed(|d| d.swing = Some((8, 100)))?,
        &[0, 6_000, 18_000, 30_000, 40_000],
    );
    Ok(())
}
/// The gaps that conforming leaves are filled, with a crossfade ahead of each clip.
#[test]
fn smoothing_fills_the_gaps_between_conformed_clips() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 1));
    let mut d = analyzed(&w);
    w.studio.action(d.cuts(&w.studio).unwrap());
    (d.mode, d.contains) = (Mode::Conform, 16);
    let moves = w.studio.conform(&d)?;
    w.studio.run(Action::Command(Command::Conform(moves)))?;
    let sorted = |w: &Window, t: usize| {
        let mut all = w.studio.doc.as_ref().unwrap().tracks[t].clips.clone();
        all.sort_by_key(|c| c.start);
        all
    };
    let end = |c: &Clip| c.start + c.frames;
    let old = sorted(&w, 0);
    assert!(old.windows(2).any(|p| end(&p[0]) < p[1].start));
    for fade in [None, Some(240)] {
        w.studio.run(Action::Command(Command::Smooth(fade)))?;
        for t in [0, 1] {
            let now = sorted(&w, t);
            assert_eq!(now.len(), old.len());
            for (n, pair) in now.windows(2).enumerate() {
                // What was there still plays at the same time.
                let place = |c: &Clip| c.start as i64 - c.offset as i64;
                assert_eq!(place(&pair[1]), place(&sorted(&w, 0)[n + 1]));
                let over = end(&pair[0]) - pair[1].start;
                assert_eq!(over, fade.unwrap_or(0), "{n}");
                assert_eq!(pair[0].crossfades(&pair[1]), fade.is_some());
            }
        }
        // Where a gap was, the clip ahead of it keeps its beat.
        let kept = sorted(&w, 0)[2].sync_point();
        assert_eq!(kept, Some(old[2].start));
        w.studio.run(Action::Undo(false))?;
        assert_eq!(sorted(&w, 0), old);
    }
    Ok(())
}
/// Each track is analyzed by itself, and all are cut at the beats of both.
#[test]
fn beats_are_collected_from_one_track_after_the_other() -> Result<()> {
    let mut w = window()?;
    select(&mut w, 0..48_000, (0, 0));
    let mut d = analyzed(&w);
    let first = d.shown.iter().map(|l| l.at).collect::<Vec<_>>();
    w.studio.collect_beats(&mut d, false)?;
    select(&mut w, 0..48_000, (1, 1));
    w.studio.analyze(&mut d)?;
    wait(&w, &mut d);
    let second = d.shown.iter().map(|l| l.at).collect::<Vec<_>>();
    let close = |all: &[u64], at: u64| all.iter().any(|a| a.abs_diff(at) <= 960);
    w.studio.collect_beats(&mut d, true)?;
    d.collects = true;
    select(&mut w, 0..48_000, (0, 1));
    w.studio.follow_beats(&mut d);
    // All of the first, with only what is new on the second.
    let new = second.iter().copied().filter(|at| !close(&first, *at));
    let mut wanted = first.iter().copied().chain(new).collect::<Vec<_>>();
    wanted.sort_unstable();
    assert!(wanted.len() > first.len() && wanted.len() < first.len() + second.len());
    let shown = d.shown.iter().map(|l| l.at).collect::<Vec<_>>();
    assert_eq!(shown, wanted);
    for (i, color) in INKS.iter().enumerate() {
        assert!(!INKS[..i].contains(color));
    }
    let original = d.collected.as_ref().unwrap();
    let expected = original.beats.clone();
    let colors = original.passes.clone();
    w.studio.save_collection(&d)?;
    w.studio.run(Action::Undo(false))?;
    assert!(
        w.studio
            .doc
            .as_ref()
            .unwrap()
            .grouping
            .beat_collection
            .is_none()
    );
    w.studio.run(Action::Undo(true))?;
    w.studio.doc.as_mut().unwrap().sample_rate += 1;
    assert!(w.studio.recall_collection(&mut d).is_err());
    w.studio.doc.as_mut().unwrap().sample_rate -= 1;
    let json = serde_json::to_vec(w.studio.doc.as_ref().unwrap())?;
    w.studio.doc = Some(serde_json::from_slice(&json)?);
    d.collected = None;
    select(&mut w, 0..24000, (0, 1));
    assert!(w.studio.recall_collection(&mut d).is_err());
    assert!(d.collected.is_none());
    select(&mut w, 0..48000, (0, 1));
    w.studio.recall_collection(&mut d)?;
    w.studio.follow_beats(&mut d);
    let restored = d.collected.as_ref().unwrap();
    assert_eq!(restored.beats, expected);
    assert_eq!(restored.passes, colors);
    assert_eq!(d.shown.iter().map(|l| l.at).collect::<Vec<_>>(), wanted);
    let passes = &d.collected.as_ref().unwrap().passes;
    assert!(
        shown
            .iter()
            .all(|at| passes[at] == usize::from(!first.contains(at)))
    );
    let cut = d.cuts(&w.studio).unwrap();
    w.studio.action(cut);
    assert_eq!(starts(&w, 0), starts(&w, 1));
    assert_eq!(starts(&w, 0).len(), wanted.len() + 1);
    Ok(())
}
/// One second is taken for a bar of 4/4, so its sounds lie at 800, 1600 and 3200 of
/// 3840 ticks, and the 16th notes beside them at 720, 1680 and 3120.
#[test]
fn a_groove_is_taken_kept_and_given_to_notes_and_clips() -> Result<()> {
    use brotools_engine::{Feel, midi};
    let mut w = window()?;
    let dir = tempfile::tempdir()?;
    w.studio.rack.shelf = presets::Shelf::at(dir.path());
    select(&mut w, 0..48_000, (0, 0));
    let mut d = Detective {
        mode: Mode::Groove,
        ..all()
    };
    w.studio.analyze(&mut d)?;
    wait(&w, &mut d);
    let ask = |w: &mut Window, d: &mut Detective, keep| {
        d.extract = Some(grooves::Extract {
            comment: "Late".into(),
            name: "Shuffle".into(),
            error: String::new(),
        });
        w.studio.keep_extract(d, keep);
        d.extract.take().map_or_else(String::new, |e| e.error)
    };
    assert_eq!(ask(&mut w, &mut d, grooves::Keep::Clipboard), "");
    assert_eq!(ask(&mut w, &mut d, grooves::Keep::Disk), "");
    // What is there is never replaced, and what is damaged is refused by its name.
    assert!(ask(&mut w, &mut d, grooves::Keep::Disk).contains("exists already"));
    let file = dir.path().join("Grooves/Shuffle.brogroove");
    let groove = w.studio.editing.groove.clone().unwrap();
    assert_eq!(grooves::read(&file)?, *groove);
    let root = dir.path().join("Grooves");
    let nested = root.join("Drums/Live/Shuffle.brogroove");
    let mut save = |name: &str| w.studio.keep_groove((*groove).clone(), Some(name));
    save("Drums/Live/Shuffle")?;
    assert_eq!(grooves::read(&nested)?, *groove);
    for invalid in [
        "Drums/Live/Shuffle",
        "/Bad",
        "../Bad",
        "Drums//Bad",
        "Drums/../Bad",
        "One/Two/Three/Four/Five/Six/Seven/Eight/Nine/Bad",
    ] {
        assert!(save(invalid).is_err());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path(), root.join("Link"))?;
        assert!(save("Link/Bad").is_err());
        assert!(!dir.path().join("Bad.brogroove").exists());
    }
    let ctx = egui::Context::default();
    let output = ctx.run(Default::default(), |ctx| {
        w.studio.offer_grooves(ctx);
        egui::CentralPanel::default().show(ctx, |ui| {
            assert_eq!(grooves::menu(ui, &mut None), None);
        });
    });
    for path in [&nested, &file] {
        let label = path.strip_prefix(&root)?.to_string_lossy();
        assert!(
            output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text()==label)),
            "{label}"
        );
    }
    assert_eq!(grooves::list(&root), [nested, file.clone()]);
    std::fs::write(&file, "{\"version\":1}")?;
    let told = grooves::read(&file).unwrap_err().to_string();
    assert_eq!(told, "the groove template “Shuffle”: it is damaged");
    assert_eq!(
        (groove.about(), groove.hits.len()),
        ("1 bar of 4/4".into(), 16)
    );
    for (line, offset) in [(3, 80), (7, -80), (13, 80)] {
        let own = groove.hits[line].offset;
        assert!((own - offset).abs() <= 8, "{own} beside {offset}");
    }

    // A note near the fourth 16th goes where the sound was, and as loud.
    let mut keys = brotools_engine::Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut sheet = midi::MidiTrack::empty(960, "Keys");
    let events = Arc::make_mut(&mut sheet.events);
    let end = events.pop().unwrap();
    for (tick, status, level) in [(730, 0x90, 20), (900, 0x80, 0)] {
        events.push(midi::Event {
            tick,
            status,
            meta: None,
            data: vec![60, level],
            was: None,
        });
    }
    events.push(midi::Event { tick: 3_840, ..end });
    keys.midi = Some(sheet);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    let mut next = doc(&mut w).clone();
    next.tracks.push(keys);
    w.studio.refresh(next, path, pool)?;
    let track = doc(&mut w).tracks.len() - 1;
    let before = doc(&mut w).clone();
    select(&mut w, 0..96_000, (track, track));
    let mut midi_only = Detective {
        midi: true,
        mode: Mode::Groove,
        ..all()
    };
    w.studio.analyze(&mut midi_only)?;
    wait(&w, &mut midi_only);
    let template = w.studio.groove_of(&midi_only, "MIDI")?;
    assert_eq!(template.hits[3].velocity, 20);
    assert_eq!(template.hits[3].offset, 10);
    assert_eq!(template.hits[3].duration, Some(170));
    assert_eq!(groove.hits[3].duration, None);
    let mut template: brotools_engine::Groove =
        serde_json::from_slice(&serde_json::to_vec(&template)?)?;
    assert_eq!(template.hits[3].duration, Some(170));
    template.hits[3].duration = Some(80);
    let mut copy = before.clone();
    let notes = copy.notes_in(&[track].into(), 0..96_000)?;
    copy.groove_notes(
        &notes,
        &template,
        &Feel {
            duration: Some(100),
            ..Default::default()
        },
    )?;
    let sheet = copy.tracks[track].midi.as_ref().unwrap();
    assert_eq!(
        sheet.events.iter().find(|e| e.status == 0x80).unwrap().tick,
        810
    );
    assert_eq!(*doc(&mut w), before);
    assert!(
        before
            .note_attacks(&[track].into(), &(0..18_250))?
            .is_empty()
    );
    let mut how = match midi_ops::Settings::only(true, false, brotools_engine::midi::Grid::Quarter)
    {
        midi_ops::Change::Quantize(how) => how,
        other => panic!("{other:?}"),
    };
    let feel = Feel {
        timing: Some(100),
        velocity: Some(100),
        ..Feel::default()
    };
    how.groove = Some((groove.clone(), feel));
    let steps = w.studio.history.done();
    let quantize = Command::Notes(midi_ops::Change::Quantize(how));
    w.studio.action(Action::Command(quantize));
    let events = &doc(&mut w).tracks[track].midi.as_ref().unwrap().events;
    let on = events.iter().find(|e| e.status == 0x90).unwrap();
    assert_eq!(
        on.tick as i32,
        720 + groove.hits[3].offset,
        "{}",
        w.studio.status
    );
    let on = events.iter().find(|e| e.status == 0x90).unwrap();
    assert_eq!(on.data[1], groove.hits[3].velocity);
    assert_eq!(w.studio.history.done(), steps + 1);
    w.studio.follow_beats(&mut midi_only);
    assert!(midi_only.found.is_none());
    w.studio.run(Action::Undo(false))?;
    assert_eq!(*doc(&mut w), before);

    // Clips that were cut at these beats lie as they do, in the tempo of the session.
    select(&mut w, 0..48_000, (0, 0));
    w.studio.follow_beats(&mut d);
    let cut = d.cuts(&w.studio).unwrap();
    w.studio.editing.detective = Some(d);
    w.studio.action(cut);
    let mut d = w.studio.editing.detective.take().unwrap();
    (d.mode, d.grooves) = (Mode::Conform, true);
    d.groove = Some(grooves::Chosen {
        name: grooves::CLIPBOARD.into(),
        path: None,
        groove: groove.clone(),
    });
    let moves = w.studio.conform(&d)?;
    w.studio.action(Action::Command(Command::Conform(moves)));
    let wanted = [3, 7, 13].map(|line: i32| {
        let tick = line * 240 + groove.hits[line as usize].offset;
        u64::try_from(tick).unwrap() * 25
    });
    for wanted in wanted {
        let all = starts(&w, 0);
        assert!(
            all.contains(&wanted),
            "{wanted} {all:?} {}",
            w.studio.status
        );
    }
    Ok(())
}
