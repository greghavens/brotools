//! Notes of a stretch of time through the public session API.
use brotools_engine::{
    History, Paste, Phrase, Result, Session, Track,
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
    assert!(next.clear_notes(&one(0), frames(480, 960), false)?);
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
    assert!(next.clear_notes(&one(0), frames(480, 960), true)?);
    assert_eq!(
        notes(&next, 0),
        [(0, 300, 60), (240, 240, 64), (480, 480, 67)]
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
    assert!(next.clear_notes(&one(0), frames(480, 960), true)?);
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
fn a_note_inside_another_of_its_key_ends_the_outer_one() -> Result<()> {
    let doc = session(vec![
        track(&[(0, 960, 60)], &[]),
        track(&[(0, 100, 60)], &[]),
    ])?;
    let short = doc.copy_notes(1, frames(0, 240))?;
    let mut next = doc.clone();
    assert!(next.paste_phrase(0, 480 * TICK, &short, Paste::Merge)?);
    assert_eq!(notes(&next, 0), [(0, 480, 60), (480, 100, 60)]);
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
    assert!(doc.clear_notes(&one(5), frames(0, 480), false).is_err());
    assert!(doc.clear_notes(&one(0), 10..10, false).is_err());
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
#[test]
fn every_edit_moves_only_what_it_should() -> Result<()> {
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
        next.clear_notes(&one(0), range.clone(), false)?;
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
        next.clear_notes(&one(0), range.clone(), true)?;
        let place = |t: u64| if t < to { t.min(from) } else { t - length };
        let near = |n: (u64, u64, u8)| {
            let start = place(n.0);
            (start, place(n.0 + n.1) - start, n.2)
        };
        let mut moved = kept().map(near).collect::<Vec<_>>();
        moved.sort_unstable();
        assert_eq!(notes(&next, 0), moved, "close {seed}");
        whole(&next)?;

        let phrase: Phrase = doc.copy_notes(1, range.clone())?;
        for how in [Paste::Replace, Paste::Merge] {
            let mut next = doc.clone();
            next.paste_notes(0, range.clone(), &phrase, how)?;
            let own = notes(&doc, 1);
            let own = own.iter().filter(|n| (from..to).contains(&n.0)).count();
            let rest = match how {
                Paste::Replace => kept().count(),
                Paste::Merge => old.len(),
            };
            assert_eq!(notes(&next, 0).len(), own + rest, "paste {seed}");
            assert_eq!(next.tracks[1], doc.tracks[1]);
            whole(&next)?;
        }
    }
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
