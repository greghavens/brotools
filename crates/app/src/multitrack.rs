//! Records any set of an interface's inputs in one stream, each to its own
//! track and file. One interleaved queue keeps every track sample-aligned.
//! The callback owns no file handles or blocking primitives.
use super::*;
use brotools_engine::timecode::Timecode;
use brotools_engine::{Container, Depth, Reserved, WavTake};
use cpal::Sample;
use listen::Ear;
use overdub::{Clock, Fit};
use record::Passes;
use rtrb::{Consumer, Producer, RingBuffer};
use stage::Line;
use std::{
    collections::BTreeSet,
    io::{Seek, Write},
    sync::{
        Mutex, MutexGuard, OnceLock,
        atomic::{
            AtomicU32,
            Ordering::{AcqRel, Acquire, Release},
        },
    },
};

/// Channels of the input device, counted from zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Inputs {
    Mono(u16),
    Stereo(u16, u16),
}
impl Inputs {
    pub fn highest(self) -> u16 {
        match self {
            Self::Mono(n) => n,
            Self::Stereo(left, right) => left.max(right),
        }
    }
    fn list(self) -> Vec<u16> {
        match self {
            Self::Mono(n) => vec![n],
            Self::Stereo(left, right) => vec![left, right],
        }
    }
}

impl From<audio_io::Pick> for Inputs {
    fn from(pick: audio_io::Pick) -> Self {
        if pick.stereo {
            Self::Stereo(pick.first, pick.last())
        } else {
            Self::Mono(pick.first)
        }
    }
}

/// What passes around a take. It is captured as well, but is no part of it.
#[derive(Default)]
pub struct Around {
    /// A count-off, in which the timeline stands still.
    pub count: stage::Count,
    /// Frames that are played before the take and after it.
    pub rolls: [u64; 2],
    /// Tracks whose inputs are heard in the take only, and in the count-off.
    pub cue: Option<Arc<[AtomicBool]>>,
}
/// One armed track.
#[derive(Clone, Debug)]
pub struct Armed {
    /// The caller's own track number, returned with the finished take.
    pub track: usize,
    pub inputs: Inputs,
    pub depth: Depth,
    /// A new WAV file. A free name beside it is used if it appears meanwhile.
    pub path: PathBuf,
    /// Another one for the right input of a stereo track. Otherwise the first
    /// holds both.
    pub right: Option<PathBuf>,
}
impl Armed {
    /// Every file of the track and how many channels it holds.
    fn files(&self) -> Vec<(&PathBuf, u16)> {
        let channels = self.inputs.list().len() as u16;
        match &self.right {
            Some(right) => vec![(&self.path, 1), (right, 1)],
            None => vec![(&self.path, channels)],
        }
    }
}
/// Channels of the widest file, which decide how long a take can get.
pub fn widest(armed: &[Armed]) -> u16 {
    let files = armed.iter().flat_map(Armed::files);
    files.map(|(_, channels)| channels).max().unwrap_or(1)
}

/// A block came up to the limit, so from then on it can only become less.
const SHUT: u64 = 1 << 63;

/// What ends a take early, in the order it is told. Things that fail together
/// have no order that would mean anything, so all of them are named.
#[derive(Clone, Copy)]
enum Cause {
    Output,
    Input,
    Block,
    Sample,
    Disk,
    Full,
    File,
}
pub const OUTPUT_LOST: &str = "the playback device failed";
const WHY: [&str; 7] = [
    OUTPUT_LOST,
    "the input device stopped",
    "the input sent an incomplete block",
    "the input sent something that is no sound",
    "the disk was too slow to keep up",
    "the file reached its largest size",
    "a file could not be written",
];

/// What one take shares between its callback, its writer and the desktop.
pub struct Shared {
    passes: Option<Passes>,
    clock: Option<Arc<Clock>>,
    /// Captured frames after which the take is complete.
    /// Perhaps with `SHUT`.
    limit: AtomicU64,
    /// Most frames any of the files can hold.
    ceiling: u64,
    /// Only the ceiling ends this take so far.
    open: AtomicBool,
    rate: u32,
    frames: AtomicU64,
    high_water: AtomicU64,
    /// Two per track.
    peaks: Vec<AtomicU32>,
    notices: Notices,
    /// Longest all-zero span following signal, in capture frames.
    quiet: OnceLock<u64>,
    /// One bit for each `Cause` so far. Any of them ends the take.
    causes: AtomicU32,
    /// A stop was asked for, which playback may not have heard of yet.
    leaving: AtomicBool,
    stop: AtomicBool,
    /// The callback is adding a block. It adds none once it sees `stop`.
    busy: AtomicBool,
    /// The driver never returned from its last block.
    stalled: AtomicBool,
    /// The writer deletes its files, however late it gets to it.
    cancelled: AtomicBool,
    /// It does so if the take ended before its start.
    lapses: AtomicBool,
    /// The files of the take, by their place in it, that nobody wants.
    unwanted: OnceLock<Vec<bool>>,
    /// The writer waits, as for a slow disk.
    #[cfg(test)]
    held: AtomicBool,
    /// It does so now.
    #[cfg(test)]
    waits: AtomicBool,
    /// The callback is to wait before its block is counted (1), or does (2).
    #[cfg(test)]
    midway: AtomicU32,
    /// The lead and drift that set the end. Estimates go on moving, but the
    /// take is placed by these, as it holds no more. The callback never looks.
    ended: Mutex<Option<Fit>>,
    /// The shared input that this take is recorded from.
    input: OnceLock<Arc<Line>>,
    /// The output that the session plays on.
    output: OnceLock<Arc<Line>>,
    /// Names no take may get. The callback never reads them.
    reserved: OnceLock<Reserved>,
    /// The clock that capture times are written in.
    code: OnceLock<Timecode>,
}
impl Shared {
    /// Ends the take. Callbacks may call it, once all they add is counted.
    fn fail(&self, cause: Cause) {
        self.causes.fetch_or(1 << cause as u32, SeqCst);
    }
    pub(crate) fn failed(&self) -> bool {
        self.causes.load(SeqCst) != 0
    }
    /// Why the take ended early. Never for a callback.
    fn why(&self) -> String {
        let causes = self.causes.load(SeqCst);
        let all = WHY.iter().enumerate();
        let all = all
            .filter(|(n, _)| causes & 1 << n != 0)
            .map(|(_, why)| *why);
        let all = all.collect::<Vec<_>>();
        match all.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => all.concat(),
        }
    }
    /// It ended without anyone having asked for that.
    fn broke(&self) -> bool {
        self.failed() && !self.leaving.load(Acquire)
    }
    /// So far only what plays before the take was heard.
    fn early(&self) -> bool {
        let heard = self
            .frames
            .load(Acquire)
            .saturating_add_signed(-self.lead());
        let before = self.rolls().0;
        before > 0 && heard.min(self.span()) <= before as u64
    }
    /// The output was lost inside the take itself. Never for a callback.
    fn cut(&self) -> bool {
        self.lose();
        self.clock.as_ref().is_some_and(|c| c.cut(self.planned()))
    }
    /// Has the clock know of a lost output. Never for a callback.
    fn lose(&self) {
        let lost = self.output.get().and_then(|line| line.lost());
        if let Some((clock, at)) = self.clock.as_ref().zip(lost) {
            clock.lose(at);
        }
    }
    fn unwanted(&self, n: usize) -> bool {
        self.unwanted.get().is_some_and(|u| u.get(n) == Some(&true))
    }
    fn reserved(&self) -> &Reserved {
        self.reserved.get_or_init(Reserved::default)
    }
    fn new(armed: &[Armed], rate: u32, passes: Option<Passes>, clock: Option<Arc<Clock>>) -> Self {
        let ceiling = record::riff_limit(widest(armed));
        // With a clock, how many frames precede the start is not yet known.
        let planned = passes.filter(|_| clock.is_none()).map(Passes::total);
        Self {
            passes,
            limit: AtomicU64::new(planned.unwrap_or(ceiling).min(ceiling)),
            ceiling,
            open: AtomicBool::new(planned.is_none()),
            rate,
            clock,
            frames: AtomicU64::new(0),
            high_water: AtomicU64::new(0),
            peaks: (0..2 * armed.len()).map(|_| AtomicU32::new(0)).collect(),
            notices: Notices::default(),
            quiet: OnceLock::new(),
            causes: AtomicU32::new(0),
            leaving: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            ended: Mutex::default(),
            input: OnceLock::new(),
            output: OnceLock::new(),
            reserved: OnceLock::new(),
            code: OnceLock::new(),
            busy: AtomicBool::new(false),
            stalled: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            lapses: AtomicBool::new(false),
            unwanted: OnceLock::new(),
            #[cfg(test)]
            held: AtomicBool::new(false),
            #[cfg(test)]
            waits: AtomicBool::new(false),
            #[cfg(test)]
            midway: AtomicU32::new(0),
        }
    }
    /// Captured frames that end the take.
    fn limit(&self) -> u64 {
        self.limit.load(Acquire) & !SHUT
    }
    /// Frames before the take, and after it. Below zero its first ones had passed.
    fn rolls(&self) -> (i64, u64) {
        let clock = self.clock.as_ref();
        clock.map_or((0, 0), |c| (c.before(), c.rolls[1]))
    }
    fn counted(&self) -> u64 {
        self.clock.as_ref().map_or(0, |c| c.held())
    }
    /// All that is planned to play, with what comes before and after.
    fn total(&self) -> u64 {
        let after = self.rolls().1;
        self.planned().saturating_add(after)
    }
    /// Everything planned up to the end of the take itself.
    fn planned(&self) -> u64 {
        let own = self.passes.map_or(u64::MAX, Passes::total);
        match own {
            u64::MAX => own,
            own => own.saturating_add_signed(self.rolls().0),
        }
    }
    /// The same, as far as it was heard.
    fn needed(&self) -> u64 {
        self.span().min(self.planned())
    }
    /// Heard frames the take may cover.
    fn span(&self) -> u64 {
        let total = self.total();
        total.min(self.clock.as_ref().map_or(u64::MAX, |c| c.span()))
    }
    fn lead(&self) -> i64 {
        let kept = self.ended().as_ref().map(|e| e.lead);
        let lead = kept.or_else(|| self.clock.as_ref()?.lead());
        lead.unwrap_or(0)
    }
    /// The device reported trouble, which no longer matters after the end.
    pub fn fault(&self, kind: cpal::ErrorKind) {
        self.faults(kind, 1);
    }
    /// So many of one kind since the last block.
    pub fn faults(&self, kind: cpal::ErrorKind, count: u64) {
        if self.stop.load(SeqCst) {
            return;
        }
        let frames = self.frames.load(Relaxed);
        // Even then, a gap would bend the measured drift.
        if let Some(clock) = &self.clock
            && kind == cpal::ErrorKind::Xrun
        {
            clock.missed_input(frames);
        }
        if frames < self.limit() && !self.notices.add(kind, count, frames) {
            self.fail(Cause::Input);
        }
    }
    /// Follow the clock from the writer thread.
    fn bound(&self) {
        let Some(clock) = &self.clock else { return };
        clock.follow();
        // After the end of the take, the last of it may still come in.
        if self.cut() {
            self.fail(Cause::Output);
        }
        let span = self.span();
        if span == u64::MAX || !clock.given(span) {
            return;
        }
        let Some((lead, by)) = clock.ending() else {
            return;
        };
        let settled = clock.settled();
        // Allow for the first estimates being off.
        let spare = if settled { 0 } else { self.rate / 10 };
        let warp = by.map(|f| f.warp);
        let first = clock.reach(span, lead, warp).saturating_add(spare.into());
        let holds = |frames: u64| self.holds(lead, warp, frames);
        let mut ended = self.ended();
        let mut old = self.limit.load(Acquire);
        // Only the callback interferes, and only within one block.
        loop {
            let most = old & !SHUT;
            let taken = self.frames.load(Acquire);
            let shut = old & SHUT != 0 || taken >= most;
            // A slow writer may set the end below what was captured. The last
            // block may still be on its way, unless the take was stopped.
            let have = match self.stop.load(SeqCst) && !self.busy.load(SeqCst) {
                true => self.frames.load(Acquire),
                false => taken.max(most),
            };
            // Once capture came up to the end, what set it stays, unless a gap
            // moved the take and enough was captured for that.
            let fit = match *ended {
                _ if !shut => by.filter(|_| settled),
                Some(fit) if clock.still(&fit) || !holds(have) => Some(fit),
                None if !settled || !holds(have) => None,
                _ => by,
            };
            let new = fit.map_or(first, |f| clock.reach(span, f.lead, Some(f.warp)));
            let new = new.min(if shut { most } else { self.ceiling });
            if new < self.ceiling {
                self.open.store(false, Release);
            }
            let set = new | old & SHUT;
            match self.limit.compare_exchange(old, set, AcqRel, Acquire) {
                Ok(_) => {
                    *ended = fit;
                    return;
                }
                Err(now) => old = now,
            }
        }
    }
    /// So many captured frames hold all of the take itself, if these place it.
    fn holds(&self, lead: i64, warp: Option<retime::Warp>, frames: u64) -> bool {
        let needed = i128::from(self.needed());
        let reaches = |frames: u64, lead: i64| i128::from(frames) - i128::from(lead) >= needed;
        let fixed = warp.filter(|w| self.corrects(w, frames));
        reaches(frames, lead) && fixed.is_none_or(|w| reaches(w.length(frames), w.lead))
    }
    /// A take of so many captured frames is brought onto the playback clock.
    fn corrects(&self, warp: &retime::Warp, frames: u64) -> bool {
        // A gap cannot be stretched away, unless it follows the take.
        let whole = || {
            let held = i128::from(warp.length(frames)) - i128::from(warp.lead);
            let heard = held.clamp(0, i128::from(self.needed())) as u64;
            let read = warp.first(self.rolls().0)..warp.needed(heard).min(frames) as i64;
            let clock = self.clock.as_ref();
            clock.is_some_and(|c| !c.broken(heard, read))
        };
        self.drifts(warp, frames) && warp.plausible() && whole()
    }
    /// Under half a millisecond may be nothing but timing noise.
    fn drifts(&self, warp: &retime::Warp, frames: u64) -> bool {
        warp.slip(frames) >= f64::from(self.rate) / 2000.
    }
    /// What set the end. Never for a callback.
    fn ended(&self) -> MutexGuard<'_, Option<Fit>> {
        self.ended.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// How many frames the callback, about to add `count` to those `taken`, has
    /// room for if `limit` is where it saw the end.
    fn room(&self, limit: u64, taken: u64, count: u64) -> u64 {
        let left = |limit: u64| (limit & !SHUT).saturating_sub(taken);
        // Behind what was left out nothing is added, wherever the end is now.
        if count < left(limit) || limit & SHUT != 0 {
            return left(limit);
        }
        // What is left out cannot come back, so from here on the writer must
        // not put the end off. This tells where it is now.
        let left = left(self.limit.fetch_or(SHUT, AcqRel));
        if count < left {
            // It was just put off to behind this block, so nothing is left out.
            self.limit.fetch_and(!SHUT, AcqRel);
        }
        left
    }
}

/// Everything the input callback owns.
pub struct Capture {
    queue: Producer<f32>,
    pub shared: Arc<Shared>,
    /// Device channels in queue order, and the meter each one feeds.
    lanes: Vec<(usize, usize)>,
    peaks: Vec<f32>,
    channels: usize,
    seen: u64,
}
impl Capture {
    fn new(armed: &[Armed], channels: usize, shared: Arc<Shared>, queue: Producer<f32>) -> Self {
        let lanes = armed
            .iter()
            .enumerate()
            .flat_map(|(i, a)| {
                let list = a.inputs.list().into_iter().enumerate();
                list.map(move |(side, c)| (usize::from(c), 2 * i + side))
            })
            .collect::<Vec<_>>();
        Self {
            queue,
            shared,
            peaks: vec![0.; lanes.len()],
            lanes,
            channels,
            seen: 0,
        }
    }
    pub(crate) fn push<T: SizedSample>(&mut self, data: &[T], now: Instant, latency: Duration)
    where
        f32: FromSample<T>,
    {
        if !data.len().is_multiple_of(self.channels) {
            self.shared.fail(Cause::Block);
            return;
        }
        // Either this sees the stop, or the writer sees and awaits the block.
        self.shared.busy.store(true, SeqCst);
        if !self.over() {
            if let Some(clock) = &self.shared.clock {
                clock.captured(self.seen, now, latency);
            }
            self.seen += (data.len() / self.channels) as u64;
            self.commit(data);
        }
        self.shared.busy.store(false, SeqCst);
    }
    /// The take was asked to stop, so nothing more is added.
    pub fn over(&self) -> bool {
        self.shared.stop.load(SeqCst)
    }
    fn commit<T: SizedSample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        let shared = &*self.shared;
        if shared.failed() {
            return;
        }
        let frames = data.chunks_exact(self.channels);
        let taken = shared.frames.load(Relaxed);
        let limit = shared.limit.load(Acquire);
        let room = shared.room(limit, taken, frames.len() as u64);
        let mut count = frames
            .len()
            .min(usize::try_from(room).unwrap_or(usize::MAX));
        // Filling the file is no planned end.
        let full = frames.len() as u64 >= room && shared.open.load(Acquire);
        let mut fault = full.then_some(Cause::Full);
        if count == 0 {
            if let Some(cause) = fault {
                shared.fail(cause);
            }
            return;
        }
        let width = self.lanes.len();
        let free = self.queue.slots();
        let used = self.queue.buffer().capacity() - free;
        shared
            .high_water
            .fetch_max((used + count * width) as u64, Relaxed);
        // All tracks lose the same block, so they stay aligned.
        if count * width > free {
            shared.fail(Cause::Disk);
            return;
        }
        self.peaks.fill(0.);
        for (n, frame) in frames.clone().take(count).enumerate() {
            let mut bad = false;
            for (peak, (channel, _)) in self.peaks.iter_mut().zip(&self.lanes) {
                let x = f32::from_sample(frame[*channel]).abs();
                bad |= !x.is_finite();
                *peak = peak.max(x);
            }
            if bad {
                fault = Some(Cause::Sample);
                count = n;
                break;
            }
        }
        let lanes = &self.lanes;
        let samples = frames
            .take(count)
            .flat_map(|frame| lanes.iter().map(|lane| f32::from_sample(frame[lane.0])));
        if let Ok(chunk) = self.queue.write_chunk_uninit(count * width) {
            chunk.fill_from_iter(samples);
        }
        for (peak, (_, meter)) in self.peaks.iter().zip(&self.lanes) {
            // Nonnegative floats order like their bits.
            shared.peaks[*meter].fetch_max(peak.to_bits(), Relaxed);
        }
        #[cfg(test)]
        while shared.midway.load(SeqCst) != 0 {
            let _ = shared.midway.compare_exchange(1, 2, SeqCst, SeqCst);
            thread::sleep(Duration::from_millis(1));
        }
        shared.frames.fetch_add(count as u64, Release);
        if let Some(cause) = fault {
            shared.fail(cause);
        }
    }
}

/// The best way to open an input that has channel `must`, and as many of the
/// others as it can.
pub fn suit(
    device: &cpal::Device,
    rate: u32,
    block: Option<u32>,
    must: Option<u16>,
    wishes: impl IntoIterator<Item = u16>,
) -> Result<cpal::SupportedStreamConfig> {
    let native = device.default_input_config()?.channels();
    let configs = device.supported_input_configs()?.collect::<Vec<_>>();
    let chosen = audio_io::choose_reach(&configs, rate, block, native, must, wishes);
    let what = must.map_or("these inputs".into(), |first| {
        let reach = audio_io::Pick {
            first,
            stereo: false,
        };
        format!("input {reach}")
    });
    Ok(chosen.ok_or_else(|| {
        format!("device cannot open {what} at {rate} Hz and requested buffer size")
    })?)
}
fn capacity(rate: u32, width: usize) -> usize {
    // Ten seconds, up to 64 MB. Whole frames only.
    let most = (16_000_000 / width).max(16384);
    (rate as usize).saturating_mul(10).clamp(16384, most) * width
}

/// How long a driver may take over one block after its stream was closed.
const STALL: Duration = Duration::from_secs(2);

struct File {
    temp: tempfile::NamedTempFile,
    path: PathBuf,
    channels: u16,
    depth: Depth,
}
/// Where each take ended up, or why it did not.
type Written = Vec<std::result::Result<Kept, String>>;
/// A recording, and the open file itself, since another one may get its name.
pub(crate) type Kept = (PathBuf, Option<std::fs::File>);

/// A track with all of its files, or why it has no take.
type Take = (usize, std::result::Result<Vec<Kept>, String>);
/// The corrected files of a track and their lengths.
type Fixes = Option<Vec<(Kept, u64)>>;

/// Move everything queued to disk until told to stop, then publish each file.
fn write(
    queue: &mut Consumer<f32>,
    shared: &Shared,
    mut files: Vec<File>,
    rate: u32,
) -> (u64, Written) {
    // Never unlink a recoverable take on an I/O error. A failed flush may
    // leave an incomplete WAV, so preserve the path for inspection.
    for file in &mut files {
        file.temp.disable_cleanup(true);
    }
    let (frames, faults) = fill(queue, shared, &mut files, rate);
    // Only now is all of it known that a last block may have brought.
    shared.bound();
    // A stalled one stays where its caller was told.
    let told = shared.stalled.load(Acquire);
    if shared.lapses.load(Acquire) && !told && shared.early() {
        shared.cancelled.store(true, Release);
    }
    let publish = |(n, (file, fault)): (usize, (File, Option<String>))| {
        let retained = file.temp.path().to_owned();
        if shared.cancelled.load(Acquire) || shared.unwanted(n) {
            let gone = file.temp.close().err();
            let gone = gone.map(|e| format!("could not delete {}: {e}", retained.display()));
            // This ended the other recordings too.
            let name = file.path.file_name().unwrap_or_default().to_string_lossy();
            let fault = fault.map(|e| format!("recording write failed for {name}: {e}"));
            let told = [fault, gone].into_iter().flatten().collect::<Vec<_>>();
            return match told.is_empty() {
                true => Ok((retained, None)),
                false => Err(told.join(". ")),
            };
        }
        if let Some(e) = fault {
            let kept = retained.display();
            return Err(format!(
                "recording write failed: {e}. Unfinished take retained at {kept}"
            ));
        }
        // The caller was already told where these are.
        if shared.stalled.load(Acquire) {
            return Ok((retained, None));
        }
        if frames == 0 {
            let _ = file.temp.close();
            let told = "capture stopped before receiving any audio".into();
            return Err(because(told, &shared.why()));
        }
        Ok(settle(file.temp, &file.path, shared.reserved()))
    };
    let written = files
        .into_iter()
        .zip(faults)
        .enumerate()
        .map(publish)
        .collect();
    (frames, written)
}

/// Give the file its name, or a free one beside it.
pub(crate) fn settle(mut temp: tempfile::NamedTempFile, path: &Path, reserved: &Reserved) -> Kept {
    let folder = path.parent().and_then(|p| p.canonicalize().ok());
    let barred = |target: &Path| {
        let whole = folder.as_ref().zip(target.file_name());
        whole.is_some_and(|(folder, name)| reserved.contains(&folder.join(name)))
    };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ending = path.extension().unwrap_or_default().to_string_lossy();
    for i in 1..1024 {
        let target = if i == 1 {
            path.to_owned()
        } else {
            path.with_file_name(format!("{stem} {i}.{ending}"))
        };
        if barred(&target) {
            continue;
        }
        match temp.persist_noclobber(&target) {
            Ok(file) => return (target, Some(file)),
            Err(e) => {
                temp = e.file;
                if !target.exists() {
                    break;
                }
            }
        }
    }
    let retained = temp.path().to_owned();
    match temp.keep() {
        Ok((file, path)) => (path, Some(file)),
        Err(_) => (retained, None),
    }
}

fn fill(
    queue: &mut Consumer<f32>,
    shared: &Shared,
    files: &mut [File],
    rate: u32,
) -> (u64, Vec<Option<String>>) {
    let widths = files.iter().map(|f| f.channels).collect::<Vec<_>>();
    let width = widths.iter().map(|n| usize::from(*n)).sum::<usize>();
    let owner = widths
        .iter()
        .enumerate()
        .flat_map(|(i, n)| std::iter::repeat_n(i, usize::from(*n)))
        .collect::<Vec<_>>();
    // Once capture is over, an error is the trouble of that file alone.
    let broken = || {
        if !shared.stop.load(SeqCst) {
            shared.fail(Cause::File);
        }
    };
    let mut faults = vec![None; files.len()];
    let mut writers = files
        .iter_mut()
        .zip(&mut faults)
        .map(|(file, fault)| {
            let container = Container::of(&file.path).unwrap_or_default();
            let out = file.temp.as_file_mut();
            let writer = WavTake::within(container, out, file.channels, rate, file.depth);
            match writer {
                Ok(writer) => Some(writer),
                Err(e) => {
                    broken();
                    *fault = Some(e.to_string());
                    None
                }
            }
        })
        .collect::<Vec<_>>();
    let mut frames = 0;
    let mut after_signal = false;
    let mut silent = 0u64;
    let mut longest = 0;
    let mut asked = None;
    loop {
        // A failure only asks the callback to stop. Drain until no block can
        // follow, however long the driver takes.
        let stopping = shared.stop.load(SeqCst);
        let stopped = stopping && !shared.busy.load(SeqCst);
        let late = stopping && asked.get_or_insert_with(Instant::now).elapsed() > STALL;
        if late && !stopped && !shared.stalled.load(Relaxed) {
            flush(&mut writers, &mut faults, broken);
            shared.stalled.store(true, Release);
        }
        loop {
            #[cfg(test)]
            while shared.held.load(Acquire) && !shared.stop.load(SeqCst) {
                shared.waits.store(true, Release);
                thread::sleep(Duration::from_millis(1));
            }
            // Even a long backlog must not delay the end of the take.
            shared.bound();
            // Checkpoint the headers once a second.
            let second = u64::from(rate) - frames % u64::from(rate);
            let most = second.min(4096) as usize;
            let count = (queue.slots() / width).min(most);
            let Ok(chunk) = queue.read_chunk(count * width) else {
                break;
            };
            if count == 0 {
                break;
            }
            let (first, second) = chunk.as_slices();
            // The ring capacity, writes and reads are all whole frames.
            // Check the raw input here, before quantization, off the audio thread.
            for frame in first.chunks_exact(width).chain(second.chunks_exact(width)) {
                let mut signal = false;
                for (&x, &i) in frame.iter().zip(&owner) {
                    signal |= x != 0.;
                    let write = |w: &mut WavTake<_>| w.write_sample(x);
                    attempt(&mut writers[i], &mut faults[i], broken, write);
                }
                if signal {
                    after_signal = true;
                    silent = 0;
                } else if after_signal {
                    silent += 1;
                    longest = longest.max(silent);
                }
            }
            chunk.commit_all();
            frames += count as u64;
            if frames.is_multiple_of(u64::from(rate)) {
                flush(&mut writers, &mut faults, broken);
            }
        }
        if stopped {
            break;
        }
        thread::sleep(Duration::from_millis(4));
    }
    if longest >= u64::from(rate) {
        let _ = shared.quiet.set(longest);
    }
    if frames != shared.frames.load(Acquire) {
        shared.fail(Cause::File);
    }
    for (writer, fault) in writers.iter_mut().zip(&mut faults) {
        attempt(writer, fault, || (), WavTake::finalize);
    }
    for (file, fault) in files.iter().zip(&mut faults) {
        if let Err(e) = file.temp.as_file().sync_all() {
            fault.get_or_insert(e.to_string());
        }
    }
    (frames, faults)
}
fn flush<W: Write + Seek>(
    writers: &mut [Option<WavTake<W>>],
    faults: &mut [Option<String>],
    broken: impl Fn() + Copy,
) {
    for (writer, fault) in writers.iter_mut().zip(faults) {
        attempt(writer, fault, broken, WavTake::flush);
    }
}
/// A writer that fails is done. Anything more could land in the wrong place,
/// so its file only gets a header for the audio it holds.
fn attempt<W: Write + Seek>(
    writer: &mut Option<WavTake<W>>,
    fault: &mut Option<String>,
    broken: impl FnOnce(),
    act: impl FnOnce(&mut WavTake<W>) -> Result<()>,
) {
    let Some(Err(e)) = writer.as_mut().map(act) else {
        return;
    };
    broken();
    fault.get_or_insert(e.to_string());
    if let Some(Err(e)) = writer.take().map(WavTake::mend) {
        let told = fault.get_or_insert_default();
        told.push_str(&format!(", and its header was not updated: {e}"));
    }
}

fn because(told: String, why: &str) -> String {
    match why {
        "" => told,
        _ => format!("{told}: {why}"),
    }
}

/// Part of a recording and where it belongs on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub pass: u32,
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
}
/// One track's finished recording.
#[derive(Clone, Debug)]
pub struct TrackTake {
    pub track: usize,
    pub path: PathBuf,
    /// The right side, if it has a file of its own.
    pub right: Option<PathBuf>,
    /// The recording as captured, if `path` holds a copy with drift removed.
    #[allow(dead_code)] // The editor records on one device.
    pub original: Option<PathBuf>,
    /// How that copy was made.
    pub warp: Option<retime::Warp>,
    /// Timeline frame where recording was asked to begin.
    pub start: u64,
    /// Captured frames before that point, negative if capture began late.
    pub lead: i64,
    /// Frames of the file's audio after `lead` that belong to the take.
    pub span: u64,
    pub rate: u32,
    pub passes: Option<Passes>,
    /// It holds less than it was to hold.
    pub partial: bool,
    /// Why.
    pub cause: String,
    /// Frames of the take itself that it holds.
    pub kept: u64,
    pub notices: String,
}
impl TrackTake {
    /// Timeline frame of what lies after so many captured frames.
    pub fn place(&self, captured: u64) -> u64 {
        let after = match &self.warp {
            Some(w) => ((captured as f64 - w.origin) / w.step).round() as i64,
            None => captured as i64 - self.lead,
        };
        self.start.saturating_add(after.max(0) as u64)
    }
    /// Clips for a file of `total` frames, one per loop pass.
    pub fn placements(&self, total: u64) -> Vec<Placement> {
        let heard = i128::from(total) - i128::from(self.lead);
        let heard = heard.min(i128::from(self.span));
        let first = (-i128::from(self.lead)).max(0);
        let (length, count) = self
            .passes
            .map_or((heard.max(1), 1), |p| (i128::from(p.frames), p.count));
        (0..count)
            .map(|pass| (pass, i128::from(pass) * length))
            .filter_map(|(pass, at)| {
                let from = at.max(first);
                let frames = (at + length).min(heard) - from;
                (frames > 0).then(|| Placement {
                    pass,
                    start: self.start + (from - at) as u64,
                    offset: (from + i128::from(self.lead)) as u64,
                    frames: frames as u64,
                })
            })
            .collect()
    }
    /// Frames of the take itself in a file of `total` frames.
    fn held(&self, total: u64) -> u64 {
        self.placements(total).iter().map(|p| p.frames).sum()
    }
    /// A session holding only this take, its clips in place and media bound.
    pub fn session(&self, project: &Path) -> Result<Session> {
        let mut doc = Session::stems(project, std::slice::from_ref(&self.path))?;
        if let Some(right) = &self.right {
            let mut other = Session::stems(project, std::slice::from_ref(right))?;
            let track = &mut doc.tracks[0];
            let clip = other.tracks.remove(0).clips.remove(0);
            if other.sample_rate != doc.sample_rate || clip.frames != track.clips[0].frames {
                return Err("the sides of the recording do not fit together".into());
            }
            track.name = both_sides(&track.name);
            track.clips[0].right = Some(brotools_engine::Side {
                media: clip.media,
                sha256: None,
            });
        }
        if doc.sample_rate != self.rate {
            return Err("recorded sample rate changed".into());
        }
        doc.bind_media(project)?;
        let mut source = doc.tracks.pop().ok_or("no recorded source")?;
        if self.partial {
            source.name.push_str(" [partial]");
        }
        if !self.notices.is_empty() {
            source.name.push_str(&format!(" [{}]", self.notices));
        }
        let places = self.placements(source.clips[0].frames);
        for (lane, place) in places.into_iter().enumerate() {
            let mut track = source.clone();
            if self.passes.is_some() {
                // Lanes count from zero even if a pass was missed entirely.
                track.mute = lane != 0;
                track.name = format!("{} · Pass {}", track.name, place.pass + 1);
                track.take = Some(brotools_engine::Take {
                    group: 1,
                    lane: lane as u32,
                    side: 0,
                });
            }
            let clip = &mut track.clips[0];
            (clip.start, clip.offset, clip.frames) = (place.start, place.offset, place.frames);
            doc.tracks.push(track);
        }
        if doc.tracks.is_empty() {
            return Err("recording ended before playback was heard".into());
        }
        Ok(doc)
    }
    /// Save the take's position in a session of its own beside the recording.
    pub fn recover(&self) -> Result<PathBuf> {
        for i in 0..1024 {
            let target = if i == 0 {
                self.path.with_added_extension("recovery.brotools")
            } else {
                self.path
                    .with_added_extension(format!("{i}.recovery.brotools"))
            };
            if target.try_exists()? {
                continue;
            }
            match self.session(&target)?.save_new(&target) {
                Ok(()) => return Ok(target),
                Err(_) if target.try_exists()? => continue,
                Err(e) => return Err(e),
            }
        }
        Err("recovery filenames occupied".into())
    }
}

pub struct Finished {
    pub originals: std::collections::BTreeMap<usize, Vec<brotools_engine::NewFile>>,
    pub takes: Vec<TrackTake>,
    /// Tracks without a usable take, and where any audio was kept.
    pub errors: Vec<(usize, String)>,
    /// It ended before its start and is deleted, for this reason if any.
    pub lapsed: Option<String>,
}

/// A running recording. Dropping it stops and still publishes the files.
pub struct Multitrack {
    pub input_label: String,
    pub start: u64,
    pub rate: u32,
    /// A stream of its own, which only a take without playback has.
    stream: Option<cpal::Stream>,
    writer: Option<thread::JoinHandle<(u64, Written)>>,
    shared: Arc<Shared>,
    /// Each track and how many files it has, one after the other.
    tracks: Vec<(usize, usize)>,
    /// Where each file is written until it gets its name.
    spools: Vec<PathBuf>,
    playback: Option<Arc<Control>>,
    capacity: usize,
}
impl Multitrack {
    /// Record with playback stopped. Nothing is monitored.
    #[allow(dead_code)] // The editor goes through `record::Recording`.
    pub fn record(
        armed: &[Armed],
        hz: Option<u32>,
        start: u64,
        setup: &audio_io::Setup,
        passes: Option<Passes>,
    ) -> Result<Self> {
        let device = setup.open(true)?;
        let rate = match hz {
            Some(rate) => rate,
            None => device.default_input_config()?.sample_rate(),
        };
        Self::on(&device, armed, rate, start, setup.block, passes)
    }
    pub(crate) fn on(
        device: &cpal::Device,
        armed: &[Armed],
        rate: u32,
        start: u64,
        block: Option<u32>,
        passes: Option<Passes>,
    ) -> Result<Self> {
        let take = Self::open(device, armed, rate, start, block, passes)?;
        take.begin()?;
        Ok(take)
    }
    /// Record from the open input while `player` plays from `start`. Keep the
    /// playback until the take is finished. A pause, stop or seek through it
    /// ends the take. With passes, first loop the player over the same range.
    /// So many frames are played before the take and after it. They are captured
    /// as well, but are no part of it, and the inputs of the marked tracks are
    /// not heard then.
    pub fn overdub(
        armed: &[Armed],
        ear: &mut Ear,
        out: &mut Out,
        mut player: Player,
        start: u64,
        passes: Option<Passes>,
        around: Around,
    ) -> Result<(Self, Playback)> {
        let rate = player.sample_rate();
        let independent = !audio_io::one_clock(&ear.id, &out.id);
        let Around { count, rolls, cue } = around;
        let [before, after] = rolls;
        let before = before.min(start);
        player.approach(start - before);
        let mut clock = Clock::new(rate, player.latency() as u64, independent);
        // Without an end there is nothing after it.
        clock.rolls = [count.frames + before, passes.map_or(0, |_| after)];
        clock.counted = count.frames;
        let clock = Arc::new(clock);
        let tied = Some(clock.clone());
        let (mut take, capture) =
            Self::prepare(armed, ear.channels, rate, start, passes, tied.clone())?;
        let _ = take.shared.input.set(ear.attach(capture)?);
        // Capture must already be running when the first note is heard.
        let since = Instant::now();
        let deaf = |take: &Self| ear.runs && take.frames() == 0;
        while deaf(&take) && !take.failed() && since.elapsed() < Duration::from_millis(500) {
            thread::sleep(Duration::from_millis(1));
        }
        if take.failed() || deaf(&take) {
            return Err(take.abandon("the input delivers no audio"));
        }
        let cue = cue.map(|tracks| {
            // What plays reaches the output this late.
            let start = before + player.latency() as u64;
            let end = passes.filter(|_| after > 0);
            let end = end.map_or(u64::MAX, |p| start.saturating_add(p.total()));
            let fade = u64::from(rate / 200).max(1);
            stage::Cue {
                tracks,
                open: if before == 0 { 0..end } else { start..end },
                gone: 0,
                fade,
                wait: count.frames,
            }
        });
        match out.play_cued(player, tied, cue, count) {
            Ok(playback) => {
                let _ = take.shared.output.set(playback.line());
                take.playback = Some(playback.ctrl.clone());
                Ok((take, playback))
            }
            Err(e) => Err(take.abandon(&e.to_string())),
        }
    }
    /// Nothing was played. Say where everything captured is kept.
    fn abandon(self, cause: &str) -> Box<dyn std::error::Error> {
        let done = self.finish();
        let mut parts = vec![format!("recording could not start: {cause}")];
        for take in done.takes {
            for path in std::iter::once(&take.path).chain(&take.right) {
                parts.push(format!("Partial audio kept at {}", path.display()));
            }
        }
        parts.extend(done.errors.into_iter().map(|e| e.1));
        parts.join(". ").into()
    }
    fn open(
        device: &cpal::Device,
        armed: &[Armed],
        rate: u32,
        start: u64,
        block: Option<u32>,
        passes: Option<Passes>,
    ) -> Result<Self> {
        let highest = armed.iter().flat_map(|a| a.inputs.list()).max();
        let config = suit(device, rate, block, highest.or(Some(0)), [])?;
        let name = device.description().map(|d| d.name().to_owned());
        let format = config.sample_format();
        let input_label = format!("{} · {format:?}", name.unwrap_or("Input".into()));
        let channels = usize::from(config.channels());
        let (mut take, capture) = Self::prepare(armed, channels, rate, start, passes, None)?;
        let config = audio_io::stream_config(config, block);
        let stream = match format {
            SampleFormat::F32 => input::<f32>(device, config, capture)?,
            SampleFormat::F64 => input::<f64>(device, config, capture)?,
            SampleFormat::I32 => input::<i32>(device, config, capture)?,
            SampleFormat::I24 => input::<cpal::I24>(device, config, capture)?,
            SampleFormat::I16 => input::<i16>(device, config, capture)?,
            _ => unreachable!(),
        };
        take.input_label = input_label;
        take.stream = Some(stream);
        Ok(take)
    }
    /// Everything but the device: files, queue, writer and callback state.
    pub(crate) fn prepare(
        armed: &[Armed],
        channels: usize,
        rate: u32,
        start: u64,
        passes: Option<Passes>,
        clock: Option<Arc<Clock>>,
    ) -> Result<(Self, Capture)> {
        if armed.is_empty() || armed.len() > 256 {
            return Err("arm between 1 and 256 tracks".into());
        }
        let mapped = armed.iter().flat_map(|a| a.inputs.list());
        if mapped.into_iter().any(|c| usize::from(c) >= channels) {
            return Err("that input is not on this device".into());
        }
        if armed
            .iter()
            .any(|a| a.right.is_some() && a.inputs.list().len() != 2)
        {
            return Err("only a stereo track has a file for its right side".into());
        }
        let mut names = std::collections::BTreeSet::new();
        for (path, _) in armed.iter().flat_map(Armed::files) {
            if path.try_exists()? || !names.insert(path) {
                return Err("choose a new take filename".into());
            }
        }
        if let Some(p) = passes {
            let width = widest(armed);
            // An overdub also holds what was captured before playback.
            let spare = clock.as_ref().map_or(0, |c| c.spare(p.total()));
            if p.limit(width)?.saturating_add(spare) > record::riff_limit(width) {
                return Err("choose passes fitting a single recording".into());
            }
        } else if let Some(clock) = &clock {
            // At least a second of the take itself.
            let least = u64::from(rate);
            if clock.spare(least).saturating_add(least) > record::riff_limit(widest(armed)) {
                return Err("the count-off and the pre-roll leave no room for a recording".into());
            }
        }
        let files = armed
            .iter()
            .flat_map(|a| a.files().into_iter().map(|f| (f, a.depth)))
            .map(|((path, channels), depth)| {
                let ending = Container::of(path).unwrap_or_default().ending();
                let temp = tempfile::Builder::new()
                    .prefix(&format!(".brotools-take-{rate}Hz-start-{start}-"))
                    .suffix(&format!(".{ending}"))
                    .tempfile_in(path.parent().ok_or("no take directory")?)?;
                Ok(File {
                    temp,
                    path: path.clone(),
                    channels,
                    depth,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let width = files.iter().map(|f| usize::from(f.channels)).sum();
        let capacity = capacity(rate, width);
        let (sender, mut queue) = RingBuffer::new(capacity);
        if let (Some(clock), Some(p)) = (&clock, passes) {
            let [before, after] = clock.rolls;
            clock.plan(p.total().saturating_add(before).saturating_add(after));
        }
        let shared = Arc::new(Shared::new(armed, rate, passes, clock));
        let capture = Capture::new(armed, channels, shared.clone(), sender);
        let spools = files.iter().map(|f| f.temp.path().to_owned()).collect();
        let status = shared.clone();
        let writer = thread::Builder::new()
            .name("capture-writer".into())
            .spawn(move || write(&mut queue, &status, files, rate))?;
        let take = Self {
            input_label: String::new(),
            start,
            rate,
            stream: None,
            writer: Some(writer),
            shared,
            tracks: armed.iter().map(|a| (a.track, a.files().len())).collect(),
            spools,
            playback: None,
            capacity,
        };
        Ok((take, capture))
    }
    fn begin(&self) -> Result<()> {
        if let Some(stream) = &self.stream {
            stream.play()?;
        }
        Ok(())
    }
    /// Highest left and right level of the nth armed track since the last call.
    pub fn peaks(&self, n: usize) -> [f32; 2] {
        [0, 1].map(|side| {
            let peak = self.shared.peaks.get(2 * n + side);
            peak.map_or(0., |p| f32::from_bits(p.swap(0, Relaxed)))
        })
    }
    /// Files that takes must not be named after, although they may be missing.
    /// Tell it before the take ends. Only the first call counts.
    pub fn reserve(&self, names: Reserved) {
        let _ = self.shared.reserved.set(names);
    }
    /// The clock of the session, for capture times. Without one the timeline
    /// starts at midnight. Tell it before the take ends. Only the first counts.
    pub fn clock(&self, code: Timecode) {
        let _ = self.shared.code.set(code);
    }
    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Acquire)
    }
    /// The planned passes are complete, or the transport moved.
    pub fn reached_out(&self) -> bool {
        self.frames() >= self.shared.limit()
    }
    /// Timeline position, with the current pass and pass count.
    pub fn pass_position(&self) -> (u64, Option<(u32, u32)>) {
        let heard = self.frames().saturating_add_signed(-self.shared.lead());
        let frames = heard.min(self.shared.span());
        let before = self.shared.rolls().0;
        let passed = frames as i64 - before;
        if passed < 0 {
            let first = self.shared.passes.map(|p| (1, p.count));
            // The timeline stands still during the count-off.
            let left = before.saturating_sub_unsigned(frames.max(self.shared.counted()));
            return (self.start - left.max(0) as u64, first);
        }
        let frames = passed as u64;
        if let Some(p) = self.shared.passes {
            let pass = (frames / p.frames).min(u64::from(p.count - 1));
            (
                self.start.saturating_add(frames - pass * p.frames),
                Some((pass as u32 + 1, p.count)),
            )
        } else {
            (self.start.saturating_add(frames), None)
        }
    }
    /// The count-off is still heard.
    pub fn counting(&self) -> bool {
        let heard = self.frames().saturating_add_signed(-self.shared.lead());
        heard.min(self.shared.span()) < self.shared.counted()
    }
    /// So far only what plays before the take was heard.
    pub fn early(&self) -> bool {
        self.shared.early()
    }
    /// Playback came into the take, but nothing of that was captured.
    fn missed(&self) -> bool {
        self.early() && self.entered()
    }
    /// Playback came into the take.
    pub fn entered(&self) -> bool {
        let before = self.shared.rolls().0.max(0) as u64;
        let into = |c: &Arc<Clock>| self.shared.span().min(c.asked()) > before;
        self.shared.clock.as_ref().is_some_and(into)
    }
    /// Overload, disconnection or a write error stopped the take.
    pub fn failed(&self) -> bool {
        let shared = &*self.shared;
        // After the end or a stop, a lost input takes nothing any more.
        let gone = shared.input.get().is_some_and(|s| s.lost().is_some());
        if gone && !shared.stop.load(SeqCst) && self.frames() < shared.limit() {
            shared.fail(Cause::Input);
        }
        // The writer may be too slow to tell.
        if shared.cut() {
            shared.fail(Cause::Output);
        }
        shared.failed()
    }
    pub fn notices(&self) -> String {
        let mut parts = vec![self.shared.notices.summary()];
        if let Some(ctrl) = &self.playback {
            let output = ctrl.notices.summary();
            if !output.is_empty() {
                parts.push(format!("playback: {output}"));
            }
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" · ")
    }
    /// It ended without anyone having asked for that.
    pub fn broke(&self) -> bool {
        self.failed() && self.shared.broke()
    }
    /// Whether it failed, and playback has heard of any stop before that.
    pub fn broken(&self) -> bool {
        let clock = self.shared.clock.as_ref();
        self.failed() && (self.shared.broke() || clock.is_none_or(|c| c.left() || c.lost()))
    }
    /// If it ended before its start, `finish` deletes it.
    pub fn lapse(&self) {
        self.shared.lapses.store(true, Release);
    }
    /// The take is stopped on purpose. Tell it before the transport.
    pub fn leave(&self) {
        // It may have ended by itself, and nobody has looked since.
        if !self.failed() {
            self.shared.leaving.store(true, Release);
        }
    }
    /// Everything known of why the take ended early.
    pub fn trouble(&self) -> String {
        let parts = [self.shared.why(), self.notices()];
        let parts = parts.into_iter().filter(|p| !p.is_empty());
        parts.collect::<Vec<_>>().join(" · ")
    }
    pub fn high_water_percent(&self) -> u64 {
        self.shared.high_water.load(Relaxed) * 100 / self.capacity as u64
    }
    fn close(&mut self) -> Option<(u64, Written)> {
        self.failed();
        drop(self.stream.take());
        self.shared.stop.store(true, SeqCst);
        let writer = self.writer.take()?;
        while !writer.is_finished() {
            // The writer stays behind with the files.
            if self.shared.stalled.load(Acquire) {
                return None;
            }
            thread::sleep(Duration::from_millis(1));
        }
        writer.join().ok()
    }
    /// Stop, and have the writer delete everything this take wrote. Returns
    /// what is left.
    pub fn cancel(mut self) -> Vec<String> {
        self.shared.cancelled.store(true, Release);
        let Some((_, written)) = self.close() else {
            let left = |spool: &PathBuf| {
                format!(
                    "{} is deleted once the driver answers again",
                    spool.display()
                )
            };
            return self.spools.iter().map(left).collect();
        };
        written.into_iter().filter_map(|w| w.err()).collect()
    }
    /// Stop, and wait for every file to reach the disk. Takes from separate
    /// devices are resampled here, so a long one needs a moment.
    pub fn finish(self) -> Finished {
        self.finish_without(&BTreeSet::new())
    }
    /// The same, but the files of these tracks are deleted.
    pub fn finish_without(self, unwanted: &BTreeSet<usize>) -> Finished {
        self.finish_captures(unwanted, false)
    }
    pub fn finish_captures(mut self, unwanted: &BTreeSet<usize>, retain_ids: bool) -> Finished {
        // The track of each file, with its place in the take.
        let owners = std::mem::take(&mut self.tracks).into_iter().enumerate();
        let owners = owners.flat_map(|(n, (track, files))| std::iter::repeat_n((n, track), files));
        let owners = owners.collect::<Vec<_>>();
        let list = owners.iter().map(|(_, t)| unwanted.contains(t)).collect();
        let _ = self.shared.unwanted.set(list);
        let mut done = Finished {
            originals: Default::default(),
            takes: vec![],
            errors: vec![],
            lapsed: None,
        };
        let Some((frames, written)) = self.close() else {
            let lost = |((_, track), spool): ((usize, usize), &PathBuf)| {
                let kept = spool.display();
                let cause = "the driver or writer stopped mid-block";
                (
                    track,
                    format!("{cause}. Unfinished take retained at {kept}"),
                )
            };
            let all = owners.into_iter().zip(&self.spools);
            done.errors = all
                .filter(|((_, track), _)| !unwanted.contains(track))
                .map(lost)
                .collect();
            return done;
        };
        if self.shared.cancelled.load(Acquire) {
            let failed = self.failed();
            // After a stop before the take, a failure took nothing from it.
            done.lapsed = Some(match failed && (self.shared.broke() || self.entered()) {
                true => self.trouble(),
                false if self.missed() => "nothing was recorded, as the input never came in".into(),
                false => String::new(),
            });
            let left = owners.into_iter().zip(written);
            done.errors = left.filter_map(|((_, t), w)| Some((t, w.err()?))).collect();
            return done;
        }
        // What could not be deleted is told.
        let all = owners.into_iter().zip(written);
        let all = all.filter(|((_, track), w)| w.is_err() || !unwanted.contains(track));
        let mut sides = all.collect::<Vec<_>>().into_iter().peekable();
        let mut written = Vec::new();
        while let Some((owner, file)) = sides.next() {
            let mut files = vec![file];
            while let Some((_, file)) = sides.next_if(|(o, _)| *o == owner) {
                files.push(file);
            }
            written.push((owner.1, together(files)));
        }
        self.shared.bound();
        let mut notices = self.notices();
        if let Some(frames) = self.shared.quiet.get() {
            add(
                &mut notices,
                &format!("all inputs silent for {frames} frames after signal"),
            );
        }
        let clock = self.shared.clock.as_ref();
        if clock.is_some_and(|c| c.lead().is_none()) {
            add(&mut notices, "latency not measured");
        }
        // What set the end of the take also places it.
        let ended = *self.shared.ended();
        let last = clock.and_then(|c| c.warp());
        // Unless the devices turned out to disagree too much.
        let odd = last.is_some_and(|w| !w.plausible());
        let fit = ended.filter(|_| !odd).map(|e| e.warp).or(last);
        let lead = self.shared.lead();
        let warp = fit.filter(|w| self.shared.drifts(w, frames));
        let mut fixed = None;
        if let Some(warp) = warp.filter(|w| self.shared.corrects(w, frames)) {
            fixed = correct(&written, warp, self.shared.reserved());
        }
        if clock.is_some_and(|c| c.unmeasured()) {
            add(&mut notices, "clock drift not measured");
        }
        // Whether a gap moved it is told from the runs that place it now.
        let still = ended.is_none_or(|e| clock.is_some_and(|c| c.still(&e)));
        let timed = still && clock.is_none_or(|c| c.unbroken());
        // Clocks that disagree this much tell no time.
        let timed = timed && fit.is_none_or(|w| w.plausible());
        let fixed = fixed.unwrap_or_else(|| written.iter().map(|_| None).collect());
        for ((track, files), fixes) in written.into_iter().zip(fixed) {
            let take = files.and_then(|raws| {
                let (paths, open) = raws.into_iter().unzip::<_, _, Vec<_>, Vec<_>>();
                let kept = paths.iter().map(|p| p.display().to_string());
                let kept = kept.collect::<Vec<_>>().join(" and ");
                let mut paths = paths.into_iter();
                let mut take = TrackTake {
                    track,
                    path: paths.next().ok_or("no recording")?,
                    right: paths.next(),
                    original: None,
                    warp: None,
                    start: self.start,
                    lead,
                    span: self.shared.needed(),
                    rate: self.rate,
                    passes: self.shared.passes,
                    partial: false,
                    cause: String::new(),
                    kept: 0,
                    notices: notices.clone(),
                };
                // Once measured, drift tells better when capture began.
                let begun = fit.map_or(take.lead, |w| w.begun());
                let mut times = open.into_iter().map(|f| (f, begun)).collect::<Vec<_>>();
                let mut total = frames;
                if let Some(warp) = warp {
                    // Two devices always drift a little. Once corrected, that
                    // is no news.
                    if let Some(fixes) = fixes {
                        take.warp = Some(warp);
                        for (side, ((path, file), length)) in fixes.into_iter().enumerate() {
                            if side == 0 {
                                take.original = Some(std::mem::replace(&mut take.path, path));
                            } else {
                                take.right = Some(path);
                            }
                            (take.lead, total) = (warp.lead, length);
                            times.push((file, take.lead));
                        }
                    } else if warp.plausible() {
                        let slip = warp.slip(frames) * 1000. / f64::from(self.rate);
                        let note = format!("{slip:.1} ms of clock drift not corrected");
                        add(&mut take.notices, &note);
                    } else {
                        add(
                            &mut take.notices,
                            "input and output ran at different speeds, check the sample rate of both devices",
                        );
                    }
                }
                // Trouble after the end took nothing from the take.
                let held = i128::from(total) - i128::from(take.lead);
                let open = take.span == u64::MAX;
                // Playback may have stopped without a word.
                let goal = clock.map_or(take.span, |c| take.span.min(c.asked()));
                let short = held < i128::from(goal);
                let cut = clock.is_some_and(|c| c.cut(self.shared.planned()));
                // The pause that follows a failure is no end that was wanted.
                let planned = self.shared.planned();
                let whole = held >= i128::from(planned)
                    && take.span >= planned
                    && clock.is_none_or(|c| c.given(planned));
                let broke = self.shared.broke() && !whole;
                let cause = if self.failed() && (short || cut || broke) {
                    Some(self.shared.why())
                } else if short && self.reached_out() {
                    // It ended itself, but must hold all that was heard.
                    Some("the timing of the devices changed near its end".into())
                } else if short {
                    // Nobody waits forever for the last of the input. Without
                    // a clock it is simply over.
                    clock.map(|_| "the last of the input never came in".into())
                } else if open {
                    // It never told where it stopped. The output is always
                    // asked for sound before that can be heard, so with more
                    // than that captured it had fallen silent.
                    let silent = held > i128::from(goal);
                    let silent = clock.filter(|_| silent);
                    silent.map(|_| "playback stopped before its end".into())
                } else {
                    let given = clock.is_none_or(|c| c.given(take.span));
                    (!given).then(|| "playback stopped before its end".into())
                };
                // From here on only the take itself counts.
                let before = self.shared.rolls().0;
                // The end alone does not tell that its beginning is there.
                let late = i128::from(take.lead) + i128::from(before) < 0;
                let late = late.then(|| "the input began too late".to_owned());
                let causes = late.into_iter().chain(cause).collect::<Vec<_>>();
                take.partial = !causes.is_empty();
                take.cause = causes.join(" and ");
                if take.span != u64::MAX {
                    take.span = take.span.saturating_add_signed(-before);
                }
                take.lead = take.lead.saturating_add(before);
                if let Some(warp) = &mut take.warp {
                    warp.origin += before as f64 * warp.step;
                }
                take.kept = take.held(total);
                if take.kept == 0 {
                    let told = "recording ended before playback was heard".into();
                    let told = because(told, &take.cause);
                    return Err(format!("{told}. Audio kept at {kept}"));
                }
                let code = self.shared.code.get().copied().unwrap_or_default();
                for (file, lead) in times.iter().filter(|_| timed) {
                    let first = first_frame(take.start, before, *lead);
                    let Some(first) = first.and_then(|f| code.stamp(f, self.rate)) else {
                        continue;
                    };
                    let file = file.as_ref().ok_or_else(|| "no access".into());
                    if let Err(e) = file.and_then(|f| brotools_engine::stamp(f, first)) {
                        add(&mut take.notices, &format!("capture time not written: {e}"));
                    }
                }
                if retain_ids && !take.partial && take.warp.is_none() && take.original.is_none()
                    && take.lead==0 && take.kept==total && take.passes.is_none()
                    && times.iter().all(|(f,_)|f.is_some()) {
                    let paths=std::iter::once(&take.path).chain(&take.right);
                    let files=paths.zip(times).map(|(p,(f,_))|brotools_engine::NewFile::made(p.clone(),f)).collect();
                    done.originals.insert(track,files);
                }
                Ok(take)
            });
            match take {
                Ok(take) => done.takes.push(take),
                Err(e) => done.errors.push((track, e)),
            }
        }
        done
    }
}
/// The name of a recording without the mark of its left side.
pub fn both_sides(name: &str) -> String {
    match name.rsplit_once(".L") {
        // What follows tells one copy from another.
        Some((name, rest)) if rest.is_empty() || rest.starts_with(' ') => format!("{name}{rest}"),
        _ => name.into(),
    }
}
/// The files of a track, or why it has no take. One side alone is none.
fn together(files: Written) -> std::result::Result<Vec<Kept>, String> {
    let count = files.len();
    let mut good = Vec::new();
    let mut bad = Vec::new();
    for file in files {
        match file {
            Ok(file) => good.push(file),
            Err(e) => bad.push(e),
        }
    }
    if good.len() == count {
        return Ok(good);
    }
    let rest = good.iter();
    bad.extend(rest.map(|(path, _)| format!("Its other side is kept at {}", path.display())));
    Err(bad.join(". "))
}
/// Timeline frame of a file's first sample, `lead` frames ahead of the start.
/// One before the timeline is not told.
fn first_frame(start: u64, before: i64, lead: i64) -> Option<u64> {
    u64::try_from(i128::from(start) - i128::from(before) - i128::from(lead)).ok()
}
fn add(notices: &mut String, note: &str) {
    if !notices.is_empty() {
        notices.push_str(" · ");
    }
    notices.push_str(note);
}
/// Corrected copies beside the originals. All or none, so tracks stay aligned.
/// A track that has no take gets none.
fn correct(written: &[Take], warp: retime::Warp, reserved: &Reserved) -> Option<Vec<Fixes>> {
    let one = |raw: &PathBuf| -> Result<(tempfile::NamedTempFile, u64)> {
        let folder = raw.parent().ok_or("no take directory")?;
        let container = Container::of(raw).unwrap_or_default();
        let temp = tempfile::Builder::new()
            .prefix(".brotools-timing-")
            .suffix(&format!(".{}", container.ending()))
            .tempfile_in(folder)?;
        let length = retime::retime(raw, temp.as_file(), container, warp)?;
        Ok((temp, length))
    };
    let good = written.iter().filter_map(|(_, files)| files.as_ref().ok());
    let raws = good.flatten().map(|(raw, _)| raw);
    let raws = raws.collect::<Vec<_>>();
    let mut copies = Vec::with_capacity(raws.len());
    let workers = thread::available_parallelism().map_or(1, |n| n.get());
    for group in raws.chunks(workers) {
        thread::scope(|scope| {
            let jobs = group.iter().map(|raw| scope.spawn(|| one(raw).ok()));
            let jobs = jobs.collect::<Vec<_>>();
            copies.extend(jobs.into_iter().map(|job| job.join().ok().flatten()));
        });
    }
    let copies = copies.into_iter().collect::<Option<Vec<_>>>()?;
    let mut copies = copies.into_iter();
    let mut name = |raw: &PathBuf| {
        let (temp, length) = copies.next()?;
        let stem = raw.file_stem().unwrap_or_default().to_string_lossy();
        let ending = raw.extension().unwrap_or_default().to_string_lossy();
        let target = raw.with_file_name(format!("{stem} in time.{ending}"));
        Some((settle(temp, &target, reserved), length))
    };
    let mut fixes = |(_, files): &Take| {
        let files = files.as_ref().ok()?;
        files.iter().map(|(raw, _)| name(raw)).collect()
    };
    Some(written.iter().map(&mut fixes).collect())
}
impl Drop for Multitrack {
    fn drop(&mut self) {
        self.close();
    }
}

fn input<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: Capture,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let errors = capture.shared.clone();
    Ok(device.build_input_stream(
        config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let now = Instant::now();
            let time = info.timestamp();
            capture.push(data, now, time.callback.duration_since(time.capture));
        },
        move |error| errors.fault(error.kind()),
        None,
    )?)
}

#[cfg(test)]
#[path = "multitrack_tests.rs"]
pub(crate) mod tests;
