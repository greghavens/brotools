use super::*;
use brotools_engine::{Resampler, frames_at};
use std::f64::consts::TAU;
use tools::tests::Window;

#[test]
fn six_flac_channels_are_imported_together() -> Result<()> {
    for rate in [48000, 44100] {
        let mut w = Window::new()?;
        let home = w.studio.path.parent().unwrap().to_owned();
        let path = home.join("Room.flac");
        let mut output = brotools_engine::FlacTake::new(
            std::fs::File::create(&path)?,
            6,
            rate,
            brotools_engine::Depth::Int16,
            "Room",
        )?;
        for n in 0..6000 {
            output.write_sample((n % 6) as f32 / 8.)?;
        }
        output.finalize()?;
        drop(output);
        let original = std::fs::read(&path)?;
        let before = w.studio.doc.clone().unwrap();
        w.studio.run(Action::Import(vec![path.clone()], false))?;
        let end = Instant::now() + Duration::from_secs(20);
        while w.studio.rates.works() && Instant::now() < end {
            w.studio.follow_rates();
            thread::sleep(Duration::from_millis(5));
        }
        let after = &w.studio.doc.as_ref().unwrap().tracks[before.tracks.len()..];
        assert_eq!(after.len(), 6, "{}", w.studio.status);
        for (n, track) in after.iter().enumerate() {
            assert_eq!(track.name, format!("Room-ch{:02}", n + 1));
            assert_eq!(track.props.comments, "Title · Room");
            let (spec, frames) = brotools_engine::inspect_wav(&home.join(&track.clips[0].media))?;
            assert_eq!(
                (spec.channels, u64::from(frames)),
                (1, frames_at(1000, rate, 48000))
            );
        }
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.doc.as_ref(), Some(&before));
        assert_eq!(std::fs::read(&path)?, original);
        let folder = home.join("Audio Files");
        let entries = || -> Result<_> {
            Ok(std::fs::read_dir(&folder)?
                .map(|item| item.map(|e| e.path()))
                .collect::<std::io::Result<std::collections::BTreeSet<_>>>()?)
        };
        let saved = entries()?;
        let damaged = home.join("Damaged.flac");
        std::fs::write(&damaged, &original[..original.len() - 3])?;
        w.studio.run(Action::Import(vec![path, damaged], false))?;
        let end = Instant::now() + Duration::from_secs(20);
        while w.studio.rates.works() && Instant::now() < end {
            w.studio.follow_rates();
            thread::sleep(Duration::from_millis(5));
        }
        assert!(w.studio.status.contains("Error"), "{}", w.studio.status);
        assert_eq!(entries()?, saved);
        assert_eq!(w.studio.doc.as_ref(), Some(&before));
    }
    Ok(())
}
fn tone(hz: f64, rate: u32, n: u64) -> Vec<f32> {
    let at = |i| (TAU * hz * i as f64 / f64::from(rate)).sin() as f32 / 2.;
    (0..n).map(at).collect()
}
/// What is left of `all` in the middle without this tone, in dB below full scale.
fn apart(all: &[f32], hz: f64, rate: u32) -> f64 {
    let own = tone(hz, rate, all.len() as u64);
    let middle = all.len() / 4..all.len() * 3 / 4;
    let most = middle.map(|i| (all[i] - own[i]).abs()).fold(0., f32::max);
    20. * f64::from(most).max(1e-9).log10()
}

/// The converter changes nothing up to 20 kHz and lets nothing through that does not belong
/// there, and files at another rate come into the session as copies that are as long.
#[test]
fn audio_at_another_rate_is_converted() -> Result<()> {
    let pairs = [
        (44_100, 48_000),
        (48_000, 44_100),
        (96_000, 48_000),
        (192_000, 44_100),
    ];
    for (from, to) in pairs {
        let convert = |hz: f64| -> Result<Vec<f32>> {
            let (mut turn, mut out) = (
                Resampler::new(from, to, 1, Quality::Better, &Watch::default())?,
                vec![],
            );
            let all = tone(hz, from, u64::from(from) / 4 + 1);
            all.chunks(777).for_each(|part| turn.push(part, &mut out));
            turn.finish(&mut out);
            assert_eq!(out.len() as u64, frames_at(all.len() as u64, from, to));
            Ok(out)
        };
        for hz in [20., 997., 15_000., 20_000.] {
            let off = apart(&convert(hz)?, hz, to);
            assert!(off < -110., "{from} to {to}, {hz} Hz: {off}");
        }
        for hz in [24_100., 30_000., 47_000.] {
            if hz < f64::from(from) / 2. {
                let left = apart(&convert(hz)?, 0., to);
                assert!(left < -120., "{from} to {to}, {hz} Hz: {left}");
            }
        }
    }

    let mut w = Window::new()?;
    let home = w.studio.path.parent().ok_or("no folder")?.to_owned();
    let file = home.join("Fiddle.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&file, spec)?;
    for x in tone(997., 44_100, 44_100) {
        wav.write_sample((x * 32_767.).round() as i16)?;
    }
    wav.finalize()?;
    // A marker after half a second, behind the audio.
    let mut bytes = std::fs::read(&file)?;
    bytes.extend(b"cue \x1c\0\0\0\x01\0\0\0\x01\0\0\0");
    bytes.extend(22_050u32.to_le_bytes());
    bytes.extend(b"data\0\0\0\0\0\0\0\0");
    bytes.extend(22_050u32.to_le_bytes());
    let size = (bytes.len() as u32 - 8).to_le_bytes();
    bytes[4..8].copy_from_slice(&size);
    std::fs::write(&file, &bytes)?;

    let wait = |w: &mut Window| {
        let end = Instant::now() + Duration::from_secs(20);
        while w.studio.rates.works() && Instant::now() < end {
            w.studio.follow_rates();
            thread::sleep(Duration::from_millis(5));
        }
    };
    w.studio.run(Action::Import(vec![file.clone()], false))?;
    assert!(w.studio.rates.works());
    wait(&mut w);
    let doc = w.studio.doc.as_ref().ok_or("no session")?;
    let track = doc.tracks.last().ok_or("no track")?;
    assert_eq!((&*track.name, track.clips[0].frames), ("Fiddle", 48_000));
    let copy = home.join(&track.clips[0].media);
    assert_eq!(copy, home.join("Audio Files").join("Fiddle.wav"));
    let (spec, frames) = brotools_engine::inspect_wav(&copy)?;
    assert_eq!(
        (spec.sample_rate, spec.bits_per_sample, frames),
        (48_000, 24, 48_000)
    );
    let mut made = brotools_engine::open_audio(&copy)?;
    let made = made.samples::<i32>().map(|x| Ok(x? as f32 / 8_388_608.));
    let off = apart(&made.collect::<Result<Vec<_>>>()?, 997., 48_000);
    assert!(off < -85., "{off}");
    assert_eq!(std::fs::read(&file)?, bytes);
    let made = std::fs::read(&copy)?;
    let marker = made
        .windows(4)
        .position(|b| b == b"cue ")
        .ok_or("no marker")?;
    assert_eq!(made[marker + 16..marker + 20], 24_000u32.to_le_bytes());

    // Clips that touch still do, and each of them fits into its recording, which may be no
    // longer than the clip.
    let mut source = w.studio.doc.clone().ok_or("no session")?;
    source.tracks.truncate(1);
    source.sample_rate = 44_100;
    let clip = source.tracks[0].clips.remove(0);
    for (start, offset, frames) in [(5, 0, 446), (451, 0, 447), (898, 1, 1), (899, 7, 300)] {
        let mut clip = clip.clone();
        (clip.start, clip.offset, clip.frames) = (start, offset, frames);
        clip.props.sync = Some(offset);
        clip.props.name = Some((offset + frames).to_string());
        source.tracks[0].clips.push(clip);
    }
    let what = brotools_engine::SessionData {
        to: vec![brotools_engine::Destination::New],
        ..Default::default()
    };
    for rate in [48_000, 96_000, 32_000, 11_025] {
        let (to, gone) = source.at_rate(rate, &what)?;
        let clips = &to.tracks[0].clips;
        assert!(
            clips
                .windows(2)
                .all(|c| c[0].start + c[0].frames == c[1].start)
        );
        assert_eq!(clips.len() + gone.len(), 4, "{rate}: {gone:?}");
        for clip in clips {
            // The name is where it ends in the recording of the source.
            let ends = clip.props.name.as_deref().unwrap_or_default().parse()?;
            let long = frames_at(ends, 44_100, rate);
            assert!(clip.offset + clip.frames <= long, "{rate}: {clip:?}");
            assert_eq!(clip.sync_point(), Some(clip.start));
        }
    }
    Ok(())
}
