//! Move Song Start and Renumber Bars, through the public session API.
use brotools_engine::{
    Along, Clip, GainPoint, Location, Meter, Reach, Realign, Result, Session, Track,
    midi::{Event, MidiTrack, Score},
};
use std::sync::Arc;

const ALL: Along = Along::Bars { samples: true };
const NOTES: Along = Along::Bars { samples: false };

/// A clip and a location at one second, and a note on every beat from bar
/// three on, in bars of two seconds.
fn session(rate: u32) -> Session {
    let second = u64::from(rate);
    let mut audio = Track::auxiliary("Audio".into());
    audio.routing.auxiliary = false;
    audio.clips = vec![Clip {
        muted: false,
        sha256: None,
        media: "a.wav".into(),
        right: None,
        start: second,
        offset: 0,
        frames: second,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }];
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, "Keys");
    let event = |tick, status, data| Event {
        tick,
        status,
        meta: None,
        data,
        was: None,
    };
    let note = |n: u64| {
        let (on, off) = (vec![60, 100], vec![60, 0]);
        [event(n * 480, 0x90, on), event(n * 480 + 240, 0x80, off)]
    };
    let events = Arc::make_mut(&mut midi.events);
    let program = [event(0, 0xc0, vec![5])];
    events.splice(1..1, program.into_iter().chain((8..32).flat_map(note)));
    events.last_mut().unwrap().tick = 32 * 480;
    keys.midi = Some(midi);
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: true,
    };
    keys.gain_points = vec![point(0, 1.), point(second * 5, 0.5)].into();
    Session {
        version: 1,
        sample_rate: rate,
        locations: vec![Location {
            number: 1,
            name: "Verse".into(),
            start: second,
            end: None,
            comments: String::new(),
            general: Default::default(),
        }],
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
fn heard(doc: &Session) -> Vec<(u64, u64)> {
    let score = Score::compile(doc).unwrap();
    score.notes[1].iter().map(|n| (n.start, n.stop)).collect()
}
#[test]
fn everything_goes_along_or_only_what_is_in_ticks() -> Result<()> {
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        let was = session(rate);
        let far = u64::from(rate) * 15 + 7;
        for (along, clips) in [(ALL, far), (NOTES, 0)] {
            let mut doc = was.clone();
            doc.move_song_start(far, along, None)?;
            let later = heard(&was)
                .iter()
                .map(|n| (n.0 + far, n.1 + far))
                .collect::<Vec<_>>();
            assert_eq!(heard(&doc), later);
            assert_eq!(doc.tracks[0].clips[0].start, u64::from(rate) + clips);
            assert_eq!(doc.locations[0].start, u64::from(rate) + clips);
            let points = &doc.tracks[1].gain_points;
            assert!(
                points
                    .iter()
                    .any(|p| p.frame == u64::from(rate) * 5 + far && p.gain == 0.5)
            );
            // It comes back to where it was.
            doc.move_song_start(0, along, None)?;
            assert_eq!(heard(&doc), heard(&was));
            assert_eq!(doc.tracks[0].clips, was.tracks[0].clips);
            assert_eq!(doc.locations, was.locations);
        }
    }
    Ok(())
}
#[test]
fn nothing_is_pushed_out_of_the_session() -> Result<()> {
    let mut doc = session(48_000);
    doc.move_song_start(96_000, NOTES, None)?;
    let was = doc.clone();
    // The clip is only one second in.
    let error = doc.move_song_start(0, ALL, None).unwrap_err().to_string();
    assert!(error.contains("Audio"), "{error}");
    assert_eq!(doc, was);
    doc.move_song_start(60_000, ALL, None)?;
    assert_eq!(doc.tracks[0].clips[0].start, 48_000 - 36_000);
    Ok(())
}
#[test]
fn alone_it_leaves_all_that_is_heard_in_place() -> Result<()> {
    for rate in [44_100, 48_000, 96_000, 192_000] {
        let mut was = session(rate);
        let three = Meter { beats: 3, unit: 4 };
        was.change_meter(4, three, Reach::End, Realign::Meter)?;
        was.set_tempo(12 * 480, Some(433_333))?;
        let mut doc = was.clone();
        // Closest to bar three, where the notes begin.
        let near = u64::from(rate) * 4 + 900;
        doc.move_song_start(near, Along::Nothing, None)?;
        let song = doc.song.clone().unwrap();
        assert_eq!(song.start, u64::from(rate) * 4);
        let near = |a: &[(u64, u64)], b: &[(u64, u64)]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.0.abs_diff(b.0) < 2 && a.1.abs_diff(b.1) < 2)
        };
        assert!(near(&heard(&doc), &heard(&was)));
        assert_eq!(doc.tracks[0], was.tracks[0]);
        assert_eq!(doc.locations, was.locations);
        assert_eq!(doc.tracks[1].gain_points, was.tracks[1].gain_points);
        // The first bar is still in four, which nothing says, and the second one
        // is now in three.
        let meters = song.events.iter().filter(|e| e.meta == Some(0x58));
        let meters = meters.map(|e| (e.tick, e.data[0])).collect::<Vec<_>>();
        assert_eq!(meters, [(1920, 3)]);
        // And two bars back again.
        doc.move_song_start(0, Along::Nothing, None)?;
        assert_eq!(doc.song.as_ref().unwrap().start, 0);
        assert!(near(&heard(&doc), &heard(&was)));
        let first = |d: &Session| {
            let events = &d.tracks[1].midi.as_ref().unwrap().events;
            events.iter().find(|e| e.status == 0x90).unwrap().tick
        };
        assert_eq!(first(&doc), 8 * 480);
    }
    Ok(())
}
#[test]
fn alone_it_passes_no_notes_and_moves_by_bars() -> Result<()> {
    let was = session(48_000);
    let mut doc = was.clone();
    let error = doc.move_song_start(48_000 * 6, Along::Nothing, None);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("notes on Keys"), "{error}");
    let error = doc.move_song_start(20_000, Along::Nothing, None);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("whole bars"), "{error}");
    assert_eq!(doc, was);
    // Two bars ahead of three seconds would be ahead of the session.
    doc.move_song_start(48_000 * 3, ALL, None)?;
    doc.move_song_start(0, Along::Nothing, None)?;
    assert_eq!(doc.song.as_ref().unwrap().start, 48_000);
    Ok(())
}
fn midi(doc: &mut Session) -> &mut MidiTrack {
    doc.tracks[1].midi.as_mut().unwrap()
}
fn put(doc: &mut Session, tick: u64, meta: u8, data: Vec<u8>) {
    let events = Arc::make_mut(&mut midi(doc).events);
    let event = Event {
        tick,
        status: 0xff,
        meta: Some(meta),
        data,
        was: None,
    };
    events.insert(events.partition_point(|e| e.tick <= tick), event);
}
#[test]
fn no_automation_is_pushed_out_of_the_session() -> Result<()> {
    let mut doc = session(48_000);
    doc.move_song_start(96_000, NOTES, None)?;
    let mut points = doc.tracks[1].gain_points.to_vec();
    let point = GainPoint {
        frame: 12_000,
        gain: 0.25,
        step: true,
    };
    points.insert(points.partition_point(|p| p.frame < 12_000), point);
    doc.tracks[1].gain_points = points.into();
    let was = doc.clone();
    let error = doc.move_song_start(48_000, NOTES, None).unwrap_err();
    assert!(error.to_string().contains("automation on Keys"), "{error}");
    assert_eq!(doc, was);
    doc.move_song_start(84_000, NOTES, None)?;
    let first = &doc.tracks[1].gain_points[0];
    assert_eq!((first.frame, first.gain), (0, 0.25));
    Ok(())
}
#[test]
fn alone_it_passes_no_markers() -> Result<()> {
    let mut doc = session(48_000);
    put(&mut doc, 1920, 6, b"Verse".to_vec());
    let was = doc.clone();
    let error = doc.move_song_start(48_000 * 4, Along::Nothing, None);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("markers or lyrics on Keys"), "{error}");
    assert_eq!(doc, was);
    // It can go right to the marker.
    doc.move_song_start(48_000 * 2, Along::Nothing, None)?;
    let events = &midi(&mut doc).events;
    assert_eq!(events.iter().find(|e| e.meta == Some(6)).unwrap().tick, 0);
    Ok(())
}
#[test]
fn alone_it_begins_bars_right_on_a_tick() -> Result<()> {
    let mut doc = session(48_000);
    midi(&mut doc).ppq = 101;
    let meter = Meter { beats: 3, unit: 8 };
    doc.change_meter(1, meter, Reach::End, Realign::Meter)?;
    // A bar has 151.5 ticks, and two have 303.
    let was = doc.clone();
    let error = doc.move_song_start(36_000, Along::Nothing, None);
    assert!(error.unwrap_err().to_string().contains("no tick"));
    // Halfway between two bars is sample 54000, however the first one rounds.
    let error = doc.move_song_start(53_970, Along::Nothing, None);
    assert!(error.unwrap_err().to_string().contains("no tick"));
    assert_eq!(doc, was);
    doc.move_song_start(54_030, Along::Nothing, None)?;
    assert_eq!(doc.song.as_ref().unwrap().start, 72_000);
    doc.move_song_start(0, Along::Nothing, None)?;
    assert_eq!(heard(&doc), heard(&was));
    Ok(())
}
#[test]
fn the_closest_bar_is_told_without_rounding() -> Result<()> {
    let refused = |doc: &Session, to| {
        let error = doc.clone().move_song_start(to, Along::Nothing, None);
        assert!(error.unwrap_err().to_string().contains("no tick"), "{to}");
    };
    let begins = |doc: &Session, to| -> Result<u64> {
        let mut doc = doc.clone();
        doc.move_song_start(to, Along::Nothing, None)?;
        Ok(doc.song.as_ref().unwrap().start)
    };
    // Bars of 151.5 ticks. The third ends at tick 454.5 and the fourth at 606,
    // and halfway between them is sample 222352.956.
    let mut doc = session(48_000);
    midi(&mut doc).ppq = 101;
    put(&mut doc, 0, 0x51, 882_353u32.to_be_bytes()[1..].to_vec());
    put(&mut doc, 0, 0x58, vec![3, 3, 24, 8]);
    refused(&doc, 222_352);
    assert_eq!(begins(&doc, 222_353)?, 254_118);
    // A bar of 75.75 ticks to sample 18000, then a new meter at tick 76, which
    // is sample 18059.4. What is closer counts, wherever the nearest tick is.
    let mut doc = session(48_000);
    midi(&mut doc).ppq = 101;
    put(&mut doc, 0, 0x58, vec![3, 4, 24, 8]);
    put(&mut doc, 76, 0x58, vec![4, 2, 24, 8]);
    for to in [17_900, 17_964, 18_000, 18_029] {
        refused(&doc, to);
    }
    for to in [18_030, 18_059, 18_100] {
        assert_eq!(begins(&doc, to)?, 18_059);
    }
    // Behind the last tick there is, no bar follows.
    let mut doc = session(48_000);
    midi(&mut doc).ppq = 28_800;
    assert!(begins(&doc, 15_372_286_728_091_293_013).is_err());
    Ok(())
}
#[test]
fn the_closest_bar_may_follow_one_cut_short() -> Result<()> {
    let mut doc = session(48_000);
    // Four beats to the bar, and a new meter one beat in.
    put(&mut doc, 480, 0x58, vec![3, 2, 24, 8]);
    doc.move_song_start(50 * 432, Along::Nothing, None)?;
    let song = doc.song.as_ref().unwrap();
    assert_eq!(song.start, 24_000);
    let meters = song.events.iter().filter(|e| e.meta == Some(0x58));
    assert_eq!(
        meters.map(|e| (e.tick, e.data[0])).collect::<Vec<_>>(),
        [(0, 3)]
    );
    Ok(())
}
#[test]
fn new_numbers_leave_midi_as_it_was() -> Result<()> {
    let mut doc = session(48_000);
    midi(&mut doc).format = 0;
    for micros in [[7, 161, 32], [6, 26, 128]] {
        put(&mut doc, 960, 0x51, micros.to_vec());
    }
    let was = doc.clone();
    doc.renumber_bars(1, 1)?;
    assert_eq!(doc, was);
    doc.renumber_bars(1, 9)?;
    assert_eq!((&doc.tracks, &doc.song), (&was.tracks, &was.song));
    doc.move_song_start(0, ALL, Some(3))?;
    assert_eq!((&doc.tracks, &doc.song), (&was.tracks, &was.song));
    assert_eq!(doc.first_bar(), 3);
    Ok(())
}
#[test]
fn bars_get_other_numbers_and_nothing_moves() -> Result<()> {
    let was = session(48_000);
    let mut doc = was.clone();
    assert_eq!(doc.first_bar(), 1);
    // Bar three becomes bar one.
    doc.renumber_bars(3, 1)?;
    assert_eq!(doc.first_bar(), -1);
    assert_eq!(heard(&doc), heard(&was));
    assert_eq!(doc.tracks[0], was.tracks[0]);
    doc.move_song_start(48_000, ALL, Some(17))?;
    assert_eq!(doc.first_bar(), 17);
    // Other edits keep the number.
    doc.change_meter(2, Meter { beats: 3, unit: 4 }, Reach::End, Realign::Meter)?;
    assert_eq!(doc.first_bar(), 17);
    let text = serde_json::to_string(&doc)?;
    assert_eq!(serde_json::from_str::<Session>(&text)?, doc);
    let before = doc.clone();
    assert!(doc.renumber_bars(17, i64::MAX).is_err());
    assert!(doc.renumber_bars(17, 2_000_000).is_err());
    // There is no such bar.
    assert!(doc.renumber_bars(16, 1).is_err());
    assert_eq!(doc, before);
    // A first bar with the number one is not written.
    doc.renumber_bars(17, 1)?;
    let text = serde_json::to_string(&doc)?;
    assert!(!text.contains("bar_offset"), "{text}");
    Ok(())
}
