//! Audio files that are packed: FLAC and MP3. Nothing plays them as they are. What they hold
//! goes into a file that the session can play. All of it is written here after the published
//! specifications, and a damaged file ends with a word.
use super::*;
use std::io::{Read, Seek, SeekFrom};

mod flac;
mod flac_write;
mod md5;
mod mp3;
mod mp3_tables;
pub use flac_write::FlacTake;

/// What kind of packed file it is, by its first bytes and not by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packing {
    Flac,
    Mp3,
}
impl Packing {
    pub fn name(self) -> &'static str {
        match self {
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
        }
    }
    /// None for anything else, such as a WAV.
    pub fn of(path: &Path) -> Result<Option<Self>> {
        let mut file = File::open(path)?;
        skip_tag(&mut file)?;
        let mut head = [0; 4];
        let mut got = 0;
        while got < 4 {
            match file.read(&mut head[got..])? {
                0 => break,
                n => got += n,
            }
        }
        let named = path.extension().and_then(|e| e.to_str());
        let named = named.is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
        Ok(match &head[..got] {
            b"fLaC" => Some(Self::Flac),
            // Its frames tell little by themselves, and can begin after other bytes.
            head if named && !matches!(head, b"RIFF" | b"FORM") => Some(Self::Mp3),
            _ => None,
        })
    }
}
/// What a packed file says of its audio.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub packing: Packing,
    pub rate: u32,
    pub channels: u16,
    /// Of whole numbers, or none if it was never made of any.
    pub bits: Option<u16>,
    /// None if the file does not say so.
    pub frames: Option<u64>,
}
trait Unpacks {
    fn form(&self) -> &Form;
    /// Adds the next frames, one channel after the other in each. False at the end.
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool>;
}
/// A packed file, unpacked from its beginning on.
pub struct Unpacked(Box<dyn Unpacks>);
impl Unpacked {
    /// None for a file of another kind.
    pub fn open(path: &Path) -> Result<Option<Self>> {
        let Some(kind) = Packing::of(path)? else {
            return Ok(None);
        };
        let file = File::open(path)?;
        let own: Box<dyn Unpacks> = match kind {
            Packing::Flac => Box::new(flac::Flac::new(file)?),
            Packing::Mp3 => Box::new(mp3::Mp3::new(file)?),
        };
        Ok(Some(Self(own)))
    }
    pub fn form(&self) -> &Form {
        self.0.form()
    }
    /// Adds the next frames, one channel after the other in each. False at the end.
    pub fn next(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        self.0.next(out)
    }
}
/// Goes behind a tag of the kind ID3v2, as both can begin with.
fn skip_tag(file: &mut File) -> Result<()> {
    let mut at = 0;
    // Some have more than one.
    for _ in 0..8 {
        file.seek(SeekFrom::Start(at))?;
        let mut head = Vec::new();
        Read::take(&mut *file, 10).read_to_end(&mut head)?;
        let plain = |b: &[u8]| b.iter().all(|x| *x < 0x80);
        if head.len() < 10 || &head[..3] != b"ID3" || !plain(&head[6..]) {
            break;
        }
        let long = head[6..].iter().fold(0, |n, b| n << 7 | u64::from(*b));
        let foot = if head[5] & 0x10 == 0 { 0 } else { 10 };
        at += 10 + long + foot;
    }
    file.seek(SeekFrom::Start(at))?;
    Ok(())
}
