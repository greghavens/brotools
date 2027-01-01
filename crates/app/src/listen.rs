//! Inputs heard through the outputs, during a take or without one.
use super::*;
use cpal::Sample;
use multitrack::{Capture, Inputs};
use overdub::MonitorIn;
use stage::{Feed, Line, Slot};
use std::collections::BTreeSet;

/// Everything the input callback owns. Takes come and go without a gap in what
/// is heard.
pub struct Intake {
    heard: MonitorIn,
    gear: gear::Hearing,
    channels: usize,
    takes: Slot<Box<Capture>>,
    take: Option<Box<Capture>>,
    codes: Slot<Box<ltc::Tap>>,
    code: Option<Box<ltc::Tap>>,
    line: Arc<Line>,
}
impl Intake {
    pub fn push<T: SizedSample>(&mut self, data: &[T], now: Instant, latency: Duration)
    where
        f32: FromSample<T>,
    {
        // Whatever happened since the last block, happened to the last take.
        let (last, code, gear) = (&self.take, &mut self.code, &mut self.gear);
        self.line.trouble.take(|kind, count| {
            if let Some(code) = code.as_mut().filter(|_| kind == cpal::ErrorKind::Xrun) {
                code.lose();
            }
            if kind == cpal::ErrorKind::Xrun {
                gear.slip();
            }
            if let Some(take) = last {
                take.shared.faults(kind, count);
            }
        });
        if let Some(old) = self.take.take_if(|t| t.over()) {
            self.takes.give_back(old);
        }
        if self.take.is_none() {
            self.take = self.takes.next();
        }
        // A broken sample must not reach the speakers.
        let whole = |x: f32| if x.is_finite() { x } else { 0. };
        let samples = data.iter().map(|x| whole(f32::from_sample(*x)));
        let count = data.len() / self.channels;
        let taken = self.heard.push(count, samples);
        self.gear.block(now, latency, count, taken);
        if let Some(take) = &mut self.take {
            take.push(data, now, latency);
        }
        if let Some(new) = self.codes.next()
            && let Some(old) = self.code.replace(new)
        {
            self.codes.give_back(old);
        }
        if let Some(code) = &mut self.code {
            code.push(data, self.channels, now, latency);
        }
    }
}
/// An open input. Tracks hear it, and takes are recorded from it.
pub struct Ear {
    /// None without a device, in tests.
    #[allow(dead_code)]
    stream: Option<cpal::Stream>,
    pub id: String,
    pub channels: usize,
    /// The channels asked for when it was opened, whether it has them or not.
    asked: BTreeSet<u16>,
    /// A real device calls back in its own time.
    pub runs: bool,
    /// The way on which it is heard.
    pub way: u64,
    takes: Feed<Box<Capture>>,
    codes: Feed<Box<ltc::Tap>>,
    line: Arc<Line>,
}
impl Ear {
    /// Opens wide enough for as many of the inputs as the device has.
    #[cfg_attr(test, allow(dead_code))]
    pub fn open(
        setup: &audio_io::Setup,
        wishes: &[Inputs],
        rate: u32,
        out: &mut Out,
    ) -> Result<Self> {
        let device = audio_io::beside(setup)?;
        let highest = wishes.iter().map(|i| i.highest());
        let config = multitrack::suit(&device, rate, setup.block, None, highest)?;
        let id = device.id()?.to_string();
        let channels = usize::from(config.channels());
        let (mut ear, intake) = Self::prepare(id, wishes, channels, rate, out)?;
        let format = config.sample_format();
        let config = audio_io::stream_config(config, setup.block);
        let line = ear.line.clone();
        let stream = match format {
            SampleFormat::F32 => input::<f32>(&device, config, intake, line)?,
            SampleFormat::F64 => input::<f64>(&device, config, intake, line)?,
            SampleFormat::I32 => input::<i32>(&device, config, intake, line)?,
            SampleFormat::I24 => input::<cpal::I24>(&device, config, intake, line)?,
            SampleFormat::I16 => input::<i16>(&device, config, intake, line)?,
            _ => unreachable!(),
        };
        stream.play()?;
        (ear.stream, ear.runs) = (Some(stream), true);
        Ok(ear)
    }
    /// Everything but the device.
    pub fn prepare(
        id: String,
        wishes: &[Inputs],
        channels: usize,
        rate: u32,
        out: &mut Out,
    ) -> Result<(Self, Intake)> {
        let (heard, way) = out.hear(rate, channels)?;
        let (takes, slot) = stage::slot();
        let (codes, tap) = stage::slot();
        let line = Arc::<Line>::default();
        let ear = Self {
            stream: None,
            id,
            channels,
            asked: wishes.iter().map(|i| i.highest()).collect(),
            runs: false,
            way,
            takes,
            codes,
            line: line.clone(),
        };
        let intake = Intake {
            heard,
            gear: gear::Hearing::new(out.gear.clone(), way),
            channels,
            takes: slot,
            take: None,
            codes: tap,
            code: None,
            line,
        };
        Ok((ear, intake))
    }
    /// Whether the open device has these inputs.
    pub fn reaches(&self, inputs: Inputs) -> bool {
        usize::from(inputs.highest()) < self.channels
    }
    /// Whether opening it again could not reach more of these inputs.
    pub fn covers(&self, inputs: &[Inputs]) -> bool {
        let asked = |i: &Inputs| self.asked.contains(&i.highest());
        inputs.iter().all(|i| self.reaches(*i) || asked(i))
    }
    /// Records from the next block on. Returns what tells that the device has
    /// failed.
    pub fn attach(&mut self, take: Capture) -> Result<Arc<Line>> {
        self.takes.send(Box::new(take))?;
        Ok(self.line.clone())
    }
    /// Copies a channel for whoever reads timecode from it, in place of the last one.
    pub fn tap(&mut self, tap: ltc::Tap) -> Result<()> {
        self.codes.send(Box::new(tap))
    }
    pub fn failed(&self) -> bool {
        self.line.failed.load(Relaxed)
    }
    /// Frees takes that have ended. Call it now and then.
    pub fn sweep(&mut self) {
        self.takes.sweep();
        self.codes.sweep();
    }
    #[cfg(test)]
    pub fn unplug(&self) {
        self.line.report(cpal::ErrorKind::DeviceNotAvailable);
    }
}
#[cfg_attr(test, allow(dead_code))]
fn input<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut intake: Intake,
    line: Arc<Line>,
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
        move |error| line.report(error.kind()),
        None,
    )?)
}
