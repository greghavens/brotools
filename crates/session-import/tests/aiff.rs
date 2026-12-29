use brotools_engine::{Result, Session};
use brotools_session_import::convert;
use std::fs;

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut buf = id.to_vec();
    buf.extend((data.len() as u32).to_be_bytes());
    buf.extend(data);
    if data.len() % 2 == 1 {
        buf.push(0);
    }
    buf
}
fn audio(bits: u16, codec: Option<&[u8; 4]>, payload: &[u8]) -> Vec<u8> {
    let mut body = if codec.is_some() {
        b"AIFC".to_vec()
    } else {
        b"AIFF".to_vec()
    };
    body.extend(chunk(b"ANNO", b"odd"));
    let mut data = vec![0, 0, 0, 2, 0, 0, 0, 0, 0x71, 0x72];
    data.extend(payload);
    body.extend(chunk(b"SSND", &data));
    let mut fmt = vec![0, 2, 0, 0, 0, 2];
    fmt.extend(bits.to_be_bytes());
    fmt.extend([0x40, 0x0e, 0xbb, 0x80, 0, 0, 0, 0, 0, 0]);
    if let Some(tag) = codec {
        fmt.extend(tag);
        fmt.extend([0, 0]);
    }
    body.extend(chunk(b"COMM", &fmt));
    body.extend(chunk(b"MARK", &[0, 1, 0, 5, 0, 0, 0, 1, 2, b'I', b'n', 0]));
    chunk(b"FORM", &body)
}

#[test]
fn portable_aiff_variants_keep_source_cues_and_samples() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for (i, (bits, codec)) in [
        (8, None),
        (16, None),
        (24, None),
        (32, None),
        (16, Some(b"sowt")),
        (24, Some(b"twos")),
        (32, Some(b"fl32")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bytes = vec![];
        for value in [0.125f32, -0.5, 0.75, -1.] {
            let mut word = if codec == Some(b"fl32") {
                value.to_be_bytes().to_vec()
            } else {
                let v = (f64::from(value) * 2f64.powi(i32::from(bits) - 1)) as i32;
                v.to_be_bytes()[4 - usize::from(bits / 8)..].to_vec()
            };
            if codec == Some(b"sowt") {
                word.reverse();
            }
            bytes.extend(word);
        }
        let data = audio(bits, codec, &bytes);
        let input = temp.path().join(format!("Line {i}.AIFF"));
        fs::write(&input, &data)?;
        let folder = temp.path().join(format!("Ingest{i}"));
        let session = convert(&input, temp.path(), &folder)?;
        assert_eq!(fs::read(folder.join("Source.aiff"))?, data);
        assert_eq!(fs::read(&input)?, data);
        fs::remove_file(input)?;
        let moved = temp.path().join(format!("Moved{i}"));
        fs::rename(&folder, &moved)?;
        let path = moved.join(session.file_name().unwrap());
        let doc = Session::load(&path)?;
        assert_eq!(doc.sample_rate, 48000);
        assert_eq!(doc.locations[0].start, 1);
        assert_eq!(doc.locations[0].name, "In");
        assert!(doc.tracks[0].clips[0].sha256.is_some());
        let mut player = doc.prepare(&path)?;
        let mut out = [[0.; 2]; 2];
        player.play();
        player.render(&mut out);
        assert_eq!(out, [[0.125, -0.5], [0.75, -1.]]);
    }
    Ok(())
}

#[test]
fn unsupported_or_broken_aiff_leaves_no_destination() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("Reel.aifc");
    let dest = temp.path().join("Collected");
    let base = audio(16, None, &[0; 8]);
    let mut changed = vec![
        audio(16, Some(b"ulaw"), &[0; 8]),
        audio(32, Some(b"fl32"), &[255; 16]),
        audio(24, None, &[0; 8]),
    ];
    for (field, delta) in [(b"SSND", 8), (b"COMM", 25), (b"MARK", 12), (b"FORM", 4)] {
        let mut bad = base.clone();
        let pos = bad.windows(4).position(|t| t == field).unwrap() + delta;
        bad[pos] = 255;
        changed.push(bad);
    }
    for data in changed {
        fs::write(&path, &data)?;
        assert!(convert(&path, temp.path(), &dest).is_err());
        assert!(!dest.exists());
        assert_eq!(data, fs::read(&path)?);
    }
    Ok(())
}

#[test]
fn signed_odd_mono_padding_and_integer_extended_rate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut bytes = audio(8, None, &[128, 1, 127]);
    let common = bytes.windows(4).position(|f| f == b"COMM").unwrap() + 8;
    bytes[common..common + 6].copy_from_slice(&[0, 1, 0, 0, 0, 3]);
    bytes[common + 10..common + 12].copy_from_slice(&[0xac, 0x44]);
    let path = dir.path().join("Slate.aif");
    fs::write(&path, &bytes)?;
    let output = dir.path().join("out");
    let result = convert(&path, dir.path(), &output)?;
    let doc = Session::load(&result)?;
    assert_eq!(doc.sample_rate, 44100);
    let mut plan = doc.prepare(&result)?;
    plan.play();
    let mut data = [[0.; 2]; 4];
    plan.render(&mut data);
    assert_eq!(data, [[-1.; 2], [1. / 128.; 2], [127. / 128.; 2], [0.; 2]]);
    Ok(())
}

#[test]
fn a_recording_that_broke_off_opens_by_itself() -> Result<()> {
    use brotools_engine::{Container, Depth, WavTake};
    let temp = tempfile::tempdir()?;
    for depth in Depth::ALL {
        let path = temp.path().join(format!("{depth:?}.aif"));
        let out = fs::File::create(&path)?;
        let mut take = WavTake::within(Container::Aiff, out, 1, 48_000, depth)?;
        (0..40).try_for_each(|n| take.write_sample(n as f32 / 64.))?;
        take.finalize()?;
        drop(take);
        // Another program adds a marker, and this is an ordinary file again.
        let mut bytes = fs::read(&path)?;
        let marker = [0, 1, 0, 5, 0, 0, 0, 7, 2, b'I', b'n', 0];
        let marked = [&bytes[8..], &chunk(b"MARK", &marker)].concat();
        let marked = chunk(b"FORM", &marked);
        let with = temp.path().join(format!("{depth:?} with cue.aif"));
        fs::write(&with, marked)?;
        let root = temp.path().join(format!("{depth:?} with cue"));
        let doc = Session::load(&convert(&with, temp.path(), &root)?)?;
        assert_eq!(doc.tracks[0].clips[0].frames, 40);
        assert_eq!((doc.locations.len(), doc.locations[0].start), (1, 7));
        assert_eq!(doc.locations[0].name, "In");
        // More audio than any size counts, and the first size cut in two.
        bytes.extend([1; 24]);
        bytes[6] = 0xff;
        fs::write(&path, &bytes)?;
        let root = temp.path().join(format!("{depth:?}"));
        let doc = Session::load(&convert(&path, temp.path(), &root)?)?;
        assert_eq!(doc.tracks[0].clips[0].frames, 40, "{depth:?}");
        assert_eq!(fs::read(root.join("Source.aiff"))?, bytes);
    }
    Ok(())
}
