//! Audio for files at the pace of a device, which plays it meanwhile. The callback renders
//! what it plays anyway and copies it into a ring, and whoever writes the files empties it.
use super::{render::Watch, routing::TILE, *};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    ops::Range,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::*},
    time::{Duration, Instant},
};

/// Seconds that the ring holds, if that is no more than so many samples.
const SECONDS: usize = 4;
const SAMPLES: usize = 1 << 24;
/// Plug-ins of others cannot run ahead of the clock. They get so many seconds to settle.
const LEAD: u64 = 10;
/// They and the device have this long to be there.
const PATIENCE: Duration = Duration::from_secs(20);

/// A player that goes through a range as files need it, tile by tile.
pub(super) struct Print {
    pub player: Player,
    /// Where it is, from when to when it counts, and how far it trails the session.
    at: u64,
    start: u64,
    end: u64,
    late: u64,
    processed: bool,
}
/// Frames that were played: the first of them in the session, how many, and whether they
/// are in the range.
pub(super) type Tile = (u64, usize, bool);
impl Print {
    pub fn new(mut player: Player, range: &Range<u64>) -> Result<Self> {
        (player.monitor, player.keys) = (None, None);
        player.repeat = None;
        // A file waits for the disk.
        player.head = None;
        let processed = player.processed();
        // Tails and envelopes depend on everything before the range, and the output trails
        // the timeline by the plug-in latency.
        let late = match processed {
            true => player.latency() as u64 - player.early,
            false => 0,
        };
        let moved = |at: u64| at.checked_add(late).ok_or("this lies too far out");
        let (start, end) = (moved(range.start)?, moved(range.end)?);
        let at = if processed { 0 } else { start };
        player.seek(at);
        if !processed {
            player.play();
        }
        Ok(Self {
            player,
            at,
            start,
            end,
            late,
            processed,
        })
    }
    /// Begins here instead, as far as that is ahead of the range.
    fn begin_at(&mut self, at: u64) {
        if self.processed {
            self.at = at.min(self.player.end);
            self.player.seek(self.at);
        }
    }
    /// The next frames, or none at the end.
    pub fn next(&mut self, out: &mut [Frame]) -> Option<Tile> {
        if self.at >= self.end {
            return None;
        }
        let at = self.at;
        let counts = at >= self.start;
        let to = if counts { self.end } else { self.start };
        let most = if self.processed { TILE } else { out.len() };
        let len = (to - at).min(most.min(out.len()) as u64) as usize;
        if self.processed {
            self.player.step(&mut out[..len]);
            self.at += len as u64;
        } else {
            self.player.render(&mut out[..len]);
            self.at = self.player.pos;
        }
        let len = (self.at - at) as usize;
        (len > 0).then(|| (at.saturating_sub(self.late), len, counts))
    }
    /// Whether all that rings on is in it.
    pub fn over(&self) -> Result<()> {
        match self.processed {
            true => self.player.rung_out(),
            false => Ok(()),
        }
    }
}

/// What went wrong for good, so that there can be no file.
#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
enum Lost {
    Nothing,
    Disk,
    Plugin,
    Room,
}
/// What everybody knows of a pass, on any thread.
#[derive(Default)]
pub struct Pace {
    stop: AtomicBool,
    ended: AtomicBool,
    lost: AtomicU8,
    /// Frames that were handed on so far.
    done: AtomicU64,
    /// How often the device did not get its audio in time, and after how many frames first.
    skips: AtomicU64,
    first: AtomicU64,
}
impl Pace {
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
    /// The device had a gap. What goes into the files has none.
    pub fn skip(&self, count: u64) {
        let now = self.done.load(Relaxed);
        if self.skips.fetch_add(count, Relaxed) == 0 {
            self.first.store(now, Relaxed);
        }
    }
    /// How often that happened, and after how many frames for the first time.
    pub fn skipped(&self) -> Option<(u64, u64)> {
        let count = self.skips.load(Relaxed);
        (count > 0).then(|| (count, self.first.load(Relaxed)))
    }
    fn lose(&self, what: Lost) {
        let none = Lost::Nothing as u8;
        let _ = self
            .lost
            .compare_exchange(none, what as u8, Relaxed, Relaxed);
        self.stop();
    }
    fn fault(&self) -> Result<()> {
        let lost = self.lost.load(Relaxed);
        for (what, why) in [
            (Lost::Disk, "the disk was too slow"),
            (Lost::Plugin, "a plug-in did not answer in time"),
            (Lost::Room, "the files could not be written in time"),
        ] {
            if lost == what as u8 {
                return Err(format!("{why}, so there is no file. Try it again or offline").into());
            }
        }
        Ok(())
    }
}
/// What plays into an output beside the master.
struct Side {
    output: usize,
    place: (u16, bool),
    audio: Vec<Frame>,
}
/// The callback's end. It takes no memory, frees none and never waits.
pub struct Printing {
    print: Print,
    tile: Box<[Frame; TILE]>,
    /// How much of the tile is there, how much was played, and whether it counts.
    have: usize,
    used: usize,
    counts: bool,
    master: Vec<Frame>,
    sides: Vec<Side>,
    froms: Vec<Option<usize>>,
    /// The frames of this block that go into the files.
    fresh: Range<usize>,
    over: bool,
    to: Producer<f32>,
    pace: Arc<Pace>,
}
/// Has a pass played, which then goes on by itself.
pub type Start<'a> = &'a dyn Fn(Printing) -> Result<()>;

impl Printing {
    /// For blocks of up to `most` frames.
    fn new(
        player: Player,
        range: &Range<u64>,
        froms: &[Option<usize>],
        most: usize,
    ) -> Result<(Self, Consumer<f32>)> {
        let width = 2 * froms.len();
        let room = (SECONDS * player.rate as usize * width).min(SAMPLES.max(width * most * 4));
        let (to, from) = RingBuffer::new(room / width * width);
        let print = Print::new(player, range)?;
        let sides = print.player.placed().map(|(output, place, _)| Side {
            output,
            place,
            audio: vec![[0.; 2]; most],
        });
        let sides = sides.collect();
        let pass = Self {
            print,
            tile: Box::new([[0.; 2]; TILE]),
            have: 0,
            used: 0,
            counts: false,
            master: vec![[0.; 2]; most],
            sides,
            froms: froms.to_vec(),
            fresh: 0..0,
            over: false,
            to,
            pace: Arc::default(),
        };
        Ok((pass, from))
    }
    pub fn pace(&self) -> Arc<Pace> {
        self.pace.clone()
    }
    pub fn rate(&self) -> u32 {
        self.print.player.rate
    }
    /// The device had a gap.
    pub fn skip(&self, count: u64) {
        self.pace.skip(count);
    }
    /// Nothing more comes of it.
    pub fn is_over(&self) -> bool {
        self.pace.ended.load(Relaxed)
    }
    /// Goes on by so many frames. They are silent ahead of the range and behind it.
    pub fn fill(&mut self, count: usize) {
        let count = count.min(self.master.len());
        self.master[..count].fill([0.; 2]);
        for side in &mut self.sides {
            side.audio[..count].fill([0.; 2]);
        }
        self.fresh = 0..0;
        let mut at = 0;
        while at < count && !self.over {
            if self.pace.stop.load(Relaxed) {
                self.over = true;
                break;
            }
            if self.used == self.have {
                let Some((_, len, counts)) = self.print.next(&mut self.tile[..]) else {
                    self.over = true;
                    break;
                };
                (self.have, self.used, self.counts) = (len, 0, counts);
                if self.print.player.take_gaps() > 0 {
                    self.pace.lose(Lost::Disk);
                }
            }
            let n = (self.have - self.used).min(count - at);
            let from = self.used..self.used + n;
            self.used += n;
            if self.counts {
                self.master[at..at + n].copy_from_slice(&self.tile[from.clone()]);
                let played = self.print.player.placed();
                for (side, (.., audio)) in self.sides.iter_mut().zip(played) {
                    side.audio[at..at + n].copy_from_slice(&audio[from.clone()]);
                }
                if self.fresh.is_empty() {
                    self.fresh.start = at;
                }
                self.fresh.end = at + n;
            }
            at += n;
        }
    }
    /// The master of the last block.
    pub fn master(&self) -> &[Frame] {
        &self.master
    }
    /// What goes to outputs of the device beside that, and where.
    pub fn placed(&self) -> impl Iterator<Item = ((u16, bool), &[Frame])> {
        // What is only noted for a file is not heard by itself.
        let heard = |s: &&Side| !(MOST_OUTPUTS..surround::PAIRS).contains(&s.output);
        let all = self.sides.iter().filter(heard);
        all.map(|s| (s.place, &*s.audio))
    }
    /// Live inputs are heard in this output as well.
    pub fn add(&mut self, output: usize, frames: &[Frame]) {
        let own = self.sides.iter_mut().filter(|s| s.output == output);
        for (x, more) in own.flat_map(|s| s.audio.iter_mut().zip(frames)) {
            *x = [x[0] + more[0], x[1] + more[1]];
        }
    }
    /// Hands the block on, with the master as it was heard in the end.
    pub fn keep(&mut self, master: &[Frame]) {
        let count = self.fresh.len();
        if self
            .print
            .player
            .graph
            .as_ref()
            .is_some_and(|g| g.fault().is_some())
        {
            self.pace.lose(Lost::Plugin);
        }
        if count > 0 {
            let (froms, sides, fresh) = (&self.froms, &self.sides, self.fresh.clone());
            let all = fresh.flat_map(|n| {
                froms.iter().flat_map(move |from| match from {
                    None => master[n],
                    Some(i) => {
                        let own = sides.iter().find(|s| s.output == *i);
                        own.map_or([0.; 2], |s| s.audio[n])
                    }
                })
            });
            match self.to.write_chunk_uninit(2 * count * froms.len()) {
                Ok(room) => _ = room.fill_from_iter(all),
                Err(_) => self.pace.lose(Lost::Room),
            }
            self.pace.done.fetch_add(count as u64, Relaxed);
        }
        if self.over {
            self.pace.ended.store(true, Release);
        }
    }
}
/// Ends the pass with whoever writes its files.
struct Ends(Arc<Pace>);
impl Drop for Ends {
    fn drop(&mut self) {
        self.0.stop();
    }
}
/// Looks again until all plug-ins of others are open. One that stays away is named later.
pub(super) fn once_open<T>(watch: &Watch, look: impl Fn() -> (T, bool)) -> Result<T> {
    let begun = Instant::now();
    loop {
        let (all, opens) = look();
        if !opens || begun.elapsed() > PATIENCE {
            return Ok(all);
        }
        watch.go_on()?;
        std::thread::sleep(Duration::from_millis(20));
    }
}
/// Plays this at the pace of a device, and hands on every frame of the range as it was in
/// each of `froms`, one after the other.
pub(super) fn at_pace(
    player: Player,
    range: &Range<u64>,
    froms: &[Option<usize>],
    start: Start,
    watch: &Watch,
    mut take: impl FnMut(usize, f32) -> Result<()>,
) -> Result<()> {
    let fault = |p: &Player| p.graph.as_ref().and_then(|g| g.fault().map(str::to_owned));
    let (mut pass, mut from) = Printing::new(player, range, froms, MOST_BLOCK)?;
    let begun = Instant::now();
    while !pass.print.player.ready() {
        watch.go_on()?;
        if begun.elapsed() > PATIENCE {
            return Err("a plug-in does not get ready".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if let Some(why) = fault(&pass.print.player) {
        return Err(why.into());
    }
    let outside = pass.print.player.graph.as_ref();
    if outside.is_some_and(|g| g.keeps_pace()) {
        let lead = LEAD * u64::from(pass.rate());
        pass.print.begin_at(range.start.saturating_sub(lead));
    } else {
        // All others can settle at once.
        while pass.print.at < pass.print.start && pass.print.next(&mut pass.tile[..]).is_some() {
            watch.go_on()?;
        }
    }
    pass.print.player.stream()?;
    let pace = pass.pace();
    let _ends = Ends(pace.clone());
    start(pass)?;
    let width = 2 * froms.len();
    let total = (range.end - range.start).saturating_mul(width as u64);
    let (mut got, mut last) = (0u64, Instant::now());
    while got < total {
        watch.go_on()?;
        pace.fault()?;
        let ended = pace.ended.load(Acquire) || from.is_abandoned();
        let count = from.slots() / width * width;
        if count > 0 {
            for (n, x) in from.read_chunk(count)?.into_iter().enumerate() {
                take(n / 2 % froms.len(), x)?;
            }
            (got, last) = (got + count as u64, Instant::now());
            watch.reach(got as f32 / total as f32 * SHARE)?;
        } else if ended || last.elapsed() > PATIENCE {
            pace.fault()?;
            return Err("the audio device has stopped, so there is no file".into());
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    pace.fault()
}
/// Frames a device asks for at once at most.
const MOST_BLOCK: usize = 8192;
/// How much of a bounce it is until all has been played.
pub(super) const SHARE: f32 = 0.95;
