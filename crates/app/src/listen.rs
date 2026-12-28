//! Inputs heard through the outputs, during a take or without one.
use super::*;
use cpal::Sample;
use multitrack::Inputs;
use overdub::MonitorIn;
use std::sync::atomic::AtomicU32;

/// How loud the left and then the right input is heard on each output. A mono
/// input is the left one.
pub type Gains = [[f32; 2]; 2];

/// One input that can be heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listen {
    /// The caller's own track number.
    pub track: usize,
    pub inputs: Inputs,
    /// From the first block of a take on.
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
    pub fn new(inputs: &[Inputs], channels: usize, out: MonitorIn) -> Self {
        let pair = |i: &Inputs| {
            let pair = match *i {
                Inputs::Mono(n) => [n; 2],
                Inputs::Stereo(left, right) => [left, right],
            };
            let pair = pair.map(usize::from);
            pair.iter().all(|c| *c < channels).then_some(pair)
        };
        Self {
            out,
            levels: Arc::new(Levels(inputs.iter().map(|_| Level::default()).collect())),
            channels,
            pairs: inputs.iter().map(pair).collect(),
            last: vec![Gains::default(); inputs.len()],
            next: vec![Gains::default(); inputs.len()],
            loud: vec![Default::default(); inputs.len()],
        }
    }
    pub fn levels(&self) -> Arc<Levels> {
        self.levels.clone()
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

/// An open input that is only heard.
pub struct Ear {
    _stream: Option<cpal::Stream>,
    pub levels: Arc<Levels>,
    pub failed: Arc<AtomicBool>,
    channels: usize,
}
impl Ear {
    /// Opens wide enough for as many of the inputs as the device has.
    pub fn open(
        setup: &audio_io::Setup,
        list: &[Listen],
        rate: u32,
        out: MonitorIn,
    ) -> Result<Self> {
        let (device, _) = audio_io::pair(setup)?;
        let wishes = list.iter().map(|l| l.inputs.highest());
        let config = multitrack::suit(&device, rate, setup.block, None, wishes)?;
        let (mut ear, monitor) = Self::prepare(list, usize::from(config.channels()), out);
        let format = config.sample_format();
        let config = audio_io::stream_config(config, setup.block);
        let failed = ear.failed.clone();
        let stream = match format {
            SampleFormat::F32 => input::<f32>(&device, config, monitor, failed)?,
            SampleFormat::F64 => input::<f64>(&device, config, monitor, failed)?,
            SampleFormat::I32 => input::<i32>(&device, config, monitor, failed)?,
            SampleFormat::I24 => input::<cpal::I24>(&device, config, monitor, failed)?,
            SampleFormat::I16 => input::<i16>(&device, config, monitor, failed)?,
            _ => unreachable!(),
        };
        stream.play()?;
        ear._stream = Some(stream);
        Ok(ear)
    }
    /// Everything but the device.
    pub fn prepare(list: &[Listen], channels: usize, out: MonitorIn) -> (Self, Monitor) {
        let inputs = list.iter().map(|l| l.inputs).collect::<Vec<_>>();
        let monitor = Monitor::new(&inputs, channels, out);
        let ear = Self {
            _stream: None,
            levels: monitor.levels(),
            failed: Default::default(),
            channels,
        };
        (ear, monitor)
    }
    /// Whether the open device has these inputs.
    pub fn reaches(&self, inputs: Inputs) -> bool {
        usize::from(inputs.highest()) < self.channels
    }
}
fn input<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut monitor: Monitor,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let notices = Notices::default();
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| monitor.hear(data),
        move |error| {
            if !notices.recoverable(error.kind(), 0) {
                failed.store(true, Relaxed);
            }
        },
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const THROUGH: Gains = [[1., 0.], [0., 1.]];
    const SWAPPED: Gains = [[0., 1.], [1., 0.]];
    fn heard(out: &mut overdub::MonitorOut, count: usize) -> Vec<[f32; 2]> {
        let mut frames = vec![[0.; 2]; count];
        out.begin(count);
        out.mix(&mut frames);
        frames
    }
    #[test]
    fn a_change_under_way_never_mixes_two_settings() {
        let (sender, mut out) = overdub::monitor(48000);
        let mut monitor = Monitor::new(&[Inputs::Stereo(0, 1)], 2, sender);
        let levels = monitor.levels();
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
        let mut monitor = Monitor::new(&[Inputs::Mono(0)], 1, sender);
        let levels = monitor.levels();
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
        let inputs = [Inputs::Mono(1), Inputs::Mono(7)];
        let mut monitor = Monitor::new(&inputs, 2, sender);
        let levels = monitor.levels();
        levels.set(1, [[1.; 2], [0.; 2]]);
        monitor.hear(&[0f32, 0.5, f32::NAN, -0.25]);
        assert_eq!(levels.take(0), [[0.5; 2], [0.; 2]]);
        assert_eq!(levels.take(1), [[0.; 2]; 2]);
        assert_eq!(levels.take(0), [[0.; 2]; 2]);
        assert!(heard(&mut out, 2).iter().all(|f| *f == [0.; 2]));
    }
}
