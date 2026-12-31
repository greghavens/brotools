//! Movies: what QuickTime, MP4 and AVI files hold, and their pictures. Reads as little as
//! possible, with an end to everything that a file can ask for, and never writes.
//!
//! Uncompressed pictures, Motion JPEG and PNG are decoded here. All others go through the
//! `ffmpeg` program of the user, if there is one.
use brotools_engine::{Result, video::Pace};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

/// More pictures than a day has at the fastest rate, a larger one than any camera makes,
/// and more in front of the pictures than any file has.
const MOST: u64 = 24 * 3_600 * 120;
const WIDE: u32 = 8_192;
const HEAD: u64 = 256 << 20;
const LARGE: u32 = 256 << 20;
/// Pictures that come through `ffmpeg` are no higher than this.
const HIGH: u32 = 720;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Raw {
    Rgb,
    /// With one more byte ahead of each.
    Argb,
    /// Each row as long as a multiple of four, with or without a fourth byte, and from the
    /// top or, as is usual, from the bottom.
    Bgr(bool, bool),
    /// Two pixels share their color.
    Uyvy,
    Yuyv,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Codec {
    Raw(Raw),
    Jpeg,
    Png,
    /// For `ffmpeg`, by its name.
    Other(String),
}
/// Where something is in the file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Part {
    at: u64,
    long: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sample {
    Little(u16),
    Big(u16),
    Float,
}
/// Sound that can be taken out as it is.
#[derive(Clone, Debug, PartialEq)]
struct Sound {
    rate: u32,
    channels: u16,
    sample: Sample,
    parts: Vec<Part>,
}
#[derive(Clone, Debug)]
pub struct Movie {
    pub path: PathBuf,
    pub size: [u32; 2],
    pub pace: Pace,
    pub count: u64,
    pub codec: Codec,
    parts: Vec<Part>,
    /// There is some, and what of it can be read here.
    pub sounds: bool,
    sound: Option<Sound>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub size: [u32; 2],
    /// Red, green, blue and how solid, from the top.
    pub pixels: Vec<u8>,
}

fn four<const N: usize>(all: &[u8], at: usize) -> Result<[u8; N]> {
    let own = all.get(at..).and_then(|a| a.first_chunk());
    own.copied().ok_or("the file is cut short".into())
}
fn big(all: &[u8], at: usize) -> Result<u32> {
    four(all, at).map(u32::from_be_bytes)
}
fn little(all: &[u8], at: usize) -> Result<u32> {
    four(all, at).map(u32::from_le_bytes)
}
fn read(file: &mut (impl Read + Seek), at: u64, long: usize) -> Result<Vec<u8>> {
    let mut all = vec![0; long];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut all)
        .map_err(|_| "the file is cut short")?;
    Ok(all)
}
fn named(code: &[u8]) -> String {
    let own = code.iter().map(|&c| match c.is_ascii_graphic() {
        true => char::from(c),
        false => ' ',
    });
    own.collect::<String>().trim().into()
}
/// Opens a movie and finds its pictures.
pub fn open(path: &Path) -> Result<Movie> {
    let named = |e| format!("{}: {e}", path.display());
    if !std::fs::metadata(path)
        .map_err(|e| named(e.to_string()))?
        .is_file()
    {
        return Err(named("it is no file".into()).into());
    }
    let look = || -> Result<Movie> {
        let mut file = BufReader::new(File::open(path)?);
        let long = file.get_ref().metadata()?.len();
        let head = read(&mut file, 0, 12)?;
        let movie = match &head[..4] {
            b"RIFF" if &head[8..] == b"AVI " => avi(&mut file, long),
            _ => quicktime(&mut file, long),
        }?;
        let [wide, high] = movie.size;
        if wide == 0 || high == 0 || wide > WIDE || high > WIDE {
            return Err(format!("its pictures have {wide} × {high} pixels").into());
        }
        if movie.count == 0 || movie.count > MOST {
            return Err(format!("it has {} pictures", movie.count).into());
        }
        let ends = |p: &Part| p.at.checked_add(p.long.into()).is_none_or(|e| e > long);
        let sounds = movie.sound.iter().flat_map(|s| &s.parts);
        if movie.parts.iter().chain(sounds).any(ends) {
            return Err("the file is cut short".into());
        }
        Ok(movie)
    };
    let movie = look().map_err(|e| named(e.to_string()))?;
    Ok(Movie {
        path: path.into(),
        ..movie
    })
}

/// The atoms in this one, by their names.
fn atoms(mut all: &[u8]) -> Result<Vec<([u8; 4], &[u8])>> {
    let mut found = vec![];
    while all.len() >= 8 {
        let long = match big(all, 0)? as usize {
            // An end that some write.
            0 => break,
            n => n,
        };
        let own = all.get(8..long).ok_or("the file is damaged")?;
        found.push((four(all, 4)?, own));
        all = &all[long..];
    }
    Ok(found)
}
fn atom<'a>(all: &'a [u8], path: &[&[u8; 4]]) -> Result<&'a [u8]> {
    path.iter().try_fold(all, |all, name| {
        let found = atoms(all)?.into_iter().find(|a| a.0 == **name);
        let missing = || format!("it has no {}", String::from_utf8_lossy(*name));
        found.map(|a| a.1).ok_or_else(|| missing().into())
    })
}
/// A table with so many bytes in each row, behind its count at this place.
fn table(all: &[u8], at: usize, each: usize) -> Result<impl Iterator<Item = &[u8]>> {
    let count = big(all, at)? as usize;
    let long = count.checked_mul(each).filter(|_| count as u64 <= MOST);
    let rows = long.and_then(|l| all.get(at + 4..)?.get(..l));
    Ok(rows.ok_or("the file is damaged")?.chunks_exact(each))
}
/// Where the chunks of a track are, and how many samples are in each.
fn chunks(stbl: &[u8]) -> Result<Vec<(u64, u32)>> {
    let places: Vec<u64> = match atom(stbl, &[b"co64"]).ok() {
        Some(all) => table(all, 4, 8)?
            .map(|r| u64::from_be_bytes(r.try_into().unwrap_or_default()))
            .collect(),
        None => table(atom(stbl, &[b"stco"])?, 4, 4)?
            .map(|r| u32::from_be_bytes(r.try_into().unwrap_or_default()).into())
            .collect(),
    };
    let runs = table(atom(stbl, &[b"stsc"])?, 4, 12)?;
    let runs = runs.map(|r| Ok((big(r, 0)?, big(r, 4)?)));
    let runs = runs.collect::<Result<Vec<_>>>()?;
    let mut all = Vec::with_capacity(places.len());
    for (n, &(first, each)) in runs.iter().enumerate() {
        let next = runs
            .get(n + 1)
            .map_or(Some(places.len()), |r| (r.0 as usize).checked_sub(1));
        let own = (first as usize).checked_sub(1).zip(next);
        let own = own.and_then(|(from, to)| places.get(from..to));
        all.extend(
            own.ok_or("the file is damaged")?
                .iter()
                .map(|&at| (at, each)),
        );
    }
    Ok(all)
}
/// Where all pictures of a track are.
fn samples(stbl: &[u8]) -> Result<Vec<Part>> {
    let sizes = atom(stbl, &[b"stsz"])?;
    let (same, count) = (big(sizes, 4)?, big(sizes, 8)? as usize);
    if count as u64 > MOST {
        return Err("it has too many pictures".into());
    }
    let mut parts = Vec::new();
    for (mut at, each) in chunks(stbl)? {
        for _ in 0..(each as usize).min(count - parts.len()) {
            let long = match same {
                0 => big(sizes, 12 + 4 * parts.len())?,
                n => n,
            };
            parts.push(Part { at, long });
            at = at.checked_add(long.into()).ok_or("the file is damaged")?;
        }
    }
    match parts.len() == count {
        true => Ok(parts),
        false => Err("the file is damaged".into()),
    }
}
fn quicktime(file: &mut BufReader<File>, long: u64) -> Result<Movie> {
    let mut at = 0;
    let moov = loop {
        if at + 8 > long {
            return Err("it is no movie that can be read, or its end is missing".into());
        }
        let head = read(file, at, 8)?;
        let (size, ahead) = match big(&head, 0)? {
            0 => (long - at, 8),
            1 => (u64::from_be_bytes(four(&read(file, at + 8, 8)?, 0)?), 16),
            n => (n.into(), 8),
        };
        if size < ahead
            || !head[4..]
                .iter()
                .all(|c| (32..127).contains(c) || *c == 0xa9)
        {
            return Err("it is no movie that can be read".into());
        }
        if &head[4..] == b"moov" {
            let size = size.min(long - at) - ahead;
            if size > HEAD {
                return Err("what it says of itself is too long".into());
            }
            break read(file, at + ahead, size as usize)?;
        }
        at = at.checked_add(size).ok_or("the file is damaged")?;
    };
    let all = atoms(&moov)?;
    if all.iter().any(|a| &a.0 == b"cmov" || &a.0 == b"mvex") {
        return Err("it is packed in a way that cannot be read here".into());
    }
    let (mut movie, mut sounds, mut sound) = (None, false, None);
    for (_, track) in all.iter().filter(|a| &a.0 == b"trak") {
        let media = atom(track, &[b"mdia"])?;
        let kind = four::<4>(atom(media, &[b"hdlr"])?, 8)?;
        let clock = atom(media, &[b"mdhd"])?;
        let clock = big(clock, if clock.first() == Some(&1) { 20 } else { 12 })?;
        let Ok(stbl) = atom(media, &[b"minf", b"stbl"]) else {
            continue;
        };
        let about = atom(stbl, &[b"stsd"])?;
        let (code, own) = (four::<4>(about, 12)?, about.get(8..).unwrap_or_default());
        let short = |at: usize| four(own, at).map(u16::from_be_bytes);
        if &kind == b"vide" && movie.is_none() {
            let size = [u32::from(short(32)?), u32::from(short(34)?)];
            let codec = match &code {
                b"raw " if short(82)? == 24 => Codec::Raw(Raw::Rgb),
                b"raw " if short(82)? == 32 => Codec::Raw(Raw::Argb),
                b"2vuy" => Codec::Raw(Raw::Uyvy),
                b"yuv2" | b"yuvs" => Codec::Raw(Raw::Yuyv),
                b"jpeg" => Codec::Jpeg,
                b"png " => Codec::Png,
                other => Codec::Other(named(other)),
            };
            let parts = samples(stbl)?;
            let times = table(atom(stbl, &[b"stts"])?, 4, 8)?;
            let times = times.map(|r| Ok((u64::from(big(r, 0)?), big(r, 4)?)));
            let times = times.collect::<Result<Vec<_>>>()?;
            movie = Some(Movie {
                path: PathBuf::new(),
                size,
                pace: even(&times, clock)?,
                count: parts.len() as u64,
                codec,
                parts,
                sounds: false,
                sound: None,
            });
        } else if &kind == b"soun" && !sounds {
            sounds = true;
            let (channels, bits) = (short(24)?, short(26)?);
            let rate = u32::from(short(32)?);
            let bits = if &code == b"in24" { 24 } else { bits };
            let sample = match &code {
                b"sowt" => Some(Sample::Little(bits)),
                b"twos" | b"in24" if bits > 8 => Some(Sample::Big(bits)),
                _ => None,
            };
            let each = u32::from(channels) * u32::from(bits / 8);
            let sound_of = |sample| -> Result<Sound> {
                // Its samples are single moments, which lie one behind the other.
                let mut left = big(atom(stbl, &[b"stsz"])?, 8)?;
                let mut parts = vec![];
                for (at, count) in chunks(stbl)? {
                    let count = count.min(left);
                    left -= count;
                    let long = count.checked_mul(each).filter(|l| *l <= LARGE);
                    let long = long.ok_or("the file is damaged")?;
                    parts.push(Part { at, long });
                }
                Ok(Sound {
                    rate,
                    channels,
                    sample,
                    parts,
                })
            };
            let fits = matches!(bits, 16 | 24 | 32) && (1..=2).contains(&channels) && rate > 0;
            sound = sample.filter(|_| fits).map(sound_of).transpose()?;
        }
    }
    let movie = movie.ok_or("it has no pictures")?;
    Ok(Movie {
        sounds,
        sound,
        ..movie
    })
}
/// So many pictures in so many seconds. They have to come evenly, but for the last.
fn even(times: &[(u64, u32)], clock: u32) -> Result<Pace> {
    let most = times
        .iter()
        .max_by_key(|t| t.0)
        .ok_or("it has no pictures")?;
    let total = times.iter().map(|t| t.0).sum::<u64>();
    if most.1 == 0 || clock == 0 {
        return Err("the file is damaged".into());
    }
    let near = |t: &&(u64, u32)| t.1.abs_diff(most.1) <= 1 + most.1 / 50;
    let same = times.iter().filter(near).map(|t| t.0).sum::<u64>();
    if total - same > 1 {
        return Err("its pictures do not come evenly, which cannot be followed yet".into());
    }
    // Some cannot write their pace exactly, and mean the usual ones.
    let mean = |t: &(u64, u32)| t.0 as f64 * f64::from(t.1);
    let all = times.iter().filter(near).map(mean).sum::<f64>();
    let own = f64::from(clock) * same as f64 / all;
    let usual = [24_000, 30_000, 60_000, 120_000].map(|n| [n, 1_001]);
    let whole = [own.round() as u32, 1];
    let mut known = usual.into_iter().chain([whole]);
    let near = |p: &Pace| (f64::from(p[0]) / f64::from(p[1]) - own).abs() < own * 2e-4;
    Ok(known.find(near).unwrap_or([clock, most.1]))
}

fn avi(file: &mut BufReader<File>, long: u64) -> Result<Movie> {
    let (mut movie, mut sound) = (None::<Movie>, None::<(usize, Option<Sound>)>);
    let (mut tracks, mut video) = (0usize, 0usize);
    let mut open = vec![(12u64, long)];
    // Whatever is inside a list comes ahead of what follows it.
    let mut steps = 0;
    while let Some((at, end)) = open.pop() {
        steps += 1;
        if steps > 8 * MOST {
            return Err("the file is damaged".into());
        }
        if at + 8 > end {
            continue;
        }
        let head = read(file, at, 12.min((end - at) as usize))?;
        let size = u64::from(little(&head, 4)?);
        let next = at + 8 + size + size % 2;
        open.push((next, end));
        match &head[..4] {
            b"RIFF" | b"LIST" if head.len() == 12 => {
                open.push((at + 12, (at + 8 + size).min(end)));
            }
            b"strh" if size >= 36 => {
                let own = read(file, at + 8, 36)?;
                let format = read(file, next, 8)?;
                let long = little(&format, 4)?.min(4_096) as usize;
                let format = read(file, next + 8, long)?;
                let track = tracks;
                tracks += 1;
                if &own[..4] == b"vids" && movie.is_none() {
                    video = track;
                    let (down, up) = (little(&own, 20)?, little(&own, 24)?);
                    if down == 0 || up == 0 {
                        return Err("the file is damaged".into());
                    }
                    let high = little(&format, 8)? as i32;
                    let code = four::<4>(&format, 16)?;
                    let bits = little(&format, 12)? >> 16;
                    let codec = match &code {
                        [0, 0, 0, 0] if bits == 24 => Codec::Raw(Raw::Bgr(false, high < 0)),
                        [0, 0, 0, 0] if bits == 32 => Codec::Raw(Raw::Bgr(true, high < 0)),
                        b"UYVY" | b"2vuy" => Codec::Raw(Raw::Uyvy),
                        b"YUY2" => Codec::Raw(Raw::Yuyv),
                        b"MJPG" | b"mjpg" => Codec::Jpeg,
                        b"MPNG" | b"png " => Codec::Png,
                        [0, 0, 0, 0] => Codec::Other(format!("{bits} bits")),
                        other => Codec::Other(named(other)),
                    };
                    movie = Some(Movie {
                        path: PathBuf::new(),
                        size: [little(&format, 4)?, high.unsigned_abs()],
                        pace: [up, down],
                        count: 0,
                        codec,
                        parts: vec![],
                        sounds: false,
                        sound: None,
                    });
                } else if &own[..4] == b"auds" && sound.is_none() {
                    let [kind, channels] = [0, 2].map(|n| four(&format, n).map(u16::from_le_bytes));
                    let (rate, bits) = (little(&format, 4)?, little(&format, 12)? >> 16);
                    let sample = match (kind?, bits) {
                        (1, 16 | 24) => Some(Sample::Little(bits as u16)),
                        (3, 32) => Some(Sample::Float),
                        _ => None,
                    };
                    let channels = channels?;
                    let fits = (1..=2).contains(&channels) && rate > 0;
                    let own = sample.filter(|_| fits).map(|sample| Sound {
                        rate,
                        channels,
                        sample,
                        parts: vec![],
                    });
                    sound = Some((track, own));
                }
            }
            &[a, b, c, d, ..] if a.is_ascii_digit() && b.is_ascii_digit() => {
                let track = usize::from(a - b'0') * 10 + usize::from(b - b'0');
                let part = Part {
                    at: at + 8,
                    long: little(&head, 4)?,
                };
                if let Some(movie) = &mut movie
                    && track == video
                    && matches!(&[c, d], b"dc" | b"db")
                {
                    // An empty one shows the last picture again.
                    let last = movie.parts.last().copied().unwrap_or_default();
                    movie.parts.push(if part.long == 0 { last } else { part });
                    if movie.parts.len() as u64 > MOST {
                        return Err("it has too many pictures".into());
                    }
                }
                if let Some((own, Some(sound))) = &mut sound
                    && track == *own
                    && &[c, d] == b"wb"
                {
                    sound.parts.push(part);
                }
            }
            _ => {}
        }
    }
    let movie = movie.ok_or("it has no pictures")?;
    Ok(Movie {
        count: movie.parts.len() as u64,
        sounds: sound.is_some(),
        sound: sound.and_then(|s| s.1),
        ..movie
    })
}

impl Movie {
    /// Whether its pictures can be read without another program.
    pub fn is_own(&self) -> bool {
        !matches!(self.codec, Codec::Other(_))
    }
    /// One picture, from the open file.
    fn picture(&self, file: &mut File, n: u64) -> Result<Picture> {
        let part = self
            .parts
            .get(n as usize)
            .ok_or("there is no such picture")?;
        if part.long == 0 || part.long > LARGE {
            return Err("a picture is missing".into());
        }
        let bytes = read(file, part.at, part.long as usize)?;
        match &self.codec {
            Codec::Raw(raw) => self.raw(*raw, &bytes),
            Codec::Jpeg => jpeg(&bytes),
            Codec::Png => {
                let own = eframe::icon_data::from_png_bytes(&bytes).map_err(|e| e.to_string())?;
                Ok(Picture {
                    size: [own.width, own.height],
                    pixels: own.rgba,
                })
            }
            Codec::Other(name) => Err(format!("{name} cannot be read here").into()),
        }
    }
    fn raw(&self, raw: Raw, bytes: &[u8]) -> Result<Picture> {
        let [wide, high] = self.size.map(|n| n as usize);
        let each = match raw {
            Raw::Rgb | Raw::Bgr(false, _) => 3,
            Raw::Argb | Raw::Bgr(true, _) => 4,
            Raw::Uyvy | Raw::Yuyv => 2,
        };
        let row = match raw {
            Raw::Bgr(..) => (wide * each).next_multiple_of(4),
            Raw::Uyvy | Raw::Yuyv => wide.next_multiple_of(2) * 2,
            // Some leave room behind each row.
            _ => (bytes.len() / high).max(wide * each),
        };
        if bytes.len() < row * high {
            return Err("a picture is cut short".into());
        }
        let mut pixels = Vec::with_capacity(wide * high * 4);
        for y in 0..high {
            let y = if matches!(raw, Raw::Bgr(_, false)) {
                high - 1 - y
            } else {
                y
            };
            let row = &bytes[y * row..][..row];
            for x in 0..wide {
                let own = match raw {
                    Raw::Rgb => [row[x * 3], row[x * 3 + 1], row[x * 3 + 2]],
                    Raw::Argb => [row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]],
                    Raw::Bgr(..) => [row[x * each + 2], row[x * each + 1], row[x * each]],
                    Raw::Uyvy | Raw::Yuyv => {
                        let pair = &row[x / 2 * 4..][..4];
                        let (y, u, v) = match raw {
                            Raw::Uyvy => (pair[x % 2 * 2 + 1], pair[0], pair[2]),
                            _ => (pair[x % 2 * 2], pair[1], pair[3]),
                        };
                        color(y, u, v, high > 576)
                    }
                };
                pixels.extend(own);
                pixels.push(255);
            }
        }
        Ok(Picture {
            size: self.size,
            pixels,
        })
    }
    /// Writes its sound into a new file. Through `ffmpeg` if it is packed.
    pub fn write_sound(&self, to: &Path) -> Result<()> {
        if !self.sounds {
            return Err("the movie has no sound".into());
        }
        let Some(sound) = &self.sound else {
            let program = ffmpeg().ok_or(MISSING)?;
            let mut own = Command::new(program);
            own.args(["-v", "error", "-nostdin", "-n"])
                .args(LOCAL)
                .arg("-i")
                .arg(&self.path);
            own.args(["-map", "0:a:0", "-vn", "-c:a", "pcm_s24le"])
                .arg(to);
            let own = own.stdin(Stdio::null()).stdout(Stdio::null());
            let done = own.stderr(Stdio::null()).status()?;
            return match done.success() && to.is_file() {
                true => Ok(()),
                false => Err("ffmpeg could not take the sound out of the movie".into()),
            };
        };
        let (bits, float) = match sound.sample {
            Sample::Little(bits) | Sample::Big(bits) => (bits, false),
            Sample::Float => (32, true),
        };
        let spec = hound::WavSpec {
            channels: sound.channels,
            sample_rate: sound.rate,
            bits_per_sample: bits,
            sample_format: match float {
                true => hound::SampleFormat::Float,
                false => hound::SampleFormat::Int,
            },
        };
        let file = File::options().write(true).create_new(true).open(to)?;
        let mut wav = hound::WavWriter::new(BufWriter::new(file), spec)?;
        let mut from = File::open(&self.path)?;
        let each = usize::from(bits / 8);
        for part in sound.parts.iter().filter(|p| p.long <= LARGE) {
            let bytes = read(&mut from, part.at, part.long as usize)?;
            for own in bytes.chunks_exact(each) {
                if float {
                    wav.write_sample(f32::from_le_bytes(four(own, 0)?))?;
                    continue;
                }
                let mut wide = [0; 4];
                match sound.sample {
                    Sample::Big(_) => wide[..each].copy_from_slice(own),
                    _ => wide[..each]
                        .iter_mut()
                        .zip(own.iter().rev())
                        .for_each(|(a, b)| *a = *b),
                }
                wav.write_sample(i32::from_be_bytes(wide) >> (32 - u32::from(bits)))?;
            }
        }
        wav.flush()?;
        wav.finalize()?;
        Ok(())
    }
}
fn color(y: u8, u: u8, v: u8, large: bool) -> [u8; 3] {
    let (y, u, v) = (
        (f32::from(y) - 16.) * 1.164,
        f32::from(u) - 128.,
        f32::from(v) - 128.,
    );
    // Large pictures have other shares of the colors than small ones.
    let [a, b, c, d] = match large {
        true => [1.793, 0.213, 0.533, 2.112],
        false => [1.596, 0.392, 0.813, 2.017],
    };
    [y + a * v, y - b * u - c * v, y + d * u].map(|x| x.clamp(0., 255.) as u8)
}
fn jpeg(bytes: &[u8]) -> Result<Picture> {
    let how = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(WIDE as usize)
        .set_max_height(WIDE as usize);
    let mut own = JpegDecoder::new_with_options(ZCursor::new(bytes), how);
    let pixels = own
        .decode()
        .map_err(|e| format!("a picture is damaged: {e:?}"))?;
    let about = own.info().ok_or("a picture is damaged")?;
    let size = [u32::from(about.width), u32::from(about.height)];
    match pixels.len() == size[0] as usize * size[1] as usize * 4 {
        true => Ok(Picture { size, pixels }),
        false => Err("a picture is damaged".into()),
    }
}

pub const MISSING: &str = "This movie needs the ffmpeg program, which is not on this computer. \
                           Install it, and take the video track offline and online again";
/// Whatever a movie says, nothing is fetched from elsewhere.
const LOCAL: [&str; 2] = ["-protocol_whitelist", "file,pipe"];
/// The program of the user, if there is one.
pub fn ffmpeg() -> Option<PathBuf> {
    let name = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    let named = std::env::var_os("PATH").unwrap_or_default();
    // Programs that are started from the desktop of a Mac do not know of these.
    let more = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    let mut all = std::env::split_paths(&named).chain(more);
    all.find_map(|folder| {
        let file = folder.join(&name);
        (folder.is_absolute() && file.is_file()).then_some(file)
    })
}
/// Reads pictures of one movie, one after the other or anywhere.
pub struct Reader {
    pub movie: Movie,
    file: File,
    /// The program, what it writes, and the number of its next picture.
    program: Option<(Child, ChildStdout, u64)>,
}
impl Reader {
    pub fn new(movie: Movie) -> Result<Self> {
        Ok(Self {
            file: File::open(&movie.path)?,
            movie,
            program: None,
        })
    }
    fn end(&mut self) {
        if let Some((mut child, out, _)) = self.program.take() {
            drop(out);
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    pub fn picture(&mut self, n: u64) -> Result<Picture> {
        if self.movie.is_own() {
            return self.movie.picture(&mut self.file, n);
        }
        let [wide, high] = self.movie.size;
        let less = high.min(HIGH);
        let size = [(wide * less / high).max(2) & !1, less.max(2) & !1];
        // A little ahead is sooner there by going on.
        let near = |next: u64| (next..next + 24).contains(&n);
        if !self.program.as_ref().is_some_and(|p| near(p.2)) {
            self.end();
            let [up, down] = self.movie.pace.map(f64::from);
            // Half a picture earlier, so that no rounding leaves it out.
            let from = ((n as f64 - 0.5) * down / up).max(0.);
            let mut own = Command::new(ffmpeg().ok_or(MISSING)?);
            own.args(["-v", "error", "-nostdin"]).args(LOCAL);
            own.args(["-ss", &format!("{from:.6}"), "-i"]);
            own.arg(&self.movie.path);
            let scale = format!("scale={}:{}", size[0], size[1]);
            own.args(["-map", "0:v:0", "-an", "-sn", "-vf", &scale]);
            own.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
            let own = own.stdin(Stdio::null()).stdout(Stdio::piped());
            let mut child = own.stderr(Stdio::null()).spawn()?;
            let out = child.stdout.take().ok_or("ffmpeg does not answer")?;
            self.program = Some((child, out, n));
        }
        let mut pixels = vec![0; size[0] as usize * size[1] as usize * 4];
        while let Some((_, out, next)) = &mut self.program {
            if out.read_exact(&mut pixels).is_err() {
                self.end();
                let why = format!("ffmpeg cannot read picture {n} of the movie");
                return Err(why.into());
            }
            *next += 1;
            if *next > n {
                return Ok(Picture { size, pixels });
            }
        }
        Err("ffmpeg does not answer".into())
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.end();
    }
}
