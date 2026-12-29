//! What a keyboard played, written into tracks through the public API.
use brotools_engine::{
    Session, Song, Track,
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
    }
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
    doc.song = Some(Box::new(Song {
        start: (1000 * T) as u64,
        ppq: 480,
        events: vec![],
        spread: vec![],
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
        let long = u64::from(rate) * 2;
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
            let tick = dice.below(u64::from(ppq) * 4);
            (tick, bytes(&mut dice))
        });
        let mut old = old.by_ref().collect::<Vec<_>>();
        old.sort_by_key(|e| e.0);
        let old = old.iter().map(|e| (e.0, &e.1[..])).collect::<Vec<_>>();
        let mut doc = session(rate, ppq, &old);
        let how = [Overdub::Replace, LATCH, NEXT][dice.below(3) as usize];
        let start = dice.below(long);
        let mut take = Vec::new();
        for _ in 0..1 + dice.below(3) {
            let end = start + 1 + dice.below(long);
            let mut played = (0..dice.below(30)).map(|_| {
                let b = bytes(&mut dice);
                let frame = dice.below(end + 9_000) as i64 - 3_000;
                let bytes = [b[0], b[1], b.get(2).copied().unwrap_or(0)];
                Struck { frame, bytes }
            });
            let mut played = played.by_ref().collect::<Vec<_>>();
            played.sort_by_key(|m| m.frame);
            take.push(Round {
                range: start..end,
                played,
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
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        assert!(events.is_sorted_by_key(|e| e.tick), "seed {seed}");
        if how != Overdub::Replace {
            let count = |d: &Session| {
                let events = &d.tracks[0].midi.as_ref().unwrap().events;
                let on = |e: &&Event| e.status == 0x90 && e.data[1] > 0;
                events.iter().filter(on).count()
            };
            assert_eq!(count(&doc), count(&before) + done.notes, "seed {seed}");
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
