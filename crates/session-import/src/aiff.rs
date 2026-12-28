//! Portable AIFF conversion. Read big-endian IFF lengths, honor SSND offsets,
//! preserve the full original and emit a native project with a bound WAV.
use super::*;
use brotools_engine::Location;
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom},
};

struct Format {
    rate: u32,
    frames: u32,
    bits: u16,
    channels: u16,
    little: bool,
    float: bool,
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

impl Format {
    fn read(input: &mut impl Read, len: u64, compressed: bool) -> Result<Self> {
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

    fn convert(&self, src: &mut impl Read, path: &Path, bytes: u64) -> Result<()> {
        let samples = u64::from(self.frames) * u64::from(self.channels);
        let width = usize::from(self.bits / 8);
        if samples * width as u64 != bytes || bytes > u64::from(u32::MAX) - 128 {
            return Err("sample count and AIFF audio extent disagree or exceed WAV size".into());
        }
        let spec = hound::WavSpec {
            channels: self.channels,
            sample_rate: self.rate,
            bits_per_sample: self.bits,
            sample_format: if self.float {
                hound::SampleFormat::Float
            } else {
                hound::SampleFormat::Int
            },
        };
        let mut out = hound::WavWriter::new(BufWriter::new(File::create_new(path)?), spec)?;
        let mut data = [0; 4];
        for _ in 0..samples {
            src.read_exact(&mut data[..width])?;
            if self.little {
                data[..width].reverse();
            }
            let value = i32::from_be_bytes(data) >> (32 - self.bits);
            if self.float {
                let sample = f32::from_bits(value as u32);
                if !sample.is_finite() {
                    return Err("non-finite AIFF sample".into());
                }
                out.write_sample(sample)?;
            } else {
                out.write_sample(value)?;
            }
        }
        out.finalize()?;
        Ok(())
    }
}

fn markers(r: &mut impl Read, len: u64) -> Result<Vec<Location>> {
    let mut limited = r.take(len);
    let mut n = [0; 2];
    limited.read_exact(&mut n)?;
    let mut out = Vec::new();
    for _ in 0..word(&n)? {
        let mut header = [0; 7];
        limited.read_exact(&mut header)?;
        let id = u32::from(word(&header)?);
        let start = u64::from(long(&header[2..])?);
        let size = usize::from(header[6]);
        let mut raw = vec![0; size + usize::from(size.is_multiple_of(2))];
        limited.read_exact(&mut raw)?;
        let name = std::str::from_utf8(&raw[..size]).unwrap_or_default().trim();
        out.push(Location {
            number: id,
            start,
            end: None,
            comments: String::new(),
            name: if name.is_empty() {
                format!("Marker {id}")
            } else {
                name.to_owned()
            },
        });
    }
    if limited.limit() != 0 {
        return Err("unrecognized AIFF marker tail".into());
    }
    Location::validate(&out)?;
    Ok(out)
}

pub(super) fn import(info: &Path, root: &Path) -> Result<Session> {
    let source = root.join("Source.aiff");
    let mut copy = File::create_new(&source)?;
    let length = std::io::copy(
        &mut File::open(info)?.take(u64::from(u32::MAX) + 9),
        &mut copy,
    )?;
    copy.sync_all()?;
    drop(copy);
    let mut input = BufReader::new(File::open(&source)?);
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    let compressed = &header[8..] == b"AIFC";
    if &header[..4] != b"FORM"
        || (!compressed && &header[8..] != b"AIFF")
        || u64::from(long(&header[4..])?) + 8 != length
    {
        return Err("AIFF FORM length or type mismatch".into());
    }
    let mut format = None;
    let mut payload = None;
    let mut locations = None;
    let mut ignored = std::collections::BTreeSet::new();
    let mut pos = 12;
    while pos < length {
        input.seek(SeekFrom::Start(pos))?;
        let mut chunk = [0; 8];
        input.read_exact(&mut chunk)?;
        let len = u64::from(long(&chunk[4..])?);
        pos += 8 + len + (len % 2);
        if pos > length {
            return Err("truncated AIFF chunk".into());
        }
        match &chunk[..4] {
            b"COMM" if format.is_none() => {
                format = Some(Format::read(&mut input, len, compressed)?)
            }
            b"SSND" if payload.is_none() && len >= 8 => {
                let mut spec = [0; 8];
                input.read_exact(&mut spec)?;
                let offset = u64::from(long(&spec)?);
                if offset > len - 8 || long(&spec[4..])? != 0 {
                    return Err("invalid SSND offset or unsupported blocking".into());
                }
                payload = Some((input.stream_position()? + offset, len - 8 - offset));
            }
            b"MARK" if locations.is_none() => locations = Some(markers(&mut input, len)?),
            b"MARK" | b"COMM" | b"SSND" => return Err("duplicate or invalid AIFF chunk".into()),
            id => {
                if ignored.len() < 128 {
                    ignored.insert(String::from_utf8_lossy(id).into_owned());
                }
            }
        }
    }
    let format = format.ok_or("missing AIFF COMM")?;
    let (start, bytes) = payload.ok_or("missing AIFF SSND")?;
    let wav = root.join("Audio/000001.wav");
    input.seek(SeekFrom::Start(start))?;
    format.convert(&mut input, &wav, bytes)?;
    let project = root.join("Session.brotools");
    let mut doc = Session::stems(&project, &[wav])?;
    doc.tracks[0].name = info
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    doc.locations = locations.unwrap_or_default();
    if doc
        .locations
        .iter()
        .any(|l| l.start > u64::from(format.frames))
    {
        return Err("AIFF cue outside media".into());
    }
    doc.bind_media(&project)?;
    let report = serde_json::json!({"frames":format.frames,"rate":format.rate,"channels":format.channels,"bits":format.bits,"float":format.float,"little_endian":format.little,"retained_chunks":ignored,"markers":doc.locations,
        "limitations":"Converted audio and sample markers. Source.aiff retains all source chunks. Unreadable or empty marker names use their numeric IDs. Check instrument loops, sound metadata and timecode against the original. Chunk names limited to 128 unique entries."});
    serde_json::to_writer_pretty(File::create_new(root.join("Import.json"))?, &report)?;
    Ok(doc)
}
