//! Timecode from and for others: following MIDI Time Code while the transport is
//! online, sending it while the session plays, and MIDI Machine Control both ways.
//!
//! What arrives waits in a queue that has an end, and is looked at once in a frame of the
//! window. What is sent goes out on a thread of its own. Playback keeps the clock of the
//! audio device, so a code that runs at another speed drifts, which the window tells.
use super::*;
use crate::ltc::{kind, labelled};
use brotools_engine::timecode::{Rate, Timecode};
use brotools_surface::{
    Names,
    timecode::{Code, Heard, Input, Machine, Output, Reader, command, full, quarter},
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
/// The same for a take, which can have to open the devices first.
const SOON: Duration = Duration::from_millis(500);
/// How long a port that is not there or says nothing is left alone.
/// With less than this there is no way to begin in time.
const LEAST: Duration = Duration::from_millis(150);
const AGAIN: Duration = Duration::from_secs(6);
/// All machines.
const ALL: u8 = 127;
/// The longest pre-roll for one.
const MOST: u32 = 900;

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
    /// Channels of the chosen input and output that carry timecode as a sound, counted
    /// from zero. One that is read takes the place of MTC.
    ltc_in: Option<u16>,
    ltc_out: Option<u16>,
    /// The device that this is a channel of. None is the system's default.
    ltc_device: Option<String>,
    generates_ltc: bool,
    generator: String,
    generates: bool,
    freewheel: Freewheel,
    /// Frames that the session is later than the code.
    offset: i32,
    /// Machine Control for others, and what they may ask of this session.
    master: bool,
    master_port: String,
    master_id: u8,
    /// Frames that a machine needs until it runs along.
    preroll: u32,
    remote: bool,
    remote_id: u8,
}
impl Default for Setup {
    fn default() -> Self {
        Self {
            reader: String::new(),
            ltc_in: None,
            ltc_out: None,
            ltc_device: None,
            generates_ltc: false,
            generator: String::new(),
            generates: false,
            freewheel: Freewheel::Frames(8),
            offset: 0,
            master: false,
            master_port: String::new(),
            master_id: ALL,
            preroll: 0,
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
            "ltc_input": self.ltc_in,
            "ltc_output": self.ltc_out,
            "ltc_output_device": self.ltc_device,
            "generate_ltc": self.generates_ltc,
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
            "mmc_preroll": self.preroll,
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
        let channel = |name: &str| {
            let n = file[name].as_u64();
            n.and_then(|n| u16::try_from(n).ok())
        };
        let offset = file["offset"].as_i64().and_then(|n| i32::try_from(n).ok());
        Self {
            reader: text("mtc_reader"),
            ltc_in: channel("ltc_input"),
            // Without its device it would belong to any.
            ltc_out: channel("ltc_output").filter(|_| file.get("ltc_output_device").is_some()),
            ltc_device: file["ltc_output_device"].as_str().map(str::to_owned),
            generates_ltc: on("generate_ltc"),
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
            preroll: file["mmc_preroll"]
                .as_u64()
                .map_or(0, |n| n.min(MOST.into()) as u32),
            remote: on("mmc_remote"),
            remote_id: id("mmc_remote_id"),
        }
    }
    fn is_idle(&self) -> bool {
        !self.hears() && !self.generates && !self.master
    }
}

/// Samples from midnight to this place of the code. None if it counts in another way.
fn placed(rate: Rate, code: &Code, hz: u32) -> Option<f64> {
    let (own, by) = kind(rate);
    let [h, m, s, f] = code.label;
    let frame = rate.frame([h, m, s, f * by]).filter(|_| own == code.kind)?;
    let [from, to] = [frame, frame + u64::from(by)].map(|f| rate.sample_of(f, hz) as f64);
    Some(from + (to - from) * f64::from(code.quarters) / 4.)
}
/// Samples from midnight to midnight, as the code counts.
fn day(rate: Rate, hz: u32) -> f64 {
    rate.sample_of(rate.day(), hz) as f64
}

/// Where the code is, by two places at least that belong together.
struct Chase {
    /// When it was here last. Only whole places count.
    at: Instant,
    place: f64,
    good: u32,
    /// It may go on elsewhere: a place that does not belong to the others.
    other: Option<(Instant, f64)>,
    /// It does.
    jumped: bool,
}
impl Chase {
    fn now(&self, at: Instant, hz: u32) -> f64 {
        ahead((self.at, self.place), at, hz)
    }
    /// One that `tells` the time exactly is as good as all before it together.
    fn hear(own: &mut Option<Self>, place: f64, at: Instant, (rate, hz): (Rate, u32), tells: bool) {
        let day = day(rate, hz);
        let frame = f64::from(hz) * f64::from(kind(rate).1) / f64::from(rate.count());
        // Midnight is not a jump.
        let fit = |from: (Instant, f64)| {
            let wanted = ahead(from, at, hz);
            let place = place + ((wanted - place) / day).round() * day;
            // Linear code goes on by a frame with each that is read. One that says the same
            // again, or less, does not run.
            let most = if tells {
                frame / 2.
            } else {
                f64::from(hz) / 25.
            };
            let near = (place - wanted).abs() < most && (!tells || place > from.1);
            near.then_some((wanted, place))
        };
        let Some(chase) = own else {
            *own = Some(Self {
                at,
                place,
                good: 1,
                other: None,
                jumped: false,
            });
            return;
        };
        if let Some((wanted, place)) = fit((chase.at, chase.place)) {
            // No message comes exactly in time.
            let part = if tells { 1. } else { 4. };
            (chase.at, chase.place) = (at, wanted + (place - wanted) / part);
            (chase.good, chase.other) = (chase.good + 1, None);
        } else if let Some((_, place)) = chase.other.and_then(fit) {
            *chase = Self {
                at,
                place,
                good: 2,
                other: None,
                jumped: true,
            };
        } else {
            chase.other = Some((at, place));
        }
    }
}
fn ahead((from, place): (Instant, f64), at: Instant, hz: u32) -> f64 {
    let on = at.saturating_duration_since(from).as_secs_f64();
    let back = from.saturating_duration_since(at).as_secs_f64();
    place + (on - back) * f64::from(hz)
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
    /// Why nothing reaches the machines.
    machine: Option<String>,
    /// A port is there again after something was lost, so all has to be told anew.
    anew: bool,
    /// It is that of the machines.
    back: bool,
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
    /// Something did not get through.
    lost: bool,
    open: Option<T>,
    next: Instant,
    error: Option<String>,
}
impl<T> Port<T> {
    fn new() -> Self {
        Self {
            lost: false,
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
            (self.open, self.error, self.lost) = (None, Some(e), true);
        }
        // Until it is there, too.
        self.lost |= self.open.is_none();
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
        let (source, anew) = {
            let mut board = board.lock().unwrap_or_else(PoisonError::into_inner);
            let errors = [&input.error, &code.error, &machines.error];
            board.errors = errors.into_iter().flatten().cloned().collect();
            board.machine = machines.error.clone();
            board.back |= machines.open.is_some() && machines.lost;
            for port in [&mut code, &mut machines] {
                board.anew |= port.open.is_some() && std::mem::take(&mut port.lost);
            }
            (board.source.clone(), board.anew)
        };
        if anew {
            ctx.request_repaint();
        }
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

#[derive(Clone, Copy, Default, PartialEq)]
enum Follow {
    /// Until the code is there.
    #[default]
    Waits,
    /// What plays or records was started by the code.
    Runs,
}
/// What others were told last.
#[derive(Clone, Copy, Default, PartialEq)]
struct Told {
    plays: bool,
    records: bool,
    cursor: u64,
}
/// The machine that the transport can drive in place of the session. It never answers, so
/// this is what it was asked for, and its timecode tells the rest.
#[derive(Default)]
pub(super) struct Reel {
    /// The transport drives it.
    on: bool,
    pub rolls: bool,
    pub records: bool,
    /// Record is down for the next Play.
    ready: bool,
    /// It was sent here, and has not played since.
    rests: Option<u64>,
    /// It is to record from here on, and whether the code was seen ahead of that.
    punch: Option<(u64, bool)>,
    /// It was told to end while the session followed it.
    halts: bool,
    /// What has yet to go out, in this order: the end of a recording, a stop, a place,
    /// Play and Record.
    owed: [Option<Machine>; 5],
}
impl Reel {
    /// Record waits for Play, or for a place of the code.
    pub fn waits(&self) -> bool {
        self.ready || self.punch.is_some()
    }
    fn end_record(&mut self) {
        if std::mem::take(&mut self.records) {
            self.owed[0] = Some(Machine::RecordEnd);
        }
        (self.owed[4], self.punch) = (None, None);
    }
    fn halt(&mut self, how: Machine) {
        self.end_record();
        (self.rolls, self.ready, self.rests) = (false, false, None);
        (self.owed[1], self.owed[2], self.owed[3]) = (Some(how), None, None);
    }
    fn record(&mut self) {
        (self.owed[4], self.records) = (Some(Machine::Record), true);
        (self.ready, self.punch) = (false, None);
    }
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
    follow: Follow,
    /// The code stands still here, and the cursor goes there once nothing plays.
    still: Option<f64>,
    /// Playback went on elsewhere, which others have yet to hear.
    pub jumped: bool,
    /// What happens to the transport right now is done by this, and not by a hand.
    own: bool,
    /// The take that begins right now follows the code, and has nothing ahead of it.
    pub takes: bool,
    /// What it covers, if that was selected, and when its first frame is to be heard.
    pub range: Option<std::ops::Range<u64>>,
    pub due: Option<Instant>,
    /// Only the selection was to be recorded, so the code is left after it.
    once: bool,
    /// Its end was reached.
    done: bool,
    /// Where the take begins that was asked for by the code, until it really has begun.
    waits: Option<u64>,
    /// The code went away before that, so it is to be recorded once it is back.
    again: bool,
    /// What comes of the input with timecode, its way and its channel.
    linear: Option<(u64, u16, crate::ltc::Heard)>,
    /// Milliseconds that playback is ahead of the code.
    drift: f64,
    trouble: String,
    told: Told,
    reel: Reel,
    /// So many samples pass before what plays now begins, for the machines to get there.
    lead: u64,
    /// The ends of a recording and of playback that others have yet to hear, whatever has
    /// begun since.
    owed: [bool; 2],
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
        self.reel = Reel {
            on: self.reel.on && self.setup.master,
            ..Default::default()
        };
        if !self.setup.is_idle() {
            match Worker::start(self.setup.clone(), ctx.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(e) => self.trouble = e.to_string(),
            }
        }
    }
    /// The input channel that timecode is read from, while that is wanted.
    pub fn code_input(&self) -> Option<u16> {
        self.setup.ltc_in.filter(|_| self.online)
    }
    /// The output channel that it is to be generated on, and of which device.
    pub fn coded_output(&self) -> Option<(&Option<String>, u16)> {
        let own = self.setup.ltc_out.filter(|_| self.setup.generates_ltc);
        own.map(|n| (&self.setup.ltc_device, n))
    }
    /// The same, if it is one of this device.
    pub fn code_output(&self, device: Option<&String>) -> Option<u16> {
        let own = self.coded_output();
        own.filter(|(d, _)| d.as_ref() == device).map(|(_, n)| n)
    }
    /// Reads from the input that is open now.
    pub fn tap(
        &mut self,
        ear: Option<&mut crate::listen::Ear>,
        hz: Option<u32>,
        ctx: &egui::Context,
    ) {
        let Some(((channel, ear), hz)) = self.code_input().zip(ear).zip(hz) else {
            self.linear = None;
            return;
        };
        let own = (ear.way, channel);
        if self.linear.as_ref().is_some_and(|l| (l.0, l.1) == own) {
            return;
        }
        if !ear.reaches(crate::multitrack::Inputs::Mono(channel)) {
            self.trouble = format!("the input has no channel {}", u32::from(channel) + 1);
            return;
        }
        let ctx = ctx.clone();
        let made = crate::ltc::listen(channel, hz, move || ctx.request_repaint());
        let made = made.and_then(|(tap, heard)| {
            ear.tap(tap)?;
            Ok(heard)
        });
        match made {
            Ok(heard) => self.linear = Some((own.0, own.1, heard)),
            Err(e) => self.trouble = e.to_string(),
        }
    }
    /// What plays follows the code, so it neither loops nor waits for anything.
    pub fn leads(&self) -> bool {
        self.follow == Follow::Runs || self.takes
    }
    fn heard(&mut self) -> Vec<Message> {
        let new = self.worker.as_ref();
        let new = new.map(|w| w.heard.try_iter().collect::<Vec<_>>());
        let new = new.unwrap_or_default();
        #[cfg(test)]
        let new = [std::mem::take(&mut self.fake), new].concat();
        new
    }
    /// Returns whether it is on its way.
    fn say(&self, what: Say) -> bool {
        let worker = self.worker.as_ref();
        worker.is_none_or(|w| w.say.try_send(what).is_ok())
    }
    /// Any hand on the transport takes it offline, also while it waits for the code. What
    /// plays goes on.
    pub fn hand(&mut self) {
        if !self.own {
            self.online = false;
            self.forget();
        }
    }
    /// What the machine was asked for, if the transport drives that.
    pub fn machine(&self) -> Option<&Reel> {
        Some(&self.reel).filter(|r| r.on)
    }
    /// How many samples a machine needs to get along with what begins at `at`.
    pub fn machine_lead(&self, code: Timecode, at: u64, hz: u32) -> u64 {
        if !self.setup.master || self.reel.on {
            return 0;
        }
        let lead = code.rate.sample_of(self.setup.preroll.into(), hz);
        // No code comes before midnight.
        lead.min(code.origin(hz).saturating_add(at))
    }
    /// So much really passes before it.
    pub fn set_lead(&mut self, lead: u64) {
        self.lead = lead;
    }
    /// Nothing that was heard counts any more.
    fn forget(&mut self) {
        (self.once, self.waits, self.again) = (false, None, false);
        (self.chase, self.still) = (None, None);
        (self.follow, self.reader) = (Follow::Waits, Reader::default());
    }
    /// A place of the code, by whichever way it came.
    fn take_in(&mut self, at: Instant, code: &Code, clock: (Rate, u32), tells: bool) {
        match placed(clock.0, code, clock.1) {
            Some(place) => {
                self.trouble.clear();
                Chase::hear(&mut self.chase, place, at, clock, tells);
            }
            None => {
                let name = ["24", "25", "29.97 drop", "30"][usize::from(code.kind & 3)];
                self.trouble = format!("the code counts at {name}, and the session does not");
            }
        }
    }
    /// The code has been gone for longer than playback goes on without it.
    fn silent(&self, now: Instant, rate: Rate) -> bool {
        let runs = self.follow == Follow::Runs;
        // Without end, but not for a machine that was told to stop.
        let jams = runs && !self.reel.halts && self.setup.freewheel == Freewheel::Jam;
        let Some(chase) = &self.chase else {
            return !jams;
        };
        // A place takes two frames to be told, and one may be missed.
        let frames = match self.setup.freewheel {
            Freewheel::Jam if jams => return false,
            Freewheel::Frames(n) if runs => 2. + f64::from(n.max(4)),
            _ => 4.,
        };
        let each = f64::from(kind(rate).1) / f64::from(rate.count());
        now.saturating_duration_since(chase.at).as_secs_f64() > frames * each
    }
}

/// The label of a place of the session, or of one so many samples ahead of it.
fn label_at(code: Timecode, at: u64, lead: u64, hz: u32) -> [u32; 4] {
    let place = code.origin(hz).saturating_add(at).saturating_sub(lead);
    labelled(code.rate, code.rate.frame_at(place, hz))
}
impl Studio {
    /// Whether the transport drives a machine or the session. What plays from here ends.
    fn drive_machine(&mut self, on: bool) {
        if (self.playback.is_some() || self.aside) && !self.follows_code() {
            self.action(Action::Stop);
        }
        self.sync.reel = Reel {
            on: on && self.sync.setup.master,
            ..Default::default()
        };
    }
    /// The choice at the Online button.
    pub(super) fn transport_choice(&mut self, ui: &mut egui::Ui) {
        ui.label("Transport");
        let busy = self.tape.live.is_some() || self.recording.is_some();
        let (on, can) = (self.sync.reel.on, self.sync.setup.master && !busy);
        if skin::radio(ui, !on, "Bro Tools").clicked() && on && !busy {
            self.drive_machine(false);
            ui.close();
        }
        let press = ui.add_enabled(can, skin::Radio::new(on, "MMC"));
        if press.clicked() && !on {
            self.drive_machine(true);
            ui.close();
        }
        press.on_disabled_hover_text(
            "Turn on MIDI Machine Control Master in Setup > Peripherals > Machine Control first",
        );
    }
    /// Sends this to the machine if the transport drives that. What the session plays by
    /// itself still hears it instead. Returns whether it is done.
    pub(super) fn drives_machine(&mut self, a: &Action) -> bool {
        let follows = self.follows_code();
        let session = self.playback.is_some() || self.tape.live.is_some();
        let free = follows || !session && self.recording.is_none();
        let Some(doc) = self.doc.as_ref().filter(|_| free && !self.sync.own) else {
            return false;
        };
        let (code, hz) = (doc.timecode, doc.sample_rate);
        let Sync {
            reel,
            setup,
            online,
            ..
        } = &mut self.sync;
        if !reel.on {
            return false;
        }
        let label = |at: u64, lead: u64| {
            let frame = code.rate.sample_of(1_000, hz) as f64 / 1_000.;
            // The session is later than the code by this.
            let late = (f64::from(setup.offset) * frame) as i64;
            let at = (code.origin(hz) + at).saturating_add_signed(-late);
            let own = Timecode { start: 0, ..code };
            Machine::Locate(label_at(own, at, lead, hz))
        };
        let runs = reel.rolls || follows && !reel.halts;
        let mut to = None;
        match a {
            // It did not do as it was told, so the session ends by itself.
            Action::Stop | Action::Home if follows && reel.halts => return false,
            Action::Record if reel.records => reel.end_record(),
            Action::Record if runs => reel.record(),
            Action::Play | Action::Record if !runs => {
                reel.ready |= matches!(a, Action::Record);
                let from = reel.rests.take();
                // Offline the session has nothing to get along with.
                let need = code.rate.sample_of(setup.preroll.into(), hz);
                let need = if *online { need } else { 0 };
                let from = from.filter(|_| need > 0);
                if let Some(at) = from {
                    reel.owed[2] = Some(label(at, need));
                }
                (reel.owed[3], reel.rolls, reel.halts) = (Some(Machine::Deferred), true, false);
                match from {
                    Some(at) if reel.ready => (reel.punch, reel.ready) = (Some((at, false)), false),
                    _ if reel.ready => reel.record(),
                    _ => {}
                }
            }
            Action::Pause if !runs => {}
            Action::Pause => {
                reel.halt(Machine::Pause);
                reel.halts = follows;
            }
            Action::Play | Action::Stop | Action::Home => {
                reel.halt(Machine::Stop);
                reel.halts = follows;
                to = matches!(a, Action::Home).then_some(0);
            }
            Action::Seek(at) => to = Some(*at),
            _ => return false,
        }
        if let Some(at) = to {
            reel.end_record();
            // What is sent to a place stops there, so it is told to go on.
            reel.owed[2] = Some(label(at, 0));
            let goes_on = runs && matches!(a, Action::Seek(_));
            reel.owed[3] = goes_on.then_some(Machine::Deferred);
            reel.rests = (!goes_on).then_some(at);
            if !session {
                self.by_code(|s| s.action(Action::Seek(at)));
            }
        }
        self.tell_machine();
        true
    }
    /// The Record button while the transport drives a machine.
    pub(super) fn machine_record(&mut self) -> bool {
        let runs = self.follows_code() || self.sync.reel.rolls;
        let reel = &mut self.sync.reel;
        if !reel.on {
            return false;
        }
        if reel.punch.take().is_some() {
            return true;
        } else if runs || reel.records {
            return self.drives_machine(&Action::Record);
        }
        reel.ready ^= true;
        true
    }
    /// Sends what it is asked for, as far as there is room.
    fn tell_machine(&mut self) -> bool {
        let Some(doc) = self.doc.as_ref().filter(|_| self.sync.reel.on) else {
            return true;
        };
        let (kind, _) = kind(doc.timecode.rate);
        let id = self.sync.setup.master_id;
        let missing = match &self.sync.worker {
            _ if self.sync.setup.master_port.is_empty() => {
                Some("choose a MIDI Out Port in Setup > Peripherals > Machine Control".into())
            }
            Some(worker) => worker.board().machine.clone(),
            None => None,
        };
        if let Some(e) = missing.filter(|_| self.sync.reel.owed != [None; 5]) {
            // Nothing of this comes later, when nobody expects it.
            self.sync.reel = Reel {
                on: true,
                ..Default::default()
            };
            self.status = format!("Error · {e}");
            return true;
        }
        for n in 0..self.sync.reel.owed.len() {
            let Some(what) = self.sync.reel.owed[n] else {
                continue;
            };
            if !self.sync.say(Say::Machine(command(id, what, kind))) {
                return false;
            }
            self.sync.reel.owed[n] = None;
        }
        true
    }
    /// Has it record once its code comes to the place.
    fn punch_machine(&mut self, now: Instant, hz: u32) {
        let chase = self.sync.chase.as_ref();
        let chase = chase.filter(|c| c.good >= 2 && !c.jumped);
        let here = chase.and_then(|c| self.online_place(c.now(now, hz)));
        let Some((here, (at, seen))) = here.zip(self.sync.reel.punch) else {
            return;
        };
        let left = at as f64 - here;
        if left > 0. {
            self.sync.reel.punch = Some((at, true));
        } else if seen && left > f64::from(hz) / -4. {
            self.sync.reel.record();
        } else if seen {
            self.sync.reel.punch = None;
            self.status = "Error · the machine went past the place where it was to record".into();
        }
    }
    /// Online or not. Going offline ends what the code has started.
    pub(super) fn turn_online(&mut self) {
        let was = self.sync.online;
        if !was && !self.sync.setup.hears() && self.sync.setup.ltc_in.is_none() {
            self.status =
                "Error · choose an MTC Reader Port or an LTC Input in Setup > Peripherals".into();
            return;
        }
        if was && self.sync.follow == Follow::Runs
            || !was && self.tape.live.is_none() && self.playback.is_some()
        {
            self.by_code(|s| s.action(Action::Stop));
        }
        self.sync.forget();
        self.sync.online = !was;
        self.sync.trouble.clear();
    }
    pub(super) fn heed_hand(&mut self, a: &Action) {
        if matches!(
            a,
            Action::Play
                | Action::Pause
                | Action::Stop
                | Action::Home
                | Action::Record
                | Action::Cancel
                | Action::Seek(_)
                | Action::Place(_)
        ) {
            self.sync.hand();
        }
    }
    pub(super) fn sync_keys(&mut self, ctx: &egui::Context) -> bool {
        let key = ctx.input_mut(live::online_key);
        if let Some(records) = key {
            self.go_online(records);
        }
        key.is_some()
    }
    /// The keys for that, in whichever window.
    pub(super) fn go_online(&mut self, records: bool) {
        if !records || !self.sync.online {
            self.turn_online();
        }
        if records {
            // The take begins once the code is there.
            self.tape.ready = self.sync.online;
        }
    }
    /// Where a place of the code is on the timeline, which can be ahead of its start.
    fn online_place(&self, place: f64) -> Option<f64> {
        let doc = self.doc.as_ref()?;
        let (hz, code) = (doc.sample_rate, doc.timecode);
        let day = day(code.rate, hz);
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
        let linear = self.sync.linear.as_ref();
        let linear = linear.map(|l| l.2.words.try_iter().collect::<Vec<_>>());
        for (at, own) in linear.unwrap_or_default() {
            let Some(own) = own else {
                // What runs goes on for as long as it may, and all else begins anew.
                match &mut self.sync.chase {
                    Some(chase) if self.sync.follow == Follow::Runs => chase.other = None,
                    chase => *chase = None,
                }
                continue;
            };
            if let Some((code, hz)) = clock.filter(|_| self.sync.online) {
                self.sync.take_in(at, &own, (code.rate, hz), true);
            }
        }
        for (at, message) in heard {
            let (Some(what), Some((code, hz))) = (self.sync.reader.read(&message), clock) else {
                continue;
            };
            match what {
                Heard::Quarter(own) => {
                    let mtc = self.sync.online && self.sync.setup.ltc_in.is_none();
                    if let Some(own) = own.filter(|_| mtc) {
                        self.sync.take_in(at, &own, (code.rate, hz), false);
                    }
                }
                Heard::Still(own) if self.sync.online && self.sync.setup.ltc_in.is_none() => {
                    if let Some(place) = placed(code.rate, &own, hz) {
                        (self.sync.chase, self.sync.still) = (None, Some(place));
                        if self.sync.follow == Follow::Runs {
                            self.stop_by_code();
                        }
                    }
                }
                Heard::Still(_) => {}
                Heard::Machine(id, what) => {
                    let ours = id == ALL || [ALL, id].contains(&self.sync.setup.remote_id);
                    // An end always counts, and nothing else while a dialog is open.
                    let ends = matches!(what, Machine::Stop | Machine::RecordEnd);
                    // One that is driven from here has no say.
                    let remote = self.sync.setup.remote && !self.sync.reel.on;
                    if remote && ours && (free || ends) {
                        self.do_for_machine(what, code, hz);
                        self.sync.told = self.standing_for_others();
                        (self.sync.jumped, self.sync.owed) = (false, [false; 2]);
                    }
                }
            }
        }
        if let Some((code, hz)) = clock.filter(|_| self.sync.online) {
            self.chase(now, code.rate, hz, free);
            self.punch_machine(now, hz);
            ctx.request_repaint_after(Duration::from_millis(15));
        } else {
            // It was to record by the code.
            self.sync.reel.punch = None;
        }
        // Once it has stopped, the next one is a new one.
        self.sync.reel.halts &= self.follows_code();
        if !self.tell_machine() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        self.tell_others(ctx);
    }
    fn stop_by_code(&mut self) {
        self.sync.again = self.sync.waits.is_some();
        self.by_code(|s| s.action(Action::Stop));
        self.sync.follow = Follow::Waits;
    }
    fn chase(&mut self, now: Instant, rate: Rate, hz: u32, free: bool) {
        let busy = self.tape.live.is_some() || self.recording.is_some();
        let idle = self.playback.is_none() && !busy;
        if idle {
            self.sync.follow = Follow::Waits;
            let end = self.sync.range.as_ref().map(|r| r.end);
            let done = self.sync.done || end.is_some_and(|end| self.cursor >= end);
            if std::mem::take(&mut self.sync.once) && done {
                // The selection is recorded.
                self.sync.online = false;
                return self.sync.forget();
            }
            let at = self.sync.waits.take();
            if let Some(at) = at.filter(|_| std::mem::take(&mut self.sync.again)) {
                if self.preferences.insertion {
                    self.set_out_from(at);
                }
                self.tape.ready = true;
            }
        } else if let Some(live) = &self.tape.live {
            let end = self.sync.range.as_ref().map(|r| r.end);
            self.sync.done |= end.is_some_and(|end| live.at >= end);
            if live.begun {
                self.sync.waits = None;
            }
        }
        let runs = self.sync.follow == Follow::Runs;
        if self.sync.silent(now, rate) {
            // What is left of the old place must not start anything later.
            self.sync.chase = None;
            if runs {
                self.sync.reader = Reader::default();
                (self.sync.reel.rolls, self.sync.reel.records) = (false, false);
                self.stop_by_code();
            }
        }
        if let Some(chase) = self.sync.chase.as_mut().filter(|c| c.jumped) {
            chase.jumped = false;
            if runs {
                // It starts again from the new place.
                return self.stop_by_code();
            }
        }
        let Some(chase) = self.sync.chase.as_ref().filter(|c| c.good >= 2) else {
            // An insertion that is to be recorded at stays where it is.
            let goes = idle && free && !(self.tape.ready && self.preferences.insertion);
            if let Some(place) = self.sync.still.filter(|_| goes)
                && let Some(at) = self.online_place(place)
            {
                self.sync.still = None;
                self.by_code(|s| s.action(Action::Seek(at.max(0.) as u64)));
            }
            return;
        };
        let here = chase.now(now, hz);
        self.sync.still = None;
        if runs {
            let heard = self.playback.as_ref();
            let heard = heard.and_then(|p| p.ctrl.heard_at(now, hz));
            if let Some((heard, place)) = heard.zip(self.online_place(here)) {
                self.sync.drift = (heard - place) / f64::from(hz) * 1_000.;
            }
            let clock = self.playback.as_ref().and_then(|p| p.clock());
            if let Some(late) = clock.map(|c| c.before()).filter(|n| *n < 0) {
                let late = -late as f64 / f64::from(hz) * 1_000.;
                self.sync.trouble = format!("the take began {late:.0} ms late");
            }
            return;
        }
        if !idle || !free {
            return;
        }
        let Some(here) = self.online_place(here) else {
            return;
        };
        let speed = f64::from(hz);
        let away = |at: u64| (at as f64 - here) / speed;
        let insertion = self.tape.ready && self.preferences.insertion;
        self.sync.range = None;
        let at = if insertion {
            // It waits until the code comes there.
            let range = self.time_range().filter(|_| !self.tape.mode.punches());
            let at = range.as_ref().map_or(self.cursor, |r| r.start);
            self.sync.range = range;
            if away(at) < LEAST.as_secs_f64() {
                self.sync.trouble = "the code is past the insertion".into();
                return;
            }
            at
        } else {
            let ahead = if self.tape.ready { SOON } else { AHEAD };
            let at = (here + ahead.as_secs_f64() * speed).ceil();
            if at < 0. {
                return;
            }
            at as u64
        };
        let left = away(at);
        if insertion && left > SOON.as_secs_f64() {
            return;
        }
        if !self.tape.ready && at >= self.end {
            return;
        }
        // Exactly when the code is there, whenever the window has looked.
        let due = Some(now + Duration::from_secs_f64(left.max(0.)));
        self.quiet_auditions();
        self.set_out_from(at);
        self.settle_point();
        self.sync.lead = 0;
        self.sync.follow = Follow::Runs;
        let done = if self.tape.ready {
            (self.sync.takes, self.sync.due) = (true, due);
            (self.sync.once, self.sync.done) = (self.sync.range.is_some(), false);
            // The code has begun it, and no note has to.
            let done = self.begin_recording(true, None);
            (self.sync.takes, self.sync.due) = (false, None);
            (self.sync.waits, self.sync.again) = (Some(at), false);
            done
        } else {
            self.play_on(stage::Count {
                due,
                ..Default::default()
            })
        };
        if let Err(e) = done {
            self.sync.online = false;
            self.sync.forget();
            self.tape.ready = false;
            self.status = format!("Error · {e}");
        }
    }
    /// What another machine asks for.
    fn do_for_machine(&mut self, what: Machine, code: Timecode, hz: u32) {
        let plays = self.playback.is_some() && !self.paused;
        let records = self.tape.live.is_some();
        // For punches these say how the button is to be.
        let button = |down| {
            let live = self.tape.live.as_ref();
            live.is_some_and(|l| l.standing()[1] && l.button() != down)
        };
        let punches = self.tape.live.as_ref().is_some_and(live::Live::punches);
        match what {
            Machine::Record if punches && button(true) => self.action(Action::Record),
            Machine::RecordEnd if punches && button(false) => self.action(Action::Record),
            Machine::Record | Machine::RecordEnd if punches => {}
            Machine::Stop => {
                self.sync.hand();
                self.quiet_auditions();
                self.action(Action::Stop);
                self.tape.ready = false;
                if let Err(e) = self.finish_take() {
                    self.status = format!("Error · {e}");
                }
            }
            Machine::Play | Machine::Deferred if !plays => self.action(Action::Play),
            Machine::Record if !records => self.action(Action::Record),
            Machine::RecordEnd if records => self.action(Action::Stop),
            Machine::Pause if plays && !records => self.action(Action::Pause),
            Machine::Locate([h, m, s, f]) if !records => {
                let own = Code {
                    label: [h, m, s, f],
                    kind: kind(code.rate).0,
                    quarters: 0,
                    still: true,
                };
                let place = placed(code.rate, &own, hz);
                if let Some(at) = place.and_then(|p| self.online_place(p)) {
                    self.action(Action::Seek(at.max(0.) as u64));
                }
            }
            _ => {}
        }
    }
    fn standing_for_others(&self) -> Told {
        let plays = self.playback.is_some() && !self.paused;
        let live = self.tape.live.as_ref().map(live::Live::standing);
        Told {
            plays: plays && live.is_none_or(|l| l[1]),
            records: live.is_some_and(|l| l[0]),
            cursor: self.cursor,
        }
    }
    /// Sends what the transport did since the last time. What finds no room is still owed,
    /// and goes out by how things stand then.
    fn tell_others(&mut self, ctx: &egui::Context) {
        let now = self.standing_for_others();
        let Some((worker, doc)) = self.sync.worker.as_ref().zip(self.doc.as_ref()) else {
            (self.sync.told, self.sync.jumped, self.sync.owed) = (now, false, [false; 2]);
            return;
        };
        let (code, hz) = (doc.timecode, doc.sample_rate);
        let (kind, _) = kind(code.rate);
        let lead = self.sync.machine_lead(code, now.cursor, hz);
        let [label, ahead] = [0, lead].map(|lead| label_at(code, now.cursor, lead, hz));
        let Setup {
            generates,
            master,
            master_id: id,
            ..
        } = self.sync.setup;
        let (anew, back) = {
            let mut board = worker.board();
            let own = self.playback.as_ref().filter(|_| generates && now.plays);
            board.source = own.map(|p| Source {
                ctrl: p.ctrl.clone(),
                code,
                hz,
            });
            (
                std::mem::take(&mut board.anew),
                std::mem::take(&mut board.back),
            )
        };
        if back {
            // What did not get through is not made up for.
            self.sync.reel = Reel {
                on: self.sync.reel.on,
                ..Default::default()
            };
        }
        if anew {
            self.sync.told = Told {
                plays: !now.plays,
                records: !now.records,
                cursor: self.sync.told.cursor,
            };
            self.sync.jumped = true;
        }
        let leads = master && !self.sync.reel.on;
        // At rest it waits so far ahead, and begins with the time that passes.
        let mut lead = self.sync.lead;
        let starts = label_at(code, now.cursor, lead, hz);
        let machine = |what| !leads || self.sync.say(Say::Machine(command(id, what, kind)));
        let mut told = self.sync.told;
        let mut jumped = self.sync.jumped;
        let mut owed = self.sync.owed;
        owed[0] |= told.records && !now.records;
        owed[1] |= told.plays && !now.plays;
        let mut tell = || {
            if owed[0] {
                machine(Machine::RecordEnd).then_some(())?;
                (told.records, owed[0]) = (false, false);
            }
            if owed[1] {
                machine(Machine::Stop).then_some(())?;
                // The place where it rests is told in any case.
                (told.plays, owed[1], jumped) = (false, false, true);
            }
            if jumped || !told.plays && (now.plays || now.cursor != told.cursor) {
                // Running code goes there by itself.
                let still = generates && !now.plays;
                (!still || self.sync.say(Say::Code(full(label, kind)))).then_some(())?;
                let place = match (now.plays, told.plays) {
                    (false, _) => ahead,
                    (_, false) => starts,
                    _ => label,
                };
                machine(Machine::Locate(place)).then_some(())?;
                (told.cursor, jumped) = (now.cursor, false);
                // There it stops, whatever it did before.
                told.plays = false;
            }
            if now.plays && !told.plays {
                machine(Machine::Deferred).then_some(())?;
                (told.plays, lead) = (true, 0);
            }
            if now.records && !told.records {
                machine(Machine::Record).then_some(())?;
                told.records = true;
            }
            Some(())
        };
        if tell().is_none() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        (self.sync.told, self.sync.jumped, self.sync.owed) = (told, jumped, owed);
        self.sync.lead = lead;
    }
    /// What the Online button says.
    pub(super) fn online_words(&self) -> String {
        match (&self.sync.trouble, self.sync.online, self.follows_code()) {
            (_, false, _) => {
                "Online · follow external timecode · Ctrl+J · right-click for the Transport Master"
                    .into()
            }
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
        self.sync.follow == Follow::Runs
    }
    /// The Synchronization page of the Peripherals window.
    pub(super) fn sync_page(&mut self, ui: &mut egui::Ui, names: &Names) {
        if !self.io.scanned && self.playback.is_none() {
            // It tells how many channels there are.
            self.io.scan();
        }
        let mut own = self.sync.setup.clone();
        egui::Grid::new("sync").num_columns(2).show(ui, |ui| {
            port(ui, "MTC Reader Port", &mut own.reader, &names.inputs);
            ui.end_row();
            port(ui, "MTC Generator Port", &mut own.generator, &names.outputs);
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut own.generates, "Generate MTC while the session plays");
            ui.end_row();
            channel(ui, "LTC Input", &mut own.ltc_in, self.io.channels(true));
            ui.end_row();
            let old = own.ltc_out;
            channel(ui, "LTC Output", &mut own.ltc_out, self.io.channels(false));
            if own.ltc_out != old {
                own.ltc_device = self.io.output.clone();
            }
            ui.end_row();
            ui.label("");
            ui.checkbox(
                &mut own.generates_ltc,
                "Generate LTC while the session plays",
            );
            ui.end_row();
            ui.label("Freewheel");
            ui.horizontal(|ui| {
                skin::radio_value(ui, &mut own.freewheel, Freewheel::None, "None");
                let mut frames = match own.freewheel {
                    Freewheel::Frames(n) => n,
                    _ => 8,
                };
                let on = matches!(own.freewheel, Freewheel::Frames(_));
                let pressed = skin::radio(ui, on, "Frames").clicked();
                let value = egui::DragValue::new(&mut frames).range(4..=40);
                if ui.add_enabled(on, value).changed() || pressed {
                    own.freewheel = Freewheel::Frames(frames);
                }
                skin::radio_value(ui, &mut own.freewheel, Freewheel::Jam, "Jam Sync");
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
            ui.end_row();
            ui.label("Preroll");
            let value = egui::DragValue::new(&mut own.preroll).range(0..=MOST);
            ui.add(value.suffix(" frames"))
                .on_hover_text("The time that the machine needs until it runs along");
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
            let was = &self.sync.setup;
            let moved = own.reader != was.reader || own.ltc_in != was.ltc_in;
            if moved && self.sync.online {
                self.turn_online();
            }
            self.sync.setup = own;
            self.sync.trouble.clear();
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
/// One channel of the audio interface, of so many that it has.
fn channel(ui: &mut egui::Ui, label: &str, picked: &mut Option<u16>, count: u16) {
    ui.label(label);
    let name = |n: Option<u16>| n.map_or("None".into(), |n| format!("{}", u32::from(n) + 1));
    egui::ComboBox::from_id_salt(label)
        .width(300.)
        .selected_text(name(*picked))
        .show_ui(ui, |ui| {
            for n in std::iter::once(None).chain((0..count).map(Some)) {
                ui.selectable_value(picked, n, name(n));
            }
        });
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
