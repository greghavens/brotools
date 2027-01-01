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
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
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
        was: None,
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
fn continuous_bpm_uses_the_integral_between_events() -> Result<()> {
    use brotools_engine::midi::TempoShape::*;
    for rate in RATES {
        let mut doc = session(rate);
        doc.continuous_tempo(0, 3840, [60., 120.], Linear, 1)?;
        let score = Score::compile(&doc)?;
        let phase = score.beat_clock(rate);
        assert_eq!(score.tempo_events().len(), 2);
        assert_eq!(score.tempo_at_tick(1920), 666_667);
        for tick in [0, 1, 240, 719, 960, 1440, 1920, 2879, 3839, 3840] {
            let frame = score.frame_at_tick(tick)?;
            let expected = (4. * (tick as f64 / 3840.).ln_1p() * f64::from(rate)).round() as u64;
            assert_eq!(frame, expected);
            assert_eq!(score.tick_at_frame(frame)?, tick);
            assert!((phase.phase(frame) - tick as f64 / 40.).abs() < 0.001);
            if tick % 960 == 0 {
                assert_eq!(
                    score.grid_line(tick / 960, rate, Grid::Quarter),
                    Some(frame)
                );
                assert_eq!(score.snap(frame + 1, rate, Grid::Quarter), frame);
            }
        }
        let mid = score.frame_at_tick(1920)?;
        assert_eq!(score.curve_reach(0, 1920, 1, true), Some(mid.into()));
        // The nearest sample at 90 BPM can be up to 0.75 samples
        // from the original place after moving it back to 60 BPM.
        assert!(score.curve_reach(mid, 1920, 1, false).unwrap().abs() <= 1);
        let kept: Session = serde_json::from_slice(&serde_json::to_vec(&doc)?)?;
        assert_eq!(Score::compile(&kept)?.frame_at_tick(1920)?, mid);
        doc.set_manual_tempo(Some(400_000))?;
        assert!(!Score::compile(&doc)?.interpolates());
        doc.set_manual_tempo(None)?;
        assert_eq!(Score::compile(&doc)?.frame_at_tick(1920)?, mid);
        doc.set_tempo(1920, Some(600_000))?;
        assert_eq!(doc.grouping.tempo_links, [[0, 1920], [1920, 3840]]);
        doc.set_tempo(1920, Some(550_000))?;
        assert_eq!(doc.grouping.tempo_links, [[0, 1920], [1920, 3840]]);
        for links in [
            vec![[1920, 3840], [0, 1920]],
            vec![[0, 1920], [0, 1920]],
            vec![[1, 1920]],
            vec![[0, 3840]],
        ] {
            let mut invalid = doc.clone();
            invalid.grouping.tempo_links = links;
            assert!(Score::compile(&invalid).is_err());
        }
        let mut removed = doc.clone();
        removed.set_tempo(1920, None)?;
        assert!(removed.grouping.tempo_links.is_empty());
        for count in [0, 4097] {
            assert!(
                doc.continuous_tempo(0, 3840, [60., 120.], Linear, count)
                    .is_err()
            );
        }
        doc.tempo_ramp(0, 3840, [60., 120.], Linear, 1)?;
        assert!(doc.grouping.tempo_links.is_empty());
        assert_eq!(
            Score::compile(&doc)?.frame_at_tick(1920)?,
            u64::from(rate) * 2
        );
    }
    for shape in [Linear, SCurve, Exponential, Logarithmic] {
        let mut doc = session(48000);
        doc.continuous_tempo(960, 4800, [240., 60.], shape, 8)?;
        let score = Score::compile(&doc)?;
        assert!(score.tempo_at_tick(1200) > score.tempo_at_tick(960));
        assert!(score.tempo_at_tick(1200) < score.tempo_at_tick(1440));
        for tick in [900, 960, 961, 1200, 1440, 3000, 4799, 4800, 4900] {
            assert_eq!(score.tick_at_frame(score.frame_at_tick(tick)?)?, tick);
        }
        doc.grouping.tempo_links.push([960, 4800]);
        assert!(Score::compile(&doc).is_err());
    }
    Ok(())
}
#[test]
fn tempo_curves_replace_only_the_requested_interval() -> Result<()> {
    use brotools_engine::midi::TempoShape::*;
    for shape in [Linear, SCurve, Exponential, Logarithmic] {
        let mut doc = session(48000);
        doc.set_tempo(0, Some(600000))?;
        doc.set_tempo(123, Some(800000))?;
        doc.set_tempo(901, Some(900000))?;
        Arc::make_mut(doc.song.as_mut().unwrap()).spread = vec![123, 222, 300, 901];
        let before = doc.clone();
        assert!(doc.tempo_ramp(100, 100, [120., 180.], shape, 32).is_err());
        assert!(
            doc.tempo_ramp(100, 900, [120., f64::NAN], shape, 32)
                .is_err()
        );
        assert!(doc.tempo_ramp(100, 900, [120., 180.], shape, 4097).is_err());
        assert_eq!(doc, before);
        doc.tempo_ramp(100, 900, [60., 240.], shape, 4)?;
        assert_eq!(doc.song.as_ref().unwrap().spread, [222, 901]);
        let score = Score::compile(&doc)?;
        let tempo = |tick| score.tempo_at_tick(tick);
        assert_eq!(
            [tempo(99), tempo(100), tempo(123), tempo(900), tempo(901)],
            [600000, 1000000, 1000000, 250000, 900000]
        );
        let quarter = match shape {
            Linear => 105.,
            SCurve => 88.125,
            Exponential => 60. * 4f64.powf(0.25),
            Logarithmic => 60. + 180. * 3.25f64.log10(),
        };
        assert_eq!(tempo(300), (60000000. / quarter).round() as u32);
        let read: Session = serde_json::from_slice(&serde_json::to_vec(&doc)?)?;
        assert_eq!(read, doc);
        doc.tempo_ramp(100, 102, [240., 60.], shape, 4096)?;
        assert_eq!(Score::compile(&doc)?.tempo_at_tick(102), 1000000);
    }
    Ok(())
}
#[test]
fn harmony_changes_keep_notes_and_unknown_text() -> Result<()> {
    use brotools_engine::midi::Harmony;
    let mut doc = session(48000);
    let key = Harmony::Key {
        sharps: -3,
        minor: true,
    };
    assert_eq!(key.label(), "C minor");
    assert!(doc.set_harmony(0, false, Some(key.clone())).is_err());
    let mut track = MidiTrack::empty(480, "Lead");
    let mut text = track.events[0].clone();
    text.meta = Some(1);
    text.data = b"rehearsal".to_vec();
    let notes = Arc::make_mut(&mut track.events);
    notes.insert(1, text.clone());
    let mut note = text.clone();
    note.meta = None;
    note.status = 144;
    note.data = vec![60, 90];
    notes.insert(2, note.clone());
    note.status = 128;
    note.tick = 480;
    notes.insert(3, note);
    notes.last_mut().unwrap().tick = 480;
    doc.tracks[0].midi = Some(track);
    let before = doc.clone();
    doc.set_harmony(0, false, Some(key.clone()))?;
    doc.set_harmony(240, true, Some(Harmony::Chord("Cm7".into())))?;
    let mut doc: Session = serde_json::from_slice(&serde_json::to_vec(&doc)?)?;
    assert_eq!(doc.harmony(false)[&0], key);
    assert_eq!(doc.harmony(true)[&240].label(), "Cm7");
    let saved = doc.clone();
    assert!(
        doc.set_harmony(240, true, Some(Harmony::Chord(" ".into())))
            .is_err()
    );
    assert_eq!(doc, saved);
    doc.set_harmony(0, false, None)?;
    doc.set_harmony(240, true, None)?;
    assert_eq!(doc, before);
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

/// A session with tempo changes at these ticks, 960 to a quarter.
fn paced(rate: u32, tempos: &[(u64, u32)]) -> Result<Session> {
    let mut doc = session(rate);
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(MidiTrack::empty(960, "Keys"));
    doc.tracks.push(keys);
    for &(tick, micros) in tempos {
        doc.set_tempo(tick, Some(micros))?;
    }
    Ok(doc)
}
fn at(bar: u64, beat: u32, tick: u32) -> Beat {
    let place = Place { bar, beat, tick };
    let meter = Meter::default();
    Beat { place, meter }
}
fn frame(doc: &Session, tick: u64) -> Result<u64> {
    Score::compile(doc)?.frame_at_tick(tick)
}

#[test]
fn a_real_tempo_change_is_never_taken_for_a_step() -> Result<()> {
    let mut doc = paced(48_000, &[(0, 500_000), (960, 499_999)])?;
    let spot = at(1, 3, 0);
    doc.identify_beat(50_000..50_000, spot, spot)?;
    assert_eq!((frame(&doc, 960)?, frame(&doc, 1_920)?), (24_000, 50_000));
    // Set by hand, a step counts as a change.
    let step = doc.song.as_ref().unwrap().spread[0];
    doc.set_tempo(step, Some(450_000))?;
    assert!(!doc.song.as_ref().unwrap().spread.contains(&step));
    Ok(())
}
#[test]
fn a_range_named_again_takes_its_steps_along() -> Result<()> {
    let mut doc = session(48_000);
    doc.identify_beat(0..96_000, bar(1), bar(2))?;
    doc.identify_beat(176_001..176_001, bar(3), bar(3))?;
    assert!(!doc.song.as_ref().unwrap().spread.is_empty());
    doc.identify_beat(0..160_000, bar(1), bar(2))?;
    assert_eq!((quarter(&doc, 4)?, quarter(&doc, 8)?), (160_000, 176_001));
    Ok(())
}
#[test]
fn places_are_exact_whatever_came_before() -> Result<()> {
    let mut doc = paced(44_100, &[(0, 500_040), (17, 400_000)])?;
    let spot = at(1, 2, 0);
    doc.identify_beat(22_055..22_055, spot, spot)?;
    assert_eq!((frame(&doc, 17)?, frame(&doc, 960)?), (390, 22_055));

    let mut doc = paced(48_000, &[(0, 500_010), (480, 500_015), (960, 400_000)])?;
    let spot = at(1, 1, 240);
    doc.identify_beat(6_000..6_000, spot, spot)?;
    let all = [240, 480, 960].map(|t| frame(&doc, t).unwrap());
    assert_eq!(all, [6_000, 12_000, 24_001]);
    Ok(())
}
#[test]
fn every_other_change_keeps_its_sample_at_any_tempo() -> Result<()> {
    let mut dice = Dice(0xace);
    let mut done = 0;
    for turn in 0..3_000 {
        let rate = RATES[turn % 6];
        let mut tempos = vec![(0, 300_000 + dice.roll(500_000) as u32)];
        for n in 1..8 {
            tempos.push((
                n * 960 + dice.roll(900),
                300_000 + dice.roll(500_000) as u32,
            ));
        }
        let mut doc = paced(rate, &tempos)?;
        let was = Score::compile(&doc)?;
        for _ in 0..3 {
            let tick = dice.roll(9) * 480;
            let frame = was.frame_at_tick(tick)? + dice.roll(4_000);
            let place = at(
                1 + tick / 3_840,
                1 + (tick % 3_840 / 960) as u32,
                (tick % 960) as u32,
            );
            let before = Score::compile(&doc)?;
            let spread = doc.song.as_ref().map_or(vec![], |s| s.spread.clone());
            let start = doc.song.as_ref().map_or(0, |s| s.start);
            if doc.identify_beat(frame..frame, place, place).is_err() {
                continue;
            }
            done += 1;
            let after = Score::compile(&doc)?;
            assert_eq!(after.frame_at_tick(tick)?, frame);
            for (at, micros) in before.tempos() {
                let t = before.tick_at_frame(at)?;
                let own = before.frame_at_tick(t)? == at && at != frame && t != tick;
                if own && !spread.contains(&t) && (t > 0 || at == start) {
                    let now = after.frame_at_tick(t)?;
                    assert_eq!(now, at, "{turn}: tick {t}, {micros}");
                }
            }
        }
    }
    assert!(done > 1_000, "{done}");
    Ok(())
}
#[test]
fn a_place_counts_from_the_meters_that_stay() -> Result<()> {
    let three = |b| meter(bar(b), 3, 4);
    let mut doc = session(48_000);
    doc.identify_beat(0..96_000, bar(1), three(2))?;
    // The cursor is on the change to three, which is now called bar 3.
    doc.identify_beat(96_000..96_000, three(3), three(3))?;
    assert_eq!(quarter(&doc, 8)?, 96_000);
    let song = doc.song.as_ref().unwrap();
    let meters = song.events.iter().filter(|e| e.meta == Some(0x58));
    let meters = meters.map(|e| (e.tick, e.data[0])).collect::<Vec<_>>();
    assert_eq!(meters, [(0, 4), (7_680, 3)]);
    // A meter ahead of it that would come later than it.
    refused(&doc, 200_000..200_000, bar(2), bar(2), "earlier meter");
    // One further on that begins there too, but is not the one chosen.
    let mut doc = session(48_000);
    doc.identify_beat(480_000..480_000, three(6), three(6))?;
    refused(&doc, 400_000..400_000, bar(6), bar(6), "later meter");
    Ok(())
}
#[test]
fn a_tick_that_no_note_can_have_is_refused() -> Result<()> {
    let mut doc = session(48_000);
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(MidiTrack::empty(480, "Keys"));
    doc.tracks.push(keys);
    refused(&doc, 0..25, at(1, 1, 0), at(1, 1, 1), "no tick");
    Ok(())
}
#[test]
fn far_away_meters_do_no_harm() -> Result<()> {
    let mut doc = session(48_000);
    doc.identify_beat(0..0, bar(1), bar(1))?;
    let song = doc.song.as_mut().unwrap();
    let mut far = song
        .events
        .iter()
        .find(|e| e.meta == Some(0x58))
        .unwrap()
        .clone();
    far.tick = 1 << 58;
    Arc::make_mut(song).events.push(far);
    doc.identify_beat(96_000..96_000, bar(2), bar(2))?;
    assert_eq!(quarter(&doc, 4)?, 96_000);
    Ok(())
}
#[test]
fn keys_stay_on_their_tracks_with_all_their_bytes() -> Result<()> {
    let key = |data: &[u8]| Event {
        tick: 0,
        status: 0xff,
        meta: Some(0x59),
        data: data.into(),
        was: None,
    };
    let mut doc = paced(48_000, &[])?;
    let mut other = doc.tracks[1].clone();
    other.name = "Horns".into();
    doc.tracks.push(other);
    for (i, data) in [(1, &[0u8, 0][..]), (2, &[2, 0]), (2, &[1, 2, 3])] {
        let midi = doc.tracks[i].midi.as_mut().unwrap();
        Arc::make_mut(&mut midi.events).insert(1, key(data));
    }
    let was = doc.tracks.clone();
    doc.identify_beat(500..96_000, bar(1), bar(2))?;
    assert_eq!(doc.tracks, was);
    Ok(())
}
/// Bar 1 at one second, with a note at its start and one a second later.
fn late_start() -> Result<Session> {
    let mut doc = paced(48_000, &[])?;
    let note = |tick, status, key| Event {
        tick,
        status,
        meta: None,
        data: vec![key, 100],
        was: None,
    };
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let all = [
        (0, 0x90, 60),
        (960, 0x80, 60),
        (1_920, 0x90, 62),
        (2_880, 0x80, 62),
    ];
    events.splice(1..1, all.map(|(t, s, k)| note(t, s, k)));
    events.last_mut().unwrap().tick = 2_880;
    doc.identify_beat(48_000..48_000, bar(1), bar(1))?;
    Ok(doc)
}
fn starts(doc: &Session) -> Result<Vec<u64>> {
    let score = Score::compile(doc)?;
    Ok(score.notes[1].iter().map(|n| n.start).collect())
}
#[test]
fn notes_are_copied_with_the_time_ahead_of_bar_one() -> Result<()> {
    use brotools_engine::{Close, Paste};
    let doc = late_start()?;
    assert_eq!(starts(&doc)?, [48_000, 96_000]);
    assert!(!doc.holds_ticks(&(0..48_000))?);
    assert!(doc.holds_ticks(&(0..96_000))?);
    let new = doc.copy_notes(1, 0..144_000)?;
    let mut next = doc.clone();
    next.paste_phrase(1, 192_000, &new, Paste::Replace)?;
    assert_eq!(starts(&next)?, [48_000, 96_000, 240_000, 288_000]);
    next.paste_once(&[(1, &new)], 480_000..624_000, Paste::Replace)?;
    assert_eq!(starts(&next)?[4..], [528_000, 576_000]);
    // Nothing begins ahead of bar 1, and nothing there is erased for it.
    let mut next = doc.clone();
    let error = next.paste_phrase(1, 0, &new, Paste::Replace).unwrap_err();
    assert!(
        error.to_string().contains("ahead of the first bar"),
        "{error}"
    );
    assert!(
        next.paste_once(&[(1, &new)], 0..144_000, Paste::Replace)
            .is_err()
    );
    assert!(
        next.paste_notes(1, 0..144_000, &new, Paste::Replace)
            .is_err()
    );
    assert!(next.paste_controllers(1, 0..144_000, &new).is_err());
    assert!(doc.phrase_range(0, &new).is_err());
    assert_eq!(next, doc);
    // Later notes move with audio, but not to where there are no bars.
    let all = std::collections::BTreeSet::from([1]);
    next.slide_notes(&all, 0..0, 24_000, Close::WithAudio)?;
    assert_eq!(starts(&next)?, [72_000, 120_000]);
    assert!(
        next.slide_notes(&all, 0..60_000, 0, Close::WithAudio)
            .is_err()
    );
    let mut next = doc.clone();
    next.clear_notes(&all, 0..72_000, Close::Leave)?;
    assert_eq!(starts(&next)?, [96_000]);
    Ok(())
}
#[test]
fn automation_keeps_the_time_ahead_of_bar_one() -> Result<()> {
    use brotools_engine::{GainPoint, Moves};
    let mut doc = late_start()?;
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    doc.tracks[1].gain_points = [point(0, 0.), point(96_000, 1.)].into();
    let range = 24_000..144_000;
    let beats = doc.beats_of(&range)?;
    let part = doc.copy_automation(1, range, Moves::All)?;
    let to = 240_000..360_000;
    assert_eq!(part.fitted(&doc, &beats, to)?, part);
    Ok(())
}
#[test]
fn a_beat_between_two_ticks_is_refused() -> Result<()> {
    let mut doc = session(48_000);
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(MidiTrack::empty(101, "Keys"));
    doc.tracks.push(keys);
    let six = |beat| meter(at(1, beat, 0), 6, 8);
    refused(&doc, 0..12_119, six(1), six(2), "no tick");
    doc.identify_beat(0..24_000, six(1), six(3))?;
    Ok(())
}
#[test]
fn silence_pasted_ahead_of_bar_one_erases_nothing() -> Result<()> {
    use brotools_engine::Paste;
    let doc = late_start()?;
    let new = doc.copy_notes(1, 144_000..168_000)?;
    assert!(new.is_empty());
    assert_eq!(doc.phrase_range(0, &new)?, 0..24_000);
    let mut next = doc.clone();
    next.paste_phrase(1, 0, &new, Paste::Replace)?;
    next.paste_once(&[(1, &new)], 0..24_000, Paste::Replace)?;
    assert_eq!(starts(&next)?, starts(&doc)?);
    // What reaches past bar 1 clears there, as far as it is long.
    next.paste_phrase(1, 30_000, &new, Paste::Replace)?;
    assert_eq!(starts(&next)?, [96_000]);
    Ok(())
}
#[test]
fn repeats_take_the_time_ahead_of_bar_one_along() -> Result<()> {
    let doc = late_start()?;
    let all = std::collections::BTreeSet::from([1]);
    for audio in [false, true] {
        for (shuffle, expected) in [
            (false, &[48_000, 144_000, 240_000][..]),
            (true, &[48_000, 144_000, 240_000, 288_000]),
        ] {
            let mut next = doc.clone();
            let made = next.repeat_notes(&all, 0..96_000, 2, shuffle, audio)?;
            assert_eq!(made, 96_000..288_000);
            assert_eq!(starts(&next)?, expected, "{shuffle} {audio}");
        }
    }
    Ok(())
}
#[test]
fn a_dense_map_is_no_slower_to_name() -> Result<()> {
    let mut doc = session(48_000);
    doc.identify_beat(0..0, bar(1), bar(1))?;
    let song = doc.song.as_mut().unwrap();
    let old = song.events.iter().find(|e| e.meta == Some(0x51)).unwrap();
    let old = old.clone();
    Arc::make_mut(song)
        .events
        .extend((1..50_000u64).map(|n| Event {
            tick: n * 240,
            data: vec![7, 161, 30 + (n % 5) as u8],
            ..old.clone()
        }));
    let near = 3_000 * 96_000;
    doc.identify_beat(near + 90..near + 90, bar(3_001), bar(3_001))?;
    assert_eq!(quarter(&doc, 12_000)?, near + 90);
    Ok(())
}
#[test]
fn repeats_count_ticks_that_share_a_frame() -> Result<()> {
    let mut doc = session(48_000);
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(32_000, "Keys");
    let turn = |tick, value| Event {
        tick,
        status: 0xb0,
        meta: None,
        data: vec![1, value],
        was: None,
    };
    let events = Arc::make_mut(&mut midi.events);
    events.splice(1..1, [turn(32_007, 1), turn(32_008, 2)]);
    events.last_mut().unwrap().tick = 32_008;
    keys.midi = Some(midi);
    doc.tracks.push(keys);
    doc.identify_beat(24_002..24_002, bar(1), bar(1))?;
    let all = std::collections::BTreeSet::from([1]);
    let ticks = |doc: &Session| {
        let events = &doc.tracks[1].midi.as_ref().unwrap().events;
        let own = events.iter().filter(|e| e.status == 0xb0);
        own.map(|e| (e.tick, e.data[1])).collect::<Vec<_>>()
    };
    for (shuffle, last) in [(false, None), (true, Some((96_019, 2)))] {
        let mut next = doc.clone();
        let made = next.repeat_notes(&all, 0..48_008, 1, shuffle, false)?;
        let found = ticks(&next);
        // The copy ends in the last tick, and what followed begins behind it.
        assert_eq!(found.first(), Some(&(32_007, 1)), "{found:?}");
        assert!(
            found.contains(&(96_018, 1)) || found.contains(&(96_018, 2)),
            "{found:?}"
        );
        assert_eq!(found.last().copied().filter(|_| shuffle), last, "{found:?}");
        let at = Score::compile(&next)?.frame_at_tick(96_018)?;
        assert!(made.contains(&at), "{made:?}");
    }
    Ok(())
}
#[test]
fn automation_of_silence_keeps_its_shape_ahead_of_bar_one() -> Result<()> {
    use brotools_engine::{GainPoint, Moves};
    let mut doc = late_start()?;
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    doc.tracks[1].gain_points = [point(144_000, 0.), point(168_000, 1.)].into();
    let range = 144_000..168_000;
    let beats = doc.beats_of(&range)?;
    let part = doc.copy_automation(1, range, Moves::All)?;
    // Wholly ahead of bar 1, and across it.
    for to in [0..24_000, 36_000..60_000] {
        assert_eq!(part.fitted(&doc, &beats, to)?, part);
    }
    Ok(())
}
