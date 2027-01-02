use super::*;
use disk::Media;
use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    sync::atomic::{
        AtomicBool, AtomicU32, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
        fence,
    },
    sync::{Mutex, PoisonError},
};
use warped::Sounds;

/// One publication per stereo pair, no lock or pointer exchange.
#[derive(Clone)]
pub struct Mixer(
    Arc<[Arc<Strip>]>,
    Arc<[(usize, usize)]>,
    Arc<Ears>,
    Arc<[Option<Side>]>,
);
/// The strips of a wide bus share one fader. This is what each has for itself.
struct Side {
    lead: usize,
    /// It is only there for key inputs.
    ear: bool,
    peaks: [AtomicU32; 2],
}
/// Which strips play into the AFL/PFL path.
#[derive(Default)]
struct Ears {
    /// Counts the beginning and the end of each change, so it is odd during one.
    changes: AtomicU64,
    /// Whether any does, and whether ahead of the fader. Then the level.
    how: AtomicU64,
    on: Box<[AtomicBool]>,
}
/// The same for a block.
#[derive(Clone, Copy, Default)]
pub(super) struct Listened {
    pub on: bool,
    pub pre: bool,
    pub gain: f32,
}
struct Strip {
    /// Prepared with a pan of its own. The graph is built for one or the other.
    placed: bool,
    /// Prepared without its inserts, as a take lane nobody hears.
    asleep: bool,
    /// Fader and balance in one word, so a mute reaches every output at once.
    level: AtomicU64,
    /// Where the left and right inputs go.
    places: [AtomicU64; 2],
    /// Loudest samples since the last look, ahead of the fader and behind it.
    peaks: [[AtomicU32; 2]; 2],
    saturation: AtomicU32,
    /// Tells what was set last from what was before, if anybody asks.
    mark: AtomicU64,
    /// The mark that is heard, and the frame and turn of the loop since when.
    /// There are two, so that one of them is whole at any time.
    taken: [[[AtomicU64; 3]; HEARD]; 2],
    taps: Box<[Tap]>,
}
/// The level of a send and where it goes.
struct Tap {
    /// Prepared with a place of its own, and ahead of the fader.
    placed: bool,
    pre: bool,
    level: AtomicU64,
    places: [AtomicU64; 2],
    /// Loudest samples since the last look, behind its level and its place.
    peaks: [AtomicU32; 2],
}
impl Tap {
    fn fits(&self, send: &Send) -> bool {
        (self.placed, self.pre) == (send.pan.is_some(), send.pre_fader)
    }
    fn set(&self, send: &Send) {
        let spread = send.pan.map_or(pan::THROUGH, Pan::spread);
        for (place, pair) in self.places.iter().zip(spread) {
            place.store(pack(pair), Relaxed);
        }
        self.level.store(pack([send.start(); 2]), Relaxed);
    }
}
/// Outside the finite coefficient domain. A zero fader still feeds pre sends.
const MUTED: u64 = u64::MAX;
/// The fader of a track that is muted. Its sends ahead of the fader go on.
const QUIET: f32 = -1.;
fn pack(pair: Frame) -> u64 {
    (u64::from(pair[0].to_bits()) << 32) | u64::from(pair[1].to_bits())
}
fn unpack(pair: u64) -> Frame {
    [
        f32::from_bits((pair >> 32) as u32),
        f32::from_bits(pair as u32),
    ]
}
impl Mixer {
    pub(super) fn new(tracks: &[Track]) -> Self {
        let asleep = crate::takes::asleep(tracks);
        let tap = |send: &Send| Tap {
            placed: send.pan.is_some(),
            pre: send.pre_fader,
            level: Default::default(),
            places: Default::default(),
            peaks: Default::default(),
        };
        let strip = |(t, asleep): (&Track, bool)| {
            Arc::new(Strip {
                saturation: Default::default(),
                taps: t.routing.sends.iter().map(tap).collect(),
                placed: t.pan.is_some(),
                asleep,
                level: Default::default(),
                places: Default::default(),
                peaks: Default::default(),
                mark: Default::default(),
                taken: Default::default(),
            })
        };
        let strips = tracks.iter().zip(asleep).map(strip).collect::<Vec<_>>();
        let lead = |i: usize| {
            let own = &tracks[i].routing;
            own.led_by.or(own.ear).unwrap_or(i)
        };
        let strips = (0..strips.len()).map(|i| strips[lead(i)].clone());
        let side = |(i, t): (usize, &Track)| {
            let wide = t.routing.wide.is_some() || lead(i) != i;
            wide.then(|| Side {
                ear: t.routing.ear.is_some(),
                lead: lead(i),
                peaks: Default::default(),
            })
        };
        let sends = tracks.iter().enumerate();
        let sends = sends.flat_map(|(i, t)| (0..t.routing.sends.len()).map(move |n| (i, n)));
        let m = Self(
            strips.collect(),
            sends.collect(),
            Arc::new(Ears {
                changes: Default::default(),
                how: Default::default(),
                on: tracks.iter().map(|_| AtomicBool::new(false)).collect(),
            }),
            tracks.iter().enumerate().map(side).collect(),
        );
        for (i, t) in tracks.iter().enumerate() {
            m.set(i, t);
        }
        m
    }
    /// Whether the strip was prepared for this. It is not when the track gained
    /// or lost a pan of its own, or a sleeping take lane is to be heard. The
    /// session then has to be prepared again. A strip without sends takes any, as
    /// a live input plays them in its place.
    pub fn fits(&self, i: usize, t: &Track) -> bool {
        // What only key inputs hear has no sends of its own, while its leader has some.
        let ear = self.side(i).is_some_and(|s| s.ear);
        let strip = self.0.get(i);
        ear || strip.is_some_and(|s| {
            let sends = &t.routing.sends;
            s.placed == t.pan.is_some()
                && (t.routing.shut || !s.asleep)
                && (s.taps.is_empty() || s.taps.len() == sends.len())
                && s.taps.iter().zip(sends).all(|(tap, send)| tap.fits(send))
        })
    }
    /// The same with these strips of the other in place of its own, as far as
    /// they were prepared alike. Whoever sets one of those sets it for both.
    pub(super) fn sharing(&self, other: &Self, strips: &BTreeSet<usize>) -> Self {
        let kinds = |s: &Strip| {
            let taps = s.taps.iter().map(|t| (t.placed, t.pre));
            (s.placed, s.asleep, taps.collect::<Vec<_>>())
        };
        let pick = |(i, own): (usize, &Arc<Strip>)| {
            // All of a wide bus go by the one strip that its leader gets.
            let (i, own) = match self.lead(i) {
                lead if lead != i => (lead, &self.0[lead]),
                _ => (i, own),
            };
            let theirs = other.0.get(i).filter(|_| strips.contains(&i));
            theirs
                .filter(|t| kinds(t) == kinds(own))
                .unwrap_or(own)
                .clone()
        };
        Self(
            self.0.iter().enumerate().map(pick).collect(),
            self.1.clone(),
            self.2.clone(),
            self.3.clone(),
        )
    }
    /// Has these strips play into the AFL/PFL path, if it was prepared with one. While
    /// it is `active` its usual sound is silent, also without any of these.
    pub fn listen(&self, how: &crate::Listen, active: bool, on: impl Fn(usize) -> bool) {
        use crate::SoloMode::{Pfl, Sip};
        let active = active && how.mode() != Sip;
        self.2.changes.fetch_add(1, Relaxed);
        fence(Release);
        for (i, own) in self.2.on.iter().enumerate() {
            own.store(active && on(i), Relaxed);
        }
        let bits = u64::from(active) | u64::from(how.mode() == Pfl) << 1;
        let gain = u64::from(how.gain().to_bits()) << 32;
        self.2.how.store(gain | bits, Relaxed);
        self.2.changes.fetch_add(1, Release);
    }
    /// Whether all that this reads of `listened` and `is_listened` belongs together. It
    /// does not if a change ran into it.
    pub(super) fn listened_whole(&self, read: impl FnOnce()) -> bool {
        let before = self.2.changes.load(Acquire);
        read();
        fence(Acquire);
        before.is_multiple_of(2) && self.2.changes.load(Relaxed) == before
    }
    pub(super) fn listened(&self) -> Listened {
        let how = self.2.how.load(Relaxed);
        Listened {
            on: how & 1 == 1,
            pre: how & 2 == 2,
            gain: f32::from_bits((how >> 32) as u32),
        }
    }
    pub(super) fn is_listened(&self, i: usize) -> bool {
        if self.side(i).is_some_and(|s| s.ear) {
            return false;
        }
        let i = self.lead(i);
        self.2.on.get(i).is_some_and(|on| on.load(Relaxed))
    }
    /// The sends of all strips, one after the other.
    pub(super) fn sends(&self) -> usize {
        self.1.len()
    }
    /// The level of a send, and the places of the left and the right input.
    pub(super) fn send(&self, n: usize) -> automation::Drawn {
        let (strip, n) = self.1[n];
        let tap = &self.0[strip].taps[n];
        let [left, right] = tap.places.each_ref().map(|p| unpack(p.load(Relaxed)));
        [unpack(tap.level.load(Relaxed)), left, right]
    }
    fn side(&self, i: usize) -> Option<&Side> {
        self.3.get(i)?.as_ref()
    }
    /// The strip whose controls this one goes by.
    pub(super) fn lead(&self, i: usize) -> usize {
        self.side(i).map_or(i, |s| s.lead)
    }
    fn is_led(&self, i: usize) -> bool {
        self.lead(i) != i
    }
    /// The loudest samples behind the fader since the last call, on the two channels
    /// that this strip has of a wide bus or output.
    pub fn take_channels(&self, i: usize) -> Frame {
        let Some(side) = self.side(i) else {
            return self.take_peaks(i)[1];
        };
        let take = |p: &AtomicU32| f32::from_bits(p.swap(0, Relaxed));
        side.peaks.each_ref().map(take)
    }
    /// Returns false and changes nothing when the strip does not fit.
    pub fn set(&self, i: usize, t: &Track) -> bool {
        if !self.fits(i, t) {
            return false;
        }
        if self.is_led(i) {
            return true;
        }
        let strip = &self.0[i];
        let spread = t.pan.map_or(pan::THROUGH, Pan::spread);
        for (place, pair) in strip.places.iter().zip(spread) {
            place.store(pack(pair), Relaxed);
        }
        self.fade(i, t);
        for (tap, send) in strip.taps.iter().zip(&t.routing.sends) {
            tap.set(send);
        }
        true
    }
    /// Lets nothing out of a strip until it is set again. Its pan and sends stay as they
    /// were prepared.
    pub fn mute(&self, i: usize) {
        if let Some(strip) = self.0.get(i).filter(|_| !self.is_led(i)) {
            strip.level.store(MUTED, Relaxed);
        }
    }
    /// Sets fader, balance and mute alone, also of a strip that does not fit this track any
    /// more. Its pan and the levels of its sends stay as they are.
    pub fn fade(&self, i: usize, t: &Track) {
        let Some(strip) = self.0.get(i).filter(|_| !self.is_led(i)) else {
            return;
        };
        let fine = t.gain.is_finite() && t.gain >= 0. && (-1.0..=1.0).contains(&t.balance);
        let level = if t.routing.shut || strip.asleep || !fine {
            MUTED
        } else if t.mute {
            pack([QUIET, 0.])
        } else {
            pack([t.gain, t.balance])
        };
        strip.level.store(level, Relaxed);
    }
    /// Set this with a strip to learn from `taken` when that is heard.
    pub fn mark(&self, i: usize, mark: u64) {
        if let Some(strip) = self.0.get(i) {
            strip.mark.store(mark, Relaxed);
        }
    }
    pub(super) fn marked(&self, i: usize) -> u64 {
        self.0[i].mark.load(Relaxed)
    }
    /// The last marks that were heard, the newest first, and the frame and the
    /// turn that each began with. See `Player::tell_taken`, which writes them
    /// one by one.
    pub fn taken(&self, i: usize, side: usize) -> [[u64; 3]; HEARD] {
        let read = |t: &[AtomicU64; 3]| t.each_ref().map(|n| n.load(Relaxed));
        let strip = self.0.get(i);
        strip.map_or_else(Default::default, |s| s.taken[side].each_ref().map(read))
    }
    pub(super) fn take(&self, i: usize, side: usize, taken: [[u64; 3]; HEARD]) {
        let all = self.0[i].taken[side].iter().flatten();
        for (to, from) in all.zip(taken.into_iter().flatten()) {
            to.store(from, Relaxed);
        }
    }
    /// Mean absolute change per sample on both sides of the last metered block.
    /// Returns zero until another block arrives.
    pub fn take_saturation(&self, i: usize) -> f32 {
        self.0.get(i).map_or(0., |strip| {
            f32::from_bits(strip.saturation.swap(0, Relaxed))
        })
    }
    pub(super) fn show_saturation(&self, i: usize, amount: f32) {
        self.0[i].saturation.store(amount.to_bits(), Relaxed);
    }
    /// Called while the device plays. Peaks are magnitudes, and the bits of
    /// those sort like the numbers.
    pub(super) fn meter(&self, i: usize, peaks: [Frame; 2]) {
        if self.side(i).is_some_and(|s| s.ear) {
            return;
        }
        for (kept, peak) in self.0[i].peaks.iter().flatten().zip(peaks.iter().flatten()) {
            kept.fetch_max(peak.to_bits(), Relaxed);
        }
        let own = self.side(i).into_iter().flat_map(|s| &s.peaks);
        for (kept, peak) in own.zip(peaks[1]) {
            kept.fetch_max(peak.to_bits(), Relaxed);
        }
    }
    /// The loudest samples of a strip since the last call, ahead of its fader
    /// and behind it. Only a player made for metering reports any.
    pub fn take_peaks(&self, i: usize) -> [Frame; 2] {
        let Some(strip) = self.0.get(i) else {
            return Default::default();
        };
        let take = |p: &AtomicU32| f32::from_bits(p.swap(0, Relaxed));
        strip.peaks.each_ref().map(|p| p.each_ref().map(take))
    }
    /// The same for a send, by its number among all of them.
    pub(super) fn meter_send(&self, n: usize, peak: Frame) {
        let (strip, n) = self.1[n];
        for (kept, peak) in self.0[strip].taps[n].peaks.iter().zip(peak) {
            kept.fetch_max(peak.to_bits(), Relaxed);
        }
    }
    /// The loudest samples that left through each send of a strip since the last
    /// call.
    pub fn take_send_peaks(&self, i: usize) -> impl Iterator<Item = Frame> + '_ {
        let taps = self.0.get(i).into_iter().flat_map(|s| s.taps.iter());
        let take = |p: &AtomicU32| f32::from_bits(p.swap(0, Relaxed));
        taps.map(move |t| t.peaks.each_ref().map(take))
    }
    pub(super) fn read(&self, i: usize) -> automation::Levels {
        let strip = &self.0[i];
        let [left, right] = strip.places.each_ref().map(|p| unpack(p.load(Relaxed)));
        let level = strip.level.load(Relaxed);
        if level == MUTED {
            return [[0.; 2], [0.; 2], left, right, [0.; 2]];
        }
        let [gain, balance] = unpack(level);
        if gain == QUIET {
            return [[0.; 2], [1., 0.], left, right, [0.; 2]];
        }
        let pair = [gain * (1. - balance.max(0.)), gain * (1. + balance.min(0.))];
        [pair, [1., gain], left, right, [1.; 2]]
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    bytes: u64,
    modified: std::time::SystemTime,
}
impl Stamp {
    fn read(path: &Path) -> Result<Self> {
        let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("not a regular file: {}", path.display()).into());
        }
        Ok(Self {
            bytes: meta.len(),
            modified: meta
                .modified()
                .map_err(|e| format!("{}: {e}", path.display()))?,
        })
    }
}
/// Offset, frames and bins, of one side or across both, with the recording
/// of the right side if that is another one.
type Tile = (u64, u64, usize, Option<usize>, Option<PathBuf>);
/// A tile, and the right side's samples it was made from.
type Held = (std::sync::Weak<Vec<Frame>>, Option<std::sync::Weak<()>>);
/// Held as long as it is short enough and there is room, and whether it has two
/// channels.
fn load(
    path: &Path,
    hz: u32,
    expected: Option<&str>,
    [left, most]: [u64; 2],
    cache: &Arc<disk::Cache>,
) -> Result<(Media, bool)> {
    let frames = wav::open(path)?.duration() as usize;
    if disk::size(frames) > left.min(most) {
        let (hash, file) = assets::Verified::new(File::open(path)?, path, &|| false)?;
        if expected.is_some_and(|e| *e != hash) {
            return Err(super::mismatch(path).into());
        }
        return disk::Recording::verified(path, hz, file, cache, u64::MAX, &|| false);
    }
    let (audio, wide) = decode(path, hz, expected)?;
    Ok((Media::held(Arc::new(audio)), wide))
}
#[derive(Clone)]
struct Cached {
    digest: Option<String>,
    tiles: HashMap<Tile, Held>,
    stamp: Stamp,
    /// The file has two channels of its own.
    wide: bool,
    audio: Media,
    summary: std::sync::OnceLock<Arc<sound::Summary>>,
}
/// Finds a recording of this identity.
pub(super) type Opening<'a> = dyn FnMut(&mut MediaPool, &Path, Option<&str>) -> Result<Media> + 'a;
/// Where sounds begin in recordings at a rate, for as long as those are kept.
type Begins = HashMap<(usize, u32), (std::sync::Weak<()>, Arc<Vec<u64>>)>;
/// Recordings, and how they are stretched.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Warping {
    sides: Vec<usize>,
    marks: Vec<WarpMark>,
    frames: u64,
    how: (Elastic, i32, Option<i32>),
    rate: u32,
}
#[derive(Clone, PartialEq, Eq, Hash)]
struct EffectKey {
    left: usize,
    right: Option<usize>,
    channel: Option<u8>,
    rate: u32,
    controls: Vec<u32>,
}
#[derive(Clone)]
struct EffectAudio {
    // Holding weak references prevents the allocator recycling a source key.
    sources: Vec<std::sync::Weak<()>>,
    media: Media,
    turn: u64,
}
/// So many players later what none of them played is forgotten.
const TURNS: u64 = 16;
#[derive(Default, Clone)]
pub struct MediaPool {
    /// Bytes for recordings that are held, if it is not what `hold_recordings` said.
    pub limit: Option<u64>,
    cache: Arc<disk::Cache>,
    files: HashMap<(PathBuf, u32), Cached>,
    /// What is stretched while it plays, with the last turn it was asked for. Parts
    /// that a change leaves alone are not made again.
    warped: HashMap<Warping, (Arc<Sounds>, Vec<Media>, u64)>,
    effects: HashMap<EffectKey, EffectAudio>,
    parts: warped::Parts,
    begins: Arc<Mutex<Begins>>,
    turn: u64,
    /// Where the plug-ins of others come from, and what players are made for.
    pub hosts: Option<Arc<dyn plugins::Hosts>>,
    pub how: plugins::Use,
    /// Frames that notes play later than they are written, or earlier below zero.
    pub midi_offset: i64,
    /// Skip alignment of plug-in key inputs when compiling a compensated graph.
    pub raw_keys: bool,
    /// Skip the alignment pads on physical inputs of live monitoring strips.
    pub raw_inputs: bool,
    /// The backups that stay when a session is saved with this. Zero is for all.
    pub backups: usize,
    /// Whoever waits for a file can give up on the plug-ins with this.
    pub watch: Option<Arc<Watch>>,
}
impl MediaPool {
    pub fn sources(&self) -> crate::SourceStamp {
        crate::SourceStamp {
            plugins: self.stamp(),
            hardware: self.hosts.as_ref().map_or(0, |h| h.hardware_stamp()),
        }
    }
    /// See `plugins::Hosts::stamp`.
    pub fn stamp(&self) -> u64 {
        self.hosts.as_ref().map_or(0, |h| h.stamp())
    }
    /// Evict obsolete media before an import. Undoable edits keep their original
    /// cache entries so a later undo cannot silently substitute a replacement.
    pub fn retain_referenced(&mut self, project: &Path, current: &Session, history: &History) {
        let unique = history.media(current).map(|f| f.0).collect::<HashSet<_>>();
        let mut keep = HashSet::new();
        for path in unique {
            // If an offline volume hides the canonical path, keep all snapshots.
            let Ok(full) = parent(project).join(path).canonicalize() else {
                return;
            };
            keep.insert(full);
        }
        self.files.retain(|(path, _), _| keep.contains(path));
        self.warped.clear();
        self.effects.clear();
    }

    /// Verifies one file ahead of a player. Long files use disk pages. It can
    /// have so many frames, and `stop` ends this. Tells its rate, its frames and its
    /// identity.
    pub fn read(
        &mut self,
        path: &Path,
        most: u64,
        stop: &dyn Fn() -> bool,
    ) -> Result<(u32, u64, String)> {
        let path = path.canonicalize()?;
        let stamp = Stamp::read(&path)?;
        let short = |frames: u32| match u64::from(frames) <= most {
            true => Ok(()),
            false => Err("this file is too long to be played here"),
        };
        let header = wav::open(&path)?;
        short(header.duration())?;
        let rate = header.spec().sample_rate;
        let [left, single] = self.left();
        let large = disk::size(header.duration() as usize) > left.min(single);
        drop(header);
        let (digest, file) = assets::Verified::new(File::open(&path)?, &path, stop)?;
        let (audio, wide) = if large {
            disk::Recording::verified(&path, rate, file, &self.cache, most, stop)?
        } else {
            let reader = wav::stream(file)?;
            short(reader.duration())?;
            if disk::size(reader.duration() as usize) > left.min(single) {
                return Err("recording grew while preparing preview".into());
            }
            let (audio, wide) = samples(reader, rate, stop)?;
            (Media::held(Arc::new(audio)), wide)
        };
        let frames = audio.len() as u64;
        let new = Cached {
            digest: Some(digest.clone()),
            tiles: HashMap::new(),
            stamp,
            wide,
            audio,
            summary: Default::default(),
        };
        self.files.insert((path, rate), new);
        Ok((rate, frames, digest))
    }
    pub(super) fn resolve(
        &mut self,
        path: PathBuf,
        hz: u32,
        expected: Option<&str>,
        audition: bool,
    ) -> Result<Arc<Vec<Frame>>> {
        self.open(path, hz, expected, audition)?.whole()
    }
    /// Memory that is left for recordings, and the most that one of them may take.
    fn left(&self) -> [u64; 2] {
        let limit = self.limit.unwrap_or_else(disk::limit);
        let held = self.files.values().map(|f| f.audio.size()).sum();
        [limit.saturating_sub(held), limit / 16]
    }
    /// The same, which stays on the disk if it is too long to be held.
    pub(super) fn open(
        &mut self,
        path: PathBuf,
        hz: u32,
        expected: Option<&str>,
        audition: bool,
    ) -> Result<Media> {
        use std::collections::hash_map::Entry;
        let stamp = Stamp::read(&path)?;
        let key = (path, hz);
        let left = match self.files.get(&key) {
            // It stays where it is.
            Some(own) if own.audio.is_held() => [u64::MAX; 2],
            Some(_) => [0; 2],
            None => self.left(),
        };
        let cache = &self.cache;
        let load = |path: &Path, expected| load(path, hz, expected, left, cache);
        match self.files.entry(key) {
            Entry::Occupied(mut e) => {
                let bound = expected.is_some() && expected == e.get().digest.as_deref();
                if bound {
                    if (!audition || stamp != e.get().stamp)
                        && Some(file_sha256(&e.key().0)?) != e.get().digest
                    {
                        return Err(format!(
                            "media SHA-256 mismatch: {}. Relink from an unchanged copy.",
                            e.key().0.display()
                        )
                        .into());
                    }
                    e.get_mut().stamp = stamp;
                } else if expected.is_some() || stamp != e.get().stamp {
                    // A restored original can have a new modification time. Check the
                    // decoded frames before accepting the new stamp, never swap audio.
                    let path = &e.key().0;
                    let changed = |detail: String| {
                        format!(
                            "media changed on disk: {} ({detail}). Save a recovery copy before reopening.",
                            path.display()
                        )
                    };
                    let (fresh, _) =
                        load(path, expected).map_err(|err| changed(err.to_string()))?;
                    if !fresh.sounds_like(&e.get().audio)?
                        || Stamp::read(path).map_err(|err| changed(err.to_string()))? != stamp
                    {
                        return Err(changed("different samples or unstable source".into()).into());
                    }
                    let own = e.get_mut();
                    if !own.audio.is_held() {
                        // It is read from the file as that is now.
                        own.audio = Media {
                            mark: own.audio.mark.clone(),
                            ..fresh
                        };
                    }
                    own.stamp = stamp;
                    own.digest = expected.map(str::to_owned);
                }
                Ok(e.get().audio.clone())
            }
            Entry::Vacant(e) => {
                let (data, wide) = load(&e.key().0, expected)
                    .map_err(|err| format!("{}: {err}", e.key().0.display()))?;
                if stamp != Stamp::read(&e.key().0)? {
                    return Err(
                        format!("media changed during decode: {}", e.key().0.display()).into(),
                    );
                }
                Ok(e.insert(Cached {
                    digest: expected.map(str::to_owned),
                    tiles: HashMap::new(),
                    stamp,
                    wide,
                    audio: data,
                    summary: Default::default(),
                })
                .audio
                .clone())
            }
        }
    }
    /// A new player is made. What none needed for long goes.
    pub(super) fn turn(&mut self) {
        self.turn += 1;
        let now = self.turn;
        self.effects
            .retain(|_, x| now - x.turn <= 1 && x.sources.iter().all(|m| m.strong_count() > 0));
        self.warped.retain(|_, own| now - own.2 <= TURNS);
        self.parts.retain(|_, own| own.strong_count() > 0);
    }
    pub(super) fn processed_clip(
        &mut self,
        left: &Media,
        right: Option<&Media>,
        channel: Option<u8>,
        rate: u32,
        effects: &ClipEffects,
    ) -> Result<Media> {
        let address = |m: &Media| Arc::as_ptr(&m.mark) as usize;
        let key = EffectKey {
            left: address(left),
            right: right.map(address),
            channel,
            rate,
            controls: ClipEffects::parameters()
                .iter()
                .map(|p| effects.value(p).to_bits())
                .collect(),
        };
        if let Some(audio) = self.effects.get_mut(&key) {
            audio.turn = self.turn;
            return Ok(audio.media.clone());
        }
        let mut process = plugins::clip_strip(rate, effects);
        let media = disk::Recording::processed(left, right, channel, &self.cache, |block| {
            if let Some(watch) = &self.watch {
                watch.go_on()?;
            }
            process(block);
            Ok(())
        })?;
        let sources = std::iter::once(left)
            .chain(right)
            .map(|m| Arc::downgrade(&m.mark))
            .collect();
        self.effects.insert(
            key,
            EffectAudio {
                sources,
                media: media.clone(),
                turn: self.turn,
            },
        );
        Ok(media)
    }
    /// What a clip plays, for each of its files. `open` finds a recording.
    pub(super) fn sound_of(
        &mut self,
        clip: &Clip,
        rate: u32,
        open: &mut Opening,
    ) -> Result<Vec<Media>> {
        let files = clip.files().map(|(path, hash)| open(self, path, hash));
        let files = files.collect::<Result<Vec<_>>>()?;
        let Some((warp, live)) = clip.live() else {
            return Ok(files);
        };
        let wrong = || format!("{}: damaged warp markers", clip.title());
        let mut cuts = clip.files().take(1).collect::<Vec<_>>();
        if !warp.cuts.is_empty() {
            cuts = warp.cut_files().collect();
        }
        let sides = cuts.iter().map(|(path, hash)| open(self, path, *hash));
        let sides = sides.collect::<Result<Vec<_>>>()?;
        let owns = clip.files().map(|f| cuts.iter().position(|c| c.0 == f.0));
        let owns = owns.collect::<Option<Vec<_>>>().ok_or_else(wrong)?;
        let key = Warping {
            sides: sides
                .iter()
                .map(|m| Arc::as_ptr(&m.mark) as usize)
                .collect(),
            marks: warp.marks.clone(),
            frames: live.frames,
            how: (warp.how, warp.cents, warp.formants),
            rate,
        };
        let turn = self.turn;
        if !self.warped.contains_key(&key) {
            let least = sides.iter().map(Media::len).min().unwrap_or(0);
            let long = clip.file_length(least as u64)?;
            let map = elastic::Map::of(&warp.marks);
            let how = key.how;
            let sounds = Sounds::new(sides, &map, long as usize, how, rate, &mut self.parts);
            let sounds = Arc::new(sounds);
            let cache = &self.cache;
            let all = (0..cuts.len()).map(|n| disk::Recording::warped(&sounds, n, cache));
            let all = all.collect();
            self.warped.insert(key.clone(), (sounds, all, turn));
        }
        let own = self.warped.get_mut(&key).ok_or_else(wrong)?;
        own.2 = turn;
        Ok(owns.into_iter().map(|n| own.1[n].clone()).collect())
    }
    /// Where sounds begin in a recording. It is searched only once, whichever copy of this
    /// pool asks.
    pub(super) fn begins(
        &self,
        audio: &Media,
        rate: u32,
        stop: &AtomicBool,
    ) -> Result<Arc<Vec<u64>>> {
        if let Some(known) = self.known(audio, rate) {
            return Ok(known);
        }
        let all = transients::Recorded {
            audio: audio.clone(),
            side: None,
        };
        let all = Arc::new(all.begins(rate, stop)?);
        let mut begins = self.begins.lock().unwrap_or_else(PoisonError::into_inner);
        begins.retain(|_, own| own.0.strong_count() > 0);
        let key = (Arc::as_ptr(&audio.mark) as usize, rate);
        begins.insert(key, (Arc::downgrade(&audio.mark), all.clone()));
        Ok(all)
    }
    fn known(&self, audio: &Media, rate: u32) -> Option<Arc<Vec<u64>>> {
        let begins = self.begins.lock().unwrap_or_else(PoisonError::into_inner);
        let own = begins.get(&(Arc::as_ptr(&audio.mark) as usize, rate))?;
        (own.0.strong_count() > 0).then(|| own.1.clone())
    }
    /// Whether it has a recording whose sounds are known. One that is not there is left
    /// to whoever needs it.
    pub(super) fn is_searched(&self, path: &Path, rate: u32) -> bool {
        let Ok(path) = path.canonicalize() else {
            return true;
        };
        let held = self.files.get(&(path, rate));
        held.is_some_and(|own| self.known(&own.audio, rate).is_some())
    }
    /// Reads a recording with this identity ahead of a session that plays it.
    pub fn bring(&mut self, path: &Path, rate: u32, sha256: &str) -> Result<()> {
        self.open(path.canonicalize()?, rate, Some(sha256), false)
            .map(drop)
    }
    /// Takes over what another pool has read beside it.
    pub fn learn(&mut self, other: Self) {
        for (key, own) in other.files {
            self.files.entry(key).or_insert(own);
        }
    }
    pub(super) fn is_wide(&self, path: PathBuf, rate: u32) -> Result<bool> {
        let held = self.files.get(&(path, rate));
        Ok(held.ok_or("source not present in open project cache")?.wide)
    }
    pub(super) fn holds(&self, path: &Path, rate: u32) -> bool {
        let path = path.canonicalize();
        path.is_ok_and(|path| self.files.contains_key(&(path, rate)))
    }
    pub(super) fn matches_source(&self, path: &Path, rate: u32, frames: &[Frame]) -> Result<()> {
        let cached = self
            .files
            .get(&(path.canonicalize()?, rate))
            .ok_or("source not present in open project cache")?;
        if cached.audio.whole()?.as_slice() != frames {
            return Err(format!("media changed since opening: {}", path.display()).into());
        }
        Ok(())
    }
    /// What to draw for every side of the clip, so a mono clip has one and
    /// stereo two.
    pub fn sounds(&self, path: &Path, hz: u32, clip: &Clip) -> Result<Vec<Sound>> {
        let entry = |media: &Path| -> Result<&Cached> {
            let key = (parent(path).join(media).canonicalize()?, hz);
            Ok(self.files.get(&key).ok_or("unprepared media")?)
        };
        let of = |from: &Cached, side| {
            let summary = || from.audio.summary();
            Sound::new(&from.audio, from.summary.get_or_init(summary), clip, side)
        };
        if clip.holds_notes() {
            return Ok(vec![]);
        }
        let left = entry(&clip.media)?;
        match &clip.right {
            Some(right) => Ok(vec![of(left, Some(0))?, of(entry(&right.media)?, Some(1))?]),
            None if left.wide && clip.props.channel.is_none() => {
                Ok(vec![of(left, Some(0))?, of(left, Some(1))?])
            }
            None => Ok(vec![of(left, clip.props.channel.map(usize::from))?]),
        }
    }
    /// The visible document owns the tiles. Weak references allow every
    /// unchanged interval to be reused without retaining old waveform data.
    pub fn peak_tile(
        &mut self,
        path: &Path,
        hz: u32,
        clip: &Clip,
        bins: usize,
    ) -> Result<Arc<Vec<Frame>>> {
        if let Some(right) = &clip.right {
            let right = parent(path).join(&right.media).canonicalize()?;
            let key = (parent(path).join(&clip.media).canonicalize()?, hz);
            let range = (clip.offset, clip.frames, bins, None, Some(right));
            if let Some(tile) = self.held(&key, &range) {
                return Ok(tile);
            }
            let sides = self.peak_tiles(path, hz, clip, bins)?;
            return self.hold(key, range, widest(&sides[0], &sides[1]));
        }
        let side = clip.props.channel.map(usize::from);
        self.tile(path, hz, clip, &clip.media, bins, side)
    }
    /// One tile per side of the clip, so a mono clip has one and stereo two.
    pub fn peak_tiles(
        &mut self,
        path: &Path,
        hz: u32,
        clip: &Clip,
        bins: usize,
    ) -> Result<Vec<Arc<Vec<Frame>>>> {
        let key = (parent(path).join(&clip.media).canonicalize()?, hz);
        let wide = self.files.get(&key).ok_or("unprepared media")?.wide;
        let right = match &clip.right {
            Some(right) => &right.media,
            None if wide && clip.props.channel.is_none() => &clip.media,
            None => return Ok(vec![self.peak_tile(path, hz, clip, bins)?]),
        };
        Ok(vec![
            self.tile(path, hz, clip, &clip.media, bins, Some(0))?,
            self.tile(path, hz, clip, right, bins, Some(1))?,
        ])
    }
    fn tile(
        &mut self,
        path: &Path,
        hz: u32,
        clip: &Clip,
        media: &Path,
        bins: usize,
        side: Option<usize>,
    ) -> Result<Arc<Vec<Frame>>> {
        let key = (parent(path).join(media).canonicalize()?, hz);
        let range = (clip.offset, clip.frames, bins, side, None);
        if let Some(tile) = self.held(&key, &range) {
            return Ok(tile);
        }
        let audio = &self.files.get(&key).ok_or("unprepared media")?.audio;
        let tile = peaks(&audio.whole()?, clip, bins, side)?;
        self.hold(key, range, tile)
    }
    fn held(&self, key: &(PathBuf, u32), range: &Tile) -> Option<Arc<Vec<Frame>>> {
        let (tile, made) = self.files.get(key)?.tiles.get(range)?;
        // The file on the right may have been replaced since.
        let now = self.right(key.1, range);
        let same = match (made, now) {
            (Some(made), Some(now)) => made.upgrade().is_some_and(|m| Arc::ptr_eq(&m, now)),
            (made, now) => made.is_none() && now.is_none(),
        };
        tile.upgrade().filter(|_| same)
    }
    fn right(&self, hz: u32, range: &Tile) -> Option<&Arc<()>> {
        let key = (range.4.clone()?, hz);
        Some(&self.files.get(&key)?.audio.mark)
    }
    fn hold(
        &mut self,
        key: (PathBuf, u32),
        range: Tile,
        tile: Vec<Frame>,
    ) -> Result<Arc<Vec<Frame>>> {
        let tile = Arc::new(tile);
        if range.2 <= 8192 {
            let right = self.right(key.1, &range).map(Arc::downgrade);
            let entry = self.files.get_mut(&key).ok_or("unprepared media")?;
            if entry.tiles.len() >= 64 && entry.tiles.len().is_power_of_two() {
                entry.tiles.retain(|_, held| held.0.strong_count() > 0);
            }
            entry.tiles.insert(range, (Arc::downgrade(&tile), right));
        }
        Ok(tile)
    }
    /// Whether a clip plays two channels of its own, once it is loaded.
    pub(super) fn wide(&self, project: &Path, hz: u32, clip: &Clip) -> Result<bool> {
        let key = (parent(project).join(&clip.media).canonicalize()?, hz);
        let wide = self.files.get(&key).ok_or("unprepared media")?.wide;
        Ok(wide || clip.right.is_some())
    }
    /// Length of the recording behind a clip, once it is loaded.
    pub fn length(&self, project: &Path, hz: u32, clip: &Clip) -> Option<u64> {
        if clip.holds_notes() {
            return Some(Clip::OPEN);
        }
        if let Some((_, live)) = clip.live() {
            return Some(live.frames);
        }
        let length = |media| {
            let full = parent(project).join(media).canonicalize().ok()?;
            Some(self.files.get(&(full, hz))?.audio.len() as u64)
        };
        let all = clip
            .files()
            .map(|f| length(f.0))
            .collect::<Option<Vec<_>>>();
        all?.into_iter().min()
    }
    /// Return signed peaks across both sides, using only the visible source interval.
    pub fn peaks(&self, path: &Path, hz: u32, clip: &Clip, bins: usize) -> Result<Vec<Frame>> {
        let of = |media: &Path, side| {
            let key = (parent(path).join(media).canonicalize()?, hz);
            let audio = &self.files.get(&key).ok_or("unprepared media")?.audio;
            peaks(&audio.whole()?, clip, bins, side)
        };
        match &clip.right {
            Some(right) => Ok(widest(
                &of(&clip.media, Some(0))?,
                &of(&right.media, Some(1))?,
            )),
            None => of(&clip.media, clip.props.channel.map(usize::from)),
        }
    }
}
fn widest(a: &[Frame], b: &[Frame]) -> Vec<Frame> {
    let both = a.iter().zip(b);
    both.map(|(a, b)| [a[0].min(b[0]), a[1].max(b[1])])
        .collect()
}
fn peaks(audio: &[Frame], clip: &Clip, bins: usize, side: Option<usize>) -> Result<Vec<Frame>> {
    let end = clip
        .offset
        .checked_add(clip.frames)
        .ok_or("source range overflow")?;
    let samples = audio
        .get(clip.offset as usize..end as usize)
        .ok_or("invalid source range")?;
    if side.is_some_and(|n| n > 1) {
        return Err("invalid source channel".into());
    }
    let n = bins.min(samples.len());
    let mut peaks = Vec::with_capacity(n);
    for i in 0..n {
        let part = &samples[i * samples.len() / n..(i + 1) * samples.len() / n];
        peaks.push(
            part.iter()
                .flat_map(|f| side.map_or(&f[..], |n| &f[n..=n]))
                .fold([0f32; 2], |[lo, hi], &x| [lo.min(x), hi.max(x)]),
        );
    }
    Ok(peaks)
}

/// Cut one clip in two. Its groups are still to be parted.
fn halve(clips: &mut Vec<Clip>, index: usize, at: u64) -> Result<()> {
    let left = clips.get_mut(index).ok_or("invalid clip")?;
    left.editable()?;
    let delta = at
        .checked_sub(left.start)
        .filter(|&n| n > 0 && n < left.frames)
        .ok_or("place the cursor inside the clip")?;
    let mut right = left.clone();
    right.start = at;
    right.offset = right.offset.checked_add(delta).ok_or("offset overflow")?;
    right.frames -= delta;
    left.frames = delta;
    clips.insert(index + 1, right);
    Ok(())
}

impl Session {
    /// Cut these clips at one position, clip groups and loops as a whole.
    pub fn separate_clips(&mut self, clips: &Clips, at: u64) -> Result<()> {
        let (whole, keys) = self.cut_along(clips, at)?;
        self.staged(|doc| {
            let mut numbers = groups::Numbers::new(doc);
            let mut found = false;
            // From the back, as each cut adds a clip behind it.
            for &(t, c) in whole.iter().rev() {
                if doc.tracks[t].clips[c].holds(at) {
                    halve(&mut doc.tracks[t].clips, c, at)?;
                    found = true;
                }
            }
            if !found {
                return Err("place the cursor inside the clip".into());
            }
            for track in &mut doc.tracks {
                groups::part_groups(&mut track.clips, at, true, &mut numbers, Some(&keys))?;
            }
            Ok(())
        })
    }
    /// Cut one clip on one track. For a stereo pair repeat this on the other
    /// side of a copy, or use `separate_clips`.
    pub fn split(&mut self, track: usize, index: usize, at: u64) -> Result<()> {
        let mut numbers = groups::Numbers::new(self);
        let other = self.linked([track]).into_iter().find(|t| *t != track);
        let mut clips = self.tracks.get(track).ok_or("invalid track")?.clips.clone();
        halve(&mut clips, index, at)?;
        let keys = clips[index].group_keys().collect();
        groups::part_groups(&mut clips, at, true, &mut numbers, Some(&keys))?;
        if let Some(other) = other {
            groups::match_groups(&mut clips, &self.tracks[other].clips);
        }
        self.put_clips(vec![(track, clips)])?;
        Ok(())
    }
    pub fn rebase(&self, from: &Path, to: &Path) -> Result<Self> {
        let root = parent(to).canonicalize()?;
        let mut session = self.clone();
        let mut loose = std::mem::take(&mut session.loose);
        // Neither are inactive tracks, unless another one has the same file.
        let mut heard = self.clone();
        heard.loose.clear();
        let mut n = 0;
        heard.tracks.retain(|_| {
            n += 1;
            self.is_active(n - 1)
        });
        let heard = assets::sources(&heard).map(|(media, _)| media.to_owned());
        let heard = heard.collect::<HashSet<_>>();
        for (media, _) in assets::references(&mut session) {
            let full = parent(from).join(&*media);
            let full = match full.canonicalize() {
                Err(_) if !heard.contains(media) => std::path::absolute(&full)?,
                full => full?,
            };
            *media = portable_path(&full, &root);
        }
        // What only the Clip List uses is not heard. It may be missing, and then
        // still says where it was.
        let old = std::path::absolute(parent(from))?;
        for (media, _) in loose.iter_mut().flat_map(|c| c.sources_mut()) {
            let full = old.join(&*media);
            let full = full.canonicalize().unwrap_or(full);
            *media = portable_path(&full, &root);
        }
        session.loose = loose;
        Ok(session)
    }
    /// Save the current edits even when the media drive is disconnected.
    /// Never mark the open document clean or make an implicit media substitution.
    pub fn save_recovery_copy(&self, from: &Path, to: &Path) -> Result<()> {
        if !to
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("brotools"))
            || std::path::absolute(from)? == std::path::absolute(to)?
        {
            return Err("choose a new .brotools recovery filename".into());
        }
        let root = std::path::absolute(parent(from))?;
        let dest = std::path::absolute(parent(to))?;
        let mut copy = self.clone();
        if root != dest {
            for (media, _) in assets::references(&mut copy) {
                if media.is_relative() {
                    *media = root.join(&*media);
                }
            }
        }
        let encoded = serde_json::to_vec_pretty(&copy)?;
        if serde_json::from_slice::<Session>(&encoded)? != copy {
            return Err("recovery document failed round-trip validation".into());
        }
        publish(to, |file| {
            file.write_all(&encoded)?;
            Ok(())
        })
    }

    /// Only replace an existing versioned document matching the last known revision.
    pub fn save_revision(
        &self,
        path: &Path,
        previous: &Session,
        pool: &mut MediaPool,
    ) -> Result<PathBuf> {
        if path.symlink_metadata()?.is_symlink() {
            return Err("use Save As for symbolic links".into());
        }
        self.compile(path, pool)?;
        let bytes = std::fs::read(path)?;
        if &serde_json::from_slice::<Session>(&bytes)? != previous {
            return Err("project changed on disk, use Save As".into());
        }
        let next = serde_json::to_vec_pretty(self)?;
        replace_keeping(path, &bytes, &next, ".json", pool.backups)
    }
}

/// The same path for the same file, there or not, even if its folders are gone.
/// A link at its very end is kept as it is.
pub(super) fn whole(path: &Path) -> PathBuf {
    let path = &std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut base = parent(path);
    let real = loop {
        if let Ok(real) = base.canonicalize() {
            break real;
        }
        match base.parent() {
            Some(up) => base = up,
            None => break base.to_owned(),
        }
    };
    let rest = path.strip_prefix(base).unwrap_or(path);
    let mut out = real;
    for part in rest.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// Held while a file is replaced. Every window of this computer that saves to
/// the same file waits for the same lock, which lies outside the user's folder.
pub(super) fn turn(path: &Path) -> Result<std::fs::File> {
    let place = parent(path).canonicalize()?;
    let place = place.join(path.file_name().ok_or("missing file name")?);
    let name = assets::sha256(place.as_os_str().as_encoded_bytes());
    let lock = std::env::temp_dir().join(format!("brotools-{name}.lock"));
    let mut options = std::fs::OpenOptions::new();
    let file = options.create(true).truncate(false).write(true).open(&lock);
    // Another user of this computer may have made it.
    let file = file.or_else(|_| std::fs::File::open(&lock))?;
    file.lock()?;
    Ok(file)
}

/// Puts new contents in place of the known ones. The previous file becomes a
/// backup next to it, which is returned.
pub fn replace_file(path: &Path, known: &[u8], next: &[u8], suffix: &str) -> Result<PathBuf> {
    replace_keeping(path, known, next, suffix, 0)
}
/// The same, and of the backups that were noted as made here only so many newest ones
/// stay. Zero is for all, and notes nothing.
pub fn replace_keeping(
    path: &Path,
    known: &[u8],
    next: &[u8],
    suffix: &str,
    most: usize,
) -> Result<PathBuf> {
    let mut temp = staged_file(path, suffix)?;
    temp.write_all(next)?;
    let backup = install(
        temp,
        path,
        suffix,
        &|p| Ok(std::fs::read(p)? == known),
        &|p| Ok(std::fs::read(p)? == next),
    )?;
    if most > 0 {
        // The file is saved. What goes wrong here leaves a backup too many.
        let _ = backups::keep(path, &backup, known, most);
    }
    if suffix == ".json" {
        // The replacement already succeeded even if its optional index cannot be written.
        let _ = backups::remember(path, &backup, known);
    }
    Ok(backup)
}
/// Replace a print in bounded memory, optionally patching only a sample range.
/// The two SHA-256 digests are those recorded when the files were written.
/// Return the original backup and the identity of the resulting recording.
pub fn replace_wav(
    path: &Path,
    known: &str,
    print: &Path,
    expected: &str,
    patch: Option<(u64, std::ops::Range<u64>)>,
) -> Result<(PathBuf, String)> {
    if let Some((at, span)) = patch {
        return replace_wav_parts(path, known, at, &[(print, expected, span)]);
    }
    let mut temp = staged_file(path, ".wav")?;
    let hash = assets::transfer(print, temp.as_file_mut())?;
    if hash != expected {
        return Err("audio changed on disk during processing".into());
    }
    install_wav(temp, path, known, hash)
}

/// Stream consecutive byte ranges of independently rendered prints into
/// one staged copy. Each range must come from a file with the given digest.
/// Only install after the whole sequence has passed its checks.
pub fn replace_wav_parts(
    path: &Path,
    known: &str,
    at: u64,
    parts: &[(&Path, &str, std::ops::Range<u64>)],
) -> Result<(PathBuf, String)> {
    let mut temp = staged_file(path, ".wav")?;
    let hash = patch_wav(&mut temp, path, known, at, parts)?;
    install_wav(temp, path, known, hash)
}

pub(super) mod print_set;

fn patch_wav(
    temp: &mut tempfile::NamedTempFile,
    path: &Path,
    known: &str,
    mut at: u64,
    parts: &[(&Path, &str, std::ops::Range<u64>)],
) -> Result<String> {
    use std::io::{Seek, SeekFrom};
    let changed = "audio changed on disk during processing";
    if parts.is_empty() || assets::transfer(path, temp.as_file_mut())? != known {
        return Err(changed.into());
    }
    let size = temp.as_file().metadata()?.len();
    if at >= size {
        return Err(changed.into());
    }
    temp.as_file_mut().seek(SeekFrom::Start(at))?;
    for (print, expected, span) in parts {
        if span.is_empty() {
            return Err(changed.into());
        }
        at = at
            .checked_add(span.end - span.start)
            .filter(|end| *end <= size)
            .ok_or(changed)?;
        if assets::transfer_window(print, temp.as_file_mut(), span.clone())? != *expected {
            return Err(changed.into());
        }
    }
    assets::file_sha256(temp.path())
}

fn install_wav(
    temp: tempfile::NamedTempFile,
    path: &Path,
    known: &str,
    hash: String,
) -> Result<(PathBuf, String)> {
    let backup = install(
        temp,
        path,
        ".wav",
        &|p| Ok(assets::file_sha256(p)? == known),
        &|p| Ok(assets::file_sha256(p)? == hash),
    )?;
    Ok((backup, hash))
}

fn staged_file(path: &Path, suffix: &str) -> Result<tempfile::NamedTempFile> {
    if path.symlink_metadata()?.is_symlink() {
        return Err("use Save As for symbolic links".into());
    }
    // If this fails, the file is another one than was noted all the same.
    let _ = backups::strike(path);
    // Trading places with the file turns this one into the backup.
    let temp = tempfile::Builder::new()
        .prefix(".brotools-saving-")
        .suffix(suffix)
        .tempfile_in(std::path::absolute(parent(path))?)?;
    Ok(temp)
}

type Matches<'a> = &'a dyn Fn(&Path) -> Result<bool>;

fn install(
    temp: tempfile::NamedTempFile,
    path: &Path,
    suffix: &str,
    known: Matches<'_>,
    next: Matches<'_>,
) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    temp.as_file().sync_all()?;
    let temp = temp.into_temp_path();
    let _turn = turn(path)?;
    if !known(path)? {
        return Err("the file changed on disk, use Save As".into());
    }
    Ok(match trade(&temp, path) {
        Ok(()) => {
            let old = settle(temp, path, known, next)?;
            // It is a backup in any case, if only by this name.
            set_aside(&old, suffix).unwrap_or(old)
        }
        // Not every system and disk can do that.
        Err(_) => step_aside(temp, path, known, suffix)?,
    })
}

/// Gives a file the name of a backup beside it.
fn set_aside(file: &Path, suffix: &str) -> Result<PathBuf> {
    let mut backup = tempfile::Builder::new();
    let backup = backup.prefix("brotools-backup-").suffix(suffix);
    let backup = backup.make_in(parent(file), |to| match to.symlink_metadata() {
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(file, to),
    })?;
    Ok(backup.into_temp_path().keep()?)
}
/// Exchanges two files in one step.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn trade(a: &Path, b: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE)?)
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn trade(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
const MEANWHILE: &str = "another program saved the file at the same time";
/// `displaced` was the file until a moment ago. If that was not the known one,
/// it goes back.
fn settle(
    displaced: tempfile::TempPath,
    path: &Path,
    known: Matches<'_>,
    next: Matches<'_>,
) -> Result<PathBuf> {
    // From here on it is the only copy, so nothing may clean it up.
    let displaced = displaced.keep()?;
    let refused = match known(&displaced) {
        Ok(true) => return Ok(displaced),
        Ok(_) => MEANWHILE.into(),
        Err(e) => format!("the previous version cannot be read ({e})"),
    };
    let place = displaced.display();
    if let Err(e) = trade(&displaced, path) {
        return Err(format!("{refused} and is now in {place} ({e})").into());
    }
    // Only our own version may go.
    if !next(&displaced).unwrap_or(false) {
        return Err(format!("{refused}, another version is in {place}").into());
    }
    std::fs::remove_file(&displaced)?;
    Err(format!("{refused}, use Save As").into())
}
/// Moves the file out of the way, then puts the new one there. Nothing is ever
/// overwritten, but for a moment there is no file.
fn step_aside(
    next: tempfile::TempPath,
    path: &Path,
    known: Matches<'_>,
    suffix: &str,
) -> Result<PathBuf> {
    let backup = set_aside(path, suffix)?;
    let refused = match known(&backup) {
        Ok(true) => match next.persist_noclobber(path) {
            Ok(()) => return Ok(backup),
            Err(e) => e.error.to_string(),
        },
        Ok(_) => MEANWHILE.into(),
        Err(e) => e.to_string(),
    };
    // Back to its place, unless there is a newer file by now.
    let back = tempfile::TempPath::try_from_path(&backup)?.persist_noclobber(path);
    Err(match back {
        Ok(()) => format!("{refused}, use Save As"),
        Err(e) => {
            let place = e.path.keep()?;
            format!("{refused}, the previous version is in {}", place.display())
        }
    }
    .into())
}

/// One operation in the undo history.
#[derive(Clone, Debug)]
pub struct Step {
    pub name: String,
    pub at: std::time::SystemTime,
}
/// The state on the far side of an operation, and when that was made.
struct Past {
    state: Session,
    at: std::time::SystemTime,
}
/// File names that must not be given to new files. Spellings that differ only in
/// capitals count as one, since many disks keep them as one file.
#[derive(Default)]
pub struct Reserved(HashSet<String>);
impl Reserved {
    fn plain(path: &Path) -> String {
        // Both ways, since some capitals only meet in the small letter.
        path.to_string_lossy().to_lowercase().to_uppercase()
    }
    pub fn contains(&self, path: &Path) -> bool {
        self.0.contains(&Self::plain(path))
    }
}
impl FromIterator<PathBuf> for Reserved {
    fn from_iter<T: IntoIterator<Item = PathBuf>>(paths: T) -> Self {
        Self(paths.into_iter().map(|path| Self::plain(&path)).collect())
    }
}
#[derive(Default)]
pub struct History {
    undo: VecDeque<Past>,
    redo: Vec<Past>,
    revision: u64,
    /// The session ahead of an operation that still goes on, such as writing
    /// automation. It becomes a step before any other does.
    open: Option<Session>,
    /// The session as an edit found it, and with what the open one still did
    /// before that edit was made.
    found: Option<(Session, Session)>,
    /// How many operations are kept, if fewer than usual.
    most: Option<usize>,
}
impl History {
    /// Keeps so many operations from now on, 128 at most. Returns how many of
    /// the oldest are gone. Going through the history can exceed it for a while.
    pub fn limit(&mut self, most: usize) -> usize {
        self.most = Some(most.clamp(1, 128));
        let over = self.undo.len().saturating_sub(self.most());
        if over > 0 {
            self.undo.drain(..over);
            self.revision += 1;
        }
        over
    }
    fn most(&self) -> usize {
        self.most.unwrap_or(128)
    }
    /// Every file the session or a step of its history plays.
    pub fn media<'a>(
        &'a self,
        current: &'a Session,
    ) -> impl Iterator<Item = (&'a Path, Option<&'a str>)> {
        std::iter::once(current)
            .chain(self.undo.iter().chain(&self.redo).map(|p| &p.state))
            .flat_map(assets::sources)
    }

    /// Count every placement of a file, including symbolic links and hard
    /// links. History may repeat the same path many times. Open it once.
    pub fn file_references(&self, current: &Session, root: &Path, source: &Path) -> Result<usize> {
        let target = same_file::Handle::from_path(source)?;
        let mut paths = HashMap::new();
        for (file, _) in self.media(current) {
            *paths.entry(file).or_insert(0usize) += 1;
        }
        let mut total = 0;
        for (file, count) in paths {
            let path = root.join(file);
            if path == source
                || (path.try_exists()?
                    && path.metadata()?.is_file()
                    && same_file::Handle::from_path(&path)? == target)
            {
                total += count;
            }
        }
        Ok(total)
    }

    /// Files the document or an undo step still refers to, present or not.
    pub fn reserved(&self, project: &Path, current: &Session) -> Reserved {
        Self::resolved(&self.needed(project, current))
    }
    /// The same without a look at the disk, for `resolved`.
    pub fn needed(&self, project: &Path, current: &Session) -> HashSet<PathBuf> {
        let paths = self.media(current).map(|f| f.0).collect::<HashSet<_>>();
        let paths = paths.into_iter().map(|p| parent(project).join(p));
        paths.collect()
    }
    pub fn resolved(needed: &HashSet<PathBuf>) -> Reserved {
        needed.iter().map(|p| whole(p)).collect()
    }

    /// A missing take may still be required by the document or an undo step.
    pub fn verify_take_path(&self, project: &Path, current: &Session, take: &Path) -> Result<()> {
        let candidate = parent(take)
            .canonicalize()?
            .join(take.file_name().ok_or("missing take name")?);
        if self.reserved(project, current).contains(&candidate) {
            return Err(
                "take name still referenced by this project or its history, choose another name"
                    .into(),
            );
        }
        Ok(())
    }

    /// An operation begins that changes the session for a while. The first
    /// one counts until `close`.
    pub fn open(&mut self, before: impl FnOnce() -> Session) {
        self.open.get_or_insert_with(before);
    }
    /// It has come this far, or is over. Returns whether that made a step.
    pub fn close(&mut self, current: &Session) -> bool {
        match self.open.take() {
            Some(before) if before != *current => {
                self.push(before);
                true
            }
            _ => false,
        }
    }
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
    /// The open operation did more, up to `to`, while an edit was prepared from
    /// `from`. That is no part of the edit.
    pub fn amend(&mut self, from: Session, to: Session) {
        self.found = Some((from, to));
    }
    pub fn record(&mut self, before: Session) {
        let found = self.found.take().filter(|f| f.0 == before);
        let before = found.map_or(before, |f| f.1);
        // `before` holds all that the open one has done.
        self.close(&before);
        self.push(before);
    }
    fn push(&mut self, before: Session) {
        if self.full() {
            self.undo.pop_front();
        }
        self.undo.push_back(Past {
            state: before,
            at: std::time::SystemTime::now(),
        });
        self.redo.clear();
        self.revision += 1;
    }
    /// The next operation pushes out the oldest.
    pub fn full(&self) -> bool {
        self.undo.len() >= self.most()
    }
    /// Operations that can be undone.
    pub fn done(&self) -> usize {
        self.undo.len()
    }
    /// Changes whenever the list of operations does.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        (self.open, self.found) = (None, None);
        self.revision += 1;
    }
    /// Every operation from the oldest to the last one that can be redone.
    pub fn steps(&self, current: &Session) -> Vec<Step> {
        let undo = self.undo.iter().map(|p| &p.state);
        let redo = self.redo.iter().rev().map(|p| &p.state);
        let states: Vec<_> = undo.chain([current]).chain(redo).collect();
        let times = self.undo.iter().chain(self.redo.iter().rev());
        let pairs = states.windows(2).zip(times);
        pairs
            .map(|(pair, past)| Step {
                name: crate::steps::name(pair[0], pair[1]),
                at: past.at,
            })
            .collect()
    }
    /// Undo or redo until this many operations are done, or none are left.
    pub fn go(&mut self, current: &mut Session, done: usize) -> bool {
        let from = self.done();
        while self.done() > done && self.undo(current) {}
        while self.done() < done && self.redo(current) {}
        self.done() != from
    }
    pub fn undo(&mut self, current: &mut Session) -> bool {
        let Some(mut past) = self.undo.pop_back() else {
            return false;
        };
        std::mem::swap(current, &mut past.state);
        self.redo.push(past);
        self.revision += 1;
        true
    }
    pub fn redo(&mut self, current: &mut Session) -> bool {
        let Some(mut past) = self.redo.pop() else {
            return false;
        };
        std::mem::swap(current, &mut past.state);
        self.undo.push_back(past);
        self.revision += 1;
        true
    }
}

impl Session {
    /// One track per file. Keep the absolute BWF reference to align separate imports.
    pub fn broadcast_stems(project: &Path, paths: &[PathBuf]) -> Result<Self> {
        let mut doc = Self::stems(project, paths)?;
        for (track, path) in doc.tracks.iter_mut().zip(paths) {
            track.clips[0].start = wav::spot_frame(path, doc.sample_rate)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(doc)
    }
}

impl Track {
    /// Remove one whole interval and ripple subsequent audio references left.
    /// Refuse overlaps because removing shared time would cut a second region.
    /// Locked clips and what follows them stay where they are.
    pub fn shuffle_delete(&mut self, index: usize) -> Result<()> {
        self.thawed()?;
        let clip = self.clips.get(index).ok_or("choose an audio clip")?;
        clip.editable()?;
        let start = clip.start;
        let length = clip.frames;
        let end = start
            .checked_add(length)
            .ok_or("shuffle interval overflow")?;
        for (i, other) in self.clips.iter().enumerate() {
            if i != index
                && other.start < end
                && other
                    .start
                    .checked_add(other.frames)
                    .ok_or("shuffle event overflow")?
                    > start
            {
                return Err("shuffle delete requires a clip without overlaps".into());
            }
        }
        let mut clips = self.clips.clone();
        clips.remove(index);
        let stop = ranges::stop(&clips, end);
        groups::close_groups(&mut clips, &(start..end), |c| {
            c.start >= end && c.start < stop
        })?;
        ranges::shove(&mut clips, end, stop, |start| Some(start - length))?;
        self.clips = clips;
        Ok(())
    }
}

#[cfg(test)]
mod replacing {
    use super::*;

    #[test]
    fn a_relative_path_is_the_same_file_even_if_it_is_missing() {
        let here = std::env::current_dir().unwrap();
        let full = here.canonicalize().unwrap().join("No Folder/Sub/Mix.wav");
        for path in [
            "No Folder/Sub/Mix.wav",
            "./No Folder/./Sub/Mix.wav",
            "No Folder/Other/../Sub/Mix.wav",
        ] {
            assert_eq!(whole(Path::new(path)), full);
            assert_eq!(whole(&here.join(path)), full);
        }
    }

    fn files(dir: &Path) -> Vec<Vec<u8>> {
        let all = std::fs::read_dir(dir).unwrap();
        let mut all = all
            .map(|f| std::fs::read(f.unwrap().path()).unwrap())
            .collect::<Vec<_>>();
        all.sort();
        all
    }
    #[test]
    fn a_streamed_print_retains_the_backup_and_checks_both_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("before.wav");
        let input = dir.path().join("new.wav");
        let old = vec![19_u8; 480_000];
        let incoming = vec![33_u8; 270_000];
        std::fs::write(&source, &old)?;
        std::fs::write(&input, &incoming)?;
        let a = assets::sha256(&old);
        let b = assets::sha256(&incoming);
        for (known, expected, at, range) in [
            (&a, &a, 0, 0..64),
            (&b, &b, 0, 0..64),
            (&a, &b, 0, 0..270_001),
            (&a, &b, u64::MAX, 0..8),
            (&a, &b, 479_999, 0..8),
            (&a, &b, 1, 5..5),
        ] {
            assert!(replace_wav(&source, known, &input, expected, Some((at, range))).is_err());
            assert_eq!(std::fs::read(&source)?, old);
            assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
        }
        // A stale or overrunning later piece never installs an earlier piece.
        for (hash, span) in [(&a, 0..12), (&b, 0..13)] {
            assert!(
                replace_wav_parts(
                    &source,
                    &a,
                    479_980,
                    &[(&input, &b, 0..8), (&input, hash, span)]
                )
                .is_err()
            );
            assert_eq!(std::fs::read(&source)?, old);
            assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
        }
        let (backup, digest) =
            replace_wav(&source, &a, &input, &b, Some((130_991, 131_064..266_001)))?;
        let mut expected = old.clone();
        expected[130_991..265_928].copy_from_slice(&incoming[131_064..266_001]);
        assert_eq!(std::fs::read(&source)?, expected);
        assert_eq!(assets::sha256(&expected), digest);
        assert_eq!(std::fs::read(&backup)?, old);
        let (saved, hash) = replace_wav(&source, &digest, &backup, &a, None)?;
        assert_eq!(hash, a);
        assert_eq!(std::fs::read(&source)?, old);
        assert_eq!(std::fs::read(saved)?, expected);
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn something_unreadable_goes_back_to_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Song.ptx");
        // Reading a folder fails for everyone.
        std::fs::create_dir(&path).unwrap();
        let mut temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        temp.write_all(b"next").unwrap();
        let temp = temp.into_temp_path();
        if trade(&temp, &path).is_err() {
            return;
        }
        let error = settle(temp, &path, &|p| Ok(std::fs::read(p)? == b"known"), &|p| {
            Ok(std::fs::read(p)? == b"next")
        })
        .unwrap_err();
        assert!(error.to_string().contains("cannot be read"), "{error}");
        assert!(path.is_dir());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    /// Both ways, with another program saving after the last look at the file.
    #[test]
    fn a_version_saved_in_the_last_moment_survives() {
        for traded in [true, false] {
            for (there, kept) in [(&b"known"[..], true), (b"theirs", false)] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("Song.ptx");
                std::fs::write(&path, there).unwrap();
                let mut temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
                temp.write_all(b"next").unwrap();
                let temp = temp.into_temp_path();
                let done = if traded {
                    if trade(&temp, &path).is_err() {
                        continue;
                    }
                    settle(temp, &path, &|p| Ok(std::fs::read(p)? == b"known"), &|p| {
                        Ok(std::fs::read(p)? == b"next")
                    })
                } else {
                    step_aside(temp, &path, &|p| Ok(std::fs::read(p)? == b"known"), ".ptx")
                };
                assert_eq!(done.is_ok(), kept);
                let now = std::fs::read(&path).unwrap();
                if kept {
                    assert_eq!(now, b"next");
                    assert_eq!(std::fs::read(done.unwrap()).unwrap(), b"known");
                } else {
                    assert_eq!(now, b"theirs");
                    assert_eq!(files(dir.path()), [b"theirs"]);
                }
            }
        }
    }
}
