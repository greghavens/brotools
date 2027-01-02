use brotools_engine::{Result, Session};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn fixture() -> Result<(tempfile::TempDir, PathBuf, Session)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mix.json");
    let wav = dir.path().join("tone.wav");
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for n in [0i16, 16384, -16384, 8192] {
        writer.write_sample(n)?
    }
    writer.finalize()?;
    let doc = Session::stems(&path, &[wav.clone(), wav])?;
    Ok((dir, path, doc))
}

#[test]
fn sample_accurate_edits_and_transport() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks[0].balance = -1.;
    doc.tracks[1].balance = 1.;
    doc.tracks[1].gain = 0.5;
    let c = &mut doc.tracks[1].clips[0];
    c.start = 2;
    c.offset = 1;
    c.frames = 2;
    c.gain = 0.5;
    doc.save_new(&path)?;
    assert_eq!(doc, Session::load(&path)?);
    let mut p = doc.prepare(&path)?;
    let mut out = [[1.; 2]; 3];
    p.play();
    p.render(&mut out);
    assert_eq!(out, [[0., 0.], [0.5, 0.], [-0.5, 0.125]]);
    p.pause();
    p.render(&mut out);
    assert_eq!(p.position(), 3);
    assert_eq!(out, [[0.; 2]; 3]);
    p.play();
    p.render(&mut out);
    assert_eq!(out, [[0.25, -0.125], [0.; 2], [0.; 2]]);
    p.seek(1);
    p.play();
    p.render(&mut out);
    assert_eq!(out[0], [0.5, 0.]);
    p.stop();
    assert_eq!(p.position(), 0);
    Ok(())
}

#[test]
fn portable_reload_and_non_destructive_outputs() -> Result<()> {
    let (dir, path, doc) = fixture()?;
    let wav = dir.path().join("tone.wav");
    let before = fs::read(&wav)?;
    doc.save_new(&path)?;
    assert!(doc.save_new(&path).is_err());
    assert!(doc.prepare(&path)?.bounce(&wav).is_err());
    assert_eq!(before, fs::read(&wav)?);
    let moved = tempfile::tempdir()?;
    let target = moved.path().join("copy.json");
    fs::copy(&path, &target)?;
    fs::copy(&wav, moved.path().join("tone.wav"))?;
    drop(dir);
    let mix = moved.path().join("mix.wav");
    Session::load(&target)?.prepare(&target)?.bounce(&mix)?;
    let samples = hound::WavReader::open(mix)?
        .samples::<f32>()
        .collect::<hound::Result<Vec<_>>>()?;
    assert_eq!(samples, [0., 0., 1., 1., -1., -1., 0.5, 0.5]);
    let svg = moved.path().join("wave.svg");
    doc.prepare(&target)?.waveform(&svg)?;
    assert!(fs::read_to_string(svg)?.contains("M300 4.00V80.00"));
    Ok(())
}

#[test]
fn reject_losses_before_playback() -> Result<()> {
    let (dir, path, mut doc) = fixture()?;
    doc.sample_rate = 44100;
    assert!(doc.prepare(&path).is_err());
    doc.sample_rate = 48000;
    doc.tracks[0].clips[0].offset = u64::MAX;
    assert!(doc.prepare(&path).is_err());
    doc.tracks[0].clips[0].offset = 0;
    doc.tracks[0].clips[0].start = u64::MAX;
    assert!(doc.prepare(&path).is_err());
    doc.tracks[0].clips[0].start = 0;
    fs::remove_file(dir.path().join("tone.wav"))?;
    assert!(doc.prepare(&path).is_err());
    for json in [
        r#"{"version":2,"sample_rate":48000,"tracks":[]}"#,
        r#"{"version":1,"sample_rate":48000,"tracks":[],"plugins":[]}"#,
    ] {
        fs::write(&path, json)?;
        assert!(Session::load(&path).is_err());
    }
    Ok(())
}

#[test]
fn block_partition_invariance() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks[0].mute = true;
    doc.tracks[1].clips[0].start = 4094;
    for size in [1, 16, 63, 128, 256, 1024, 4096] {
        let mut p = doc.prepare(&path)?;
        p.play();
        let mut data = vec![[1.; 2]; 4100];
        for block in data.chunks_mut(size) {
            p.render(block)
        }
        assert!(data[..4095].iter().all(|x| *x == [0.; 2]));
        assert_eq!(
            data[4095..],
            [[0.5; 2], [-0.5; 2], [0.25; 2], [0.; 2], [0.; 2]]
        );
    }
    Ok(())
}

#[test]
fn padded_ieee_float_is_read_only_and_strict() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("padded.wav");
    let project = dir.path().join("mix.json");
    let mut bytes = b"RIFF".to_vec();
    bytes.extend(76u32.to_le_bytes());
    bytes.extend(b"WAVEJUNK");
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(b"fmt ");
    bytes.extend(40u32.to_le_bytes());
    bytes.extend([3, 0, 1, 0]);
    bytes.extend(48000u32.to_le_bytes());
    bytes.extend(192000u32.to_le_bytes());
    bytes.extend([4, 0, 32, 0]);
    bytes.extend([0; 24]);
    bytes.extend(b"data");
    bytes.extend(8u32.to_le_bytes());
    bytes.extend(1.25f32.to_le_bytes());
    bytes.extend((-0.25f32).to_le_bytes());
    fs::write(&wav, &bytes)?;
    let doc = Session::stems(&project, std::slice::from_ref(&wav))?;
    let mut p = doc.prepare(&project)?;
    let mut buf = [[0.; 2]; 2];
    p.play();
    p.render(&mut buf);
    assert_eq!(buf, [[1.25; 2], [-0.25; 2]]);
    assert_eq!(fs::read(&wav)?, bytes);
    bytes[67] = 1;
    fs::write(&wav, bytes)?;
    assert!(doc.prepare(&project).is_err());
    Ok(())
}

#[test]
fn split_rejoins_exactly_with_shared_media_and_history() -> Result<()> {
    use brotools_engine::{History, MediaPool};
    let (_dir, path, mut doc) = fixture()?;
    let mut history = History::default();
    let mut pool = MediaPool::default();
    let mut player = doc.compile(&path, &mut pool)?;
    let original = doc.clone();
    let mut reference = [[0.; 2]; 4];
    player.play();
    player.render(&mut reference);
    assert!(doc.split(0, 0, 0).is_err());
    assert!(doc.split(0, 0, 4).is_err());
    assert_eq!(doc, original);
    history.record(doc.clone());
    doc.split(0, 0, 2)?;
    assert_eq!(doc.tracks[0].clips[1].offset, 2);
    let mut split = doc.compile(&path, &mut pool)?;
    split.play();
    let mut result = [[0.; 2]; 4];
    split.render(&mut result);
    assert_eq!(reference, result);
    assert_eq!(
        pool.peaks(&path, doc.sample_rate, &doc.tracks[0].clips[1], 1)?,
        [[-0.5, 0.25]]
    );
    assert!(history.undo(&mut doc));
    assert_eq!(doc, original);
    assert!(history.redo(&mut doc));
    assert_eq!(doc.tracks[0].clips.len(), 2);
    Ok(())
}
#[test]
fn live_controls_apply_on_next_block() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    let mut player = doc.prepare(&path)?;
    let mixer = player.mixer();
    player.play();
    player.seek(1);
    let mut block = [[0.; 2]; 1];
    player.render(&mut block);
    assert_eq!(block, [[1.; 2]]);
    doc.tracks[0].mute = true;
    doc.tracks[1].gain = 0.5;
    doc.tracks[1].balance = 1.;
    for (i, t) in doc.tracks.iter().enumerate() {
        mixer.set(i, t);
    }
    player.render(&mut block);
    assert_eq!(block, [[0., -0.25]]);
    Ok(())
}
#[test]
fn revision_backup_and_save_as_preserve_sources() -> Result<()> {
    use brotools_engine::MediaPool;
    let (_dir, path, mut doc) = fixture()?;
    let mut pool = MediaPool::default();
    doc.save_new(&path)?;
    let previous = doc.clone();
    doc.split(1, 0, 2)?;
    let backup = doc.save_revision(&path, &previous, &mut pool)?;
    assert_eq!(Session::load(&backup)?, previous);
    assert_eq!(Session::load(&path)?, doc);
    assert!(previous.save_revision(&path, &previous, &mut pool).is_err());
    assert_eq!(Session::load(&path)?, doc);
    let moved = tempfile::tempdir()?;
    let target = moved.path().join("elsewhere.json");
    let rebased = doc.rebase(&path, &target)?;
    rebased.save_new(&target)?;
    assert_eq!(Session::load(&target)?.prepare(&target)?.end(), 4);
    Ok(())
}

#[test]
fn broadcast_reference_handles_padding_u64_and_missing_metadata() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("mix.json");
    let wav = dir.path().join("print.wav");
    let timestamp = 4_300_000_000u64;
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 96000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    writer.write_sample(4096i16)?;
    writer.finalize()?;
    assert!(Session::broadcast_stems(&project, std::slice::from_ref(&wav)).is_err());
    let mut bytes = fs::read(&wav)?;
    bytes.extend(b"JUNK");
    bytes.extend(1u32.to_le_bytes());
    bytes.extend([42, 0]);
    bytes.extend(b"bext");
    bytes.extend(602u32.to_le_bytes());
    let mut bext = [0u8; 602];
    bext[338..346].copy_from_slice(&timestamp.to_le_bytes());
    bytes.extend(bext);
    let size = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    fs::write(&wav, &bytes)?;
    let doc = Session::broadcast_stems(&project, std::slice::from_ref(&wav))?;
    let mut p = doc.prepare(&project)?;
    assert_eq!(p.end(), timestamp + 1);
    p.seek(timestamp - 1);
    p.play();
    let mut block = [[0.; 2]; 2];
    p.render(&mut block);
    assert_eq!(block, [[0.; 2], [0.125; 2]]);
    bytes.pop();
    fs::write(&wav, bytes)?;
    assert!(Session::broadcast_stems(&project, &[wav]).is_err());
    Ok(())
}

#[test]
fn fades_survive_split_roundtrip_and_seek() -> Result<()> {
    use brotools_engine::Fades;
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks[1].mute = true;
    doc.tracks[0].clips[0].fades = Some(Fades {
        in_shape: Default::default(),
        out_shape: Default::default(),
        first: 0,
        end: 4,
        fade_in: 3,
        fade_out: 2,
    });
    doc.split(0, 0, 1)?;
    doc.save_new(&path)?;
    let mut player = Session::load(&path)?.prepare(&path)?;
    let mut block = [[0.; 2]; 3];
    player.seek(1);
    player.play();
    player.render(&mut block);
    assert_eq!(block, [[0.25; 2], [-0.5; 2], [0.; 2]]);
    Ok(())
}

#[test]
fn seek_and_block_order_match_direct_mix_with_unsorted_edits() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    let template = doc.tracks[0].clips[0].clone();
    doc.minimum_frames = Some(1024);
    let mut reference = vec![[0f32; 2]; 1024];
    for (track_index, track) in doc.tracks.iter_mut().enumerate() {
        track.clips.clear();
        for n in 0..501 {
            let mut clip = template.clone();
            clip.start = ((n * 137 + track_index * 3) % 307) as u64;
            clip.gain = match n % 3 {
                0 => 1e8,
                1 => -1e8,
                _ => 0.2,
            };
            for (i, x) in [0., 0.5, -0.5, 0.25].into_iter().enumerate() {
                let frame = &mut reference[clip.start as usize + i];
                for sample in frame {
                    *sample += x * clip.gain;
                }
            }
            track.clips.push(clip);
        }
    }
    doc.save_new(&path)?;
    let mut player = Session::load(&path)?.prepare(&path)?;
    assert_eq!(player.end(), 1024);
    for start in [128, 301, 1, 0, 901, 7, 1024] {
        for size in [1, 16, 31, 64, 256, 4096] {
            player.seek(start);
            player.play();
            let mut block = vec![[f32::NAN; 2]; size];
            player.render(&mut block);
            for (i, frame) in block.iter().enumerate() {
                assert_eq!(
                    *frame,
                    reference
                        .get(start as usize + i)
                        .copied()
                        .unwrap_or_default()
                );
            }
        }
    }
    Ok(())
}

#[test]
fn changing_cached_media_blocks_new_plans_without_altering_existing_playback() -> Result<()> {
    use brotools_engine::MediaPool;
    let (dir, path, doc) = fixture()?;
    let mut pool = MediaPool::default();
    doc.save_new_cached(&path, &mut pool)?;
    let mut current = doc.compile(&path, &mut pool)?;
    let wav = dir.path().join("tone.wav");
    let prior = fs::read(&path)?;
    let bytes = fs::read(&wav)?;
    fs::write(&wav, b"invalid replacement")?;
    assert!(doc.compile(&path, &mut pool).is_err());
    assert!(doc.save_revision(&path, &doc, &mut pool).is_err());
    assert_eq!(fs::read(&path)?, prior);
    current.play();
    let mut out = [[0.; 2]; 2];
    current.render(&mut out);
    assert_eq!(out[1], [1.; 2]);
    let mut replaced = bytes.clone();
    *replaced.last_mut().unwrap() ^= 1;
    fs::write(&wav, replaced)?;
    let modified = fs::metadata(&wav)?.modified()? + std::time::Duration::from_secs(5);
    fs::File::options()
        .write(true)
        .open(&wav)?
        .set_modified(modified)?;
    assert!(doc.compile(&path, &mut pool).is_err());
    fs::write(&wav, bytes)?;
    assert_eq!(doc.compile(&path, &mut pool)?.end(), 4);
    Ok(())
}

#[test]
fn recovery_copy_keeps_edits_when_audio_is_offline() -> Result<()> {
    let (dir, path, mut doc) = fixture()?;
    doc.save_new(&path)?;
    let before = fs::read(&path)?;
    let wav = dir.path().join("tone.wav");
    let offline = dir.path().join("offline.wav");
    fs::rename(&wav, &offline)?;
    doc.split(0, 0, 2)?;
    let other = tempfile::tempdir()?;
    let copy = other.path().join("edits.brotools");
    assert!(doc.save_new(&copy).is_err());
    doc.save_recovery_copy(&path, &copy)?;
    assert!(doc.save_recovery_copy(&path, &copy).is_err());
    assert_eq!(before, fs::read(&path)?);
    let recovered = Session::load(&copy)?;
    assert_eq!(recovered.tracks[0].clips.len(), 2);
    assert!(recovered.prepare(&copy).is_err());
    fs::rename(&offline, &wav)?;
    assert_eq!(recovered.prepare(&copy)?.end(), 4);
    assert_eq!(recovered.rebase(&copy, &path)?, doc);
    Ok(())
}

#[test]
fn metadata_change_reuses_matching_samples_and_corruption_identifies_source() -> Result<()> {
    let (dir, path, doc) = fixture()?;
    let wav = dir.path().join("tone.wav");
    let mut pool = brotools_engine::MediaPool::default();
    doc.save_new_cached(&path, &mut pool)?;
    let mut bytes = fs::read(&wav)?;
    bytes.extend_from_slice(b"JUNK\0\0\0\0");
    let size = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    fs::write(&wav, &bytes)?;
    doc.save_revision(&path, &doc, &mut pool)?;
    fs::write(&wav, vec![0; bytes.len()])?;
    let f = fs::File::options().write(true).open(&wav)?;
    f.set_modified(f.metadata()?.modified()? + std::time::Duration::from_secs(5))?;
    let err = doc.compile(&path, &mut pool).err().unwrap().to_string();
    assert!(
        err.contains("tone.wav") && err.contains("media changed on disk"),
        "{err}"
    );
    Ok(())
}

#[test]
fn removed_take_stays_reserved_only_while_reachable() -> Result<()> {
    use brotools_engine::{History, MediaPool};
    let (dir, path, doc) = fixture()?;
    let mut pool = MediaPool::default();
    doc.compile(&path, &mut pool)?;
    let wav = dir.path().join("tone.wav");
    let mut history = History::default();
    history.record(doc.clone());
    let mut empty = doc.clone();
    empty.tracks.clear();
    fs::remove_file(&wav)?;
    assert!(history.verify_take_path(&path, &empty, &wav).is_err());
    pool.retain_referenced(&path, &empty, &history);
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    writer.write_sample(123i16)?;
    writer.finalize()?;
    let next = Session::stems(&path, std::slice::from_ref(&wav))?;
    assert!(next.compile(&path, &mut pool).is_err());
    let history = History::default();
    pool.retain_referenced(&path, &empty, &history);
    assert_eq!(next.compile(&path, &mut pool)?.end(), 1);
    Ok(())
}

#[test]
fn gain_points_follow_the_session_on_split_seek_and_bounce() -> Result<()> {
    use brotools_engine::GainPoint;
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks[0].balance = -1.;
    doc.tracks[1].balance = 1.;
    doc.tracks[0].gain_points = [
        GainPoint {
            frame: 1,
            gain: 0.25,
            step: false,
        },
        GainPoint {
            frame: 3,
            gain: 1.25,
            step: false,
        },
    ]
    .into();
    doc.tracks[1].gain_points = [
        GainPoint {
            frame: 0,
            gain: 2.,
            step: true,
        },
        GainPoint {
            frame: 2,
            gain: 0.5,
            step: true,
        },
    ]
    .into();
    let expected = [[0., 0.], [0.125, 1.], [-0.375, -0.25], [0.3125, 0.125]];
    doc.split(0, 0, 2)?;
    doc.save_new(&path)?;
    let saved = Session::load(&path)?;
    assert_eq!(saved, doc);
    let mut p = saved.prepare(&path)?;
    for i in [1, 3, 0, 2] {
        p.seek(i);
        p.play();
        let mut block = [[1.; 2]; 1];
        p.render(&mut block);
        assert_eq!(block[0], expected[i as usize]);
    }
    let wav = path.with_extension("wav");
    p.bounce(&wav)?;
    let samples = hound::WavReader::open(wav)?
        .into_samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(samples, expected.as_flattened());
    Ok(())
}

#[test]
fn invalid_gain_points_cannot_publish_a_session() -> Result<()> {
    use brotools_engine::GainPoint;
    let (_dir, path, mut doc) = fixture()?;
    let a = GainPoint {
        frame: 1,
        gain: 1.,
        step: false,
    };
    for b in [
        a,
        GainPoint { frame: 0, ..a },
        GainPoint {
            frame: 2,
            gain: f32::NAN,
            ..a
        },
        GainPoint {
            frame: 2,
            gain: 4.1,
            ..a
        },
    ] {
        doc.tracks[0].gain_points = [a, b].into();
        assert!(doc.save_new(&path).is_err());
        assert!(!path.exists());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn save_preserves_project_access_mode() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, path, mut doc) = fixture()?;
    doc.save_new(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
    let previous = doc.clone();
    doc.tracks[0].gain = 0.7;
    doc.save_revision(&path, &previous, &mut Default::default())?;
    assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o660);
    Ok(())
}

#[test]
fn loop_wraps_in_block_and_bounce_still_uses_the_whole_session() -> Result<()> {
    let (_dir, path, doc) = fixture()?;
    let mut p = doc.prepare(&path)?;
    p.set_loop(Some(1..3))?;
    assert!(p.set_loop(Some(2..2)).is_err());
    assert!(p.set_loop(Some(1..5)).is_err());
    p.seek(3);
    p.play();
    let mut out = [[0.; 2]; 7];
    p.render(&mut out);
    assert_eq!(
        out,
        [
            [1.; 2], [-1.; 2], [1.; 2], [-1.; 2], [1.; 2], [-1.; 2], [1.; 2]
        ]
    );
    assert_eq!(p.position(), 2);
    p.pause();
    p.render(&mut out);
    assert_eq!(out, [[0.; 2]; 7]);
    assert_eq!(p.position(), 2);
    p.stop();
    assert_eq!(p.position(), 0);
    p.play();
    assert_eq!(p.position(), 1);
    let mix = path.with_extension("wav");
    p.bounce(&mix)?;
    assert_eq!(hound::WavReader::open(&mix)?.duration(), 4);
    Ok(())
}

#[test]
fn live_trim_is_per_track_continuous_across_wraps_and_block_sizes() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks.truncate(1);
    let overlay = doc.tracks[0].clips[0].clone();
    doc.tracks[0].clips.push(overlay);
    let run = |size| -> Result<Vec<[f32; 2]>> {
        let mut p = doc.prepare(&path)?;
        p.set_loop(Some(1..2))?;
        p.enable_monitoring();
        let mut t = doc.tracks[0].clone();
        t.mute = true;
        p.mixer().set(0, &t);
        p.play();
        let mut out = vec![[0.; 2]; 480];
        for block in out[..120].chunks_mut(size) {
            p.render(block);
        }
        t.mute = false;
        t.balance = 1.;
        p.mixer().set(0, &t);
        for block in out[120..].chunks_mut(size) {
            p.render(block);
        }
        Ok(out)
    };
    let output = run(480)?;
    assert_eq!(run(17)?, output);
    assert_eq!(run(1)?, output);
    assert_eq!(output[119], [0.5; 2]);
    assert_eq!(output[239], [0.25, 0.75]);
    assert_eq!(output[359], [0., 1.]);
    assert!(output[359..].iter().all(|p| *p == [0., 1.]));
    Ok(())
}

#[test]
fn repeat_short_cycle_from_midpoint_keeps_audio_and_cursor_aligned() -> Result<()> {
    let (_dir, path, doc) = fixture()?;
    let mut p = doc.prepare(&path)?;
    p.enable_monitoring();
    p.set_loop(Some(1..4))?;
    p.seek(3);
    p.play();
    let mut phase = 2usize;
    for size in [1, 7, 17, 256, 4096] {
        let mut block = vec![[0.; 2]; size];
        p.render(&mut block);
        for sample in block {
            assert_eq!(sample, [[1.; 2], [-1.; 2], [0.5; 2]][phase]);
            phase = (phase + 1) % 3;
        }
        assert_eq!(p.position(), 1 + phase as u64);
    }
    Ok(())
}

#[test]
fn collect_deduplicates_files_preserves_edits_and_repairs_only_identical_media() -> Result<()> {
    let (dir, path, mut doc) = fixture()?;
    let root = dir.path();
    fs::copy(root.join("tone.wav"), root.join("other.wav"))?;
    doc.tracks[1].clips[0].media = "other.wav".into();
    doc.split(0, 0, 2)?;
    doc.tracks[0].clips[1].gain = 0.25;
    let dest = root.join("collected");
    let saved = doc.collect_media(&path, &dest, None)?;
    assert_eq!(fs::read_dir(dest.join("Audio"))?.count(), 1);
    assert!(doc.collect_media(&path, &dest, None).is_err());
    let portable = Session::load(&saved)?;
    let asset = dest.join(&portable.tracks[0].clips[0].media);
    let backup = root.join("backup");
    fs::create_dir(&backup)?;
    fs::rename(&asset, backup.join("a renamed file.WAV"))?;
    let original = fs::read(&saved)?;
    let restored = portable.collect_media(&saved, &root.join("restored"), Some(&backup))?;
    assert_eq!(fs::read(&saved)?, original);
    assert!(!asset.exists());
    let mut player = Session::load(&restored)?.prepare(&restored)?;
    player.play();
    let mut out = [[0.; 2]; 4];
    player.render(&mut out);
    assert_eq!(out, [[0.; 2], [1.; 2], [-0.625; 2], [0.3125; 2]]);
    Ok(())
}

#[test]
fn content_identity_catches_same_stamp_substitution_and_ambiguous_legacy_data() -> Result<()> {
    let (dir, path, mut doc) = fixture()?;
    let wav = dir.path().join("tone.wav");
    let stamp = wav.metadata()?.modified()?;
    let mut bytes = fs::read(&wav)?;
    let legacy = doc.clone();
    doc.bind_media(&path)?;
    let mut pool = brotools_engine::MediaPool::default();
    doc.compile(&path, &mut pool)?;
    bytes[44] ^= 1;
    fs::write(&wav, &bytes)?;
    fs::File::options()
        .write(true)
        .open(&wav)?
        .set_modified(stamp)?;
    assert!(doc.compile(&path, &mut pool).is_err());
    let before = doc.clone();
    assert!(doc.bind_media(&path).is_err());
    assert_eq!(doc, before);
    let dest = dir.path().join("failed");
    assert!(doc.collect_media(&path, &dest, Some(dir.path())).is_err());
    assert!(!dest.exists());
    fs::rename(&wav, dir.path().join("missing.wav"))?;
    assert!(
        legacy
            .collect_media(&path, &dest, Some(dir.path()))
            .is_err()
    );
    assert!(!dest.exists());
    Ok(())
}

#[test]
fn legacy_and_verified_tracks_share_one_identity() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    doc.bind_media(&path)?;
    doc.tracks[0].clips[0].sha256 = None;
    for _ in 0..2 {
        doc.prepare(&path)?;
        doc.tracks.reverse();
    }
    doc.tracks[0].clips[0].sha256 = Some("0".repeat(64));
    assert!(doc.prepare(&path).is_err());
    assert!(doc.bind_media(&path).is_err());
    Ok(())
}

#[test]
fn nested_bus_sums_pre_and_post_sends_in_topological_order() -> Result<()> {
    use brotools_engine::{GainPoint, Send, Track};
    let (_dir, path, mut doc) = fixture()?;
    let mut master = Track::auxiliary("Mix".into());
    master.gain = 0.5;
    let mut voices = Track::auxiliary("Voices".into());
    voices.routing.output = Some("Mix".into());
    voices.gain_points = vec![
        GainPoint {
            frame: 1,
            gain: 1.,
            step: true,
        },
        GainPoint {
            frame: 2,
            gain: 0.5,
            step: true,
        },
    ]
    .into();
    let a = &mut doc.tracks[0];
    a.balance = -1.;
    a.gain = 0.5;
    a.routing.output = Some("Voices".into());
    a.routing.sends.push(Send {
        bus: "Mix".into(),
        gain: 0.5,
        pre_fader: false,
        pan: None,
        ..Default::default()
    });
    let b = &mut doc.tracks[1];
    b.gain = 0.;
    b.routing.sends.push(Send {
        bus: "Mix".into(),
        gain: 0.25,
        pre_fader: true,
        pan: None,
        ..Default::default()
    });
    doc.tracks.insert(0, voices);
    doc.tracks.insert(0, master);
    doc.save_new(&path)?;
    assert_eq!(doc, Session::load(&path)?);
    let mut p = doc.prepare(&path)?;
    let mut out = [[0.; 2]; 4];
    p.play();
    p.render(&mut out);
    assert_eq!(
        out,
        [
            [0.; 2],
            [0.25, 0.0625],
            [-0.1875, -0.0625],
            [0.09375, 0.03125]
        ]
    );
    doc.tracks[3].mute = true;
    p.mixer().set(3, &doc.tracks[3]);
    p.seek(1);
    p.play();
    p.render(&mut out);
    // Its send is ahead of the fader and goes on.
    assert_eq!(out[0], [0.25, 0.0625]);
    assert_eq!(out[1], [-0.1875, -0.0625]);
    Ok(())
}

#[test]
fn graph_rejects_feedback_collisions_and_invalid_sends_before_publish() -> Result<()> {
    use brotools_engine::{Send, Track};
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks.push(Track::auxiliary("A".into()));
    doc.tracks.push(Track::auxiliary("B".into()));
    doc.tracks[2].routing.output = Some("B".into());
    doc.tracks[3].routing.sends.push(Send {
        bus: "A".into(),
        gain: 0.,
        pre_fader: true,
        pan: None,
        ..Default::default()
    });
    assert!(doc.save_new(&path).is_err());
    assert!(!path.exists());
    doc.tracks[2].routing.output = None;
    doc.prepare(&path)?;
    doc.tracks[3].routing.sends[0].gain = f32::NAN;
    assert!(doc.prepare(&path).is_err());
    doc.tracks[3].routing.sends.clear();
    doc.tracks[3].name = "A".into();
    assert!(doc.prepare(&path).is_err());
    doc.tracks[3].name = "Master".into();
    assert!(doc.prepare(&path).is_err());
    doc.tracks.pop();
    doc.tracks[0].routing.output = Some("B".into());
    assert!(doc.prepare(&path).is_err());
    doc.tracks[0].routing.output = None;
    doc.tracks[0].routing.auxiliary = true;
    assert!(doc.prepare(&path).is_err());
    Ok(())
}

#[test]
fn send_ramps_cross_tiles_and_loop_boundaries_and_ignore_a_mute() -> Result<()> {
    use brotools_engine::{Send, Track};
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks.truncate(1);
    doc.tracks.push(Track::auxiliary("Cue".into()));
    doc.tracks[0].gain = 0.;
    doc.tracks[0].routing.sends.push(Send {
        bus: "Cue".into(),
        gain: 1.,
        pre_fader: true,
        pan: None,
        ..Default::default()
    });
    let mut p = doc.prepare(&path)?;
    p.set_loop(Some(1..2))?;
    p.enable_monitoring();
    p.play();
    doc.tracks[0].mute = true;
    p.mixer().set(0, &doc.tracks[0]);
    let mut out = [[0.; 2]; 600];
    p.render(&mut out);
    // Ahead of the fader the mute changes nothing.
    assert!(out.iter().all(|x| *x == [0.5; 2]));
    // Not so if something else is heard in place of the track.
    let mut other = doc.prepare(&path)?;
    let mut off = doc.tracks[0].clone();
    off.shut_off();
    assert!(other.mixer().set(0, &off));
    other.play();
    let mut none = [[1.; 2]; 600];
    other.render(&mut none);
    assert!(none.iter().all(|x| *x == [0.; 2]));
    doc.tracks[0].routing.sends[0].gain = 0.;
    assert!(p.mixer().set(0, &doc.tracks[0]));
    p.render(&mut out);
    for (i, frame) in out.iter().enumerate() {
        let x = 0.5 * (1. - (i + 1).min(240) as f32 / 240.);
        assert_eq!(*frame, [x, x]);
    }
    Ok(())
}

#[test]
fn cached_audition_remains_pinned_but_export_and_save_recheck_disk() -> Result<()> {
    let (dir, path, mut doc) = fixture()?;
    let wav = dir.path().join("tone.wav");
    doc.bind_media(&path)?;
    let mut pool = brotools_engine::MediaPool::default();
    doc.audition(&path, &mut pool)?;
    let clip = &doc.tracks[0].clips[0];
    let tile = pool.peak_tile(&path, doc.sample_rate, clip, 8192)?;
    let mut clone = pool.clone();
    assert!(std::sync::Arc::ptr_eq(
        &tile,
        &clone.peak_tile(&path, doc.sample_rate, clip, 8192)?
    ));
    let mut shortened = clip.clone();
    shortened.frames = 2;
    assert_eq!(
        clone
            .peak_tile(&path, doc.sample_rate, &shortened, 8192)?
            .len(),
        2
    );
    let stamp = wav.metadata()?.modified()?;
    let mut bytes = fs::read(&wav)?;
    bytes[47] ^= 0x40;
    fs::write(&wav, bytes)?;
    fs::File::options()
        .write(true)
        .open(&wav)?
        .set_modified(stamp)?;
    let mut player = doc.audition(&path, &mut clone)?;
    player.play();
    let mut out = [[0.; 2]; 2];
    player.render(&mut out);
    assert_eq!(out[1], [1.; 2]);
    assert!(doc.compile(&path, &mut clone).is_err());
    assert!(doc.save_new_cached(&path, &mut clone).is_err());
    assert!(!path.exists());
    assert!(doc.prepare(&path).is_err());
    Ok(())
}

#[test]
fn consolidated_stems_and_range_bounce_reconstruct_the_master() -> Result<()> {
    use brotools_engine::{GainPoint, Send, Track};
    for routed in [false, true] {
        let (dir, path, mut doc) = fixture()?;
        doc.tracks[0].gain = 0.75;
        doc.tracks[1].balance = -0.375;
        for t in &mut doc.tracks {
            t.clips[0].start = 127;
            t.gain_points = vec![
                GainPoint {
                    frame: 126,
                    gain: 0.3,
                    step: false,
                },
                GainPoint {
                    frame: 130,
                    gain: 0.9,
                    step: false,
                },
            ]
            .into();
        }
        if routed {
            let mut bus = Track::auxiliary("Returns".into());
            bus.gain = 0.875;
            bus.gain_points = doc.tracks[0].gain_points.clone();
            doc.tracks[0].routing.output = Some("Returns".into());
            doc.tracks[1].routing.sends.push(Send {
                bus: "Returns".into(),
                gain: 0.25,
                pre_fader: true,
                pan: None,
                ..Default::default()
            });
            doc.tracks.insert(0, bus);
        }
        let root = dir.path();
        let mix = root.join("mix.wav");
        let reference = root.join("whole.wav");
        let range = 2..131;
        doc.prepare(&path)?.bounce_range(&mix, range.clone())?;
        doc.prepare(&path)?.bounce(&reference)?;
        let read = |p: &std::path::Path| -> Result<Vec<f32>> {
            Ok(hound::WavReader::open(p)?
                .samples::<f32>()
                .collect::<std::result::Result<_, _>>()?)
        };
        assert_eq!(read(&mix)?, read(&reference)?[4..]);
        let dest = root.join("prints");
        let mut pool = Default::default();
        assert!(
            doc.print_stems(&path, &dest, Some(1..132), &mut pool)
                .is_err()
        );
        assert!(!dest.exists());
        let session = doc.print_stems(&path, &dest, Some(range), &mut pool)?;
        assert!(doc.print_stems(&path, &dest, None, &mut pool).is_err());
        let consolidated = Session::load(&session)?;
        assert_eq!(consolidated.tracks.len(), 2);
        assert!(consolidated.tracks.iter().all(|t| t.routing.direct()
            && t.clips[0].start == 0
            && t.clips[0].frames == 129
            && t.clips[0].sha256.is_some()));
        if routed {
            assert_eq!(consolidated.tracks[1].name, "Returns");
        }
        fs::remove_file(root.join("tone.wav"))?;
        let moved = root.join("moved");
        fs::rename(dest, &moved)?;
        let reconstructed = root.join("reconstructed.wav");
        consolidated
            .prepare(&moved.join("Stems.brotools"))?
            .bounce(&reconstructed)?;
        assert_eq!(fs::read(mix)?, fs::read(reconstructed)?);
    }
    Ok(())
}

#[test]
fn open_legacy_collection_rejects_changed_samples_with_same_stamp() -> Result<()> {
    let (dir, path, doc) = fixture()?;
    let mut pool = brotools_engine::MediaPool::default();
    doc.audition(&path, &mut pool)?;
    let wav = dir.path().join("tone.wav");
    let stamp = wav.metadata()?.modified()?;
    let original = fs::read(&wav)?;
    let mut changed = original.clone();
    changed[47] ^= 0x40;
    fs::write(&wav, changed)?;
    fs::File::options()
        .write(true)
        .open(&wav)?
        .set_modified(stamp)?;
    let dest = dir.path().join("collected");
    assert!(
        doc.collect_with_pool(&path, &dest, None, Some(&pool))
            .is_err()
    );
    assert!(!dest.exists());
    fs::write(&wav, original)?;
    let mut invalid = doc.clone();
    invalid.tracks[0].clips[0].offset = 35;
    assert!(
        invalid
            .collect_with_pool(&path, &dest, None, Some(&pool))
            .is_err()
    );
    assert!(!dest.exists());
    doc.collect_with_pool(&path, &dest, None, Some(&pool))?;
    Ok(())
}

#[test]
fn visible_peak_tiles_survive_many_splits_and_release_unused_data() -> Result<()> {
    let (dir, path, doc) = fixture()?;
    let wav = dir.path().join("tone.wav");
    let mut writer = hound::WavWriter::create(
        wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for value in 0..512i16 {
        writer.write_sample(value)?;
    }
    writer.finalize()?;
    let mut pool = brotools_engine::MediaPool::default();
    doc.audition(&path, &mut pool)?;
    let mut visible = vec![];
    for i in 0..128 {
        let mut c = doc.tracks[0].clips[0].clone();
        c.offset = i * 4;
        visible.push((c.clone(), pool.peak_tile(&path, 48000, &c, 8192)?));
    }
    for (c, a) in &visible {
        assert!(std::sync::Arc::ptr_eq(
            a,
            &pool.peak_tile(&path, 48000, c, 8192)?
        ));
    }
    let weak = std::sync::Arc::downgrade(&visible[0].1);
    drop(visible);
    assert!(weak.upgrade().is_none());
    Ok(())
}

#[test]
fn crossfades_keep_source_anchors_and_power_through_splits() -> Result<()> {
    use brotools_engine::FadeShape;
    let (_dir, path, mut doc) = fixture()?;
    let mut early = doc.tracks[0].clips[0].clone();
    early.start = 10;
    let mut late = early.clone();
    late.start += 1;
    doc.tracks.truncate(1);
    doc.tracks[0].clips = vec![late, early];
    assert_eq!(doc.tracks[0].crossfade(Some(12), FadeShape::EqualPower)?, 1);
    let a = doc.tracks[0].clips[1].fades.unwrap();
    let b = doc.tracks[0].clips[0].fades.unwrap();
    for n in 0..3 {
        assert!((a.level(n + 1).powi(2) + b.level(n).powi(2) - 1.).abs() < 1e-6);
    }
    assert_eq!(
        [a.level(1), b.level(0), a.level(3), b.level(2)],
        [1., 0., 0., 1.]
    );
    doc.split(0, 0, 12)?;
    doc.save_new(&path)?;
    let mut p = Session::load(&path)?.prepare(&path)?;
    p.seek(11);
    p.play();
    let mut out = [[0.; 2]; 3];
    p.render(&mut out);
    assert_eq!(out, [[0.5; 2], [0.; 2], [-0.5; 2]]);
    Ok(())
}

#[test]
fn curved_fade_presets_are_complementary_and_survive_a_session() -> Result<()> {
    use brotools_engine::{FadeShape, Fades};
    for (shape, quarter) in [
        (FadeShape::SCurve, 0.15625),
        (FadeShape::Fast, 0.4375),
        (FadeShape::Slow, 0.0625),
    ] {
        let first = Fades {
            first: 0,
            end: 101,
            fade_in: 101,
            fade_out: 0,
            in_shape: shape,
            out_shape: shape,
        };
        let last = Fades {
            fade_in: 0,
            fade_out: 101,
            ..first
        };
        assert_eq!(first.level(25), quarter);
        assert_eq!(last.level(25), 1. - quarter);
        for frame in 0..=100 {
            let x = first.level(frame);
            assert!((0.0..=1.0).contains(&x));
            assert!((x + last.level(frame) - 1.).abs() < 1e-6);
            assert!(x <= first.level(frame + 1));
        }
        let (_dir, path, mut doc) = fixture()?;
        let track = &mut doc.tracks[0];
        let mut other = track.clips[0].clone();
        other.start += 1;
        track.clips.push(other);
        assert_eq!(track.crossfade(None, shape)?, 1);
        doc.save_new(&path)?;
        let saved = Session::load(&path)?;
        let pair = &saved.tracks[0].clips;
        assert_eq!(pair[0].fades.unwrap().out_shape, shape);
        assert_eq!(pair[1].fades.unwrap().in_shape, shape);
    }
    Ok(())
}

#[test]
fn batch_fades_reject_ambiguous_overlaps_as_one_transaction() -> Result<()> {
    use brotools_engine::FadeShape;
    let (_dir, _path, mut doc) = fixture()?;
    let t = &mut doc.tracks[0];
    let orig = t.clips[0].clone();
    t.clips = [4, 0, 2, 7]
        .map(|start| {
            let mut copy = orig.clone();
            copy.start = start;
            copy
        })
        .to_vec();
    let before = t.clone();
    assert!(t.crossfade(None, FadeShape::Linear).is_err());
    assert_eq!(*t, before);
    t.clips[3].start = 3;
    let before = t.clone();
    assert!(t.crossfade(None, FadeShape::EqualPower).is_err());
    assert_eq!(*t, before);
    t.clips.pop();
    assert_eq!(t.crossfade(None, FadeShape::Linear)?, 2);
    let center = t.clips[2].fades.unwrap();
    assert_eq!(
        [
            center.level(0),
            center.level(1),
            center.level(2),
            center.level(3)
        ],
        [0., 1., 1., 0.]
    );
    assert_eq!(t.clips[0].start, 4);
    Ok(())
}

#[test]
fn reapplying_a_fade_across_a_split_never_introduces_a_jump() -> Result<()> {
    use brotools_engine::FadeShape;
    for split in [0, 1] {
        let (_dir, _path, mut doc) = fixture()?;
        let track = &mut doc.tracks[0];
        track.clips[0].frames = 100;
        let mut late = track.clips[0].clone();
        late.start = 60;
        late.media = "second.wav".into();
        track.clips.push(late);
        track.crossfade(Some(70), FadeShape::EqualPower)?;
        doc.split(0, split, 80)?;
        let before = doc.clone();
        let at = if split == 0 { 70 } else { 90 };
        assert!(
            doc.tracks[0]
                .crossfade(Some(at), FadeShape::Linear)
                .is_err()
        );
        assert_eq!(before, doc);
    }
    Ok(())
}

#[test]
fn batch_replacement_checks_final_envelopes_only() -> Result<()> {
    use brotools_engine::FadeShape;
    let (_dir, _path, mut doc) = fixture()?;
    let t = &mut doc.tracks[0];
    let model = t.clips[0].clone();
    t.clips = [0, 6, 8]
        .map(|start| {
            let mut c = model.clone();
            c.start = start;
            c.frames = 8;
            c
        })
        .to_vec();
    t.crossfade(None, FadeShape::Linear)?;
    t.clips[0].start = 2;
    t.clips[2].start = 12;
    let before = t.clone();
    assert!(t.crossfade(Some(7), FadeShape::Linear).is_err());
    assert_eq!(before, *t);
    t.crossfade(None, FadeShape::Linear)?;
    let f = t.clips[1].fades.unwrap();
    assert_eq!((f.fade_in, f.fade_out), (4, 2));
    Ok(())
}

#[test]
fn inherited_ramps_at_opposite_edges_are_protected() -> Result<()> {
    use brotools_engine::{FadeShape, Fades};
    for incoming in [false, true] {
        let (_dir, _path, mut doc) = fixture()?;
        doc.tracks.truncate(1);
        let a = &mut doc.tracks[0].clips[0];
        a.frames = 100;
        a.start = if incoming { 75 } else { 0 };
        a.fades = Some(Fades {
            first: 0,
            end: 100,
            fade_in: if incoming { 40 } else { 0 },
            fade_out: if incoming { 0 } else { 40 },
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::Linear,
        });
        let mut other = a.clone();
        other.start = if incoming { 0 } else { 75 };
        other.media = "other.wav".into();
        other.fades = None;
        doc.split(0, 0, if incoming { 105 } else { 70 })?;
        doc.tracks[0].clips.push(other);
        let before = doc.clone();
        assert!(
            doc.tracks[0]
                .crossfade(Some(80), FadeShape::EqualPower)
                .is_err()
        );
        assert_eq!(doc, before);
    }
    Ok(())
}

#[test]
fn short_routed_loops_match_individual_samples_during_live_ramps() -> Result<()> {
    use brotools_engine::{GainPoint, Send, Track};
    let (_dir, path, mut doc) = fixture()?;
    doc.minimum_frames = Some(131);
    doc.tracks[1].clips[0].start = 2;
    doc.tracks[0].routing.output = Some("A".into());
    doc.tracks[0].routing.sends.push(Send {
        bus: "B".into(),
        gain: 0.375,
        pre_fader: true,
        pan: None,
        ..Default::default()
    });
    let mut a = Track::auxiliary("A".into());
    a.routing.output = Some("B".into());
    doc.tracks.push(a);
    doc.tracks.push(Track::auxiliary("B".into()));
    for t in &mut doc.tracks {
        t.gain_points = vec![
            GainPoint {
                frame: 1,
                gain: 0.25,
                step: false,
            },
            GainPoint {
                frame: 5,
                gain: 0.9,
                step: false,
            },
        ]
        .into();
    }
    for length in [1, 2, 3, 4, 5, 7, 15, 31, 42, 63, 64, 65, 129] {
        let mut bulk = doc.prepare(&path)?;
        let mut reference = doc.prepare(&path)?;
        for p in [&mut bulk, &mut reference] {
            p.set_loop(Some(1..1 + length))?;
            p.seek(1 + length / 2);
            p.enable_monitoring();
            p.play();
        }
        for (i, size) in [13, 16, 67, 129, 255, 4096].into_iter().enumerate() {
            let mut src = doc.tracks[0].clone();
            src.mute = i % 2 == 0;
            let mut bus = doc.tracks[3].clone();
            bus.balance = if i % 2 == 0 { -0.75 } else { 0.375 };
            for player in [&bulk, &reference] {
                let m = player.mixer();
                m.set(0, &src);
                m.set(3, &bus);
            }
            let mut expected = vec![[0.; 2]; size];
            let mut actual = expected.clone();
            for f in expected.chunks_mut(1) {
                reference.render(f);
            }
            bulk.render(&mut actual);
            assert_eq!(bulk.position(), reference.position());
            assert_eq!(actual, expected, "period {length}, size {size}");
        }
    }
    Ok(())
}

#[test]
fn batch_headers_report_every_issue_and_gate_the_two_placements() -> Result<()> {
    use brotools_engine::WavBatch;
    let (dir, project, _) = fixture()?;
    let ordinary = dir.path().join("tone.wav");
    let missing = dir.path().join("offline.wav");
    let mut raw = fs::read(&ordinary)?;
    // Odd JUNK between fmt and data. The padding byte is outside the declared length.
    let offset = raw.windows(4).position(|w| w == b"data").unwrap();
    raw.splice(offset..offset, *b"JUNK\x01\x00\x00\x00\x7f\x00");
    raw.extend_from_slice(b"bext");
    raw.extend(602u32.to_le_bytes());
    let field = raw.len() + 338;
    raw.extend([0; 602]);
    let size = (raw.len() - 8) as u32;
    raw[4..8].copy_from_slice(&size.to_le_bytes());
    let valid = dir.path().join("valid.bwf");
    fs::write(&valid, &raw)?;
    let invalid = dir.path().join("invalid.wav");
    raw[field..field + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    fs::write(&invalid, &raw)?;
    let files = [valid.clone(), missing, ordinary.clone(), invalid.clone()];
    let report = WavBatch::inspect(&files);
    assert_eq!(report.files.len(), 4);
    assert_eq!(report.files[0].spot_frame, Some(0));
    assert!(report.files[1].audio_error.is_some());
    assert!(
        report.files[2]
            .spot_error
            .as_ref()
            .unwrap()
            .contains("missing BWF")
    );
    assert!(
        report.files[3]
            .spot_error
            .as_ref()
            .unwrap()
            .contains("invalid time of day")
    );
    assert!(!report.compatible(None, false));
    let report = WavBatch::inspect(&[valid.clone(), ordinary, invalid.clone()]);
    assert!(report.compatible(Some(48000), false));
    assert!(!report.compatible(None, true));
    // A session converts them to its rate.
    assert!(report.compatible(Some(44100), false));
    let timed = WavBatch::inspect(std::slice::from_ref(&valid));
    assert!(timed.compatible(None, true));
    assert!(!WavBatch::inspect(&[]).compatible(None, false));
    assert!(Session::broadcast_stems(&project, &[valid.clone(), invalid.clone()]).is_err());
    assert_eq!(fs::read(invalid)?, raw);
    let mut session = Session::broadcast_stems(&project, &[valid])?.prepare(&project)?;
    let mut output = [[0_f32; 2]; 4];
    session.play();
    session.render(&mut output);
    assert_eq!(output, [[0.; 2], [0.5; 2], [-0.5; 2], [0.25; 2]]);
    Ok(())
}

#[test]
fn take_selection_comp_range_and_revision_keep_original_edits() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks.truncate(1);
    doc.duplicate_take(0)?;
    assert!(doc.tracks[1].mute);
    let alt = &mut doc.tracks[1].clips[0];
    alt.start = 1;
    alt.frames = 3;
    alt.gain = 0.5;
    let before = doc.clone();
    doc.comp_take(1, 1..3)?;
    assert_eq!(doc.tracks[1], before.tracks[1]);
    assert_eq!(
        doc.tracks[0]
            .clips
            .iter()
            .map(|c| (c.start, c.offset, c.frames))
            .collect::<Vec<_>>(),
        [(0, 0, 1), (1, 0, 2), (3, 3, 1)]
    );
    doc.save_new(&path)?;
    let mut loaded = Session::load(&path)?;
    assert_eq!(loaded, doc);
    let mut out = [[0.; 2]; 4];
    let mut player = loaded.prepare(&path)?;
    player.play();
    player.render(&mut out);
    assert_eq!(out, [[0.; 2], [0.; 2], [0.25; 2], [0.25; 2]]);
    loaded.select_take(1)?;
    assert!(loaded.tracks[0].mute && !loaded.tracks[1].mute);
    loaded.duplicate_take(1)?;
    assert_eq!(loaded.tracks[2].take.unwrap().lane, 2);
    assert!(loaded.tracks[2].mute);
    let mut history = brotools_engine::History::default();
    history.record(before.clone());
    history.undo(&mut loaded);
    assert_eq!(loaded, before);
    history.redo(&mut loaded);
    assert_eq!(loaded.tracks.len(), 3);
    Ok(())
}

#[test]
fn stereo_comp_stages_both_sides_and_rejects_duplicate_members() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    for (index, track) in doc.tracks.iter_mut().enumerate() {
        track.take = Some(brotools_engine::Take {
            group: 1,
            lane: 0,
            side: (index + 1) as u8,
        });
        track.balance = if index == 0 { -1. } else { 1. };
    }
    doc.duplicate_take(1)?;
    assert_eq!(doc.tracks.len(), 4);
    doc.tracks[2].clips[0].gain = -1.;
    doc.tracks[3].clips[0].gain = 0.5;
    doc.tracks[3].clips[0].start = 3;
    let before = doc.clone();
    assert!(doc.comp_take(2, 1..3).is_err());
    assert_eq!(doc, before);
    doc.tracks[3].clips[0].start = 0;
    doc.comp_take(3, 1..3)?;
    let mut output = [[0.; 2]; 4];
    let mut player = doc.prepare(&path)?;
    player.play();
    player.render(&mut output);
    assert_eq!(output, [[0., 0.], [-0.5, 0.25], [0.5, -0.25], [0.25, 0.25]]);
    doc.select_take(3)?;
    assert_eq!(
        doc.tracks.iter().map(|t| t.mute).collect::<Vec<_>>(),
        [true, true, false, false]
    );
    doc.tracks[3].take = doc.tracks[2].take;
    assert!(doc.prepare(&path).is_err());
    assert!(doc.select_take(1).is_err());
    Ok(())
}

#[test]
fn shuffle_delete_respects_gaps_overlaps_and_source_positions() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    let track = &mut doc.tracks[0];
    let mut early = track.clips[0].clone();
    early.start = 9;
    early.frames = 1;
    let mut late = early.clone();
    late.start = 15;
    late.offset = 2;
    track.clips[0].start = 10;
    track.clips.extend([late.clone(), early.clone()]);
    track.clips[1].start = 13;
    let original = track.clone();
    assert!(track.shuffle_delete(0).is_err());
    assert_eq!(*track, original);
    track.clips[1].start = 15;
    track.shuffle_delete(0)?;
    late.start = 11;
    assert_eq!(track.clips, [late, early]);
    doc.prepare(&path)?;
    Ok(())
}

#[test]
fn strips_and_sends_place_each_side_on_their_own() -> Result<()> {
    use brotools_engine::{GainPoint, Pan, Send, Track};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pan.brotools");
    let source = dir.path().join("wide.wav");
    let mut w = hound::WavWriter::create(
        &source,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for _ in 0..600 {
        w.write_sample(0.5f32)?;
        w.write_sample(0.25f32)?;
    }
    w.finalize()?;
    let mut doc = Session::stems(&path, &[source])?;
    let play = |doc: &Session| -> Result<Vec<[f32; 2]>> {
        let mut p = doc.prepare(&path)?;
        let mut out = vec![[0.; 2]; 600];
        p.play();
        p.render(&mut out);
        Ok(out)
    };
    let near = |a: [f32; 2], b: [f32; 2]| {
        assert!(
            (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5,
            "{a:?} {b:?}"
        );
    };
    let half = 0.5f32.sqrt();
    let center = 10. * 0.5f32.log10();
    let pan = |left, right| {
        Some(Pan {
            left,
            right,
            center,
        })
    };
    // Wide open is the source itself, reversed sides swap, mono ignores the right.
    doc.tracks[0].pan = pan(-1., Some(1.));
    near(play(&doc)?[9], [0.5, 0.25]);
    doc.tracks[0].pan = pan(1., Some(-1.));
    near(play(&doc)?[9], [0.25, 0.5]);
    doc.tracks[0].pan = pan(0., None);
    near(play(&doc)?[9], [0.5 * half; 2]);
    doc.tracks[0].pan = pan(0., Some(0.));
    near(play(&doc)?[9], [0.75 * half; 2]);

    // The slow path with automation agrees with the constant one.
    let still = play(&doc)?;
    let flat = |frame| GainPoint {
        frame,
        gain: 1.,
        step: false,
    };
    doc.tracks[0].gain_points = vec![flat(0), flat(500)].into();
    for (a, b) in play(&doc)?.into_iter().zip(still) {
        near(a, b);
    }
    doc.tracks[0].gain_points = Default::default();

    // One send follows the strip, one has its own place, one leaves early.
    doc.tracks.push(Track::auxiliary("Bus".into()));
    doc.tracks[0].routing.output = Some("Bus".into());
    doc.tracks[0].pan = pan(-1., None);
    doc.tracks[0].gain = 0.5;
    near(play(&doc)?[9], [0.25, 0.]);
    doc.tracks[0].routing.sends = vec![Send {
        bus: "Bus".into(),
        gain: 1.,
        pre_fader: false,
        pan: pan(1., None),
        ..Default::default()
    }];
    near(play(&doc)?[9], [0.25, 0.25]);
    doc.tracks[0].routing.sends[0].pre_fader = true;
    near(play(&doc)?[9], [0.25, 0.5]);
    doc.tracks[0].routing.sends[0].pan = None;
    near(play(&doc)?[9], [0.75, 0.25]);
    let stems = doc.print_stems(
        &path,
        &dir.path().join("stems"),
        None,
        &mut Default::default(),
    )?;
    let mut printed = Session::load(&stems)?.prepare(&stems)?;
    let mut out = [[0.; 2]; 10];
    printed.play();
    printed.render(&mut out);
    near(out[9], [0.75, 0.25]);

    // Live moves glide and arrive.
    let mut p = doc.prepare(&path)?;
    p.enable_monitoring();
    let mixer = p.mixer();
    p.play();
    let mut out = vec![[0.; 2]; 600];
    p.render(&mut out[..100]);
    let mut moved = doc.tracks[0].clone();
    moved.pan = pan(1., None);
    // Other sends than it was prepared with belong to another graph.
    for change in [
        |t: &mut Track| t.routing.sends.clear(),
        |t: &mut Track| t.routing.sends.push(t.routing.sends[0].clone()),
        |t: &mut Track| t.routing.sends[0].pan = t.pan,
        |t: &mut Track| t.routing.sends[0].pre_fader ^= true,
    ] {
        let mut other = moved.clone();
        change(&mut other);
        assert!(!mixer.set(0, &other));
    }
    mixer.set(0, &moved);
    p.render(&mut out[100..]);
    near(out[99], [0.75, 0.25]);
    assert!(out[150][0] < 0.75 && out[150][0] > 0.5);
    near(out[590], [0.5, 0.5]);

    // The graph is built for a pan or a balance, and says so on a change.
    moved.pan = None;
    assert!(!mixer.set(0, &moved));
    p.seek(0);
    p.play();
    p.render(&mut out);
    near(out[590], [0.5, 0.5]);

    // A send with its own pan ignores the balance, before and after the fader,
    // on the constant path and on the automated one.
    let mut bent = doc.clone();
    bent.tracks[0].pan = None;
    bent.tracks[0].balance = 1.;
    for (pre_fader, level) in [(false, 0.25), (true, 0.5)] {
        bent.tracks[0].routing.sends[0].pre_fader = pre_fader;
        bent.tracks[0].routing.sends[0].pan = pan(-1., None);
        for points in [vec![], vec![flat(0), flat(500)]] {
            bent.tracks[0].gain_points = points.into();
            near(play(&bent)?[9], [level, 0.125]);
        }
    }

    doc.tracks[0].balance = 0.5;
    assert!(doc.prepare(&path).is_err());
    doc.tracks[0].balance = 0.;
    doc.tracks[0].pan = pan(1.5, None);
    assert!(doc.prepare(&path).is_err());
    Ok(())
}

/// One second of a constant signal, half as loud on the right.
fn steady(dir: &Path) -> Result<(PathBuf, Session)> {
    let source = dir.join("steady.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&source, spec)?;
    for _ in 0..48_000 {
        w.write_sample(0.5f32)?;
        w.write_sample(0.25f32)?;
    }
    w.finalize()?;
    let path = dir.join("steady.brotools");
    let doc = Session::stems(&path, &[source])?;
    Ok((path, doc))
}
fn moving(points: &[(u64, f32, Option<f32>, bool)]) -> std::sync::Arc<[brotools_engine::PanPoint]> {
    let point = |&(frame, left, right, step)| brotools_engine::PanPoint {
        frame,
        left,
        right,
        step,
    };
    points.iter().map(point).collect()
}

#[test]
fn pans_and_sends_move_over_time() -> Result<()> {
    use brotools_engine::{GainPoint, Pan, Send, Track, plugins::Insert};
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = steady(dir.path())?;
    let render = |doc: &Session, from: u64, size: usize, count: usize| -> Result<Vec<[f32; 2]>> {
        let mut p = doc.prepare(&path)?;
        p.seek(from);
        p.play();
        let mut out = vec![[0.; 2]; count];
        out.chunks_mut(size).for_each(|part| p.render(part));
        Ok(out)
    };
    let pan = |left, right| Pan {
        left,
        right,
        center: -3.,
    };
    let near = |a: [f32; 2], b: [f32; 2], within: f32| {
        let close = a.iter().zip(b).all(|(a, b)| (a - b).abs() <= within);
        assert!(close, "{a:?} is not {b:?}");
    };
    // What a pan resting at the same place gives.
    let rest = |doc: &Session, left: f32, right: Option<f32>| -> Result<[f32; 2]> {
        let mut doc = doc.clone();
        doc.tracks[0].pan = Some(pan(left, right));
        doc.tracks[0].pan_points = Default::default();
        Ok(render(&doc, 0, 512, 1)?[0])
    };
    doc.tracks[0].pan = Some(pan(0., Some(0.)));
    doc.tracks[0].pan_points = moving(&[
        (1_000, -1., Some(1.), false),
        (31_000, 1., Some(-1.), true),
        (40_000, 0., Some(0.), false),
    ]);
    let whole = render(&doc, 0, 512, 48_000)?;
    for (frame, at) in [
        (0, -1.),
        (1_000, -1.),
        (8_500, -0.5),
        (16_000, 0.),
        (23_437, 0.4958),
        (31_000, 1.),
        (39_999, 1.),
        (40_000, 0.),
        (47_999, 0.),
    ] {
        near(whole[frame], rest(&doc, at, Some(-at))?, 2e-4);
    }
    // Block sizes and seeks land on the same samples.
    assert_eq!(render(&doc, 0, 77, 48_000)?, whole);
    assert_eq!(render(&doc, 20_011, 300, 9_000)?, whole[20_011..29_011]);

    // Stems print the same moves.
    let stems = doc.print_stems(
        &path,
        &dir.path().join("Stems"),
        None,
        &mut Default::default(),
    )?;
    let printed = Session::load(&stems)?;
    let mut player = printed.prepare(&stems)?;
    player.play();
    let mut out = vec![[0.; 2]; 48_000];
    player.render(&mut out);
    assert_eq!(out, whole);

    // A moving send on its own path, behind an insert that adds latency.
    let mut late = Insert::new("gate");
    late.params.insert("look_ahead".into(), 1.);
    late.params.insert("threshold".into(), -90.);
    late.params.insert("range".into(), 0.);
    let gain = |frame, gain, step| GainPoint { frame, gain, step };
    doc.tracks[0].gain = 0.;
    doc.tracks.push(Track::auxiliary("Bus".into()));
    doc.tracks[0].routing.sends = vec![Send {
        suspended: Default::default(),
        trim_points: Default::default(),
        surround: None,
        mute_points: Default::default(),
        mark: Default::default(),
        bus: "Bus".into(),
        gain: 0.5,
        mute: false,
        pre_fader: true,
        pan: Some(pan(0., Some(0.))),
        gain_points: vec![gain(10_000, 1., false), gain(20_000, 0., true)].into(),
        pan_points: moving(&[(0, -1., Some(1.), true), (15_000, 1., Some(-1.), true)]),
        still: None,
        safe: false,
    }];
    let plain = render(&doc, 0, 512, 24_000)?;
    near(plain[9_000], [0.25, 0.125], 1e-6);
    near(plain[14_999], [0.12501, 0.0625], 1e-4);
    near(plain[15_000], [0.0625, 0.125], 1e-4);
    near(plain[21_000], [0.; 2], 1e-6);
    doc.tracks[0].inserts = vec![late];
    let latency = doc.prepare(&path)?.latency();
    assert!(latency > 0);
    let delayed = render(&doc, 0, 100, 24_000)?;
    for frame in [9_000, 14_999, 15_000, 15_001, 19_000, 21_000] {
        near(delayed[frame + latency], plain[frame], 1e-5);
    }
    Ok(())
}
#[test]
fn a_loop_restarts_moving_pans() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = steady(dir.path())?;
    doc.tracks[0].pan = Some(brotools_engine::Pan {
        left: 0.,
        right: Some(0.),
        center: -3.,
    });
    doc.tracks[0].pan_points = moving(&[(0, -1., Some(1.), false), (1_000, 1., Some(-1.), false)]);
    for range in [100..101, 100..103, 100..190, 100..700] {
        let mut p = doc.prepare(&path)?;
        let length = (range.end - range.start) as usize;
        p.seek(range.start);
        p.play();
        let mut once = vec![[0.; 2]; length];
        p.render(&mut once);
        p.set_loop(Some(range.clone()))?;
        p.seek(range.start);
        p.play();
        let mut out = vec![[0.; 2]; 2_000];
        p.render(&mut out);
        for (n, x) in out.iter().enumerate() {
            assert_eq!(*x, once[n % length], "{range:?} at {n}");
        }
    }
    Ok(())
}
#[test]
fn impossible_pan_moves_are_refused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = steady(dir.path())?;
    // Nothing to move.
    doc.tracks[0].pan_points = moving(&[(0, 0., Some(0.), false)]);
    assert!(doc.prepare(&path).is_err());
    doc.tracks[0].pan = Some(brotools_engine::Pan {
        left: 0.,
        right: Some(0.),
        center: -3.,
    });
    doc.prepare(&path)?;
    for bad in [
        &[(0, 0., None, false)][..],
        &[(0, 1.5, Some(0.), false)],
        &[(0, 0., Some(f32::NAN), false)],
        &[(5, 0., Some(0.), false), (5, 1., Some(0.), false)],
        &[(100, 0., Some(0.), false), (50, 1., Some(0.), false)],
    ] {
        doc.tracks[0].pan_points = moving(bad);
        assert!(doc.prepare(&path).is_err(), "{bad:?}");
    }
    Ok(())
}

#[test]
fn every_sample_of_a_pan_move_sits_where_a_resting_pan_would() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = steady(dir.path())?;
    let first = |doc: &Session, count: usize| -> Result<Vec<[f32; 2]>> {
        let mut p = doc.prepare(&path)?;
        p.play();
        let mut out = vec![[0.; 2]; count];
        p.render(&mut out);
        Ok(out)
    };
    for center in [0., -1., -3., -6.] {
        for (from, to) in [(-1f32, -0.99f32), (0.9, 1.), (-1., 1.)] {
            let pan = |left| brotools_engine::Pan {
                left,
                right: None,
                center,
            };
            doc.tracks[0].pan = Some(pan(0.));
            doc.tracks[0].pan_points = moving(&[(0, from, None, false), (100, to, None, false)]);
            let moved = first(&doc, 101)?;
            doc.tracks[0].pan_points = Default::default();
            for (n, got) in moved.iter().enumerate() {
                let at = (from + (to - from) * n as f32 / 100.).clamp(-1., 1.);
                doc.tracks[0].pan = Some(pan(at));
                let want = first(&doc, 1)?[0];
                let close = got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.004);
                assert!(
                    close,
                    "{center} dB, {from} to {to}, sample {n}: {got:?} not {want:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn strips_report_their_levels_on_both_sides_of_the_fader() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks[0].gain = 0.5;
    doc.tracks[0].balance = 1.;
    doc.tracks[1].mute = true;
    let mut pool = brotools_engine::MediaPool::default();
    let mut plain = doc.audition(&path, &mut pool)?;
    let mut p = doc.metered(&path, &mut pool)?;
    let mixer = p.mixer();
    p.enable_monitoring();
    let (mut a, mut b) = ([[0.; 2]; 4], [[0.; 2]; 4]);
    for (player, out) in [(&mut plain, &mut a), (&mut p, &mut b)] {
        player.play();
        player.render(out);
    }
    assert_eq!(a, b, "metering leaves the sound alone");
    assert_eq!(mixer.take_peaks(0), [[0.5, 0.5], [0., 0.25]]);
    // A muted strip still shows what arrives at its fader.
    assert_eq!(mixer.take_peaks(1), [[0.5, 0.5], [0., 0.]]);
    assert_eq!(mixer.take_peaks(0), [[0.; 2]; 2], "a look starts afresh");
    assert_eq!(mixer.take_peaks(9), [[0.; 2]; 2]);
    // Automation counts behind the fader only.
    doc.tracks[0].gain_points = [brotools_engine::GainPoint {
        frame: 0,
        gain: 0.5,
        step: false,
    }]
    .into();
    let mut p = doc.metered(&path, &mut pool)?;
    p.play();
    p.render(&mut b);
    assert_eq!(p.mixer().take_peaks(0), [[0.5, 0.5], [0., 0.125]]);
    // Players for everything else stay quiet.
    assert_eq!(plain.mixer().take_peaks(0), [[0.; 2]; 2]);
    Ok(())
}

#[test]
fn sends_report_what_leaves_through_them() -> Result<()> {
    use brotools_engine::{GainPoint, Pan, Send, Track};
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks.push(Track::auxiliary("Verb".into()));
    doc.outputs = vec![brotools_engine::HardwareOutput {
        name: "Phones".into(),
        first: 2,
        stereo: true,
        ..Default::default()
    }];
    let send = |bus: &str, pre_fader| Send {
        bus: bus.into(),
        gain: 0.5,
        pre_fader,
        ..Default::default()
    };
    let both = Some(Pan {
        left: -1.,
        right: Some(1.),
        center: 0.,
    });
    let one = |left| {
        Some(Pan {
            left,
            right: None,
            center: 0.,
        })
    };
    doc.tracks[0].gain = 0.5;
    doc.tracks[0].routing.sends = vec![
        send("Verb", false),
        send("Verb", true),
        Send {
            mute: true,
            ..send("Verb", true)
        },
        Send {
            pan: both,
            ..send("Phones", true)
        },
        Send {
            pan: one(1.),
            ..send("Phones", true)
        },
    ];
    // A muted track goes on ahead of its fader.
    doc.tracks[1].mute = true;
    doc.tracks[1].routing.sends = vec![send("Verb", false), send("Phones", true)];
    let mut pool = brotools_engine::MediaPool::default();
    let peaks = |doc: &Session, pool: &mut _| -> Result<_> {
        let (mut plain, mut p) = (doc.audition(&path, pool)?, doc.metered(&path, pool)?);
        let (mut a, mut b) = ([[0.; 2]; 4], [[0.; 2]; 4]);
        for (player, out) in [(&mut plain, &mut a), (&mut p, &mut b)] {
            player.enable_monitoring();
            player.open_outputs(4);
            player.play();
            player.render(out);
        }
        assert_eq!(a, b, "metering leaves the sound alone");
        let all = |i| p.mixer().take_send_peaks(i).collect::<Vec<_>>();
        let found = [all(0), all(1), all(2), all(9)];
        assert!(all(0).iter().all(|p| *p == [0.; 2]), "a look starts afresh");
        assert!(plain.mixer().take_send_peaks(0).all(|p| p == [0.; 2]));
        Ok(found)
    };
    let still = peaks(&doc, &mut pool)?;
    let [first, second, ..] = &still;
    assert_eq!(first[..4], [[0.125; 2], [0.25; 2], [0.; 2], [0.25; 2]]);
    assert!(first[4][0] < 1e-6 && first[4][1] > 0.24, "{first:?}");
    assert_eq!(second[..], [[0.; 2], [0.25; 2]]);
    assert!(still[2].is_empty() && still[3].is_empty());
    // One send that moves takes the other way through the mixer.
    doc.tracks[0].routing.sends[0].gain_points = [0, 100]
        .map(|frame| GainPoint {
            frame,
            gain: 0.5,
            step: false,
        })
        .into();
    let moved = peaks(&doc, &mut pool)?;
    assert_eq!(moved[0][0], [0.0625; 2]);
    assert_eq!((&moved[0][1..], &moved[1]), (&still[0][1..], &still[1]));
    Ok(())
}

/// A linked pair feeding its own bus, the way older documents hold stereo.
fn linked() -> Result<(tempfile::TempDir, PathBuf, Session)> {
    let (dir, path, _) = fixture()?;
    let mut files = vec![];
    for (name, step) in [("left.wav", 1103), ("right.wav", 2801)] {
        let file = dir.path().join(name);
        let mut writer = hound::WavWriter::create(
            &file,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for n in 0..4000i32 {
            writer.write_sample((n * step % 30_000 - 15_000) as i16)?
        }
        writer.finalize()?;
        files.push(file);
    }
    let mut doc = Session::stems(&path, &files)?;
    doc.bind_media(&path)?;
    let mut bus = brotools_engine::Track::auxiliary("Vocals".into());
    (bus.gain, bus.origin) = (0.7, Some(40));
    bus.pan = Some(brotools_engine::Pan {
        left: -0.5,
        right: Some(0.25),
        center: -3.,
    });
    for (n, t) in doc.tracks.iter_mut().enumerate() {
        t.name = format!("Vocals · {}", ["L", "R"][n]);
        t.balance = [-1., 1.][n];
        t.origin = Some(41 + n as u64);
        t.routing.output = Some("Vocals".into());
        t.take = Some(brotools_engine::Take {
            group: 1,
            lane: 0,
            side: n as u8 + 1,
        });
        t.clips[0].frames = 3000;
        t.clips[0].gain = 0.8;
        t.clips[0].fades = Some(brotools_engine::Fades {
            in_shape: Default::default(),
            out_shape: Default::default(),
            first: 0,
            end: 3000,
            fade_in: 500,
            fade_out: 0,
        });
    }
    doc.tracks.insert(0, bus);
    Ok((dir, path, doc))
}

#[test]
fn joined_sides_sound_the_same_and_come_apart_again() -> Result<()> {
    let (dir, path, before) = linked()?;
    let mut doc = before.clone();
    doc.join_sides();
    assert_eq!(doc.tracks.len(), 1);
    let track = &doc.tracks[0];
    assert_eq!((track.name.as_str(), track.take), ("Vocals", None));
    assert!(!track.routing.auxiliary);
    let right = track.clips[0].right.as_ref().unwrap();
    assert_eq!(right.media.to_str(), Some("right.wav"));
    assert_eq!(doc.part_sides(&before), before);

    let render = |doc: &Session| -> Result<Vec<[f32; 2]>> {
        let mut out = vec![[0.; 2]; 3500];
        let mut p = doc.prepare(&path)?;
        p.play();
        out.chunks_mut(333).for_each(|b| p.render(b));
        Ok(out)
    };
    let (a, b) = (render(&before)?, render(&doc)?);
    assert!(a[2000][0] != a[2000][1]);
    for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
        assert!((a - b).abs() < 1e-6, "{a} {b}");
    }

    // Each side draws its own waveform.
    let mut pool = brotools_engine::MediaPool::default();
    doc.compile(&path, &mut pool)?;
    let clip = &doc.tracks[0].clips[0];
    let tiles = pool.peak_tiles(&path, 48000, clip, 8)?;
    assert!(tiles.len() == 2 && tiles[0] != tiles[1]);
    // Each has a sound of its own, which agrees with it.
    let sounds = pool.sounds(&path, 48000, clip)?;
    assert_eq!(sounds.len(), 2);
    for (sound, tile) in sounds.iter().zip(&tiles) {
        let all = tile.iter();
        let all = all.fold([0_f32; 2], |[l, h], v| [l.min(v[0]), h.max(v[1])]);
        assert_eq!(sound.peak(0..clip.frames as usize), all);
    }
    let whole = pool.peak_tile(&path, 48000, clip, 8)?;
    assert_eq!(*whole, pool.peaks(&path, 48000, clip, 8)?);
    let again = pool.peak_tile(&path, 48000, clip, 8)?;
    assert!(std::sync::Arc::ptr_eq(&whole, &again));
    let mut other = clip.clone();
    other.right.as_mut().unwrap().media = "left.wav".into();
    assert!(whole != pool.peak_tile(&path, 48000, &other, 8)?);
    for (n, peak) in whole.iter().enumerate() {
        assert_eq!(peak[0], tiles[0][n][0].min(tiles[1][n][0]));
        assert_eq!(peak[1], tiles[0][n][1].max(tiles[1][n][1]));
    }
    assert_eq!(pool.length(&path, 48000, clip), Some(4000));

    // Both recordings travel with the project.
    let moved = doc.collect_media(&path, &dir.path().join("Moved"), None)?;
    let kept = Session::load(&moved)?;
    let clip = &kept.tracks[0].clips[0];
    assert!(clip.right.as_ref().is_some_and(|r| r.media != clip.media));
    kept.prepare(&moved)?;
    Ok(())
}

#[test]
fn a_replaced_right_side_gets_a_new_waveform() -> Result<()> {
    let (dir, path, mut doc) = linked()?;
    let left = doc.clone();
    doc.join_sides();
    doc.tracks[0].clips[0].sha256 = None;
    doc.tracks[0].clips[0].right.as_mut().unwrap().sha256 = None;
    let mut pool = brotools_engine::MediaPool::default();
    doc.compile(&path, &mut pool)?;
    let clip = doc.tracks[0].clips[0].clone();
    let old = pool.peak_tile(&path, 48000, &clip, 8)?;
    // Only the left recording stays in use while the right one is replaced.
    let mut one = left;
    one.tracks.truncate(2);
    pool.retain_referenced(&path, &one, &Default::default());
    fs::copy(dir.path().join("left.wav"), dir.path().join("right.wav"))?;
    doc.compile(&path, &mut pool)?;
    let new = pool.peak_tile(&path, 48000, &clip, 8)?;
    assert_eq!(*new, pool.peaks(&path, 48000, &clip, 8)?);
    assert!(new != old);
    Ok(())
}

#[test]
fn edits_to_a_joined_track_reach_both_sides() -> Result<()> {
    let (_dir, _, before) = linked()?;
    let mut doc = before.clone();
    doc.join_sides();
    doc.split(0, 0, 1000)?;
    doc.tracks[0].clips[1].start = 5000;
    doc.tracks[0].gain = 0.5;
    let parted = doc.part_sides(&before);
    assert_eq!(parted.tracks.len(), 3);
    assert_eq!(parted.tracks[0].gain, 0.5);
    for (now, old) in parted.tracks[1..].iter().zip(&before.tracks[1..]) {
        assert_eq!(
            (&now.name, now.origin, now.take),
            (&old.name, old.origin, old.take)
        );
        assert!(
            now.clips
                .iter()
                .all(|c| c.media == old.clips[0].media && c.right.is_none())
        );
        assert_eq!((now.clips[1].start, now.clips[1].offset), (5000, 1000));
    }
    Ok(())
}

#[test]
fn sides_that_differ_stay_apart() -> Result<()> {
    let (_dir, _, before) = linked()?;
    let changes: [fn(&mut Session); 6] = [
        |d| d.tracks[2].clips[0].offset = 1,
        |d| d.tracks[1].clips[0].fades = None,
        |d| d.tracks[2].balance = 0.5,
        |d| d.tracks[1].mute = true,
        |d| d.tracks[2].routing.output = None,
        |d| {
            d.tracks[1].clips.pop();
        },
    ];
    for change in changes {
        let mut doc = before.clone();
        change(&mut doc);
        let same = doc.clone();
        doc.join_sides();
        assert_eq!(doc, same);
    }
    // A bus with another feeder stays, and its name is taken.
    let mut doc = before.clone();
    let mut other = doc.tracks[1].clone();
    (other.name, other.take, other.origin) = ("Other".into(), None, None);
    doc.tracks.push(other);
    let shared = doc.clone();
    doc.join_sides();
    assert_eq!(doc, shared);
    // Without a bus the left side becomes the whole track.
    let mut plain = before.clone();
    plain.tracks.remove(0);
    for t in &mut plain.tracks {
        t.routing.output = None;
        t.gain = 0.4;
    }
    let mut doc = plain.clone();
    doc.join_sides();
    let track = &doc.tracks[0];
    assert_eq!((doc.tracks.len(), track.name.as_str()), (1, "Vocals"));
    assert_eq!((track.gain, track.balance), (0.4, 0.));
    assert_eq!(doc.part_sides(&plain), plain);
    // Its balance turns down the other side.
    doc.tracks[0].balance = -0.75;
    let parted = doc.part_sides(&plain);
    assert_eq!([0, 1].map(|n| parted.tracks[n].gain), [0.4, 0.1]);
    assert_eq!([0, 1].map(|n| parted.tracks[n].balance), [-1., 1.]);
    Ok(())
}
#[test]
fn joining_keeps_sends_and_identities() -> Result<()> {
    let (_dir, path, mut plain) = linked()?;
    let mut echo = plain.tracks.remove(0);
    echo.name = "Echo".into();
    for t in &mut plain.tracks {
        t.routing.output = None;
        t.routing.sends = vec![brotools_engine::Send {
            bus: "Echo".into(),
            gain: 1.,
            ..Default::default()
        }];
    }
    plain.tracks.push(echo);
    let render = |doc: &Session| -> Result<Vec<[f32; 2]>> {
        let mut out = vec![[0.; 2]; 3500];
        let mut p = doc.prepare(&path)?;
        p.play();
        out.chunks_mut(333).for_each(|b| p.render(b));
        Ok(out)
    };
    let mut doc = plain.clone();
    doc.join_sides();
    assert_eq!(doc.tracks.len(), 2);
    let (a, b) = (render(&plain)?, render(&doc)?);
    for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
        assert!((a - b).abs() < 1e-6, "{a} {b}");
    }
    // Ahead of the balance each side would reach both sides of the bus.
    let early: [fn(&mut brotools_engine::Send); 2] = [
        |s| s.pre_fader = true,
        |s| {
            s.pan = Some(brotools_engine::Pan {
                left: 0.,
                right: None,
                center: -3.,
            })
        },
    ];
    for change in early {
        let mut doc = plain.clone();
        doc.tracks[..2]
            .iter_mut()
            .for_each(|t| change(&mut t.routing.sends[0]));
        let same = doc.clone();
        doc.join_sides();
        assert_eq!(doc, same);
    }
    // Two identities for one file.
    let mut doc = plain.clone();
    doc.tracks[1].clips[0].media = doc.tracks[0].clips[0].media.clone();
    doc.tracks[0].clips[0].sha256 = None;
    doc.tracks[1].clips[0].sha256 = Some("0".repeat(64));
    let same = doc.clone();
    doc.join_sides();
    assert_eq!(doc, same);
    Ok(())
}
#[test]
fn undo_steps_are_named_and_reached_in_any_order() -> Result<()> {
    use brotools_engine::Track;
    let base = Session {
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
        version: 1,
        locations: vec![],
        minimum_frames: None,
        sample_rate: 48_000,
        tracks: vec![Track::auxiliary("Verb".into())],
    };
    let mut history = brotools_engine::History::default();
    let mut doc = base.clone();
    let mut states = vec![base];
    let edits: [fn(&mut Session); 5] = [
        |d| d.tracks[0].gain = 0.5,
        |d| d.tracks[0].mute = true,
        |d| d.tracks[0].name = "Hall".into(),
        |d| d.tracks.push(Track::auxiliary("Delay".into())),
        |d| {
            d.tracks[0].gain = 1.;
            d.tracks[1].balance = 1.;
        },
    ];
    for edit in edits {
        history.record(doc.clone());
        edit(&mut doc);
        states.push(doc.clone());
    }
    let names = |history: &brotools_engine::History, doc: &Session| {
        let steps = history.steps(doc).into_iter();
        steps.map(|s| s.name).collect::<Vec<_>>()
    };
    let wanted = [
        "Volume · Verb",
        "Mute · Verb",
        "Rename Track · Hall",
        "New Track",
        "Several Changes",
    ];
    let times: Vec<_> = history.steps(&doc).iter().map(|s| s.at).collect();
    for to in [2, 5, 0, 4, 1, 3] {
        assert!(history.go(&mut doc, to));
        assert_eq!((history.done(), &doc), (to, &states[to]));
        assert_eq!(names(&history, &doc), wanted);
        let now: Vec<_> = history.steps(&doc).iter().map(|s| s.at).collect();
        assert_eq!(now, times);
    }
    assert!(!history.go(&mut doc, 3));
    assert!(history.go(&mut doc, 99));
    assert_eq!(history.done(), 5);
    let seen = history.revision();
    history.clear();
    assert!(history.revision() != seen && names(&history, &doc).is_empty());
    Ok(())
}
#[test]
fn clearing_the_middle_of_a_clip_is_not_called_an_addition() -> Result<()> {
    let clip = |start, frames| -> Result<brotools_engine::Clip> {
        Ok(serde_json::from_value(serde_json::json!({
            "media": "a.wav", "start": start, "offset": start, "frames": frames, "gain": 1.0
        }))?)
    };
    let mut before = Session {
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
        version: 1,
        locations: vec![],
        minimum_frames: None,
        sample_rate: 48_000,
        tracks: vec![brotools_engine::Track::auxiliary("Vox".into())],
    };
    before.tracks[0].clips = vec![clip(0, 300)?];
    let named = |clips| {
        let mut history = brotools_engine::History::default();
        history.record(before.clone());
        let mut after = before.clone();
        after.tracks[0].clips = clips;
        history.steps(&after).remove(0).name
    };
    assert_eq!(
        named(vec![clip(0, 100)?, clip(200, 100)?]),
        "Clear Clips · Vox"
    );
    assert_eq!(
        named(vec![clip(0, 100)?, clip(100, 200)?]),
        "Separate Clips · Vox"
    );
    assert_eq!(
        named(vec![clip(0, 300)?, clip(300, 50)?]),
        "Add Clips · Vox"
    );
    Ok(())
}

#[test]
fn many_take_lanes_cost_no_plugins_until_one_is_chosen() -> Result<()> {
    let (_dir, path, mut doc) = fixture()?;
    doc.tracks.truncate(1);
    let dry = doc.clone();
    doc.tracks[0].inserts = vec![brotools_engine::plugins::Insert::new("space")];
    let clips = doc.tracks[0].clips.clone();
    let passes = vec![vec![(0, clips)]; 100];
    doc.add_takes(&passes)?;
    assert_eq!(doc.tracks.len(), 101);
    let lanes = doc.tracks[1..].iter().map(|t| t.take.unwrap().lane);
    assert!(lanes.eq(1..=100));
    assert!(doc.tracks.iter().all(|t| t.inserts.len() == 1));
    let player = doc.prepare(&path)?;
    let live = player.controls();
    assert!(live[0][0].is_some() && live[1].len() == 1 && live[1][0].is_none());
    // Hearing one takes a new preparation. A lane without inserts needs none.
    assert!(player.mixer().set(1, &doc.heard()?.tracks[1]));
    let mut open = doc.clone();
    open.tracks[1].mute = false;
    assert!(!player.mixer().set(1, &open.heard()?.tracks[1]));
    let mut plain = dry;
    plain.add_takes(&passes[..1])?;
    let player = plain.prepare(&path)?;
    plain.tracks[1].mute = false;
    assert!(player.mixer().set(1, &plain.tracks[1]));
    // The chosen lane sounds exactly like the main one.
    let play = |doc: &Session| -> Result<Vec<[f32; 2]>> {
        let mut out = vec![[0.; 2]; 4];
        let mut player = doc.prepare(&path)?;
        player.play();
        player.render(&mut out);
        Ok(out)
    };
    let main = play(&doc)?;
    doc.select_take(40)?;
    assert_eq!(play(&doc)?, main);
    assert!(doc.prepare(&path)?.controls()[40][0].is_some());
    Ok(())
}
#[test]
fn passes_join_their_track_in_its_folder() -> Result<()> {
    let (_dir, _, mut doc) = fixture()?;
    let folder = doc.add_folder("Folder", 0, false)?;
    doc.tracks[1].props.within = doc.tracks[folder].props.folder.map(|f| f.id);
    let old = doc.clone();
    let clips = |i: usize| (i, old.tracks[i].clips.clone());
    doc.add_takes(&vec![vec![clips(1), clips(2)]; 2])?;
    // The members of the folder, then its neighbour and the takes of that.
    let within = doc.tracks.iter().map(|t| t.props.within.is_some());
    assert!(within.eq([false, true, true, true, false, false, false]));
    let lanes = doc.tracks[1..].iter().map(|t| t.take.unwrap());
    let lanes = lanes.map(|t| (t.group, t.lane)).collect::<Vec<_>>();
    assert_eq!(lanes, [(1, 0), (1, 1), (1, 2), (2, 0), (2, 1), (2, 2)]);
    for (track, from) in doc.tracks[1..].iter().zip([1, 1, 1, 2, 2, 2]) {
        assert_eq!(track.clips.len(), old.tracks[from].clips.len());
    }
    let mut one = old;
    one.duplicate_take(1)?;
    assert!(one.tracks[2].props.within.is_some() && one.tracks[2].take.is_some());
    Ok(())
}
#[test]
fn passes_are_added_in_one_step_or_not_at_all() -> Result<()> {
    let (_dir, _, mut doc) = fixture()?;
    let before = doc.clone();
    let clips = |i: usize| (i, before.tracks[i].clips.clone());
    let passes = vec![vec![clips(0), clips(1)]; 3];
    doc.add_takes(&passes)?;
    assert_eq!(doc.tracks.len(), 8);
    let takes = doc.tracks.iter().map(|t| t.take.unwrap());
    let takes = takes.map(|t| (t.group, t.lane)).collect::<Vec<_>>();
    let wanted = [
        (1, 0),
        (2, 0),
        (1, 1),
        (2, 1),
        (1, 2),
        (2, 2),
        (1, 3),
        (2, 3),
    ];
    assert_eq!(takes, wanted);
    let mut other = before.clone();
    assert!(
        other
            .add_takes(&[passes[0].clone(), vec![(9, vec![])]])
            .is_ok()
    );
    assert_eq!(other.tracks.len(), 4);
    for (track, side) in doc.tracks.iter_mut().zip([1, 2]) {
        track.take.as_mut().unwrap().side = side;
        track.take.as_mut().unwrap().group = 1;
    }
    doc.tracks.truncate(2);
    let pair = doc.clone();
    // The second pass lacks the right side.
    assert!(doc.add_takes(&[passes[0].clone(), vec![clips(0)]]).is_err());
    assert_eq!(doc, pair);
    Ok(())
}

fn matching_channels() -> Result<()> {
    use brotools_engine::{GainPoint, Watch, WavTake, stamp};
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("Mix.brotools");
    let sound = |name: &str, rate: u32, at: u64, frames: u32, level: f32| -> Result<PathBuf> {
        let path = dir.path().join(name);
        let file = fs::File::create_new(&path)?;
        let mut writer = WavTake::new(&file, 1, rate)?;
        for _ in 0..frames {
            writer.write_sample(level)?;
        }
        writer.finalize()?;
        stamp(&file, at)?;
        Ok(path)
    };
    let tags = |path: &Path, channel: &str, take: u32| -> Result<()> {
        let xml = format!(
            "<BWFXML><TAPE>R&amp;D</TAPE><SCENE>15</SCENE><TAKE>{take}</TAKE><TRACK_LIST><TRACK><CHANNEL_INDEX>1</CHANNEL_INDEX><NAME>{channel}</NAME></TRACK></TRACK_LIST></BWFXML>"
        );
        let mut bytes = fs::read(path)?;
        bytes.extend_from_slice(b"iXML");
        bytes.extend_from_slice(&(xml.len() as u32).to_le_bytes());
        bytes.extend_from_slice(xml.as_bytes());
        if xml.len() % 2 == 1 {
            bytes.push(0);
        }
        let len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        fs::write(path, bytes)?;
        Ok(())
    };
    let guide = sound("Scène-Guide.wav", 48000, 1000, 100, 0.1)?;
    let boom = sound("Scène-Boom.wav", 48000, 990, 80, 0.2)?;
    tags(&guide, "Guide", 7)?;
    tags(&boom, "Boom", 7)?;
    sound("Room.wav", 48000, 1010, 100, 0.3)?;
    sound("Short.wav", 48000, 990, 79, 0.1)?;
    sound("Late.wav", 48000, 1021, 100, 0.1)?;
    sound("Slow.wav", 44100, 1000, 100, 0.1)?;
    let mut doc = Session::stems(&project, &[guide])?;
    doc.bind_media(&project)?;
    let clip = &mut doc.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (2500, 20, 50);
    clip.props.sync = Some(24);
    clip.props.events.insert(21);
    clip.props.user_stamp = Some(600);
    clip.props.line = vec![GainPoint {
        frame: 23,
        gain: 0.5,
        step: false,
    }]
    .into();
    let watch = Watch::default();
    let matches = clip.field_matches(&project, 48000, dir.path(), &watch)?;
    let path = dir.path().join("Pair.wav");
    let file = fs::File::create_new(&path)?;
    let mut writer = WavTake::new(&file, 2, 48000)?;
    for _ in 0..100 {
        writer.write_sample(0.25)?;
        writer.write_sample(-0.25)?;
    }
    writer.finalize()?;
    stamp(&file, 1000)?;
    drop(file);
    tags(
        &path,
        "Guide</NAME><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX></TRACK><TRACK><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX><NAME>Boom",
        7,
    )?;
    let mut stereo = doc.clone();
    for (side, sign) in [(1, -1.), (0, 1.), (1, -1.)] {
        let list = stereo.tracks[0].clips[0].field_matches(&project, 48000, dir.path(), &watch)?;
        let (i, _, _) = list
            .choices(0)
            .find(|(i, _, _)| list.side(*i) == Some(side))
            .unwrap();
        if stereo.tracks[0].clips[0].props.channel.is_none() {
            assert_eq!(
                list.filtered(0, [false, false, false, false, true, false], false)
                    .map(|r| r.0)
                    .collect::<Vec<_>>(),
                [i]
            );
        } else {
            assert_eq!(
                list.choices(0)
                    .filter(|(j, _, _)| list.side(*j).is_some())
                    .count(),
                1
            );
        }
        list.replace(&mut stereo, &project, (0, 0), i, &watch)?;
        let mut player = stereo.audition(&project, &mut brotools_engine::MediaPool::default())?;
        player.play();
        let mut frames = vec![[0.; 2]; 2550];
        player.render(&mut frames);
        assert!(frames[2520].iter().all(|v| sign * v > 0.));
    }
    assert_eq!(matches.choices(0).count(), 2);
    assert_eq!(matches.guide_tags()[1].as_deref(), Some("R&D"));
    let mut fields = [false, true, true, true, false, true];
    assert_eq!(matches.filtered(0, fields, false).count(), 1);
    fields[4] = true;
    assert_eq!(matches.filtered(0, fields, false).count(), 0);
    assert_eq!(matches.filtered(0, fields, true).count(), 1);
    assert_eq!(
        matches
            .filtered(0, [true, false, false, false, false, false], false)
            .count(),
        0
    );
    assert_eq!(matches.choices(7).count(), 0);
    let choices = matches.choices(6).collect::<Vec<_>>();
    assert_eq!(choices.len(), 1);
    let (choice, file, offset) = choices[0];
    assert_eq!((file, offset), (boom.canonicalize()?.as_path(), 30));
    let before = doc.clone();
    let slice = sound("Slice.wav", 48000, 1030, 20, 0.4)?.canonicalize()?;
    let mut cut = doc.clone();
    let guide = &mut cut.tracks[0].clips[0];
    guide.props.recorded_on = Some([2, 4, 6, 8]);
    guide.props.line = vec![
        GainPoint {
            frame: 20,
            gain: 0.25,
            step: false,
        },
        GainPoint {
            frame: 60,
            gain: 0.75,
            step: false,
        },
    ]
    .into();
    let find = |doc: &Session| {
        doc.tracks[0].clips[0].field_matches_in(2510..2530, &project, 48000, dir.path(), &watch)
    };
    let list = find(&cut)?;
    let (index, _, off) = list.choices(0).find(|(_, p, _)| *p == slice).unwrap();
    assert_eq!(off, 0);
    assert!(
        list.replacement(&doc, &project, (0, 0), index, &watch)
            .is_err()
    );
    let render = |doc: &Session| -> Result<Vec<[f32; 2]>> {
        let mut player = doc.audition(&project, &mut brotools_engine::MediaPool::default())?;
        player.play();
        let mut audio = vec![[0.; 2]; 2600];
        player.render(&mut audio);
        Ok(audio)
    };
    let mut faded = cut.clone();
    let reference = render(&cut)?;
    list.replace(&mut cut, &project, (0, 0), index, &watch)?;
    let pieces = &cut.tracks[0].clips;
    assert_eq!(
        pieces
            .iter()
            .map(|c| (c.start, c.offset, c.frames))
            .collect::<Vec<_>>(),
        [(2500, 20, 10), (2510, 0, 20), (2530, 50, 20)]
    );
    assert_eq!(pieces[1].props.sync, None);
    assert_eq!(
        pieces
            .iter()
            .map(|c| c.props.recorded_on)
            .collect::<Vec<_>>(),
        [Some([2, 4, 6, 8]), None, Some([2, 4, 6, 8])]
    );
    assert!(pieces[1].props.events.is_empty());
    let output = render(&cut)?;
    for i in 2500..2550 {
        let gain = if (2510..2530).contains(&i) { 4. } else { 1. };
        assert!((output[i][0] - gain * reference[i][0]).abs() < 1e-6);
    }
    let save = dir.path().join("Cut.brotools");
    cut.save_new(&save)?;
    assert_eq!(Session::load(&save)?, cut);
    faded.tracks[0].clips[0].fades = Some(brotools_engine::Fades {
        first: 20,
        end: 70,
        fade_in: 25,
        fade_out: 5,
        in_shape: Default::default(),
        out_shape: Default::default(),
    });
    // A wider recording must never overwrite either tail or its neighbors.
    let mut neighbor = doc.tracks[0].clips[0].clone();
    for start in [2450, 2550] {
        neighbor.start = start;
        faded.tracks[0].clips.push(neighbor.clone());
    }
    let list = find(&faded)?;
    let slot = |p: &Path| list.choices(0).find(|(_, path, _)| *path == p).unwrap().0;
    let original = faded.clone();
    assert!(
        list.replace(&mut faded, &project, (0, 0), slot(&slice), &watch)
            .is_err()
    );
    assert_eq!(faded, original);
    list.replace(
        &mut faded,
        &project,
        (0, 0),
        slot(&boom.canonicalize()?),
        &watch,
    )?;
    let reference = render(&original)?;
    let output = render(&faded)?;
    let parts = &faded.tracks[0].clips;
    assert_eq!(&parts[3..], &original.tracks[0].clips[1..]);
    assert_eq!(
        (parts[1].start, parts[1].offset, parts[1].frames),
        (2510, 40, 20)
    );
    for i in 2450..2600 {
        if (2510..2530).contains(&i) {
            assert!((output[i][0] - 2. * reference[i][0]).abs() < 1e-6);
        } else {
            assert_eq!(output[i], reference[i]);
        }
    }
    // Channel four is listed first in iXML and is the only match by name.
    let poly = dir.path().join("Poly.wav");
    let file = fs::File::create_new(&poly)?;
    let mut writer = WavTake::new(&file, 4, 48000)?;
    for _ in 0..100 {
        for sample in [0.1, 0.2, 0.3, -0.4] {
            writer.write_sample(sample)?;
        }
    }
    writer.finalize()?;
    stamp(&file, 990)?;
    drop(file);
    tags(
        &poly,
        "Guide</NAME><INTERLEAVE_INDEX>4</INTERLEAVE_INDEX></TRACK><TRACK><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX></TRACK><TRACK><INTERLEAVE_INDEX>3</INTERLEAVE_INDEX></TRACK><TRACK><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>Room",
        7,
    )?;
    let bytes = fs::read(&poly)?;
    let list = find(&original)?;
    let filtered = list
        .filtered(0, [false, false, false, false, true, false], false)
        .filter(|(i, _, _)| list.needs_extraction(*i))
        .collect::<Vec<_>>();
    assert_eq!(filtered.len(), 1);
    let (index, _, offset) = filtered[0];
    assert_eq!((list.side(index), offset), (Some(3), 40));
    let mut changed = original.clone();
    assert!(
        list.replace(&mut changed, &project, (0, 0), index, &watch)
            .is_err()
    );
    assert_eq!(changed, original);
    let folder = dir.path().join("Audio Files");
    fs::create_dir_all(&folder)?;
    let occupied = folder.join("Poly Ch 4-01.wav");
    fs::write(&occupied, b"earlier")?;
    let extract = |stop: &Watch| {
        list.extract(
            &original,
            &project,
            (0, 0),
            index,
            &Default::default(),
            stop,
        )
    };
    let stop = Watch::default();
    stop.cancel();
    assert!(extract(&stop).is_err());
    let (parts, made) = extract(&watch)?;
    assert_eq!(fs::read(&occupied)?, b"earlier");
    assert_eq!(fs::read(&poly)?, bytes);
    assert_eq!(brotools_engine::time_reference(&made)?, Some(990));
    assert_eq!(brotools_engine::inspect_wav(&made)?.1, 100);
    assert_eq!(parts[1].props.channel, None);
    assert_eq!((parts[1].offset, parts[1].frames), (40, 20));
    changed.tracks[0].clips.splice(0..1, parts);
    let poly_save = dir.path().join("Extracted.brotools");
    changed.save_new(&poly_save)?;
    assert_eq!(Session::load(&poly_save)?, changed);
    let played = render(&changed)?;
    for i in 2450..2600 {
        if (2510..2530).contains(&i) {
            assert!((played[i][0] + 4. * reference[i][0]).abs() < 1e-6);
        } else {
            assert_eq!(played[i], reference[i]);
        }
    }
    let mut different = bytes;
    *different.last_mut().unwrap() ^= 1;
    fs::write(&poly, different)?;
    assert!(extract(&watch).is_err());
    assert_eq!(fs::read_dir(&folder)?.count(), 2);
    use brotools_engine::Depth;
    for (width, depth) in [(3, Depth::Int16), (32, Depth::Int24), (33, Depth::Float)] {
        let path = dir.path().join(format!("Width{width}.wav"));
        let file = fs::File::create_new(&path)?;
        let mut writer = WavTake::with_depth(&file, width, 48000, depth)?;
        for _ in 0..100 {
            for i in 0..width {
                writer.write_sample(if i + 1 == width { -0.75 } else { 0.25 })?;
            }
        }
        writer.finalize()?;
        stamp(&file, 990)?;
        drop(file);
        let path = path.canonicalize()?;
        let list = find(&original)?;
        let rows = list
            .choices(0)
            .filter(|(_, p, _)| *p == path)
            .collect::<Vec<_>>();
        if width > 32 {
            assert!(rows.is_empty());
            continue;
        }
        assert_eq!(rows.len(), usize::from(width));
        let i = rows.last().unwrap().0;
        assert_eq!(list.side(i), Some(width as u8 - 1));
        let (_, made) =
            list.extract(&original, &project, (0, 0), i, &Default::default(), &watch)?;
        let mono = brotools_engine::open_audio(&made)?;
        assert_eq!(mono.spec().channels, 1);
        assert_eq!(
            mono.into_samples::<f32>()
                .collect::<hound::Result<Vec<_>>>()?,
            [-0.75; 100]
        );
    }
    matches.replace(&mut doc, &project, (0, 0), choice, &watch)?;
    let clip = &doc.tracks[0].clips[0];
    assert_eq!((clip.start, clip.offset, clip.frames), (2500, 30, 50));
    assert_eq!(clip.props.sync, Some(34));
    assert!(clip.props.events.contains(&31));
    assert_eq!(clip.props.line[0].frame, 33);
    assert_eq!(clip.user_stamp(48000), Some(620));
    doc.save_new(&project)?;
    assert_eq!(Session::load(&project)?, doc);
    assert!(
        matches
            .replace(&mut doc, &project, (0, 0), choice, &watch)
            .is_err()
    );
    let mut bytes = fs::read(&boom)?;
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&boom, bytes)?;
    let mut copy = before.clone();
    assert!(
        matches
            .replace(&mut copy, &project, (0, 0), choice, &watch)
            .is_err()
    );
    assert_eq!(copy, before);
    Ok(())
}

#[test]
fn a_stamped_recording_keeps_its_audio_and_tells_its_time() -> Result<()> {
    matching_channels()?;
    use brotools_engine::{HEAD, WavBatch, WavTake, stamp};
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("take.wav");
    let paths = std::slice::from_ref(&wav);
    let audio = (0..100).map(|n| n as f32 / 100.).collect::<Vec<_>>();
    let holds = |frames: usize| {
        let stems = Session::stems(&dir.path().join("mix.json"), paths).unwrap();
        assert_eq!(stems.tracks[0].clips[0].frames, frames as u64);
        let read = hound::WavReader::open(&wav).unwrap();
        assert_eq!((read.spec().channels, read.spec().sample_rate), (1, 48000));
        let read = read.into_samples::<f32>().map(|x| x.unwrap());
        assert!(read.eq(audio[..frames].iter().copied()));
    };
    let open = || fs::File::options().read(true).write(true).open(&wav);
    let time = || WavBatch::inspect(paths).files[0].spot_frame;
    let mut writer = WavTake::new(fs::File::create(&wav)?, 1, 48000)?;
    for x in &audio[..60] {
        writer.write_sample(*x)?;
    }
    writer.flush()?;
    holds(60);
    for x in &audio[60..] {
        writer.write_sample(*x)?;
    }
    writer.finalize()?;
    holds(100);
    let plain = fs::read(&wav)?;
    assert_eq!((plain.len(), time()), (HEAD as usize + 400, None));
    stamp(&open()?, 4_147_199_999)?;
    let bytes = fs::read(&wav)?;
    assert_eq!(time(), Some(4_147_199_999));
    holds(100);
    // Not one size changed.
    assert_eq!(bytes.len(), plain.len());
    assert!(bytes[..12] == plain[..12] && bytes[16..20] == plain[16..20]);
    assert_eq!(bytes[622..], plain[622..]);
    // It is written once.
    assert!(stamp(&open()?, 5).is_err());
    assert_eq!(fs::read(&wav)?, bytes);
    // Wherever writing stops, body first and then its name, the audio is safe
    // and no wrong time shows.
    for end in (20..=622).chain(13..16) {
        let mut torn = plain.clone();
        if end < 20 {
            torn[20..622].copy_from_slice(&bytes[20..622]);
            torn[12..end].copy_from_slice(&bytes[12..end]);
        } else {
            torn[20..end].copy_from_slice(&bytes[20..end]);
        }
        fs::write(&wav, &torn)?;
        assert_eq!(time(), None);
        holds(100);
    }
    Ok(())
}

/// A disk on which one access fails, or that and all later ones.
struct Faulty {
    disk: std::rc::Rc<std::cell::RefCell<std::io::Cursor<Vec<u8>>>>,
    left: usize,
    lasting: bool,
}
impl Faulty {
    fn fails(&mut self) -> bool {
        let now = self.left == 0;
        self.left = match self.left {
            0 if self.lasting => 0,
            n => n.wrapping_sub(1),
        };
        now
    }
}
impl std::io::Write for Faulty {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.fails() {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        // Audio goes in uneven parts.
        let part = if data.len() > 1000 {
            data.len().min(30_001)
        } else {
            data.len()
        };
        self.disk.borrow_mut().write(&data[..part])
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl std::io::Seek for Faulty {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        if self.fails() {
            return Err(std::io::ErrorKind::Other.into());
        }
        self.disk.borrow_mut().seek(to)
    }
}
#[test]
fn a_failed_writer_leaves_every_frame_it_wrote() -> Result<()> {
    use brotools_engine::{HEAD, WavTake};
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("take.wav");
    let audio = (0..60_000).map(|n| n as f32).collect::<Vec<_>>();
    let mut failures = 0;
    for (lasting, fail) in [false, true]
        .into_iter()
        .flat_map(|l| (1..60).map(move |n| (l, n)))
    {
        let disk = std::rc::Rc::<std::cell::RefCell<std::io::Cursor<Vec<u8>>>>::default();
        let out = Faulty {
            disk: disk.clone(),
            left: fail,
            lasting,
        };
        let mut take = WavTake::new(out, 2, 48000)?;
        let mut safe = 0;
        let mut run = || -> Result<()> {
            for (n, x) in audio.iter().enumerate() {
                take.write_sample(*x)?;
                if (n + 1) % 14_000 == 0 {
                    take.flush()?;
                    safe = n + 1;
                }
            }
            take.finalize()?;
            safe = audio.len();
            Ok(())
        };
        let failed = run().is_err();
        failures += usize::from(failed);
        let mended = failed && take.mend().is_ok();
        assert_eq!(mended, failed && !lasting, "access {fail}");
        let bytes = disk.borrow().get_ref().clone();
        let whole = (bytes.len() - HEAD as usize) / 8 * 2;
        fs::write(&wav, &bytes)?;
        let read = hound::WavReader::open(&wav)?.into_samples::<f32>();
        let read = read.map(|x| x.unwrap()).take(whole).collect::<Vec<_>>();
        assert!(
            read.len() >= safe && read == audio[..read.len()],
            "access {fail}"
        );
        if mended {
            assert_eq!(read.len(), whole);
        }
        assert!(Session::stems(&dir.path().join("mix.json"), std::slice::from_ref(&wav)).is_ok());
    }
    assert!(failures > 40);
    Ok(())
}
#[test]
fn a_header_counts_whole_frames_only() -> Result<()> {
    let mut disk = std::io::Cursor::new(vec![]);
    let mut take = brotools_engine::WavTake::new(&mut disk, 2, 48000)?;
    take.write_sample(0.5)?;
    assert!(take.flush().is_err());
    take.write_sample(0.25)?;
    take.finalize()?;
    drop(take);
    let bytes = disk.into_inner();
    let head = brotools_engine::HEAD as usize;
    assert_eq!((bytes.len(), bytes[head - 4]), (head + 8, 8));
    Ok(())
}

#[test]
fn a_size_cut_off_at_any_byte_leaves_a_file_that_opens() -> Result<()> {
    use brotools_engine::{Depth, HEAD, WavBatch, WavTake};
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("take.wav");
    let paths = std::slice::from_ref(&wav);
    let head = HEAD as usize;
    // Sizes that differ in one byte, in several, and with a carry.
    let sizes = [
        (10, 20),
        (61, 71),
        (8000, 8301),
        (48_000, 96_000),
        (16_300, 16_500),
    ];
    let forms = Depth::ALL.into_iter().flat_map(|d| [(d, 1), (d, 2)]);
    for ((depth, sides), (old, new)) in forms.flat_map(|f| sizes.map(|s| (f, s))) {
        let take = |frames: u32| -> Result<Vec<u8>> {
            let mut disk = std::io::Cursor::new(vec![]);
            let mut take = WavTake::with_depth(&mut disk, sides, 48000, depth)?;
            for n in 0..frames * u32::from(sides) {
                take.write_sample(n as f32 / 262_144.)?;
            }
            take.finalize()?;
            drop(take);
            Ok(disk.into_inner())
        };
        let (before, after) = (take(old)?, take(new)?);
        for cut in 0..=8 {
            let mut torn = after.clone();
            let (file, audio) = (cut.min(4), cut.max(4) - 4);
            torn[4 + file..8].copy_from_slice(&before[4 + file..8]);
            torn[head - 4 + audio..head].copy_from_slice(&before[head - 4 + audio..head]);
            fs::write(&wav, &torn)?;
            let doc = Session::stems(&dir.path().join("mix.json"), paths)?;
            let frames = doc.tracks[0].clips[0].frames;
            // Failing amid the size of the audio, it may show less of it.
            match cut {
                0..=4 => assert_eq!(frames, u64::from(old), "{new} {cut}"),
                8 => assert_eq!(frames, u64::from(new), "{old}"),
                _ => assert!(frames <= u64::from(new), "{old} {new} {cut}"),
            }
            let seen = &WavBatch::inspect(paths).files[0];
            assert!(seen.audio_error.is_none() && seen.frames == Some(frames));
            // What is shown is the audio itself.
            let mut player = doc.prepare(&dir.path().join("mix.json"))?;
            player.play();
            let mut heard = vec![[0.; 2]; frames.min(64) as usize];
            player.render(&mut heard);
            for (n, frame) in heard.iter().enumerate() {
                let sent = (n * usize::from(sides)) as f32 / 262_144.;
                assert!((frame[0] - sent).abs() <= 2f32.powi(-16));
            }
        }
        // Audio that is not there is still refused.
        fs::write(&wav, &after[..after.len() - 8])?;
        assert!(Session::stems(&dir.path().join("mix.json"), paths).is_err());
        let mut short = before.clone();
        short[head - 4..head].copy_from_slice(&after[head - 4..head]);
        fs::write(&wav, &short)?;
        assert!(Session::stems(&dir.path().join("mix.json"), paths).is_err());
    }
    Ok(())
}

#[test]
fn imported_audio_never_reaches_past_the_file_size() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("import.wav");
    let opens = || Session::stems(&dir.path().join("mix.json"), std::slice::from_ref(&wav)).is_ok();
    let format = |bits: u16, tag: u16| hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: bits,
        sample_format: if tag == 3 {
            hound::SampleFormat::Float
        } else {
            hound::SampleFormat::Int
        },
    };
    for (bits, tag) in [(16, 1), (32, 3)] {
        let mut writer = hound::WavWriter::create(&wav, format(bits, tag))?;
        if tag == 3 {
            writer.write_sample(0.5f32)?;
        } else {
            writer.write_sample(5i16)?;
        }
        writer.finalize()?;
        assert!(opens());
        // Metadata after the end of the file, and an audio size that takes it in.
        let mut bytes = fs::read(&wav)?;
        let size = bytes.windows(4).position(|w| w == b"data").unwrap() + 4;
        bytes[size] += 12;
        bytes.extend(b"JUNK\x04\0\0\0abcd");
        fs::write(&wav, &bytes)?;
        assert!(!opens(), "{bits} bits");
    }
    // One of ours opens without the half of a frame that its size may count.
    let mut take = brotools_engine::WavTake::new(fs::File::create(&wav)?, 2, 48000)?;
    for _ in 0..8 {
        take.write_sample(0.5)?;
    }
    take.finalize()?;
    let whole = fs::read(&wav)?;
    for (audio, frames) in [(32, 4), (28, 3)] {
        let mut bytes = whole.clone();
        let head = brotools_engine::HEAD as usize;
        bytes[head - 4] = audio;
        // The size of the file ends ahead of the audio.
        bytes[4..8].copy_from_slice(&(head as u32 - 8).to_le_bytes());
        fs::write(&wav, &bytes)?;
        assert!(opens());
        assert_eq!(brotools_engine::inspect_wav(&wav)?.1, frames);
        // Another program may write a header just like it. Anything in the
        // room tells that this is no recording cut off.
        for (tag, at) in [(b"bext", 20), (b"bext", 621), (b"JUNK", 20), (b"JUNK", 358)] {
            let mut other = bytes.clone();
            other[12..16].copy_from_slice(tag);
            other[at] = b'x';
            fs::write(&wav, &other)?;
            assert!(!opens(), "{at}");
        }
    }
    Ok(())
}

#[test]
fn takes_keep_every_sample_at_each_bit_depth() -> Result<()> {
    use brotools_engine::{Depth, HEAD, WavTake};
    use std::io::{Seek, Write};
    let dir = tempfile::tempdir()?;
    // The last one is beyond full scale, which only float can hold.
    let sent = [0., 0.5, -1., 0.25, -0.125, 1.5, 0.75];
    for depth in Depth::ALL {
        let path = dir.path().join(format!("{depth:?}.wav"));
        let mut take = WavTake::with_depth(fs::File::create(&path)?, 1, 48000, depth)?;
        // The checkpoint after an odd number of bytes must leave no trace.
        for (i, x) in sent.into_iter().enumerate() {
            take.write_sample(x)?;
            if i < 4 {
                take.flush()?;
            }
        }
        take.finalize()?;
        drop(take);
        let bytes = fs::read(&path)?;
        let audio = 7 * depth.bytes();
        assert_eq!(bytes.len() as u32, HEAD + audio + audio % 2, "{depth:?}");
        let size = u32::from_le_bytes(bytes[4..8].try_into()?);
        assert_eq!(size as usize + 8, bytes.len());
        // An independent reader sees the same.
        let mut wav = hound::WavReader::open(&path)?;
        let bits = wav.spec().bits_per_sample;
        assert_eq!(u32::from(bits), 8 * depth.bytes());
        let heard: Vec<f32> = match depth {
            Depth::Float => wav.samples::<f32>().collect::<hound::Result<_>>()?,
            _ => {
                let full = (1u32 << (bits - 1)) as f32;
                let read = wav.samples::<i32>().map(|x| Ok(x? as f32 / full));
                read.collect::<hound::Result<_>>()?
            }
        };
        for (x, y) in sent.into_iter().zip(&heard) {
            let x = if depth == Depth::Float { x } else { x.min(1.) };
            assert!((x - y).abs() < 1e-4, "{depth:?}: {x} {y}");
        }
        assert_eq!(heard.len(), 7);
        // A recorder that failed between both sizes: the audio is all there,
        // but the size of the file is still that of an empty take.
        let mut file = fs::OpenOptions::new().write(true).open(&path)?;
        file.seek(std::io::SeekFrom::Start(4))?;
        file.write_all(&(HEAD - 8).to_le_bytes())?;
        drop(file);
        let seen = brotools_engine::inspect_wav(&path)?.1;
        assert_eq!(seen, 7, "{depth:?}");
    }
    Ok(())
}

#[test]
fn a_take_without_its_padding_is_a_failure_that_can_be_mended() -> Result<()> {
    use brotools_engine::{Depth, HEAD, WavTake};
    use std::io::{Error, SeekFrom, Write};
    /// A disk that is full right after the audio.
    struct Full(
        std::rc::Rc<std::cell::RefCell<std::io::Cursor<Vec<u8>>>>,
        u64,
    );
    impl Write for Full {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let mut disk = self.0.borrow_mut();
            if disk.position() + bytes.len() as u64 > self.1 {
                return Err(Error::other("full"));
            }
            disk.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl std::io::Seek for Full {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.borrow_mut().seek(to)
        }
    }
    let disk = std::rc::Rc::<std::cell::RefCell<std::io::Cursor<Vec<u8>>>>::default();
    let out = Full(disk.clone(), u64::from(HEAD) + 15);
    let mut take = WavTake::with_depth(out, 1, 48000, Depth::Int24)?;
    for _ in 0..5 {
        take.write_sample(0.5)?;
    }
    assert!(take.finalize().is_err());
    take.mend()?;
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("take.wav");
    fs::write(&wav, disk.borrow().get_ref())?;
    assert_eq!(brotools_engine::inspect_wav(&wav)?.1, 5);
    Ok(())
}

#[test]
fn sends_move_while_the_session_plays() -> Result<()> {
    use brotools_engine::{Pan, Send, Track};
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = steady(dir.path())?;
    let place = |left| {
        Some(Pan {
            left,
            right: None,
            center: -3.,
        })
    };
    for pre_fader in [false, true] {
        for pan in [None, place(-1.)] {
            for (blocks, looped) in [
                (64, None),
                (600, None),
                (600, Some(0..7)),
                (64, Some(3..90)),
            ] {
                doc.tracks.truncate(1);
                doc.tracks.push(Track::auxiliary("Bus".into()));
                doc.tracks.push(Track::auxiliary("None".into()));
                doc.tracks[2].mute = true;
                let own = &mut doc.tracks[0];
                own.gain = 0.9;
                own.routing.output = Some("None".into());
                own.routing.sends = vec![Send {
                    bus: "Bus".into(),
                    gain: 0.2,
                    pre_fader,
                    pan,
                    ..Default::default()
                }];
                let mut player = doc.prepare(&path)?;
                player.enable_monitoring();
                player.set_loop(looped.clone())?;
                let mixer = player.mixer();
                player.play();
                let mut out = vec![[0.; 2]; 1_800];
                let (before, after) = out.split_at_mut(600);
                before.chunks_mut(blocks).for_each(|b| {
                    player.render(b);
                });
                let mut moved = doc.tracks[0].clone();
                moved.routing.sends[0].gain = 0.8;
                moved.routing.sends[0].pan = pan.and(place(1.));
                assert!(mixer.set(0, &moved));
                after.chunks_mut(blocks).for_each(|b| {
                    player.render(b);
                });
                // It ends where a session made that way begins.
                doc.tracks[0] = moved;
                let mut fresh = doc.prepare(&path)?;
                fresh.enable_monitoring();
                fresh.play();
                let mut want = [[0.; 2]; 8];
                fresh.render(&mut want);
                let what = format!("{pre_fader} {pan:?} {blocks} {looped:?}");
                assert!((out[1_799][0] - want[7][0]).abs() < 1e-5, "{what}");
                assert!((out[1_799][1] - want[7][1]).abs() < 1e-5, "{what}");
                assert!(want[7][1] > 0.1);
                // On its way there it takes no jump.
                let jumps = out.windows(2).skip(20).map(|w| (w[1][1] - w[0][1]).abs());
                let most = jumps.fold(0., f32::max);
                assert!(most < 0.02, "{what} {most}");
                let half = out[600 + 120][1];
                assert!(
                    half > out[500][1] + 0.05 && half < want[7][1] - 0.05,
                    "{what}"
                );
            }
        }
    }
    Ok(())
}
