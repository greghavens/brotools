//! Starts helpers, watches them, and starts them again.
use super::{
    Result,
    far::{Back, Far, ROOM},
    wire::{Answer, Ask, BLOCK, Block, Knob, STATE, Saved, TEXT, VERSION, greeted},
};
use brotools_engine::plugins::{Foreign, Host, Hosted, Insert, Outside, State as PluginState};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// How long a helper may take to be ready.
const READY: Duration = Duration::from_secs(10);
/// How long one may owe any block before it counts as hung.
const HUNG: Duration = Duration::from_secs(2);
/// How long the threads of one that has ended may still take.
/// How long the next to play waits for the state of the last.
const HAND: Duration = Duration::from_millis(400);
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
    /// It has no console of its own, and nobody hears what it prints.
    pub(crate) fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args).envs(self.env.iter().cloned());
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command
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
    /// The block that the callback fills.
    pub(crate) now: AtomicU64,
    /// Nobody plays it any more.
    pub(crate) gone: AtomicBool,
    /// Its helper has said all that it will.
    ended: AtomicBool,
    again: AtomicBool,
    /// The last time that the state of the plug-in was asked for.
    wanted: AtomicU64,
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

/// The state that a plug-in has said last.
#[derive(Default)]
struct Kept {
    state: Option<Arc<[u8]>>,
    /// Counts the states.
    version: u64,
    /// The last request that was answered, and why the plug-in could not.
    answered: u64,
    failed: Option<String>,
}
/// Where the controls of a plug-in stand that were set, and its state. Every
/// helper gets them all, so one that is started again goes on as it was. What was
/// set counts more than what the state says of it.
#[derive(Default)]
pub(crate) struct Settings {
    kept: Mutex<Kept>,
    said: Condvar,
    /// Counts the requests for a state.
    asks: AtomicU64,
    /// Each with the change that it came with.
    values: Mutex<BTreeMap<u32, (f64, u64)>>,
    /// Counts the changes.
    changes: AtomicU64,
}
impl Settings {
    pub(crate) fn of(kept: &Foreign) -> Arc<Self> {
        let own = Self::default();
        own.kept().state = kept.state.as_ref().map(|s| s.0.clone());
        kept.values
            .iter()
            .for_each(|(id, value)| own.set(*id, *value));
        Arc::new(own)
    }
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// The state and its version.
    pub(crate) fn state(&self) -> (Option<Arc<[u8]>>, u64) {
        let kept = self.kept();
        (kept.state.clone(), kept.version)
    }
    /// Takes what a plug-in says. One that cannot say it leaves what was there.
    fn keep(&self, number: u64, saved: Saved) {
        let mut kept = self.kept();
        kept.failed = match saved {
            Saved::Nothing => None,
            Saved::State(state) => {
                if kept.state.as_ref() != Some(&state) {
                    kept.state = Some(state);
                    kept.version += 1;
                }
                None
            }
            Saved::Failed(why) => Some(why),
        };
        kept.answered = kept.answered.max(number);
        self.said.notify_all();
    }
    /// Waits for the answer to this request.
    fn wait(&self, number: u64, wait: Duration) -> Result<()> {
        let waits = |kept: &mut Kept| kept.answered < number;
        let done = self.said.wait_timeout_while(self.kept(), wait, waits);
        let (kept, time) = done.unwrap_or_else(PoisonError::into_inner);
        match &kept.failed {
            _ if time.timed_out() => Err("the plug-in does not say its state in time".into()),
            Some(why) => Err(why.clone().into()),
            None => Ok(()),
        }
    }
    fn all(&self) -> MutexGuard<'_, BTreeMap<u32, (f64, u64)>> {
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn set(&self, id: u32, value: f64) {
        let mut all = self.all();
        let change = self.changes.load(Relaxed) + 1;
        all.insert(id, (value, change));
        self.changes.store(change, Relaxed);
    }
    /// What was set behind this change, and the last change by now.
    fn since(&self, change: u64) -> (Vec<(u32, f64)>, u64) {
        let all = self.all();
        let new = all.iter().filter(|(_, v)| v.1 > change);
        let new = new.map(|(&id, v)| (id, v.0)).collect();
        (new, self.changes.load(Relaxed))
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
/// What a helper has not answered yet, in order. The callback never sees it.
#[derive(Default)]
pub(crate) struct Owed(Mutex<VecDeque<Sent>>);
impl Owed {
    fn all(&self) -> MutexGuard<'_, VecDeque<Sent>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Notes one that is sent next, unless too many are on their way.
    fn add(&self, sent: Sent) -> bool {
        let mut all = self.all();
        let room = all.len() < ROOM;
        if room {
            all.push_back(sent);
        }
        room
    }
    /// The next answer, if it is to what was asked first.
    fn settle(&self, block: Block) -> Option<Back> {
        let sent = self.all().pop_front()?;
        let fits = (sent.number, sent.turn) == (block.number, block.turn);
        fits.then_some(Back {
            block,
            from: sent.from,
        })
    }
    /// How long the oldest has been waited for.
    fn age(&self) -> Duration {
        let all = self.all();
        all.front().map_or(Duration::ZERO, |s| s.at.elapsed())
    }
}
type Reader = JoinHandle<Option<Producer<Back>>>;
/// Who hears the answers of a helper.
pub(crate) enum Ear {
    /// The callback, by way of its ring.
    Ring(Producer<Back>, Arc<Owed>, Arc<AtomicBool>),
    /// Somebody who waits for each. It ends with the helper.
    Straight(SyncSender<Answer>),
}
/// A helper that is ready.
pub(crate) struct Ready {
    child: Child,
    pub(crate) ask: Option<ChildStdin>,
    pub(crate) latency: u32,
    pub(crate) tail: u32,
    knobs: Vec<Knob>,
    /// The last change of the settings that it has, and the version of its state.
    change: u64,
    version: u64,
    /// Lets the reader go on to the audio.
    pub(crate) play: SyncSender<Ear>,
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
/// `first` asks for its state too, as nobody knows it yet.
pub(crate) fn start(
    helper: &Helper,
    id: &str,
    rate: u32,
    settings: &Arc<Settings>,
    first: bool,
) -> Result<Ready> {
    let ((state, version), (values, change)) = (settings.state(), settings.since(0));
    // Neither would arrive whole.
    if id.len() > TEXT {
        return Err("the name of the plug-in and its file is too long".into());
    }
    if state.as_ref().is_some_and(|s| s.len() > STATE) {
        return Err("the state of the plug-in is too large".into());
    }
    let mut child = helper
        .command()
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", helper.program.display()))?;
    let (ask, answer) = (child.stdin.take(), child.stdout.take());
    let (say, ready) = sync_channel(2);
    let (play, begin) = sync_channel(1);
    let mut started = Ready {
        child,
        ask: None,
        latency: 0,
        tail: 0,
        knobs: vec![],
        change,
        version,
        play,
        reader: None,
    };
    let mut answer = answer.ok_or("no pipe from the helper")?;
    let own = settings.clone();
    let read = move || {
        let said = greeted(&mut answer).and_then(|()| Answer::read(&mut answer));
        let more = first && matches!(said, Ok(Answer::Ready { .. }));
        say.send(said).ok()?;
        if more {
            say.send(Answer::read(&mut answer)).ok()?;
        }
        match begin.recv().ok()? {
            Ear::Ring(from, owed, changed) => Some(hear(&mut answer, from, &owed, &changed, &own)),
            Ear::Straight(to) => {
                while let Ok(next) = Answer::read(&mut answer) {
                    if to.send(next).is_err() {
                        break;
                    }
                }
                None
            }
        }
    };
    let reader = thread::Builder::new().name("plug-in answers".into());
    started.reader = Some(reader.spawn(read)?);
    let open = Ask::Open {
        version: VERSION,
        rate,
        id: id.into(),
        state,
        values,
    };
    // It can be more than a pipe holds, and a helper may never read it.
    let mut ask = ask.ok_or("no pipe to the helper")?;
    let asker = thread::Builder::new().name("plug-in opens".into());
    let asker = asker.spawn(move || {
        let asked = open.write(&mut ask);
        let asked = asked.and_then(|()| match first {
            true => Ask::Save(0).write(&mut ask),
            false => Ok(()),
        });
        (ask, asked)
    })?;
    // One that has ended already says why, if it could.
    match ready.recv_timeout(READY) {
        Ok(Ok(Answer::Ready {
            version,
            latency,
            tail,
            knobs,
        })) if version == VERSION => {
            let (ask, asked) = join(asker).ok_or("the helper does not listen")?;
            started.ask = Some(ask);
            asked?;
            (started.latency, started.tail, started.knobs) = (latency, tail, knobs);
        }
        Ok(Ok(Answer::Ready { version, .. })) => {
            return Err(format!("the helper speaks version {version}, not {VERSION}").into());
        }
        Ok(Ok(Answer::Refused(why))) => return Err(why.into()),
        Ok(Ok(_)) => return Err("the helper answers what nobody asked".into()),
        Ok(Err(e)) => return Err(format!("the plug-in failed as it was opened: {e}").into()),
        Err(_) => {
            // It is of no use to ask it to leave.
            let _ = started.child.kill();
            return Err("the plug-in does not open in time".into());
        }
    }
    if first {
        match ready.recv_timeout(READY) {
            Ok(Ok(Answer::Saved(_, saved))) => {
                settings.keep(0, saved);
                // It is its own.
                started.version = settings.state().1;
            }
            Ok(Ok(_)) => return Err("the helper answers what nobody asked".into()),
            Ok(Err(e)) => return Err(format!("the plug-in failed to say its state: {e}").into()),
            Err(_) => {
                let _ = started.child.kill();
                return Err("the plug-in does not say its state in time".into());
            }
        }
    }
    Ok(started)
}
/// Passes on what comes back, until nothing does or it makes no sense.
fn hear(
    answer: &mut impl std::io::Read,
    mut from: Producer<Back>,
    owed: &Owed,
    changed: &AtomicBool,
    settings: &Settings,
) -> Producer<Back> {
    loop {
        match Answer::read(answer) {
            Ok(Answer::Audio(block)) => {
                let Some(back) = owed.settle(block) else {
                    return from;
                };
                // One with a sample that is no number counts as missing. Without
                // room it is too late anyway.
                if block.audio.iter().flatten().all(|x| x.is_finite()) {
                    let _ = from.push(back);
                }
            }
            Ok(Answer::Saved(number, saved)) => settings.keep(number, saved),
            Ok(Answer::Latency(_)) => {
                changed.store(true, Relaxed);
                // Audio from here on would be in another place than was prepared
                // for. The keeper ends the helper, and with it this.
                while Answer::read(answer).is_ok() {}
                return from;
            }
            _ => return from,
        }
    }
}
/// Passes on what the callback has, and what is set behind the change and the
/// version that the helper has, until told to stop.
fn say(
    mut ask: ChildStdin,
    mut to: Consumer<Block>,
    owed: &Owed,
    stop: &AtomicBool,
    settings: &Settings,
    status: &Status,
    (mut change, version): (u64, u64),
) -> Consumer<Block> {
    // One that waited has a state from before. The new one says of the controls
    // what it likes, so they follow all.
    let (state, last) = settings.state();
    if let Some(state) = state.filter(|_| last != version) {
        if Ask::Load(state).write(&mut ask).is_err() {
            return to;
        }
        change = 0;
    }
    let mut wanted = 0;
    // The first without a gap, and the one that would go on from there.
    let mut run = None;
    while !stop.load(Relaxed) {
        if settings.changes.load(Relaxed) != change {
            let (new, last) = settings.since(change);
            let mut new = new.into_iter().map(|(id, value)| Ask::Set(id, value));
            if new.any(|a| a.write(&mut ask).is_err()) {
                break;
            }
            change = last;
        }
        let last = status.wanted.load(Relaxed);
        if last != std::mem::replace(&mut wanted, last) && Ask::Save(last).write(&mut ask).is_err()
        {
            break;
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
fn serve(
    mut ready: Ready,
    ends: Ends,
    status: &Arc<Status>,
    settings: &Arc<Settings>,
) -> (State, Option<Ends>) {
    let owed = Arc::<Owed>::default();
    let (stop, changed) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
    let (Some(ask), Some(reader)) = (ready.ask.take(), ready.reader.take()) else {
        return (State::Off, None);
    };
    let Ends { to, from } = ends;
    if ready
        .play
        .send(Ear::Ring(from, owed.clone(), changed.clone()))
        .is_err()
    {
        return (State::Off, None);
    }
    let writer = {
        let (owed, stop) = (owed.clone(), stop.clone());
        let writer = thread::Builder::new().name("plug-in asks".into());
        let (settings, status) = (settings.clone(), status.clone());
        let has = (ready.change, ready.version);
        writer.spawn(move || say(ask, to, &owed, &stop, &settings, &status, has))
    };
    let Ok(writer) = writer else {
        return (State::Off, None);
    };
    let end = loop {
        thread::sleep(Duration::from_millis(2));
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
        if owed.age() > HUNG {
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
    settings: Arc<Settings>,
    status: Arc<Status>,
    /// The place that began to play it before this one.
    before: Option<Arc<Status>>,
}
impl Drop for Keeper {
    fn drop(&mut self) {
        self.status.ended.store(true, Relaxed);
    }
}
impl Keeper {
    /// This one goes on where that has got to, as far as it says so in time.
    fn take_over(&mut self) {
        let Some(before) = self.before.take() else {
            return;
        };
        if self.settings.state().0.is_none() || before.state() != State::Running {
            return;
        }
        if !before.gone.load(Relaxed) {
            let number = self.settings.asks.fetch_add(1, Relaxed) + 1;
            before.wanted.store(number, Relaxed);
            // Without an answer the last one counts.
            let _ = self.settings.wait(number, HAND);
            return;
        }
        let since = Instant::now();
        while !before.ended.load(Relaxed) && since.elapsed() < HAND {
            thread::sleep(Duration::from_millis(1));
        }
    }
    /// Keeps a helper running for as long as somebody plays it.
    fn run(mut self, mut ready: Option<Ready>, mut ends: Ends) {
        self.take_over();
        let status = &self.status;
        let mut failed: Vec<Instant> = vec![];
        loop {
            let next = match ready.take() {
                Some(ready) => Ok(ready),
                None => start(&self.helper, &self.id, self.rate, &self.settings, false),
            };
            if let Ok(next) = next {
                if next.latency != self.latency {
                    return status.set(State::Changed);
                }
                ends.catch_up(status.now.load(Relaxed));
                status.set(State::Running);
                let (end, back) = serve(next, ends, status, &self.settings);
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

/// Of a tail in frames.
pub(crate) fn seconds(tail: u32, rate: u32) -> f64 {
    match tail {
        u32::MAX => f64::INFINITY,
        n => f64::from(n) / f64::from(rate),
    }
}
/// One that waits, so that playback can begin at once.
struct Spare<T> {
    ready: Option<T>,
    /// The next is being started.
    coming: bool,
}
impl<T> Spare<T> {
    /// The one that waits, and whether another has to be started.
    fn take(&mut self) -> (Option<T>, bool) {
        (
            self.ready.take(),
            !std::mem::replace(&mut self.coming, true),
        )
    }
    fn came(&mut self, ready: Option<T>) {
        (self.ready, self.coming) = (ready, false);
    }
}
fn came<T>(spare: &Mutex<Spare<T>>, ready: Option<T>) {
    let mut spare = spare.lock().unwrap_or_else(PoisonError::into_inner);
    spare.came(ready);
}
/// A plug-in that was opened, with the delay it said it has. Each place that
/// plays it gets a helper of its own.
pub struct Hosting {
    helper: Helper,
    id: String,
    rate: u32,
    latency: u32,
    tail: f64,
    knobs: Vec<Knob>,
    settings: Arc<Settings>,
    last: Mutex<Option<Arc<Status>>>,
    spare: Arc<Mutex<Spare<Ready>>>,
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
        Self::open_with(helper, id, rate, values, None)
    }
    /// One that a session has kept, with its controls and its state. If it cannot
    /// take them back it does not open, and what the session has stays as it is.
    pub fn open_kept(helper: Helper, id: &str, rate: u32, kept: &Foreign) -> Result<Arc<Self>> {
        let values = kept.values.iter().map(|(id, value)| (*id, *value));
        let state = kept.state.as_ref().map(|s| s.0.clone());
        Self::open_with(helper, id, rate, &values.collect::<Vec<_>>(), state)
    }
    fn open_with(
        helper: Helper,
        id: &str,
        rate: u32,
        values: &[(u32, f64)],
        state: Option<Arc<[u8]>>,
    ) -> Result<Arc<Self>> {
        let settings = Arc::<Settings>::default();
        let first = state.is_none();
        settings.kept().state = state;
        let sound = values.iter().filter(|v| v.1.is_finite());
        sound.for_each(|&(id, value)| settings.set(id, value));
        let mut ready = start(&helper, id, rate, &settings, first)?;
        Ok(Arc::new(Self {
            helper,
            id: id.into(),
            rate,
            latency: ready.latency,
            tail: seconds(ready.tail, rate),
            knobs: std::mem::take(&mut ready.knobs),
            settings,
            spare: Arc::new(Mutex::new(Spare {
                ready: Some(ready),
                coming: false,
            })),
            all: Mutex::default(),
            last: Mutex::default(),
        }))
    }
    /// The insert that plays it.
    pub fn insert(self: &Arc<Self>) -> Insert {
        Insert {
            outside: Some(Hosted(self.clone())),
            ..Insert::new("outside")
        }
    }
    /// All its controls, as it told of them when it was opened.
    pub fn knobs(&self) -> &[Knob] {
        &self.knobs
    }
    /// Sets one, wherever it plays, and returns the value that it can have. What
    /// it changes is heard within a few blocks.
    pub fn set(&self, id: u32, value: f64) -> Result<f64> {
        let knob = self.knobs.iter().find(|k| k.id == id);
        let knob = knob.ok_or("the plug-in has no such control")?;
        if knob.kind.shows {
            return Err(format!("{} only shows something", knob.name).into());
        }
        let value = knob.fits(value);
        self.settings.set(id, value);
        Ok(value)
    }
    /// All that were set, by their numbers. The others stand where they start.
    pub fn values(&self) -> Vec<(u32, f64)> {
        self.settings.since(0).0
    }
    /// Asks the plug-in for its state where it plays, and waits for it this long at
    /// most. If that fails, `keep_in` still has the one from before. Not for the
    /// thread of the audio.
    pub fn fetch(&self, wait: Duration) -> Result<()> {
        match self.ask()? {
            Some(number) => self.settings.wait(number, wait),
            None => Ok(()),
        }
    }
    /// Only asks. None where it does not play, since nothing can have changed.
    pub(crate) fn ask(&self) -> Result<Option<u64>> {
        let Some(status) = self.statuses().pop() else {
            return Ok(None);
        };
        if matches!(status.state(), State::Off | State::Changed) {
            return Err("the plug-in does not run".into());
        }
        let number = self.settings.asks.fetch_add(1, Relaxed) + 1;
        status.wanted.store(number, Relaxed);
        Ok(Some(number))
    }
    pub(crate) fn wait(&self, number: u64, wait: Duration) -> Result<()> {
        self.settings.wait(number, wait)
    }
    /// What it has said last of its state.
    pub fn state(&self) -> Option<PluginState> {
        self.settings.state().0.map(PluginState)
    }
    /// Where a control stands, as far as anybody here has moved it.
    pub fn value(&self, knob: &Knob) -> f64 {
        let set = self.settings.all().get(&knob.id).map(|v| v.0);
        set.unwrap_or(knob.now)
    }
    /// Sets the controls to these values. Those that were set but are not among
    /// them go back to where they stood at first.
    pub fn follow(&self, values: &BTreeMap<u32, f64>) {
        for knob in self.knobs.iter().filter(|k| !k.kind.shows) {
            let now = self.value(knob);
            let want = values.get(&knob.id).map_or(knob.now, |v| knob.fits(*v));
            if now != want {
                self.settings.set(knob.id, want);
            }
        }
    }
    /// Notes in what a session keeps where the controls stand and what the plug-in
    /// has said last of its state.
    pub fn keep_in(&self, kept: &mut Foreign) {
        kept.values = self.values().into_iter().collect();
        if let (Some(state), _) = self.settings.state() {
            kept.state = Some(PluginState(state));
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
        let settings = self.settings.clone();
        let spare = Arc::downgrade(&self.spare);
        let thread = thread::Builder::new().name("plug-in spare".into());
        let begun = thread.spawn(move || {
            let ready = start(&helper, &id, rate, &settings, false).ok();
            if let Some(spare) = spare.upgrade() {
                came(&spare, ready);
            }
        });
        if begun.is_err() {
            came(&self.spare, None);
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
        let status = Arc::<Status>::default();
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|s| !s.gone.load(Relaxed));
        all.push(status.clone());
        drop(all);
        let last = self.last.lock();
        let before = last
            .unwrap_or_else(PoisonError::into_inner)
            .replace(status.clone());
        let far = Far::new(to, from, status.clone(), LEAD, self.latency());
        // One for another rate is of no use here.
        let (ready, refill) = if rate == self.rate {
            let spare = self.spare.lock();
            spare.unwrap_or_else(PoisonError::into_inner).take()
        } else {
            (None, false)
        };
        if refill {
            self.refill();
        }
        let keeper = Keeper {
            helper: self.helper.clone(),
            id: self.id.clone(),
            rate,
            latency: self.latency,
            settings: self.settings.clone(),
            status: status.clone(),
            before,
        };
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
    /// How many of these answers are passed on, to blocks 0 to 3 of turn 0, and
    /// whether another delay was told.
    fn passed(answers: &[Answer]) -> (usize, bool) {
        let owed = Owed::default();
        for number in 0..4 {
            let at = Instant::now();
            assert!(owed.add(Sent {
                number,
                turn: 0,
                from: 0,
                at
            }));
        }
        let mut all = vec![];
        for answer in answers {
            answer.write(&mut all).unwrap();
        }
        let (from, back) = RingBuffer::new(ROOM);
        let changed = AtomicBool::default();
        hear(&mut &all[..], from, &owed, &changed, &Settings::default());
        (back.slots(), changed.load(Relaxed))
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
    fn a_state_that_cannot_be_said_leaves_the_last() {
        let settings = Settings::default();
        let state = |n: u8| Saved::State([n].into());
        settings.keep(0, state(1));
        assert_eq!(settings.state(), (Some([1].into()), 1));
        settings.keep(1, state(1));
        assert_eq!(settings.state().1, 1, "it is the same");
        settings.keep(2, Saved::Failed("full".into()));
        settings.keep(3, Saved::Nothing);
        assert_eq!(settings.state(), (Some([1].into()), 1));
        settings.keep(4, Saved::Failed("full".into()));
        let short = Duration::from_millis(1);
        assert_eq!(settings.wait(4, short).unwrap_err().to_string(), "full");
        settings.keep(0, state(2));
        assert_eq!(settings.state(), (Some([2].into()), 2));
        assert!(settings.wait(4, short).is_ok());
        let late = settings.wait(5, short).unwrap_err().to_string();
        assert!(late.contains("in time"));
    }
    #[test]
    fn the_oldest_says_how_long_it_is_owed() {
        let (owed, now) = (Owed::default(), Instant::now());
        assert_eq!(owed.age(), Duration::ZERO);
        for (number, ago) in [(0, 9), (1, 5), (2, 0)] {
            assert!(owed.add(Sent {
                number,
                turn: 0,
                from: 0,
                at: now.checked_sub(Duration::from_secs(ago)).unwrap(),
            }));
        }
        assert!(owed.age() >= Duration::from_secs(9));
        // An answer to the first leaves the second, which waits long enough too.
        assert!(owed.settle(block(0, 0)).is_some());
        let age = owed.age();
        assert!(age > HUNG && age < Duration::from_secs(8), "{age:?}");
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
    #[test]
    fn only_one_spare_is_started_at_a_time() {
        let mut spare = Spare {
            ready: Some(1),
            coming: false,
        };
        assert_eq!(spare.take(), (Some(1), true));
        assert_eq!(spare.take(), (None, false));
        assert_eq!(spare.take(), (None, false));
        // After one that could not be started, the next is tried again.
        spare.came(None);
        assert_eq!(spare.take(), (None, true));
        spare.came(Some(2));
        assert_eq!(spare.take(), (Some(2), true));
    }
}
