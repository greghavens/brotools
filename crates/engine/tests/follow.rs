//! Automation that goes along with edits, through the public session API.
use brotools_engine::{
    Clip, GainPoint, History, Moved, Moves, Pan, PanPoint, Result, Session, Take, Track,
};
use std::{collections::BTreeSet, ops::Range};

fn clip(start: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: "a.wav".into(),
        right: None,
        start,
        offset: 0,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
fn gains(points: &[(u64, f32)]) -> std::sync::Arc<[GainPoint]> {
    let point = |&(frame, gain): &(u64, f32)| GainPoint {
        frame,
        gain,
        step: false,
    };
    points.iter().map(point).collect()
}
/// A linked pair whose sides differ, and a track of its own.
fn session() -> Session {
    let mut left = Track::auxiliary("L".into());
    left.routing.auxiliary = false;
    left.take = Some(Take {
        group: 1,
        lane: 0,
        side: 1,
    });
    left.clips = vec![clip(0, 100), clip(200, 100), clip(500, 100)];
    left.gain_points = gains(&[(0, 0.), (1_000, 1.)]);
    let mut right = left.clone();
    right.name = "R".into();
    right.take.as_mut().unwrap().side = 2;
    right.gain_points = gains(&[(0, 1.), (1_000, 0.)]);
    let mut lone = left.clone();
    lone.name = "Lone".into();
    lone.take = None;
    lone.pan = Some(Pan {
        left: 0.,
        right: None,
        center: 0.,
    });
    lone.pan_points = [(0, -1.), (1_000, 1.)]
        .map(|(frame, left)| PanPoint {
            frame,
            left,
            right: None,
            step: false,
        })
        .into();
    Session {
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        version: 1,
        locations: vec![],
        minimum_frames: None,
        sample_rate: 48_000,
        tracks: vec![left, right, lone],
    }
}
/// The volume of a track at a frame.
fn at(doc: &Session, i: usize, frame: u64) -> f32 {
    let points = &doc.tracks[i].gain_points;
    let next = points.partition_point(|p| p.frame <= frame);
    if next == 0 {
        return points[0].gain;
    }
    let a = points[next - 1];
    let Some(b) = points.get(next).filter(|_| !a.step) else {
        return a.gain;
    };
    let t = (frame - a.frame) as f32 / (b.frame - a.frame) as f32;
    a.gain + t * (b.gain - a.gain)
}
/// Each frame of `now` has the value that `was` has at its counterpart.
#[track_caller]
fn same(was: &Session, now: &Session, range: Range<u64>, by: i64) {
    for i in 0..3 {
        for frame in range.clone() {
            let old = at(was, i, frame.checked_add_signed(by).unwrap());
            let new = at(now, i, frame);
            assert!((old - new).abs() < 1e-4, "{i} at {frame}: {new}, not {old}");
        }
    }
}
fn all() -> BTreeSet<usize> {
    BTreeSet::from([0, 1, 2])
}

#[test]
fn closing_and_opening_time_moves_what_follows() -> Result<()> {
    let was = session();
    let mut doc = was.clone();
    assert!(doc.close_along(&all(), 100..200)?);
    same(&was, &doc, 0..100, 0);
    same(&was, &doc, 100..800, 100);
    let mut doc = was.clone();
    assert!(doc.open_along(&all(), 100, 50)?);
    same(&was, &doc, 0..100, 0);
    same(&was, &doc, 150..900, -50);
    assert!(!doc.open_along(&all(), 100, 0)?);
    Ok(())
}
#[test]
fn a_locked_clip_holds_the_automation_from_it_on() -> Result<()> {
    let mut was = session();
    was.toggle_time_lock(&BTreeSet::from([(0, 2), (2, 2)]))?;
    let mut doc = was.clone();
    doc.close_along(&all(), 100..200)?;
    same(&was, &doc, 0..100, 0);
    same(&was, &doc, 100..400, 100);
    same(&was, &doc, 500..1_000, 0);
    let mut doc = was.clone();
    doc.open_along(&all(), 100, 50)?;
    same(&was, &doc, 0..100, 0);
    same(&was, &doc, 150..500, -50);
    same(&was, &doc, 500..1_000, 0);
    // The clips of the same edit stay with it.
    doc.insert_silence(&all(), 100..150, true)?;
    assert_eq!(doc.tracks[0].clips[1].start, 250);
    assert_eq!(doc.tracks[0].clips[2].start, 500);
    Ok(())
}
#[test]
fn moved_stretches_keep_the_values_of_each_side() -> Result<()> {
    let was = session();
    for by in [-150, -30, 30, 150] {
        let moved = |i| (i, vec![(200..300, by)]);
        let moved = (0..3).map(moved).collect::<Moved>();
        let mut doc = was.clone();
        assert!(doc.carry_automation(&moved)?);
        let to = 200u64.checked_add_signed(by).unwrap();
        same(&was, &doc, to..to + 100, -by);
        same(&was, &doc, 0..to.min(200), 0);
        same(&was, &doc, (to + 100).max(301)..1_000, 0);
        assert!(doc.tracks[2].pan_points.len() > 2);
        // Undo gives back exactly what was there.
        let mut history = History::default();
        history.record(was.clone());
        assert!(history.undo(&mut doc) && doc == was);
    }
    let mut doc = was.clone();
    let moved = Moved::from([(0, vec![(200..300, -201)])]);
    assert!(doc.carry_automation(&moved).is_err());
    assert_eq!(doc, was);
    Ok(())
}
#[test]
fn repeats_copy_the_automation_and_shuffle_moves_the_rest() -> Result<()> {
    let was = session();
    for shuffle in [false, true] {
        let mut doc = was.clone();
        doc.repeat_automation(&all(), 200..300, 300..500, shuffle)?;
        same(&was, &doc, 0..300, 0);
        same(&was, &doc, 300..400, -100);
        same(&was, &doc, 400..500, -200);
        let by = if shuffle { -200 } else { 0 };
        same(&was, &doc, 501..1_000, by);
    }
    Ok(())
}
#[test]
fn a_track_without_automation_gets_none() -> Result<()> {
    let mut doc = session();
    for t in &mut doc.tracks {
        t.gain_points = Default::default();
        t.pan_points = Default::default();
    }
    let was = doc.clone();
    assert!(!doc.close_along(&all(), 100..200)?);
    assert!(!doc.open_along(&all(), 100, 50)?);
    assert!(!doc.carry_automation(&Moved::from([(0, vec![(0..100, 50)])]))?);
    assert!(!doc.repeat_automation(&all(), 200..300, 300..500, true)?);
    assert!(doc.copy_automation(0, 0..100, Moves::All)?.is_empty());
    assert_eq!(doc, was);
    Ok(())
}
#[test]
fn many_clips_move_at_once() -> Result<()> {
    let mut doc = session();
    for t in &mut doc.tracks {
        t.clips = (0..1_000).map(|n| clip(n * 100, 90)).collect();
        let points = (0..1_000).map(|n| (n * 100, (n % 7) as f32 / 7.));
        t.gain_points = gains(&points.collect::<Vec<_>>());
    }
    let was = doc.clone();
    // Every second clip goes its own way.
    let moves = (0..3).flat_map(|t| (1..1_000).map(move |c| ((t, c), 3 + (c % 2) as i64)));
    let moved = doc.carried(&moves.collect());
    assert_eq!(moved[&0].len(), 999);
    assert!(doc.carry_automation(&moved)?);
    same(&was, &doc, 104..190, -4);
    same(&was, &doc, 203..290, -3);
    Ok(())
}
#[test]
fn time_between_clips_goes_along_unless_something_plays_there() {
    let doc = session();
    let both = [((0, 0), 5), ((0, 1), 5)].into();
    assert_eq!(doc.carried(&both)[&0], [(0..300, 5)]);
    let around = [((0, 0), 5), ((0, 2), 5)].into();
    assert_eq!(doc.carried(&around)[&0], [(0..100, 5), (500..600, 5)]);
    let apart = [((0, 0), 5), ((0, 1), 6)].into();
    assert_eq!(doc.carried(&apart)[&0], [(0..100, 5), (200..300, 6)]);
}
