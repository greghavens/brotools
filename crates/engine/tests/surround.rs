//! Outputs wider than stereo, through the public session API.
use brotools_engine::*;
use std::path::Path;

fn tone(path: &Path, hz: f32) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(path, spec)?;
    for n in 0..48_000 {
        wav.write_sample((n as f32 * hz / 48_000. * std::f32::consts::TAU).sin() * 0.5)?;
    }
    Ok(wav.finalize()?)
}
/// How loud a channel is within these frames, 1 being the tone itself.
fn loud(all: &[Vec<f32>], channel: usize, range: std::ops::Range<usize>) -> f32 {
    let own = &all[channel][range];
    let power = own.iter().map(|x| x * x).sum::<f32>() / own.len() as f32;
    (power * 8.).sqrt()
}
fn chunk<'a>(bytes: &'a [u8], name: &[u8; 4]) -> &'a [u8] {
    let mut at = 12;
    loop {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        if bytes[at..at + 4] == *name {
            return &bytes[at + 8..at + 8 + size];
        }
        at += 8 + size.next_multiple_of(2);
    }
}
#[test]
fn composite_positions_follow_playback_without_moving_offsets() {
    let mut pan = Surround::default();
    pan.keep(Axis::Front, 0, 0.8);
    pan.keep(Axis::Front, 99, 0.3);
    pan.keep(Axis::Yaw, 0, 0.5);
    pan.keep(Axis::Yaw, 99, 0.95);
    pan.keep(Axis::Roll, 0, 0.625);
    pan.keep(Axis::Width, 15, 0.25);
    pan.keep(Axis::LeftY, 12, 0.9);
    pan.keep(Axis::LeftY, 39, 0.5);
    pan.suspended.insert(Axis::Width);
    let original = pan.clone();
    assert!(pan.composite(Axis::Yaw).is_none());
    for (side, axes) in [
        (-1., [Axis::LeftX, Axis::LeftY, Axis::LeftZ]),
        (1., [Axis::RightX, Axis::RightY, Axis::RightZ]),
    ] {
        let mut paths = axes.map(|axis| pan.composite(axis).unwrap());
        for frame in [0, 20, 39, 77, 101, 5] {
            let now = pan.now(frame);
            let point = now.side(now.at, side);
            assert_eq!(
                paths.each_mut().map(|path| path(frame)),
                [(point.x + 1.) / 2., (point.y + 1.) / 2., point.z]
            );
        }
    }
    assert_eq!(original, pan);
}
#[test]
fn directional_speakers_snap_and_width_leaves_legacy_positions_alone() -> Result<()> {
    for (layout, _) in Layout::ALL {
        for (n, speaker) in layout.speakers().iter().enumerate() {
            let Some(at) = speaker.position() else {
                assert_eq!(speaker.name, "LFE");
                continue;
            };
            let gains = layout.gains(&at, 1., 0.);
            assert_eq!(gains[n], 1.);
            assert!(gains.iter().enumerate().all(|(i, g)| i == n || *g == 0.));
        }
    }
    let mut own = Surround::default();
    let at = Position {
        x: 0.5,
        y: -1.,
        z: 0.2,
    };
    own.points = [SurroundPoint { frame: 100, at }].into();
    assert!(own.line(Axis::Width).is_empty());
    own.keep(Axis::Width, 0, 0.);
    own.keep(Axis::Width, 200, 1.);
    let mut loaded: Surround = serde_json::from_str(&serde_json::to_string(&own)?)?;
    assert_eq!(loaded.now(100).width, 0.5);
    assert_eq!(loaded.now(100).at, at);
    loaded.suspended.insert(Axis::Width);
    assert_eq!(loaded.now(100).width, 1.);
    Ok(())
}
#[test]
fn mixed_surround_and_stereo_bounces_resample_every_reel() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Song.brotools");
    let files = ["Wide", "Main"].map(|n| dir.path().join(format!("{n}.wav")));
    tone(&files[0], 440.)?;
    tone(&files[1], 1000.)?;
    let mut doc = Session::stems(&path, &files)?;
    doc.outputs = vec![HardwareOutput {
        name: "Room".into(),
        stereo: true,
        wide: Some(Layout::Five),
        ..Default::default()
    }];
    doc.tracks[0].routing.output = Some("Room".into());
    let mut export = Mixdown {
        sources: vec![MixSource::Master, MixSource::Output(0)],
        flac: false,
        range: Some(20..20 + 16_385),
        rate: Some((44_100, Quality::Good)),
        depth: Depth::Int24,
        folder: dir.path().join("out"),
        name: "Mixed".into(),
        format: Format::Interleaved,
        stems: false,
    };
    let bounce = |options: &Mixdown, watch: &Watch| {
        doc.bounce_mix(
            &path,
            &mut MediaPool::default(),
            options,
            &Reserved::default(),
            watch,
        )
    };
    let watch = Watch::default();
    let wav = bounce(&export, &watch)?;
    export.flac = true;
    let flac = bounce(&export, &watch)?;
    assert_eq!((wav.len(), flac.len()), (2, 2));
    for ((plain, packed), channels) in wav.iter().zip(&flac).zip([6, 2]) {
        let mut a = open_audio(plain)?;
        let mut b = open_audio(packed)?;
        for reader in [&a, &b] {
            assert_eq!(
                (reader.spec().channels, reader.spec().sample_rate),
                (channels, 44_100)
            );
            assert_eq!(
                u64::from(reader.duration()),
                frames_at(16_385, 48_000, 44_100)
            );
        }
        let all = a
            .samples::<i32>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(all.iter().any(|s| *s != 0));
        assert!(all.into_iter().eq(b.samples::<i32>().map(|s| s.unwrap())));
    }
    export.range = Some(0..1 << 37);
    export.name = "Too Long".into();
    let error = bounce(&export, &watch).unwrap_err();
    assert_eq!(error.to_string(), "too many frames for FLAC");
    export.range = Some(0..1 << 30);
    export.name = "Cancelled".into();
    let count = || std::fs::read_dir(dir.path().join("out")).unwrap().count();
    let before = count();
    watch.cancel();
    for flac in [false, true] {
        export.flac = flac;
        let error = bounce(&export, &watch).unwrap_err();
        assert!(error.is::<Cancelled>(), "{error}");
        assert_eq!(count(), before);
    }
    Ok(())
}
#[test]
fn stereo_rotation_moves_both_sides_in_speaker_and_object_renders() -> Result<()> {
    let json = serde_json::to_string(&Surround::default())?;
    assert!(!json.contains("yaw") && !json.contains("roll"));
    let mut own: Surround = serde_json::from_str(&json)?;
    let center = Position {
        x: 0.,
        y: 0.,
        z: 0.5,
    };
    assert_eq!(own.side(center, 1.), Position { x: 1., ..center });
    assert_eq!(serde_json::to_string(&own)?, json);
    for field in ["spread", "depth_scale", "height_scale", "offsets"] {
        assert!(!json.contains(field));
    }
    assert!(!json.contains("pitch"));
    let mut tilted = own.clone();
    tilted.offsets = [[0., 1., 0.], [0., -1., 0.]];
    tilted.keep(Axis::Pitch, 0, 0.25);
    tilted.keep(Axis::Pitch, 200, 0.75);
    let mut tilted: Surround = serde_json::from_str(&serde_json::to_string(&tilted)?)?;
    assert_eq!(tilted.now(0).side(center, -1.).z, 0.);
    assert_eq!(tilted.now(100).side(center, -1.).y, 1.);
    assert_eq!(tilted.now(200).side(center, -1.).z, 1.);
    assert_eq!(tilted.now(200).side(center, 1.).z, 0.);
    assert_eq!(tilted.now(200).side(center, 0.), center);
    tilted.suspended.insert(Axis::Pitch);
    assert_eq!(tilted.now(200).side(center, -1.).z, 0.5);
    let mut pair = own.clone();
    pair.width = 0.5;
    pair.depth_scale = 0.25;
    pair.height_scale = 0.25;
    pair.spread = 0.5;
    pair.offsets[0] = [0.5, 0.5, 1.];
    let left = Position {
        x: 0.125,
        y: 0.0625,
        z: 0.5625,
    };
    assert_eq!(pair.side(center, -1.), left);
    assert_eq!(pair.side(center, 1.), Position { x: 0.25, ..center });
    assert_eq!(pair.side(center, 0.), center);
    pair.keep(Axis::RightZ, 0, 0.5);
    pair.keep(Axis::RightZ, 24000, 0.);
    assert_eq!(pair.now(12000).side(center, 1.).z, 0.46875);
    assert_eq!(pair.now(12000).side(center, -1.), left);
    pair.keep(Axis::Spread, 0, 0.5);
    pair.keep(Axis::Spread, 24000, 0.);
    for side in [-1., 1.] {
        assert_eq!(pair.now(24000).side(center, side), center);
    }
    assert_eq!(
        serde_json::from_str::<Surround>(&serde_json::to_string(&pair)?)?,
        pair
    );
    own.yaw = 90.;
    assert_eq!(own.side(center, -1.).y, 1.);
    assert_eq!(own.side(center, 1.).y, -1.);
    own.roll = 90.;
    assert_eq!(own.side(center, -1.).z, 0.);
    assert_eq!(own.side(center, 1.).z, 1.);
    assert_eq!(own.side(center, 0.), center);
    own.roll = 0.;
    own.yaw = 0.;
    own.object = true;
    own.keep(Axis::Yaw, 0, 0.5);
    own.keep(Axis::Yaw, 24000, 1.);
    assert!((own.now(12000).yaw - 90.).abs() < 1e-4);
    assert_eq!(
        serde_json::from_str::<Surround>(&serde_json::to_string(&own)?)?,
        own
    );
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Pair.brotools");
    let file = dir.path().join("Pair.wav");
    let mut writer = hound::WavWriter::create(
        &file,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for _ in 0..48000 {
        writer.write_sample(0.25f32)?;
        writer.write_sample(0f32)?;
    }
    writer.finalize()?;
    let mut doc = Session::stems(&path, &[file])?;
    doc.outputs = vec![HardwareOutput {
        name: "Room".into(),
        stereo: true,
        wide: Some(Layout::Five),
        ..Default::default()
    }];
    doc.tracks[0].props.surround = Some(Box::new(own));
    doc.tracks[0].routing.output = Some("Room".into());
    let legacy = dir.path().join("Plain.brotools");
    doc.save_new(&legacy)?;
    assert_eq!(Session::load(&legacy)?, doc);
    let mut shaped = doc.clone();
    shaped.tracks[0].props.surround = Some(Box::new(pair));
    let saved = dir.path().join("Shape.brotools");
    shaped.save_new(&saved)?;
    assert_eq!(Session::load(&saved)?, shaped);
    let mut pool = MediaPool::default();
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let mut options = Mixdown {
        flac: false,
        sources: vec![MixSource::Output(0)],
        range: Some(0..48000),
        name: "Rotated".into(),
        folder: dir.path().join("out"),
        format: Format::Interleaved,
        depth: Depth::Int24,
        stems: false,
        rate: None,
    };
    let made = doc.bounce_mix(&path, &mut pool, &options, &reserved, &watch)?;
    let mut wav = hound::WavReader::open(&made[0])?;
    let samples = wav
        .samples::<i32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (frame, channel) in [(0, 0), (36000, 1)] {
        assert!((samples[frame * 6 + channel] - 2_097_152).abs() < 16);
        assert!(samples[frame * 6 + 1 - channel].abs() < 16);
    }
    options.name = "Rotated objects".into();
    let made = doc.export_adm(&path, &mut pool, &options, &reserved, &watch)?;
    let bytes = std::fs::read(&made[0])?;
    let xml = std::str::from_utf8(chunk(&bytes, b"axml"))?;
    let first = xml
        .split("audioChannelFormatName=")
        .find(|s| s.starts_with("\"Pair L\""))
        .unwrap();
    let first = first.split("</audioChannelFormat>").next().unwrap();
    assert!(first.contains("coordinate=\"X\">-1.00000"));
    assert!(first.contains("coordinate=\"X\">1.00000"));
    Ok(())
}
#[test]
fn tracks_stand_among_the_speakers_and_objects_keep_their_way() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Song.brotools");
    let files = ["Near", "Far"].map(|n| dir.path().join(format!("{n}.wav")));
    tone(&files[0], 440.)?;
    tone(&files[1], 1_000.)?;
    let mut doc = Session::stems(&path, &files)?;
    doc.outputs = vec![HardwareOutput {
        name: "Room".into(),
        stereo: true,
        wide: Some(Layout::Dome),
        ..Default::default()
    }];
    let mono = Pan {
        left: 0.,
        right: None,
        center: -3.,
    };
    let at = |x, y, z| Position { x, y, z };
    for t in &mut doc.tracks {
        t.pan = Some(mono);
        t.routing.output = Some("Room".into());
    }
    // One in the corner behind on the left, with some LFE. The other goes from the front
    // on the left to the ceiling behind on the right in the second half.
    doc.tracks[0].props.surround = Some(Box::new(Surround {
        at: at(-1., -1., 0.),
        lfe: 0.25,
        ..Default::default()
    }));
    let points = [(24_000, at(-1., 1., 0.)), (36_000, at(1., -1., 1.))];
    let points = points.map(|(frame, at)| SurroundPoint { frame, at });
    doc.tracks[1].props.surround = Some(Box::new(Surround {
        points: points.into(),
        object: true,
        ..Default::default()
    }));
    let mut pool = MediaPool::default();
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let mut options = Mixdown {
        flac: false,
        sources: vec![MixSource::Output(0)],
        range: Some(0..48_000),
        name: "Mix".into(),
        folder: dir.path().join("out"),
        format: Format::Interleaved,
        depth: Depth::Int24,
        stems: false,
        rate: None,
    };
    let read = |file: &Path| -> Result<Vec<Vec<f32>>> {
        let mut wav = hound::WavReader::open(file)?;
        let wide = usize::from(wav.spec().channels);
        let mut all = vec![vec![]; wide];
        for (n, x) in wav.samples::<i32>().enumerate() {
            all[n % wide].push(x? as f32 / 8_388_608.);
        }
        Ok(all)
    };
    let mut surround = doc.clone();
    let mut export = options.clone();
    export.range = Some(0..8193);
    export.flac = true;
    let mut bounce = |session: &Session, out: &Mixdown| {
        session.bounce_mix(&path, &mut pool, out, &reserved, &watch)
    };
    let err = bounce(&surround, &export).unwrap_err();
    assert!(
        err.to_string()
            .contains("FLAC holds up to eight channels. Choose Multiple Mono or WAV for 7.1.4."),
        "{err}"
    );
    assert!(!export.folder.exists());
    export.format = Format::MultipleMono;
    assert_eq!(bounce(&surround, &export)?.len(), 12);
    export.format = Format::Interleaved;
    for (layout, depth, channels, bits) in [
        (Layout::Five, Depth::Int16, 6, 16),
        (Layout::Seven, Depth::Int24, 8, 24),
    ] {
        surround.outputs[0].wide = Some(layout);
        export.name = format!("Surround{channels}");
        export.depth = depth;
        export.flac = false;
        let pcm = bounce(&surround, &export)?;
        export.flac = true;
        let packed = bounce(&surround, &export)?;
        assert_eq!(packed.len(), 1);
        assert_eq!(packed[0].extension().unwrap(), "flac");
        let mut actual = open_audio(&packed[0])?;
        assert_eq!(actual.spec().channels, channels);
        assert_eq!(actual.spec().bits_per_sample, bits);
        assert_eq!(actual.duration(), 8193);
        let mut expected = open_audio(&pcm[0])?;
        let decoded = actual
            .samples::<i32>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(
            decoded
                .chunks_exact(usize::from(channels))
                .any(|frame| frame[4] != 0 && (channels == 6 || frame[6] == 0))
        );
        assert!(
            decoded
                .into_iter()
                .eq(expected.samples::<i32>().map(|s| s.unwrap()))
        );
    }
    let made = doc.bounce_mix(&path, &mut pool, &options, &reserved, &watch)?;
    let all = read(&made[0])?;
    let bytes = std::fs::read(&made[0])?;
    let format = chunk(&bytes, b"fmt ");
    assert_eq!(format[20..24], 0x2d63fu32.to_le_bytes());
    // In a file: L R C LFE Lsr Rsr Lss Rss Ltf Rtf Ltr Rtr.
    let wanted = [1., 0., 0., 0.25, 1., 0., 0., 0., 0., 0., 0., 0.];
    for (n, wanted) in wanted.into_iter().enumerate() {
        assert!((loud(&all, n, 1_000..23_000) - wanted).abs() < 0.01, "{n}");
    }
    assert!((loud(&all, 11, 37_000..47_000) - 1.).abs() < 0.01);
    assert!(loud(&all, 0, 37_000..47_000) < 0.01);
    let mut printed = options.clone();
    printed.name = "Speaker mix".into();
    let copy = doc.clone();
    let made = doc.render_objects(&path, &mut pool, &printed, Layout::Five, &reserved, &watch)?;
    let channels = read(&made[0])?;
    assert_eq!(channels.len(), 6);
    assert_eq!(doc, copy);
    // The original rear bed folds at -3 dB. The moving object receives a new
    // placement at full level, including where the original had a height speaker.
    assert!((loud(&channels, 4, 1000..23_000) - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01);
    assert!((loud(&channels, 3, 1000..23_000) - 0.25).abs() < 0.01);
    assert!((loud(&channels, 0, 1000..23_000) - 1.).abs() < 0.01);
    assert!(loud(&channels, 0, 37_000..47_000) < 0.01);
    assert!((loud(&channels, 5, 37_000..47_000) - 1.).abs() < 0.01);
    // The same sound in between, and a file for each channel if asked for.
    let whole = (0..12).filter(|n| ![3, 4].contains(n));
    let power = whole
        .map(|n| loud(&all, n, 29_000..31_000).powi(2))
        .sum::<f32>();
    assert!((power - 1.).abs() < 0.05, "{power}");
    (options.format, options.name) = (Format::MultipleMono, "Split".into());
    let split = doc.bounce_mix(&path, &mut pool, &options, &reserved, &watch)?;
    assert_eq!(split.len(), 12);
    assert_eq!(read(&dir.path().join("out/Split.Lsr.wav"))?[0], all[4]);

    // A device with twelve channels gets them one by one, any other the fold to two.
    let play = |channels| -> Result<Vec<((u16, bool), f32)>> {
        let mut player = doc.for_width(Some(channels)).prepare(&path)?;
        player.open_outputs(1_024);
        player.seek(10_000);
        player.play();
        player.render(&mut [[0.; 2]; 1_024]);
        let own = player.placed().filter(|p| p.1.0 < channels);
        let peak = |all: &[[f32; 2]]| all.iter().flatten().fold(0f32, |m, x| m.max(x.abs()));
        Ok(own.map(|(_, to, all)| (to, peak(all))).collect())
    };
    let apart = play(12)?;
    let places = apart.iter().map(|p| p.0).collect::<Vec<_>>();
    assert_eq!(places, [0, 2, 4, 6, 8, 10].map(|n| (n, true)));
    assert!(apart[3].1 > 0.49 && apart[2].1 < 0.01);
    let fold = play(2)?;
    assert_eq!((fold.len(), fold[0].0), (1, (0, true)));
    // Both on the left, one of them from behind.
    assert!((0.5..0.86).contains(&fold[0].1), "{}", fold[0].1);

    // The object is out of the bed, and its way is in the file.
    options.name = "Master".into();
    let made = doc.export_adm(&path, &mut pool, &options, &reserved, &watch)?;
    let all = read(&made[0])?;
    assert_eq!(all.len(), 13);
    assert!(loud(&all, 0, 1_000..23_000) < 0.01);
    assert!((loud(&all, 6, 1_000..23_000) - 1.).abs() < 0.01);
    assert!((loud(&all, 12, 37_000..47_000) - 1.).abs() < 0.01);
    let bytes = std::fs::read(&made[0])?;
    let table = chunk(&bytes, b"chna");
    assert_eq!(
        (table[..4].to_vec(), table.len()),
        (vec![13, 0, 13, 0], 4 + 13 * 40)
    );
    let text = std::str::from_utf8(chunk(&bytes, b"axml"))?;
    for wanted in [
        "audioObjectName=\"Far\"",
        "<speakerLabel>U-135</speakerLabel>",
        "rtime=\"00:00:00.00000\" duration=\"00:00:00.50000\"",
        "<position coordinate=\"X\">1.00000</position>\
         <position coordinate=\"Y\">-1.00000</position>\
         <position coordinate=\"Z\">1.00000</position>",
    ] {
        assert!(text.contains(wanted), "{wanted}\n{text}");
    }
    // Pass the rear left bed signal to a new object and back, between
    // sample block boundaries. Keep its LFE at the original level throughout.
    let active = 12011..19553;
    let near = doc.tracks[0].props.surround.as_mut().unwrap();
    near.keep(Axis::Object, 0, 0.);
    near.keep(Axis::Object, active.start, 1.);
    near.keep(Axis::Object, active.end, 0.);
    assert!(near.line(Axis::Object).iter().all(|p| p.step));
    assert!(!near.now(active.start - 1).object);
    assert!(near.now(active.start).object);
    assert!(!near.now(active.end).object);
    near.suspended.insert(Axis::Object);
    assert!(!near.now(active.start).object);
    near.suspended.clear();
    options.name = "Switched".into();
    let before = doc.clone();
    let made = doc.export_adm(&path, &mut pool, &options, &reserved, &watch)?;
    let switched = read(&made[0])?;
    assert_eq!(switched.len(), 14);
    printed.name = "Switch render".into();
    let made = doc.render_objects(&path, &mut pool, &printed, Layout::Five, &reserved, &watch)?;
    let rendered = read(&made[0])?;
    assert_eq!(doc, before);
    for frame in 0..24000 {
        let object = active.contains(&(frame as u64));
        let (on, off) = if object { (12, 6) } else { (6, 12) };
        assert!(
            (switched[on][frame] - all[6][frame]).abs() < 1e-5,
            "frame {frame}"
        );
        assert!(switched[off][frame].abs() < 1e-5, "frame {frame}");
        assert!((switched[3][frame] - all[3][frame]).abs() < 1e-5);
        assert!((switched[13][frame] - all[12][frame]).abs() < 1e-5);
        let level = if object { std::f32::consts::SQRT_2 } else { 1. };
        assert!(
            (rendered[4][frame] - channels[4][frame] * level).abs() < 1e-5,
            "rear {frame}"
        );
        assert!(
            (rendered[3][frame] - channels[3][frame]).abs() < 1e-5,
            "LFE {frame}"
        );
    }
    // Kept with the session. One without surround is just what it was.
    let saved = dir.path().join("Again.brotools");
    doc.save_new(&saved)?;
    assert_eq!(Session::load(&saved)?, doc);
    doc.outputs[0].wide = None;
    assert!(matches!(
        doc.for_width(Some(2)),
        std::borrow::Cow::Borrowed(_)
    ));
    Ok(())
}
fn at(speaker: usize) -> usize {
    43 + 79 * speaker
}
fn pair_pulses(dir: &Path) -> Result<Vec<std::path::PathBuf>> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    // Discrete speaker pairs avoid deriving the reference from a panner.
    // Every channel, including the LFE, has its own identifiable frame.

    let mut sources = Vec::new();
    for pair in 0..6 {
        let path = dir.join(format!("Pair {pair}.wav"));
        let mut writer = hound::WavWriter::create(&path, spec)?;
        for frame in 0..1024 {
            for side in 0..2 {
                writer.write_sample(if frame == at(2 * pair + side) {
                    0.25_f32
                } else {
                    0.
                })?;
            }
        }
        writer.finalize()?;
        sources.push(path);
    }

    Ok(sources)
}

#[test]
fn speaker_trim_preserves_each_feed_in_playback_bounce_and_freeze() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let sources = pair_pulses(dir.path())?;
    let ids = [
        "l", "r", "c", "lfe", "ls", "rs", "lsr", "rsr", "ltf", "rtf", "ltr", "rtr",
    ];
    for (layout, _) in Layout::ALL {
        let project = dir.path().join(format!("Trim{layout:?}.brotools"));
        let channels = layout.speakers().len();
        let mut doc = Session::stems(&project, &sources[..channels / 2])?;
        for (n, t) in doc.tracks.iter_mut().enumerate() {
            t.routing.pair = Some((layout, n as u8));
            t.routing.output = Some("Bed".into());
        }
        let mut bed = Track::auxiliary("Bed".into());
        bed.routing.wide = Some(layout);

        let mut trim = plugins::Insert::new("speakertrim");
        for (i, id) in ids.iter().enumerate() {
            trim.params.insert(format!("{id}_level"), -((i + 1) as f32));
            if i % 2 == 1 {
                trim.params.insert(format!("{id}_invert"), 1.);
            }
        }
        bed.inserts.push(trim);
        bed.routing.output = Some("Room".into());
        let bus = doc.tracks.len();
        doc.tracks.push(bed);
        doc.outputs = vec![HardwareOutput {
            name: "Room".into(),
            stereo: true,
            wide: Some(layout),
            ..Default::default()
        }];
        doc.save_new(&project)?;
        let mut saved = Session::load(&project)?;
        assert_eq!(saved, doc);
        let check = |samples: &[f32], speaker: usize, bypass: bool| {
            let sign = if speaker % 2 == 1 { -1. } else { 1. };
            let level = if bypass {
                0.25
            } else {
                0.25 * sign * 10f32.powf(-((speaker + 1) as f32) / 20.)
            };
            assert_eq!(samples.len(), 1024);
            for (n, &sample) in samples.iter().enumerate() {
                let want = if n == at(speaker) { level } else { 0. };
                assert!(
                    (sample - want).abs() < 1e-6,
                    "{layout:?} {speaker} {n} got {sample}, expected {want}"
                );
            }
        };
        let play = |doc: &Session, bypass: bool| -> Result<()> {
            let mut player = doc.for_width(Some(channels as u16)).prepare(&project)?;
            assert_eq!(player.latency(), 0);
            player.open_outputs(1024);
            player.play();
            player.render(&mut [[0.; 2]; 1024]);
            let mut seen = 0;
            for (_, (first, stereo), pair) in
                player.placed().filter(|p| usize::from(p.1.0) < channels)
            {
                assert!(stereo);
                for side in 0..2 {
                    let speaker = usize::from(first) + side;
                    seen |= 1 << speaker;
                    check(
                        &pair.iter().map(|f| f[side]).collect::<Vec<_>>(),
                        speaker,
                        bypass,
                    );
                }
            }
            assert_eq!(seen, (1 << channels) - 1);
            Ok(())
        };
        play(&saved, false)?;
        let options = Mixdown {
            rate: None,
            sources: vec![MixSource::Output(0)],
            range: Some(0..1024),
            name: format!("Trim{channels}"),
            folder: dir.path().join("out"),
            format: Format::Interleaved,
            depth: Depth::Float,
            stems: false,
            flac: false,
        };
        let files = doc.bounce_mix(
            &project,
            &mut MediaPool::default(),
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        let mut wav = hound::WavReader::open(&*files[0])?;

        assert_eq!(usize::from(wav.spec().channels), channels);
        let samples = wav
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for i in 0..channels {
            // WAVE places the rear pair before the side pair.
            let speaker = if channels >= 8 && (4..8).contains(&i) {
                i ^ 2
            } else {
                i
            };
            check(
                &samples
                    .iter()
                    .skip(i)
                    .step_by(channels)
                    .copied()
                    .collect::<Vec<_>>(),
                speaker,
                false,
            );
        }
        saved.freeze_tracks(
            &project,
            &mut MediaPool::default(),
            &[(bus, None)],
            &Reserved::default(),
            &Watch::default(),
        )?;
        play(&saved, false)?;
        doc.tracks[bus].inserts[0].bypass = true;
        play(&doc, true)?;
        let track = &mut doc.tracks[bus];
        assert_eq!(track.insert_channels(0, 48000), channels);
        track.inserts.splice(
            0..0,
            [plugins::Insert::new("fold"), plugins::Insert::new("verb")],
        );
        assert_eq!(track.insert_channels(2, 48000), 2);
        track.inserts[2].params.insert("c_level".into(), 13.);
        assert!(doc.prepare(&project).is_err());
    }
    Ok(())
}
#[test]
fn down_mixer_bypass_uses_the_ordinary_stereo_weights() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("Weights.brotools");
    let sources = pair_pulses(dir.path())?;
    for (layout, _) in Layout::ALL {
        let channels = layout.speakers().len();
        let mut doc = Session::stems(&project, &sources[..channels / 2])?;
        for (n, t) in doc.tracks.iter_mut().enumerate() {
            t.routing.pair = Some((layout, n as u8));
            t.routing.output = Some("Bed".into());
        }
        let mut bed = Track::auxiliary("Bed".into());
        bed.routing.wide = Some(layout);
        let mut fold = plugins::Insert::new("fold");
        fold.params.insert("output".into(), 0.);
        bed.inserts.push(fold);
        doc.tracks.push(bed);
        let play = |doc: &Session| -> Result<Vec<[f32; 2]>> {
            let mut player = doc.prepare(&project)?;
            player.play();
            let mut out = vec![[0.; 2]; 1024];
            player.render(&mut out);
            Ok(out)
        };
        // Confirm that every test pulse reaches the bus before bypass.
        let active = play(&doc)?;
        let mut expected = vec![[0.; 2]; 1024];
        for speaker in 0..channels {
            assert_eq!(active[at(speaker)][speaker % 2], 0.25);
            match speaker {
                0 | 1 => expected[at(speaker)][speaker] = 0.25,
                2 => expected[at(speaker)] = [0.25 * 10_f32.powf(-3.01 / 20.); 2],
                3 => (), // No LFE in the ordinary stereo fold.
                _ => expected[at(speaker)][speaker % 2] = 0.25 / 2_f32.sqrt(),
            }
        }
        doc.tracks[channels / 2].inserts[0].bypass = true;
        let bypass = play(&doc)?;
        for (frame, (got, want)) in bypass.iter().zip(&expected).enumerate() {
            assert!(
                got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6),
                "{layout:?} frame {frame}: {got:?} versus {want:?}"
            );
        }
        doc.tracks[channels / 2].inserts.clear();
        assert!(play(&doc)? == bypass);

        // Ordinary Commit routes the new pairs straight to the master.
        // Their speaker assignments must survive even with no sends or bus name.
        let options = Commit {
            tracks: [channels / 2].into(),
            up_to: None,
            range: None,
            consolidate: true,
            volume: false,
            pan: false,
            sends: true,
            groups: true,
            after_last: false,
            source: CommitSource::Inactive,
        };
        let made = doc.commit_tracks(
            &project,
            &mut MediaPool::default(),
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        assert_eq!(made.tracks.len(), channels / 2);
        assert!(play(&doc)? == bypass);
        let saved = dir.path().join(format!("Committed {channels}.brotools"));
        doc.save_new(&saved)?;
        let loaded = Session::load(&saved)?;
        for (pair, i) in made.tracks.into_iter().enumerate() {
            assert_eq!(loaded.tracks[i].routing.pair, Some((layout, pair as u8)));
        }
        assert!(play(&loaded)? == bypass);
    }
    Ok(())
}
#[test]
fn down_mixer_concentrates_the_native_bed_in_the_front_pair() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("wide.brotools");
    let files = ["Rear", "Height", "Center"].map(|name| dir.path().join(format!("{name}.wav")));
    for (path, hz) in files.iter().zip([440., 880., 660.]) {
        tone(path, hz)?;
    }
    let mut doc = Session::stems(&project, &files)?;
    let layout = Layout::Dome;
    for (track, n) in doc.tracks.iter_mut().zip([6, 11, 2]) {
        track.routing.output = Some("Bed".into());
        track.pan = Some(Pan {
            left: 0.,
            right: None,
            center: -3.,
        });
        track.props.surround = Some(Box::new(Surround {
            at: layout.speakers()[n].position().unwrap(),
            lfe: if n == 2 { 0.5 } else { 0. },
            ..Default::default()
        }));
    }
    let mut bed = Track::auxiliary("Bed".into());
    bed.routing.wide = Some(layout);
    bed.routing.output = Some("Room".into());
    doc.tracks.push(bed);
    doc.outputs = vec![HardwareOutput {
        name: "Room".into(),
        stereo: true,
        wide: Some(layout),
        ..Default::default()
    }];
    let mut pool = MediaPool::default();
    let mut bounce = |doc: &Session, name: &str| -> Result<Vec<f32>> {
        let options = Mixdown {
            rate: None,
            sources: vec![MixSource::Output(0)],
            range: Some(0..4800),
            name: name.into(),
            folder: dir.path().join("out"),
            format: Format::Interleaved,
            depth: Depth::Float,
            stems: false,
            flac: false,
        };
        let files = doc.bounce_mix(
            &project,
            &mut pool,
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        let mut wav = hound::WavReader::open(&*files[0])?;
        assert_eq!(wav.spec().channels, 12);
        Ok(wav
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()?)
    };
    let original = bounce(&doc, "Original")?;
    // WAV order has rear before side. Check that each chosen speaker sounds.
    for ch in [2, 3, 4, 11] {
        assert!(original.iter().skip(ch).step_by(12).any(|x| x.abs() > 0.1));
    }
    let mut fold = plugins::Insert::new("fold");
    fold.params = [
        ("output", 0.),
        ("lsr_invert", 1.),
        ("rtr_level", -6.),
        ("lfe_mute", 1.),
    ]
    .map(|(id, v)| (id.to_owned(), v))
    .into();
    doc.tracks[3].inserts = vec![fold];
    let mixed = bounce(&doc, "Fold")?;
    assert_eq!(original.len(), mixed.len());
    for (input, out) in original
        .as_chunks::<12>()
        .0
        .iter()
        .zip(mixed.as_chunks::<12>().0.iter())
    {
        assert!((out[0] - (input[2] - input[4])).abs() < 1e-5);
        assert!((out[1] - (input[2] + input[11] * 10f32.powf(-0.3))).abs() < 1e-5);
        assert!(out[2..].iter().all(|x| *x == 0.));
    }
    // A single bounce can include a bus, its pre-insert paths and the
    // matching output paths after processing. Pick device order explicitly.
    let paths = doc.bounce_sources();
    assert!(paths.contains(&(
        MixSource::BusSpeaker(3, "LFE"),
        "Bus · Bed · 7.1.4 · LFE".into()
    )));
    assert!(paths.contains(&(
        MixSource::OutputSpeaker(0, "Rtr"),
        "Output · Room · 7.1.4 · Rtr".into()
    )));
    let mut options = Mixdown {
        rate: None,
        sources: vec![
            MixSource::BusSpeaker(3, "Rtr"),
            MixSource::Bus(3),
            MixSource::BusSpeaker(3, "LFE"),
            MixSource::OutputSpeaker(0, "LFE"),
            MixSource::OutputSpeaker(0, "L"),
            MixSource::BusSpeaker(3, "Lsr"),
        ],
        range: Some(0..4800),
        name: "Channels".into(),
        folder: dir.path().join("sides"),
        format: Format::Interleaved,
        depth: Depth::Float,
        stems: false,
        flac: false,
    };
    let print = |o: &Mixdown| {
        doc.bounce_mix(
            &project,
            &mut MediaPool::default(),
            o,
            &Reserved::default(),
            &Watch::default(),
        )
    };
    let taps = print(&options)?;
    assert_eq!(taps.len(), 6);
    assert_eq!(hound::WavReader::open(&*taps[0])?.spec().channels, 12);
    for (path, (all, n)) in taps[1..].iter().zip([
        (&original, 11),
        (&original, 3),
        (&mixed, 3),
        (&mixed, 0),
        (&original, 4),
    ]) {
        let mut reader = hound::WavReader::open(&**path)?;
        assert_eq!((reader.spec().channels, reader.duration()), (1, 4800));
        for (x, y) in reader.samples::<f32>().zip(all.iter().skip(n).step_by(12)) {
            assert!((x? - y).abs() < 1e-6, "speaker {n}");
        }
    }
    options.sources = vec![MixSource::OutputSpeaker(0, "C")];
    options.format = Format::MultipleMono;
    options.name = "JustCenter".into();
    assert_eq!(print(&options)?.len(), 1);
    options.sources = vec![MixSource::BusSpeaker(3, "Unknown")];
    options.name = "NoPrint".into();
    assert!(print(&options).is_err());
    options.sources = vec![MixSource::BusSpeaker(3, "LFE")];
    options.stems = true;
    assert!(print(&options).is_err());
    assert!(!options.folder.join("NoPrint.wav").exists());

    // A real stereo aux fed by the wide strip should receive exactly the
    // same L/R samples at the same frames, with no second mix of the bed.
    let mut routed = doc.clone();
    routed.tracks[3].routing.output = Some("Stereo".into());
    let mut aux = Track::auxiliary("Stereo".into());
    aux.pan = Some(Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    });
    routed.tracks.push(aux);
    let play = |session: &Session| -> Result<Vec<[f32; 2]>> {
        let mut player = session.prepare(&project)?;
        player.play();
        let mut audio = vec![[0.; 2]; 4800];
        player.render(&mut audio);
        Ok(audio)
    };
    let front = mixed
        .as_chunks::<12>()
        .0
        .iter()
        .map(|x| [x[0], x[1]])
        .collect::<Vec<_>>();
    let dry = play(&routed)?;
    assert!(dry == front);
    // Bro Verb needs stereo. Compare the live feed with a separate
    // reference made from just the front pair of the interleaved file.
    let reference = dir.path().join("Front.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(&reference, spec)?;
    for sample in front.into_iter().flatten() {
        wav.write_sample(sample)?;
    }
    wav.finalize()?;
    let mut plain = Session::stems(&project, &[reference])?;
    let mut verb = plugins::Insert::new("verb");
    verb.params.insert("mix".into(), 80.);
    plain.tracks[0].inserts.push(verb.clone());
    routed.tracks[4].inserts.push(verb.clone());
    let wet = play(&routed)?;
    for side in 0..2 {
        assert!(wet.iter().any(|x| x[side].abs() > 1e-5));
    }
    assert!(wet != dry && wet == play(&plain)?);

    // A single stereo reverb directly behind Down Mixer should see exactly
    // the same front pair as the stereo Aux, even over a bypass fade.
    let mut inline = doc.clone();
    inline.tracks[3].inserts.push(verb);
    let mut single = inline.clone();
    single.tracks[3].routing.output = None;
    assert!(play(&single)? == wet);
    // Width must take the ordinary stereo fold even when Down Mixer is
    // bypassed. The compressor and trim must never see six separate pairs.
    let mut width = plugins::Insert::new("width");
    width.params.insert("width".into(), 30.);
    let mut trim = plugins::Insert::new("trim");
    trim.params.insert("gain".into(), -4.);
    let mut width_first = doc.clone();
    width_first.tracks[3].routing.output = None;
    width_first.tracks[3].inserts.push(width.clone());
    let mut reference = routed.clone();
    reference.tracks[4].inserts = vec![width.clone()];
    assert!(play(&width_first)? == play(&reference)?);
    for tail in [&mut inline.tracks[3], &mut routed.tracks[4]] {
        tail.inserts
            .extend([width.clone(), plugins::Insert::new("comp"), trim.clone()]);
    }
    let chain = play(&routed)?;
    assert!(chain != wet);
    let wet = chain;
    let saved = dir.path().join("Inline.brotools");
    inline.save_new(&saved)?;
    let loaded = Session::load(&saved)?;
    assert_eq!(inline, loaded);
    let mut inline = loaded;
    let mut invalid = inline.clone();
    invalid.tracks[3].inserts.swap(0, 1);
    assert!(invalid.prepare(&project).is_err());
    for bad in ["space", "fold", "drums", "signal"] {
        let mut invalid = inline.clone();
        invalid.tracks[3].inserts.push(plugins::Insert::new(bad));
        let error = invalid
            .prepare(&project)
            .err()
            .expect("unsupported stereo chain")
            .to_string();
        assert!(
            error.contains(plugins::spec(bad).unwrap().name),
            "{bad}: {error}"
        );
    }
    // Once the fold has become a stereo rack, delay its output once.
    // A parallel dry track should null against the separate-return graph
    // at the same samples, even as the limiter switches to its padded dry path.
    let mut delayed = inline.clone();
    delayed.tracks[3].routing.output = None;
    let mut separate = routed.clone();
    let mut limiter = plugins::Insert::new("limiter");
    limiter.params.insert("threshold".into(), -18.);
    limiter.moves.insert(
        plugins::BYPASS.into(),
        vec![GainPoint {
            frame: 2159,
            gain: 1.,
            step: true,
        }]
        .into(),
    );
    for (session, at) in [(&mut delayed, 3), (&mut separate, 4)] {
        session.tracks[at].inserts.push(limiter.clone());
        let mut dry = session.tracks[0].clone();
        dry.name = "Parallel dry".into();
        dry.routing.output = None;
        dry.props.surround = None;
        session.tracks.push(dry);
    }
    let late = separate.prepare(&project)?.latency();
    assert!(late > 0);
    assert_eq!(delayed.prepare(&project)?.latency(), late);
    let expected = play(&separate)?;
    assert!(expected[late..].iter().flatten().any(|f| f.abs() > 1e-3));
    assert!(play(&delayed)? == expected);
    // The hardware path has only the return. Its look-ahead must be
    // removed at file start, and no other pair may run a copy of it.
    let mut output = inline.clone();
    output.tracks[3].inserts.push(limiter);
    let printed = bounce(&output, "StereoLookahead")?;
    assert_eq!(printed.len(), 4800 * 12);
    let mut only = routed.clone();
    only.tracks[4]
        .inserts
        .push(output.tracks[3].inserts.last().unwrap().clone());
    let mut player = only.prepare(&project)?;
    assert_eq!(player.latency(), late);
    player.play();
    let mut samples = vec![[0.; 2]; 4800 + late];
    player.render(&mut samples);
    for (frame, sample) in printed.as_chunks::<12>().0.iter().zip(&samples[late..]) {
        assert!(frame[2..].iter().all(|&s| s == 0.));
        assert!((frame[0] - sample[0]).abs() < 1e-6);
        assert!((frame[1] - sample[1]).abs() < 1e-6);
    }
    for through in [Some(1), None] {
        let mut frozen = delayed.clone();
        frozen.freeze_tracks(
            &project,
            &mut MediaPool::default(),
            &[(3, through)],
            &Reserved::default(),
            &Watch::default(),
        )?;
        let mut player = frozen.prepare(&project)?;
        let warm = player.latency();
        player.play();
        let mut audio = vec![[0.; 2]; expected.len() - late + warm];
        player.render(&mut audio);
        assert!(audio[warm..] == expected[late..], "frozen {through:?}");
    }

    // The external detector sees one pre-fader feed. Compare the
    // actual sum and the key audition independently through the fold.
    let mut keyed = inline.clone();
    keyed.tracks[3].routing.output = None;
    let mut separate = routed.clone();
    let source = inline.tracks[0].name.clone();
    for (track, slot) in [(&mut keyed.tracks[3], 3), (&mut separate.tracks[4], 2)] {
        let comp = &mut track.inserts[slot];
        comp.key = Some(source.clone());
        comp.params.insert("threshold".into(), -42.);
        comp.params.insert("ratio".into(), 10.);
    }
    for bypass in [false, true] {
        keyed.tracks[3].inserts[0].bypass = bypass;
        separate.tracks[3].inserts[0].bypass = bypass;
        let mut heard = Vec::new();
        for listen in [0., 1.] {
            keyed.tracks[3].inserts[3]
                .params
                .insert("key_listen".into(), listen);
            separate.tracks[4].inserts[2]
                .params
                .insert("key_listen".into(), listen);
            let reference = play(&separate)?;
            assert!(reference.iter().flatten().any(|x| x.abs() > 1e-5));
            let actual = play(&keyed)?;
            assert!(
                actual
                    .iter()
                    .flatten()
                    .zip(reference.iter().flatten())
                    .all(|(a, b)| (a - b).abs() < 1e-6),
                "bypass {bypass}, audition {listen}"
            );
            heard.push(reference);
        }
        assert!(heard[0] != heard[1]);
        // A silent external key stays silent in Listen even with the
        // ordinary bed playing. Its detector must not hear the program.
        let mut silent = keyed.clone();
        silent.tracks.push(Track::auxiliary("Silent".into()));
        silent.tracks[3].inserts[3].key = Some("Silent".into());
        assert!(play(&silent)?.iter().flatten().all(|&sample| sample == 0.));
    }
    for name in ["Bed", "Missing"] {
        keyed.tracks[3].inserts[3].key = Some(name.into());
        assert!(keyed.prepare(&project).is_err());
    }
    // An old chain with no stereo-only slot following Down Mixer must
    // still deliver the original bed during bypass.
    let mut legacy = doc.clone();
    legacy.tracks[3].inserts[0].bypass = true;
    legacy.tracks[3].inserts.push(plugins::Insert::new("trim"));
    assert!(bounce(&legacy, "OldBus")? == original);
    for (name, off) in [("StereoVerb", false), ("DryFold", true)] {
        let mut wide = inline.clone();
        wide.tracks[3].inserts[0].bypass = off;
        let mut reference = routed.clone();
        reference.tracks[3].inserts[0].bypass = off;
        let rendered = bounce(&wide, name)?;
        let expected = play(&reference)?;
        assert_eq!(rendered.len(), expected.len() * 12);
        for (frame, stereo) in rendered.as_chunks::<12>().0.iter().zip(&expected) {
            assert!(frame[2..].iter().all(|x| *x == 0.));
            for side in 0..2 {
                assert!((frame[side] - stereo[side]).abs() < 1e-6);
            }
        }
    }
    // Drive the live input strip graph too. No recorded clip can supply
    // this signal, and all three feeds start on non-front speakers.
    let monitor = |session: &Session| -> Result<Strips> {
        let heard = [0, 1, 2].into();
        let (bare, _) = session.monitor_strips(&heard, &heard);
        let mut live = bare.live_strips(&project, &mut MediaPool::default(), &heard, 512)?;
        live.open_outputs(512);
        live.start(|_| true);
        Ok(live)
    };
    let mut physical = monitor(&inline.for_width(Some(12)))?;
    let mut stereo = monitor(&routed)?;
    for (n, off) in [false, true, true, false].into_iter().enumerate() {
        let mut mix = inline.tracks[3].inserts[0].clone();
        mix.bypass = off;
        for live in [&physical, &stereo] {
            live.controls()[3][0].as_ref().unwrap().update(&mix);
        }
        let feed = |i: usize, k: usize, out: &mut [[f32; 2]]| {
            for (j, x) in out.iter_mut().enumerate() {
                let phase = (n * 512 + k + j) as f32 * [0.05, 0.08, 0.12][i];
                *x = [phase.sin() * 0.25; 2];
            }
        };
        let mut expected = [[0.; 2]; 512];
        stereo.render(&mut [[0.; 2]; 512], &mut expected, None, |_| true, feed);
        physical.render(
            &mut [[0.; 2]; 512],
            &mut [[0.; 2]; 512],
            None,
            |_| true,
            feed,
        );
        assert!(expected.iter().flatten().any(|v| v.abs() > 0.001));
        let mut seen = 0;
        for (_, (first, _), pair) in physical.placed().filter(|p| p.1.0 < 12) {
            seen |= 1 << (first / 2);
            if first == 0 {
                assert!(
                    pair.iter()
                        .flatten()
                        .zip(expected.iter().flatten())
                        .all(|(a, b)| (a - b).abs() < 1e-6),
                    "live bypass {off}"
                );
            } else {
                assert!(pair.iter().all(|f| *f == [0.; 2]));
            }
        }
        assert_eq!(seen, 0b11_1111);
    }
    let mut hardware = inline.for_width(Some(12)).prepare(&project)?;
    hardware.open_outputs(811);
    hardware.play();
    inline.tracks[3].routing.output = None;
    assert!(play(&inline)? == wet);
    for (through, off) in [
        (Some(0), false),
        (Some(0), true),
        (Some(1), true),
        (Some(2), false),
        (None, false),
    ] {
        let mut frozen = inline.clone();
        frozen.tracks[3].inserts[0].bypass = off;
        let expected = play(&frozen)?;
        frozen.freeze_tracks(
            &project,
            &mut MediaPool::default(),
            &[(3, through)],
            &Reserved::default(),
            &Watch::default(),
        )?;
        assert!(
            play(&frozen)? == expected,
            "freeze {through:?} with fold bypass {off}"
        );
        if through.is_some() {
            let mut control = routed.clone();
            control.tracks[3].inserts[0].bypass = off;
            for t in [&mut frozen.tracks[3], &mut control.tracks[4]] {
                t.inserts
                    .last_mut()
                    .unwrap()
                    .params
                    .insert("gain".into(), -12.);
            }
            let updated = play(&frozen)?;
            assert!(updated != expected && updated == play(&control)?);
            if matches!(through, Some(1 | 2)) {
                // Dither adds noise even to silence. A second instance on
                // any non-front pair would be audible in these samples.
                for track in [&mut frozen.tracks[3], &mut control.tracks[4]] {
                    track.inserts.push(plugins::Insert::new("dither"));
                }
                let expected = play(&control)?;
                assert!(expected != updated);
                frozen.tracks[3].routing.output = Some("Room".into());
                let mut printed = frozen.for_width(Some(12)).prepare(&project)?;
                printed.open_outputs(512);
                printed.play();
                printed.render(&mut [[0.; 2]; 512]);
                let mut seen = 0;
                for (_, (first, _), pair) in printed.placed().filter(|p| p.1.0 < 12) {
                    seen |= 1 << (first / 2);
                    assert_eq!(pair.len(), 512);
                    if first == 0 {
                        assert!(pair == &expected[..512]);
                    } else {
                        assert!(
                            pair.iter().all(|f| *f == [0.; 2]),
                            "duplicate dither after freeze {through:?} on pair {first}"
                        );
                    }
                }
                assert_eq!(seen, 0b11_1111);
            }
        }
    }
    let mut direct = inline.prepare(&project)?;
    let mut separate = routed.prepare(&project)?;
    direct.play();
    separate.play();
    let mut mix = inline.tracks[3].inserts[0].clone();
    let mut effect = inline.tracks[3].inserts[1].clone();
    for (fold_off, verb_off, level) in [
        (false, false, 0.),
        (true, false, 0.),
        (true, true, -12.),
        (false, true, -12.),
        (false, false, -6.),
    ] {
        mix.bypass = fold_off;
        mix.params.insert("output".into(), level);
        effect.bypass = verb_off;
        effect.params.insert("mix".into(), 65.);
        for p in [&direct, &separate, &hardware] {
            p.controls()[3][0].as_ref().unwrap().update(&mix);
        }
        direct.controls()[3][1].as_ref().unwrap().update(&effect);
        hardware.controls()[3][1].as_ref().unwrap().update(&effect);
        separate.controls()[4][0].as_ref().unwrap().update(&effect);
        width.bypass = fold_off != verb_off;
        trim.bypass = verb_off;
        trim.params.insert("gain".into(), level);
        for (index, slot) in [(2, &width), (4, &trim)] {
            direct.controls()[3][index].as_ref().unwrap().update(slot);
            hardware.controls()[3][index].as_ref().unwrap().update(slot);
            separate.controls()[4][index - 1]
                .as_ref()
                .unwrap()
                .update(slot);
        }
        let mut a = [[0.; 2]; 811];
        let mut b = a;
        direct.render(&mut a);
        separate.render(&mut b);
        hardware.render(&mut [[0.; 2]; 811]);
        let mut seen = 0;
        for (_, (first, stereo), pair) in hardware.placed().filter(|p| p.1.0 < 12) {
            assert!(stereo && first.is_multiple_of(2));
            assert_eq!(pair.len(), a.len());
            seen |= 1 << (first / 2);
            if first == 0 {
                assert!(pair == a);
            } else {
                assert!(pair.iter().all(|frame| *frame == [0.; 2]));
            }
        }
        assert_eq!(seen, 0b11_1111);
        for (n, (x, y)) in a.into_iter().zip(b).enumerate() {
            for side in 0..2 {
                assert!(
                    (x[side] - y[side]).abs() < 1e-6,
                    "fold off {fold_off}, verb off {verb_off}, frame {n}, {x:?} vs {y:?}"
                );
            }
        }
    }
    routed.tracks[3].inserts[0].bypass = true;
    let bypass = play(&routed)?;
    routed.tracks[3].inserts.clear();
    assert!(bypass != wet && bypass == play(&routed)?);

    doc.tracks[3].inserts[0]
        .params
        .insert("output".into(), -12.);
    let lower = bounce(&doc, "Quieter")?;
    assert_eq!(lower.len(), mixed.len());
    for (sample, quiet) in mixed.iter().zip(lower) {
        assert!((quiet - sample * 10f32.powf(-12. / 20.)).abs() < 1e-5);
    }
    doc.tracks[3].inserts[0].bypass = true;
    assert!(bounce(&doc, "Bypass")? == original);

    let mut options = Bounce {
        tracks: [3].into(),
        volume: true,
        pan: false,
        range: Some(200..2200),
        name: "Stereo".into(),
        folder: dir.path().join("track"),
        format: Format::Interleaved,
        depth: Depth::Float,
        flac: false,
    };
    let mut print = |doc: &Session, options: &Bounce| {
        doc.bounce_tracks(
            &project,
            &mut pool,
            options,
            &Reserved::default(),
            &Watch::default(),
        )
    };
    assert!(print(&doc, &options).is_err());
    doc.tracks[3].inserts[0].bypass = false;
    doc.tracks[3].inserts.push(plugins::Insert::new("eq7"));
    assert!(print(&doc, &options).is_err());
    doc.tracks[3].inserts.pop();
    doc.tracks[3].inserts[0].moves.insert(
        plugins::BYPASS.into(),
        vec![GainPoint {
            frame: 1500,
            gain: 1.,
            step: true,
        }]
        .into(),
    );
    assert!(print(&doc, &options).is_err());
    assert!(!options.folder.exists());
    // With a stereo-only processor the graph folds the ordinary bus mix
    // even on the dry side of the bypass fade.
    for automated in [false, true] {
        let mut live = inline.clone();
        live.tracks[3].inserts[0].bypass = !automated;
        if automated {
            live.tracks[3].inserts[0]
                .moves
                .clone_from(&doc.tracks[3].inserts[0].moves);
        }
        let mut switched = options.clone();
        switched.name = format!("FoldSwitch{automated}");
        switched.range = Some(0..4800);
        let expected = play(&live)?;
        assert_ne!(expected, wet);
        let files = print(&live, &switched)?;
        let mut wave = hound::WavReader::open(&*files[0])?;
        assert_eq!((wave.spec().channels, wave.duration()), (2, 4800));
        for (sample, reference) in wave.samples::<f32>().zip(expected.iter().flatten()) {
            assert!((sample? - reference).abs() < 1e-6);
        }
    }
    doc.tracks[3].inserts[0].moves.clear();
    let mut stereo = options.clone();
    stereo.name = "StereoVerbTrack".into();
    stereo.range = Some(0..4800);
    let files = print(&inline, &stereo)?;
    let mut wav = hound::WavReader::open(&*files[0])?;
    assert_eq!((wav.spec().channels, wav.duration()), (2, 4800));
    for (actual, expected) in wav.samples::<f32>().zip(wet.iter().flatten()) {
        assert!((actual? - expected).abs() < 1e-6);
    }
    let files = print(&doc, &options)?;
    assert_eq!(files.len(), 1);
    let mut wave = hound::WavReader::open(&*files[0])?;
    assert_eq!((wave.spec().channels, wave.duration()), (2, 2000));
    let expected = mixed
        .as_chunks::<12>()
        .0
        .iter()
        .skip(200)
        .take(2000)
        .flat_map(|frame| &frame[..2]);
    for (sample, reference) in wave.samples::<f32>().zip(expected) {
        assert!((sample? - reference * 10f32.powf(-12. / 20.)).abs() < 1e-5);
    }
    // Identical left and right still make two channels.
    doc.tracks[0].mute = true;
    doc.tracks[1].mute = true;
    options.format = Format::MultipleMono;
    options.name = "Center".into();
    let files = print(&doc, &options)?;
    assert_eq!(files.len(), 2);
    assert_eq!(std::fs::read(&*files[0])?, std::fs::read(&*files[1])?);
    Ok(())
}
#[test]
fn stereo_commit_preserves_the_folded_mix_and_default_pairs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("Fold.brotools");
    let file = dir.path().join("Center.wav");
    tone(&file, 440.)?;
    let mut doc = Session::stems(&project, &[file])?;
    let layout = Layout::Dome;
    doc.tracks[0].routing.output = Some("Bed".into());
    doc.tracks[0].props.surround = Some(Box::new(Surround {
        at: layout.speakers()[2].position().unwrap(),
        width: 0.,
        ..Default::default()
    }));
    let mut bed = Track::auxiliary("Bed".into());
    bed.routing.wide = Some(layout);
    bed.gain = 0.5;
    bed.pan = Some(Pan {
        left: 0.,
        right: None,
        center: -3.,
    });
    bed.inserts.push(plugins::Insert::new("fold"));
    doc.tracks.push(bed);
    let mut pool = MediaPool::default();
    let reserved = Reserved::default();
    let watch = Watch::default();
    let mut options = Commit {
        tracks: [1].into(),
        up_to: None,
        range: None,
        consolidate: true,
        volume: false,
        pan: false,
        sends: true,
        groups: true,
        after_last: false,
        source: CommitSource::Inactive,
    };
    let play = |doc: &Session| -> Result<Vec<[f32; 2]>> {
        let mut player = doc.prepare(&project)?;
        player.play();
        let mut audio = vec![[0.; 2]; 4096];
        player.render(&mut audio);
        Ok(audio)
    };
    let live = play(&doc)?;
    assert!(live.iter().any(|s| s[0].abs() > 0.01));
    assert!(live.iter().all(|s| s[0] == s[1]));
    assert!(doc.can_commit_stereo(&options));
    options.range = Some(0..100);
    assert!(!doc.can_commit_stereo(&options));
    options.range = None;
    options.up_to = Some(0);
    assert!(!doc.can_commit_stereo(&options));
    options.up_to = None;
    doc.tracks[1].routing.output = Some("Other".into());
    assert!(!doc.can_commit_stereo(&options));
    doc.tracks[1].routing.output = None;
    doc.tracks[1].inserts[0].bypass = true;
    let before = doc.clone();
    assert!(
        doc.commit_stereo(&project, &mut pool, &options, &reserved, &watch)
            .is_err()
    );
    assert_eq!(doc, before);
    doc.tracks[1].inserts[0].bypass = false;
    let mut stereo = doc.clone();
    stereo.tracks[1]
        .inserts
        .extend(["width", "verb", "trim"].map(plugins::Insert::new));
    let partial = Commit {
        up_to: Some(1),
        ..options.clone()
    };
    assert!(
        stereo
            .clone()
            .commit_tracks(&project, &mut pool, &partial, &reserved, &watch)
            .is_err()
    );
    assert!(stereo.can_commit_stereo(&options));
    let mut invalid = stereo.clone();
    invalid.tracks[1].inserts.push(plugins::Insert::new("fold"));
    assert!(!invalid.can_commit_stereo(&options));
    let wet = play(&stereo)?;
    assert!(wet != live);
    let mut limited = stereo.clone();
    limited.tracks[1]
        .inserts
        .push(plugins::Insert::new("limiter"));
    let late = limited.prepare(&project)?.latency();
    assert!(late > 0);
    let reference = play(&limited)?;
    assert!(reference[late..].iter().flatten().any(|x| x.abs() > 1e-3));
    limited.commit_stereo(&project, &mut pool, &options, &reserved, &watch)?;
    let committed = play(&limited)?;
    assert_eq!(limited.prepare(&project)?.latency(), 0);
    assert!(reference[late..] == committed[..reference.len() - late]);
    let mut off = stereo.clone();
    off.tracks[1].inserts[0].bypass = true;
    assert!(off.can_commit_stereo(&options));
    let dry = play(&off)?;
    assert_ne!(dry, wet);
    let result = off.commit_stereo(&project, &mut pool, &options, &reserved, &watch)?;
    assert_eq!(result.tracks, [2].into());
    assert_eq!(play(&off)?, dry);
    let mut switched = stereo.clone();
    switched.tracks[1].inserts[0].moves.insert(
        plugins::BYPASS.into(),
        vec![
            GainPoint {
                frame: 0,
                gain: 0.,
                step: true,
            },
            GainPoint {
                frame: 1649,
                gain: 1.,
                step: true,
            },
        ]
        .into(),
    );
    assert!(switched.can_commit_stereo(&options));
    let reference = play(&switched)?;
    assert_eq!(reference[..1300], wet[..1300]);
    // The reverb retains its wet history after the fold changes.
    assert_ne!(reference[2600..], wet[2600..]);
    switched.commit_stereo(&project, &mut pool, &options, &reserved, &watch)?;
    assert_eq!(play(&switched)?, reference);
    let print = stereo.commit_stereo(&project, &mut pool, &options, &reserved, &watch)?;
    assert_eq!(print.files.len(), 1);
    assert!(play(&stereo)? == wet);
    let ordinary = doc
        .clone()
        .commit_tracks(&project, &mut pool, &options, &reserved, &watch)?;
    assert_eq!(ordinary.tracks.len(), 6);
    let made = doc.commit_stereo(&project, &mut pool, &options, &reserved, &watch)?;
    assert_eq!(made.tracks, [2].into());
    assert_eq!(made.files.len(), 1);
    assert_eq!(hound::WavReader::open(&*made.files[0])?.spec().channels, 2);
    let track = &doc.tracks[2];
    assert_eq!(track.kind(), Kind::Audio);
    assert!(
        track.inserts.is_empty() && track.routing.pair.is_none() && track.routing.wide.is_none()
    );
    assert_eq!(track.pan.unwrap().right, Some(1.));
    assert!(play(&doc)? == live);
    Ok(())
}
#[test]
fn a_surround_bus_keeps_its_channels_apart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Song.brotools");
    let files = ["Near", "Far"].map(|n| dir.path().join(format!("{n}.wav")));
    tone(&files[0], 440.)?;
    tone(&files[1], 1_000.)?;
    let mut doc = Session::stems(&path, &files)?;
    let place = |x, y, lfe| {
        let at = Position { x, y, z: 0. };
        Some(Box::new(Surround {
            at,
            lfe,
            ..Default::default()
        }))
    };
    for t in &mut doc.tracks {
        t.pan = Some(Pan {
            left: 0.,
            right: None,
            center: -3.,
        });
    }
    // One plays into the bus from behind on the left, the other is sent to the center.
    doc.tracks[0].routing.output = Some("Bed".into());
    doc.tracks[0].props.surround = place(-1., -1., 0.5);
    doc.tracks[1].routing.sends = vec![Send {
        bus: "Bed".into(),
        gain: 1.,
        surround: place(0., 1., 0.),
        ..Default::default()
    }];
    doc.tracks[1].routing.output = Some("Quiet".into());
    let mut bed = Track::auxiliary("Bed".into());
    bed.routing.wide = Some(Layout::Seven);
    bed.routing.output = Some("Room".into());
    bed.gain = 0.5;
    doc.tracks.push(bed);
    let mut quiet = Track::auxiliary("Quiet".into());
    quiet.mute = true;
    doc.tracks.push(quiet);
    doc.outputs = vec![HardwareOutput {
        name: "Room".into(),
        stereo: true,
        wide: Some(Layout::Five),
        ..Default::default()
    }];
    let mut pool = MediaPool::default();
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let mut made = 0;
    // All channels of each file, as loud as they are once it is under way.
    let mut bounce = |doc: &Session, source, stems| -> Result<Vec<Vec<f32>>> {
        made += 1;
        let options = Mixdown {
            flac: false,
            rate: None,
            sources: vec![source],
            range: Some(0..48_000),
            name: format!("Mix {made}"),
            folder: dir.path().join("out"),
            format: Format::Interleaved,
            depth: Depth::Float,
            stems,
        };
        let files = doc.bounce_mix(&path, &mut pool, &options, &reserved, &watch)?;
        let levels = |file: &NewFile| {
            let mut wav = hound::WavReader::open(&**file)?;
            let wide = usize::from(wav.spec().channels);
            let all = wav
                .samples::<f32>()
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let side = |n| all.iter().skip(n).step_by(wide).copied().collect();
            let all = (0..wide).map(side).collect::<Vec<_>>();
            Ok((0..wide).map(|n| loud(&all, n, 24_000..47_000)).collect())
        };
        files.iter().map(levels).collect()
    };
    let near = |own: &[f32], wanted: &[f32]| {
        let same = own.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(own.len() == wanted.len() && same, "{own:?} {wanted:?}");
    };
    // What arrives at the bus, in the order of a file: L R C LFE Lsr Rsr Lss Rss.
    let behind = [0., 0., 0., 0.5, 1., 0., 0., 0.];
    let center = [0., 0., 1., 0., 0., 0., 0., 0.];
    let whole = [0., 0., 1., 0.5, 1., 0., 0., 0.];
    near(&bounce(&doc, MixSource::Bus(2), false)?[0], &whole);
    let stems = bounce(&doc, MixSource::Bus(2), true)?;
    near(&stems[0], &behind);
    near(&stems[1], &center);
    // Its fader turns all of them down on the way to an output with fewer speakers, whose
    // two at the back get both pairs.
    let less = std::f32::consts::FRAC_1_SQRT_2;
    let out = [0., 0., 0.5, 0.25, 0.5 * less, 0.];
    near(&bounce(&doc, MixSource::Output(0), false)?[0], &out);
    // A normal bed is untouched until the group anchor is enabled. Rotation
    // also applies to the center speaker, while the sub stays on its own feed.
    let mut grouped = doc.clone();
    grouped.tracks[2].props.surround = Some(Box::new(Surround::bed()));
    near(
        &bounce(&grouped, MixSource::Output(0), false)?[0],
        &[0., 0., 0.5, 0.25, 0.5, 0.],
    );
    let mut turned = Surround::bed();
    turned.yaw = 180.;
    grouped.tracks[2].props.surround = Some(Box::new(turned.clone()));
    near(
        &bounce(&grouped, MixSource::Output(0), false)?[0],
        &[0., 0.5, 0., 0.25, less * 0.5, less * 0.5],
    );
    near(&bounce(&grouped, MixSource::Bus(2), false)?[0], &whole);
    // The same pose reached through the automation reader survives native re-open.
    let mut moving = Surround::bed();
    moving.keep(Axis::Yaw, 0, 0.5);
    moving.keep(Axis::Yaw, 12_000, 1.);
    grouped.tracks[2].props.surround = Some(Box::new(moving));
    let loaded: Session = serde_json::from_slice(&serde_json::to_vec(&grouped)?)?;
    near(
        &bounce(&loaded, MixSource::Output(0), false)?[0],
        &[0., 0.5, 0., 0.25, less * 0.5, less * 0.5],
    );
    // A send has its own anchor independent of the direct path.
    grouped.tracks[2].routing.output = Some("Quiet".into());
    grouped.tracks[2].routing.sends.push(Send {
        bus: "Room".into(),
        gain: 1.,
        surround: Some(Box::new(Surround::bed())),
        ..Default::default()
    });
    near(
        &bounce(&grouped, MixSource::Output(0), false)?[0],
        &[0., 0., 0.5, 0.25, 0.5, 0.],
    );
    let mut fixed = Surround::bed();
    for (layout, _) in Layout::ALL {
        for source in layout.speakers() {
            if let Some(point) = source.position() {
                assert_eq!(fixed.bed_position(fixed.at, point), point);
            }
        }
    }
    fixed.yaw = 90.;
    let high = Layout::Dome.speakers()[8].position().unwrap();
    let turned = fixed.bed_position(fixed.at, high);
    assert!((turned.x - 1.).abs() < 1e-6 && (turned.y - 1.).abs() < 1e-6 && turned.z == 1.);
    // One detector: what is loud behind turns the center down as well.
    let mut comp = plugins::Insert::new("comp");
    let set = [("threshold", -30.), ("ratio", 20.), ("knee", 0.)];
    comp.params = set.map(|(id, x)| (id.to_owned(), x)).into();
    doc.tracks[2].inserts = vec![comp];
    doc.tracks[1].routing.sends[0].gain = 0.1;
    let all = bounce(&doc, MixSource::Output(0), false)?.remove(0);
    assert!(all[4] < 0.15 && (all[2] / all[4] - 0.1 / less).abs() < 0.01);
    // Without an output of its own it is folded down into the master.
    doc.tracks[2].inserts.clear();
    doc.tracks[2].routing.output = None;
    near(
        &bounce(&doc, MixSource::Master, false)?[0],
        &[0.5 * (less * less + 0.005).sqrt(), 0.05 * less],
    );
    doc.tracks[2].mute = true;
    near(&bounce(&doc, MixSource::Master, false)?[0], &[0., 0.]);
    // What mixes channels is refused by its name.
    doc.tracks[2].inserts = vec![plugins::Insert::new("verb")];
    let told = doc.prepare(&path).err().ok_or("it was let in")?;
    assert!(told.to_string().contains("cannot play on a surround bus"));
    Ok(())
}
#[test]
fn a_surround_bus_sounds_the_same_frozen_and_committed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Song.brotools");
    let files = ["Near", "Far"].map(|n| dir.path().join(format!("{n}.wav")));
    tone(&files[0], 440.)?;
    tone(&files[1], 1_000.)?;
    let mut doc = Session::stems(&path, &files)?;
    for t in &mut doc.tracks {
        t.pan = Some(Pan {
            left: 0.,
            right: None,
            center: -3.,
        });
        t.routing.output = Some("Bed".into());
    }
    // One goes from the left to the right by its automation, and into the LFE at once.
    // The other stands in the middle.
    let point = |frame, gain, step| GainPoint { frame, gain, step };
    doc.tracks[1].props.surround = Some(Box::default());
    let mut moves = Surround::default();
    let front = vec![point(0, 1., false), point(20_000, 0., false)];
    moves.set_line(Axis::Front, front.into());
    let lfe = vec![point(0, 0., true), point(10_000, 0.5, false)];
    moves.set_line(Axis::Lfe, lfe.into());
    doc.tracks[0].props.surround = Some(Box::new(moves));
    let plug = |id: &str, set: &[(&str, f32)]| {
        let mut plug = plugins::Insert::new(id);
        let set = set.iter().map(|(id, x)| ((*id).to_owned(), *x));
        plug.params = set.collect();
        plug
    };
    let mut bed = Track::auxiliary("Bed".into());
    bed.routing.wide = Some(Layout::Seven);
    bed.routing.output = Some("Room".into());
    bed.gain_points = vec![point(0, 0.2, false), point(30_000, 1., false)].into();
    let hard = [("threshold", -30.), ("ratio", 10.)];
    bed.inserts = vec![plug("comp", &hard), plug("limiter", &[])];
    // The other one plays on, and its key is the bus.
    let mut ducked = doc.tracks[1].clone();
    ducked.name = "Ducked".into();
    ducked.routing.output = None;
    // That is after its compressor, and so not loud.
    let mut keyed = plug("comp", &[("threshold", -50.), ("ratio", 10.)]);
    keyed.key = Some("Bed".into());
    ducked.inserts = vec![keyed];
    doc.tracks.extend([bed, ducked]);
    doc.outputs = vec![HardwareOutput {
        name: "Room".into(),
        stereo: true,
        wide: Some(Layout::Seven),
        ..Default::default()
    }];
    // The master and each pair of the output, from the first frame on.
    let play = |doc: &Session| -> Result<Vec<Vec<[f32; 2]>>> {
        let mut player = doc.for_width(Some(8)).prepare(&path)?;
        player.open_outputs(1_024);
        player.play();
        let late = player.latency();
        let mut all = vec![vec![]; 5];
        for _ in 0..47 {
            let mut out = [[0.; 2]; 1_024];
            player.render(&mut out);
            all[0].extend(out);
            let heard = player.placed().filter(|p| p.1.0 < 8);
            for (to, (.., own)) in all[1..].iter_mut().zip(heard) {
                to.extend(own);
            }
        }
        all.iter_mut().for_each(|own| drop(own.drain(..late)));
        Ok(all)
    };
    let same = |a: &[Vec<[f32; 2]>], b: &[Vec<[f32; 2]>]| {
        let both = a.iter().zip(b);
        both.fold(true, |same, (a, b)| {
            same && a.iter().zip(b).all(|(a, b)| a == b)
        })
    };
    let plain = play(&doc)?;
    let loud = |own: &[[f32; 2]], side: usize| own.iter().fold(0f32, |m, x| m.max(x[side].abs()));
    assert!(loud(&plain[1][..2_000], 0) > 0.01 && loud(&plain[1][..2_000], 1) < 0.01);
    assert!(loud(&plain[2][..9_000], 1) == 0. && loud(&plain[2][10_000..], 1) > 0.01);
    let mut alone = doc.clone();
    alone.tracks[2].mute = true;
    let free = play(&alone)?;
    assert!(loud(&plain[0][9_000..], 0) < 0.5 * loud(&free[0][9_000..], 0));
    let mut pool = MediaPool::default();
    let (reserved, watch) = (Reserved::default(), Watch::default());
    // A file for each pair, and everything as it was again.
    let mut frozen = doc.clone();
    let made = frozen.freeze_tracks(&path, &mut pool, &[(2, None)], &reserved, &watch)?;
    assert_eq!(made.len(), 4);
    assert!(same(&plain, &play(&frozen)?));
    let saved = dir.path().join("Frozen.brotools");
    frozen.save_new(&saved)?;
    assert_eq!(Session::load(&saved)?, frozen);
    assert!(frozen.unfreeze_tracks(&[2].into()) && frozen == doc);
    // A track for each pair. What listened to the bus has to go first.
    doc.tracks[3].inserts.clear();
    let plain = play(&doc)?;
    let options = Commit {
        tracks: [2].into(),
        up_to: None,
        range: None,
        consolidate: false,
        volume: false,
        pan: false,
        sends: true,
        groups: true,
        after_last: false,
        source: CommitSource::HideInactive,
    };
    let made = doc.commit_tracks(&path, &mut pool, &options, &reserved, &watch)?;
    assert_eq!(made.tracks, (3..7).collect());
    assert_eq!(doc.tracks[4].name, "Bed C LFE.cm");
    assert!(same(&plain, &play(&doc)?));
    Ok(())
}
