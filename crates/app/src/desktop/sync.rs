//! Timecode from and for others: following MIDI Time Code while the transport is
//! online, sending it while the session plays, and MIDI Machine Control both ways.
//!
//! What arrives waits in a queue that has an end, and is looked at once in a frame of the
//! window. What is sent goes out on a thread of its own. Playback keeps the clock of the
//! audio device, so a code that runs at another speed drifts, which the window tells.
use super::*;
use brotools_engine::timecode::{Rate, Timecode};
use brotools_surface::{
    Names,
    timecode::{Code, Heard, Input, Kind, Label, Machine, Output, Reader, command, full, quarter},
};
use serde_json::{Value, json};
use std::sync::{
    Mutex, PoisonError,
    atomic::AtomicBool,
    mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
};

const FILE: &str = "sync.json";
/// So long ahead of its first frame playback is made ready.
const AHEAD: Duration = Duration::from_millis(250);
/// The same for a take, which begins as soon as it can.
const SOON: Duration = Duration::from_millis(60);
/// How long a port that is not there or says nothing is left alone.
const AGAIN: Duration = Duration::from_secs(6);
/// All machines.
const ALL: u8 = 127;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Freewheel {
    None,
    Frames(u32),
    /// Plays on, whatever becomes of the code.
    Jam,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Setup {
    reader: String,
    generator: String,
    generates: bool,
    freewheel: Freewheel,
    /// Frames that the session is later than the code.
    offset: i32,
    /// Machine Control for others, and what they may ask of this session.
    master: bool,
    master_port: String,
    master_id: u8,
    remote: bool,
    remote_id: u8,
}
impl Default for Setup {
    fn default() -> Self {
        Self {
            reader: String::new(),
            generator: String::new(),
            generates: false,
            freewheel: Freewheel::Frames(8),
            offset: 0,
            master: false,
            master_port: String::new(),
            master_id: ALL,
            remote: false,
            remote_id: ALL,
        }
    }
}
impl Setup {
    fn hears(&self) -> bool {
        !self.reader.is_empty()
    }
    fn written(&self) -> Value {
        json!({
            "mtc_reader": self.reader,
            "mtc_generator": self.generator,
            "generate_mtc": self.generates,
            "freewheel": match self.freewheel {
                Freewheel::None => json!("none"),
                Freewheel::Frames(n) => json!(n),
                Freewheel::Jam => json!("jam"),
            },
            "offset": self.offset,
            "mmc_master": self.master,
            "mmc_out": self.master_port,
            "mmc_master_id": self.master_id,
            "mmc_remote": self.remote,
            "mmc_remote_id": self.remote_id,
        })
    }
    /// What cannot be read is as it is without a file.
    fn read(file: &Value) -> Self {
        let new = Self::default();
        let text = |name: &str| file[name].as_str().unwrap_or_default().to_owned();
        let on = |name: &str| file[name].as_bool().unwrap_or_default();
        let id = |name: &str| match file[name].as_u64() {
            Some(n) if n <= ALL.into() => n as u8,
            _ => ALL,
        };
        let offset = file["offset"].as_i64().and_then(|n| i32::try_from(n).ok());
        Self {
            reader: text("mtc_reader"),
            generator: text("mtc_generator"),
            generates: on("generate_mtc"),
            freewheel: match (file["freewheel"].as_u64(), file["freewheel"].as_str()) {
                (Some(n), _) => Freewheel::Frames(n.clamp(4, 40) as u32),
                (_, Some("none")) => Freewheel::None,
                (_, Some("jam")) => Freewheel::Jam,
                _ => new.freewheel,
            },
            offset: offset.unwrap_or_default(),
            master: on("mmc_master"),
            master_port: text("mmc_out"),
            master_id: id("mmc_master_id"),
            remote: on("mmc_remote"),
            remote_id: id("mmc_remote_id"),
        }
    }
    fn is_idle(&self) -> bool {
        !self.hears() && !self.generates && !self.master
    }
}

/// How the code counts at this rate, and how many frames of the session one of its frames
/// is, as it has none faster than 30.
fn kind(rate: Rate) -> (Kind, u32) {
    let (kind, own) = match rate.count() {
        24 | 48 => (0, 24),
        25 | 50 | 100 => (1, 25),
        _ if rate.drops() => (2, 30),
        _ => (3, 30),
    };
    (kind, rate.count() / own)
}
/// The label of the code at a frame of the session, counted from midnight.
fn labelled(rate: Rate, frame: u64) -> Label {
    let [h, m, s, f] = rate.label(frame);
    [h, m, s, f / kind(rate).1]
}
/// Samples from midnight to this place of the code. None if it counts in another way.
fn placed(rate: Rate, code: &Code, hz: u32) -> Option<f64> {
    let (own, by) = kind(rate);
    let [h, m, s, f] = code.label;
    let frame = rate.frame([h, m, s, f * by]).filter(|_| own == code.kind)?;
    let [from, to] = [frame, frame + u64::from(by)].map(|f| rate.sample_of(f, hz) as f64);
    Some(from + (to - from) * f64::from(code.quarters) / 4.)
}

/// Where the code is, as far as it was heard.
struct Chase {
    at: Instant,
    place: f64,
    /// Any part of it.
    last: Instant,
    /// Places one after the other that belong together.
    good: u32,
    /// It went on somewhere else.
    jumped: bool,
}
impl Chase {
    fn now(&self, at: Instant, hz: u32) -> f64 {
        let hz = f64::from(hz);
        let after = at.saturating_duration_since(self.at).as_secs_f64();
        self.place + after * hz - self.at.saturating_duration_since(at).as_secs_f64() * hz
    }
    fn hear(own: &mut Option<Self>, place: f64, at: Instant, hz: u32) {
        let near = f64::from(hz) / 25.;
        match own {
            Some(chase) if (place - chase.now(at, hz)).abs() < near => {
                // No message comes exactly in time.
                let now = chase.now(at, hz);
                chase.place = now + (place - now) / 4.;
                (chase.at, chase.last) = (at, at);
                chase.good += 1;
            }
            _ => {
                *own = Some(Self {
                    at,
                    place,
                    last: at,
                    good: 1,
                    jumped: true,
                });
            }
        }
    }
}

/// What plays, for the thread that tells others where it is.
#[derive(Clone)]
struct Source {
    ctrl: Arc<Control>,
    code: Timecode,
    hz: u32,
}
#[derive(Default)]
struct Board {
    source: Option<Source>,
    errors: Vec<String>,
}
enum Say {
    /// To those that hear the code.
    Code(Vec<u8>),
    /// To the machines.
    Machine(Vec<u8>),
}
type Message = (Instant, Vec<u8>);
struct Worker {
    heard: Receiver<Message>,
    say: SyncSender<Say>,
    board: Arc<Mutex<Board>>,
    stop: Arc<AtomicBool>,
}
impl Worker {
    fn start(setup: Setup, ctx: egui::Context) -> Result<Self> {
        let (tell, heard) = sync_channel(1024);
        let (say, said) = sync_channel(64);
        let board = Arc::new(Mutex::new(Board::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (theirs, ended) = (board.clone(), stop.clone());
        let thread = std::thread::Builder::new().name("timecode".into());
        thread.spawn(move || run(&setup, &tell, &said, &theirs, &ended, &ctx))?;
        Ok(Self {
            heard,
            say,
            board,
            stop,
        })
    }
    fn board(&self) -> std::sync::MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
/// One port that is opened again and again until it is there.
struct Port<T> {
    open: Option<T>,
    next: Instant,
    error: Option<String>,
}
impl<T> Port<T> {
    fn new() -> Self {
        Self {
            open: None,
            next: Instant::now(),
            error: None,
        }
    }
    fn look(&mut self, wanted: bool, open: impl FnOnce() -> std::result::Result<T, String>) {
        if !wanted || Instant::now() < self.next {
            return;
        }
        self.next = Instant::now() + AGAIN;
        if self.open.is_none() {
            match open() {
                Ok(own) => (self.open, self.error) = (Some(own), None),
                Err(e) => self.error = Some(e),
            }
        }
    }
}
impl Port<Output> {
    fn send(&mut self, message: &[u8]) {
        if let Some(Err(e)) = self.open.as_mut().map(|own| own.send(message)) {
            (self.open, self.error) = (None, Some(e));
        }
    }
}
fn run(
    setup: &Setup,
    tell: &SyncSender<Message>,
    said: &Receiver<Say>,
    board: &Mutex<Board>,
    stop: &AtomicBool,
    ctx: &egui::Context,
) {
    let mut input = Port::<Input>::new();
    let mut code = Port::<Output>::new();
    let mut machines = Port::<Output>::new();
    let mut clock = Generator::default();
    let spoken = Arc::new(AtomicBool::new(false));
    while !stop.load(Relaxed) {
        if Instant::now() >= input.next && !spoken.swap(false, Relaxed) {
            // One that was plugged in again can look unchanged, and says nothing more.
            input.open = None;
        }
        input.look(setup.hears(), || {
            let (tell, ctx, spoken) = (tell.clone(), ctx.clone(), spoken.clone());
            Input::open(&setup.reader, move |at, message| {
                spoken.store(true, Relaxed);
                let ours = matches!(message, [0xf1, _] | [0xf0, 0x7f, ..]) && message.len() < 32;
                if ours && tell.try_send((at, message.to_vec())).is_ok() {
                    ctx.request_repaint();
                }
            })
        });
        code.look(setup.generates && !setup.generator.is_empty(), || {
            Output::open(&setup.generator)
        });
        machines.look(setup.master && !setup.master_port.is_empty(), || {
            Output::open(&setup.master_port)
        });
        let source = {
            let mut board = board.lock().unwrap_or_else(PoisonError::into_inner);
            let errors = [&input.error, &code.error, &machines.error];
            board.errors = errors.into_iter().flatten().cloned().collect();
            board.source.clone()
        };
        let mut rest = Duration::from_millis(10);
        match source.filter(|_| code.open.is_some()) {
            None => clock = Generator::default(),
            Some(own) => {
                let now = Instant::now();
                if let Some(at) = own.ctrl.heard_at(now, own.hz) {
                    let place = own.code.origin(own.hz) as f64 + at;
                    rest = clock.go(now, place, own.code.rate, own.hz, |m| code.send(m));
                }
            }
        }
        match said.recv_timeout(rest) {
            Ok(Say::Code(message)) => code.send(&message),
            Ok(Say::Machine(message)) => machines.send(&message),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}
/// Counts the quarters of the code that belong to what is heard.
#[derive(Default)]
struct Generator {
    /// Where it was, and when.
    last: Option<(Instant, f64)>,
    /// The next quarter, counted from midnight.
    next: u64,
}
impl Generator {
    /// Sends all that is due by now, and returns how long nothing is.
    fn go(
        &mut self,
        now: Instant,
        place: f64,
        rate: Rate,
        hz: u32,
        mut send: impl FnMut(&[u8]),
    ) -> Duration {
        let wait = Duration::from_millis(2);
        if place < 0. {
            return wait;
        }
        // A device tells of a whole block at once, and the code runs evenly.
        let speed = f64::from(hz);
        let even = self.last.map(|(at, old)| {
            let even = old + now.saturating_duration_since(at).as_secs_f64() * speed;
            (even, (place - even).abs() < speed / 25.)
        });
        let at = match even {
            Some((even, true)) => even + (place - even) / 20.,
            _ => place,
        };
        self.last = Some((now, at));
        let (kind, by) = kind(rate);
        let by = u64::from(by);
        let frame = rate.frame_at(at as u64, hz) / by;
        let [from, to] = [frame, frame + 1].map(|f| rate.sample_of(f * by, hz) as f64);
        let part = ((at - from) / (to - from) * 4.).clamp(0., 3.);
        let quarter_now = frame * 4 + part as u64;
        let label = |frame: u64| labelled(rate, frame * by);
        if !matches!(even, Some((_, true))) || quarter_now > self.next + 8 {
            // Whoever hears it goes there first, and then along with it.
            send(&full(label(frame), kind));
            self.next = (quarter_now + 1).next_multiple_of(8);
        }
        while self.next <= quarter_now {
            let first = self.next / 8 * 2;
            send(&quarter(label(first), kind, (self.next % 8) as u8));
            self.next += 1;
        }
        let left = (part.floor() + 1.) / 4. * (to - from) + from - at;
        Duration::from_secs_f64((left / speed).clamp(0.0005, 0.01))
    }
}

/// What others were told last.
#[derive(Clone, Copy, Default, PartialEq)]
struct Told {
    plays: bool,
    records: bool,
    cursor: u64,
}
#[derive(Default)]
pub(super) struct Sync {
    setup: Setup,
    worker: Option<Worker>,
    file: Option<PathBuf>,
    reader: Reader,
    chase: Option<Chase>,
    /// It follows the code.
    pub online: bool,
    /// What plays was started by the code.
    runs: bool,
    /// What happens to the transport right now is done by this, and not by a hand.
    own: bool,
    /// The take that begins right now follows the code, and has nothing ahead of it.
    pub takes: bool,
    /// Milliseconds that playback is ahead of the code.
    drift: f64,
    trouble: String,
    told: Told,
    #[cfg(test)]
    pub fake: Vec<Message>,
}
impl Sync {
    pub fn load(&mut self, ctx: &egui::Context) {
        self.file = surfaces::settings(FILE).ok();
        if let Some(Ok(bytes)) = self.file.as_ref().map(std::fs::read) {
            self.setup = Setup::read(&serde_json::from_slice(&bytes).unwrap_or_default());
        }
        self.connect(ctx);
    }
    /// Uses the ports that are set up now.
    fn connect(&mut self, ctx: &egui::Context) {
        self.worker = None;
        if !self.setup.is_idle() {
            match Worker::start(self.setup.clone(), ctx.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(e) => self.trouble = e.to_string(),
            }
        }
    }
    /// What plays follows the code, so it neither loops nor waits for anything.
    pub fn leads(&self) -> bool {
        self.runs || self.takes
    }
    fn heard(&mut self) -> Vec<Message> {
        let new = self.worker.as_ref();
        let new = new.map(|w| w.heard.try_iter().collect::<Vec<_>>());
        let new = new.unwrap_or_default();
        #[cfg(test)]
        let new = [std::mem::take(&mut self.fake), new].concat();
        new
    }
    fn say(&self, what: Say) {
        if let Some(worker) = &self.worker {
            // One that does not keep up hears the next one.
            let _ = worker.say.try_send(what);
        }
    }
    /// The code has been gone for longer than playback goes on without it.
    fn silent(&self, now: Instant, rate: Rate) -> bool {
        let Some(chase) = &self.chase else {
            return true;
        };
        let (_, by) = kind(rate);
        let frames = match self.setup.freewheel {
            Freewheel::Jam if self.runs => return false,
            Freewheel::Frames(n) if self.runs => f64::from(n.max(4)),
            _ => 2.,
        };
        let each = f64::from(by) / f64::from(rate.count());
        now.saturating_duration_since(chase.last).as_secs_f64() > frames * each
    }
}

impl Studio {
    /// Online or not. Going offline ends what the code has started.
    pub(super) fn turn_online(&mut self) {
        if self.sync.online {
            self.sync.online = false;
            if std::mem::take(&mut self.sync.runs) {
                self.action(Action::Stop);
            }
            return;
        }
        if !self.sync.setup.hears() {
            self.status = "Error · choose an MTC Reader Port in Setup > Peripherals".into();
            return;
        }
        if self.tape.live.is_none() && self.playback.is_some() {
            self.action(Action::Stop);
        }
        (self.sync.chase, self.sync.online) = (None, true);
        self.sync.trouble.clear();
    }
    /// A hand on the transport takes it offline.
    pub(super) fn heed_hand(&mut self, a: &Action) {
        let hand = matches!(
            a,
            Action::Play | Action::Pause | Action::Stop | Action::Home | Action::Record
        );
        // One that moves it elsewhere, too.
        let hand = hand || self.sync.runs && matches!(a, Action::Seek(_));
        if hand && !self.sync.own {
            (self.sync.online, self.sync.runs) = (false, false);
        }
    }
    pub(super) fn sync_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let pressed =
            |held, key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(held, key)));
        if pressed(Modifiers::COMMAND | Modifiers::ALT, Key::Space) {
            // Online recording: the take begins once the code is there.
            if !self.sync.online {
                self.turn_online();
            }
            self.tape.ready = self.sync.online;
            return true;
        }
        let turns = pressed(Modifiers::COMMAND, Key::J) || pressed(Modifiers::ALT, Key::Space);
        if turns {
            self.turn_online();
        }
        turns
    }
    /// Where a place of the code is on the timeline, which can be ahead of its start.
    fn online_place(&self, place: f64) -> Option<f64> {
        let doc = self.doc.as_ref()?;
        let (hz, code) = (doc.sample_rate, doc.timecode);
        let day = f64::from(hz) * 86_400.;
        let frame = code.rate.sample_of(1_000, hz) as f64 / 1_000.;
        let at = place - code.origin(hz) as f64 + f64::from(self.sync.setup.offset) * frame;
        // Past midnight, unless it is nearer to the time before the start.
        Some(if at < 0. && at + day < day / 2. {
            at + day
        } else {
            at
        })
    }
    /// Does this to the transport for the code.
    fn by_code(&mut self, act: impl FnOnce(&mut Self)) {
        self.sync.own = true;
        act(self);
        self.sync.own = false;
    }
    /// Takes in what has arrived and tells others what has changed. `free` is false while a
    /// dialog holds the session.
    pub(super) fn poll_sync(&mut self, ctx: &egui::Context, free: bool) {
        let heard = self.sync.heard();
        let now = Instant::now();
        let clock = self.doc.as_ref().map(|d| (d.timecode, d.sample_rate));
        for (at, message) in heard {
            let (Some(what), Some((code, hz))) = (self.sync.reader.read(&message), clock) else {
                continue;
            };
            match what {
                Heard::Quarter(own) => {
                    if let Some(chase) = &mut self.sync.chase {
                        chase.last = chase.last.max(at);
                    }
                    let Some(own) = own.filter(|_| self.sync.online) else {
                        continue;
                    };
                    match placed(code.rate, &own, hz) {
                        Some(place) => {
                            self.sync.trouble.clear();
                            Chase::hear(&mut self.sync.chase, place, at, hz);
                        }
                        None => {
                            let name = ["24", "25", "29.97 drop", "30"][usize::from(own.kind)];
                            self.sync.trouble =
                                format!("the code counts at {name}, and the session does not");
                        }
                    }
                }
                Heard::Still(own) => {
                    self.sync.chase = None;
                    let idle = self.playback.is_none() && self.tape.live.is_none();
                    let place = placed(code.rate, &own, hz).filter(|_| self.sync.online && idle);
                    if let Some(at) = place.and_then(|p| self.online_place(p)) {
                        self.by_code(|s| s.action(Action::Seek(at.max(0.) as u64)));
                    }
                }
                Heard::Machine(id, what) => {
                    let ours = id == ALL || [ALL, id].contains(&self.sync.setup.remote_id);
                    if self.sync.setup.remote && ours && free {
                        self.do_for_machine(what, code, hz);
                        self.sync.told = self.standing_for_others();
                    }
                }
            }
        }
        if let Some((code, hz)) = clock.filter(|_| self.sync.online) {
            self.chase(now, code.rate, hz, free);
            ctx.request_repaint_after(Duration::from_millis(15));
        }
        self.tell_others();
    }
    fn chase(&mut self, now: Instant, rate: Rate, hz: u32, free: bool) {
        let busy = self.tape.live.is_some() || self.recording.is_some();
        if self.playback.is_none() && !busy {
            self.sync.runs = false;
        }
        let silent = self.sync.silent(now, rate);
        let jumped = self.sync.chase.as_ref().is_some_and(|c| c.jumped);
        if self.sync.runs && (silent || jumped) {
            self.by_code(|s| s.action(Action::Stop));
            self.sync.runs = false;
            return;
        }
        let Some(chase) = &mut self.sync.chase else {
            return;
        };
        let (here, good) = (chase.now(now, hz), chase.good);
        if self.sync.runs {
            let heard = self.playback.as_ref();
            let heard = heard.and_then(|p| p.ctrl.heard_at(now, hz));
            if let Some((heard, place)) = heard.zip(self.online_place(here)) {
                self.sync.drift = (heard - place) / f64::from(hz) * 1_000.;
            }
            return;
        }
        // Two that belong together, or a single wrong one would do.
        if silent || good < 2 || busy || !free || self.playback.is_some() {
            return;
        }
        chase.jumped = false;
        let ahead = if self.tape.ready { SOON } else { AHEAD };
        let place = self.online_place(here + ahead.as_secs_f64() * f64::from(hz));
        let Some(at) = place.filter(|at| *at >= 0.) else {
            return;
        };
        let at = at as u64;
        if !self.tape.ready && at >= self.end {
            return;
        }
        self.quiet_auditions();
        self.cursor = at;
        self.settle_point();
        self.sync.runs = true;
        let done = if self.tape.ready {
            self.sync.takes = true;
            let done = self.record();
            self.sync.takes = false;
            done
        } else {
            self.play_on(stage::Count {
                due: Some(now + ahead),
                ..Default::default()
            })
        };
        if let Err(e) = done {
            (self.sync.online, self.sync.runs) = (false, false);
            self.status = format!("Error · {e}");
        }
    }
    /// What another machine asks for.
    fn do_for_machine(&mut self, what: Machine, code: Timecode, hz: u32) {
        let plays = self.playback.is_some() && !self.paused;
        let records = self.tape.live.is_some();
        match what {
            Machine::Stop if plays || records || self.aside => self.action(Action::Stop),
            Machine::Play | Machine::Deferred if !plays => self.action(Action::Play),
            Machine::Record if !records || self.tape.mode.punches() => {
                self.action(Action::Record);
            }
            Machine::RecordEnd if records && self.tape.mode.punches() => {
                self.action(Action::Record);
            }
            Machine::RecordEnd if records => self.action(Action::Stop),
            Machine::Pause if plays && !records => self.action(Action::Pause),
            Machine::Locate([h, m, s, f]) if !records => {
                let (_, by) = kind(code.rate);
                let frame = code.rate.frame([h, m, s, f * by]);
                let place = frame.map(|f| code.rate.sample_of(f, hz) as f64);
                if let Some(at) = place.and_then(|p| self.online_place(p)) {
                    self.action(Action::Seek(at.max(0.) as u64));
                }
            }
            _ => {}
        }
    }
    fn standing_for_others(&self) -> Told {
        Told {
            plays: self.playback.is_some() && !self.paused,
            records: self.tape.live.is_some(),
            cursor: self.cursor,
        }
    }
    /// Sends what the transport did since the last time.
    fn tell_others(&mut self) {
        let (now, was) = (self.standing_for_others(), self.sync.told);
        let Some(doc) = self.doc.as_ref().filter(|_| self.sync.worker.is_some()) else {
            self.sync.told = now;
            return;
        };
        let (code, hz) = (doc.timecode, doc.sample_rate);
        let (kind, _) = kind(code.rate);
        let label = labelled(code.rate, code.at(now.cursor, hz));
        let Setup {
            generates,
            master,
            master_id: id,
            ..
        } = self.sync.setup;
        if let Some(worker) = &self.sync.worker {
            let own = self.playback.as_ref().filter(|_| generates && now.plays);
            worker.board().source = own.map(|p| Source {
                ctrl: p.ctrl.clone(),
                code,
                hz,
            });
        }
        let machine = |what| self.sync.say(Say::Machine(command(id, what, kind)));
        let moved = now.cursor != was.cursor && !now.plays;
        if generates && (moved || was.plays && !now.plays) {
            self.sync.say(Say::Code(full(label, kind)));
        }
        if master {
            if was.records && !now.records {
                machine(Machine::RecordEnd);
            }
            if was.plays && !now.plays {
                machine(Machine::Stop);
            }
            if moved || now.plays && !was.plays {
                machine(Machine::Locate(label));
            }
            if now.plays && !was.plays {
                machine(Machine::Deferred);
            }
            if now.records && !was.records {
                machine(Machine::Record);
            }
        }
        self.sync.told = now;
    }
    /// What the Online button says.
    pub(super) fn online_words(&self) -> String {
        match (&self.sync.trouble, self.sync.online, self.sync.runs) {
            (_, false, _) => "Online · follow external timecode · Ctrl+J".into(),
            (e, ..) if !e.is_empty() => format!("Online · {e}"),
            (_, _, false) => {
                let worker = self.sync.worker.as_ref();
                let error = worker.and_then(|w| w.board().errors.first().cloned());
                let why = error.unwrap_or_else(|| "waiting for timecode".into());
                format!("Online · {why}")
            }
            _ => format!("Online · drift {:+.1} ms", self.sync.drift),
        }
    }
    pub(super) fn follows_code(&self) -> bool {
        self.sync.runs
    }
    /// The Synchronization page of the Peripherals window.
    pub(super) fn sync_page(&mut self, ui: &mut egui::Ui, names: &Names) {
        let mut own = self.sync.setup.clone();
        egui::Grid::new("sync").num_columns(2).show(ui, |ui| {
            port(ui, "MTC Reader Port", &mut own.reader, &names.inputs);
            ui.end_row();
            port(ui, "MTC Generator Port", &mut own.generator, &names.outputs);
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut own.generates, "Generate MTC while the session plays");
            ui.end_row();
            ui.label("Freewheel");
            ui.horizontal(|ui| {
                ui.radio_value(&mut own.freewheel, Freewheel::None, "None");
                let mut frames = match own.freewheel {
                    Freewheel::Frames(n) => n,
                    _ => 8,
                };
                let on = matches!(own.freewheel, Freewheel::Frames(_));
                let pressed = ui.radio(on, "Frames").clicked();
                let value = egui::DragValue::new(&mut frames).range(4..=40);
                if ui.add_enabled(on, value).changed() || pressed {
                    own.freewheel = Freewheel::Frames(frames);
                }
                ui.radio_value(&mut own.freewheel, Freewheel::Jam, "Jam Sync");
            });
            ui.end_row();
            ui.label("External Timecode Offset");
            ui.add(egui::DragValue::new(&mut own.offset).suffix(" frames"));
            ui.end_row();
        });
        ui.label(self.online_words());
        self.take_setup(ui, own);
    }
    /// The Machine Control page.
    pub(super) fn machine_page(&mut self, ui: &mut egui::Ui, names: &Names) {
        let mut own = self.sync.setup.clone();
        ui.strong("MIDI Machine Control Master");
        ui.checkbox(&mut own.master, "Enable");
        egui::Grid::new("master").num_columns(2).show(ui, |ui| {
            port(ui, "MIDI Out Port", &mut own.master_port, &names.outputs);
            ui.end_row();
            ui.label("ID");
            ui.add(egui::DragValue::new(&mut own.master_id).range(0..=ALL));
        });
        ui.add_space(8.);
        ui.strong("MIDI Machine Control Remote");
        ui.push_id("remote", |ui| {
            ui.checkbox(&mut own.remote, "Enable");
            ui.horizontal(|ui| {
                ui.label("ID");
                ui.add(egui::DragValue::new(&mut own.remote_id).range(0..=ALL));
            });
        });
        ui.label("Commands arrive at the MTC Reader Port. ID 127 stands for all machines.");
        self.take_setup(ui, own);
    }
    fn take_setup(&mut self, ui: &mut egui::Ui, own: Setup) {
        if own != self.sync.setup {
            self.sync.setup = own;
            self.sync.trouble.clear();
            if !self.sync.setup.hears() {
                self.sync.online = false;
            }
            self.sync.connect(ui.ctx());
            let file = self.sync.file.as_ref();
            let saved = file.map(|f| surfaces::keep(f, &self.sync.setup.written()));
            if let Some(Err(e)) = saved {
                self.sync.trouble = format!("This setup will not be remembered: {e}");
            }
        }
        let errors = self.sync.worker.as_ref();
        let errors = errors.map(|w| w.board().errors.clone()).unwrap_or_default();
        let trouble = Some(&self.sync.trouble).filter(|e| !e.is_empty());
        for e in errors.iter().chain(trouble) {
            ui.colored_label(C::LIGHT_RED, e);
        }
    }
}
fn port(ui: &mut egui::Ui, label: &str, picked: &mut String, all: &[String]) {
    ui.label(label);
    let shown = if picked.is_empty() { "None" } else { &**picked }.to_owned();
    egui::ComboBox::from_id_salt(label)
        .width(300.)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.selectable_value(picked, String::new(), "None");
            for name in all {
                ui.selectable_value(picked, name.clone(), name);
            }
        });
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
