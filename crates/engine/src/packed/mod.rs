//! Audio files that are packed: FLAC and MP3. All of it is written here after the published
//! specifications, and a damaged file ends with a word. The rest of the program reads such a
//! file as the WAV that would hold the same audio. A session gets a copy that is one.
use super::*;
use std::{
    io::{Cursor, Read, Seek, SeekFrom},
    path::PathBuf,
    sync::Mutex,
};

mod flac;
mod flac_write;
mod md5;
mod mp3;
mod mp3_tables;
mod tags;
pub(super) fn comments(path: &Path) -> String {
    tags::read(path).unwrap_or_default()
}
pub use flac_write::FlacTake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packing {
    Flac,
    Mp3,
}
impl Packing {
    /// By what is in it, and not by its name. None for anything else, such as a WAV.
    pub fn of(path: &Path) -> Result<Option<Self>> {
        Self::within(&mut File::open(path)?)
    }
    fn within(file: &mut (impl Read + Seek)) -> Result<Option<Self>> {
        file.rewind()?;
        let mut head = Vec::new();
        Read::take(&mut *file, 4).read_to_end(&mut head)?;
        if matches!(&head[..], b"RIFF" | b"FORM") {
            return Ok(None);
        }
        skip_tag(file)?;
        head.clear();
        Read::take(&mut *file, 4).read_to_end(&mut head)?;
        Ok(match &head[..] {
            b"fLaC" => Some(Self::Flac),
            _ => mp3::begins(file)?.then_some(Self::Mp3),
        })
    }
}
/// What a packed file says of its audio.
#[derive(Clone, Debug, PartialEq)]
struct Form {
    rate: u32,
    channels: u16,
    /// Of whole numbers, or none if it was never made of any.
    bits: Option<u32>,
    /// None if the file does not say so.
    frames: Option<u64>,
}
trait Unpacks {
    fn form(&self) -> &Form;
    /// Adds the next frames, one channel after the other in each. False at the end.
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool>;
}
/// A file, unpacked as a WAV from its beginning on.
struct Wave {
    own: Box<dyn Unpacks>,
    held: Vec<f32>,
    ready: Cursor<Vec<u8>>,
    /// Bytes of a whole number, and half of its range. Four bytes are floating point.
    size: usize,
    half: f32,
    /// Samples that were promised and did not come yet.
    left: u64,
}
impl Read for Wave {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let count = self.ready.read(to)?;
            if count > 0 || to.is_empty() {
                return Ok(count);
            }
            self.held.clear();
            let more = self.own.next(&mut self.held);
            if !more.map_err(|e| std::io::Error::other(e.to_string()))? {
                return match self.left {
                    0 => Ok(0),
                    _ => Err(std::io::Error::other("the file ends too early")),
                };
            }
            self.left = self.left.saturating_sub(self.held.len() as u64);
            let bytes = self.ready.get_mut();
            bytes.clear();
            for x in &self.held {
                match self.size {
                    4 => bytes.extend(x.to_le_bytes()),
                    n => bytes.extend(&((x * self.half) as i32).to_le_bytes()[..n]),
                }
            }
            self.ready.set_position(0);
        }
    }
}
/// The most frames of a file that does not say how many it has.
const UNTOLD: u64 = 1 << 29;
/// What a file has to be gone through for.
#[derive(Clone, Copy)]
enum Facts {
    /// Its frames.
    Flac(u64),
    Mp3(mp3::Layout),
}
/// How a file was as it was gone through.
type Stamp = (u64, std::time::SystemTime);
/// Of files that were gone through before, so that nobody does it twice.
static KNOWN: Mutex<BTreeMap<PathBuf, (Stamp, Facts)>> = Mutex::new(BTreeMap::new());
const MOST_KNOWN: usize = 1 << 16;
fn known() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, (Stamp, Facts)>> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}
impl Facts {
    fn stamp(path: &Path) -> Result<Stamp> {
        let meta = path.metadata()?;
        Ok((meta.len(), meta.modified()?))
    }
    fn kept(path: &Path) -> Option<Self> {
        let now = Self::stamp(path).ok()?;
        known()
            .get(&path.canonicalize().ok()?)
            .filter(|k| k.0 == now)
            .map(|k| k.1)
    }
    fn of(
        mut file: impl Read + Seek,
        kind: Packing,
        path: Option<&Path>,
        go_on: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        file.rewind()?;
        if kind == Packing::Flac {
            let count = flac::Flac::new(&mut file)?;
            if let Some(frames) = count.form().frames {
                return Ok(Self::Flac(frames));
            }
        }
        if let Some(own) = path.and_then(Self::kept) {
            return Ok(own);
        }
        let stamp = path.map(Self::stamp).transpose()?;
        file.rewind()?;
        let own = match kind {
            Packing::Mp3 => Self::Mp3(mp3::Layout::of(file, go_on)?),
            Packing::Flac => {
                let mut count = flac::Flac::new(file)?;
                let channels = u64::from(count.form().channels);
                let (mut all, mut held) = (0, vec![]);
                while count.next(&mut held)? {
                    go_on()?;
                    all += held.len() as u64 / channels;
                    held.clear();
                    if all > UNTOLD {
                        return Err("the file is too long".into());
                    }
                }
                Self::Flac(all)
            }
        };
        if let (Some(path), Some(stamp)) = (path, stamp) {
            let path = path.canonicalize()?;
            let mut all = known();
            if all.len() >= MOST_KNOWN {
                all.clear();
            }
            all.insert(path, (stamp, own));
        }
        Ok(own)
    }
}
/// Goes through a packed file, if nobody has yet and if that takes time. Whoever opens it
/// later has to wait no more. `stop` ends it.
pub fn learn(path: &Path, stop: &dyn Fn() -> bool) -> Result<()> {
    let mut file = File::open(path)?;
    let Some(kind) = Packing::within(&mut file)? else {
        return Ok(());
    };
    let go_on = || {
        if stop() {
            Err("cancelled".into())
        } else {
            Ok(())
        }
    };
    Facts::of(file, kind, Some(path), &go_on).map(|_| ())
}
/// Whether it can be opened at once.
pub fn is_learned(path: &Path) -> bool {
    let quick = || -> Result<bool> {
        Ok(match Packing::of(path)? {
            None => true,
            Some(_) if Facts::kept(path).is_some() => true,
            Some(Packing::Flac) => flac::Flac::probe(File::open(path)?)?.frames.is_some(),
            Some(Packing::Mp3) => false,
        })
    };
    quick().unwrap_or(false)
}
/// The rate and the channels of an audio file, by its beginning alone.
pub fn glance(path: &Path) -> Result<(u32, u16)> {
    Ok(match Packing::of(path)? {
        None => {
            let spec = wav::open(path)?.spec();
            (spec.sample_rate, spec.channels)
        }
        Some(Packing::Flac) => {
            let own = flac::Flac::probe(File::open(path)?)?;
            (own.rate, own.channels)
        }
        Some(Packing::Mp3) => mp3::glance(File::open(path)?)?,
    })
}
/// What is to be said of a file that was gone through, if some of it is silent.
pub fn told(path: &Path) -> Option<String> {
    let Some(Facts::Mp3(own)) = Facts::kept(path) else {
        return None;
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let what = format!("{name} is damaged, and silent in {} places", own.damaged);
    (own.damaged > 0).then_some(what)
}
/// None for a file that is not packed.
pub(super) fn stream(
    mut file: impl Read + Seek + 'static,
    path: Option<&Path>,
) -> Result<Option<Box<dyn Read>>> {
    let Some(kind) = Packing::within(&mut file)? else {
        return Ok(None);
    };
    let facts = Facts::of(&mut file, kind, path, &|| Ok(()))?;
    file.rewind()?;
    let own: Box<dyn Unpacks> = match facts {
        Facts::Flac(frames) => {
            let mut own = flac::Flac::new(file)?;
            own.counted(frames);
            Box::new(own)
        }
        Facts::Mp3(own) => Box::new(mp3::Mp3::new(file, own)?),
    };
    let form = own.form().clone();
    let size = match form.bits {
        Some(..=16) => 2,
        Some(17..=24) => 3,
        _ => 4,
    };
    let samples = form.frames.unwrap_or(0) * u64::from(form.channels);
    let long = samples * size as u64;
    let long = u32::try_from(long).ok().filter(|n| *n < u32::MAX - 36);
    let long = long.ok_or("the file is too long")?;
    let mut head = b"RIFF".to_vec();
    head.extend((36 + long).to_le_bytes());
    head.extend(b"WAVEfmt \x10\0\0\0");
    head.extend(if size == 4 { 3u16 } else { 1 }.to_le_bytes());
    head.extend(form.channels.to_le_bytes());
    head.extend(form.rate.to_le_bytes());
    let align = form.channels * size as u16;
    head.extend(form.rate.saturating_mul(align.into()).to_le_bytes());
    head.extend(align.to_le_bytes());
    head.extend((size as u16 * 8).to_le_bytes());
    head.extend(b"data");
    head.extend(long.to_le_bytes());
    Ok(Some(Box::new(Wave {
        own,
        held: vec![],
        ready: Cursor::new(head),
        size,
        half: (1u32 << (size * 8 - 1)) as f32,
        left: samples,
    })))
}
/// Goes behind tags of the kind ID3v2, as both can begin with.
fn skip_tag(file: &mut (impl Read + Seek)) -> Result<()> {
    let mut at = 0;
    for _ in 0..8 {
        file.seek(SeekFrom::Start(at))?;
        let mut head = Vec::new();
        Read::take(&mut *file, 10).read_to_end(&mut head)?;
        let plain = |b: &[u8]| b.iter().all(|x| *x < 0x80);
        if head.len() < 10 || &head[..3] != b"ID3" || !plain(&head[6..]) {
            break;
        }
        let long = head[6..].iter().fold(0, |n, b| n << 7 | u64::from(*b));
        at += 10 + long + if head[5] & 0x10 == 0 { 0 } else { 10 };
    }
    file.seek(SeekFrom::Start(at))?;
    Ok(())
}
/// Files on their way, and whether each is one of two sides.
type Ready = Vec<(tempfile::TempPath, PathBuf, bool)>;
/// Packs the audio of finished WAV files as FLAC. Each has its name for a title.
pub(super) fn pack(
    ready: Ready,
    folder: &Path,
    depth: Depth,
    watch: &render::Watch,
) -> Result<Ready> {
    let pack = |(from, path, halved): (tempfile::TempPath, PathBuf, bool)| {
        let mut wav = wav::open(&from)?;
        let (spec, file) = (wav.spec(), tempfile::NamedTempFile::new_in(folder)?);
        let title = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let out = BufWriter::new(file.as_file());
        let mut out = FlacTake::new(out, spec.channels, spec.sample_rate, depth, &title)?;
        let half = (1u32 << (spec.bits_per_sample - 1)) as f32;
        for (n, x) in wav.samples::<i32>().enumerate() {
            if n.is_multiple_of(1 << 16) {
                watch.go_on()?;
            }
            out.write_sample(x? as f32 / half)?;
        }
        out.finalize()?;
        drop(out);
        file.as_file().sync_all()?;
        Ok((file.into_temp_path(), path, halved))
    };
    ready.into_iter().map(pack).collect()
}
