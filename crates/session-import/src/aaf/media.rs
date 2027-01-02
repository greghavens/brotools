//! Materialize AAF audio into a project-owned directory without following locator paths.
use super::storage::{Container, Object};
use brotools_engine::{Result, inspect_wav};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub(super) struct Asset {
    pub path: PathBuf,
    pub frames: u64,
    pub channels: u16,
    pub bits: u16,
    pub linked_name: Option<String>,
    pub mob: String,
    pub mob_id_le: [u8; 32],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physical_track: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_wave: Option<PathBuf>,
}

fn linked(
    file: &mut Container,
    desc: &Object,
    root: &Path,
    origins: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<PathBuf> {
    let mut names = BTreeMap::<String, BTreeSet<String>>::new();
    for path in desc.children(file, 0x2f01)? {
        let loc = Object::read(file, path)?;
        if loc.kind != 0x32 {
            continue;
        }
        let url = loc.name(0x4001)?;
        let name = url.rsplit(['/', '\\']).next().unwrap_or_default();
        let name = percent_encoding::percent_decode_str(name).decode_utf8()?;
        let lower = name.to_lowercase();
        let expected = if desc.kind == 0x26 {
            [".aif", ".aiff", ".aifc"]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
        } else {
            lower.ends_with(".wav")
        };
        if name.contains(['/', '\\', ':', '\0']) || !expected {
            return Err("AAF locator does not match its audio descriptor".into());
        }
        names.entry(name.to_lowercase()).or_default().insert(url);
    }
    let mut matches = Vec::new();
    let listing = fs::read_dir(root)
        .map_err(|e| crate::Trouble::Audio(format!("{}: {e}", root.display())))?;
    for item in listing {
        let item = item.map_err(|e| crate::source_error(root, e))?;
        if item
            .file_type()
            .map_err(|e| crate::source_error(root, e))?
            .is_file()
            && let Some(name) = item.file_name().to_str()
            && names.contains_key(&name.to_lowercase())
        {
            matches.push(item.path());
        }
    }
    if matches.len() != 1 {
        return Err(crate::Trouble::Audio(format!(
            "missing or ambiguous linked audio in {} for {names:?}",
            root.display()
        ))
        .into());
    }
    let selected = matches.remove(0);
    let key = selected
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid linked audio name")?
        .to_lowercase();
    let aliases = names.remove(&key).ok_or("missing AAF locator")?;
    // All mobs resolving to this local file must share at least one origin.
    let common = origins
        .entry(key.clone())
        .or_insert_with(|| aliases.clone());
    common.retain(|url| aliases.contains(url));
    if common.is_empty() {
        return Err(format!("ambiguous original AAF locators for {key}").into());
    }
    Ok(selected)
}

// AIFCDescriptor Summary contains FORM, its type and the COMM chunk.
// Compare against the original bytes, including codec and byte order. AIFC
// can carry a version chunk before COMM, so they need not be contiguous.
fn matches_aiff(summary: &[u8], path: &Path) -> Result<bool> {
    let mut file = File::open(path)?;
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if !summary.starts_with(&header)
        || &header[..4] != b"FORM"
        || !matches!(&header[8..], b"AIFF" | b"AIFC")
    {
        return Ok(false);
    }
    let end = u64::from(u32::from_be_bytes(header[4..8].try_into()?)) + 8;
    if end != file.metadata()?.len() {
        return Ok(false);
    }
    let mut pos = 12;
    let mut found = false;
    while pos + 8 <= end {
        file.seek(SeekFrom::Start(pos))?;
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let len = u64::from(u32::from_be_bytes(chunk[4..].try_into()?));
        pos += 8 + len + len % 2;
        if pos > end {
            return Ok(false);
        }
        if &chunk[..4] == b"COMM" {
            if found || summary.len() as u64 != 20 + len || summary[12..20] != chunk {
                return Ok(false);
            }
            // Bounded by the AAF property's 16-bit size.
            let mut comm = vec![0; summary.len() - 20];
            file.read_exact(&mut comm)?;
            if comm != summary[20..] {
                return Ok(false);
            }
            found = true;
        }
    }
    Ok(found && pos == end)
}

// A WAVE descriptor stores the RIFF header and fmt chunk in its Summary.
// The RIFF size may describe the full file, not the summary length.
fn matches_summary(summary: &[u8], spec: hound::WavSpec) -> Result<bool> {
    if summary.len() < 36 || &summary[..4] != b"RIFF" || &summary[8..16] != b"WAVEfmt " {
        return Err("expected a RIFF fmt summary in the AAF WAVE descriptor".into());
    }
    let size = u32::from_le_bytes(summary[16..20].try_into()?) as usize;
    if size < 16 || size > summary.len() - 20 {
        return Err("invalid AAF WAVE format length".into());
    }
    let mut format = u16::from_le_bytes(summary[20..22].try_into()?);
    if format == 0xfffe && size >= 40 {
        format = u16::from_le_bytes(summary[44..46].try_into()?);
    }
    let expected = match spec.sample_format {
        hound::SampleFormat::Int => 1,
        hound::SampleFormat::Float => 3,
    };
    Ok(format == expected
        && summary[22..24] == spec.channels.to_le_bytes()
        && summary[24..28] == spec.sample_rate.to_le_bytes()
        && summary[34..36] == spec.bits_per_sample.to_le_bytes())
}

struct Pcm {
    channels: u16,
    bits: u16,
    block: u16,
    byte_rate: u32,
}

fn pcm_format(desc: &Object, hz: u32) -> Result<Pcm> {
    let channels = u16::try_from(desc.number(0x3d07)?)?;
    let bits = u16::try_from(desc.number(0x3d01)?)?;
    let block = u16::from_le_bytes(desc.field(0x3d0a)?.try_into()?);
    let byte_rate = desc.number(0x3d09)?;
    if !(1..=2).contains(&channels)
        || !matches!(bits, 16 | 24 | 32)
        || block != channels * (bits / 8)
        || desc.rate(0x3d03)? != hz
        || desc.has(0x3d06)
        || hz.checked_mul(block.into()) != Some(byte_rate)
    {
        return Err("AAF PCM descriptor requires uncompressed 16/24/32-bit mono/stereo samples with matching block alignment and byte rate".into());
    }
    Ok(Pcm {
        channels,
        bits,
        block,
        byte_rate,
    })
}

fn pcm_header(out: &mut File, desc: &Object, hz: u32, bytes: u64, pcm: &Pcm) -> Result<()> {
    let Pcm {
        channels,
        bits,
        block,
        byte_rate,
    } = *pcm;
    if desc.frames(0x3002)?.checked_mul(u64::from(block)) != Some(bytes) {
        return Err("embedded media length differs from the PCM descriptor".into());
    }
    let length = u32::try_from(bytes)?;
    let riff = length
        .checked_add(36 + length % 2)
        .ok_or("embedded audio exceeds RIFF")?;
    out.write_all(b"RIFF")?;
    out.write_all(&riff.to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&channels.to_le_bytes())?;
    out.write_all(&hz.to_le_bytes())?;
    out.write_all(&byte_rate.to_le_bytes())?;
    out.write_all(&block.to_le_bytes())?;
    out.write_all(&bits.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&length.to_le_bytes())?;
    Ok(())
}

// EBU Tech 3285, Appendix A. Require one format before one data chunk.
// Traverse the entire RIFF, including metadata after the samples. Other
// chunks may describe additional audio, a playlist or channel assignments.
fn stereo_data(
    input: &mut (impl Read + Seek),
    size: u64,
    bytes: u32,
    frames: u64,
) -> Result<[u8; 40]> {
    let mut head = [0; 12];
    if size < 12 {
        return Err("short AAF MultipleDescriptor WAVE".into());
    }
    input.read_exact(&mut head)?;
    let declared = u64::from(u32::from_le_bytes(head[4..8].try_into()?)) + 8;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" || declared != size {
        return Err("invalid AAF MultipleDescriptor RIFF size or type".into());
    }
    let (mut fmt, mut audio) = (None, None);
    let (mut fact, mut bext, mut info) = (false, false, false);
    let mut pos = 12;
    for _ in 0..4096 {
        if pos == size {
            break;
        }
        if size - pos < 8 {
            return Err("partial AAF MultipleDescriptor WAVE chunk".into());
        }
        input.seek(SeekFrom::Start(pos))?;
        let mut chunk = [0; 8];
        input.read_exact(&mut chunk)?;
        let len = u64::from(u32::from_le_bytes(chunk[4..].try_into()?));
        let start = pos + 8;
        pos = start + len + len % 2;
        if pos > size {
            return Err("truncated AAF MultipleDescriptor WAVE chunk or pad".into());
        }
        match &chunk[..4] {
            b"fmt " if fmt.is_none() && len == 40 => {
                let mut header = [0; 40];
                input.read_exact(&mut header)?;
                fmt = Some(header);
            }
            b"data" if fmt.is_some() && audio.is_none() && len == u64::from(bytes) => {
                audio = Some(start)
            }
            b"JUNK" | b"PAD " => {}
            b"bext" if !bext && len >= 602 => bext = true,
            b"fact" if !fact && len == 4 => {
                let mut count = [0; 4];
                input.read_exact(&mut count)?;
                if u64::from(u32::from_le_bytes(count)) != frames {
                    return Err("AAF MultipleDescriptor WAVE fact length mismatch".into());
                }
                fact = true;
            }
            b"LIST" if !info && len >= 4 => {
                info = true;
                let mut kind = [0; 4];
                input.read_exact(&mut kind)?;
                if &kind != b"INFO" {
                    return Err("unsupported AAF MultipleDescriptor WAVE list".into());
                }
            }
            _ => return Err("unexpected or duplicate AAF MultipleDescriptor WAVE chunk".into()),
        }
        if len % 2 != 0 {
            input.seek(SeekFrom::Start(pos - 1))?;
            let mut pad = [0];
            input.read_exact(&mut pad)?;
            if pad != [0] {
                return Err("invalid AAF MultipleDescriptor WAVE padding".into());
            }
        }
    }
    if pos != size {
        return Err("too many AAF MultipleDescriptor WAVE chunks".into());
    }
    input.seek(SeekFrom::Start(
        audio.ok_or("missing AAF MultipleDescriptor WAVE data")?,
    ))?;
    fmt.ok_or_else(|| "missing AAF MultipleDescriptor WAVE format".into())
}

// AS-01 §§7.6, 7.8 map the SourceMob physical tracks to stereo sides.
// WAVEFORMATEXTENSIBLE mask 3 fixes interleaving to front left, front right.
fn stereo_channel(
    input: impl Read + Seek,
    size: u64,
    out: &mut File,
    desc: &Object,
    hz: u32,
    pcm: &Pcm,
    track: u32,
) -> Result<()> {
    let frames = desc.frames(0x3002)?;
    let block = pcm.block * 2;
    let bytes = u32::try_from(
        frames
            .checked_mul(u64::from(block))
            .ok_or("AAF stereo length overflow")?,
    )?;
    let rate = hz
        .checked_mul(block.into())
        .ok_or("invalid AAF stereo byte rate")?;
    let mut input = io::BufReader::new(input);
    let header = stereo_data(&mut input, size, bytes, frames)?;
    const PCM_GUID: [u8; 16] = [1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
    if header[..2] != 0xfffeu16.to_le_bytes()
        || header[2..4] != 2u16.to_le_bytes()
        || header[4..8] != hz.to_le_bytes()
        || header[8..12] != rate.to_le_bytes()
        || header[12..14] != block.to_le_bytes()
        || header[14..16] != pcm.bits.to_le_bytes()
        || header[16..18] != 22u16.to_le_bytes()
        || header[18..20] != pcm.bits.to_le_bytes()
        || header[20..24] != 3u32.to_le_bytes()
        || header[24..] != PCM_GUID
    {
        return Err(
            "AAF MultipleDescriptor requires explicit left/right extensible PCM WAVE".into(),
        );
    }
    let mono_bytes = u64::from(bytes / 2);
    pcm_header(out, desc, hz, mono_bytes, pcm)?;
    let width = usize::from(pcm.block);
    let side = match track {
        1 => 0,
        2 => width,
        _ => return Err("invalid AAF stereo physical track".into()),
    };
    let mut out = io::BufWriter::new(out);
    let mut frame = [0; 8];
    for _ in 0..frames {
        input.read_exact(&mut frame[..2 * width])?;
        out.write_all(&frame[side..side + width])?;
    }
    if mono_bytes % 2 != 0 {
        out.write_all(&[0])?;
    }
    out.flush()?;
    Ok(())
}

enum MonoSource {
    Linked(PathBuf),
    Shared(u32),
}

fn validate_audio(
    desc: &Object,
    hz: u32,
    path: &Path,
    linked_name: Option<&str>,
    pcm: Option<&Pcm>,
) -> Result<(hound::WavSpec, u64)> {
    if desc.kind == 0x26 && !matches_aiff(desc.field(0x3101)?, path)? {
        let why = format!("AAF audio does not match its AIFF descriptor: {linked_name:?}");
        return Err(if linked_name.is_some() {
            crate::Trouble::Audio(why).into()
        } else {
            why.into()
        });
    }
    // The engine also decodes AIFF and packed formats. Matching sample
    // properties alone cannot verify a linked WAV or PCM file.
    if desc.kind != 0x26
        && let Some(name) = linked_name
    {
        let mut header = [0; 12];
        let mut input = File::open(path).map_err(|e| crate::source_error(path, e))?;
        input
            .read_exact(&mut header)
            .map_err(|e| crate::source_error(path, e))?;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
            return Err(crate::Trouble::Audio(format!(
                "expected RIFF/WAVE for linked AAF audio descriptor: {name}"
            ))
            .into());
        }
    }
    let (spec, frames) = inspect_wav(path)?;
    if spec.sample_rate != hz
        || frames != desc.frames(0x3002)?
        || (desc.kind == 0x2c && !matches_summary(desc.field(0x3801)?, spec)?)
        || pcm.is_some_and(|format| {
            spec.sample_format != hound::SampleFormat::Int
                || spec.channels != format.channels
                || spec.bits_per_sample != format.bits
        })
    {
        let why = format!("AAF media does not match its descriptor: {linked_name:?}");
        return Err(if linked_name.is_some() {
            crate::Trouble::Audio(why).into()
        } else {
            why.into()
        });
    }
    Ok((spec, frames))
}

pub(super) struct Materializer<'a> {
    pub root: &'a Path,
    pub media: &'a Path,
    pub assets: Vec<Asset>,
    pub origins: BTreeMap<String, BTreeSet<String>>,
    pub shared: BTreeMap<super::Id, (PathBuf, String)>,
}
impl Materializer<'_> {
    pub fn resampled(&mut self, index: usize, from: u32, to: u32) -> Result<usize> {
        use brotools_engine::{Quality, Watch, convert_file, frames_at};
        let original = &self.assets[index];
        let folder = self.root.join("Converted");
        fs::create_dir_all(&folder)?;
        let source = self.root.join(&original.path);
        let made = convert_file(
            &source,
            (to, Quality::Best),
            &folder,
            &Default::default(),
            (&Watch::default(), [0., 1.]),
        )?;
        let (spec, frames) = inspect_wav(&made.file)?;
        if spec.sample_rate != to
            || spec.channels != original.channels
            || frames != frames_at(original.frames, from, to)
        {
            return Err("incomplete AAF sample rate conversion".into());
        }
        let path = Path::new("Converted")
            .join(made.file.file_name().ok_or("missing converted file name")?);
        let next = self.assets.len();
        self.assets.push(Asset {
            path,
            frames,
            channels: spec.channels,
            bits: spec.bits_per_sample,
            linked_name: None,
            mob: format!("{} ({from} Hz to {to} Hz)", original.mob),
            mob_id_le: original.mob_id_le,
            slot_id: original.slot_id,
            physical_track: original.physical_track,
            shared_wave: original.shared_wave.clone(),
        });
        Ok(next)
    }

    pub fn region(
        &mut self,
        index: usize,
        offset: u64,
        frames: u64,
        budget: &mut u64,
    ) -> Result<PathBuf> {
        let original = &self.assets[index];
        let end = offset
            .checked_add(frames)
            .filter(|&n| n <= original.frames)
            .ok_or("AAF mono region outside recording")?;
        // The common WAV/AIFF reader streams from zero. Charge skipped samples too.
        *budget = budget
            .checked_sub(end)
            .ok_or("AAF mono regions exceed conversion budget")?;
        let reader = brotools_engine::open_audio(&self.root.join(&original.path))?;
        let spec = reader.spec();
        if spec.channels != 1 || u64::from(reader.duration()) != original.frames {
            return Err("invalid AAF mono region".into());
        }
        let path = PathBuf::from(format!("Audio/{:06}-region.wav", self.assets.len() + 1));
        let dest = self.root.join(&path);
        let mut out = hound::WavWriter::new(io::BufWriter::new(File::create_new(&dest)?), spec)?;
        fn copy<T: hound::Sample>(
            samples: impl Iterator<Item = hound::Result<T>>,
            out: &mut hound::WavWriter<io::BufWriter<File>>,
            offset: u64,
            end: u64,
        ) -> Result<()> {
            for (i, sample) in samples.take(usize::try_from(end)?).enumerate() {
                let value = sample?;
                if i as u64 >= offset {
                    out.write_sample(value)?;
                }
            }
            Ok(())
        }
        match spec.sample_format {
            hound::SampleFormat::Float => {
                copy(reader.into_samples::<f32>(), &mut out, offset, end)?
            }
            hound::SampleFormat::Int => copy(reader.into_samples::<i32>(), &mut out, offset, end)?,
        }
        out.finalize()?;
        if inspect_wav(&dest)? != (spec, frames) {
            return Err("incomplete AAF mono region".into());
        }
        self.assets.push(Asset {
            path: path.clone(),
            frames,
            channels: 1,
            bits: original.bits,
            linked_name: None,
            mob: format!("{} (frames {offset}..{end})", original.mob),
            mob_id_le: original.mob_id_le,
            slot_id: original.slot_id,
            physical_track: original.physical_track,
            shared_wave: original.shared_wave.clone(),
        });
        Ok(path)
    }

    pub fn swapped(&mut self, index: usize) -> Result<usize> {
        let original = &self.assets[index];
        let path = PathBuf::from(format!("Audio/{:06}-RL.wav", index + 1));
        let reader = brotools_engine::open_audio(&self.root.join(&original.path))?;
        let spec = reader.spec();
        if spec.channels != 2 || reader.duration() as u64 != original.frames {
            return Err("invalid stereo AAF asset".into());
        }
        let dest = self.root.join(&path);
        let mut out = hound::WavWriter::new(io::BufWriter::new(File::create_new(&dest)?), spec)?;
        fn pairs<T: hound::Sample>(
            mut samples: impl Iterator<Item = hound::Result<T>>,
            out: &mut hound::WavWriter<io::BufWriter<File>>,
        ) -> Result<()> {
            while let Some(left) = samples.next() {
                let left = left?;
                out.write_sample(samples.next().ok_or("incomplete AAF stereo frame")??)?;
                out.write_sample(left)?;
            }
            Ok(())
        }
        match spec.sample_format {
            hound::SampleFormat::Float => pairs(reader.into_samples::<f32>(), &mut out)?,
            hound::SampleFormat::Int => pairs(reader.into_samples::<i32>(), &mut out)?,
        }
        out.finalize()?;
        if inspect_wav(&dest)? != (spec, original.frames) {
            return Err("incomplete channel-swapped WAV".into());
        }
        let next = self.assets.len();
        self.assets.push(Asset {
            path,
            frames: original.frames,
            channels: 2,
            bits: original.bits,
            linked_name: None,
            mob: format!("{} (right, left)", original.mob),
            mob_id_le: original.mob_id_le,
            slot_id: original.slot_id,
            physical_track: original.physical_track,
            shared_wave: original.shared_wave.clone(),
        });
        Ok(next)
    }

    // Both sides are decoded from the same snapshot even if linked media
    // changes between edits. The complete original stays beside the stems.
    fn shared_wave(
        &mut self,
        file: &mut Container,
        parent: &Object,
        id: super::Id,
    ) -> Result<(PathBuf, String)> {
        if let Some(saved) = self.shared.get(&id) {
            return Ok(saved.clone());
        }
        let source = linked(file, parent, self.media, &mut self.origins)?;
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid linked stereo file name")?
            .to_owned();
        let path = PathBuf::from(format!("Audio/{:06}-stereo.wav", self.shared.len() + 1));
        let mut copy = File::create_new(self.root.join(&path))?;
        crate::copy_recording(&source, &mut copy)?;
        copy.sync_all()?;
        let saved = (path, name);
        self.shared.insert(id, saved.clone());
        Ok(saved)
    }

    // A slot ID selects a descriptor, never a byte lane in a shared stream.
    fn mono_slot(
        &mut self,
        file: &mut Container,
        parent: &Object,
        mob: &super::Mob,
        wanted: u32,
        hz: u32,
        embedded: bool,
    ) -> Result<(Object, MonoSource, hound::WavSpec)> {
        let shared = embedded || parent.has(0x2f01);
        if (shared && (parent.has(0x3004) || parent.has(0x3005)))
            || (embedded && parent.has(0x2f01))
            || parent.has(0x3006)
            || mob.slots.len() != 2
            || parent.rate(0x3001)? != hz
            || !parent.has(0x3f01)
        {
            return Err("unsupported AAF MultipleDescriptor layout".into());
        }
        let paths = parent.children(file, 0x3f01)?;
        if paths.len() != 2 {
            return Err("expected two AAF MultipleDescriptor child files".into());
        }
        let frames = parent.frames(0x3002)?;
        let mut ids = BTreeSet::new();
        let mut files = BTreeSet::new();
        let mut physical = BTreeSet::new();
        let mut format = None;
        let mut selected = None;
        for path in paths {
            let desc = Object::read(file, path)?;
            if !matches!(desc.kind, 0x48 | 0x2c | 0x26)
                || !desc.has(0x3006)
                || desc.has(0x2f01) == shared
                || desc.rate(0x3001)? != hz
                || desc.frames(0x3002)? != frames
            {
                return Err("unsupported AAF MultipleDescriptor child".into());
            }
            let id = desc.number(0x3006)?;
            let slot = &mob.slots[*mob
                .indices
                .get(&id)
                .ok_or("unknown AAF MultipleDescriptor slot")?];
            if !ids.insert(id)
                || slot.rate()? != hz
                || slot.segment.kind != 0x11
                || slot.segment.has(0x1103)
                || slot.segment.has(0x1104)
                || slot.segment.frames(0x0202)? != frames
            {
                return Err("inconsistent AAF MultipleDescriptor slots".into());
            }
            let (source, spec) = if shared {
                if id == 0
                    || desc.kind != 0x48
                    || !slot.info.has(0x4804)
                    || [0x3004, 0x3005, 0x3d0b, 0x3d32]
                        .into_iter()
                        .any(|field| desc.has(field))
                {
                    return Err("unsupported shared AAF MultipleDescriptor channel layout".into());
                }
                let track = slot.info.number(0x4804)?;
                if !matches!(track, 1 | 2) || !physical.insert(track) {
                    return Err("ambiguous AAF MultipleDescriptor physical tracks".into());
                }
                let pcm = pcm_format(&desc, hz)?;
                (
                    MonoSource::Shared(track),
                    hound::WavSpec {
                        channels: pcm.channels,
                        sample_rate: hz,
                        bits_per_sample: pcm.bits,
                        sample_format: hound::SampleFormat::Int,
                    },
                )
            } else {
                let source = linked(file, &desc, self.media, &mut self.origins)?;
                if !files.insert(source.clone()) {
                    return Err("AAF MultipleDescriptor requires distinct mono files".into());
                }
                let pcm = (desc.kind == 0x48)
                    .then(|| pcm_format(&desc, hz))
                    .transpose()?;
                let (spec, _) = validate_audio(&desc, hz, &source, source.to_str(), pcm.as_ref())?;
                (MonoSource::Linked(source), spec)
            };
            if spec.channels != 1 || *format.get_or_insert(spec) != spec {
                return Err("AAF MultipleDescriptor requires matching mono formats".into());
            }
            if wanted == id {
                selected = Some((desc, source, spec));
            }
        }
        selected.ok_or_else(|| "missing requested AAF MultipleDescriptor slot".into())
    }

    pub fn extract(
        &mut self,
        file: &mut Container,
        mob: &super::Mob,
        slot_id: u32,
        stream: Option<&PathBuf>,
        hz: u32,
    ) -> Result<usize> {
        let src = &mob.info;
        let desc = src.child(file, 0x4701)?;
        let mut shared_wave = None;
        let mut linked_name = None;
        let (desc, selected, expected) = if desc.kind == 0x44 {
            let (child, source, spec) =
                self.mono_slot(file, &desc, mob, slot_id, hz, stream.is_some())?;
            if matches!(source, MonoSource::Shared(_)) && stream.is_none() {
                let (path, name) = self.shared_wave(file, &desc, src.id(0x4401)?)?;
                shared_wave = Some(path);
                linked_name = Some(name);
            }
            (child, Some(source), Some(spec))
        } else {
            if mob
                .slots
                .iter()
                .filter(|s| s.segment.audio().unwrap_or(true))
                .count()
                != 1
            {
                return Err("unsupported AAF file source or channel mapping".into());
            }
            (desc, None, None)
        };
        if !matches!(desc.kind, 0x48 | 0x2c | 0x26) || desc.rate(0x3001)? != hz {
            return Err(format!(
                "unsupported AAF audio descriptor or rate in {}",
                src.path.display()
            )
            .into());
        }
        let pcm = (desc.kind == 0x48)
            .then(|| pcm_format(&desc, hz))
            .transpose()?;
        let index = self.assets.len();
        let aiff = desc.kind == 0x26;
        let ext = if aiff { "aiff" } else { "wav" };
        let path = PathBuf::from(format!("Audio/{:06}.{ext}", index + 1));
        let dest = self.root.join(&path);
        let mut out = File::create_new(&dest)?;
        let mut physical_track = None;
        if let Some(MonoSource::Shared(track)) = &selected {
            let pcm = pcm.as_ref().ok_or("missing stereo PCM format")?;
            if let Some(path) = stream {
                let input = file.open_stream(path)?;
                let size = input.len();
                stereo_channel(input, size, &mut out, &desc, hz, pcm, *track)?;
            } else {
                let path = shared_wave.as_ref().ok_or("missing linked stereo WAV")?;
                let input = File::open(self.root.join(path))?;
                let size = input.metadata()?.len();
                stereo_channel(input, size, &mut out, &desc, hz, pcm, *track)?;
            }
            physical_track = Some(*track);
        } else if let Some(path) = stream {
            let mut input = file.open_stream(path)?;
            let size = input.len();
            if let Some(format) = &pcm {
                pcm_header(&mut out, &desc, hz, size, format)?;
            } else if !aiff {
                let mut prefix = [0; 4];
                input.read_exact(&mut prefix)?;
                if &prefix != b"RIFF" {
                    return Err("embedded WAVE essence lacks RIFF header".into());
                }
                out.write_all(&prefix)?;
            }
            io::copy(&mut input, &mut out)?;
            if desc.kind == 0x48 && size % 2 != 0 {
                out.write_all(&[0])?;
            }
        } else {
            let source = match selected {
                Some(MonoSource::Linked(path)) => path,
                Some(MonoSource::Shared(_)) => {
                    return Err("missing shared stereo stream".into());
                }
                None => linked(file, &desc, self.media, &mut self.origins)?,
            };
            linked_name = source.file_name().map(|n| n.to_string_lossy().into_owned());
            crate::copy_recording(&source, &mut out)?;
        }
        out.sync_all()?;
        drop(out);
        let (spec, frames) =
            validate_audio(&desc, hz, &dest, linked_name.as_deref(), pcm.as_ref())?;
        if expected.is_some_and(|format| format != spec) {
            return Err("AAF MultipleDescriptor audio format changed during import".into());
        }
        // Master references above this slot may select individual channels.
        // At the physical file boundary the whole recording is already in
        // hand. Only a complete identity map is unambiguous.
        let terminal =
            &mob.slots[*mob.indices.get(&slot_id).ok_or("missing AAF file slot")?].segment;
        if terminal.has(0x1104)
            || (terminal.has(0x1103)
                && !matches!(
                    (spec.channels, terminal.field(0x1103)?),
                    (1, [1, 0, 0, 0]) | (2, [1, 0, 0, 0, 2, 0, 0, 0])
                ))
        {
            return Err("unsupported terminal AAF file channel selection".into());
        }
        self.assets.push(Asset {
            path,
            frames,
            channels: spec.channels,
            bits: spec.bits_per_sample,
            linked_name,
            mob: src.name(0x4402)?,
            mob_id_le: src.id(0x4401)?,
            slot_id: expected.map(|_| slot_id),
            physical_track,
            shared_wave,
        });
        Ok(index)
    }
}
