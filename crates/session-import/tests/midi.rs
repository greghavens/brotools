use brotools_engine::{
    History, Result, Session,
    midi::{NoteEdit, Score},
};
use brotools_session_import::{convert, export_midi, read_midi};
use std::{fs, sync::Arc};

fn file(events: &[u8]) -> Vec<u8> {
    let mut b = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    b.extend((events.len() as u32).to_be_bytes());
    b.extend(events);
    b
}

#[test]
fn malformed_files_leave_originals_and_destination_untouched() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("bad.mid");
    let target = root.path().join("new");
    let valid = file(&[0, 255, 47, 0]);
    let mut cases = vec![];
    for i in 0..valid.len() {
        cases.push(valid[..i].to_vec())
    }
    for (index, value) in [(9, 2), (11, 2), (12, 0xe7)] {
        let mut bytes = valid.clone();
        bytes[index] = value;
        cases.push(bytes);
    }
    for events in [
        &[0, 60, 127, 0, 255, 47, 0][..],
        &[0, 0x90, 60, 200, 0, 255, 47, 0],
        &[0, 0x90, 60, 127],
        &[0, 255, 47, 0, 0, 255, 47, 0],
        &[0, 255, 81, 3, 0, 0, 0, 0, 255, 47, 0],
        &[0x80, 0x80, 0x80, 0x80, 0, 255, 47, 0],
        &[0, 0x90, 60, 100, 0, 255, 6, 0, 0, 60, 0, 0, 255, 47, 0],
        &[0, 240, 0xff, 0xff, 0xff, 127],
    ] {
        cases.push(file(events))
    }
    for data in cases {
        fs::write(&source, &data)?;
        assert!(convert(&source, root.path(), &target).is_err(), "{data:?}");
        assert_eq!(fs::read(&source)?, data);
        assert!(!target.exists());
    }
    Ok(())
}

#[test]
fn running_status_pair_edits_and_opaque_payloads() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("take.mid");
    fs::write(
        &path,
        file(&[
            0, 0xff, 3, 2, 0xe9, 0xff, 0, 0xff, 0x7f, 3, 0xff, 0, 128, 0, 0x91, 60, 100, 10, 64,
            80, 20, 64, 0, 10, 0x81, 60, 55, 0, 0xf7, 2, 0xfe, 0xf7, 0, 255, 47, 0,
        ]),
    )?;
    let mut doc = read_midi(&path, 48000)?;
    let original = doc.clone();
    let score = Score::compile(&doc)?;
    assert_eq!(score.end, 2000);
    let mut preview = original.clone();
    preview.tracks[0].props.midi_properties.transpose = 1;
    let preview_path = root.path().join("preview.mid");
    assert!(export_midi(&preview, &preview_path).is_err());
    assert!(!preview_path.exists());
    let mut muted = original.clone();
    muted.mute_notes(&[(0, 2)].into(), true)?;
    let out = root.path().join("muted.mid");
    assert!(
        export_midi(&muted, &out)
            .unwrap_err()
            .to_string()
            .contains("muted notes")
    );
    assert!(!out.exists());
    assert_eq!(score.notes[0][0].off, Some(5));
    assert_eq!(score.notes[0][1].off, Some(4));
    let mut edit = NoteEdit {
        key: 64,
        velocity: 90,
        channel: 1,
        tick: 0,
        length: 40,
    };
    assert!(doc.edit_note(0, Some(2), Some(edit)).is_err());
    assert_eq!(doc, original);
    edit.key = 65;
    edit.tick = 12;
    edit.length = 100;
    doc.edit_note(0, Some(2), Some(edit))?;
    let updated = Score::compile(&doc)?;
    assert_eq!(updated.notes[0][1].key, 65);
    let midi = doc.tracks[0].midi.as_ref().unwrap();
    assert_eq!(midi.events[updated.notes[0][1].off.unwrap()].data, [65, 55]);
    assert_eq!(updated.end, 5600);
    let copy = root.path().join("other.mid");
    export_midi(&doc, &copy)?;
    // A MIDI file has no place for how the note was played before.
    let mut heard = doc.clone();
    let events = Arc::make_mut(&mut heard.tracks[0].midi.as_mut().unwrap().events);
    let was = events.iter_mut().find_map(|e| e.was.take()).unwrap();
    assert_eq!(was.velocity, Some(100));
    assert_eq!(read_midi(&copy, 48000)?, heard);
    let edited = doc.clone();
    let mut history = History::default();
    history.record(doc.clone());
    doc.edit_note(0, Some(updated.notes[0][1].on), None)?;
    assert_eq!(Score::compile(&doc)?.notes[0].len(), 1);
    assert!(history.undo(&mut doc));
    assert_eq!(doc, edited);
    assert_ne!(original, doc);
    Ok(())
}

#[test]
fn rational_tempo_and_seek_match_for_arbitrary_blocks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("tempo.mid");
    let mut events = vec![0, 0x90, 69, 127];
    let mut total = 0u128;
    for i in 0..2500u32 {
        let tempo = 300001 + i;
        events.extend([0, 255, 81, 3]);
        events.extend(&tempo.to_be_bytes()[1..]);
        events.extend([1, 255, 1, 0]);
        total += u128::from(tempo);
    }
    events.extend([0, 0x90, 69, 0, 0, 255, 47, 0]);
    fs::write(&path, file(&events))?;
    let doc = read_midi(&path, 44100)?;
    let new = dir.path().join("new.brotools");
    doc.save_new(&new)?;
    let mut p = Session::load(&new)?.prepare(&new)?;
    let frames = ((total * 44100 + 240000000) / 480000000) as usize;
    assert_eq!(p.end(), frames as u64);
    let mut full = vec![[0.; 2]; frames];
    p.play();
    p.render(&mut full);
    assert!(full.iter().any(|f| f[0] > 0.1));
    for (start, size) in [(0, 17), (731, 4096), (1, 63), (frames - 5, 16)] {
        let mut block = vec![[1.; 2]; size];
        p.seek(start as u64);
        p.play();
        p.render(&mut block);
        for (i, x) in block.iter().enumerate() {
            assert_eq!(*x, full.get(i + start).copied().unwrap_or_default())
        }
    }
    Ok(())
}

#[test]
fn instrument_automation_respects_absolute_time_across_block_boundaries() -> Result<()> {
    use brotools_engine::GainPoint;
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("notes.mid");
    fs::write(
        &source,
        file(&[
            1, 0x90, 66, 100, 2, 0x90, 70, 80, 10, 66, 0, 10, 70, 0, 0, 255, 47, 0,
        ]),
    )?;
    let mut doc = read_midi(&source, 48000)?;
    let mut expected = vec![[0.; 2]; 1150];
    let mut plain = doc.prepare(&source)?;
    plain.play();
    plain.render(&mut expected);
    doc.tracks[0].gain_points = [
        GainPoint {
            frame: 100,
            gain: 0.5,
            step: false,
        },
        GainPoint {
            frame: 625,
            gain: 1.5,
            step: true,
        },
        GainPoint {
            frame: 737,
            gain: 0.,
            step: false,
        },
    ]
    .into();
    let mut player = doc.prepare(&source)?;
    let mut actual = vec![[0.; 2]; 1150];
    player.play();
    for block in actual.chunks_mut(31) {
        player.render(block);
    }
    for (i, sample) in actual.iter().enumerate() {
        let gain = if i >= 737 {
            0.
        } else {
            0.5 + (i.clamp(100, 625) - 100) as f32 / 525.
        };
        assert!((sample[0] - expected[i][0] * gain).abs() < 1e-7);
        assert_eq!(sample[0], sample[1]);
    }
    Ok(())
}

#[test]
fn manual_tempo_exports_only_when_the_midi_map_can_be_kept() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("notes.mid");
    fs::write(
        &source,
        file(&[0, 0x90, 60, 100, 10, 0x80, 60, 0, 0, 255, 47, 0]),
    )?;
    let mut doc = read_midi(&source, 48000)?;
    doc.set_manual_tempo(Some(600_000))?;
    let saved = dir.path().join("fixed.mid");
    export_midi(&doc, &saved)?;
    assert_eq!(
        Score::compile(&read_midi(&saved, 48000)?)?.tempo_events(),
        [(0, 0, 600_000)]
    );
    assert_eq!(doc.manual_tempo(), Some(600_000));
    doc.set_manual_tempo(None)?;
    doc.set_tempo(3, Some(400_000))?;
    doc.set_manual_tempo(Some(600_000))?;
    let conflict = dir.path().join("conflict.mid");
    assert!(export_midi(&doc, &conflict).is_err());
    assert!(!conflict.exists());
    doc.set_manual_tempo(None)?;
    doc.connect_tempo(0, true)?;
    let before = doc.clone();
    let why = export_midi(&doc, &conflict).unwrap_err().to_string();
    assert!(why.contains("continuous tempo"));
    assert_eq!(doc, before);
    assert!(!conflict.exists());
    Ok(())
}
#[test]
fn exported_retriggers_release_before_attack_without_reordering_other_events() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("before.mid");
    let after = dir.path().join("after.mid");
    fs::write(
        &source,
        file(&[
            10, 0x90, 60, 100, 2, 0xb0, 1, 4, 8, 0x80, 60, 9, 0, 255, 47, 0,
        ]),
    )?;
    let mut doc = read_midi(&source, 48000)?;
    let mut edit = NoteEdit {
        channel: 0,
        key: 60,
        velocity: 72,
        tick: 0,
        length: 10,
    };
    doc.edit_note(0, None, Some(edit))?;
    export_midi(&doc, &after)?;
    assert_eq!(
        fs::read(&after)?,
        file(&[
            0, 0x90, 60, 72, 10, 0x80, 60, 0, 0, 0x90, 60, 100, 2, 0xb0, 1, 4, 8, 0x80, 60, 9, 0,
            255, 47, 0
        ])
    );
    edit.tick = 20;
    doc.edit_note(0, Some(0), Some(edit))?;
    let revised = dir.path().join("moved.mid");
    export_midi(&doc, &revised)?;
    assert_eq!(
        fs::read(&revised)?,
        file(&[
            10, 0x90, 60, 100, 2, 0xb0, 1, 4, 8, 0x80, 60, 9, 0, 0x90, 60, 72, 10, 0x80, 60, 0, 0,
            255, 47, 0
        ])
    );
    assert_eq!(Score::compile(&read_midi(&revised, 48000)?)?.unmatched, 0);
    Ok(())
}

#[test]
fn routed_instrument_is_identical_across_tiles_seeks_and_loop_wraps() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("cue.mid");
    fs::write(
        &path,
        file(&[0, 0x90, 60, 100, 100, 0x80, 60, 0, 0, 255, 47, 0]),
    )?;
    let mut doc = read_midi(&path, 48000)?;
    let mut dry = doc.prepare(&path)?;
    doc.tracks[0].routing.output = Some("Music".into());
    doc.tracks
        .push(brotools_engine::Track::auxiliary("Music".into()));
    let mut wet = doc.prepare(&path)?;
    let mut a = [[0.; 2]; 4096];
    let mut b = a;
    for p in [&mut dry, &mut wet] {
        p.set_loop(Some(123..928))?;
        p.seek(452);
        p.play();
    }
    dry.render(&mut a);
    for chunk in b.chunks_mut(277) {
        wet.render(chunk);
    }
    assert!(a.iter().any(|f| f[0] != 0.));
    assert_eq!(a, b);
    assert_eq!(dry.position(), wet.position());
    Ok(())
}

#[test]
fn edit_grid_uses_exact_elapsed_samples_across_nonbeat_tempo_changes() -> Result<()> {
    use brotools_engine::midi::Grid;
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("map.mid");
    // Change at tick 240 (half a quarter), then 1,000,000 us per quarter.
    fs::write(
        &path,
        file(&[
            0x81, 0x70, 0xff, 0x51, 3, 0x0f, 0x42, 0x40, 0, 0xff, 0x2f, 0,
        ]),
    )?;
    let doc = read_midi(&path, 48000)?;
    let score = Score::compile(&doc)?;
    assert!(score.has_clock());
    assert_eq!(score.snap(17999, 48000, Grid::Quarter), 0);
    assert_eq!(score.snap(18000, 48000, Grid::Quarter), 36000);
    assert_eq!(score.snap(11999, 48000, Grid::Eighth), 12000);
    assert_eq!(score.snap(15400, 48000, Grid::EighthTriplet), 20000);
    assert_eq!(score.snap(37211, 48000, Grid::Sixteenth), 36000);
    let plain = Score::default();
    assert_eq!(plain.snap(5513, 44100, Grid::Sixteenth), 5513);
    assert_eq!(plain.snap(293, 48000, Grid::Samples(128)), 256);
    assert_eq!(plain.snap(320, 48000, Grid::Samples(128)), 384);
    assert_eq!(plain.snap(93453, 48000, Grid::Slip), 93453);
    assert_eq!(plain.snap(u64::MAX, 48000, Grid::Samples(2)), u64::MAX - 1);
    assert!(score.snap(u64::MAX, 48000, Grid::EighthTriplet) > u64::MAX - 32000);
    Ok(())
}

#[test]
fn tempo_map_changes_shared_clock_and_roundtrips_across_tracks() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let origin = temp.path().join("clock.mid");
    let events = [0, 0x90, 60, 100, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0];
    fs::write(&origin, file(&events))?;
    let mut doc = read_midi(&origin, 48000)?;
    let mut second = doc.tracks[0].clone();
    second.name = "Other".into();
    doc.tracks[0].midi.as_mut().unwrap().format = 1;
    second.midi.as_mut().unwrap().format = 1;
    doc.tracks.push(second);
    let before = doc.clone();
    let mut events = (*doc.tracks[1].midi.as_ref().unwrap().events).clone();
    events.insert(
        1,
        brotools_engine::midi::Event {
            tick: 240,
            status: 255,
            meta: Some(81),
            data: vec![7, 161, 32],
            was: None,
        },
    );
    doc.tracks[1].midi.as_mut().unwrap().events = events.into();
    doc.set_tempo(240, Some(1_000_000))?;
    let score = Score::compile(&doc)?;
    assert_eq!(score.tempo_at_tick(239), 500_000);
    assert_eq!(score.tempo_at_tick(240), 1_000_000);
    assert_eq!(score.frame_at_tick(480)?, 36000);
    for frame in [0, 12000, 24000, 36000] {
        assert_eq!(score.frame_at_tick(score.tick_at_frame(frame)?)?, frame);
    }
    for notes in &score.notes {
        assert_eq!(notes[0].stop, 36000);
    }
    let updated = doc.clone();
    for (tick, micros) in [(240, 0), (1, 1 << 24), (u64::MAX, 500000)] {
        assert!(doc.set_tempo(tick, Some(micros)).is_err());
        assert_eq!(doc, updated);
    }
    let copy = temp.path().join("transfer.mid");
    export_midi(&doc, &copy)?;
    let reload = read_midi(&copy, 48000)?;
    let round = Score::compile(&reload)?;
    assert_eq!(round.frame_at_tick(480)?, 36000);
    doc.set_tempo(240, None)?;
    assert_eq!(doc, before);
    Ok(())
}

#[test]
fn native_patch_is_seek_stable_bounded_and_independent_of_smf_events() -> Result<()> {
    use brotools_engine::midi::{Patch, Wave};
    let root = tempfile::tempdir()?;
    let input = root.path().join("hold.mid");
    fs::write(
        &input,
        file(&[0, 0x90, 69, 127, 0x83, 0x60, 0x80, 69, 0, 0, 0xff, 0x2f, 0]),
    )?;
    let mut doc = read_midi(&input, 48000)?;
    let original = doc.clone();
    let mut previous = Vec::new();
    for (id, wave) in [Wave::Sine, Wave::Triangle, Wave::Square, Wave::Saw]
        .into_iter()
        .enumerate()
    {
        let seq = doc.tracks[0].midi.as_mut().unwrap();
        seq.patch = Patch {
            wave,
            attack_ms: 4,
            decay_ms: 30,
            sustain_percent: 60,
            release_ms: 15,
            tuning_cents: 100,
        };
        let project = root.path().join(format!("instrument-{id}.brotools"));
        doc.save_new(&project)?;
        let fresh = Session::load(&project)?;
        assert_eq!(doc, fresh);
        let mut p = fresh.prepare(&project)?;
        let mut full = vec![[0.; 2]; 24000];
        p.play();
        p.render(&mut full);
        assert!(
            full.iter()
                .all(|pair| pair[0] == pair[1] && pair[0].abs() <= 0.12)
        );
        assert_eq!(full[0], [0.; 2]);
        assert_eq!(full[23999], [0.; 2]);
        assert!(full[2000..8000].iter().any(|f| f[0].abs() > 0.07));
        assert_ne!(previous, full);
        for start in [1usize, 891, 15483, 23083] {
            p.seek(start as u64);
            p.play();
            let mut data = [[0.; 2]; 739];
            for part in data.chunks_mut(19) {
                p.render(part);
            }
            assert_eq!(data[..], full[start..start + 739]);
        }
        previous = full;
    }
    let dest = root.path().join("notes.mid");
    export_midi(&doc, &dest)?;
    assert_eq!(read_midi(&dest, 48000)?, original);
    doc.tracks[0].midi.as_mut().unwrap().patch.sustain_percent = 101;
    assert!(doc.prepare(&input).is_err());
    Ok(())
}

#[test]
fn a_tempo_map_of_its_own_is_exported() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut doc = brotools_engine::Session {
        version: 1,
        sample_rate: 48_000,
        locations: vec![],
        minimum_frames: None,
        tracks: vec![],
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
    };
    let mut keys = brotools_engine::Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(brotools_engine::midi::MidiTrack::empty(480, "Keys"));
    doc.tracks.push(keys);
    let at = |bar| brotools_engine::Beat {
        place: brotools_engine::Place {
            bar,
            beat: 1,
            tick: 0,
        },
        meter: Default::default(),
    };
    doc.identify_beat(700..80_700, at(1), at(2))?;
    let path = dir.path().join("map.mid");
    export_midi(&doc, &path)?;
    let back = read_midi(&path, 48_000)?;
    let score = brotools_engine::midi::Score::compile(&back)?;
    // The file begins at bar 1.
    assert_eq!(score.frame_at_tick(1_920)?, 80_000);
    Ok(())
}
#[test]
fn a_gap_no_midi_file_can_hold_is_not_exported() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("map.mid");
    std::fs::write(
        &source,
        file(&[0, 0x90, 60, 100, 96, 0x80, 60, 0, 0, 0xff, 0x2f, 0]),
    )?;
    let mut doc = read_midi(&source, 48_000)?;
    let place = brotools_engine::Place {
        bar: 1,
        beat: 1,
        tick: 0,
    };
    let beat = brotools_engine::Beat {
        place,
        meter: Default::default(),
    };
    doc.identify_beat(0..0, beat, beat)?;
    for tick in [1 << 28, 1 << 32] {
        let mut doc = doc.clone();
        doc.set_tempo(tick, Some(400_000))?;
        let path = dir.path().join("far.mid");
        assert!(export_midi(&doc, &path).is_err() && !path.exists());
    }
    Ok(())
}
