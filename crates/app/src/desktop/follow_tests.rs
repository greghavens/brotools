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
fn spacing_clips_follows_the_automation_preference() -> Result<()> {
    for follow in [true, false] {
        let mut w = window(follow)?;
        select(&mut w, 12000..24000);
        w.studio.run(Action::ClearRange)?;
        select(&mut w, 0..48000);
        w.studio.command(Command::Space(1000))?;
        assert_eq!(heard(&w, &[14000]), [if follow { 25000 } else { 14000 }]);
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
/// The same with both tracks as the sides of one.
fn pair() -> Result<Window> {
    let mut w = window(true)?;
    let mut doc = w.studio.doc.clone().unwrap();
    for side in [1, 2] {
        let take = brotools_engine::Take {
            group: 1,
            lane: 0,
            side,
        };
        doc.tracks[usize::from(side) - 1].take = Some(take);
    }
    show(&mut w, doc)?;
    Ok(w)
}
fn show(w: &mut Window, doc: Session) -> Result<()> {
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)
}
fn doc(w: &Window) -> Session {
    w.studio.doc.clone().unwrap()
}
fn points(all: &[(u64, f32)]) -> std::sync::Arc<[GainPoint]> {
    let point = |&(frame, gain): &(u64, f32)| GainPoint {
        frame,
        gain,
        step: false,
    };
    all.iter().map(point).collect()
}
/// One clip as several short ones, each from its own place in the recording.
fn pieces(doc: &Session, track: usize, all: &[(u64, u64)]) -> Vec<brotools_engine::Clip> {
    let clip = &doc.tracks[track].clips[0];
    let piece = |&(start, frames): &(u64, u64)| brotools_engine::Clip {
        start,
        frames,
        offset: start,
        ..clip.clone()
    };
    all.iter().map(piece).collect()
}

#[test]
fn each_side_of_a_pair_keeps_its_own_automation() -> Result<()> {
    let mut w = pair()?;
    let was = doc(&w);
    assert!(was.tracks[1].gain_points.is_empty());
    select(&mut w, 2_000..4_000);
    w.studio.command(Command::Repeat(1))?;
    assert_eq!(heard(&w, &[4_100]), [2_100]);
    assert!(doc(&w).tracks[1].gain_points.is_empty());
    let mut other = was.clone();
    other.tracks[1].gain_points = points(&[(0, 1.), (100_000, 0.)]);
    show(&mut w, was)?;
    select(&mut w, 2_000..4_000);
    run(&mut w, Action::Copy(false));
    show(&mut w, other.clone())?;
    select(&mut w, 8_000..8_000);
    run(&mut w, Action::Paste);
    assert_eq!(heard(&w, &[8_100]), [2_100], "{}", w.studio.status);
    assert_eq!(doc(&w).tracks[1].gain_points, other.tracks[1].gain_points);
    Ok(())
}
#[test]
fn a_pair_closes_up_to_a_lock_on_either_side() -> Result<()> {
    let mut w = pair()?;
    let mut was = doc(&w);
    for t in 0..2 {
        was.tracks[t].clips = pieces(&was, t, &[(0, 100), (200, 100)]);
    }
    was.tracks[1].clips[1].props.lock.time = true;
    show(&mut w, was)?;
    w.studio.mode = tools::Mode::Shuffle;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    run(&mut w, Action::Delete);
    let now = doc(&w);
    let starts = |t: usize| {
        now.tracks[t]
            .clips
            .iter()
            .map(|c| c.start)
            .collect::<Vec<_>>()
    };
    assert_eq!(starts(0), [200], "{}", w.studio.status);
    assert_eq!(starts(1), [200]);
    assert_eq!(heard(&w, &[200, 5_000]), [200, 5_000]);
    Ok(())
}
#[test]
fn a_group_leaves_the_automation_of_a_clip_between_alone() -> Result<()> {
    let mut w = window(true)?;
    let mut was = doc(&w);
    was.tracks[0].clips = pieces(&was, 0, &[(0, 1_000), (2_000, 1_000)]);
    was.group_clips(&BTreeSet::from([0]), 0..3_000, None)?;
    let other = pieces(&was, 0, &[(1_200, 600)]);
    let other = other.into_iter().map(|mut c| {
        c.props = Default::default();
        c
    });
    was.tracks[0].clips.extend(other);
    show(&mut w, was)?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    w.studio.command(Command::Repeat(1))?;
    assert_eq!(
        heard(&w, &[3_100, 4_500, 5_100]),
        [100, 4_500, 2_100],
        "{}",
        w.studio.status
    );
    run(&mut w, Action::Undo(false));
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    run(&mut w, Action::Copy(true));
    assert_eq!(doc(&w).tracks[0].clips.len(), 1, "{}", w.studio.status);
    assert_eq!(heard(&w, &[1_300, 1_700]), [1_300, 1_700]);
    Ok(())
}
#[test]
fn a_new_start_in_the_clip_properties_moves_automation() -> Result<()> {
    for follow in [true, false] {
        let mut w = window(follow)?;
        w.studio.span = None;
        w.studio.selection = Some((0, 0));
        let mut clip = doc(&w).tracks[0].clips[0].clone();
        clip.start = 3_000;
        run(&mut w, Action::Edit(clip.clone()));
        assert_eq!(
            doc(&w).tracks[0].clips[0].start,
            3_000,
            "{}",
            w.studio.status
        );
        let new = if follow { 1_000 } else { 4_000 };
        assert_eq!(heard(&w, &[4_000]), [new]);
        // A trim of the start leaves it.
        let old = doc(&w).tracks[0].gain_points.clone();
        w.studio.span = None;
        w.studio.selection = Some((0, 0));
        (clip.start, clip.offset, clip.frames) = (3_500, 500, clip.frames - 500);
        run(&mut w, Action::Edit(clip));
        assert_eq!(
            doc(&w).tracks[0].clips[0].start,
            3_500,
            "{}",
            w.studio.status
        );
        assert_eq!(doc(&w).tracks[0].gain_points, old);
    }
    Ok(())
}
#[test]
fn a_paste_says_that_a_send_is_missing() -> Result<()> {
    let mut w = window(true)?;
    let mut was = doc(&w);
    was.tracks
        .push(brotools_engine::Track::auxiliary("Bus".into()));
    was.tracks[0].routing.sends = vec![brotools_engine::Send {
        bus: "Bus".into(),
        gain: 0.5,
        gain_points: points(&[(0, 0.), (10_000, 1.)]),
        ..Default::default()
    }];
    show(&mut w, was)?;
    for (track, short) in [(1, true), (0, false)] {
        select(&mut w, 2_000..4_000);
        run(&mut w, Action::Copy(false));
        w.studio.span = Some(tools::Span::new(track, 8_000));
        run(&mut w, Action::Paste);
        assert!(w.studio.status.starts_with("Pasted"), "{}", w.studio.status);
        let told = w.studio.status.ends_with("for sends missing here");
        assert_eq!(told, short);
    }
    Ok(())
}
#[test]
fn automation_of_notes_fits_the_tempo_where_it_goes() -> Result<()> {
    use brotools_engine::midi::{Event, MidiTrack};
    // 60 beats a minute, and 120 from the fourth beat on.
    let mut w = window(true)?;
    let mut was = doc(&w);
    let mut keys = brotools_engine::Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let event = |tick, status, data: &[u8]| Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
        was: None,
    };
    let events = vec![
        event(0, 0x90, &[60, 100]),
        event(480, 0x80, &[60, 0]),
        event(480, 0xff, &[]),
    ];
    keys.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: events.into(),
    });
    keys.gain_points = points(&[(0, 0.), (24_000, 0.5), (48_000, 1.)]);
    was.tracks.insert(0, keys);
    was.set_tempo(0, Some(1_000_000))?;
    was.set_tempo(4 * 480, Some(500_000))?;
    show(&mut w, was.clone())?;
    for musical in [0u64, 1] {
        show(&mut w, was.clone())?;
        select(&mut w, 0..48_000);
        if musical == 0 {
            run(&mut w, Action::Copy(false));
            select(&mut w, 192_000..192_000);
            run(&mut w, Action::Paste);
        } else {
            w.studio.command(Command::Repeat(5))?;
        }
        let status = &w.studio.status;
        // Copies four beats on and later last half as long.
        assert_eq!(heard(&w, &[192_000 + 6_000]), [25_000], "{status}");
        assert_eq!(heard(&w, &[192_000 + 18_000]), [75_000], "{status}");
    }
    Ok(())
}
/// The volume of the second track.
fn second(w: &Window, frame: u64) -> f32 {
    let doc = doc(w);
    let points = &doc.tracks[1].gain_points;
    let next = points.partition_point(|p| p.frame <= frame).max(1);
    let a = points[next - 1];
    let Some(b) = points.get(next).filter(|_| !a.step) else {
        return a.gain;
    };
    a.gain + (frame - a.frame) as f32 / (b.frame - a.frame) as f32 * (b.gain - a.gain)
}
#[test]
fn a_picked_repeat_leaves_the_rest_of_shorter_tracks_alone() -> Result<()> {
    for shuffle in [false, true] {
        let mut w = window(true)?;
        let mut was = doc(&w);
        was.tracks[0].clips = pieces(&was, 0, &[(0, 3_000)]);
        was.tracks[1].clips = pieces(&was, 1, &[(1_000, 1_000)]);
        was.tracks[1].gain_points = points(&[(0, 1.), (100_000, 0.)]);
        was.put_group(
            brotools_engine::Group::new(1, "a"),
            &BTreeSet::from([0, 1]),
            None,
            false,
        )?;
        show(&mut w, was)?;
        if shuffle {
            w.studio.mode = tools::Mode::Shuffle;
        }
        w.studio.span = None;
        w.studio.selection = Some((0, 0));
        assert_eq!(w.studio.area()?.clips.len(), 2);
        w.studio.command(Command::Repeat(1))?;
        assert_eq!(doc(&w).tracks[1].clips.len(), 2, "{}", w.studio.status);
        assert_eq!(heard(&w, &[3_100, 5_900]), [100, 2_900]);
        // The short clip takes its own along, and around it stays what was.
        let old = |frame: u64| 1. - frame as f32 / 100_000.;
        let near = |frame, from| (second(&w, frame) - old(from)).abs() < 1e-4;
        assert!(near(2_500, 2_500) && near(4_100, 1_100) && near(4_900, 1_900));
        if shuffle {
            // New time holds the value ahead of it.
            assert!(near(3_500, 2_999) && near(5_500, 2_999) && near(6_500, 3_500));
        } else {
            assert!(near(3_500, 3_500) && near(5_500, 5_500) && near(6_500, 6_500));
        }
    }
    Ok(())
}
#[test]
fn a_picked_repeat_counts_the_points_of_all_copies() -> Result<()> {
    let mut w = window(true)?;
    let mut was = doc(&w);
    let many = (0..1_100).map(|n| (n * 2, (n % 5) as f32 / 5.));
    was.tracks[0].clips = pieces(&was, 0, &[(0, 2_200)]);
    was.tracks[0].gain_points = points(&many.collect::<Vec<_>>());
    show(&mut w, was)?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    let before = doc(&w);
    assert!(w.studio.command(Command::Repeat(999)).is_err());
    assert!(doc(&w) == before);
    w.studio.command(Command::Repeat(100))?;
    assert_eq!(doc(&w).tracks[0].clips.len(), 101);
    Ok(())
}
#[test]
fn what_a_trim_cut_off_does_not_hold_a_clip_back() -> Result<()> {
    let mut w = window(true)?;
    let mut was = doc(&w);
    was.tracks[0].clips = pieces(&was, 0, &[(0, 1_000)]);
    show(&mut w, was)?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    let mut clip = doc(&w).tracks[0].clips[0].clone();
    (clip.start, clip.offset, clip.frames) = (100, 200, 800);
    run(&mut w, Action::Edit(clip));
    assert_eq!(doc(&w).tracks[0].clips[0].start, 100, "{}", w.studio.status);
    assert_eq!(heard(&w, &[100, 800, 2_000]), [200, 900, 2_000]);
    Ok(())
}
#[test]
fn too_many_pieces_are_refused_before_they_are_laid_out() -> Result<()> {
    let w = window(true)?;
    let mut was = doc(&w);
    was.tracks[0].clips = pieces(&was, 0, &[(0, 100)]);
    was.tracks[1].clips = vec![];
    let lone = was.tracks[1].clone();
    let one = was.tracks[0].clone();
    was.tracks = (0..2_000)
        .map(|n| brotools_engine::Track {
            name: format!("T{n}"),
            props: Default::default(),
            gain_points: if n == 0 {
                one.gain_points.clone()
            } else {
                lone.gain_points.clone()
            },
            ..one.clone()
        })
        .collect();
    let all = (0..was.tracks.len()).collect::<BTreeSet<_>>();
    let area = |doc: &Session| {
        clipboard::Audio::range(doc, &tools::Span::over(0..=1_999, &(0..100)), true)
    };
    let held = area(&was)?;
    assert!(held.fits(999).is_err());
    let targets = all.iter().copied().collect::<Vec<_>>();
    let before = was.clone();
    let start = std::time::Instant::now();
    assert!(held.lay(&mut was, &targets, 100, 999).is_err());
    assert!(start.elapsed().as_millis() < 500);
    assert!(was == before);
    // Tracks without any automation have nothing to lay.
    was.tracks[0].gain_points = Default::default();
    let missing = area(&was)?.lay(&mut was, &targets, 100, 999)?;
    assert_eq!(missing, Default::default());
    Ok(())
}
