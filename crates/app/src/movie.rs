//! Movies: what QuickTime, MP4 and AVI files hold, and their pictures. Reads as little as
//! possible, with an end to everything that a file can ask for, and never writes.
//!
//! Uncompressed pictures, Motion JPEG and PNG are decoded here. All others go through the
//! `ffmpeg` program of the user, if there is one.
pub mod bounce;
pub mod optimize;
use brotools_engine::{
    Result,
    video::{Pace, Timing},
};
use std::{
    cell::Cell,
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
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
/// Bytes of all tables of one file together, and what each atom costs of that.
const ROOM: u64 = 512 << 20;
const ATOM: u64 = 64;
/// Frames of sound that are held at a time.
const BLOCK: usize = 1 << 16;
/// So long `ffmpeg` may say nothing.
const LIMIT: Duration = Duration::from_secs(10);
/// No track begins later or lasts longer, in seconds.
const LONG: f64 = 1e6;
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
/// How a track lies in the movie, in seconds: how late it begins, what of it is left out
/// ahead, and how long it is, unless it goes to its end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Lies {
    late: f64,
    skip: f64,
    long: Option<f64>,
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
    pub timing: Option<Arc<Timing>>,
    pub count: u64,
    pub codec: Codec,
    parts: Vec<Part>,
    /// Seconds from the beginning of the movie to its first picture.
    pub late: f64,
    /// For `ffmpeg`: when the first picture of all is, how many are left out ahead, and what
    /// kind of file it is.
    first: f64,
    skip: u64,
    kind: &'static str,
    /// Where the sound lies, if there is any, with its channels, and what of it can be read
    /// here.
    heard: Option<(Lies, u16)>,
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
        let heard = movie.heard.map(|h| h.0).unwrap_or_default();
        let times = [heard.late, heard.skip, heard.long.unwrap_or(0.)];
        let times = times.into_iter().chain([movie.late, movie.first.abs()]);
        if !times.into_iter().all(|t| (0. ..=LONG).contains(&t)) {
            return Err(EDITS.into());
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

/// What reading the head of a file may still cost.
struct Room(Cell<u64>);
impl Room {
    fn spend(&self, cost: u64) -> Result<()> {
        let left = self.0.get().checked_sub(cost);
        self.0.set(left.ok_or("its tables are too large")?);
        Ok(())
    }
}
/// The atoms in this one, by their names.
struct Atoms<'a>(&'a [u8], &'a Room);
impl<'a> Iterator for Atoms<'a> {
    type Item = Result<([u8; 4], &'a [u8])>;
    fn next(&mut self) -> Option<Self::Item> {
        let all = self.0;
        // An end that some write.
        if all.len() < 8 || all[..4] == [0; 4] {
            return None;
        }
        self.0 = &[];
        let mut one = || {
            self.1.spend(ATOM)?;
            let long = big(all, 0)? as usize;
            let own = all.get(8..long).ok_or("the file is damaged")?;
            self.0 = &all[long..];
            Ok((four(all, 4)?, own))
        };
        Some(one())
    }
}
fn find<'a>(all: &'a [u8], name: &[u8; 4], room: &'a Room) -> Result<Option<&'a [u8]>> {
    for one in Atoms(all, room) {
        let (own, inside) = one?;
        if own == *name {
            return Ok(Some(inside));
        }
    }
    Ok(None)
}
fn atom<'a>(all: &'a [u8], path: &[&[u8; 4]], room: &'a Room) -> Result<&'a [u8]> {
    path.iter().try_fold(all, |all, name| {
        let missing = || format!("it has no {}", String::from_utf8_lossy(*name));
        find(all, name, room)?.ok_or_else(|| missing().into())
    })
}
/// A table with so many bytes in each row, behind its count at this place.
fn table<'a>(
    all: &'a [u8],
    at: usize,
    each: usize,
    room: &Room,
) -> Result<impl Iterator<Item = &'a [u8]>> {
    let count = big(all, at)? as usize;
    // As they are kept, which takes more than in the file.
    room.spend(count as u64 * 16)?;
    let long = count.checked_mul(each);
    let rows = long.and_then(|l| all.get(at + 4..)?.get(..l));
    Ok(rows.ok_or("the file is damaged")?.chunks_exact(each))
}
/// Where the chunks of a track are, and how many samples are in each.
fn chunks(stbl: &[u8], room: &Room) -> Result<Vec<(u64, u32)>> {
    let places: Vec<u64> = match find(stbl, b"co64", room)? {
        Some(all) => table(all, 4, 8, room)?
            .map(|r| u64::from_be_bytes(r.try_into().unwrap_or_default()))
            .collect(),
        None => table(atom(stbl, &[b"stco"], room)?, 4, 4, room)?
            .map(|r| u32::from_be_bytes(r.try_into().unwrap_or_default()).into())
            .collect(),
    };
    let runs = table(atom(stbl, &[b"stsc"], room)?, 4, 12, room)?;
    let runs = runs.map(|r| Ok((big(r, 0)?, big(r, 4)?)));
    let runs = runs.collect::<Result<Vec<_>>>()?;
    // Another table beside that of the places.
    room.spend(places.len() as u64 * 16)?;
    let mut all = Vec::with_capacity(places.len());
    for (n, &(first, each)) in runs.iter().enumerate() {
        let next = runs
            .get(n + 1)
            .map_or(Some(places.len()), |r| (r.0 as usize).checked_sub(1));
        let own = (first as usize).checked_sub(1).zip(next);
        // Each run begins behind the last one, so no chunk comes twice.
        let own = own.filter(|(from, _)| *from == all.len());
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
fn samples(stbl: &[u8], room: &Room) -> Result<Vec<Part>> {
    let sizes = atom(stbl, &[b"stsz"], room)?;
    let (same, count) = (big(sizes, 4)?, big(sizes, 8)? as usize);
    room.spend(count as u64 * 16)?;
    if count as u64 > MOST {
        return Err("it has too many pictures".into());
    }
    // What each of them says of itself has to be there before there is room for any.
    if same == 0 && sizes.len() < 12 + 4 * count {
        return Err("the file is damaged".into());
    }
    let mut parts = Vec::with_capacity(count);
    for (mut at, each) in chunks(stbl, room)? {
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
    let room = &Room(Cell::new(ROOM));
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
            let size = size.min(long - at).checked_sub(ahead);
            let size = size.ok_or("the file is cut short")?;
            if size > HEAD {
                return Err("what it says of itself is too long".into());
            }
            room.spend(size)?;
            break read(file, at + ahead, size as usize)?;
        }
        at = at.checked_add(size).ok_or("the file is damaged")?;
    };
    if find(&moov, b"mvex", room)?.is_some() {
        return Err("choose File → Import → Optimized Movie for a fragmented MP4".into());
    }
    if find(&moov, b"cmov", room)?.is_some() {
        return Err("it is packed in a way that cannot be read here".into());
    }
    let times = |all: &[u8]| big(all, if all.first() == Some(&1) { 20 } else { 12 });
    let whole = find(&moov, b"mvhd", room)?.map_or(Ok(1), times)?;
    let (mut movie, mut heard, mut sound) = (None, None, None);
    for one in Atoms(&moov, room) {
        let (name, track) = one?;
        if &name != b"trak" {
            continue;
        }
        let media = atom(track, &[b"mdia"], room)?;
        let kind = four::<4>(atom(media, &[b"hdlr"], room)?, 8)?;
        let clock = times(atom(media, &[b"mdhd"], room)?)?;
        let edits = find(track, b"edts", room)?;
        let edits = edits.map(|e| find(e, b"elst", room)).transpose()?.flatten();
        let lies = edits.map_or(Ok(Lies::default()), |e| lies(e, whole, clock, room))?;
        let Ok(stbl) = atom(media, &[b"minf", b"stbl"], room) else {
            continue;
        };
        let about = atom(stbl, &[b"stsd"], room)?;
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
            let mut parts = samples(stbl, room)?;
            let runs = table(atom(stbl, &[b"stts"], room)?, 4, 8, room)?;
            let runs = runs.map(|r| Ok((u64::from(big(r, 0)?), big(r, 4)?)));
            let runs = runs.collect::<Result<Vec<_>>>()?;
            let pace = nominal(&runs, clock)?;
            let variable = runs.iter().any(|r| r.1 != runs[0].1);
            if runs.iter().map(|r| r.0).sum::<u64>() != parts.len() as u64 {
                return Err("its picture timing table does not match its samples".into());
            }
            // Pictures that are packed one by another come later than they lie there.
            let composition = find(stbl, b"ctts", room)?;
            let mut first = match composition {
                // The newer kind can also say that one comes sooner.
                Some(all) if big(all, 4)? > 0 && all[0] == 1 => {
                    f64::from(big(all, 12)? as i32) / f64::from(clock)
                }
                Some(all) if big(all, 4)? > 0 => f64::from(big(all, 12)?) / f64::from(clock),
                _ => 0.,
            };
            let speed = f64::from(pace[0]) / f64::from(pace[1]);
            let skip = (lies.skip - first) * speed;
            // Without an edit list the first picture is where it says.
            let late = if lies == Lies::default() {
                0.
            } else {
                lies.late
            };
            let skip = if lies == Lies::default() { 0. } else { skip };
            let (skip, count, timing) = if variable {
                room.spend((parts.len() as u64 + 1) * 8)?;
                let mut boundaries = Vec::with_capacity(parts.len() + 1);
                boundaries.push(0u64);
                for (repeat, duration) in runs {
                    for _ in 0..repeat {
                        let ticks = boundaries.last().copied().unwrap_or(0) + u64::from(duration);
                        boundaries.push(ticks);
                    }
                }
                if let Some(all) = composition
                    && big(all, 4)? > 0
                {
                    first =
                        present(all, &mut parts, &mut boundaries, room)? as f64 / f64::from(clock);
                }
                let tick = if lies == Lies::default() {
                    0.
                } else {
                    ((lies.skip - first) * f64::from(clock)).round()
                };
                if tick < 0. {
                    return Err(EDITS.into());
                }
                let from = tick as u64;
                let skip = boundaries.binary_search(&from).map_err(|_| EDITS)?;
                let last = match lies.long {
                    None => parts.len(),
                    Some(length) => {
                        let end = from.saturating_add((length * f64::from(clock)).round() as u64);
                        // The duration in the edit list has the coarser movie timescale.
                        let tolerance = u64::from(clock).div_ceil(u64::from(whole.max(1)));
                        // A final B-frame may decode with a longer duration than
                        // the presentation interval left by the movie edit list.
                        let last = parts.len();
                        if last > 0
                            && end > boundaries[last - 1]
                            && end.saturating_add(tolerance) < boundaries[last]
                        {
                            boundaries[last] = end;
                        }
                        let i = boundaries.partition_point(|&t| t < end);
                        [i.saturating_sub(1), i]
                            .into_iter()
                            .filter(|&n| n > skip && n < boundaries.len())
                            .min_by_key(|&n| boundaries[n].abs_diff(end))
                            .filter(|&n| boundaries[n].abs_diff(end) <= tolerance)
                            .ok_or(EDITS)?
                    }
                };
                boundaries.truncate(last + 1);
                boundaries.drain(..skip);
                boundaries.iter_mut().for_each(|t| *t -= from);
                let timing = Timing { clock, boundaries };
                let count = (last - skip) as u64;
                if !timing.valid(count) {
                    return Err("invalid variable frame timing".into());
                }
                (skip as u64, count, Some(Arc::new(timing)))
            } else {
                if skip < -0.1 || (skip - skip.round()).abs() > 0.1 {
                    return Err(EDITS.into());
                }
                let skip = skip.max(0.).round() as u64;
                let left = (parts.len() as u64).saturating_sub(skip);
                let count = lies
                    .long
                    .map_or(left, |l| left.min((l * speed).round() as u64));
                (skip, count, None)
            };
            parts.drain(..(skip as usize).min(parts.len()));
            parts.truncate(count as usize);
            movie = Some(Movie {
                path: PathBuf::new(),
                size,
                pace,
                count,
                codec,
                parts,
                late,
                first,
                skip,
                kind: "mov",
                timing,
                heard: None,
                sound: None,
            });
        } else if &kind == b"soun" && heard.is_none() {
            let (channels, bits) = (short(24)?, short(26)?);
            let rate = u32::from(short(32)?);
            heard = Some((lies, channels.clamp(1, 2)));
            let bits = if &code == b"in24" { 24 } else { bits };
            // This kind says in a part of its own that its small end comes first.
            let turned = own.windows(6).any(|w| w == b"enda\0\x01");
            let sample = match &code {
                b"sowt" => Some(Sample::Little(bits)),
                b"in24" if turned => Some(Sample::Little(bits)),
                b"twos" | b"in24" if bits > 8 => Some(Sample::Big(bits)),
                _ => None,
            };
            let each = u32::from(channels) * u32::from(bits / 8);
            let sound_of = |sample| -> Result<Sound> {
                // Its samples are single moments, which lie one behind the other.
                let mut left = big(atom(stbl, &[b"stsz"], room)?, 8)?;
                let all = chunks(stbl, room)?;
                room.spend(all.len() as u64 * 16)?;
                let mut parts = Vec::with_capacity(all.len());
                for (at, count) in all {
                    let count = count.min(left);
                    left -= count;
                    let long = count.checked_mul(each).ok_or("the file is damaged")?;
                    parts.push(Part { at, long });
                }
                if left > 0 {
                    return Err("some of its sound is missing".into());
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
        heard,
        sound,
        ..movie
    })
}
const EDITS: &str = "it is put together in a way that cannot be followed yet";
/// A track can begin late, and leave something out at both ends. Anything else that an edit
/// list can say is refused.
fn lies(own: &[u8], whole: u32, clock: u32, room: &Room) -> Result<Lies> {
    let wide = own.first() == Some(&1);
    let mut found = Lies::default();
    let mut there = false;
    if whole == 0 || clock == 0 {
        return Err("the file is damaged".into());
    }
    for row in table(own, 4, if wide { 20 } else { 12 }, room)? {
        let (long, from, speed) = match wide {
            true => (
                u64::from_be_bytes(four(row, 0)?),
                i64::from_be_bytes(four(row, 8)?),
                big(row, 16)?,
            ),
            false => (
                big(row, 0)?.into(),
                i32::from_be_bytes(four(row, 4)?).into(),
                big(row, 8)?,
            ),
        };
        let long = long as f64 / f64::from(whole);
        match from {
            _ if there || speed != 1 << 16 => return Err(EDITS.into()),
            -1 => found.late += long,
            0.. => {
                there = true;
                found.skip = from as f64 / f64::from(clock);
                found.long = (long > 0.).then_some(long);
            }
            _ => return Err(EDITS.into()),
        }
    }
    match there {
        true => Ok(found),
        false => Err(EDITS.into()),
    }
}
/// Composition times are relative to decoding times. Sort the samples and
/// their offsets together, retaining the final displayed sample's own duration.
/// External decoders already emit presentation order. Native decoders need
/// this same permutation of file locations for each random-access request.
fn present(all: &[u8], parts: &mut [Part], bounds: &mut [u64], room: &Room) -> Result<i64> {
    if all[0] > 1 {
        return Err(EDITS.into());
    }
    room.spend(parts.len() as u64 * 32)?;
    let mut pictures = Vec::with_capacity(parts.len());
    for row in table(all, 4, 8, room)? {
        let n = big(row, 0)? as usize;
        let at = pictures.len();
        if n == 0 || n > parts.len() - at {
            return Err(EDITS.into());
        }
        let offset = big(row, 4)?;
        let offset = if all[0] == 1 {
            i64::from(offset as i32)
        } else {
            i64::from(offset)
        };
        for i in at..at + n {
            let presentation = i64::try_from(bounds[i])?.checked_add(offset).ok_or(EDITS)?;
            pictures.push((presentation, parts[i], bounds[i + 1] - bounds[i]));
        }
    }
    if pictures.len() != parts.len() {
        return Err(EDITS.into());
    }
    pictures.sort_unstable_by_key(|p| p.0);
    let first = pictures.first().ok_or(EDITS)?.0;
    let duration = pictures.last().ok_or(EDITS)?.2;
    for (i, (time, part, _)) in pictures.into_iter().enumerate() {
        bounds[i] = time.abs_diff(first);
        if i > 0 && bounds[i] == bounds[i - 1] {
            return Err("two pictures have the same presentation time".into());
        }
        parts[i] = part;
    }
    bounds[parts.len()] = bounds[parts.len() - 1].checked_add(duration).ok_or(EDITS)?;
    Ok(first)
}

/// Nominal frame rate for display. Variable-rate timelines use the exact boundaries.
fn nominal(times: &[(u64, u32)], clock: u32) -> Result<Pace> {
    let most = times
        .iter()
        .max_by_key(|t| t.0)
        .ok_or("it has no pictures")?;
    if times.iter().any(|t| t.0 == 0 || t.1 == 0) || clock == 0 {
        return Err("the file is damaged".into());
    }
    let near = |t: &&(u64, u32)| t.1.abs_diff(most.1) <= 1 + most.1 / 50;
    let same = times.iter().filter(near).map(|t| t.0).sum::<u64>();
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
    let (mut movie, mut sound) = (None::<Movie>, None::<(usize, Lies, u16, Option<Sound>)>);
    let room = Room(Cell::new(ROOM));
    let (mut tracks, mut video) = (0usize, 0usize);
    let mut open = vec![(12u64, long)];
    // Whatever is inside a list comes ahead of what follows it.
    while let Some((at, end)) = open.pop() {
        room.spend(8)?;
        if at + 8 > end {
            continue;
        }
        let head = read(file, at, 12.min((end - at) as usize))?;
        let size = u64::from(little(&head, 4)?);
        let next = at + 8 + size + size % 2;
        open.push((next, end));
        match &head[..4] {
            b"RIFF" | b"LIST" if head.len() == 12 => {
                room.spend(32)?;
                open.push((at + 12, (at + 8 + size).min(end)));
            }
            b"strh" if size >= 36 => {
                let own = read(file, at + 8, 36)?;
                let format = read(file, next, 8)?;
                let long = little(&format, 4)?.min(4_096) as usize;
                let format = read(file, next + 8, long)?;
                let track = tracks;
                // Both can begin later than the file does.
                let (scale, speed) = (little(&own, 20)?, little(&own, 24)?);
                let late = f64::from(little(&own, 28)?) * f64::from(scale);
                let late = late / f64::from(speed.max(1));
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
                        late,
                        first: 0.,
                        skip: 0,
                        kind: "avi",
                        timing: None,
                        heard: None,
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
                    let lies = Lies {
                        late,
                        ..Lies::default()
                    };
                    sound = Some((track, lies, channels.clamp(1, 2), own));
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
                    // As these grow, there are two of them for a moment.
                    room.spend(32)?;
                    movie.parts.push(if part.long == 0 { last } else { part });
                    if movie.parts.len() as u64 > MOST {
                        return Err("it has too many pictures".into());
                    }
                }
                if let Some((own, _, _, Some(sound))) = &mut sound
                    && track == *own
                    && &[c, d] == b"wb"
                {
                    room.spend(32)?;
                    sound.parts.push(part);
                }
            }
            _ => {}
        }
    }
    let movie = movie.ok_or("it has no pictures")?;
    Ok(Movie {
        count: movie.parts.len() as u64,
        heard: sound.as_ref().map(|s| (s.1, s.2)),
        sound: sound.and_then(|s| s.3),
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
            Codec::Jpeg => self.jpeg(&bytes),
            Codec::Png => {
                // Its first part has to be the one that says this.
                if bytes.get(12..16) != Some(b"IHDR") {
                    return Err("a picture is damaged".into());
                }
                let size = [big(&bytes, 16)?, big(&bytes, 20)?];
                // Finer ones take twice the room until they are done.
                let each = if bytes.get(24) == Some(&16) { 8 } else { 4 };
                self.fits(size, each)?;
                let own = eframe::icon_data::from_png_bytes(&bytes).map_err(|e| e.to_string())?;
                let picture = Picture {
                    size: [own.width, own.height],
                    pixels: own.rgba,
                };
                Self::checked(picture, size)
            }
            Codec::Other(name) => Err(format!("{name} cannot be read here").into()),
        }
    }
    /// A picture is as large as its track says, but for what fills up its blocks, or half as
    /// high with one of two fields. Nothing is made room for before that is known.
    fn fits(&self, size: [u32; 2], each: u64) -> Result<()> {
        // The sides first, as what they make together may be beyond any number.
        let sides = !size.contains(&0) && size[0].max(size[1]) <= WIDE;
        let small = || u64::from(size[0]) * u64::from(size[1]) * each <= LARGE.into();
        if !sides || !small() {
            return Err("a picture is too large".into());
        }
        let [wide, high] = self.size;
        let near = |own: u32, wanted: u32| (wanted..wanted + 16).contains(&own);
        let fits = near(size[0], wide) && (near(size[1], high) || near(size[1], high.div_ceil(2)));
        fits.then_some(())
            .ok_or("a picture has another size than the movie".into())
    }
    /// It came out as it said ahead, which was found to fit.
    fn checked(own: Picture, size: [u32; 2]) -> Result<Picture> {
        let long = size[0] as usize * size[1] as usize * 4;
        let fits = own.size == size && own.pixels.len() == long;
        fits.then_some(own).ok_or("a picture is damaged".into())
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
    fn jpeg(&self, bytes: &[u8]) -> Result<Picture> {
        let how = DecoderOptions::default()
            .jpeg_set_out_colorspace(ColorSpace::RGBA)
            .set_max_width(WIDE as usize)
            .set_max_height(WIDE as usize);
        let mut own = JpegDecoder::new_with_options(ZCursor::new(bytes), how);
        let damaged = |e| format!("a picture is damaged: {e:?}");
        own.decode_headers().map_err(damaged)?;
        let about = own.info().ok_or("a picture is damaged")?;
        let size = [u32::from(about.width), u32::from(about.height)];
        self.fits(size, 4)?;
        let pixels = own.decode().map_err(damaged)?;
        Self::checked(Picture { size, pixels }, size)
    }
    /// Seconds from the beginning of the movie to its sound. None if there is none.
    pub fn sound_late(&self) -> Option<f64> {
        self.heard.map(|h| h.0.late)
    }
    /// Writes its sound into an empty file at this rate, whole or not at all.
    pub fn write_sound(&self, hz: u32, to: File, stop: &Arc<Stop>) -> Result<()> {
        let (lies, channels) = self.heard.ok_or("the movie has no sound")?;
        let own = self.sound.as_ref().filter(|s| s.rate == hz);
        let frames = |seconds: f64| (seconds * f64::from(hz)).round() as u64;
        let (skip, long) = (frames(lies.skip), lies.long.map(frames));
        let (bits, float) = match own.map(|s| s.sample) {
            Some(Sample::Little(bits) | Sample::Big(bits)) => (bits, false),
            Some(Sample::Float) | None => (32, true),
        };
        let spec = hound::WavSpec {
            channels,
            sample_rate: hz,
            bits_per_sample: bits,
            sample_format: match float {
                true => hound::SampleFormat::Float,
                false => hound::SampleFormat::Int,
            },
        };
        let each = usize::from(bits / 8) * usize::from(channels);
        let mut parts = match own {
            Some(sound) => {
                // All of it is looked at before anything is written.
                let whole = |p: &Part| (p.long as usize).is_multiple_of(each);
                let there = sound.parts.iter().map(|p| u64::from(p.long)).sum::<u64>();
                let there = there / each as u64;
                // The list counts in larger steps than single frames.
                let wanted = long.map_or(1, |l| l.saturating_sub(u64::from(hz / 100)));
                let wanted = skip.checked_add(wanted).ok_or(EDITS)?;
                if !sound.parts.iter().all(whole) || there < wanted {
                    return Err("some of its sound is missing".into());
                }
                Some((File::open(&self.path)?, sound.parts.iter()))
            }
            None => None,
        };
        let mut pipe = match &parts {
            Some(_) => None,
            None => {
                let mut own = self.ffmpeg()?;
                own.args(["-map", "0:a:0", "-vn", "-sn", "-ar", &hz.to_string()]);
                own.args(["-ac", &channels.to_string(), "-f", "f32le", "-"]);
                Some(stop.start(own)?)
            }
        };
        let mut wav = hound::WavWriter::new(BufWriter::new(to), spec)?;
        let (mut at, mut left) = (0u64, long.unwrap_or(u64::MAX));
        let mut part = Part::default();
        while left > 0 {
            let mut bytes = vec![];
            if let Some((file, rest)) = &mut parts {
                if part.long == 0 {
                    let Some(next) = rest.next() else { break };
                    part = *next;
                }
                let count = (part.long as usize).min(BLOCK * each);
                bytes = read(file, part.at, count)?;
                (part.at, part.long) = (part.at + count as u64, part.long - count as u32);
            } else if let Some(pipe) = &mut pipe {
                stop.waits(|| {
                    pipe.by_ref()
                        .take((BLOCK * each) as u64)
                        .read_to_end(&mut bytes)
                })?;
                if bytes.is_empty() {
                    break;
                }
            }
            if stop.over.load(Relaxed) {
                return Err("given up".into());
            }
            if !bytes.len().is_multiple_of(each) {
                return Err("some of its sound is missing".into());
            }
            for frame in bytes.chunks_exact(each) {
                at += 1;
                if at <= skip || left == 0 {
                    continue;
                }
                left -= 1;
                for one in frame.chunks_exact(usize::from(bits / 8)) {
                    if float {
                        wav.write_sample(f32::from_le_bytes(four(one, 0)?))?;
                        continue;
                    }
                    let mut wide = [0; 4];
                    wide[..one.len()].copy_from_slice(one);
                    if !matches!(own.map(|s| s.sample), Some(Sample::Big(_))) {
                        wide[..one.len()].reverse();
                    }
                    wav.write_sample(i32::from_be_bytes(wide) >> (32 - u32::from(bits)))?;
                }
            }
        }
        // A packed one can end a little sooner than its list says.
        let near = u64::from(hz / 10);
        let ends = long.is_none_or(|_| left <= near) && at > skip;
        if pipe.is_some_and(|p| !stop.ends_well(p, left == 0)) || !ends {
            return Err("ffmpeg could not take the sound out of the movie".into());
        }
        wav.finalize()?;
        Ok(())
    }
    /// The program with all that says what it reads. Neither a file name nor a movie can have
    /// it open anything else: there is no shell, the name is one argument behind `file:` and
    /// so no other protocol or option, the kind of file is fixed to that which was read here,
    /// so it is taken for no playlist, movies that lie in other files are left out by
    /// `-enable_drefs 0`, `-protocol_whitelist file,pipe` keeps it from the network, and
    /// `-nostdin` from the keyboard.
    fn ffmpeg(&self) -> Result<Command> {
        let mut own = Command::new(ffmpeg().ok_or(MISSING)?);
        own.args([
            "-v",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "file,pipe",
        ]);
        own.args(["-f", self.kind]);
        if self.kind == "mov" {
            // Its edit list is followed here, for pictures and sound alike.
            own.args(["-enable_drefs", "0", "-ignore_editlist", "1"]);
        }
        let mut name = std::ffi::OsString::from("file:");
        name.push(self.path.canonicalize()?);
        own.arg("-i").arg(name);
        Ok(own)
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

pub const MISSING: &str = "This movie needs the ffmpeg program, which is not on this computer. \
                           Install it, and take the video track offline and online again";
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
fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Holds the program that a thread reads from, so that others can end it while that thread
/// waits. One that says nothing for too long is ended by a thread of its own.
#[derive(Default)]
pub struct Stop {
    child: Mutex<Option<Child>>,
    since: Mutex<Option<Instant>>,
    watched: AtomicBool,
    over: AtomicBool,
}
impl Stop {
    fn start(self: &Arc<Self>, mut own: Command) -> Result<ChildStdout> {
        self.kill();
        if !self.watched.swap(true, Relaxed) {
            let weak = Arc::downgrade(self);
            let watch = std::thread::Builder::new().name("ffmpeg watch".into());
            watch.spawn(move || Self::watch(&weak))?;
        }
        let own = own.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut child = own.stderr(Stdio::null()).spawn()?;
        let out = child.stdout.take();
        let mut place = lock(&self.child);
        *place = Some(child);
        drop(place);
        // It may have been given up since.
        if self.over.load(Relaxed) {
            self.kill();
            return Err("given up".into());
        }
        out.ok_or("ffmpeg does not answer".into())
    }
    fn watch(own: &Weak<Self>) {
        while let Some(own) = own.upgrade().filter(|o| !o.over.load(Relaxed)) {
            own.hurry(LIMIT);
            drop(own);
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    /// Ends the program if its reader waits for longer than this.
    pub fn hurry(&self, most: Duration) {
        if lock(&self.since).is_some_and(|s| s.elapsed() > most) {
            self.kill();
        }
    }
    fn waits<T>(&self, read: impl FnOnce() -> T) -> T {
        *lock(&self.since) = Some(Instant::now());
        let done = read();
        *lock(&self.since) = None;
        done
    }
    fn kill(&self) {
        if let Some(mut child) = lock(&self.child).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    /// All of it was read, or as much as was `enough`, and it has nothing to complain of. It
    /// stays where others can end it until it has gone.
    fn ends_well(&self, out: ChildStdout, enough: bool) -> bool {
        drop(out);
        if enough {
            self.kill();
            return true;
        }
        let until = Instant::now() + LIMIT;
        loop {
            {
                let mut place = lock(&self.child);
                let Some(child) = place.as_mut() else {
                    return false;
                };
                if let Ok(Some(status)) = child.try_wait() {
                    *place = None;
                    return status.success();
                }
            }
            if Instant::now() >= until {
                self.kill();
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    /// Nothing is started any more either.
    pub fn end(&self) {
        self.over.store(true, Relaxed);
        self.kill();
    }
}
/// Reads pictures of one movie, one after the other or anywhere.
pub struct Reader {
    pub movie: Movie,
    file: File,
    stop: Arc<Stop>,
    /// What the program writes, and the number of its next picture.
    program: Option<(ChildStdout, u64)>,
}
impl Reader {
    pub fn new(movie: Movie, stop: Arc<Stop>) -> Result<Self> {
        Ok(Self {
            file: File::open(&movie.path)?,
            movie,
            stop,
            program: None,
        })
    }
    pub fn picture(&mut self, n: u64) -> Result<Picture> {
        self.decode(n, false)
    }
    fn decode(&mut self, n: u64, full: bool) -> Result<Picture> {
        if n >= self.movie.count {
            return Err("there is no such picture".into());
        }
        if self.movie.is_own() {
            return self.movie.picture(&mut self.file, n);
        }
        let [wide, high] = self.movie.size;
        let less = high.min(HIGH);
        let size = if full {
            [wide, high]
        } else {
            [(wide * less / high).max(2) & !1, less.max(2) & !1]
        };
        // A little ahead is sooner there by going on.
        let near = |next: u64| (next..next + 24).contains(&n);
        if !self.program.as_ref().is_some_and(|p| near(p.1)) {
            self.program = None;
            let [up, down] = self.movie.pace.map(f64::from);
            // Half a picture earlier, so that no rounding leaves it out.
            let picture = (n + self.movie.skip) as f64 - 0.5;
            let from = (self.movie.first + picture * down / up).max(0.);
            let own = self.movie.ffmpeg()?;
            // Where to begin is said ahead of the file.
            let mut whole = Command::new(own.get_program());
            let all = own.get_args().collect::<Vec<_>>();
            let (ahead, file) = all.split_at(all.len() - 2);
            whole.args(ahead);
            let trim = if full || self.movie.timing.is_some() {
                // Decode in presentation order, without seeking by a nominal rate.
                format!("trim=start_frame={},", n + self.movie.skip)
            } else {
                whole.args(["-seek_timestamp", "1", "-ss", &format!("{from:.6}")]);
                String::new()
            };
            whole.args(file);
            let scale = format!("{trim}scale={}:{}", size[0], size[1]);
            whole.args(["-map", "0:v:0", "-an", "-sn", "-vf", &scale]);
            if full || self.movie.timing.is_some() {
                whole.args(["-fps_mode", "passthrough"]);
            }
            whole.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
            self.program = Some((self.stop.start(whole)?, n));
        }
        let mut pixels = vec![0; size[0] as usize * size[1] as usize * 4];
        while let Some((out, next)) = &mut self.program {
            if self.stop.waits(|| out.read_exact(&mut pixels)).is_err() {
                self.program = None;
                self.stop.kill();
                return Err(format!("ffmpeg cannot read picture {n} of the movie").into());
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
        self.program = None;
        self.stop.kill();
    }
}
