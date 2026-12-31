//! Restore and Flatten Performance, through the public session API.
use brotools_engine::{
    Clip, Clips, Duration, Length, Level, Lines, Notes, Performed, Pitch, Quantize, Session, Shape,
    Track, Velocity,
    midi::{Event, MidiTrack, NoteEdit, Score},
};
use std::{collections::BTreeSet, sync::Arc};

const ALL: Performed = Performed {
    timing: true,
    duration: true,
    velocity: true,
    pitch: true,
};
const NONE: Performed = Performed {
    timing: false,
    duration: false,
    velocity: false,
    pitch: false,
};
fn event(tick: u64, status: u8, data: &[u8]) -> Event {
    Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    }
}
/// Two clips on a track, and notes as start, stop, key and velocity.
fn session(notes: &[(u64, u64, u8, u8)]) -> Session {
    let mut audio = Track::auxiliary("Audio".into());
    audio.routing.auxiliary = false;
    let clip = |start| Clip {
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
    audio.clips = vec![clip(11_000), clip(37_000)];
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, "Keys");
    let events = Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    let mut all = vec![];
    for &(start, stop, key, velocity) in notes {
        all.push((1, event(start, 0x90, &[key, velocity])));
        all.push((0, event(stop, 0x80, &[key, 64])));
    }
    all.sort_by_key(|(rank, e)| (e.tick, *rank));
    // Room behind the notes, so that the end of the track stays.
    end.tick = 100_000;
    events.extend(all.into_iter().map(|a| a.1));
    events.push(end);
    keys.midi = Some(midi);
    Session {
        version: 1,
        sample_rate: 48_000,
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
fn all(doc: &Session) -> Notes {
    doc.notes_in(&BTreeSet::from([1]), 0..u64::MAX).unwrap()
}
fn notes(doc: &Session) -> Vec<(u64, u64, u8, u8)> {
    let score = Score::compile(doc).unwrap();
    let events = &doc.tracks[1].midi.as_ref().unwrap().events;
    let tick = |i: usize| events[i].tick;
    let all = score.notes[1].iter();
    all.map(|n| (tick(n.on), tick(n.off.unwrap()), n.key, n.velocity))
        .collect()
}
fn eighths() -> Quantize {
    Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines: Lines {
            note: 8,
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
fn velocity(on: u8) -> Velocity {
    Velocity {
        on: true,
        off: true,
        how: Level::Set(on),
        limit: None,
        random: 0,
    }
}
fn duration(ticks: u64) -> Duration {
    Duration {
        how: Length::Set(ticks),
        limit: None,
        random: 0,
    }
}
/// One of the commands, by number.
fn change(doc: &mut Session, what: u64, seed: u64) {
    let own = all(doc);
    let mut to = eighths();
    (to.strength, to.random) = ((seed % 101) as u8, (seed / 101 % 101) as u8);
    let _ = match what {
        0 => doc.quantize_notes(&own, &to, seed),
        1 => doc.change_velocity(&own, velocity(1 + (seed % 127) as u8), seed),
        2 => doc.change_duration(&own, duration(1 + seed % 900), seed),
        _ => doc.transpose_notes(&own, Pitch::By((seed % 25) as i16 - 12)),
    };
}
#[test]
fn whatever_the_commands_did_comes_back() {
    let mut state = 3_u64;
    let mut roll = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695);
        (state >> 33) % n
    };
    for _ in 0..500 {
        let mut played = vec![];
        for key in [50, 61, 72] {
            let mut at = 0;
            for _ in 0..6 {
                let start = at + 1 + roll(300);
                at = start + 1 + roll(400);
                played.push((start, at, key, 1 + roll(127) as u8));
            }
        }
        let first = session(&played);
        let mut doc = first.clone();
        for _ in 0..1 + roll(6) {
            change(&mut doc, roll(4), roll(1 << 20));
            // The file keeps it.
            let text = serde_json::to_string(&doc).unwrap();
            assert_eq!(serde_json::from_str::<Session>(&text).unwrap(), doc);
        }
        doc.restore_notes(&all(&doc), ALL).unwrap();
        let mut now = notes(&doc);
        let mut was = notes(&first);
        now.sort_unstable();
        was.sort_unstable();
        assert_eq!(now, was);
        // Nothing is left to restore, and release velocities are back too.
        let events = |doc: &Session| {
            let events = doc.tracks[1].midi.as_ref().unwrap().events.iter();
            let mut events = events
                .map(|e| (e.tick, e.data.clone(), e.was.clone()))
                .collect::<Vec<_>>();
            events.sort_by_key(|e| (e.0, e.1.clone()));
            events
        };
        assert_eq!(events(&doc), events(&first));
    }
}
#[test]
fn each_attribute_comes_back_alone() {
    let mut doc = session(&[(250, 300, 60, 90)]);
    let own = all(&doc);
    doc.quantize_notes(&own, &eighths(), 1).unwrap();
    doc.change_duration(&all(&doc), duration(200), 1).unwrap();
    doc.change_velocity(&all(&doc), velocity(40), 1).unwrap();
    doc.transpose_notes(&all(&doc), Pitch::By(5)).unwrap();
    assert_eq!(notes(&doc), [(240, 340, 65, 40)]);
    let with = |what: Performed| {
        let mut doc = doc.clone();
        doc.restore_notes(&all(&doc), what).unwrap();
        notes(&doc)
    };
    // Without the duration the end stays, and without the timing the start.
    let what = |f: fn(&mut Performed)| {
        let mut what = NONE;
        f(&mut what);
        what
    };
    assert_eq!(with(what(|w| w.timing = true)), [(250, 340, 65, 40)]);
    assert_eq!(with(what(|w| w.duration = true)), [(240, 290, 65, 40)]);
    assert_eq!(with(what(|w| w.velocity = true)), [(240, 340, 65, 90)]);
    assert_eq!(with(what(|w| w.pitch = true)), [(240, 340, 60, 40)]);
    assert_eq!(with(ALL), [(250, 300, 60, 90)]);
    assert!(doc.clone().restore_notes(&all(&doc), NONE).is_err());
    // What is flattened stays, and the rest still comes back.
    doc.flatten_notes(&all(&doc), what(|w| w.pitch = true))
        .unwrap();
    assert_eq!(notes(&doc), [(240, 340, 65, 40)]);
    doc.restore_notes(&all(&doc), ALL).unwrap();
    assert_eq!(notes(&doc), [(250, 300, 65, 90)]);
}
#[test]
fn moves_by_hand_stay() {
    let mut doc = session(&[(250, 300, 60, 90)]);
    doc.quantize_notes(&all(&doc), &eighths(), 1).unwrap();
    let edit = |tick, length, key, velocity| NoteEdit {
        tick,
        length,
        channel: 0,
        key,
        velocity,
    };
    let on = |doc: &Session| all(doc).first().unwrap().1;
    // A beat later and a third higher, ten ticks off the line as before.
    let at = on(&doc);
    doc.edit_note(1, Some(at), Some(edit(720, 50, 64, 90)))
        .unwrap();
    let moved = doc.clone();
    doc.restore_notes(&all(&doc), ALL).unwrap();
    assert_eq!(notes(&doc), [(730, 780, 64, 90)]);
    // An end and a velocity by hand come back, a trimmed start does not.
    let mut doc = moved.clone();
    let at = on(&doc);
    doc.edit_note(1, Some(at), Some(edit(720, 200, 64, 30)))
        .unwrap();
    doc.restore_notes(&all(&doc), ALL).unwrap();
    assert_eq!(notes(&doc), [(730, 780, 64, 90)]);
    let mut doc = moved;
    let at = on(&doc);
    doc.edit_note(1, Some(at), Some(edit(740, 30, 64, 90)))
        .unwrap();
    doc.restore_notes(&all(&doc), ALL).unwrap();
    assert_eq!(notes(&doc), [(750, 780, 64, 90)]);
}
#[test]
fn clips_go_back_by_what_quantize_did() {
    let mut doc = session(&[]);
    let clips = Clips::from([(0, 0), (0, 1)]);
    let first = doc.clone();
    let starts = |doc: &Session| {
        let all = doc.tracks[0].clips.iter().map(|c| c.start);
        all.collect::<Vec<_>>()
    };
    doc.quantize_audio(&clips, &eighths(), 1).unwrap();
    assert_eq!(starts(&doc), [12_000, 36_000]);
    let text = serde_json::to_string(&doc).unwrap();
    assert_eq!(serde_json::from_str::<Session>(&text).unwrap(), doc);
    let mut back = doc.clone();
    back.restore_audio(&clips).unwrap();
    assert_eq!(back, first);
    // A nudge stays.
    doc.nudge_clips(&Clips::from([(0, 0)]), 500).unwrap();
    let mut back = doc.clone();
    back.restore_audio(&clips).unwrap();
    assert_eq!(starts(&back), [11_500, 37_000]);
    doc.flatten_audio(&clips).unwrap();
    let flat = doc.clone();
    doc.restore_audio(&clips).unwrap();
    assert_eq!(doc, flat);
}
#[test]
fn an_unchanged_file_does_not_mention_it() {
    let doc = session(&[(250, 300, 60, 90)]);
    let text = serde_json::to_string(&doc).unwrap();
    assert!(!text.contains("\"was\"") && !text.contains("\"moved\""));
    // Only the start of a note can have been played otherwise.
    let bad = text.replacen(
        "\"data\":[60,64]",
        "\"data\":[60,64],\"was\":{\"key\":1}",
        1,
    );
    assert_ne!(bad, text);
    let doc = serde_json::from_str::<Session>(&bad).unwrap();
    assert!(Score::compile(&doc).is_err());
}
#[test]
fn a_note_that_ends_too_early_is_refused() {
    let mut doc = session(&[(250, 300, 60, 90), (1_000, 1_100, 62, 90)]);
    let own = all(&doc);
    doc.quantize_notes(&own, &eighths(), 0).unwrap();
    assert_eq!(notes(&doc)[0], (240, 290, 60, 90));
    let on = all(&doc).first().unwrap().1;
    let new = NoteEdit {
        channel: 0,
        key: 60,
        velocity: 90,
        tick: 240,
        length: 5,
    };
    doc.edit_note(1, Some(on), Some(new)).unwrap();
    let before = doc.clone();
    let timing = Performed {
        timing: true,
        ..NONE
    };
    let own = all(&doc);
    let said = doc.restore_notes(&own, timing).unwrap_err().to_string();
    assert!(said.contains("Restore the duration too"), "{said}");
    assert_eq!(doc, before);
    doc.restore_notes(&own, ALL).unwrap();
    assert_eq!(notes(&doc)[0], (250, 300, 60, 90));
}
#[test]
fn quantize_to_grid_comes_back_after_a_nudge() {
    let mut doc = session(&[]);
    let clips = Clips::from([(0, 0), (0, 1)]);
    doc.quantize_clips(&clips, brotools_engine::midi::Grid::Quarter)
        .unwrap();
    let starts = |d: &Session| {
        d.tracks[0]
            .clips
            .iter()
            .map(|c| c.start)
            .collect::<Vec<_>>()
    };
    assert_eq!(starts(&doc), [0, 48_000]);
    doc.nudge_clips(&Clips::from([(0, 0)]), 500).unwrap();
    doc.restore_audio(&clips).unwrap();
    assert_eq!(starts(&doc), [11_500, 37_000]);
}
#[test]
fn a_release_changed_by_hand_comes_back() {
    use brotools_engine::Release;
    let mut doc = session(&[(0, 100, 60, 90)]);
    let same = NoteEdit {
        channel: 0,
        key: 60,
        velocity: 90,
        tick: 0,
        length: 100,
    };
    let first = doc.clone();
    let release = |d: &Session| {
        let m = d.tracks[1].midi.as_ref().unwrap();
        m.release(2).map(|r| (r.off, r.velocity))
    };
    let end = |off, velocity| Some(Release { off, velocity });
    doc.edit_released(1, &[((Some(1), Some(same)), end(true, 20))])
        .unwrap();
    assert_eq!(release(&doc), Some((true, 20)));
    let back = doc.clone();
    // Changed back by hand, nothing is left to remember.
    doc.edit_released(1, &[((Some(1), Some(same)), end(true, 64))])
        .unwrap();
    assert_eq!(doc, first);
    // A note on that ends the note has no velocity to hold the old one.
    let mut doc = back;
    doc.edit_released(1, &[((Some(1), Some(same)), end(false, 0))])
        .unwrap();
    assert_eq!(release(&doc), Some((false, 0)));
    let own = all(&doc);
    doc.restore_notes(&own, ALL).unwrap();
    assert_eq!(release(&doc), Some((true, 64)));
    assert_eq!(doc, first);
}
#[test]
fn a_note_without_a_length_is_not_given_one() {
    let mut doc = session(&[(1_000, 1_100, 62, 90)]);
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    events.insert(1, event(100, 0x90, &[60, 90]));
    events.insert(2, event(100, 0x80, &[60, 64]));
    let own = all(&doc);
    assert_eq!(own.len(), 2);
    let before = doc.clone();
    assert!(doc.change_duration(&own, duration(120), 0).is_err());
    assert_eq!(doc, before);
    // The others go on as ever, and velocity does not make it longer.
    let one = own.iter().skip(1).copied().collect();
    doc.change_duration(&one, duration(120), 0).unwrap();
    let own = all(&doc);
    doc.change_velocity(&own, velocity(40), 0).unwrap();
    let own = all(&doc);
    doc.restore_notes(&own, ALL).unwrap();
    assert_eq!(doc, before);
}
#[test]
fn timing_alone_gives_a_silent_note_no_length() {
    // Played late and played early, each beside a note that could go back.
    for tick in [250, 230] {
        let mut doc = session(&[(1_010, 1_100, 62, 90)]);
        let midi = doc.tracks[1].midi.as_mut().unwrap();
        let events = Arc::make_mut(&mut midi.events);
        events.insert(1, event(tick, 0x90, &[60, 90]));
        events.insert(2, event(tick, 0x80, &[60, 64]));
        let played = doc.clone();
        let own = all(&doc);
        assert_eq!(own.len(), 2);
        doc.quantize_notes(&own, &eighths(), 0).unwrap();
        let ticks = |doc: &Session| {
            let events = &doc.tracks[1].midi.as_ref().unwrap().events;
            let own = events.iter().filter(|e| e.data.first() == Some(&60));
            own.map(|e| e.tick).collect::<Vec<_>>()
        };
        assert_eq!(ticks(&doc), [240, 240]);
        let before = doc.clone();
        let timing = Performed {
            timing: true,
            ..NONE
        };
        let own = all(&doc);
        let said = doc.restore_notes(&own, timing).unwrap_err().to_string();
        assert!(said.contains("Restore the duration too"), "{said}");
        assert_eq!(doc, before);
        // Neither velocity alone nor everything at once is in the way.
        let loud = Performed {
            velocity: true,
            ..NONE
        };
        doc.restore_notes(&own, loud).unwrap();
        assert_eq!(ticks(&doc), [240, 240]);
        let own = all(&doc);
        doc.restore_notes(&own, ALL).unwrap();
        assert_eq!(doc, played);
        // One that was never moved is not in the way of the others.
        doc.restore_notes(&all(&doc), timing).unwrap();
        assert_eq!(doc, played);
    }
}
