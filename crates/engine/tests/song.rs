//! The tempo map and Identify Beat, through the public session API.
use brotools_engine::{
    Beat, History, Meter, Place, Result, Session, Track,
    midi::{Event, Grid, MidiTrack, Score},
};
use std::{ops::Range, sync::Arc};

const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

fn session(rate: u32) -> Session {
    Session {
        version: 1,
        sample_rate: rate,
        locations: vec![],
        minimum_frames: Some(1_000),
        tracks: vec![Track::auxiliary("Aux".into())],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
    }
}
fn bar(bar: u64) -> Beat {
    let (beat, tick) = (1, 0);
    let place = Place { bar, beat, tick };
    let meter = Meter::default();
    Beat { place, meter }
}
fn meter(mut at: Beat, beats: u8, unit: u8) -> Beat {
    at.meter = Meter { beats, unit };
    at
}
/// Where a quarter note counted from 0 is heard.
fn quarter(doc: &Session, n: u64) -> Result<u64> {
    let ppq = doc.ppq().ok_or("no tempo map")?;
    Score::compile(doc)?.frame_at_tick(n * u64::from(ppq))
}
fn refused(doc: &Session, range: Range<u64>, from: Beat, to: Beat, why: &str) {
    let mut next = doc.clone();
    let error = next.identify_beat(range, from, to).unwrap_err().to_string();
    assert!(error.contains(why), "{error}");
    assert_eq!(&next, doc);
}
struct Dice(u64);
impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }
}

#[test]
fn a_selection_becomes_the_bars_it_is_called() -> Result<()> {
    for rate in RATES {
        let mut doc = session(rate);
        let r = u64::from(rate);
        let (from, to) = (r / 3 + 1, r * 9 + 7);
        doc.identify_beat(from..to, bar(1), bar(5))?;
        assert_eq!((quarter(&doc, 0)?, quarter(&doc, 16)?), (from, to));
        for n in 0..16 {
            let even = from as f64 + (to - from) as f64 * n as f64 / 16.;
            // The spread microsecond is never heard.
            assert!((quarter(&doc, n)? as f64 - even).abs() < 2.);
        }
        // The tempo goes on behind it.
        let (next, step) = (quarter(&doc, 32)?, to - from);
        assert!((next - to).abs_diff(step) <= rate.div_ceil(5_000).into());
    }
    Ok(())
}
#[test]
fn one_spot_sets_where_bar_one_is() -> Result<()> {
    let mut doc = session(48_000);
    doc.identify_beat(30_001..30_001, bar(1), bar(1))?;
    assert_eq!((quarter(&doc, 0)?, quarter(&doc, 1)?), (30_001, 54_001));
    // A later spot sets the tempo from there on.
    doc.identify_beat(110_001..110_001, bar(2), bar(2))?;
    assert_eq!((quarter(&doc, 0)?, quarter(&doc, 1)?), (30_001, 50_001));
    assert_eq!(quarter(&doc, 8)?, 190_001);
    refused(&doc, 100..100, bar(2), bar(2), "before the start");
    refused(&doc, 30_001..30_001, bar(2), bar(2), "before the start");
    // The grid goes on ahead of bar 1.
    let score = Score::compile(&doc)?;
    let grid = |frame| score.snap(frame, 48_000, Grid::Quarter);
    assert_eq!((grid(12_000), grid(49_000)), (10_001, 50_001));
    Ok(())
}
#[test]
fn places_once_identified_stay_on_their_samples() -> Result<()> {
    let mut dice = Dice(0x5eed);
    for turn in 0..1_000 {
        let rate = RATES[turn % 6];
        let mut doc = session(rate);
        let second = u64::from(rate);
        let mut known = std::collections::BTreeMap::new();
        for _ in 0..6 {
            // Any bar, near where it would be at 120.
            let n = 1 + dice.roll(40);
            let frame = second / 2 + (n - 1) * second * 2 + dice.roll(second);
            if doc.identify_beat(frame..frame, bar(n), bar(n)).is_ok() {
                if known.is_empty() && n > 1 {
                    known.insert(1, 0);
                }
                known.insert(n, frame);
            }
        }
        assert!(!known.is_empty());
        for (&n, &frame) in &known {
            assert_eq!(quarter(&doc, (n - 1) * 4)?, frame, "bar {n} of {known:?}");
        }
        // No leftovers: one tempo per place, and one step where it was spread.
        let song = doc.song.as_ref().unwrap();
        let tempos = song.events.iter().filter(|e| e.meta == Some(0x51)).count();
        assert!(tempos <= known.len() * 2, "{tempos} for {known:?}");
        for pair in known.iter().zip(known.iter().skip(1)) {
            let ((a, x), (b, y)) = pair;
            for n in *a..*b {
                let even = *x as f64 + (y - x) as f64 * (n - a) as f64 / (b - a) as f64;
                let slack = 1. + (b - a) as f64 * second as f64 / 1e6;
                assert!((quarter(&doc, (n - 1) * 4)? as f64 - even).abs() < slack);
            }
        }
    }
    Ok(())
}
#[test]
fn notes_follow_the_bars_and_the_map_leaves_the_tracks() -> Result<()> {
    let mut doc = session(48_000);
    let mut track = Track::auxiliary("Keys".into());
    track.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, "Keys");
    let event = |tick, status, meta, data: &[u8]| Event {
        tick,
        status,
        meta,
        data: data.into(),
    };
    let odd = event(7_680, 0xff, Some(0x58), &[3, 7, 12, 9]);
    let events = Arc::make_mut(&mut midi.events);
    events.splice(
        1..1,
        [
            event(0, 0xff, Some(0x51), &[0x07, 0xa1, 0x20]),
            event(1_920, 0x90, None, &[60, 100]),
            event(2_400, 0x80, None, &[60, 0]),
            odd.clone(),
        ],
    );
    events.last_mut().unwrap().tick = 7_680;
    midi.format = 0;
    track.midi = Some(midi);
    doc.tracks.push(track);
    let was = doc.clone();
    doc.identify_beat(1_000..73_000, bar(1), bar(2))?;
    let score = Score::compile(&doc)?;
    assert_eq!(
        (score.notes[1][0].start, score.notes[1][0].stop),
        (73_000, 91_000)
    );
    let signs = |e: &&Event| matches!(e.meta, Some(0x51 | 0x58));
    let left = &doc.tracks[1].midi.as_ref().unwrap().events;
    assert_eq!(left.iter().filter(signs).count(), 0);
    assert!(doc.song.as_ref().unwrap().events.contains(&odd));

    let mut history = History::default();
    history.record(was.clone());
    let done = doc.clone();
    assert!(history.undo(&mut doc) && doc == was);
    assert!(history.redo(&mut doc) && doc == done);
    // The tempo editor works on it as well.
    doc.set_tempo(1_920, Some(250_000))?;
    assert_eq!(quarter(&doc, 5)?, 73_000 + 12_000);
    doc.set_tempo(1_920, None)?;
    assert!(quarter(&doc, 5)?.abs_diff(91_000) <= 1);
    Ok(())
}
#[test]
fn meters_change_at_bars_only() -> Result<()> {
    let mut doc = session(48_000);
    let three = |n| meter(bar(n), 3, 4);
    doc.identify_beat(0..144_000, three(1), bar(3))?;
    // Two bars of three quarters, then four again.
    assert_eq!(quarter(&doc, 6)?, 144_000);
    doc.identify_beat(240_000..240_000, bar(4), bar(4))?;
    assert_eq!(quarter(&doc, 10)?, 240_000);
    let mut late = three(4);
    late.place.beat = 2;
    refused(&doc, 264_000..264_000, late, late, "start of a bar");
    late.place.beat = 5;
    refused(&doc, 264_000..264_000, late, late, "beats");
    let none = meter(bar(1), 4, 3);
    refused(&doc, 0..0, none, none, "a meter has");
    refused(&doc, 0..9, bar(2), bar(2), "start");
    Ok(())
}
#[test]
fn nothing_later_is_swallowed() -> Result<()> {
    let mut doc = session(48_000);
    doc.identify_beat(0..96_000, bar(1), bar(2))?;
    doc.identify_beat(480_000..480_000, bar(5), bar(5))?;
    // Bar 5 is known to lie further on.
    refused(&doc, 0..192_000, bar(1), bar(9), "another tempo change");
    refused(
        &doc,
        500_000..500_000,
        bar(4),
        bar(4),
        "another tempo change",
    );
    refused(&doc, 96_000..96_000, bar(0), bar(0), "count from 1");
    refused(&doc, 0..1, bar(1), bar(2), "no tempo fits");
    refused(&doc, 0..9_600, bar(1), bar(2), "no tempo fits");
    let far = bar(u64::MAX);
    refused(&doc, 900_000..900_000, far, far, "too far");
    // Nor a meter: bar 6 lies behind the selection.
    let mut doc = session(48_000);
    let six = meter(bar(6), 3, 4);
    doc.identify_beat(480_000..480_000, six, six)?;
    refused(&doc, 0..192_000, bar(1), bar(9), "a later meter");
    Ok(())
}
#[test]
fn bars_keep_their_timecode_when_the_session_starts_earlier() -> Result<()> {
    use brotools_engine::timecode::Timecode;
    let mut doc = session(48_000);
    let rate = doc.timecode.rate;
    doc.timecode.start = 1_000;
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(MidiTrack::empty(480, "Keys"));
    doc.tracks.push(keys);
    doc.identify_beat(5_000..105_000, bar(1), bar(2))?;
    let was = [quarter(&doc, 0)?, quarter(&doc, 7)?];
    let by = doc.set_timecode(Timecode { rate, start: 500 }, true)?;
    assert!(by > 0);
    assert_eq!([quarter(&doc, 0)?, quarter(&doc, 7)?], was.map(|f| f + by));
    Ok(())
}
#[test]
fn files_without_a_map_stay_as_they_were() -> Result<()> {
    let mut doc = session(48_000);
    assert!(!serde_json::to_string(&doc)?.contains("song"));
    doc.identify_beat(5..96_100, bar(1), bar(2))?;
    let text = serde_json::to_string(&doc)?;
    assert_eq!(serde_json::from_str::<Session>(&text)?, doc);
    Ok(())
}
