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
