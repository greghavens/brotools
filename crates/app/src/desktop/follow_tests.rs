//! Automation Follows Edit through the window.
use super::super::tools::tests::Window;
use super::*;
use brotools_engine::GainPoint;
use edits::Command;

/// Two audio tracks. The volume of the first rises by one in 100,000 frames.
fn window(follow: bool) -> Result<Window> {
    let mut w = Window::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    doc.tracks[0].gain_points = [point(0, 0.), point(100_000, 1.)].into();
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    w.studio.editing.apart = !follow;
    Ok(w)
}
/// Which frame of the first curve each of these frames has the value of.
fn heard(w: &Window, frames: &[u64]) -> Vec<u64> {
    let doc = w.studio.doc.as_ref().unwrap();
    let points = &doc.tracks[0].gain_points;
    let value = |frame: &u64| {
        let next = points.partition_point(|p| p.frame <= *frame).max(1);
        let a = points[next - 1];
        let Some(b) = points.get(next).filter(|_| !a.step) else {
            return a.gain;
        };
        let t = (*frame - a.frame) as f32 / (b.frame - a.frame) as f32;
        a.gain + t * (b.gain - a.gain)
    };
    let place = |f: &u64| (f64::from(value(f)) * 1_000.).round() as u64 * 100;
    frames.iter().map(place).collect()
}
fn select(w: &mut Window, range: Range<u64>) {
    let mut span = tools::Span::new(0, range.start);
    span.extend(0, range.end);
    w.studio.selection = None;
    w.studio.span = Some(span);
}
fn run(w: &mut Window, action: Action) {
    w.studio.action(action);
}

#[test]
fn cut_and_paste_take_automation_along_or_leave_it() -> Result<()> {
    for shuffle in [false, true] {
        let mut w = window(true)?;
        if shuffle {
            w.studio.mode = tools::Mode::Shuffle;
        }
        let was = w.studio.doc.clone().unwrap();
        select(&mut w, 2_000..4_000);
        run(&mut w, Action::Copy(true));
        let status = w.studio.status.clone();
        let after = if shuffle {
            [7_000, 10_000]
        } else {
            [5_000, 8_000]
        };
        assert_eq!(heard(&w, &[5_000, 8_000]), after, "{status}");
        select(&mut w, 8_000..8_000);
        run(&mut w, Action::Paste);
        assert_eq!(
            heard(&w, &[8_100, 9_900]),
            [2_100, 3_900],
            "{}",
            w.studio.status
        );
        let next = if shuffle { 10_100 } else { 10_500 };
        let old = if shuffle { 10_100 } else { 10_500 };
        assert_eq!(heard(&w, &[next]), [old]);
        run(&mut w, Action::Undo(false));
        run(&mut w, Action::Undo(false));
        assert!(w.studio.doc.as_ref() == Some(&was));

        let mut w = window(false)?;
        let points = was.tracks[0].gain_points.clone();
        select(&mut w, 2_000..4_000);
        run(&mut w, Action::Copy(true));
        select(&mut w, 8_000..8_000);
        run(&mut w, Action::Paste);
        assert_eq!(w.studio.doc.as_ref().unwrap().tracks[0].gain_points, points);
    }
    Ok(())
}
#[test]
fn moves_repeats_and_silence_take_automation_along() -> Result<()> {
    for follow in [true, false] {
        let pick = |on: [u64; 2], off: [u64; 2]| if follow { on } else { off };
        let mut w = window(follow)?;
        select(&mut w, 2_000..4_000);
        w.studio.command(Command::Shift(5_000))?;
        let places = [7_100, 8_900];
        assert_eq!(heard(&w, &places), pick([2_100, 3_900], places));

        let mut w = window(follow)?;
        select(&mut w, 2_000..4_000);
        w.studio.command(Command::Repeat(2))?;
        let places = [4_100, 6_100];
        assert_eq!(heard(&w, &places), pick([2_100, 2_100], places));

        let mut w = window(follow)?;
        w.studio.mode = tools::Mode::Shuffle;
        select(&mut w, 2_000..4_000);
        w.studio.command(Command::Silence)?;
        let places = [4_100, 6_100];
        assert_eq!(heard(&w, &places), pick([2_100, 4_100], places));
    }
    Ok(())
}
#[test]
fn whole_clips_move_and_go_with_their_automation() -> Result<()> {
    for follow in [true, false] {
        let mut w = window(follow)?;
        let clip = w.studio.doc.as_ref().unwrap().tracks[0].clips[0].clone();
        assert_eq!(clip.start, 0);
        w.studio.span = None;
        w.studio.selection = Some((0, 0));
        w.studio.command(Command::Shift(3_000))?;
        let new = if follow { 1_000 } else { 4_000 };
        assert_eq!(heard(&w, &[4_000]), [new]);
        w.studio.selection = Some((0, 0));
        run(&mut w, Action::Copy(true));
        w.studio.selection = None;
        w.studio.cursor = 0;
        w.studio.paste_target = Some(0);
        run(&mut w, Action::Paste);
        assert_eq!(heard(&w, &[1_000]), [1_000], "{}", w.studio.status);
    }
    Ok(())
}
#[test]
fn trimming_and_separating_leave_automation_alone() -> Result<()> {
    let mut w = window(true)?;
    let points = w.studio.doc.as_ref().unwrap().tracks[0].gain_points.clone();
    select(&mut w, 2_000..4_000);
    run(&mut w, Action::SeparateRange);
    w.studio.command(Command::Trim(edits::Cut::ToSelection))?;
    assert_eq!(w.studio.doc.as_ref().unwrap().tracks[0].gain_points, points);
    Ok(())
}
