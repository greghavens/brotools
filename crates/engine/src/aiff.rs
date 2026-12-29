//! AIFF and AIFF-C, given to readers as the WAV that would hold the same audio.
use super::{Depth, Result};
use std::{
    io::{Cursor, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

/// The highest sample rate that is read or written.
const FASTEST: u32 = 1_920_000;

/// What the COMM chunk of an AIFF or AIFF-C file tells.
pub struct AiffFormat {
    pub rate: u32,
    pub frames: u32,
    pub bits: u16,
    pub channels: u16,
    pub little: bool,
    pub float: bool,
}

fn word(data: &[u8]) -> Result<u16> {
    Ok(u16::from_be_bytes(data[..2].try_into()?))
}
fn long(data: &[u8]) -> Result<u32> {
    Ok(u32::from_be_bytes(data[..4].try_into()?))
}

fn rate(data: &[u8]) -> Result<u32> {
    let exponent = word(data)?;
    let mantissa = u64::from_be_bytes(data[2..10].try_into()?);
    if !(16383..=16414).contains(&exponent) || mantissa >> 63 != 1 {
        return Err("invalid AIFF sample rate".into());
    }
    let shift = 16446 - exponent;
    if mantissa.trailing_zeros() < u32::from(shift) {
        return Err("fractional AIFF sample rate".into());
    }
    let hz = u32::try_from(mantissa >> shift)?;
    if hz > FASTEST {
        return Err("AIFF sample rate exceeds project limits".into());
    }
    Ok(hz)
}

impl AiffFormat {
    pub fn read(input: &mut impl Read, len: u64, compressed: bool) -> Result<Self> {
        let required = if compressed { 23 } else { 18 };
        if len < required {
            return Err("short AIFF common chunk".into());
        }
        let mut data = [0; 23];
        input.read_exact(&mut data[..required as usize])?;
        let codec = if compressed {
            if 23 + u64::from(data[22]) > len {
                return Err("truncated compression label".into());
            }
            &data[18..22]
        } else {
            b"NONE"
        };
        let bits = word(&data[6..])?;
        let channels = word(&data)?;
        let frames = long(&data[2..])?;
        let (little, float) = match codec {
            b"NONE" | b"twos" => (false, false),
            b"sowt" => (true, false),
            b"fl32" | b"FL32" if bits == 32 => (false, true),
            _ => return Err("unsupported AIFF-C codec".into()),
        };
        if !(1..=2).contains(&channels) || !matches!(bits, 8 | 16 | 24 | 32) || frames == 0 {
            return Err("expected nonempty mono or stereo AIFF in 8/16/24/32 bits".into());
        }
        Ok(Self {
            rate: rate(&data[8..])?,
            frames,
            bits,
            channels,
            little,
            float,
        })
    }
    /// The header of a WAV with this audio, up to its samples.
    fn wav(&self, bytes: u32) -> Result<Vec<u8>> {
        let align = self.channels * (self.bits / 8);
        let speed = self.rate.checked_mul(align.into());
        let speed = speed.ok_or("AIFF sample rate exceeds project limits")?;
        let whole = bytes.checked_add(36).ok_or("AIFF exceeds WAV size")?;
        let mut head = b"RIFF".to_vec();
        head.extend(whole.to_le_bytes());
        head.extend(b"WAVEfmt \x10\0\0\0");
        head.extend(if self.float { 3u16 } else { 1 }.to_le_bytes());
        head.extend(self.channels.to_le_bytes());
        head.extend(self.rate.to_le_bytes());
        head.extend(speed.to_le_bytes());
        head.extend(align.to_le_bytes());
        head.extend(self.bits.to_le_bytes());
        head.extend(b"data");
        head.extend(bytes.to_le_bytes());
        Ok(head)
    }
}

/// Ours among the chunks that belong to one application.
const OURS: &[u8; 16] = b"APPL\0\0\0\x10BroT\0\0\0\0";
/// Bytes from the size of the audio to the audio.
pub const TAIL: u32 = 12;

/// All that a recording begins with, before any audio is counted, and where
/// its number of frames stands. A time is still to be told, as is each size.
pub fn head(channels: u16, rate: u32, depth: Depth) -> Result<(Vec<u8>, u32)> {
    if !(1..=FASTEST).contains(&rate) || !(1..=2).contains(&channels) {
        return Err("expected mono or stereo and a sample rate that AIFF files are read at".into());
    }
    let float = depth == Depth::Float;
    let mut head = b"FORM\0\0\0\0AIF".to_vec();
    head.push(if float { b'C' } else { b'F' });
    if float {
        head.extend(b"FVER\0\0\0\x04\xa2\x80\x51\x40");
    }
    head.extend(OURS);
    head.extend([0; 8]);
    head.extend(b"COMM");
    head.extend(if float { 24u32 } else { 18 }.to_be_bytes());
    head.extend(channels.to_be_bytes());
    let frames = head.len() as u32;
    head.extend([0; 4]);
    head.extend((8 * depth.bytes() as u16).to_be_bytes());
    let shift = rate.leading_zeros();
    head.extend((16414 - shift as u16).to_be_bytes());
    head.extend((rate << shift).to_be_bytes());
    head.extend([0; 4]);
    if float {
        // The codec, and no name for it.
        head.extend(b"fl32\0\0");
    }
    head.extend(b"SSND\0\0\0\x08\0\0\0\0\0\0\0\0");
    let size = head.len() as u32 - 8;
    head[4..8].copy_from_slice(&size.to_be_bytes());
    Ok((head, frames))
}

/// The format of a file that still has the very head of a recording, where its
/// audio begins and how many bytes that has. A recorder can fail between its
/// sizes, or amid one of them. The smaller of the two that count audio is never
/// more than there is.
pub fn taken(file: &mut (impl Read + Seek)) -> Result<Option<(AiffFormat, u64, u64)>> {
    let mut found = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(128).read_to_end(&mut found)?;
    for depth in Depth::ALL {
        // The same place in every head of this depth.
        let (blank, at) = head(1, 1, depth)?;
        let (at, len) = (at as usize, blank.len());
        if found.len() < len {
            continue;
        }
        let Ok(rate) = rate(&found[at + 6..]) else {
            continue;
        };
        let channels = word(&found[at - 2..])?;
        let Ok((mut known, _)) = head(channels, rate, depth) else {
            continue;
        };
        let size = len - TAIL as usize;
        for part in [4..8, at..at + 4, size..size + 4] {
            known[part.clone()].copy_from_slice(&found[part]);
        }
        if known != found[..len] {
            continue;
        }
        let align = u64::from(channels) * u64::from(depth.bytes());
        let counted = u64::from(long(&found[at..])?);
        let held = u64::from(long(&found[size..])?).saturating_sub(8) / align;
        let frames = counted.min(held);
        let format = AiffFormat {
            rate,
            frames: frames as u32,
            bits: 8 * depth.bytes() as u16,
            channels,
            little: false,
            float: depth == Depth::Float,
        };
        return Ok(Some((format, len as u64, frames * align)));
    }
    Ok(None)
}

/// Give a recording its time reference. It counts only once it is all there.
pub fn stamp(mut file: &std::fs::File, frame: u64) -> Result<()> {
    if taken(&mut file)?.is_none() {
        return Err("no room for a time reference".into());
    }
    let place = ours(&mut file)?.ok_or("no room for a time reference")?;
    file.seek(SeekFrom::Start(place + 8))?;
    file.write_all(&frame.to_be_bytes())?;
    file.sync_all()?;
    file.seek(SeekFrom::Start(place + 4))?;
    file.write_all(&1u32.to_be_bytes())?;
    file.sync_all()?;
    Ok(())
}
/// Where the content of our chunk begins.
fn ours(file: &mut (impl Read + Seek)) -> Result<Option<u64>> {
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(64).read_to_end(&mut head)?;
    // An AIFF-C has its version ahead of it.
    let held = |at: &usize| head.len() >= at + 24 && head[*at..].starts_with(&OURS[..12]);
    Ok([12, 24].into_iter().find(held).map(|at| at as u64 + 8))
}
/// Source frames since midnight, if a recording was given them.
pub fn time_reference(file: &mut (impl Read + Seek)) -> Result<Option<u64>> {
    let Some(place) = ours(file)? else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(place + 4))?;
    let mut told = [0; 12];
    file.read_exact(&mut told)?;
    let frame = u64::from_be_bytes(told[4..].try_into()?);
    Ok((told[..4] == 1u32.to_be_bytes()).then_some(frame))
}

/// Whether a file begins as an AIFF does.
pub fn begins(head: &[u8; 12]) -> bool {
    &head[..4] == b"FORM" && matches!(&head[8..], b"AIFF" | b"AIFC")
}

/// Give a finished copy, named from the root, the ending of what it holds.
pub fn name_copy(root: &Path, copy: &Path) -> Result<PathBuf> {
    let mut head = Vec::new();
    let file = std::fs::File::open(root.join(copy))?;
    file.take(12).read_to_end(&mut head)?;
    let aiff = head.try_into().is_ok_and(|h| begins(&h));
    let named = copy.with_extension(if aiff { "aif" } else { "wav" });
    std::fs::rename(root.join(copy), root.join(&named))?;
    Ok(named)
}

/// Read as a WAV, byte by byte the same audio.
pub fn stream(mut file: impl Read + Seek + 'static) -> Result<Box<dyn Read>> {
    file.seek(SeekFrom::Start(0))?;
    let mut head = [0; 12];
    file.read_exact(&mut head)?;
    if !begins(&head) {
        return Err("expected FORM AIFF".into());
    }
    let whole = file.seek(SeekFrom::End(0))?;
    if let Some((format, start, bytes)) = taken(&mut file)? {
        if bytes == 0 {
            return Err("the recording is empty".into());
        }
        if start + bytes > whole {
            return Err("truncated AIFF".into());
        }
        return deliver(file, format, start, bytes);
    }
    let compressed = &head[8..] == b"AIFC";
    let end = u64::from(long(&head[4..])?) + 8;
    if end > whole {
        return Err("truncated AIFF".into());
    }
    let (mut format, mut audio) = (None, None);
    let mut pos = 12;
    while pos + 8 <= end {
        file.seek(SeekFrom::Start(pos))?;
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let len = u64::from(long(&chunk[4..])?);
        if pos + 8 + len > end {
            return Err("truncated AIFF chunk".into());
        }
        match &chunk[..4] {
            b"COMM" if format.is_none() => {
                format = Some(AiffFormat::read(&mut file, len, compressed)?);
            }
            b"SSND" if audio.is_none() && len >= 8 => {
                let mut place = [0; 8];
                file.read_exact(&mut place)?;
                let offset = u64::from(long(&place)?);
                if offset > len - 8 || long(&place[4..])? != 0 {
                    return Err("invalid SSND offset or unsupported blocking".into());
                }
                audio = Some((pos + 16 + offset, len - 8 - offset));
            }
            b"COMM" | b"SSND" => return Err("duplicate or invalid AIFF chunk".into()),
            _ => {}
        }
        pos += 8 + len + len % 2;
    }
    let format = format.ok_or("missing AIFF COMM")?;
    let (start, held) = audio.ok_or("missing AIFF SSND")?;
    let width = u64::from(format.bits / 8);
    let bytes = u64::from(format.frames) * u64::from(format.channels) * width;
    // The byte that pads a chunk is not counted in it.
    if bytes != held {
        return Err("sample count and AIFF audio extent disagree".into());
    }
    deliver(file, format, start, bytes)
}
/// So much audio of an AIFF, after the header of a WAV.
fn deliver(
    mut file: impl Read + Seek + 'static,
    format: AiffFormat,
    start: u64,
    bytes: u64,
) -> Result<Box<dyn Read>> {
    let header = format.wav(u32::try_from(bytes).map_err(|_| "AIFF exceeds WAV size")?)?;
    file.seek(SeekFrom::Start(start))?;
    let samples = Samples {
        inner: file.take(bytes),
        width: usize::from(format.bits / 8),
        little: format.little,
        held: vec![],
        at: 0,
    };
    Ok(Box::new(Cursor::new(header).chain(samples)))
}

/// Turns the samples of an AIFF into those of a WAV.
struct Samples<R> {
    inner: R,
    width: usize,
    little: bool,
    /// Whole samples, given out up to `at`.
    held: Vec<u8>,
    at: usize,
}
impl<R: Read> Read for Samples<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.at == self.held.len() {
            // A multiple of every width.
            self.held.clear();
            self.at = 0;
            let mut block = (&mut self.inner).take(12 * 4096);
            block.read_to_end(&mut self.held)?;
            if !self.held.len().is_multiple_of(self.width) {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            match self.width {
                // One byte has a sign here, and none in a WAV.
                1 => self.held.iter_mut().for_each(|b| *b ^= 0x80),
                width if !self.little => {
                    self.held.chunks_exact_mut(width).for_each(<[u8]>::reverse);
                }
                _ => {}
            }
        }
        let n = out.len().min(self.held.len() - self.at);
        out[..n].copy_from_slice(&self.held[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}
