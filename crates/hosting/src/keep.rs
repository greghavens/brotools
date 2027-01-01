//! Starts helpers, watches them, and starts them again.
use super::{
    Result,
    far::{Back, Far, ROOM},
    helper::LAST,
    link::{self, Stream},
    settings::{Base, FAREWELL, Heard, Last, Ledger, Request, Settings, Truth, lock},
    window::{Event, Window},
    wire::{Answer, Ask, BLOCK, Block, Inbox, Knob, MOVES, Pane, Saved, Show, VERSION, greeted},
};
use brotools_engine::plugins::{
    Foreign, Host, Hosted, Insert, Outside, State as PluginState, Values,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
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
/// One that waits is replaced once the controls rest for this long, and not more often
/// than this while something plays.
const REST: Duration = Duration::from_millis(300);
const PAUSE: Duration = Duration::from_secs(2);
/// How often one is prepared again at once as something was edited meanwhile. Then it is
/// told, and the next one is prepared once nobody has edited anything for a moment.
const AGAIN: u32 = 3;
const CALM: Duration = Duration::from_millis(100);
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
/// What has gone wrong in any of the places that play a plug-in, also in those that are
/// gone by the time somebody looks.
#[derive(Debug, Default)]
pub(crate) struct Faults {
    /// Blocks in whose place the unprocessed signal was heard, in all places together.
    missed: AtomicU64,
    /// How often one has failed, and why the last time.
    last: Mutex<(u64, String)>,
    /// The tail in frames that was told last, by the settings of then.
    tail: AtomicU32,
}
/// The callback's ends of the rings, and the turn and the number of its last block.
struct Left {
    to: Producer<Block>,
    from: Consumer<Back>,
    last: (u32, u64),
}
impl std::fmt::Debug for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Left").field(&self.last).finish()
    }
}
/// What a plug-in is up to in one place that plays it. Anyone may read it at any time.
#[derive(Debug, Default)]
pub struct Status {
    state: AtomicU8,
    missed: AtomicU64,
    /// How many controls automation moves.
    pub(crate) rides: AtomicU32,
    /// The longest tail in frames that it has told since.
    pub(crate) tail: AtomicU32,
    faults: Arc<Faults>,
    restarts: AtomicU32,
    /// The number of the helper that plays. It only grows.
    pub(crate) helper: AtomicU64,
    /// The block that the callback fills.
    pub(crate) now: AtomicU64,
    /// A helper that fits is there, or none will be.
    ready: AtomicBool,
    /// Nobody plays it any more.
    pub(crate) gone: AtomicBool,
    /// It has said its last as well.
    ended: AtomicBool,
    again: AtomicBool,
    /// Its helper has the window of the plug-in, or is to open it.
    pub(crate) hosts: AtomicBool,
    /// It runs at the rate of the session, as the window has to.
    able: AtomicBool,
    /// What the last to play has left.
    left: Mutex<Option<Left>>,
    /// Another plays it now, which the helper has not heard of.
    anew: AtomicBool,
    why: Mutex<Option<String>>,
}
impl Status {
    pub fn state(&self) -> State {
        let all = [State::Running, State::Crashed, State::Hung, State::Off];
        let state = all.get(usize::from(self.state.load(Relaxed)));
        state.copied().unwrap_or(State::Changed)
    }
    /// Whoever played it is gone. The rings are left for the next one.
    pub(crate) fn put_down(&self, to: Producer<Block>, from: Consumer<Back>, last: (u32, u64)) {
        *lock(&self.left) = Some(Left { to, from, last });
        self.gone.store(true, Relaxed);
    }
    /// Whether nobody plays it, and somebody does from here on.
    pub(crate) fn take_over(&self) -> bool {
        let bad = matches!(self.state(), State::Off | State::Changed);
        let free = !bad && self.gone.load(Relaxed) && lock(&self.left).is_some();
        if free {
            self.missed.store(0, Relaxed);
            self.tail.store(0, Relaxed);
            self.anew.store(true, Relaxed);
            self.gone.store(false, Relaxed);
        }
        free
    }
    fn set(&self, state: State) {
        self.state.store(state as u8, Relaxed);
        // Whoever waits for this one would wait for ever.
        if matches!(state, State::Off | State::Changed) {
            self.ready.store(true, Relaxed);
        }
    }
    /// Whether there is anything to wait for before it is heard. For the callback.
    pub(crate) fn is_ready(&self) -> bool {
        self.ready.load(Relaxed)
    }
    /// The callback has heard the unprocessed signal for one block.
    pub(crate) fn miss(&self) {
        self.missed.fetch_add(1, Relaxed);
        self.faults.missed.fetch_add(1, Relaxed);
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
        let why = why.to_string();
        let mut last = lock(&self.faults.last);
        *last = (last.0 + 1, why.clone());
        drop(last);
        *lock(&self.why) = Some(why);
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

/// The threads' ends of the rings. They stay with the place, whichever helper plays. The
/// callback has the other ends, and none of these locks.
struct Ends {
    to: Mutex<Consumer<Block>>,
    from: Mutex<Producer<Back>>,
}
impl Ends {
    fn new(to: Consumer<Block>, from: Producer<Back>) -> Arc<Self> {
        Arc::new(Self {
            to: Mutex::new(to),
            from: Mutex::new(from),
        })
    }
    /// Drops what cannot be back in time any more, and nothing else.
    fn catch_up(&self, now: u64) {
        let mut to = lock(&self.to);
        while let Ok(block) = to.peek()
            && block.number.saturating_add(LEAD as u64) <= now
        {
            let _ = to.pop();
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
type Reader = JoinHandle<()>;
/// Who hears the answers of a helper.
pub(crate) enum Ear {
    /// The callback, by way of its ring.
    Ring(Arc<Listener>),
    /// Somebody who waits for each. It ends with the helper.
    Straight(SyncSender<Answer>),
}
/// What the reader of a helper has for others.
pub(crate) struct Listener {
    owed: Owed,
    settings: Arc<Settings>,
    status: Arc<Status>,
    generation: u64,
    /// The last edit that it began with, and how often there were other settings by then.
    edit: u64,
    laid: u64,
    ends: Arc<Ends>,
    /// The first block that is heard of it. It gets those ahead of that beside the one that
    /// still plays, and nothing of its window counts until then.
    lead: AtomicU64,
    /// So many blocks in a row until it can be heard, and whether it has had them.
    needs: u64,
    warm: AtomicBool,
    /// The number behind the last block that it was sent.
    last: AtomicU64,
    /// Who plays after it, and gets all blocks as well.
    next: Mutex<Option<Next>>,
    /// Another plays by now.
    over: AtomicBool,
    /// Another delay was told.
    changed: AtomicBool,
    /// It has said all that it will.
    done: AtomicBool,
    window: Arc<Window>,
}
/// Who is to go on in the place of one that plays.
struct Next {
    to: Producer<Block>,
    own: Arc<Listener>,
    /// From the next block on.
    goes: bool,
}
impl Listener {
    /// It has the window, if its place has it.
    fn hosts(&self) -> bool {
        let heard = self.lead.load(Relaxed) < u64::MAX && !self.over.load(Relaxed);
        heard && self.status.hosts.load(Relaxed)
    }
    /// The next one is heard from here on. Nothing behind the last block was sent to
    /// anybody else yet, so each block is heard of one of them.
    fn hand_over(&self, next: Next) {
        self.over.store(true, Relaxed);
        next.own.lead.store(self.last.load(Relaxed), Relaxed);
    }
}
/// A helper that is ready.
pub(crate) struct Ready {
    pub(crate) line: Arc<Line>,
    pub(crate) latency: u32,
    pub(crate) tail: u32,
    pub(crate) omitted: u32,
    /// What its key input is called, if it has one.
    pub(crate) key: Option<String>,
    pub(crate) knobs: Vec<Knob>,
    /// Its first state, if that was asked for.
    pub(crate) saved: Option<Saved>,
    /// What it was prepared with.
    pub(crate) base: Base,
    /// Lets the reader go on to the audio.
    pub(crate) play: SyncSender<Ear>,
    reader: Option<Reader>,
}
/// Starts a helper with this base. `first` asks for its state too, as
/// nobody knows it yet. All of it has one deadline, and `stop` can end it earlier.
/// With `first` it also says its state, and `offline` nobody waits for its audio.
pub(crate) fn start(
    helper: &Helper,
    id: &str,
    rate: u32,
    base: Base,
    (first, offline): (bool, bool),
    stop: &dyn Fn() -> Result<()>,
) -> Result<Ready> {
    let until = Instant::now() + READY;
    Ask::check(id, base.state.as_deref(), base.values.len())?;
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
        let _ = say.send(ready);
        if more {
            let _ = say.send(inbox.read(&mut answer));
        }
        let Ok(ear) = begin.recv() else { return };
        match ear {
            Ear::Ring(heard) => hear(&mut answer, &mut inbox, &heard),
            Ear::Straight(to) => {
                while let Ok(next) = inbox.read(&mut answer) {
                    if to.send(next).is_err() {
                        break;
                    }
                }
            }
        }
    };
    let reader = thread::Builder::new().name("plug-in answers".into());
    let reader = reader.spawn(read)?;
    let open = Ask::Open {
        version: VERSION,
        rate,
        offline,
        keyed: base.keyed,
        id: id.into(),
        state: base.state.clone(),
        values: base.values.clone(),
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
        let (latency, tail, omitted, key, knobs) = match next()? {
            Answer::Ready {
                version,
                latency,
                tail,
                omitted,
                key,
                knobs,
            } if version == VERSION => (latency, tail, omitted, key, knobs),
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
            key,
            knobs,
            saved,
            base: base.clone(),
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
/// Passes on what comes back, until nothing does or it makes no sense. Whether anything
/// that it says of its settings counts is for the ledger to know.
fn hear(answer: &mut impl std::io::Read, inbox: &mut Inbox, own: &Listener) {
    let settings = &own.settings;
    loop {
        match inbox.read(answer) {
            Ok(Answer::Audio(block)) => {
                // Behind another delay it would be in another place than was
                // prepared for.
                let back = own.owed.settle(block);
                let Some(back) = back.filter(|_| !own.changed.load(Relaxed)) else {
                    return;
                };
                if block.number >= back.from.saturating_add(own.needs) {
                    own.warm.store(true, Relaxed);
                }
                if block.number < own.lead.load(Relaxed) {
                    continue;
                }
                // One with a sample that is no number counts as missing. Without
                // room it is too late anyway.
                if block.audio.iter().flatten().all(|x| x.is_finite()) {
                    let _ = lock(&own.ends.from).push(back);
                }
            }
            Ok(Answer::Saved(number, saved)) => settings.saved(own.generation, number, saved),
            Ok(Answer::Latency(_)) => own.changed.store(true, Relaxed),
            Ok(Answer::Moved(id, value, seen)) => {
                let seen = seen.max(own.edit);
                settings.with(|l| l.moved(own.generation, id, value, seen));
            }
            Ok(Answer::Knobs(knobs)) => settings.with(|l| l.rescanned(own.generation, knobs)),
            Ok(Answer::Window(number, pane)) if own.hosts() => {
                own.window.tell(number, pane);
            }
            Ok(Answer::Hand(hand)) if own.hosts() => own.window.hand(hand),
            Ok(Answer::Stands(at)) if own.hosts() => own.window.stands(at),
            Ok(Answer::Window(..) | Answer::Hand(_) | Answer::Stands(_)) => {}
            // Only matters where it goes into a file.
            Ok(Answer::Tail(tail)) => {
                own.status.tail.fetch_max(tail, Relaxed);
                own.status.faults.tail.store(tail, Relaxed);
            }
            Ok(Answer::Refused(why)) => {
                own.status.fail(why);
                return;
            }
            Ok(Answer::Done) => {
                own.done.store(true, Relaxed);
                return;
            }
            _ => return,
        }
    }
}
/// An error once nobody does.
fn plays(status: &Status) -> Result<()> {
    match status.gone.load(Relaxed) && !status.hosts.load(Relaxed) {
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
/// began, until told to stop or until another goes on. `beside` has what it gets until it is
/// heard itself.
fn say(
    mut ask: Stream,
    mut beside: Option<Consumer<Block>>,
    own: &Listener,
    stop: &AtomicU8,
    edit: u64,
) {
    let (settings, owed) = (&own.settings, &own.owed);
    let mut edit = edit;
    // Requests are looked for now and then, as most blocks have none.
    let mut turns = 0u32;
    // The first without a gap, and the one that would go on from there.
    let mut run = None;
    // Returns up to where that went, unless nobody takes it.
    let feed = |edit: u64, ask: &mut Stream| {
        let (new, last) = settings.with(|l| l.since(edit, EDITS));
        // Each with its number. Of all together only the last one matters.
        let from = last - new.len() as u64;
        let new = (from + 1..).zip(new);
        let mut new = new.map(|(n, (id, value))| Ask::Set(id, value, n));
        let stuck = new.any(|a| owed.write(&a, ask).is_err());
        (!stuck).then_some(last)
    };
    while stop.load(Relaxed) == PLAYS {
        turns = turns.wrapping_add(1);
        let gone = lock(&own.next).take_if(|n| n.goes);
        if let Some(next) = gone {
            return own.hand_over(next);
        }
        let hosts = own.hosts();
        if hosts {
            let mut all = own.window.take_asks().into_iter();
            if all.any(|a| owed.write(&a, &mut ask).is_err()) {
                return;
            }
        }
        // What is set since there are other settings belongs to those.
        let edited = |edit| settings.edits() != edit && settings.laid() == own.laid;
        // Behind what was refused in the window.
        if turns.is_multiple_of(4)
            && let Some(number) = settings.with(|l| l.next_for(own.generation))
            && owed.write(&Ask::Save(number), &mut ask).is_err()
        {
            return;
        }
        // The window shows what is set, also while nothing plays.
        if hosts && edited(edit) && lock(&own.ends.to).is_empty() {
            match feed(edit, &mut ask) {
                Some(last) => edit = last,
                None => return,
            }
            continue;
        }
        let block = match &mut beside {
            Some(all) => all.pop(),
            None => lock(&own.ends.to).pop(),
        };
        let Ok(block) = block else {
            // All that it got beside another is through, and it goes on by itself.
            let through = |b: &mut Consumer<Block>| b.is_abandoned() && b.is_empty();
            if beside.take_if(through).is_none() {
                thread::sleep(LOOK);
            }
            continue;
        };
        own.last.store(block.number + 1, Relaxed);
        if let Some(next) = &mut *lock(&own.next) {
            // One that it misses only makes it wait for longer.
            let _ = next.to.push(block);
        }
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
        let other = own.status.anew.swap(false, Relaxed);
        if other && owed.write(&Ask::Anew, &mut ask).is_err() {
            return;
        }
        // They wait here and not in the helper, so none is there without a block
        // that takes it.
        if edited(edit) {
            match feed(edit, &mut ask) {
                Some(last) => edit = last,
                None => return,
            }
        }
        if owed.write(&Ask::Audio(block), &mut ask).is_err() {
            return;
        }
    }
    if stop.load(Relaxed) == PARTS {
        let _ = owed.write(&Ask::End, &mut ask);
    }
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
/// How it stands with the helper that plays.
enum Goes {
    On,
    Crashed,
    Hung,
    /// It has told another delay, and plays no more.
    Changed,
}
/// A helper that plays, with the threads that serve it.
struct Serving {
    line: Arc<Line>,
    own: Arc<Listener>,
    stop: Arc<AtomicU8>,
    writer: JoinHandle<()>,
    reader: Reader,
}
impl Serving {
    /// With `after` it goes on in the place of that, once it is warm and told to.
    fn begin(
        mut ready: Ready,
        ends: &Arc<Ends>,
        after: Option<&Self>,
        settings: &Arc<Settings>,
        status: &Arc<Status>,
        window: &Arc<Window>,
    ) -> Result<Self> {
        let line = ready.line.clone();
        // All controls that automation has come anew with the first blocks. Behind a few
        // more the plug-in gives what it has heard.
        let rides = (status.rides.load(Relaxed) as usize).div_ceil(MOVES);
        let needs = (ready.latency as usize).div_ceil(BLOCK) + rides + 2;
        let own = Arc::new(Listener {
            owed: Owed::default(),
            settings: settings.clone(),
            status: status.clone(),
            generation: ready.base.generation,
            edit: ready.base.edit,
            laid: ready.base.laid,
            ends: ends.clone(),
            lead: AtomicU64::new(after.map_or(0, |_| u64::MAX)),
            needs: needs as u64,
            warm: AtomicBool::new(false),
            last: AtomicU64::new(after.map_or(0, |a| a.own.last.load(Relaxed))),
            next: Mutex::default(),
            over: AtomicBool::new(false),
            changed: AtomicBool::new(false),
            done: AtomicBool::new(false),
            window: window.clone(),
        });
        let stop = Arc::new(AtomicU8::new(PLAYS));
        let reader = ready.reader.take().ok_or("nobody hears the helper")?;
        let ask = line.stream.try_clone()?;
        let ear = ready.play.send(Ear::Ring(own.clone()));
        ear.map_err(|_| "nobody hears the helper")?;
        let beside = after.map(|old| {
            let (to, beside) = RingBuffer::new(ROOM);
            let own = own.clone();
            let goes = false;
            *lock(&old.own.next) = Some(Next { to, own, goes });
            beside
        });
        let writer = {
            let (own, stop, edit) = (own.clone(), stop.clone(), ready.base.edit);
            let writer = thread::Builder::new().name("plug-in asks".into());
            writer.spawn(move || say(ask, beside, &own, &stop, edit))?
        };
        Ok(Self {
            line,
            own,
            stop,
            writer,
            reader,
        })
    }
    fn look(&self) -> Goes {
        if self.own.changed.load(Relaxed) {
            return Goes::Changed;
        }
        if !self.line.runs() || self.reader.is_finished() || self.writer.is_finished() {
            // The last answers can still be on their way, and one of them says why.
            wait(Duration::from_millis(500), || self.reader.is_finished());
            return match self.own.changed.load(Relaxed) {
                true => Goes::Changed,
                false => Goes::Crashed,
            };
        }
        match self.own.owed.age() > HUNG {
            true => Goes::Hung,
            false => Goes::On,
        }
    }
    /// Has it say its state once more. Returns how that went.
    fn close(self) -> Last {
        self.stop.store(PARTS, Relaxed);
        wait(LAST.max(FAREWELL), || self.reader.is_finished());
        let last = match self.own.done.load(Relaxed) {
            true => Last::Said,
            false => Last::Silent("the plug-in did not say its state before it ended".into()),
        };
        self.end();
        last
    }
    /// Another goes on. What it has been sent is still heard, and a window that it has stays
    /// until the next one has opened its own.
    fn rest(self, window: Option<Arc<Window>>) {
        let end = move || {
            let heard = || self.writer.is_finished() && self.own.owed.is_empty();
            wait(Duration::from_millis(200), heard);
            if let Some(window) = window {
                wait(HAND, || window.pane() == Pane::Open);
            }
            self.end();
        };
        // Nobody waits for its end.
        let _ = thread::Builder::new().name("plug-in end".into()).spawn(end);
    }
    /// Whether no thread is stuck with the rings.
    fn end(self) -> bool {
        self.stop.store(RESTS, Relaxed);
        self.line.cut();
        let (writer, reader) = (join(self.writer), join(self.reader));
        writer.is_some() && reader.is_some()
    }
}
fn wait(long: Duration, done: impl Fn() -> bool) {
    let until = Instant::now() + long;
    while !done() && Instant::now() < until {
        thread::sleep(Duration::from_millis(1));
    }
}
/// What it takes until the next helper is heard. Whatever plays goes on meanwhile.
enum Prep {
    Rests,
    /// The owner has not said its last word yet.
    Asks(Option<Request>, Instant),
    /// It is started with this base, for so many times now.
    Comes(Base, Receiver<Result<Ready>>, u32),
    /// This generation is prepared again once the number of edits stays the same.
    Edited(u64, u64, Instant),
}
/// What has come of it.
enum Came {
    Nothing,
    Next(Box<Ready>),
    /// It has another delay than playback was prepared with.
    Late,
    Failed(String),
}
struct Keeper {
    helper: Helper,
    id: String,
    rate: u32,
    latency: u32,
    settings: Arc<Settings>,
    status: Arc<Status>,
    spare: Arc<Mutex<Spare>>,
    /// Which place this is, for the ledger.
    place: u64,
    prep: Prep,
    /// How often there were other settings when another helper was wanted last.
    laid: u64,
    window: Arc<Window>,
}
impl Drop for Keeper {
    fn drop(&mut self) {
        if self.status.state() == State::Changed {
            self.settings.outdated.store(true, Relaxed);
        }
        self.settle();
        self.settings.with(|l| l.rests(self.place));
        let changed = self.status.state() == State::Changed;
        self.lose(changed);
        self.window.leave(&self.status, true);
        self.status.ended.store(true, Relaxed);
    }
}
impl Keeper {
    /// The window has gone with the helper. One that was `replaced` comes back by itself.
    fn lose(&self, replaced: bool) {
        let why = "the plug-in has failed, so its window was closed";
        let pane = match replaced {
            true => Pane::Coming,
            false => Pane::None(why.into()),
        };
        self.window.lose(&self.status, pane);
    }
    /// Another helper is wanted. First of all whoever owns the insert says its last.
    fn prepare(&mut self) {
        self.settle();
        self.laid = self.settings.laid();
        let until = Instant::now() + HAND;
        let request = self.settings.prepare(self.place);
        self.prep = Prep::Asks(request, until);
    }
    /// Whatever was on its way is not wanted any more.
    fn settle(&mut self) {
        let own = match std::mem::replace(&mut self.prep, Prep::Rests) {
            Prep::Comes(base, ..) => base.generation,
            Prep::Edited(own, ..) => own,
            Prep::Rests | Prep::Asks(..) => return,
        };
        self.settings.with(|l| l.abandon(own));
    }
    fn launch(&mut self, base: Base, times: u32) -> Came {
        let (helper, id, rate) = (self.helper.clone(), self.id.clone(), self.rate);
        let (own, status) = (base.clone(), self.status.clone());
        let (say, next) = sync_channel(1);
        let thread = thread::Builder::new().name("plug-in start".into());
        let begun = thread.spawn(move || {
            let made = start(&helper, &id, rate, own, (false, false), &|| plays(&status));
            let _ = say.send(made);
        });
        self.prep = Prep::Comes(base, next, times);
        match begun {
            Ok(_) => Came::Nothing,
            Err(e) => self.fail(e.to_string()),
        }
    }
    fn fail(&mut self, why: String) -> Came {
        self.settle();
        Came::Failed(why)
    }
    /// Goes on with that as far as it can without waiting.
    fn look(&mut self) -> Came {
        match &self.prep {
            Prep::Rests => Came::Nothing,
            Prep::Asks(request, until) => {
                let late = Instant::now() >= *until;
                let waits = request.as_ref().is_some_and(|r| r.answer().is_none());
                let more = |l: &mut Ledger| waits && l.is_heard() || l.is_closing();
                let waits = self.settings.with(more);
                if waits && !late {
                    return Came::Nothing;
                }
                // An answer that says why not is the trouble already.
                let silent = waits.then(|| "the plug-in did not say its state in time".to_owned());
                // The one with the window stays the owner.
                let aside = self.window.is_elsewhere(&self.status);
                let base = self.settings.with(|l| match aside {
                    true => l.beside(),
                    false => l.reserve(silent),
                });
                let ready = lock(&self.spare).ready.take();
                match ready {
                    Some(mut ready)
                        if ready.line.runs() && self.settings.with(|l| l.fits(&ready.base)) =>
                    {
                        ready.base.generation = base.generation;
                        self.prep = Prep::Rests;
                        self.meet(ready, base, 1)
                    }
                    old => {
                        // Its end takes a moment.
                        if let Some(old) = old {
                            thread::spawn(move || drop(old));
                        }
                        self.launch(base, 1)
                    }
                }
            }
            Prep::Edited(own, edits, since) => {
                let (own, now) = (*own, self.settings.edits());
                if now != *edits {
                    self.prep = Prep::Edited(own, now, Instant::now());
                } else if since.elapsed() >= CALM {
                    let base = self.settings.with(|l| l.again(own));
                    return self.launch(base, 1);
                }
                Came::Nothing
            }
            Prep::Comes(base, next, times) => {
                let made = match next.try_recv() {
                    Err(TryRecvError::Empty) => return Came::Nothing,
                    Err(TryRecvError::Disconnected) => Err("the plug-in does not start".into()),
                    Ok(made) => made,
                };
                let (base, times) = (base.clone(), *times);
                match made {
                    Ok(ready) => {
                        self.prep = Prep::Rests;
                        self.meet(ready, base, times)
                    }
                    Err(e) => self.fail(e.to_string()),
                }
            }
        }
    }
    /// It is ready. Whether it may be heard is for the ledger to say.
    fn meet(&mut self, mut ready: Ready, base: Base, times: u32) -> Came {
        if ready.latency != self.latency {
            self.settings.with(|l| l.abandon(base.generation));
            return Came::Late;
        }
        let tail = ready.tail;
        let knobs = std::mem::take(&mut ready.knobs);
        let heard = |l: &mut Ledger| match l.heard(&base, knobs) {
            Heard::Stale if times < AGAIN => Some(l.again(base.generation)),
            Heard::Stale => Some(base.clone()),
            _ => {
                self.status.faults.tail.store(tail, Relaxed);
                l.rests(self.place);
                None
            }
        };
        match self.settings.with(heard) {
            None => Came::Next(Box::new(ready)),
            Some(base) if times < AGAIN => self.launch(base, times + 1),
            // Whatever played until now goes on, and nothing plays that does not fit.
            Some(base) => {
                let why = "its settings changed again and again while it was opened";
                self.status.fail(why);
                self.prep = Prep::Edited(base.generation, self.settings.edits(), Instant::now());
                Came::Nothing
            }
        }
    }
    /// The one that waited beside another plays from here on, and that one ends.
    fn change(&self, plays: &mut Option<Serving>, next: Serving) {
        let Some(old) = plays.replace(next) else {
            return;
        };
        // Without the thread that hands it over this does.
        let own = old.own.clone();
        if let Some(next) = lock(&own.next).take() {
            old.stop.store(RESTS, Relaxed);
            own.hand_over(next);
        }
        self.settings.with(|l| l.gone(own.generation, Last::Said));
        let window = self.status.hosts.load(Relaxed) && self.window.is_live();
        if window {
            self.lose(true);
        }
        old.rest(window.then(|| self.window.clone()));
    }
    /// Keeps a helper running for as long as somebody plays it.
    fn run(mut self, ends: &Arc<Ends>) {
        let (status, settings) = (self.status.clone(), self.settings.clone());
        let mut plays: Option<Serving> = None;
        // Who gets the same blocks until it is warm, the block that was the last one then and
        // since when.
        let mut next: Option<Serving> = None;
        let mut still = (0, Instant::now());
        let mut failed: Vec<Instant> = vec![];
        self.prepare();
        loop {
            let hosts = status.hosts.load(Relaxed);
            if (status.gone.load(Relaxed) || hosts && !self.window.is_live())
                && self.window.leave(&status, false)
            {
                // It has the last word, whether it was heard or not.
                if let Some(next) = next {
                    self.change(&mut plays, next);
                }
                if let Some(plays) = plays {
                    let own = plays.own.generation;
                    settings.with(|l| l.close(own));
                    let last = plays.close();
                    settings.with(|l| l.gone(own, last));
                }
                return;
            }
            if let Some(serving) = &plays
                && !hosts
                && status.able.load(Relaxed)
                && self.window.is_live()
            {
                let first = settings.with(|l| l.leads(serving.own.generation));
                self.window.claim(&status, first);
            }
            if settings.laid() != self.laid {
                // Nobody waits for one with settings that are over.
                if let (Some(old), Some(next)) = (&plays, next.take()) {
                    lock(&old.own.next).take();
                    let own = next.own.generation;
                    next.end();
                    settings.with(|l| l.gone(own, Last::Said));
                }
                self.prepare();
            }
            let mut fault = None;
            if let (Some(old), Some(new)) = (&plays, &next) {
                let now = status.now.load(Relaxed);
                if now != still.0 {
                    still = (now, Instant::now());
                }
                // While nothing plays there is nothing to hear.
                let rests = still.1.elapsed() > CALM;
                let mut waits = lock(&old.own.next);
                let over = waits.is_none();
                let bad = !matches!(new.look(), Goes::On);
                if let Some(next) = &mut *waits {
                    next.goes |= new.own.warm.load(Relaxed) || rests;
                }
                drop(waits);
                if over && let Some(new) = next.take() {
                    self.change(&mut plays, new);
                } else if bad && let Some(new) = next.take() {
                    lock(&old.own.next).take();
                    let own = new.own.generation;
                    new.end();
                    settings.with(|l| l.crash(own, "the plug-in crashed with its settings"));
                    fault = Some((State::Crashed, String::new()));
                }
            }
            match self.look() {
                Came::Nothing => {}
                Came::Next(ready) => {
                    let own = ready.base.generation;
                    // From its next block on the callback sends what this one cannot know.
                    status.helper.store(own, Relaxed);
                    let after = plays.as_ref();
                    if after.is_none() {
                        ends.catch_up(status.now.load(Relaxed));
                    }
                    let window = &self.window;
                    match Serving::begin(*ready, ends, after, &settings, &status, window) {
                        Ok(new) => {
                            still = (status.now.load(Relaxed), Instant::now());
                            match after {
                                Some(_) => next = Some(new),
                                None => plays = Some(new),
                            }
                            status.set(State::Running);
                            status.ready.store(true, Relaxed);
                        }
                        Err(e) => {
                            settings.with(|l| l.crash(own, "the plug-in cannot be heard"));
                            status.fail(e);
                            return status.set(State::Off);
                        }
                    }
                }
                Came::Late => match plays {
                    // It has to be opened again, and is heard until then.
                    Some(_) => settings.outdated.store(true, Relaxed),
                    None => return status.set(State::Changed),
                },
                Came::Failed(why) => fault = Some((State::Crashed, why)),
            }
            if let Some(serving) = &plays {
                let own = serving.own.generation;
                let look = serving.look();
                // It may have ended as the other one went on, or else that goes on now.
                if !matches!(look, Goes::On)
                    && let Some(next) = next.take()
                {
                    self.change(&mut plays, next);
                    continue;
                }
                match look {
                    // Nobody could say what this one changes, so it is replaced by one
                    // that can.
                    Goes::On if matches!(self.prep, Prep::Rests) => {
                        if settings.with(|l| l.is_orphan(own)) && !settings.outdated.load(Relaxed) {
                            self.prepare();
                        }
                    }
                    Goes::On => {}
                    Goes::Changed => {
                        status.set(State::Changed);
                        if let Some(serving) = plays.take() {
                            settings.with(|l| l.close(own));
                            let last = serving.close();
                            settings.with(|l| l.gone(own, last));
                        }
                        return;
                    }
                    bad => {
                        let (state, why) = match bad {
                            Goes::Hung => (State::Hung, "the plug-in did not answer any more"),
                            _ => (State::Crashed, "the plug-in crashed"),
                        };
                        status.set(state);
                        self.lose(false);
                        // It is started again, so nothing is over yet.
                        settings.with(|l| {
                            l.tries(self.place);
                            let since = "before it said its last settings";
                            l.crash(own, &format!("{why} {since}"));
                        });
                        if !plays.take().is_none_or(Serving::end) {
                            settings.with(|l| l.rests(self.place));
                            status.fail("a thread is stuck");
                            return status.set(State::Off);
                        }
                        fault = Some((state, String::new()));
                    }
                }
            }
            if let Some((state, why)) = fault {
                // One that could still say why has done so.
                let known = lock(&status.why).clone().filter(|_| why.is_empty());
                let known = known.unwrap_or_else(|| "it ended by itself".into());
                status.fail(if why.is_empty() { known } else { why });
                failed.retain(|t| t.elapsed() < WITHIN);
                failed.push(Instant::now());
                // Nobody goes on for ever with settings that are over.
                let old = |p: &mut Serving| p.own.laid != settings.laid();
                if failed.len() > TRIES
                    && let Some(old) = plays.take_if(old)
                {
                    settings.with(|l| l.gone(old.own.generation, Last::Said));
                    old.end();
                }
                if plays.is_some() {
                    // The one that is heard goes on, and is all that there is.
                    settings.with(|l| l.rests(self.place));
                } else {
                    status.set(state);
                    if failed.len() > TRIES {
                        status.set(State::Off);
                        settings.with(|l| l.rests(self.place));
                        self.lose(false);
                        while !status.again.swap(false, Relaxed) {
                            if self.window.leave(&status, false) {
                                return;
                            }
                            thread::sleep(Duration::from_millis(20));
                        }
                        failed.clear();
                    }
                    status.restarts.fetch_add(1, Relaxed);
                    self.prepare();
                }
            }
            thread::sleep(TICK);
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
    /// When the last one was started.
    last: Option<Instant>,
}
/// A plug-in that was opened, with the delay it said it has. Each place that
/// plays it gets a helper of its own.
pub struct Hosting {
    helper: Helper,
    id: String,
    rate: u32,
    latency: u32,
    /// Of the settings that it has, in frames.
    tail: AtomicU32,
    /// Controls that it left out, and settings that it has no place for.
    left: [usize; 2],
    /// What its key input is called, and whether that is there and has a source.
    key: Option<String>,
    keyed: bool,
    settings: Arc<Settings>,
    spare: Arc<Mutex<Spare>>,
    all: Mutex<Vec<Arc<Status>>>,
    faults: Arc<Faults>,
    places: AtomicU64,
    window: Arc<Window>,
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
        Self::open_again(helper, id, rate, (kept, false), BTreeMap::new())
    }
    /// The same for one that was open, with where its controls stood before anybody
    /// set them, and for one whose key input has a source.
    pub(crate) fn open_again(
        helper: Helper,
        id: &str,
        rate: u32,
        (kept, keyed): (&Foreign, bool),
        before: BTreeMap<u32, f64>,
    ) -> Result<Arc<Self>> {
        let settings = Settings::of_kept(kept);
        settings.with(|l| {
            l.set_before(before);
            l.keyed = keyed;
        });
        Self::open_with(helper, id, rate, settings)
    }
    fn open_with(helper: Helper, id: &str, rate: u32, settings: Settings) -> Result<Arc<Self>> {
        let base = settings.with(|l| l.base());
        let first = base.state.is_none();
        let mut ready = start(&helper, id, rate, base, (first, false), &|| Ok(()))?;
        let (knobs, saved) = (ready.knobs.clone(), ready.saved.take());
        let lost = settings.with(|l| {
            let lost = l.open(knobs, saved);
            // This is its own.
            ready.base = l.base();
            lost
        });
        Ok(Arc::new(Self {
            helper,
            id: id.into(),
            rate,
            latency: ready.latency,
            tail: ready.tail.into(),
            faults: Arc::new(Faults {
                tail: ready.tail.into(),
                ..Faults::default()
            }),
            left: [ready.omitted as usize, lost],
            keyed: ready.base.keyed && ready.key.is_some(),
            key: ready.key.clone(),
            settings: Arc::new(settings),
            spare: Arc::new(Mutex::new(Spare {
                ready: Some(ready),
                ..Spare::default()
            })),
            all: Mutex::default(),
            places: AtomicU64::new(0),
            window: Arc::default(),
        }))
    }
    /// Whether all that play it go on well.
    pub(crate) fn is_well(&self) -> bool {
        let runs = |s: &Arc<Status>| s.state() == State::Running;
        !self.is_outdated() && self.statuses().iter().all(runs)
    }
    /// Why one that was opened with other settings cannot go on in its place, if so.
    pub(crate) fn refuses(&self, ready: &Ready) -> Option<&'static str> {
        match () {
            () if ready.latency != self.latency => Some("it has another delay with them"),
            () if ready.key != self.key => Some("it has another key input with them"),
            () if !self.is_well() => Some("it does not play as it should"),
            () => None,
        }
    }
    /// It has these settings from now on. `ready` was opened with them, and takes over from
    /// whoever plays it. That plays until the other one has had as many blocks as the
    /// plug-in is late.
    pub(crate) fn lay(&self, mut ready: Ready, state: Arc<[u8]>, values: &Values) {
        let knobs = std::mem::take(&mut ready.knobs);
        self.tail.store(ready.tail, Relaxed);
        self.faults.tail.store(ready.tail, Relaxed);
        // Whoever looks for it has to find it.
        let mut spare = lock(&self.spare);
        ready.base = self.settings.with(|l| {
            l.lay(state, values.all(), knobs);
            l.base()
        });
        spare.last = Some(Instant::now());
        let old = spare.ready.replace(ready);
        drop(spare);
        // Its end takes a moment.
        thread::spawn(move || drop(old));
    }
    /// Opens the plug-in's own window, in the helper that plays it if one does. `events`
    /// tells what comes of it.
    pub fn show(&self, show: Show) {
        self.window.show(show);
        match self.is_outdated() {
            // It is opened again in a moment.
            true => self.window.wait(),
            false => self.seat(),
        }
    }
    /// Closes it. What plays goes on.
    pub fn hide(&self) {
        self.window.hide();
    }
    pub fn pane(&self) -> Pane {
        self.window.pane()
    }
    /// Whether it was asked for, and has not ended.
    pub fn is_shown(&self) -> bool {
        self.window.is_live()
    }
    /// An edit of this control in the window was refused.
    pub fn refuse(&self, id: u32) {
        self.window.refuse(id);
    }
    /// What has happened in the window since this was asked last, in order.
    pub fn events(&self) -> Vec<Event> {
        self.window.take()
    }
    /// If nobody who plays it can open the window, the helper that waits does.
    fn seat(&self) {
        let plays = |s: &Arc<Status>| {
            let bad = matches!(s.state(), State::Off | State::Changed);
            s.able.load(Relaxed) && !bad
        };
        if self.window.has_host() || self.statuses().iter().any(plays) {
            return;
        }
        let status = self.status(self.rate);
        let (to, asks) = RingBuffer::new(ROOM);
        let (answers, from) = RingBuffer::new(ROOM);
        status.put_down(to, from, (0, 0));
        if self.window.seat(&status) {
            self.keep(self.rate, Ends::new(asks, answers), &status);
        } else {
            status.ended.store(true, Relaxed);
        }
    }
    fn status(&self, rate: u32) -> Arc<Status> {
        let status = Arc::new(Status {
            faults: self.faults.clone(),
            able: (rate == self.rate).into(),
            ..Status::default()
        });
        lock(&self.all).push(status.clone());
        status
    }
    fn keep(&self, rate: u32, ends: Arc<Ends>, status: &Arc<Status>) {
        let keeper = Keeper {
            helper: self.helper.clone(),
            id: self.id.clone(),
            rate,
            latency: self.latency,
            settings: self.settings.clone(),
            status: status.clone(),
            // One for another rate is of no use here.
            spare: if rate == self.rate {
                self.spare.clone()
            } else {
                Arc::default()
            },
            place: self.places.fetch_add(1, Relaxed) + 1,
            prep: Prep::Rests,
            laid: 0,
            window: self.window.clone(),
        };
        let thread = thread::Builder::new().name("plug-in keeper".into());
        if thread.spawn(move || keeper.run(&ends)).is_err() {
            status.fail("the system starts no thread");
            status.set(State::Off);
        }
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
        self.settings.with(|l| l.knobs())
    }
    /// Whether it is open as one with a source for its key input has to be, or without.
    pub(crate) fn fits(&self, keyed: bool) -> bool {
        self.key.is_none() || self.keyed == keyed
    }
    /// What its key input is called, if it has one. Of several that is the first.
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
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
        self.settings.with(|l| l.edit(id, value))
    }
    /// All that were set, the last at the end. The others stand where they start.
    pub fn values(&self) -> Vec<(u32, f64)> {
        self.settings.with(|l| l.base()).values
    }
    /// Asks for the state of whoever plays it, and waits for it this long at most.
    /// Whatever comes of that, `note` has all that is known. Not for the thread of the
    /// audio.
    pub fn fetch(&self, wait: Duration) -> Result<()> {
        let until = Instant::now() + wait;
        let late = "the plug-in does not say its state in time";
        let request = self.ask(until).ok_or(late)?;
        match &request.wait(until, &|| Ok(())).ok_or(late)?.wrong {
            Some(why) => Err(why.clone().into()),
            None => Ok(()),
        }
    }
    /// Writes into it what the plug-in has by now, and waits for that.
    pub(crate) fn latest(&self, kept: &mut Foreign) -> std::result::Result<(), String> {
        self.fetch(HAND).map_err(|e| e.to_string())?;
        self.note(kept);
        Ok(())
    }
    pub(crate) fn ask(&self, until: Instant) -> Option<Request> {
        self.settings.ask(until)
    }
    /// What is known now, for whoever waits no longer.
    pub(crate) fn answer(&self, until: Instant) -> Option<Truth> {
        self.settings.answer(until)
    }
    /// Whether nobody could have anything to say, and nothing is wrong. Does not wait.
    pub(crate) fn is_quiet(&self) -> bool {
        self.settings.is_quiet()
    }
    /// The user goes on with what is known, although that may be old.
    pub(crate) fn accept(&self) {
        self.settings.with(|l| l.accept());
    }
    /// What was in trouble until another took over, which had only what was known.
    pub(crate) fn take_regrets(&self) -> Vec<String> {
        self.settings.with(|l| l.take_regrets())
    }
    /// What it has said last of its state.
    pub fn state(&self) -> Option<PluginState> {
        self.settings.with(|l| l.base()).state.map(PluginState)
    }
    /// Where a control stands, as far as anybody here knows.
    pub fn value(&self, knob: &Knob) -> f64 {
        let value = self.settings.with(|l| l.value(knob.id));
        value.unwrap_or(knob.now)
    }
    /// Sets the controls to these values. Those that were set but are not among
    /// them go back to where they stood before. If nobody knows that of one, nothing is
    /// done, and the plug-in has to be opened again.
    pub fn follow(&self, values: &Values) -> bool {
        self.settings.with(|l| l.follow(values))
    }
    /// Whether it has to be opened again, as it has another delay by now.
    pub fn is_outdated(&self) -> bool {
        self.settings.outdated.load(Relaxed)
    }
    pub(crate) fn absent(&self, values: &Values) -> Vec<(u32, f64)> {
        self.settings.with(|l| l.absent(values)).unwrap_or_default()
    }
    pub(crate) fn before(&self) -> BTreeMap<u32, f64> {
        self.settings.with(|l| l.before())
    }
    /// Notes in what a session keeps where the controls stand and what the plug-in
    /// has said last of its state.
    pub fn keep_in(&self, kept: &mut Foreign) {
        kept.values = self.values().into_iter().collect();
        self.note(kept);
    }
    /// Notes in it what the plug-in has said of its state, and what it has moved by itself.
    /// Returns whether that changed anything. Whoever else asks gets the same.
    pub fn note(&self, kept: &mut Foreign) -> bool {
        let mut any = self.settings.with(|l| l.note(kept));
        // Where those rest that are automated, if nobody has said that yet.
        let unknown = kept.automated.keys().copied();
        let unknown = unknown.filter(|id| kept.values.get(*id).is_none());
        let unknown = unknown.collect::<BTreeSet<_>>();
        if !unknown.is_empty() {
            for knob in self.knobs().iter().filter(|k| unknown.contains(&k.id)) {
                kept.values.found(knob.id, self.value(knob));
                any = true;
            }
        }
        any
    }
    /// How many blocks were heard without it so far, how often it has failed, and why the
    /// last time. Both only grow, also over places that are gone.
    pub(crate) fn faults(&self) -> (u64, u64, String) {
        let (times, why) = lock(&self.faults.last).clone();
        (self.faults.missed.load(Relaxed), times, why)
    }
    /// Seconds for which it rings on, as it told last. `Host::tail` is what it began with.
    pub fn rings(&self) -> f64 {
        seconds(self.faults.tail.load(Relaxed), self.rate)
    }
    /// One for each place where it plays now, the oldest first.
    pub fn statuses(&self) -> Vec<Arc<Status>> {
        let mut all = lock(&self.all);
        all.retain(|s| !s.ended.load(Relaxed));
        let plays = all.iter().filter(|s| !s.gone.load(Relaxed));
        plays.cloned().collect()
    }
    /// Has one wait that has the last settings, so that the next to play has them from its
    /// first block on. To be called now and then.
    pub fn tend(&self) {
        // It was asked for just as the one that played it left.
        if self.window.is_live() && !self.is_outdated() {
            self.seat();
        }
        let plays = !self.statuses().is_empty();
        let edits = self.settings.edits();
        let mut spare = lock(&self.spare);
        if spare.rests.0 != edits || spare.rests.1.is_none() {
            spare.rests = (edits, Some(Instant::now()));
        }
        // Another delay is known already, and this one will not be used.
        if spare.coming || self.is_outdated() {
            return;
        }
        let fits = |r: &Ready| self.settings.with(|l| l.fits(&r.base));
        let since = |t: Option<Instant>, long| t.is_none_or(|t| t.elapsed() >= long);
        // What the plug-in changes by itself is taken up at once, but for one that does so
        // all the time.
        let due = since(spare.rests.1, REST) || spare.last.is_none();
        let due = due && (!plays || since(spare.last, PAUSE));
        if due && !spare.ready.as_ref().is_some_and(fits) {
            spare.coming = true;
            drop(spare);
            self.refill();
        }
    }
    /// Starts the next one that waits. Without it the next to play starts late.
    fn refill(&self) {
        let (helper, id, rate) = (self.helper.clone(), self.id.clone(), self.rate);
        let (settings, latency) = (self.settings.clone(), self.latency);
        let faults = self.faults.clone();
        let spare = Arc::downgrade(&self.spare);
        let thread = thread::Builder::new().name("plug-in spare".into());
        let begun = thread.spawn(move || {
            let wanted = || match spare.strong_count() {
                0 => Err("nobody wants it any more".into()),
                _ => Ok(()),
            };
            let base = settings.with(|l| l.base());
            let ready = start(&helper, &id, rate, base, (false, false), &wanted).ok();
            if ready.as_ref().is_some_and(|r| r.latency != latency) {
                settings.outdated.store(true, Relaxed);
            }
            if let Some(ready) = &ready {
                // One with settings from before knows nothing of the tail of now.
                settings.with(|l| {
                    if l.fits(&ready.base) {
                        faults.tail.store(ready.tail, Relaxed);
                    }
                });
            }
            if let Some(spare) = spare.upgrade() {
                let mut spare = lock(&spare);
                (spare.coming, spare.last) = (false, Some(Instant::now()));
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
        self.window.hide();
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
        seconds(self.tail.load(Relaxed), self.rate)
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        Box::new(self.far(rate))
    }
}
/// One that is open for a key input while it should be without, or the other way round. What
/// plays goes on with it, and whoever can wait for the right one does.
pub(crate) struct Older {
    pub hosting: Arc<Hosting>,
    /// The right one is on its way.
    pub opens: bool,
}
impl Host for Older {
    fn latency(&self) -> usize {
        self.hosting.latency()
    }
    fn tail(&self) -> f64 {
        Host::tail(&*self.hosting)
    }
    fn opens(&self) -> bool {
        self.opens
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        let mut far = self.hosting.far(rate);
        far.old = true;
        Box::new(far)
    }
}
impl Hosting {
    fn far(&self, rate: u32) -> Far {
        // The helper with the window plays it, unless it does already.
        let seat = (rate == self.rate)
            .then(|| self.window.take_seat())
            .flatten();
        let left = seat.and_then(|s| {
            let left = lock(&s.left).take();
            left.map(|l| (l, s))
        });
        if let Some((Left { to, from, last }, status)) = left {
            let mut far = Far::new(to, from, status, LEAD, self.latency(), rate);
            far.keyed = self.keyed;
            far.go_on(last.0, last.1);
            return far;
        }
        let (to, asks) = RingBuffer::new(ROOM);
        let (answers, from) = RingBuffer::new(ROOM);
        let status = self.status(rate);
        let mut far = Far::new(to, from, status.clone(), LEAD, self.latency(), rate);
        far.keyed = self.keyed;
        self.keep(rate, Ends::new(asks, answers), &status);
        far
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
        let (from, back) = RingBuffer::new(ROOM);
        let (_to, asks) = RingBuffer::new(ROOM);
        let heard = Listener {
            laid: 0,
            ends: Ends::new(asks, from),
            lead: AtomicU64::new(0),
            needs: 0,
            warm: AtomicBool::new(false),
            last: AtomicU64::new(0),
            next: Mutex::default(),
            over: AtomicBool::new(false),
            owed: Owed::default(),
            settings: Arc::default(),
            status: Arc::default(),
            generation: 1,
            edit: 0,
            changed: AtomicBool::new(false),
            done: AtomicBool::new(false),
            window: Arc::default(),
        };
        for number in 0..4 {
            assert!(heard.owed.add(sent(number, Instant::now())));
        }
        let mut all = vec![];
        for answer in answers {
            answer.write(&mut all).unwrap();
        }
        hear(&mut &all[..], &mut Inbox::default(), &heard);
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
    fn whoever_is_late_is_seen_beside_one_that_was() {
        let faults = Arc::<Faults>::default();
        let status = || Status {
            faults: faults.clone(),
            ..Status::default()
        };
        let first = status();
        (0..9).for_each(|_| first.miss());
        drop(first);
        let before = faults.missed.load(Relaxed);
        let next = status();
        next.miss();
        next.fail("it has gone");
        // One that has gone takes nothing with it, so any new one counts.
        assert_eq!(
            (next.missed(), faults.missed.load(Relaxed)),
            (1, before + 1)
        );
        assert_eq!(*lock(&faults.last), (1, "it has gone".into()));
    }
    #[test]
    fn only_what_is_too_late_is_dropped_at_a_start() {
        let lead = LEAD as u64;
        for (now, first) in [(0, 0), (2, 0), (lead - 1, 0), (lead, 1), (lead + 3, 4)] {
            let (mut to, asks) = RingBuffer::new(ROOM);
            let (from, _back) = RingBuffer::new(ROOM);
            (0..10).for_each(|n| to.push(block(n, 0)).unwrap());
            let ends = Ends::new(asks, from);
            ends.catch_up(now);
            assert_eq!(lock(&ends.to).pop().unwrap().number, first, "{now}");
        }
    }
}
