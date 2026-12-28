//! What a take needs from the output stream: where playback began on a shared
//! clock, and a path for monitored inputs. No side ever waits for the other.
use super::*;
use retime::Warp;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{
    AtomicUsize,
    Ordering::{AcqRel, Acquire, Release},
};

type Frame = [f32; 2];
const ANCHORS: usize = 64;
/// Frames between two gaps that are worth timing.
const LEAST: u64 = 16;
/// Longer reported latencies are driver faults.
const LATENCY: Duration = Duration::from_secs(2);

/// The latest estimates of when frame zero crossed the converter.
struct Recent {
    slots: [AtomicU64; ANCHORS],
    noted: AtomicU64,
    /// Frames of the first and last estimate.
    base: AtomicU64,
    last: AtomicU64,
}
impl Default for Recent {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU64::new(0)),
            noted: AtomicU64::new(0),
            base: AtomicU64::new(0),
            last: AtomicU64::new(0),
        }
    }
}
impl Recent {
    fn note(&self, frame: u64, nanos: i64) {
        let noted = self.noted.load(Relaxed);
        if noted == 0 {
            self.base.store(frame, Relaxed);
        }
        self.slots[noted as usize % ANCHORS].store(nanos as u64, Relaxed);
        self.last.store(frame, Relaxed);
        self.noted.store(noted + 1, Release);
    }
    /// Their median, and the frame it belongs to.
    fn middle(&self) -> Option<(f64, f64)> {
        let noted = self.noted.load(Acquire);
        let held = noted.min(ANCHORS as u64);
        let zero = median(&self.slots[..held as usize])? as f64;
        // Blocks are even, so the ones held cover a known share.
        let share = (held - 1) as f64 / 2. / (noted - 1).max(1) as f64;
        let last = self.last.load(Relaxed) as f64;
        let ran = last - self.base.load(Relaxed) as f64;
        Some((last - ran * share, zero))
    }
}

/// One stretch without gaps: its first estimates, which place a take, and its
/// latest, which show how far the converter drifts. Lost frames would pass for
/// drift, so neither reaches across a gap.
struct Run {
    slots: [AtomicU64; ANCHORS],
    count: AtomicUsize,
    /// Frames of the first and last estimate.
    from: AtomicU64,
    until: AtomicU64,
    settled: AtomicBool,
    whole: Recent,
    /// Frame of the gap that ended it.
    gap: AtomicU64,
    /// It began after a gap.
    resumed: AtomicBool,
}
impl Default for Run {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU64::new(0)),
            count: AtomicUsize::new(0),
            from: AtomicU64::new(0),
            until: AtomicU64::new(0),
            settled: AtomicBool::new(false),
            whole: Recent::default(),
            gap: AtomicU64::new(u64::MAX),
            resumed: AtomicBool::new(false),
        }
    }
}
impl Run {
    /// Begin again after a gap.
    fn resume(&self) {
        self.count.store(0, Release);
        self.whole.noted.store(0, Release);
        self.gap.store(u64::MAX, Release);
        self.resumed.store(true, Release);
        self.settled.store(false, Release);
    }
    fn end(&self, frame: u64) {
        let _ = self.gap.compare_exchange(u64::MAX, frame, Release, Relaxed);
    }
    /// The first gap at or after `start`. One soon after it may have moved the
    /// take to this run.
    fn gap(&self, start: i64) -> u64 {
        let from = self.from.load(Relaxed);
        if self.resumed.load(Acquire) && from as i64 > start {
            return from;
        }
        self.gap.load(Acquire)
    }
    fn note(&self, frame: u64, nanos: i64, window: u64) {
        if self.gap.load(Acquire) == u64::MAX {
            self.whole.note(frame, nanos);
        }
        if self.settled.load(Relaxed) {
            return;
        }
        let n = self.count.load(Relaxed);
        if n == 0 {
            self.from.store(frame, Relaxed);
        }
        let late = frame - self.from.load(Relaxed) > window;
        if !late {
            self.slots[n].store(nanos as u64, Relaxed);
            self.until.store(frame, Relaxed);
            self.count.store(n + 1, Release);
        }
        if late || n + 1 == ANCHORS {
            self.settled.store(true, Release);
        }
    }
    fn zero(&self) -> Option<i64> {
        median(&self.slots[..self.count.load(Acquire)])
    }
    /// Nanoseconds each frame gains on the nominal rate, and the estimate for
    /// frame zero that follows. Needs a few seconds of audio.
    fn line(&self, rate: u32) -> Option<(f64, f64)> {
        if self.whole.noted.load(Acquire) < 2 * ANCHORS as u64 {
            return None;
        }
        let from = (self.from.load(Relaxed) + self.until.load(Relaxed)) as f64 / 2.;
        let (to, zero) = self.whole.middle()?;
        if to - from < 2. * f64::from(rate) {
            return None;
        }
        let first = self.zero()? as f64;
        let slope = (zero - first) / (to - from);
        Some((first - slope * from, slope))
    }
}

/// When frame zero of a stream crossed the converter, estimated once per
/// callback. Medians ignore late wake-ups and startup outliers.
struct Anchors {
    /// Enough that every gap that could move the start of a take has its own.
    runs: Box<[Run]>,
    /// The run being timed, counted from the first. They reuse their places.
    current: AtomicUsize,
    /// The latest since the last gap.
    recent: Recent,
    /// A gap the callback has yet to act on.
    broken: AtomicBool,
}
fn median(slots: &[AtomicU64]) -> Option<i64> {
    let mut seen = slots
        .iter()
        .map(|s| s.load(Relaxed) as i64)
        .collect::<Vec<_>>();
    seen.sort_unstable();
    seen.get(slots.len() / 2).copied()
}
impl Anchors {
    /// Gaps open runs until 150 ms after the start of a take, and none is under
    /// `LEAST` frames, so what this forgets came well before the start.
    fn new(rate: u32) -> Self {
        Self {
            runs: (0..=u64::from(rate) / (5 * LEAST))
                .map(|_| Run::default())
                .collect(),
            current: AtomicUsize::new(0),
            recent: Recent::default(),
            broken: AtomicBool::new(false),
        }
    }
    fn at(&self, run: usize) -> &Run {
        &self.runs[run % self.runs.len()]
    }
    /// Each stream has one callback, so one writer. A gap opens a run unless
    /// it is too late to move the start of the take. Tells whether it did.
    fn note(&self, frame: u64, nanos: i64, window: u64, late: bool) -> bool {
        let mut run = self.current.load(Relaxed);
        let broken = self.broken.swap(false, AcqRel);
        if broken {
            self.recent.noted.store(0, Release);
            self.at(run).end(frame);
            self.at(run).settled.store(true, Release);
            if !late {
                // Next to nothing between two gaps gives up its place.
                let held = frame - self.at(run).from.load(Relaxed);
                run += usize::from(held >= LEAST);
                self.at(run).resume();
            }
        }
        self.at(run).note(frame, nanos, window);
        self.current.store(run, Release);
        self.recent.note(frame, nanos);
        broken && !late
    }
    fn miss(&self, frame: u64) {
        let run = self.at(self.current.load(Acquire));
        // Nothing is lost before the stream has begun.
        if run.count.load(Acquire) == 0 {
            return;
        }
        run.end(frame);
        self.broken.store(true, Release);
    }
    /// The run that times most of a take, which starts and ends at the frames
    /// `ends` gives for an estimate of frame zero. A gap soon after the start
    /// moves nearly all of it. One past the end moves nothing.
    fn run(&self, slack: u64, ends: impl Fn(i64) -> (i64, i64)) -> Option<&Run> {
        let last = self.current.load(Acquire);
        let oldest = last.saturating_sub(self.runs.len() - 1);
        let mut run = self.at(oldest);
        for next in (oldest + 1..=last).map(|n| self.at(n)) {
            let (start, end) = ends(run.zero()?);
            let gap = next.from.load(Relaxed) as i64;
            if gap > start.saturating_add(slack as i64) || gap >= end {
                break;
            }
            run = next;
        }
        Some(run)
    }
}

/// Relates both streams through the computer's monotonic clock. CPAL's own
/// instants start from a different zero in every ALSA stream.
pub struct Clock {
    base: Instant,
    rate: u32,
    /// Frames by which plug-ins delay what is heard.
    delay: u64,
    /// Input and output may run on converters that drift apart.
    pub independent: bool,
    input: Anchors,
    output: Anchors,
    played: AtomicU64,
    /// Earliest estimate of when the first timeline frame is heard. It starts
    /// again when a stall delays that frame.
    audible: AtomicU64,
    /// Timeline frames the take is planned to cover.
    planned: AtomicU64,
    moved: AtomicU64,
    lost: AtomicU64,
}
impl Clock {
    pub fn new(rate: u32, delay: u64, independent: bool) -> Self {
        Self {
            base: Instant::now(),
            rate,
            delay,
            independent,
            input: Anchors::new(rate),
            output: Anchors::new(rate),
            played: AtomicU64::new(0),
            audible: AtomicU64::new(u64::MAX),
            planned: AtomicU64::new(u64::MAX),
            moved: AtomicU64::new(u64::MAX),
            lost: AtomicU64::new(u64::MAX),
        }
    }
    /// Frames to reserve beside a take of `total` for what is captured before
    /// playback is heard, and for drift.
    pub fn spare(&self, total: u64) -> u64 {
        let drift = if self.independent { total / 500 } else { 0 };
        5 * u64::from(self.rate) + self.delay + drift
    }
    fn since(&self, now: Instant) -> i64 {
        now.saturating_duration_since(self.base).as_nanos() as i64
    }
    /// When frame zero passed, if `frame` passes `ahead` after `now`.
    fn zero(&self, frame: u64, now: Instant, ahead: i64) -> i64 {
        let elapsed = u128::from(frame) * 1_000_000_000 / u128::from(self.rate);
        self.since(now) + ahead - elapsed as i64
    }
    /// Later first estimates would mix in drift.
    fn window(&self) -> u64 {
        2 * u64::from(self.rate)
    }
    /// `frame` was captured `latency` before `now`.
    pub fn captured(&self, frame: u64, now: Instant, latency: Duration) {
        let ahead = -nanos(latency);
        let at = u64::try_from(self.since(now) + ahead).unwrap_or(0);
        // The estimate of the start can be off, so leave room.
        // Until playback is past its start, a stall can still delay it.
        let fixed = self.fixed(self.played.load(Acquire));
        let late = fixed && at >= self.audible.load(Acquire).saturating_add(150_000_000);
        let zero = self.zero(frame, now, ahead);
        self.input.note(frame, zero, self.window(), late);
    }
    /// The next `count` frames will be heard `latency` after `now`.
    fn playing(&self, count: usize, now: Instant, latency: Duration) {
        let frame = self.played.load(Relaxed);
        let zero = self.zero(frame, now, nanos(latency));
        let late = self.fixed(frame);
        let again = self.output.note(frame, zero, self.window(), late);
        // The first timeline frame follows the plug-in delay.
        let delay = self.delay.saturating_mul(1_000_000_000) / u64::from(self.rate);
        let start = u64::try_from(zero).unwrap_or(0).saturating_add(delay);
        let known = if again {
            u64::MAX
        } else {
            self.audible.load(Relaxed)
        };
        self.audible.store(start.min(known), Release);
        // Whoever sees these frames also sees the timing noted for them.
        self.played.store(frame + count as u64, Release);
    }
    /// A stall of the output after `played` frames leaves the start alone.
    fn fixed(&self, played: u64) -> bool {
        let total = self.planned.load(Relaxed);
        played > self.delay + self.slack() || played >= self.delay.saturating_add(total)
    }
    /// A gap this soon after the start moves nearly the whole take.
    fn slack(&self) -> u64 {
        u64::from(self.rate / 20)
    }
    pub fn plan(&self, total: u64) {
        self.planned.store(total, Relaxed);
    }
    /// The output run that places a take of `total`.
    fn heard(&self, total: u64) -> Option<&Run> {
        let delay = self.delay as i64;
        let end = delay.saturating_add_unsigned(total);
        self.output.run(self.slack(), |_| (delay, end))
    }
    /// The input and output runs that place the take.
    fn runs(&self) -> Option<(&Run, &Run)> {
        let total = self.planned.load(Relaxed).min(self.span());
        let output = self.heard(total)?;
        let heard = output.zero()?;
        let input = self.input.run(self.slack(), |taken| {
            let lead = self.frames(heard - taken) + self.delay as i64;
            (lead, lead.saturating_add_unsigned(total))
        })?;
        Some((input, output))
    }
    pub fn settled(&self) -> bool {
        let done = |(input, output): (&Run, &Run)| {
            input.settled.load(Acquire) && output.settled.load(Acquire)
        };
        self.runs().is_some_and(done)
    }
    fn frames(&self, nanos: i64) -> i64 {
        let frames = i128::from(nanos) * i128::from(self.rate);
        (frames + 500_000_000).div_euclid(1_000_000_000) as i64
    }
    /// Captured frames that precede the first heard timeline frame.
    pub fn lead(&self) -> Option<i64> {
        let (input, output) = self.runs()?;
        let gap = output.zero()? - input.zero()?;
        Some(self.frames(gap) + self.delay as i64)
    }
    /// How capture ran against playback, once both have run long enough.
    pub fn warp(&self) -> Option<Warp> {
        if !self.independent {
            return None;
        }
        let (input, output) = self.runs()?;
        let ((heard, slow), (taken, fast)) = (output.line(self.rate)?, input.line(self.rate)?);
        let rate = f64::from(self.rate) / 1e9;
        let origin = (heard - taken) * rate / (1. + fast * rate);
        let step = (1. + slow * rate) / (1. + fast * rate);
        let lead = origin.round() as i64;
        // Playback frame zero, then the plug-in delay counted in its frames.
        Some(Warp {
            origin: origin + self.delay as f64 * step,
            lead: lead + self.delay as i64,
            step,
        })
    }
    /// Captured frames by the time `span` timeline frames were heard.
    pub fn captured_by(&self, span: u64) -> Option<u64> {
        let end = span.saturating_add_signed(self.lead()?);
        if !self.independent {
            return Some(end);
        }
        // A corrected copy must reach the last frame, by an estimate that
        // can still shift a little.
        let last = match self.warp().filter(Warp::plausible) {
            Some(w) => (w.origin + span as f64 * w.step).ceil() as u64,
            // Until then, allow for the most that would be corrected.
            None => end.saturating_add(span / 500),
        };
        Some(end.max(last).saturating_add(u64::from(self.rate / 200)))
    }
    /// The output has been given the first `span` timeline frames. Until then
    /// a gap could still delay them.
    pub fn given(&self, span: u64) -> bool {
        self.played.load(Acquire) >= span.saturating_add(self.delay)
    }
    /// The input dropped audio after `frame` captured frames.
    pub fn missed_input(&self, frame: u64) {
        self.input.miss(frame);
    }
    /// The output ran dry after what it was given so far.
    pub fn missed_output(&self) {
        self.output.miss(self.played.load(Relaxed));
    }
    /// A gap lies in the first `heard` timeline frames, or in the first
    /// `read` captured ones.
    pub fn gaps(&self, heard: u64, read: u64) -> bool {
        let read = i64::try_from(read).unwrap_or(i64::MAX);
        self.lead().is_some_and(|l| self.broken(heard, l..read))
    }
    /// The same for a take that needs only the captured frames `read`.
    pub fn broken(&self, heard: u64, read: std::ops::Range<i64>) -> bool {
        let given = heard.saturating_add(self.delay);
        let Some((input, output)) = self.runs() else {
            return false;
        };
        let missed = i64::try_from(input.gap(read.start)).unwrap_or(i64::MAX);
        missed < read.end || output.gap(self.delay as i64) < given
    }
    /// A gap came before the drift could be measured.
    pub fn unmeasured(&self) -> bool {
        self.independent && self.warp().is_none() && self.gaps(u64::MAX, u64::MAX)
    }
    /// The output device failed. What it had not yet played was never heard.
    pub fn lose(&self, now: Instant) {
        let at = self.since(now) as u64;
        let _ = self.lost.compare_exchange(u64::MAX, at, Release, Relaxed);
    }
    pub fn lost(&self) -> bool {
        self.lost.load(Acquire) != u64::MAX
    }
    /// The failure cut short a take that would have ended after `total`.
    pub fn cut(&self, total: u64) -> bool {
        let moved = self.moved.load(Acquire).saturating_sub(self.delay);
        self.lost() && self.span() < total.min(moved)
    }
    /// Frames heard before a pause, stop, seek or failure ended the take.
    pub fn span(&self) -> u64 {
        let mut heard = self.moved.load(Acquire);
        let lost = self.lost.load(Acquire);
        if lost != u64::MAX {
            let period = 1e9 / f64::from(self.rate);
            let run = self.heard(self.planned.load(Relaxed));
            let slope = run.and_then(|r| r.line(self.rate)).map_or(0., |l| l.1);
            // Count from the latest estimates. Without any since a gap, all
            // that was played before it had been heard.
            let ran = self.output.recent.middle().map_or(f64::MAX, |(at, zero)| {
                at + (lost as f64 - zero - at * period) / (period + slope)
            });
            // What came before the last gap was all heard.
            let ran = ran.max(self.output.recent.base.load(Relaxed) as f64);
            heard = heard.min(self.played.load(Acquire)).min(ran.round() as u64);
        }
        match heard {
            u64::MAX => heard,
            _ => heard.saturating_sub(self.delay),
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
        let clock = Clock::new(rate, 0, false);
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
        let clock = Arc::new(Clock::new(48000, 100, false));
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
    fn separate_converters_are_related_over_ten_minutes() {
        // Input 80 ppm fast, output 40 ppm slow, uneven block sizes.
        let clock = Clock::new(48000, 100, true);
        let (fast, slow) = (48000. * (1. + 80e-6), 48000. * (1. - 40e-6));
        let at = |s: f64| clock.base + Duration::from_secs_f64(s);
        let late = |n: u64| (n * 7919 % 101) as f64 * 1e-6;
        for n in 0..(600 * 48000 / 256) {
            let time = (n * 256) as f64 / fast;
            clock.captured(
                n * 256,
                at(time + 0.01 + late(n)),
                Duration::from_millis(10),
            );
        }
        for n in 0..(600 * 48000 / 480) {
            let time = 0.25 + (n * 480) as f64 / slow;
            clock.playing(
                480,
                at(time - 0.02 + late(n + 7)),
                Duration::from_millis(20),
            );
        }
        let warp = clock.warp().unwrap();
        assert!((warp.step - fast / slow).abs() < 0.05e-6, "{warp:?}");
        let heard = 0.25 * fast + 100. * fast / slow;
        assert!((warp.origin - heard).abs() < 3., "{warp:?} {heard}");
        // Five milliseconds are spare.
        let end = clock.captured_by(28_000_000).unwrap() as f64 - 240.;
        let wanted = heard + 28e6 * fast / slow;
        assert!((end - wanted).abs() < 5., "{end} {wanted}");
    }
    #[test]
    fn a_gap_neither_bends_the_fit_nor_hides_a_loss() {
        let clock = Clock::new(48000, 0, true);
        let at = |s: f64| clock.base + Duration::from_secs_f64(s);
        let run = |from: u64, to: u64, late: f64| {
            for n in from..to {
                let time = (n * 480) as f64 / 48000. + late;
                clock.captured(n * 480, at(time), Duration::ZERO);
                clock.playing(480, at(time), Duration::ZERO);
            }
        };
        run(0, 1000, 0.);
        let before = clock.warp().unwrap();
        assert!((before.step - 1.).abs() < 1e-9 && !clock.gaps(480_000, 480_000));
        clock.missed_input(480_000);
        clock.missed_output();
        // Both streams stood still for a tenth of a second.
        run(1000, 1200, 0.1);
        assert_eq!(clock.warp(), Some(before));
        assert!(!clock.gaps(480_000, 480_000) && !clock.unmeasured());
        assert!(clock.gaps(480_001, 480_000) && clock.gaps(480_000, 480_001));
        clock.lose(at(11.6));
        assert_eq!(clock.span(), 552_000);
    }
    #[test]
    fn a_loss_soon_after_a_gap_counts_from_the_gap() {
        for resumed in [0u64, 1, 10] {
            let clock = Clock::new(48000, 0, true);
            let at = |s: f64| clock.base + Duration::from_secs_f64(s);
            let play = |n: u64, late: f64| {
                clock.playing(480, at(n as f64 / 100. + late), Duration::ZERO);
            };
            (0..1000).for_each(|n| play(n, 0.));
            clock.missed_output();
            (1000..1000 + resumed).for_each(|n| play(n, 0.1));
            clock.lose(at(10.15));
            let heard = if resumed == 10 {
                482_400
            } else {
                480_000 + 480 * resumed
            };
            assert_eq!(clock.span(), heard);
        }
    }
    #[test]
    fn a_gap_moves_placement_only_at_the_very_start() {
        // Playback stands still for 50 ms before the given block.
        let lead = |broken: u64| {
            let clock = Clock::new(48000, 0, false);
            let at = |s: f64| clock.base + Duration::from_secs_f64(s);
            clock.missed_output();
            for n in 0..200 {
                let time = n as f64 / 100.;
                clock.captured(n * 480, at(time), Duration::ZERO);
                if n == broken {
                    clock.missed_output();
                }
                let late = if n < broken { 0. } else { 0.05 };
                clock.playing(480, at(time + late), Duration::ZERO);
            }
            clock.lead().unwrap()
        };
        assert_eq!((lead(2), lead(10), lead(500)), (2400, 0, 0));
    }
    #[test]
    fn a_gap_after_the_estimates_settled_moves_a_long_take() {
        let clock = Clock::new(48000, 0, false);
        let at = |s: f64| clock.base + Duration::from_secs_f64(s);
        for n in 0..300 {
            // The 64th block settles the first estimates.
            if n == 64 {
                clock.missed_output();
            }
            let time = (n * 32) as f64 / 48000.;
            let late = if n < 64 { 0. } else { 0.05 };
            clock.captured(n * 32, at(time), Duration::ZERO);
            clock.playing(32, at(time + late), Duration::ZERO);
            assert_eq!(clock.lead(), Some(if n < 64 { 0 } else { 2400 }));
        }
        assert!(clock.settled());
    }
    #[test]
    fn a_gap_at_the_end_of_a_short_pass_moves_nothing() {
        for (planned, lead) in [(1920, 0), (1921, 2400)] {
            let clock = Clock::new(48000, 0, false);
            clock.plan(planned);
            for n in 0..200 {
                if n == 4 {
                    clock.missed_output();
                }
                let late = if n < 4 { 0 } else { 50 };
                let at = |ms| clock.base + Duration::from_millis(ms);
                clock.captured(n * 480, at(n * 10), Duration::ZERO);
                clock.playing(480, at(n * 10 + late), Duration::ZERO);
            }
            assert_eq!(clock.lead(), Some(lead));
        }
    }
    #[test]
    fn capture_gaps_before_playback_move_the_take() {
        // Dropouts before playback starts, then one well inside the take.
        // Playback may be queued long before it is heard.
        let cases = [
            (0, 0, 0),
            (8, 0, 20),
            (69, 0, 0),
            (69, 700, 0),
            (69, 0, 1200),
        ];
        for (early, delay, ahead) in cases {
            let clock = Clock::new(48000, delay, true);
            let at = |ms| clock.base + Duration::from_millis(ms);
            let (mut late, mut played) = (0, 0);
            for n in 0..700 {
                if (1..=early).contains(&n) || n == 500 {
                    clock.missed_input(n * 480);
                    late += 5;
                }
                let now = n * 10 + late;
                while 1200 + played * 10 <= now + ahead {
                    let due = at(1200 + played * 10 - ahead);
                    clock.playing(480, due, Duration::from_millis(ahead));
                    played += 1;
                }
                clock.captured(n * 480, at(now), Duration::ZERO);
            }
            let lead = (1200 - 5 * early as i64) * 48 + delay as i64;
            assert_eq!(clock.lead(), Some(lead), "{early} gaps, {ahead} ms");
            // Only the gap in the take counts, and drift is fitted before it.
            assert!(clock.gaps(0, 240_001) && !clock.gaps(0, 240_000));
            let warp = clock.warp().unwrap();
            assert!((warp.step - 1.).abs() < 1e-9 && warp.lead == lead);
        }
    }
    #[test]
    fn a_gap_once_playback_is_heard_keeps_what_came_before() {
        // Playback is heard from 100 ms. Capture loses 50 ms before a block.
        for gap in [4, 5, 14, 20] {
            let clock = Clock::new(48000, 0, false);
            let at = |ms| clock.base + Duration::from_millis(ms);
            clock.playing(48000, at(0), Duration::from_millis(100));
            for n in 0..40 {
                if n == gap {
                    clock.missed_input(n * 480);
                }
                let late = if n < gap { 0 } else { 50 };
                clock.captured(n * 480, at(n * 10 + late), Duration::ZERO);
            }
            // Beyond 50 ms into the take, the start stays where it was.
            let lead = if gap < 20 { 2400 } else { 4800 };
            assert_eq!(clock.lead(), Some(lead));
        }
    }
    #[test]
    fn a_late_first_estimate_does_not_lose_a_short_pass() {
        let clock = Clock::new(48000, 0, false);
        clock.plan(96);
        let at = |ms| clock.base + Duration::from_millis(ms);
        for n in 0..300u64 {
            if n % 10 == 0 {
                let ahead = if n == 0 { 16 } else { 10 };
                clock.playing(960, at(n * 2), Duration::from_millis(ahead));
            }
            // Two milliseconds are lost just after the pass.
            if n == 6 {
                clock.missed_input(576);
            }
            let late = if n < 6 { 0 } else { 2 };
            clock.captured(n * 96, at(n * 2 + late), Duration::ZERO);
        }
        assert_eq!(clock.lead(), Some(480));
    }
    #[test]
    fn many_gaps_after_a_short_pass_leave_it_alone() {
        let clock = Clock::new(48000, 0, false);
        clock.plan(96);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        for n in 0..300 {
            let ahead = if n == 0 { 16 } else { 10 };
            clock.playing(960, at(n * 960), Duration::from_millis(ahead));
        }
        for n in 0..18 {
            clock.captured(n * 32, at(n * 32), Duration::ZERO);
        }
        // Every later block follows a gap, far more often than 64 times.
        for n in 0..4000 {
            clock.missed_input(576 + n * 32);
            clock.captured(576 + n * 32, at(672 + n * 48), Duration::ZERO);
        }
        assert_eq!(clock.lead(), Some(480));
        assert!(clock.settled() && !clock.gaps(96, 576) && clock.gaps(96, 577));
    }
    #[test]
    fn many_gaps_between_tiny_blocks_leave_a_short_pass_alone() {
        let clock = Clock::new(48000, 0, false);
        clock.plan(96);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        for n in 0..100 {
            let ahead = if n == 0 { 16 } else { 10 };
            clock.playing(960, at(n * 960), Duration::from_millis(ahead));
        }
        for n in 0..18 {
            clock.captured(n * 32, at(n * 32), Duration::ZERO);
        }
        for n in 0..8000 {
            clock.missed_input(576 + n * 4);
            clock.captured(576 + n * 4, at(672 + n * 8), Duration::ZERO);
        }
        assert_eq!(clock.lead(), Some(480));
    }
    #[test]
    fn a_stall_during_the_plugin_delay_keeps_later_input_gaps_apart() {
        // The output stops for 200 ms. The input loses 10 ms before the block
        // due then, before or after the output is back.
        for gap in [5, 15, 20, 21, 24] {
            let clock = Clock::new(48000, 1920, true);
            let at = |ms| clock.base + Duration::from_millis(ms);
            let mut played = 0;
            for n in 0..1000 {
                if n == gap {
                    clock.missed_input(n * 480);
                }
                let now = 10 * (n + u64::from(n >= gap));
                while played * 10 + if played == 0 { 0 } else { 200 } <= now {
                    if played == 1 {
                        clock.missed_output();
                    }
                    let due = played * 10 + if played == 0 { 0 } else { 200 };
                    clock.playing(480, at(due), Duration::from_millis(10));
                    played += 1;
                }
                clock.captured(n * 480, at(now), Duration::ZERO);
            }
            assert_eq!(clock.lead(), Some(11_520), "gap at {gap}");
            assert!(!clock.gaps(240_000, 240_000) && clock.settled());
            let warp = clock.warp().unwrap();
            assert!((warp.step - 1.).abs() < 1e-9 && warp.lead == 11_520);
        }
    }
    #[test]
    fn a_fit_tells_whether_a_gap_just_before_the_take_matters() {
        for ppm in [-1000., 1000.] {
            for (before, broken) in [(40, false), (20, true)] {
                let clock = Clock::new(48000, 0, true);
                let real = 48000. * (1. + ppm * 1e-6);
                let at = |s: f64| clock.base + Duration::from_secs_f64(s);
                // Capture resumes a little before playback is heard.
                let heard = 0.3 + f64::from(before) / real;
                for n in 0..600u32 {
                    let time = 0.1 + f64::from(n * 960) / 48000.;
                    let ahead = Duration::from_secs_f64(heard - 0.1);
                    clock.playing(960, at(time), ahead);
                }
                clock.captured(0, at(0.), Duration::ZERO);
                clock.missed_input(2048);
                for n in 0..300u32 {
                    let time = 0.3 + f64::from(n * 2048) / real;
                    clock.captured(u64::from(n + 1) * 2048, at(time), Duration::ZERO);
                }
                let warp = clock.warp().unwrap();
                assert!((warp.origin - 2048. - f64::from(before)).abs() < 1.);
                let read = warp.first()..warp.needed(240_000) as i64;
                assert_eq!(clock.broken(240_000, read), broken, "{ppm} {before}");
            }
        }
    }
    #[test]
    fn a_gap_just_inside_the_take_moves_it_and_still_counts() {
        let clock = Clock::new(48000, 0, true);
        let at = |ms| clock.base + Duration::from_millis(ms);
        for n in 0..1000 {
            if n == 2 {
                clock.missed_input(960);
            }
            clock.playing(480, at(n * 10), Duration::from_millis(10));
            let late = if n < 2 { 0 } else { 2 };
            clock.captured(n * 480, at(n * 10 + late), Duration::ZERO);
        }
        assert_eq!(clock.lead(), Some(480 - 96));
        assert!(clock.gaps(48_000, 48_000));
    }
    #[test]
    fn many_gaps_during_the_plugin_delay_move_the_take() {
        let clock = Clock::new(48000, 1920, true);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        let mut late = 0;
        for n in 0..12_000u64 {
            if n % 30 == 0 {
                clock.playing(480, at(n * 16), Duration::from_millis(10));
            }
            if (31..100).contains(&n) {
                clock.missed_input(n * 16);
                late += 8;
            }
            clock.captured(n * 16, at(n * 16 + late), Duration::ZERO);
        }
        let lead = 480 + 1920 - 69 * 8;
        assert_eq!(clock.lead(), Some(lead));
        assert!(clock.settled() && !clock.gaps(96_000, 96_000));
        // Drift is fitted from the last gap on.
        let warp = clock.warp().unwrap();
        assert!((warp.step - 1.).abs() < 1e-9 && warp.lead == lead);
    }
    #[test]
    fn many_gaps_during_a_take_leave_its_start_alone() {
        let clock = Clock::new(48000, 0, false);
        let at = |ms| clock.base + Duration::from_millis(ms);
        for n in 0..400u64 {
            let late = 5 * n.saturating_sub(100);
            if n > 100 {
                clock.missed_input(n * 480);
                clock.missed_output();
            }
            clock.playing(480, at(n * 10 + late), Duration::from_millis(20));
            clock.captured(n * 480, at(n * 10 + late), Duration::ZERO);
        }
        assert_eq!(clock.lead(), Some(960));
    }
    #[test]
    fn a_resumed_block_that_was_never_heard_moves_nothing() {
        let clock = Clock::new(48000, 0, false);
        let at = |ms| clock.base + Duration::from_millis(ms);
        clock.plan(1921);
        for n in 0..12 {
            clock.captured(n * 480, at(n * 10), Duration::ZERO);
        }
        let ahead = Duration::from_millis(10);
        (0..4).for_each(|n| clock.playing(480, at(n * 10), ahead));
        clock.missed_output();
        clock.playing(480, at(90), ahead);
        assert_eq!(clock.lead(), Some(480 + 2400));
        clock.lose(at(95));
        assert_eq!((clock.span(), clock.lead()), (1920, Some(480)));
        assert!(clock.cut(1921));
    }
    #[test]
    fn a_loss_before_the_first_resumed_block_is_heard_keeps_the_rest() {
        let clock = Clock::new(48000, 0, true);
        let at = |ms| clock.base + Duration::from_millis(ms);
        let ahead = Duration::from_millis(10);
        for n in 0..1000 {
            clock.playing(480, at(n * 10), ahead);
        }
        clock.missed_output();
        clock.playing(480, at(10_100), ahead);
        clock.lose(at(10_105));
        assert_eq!(clock.span(), 480_000);
        assert!(!clock.cut(480_000));
    }
    #[test]
    fn a_gap_before_the_first_fit_is_told() {
        let clock = Clock::new(48000, 0, true);
        for n in 0..300 {
            let at = clock.base + Duration::from_millis(n * 10);
            if n == 100 {
                clock.missed_output();
            }
            clock.captured(n * 480, at, Duration::ZERO);
            clock.playing(480, at, Duration::ZERO);
        }
        // Even if the take itself ended before the gap.
        assert!(clock.unmeasured() && !clock.gaps(48_000, 48_000));
    }
    #[test]
    fn a_loss_is_timed_by_the_converter_that_failed() {
        for ppm in [-200., 200.] {
            let clock = Clock::new(48000, 0, true);
            let real = 48000. * (1. + ppm * 1e-6);
            let at = |s: f64| clock.base + Duration::from_secs_f64(s);
            // Ten minutes, and a block still queued.
            let total = 600 * 48000u64;
            for n in 0..=(total / 4800) {
                let time = (n * 4800) as f64 / real;
                clock.playing(4800, at(time), Duration::from_millis(100));
            }
            let end = 0.1 + total as f64 / real;
            for (after, cut) in [(-0.05, true), (0.05, false)] {
                clock.lost.store(u64::MAX, Release);
                clock.lose(at(end + after));
                assert_eq!(clock.cut(total), cut, "{ppm} ppm, {after} s");
                let heard = total as f64 + after * real;
                assert!((clock.span() as f64 - heard).abs() < 5., "{ppm} ppm");
            }
        }
    }
    #[test]
    fn capture_covers_a_fit_that_arrives_after_it_ends() {
        for ppm in [-1000., 1000.] {
            let clock = Clock::new(48000, 0, true);
            let real = 48000. * (1. + ppm * 1e-6);
            let at = |s: f64| clock.base + Duration::from_secs_f64(s);
            for n in 0..1200u64 {
                clock.captured(n * 480, at((n * 480) as f64 / real), Duration::ZERO);
            }
            let play = |n: u64| {
                let time = (n * 4096) as f64 / 48000.;
                clock.playing(4096, at(time), Duration::from_millis(10));
            };
            (0..127).for_each(play);
            let span = 126 * 4096;
            assert!(clock.warp().is_none());
            let end = clock.captured_by(span).unwrap();
            // A dropout in the last of the reserve costs the take nothing.
            clock.missed_input(end - 1);
            play(127);
            let warp = clock.warp().unwrap();
            assert!(!clock.gaps(span, warp.needed(span)), "{ppm} ppm");
            assert!(!clock.unmeasured());
            let needed = warp.origin + span as f64 * warp.step;
            assert!(end as f64 >= needed, "{ppm} ppm: {end} {needed}");
        }
    }
    #[test]
    fn a_lost_output_ends_the_take_at_the_last_heard_frame() {
        let clock = Clock::new(48000, 0, true);
        clock.captured(0, clock.base, Duration::ZERO);
        let ms = |n| clock.base + Duration::from_millis(n);
        clock.playing(4800, ms(0), Duration::from_millis(100));
        clock.playing(4800, ms(100), Duration::from_millis(100));
        assert!(!clock.lost());
        clock.lose(ms(150));
        clock.lose(ms(900));
        assert_eq!((clock.lost(), clock.span()), (true, 2400));
        let silent = Clock::new(48000, 0, true);
        silent.lose(silent.base);
        assert_eq!(silent.span(), 0);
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
