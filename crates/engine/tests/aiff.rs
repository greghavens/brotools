//! AIFF files are media like any other.
use brotools_engine::{
    Container, Depth, Result, Session, WavTake, broadcast, inspect_wav, stamp, time_reference,
};
use std::{fs, path::Path};

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut buf = [&id[..], &(data.len() as u32).to_be_bytes(), data].concat();
    buf.resize(buf.len().next_multiple_of(2), 0);
    buf
}
/// The audio comes ahead of its format, as the standard allows, and `gap`
/// bytes into its chunk.
fn file(codec: Option<&[u8; 4]>, bits: u16, channels: u16, gap: u32, audio: &[u8]) -> Vec<u8> {
    let frames = audio.len() / usize::from(channels * bits / 8);
    let mut body = codec.map_or(b"AIFF", |_| b"AIFC").to_vec();
    body.extend(chunk(b"ANNO", b"odd"));
    let mut data = [gap.to_be_bytes(), [0; 4]].concat();
    data.resize(8 + gap as usize, 0x55);
    data.extend(audio);
    body.extend(chunk(b"SSND", &data));
    let mut form = channels.to_be_bytes().to_vec();
    form.extend((frames as u32).to_be_bytes());
    form.extend(bits.to_be_bytes());
    form.extend([0x40, 0x0e, 0xbb, 0x80, 0, 0, 0, 0, 0, 0]);
    if let Some(codec) = codec {
        form.extend(codec);
        form.extend([0, 0]);
    }
    body.extend(chunk(b"COMM", &form));
    chunk(b"FORM", &body)
}
/// Every sample differs from its neighbors, and none is out of range.
fn sample(n: usize) -> f32 {
    ((n * 37 % 255) as f32 - 127.) / 128.
}
const KINDS: [(u16, Option<&[u8; 4]>); 8] = [
    (8, None),
    (16, None),
    (24, None),
    (32, None),
    (16, Some(b"sowt")),
    (24, Some(b"twos")),
    (32, Some(b"fl32")),
    (32, Some(b"FL32")),
];

#[test]
fn a_session_plays_every_kind_as_it_is() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // More than is read at once, and not a multiple of it.
    let frames = 30_011;
    for (n, (bits, codec)) in KINDS.into_iter().enumerate() {
        for channels in [1, 2] {
            let float = codec.is_some_and(|c| c.eq_ignore_ascii_case(b"fl32"));
            let bytes = |n: usize| {
                let x = sample(n);
                let whole = (f64::from(x) * 2f64.powi(i32::from(bits) - 1)) as i32;
                let mut all = if float {
                    x.to_be_bytes()
                } else {
                    whole.to_be_bytes()
                }
                .to_vec();
                all.drain(..if float { 0 } else { 4 - usize::from(bits / 8) });
                if codec == Some(b"sowt") {
                    all.reverse();
                }
                all
            };
            let count = frames * usize::from(channels);
            let audio = (0..count).flat_map(bytes).collect::<Vec<_>>();
            let path = dir.path().join(format!("Take {n} {channels}.aif"));
            let whole = file(codec, bits, channels, 6, &audio);
            fs::write(&path, &whole)?;
            let (spec, long) = inspect_wav(&path)?;
            assert_eq!((spec.sample_rate, long), (48000, frames as u64));
            assert_eq!((spec.channels, spec.bits_per_sample), (channels, bits));
            assert!(broadcast(&path)?.is_none());

            let project = dir.path().join(format!("{n} {channels}.brotools"));
            let mut doc = Session::stems(&project, std::slice::from_ref(&path))?;
            // Once with its identity, and once without.
            for bound in [false, true] {
                if bound {
                    doc.bind_media(&project)?;
                }
                assert!(doc.tracks[0].clips[0].media.extension().unwrap() == "aif");
                let mut player = doc.prepare(&project)?;
                player.play();
                let mut heard = vec![[0.; 2]; frames];
                player.render(&mut heard);
                for (n, frame) in heard.iter().enumerate() {
                    let wanted = match channels {
                        1 => [sample(n); 2],
                        _ => [sample(2 * n), sample(2 * n + 1)],
                    };
                    assert_eq!(*frame, wanted, "{bits} {codec:?} {channels} {n}");
                }
            }
            // Nothing was written to it.
            assert_eq!(fs::read(&path)?, whole);
        }
    }
    Ok(())
}

#[test]
fn it_is_found_again_and_collected_under_its_own_ending() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (home, moved) = (dir.path().join("Home"), dir.path().join("Moved"));
    fs::create_dir(&home)?;
    fs::create_dir(&moved)?;
    let path = home.join("Horn.aiff");
    let whole = file(None, 16, 1, 0, &[1, 2, 3, 4]);
    fs::write(&path, &whole)?;
    let project = home.join("Song.brotools");
    let mut doc = Session::stems(&project, std::slice::from_ref(&path))?;
    doc.bind_media(&project)?;
    // Moved and renamed, it is known by what it holds.
    fs::rename(&path, moved.join("Other.AIF"))?;
    let to = dir.path().join("Collected");
    assert!(doc.collect_media(&project, &to, None).is_err());
    let made = doc.collect_media(&project, &to, Some(&moved))?;
    let copy = Session::load(&made)?;
    let media = &copy.tracks[0].clips[0].media;
    assert_eq!(media, std::path::Path::new("Audio/000001.aif"));
    assert_eq!(fs::read(to.join(media))?, whole);
    copy.prepare(&made)?;
    Ok(())
}

#[test]
fn a_broken_one_is_refused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Broken.aiff");
    let good = file(None, 16, 2, 0, &[1; 400]);
    fs::write(&path, &good)?;
    assert_eq!(inspect_wav(&path)?.1, 100);
    // Wherever it ends too early, it says so.
    for end in 0..good.len() {
        fs::write(&path, &good[..end])?;
        assert!(inspect_wav(&path).is_err(), "{end}");
    }
    let at = |id: &[u8; 4]| good.windows(4).position(|w| w == id).unwrap() + 8;
    // More frames than there are, fewer, an offset beyond the audio, blocks.
    for (place, value) in [
        (at(b"COMM") + 2, 1u8),
        (at(b"COMM") + 5, 99),
        (at(b"SSND") + 2, 1),
        (at(b"SSND") + 7, 1),
    ] {
        let mut bad = good.clone();
        bad[place] = value;
        fs::write(&path, &bad)?;
        assert!(inspect_wav(&path).is_err(), "{place}");
    }
    let compressed = file(Some(b"ulaw"), 16, 1, 0, &[0; 8]);
    fs::write(&path, compressed)?;
    assert!(inspect_wav(&path).is_err());
    Ok(())
}

/// Two of these in every frame.
const SENT: [f32; 14] = [
    0., 0.5, -1., 0.25, -0.125, 0.75, 0.5, -0.5, 0.25, 0.125, -0.25, 0., 0.5, -0.75,
];
fn heard(path: &Path) -> Result<Vec<f32>> {
    let mut wav = brotools_engine::open_audio(path)?;
    let spec = wav.spec();
    let full = (1u64 << (spec.bits_per_sample - 1)) as f32;
    Ok(match spec.sample_format {
        hound::SampleFormat::Float => wav.samples::<f32>().collect::<hound::Result<_>>()?,
        hound::SampleFormat::Int => {
            let read = wav.samples::<i32>().map(|x| Ok(x? as f32 / full));
            read.collect::<hound::Result<_>>()?
        }
    })
}

#[test]
fn a_recording_is_an_aiff_at_each_bit_depth_and_can_be_timed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (depth, channels) in Depth::ALL.into_iter().flat_map(|d| [(d, 1), (d, 2)]) {
        let path = dir.path().join(format!("{depth:?}{channels}.aif"));
        let out = fs::File::create(&path)?;
        let mut take = WavTake::within(Container::Aiff, out, channels, 44_100, depth)?;
        // The checkpoint after an odd number of bytes must leave no trace.
        for (i, x) in SENT[..12 + usize::from(channels)].iter().enumerate() {
            take.write_sample(*x)?;
            if i % 2 == 1 {
                take.flush()?;
            }
        }
        take.finalize()?;
        drop(take);
        let sent = &SENT[..12 + usize::from(channels)];
        assert_eq!(heard(&path)?, sent, "{depth:?} {channels}");
        let plain = fs::read(&path)?;
        let size = u32::from_be_bytes(plain[4..8].try_into()?);
        assert_eq!(size as usize + 8, plain.len());
        assert_eq!(
            &plain[8..12],
            if depth == Depth::Float {
                b"AIFC"
            } else {
                b"AIFF"
            }
        );
        assert_eq!(time_reference(&path)?, None);
        // Cut short, it is no recording any more.
        let cut = dir.path().join("cut.aif");
        fs::write(&cut, &plain[..plain.len() - 2])?;
        assert!(inspect_wav(&cut).is_err());

        let file = fs::File::options().read(true).write(true).open(&path)?;
        stamp(&file, 4_147_199_999)?;
        assert_eq!(time_reference(&path)?, Some(4_147_199_999));
        // Now it is read like the AIFF of any other program.
        assert_eq!(heard(&path)?, sent);
        let timed = fs::read(&path)?;
        assert_eq!(timed.len(), plain.len());
        assert!(stamp(&file, 5).is_err());
        assert_eq!(fs::read(&path)?, timed);
        // Wherever writing it stops, no wrong time shows.
        let from = plain.iter().zip(&timed).position(|(a, b)| a != b).unwrap() - 3;
        for end in 0..8 {
            let mut part = plain.clone();
            part[from + 4..][..end].copy_from_slice(&timed[from + 4..][..end]);
            fs::write(&cut, &part)?;
            assert_eq!(time_reference(&cut)?, None);
            assert_eq!(heard(&cut)?, sent);
        }
    }
    Ok(())
}

#[test]
fn a_recorder_that_fails_amid_a_size_leaves_an_aiff_that_opens() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("take.aif");
    for depth in Depth::ALL {
        // From a size that ends in high bytes to one that carries over.
        let align = 2 * depth.bytes();
        let (few, many) = (65_400 / align, 65_400 / align + 40);
        let write = |frames: u32| -> Result<Vec<u8>> {
            let out = fs::File::create(&path)?;
            let mut take = WavTake::within(Container::Aiff, out, 2, 48_000, depth)?;
            (0..2 * frames).try_for_each(|n| take.write_sample((n % 64) as f32 / 64.))?;
            take.finalize()?;
            Ok(fs::read(&path)?)
        };
        let (before, after) = (write(few)?, write(many)?);
        let head = after.len() - (many * align) as usize;
        let sizes = (0..head).filter(|&at| before[at] != after[at]);
        let sizes = sizes.map(|at| at + 1).collect::<Vec<_>>();
        assert!(sizes.len() >= 6);
        for end in [&[0][..], &sizes].concat() {
            let mut part = after.clone();
            part[end..head].copy_from_slice(&before[end..head]);
            fs::write(&path, &part)?;
            let frames = inspect_wav(&path)?.1;
            assert!(
                (few.into()..=many.into()).contains(&frames),
                "{depth:?} {end}: {frames}"
            );
        }
    }
    Ok(())
}

#[test]
fn only_what_can_be_read_again_is_written() -> Result<()> {
    for (channels, rate, good) in [
        (1, 1_920_000, true),
        (2, 8_000, true),
        (3, 48_000, false),
        (0, 48_000, false),
        (1, 1_920_001, false),
        (1, 0, false),
    ] {
        let file = tempfile::NamedTempFile::new()?;
        let take = WavTake::within(
            Container::Aiff,
            file.reopen()?,
            channels,
            rate,
            Depth::Int16,
        );
        assert_eq!(take.is_ok(), good, "{channels} {rate}");
        if let Ok(mut take) = take {
            (0..channels).try_for_each(|_| take.write_sample(0.5))?;
            take.finalize()?;
            assert_eq!(inspect_wav(file.path())?.0.sample_rate, rate);
        }
    }
    Ok(())
}
