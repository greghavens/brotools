//! Keyboards and other instruments that send notes. They have nothing to do
//! with control surfaces, except that a port can serve only one of the two.
//!
//! Every keyboard has a thread of its own, because a port can be slow or stop
//! answering. The MIDI library's callback only notes the time and passes the
//! message on. Nothing here is for an audio thread.
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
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
    /// Takes one message with the port's own time in microseconds. Never waits.
    pub fn arrive(&self, stamp: u64, now: Instant, bytes: &[u8]) {
        let Some(bytes) = channel(bytes) else { return };
        if let Err(TrySendError::Full(_)) = self.to.try_send((stamp, now, bytes)) {
            self.full.store(true, Ordering::Release);
        }
    }
}

/// The ports of a computer, or of a test.
pub trait Source: Send + Sync + 'static {
    /// All inputs, by names that stay the same.
    fn names(&self) -> Result<Vec<String>, String>;
    /// The names that will be opened.
    fn expect(&self, names: &[String]);
    fn open(&self, name: &str, gate: Gate) -> Result<Box<dyn Line>, String>;
}
/// An open port. It closes when dropped.
pub trait Line {
    /// Whether the port is still there.
    fn check(&mut self) -> Result<(), String>;
}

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

/// Passes messages on, and knows which notes the application believes to sound.
struct Out {
    port: Arc<str>,
    to: SyncSender<Message>,
    wake: Arc<dyn Fn() + Send + Sync>,
    held: [u128; 16],
    pedals: [u8; 16],
    /// Something was lost, so all that is held has to end first.
    owed: bool,
    /// Nobody listens any more.
    gone: bool,
}
impl Out {
    fn send(&mut self, at: Instant, bytes: [u8; 3]) -> bool {
        let port = self.port.clone();
        let sent = self.to.try_send(Message { port, at, bytes });
        self.gone |= matches!(sent, Err(TrySendError::Disconnected(_)));
        sent.is_ok()
    }
    fn pass(&mut self, at: Instant, bytes: [u8; 3]) {
        self.settle(at);
        if self.owed {
            return;
        }
        if !self.send(at, bytes) {
            self.owed = true;
            return;
        }
        let [status, key, value] = bytes;
        let on = usize::from(status & 15);
        match status >> 4 {
            9 if value > 0 => self.held[on] |= 1 << key,
            8 | 9 => self.held[on] &= !(1 << key),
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
            while self.held[on] != 0 {
                let key = self.held[on].trailing_zeros() as u8;
                if !self.send(at, [0x80 | channel, key, 64]) {
                    return;
                }
                self.held[on] &= !(1 << key);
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
struct Shared {
    status: Mutex<Status>,
    stop: AtomicBool,
}
impl Shared {
    fn set(&self, status: Status) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// The library can panic where a system runs out of something.
fn guarded<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let failed = |_| Err("the MIDI system failed".into());
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(failed)
}
fn run(source: &dyn Source, shared: &Shared, mut out: Out) {
    let name = out.port.clone();
    while !shared.stopped() {
        let (to, from) = sync_channel(WAITING);
        let full = Arc::new(AtomicBool::new(false));
        let gate = Gate {
            to,
            full: full.clone(),
        };
        match guarded(|| source.open(&name, gate)) {
            Ok(line) => {
                shared.set(Status::Open);
                let trouble = play(line, &from, &full, shared, &mut out);
                shared.set(Status::Lost(trouble));
            }
            Err(e) => shared.set(Status::Lost(e)),
        }
        let again = Instant::now() + RETRY;
        while !shared.stopped() && Instant::now() < again {
            out.settle(Instant::now());
            std::thread::sleep(SLICE);
        }
    }
    // Notes end even if the application has not listened for a while.
    while out.owed && !out.gone {
        std::thread::sleep(SLICE);
        out.settle(Instant::now());
    }
}
/// Plays until the port is gone or no longer wanted, and tells why.
fn play(
    mut line: Box<dyn Line>,
    from: &Receiver<Raw>,
    full: &AtomicBool,
    shared: &Shared,
    out: &mut Out,
) -> String {
    let mut clock = Clock::default();
    let mut next = Instant::now() + CHECK;
    let trouble = loop {
        if shared.stopped() {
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
        if Instant::now() >= next {
            if let Err(e) = guarded(|| line.check()) {
                break e;
            }
            next = Instant::now() + CHECK;
        }
    };
    for (stamp, arrived, bytes) in from.try_iter().take(WAITING) {
        out.pass(clock.at(stamp, arrived), bytes);
    }
    // Before the port closes, because that can take its time.
    out.end();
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
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// The keyboards that are switched on, and what they play.
pub struct Keyboards {
    source: Arc<dyn Source>,
    wake: Arc<dyn Fn() + Send + Sync>,
    on: Vec<Keyboard>,
    to: SyncSender<Message>,
    from: Receiver<Message>,
}
impl Keyboards {
    /// `wake` is called on other threads when there is something to hear.
    pub fn new(source: impl Source, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (to, from) = sync_channel(HEARD);
        Self {
            source: Arc::new(source),
            wake: Arc::new(wake),
            on: vec![],
            to,
            from,
        }
    }
    /// Asks for the names of all inputs. The answer comes later, because a
    /// system can take its time.
    pub fn names(&self) -> Receiver<Result<Vec<String>, String>> {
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
    /// The keyboards to play from now on. Those already open stay open.
    pub fn choose(&mut self, names: &[String]) -> Result<(), String> {
        if names.len() > MOST {
            return Err(format!("At most {MOST} MIDI inputs can be used at once"));
        }
        self.source.expect(names);
        self.on.retain(|k| names.contains(&k.name));
        for name in names {
            if self.status(name).is_some() {
                continue;
            }
            let shared = Arc::new(Shared {
                status: Mutex::new(Status::Opening),
                stop: AtomicBool::new(false),
            });
            let out = Out {
                port: name.as_str().into(),
                to: self.to.clone(),
                wake: self.wake.clone(),
                held: [0; 16],
                pedals: [0; 16],
                owed: false,
                gone: false,
            };
            let (source, theirs) = (self.source.clone(), shared.clone());
            std::thread::Builder::new()
                .name("MIDI input".into())
                .spawn(move || run(&*source, &theirs, out))
                .map_err(|e| e.to_string())?;
            let name = name.clone();
            self.on.push(Keyboard { name, shared });
        }
        Ok(())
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
