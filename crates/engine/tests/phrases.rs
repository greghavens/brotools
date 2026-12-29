//! Notes of a stretch of time through the public session API.
use brotools_engine::{
    Close, History, Moves, Paste, Phrase, Result, Session, Track,
    midi::{Event, MidiTrack, Score},
};
use std::collections::BTreeSet;

/// At 120 beats a minute and 480 ticks a beat, one tick is this many frames.
const TICK: u64 = 50;

fn event(tick: u64, status: u8, data: &[u8]) -> Event {
    Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    }
}
fn mark(tick: u64, meta: u8, data: &[u8]) -> Event {
    Event {
        meta: Some(meta),
        ..event(tick, 0xff, data)
    }
}
/// Notes as start, length and key.
fn track(notes: &[(u64, u64, u8)], more: &[Event]) -> Track {
    let mut events = more.to_vec();
    for &(start, length, key) in notes {
        events.push(event(start + length, 0x80, &[key, 7]));
        events.push(event(start, 0x90, &[key, 100]));
    }
    // Ends come ahead of starts.
    events.sort_by_key(|e| (e.tick, e.status >> 4 == 9));
    let last = events.last().map_or(0, |e| e.tick);
    events.push(mark(last, 0x2f, &[]));
    let mut track = Track::auxiliary("Keys".into());
    track.routing.auxiliary = false;
    track.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: events.into(),
    });
    track
}
fn session(tracks: Vec<Track>) -> Result<Session> {
    let mut doc = serde_json::from_str::<Session>(
        r#"{"version":1,"sample_rate":48000,"minimum_frames":480000,"tracks":[]}"#,
    )?;
    doc.tracks = tracks;
    Score::compile(&doc)?;
    Ok(doc)
}
/// Start, length and key of each note, in order.
fn notes(doc: &Session, track: usize) -> Vec<(u64, u64, u8)> {
    let score = Score::compile(doc).unwrap();
    let events = &doc.tracks[track].midi.as_ref().unwrap().events;
    let note = |n: &brotools_engine::midi::Note| {
        let (on, off) = (events[n.on].tick, events[n.off.unwrap()].tick);
        (on, off - on, n.key)
    };
    let mut all = score.notes[track].iter().map(note).collect::<Vec<_>>();
    all.sort_unstable();
    all
}
fn frames(from: u64, to: u64) -> std::ops::Range<u64> {
    from * TICK..to * TICK
}
fn one(i: usize) -> BTreeSet<usize> {
    BTreeSet::from([i])
}

const TUNE: [(u64, u64, u8); 4] = [(0, 300, 60), (240, 480, 64), (480, 240, 60), (960, 480, 67)];

#[test]
fn a_note_belongs_where_it_starts() -> Result<()> {
    let bend = event(500, 0xe0, &[1, 2]);
    let tempo = mark(600, 0x51, &[0x07, 0xa1, 0x20]);
    let doc = session(vec![track(&TUNE, &[bend, tempo.clone()])])?;
    let before = doc.clone();
    let taken = doc.copy_notes(0, frames(480, 960))?;
    assert!(!taken.is_empty() && taken.ticks == 480);
    let mut next = doc.clone();
    assert!(next.clear_notes(&one(0), frames(480, 960), Close::Leave)?);
    // The one from before still reaches into the range.
    assert_eq!(notes(&next, 0), [TUNE[0], TUNE[1], TUNE[3]]);
    let events = &next.tracks[0].midi.as_ref().unwrap().events;
    assert!(events.contains(&tempo) && !events.iter().any(|e| e.status == 0xe0));
    let mut history = History::default();
    history.record(before.clone());
    assert!(next.paste_phrase(0, 480 * TICK, &taken, Paste::Merge)?);
    assert_eq!(notes(&next, 0), TUNE);
    assert!(history.go(&mut next, 0) && next == before);
    Ok(())
}
#[test]
fn time_closes_and_opens_around_notes() -> Result<()> {
    let marker = mark(960, 6, b"Verse");
    let doc = session(vec![track(&TUNE, std::slice::from_ref(&marker))])?;
    let mut next = doc.clone();
    assert!(next.clear_notes(&one(0), frames(480, 960), Close::Gap)?);
    assert_eq!(
        notes(&next, 0),
        [(0, 300, 60), (240, 480, 64), (480, 480, 67)]
    );
    let events = &next.tracks[0].midi.as_ref().unwrap().events;
    assert!(events.contains(&marker));
    let mut next = doc.clone();
    assert!(next.open_notes(&one(0), frames(480, 960))?);
    let wanted = [
        (0, 300, 60),
        (240, 480, 64),
        (960, 240, 60),
        (1440, 480, 67),
    ];
    assert_eq!(notes(&next, 0), wanted);
    assert!(next.clear_notes(&one(0), frames(480, 960), Close::Gap)?);
    assert_eq!(notes(&next, 0)[2..], TUNE[2..]);
    Ok(())
}
#[test]
fn copies_replace_merge_and_fill() -> Result<()> {
    let doc = session(vec![
        track(&TUNE, &[]),
        track(&[(0, 100, 50), (700, 100, 50)], &[]),
    ])?;
    let bar = doc.copy_notes(1, frames(0, 240))?;
    let mut next = doc.clone();
    assert!(next.paste_notes(0, frames(480, 1080), &bar, Paste::Replace)?);
    let wanted = [
        TUNE[0],
        TUNE[1],
        (480, 100, 50),
        (720, 100, 50),
        (960, 100, 50),
    ];
    assert_eq!(notes(&next, 0), wanted);
    let mut next = doc.clone();
    assert!(next.paste_notes(0, frames(480, 720), &bar, Paste::Merge)?);
    assert_eq!(notes(&next, 0).len(), 5);
    assert_eq!(next.tracks[1], doc.tracks[1]);
    let none = doc.copy_notes(1, frames(200, 400))?;
    assert!(none.is_empty() && !next.paste_phrase(0, 0, &none, Paste::Merge)?);
    Ok(())
}
#[test]
fn a_note_inside_another_of_its_key_is_refused() -> Result<()> {
    let doc = session(vec![
        track(&[(0, 960, 60)], &[]),
        track(&[(0, 100, 60), (0, 700, 62)], &[]),
    ])?;
    let short = doc.copy_notes(1, frames(0, 240))?;
    let mut next = doc.clone();
    for how in [Paste::Merge, Paste::Replace] {
        let error = next.paste_phrase(0, 480 * TICK, &short, how).unwrap_err();
        assert!(error.to_string().contains("inside another"), "{error}");
        assert_eq!(next, doc);
    }
    // Side by side or overlapping they are both kept.
    assert!(next.paste_phrase(0, 900 * TICK, &short, Paste::Merge)?);
    assert_eq!(
        notes(&next, 0),
        [(0, 960, 60), (900, 100, 60), (900, 700, 62)]
    );
    Ok(())
}
#[test]
fn notes_part_where_they_are_cut() -> Result<()> {
    let mut doc = session(vec![track(&TUNE, &[])])?;
    assert!(doc.separate_notes(&one(0), &[480 * TICK, 1_200 * TICK])?);
    let wanted = [
        (0, 300, 60),
        (240, 240, 64),
        (480, 240, 60),
        (480, 240, 64),
        (960, 240, 67),
        (1200, 240, 67),
    ];
    assert_eq!(notes(&doc, 0), wanted);
    assert!(!doc.separate_notes(&one(0), &[480 * TICK])?);
    Ok(())
}
#[test]
fn refusals_leave_all_notes_alone() -> Result<()> {
    let mut doc = session(vec![track(&TUNE, &[])])?;
    let before = doc.clone();
    let taken = doc.copy_notes(0, frames(0, 480))?;
    let late = u64::MAX / 2;
    assert!(doc.paste_phrase(0, late, &taken, Paste::Merge).is_err());
    assert!(
        doc.clear_notes(&one(5), frames(0, 480), Close::Leave)
            .is_err()
    );
    assert!(doc.clear_notes(&one(0), 10..10, Close::Leave).is_err());
    assert_eq!(doc, before);
    Ok(())
}
/// Small numbers from a seed.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, most: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % most
    }
    fn tune(&mut self) -> Track {
        // Notes of one key follow each other, so all of them can be told apart.
        let mut all = Vec::new();
        for key in [60, 64, 67] {
            let mut at = self.roll(200);
            for _ in 0..self.roll(6) {
                let length = 1 + self.roll(300);
                all.push((at, length, key));
                at += length + self.roll(200);
            }
        }
        let wheel = (0..self.roll(5)).map(|n| event(self.roll(1_000), 0xb0, &[1, n as u8]));
        let wheel = wheel.collect::<Vec<_>>();
        track(&all, &wheel)
    }
}
/// Whether a note lies inside another of its key.
fn nested(all: &[(u64, u64, u8)]) -> bool {
    let inside = |a: &(u64, u64, u8), b: &(u64, u64, u8)| {
        a.2 == b.2 && a.0 <= b.0 && b.0 + b.1 <= a.0 + a.1 && a.0 + a.1 >= b.0
    };
    let mut pairs = all.iter().enumerate();
    pairs.any(|(i, a)| all.iter().enumerate().any(|(j, b)| i != j && inside(a, b)))
}
#[test]
fn every_edit_moves_only_what_it_should() -> Result<()> {
    let mut refused = 0;
    for seed in 0..1_500 {
        let mut dice = Dice(seed);
        let doc = session(vec![dice.tune(), dice.tune()])?;
        let from = dice.roll(1_000);
        let to = from + 1 + dice.roll(500);
        let (range, length) = (frames(from, to), to - from);
        let old = notes(&doc, 0);
        let kept = || old.iter().copied().filter(|n| !(from..to).contains(&n.0));
        let whole = |doc: &Session| -> Result<()> {
            let text = serde_json::to_vec(doc)?;
            assert_eq!(serde_json::from_slice::<Session>(&text)?, *doc);
            Ok(())
        };

        let mut next = doc.clone();
        next.clear_notes(&one(0), range.clone(), Close::Leave)?;
        assert_eq!(notes(&next, 0), kept().collect::<Vec<_>>(), "clear {seed}");
        whole(&next)?;

        let mut next = doc.clone();
        next.open_notes(&one(0), range.clone())?;
        let later = |n: (u64, u64, u8)| {
            if n.0 < from {
                n
            } else {
                (n.0 + length, n.1, n.2)
            }
        };
        let moved = old.iter().copied().map(later).collect::<Vec<_>>();
        assert_eq!(notes(&next, 0), moved, "open {seed}");
        whole(&next)?;

        let mut next = doc.clone();
        let near = |n: (u64, u64, u8)| (if n.0 < to { n.0 } else { n.0 - length }, n.1, n.2);
        let mut moved = kept().map(near).collect::<Vec<_>>();
        moved.sort_unstable();
        match next.clear_notes(&one(0), range.clone(), Close::Gap) {
            Ok(_) => assert_eq!(notes(&next, 0), moved, "close {seed}"),
            Err(_) => assert!(nested(&moved) && next == doc, "close {seed}"),
        }
        whole(&next)?;

        // Its own part put back changes nothing.
        let own = doc.copy_notes(0, range.clone())?;
        let mut next = doc.clone();
        assert!(
            !next.paste_notes(0, range.clone(), &own, Paste::Replace)?,
            "own {seed}"
        );
        assert_eq!(next, doc);

        let phrase: Phrase = doc.copy_notes(1, range.clone())?;
        for how in [Paste::Replace, Paste::Merge] {
            let mut next = doc.clone();
            let own = notes(&doc, 1);
            let own = own.into_iter().filter(|n| (from..to).contains(&n.0));
            let mut all = match how {
                Paste::Merge => old.clone(),
                _ => kept().collect(),
            };
            all.extend(own);
            all.sort_unstable();
            match next.paste_notes(0, range.clone(), &phrase, how) {
                Ok(_) => assert_eq!(notes(&next, 0), all, "paste {seed}"),
                Err(_) => {
                    refused += 1;
                    assert!(nested(&all) && next == doc, "paste {seed}");
                }
            }
            assert_eq!(next.tracks[1], doc.tracks[1]);
            whole(&next)?;
        }
    }
    // Most of them go through.
    assert!(refused < 1_000, "{refused}");
    Ok(())
}
#[test]
fn a_long_range_fills_at_once() -> Result<()> {
    let mut doc = session(vec![track(&[(0, 100, 60), (120, 100, 64)], &[])])?;
    let bar = doc.copy_notes(0, frames(0, 240))?;
    let begun = std::time::Instant::now();
    assert!(doc.paste_notes(0, frames(0, 240 * 50_000), &bar, Paste::Replace)?);
    assert_eq!(notes(&doc, 0).len(), 100_000);
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    Ok(())
}

#[test]
fn controllers_alone_are_copied_cleared_and_pasted() -> Result<()> {
    let more = [
        event(240, 0xb0, &[10, 20]),
        event(300, 0xb0, &[42, 5]),
        event(310, 0xb0, &[7, 90]),
        event(320, 0xe0, &[0, 80]),
        event(330, 0xc0, &[4]),
        event(1_000, 0xb0, &[10, 99]),
        event(1_010, 0xb0, &[7, 33]),
    ];
    let old = session(vec![track(&TUNE, &more), track(&TUNE, &[])])?;
    let mut doc = old.clone();
    let has = |doc: &Session, track: usize, e: &Event| {
        let events = &doc.tracks[track].midi.as_ref().unwrap().events;
        events.contains(e)
    };
    let range = frames(240, 480);
    let pan = doc.copy_controllers(0, range.clone(), Moves::Pan)?;
    assert!(!pan.is_empty());
    // The pan at the target goes, its volume and all notes stay.
    assert!(doc.paste_controllers(0, frames(960, 1_200), &pan)?);
    assert!(has(&doc, 0, &event(960, 0xb0, &[10, 20])));
    assert!(has(&doc, 0, &event(1_020, 0xb0, &[42, 5])));
    assert!(!has(&doc, 0, &more[5]) && has(&doc, 0, &more[6]));
    assert_eq!(notes(&doc, 0), TUNE);
    // Clearing pan leaves the rest, clearing all leaves the program.
    assert!(doc.clear_controllers(&one(0), range.clone(), Moves::Pan)?);
    let left = |doc: &Session| more[..5].iter().map(|e| has(doc, 0, e)).collect::<Vec<_>>();
    assert_eq!(left(&doc), [false, false, true, true, true]);
    assert!(doc.clear_controllers(&one(0), range.clone(), Moves::All)?);
    assert_eq!(left(&doc), [false, false, false, false, true]);
    assert_eq!(notes(&doc, 0), TUNE);
    // Nothing there is nothing to change.
    assert!(!doc.clear_controllers(&one(1), range, Moves::All)?);
    assert_eq!(doc.tracks[1], old.tracks[1]);
    Ok(())
}
#[test]
fn a_range_holds_what_plays_in_it() -> Result<()> {
    // Ticks 1, 3 and 5 play at frames 50, 150 and 250.
    let all = [(1, 1, 60), (3, 1, 60), (5, 1, 60)];
    let doc = session(vec![track(&all, &[])])?;
    let left = |range| -> Result<Vec<_>> {
        let mut next = doc.clone();
        next.clear_notes(&one(0), range, Close::Leave)?;
        Ok(notes(&next, 0))
    };
    assert_eq!(left(51..151)?, [all[0], all[2]]);
    assert_eq!(left(50..150)?, [all[1], all[2]]);
    assert_eq!(left(150..251)?, [all[0]]);
    assert_eq!(left(49..51)?, [all[1], all[2]]);
    Ok(())
}
#[test]
fn events_of_one_tick_keep_their_order() -> Result<()> {
    // The pedal goes down ahead of the release, so the note sounds on.
    let mut keys = track(&[], &[]);
    let events = vec![
        event(0, 0x90, &[60, 100]),
        event(100, 0xb0, &[64, 127]),
        event(100, 0x80, &[60, 0]),
        event(200, 0xb0, &[64, 0]),
        mark(200, 0x2f, &[]),
    ];
    keys.midi.as_mut().unwrap().events = events.clone().into();
    let mut doc = session(vec![keys, track(&[(100, 50, 60)], &[])])?;
    let before = doc.clone();
    let all = doc.copy_notes(0, frames(0, 201))?;
    assert!(!doc.paste_notes(0, frames(0, 201), &all, Paste::Replace)?);
    assert_eq!(doc, before);
    // A release still comes ahead of the next note there.
    assert!(doc.paste_phrase(1, 0, &all, Paste::Merge)?);
    assert_eq!(notes(&doc, 1), [(0, 100, 60), (100, 50, 60)]);
    let made = &doc.tracks[1].midi.as_ref().unwrap().events;
    assert_eq!(made[..3], events[..3]);
    // Cutting elsewhere moves nothing either.
    let mut doc = before.clone();
    assert!(doc.separate_notes(&one(0), &[50 * TICK])?);
    let made = &doc.tracks[0].midi.as_ref().unwrap().events;
    assert_eq!(made[3..], events[1..]);
    Ok(())
}
#[test]
fn a_paste_that_is_too_much_is_refused_at_once() -> Result<()> {
    let sysex = event(0, 0xf0, &[1; 60_000]);
    let doc = session(vec![
        track(&[], &[sysex]),
        track(&[(0, 90_000, 60)], &[]),
        track(&[], &[]),
        Track::auxiliary("Bus".into()),
    ])?;
    let mut next = doc.clone();
    let begun = std::time::Instant::now();
    let big = doc.copy_notes(0, frames(0, 1))?;
    assert!(
        next.paste_notes(2, frames(0, 900_000), &big, Paste::Merge)
            .is_err()
    );
    // Each copy goes on for long after the next one has begun.
    let long = doc.copy_notes(1, frames(0, 1))?;
    let error = next.paste_notes(2, frames(0, 80_000), &long, Paste::Merge);
    assert!(error.unwrap_err().to_string().contains("at once"));
    // There are no notes on a bus.
    assert!(next.paste_phrase(3, 0, &long, Paste::Merge).is_err());
    assert!(
        next.paste_notes(3, frames(0, 9), &long, Paste::Merge)
            .is_err()
    );
    assert_eq!(next, doc);
    assert!(next.paste_notes(2, frames(0, 900), &long, Paste::Merge)?);
    assert_eq!(notes(&next, 2).len(), 900);
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    Ok(())
}
#[test]
fn a_part_put_back_in_its_place_changes_nothing() -> Result<()> {
    let mut keys = track(&[], &[]);
    // Two notes end between pedals at one tick.
    let events = vec![
        event(0, 0x90, &[60, 100]),
        event(0, 0x90, &[62, 100]),
        event(100, 0xb0, &[64, 127]),
        event(100, 0x80, &[60, 0]),
        event(100, 0xb0, &[1, 5]),
        event(100, 0x80, &[62, 0]),
        event(100, 0xc0, &[8]),
        event(100, 0xb0, &[1, 6]),
        event(100, 0x90, &[64, 90]),
        event(150, 0x80, &[64, 0]),
        event(200, 0xb0, &[64, 0]),
        mark(200, 0x2f, &[]),
    ];
    keys.midi.as_mut().unwrap().events = events.into();
    let doc = session(vec![keys])?;
    for (from, to) in [(50, 201), (100, 101), (0, 100), (0, 101), (100, 300)] {
        let mut next = doc.clone();
        let own = next.copy_notes(0, frames(from, to))?;
        next.paste_notes(0, frames(from, to), &own, Paste::Replace)?;
        assert_eq!(next, doc, "{from} {to}");
        let own = next.copy_controllers(0, frames(from, to), Moves::All)?;
        next.paste_controllers(0, frames(from, to), &own)?;
        assert_eq!(next, doc, "controllers {from} {to}");
        let all = next.copy_notes(0, frames(from, to))?;
        next.paste_controllers(0, frames(from, to), &all)?;
        assert_eq!(next, doc, "mixed {from} {to}");
    }
    Ok(())
}
#[test]
fn notes_that_the_pedal_holds_count_too() -> Result<()> {
    let pedal = [event(0, 0xb0, &[64, 127]), event(200_000, 0xb0, &[64, 0])];
    let doc = session(vec![track(&[], &pedal), track(&[(1, 1, 60)], &[])])?;
    let short = doc.copy_notes(1, frames(0, 4))?;
    let mut next = doc.clone();
    let error = next.paste_notes(0, frames(0, 20_000), &short, Paste::Merge);
    assert!(error.unwrap_err().to_string().contains("at once"));
    assert!(next.paste_notes(0, frames(0, 2_000), &short, Paste::Merge)?);
    // Taking away the pedals that end them asks for as much.
    let notes = (0..3_000).map(|n| (n * 4 + 1, 1, 60)).collect::<Vec<_>>();
    let ups = (0..120).map(|n| event(n * 100 + 99, 0xb0, &[64, 0]));
    let downs = (0..120).map(|n| event(n * 100 + 100, 0xb0, &[64, 127]));
    let more = pedal
        .into_iter()
        .chain(ups)
        .chain(downs)
        .collect::<Vec<_>>();
    let mut doc = session(vec![track(&notes, &more)])?;
    let before = doc.clone();
    let error = doc.clear_controllers(&one(0), frames(50, 12_099), Moves::All);
    assert!(error.unwrap_err().to_string().contains("at once"));
    assert_eq!(doc, before);
    assert!(doc.clear_controllers(&one(0), frames(50, 500), Moves::All)?);
    Ok(())
}
#[test]
fn controllers_go_only_for_what_comes_in() -> Result<()> {
    let late = event(90, 0xb0, &[7, 40]);
    let own = [
        event(10, 0xb0, &[7, 100]),
        event(20, 0xb0, &[10, 3]),
        event(30, 0xc0, &[5]),
        event(35, 0xf0, &[1, 2, 0xf7]),
    ];
    let mixed = [
        event(1, 0xc0, &[9]),
        event(2, 0xf0, &[8, 0xf7]),
        event(3, 0xb0, &[10, 70]),
    ];
    let doc = session(vec![
        track(&[], &[late]),
        track(&[(5, 20, 60)], &own),
        track(&[(0, 9, 72)], &mixed),
    ])?;
    // The one copied controller does not fit in here.
    let mut next = doc.clone();
    let tail = doc.copy_controllers(0, frames(0, 100), Moves::All)?;
    assert!(!next.paste_controllers(1, frames(0, 50), &tail)?);
    assert_eq!(next, doc);
    // Of a mixed phrase only the controllers are taken.
    let all = doc.copy_notes(2, frames(0, 50))?;
    assert!(next.paste_controllers(1, frames(0, 50), &all)?);
    let events = &next.tracks[1].midi.as_ref().unwrap().events;
    assert!(
        [&own[0], &own[2], &own[3], &mixed[2]]
            .iter()
            .all(|e| events.contains(e))
    );
    assert!(
        ![&own[1], &mixed[0], &mixed[1]]
            .iter()
            .any(|e| events.contains(e))
    );
    assert_eq!(notes(&next, 1), [(5, 20, 60)]);
    Ok(())
}
#[test]
fn controllers_keep_their_time_at_another_tempo() -> Result<()> {
    // Half as fast from tick 960 on, where a tick is 100 frames.
    let more = [
        event(0, 0xb0, &[1, 10]),
        event(240, 0xb0, &[1, 20]),
        mark(960, 0x51, &[0x0f, 0x42, 0x40]),
        event(1_300, 0xb0, &[1, 99]),
    ];
    let mut doc = session(vec![track(&[], &more)])?;
    let at = |doc: &Session| {
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        let own = events.iter().filter(|e| e.status == 0xb0);
        own.map(|e| (e.tick, e.data[1])).collect::<Vec<_>>()
    };
    let own = doc.copy_controllers(0, frames(0, 480), Moves::All)?;
    assert!(doc.paste_controllers(0, 48_000..72_000, &own)?);
    // The one behind the end of the range is still there.
    let wanted = [(0, 10), (240, 20), (960, 10), (1_080, 20), (1_300, 99)];
    assert_eq!(at(&doc), wanted);
    assert!(doc.paste_controllers(0, 48_000..96_000, &own)?);
    let twice = [(1_200, 10), (1_320, 20)];
    assert_eq!(at(&doc), [&wanted[..4], &twice].concat());
    Ok(())
}
#[test]
fn controllers_that_meet_at_one_tick_keep_their_order() -> Result<()> {
    let more = [
        event(1, 0xc0, &[7]),
        event(1, 0xb0, &[64, 127]),
        event(2, 0xb0, &[64, 0]),
        mark(960, 0x51, &[0x0f, 0x42, 0x40]),
        event(961, 0xc0, &[7]),
    ];
    let mut doc = session(vec![track(&[], &more)])?;
    let own = doc.copy_controllers(0, 0..200, Moves::All)?;
    assert!(doc.paste_controllers(0, 48_040..48_240, &own)?);
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    let late = events.iter().filter(|e| e.tick >= 960 && e.status == 0xb0);
    let pedal = late.map(|e| (e.tick, e.data[1])).collect::<Vec<_>>();
    assert_eq!(pedal, [(961, 127), (961, 0)]);
    Ok(())
}
#[test]
fn a_controller_goes_to_the_nearest_tick() -> Result<()> {
    let more = [
        event(1, 0xb0, &[1, 10]),
        mark(960, 0x51, &[0x0f, 0x42, 0x40]),
    ];
    let doc = session(vec![track(&[], &more)])?;
    // One frame into the copy.
    let own = doc.copy_controllers(0, 49..249, Moves::All)?;
    for (at, tick) in [(48_000, 960), (48_040, 961), (48_060, 961), (48_105, 962)] {
        let mut next = doc.clone();
        assert!(next.paste_controllers(0, at..at + 200, &own)?);
        let events = &next.tracks[0].midi.as_ref().unwrap().events;
        assert!(events.contains(&event(tick, 0xb0, &[1, 10])), "{at}");
    }
    Ok(())
}
#[test]
fn a_pedal_from_a_later_tick_stays_behind_the_release() -> Result<()> {
    let more = [
        event(1, 0xb0, &[64, 0]),
        event(2, 0xb0, &[64, 127]),
        event(3, 0xb0, &[64, 0]),
        mark(960, 0x51, &[0x0f, 0x42, 0x40]),
    ];
    // A note ends right behind the first pedal, and one like it at 961.
    let mut keys = track(&[], &more);
    let midi = keys.midi.as_mut().unwrap();
    let mut events = midi.events.to_vec();
    events.insert(1, event(1, 0x80, &[60, 7]));
    events.insert(0, event(0, 0x90, &[60, 100]));
    let end = events.len() - 1;
    events.insert(end, event(961, 0x80, &[60, 7]));
    events.insert(end, event(900, 0x90, &[60, 100]));
    events.sort_by_key(|e| e.tick);
    let last = events.iter().position(|e| e.meta == Some(0x2f)).unwrap();
    let mut close = events.remove(last);
    close.tick = 961;
    events.push(close);
    midi.events = events.into();
    let mut doc = session(vec![keys])?;
    let stop = |d: &Session| Score::compile(d).unwrap().notes[0][1].stop;
    let before = stop(&doc);
    let own = doc.copy_controllers(0, 0..200, Moves::All)?;
    assert!(doc.paste_controllers(0, 48_040..48_240, &own)?);
    assert_eq!(stop(&doc), before);
    Ok(())
}
#[test]
fn ticks_that_play_together_stay_apart() -> Result<()> {
    // At 32,000 ticks a beat a frame at 48 kHz holds more than one of them.
    let more = [
        event(2, 0xb0, &[1, 5]),
        event(3, 0xb0, &[64, 127]),
        event(4, 0xb0, &[64, 0]),
        event(5, 0xb0, &[64, 127]),
        event(90_000, 0xb0, &[64, 0]),
    ];
    let mut keys = track(&[(0, 2, 60), (3, 40, 62)], &more);
    keys.midi.as_mut().unwrap().ppq = 32_000;
    let doc = session(vec![keys])?;
    for range in [0..80_000, 1..70_000, 2..9, 3..4, 0..3] {
        let mut next = doc.clone();
        let own = next.copy_controllers(0, range.clone(), Moves::All)?;
        next.paste_controllers(0, range.clone(), &own)?;
        assert_eq!(next, doc, "{range:?}");
    }
    Ok(())
}
#[test]
fn shifted_controllers_never_change_places() -> Result<()> {
    // Sustain goes down and up in one frame at 0.6 frames a tick.
    let tempo = mark(0, 0x51, &[0x06, 0x1a, 0x80]);
    let more = [
        tempo,
        event(3, 0xb0, &[64, 127]),
        event(4, 0xb0, &[64, 0]),
        event(90_000, 0xb0, &[64, 0]),
    ];
    let mut keys = track(&[(10, 14, 60)], &more);
    keys.midi.as_mut().unwrap().ppq = 32_000;
    let mut doc = session(vec![keys])?;
    let stop = |d: &Session| Score::compile(d).unwrap().notes[0][0].stop;
    let before = stop(&doc);
    let own = doc.copy_controllers(0, 1..3, Moves::All)?;
    assert!(doc.paste_controllers(0, 12..14, &own)?);
    assert_eq!(stop(&doc), before);

    // Each controller has a number of its own to tell them by.
    let mut tried = 0;
    for seed in 0..3_000 {
        let mut dice = Dice(seed);
        let speed = |dice: &mut Dice| (100_000 + dice.roll(900_000) as u32).to_be_bytes();
        let (slow, fast) = (speed(&mut dice), speed(&mut dice));
        let mut more = vec![mark(0, 0x51, &slow[1..]), mark(400, 0x51, &fast[1..])];
        let mut tick = 0;
        for n in 0..12 {
            tick += dice.roll(4);
            more.push(event(tick, 0xb0, &[1, n]));
        }
        let mut both = vec![track(&[], &more), track(&[], &[])];
        let ppq = [480, 9_600, 32_000][dice.roll(3) as usize];
        for t in &mut both {
            t.midi.as_mut().unwrap().ppq = ppq;
        }
        let mut doc = session(both)?;
        let from = dice.roll(20);
        let range = from..from + 1 + dice.roll(400);
        let Ok(own) = doc.copy_controllers(0, range.clone(), Moves::All) else {
            continue;
        };
        let at = dice.roll(3_000);
        if doc
            .paste_controllers(1, at..at + range.end - range.start, &own)
            .is_err()
        {
            continue;
        }
        tried += 1;
        let events = &doc.tracks[1].midi.as_ref().unwrap().events;
        let made = events.iter().filter(|e| e.status == 0xb0);
        let made = made.map(|e| e.data[1]).collect::<Vec<_>>();
        assert!(made.is_sorted(), "{seed}: {made:?}");
    }
    assert!(tried > 1_000, "{tried}");
    Ok(())
}
/// A tempo by the length of its ticks.
fn pace(tick: u64, frames: u32) -> Event {
    mark(tick, 0x51, &(frames * 10_000).to_be_bytes()[1..])
}
#[test]
fn gaps_never_close_past_a_tick_that_fits_the_audio_better() -> Result<()> {
    let more = [pace(480, 24), pace(481, 76), pace(482, 24), pace(483, 76)];
    let mut doc = session(vec![track(&[(482, 2, 60)], &more)])?;
    let before = doc.clone();
    // Two ticks are the nearest at the end of the gap, and one at the note.
    let made = doc.clear_notes(&one(0), 23_924..24_000, Close::WithAudio);
    assert!(made.unwrap_err().to_string().contains("tempo"));
    assert_eq!(doc, before);
    Ok(())
}
#[test]
fn gaps_close_at_any_steady_tempo() -> Result<()> {
    for seed in 0..3_000 {
        let mut dice = Dice(seed);
        let rate = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000][dice.roll(6) as usize];
        let tempo = 200_000 + dice.roll(1_500_000) as u32;
        let tempo = mark(0, 0x51, &tempo.to_be_bytes()[1..]);
        let tune = [3_000, 3_700, 9_001].map(|t| (t + dice.roll(600), 1 + dice.roll(50), 60));
        let mut doc = session(vec![track(&tune, &[tempo])])?;
        doc.sample_rate = rate;
        let score = Score::compile(&doc)?;
        let start = dice.roll(score.frame_at_tick(1_000)?);
        let gap = start..start + 1_000 + dice.roll(score.frame_at_tick(1_500)?);
        let old = notes(&doc, 0);
        doc.clear_notes(&one(0), gap.clone(), Close::WithAudio)?;
        for (new, old) in notes(&doc, 0).iter().zip(&old) {
            let wanted = score.frame_at_tick(old.0)? - (gap.end - gap.start);
            let near = score.frame_at_tick(score.tick_at_frame(wanted)?)?;
            let off = score.frame_at_tick(new.0)?.abs_diff(wanted);
            assert!(off <= near.abs_diff(wanted) + 2, "{seed}: {off}");
            assert_eq!(new.1, old.1);
        }
    }
    Ok(())
}
#[test]
fn notes_make_room_at_any_steady_tempo() -> Result<()> {
    for seed in 0..3_000 {
        let mut dice = Dice(seed);
        let rate = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000][dice.roll(6) as usize];
        let tempo = 200_000 + dice.roll(1_500_000) as u32;
        let tempo = mark(0, 0x51, &tempo.to_be_bytes()[1..]);
        let tune = [3_000, 3_700, 9_001].map(|t| (t + dice.roll(600), 1 + dice.roll(50), 60));
        let mut doc = session(vec![track(&tune, &[tempo])])?;
        doc.sample_rate = rate;
        let score = Score::compile(&doc)?;
        let start = dice.roll(score.frame_at_tick(1_000)?);
        // Nothing or a selection gives way, to more or less than it held.
        let old = start..start + dice.roll(2) * dice.roll(score.frame_at_tick(1_500)?);
        let length = dice.roll(300_000);
        let before = notes(&doc, 0);
        doc.slide_notes(&one(0), old.clone(), length, Close::WithAudio)?;
        for (new, was) in notes(&doc, 0).iter().zip(&before) {
            let wanted = score.frame_at_tick(was.0)? - (old.end - old.start) + length;
            let near = score.frame_at_tick(score.tick_at_frame(wanted)?)?;
            let off = score.frame_at_tick(new.0)?.abs_diff(wanted);
            assert!(off <= near.abs_diff(wanted) + 2, "{seed}: {off}");
            assert_eq!(new.1, was.1);
        }
    }
    Ok(())
}
#[test]
fn room_for_notes_is_refused_where_the_tempo_parts_them_from_audio() -> Result<()> {
    let tune = [(0, 10, 60), (960, 10, 62)];
    let mut doc = session(vec![track(&tune, &[pace(960, 100)])])?;
    let before = doc.clone();
    // From the change on, a tick lasts 100 frames for all that moves.
    doc.slide_notes(&one(0), 48_000..48_000, 24_000, Close::WithAudio)?;
    assert_eq!(notes(&doc, 0)[1].0, 960 + 240);
    // Ahead of it the note would travel further than the audio.
    let mut doc = before.clone();
    let late = 40_000..40_000;
    let made = doc.slide_notes(&one(0), late.clone(), 24_000, Close::WithAudio);
    assert!(made.is_err());
    assert!(doc.repeat_notes(&one(0), 0..24_000, 1, true, true).is_err());
    assert_eq!(doc, before);
    // Without anything to move it does no harm.
    doc.repeat_notes(&one(0), 0..24_000, 1, false, true)?;
    assert_eq!(notes(&doc, 0).len(), 3);
    let mut doc = before.clone();
    doc.tracks[0] = track(
        &[(0, 10, 60), (700, 10, 62), (1_200, 10, 64)],
        &[pace(960, 100)],
    );
    let before = doc.clone();
    assert!(
        doc.slide_notes(&one(0), late, 24_000, Close::WithAudio)
            .is_err()
    );
    assert_eq!(doc, before);
    // By ticks alone everything moves as far.
    doc.slide_notes(&one(0), 24_000..24_000, 24_000, Close::Gap)?;
    let all = notes(&doc, 0).iter().map(|n| n.0).collect::<Vec<_>>();
    assert_eq!(all, [0, 1_180, 1_680]);
    Ok(())
}
#[test]
fn copies_beside_audio_keep_every_note_inside() -> Result<()> {
    for seed in 0..3_000 {
        let mut dice = Dice(seed);
        let rate = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000][dice.roll(6) as usize];
        let tempo = 200_000 + dice.roll(1_500_000) as u32;
        let tempo = mark(0, 0x51, &tempo.to_be_bytes()[1..]);
        let mut doc = session(vec![Track::auxiliary("A".into())])?;
        doc.sample_rate = rate;
        // Notes of keys of their own on the first and the last ticks too.
        let tune = (0..8).map(|k| (dice.roll(200), 1 + dice.roll(60), 60 + k as u8));
        doc.tracks[0] = track(&tune.collect::<Vec<_>>(), &[tempo]);
        let score = Score::compile(&doc)?;
        let frame = |tick| score.frame_at_tick(tick).unwrap();
        let from = dice.roll(frame(20));
        let mut range = from..from + frame(100) + dice.roll(frame(101));
        let held = |doc: &Session, range: &std::ops::Range<u64>| {
            let all = notes(doc, 0).into_iter();
            let mut all = all
                .filter(|n| range.contains(&frame(n.0)))
                .map(|n| (n.2, n.1));
            let mut all = all.by_ref().collect::<Vec<_>>();
            all.sort_unstable();
            all
        };
        let own = held(&doc, &range);
        // Each copy is repeated in its turn.
        for _ in 0..4 {
            range = doc.repeat_notes(&one(0), range, 1, false, true)?;
            assert_eq!(held(&doc, &range), own, "{seed}");
        }
    }
    Ok(())
}
#[test]
fn a_copy_that_rounds_onto_its_end_moves_back() -> Result<()> {
    // Ticks of 50.2 frames.
    let tempo = mark(0, 0x51, &502_000u32.to_be_bytes()[1..]);
    let mut doc = session(vec![track(&[(201, 10, 60)], &[tempo])])?;
    let before = doc.clone();
    let mut range = 0..10_091;
    for _ in 0..2 {
        range = doc.repeat_notes(&one(0), range, 1, false, true)?;
        assert!(!doc.copy_notes(0, range.clone())?.is_empty());
    }
    assert_eq!(notes(&doc, 0).len(), 3);
    let mut doc = before;
    let new = doc.copy_notes(0, 0..10_091)?;
    doc.paste_once(&[(0, &new)], 10_091..20_182, Paste::Replace)?;
    assert!(!doc.copy_notes(0, 10_091..20_182)?.is_empty());
    Ok(())
}
#[test]
fn notes_played_together_stay_together_on_every_track() -> Result<()> {
    let play = |more: &[(u64, u64, u8)]| {
        let own = [(100, 10, 60), (200, 10, 62)];
        session(vec![track(&own, &[]), track(more, &[])])
    };
    let both = BTreeSet::from([0, 1]);
    let start = |doc: &Session, track| {
        let all = notes(doc, track);
        let new = all.iter().filter(|n| n.0 > 200 && n.2 == 60);
        new.map(|n| n.0).collect::<Vec<_>>()
    };
    // With room ahead on both tracks, and without on the second one.
    for (more, at) in [
        (vec![(100, 10, 60)], 300),
        (vec![(0, 10, 61), (100, 10, 60)], 301),
    ] {
        let mut doc = play(&more)?;
        let copies = [doc.copy_notes(0, 0..10_020)?, doc.copy_notes(1, 0..10_020)?];
        let mut pasted = doc.clone();
        doc.repeat_notes(&both, 0..10_020, 1, false, true)?;
        assert_eq!((start(&doc, 0), start(&doc, 1)), (vec![at], vec![at]));
        // The last note is inside all the same.
        assert!(notes(&doc, 0).contains(&(400, 10, 62)));
        let rows = [(0, &copies[0]), (1, &copies[1])];
        pasted.paste_once(&rows, 10_020..20_040, Paste::Replace)?;
        assert_eq!(pasted, doc);
    }
    Ok(())
}
#[test]
fn starts_move_back_together_even_where_a_key_repeats() -> Result<()> {
    // The first note ends where the next of its key begins.
    let first = track(&[(0, 200, 60), (200, 10, 60)], &[]);
    let doc = session(vec![first, track(&[(200, 10, 62)], &[])])?;
    let copies = [doc.copy_notes(0, 0..10_020)?, doc.copy_notes(1, 0..10_020)?];
    let mut again = doc.clone();
    again.repeat_notes(&BTreeSet::from([0, 1]), 0..10_020, 1, false, true)?;
    assert_eq!(notes(&again, 0)[2..], [(201, 200, 60), (400, 10, 60)]);
    assert_eq!(notes(&again, 1)[1..], [(400, 10, 62)]);
    let mut pasted = doc.clone();
    let rows = [(0, &copies[0]), (1, &copies[1])];
    pasted.paste_once(&rows, 10_020..20_040, Paste::Replace)?;
    assert_eq!(pasted, again);
    Ok(())
}
#[test]
fn two_frames_of_rounding_cost_no_note_at_a_fine_resolution() -> Result<()> {
    let tempo = |tick, us: u32| mark(tick, 0x51, &us.to_be_bytes()[1..]);
    let more = [tempo(0, 500_000), tempo(100, 510_000)];
    let mut doc = session(vec![track(&[(99, 5, 60)], &more)])?;
    let mut midi = doc.tracks[0].midi.clone().unwrap();
    midi.ppq = 24_000;
    doc.tracks[0].midi = Some(midi);
    let new = doc.copy_notes(0, 0..100)?;
    assert!(!new.is_empty());
    let mut pasted = doc.clone();
    pasted.paste_once(&[(0, &new)], 100..200, Paste::Replace)?;
    assert!(!pasted.copy_notes(0, 100..200)?.is_empty());
    doc.repeat_notes(&one(0), 0..100, 1, false, true)?;
    assert!(!doc.copy_notes(0, 100..200)?.is_empty());
    Ok(())
}
#[test]
fn a_paste_at_a_slower_tempo_keeps_every_note() -> Result<()> {
    // From 120 beats a minute to 80, in ranges of any length and place.
    for seed in 0..10_000 {
        let mut dice = Dice(seed);
        let tune = [60, 62, 64].map(|key| (dice.roll(300), 5, key));
        let mut doc = session(vec![track(&tune, &[pace(960, 75)])])?;
        let from = dice.roll(5_000);
        let most = [100, 1_000, 10_000][dice.roll(3) as usize];
        let range = from..from + 100 + dice.roll(most);
        let new = doc.copy_notes(0, range.clone())?;
        let old = notes(&doc, 0).into_iter();
        let old = old
            .filter(|n| range.contains(&(n.0 * TICK)))
            .collect::<Vec<_>>();
        let at = 48_000 + dice.roll(20_000);
        let to = at..at + (range.end - range.start);
        doc.paste_once(&[(0, &new)], to.clone(), Paste::Replace)?;
        let score = Score::compile(&doc)?;
        let made = notes(&doc, 0).into_iter().filter(|n| n.0 >= 960);
        let made = made.collect::<Vec<_>>();
        assert_eq!(made.len(), old.len(), "{seed}");
        for new in made {
            assert_eq!(new.1, 5);
            // Past the end only where the tempo alone puts it there, more than
            // the rounding of two places.
            let was = old.iter().find(|o| o.2 == new.2).unwrap().0 * TICK - from;
            let place = score.frame_at_tick(new.0)?;
            let late = 75;
            assert!(to.contains(&place) || place > at + was + 2, "{seed}");
            assert!(place <= at + was * 3 / 2 + late, "{seed}");
        }
    }
    Ok(())
}
#[test]
fn a_copy_at_the_start_of_the_session_moves_back() -> Result<()> {
    let tempo = |tick, us: u32| mark(tick, 0x51, &us.to_be_bytes()[1..]);
    let more = [tempo(0, 510_000), tempo(100, 500_000)];
    let mut doc = session(vec![track(&[(199, 5, 60)], &more)])?;
    let mut midi = doc.tracks[0].midi.clone().unwrap();
    midi.ppq = 24_000;
    doc.tracks[0].midi = Some(midi);
    let new = doc.copy_notes(0, 102..202)?;
    doc.paste_once(&[(0, &new)], 0..100, Paste::Replace)?;
    assert_eq!(notes(&doc, 0), [(97, 5, 60), (199, 5, 60)]);
    Ok(())
}
#[test]
fn no_note_overtakes_another_across_changes_of_tempo() -> Result<()> {
    let tune = [(0, 1, 60), (4, 1, 62), (5, 1, 64)];
    let mut doc = session(vec![track(&tune, &[pace(4, 150), pace(9, 70)])])?;
    let new = doc.copy_notes(0, 0..351)?;
    doc.paste_once(&[(0, &new)], 801..1_152, Paste::Replace)?;
    let made = notes(&doc, 0).split_off(3);
    assert_eq!(made, [(9, 1, 60), (13, 1, 62), (14, 1, 64)]);
    // At any tempos, copies keep the order of their starts on two tracks.
    for seed in 0..10_000 {
        let mut dice = Dice(seed);
        let more = (0..6).map(|n| pace(n * dice.roll(8), 20 + dice.roll(150) as u32));
        let more = more.collect::<Vec<_>>();
        let starts = [60, 62, 64, 65].map(|key| (dice.roll(12), 1, key));
        let mut doc = session(vec![track(&starts[..2], &more), track(&starts[2..], &[])])?;
        let from = dice.roll(200);
        let range = from..from + 200 + dice.roll(900);
        let copies = [
            doc.copy_notes(0, range.clone())?,
            doc.copy_notes(1, range.clone())?,
        ];
        let score = Score::compile(&doc)?;
        let at = score.frame_at_tick(40)? + dice.roll(400);
        let rows = [(0, &copies[0]), (1, &copies[1])];
        doc.paste_once(&rows, at..at + (range.end - range.start), Paste::Replace)?;
        let made = [notes(&doc, 0), notes(&doc, 1)].concat().into_iter();
        let made = made.filter(|n| n.0 >= 30).collect::<Vec<_>>();
        let was = |key| starts.iter().find(|s| s.2 == key).unwrap().0;
        for a in &made {
            for b in &made {
                let (old, new) = (was(a.2).cmp(&was(b.2)), a.0.cmp(&b.0));
                // Two can meet on the last tick, but never cross or part.
                assert!(new == old || old.is_ne() && new.is_eq(), "{seed}");
            }
        }
    }
    Ok(())
}
