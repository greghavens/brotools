//! Long recordings are not held in memory. Files read them in place, and what plays
//! for the ears has them from a cache that a thread of its own fills ahead of it. What
//! is stretched while it plays comes the same way.
use super::{Frame, Result, assets, sound, warped::Sounds, wav};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
        atomic::{AtomicU32, AtomicU64, Ordering::*, fence},
    },
    thread,
    time::{Duration, Instant},
};

/// A user-local directory for disposable decoded audio. The operating
/// system closes and removes each anonymous file with its last player.
pub fn audio_cache_directory() -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    let root = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let root = std::env::home_dir().map(|p| p.join("Library/Caches"));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|p| p.join(".cache")));
    let dir = root
        .filter(|p| p.is_absolute())
        .ok_or("no local audio cache directory")?
        .join("Brotools/Audio");
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    Ok(dir)
}

/// Frames of a page, which is read and kept as a whole.
const PAGE: usize = 8192;
/// The most pages in the cache, together half a gigabyte.
const PAGES: usize = 8192;
/// Seconds that are read ahead, and that are there before anything sounds.
const AHEAD: [f64; 2] = [2., 0.5];
/// So many frames of a recording are mixed at once. A tile that is scrubbed as fast as
/// it goes fits as well.
pub(super) const PIECE: usize = 2048;
const _: () = assert!(super::routing::TILE * super::scrub::MOST as usize + 4 <= PIECE);
/// Memory for recordings that are held, unless a pool has a limit of its own.
static LIMIT: AtomicU64 = AtomicU64::new(1 << 30);

/// Recordings that are opened from now on are held in this many bytes at the most.
/// None takes more than a sixteenth of it. The others are read from the disk.
pub fn hold_recordings(bytes: u64) {
    LIMIT.store(bytes, Relaxed);
}
pub(super) fn limit() -> u64 {
    LIMIT.load(Relaxed)
}
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The sound of a file, wherever that is.
#[derive(Clone)]
pub(super) struct Media {
    /// Tells recordings apart for as long as it is kept.
    pub mark: Arc<()>,
    pub kind: Kind,
}
#[derive(Clone)]
pub(super) enum Kind {
    Held(Arc<Vec<Frame>>),
    Disk(Arc<Recording>),
}
/// What a player had to do without.
#[derive(Default)]
pub(super) struct Lost {
    /// Something was not there in time.
    pub gap: bool,
    /// The same for the frames before.
    pub lacked: bool,
    /// The player for keys lacks something in this block.
    pub keys: bool,
    /// Why something cannot be read that goes into a file.
    pub fault: Option<String>,
}
impl Media {
    pub fn held(audio: Arc<Vec<Frame>>) -> Self {
        Self {
            mark: Default::default(),
            kind: Kind::Held(audio),
        }
    }
    pub fn len(&self) -> usize {
        match &self.kind {
            Kind::Held(audio) => audio.len(),
            Kind::Disk(own) => own.frames,
        }
    }
    /// Bytes in memory.
    pub fn size(&self) -> u64 {
        match &self.kind {
            Kind::Held(audio) => size(audio.len()),
            Kind::Disk(_) => 0,
        }
    }
    pub fn is_held(&self) -> bool {
        matches!(self.kind, Kind::Held(_))
    }
    /// All of it at once, read anew if it is not held.
    pub fn whole(&self) -> Result<Arc<Vec<Frame>>> {
        match &self.kind {
            Kind::Held(audio) => Ok(audio.clone()),
            Kind::Disk(own) => Ok(Arc::new(own.read(0..own.frames)?)),
        }
    }
    pub fn part(&self, range: Range<usize>) -> Result<Cow<'_, [Frame]>> {
        Ok(match &self.kind {
            Kind::Held(audio) => Cow::Borrowed(&audio[range]),
            Kind::Disk(own) => Cow::Owned(own.read(range)?),
        })
    }
    /// Whether both have the same samples.
    pub fn sounds_like(&self, other: &Self) -> Result<bool> {
        let filed = |media: &Self| match &media.kind {
            Kind::Disk(own) => match &own.from {
                From::File(own) => Some((own.frames, own.sound, own.spec)),
                From::Warp(..) | From::Decoded(..) => None,
            },
            Kind::Held(_) => None,
        };
        Ok(match (filed(self), filed(other)) {
            (Some(a), Some(b)) => a == b,
            _ if self.len() != other.len() => false,
            _ => {
                for start in (0..self.len()).step_by(PAGE) {
                    let range = start..(start + PAGE).min(self.len());
                    if self.part(range.clone())? != other.part(range)? {
                        return Ok(false);
                    }
                }
                true
            }
        })
    }
    pub fn summary(&self) -> Arc<sound::Summary> {
        match &self.kind {
            Kind::Held(audio) => Arc::new(sound::Summary::new(audio)),
            Kind::Disk(own) => match &own.from {
                From::File(own) => own.summary.clone(),
                From::Decoded(_, summary) => summary.clone(),
                // Nothing draws these. What their recordings have is drawn.
                From::Warp(..) => Arc::new(sound::Summary::new(&[])),
            },
        }
    }
    /// No more than a `PIECE` for a player, unless it is held. `live` never waits.
    pub fn take<'a>(
        &'a self,
        range: Range<usize>,
        live: bool,
        room: &'a mut [Frame],
        lost: &mut Lost,
    ) -> &'a [Frame] {
        let own = match &self.kind {
            Kind::Held(audio) => return &audio[range],
            Kind::Disk(own) => own,
        };
        let room = &mut room[..range.len()];
        if live {
            lost.gap |= !own.take(range.start, room);
        } else {
            match own.read(range) {
                Ok(all) => room.copy_from_slice(&all),
                Err(e) => {
                    room.fill([0.; 2]);
                    lost.fault.get_or_insert_with(|| e.to_string());
                }
            }
        }
        room
    }
}
pub(super) fn size(frames: usize) -> u64 {
    (frames * size_of::<Frame>()) as u64
}

/// A file that is read in place. Every block read is the one that was hashed.
struct Filed {
    path: PathBuf,
    /// Where its samples begin.
    at: u64,
    spec: hound::WavSpec,
    frames: usize,
    blocks: Vec<[u8; 32]>,
    last: Mutex<Option<(usize, Arc<Vec<u8>>)>>,
    /// The digest of its samples as they are in the file.
    sound: [u8; 32],
    summary: Arc<sound::Summary>,
}
enum From {
    File(Filed),
    /// A sequential source decoded once. Only the disk worker or an
    /// offline consumer reads the file. The audio callback reads pages.
    Decoded(Mutex<File>, Arc<sound::Summary>),
    /// One of several that are stretched.
    Warp(Arc<Sounds>, usize),
}
/// What is not held in memory as a whole.
pub(super) struct Recording {
    from: From,
    frames: usize,
    id: u32,
    /// Where its pages are in the cache, counted from one.
    pages: Vec<AtomicU32>,
    cache: Arc<Cache>,
}
impl Recording {
    fn media(from: From, frames: usize, cache: &Arc<Cache>) -> Media {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let own = Self {
            from,
            frames,
            id: NEXT.fetch_add(1, Relaxed),
            pages: std::iter::repeat_with(AtomicU32::default)
                .take(frames.div_ceil(PAGE))
                .collect(),
            cache: cache.clone(),
        };
        Media {
            mark: Default::default(),
            kind: Kind::Disk(Arc::new(own)),
        }
    }
    /// Compute each page once, in order, so seeks and splits preserve filter and detector history.
    pub fn processed(
        left: &Media,
        right: Option<&Media>,
        channel: Option<u8>,
        cache: &Arc<Cache>,
        mut process: impl FnMut(&mut [Frame]) -> Result<()>,
    ) -> Result<Media> {
        let frames = right.map_or(left.len(), |r| r.len().min(left.len()));
        let file = tempfile::tempfile_in(audio_cache_directory()?)?;
        let mut out = std::io::BufWriter::with_capacity(PAGE * 8, file);
        let mut summary = sound::Gathering::default();
        for first in (0..frames).step_by(PAGE) {
            let range = first..(first + PAGE).min(frames);
            let mut audio = left.part(range.clone())?.into_owned();
            if let Some(right) = right {
                for (frame, other) in audio.iter_mut().zip(right.part(range)?.iter()) {
                    frame[1] = other[1];
                }
            } else if let Some(channel) = channel {
                for frame in &mut audio {
                    *frame = [frame[usize::from(channel)]; 2];
                }
            }
            process(&mut audio)?;
            summary.add(&audio);
            for sample in audio.iter().flatten() {
                if !sample.is_finite() {
                    return Err("non-finite Clip Effects output".into());
                }
                out.write_all(&sample.to_le_bytes())?;
            }
        }
        let file = out.into_inner().map_err(|e| e.into_error())?;
        let from = From::Decoded(Mutex::new(file), Arc::new(summary.finish()));
        Ok(Self::media(from, frames, cache))
    }
    /// One of these that are stretched, made as it is needed.
    pub fn warped(sounds: &Arc<Sounds>, own: usize, cache: &Arc<Cache>) -> Media {
        Self::media(From::Warp(sounds.clone(), own), sounds.length, cache)
    }
    /// Prepare a long recording. Byte-aligned WAV stays in place. For
    /// sequential formats, including AIFF and compressed audio, store
    /// decoded samples privately so seeks never decode the whole file.
    pub fn verified(
        path: &Path,
        hz: u32,
        verified: assets::Verified,
        cache: &Arc<Cache>,
        most: u64,
        stop: &dyn Fn() -> bool,
    ) -> Result<(Media, bool)> {
        let fits = |frames: usize| -> Result<()> {
            if frames as u64 > most {
                return Err("this file is too long to be played here".into());
            }
            Ok(())
        };
        if wav::layout(File::open(path)?)?.is_none() {
            let reader = wav::stream(verified)?;
            let frames = reader.duration() as usize;
            fits(frames)?;
            let file = tempfile::tempfile_in(audio_cache_directory()?)?;
            let mut out = std::io::BufWriter::with_capacity(PAGE * 8, file);
            let mut summary = sound::Gathering::default();
            let mut block = Vec::with_capacity(PAGE);
            let mut count = 0;
            let wide = super::sample_frames(reader, hz, stop, |frame| {
                for sample in frame {
                    out.write_all(&sample.to_le_bytes())?;
                }
                count += 1;
                block.push(frame);
                if block.len() == PAGE {
                    summary.add(&block);
                    block.clear();
                }
                Ok(())
            })?;
            if count != frames {
                return Err("decoded recording length changed".into());
            }
            if !block.is_empty() {
                summary.add(&block);
            }
            out.flush()?;
            let file = out.into_inner().map_err(|e| e.into_error())?;
            let from = From::Decoded(Mutex::new(file), Arc::new(summary.finish()));
            return Ok((Self::media(from, frames, cache), wide));
        }
        let blocks = verified.blocks();
        // Of the very bytes that were hashed.
        let fits = |l: &wav::Layout| l.spec.sample_rate == hz && matches!(l.spec.channels, 1 | 2);
        let layout = wav::layout(verified)?
            .filter(fits)
            .ok_or("expected mono or stereo WAV at the rate of the session")?;
        if layout.frames as u64 > most {
            return Err("this file is too long to be played here".into());
        }
        let mut own = Filed {
            path: path.into(),
            at: layout.at,
            spec: layout.spec,
            frames: layout.frames,
            blocks,
            last: Mutex::default(),
            sound: [0; 32],
            summary: Arc::new(sound::Summary::new(&[])),
        };
        let (mut sound, mut summary) = (Sha256::new(), sound::Gathering::default());
        for from in (0..own.frames).step_by(PAGE) {
            if stop() {
                return Err("no longer wanted".into());
            }
            let bytes = own.bytes(from..(from + PAGE).min(own.frames))?;
            sound.update(&bytes);
            let frames = own.decode(&bytes);
            if frames.iter().flatten().any(|x| !x.is_finite()) {
                return Err("non-finite WAV sample".into());
            }
            summary.add(&frames);
        }
        (own.sound, own.summary) = (sound.finalize().into(), Arc::new(summary.finish()));
        let media = Self::media(From::File(own), layout.frames, cache);
        Ok((media, layout.spec.channels == 2))
    }
    fn read(&self, range: Range<usize>) -> Result<Vec<Frame>> {
        match &self.from {
            From::File(own) => own.read(range),
            From::Decoded(file, _) => {
                let mut bytes = vec![0; range.len() * 8];
                let mut file = lock(file);
                file.seek(SeekFrom::Start(size(range.start)))?;
                file.read_exact(&mut bytes)?;
                drop(file);
                Ok(bytes
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|b| {
                        [
                            f32::from_le_bytes(b[..4].try_into().unwrap()),
                            f32::from_le_bytes(b[4..].try_into().unwrap()),
                        ]
                    })
                    .collect())
            }
            From::Warp(sounds, own) => sounds.read(*own, range),
        }
    }
    fn key(&self, page: usize) -> u64 {
        u64::from(self.id) << 32 | page as u64
    }
    /// For the callback: what is in the cache by now, and silence for the rest. Returns
    /// whether all was there.
    fn take(&self, mut from: usize, mut out: &mut [Frame]) -> bool {
        let mut all = true;
        while !out.is_empty() {
            let (page, at) = (from / PAGE, from % PAGE);
            let count = out.len().min(PAGE - at);
            let (own, rest) = std::mem::take(&mut out).split_at_mut(count);
            if !self.copy(page, at, own) {
                own.fill([0.; 2]);
                all = false;
            }
            (out, from) = (rest, from + count);
        }
        all
    }
    fn copy(&self, page: usize, at: usize, out: &mut [Frame]) -> bool {
        let place = self.pages[page].load(Acquire) as usize;
        let slot = place.checked_sub(1).map(|n| &self.cache.slots[n]);
        let Some((slot, room)) = slot.and_then(|s| Some((s, s.room.get()?))) else {
            return false;
        };
        let key = self.key(page);
        if slot.key.load(Acquire) != key {
            return false;
        }
        for (own, x) in out.iter_mut().zip(&room[at..]) {
            let both = x.load(Relaxed);
            *own = [both as u32, (both >> 32) as u32].map(f32::from_bits);
        }
        // It has not become another page meanwhile.
        fence(Acquire);
        slot.key.load(Relaxed) == key
    }
}

impl Filed {
    fn align(&self) -> usize {
        usize::from(self.spec.channels) * usize::from(self.spec.bits_per_sample / 8)
    }
    fn block(&self, n: usize) -> Result<Arc<Vec<u8>>> {
        let mut last = lock(&self.last);
        if let Some((_, block)) = last.as_ref().filter(|l| l.0 == n) {
            return Ok(block.clone());
        }
        let told = |e: std::io::Error| format!("{}: {e}", self.path.display());
        let mut file = File::open(&self.path).map_err(told)?;
        let start = (n * assets::BLOCK) as u64;
        file.seek(SeekFrom::Start(start)).map_err(told)?;
        let mut block = Vec::with_capacity(assets::BLOCK);
        let mut file = file.take(assets::BLOCK as u64);
        file.read_to_end(&mut block).map_err(told)?;
        let known = self.blocks.get(n).ok_or("a place behind the recording")?;
        // The last one may have been added to.
        if Sha256::digest(&block)[..] != known[..] {
            return Err(format!("{}: recording changed on disk", self.path.display()).into());
        }
        let block = Arc::new(block);
        *last = Some((n, block.clone()));
        Ok(block)
    }
    fn bytes(&self, range: Range<usize>) -> Result<Vec<u8>> {
        let place = |frame: usize| self.at as usize + frame * self.align();
        let (mut at, to) = (place(range.start), place(range.end));
        let mut out = Vec::with_capacity(to - at);
        while at < to {
            let block = self.block(at / assets::BLOCK)?;
            let from = at % assets::BLOCK;
            let end = (from + to - at).min(block.len());
            let part = block.get(from..end).filter(|p| !p.is_empty());
            out.extend(part.ok_or("the recording ends too soon")?);
            at += end - from;
        }
        Ok(out)
    }
    /// The same numbers as those that `samples` makes.
    fn decode(&self, bytes: &[u8]) -> Vec<Frame> {
        let bits = self.spec.bits_per_sample;
        let scale = 2f32.powi(1 - i32::from(bits));
        let float = self.spec.sample_format == hound::SampleFormat::Float;
        let one = |x: &[u8]| match *x {
            [a, b, c, d] if float => f32::from_le_bytes([a, b, c, d]),
            [a] => (i32::from(a) - 128) as f32 * scale,
            [a, b] => i32::from(i16::from_le_bytes([a, b])) as f32 * scale,
            [a, b, c] => (i32::from_le_bytes([0, a, b, c]) >> 8) as f32 * scale,
            [a, b, c, d] => i32::from_le_bytes([a, b, c, d]) as f32 * scale,
            _ => 0.,
        };
        let wide = usize::from(bits / 8);
        let frames = bytes.chunks_exact(self.align());
        frames
            .map(|f| [one(&f[..wide]), one(&f[f.len() - wide..])])
            .collect()
    }
    fn read(&self, range: Range<usize>) -> Result<Vec<Frame>> {
        Ok(self.decode(&self.bytes(range)?))
    }
}

/// A page in memory. The callback reads it while the thread may replace it, which the
/// key tells.
#[derive(Default)]
struct Slot {
    key: AtomicU64,
    room: OnceLock<Box<[AtomicU64]>>,
}
pub(super) struct Cache {
    slots: Vec<Slot>,
    filled: Mutex<Filled>,
    heads: Mutex<Heads>,
}
#[derive(Default)]
struct Filled {
    /// Whose page each slot has, as far as they are in use.
    owners: Vec<(Weak<Recording>, usize)>,
    /// Where to look for the next slot that is free.
    next: usize,
    /// Pages that could not be read, and when that may be tried again.
    failed: HashMap<u64, Instant>,
}
#[derive(Default)]
struct Heads {
    all: Vec<Weak<Head>>,
    /// The thread is there. It ends with the last of them.
    runs: bool,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            slots: std::iter::repeat_with(Slot::default).take(PAGES).collect(),
            filled: Mutex::default(),
            heads: Mutex::default(),
        }
    }
}
/// Where a player is, and what it plays from the disk.
pub(super) struct Head {
    pub at: AtomicU64,
    /// Where it is about to jump.
    pub next: AtomicU64,
    /// Where its loop starts.
    start: u64,
    /// It can go backwards as well.
    back: bool,
    rate: u32,
    parts: Vec<Part>,
}
/// What sounds from one frame of the session to another, and where in the recording
/// it begins.
struct Part {
    range: Range<u64>,
    from: u64,
    of: Arc<Recording>,
}
type Page = (u64, Arc<Recording>, usize);
impl Head {
    /// None if it plays nothing from the disk.
    pub fn new<'a>(
        rate: u32,
        (at, start): (u64, u64),
        back: bool,
        parts: impl Iterator<Item = (Range<u64>, u64, &'a Media)>,
    ) -> Option<Arc<Self>> {
        let parts = parts.filter_map(|(range, from, media)| match &media.kind {
            Kind::Disk(of) => Some(Part {
                range,
                from,
                of: of.clone(),
            }),
            Kind::Held(_) => None,
        });
        let parts = parts.collect::<Vec<_>>();
        (!parts.is_empty()).then(|| {
            Arc::new(Self {
                at: at.into(),
                next: at.into(),
                start,
                back,
                rate,
                parts,
            })
        })
    }
    /// Has the cache follow it, and reads what it needs first.
    pub fn follow(self: &Arc<Self>) -> Result<()> {
        let cache = &self.parts[0].of.cache;
        let mut heads = lock(&cache.heads);
        heads.all.push(Arc::downgrade(self));
        if !heads.runs {
            let own = Arc::downgrade(cache);
            thread::Builder::new()
                .name("disk".into())
                .spawn(move || run(&own))?;
            heads.runs = true;
        }
        drop(heads);
        self.prime();
        Ok(())
    }
    /// Waits for what is needed to begin.
    pub fn prime(self: &Arc<Self>) {
        let (mut own, cache) = (Vec::new(), &self.parts[0].of.cache);
        self.wants(AHEAD[1], &mut own);
        // Whatever else plays keeps what it has.
        let mut kept = own.clone();
        let others = lock(&cache.heads).all.clone();
        let others = others.iter().filter_map(Weak::upgrade);
        others.for_each(|h| h.wants(AHEAD[0], &mut kept));
        let kept = keys(&sorted(kept));
        // Each once, whatever becomes of it.
        for page in sorted(own) {
            cache.bring(&page, &kept, true);
        }
    }
    fn wants(&self, seconds: f64, all: &mut Vec<Page>) {
        let ahead = (f64::from(self.rate) * seconds) as u64;
        let places = [&self.at, &self.next].map(|at| at.load(Relaxed));
        for at in places.into_iter().chain([self.start]) {
            let end = at.saturating_add(ahead);
            let first = if self.back {
                at.saturating_sub(ahead)
            } else {
                at
            };
            for part in &self.parts {
                let (from, to) = (part.range.start.max(first), part.range.end.min(end));
                if from >= to {
                    continue;
                }
                let place = |x: u64| (part.from + (x - part.range.start)) as usize;
                for page in place(from) / PAGE..=place(to - 1) / PAGE {
                    // How far it is from there to the first of it, or back to the last.
                    let sounds = |frame: usize| from + frame.saturating_sub(place(from)) as u64;
                    let (near, far) = (sounds(page * PAGE), sounds((page + 1) * PAGE).min(to));
                    let away = near.saturating_sub(at).max(at.saturating_sub(far));
                    all.push((away, part.of.clone(), page));
                }
            }
        }
    }
}
/// What comes first, no more than there is room for.
fn sorted(mut all: Vec<Page>) -> Vec<Page> {
    all.sort_by_key(|p| p.0);
    let mut seen = HashSet::new();
    all.retain(|(_, of, page)| seen.insert(of.key(*page)));
    all.truncate(PAGES);
    all
}
impl Cache {
    fn waits(&self, page: &Page) -> bool {
        page.1.pages[page.2].load(Relaxed) == 0
    }
    /// Reads a page that is not there yet, in place of any but those to be kept. One
    /// that failed is only tried `again` after a while.
    fn bring(&self, wanted: &Page, kept: &HashSet<u64>, again: bool) {
        let (_, of, page) = wanted;
        let failed = lock(&self.filled).failed.get(&of.key(*page)).copied();
        let ready = failed.is_none_or(|until| again && until <= Instant::now());
        if !self.waits(wanted) || !ready {
            return;
        }
        // Nobody else waits for this.
        let began = Instant::now();
        let read = of.read(page * PAGE..((page + 1) * PAGE).min(of.frames));
        let mut filled = lock(&self.filled);
        let Ok(frames) = read else {
            let pause = Duration::from_secs(1).max(began.elapsed() * 8);
            filled.failed.insert(of.key(*page), Instant::now() + pause);
            return;
        };
        filled.failed.remove(&of.key(*page));
        if !self.waits(wanted) {
            return;
        }
        let place = if filled.owners.len() < PAGES {
            filled.owners.push((Weak::new(), 0));
            filled.owners.len() - 1
        } else {
            let from = filled.next;
            let mut all = (from..PAGES).chain(0..from);
            let free = all.find(|n| {
                let (of, page) = &filled.owners[*n];
                of.upgrade().is_none_or(|of| !kept.contains(&of.key(*page)))
            });
            let Some(place) = free else { return };
            filled.next = (place + 1) % PAGES;
            place
        };
        let (last, had) = &filled.owners[place];
        if let Some(last) = last.upgrade() {
            last.pages[*had].store(0, Relaxed);
        }
        let slot = &self.slots[place];
        slot.key.store(0, Relaxed);
        fence(Release);
        let room = slot.room.get_or_init(|| {
            let room = std::iter::repeat_with(AtomicU64::default);
            room.take(PAGE).collect()
        });
        for (room, frame) in room.iter().zip(&frames) {
            let [left, right] = frame.map(|x| u64::from(x.to_bits()));
            room.store(left | right << 32, Relaxed);
        }
        slot.key.store(of.key(*page), Release);
        of.pages[*page].store(place as u32 + 1, Release);
        filled.owners[place] = (Arc::downgrade(of), *page);
    }
    /// Goes through these once. What failed before comes last, and only the page of it
    /// that waits longest, so that each has its turn and holds up nothing else.
    fn pass(&self, wanted: &[Page]) {
        let kept = keys(wanted);
        for page in wanted {
            self.bring(page, &kept, false);
        }
        let now = Instant::now();
        let due = {
            let mut filled = lock(&self.filled);
            // One that nobody asks for now still waits, as it can be asked for again.
            filled
                .failed
                .retain(|page, until| *until > now || kept.contains(page));
            let until = |p: &Page| filled.failed.get(&p.1.key(p.2)).copied();
            let all = wanted.iter().filter(|p| self.waits(p));
            let all = all.filter_map(|p| Some((until(p)?, p)));
            let first = all.min_by_key(|(until, _)| *until);
            first.filter(|(until, _)| *until <= now).map(|(_, p)| p)
        };
        if let Some(page) = due {
            self.bring(page, &kept, true);
        }
    }
}
fn keys(all: &[Page]) -> HashSet<u64> {
    all.iter().map(|(_, of, page)| of.key(*page)).collect()
}
/// Keeps ahead of all players for as long as there are any.
fn run(cache: &Weak<Cache>) {
    while let Some(cache) = cache.upgrade() {
        let mut heads = lock(&cache.heads);
        heads.all.retain(|h| h.strong_count() > 0);
        if heads.all.is_empty() {
            heads.runs = false;
            return;
        }
        let all = heads.all.iter().filter_map(Weak::upgrade);
        let all = all.collect::<Vec<_>>();
        drop(heads);
        let mut wanted = Vec::new();
        all.iter().for_each(|h| h.wants(AHEAD[0], &mut wanted));
        drop(all);
        cache.pass(&sorted(wanted));
        drop(cache);
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MediaPool, Player, Session, WavTake};
    use super::*;

    #[test]
    fn zero_budget_preview_silence_and_consolidation_use_pages() -> Result<()> {
        use crate::{Container, Depth, Quiet, Strip};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Session.brotools");
        for kind in [Container::Wav, Container::Aiff] {
            let file = dir.path().join(format!("Source.{}", kind.ending()));
            let mut take = WavTake::within(kind, File::create_new(&file)?, 2, 48000, Depth::Int24)?;
            let frames = 3 * PAGE + 99;
            let quiet = PAGE - 1..2 * PAGE + 3;
            for i in 0..frames {
                let sample = if quiet.contains(&i) { 0. } else { 0.5 };
                take.write_sample(sample)?;
                take.write_sample(-sample)?;
            }
            take.finalize()?;
            let mut doc = Session::stems(&path, std::slice::from_ref(&file))?;
            doc.bind_media(&path)?;
            let mut preview = MediaPool::default();
            preview.limit = Some(0);
            assert!(preview.read(&file, frames as u64 - 1, &|| false).is_err());
            assert!(preview.read(&file, frames as u64, &|| true).is_err());
            let (rate, length, digest) = preview.read(&file, frames as u64, &|| false)?;
            assert_eq!((rate, length), (48000, frames as u64));
            assert_eq!(digest, crate::file_sha256(&file)?);
            let mut player = doc.audition(&path, &mut preview)?;
            assert!(!player.room[0].is_empty());
            player.seek((PAGE - 3) as u64);
            player.play();
            let mut out = [[0.; 2]; 8];
            player.render(&mut out);
            assert_eq!(out[..2], [[0.5, -0.5]; 2]);
            assert_eq!(out[2..], [[0., 0.]; 6]);
            let tracks = [0].into();
            let settings = Quiet {
                below: 0.1,
                least: 100,
                before: 0,
                after: 0,
            };
            let range = 0..length;
            let mut pool = MediaPool::default();
            pool.limit = Some(0);
            let found = doc.find_silence(&path, &mut pool, &tracks, &range, &settings)?;
            let expected = quiet.start as u64..quiet.end as u64;
            assert_eq!(found[0].spans(), std::slice::from_ref(&expected));
            assert!(doc.strip_silence(&found, Strip::Strip, None)?);
            assert_eq!(doc.tracks[0].clips.len(), 2);
            let record = doc.sound_of(&path, &mut pool, &doc.tracks[0].clips[0])?;
            assert_eq!(record[0].size(), 0);
            let output =
                doc.consolidate_clips(&path, &mut pool, &tracks, range, &Default::default())?;
            let mut printed = hound::WavReader::open(&output[0])?;
            assert_eq!(printed.duration() as u64, length);
            let mut stream = printed.samples::<f32>();
            for n in 0..frames {
                let sample = if quiet.contains(&n) { 0. } else { 0.5 };
                assert_eq!(stream.next().unwrap()?, sample);
                assert_eq!(stream.next().unwrap()?, -sample);
            }
        }
        Ok(())
    }

    /// Recordings that are read from the disk sound as those that are held, through a
    /// seek and a loop as well. What is not there in time is silent and counted, and
    /// goes into no file.
    #[test]
    fn a_session_sounds_the_same_from_the_disk() -> Result<()> {
        const RATE: u32 = 48_000;
        let dir = tempfile::tempdir()?;
        let mut seed = 7_u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as i32 - (1 << 23)
        };
        let (wide, flat) = (dir.path().join("Wide.wav"), dir.path().join("Flat.wav"));
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&wide, spec)?;
        (0..RATE * 20).try_for_each(|_| wav.write_sample(next()))?;
        wav.finalize()?;
        let mut wav = WavTake::new(File::create_new(&flat)?, 1, RATE)?;
        (0..RATE * 9).try_for_each(|_| wav.write_sample(next() as f32 / 1e8))?;
        wav.finalize()?;
        let path = dir.path().join("Session.brotools");
        let mut doc = Session::stems(&path, &[wide.clone(), flat])?;
        doc.bind_media(&path)?;
        doc.tracks[1].clips[0].start = 5_001;
        let mut later = doc.tracks[0].clips[0].clone();
        (later.start, later.offset, later.frames) = (100_000, 7_777, 300_001);
        doc.tracks[0].clips[0].frames = 90_000;
        doc.tracks[0].clips.push(later);

        let mut pools = [u64::MAX, 0].map(|limit| {
            let mut pool = MediaPool::default();
            pool.limit = Some(limit);
            pool
        });
        let mut both = pools.each_mut().map(|pool| doc.compile(&path, pool));
        let [held, disk] = &mut both;
        let (held, disk) = (held.as_mut().unwrap(), disk.as_mut().unwrap());
        assert!(held.room[0].is_empty() && !disk.room[0].is_empty());
        let sounds = [0, 1].map(|n| {
            let all = pools[n].sounds(&path, RATE, &doc.tracks[0].clips[1]);
            let all = all.unwrap();
            [31..60_031, 40..45].map(|r| all[1].peak(r))
        });
        assert_eq!(sounds[0], sounds[1]);

        let same = |held: &mut Player, disk: &mut Player, blocks: usize| {
            let mut out = [[[0.; 2]; 500]; 2];
            for n in 0..blocks {
                // The thread has the time that a device leaves it.
                if let Some(head) = &disk.head {
                    head.prime();
                }
                held.render(&mut out[0]);
                disk.render(&mut out[1]);
                assert!(out[0] == out[1], "block {n} at {}", held.position());
            }
            assert!(out[0].iter().flatten().any(|x| *x != 0.));
        };
        // As it goes into files.
        for p in [&mut *held, &mut *disk] {
            p.play();
        }
        same(held, disk, 300);
        // As it plays.
        for p in [&mut *held, &mut *disk] {
            p.set_loop(Some(110_000..230_000))?;
            p.approach(80_000);
        }
        disk.stream()?;
        for p in [&mut *held, &mut *disk] {
            p.play();
        }
        same(held, disk, 700);
        assert!(held.turns() > 0);
        for p in [&mut *held, &mut *disk] {
            p.set_loop(None)?;
            p.seek(3_333);
        }
        disk.stream()?;
        for p in [&mut *held, &mut *disk] {
            p.play();
        }
        same(held, disk, 100);
        assert_eq!(disk.take_gaps(), 0);

        // Now it can no longer be read.
        std::fs::write(&wide, b"gone")?;
        disk.seek(350_000);
        let mut out = [[1.; 2]; 64];
        disk.render(&mut out);
        disk.render(&mut out);
        assert_eq!(disk.take_gaps(), 1);
        assert_eq!(disk.position(), 350_128);
        let bounce = doc.audition(&path, &mut pools[1]);
        assert!(
            bounce
                .and_then(|p| p.bounce(&dir.path().join("Mix.wav")))
                .is_err()
        );
        Ok(())
    }
}
