//! One open output. Players come and go on it, and the inputs heard beside
//! them never stop for that.
use super::*;
use brotools_engine::Strips;
use overdub::{CHUNK, Clock, MonitorIn, MonitorOut};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Mutex,
    atomic::Ordering::{Acquire, Release},
};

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
    /// Returns whether there was anything to free.
    pub fn sweep(&mut self) -> bool {
        let any = self.spent.pop().is_ok();
        while self.spent.pop().is_ok() {}
        any
    }
    fn room(&self) -> bool {
        self.fresh.slots() > 0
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
    /// The output callback has taken the player on.
    begun: Arc<AtomicBool>,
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
    seen: Arc<Mutex<Vec<Witness>>>,
}
impl Watch {
    pub fn trouble(&self, kind: cpal::ErrorKind) {
        // The desktop holds this only to name the next player. A failure still
        // reaches every player through the line.
        let on = |w: &&Witness| w.begun.load(Acquire) && !w.ctrl.done.load(Relaxed);
        if let Ok(seen) = self.seen.try_lock()
            && let Some(w) = seen.iter().rev().find(on)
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

/// A player, and what tells that it was taken on.
struct Program(Box<Renderer>, Arc<AtomicBool>);
/// The tracks that inputs are heard through.
struct Voice {
    strips: Strips,
    /// Which of `routes` leads to each track.
    routes_of: Vec<Option<usize>>,
    routes: Vec<Channels>,
    gates: Gates,
    /// How far each gate is open, and where that leads in this block.
    open: Vec<[f32; 2]>,
    way: u64,
    /// Frames of a change to or from it, and how many are left.
    fade: [usize; 2],
}
/// A track, and the input channels of its left and right side.
pub type Channels = (usize, [usize; 2]);
/// Whether each of the routes is heard now.
pub type Gates = Arc<[AtomicBool]>;
impl Voice {
    /// Adds to `mix`. `into` is where the change leads.
    fn add(&mut self, mix: &mut [[f32; 2]], spare: &mut [[f32; 2]], heard: Heard, into: bool) {
        for (open, gate) in self.open.iter_mut().zip(self.gates.iter()) {
            open[1] = if gate.load(Relaxed) { 1. } else { 0. };
        }
        let (of, routes, open) = (&self.routes_of, &self.routes, &self.open);
        let count = mix.len() as f32;
        // Channels that came another way may be those of another device.
        let heard = heard.filter(|h| h.2 == self.way);
        self.strips.render(spare, |track, from, out| {
            let (Some((all, width, _)), Some(n)) = (heard, of[track]) else {
                return;
            };
            let ([was, will], pair) = (open[n], routes[n].1);
            if was == 0. && will == 0. {
                return;
            }
            let frames = all[from * width..].chunks_exact(width);
            for (k, (x, own)) in out.iter_mut().zip(frames).enumerate() {
                let gain = was + (will - was) * (from + k + 1) as f32 / count;
                *x = pair.map(|c| own[c] * gain);
            }
        });
        self.open.iter_mut().for_each(|o| o[0] = o[1]);
        let [length, left] = &mut self.fade;
        for (x, own) in mix.iter_mut().zip(spare) {
            *left = left.saturating_sub(1);
            let gone = *left as f32 / *length as f32;
            let gain = if into { 1. - gone } else { gone };
            x[0] += own[0] * gain;
            x[1] += own[1] * gain;
        }
    }
}
/// What has arrived of all channels, how many there are, and by which way.
type Heard<'a> = Option<(&'a [f32], usize, u64)>;

/// Everything the output callback owns.
pub struct Stage {
    programs: Slot<Program>,
    now: Option<Program>,
    /// Fades while the next one starts.
    leaving: Option<Program>,
    inputs: Slot<MonitorOut>,
    heard: Option<MonitorOut>,
    voices: Slot<Box<Voice>>,
    voice: Option<Box<Voice>>,
    /// Fades while the new one starts, on the same inputs.
    before: Option<Box<Voice>>,
    line: Arc<Line>,
    channels: usize,
    /// First of the picked outputs.
    first: usize,
    scratch: [[[f32; 2]; CHUNK]; 2],
}
impl Stage {
    /// Between two blocks.
    fn turn(&mut self) {
        for place in [&mut self.now, &mut self.leaving] {
            let done = |p: &mut Program| p.0.ctrl.done.load(Relaxed);
            if let Some(old) = place.take_if(done) {
                self.programs.give_back(old);
            }
        }
        if self.leaving.as_ref().is_some_and(|p| !p.0.faded()) {
            return;
        }
        if let Some(new) = self.programs.next() {
            if let Some(old) = self.leaving.take() {
                old.0.ctrl.done.store(true, Relaxed);
                self.programs.give_back(old);
            }
            new.1.store(true, Release);
            self.leaving = self.now.replace(new);
            if let Some(old) = &self.leaving {
                old.0.ctrl.retire.store(true, Relaxed);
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
        if let Some(old) = self.before.take_if(|v| v.fade[1] == 0) {
            self.voices.give_back(old);
        }
        if self.before.is_none()
            && let Some(new) = self.voices.next()
        {
            self.before = self.voice.replace(new);
            if let Some(old) = &mut self.before {
                old.fade[1] = old.fade[0];
            }
        }
        let count = out.len() / self.channels;
        for p in [&mut self.now, &mut self.leaving].into_iter().flatten() {
            p.0.begin(count, time, now);
        }
        if let Some(heard) = &mut self.heard {
            heard.begin(count);
        }
        let mut peak = 0f32;
        let [mix, other] = &mut self.scratch;
        for chunk in out.chunks_mut(CHUNK * self.channels) {
            let frames = &mut mix[..chunk.len() / self.channels];
            match &mut self.now {
                Some(p) => p.0.fill(frames),
                None => frames.fill([0.; 2]),
            }
            if let Some(p) = &mut self.leaving {
                let old = &mut other[..frames.len()];
                p.0.fill(old);
                for (x, old) in frames.iter_mut().flatten().zip(old.iter().flatten()) {
                    *x += old;
                }
            }
            let heard = self.heard.as_mut().and_then(|h| {
                let (width, way) = (h.channels, h.way);
                h.read(frames.len()).map(|all| (all, width, way))
            });
            for (voice, into) in [(&mut self.voice, true), (&mut self.before, false)] {
                if let Some(voice) = voice {
                    voice.add(frames, &mut other[..frames.len()], heard, into);
                }
            }
            peak = peak.max(audio_io::place(chunk, self.channels, self.first, frames));
        }
        for p in [&mut self.now, &mut self.leaving].into_iter().flatten() {
            p.0.end(count, time);
        }
        self.line.peak.fetch_max(u64::from(peak.to_bits()), Relaxed);
    }
}

pub struct Out {
    /// None without a device, in tests.
    _stream: Option<cpal::Stream>,
    pub id: String,
    watch: Watch,
    programs: Feed<Program>,
    inputs: Feed<MonitorOut>,
    voices: Feed<Box<Voice>>,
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
        let (voices, voice) = slot();
        let stage = Stage {
            programs: next,
            now: None,
            leaving: None,
            inputs: heard,
            heard: None,
            voices: voice,
            voice: None,
            before: None,
            line: watch.line.clone(),
            channels,
            first,
            scratch: [[[0.; 2]; CHUNK]; 2],
        };
        let out = Self {
            _stream: None,
            id,
            watch,
            programs,
            inputs,
            voices,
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
        let begun = Arc::new(AtomicBool::new(false));
        let program = Renderer::new(player, ctrl.clone(), clock.clone());
        if let Ok(mut seen) = self.watch.seen.lock() {
            seen.retain(|w| !w.ctrl.done.load(Relaxed));
            let begun = begun.clone();
            seen.push(Witness { ctrl, clock, begun });
        }
        // If this is refused, it never begins, and hears of nothing.
        self.programs.send(Program(Box::new(program), begun))?;
        Ok(playback)
    }
    /// A way for the channels of an input, in place of the last one, and what
    /// tells it from others. It is heard once there are strips for it.
    pub fn hear(&mut self, rate: u32, channels: usize) -> Result<(MonitorIn, u64)> {
        // A quarter of a second, up to 16 MB, but always a few large blocks.
        let most = (4_000_000 / channels.max(1)).max(8192);
        let frames = (rate as usize / 4).clamp(8192, most);
        let (sender, heard) = overdub::monitor(frames, channels);
        let way = heard.way;
        self.inputs.send(heard)?;
        Ok((sender, way))
    }
    /// Changes over to these strips, for the channels that come by this way.
    pub fn tune(
        &mut self,
        strips: Strips,
        routes: Vec<Channels>,
        gates: Gates,
        way: u64,
    ) -> Result<()> {
        let of = |i| routes.iter().position(|r| r.0 == i);
        let open = |g: &AtomicBool| [if g.load(Relaxed) { 1. } else { 0. }; 2];
        let fade = (strips.sample_rate() as usize / 200).max(1);
        self.voices.send(Box::new(Voice {
            routes_of: (0..strips.count()).map(of).collect(),
            open: gates.iter().map(open).collect(),
            strips,
            routes,
            gates,
            way,
            fade: [fade; 2],
        }))
    }
    /// Whether the device has taken on enough of the last inputs and strips for
    /// more to be sent.
    pub fn keeps_up(&self) -> [bool; 2] {
        [self.inputs.room(), self.voices.room()]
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
        if self.programs.sweep()
            && let Ok(mut seen) = self.watch.seen.lock()
        {
            seen.retain(|w| !w.ctrl.done.load(Relaxed));
        }
        self.inputs.sweep();
        self.voices.sweep();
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
            failed.store(true, Relaxed);
            if let Some(clock) = &self.clock {
                clock.lose(Instant::now());
            }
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
