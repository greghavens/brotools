//! One open output. Players come and go on it, and the inputs heard beside
//! them never stop for that.
use super::*;
use overdub::{Clock, MonitorIn, MonitorOut};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Mutex;

/// Hands things to a callback, and frees what the callback is done with.
pub struct Feed<T> {
    fresh: Producer<T>,
    spent: Consumer<T>,
}
/// The callback's end. It neither waits nor frees memory.
pub struct Slot<T> {
    fresh: Consumer<T>,
    spent: Producer<T>,
}
/// Most things one callback holds at a time, with the next one.
const HELD: usize = 3;
pub fn slot<T>() -> (Feed<T>, Slot<T>) {
    let (sender, fresh) = RingBuffer::new(2);
    let (spent, old) = RingBuffer::new(8);
    let feed = Feed {
        fresh: sender,
        spent: old,
    };
    (feed, Slot { fresh, spent })
}
impl<T> Feed<T> {
    pub fn sweep(&mut self) {
        while self.spent.pop().is_ok() {}
    }
    pub fn send(&mut self, new: T) -> Result<()> {
        self.sweep();
        let sent = self.fresh.push(new);
        sent.map_err(|_| "the device has stopped answering".into())
    }
}
impl<T> Slot<T> {
    /// Nothing new is taken before all that is held could be given back.
    pub fn next(&mut self) -> Option<T> {
        (self.spent.slots() >= HELD)
            .then(|| self.fresh.pop().ok())
            .flatten()
    }
    pub fn give_back(&mut self, old: T) {
        let _ = self.spent.push(old);
    }
}

/// What the desktop reads about an open output.
#[derive(Default)]
pub struct Line {
    pub failed: AtomicBool,
    peak: AtomicU64,
    notices: Notices,
}
/// Who hears of trouble with the device.
struct Witness {
    ctrl: Arc<Control>,
    clock: Option<Arc<Clock>>,
}
impl Witness {
    fn lose(&self) {
        self.ctrl.failed.store(true, Relaxed);
        if let Some(clock) = &self.clock {
            clock.lose(Instant::now());
        }
    }
}
/// The error callback's end.
#[derive(Clone, Default)]
pub struct Watch {
    line: Arc<Line>,
    seen: Arc<Mutex<Option<Witness>>>,
}
impl Watch {
    pub fn trouble(&self, kind: cpal::ErrorKind) {
        // The desktop holds this only to name the next player, which has not
        // started then. A failure still reaches that one through the line.
        if let Ok(seen) = self.seen.try_lock()
            && let Some(w) = seen.as_ref().filter(|w| !w.ctrl.done.load(Relaxed))
        {
            if kind == cpal::ErrorKind::Xrun
                && let Some(clock) = &w.clock
            {
                clock.missed_output();
            }
            let at = w.ctrl.position.load(Relaxed);
            if !w.ctrl.notices.recoverable(kind, at) {
                w.lose();
            }
        }
        if !self.line.notices.recoverable(kind, 0) {
            self.line.failed.store(true, Relaxed);
        }
    }
}

/// Everything the output callback owns.
pub struct Stage {
    programs: Slot<Box<Renderer>>,
    now: Option<Box<Renderer>>,
    /// Fades while the next one starts.
    leaving: Option<Box<Renderer>>,
    inputs: Slot<MonitorOut>,
    heard: Option<MonitorOut>,
    line: Arc<Line>,
    channels: usize,
    /// First of the picked outputs.
    first: usize,
    scratch: [[[f32; 2]; 1024]; 2],
}
impl Stage {
    /// Between two blocks.
    fn turn(&mut self) {
        for place in [&mut self.now, &mut self.leaving] {
            let done = |p: &mut Box<Renderer>| p.ctrl.done.load(Relaxed);
            if let Some(old) = place.take_if(done) {
                self.programs.give_back(old);
            }
        }
        if self.leaving.as_ref().is_some_and(|p| !p.faded()) {
            return;
        }
        if let Some(new) = self.programs.next() {
            if let Some(old) = self.leaving.take() {
                old.ctrl.done.store(true, Relaxed);
                self.programs.give_back(old);
            }
            self.leaving = self.now.replace(new);
            if let Some(old) = &self.leaving {
                old.ctrl.retire.store(true, Relaxed);
            }
        }
    }
    pub fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        out: &mut [T],
        time: cpal::OutputStreamTimestamp,
        now: Instant,
    ) {
        self.turn();
        if let Some(new) = self.inputs.next()
            && let Some(old) = self.heard.replace(new)
        {
            self.inputs.give_back(old);
        }
        let count = out.len() / self.channels;
        for p in [&mut self.now, &mut self.leaving].into_iter().flatten() {
            p.begin(count, time, now);
        }
        if let Some(heard) = &mut self.heard {
            heard.begin(count);
        }
        let mut peak = 0f32;
        let [mix, other] = &mut self.scratch;
        for chunk in out.chunks_mut(1024 * self.channels) {
            let frames = &mut mix[..chunk.len() / self.channels];
            match &mut self.now {
                Some(p) => p.fill(frames),
                None => frames.fill([0.; 2]),
            }
            if let Some(p) = &mut self.leaving {
                let old = &mut other[..frames.len()];
                p.fill(old);
                for (x, old) in frames.iter_mut().flatten().zip(old.iter().flatten()) {
                    *x += old;
                }
            }
            if let Some(heard) = &mut self.heard {
                heard.mix(frames);
            }
            peak = peak.max(audio_io::place(chunk, self.channels, self.first, frames));
        }
        for p in [&mut self.now, &mut self.leaving].into_iter().flatten() {
            p.end(count, time);
        }
        self.line.peak.fetch_max(u64::from(peak.to_bits()), Relaxed);
    }
}

pub struct Out {
    /// None without a device, in tests.
    _stream: Option<cpal::Stream>,
    pub id: String,
    watch: Watch,
    programs: Feed<Box<Renderer>>,
    inputs: Feed<MonitorOut>,
}
impl Out {
    /// Opens and starts the device, silent until something plays.
    pub fn open(
        id: Option<&str>,
        rate: u32,
        block: Option<u32>,
        pick: Option<audio_io::Pick>,
    ) -> Result<Self> {
        let device = audio_io::resolve(id, false)?;
        let configs = device.supported_output_configs()?;
        let config = audio_io::choose_output(configs, rate, block, pick).ok_or_else(|| {
            let pair = pick.map_or(String::new(), |p| format!(" on outputs {p}"));
            format!("device cannot play at the session rate and requested buffer size{pair}")
        })?;
        let first = pick.map_or(0, |p| usize::from(p.first));
        let format = config.sample_format();
        let config = audio_io::stream_config(config, block);
        let id = device.id()?.to_string();
        println!("{id} {format:?} {config:?}");
        let (mut out, stage) = Self::prepare(id, usize::from(config.channels), first);
        let watch = out.watch.clone();
        let stream = match format {
            SampleFormat::F32 => stream::<f32>(&device, config, stage, watch)?,
            SampleFormat::F64 => stream::<f64>(&device, config, stage, watch)?,
            SampleFormat::I32 => stream::<i32>(&device, config, stage, watch)?,
            SampleFormat::I24 => stream::<cpal::I24>(&device, config, stage, watch)?,
            SampleFormat::I16 => stream::<i16>(&device, config, stage, watch)?,
            _ => unreachable!(),
        };
        stream.play()?;
        out._stream = Some(stream);
        Ok(out)
    }
    /// Everything but the device.
    pub fn prepare(id: String, channels: usize, first: usize) -> (Self, Stage) {
        let watch = Watch::default();
        let (programs, next) = slot();
        let (inputs, heard) = slot();
        let stage = Stage {
            programs: next,
            now: None,
            leaving: None,
            inputs: heard,
            heard: None,
            line: watch.line.clone(),
            channels,
            first,
            scratch: [[[0.; 2]; 1024]; 2],
        };
        let out = Self {
            _stream: None,
            id,
            watch,
            programs,
            inputs,
        };
        (out, stage)
    }
    /// Starts with the next block, while whatever played until then fades. A
    /// clock ties it to a take.
    pub fn play(&mut self, player: Player, clock: Option<Arc<Clock>>) -> Result<Playback> {
        if self.failed() {
            return Err("the output device has stopped".into());
        }
        let playback = Playback {
            ctrl: Arc::default(),
            mixer: player.mixer(),
            inserts: player.controls(),
            line: self.watch.line.clone(),
            clock: clock.clone(),
        };
        let ctrl = playback.ctrl.clone();
        let program = Renderer::new(player, ctrl.clone(), clock.clone());
        if let Ok(mut seen) = self.watch.seen.lock() {
            *seen = Some(Witness { ctrl, clock });
        }
        self.programs.send(Box::new(program))?;
        Ok(playback)
    }
    /// What is sent here is heard from the next block on, in place of what was
    /// sent the last such way.
    pub fn hear(&mut self, rate: u32) -> Result<MonitorIn> {
        let (sender, heard) = overdub::monitor(rate);
        self.inputs.send(heard)?;
        Ok(sender)
    }
    pub fn failed(&self) -> bool {
        self.watch.line.failed.load(Relaxed)
    }
    /// Loudest sample sent to the device since the last call.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.watch.line.peak.swap(0, Relaxed) as u32)
    }
    /// Frees players that have ended. Call it now and then.
    pub fn sweep(&mut self) {
        self.programs.sweep();
        self.inputs.sweep();
    }
    #[cfg(test)]
    pub fn unplug(&self) {
        self.watch.trouble(cpal::ErrorKind::DeviceNotAvailable);
    }
}
fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut stage: Stage,
    watch: Watch,
) -> Result<cpal::Stream> {
    Ok(device.build_output_stream(
        config,
        move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
            stage.render(out, info.timestamp(), Instant::now())
        },
        move |error| watch.trouble(error.kind()),
        None,
    )?)
}

/// One player on an open output. It fades out when this is dropped.
pub struct Playback {
    pub ctrl: Arc<Control>,
    pub mixer: Mixer,
    pub inserts: brotools_engine::plugins::Controls,
    line: Arc<Line>,
    clock: Option<Arc<Clock>>,
}
impl Playback {
    pub fn failed(&self) -> bool {
        let failed = &self.ctrl.failed;
        // The device can fail just before it is told whom to tell.
        if self.line.failed.load(Relaxed) && !failed.load(Relaxed) {
            let (ctrl, clock) = (self.ctrl.clone(), self.clock.clone());
            Witness { ctrl, clock }.lose();
        }
        failed.load(Relaxed)
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.ctrl.retire.store(true, Relaxed);
    }
}

#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
