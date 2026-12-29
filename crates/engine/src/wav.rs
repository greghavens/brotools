//! Bounded RIFF chunk traversal shared by inspection, imports and playback.
use super::Result;
use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek, SeekFrom},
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

/// What a broadcast WAV says about itself (EBU Tech 3285).
pub struct Broadcast {
    /// The program that made it. None if it is not plain text.
    pub originator: Option<String>,
    /// Source frames since midnight.
    pub time_reference: u64,
    /// SMPTE 330M material number. All zero if there is none.
    pub umid: [u8; 64],
}
/// None for a WAV file without this chunk.
pub fn broadcast(path: &Path) -> Result<Option<Broadcast>> {
    let mut file = File::open(path)?;
    let mut chunks = Chunks::new(&mut file)?;
    let mut found = None;
    while let Some((tag, len)) = chunks.next(&mut file)? {
        if &tag == b"bext" {
            if found.is_some() || len < 602 {
                return Err("duplicate or incomplete bext".into());
            }
            let mut raw = [0; 412];
            file.read_exact(&mut raw)?;
            let name = &raw[256..288];
            let used = name.iter().position(|b| *b == 0).unwrap_or(name.len());
            // Files of the first version have no material number.
            let numbered = u16::from_le_bytes(raw[346..348].try_into()?) > 0;
            found = Some(Broadcast {
                originator: match std::str::from_utf8(&name[..used]) {
                    Ok(name) if name.is_ascii() => Some(name.into()),
                    _ => None,
                },
                time_reference: u64::from_le_bytes(raw[338..346].try_into()?),
                umid: match numbered {
                    true => raw[348..].try_into()?,
                    false => [0; 64],
                },
            });
        }
    }
    Ok(found)
}
fn time_reference(path: &Path) -> Result<u64> {
    let found = broadcast(path)?.ok_or("missing BWF time reference")?;
    Ok(found.time_reference)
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
