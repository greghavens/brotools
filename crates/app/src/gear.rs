//! Equipment outside that stands in inserts. What an insert sends leaves with the block that
//! plays, and what comes back arrives some blocks later. How much later is told by both
//! streams, by when their frames are heard and were captured.
use super::*;
use brotools_engine::{
    HardwarePath,
    plugins::{Absent, Host, Hosted, Outside, Place},
};
use overdub::{CHUNK, MonitorOut};
use std::sync::{
    Mutex,
    atomic::{AtomicI64, AtomicU8, AtomicU32, AtomicUsize},
};

/// More channels than this are left to the other outputs.
const MOST: usize = 128;
/// Not known yet.
const NONE: i64 = i64::MIN;
/// So many blocks tell when a stream began, and so many more that nothing moved meanwhile.
const SURE: i64 = 32;
const STEADY: u32 = 8;
/// Frames by which a second measurement may differ and mean the same.
const ALIKE: i64 = 2;

/// Who gets what comes back on a channel. All of them send.
#[derive(Clone, Copy, PartialEq)]
pub enum Whom {
    Nobody,
    /// The track is heard from its recordings.
    Player,
    /// Its input is heard instead.
    Voice,
    /// A bus, which changes over between both by itself.
    Both,
}
const WHOM: [Whom; 4] = [Whom::Nobody, Whom::Player, Whom::Voice, Whom::Both];

/// A chunk of one channel, both ways.
struct Channel {
    /// As the window has it, and as this chunk has it.
    whom: [AtomicU8; 2],
    send: [AtomicU32; CHUNK],
    back: [AtomicU32; CHUNK],
}
impl Channel {
    fn new() -> Self {
        let zeros = || std::array::from_fn(|_| AtomicU32::new(0));
        Self {
            whom: Default::default(),
            send: zeros(),
            back: zeros(),
        }
    }
    fn whom(&self, n: usize) -> Whom {
        WHOM[usize::from(self.whom[n].load(Relaxed)) % 4]
    }
    fn add(&self, n: usize, x: f32) {
        let now = f32::from_bits(self.send[n].load(Relaxed)) + x;
        self.send[n].store(now.to_bits(), Relaxed);
    }
}
struct Shared {
    id: u64,
    base: Instant,
    rate: AtomicU32,
    /// Channels of the open input.
    ins: AtomicUsize,
    channels: Box<[Channel]>,
    /// Frames from one that is sent to what comes back of it.
    trip: AtomicI64,
    /// When the first frame of the input was captured, and by which way it comes.
    heard: AtomicI64,
    way: AtomicU64,
    /// Counts the chunks.
    turn: AtomicU64,
    /// The input is there in this chunk.
    flows: AtomicBool,
    /// Live inputs are rendered now, or what only fades out.
    voice: AtomicBool,
    past: AtomicBool,
    /// The same ones are handed out again, so that strips that stay go on.
    made: Mutex<Vec<(HardwarePath, usize, Hosted)>>,
}
/// Belongs to one open output.
#[derive(Clone)]
pub struct Gear(Arc<Shared>);
impl Gear {
    pub fn new(channels: usize) -> Self {
        static ALL: AtomicU64 = AtomicU64::new(1);
        let channels = (0..channels.min(MOST)).map(|_| Channel::new());
        Self(Arc::new(Shared {
            id: ALL.fetch_add(1, Relaxed),
            base: Instant::now(),
            rate: AtomicU32::new(0),
            ins: AtomicUsize::new(0),
            channels: channels.collect(),
            trip: AtomicI64::new(NONE),
            heard: AtomicI64::new(NONE),
            way: AtomicU64::new(u64::MAX),
            turn: AtomicU64::new(0),
            flows: AtomicBool::new(false),
            voice: AtomicBool::new(false),
            past: AtomicBool::new(false),
            made: Mutex::default(),
        }))
    }
    /// An input opens beside it.
    pub fn open(&self, rate: u32, channels: usize) {
        let own = &self.0;
        own.rate.store(rate, Relaxed);
        own.ins.store(channels, Relaxed);
        own.heard.store(NONE, Relaxed);
        own.trip.store(NONE, Relaxed);
    }
    /// Who gets each channel from now on. Others are left alone.
    pub fn assign(&self, whom: impl Fn(u16) -> Whom) {
        for (n, channel) in (0..).zip(&self.0.channels) {
            let now = whom(n) as u8;
            channel.whom[0].store(now, Relaxed);
        }
    }
    fn is_used(&self, n: usize) -> bool {
        self.0.channels.iter().any(|c| c.whom(n) != Whom::Nobody)
    }
    /// Another one means that players were made for another delay. Nothing for a session
    /// without such inserts.
    pub fn stamp(&self) -> u32 {
        let own = &self.0;
        let (trip, ins) = (own.trip.load(Relaxed), own.ins.load(Relaxed));
        let all = [own.id as u32, trip as u32, ins as u32];
        match self.is_used(0) {
            true => all
                .iter()
                .fold(1, |sum: u32, n| sum.wrapping_mul(0x0100_0193) ^ n),
            false => 0,
        }
    }
    /// The round trip in frames, once it is known.
    pub fn trip(&self) -> Option<usize> {
        usize::try_from(self.0.trip.load(Relaxed)).ok()
    }
    /// Whether the open interface has all channels of this path, as far as it is known.
    pub fn reaches(&self, path: &HardwarePath) -> bool {
        let ins = match self.0.ins.load(Relaxed) {
            0 => usize::MAX,
            own => own,
        };
        usize::from(path.last()) < self.0.channels.len().min(ins)
    }
    /// What plays an insert that leads to this path.
    pub fn host(&self, path: &HardwarePath, place: &Place) -> Hosted {
        let why = |what: &str| format!("{} on {} {what}", path.name, place.track);
        if !self.reaches(path) {
            return Absent::hosted(why("is inactive, as the interface lacks its channels"));
        }
        let Some(trip) = self.trip() else {
            return Silent::hosted(why("waits for the interface"));
        };
        let mut made = self.0.made.lock().unwrap_or_else(|e| e.into_inner());
        let fits = |m: &&(HardwarePath, usize, Hosted)| m.0 == *path && m.1 == trip;
        if let Some(own) = made.iter().find(fits) {
            return own.2.clone();
        }
        made.retain(|m| m.1 == trip && Arc::strong_count(&m.2.0) > 1);
        let own = Hosted(Arc::new(Way {
            gear: self.clone(),
            path: path.clone(),
            trip,
            late: trip + path.late(place.rate),
            why: why("was not heard all the time, as the interface fell behind"),
        }));
        made.push((path.clone(), trip, own.clone()));
        own
    }

    // All below is for the callbacks.

    /// The next chunk begins, with what came in meanwhile, and how many channels that has.
    pub fn begin(&self, count: usize, heard: Option<(&[f32], usize)>, voice: bool) {
        let own = &self.0;
        own.turn.fetch_add(1, Relaxed);
        let known = own.trip.load(Relaxed) != NONE;
        own.flows.store(heard.is_some() && known, Relaxed);
        for (n, channel) in own.channels.iter().enumerate() {
            let whom = match channel.whom(0) {
                // Nobody is there to hear it for.
                Whom::Voice if !voice => Whom::Player,
                whom => whom,
            };
            channel.whom[1].store(whom as u8, Relaxed);
            if whom == Whom::Nobody {
                continue;
            }
            channel.send[..count]
                .iter()
                .for_each(|x| x.store(0, Relaxed));
            let input = heard.filter(|h| n < h.1);
            for (k, x) in channel.back[..count].iter().enumerate() {
                let own = input.map_or(0., |(all, width)| all[k * width + n]);
                x.store(own.to_bits(), Relaxed);
            }
        }
    }
    /// What is rendered from here on.
    pub fn turn_to(&self, voice: bool, past: bool) {
        self.0.voice.store(voice, Relaxed);
        self.0.past.store(past, Relaxed);
    }
    pub fn sends(&self) -> bool {
        self.is_used(1)
    }
    /// Adds what was sent in this chunk to all channels of the output.
    pub fn add_to(&self, wide: &mut [f32], width: usize) {
        for (n, channel) in self.0.channels.iter().enumerate() {
            if channel.whom(1) == Whom::Nobody {
                continue;
            }
            let own = wide.iter_mut().skip(n).step_by(width);
            for (x, sent) in own.zip(&channel.send) {
                *x += f32::from_bits(sent.load(Relaxed));
            }
        }
    }
    fn nanos(&self, at: Instant) -> i64 {
        at.saturating_duration_since(self.0.base).as_nanos() as i64
    }
}
/// When the first frame of a stream passed, by many blocks.
#[derive(Default)]
struct Pace {
    rate: u32,
    count: i64,
    first: i64,
    sum: i64,
}
impl Pace {
    /// This frame passes `at`. Returns the time of the first one once, when that is sure.
    fn add(&mut self, frame: u64, at: i64, rate: u32) -> Option<i64> {
        if self.rate != rate {
            *self = Self {
                rate,
                ..Self::default()
            };
        }
        if rate == 0 || self.count == SURE {
            return None;
        }
        let gone = u128::from(frame) * 1_000_000_000 / u128::from(rate);
        let zero = at - gone as i64;
        if self.count == 0 {
            self.first = zero;
        }
        self.sum += zero - self.first;
        self.count += 1;
        (self.count == SURE).then_some(self.first + self.sum / SURE)
    }
}
/// The side of the input callback.
pub struct Hearing {
    gear: Gear,
    way: u64,
    pace: Pace,
    gone: u64,
}
impl Hearing {
    pub fn new(gear: Gear, way: u64) -> Self {
        Self {
            gear,
            way,
            pace: Pace::default(),
            gone: 0,
        }
    }
    /// Something is lost here, so that all has to be measured again.
    pub fn slip(&mut self) {
        self.pace = Pace::default();
        self.gear.0.heard.store(NONE, Relaxed);
    }
    /// A block whose first frame was captured `late` before `now`, and how much of it there
    /// was room for.
    pub fn block(&mut self, now: Instant, late: Duration, count: usize, taken: usize) {
        let own = &self.gear.0;
        let at = self.gear.nanos(now) - late.as_nanos() as i64;
        if let Some(zero) = self.pace.add(self.gone, at, own.rate.load(Relaxed)) {
            own.heard.store(zero, Relaxed);
            own.way.store(self.way, Release);
        }
        self.gone += taken as u64;
        if taken < count {
            self.slip();
        }
    }
}
/// The side of the output callback.
pub struct Playing {
    pub gear: Gear,
    pace: Pace,
    zero: Option<i64>,
    gone: u64,
    way: u64,
    steady: (i64, u32),
}
impl Playing {
    pub fn new(gear: Gear) -> Self {
        Self {
            gear,
            pace: Pace::default(),
            zero: None,
            gone: 0,
            way: u64::MAX,
            steady: (NONE, 0),
        }
    }
    pub fn slip(&mut self) {
        (self.pace, self.zero) = (Pace::default(), None);
    }
    /// A block that is heard `late` after `now`, and what it takes from the input.
    pub fn block(&mut self, now: Instant, late: Duration, count: usize, from: Option<&MonitorOut>) {
        let own = &self.gear.0;
        let rate = own.rate.load(Relaxed);
        let at = self.gear.nanos(now) + late.as_nanos() as i64;
        self.zero = self.pace.add(self.gone, at, rate).or(self.zero);
        let gone = self.gone as i64;
        self.gone += count as u64;
        let Some(from) = from.filter(|f| f.flows()) else {
            return;
        };
        if self.way != from.way {
            self.way = from.way;
            own.trip.store(NONE, Relaxed);
        }
        let heard = match own.way.load(Acquire) == self.way {
            true => own.heard.load(Relaxed),
            false => NONE,
        };
        let Some(zero) = self.zero.filter(|_| heard != NONE) else {
            return;
        };
        let apart = (zero - heard) as i128 * i128::from(rate);
        let apart = (apart + 500_000_000).div_euclid(1_000_000_000) as i64;
        let trip = (apart + gone - from.gone as i64).clamp(0, i64::from(rate));
        self.steady = match self.steady {
            (old, n) if old == trip => (old, n + 1),
            _ => (trip, 0),
        };
        let old = own.trip.load(Relaxed);
        if self.steady.1 >= STEADY && (old == NONE || (old - trip).abs() > ALIKE) {
            own.trip.store(trip, Relaxed);
        }
    }
}

/// The same where no interface may be open yet.
pub fn host(gear: Option<&Gear>, path: &HardwarePath, place: &Place) -> Hosted {
    match gear {
        Some(gear) => gear.host(path, place),
        None => Silent::hosted(format!(
            "{} on {} waits for the interface",
            path.name, place.track
        )),
    }
}
/// In place of one that is not there yet. Dry audio could be heard as if it had passed.
struct Silent(String);
impl Silent {
    fn hosted(why: String) -> Hosted {
        Hosted(Arc::new(Self(why)))
    }
}
impl Host for Silent {
    fn latency(&self) -> usize {
        0
    }
    fn start(&self, _: u32) -> Box<dyn Outside> {
        Box::new(Self(self.0.clone()))
    }
    fn opens(&self) -> bool {
        true
    }
}
impl Outside for Silent {
    fn run(&mut self, audio: &mut [[f32; 2]]) {
        audio.fill([0.; 2]);
    }
    fn reset(&mut self) {}
    fn failed(&self) -> Option<String> {
        Some(self.0.clone())
    }
    fn fault(&self) -> Option<&str> {
        Some(&self.0)
    }
}
struct Way {
    gear: Gear,
    path: HardwarePath,
    trip: usize,
    late: usize,
    why: String,
}
impl Host for Way {
    fn latency(&self) -> usize {
        self.late
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        Box::new(Link {
            gear: self.gear.clone(),
            places: [self.path.first, self.path.last()].map(usize::from),
            trip: self.trip as i64,
            late: self.late,
            quiet: self.late,
            level: 0.,
            step: 1. / (rate as f32 * 0.005).max(1.),
            turn: 0,
            at: 0,
            rests: false,
            lost: false,
            why: self.why.clone(),
        })
    }
}
struct Link {
    gear: Gear,
    places: [usize; 2],
    trip: i64,
    late: usize,
    /// For so many frames nothing can have come back.
    quiet: usize,
    level: f32,
    step: f32,
    turn: u64,
    /// The place of the next frame in its chunk.
    at: usize,
    rests: bool,
    lost: bool,
    why: String,
}
impl Outside for Link {
    fn run(&mut self, audio: &mut [[f32; 2]]) {
        if self.rests {
            return audio.fill([0.; 2]);
        }
        let own = &*self.gear.0;
        let turn = own.turn.load(Relaxed);
        if self.turn != turn {
            (self.turn, self.at) = (turn, 0);
        }
        let [left, right] = self.places.map(|n| &own.channels[n]);
        let whom = left.whom(1);
        let flows = own.flows.load(Relaxed) && whom != Whom::Nobody;
        let flows = flows && own.trip.load(Relaxed) == self.trip;
        let flows = flows && self.at + audio.len() <= CHUNK;
        if !flows {
            self.lost = true;
            return audio.fill([0.; 2]);
        }
        let gets = whom == Whom::Both || (whom == Whom::Voice) == own.voice.load(Relaxed);
        let to = if own.past.load(Relaxed) { 0. } else { 1. };
        let mono = self.places[0] == self.places[1];
        for x in audio {
            self.level += (to - self.level).clamp(-self.step, self.step);
            let n = self.at;
            self.at += 1;
            let sent = x.map(|x| if x.is_finite() { x * self.level } else { 0. });
            if mono {
                left.add(n, (sent[0] + sent[1]) / 2.);
            } else {
                left.add(n, sent[0]);
                right.add(n, sent[1]);
            }
            *x = [0.; 2];
            if self.quiet > 0 {
                self.quiet -= 1;
            } else if gets {
                *x = [left, right].map(|c| f32::from_bits(c.back[n].load(Relaxed)));
            }
        }
    }
    fn reset(&mut self) {
        (self.quiet, self.level) = (self.late, 0.);
    }
    fn failed(&self) -> Option<String> {
        self.fault().map(Into::into)
    }
    fn fault(&self) -> Option<&str> {
        self.lost.then_some(&self.why)
    }
    fn keeps_pace(&self) -> bool {
        true
    }
    fn rest(&mut self, on: bool) {
        self.rests = on;
    }
}
