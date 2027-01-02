//! One open output. Players come and go on it, and the inputs heard beside
//! them never stop for that.
pub mod meter;
use super::*;
use brotools_engine::{Printing, Strips};
use overdub::{CHUNK, Clock, MonitorIn, MonitorOut};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{
    AtomicU32,
    Ordering::{Acquire, Release},
    fence,
};

/// Hands things to a callback, and frees what the callback is done with.
pub struct Feed<T> {
    fresh: Producer<T>,
    spent: Consumer<T>,
}
/// The callback's end. It neither waits nor frees memory.
pub struct Slot<T> {
    fresh: Consumer<T>,
    spent: Producer<T>,
}
/// Most things one callback holds at a time, with the next one.
const HELD: usize = 3;
/// Sets of curves that may be on their way. Only the last one counts, and more
/// than this are never made while a device answers.
const CURVES: usize = 32;
/// How many seconds what is heard goes on while plug-ins of what is next start.
const PATIENCE: u64 = 3;
/// Players that may be on an output or on their way to it.
const PLAYERS: usize = 5;
pub fn slot<T>() -> (Feed<T>, Slot<T>) {
    slot_for(2, HELD)
}
fn slot_for<T>(room: usize, held: usize) -> (Feed<T>, Slot<T>) {
    let (sender, fresh) = RingBuffer::new(room);
    let (spent, old) = RingBuffer::new(room + 2 * held);
    let feed = Feed {
        fresh: sender,
        spent: old,
    };
    (feed, Slot { fresh, spent })
}
impl<T> Feed<T> {
    pub fn sweep(&mut self) {
        while self.spent.pop().is_ok() {}
    }
    fn room(&self) -> bool {
        self.fresh.slots() > 0
    }
    pub fn send(&mut self, new: T) -> Result<()> {
        self.sweep();
        let sent = self.fresh.push(new);
        sent.map_err(|_| "the device has stopped answering".into())
    }
}
impl<T> Slot<T> {
    /// Nothing new is taken before all that is held could be given back.
    pub fn next(&mut self) -> Option<T> {
        (self.spent.slots() >= HELD)
            .then(|| self.fresh.pop().ok())
            .flatten()
    }
    pub fn give_back(&mut self, old: T) {
        let _ = self.spent.push(old);
    }
}

/// What everyone knows about an open output.
pub struct Line {
    pub failed: AtomicBool,
    /// Loudest sample of each side.
    peak: [AtomicU32; 2],
    /// Highest part of the available time the audio took, in thousandths.
    load: AtomicU64,
    began: Instant,
    /// When it failed, in nanoseconds since then.
    lost: AtomicU64,
    pub trouble: Trouble,
    /// Counts the beginning and the end of each `Change`, so it is odd during
    /// one.
    changes: AtomicU64,
    /// Changes under way, one within the other. Only the control thread knows.
    nested: AtomicU32,
}
impl Default for Line {
    fn default() -> Self {
        Self {
            failed: AtomicBool::new(false),
            peak: Default::default(),
            load: AtomicU64::new(0),
            began: Instant::now(),
            lost: AtomicU64::new(0),
            trouble: Trouble::default(),
            changes: AtomicU64::new(0),
            nested: AtomicU32::new(0),
        }
    }
}
/// While this lives, blocks keep to the faders and gates they had before, and
/// playback stays where it is. What is set meanwhile reaches playback and
/// inputs with one block, and so do commands and seeks. Make them
/// on the control thread. One within another belongs to that.
pub struct Change(Arc<Line>);
impl Change {
    fn new(line: Arc<Line>) -> Self {
        // Whoever sees anything that is set from here on sees this as well.
        if line.nested.fetch_add(1, Relaxed) == 0 {
            line.changes.fetch_add(1, Relaxed);
            fence(Release);
        }
        Self(line)
    }
}
impl Drop for Change {
    fn drop(&mut self) {
        if self.0.nested.fetch_sub(1, Relaxed) == 1 {
            self.0.changes.fetch_add(1, Release);
        }
    }
}
impl Line {
    /// The callback's end, which never waits. If no change ran into what `read`
    /// did, all of it belongs together. Returns what `settled` goes by.
    fn whole(&self, read: impl FnOnce()) -> Option<u64> {
        let before = self.changes.load(Acquire);
        read();
        (before.is_multiple_of(2) && self.settled(before)).then_some(before)
    }
    /// Whether no change has begun since then, as far as anything that was read
    /// up to now can tell.
    fn settled(&self, then: u64) -> bool {
        fence(Acquire);
        self.changes.load(Relaxed) == then
    }
    /// When the device failed, if it has.
    pub fn lost(&self) -> Option<Instant> {
        let since = || Duration::from_nanos(self.lost.load(Relaxed));
        self.failed.load(Acquire).then(|| self.began + since())
    }
    /// The error callback's end. The first failure counts.
    pub fn report(&self, kind: cpal::ErrorKind) {
        if !self.trouble.report(kind) && !self.failed.load(Relaxed) {
            let now = self.began.elapsed().as_nanos() as u64;
            self.lost.store(now, Relaxed);
            self.failed.store(true, Release);
        }
    }
}
/// Trouble that a stream survives, on its way from the error callback to the
/// audio callback. That one knows whom it concerns.
#[derive(Default)]
pub struct Trouble {
    gaps: AtomicU64,
    changes: AtomicU64,
    denied: AtomicBool,
}
impl Trouble {
    /// Returns whether the stream survives it.
    pub fn report(&self, kind: cpal::ErrorKind) -> bool {
        match kind {
            cpal::ErrorKind::Xrun => _ = self.gaps.fetch_add(1, Release),
            cpal::ErrorKind::DeviceChanged => _ = self.changes.fetch_add(1, Release),
            cpal::ErrorKind::RealtimeDenied => self.denied.store(true, Release),
            _ => return false,
        }
        true
    }
    /// Passes on what came since the last block, and how often.
    pub fn take(&self, mut tell: impl FnMut(cpal::ErrorKind, u64)) {
        for (count, kind) in [
            (&self.gaps, cpal::ErrorKind::Xrun),
            (&self.changes, cpal::ErrorKind::DeviceChanged),
        ] {
            let count = count.swap(0, Acquire);
            if count > 0 {
                tell(kind, count);
            }
        }
        // This stays true for whoever comes next.
        if self.denied.load(Acquire) {
            tell(cpal::ErrorKind::RealtimeDenied, 1);
        }
    }
}

/// What passes before a player starts.
#[derive(Default)]
pub struct Count {
    pub frames: u64,
    /// So many of them pass before the player begins.
    pub silence: u64,
    /// Heard meanwhile.
    pub player: Option<Player>,
    /// When the first frame behind it is to be heard. The callback sets `frames` by that.
    pub due: Option<Instant>,
}
impl From<u64> for Count {
    /// Without a sound.
    fn from(frames: u64) -> Self {
        Self {
            frames,
            silence: 0,
            player: None,
            due: None,
        }
    }
}
/// The tracks that inputs are heard through.
struct Voice {
    strips: Strips,
    /// Which of `routes` leads to each track.
    routes_of: Vec<Option<usize>>,
    routes: Vec<Channels>,
    gates: Gates,
    way: u64,
    /// See `Out::set`.
    set: u64,
    /// See `Stage::coded`.
    coded: u64,
    /// Frames of a change to or from it, and how many are left. New ones stay
    /// silent for as long as nothing can have come through them.
    fade: [usize; 2],
}
/// A track, and the input channels of its left and right side.
pub type Channels = (usize, [usize; 2]);
/// In place of those on a track that hears keyboards.
pub const KEYS: [usize; 2] = [usize::MAX; 2];
/// Whether each of the routes is heard now.
pub type Gates = Arc<[AtomicBool]>;
/// When a take lets its inputs in, exact to the sample. Before and after, the
/// recordings of its tracks are heard, which its player holds only there.
pub struct Cue {
    /// The tracks this goes for, which may change their mind.
    pub tracks: Arc<[AtomicBool]>,
    /// In frames that the player has given out.
    pub open: std::ops::Range<u64>,
    /// How many of those there were, with the count-off.
    pub gone: u64,
    /// Frames from silence to full level.
    pub fade: u64,
    /// Frames of a count-off ahead of the player, in which inputs are heard.
    pub wait: u64,
}
impl Cue {
    fn holds(&self, track: usize) -> bool {
        self.tracks.get(track).is_some_and(|t| t.load(Relaxed))
    }
    /// How far the inputs are open in a frame of the next chunk.
    fn level(&self, n: usize) -> f32 {
        let Some(at) = (self.gone + n as u64).checked_sub(self.wait) else {
            return 1.;
        };
        let ramp = |since: u64, fade: u64| (since + 1).min(fade) as f32 / fade as f32;
        let (from, end) = (self.open.start, self.open.end);
        let opened = |at: u64| match from {
            0 => 1.,
            _ => ramp(at - from, self.fade),
        };
        match at {
            // A short take may not have opened them all the way.
            _ if at >= end => opened(end.max(from + 1) - 1) * (1. - ramp(at - end, self.fade)),
            _ if at >= from => opened(at),
            // They were heard until playback began.
            _ => 1. - ramp(at, self.fade.min(from)),
        }
    }
}
impl Voice {
    fn start(&mut self) {
        let (of, gates) = (&self.routes_of, &self.gates);
        let open = |i: usize| of[i].is_some_and(|n| gates[n].load(Relaxed));
        self.strips.start(open);
    }
    fn look(&mut self) {
        let (of, gates) = (&self.routes_of, &self.gates);
        let open = |i: usize| of[i].is_some_and(|n| gates[n].load(Relaxed));
        self.strips.look(open);
    }
    /// Adds its tracks to `mix` and its buses to `buses`, and leaves in its feed
    /// what the buses of a player need. `into` is where the change leads.
    fn add(
        &mut self,
        [mix, buses]: [&mut [[f32; 2]]; 2],
        [own, bus]: [&mut [[f32; 2]]; 2],
        heard: Heard,
        keys: Option<&brotools_engine::Feed>,
        cue: Option<&Cue>,
        into: bool,
    ) {
        let (of, routes, gates) = (&self.routes_of, &self.routes, &self.gates);
        // Channels that came another way may be those of another device.
        let heard = heard.filter(|h| h.2 == self.way);
        let open = |track: usize| of[track].is_some_and(|n| gates[n].load(Relaxed));
        // What is let in now is heard this much later.
        let late = self.strips.latency();
        self.strips
            .render(own, bus, keys, open, |track, from, out| {
                let (Some((all, width, _)), Some(n)) = (heard, of[track]) else {
                    return;
                };
                let pair = routes[n].1;
                if pair == KEYS {
                    return;
                }
                for (x, own) in out.iter_mut().zip(all[from * width..].chunks_exact(width)) {
                    *x = pair.map(|c| own[c]);
                }
                if let Some(cue) = cue.filter(|c| c.holds(track)) {
                    for (n, x) in out.iter_mut().enumerate() {
                        let level = cue.level(from + n + late);
                        *x = x.map(|x| x * level);
                    }
                }
            });
        let [length, left] = self.fade;
        let gain = |n: usize| {
            let gone = left.saturating_sub(n + 1).min(length) as f32 / length as f32;
            if into { 1. - gone } else { gone }
        };
        for (to, from) in [(&mut *mix, own), (buses, bus)] {
            for (n, (x, own)) in to.iter_mut().zip(from).enumerate() {
                x[0] += own[0] * gain(n);
                x[1] += own[1] * gain(n);
            }
        }
        if left > 0 || !into {
            self.strips.feed.scale(gain);
            for own in self.strips.placed_mut() {
                for (n, x) in own.iter_mut().enumerate() {
                    *x = x.map(|x| x * gain(n));
                }
            }
        }
        self.fade[1] = left.saturating_sub(mix.len());
    }
}
/// What has arrived of all channels, how many there are, and by which way.
type Heard<'a> = Option<(&'a [f32], usize, u64)>;

/// Volume curves for the player with this control, and their number.
type Turning = (Arc<Control>, brotools_engine::Curves, u64);
fn owns(curves: &Turning, ctrl: &Arc<Control>) -> bool {
    Arc::ptr_eq(&curves.0, ctrl)
}

/// The number of a reservation for timecode, what makes that, if anything does, and
/// whether it only remembers more than the last one.
type Coding = Box<(u64, Option<ltc::Coder>, bool)>;
/// A bounce that is heard, made for the reservation of this number.
type Pass = Box<(u64, Printing)>;
/// Everything the output callback owns.
pub struct Stage {
    meter: meter::Port,
    programs: Slot<Box<Renderer>>,
    now: Option<Box<Renderer>>,
    /// Fades while the next one starts.
    leaving: Option<Box<Renderer>>,
    /// Starts once its faders were read together with all others.
    coming: Option<Box<Renderer>>,
    /// A bounce that is heard. It begins once nothing else plays.
    passes: Slot<Pass>,
    pass: Option<Pass>,
    alone: bool,
    curves: Slot<Turning>,
    /// Taken in, but their players are not there yet, or some strips still have
    /// older ones to finish. Each player has at most one.
    turning: [Option<Turning>; PLAYERS],
    inputs: Slot<MonitorOut>,
    heard: Option<MonitorOut>,
    gear: gear::Playing,
    voices: Slot<Box<Voice>>,
    voice: Option<Box<Voice>>,
    /// Fades while the new one starts, on the same inputs.
    before: Option<Box<Voice>>,
    /// Starts like `coming`.
    fresh: Option<Box<Voice>>,
    /// For how many frames `coming` and `fresh` have waited for their plug-ins, and how
    /// long this block is.
    held: [u64; 2],
    block: u64,
    hands: thru::Hands,
    codes: Slot<Coding>,
    /// Makes the timecode for one of the channels.
    coder: Option<Coding>,
    /// Remembers more, for the next player. Until then the last one goes on.
    longer: Option<Coding>,
    line: Arc<Line>,
    channels: usize,
    /// First of the picked outputs.
    first: usize,
    /// How much of the live inputs the players hold in each frame. Their own
    /// buses give the rest, as each bus should process all it gets at once.
    taken: [[f32; CHUNK]; 2],
    scratch: Box<[[[f32; 2]; CHUNK]; 6]>,
    /// A chunk of all channels, for outputs beside the master.
    wide: Box<[f32]>,
    /// Runs in the middle of the next look.
    #[cfg(test)]
    meddle: Option<Box<dyn FnOnce() + Send>>,
    /// Runs right after that look.
    #[cfg(test)]
    after: Option<Box<dyn FnOnce() + Send>>,
}
impl Stage {
    /// Between two blocks. What is new is taken in, but does not start yet.
    fn turn(&mut self) {
        // If the session ends before the overlap is possible, the waiting
        // replacement must not start a new pass after the last tail.
        if self.now.as_ref().is_some_and(|p| p.ctrl.done.load(Relaxed))
            && let Some(p) = self.coming.take_if(|p| p.priming)
        {
            p.ctrl.done.store(true, Release);
            self.programs.give_back(p);
            self.held[0] = 0;
        }
        for place in [&mut self.now, &mut self.leaving] {
            let done = |p: &mut Box<Renderer>| p.ctrl.done.load(Relaxed);
            if let Some(old) = place.take_if(done) {
                self.programs.give_back(old);
            }
        }
        if let Some(old) = self.pass.take_if(|p| p.1.is_over()) {
            self.passes.give_back(old);
        }
        let plays = self.now.is_some() || self.leaving.is_some() || self.coming.is_some();
        if self.pass.is_none() {
            self.pass = self.passes.next();
        }
        let coded = self.coded();
        self.alone = self.pass.as_ref().is_some_and(|p| p.0 <= coded) && !plays;
        let room = self.leaving.as_ref().is_none_or(|p| p.faded());
        if self.pass.is_some() {
            // It has the output to itself, and nothing new comes until it is over.
        } else if room && self.coming.is_none() {
            self.coming = self.programs.next();
            self.held[0] = 0;
        } else if self.held[0] > 0
            && let Some(mut newer) = self.programs.next()
        {
            // Nobody has heard the one that waits, so this goes on from where that would
            // have.
            if let Some(mut old) = self.coming.take() {
                let own = newer.follows.as_ref();
                if own.is_some_and(|f| Arc::ptr_eq(f, &old.ctrl)) {
                    std::mem::swap(&mut newer.follows, &mut old.follows);
                }
                old.ctrl.done.store(true, Relaxed);
                self.programs.give_back(old);
            }
            self.coming = Some(newer);
        }
        if let Some(old) = self.before.take_if(|v| v.fade[1] == 0) {
            self.voices.give_back(old);
        }
        // One that still comes in is not told to leave.
        let settled = self.voice.as_ref();
        let settled = settled.is_none_or(|v| v.fade[1] == 0 && v.strips.settled());
        if self.before.is_none() && settled && self.fresh.is_none() {
            self.fresh = self.voices.next();
        }
    }
    /// The last reservation for timecode that it has. Nothing that was made for a later
    /// one is heard yet.
    fn coded(&self) -> u64 {
        let last = self.longer.as_ref().or(self.coder.as_ref());
        last.map_or(0, |c| c.0)
    }
    /// Whether what plays goes on for now, as plug-ins of the next player cannot be heard
    /// yet. Not for ever, and not once anybody wants something of that one.
    fn holds(&mut self) -> bool {
        let coded = self.coded();
        let plays = self.now.as_ref().is_some_and(|p| !p.retiring);
        let Some(new) = self
            .coming
            .as_mut()
            .filter(|p| plays && p.follows.is_some())
        else {
            return false;
        };
        let ctrl = &new.ctrl;
        let asked = ctrl.command.load(Relaxed) != 0 || ctrl.pending_seek() != Ok(None);
        let ends = ctrl.retire.load(Relaxed) || ctrl.halt.load(Relaxed);
        if new.edit
            && !ends
            && new.coded <= coded
            && let Some(old) = self.now.as_ref()
            && old.clock.is_none()
            && !old.aside
            && new
                .follows
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &old.ctrl))
            && (old.player.latency() != 0 || new.player.latency() != 0)
        {
            new.priming = true;
            ctrl.heartbeat.fetch_add(1, Relaxed);
            self.held[0] = self.held[0].saturating_add(self.block.max(1));
            return true;
        }
        new.priming = false;
        new.warm = None;
        let aligning = new.edit
            && self.now.as_ref().is_some_and(|old| {
                old.playing
                    && (old.wait > 0
                        || !old.transition.finished()
                        || old.ctrl.pending_seek() != Ok(None))
            });
        if asked || ends || new.player.ready() && !aligning {
            return false;
        }
        // It is well, and only waits. Until then it is where the other one has got to.
        ctrl.heartbeat.fetch_add(1, Relaxed);
        if let Some(old) = &new.follows {
            ctrl.publish_position(old.reached(), None);
        }
        self.held[0] = self.held[0].saturating_add(self.block);
        aligning || self.held[0] < PATIENCE * u64::from(new.player.sample_rate())
    }
    /// The same for the strips that inputs are heard through.
    fn holds_voice(&mut self) -> bool {
        let new = self.fresh.as_ref().filter(|_| self.voice.is_some());
        let Some(new) = new.filter(|v| !v.strips.ready()) else {
            self.held[1] = 0;
            return false;
        };
        self.held[1] += self.block;
        self.held[1] < PATIENCE * u64::from(new.strips.sample_rate())
    }
    fn install(&mut self, new: Box<Renderer>) {
        if !new.aside && new.ctrl.prior.is_none() {
            self.meter.restart();
        }
        self.held[0] = 0;
        if let Some(longer) = self.longer.take_if(|c| c.0 <= new.coded)
            && let Some(old) = self.coder.replace(longer)
        {
            self.codes.give_back(old);
        }
        if let Some(old) = self.leaving.take() {
            old.ctrl.done.store(true, Relaxed);
            self.programs.give_back(old);
        }
        self.leaving = self.now.replace(new);
        if let (Some(new), Some(old)) = (&mut self.now, &mut self.leaving) {
            new.take_over(old);
            old.ctrl.retire.store(true, Relaxed);
        }
    }
    /// The window controls the incoming player. Until it is audible the
    /// outgoing player executes those commands and supplies the clock.
    fn relay(&mut self, seen: Option<u64>) {
        if let Some(new) = self.coming.as_mut().filter(|p| p.priming)
            && let Some(old) = self.now.as_mut()
            && old.ctrl.pending_seek() == Ok(None)
            && old.ctrl.command.load(Relaxed) == 0
        {
            let (command, seek) = new
                .ctrl
                .collect_if(|_| (), || seen.is_some_and(|s| self.line.settled(s)));
            if seek.is_some() || !matches!(command, 0 | PLAY | PAUSE) {
                new.warm = None;
            }
            if seek.is_some() || command != 0 {
                old.forwarded = Some([command, seek.map_or(0, |s| s.1 + 1)]);
                new.applied = seek.map(|s| s.0);
            }
        }
    }
    /// Changes over to what is new.
    fn start(&mut self) {
        let coded = self.coded();
        if !self.holds()
            && let Some(mut new) = self.coming.take_if(|p| p.coded <= coded)
        {
            new.catch_up();
            self.install(new);
        }
        if !self.holds_voice()
            && let Some(mut new) = self.fresh.take_if(|v| v.coded <= coded)
        {
            let old = self.voice.as_mut();
            let last = old.filter(|old| new.strips.follows(old.set));
            if let Some(old) = last {
                if !old.strips.make_way(&new.strips) {
                    self.fresh = Some(new);
                    return;
                }
                // The gates may have moved while it waited.
                new.start();
                new.strips.take_over(&mut old.strips);
                new.fade[1] = 0;
                // Nothing is left there to be heard.
                if let Some(old) = self.voice.replace(new) {
                    self.voices.give_back(old);
                }
                return;
            }
            new.start();
            self.before = self.voice.replace(new);
            if let Some(old) = &mut self.before {
                old.fade[1] = old.fade[0];
            }
        }
    }
    /// Reads all faders and gates for the block. If a change runs into that,
    /// the block keeps those of the last one, for playback and inputs alike, and
    /// nothing new starts. Returns what `Line::settled` goes by.
    fn look(&mut self) -> Option<u64> {
        let mut players = [&mut self.now, &mut self.leaving, &mut self.coming];
        let mut voices = [&mut self.voice, &mut self.before, &mut self.fresh];
        let whole = self.line.whole(|| {
            for p in players.iter_mut().filter_map(|p| p.as_mut()) {
                p.players().for_each(Player::look);
            }
            #[cfg(test)]
            if let Some(meddle) = self.meddle.take() {
                meddle();
            }
            for voice in voices.iter_mut().filter_map(|v| v.as_mut()) {
                voice.look();
            }
            // They belong to the faders that were set in the same change.
            for _ in 0..CURVES {
                let Some(new) = self.curves.next() else { break };
                let gone = |t: &Turning| t.0.done.load(Relaxed);
                let mut places = self.turning.iter();
                let own = places.position(|t| t.as_ref().is_some_and(|t| owns(t, &new.0)));
                let mut places = self.turning.iter();
                let free = || places.position(|t| t.as_ref().is_none_or(gone));
                let place = own.or_else(free).unwrap_or(0);
                if let Some(old) = self.turning[place].replace(new) {
                    self.curves.give_back(old);
                }
            }
        });
        if whole.is_some() {
            for p in players.into_iter().flatten() {
                // The faders wait with the curves that they came with.
                let mut all = self.turning.iter_mut();
                let own = all.find(|t| t.as_ref().is_some_and(|t| owns(t, &p.ctrl)));
                let mut done = true;
                if let Some(place) = own
                    && let Some((_, curves, _)) = place
                {
                    done = p.player.turn_over(curves);
                    if let Some(old) = place.take_if(|_| done) {
                        p.ctrl.turned.store(old.2, Release);
                        self.curves.give_back(old);
                    }
                }
                if done {
                    p.player.accept();
                }
                if let Some(clicks) = &mut p.clicks {
                    clicks.player.accept();
                }
            }
            for voice in voices.into_iter().flatten() {
                voice.strips.accept();
            }
            self.start();
        }
        whole
    }
    /// A block that took longer than it lasts was not there in time, whatever the system
    /// says of it.
    fn look_late(&mut self, spent: Duration, samples: u64, second: u64) {
        let late = spent.as_micros() * u128::from(second) > u128::from(samples) * 1_000_000;
        if let Some(p) = self.pass.as_mut().filter(|_| late && self.alone) {
            p.1.be_late();
        }
    }
    pub fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        out: &mut [T],
        time: cpal::OutputStreamTimestamp,
        now: Instant,
    ) {
        // Whatever happened since the last block, happened to the last player.
        let now_playing = &self.now;
        let gear = &mut self.gear;
        self.line.trouble.take(|kind, count| {
            if let Some(p) = now_playing {
                p.trouble(kind, count);
            }
            if kind == cpal::ErrorKind::Xrun {
                gear.slip();
            }
            if let Some(p) = &mut self.pass
                && self.alone
                && kind == cpal::ErrorKind::Xrun
            {
                p.1.skip(count);
            }
        });
        self.block = (out.len() / self.channels) as u64;
        self.meter.begin();
        self.turn();
        if let Some(p) = &mut self.pass {
            p.1.begin();
        }
        if let Some(new) = self.inputs.next()
            && let Some(old) = self.heard.replace(new)
        {
            self.inputs.give_back(old);
        }
        // All that what came in above can wait for.
        for _ in 0..HELD {
            let Some(new) = self.codes.next() else { break };
            // Any other change comes with room for all players so far.
            let longer = self.longer.take();
            let old = match new.2 {
                true => self.longer.replace(new),
                false => self.coder.replace(new),
            };
            for old in [longer, old].into_iter().flatten() {
                self.codes.give_back(old);
            }
        }
        let seen = self.look();
        #[cfg(test)]
        if let Some(meddle) = self.after.take() {
            meddle();
        }
        let count = out.len() / self.channels;
        self.relay(seen);
        for p in [&mut self.now, &mut self.leaving].into_iter().flatten() {
            let line = &self.line;
            let settled = || seen.is_some_and(|s| line.settled(s));
            let mut all = self.turning.iter_mut();
            let own = all.find(|t| t.as_ref().is_some_and(|t| owns(t, &p.ctrl)));
            match own {
                Some(place) => {
                    let curves = place.as_mut().map(|t| &mut t.1);
                    let used = p.begin_if(count, time, now, settled, curves);
                    if let Some(old) = place.take_if(|_| used) {
                        p.ctrl.turned.store(old.2, Release);
                        self.curves.give_back(old);
                    }
                }
                None => {
                    p.begin_if(count, time, now, settled, None);
                }
            }
        }
        // A jump has been made by now, so notes go by where this block plays.
        // One that ends has gone back to the start, and what is tried has a
        // start of its own. Neither is where the cursor is.
        if let Some(voice) = &mut self.voice {
            let on = self.now.as_ref().filter(|p| !p.retiring && !p.aside);
            let at = on.map(|p| p.player.position());
            self.hands.play(voice.set, &mut voice.strips, at, count);
        }
        if let Some(heard) = &mut self.heard {
            heard.begin(count);
        }
        let late = time.playback.duration_since(time.callback);
        self.gear.block(now, late, count, self.heard.as_ref());
        let mut warming = match (&mut self.coming, &self.now) {
            (Some(new), Some(old)) if new.priming => new.prime(old),
            _ => false,
        };
        let mut peak = [0f32; 2];
        let mut rest = out;
        while !rest.is_empty() {
            let left = rest.len() / self.channels;
            if warming
                && self.coming.as_ref().is_some_and(|p| p.warm == Some(0))
                && seen.is_some()
                && let Some(old) = self.now.as_ref()
                && old.transition.finished()
                && let Some(mut new) = self.coming.take()
            {
                new.enter(old);
                let elapsed = Duration::from_secs_f64(
                    (count - left) as f64 / f64::from(new.player.sample_rate()),
                );
                // Commands arriving during this callback wait for the next block.
                new.begin_if(left, time, now + elapsed, || false, None);
                self.install(new);
                warming = false;
            }
            let gear = &self.gear.gear;
            let [mix, other, live, buses, one, two] = &mut *self.scratch;
            let mut run = self.now.as_ref().map_or(CHUNK, |p| p.run().min(CHUNK));
            if warming
                && let (Some(new), Some(old)) = (&mut self.coming, &self.now)
                && let Some(n) = new.warm
                && n > 0
            {
                run = run.min(new.warm_span(old, n));
            }
            let size = rest.len().min(run * self.channels);
            let (chunk, others) = rest.split_at_mut(size);
            rest = others;
            let count = chunk.len() / self.channels;
            let frames = &mut mix[..count];
            // Of the player that is there now, and of the one that leaves.
            let taken = self.taken.each_mut().map(|t| &mut t[..count]);
            let [held, fading] = taken;
            held.fill(0.);
            fading.fill(0.);
            if let Some(p) = &mut self.now {
                p.take(held);
            }
            if let Some(p) = &mut self.leaving {
                p.take(fading);
            }
            // What the players leave to the buses of the inputs.
            let own = |n: usize| (1. - held[n] - fading[n]).clamp(0., 1.);
            let (live, buses) = (&mut live[..count], &mut buses[..count]);
            live.fill([0.; 2]);
            buses.fill([0.; 2]);
            let heard = self.heard.as_mut().and_then(|h| {
                let (width, way) = (h.channels, h.way);
                h.read(count).map(|all| (all, width, way))
            });
            let back = heard.map(|(all, width, _)| (all, width));
            gear.begin(count, back, self.voice.is_some());
            // Ahead of its first frame, and for what is tried, nothing rolls.
            let on = self
                .now
                .as_ref()
                .filter(|p| p.wait == 0 && !p.retiring && !p.aside);
            let rolls = on.and_then(|p| p.player.rolls());
            let records = on.map_or((0, 0), |p| p.player.records());
            let plays = on.filter(|p| p.playing);
            let plays = plays.map(|p| (p.player.latency(), p.player.end()));
            let coder = self.coder.as_mut().and_then(|c| c.1.as_mut());
            let coder = coder.filter(|c| c.channel < self.channels);
            // Nothing else is heard there, and no bounce comes this way.
            let encode = |chunk: &mut [T]| {
                let Some(coder) = coder else { return };
                let own = chunk.iter_mut().skip(coder.channel).step_by(self.channels);
                let Some((late, end)) = plays else {
                    coder.rest();
                    return own.for_each(|x| *x = T::EQUILIBRIUM);
                };
                for (n, x) in own.enumerate() {
                    let place = rolls.as_ref().map(|r| r.frame(n)).filter(|at| *at < end);
                    *x = T::from_sample(coder.next(place, late));
                }
            };
            let (keys, cue) = match &mut self.now {
                Some(p) => p.beside(count),
                None => (None, None),
            };
            let mut feeds = [None; 2];
            let voices = [(&mut self.voice, true), (&mut self.before, false)];
            for ((voice, into), feed) in voices.into_iter().zip(&mut feeds) {
                if let Some(voice) = voice {
                    gear.turn_to(true, !into);
                    (voice.strips.rolls, voice.strips.records) = (rolls, records);
                    let spare = [&mut one[..count], &mut two[..count]];
                    voice
                        .strips
                        .share_buses(|n| if n < count { own(n) } else { 1. });
                    voice.add([live, buses], spare, heard, keys, cue, into);
                    *feed = Some(&voice.strips.feed);
                }
            }
            let feeds = match feeds {
                [Some(a), Some(b)] => &[a, b][..],
                [Some(a), None] | [None, Some(a)] => &[a],
                _ => &[],
            };
            if warming && let Some(new) = &mut self.coming {
                new.warm_up(&mut other[..count], feeds);
            }
            // Voice mixing has finished with both scratch buffers.
            let mut routes = [None; 2];
            match &mut self.now {
                Some(p) => {
                    gear.turn_to(false, p.retiring);
                    routes[0] = p.preview_out;
                    if routes[0].is_some() {
                        p.fill(&mut one[..count], feeds);
                        frames.fill([0.; 2]);
                    } else {
                        p.fill(frames, feeds);
                    }
                }
                None => frames.fill([0.; 2]),
            }
            if let Some(p) = &mut self.leaving {
                let old = &mut other[..count];
                gear.turn_to(false, true);
                let input = if p.blend.is_some_and(|b| b.outgoing) {
                    feeds
                } else {
                    &[]
                };
                routes[1] = p.preview_out;
                if routes[1].is_some() {
                    p.fill(&mut two[..count], input);
                } else {
                    p.fill(old, input);
                    for (x, old) in frames.iter_mut().flatten().zip(old.iter().flatten()) {
                        *x += old;
                    }
                }
            }
            let mut pass = self.pass.as_mut().filter(|_| self.alone).map(|p| &mut p.1);
            if let Some(p) = &mut pass {
                gear.turn_to(false, false);
                p.fill(count);
                for (x, own) in frames.iter_mut().flatten().zip(p.master().iter().flatten()) {
                    *x += own;
                }
            }
            let taken = held.iter().zip(fading.iter());
            let both = live.iter().zip(buses.iter()).zip(taken.clone());
            for (x, ((live, bus), (held, fading))) in frames.iter_mut().zip(both) {
                let own = (1. - held - fading).clamp(0., 1.);
                x[0] += live[0] + bus[0] * own;
                x[1] += live[1] + bus[1] * own;
            }
            let players = [&self.now, &self.leaving].into_iter().flatten();
            let voices = [&self.voice, &self.before].into_iter().flatten();
            self.meter.hear(frames);
            let fresh = audio_io::place(chunk, self.channels, self.first, frames);
            peak = [0, 1].map(|side| peak[side].max(fresh[side]));
            let plain = players.clone().all(|p| p.placed().next().is_none());
            let plain = plain && pass.iter().all(|p| p.placed().next().is_none());
            let plain = plain && !gear.sends() && routes.iter().all(Option::is_none);
            if plain && voices.clone().all(|v| v.strips.placed().next().is_none()) {
                encode(chunk);
                if let Some(p) = pass {
                    p.keep(frames);
                }
                continue;
            }
            let wide = &mut self.wide[..chunk.len()];
            wide.fill(0.);
            let main = audio_io::Pick {
                first: self.first as u16,
                stereo: self.channels > 1,
            };
            audio_io::add(wide, self.channels, main, frames.iter().copied());
            for (to, source) in routes.into_iter().zip([&one[..count], &two[..count]]) {
                if let Some(to) = to {
                    audio_io::add(wide, self.channels, to, source.iter().copied());
                }
            }
            let pick = |(first, stereo)| audio_io::Pick { first, stereo };
            for (to, from, own) in players.flat_map(|p| p.placed()) {
                let wide = &mut wide[from * self.channels..];
                audio_io::add(wide, self.channels, pick(to), own.iter().copied());
            }
            for (to, own) in pass.iter().flat_map(|p| p.placed()) {
                audio_io::add(wide, self.channels, pick(to), own.iter().copied());
            }
            // The players hold the rest, as with the buses, but only of outputs that
            // they have. In a take nothing else may lead to one.
            for (output, to, own) in voices.clone().flat_map(|v| v.strips.placed()) {
                let has = [&self.now, &self.leaving].map(|p| p.as_ref().map(|p| p.reaches(output)));
                let [now, before] = has.map(|has| f32::from(has.unwrap_or(false)));
                let own = own.iter().zip(taken.clone());
                let own = own.map(|(x, (held, fading))| {
                    let rest = 1. - held * now - fading * before;
                    x.map(|x| x * rest.clamp(0., 1.))
                });
                audio_io::add(wide, self.channels, pick(to), own);
            }
            gear.add_to(wide, self.channels);
            audio_io::send(chunk, wide);
            encode(chunk);
            if let Some(p) = pass {
                // The files have the inputs that are heard beside it as well, once each.
                for (output, _, own) in voices.flat_map(|v| v.strips.placed()) {
                    p.add(output, own);
                }
                p.keep(frames);
            }
        }
        for p in [&mut self.now, &mut self.leaving].into_iter().flatten() {
            p.end(count, time);
        }
        if let Some(new) = self.coming.as_mut().filter(|p| p.priming)
            && let Some(old) = &self.now
        {
            new.ctrl
                .publish_position(old.ctrl.reached(), new.applied.take());
        }
        for (shared, peak) in self.line.peak.iter().zip(peak) {
            shared.fetch_max(peak.to_bits(), Relaxed);
        }
    }
}

pub struct Out {
    pub meter: meter::Link,
    /// None without a device, in tests.
    _stream: Option<cpal::Stream>,
    pub id: String,
    /// How many channels it was opened with.
    pub channels: usize,
    line: Arc<Line>,
    programs: Feed<Box<Renderer>>,
    passes: Feed<Pass>,
    curves: Feed<Turning>,
    /// How many of them were sent.
    numbers: u64,
    inputs: Feed<MonitorOut>,
    voices: Feed<Box<Voice>>,
    /// How many strips were sent. The last ones go by this number.
    pub set: u64,
    /// For the keyboards, until they take it.
    pub wire: Option<thru::Wire>,
    /// Leads to equipment outside.
    pub gear: gear::Gear,
    codes: Feed<Coding>,
    /// How many of them were sent, and for what latency the last one is.
    codings: u64,
    late: [usize; 2],
    /// The channel and the clock of the timecode that it generates.
    pub coded: Option<(u16, brotools_engine::timecode::Timecode, u32)>,
}
enum Destination {
    Timeline,
    Audition(Option<audio_io::Pick>),
}
impl Out {
    /// Opens and starts the device, silent until something plays.
    pub fn open(
        id: Option<&str>,
        name: Option<&str>,
        rate: u32,
        block: Option<u32>,
        pick: Option<audio_io::Pick>,
        reach: &std::collections::BTreeSet<u16>,
    ) -> Result<Self> {
        let device = audio_io::find(id, name, false)?;
        let configs = device.supported_output_configs()?.collect::<Vec<_>>();
        let config =
            audio_io::choose_wide(&configs, rate, block, pick, reach).ok_or_else(|| {
                let pair = pick.map_or(String::new(), |p| format!(" on outputs {p}"));
                format!("device cannot play at the session rate and requested buffer size{pair}")
            })?;
        let first = pick.map_or(0, |p| usize::from(p.first));
        let format = config.sample_format();
        let config = audio_io::stream_config(config, block);
        let id = device.id()?.to_string();
        println!("{id} {format:?} {config:?}");
        let (mut out, stage) = Self::prepare(id, usize::from(config.channels), first);
        let watch = out.line.clone();
        let stream = match format {
            SampleFormat::F32 => stream::<f32>(&device, config, stage, watch)?,
            SampleFormat::F64 => stream::<f64>(&device, config, stage, watch)?,
            SampleFormat::I32 => stream::<i32>(&device, config, stage, watch)?,
            SampleFormat::I24 => stream::<cpal::I24>(&device, config, stage, watch)?,
            SampleFormat::I16 => stream::<i16>(&device, config, stage, watch)?,
            _ => unreachable!(),
        };
        stream.play()?;
        out._stream = Some(stream);
        Ok(out)
    }
    /// Everything but the device.
    pub fn prepare(id: String, channels: usize, first: usize) -> (Self, Stage) {
        let line = Arc::<Line>::default();
        let (programs, next) = slot();
        let (passes, pass) = slot();
        let (inputs, heard) = slot();
        let (curves, turning) = slot_for(CURVES, PLAYERS);
        let (voices, voice) = slot();
        let (wire, hands) = thru::wire();
        let (codes, code) = slot();
        let gear = gear::Gear::new(channels);
        let (meter, port) = meter::pair();
        let stage = Stage {
            meter: port,
            gear: gear::Playing::new(gear.clone()),
            programs: next,
            now: None,
            leaving: None,
            coming: None,
            passes: pass,
            pass: None,
            alone: false,
            curves: turning,
            turning: Default::default(),
            inputs: heard,
            heard: None,
            voices: voice,
            voice: None,
            before: None,
            fresh: None,
            held: [0; 2],
            block: 0,
            hands,
            codes: code,
            coder: None,
            longer: None,
            line: line.clone(),
            channels,
            first,
            taken: [[0.; CHUNK]; 2],
            scratch: Box::new([[[0.; 2]; CHUNK]; 6]),
            wide: vec![0.; channels * CHUNK].into(),
            #[cfg(test)]
            meddle: None,
            #[cfg(test)]
            after: None,
        };
        let out = Self {
            meter,
            _stream: None,
            id,
            channels,
            line,
            programs,
            passes,
            curves,
            numbers: 0,
            inputs,
            voices,
            set: 0,
            wire: Some(wire),
            gear,
            codes,
            codings: 0,
            late: [0; 2],
            coded: None,
        };
        (out, stage)
    }
    /// Starts with the next block, while whatever played until then fades. A
    /// clock ties it to a take.
    pub fn play(&mut self, player: Player, clock: Option<Arc<Clock>>) -> Result<Playback> {
        self.play_cued(player, clock, None, Count::default())
    }
    /// The same, after a count-off, and with inputs that are
    /// only heard for a part of it.
    pub fn play_cued(
        &mut self,
        player: Player,
        clock: Option<Arc<Clock>>,
        cue: Option<Cue>,
        count: Count,
    ) -> Result<Playback> {
        self.take_on(player, clock, cue, None, count, Destination::Timeline)
    }
    /// Has a bounce heard at the pace of the device.
    pub fn bounce(&mut self, pass: Printing) -> Result<()> {
        self.passes.send(Box::new((self.codings, pass)))
    }
    /// Something to try, which is not on the timeline.
    pub fn audition(&mut self, player: Player, path: Option<audio_io::Pick>) -> Result<Playback> {
        if path.is_some_and(|p| usize::from(p.last()) >= self.channels) {
            return Err("audition path is unavailable on this output device".into());
        }
        self.take_on(
            player,
            None,
            None,
            None,
            Count::default(),
            Destination::Audition(path),
        )
    }
    /// How often `turn` would be taken now.
    pub fn turns(&self) -> usize {
        self.curves.fresh.slots()
    }
    /// Volume curves for this player, in one change with its faders. Others that
    /// come before it took these replace them. Returns their number, which the
    /// control tells once it has.
    pub fn turn(&mut self, play: &Playback, curves: brotools_engine::Curves) -> Result<u64> {
        let number = self.numbers + 1;
        self.curves.send((play.ctrl.clone(), curves, number))?;
        self.numbers = number;
        Ok(number)
    }
    /// The same, from exactly where the last one is by then. That one plays
    /// until the new one starts, even if it is dropped before.
    /// What that one has left of its count-off goes on unchanged.
    pub fn follow(&mut self, player: Player, last: &mut Playback) -> Result<Playback> {
        self.following(player, last, false)
    }
    pub fn following(
        &mut self,
        player: Player,
        last: &mut Playback,
        edit: bool,
    ) -> Result<Playback> {
        let (follows, count) = (Some((last.ctrl.clone(), edit)), Count::default());
        let mut next = self.take_on(player, None, None, follows, count, Destination::Timeline)?;
        next.count = last.count.take();
        last.followed = true;
        Ok(next)
    }
    fn take_on(
        &mut self,
        mut player: Player,
        clock: Option<Arc<Clock>>,
        cue: Option<Cue>,
        follows: Option<(Arc<Control>, bool)>,
        count: Count,
        destination: Destination,
    ) -> Result<Playback> {
        let (aside, preview_out) = match destination {
            Destination::Timeline => (false, None),
            Destination::Audition(path) => (true, path),
        };
        if self.failed() {
            return Err("the output device has stopped".into());
        }
        nanos(Instant::now());
        player.stream()?;
        self.late[0] = self.late[0].max(player.latency());
        self.encode(self.coded)?;
        let (follows, edit) = follows.map_or((None, false), |(last, edit)| (Some(last), edit));
        let halt = follows.as_ref().map(|last| last.halt.clone());
        // It goes on with what the last one has left of its count-off.
        let left = follows.as_ref().map(|last| last.waits.load(Relaxed));
        let ctrl = Control {
            prior: follows.as_ref().map(Arc::downgrade),
            waits: AtomicU64::new(left.unwrap_or(count.frames)),
            halt: halt.unwrap_or_default(),
            seeker: Some(Box::new(player.seeker())),
            ..Default::default()
        };
        let playback = Playback {
            ctrl: Arc::new(ctrl),
            mixer: player.mixer(),
            inserts: player.controls(),
            linear_delay: player.repeats().is_none().then(|| player.latency()),
            line: self.line.clone(),
            stamp: player.sources(),
            looping_preview: aside && player.repeats().is_some(),
            clock: clock.clone(),
            count: count.player.as_ref().map(|p| (p.mixer(), p.controls())),
            followed: false,
            let_go: false,
        };
        let mut program = Renderer::new(player, playback.ctrl.clone(), clock);
        program.player.expect_curves()?;
        program.follows = follows;
        program.edit = edit;
        program.cue = cue;
        program.aside = aside;
        program.preview_out = preview_out;
        program.coded = self.codings;
        program.count(count);
        program.players().for_each(Player::lead);
        self.programs.send(Box::new(program))?;
        Ok(playback)
    }
    /// A way for the channels of an input, in place of the last one, and what
    /// tells it from others. It is heard once there are strips for it.
    pub fn hear(&mut self, rate: u32, channels: usize) -> Result<(MonitorIn, u64)> {
        // A quarter of a second, up to 16 MB, but always a few large blocks.
        let most = (4_000_000 / channels.max(1)).max(8192);
        let frames = (rate as usize / 4).clamp(8192, most);
        let (sender, heard) = overdub::monitor(frames, channels);
        let way = heard.way;
        self.inputs.send(heard)?;
        self.gear.open(rate, channels);
        Ok((sender, way))
    }
    /// Changes over to these strips, for the channels that come by this way.
    pub fn tune(
        &mut self,
        mut strips: Strips,
        routes: Vec<Channels>,
        gates: Gates,
        way: u64,
    ) -> Result<()> {
        let of = |i| routes.iter().position(|r| r.0 == i);
        strips.open_outputs(CHUNK);
        strips.lead(|i| of(i).is_some_and(|n| gates[n].load(Relaxed)));
        let fade = (strips.sample_rate() as usize / 200).max(1);
        let late = strips.latency();
        self.voices.send(Box::new(Voice {
            routes_of: (0..strips.count()).map(of).collect(),
            strips,
            routes,
            gates,
            way,
            set: self.set + 1,
            coded: self.codings,
            fade: [fade, fade + late],
        }))?;
        self.set += 1;
        Ok(())
    }
    /// Generates timecode on one channel from now on, or none.
    pub fn encode(
        &mut self,
        what: Option<(u16, brotools_engine::timecode::Timecode, u32)>,
    ) -> Result<()> {
        let [late, held] = self.late;
        if self.coded != what || what.is_some() && late > held {
            let coder = what.map(|(channel, code, hz)| ltc::Coder::new(channel, code, hz, late));
            let longer = self.coded == what;
            self.codes
                .send(Box::new((self.codings + 1, coder, longer)))?;
            (self.codings, self.coded, self.late[1]) = (self.codings + 1, what, late);
        }
        Ok(())
    }
    /// Whether the device has taken on enough of the last inputs and strips for
    /// more to be sent.
    pub fn keeps_up(&self) -> [bool; 2] {
        [self.inputs.room(), self.voices.room()]
    }
    /// Call this before setting faders and gates that have to change together.
    pub fn change(&self) -> Change {
        Change::new(self.line.clone())
    }
    /// Whether this one plays on it.
    pub fn carries(&self, play: &Playback) -> bool {
        Arc::ptr_eq(&self.line, &play.line)
    }
    pub fn failed(&self) -> bool {
        self.line.failed.load(Relaxed)
    }
    /// Loudest sample of each side sent to the device since the last call.
    pub fn take_peak(&self) -> [f32; 2] {
        [0, 1].map(|side| f32::from_bits(self.line.peak[side].swap(0, Relaxed)))
    }
    /// The highest load since the last call, in thousandths.
    pub fn take_load(&self) -> u64 {
        self.line.load.swap(0, Relaxed)
    }
    /// Frees players that have ended. Call it now and then.
    pub fn sweep(&mut self) {
        self.programs.sweep();
        self.passes.sweep();
        self.curves.sweep();
        self.inputs.sweep();
        self.voices.sweep();
        self.codes.sweep();
    }
    #[cfg(test)]
    pub fn changes(&self) -> u64 {
        self.line.changes.load(Relaxed)
    }
    #[cfg(test)]
    pub fn unplug(&self) {
        self.plug()();
    }
    /// Unplugs it once it is called.
    #[cfg(test)]
    pub fn plug(&self) -> impl FnOnce() + use<> {
        let line = self.line.clone();
        move || line.report(cpal::ErrorKind::DeviceNotAvailable)
    }
}
fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut stage: Stage,
    line: Arc<Line>,
) -> Result<cpal::Stream> {
    let second = u64::from(config.channels) * u64::from(config.sample_rate);
    let mut gauge = Gauge::default();
    Ok(device.build_output_stream(
        config,
        move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
            let begun = Instant::now();
            stage.render(out, info.timestamp(), begun);
            if let Some(load) = gauge.add(begun.elapsed(), out.len(), second) {
                stage.line.load.fetch_max(load, Relaxed);
            }
            stage.look_late(begun.elapsed(), out.len() as u64, second);
        },
        move |error| line.report(error.kind()),
        None,
    )?)
}

/// One player on an open output. It fades out when this is dropped.
pub struct Playback {
    pub ctrl: Arc<Control>,
    pub mixer: Mixer,
    pub inserts: brotools_engine::plugins::Controls,
    /// The compiled output delay for a player with no loop.
    pub linear_delay: Option<usize>,
    line: Arc<Line>,
    /// See `Player::stamp`.
    pub stamp: brotools_engine::SourceStamp,
    pub looping_preview: bool,
    clock: Option<Arc<Clock>>,
    /// Faders and plug-ins of what is heard in the count-off.
    pub count: Option<(Mixer, brotools_engine::plugins::Controls)>,
    /// The stage ends it when the next one starts.
    followed: bool,
    /// It was a take, which let go of all keys when it stopped.
    pub let_go: bool,
}
impl Playback {
    pub fn failed(&self) -> bool {
        let lost = self.line.lost();
        if let (Some(at), Some(clock)) = (lost, &self.clock) {
            clock.lose(at);
        }
        lost.is_some()
    }
    /// What ties it to a take.
    pub fn clock(&self) -> Option<Arc<Clock>> {
        self.clock.clone()
    }
    /// The output it plays on.
    pub fn line(&self) -> Arc<Line> {
        self.line.clone()
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        if !self.followed {
            self.ctrl.end();
        }
    }
}

#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
