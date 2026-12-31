//! Quantize, through the public session API.
use brotools_engine::{
    Clip, Clips, Lines, Quantize, Session, Shape, Track,
    midi::{Event, MidiTrack, Score},
};
use std::{collections::BTreeSet, sync::Arc};

fn event(tick: u64, status: u8, data: &[u8]) -> Event {
    Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    }
}
/// Clips on a track, and notes as start, stop and key with a pedal among them.
fn session(rate: u32, starts: &[u64], notes: &[(u64, u64, u8)]) -> Session {
    let mut audio = Track::auxiliary("Audio".into());
    audio.routing.auxiliary = false;
    let clip = |&start: &u64| Clip {
        muted: false,
        sha256: None,
        media: "a.wav".into(),
        right: None,
        start,
        offset: 0,
        frames: 1_000,
        gain: 1.,
        fades: None,
        props: Default::default(),
    };
    audio.clips = starts.iter().map(clip).collect();
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, "Keys");
    let events = Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    let mut all = vec![(1, event(77, 0xb0, &[64, 0]))];
    for &(start, stop, key) in notes {
        all.push((2, event(start, 0x90, &[key, 90])));
        all.push((0, event(stop, 0x80, &[key, 64])));
    }
    all.sort_by_key(|(rank, e)| (e.tick, *rank));
    end.tick = all.last().unwrap().1.tick;
    events.extend(all.into_iter().map(|a| a.1));
    events.push(end);
    keys.midi = Some(midi);
    Session {
        version: 1,
        sample_rate: rate,
        locations: vec![],
        minimum_frames: None,
        tracks: vec![audio, keys],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        song: None,
        split_stereo: false,
        bar_offset: 0,
    }
}
fn to(note: u8) -> Quantize {
    Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines: Lines {
            note,
            kind: Shape::Straight,
            tuplet: None,
            offset: 0,
            swing: 0,
        },
        include: None,
        exclude: None,
        strength: 100,
        random: 0,
    }
}
fn played(doc: &Session) -> Vec<(u64, u64, u8)> {
    let score = Score::compile(doc).unwrap();
    let events = &doc.tracks[1].midi.as_ref().unwrap().events;
    let all = score.notes[1].iter();
    all.map(|n| (events[n.on].tick, events[n.off.unwrap()].tick, n.key))
        .collect()
}
fn quantized(notes: &[(u64, u64, u8)], to: &Quantize) -> Vec<(u64, u64, u8)> {
    let mut doc = session(48_000, &[], notes);
    let all = doc.notes_in(&BTreeSet::from([1]), 0..u64::MAX).unwrap();
    let now = doc.quantize_notes(&all, to, 5).unwrap();
    assert_eq!(now.len(), all.len());
    // Everything else is where it was.
    let events = &doc.tracks[1].midi.as_ref().unwrap().events;
    assert!(events.contains(&event(77, 0xb0, &[64, 0])));
    played(&doc)
}
#[test]
fn starts_and_ends_move_as_chosen() {
    let notes = [(10, 100, 60), (250, 330, 62)];
    let mut to = to(8);
    assert_eq!(quantized(&notes, &to), [(0, 90, 60), (240, 320, 62)]);
    to.keep = false;
    assert_eq!(quantized(&notes, &to), [(0, 100, 60), (240, 330, 62)]);
    (to.starts, to.ends) = (false, true);
    assert_eq!(quantized(&[(10, 200, 60)], &to), [(10, 240, 60)]);
    to.keep = true;
    assert_eq!(quantized(&[(10, 200, 60)], &to), [(50, 240, 60)]);
    // Both ends on one line leave a note as long as the grid.
    to.starts = true;
    assert_eq!(quantized(&[(10, 100, 60)], &to), [(0, 240, 60)]);
    to.strength = 50;
    assert_eq!(quantized(&[(20, 220, 60)], &to), [(10, 230, 60)]);
}
#[test]
fn notes_of_one_key_keep_their_lengths_where_they_can() {
    // The first goes later and lasts into the second, which goes earlier.
    let close = [(100, 250, 60), (260, 500, 60), (130, 300, 64)];
    let now = [(120, 270, 60), (120, 290, 64), (240, 480, 60)];
    assert_eq!(quantized(&close, &to(16)), now);
    // On one tick, the shorter one ends first.
    let now = [(240, 245, 60), (240, 290, 60)];
    assert_eq!(quantized(&[(230, 235, 60), (250, 300, 60)], &to(8)), now);
    // The end of the second one would be taken for that of the first.
    let now = [(120, 243, 60), (240, 243, 60)];
    assert_eq!(quantized(&[(100, 230, 60), (235, 238, 60)], &to(16)), now);
}
#[test]
fn whatever_was_played_can_be_quantized() {
    let mut state = 7_u64;
    let mut roll = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695);
        (state >> 33) % n
    };
    for _ in 0..2_000 {
        let mut notes = vec![];
        for key in 60..63 {
            let mut at = 0;
            for _ in 0..8 {
                let start = at + roll(200);
                at = start + 1 + roll(300);
                notes.push((start, at, key));
            }
        }
        let mut to = to(1 << roll(7));
        (to.starts, to.ends) = [(true, false), (false, true), (true, true)][roll(3) as usize];
        to.keep = roll(2) == 0;
        (to.strength, to.random) = (roll(101) as u8, roll(101) as u8);
        to.lines.swing = roll(301) as u16;
        to.lines.offset = roll(2_000) as i64 - 1_000;
        let now = quantized(&notes, &to);
        assert_eq!(now.len(), notes.len());
        assert!(now.iter().all(|n| n.0 < n.1));
    }
}
#[test]
fn clips_reach_the_same_lines_at_every_rate() {
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        // At 120 BPM an eighth is a quarter of a second.
        let eighth = u64::from(rate) / 4;
        let mut doc = session(rate, &[eighth * 3 + 700, eighth * 7 - 900], &[]);
        let clips = Clips::from([(0, 0), (0, 1)]);
        doc.quantize_audio(&clips, &to(8), 1).unwrap();
        let starts = doc.tracks[0].clips.iter().map(|c| c.start);
        assert_eq!(starts.collect::<Vec<_>>(), [eighth * 3, eighth * 7]);
        // Again changes nothing, and chance stays within its share.
        let mut to = to(8);
        let same = doc.clone();
        doc.quantize_audio(&clips, &to, 2).unwrap();
        assert_eq!(doc, same);
        to.random = 50;
        for seed in 0..50 {
            let mut doc = same.clone();
            doc.quantize_audio(&clips, &to, seed).unwrap();
            let far = doc.tracks[0].clips[0].start.abs_diff(eighth * 3);
            assert!(far <= eighth / 4 + 1, "{far}");
        }
    }
}
#[test]
fn a_protected_end_stays_where_it_is() {
    let mut to = to(8);
    (to.ends, to.exclude) = (true, Some(10));
    // Twelve ticks around 240 are left alone, and the start would pass there.
    assert_eq!(quantized(&[(220, 230, 60)], &to), [(220, 230, 60)]);
    assert_eq!(quantized(&[(250, 260, 60)], &to), [(250, 260, 60)]);
    (to.exclude, to.include) = (None, Some(10));
    assert_eq!(quantized(&[(230, 250, 60)], &to), [(240, 480, 60)]);
    assert_eq!(
        quantized(&[(235, 238, 60), (300, 470, 60)], &to)[1],
        (300, 480, 60)
    );
    (to.include, to.ends, to.keep) = (None, false, false);
    assert_eq!(quantized(&[(200, 230, 60)], &to), [(200, 230, 60)]);
}
#[test]
fn a_protected_end_outlasts_what_moves_ahead_of_it() {
    // Only the start at 110 is far enough from the lines to move. There the
    // first end would be taken for its own.
    let mut to = to(8);
    (to.ends, to.exclude) = (true, Some(10));
    let notes = [(10, 230, 60), (110, 250, 60)];
    assert_eq!(quantized(&notes, &to), notes);
    // Another key is not in the way.
    let now = quantized(&[(10, 230, 60), (110, 250, 62)], &to);
    assert_eq!(now, [(0, 250, 62), (10, 230, 60)]);
    // The end of a note that is not selected holds as well.
    let notes = [(10, 500, 60), (310, 530, 60)];
    let mut doc = session(48_000, &[], &notes);
    let one = doc.notes_in(&BTreeSet::from([1]), 15_000..16_000).unwrap();
    assert_eq!(one.len(), 1);
    to.exclude = None;
    doc.quantize_notes(&one, &to, 1).unwrap();
    assert_eq!(played(&doc), notes);
}
#[test]
fn chance_does_not_turn_a_note_around() {
    let mut to = to(8);
    (to.ends, to.strength, to.random) = (true, 10, 100);
    for seed in 0..200 {
        let mut doc = session(48_000, &[], &[(119, 121, 60)]);
        let all = doc.notes_in(&BTreeSet::from([1]), 0..u64::MAX).unwrap();
        doc.quantize_notes(&all, &to, seed).unwrap();
        // Half a step each way at most.
        let (start, stop, _) = played(&doc)[0];
        assert!(start < stop && stop <= 133 + 120, "{seed}: {start} {stop}");
    }
}
fn moved(doc: &mut Session, to: &Quantize) -> u64 {
    doc.quantize_audio(&Clips::from([(0, 0)]), to, 1).unwrap();
    doc.tracks[0].clips[0].start
}
#[test]
fn audio_needs_no_notes_and_no_whole_ticks() {
    // Without any clock the grid is that of 120 BPM.
    for rate in [44_100, 48_000, 96_000, 192_000] {
        let eighth = u64::from(rate) / 4;
        for (at, line) in [
            (eighth / 2 - 1, 0),
            (eighth / 2 + 1, eighth),
            (eighth * 5 + 9, eighth * 5),
        ] {
            for midi in [true, false] {
                let mut doc = session(rate, &[at], &[]);
                if !midi {
                    doc.tracks.pop();
                }
                assert_eq!(moved(&mut doc, &to(8)), line, "{rate} {at}");
            }
        }
    }
    // Seven in the time of four sixteenths fall between the ticks.
    let mut to = to(16);
    to.lines.tuplet = Some((7, 4));
    let mut doc = session(48_000, &[10_000], &[]);
    assert_eq!(moved(&mut doc, &to), 10_286);
}
#[test]
fn the_grid_goes_on_ahead_of_the_first_bar() {
    let quarter = 24_000;
    for (at, line) in [
        (71_000, 72_000),
        (100, 0),
        (13_000, quarter),
        (95_999, 96_000),
    ] {
        let mut doc = session(48_000, &[at], &[]);
        doc.move_song_start(
            96_000,
            brotools_engine::Along::Bars { samples: false },
            None,
        )
        .unwrap();
        assert_eq!(moved(&mut doc, &to(4)), line);
    }
    let mut doc = session(48_000, &[60_000], &[]);
    doc.move_song_start(
        96_000,
        brotools_engine::Along::Bars { samples: false },
        None,
    )
    .unwrap();
    doc.set_sync_point(&BTreeSet::from([0]), 60_900).unwrap();
    assert_eq!(moved(&mut doc, &to(4)), 72_000 - 900);
}
#[test]
fn a_sync_point_goes_where_its_clip_has_room() {
    for (strength, start) in [(100, 24_000 - 900), (50, 11_600)] {
        let mut doc = session(48_000, &[100], &[]);
        doc.move_song_start(
            96_000,
            brotools_engine::Along::Bars { samples: false },
            None,
        )
        .unwrap();
        doc.set_sync_point(&BTreeSet::from([0]), 1_000).unwrap();
        let mut to = to(4);
        to.strength = strength;
        assert_eq!(moved(&mut doc, &to), start);
        // Chance leaves room as well.
        to.random = 100;
        for seed in 0..50 {
            let mut doc = doc.clone();
            doc.quantize_audio(&Clips::from([(0, 0)]), &to, seed)
                .unwrap();
        }
    }
}
#[test]
fn a_clip_just_outside_the_window_is_outside() {
    // The window of 97 percent ends at frame 10678.9999995.
    for (at, inside) in [(10_678, true), (10_679, false)] {
        for include in [true, false] {
            let mut doc = session(44_100, &[at], &[]);
            let midi = doc.tracks[1].midi.as_mut().unwrap();
            let tempo = Event {
                tick: 0,
                status: 0xff,
                meta: Some(0x51),
                data: 499_287_u32.to_be_bytes()[1..].to_vec(),
                was: None,
            };
            Arc::make_mut(&mut midi.events).insert(0, tempo);
            let mut to = to(4);
            (to.include, to.exclude) = match include {
                true => (Some(97), None),
                false => (None, Some(97)),
            };
            let stays = moved(&mut doc, &to) == at;
            assert_eq!(stays, inside != include, "{at} {include}");
        }
    }
}
#[test]
fn a_line_counts_where_it_rounds_to() {
    // A sixteenth takes 5512.5 frames, which come to 5513.
    for (ahead, line) in [(5_512, 5_513), (5_513, 5_513), (5_514, 11_025)] {
        let mut doc = session(44_100, &[100], &[]);
        doc.tracks[0].clips[0].frames = 6_000;
        doc.set_sync_point(&BTreeSet::from([0]), 100 + ahead)
            .unwrap();
        assert_eq!(moved(&mut doc, &to(16)), line - ahead);
    }
}

#[test]
fn a_note_cut_short_by_another_is_still_heard() {
    // So fast and fine that the line and both ends behind it are one frame.
    let short = (8_191, 8_192, 60);
    let long = (7_500, 8_100, 60);
    let mut doc = session(48_000, &[], &[long, short]);
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    midi.ppq = 32_760;
    let mut tempo = event(0, 0xff, &[1, 0x86, 0xa0]);
    tempo.meta = Some(0x51);
    Arc::make_mut(&mut midi.events).insert(0, tempo);
    let score = Score::compile(&doc).unwrap();
    let frame = |tick| score.frame_at_tick(tick).unwrap();
    assert_eq!(frame(8_190), frame(8_192));
    assert!(frame(8_190) < frame(8_790));
    // The short one stays. The long one would end with it on the line.
    let to = Quantize {
        exclude: Some(5),
        ..to(16)
    };
    let all = doc.notes_in(&BTreeSet::from([1]), 0..u64::MAX).unwrap();
    doc.quantize_notes(&all, &to, 1).unwrap();
    assert_eq!(played(&doc), [long, short]);
}
#[test]
fn a_note_that_the_pedal_holds_is_still_heard() {
    // Both ends are one frame, before and after.
    let tap = (5_001, 5_002, 60);
    // The pedal ends ahead of the line, on it, behind it, or never.
    let cases = [
        (Some(5_500), 5_001),
        (Some(8_192), 5_001),
        (Some(9_000), 8_191),
        (None, 8_191),
    ];
    for (up, want) in cases {
        let mut doc = session(48_000, &[], &[tap, (12_000, 13_000, 72)]);
        let midi = doc.tracks[1].midi.as_mut().unwrap();
        midi.ppq = 32_761;
        let events = Arc::make_mut(&mut midi.events);
        events.push(event(4_900, 0xb0, &[64, 127]));
        events.extend(up.map(|up| event(up, 0xb0, &[64, 0])));
        events.sort_by_key(|e| (e.tick, e.meta.is_some()));
        let sounds = |doc: &Session| {
            let score = Score::compile(doc).unwrap();
            score.notes[1].iter().all(|n| n.start < n.stop)
        };
        assert!(sounds(&doc));
        let all = doc.notes_in(&BTreeSet::from([1]), 0..3_700).unwrap();
        assert_eq!(all.len(), 1);
        doc.quantize_notes(&all, &to(16), 1).unwrap();
        assert_eq!(played(&doc)[0], (want, want + 1, 60), "{up:?}");
        assert!(sounds(&doc), "{up:?}");
    }
}
#[test]
fn a_start_does_not_go_where_its_own_end_is_heard() {
    // A line and the tick behind it are one frame.
    let mut doc = session(48_000, &[], &[(5_000, 8_192, 60)]);
    doc.tracks[1].midi.as_mut().unwrap().ppq = 32_761;
    let all = doc.notes_in(&BTreeSet::from([1]), 0..u64::MAX).unwrap();
    let to = Quantize {
        keep: false,
        ..to(16)
    };
    doc.quantize_notes(&all, &to, 1).unwrap();
    assert_eq!(played(&doc), [(5_000, 8_192, 60)]);
}
/// Notes of different velocities among pedals, so fine that several ticks are
/// one frame.
fn fine(notes: &[(u64, u64, u8)], pedal: &[(u64, u8)]) -> Session {
    let mut doc = session(48_000, &[], &[]);
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    midi.ppq = 32_760;
    let mut tempo = event(0, 0xff, &[1, 0x86, 0xa0]);
    tempo.meta = Some(0x51);
    let mut all = vec![(0, tempo)];
    all.extend(pedal.iter().map(|&(at, v)| (1, event(at, 0xb0, &[64, v]))));
    for (n, &(start, stop, key)) in notes.iter().enumerate() {
        all.push((3, event(start, 0x90, &[key, n as u8 + 1])));
        all.push((2, event(stop, 0x80, &[key, 0])));
    }
    all.sort_by_key(|(rank, e)| (e.tick, *rank));
    let events = Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    end.tick = 40_000;
    *events = all.into_iter().map(|a| a.1).chain([end]).collect();
    doc
}
/// The velocities of the notes that are heard.
fn sounding(doc: &Session) -> BTreeSet<u8> {
    let score = Score::compile(doc).unwrap();
    let all = score.notes[1].iter().filter(|n| n.start < n.stop);
    all.map(|n| n.velocity).collect()
}
#[test]
fn ends_that_meet_at_a_pedal_are_both_held() {
    // The second one is heard as its end comes behind the pedal.
    let notes = [(8_187, 8_189, 60), (8_189, 8_192, 60)];
    let mut doc = fine(&notes, &[(8_192, 127), (9_000, 0)]);
    assert_eq!(sounding(&doc), BTreeSet::from([2]));
    let all = doc.notes_in(&BTreeSet::from([1]), 0..u64::MAX).unwrap();
    let first = all.first().copied().into_iter().collect();
    doc.quantize_notes(&first, &to(16), 1).unwrap();
    // The moved end goes behind the pedal as well.
    assert_eq!(sounding(&doc), BTreeSet::from([1, 2]));
    assert_eq!(played(&doc), [(8_189, 8_192, 60), (8_190, 8_192, 60)]);
}
#[test]
fn whatever_was_heard_is_heard_after_it() {
    let seeds: u64 = std::env::var("QUANTIZE_SEEDS").map_or(3_000, |n| n.parse().unwrap());
    let (mut moved, mut short) = (0, 0);
    for seed in 0..seeds {
        let mut dice = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bd1;
        let mut roll = |n: u64| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            dice % n
        };
        // Close to two lines. The first end of a key is that of its first note.
        let mut near = || [8_190, 16_380][roll(2) as usize] - 12 + roll(24);
        let mut notes = Vec::new();
        for key in [60, 61] {
            let (mut on, mut off) = (vec![], vec![]);
            for _ in 0..4 {
                let start = near();
                on.push(start);
                off.push(start + 1 + near() % 9);
            }
            on.sort();
            off.sort();
            notes.extend(on.into_iter().zip(off).map(|(a, b)| (a, b, key)));
        }
        let mut pedal = (0..4).map(|n| (near(), 127 * (n % 2))).collect::<Vec<_>>();
        pedal.sort();
        let mut doc = fine(&notes, &pedal);
        let before = doc.clone();
        let all = doc.notes_in(&BTreeSet::from([1]), 0..u64::MAX).unwrap();
        let some = all
            .into_iter()
            .filter(|_| roll(3) > 0)
            .collect::<BTreeSet<_>>();
        if some.is_empty() {
            continue;
        }
        let mut to = to(16);
        (to.starts, to.keep) = (roll(4) > 0, roll(2) == 0);
        to.ends = !to.starts || roll(2) == 0;
        (to.strength, to.random) = (roll(101) as u8, roll(3) as u8);
        doc.quantize_notes(&some, &to, seed).unwrap();
        let (old, new) = (sounding(&before), sounding(&doc));
        assert!(old.is_subset(&new), "{seed}: {old:?} {new:?}");
        moved += u64::from(played(&doc) != played(&before));
        short += u64::from(old.len() < notes.len());
    }
    assert!(moved > seeds / 2 && short > seeds / 2, "{moved} {short}");
}
