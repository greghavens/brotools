//! Keyboards and other instruments that send notes. They have nothing to do
//! with control surfaces, except that a port can serve only one of the two.
//!
//! Every keyboard has a thread of its own, because a port can be slow or stop
//! answering. The MIDI library's callback only notes the time and passes the
//! message on. Nothing here is for an audio thread.
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Most keyboards at once.
pub const MOST: usize = 32;
/// Messages held for a thread that was kept from running.
const WAITING: usize = 2048;
/// Messages held for the application.
const HEARD: usize = 8192;
/// midir reports no removals. A cable that is out for less can go unnoticed.
const CHECK: Duration = Duration::from_millis(250);
/// A system that says nothing for this long hangs, so the notes end.
const SILENT: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(1);
/// How soon a thread sees that it shall end.
const SLICE: Duration = Duration::from_millis(50);
/// Pedals that hold notes: sustain, sostenuto and hold 2.
const PEDALS: [u8; 3] = [64, 66, 69];

/// A note, controller or other message of one channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub port: Arc<str>,
    /// When it was played, on the clock of this computer.
    pub at: Instant,
    bytes: [u8; 3],
}
impl Message {
    /// One that comes from no keyboard, or nothing if it is not whole.
    pub fn new(port: &str, at: Instant, bytes: &[u8]) -> Option<Self> {
        let port = port.into();
        Some(Self {
            port,
            at,
            bytes: channel(bytes)?,
        })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..length(self.bytes[0])]
    }
}
fn length(status: u8) -> usize {
    if matches!(status >> 4, 0xc | 0xd) {
        2
    } else {
        3
    }
}
/// A whole message of one channel, or nothing.
fn channel(bytes: &[u8]) -> Option<[u8; 3]> {
    let (&status, data) = bytes.split_first()?;
    let whole = (0x80..0xf0).contains(&status) && bytes.len() == length(status);
    if !whole || data.iter().any(|b| *b > 127) {
        return None;
    }
    Some([status, data[0], data.get(1).copied().unwrap_or(0)])
}

type Raw = (u64, Instant, [u8; 3]);
/// Where a port puts what it receives.
pub struct Gate {
    to: SyncSender<Raw>,
    full: Arc<AtomicBool>,
}
impl Gate {
    /// Takes one message with the port's own time in microseconds. Never waits
    /// for room, but for a moment for the thread it wakes.
    pub fn arrive(&self, stamp: u64, now: Instant, bytes: &[u8]) {
        let Some(bytes) = channel(bytes) else { return };
        if let Err(TrySendError::Full(_)) = self.to.try_send((stamp, now, bytes)) {
            self.full.store(true, Ordering::Release);
        }
    }
}

/// An input in a list: what it is called, and the system's name and identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub port: (String, String),
    /// The number of the first list of those that had it without a break.
    pub since: u64,
    /// The number of this list.
    pub asked: u64,
}
/// The ports of a computer, or of a test.
pub trait Source: Send + Sync + 'static {
    /// All inputs, by names that stay the same.
    fn names(&self) -> Result<Vec<Found>, String>;
    /// The names that will be opened, and the list they were chosen from.
    fn expect(&self, names: &[String], seen: &[Found]);
    fn open(&self, name: &str, gate: Gate) -> Result<Box<dyn Line>, String>;
}
/// An open port. It closes when dropped.
pub trait Line {
    /// Tells whether the port is still there. Runs on another thread, because
    /// a system that lost a device can hang for a while.
    fn watch(&self) -> Watch;
}
pub type Watch = Box<dyn FnMut() -> Result<(), String> + Send>;

/// Turns a port's time into this computer's.
///
/// A message arrives some time after its stamp, never before. So the smallest
/// difference seen is the best estimate of how the two clocks lie.
#[derive(Default)]
struct Clock {
    origin: Option<Instant>,
    /// Nanoseconds from the port's zero to the origin's, and when last seen.
    apart: i64,
    seen: i64,
    last: i64,
}
impl Clock {
    /// Clocks that differ more than this were set anew.
    const JUMP: i64 = 100_000_000;
    /// The estimate may rise by one in this many, so it follows a clock that
    /// drifts by up to 50 parts in a million.
    const CREEP: i64 = 20_000;
    fn at(&mut self, stamp: u64, arrived: Instant) -> Instant {
        let fresh = self.origin.is_none();
        let origin = *self.origin.get_or_insert(arrived);
        let now = nanos(arrived.saturating_duration_since(origin));
        let stamp = i64::try_from(stamp)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        let apart = now.saturating_sub(stamp);
        let guess = self
            .apart
            .saturating_add((now - self.seen).max(0) / Self::CREEP);
        let near = guess.abs_diff(apart) <= Self::JUMP as u64;
        self.apart = if near && !fresh {
            guess.min(apart)
        } else {
            apart
        };
        self.seen = now;
        // A better estimate must not turn the order round.
        let at = stamp
            .saturating_add(self.apart)
            .clamp(self.last, now.max(self.last));
        self.last = at;
        origin + Duration::from_nanos(at.max(0) as u64)
    }
}
fn nanos(d: Duration) -> i64 {
    i64::try_from(d.as_nanos()).unwrap_or(i64::MAX)
}

/// Is told at once what a keyboard plays, on the thread of that keyboard, also
/// while the application is too busy to listen. Nothing means that all the
/// keyboard holds has ended.
pub type Tap = Arc<dyn Fn(&Arc<str>, Option<[u8; 3]>) + Send + Sync>;

/// Passes messages on, and knows which notes the application believes to sound.
struct Out {
    port: Arc<str>,
    to: SyncSender<Message>,
    wake: Arc<dyn Fn() + Send + Sync>,
    tap: Tap,
    /// How often each key was struck and not let go. Two can overlap.
    held: [[u8; 128]; 16],
    pedals: [u8; 16],
    /// The time of the last message, before which no other can be.
    last: Option<Instant>,
    /// Something was lost, so all that is held has to end first.
    owed: bool,
    /// Nobody listens any more.
    gone: bool,
}
impl Out {
    fn send(&mut self, at: Instant, bytes: [u8; 3]) -> bool {
        let port = self.port.clone();
        let at = self.last.map_or(at, |last| last.max(at));
        let sent = self.to.try_send(Message { port, at, bytes });
        self.gone |= matches!(sent, Err(TrySendError::Disconnected(_)));
        if sent.is_ok() {
            self.last = Some(at);
        }
        sent.is_ok()
    }
    fn pass(&mut self, at: Instant, bytes: [u8; 3]) {
        (self.tap)(&self.port, Some(bytes));
        self.settle(at);
        if self.owed {
            return;
        }
        let [status, key, value] = bytes;
        let on = usize::from(status & 15);
        let held = self.held[on][usize::from(key)];
        // More could not be counted, and no hand plays that.
        if status >> 4 == 9 && value > 0 && held == u8::MAX {
            return;
        }
        if !self.send(at, bytes) {
            self.owed = true;
            return;
        }
        match status >> 4 {
            9 if value > 0 => self.held[on][usize::from(key)] = held + 1,
            8 | 9 => self.held[on][usize::from(key)] = held.saturating_sub(1),
            0xb => {
                if let Some(n) = PEDALS.iter().position(|p| *p == key) {
                    let bit = 1 << n;
                    self.pedals[on] &= !bit;
                    self.pedals[on] |= if value > 0 { bit } else { 0 };
                }
            }
            _ => {}
        }
        (self.wake)();
    }
    fn end(&mut self) {
        (self.tap)(&self.port, None);
        self.owed = true;
        self.settle(Instant::now());
    }
    /// Ends all that is held, as far as there is room.
    fn settle(&mut self, at: Instant) {
        if !self.owed {
            return;
        }
        for on in 0..16 {
            let channel = on as u8;
            for key in 0..128 {
                while self.held[on][key] > 0 {
                    if !self.send(at, [0x80 | channel, key as u8, 64]) {
                        return;
                    }
                    self.held[on][key] -= 1;
                }
            }
            for (n, pedal) in PEDALS.into_iter().enumerate() {
                if self.pedals[on] & 1 << n == 0 {
                    continue;
                }
                if !self.send(at, [0xb0 | channel, pedal, 0]) {
                    return;
                }
                self.pedals[on] &= !(1 << n);
            }
        }
        self.owed = false;
        (self.wake)();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Opening,
    Open,
    /// Why it cannot be played. It is tried again all the time.
    Lost(String),
}
/// What a keyboard's thread shall do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    /// Wait for what the others say.
    Held,
    /// Play. The number changes each time it is switched on.
    On(u64),
    Off,
    /// It has ended and cannot be called back.
    Ended,
}
struct Shared {
    status: Mutex<Status>,
    wish: Mutex<Wish>,
    turns: AtomicU64,
}
impl Shared {
    fn new() -> Self {
        Self {
            status: Mutex::new(Status::Opening),
            wish: Mutex::new(Wish::Held),
            turns: AtomicU64::new(0),
        }
    }
    fn wish(&self) -> MutexGuard<'_, Wish> {
        self.wish.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Keeps a thread that was about to end. Not if it has.
    fn hold(&self) -> bool {
        let mut wish = self.wish();
        if *wish != Wish::Ended {
            *wish = Wish::Held;
        }
        *wish == Wish::Held
    }
    fn begin(&self) {
        self.set(Status::Opening);
        let turn = self.turns.fetch_add(1, Ordering::Relaxed);
        *self.wish() = Wish::On(turn);
    }
    fn off(&self) {
        let mut wish = self.wish();
        if *wish != Wish::Ended {
            *wish = Wish::Off;
        }
    }
    /// What to do next. A thread that `can_end` when switched off cannot be
    /// called back after that.
    fn next(&self, can_end: bool) -> Wish {
        let mut wish = self.wish();
        if *wish == Wish::Off && can_end {
            *wish = Wish::Ended;
        }
        *wish
    }
    fn set(&self, status: Status) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
    fn plays(&self, turn: u64) -> bool {
        *self.wish() == Wish::On(turn)
    }
}

/// The library can panic where a system runs out of something.
fn guarded<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let failed = |_| Err("the MIDI system failed".into());
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(failed)
}
/// Asks on another thread whether a port is still there.
struct Checks {
    ask: SyncSender<()>,
    answer: Receiver<Result<(), String>>,
    asked: Option<Instant>,
    next: Instant,
}
impl Checks {
    fn new(mut watch: Watch) -> Result<(Self, JoinHandle<()>), String> {
        let (ask, asked) = sync_channel(1);
        let (to, answer) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("MIDI check".into())
            .spawn(move || while asked.recv().is_ok() && to.send(guarded(&mut watch)).is_ok() {})
            .map_err(|e| e.to_string())?;
        let checks = Self {
            ask,
            answer,
            asked: None,
            next: Instant::now() + CHECK,
        };
        Ok((checks, thread))
    }
    /// The last answer, if there is a new one. Never waits.
    fn poll(&mut self) -> Result<(), String> {
        match self.answer.try_recv() {
            Ok(said) => {
                (self.asked, self.next) = (None, Instant::now() + CHECK);
                return said;
            }
            Err(TryRecvError::Disconnected) => return Err("the MIDI system failed".into()),
            Err(TryRecvError::Empty) => {}
        }
        match self.asked {
            Some(at) if at.elapsed() >= SILENT => return Err(HANGS.into()),
            None if Instant::now() >= self.next => {
                self.asked = Some(Instant::now());
                let _ = self.ask.try_send(());
            }
            _ => {}
        }
        Ok(())
    }
}
const HANGS: &str = "the MIDI system does not answer";

fn run(source: &dyn Source, shared: &Shared, mut out: Out) {
    let name = out.port.clone();
    let mut checker: Option<JoinHandle<()>> = None;
    loop {
        // A check that hangs has to come back first, so they never pile up.
        let hangs = checker.as_ref().is_some_and(|c| !c.is_finished());
        let turn = match shared.next(!hangs) {
            Wish::On(turn) => turn,
            Wish::Ended => return,
            Wish::Held | Wish::Off => {
                std::thread::sleep(SLICE);
                continue;
            }
        };
        let rest = || {
            let again = Instant::now() + RETRY;
            while shared.plays(turn) && Instant::now() < again {
                std::thread::sleep(SLICE);
            }
        };
        if hangs {
            shared.set(Status::Lost(HANGS.into()));
            rest();
            continue;
        }
        let (to, from) = sync_channel(WAITING);
        let full = Arc::new(AtomicBool::new(false));
        let gate = Gate {
            to,
            full: full.clone(),
        };
        match guarded(|| source.open(&name, gate)) {
            Ok(line) => match Checks::new(line.watch()) {
                Ok((checks, thread)) => {
                    checker = Some(thread);
                    shared.set(Status::Open);
                    let trouble =
                        play(line, checks, &from, &full, &|| shared.plays(turn), &mut out);
                    shared.set(Status::Lost(trouble));
                }
                Err(e) => shared.set(Status::Lost(e)),
            },
            Err(e) => shared.set(Status::Lost(e)),
        }
        rest();
    }
}
/// Plays until the port is gone or no longer wanted, and tells why.
fn play(
    line: Box<dyn Line>,
    mut checks: Checks,
    from: &Receiver<Raw>,
    full: &AtomicBool,
    wanted: &dyn Fn() -> bool,
    out: &mut Out,
) -> String {
    let mut clock = Clock::default();
    let trouble = loop {
        if !wanted() {
            break String::new();
        }
        match from.recv_timeout(SLICE) {
            Ok((stamp, arrived, bytes)) => out.pass(clock.at(stamp, arrived), bytes),
            Err(RecvTimeoutError::Timeout) => out.settle(Instant::now()),
            Err(RecvTimeoutError::Disconnected) => break "the port was closed".into(),
        }
        // What came before the loss counts. After it, a release may be missing.
        if full.swap(false, Ordering::Acquire) {
            for (stamp, arrived, bytes) in from.try_iter().take(WAITING) {
                out.pass(clock.at(stamp, arrived), bytes);
            }
            out.end();
        }
        if let Err(e) = checks.poll() {
            break e;
        }
    };
    for (stamp, arrived, bytes) in from.try_iter().take(WAITING) {
        out.pass(clock.at(stamp, arrived), bytes);
    }
    // Before the port closes, because that can take its time. The application
    // makes room as soon as it listens again.
    out.end();
    while out.owed && !out.gone {
        std::thread::sleep(SLICE);
        out.settle(Instant::now());
    }
    let _ = guarded(|| {
        drop(line);
        Ok(())
    });
    trouble
}

struct Keyboard {
    name: String,
    shared: Arc<Shared>,
}
impl Drop for Keyboard {
    /// Its thread closes the port. Nobody waits for that.
    fn drop(&mut self) {
        self.shared.off();
    }
}

type Work = Box<dyn FnOnce() + Send>;
fn spawn(work: Work) -> std::io::Result<()> {
    let thread = std::thread::Builder::new().name("MIDI input".into());
    thread.spawn(work).map(drop)
}

/// The keyboards that are switched on, and what they play.
pub struct Keyboards {
    source: Arc<dyn Source>,
    wake: Arc<dyn Fn() + Send + Sync>,
    tap: Tap,
    on: Vec<Keyboard>,
    /// Switched off, but a thread is still there. The same one goes on if its
    /// keyboard is wanted again, so threads that hang never pile up.
    old: Vec<Keyboard>,
    to: SyncSender<Message>,
    from: Receiver<Message>,
    spawn: fn(Work) -> std::io::Result<()>,
}
impl Keyboards {
    /// `wake` is called on other threads when there is something to hear.
    pub fn new(source: impl Source, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::tapped(source, wake, Arc::new(|_, _| {}))
    }
    /// The same, with someone who hears everything first.
    pub fn tapped(source: impl Source, wake: impl Fn() + Send + Sync + 'static, tap: Tap) -> Self {
        let (to, from) = sync_channel(HEARD);
        Self {
            source: Arc::new(source),
            wake: Arc::new(wake),
            tap,
            on: vec![],
            old: vec![],
            to,
            from,
            spawn,
        }
    }
    /// Asks for the names of all inputs. The answer comes later, because a
    /// system can take its time.
    pub fn names(&self) -> Receiver<Result<Vec<Found>, String>> {
        let (to, from) = sync_channel(1);
        let (source, wake) = (self.source.clone(), self.wake.clone());
        // Without a thread the answer is a closed channel.
        let _ = std::thread::Builder::new()
            .name("MIDI inputs".into())
            .spawn(move || {
                let _ = to.send(guarded(|| source.names()));
                wake();
            });
        from
    }
    /// The keyboards to play from now on. Those already open stay open. If it
    /// fails, nothing changes. New names mean the ports they were `seen` with.
    pub fn choose(&mut self, names: &[String], seen: &[Found]) -> Result<(), String> {
        self.choose_when(names, seen, || Ok(()))
    }
    /// The same, if `ready` works. It is asked last, when nothing else can fail.
    pub fn choose_when(
        &mut self,
        names: &[String],
        seen: &[Found],
        ready: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if names.len() > MOST {
            return Err(format!("At most {MOST} MIDI inputs can be used at once"));
        }
        self.old.retain(|k| *k.shared.wish() != Wish::Ended);
        let mut new = vec![];
        for name in names {
            if self.status(name).is_some() {
                continue;
            }
            let same = |k: &Keyboard| k.name == *name && k.shared.hold();
            if let Some(at) = self.old.iter().position(same) {
                new.push(self.old.swap_remove(at));
                continue;
            }
            let shared = Arc::new(Shared::new());
            let out = Out {
                port: name.as_str().into(),
                to: self.to.clone(),
                wake: self.wake.clone(),
                tap: self.tap.clone(),
                held: [[0; 128]; 16],
                pedals: [0; 16],
                last: None,
                owed: false,
                gone: false,
            };
            let (source, theirs) = (self.source.clone(), shared.clone());
            // It begins once all the others are there too.
            let work = move || run(&*source, &theirs, out);
            if let Err(e) = (self.spawn)(Box::new(work)) {
                self.retire(new);
                return Err(e.to_string());
            }
            let name = name.clone();
            new.push(Keyboard { name, shared });
        }
        if let Err(e) = ready() {
            self.retire(new);
            return Err(e);
        }
        self.source.expect(names, seen);
        let on = std::mem::take(&mut self.on).into_iter();
        let (on, off) = on.partition(|k| names.contains(&k.name));
        self.on = on;
        self.retire(off);
        for keyboard in &new {
            keyboard.shared.begin();
        }
        self.on.extend(new);
        Ok(())
    }
    fn retire(&mut self, all: Vec<Keyboard>) {
        for keyboard in &all {
            keyboard.shared.off();
        }
        self.old.extend(all);
    }
    /// How a keyboard is doing, if it is switched on.
    pub fn status(&self, name: &str) -> Option<Status> {
        let on = self.on.iter().find(|k| k.name == name)?;
        let status = on.shared.status.lock();
        Some(status.unwrap_or_else(PoisonError::into_inner).clone())
    }
    /// What was played since the last call. Each keyboard's messages are in
    /// order. Those of different keyboards can overlap a little.
    pub fn hear(&self) -> Vec<Message> {
        self.from.try_iter().take(HEARD).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Still;
    impl Source for Still {
        fn names(&self) -> Result<Vec<Found>, String> {
            Ok(vec![])
        }
        fn expect(&self, names: &[String], _: &[Found]) {
            assert!(!names.contains(&"C".to_owned()));
        }
        fn open(&self, _: &str, _: Gate) -> Result<Box<dyn Line>, String> {
            Err("away".into())
        }
    }
    #[test]
    fn a_choice_works_as_a_whole_or_not_at_all() {
        use std::sync::atomic::AtomicUsize;
        static STARTED: AtomicUsize = AtomicUsize::new(0);
        let mut keys = Keyboards::new(Still, || {});
        keys.spawn = |work| match STARTED.fetch_add(1, Ordering::Relaxed) {
            2.. => Err(std::io::Error::other("no more threads")),
            _ => spawn(work),
        };
        keys.choose(&["A".into()], &[]).unwrap();
        let mut b = |saved: Result<(), String>| {
            let chosen = keys.choose_when(&["B".into()], &[], || saved);
            (
                chosen,
                keys.status("A").is_some(),
                keys.status("B").is_some(),
            )
        };
        assert_eq!(b(Err("full".into())), (Err("full".into()), true, false));
        let all = ["B".to_owned(), "C".to_owned()];
        assert!(
            keys.choose_when(&all, &[], || panic!("asked too early"))
                .unwrap_err()
                .contains("no more threads")
        );
        assert!(keys.status("A").is_some());
        assert!(keys.status("B").is_none() && keys.status("C").is_none());
    }
    fn out(room: usize) -> (Out, Receiver<Message>) {
        let (to, from) = sync_channel(room);
        let out = Out {
            port: "A".into(),
            to,
            wake: Arc::new(|| {}),
            tap: Arc::new(|_, _| {}),
            held: [[0; 128]; 16],
            pedals: [0; 16],
            last: None,
            owed: false,
            gone: false,
        };
        (out, from)
    }
    #[test]
    fn every_stroke_of_a_key_ends_and_time_never_goes_back() {
        let (mut out, from) = out(600);
        let start = Instant::now();
        for bytes in [[0x90, 60, 9], [0x90, 60, 9], [0x90, 60, 0], [0x90, 60, 9]] {
            out.pass(start, bytes);
        }
        out.settle(start);
        assert_eq!(from.try_iter().count(), 4);
        out.end();
        let ends: Vec<_> = from.try_iter().collect();
        assert_eq!(ends.len(), 2);
        assert!(ends.iter().all(|m| m.bytes() == [0x80, 60, 64]));
        // One that was played before the ends but passed on after them.
        out.pass(start, [0x90, 61, 9]);
        assert!(from.try_recv().unwrap().at >= ends[1].at);
        out.end();
        // Strokes beyond the count are not heard, so each heard one ends.
        for _ in 0..300 {
            out.pass(start, [0x90, 62, 9]);
        }
        out.end();
        let heard: Vec<_> = from.try_iter().skip(1).collect();
        let on = heard.iter().filter(|m| m.bytes()[0] == 0x90).count();
        assert_eq!((on, heard.len()), (255, 510));
    }

    struct Chance(u64);
    impl Chance {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }
    /// Ten minutes of playing. Gives the median and largest error in
    /// microseconds, and the largest without a clock, which takes the arrival.
    fn simulate(seed: u64, step: u64, drift: f64) -> [f64; 3] {
        let mut chance = Chance(seed);
        let mut clock = Clock::default();
        let start = Instant::now();
        let (mut played, mut errors, mut plain) = (0.5, vec![], 0f64);
        let mut last = start;
        let mut earliest = 0f64;
        while played < 600. {
            // Chords, runs and rests.
            played += match chance.next() {
                n if n < 0.3 => 0.0005,
                n if n < 0.98 => 0.02 + chance.next() * 0.4,
                _ => 5. + chance.next() * 10.,
            };
            let stamp = (7e6 + played * (1. + drift) * 1e6) as u64 / step * step;
            // Usually a fraction of a millisecond, at times a busy system.
            let late = match chance.next() {
                n if n < 0.95 => 0.00005 + chance.next() * 0.0005,
                n if n < 0.995 => chance.next() * 0.005,
                _ => chance.next() * 0.04,
            };
            // One thread hands them over, so they arrive in order.
            earliest = (played + late).max(earliest);
            let at = clock.at(stamp, start + Duration::from_secs_f64(earliest));
            assert!(at >= last && at <= start + Duration::from_secs_f64(earliest));
            last = at;
            let error = at.saturating_duration_since(start).as_secs_f64() - played;
            // The first messages teach it.
            if played > 10. {
                errors.push(error.abs() * 1e6);
                plain = plain.max((earliest - played) * 1e6);
            }
        }
        errors.sort_by(f64::total_cmp);
        [errors[errors.len() / 2], errors[errors.len() - 1], plain]
    }
    #[test]
    fn notes_are_timed_by_their_stamps() {
        // Linux and macOS count microseconds, Windows whole milliseconds.
        for (system, step, middle, most) in
            [("micro", 1, 300., 2000.), ("milli", 1000, 800., 3000.)]
        {
            let mut worst = [0f64; 3];
            for seed in 1..40 {
                for drift in [-50e-6, 0., 50e-6] {
                    let found = simulate(seed * 7919, step, drift);
                    worst = std::array::from_fn(|n| worst[n].max(found[n]));
                }
            }
            println!(
                "{system}: median {:.0}, most {:.0}, by arrival {:.0} µs",
                worst[0], worst[1], worst[2]
            );
            assert!(worst[0] < middle && worst[1] < most, "{system} {worst:?}");
            assert!(worst[2] > 10. * worst[1], "{system} {worst:?}");
        }
    }
    #[test]
    fn a_clock_set_anew_is_followed() {
        let mut clock = Clock::default();
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let close = |a: Instant, b: Instant| {
            let apart = a.max(b) - a.min(b);
            assert!(apart < Duration::from_micros(20), "{apart:?}");
        };
        close(clock.at(5_000_000, after(0)), after(0));
        close(clock.at(5_100_000, after(103)), after(100));
        // Back to zero, as when a counter wraps, and far ahead.
        close(clock.at(0, after(200)), after(200));
        close(clock.at(50_000, after(251)), after(250));
        close(clock.at(u64::MAX, after(300)), after(300));
        close(clock.at(100_000, after(310)), after(310));
        // Nor does it ever go back.
        assert!(clock.at(105_000, after(320)) >= after(310));
    }
    #[test]
    fn only_whole_messages_of_a_channel_count() {
        assert_eq!(channel(&[0x93, 60, 1]), Some([0x93, 60, 1]));
        assert_eq!(channel(&[0xc0, 5]), Some([0xc0, 5, 0]));
        let odd: [&[u8]; 8] = [
            &[],
            &[60, 1],
            &[0x90, 60],
            &[0x90, 60, 128],
            &[0xc0, 5, 0],
            &[0xf8],
            &[0xf0, 1, 0xf7],
            &[0x90, 60, 1, 1],
        ];
        assert!(odd.iter().all(|m| channel(m).is_none()));
    }
}
