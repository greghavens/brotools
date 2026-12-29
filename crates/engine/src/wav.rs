//! Bounded RIFF chunk traversal shared by inspection, imports and playback.
use super::Result;
use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek, SeekFrom, Write},
    path::Path,
};

type Reader = hound::WavReader<BufReader<Box<dyn Read>>>;

pub fn open(path: &Path) -> Result<Reader> {
    stream(File::open(path)?)
}

/// Give Hound a compact view of fmt and data on the original open handle.
/// Its unknown-chunk skip does not consume the padding byte after odd lengths.
/// Only the header is synthesized. Audio is streamed unchanged.
pub(super) fn stream(mut f: impl Read + Seek + 'static) -> Result<Reader> {
    let mut chunks = Chunks::new(&mut f)?;
    let mut fmt = None;
    while let Some((tag, len)) = chunks.next(&mut f)? {
        match &tag {
            b"fmt " => {
                if fmt.is_some() || !matches!(len, 16 | 18 | 40) {
                    return Err("duplicate or unsupported WAV format chunk".into());
                }
                let mut bytes = vec![0; len as usize];
                f.read_exact(&mut bytes)?;
                // Some applications pad tag 3 float32 to the size of an
                // extensible header. Only accept an all-zero extension.
                if len == 40
                    && bytes[..2] == [3, 0]
                    && bytes[14..16] == [32, 0]
                    && bytes[16..] == [0; 24]
                {
                    bytes.truncate(16);
                }
                let channels = u16::from_le_bytes(bytes[2..4].try_into()?);
                let align = u16::from_le_bytes(bytes[12..14].try_into()?);
                if channels == 0 || align == 0 || !align.is_multiple_of(channels) {
                    return Err("inconsistent WAV frame size".into());
                }
                fmt = Some(bytes);
            }
            b"data" => {
                let fmt = fmt.ok_or("missing WAV format before data")?;
                let mut header = b"RIFF".to_vec();
                header
                    .extend_from_slice(&u32::try_from(20 + fmt.len() as u64 + len)?.to_le_bytes());
                header.extend_from_slice(b"WAVEfmt ");
                header.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
                header.extend_from_slice(&fmt);
                header.extend_from_slice(b"data");
                header.extend_from_slice(&(len as u32).to_le_bytes());
                let input: Box<dyn Read> = Box::new(Cursor::new(header).chain(f.take(len)));
                return Ok(hound::WavReader::new(BufReader::new(input))?);
            }
            _ => {}
        }
    }
    Err("missing WAV data".into())
}

struct Chunks {
    pos: u64,
    end: u64,
}

impl Chunks {
    fn new(file: &mut (impl Read + Seek)) -> Result<Self> {
        let mut header = [0; 12];
        file.read_exact(&mut header)?;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
            return Err("expected RIFF WAVE".into());
        }
        let end = u64::from(u32::from_le_bytes(header[4..8].try_into()?)) + 8;
        if end > file.seek(SeekFrom::End(0))? {
            return Err("truncated RIFF".into());
        }
        Ok(Self { pos: 12, end })
    }

    fn next(&mut self, file: &mut (impl Read + Seek)) -> Result<Option<([u8; 4], u64)>> {
        if self.pos >= self.end {
            return Ok(None);
        }
        if self.pos + 8 > self.end {
            return Err("partial WAV chunk header".into());
        }
        file.seek(SeekFrom::Start(self.pos))?;
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let len = u64::from(u32::from_le_bytes(chunk[4..].try_into()?));
        if self.pos + 8 + len > self.end {
            return Err("truncated chunk".into());
        }
        self.pos += 8 + len + len % 2;
        Ok(Some((chunk[..4].try_into()?, len)))
    }
}

/// EBU Tech 3285 bext TimeReference, as a source frame count since midnight.
fn time_reference(path: &Path) -> Result<u64> {
    let mut file = File::open(path)?;
    let mut chunks = Chunks::new(&mut file)?;
    let mut reference = None;
    while let Some((tag, len)) = chunks.next(&mut file)? {
        if &tag == b"bext" {
            if reference.is_some() || len < 602 {
                return Err("duplicate or incomplete bext".into());
            }
            file.seek(SeekFrom::Current(338))?;
            let mut raw = [0; 8];
            file.read_exact(&mut raw)?;
            reference = Some(u64::from_le_bytes(raw));
        }
    }
    reference.ok_or_else(|| "missing BWF time reference".into())
}

/// Bytes that `stamp` adds to a file.
pub const STAMP: u32 = 8 + 602;

/// Give a finished WAV its time reference, the timeline frame of its first
/// sample. The audio is not touched, and the header counts the new chunk only
/// once that is on the disk.
pub fn stamp(path: &Path, frame: u64) -> Result<()> {
    let mut file = File::options().read(true).write(true).open(path)?;
    let mut chunks = Chunks::new(&mut file)?;
    while let Some((tag, _)) = chunks.next(&mut file)? {
        if &tag == b"bext" {
            return Err("the recording already has a time reference".into());
        }
    }
    let end = file.seek(SeekFrom::End(0))?;
    if end != chunks.end || !end.is_multiple_of(2) {
        return Err("unexpected data after the recording".into());
    }
    let size = u32::try_from(end - 8 + u64::from(STAMP))?;
    let mut chunk = [0; STAMP as usize];
    chunk[..4].copy_from_slice(b"bext");
    chunk[4..8].copy_from_slice(&(STAMP - 8).to_le_bytes());
    chunk[346..354].copy_from_slice(&frame.to_le_bytes());
    // Version 1 of the chunk, with an empty identifier.
    chunk[354] = 1;
    let added = file.write_all(&chunk).and_then(|()| file.sync_all());
    if let Err(e) = added {
        file.set_len(end)?;
        return Err(e.into());
    }
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&size.to_le_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// Header inspection uses the same compatibility reader as playback.
pub fn inspect(path: &Path) -> Result<(hound::WavSpec, u64)> {
    let reader = open(path)?;
    Ok((reader.spec(), u64::from(reader.duration())))
}

/// Absolute frame positions require one common clock day. Keep the original
/// unsigned value in diagnostics, including values beyond signed i64.
pub(super) fn spot_frame(path: &Path, rate: u32) -> Result<u64> {
    let frame = time_reference(path)?;
    if frame >= 86_400 * u64::from(rate) {
        return Err(format!("invalid time of day ({frame} frames at {rate} Hz)").into());
    }
    Ok(frame)
}

/// Read-only header preflight. Decoding and identity checks still run at import.
#[derive(Debug, serde::Serialize)]
pub struct WavInspection {
    pub path: std::path::PathBuf,
    pub rate: Option<u32>,
    pub channels: Option<u16>,
    pub bits: Option<u16>,
    pub encoding: Option<&'static str>,
    pub frames: Option<u64>,
    pub audio_error: Option<String>,
    pub spot_frame: Option<u64>,
    pub spot_error: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub struct WavBatch {
    pub files: Vec<WavInspection>,
    pub rates: std::collections::BTreeSet<u32>,
}

impl WavBatch {
    pub fn inspect(paths: &[std::path::PathBuf]) -> Self {
        let files: Vec<_> = paths
            .iter()
            .map(|path| {
                let mut row = WavInspection {
                    path: path.clone(),
                    rate: None,
                    channels: None,
                    bits: None,
                    encoding: None,
                    frames: None,
                    audio_error: None,
                    spot_frame: None,
                    spot_error: None,
                };
                match inspect(path) {
                    Err(e) => row.audio_error = Some(e.to_string()),
                    Ok((spec, frames)) => {
                        row.rate = Some(spec.sample_rate);
                        row.channels = Some(spec.channels);
                        row.bits = Some(spec.bits_per_sample);
                        row.encoding = Some(match spec.sample_format {
                            hound::SampleFormat::Int => "pcm",
                            hound::SampleFormat::Float => "float",
                        });
                        row.frames = Some(frames);
                        if !(1..=2).contains(&spec.channels) {
                            row.audio_error = Some("expected mono or stereo WAV".into());
                        } else if frames == 0 || spec.sample_rate == 0 {
                            row.audio_error = Some("empty audio or zero sample rate".into());
                        }
                        match spot_frame(path, spec.sample_rate) {
                            Ok(frame) => row.spot_frame = Some(frame),
                            Err(e) => row.spot_error = Some(e.to_string()),
                        }
                    }
                }
                row
            })
            .collect();
        let rates = files.iter().filter_map(|file| file.rate).collect();
        Self { files, rates }
    }

    pub fn compatible(&self, rate: Option<u32>, spot: bool) -> bool {
        self.rates.len() == 1
            && rate.is_none_or(|r| self.rates.contains(&r))
            && self
                .files
                .iter()
                .all(|row| row.audio_error.is_none() && (!spot || row.spot_frame.is_some()))
    }
}
