//! Tracks by ticks go along with the bars, and those by samples stay.
use brotools_engine::{
    Clip, Elastic, FadeShape, Fades, GainPoint, MediaPool, Place, Realign, Result, Session,
    Timebase, Track,
    midi::{Event, MidiTrack, Score},
};
use std::sync::Arc;

const BEAT: u64 = 24_000;

fn track(name: &str, clips: Vec<Clip>) -> Track {
    let mut track = Track::auxiliary(name.into());
    track.routing.auxiliary = false;
    track.clips = clips;
    let point = |n: u64| GainPoint {
        frame: n * BEAT + n,
        gain: n as f32 / 8.,
        step: false,
    };
    track.gain_points = (0..8).map(point).collect();
    track
}
fn clip(start: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: "a.wav".into(),
        right: None,
        start,
        offset: 1_000,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
fn keys(name: &str) -> Track {
    let mut track = track(name, vec![]);
    let mut midi = MidiTrack::empty(480, name);
    let note = |n: u64| {
        let event = |tick, status, velocity| Event {
            tick,
            status,
            meta: None,
            data: vec![60, velocity],
            was: None,
        };
        // None of them stands on a beat.
        [event(n * 480 + 7, 0x90, 100), event(n * 480 + 246, 0x80, 0)]
    };
    let events = Arc::make_mut(&mut midi.events);
    events.splice(1..1, (0..8).flat_map(note));
    events.last_mut().unwrap().tick = 8 * 480;
    track.midi = Some(midi);
    track
}
fn starts(doc: &Session, t: usize) -> Vec<u64> {
    doc.tracks[t].clips.iter().map(|c| c.start).collect()
}
fn points(doc: &Session, t: usize) -> Vec<u64> {
    doc.tracks[t].gain_points.iter().map(|p| p.frame).collect()
}
fn heard(doc: &Session, t: usize) -> Result<Vec<u64>> {
    let score = Score::compile(doc)?;
    Ok(score.notes[t].iter().map(|n| n.start).collect())
}

#[test]
fn continuous_tempo_schedules_notes_after_native_reload() -> Result<()> {
    let mut doc: Session =
        serde_json::from_str(r#"{"version":1,"sample_rate":48000,"tracks":[]}"#)?;
    doc.tracks.push(keys("Piano"));
    doc.continuous_tempo(
        0,
        1920,
        [60., 120.],
        brotools_engine::midi::TempoShape::Linear,
        1,
    )?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("ramp.brotools");
    doc.save_new(&path)?;
    let mut loaded = Session::load(&path)?;
    assert_eq!(
        heard(&loaded, 0)?[2],
        ((967_f64 / 1920.).ln_1p() * 192000.).round() as u64
    );
    loaded.connect_tempo(0, false)?;
    assert_eq!(heard(&loaded, 0)?[2], 96700);
    Ok(())
}

#[test]
fn manual_tempo_leaves_the_conductor_map_ready_to_resume() -> Result<()> {
    use brotools_engine::midi::TempoShape;
    let mut doc: Session =
        serde_json::from_str(r#"{"version":1,"sample_rate":48000,"tracks":[]}"#)?;
    assert_eq!(doc.manual_tempo(), None);
    assert!(doc.set_manual_tempo(Some(0)).is_err());
    assert!(doc.set_manual_tempo(Some(12_000_001)).is_err());
    doc.set_manual_tempo(Some(750_000))?;
    let score = Score::compile(&doc)?;
    assert_eq!(score.frame_at_tick(960)?, 36_000);
    assert!(doc.song.is_none());
    doc.set_manual_tempo(None)?;
    doc.tracks = vec![
        keys("Piano"),
        track("Ticks", vec![clip(BEAT, 100)]),
        track("Samples", vec![clip(BEAT, 100)]),
    ];
    doc.set_timebase(&[1].into(), Timebase::Ticks)?;
    doc.set_tempo(480, Some(600_000))?;
    doc.set_tempo(960, Some(400_000))?;
    let raw = Arc::make_mut(&mut doc.tracks[0].midi.as_mut().unwrap().events);
    let index = raw.iter().position(|e| e.meta == Some(0x51)).unwrap();
    let mut hidden = raw[index].clone();
    hidden.data = 500_000_u32.to_be_bytes()[1..].to_vec();
    raw.insert(index, hidden);
    let original = doc.clone();
    let events = original.tracks[0].midi.as_ref().unwrap().events.clone();
    let notes = heard(&doc, 0)?;
    doc.set_manual_tempo(Some(750_000))?;
    doc.settle(Some(&original))?;
    assert_eq!(starts(&doc, 1), [36_000]);
    assert_eq!(starts(&doc, 2), [BEAT]);
    assert_ne!(heard(&doc, 0)?, notes);
    assert_eq!(Score::compile(&doc)?.tempo_events(), [(0, 0, 750_000)]);
    assert_eq!(doc.tracks[0].midi.as_ref().unwrap().events, events);
    let fixed = doc.clone();
    let mut missing = fixed.clone();
    Arc::make_mut(&mut missing.tracks[0].midi.as_mut().unwrap().events).remove(index);
    assert!(missing.settle(Some(&fixed)).is_err());
    assert!(doc.set_tempo(480, None).is_err());
    assert!(
        doc.tempo_ramp(0, 480, [110., 140.], TempoShape::Linear, 10)
            .is_err()
    );
    assert!(doc.mark_beats(&[], Default::default(), false).is_err());
    assert_eq!(doc, fixed);
    let dir = tempfile::tempdir()?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: doc.sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(dir.path().join("a.wav"), spec)?;
    (0..1100).try_for_each(|_| wav.write_sample(0_i16))?;
    wav.finalize()?;
    let path = dir.path().join("manual.brotools");
    doc.save_new(&path)?;
    let mut reopened = Session::load(&path)?;
    assert_eq!(reopened.manual_tempo(), Some(750_000));
    let before = reopened.clone();
    reopened.set_manual_tempo(None)?;
    reopened.settle(Some(&before))?;
    assert_eq!(
        Score::compile(&reopened)?.tempo_events(),
        Score::compile(&original)?.tempo_events()
    );
    assert_eq!(reopened.tracks[0].midi.as_ref().unwrap().events, events);
    assert_eq!(heard(&reopened, 0)?, notes);
    assert_eq!(starts(&reopened, 1), [BEAT]);
    assert_eq!(reopened.grouping.manual_tempo.micros(), 750_000);
    Ok(())
}

#[test]
fn a_track_by_ticks_keeps_its_bars_and_one_by_samples_its_time() -> Result<()> {
    // Two clips from beat to beat, a crossfade between two more, and a last one.
    let mut clips = vec![
        clip(BEAT + 5, BEAT),
        clip(2 * BEAT + 5, BEAT),
        clip(4 * BEAT, BEAT + 500),
        clip(5 * BEAT, BEAT),
        clip(7 * BEAT + 11, 100),
    ];
    clips[4].props.sync = Some(1_050);
    let all = vec![
        track("Ticks", clips.clone()),
        track("Samples", clips),
        keys("Usual"),
        keys("Held"),
        track(
            "Lanes",
            vec![clip(BEAT + 5, BEAT), clip(2 * BEAT + 5, BEAT)],
        ),
    ];
    let mut doc = Session {
        version: 1,
        sample_rate: 2 * BEAT as u32,
        locations: vec![],
        minimum_frames: None,
        tracks: all,
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        song: Some(serde_json::from_str(r#"{"ppq": 480}"#)?),
        split_stereo: false,
        bar_offset: 0,
    };
    doc.tracks[0].crossfade(None, FadeShape::Linear)?;
    doc.tracks[1].crossfade(None, FadeShape::Linear)?;
    doc.set_timebase(&[0].into(), Timebase::Ticks)?;
    // With a playlist that does not show, which has the same clips.
    doc.new_playlists(&[4].into(), Some("Other"), true)?;
    doc.set_timebase(&[4].into(), Timebase::Ticks)?;
    doc.set_timebase(&[3].into(), Timebase::Samples)?;
    let usual = doc.tracks.iter().map(|t| t.props.timebase.is_some());
    assert_eq!(
        usual.collect::<Vec<_>>(),
        [true, false, false, true, true, false]
    );
    doc.group_clips(&[0].into(), BEAT + 5..3 * BEAT + 5, None)?;
    doc.tracks[3].props.note_clips = true;
    doc.set_tempo(0, Some(500_000))?;
    doc.settle(None)?;
    assert!(!doc.tracks[3].clips.is_empty());
    let was = doc.clone();
    let text = |doc: &Session| serde_json::to_string(doc);

    // A little slower twice, then to 172.4, where no beat lies on a sample, to 75 and back.
    // Each is worked out from the first one.
    let mut last = doc.clone();
    for micros in [502_000, 504_000, 348_000, 800_000, 500_000] {
        doc.set_tempo(0, Some(micros))?;
        doc.settle(Some(&last))?;
        // It is the same from a file.
        doc = serde_json::from_str(&text(&doc)?)?;
        let place = |frame: u64| {
            let long = u128::from(frame) * u128::from(micros);
            u64::try_from((long + 250_000) / 500_000).unwrap()
        };
        let mut wanted = starts(&was, 0).into_iter().map(place).collect::<Vec<_>>();
        wanted[4] = place(7 * BEAT + 61) - 50;
        assert_eq!(starts(&doc, 0), wanted, "{micros}");
        let wanted = points(&was, 0).into_iter().map(place).collect::<Vec<_>>();
        assert_eq!(points(&doc, 0), wanted);
        assert_eq!(points(&doc, 2), wanted);
        let own = &doc.tracks[0].clips;
        let old = &was.tracks[0].clips;
        assert_eq!(
            [0, 1, 3, 4].map(|n| own[n].frames),
            [0, 1, 3, 4].map(|n| old[n].frames)
        );
        // A group reaches from its first clip to the end of its last one.
        let group = own[0].start..own[1].start + own[1].frames;
        assert_eq!([0, 1].map(|n| own[n].span()), [group.clone(), group]);
        // Of clips that overlap now the later one is heard, and the crossfade is as long
        // as it was, or gone.
        assert_eq!(own[1].props.layer > own[0].props.layer, micros < 500_000);
        assert_eq!(own[2].crossfades(&own[3]), micros <= 500_000);
        assert_eq!(starts(&doc, 5), starts(&doc, 4));
        assert_eq!(starts(&doc, 5), starts(&doc, 0)[..2]);
        // What goes by samples stays.
        assert_eq!(doc.tracks[1], was.tracks[1]);
        assert_eq!(points(&doc, 3), points(&was, 3));
        let pairs = heard(&doc, 3)?.into_iter().zip(heard(&was, 3)?);
        assert!(pairs.clone().count() == 8);
        // No tick is closer than half of one.
        let half = micros as u64 * 48 / 480_000 / 2 + 1;
        pairs.for_each(|(a, b)| assert!(a.abs_diff(b) <= half, "{a} {b}"));
        last = doc.clone();
    }
    assert_eq!(text(&doc)?, text(&was)?);

    // Time put into the bars takes along what goes by ticks, and nothing twice.
    let from = Place {
        bar: 1,
        beat: 2,
        tick: 0,
    };
    let to = Place {
        bar: 1,
        beat: 4,
        tick: 0,
    };
    doc.insert_time(from, to, None, Realign::Bars { samples: false })?;
    doc.settle(Some(&was))?;
    let later = starts(&was, 0).into_iter().map(|s| s + 2 * BEAT);
    assert_eq!(starts(&doc, 0), later.collect::<Vec<_>>());
    assert_eq!(starts(&doc, 1), starts(&was, 1));
    assert_eq!(heard(&doc, 3)?, heard(&was, 3)?);
    Ok(())
}

#[test]
fn reclock_matches_picture_without_moving_it_or_the_source() -> Result<()> {
    use brotools_engine::{Shot, Video};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Sync.brotools");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let files = ["A.wav", "B.wav"].map(|name| dir.path().join(name));
    for file in &files {
        let mut wave = hound::WavWriter::create(file, spec)?;
        for n in 0..96000 {
            wave.write_sample(if n == 48000 { 0.75f32 } else { 0. })?;
        }
        wave.finalize()?;
    }
    let mut doc = Session::stems(&path, &files)?;
    doc.bind_media(&path)?;
    doc.tracks.push(keys("Keys"));
    doc.tracks[0].gain_points = vec![GainPoint {
        frame: 48000,
        gain: 1.,
        step: false,
    }]
    .into();
    for (i, left) in [-1., 1.].into_iter().enumerate() {
        doc.tracks[i].pan = Some(brotools_engine::Pan {
            left,
            right: None,
            center: -3.,
        });
    }
    doc.tracks[2].mute = true;
    doc.set_timebase(&[1].into(), Timebase::Ticks)?;
    doc.show_note_clips(2, true)?;
    doc.settle(None)?;
    doc.video = Some(Box::new(Video {
        name: "Picture".into(),
        clips: vec![Shot {
            media: "reference.mov".into(),
            start: 48,
            first: 0,
            count: 100,
            whole: 100,
            pace: [25, 1],
            timing: None,
            muted: false,
        }],
        ..Default::default()
    }));
    let mut pool = MediaPool::default();
    let before = doc.clone();
    assert!(doc.reclock(2001, &path, &mut pool).is_err());
    assert_eq!(doc, before);
    // The first track has already been bent in memory when the one-sample
    // clip on the second track collapses from 250..251 to 250..250.
    let originals = files.each_ref().map(|file| std::fs::read(file).unwrap());
    let mut late = before.clone();
    late.tracks[1].clips[0].start = 250;
    late.tracks[1].clips[0].frames = 1;
    let untouched = late.clone();
    let error = late.reclock(-2000, &path, &mut pool).unwrap_err();
    assert!(error.to_string().contains("erase a clip"), "{error}");
    assert_eq!(late, untouched);
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
    assert_eq!(
        files.each_ref().map(|file| std::fs::read(file).unwrap()),
        originals
    );
    doc.reclock(1000, &path, &mut pool)?;
    doc.settle_in(Some(&before), &path, &mut pool)?;
    assert_eq!(doc.video, before.video);
    assert_eq!(doc.timecode, before.timecode);
    let picture = doc.video.as_ref().unwrap().clips[0].since(25, 48000);
    assert_eq!(picture, 48048);
    assert_eq!(doc.tracks[0].gain_points[0].frame, picture);
    for track in &doc.tracks[..2] {
        assert_eq!(track.clips[0].frames, 96096);
    }
    let score = Score::compile(&doc)?;
    assert_eq!(score.frame_at_tick(960)?, picture);
    assert_eq!(score.notes[2][2].start, score.frame_at_tick(967)?);
    doc.save_new(&path)?;
    let loaded = Session::load(&path)?;
    let mut player = loaded.audition(&path, &mut pool)?;
    player.play();
    let mut out = vec![[0.; 2]; 60000];
    out.chunks_mut(257).for_each(|buf| player.render(buf));
    for channel in 0..2 {
        let peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1[channel].abs().total_cmp(&b.1[channel].abs()))
            .unwrap();
        assert!(peak.1[channel].abs() > 0.3);
        assert_eq!(peak.0, picture as usize);
    }
    for file in files {
        assert_eq!(hound::WavReader::open(file)?.duration(), 96000);
    }
    Ok(())
}

/// Every sound of a stretched clip stays on its beat, also where the tempo changes within
/// it, and nothing is rounded on the way back. What needs more than can be stretched is
/// refused.
#[test]
fn elastic_audio_by_ticks_stays_on_the_beat() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Song.brotools");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    // A click on each beat, from the second of them on.
    let files = ["Kit.L.wav", "Kit.R.wav"].map(|name| dir.path().join(name));
    for file in &files {
        let mut wav = hound::WavWriter::create(file, spec)?;
        for n in 0..12 * BEAT {
            let click = n % BEAT < 40 && n >= BEAT;
            wav.write_sample(if click { 0.8_f32 } else { 0. })?;
        }
        wav.finalize()?;
    }
    let mut doc = Session::stems(&path, &files)?;
    doc.bind_media(&path)?;
    doc.song = Some(serde_json::from_str(r#"{"ppq": 480}"#)?);
    for track in &mut doc.tracks {
        let clip = &mut track.clips[0];
        (clip.start, clip.offset, clip.frames) = (2 * BEAT, 2 * BEAT, 4 * BEAT);
        let mut next = clip.clone();
        (next.start, next.offset) = (6 * BEAT - 200, 6 * BEAT - 200);
        clip.frames += 200;
        next.frames += 200;
        clip.props.sync = Some(3 * BEAT);
        clip.props.line = (0..3)
            .map(|n| GainPoint {
                frame: (2 + n) * BEAT,
                gain: 1.,
                step: false,
            })
            .collect();
        let fades = |c: &Clip, into, out| Fades {
            first: c.offset,
            end: c.offset + c.frames,
            fade_in: into,
            fade_out: out,
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::Linear,
        };
        clip.fades = Some(fades(clip, 0, 400));
        next.fades = Some(fades(&next, 400, 0));
        track.clips.push(next);
    }
    doc.set_elastic(&[0, 1].into(), Some(Elastic::Rhythmic))?;
    doc.set_timebase(&[0, 1].into(), Timebase::Ticks)?;
    doc.set_tempo(0, Some(500_000))?;
    doc.settle(None)?;
    doc.group_clips(&[0, 1].into(), 2 * BEAT..10 * BEAT, None)?;
    let start = doc.clone();
    let mut curved = start.clone();
    curved.continuous_tempo(
        0,
        4800,
        [120., 90.],
        brotools_engine::midi::TempoShape::Linear,
        1,
    )?;
    let mut pool = MediaPool::default();
    curved.settle_in(Some(&start), &path, &mut pool)?;
    let score = Score::compile(&curved)?;
    let mut player = curved.audition(&path, &mut pool)?;
    player.play();
    let mut out = vec![[0.; 2]; score.frame_at_tick(4800)? as usize];
    out.chunks_mut(512).for_each(|block| player.render(block));
    for n in 3..10 {
        let at = score.frame_at_tick(n * 480)? as usize;
        assert!(
            out[at - 80..at + 80].iter().any(|x| x[0].abs() > 0.3),
            "missing beat {n}"
        );
    }
    for live in [true, false] {
        let mut doc = start.clone();
        doc.stretch_live(&[0, 1].into(), live)?;
        doc.new_playlists(&[0].into(), Some("Other"), true)?;
        let was = doc.clone();
        let text = |doc: &Session| serde_json::to_string(doc);
        let mut pool = MediaPool::default();
        let (reserved, watch) = Default::default();
        let quarter = |n: u64| n * 480;
        let mut last = doc.clone();
        for (tick, micros) in [
            (0, Some(400_000)),
            (quarter(3), Some(700_000)),
            (quarter(5) + 7, Some(333_333)),
        ] {
            doc.set_tempo(tick, micros)?;
            doc.settle_in(Some(&last), &path, &mut pool)?;
            // Files change nothing of that.
            let waits = doc.to_render();
            assert_eq!(waits.len(), if live { 0 } else { 6 });
            doc.process_clips(&path, &mut pool, &waits, &reserved, &watch)?;
            assert!(doc.to_render().is_empty());
            doc.settle_in(Some(&last), &path, &mut pool)?;
            doc = serde_json::from_str(&text(&doc)?)?;
            let score = Score::compile(&doc)?;
            let beat = |n| score.frame_at_tick(quarter(n));
            for track in &doc.tracks {
                let [a, b] = &track.clips[..] else {
                    panic!("{:?}", track.clips)
                };
                assert_eq!((a.start, b.start + b.frames), (beat(2)?, beat(10)?));
                assert_eq!(a.span(), beat(2)?..beat(10)?);
                assert!(a.crossfades(b) && a.sync_point() == Some(beat(3)?));
                let place = |p: &GainPoint| a.start + p.frame - a.offset;
                let line = a.props.line.iter().map(place).collect::<Vec<_>>();
                assert_eq!(line, [beat(2)?, beat(3)?, beat(4)?]);
            }
            let mut player = doc.audition(&path, &mut pool)?;
            player.play();
            let mut out = vec![[0f32; 2]; beat(10)? as usize];
            out.chunks_mut(512).for_each(|block| player.render(block));
            for n in 2..10 {
                let near = beat(n)? as usize;
                let loud = |f: &[f32; 2]| f[0].abs().max(f[1].abs()) > 0.3;
                let found = out[near - 400..near + 400].iter().position(loud);
                let at = found.ok_or("no click")?.abs_diff(400);
                assert!(at < 60, "{n} {at}");
            }
            last = doc.clone();
        }
        let before = doc.clone();
        doc.set_tempo(quarter(3), Some(9_000_000))?;
        let far = doc.settle_in(Some(&before), &path, &mut pool);
        assert!(far.unwrap_err().to_string().contains("further"));
        doc = before.clone();
        for tick in [quarter(3), quarter(5) + 7] {
            doc.set_tempo(tick, None)?;
        }
        doc.set_tempo(0, Some(500_000))?;
        doc.settle_in(Some(&before), &path, &mut pool)?;
        assert_eq!(text(&doc)?, text(&was)?);
    }
    Ok(())
}
/// A stretched clip is one clip in the list, before a change of tempo and after it. What is
/// used elsewhere or was removed stays there.
#[test]
fn a_change_of_tempo_leaves_one_clip_in_the_list() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Song.brotools");
    let file = dir.path().join("Kit.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(&file, spec)?;
    (0..12 * BEAT).try_for_each(|n| wav.write_sample(if n % BEAT < 40 { 0.8 } else { 0_f32 }))?;
    wav.finalize()?;
    for live in [true, false] {
        let mut doc = Session::stems(&path, std::slice::from_ref(&file))?;
        doc.bind_media(&path)?;
        doc.song = Some(serde_json::from_str(r#"{"ppq": 480}"#)?);
        let clips = &mut doc.tracks[0].clips;
        clips[0].frames = 4 * BEAT;
        let mut next = clips[0].clone();
        (next.start, next.offset) = (6 * BEAT, 6 * BEAT);
        clips.push(next);
        doc.set_elastic(&[0].into(), Some(Elastic::Rhythmic))?;
        doc.set_timebase(&[0].into(), Timebase::Ticks)?;
        doc.stretch_live(&[0].into(), live)?;
        // The second clip also lies on a track that stays as it is.
        let mut still = track("Still", vec![doc.tracks[0].clips[1].clone()]);
        still.gain_points = [].into();
        doc.tracks.push(still);
        doc.settle(None)?;
        doc.mark_clips();
        let mut pool = MediaPool::default();
        let (reserved, watch) = Default::default();
        for micros in [400_000, 700_000] {
            let before = doc.clone();
            doc.set_tempo(0, Some(micros))?;
            doc.settle_in(Some(&before), &path, &mut pool)?;
            doc.keep_listed(&before);
            let before = doc.clone();
            let waits = doc.to_render();
            doc.process_clips(&path, &mut pool, &waits, &reserved, &watch)?;
            doc.keep_listed(&before);
            assert_eq!((doc.loose.len(), doc.clip_list().len()), (0, 3), "{live}");
        }
        let before = doc.clone();
        doc.set_tempo(0, Some(500_000))?;
        doc.tracks[0].clips.remove(0);
        doc.settle_in(Some(&before), &path, &mut pool)?;
        doc.keep_listed(&before);
        assert_eq!(doc.loose.len(), 1);
    }
    Ok(())
}

#[test]
fn extracting_midi_tracks_uses_trimmed_pages_and_the_tempo_map() -> Result<()> {
    use brotools_engine::{Extraction, Watch};
    use std::collections::BTreeSet;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("melody.brotools");
    let wav = dir.path().join("voice.wav");
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for n in 0..148_800 {
        let (hz, level) = match n {
            0..4800 => (880., 1.),
            4800..110400 => (220., 0.24),
            124800..139200 => (523.251, 0.7),
            _ => (0., 0.),
        };
        let phase = n as f32 * std::f32::consts::TAU * hz / 48000.;
        let sample = (level * 24000. * (phase.sin() + 0.2 * (2. * phase).sin())) as i16;
        writer.write_sample(sample)?;
        writer.write_sample(-sample)?;
    }
    writer.finalize()?;
    let bytes = std::fs::read(&wav)?;
    let mut doc = Session::stems(&path, std::slice::from_ref(&wav))?;
    let clip = &mut doc.tracks[0].clips[0];
    clip.offset = 4800;
    clip.frames = 144000;
    clip.start = BEAT;
    let mut muted = clip.clone();
    muted.start += 144000;
    muted.muted = true;
    doc.tracks[0].clips.push(muted);
    let mut pool = MediaPool::default();
    pool.limit = Some(0);
    doc.compile(&path, &mut pool)?;
    let first = BTreeSet::from([0]);
    let before = doc.clone();
    let off = Watch::default();
    off.cancel();
    assert!(
        doc.extract_midi(&path, &pool, &first, Extraction::Melodic, &off)
            .is_err()
    );
    assert_eq!(doc, before);
    let watch = Watch::default();
    // Clip List sources can be outside the open project's prepared pool.
    let mut cold = MediaPool::default();
    cold.limit = Some(0);
    let mut a = doc.tracks[0].clips[0].clone();
    a.frames = 12_000;
    let mut b = a.clone();
    b.start += BEAT;
    b.offset = 124_800;
    let copied = doc.audio_as_midi(&path, &mut cold, &[a, b], Extraction::Melodic, &watch)?;
    let copied = copied
        .iter()
        .map(|n| (n.tick, n.length, n.key))
        .collect::<Vec<_>>();
    assert_eq!(copied, [(0, 240, 57), (480, 240, 72)]);
    assert_eq!(doc, before);
    let mut drums = doc.clone();
    let guide = keys("Count");
    drums.tracks.push(guide.clone());
    drums.tracks[1].midi.as_mut().unwrap().format = 2;
    let malformed = drums.clone();
    assert!(
        drums
            .extract_midi(&path, &pool, &first, Extraction::Percussive(38), &watch)
            .is_err()
    );
    assert_eq!(drums, malformed);
    drums.tracks[1].midi.as_mut().unwrap().format = 0;
    let prior = heard(&drums, 1)?;
    drums.extract_midi(&path, &pool, &first, Extraction::Percussive(38), &watch)?;
    assert_eq!(drums.tracks[2], guide);
    assert_eq!(heard(&drums, 2)?, prior);
    let notes = &Score::compile(&drums)?.notes[1];
    assert!(
        notes
            .iter()
            .any(|n| n.start.abs_diff(144000) < 480 && n.key == 38),
        "{notes:?}"
    );
    doc.tracks.push(keys("Guide"));
    doc.continuous_tempo(
        0,
        1920,
        [60., 120.],
        brotools_engine::midi::TempoShape::Linear,
        1,
    )?;
    let conductor = doc.tracks[1].clone();
    let made = doc.extract_midi(&path, &pool, &first, Extraction::Melodic, &watch)?;
    assert_eq!(doc.tracks[2], conductor);
    assert_eq!(made, BTreeSet::from([1]));
    assert_eq!(doc.tracks[0], before.tracks[0]);
    assert_eq!(doc.tracks[2].name, "Guide");
    assert!(doc.tracks[1].shows_note_clips());
    assert!(!doc.tracks[1].clips.is_empty());
    let score = Score::compile(&doc)?;
    let notes = &score.notes[1];
    assert_eq!(
        notes.iter().map(|n| n.key).collect::<Vec<_>>(),
        [57, 72],
        "{notes:?}"
    );
    assert!(notes[0].velocity < notes[1].velocity);
    assert!(
        notes[0].start.abs_diff(BEAT) < 1500 && notes[0].stop.abs_diff(129600) < 1500,
        "{notes:?}"
    );
    assert!(
        notes[1].start.abs_diff(144000) < 1500 && notes[1].stop.abs_diff(158400) < 1500,
        "{notes:?}"
    );
    doc.save_new(&path)?;
    let reopened = Session::load(&path)?;
    assert_eq!(heard(&reopened, 1)?, heard(&doc, 1)?);
    assert_eq!(std::fs::read(wav)?, bytes);
    Ok(())
}
