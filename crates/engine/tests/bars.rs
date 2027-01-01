//! Change Meter, through the public session API.
use brotools_engine::{
    Beat, Clip, GainPoint, Location, Meter, Place, Reach, Realign, Result, Session, Shifts, Track,
    midi::{Event, MidiTrack, Score},
};
use std::sync::Arc;

const ALL: Realign = Realign::Bars { samples: true };
const THREE: Meter = Meter { beats: 3, unit: 4 };
const FOUR: Meter = Meter { beats: 4, unit: 4 };

fn clip(start: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: "a.wav".into(),
        right: None,
        start,
        offset: 0,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
/// A note and a clip on every beat of eight bars at 120, a quarter being 480
/// ticks and half a second.
fn session(rate: u32) -> Session {
    let mut audio = Track::auxiliary("Audio".into());
    audio.routing.auxiliary = false;
    let beat = u64::from(rate) / 2;
    audio.clips = (0..32).map(|n| clip(n * beat, beat)).collect();
    let point = |n: u64| GainPoint {
        frame: n * beat,
        gain: n as f32 / 32.,
        step: true,
    };
    audio.gain_points = (0..32).map(point).collect();
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(480, "Keys");
    let note = |n: u64| {
        let key = 36 + n as u8;
        let event = |tick, status, velocity| Event {
            tick,
            status,
            meta: None,
            data: vec![key, velocity],
            was: None,
        };
        [event(n * 480, 0x90, 100), event(n * 480 + 240, 0x80, 0)]
    };
    let events = Arc::make_mut(&mut midi.events);
    events.splice(1..1, (0..32).flat_map(note));
    events.last_mut().unwrap().tick = 32 * 480;
    keys.midi = Some(midi);
    let spot = |number, bar: u64| Location {
        number,
        name: format!("Bar {bar}"),
        start: (bar - 1) * beat * 4,
        end: None,
        comments: String::new(),
        general: Default::default(),
    };
    Session {
        version: 1,
        sample_rate: rate,
        locations: vec![spot(1, 1), spot(2, 3), spot(3, 7)],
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
/// The key and tick of every note.
fn notes(doc: &Session) -> Vec<(u8, u64)> {
    let events = &doc.tracks[1].midi.as_ref().unwrap().events;
    let on = events.iter().filter(|e| e.status == 0x90);
    on.map(|e| (e.data[0] - 36, e.tick)).collect()
}
fn meters(doc: &Session) -> Vec<(u64, u8, u8)> {
    let song = doc.song.as_ref().unwrap();
    let all = song.events.iter().filter(|e| e.meta == Some(0x58));
    all.map(|e| (e.tick, e.data[0], 1 << e.data[1])).collect()
}
/// Notes and clips that began together still do.
fn aligned(doc: &Session, slack: u64) -> Result<()> {
    let score = Score::compile(doc)?;
    for (key, tick) in notes(doc) {
        let at = score.frame_at_tick(tick)?;
        // Each step of the volume names its beat.
        let points = &doc.tracks[0].gain_points;
        let next = points.partition_point(|p| p.frame <= at + slack);
        let heard = points[next - 1].gain * 32.;
        assert_eq!(heard.round() as u8, key, "the volume at {at}");
        let clips = &doc.tracks[0].clips;
        let near = clips.iter().any(|c| c.start.abs_diff(at) <= slack);
        assert!(near, "no clip at note {key}, {at}");
    }
    Ok(())
}

#[test]
fn bars_get_a_meter_and_what_follows_moves_up() -> Result<()> {
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        let was = session(rate);
        let mut doc = was.clone();
        // Two bars of four become two of three, so two beats go.
        assert_eq!(doc.bars_for(3, 2, THREE)?, 3);
        let reach = Reach::Bars { old: 2, new: 2 };
        assert_eq!(doc.change_meter(3, THREE, reach, ALL)?, 5);
        assert_eq!(meters(&doc), [(8 * 480, 3, 4), (14 * 480, 4, 4)]);
        let kept = notes(&doc);
        assert_eq!(kept.len(), 30);
        assert_eq!((kept[13], kept[14]), ((13, 13 * 480), (16, 14 * 480)));
        aligned(&doc, 0)?;
        let beat = u64::from(rate) / 2;
        assert_eq!(doc.tracks[0].clips.len(), 30);
        let spots = doc.locations.iter().map(|l| l.start / beat);
        assert_eq!(spots.collect::<Vec<_>>(), [0, 8, 22]);
        // Three bars of three are longer than two of four by one beat.
        let mut doc = was.clone();
        let reach = Reach::Bars { old: 2, new: 3 };
        assert_eq!(doc.change_meter(3, THREE, reach, ALL)?, 6);
        assert_eq!(notes(&doc)[16], (16, 17 * 480));
        assert_eq!(meters(&doc), [(8 * 480, 3, 4), (17 * 480, 4, 4)]);
        assert_eq!(doc.tracks[0].clips[16].start, 17 * beat);
    }
    Ok(())
}
#[test]
fn the_ruler_alone_leaves_music_in_place() -> Result<()> {
    let mut doc = session(48_000);
    doc.change_meter(5, THREE, Reach::End, Realign::Meter)?;
    let was = doc.clone();
    doc.change_meter(3, THREE, Reach::Bars { old: 1, new: 1 }, Realign::Meter)?;
    // The later change moves up by the missing beat.
    let all = [(8 * 480, 3, 4), (11 * 480, 4, 4), (15 * 480, 3, 4)];
    assert_eq!(meters(&doc), all);
    assert_eq!((&doc.tracks, &doc.locations), (&was.tracks, &was.locations));
    let tempos = |doc: &Session| Score::compile(doc).map(|s| s.tempos());
    assert_eq!(tempos(&doc)?, tempos(&was)?);
    Ok(())
}
#[test]
fn a_meter_can_reach_the_next_one_or_the_end() -> Result<()> {
    let six = Meter { beats: 6, unit: 8 };
    let mut doc = session(48_000);
    doc.change_meter(5, THREE, Reach::Meter, ALL)?;
    assert_eq!(meters(&doc), [(16 * 480, 3, 4)]);
    let mut other = doc.clone();
    // Four bars of four are closest to five of six eighths.
    assert_eq!(doc.change_meter(1, six, Reach::Meter, ALL)?, 6);
    assert_eq!(meters(&doc), [(0, 6, 8), (15 * 480, 3, 4)]);
    aligned(&doc, 0)?;
    other.change_meter(2, six, Reach::End, ALL)?;
    assert_eq!(meters(&other), [(4 * 480, 6, 8)]);
    assert_eq!(notes(&other), notes(&session(48_000)));
    // Back to what it was before leaves no needless change.
    other.change_meter(2, FOUR, Reach::End, ALL)?;
    assert_eq!(meters(&other), []);
    Ok(())
}
#[test]
fn audio_stays_if_it_is_told_to() -> Result<()> {
    let mut doc = session(48_000);
    let was = doc.clone();
    let reach = Reach::Bars { old: 1, new: 1 };
    let only = Realign::Bars { samples: false };
    doc.change_meter(1, THREE, reach, only)?;
    assert_eq!(doc.tracks[0], was.tracks[0]);
    assert_eq!(doc.locations, was.locations);
    assert_eq!(notes(&doc)[3], (4, 3 * 480));
    Ok(())
}
#[test]
fn a_long_note_stays_whole_and_a_clip_is_cut() -> Result<()> {
    let mut doc = session(48_000);
    doc.tracks[0].clips = vec![clip(0, 16 * 24_000)];
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    // The first note sounds for eight beats.
    let off = events.iter().position(|e| e.status == 0x80).unwrap();
    let mut end = events.remove(off);
    end.tick = 8 * 480;
    let at = events.partition_point(|e| e.tick < end.tick);
    events.insert(at, end);
    doc.change_meter(1, THREE, Reach::Bars { old: 1, new: 1 }, ALL)?;
    let score = Score::compile(&doc)?;
    let long = score.notes[1].iter().find(|n| n.key == 36).unwrap();
    assert_eq!((long.start, long.stop), (0, 8 * 24_000));
    let clips = doc.tracks[0].clips.iter();
    let clips = clips.map(|c| (c.start, c.offset, c.frames));
    let parts = [(0, 0, 72_000), (72_000, 96_000, 12 * 24_000)];
    assert_eq!(clips.collect::<Vec<_>>(), parts);
    Ok(())
}
#[test]
fn what_cannot_move_refuses_all_of_it() -> Result<()> {
    let reach = Reach::Bars { old: 1, new: 1 };
    let refused = |doc: &Session, bar, meter, reach, why: &str| {
        let mut next = doc.clone();
        let error = next.change_meter(bar, meter, reach, ALL).unwrap_err();
        assert!(error.to_string().contains(why), "{error}");
        assert_eq!(&next, doc);
    };
    let mut doc = session(48_000);
    refused(&doc, 0, THREE, reach, "count from 1");
    refused(&doc, u64::MAX, THREE, reach, "too far");
    refused(&doc, 1, Meter { beats: 0, unit: 4 }, reach, "a meter has");
    refused(
        &doc,
        1,
        THREE,
        Reach::Bars { old: 0, new: 1 },
        "one or more",
    );
    refused(
        &doc,
        1,
        THREE,
        Reach::Bars { old: 1, new: 0 },
        "one or more",
    );
    let far = Reach::Bars {
        old: 1,
        new: u64::MAX / 2,
    };
    refused(&doc, 1, THREE, far, "past the end");
    doc.tracks[0].clips[20].props.lock.time = true;
    refused(&doc, 1, THREE, reach, "time locked");
    // Behind it nothing moves the clip.
    doc.change_meter(6, THREE, reach, ALL)?;
    doc.tracks[0].clips.last_mut().unwrap().props.lock.edit = true;
    refused(&doc, 6, FOUR, reach, "edit locked");
    doc.allow_locked(|d| d.change_meter(6, FOUR, reach, ALL))?;
    Ok(())
}
#[test]
fn controllers_of_a_cut_beat_still_count() -> Result<()> {
    let mut doc = session(48_000);
    let event = |tick, status, data: &[u8]| Event {
        tick,
        status,
        meta: None,
        data: data.to_vec(),
        was: None,
    };
    // The pedal goes down in the third beat and up in the fourth, and a bank
    // is chosen ahead of a program and another one behind it.
    let new = [
        event(970, 0xb0, &[64, 127]),
        event(1450, 0xb0, &[64, 0]),
        event(1460, 0xb0, &[0, 1]),
        event(1470, 0xc0, &[5]),
        event(1480, 0xe0, &[0, 10]),
        event(1490, 0xe0, &[0, 64]),
        event(1500, 0xb0, &[0, 2]),
    ];
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    for e in new {
        let at = events.partition_point(|x| x.tick <= e.tick);
        events.insert(at, e);
    }
    doc.change_meter(1, THREE, Reach::Bars { old: 1, new: 1 }, ALL)?;
    let events = &doc.tracks[1].midi.as_ref().unwrap().events;
    let there = events.iter().filter(|e| e.tick == 1440);
    let there = there
        .map(|e| (e.status, e.data.clone()))
        .collect::<Vec<_>>();
    let wanted = [
        (0xb0, vec![64, 0]),
        (0xb0, vec![0, 1]),
        (0xc0, vec![5]),
        (0xe0, vec![0, 64]),
        (0xb0, vec![0, 2]),
        // The first note of the next bar comes behind them.
        (0x90, vec![40, 100]),
    ];
    assert_eq!(there, wanted);
    Ok(())
}
#[test]
fn a_pedal_that_goes_up_in_a_cut_ends_its_notes() -> Result<()> {
    let mut doc = session(48_000);
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    // It goes up and down again in the beat that is cut.
    for (tick, value) in [(970, 127), (1450, 0), (1500, 127), (2400, 0)] {
        let pedal = Event {
            tick,
            status: 0xb0,
            meta: None,
            data: vec![64, value],
            was: None,
        };
        let at = events.partition_point(|x| x.tick <= tick);
        events.insert(at, pedal);
    }
    doc.change_meter(1, THREE, Reach::Bars { old: 1, new: 1 }, ALL)?;
    let score = Score::compile(&doc)?;
    let stop = |key| score.notes[1].iter().find(|n| n.key == key).unwrap().stop;
    // The third note ends at the cut. The fifth, now there, is held a beat.
    assert_eq!((stop(38), stop(40)), (3 * 24_000, 4 * 24_000));
    Ok(())
}
#[test]
fn bars_that_no_tick_can_end_are_refused() -> Result<()> {
    let mut doc = session(48_000);
    doc.tracks[1].midi.as_mut().unwrap().ppq = 100;
    let was = doc.clone();
    let meter = Meter { beats: 3, unit: 32 };
    // One bar is 37.5 ticks, two are 75.
    let one = doc.change_meter(1, meter, Reach::Bars { old: 1, new: 1 }, Realign::Meter);
    let error = one.unwrap_err().to_string();
    assert!(error.contains("no tick"), "{error}");
    assert_eq!(doc, was);
    let two = Reach::Bars { old: 1, new: 2 };
    assert_eq!(doc.change_meter(1, meter, two, Realign::Meter)?, 3);
    assert_eq!(meters(&doc), [(0, 3, 32), (75, 4, 4)]);
    Ok(())
}
#[test]
fn the_meter_behind_comes_back_as_it_was() -> Result<()> {
    let one = Reach::Bars { old: 1, new: 1 };
    let mut doc = session(48_000);
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let data = vec![4, 7, 12, 8];
    let first = Event {
        tick: 0,
        status: 0xff,
        meta: Some(0x58),
        data: data.clone(),
        was: None,
    };
    Arc::make_mut(&mut midi.events).insert(0, first);
    // Its bars have 60 ticks, so the second note moves by 1380.
    let mut moved = doc.clone();
    moved.change_meter(1, THREE, one, Realign::Bars { samples: false })?;
    assert_eq!(notes(&moved)[1], (1, 480 + 1380));
    doc.change_meter(1, THREE, one, Realign::Meter)?;
    assert_eq!(meters(&doc), [(0, 3, 4), (1440, 4, 128)]);
    let events = &doc.song.as_ref().unwrap().events;
    let last = events.iter().rfind(|e| e.meta == Some(0x58)).unwrap();
    assert_eq!(last.data, data);
    Ok(())
}
#[test]
fn a_meter_with_bytes_of_its_own_ends_where_it_did() -> Result<()> {
    let mut doc = session(48_000);
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let data = [[4, 2, 12, 8], [3, 2, 24, 8], [4, 2, 24, 8]];
    for (tick, data) in [0, 1920, 3360].into_iter().zip(data) {
        let sign = Event {
            tick,
            status: 0xff,
            meta: Some(0x58),
            data: data.to_vec(),
            was: None,
        };
        let at = events.partition_point(|x| x.tick < tick);
        events.insert(at, sign);
    }
    // Bars 2 and 3 get the meter of the first, which clicks otherwise.
    doc.change_meter(2, FOUR, Reach::Bars { old: 2, new: 2 }, ALL)?;
    let events = &doc.song.as_ref().unwrap().events;
    let signs = events.iter().filter(|e| e.meta == Some(0x58));
    let signs = signs.map(|e| (e.tick, &e.data[..])).collect::<Vec<_>>();
    assert_eq!(signs, [(0, &data[0][..]), (5760, &data[2][..])]);
    Ok(())
}
#[test]
fn a_bar_behind_a_short_one_keeps_its_place() -> Result<()> {
    let mut doc = session(48_000);
    let sign = Event {
        tick: 960,
        status: 0xff,
        meta: Some(0x58),
        data: THREE_BYTES.to_vec(),
        was: None,
    };
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let at = events.partition_point(|x| x.tick < 960);
    events.insert(at, sign);
    // The first bar has only two beats. The second gets the meter of the first.
    doc.change_meter(2, FOUR, Reach::Bars { old: 1, new: 1 }, ALL)?;
    assert_eq!(meters(&doc), [(960, 4, 4), (960 + 1920, 3, 4)]);
    let was = doc.clone();
    // What is so already changes nothing.
    let same = Reach::Bars { old: 1, new: 1 };
    assert_eq!(doc.change_meter(2, FOUR, same, ALL)?, 3);
    assert_eq!(doc, was);
    Ok(())
}
fn at(bar: u64, beat: u32) -> Place {
    let tick = 0;
    Place { bar, beat, tick }
}
#[test]
fn mixed_clip_groups_keep_their_edges_when_time_changes() -> Result<()> {
    let mut doc = session(48000);
    doc.show_note_clips(1, true)?;
    doc.settle(None)?;
    let before = doc.clone();
    doc.group_clips(&[0, 1].into(), 0..32 * 24000, Some("Band"))?;
    doc.settle(Some(&before))?;
    let check = |s: &Session, expected: u64| {
        let whole = s.whole_clips(&[(0, 0)].into()).unwrap();
        assert_eq!(
            whole.len(),
            s.tracks.iter().map(|t| t.clips.len()).sum::<usize>()
        );
        for track in &s.tracks {
            for clip in &track.clips {
                assert_eq!(clip.props.groups.len(), 2);
                assert_eq!(clip.span(), 0..expected, "{} at {}", track.name, clip.start);
            }
        }
    };
    check(&doc, 32 * 24000);
    let mut slower = doc.clone();
    slower.set_tempo(0, Some(750000))?;
    slower.settle(Some(&doc))?;
    check(&slower, 32 * 36000);
    let mut cut = doc.clone();
    cut.cut_time(at(3, 1), at(5, 1), ALL)?;
    cut.settle(Some(&doc))?;
    check(&cut, 24 * 24000);
    assert_eq!(notes(&cut).len(), 24);
    let loaded: Session = serde_json::from_slice(&serde_json::to_vec(&cut)?)?;
    check(&loaded, 24 * 24000);
    let mut inserted = doc.clone();
    inserted.insert_time(at(3, 1), at(5, 1), None, ALL)?;
    inserted.settle(Some(&doc))?;
    check(&inserted, 40 * 24000);
    assert_eq!(notes(&inserted).len(), 32);
    let mut samples = doc.clone();
    samples.cut_frames(
        8 * 24000..16 * 24000,
        Shifts {
            rulers: true,
            notes: true,
            samples: true,
        },
    )?;
    samples.settle(Some(&doc))?;
    check(&samples, 24 * 24000);
    Ok(())
}

#[test]
fn time_goes_in_and_comes_out_again() -> Result<()> {
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        let was = session(rate);
        let mut doc = was.clone();
        let beat = u64::from(rate) / 2;
        assert_eq!(
            doc.insert_time(at(3, 1), at(7, 1), None, ALL)?,
            3840..11_520
        );
        assert_eq!(notes(&doc)[7], (7, 7 * 480));
        assert_eq!(notes(&doc)[8], (8, 24 * 480));
        assert_eq!(doc.tracks[0].clips[8].start, 24 * beat);
        assert_eq!(doc.locations[1].start, 24 * beat);
        assert!(
            doc.tracks[0]
                .clips
                .iter()
                .all(|c| c.start + c.frames <= 8 * beat || c.start >= 24 * beat)
        );
        doc.cut_time(at(3, 1), at(7, 1), ALL)?;
        assert_eq!(notes(&doc), notes(&was));
        assert_eq!(doc.tracks[0].clips, was.tracks[0].clips);
        assert_eq!(doc.locations, was.locations);
        aligned(&doc, 0)?;
        // Two beats from within a bar, with what is in them.
        doc.cut_time(at(1, 3), at(2, 1), ALL)?;
        assert_eq!(notes(&doc)[2], (4, 2 * 480));
        assert_eq!(doc.tracks[0].clips.len(), 30);
        aligned(&doc, 0)?;
    }
    Ok(())
}
#[test]
fn new_time_gets_a_meter_of_its_own() -> Result<()> {
    let mut doc = session(48_000);
    // Closest to bars 3 and 5, and two bars of four are three of three.
    let new = doc.insert_time(at(2, 4), at(5, 1), Some(THREE), ALL)?;
    assert_eq!(new, 3840..3840 + 9 * 480);
    assert_eq!(meters(&doc), [(8 * 480, 3, 4), (17 * 480, 4, 4)]);
    assert_eq!(notes(&doc)[8], (8, 17 * 480));
    // Time ahead of a change is counted as the bars behind it.
    let mut doc = session(48_000);
    doc.change_meter(3, THREE, Reach::End, ALL)?;
    doc.insert_time(at(3, 1), at(5, 1), None, ALL)?;
    assert_eq!(meters(&doc), [(8 * 480, 3, 4), (14 * 480, 3, 4)]);
    Ok(())
}
#[test]
fn meters_in_a_cut_go_with_it() -> Result<()> {
    let mut was = session(48_000);
    was.change_meter(3, THREE, Reach::End, ALL)?;
    for realign in [ALL, Realign::Bars { samples: false }, Realign::Meter] {
        let cut = |from, to| -> Result<Session> {
            let mut doc = was.clone();
            doc.cut_time(from, to, realign)?;
            Ok(doc)
        };
        // The change lies inside, or where the cut begins.
        let doc = cut(at(2, 1), at(4, 1))?;
        assert_eq!(meters(&doc), []);
        match realign {
            Realign::Meter => assert_eq!(doc.tracks, was.tracks),
            _ => assert_eq!(notes(&doc)[4], (11, 4 * 480)),
        }
        assert_eq!(meters(&cut(at(3, 1), at(4, 1))?), []);
        // One where the cut ends is behind it.
        assert_eq!(meters(&cut(at(2, 1), at(3, 1))?), [(4 * 480, 3, 4)]);
    }
    // Ahead of the first bar no other meter counts.
    let mut doc = session(48_000);
    doc.change_meter(1, THREE, Reach::End, ALL)?;
    doc.change_meter(3, FOUR, Reach::End, ALL)?;
    doc.cut_time(at(1, 1), at(4, 1), ALL)?;
    assert_eq!(meters(&doc), [(0, 3, 4)]);
    Ok(())
}
const EVERY: Shifts = Shifts {
    rulers: true,
    notes: true,
    samples: true,
};
#[test]
fn time_in_samples_moves_audio_by_exactly_that() -> Result<()> {
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        let was = session(rate);
        let beat = u64::from(rate) / 2;
        let half = u64::from(rate) / (4 * 480) + 1;
        for long in [beat * 3, 10_007, 9_990, 777] {
            let mut doc = was.clone();
            let range = 8 * beat..8 * beat + long;
            doc.insert_frames(range.clone(), EVERY)?;
            let start = |d: &Session, n: usize| d.tracks[0].clips[n].start;
            assert_eq!(
                (start(&doc, 7), start(&doc, 8)),
                (7 * beat, 8 * beat + long)
            );
            assert_eq!(doc.locations[1].start, 8 * beat + long);
            aligned(&doc, half)?;
            doc.cut_frames(range, EVERY)?;
            assert_eq!(notes(&doc), notes(&was));
            assert_eq!(doc.tracks[0].clips, was.tracks[0].clips);
            assert_eq!(doc.tracks[0].gain_points, was.tracks[0].gain_points);
            assert_eq!(doc.locations, was.locations);
        }
    }
    Ok(())
}
#[test]
fn a_cut_is_the_opposite_of_an_insert_at_any_sample() -> Result<()> {
    let mut dice = Dice(0xcafe);
    let mut refused = 0;
    for turn in 0..300 {
        let rate = [44_100, 48_000, 192_000][turn % 3];
        let mut was = session(rate);
        was.set_tempo(0, Some(300_000 + dice.roll(500_000) as u32))?;
        let change = (4 + dice.roll(20)) * 480;
        was.set_tempo(change, Some(200_000 + dice.roll(900_000) as u32))?;
        was.change_meter(4, THREE, Reach::End, Realign::Meter)?;
        // Every other time right where the tempo changes.
        let from = match turn % 2 {
            0 => dice.roll(u64::from(rate) * 12),
            _ => Score::compile(&was)?.frame_at_tick(change)?,
        };
        let range = from..from + 200 + dice.roll(u64::from(rate) * 5);
        let mut doc = was.clone();
        if let Err(e) = doc.insert_frames(range.clone(), EVERY) {
            assert!(
                turn % 2 == 0 && e.to_string().contains("tempo changes"),
                "{e}"
            );
            assert_eq!(doc, was);
            refused += 1;
            continue;
        }
        assert_eq!(notes(&doc).len(), 32);
        doc.cut_frames(range.clone(), EVERY)?;
        assert_eq!(notes(&doc), notes(&was), "{range:?} at {rate}");
        assert_eq!((&doc.song, &doc.locations), (&was.song, &was.locations));
    }
    assert!(refused < 5, "{refused}");
    Ok(())
}
#[test]
fn rulers_notes_and_audio_move_on_their_own() -> Result<()> {
    let mut was = session(48_000);
    was.set_tempo(8 * 480, Some(400_000))?;
    let tempos = |d: &Session| -> Result<Vec<u64>> {
        Ok(Score::compile(d)?.tempos().iter().map(|t| t.0).collect())
    };
    let old = tempos(&was)?;
    let none = Shifts {
        rulers: false,
        notes: false,
        samples: false,
    };
    // Two beats at the start of the second bar.
    let range = 96_000..144_000;
    let put = |shifts| -> Result<Session> {
        let mut doc = was.clone();
        doc.insert_frames(range.clone(), shifts)?;
        Ok(doc)
    };
    assert!(put(none).is_err());
    let doc = put(Shifts {
        rulers: true,
        ..none
    })?;
    assert_eq!((notes(&doc), &doc.tracks[0]), (notes(&was), &was.tracks[0]));
    // It was in the third bar, at sample 192000.
    assert_eq!(tempos(&doc)?.last(), Some(&240_000));
    let doc = put(Shifts {
        notes: true,
        ..none
    })?;
    assert_eq!(
        (tempos(&doc)?, &doc.tracks[0]),
        (old.clone(), &was.tracks[0])
    );
    assert_eq!(notes(&doc)[4], (4, 6 * 480));
    let doc = put(Shifts {
        samples: true,
        ..none
    })?;
    assert_eq!((notes(&doc), tempos(&doc)?), (notes(&was), old));
    assert_eq!(doc.tracks[0].clips[4].start, 144_000);
    Ok(())
}
#[test]
fn a_note_at_a_new_tempo_outlasts_insert_and_cut() -> Result<()> {
    let mut was = session(48_000);
    // A tick lasts 50 samples ahead of the second note and 20 from it on.
    was.set_tempo(480, Some(200_000))?;
    let mut doc = was.clone();
    let range = 24_000..24_065;
    doc.insert_frames(range.clone(), EVERY)?;
    assert_eq!(notes(&doc)[1], (1, 481));
    doc.cut_frames(range, EVERY)?;
    assert_eq!(notes(&doc), notes(&was));
    Ok(())
}
#[test]
fn notes_alone_are_heard_that_much_later() -> Result<()> {
    let mut was = session(48_000);
    // Half as fast from the third note on.
    was.set_tempo(960, Some(1_000_000))?;
    let shifts = Shifts {
        rulers: false,
        ..EVERY
    };
    let heard = |d: &Session, n: usize| Score::compile(d)?.frame_at_tick(notes(d)[n].1);
    let mut doc = was.clone();
    doc.insert_frames(0..24_000, shifts)?;
    assert_eq!(notes(&doc)[3], (3, 1680));
    for n in 0..32 {
        assert_eq!(heard(&doc, n)?, heard(&was, n)? + 24_000);
    }
    doc.cut_frames(0..24_000, shifts)?;
    assert_eq!(notes(&doc), notes(&was));
    Ok(())
}
#[test]
fn notes_alone_never_land_in_the_time_ahead_of_them() -> Result<()> {
    let only = Shifts {
        rulers: false,
        ..EVERY
    };
    let mut dice = Dice(0xbeef);
    for turn in 0..300 {
        let mut was = session([44_100, 48_000, 96_000][turn % 3]);
        let change = (1 + dice.roll(20)) * 240;
        was.set_tempo(change, Some(150_000 + dice.roll(900_000) as u32))?;
        let from = dice.roll(100_000);
        let range = from..from + 200 + dice.roll(100_000);
        let mut doc = was.clone();
        // Notes of a faster place may not fit into a slower one.
        if doc.insert_frames(range.clone(), only).is_err() {
            assert_eq!(doc, was);
            continue;
        }
        assert_eq!(notes(&doc).len(), notes(&was).len());
        let score = Score::compile(&doc)?;
        let ticks = score.tick_at_frame(range.start)?..score.tick_at_frame(range.end)?;
        assert!(
            notes(&doc).iter().all(|n| !ticks.contains(&n.1)),
            "{range:?}"
        );
        if doc.cut_frames(range, only).is_ok() {
            assert_eq!(notes(&doc).len(), notes(&was).len());
        }
    }
    Ok(())
}
#[test]
fn a_moved_note_starts_where_the_new_time_ends() -> Result<()> {
    let mut was = session(48_000);
    was.set_tempo(480, Some(200_000))?;
    let only = Shifts {
        rulers: false,
        ..EVERY
    };
    // The first note is the closest to sample 20. Heard 24080 samples later it
    // would be at tick 484, and a cut goes on to 485.
    let mut doc = was.clone();
    doc.insert_frames(20..24_100, only)?;
    assert_eq!(notes(&doc)[0], (0, 485));
    doc.cut_frames(20..24_100, only)?;
    assert_eq!(notes(&doc), notes(&was));
    Ok(())
}
#[test]
fn what_precedes_the_place_stays_with_notes_alone() -> Result<()> {
    let only = Shifts {
        rulers: false,
        ..EVERY
    };
    let mut doc = session(48_000);
    let new = [
        (0, 0xc0, vec![5]),
        (100, 0xb0, vec![64, 127]),
        (200, 0xb0, vec![64, 0]),
    ];
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    for (tick, status, data) in new {
        let at = events.partition_point(|x| x.tick <= tick);
        let event = Event {
            tick,
            status,
            meta: None,
            data,
            was: None,
        };
        events.insert(at, event);
    }
    let there = |doc: &Session| {
        let events = &doc.tracks[1].midi.as_ref().unwrap().events;
        let own = events.iter().filter(|e| matches!(e.status, 0xb0 | 0xc0));
        own.map(|e| e.tick).collect::<Vec<_>>()
    };
    doc.insert_frames(24_000..48_000, only)?;
    assert_eq!(there(&doc), [0, 100, 200]);
    doc.cut_frames(24_000..48_000, only)?;
    assert_eq!(there(&doc), [0, 100, 200]);
    Ok(())
}
#[test]
fn a_cut_right_behind_a_new_tempo_spares_the_note_at_it() -> Result<()> {
    let mut was = session(48_000);
    was.set_tempo(480, Some(200_000))?;
    let mut doc = was.clone();
    doc.cut_frames(24_020..24_100, EVERY)?;
    assert_eq!(notes(&doc)[1], (1, 480));
    assert_eq!(notes(&doc).len(), notes(&was).len());
    let mut doc = was.clone();
    doc.insert_frames(24_020..34_020, EVERY)?;
    assert_eq!(notes(&doc)[1], (1, 480));
    doc.cut_frames(24_020..34_020, EVERY)?;
    assert_eq!(notes(&doc), notes(&was));
    Ok(())
}
/// The only notes of a very finely timed track.
fn fine(all: &[(u64, u64)]) -> Session {
    let mut doc = session(48_000);
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    midi.ppq = 32_000;
    let events = Arc::make_mut(&mut midi.events);
    events.retain(|e| e.status == 0xff);
    for (tick, status) in all.iter().flat_map(|n| [(n.0, 0x90), (n.1, 0x80)]) {
        let event = Event {
            tick,
            status,
            meta: None,
            data: vec![60, 100],
            was: None,
        };
        let at = events.partition_point(|x| x.tick <= tick);
        events.insert(at, event);
    }
    doc
}
#[test]
fn no_note_loses_its_sound() -> Result<()> {
    let heard = |doc: &Session| -> Result<Vec<_>> {
        let score = Score::compile(doc)?;
        Ok(score.notes[1].iter().map(|n| (n.start, n.stop)).collect())
    };
    let refused = |mut doc: Session, range, shifts| {
        let was = doc.clone();
        let error = doc.cut_frames(range, shifts).unwrap_err().to_string();
        assert!(error.contains("too short"), "{error}");
        assert_eq!(doc, was);
    };
    // It would play from sample 2 to 2.
    let doc = fine(&[(4, 5)]);
    assert_eq!(heard(&doc)?, [(3, 4)]);
    refused(doc, 1..2, EVERY);
    // Another note that would be heard for the first time makes up for nothing.
    let doc = fine(&[(4, 5), (6, 7)]);
    assert_eq!(heard(&doc)?, [(3, 4), (5, 5)]);
    refused(doc, 1..2, EVERY);
    // A faster tempo reaches a note that stays where it is.
    let mut doc = fine(&[(2, 3)]);
    doc.set_tempo(0, Some(1_000_000))?;
    doc.set_tempo(8, Some(500_000))?;
    assert_eq!(heard(&doc)?, [(3, 5)]);
    let rulers = Shifts {
        rulers: true,
        notes: false,
        samples: false,
    };
    refused(doc, 0..12, rulers);
    // A note that was silent before stops no edit.
    let mut doc = fine(&[(6, 7)]);
    doc.cut_frames(100..200, EVERY)?;
    Ok(())
}
#[test]
fn the_last_key_in_a_cut_counts_on_whatever_track() -> Result<()> {
    let mut doc = session(48_000);
    let mut other = doc.tracks[1].clone();
    other.name = "Other".into();
    doc.tracks.push(other);
    let mut key = |track: usize, tick, sharps| {
        let midi = doc.tracks[track].midi.as_mut().unwrap();
        let events = Arc::make_mut(&mut midi.events);
        let event = Event {
            tick,
            status: 0xff,
            meta: Some(0x59),
            data: vec![sharps, 0],
            was: None,
        };
        let at = events.partition_point(|x| x.tick <= tick);
        events.insert(at, event);
    };
    key(1, 1100, 1);
    key(2, 1000, 2);
    let keys = |doc: &Session| {
        let all = doc.tracks[1..].iter().enumerate();
        let all = all.flat_map(|(i, t)| {
            let events = t.midi.as_ref().unwrap().events.iter();
            let keys = events.filter(|e| e.meta == Some(0x59));
            keys.map(move |e| (i, e.tick, e.data[0]))
                .collect::<Vec<_>>()
        });
        all.collect::<Vec<_>>()
    };
    let mut next = doc.clone();
    next.cut_time(at(1, 3), at(1, 4), ALL)?;
    assert_eq!(keys(&next), [(0, 960, 1)]);
    // One that cannot be read counts for nothing and stays.
    let mut next = doc.clone();
    let midi = next.tracks[2].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let odd = Event {
        tick: 1200,
        status: 0xff,
        meta: Some(0x59),
        data: vec![9],
        was: None,
    };
    let n = events.partition_point(|x| x.tick <= 1200);
    events.insert(n, odd);
    next.cut_time(at(1, 3), at(1, 4), ALL)?;
    let left = keys(&next);
    assert!(left.contains(&(0, 960, 1)) && left.len() == 2, "{left:?}");
    // One right behind the cut counts more than any in it.
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let n = events.partition_point(|x| x.tick <= 1440);
    let data = vec![3, 0];
    let (tick, status, meta) = (1440, 0xff, Some(0x59));
    let event = Event {
        tick,
        status,
        meta,
        data,
        was: None,
    };
    events.insert(n, event);
    doc.cut_time(at(1, 3), at(1, 4), ALL)?;
    assert_eq!(keys(&doc), [(0, 960, 3)]);
    Ok(())
}
#[test]
fn time_ahead_of_bar_one_moves_bar_one() -> Result<()> {
    let mut doc = session(48_000);
    let one = Beat {
        place: at(1, 1),
        meter: FOUR,
    };
    doc.identify_beat(48_000..48_000, one, one)?;
    let was = doc.clone();
    let start = |d: &Session| d.song.as_ref().unwrap().start;
    doc.insert_frames(100..1_107, EVERY)?;
    assert_eq!((start(&doc), notes(&doc)), (49_007, notes(&was)));
    doc.cut_frames(100..1_107, EVERY)?;
    assert_eq!(start(&doc), 48_000);
    // Half a second ahead of it, and its first beat.
    doc.cut_frames(24_000..72_000, EVERY)?;
    assert_eq!((start(&doc), notes(&doc)[0]), (24_000, (1, 0)));
    let mut doc = was.clone();
    let alone = Shifts {
        notes: false,
        ..EVERY
    };
    assert!(doc.insert_frames(100..200, alone).is_err());
    let only = Shifts {
        rulers: false,
        ..EVERY
    };
    assert!(doc.insert_frames(24_000..72_000, only).is_err());
    assert!(doc.cut_frames(100..200, alone).is_err());
    assert_eq!(doc, was);
    Ok(())
}
#[test]
fn time_that_cannot_change_refuses_all_of_it() -> Result<()> {
    let mut doc = session(48_000);
    let was = doc.clone();
    let error = doc.cut_time(at(3, 1), at(3, 1), ALL).unwrap_err();
    assert!(error.to_string().contains("later place"), "{error}");
    let zero = Meter { beats: 0, unit: 4 };
    assert!(
        doc.insert_time(at(1, 1), at(2, 1), Some(zero), ALL)
            .is_err()
    );
    assert_eq!(doc, was);
    doc.tracks[0].clips[20].props.lock.time = true;
    let was = doc.clone();
    assert!(doc.insert_time(at(1, 1), at(2, 1), None, ALL).is_err());
    assert!(doc.cut_time(at(1, 1), at(2, 1), ALL).is_err());
    assert_eq!(doc, was);
    Ok(())
}
const THREE_BYTES: [u8; 4] = [3, 2, 24, 8];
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
fn notes_and_audio_stay_together_through_any_changes() -> Result<()> {
    let mut dice = Dice(0xbeef);
    for turn in 0..300 {
        let rate = [44_100, 48_000, 192_000][turn % 3];
        let mut doc = session(rate);
        // A tempo of its own behind bar 3, where the audio is laid out anew.
        doc.set_tempo(8 * 480, Some(300_000 + dice.roll(400_000) as u32))?;
        let score = Score::compile(&doc)?;
        let at = |n: u64| score.frame_at_tick(n * 480);
        let clips = (0..32).map(|n| Ok(clip(at(n)?, at(n + 1)? - at(n)?)));
        doc.tracks[0].clips = clips.collect::<Result<_>>()?;
        let mut points = doc.tracks[0].gain_points.to_vec();
        for (n, p) in points.iter_mut().enumerate() {
            p.frame = at(n as u64)?;
        }
        doc.tracks[0].gain_points = points.into();
        for done in 1..=3 {
            let meter = Meter {
                beats: 1 + dice.roll(7) as u8,
                unit: [2, 4][dice.roll(2) as usize],
            };
            let bar = 1 + dice.roll(6);
            let old = 1 + dice.roll(3);
            let new = doc.bars_for(bar, old, meter)?;
            let end = doc.change_meter(bar, meter, Reach::Bars { old, new }, ALL)?;
            assert_eq!(end, bar + new);
            // Each change rounds what moves to a sample once.
            aligned(&doc, done)?;
        }
    }
    Ok(())
}
#[test]
fn a_changed_meter_names_the_right_places() -> Result<()> {
    let mut doc = session(48_000);
    doc.change_meter(2, THREE, Reach::Bars { old: 1, new: 1 }, ALL)?;
    // Bar 3 now begins at beat 7.
    let place = Place {
        bar: 3,
        beat: 1,
        tick: 0,
    };
    let beat = Beat { place, meter: FOUR };
    doc.identify_beat(200_000..200_000, beat, beat)?;
    assert_eq!(Score::compile(&doc)?.frame_at_tick(7 * 480)?, 200_000);
    Ok(())
}
#[test]
fn keys_and_spread_tempos_go_along() -> Result<()> {
    let mut doc = session(48_000);
    let place = |bar| Beat {
        place: Place {
            bar,
            beat: 1,
            tick: 0,
        },
        meter: FOUR,
    };
    // The bars from the third on meet their samples by a spread step.
    doc.identify_beat(192_000..420_007, place(3), place(5))?;
    let steps = |d: &Session| d.song.as_ref().unwrap().spread.clone();
    let was = steps(&doc);
    assert!(!was.is_empty());
    let midi = doc.tracks[1].midi.as_mut().unwrap();
    let events = Arc::make_mut(&mut midi.events);
    let key = |tick, sharps| Event {
        tick,
        status: 0xff,
        meta: Some(0x59),
        data: vec![sharps, 0],
        was: None,
    };
    for e in [
        key(0, 1),
        key(2 * 480, 2),
        key(3 * 480, 3),
        key(24 * 480, 4),
    ] {
        let at = events.partition_point(|x| x.tick <= e.tick);
        events.insert(at.min(events.len() - 1), e);
    }
    let keys = |doc: &Session| {
        let events = &doc.tracks[1].midi.as_ref().unwrap().events;
        let all = events.iter().filter(|e| e.meta == Some(0x59));
        all.map(|e| (e.tick / 480, e.data[0])).collect::<Vec<_>>()
    };
    // The first bar loses its last two beats, and gets them back.
    let two = Meter { beats: 2, unit: 4 };
    let one = Reach::Bars { old: 1, new: 1 };
    doc.change_meter(1, two, one, ALL)?;
    assert_eq!(keys(&doc), [(0, 1), (2, 3), (22, 4)]);
    let less = was.iter().map(|t| t - 960).collect::<Vec<_>>();
    assert_eq!(steps(&doc), less);
    doc.change_meter(1, FOUR, one, ALL)?;
    assert_eq!(keys(&doc), [(0, 1), (4, 3), (24, 4)]);
    assert_eq!(steps(&doc), was);
    let score = Score::compile(&doc)?;
    assert_eq!(score.frame_at_tick(8 * 480)?, 192_000);
    assert_eq!(score.frame_at_tick(16 * 480)?, 420_007);
    Ok(())
}
