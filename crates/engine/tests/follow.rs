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
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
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
        doc.repeat_automation(&all(), 200..300, 300..500, shuffle, None)?;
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
    assert!(!doc.repeat_automation(&all(), 200..300, 300..500, true, None)?);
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
#[test]
fn a_clip_over_a_locked_one_refuses_to_move_apart() -> Result<()> {
    let mut doc = session();
    doc.tracks[2].clips = vec![clip(0, 100), clip(400, 500), clip(500, 100)];
    doc.toggle_time_lock(&BTreeSet::from([(2, 2)]))?;
    let was = doc.clone();
    let own = BTreeSet::from([2]);
    assert!(doc.close_along(&own, 0..100).is_err());
    assert_eq!(doc, was);
    // One that begins in the cleared range leaves its end behind it.
    doc.tracks[2].clips[1] = clip(50, 850);
    assert!(doc.close_along(&own, 0..100).is_err());
    // Without automation there is nothing to tear apart.
    doc.tracks[2].gain_points = Default::default();
    doc.tracks[2].pan_points = Default::default();
    assert!(!doc.close_along(&own, 0..100)?);
    Ok(())
}
#[test]
fn automation_stays_with_a_clip_that_plays_below_the_moved_ones() {
    let mut doc = session();
    doc.tracks[2].clips = vec![clip(0, 300), clip(100, 40), clip(200, 40)];
    let both = [((2, 1), 5), ((2, 2), 5)].into();
    assert_eq!(doc.carried(&both)[&2], [(100..140, 5), (200..240, 5)]);
}
#[test]
fn the_clip_on_top_keeps_its_automation() -> Result<()> {
    let mut doc = session();
    doc.tracks.remove(0);
    doc.tracks.remove(0);
    let grid = brotools_engine::midi::Grid::Samples(100);
    let place = |doc: &Session, start| {
        let mut clips = doc.tracks[0].clips.iter();
        clips.position(|c| c.start == start).unwrap()
    };
    for (first, second) in [(60, 120), (60, 140), (70, 130), (80, 110)] {
        let mut doc = doc.clone();
        doc.tracks[0].clips = vec![clip(first, 50), clip(second, 50)];
        doc.tracks[0].clips[1].offset = 7;
        let was = doc.clone();
        let clips = BTreeSet::from([(0, place(&doc, first)), (0, place(&doc, second))]);
        let moved = doc.carried(&doc.grid_moves(&clips, grid)?);
        doc.carry_automation(&moved)?;
        doc.quantize_clips(&clips, grid)?;
        let top = &doc.tracks[0].clips[doc.top_clip(0, 125).unwrap()];
        let from = if top.offset == 7 { second } else { first };
        let points = |d: &Session, f| at(d, 0, f);
        for n in 1..49 {
            let gap = points(&doc, 100 + n) - points(&was, from + n);
            assert!(gap.abs() < 1e-4, "{first} {second} at {n}");
        }
    }
    Ok(())
}
#[test]
fn a_frozen_track_keeps_its_automation_in_place() -> Result<()> {
    let mut doc = session();
    doc.tracks[2].clips = vec![];
    doc.tracks[2].frozen = Some(Box::new(brotools_engine::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![clip(0, 1_000)],
    }));
    let was = doc.clone();
    assert!(
        doc.carry_automation(&[(2, vec![(100..200, 50)])].into())
            .is_err()
    );
    assert_eq!(doc, was);
    Ok(())
}
#[test]
fn repeats_leave_the_other_side_of_a_pair_alone() -> Result<()> {
    let mut doc = session();
    doc.tracks[1].gain_points = Default::default();
    doc.repeat_automation(&BTreeSet::from([0, 1]), 200..300, 300..500, false, None)?;
    assert!(doc.tracks[1].gain_points.is_empty());
    Ok(())
}
/// Notes on a track of their own, with a tempo for each of these ticks.
fn notes(tempos: &[(u64, u32)]) -> Result<Session> {
    use brotools_engine::midi::{Event, MidiTrack};
    let mut doc = session();
    let event = |tick, status, data: &[u8]| Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
        was: None,
    };
    let events = vec![
        event(0, 0x90, &[60, 100]),
        event(1, 0x80, &[60, 0]),
        event(9_600, 0xff, &[]),
    ];
    doc.tracks[0].take = None;
    doc.tracks[0].clips = vec![];
    doc.tracks[0].midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: std::sync::Arc::new(events),
    });
    doc.tracks.truncate(1);
    for &(tick, micros) in tempos {
        doc.set_tempo(tick, Some(micros))?;
    }
    Ok(doc)
}
#[test]
fn ramps_bend_where_the_tempo_changes() -> Result<()> {
    // Two beats of a second, then a beat of a second and faster ones.
    let mut doc = notes(&[(0, 1_000_000), (5 * 480, 500_000)])?;
    doc.tracks[0].gain_points = gains(&[(0, 0.), (96_000, 1.)]);
    let own = BTreeSet::from([0]);
    let beats = doc.beats_of(&(0..96_000))?;
    let held = doc.copy_automation(0, 0..96_000, Moves::All)?;
    let to = 4 * 48_000..4 * 48_000 + 72_000;
    let new = held.fitted(&doc, &beats, to.clone())?;
    let mut pasted = doc.clone();
    pasted.paste_automation(&[(0, &new)], to.clone())?;
    assert!((at(&pasted, 0, to.start + 48_000) - 0.5).abs() < 1e-3);
    assert!((at(&pasted, 0, to.start + 24_000) - 0.25).abs() < 1e-3);
    assert!((at(&pasted, 0, to.start + 60_000) - 0.75).abs() < 1e-3);
    // The second copy is the same place in the song.
    let after = 96_000..4 * 48_000 + 72_000;
    doc.repeat_automation(&own, 0..96_000, after, false, Some(2))?;
    assert!((at(&doc, 0, to.start + 48_000) - 0.5).abs() < 1e-3);
    assert!((at(&doc, 0, to.start + 60_000) - 0.75).abs() < 1e-3);
    Ok(())
}
#[test]
fn copies_of_notes_and_automation_begin_together() -> Result<()> {
    // A tick lasts 100 frames.
    let doc = notes(&[(0, 1_000_000)])?;
    let own = BTreeSet::from([0]);
    for (end, times) in [(150, 1), (150, 7), (100, 3), (250, 5), (199, 40)] {
        let mut doc = doc.clone();
        doc.tracks[0].gain_points = gains(&[(0, 0.), (end - 1, 1.)]);
        let after = doc.repeat_notes(&own, 0..end, times, false, false)?;
        doc.repeat_automation(&own, 0..end, after.clone(), false, Some(times))?;
        let score = brotools_engine::midi::Score::compile(&doc)?;
        let starts = score.notes[0].iter().map(|n| n.start).collect::<Vec<_>>();
        assert_eq!(starts.len() as u32, times + 1);
        for start in &starts[1..] {
            // The ramp falls back to its start with each note.
            assert!(at(&doc, 0, start + 1) < 0.1, "{end} {times} at {start}");
        }
        let points = &doc.tracks[0].gain_points;
        let falls = points.windows(2).filter(|p| p[1].gain < p[0].gain - 0.2);
        let inside = falls.filter(|p| p[1].frame < after.end).count();
        assert_eq!(inside as u32, times, "{end} {times}");
    }
    Ok(())
}
#[test]
fn too_many_copies_are_refused_as_a_whole() -> Result<()> {
    let mut doc = notes(&[(0, 1_000_000)])?;
    let many = (0..1_100).map(|n| (n * 40, (n % 5) as f32 / 5.));
    doc.tracks[0].gain_points = gains(&many.collect::<Vec<_>>());
    let was = doc.clone();
    let own = BTreeSet::from([0]);
    let all = 48_000..48_000 * 1_000;
    assert!(
        doc.repeat_automation(&own, 0..48_000, all, false, Some(999))
            .is_err()
    );
    assert_eq!(doc, was);
    assert!(doc.repeat_automation(&own, 0..48_000, 48_000..48_000 * 101, false, Some(100))?);
    Ok(())
}
#[test]
fn silence_ahead_of_a_group_does_not_change_who_is_on_top() -> Result<()> {
    let mut doc = session();
    doc.tracks = vec![doc.tracks.remove(2)];
    doc.tracks[0].clips = vec![clip(180, 40)];
    doc.group_clips(&BTreeSet::from([0]), 60..220, None)?;
    doc.tracks[0].clips.push(clip(225, 115));
    let was = doc.clone();
    let clips = BTreeSet::from([(0, 0), (0, 1)]);
    let grid = brotools_engine::midi::Grid::Samples(100);
    let moved = doc.carried(&doc.grid_moves(&clips, grid)?);
    doc.carry_automation(&moved)?;
    doc.quantize_clips(&clips, grid)?;
    let starts = doc.tracks[0].clips.iter().map(|c| c.start);
    assert_eq!(starts.collect::<Vec<_>>(), [220, 200]);
    assert_eq!(doc.top_clip(0, 240), Some(0));
    for n in 1..39 {
        assert!((at(&doc, 0, 220 + n) - at(&was, 0, 180 + n)).abs() < 1e-4);
    }
    Ok(())
}
#[test]
fn a_step_stays_with_the_first_note_of_every_copy() -> Result<()> {
    // A tick lasts 100 frames.
    let mut doc = notes(&[(0, 1_000_000)])?;
    doc.tracks[0].gain_points = [(0, 0., true), (100, 1., true)]
        .map(|(frame, gain, step)| GainPoint { frame, gain, step })
        .into();
    let own = BTreeSet::from([0]);
    let after = doc.repeat_notes(&own, 50..250, 2, false, false)?;
    assert_eq!(after, 250..700);
    doc.repeat_automation(&own, 50..250, after, false, Some(2))?;
    for frame in [300, 301, 499, 500, 501, 699] {
        assert_eq!(at(&doc, 0, frame), 1., "{frame}");
    }
    assert_eq!(at(&doc, 0, 299), 0.);
    // Its first tick lies one frame in.
    let mut doc = notes(&[(0, 1_000_000)])?;
    doc.tracks[0].gain_points = [(0, 0., true), (100, 1., true)]
        .map(|(frame, gain, step)| GainPoint { frame, gain, step })
        .into();
    let after = doc.repeat_notes(&own, 99..299, 2, false, false)?;
    assert_eq!(after, 299..700);
    doc.repeat_automation(&own, 99..299, after, false, Some(2))?;
    for frame in [300, 499, 500, 501, 699] {
        assert_eq!(at(&doc, 0, frame), 1., "{frame}");
    }
    Ok(())
}
#[test]
fn equal_lengths_can_still_differ_inside() -> Result<()> {
    // Ticks of 100 frames, then of 75 from frame 500 on.
    let mut doc = notes(&[(0, 1_000_000), (5, 750_000)])?;
    doc.tracks[0].gain_points = gains(&[(0, 0.), (200, 1.)]);
    let beats = doc.beats_of(&(0..200))?;
    let held = doc.copy_automation(0, 0..200, Moves::All)?;
    let new = held.fitted(&doc, &beats, 450..650)?;
    doc.paste_automation(&[(0, &new)], 450..650)?;
    assert!(at(&doc, 0, 500) < 0.01);
    assert!((at(&doc, 0, 575) - 0.5).abs() < 0.01);
    Ok(())
}
#[test]
fn points_added_at_tempo_changes_count_too() -> Result<()> {
    use brotools_engine::midi::Event;
    let mut doc = notes(&[])?;
    let mut events = doc.tracks[0].midi.as_ref().unwrap().events.to_vec();
    // The tempo changes with every tick, up to the 1200th.
    let tempo = |tick: u64| Event {
        tick,
        status: 0xff,
        meta: Some(0x51),
        data: (900_000 + (tick as u32 % 2) * 100_000).to_be_bytes()[1..].to_vec(),
        was: None,
    };
    events.extend((0..1_200).map(tempo));
    events.sort_by_key(|e| (e.tick, e.meta == Some(0x2f)));
    doc.tracks[0].midi.as_mut().unwrap().events = std::sync::Arc::new(events);
    let score = brotools_engine::midi::Score::compile(&doc)?;
    let end = score.frame_at_tick(1_200)?;
    doc.tracks[0].gain_points = gains(&[(0, 0.), (end, 1.)]);
    let was = doc.clone();
    let after = |times: u64| {
        Ok::<_, Box<dyn std::error::Error>>(end..score.frame_at_tick(1_200 * (times + 1))?)
    };
    let own = BTreeSet::from([0]);
    assert!(doc.repeat_automation(&own, 0..end, after(3)?, false, Some(3))?);
    let mut doc = was.clone();
    let refused = doc.repeat_automation(&own, 0..end, after(999)?, false, Some(999));
    assert!(refused.is_err());
    assert_eq!(doc, was);
    Ok(())
}
#[test]
fn pieces_go_in_as_they_would_one_by_one() -> Result<()> {
    let mut seed = 7u64;
    let mut roll = |most: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % most
    };
    for _ in 0..500 {
        let mut doc = session();
        let mut frame = 0;
        let points = (0..12).map(|_| {
            frame += 1 + roll(120);
            GainPoint {
                frame,
                gain: roll(5) as f32 / 4.,
                step: roll(3) == 0,
            }
        });
        doc.tracks[2].gain_points = points.collect();
        let start = roll(900);
        let held = doc.copy_automation(2, start..start + 1 + roll(90), Moves::All)?;
        let mut from = roll(3);
        let mut ranges = vec![];
        for _ in 0..1 + roll(6) {
            let end = from + 1 + roll(150);
            ranges.push(from..end);
            from = end + roll(3) * roll(80);
        }
        let mut one = doc.clone();
        for range in &ranges {
            one.paste_automation(&[(2, &held)], range.clone())?;
        }
        let rows = ranges
            .iter()
            .map(|r| (2, r.clone(), &held))
            .collect::<Vec<_>>();
        doc.paste_pieces(&rows)?;
        for frame in 0..1_500 {
            let (a, b) = (at(&doc, 2, frame), at(&one, 2, frame));
            assert!((a - b).abs() < 1e-4, "{ranges:?} at {frame}: {a}, not {b}");
        }
        let lap = [(2, 10..20, &held), (2, 19..30, &held)];
        assert!(doc.paste_pieces(&lap).is_err());
    }
    Ok(())
}
