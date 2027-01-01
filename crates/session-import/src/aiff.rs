//! Portable AIFF conversion. Read big-endian IFF lengths, honor SSND offsets,
//! preserve the full original and emit a native project with a bound WAV.
use super::*;
use brotools_engine::{AiffFormat, Location, aiff_take};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom},
};

fn word(data: &[u8]) -> Result<u16> {
    Ok(u16::from_be_bytes(data[..2].try_into()?))
}
fn long(data: &[u8]) -> Result<u32> {
    Ok(u32::from_be_bytes(data[..4].try_into()?))
}

fn convert(format: &AiffFormat, src: &mut impl Read, path: &Path, bytes: u64) -> Result<()> {
    let samples = u64::from(format.frames) * u64::from(format.channels);
    let width = usize::from(format.bits / 8);
    if samples * width as u64 != bytes || bytes > u64::from(u32::MAX) - 128 {
        return Err("sample count and AIFF audio extent disagree or exceed WAV size".into());
    }
    let spec = hound::WavSpec {
        channels: format.channels,
        sample_rate: format.rate,
        bits_per_sample: format.bits,
        sample_format: if format.float {
            hound::SampleFormat::Float
        } else {
            hound::SampleFormat::Int
        },
    };
    let mut out = hound::WavWriter::new(BufWriter::new(File::create_new(path)?), spec)?;
    let mut data = [0; 4];
    for _ in 0..samples {
        src.read_exact(&mut data[..width])?;
        if format.little {
            data[..width].reverse();
        }
        let value = i32::from_be_bytes(data) >> (32 - format.bits);
        if format.float {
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
            general: Default::default(),
        });
    }
    if limited.limit() != 0 {
        return Err("unrecognized AIFF marker tail".into());
    }
    Location::validate(&out)?;
    Ok(out)
}

/// What a file holds, with its audio by place and length.
struct Parts {
    format: AiffFormat,
    start: u64,
    bytes: u64,
    locations: Vec<Location>,
    ignored: std::collections::BTreeSet<String>,
}

/// By the letter of the standard, every size being right.
fn read(input: &mut (impl Read + Seek), length: u64) -> Result<Parts> {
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
            b"COMM" if format.is_none() => format = Some(AiffFormat::read(input, len, compressed)?),
            b"SSND" if payload.is_none() && len >= 8 => {
                let mut spec = [0; 8];
                input.read_exact(&mut spec)?;
                let offset = u64::from(long(&spec)?);
                if offset > len - 8 || long(&spec[4..])? != 0 {
                    return Err("invalid SSND offset or unsupported blocking".into());
                }
                payload = Some((input.stream_position()? + offset, len - 8 - offset));
            }
            b"MARK" if locations.is_none() => locations = Some(markers(input, len)?),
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
    let align = u64::from(format.channels) * u64::from(format.bits / 8);
    if u64::from(format.frames) * align != bytes {
        return Err("sample count and AIFF audio extent disagree".into());
    }
    Ok(Parts {
        format,
        start,
        bytes,
        locations: locations.unwrap_or_default(),
        ignored,
    })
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
    let parts = match read(&mut input, length) {
        Ok(parts) => parts,
        // The sizes of a recording that broke off can disagree.
        Err(e) => match aiff_take(&mut input)? {
            Some((format, start, bytes)) if bytes > 0 && start + bytes <= length => Parts {
                format,
                start,
                bytes,
                locations: vec![],
                ignored: Default::default(),
            },
            _ => return Err(e),
        },
    };
    let Parts {
        format,
        start,
        bytes,
        locations,
        ignored,
    } = parts;
    let wav = root.join("Audio/000001.wav");
    input.seek(SeekFrom::Start(start))?;
    convert(&format, &mut input, &wav, bytes)?;
    let project = root.join("Session.brotools");
    let mut doc = Session::stems(&project, &[wav])?;
    doc.tracks[0].name = info
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    doc.locations = locations;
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
