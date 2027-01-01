//! The audio of one plug-in, on the thread that speaks with Bro Tools.
use super::host::{ENDED, Hears, Ports, Ready, Stopped, Tools, Wishes, Word, spread, turn};
use super::pane::{Line, Said, TAKES};
use brotools_hosting::{
    Frame, Result, Unit,
    helper::News,
    notes::{ROOM, Strike, What},
    table::Table,
    wire::{BLOCK, HandMove, KNOBS, Knob, Pane, Places, Saved, Spot},
};
use clack_extensions::params::PluginParams;
use clack_extensions::tail::{PluginTail, TailLength};
use clack_host::{
    events::{
        EventFlags, EventHeader, Pckn,
        event_types::{
            MidiEvent, NoteExpressionEvent, NoteExpressionType, NoteOffEvent, NoteOnEvent,
            ParamGestureBeginEvent, ParamGestureEndEvent, ParamValueEvent, TransportEvent,
            TransportFlags,
        },
    },
    prelude::*,
    process::{
        StartedPluginAudioProcessor,
        audio_buffers::{AudioPortBuffer, AudioPortBufferType, AudioPorts, InputChannel},
    },
    utils::{BeatTime, SecondsTime},
};
use rtrb::Consumer;
use std::time::{Duration, Instant};
use std::{
    sync::{
        Arc,
        atomic::Ordering::{Relaxed, Release},
        mpsc::{Receiver, Sender, TryRecvError, sync_channel},
    },
    thread,
};

/// So many blocks that fail one after the other are the end of it, which is a sixth of
/// a second. One that fails now and then goes on.
const FAILS: u32 = 64;

/// Room for so many events of a block from the start.
const EVENTS: usize = 256;
/// Without a block for so long it does not play.
const RESTS: Duration = Duration::from_millis(20);
/// What CLAP wants to know of a place in the session, from this sample on.
fn transport(at: u8, spot: &Spot, rate: f64) -> TransportEvent {
    let seconds = |frame: i64| SecondsTime::from_float(frame as f64 / rate);
    let beats = BeatTime::from_float;
    let mut flags = TransportFlags::HAS_TEMPO
        | TransportFlags::HAS_BEATS_TIMELINE
        | TransportFlags::HAS_SECONDS_TIMELINE
        | TransportFlags::HAS_TIME_SIGNATURE;
    flags.set(TransportFlags::IS_PLAYING, spot.plays);
    flags.set(TransportFlags::IS_RECORDING, spot.records);
    flags.set(TransportFlags::IS_LOOP_ACTIVE, spot.cycle.is_some());
    let [from, to] = spot.cycle.unwrap_or_default();
    TransportEvent {
        header: EventHeader::new_core(at.into(), EventFlags::empty()),
        flags,
        song_pos_beats: beats(spot.quarter),
        song_pos_seconds: seconds(spot.frame),
        tempo: spot.tempo,
        tempo_inc: 0.,
        loop_start_beats: beats(from.1),
        loop_end_beats: beats(to.1),
        loop_start_seconds: seconds(from.0),
        loop_end_seconds: seconds(to.0),
        bar_start: beats(spot.bar),
        bar_number: spot.bars as i32,
        time_signature_numerator: spot.count.into(),
        time_signature_denominator: spot.unit.min(1 << 15) as u16,
    }
}
/// A note as the plug-in takes it. It is to one port.
fn sound(own: &Strike, hears: Hears, to: &mut EventBuffer) {
    let (at, channel, key) = (own.at.into(), own.channel.into(), own.key.into());
    let one = || Pckn::from_raw(0, channel, key, (own.id & i32::MAX as u32) as i32);
    let value = f64::from(own.part());
    let midi = own.midi().filter(|_| hears.midi);
    let express = |kind, pckn, value| NoteExpressionEvent::new(at, pckn, kind, value);
    let all = Pckn::from_raw(0, channel, -1, -1);
    match own.what {
        What::On if hears.clap => to.push(&NoteOnEvent::new(at, one(), value)),
        What::Off if hears.clap => to.push(&NoteOffEvent::new(at, one(), value)),
        _ if midi.is_some() => {
            let bytes = midi.unwrap_or_default().0;
            to.push(&MidiEvent::new(at, 0, bytes));
        }
        _ if !hears.clap => {}
        // Two semitones up or down, as usual.
        What::Bend => to.push(&express(
            NoteExpressionType::Tuning,
            all,
            f64::from(own.bend()) * 2.,
        )),
        What::Press => to.push(&express(NoteExpressionType::Pressure, all, value)),
        What::Touch => {
            let key = Pckn::from_raw(0, channel, key, -1);
            to.push(&express(NoteExpressionType::Pressure, key, value));
        }
        _ => {}
    }
}
/// Every channel of every port.
struct Buffers {
    all: Vec<Vec<[f32; BLOCK]>>,
    ports: AudioPorts,
    main: usize,
    key: Option<usize>,
}
impl Buffers {
    fn new(ports: &Ports) -> Self {
        let channels = |n: &usize| vec![[0.; BLOCK]; *n];
        Self {
            all: ports.channels.iter().map(channels).collect(),
            ports: AudioPorts::with_capacity(ports.channels.iter().sum(), ports.channels.len()),
            main: ports.main,
            key: ports.key.as_ref().map(|k| k.0),
        }
    }
}
pub(super) struct Clap {
    /// None only while it is with the main thread, or once it could not start.
    audio: Option<StartedPluginAudioProcessor<Tools>>,
    input: Buffers,
    output: Buffers,
    latency: u32,
    tail: u32,
    /// Frames so far. Goes on over a reset, as it may only ever grow.
    time: u64,
    table: Arc<Table>,
    /// Later ones, made by the main thread.
    tables: Consumer<Arc<Table>>,
    /// The last edit of a control. Whatever moves one is one.
    edit: u64,
    /// The controls that a hand is on, in its window.
    held: Vec<u32>,
    /// When it has played last.
    ran: Instant,
    line: Line,
    /// What the key input is called, and what it gets with the next block.
    key: Option<String>,
    side: Option<[Frame; BLOCK]>,
    /// Blocks that have failed, up to the last.
    fails: u32,
    news: Vec<News>,
    /// What is set with the next block.
    events: EventBuffer,
    /// What moves later in it, in order.
    moves: Vec<ParamValueEvent>,
    /// Its notes, in order too, and how it takes them.
    notes: Vec<Strike>,
    hears: Hears,
    places: Places,
    rate: f64,
    said: EventBuffer,
    /// Its state, once the main thread has it.
    saved: Option<Receiver<Saved>>,
    wishes: Arc<Wishes>,
    main: Sender<Word>,
}
impl Clap {
    pub(super) fn new(
        ready: Ready,
        rate: u32,
        (wishes, tables): (Arc<Wishes>, Consumer<Arc<Table>>),
        main: Sender<Word>,
    ) -> Result<Self> {
        let _ = wishes.audio.set(thread::current().id());
        let mut own = Self {
            audio: None,
            input: Buffers::new(&ready.ports[0]),
            output: Buffers::new(&ready.ports[1]),
            latency: ready.latency,
            tail: 0,
            time: 0,
            table: ready.table,
            tables,
            edit: 0,
            held: Vec::with_capacity(KNOBS),
            ran: Instant::now(),
            line: Line::new(&main),
            key: ready.ports[0].key.as_ref().map(|k| k.1.clone()),
            side: None,
            fails: 0,
            news: Vec::with_capacity(KNOBS),
            // All that can be set and told of one block.
            events: EventBuffer::with_capacity(KNOBS + EVENTS + ROOM),
            moves: Vec::with_capacity(EVENTS),
            notes: Vec::with_capacity(ROOM),
            hears: ready.hears,
            places: Places::default(),
            rate: rate.into(),
            said: EventBuffer::with_capacity(EVENTS),
            saved: None,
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
                self.tail = self.rings();
                Ok(())
            }
            Err(e) => {
                let why = e.to_string();
                let _ = self.main.send(Word::Close(e.into_stopped_processor()));
                Err(why.into())
            }
        }
    }
    /// How long it rings on by now. It may only be asked here.
    fn rings(&mut self) -> u32 {
        let Some(audio) = &mut self.audio else {
            return 0;
        };
        let plugin = audio.plugin_handle();
        let tail = plugin.get_extension::<PluginTail>();
        tail.map_or(0, |t| match t.get(&plugin) {
            TailLength::Infinite => u32::MAX,
            length => length.to_raw(),
        })
    }
    /// Takes the controls as they are by now. If only their places are others, the
    /// plug-in has moved them.
    fn renew(&mut self, table: Arc<Table>) {
        let old = std::mem::replace(&mut self.table, table);
        self.table.follow(&old, &mut self.news);
    }
    /// Stops it and starts it again, as it has asked for.
    fn restart(&mut self) -> Result<()> {
        let audio = self.audio.take().ok_or("it has stopped")?;
        let (answer, answered) = sync_channel(1);
        let word = Word::Again(audio.stop_processing(), answer);
        self.main.send(word).map_err(|_| ENDED)?;
        let ready = answered.recv().map_err(|_| ENDED)??;
        self.input = Buffers::new(&ready.ports[0]);
        self.output = Buffers::new(&ready.ports[1]);
        self.latency = ready.latency;
        self.hears = ready.hears;
        // A later one is taken up in its turn.
        let number = ready.table.stamp.number;
        while self.tables.peek().is_ok_and(|t| t.stamp.number < number) {
            let _ = self.tables.pop();
        }
        self.renew(ready.table);
        let tail = self.tail;
        self.start(ready.audio)?;
        if self.tail != tail {
            self.news.push(News::Tail(self.tail));
        }
        Ok(())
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
        if let Some(port) = self.input.all.get_mut(self.input.main) {
            spread(port, audio);
        }
        let side = self.side.take();
        // The others say that they never change.
        let key = self.input.key;
        let key = key.filter(|n| side.is_some() && *n != self.input.main);
        if let Some((n, side)) = key.zip(side) {
            spread(&mut self.input.all[n], &side);
        }
        let main = self.input.main;
        let ports = self.input.all.iter_mut().enumerate();
        let input = self.input.ports.with_input_buffers(ports.map(|(n, port)| {
            let channels = port.iter_mut();
            AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_input_only(
                    channels
                        .map(move |c| InputChannel::from_buffer(c, n != main && Some(n) != key)),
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
        // Behind what is set, which is for the first sample.
        let mut places = self.places.all().iter();
        let now = places.next().filter(|p| p.0 == 0);
        let now = now.map(|(at, spot)| transport(*at, spot, self.rate));
        // One after the other in time, and a place ahead of what moves there.
        let mut moves = self.moves.iter().peekable();
        let mut notes = self.notes.iter().peekable();
        let mut until = |events: &mut EventBuffer, end: u32| loop {
            let (at, note) = (moves.peek().map(|e| e.time()), notes.peek().map(|n| n.at));
            let (at, note) = (at.unwrap_or(end), note.map_or(end, u32::from));
            match at.min(note) < end {
                true if at <= note => moves.next().into_iter().for_each(|e| events.push(e)),
                true => notes
                    .next()
                    .into_iter()
                    .for_each(|n| sound(n, self.hears, events)),
                false => return,
            }
        };
        for (at, spot) in self.places.all().iter().filter(|p| p.0 > 0) {
            until(&mut self.events, (*at).into());
            self.events.push(&transport(*at, spot, self.rate));
        }
        until(&mut self.events, BLOCK as u32);
        self.moves.clear();
        self.notes.clear();
        let done = plugin.process(
            &input,
            &mut output,
            &InputEvents::from_buffer(&self.events),
            &mut OutputEvents::from_buffer(&mut self.said),
            Some(self.time),
            now.as_ref(),
        );
        // It has had them, whatever came of it, and the time has passed.
        self.events.clear();
        self.time += BLOCK as u64;
        // What it says of its controls counts in any case.
        self.heard();
        done?;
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
impl Clap {
    /// What it has said of its controls.
    fn heard(&mut self) {
        for event in &self.said {
            if let Some(e) = event.as_event::<ParamGestureBeginEvent>() {
                let id = e.param_id().map(|id| id.get());
                let id = id.filter(|id| self.line.open && !self.held.contains(id));
                if let Some(id) = id.filter(|_| self.held.len() < KNOBS) {
                    self.held.push(id);
                    self.news.push(News::Hand(HandMove::On(id)));
                }
            } else if let Some(e) = event.as_event::<ParamGestureEndEvent>() {
                let id = e.param_id().map(|id| id.get());
                let at = self.held.iter().position(|h| Some(*h) == id);
                if let Some(at) = at {
                    let id = self.held.swap_remove(at);
                    self.news.push(News::Hand(HandMove::Off(id)));
                }
            }
            let Some(event) = event.as_event::<ParamValueEvent>() else {
                continue;
            };
            let id = event.param_id().map(|id| id.get());
            let place = id.and_then(|id| self.table.place(id));
            let place = place.filter(|n| self.table.now(*n) != event.value());
            if let Some((n, knob)) = place.and_then(|n| Some((n, self.table.get(n)?))) {
                let now = event.value().clamp(knob.least, knob.most);
                self.edit += 1;
                self.table.stand(n, now, self.edit);
                // With a hand on this one it is an edit, and else its own doing.
                self.news.push(match self.held.contains(&knob.id) {
                    true => News::Hand(HandMove::To(knob.id, now)),
                    false => News::Moved(knob.id, now),
                });
            }
        }
        self.wishes.had.store(self.edit, Release);
    }
    /// While nothing plays there is no block that would take what is set, or bring what
    /// was moved in the window.
    fn flush(&mut self) {
        let Some(audio) = &mut self.audio else { return };
        let mut plugin = audio.plugin_handle();
        let Some(all) = plugin.get_extension::<PluginParams>() else {
            return;
        };
        self.said.clear();
        let set = InputEvents::from_buffer(&self.events);
        let mut said = OutputEvents::from_buffer(&mut self.said);
        all.flush_active(&mut plugin, &set, &mut said);
        self.events.clear();
        self.heard();
    }
}
impl Unit for Clap {
    fn latency(&self) -> u32 {
        self.latency
    }
    fn tail(&self) -> u32 {
        self.tail
    }
    fn knobs(&self) -> Vec<Knob> {
        self.table.all()
    }
    fn omitted(&self) -> u32 {
        self.table.omitted
    }
    fn set(&mut self, id: u32, value: f64) {
        // By the list as it is now, which Bro Tools may not have seen yet.
        if let Some((place, value)) = self.table.accepts(id, value) {
            if let Some(event) = turn(id, 0, value) {
                self.events.push(&event);
            }
            self.edit += 1;
            self.table.stand(place, value, self.edit);
        }
    }
    fn ride(&mut self, knob: usize, at: usize, value: f64) {
        if let Some(own) = self.table.get(knob)
            && let Some(event) = turn(own.id, at, value)
        {
            self.edit += 1;
            self.table.stand(knob, value, self.edit);
            match at {
                0 => self.events.push(&event),
                _ => self.moves.push(event),
            }
        }
    }
    fn place(&mut self, places: &Places) {
        self.places = *places;
    }
    fn accepts_notes(&self) -> bool {
        self.hears.midi || self.hears.clap
    }
    fn strike(&mut self, own: &Strike) {
        self.notes.push(*own);
    }
    fn knows_pedal(&self, _: u8) -> bool {
        self.hears.midi || !self.hears.clap
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()> {
        self.ran = Instant::now();
        if self.wishes.restart.load(Relaxed) {
            self.restart()?;
        }
        if let Err(e) = self.process(audio) {
            self.fails += 1;
            if self.fails >= FAILS {
                return Err(format!("it fails all the time: {e}").into());
            }
            eprintln!("brotools-plugin-helper: {e}");
            // Bro Tools plays the dry signal in place of what is no number.
            audio.fill([f32::NAN; 2]);
            return Ok(());
        }
        self.fails = 0;
        let tail = self.rings();
        if tail != self.tail {
            self.tail = tail;
            self.news.push(News::Tail(tail));
        }
        Ok(())
    }
    fn key(&self) -> Option<String> {
        self.key.clone()
    }
    fn hear(&mut self, key: Option<&[Frame; BLOCK]>) {
        self.side = key.copied();
    }
    fn check(&self) -> Result<()> {
        self.line.check()
    }
    fn door(&mut self) -> Option<brotools_hosting::Door> {
        Some(self.line.door(&self.main, || None))
    }
    fn reset(&mut self) {
        if let Some(audio) = &mut self.audio {
            audio.reset();
        }
    }
    fn save(&mut self) {
        // It has all that was set by then.
        if !self.events.is_empty() {
            self.flush();
        }
        let (answer, answered) = sync_channel(1);
        // If it has ended, `saved` tells.
        let _ = self.main.send(Word::Save(answer));
        self.saved = Some(answered);
    }
    fn saved(&mut self) -> Option<Saved> {
        let saved = match self.saved.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Saved::Failed(ENDED.into()),
            Ok(saved) => saved,
        };
        self.saved = None;
        Some(saved)
    }
    fn news(&mut self, to: &mut Vec<News>) {
        if self.wishes.changed.swap(false, Relaxed) {
            self.news.push(News::State);
        }
        while let Ok(table) = self.tables.pop() {
            self.renew(table);
        }
        if self.line.open && self.ran.elapsed() > RESTS {
            self.flush();
        }
        let mut room = TAKES;
        while let Some(said) = self.line.said(&mut room) {
            if let Said::Pane(number, pane) = said {
                if pane != Pane::Open {
                    // All that was moved before that comes before it.
                    self.flush();
                    self.held.clear();
                    self.news.push(News::Hand(HandMove::AllOff));
                }
                self.news.push(News::Window(number, pane));
            }
        }
        to.append(&mut self.news);
    }
}
impl Drop for Clap {
    fn drop(&mut self) {
        if let Some(audio) = self.audio.take() {
            let _ = self.main.send(Word::Close(audio.stop_processing()));
        }
    }
}
