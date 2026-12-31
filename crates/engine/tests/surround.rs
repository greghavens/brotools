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
        sources: vec![MixSource::Output(0)],
        range: Some(0..48_000),
        name: "Mix".into(),
        folder: dir.path().join("out"),
        format: Format::Interleaved,
        depth: Depth::Int24,
        stems: false,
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
