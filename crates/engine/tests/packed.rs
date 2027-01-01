//! Files that are packed come in as the audio that they hold.
use brotools_engine::{
    Depth, FlacTake, Packing, Quality, Result, Watch, convert_file, inspect_wav, open_audio,
};
use std::{fs::File, io::BufWriter, path::Path};

/// Bits, the first of each byte first.
#[derive(Default)]
struct Bits(Vec<bool>);
impl Bits {
    fn put(&mut self, x: u32, count: u32) -> &mut Self {
        self.0.extend((0..count).rev().map(|n| x >> n & 1 == 1));
        self
    }
    fn bytes(&self) -> Vec<u8> {
        let all = self.0.chunks(8);
        let byte = |b: &[bool]| (0..8).fold(0, |x, n| x << 1 | u8::from(b.get(n) == Some(&true)));
        all.map(byte).collect()
    }
}
/// A frame in mono of two granules, which have nothing but the line with this number.
fn frame(line: u32) -> Vec<u8> {
    let mut side = Bits::default();
    side.put(0, 9 + 5 + 4);
    let pairs = line / 2 + 1;
    for _ in 0..2 {
        // The bits that follow below, the gain, and the first code throughout.
        side.put(pairs + 2, 12).put(pairs, 9).put(210, 8).put(0, 4);
        side.put(0, 1)
            .put(1, 5)
            .put(1, 5)
            .put(1, 5)
            .put(15, 4)
            .put(7, 3)
            .put(0, 3);
    }
    let mut lines = Bits::default();
    for _ in 0..2 {
        // Pairs of zeros, and one pair with a one ahead of a zero.
        lines
            .put((1 << (pairs - 1)) - 1, pairs - 1)
            .put(1, 2)
            .put(0, 1);
    }
    let mut out = vec![0xff, 0xfb, 0x90, 0xc0];
    out.extend(side.bytes());
    out.extend(lines.bytes());
    out.resize(417, 0);
    out
}
fn heard(path: &Path) -> Result<Vec<f32>> {
    let mut reader = open_audio(path)?;
    let bits = reader.spec().bits_per_sample;
    Ok(match bits {
        32 => reader
            .samples::<f32>()
            .collect::<std::result::Result<_, _>>()?,
        _ => {
            let all = reader.samples::<i32>();
            let all = all.map(|x| Ok(x? as f32 / (1u32 << (bits - 1)) as f32));
            all.collect::<Result<_>>()?
        }
    })
}
#[test]
fn multichannel_flac_becomes_ordered_mono_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for channels in 3..=8u16 {
        let path = dir.path().join(format!("Wide{channels}.flac"));
        let file = BufWriter::new(File::create(&path)?);
        let mut out = FlacTake::new(file, channels, 48000, Depth::Int24, "Wide")?;
        let signal = |frame: usize, ch: usize| (ch * 256 + frame % 251) as f32 / 4096.;
        for frame in 0..17001 {
            for ch in 0..usize::from(channels) {
                out.write_sample(signal(frame, ch))?;
            }
        }
        out.finalize()?;
        drop(out);
        for rate in [48000, 44100] {
            let parts = brotools_engine::convert_tracks(
                &path,
                (rate, Quality::Low),
                dir.path(),
                &Default::default(),
                (&Watch::default(), [0., 1.]),
            )?;
            assert_eq!(parts.len(), usize::from(channels));
            for (ch, part) in parts.iter().enumerate() {
                let values = heard(&part.file)?;
                assert_eq!(
                    values.len() as u64,
                    brotools_engine::frames_at(17001, 48000, rate)
                );
                assert!(part.file.ends_with(format!(
                    "Wide{channels}-ch{:02}{}.wav",
                    ch + 1,
                    if rate == 48000 { "" } else { "-02" }
                )));
                if rate == 48000 {
                    assert!(values.iter().enumerate().all(|(i, x)| *x == signal(i, ch)));
                }
            }
        }
    }
    Ok(())
}
#[test]
fn packed_files_become_the_audio_they_hold() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // What is written as FLAC comes back as it was, and a wrong bit is noticed.
    let tone = |n: usize| ((n * n % 977) as f32 / 977. - 0.5) * (n as f32 / 900.).sin();
    for (channels, depth, bits) in [(1, Depth::Int16, 16), (2, Depth::Int24, 24)] {
        let path = dir.path().join(format!("{bits}.flac"));
        let file = BufWriter::new(File::create(&path)?);
        let mut out = FlacTake::new(file, channels, 48_000, depth, "Tone")?;
        let half = (1 << (bits - 1)) as f32;
        let all = (0..10_000 * usize::from(channels)).map(|n| (tone(n) * half).round() / half);
        let all = all.collect::<Vec<_>>();
        all.iter().try_for_each(|x| out.write_sample(*x))?;
        out.finalize()?;
        drop(out);
        assert_eq!(Packing::of(&path)?, Some(Packing::Flac));
        assert!(heard(&path)? == all);
        let (rate, watch) = (44_100, Watch::default());
        let how = (rate, Quality::Low);
        let made = convert_file(
            &path,
            how,
            dir.path(),
            &Default::default(),
            (&watch, [0., 1.]),
        )?;
        assert_eq!(Packing::of(&made.file)?, None);
        assert_eq!(inspect_wav(&made.file)?.1, 9_188);
        let bytes = std::fs::read(&path)?;
        let mut padded = bytes.clone();
        padded.splice(42..42, [1, 0, 0, 0].repeat(1025));
        std::fs::write(&path, padded)?;
        assert!(heard(&path)? == all);
        let mut broken = vec![bytes.clone(), bytes.clone(), bytes.clone()];
        broken[0][bytes.len() / 2] ^= 4;
        // Another checksum of the audio, and no length or checksum where a block is gone.
        broken[1][26] ^= 1;
        broken[2][21] &= 0xf0;
        broken[2][22..42].fill(0);
        let blocks = bytes.windows(3).enumerate();
        let blocks = blocks.filter(|b| b.1 == [0xff, 0xf8, 0x70]).map(|b| b.0);
        let blocks = blocks.collect::<Vec<_>>();
        let open = broken[2].clone();
        broken[2].drain(blocks[1]..blocks[2]);
        for bytes in broken {
            std::fs::write(&path, bytes)?;
            assert!(heard(&path).is_err());
        }
        std::fs::write(&path, open)?;
        assert!(heard(&path)? == all);
    }
    // One line of an MP3 is a tone, at the place of the line.
    let path = dir.path().join("line.mp3");
    std::fs::write(&path, [frame(20), frame(20), frame(20), frame(20)].concat())?;
    let all = heard(&path)?;
    assert_eq!(
        (inspect_wav(&path)?.0.sample_rate, all.len()),
        (44_100, 4 * 1_152)
    );
    let steady = &all[1_152..3 * 1_152];
    let turns = steady.windows(2).filter(|w| w[0] * w[1] < 0.).count();
    // 20.5 of 576 parts of 22,050 Hz, with two turns for each wave.
    assert!((80..=84).contains(&turns), "{turns}");
    let mut free = frame(20);
    free[2] = 0;
    free.truncate(400);
    let mut misleading = free.repeat(5);
    for offset in [200, 600] {
        misleading[offset..offset + 4].copy_from_slice(&free[..4]);
    }
    std::fs::write(&path, misleading)?;
    assert_eq!(heard(&path)?.len(), 5 * 1152);
    // A first frame that tells of the others, by a program that is known or not, and a last
    // one that is cut off.
    for (maker, long) in [(b"LAME", 4 * 1_152 - 576 - 1_000), (b"Odd ", 4 * 1_152)] {
        let mut first = frame(20);
        first[21..].fill(0);
        first[21..25].copy_from_slice(b"Info");
        first[29..33].copy_from_slice(maker);
        first[50..53].copy_from_slice(&[0x24, 0x03, 0xe8]);

        let all = [first, frame(20), frame(20), frame(20), frame(20)];
        std::fs::write(&path, all.concat())?;
        assert_eq!(heard(&path)?.len(), long);
        for bytes in [4, 300] {
            let mut truncated = all.concat();
            truncated.extend_from_slice(&frame(20)[..bytes]);
            std::fs::write(&path, truncated)?;
            assert!(heard(&path).is_err());
        }
    }
    Ok(())
}
