//! What a take needs from the output stream: where playback began on a shared
//! clock, and a path for monitored inputs. No side ever waits for the other.
use super::*;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Release},
};

type Frame = [f32; 2];
const ANCHORS: usize = 64;
/// Longer reported latencies are driver faults.
const LATENCY: Duration = Duration::from_secs(2);

/// When frame zero of a stream crossed the converter, estimated once per
/// callback. The median ignores late wake-ups and startup outliers.
struct Anchors {
    slots: [AtomicU64; ANCHORS],
    count: AtomicUsize,
    settled: AtomicBool,
}
impl Default for Anchors {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU64::new(0)),
            count: AtomicUsize::new(0),
            settled: AtomicBool::new(false),
        }
    }
}
impl Anchors {
    /// Each stream has one callback, so one writer.
    fn note(&self, nanos: i64) {
        let n = self.count.load(Relaxed);
        if let Some(slot) = self.slots.get(n) {
            slot.store(nanos as u64, Relaxed);
            self.count.store(n + 1, Release);
        }
        if n + 1 >= ANCHORS {
            self.settle();
        }
    }
    fn settle(&self) {
        self.settled.store(true, Release);
    }
    fn median(&self) -> Option<i64> {
        let count = self.count.load(Acquire);
        let mut seen = self.slots[..count]
            .iter()
            .map(|s| s.load(Relaxed) as i64)
            .collect::<Vec<_>>();
        seen.sort_unstable();
        seen.get(count / 2).copied()
    }
}

/// Relates both streams through the computer's monotonic clock. CPAL's own
/// instants start from a different zero in every ALSA stream.
pub struct Clock {
    base: Instant,
    rate: u32,
    /// Frames by which plug-ins delay what is heard.
    delay: u64,
    input: Anchors,
    output: Anchors,
    played: AtomicU64,
    moved: AtomicU64,
}
impl Clock {
    pub fn new(rate: u32, delay: u64) -> Self {
        Self {
            base: Instant::now(),
            rate,
            delay,
            input: Anchors::default(),
            output: Anchors::default(),
            played: AtomicU64::new(0),
            moved: AtomicU64::new(u64::MAX),
        }
    }
    fn note(&self, side: &Anchors, frame: u64, now: Instant, ahead: i64) {
        if side.settled.load(Relaxed) {
            return;
        }
        // Later estimates would mix in drift against the computer's clock.
        if frame > 2 * u64::from(self.rate) {
            side.settle();
            return;
        }
        let now = now.saturating_duration_since(self.base).as_nanos() as i64;
        let elapsed = (frame * 1_000_000_000 / u64::from(self.rate)) as i64;
        side.note(now + ahead - elapsed);
    }
    /// `frame` was captured `latency` before `now`.
    pub fn captured(&self, frame: u64, now: Instant, latency: Duration) {
        self.note(&self.input, frame, now, -nanos(latency));
    }
    /// The next `count` frames will be heard `latency` after `now`.
    fn playing(&self, count: usize, now: Instant, latency: Duration) {
        let frame = self.played.load(Relaxed);
        self.note(&self.output, frame, now, nanos(latency));
        self.played.store(frame + count as u64, Relaxed);
    }
    pub fn settled(&self) -> bool {
        self.input.settled.load(Acquire) && self.output.settled.load(Acquire)
    }
    /// Captured frames that precede the first heard timeline frame.
    pub fn lead(&self) -> Option<i64> {
        let gap = self.output.median()? - self.input.median()?;
        let frames = i128::from(gap) * i128::from(self.rate);
        let rounded = (frames + 500_000_000).div_euclid(1_000_000_000);
        Some(rounded as i64 + self.delay as i64)
    }
    /// Frames heard before a pause, stop or seek, which ends the take.
    pub fn span(&self) -> u64 {
        match self.moved.load(Acquire) {
            u64::MAX => u64::MAX,
            played => played.saturating_sub(self.delay),
        }
    }
}
fn nanos(latency: Duration) -> i64 {
    latency.min(LATENCY).as_nanos() as i64
}

/// The output callback's end of an overdub.
pub struct Tap {
    pub clock: Arc<Clock>,
    pub monitor: MonitorOut,
}
impl Tap {
    pub fn begin(&mut self, count: usize, now: Instant, latency: Duration) {
        self.clock.playing(count, now, latency);
        self.monitor.begin(count);
    }
    /// Call before `begin` when the transport leaves its straight run.
    pub fn moved(&self) {
        let at = self.clock.played.load(Relaxed);
        let _ = self
            .clock
            .moved
            .compare_exchange(u64::MAX, at, Release, Relaxed);
    }
}

/// Monitored inputs, mixed to stereo by the input callback.
pub fn monitor(rate: u32) -> (MonitorIn, MonitorOut) {
    let (sender, queue) = RingBuffer::new(rate as usize);
    let block = Arc::new(AtomicUsize::new(0));
    let sender = MonitorIn {
        queue: sender,
        block: block.clone(),
    };
    let receiver = MonitorOut {
        queue,
        block,
        cushion: 0,
        flowing: false,
    };
    (sender, receiver)
}
pub struct MonitorIn {
    queue: Producer<Frame>,
    block: Arc<AtomicUsize>,
}
impl MonitorIn {
    pub fn push(&mut self, count: usize, frames: impl Iterator<Item = Frame>) {
        self.block.fetch_max(count, Relaxed);
        // A stalled output loses monitoring, never the take.
        let room = count.min(self.queue.slots());
        if let Ok(chunk) = self.queue.write_chunk_uninit(room) {
            chunk.fill_from_iter(frames);
        }
    }
}
pub struct MonitorOut {
    queue: Consumer<Frame>,
    block: Arc<AtomicUsize>,
    /// Extra frames held back, grown one input block per dropout. A driver
    /// that runs both directions in step never needs any.
    cushion: usize,
    flowing: bool,
}
impl MonitorOut {
    fn begin(&mut self, count: usize) {
        let block = self.block.load(Relaxed);
        let ready = self.queue.slots();
        if self.flowing && ready < count {
            self.flowing = false;
            self.cushion = (self.cushion + block).min(self.queue.buffer().capacity() / 4);
        }
        if !self.flowing {
            self.flowing = ready >= count + self.cushion && ready > 0;
        }
        let most = count + self.cushion + if self.flowing { block } else { 2 * block };
        if ready > most
            && let Ok(stale) = self.queue.read_chunk(ready - most)
        {
            stale.commit_all();
        }
    }
    pub fn mix(&mut self, out: &mut [Frame]) {
        if !self.flowing {
            return;
        }
        for frame in out {
            let Ok(live) = self.queue.pop() else { return };
            frame[0] += live[0];
            frame[1] += live[1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Callbacks in virtual time, with late wake-ups and a drifting converter.
    fn measure(rate: u32, block: u64, input_late: f64, output_late: f64, shift: f64) -> i64 {
        let clock = Clock::new(rate, 0);
        let real = f64::from(rate) * (1. + 50e-6);
        let jitter = |n: u64| [0., 40e-6, 15e-6, if n < 3 { 9e-3 } else { 90e-6 }][n as usize % 4];
        for n in 0..400u64 {
            let first = (n * block) as f64 / real;
            let done = first + block as f64 / real;
            let at = |s: f64| clock.base + Duration::from_secs_f64(s);
            // A driver reports how old the first frame is when it calls.
            let late = Duration::from_secs_f64(block as f64 / real + input_late);
            clock.captured(n * block, at(done + input_late + jitter(n)), late);
            let ahead = Duration::from_secs_f64(output_late);
            clock.playing(block as usize, at(shift + first + jitter(n + 1)), ahead);
        }
        assert!(clock.settled());
        clock.lead().unwrap()
    }
    #[test]
    fn placement_survives_jitter_drift_and_reported_latency() {
        for rate in [44100, 48000, 88200, 96000, 176400, 192000] {
            for block in [16, 64, 1024] {
                let lead = measure(rate, block, 0.0015, 0.004, 0.03);
                let expected = 0.034 * f64::from(rate);
                let error = (lead as f64 - expected).abs() / f64::from(rate);
                assert!(error < 60e-6, "{rate} Hz, {block} frames, {error} s");
            }
        }
    }
    #[test]
    fn plugin_delay_and_a_seek_bound_the_take() {
        let clock = Arc::new(Clock::new(48000, 100));
        let (_, monitor) = monitor(48000);
        let mut tap = Tap {
            clock: clock.clone(),
            monitor,
        };
        clock.captured(0, clock.base, Duration::ZERO);
        assert_eq!(clock.lead(), None);
        tap.begin(480, clock.base, Duration::from_millis(10));
        assert_eq!(clock.lead(), Some(580));
        assert_eq!(clock.span(), u64::MAX);
        tap.moved();
        tap.begin(480, clock.base, Duration::from_millis(10));
        tap.moved();
        assert_eq!(clock.span(), 380);
    }
    #[test]
    fn monitoring_adds_no_delay_in_step_and_recovers_from_a_dropout() {
        let (mut input, mut output) = monitor(48000);
        let mut next = 0f32;
        let mut send = |input: &mut MonitorIn, count: usize| {
            let from = next;
            next += count as f32;
            input.push(count, (0..count).map(|i| [from + i as f32 + 1.; 2]));
        };
        let take = |output: &mut MonitorOut| {
            let mut block = [[0.; 2]; 64];
            output.begin(64);
            output.mix(&mut block);
            block
        };
        send(&mut input, 64);
        assert_eq!(take(&mut output)[63], [64.; 2]);
        // Nothing arrives in time, so the next blocks wait for a cushion.
        assert_eq!(take(&mut output), [[0.; 2]; 64]);
        send(&mut input, 64);
        assert_eq!(take(&mut output), [[0.; 2]; 64]);
        send(&mut input, 64);
        assert_eq!(take(&mut output)[0], [65.; 2]);
        assert_eq!(take(&mut output)[0], [129.; 2]);
        // An output that stalls resumes near the present.
        for _ in 0..50 {
            send(&mut input, 64);
        }
        assert!(take(&mut output)[63][0] > next - 200.);
    }
}
