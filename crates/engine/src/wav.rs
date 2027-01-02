//! Bounded RIFF chunk traversal shared by inspection, imports and playback.
use super::{Depth, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufReader, Cursor, Read, Seek, SeekFrom, Write},
    path::Path,
};

type Reader = hound::WavReader<BufReader<Box<dyn Read>>>;

pub fn open(path: &Path) -> Result<Reader> {
    opened(File::open(path)?, Some(path))
}

/// Give Hound a compact view of fmt and data on the original open handle.
/// Its unknown-chunk skip does not consume the padding byte after odd lengths.
/// Only the header is synthesized. Audio is streamed unchanged.
pub(super) fn stream(f: impl Read + Seek + 'static) -> Result<Reader> {
    opened(f, None)
}
fn opened(mut f: impl Read + Seek + 'static, path: Option<&Path>) -> Result<Reader> {
    if aiff(&mut f)? {
        let audio = super::aiff::stream(f)?;
        return Ok(hound::WavReader::new(BufReader::new(audio))?);
    }
    if !riff(&mut f)? {
        let audio =
            super::packed::stream(f, path)?.ok_or("this is no WAV, AIFF, FLAC or MP3 file")?;
        return Ok(hound::WavReader::new(BufReader::new(audio))?);
    }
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

/// Where a file has its samples, if they can be read at any place.
pub(super) struct Layout {
    pub at: u64,
    pub spec: hound::WavSpec,
    pub frames: usize,
}
/// None for whatever has to be read from its beginning on.
pub(super) fn layout(mut f: impl Read + Seek + 'static) -> Result<Option<Layout>> {
    if aiff(&mut f)? || !riff(&mut f)? {
        return Ok(None);
    }
    let mut chunks = Chunks::new(&mut f)?;
    let mut align = 0;
    let (at, len) = loop {
        match chunks.next(&mut f)? {
            Some((tag, _)) if &tag == b"fmt " => {
                let mut bytes = [0; 14];
                f.read_exact(&mut bytes)?;
                align = u16::from_le_bytes([bytes[12], bytes[13]]);
            }
            Some((tag, len)) if &tag == b"data" => break (f.stream_position()?, len),
            Some(_) => {}
            None => return Ok(None),
        }
    };
    let reader = stream(f)?;
    let (spec, frames) = (reader.spec(), reader.duration());
    let bits = spec.bits_per_sample;
    let plain = match spec.sample_format {
        hound::SampleFormat::Float => bits == 32,
        hound::SampleFormat::Int => matches!(bits, 8 | 16 | 24 | 32),
    };
    let fits = u32::from(align) == u32::from(spec.channels) * u32::from(bits / 8);
    let fits = fits && plain && len / u64::from(align.max(1)) == u64::from(frames);
    Ok(fits.then_some(Layout {
        at,
        spec,
        frames: usize::try_from(frames)?,
    }))
}

/// Whether this is an AIFF. Anything too short for either is left to the WAV
/// reader to refuse.
fn aiff(file: &mut (impl Read + Seek)) -> Result<bool> {
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(12).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(head.try_into().is_ok_and(|h| super::aiff::begins(&h)))
}

/// Whether it begins as a WAV does. One that is too short is left to its reader.
fn riff(file: &mut (impl Read + Seek)) -> Result<bool> {
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(4).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(head.len() < 4 || head == b"RIFF")
}

/// Whether a file is an AIFF, whatever it is called.
pub fn holds_aiff(path: &Path) -> Result<bool> {
    aiff(&mut File::open(path)?)
}

struct Chunks {
    pos: u64,
    end: u64,
    /// Where the audio has to end at the latest.
    most: u64,
    /// The audio was passed.
    heard: bool,
    /// Bytes of a frame, if a `WavTake` wrote this and nothing did since.
    take: Option<u32>,
}

impl Chunks {
    fn new(file: &mut (impl Read + Seek)) -> Result<Self> {
        let mut header = [0; 12];
        file.read_exact(&mut header)?;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
            return Err("expected RIFF WAVE".into());
        }
        let end = u64::from(u32::from_le_bytes(header[4..8].try_into()?)) + 8;
        let held = file.seek(SeekFrom::End(0))?;
        if end > held {
            return Err("truncated RIFF".into());
        }
        // If a recorder fails amid the size of the file, that is too small for
        // audio that is all there. Any other file has to keep to its size.
        let take = taken(file)?;
        let most = if take.is_some() { held } else { end };
        Ok(Self {
            pos: 12,
            end,
            most,
            heard: false,
            take,
        })
    }

    fn next(&mut self, file: &mut (impl Read + Seek)) -> Result<Option<([u8; 4], u64)>> {
        let end = if self.heard { self.end } else { self.most };
        if self.pos >= end {
            return Ok(None);
        }
        if self.pos + 8 > end {
            return Err("partial WAV chunk header".into());
        }
        file.seek(SeekFrom::Start(self.pos))?;
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let mut len = u64::from(u32::from_le_bytes(chunk[4..].try_into()?));
        if self.pos + 8 + len > end {
            return Err("truncated chunk".into());
        }
        self.pos += 8 + len + len % 2;
        let audio = &chunk[..4] == b"data";
        self.heard |= audio;
        if let Some(rest) = self.take.map(|align| len % u64::from(align))
            && audio
            && rest > 0
        {
            // The recorder failed amid this size. The frames that it counts are
            // there, and what follows is more audio.
            len -= rest;
            self.end = self.pos;
        }
        Ok(Some((chunk[..4].try_into()?, len)))
    }
}

/// Bytes of a frame, if the file has the very header of a `WavTake`. Its room
/// is still empty, since a time is only written once both sizes are.
fn taken(file: &mut (impl Read + Seek)) -> Result<Option<u32>> {
    let mut head = vec![];
    file.seek(SeekFrom::Start(0))?;
    file.take(HEAD.into()).read_to_end(&mut head)?;
    if head.len() != HEAD as usize {
        return Ok(None);
    }
    head.truncate(HEAD as usize - 4);
    let two = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
    let four = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let (channels, rate) = (two(FMT + 10), four(FMT + 12));
    let depth = match two(FMT + 22) {
        16 => Depth::Int16,
        24 => Depth::Int24,
        _ => Depth::Float,
    };
    let format = format(channels, rate, depth).ok();
    let empty = head[20..FMT].iter().all(|b| *b == 0);
    let room = head[8..16] == *b"WAVEJUNK" && four(16) == TIMED as u32 && empty;
    let known = room && format.is_some_and(|f| head[FMT..] == f);
    Ok(known.then(|| u32::from(channels) * depth.bytes()))
}

pub(super) fn ixml(path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = File::open(path)?;
    let mut chunks = Chunks::new(&mut file)?;
    let mut found = None;
    while let Some((tag, len)) = chunks.next(&mut file)? {
        if &tag == b"iXML" {
            if found.is_some() || len > 1024 * 1024 {
                return Err("duplicate or oversized iXML".into());
            }
            let mut bytes = vec![0; len as usize];
            file.read_exact(&mut bytes)?;
            found = Some(bytes);
        }
    }
    Ok(found)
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
/// None for a WAV without this chunk, and for an AIFF, which has a time at most.
pub fn broadcast(path: &Path) -> Result<Option<Broadcast>> {
    let mut file = File::open(path)?;
    if aiff(&mut file)? {
        return Ok(None);
    }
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
/// Source frames since midnight, from a broadcast WAV or a recorded AIFF.
pub fn time_reference(path: &Path) -> Result<Option<u64>> {
    let mut file = File::open(path)?;
    if aiff(&mut file)? {
        return super::aiff::time_reference(&mut file);
    }
    Ok(broadcast(path)?.map(|found| found.time_reference))
}

/// Bytes of a chunk that holds nothing but a time reference.
const TIMED: usize = 602;
const BUFFER: usize = 1 << 16;
/// Bytes ahead of the audio in a WAV from `WavTake`. An AIFF has fewer.
pub const HEAD: u32 = 12 + 8 + TIMED as u32 + 8 + 16 + 8;

/// Where the format of a `WavTake` stands, after the room.
const FMT: usize = 12 + 8 + TIMED;
/// The header from there to the size of the audio.
fn format(channels: u16, rate: u32, depth: Depth) -> Result<Vec<u8>> {
    let size = depth.bytes() as u16;
    let align = channels.checked_mul(size).filter(|a| *a > 0);
    let align = align.ok_or("unsupported channel count")?;
    let speed = rate.checked_mul(align.into()).ok_or("unsupported rate")?;
    let mut bytes = b"fmt \x10\0\0\0".to_vec();
    bytes.extend(if depth == Depth::Float { 3u16 } else { 1 }.to_le_bytes());
    bytes.extend(channels.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend(speed.to_le_bytes());
    bytes.extend(align.to_le_bytes());
    bytes.extend((size * 8).to_le_bytes());
    bytes.extend(b"data");
    Ok(bytes)
}

/// What new recordings are written as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    #[default]
    Wav,
    Aiff,
}
impl Container {
    pub const ALL: [Self; 2] = [Self::Wav, Self::Aiff];

    pub(super) fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    /// How the names of its files end.
    pub fn ending(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Aiff => "aif",
        }
    }
    /// By the ending of a name. None if it tells of neither.
    pub fn of(path: &Path) -> Option<Self> {
        let ending = path.extension()?.to_str()?.to_ascii_lowercase();
        match ending.as_str() {
            "wav" => Some(Self::Wav),
            "aif" | "aiff" | "aifc" => Some(Self::Aiff),
            _ => None,
        }
    }
}

/// Writes a WAV or AIFF with room ahead of the audio for a time reference. That
/// is usually known only afterwards, when no size should change any more.
///
/// It buffers by itself, so after an error it knows what `out` holds. Nothing
/// may be written then but `mend`.
pub struct WavTake<W: Write + Seek> {
    out: W,
    align: u16,
    depth: Depth,
    /// Bytes ahead of the audio.
    head: u32,
    /// Where an AIFF counts its frames. A WAV does not.
    frames: Option<u32>,
    held: Vec<u8>,
    /// Bytes of audio in `out`.
    bytes: u32,
}
impl<W: Write + Seek> WavTake<W> {
    /// In 32-bit float.
    pub fn new(out: W, channels: u16, rate: u32) -> Result<Self> {
        Self::with_depth(out, channels, rate, Depth::Float)
    }
    pub fn with_depth(out: W, channels: u16, rate: u32, depth: Depth) -> Result<Self> {
        Self::within(Container::Wav, out, channels, rate, depth)
    }
    pub fn within(
        container: Container,
        mut out: W,
        channels: u16,
        rate: u32,
        depth: Depth,
    ) -> Result<Self> {
        let format = format(channels, rate, depth)?;
        let (head, frames) = match container {
            Container::Aiff => {
                let (head, frames) = super::aiff::head(channels, rate, depth)?;
                (head, Some(frames))
            }
            Container::Wav => {
                let mut head = b"RIFF\0\0\0\0WAVEJUNK".to_vec();
                head[4..8].copy_from_slice(&(HEAD - 8).to_le_bytes());
                head.extend((TIMED as u32).to_le_bytes());
                head.extend([0; TIMED]);
                head.extend(format);
                head.extend([0; 4]);
                (head, None)
            }
        };
        out.write_all(&head)?;
        Ok(Self {
            out,
            align: channels * depth.bytes() as u16,
            depth,
            head: head.len() as u32,
            frames,
            held: Vec::with_capacity(BUFFER),
            bytes: 0,
        })
    }
    pub fn write_sample(&mut self, x: f32) -> Result<()> {
        // Four bytes are enough for any sample with its padding.
        let whole = u64::from(self.head) + u64::from(self.bytes) + self.held.len() as u64 + 4;
        if whole > u64::from(u32::MAX) {
            return Err("the recording exceeds one file".into());
        }
        let bits = self.depth.whole(x).map_or(x.to_bits(), |n| n as u32);
        let size = self.depth.bytes() as usize;
        match self.frames {
            Some(_) => self.held.extend(&bits.to_be_bytes()[4 - size..]),
            None => self.held.extend(&bits.to_le_bytes()[..size]),
        }
        if self.held.len() >= BUFFER {
            self.pour()?;
        }
        Ok(())
    }
    fn pour(&mut self) -> Result<()> {
        let mut done = 0;
        while done < self.held.len() {
            match self.out.write(&self.held[done..]) {
                Ok(0) => return Err("the disk takes no more".into()),
                Ok(n) => {
                    done += n;
                    self.bytes += n as u32;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.held.clear();
        Ok(())
    }
    /// Have the header count so much audio.
    /// Wherever this fails, neither size exceeds the file, so it still opens.
    /// Failing in the first, it shows the audio counted before. Only a size of
    /// the audio that is itself cut in two could show less than that, and then
    /// the reader leaves out a frame that it counts in part. An AIFF counts its
    /// audio twice, and there the reader goes by the smaller of both.
    fn count(&mut self, bytes: u32, mending: bool) -> Result<()> {
        // Audio of an odd length is padded. The next audio overwrites that.
        let mut pad = bytes % 2;
        if pad == 1 {
            self.out
                .seek(SeekFrom::Start(u64::from(self.head + bytes)))?;
            match self.out.write_all(&[0]) {
                // Better a file without it, which readers accept, than none.
                Err(_) if mending => pad = 0,
                done => done?,
            }
        }
        let whole = self.head - 8 + bytes + pad;
        match self.frames {
            Some(frames) => {
                self.put(4, whole.to_be_bytes())?;
                self.put(frames, (bytes / u32::from(self.align)).to_be_bytes())?;
                self.put(self.head - super::aiff::TAIL, (8 + bytes).to_be_bytes())?;
            }
            None => {
                self.put(4, whole.to_le_bytes())?;
                self.put(self.head - 4, bytes.to_le_bytes())?;
            }
        }
        self.out
            .seek(SeekFrom::Start(u64::from(self.head + bytes)))?;
        self.out.flush()?;
        Ok(())
    }
    fn put(&mut self, at: u32, size: [u8; 4]) -> Result<()> {
        self.out.seek(SeekFrom::Start(at.into()))?;
        Ok(self.out.write_all(&size)?)
    }
    /// Bring the file up to date with what was written so far.
    pub fn flush(&mut self) -> Result<()> {
        let bytes = u64::from(self.bytes) + self.held.len() as u64;
        if !bytes.is_multiple_of(self.align.into()) {
            return Err("the last frame is incomplete".into());
        }
        // The audio first, so that no header counts what is not there.
        self.pour()?;
        self.count(self.bytes, false)
    }
    pub fn finalize(&mut self) -> Result<()> {
        self.flush()
    }
    /// After an error, have the header count every whole frame that was
    /// written before it.
    pub fn mend(mut self) -> Result<()> {
        self.count(self.bytes - self.bytes % u32::from(self.align), true)
    }
}

/// Give a file from `WavTake` its time reference, the timeline frame of its
/// first sample. Only the room kept for it is written, and it counts only once
/// its name is there, so nothing can harm the audio.
pub fn stamp(mut file: &File, frame: u64) -> Result<()> {
    if aiff(&mut file)? {
        return super::aiff::stamp(file, frame);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut head = [0; 20];
    file.read_exact(&mut head)?;
    let mut size = (TIMED as u32).to_le_bytes().to_vec();
    size.splice(..0, *b"WAVEJUNK");
    if &head[..4] != b"RIFF" || head[8..] != size {
        return Err("no room for a time reference".into());
    }
    let mut body = [0; TIMED];
    body[338..346].copy_from_slice(&frame.to_le_bytes());
    // Version 1 of the chunk, with an empty identifier.
    body[346] = 1;
    file.write_all(&body)?;
    file.sync_all()?;
    file.seek(SeekFrom::Start(12))?;
    file.write_all(b"bext")?;
    file.sync_all()?;
    Ok(())
}

/// Header inspection uses the same compatibility reader as playback.
pub fn inspect(path: &Path) -> Result<(hound::WavSpec, u64)> {
    let reader = open(path)?;
    Ok((reader.spec(), u64::from(reader.duration())))
}

/// The lowest and highest sample in each of so many parts of a file, over all of its
/// channels. A reader that is no longer wanted can `stop` it.
pub fn outline(path: &Path, parts: usize, stop: impl Fn() -> bool) -> Result<Vec<[f32; 2]>> {
    super::packed::learn(path, &stop)?;
    let mut reader = open(path)?;
    let spec = reader.spec();
    let (frames, channels) = (u64::from(reader.duration()), u64::from(spec.channels));
    let mut out = vec![None::<[f32; 2]>; parts];
    let mut hear = |n: usize, x: f32| -> Result<()> {
        if n.is_multiple_of(1 << 16) && stop() {
            return Err("no longer wanted".into());
        }
        let part = n as u64 / channels * parts as u64 / frames;
        if let Some(own) = out.get_mut(part as usize) {
            let [low, high] = own.unwrap_or([x, x]);
            *own = Some([low.min(x), high.max(x)]);
        }
        Ok(())
    };
    match spec.sample_format {
        hound::SampleFormat::Float => {
            for (n, x) in reader.samples::<f32>().enumerate() {
                hear(n, x?)?;
            }
        }
        hound::SampleFormat::Int => {
            let full = (1_u64 << (spec.bits_per_sample.max(1) - 1)) as f32;
            for (n, x) in reader.samples::<i32>().enumerate() {
                hear(n, x? as f32 / full)?;
            }
        }
    }
    Ok(out.into_iter().map(Option::unwrap_or_default).collect())
}

/// Frames in a day, which a time reference cannot reach.
pub fn day(rate: u32) -> u64 {
    86_400 * u64::from(rate)
}

/// Absolute frame positions require one common clock day. Keep the original
/// unsigned value in diagnostics, including values beyond signed i64.
pub(super) fn spot_frame(path: &Path, rate: u32) -> Result<u64> {
    let frame = time_reference(path)?.ok_or("missing BWF time reference")?;
    if frame >= day(rate) {
        return Err(format!("invalid time of day ({frame} frames at {rate} Hz)").into());
    }
    Ok(frame)
}

/// Read-only header preflight. Decoding and identity checks still run at import.
#[derive(Debug, Serialize)]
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

#[derive(Debug, Serialize)]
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
                            row.audio_error = Some("expected mono or stereo audio".into());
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
        // A session has a rate that others are converted to.
        (self.rates.len() == 1 || rate.is_some())
            && self
                .files
                .iter()
                .all(|row| row.audio_error.is_none() && (!spot || row.spot_frame.is_some()))
    }
}
