//! Starts helpers, watches them, and starts them again.
use super::{
    Result,
    far::{Back, Far, ROOM},
    helper::LAST,
    link::{self, Stream},
    settings::{FAREWELL, Requests, Settings, lock, note},
    wire::{Answer, Ask, BLOCK, Block, Inbox, Knob, Saved, VERSION, greeted},
};
use brotools_engine::plugins::{
    Foreign, Host, Hosted, Insert, Outside, State as PluginState, Values,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    fs::File,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// How long a helper may take to be ready, with all that is written to it and read.
const READY: Duration = Duration::from_secs(10);
/// How long one may owe a block, or leave a message lie, before it counts as hung.
const HUNG: Duration = Duration::from_secs(2);
/// How long the system may take to let go of one that was killed.
const LEAVE: Duration = Duration::from_secs(2);
/// How long the next to play waits for the state of the last. It plays meanwhile.
const HAND: Duration = Duration::from_secs(3);
/// One that fails more often than this within that time stays off.
const TRIES: usize = 3;
const WITHIN: Duration = Duration::from_secs(60);
/// How often the threads look for work. They are not woken, as the callback
/// would have to call the system for that.
const LOOK: Duration = Duration::from_micros(500);
const TICK: Duration = Duration::from_millis(2);
/// The most edits that go ahead of one block.
const EDITS: usize = 1024;
/// One that waits is replaced once the controls rest for this long.
const REST: Duration = Duration::from_millis(300);
/// Blocks a plug-in has to be back in, one of which it takes to fill it.
pub const LEAD: usize = 12;

/// How a helper is started.
#[derive(Clone, Debug)]
pub struct Helper {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    /// Where all goes that is printed in there. Else nobody hears it.
    pub log: Option<PathBuf>,
    /// It calls back over the network of this computer, as it has to on Windows.
    pub net: bool,
}
impl Helper {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: vec![],
            env: vec![],
            log: None,
            net: cfg!(not(unix)),
        }
    }
    /// Without a way to it yet. It has no console of its own.
    pub(crate) fn command(&self) -> Result<Command> {
        let mut command = Command::new(&self.program);
        command.args(&self.args).envs(self.env.iter().cloned());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(log) = &self.log {
            let log = File::options().append(true).create(true).open(log)?;
            command.stdout(log.try_clone()?).stderr(log);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        Ok(command)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Running,
    /// It ended by itself or made no sense, and is started again.
    Crashed,
    /// It did not answer, was ended, and is started again.
    Hung,
    /// It failed too often, or cannot be started. It stays off until asked for.
    Off,
    /// It wants another delay, for which it has to be opened again.
    Changed,
}
/// What a plug-in is up to in one place that plays it. Anyone may read it at any time.
#[derive(Debug, Default)]
pub struct Status {
    state: AtomicU8,
    pub(crate) missed: AtomicU64,
    restarts: AtomicU32,
    /// The block that the callback fills.
    pub(crate) now: AtomicU64,
    /// Nobody plays it any more.
    pub(crate) gone: AtomicBool,
    again: AtomicBool,
    /// See `Settings::join`.
    place: u64,
    pub(crate) requests: Requests,
    why: Mutex<Option<String>>,
}
impl Status {
    pub fn state(&self) -> State {
        let all = [State::Running, State::Crashed, State::Hung, State::Off];
        let state = all.get(usize::from(self.state.load(Relaxed)));
        state.copied().unwrap_or(State::Changed)
    }
    fn set(&self, state: State) {
        self.state.store(state as u8, Relaxed);
    }
    /// Blocks in whose place the unprocessed signal was heard.
    pub fn missed(&self) -> u64 {
        self.missed.load(Relaxed)
    }
    pub fn restarts(&self) -> u32 {
        self.restarts.load(Relaxed)
    }
    /// Starts one that is off once more.
    pub fn retry(&self) {
        self.again.store(true, Relaxed);
    }
    fn fail(&self, why: impl ToString) {
        *lock(&self.why) = Some(why.to_string());
    }
    /// What is wrong, or was.
    pub fn told(&self) -> Option<String> {
        let missed = self.missed();
        let why = match self.state() {
            State::Running if missed == 0 => return None,
            State::Running => "The plug-in was late",
            State::Crashed => "The plug-in crashed and is started again",
            State::Hung => "The plug-in did not answer and is started again",
            State::Off => "The plug-in is off, as it failed too often",
            State::Changed => "The plug-in changed its delay and is opened again",
        };
        let frames = missed.saturating_mul(BLOCK as u64);
        let last = lock(&self.why).clone();
        let last = last.filter(|_| self.state() != State::Running);
        let last = last.map_or(String::new(), |why| format!(" ({why})"));
        Some(format!(
            "{why}{last} · {frames} frames were heard without it"
        ))
    }
}

/// The threads' ends of the rings.
struct Ends {
    to: Consumer<Block>,
    from: Producer<Back>,
}
impl Ends {
    /// Drops what cannot be back in time any more, and nothing else.
    fn catch_up(&mut self, now: u64) {
        while let Ok(block) = self.to.peek()
            && block.number.saturating_add(LEAD as u64) <= now
        {
            let _ = self.to.pop();
        }
    }
}
/// A block that a helper was sent.
struct Sent {
    number: u64,
    turn: u32,
    /// See `Back`.
    from: u64,
    at: Instant,
}
/// What a helper has not answered yet, in order, and what is being written to it. The
/// callback never sees it.
#[derive(Default)]
pub(crate) struct Owed {
    blocks: Mutex<VecDeque<Sent>>,
    writing: Mutex<Option<Instant>>,
}
impl Owed {
    /// Notes one that is sent next, unless too many are on their way.
    fn add(&self, sent: Sent) -> bool {
        let mut all = lock(&self.blocks);
        let room = all.len() < ROOM;
        if room {
            all.push_back(sent);
        }
        room
    }
    /// The next answer, if it is to what was asked first.
    fn settle(&self, block: Block) -> Option<Back> {
        let sent = lock(&self.blocks).pop_front()?;
        let fits = (sent.number, sent.turn) == (block.number, block.turn);
        fits.then_some(Back {
            block,
            from: sent.from,
        })
    }
    /// Whatever is written goes through here, so that somebody sees if it is stuck.
    fn write(&self, ask: &Ask, to: &mut Stream) -> Result<()> {
        *lock(&self.writing) = Some(Instant::now());
        let done = ask.write(to);
        *lock(&self.writing) = None;
        done
    }
    fn is_empty(&self) -> bool {
        lock(&self.blocks).is_empty()
    }
    /// How long the oldest has been waited for.
    fn age(&self) -> Duration {
        let block = lock(&self.blocks).front().map(|s| s.at);
        let write = *lock(&self.writing);
        let ages = [block, write].into_iter().flatten();
        ages.map(|t| t.elapsed()).max().unwrap_or_default()
    }
}
/// A helper process and the way to it. Nothing that reads or writes there outlives it.
pub(crate) struct Line {
    child: Mutex<Child>,
    stream: Stream,
}
impl Line {
    pub fn new(child: Child, stream: Stream) -> Arc<Self> {
        Arc::new(Self {
            child: Mutex::new(child),
            stream,
        })
    }
    pub fn stream(&self) -> Result<Stream> {
        self.stream.try_clone()
    }
    fn runs(&self) -> bool {
        matches!(lock(&self.child).try_wait(), Ok(None))
    }
    /// Ends it at once, with all that waits for it.
    pub fn cut(&self) {
        self.stream.cut();
        let _ = lock(&self.child).kill();
    }
}
impl Drop for Line {
    fn drop(&mut self) {
        // It ends by itself once nobody asks any more, but not if it hangs.
        self.stream.cut();
        let child = lock(&self.child);
        let mut child = child;
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(300) {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(TICK);
        }
        link::end(&mut child, LEAVE);
    }
}
type Reader = JoinHandle<Option<Producer<Back>>>;
/// Who hears the answers of a helper.
pub(crate) enum Ear {
    /// The callback, by way of its ring.
    Ring(Producer<Back>, Arc<Heard>),
    /// Somebody who waits for each. It ends with the helper.
    Straight(SyncSender<Answer>),
}
/// What the reader of a helper has for others.
pub(crate) struct Heard {
    owed: Owed,
    settings: Arc<Settings>,
    status: Arc<Status>,
    /// Another delay was told.
    changed: AtomicBool,
    /// It has said all that it will.
    done: AtomicBool,
    /// It began with the state that counts, so what it says of that does as well.
    counts: AtomicBool,
}
/// A helper that is ready.
pub(crate) struct Ready {
    pub(crate) line: Arc<Line>,
    pub(crate) latency: u32,
    pub(crate) tail: u32,
    pub(crate) omitted: u32,
    pub(crate) knobs: Vec<Knob>,
    /// Its first state, if that was asked for.
    pub(crate) saved: Option<Saved>,
    /// The last edit and the version of the state that it has.
    edit: u64,
    version: u64,
    /// Lets the reader go on to the audio.
    pub(crate) play: SyncSender<Ear>,
    reader: Option<Reader>,
}
/// Starts a helper with what the settings have. `first` asks for its state too, as
/// nobody knows it yet. All of it has one deadline, and `stop` can end it earlier.
pub(crate) fn start(
    helper: &Helper,
    id: &str,
    rate: u32,
    settings: &Settings,
    first: bool,
    stop: &dyn Fn() -> Result<()>,
) -> Result<Ready> {
    let until = Instant::now() + READY;
    let own = settings.start();
    Ask::check(id, own.state.as_deref(), own.values.len())?;
    let late = || match Instant::now() < until {
        true => stop(),
        false => Err("the plug-in does not open in time".into()),
    };
    let (child, stream) = link::begin(helper, &[], &late)?;
    let line = Line::new(child, stream);
    let (say, said) = sync_channel(2);
    let (play, begin) = sync_channel(1);
    let mut answer = line.stream.try_clone()?;
    let read = move || {
        let mut inbox = Inbox::default();
        let ready = greeted(&mut answer).and_then(|()| inbox.read(&mut answer));
        let more = first && matches!(ready, Ok(Answer::Ready { .. }));
        say.send(ready).ok()?;
        if more {
            say.send(inbox.read(&mut answer)).ok()?;
        }
        match begin.recv().ok()? {
            Ear::Ring(from, heard) => Some(hear(&mut answer, &mut inbox, from, &heard)),
            Ear::Straight(to) => {
                while let Ok(next) = inbox.read(&mut answer) {
                    if to.send(next).is_err() {
                        break;
                    }
                }
                None
            }
        }
    };
    let reader = thread::Builder::new().name("plug-in answers".into());
    let reader = reader.spawn(read)?;
    let open = Ask::Open {
        version: VERSION,
        rate,
        id: id.into(),
        state: own.state,
        values: own.values,
    };
    // It can be more than the way holds, and a helper may never read it. What is cut
    // ends this thread too.
    let mut ask = line.stream.try_clone()?;
    let asker = thread::Builder::new().name("plug-in opens".into());
    asker.spawn(move || {
        let _ = open.write(&mut ask);
        if first {
            let _ = Ask::Save(1).write(&mut ask);
        }
    })?;
    let next = || -> Result<Answer> {
        loop {
            match said.recv_timeout(Duration::from_millis(20)) {
                Ok(answer) => return answer.map_err(|e| format!("the plug-in failed: {e}").into()),
                Err(RecvTimeoutError::Disconnected) => return Err("the plug-in failed".into()),
                Err(RecvTimeoutError::Timeout) => late()?,
            }
        }
    };
    let made = (|| {
        let (latency, tail, omitted, knobs) = match next()? {
            Answer::Ready {
                version,
                latency,
                tail,
                omitted,
                knobs,
            } if version == VERSION => (latency, tail, omitted, knobs),
            Answer::Ready { version, .. } => {
                return Err(format!("the helper speaks version {version}, not {VERSION}").into());
            }
            Answer::Refused(why) => return Err(why.into()),
            _ => return Err("the helper answers what nobody asked".into()),
        };
        let saved = match first.then(next).transpose()? {
            None => None,
            Some(Answer::Saved(_, saved)) => Some(saved),
            Some(_) => return Err("the helper answers what nobody asked".into()),
        };
        Ok(Ready {
            line: line.clone(),
            latency,
            tail,
            omitted,
            knobs,
            saved,
            edit: own.edit,
            version: own.version,
            play,
            reader: Some(reader),
        })
    })();
    if made.is_err() {
        // It is of no use to ask it to leave.
        line.cut();
    }
    made
}
/// Passes on what comes back, until nothing does or it makes no sense.
fn hear(
    answer: &mut impl std::io::Read,
    inbox: &mut Inbox,
    mut from: Producer<Back>,
    heard: &Heard,
) -> Producer<Back> {
    let status = &heard.status;
    loop {
        match inbox.read(answer) {
            Ok(Answer::Audio(block)) => {
                // Behind another delay it would be in another place than was
                // prepared for.
                let back = heard.owed.settle(block);
                let Some(back) = back.filter(|_| !heard.changed.load(Relaxed)) else {
                    return from;
                };
                // One with a sample that is no number counts as missing. Without
                // room it is too late anyway.
                if block.audio.iter().flatten().all(|x| x.is_finite()) {
                    let _ = from.push(back);
                }
            }
            Ok(Answer::Saved(number, saved)) => {
                let wrong = match &saved {
                    Saved::Failed(why) => Some(why.clone()),
                    _ => None,
                };
                if heard.counts.load(Relaxed) {
                    heard.settings.keep(status.place, saved);
                }
                // Behind the state, which whoever has asked reads next.
                status.requests.answer(number, wrong);
            }
            Ok(Answer::Latency(_)) => heard.changed.store(true, Relaxed),
            Ok(Answer::Moved(id, value)) => {
                if heard.counts.load(Relaxed) {
                    heard.settings.moved(status.place, id, value);
                }
            }
            Ok(Answer::Knobs(knobs)) => {
                heard.settings.renew(knobs);
            }
            // Only matters where a file waits for it.
            Ok(Answer::Tail(_)) => {}
            Ok(Answer::Refused(why)) => {
                status.fail(why);
                return from;
            }
            Ok(Answer::Done) => {
                heard.done.store(true, Relaxed);
                return from;
            }
            _ => return from,
        }
    }
}
/// An error once nobody does.
fn plays(status: &Status) -> Result<()> {
    match status.gone.load(Relaxed) {
        true => Err("nobody plays it any more".into()),
        false => Ok(()),
    }
}
/// How the audio to a helper ends.
const PLAYS: u8 = 0;
/// It is to say its state and end.
const PARTS: u8 = 1;
/// Another goes on in its place.
const RESTS: u8 = 2;
/// Passes on what the callback has, and ahead of it what was edited since the helper
/// began, until told to stop.
fn say(
    mut ask: Stream,
    mut to: Consumer<Block>,
    heard: &Heard,
    stop: &AtomicU8,
    edit: u64,
) -> Consumer<Block> {
    let (settings, status, owed) = (&heard.settings, &heard.status, &heard.owed);
    let (mut edit, mut wanted) = (edit, 0);
    // The first without a gap, and the one that would go on from there.
    let mut run = None;
    while stop.load(Relaxed) == PLAYS {
        if let Some(number) = status.requests.open().filter(|n| *n > wanted) {
            wanted = number;
            if owed.write(&Ask::Save(number), &mut ask).is_err() {
                return to;
            }
        }
        let Ok(block) = to.pop() else {
            thread::sleep(LOOK);
            continue;
        };
        // One that hangs is not sent more than it can take. That is late then.
        let (number, turn) = (block.number, block.turn);
        let from = match run {
            Some((from, next)) if next == (number, turn) => from,
            _ => number,
        };
        let at = Instant::now();
        if !owed.add(Sent {
            number,
            turn,
            from,
            at,
        }) {
            continue;
        }
        run = Some((from, (number.wrapping_add(1), turn)));
        // They wait here and not in the helper, so none is there without a block
        // that takes it.
        if settings.edits() != edit {
            let (new, last) = settings.since(edit, EDITS);
            let mut new = new.into_iter().map(|(id, value)| Ask::Set(id, value));
            if new.any(|a| owed.write(&a, &mut ask).is_err()) {
                return to;
            }
            edit = last;
        }
        if owed.write(&Ask::Audio(block), &mut ask).is_err() {
            return to;
        }
    }
    if stop.load(Relaxed) == PARTS {
        let _ = owed.write(&Ask::End, &mut ask);
    }
    to
}
/// Waits a while for a thread. Whatever it reads or writes is cut by then.
fn join<T>(thread: JoinHandle<T>) -> Option<T> {
    let since = Instant::now();
    while !thread.is_finished() {
        if since.elapsed() > LEAVE {
            return None;
        }
        thread::sleep(Duration::from_millis(1));
    }
    thread.join().ok()
}
enum End {
    As(State),
    /// This one goes on in its place.
    Next(Box<Ready>),
}
/// The place before, whose state is still to come.
struct Before {
    status: Arc<Status>,
    asked: Option<u64>,
    until: Instant,
}
/// Whether what plays is what was last known. It plays from the start in any case.
enum Hand {
    /// The place before has not said its last yet.
    Waits(Before),
    Look,
    /// One that has all of it is prepared, and goes on in its place.
    Comes(Receiver<Result<Ready>>),
    Done,
}
struct Keeper {
    helper: Helper,
    id: String,
    rate: u32,
    latency: u32,
    settings: Arc<Settings>,
    status: Arc<Status>,
    hand: Hand,
}
impl Drop for Keeper {
    fn drop(&mut self) {
        if self.status.state() == State::Changed {
            self.settings.outdated.store(true, Relaxed);
        }
        // Else a place that failed would count for ever.
        self.settings.leave(self.status.place, None);
        self.status.requests.close();
    }
}
impl Keeper {
    /// Whether this helper has what was known last. If not, another is prepared beside
    /// the audio, which goes on in its place. Until then it says nothing that counts.
    fn hand_over(&mut self, ready: &Ready, spare: bool, heard: &Heard) -> Option<Ready> {
        let place = self.status.place;
        match &mut self.hand {
            Hand::Waits(before) => {
                let requests = &before.status.requests;
                let mut done = self.settings.owner() == place || Instant::now() >= before.until;
                // One that ends says its state by itself, and leaves then.
                if !done && !before.status.gone.load(Relaxed) {
                    let number = *before.asked.get_or_insert_with(|| requests.ask());
                    done = before.status.state() != State::Running;
                    done |= requests.result(number).is_some();
                }
                if done {
                    self.settings.take(place);
                    self.hand = Hand::Look;
                }
            }
            Hand::Look => {
                // One that waited has edits only as they are made while it plays.
                // Some of them matter as it starts, as for its delay.
                let edits = spare && self.settings.edits() != ready.edit;
                if self.settings.state().1 == ready.version && !edits {
                    self.hand = Hand::Done;
                    heard.counts.store(true, Relaxed);
                    return None;
                }
                let (helper, id, rate) = (self.helper.clone(), self.id.clone(), self.rate);
                let (settings, status) = (self.settings.clone(), self.status.clone());
                let (say, next) = sync_channel(1);
                let thread = thread::Builder::new().name("plug-in renewal".into());
                let begun = thread.spawn(move || {
                    let _ = say.send(start(&helper, &id, rate, &settings, false, &|| {
                        plays(&status)
                    }));
                });
                self.hand = match begun {
                    Ok(_) => Hand::Comes(next),
                    Err(_) => Hand::Done,
                };
            }
            Hand::Comes(next) => match next.try_recv() {
                Ok(Ok(next)) => {
                    self.hand = Hand::Done;
                    return Some(next);
                }
                Err(TryRecvError::Empty) => {}
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                    // Then this is what there is.
                    self.hand = Hand::Done;
                    heard.counts.store(true, Relaxed);
                    self.status.requests.ask();
                }
            },
            Hand::Done => heard.counts.store(true, Relaxed),
        }
        None
    }
    /// Serves one helper until it fails, is no longer wanted, or another takes its
    /// place. The rings come back unless a thread is stuck with them.
    fn serve(&mut self, mut ready: Ready, ends: Ends, spare: bool) -> (End, Option<Ends>) {
        let line = ready.line.clone();
        let status = self.status.clone();
        let heard = Arc::new(Heard {
            owed: Owed::default(),
            settings: self.settings.clone(),
            status: status.clone(),
            changed: AtomicBool::new(false),
            done: AtomicBool::new(false),
            counts: AtomicBool::new(matches!(self.hand, Hand::Done)),
        });
        let stop = Arc::new(AtomicU8::new(PLAYS));
        let off = |why: &str| {
            status.fail(why);
            (End::As(State::Off), None)
        };
        let Ends { to, from } = ends;
        let (Some(reader), Ok(ask)) = (ready.reader.take(), line.stream.try_clone()) else {
            return off("there is no way to the helper");
        };
        if ready.play.send(Ear::Ring(from, heard.clone())).is_err() {
            return off("nobody hears the helper");
        }
        let writer = {
            let (heard, stop, edit) = (heard.clone(), stop.clone(), ready.edit);
            let writer = thread::Builder::new().name("plug-in asks".into());
            writer.spawn(move || say(ask, to, &heard, &stop, edit))
        };
        let Ok(writer) = writer else {
            return off("the system starts no thread");
        };
        let mut end = loop {
            thread::sleep(TICK);
            if status.gone.load(Relaxed) {
                break End::As(State::Running);
            }
            if heard.changed.load(Relaxed) {
                break End::As(State::Changed);
            }
            if !line.runs() || reader.is_finished() || writer.is_finished() {
                break End::As(State::Crashed);
            }
            if heard.owed.age() > HUNG {
                break End::As(State::Hung);
            }
            if let Some(next) = self.hand_over(&ready, spare, &heard) {
                match next.latency == self.latency {
                    true => break End::Next(Box::new(next)),
                    false => break End::As(State::Changed),
                }
            }
        };
        // The last answers are on their way, also from one that has ended by now.
        let wait = |long: Duration, done: &dyn Fn() -> bool| {
            let until = Instant::now() + long;
            while !done() && Instant::now() < until {
                thread::sleep(Duration::from_millis(1));
            }
        };
        match &end {
            End::As(State::Running | State::Changed) => {
                if let End::As(state) = end {
                    status.set(state);
                }
                stop.store(PARTS, Relaxed);
                wait(LAST.max(FAREWELL), &|| reader.is_finished());
                if !heard.done.load(Relaxed) && heard.counts.load(Relaxed) {
                    let why = "the plug-in did not say its state before it ended";
                    self.settings.leave(status.place, Some(why.into()));
                }
            }
            End::Next(_) => {
                stop.store(RESTS, Relaxed);
                wait(Duration::from_millis(200), &|| {
                    writer.is_finished() && heard.owed.is_empty()
                });
            }
            End::As(state) => {
                status.set(*state);
                // Why is on its way as well. One that hangs says nothing.
                let long = if *state == State::Hung { 0 } else { 500 };
                wait(Duration::from_millis(long), &|| reader.is_finished());
                stop.store(RESTS, Relaxed);
            }
        }
        line.cut();
        let (to, from) = (join(writer), join(reader).flatten());
        if let (End::As(State::Crashed), true) = (&end, heard.changed.load(Relaxed)) {
            end = End::As(State::Changed);
        }
        drop(ready);
        (end, to.zip(from).map(|(to, from)| Ends { to, from }))
    }
    /// Keeps a helper running for as long as somebody plays it.
    fn run(mut self, mut ready: Option<Ready>, mut ends: Ends) {
        let status = self.status.clone();
        let mut failed: Vec<Instant> = vec![];
        let mut spare = true;
        loop {
            let next = match ready.take() {
                Some(ready) => Ok(ready),
                None => {
                    // Whatever was on its way for the one before is not needed.
                    if !matches!(self.hand, Hand::Waits(_)) {
                        self.hand = Hand::Look;
                    }
                    spare = false;
                    let settings = self.settings.clone();
                    let stop = || plays(&status);
                    start(&self.helper, &self.id, self.rate, &settings, false, &stop)
                }
            };
            match next {
                Ok(next) if next.latency != self.latency => return status.set(State::Changed),
                Ok(next) => {
                    ends.catch_up(status.now.load(Relaxed));
                    status.set(State::Running);
                    let (end, back) = self.serve(next, ends, spare);
                    if let End::As(State::Changed) = end {
                        return status.set(State::Changed);
                    }
                    let Some(back) = back else {
                        return status.set(State::Off);
                    };
                    ends = back;
                    match end {
                        End::As(State::Running) => return,
                        End::Next(next) => {
                            (ready, spare) = (Some(*next), false);
                            continue;
                        }
                        End::As(_) => {}
                    }
                }
                Err(e) => status.fail(e),
            }
            failed.retain(|t| t.elapsed() < WITHIN);
            failed.push(Instant::now());
            if failed.len() > TRIES {
                status.set(State::Off);
                while !status.again.swap(false, Relaxed) {
                    if status.gone.load(Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                failed.clear();
            }
            if status.gone.load(Relaxed) {
                return;
            }
            status.restarts.fetch_add(1, Relaxed);
        }
    }
}

/// Of a tail in frames.
pub(crate) fn seconds(tail: u32, rate: u32) -> f64 {
    match tail {
        u32::MAX => f64::INFINITY,
        n => f64::from(n) / f64::from(rate),
    }
}
/// One that waits, so that playback can begin at once.
#[derive(Default)]
struct Spare {
    ready: Option<Ready>,
    /// The next is being started.
    coming: bool,
    /// How many edits there were when somebody looked last, and since when.
    rests: (u64, Option<Instant>),
}
/// A request for the state, and where the answer comes from.
pub(crate) enum Asked {
    /// It plays nowhere, so nothing can have changed.
    Nothing,
    Place(Arc<Status>, u64),
    /// It is about to end, and says it by itself.
    Last(Arc<Status>),
}
/// A plug-in that was opened, with the delay it said it has. Each place that
/// plays it gets a helper of its own.
pub struct Hosting {
    helper: Helper,
    id: String,
    rate: u32,
    latency: u32,
    tail: f64,
    /// Controls that it left out, and settings that it has no place for.
    left: [usize; 2],
    settings: Arc<Settings>,
    spare: Arc<Mutex<Spare>>,
    all: Mutex<Vec<Arc<Status>>>,
}
impl Hosting {
    /// Takes as long as the plug-in takes to open, but not forever.
    pub fn open(helper: Helper, id: &str, rate: u32) -> Result<Arc<Self>> {
        Self::open_at(helper, id, rate, &[])
    }
    /// The same with controls that stand at these values.
    pub fn open_at(
        helper: Helper,
        id: &str,
        rate: u32,
        values: &[(u32, f64)],
    ) -> Result<Arc<Self>> {
        Self::open_with(helper, id, rate, Settings::of(values, None))
    }
    /// One that a session has kept, with its controls and its state. If it cannot
    /// take them back it does not open, and what the session has stays as it is.
    pub fn open_kept(helper: Helper, id: &str, rate: u32, kept: &Foreign) -> Result<Arc<Self>> {
        Self::open_again(helper, id, rate, kept, BTreeMap::new())
    }
    /// The same for one that was open, with where its controls stood before anybody
    /// set them.
    pub(crate) fn open_again(
        helper: Helper,
        id: &str,
        rate: u32,
        kept: &Foreign,
        before: BTreeMap<u32, f64>,
    ) -> Result<Arc<Self>> {
        let settings = Settings::of_kept(kept);
        settings.set_before(before);
        Self::open_with(helper, id, rate, settings)
    }
    fn open_with(helper: Helper, id: &str, rate: u32, settings: Settings) -> Result<Arc<Self>> {
        let first = settings.state().0.is_none();
        let mut ready = start(&helper, id, rate, &settings, first, &|| Ok(()))?;
        let lost = settings.renew(std::mem::take(&mut ready.knobs));
        if let Some(saved) = ready.saved.take() {
            settings.begin(saved);
            // It is its own.
            ready.version = settings.state().1;
        }
        Ok(Arc::new(Self {
            helper,
            id: id.into(),
            rate,
            latency: ready.latency,
            tail: seconds(ready.tail, rate),
            left: [ready.omitted as usize, lost],
            settings: Arc::new(settings),
            spare: Arc::new(Mutex::new(Spare {
                ready: Some(ready),
                ..Spare::default()
            })),
            all: Mutex::default(),
        }))
    }
    /// The insert that plays it.
    pub fn insert(self: &Arc<Self>) -> Insert {
        Insert {
            outside: Some(Hosted(self.clone())),
            ..Insert::new("outside")
        }
    }
    /// All its controls, as it told of them last.
    pub fn knobs(&self) -> Arc<Vec<Knob>> {
        self.settings.knobs()
    }
    /// What the user should know of how it was opened.
    pub fn left_out(&self) -> Option<String> {
        let [omitted, lost] = self.left;
        let omitted = (omitted > 0).then(|| {
            format!("{omitted} of its controls are left out, as their ranges are not valid")
        });
        let lost = (lost > 0)
            .then(|| format!("{lost} settings of the session have no control in this version"));
        let all = omitted.into_iter().chain(lost).collect::<Vec<_>>();
        (!all.is_empty()).then(|| all.join(", "))
    }
    /// Sets one, wherever it plays, and returns the value that it can have. What
    /// it changes is heard within a few blocks.
    pub fn set(&self, id: u32, value: f64) -> Result<f64> {
        self.settings.set(id, value)
    }
    /// All that were set, the last at the end. The others stand where they start.
    pub fn values(&self) -> Vec<(u32, f64)> {
        self.settings.values().all().to_vec()
    }
    /// Asks the plug-in for its state where it plays, and waits for it this long at
    /// most. If that fails, `keep_in` still has the one from before. Not for the
    /// thread of the audio.
    pub fn fetch(&self, wait: Duration) -> Result<()> {
        let until = Instant::now() + wait;
        self.wait(self.ask()?, until)
    }
    /// Only asks the place that counts.
    pub(crate) fn ask(&self) -> Result<Asked> {
        let owner = self.settings.owner();
        let mut all = lock(&self.all);
        all.retain(|s| !s.requests.end(Instant::now()));
        let Some(status) = all.iter().find(|s| s.place == owner) else {
            return Ok(Asked::Nothing);
        };
        if status.gone.load(Relaxed) || status.state() == State::Changed {
            return Ok(Asked::Last(status.clone()));
        }
        if status.state() == State::Off {
            return Err("the plug-in does not run".into());
        }
        Ok(Asked::Place(status.clone(), status.requests.ask()))
    }
    pub(crate) fn wait(&self, asked: Asked, until: Instant) -> Result<()> {
        match asked {
            Asked::Nothing => {}
            Asked::Place(status, number) => match status.requests.wait(number, until)? {
                Some(None) => return Ok(()),
                Some(Some(why)) => return Err(why.into()),
                // It has ended meanwhile, with a last word of its own.
                None => {}
            },
            Asked::Last(status) => {
                if !status.requests.end(until) {
                    return Err("the plug-in does not say its state in time".into());
                }
            }
        }
        match self.settings.trouble() {
            Some(why) => Err(why.into()),
            None => Ok(()),
        }
    }
    /// Whether it may have more to say of its state than is known.
    pub(crate) fn may_say_more(&self) -> bool {
        let mut all = lock(&self.all);
        all.retain(|s| !s.requests.end(Instant::now()));
        !all.is_empty() || self.settings.trouble().is_some()
    }
    /// What it has said last of its state.
    pub fn state(&self) -> Option<PluginState> {
        self.settings.state().0.map(PluginState)
    }
    /// Where a control stands, as far as anybody here knows.
    pub fn value(&self, knob: &Knob) -> f64 {
        self.settings.value(knob.id).unwrap_or(knob.now)
    }
    /// Sets the controls to these values. Those that were set but are not among
    /// them go back to where they stood before.
    pub fn follow(&self, values: &Values) {
        self.settings.follow(values);
    }
    /// Whether it has to be opened again, as it has another delay by now. Whatever
    /// played it has said its last then.
    pub fn is_outdated(&self) -> bool {
        self.settings.outdated.load(Relaxed)
    }
    pub(crate) fn absent(&self, values: &Values) -> Vec<(u32, f64)> {
        self.settings.absent(values)
    }
    pub(crate) fn before(&self) -> BTreeMap<u32, f64> {
        self.settings.before()
    }
    /// Notes in what a session keeps where the controls stand and what the plug-in
    /// has said last of its state.
    pub fn keep_in(&self, kept: &mut Foreign) {
        kept.values = self.settings.values();
        note(&self.settings, kept);
    }
    /// The same for the state and what the plug-in has moved by itself. Returns
    /// whether that changed anything.
    pub(crate) fn note(&self, kept: &mut Foreign) -> bool {
        note(&self.settings, kept)
    }
    /// One for each place where it plays now, the oldest first.
    pub fn statuses(&self) -> Vec<Arc<Status>> {
        let all = lock(&self.all);
        let plays = all.iter().filter(|s| !s.gone.load(Relaxed));
        plays.cloned().collect()
    }
    /// Has one wait that has the last settings. To be called now and then, while
    /// nothing plays. The one that is there stays until the new one is ready.
    pub fn tend(&self) {
        if !self.statuses().is_empty() {
            return;
        }
        let mut spare = lock(&self.spare);
        let edits = self.settings.edits();
        if spare.rests.0 != edits || spare.rests.1.is_none() {
            spare.rests = (edits, Some(Instant::now()));
        }
        let rested = spare.rests.1.is_some_and(|t| t.elapsed() >= REST);
        let has = |r: &Ready| (r.edit, r.version) == (edits, self.settings.state().1);
        if !spare.ready.as_ref().is_some_and(has) && !spare.coming && rested {
            spare.coming = true;
            spare.rests.1 = None;
            drop(spare);
            self.refill();
        }
    }
    /// Starts the next one that waits. Without it the next to play starts late.
    fn refill(&self) {
        let (helper, id, rate) = (self.helper.clone(), self.id.clone(), self.rate);
        let (settings, latency) = (self.settings.clone(), self.latency);
        let spare = Arc::downgrade(&self.spare);
        let thread = thread::Builder::new().name("plug-in spare".into());
        let begun = thread.spawn(move || {
            let wanted = || match spare.strong_count() {
                0 => Err("nobody wants it any more".into()),
                _ => Ok(()),
            };
            let ready = start(&helper, &id, rate, &settings, false, &wanted).ok();
            if ready.as_ref().is_some_and(|r| r.latency != latency) {
                settings.outdated.store(true, Relaxed);
            }
            if let Some(spare) = spare.upgrade() {
                let mut spare = lock(&spare);
                spare.coming = false;
                let old = match ready {
                    Some(ready) => spare.ready.replace(ready),
                    None => None,
                };
                drop(spare);
                // Its end takes a moment.
                drop(old);
            }
        });
        if begun.is_err() {
            lock(&self.spare).coming = false;
        }
    }
}
impl Drop for Hosting {
    fn drop(&mut self) {
        // Its end is waited for, and this may be the thread of the window.
        if let Some(ready) = lock(&self.spare).ready.take() {
            let end = thread::Builder::new().name("plug-in end".into());
            let _ = end.spawn(move || drop(ready));
        }
    }
}
impl Host for Hosting {
    fn latency(&self) -> usize {
        LEAD * BLOCK + self.latency as usize
    }
    fn tail(&self) -> f64 {
        self.tail
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        let (to, asks) = RingBuffer::new(ROOM);
        let (answers, from) = RingBuffer::new(ROOM);
        let status = Arc::new(Status {
            place: self.settings.join(),
            ..Status::default()
        });
        let before = {
            let mut all = lock(&self.all);
            all.retain(|s| !s.requests.end(Instant::now()));
            let before = all.last().cloned();
            all.push(status.clone());
            before.map_or(Hand::Look, |status| {
                Hand::Waits(Before {
                    status,
                    asked: None,
                    until: Instant::now() + HAND,
                })
            })
        };
        let far = Far::new(to, from, status.clone(), LEAD, self.latency());
        // One for another rate is of no use here.
        let mut ready = None;
        if rate == self.rate {
            let mut spare = lock(&self.spare);
            ready = spare.ready.take();
            if !std::mem::replace(&mut spare.coming, true) {
                drop(spare);
                self.refill();
            }
        }
        let keeper = Keeper {
            helper: self.helper.clone(),
            id: self.id.clone(),
            rate,
            latency: self.latency,
            settings: self.settings.clone(),
            status: status.clone(),
            hand: before,
        };
        let ends = Ends {
            to: asks,
            from: answers,
        };
        let thread = thread::Builder::new().name("plug-in keeper".into());
        if thread.spawn(move || keeper.run(ready, ends)).is_err() {
            status.fail("the system starts no thread");
            status.set(State::Off);
        }
        Box::new(far)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(number: u64, turn: u32) -> Block {
        Block {
            number,
            turn,
            ..Block::default()
        }
    }
    fn sent(number: u64, at: Instant) -> Sent {
        Sent {
            number,
            turn: 0,
            from: 0,
            at,
        }
    }
    /// How many of these answers are passed on, to blocks 0 to 3 of turn 0, and
    /// whether another delay was told.
    fn passed(answers: &[Answer]) -> (usize, bool) {
        let heard = Heard {
            owed: Owed::default(),
            settings: Arc::default(),
            status: Arc::default(),
            changed: AtomicBool::new(false),
            done: AtomicBool::new(false),
            counts: AtomicBool::new(true),
        };
        for number in 0..4 {
            assert!(heard.owed.add(sent(number, Instant::now())));
        }
        let mut all = vec![];
        for answer in answers {
            answer.write(&mut all).unwrap();
        }
        let (from, back) = RingBuffer::new(ROOM);
        hear(&mut &all[..], &mut Inbox::default(), from, &heard);
        (back.slots(), heard.changed.load(Relaxed))
    }
    fn heard(blocks: &[Block]) -> usize {
        let all = blocks.iter().map(|b| Answer::Audio(*b));
        passed(&all.collect::<Vec<_>>()).0
    }
    #[test]
    fn no_audio_is_taken_behind_another_delay() {
        let audio = |n| Answer::Audio(block(n, 0));
        assert_eq!(passed(&[audio(0), audio(1)]), (2, false));
        let all = [audio(0), Answer::Latency(77), audio(1), audio(2)];
        assert_eq!(passed(&all), (1, true));
        assert_eq!(passed(&[Answer::Latency(77), audio(0)]), (0, true));
    }
    #[test]
    fn only_what_was_asked_is_an_answer() {
        assert_eq!(heard(&[0, 1, 2, 3].map(|n| block(n, 0))), 4);
        // Twice the same, one ahead, another turn, and more than was asked.
        assert_eq!(heard(&[0, 0, 1].map(|n| block(n, 0))), 1);
        assert_eq!(heard(&[0, 2, 3].map(|n| block(n, 0))), 1);
        assert_eq!(heard(&[block(0, 0), block(1, 1), block(2, 0)]), 1);
        assert_eq!(heard(&[0, 1, 2, 3, 4, 5].map(|n| block(n, 0))), 4);
    }
    #[test]
    fn the_oldest_says_how_long_it_is_owed() {
        let (owed, now) = (Owed::default(), Instant::now());
        assert_eq!(owed.age(), Duration::ZERO);
        for (number, ago) in [(0, 9), (1, 5), (2, 0)] {
            let at = now.checked_sub(Duration::from_secs(ago)).unwrap();
            assert!(owed.add(sent(number, at)));
        }
        assert!(owed.age() >= Duration::from_secs(9));
        // An answer to the first leaves the second, which waits long enough too.
        assert!(owed.settle(block(0, 0)).is_some());
        let age = owed.age();
        assert!(age > HUNG && age < Duration::from_secs(8), "{age:?}");
        // So does what cannot be written, even if no block is owed.
        let owed = Owed::default();
        *lock(&owed.writing) = now.checked_sub(Duration::from_secs(4));
        assert!(owed.age() > HUNG);
    }
    #[test]
    fn only_what_is_too_late_is_dropped_at_a_start() {
        let lead = LEAD as u64;
        for (now, first) in [(0, 0), (2, 0), (lead - 1, 0), (lead, 1), (lead + 3, 4)] {
            let (mut to, asks) = RingBuffer::new(ROOM);
            let (from, _back) = RingBuffer::new(ROOM);
            (0..10).for_each(|n| to.push(block(n, 0)).unwrap());
            let mut ends = Ends { to: asks, from };
            ends.catch_up(now);
            assert_eq!(ends.to.pop().unwrap().number, first, "{now}");
        }
    }
}
