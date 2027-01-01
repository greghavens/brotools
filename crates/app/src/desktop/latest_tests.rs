//! Edits at the latest time of a session, and sessions that are later already.
use super::tools::tests::Window;
use super::*;
use brotools_engine::LATEST;

const FAR: u64 = 1_000_000_000_000_000_000;
/// A window with a session whose first clip starts there, as it was saved once.
fn window(start: u64) -> Result<Window> {
    let mut w = Window::new()?;
    let mut doc = doc(&w).clone();
    doc.tracks[0].clips[0].start = start;
    let path = w.studio.path.with_file_name("Far.brotools");
    doc.save_new(&path)?;
    w.studio.run(Action::Open(path))?;
    draw(&mut w);
    Ok(w)
}
fn doc(w: &Window) -> &Session {
    w.studio.doc.as_ref().unwrap()
}
fn draw(w: &mut Window) {
    for view in [mix::View::Edit, mix::View::Mix, mix::View::Edit] {
        w.studio.view = view;
        w.frame(vec![]);
    }
}
fn start(w: &Window) -> u64 {
    doc(w).tracks[0].clips[0].start
}
#[track_caller]
fn refuses(w: &mut Window, action: Action) {
    let (before, steps) = (doc(w).clone(), w.studio.history.done());
    let told = w.studio.run(action).unwrap_err().to_string();
    assert!(told.contains("beyond the longest timeline"), "{told}");
    assert_eq!((doc(w), w.studio.history.done()), (&before, steps));
}

#[test]
fn no_edit_goes_beyond_the_latest_time() -> Result<()> {
    let mut w = Window::new()?;
    refuses(&mut w, Action::Move(0, 0, LATEST - 47_999));
    refuses(&mut w, Action::Move(0, 0, FAR));
    w.studio.run(Action::Move(0, 0, LATEST - 48_000))?;
    assert_eq!((start(&w), w.studio.end), (LATEST - 48_000, LATEST));
    draw(&mut w);
    // By the keys, and by a value.
    w.studio.selection = Some((0, 0));
    let command = Action::Command;
    refuses(&mut w, command(edits::Command::Shift(1)));
    let nudge = edits::Command::Nudge(nudge::Value::Samples(1), true);
    refuses(&mut w, command(nudge));
    refuses(&mut w, command(edits::Command::Repeat(1)));
    refuses(&mut w, Action::Duplicate);
    // At the end there is no room for more.
    w.studio.run(Action::Copy(false))?;
    w.studio.selection = None;
    (w.studio.cursor, w.studio.paste_target) = (LATEST, Some(0));
    refuses(&mut w, Action::Paste);
    // A selection, or a memory location.
    let all = tools::Span::over(0..=0, &(5..LATEST + 1));
    assert!(w.studio.mark(all).is_err());
    let mut place = brotools_engine::Location {
        number: 1,
        name: "One".into(),
        start: LATEST + 1,
        end: None,
        comments: String::new(),
        general: Default::default(),
    };
    assert!(w.studio.commit_locations(vec![place.clone()]).is_err());
    place.start = LATEST;
    w.studio.commit_locations(vec![place])?;
    draw(&mut w);
    Ok(())
}
#[test]
fn a_clip_that_is_later_already_stays_until_it_is_moved_back() -> Result<()> {
    for far in [FAR, LATEST + 1, u64::MAX - 48_000] {
        let mut w = window(far)?;
        assert_eq!((start(&w), w.studio.end), (far, far + 48_000));
        // It is saved as it is.
        let before = doc(&w).clone();
        w.studio.run(Action::Save(false))?;
        assert_eq!(Session::load(&w.studio.path)?, before);
        // Other edits go on, and it does not go further.
        w.studio.run(Action::Move(1, 0, 500))?;
        w.studio.selection = Some((0, 0));
        w.studio.run(Action::ToggleClipMute)?;
        if far + 48_000 < u64::MAX {
            refuses(&mut w, Action::Move(0, 0, far + 1));
        }
        refuses(&mut w, Action::Move(1, 0, LATEST));
        // A bit back, and all the way.
        w.studio.run(Action::Move(0, 0, far - 1))?;
        let mut steps = 2;
        if far > i64::MAX as u64 {
            // No single move goes that far.
            assert!(w.studio.run(Action::Move(0, 0, 1_000)).is_err());
            w.studio.run(Action::Move(0, 0, far / 2))?;
            steps += 1;
        }
        w.studio.run(Action::Move(0, 0, 1_000))?;
        assert_eq!((start(&w), w.studio.end), (1_000, 49_000));
        draw(&mut w);
        // Undo takes it back there, whatever that is.
        for _ in 0..steps {
            w.studio.run(Action::Undo(false))?;
        }
        assert_eq!(start(&w), far);
        draw(&mut w);
        for _ in 0..steps {
            w.studio.run(Action::Undo(true))?;
        }
        assert_eq!(start(&w), 1_000);
    }
    Ok(())
}
/// A recording is never thrown away for where it lies.
#[test]
fn a_take_is_kept_beyond_the_latest_time() -> Result<()> {
    let mut w = window(FAR)?;
    let mut next = doc(&w).clone();
    let mut clip = next.tracks[0].clips[0].clone();
    clip.start = FAR + 100_000;
    next.tracks[1].clips.push(clip);
    let edit = (next.clone(), w.studio.path.clone(), w.studio.pool.clone());
    assert!(w.studio.refresh(edit.0, edit.1, edit.2).is_err());
    w.studio.keep_take(next.clone())?;
    assert_eq!(doc(&w), &next);
    Ok(())
}
#[test]
fn the_outline_of_a_drag_never_leaves_the_timeline() -> Result<()> {
    let w = Window::new()?;
    let mut clip = doc(&w).tracks[0].clips[0].clone();
    let start = |clip: &_, by| shifted(clip, by).map(|c| c.start);
    let latest = i128::from(LATEST);
    assert_eq!(start(&clip, 500), Some(500));
    // As one of several, it would be ahead of the session.
    assert_eq!(start(&clip, -500), None);
    assert_eq!(start(&clip, latest - 48_000), Some(LATEST - 48_000));
    assert_eq!(start(&clip, latest - 47_999), None);
    assert_eq!(start(&clip, i128::from(u64::MAX)), None);
    // Across the middle of what fits into 64 bits, and at the very end.
    for far in [1 << 63, u64::MAX - 48_000] {
        clip.start = far;
        assert_eq!(start(&clip, 0), Some(far));
        assert_eq!(start(&clip, -5), Some(far - 5));
        assert_eq!(start(&clip, 5), None);
        // No single move goes that far, and the outline does not promise one.
        let least = i128::from(i64::MIN);
        assert_eq!(start(&clip, least), far.checked_sub(1 << 63));
        assert_eq!(start(&clip, least - 1), None);
    }
    // With the mouse, in a session that ends there.
    let mut w = window(u64::MAX - 48_000)?;
    let from = w.at(0.2, 0, 0.7);
    for to in [w.at(0.9, 0, 0.7), w.at(0., 0, 0.7)] {
        w.drag(from, to);
        let clip = &doc(&w).tracks[0].clips[0];
        assert!(clip.start.checked_add(clip.frames).is_some());
    }
    Ok(())
}
