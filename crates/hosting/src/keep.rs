//! Starts helpers, watches them, and starts them again.
use super::{
    Result,
    far::{Far, ROOM},
    wire::{Answer, Ask, BLOCK, Block, VERSION, greeted},
};
use brotools_engine::plugins::{Host, Hosted, Insert, Outside};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    ffi::OsString,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// How long a helper may take to be ready.
const READY: Duration = Duration::from_secs(10);
/// How long one may owe a block before it counts as hung.
const HUNG: Duration = Duration::from_secs(2);
/// How long the threads of one that has ended may still take.
const LEAVE: Duration = Duration::from_secs(2);
/// One that fails more often than this within that time stays off.
const TRIES: usize = 3;
const WITHIN: Duration = Duration::from_secs(60);
/// How often the threads look for work. They are not woken, as the callback
/// would have to call the system for that.
const LOOK: Duration = Duration::from_micros(500);
/// Blocks a plug-in has to be back in, one of which it takes to fill it.
pub const LEAD: usize = 12;

/// How a helper is started.
#[derive(Clone, Debug)]
pub struct Helper {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
}
impl Helper {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: vec![],
            env: vec![],
        }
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
    /// It wants another delay, for which playback has to be prepared again.
    Changed,
}
/// What a plug-in is up to. Anyone may read it at any time.
#[derive(Debug, Default)]
pub struct Status {
    state: AtomicU8,
    pub(crate) missed: AtomicU64,
    restarts: AtomicU32,
    /// Nobody plays it any more.
    pub(crate) gone: AtomicBool,
    again: AtomicBool,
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
    /// What is wrong, or was.
    pub fn told(&self) -> Option<String> {
        let missed = self.missed();
        let why = match self.state() {
            State::Running if missed == 0 => return None,
            State::Running => "The plug-in was late",
            State::Crashed => "The plug-in crashed and is started again",
            State::Hung => "The plug-in did not answer and is started again",
            State::Off => "The plug-in is off, as it failed too often",
            State::Changed => "The plug-in changed its delay. Start playback again to hear it",
        };
        let frames = missed.saturating_mul(BLOCK as u64);
        Some(format!("{why} · {frames} frames were heard without it"))
    }
}

/// The threads' ends of the rings.
struct Ends {
    to: Consumer<Block>,
    from: Producer<Block>,
}
/// How far a helper is behind.
#[derive(Default)]
struct Count {
    sent: AtomicU64,
    answered: AtomicU64,
}
type Reader = JoinHandle<Option<Producer<Block>>>;
/// A helper that is ready.
struct Ready {
    child: Child,
    ask: Option<ChildStdin>,
    latency: u32,
    /// Lets the reader go on to the audio.
    play: SyncSender<(Producer<Block>, Arc<Count>, Arc<AtomicBool>)>,
    reader: Option<Reader>,
}
impl Drop for Ready {
    fn drop(&mut self) {
        // It ends by itself once nobody asks any more, but not if it hangs.
        self.ask = None;
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(300) {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn start(helper: &Helper, id: &str, rate: u32) -> Result<Ready> {
    let mut command = Command::new(&helper.program);
    command.args(&helper.args).envs(helper.env.iter().cloned());
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    command.stderr(Stdio::null());
    #[cfg(windows)]
    {
        // It opens no console.
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", helper.program.display()))?;
    let (ask, answer) = (child.stdin.take(), child.stdout.take());
    let (say, ready) = sync_channel(1);
    let (play, begin) = sync_channel(1);
    let mut started = Ready {
        child,
        ask,
        latency: 0,
        play,
        reader: None,
    };
    let mut answer = answer.ok_or("no pipe from the helper")?;
    let read = move || {
        let first = greeted(&mut answer).and_then(|()| Answer::read(&mut answer));
        say.send(first).ok()?;
        let (from, count, changed) = begin.recv().ok()?;
        Some(hear(&mut answer, from, &count, &changed))
    };
    let reader = thread::Builder::new().name("plug-in answers".into());
    started.reader = Some(reader.spawn(read)?);
    let open = Ask::Open {
        version: VERSION,
        rate,
        id: id.into(),
    };
    // One that has ended already says why, if it could.
    let asked = open.write(started.ask.as_mut().ok_or("no pipe to the helper")?);
    match ready.recv_timeout(READY) {
        Ok(Ok(Answer::Ready { version, latency })) if version == VERSION => {
            asked?;
            started.latency = latency;
            Ok(started)
        }
        Ok(Ok(Answer::Ready { version, .. })) => {
            Err(format!("the helper speaks version {version}, not {VERSION}").into())
        }
        Ok(Ok(Answer::Refused(why))) => Err(why.into()),
        Ok(Ok(_)) => Err("the helper answers what nobody asked".into()),
        Ok(Err(e)) => Err(format!("the plug-in failed as it was opened: {e}").into()),
        Err(_) => {
            // It is of no use to ask it to leave.
            let _ = started.child.kill();
            Err("the plug-in does not open in time".into())
        }
    }
}
/// Passes on what comes back, until nothing does or it makes no sense.
fn hear(
    answer: &mut impl std::io::Read,
    mut from: Producer<Block>,
    count: &Count,
    changed: &AtomicBool,
) -> Producer<Block> {
    loop {
        match Answer::read(answer) {
            Ok(Answer::Audio(block)) => {
                // One with a sample that is no number counts as missing. Without
                // room it is too late anyway.
                if block.audio.iter().flatten().all(|x| x.is_finite()) {
                    let _ = from.push(block);
                }
                count.answered.fetch_add(1, Relaxed);
            }
            Ok(Answer::Latency(_)) => changed.store(true, Relaxed),
            _ => return from,
        }
    }
}
/// Passes on what the callback has, until told to stop.
fn say(
    mut ask: ChildStdin,
    mut to: Consumer<Block>,
    count: &Count,
    stop: &AtomicBool,
) -> Consumer<Block> {
    while !stop.load(Relaxed) {
        let owed = count.sent.load(Relaxed);
        let owed = owed.saturating_sub(count.answered.load(Relaxed));
        let Ok(block) = to.pop() else {
            thread::sleep(LOOK);
            continue;
        };
        // One that hangs is not sent more than it can take. That is late then.
        if owed >= ROOM as u64 {
            continue;
        }
        count.sent.fetch_add(1, Relaxed);
        if Ask::Audio(block).write(&mut ask).is_err() {
            break;
        }
    }
    to
}
/// Waits a while for a thread, and leaves it alone if it does not end.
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
/// Serves one helper until it fails or is no longer wanted. The rings come back
/// unless a thread is stuck with them.
fn serve(mut ready: Ready, ends: Ends, status: &Status) -> (State, Option<Ends>) {
    let count = Arc::<Count>::default();
    let (stop, changed) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
    let (Some(ask), Some(reader)) = (ready.ask.take(), ready.reader.take()) else {
        return (State::Off, None);
    };
    let Ends { to, from } = ends;
    if ready
        .play
        .send((from, count.clone(), changed.clone()))
        .is_err()
    {
        return (State::Off, None);
    }
    let writer = {
        let (count, stop) = (count.clone(), stop.clone());
        let writer = thread::Builder::new().name("plug-in asks".into());
        writer.spawn(move || say(ask, to, &count, &stop))
    };
    let Ok(writer) = writer else {
        return (State::Off, None);
    };
    let (mut answered, mut since) = (0, Instant::now());
    let end = loop {
        thread::sleep(Duration::from_millis(2));
        let now = count.answered.load(Relaxed);
        if now != answered || now >= count.sent.load(Relaxed) {
            (answered, since) = (now, Instant::now());
        }
        if status.gone.load(Relaxed) {
            break State::Running;
        }
        if changed.load(Relaxed) {
            break State::Changed;
        }
        let ended = !matches!(ready.child.try_wait(), Ok(None));
        if ended || reader.is_finished() || writer.is_finished() {
            break State::Crashed;
        }
        if since.elapsed() > HUNG {
            break State::Hung;
        }
    };
    status.set(end);
    stop.store(true, Relaxed);
    // Both threads can be at a pipe that only its end lets go of.
    if end != State::Running {
        let _ = ready.child.kill();
    }
    let to = join(writer);
    drop(ready);
    let from = join(reader).flatten();
    let ends = to.zip(from).map(|(to, from)| Ends { to, from });
    (end, ends)
}
struct Keeper {
    helper: Helper,
    id: String,
    rate: u32,
    latency: u32,
    status: Arc<Status>,
}
impl Keeper {
    /// Keeps a helper running for as long as somebody plays it.
    fn run(self, mut ready: Option<Ready>, mut ends: Ends) {
        let status = &*self.status;
        let mut failed: Vec<Instant> = vec![];
        loop {
            let next = match ready.take() {
                Some(ready) => Ok(ready),
                None => start(&self.helper, &self.id, self.rate),
            };
            if let Ok(next) = next {
                if next.latency != self.latency {
                    return status.set(State::Changed);
                }
                // What waited for it is late by now.
                while ends.to.pop().is_ok() {}
                status.set(State::Running);
                let (end, back) = serve(next, ends, status);
                let Some(back) = back else {
                    return status.set(State::Off);
                };
                ends = back;
                if matches!(end, State::Changed | State::Running) {
                    return;
                }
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

/// A plug-in that was opened, with the delay it said it has. Each place that
/// plays it gets a helper of its own.
pub struct Hosting {
    helper: Helper,
    id: String,
    rate: u32,
    latency: u32,
    /// One that waits, so that playback can begin at once.
    spare: Arc<Mutex<Option<Ready>>>,
    all: Mutex<Vec<Arc<Status>>>,
}
impl Hosting {
    /// Takes as long as the plug-in takes to open, but not forever.
    pub fn open(helper: Helper, id: &str, rate: u32) -> Result<Arc<Self>> {
        let ready = start(&helper, id, rate)?;
        Ok(Arc::new(Self {
            helper,
            id: id.into(),
            rate,
            latency: ready.latency,
            spare: Arc::new(Mutex::new(Some(ready))),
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
    /// One for each place where it plays now, the oldest first.
    pub fn statuses(&self) -> Vec<Arc<Status>> {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|s| !s.gone.load(Relaxed));
        all.clone()
    }
}
impl Hosting {
    /// Starts the next one that waits. Without it the next to play starts late.
    fn refill(&self) {
        let (helper, id, rate) = (self.helper.clone(), self.id.clone(), self.rate);
        let spare = Arc::downgrade(&self.spare);
        let thread = thread::Builder::new().name("plug-in spare".into());
        let _ = thread.spawn(move || {
            let Ok(ready) = start(&helper, &id, rate) else {
                return;
            };
            if let Some(spare) = spare.upgrade() {
                let mut spare = spare.lock().unwrap_or_else(PoisonError::into_inner);
                spare.get_or_insert(ready);
            }
        });
    }
}
impl Host for Hosting {
    fn latency(&self) -> usize {
        LEAD * BLOCK + self.latency as usize
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        let (to, asks) = RingBuffer::new(ROOM);
        let (answers, from) = RingBuffer::new(ROOM);
        let status = Arc::<Status>::default();
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|s| !s.gone.load(Relaxed));
        all.push(status.clone());
        drop(all);
        let far = Far::new(to, from, status.clone(), LEAD, self.latency());
        let mut spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = spare.take();
        drop(spare);
        self.refill();
        let keeper = Keeper {
            helper: self.helper.clone(),
            id: self.id.clone(),
            rate,
            latency: self.latency,
            status: status.clone(),
        };
        let ready = ready.filter(|_| rate == self.rate);
        let ends = Ends {
            to: asks,
            from: answers,
        };
        let thread = thread::Builder::new().name("plug-in keeper".into());
        if thread.spawn(move || keeper.run(ready, ends)).is_err() {
            status.set(State::Off);
        }
        Box::new(far)
    }
}
