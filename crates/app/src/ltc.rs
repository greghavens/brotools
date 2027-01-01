//! Linear timecode on its way between the devices and the rest. The input callback copies
//! one channel into a queue that has an end, and a thread of its own reads the code there.
//! The output callback works out each sample of a generated code from where the session
//! plays, so no bounce and no recording of a bus ever holds it.
use super::*;
use brotools_engine::timecode::{Rate, Timecode};
use brotools_surface::{
    ltc::{Reader, Wave},
    timecode::{Code, Kind, Label},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, SyncSender, sync_channel},
};

/// How the code counts at this rate, and how many frames of the session one of its frames
/// is, as it has none faster than 30.
pub fn kind(rate: Rate) -> (Kind, u32) {
    let (kind, own) = match rate.count() {
        24 | 48 => (0, 24),
        25 | 50 | 100 => (1, 25),
        _ if rate.drops() => (2, 30),
        _ => (3, 30),
    };
    (kind, rate.count() / own)
}
/// The label of the code at a frame of the session, counted from midnight.
pub fn labelled(rate: Rate, frame: u64) -> Label {
    let [h, m, s, f] = rate.label(frame);
    [h, m, s, f / kind(rate).1]
}

/// A block of input: its first frame, how many there are, and when it was captured.
/// Something is missing ahead of it, if that is true.
type Mark = (u64, usize, Instant, bool);
/// The end of the input callback. It never waits and never allocates.
pub struct Tap {
    channel: usize,
    /// All frames of the input since it began, those without room as well.
    frames: u64,
    /// The device has lost some since the last block.
    lost: bool,
    samples: Producer<f32>,
    marks: Producer<Mark>,
}
impl Tap {
    /// The device tells that it has lost some input ahead of the next block.
    pub fn lose(&mut self) {
        self.lost = true;
    }
    pub fn push<T: SizedSample>(
        &mut self,
        data: &[T],
        channels: usize,
        now: Instant,
        latency: Duration,
    ) where
        f32: FromSample<T>,
    {
        let count = data.len() / channels.max(1);
        let first = self.frames;
        self.frames += count as u64;
        let own = data.iter().skip(self.channel).step_by(channels.max(1));
        let room = self.channel < channels && self.marks.slots() > 0;
        if room && let Ok(chunk) = self.samples.write_chunk_uninit(count) {
            chunk.fill_from_iter(own.map(|x| f32::from_sample_(*x)));
            let at = now.checked_sub(latency).unwrap_or(now);
            let _ = self
                .marks
                .push((first, count, at, std::mem::take(&mut self.lost)));
        }
    }
}
/// Estimates of when the input began that count at one time.
const KEPT: usize = 64;
/// A block comes this many seconds early or late if nothing is missing ahead of it.
const LOOSE: f64 = 0.02;
/// The other end. It is read beside all callbacks.
struct Listener {
    samples: Consumer<f32>,
    marks: Consumer<Mark>,
    reader: Reader,
    hz: f64,
    base: Instant,
    /// The frame that comes next, unless some are missing.
    next: u64,
    /// When frame zero was captured, by each of the last blocks.
    zeros: VecDeque<f64>,
}
impl Listener {
    /// Tells of each frame that was read, and of nothing where input is missing.
    fn read(&mut self, mut tell: impl FnMut(Instant, Option<Code>)) {
        while let Ok((first, count, at, lost)) = self.marks.pop() {
            let skipped = first.saturating_sub(self.next);
            self.next = first + count as u64;
            // A callback comes a bit early or late, and the samples run evenly.
            let since = at.saturating_duration_since(self.base).as_secs_f64()
                - self.base.saturating_duration_since(at).as_secs_f64();
            let zero = since - first as f64 / self.hz;
            let middle = |zeros: &VecDeque<f64>| {
                let mut all = zeros.iter().copied().collect::<Vec<_>>();
                all.sort_by(f64::total_cmp);
                all.get(all.len() / 2).copied()
            };
            let moved = middle(&self.zeros).is_some_and(|m| (m - zero).abs() > LOOSE);
            if skipped > 0 || lost || moved {
                // All before that says nothing of what follows.
                self.reader.skip(skipped);
                self.zeros.clear();
                tell(at, None);
            }
            if self.zeros.len() == KEPT {
                self.zeros.pop_front();
            }
            self.zeros.push_back(zero);
            let middle = middle(&self.zeros).unwrap_or(zero);
            let Ok(chunk) = self.samples.read_chunk(count) else {
                return;
            };
            for x in chunk {
                if let Some(word) = self.reader.push(x) {
                    let after = Duration::try_from_secs_f64(middle + word.end / self.hz);
                    tell(self.base + after.unwrap_or_default(), Some(word.code));
                }
            }
        }
    }
}
/// What was read from one channel of an open input, for as long as this lives.
pub struct Heard {
    pub words: Receiver<(Instant, Option<Code>)>,
    stop: Arc<AtomicBool>,
}
impl Drop for Heard {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
fn line(channel: u16, hz: u32) -> (Tap, Listener) {
    // A second of it, in blocks of sixteen frames at least.
    let (samples, queue) = RingBuffer::new(hz as usize);
    let (marks, read) = RingBuffer::new(hz as usize / 16);
    let tap = Tap {
        channel: channel.into(),
        frames: 0,
        lost: false,
        samples,
        marks,
    };
    let listener = Listener {
        samples: queue,
        marks: read,
        reader: Reader::new(hz),
        hz: hz.into(),
        base: Instant::now(),
        next: 0,
        zeros: VecDeque::new(),
    };
    (tap, listener)
}
/// Reads the code from this channel. `wake` is called after each frame of it.
pub fn listen(channel: u16, hz: u32, wake: impl Fn() + Send + 'static) -> Result<(Tap, Heard)> {
    let (tap, mut listener) = line(channel, hz);
    let (tell, words): (SyncSender<_>, _) = sync_channel(256);
    let stop = Arc::new(AtomicBool::new(false));
    let ended = stop.clone();
    let thread = thread::Builder::new().name("linear-timecode".into());
    thread.spawn(move || {
        while !ended.load(Relaxed) {
            listener.read(|at, code| {
                if tell.try_send((at, code)).is_ok() {
                    wake();
                }
            });
            thread::sleep(Duration::from_millis(4));
        }
    })?;
    Ok((tap, Heard { words, stop }))
}

/// How loud the generated code is: -12 dB of full scale.
const LEVEL: f32 = 0.25;
/// What is given out now is heard this much later at most, in samples.
const LATEST: usize = 1 << 18;
/// Nothing of the timeline.
const REST: u64 = u64::MAX;
/// Works out the code for the output callback, one sample after the other.
pub struct Coder {
    /// The output channel that has it, and nothing else.
    pub channel: usize,
    code: Timecode,
    hz: u32,
    /// The frame it is in: from where, up to where, and its wave.
    frame: Option<(u64, u64, Wave)>,
    /// The places given out last, and how many there were since playback set out.
    places: Box<[u64]>,
    given: u64,
}
impl Coder {
    pub fn new(channel: u16, code: Timecode, hz: u32) -> Self {
        Self {
            channel: channel.into(),
            code,
            hz,
            frame: None,
            places: vec![REST; LATEST].into(),
            given: 0,
        }
    }
    /// Nothing plays, or it goes on elsewhere.
    pub fn rest(&mut self) {
        self.given = 0;
    }
    /// This place is given out now, or nothing behind the end. Plug-ins hold it back for
    /// so long, and the code is that of what is heard.
    pub fn next(&mut self, place: Option<u64>, late: usize) -> f32 {
        let most = LATEST as u64;
        self.places[(self.given % most) as usize] = place.unwrap_or(REST);
        let heard = self.given.checked_sub(late as u64);
        self.given += 1;
        let heard = heard.filter(|_| (late as u64) < most);
        match heard.map(|n| self.places[(n % most) as usize]) {
            Some(place) if place != REST => self.level(place),
            _ => 0.,
        }
    }
    /// The code at this sample of the timeline.
    pub fn level(&mut self, at: u64) -> f32 {
        let (rate, hz) = (self.code.rate, self.hz);
        let at = self.code.origin(hz).saturating_add(at);
        let (from, to, wave) = match self.frame {
            Some(own) if (own.0..own.1).contains(&at) => own,
            _ => {
                let (kind, by) = kind(rate);
                let by = u64::from(by);
                let frame = rate.frame_at(at, hz) / by * by;
                let wave = Wave::new(labelled(rate, frame), kind);
                let [from, to] = [frame, frame + by].map(|f| rate.sample_of(f, hz));
                *self.frame.insert((from, to, wave))
            }
        };
        let long = (to - from).max(1) as f64;
        let part = (at - from) as f64;
        wave.over(part / long, (part + 1.) / long) * LEVEL
    }
}
