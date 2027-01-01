//! What tracks send to MIDI equipment outside. One thread does all of it. It asks the
//! callback's own clock which frame is heard, as timecode does, and sends each message as
//! its frame comes, so the callback has no part in it. What keyboards play goes the same way.
//!
//! Whatever ends, turns or goes elsewhere takes the notes along that it has left sounding.
use super::*;
use brotools_engine::{
    Outlet, Program, Pulses, Spoken, Track,
    midi_heard::{Listen, Played},
};
use brotools_surface::{Midi, Ports, timecode::Output};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::{
        Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
};

const FILE: &str = "midi-outputs.json";
/// Frames that one port can be earlier or later.
const MOST_LATER: i32 = 10_000;
/// How long a port that is not there is left alone, and how often all are listed.
const AGAIN: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_secs(2);
/// Messages of keyboards that can wait.
const WAITING: usize = 4096;
/// Pedals that hold notes: sustain, sostenuto and hold 2.
const PEDALS: [u8; 3] = [64, 66, 69];

type Sent = std::result::Result<(), String>;
type Sink = Box<dyn FnMut(&[u8]) -> Sent + Send>;
type Opened = std::result::Result<Sink, String>;
type Names = std::result::Result<Vec<String>, String>;
/// The ports of this computer, or of a test.
pub(super) struct Wall {
    pub open: Box<dyn Fn(&str) -> Opened + Send>,
    pub names: Arc<dyn Fn() -> Names + Send + Sync>,
}
impl Default for Wall {
    fn default() -> Self {
        Self {
            open: Box::new(|name| {
                let mut own = Output::open(name)?;
                Ok(Box::new(move |bytes: &[u8]| own.send(bytes)))
            }),
            names: Arc::new(|| Ok(Midi::default().names()?.outputs)),
        }
    }
}
/// What is set for one port, whichever session is open.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Own {
    /// Samples that it gets everything later.
    later: i32,
    /// It gets MIDI Beat Clock.
    beats: bool,
    /// The keyboard of this name does not sound by itself, so it hears what is played on it.
    silent: bool,
}
type Setup = BTreeMap<String, Own>;
fn written(setup: &Setup) -> Value {
    let own = |o: &Own| json!({"offset": o.later, "beat_clock": o.beats, "local_off": o.silent});
    let all = setup.iter().filter(|s| *s.1 != Own::default());
    all.map(|(name, o)| (name.clone(), own(o))).collect()
}
fn understood(file: &Value) -> Setup {
    let all = file.as_object().into_iter().flatten();
    let own = |v: &Value| Own {
        later: v["offset"]
            .as_i64()
            .map_or(0, |n| n.clamp(-MOST_LATER as i64, MOST_LATER as i64) as i32),
        beats: v["beat_clock"].as_bool().unwrap_or_default(),
        silent: v["local_off"].as_bool().unwrap_or_default(),
    };
    all.map(|(name, v)| (name.clone(), own(v))).collect()
}

/// What is heard at a moment: the frame, as if there was no loop, how often that came round
/// by then, and where this began.
#[derive(Clone, Copy)]
struct Heard {
    at: f64,
    turns: u64,
    began: u64,
}
type Clock = Arc<dyn Fn(Instant) -> Option<Heard> + Send + Sync>;
/// What plays.
#[derive(Clone)]
struct Source {
    clock: Clock,
    /// Another one means another stream.
    id: usize,
    hz: u32,
    round: Option<Range<u64>>,
    /// Samples that all notes are later, by the preferences.
    later: i64,
}
#[derive(Clone)]
struct Lane {
    /// The track, wherever it stands.
    mark: u64,
    spoken: Arc<Spoken>,
    on: bool,
}
/// What the window tells the thread, and what it hears back.
#[derive(Default)]
struct Board {
    lanes: Vec<Lane>,
    source: Option<Source>,
    pulses: Pulses,
    setup: Setup,
    /// Ports that something else has.
    taken: BTreeMap<String, String>,
    /// The tracks that keyboards play on.
    hears: Vec<(Listen, u64)>,
    /// All notes are to end.
    panic: bool,
    /// Keyboards sent more than could wait.
    lost: bool,
    stop: bool,
    /// Somebody looks at the list of ports until then.
    looks: Option<Instant>,
    names: Option<Names>,
    /// Why ports do not work.
    errors: BTreeMap<String, String>,
}
enum Say {
    Wake,
    /// A message of this keyboard, or none if it is gone.
    Live(Arc<str>, Option<[u8; 3]>),
}
struct Desk {
    board: Mutex<Board>,
    say: SyncSender<Say>,
    said: Mutex<Option<Receiver<Say>>>,
}
/// The end that the window and the keyboards have.
#[derive(Clone)]
pub(super) struct Mouth(Arc<Desk>);
impl Default for Mouth {
    fn default() -> Self {
        let (say, said) = sync_channel(WAITING);
        Self(Arc::new(Desk {
            board: Default::default(),
            say,
            said: Mutex::new(Some(said)),
        }))
    }
}
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}
impl Mouth {
    fn board(&self) -> MutexGuard<'_, Board> {
        lock(&self.0.board)
    }
    /// On the thread of a keyboard. Never waits for room.
    pub fn play(&self, port: &Arc<str>, bytes: Option<[u8; 3]>) {
        if !self.board().hears.is_empty()
            && self.0.say.try_send(Say::Live(port.clone(), bytes)).is_err()
        {
            self.board().lost = true;
        }
    }
}

/// Where something is on its way through the session.
#[derive(Default)]
struct Way {
    /// When it was where, in which stream that began where.
    last: Option<(Instant, f64, (usize, u64))>,
}
enum Step {
    /// A little further, up to this place.
    On(f64),
    /// Round the loop, from its end to its start, and on up to there.
    Round(u64, u64, f64),
    /// From elsewhere to this frame, and up to there, which can still be ahead of it.
    Jump(f64, f64),
}
impl Way {
    fn step(&mut self, now: Instant, own: &Source, heard: Heard, later: f64) -> Step {
        let hz = f64::from(own.hz);
        let round = own.round.clone();
        let at = video::looped(heard.at - later, heard.turns, [round.clone(), round]);
        let stream = (own.id, heard.began);
        let Some((then, last, _)) = self.last.filter(|l| l.2 == stream) else {
            // What lies ahead of where it began is not part of it.
            self.last = Some((now, at, stream));
            return Step::Jump(at.max(heard.began as f64), at);
        };
        let gone = now.saturating_duration_since(then).as_secs_f64() * hz;
        let slack = hz / 4.;
        let step = match &own.round {
            Some(r)
                if at < last - hz / 50.
                    && last <= r.end as f64
                    && at >= r.start as f64
                    && r.end as f64 - last + at - r.start as f64 <= gone + slack =>
            {
                Step::Round(r.end, r.start, at)
            }
            _ if at < last - slack || at > last + gone + slack => Step::Jump(at, at),
            // A device tells of a whole block at once, so it can seem to go back a little.
            _ => Step::On(at.max(last)),
        };
        let at = match step {
            Step::On(at) | Step::Jump(_, at) | Step::Round(.., at) => at,
        };
        self.last = Some((now, at, stream));
        step
    }
}

/// One port with what it was told last.
struct Port {
    sink: Option<Sink>,
    next: Instant,
    /// The values of controllers, programs, bends and pressure, by status and number.
    sent: BTreeMap<(u8, u8), [u8; 2]>,
    beats: Way,
    /// The next pulse, and whether the equipment runs already.
    pulse: Option<(u64, bool)>,
}
/// Where a controller is that nobody touches. None for those that stay where they are.
fn rest(status: u8, number: u8) -> Option<[u8; 2]> {
    match (status >> 4, number) {
        (0xe, _) => Some([0, 64]),
        (0xd, _) => Some([0, 0]),
        (0xb, 11) => Some([11, 127]),
        (0xb, 1 | 64..=69) => Some([number, 0]),
        _ => None,
    }
}
fn length(status: u8) -> usize {
    if matches!(status >> 4, 0xc | 0xd) {
        2
    } else {
        3
    }
}
/// What a message sets, if it sets anything that stays.
fn sets(bytes: [u8; 3]) -> Option<(u8, u8)> {
    match bytes[0] >> 4 {
        0xb if bytes[1] < 120 => Some((bytes[0], bytes[1])),
        0xc..=0xe => Some((bytes[0], 0)),
        _ => None,
    }
}
impl Port {
    fn new(now: Instant) -> Self {
        Self {
            sink: None,
            next: now,
            sent: BTreeMap::new(),
            beats: Way::default(),
            pulse: None,
        }
    }
    fn raw(&mut self, bytes: &[u8], now: Instant) -> Sent {
        let Some(sink) = &mut self.sink else {
            return Ok(());
        };
        let done = sink(bytes);
        if done.is_err() {
            self.lose(now);
        }
        done
    }
    fn lose(&mut self, now: Instant) {
        (self.sink, self.next, self.pulse) = (None, now + AGAIN, None);
        self.sent.clear();
    }
    fn send(&mut self, bytes: [u8; 3], now: Instant) -> Sent {
        if let Some(what) = sets(bytes) {
            self.sent.insert(what, [bytes[1], bytes[2]]);
        } else if bytes[0] >> 4 == 0xb && bytes[1] == 121 {
            self.sent
                .retain(|(status, _), _| *status & 15 != bytes[0] & 15);
        }
        self.raw(&bytes[..length(bytes[0])], now)
    }
    fn lift(&mut self, channel: u8, now: Instant) -> Sent {
        for pedal in PEDALS {
            let down = self.sent.get(&(0xb0 | channel, pedal));
            if down.is_some_and(|v| v[1] > 0) {
                self.send([0xb0 | channel, pedal, 0], now)?;
            }
        }
        Ok(())
    }
}
/// One track on one channel of one port.
struct Voice {
    spoken: Arc<Spoken>,
    way: Way,
    next: usize,
    /// Keys that sound, and how often.
    held: BTreeMap<u8, u32>,
    /// Those that keyboards hold.
    live: BTreeSet<(Arc<str>, u8)>,
    on: bool,
}
impl Voice {
    /// Ends the notes of the session and lifts the pedals.
    fn hush(&mut self, port: &mut Port, channel: u8, now: Instant) -> Sent {
        for (key, count) in std::mem::take(&mut self.held) {
            for _ in 0..count {
                port.send([0x80 | channel, key, 64], now)?;
            }
        }
        port.lift(channel, now)
    }
    /// Ends what this keyboard holds, or all of them.
    fn release(
        &mut self,
        from: Option<&Arc<str>>,
        port: &mut Port,
        channel: u8,
        now: Instant,
    ) -> Sent {
        let gone = |l: &(Arc<str>, u8)| from.is_none_or(|f| *f == l.0);
        let keys = self.live.iter().filter(|l| gone(l)).map(|l| l.1);
        let keys = keys.collect::<Vec<_>>();
        if keys.is_empty() {
            return Ok(());
        }
        self.live.retain(|l| !gone(l));
        for key in keys {
            port.send([0x80 | channel, key, 64], now)?;
        }
        port.lift(channel, now)
    }
    /// Goes to this place: the next message from there on, and every controller as it is by then.
    fn place(&mut self, at: f64, port: &mut Port, channel: u8, now: Instant) -> Sent {
        let at = at.max(0.).ceil() as u64;
        let events = &self.spoken.events;
        self.next = events.partition_point(|e| e.0 < at);
        let mut now_set = BTreeMap::<(u8, u8), [u8; 2]>::new();
        for (_, bytes) in &events[..self.next] {
            if let Some((status, number)) = sets(*bytes) {
                now_set.insert((status | channel, number), [bytes[1], bytes[2]]);
            }
        }
        if !now_set.contains_key(&(0xc0 | channel, 0)) {
            for bytes in self.spoken.program.iter().flat_map(|p| p.messages()) {
                if let Some((status, number)) = sets(bytes) {
                    now_set.insert((status | channel, number), [bytes[1], bytes[2]]);
                }
            }
        }
        // What was turned elsewhere, and has no value here.
        let mine = port
            .sent
            .keys()
            .filter(|(status, _)| status & 15 == channel);
        for &(status, number) in mine {
            if let Some(rest) = rest(status, number) {
                now_set.entry((status, number)).or_insert(rest);
            }
        }
        // A bank counts only with the program behind it.
        let sound = [
            (0xb0 | channel, 0),
            (0xb0 | channel, 32),
            (0xc0 | channel, 0),
        ];
        let differs = |port: &Port, what: &(u8, u8)| {
            let wanted = now_set.get(what);
            wanted.is_some() && wanted != port.sent.get(what)
        };
        let anew = sound.iter().any(|what| differs(port, what));
        let others = now_set
            .keys()
            .filter(|k| !sound.contains(k) && differs(port, k));
        let others = others.copied().collect::<Vec<_>>();
        for what in sound.into_iter().filter(|_| anew).chain(others) {
            if let Some([first, second]) = now_set.get(&what) {
                port.send([what.0, *first, *second], now)?;
            }
        }
        Ok(())
    }
    /// Sends all ahead of this frame, and what is there if it is `whole`.
    fn go(&mut self, to: f64, whole: bool, port: &mut Port, channel: u8, now: Instant) -> Sent {
        while let Some(&(frame, [status, first, second])) = self.spoken.events.get(self.next) {
            let due = if whole {
                // The nearest frame counts.
                frame as f64 <= to + 0.5
            } else {
                (frame as f64) < to
            };
            if !due {
                break;
            }
            self.next += 1;
            match (status >> 4, second) {
                (9, 1..) => *self.held.entry(first).or_default() += 1,
                (8 | 9, _) => {
                    // The end of a note that never began here would cut that of a keyboard.
                    let Some(count) = self.held.get_mut(&first) else {
                        continue;
                    };
                    *count -= 1;
                    if *count == 0 {
                        self.held.remove(&first);
                    }
                }
                _ => {}
            }
            port.send([status | channel, first, second], now)?;
        }
        Ok(())
    }
}
struct Worker {
    wall: Wall,
    ports: BTreeMap<String, Port>,
    voices: BTreeMap<(u64, Outlet), Voice>,
    hears: Vec<(Listen, u64)>,
    setup: Setup,
    /// The list of ports that was asked for, and when.
    asked: Option<Receiver<Names>>,
    looked: Option<Instant>,
}
impl Worker {
    fn new(wall: Wall) -> Self {
        Self {
            wall,
            ports: BTreeMap::new(),
            voices: BTreeMap::new(),
            hears: vec![],
            setup: Setup::new(),
            asked: None,
            looked: None,
        }
    }
    /// Lists the ports now and then, on a thread of its own, as a system can take long. One
    /// that was pulled out says nothing by itself.
    fn look(&mut self, wanted: bool, board: &Mutex<Board>, now: Instant) {
        if let Some(from) = &self.asked {
            let names = match from.try_recv() {
                Ok(names) => names,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("the ports cannot be listed".into()),
            };
            self.asked = None;
            if let Ok(names) = &names {
                for (name, port) in &mut self.ports {
                    if port.sink.is_some() && !names.contains(name) {
                        port.lose(now);
                        lock(board)
                            .errors
                            .insert(name.clone(), format!("{name} is not there"));
                    }
                }
                self.settle();
            }
            lock(board).names = Some(names);
        }
        let due = self
            .looked
            .is_none_or(|at| now.saturating_duration_since(at) >= LOOK);
        if wanted && due {
            self.looked = Some(now);
            let (to, from) = sync_channel(1);
            let names = self.wall.names.clone();
            let thread = thread::Builder::new().name("MIDI outputs".into());
            if thread.spawn(move || _ = to.send(names())).is_ok() {
                self.asked = Some(from);
            }
        }
    }
    /// Nothing sounds on a port that is gone, and what goes there begins anew once it is back.
    fn settle(&mut self) {
        for ((_, to), voice) in &mut self.voices {
            if self.ports.get(&to.port).is_none_or(|p| p.sink.is_none()) {
                voice.held.clear();
                voice.live.clear();
                voice.way.last = None;
            }
        }
    }
    /// Does all that is due, and returns how long nothing is.
    fn turn(&mut self, board: &Mutex<Board>, now: Instant) -> Duration {
        let (lanes, source, pulses, panic, lost, looks) = {
            let mut b = lock(board);
            self.hears.clone_from(&b.hears);
            self.setup.clone_from(&b.setup);
            let taken = &b.taken;
            self.setup.retain(|name, _| !taken.contains_key(name));
            let mut lanes = if b.stop { vec![] } else { b.lanes.clone() };
            for lane in &mut lanes {
                // Somebody else has the port by now.
                if lane.spoken.to.iter().any(|to| taken.contains_key(&to.port)) {
                    Arc::make_mut(&mut lane.spoken)
                        .to
                        .retain(|to| !taken.contains_key(&to.port));
                }
            }
            let source = b.source.clone().filter(|_| !b.stop);
            let flags = (std::mem::take(&mut b.panic), std::mem::take(&mut b.lost));
            let looks = b.looks.is_some_and(|until| until > now);
            (lanes, source, b.pulses.clone(), flags.0, flags.1, looks)
        };
        let beats = self.setup.iter().filter(|s| s.1.beats).map(|s| s.0.clone());
        let used = lanes
            .iter()
            .flat_map(|l| &l.spoken.to)
            .map(|to| to.port.clone());
        let used = used.chain(beats).collect::<BTreeSet<_>>();
        self.look(looks || !used.is_empty(), board, now);
        let mut errors = BTreeMap::new();
        self.follow(&lanes, lost, &mut errors, now);
        self.ports.retain(|name, _| used.contains(name));
        for name in used {
            let port = self
                .ports
                .entry(name.clone())
                .or_insert_with(|| Port::new(now));
            if port.sink.is_none() && port.next <= now {
                port.next = now + AGAIN;
                match (self.wall.open)(&name) {
                    Ok(sink) => {
                        port.sink = Some(sink);
                        lock(board).errors.remove(&name);
                    }
                    Err(e) => _ = errors.insert(name, e),
                }
            }
        }
        if panic {
            self.silence(&mut errors, now);
        }
        let mut wait = Duration::from_millis(if source.is_some() { 5 } else { 20 });
        let heard = source.and_then(|own| Some((own.clone(), (own.clock)(now)?)));
        for ((_, to), voice) in &mut self.voices {
            let Some(port) = self.ports.get_mut(&to.port).filter(|p| p.sink.is_some()) else {
                continue;
            };
            let later = self.setup.get(&to.port).map_or(0, |s| s.later);
            let done = speak(
                voice,
                port,
                to.channel,
                heard.as_ref(),
                later,
                (now, &mut wait),
            );
            if let Err(e) = done {
                errors.insert(to.port.clone(), e);
            }
        }
        for (name, port) in &mut self.ports {
            let own = self.setup.get(name).copied().unwrap_or_default();
            let heard = heard.as_ref().filter(|_| own.beats);
            if let Err(e) = tick(port, &pulses, heard, own.later, (now, &mut wait)) {
                errors.insert(name.clone(), e);
            }
        }
        if !errors.is_empty() {
            self.settle();
            lock(board).errors.append(&mut errors);
        }
        wait
    }
    /// Has a voice for each channel that a track goes to, and for no other.
    fn follow(
        &mut self,
        lanes: &[Lane],
        lost: bool,
        errors: &mut BTreeMap<String, String>,
        now: Instant,
    ) {
        let all = lanes
            .iter()
            .flat_map(|l| l.spoken.to.iter().map(move |to| ((l.mark, to.clone()), l)));
        let wanted = all.collect::<BTreeMap<_, _>>();
        let ports = &mut self.ports;
        let hears = &self.hears;
        self.voices.retain(|key, voice| {
            let lane = wanted.get(key);
            let stays = lane.is_some();
            let Some(port) = ports.get_mut(&key.1.port) else {
                return stays;
            };
            let channel = key.1.channel;
            let mut done = Ok(());
            let same = lane.is_some_and(|l| {
                Arc::ptr_eq(&l.spoken, &voice.spoken)
                    || l.spoken.events == voice.spoken.events
                        && l.spoken.later == voice.spoken.later
            });
            if !same {
                // Other notes, so those that sound may have no end any more.
                done = voice.hush(port, channel, now);
                voice.way.last = None;
            }
            if !stays || lost || !hears.iter().any(|h| h.1 == key.0) {
                done = done.and_then(|()| voice.release(None, port, channel, now));
            }
            if let Some(lane) = lane {
                let new = lane
                    .spoken
                    .program
                    .filter(|_| lane.spoken.program != voice.spoken.program);
                for [status, first, second] in new.iter().flat_map(|p| p.messages()) {
                    done = done.and_then(|()| port.send([status | channel, first, second], now));
                }
                (voice.spoken, voice.on) = (lane.spoken.clone(), lane.on);
            }
            if let Err(e) = done {
                errors.insert(key.1.port.clone(), e);
            }
            stays
        });
        for (key, lane) in wanted {
            self.voices.entry(key).or_insert_with(|| Voice {
                spoken: lane.spoken.clone(),
                way: Way::default(),
                next: 0,
                held: BTreeMap::new(),
                live: BTreeSet::new(),
                on: lane.on,
            });
        }
    }
    /// Ends every note on every channel, whoever began it.
    fn silence(&mut self, errors: &mut BTreeMap<String, String>, now: Instant) {
        for (name, port) in &mut self.ports {
            let all = (0..16).flat_map(|c| [64, 66, 69, 123, 120].map(|n| [0xb0 | c, n, 0]));
            let done = all.into_iter().try_for_each(|bytes| port.send(bytes, now));
            if let Err(e) = done {
                errors.insert(name.clone(), e);
            }
        }
        for voice in self.voices.values_mut() {
            voice.held.clear();
            voice.live.clear();
        }
    }
    /// Passes on what a keyboard plays. The one that it is played on sounds by itself.
    fn play(&mut self, from: &Arc<str>, bytes: Option<[u8; 3]>, now: Instant) {
        for ((mark, to), voice) in &mut self.voices {
            let Some(port) = self.ports.get_mut(&to.port) else {
                continue;
            };
            let Some(bytes) = bytes else {
                let _ = voice.release(Some(from), port, to.channel, now);
                continue;
            };
            let played = Played {
                port: from.clone(),
                at: now,
                bytes,
            };
            let hears = self
                .hears
                .iter()
                .any(|h| h.1 == *mark && h.0.takes(&played));
            let silent = self.setup.get(&to.port).is_some_and(|s| s.silent);
            if !hears || !voice.on || *to.port == **from && !silent {
                continue;
            }
            let [status, first, second] = bytes;
            let key = (from.clone(), first);
            let goes = match (status >> 4, second) {
                (9, 1..) => {
                    voice.live.insert(key);
                    true
                }
                (8 | 9, _) => voice.live.remove(&key),
                _ => true,
            };
            if goes {
                let _ = port.send([status & 0xf0 | to.channel, first, second], now);
            }
        }
    }
}
fn speak(
    voice: &mut Voice,
    port: &mut Port,
    channel: u8,
    heard: Option<&(Source, Heard)>,
    later: i32,
    (now, wait): (Instant, &mut Duration),
) -> Sent {
    let Some((own, heard)) = heard else {
        if voice.way.last.take().is_some() {
            voice.hush(port, channel, now)?;
        }
        return Ok(());
    };
    let later = own.later + i64::from(later) + voice.spoken.later;
    let step = voice.way.step(now, own, *heard, later as f64);
    let (Step::On(at) | Step::Jump(_, at) | Step::Round(.., at)) = step;
    if !voice.on || voice.spoken.is_mute_at(at.max(0.) as u64) {
        voice.way.last = None;
        voice.hush(port, channel, now)?;
        return voice.release(None, port, channel, now);
    }
    match step {
        Step::On(_) => {}
        Step::Jump(from, _) => {
            voice.hush(port, channel, now)?;
            voice.place(from, port, channel, now)?;
        }
        Step::Round(end, start, _) => {
            voice.go(end as f64, false, port, channel, now)?;
            voice.hush(port, channel, now)?;
            voice.place(start as f64, port, channel, now)?;
        }
    }
    voice.go(at, true, port, channel, now)?;
    if let Some((frame, _)) = voice.spoken.events.get(voice.next) {
        soon(wait, *frame as f64 - at, own.hz);
    }
    Ok(())
}
fn soon(wait: &mut Duration, frames: f64, hz: u32) {
    let left = (frames / f64::from(hz)).clamp(0.0005, 1.);
    *wait = (*wait).min(Duration::from_secs_f64(left));
}
/// MIDI Beat Clock: where it goes on, that it does, and the pulses.
fn tick(
    port: &mut Port,
    pulses: &Pulses,
    heard: Option<&(Source, Heard)>,
    later: i32,
    (now, wait): (Instant, &mut Duration),
) -> Sent {
    let stop = |port: &mut Port| match port.pulse.take() {
        Some((_, true)) => port.raw(&[0xfc], now),
        _ => Ok(()),
    };
    let Some((own, heard)) = heard.filter(|_| port.sink.is_some()) else {
        port.beats.last = None;
        return stop(port);
    };
    let step = port.beats.step(now, own, *heard, later.into());
    let (Step::On(at) | Step::Jump(_, at) | Step::Round(.., at)) = step;
    let from = match step {
        Step::On(_) => None,
        Step::Jump(from, _) => Some(from.max(0.).ceil() as u64),
        Step::Round(_, start, _) => Some(start),
    };
    if let Some(from) = from {
        stop(port)?;
        // Equipment counts its place in sixteenths, so it begins with one of those.
        let first = pulses.from(from).map(|p| p.next_multiple_of(6));
        port.pulse = first.map(|p| (p, false));
        if let Some(place) = first.map(|p| p / 6).filter(|p| (1..1 << 14).contains(p)) {
            port.raw(&[0xf2, (place & 127) as u8, (place >> 7) as u8], now)?;
        }
    }
    while let Some((pulse, runs)) = port.pulse
        && let Some(frame) = pulses.frame(pulse)
    {
        if frame as f64 > at + 0.5 {
            soon(wait, frame as f64 - at, own.hz);
            break;
        }
        if !runs {
            port.raw(&[if pulse == 0 { 0xfa } else { 0xfb }], now)?;
        }
        port.pulse = Some((pulse + 1, true));
        port.raw(&[0xf8], now)?;
    }
    Ok(())
}
fn run(desk: &Desk, said: &Receiver<Say>, wall: Wall) {
    let mut worker = Worker::new(wall);
    loop {
        let wait = worker.turn(&desk.board, Instant::now());
        if lock(&desk.board).stop {
            // Its voices are gone by now, and with them all that sounded.
            return;
        }
        let mut next = match said.recv_timeout(wait) {
            Ok(next) => Some(next),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        while let Some(say) = next {
            if let Say::Live(port, bytes) = say {
                worker.play(&port, bytes, Instant::now());
            }
            next = said.try_recv().ok();
        }
    }
}

/// The window's side.
#[derive(Default)]
pub(super) struct MidiOut {
    pub mouth: Mouth,
    wall: Option<Wall>,
    setup: Setup,
    file: Option<PathBuf>,
    /// Says that the thread has ended.
    done: Option<Receiver<()>>,
    /// The session that the notes were taken from.
    from: Option<(clip_list::Revision, PathBuf, i64)>,
    window: bool,
    error: String,
}
impl Drop for MidiOut {
    fn drop(&mut self) {
        if let Some(done) = &self.done {
            self.mouth.board().stop = true;
            let _ = self.mouth.0.say.try_send(Say::Wake);
            // Nothing may go on sounding, and no port may keep the program from closing.
            let _ = done.recv_timeout(Duration::from_millis(500));
        }
    }
}
impl MidiOut {
    pub fn load(&mut self) {
        self.file = self.file.take().or_else(|| surfaces::settings(FILE).ok());
        if let Some(Ok(bytes)) = self.file.as_ref().map(std::fs::read) {
            self.setup = understood(&serde_json::from_slice(&bytes).unwrap_or_default());
        }
    }
    fn begin(&mut self) {
        let said = lock(&self.mouth.0.said).take();
        let Some(said) = said else { return };
        let (tell, done) = sync_channel(1);
        let (desk, wall) = (self.mouth.0.clone(), self.wall.take().unwrap_or_default());
        let thread = thread::Builder::new().name("MIDI output".into());
        let work = move || {
            run(&desk, &said, wall);
            let _ = tell.send(());
        };
        match thread.spawn(work) {
            Ok(_) => self.done = Some(done),
            Err(e) => self.error = e.to_string(),
        }
    }
    fn keep(&mut self) {
        let file = self
            .file
            .as_ref()
            .map(|f| surfaces::keep(f, &written(&self.setup)));
        if let Some(Err(e)) = file {
            self.error = format!("This setup will not be remembered: {e}");
        }
    }
}
/// A port in a menu, and who else has it.
type Listed = Arc<[(String, Option<String>)]>;
fn listed() -> egui::Id {
    egui::Id::new("MIDI output ports")
}
fn looked() -> egui::Id {
    egui::Id::new("MIDI output ports are shown")
}
#[derive(Clone, Debug)]
pub(super) enum Change {
    Outlets(Vec<Outlet>),
    Program(Option<Program>),
}
/// The part of a track's output menu that is for its notes.
pub(super) fn menu(ui: &mut egui::Ui, track: &Track) -> Option<Change> {
    ui.data_mut(|d| d.insert_temp(looked(), Instant::now()));
    let known = ui.data(|d| d.get_temp::<Listed>(listed()));
    let (looks, all) = (known.is_none(), known.unwrap_or_default());
    let now = &track.props.outlets;
    let mut ask = None;
    ui.menu_button("MIDI Output", |ui| {
        if ui.selectable_label(now.is_empty(), "None").clicked() {
            ask = Some(Change::Outlets(vec![]));
            ui.close();
        }
        // Chosen ones stay in the menu while they are away.
        let away = now
            .iter()
            .map(|o| &o.port)
            .filter(|p| !all.iter().any(|a| a.0 == **p));
        let away = away.collect::<BTreeSet<_>>();
        let there = all.iter().map(|(name, user)| (name, user.as_deref()));
        for (name, user) in there.chain(away.into_iter().map(|n| (n, Some("not there")))) {
            if let Some(user) = user.filter(|u| *u != "not there") {
                ui.add_enabled(false, egui::Button::new(format!("{name} · used by {user}")));
                continue;
            }
            let title = match user {
                Some(why) => format!("{name} · {why}"),
                None => name.clone(),
            };
            ui.menu_button(title, |ui| {
                for channel in 0..16 {
                    let own = Outlet {
                        port: name.clone(),
                        channel,
                    };
                    let on = now.contains(&own);
                    let press = ui.selectable_label(on, format!("Channel {}", channel + 1));
                    let press = press.on_hover_text("Hold Start to send to several");
                    if press.clicked() {
                        let more = start::is_held(window::click_keys(&press));
                        let mut next = if more { now.clone() } else { vec![] };
                        match on && more {
                            true => next.retain(|o| *o != own),
                            false => next.push(own),
                        }
                        ask = Some(Change::Outlets(next));
                        ui.close();
                    }
                }
            });
        }
        match all.is_empty() {
            true if looks => _ = ui.weak("Looking for MIDI outputs"),
            true => _ = ui.weak("No MIDI outputs were found"),
            false => {}
        }
    });
    let program = track.props.program;
    ui.add_enabled_ui(!now.is_empty(), |ui| {
        ui.menu_button("MIDI Program", |ui| {
            if ui.selectable_label(program.is_none(), "None").clicked() {
                ask = Some(Change::Program(None));
                ui.close();
            }
            for first in (0..128).step_by(16) {
                ui.menu_button(format!("{} to {}", first + 1, first + 16), |ui| {
                    for number in first..first + 16 {
                        let on = program.is_some_and(|p| p.number == number);
                        if ui.selectable_label(on, (number + 1).to_string()).clicked() {
                            let bank = program.and_then(|p| p.bank);
                            ask = Some(Change::Program(Some(Program { bank, number })));
                            ui.close();
                        }
                    }
                });
            }
            if let Some(own) = program {
                ui.separator();
                let mut bank = own.bank.map_or(-1, i32::from);
                let value = egui::DragValue::new(&mut bank)
                    .range(-1..=16_383)
                    .prefix("Bank ");
                let value = value.custom_formatter(|n, _| match n < 0. {
                    true => "None".into(),
                    false => n.to_string(),
                });
                let press = ui.add(value.update_while_editing(false));
                if (press.drag_stopped()
                    || press.lost_focus()
                    || press.changed() && !press.dragged())
                    && bank != own.bank.map_or(-1, i32::from)
                {
                    let bank = u16::try_from(bank).ok();
                    ask = Some(Change::Program(Some(Program { bank, ..own })));
                }
            }
        });
    });
    ask
}

impl Studio {
    pub(super) fn change_outlets(&mut self, i: usize, change: Change) {
        let done = match change {
            Change::Program(program) => self.arrange("Changed the MIDI program", |doc| {
                doc.tracks[i].props.program = program;
                Ok(())
            }),
            // Without an instrument its own tones come and go with this.
            Change::Outlets(to) => {
                self.editing.carry = true;
                let done = self.rework("Changed the MIDI output", |doc, _, _| {
                    doc.tracks[i].props.outlets = to;
                    Ok(BTreeSet::from([i]))
                });
                self.editing.carry = false;
                done
            }
        };
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// All MIDI Notes Off.
    pub(super) fn notes_off(&mut self) {
        self.inputs.thru.hush();
        self.midi_out.mouth.board().panic = true;
        let _ = self.midi_out.mouth.0.say.try_send(Say::Wake);
        self.status = "All MIDI notes are off".into();
    }
    /// Who has an output for something else.
    fn taken_outputs(&self) -> BTreeMap<String, String> {
        let boards = self.surfaces.outputs();
        boards.chain(self.sync.outputs()).collect()
    }
    /// Tells the thread what there is to send by now. Once in each picture.
    pub(super) fn poll_midi_out(&mut self, ctx: &egui::Context) {
        let shown = ctx.data(|d| d.get_temp::<Instant>(looked()));
        let shown = self.midi_out.window || shown.is_some_and(|at| at.elapsed() < LOOK);
        let speaks = |d: &Session| d.tracks.iter().any(|t| !t.props.outlets.is_empty());
        let speaks = self.doc.as_ref().is_some_and(speaks);
        let beats = self.midi_out.setup.values().any(|o| o.beats);
        if self.midi_out.done.is_none() && !(shown || speaks || beats) {
            return;
        }
        self.midi_out.begin();
        let taken = self.taken_outputs();
        let plays = self.playback.as_ref().filter(|_| !self.paused);
        let hz = self.doc.as_ref().map_or(48_000, |d| d.sample_rate);
        let source = plays.map(|p| {
            let ctrl = p.ctrl.clone();
            let id = Arc::as_ptr(&ctrl) as usize;
            let clock = move |now: Instant| {
                let over = [&ctrl.done, &ctrl.retire].iter().any(|f| f.load(Relaxed));
                let over = over || ctrl.halt.load(Relaxed);
                let moment = ctrl.moment().filter(|_| !over)?;
                let (at, turns) = ctrl.heard_in(now, hz)?;
                Some(Heard {
                    at,
                    turns,
                    began: moment.began,
                })
            };
            Source {
                clock: Arc::new(clock),
                id,
                hz,
                round: self.prepared.0.clone().filter(|_| !self.sync.leads()),
                later: self.prepared.5,
            }
        });
        let from = (self.revision(), self.path.clone(), 0);
        let fresh = self.midi_out.from.as_ref() != Some(&from);
        let mut lanes = None;
        if fresh {
            let spoken = self.doc.as_ref().map_or(Ok(vec![]), Session::spoken);
            match spoken {
                Ok(all) => lanes = Some(all),
                Err(e) => self.midi_out.error = e.to_string(),
            }
            self.midi_out.from = Some(from);
            let pulses = Pulses::new(&self.score, hz);
            self.midi_out.mouth.board().pulses = pulses;
        }
        // Mutes, solos, folders and masters, as they are heard.
        let quiet = self
            .doc
            .as_ref()
            .filter(|_| speaks)
            .and_then(|d| self.levels(d).ok());
        let marks = |i: usize| {
            self.doc
                .as_ref()
                .and_then(|d| d.tracks.get(i)?.props.mark.id())
        };
        let on = |i: usize| {
            quiet
                .as_ref()
                .is_some_and(|l| l.get(i).is_some_and(|t| !t.stays_mute()))
        };
        let hears = self.played_tracks().into_iter();
        let hears = hears
            .filter_map(|(i, listen)| Some((listen, marks(i)?)))
            .collect();
        let changed = {
            let mut board = self.midi_out.mouth.board();
            if let Some(all) = lanes {
                let all = all.into_iter().filter_map(|spoken| {
                    Some(Lane {
                        mark: marks(spoken.track)?,
                        spoken: Arc::new(spoken),
                        on: true,
                    })
                });
                board.lanes = all.collect();
            }
            for lane in &mut board.lanes {
                lane.on = on(lane.spoken.track);
            }
            let stops = board.source.is_some() && source.is_none();
            (board.source, board.hears, board.taken) = (source, hears, taken);
            board.setup.clone_from(&self.midi_out.setup);
            if shown {
                board.looks = Some(Instant::now() + 2 * LOOK);
            }
            if let Some(names) = &board.names {
                let names = names.as_deref().unwrap_or_default();
                let user = |n: &String| (n.clone(), board.taken.get(n).cloned());
                let all = names.iter().map(user).collect::<Vec<_>>();
                ctx.data_mut(|d| d.insert_temp::<Listed>(listed(), all.into()));
            }
            stops || fresh
        };
        if changed {
            let _ = self.midi_out.mouth.0.say.try_send(Say::Wake);
        }
        if shown {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
    pub(super) fn open_midi_out(&mut self) {
        (self.midi_out.window, self.midi_out.error) = (true, String::new());
    }
    pub(super) fn asks_midi_out(&self) -> bool {
        self.midi_out.window
    }
    /// The ports with what is set for each.
    pub(super) fn midi_out_window(&mut self, ctx: &egui::Context) {
        let (names, errors, taken) = {
            let board = self.midi_out.mouth.board();
            let names = board.names.clone().unwrap_or(Ok(vec![]));
            (names, board.errors.clone(), board.taken.clone())
        };
        let why = names.as_ref().err().cloned();
        // Ports that tracks go to show as well while they are away.
        let tracks = self.doc.iter().flat_map(|d| &d.tracks);
        let wanted = tracks.flat_map(|t| &t.props.outlets);
        let wanted = wanted.map(|o| o.port.clone()).collect::<BTreeSet<_>>();
        let names = names.unwrap_or_default();
        let mut next = self.midi_out.setup.clone();
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("midi outputs".into()).show(ctx, |ui| {
            ui.set_width(620.);
            ui.heading("MIDI Output Devices");
            let all = names.iter().chain(next.keys()).chain(&wanted).cloned().collect::<BTreeSet<_>>();
            let list = egui::ScrollArea::vertical().max_height(320.);
            list.show(ui, |ui| {
                egui::Grid::new("midi outputs").num_columns(5).striped(true).show(ui, |ui| {
                    for head in ["Port", "Sample Offset", "MIDI Beat Clock", "Local Off", ""] {
                        ui.strong(head);
                    }
                    ui.end_row();
                    for name in &all {
                        ui.label(name);
                        let mut own = next.get(name).copied().unwrap_or_default();
                        let free = !taken.contains_key(name);
                        let value = egui::DragValue::new(&mut own.later);
                        let value = value.range(-MOST_LATER..=MOST_LATER).suffix(" samples");
                        ui.add_enabled(free, value)
                            .on_hover_text("Below zero for equipment that sounds late");
                        let id = ui.id().with(name);
                        ui.push_id((id, 0), |ui| {
                            ui.add_enabled(free, egui::Checkbox::without_text(&mut own.beats))
                        });
                        ui.push_id((id, 1), |ui| {
                            let tick = egui::Checkbox::without_text(&mut own.silent);
                            ui.add_enabled(free, tick).on_hover_text(
                                "The keyboard of this name is set to Local Off, so it is to hear what is played on it",
                            )
                        });
                        match (taken.get(name), errors.get(name)) {
                            (Some(user), _) => _ = ui.weak(format!("Used by {user}")),
                            (_, Some(e)) => _ = ui.colored_label(C::LIGHT_RED, e),
                            _ if !names.contains(name) => _ = ui.weak("Not there"),
                            _ => _ = ui.label(""),
                        }
                        ui.end_row();
                        next.insert(name.clone(), own);
                    }
                });
            });
            if all.is_empty() {
                ui.label("No MIDI outputs were found.");
            }
            for e in why.iter().chain(Some(&self.midi_out.error).filter(|e| !e.is_empty())) {
                ui.colored_label(C::LIGHT_RED, e);
            }
            ui.separator();
            close |= ui.button("Done").clicked();
        });
        next.retain(|_, own| *own != Own::default());
        if next != self.midi_out.setup {
            self.midi_out.setup = next;
            self.midi_out.keep();
        }
        self.midi_out.window = !close;
    }
}

#[cfg(test)]
#[path = "midi_out_tests.rs"]
mod tests;
