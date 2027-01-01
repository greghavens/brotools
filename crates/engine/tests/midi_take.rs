//! What a keyboard played, written into tracks through the public API.
use brotools_engine::{
    Lines, Performed, Quantize, Session, Shape, Song, Track,
    midi::{Event, MidiTrack, Score},
    midi_take::{Merge, Overdub, Round, Struck, Written},
};
use std::{collections::BTreeMap, sync::Arc};

const LATCH: Overdub = Overdub::Merge(Merge::Latch);
const NEXT: Overdub = Overdub::Merge(Merge::UntilNext);
/// Frames of a tick at 120 BPM, 480 ticks and 48 kHz.
const T: i64 = 50;

fn event(tick: u64, bytes: &[u8]) -> Event {
    Event {
        tick,
        status: bytes[0],
        meta: None,
        data: bytes[1..].to_vec(),
        was: None,
    }
}
fn session(rate: u32, ppq: u16, events: &[(u64, &[u8])]) -> Session {
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(ppq, "Keys");
    let all = Arc::make_mut(&mut midi.events);
    let mut end = all.pop().unwrap();
    all.extend(events.iter().map(|(t, b)| event(*t, b)));
    end.tick = events.last().map_or(0, |e| e.0);
    all.push(end);
    keys.midi = Some(midi);
    Session {
        version: 1,
        sample_rate: rate,
        locations: vec![],
        minimum_frames: None,
        tracks: vec![keys],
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
fn round(from: i64, to: i64, played: &[(i64, [u8; 3])]) -> Round {
    let played = played.iter().map(|&(tick, bytes)| Struck {
        frame: tick * T,
        bytes,
    });
    Round {
        range: (from * T) as u64..(to * T) as u64,
        played: played.collect(),
        left_out: 0,
        gone: vec![],
    }
}
/// Whether this takes less than five seconds, at best of three times. A busy
/// computer can hold up one of them. This finds what is slow in every one, and not
/// what is slow only the first time.
#[track_caller]
fn in_time(doc: &Session, work: impl Fn(&mut Session)) {
    let mut took = vec![];
    while took.len() < 3 {
        let mut doc = doc.clone();
        let start = std::time::Instant::now();
        work(&mut doc);
        took.push(start.elapsed());
        if took.last().unwrap().as_secs() < 5 {
            return;
        }
    }
    panic!("{took:?}");
}
/// Start, stop, key and velocity in ticks.
fn notes(doc: &Session) -> Vec<(u64, u64, u8, u8)> {
    let score = Score::compile(doc).unwrap();
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    let all = score.notes[0].iter();
    let all = all.filter_map(|n| Some((events[n.on].tick, events[n.off?].tick, n.key, n.velocity)));
    let mut all = all.collect::<Vec<_>>();
    all.sort();
    all
}
/// Tick and bytes of what is no note.
fn rest(doc: &Session) -> Vec<(u64, Vec<u8>)> {
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    let all = events.iter().filter(|e| e.meta.is_none());
    let all = all.filter(|e| !matches!(e.status >> 4, 8 | 9));
    all.map(|e| (e.tick, [&[e.status], &e.data[..]].concat()))
        .collect()
}
fn plain(events: &[(u64, &[u8])]) -> Session {
    session(48_000, 480, events)
}

#[test]
fn a_take_lands_on_the_closest_ticks() {
    let mut doc = plain(&[]);
    let mut take = round(0, 2000, &[(100, [0x90, 60, 90]), (340, [0x80, 60, 30])]);
    // Closer to the next tick, and to the last one.
    take.played[0].frame += 26;
    take.played[1].frame += 24;
    let done = doc.record_midi(0, &[take], LATCH).unwrap();
    assert_eq!((done.notes, done.left_out), (1, 0));
    assert_eq!(notes(&doc), [(101, 340, 60, 90)]);
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    assert!(
        events
            .iter()
            .any(|e| e.status == 0x80 && e.data == [60, 30])
    );
}
#[test]
fn keys_that_are_down_begin_and_end_with_the_range() {
    let mut doc = plain(&[]);
    let played = [
        (400, [0x90, 40, 70]),
        (450, [0x80, 40, 0]),
        (900, [0x90, 60, 90]),
        (1100, [0x80, 60, 0]),
        (1900, [0x90, 64, 80]),
        (2300, [0x80, 64, 0]),
        (2100, [0x90, 67, 80]),
    ];
    let done = doc.record_midi(0, &[round(1000, 2000, &played)], LATCH);
    assert_eq!(done.unwrap().notes, 2);
    assert_eq!(notes(&doc), [(1000, 1100, 60, 90), (1900, 2000, 64, 80)]);
}
#[test]
fn replace_clears_the_range_and_merge_does_not() {
    let old: &[(u64, &[u8])] = &[
        (100, &[0x90, 50, 1]),
        (1500, &[0x80, 50, 0]),
        (1200, &[0x90, 52, 2]),
        (1300, &[0x80, 52, 0]),
        (2000, &[0x90, 53, 3]),
        (2100, &[0x80, 53, 0]),
    ];
    let mut old = old.to_vec();
    old.sort_by_key(|e| e.0);
    let take = [round(
        1000,
        2000,
        &[(1400, [0x90, 70, 9]), (1450, [0x80, 70, 0])],
    )];
    let around = [(100, 1500, 50, 1), (2000, 2100, 53, 3)];
    for (how, inside) in [(Overdub::Replace, false), (LATCH, true), (NEXT, true)] {
        let mut doc = plain(&old);
        doc.record_midi(0, &take, how).unwrap();
        let mut want = around.to_vec();
        want.push((1400, 1450, 70, 9));
        want.extend(inside.then_some((1200, 1300, 52, 2)));
        want.sort();
        assert_eq!(notes(&doc), want, "{how:?}");
    }
}
#[test]
fn passes_of_a_loop_add_up_or_replace_each_other() {
    let take = [
        round(
            480,
            960,
            &[
                (500, [0x90, 60, 90]),
                (550, [0x80, 60, 0]),
                (900, [0x90, 62, 90]),
            ],
        ),
        // The key is let go in the second pass, which has a note of its own.
        round(
            480,
            960,
            &[
                (490, [0x80, 62, 0]),
                (700, [0x90, 64, 90]),
                (720, [0x80, 64, 0]),
            ],
        ),
        // Recording ended early in the third one.
        round(480, 600, &[]),
    ];
    let mut doc = plain(&[]);
    let done = doc.record_midi(0, &take, LATCH).unwrap();
    assert_eq!(
        done,
        Written {
            any: true,
            notes: 3,
            left_out: 0
        }
    );
    let all = [(500, 550, 60, 90), (700, 720, 64, 90), (900, 960, 62, 90)];
    assert_eq!(notes(&doc), all);
    let mut doc = plain(&[]);
    doc.record_midi(0, &take, Overdub::Replace).unwrap();
    assert_eq!(notes(&doc), all[1..2]);
}
#[test]
fn a_pedal_that_is_down_sounds_from_the_start_and_is_let_go_at_the_end() {
    let mut doc = plain(&[]);
    let played = [
        (100, [0xb0, 64, 127]),
        (600, [0x90, 60, 90]),
        (650, [0x80, 60, 0]),
    ];
    doc.record_midi(0, &[round(480, 960, &played)], LATCH)
        .unwrap();
    assert_eq!(
        rest(&doc),
        [(480, vec![0xb0, 64, 127]), (960, vec![0xb0, 64, 0])]
    );
    let score = Score::compile(&doc).unwrap();
    assert_eq!(score.notes[0][0].stop, (960 * T) as u64);
}
#[test]
fn what_follows_a_take_sounds_as_before() {
    let old: &[(u64, &[u8])] = &[
        (0, &[0xb0, 0, 3]),
        (0, &[0xb0, 32, 4]),
        (0, &[0xc0, 5]),
        (10, &[0xb0, 7, 80]),
        (400, &[0xb0, 64, 127]),
        // All of this lies in the range.
        (500, &[0xb0, 101, 0]),
        (500, &[0xb0, 100, 0]),
        (500, &[0xb0, 6, 12]),
        (600, &[0xb0, 64, 0]),
        (700, &[0xc0, 9]),
        (800, &[0xb0, 7, 50]),
        // And this behind it.
        (1000, &[0x90, 60, 90]),
        (1100, &[0x80, 60, 0]),
    ];
    let mut doc = plain(old);
    let played = [(550, [0xe0, 0, 100]), (560, [0xb0, 7, 20])];
    doc.record_midi(0, &[round(480, 960, &played)], Overdub::Replace)
        .unwrap();
    let now = rest(&doc);
    let from = |at: u64| now.iter().filter(move |e| e.0 == at).map(|e| &e.1[..]);
    assert!(from(480).eq([[0xb0, 64, 0]]));
    // Parameters set up the instrument and stay.
    assert_eq!(from(500).count(), 3);
    assert_eq!(
        (from(600).count(), from(700).count(), from(800).count()),
        (0, 0, 0)
    );
    let end = from(960).collect::<Vec<_>>();
    let want: [&[u8]; 5] = [
        &[0xb0, 0, 3],
        &[0xb0, 32, 4],
        &[0xc0, 9],
        &[0xb0, 7, 50],
        &[0xe0, 0, 64],
    ];
    assert_eq!(end, want);
}
#[test]
fn merged_controllers_count_until_the_end_or_the_next_one() {
    let old: &[(u64, &[u8])] = &[
        (100, &[0xb0, 1, 10]),
        (600, &[0xb0, 1, 20]),
        (700, &[0xb0, 1, 30]),
        (700, &[0xb0, 11, 5]),
        (1000, &[0xb0, 1, 40]),
    ];
    let played = [(650, [0xb0, 1, 99])];
    let own = |doc: &Session| {
        let all = rest(doc).into_iter().filter(|e| e.1[1] == 1);
        all.map(|e| (e.0, e.1[2])).collect::<Vec<_>>()
    };
    let mut doc = plain(old);
    doc.record_midi(0, &[round(480, 960, &played)], LATCH)
        .unwrap();
    assert_eq!(
        own(&doc),
        [(100, 10), (600, 20), (650, 99), (960, 30), (1000, 40)]
    );
    assert!(rest(&doc).contains(&(700, vec![0xb0, 11, 5])));
    let mut doc = plain(old);
    doc.record_midi(0, &[round(480, 960, &played)], NEXT)
        .unwrap();
    assert_eq!(
        own(&doc),
        [(100, 10), (600, 20), (650, 99), (700, 30), (1000, 40)]
    );
}
#[test]
fn notes_of_one_key_end_where_the_next_begins() {
    let old: &[(u64, &[u8])] = &[
        (100, &[0x90, 60, 1]),
        (900, &[0x80, 60, 0]),
        (1000, &[0x90, 60, 2]),
        (1100, &[0x80, 60, 0]),
    ];
    let mut doc = plain(old);
    // One inside the first, and one from there into the second. Two keyboards
    // can strike a key again before it was let go.
    let played = [
        (300, [0x90, 60, 3]),
        (400, [0x80, 60, 0]),
        (800, [0x90, 60, 4]),
        (850, [0x90, 60, 5]),
        (1050, [0x80, 60, 0]),
        (1060, [0x80, 60, 0]),
    ];
    doc.record_midi(0, &[round(0, 2000, &played)], LATCH)
        .unwrap();
    let want = [
        (100, 300, 60, 1),
        (300, 400, 60, 3),
        (800, 850, 60, 4),
        (850, 1000, 60, 5),
        (1000, 1100, 60, 2),
    ];
    assert_eq!(notes(&doc), want);
    // The same place and key twice.
    let mut doc = plain(old);
    let played = [(100, [0x90, 60, 3]), (200, [0x80, 60, 0])];
    doc.record_midi(0, &[round(0, 2000, &played)], LATCH)
        .unwrap();
    assert_eq!(notes(&doc)[..2], [(100, 200, 60, 3), (100, 900, 60, 1)]);
}
#[test]
fn ends_and_beginnings_that_miss_the_other_do_no_harm() {
    let old: &[(u64, &[u8])] = &[
        (150, &[0x80, 60, 0]),
        (200, &[0x90, 60, 1]),
        (900, &[0x90, 60, 2]),
    ];
    let mut doc = plain(old);
    let played = [
        (100, [0x90, 60, 3]),
        (180, [0x80, 60, 0]),
        (500, [0x90, 60, 4]),
        (550, [0x80, 60, 0]),
    ];
    doc.record_midi(0, &[round(0, 2000, &played)], LATCH)
        .unwrap();
    let want = [(100, 180, 60, 3), (200, 500, 60, 1), (500, 550, 60, 4)];
    assert_eq!(notes(&doc), want);
}
#[test]
fn a_tap_is_heard_at_any_resolution() {
    for ppq in [24, 480, 32_767] {
        let mut doc = session(44_100, ppq, &[]);
        let played = [
            (10, [0x90, 60, 3]),
            (10, [0x80, 60, 0]),
            (11, [0x90, 60, 4]),
        ];
        doc.record_midi(0, &[round(0, 2000, &played)], LATCH)
            .unwrap();
        let score = Score::compile(&doc).unwrap();
        assert_eq!(score.notes[0].len(), 2);
        assert!(score.notes[0].iter().all(|n| n.start < n.stop));
    }
}
#[test]
fn notes_ahead_of_bar_one_are_counted() {
    let mut doc = plain(&[]);
    doc.song = Some(std::sync::Arc::new(Song {
        start: (1000 * T) as u64,
        ppq: 480,
        events: vec![],
        spread: vec![],
        was: vec![],
    }));
    let played = [
        // Ahead of the range, ahead of bar 1, across it and behind it.
        (300, [0x90, 58, 9]),
        (350, [0x80, 58, 0]),
        (600, [0x90, 60, 9]),
        (700, [0x80, 60, 0]),
        (900, [0x90, 62, 9]),
        (1100, [0x80, 62, 0]),
        (1200, [0x90, 64, 9]),
        (1300, [0x80, 64, 0]),
    ];
    let done = doc
        .record_midi(0, &[round(500, 2000, &played)], LATCH)
        .unwrap();
    assert_eq!((done.notes, done.left_out), (2, 1));
    assert_eq!(notes(&doc), [(0, 100, 62, 9), (200, 300, 64, 9)]);
    // All of it can be ahead of bar 1.
    let before = doc.clone();
    let done = doc.record_midi(0, &[round(500, 950, &played)], Overdub::Replace);
    assert_eq!((done.unwrap().left_out, doc == before), (2, true));
}
#[test]
fn a_long_take_is_written_at_once() {
    let long = 60_000;
    let hit = |i: i64| {
        let key = 30 + (i % 60) as u8;
        [(i * 10, [0x90, key, 80]), (i * 10 + 700, [0x80, key, 0])]
    };
    let mut played = (0..long).flat_map(hit).collect::<Vec<_>>();
    played.sort_by_key(|m| m.0);
    let take = round(0, long * 10 + 1_000, &played);
    let mut doc = plain(&[]);
    let start = std::time::Instant::now();
    for _ in 0..2 {
        let done = doc.record_midi(0, std::slice::from_ref(&take), LATCH);
        assert_eq!(done.unwrap().notes, long as usize);
    }
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}
#[test]
fn other_tracks_and_empty_takes() {
    let mut doc = plain(&[(100, &[0x90, 60, 1]), (200, &[0x80, 60, 0])]);
    doc.tracks.push(Track::auxiliary("Bus".into()));
    let before = doc.clone();
    let take = [round(0, 100, &[(10, [0x90, 60, 3])])];
    let e = doc.record_midi(1, &take, LATCH).unwrap_err().to_string();
    assert_eq!(e, "Bus is no MIDI track");
    assert!(doc.record_midi(9, &take, LATCH).is_err());
    for rounds in [&[][..], &[Round::default()], &[round(0, 2000, &[])]] {
        assert_eq!(
            doc.record_midi(0, rounds, LATCH).unwrap(),
            Written::default()
        );
    }
    assert!(doc == before);
}

/// A pass in frames.
fn frames(from: u64, to: u64, played: &[(i64, [u8; 3])]) -> Round {
    let played = played.iter().map(|&(frame, bytes)| Struck { frame, bytes });
    Round {
        range: from..to,
        played: played.collect(),
        left_out: 0,
        gone: vec![],
    }
}
/// First and last frame of every note, as the pedals let it sound.
fn heard(doc: &Session) -> Vec<(u64, u64, u8)> {
    let score = Score::compile(doc).unwrap();
    let all = score.notes[0].iter();
    all.map(|n| (n.start, n.stop, n.velocity)).collect()
}
#[test]
fn a_pass_between_two_ticks_keeps_its_notes() {
    let tap = [(10, [0x90, 60, 9]), (20, [0x80, 60, 0])];
    for how in [Overdub::Replace, LATCH, NEXT] {
        let mut doc = plain(&[(0, &[0x90, 72, 1]), (400, &[0x80, 72, 0])]);
        let done = doc.record_midi(0, &[frames(1, 49, &tap)], how).unwrap();
        assert_eq!((done.notes, done.left_out), (1, 0));
        // What begins ahead of the pass stays.
        assert_eq!(notes(&doc), [(0, 1, 60, 9), (0, 400, 72, 1)]);
    }
}
#[test]
fn notes_of_one_key_in_one_frame_are_all_heard() {
    // Ticks 1 and 2 are both played at frame 1.
    let tap = [(1, [0x90, 60, 9]), (1, [0x80, 60, 0])];
    for (from, to) in [(1, 2000), (2, 2000), (1, 3), (2, 3), (2, 4)] {
        let old: &[(u64, &[u8])] = &[(from, &[0x90, 60, 1]), (to, &[0x80, 60, 0])];
        let mut doc = session(48_000, 32_767, old);
        let was = heard(&doc);
        let done = doc.record_midi(0, &[frames(0, 900, &tap)], LATCH).unwrap();
        assert_eq!(done.notes, 1);
        let now = heard(&doc);
        assert_eq!(now.len(), 2);
        assert!(now.iter().all(|n| n.0 == 1 && n.1 > 1), "{from} {now:?}");
        assert!(now.contains(&was[0]), "{from} {now:?}");
    }
}
#[test]
fn a_note_without_an_end_in_the_same_frame_does_no_harm() {
    // Ticks 1 and 2 are both played at frame 1. The second one never ends.
    let old: &[(u64, &[u8])] = &[
        (1, &[0x90, 60, 1]),
        (1, &[0x90, 60, 2]),
        (900, &[0x80, 60, 0]),
    ];
    let tap = [(1, [0x90, 60, 9]), (1, [0x80, 60, 0])];
    for tick in [1, 2] {
        let old = [old[0], (tick, old[1].1), old[2]];
        let mut doc = session(48_000, 32_767, &old);
        doc.record_midi(0, &[frames(0, 900, &tap)], LATCH).unwrap();
        let now = heard(&doc);
        assert_eq!(now.len(), 3);
        assert!(now.iter().all(|n| n.0 == 1 && n.1 > 1), "{now:?}");
    }
    // The new note joins one of its frame, and those before it end there.
    let old: &[(u64, &[u8])] = &[
        (6, &[0x90, 60, 1]),
        (25, &[0x90, 60, 2]),
        (42, &[0x90, 60, 3]),
        (90, &[0x80, 60, 0]),
    ];
    let mut doc = session(24_000, 32_767, old);
    let hit = [(15, [0x90, 60, 9]), (60, [0x80, 60, 0])];
    let done = doc.record_midi(0, &[frames(0, 900, &hit)], LATCH);
    assert_eq!(done.unwrap().notes, 1);
    assert!(notes(&doc).contains(&(6, 42, 60, 1)), "{:?}", notes(&doc));
    assert!(notes(&doc).contains(&(25, 42, 60, 2)), "{:?}", notes(&doc));
    // It can also begin a tick ahead of one that never ends.
    let old: &[(u64, &[u8])] = &[
        (42, &[0x90, 60, 1]),
        (42, &[0x90, 60, 2]),
        (60, &[0x80, 60, 0]),
    ];
    let mut doc = session(24_000, 32_767, old);
    let done = doc.record_midi(0, &[frames(0, 900, &hit)], LATCH);
    assert_eq!((done.unwrap().notes, notes(&doc).len()), (1, 3));
}
#[test]
fn a_pedal_that_is_held_latches_from_the_start() {
    let old: &[(u64, &[u8])] = &[
        (100, &[0xb0, 64, 127]),
        (600, &[0xb0, 64, 0]),
        (640, &[0x90, 60, 1]),
        (650, &[0x80, 60, 0]),
    ];
    let mut doc = plain(old);
    let played = [(50, [0xb0, 64, 127]), (900, [0xb0, 64, 0])];
    doc.record_midi(0, &[round(480, 960, &played)], LATCH)
        .unwrap();
    assert_eq!(heard(&doc), [(640 * 50, 900 * 50, 1)]);
}
#[test]
fn events_where_a_take_ends_find_the_pedals_as_they_were() {
    // The note ends ahead of the pedal, or behind it.
    let off: (u64, &[u8]) = (960, &[0x80, 60, 0]);
    let down: (u64, &[u8]) = (960, &[0xb0, 64, 127]);
    for last in [[off, down], [down, off]] {
        let old = [(100, &[0x90, 60, 1][..]), last[0], last[1]];
        let mut doc = plain(&[&old[..], &[(1500, &[0xb0, 64, 0])]].concat());
        let was = heard(&doc);
        let played = [(500, [0xb0, 64, 127])];
        doc.record_midi(0, &[round(480, 960, &played)], LATCH)
            .unwrap();
        assert_eq!(heard(&doc), was);
    }
}
#[test]
fn the_bank_in_force_comes_back() {
    let old: &[(u64, &[u8])] = &[
        (0, &[0xb0, 0, 1]),
        (0, &[0xc0, 5]),
        // For the next program, which is chosen behind the take.
        (10, &[0xb0, 0, 2]),
        (2000, &[0xc0, 6]),
    ];
    let mut doc = plain(old);
    let played = [(500, [0xb0, 0, 2]), (510, [0xc0, 5, 0])];
    doc.record_midi(0, &[round(480, 960, &played)], LATCH)
        .unwrap();
    let now = rest(&doc);
    let end = now.iter().filter(|e| e.0 == 960).map(|e| &e.1[..]);
    let want: [&[u8]; 3] = [&[0xb0, 0, 1], &[0xc0, 5], &[0xb0, 0, 2]];
    assert_eq!(end.collect::<Vec<_>>(), want);
    // A bank that nobody chose is the first one.
    let mut doc = plain(&[(0, &[0xc0, 5])]);
    doc.record_midi(0, &[round(480, 960, &played)], LATCH)
        .unwrap();
    let now = rest(&doc);
    let end = now.iter().filter(|e| e.0 == 960).map(|e| &e.1[..]);
    let want: [&[u8]; 2] = [&[0xb0, 0, 0], &[0xc0, 5]];
    assert_eq!(end.collect::<Vec<_>>(), want);
}
#[test]
fn another_key_does_not_change_which_value_counts() {
    let mut doc = plain(&[(100, &[0xb0, 7, 80])]);
    let volume = |doc: &Session| {
        let all = rest(doc).into_iter().filter(|e| e.1[1] == 7);
        all.map(|e| e.1[2]).collect::<Vec<_>>().pop()
    };
    let played = [
        (50, [0x90, 61, 9]),
        (100, [0xb0, 7, 20]),
        (100, [0x80, 61, 0]),
    ];
    let mut alone = doc.clone();
    alone
        .record_midi(0, &[round(0, 960, &played[1..2])], NEXT)
        .unwrap();
    doc.record_midi(0, &[round(0, 960, &played)], NEXT).unwrap();
    assert_eq!((volume(&alone), volume(&doc)), (Some(20), Some(20)));
}
/// The places of these events in the track.
fn order(doc: &Session, all: &[&[u8]]) -> Vec<usize> {
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    let at = |b: &&[u8]| {
        let same = |e: &Event| e.status == b[0] && e.data == b[1..];
        events.iter().position(same).unwrap()
    };
    all.iter().map(at).collect()
}
#[test]
fn what_is_played_in_one_frame_keeps_its_order() {
    // Ticks 1 and 2 are both played at frame 1. The shorter old note asks the
    // new one to begin behind it, the longer one asks for a place ahead of it.
    let old: &[(u64, &[u8])] = &[
        (1, &[0x90, 61, 1]),
        (2, &[0x90, 60, 1]),
        (3, &[0x80, 60, 0]),
        (30, &[0x80, 61, 0]),
    ];
    let played = [
        (1, [0x90, 60, 9]),
        (1, [0xc0, 5, 0]),
        (1, [0x90, 61, 8]),
        (5, [0x80, 60, 0]),
        (5, [0x80, 61, 0]),
    ];
    for how in [LATCH, NEXT] {
        let mut doc = session(48_000, 32_767, old);
        let done = doc.record_midi(0, &[frames(0, 900, &played)], how).unwrap();
        assert_eq!((done.notes, heard(&doc).len()), (2, 4));
        assert!(heard(&doc).iter().all(|n| n.0 == 1 && n.1 > 1));
        let new: [&[u8]; 3] = [&[0x90, 60, 9], &[0xc0, 5], &[0x90, 61, 8]];
        assert!(order(&doc, &new).is_sorted());
    }
}
#[test]
fn a_note_stays_behind_its_program() {
    // At one tick, and the old note of its key is the longer one.
    let old: &[(u64, &[u8])] = &[(0, &[0x90, 60, 1]), (400, &[0x80, 60, 0])];
    let played = [(0, [0xc0, 5, 0]), (0, [0x90, 60, 9]), (100, [0x80, 60, 0])];
    let mut doc = plain(old);
    doc.record_midi(0, &[round(0, 960, &played)], LATCH)
        .unwrap();
    assert!(order(&doc, &[&[0xc0, 5], &[0x90, 60, 9]]).is_sorted());
    let ends = notes(&doc).iter().map(|n| (n.0, n.1)).collect::<Vec<_>>();
    assert_eq!(ends, [(0, 100), (0, 400)]);
}
#[test]
fn a_pedal_holds_whichever_end_comes_behind_it() {
    let old: &[(u64, &[u8])] = &[(100, &[0x90, 60, 1]), (400, &[0x80, 60, 0])];
    let played = [
        (100, [0xc0, 5, 0]),
        (100, [0x90, 60, 9]),
        (200, [0xb0, 64, 127]),
        (200, [0x80, 60, 0]),
        (500, [0xb0, 64, 0]),
    ];
    let mut doc = plain(old);
    doc.record_midi(0, &[round(0, 960, &played)], LATCH)
        .unwrap();
    let stops = heard(&doc).iter().map(|n| n.1).collect::<Vec<_>>();
    assert_eq!(stops, [500 * T as u64; 2]);
}
#[test]
fn a_silent_note_does_not_silence_a_new_one() {
    let old: &[(u64, &[u8])] = &[(2, &[0x90, 60, 1]), (2, &[0x80, 60, 0])];
    let played = [(1, [0x90, 60, 9]), (1, [0xc0, 5, 0]), (5, [0x80, 60, 0])];
    let mut doc = session(48_000, 32_767, old);
    doc.record_midi(0, &[frames(0, 900, &played)], LATCH)
        .unwrap();
    let new = heard(&doc).into_iter().find(|n| n.2 == 9).unwrap();
    assert!(new.0 < new.1, "{new:?}");
}
#[test]
fn a_silent_note_that_ended_ahead_stays_silent() {
    // Ticks 1 and 2 are both played at frame 1.
    let old: &[(u64, &[u8])] = &[
        (1, &[0x90, 60, 1]),
        (1, &[0x80, 60, 0]),
        (2, &[0x90, 60, 2]),
        (2, &[0x80, 60, 0]),
    ];
    let hit = |i: i64| [(1, [0x90, 60, 9 + i as u8]), (1, [0xc0, 5, 0])];
    let mut played = hit(0).to_vec();
    played.push((5, [0x80, 60, 0]));
    let mut doc = session(48_000, 32_767, old);
    doc.record_midi(0, &[frames(0, 900, &played)], LATCH)
        .unwrap();
    let all = heard(&doc);
    let sounds = |v| all.iter().any(|n| n.2 == v && n.0 < n.1);
    assert_eq!((sounds(1), sounds(9)), (false, true), "{all:?}");
    // Many of both take no longer. Too many sound at once then.
    let old = [old[2], old[3]].repeat(30_000);
    let doc = session(48_000, 32_767, &old);
    let played = (0..30_000).flat_map(|i| hit(i % 100)).collect::<Vec<_>>();
    in_time(&doc, |doc| {
        let done = doc.record_midi(0, &[frames(0, 900, &played)], LATCH);
        assert!(done.is_err());
    });
}
#[test]
fn channels_do_not_change_each_other() {
    let old: &[(u64, &[u8])] = &[(100, &[0xb0, 64, 127]), (500, &[0xb0, 64, 0])];
    let played = [
        (50, [0x90, 60, 9]),
        (50, [0x91, 61, 8]),
        (100, [0x80, 60, 0]),
        (100, [0x91, 63, 7]),
        (100, [0xb1, 66, 127]),
        (100, [0x81, 61, 0]),
    ];
    for count in [3, 6] {
        let mut doc = plain(old);
        doc.record_midi(0, &[round(0, 960, &played[..count])], NEXT)
            .unwrap();
        let first = heard(&doc).into_iter().find(|n| n.2 == 9);
        assert_eq!(first, Some((50 * T as u64, 100 * T as u64, 9)));
    }
    let mut doc = plain(old);
    doc.record_midi(0, &[round(0, 960, &played)], NEXT).unwrap();
    assert!(order(&doc, &[&[0x91, 63, 7], &[0xb1, 66, 127]]).is_sorted());
    // A pedal of the first channel still counts behind the old one.
    let mut both = played.to_vec();
    both.insert(2, (100, [0xb0, 64, 1]));
    doc = plain(&[(100, &[0xb0, 64, 0])]);
    doc.record_midi(0, &[round(0, 960, &both)], NEXT).unwrap();
    let at = rest(&doc)
        .into_iter()
        .filter(|e| e.0 == 100 && e.1[0] == 0xb0);
    let at = at.map(|e| e.1[2]).collect::<Vec<_>>();
    assert_eq!(at, [1, 0, 1]);
}
#[test]
fn many_pedals_at_one_tick_are_written_at_once() {
    let old = vec![(100, &[0xb0, 64, 9][..]); 20_000];
    let doc = plain(&old);
    let mut played = vec![(50, [0x90, 60, 9])];
    played.extend((0..20_000).map(|i| (100, [0xb0, 64, (i % 100) as u8])));
    played.push((100, [0x80, 60, 0]));
    in_time(&doc, |doc| {
        doc.record_midi(0, &[round(0, 960, &played)], NEXT).unwrap();
    });
}
#[test]
fn a_controller_counts_from_where_it_is_written() {
    let old: &[(u64, &[u8])] = &[
        (0, &[0xb0, 7, 40]),
        (1, &[0xb0, 7, 80]),
        (1, &[0x90, 61, 1]),
        (2, &[0x90, 60, 1]),
        (3, &[0x80, 60, 0]),
        (90, &[0x80, 61, 0]),
    ];
    let played = [(1, [0x90, 60, 9]), (1, [0xb0, 7, 20]), (5, [0x80, 60, 0])];
    let mut doc = session(48_000, 32_767, old);
    doc.record_midi(0, &[frames(0, 900, &played)], LATCH)
        .unwrap();
    // The old value goes only as the new one takes its place there.
    let volume = rest(&doc).into_iter().filter(|e| e.1[1] == 7);
    let volume = volume.map(|e| (e.0, e.1[2])).collect::<Vec<_>>();
    assert_eq!(volume[..2], [(0, 40), (1, 20)]);
}
#[test]
fn a_release_does_not_change_the_bank() {
    let old: &[(u64, &[u8])] = &[(100, &[0xb0, 0, 1]), (100, &[0xc0, 6])];
    let played = [
        (50, [0x90, 61, 9]),
        (100, [0xb0, 0, 2]),
        (100, [0xc0, 5, 0]),
        (100, [0xb0, 0, 3]),
        (100, [0x80, 61, 0]),
        (100, [0x90, 62, 9]),
    ];
    let voice = |doc: &Session| {
        let (mut bank, mut now) = (0, (0, 0));
        for (_, b) in rest(doc) {
            match b[..] {
                [0xb0, 0, value] => bank = value,
                [0xc0, value] => now = (bank, value),
                _ => {}
            }
        }
        (now, bank)
    };
    let hold = (100, [0xb0, 66, 127]);
    let struck = (100, [0x90, 63, 9]);
    let mut held = played.to_vec();
    held.splice(4..4, [struck, hold]);
    for played in [&played[1..4], &played[..], &held[..]] {
        let mut doc = plain(old);
        doc.record_midi(0, &[round(0, 960, played)], NEXT).unwrap();
        assert_eq!(voice(&doc), ((2, 5), 3));
    }
    // Only the program is there at that tick.
    let mut doc = plain(&old[1..]);
    doc.record_midi(0, &[round(0, 960, &held)], NEXT).unwrap();
    assert_eq!(voice(&doc), ((2, 5), 3));
    // The pedal holds the key that was struck before it.
    assert!(order(&doc, &[&[0x90, 63, 9], &[0xb0, 66, 127]]).is_sorted());
    // An old program does not take a bank that was queued at its tick.
    let mut doc = plain(&[(0, &[0xb0, 0, 1]), (100, &[0xc0, 6])]);
    let played = [played[0], played[1], played[4]];
    doc.record_midi(0, &[round(0, 960, &played)], NEXT).unwrap();
    assert_eq!(voice(&doc), ((1, 6), 2));
}
#[test]
fn a_gap_can_need_many_events() {
    let step = 0x0fff_ffff;
    for count in [999, 1_000, 1_001] {
        let all = (1..=count).map(|i| (i * step, &[0xb0, 7, 80][..]));
        let mut doc = session(48_000, 32_767, &all.collect::<Vec<_>>());
        let tempo = Event {
            status: 0xff,
            meta: Some(0x51),
            ..event(0, &[0xff, 0, 3, 0xe8])
        };
        doc.song = Some(std::sync::Arc::new(Song {
            start: 0,
            ppq: 32_767,
            events: vec![tempo],
            spread: vec![],
            was: vec![],
        }));
        let midi = doc.tracks[0].midi.as_mut().unwrap();
        let end = (count + 1) * step;
        Arc::make_mut(&mut midi.events).last_mut().unwrap().tick = end;
        let to = Score::compile(&doc).unwrap().frame_at_tick(end).unwrap();
        doc.record_midi(0, &[frames(1, to, &[])], Overdub::Replace)
            .unwrap();
        // The value that is in force behind it.
        assert_eq!(rest(&doc).len(), 1);
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        assert_eq!(events.last().unwrap().tick, end);
    }
}
#[test]
fn a_channel_waits_with_its_pedal() {
    // Ticks of 1000 frames. The pedal comes back at the end of the first note.
    // What is let go meanwhile rings on by it. All strikes keep their place.
    let mut doc = session(48_000, 24, &[]);
    let played = [
        (1000, [0xb0, 64, 127]),
        (2000, [0x90, 64, 9]),
        (5000, [0x90, 60, 9]),
        (5010, [0x80, 60, 0]),
        (5020, [0xb0, 64, 0]),
        (5030, [0xb0, 64, 127]),
        (5040, [0x80, 64, 0]),
        (5040, [0x90, 62, 9]),
        (5050, [0x80, 62, 0]),
        (5060, [0x91, 70, 9]),
        (5070, [0xb1, 7, 9]),
        (7000, [0x81, 70, 0]),
        (9000, [0xb0, 64, 0]),
    ];
    let done = doc.record_midi(0, &[frames(0, 20_000, &played)], Overdub::Replace);
    assert_eq!(done.unwrap().notes, 4);
    let score = Score::compile(&doc).unwrap();
    let all = score.notes[0].iter().map(|n| (n.key, n.start, n.stop));
    let mut all = all.collect::<Vec<_>>();
    all.sort();
    let want = [
        (60, 5000, 6000),
        (62, 5000, 9000),
        (64, 2000, 9000),
        (70, 5000, 7000),
    ];
    assert_eq!(all, want);
}
#[test]
fn a_take_can_leave_any_gap() {
    let far = 300_000_000;
    let old: &[(u64, &[u8])] = &[
        (far / 2, &[0x90, 60, 1]),
        (far / 2 + 10, &[0x80, 60, 0]),
        (far, &[0xb0, 7, 80]),
    ];
    let mut doc = session(48_000, 32_767, old);
    let end = Score::compile(&doc).unwrap().frame_at_tick(far).unwrap();
    doc.record_midi(0, &[frames(100, end - 100, &[])], Overdub::Replace)
        .unwrap();
    assert_eq!(notes(&doc), []);
    assert_eq!(rest(&doc), [(far, vec![0xb0, 7, 80])]);
    // The same far behind the end of an empty track.
    let mut doc = session(48_000, 32_767, &[]);
    let at = end as i64;
    let tap = [(at, [0x90, 60, 9]), (at + 5000, [0x80, 60, 0])];
    let done = doc.record_midi(0, &[frames(0, end + 9000, &tap)], LATCH);
    assert_eq!(done.unwrap().notes, 1);
}
#[test]
fn many_notes_without_an_end_are_closed_at_once() {
    let keys = || (0..800u32).map(|i| ((i / 100) as u8, (i % 100) as u8));
    let ons = keys().map(|(c, k)| vec![0x90 | c, k, 1]);
    let ons = ons.collect::<Vec<_>>();
    let mut old = ons.iter().map(|b| (0, &b[..])).collect::<Vec<_>>();
    old.extend((0..120_000).map(|i| (1 + i, &[0xb0, 1, 10][..])));
    let mut doc = plain(&old);
    let hit = keys().map(|(c, k)| (130_000, [0x90 | c, k, 9]));
    let take = round(125_000, 131_000, &hit.collect::<Vec<_>>());
    let start = std::time::Instant::now();
    assert_eq!(doc.record_midi(0, &[take], LATCH).unwrap().notes, 800);
    assert_eq!(notes(&doc).len(), 1600);
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}
#[test]
fn a_key_struck_twice_ahead_of_bar_one_counts_twice() {
    for (off, want) in [(800, (0, 2)), (1100, (1, 1))] {
        let mut doc = plain(&[]);
        doc.song = Some(std::sync::Arc::new(Song {
            start: (1000 * T) as u64,
            ppq: 480,
            events: vec![],
            spread: vec![],
            was: vec![],
        }));
        let played = [
            (600, [0x90, 60, 9]),
            (700, [0x90, 60, 9]),
            (off, [0x80, 60, 0]),
        ];
        let done = doc
            .record_midi(0, &[round(500, 2000, &played)], LATCH)
            .unwrap();
        assert_eq!((done.notes, done.left_out), want);
    }
}

#[test]
fn short_notes_and_pedals_do_not_drive_a_channel_back() {
    // Ticks of 1000 frames, and all is played in the fifth.
    let (up, down) = ([0xb0, 64, 0], [0xb0, 64, 127]);
    let mut played = vec![(1000, down)];
    for n in 0..20 {
        let at = 5000 + i64::from(n) * 10;
        let key = 60 + n;
        played.extend([(at, [0x90, key, 9]), (at + 1, [0x80, key, 0])]);
        played.extend([(at + 2, up), (at + 3, down)]);
    }
    played.extend([(5300, [0x90, 90, 9]), (5301, [0x80, 90, 0]), (9000, up)]);
    for how in [Overdub::Replace, LATCH, NEXT] {
        let mut doc = session(48_000, 24, &[]);
        doc.record_midi(0, &[frames(0, 20_000, &played)], how)
            .unwrap();
        let score = Score::compile(&doc).unwrap();
        let all = score.notes[0].iter().map(|n| (n.key, n.start, n.stop));
        let mut all = all.collect::<Vec<_>>();
        all.sort();
        let mut want = (60..80).map(|k| (k, 5000, 6000)).collect::<Vec<_>>();
        want.push((90, 5000, 9000));
        assert_eq!(all, want, "{how:?}");
    }
}
#[test]
fn a_key_struck_while_its_end_waits_begins_in_time() {
    let mut doc = session(48_000, 24, &[]);
    let played = [
        (1000, [0xb0, 64, 127]),
        (2000, [0x90, 64, 9]),
        (5000, [0x90, 60, 9]),
        (5010, [0x80, 60, 0]),
        (5020, [0xb0, 64, 0]),
        (5030, [0xb0, 64, 127]),
        (5040, [0x80, 64, 0]),
        (5050, [0x90, 64, 8]),
        (8000, [0x80, 64, 0]),
        (9000, [0xb0, 64, 0]),
    ];
    doc.record_midi(0, &[frames(0, 20_000, &played)], Overdub::Replace)
        .unwrap();
    let score = Score::compile(&doc).unwrap();
    let all = score.notes[0].iter().map(|n| (n.key, n.start, n.stop));
    let mut all = all.collect::<Vec<_>>();
    all.sort();
    let want = [(60, 5000, 6000), (64, 2000, 5000), (64, 5000, 9000)];
    assert_eq!(all, want);
}
#[test]
fn a_middle_pedal_does_not_catch_a_key_that_was_let_go() {
    let mut doc = session(48_000, 24, &[]);
    let played = [
        (1000, [0xb0, 64, 127]),
        (2000, [0x90, 64, 9]),
        (5000, [0x90, 60, 9]),
        (5010, [0x80, 60, 0]),
        (5020, [0xb0, 64, 0]),
        (5030, [0xb0, 64, 127]),
        (5040, [0x80, 64, 0]),
        (5050, [0xb0, 66, 127]),
        (5060, [0x90, 62, 9]),
        (9000, [0x80, 62, 0]),
    ];
    doc.record_midi(0, &[frames(0, 20_000, &played)], Overdub::Replace)
        .unwrap();
    let places = order(&doc, &[&[0x80, 64, 0], &[0xb0, 66, 127]]);
    assert!(places.is_sorted(), "{places:?}");
    // Nor one that is only made longer, without any other pedal.
    let mut doc = session(48_000, 24, &[]);
    let played = [
        (5000, [0x90, 60, 9]),
        (5010, [0x80, 60, 0]),
        (5020, [0xb0, 66, 127]),
    ];
    doc.record_midi(0, &[frames(0, 20_000, &played)], Overdub::Replace)
        .unwrap();
    let places = order(&doc, &[&[0x80, 60, 0], &[0xb0, 66, 127]]);
    assert!(places.is_sorted(), "{places:?}");
}
#[test]
fn a_pedal_that_went_up_again_holds_nothing_back() {
    for foot in [66, 69] {
        let mut played = vec![];
        for n in 0..10 {
            let at = 5000 + i64::from(n) * 50;
            played.extend([
                (at, [0x90, 60 + n, 9]),
                (at + 10, [0x80, 60 + n, 0]),
                (at + 20, [0xb0, 64, 127]),
                (at + 30, [0xb0, 64, 0]),
                (at + 35, [0xb0, foot, 127]),
                (at + 40, [0x90, 80 + n, 9]),
                (at + 45, [0xb0, foot, 0]),
            ]);
        }
        let mut doc = session(48_000, 24, &[]);
        doc.record_midi(0, &[frames(0, 20_000, &played)], Overdub::Replace)
            .unwrap();
        for n in 0..10 {
            for key in [60 + n, 80 + n] {
                assert!(notes(&doc).iter().any(|x| (x.0, x.2) == (5, key)));
            }
        }
        let downs = rest(&doc).into_iter().filter(|e| e.1[2] == 127);
        assert_eq!(downs.count(), 0);
    }
    // A key that is let go behind it ends in time as well.
    let played = [
        (2000, [0x90, 64, 9]),
        (5000, [0x90, 60, 9]),
        (5010, [0x80, 60, 0]),
        (5020, [0xb0, 64, 127]),
        (5030, [0xb0, 64, 0]),
        (5040, [0x80, 64, 0]),
    ];
    let mut doc = session(48_000, 24, &[]);
    doc.record_midi(0, &[frames(0, 20_000, &played)], Overdub::Replace)
        .unwrap();
    assert_eq!(notes(&doc), [(2, 5, 64, 9), (5, 6, 60, 9)]);
}
#[test]
fn no_strike_is_moved_by_pedals() {
    let seeds: u64 = std::env::var("TAKE_SEEDS").map_or(2_000, |n| n.parse().unwrap());
    for seed in 1..=seeds {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let ppq = [24, 480, 32_767][dice.below(3) as usize];
        let (mut at, mut played) = (3000, vec![]);
        let spread = [3, 300, 3000][dice.below(3) as usize];
        for n in 0..40 {
            // Every key is struck once, so none has to make room.
            played.push((at, [0x90, 40 + n, 9]));
            for _ in 0..dice.below(5) {
                at += dice.below(spread) as i64;
                let key = 40 + dice.below(u64::from(n) + 1) as u8;
                played.push(match dice.below(5) {
                    0 | 1 => (at, [0x80, key, 0]),
                    2 => (at, [0xb0, 7, 9]),
                    _ => {
                        let foot = [64, 66, 69][dice.below(3) as usize];
                        (at, [0xb0, foot, dice.below(3) as u8 * 63])
                    }
                });
            }
        }
        let mut doc = session(48_000, ppq, &[]);
        let end = at as u64 + 9000;
        doc.record_midi(0, &[frames(0, end, &played)], Overdub::Replace)
            .unwrap();
        let score = Score::compile(&doc).unwrap();
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        for (at, [_, key, _]) in played.iter().filter(|p| p.1[0] == 0x90) {
            let tick = score.tick_at_frame(*at as u64).unwrap();
            let on = events
                .iter()
                .find(|e| e.status == 0x90 && e.data[0] == *key);
            assert_eq!(on.unwrap().tick, tick, "seed {seed}");
        }
        assert!(
            score.notes[0].iter().all(|n| n.start < n.stop),
            "seed {seed}"
        );
    }
}
#[test]
fn a_release_does_not_wait_for_a_pedal_that_never_came() {
    for foot in [64, 66, 69] {
        let mut played = vec![
            (2000, [0x90, 64, 9]),
            (5000, [0x90, 60, 9]),
            (5010, [0x80, 60, 0]),
            (5020, [0xb0, foot, 127]),
            (5030, [0x80, 64, 0]),
            (5040, [0xb0, foot, 0]),
        ];
        let take = |played: &[_]| {
            let mut doc = session(48_000, 24, &[]);
            doc.record_midi(0, &[frames(0, 20_000, played)], Overdub::Replace)
                .unwrap();
            notes(&doc)
        };
        assert_eq!(take(&played), [(2, 5, 64, 9), (5, 6, 60, 9)]);
        // Another pedal that stays down still holds it back.
        let other = if foot == 64 { 66 } else { 64 };
        played.insert(4, (5025, [0xb0, other, 127]));
        assert_eq!(take(&played), [(2, 6, 64, 9), (5, 6, 60, 9)]);
        // One that is struck again meanwhile ends there at the latest.
        played.remove(4);
        played.insert(5, (5035, [0x90, 64, 9]));
        played.push((9000, [0x80, 64, 0]));
        let all = take(&played);
        assert!(all.contains(&(2, 5, 64, 9)), "{all:?}");
        // Also if the other pedal stays down.
        played.insert(4, (5025, [0xb0, other, 127]));
        let all = take(&played);
        assert!(all.contains(&(2, 5, 64, 9)), "{all:?}");
        // A pedal that did come is waited for, also once it is up again.
        let stays = [
            &played[..4],
            &[(5030, [0x80, 64, 0]), (9000, [0xb0, foot, 0])],
        ];
        assert_eq!(take(&stays.concat()), [(2, 6, 64, 9), (5, 6, 60, 9)]);
    }
}
#[test]
fn pedals_that_leave_nothing_behind_change_no_note() {
    let seeds: u64 = std::env::var("TAKE_SEEDS").map_or(3_000, |n| n.parse().unwrap());
    let mut met = 0;
    for seed in 1..=seeds {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let (mut at, mut played) = (3000, vec![]);
        let spread = [20, 200, 900][dice.below(3) as usize];
        for _ in 0..24 {
            at += dice.below(spread) as i64;
            let key = 60 + dice.below(5) as u8;
            let foot = [64, 66, 69][dice.below(3) as usize];
            match dice.below(4) {
                0 => played.push((at, [0x90, key, 9])),
                1 => played.push((at, [0x80, key, 0])),
                _ => {
                    played.push((at, [0xb0, foot, 127]));
                    at += dice.below(spread / 4) as i64;
                    played.push((at, [0x80, key, 0]));
                    played.push((at, [0xb0, foot, 0]));
                }
            }
        }
        let take = |played: &[_]| {
            let mut doc = session(48_000, 24, &[]);
            let end = at as u64 + 9000;
            doc.record_midi(0, &[frames(0, end, played)], Overdub::Replace)
                .unwrap();
            doc
        };
        let doc = take(&played);
        if rest(&doc).iter().any(|e| e.1[2] == 127) {
            continue;
        }
        met += 1;
        played.retain(|p| p.1[0] != 0xb0);
        assert_eq!(notes(&doc), notes(&take(&played)), "seed {seed}");
    }
    assert!(met > seeds / 100, "{met} of {seeds}");
}

struct Dice(u64);
impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}
/// The value of every controller ahead of a tick, without those at rest.
fn force(doc: &Session, tick: u64) -> BTreeMap<(u8, u8), Vec<u8>> {
    let mut all = BTreeMap::new();
    for (_, b) in rest(doc).into_iter().filter(|e| e.0 < tick) {
        let number = if b[0] >> 4 == 11 { b[1] } else { 0 };
        all.insert((b[0], number), b);
    }
    all.retain(|_, b| {
        let rests = matches!(
            (b[0] >> 4, &b[1..]),
            (11, [1 | 64, 0]) | (13, [0]) | (14, [0, 64])
        );
        !rests
    });
    all
}
#[test]
fn any_take_fits_any_track() {
    let seeds: u64 = std::env::var("TAKE_SEEDS").map_or(3_000, |n| n.parse().unwrap());
    for seed in 1..=seeds {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let rate = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000][dice.below(6) as usize];
        let ppq = [24, 480, 960, 32_767][dice.below(4) as usize];
        // Some lie within a few frames, where many ticks and keys meet.
        let tight = dice.below(3) == 0;
        let long = if tight { 40 } else { u64::from(rate) * 2 };
        let spread = if tight { 60 } else { u64::from(ppq) * 4 };
        let around = if tight { 20 } else { 3_000 };
        let bytes = |dice: &mut Dice| {
            let key = 60 + dice.below(3) as u8;
            let value = (dice.below(3) * 63) as u8;
            match dice.below(9) {
                0..=2 => vec![0x90, key, 1 + value],
                3 | 4 => vec![0x80, key, value],
                5 => vec![0xb0, [1, 7, 64][dice.below(3) as usize], value],
                6 => vec![0xe0, 0, 64 - value / 2],
                7 => vec![0xd0, value],
                _ => vec![0xc0, value],
            }
        };
        // Beginnings without ends and ends without beginnings included.
        let mut old = (0..dice.below(40)).map(|_| {
            let tick = dice.below(spread);
            (tick, bytes(&mut dice))
        });
        let mut old = old.by_ref().collect::<Vec<_>>();
        old.sort_by_key(|e| e.0);
        let old = old.iter().map(|e| (e.0, &e.1[..])).collect::<Vec<_>>();
        let mut doc = session(rate, ppq, &old);
        if dice.below(2) == 0 {
            // 600 BPM.
            let tempo = Event {
                status: 0xff,
                meta: Some(0x51),
                ..event(0, &[0xff, 1, 0x86, 0xa0])
            };
            doc.song = Some(std::sync::Arc::new(Song {
                start: 0,
                ppq,
                events: vec![tempo],
                spread: vec![],
                was: vec![],
            }));
        }
        let how = [Overdub::Replace, LATCH, NEXT][dice.below(3) as usize];
        let start = dice.below(long);
        let mut take = Vec::new();
        for _ in 0..1 + dice.below(3) {
            let end = start + 1 + dice.below(long);
            let mut played = (0..dice.below(30)).map(|_| {
                let b = bytes(&mut dice);
                let frame = dice.below(end + 3 * around) as i64 - around as i64;
                let mut bytes = [b[0], b[1], b.get(2).copied().unwrap_or(0)];
                // Values that tell them from those of the track.
                match b[0] >> 4 {
                    9 => bytes[2] = 100 + bytes[2] / 63,
                    12 => bytes[1] = 10 + bytes[1] / 63,
                    _ => {}
                }
                Struck { frame, bytes }
            });
            let mut played = played.by_ref().collect::<Vec<_>>();
            played.sort_by_key(|m| m.frame);
            take.push(Round {
                range: start..end,
                played,
                left_out: 0,
                gone: vec![],
            });
        }
        let before = doc.clone();
        let done = doc.record_midi(0, &take, how);
        let done = done.unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        let score = Score::compile(&doc).unwrap();
        let all = &score.notes[0];
        let text = serde_json::to_string(&doc).unwrap();
        assert!(serde_json::from_str::<Session>(&text).unwrap() == doc);
        // Every key that went down is there, and heard.
        let strikes = |r: &Round| {
            let range = r.range.start as i64..r.range.end as i64;
            let all = r.played.iter().filter(|m| range.contains(&m.frame));
            all.filter(|m| m.bytes[0] == 0x90).count()
        };
        let strikes = take.iter().map(strikes).sum::<usize>();
        let most = strikes + 3 * take.len();
        assert!((strikes..=most).contains(&done.notes), "seed {seed}");
        assert_eq!(done.left_out, 0, "seed {seed}");
        // Each plays with the program that was chosen before it.
        if let ([round], true) = (&take[..], how != NEXT) {
            let range = round.range.start as i64..round.range.end as i64;
            let (mut now, mut want) = (0, vec![]);
            for m in round.played.iter().filter(|m| range.contains(&m.frame)) {
                match m.bytes[0] >> 4 {
                    12 => now = m.bytes[1],
                    9 if now > 0 => want.push((m.bytes[1], m.bytes[2], now)),
                    _ => {}
                }
            }
            let (mut now, mut got) = (0, vec![]);
            for e in doc.tracks[0].midi.as_ref().unwrap().events.iter() {
                match (e.status >> 4, &e.data[..]) {
                    (12, [n]) => now = *n,
                    (9, [key, v @ 100..=102]) if (10..13).contains(&now) => {
                        got.push((*key, *v, now));
                    }
                    _ => {}
                }
            }
            want.sort();
            got.sort();
            assert_eq!(got, want, "seed {seed} {how:?}");
        }
        let audible = |d: &Session, own: bool| {
            let score = Score::compile(d).unwrap();
            let events = &d.tracks[0].midi.as_ref().unwrap().events;
            let at = |i: usize| score.frame_at_tick(events[i].tick).unwrap();
            let all = score.notes[0].iter();
            let all = all.filter(|n| own == (100..=102).contains(&n.velocity));
            let all = all.filter_map(|n| Some((n.on, n.off?)));
            all.filter(|n| at(n.0) < at(n.1)).count()
        };
        if how != Overdub::Replace {
            assert_eq!(audible(&doc, true), done.notes, "seed {seed}");
            let old = audible(&before, false);
            assert!(audible(&doc, false) >= old, "seed {seed}");
        } else if take.len() == 1 {
            assert_eq!(audible(&doc, true), done.notes, "seed {seed}");
        }
        // What begins ahead of the take or behind it stays.
        let end = take.iter().map(|r| r.range.end).max().unwrap();
        let old = Score::compile(&before).unwrap();
        let outside = |s: &Score| {
            let all = s.notes[0].iter();
            let all = all.filter(|n| n.start + 5_000 < start || n.start > end + 5_000);
            let mut all = all
                .map(|n| (n.start, n.key, n.velocity))
                .collect::<Vec<_>>();
            all.sort();
            all
        };
        assert_eq!(outside(&score), outside(&old), "seed {seed}");
        let longest = take.iter().all(|r| r.range.end <= take[0].range.end);
        if how != NEXT && longest {
            // Behind the range all controllers are where they were.
            let after = score.tick_at_frame(end).unwrap() + 3;
            let (was, now) = (force(&before, after), force(&doc, after));
            for (kind, value) in &was {
                assert_eq!(now.get(kind), Some(value), "seed {seed} {how:?}");
            }
            for kind in now.keys().filter(|k| !was.contains_key(k)) {
                let sets = matches!(kind, (0xb0, 7) | (0xc0, _));
                assert!(sets, "seed {seed} {how:?} {kind:x?}");
            }
        }
        assert!(all.len() >= done.notes || how == Overdub::Replace);
    }
}

fn played_apart() -> [(i64, [u8; 3]); 4] {
    [
        (280, [0x90, 60, 90]),
        (300, [0x80, 60, 0]),
        (390, [0x90, 62, 90]),
        (450, [0x80, 62, 0]),
    ]
}
fn sixteenths() -> Quantize {
    Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines: Lines {
            note: 16,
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
#[test]
fn only_the_notes_of_a_take_are_quantized() {
    let old: &[(u64, &[u8])] = &[
        (130, &[0x90, 50, 1]),
        (170, &[0x80, 50, 0]),
        (250, &[0x90, 60, 2]),
        (270, &[0x80, 60, 0]),
    ];
    let mut doc = plain(old);
    // Two passes of a loop, as on a drum machine.
    let one = [(110, [0x90, 60, 90]), (150, [0x80, 60, 0])];
    let two = [
        (370, [0x90, 64, 90]),
        (380, [0xb0, 1, 7]),
        (400, [0x80, 64, 0]),
    ];
    let take = [round(0, 960, &one), round(0, 960, &two)];
    let done = doc.record_quantized(0, &take, LATCH, &sixteenths(), 1);
    let (done, why) = done.unwrap();
    assert_eq!((done.notes, why), (2, None));
    let want = [
        (120, 160, 60, 90),
        (130, 170, 50, 1),
        (250, 270, 60, 2),
        (360, 390, 64, 90),
    ];
    assert_eq!(notes(&doc), want);
    // Controllers stay where they were played.
    assert!(rest(&doc).contains(&(380, vec![0xb0, 1, 7])));
    let all = doc.notes_in(&[0].into(), 0..96_000).unwrap();
    let timing = Performed {
        timing: true,
        duration: true,
        velocity: true,
        pitch: true,
    };
    doc.restore_notes(&all, timing).unwrap();
    let mut played = plain(old);
    played.record_midi(0, &take, LATCH).unwrap();
    assert_eq!(notes(&doc), notes(&played));
}
#[test]
fn a_take_that_cannot_be_quantized_stays_as_it_was_played() {
    let played = [(110, [0x90, 60, 90]), (150, [0x80, 60, 0])];
    let take = [round(0, 960, &played)];
    let (mut one, mut two) = (plain(&[]), plain(&[]));
    let wrong = Quantize {
        strength: 101,
        ..sixteenths()
    };
    let (done, why) = one.record_quantized(0, &take, LATCH, &wrong, 1).unwrap();
    assert!(done.notes == 1 && why.is_some());
    two.record_midi(0, &take, LATCH).unwrap();
    assert_eq!(one, two);
    // Nothing was played, so there is nothing to say either.
    let none = [round(0, 960, &[])];
    let (_, why) = one.record_quantized(0, &none, LATCH, &wrong, 1).unwrap();
    assert_eq!(why, None);
}
#[test]
fn a_quantized_note_is_found_behind_a_gap_that_needs_filler() {
    let far = 300_000_000;
    let old: &[(u64, &[u8])] = &[(0, &[0x90, 60, 1]), (10, &[0x80, 60, 0])];
    let mut doc = session(48_000, 32_760, old);
    let score = Score::compile(&doc).unwrap();
    let at = |tick| score.frame_at_tick(tick).unwrap();
    let line = far / 8190 * 8190;
    let played = [
        (at(line + 900) as i64, [0x90, 60, 9]),
        (at(line + 5000) as i64, [0x80, 60, 0]),
    ];
    let take = [frames(0, at(line + 90_000), &played)];
    let done = doc.record_quantized(0, &take, LATCH, &sixteenths(), 1);
    assert_eq!(done.unwrap().1, None);
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    assert!(events.iter().any(|e| e.meta == Some(1)));
    let all = notes(&doc);
    assert_eq!((all[0], all[1].0, all.len()), ((0, 10, 60, 1), line, 2));
}
#[test]
fn a_note_without_room_on_the_grid_stays_and_is_counted() {
    // Moved, its start would be heard where its end is.
    let played = [(5_000, [0x90, 60, 90]), (6_001, [0x80, 60, 0])];
    let take = [frames(0, 96_000, &played)];
    let whole = Quantize {
        keep: false,
        ..sixteenths()
    };
    let mut fine = session(48_000, 32_761, &[]);
    let mut plainly = fine.clone();
    let (done, why) = fine.record_quantized(0, &take, LATCH, &whole, 1).unwrap();
    plainly.record_midi(0, &take, LATCH).unwrap();
    assert_eq!(done.notes, 1);
    assert!(why.unwrap().starts_with("1 of 1 notes stays as played"));
    assert_eq!(notes(&fine), notes(&plainly));
    assert!(heard(&fine)[0].0 < heard(&fine)[0].1);
    // Its start would pass the end, which is not to move.
    let take = [round(
        0,
        960,
        &[(100, [0x90, 60, 90]), (110, [0x80, 60, 0])],
    )];
    let mut doc = plain(&[]);
    let (_, why) = doc.record_quantized(0, &take, LATCH, &whole, 1).unwrap();
    assert!(why.unwrap().starts_with("1 of 1"));
    assert_eq!(notes(&doc), [(100, 110, 60, 90)]);
    // An older note is where the first one would go. The other one moves.
    let mut doc = plain(&[(10, &[0x90, 60, 1]), (270, &[0x80, 60, 0])]);
    let take = [round(0, 960, &played_apart())];
    let keep = Quantize {
        keep: true,
        ..sixteenths()
    };
    let (_, why) = doc.record_quantized(0, &take, LATCH, &keep, 1).unwrap();
    assert!(why.unwrap().starts_with("1 of 2 notes stays as played"));
    let want = [(10, 270, 60, 1), (280, 300, 60, 90), (360, 420, 62, 90)];
    assert_eq!(notes(&doc), want);
    // The next note takes back all that chance gave the first one.
    let played = [
        (0, [0x90, 60, 90]),
        (106, [0x80, 60, 0]),
        (107, [0x90, 60, 91]),
        (130, [0x80, 60, 0]),
    ];
    let take = [round(0, 960, &played)];
    let both = Quantize {
        ends: true,
        random: 100,
        ..sixteenths()
    };
    let mut doc = plain(&[]);
    let (_, why) = doc.record_quantized(0, &take, LATCH, &both, 96).unwrap();
    assert_eq!(notes(&doc)[0], (0, 106, 60, 90));
    assert_ne!(notes(&doc)[1], (107, 130, 60, 91));
    assert!(why.unwrap().starts_with("1 of 2 notes stays as played"));
    let take = [round(0, 960, &played_apart())];
    // What the settings leave out is nothing to tell.
    for quiet in [
        Quantize {
            strength: 0,
            ..keep
        },
        Quantize {
            exclude: Some(100),
            ..keep
        },
    ] {
        let mut doc = plain(&[(10, &[0x90, 60, 1]), (270, &[0x80, 60, 0])]);
        let (_, why) = doc.record_quantized(0, &take, LATCH, &quiet, 1).unwrap();
        assert_eq!(why, None);
        assert_eq!(notes(&doc)[1..], [(280, 300, 60, 90), (390, 450, 62, 90)]);
    }
}
/// Input Quantize is Quantize for the notes that were played, whatever else is
/// on the track, and a take is written in any case.
#[test]
fn any_take_can_be_quantized() {
    let seeds: u64 = std::env::var("TAKE_SEEDS").map_or(3_000, |n| n.parse().unwrap());
    let (mut moved, mut some) = (0, 0);
    for seed in 0..seeds {
        let mut dice = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bd1;
        let mut roll = |n: u64| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            dice % n
        };
        let mut old = Vec::<(u64, Vec<u8>)>::new();
        for _ in 0..roll(8) {
            let (at, key) = (roll(900), 60 + roll(3) as u8);
            old.push((at, vec![0x90, key, 1]));
            old.push((at + 1 + roll(200), vec![0x80, key, 0]));
        }
        old.sort_by_key(|e| e.0);
        let old = old.iter().map(|(t, b)| (*t, &b[..])).collect::<Vec<_>>();
        let mut take = Vec::new();
        for _ in 0..1 + roll(3) {
            let mut at = 0;
            let mut played = Vec::new();
            for _ in 0..roll(12) {
                at += roll(120) as i64;
                let (key, on) = (60 + roll(3) as u8, roll(2) as u8);
                played.push(match roll(5) {
                    0 => (at, [0xb0, 64, 127 * on]),
                    _ => (at, [0x80 | on << 4, key, 70 * on]),
                });
            }
            take.push(round(0, 960, &played));
        }
        let how = [Overdub::Replace, LATCH, NEXT][roll(3) as usize];
        let ppq = [480, 32_760][roll(2) as usize];
        let old = old.iter().map(|(at, e)| (*at, &**e)).collect::<Vec<_>>();
        let mut plainly = session(48_000, ppq, &old);
        let mut doc = plainly.clone();
        let one = plainly.record_midi(0, &take, how).unwrap();
        let mut to = sixteenths();
        (to.strength, to.random) = (roll(101) as u8, roll(101) as u8);
        (to.ends, to.keep) = (roll(2) == 0, roll(2) == 0);
        let (two, why) = doc.record_quantized(0, &take, how, &to, seed).unwrap();
        assert_eq!(one, two, "{seed}");
        some += u64::from(why.is_some());
        let sound = |doc: &Session| {
            let all = heard(doc).into_iter().filter(|n| n.0 < n.1 && n.2 == 70);
            all.count()
        };
        assert!(sound(&doc) >= sound(&plainly), "{seed}");
        moved += u64::from(doc != plainly);
        // Every note is there, and those of old did not move.
        let struck = |doc: &Session, own: bool| {
            let all = notes(doc).into_iter().filter(|n| (n.3 == 70) == own);
            let all = all.map(|n| (if own { 0 } else { n.0 }, n.2));
            let mut all = all.collect::<Vec<_>>();
            all.sort();
            all
        };
        for own in [false, true] {
            assert_eq!(struck(&doc, own), struck(&plainly, own), "{seed}");
        }
        assert_eq!(rest(&doc), rest(&plainly), "{seed}");
    }
    assert!(
        moved > seeds / 2 && some > seeds / 100,
        "{moved} {some} of {seeds}"
    );
}

#[test]
fn a_note_that_cannot_begin_earlier_is_counted() {
    let played = [(0, [0x90, 60, 90]), (40, [0x80, 60, 0])];
    let take = [round(0, 960, &played)];
    let ends = Quantize {
        starts: false,
        ends: true,
        keep: true,
        ..sixteenths()
    };
    let mut doc = plain(&[]);
    let (_, why) = doc.record_quantized(0, &take, LATCH, &ends, 1).unwrap();
    assert_eq!(notes(&doc), [(0, 40, 60, 90)]);
    assert!(why.unwrap().starts_with("1 of 1 note"));
    // One that can go a part of the way does, and settings that leave the
    // note alone are nothing to tell.
    let played = [(10, [0x90, 60, 90]), (50, [0x80, 60, 0])];
    let mut doc = plain(&[]);
    let part = [round(0, 960, &played)];
    let (_, why) = doc.record_quantized(0, &part, LATCH, &ends, 1).unwrap();
    assert_eq!(notes(&doc), [(0, 40, 60, 90)]);
    assert!(why.is_none(), "{why:?}");
    for quiet in [
        Quantize {
            strength: 0,
            ..ends
        },
        Quantize {
            exclude: Some(100),
            ..ends
        },
    ] {
        let mut doc = plain(&[]);
        let (_, why) = doc.record_quantized(0, &take, LATCH, &quiet, 1).unwrap();
        assert!(why.is_none(), "{why:?}");
    }
}
#[test]
fn a_pass_that_merges_can_replace_a_part() {
    let of = |doc: &Session| {
        let all = notes(doc).into_iter().map(|n| (n.0, n.2));
        all.collect::<Vec<_>>()
    };
    let on = |at, key| [(at, [0x90, key, 9]), (at + 50, [0x80, key, 0])];
    let mut doc = plain(&[]);
    let old = [on(100, 60), on(500, 60), on(900, 60)].concat();
    let old = round(0, 1200, &old);
    doc.record_midi(0, &[old], Overdub::Replace).unwrap();
    let mut new = round(0, 1200, &[on(200, 72), on(520, 72)].concat());
    let part = (400 * T) as u64..(800 * T) as u64;
    for (gone, how, left) in [
        (
            vec![],
            LATCH,
            vec![(100, 60), (200, 72), (500, 60), (520, 72), (900, 60)],
        ),
        (
            vec![part.clone()],
            LATCH,
            vec![(100, 60), (200, 72), (520, 72), (900, 60)],
        ),
        (vec![part], Overdub::Replace, vec![(200, 72), (520, 72)]),
    ] {
        let mut doc = doc.clone();
        new.gone = gone;
        doc.record_midi(0, std::slice::from_ref(&new), how).unwrap();
        assert_eq!(of(&doc), left);
    }
}
/// What a kind of controller has at a tick.
fn value(doc: &Session, status: u8, number: Option<u8>, tick: u64) -> Option<u8> {
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    let all = events.iter().take_while(|e| e.tick <= tick);
    let own = |e: &&Event| e.status == status && number.is_none_or(|n| e.data[0] == n);
    all.filter(own).last().and_then(|e| e.data.last().copied())
}
#[test]
fn a_pedal_that_was_played_outlasts_a_part_that_is_replaced() {
    let old: &[(u64, &[u8])] = &[
        (100, &[0xb0, 7, 90]),
        (100, &[0xc0, 5]),
        (500, &[0xb0, 64, 127]),
        (1500, &[0xb0, 7, 80]),
        (1500, &[0xc0, 6]),
        (3500, &[0xb0, 64, 0]),
    ];
    for how in [LATCH, NEXT] {
        // It is replaced up to 2000, and all is played by then.
        let mut doc = plain(old);
        let mut take = round(0, 4000, &[(250, [0xb0, 64, 127]), (1000, [0xb0, 64, 0])]);
        let part = 0..(2000 * T) as u64;
        take.gone = vec![part];
        doc.record_midi(0, &[take], how).unwrap();
        let pedal = |tick| value(&doc, 0xb0, Some(64), tick);
        assert_eq!(pedal(600), Some(127));
        assert!(
            [1000, 2000, 3000, 3499, 4000]
                .iter()
                .all(|&t| pedal(t) == Some(0))
        );
        // What nobody touched is back behind that part.
        assert_eq!(value(&doc, 0xb0, Some(7), 2000), Some(80));
        assert_eq!(value(&doc, 0xc0, None, 2000), Some(6));

        // A program and a volume of the take count on.
        let mut doc = plain(old);
        let new = [(1200, [0xc0, 9, 0]), (1200, [0xb0, 7, 11])];
        let mut take = round(0, 4000, &new);
        let part = (1000 * T) as u64..(2000 * T) as u64;
        take.gone = vec![part];
        doc.record_midi(0, &[take], how).unwrap();
        for tick in [1200, 2000, 3999] {
            assert_eq!(value(&doc, 0xb0, Some(7), tick), Some(11));
            assert_eq!(value(&doc, 0xc0, None, tick), Some(9));
        }
        // The pedal of the track was up in that part only.
        assert_eq!(value(&doc, 0xb0, Some(64), 999), Some(127));
        assert_eq!(value(&doc, 0xb0, Some(64), 1500), Some(0));
        assert_eq!(value(&doc, 0xb0, Some(64), 2000), Some(127));
        if how == LATCH {
            assert_eq!(value(&doc, 0xc0, None, 4000), Some(6));
            assert_eq!(value(&doc, 0xb0, Some(7), 4000), Some(80));
        }
    }
}
#[test]
fn a_wheel_follows_the_rules_in_every_part_of_a_pass() {
    let mut dice = 7u64;
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for seed in 0..3000 {
        let mut some = |most: u64, off: u64| {
            let mut all = (0..roll(most))
                .map(|_| roll(20) * 10 + off)
                .collect::<Vec<_>>();
            all.sort();
            all.dedup();
            all.into_iter()
                .map(|t| (t, roll(4) as u8 * 30))
                .collect::<Vec<_>>()
        };
        // Nothing comes at the tick of something else.
        let (old, new) = (some(6, 3), some(5, 6));
        let mut edges = some(5, 0).iter().map(|x| x.0).collect::<Vec<_>>();
        edges.truncate(edges.len() / 2 * 2);
        let gone = edges.chunks(2).map(|e| e[0]..e[1]).collect::<Vec<_>>();
        let bytes = old
            .iter()
            .map(|x| (x.0, [0xb0, 1, x.1]))
            .collect::<Vec<_>>();
        let bytes = bytes.iter().map(|x| (x.0, &x.1[..])).collect::<Vec<_>>();
        let start = plain(&bytes);
        let played = new.iter().map(|x| (x.0 as i64, [0xb0, 1, x.1]));
        let mut take = round(0, 200, &played.collect::<Vec<_>>());
        take.gone = gone
            .iter()
            .map(|g| g.start * T as u64..g.end * T as u64)
            .collect();
        for how in [LATCH, NEXT] {
            let mut doc = start.clone();
            doc.record_midi(0, &[take.clone()], how).unwrap();
            let last = |all: &[(u64, u8)], t: u64| all.iter().rfind(|x| x.0 <= t).map(|x| x.1);
            let (mut now, was) = (0, |t| last(&old, t).unwrap_or(0));
            for tick in 0..=203 {
                let mine = last(&new, tick);
                let inside = gone.iter().any(|g| g.contains(&tick));
                if tick >= 200 {
                    now = was(tick);
                } else if let Some(mine) = mine.filter(|_| how == LATCH) {
                    now = mine;
                } else if let Some(x) = new.iter().find(|x| x.0 == tick) {
                    now = x.1;
                } else if gone.iter().any(|g| g.start == tick) {
                    now = mine.unwrap_or(0);
                } else if gone.iter().any(|g| g.end == tick) {
                    now = mine.unwrap_or(was(tick));
                } else if let Some(x) = old.iter().find(|x| x.0 == tick && !inside) {
                    now = x.1;
                }
                let told = value(&doc, 0xb0, Some(1), tick).unwrap_or(0);
                assert_eq!(told, now, "{seed} {how:?} {tick} {old:?} {new:?} {gone:?}");
            }
        }
    }
}
#[test]
fn a_controller_after_a_note_stays_behind_it_where_a_part_begins_or_ends() {
    // Both come at the first tick of the part, or at the first behind it.
    for (at, there) in [(400, 100), (800, 60)] {
        let mut doc = plain(&[(10, &[0xb0, 7, 100]), (500, &[0xb0, 7, 60])]);
        let new = [
            (at, [0x90, 60, 90]),
            (at, [0xb0, 7, 0]),
            (at + 50, [0x80, 60, 0]),
        ];
        let mut take = round(0, 1200, &new);
        let part = (400 * T) as u64..(800 * T) as u64;
        take.gone = vec![part];
        doc.record_midi(0, &[take], NEXT).unwrap();
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        let on = events
            .iter()
            .position(|e| e.status == 0x90 && e.data[1] != 0)
            .unwrap();
        let volume = |e: &&Event| e.status == 0xb0 && e.data[0] == 7;
        let before = events[..on].iter().rfind(volume).unwrap();
        assert_eq!(before.data[1], there);
        assert_eq!(value(&doc, 0xb0, Some(7), at as u64), Some(0));
        assert_eq!(value(&doc, 0xb0, Some(7), 1100), Some(0));
    }
}
#[test]
fn a_pedal_pressed_where_a_part_begins_holds_the_note_let_go_there() {
    let doc = plain(&[(100, &[0xb0, 64, 127]), (1100, &[0xb0, 64, 0])]);
    let new = [
        (300, [0x90, 60, 90]),
        (400, [0xb0, 64, 127]),
        (400, [0x80, 60, 0]),
        (600, [0xb0, 64, 0]),
    ];
    let mut take = round(200, 1200, &new);
    let part = (400 * T) as u64..(800 * T) as u64;
    take.gone = vec![part];
    for how in [LATCH, NEXT] {
        let mut doc = doc.clone();
        doc.record_midi(0, &[take.clone()], how).unwrap();
        let t = T as u64;
        assert_eq!(heard(&doc), [(300 * t, 600 * t, 90)], "{how:?}");
    }
}
#[test]
fn what_is_played_in_a_replaced_part_sounds_as_in_a_replaced_pass() {
    let mut dice = 11u64;
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for seed in 0..3000 {
        // Few ticks, so that much comes at one of them.
        let (from, to) = (100, 160);
        let old = (0..roll(8))
            .map(|_| {
                (
                    roll(30) * 10,
                    [0xb0, [64, 66, 7][roll(3) as usize], roll(2) as u8 * 127],
                )
            })
            .collect::<BTreeMap<_, _>>();
        let old = old.iter().map(|x| (*x.0, &x.1[..])).collect::<Vec<_>>();
        let mut at = (0..roll(12) + 2)
            .map(|_| from + roll(6) * 10)
            .collect::<Vec<_>>();
        at.sort();
        let (mut down, mut new) = ([false; 3], vec![]);
        // The key can be down already when the part begins.
        if roll(2) == 0 {
            down[0] = true;
            new.push((from as i64 - 5, [0x90, 60, 100]));
        }
        for t in at {
            let n = roll(3) as usize;
            down[n] = !down[n];
            new.push((
                t as i64,
                match (n, down[n]) {
                    (0, true) => [0x90, 60, 1 + seed as u8 % 99],
                    (0, false) => [0x80, 60, 0],
                    (n, on) => [0xb0, [64, 66][n - 1], on as u8 * 127],
                },
            ));
        }
        // All is let go before the part ends.
        for (n, bytes) in [[0x80, 60, 0], [0xb0, 64, 0], [0xb0, 66, 0]]
            .iter()
            .enumerate()
        {
            if down[n] {
                new.push((to - 5, *bytes));
            }
        }
        let start = plain(&old);
        let mut alone = start.clone();
        let own = round(from as i64, to, &new);
        alone.record_midi(0, &[own], Overdub::Replace).unwrap();
        for how in [LATCH, NEXT] {
            let mut doc = start.clone();
            let mut take = round(0, 250, &new);
            let part = (from * T as u64)..(to as u64 * T as u64);
            take.gone = vec![part];
            doc.record_midi(0, &[take], how).unwrap();
            let (mut all, mut alone) = (heard(&doc), heard(&alone));
            // Recorded alone, a note that is held begins with the pass. One
            // that ends there gets the least length.
            let from = from * T as u64;
            if all.iter().any(|n| n.2 == 100 && n.1 <= from) {
                assert!(alone.contains(&(from, from + T as u64, 100)));
                all.retain(|n| n.2 != 100);
                alone.retain(|n| n.2 != 100);
            }
            all.iter_mut().for_each(|n| n.0 = n.0.max(from));
            assert_eq!(all, alone, "{seed} {how:?} {old:?} {new:?}");
        }
    }
}
#[test]
fn a_pedal_that_waits_for_a_short_note_counts_where_it_comes_to_lie() {
    let doc = plain(&[(100, &[0xb0, 64, 0])]);
    let mut take = round(200, 1200, &[(600, [0xb0, 64, 0])]);
    let short = [
        (19_950, [0x90, 60, 90]),
        (19_960, [0x80, 60, 0]),
        (19_970, [0xb0, 64, 127]),
    ];
    let short = short.map(|(frame, bytes)| Struck { frame, bytes });
    take.played.splice(0..0, short);
    let part = (400 * T) as u64..(800 * T) as u64;
    take.gone = vec![part];
    for how in [LATCH, NEXT] {
        let mut doc = doc.clone();
        doc.record_midi(0, &[take.clone()], how).unwrap();
        assert_eq!(heard(&doc), [(19_950, 20_000, 90)], "{how:?}");
    }
}
/// The same take without a part: nothing behind an edge lies ahead of its tick.
fn behind(take: &Round, edge: u64) -> Round {
    let mut take = take.clone();
    let (edge, tick) = (edge as i64, edge.next_multiple_of(T as u64) as i64);
    let late = take.played.iter_mut().filter(|x| x.frame >= edge);
    late.for_each(|x| x.frame = x.frame.max(tick));
    take
}
#[test]
fn a_part_that_begins_among_short_notes_changes_none_of_them() {
    let mut dice = 13u64;
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for seed in 0..3000 {
        // Before the take all pedals are up. In the part they can be down. One
        // ahead of the part would be the next event that ends a latched value.
        let mut old = BTreeMap::from([(0, [0xb0, 64, 0]), (1, [0xb0, 66, 0])]);
        for _ in 0..roll(4) {
            let pedal = [64, 66][roll(2) as usize];
            old.insert(101 + roll(60), [0xb0, pedal, roll(2) as u8 * 127]);
        }
        let old = old.iter().map(|x| (*x.0, &x.1[..])).collect::<Vec<_>>();
        // Within a few ticks around where the part begins, and in it.
        let mut at = (0..roll(14) + 2)
            .map(|_| match roll(4) {
                0 => 5000 + roll(2000) as i64,
                _ => 4850 + roll(300) as i64,
            })
            .collect::<Vec<_>>();
        at.sort();
        let (mut down, mut played) = ([false; 4], vec![]);
        let bytes = |n: usize, on: bool| match (n, on) {
            (0 | 1, true) => [0x90, 60 + n as u8, 90],
            (0 | 1, false) => [0x80, 60 + n as u8, 0],
            _ => [0xb0, [64, 66][n - 2], on as u8 * 127],
        };
        for frame in at {
            let n = roll(4) as usize;
            down[n] = !down[n];
            let bytes = bytes(n, down[n]);
            played.push(Struck { frame, bytes });
        }
        for n in (0..4).filter(|n| down[*n]) {
            let bytes = bytes(n, false);
            played.push(Struck { frame: 7500, bytes });
        }
        // It can begin between two ticks.
        let edge = [5000, 4960 + roll(80)][roll(2) as usize];
        let mut take = round(50, 250, &[]);
        take.played = played;
        for how in [LATCH, NEXT] {
            let mut alone = plain(&[]);
            alone.record_midi(0, &[behind(&take, edge)], how).unwrap();
            let mut doc = plain(&old);
            let mut take = take.clone();
            let part = edge..8000;
            take.gone = vec![part];
            doc.record_midi(0, &[take.clone()], how).unwrap();
            assert_eq!(
                heard(&doc),
                heard(&alone),
                "{seed} {how:?} {edge} {old:?} {:?}",
                take.played
            );
        }
    }
}
#[test]
fn a_short_note_stops_where_a_part_ends_whatever_the_track_brings_back() {
    let doc = plain(&[
        (100, &[0xb0, 64, 0]),
        (500, &[0xb0, 64, 127]),
        (1100, &[0xb0, 64, 0]),
    ]);
    let played = [
        (35_000, [0x90, 61, 1]),
        (39_950, [0x90, 60, 2]),
        (39_960, [0x80, 60, 0]),
        (39_970, [0xb0, 64, 127]),
        (40_000, [0x90, 62, 3]),
        (40_000, [0xb0, 66, 127]),
        (40_000, [0x80, 61, 0]),
        (45_000, [0xb0, 64, 0]),
        (45_000, [0xb0, 66, 0]),
        (46_000, [0x80, 62, 0]),
    ];
    let mut take = round(200, 1200, &[]);
    take.played = played
        .map(|(frame, bytes)| Struck { frame, bytes })
        .to_vec();
    let part = (400 * T) as u64..(800 * T) as u64;
    take.gone = vec![part];
    for how in [LATCH, NEXT] {
        let mut doc = doc.clone();
        doc.record_midi(0, &[take.clone()], how).unwrap();
        assert!(heard(&doc).contains(&(39_950, 40_000, 2)), "{how:?}");
    }
}
#[test]
fn what_is_let_go_in_a_part_ends_there_whatever_the_track_brings_back() {
    let mut dice = 17u64;
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for seed in 0..3000 {
        // The track has pedals down in the part, which count behind it.
        let mut old = BTreeMap::from([(0, [0xb0, 64, 0]), (1, [0xb0, 66, 0])]);
        for _ in 0..roll(4) {
            let pedal = [64, 66][roll(2) as usize];
            old.insert(100 + roll(60), [0xb0, pedal, roll(2) as u8 * 127]);
        }
        let old = old.iter().map(|x| (*x.0, &x.1[..])).collect::<Vec<_>>();
        // It can end between two ticks.
        let edge = [8000, 7960 + roll(80)][roll(2) as usize];
        let end = edge.div_ceil(T as u64) * T as u64;
        let mut at = (0..roll(16) + 2)
            .map(|_| match roll(4) {
                0 => 6000 + roll(2000) as i64,
                _ => 7850 + roll(300) as i64,
            })
            .collect::<Vec<_>>();
        at.sort();
        let (mut down, mut played) = ([None; 5], vec![]);
        // By its velocity, whether a note was let go in the part.
        let mut inside = [false; 128];
        let mut strikes = 0;
        for frame in at.into_iter().chain([9000; 5]) {
            let last = frame == 9000;
            let n = match last {
                true => down.iter().position(|d| d.is_some()).unwrap_or(0),
                false => roll(5) as usize,
            };
            if last && down[n].is_none() {
                break;
            }
            let on = down[n].is_none();
            let bytes = match (n, down[n].take()) {
                (0..3, None) => {
                    strikes += 1;
                    down[n] = Some(strikes);
                    [0x90, 60 + n as u8, strikes]
                }
                (0..3, Some(velocity)) => {
                    inside[usize::from(velocity)] = frame < edge as i64;
                    [0x80, 60 + n as u8, 0]
                }
                _ => {
                    down[n] = on.then_some(0);
                    [0xb0, [64, 66][n - 3], on as u8 * 127]
                }
            };
            played.push(Struck { frame, bytes });
        }
        let mut take = round(50, 250, &[]);
        take.played = played;
        for how in [LATCH, NEXT] {
            let mut alone = plain(&[]);
            alone.record_midi(0, &[behind(&take, edge)], how).unwrap();
            let mut doc = plain(&old);
            let mut take = take.clone();
            let part = 5000..edge;
            take.gone = vec![part];
            doc.record_midi(0, &[take.clone()], how).unwrap();
            let all = heard(&doc);
            for note in heard(&alone) {
                let ends = inside[usize::from(note.2)] && note.1 <= end;
                let told = format!("{seed} {how:?} {note:?} {all:?} {old:?} {:?}", take.played);
                assert!(!ends || all.contains(&note), "{told}");
            }
        }
    }
}
/// The program and the volume that each strike sounds with, by its velocity.
fn sounds(doc: &Session) -> BTreeMap<u8, (u8, u8)> {
    let (mut now, mut all) = ((0, 0), BTreeMap::new());
    for e in doc.tracks[0].midi.as_ref().unwrap().events.iter() {
        match e.status {
            0xc0 => now.0 = e.data[0],
            0xb0 if e.data[0] == 7 => now.1 = e.data[1],
            0x90 if e.data[1] > 0 => assert!(all.insert(e.data[1], now).is_none()),
            _ => {}
        }
    }
    all
}
#[test]
fn a_strike_ahead_of_an_edge_keeps_its_sound_beside_a_note_of_its_key() {
    let doc = plain(&[
        (100, &[0xc0, 5]),
        (100, &[0xb0, 7, 100]),
        (500, &[0xb0, 7, 20]),
        (800, &[0x90, 60, 1]),
        (850, &[0x80, 60, 0]),
    ]);
    // Without the program only the volume that comes back is in the way.
    for program in [true, false] {
        let mut take = round(200, 1200, &[]);
        let played = [
            (39_980, [0x90, 60, 90]),
            (39_990, [0xc0, 9, 0]),
            (45_000, [0x80, 60, 0]),
        ];
        let played = played.into_iter().filter(|x| program || x.1[0] != 0xc0);
        take.played = played
            .map(|(frame, bytes)| Struck { frame, bytes })
            .collect();
        let part = (400 * T) as u64..(800 * T) as u64;
        take.gone = vec![part];
        for how in [LATCH, NEXT] {
            let mut doc = doc.clone();
            doc.record_midi(0, &[take.clone()], how).unwrap();
            assert_eq!(sounds(&doc)[&90], (5, 100), "{how:?}");
            assert_eq!(heard(&doc).len(), 2);
        }
    }
}
#[test]
fn strikes_around_the_edges_of_a_part_keep_their_sounds() {
    let mut dice = 19u64;
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for seed in 0..3000 {
        // Many frames to a tick, or more ticks than frames.
        let ppq = [480, 32_767][roll(2) as usize];
        let tick = |frame: u64| frame * u64::from(ppq) / 24_000;
        let edge = 40_000 + roll(80) - 40;
        let wide = [4, 100][roll(2) as usize];
        // The volume in the part comes back behind it.
        let mut old = vec![
            (0, vec![0xc0, 5]),
            (0, vec![0xb0, 7, 100]),
            (tick(25_000), vec![0xb0, 7, 20]),
        ];
        let mut from = tick(edge) + 1;
        for velocity in 1..=roll(3) as u8 {
            let to = from + 1 + roll(tick(200));
            old.push((from, vec![0x90, 60, velocity]));
            old.push((to, vec![0x80, 60, 0]));
            from = to + roll(2);
        }
        let old = old.iter().map(|x| (x.0, &x.1[..])).collect::<Vec<_>>();
        let mut at = (0..roll(8) + 1)
            .map(|_| (edge + roll(wide) - wide / 2) as i64)
            .collect::<Vec<_>>();
        at.sort();
        let (mut played, mut meant, mut program) = (vec![], BTreeMap::new(), 5);
        for (i, frame) in at.into_iter().enumerate() {
            let own = 10 + i as u8;
            let bytes = match roll(3) {
                0 => {
                    program = own;
                    [0xc0, own, 0]
                }
                1 => [0x80, 60, 0],
                _ => {
                    let volume = [100, 20][usize::from(frame >= edge as i64)];
                    meant.insert(own, (program, volume));
                    [0x90, 60, own]
                }
            };
            played.push(Struck { frame, bytes });
        }
        for how in [LATCH, NEXT] {
            let mut doc = session(48_000, ppq, &old);
            let mut take = round(200, 1200, &[]);
            take.played = played.clone();
            let part = 20_000..edge;
            take.gone = vec![part];
            doc.record_midi(0, &[take], how).unwrap();
            let mut now = sounds(&doc);
            now.retain(|velocity, _| *velocity >= 10);
            assert_eq!(now, meant, "{seed} {how:?} {ppq} {edge} {old:?} {played:?}");
        }
    }
}
#[test]
fn a_strike_stays_ahead_of_an_edge_at_a_faster_tempo() {
    // From tick 16000 on there are several ticks to a frame.
    let old: [(u64, &[u8]); 4] = [
        (0, &[0xb0, 7, 100]),
        (10_000, &[0xb0, 7, 20]),
        (16_001, &[0x90, 60, 1]),
        (16_100, &[0x80, 60, 0]),
    ];
    let mut doc = session(48_000, 9600, &old);
    let midi = doc.tracks[0].midi.as_mut().unwrap();
    let tempo = Event {
        tick: 16_000,
        status: 0xff,
        meta: Some(0x51),
        data: 60_000u32.to_be_bytes()[1..].to_vec(),
        was: None,
    };
    let at = midi.events.partition_point(|e| e.tick < tempo.tick);
    Arc::make_mut(&mut midi.events).insert(at, tempo);
    let mut take = round(200, 1200, &[]);
    let played = [(39_999, [0x90, 60, 90]), (45_000, [0x80, 60, 0])];
    take.played = played
        .map(|(frame, bytes)| Struck { frame, bytes })
        .to_vec();
    let part = 20_000..40_000;
    take.gone = vec![part];
    for how in [LATCH, NEXT] {
        let mut doc = doc.clone();
        doc.record_midi(0, &[take.clone()], how).unwrap();
        assert_eq!(sounds(&doc)[&90].1, 100, "{how:?}");
        assert_eq!(heard(&doc).len(), 2);
    }
}
#[test]
fn a_chord_keeps_one_sound_beside_a_note_of_the_track() {
    // One key of the chord is also struck in the track, ahead of a program.
    let doc = plain(&[
        (100, &[0xc0, 5]),
        (500, &[0xc0, 7]),
        (800, &[0x90, 60, 1]),
        (800, &[0xc0, 9]),
        (1000, &[0x80, 60, 0]),
    ]);
    let mut take = round(200, 1200, &[]);
    let played = [
        (39_970, [0x90, 60, 90]),
        (39_970, [0x90, 61, 91]),
        (45_000, [0x80, 60, 0]),
        (45_000, [0x80, 61, 0]),
    ];
    take.played = played
        .map(|(frame, bytes)| Struck { frame, bytes })
        .to_vec();
    // Without a part it lies a tick ahead of the program.
    let part = 20_000..39_960;
    for (parts, meant) in [(vec![], 7), (vec![part], 9)] {
        take.gone = parts;
        for how in [LATCH, NEXT] {
            let mut doc = doc.clone();
            doc.record_midi(0, &[take.clone()], how).unwrap();
            let all = sounds(&doc);
            assert_eq!((all[&90].0, all[&91].0), (meant, meant), "{how:?}");
        }
    }
}
#[test]
fn a_strike_ahead_of_an_edge_is_heard_beside_a_silent_note() {
    let doc = plain(&[
        (100, &[0xc0, 5]),
        (800, &[0xc0, 9]),
        (800, &[0x90, 60, 1]),
        (800, &[0x80, 60, 0]),
    ]);
    let mut take = round(200, 1200, &[]);
    let played = [(39_980, [0x90, 60, 90]), (45_000, [0x80, 60, 0])];
    take.played = played
        .map(|(frame, bytes)| Struck { frame, bytes })
        .to_vec();
    let part = 20_000..40_000;
    take.gone = vec![part];
    for how in [LATCH, NEXT] {
        let mut doc = doc.clone();
        doc.record_midi(0, &[take.clone()], how).unwrap();
        assert_eq!(sounds(&doc)[&90].0, 5, "{how:?}");
        let own = heard(&doc).into_iter().find(|x| x.2 == 90).unwrap();
        assert!(own.0 < own.1, "{how:?}");
    }
}
#[test]
fn chords_keep_one_sound_and_are_heard_among_any_events() {
    let mut dice = 23u64;
    let mut roll = |n: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % n
    };
    for seed in 0..3000 {
        let ppq = [480, 32_767][roll(2) as usize];
        let ticks = 40_000 * u64::from(ppq) / 24_000;
        // Notes of one key, silent ones too, programs and pedals around one tick.
        let (mut at, mut own) = (ticks - 6, 0);
        let mut old = vec![(0, vec![0xc0, 1])];
        for program in 2..roll(16) as u8 {
            at += roll(3);
            let velocity = 20 + program;
            match roll(5) {
                0 => old.push((at, vec![0xc0, program])),
                1 => {
                    old.push((at, vec![0x90, 60, velocity]));
                    old.push((at, vec![0x80, 60, 0]));
                }
                2 => old.push((at, vec![0xb0, 64, 127 * roll(2) as u8])),
                3 => old.push((at, vec![0xb0, 66, 127 * roll(2) as u8])),
                _ if own == 0 => {
                    old.push((at, vec![0x90, 60, velocity]));
                    own = 1;
                }
                _ => {
                    old.push((at, vec![0x80, 60, 0]));
                    own = 0;
                }
            }
        }
        if own == 1 {
            old.push((at + roll(2000), vec![0x80, 60, 0]));
        }
        // Otherwise the end of the track would silence what a pedal holds.
        old.push((at + 2000, vec![0xb0, 64, 0]));
        let old = old.iter().map(|x| (x.0, &x.1[..])).collect::<Vec<_>>();
        let mut frames = (0..roll(4) + 1)
            .map(|_| 39_700 + 50 * roll(12) as i64 + roll(50) as i64)
            .collect::<Vec<_>>();
        frames.sort();
        let mut played = vec![];
        for (i, frame) in frames.iter().enumerate() {
            for key in [60, 61] {
                let bytes = [0x90, key, 10 + 2 * i as u8 + key - 60];
                played.push(Struck {
                    frame: *frame,
                    bytes,
                });
            }
            for key in [60, 61] {
                let bytes = [0x80, key, 0];
                let frame = frame + roll(40) as i64;
                played.push(Struck { frame, bytes });
            }
        }
        let edge = 39_900 + roll(200);
        let (ahead, behind) = (20_000..edge, edge..50_000);
        let parts = [vec![], vec![ahead], vec![behind]];
        let before = programs(&session(48_000, ppq, &old)).1;
        let was = heard(&session(48_000, ppq, &old));
        for how in [LATCH, NEXT] {
            for gone in parts.iter().cloned() {
                let mut doc = session(48_000, ppq, &old);
                let mut take = round(200, 1200, &[]);
                (take.played, take.gone) = (played.clone(), gone);
                doc.record_midi(0, &[take.clone()], how).unwrap();
                let (all, track) = programs(&doc);
                let told = || format!("{seed} {how:?} {ppq} {old:?} {take:?} {all:?}");
                assert_eq!(all.len(), 2 * frames.len(), "{}", told());
                for (i, _) in frames.iter().enumerate() {
                    let n = 10 + 2 * i as u8;
                    assert_eq!(all[&n], all[&(n + 1)], "{}", told());
                }
                let long = heard(&doc).into_iter().filter(|x| x.0 < x.1);
                let (track_long, long): (Vec<_>, Vec<_>) = long.partition(|x| x.2 >= 20);
                assert_eq!(long.len(), 2 * frames.len(), "{}", told());
                // What is heard of the track was heard, and keeps its program.
                for (.., n) in track_long {
                    assert_eq!(track[&n], before[&n], "{n} {}", told());
                    assert!(was.iter().any(|x| x.2 == n && x.0 < x.1), "{n} {}", told());
                }
            }
        }
    }
}
/// The programs that new strikes and those of the track sound with, by their
/// velocity. Those of the track begin at 20.
fn programs(doc: &Session) -> (BTreeMap<u8, u8>, BTreeMap<u8, u8>) {
    let (mut now, mut new, mut old) = (0, BTreeMap::new(), BTreeMap::new());
    for e in doc.tracks[0].midi.as_ref().unwrap().events.iter() {
        let n = e.data.get(1).copied().unwrap_or(0);
        match e.status {
            0xc0 => now = e.data[0],
            0x90 if n >= 20 => assert!(old.insert(n, now).is_none()),
            0x90 if n >= 10 => assert!(new.insert(n, now).is_none()),
            _ => {}
        }
    }
    (new, old)
}
#[test]
fn a_pedal_behind_a_silent_note_does_not_make_it_sound() {
    let doc = plain(&[
        (100, &[0xc0, 5]),
        (800, &[0xc0, 9]),
        (800, &[0x90, 60, 1]),
        (800, &[0x80, 60, 0]),
        (800, &[0xb0, 64, 127]),
        (1100, &[0xb0, 64, 0]),
    ]);
    for stop in [39_990, 41_000] {
        let mut take = round(200, 1200, &[]);
        let played = [(39_980, [0x90, 60, 90]), (stop, [0x80, 60, 0])];
        take.played = played
            .map(|(frame, bytes)| Struck { frame, bytes })
            .to_vec();
        let part = 20_000..40_000;
        take.gone = vec![part];
        for how in [LATCH, NEXT] {
            let mut doc = doc.clone();
            doc.record_midi(0, &[take.clone()], how).unwrap();
            assert_eq!(sounds(&doc)[&90].0, 5, "{how:?}");
            // The pedal goes down while the new note, a tick or more, sounds.
            let mut all = heard(&doc);
            all.sort_by_key(|x| x.2);
            assert_eq!(all, [(40_000, 40_000, 1), (40_000, 55_000, 90)], "{how:?}");
        }
    }
}
#[test]
fn a_silent_note_that_a_pedal_holds_keeps_its_program() {
    for (foot, held) in [(64, true), (66, false)] {
        let doc = plain(&[
            (100, &[0xc0, 5]),
            (700, &[0xb0, foot, 127]),
            (800, &[0xc0, 9]),
            (800, &[0x90, 60, 1]),
            (800, &[0x80, 60, 0]),
            (1100, &[0xb0, foot, 0]),
        ]);
        let mut take = round(200, 1200, &[]);
        let played = [(39_980, [0x90, 60, 90]), (41_000, [0x80, 60, 0])];
        take.played = played
            .map(|(frame, bytes)| Struck { frame, bytes })
            .to_vec();
        let part = 20_000..40_000;
        take.gone = vec![part];
        for how in [LATCH, NEXT] {
            let mut doc = doc.clone();
            doc.record_midi(0, &[take.clone()], how).unwrap();
            let old = heard(&doc).into_iter().find(|x| x.2 == 1).unwrap();
            assert_eq!(sounds(&doc)[&90].0, 5, "{foot} {how:?}");
            // The middle pedal was down before that key, so it holds nothing.
            assert_eq!(old.0 < old.1, held, "{foot} {how:?} {old:?}");
            assert!(!held || sounds(&doc)[&1].0 == 9, "{foot} {how:?}");
        }
    }
}
#[test]
fn a_silent_note_stays_silent_when_the_pedal_goes_up_and_down_at_once() {
    let doc = plain(&[
        (100, &[0xc0, 5]),
        (800, &[0xc0, 9]),
        (800, &[0xb0, 64, 127]),
        (800, &[0x90, 60, 1]),
        (800, &[0x80, 60, 0]),
        (800, &[0xb0, 64, 0]),
        (800, &[0xb0, 64, 127]),
        (1100, &[0xb0, 64, 0]),
    ]);
    for how in [LATCH, NEXT] {
        let mut take = round(200, 1200, &[]);
        let played = [(39_980, [0x90, 60, 90]), (41_000, [0x80, 60, 0])];
        take.played = played
            .map(|(frame, bytes)| Struck { frame, bytes })
            .to_vec();
        let part = 20_000..40_000;
        take.gone = vec![part];
        let mut doc = doc.clone();
        doc.record_midi(0, &[take], how).unwrap();
        let mut all = heard(&doc);
        all.sort_by_key(|x| x.2);
        assert_eq!(all, [(40_000, 40_000, 1), (40_000, 55_000, 90)], "{how:?}");
    }
}
#[test]
fn releases_of_the_track_stay_with_their_notes_beside_a_new_strike() {
    let doc = plain(&[
        (300, &[0x90, 60, 2]),
        (800, &[0xc0, 9]),
        (800, &[0x80, 60, 32]),
        (800, &[0x90, 60, 1]),
        (800, &[0x80, 60, 99]),
    ]);
    for how in [LATCH, NEXT] {
        let mut take = round(200, 1200, &[]);
        let played = [(39_980, [0x90, 60, 90]), (45_000, [0x80, 60, 7])];
        take.played = played
            .map(|(frame, bytes)| Struck { frame, bytes })
            .to_vec();
        let part = 20_000..40_000;
        take.gone = vec![part];
        let mut doc = doc.clone();
        doc.record_midi(0, &[take], how).unwrap();
        // The first end of a key is that of its first note.
        let (mut open, mut ends) = (std::collections::VecDeque::new(), BTreeMap::new());
        for e in doc.tracks[0].midi.as_ref().unwrap().events.iter() {
            match e.status {
                0x90 => open.push_back(e.data[1]),
                0x80 => drop(ends.insert(open.pop_front().unwrap(), (e.tick, e.data[1]))),
                _ => {}
            }
        }
        let own = ends.remove(&90).unwrap();
        assert_eq!(own, (900, 7), "{how:?} {ends:?}");
        assert_eq!(ends[&1], (800, 99), "{how:?} {ends:?}");
        assert!(ends.get(&2).is_none_or(|x| x.1 == 32), "{how:?} {ends:?}");
    }
}
