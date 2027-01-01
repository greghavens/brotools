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
type Mark = (u64, usize, Instant);
/// The end of the input callback. It never waits and never allocates.
pub struct Tap {
    channel: usize,
    /// All frames of the input since it began, those without room as well.
    frames: u64,
    samples: Producer<f32>,
    marks: Producer<Mark>,
}
impl Tap {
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
            let _ = self.marks.push((first, count, at));
        }
    }
}
/// Estimates of when the input began that count at one time.
const KEPT: usize = 64;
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
    fn read(&mut self, mut tell: impl FnMut(Instant, Code)) {
        while let Ok((first, count, at)) = self.marks.pop() {
            if first > self.next {
                self.reader.skip(first - self.next);
            }
            self.next = first + count as u64;
            // A callback comes a bit early or late, and the samples run evenly.
            let since = at.saturating_duration_since(self.base).as_secs_f64()
                - self.base.saturating_duration_since(at).as_secs_f64();
            let zero = since - first as f64 / self.hz;
            if self.zeros.len() == KEPT {
                self.zeros.pop_front();
            }
            self.zeros.push_back(zero);
            let mut all = self.zeros.iter().copied().collect::<Vec<_>>();
            all.sort_by(f64::total_cmp);
            let middle = all[all.len() / 2];
            if (middle - zero).abs() > 0.1 {
                // The device stood still, and all before that says nothing now.
                self.zeros = VecDeque::from([zero]);
            }
            let Ok(chunk) = self.samples.read_chunk(count) else {
                return;
            };
            for x in chunk {
                if let Some(word) = self.reader.push(x) {
                    let after = Duration::try_from_secs_f64(middle + word.end / self.hz);
                    tell(self.base + after.unwrap_or_default(), word.code);
                }
            }
        }
    }
}
/// What was read from one channel of an open input, for as long as this lives.
pub struct Heard {
    pub words: Receiver<(Instant, Code)>,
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
/// Works out the code for the output callback, one sample after the other.
pub struct Coder {
    /// The output channel that has it, and nothing else.
    pub channel: usize,
    code: Timecode,
    hz: u32,
    /// The frame it is in: from where, up to where, and its wave.
    frame: Option<(u64, u64, Wave)>,
}
impl Coder {
    pub fn new(channel: u16, code: Timecode, hz: u32) -> Self {
        Self {
            channel: channel.into(),
            code,
            hz,
            frame: None,
        }
    }
    /// The code at this sample of the timeline, which can lie ahead of its start.
    pub fn level(&mut self, at: i64) -> f32 {
        let (rate, hz) = (self.code.rate, self.hz);
        let Some(at) = self.code.origin(hz).checked_add_signed(at) else {
            return 0.;
        };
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
