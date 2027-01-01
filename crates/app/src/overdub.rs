//! What a take needs from the output stream: where playback began on a shared
//! clock, and a path for monitored inputs. No side ever waits for the other.
use super::*;
use retime::Warp;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Mutex,
    atomic::{
        AtomicI64, AtomicUsize,
        Ordering::{AcqRel, Acquire, Release},
    },
};

const ANCHORS: usize = 64;
/// Runs remembered. Only a gap at every callback for seconds makes more, and
/// then the latest takes the place of the one before it.
const MOST: usize = 100_000;
/// Longer reported latencies are driver faults.
const LATENCY: Duration = Duration::from_secs(2);
/// Bits of a gap's number. Half of what they count exceeds the slots of any
/// queue, so two numbers always tell which came first.
const COUNT: u32 = 20;
/// Set in the played count for good once the output has failed.
const FAILED: u64 = 1 << 63;

/// One stretch without gaps: its first estimates of when frame zero crossed the
/// converter, which place a take, and its latest, which show how far the
/// converter drifts. Lost frames would pass for drift.
struct Run {
    /// Sorted, so late wake-ups and startup outliers gather at the ends.
    first: Vec<i64>,
    latest: Vec<i64>,
    noted: usize,
    /// Frames of the first estimate, the last of the `first`, and the last.
    from: u64,
    until: u64,
    last: u64,
    settled: bool,
    /// Frames of the first and last gap since the run before, zero for the
    /// first run. Estimates between and after them may have been spared.
    after: u64,
    began: u64,
    /// Frame of the gap that ended it.
    gap: u64,
}
impl Run {
    fn new(frame: u64, [after, began]: [u64; 2]) -> Self {
        Self {
            first: vec![],
            latest: vec![],
            noted: 0,
            from: frame,
            until: frame,
            last: frame,
            settled: false,
            after,
            began,
            gap: u64::MAX,
        }
    }
    /// Later first estimates than `window` frames would mix in drift.
    fn note(&mut self, frame: u64, nanos: i64, window: u64) {
        match self.latest.get_mut(self.noted % ANCHORS) {
            Some(oldest) => *oldest = nanos,
            None => self.latest.push(nanos),
        }
        self.noted += 1;
        self.last = frame;
        if self.settled {
            return;
        }
        let late = frame - self.from > window;
        if !late {
            let at = self.first.partition_point(|n| *n < nanos);
            self.first.insert(at, nanos);
            self.until = frame;
        }
        self.settled = late || self.first.len() == ANCHORS;
    }
    fn zero(&self) -> i64 {
        self.first[self.first.len() / 2]
    }
    /// The median of the latest, and the frame it belongs to.
    fn middle(&self) -> (f64, f64) {
        let mut seen = self.latest.clone();
        seen.sort_unstable();
        let held = seen.len();
        // Blocks are even, so the ones held cover a known share.
        let share = (held - 1) as f64 / 2. / (self.noted - 1).max(1) as f64;
        let ran = (self.last - self.from) as f64;
        (self.last as f64 - ran * share, seen[held / 2] as f64)
    }
    /// The first gap at or after `start`. One soon after it may have moved the
    /// take to this run.
    fn gap(&self, start: i64) -> u64 {
        let before = [self.after, self.began];
        let inside = before.into_iter().find(|g| *g > 0 && *g as i64 > start);
        inside.unwrap_or(self.gap)
    }
    /// Nanoseconds each frame gains on the nominal rate, and the estimate for
    /// frame zero that follows. Needs a few seconds of audio.
    fn line(&self, rate: u32) -> Option<(f64, f64)> {
        if self.noted < 2 * ANCHORS {
            return None;
        }
        let from = (self.from + self.until) as f64 / 2.;
        let (to, zero) = self.middle();
        if to - from < 2. * f64::from(rate) {
            return None;
        }
        let first = self.zero() as f64;
        let slope = (zero - first) / (to - from);
        Some((first - slope * from, slope))
    }
}
/// The run that times most of a take, which starts and ends at the frames
/// `ends` gives by the timing of a run. A gap soon after the start
/// moves nearly all of it. One past the end moves nothing.
fn choose(runs: &[Run], slack: u64, ends: impl Fn(&Run) -> (i64, i64)) -> Option<&Run> {
    let mut run = runs.first()?;
    for next in &runs[1..] {
        let (start, end) = ends(run);
        let gap = next.began as i64;
        if gap > start.saturating_add(slack as i64) || gap >= end {
            break;
        }
        run = next;
    }
    Some(run)
}

/// Estimates on their way from one stream's callback to whoever reads the
/// clock. The callback never waits and never decides what they mean.
struct Anchors {
    /// Frame, nanoseconds, the stamp of the gap before it, and `latest`.
    slots: Box<[[AtomicU64; 4]]>,
    noted: AtomicUsize,
    read: AtomicUsize,
    /// The stamp of the latest gap, which is its frame and then its number.
    /// The lowest bit is set once a slot holds it. It stays here, so no reader
    /// can look while it is on its way.
    missed: AtomicU64,
    /// The stamp last read.
    known: AtomicU64,
    /// Frame of the last report, even if it joined an earlier gap.
    latest: AtomicU64,
}
impl Anchors {
    /// Holds eight seconds of the smallest usual callbacks.
    fn new(rate: u32) -> Self {
        let slot = |_| std::array::from_fn(|_| AtomicU64::new(0));
        Self {
            slots: (0..(rate / 2).max(1)).map(slot).collect(),
            noted: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            missed: AtomicU64::new(1),
            known: AtomicU64::new(0),
            latest: AtomicU64::new(0),
        }
    }
    /// Each stream has one callback, so one writer.
    fn note(&self, frame: u64, nanos: i64) {
        if let Some(next) = self.fill(frame, nanos) {
            self.noted.store(next, Release);
        }
    }
    fn fill(&self, frame: u64, nanos: i64) -> Option<usize> {
        let noted = self.noted.load(Relaxed);
        if noted - self.read.load(Acquire) >= self.slots.len() {
            // An estimate can be spared. The next one tells of any gap.
            return None;
        }
        // A gap reported from here on is a new one.
        let stamp = self.missed.fetch_or(1, AcqRel) >> 1;
        // Loaded after the stamp, this includes every report the stamp does.
        let latest = self.latest.load(Acquire);
        let slot = &self.slots[noted % self.slots.len()];
        for (part, value) in slot.iter().zip([frame, nanos as u64, stamp, latest]) {
            part.store(value, Relaxed);
        }
        Some(noted + 1)
    }
    /// Each stream has one error callback, so one writer here too.
    fn miss(&self, frame: u64) {
        // Nothing is lost before the stream has begun.
        if self.noted.load(Acquire) == 0 {
            return;
        }
        self.latest.store(frame, Release);
        // Of several before the next estimate, the first ends the run. Only
        // one in a slot makes room for another, so numbers never run ahead.
        let last = self.missed.load(Acquire);
        if last & 1 == 1 {
            let number = ((last >> 1) + 1) & ((1 << COUNT) - 1);
            // The callback leaves a gap alone that a slot already holds.
            self.missed.store((frame << COUNT | number) << 1, Release);
        }
    }
    /// One reader at a time, which `Clock::view` sees to. Estimates from the
    /// frame `end` gives on are left where they are.
    fn drain(&self, runs: &mut Vec<Run>, window: u64, end: impl Fn() -> u64) {
        // In this order a gap is seen here, in its slot, or both.
        let missed = self.missed.load(Acquire);
        let mut noted = self.noted.load(Acquire);
        let (read, end) = (self.read.load(Relaxed), end());
        let frame = |n: usize| self.slots[n % self.slots.len()][0].load(Relaxed);
        while noted > read && frame(noted - 1) >= end {
            noted -= 1;
        }
        self.take(runs, window, missed, noted);
    }
    fn take(&self, runs: &mut Vec<Run>, window: u64, missed: u64, noted: usize) {
        let missed = missed >> 1;
        let mut known = self.known.load(Relaxed);
        for n in self.read.load(Relaxed)..noted {
            let slot = &self.slots[n % self.slots.len()];
            let [frame, nanos, stamp, latest] = [0, 1, 2, 3].map(|i| slot[i].load(Relaxed));
            let mut gaps = [0; 2];
            if stamp != known
                && let Some(run) = runs.last_mut()
            {
                gaps = [stamp >> COUNT, latest].map(|g| g.max(run.last));
                run.gap = run.gap.min(gaps[0]);
                run.settled = true;
            }
            if stamp != known || runs.is_empty() {
                if runs.len() == MOST {
                    runs.pop();
                }
                runs.push(Run::new(frame, gaps));
            }
            known = stamp;
            if let Some(run) = runs.last_mut() {
                run.note(frame, nanos as i64, window);
            }
        }
        self.read.store(noted, Release);
        self.known.store(known, Relaxed);
        // The numbers tell whether a slot read just now was newer.
        let ahead = missed.wrapping_sub(known) << (64 - COUNT);
        let waits = ahead as i64 > 0;
        if waits && let Some(run) = runs.last_mut() {
            run.gap = run.gap.min((missed >> COUNT).max(run.last));
        }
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
    /// What came of both so far. No callback touches it.
    history: Mutex<[Vec<Run>; 2]>,
    /// Frames of the output blocks that count, and `FAILED`.
    played: AtomicU64,
    /// Timeline frames the take is planned to cover.
    planned: AtomicU64,
    /// Frames that pass before the take and after it.
    pub rolls: [u64; 2],
    /// How many of those before it are a count-off, which come first.
    pub counted: u64,
    /// More of these, as it was to begin at some moment. The callback finds out how many.
    /// Below zero the first frames of the take had passed by then.
    waits: AtomicI64,
    moved: AtomicU64,
    lost: AtomicU64,
}
/// What `Clock::spare` tells, before there is a clock.
pub fn spare(rate: u32, delay: u64, independent: bool, total: u64, rolls: [u64; 2]) -> u64 {
    let around = rolls[0].saturating_add(rolls[1]);
    let all = total.saturating_add(around);
    let drift = if independent { all / 500 } else { 0 };
    around.saturating_add(5 * u64::from(rate) + delay + drift)
}
/// Callbacks use only what is atomic here: `captured`, `playing`, the two that
/// report a gap, `lose`, `lost`, `left` and `moved`. The rest reads the history.
impl Clock {
    pub fn new(rate: u32, delay: u64, independent: bool) -> Self {
        Self {
            base: Instant::now(),
            rate,
            delay,
            independent,
            input: Anchors::new(rate),
            output: Anchors::new(rate),
            history: Mutex::default(),
            played: AtomicU64::new(0),
            planned: AtomicU64::new(u64::MAX),
            rolls: [0; 2],
            counted: 0,
            waits: AtomicI64::new(0),
            moved: AtomicU64::new(u64::MAX),
            lost: AtomicU64::new(u64::MAX),
        }
    }
    /// Frames to reserve beside a take of `total` for what is captured before
    /// playback is heard and around the take, and for drift through all of it.
    pub fn spare(&self, total: u64) -> u64 {
        spare(self.rate, self.delay, self.independent, total, self.rolls)
    }
    pub fn rate(&self) -> u32 {
        self.rate
    }
    /// The callback's end, ahead of the first frame. So many are silent before it, or that
    /// many of the take had passed already, if this is below zero.
    pub fn wait(&self, frames: i64) {
        self.waits.store(frames, Relaxed);
        if self.planned.load(Relaxed) != u64::MAX {
            // It wraps, so that this can take away as well.
            self.planned.fetch_add(frames as u64, Relaxed);
        }
    }
    /// Frames that are played before the take begins. Below zero it had begun before.
    pub fn before(&self) -> i64 {
        (self.rolls[0] as i64).saturating_add(self.waits.load(Relaxed))
    }
    /// How many of those come before the timeline goes on.
    pub fn held(&self) -> u64 {
        let waits = self.waits.load(Relaxed).max(0) as u64;
        self.counted.saturating_add(waits)
    }
    fn since(&self, now: Instant) -> i64 {
        now.saturating_duration_since(self.base).as_nanos() as i64
    }
    /// When frame zero passed, if `frame` passes `ahead` after `now`.
    fn zero(&self, frame: u64, now: Instant, ahead: i64) -> i64 {
        let elapsed = u128::from(frame) * 1_000_000_000 / u128::from(self.rate);
        self.since(now) + ahead - elapsed as i64
    }
    /// `frame` was captured `latency` before `now`.
    pub fn captured(&self, frame: u64, now: Instant, latency: Duration) {
        self.input
            .note(frame, self.zero(frame, now, -nanos(latency)));
    }
    /// The next `count` frames will be heard `latency` after `now`.
    pub fn playing(&self, count: usize, now: Instant, latency: Duration) {
        let frame = self.played.load(Relaxed);
        // Nothing a failed device still asks for belongs to the take.
        if frame & FAILED != 0 {
            return;
        }
        self.output
            .note(frame, self.zero(frame, now, nanos(latency)));
        self.commit(frame, count);
    }
    /// Counts a block along with the timing noted for it, unless the output
    /// failed first.
    fn commit(&self, frame: u64, count: usize) {
        let next = frame + count as u64;
        let _ = self.played.compare_exchange(frame, next, Release, Relaxed);
    }
    fn played(&self) -> u64 {
        self.played.load(Acquire) & !FAILED
    }
    /// Timeline frames the output was given so far.
    pub fn asked(&self) -> u64 {
        self.played().saturating_sub(self.delay)
    }
    pub fn plan(&self, total: u64) {
        self.planned.store(total, Relaxed);
    }
    fn view<R>(&self, read: impl FnOnce(View) -> R) -> R {
        let mut history = self.history.lock().unwrap_or_else(|e| e.into_inner());
        let [input, output] = &mut *history;
        let window = 2 * u64::from(self.rate);
        // Before the estimates, so that a loss seen here comes with all that
        // was counted until then. A later one is left to the next view.
        let lost = self.lost.load(Acquire);
        self.input.drain(input, window, || u64::MAX);
        self.output.drain(output, window, || self.played());
        read(View {
            clock: self,
            lost,
            input,
            output,
        })
    }
    /// Takes in what the callbacks noted, before they run out of room.
    pub fn follow(&self) {
        self.view(|_| ());
    }
    pub fn settled(&self) -> bool {
        let done = |(input, output): (&Run, &Run)| input.settled && output.settled;
        self.view(|v| v.runs().is_some_and(done))
    }
    /// Captured frames that precede the first heard timeline frame.
    pub fn lead(&self) -> Option<i64> {
        self.view(|v| v.lead())
    }
    /// The lead holds from the very first captured frame. After a gap ahead of
    /// what placed the take, it only holds from there.
    pub fn unbroken(&self) -> bool {
        self.view(|v| {
            let Some((input, output)) = v.runs() else {
                return false;
            };
            let first = v.input.first().is_some_and(|f| std::ptr::eq(f, input));
            // Until the count-off and the plug-in delay have passed, nothing of
            // the timeline was played yet, so a gap there delays all of it.
            first && output.began <= self.delay.saturating_add(self.held())
        })
    }
    /// How capture ran against playback, once both have run long enough.
    pub fn warp(&self) -> Option<Warp> {
        self.view(|v| v.warp())
    }
    /// What says where capture may end, as far as two devices ran against each
    /// other, and the lead in any case.
    pub fn ending(&self) -> Option<(i64, Option<Fit>)> {
        let (lead, warp, runs) = self.view(|v| (v.lead(), v.warp(), v.origins()));
        let (lead, warp) = (lead?, warp.filter(Warp::plausible));
        let fit = warp.zip(runs).map(|(warp, runs)| Fit { lead, warp, runs });
        Some((lead, fit))
    }
    /// The same runs still place the take. A gap close to its start can make
    /// others do so.
    pub fn still(&self, fit: &Fit) -> bool {
        self.view(|v| v.origins()) == Some(fit.runs)
    }
    /// Captured frames to wait for, so that they hold `span` timeline frames.
    pub fn reach(&self, span: u64, lead: i64, warp: Option<Warp>) -> u64 {
        let end = span.saturating_add_signed(lead);
        if !self.independent {
            return end;
        }
        // Before drift is measured, allow for the most that would be corrected.
        let last = match warp {
            Some(w) => (w.origin + span as f64 * w.step).ceil() as u64,
            None => end.saturating_add(span / 500),
        };
        // A corrected copy must reach the last frame, by an estimate that
        // can still shift a little.
        end.max(last).saturating_add(u64::from(self.rate / 200))
    }
    /// Tells where the take was when something was heard, in frames since it
    /// began and below zero ahead of it. All it tells comes from one look at the
    /// estimates, so notes keep their distance. Not for a callback.
    pub fn place(&self) -> Option<impl Fn(Instant) -> i64 + use<>> {
        let period = 1e9 / f64::from(self.rate);
        // For each run its first frame, when that was heard, when frame zero
        // would have been, how long a frame takes, and the gap that ends it.
        let runs = self.view(|v| {
            let main = v.heard(self.planned.load(Relaxed).min(v.span()))?;
            // Keyboards go by the computer, so drift counts even if input and
            // output share a converter.
            let slope = main.line(self.rate).map_or(0., |l| l.1);
            let all = v.output.iter().map(|run| {
                let middle = (run.from + run.until) as f64 / 2.;
                let line = run.line(self.rate);
                let (zero, slope) = line.unwrap_or((run.zero() as f64 - slope * middle, slope));
                let (first, step) = (run.began as f64, period + slope);
                (first, zero + first * step, zero, step, run.gap as f64)
            });
            Some(all.collect::<Vec<_>>())
        })?;
        let (base, before) = (self.base, (self.delay as i64).saturating_add(self.before()));
        Some(move |at: Instant| {
            // Keys can be down since before there was a clock.
            let since = match at.checked_duration_since(base) {
                Some(after) => after.as_nanos() as f64,
                None => -(base.duration_since(at).as_nanos() as f64),
            };
            let n = runs.iter().rposition(|r| r.1 <= since).unwrap_or(0);
            let (_, _, zero, step, gap) = runs[n];
            let mut frame = (since - zero) / step;
            if let Some(&(first, start, ..)) = runs.get(n + 1)
                && frame > gap.min(first)
            {
                // The take stands still while playback does. Of what lies
                // between several gaps in one, nobody knows when it was heard.
                let gap = gap.min(first);
                let from = zero + gap * step;
                frame = gap + (since - from) / (start - from) * (first - gap);
            }
            (frame.round() as i64).saturating_sub(before)
        })
    }
    /// Playback stood still within the take itself.
    pub fn stalled(&self) -> bool {
        self.view(|v| {
            let own = v.own(self.planned.load(Relaxed).min(v.span()));
            // Several gaps in one reach from the first to the last.
            v.output.windows(2).any(|runs| {
                let last = runs[1].began;
                let first = runs[0].gap.min(last).saturating_sub(self.delay);
                first < own.end && own.start < last.saturating_sub(self.delay)
            })
        })
    }
    /// The output has been given the first `span` timeline frames. Until then
    /// a gap could still delay them.
    pub fn given(&self, span: u64) -> bool {
        self.played() >= span.saturating_add(self.delay)
    }
    /// The input dropped audio after `frame` captured frames.
    pub fn missed_input(&self, frame: u64) {
        self.input.miss(frame);
    }
    /// The output ran dry after what it was given so far. Once it has failed,
    /// that no longer proves anything was heard.
    pub fn missed_output(&self) {
        if !self.lost() {
            self.output.miss(self.played());
        }
    }
    /// A gap lies in the first `heard` timeline frames, or among the captured
    /// frames `read`, which start where the take needs them to.
    pub fn broken(&self, heard: u64, read: std::ops::Range<i64>) -> bool {
        self.view(|v| v.broken(heard, read))
    }
    /// A gap came before the drift could be measured.
    pub fn unmeasured(&self) -> bool {
        self.view(|v| {
            let start = |lead: i64| lead.saturating_add(self.before());
            let gap = v
                .lead()
                .is_some_and(|l| v.broken(u64::MAX, start(l)..i64::MAX));
            self.independent && v.warp().is_none() && gap
        })
    }
    /// The output device failed. What it had not yet played was never heard.
    pub fn lose(&self, now: Instant) {
        // One error callback reports every failure, and the first one counts.
        if !self.lost() {
            self.played.fetch_or(FAILED, AcqRel);
            self.lost.store(self.since(now) as u64, Release);
        }
    }
    /// Call before `playing` when the transport leaves its straight run.
    pub fn moved(&self) {
        let _ = self
            .moved
            .compare_exchange(u64::MAX, self.played(), Release, Relaxed);
    }
    pub fn lost(&self) -> bool {
        self.lost.load(Acquire) != u64::MAX
    }
    /// The transport has left it.
    pub fn left(&self) -> bool {
        self.moved.load(Acquire) != u64::MAX
    }
    /// The failure cut short a take that would have ended after `total`.
    pub fn cut(&self, total: u64) -> bool {
        let moved = self.moved.load(Acquire).saturating_sub(self.delay);
        self.lost() && self.span() < total.min(moved)
    }
    /// Frames heard before a pause, stop, seek or failure ended the take.
    pub fn span(&self) -> u64 {
        self.view(|v| v.span())
    }
}

/// The lead and drift that set the end of a take, and the frames that the runs
/// behind them began at.
#[derive(Clone, Copy)]
pub struct Fit {
    pub lead: i64,
    pub warp: Warp,
    runs: [u64; 2],
}

/// The clock and all that is known of both streams at one moment.
struct View<'a> {
    clock: &'a Clock,
    /// When the output failed, as far as the runs tell.
    lost: u64,
    input: &'a [Run],
    output: &'a [Run],
}
impl<'a> View<'a> {
    /// A gap this soon after the start moves nearly the whole take.
    fn slack(&self) -> u64 {
        u64::from(self.clock.rate / 20)
    }
    /// The take itself among `total` played frames, without what is played
    /// before and after it.
    fn own(&self, total: u64) -> std::ops::Range<u64> {
        let (before, after) = (self.clock.before().max(0) as u64, self.clock.rolls[1]);
        let planned = self.clock.planned.load(Relaxed);
        before..total.min(planned.saturating_sub(after)).max(before)
    }
    /// The output run that places a take of `total`.
    fn heard(&self, total: u64) -> Option<&'a Run> {
        let delay = self.clock.delay as i64;
        let own = self.own(total);
        let ends = [own.start, own.end].map(|n| delay.saturating_add_unsigned(n));
        choose(self.output, self.slack(), |_| ends.into())
    }
    /// The input and output runs that place the take.
    fn runs(&self) -> Option<(&'a Run, &'a Run)> {
        let total = self.clock.planned.load(Relaxed).min(self.span());
        let output = self.heard(total)?;
        let input = choose(self.input, self.slack(), |input| {
            let at = |n: u64| self.taken((input, output), self.clock.delay.saturating_add(n));
            let own = self.own(total);
            [own.start, own.end].map(at).into()
        })?;
        Some((input, output))
    }
    fn origins(&self) -> Option<[u64; 2]> {
        self.runs().map(|(input, output)| [input.from, output.from])
    }
    fn frames(&self, nanos: i64) -> i64 {
        let frames = i128::from(nanos) * i128::from(self.clock.rate);
        (frames + 500_000_000).div_euclid(1_000_000_000) as i64
    }
    /// Captured frames by the time the frame `at` of the output was heard. Both
    /// converters may have drifted a long way by then.
    fn taken(&self, (input, output): (&Run, &Run), at: u64) -> i64 {
        if !self.clock.independent {
            let lead = self.frames(output.zero() - input.zero());
            return lead.saturating_add_unsigned(at);
        }
        let line = |run: &Run| {
            let line = run.line(self.clock.rate);
            line.unwrap_or((run.zero() as f64, 0.))
        };
        let ((heard, slow), (taken, fast)) = (line(output), line(input));
        let period = 1e9 / f64::from(self.clock.rate);
        let time = heard - taken + at as f64 * (period + slow);
        (time / (period + fast)).round() as i64
    }
    fn lead(&self) -> Option<i64> {
        let (input, output) = self.runs()?;
        let before = self.clock.before();
        if before > 0 {
            // As it is when the take begins, not when playback does.
            let before = before as u64;
            let at = self.taken((input, output), self.clock.delay.saturating_add(before));
            return Some(at.saturating_sub_unsigned(before));
        }
        Some(self.frames(output.zero() - input.zero()) + self.clock.delay as i64)
    }
    fn warp(&self) -> Option<Warp> {
        if !self.clock.independent {
            return None;
        }
        let (rate, delay) = (self.clock.rate, self.clock.delay);
        let (input, output) = self.runs()?;
        let ((heard, slow), (taken, fast)) = (output.line(rate)?, input.line(rate)?);
        let rate = f64::from(rate) / 1e9;
        let origin = (heard - taken) * rate / (1. + fast * rate);
        let step = (1. + slow * rate) / (1. + fast * rate);
        let lead = origin.round() as i64;
        // Playback frame zero, then the plug-in delay counted in its frames.
        Some(Warp {
            origin: origin + delay as f64 * step,
            lead: lead + delay as i64,
            step,
        })
    }
    fn broken(&self, heard: u64, read: std::ops::Range<i64>) -> bool {
        let given = heard.saturating_add(self.clock.delay);
        let Some((input, output)) = self.runs() else {
            return false;
        };
        let missed = i64::try_from(input.gap(read.start)).unwrap_or(i64::MAX);
        let start = (self.clock.delay as i64).saturating_add(self.clock.before());
        missed < read.end || output.gap(start.max(0)) < given
    }
    fn span(&self) -> u64 {
        let clock = self.clock;
        let mut heard = clock.moved.load(Acquire);
        let lost = self.lost;
        if lost != u64::MAX {
            let period = 1e9 / f64::from(clock.rate);
            let run = self.heard(clock.planned.load(Relaxed));
            let slope = run.and_then(|r| r.line(clock.rate)).map_or(0., |l| l.1);
            // Count from the latest estimates.
            let ran = self.output.last().map_or(0., |last| {
                let (at, zero) = last.middle();
                let ran = at + (lost as f64 - zero - at * period) / (period + slope);
                // What came before the last gap was all heard. Nothing says
                // when what follows one without an estimate would be.
                let sure = clock.output.latest.load(Acquire);
                let most = last.gap.max(sure);
                ran.max(last.began.max(sure) as f64).min(most as f64)
            });
            heard = heard.min(clock.played()).min(ran.round() as u64);
        }
        match heard {
            u64::MAX => heard,
            _ => heard.saturating_sub(clock.delay),
        }
    }
}
fn nanos(latency: Duration) -> i64 {
    latency.min(LATENCY).as_nanos() as i64
}

/// A way for every channel of an open input from its callback to the output's,
/// with room for so many frames.
pub fn monitor(frames: usize, channels: usize) -> (MonitorIn, MonitorOut) {
    static WAYS: AtomicU64 = AtomicU64::new(0);
    let channels = channels.max(1);
    let (sender, queue) = RingBuffer::new(frames * channels);
    let block = Arc::new(AtomicUsize::new(0));
    let sender = MonitorIn {
        queue: sender,
        block: block.clone(),
        channels,
    };
    let receiver = MonitorOut {
        queue,
        block,
        cushion: 0,
        flowing: false,
        gone: 0,
        channels,
        way: WAYS.fetch_add(1, Relaxed),
        held: vec![0.; CHUNK * channels],
    };
    (sender, receiver)
}
/// Most frames read at a time.
pub const CHUNK: usize = 1024;
pub struct MonitorIn {
    queue: Producer<f32>,
    block: Arc<AtomicUsize>,
    channels: usize,
}
impl MonitorIn {
    /// Takes `count` whole frames, as far as there is room.
    /// Returns how many that were.
    pub fn push(&mut self, count: usize, samples: impl Iterator<Item = f32>) -> usize {
        self.block.fetch_max(count, Relaxed);
        // A stalled output loses monitoring, never the take.
        let room = count.min(self.queue.slots() / self.channels);
        if let Ok(chunk) = self.queue.write_chunk_uninit(room * self.channels) {
            chunk.fill_from_iter(samples);
        }
        room
    }
}
pub struct MonitorOut {
    queue: Consumer<f32>,
    block: Arc<AtomicUsize>,
    /// Extra frames held back, grown one input block per dropout. A driver
    /// that runs both directions in step never needs any.
    cushion: usize,
    flowing: bool,
    /// Whole frames that were taken out, heard or not.
    pub gone: u64,
    pub channels: usize,
    /// Tells this way from every other one.
    pub way: u64,
    held: Vec<f32>,
}
impl MonitorOut {
    pub fn begin(&mut self, count: usize) {
        let block = self.block.load(Relaxed);
        let ready = self.queue.slots() / self.channels;
        if self.flowing && ready < count {
            self.flowing = false;
            let most = self.queue.buffer().capacity() / self.channels / 4;
            self.cushion = (self.cushion + block).min(most);
        }
        if !self.flowing {
            self.flowing = ready >= count + self.cushion && ready > 0;
        }
        let most = count + self.cushion + if self.flowing { block } else { 2 * block };
        if ready > most
            && let Ok(stale) = self.queue.read_chunk((ready - most) * self.channels)
        {
            stale.commit_all();
            self.gone += (ready - most) as u64;
        }
    }
    /// The next whole frames, up to `CHUNK`, or none while too few
    /// have arrived.
    pub fn read(&mut self, count: usize) -> Option<&[f32]> {
        let held = &mut self.held[..count * self.channels];
        let chunk = self.queue.read_chunk(held.len()).ok();
        let chunk = chunk.filter(|_| self.flowing)?;
        let (first, second) = chunk.as_slices();
        held[..first.len()].copy_from_slice(first);
        held[first.len()..].copy_from_slice(second);
        chunk.commit_all();
        self.gone += count as u64;
        Some(held)
    }
    /// Whether the block that has begun gets all of its frames.
    pub fn flows(&self) -> bool {
        self.flowing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Clock {
        fn captured_by(&self, span: u64) -> Option<u64> {
            let (lead, fit) = self.ending()?;
            Some(self.reach(span, lead, fit.map(|f| f.warp)))
        }
        fn gaps(&self, heard: u64, read: u64) -> bool {
            let lead = self.lead();
            lead.is_some_and(|l| self.broken(heard, l..read as i64))
        }
    }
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
        clock.captured(0, clock.base, Duration::ZERO);
        assert_eq!(clock.lead(), None);
        clock.playing(480, clock.base, Duration::from_millis(10));
        assert_eq!(clock.lead(), Some(580));
        assert_eq!(clock.span(), u64::MAX);
        clock.moved();
        clock.playing(480, clock.base, Duration::from_millis(10));
        clock.moved();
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
            if n % 1000 == 0 {
                clock.follow();
            }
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
            // The first sample came before the gap that moved the rest.
            assert_eq!(clock.unbroken(), clock.lead() == Some(0));
            clock.lead().unwrap()
        };
        assert_eq!((lead(2), lead(10), lead(500)), (2400, 0, 0));
        // Within the plug-in delay, a gap holds up the whole timeline.
        // So does one in the count-off.
        for (delay, counted, whole) in [
            (960, 0, true),
            (959, 0, false),
            (0, 960, true),
            (0, 959, false),
        ] {
            let mut clock = Clock::new(48000, delay, false);
            (clock.rolls[0], clock.counted) = (counted, counted);
            for n in 0..200 {
                if n == 2 {
                    clock.missed_output();
                }
                let at = |ms| clock.base + Duration::from_millis(ms);
                clock.captured(n * 480, at(n * 10), Duration::ZERO);
                let late = if n < 2 { 0 } else { 50 };
                clock.playing(480, at(n * 10 + late), Duration::ZERO);
            }
            assert_eq!(clock.lead(), Some(2400 + delay as i64));
            assert_eq!(clock.unbroken(), whole);
        }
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
    fn a_pass_of_four_frames_between_two_gaps_keeps_its_place() {
        let clock = Clock::new(48000, 0, false);
        clock.plan(4);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        for n in 0..100 {
            clock.playing(480, at(n * 480), Duration::from_millis(10));
        }
        for n in 0..4 {
            clock.captured(n * 96, at(n * 96), Duration::ZERO);
        }
        clock.missed_input(384);
        clock.captured(384, at(480), Duration::ZERO);
        clock.missed_input(388);
        for n in 0..100 {
            clock.captured(388 + n * 96, at(580 + n * 96), Duration::ZERO);
        }
        assert_eq!(clock.lead(), Some(384));
    }
    #[test]
    fn a_loss_after_a_long_stall_returns_to_what_was_heard() {
        let clock = Clock::new(48000, 0, false);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        let ahead = Duration::from_millis(10);
        clock.plan(1921);
        (0..4).for_each(|n| clock.playing(480, at(n * 480), ahead));
        for n in 0..750 {
            clock.captured(n * 16, at(n * 16), Duration::ZERO);
        }
        for n in 0..5000 {
            clock.missed_input(12_000 + n * 16);
            clock.captured(12_000 + n * 16, at(12_016 + n * 32), Duration::ZERO);
        }
        clock.missed_output();
        clock.playing(480, at(33_600), ahead);
        assert_ne!(clock.lead(), Some(480));
        clock.lose(at(33_840));
        assert_eq!((clock.span(), clock.lead()), (1920, Some(480)));
    }
    #[test]
    fn a_gap_on_its_way_to_the_queue_stays_in_view() {
        let anchors = Anchors::new(48000);
        let mut runs = vec![];
        let gaps = |runs: &[Run]| runs.iter().map(|r| r.gap).collect::<Vec<_>>();
        anchors.note(0, 0);
        anchors.miss(480);
        // The first reader comes while the callback is adding the next block.
        let next = anchors.fill(480, 0).unwrap();
        anchors.drain(&mut runs, 96_000, || u64::MAX);
        assert_eq!(gaps(&runs), [480]);
        anchors.noted.store(next, Release);
        anchors.drain(&mut runs, 96_000, || u64::MAX);
        assert_eq!(gaps(&runs), [480, u64::MAX]);
        // The callback resumes between the two looks of a reader, which then
        // sees the gap waiting, in its slot, or both.
        for (n, after) in [(960, false), (1440, true)] {
            anchors.miss(n);
            let mut noted = anchors.noted.load(Acquire);
            let missed = anchors.missed.load(Acquire);
            anchors.note(n, 0);
            if after {
                noted = anchors.noted.load(Acquire);
            }
            anchors.take(&mut runs, 96_000, missed, noted);
            assert!(gaps(&runs).contains(&n));
            anchors.drain(&mut runs, 96_000, || u64::MAX);
            assert_eq!(runs.last().unwrap().gap, u64::MAX);
        }
        assert_eq!(gaps(&runs), [480, 960, 1440, u64::MAX]);
        // Of two gaps before the next block, the first one counts, once.
        anchors.miss(1920);
        anchors.miss(1930);
        anchors.drain(&mut runs, 96_000, || u64::MAX);
        anchors.note(1920, 0);
        anchors.drain(&mut runs, 96_000, || u64::MAX);
        assert_eq!(gaps(&runs), [480, 960, 1440, 1920, u64::MAX]);
    }
    #[test]
    fn a_spared_estimate_after_a_gap_leaves_it_in_place() {
        let clock = Clock::new(48000, 0, false);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        let ahead = Duration::from_secs_f64(32. / 48000.);
        for n in 0..24_000 {
            clock.playing(16, at(n * 16), ahead);
        }
        clock.missed_output();
        clock.playing(16, at(388_800), ahead);
        clock.follow();
        clock.playing(16, at(388_816), ahead);
        clock.lose(at(388_824));
        assert_eq!(clock.span(), 384_000);
        assert!(clock.cut(384_016));
    }
    #[test]
    fn a_loss_after_two_gaps_and_a_full_queue_ends_at_the_second() {
        let clock = Clock::new(48000, 0, false);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        let ahead = Duration::from_secs_f64(16. / 48000.);
        for n in 0..24_000 {
            clock.playing(16, at(n * 16), ahead);
        }
        clock.missed_output();
        clock.playing(16, at(388_800), ahead);
        clock.missed_output();
        clock.lose(at(388_864));
        assert_eq!(clock.span(), 384_016);
        assert!(!clock.cut(384_016) && clock.cut(384_017));
        // The first still ends what can be corrected.
        assert!(clock.view(|v| v.output[0].gap == 384_000));
    }
    #[test]
    fn a_report_after_the_loss_proves_nothing_heard() {
        let clock = Clock::new(48000, 0, false);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        let ahead = Duration::from_secs_f64(16. / 48000.);
        for n in 0..24_000 {
            clock.playing(16, at(n * 16), ahead);
        }
        clock.missed_output();
        clock.playing(16, at(388_800), ahead);
        clock.lose(at(388_808));
        assert_eq!(clock.span(), 384_000);
        clock.missed_output();
        clock.playing(16, at(388_832), ahead);
        assert_eq!(clock.span(), 384_000);
        assert!(clock.cut(384_016));
    }
    #[test]
    fn a_block_after_the_loss_was_never_heard() {
        let clock = Clock::new(48000, 0, false);
        clock.plan(1440);
        let at = |ms| clock.base + Duration::from_millis(ms);
        let ahead = Duration::from_millis(10);
        (0..2).for_each(|n| clock.playing(480, at(n * 10), ahead));
        clock.lose(at(50));
        clock.missed_output();
        clock.playing(480, at(60), ahead);
        clock.lose(at(70));
        assert_eq!(clock.span(), 960);
        assert!(clock.cut(1440) && !clock.cut(960));
    }
    #[test]
    fn a_loss_during_a_look_is_left_to_the_next() {
        let clock = Clock::new(48000, 0, false);
        clock.plan(30_240);
        let at = |us| clock.base + Duration::from_micros(us);
        let ahead = Duration::from_millis(10);
        clock.captured(0, at(0), Duration::ZERO);
        for n in 0..64 {
            let late = if n < 32 { 1000 } else { 0 };
            clock.playing(480, at(n * 10_000 + late), ahead);
        }
        let zero = clock.zero(30_720, at(640_000), nanos(ahead));
        clock.output.note(30_720, zero);
        clock.view(|v| {
            // The block is counted and the output fails after the estimates
            // were taken in.
            clock.commit(30_720, 480);
            clock.lose(at(640_500));
            assert_eq!(v.span(), u64::MAX);
        });
        assert_eq!(clock.span(), 30_264);
        let lead = clock.lead().unwrap() as u64;
        assert_eq!(clock.captured_by(30_240), Some(30_240 + lead));
        assert!(!clock.cut(30_240));
    }
    #[test]
    fn a_block_counts_with_its_timing_or_not_at_all() {
        // The third block is noted before or after the loss, and counted
        // before or after it. Someone may read at any moment.
        for (noted, counted, early) in [
            (false, false, false),
            (false, false, true),
            (true, false, false),
            (true, false, true),
            (true, true, false),
        ] {
            let clock = Clock::new(48000, 0, false);
            clock.plan(480);
            let at = |us| clock.base + Duration::from_micros(us);
            let ahead = Duration::from_millis(10);
            clock.captured(0, at(0), Duration::ZERO);
            clock.playing(480, at(0), ahead);
            clock.playing(480, at(11_000), ahead);
            let note = || {
                clock
                    .output
                    .note(960, clock.zero(960, at(20_000), nanos(ahead)))
            };
            if noted {
                note();
            }
            if early {
                clock.follow();
            }
            if counted {
                clock.commit(960, 480);
            }
            clock.lose(at(20_500));
            let known = |c: &Clock| (c.span(), c.lead(), c.cut(480));
            let before = early.then(|| known(&clock));
            if !noted {
                note();
            }
            if !counted {
                clock.commit(960, 480);
            }
            let wanted = match counted {
                true => (504, Some(480), false),
                false => (456, Some(528), true),
            };
            assert_eq!(known(&clock), wanted, "{noted} {counted} {early}");
            assert!(before.is_none_or(|b| b == wanted));
        }
    }
    #[test]
    fn a_gap_joined_after_a_short_pass_leaves_it_in_place() {
        let mut clock = Clock::new(48000, 0, false);
        clock.output = Anchors::new(8);
        clock.plan(2400);
        let at = |ms| clock.base + Duration::from_millis(ms);
        let ahead = Duration::from_millis(10);
        for n in 0..30 {
            clock.captured(n * 480, at(n * 10), Duration::ZERO);
        }
        (0..4).for_each(|n| clock.playing(480, at(n * 10), ahead));
        clock.missed_output();
        clock.playing(480, at(90), ahead);
        clock.missed_output();
        clock.follow();
        clock.playing(480, at(190), ahead);
        clock.lose(at(195));
        assert_eq!((clock.span(), clock.lead()), (2400, Some(480)));
        // The first gap still lies inside the pass.
        assert!(clock.broken(2400, 0..0) && !clock.broken(1920, 0..0));
    }
    #[test]
    fn both_ends_of_a_joined_gap_count() {
        // Frames 100 to 200 follow a first gap and end at a second one.
        let mut run = Run::new(200, [100, 200]);
        assert_eq!(
            [50, 100, 150, 200].map(|start| run.gap(start)),
            [100, 200, 200, u64::MAX]
        );
        run.gap = 900;
        assert_eq!(run.gap(200), 900);
    }
    #[test]
    fn a_gap_waits_through_any_number_of_reports() {
        for reports in [1, 32_767, 32_768, 65_535, 65_536, 1 << 19, 1 << 20, 1 << 21] {
            for early in [false, true] {
                let anchors = Anchors::new(48000);
                let mut runs = vec![];
                anchors.note(0, 0);
                if early {
                    anchors.drain(&mut runs, 96_000, || u64::MAX);
                }
                (0..reports).for_each(|n| anchors.miss(480 + n));
                anchors.drain(&mut runs, 96_000, || u64::MAX);
                assert_eq!((runs.len(), runs[0].gap), (1, 480));
                anchors.note(480 + reports, 0);
                anchors.drain(&mut runs, 96_000, || u64::MAX);
                assert_eq!((runs.len(), runs[0].gap), (2, 480));
                assert_eq!(runs[1].gap, u64::MAX);
            }
        }
    }
    #[test]
    fn a_queue_full_of_gaps_keeps_their_order() {
        let anchors = Anchors::new(192_000);
        let mut runs = vec![];
        // Often enough for the numbers to start over.
        for round in 0..12 {
            let from = round * 100_000;
            for n in from..from + 96_000 {
                anchors.note(n, 0);
                anchors.miss(n + 1);
            }
            anchors.note(from + 96_000, 0);
            anchors.drain(&mut runs, 96_000, || u64::MAX);
            let last = runs.last().unwrap();
            assert_eq!((last.last, last.gap), (from + 95_999, from + 96_000));
            runs.clear();
        }
    }
    #[test]
    fn a_loss_after_a_full_queue_ends_at_the_gap() {
        let clock = Clock::new(48000, 0, false);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        let ahead = Duration::from_secs_f64(16. / 48000.);
        for n in 0..24_000 {
            clock.playing(16, at(n * 16), ahead);
        }
        clock.missed_output();
        clock.playing(16, at(388_800), ahead);
        clock.lose(at(388_808));
        assert_eq!(clock.span(), 384_000);
        assert!(clock.cut(384_016));
    }
    #[test]
    fn a_full_queue_spares_estimates_but_never_a_gap() {
        let clock = Clock::new(48000, 0, false);
        let at = |ms| clock.base + Duration::from_millis(ms);
        clock.playing(480, at(100_000), Duration::ZERO);
        // Nobody reads for a hundred seconds. A gap comes at the end.
        for n in 0..100_000 {
            clock.captured(n * 48, at(n), Duration::ZERO);
        }
        clock.missed_input(4_800_000);
        clock.captured(4_800_000, at(100_050), Duration::ZERO);
        assert_eq!(clock.lead(), Some(4_800_000));
        assert!(clock.broken(0, 0..4_800_001) && !clock.broken(0, 0..4_800_000));
        clock.captured(4_800_048, at(100_051), Duration::ZERO);
        assert_eq!(clock.lead(), Some(4_797_600));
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
                let read = warp.first(0)..warp.needed(240_000) as i64;
                assert_eq!(clock.broken(240_000, read), broken, "{ppm} {before}");
            }
        }
    }
    #[test]
    fn a_gap_ahead_of_the_punch_in_moves_the_whole_take() {
        // Where a stream loses 20 ms, in hundredths of a second.
        for (input, at, lead) in [
            (false, 100, 960),
            (true, 100, -960),
            (false, 350, 0),
            (true, 350, 0),
        ] {
            for independent in [false, true] {
                let mut clock = Clock::new(48000, 480, independent);
                // Two seconds before a take of one, and two after it.
                clock.rolls = [96_000; 2];
                clock.plan(240_000);
                let time = |ms| clock.base + Duration::from_millis(ms);
                for n in 0..520u64 {
                    let late = 20 * u64::from(n >= at);
                    if n == at && input {
                        clock.missed_input(n * 480);
                    } else if n == at {
                        clock.missed_output();
                    }
                    let [taken, heard] = if input { [late, 0] } else { [0, late] };
                    clock.captured(n * 480, time(n * 10 + taken), Duration::ZERO);
                    clock.playing(480, time(n * 10 + heard), Duration::ZERO);
                }
                let case = (input, at, independent);
                assert_eq!(clock.lead(), Some(480 + lead), "{case:?}");
                let first = 480 + lead + 96_000;
                assert!(!clock.broken(144_000, first..first + 48_000), "{case:?}");
                assert!(clock.broken(240_000, first..first + 144_000) == (at == 350));
                // The file began before the gap, so its time is not known.
                assert_eq!(clock.unbroken(), at == 350, "{case:?}");
                if let Some(end) = clock.captured_by(144_000) {
                    assert!(end >= (144_480 + lead) as u64, "{case:?}");
                }
            }
        }
    }
    #[test]
    fn a_long_pre_roll_drifts_and_its_gaps_are_told_apart() {
        // Two minutes, then ten seconds of a take, and more after it.
        let (before, own) = (120 * 48_000, 480_000);
        for ppm in [-1000., 1000.] {
            let real = 48_000. * (1. + ppm * 1e-6);
            // 20 ms are lost until 5 ms before the punch-in, or as long after the
            // end.
            for (lost, ahead) in [(120. - 0.025, true), (130. + 0.005, false)] {
                let mut clock = Clock::new(48_000, 0, true);
                clock.rolls = [before, 96_000];
                clock.plan(before + own + 96_000);
                let at = |s: f64| clock.base + Duration::from_secs_f64(s);
                let missed = (lost * real) as u64;
                let mut told = false;
                for n in 0..26_300u64 {
                    let played = n * 240;
                    clock.playing(240, at(1. + played as f64 / 48_000.), Duration::ZERO);
                    let late = if played >= missed { 0.02 } else { 0. };
                    if late > 0. && !told {
                        clock.missed_input(missed);
                        told = true;
                    }
                    clock.captured(played, at(1. + played as f64 / real + late), Duration::ZERO);
                    if n % 1000 == 0 {
                        clock.follow();
                    }
                }
                let case = (ppm, ahead);
                let gone = if ahead { 0.02 } else { 0. };
                let punched = (120. - gone) * real;
                let lead = clock.lead().unwrap() + before as i64;
                assert!(
                    (lead as f64 - punched).abs() < 3.,
                    "{case:?} {lead} {punched}"
                );
                let warp = clock.warp().unwrap();
                let read = warp.first(before as i64)..warp.needed(before + own) as i64;
                assert!(!clock.broken(before + own, read), "{case:?}");
                assert_eq!(clock.unbroken(), !ahead);
            }
        }
    }
    #[test]
    fn what_was_played_is_placed_where_the_take_was_heard() {
        for rate in [44100, 48000, 88200, 96000, 176400, 192000] {
            for (ppm, independent) in [(-100., false), (0., true), (100., false), (100., true)] {
                let mut clock = Clock::new(rate, 700, independent);
                clock.rolls = [u64::from(rate) * 2, 0];
                // Away from the zero of the clock, so times ahead of it exist.
                clock.base += Duration::from_secs(100);
                assert!(clock.place().is_none());
                let real = f64::from(rate) * (1. + ppm * 1e-6);
                let begun = clock.base + Duration::from_millis(250);
                let at = |s: f64| begun + Duration::from_secs_f64(s);
                let late = |n: u64| (n * 7919 % 101) as f64 * 1e-6;
                let block = u64::from(rate) / 100;
                for n in 0..60_000 {
                    if n % 1000 == 0 {
                        clock.follow();
                    }
                    let first = (n * block) as f64 / real;
                    let ahead = Duration::from_millis(20);
                    clock.playing(block as usize, at(first + late(n)), ahead);
                }
                let place = clock.place().unwrap();
                let before = (700 + 2 * u64::from(rate)) as f64;
                for second in [0., 1., 2.5, 60., 300., 599.] {
                    let heard = (second - 0.02) * real - before;
                    let error = (place(at(second)) as f64 - heard).abs() / f64::from(rate);
                    assert!(error < 100e-6, "{rate} Hz, {ppm} ppm, {second} s: {error}");
                }
                // A key pressed long before playback stays there.
                let early = place(clock.base - Duration::from_secs(50));
                let wanted = -(50.27 * real + before);
                assert!((early as f64 - wanted).abs() < f64::from(rate) * 1e-3);
            }
        }
    }
    #[test]
    fn notes_follow_playback_through_a_gap() {
        for (ppm, seconds) in [(0., 4), (100., 4), (-100., 60)] {
            let clock = Clock::new(48_000, 0, false);
            clock.plan(seconds * 48_000);
            let real = 48_000. * (1. + ppm * 1e-6);
            let at = |s: f64| clock.base + Duration::from_secs_f64(s);
            // Playback stands still for 100 ms after two seconds.
            let gap = 96_000;
            for n in 0..seconds * 100 {
                let frame = n * 480;
                if frame == gap {
                    assert!(!clock.stalled());
                    clock.missed_output();
                }
                let late = if frame >= gap { 0.1 } else { 0. };
                clock.playing(480, at(1. + frame as f64 / real + late), Duration::ZERO);
                if n % 50 == 0 {
                    clock.follow();
                }
            }
            assert!(clock.stalled());
            let place = clock.place().unwrap();
            let end = seconds as f64;
            for heard in [0.1, 1., 1.99, 2.01, 3., end - 0.05] {
                let late = if heard > 2. { 0.1 } else { 0. };
                let told = place(at(1. + heard * 48_000. / real + late));
                assert!(
                    (told as f64 - heard * 48_000.).abs() < 10.,
                    "{ppm} {heard} {told}"
                );
            }
            // It never goes back.
            let all = (0..4000).map(|n| place(at(n as f64 / 1000.)));
            assert!(all.collect::<Vec<_>>().is_sorted());
            let still = place(at(1. + 96_000. / real + 0.05));
            assert!(still.abs_diff(96_000) < 10, "{still}");
        }
    }
    #[test]
    fn notes_between_two_gaps_in_one_keep_their_order() {
        let clock = Clock::new(48_000, 0, false);
        clock.plan(393_600);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48_000.);
        let play = |blocks: std::ops::Range<u64>, late: u64| {
            for n in blocks {
                clock.playing(16, at(n * 16 + late), Duration::ZERO);
            }
        };
        // Nobody reads for eight seconds, so nothing is known of what is
        // played between the two times that playback stands still.
        play(0..24_000, 0);
        clock.missed_output();
        play(24_000..24_600, 4800);
        clock.missed_output();
        clock.follow();
        play(24_600..30_000, 9600);
        let place = clock.place().unwrap();
        for (heard, late) in [(383_000, 0), (393_700, 9600), (450_000, 9600)] {
            assert!(
                place(at(heard + late)).abs_diff(heard as i64) < 3,
                "{heard}"
            );
        }
        for heard in [384_100, 388_800, 391_200, 393_500] {
            let told = place(at(heard + 4800));
            assert!((384_000..393_600).contains(&told), "{heard} {told}");
            assert!(told.abs_diff(heard as i64) <= 4800, "{heard} {told}");
        }
        let all = (380_000..410_000).step_by(10).map(|n| place(at(n)));
        assert!(all.collect::<Vec<_>>().is_sorted());
        // The second lies right at the end, but the first is within the take.
        assert!(clock.stalled());
        clock.plan(384_000);
        assert!(!clock.stalled());
    }
    #[test]
    fn a_short_take_places_notes_by_its_first_estimates() {
        let clock = Clock::new(48000, 0, false);
        let at = |frames: u64| clock.base + Duration::from_secs_f64(frames as f64 / 48000.);
        (0..10).for_each(|n| clock.playing(480, at(n * 480), Duration::from_millis(10)));
        let place = clock.place().unwrap();
        assert_eq!(
            [480, 960, 4800, 0].map(|n| place(at(n))),
            [0, 480, 4320, -480]
        );
        // Later estimates do not move what was told already.
        clock.missed_output();
        clock.playing(480, at(9600), Duration::from_millis(10));
        assert_eq!(place(at(960)), 480);
    }
    #[test]
    fn drift_through_the_rolls_has_its_room_as_well() {
        let (length, before) = (7_719_000, 300_000_000);
        let spare = |total| spare(48_000, 0, true, total, [before, 0]);
        let passes = record::Passes::endless(length, 1, spare);
        let needed = (passes.total() + before) as f64 * 1.0019;
        assert!(needed < record::riff_limit(1) as f64 && passes.count > 90);
    }
    #[test]
    fn a_gap_right_behind_a_short_take_leaves_it_in_place() {
        for input in [false, true] {
            let mut clock = Clock::new(48000, 480, false);
            clock.rolls = [96_000; 2];
            // The take itself is one block long.
            clock.plan(192_480);
            let time = |ms| clock.base + Duration::from_millis(ms);
            for n in 0..420u64 {
                let late = 20 * u64::from(n >= 202);
                if n == 202 && input {
                    clock.missed_input(n * 480);
                } else if n == 202 {
                    clock.missed_output();
                }
                let [taken, heard] = if input { [late, 0] } else { [0, late] };
                clock.captured(n * 480, time(n * 10 + taken), Duration::ZERO);
                clock.playing(480, time(n * 10 + heard), Duration::ZERO);
            }
            assert_eq!(clock.lead(), Some(480), "{input}");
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
        let (mut input, mut output) = monitor(48000, 1);
        let mut next = 0f32;
        let mut send = |input: &mut MonitorIn, count: usize| {
            let from = next;
            next += count as f32;
            input.push(count, (0..count).map(|i| from + i as f32 + 1.));
        };
        let take = |output: &mut MonitorOut| {
            let mut block = [[0.; 2]; 64];
            output.begin(64);
            if let Some(all) = output.read(64) {
                block = std::array::from_fn(|n| [all[n]; 2]);
            }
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
