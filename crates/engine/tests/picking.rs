//! Notes picked by what they are and split to tracks, through the public API.
use brotools_engine::{
    Criteria, Notes, Pick, Session, Split, Track,
    midi::{Event, MidiTrack, Score},
    plugins::Insert,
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
/// Start, stop, key and velocity, on a track with a program and a pedal.
fn track(name: &str, notes: &[(u64, u64, u8, u8)]) -> Track {
    let mut keys = Track::auxiliary(name.into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, name);
    let events = Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    let mut all = vec![
        (1, event(0, 0xc0, &[5])),
        (1, event(10, 0xb0, &[64, 127])),
        (1, event(900, 0xb0, &[64, 0])),
    ];
    for &(start, stop, key, velocity) in notes {
        all.push((2, event(start, 0x90, &[key, velocity])));
        all.push((0, event(stop, 0x80, &[key, 64])));
    }
    all.sort_by_key(|(rank, e)| (e.tick, *rank));
    end.tick = all.last().unwrap().1.tick;
    events.extend(all.into_iter().map(|a| a.1));
    events.push(end);
    keys.midi = Some(midi);
    keys
}
fn session(tracks: Vec<Track>) -> Session {
    Session {
        version: 1,
        sample_rate: 48_000,
        locations: vec![],
        minimum_frames: None,
        tracks,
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
/// Two chords, the second played loosely, and a late note in bar two.
const SONG: [(u64, u64, u8, u8); 6] = [
    (0, 200, 60, 40),
    (0, 200, 64, 80),
    (480, 600, 48, 90),
    (490, 960, 55, 100),
    (496, 960, 67, 110),
    (2_160, 2_400, 60, 127),
];
fn all(doc: &Session) -> Notes {
    let every = (0..doc.tracks.len()).collect::<BTreeSet<_>>();
    doc.notes_in(&every, 0..u64::MAX).unwrap()
}
fn keys(doc: &Session, track: usize) -> Vec<(u64, u8)> {
    let score = Score::compile(doc).unwrap();
    let events = &doc.tracks[track].midi.as_ref().unwrap().events;
    let notes = score.notes[track].iter();
    notes.map(|n| (events[n.on].tick, n.key)).collect()
}
fn picked(by: Criteria) -> Vec<(u64, u8)> {
    let doc = session(vec![track("Keys", &SONG)]);
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    let notes = doc.pick_notes(&all(&doc), &by).unwrap();
    notes
        .iter()
        .map(|n| (events[n.1].tick, events[n.1].data[0]))
        .collect()
}
fn pick(pick: Pick) -> Criteria {
    Criteria {
        pick,
        ..Default::default()
    }
}
#[test]
fn notes_are_picked_by_pitch_and_chord() {
    assert_eq!(picked(pick(Pick::All)).len(), 6);
    assert_eq!(
        picked(pick(Pick::Between(60, 64))),
        [(0, 60), (0, 64), (2_160, 60)]
    );
    assert_eq!(
        picked(pick(Pick::Top(1))),
        [(0, 64), (496, 67), (2_160, 60)]
    );
    let low = [(0, 60), (0, 64), (480, 48), (490, 55), (2_160, 60)];
    assert_eq!(picked(pick(Pick::Bottom(2))), low);
}
#[test]
fn the_other_criteria_narrow_it_down() {
    let by = Criteria {
        velocity: Some((80, 100)),
        ..Default::default()
    };
    assert_eq!(picked(by), [(0, 64), (480, 48), (490, 55)]);
    // 120 ticks of this session are 240 of the counter.
    let by = Criteria {
        duration: Some((240, 400)),
        ..Default::default()
    };
    assert_eq!(picked(by), [(0, 60), (0, 64), (480, 48)]);
    // The second half of the first beat, in any bar.
    let by = Criteria {
        position: Some(((1, 480), (1, 959))),
        ..Default::default()
    };
    assert_eq!(picked(by), [(2_160, 60)]);
    let by = Criteria {
        pick: Pick::Top(1),
        velocity: Some((1, 100)),
        ..Default::default()
    };
    assert_eq!(picked(by), [(0, 64)], "the chord counts first");
    let doc = session(vec![track("Keys", &SONG)]);
    let wrong = pick(Pick::Between(64, 60));
    assert!(doc.pick_notes(&all(&doc), &wrong).is_err());
    assert!(
        doc.pick_notes(&Notes::from([(0, 0)]), &pick(Pick::All))
            .is_err()
    );
}
#[test]
fn each_pitch_gets_its_track() {
    let other = [(0, 100, 36, 90)];
    let mut doc = session(vec![track("Keys", &SONG), track("Drums", &other)]);
    let before = doc.clone();
    let how = Split {
        cut: true,
        pitches: true,
        controllers: false,
    };
    let some = doc
        .pick_notes(&all(&doc), &pick(Pick::Between(36, 60)))
        .unwrap();
    let new = doc.split_notes(&some, &how).unwrap();
    assert_eq!(new, BTreeSet::from([1, 2, 3, 5]));
    let names = doc
        .tracks
        .iter()
        .map(|t| t.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        ["Keys", "Keys C2", "Keys G2", "Keys C3", "Drums", "Drums C1"]
    );
    assert_eq!(keys(&doc, 0), [(0, 64), (496, 67)]);
    assert_eq!(keys(&doc, 3), [(0, 60), (2_160, 60)]);
    assert_eq!((keys(&doc, 4), keys(&doc, 5)), (vec![], vec![(0, 36)]));
    // The program goes along and the pedal stays.
    let has = |doc: &Session, t: usize, e: &Event| {
        doc.tracks[t].midi.as_ref().unwrap().events.contains(e)
    };
    let (program, pedal) = (event(0, 0xc0, &[5]), event(10, 0xb0, &[64, 127]));
    assert!(has(&doc, 1, &program) && !has(&doc, 1, &pedal));
    assert!(has(&doc, 0, &pedal));
    let text = serde_json::to_string(&doc).unwrap();
    assert_eq!(serde_json::from_str::<Session>(&text).unwrap(), doc);
    // One track for all, with the pedal, and the source as it was.
    let mut doc = before.clone();
    let how = Split {
        controllers: true,
        ..Default::default()
    };
    assert_eq!(
        doc.split_notes(&some, &how).unwrap(),
        BTreeSet::from([1, 3])
    );
    assert_eq!(doc.tracks[0], before.tracks[0]);
    assert_eq!(keys(&doc, 1).len(), 4);
    assert!(has(&doc, 1, &pedal));
}
#[test]
fn a_lone_track_of_a_simple_file_is_split() {
    for pitches in [false, true] {
        let keys = track("Keys", &[(0, 100, 60, 90), (200, 300, 62, 90)]);
        let mut doc = session(vec![keys]);
        doc.tracks[0].midi.as_mut().unwrap().format = 0;
        let all = doc.notes_in(&BTreeSet::from([0]), 0..u64::MAX).unwrap();
        let how = Split {
            pitches,
            ..Default::default()
        };
        let made = doc.split_notes(&all, &how).unwrap();
        assert_eq!(made.len(), if pitches { 2 } else { 1 });
        assert!(
            doc.tracks
                .iter()
                .all(|t| t.midi.as_ref().unwrap().format == 1)
        );
    }
}
#[test]
fn a_split_is_measured_by_what_it_leaves() {
    // Each of these notes sounds twice. As many copies of all of them would be
    // more than a session plays.
    let notes = (0..10_000_u64).map(|n| (n * 10, n * 10 + 9, 10 + (n % 110) as u8, 90));
    let mut own = track("Keys", &notes.collect::<Vec<_>>());
    let mut stack = Insert::new("notestack");
    stack.params.insert("note_2".into(), 1.);
    stack.params.insert("note_2_offset".into(), 1.);
    own.inserts.push(stack);
    let mut doc = session(vec![own]);
    let own = all(&doc);
    let how = Split {
        cut: true,
        pitches: true,
        ..Default::default()
    };
    let made = doc.split_notes(&own, &how).unwrap();
    assert_eq!(made.len(), 110);
    assert!(keys(&doc, 0).is_empty());
    let count = |t: usize| keys(&doc, t).len();
    assert_eq!(made.iter().map(|&t| count(t)).sum::<usize>(), 10_000);
}
#[test]
fn an_end_without_a_note_stays_on_its_track() {
    for stray in [event(700, 0x80, &[36, 0]), event(700, 0x90, &[36, 0])] {
        let mut doc = session(vec![track("Keys", &[(0, 100, 60, 90), (200, 300, 64, 90)])]);
        let events = &mut doc.tracks[0].midi.as_mut().unwrap().events;
        let events = Arc::make_mut(events);
        let at = events.iter().position(|e| e.tick > 700).unwrap();
        events.insert(at, stray.clone());
        let own = all(&doc);
        let how = Split {
            cut: true,
            pitches: true,
            controllers: true,
        };
        let made = doc.split_notes(&own, &how).unwrap();
        let has = |t: usize| doc.tracks[t].midi.as_ref().unwrap().events.contains(&stray);
        assert!(has(0));
        assert!(made.len() == 2 && made.iter().all(|&t| !has(t)));
        // The pedal went along.
        let pedal = |t: &usize| {
            let events = &doc.tracks[*t].midi.as_ref().unwrap().events;
            events.iter().filter(|e| e.status == 0xb0).count()
        };
        assert!(made.iter().all(|t| pedal(t) == 2));
    }
}
