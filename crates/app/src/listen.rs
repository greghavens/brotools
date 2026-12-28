//! Inputs heard through the outputs, during a take or without one.
use super::*;
use cpal::Sample;
use multitrack::{Capture, Inputs, Shared};
use overdub::MonitorIn;
use stage::{Feed, Slot};
use std::sync::{Mutex, atomic::AtomicU32};

/// How loud the left and then the right input is heard on each output. A mono
/// input is the left one.
pub type Gains = [[f32; 2]; 2];

/// One input that can be heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listen {
    /// The caller's own track number.
    pub track: usize,
    pub inputs: Inputs,
    /// From the first block on.
    pub gains: Gains,
}

#[derive(Default)]
struct Level {
    /// Odd while the gains are being written.
    turn: AtomicU64,
    gains: [[AtomicU32; 2]; 2],
    peaks: [[AtomicU32; 2]; 2],
}
/// What the desktop shares with the input callback, for each input.
pub struct Levels(Vec<Level>);
impl Levels {
    /// The desktop alone may call this.
    pub fn set(&self, n: usize, gains: Gains) {
        let Some(level) = self.0.get(n) else { return };
        level.turn.fetch_add(1, SeqCst);
        for (slot, gain) in level.gains.iter().flatten().zip(gains.iter().flatten()) {
            slot.store(gain.to_bits(), SeqCst);
        }
        level.turn.fetch_add(1, SeqCst);
    }
    /// All four gains of one moment, or none while they change.
    fn gains(&self, n: usize) -> Option<Gains> {
        let level = &self.0[n];
        let turn = level.turn.load(SeqCst);
        let read = |g: &AtomicU32| f32::from_bits(g.load(SeqCst));
        let gains = level.gains.each_ref().map(|g| g.each_ref().map(read));
        (turn.is_multiple_of(2) && turn == level.turn.load(SeqCst)).then_some(gains)
    }
    /// Loudest left and right of the input, then of what it adds to the
    /// outputs, since the last call.
    pub fn take(&self, n: usize) -> [[f32; 2]; 2] {
        let take = |p: &AtomicU32| f32::from_bits(p.swap(0, Relaxed));
        self.0.get(n).map_or(Default::default(), |l| {
            l.peaks.each_ref().map(|p| p.each_ref().map(take))
        })
    }
}

/// The input callback's end.
pub struct Monitor {
    out: MonitorIn,
    levels: Arc<Levels>,
    channels: usize,
    /// Left and right device channel. None where the device has no such input.
    pairs: Vec<Option<[usize; 2]>>,
    /// Gains reached by the last frame sent, ramped to the new ones over the
    /// next block.
    last: Vec<Gains>,
    next: Vec<Gains>,
    /// Loudest of each input and of what it adds, in this block.
    loud: Vec<[[f32; 2]; 2]>,
}
impl Monitor {
    pub fn new(list: &[Listen], channels: usize, out: MonitorIn) -> Self {
        let pair = |l: &Listen| {
            let pair = match l.inputs {
                Inputs::Mono(n) => [n; 2],
                Inputs::Stereo(left, right) => [left, right],
            };
            let pair = pair.map(usize::from);
            pair.iter().all(|c| *c < channels).then_some(pair)
        };
        let levels = Levels(list.iter().map(|_| Level::default()).collect());
        for (n, l) in list.iter().enumerate() {
            levels.set(n, l.gains);
        }
        Self {
            out,
            levels: Arc::new(levels),
            channels,
            pairs: list.iter().map(pair).collect(),
            last: vec![Gains::default(); list.len()],
            next: vec![Gains::default(); list.len()],
            loud: vec![Default::default(); list.len()],
        }
    }
    /// Every whole frame of one block.
    pub fn hear<T: SizedSample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        for (n, next) in self.next.iter_mut().enumerate() {
            // A change under way waits for the next block.
            if let Some(gains) = self.levels.gains(n) {
                *next = gains;
            }
        }
        self.loud.fill(Default::default());
        let count = data.len() / self.channels;
        let (pairs, from, to, loud) = (&self.pairs, &self.last, &self.next, &mut self.loud);
        let frames = data.chunks_exact(self.channels).enumerate();
        let mixed = frames.map(|(n, frame)| {
            let ramp = (n + 1) as f32 / count as f32;
            let mut sum = [0.; 2];
            let tracks = pairs.iter().zip(from).zip(to).zip(&mut *loud);
            for (((pair, from), to), loud) in tracks {
                let Some(pair) = pair else { continue };
                let input = pair.map(|c| f32::from_sample(frame[c]));
                // A broken sample must not reach the speakers.
                let input = input.map(|x| if x.is_finite() { x } else { 0. });
                for side in 0..2 {
                    loud[0][side] = loud[0][side].max(input[side].abs());
                }
                if *from == Gains::default() && *to == Gains::default() {
                    continue;
                }
                let gains = between(from, to, ramp);
                for side in 0..2 {
                    let x = input[0] * gains[0][side] + input[1] * gains[1][side];
                    loud[1][side] = loud[1][side].max(x.abs());
                    sum[side] += x;
                }
            }
            sum
        });
        let sent = self.out.push(count, mixed);
        for (level, loud) in self.levels.0.iter().zip(&self.loud) {
            for (slot, loud) in level.peaks.iter().flatten().zip(loud.iter().flatten()) {
                // Nonnegative floats order like their bits.
                slot.fetch_max(loud.to_bits(), Relaxed);
            }
        }
        if sent == count && count > 0 {
            self.last.copy_from_slice(&self.next);
        } else if sent > 0 {
            for (last, next) in self.last.iter_mut().zip(&self.next) {
                *last = between(last, next, sent as f32 / count as f32);
            }
        }
    }
}
fn between(from: &Gains, to: &Gains, at: f32) -> Gains {
    let mut out = *from;
    for (out, to) in out.iter_mut().flatten().zip(to.iter().flatten()) {
        *out += (to - *out) * at;
    }
    out
}

/// Everything the input callback owns. Takes come and go without a gap in what
/// is heard.
pub struct Intake {
    monitor: Monitor,
    takes: Slot<Box<Capture>>,
    take: Option<Box<Capture>>,
}
impl Intake {
    pub fn push<T: SizedSample>(&mut self, data: &[T], now: Instant, latency: Duration)
    where
        f32: FromSample<T>,
    {
        if let Some(old) = self.take.take_if(|t| t.over()) {
            self.takes.give_back(old);
        }
        if self.take.is_none() {
            self.take = self.takes.next();
        }
        self.monitor.hear(data);
        if let Some(take) = &mut self.take {
            take.push(data, now, latency);
        }
    }
}
/// The error callback's end.
#[derive(Clone, Default)]
struct Watch {
    failed: Arc<AtomicBool>,
    notices: Arc<Notices>,
    take: Arc<Mutex<Option<Arc<Shared>>>>,
}
impl Watch {
    fn trouble(&self, kind: cpal::ErrorKind) {
        // The desktop holds this only to name the next take, which has no
        // audio yet then. A failure still ends that one through `failed`.
        if let Ok(take) = self.take.try_lock()
            && let Some(take) = &*take
        {
            take.fault(kind);
        }
        if !self.notices.recoverable(kind, 0) {
            self.failed.store(true, Relaxed);
        }
    }
}

/// An open input. Tracks hear it, and takes are recorded from it.
pub struct Ear {
    stream: Option<cpal::Stream>,
    pub id: String,
    pub levels: Arc<Levels>,
    pub channels: usize,
    takes: Feed<Box<Capture>>,
    watch: Watch,
}
impl Ear {
    /// Opens wide enough for as many of the inputs as the device has.
    #[cfg_attr(test, allow(dead_code))]
    pub fn open(
        setup: &audio_io::Setup,
        list: &[Listen],
        rate: u32,
        out: MonitorIn,
    ) -> Result<Self> {
        let (device, _) = audio_io::pair(setup)?;
        let wishes = list.iter().map(|l| l.inputs.highest());
        let config = multitrack::suit(&device, rate, setup.block, None, wishes)?;
        let id = device.id()?.to_string();
        let (mut ear, intake) = Self::prepare(id, list, usize::from(config.channels()), out);
        let format = config.sample_format();
        let config = audio_io::stream_config(config, setup.block);
        let watch = ear.watch.clone();
        let stream = match format {
            SampleFormat::F32 => input::<f32>(&device, config, intake, watch)?,
            SampleFormat::F64 => input::<f64>(&device, config, intake, watch)?,
            SampleFormat::I32 => input::<i32>(&device, config, intake, watch)?,
            SampleFormat::I24 => input::<cpal::I24>(&device, config, intake, watch)?,
            SampleFormat::I16 => input::<i16>(&device, config, intake, watch)?,
            _ => unreachable!(),
        };
        stream.play()?;
        ear.stream = Some(stream);
        Ok(ear)
    }
    /// Everything but the device.
    pub fn prepare(id: String, list: &[Listen], channels: usize, out: MonitorIn) -> (Self, Intake) {
        let monitor = Monitor::new(list, channels, out);
        let (takes, slot) = stage::slot();
        let ear = Self {
            stream: None,
            id,
            levels: monitor.levels.clone(),
            channels,
            takes,
            watch: Watch::default(),
        };
        let intake = Intake {
            monitor,
            takes: slot,
            take: None,
        };
        (ear, intake)
    }
    /// Whether the open device has these inputs.
    pub fn reaches(&self, inputs: Inputs) -> bool {
        usize::from(inputs.highest()) < self.channels
    }
    /// Records from the next block on. Returns what tells that the device has
    /// failed.
    pub fn attach(&mut self, take: Capture) -> Result<Arc<AtomicBool>> {
        if let Ok(mut seen) = self.watch.take.lock() {
            *seen = Some(take.shared.clone());
        }
        self.takes.send(Box::new(take))?;
        Ok(self.watch.failed.clone())
    }
    /// Whether a real device calls back in its own time.
    pub fn runs(&self) -> bool {
        self.stream.is_some()
    }
    pub fn failed(&self) -> bool {
        self.watch.failed.load(Relaxed)
    }
    /// Frees takes that have ended. Call it now and then.
    pub fn sweep(&mut self) {
        self.takes.sweep();
    }
    #[cfg(test)]
    pub fn unplug(&self) {
        self.watch.trouble(cpal::ErrorKind::DeviceNotAvailable);
    }
    /// The same with the take out of reach just then.
    #[cfg(test)]
    pub fn fail_unseen(&self) {
        self.watch.failed.store(true, Relaxed);
    }
}
#[cfg_attr(test, allow(dead_code))]
fn input<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut intake: Intake,
    watch: Watch,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    Ok(device.build_input_stream(
        config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let now = Instant::now();
            let time = info.timestamp();
            intake.push(data, now, time.callback.duration_since(time.capture));
        },
        move |error| watch.trouble(error.kind()),
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const THROUGH: Gains = [[1., 0.], [0., 1.]];
    const SWAPPED: Gains = [[0., 1.], [1., 0.]];
    fn silent(inputs: Inputs) -> Listen {
        Listen {
            track: 0,
            inputs,
            gains: Gains::default(),
        }
    }
    fn heard(out: &mut overdub::MonitorOut, count: usize) -> Vec<[f32; 2]> {
        let mut frames = vec![[0.; 2]; count];
        out.begin(count);
        out.mix(&mut frames);
        frames
    }
    #[test]
    fn a_change_under_way_never_mixes_two_settings() {
        let (sender, mut out) = overdub::monitor(48000);
        let mut monitor = Monitor::new(&[silent(Inputs::Stereo(0, 1))], 2, sender);
        let levels = monitor.levels.clone();
        let block = [0.5f32, -0.25].repeat(64);
        levels.set(0, THROUGH);
        monitor.hear(&block);
        heard(&mut out, 64);
        // The desktop is stopped halfway through a swap.
        levels.0[0].turn.fetch_add(1, SeqCst);
        for (slot, gain) in levels.0[0].gains[0].iter().zip(SWAPPED[0]) {
            slot.store(gain.to_bits(), SeqCst);
        }
        monitor.hear(&block);
        assert!(heard(&mut out, 64).iter().all(|f| *f == [0.5, -0.25]));
        levels.0[0].turn.fetch_add(1, SeqCst);
        levels.set(0, SWAPPED);
        monitor.hear(&block);
        monitor.hear(&block);
        heard(&mut out, 64);
        assert!(heard(&mut out, 64).iter().all(|f| *f == [-0.25, 0.5]));
    }
    #[test]
    fn a_ramp_goes_on_from_the_last_frame_sent() {
        // Room for 80 frames, so that the fade is cut after 16 of 64.
        let (sender, mut out) = overdub::monitor(80);
        let mut monitor = Monitor::new(&[silent(Inputs::Mono(0))], 1, sender);
        let levels = monitor.levels.clone();
        levels.set(0, [[1.; 2], [0.; 2]]);
        monitor.last = vec![[[1.; 2], [0.; 2]]];
        monitor.hear(&[1f32; 64]);
        levels.set(0, Gains::default());
        monitor.hear(&[1f32; 64]);
        assert_eq!(monitor.last[0][0], [0.75; 2]);
        // Neither a full queue nor an empty block moves it.
        monitor.hear(&[1f32; 64]);
        monitor.hear::<f32>(&[]);
        assert_eq!(monitor.last[0][0], [0.75; 2]);
        let mut last = [1.; 2];
        for _ in 0..20 {
            for frame in heard(&mut out, 16) {
                if frame != [0.; 2] {
                    assert!((last[0] - frame[0]).abs() < 0.05, "{last:?} {frame:?}");
                    last = frame;
                }
            }
            monitor.hear(&[1f32; 16]);
        }
        assert!(last[0] < 0.75);
    }
    #[test]
    fn an_input_is_metered_unheard_and_a_missing_one_is_silent() {
        let (sender, mut out) = overdub::monitor(48000);
        let inputs = [Inputs::Mono(1), Inputs::Mono(7)].map(silent);
        let mut monitor = Monitor::new(&inputs, 2, sender);
        let levels = monitor.levels.clone();
        levels.set(1, [[1.; 2], [0.; 2]]);
        monitor.hear(&[0f32, 0.5, f32::NAN, -0.25]);
        assert_eq!(levels.take(0), [[0.5; 2], [0.; 2]]);
        assert_eq!(levels.take(1), [[0.; 2]; 2]);
        assert_eq!(levels.take(0), [[0.; 2]; 2]);
        assert!(heard(&mut out, 2).iter().all(|f| *f == [0.; 2]));
    }
}
