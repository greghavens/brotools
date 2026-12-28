//! Records any set of an interface's inputs in one stream, each to its own
//! track and file. One interleaved queue keeps every track sample-aligned.
//! The callback owns no file handles or blocking primitives.
use super::*;
use cpal::Sample;
use overdub::{Clock, MonitorIn, Tap};
use record::Passes;
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    io::{BufWriter, Seek, Write},
    sync::atomic::{
        AtomicU32,
        Ordering::{Acquire, Release},
    },
};

/// Channels of the input device, counted from zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Inputs {
    Mono(u16),
    Stereo(u16, u16),
}
impl Inputs {
    fn list(self) -> Vec<u16> {
        match self {
            Self::Mono(n) => vec![n],
            Self::Stereo(left, right) => vec![left, right],
        }
    }
}

impl From<audio_io::Pick> for Inputs {
    fn from(pick: audio_io::Pick) -> Self {
        if pick.stereo {
            Self::Stereo(pick.first, pick.last())
        } else {
            Self::Mono(pick.first)
        }
    }
}

/// One armed track.
#[derive(Clone, Debug)]
pub struct Armed {
    /// The caller's own track number, returned with the finished take.
    pub track: usize,
    pub inputs: Inputs,
    /// A new WAV file. A free name beside it is used if it appears meanwhile.
    pub path: PathBuf,
    /// Left and right monitor gain. Zero leaves the input unheard.
    pub monitor: [f32; 2],
}

struct Shared {
    passes: Option<Passes>,
    clock: Option<Arc<Clock>>,
    /// Captured frames after which the take is complete.
    limit: AtomicU64,
    frames: AtomicU64,
    high_water: AtomicU64,
    /// Two per track.
    peaks: Vec<AtomicU32>,
    gains: Vec<AtomicU32>,
    notices: Notices,
    failed: AtomicBool,
    stop: AtomicBool,
}
impl Shared {
    fn new(armed: &[Armed], passes: Option<Passes>, clock: Option<Arc<Clock>>) -> Self {
        let limit = passes.map_or(u64::MAX, Passes::total);
        Self {
            passes,
            // The clock has yet to show how many frames precede the start.
            limit: AtomicU64::new(if clock.is_some() { u64::MAX } else { limit }),
            clock,
            frames: AtomicU64::new(0),
            high_water: AtomicU64::new(0),
            peaks: (0..2 * armed.len()).map(|_| AtomicU32::new(0)).collect(),
            gains: armed
                .iter()
                .flat_map(|a| a.monitor)
                .map(|g| AtomicU32::new(g.to_bits()))
                .collect(),
            notices: Notices::default(),
            failed: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        }
    }
    /// Heard frames the take may cover.
    fn span(&self) -> u64 {
        let total = self.passes.map_or(u64::MAX, Passes::total);
        total.min(self.clock.as_ref().map_or(u64::MAX, |c| c.span()))
    }
    fn lead(&self) -> i64 {
        self.clock.as_ref().and_then(|c| c.lead()).unwrap_or(0)
    }
    /// The device reported trouble, which no longer matters after the end.
    fn fault(&self, kind: cpal::ErrorKind) {
        let frames = self.frames.load(Relaxed);
        if frames < self.limit.load(Relaxed) && !self.notices.recoverable(kind, frames) {
            self.failed.store(true, Release);
        }
    }
    /// Runs on the writer thread. Later calls can only shorten the take.
    fn bound(&self) {
        let Some(clock) = &self.clock else { return };
        let span = self.span();
        if span != u64::MAX && clock.settled() {
            let end = span.saturating_add_signed(self.lead());
            self.limit.fetch_min(end, Release);
        }
    }
}

struct Monitor {
    out: MonitorIn,
    /// Gains reached by the last block, ramped to the new ones over the next.
    last: Vec<[f32; 2]>,
    next: Vec<[f32; 2]>,
}
/// Everything the input callback owns.
struct Capture {
    queue: Producer<f32>,
    shared: Arc<Shared>,
    /// Device channels in queue order, and the meter each one feeds.
    lanes: Vec<(usize, usize)>,
    /// Left and right device channel per track.
    pairs: Vec<[usize; 2]>,
    peaks: Vec<f32>,
    channels: usize,
    seen: u64,
    monitor: Option<Monitor>,
}
impl Capture {
    fn new(
        armed: &[Armed],
        channels: usize,
        shared: Arc<Shared>,
        queue: Producer<f32>,
        monitor: Option<MonitorIn>,
    ) -> Self {
        let lanes = armed
            .iter()
            .enumerate()
            .flat_map(|(i, a)| {
                let list = a.inputs.list().into_iter().enumerate();
                list.map(move |(side, c)| (usize::from(c), 2 * i + side))
            })
            .collect::<Vec<_>>();
        let pairs = armed.iter().map(|a| match a.inputs {
            Inputs::Mono(n) => [usize::from(n); 2],
            Inputs::Stereo(l, r) => [usize::from(l), usize::from(r)],
        });
        Self {
            queue,
            shared,
            peaks: vec![0.; lanes.len()],
            lanes,
            pairs: pairs.collect(),
            channels,
            seen: 0,
            monitor: monitor.map(|out| Monitor {
                out,
                last: vec![[0.; 2]; armed.len()],
                next: vec![[0.; 2]; armed.len()],
            }),
        }
    }
    fn push<T: SizedSample>(&mut self, data: &[T], now: Instant, latency: Duration)
    where
        f32: FromSample<T>,
    {
        if !data.len().is_multiple_of(self.channels) {
            self.shared.failed.store(true, Release);
            return;
        }
        if let Some(clock) = &self.shared.clock {
            clock.captured(self.seen, now, latency);
        }
        self.seen += (data.len() / self.channels) as u64;
        self.hear(data);
        self.keep(data);
    }
    fn hear<T: SizedSample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        let Some(Monitor { out, last, next }) = &mut self.monitor else {
            return;
        };
        for (i, gain) in next.iter_mut().enumerate() {
            *gain = [0, 1].map(|s| f32::from_bits(self.shared.gains[2 * i + s].load(Relaxed)));
        }
        let count = data.len() / self.channels;
        let (pairs, from, to) = (&self.pairs, &*last, &*next);
        let mixed = data
            .chunks_exact(self.channels)
            .enumerate()
            .map(|(n, frame)| {
                let ramp = (n + 1) as f32 / count as f32;
                let mut sum = [0.; 2];
                for ((pair, from), to) in pairs.iter().zip(from).zip(to) {
                    if *from == [0.; 2] && *to == [0.; 2] {
                        continue;
                    }
                    for side in 0..2 {
                        let gain = from[side] + (to[side] - from[side]) * ramp;
                        sum[side] += f32::from_sample(frame[pair[side]]) * gain;
                    }
                }
                sum
            });
        out.push(count, mixed);
        last.copy_from_slice(next);
    }
    fn keep<T: SizedSample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        let shared = &*self.shared;
        if shared.failed.load(Relaxed) {
            return;
        }
        let room = shared
            .limit
            .load(Acquire)
            .saturating_sub(shared.frames.load(Relaxed));
        let frames = data.chunks_exact(self.channels);
        let mut count = frames
            .len()
            .min(usize::try_from(room).unwrap_or(usize::MAX));
        if count == 0 {
            return;
        }
        let width = self.lanes.len();
        let free = self.queue.slots();
        let used = self.queue.buffer().capacity() - free;
        shared
            .high_water
            .fetch_max((used + count * width) as u64, Relaxed);
        // All tracks lose the same block, so they stay aligned.
        if count * width > free {
            shared.failed.store(true, Release);
            return;
        }
        self.peaks.fill(0.);
        let mut fault = false;
        for (n, frame) in frames.clone().take(count).enumerate() {
            for (peak, (channel, _)) in self.peaks.iter_mut().zip(&self.lanes) {
                let x = f32::from_sample(frame[*channel]).abs();
                fault |= !x.is_finite();
                *peak = peak.max(x);
            }
            if fault {
                count = n;
                break;
            }
        }
        let lanes = &self.lanes;
        let samples = frames
            .take(count)
            .flat_map(|frame| lanes.iter().map(|lane| f32::from_sample(frame[lane.0])));
        if let Ok(chunk) = self.queue.write_chunk_uninit(count * width) {
            chunk.fill_from_iter(samples);
        }
        for (peak, (_, meter)) in self.peaks.iter().zip(&self.lanes) {
            // Nonnegative floats order like their bits.
            shared.peaks[*meter].fetch_max(peak.to_bits(), Relaxed);
        }
        shared.frames.fetch_add(count as u64, Release);
        if fault {
            shared.failed.store(true, Release);
        }
    }
}

fn capacity(rate: u32, width: usize) -> usize {
    // Ten seconds, up to 64 MB. Whole frames only.
    let most = (16_000_000 / width).max(16384);
    (rate as usize).saturating_mul(10).clamp(16384, most) * width
}

struct File {
    temp: tempfile::NamedTempFile,
    path: PathBuf,
    channels: u16,
}
/// Where each take ended up, or why it did not.
type Written = Vec<std::result::Result<PathBuf, String>>;

/// Move everything queued to disk until told to stop, then publish each file.
fn write(
    queue: &mut Consumer<f32>,
    shared: &Shared,
    mut files: Vec<File>,
    rate: u32,
) -> (u64, Written) {
    // Never unlink a recoverable take on an I/O error. A failed flush may
    // leave an incomplete WAV, so preserve the path for inspection.
    for file in &mut files {
        file.temp.disable_cleanup(true);
    }
    let (frames, faults) = fill(queue, shared, &mut files, rate);
    if faults.iter().any(Option::is_some) {
        shared.failed.store(true, Release);
    }
    let publish = |(file, fault): (File, Option<String>)| {
        let retained = file.temp.path().to_owned();
        if let Some(e) = fault {
            let kept = retained.display();
            return Err(format!(
                "recording write failed: {e}. Unfinished take retained at {kept}"
            ));
        }
        if frames == 0 {
            let _ = file.temp.close();
            return Err("capture stopped before receiving any audio".into());
        }
        Ok(settle(file.temp, &file.path).unwrap_or(retained))
    };
    let written = files.into_iter().zip(faults).map(publish).collect();
    (frames, written)
}

/// Give the file its name, or a free one beside it.
fn settle(mut temp: tempfile::NamedTempFile, path: &Path) -> Option<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    for i in 1..1024 {
        let target = if i == 1 {
            path.to_owned()
        } else {
            path.with_file_name(format!("{stem} {i}.wav"))
        };
        match temp.persist_noclobber(&target) {
            Ok(_) => return Some(target),
            Err(e) => {
                temp = e.file;
                if !target.exists() {
                    break;
                }
            }
        }
    }
    let _ = temp.keep();
    None
}

fn fill(
    queue: &mut Consumer<f32>,
    shared: &Shared,
    files: &mut [File],
    rate: u32,
) -> (u64, Vec<Option<String>>) {
    let widths = files.iter().map(|f| f.channels).collect::<Vec<_>>();
    let width = widths.iter().map(|n| usize::from(*n)).sum::<usize>();
    let owner = widths
        .iter()
        .enumerate()
        .flat_map(|(i, n)| std::iter::repeat_n(i, usize::from(*n)))
        .collect::<Vec<_>>();
    let mut faults = vec![None; files.len()];
    let mut writers = files
        .iter_mut()
        .zip(&mut faults)
        .map(|(file, fault)| {
            let spec = hound::WavSpec {
                channels: file.channels,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let writer = hound::WavWriter::new(BufWriter::new(file.temp.as_file_mut()), spec);
            writer.map_err(|e| *fault = Some(e.to_string())).ok()
        })
        .collect::<Vec<_>>();
    if faults.iter().any(Option::is_some) {
        shared.failed.store(true, Release);
    }
    let limit = record::riff_limit(widths.iter().copied().max().unwrap_or(1));
    let mut frames = 0;
    loop {
        shared.bound();
        // Read before draining, so nothing queued by then is missed.
        let stopped = shared.stop.load(Acquire) || shared.failed.load(Acquire);
        loop {
            // Checkpoint the headers once a second.
            let second = u64::from(rate) - frames % u64::from(rate);
            let most = second.min(limit - frames).min(4096) as usize;
            let count = (queue.slots() / width).min(most);
            let Ok(chunk) = queue.read_chunk(count * width) else {
                break;
            };
            if count == 0 {
                break;
            }
            let (first, second) = chunk.as_slices();
            for (x, i) in first.iter().chain(second).zip(owner.iter().cycle()) {
                if let Some(Err(e)) = writers[*i].as_mut().map(|w| w.write_sample(*x)) {
                    // The other tracks keep what is already queued.
                    faults[*i] = Some(e.to_string());
                    writers[*i] = None;
                    shared.failed.store(true, Release);
                }
            }
            chunk.commit_all();
            frames += count as u64;
            if frames.is_multiple_of(u64::from(rate)) {
                flush(&mut writers, &mut faults);
                if faults.iter().any(Option::is_some) {
                    shared.failed.store(true, Release);
                }
            }
        }
        // A planned take may end exactly at the limit.
        let full = frames == limit;
        if full && shared.limit.load(Relaxed) != limit {
            shared.failed.store(true, Release);
        }
        if stopped || full {
            break;
        }
        thread::sleep(Duration::from_millis(4));
    }
    for (writer, fault) in writers.into_iter().zip(&mut faults) {
        if let Some(Err(e)) = writer.map(hound::WavWriter::finalize) {
            fault.get_or_insert(e.to_string());
        }
    }
    for (file, fault) in files.iter().zip(&mut faults) {
        if let Err(e) = file.temp.as_file().sync_all() {
            fault.get_or_insert(e.to_string());
        }
    }
    (frames, faults)
}
fn flush<W: Write + Seek>(
    writers: &mut [Option<hound::WavWriter<W>>],
    faults: &mut [Option<String>],
) {
    for (writer, fault) in writers.iter_mut().zip(faults) {
        if let Some(Err(e)) = writer.as_mut().map(hound::WavWriter::flush) {
            fault.get_or_insert(e.to_string());
        }
    }
}

/// Part of a recording and where it belongs on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub pass: u32,
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
}
/// One track's finished recording.
#[derive(Clone, Debug)]
pub struct TrackTake {
    #[allow(dead_code)] // The editor arms one track.
    pub track: usize,
    pub path: PathBuf,
    /// Timeline frame where recording was asked to begin.
    pub start: u64,
    /// Captured frames before that point, negative if capture began late.
    pub lead: i64,
    /// Frames of the file's audio after `lead` that belong to the take.
    pub span: u64,
    pub rate: u32,
    pub passes: Option<Passes>,
    pub partial: bool,
    pub notices: String,
}
impl TrackTake {
    /// Clips for a file of `total` frames, one per loop pass.
    pub fn placements(&self, total: u64) -> Vec<Placement> {
        let heard = i128::from(total) - i128::from(self.lead);
        let heard = heard.min(i128::from(self.span));
        let first = (-i128::from(self.lead)).max(0);
        let (length, count) = self
            .passes
            .map_or((heard.max(1), 1), |p| (i128::from(p.frames), p.count));
        (0..count)
            .map(|pass| (pass, i128::from(pass) * length))
            .filter_map(|(pass, at)| {
                let from = at.max(first);
                let frames = (at + length).min(heard) - from;
                (frames > 0).then(|| Placement {
                    pass,
                    start: self.start + (from - at) as u64,
                    offset: (from + i128::from(self.lead)) as u64,
                    frames: frames as u64,
                })
            })
            .collect()
    }
    /// A session holding only this take, its clips in place and media bound.
    pub fn session(&self, project: &Path) -> Result<Session> {
        let mut doc = Session::stems(project, std::slice::from_ref(&self.path))?;
        if doc.sample_rate != self.rate {
            return Err("recorded sample rate changed".into());
        }
        doc.bind_media(project)?;
        let mut source = doc.tracks.pop().ok_or("no recorded source")?;
        if self.partial {
            source.name.push_str(" [partial]");
        }
        if !self.notices.is_empty() {
            source.name.push_str(&format!(" [{}]", self.notices));
        }
        for place in self.placements(source.clips[0].frames) {
            let mut track = source.clone();
            if self.passes.is_some() {
                track.mute = place.pass != 0;
                track.name = format!("{} · Pass {}", track.name, place.pass + 1);
                track.take = Some(brotools_engine::Take {
                    group: 1,
                    lane: place.pass,
                    side: 0,
                });
            }
            let clip = &mut track.clips[0];
            (clip.start, clip.offset, clip.frames) = (place.start, place.offset, place.frames);
            doc.tracks.push(track);
        }
        if doc.tracks.is_empty() {
            return Err("recording ended before playback was heard".into());
        }
        Ok(doc)
    }
    /// Save the take's position in a session of its own beside the recording.
    pub fn recover(&self) -> Result<PathBuf> {
        for i in 0..1024 {
            let target = if i == 0 {
                self.path.with_added_extension("recovery.brotools")
            } else {
                self.path
                    .with_added_extension(format!("{i}.recovery.brotools"))
            };
            if target.try_exists()? {
                continue;
            }
            match self.session(&target)?.save_new(&target) {
                Ok(()) => return Ok(target),
                Err(_) if target.try_exists()? => continue,
                Err(e) => return Err(e),
            }
        }
        Err("recovery filenames occupied".into())
    }
}

pub struct Finished {
    pub takes: Vec<TrackTake>,
    /// Tracks without a usable take, and where any audio was kept.
    pub errors: Vec<(usize, String)>,
}

/// A running recording. Dropping it stops and still publishes the files.
pub struct Multitrack {
    pub input_label: String,
    pub start: u64,
    pub rate: u32,
    stream: Option<cpal::Stream>,
    writer: Option<thread::JoinHandle<(u64, Written)>>,
    shared: Arc<Shared>,
    tracks: Vec<usize>,
    playback: Option<Arc<Control>>,
    capacity: usize,
}
impl Multitrack {
    /// Record with playback stopped. Nothing is monitored.
    #[allow(dead_code)] // The editor goes through `record::Recording`.
    pub fn record(
        armed: &[Armed],
        hz: Option<u32>,
        start: u64,
        setup: &audio_io::Setup,
        passes: Option<Passes>,
    ) -> Result<Self> {
        let device = audio_io::resolve(setup.input.as_deref(), true)?;
        let rate = match hz {
            Some(rate) => rate,
            None => device.default_input_config()?.sample_rate(),
        };
        Self::on(&device, armed, rate, start, setup.block, passes)
    }
    pub(crate) fn on(
        device: &cpal::Device,
        armed: &[Armed],
        rate: u32,
        start: u64,
        block: Option<u32>,
        passes: Option<Passes>,
    ) -> Result<Self> {
        let take = Self::open(device, armed, rate, start, block, passes, None)?;
        take.begin()?;
        Ok(take)
    }
    /// Record while `player` plays from `start`. Keep the playback open until
    /// the take is finished. A pause, stop or seek through it ends the take.
    /// With passes, first loop the player over the same range.
    #[allow(dead_code)] // The editor still records with playback stopped.
    pub fn overdub(
        armed: &[Armed],
        mut player: Player,
        start: u64,
        setup: &audio_io::Setup,
        passes: Option<Passes>,
    ) -> Result<(Self, Playback)> {
        let (input, output) = audio_io::pair(setup)?;
        let (rate, block) = (player.sample_rate(), setup.block);
        player.seek(start);
        let clock = Arc::new(Clock::new(rate, player.latency() as u64));
        let (sender, monitor) = overdub::monitor(rate);
        let duplex = Some((clock.clone(), sender));
        let mut take = Self::open(&input, armed, rate, start, block, passes, duplex)?;
        let playback = open_output(
            player,
            &output,
            block,
            setup.output_pick,
            Some(Tap { clock, monitor }),
        )?;
        take.playback = Some(playback.ctrl.clone());
        take.begin()?;
        // Capture must already be running when the first note is heard.
        let since = Instant::now();
        while take.frames() == 0 && !take.failed() && since.elapsed() < Duration::from_millis(500) {
            thread::sleep(Duration::from_millis(1));
        }
        if let Err(e) = playback._stream.play() {
            // Nothing was heard, so these moments are not a take.
            for take in take.finish().takes {
                let _ = std::fs::remove_file(take.path);
            }
            return Err(e.into());
        }
        Ok((take, playback))
    }
    fn open(
        device: &cpal::Device,
        armed: &[Armed],
        rate: u32,
        start: u64,
        block: Option<u32>,
        passes: Option<Passes>,
        duplex: Option<(Arc<Clock>, MonitorIn)>,
    ) -> Result<Self> {
        let highest = armed.iter().flat_map(|a| a.inputs.list()).max();
        let reach = audio_io::Pick {
            first: highest.unwrap_or(0),
            stereo: false,
        };
        let native = device.default_input_config()?.channels();
        let configs = device.supported_input_configs()?;
        let chosen = audio_io::choose_input(configs, rate, block, Some(reach), native);
        let (config, _) = chosen.ok_or_else(|| {
            format!("device cannot record input {reach} at {rate} Hz and requested buffer size")
        })?;
        let name = device.description().map(|d| d.name().to_owned());
        let format = config.sample_format();
        let input_label = format!("{} · {format:?}", name.unwrap_or("Input".into()));
        let channels = usize::from(config.channels());
        let (mut take, capture) = Self::prepare(armed, channels, rate, start, passes, duplex)?;
        let config = audio_io::stream_config(config, block);
        let stream = match format {
            SampleFormat::F32 => input::<f32>(device, config, capture)?,
            SampleFormat::F64 => input::<f64>(device, config, capture)?,
            SampleFormat::I32 => input::<i32>(device, config, capture)?,
            SampleFormat::I24 => input::<cpal::I24>(device, config, capture)?,
            SampleFormat::I16 => input::<i16>(device, config, capture)?,
            _ => unreachable!(),
        };
        take.input_label = input_label;
        take.stream = Some(stream);
        Ok(take)
    }
    /// Everything but the device: files, queue, writer and callback state.
    fn prepare(
        armed: &[Armed],
        channels: usize,
        rate: u32,
        start: u64,
        passes: Option<Passes>,
        duplex: Option<(Arc<Clock>, MonitorIn)>,
    ) -> Result<(Self, Capture)> {
        if armed.is_empty() || armed.len() > 256 {
            return Err("arm between 1 and 256 tracks".into());
        }
        let mapped = armed.iter().flat_map(|a| a.inputs.list());
        if mapped.into_iter().any(|c| usize::from(c) >= channels) {
            return Err("that input is not on this device".into());
        }
        for (i, a) in armed.iter().enumerate() {
            if a.path.try_exists()? || armed[..i].iter().any(|b| b.path == a.path) {
                return Err("choose a new take filename".into());
            }
        }
        let widths = armed.iter().map(|a| a.inputs.list().len() as u16);
        if let Some(p) = passes {
            p.limit(widths.clone().max().unwrap_or(1))?;
        }
        let files = armed
            .iter()
            .zip(widths)
            .map(|(a, channels)| {
                let temp = tempfile::Builder::new()
                    .prefix(&format!(".brotools-take-{rate}Hz-start-{start}-"))
                    .suffix(".wav")
                    .tempfile_in(a.path.parent().ok_or("no take directory")?)?;
                let path = a.path.clone();
                Ok(File {
                    temp,
                    path,
                    channels,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let width = files.iter().map(|f| usize::from(f.channels)).sum();
        let capacity = capacity(rate, width);
        let (sender, mut queue) = RingBuffer::new(capacity);
        let (clock, monitor) = duplex.unzip();
        let shared = Arc::new(Shared::new(armed, passes, clock));
        let capture = Capture::new(armed, channels, shared.clone(), sender, monitor);
        let status = shared.clone();
        let writer = thread::Builder::new()
            .name("capture-writer".into())
            .spawn(move || write(&mut queue, &status, files, rate))?;
        let take = Self {
            input_label: String::new(),
            start,
            rate,
            stream: None,
            writer: Some(writer),
            shared,
            tracks: armed.iter().map(|a| a.track).collect(),
            playback: None,
            capacity,
        };
        Ok((take, capture))
    }
    fn begin(&self) -> Result<()> {
        if let Some(stream) = &self.stream {
            stream.play()?;
        }
        Ok(())
    }
    /// Highest left and right level of the nth armed track since the last call.
    pub fn peaks(&self, n: usize) -> [f32; 2] {
        [0, 1].map(|side| {
            let peak = self.shared.peaks.get(2 * n + side);
            peak.map_or(0., |p| f32::from_bits(p.swap(0, Relaxed)))
        })
    }
    /// Change what is heard of the nth armed track during an overdub.
    #[allow(dead_code)] // See `overdub`.
    pub fn monitor(&self, n: usize, gains: [f32; 2]) {
        for (slot, gain) in self.shared.gains.iter().skip(2 * n).zip(gains) {
            slot.store(gain.to_bits(), Relaxed);
        }
    }
    pub fn frames(&self) -> u64 {
        self.shared.frames.load(Acquire)
    }
    /// The planned passes are complete, or the transport moved.
    pub fn reached_out(&self) -> bool {
        self.frames() >= self.shared.limit.load(Relaxed)
    }
    /// Timeline position, with the current pass and pass count.
    pub fn pass_position(&self) -> (u64, Option<(u32, u32)>) {
        let frames = self.frames().saturating_add_signed(-self.shared.lead());
        if let Some(p) = self.shared.passes {
            let pass = (frames / p.frames).min(u64::from(p.count - 1));
            (
                self.start.saturating_add(frames - pass * p.frames),
                Some((pass as u32 + 1, p.count)),
            )
        } else {
            (self.start.saturating_add(frames), None)
        }
    }
    /// Overload, disconnection or a write error stopped the take.
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Acquire)
    }
    pub fn notices(&self) -> String {
        let mut parts = vec![self.shared.notices.summary()];
        if let Some(ctrl) = &self.playback {
            let output = ctrl.notices.summary();
            if !output.is_empty() {
                parts.push(format!("playback: {output}"));
            }
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" · ")
    }
    pub fn high_water_percent(&self) -> u64 {
        self.shared.high_water.load(Relaxed) * 100 / self.capacity as u64
    }
    fn close(&mut self) -> Option<(u64, Written)> {
        drop(self.stream.take());
        self.shared.stop.store(true, Release);
        self.writer.take()?.join().ok()
    }
    /// Stop, and wait for every file to reach the disk.
    pub fn finish(mut self) -> Finished {
        let mut done = Finished {
            takes: vec![],
            errors: vec![],
        };
        let Some((frames, written)) = self.close() else {
            let lost = "capture writer stopped unexpectedly";
            done.errors = self.tracks.iter().map(|t| (*t, lost.into())).collect();
            return done;
        };
        let mut notices = self.notices();
        let clock = self.shared.clock.as_ref();
        if clock.is_some_and(|c| c.lead().is_none()) {
            notices = format!("{notices} · latency not measured");
        }
        for (track, result) in self.tracks.iter().zip(written) {
            let take = result.and_then(|path| {
                let take = TrackTake {
                    track: *track,
                    start: self.start,
                    lead: self.shared.lead(),
                    span: self.shared.span(),
                    rate: self.rate,
                    passes: self.shared.passes,
                    partial: self.failed(),
                    notices: notices.trim_start_matches(" · ").to_owned(),
                    path,
                };
                if take.placements(frames).is_empty() {
                    let kept = take.path.display();
                    return Err(format!(
                        "recording ended before playback was heard. Audio kept at {kept}"
                    ));
                }
                Ok(take)
            });
            match take {
                Ok(take) => done.takes.push(take),
                Err(e) => done.errors.push((*track, e)),
            }
        }
        done
    }
}
impl Drop for Multitrack {
    fn drop(&mut self) {
        self.close();
    }
}

fn input<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: Capture,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let errors = capture.shared.clone();
    Ok(device.build_input_stream(
        config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let now = Instant::now();
            let time = info.timestamp();
            capture.push(data, now, time.callback.duration_since(time.capture));
        },
        move |error| errors.fault(error.kind()),
        None,
    )?)
}

#[cfg(test)]
#[path = "multitrack_tests.rs"]
mod tests;
