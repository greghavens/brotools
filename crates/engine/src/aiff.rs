//! AIFF and AIFF-C, given to readers as the WAV that would hold the same audio.
use super::Result;
use std::{
    io::{Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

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
    if hz > 1_920_000 {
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
    let compressed = &head[8..] == b"AIFC";
    let end = u64::from(long(&head[4..])?) + 8;
    if end > file.seek(SeekFrom::End(0))? {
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
    let width = usize::from(format.bits / 8);
    let bytes = u64::from(format.frames) * u64::from(format.channels) * width as u64;
    // The byte that pads a chunk is not counted in it.
    if bytes != held {
        return Err("sample count and AIFF audio extent disagree".into());
    }
    let header = format.wav(u32::try_from(bytes).map_err(|_| "AIFF exceeds WAV size")?)?;
    file.seek(SeekFrom::Start(start))?;
    let samples = Samples {
        inner: file.take(bytes),
        width,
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
