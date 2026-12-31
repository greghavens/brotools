//! The audio of one plug-in, on the thread that speaks with Bro Tools.
use super::host::{Ports, Ready, Stopped, Tools, Wishes, Word, turn};
use brotools_hosting::{
    Frame, Result, Unit,
    wire::{BLOCK, Knob},
};
use clack_host::{
    prelude::*,
    process::{
        StartedPluginAudioProcessor,
        audio_buffers::{AudioPortBuffer, AudioPortBufferType, AudioPorts, InputChannel},
    },
};
use std::{
    sync::{
        Arc,
        atomic::Ordering::Relaxed,
        mpsc::{Sender, sync_channel},
    },
    thread,
};

/// Every channel of every port.
struct Buffers {
    all: Vec<Vec<[f32; BLOCK]>>,
    ports: AudioPorts,
    main: usize,
}
impl Buffers {
    fn new(ports: &Ports) -> Self {
        let channels = |n: &usize| vec![[0.; BLOCK]; *n];
        Self {
            all: ports.channels.iter().map(channels).collect(),
            ports: AudioPorts::with_capacity(ports.channels.iter().sum(), ports.channels.len()),
            main: ports.main,
        }
    }
}
pub struct Clap {
    /// None only while it is with the main thread, or once it could not start.
    audio: Option<StartedPluginAudioProcessor<Tools>>,
    input: Buffers,
    output: Buffers,
    latency: u32,
    /// Frames so far. Goes on over a reset, as it may only ever grow.
    time: u64,
    knobs: Vec<Knob>,
    /// What is set with the next block.
    events: EventBuffer,
    said: EventBuffer,
    wishes: Arc<Wishes>,
    main: Sender<Word>,
}
impl Clap {
    pub(super) fn new(ready: Ready, wishes: Arc<Wishes>, main: Sender<Word>) -> Result<Self> {
        let _ = wishes.audio.set(thread::current().id());
        let mut own = Self {
            audio: None,
            input: Buffers::new(&ready.ports[0]),
            output: Buffers::new(&ready.ports[1]),
            latency: ready.latency,
            time: 0,
            knobs: ready.knobs,
            events: EventBuffer::new(),
            said: EventBuffer::new(),
            wishes,
            main,
        };
        own.start(ready.audio)?;
        Ok(own)
    }
    fn start(&mut self, audio: Stopped) -> Result<()> {
        match audio.start_processing() {
            Ok(audio) => {
                self.audio = Some(audio);
                Ok(())
            }
            Err(e) => {
                let why = e.to_string();
                let _ = self.main.send(Word::Close(e.into_stopped_processor()));
                Err(why.into())
            }
        }
    }
    /// Stops it and starts it again, as it has asked for.
    fn restart(&mut self) -> Result<()> {
        let audio = self.audio.take().ok_or("it has stopped")?;
        let (answer, answered) = sync_channel(1);
        let word = Word::Again(audio.stop_processing(), answer);
        let ended = "the main thread of the helper has ended";
        self.main.send(word).map_err(|_| ended)?;
        let ready = answered.recv().map_err(|_| ended)??;
        self.input = Buffers::new(&ready.ports[0]);
        self.output = Buffers::new(&ready.ports[1]);
        self.latency = ready.latency;
        self.start(ready.audio)
    }
    fn process(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()> {
        let plugin = self.audio.as_mut().ok_or("it has stopped")?;
        // Plug-ins may work in place, so all that comes in is written anew.
        self.input.all.iter_mut().flatten().for_each(|c| c.fill(0.));
        self.output
            .all
            .iter_mut()
            .flatten()
            .for_each(|c| c.fill(0.));
        match &mut self.input.all[self.input.main][..] {
            [one] => {
                for (x, frame) in one.iter_mut().zip(&*audio) {
                    *x = (frame[0] + frame[1]) / 2.;
                }
            }
            [left, right, ..] => {
                for (n, frame) in audio.iter().enumerate() {
                    (left[n], right[n]) = (frame[0], frame[1]);
                }
            }
            [] => {}
        }
        let main = self.input.main;
        let ports = self.input.all.iter_mut().enumerate();
        let input = self.input.ports.with_input_buffers(ports.map(|(n, port)| {
            let channels = port.iter_mut();
            AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_input_only(
                    channels.map(move |c| InputChannel::from_buffer(c, n != main)),
                ),
            }
        }));
        let ports = self.output.all.iter_mut();
        let mut output = self.output.ports.with_output_buffers(ports.map(|port| {
            let channels = port.iter_mut().map(|c| c.as_mut_slice());
            AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_output_only(channels),
            }
        }));
        self.said.clear();
        plugin.process(
            &input,
            &mut output,
            &InputEvents::from_buffer(&self.events),
            &mut OutputEvents::from_buffer(&mut self.said),
            Some(self.time),
            None,
        )?;
        self.events.clear();
        self.time += BLOCK as u64;
        match &self.output.all[self.output.main][..] {
            [one] => audio.iter_mut().zip(one).for_each(|(f, x)| *f = [*x; 2]),
            [left, right, ..] => {
                for (n, frame) in audio.iter_mut().enumerate() {
                    *frame = [left[n], right[n]];
                }
            }
            [] => {}
        }
        Ok(())
    }
}
impl Unit for Clap {
    fn latency(&self) -> u32 {
        self.latency
    }
    fn knobs(&self) -> Vec<Knob> {
        self.knobs.clone()
    }
    fn set(&mut self, id: u32, value: f64) {
        if let Some(event) = turn(id, value) {
            self.events.push(&event);
        }
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) {
        let done = match self.wishes.restart.load(Relaxed) {
            true => self.restart(),
            false => Ok(()),
        };
        if let Err(e) = done.and_then(|()| self.process(audio)) {
            eprintln!("brotools-plugin-helper: {e}");
            // Bro Tools plays the dry signal in place of what is no number, and
            // tells that something is wrong.
            audio.fill([f32::NAN; 2]);
        }
    }
    fn reset(&mut self) {
        if let Some(audio) = &mut self.audio {
            audio.reset();
        }
    }
}
impl Drop for Clap {
    fn drop(&mut self) {
        if let Some(audio) = self.audio.take() {
            let _ = self.main.send(Word::Close(audio.stop_processing()));
        }
    }
}
