//! Control surfaces: their threads, what their controls do to the session, and
//! the Peripherals window that sets them up.
use super::{riding::Hand, *};
use brotools_engine::{PanSide, Track};
use brotools_surface::{
    Button, Counter, Driver, Event, Midi, Names, Pair, Ports, Pot, Profile, Protocol, State,
    StripKey, Target, Tcp, Udp, Wheel, built_in,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::AtomicBool,
    mpsc::{Receiver, Sender, TryRecvError, channel},
};

#[path = "surface_knobs.rs"]
mod knobs;
#[path = "preamps.rs"]
mod preamps;

const MOST: usize = 8;
/// Of a gesture that waits for the window.
const MOST_BYTES: usize = 1 << 14;
/// Events of one desk in a frame.
const AT_ONCE: usize = 64;
/// A knob has no touch sensor. Its moves join into one edit until it rests.
pub(super) const REST: Duration = Duration::from_millis(600);
/// How long a winding button is down before it goes on, like on the screen.
const HOLD: Duration = Duration::from_millis(400);
/// Without an answer from the session for this long, the last state is shown.
const PATIENCE: Duration = Duration::from_millis(500);

#[path = "teaching.rs"]
mod teaching;

#[derive(Default)]
struct Board {
    /// Batches of events the state already includes.
    applied: u64,
    state: Arc<State>,
    errors: Vec<Option<String>>,
    /// Goes up with every way into and out of teaching, so it is odd meanwhile. The unit
    /// controls nothing then.
    turn: u64,
    /// The gesture that is waited for, or zero. What the unit sends is for that alone.
    gesture: u64,
    /// The last one that the thread has begun with.
    taken: u64,
    /// None if that is not whole.
    bytes: Option<Vec<u8>>,
    /// What it was taught, to go on with.
    fresh: Option<Profile>,
}
fn open(board: &Mutex<Board>) -> MutexGuard<'_, Board> {
    board.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One surface on a thread of its own, because ports can be slow.
struct Worker {
    events: Receiver<Vec<Event>>,
    /// The batch that is worked off.
    batch: std::collections::VecDeque<Event>,
    heard: u64,
    board: Arc<Mutex<Board>>,
    stop: Arc<AtomicBool>,
}
impl Worker {
    fn start<P: Ports + Send + 'static>(
        ports: P,
        profile: &Profile,
        pairs: Vec<Pair>,
        ctx: egui::Context,
    ) -> Result<Self> {
        let units = pairs.len();
        let driver = Driver::new(ports, profile, pairs)?;
        let (send, events) = channel();
        let board = Arc::new(Mutex::new(Board::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (theirs, ended) = (board.clone(), stop.clone());
        std::thread::Builder::new()
            .name("control surface".into())
            .spawn(move || run(driver, units, &send, &theirs, &ended, &ctx))?;
        Ok(Self {
            events,
            batch: Default::default(),
            heard: 0,
            board,
            stop,
        })
    }
    /// What came since, in order and no more than a frame can do. The rest waits for
    /// the next one, and a batch counts once all of it was taken.
    fn hear(&mut self) -> Vec<Event> {
        let mut all = vec![];
        while all.len() < AT_ONCE {
            if self.batch.is_empty() {
                let Ok(batch) = self.events.try_recv() else {
                    break;
                };
                self.batch = batch.into();
            }
            all.extend(self.batch.pop_front());
            self.heard += u64::from(self.batch.is_empty());
        }
        // What was on its way as teaching began does nothing any more.
        let learns = open(&self.board).turn % 2 == 1;
        let ends = |e: &Event| {
            matches!(
                e,
                Event::Touch { held: false, .. } | Event::Button { down: false, .. }
            )
        };
        all.retain(|e| !learns || ends(e));
        all
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
fn run<P: Ports>(
    mut driver: Driver<P>,
    units: usize,
    send: &Sender<Vec<Event>>,
    board: &Mutex<Board>,
    stop: &AtomicBool,
    ctx: &egui::Context,
) {
    let start = Instant::now();
    let (mut sent, mut level) = (0, Duration::ZERO);
    let mut last = (0, 0);
    while !stop.load(Relaxed) {
        let now = start.elapsed();
        let (is, fresh) = {
            let mut board = open(board);
            ((board.turn, board.gesture), board.fresh.take())
        };
        let mut events = vec![];
        if std::mem::replace(&mut last, is) != is {
            // What waits belongs to what was before. Only what was held ends.
            events = driver.listen(now).1;
            open(board).taken = is.1;
            ctx.request_repaint();
        }
        if let Some(Err(e)) = fresh.map(|p| driver.take_up(&p, now)) {
            eprintln!("Control surface: {e}");
        }
        let learns = is.0 % 2 == 1;
        if learns {
            let (bytes, ends) = driver.listen(now);
            events.extend(ends);
            let mut board = open(board);
            let whole = bytes.as_ref().is_none_or(|b| !b.is_empty());
            if is.1 > 0 && board.gesture == is.1 && whole {
                let all = board.bytes.take().zip(bytes);
                let all = all.map(|(all, new)| [all, new].concat());
                board.bytes = all.filter(|all| all.len() <= MOST_BYTES);
                ctx.request_repaint();
            }
        } else {
            // Teaching can begin while the port is read.
            events.extend(driver.poll_through(now, &|heed| {
                let board = open(board);
                if board.turn == is.0 {
                    heed();
                }
            }));
        }
        if !events.is_empty() {
            sent += 1;
            if send.send(events).is_err() {
                return;
            }
            ctx.request_repaint();
        }
        let errors: Vec<_> = (0..units)
            .map(|n| driver.error(n).map(str::to_owned))
            .collect();
        let (applied, state) = {
            let mut board = open(board);
            board.errors = errors;
            (board.applied, board.state.clone())
        };
        // An older state would send a fader back to where the hand came from.
        if applied == sent {
            level = now;
        }
        if learns {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        if now.saturating_sub(level) < PATIENCE && applied != sent {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        driver.show(&state, now);
        std::thread::sleep(Duration::from_millis(4));
    }
}

/// How a board is reached. Names of ports only mean the same within one of these.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Midi,
    Osc,
    Tcp,
}
impl Way {
    fn of(profile: &Profile) -> Self {
        match profile.protocol {
            _ if profile.tcp.is_some() => Self::Tcp,
            Protocol::Osc => Self::Osc,
            _ => Self::Midi,
        }
    }
}
/// A surface the user has set up, kept for the next start.
struct Desk {
    profile: String,
    way: Way,
    /// Of one that the user has taught, as in a profile file.
    own: Option<String>,
    /// It speaks the HUI protocol.
    hui: bool,
    /// The unit from the left with the transport.
    main: u8,
    pairs: Vec<Pair>,
    worker: std::result::Result<Worker, String>,
}
impl Desk {
    fn new(
        profile: String,
        main: u8,
        pairs: Vec<Pair>,
        others: &[Desk],
        ctx: &egui::Context,
    ) -> Self {
        let known = built_in().into_iter().find(|p| p.name == profile);
        let way = known.as_ref().map_or(Way::Midi, Way::of);
        let named = known.map_or(Ok(pairs.clone()), |p| p.name_ports(&pairs));
        let (pairs, wrong) = match named {
            Ok(named) => (named, None),
            Err(e) => (pairs, Some(e)),
        };
        let worker = match wrong.or_else(|| clash(&pairs, others, way)) {
            Some(e) => Err(e),
            None => connect(&profile, main, &pairs, ctx).map_err(|e| e.to_string()),
        };
        let hui = |p: &Profile| p.name == profile && p.protocol == Protocol::Hui;
        Self {
            hui: built_in().iter().any(hui),
            profile,
            way,
            own: None,
            main,
            pairs,
            worker,
        }
    }
}
fn connect(name: &str, main: u8, pairs: &[Pair], ctx: &egui::Context) -> Result<Worker> {
    let mut profile = built_in()
        .into_iter()
        .find(|p| p.name == name)
        .ok_or("this surface is no longer known")?;
    (profile.main, profile.units) = (main, u8::try_from(pairs.len())?);
    begin(profile, pairs, ctx)
}
fn begin(profile: Profile, pairs: &[Pair], ctx: &egui::Context) -> Result<Worker> {
    let (pairs, ctx) = (pairs.to_vec(), ctx.clone());
    if let Some((port, asks)) = profile.tcp.zip(profile.asks) {
        return Worker::start(Tcp::new(port, asks), &profile, pairs, ctx);
    }
    if profile.protocol != Protocol::Osc {
        return Worker::start(Midi::default(), &profile, pairs, ctx);
    }
    let here = |p: &Pair| {
        let listen = p.input.parse::<std::net::SocketAddr>();
        listen.is_ok_and(|a| a.ip().is_loopback())
    };
    // Setting up an address outside this computer is the user's consent.
    let ports = match pairs.iter().all(here) {
        true => Udp::loopback(),
        false => Udp::network(),
    };
    Worker::start(ports, &profile, pairs, ctx)
}

/// A list of ports that was asked for. A system can take its time.
type Scan = std::result::Result<(Names, Option<String>), String>;
type Asked = Option<Receiver<Scan>>;
#[derive(Clone, Copy, Default, PartialEq)]
enum Page {
    Preamps,
    Sync,
    Machines,
    #[default]
    Controllers,
}
struct Panel {
    preamps: preamps::Preamps,
    page: Page,
    profiles: Vec<Profile>,
    picked: usize,
    main: u8,
    pairs: Vec<Pair>,
    names: Names,
    error: String,
    lesson: Option<teaching::Lesson>,
}
impl Panel {
    fn new() -> Self {
        let mut panel = Self {
            page: Page::default(),
            preamps: Default::default(),
            profiles: teaching::profiles(),
            picked: 0,
            main: 0,
            pairs: vec![],
            names: Names::default(),
            error: String::new(),
            lesson: None,
        };
        panel.fit();
        panel
    }
    /// Asks for the ports, unless an answer is still to come.
    fn look(
        &mut self,
        asked: &mut Asked,
        ctx: &egui::Context,
        names: impl FnOnce() -> Scan + Send + 'static,
    ) {
        if asked.is_some() {
            return;
        }
        self.error.clear();
        let (to, from) = std::sync::mpsc::sync_channel(1);
        let ctx = ctx.clone();
        let thread = std::thread::Builder::new().name("MIDI ports".into());
        let work = move || {
            let _ = to.send(names());
            ctx.request_repaint();
        };
        match thread.spawn(work) {
            Ok(_) => *asked = Some(from),
            Err(e) => self.error = e.to_string(),
        }
    }
    fn seen(&mut self, asked: &mut Asked) {
        match asked.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(Ok((names, warning)))) => {
                self.error = warning.unwrap_or_default();
                self.names = names;
                self.find();
            }
            Some(Ok(Err(e))) => self.error = e,
            Some(Err(TryRecvError::Disconnected)) => {
                self.error = "the MIDI system failed".into();
            }
        }
        *asked = None;
    }
    fn fit(&mut self) {
        let Some(profile) = self.profiles.get(self.picked) else {
            return;
        };
        let fresh = match profile.protocol {
            Protocol::Osc => Pair {
                input: "0.0.0.0:9000".into(),
                output: String::new(),
            },
            _ => Pair::default(),
        };
        self.main = profile.main;
        self.pairs = vec![fresh; usize::from(profile.units)];
        self.find();
    }
    /// Fills in the ports that a program makes for its units, once they are there.
    /// What was chosen stays.
    fn find(&mut self) {
        let Some(profile) = self.profiles.get(self.picked) else {
            return;
        };
        for (unit, pair) in self.pairs.iter_mut().enumerate() {
            let found = profile.find(unit, &self.names);
            for (own, found) in [
                (&mut pair.input, found.input),
                (&mut pair.output, found.output),
            ] {
                if own.is_empty() {
                    *own = found;
                }
            }
        }
    }
}

/// How far apart the sides of a strip were when its knob began to turn. Good
/// only shortly after a move, and while the strip is where that move left it.
pub(super) struct Wide {
    apart: f32,
    left_at: Option<brotools_engine::Pan>,
    when: Instant,
}

#[derive(Default)]
pub(super) struct Surfaces {
    desks: Vec<Desk>,
    /// A number for every track that stays with it while the session is open.
    pub(super) ids: Vec<u64>,
    next: u64,
    held: Vec<(usize, Target)>,
    /// Hands on master faders, with the track that each of them took, if there was one.
    mains: Vec<(usize, Option<u64>)>,
    /// Hands whose tracks are gone, which are still to be let go.
    lost: Vec<Hand>,
    /// When a knob without a touch sensor last turned.
    turned: Option<Instant>,
    pub(super) wide: std::collections::BTreeMap<u64, Wide>,
    /// The winding button that is down, and when it last moved the cursor. That
    /// lies ahead for as long as the press may be a tap.
    pub(super) winding: Option<(usize, Button, Instant)>,
    /// What the knobs of each desk turn.
    reach: std::collections::BTreeMap<usize, knobs::Reach>,
    /// The controls of inserts that they can turn.
    lists: knobs::Lists,
    panel: Option<Panel>,
    /// One at a time, also if the window closes and opens again.
    asked: Asked,
}
impl Surfaces {
    pub fn open(&mut self, ctx: &egui::Context) {
        // One that is ready may be old by now.
        let waits = |a: &Receiver<_>| matches!(a.try_recv(), Err(TryRecvError::Empty));
        self.asked.take_if(|a| !waits(a));
        let mut panel = Panel::new();
        panel.look(&mut self.asked, ctx, Midi::scan);
        self.panel = Some(panel);
    }
    pub fn learn_controller(&mut self, ctx: &egui::Context) {
        if self.panel.is_some() {
            return;
        }
        self.open(ctx);
        let Some(panel) = &mut self.panel else { return };
        let mut ready = self
            .desks
            .iter()
            .enumerate()
            .filter(|(_, desk)| desk.own.is_some() && desk.worker.is_ok());
        if let Some((n, desk)) = ready.next() {
            if ready.next().is_none() {
                panel.lesson = teaching::Lesson::new(n, desk);
            }
        } else if !panel.profiles.is_empty() {
            panel.picked = panel.profiles.len() - 1;
            panel.fit();
        }
    }
    pub fn is_open(&self) -> bool {
        self.panel.is_some()
    }
    /// A hand is on a control, so its edit is not finished.
    pub fn holding(&self) -> bool {
        let main = self.mains.iter().any(|m| m.1.is_some());
        main || !self.held.is_empty() || self.turned.is_some_and(|t| t.elapsed() < REST)
    }
    /// This fader tells when it is touched and let go, and is touched now.
    pub fn feels(&self, desk: usize, id: u64) -> bool {
        self.holds(desk, Target::Track(id))
    }
    /// The same for the master fader, while it has this track.
    pub fn leads(&self, desk: usize, id: u64) -> bool {
        self.mains.contains(&(desk, Some(id)))
    }
    /// Whether a hand is on the fader that has this.
    pub fn holds(&self, desk: usize, on: Target) -> bool {
        self.held.contains(&(desk, on))
    }
    /// Tracks keep their numbers wherever they went. `places` has the new
    /// place of each old track.
    pub fn follow(&mut self, places: &[Option<usize>], count: usize) {
        let mut ids = vec![None; count];
        for (id, place) in self.ids.iter().zip(places) {
            if let Some(slot) = place.and_then(|n| ids.get_mut(n)) {
                *slot = Some(*id);
            }
        }
        let mut fresh = || {
            self.next += 1;
            self.next
        };
        self.ids = ids
            .into_iter()
            .map(|id| id.unwrap_or_else(&mut fresh))
            .collect();
        // Until it is lifted, a hand on a track that is gone holds and moves nothing.
        for (desk, main) in &mut self.mains {
            if let Some(id) = main.take_if(|id| !self.ids.contains(id)) {
                self.lost.push(Hand::Main(*desk, id));
            }
        }
        self.held.retain(|&(desk, on)| match on {
            Target::Track(id) if !self.ids.contains(&id) => {
                self.lost.push(Hand::Desk(desk, id));
                false
            }
            _ => true,
        });
    }
    fn track(&self, id: u64) -> Option<usize> {
        self.ids.iter().position(|&n| n == id)
    }
    #[cfg(test)]
    pub fn occupy(&mut self, profile: &str, input: &str) {
        let pair = Pair {
            input: input.into(),
            output: "Desk out".into(),
        };
        self.desks.push(Desk {
            profile: profile.into(),
            way: Way::Midi,
            own: None,
            hui: false,
            main: 0,
            pairs: vec![pair],
            worker: Err("not started".into()),
        });
    }
    /// The surface that listens to an input.
    pub fn user(&self, input: &str) -> Option<&str> {
        let desk = |d: &&Desk| d.way == Way::Midi && d.pairs.iter().any(|p| p.input == input);
        self.desks.iter().find(desk).map(|d| &*d.profile)
    }
    /// The MIDI outputs that surfaces have, each with what has it.
    pub fn outputs(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let desks = self.desks.iter().filter(|d| d.way == Way::Midi);
        let all = desks.flat_map(|d| d.pairs.iter().map(|p| (&p.output, &d.profile)));
        let all = all.filter(|(name, _)| !name.is_empty());
        all.map(|(name, user)| (name.clone(), user.clone()))
    }
    /// Reconnects what was set up before.
    pub fn load(&mut self, ctx: &egui::Context) {
        let Ok(bytes) = settings("surfaces.json").and_then(|f| Ok(std::fs::read(f)?)) else {
            return;
        };
        let read = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
        self.desks.clear();
        for (profile, main, pairs, own) in understood(&read) {
            let desk = match own {
                Some(own) => Desk::taught(profile, own, pairs, &self.desks, ctx),
                None => Desk::new(profile, main, pairs, &self.desks, ctx),
            };
            self.desks.push(desk);
        }
    }
    fn save(&self) -> Result<()> {
        keep(&settings("surfaces.json")?, &self.written())
    }
    fn written(&self) -> Value {
        let pair = |p: &Pair| json!([p.input, p.output]);
        let desk = |d: &Desk| {
            let pairs: Vec<_> = d.pairs.iter().map(pair).collect();
            let mut all = json!({"profile": d.profile, "main": d.main, "ports": pairs});
            if let Some(own) = &d.own {
                all["own"] = json!(own);
            }
            all
        };
        self.desks.iter().map(desk).collect()
    }
}
/// A file beside the autosaves.
pub(super) fn settings(name: &str) -> Result<PathBuf> {
    Ok(recovery::root()?.with_file_name(name))
}
pub(super) fn keep(file: &Path, value: &Value) -> Result<()> {
    write(file, &serde_json::to_vec_pretty(value)?)
}
pub(super) fn write(file: &Path, bytes: &[u8]) -> Result<()> {
    let folder = file.parent().ok_or("no settings folder")?;
    std::fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    std::io::Write::write_all(&mut temp, bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(file)?;
    Ok(())
}
/// The profile, the main unit, the ports, and what the user has taught.
type Kept = (String, u8, Vec<Pair>, Option<String>);
fn understood(file: &Value) -> Vec<Kept> {
    let word = |v: &Value| v.as_str().map(str::to_owned);
    let pair = |v: &Value| {
        Some(Pair {
            input: word(v.get(0)?)?,
            output: word(v.get(1)?)?,
        })
    };
    let desk = |v: &Value| {
        let pairs = v["ports"].as_array()?.iter().map(pair);
        let main = v["main"].as_u64().unwrap_or(0).try_into().ok()?;
        let pairs = pairs.collect::<Option<_>>()?;
        let mut profile = word(&v["profile"])?;
        let own = word(&v["own"]);
        // Older built-in EuControl profiles carried the four-byte maker prefix.
        if own.is_none()
            && let Some((maker, model)) = profile.split_once(' ')
            && maker.as_bytes() == 0x4176_6964_u32.to_be_bytes()
            && matches!(model, "S1" | "S3" | "Dock" | "Artist series")
        {
            profile = model.to_owned();
        }
        Some((profile, main, pairs, own))
    };
    let all = file.as_array().into_iter().flatten();
    all.filter_map(desk).take(MOST).collect()
}

impl Studio {
    /// Carries out what the surfaces did, then tells them how things stand.
    /// `free` is false while a dialog holds the session. Returns whether a
    /// recording should stop.
    pub(super) fn surfaces(&mut self, ctx: &egui::Context, free: bool) -> bool {
        if self.surfaces.desks.is_empty() {
            return false;
        }
        let mut heard = Vec::new();
        for (n, desk) in self.surfaces.desks.iter_mut().enumerate() {
            if let Ok(worker) = &mut desk.worker {
                let events = worker.hear();
                if events.len() == AT_ONCE {
                    ctx.request_repaint();
                }
                heard.extend(events.into_iter().map(|e| (n, e)));
            }
        }
        let stop = self.heed_all(heard, free);
        self.wind(ctx, free && !self.taken());
        // A Send or plug-in window hears of its own button only.
        if !self.holding() && tools::let_go(ctx) {
            self.rest_mix();
        }
        if let Some(turned) = self.surfaces.turned {
            match REST.saturating_sub(turned.elapsed()) {
                Duration::ZERO => self.surfaces.turned = None,
                left => ctx.request_repaint_after(left),
            }
        }
        for (n, desk) in self.surfaces.desks.iter().enumerate() {
            if let Ok(worker) = &desk.worker {
                let state = Arc::new(self.shown_on(n));
                let mut board = open(&worker.board);
                (board.applied, board.state) = (worker.heard, state);
            }
        }
        stop
    }
    /// Carries out events in order. Returns whether a recording should stop.
    pub(super) fn heed_all(&mut self, heard: Vec<(usize, Event)>, free: bool) -> bool {
        let mut stop = false;
        for (desk, event) in heard {
            // An event of this same batch may have started a recording, or
            // brought up a question.
            let taping = self.recording.is_some() || self.tape.live.is_some();
            if let Event::Button { button, down: true } = event
                && taping
                && matches!(button, Button::Stop | Button::Play | Button::Record)
            {
                if self.tape.live.is_some() && button == Button::Record {
                    self.action(Action::Record);
                    continue;
                }
                if !self.drives_machine(&Action::Stop) {
                    self.sync.hand();
                    if let Some(live) = &mut self.tape.live {
                        // At once, so that no Record after it punches in.
                        live.stop();
                    }
                    stop = true;
                }
                continue;
            }
            // Faders go on working through a take on armed tracks.
            self.heed(desk, event, free && !self.asked());
        }
        stop
    }
    /// Moves the cursor for as long as a winding button is down.
    pub(super) fn wind(&mut self, ctx: &egui::Context, free: bool) {
        let Some((_, button, since)) = &mut self.surfaces.winding else {
            return;
        };
        let now = Instant::now();
        let early = since.saturating_duration_since(now);
        if !early.is_zero() {
            ctx.request_repaint_after(early);
            return;
        }
        let passed = (now - *since).min(Duration::from_millis(100));
        *since = now;
        let back = *button == Button::Rewind;
        ctx.request_repaint_after(Duration::from_millis(16));
        if free {
            self.catch_up();
            let rate = self.doc.as_ref().map_or(0., |d| f64::from(d.sample_rate));
            // Ten times the normal speed, like the buttons on the screen.
            let step = (passed.as_secs_f64() * 10. * rate) as u64;
            let at = self.whence();
            let to = match back {
                true => at.saturating_sub(step),
                false => at + step,
            };
            if !self.wind_to(at, to, !back) {
                self.surfaces.winding = None;
            }
        }
    }
    fn nudge(&mut self, seconds: f64) {
        self.catch_up();
        let Some(doc) = &self.doc else { return };
        let to = self.whence() as f64 + seconds * f64::from(doc.sample_rate);
        self.action(Action::Seek(to.max(0.) as u64));
    }
    pub(super) fn heed(&mut self, desk: usize, event: Event, free: bool) {
        self.catch_up();
        if matches!(
            event,
            Event::Button {
                button: Button::Stop,
                down: true
            }
        ) {
            // Even behind a dialog, or a later Play would record.
            self.tape.ready = false;
        }
        // Holds are followed in every state, or one could last for ever.
        match event {
            // A hand stays on the track that it took, whichever has the stereo master by
            // the time it lets go.
            Event::Touch {
                on: Target::Master,
                held,
            } => {
                if let Some(n) = self.surfaces.mains.iter().position(|m| m.0 == desk)
                    && let (_, Some(id)) = self.surfaces.mains.remove(n)
                {
                    self.let_go(|own, _| own == Hand::Main(desk, id));
                }
                if held {
                    let id = self.main_track();
                    self.surfaces.mains.push((desk, id));
                    if free
                        && let Some((id, i)) =
                            id.and_then(|id| Some((id, self.surfaces.track(id)?)))
                    {
                        self.by(Hand::Main(desk, id), |studio| {
                            studio.touch(i, riding::What::Volume)
                        });
                    }
                }
                return;
            }
            Event::Touch { on, held } => {
                self.surfaces.held.retain(|h| *h != (desk, on));
                let hand = match on {
                    Target::Track(id) => Hand::Desk(desk, id),
                    Target::Bond(bond) => Hand::Fader(desk, bond),
                    Target::Master => return,
                };
                if !held {
                    self.let_go(|own, _| own == hand);
                    return;
                }
                self.surfaces.held.push((desk, on));
                match on {
                    Target::Bond(bond) if free => self.take_bond(desk, bond),
                    Target::Track(id) if free => {
                        if let Some(i) = self.surfaces.track(id) {
                            self.by(hand, |studio| studio.touch(i, riding::What::Volume));
                        }
                    }
                    _ => {}
                }
                return;
            }
            Event::Button { button, down }
                if matches!(button, Button::Rewind | Button::Forward) =>
            {
                if down {
                    self.surfaces.winding = Some((desk, button, Instant::now() + HOLD));
                    // A tap can be over before the next look at the clock.
                    if free {
                        let at = self.whence();
                        let forward = button == Button::Forward;
                        if !self.wind_to(at, self.nudged(at, forward), forward) {
                            self.surfaces.winding = None;
                        }
                    }
                } else if self
                    .surfaces
                    .winding
                    .is_some_and(|w| (w.0, w.1) == (desk, button))
                {
                    self.surfaces.winding = None;
                }
                return;
            }
            Event::Link { up, .. } => {
                let name = self.surfaces.desks.get(desk).map(|d| d.profile.clone());
                let how = if up { "connected" } else { "stopped answering" };
                self.status = format!("{} {how}", name.unwrap_or_default());
                return;
            }
            Event::Button { button, down: true } if !free => {
                match button {
                    Button::Record => _ = self.refuse_take(&Action::Record),
                    Button::Play => _ = self.refuse_take(&Action::Play),
                    _ => {}
                }
                return;
            }
            _ if !free => return,
            _ => {}
        }
        // Whatever way a desk asks for a control, the track has to have it.
        let asks = match event {
            Event::Strip { track, key } | Event::Set { track, key, .. } => Some((track, key)),
            Event::Pan { track, .. } | Event::PanTo { track, .. } => Some((track, StripKey::Pot)),
            _ => None,
        };
        if asks.is_some_and(|(id, key)| !self.has_key(id, key)) {
            return;
        }
        if self.heed_knobs(desk, event) {
            return;
        }
        match event {
            Event::Fader {
                on: Target::Track(id),
                position,
            } => self.by(Hand::Desk(desk, id), |studio| {
                studio.turn(id, |t| t.gain = mix::gain_at(position));
            }),
            Event::Fader {
                on: Target::Master,
                position,
            } => {
                let held = self.surfaces.mains.iter().find(|m| m.0 == desk);
                if let Some(id) = held.map_or_else(|| self.main_track(), |m| m.1) {
                    self.by(Hand::Main(desk, id), |studio| {
                        studio.turn(id, |t| t.gain = mix::gain_at(position));
                    });
                }
            }
            Event::Pan { track, ticks } => {
                self.surfaces.turned = Some(Instant::now());
                self.surfaces.wide.remove(&track);
                self.by(Hand::Knob(desk, track), |studio| {
                    studio.turn_knob(track, true, |t| shift(t, ticks as f32 * 0.02));
                });
            }
            Event::PanTo { track, at } => {
                self.surfaces.turned = Some(Instant::now());
                self.by(Hand::Knob(desk, track), |studio| studio.pan_to(track, at));
            }
            Event::Strip { track, key } => {
                self.by(Hand::Knob(desk, track), |studio| studio.strip(track, key));
            }
            Event::Set { track, key, on } => {
                let Some(i) = self.surfaces.track(track) else {
                    return;
                };
                match key {
                    StripKey::Mute => self.turn(track, |t| t.mute = on),
                    StripKey::Solo if self.solo.has(i) != on => {
                        self.answer(i, tracks::Ask::Solo(solo::Press::Toggle));
                    }
                    StripKey::Arm if self.arm.ready(i) != on => {
                        self.arm(i, arm::Press::Record(arm::Reach::One));
                    }
                    _ => {}
                }
            }
            Event::Button { button, down: true } => {
                if !self.heed_button(desk, button) {
                    self.button(button);
                }
            }
            Event::Jog { wheel, ticks } => {
                let click = match wheel {
                    Wheel::Scrub => 0.01,
                    Wheel::Jog => 0.05,
                    Wheel::Shuttle => 0.5,
                };
                self.nudge(f64::from(ticks) * click);
            }
            _ => {}
        }
    }
    /// Lets go for hands whose tracks are gone, also on others that they led.
    pub(super) fn lose_hands(&mut self) {
        let lost = std::mem::take(&mut self.surfaces.lost);
        if !lost.is_empty() {
            self.let_go(|own, _| lost.contains(&own));
        }
    }
    /// The number of the Master Fader of the stereo master.
    fn main_track(&self) -> Option<u64> {
        let main = brotools_engine::MasterPath::Main;
        let i = self.doc.as_ref()?.master_of(&main)?;
        self.surfaces.ids.get(i).copied()
    }
    /// Whether this track has what such a button or knob is for.
    fn has_key(&self, id: u64, key: StripKey) -> bool {
        let track = self.surfaces.track(id);
        let track = self
            .doc
            .as_ref()
            .zip(track)
            .and_then(|(d, i)| d.tracks.get(i));
        !track.is_some_and(Track::is_master)
            || matches!(key, StripKey::Select | StripKey::Insert | StripKey::Auto)
    }
    /// Does this with that hand in place of the one in the window.
    fn by(&mut self, hand: Hand, work: impl FnOnce(&mut Self)) {
        let last = std::mem::replace(&mut self.riding.hand, hand);
        work(self);
        self.riding.hand = last;
    }
    /// The same edit as on the screen, for the track with this number.
    fn turn(&mut self, id: u64, change: impl FnOnce(&mut Track)) {
        let Some(i) = self.surfaces.track(id) else {
            return;
        };
        let Some(doc) = self.doc.as_ref().filter(|d| i < d.tracks.len()) else {
            return;
        };
        let track = self.riding.shown(doc, i, self.cursor);
        let mut next = track.clone().into_owned();
        change(&mut next);
        if next != *track {
            self.answer(i, tracks::Ask::Mix(Box::new(next)));
        }
    }
    /// The same for a knob that turns a pan. A hand is still on it where the pan
    /// is already. That alone holds nothing new unless it `begins`, as a desk may
    /// only repeat what it was told.
    fn turn_knob(&mut self, id: u64, begins: bool, change: impl FnOnce(&mut Track)) {
        self.turn(id, change);
        let Some(i) = self.surfaces.track(id) else {
            return;
        };
        for side in [PanSide::Left, PanSide::Right] {
            let what = riding::What::Pan(side);
            match begins {
                true => self.touch(i, what),
                // Only where this knob has a hand already, be it on its own
                // track or on others that it leads.
                false => self.renew(what),
            }
        }
    }
    /// Puts the middle of a strip at a place. The sides stay as far apart as
    /// they were before the move, or as far as there is room.
    fn pan_to(&mut self, id: u64, at: f32) {
        let Some(i) = self.surfaces.track(id) else {
            return;
        };
        let pan = |s: &Self| {
            let doc = s.doc.as_ref().filter(|d| i < d.tracks.len())?;
            s.riding.place(doc, i, s.cursor)
        };
        let now = pan(self);
        let last = self.surfaces.wide.get(&id);
        let last = last.filter(|w| w.when.elapsed() < REST && w.left_at == now);
        let apart = last.map(|w| w.apart).unwrap_or_else(|| {
            let sides = now.and_then(|p| Some((p.right? - p.left) / 2.));
            sides.unwrap_or(0.)
        });
        // The sides would be rounded once more, which is no move. All the way to
        // a side is another place than right beside it.
        let middle = now.map(|p| p.right.map_or(p.left, |r| (p.left + r) / 2.));
        let end = |at: f32| at.abs() == 1.;
        let still = middle.is_some_and(|m| (m - at).abs() < 1e-6 && end(m) == end(at));
        self.turn_knob(id, false, |t| {
            if !still {
                place(t, at, apart);
            }
        });
        let wide = Wide {
            apart,
            left_at: pan(self),
            when: Instant::now(),
        };
        self.surfaces.wide.insert(id, wide);
    }
    pub(super) fn strip(&mut self, id: u64, key: StripKey) {
        let Some(i) = self.surfaces.track(id) else {
            return;
        };
        match key {
            StripKey::Mute => self.turn(id, |t| t.mute = !t.mute),
            StripKey::Solo => self.answer(i, tracks::Ask::Solo(solo::Press::Toggle)),
            StripKey::Select => {
                self.picked();
                self.pick(i);
                self.reveal = Some(i);
            }
            StripKey::Pot => {
                self.surfaces.wide.remove(&id);
                self.turn_knob(id, true, |t| place(t, 0., 1.));
            }
            StripKey::Insert => {
                let used = self.doc.as_ref().and_then(|d| d.tracks.get(i));
                if used.is_some_and(|t| !t.inserts.is_empty()) {
                    self.answer(i, tracks::Ask::Rack(0));
                }
            }
            StripKey::Arm => self.arm(i, arm::Press::Record(arm::Reach::One)),
            StripKey::Auto => {}
        }
    }
    pub(super) fn button(&mut self, button: Button) {
        let rolls = self
            .sync
            .machine()
            .is_some_and(|m| m.state != machine::State::Rests);
        let playing = rolls || self.playback.is_some() && !self.paused;
        if button == Button::Stop {
            if self.drives_machine(&Action::Stop) {
                return;
            }
            self.sync.hand();
            self.quiet_auditions();
        }
        let action = match button {
            Button::Play if !playing => Action::Play,
            Button::Stop if self.playback.is_some() || self.aside => Action::Stop,
            Button::ToStart => Action::Seek(0),
            Button::ToEnd => Action::Seek(self.end),
            Button::Save => Action::Save(false),
            Button::Undo => Action::Undo(false),
            Button::Copy => Action::Copy(false),
            Button::Cut => Action::Copy(true),
            Button::Paste => Action::Paste,
            Button::Delete => self.deletion(),
            Button::Separate => self.separation(),
            Button::Record => {
                if let Err(e) = self.press_record() {
                    self.status = format!("Error · {e}");
                }
                return;
            }
            Button::Loop => {
                let range = self.loopable();
                let idle = self.playback.is_none() || self.paused;
                if idle && (self.cycle.enabled || range.is_some()) {
                    let on = self.cycle.enabled;
                    self.cycle.recall(range.filter(|_| !on));
                }
                return;
            }
            Button::Marker => return self.drop_marker(),
            Button::MemoryLocations => return self.turn_memory(),
            Button::ShowMix => return self.view = mix::View::Mix,
            Button::ShowEdit => return self.view = mix::View::Edit,
            Button::ShowTransport => {
                self.floats.transport = self.turned(self.floats.transport);
                return;
            }
            Button::CounterMode => {
                let all = rulers::Units::ALL;
                let at = all.iter().position(|u| u.0 == self.units).unwrap_or(0);
                return self.units = all[(at + 1) % all.len()].0;
            }
            Button::EditMode => {
                let all = tools::Mode::ALL;
                let at = all.iter().position(|m| m.0 == self.mode).unwrap_or(0);
                return self.mode = all[(at + 1) % all.len()].0;
            }
            Button::EditTool => {
                let all = tools::Tool::ALL;
                let at = all.iter().position(|t| t.0 == self.tool).unwrap_or(0);
                return self.tool = all[(at + 1) % all.len()].0;
            }
            _ => return,
        };
        if self.doc.is_some() {
            self.action(action);
        }
    }
    #[cfg(test)]
    pub(super) fn shown(&self) -> State {
        self.shown_on(0)
    }
    fn shown_on(&self, desk: usize) -> State {
        let mut state = self.shown_by_all();
        self.show_knobs(desk, &mut state);
        state
    }
    fn shown_by_all(&self) -> State {
        let mut state = State {
            assignment: "PN".into(),
            ..State::default()
        };
        let playing = self.playback.is_some() && !self.paused;
        let recording = self.recording.is_some() || self.tape.live.is_some();
        let live = self.tape.live.as_ref();
        let records = recording && live.is_none_or(|l| l.records_now() || l.button());
        for (light, on) in [
            (Button::Play, playing || recording || self.waiting()),
            (Button::Stop, !playing && !recording && !self.waiting()),
            (
                Button::Record,
                records || self.tape.ready && self.waits_to_record(),
            ),
            (Button::Loop, self.cycle.enabled),
            (Button::ShowMix, self.view == mix::View::Mix),
            (Button::ShowEdit, self.view == mix::View::Edit),
        ] {
            if on {
                state.lights.insert(light);
            }
        }
        let Some(doc) = &self.doc else { return state };
        state.message = [
            self.path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            self.status.clone(),
        ];
        let rate = doc.sample_rate.max(1);
        state.counter = match self.units {
            rulers::Units::Bars => {
                let bars = rulers::Bars::new(doc, &self.score);
                let (bar, beat, tick) = bars.place(self.cursor);
                Counter::Bars {
                    bar: bars.number(bar),
                    beat: beat as u32,
                    tick: tick as u32,
                }
            }
            rulers::Units::Minutes => {
                let ms = u128::from(self.cursor) * 1000 / u128::from(rate);
                Counter::Time {
                    minutes: (ms / 60_000) as u32,
                    seconds: (ms / 1000 % 60) as u32,
                    millis: (ms % 1000) as u32,
                }
            }
            rulers::Units::Timecode => {
                let code = doc.timecode;
                let label = code.rate.label(code.at(self.cursor, rate));
                let [hours, minutes, seconds, mut frames] = label.map(|v| v as u8);
                if code.rate.count() > 100 {
                    // Desks have two digits for frames, so they count in pairs.
                    frames /= 2;
                }
                Counter::Timecode {
                    hours,
                    minutes,
                    seconds,
                    frames,
                }
            }
            rulers::Units::Feet => {
                let value = doc.grouping.film.at(self.cursor, rate);
                match u32::try_from(value.div_euclid(16)) {
                    Ok(feet) => Counter::Feet {
                        feet,
                        frames: value.rem_euclid(16) as u32,
                    },
                    Err(_) => Counter::Blank,
                }
            }
            rulers::Units::Samples => Counter::Samples(self.cursor),
        };
        if let Some(i) = doc.master_of(&brotools_engine::MasterPath::Main) {
            state.master = mix::throw(self.riding.fader(doc, i, self.cursor));
        }
        let picked = self.selection.map(|s| s.0).or(self.paste_target);
        let tracks = doc.tracks.iter().zip(&self.surfaces.ids).enumerate();
        // As in the Mix window, without hidden tracks and closed folders.
        let tracks = tracks.filter(|(i, _)| board::seen(doc, *i));
        state.tracks = tracks
            .map(|(i, (t, &id))| {
                let gain = self.riding.fader(doc, i, self.cursor);
                let meter = self.meters.strips.get(i).copied().unwrap_or_default();
                let bars = meter.level[usize::from(!self.meters.ahead)];
                let pan = self.riding.place(doc, i, self.cursor);
                brotools_surface::Track {
                    id,
                    name: t.name.clone(),
                    value: mix::written(gain),
                    fader: mix::throw(gain),
                    fader_on: Default::default(),
                    pot_on: Default::default(),
                    pot: match pan {
                        Some(p) => match p.right {
                            Some(right) => Pot::Pan((p.left + right) / 2.),
                            None => Pot::Pan(p.left),
                        },
                        None => Pot::Pan(t.balance),
                    },
                    mute: self.riding.mute(doc, i, self.cursor),
                    solo: self.solo.has(i),
                    arm: self.arm.ready(i),
                    select: picked == Some(i),
                    peak: bars.map(|level| 20. * level.log10()),
                    clip: meter.clipped,
                }
            })
            .collect();
        state
    }
    pub(super) fn peripherals(&mut self, ctx: &egui::Context) {
        let Some(mut panel) = self.surfaces.panel.take() else {
            return;
        };
        panel.seen(&mut self.surfaces.asked);
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let (mut remove, mut add) = (None, false);
        egui::Modal::new("peripherals".into()).show(ctx, |ui| {
            if panel.lesson.is_some() {
                self.surfaces.lesson(ui, &mut panel);
                return;
            }
            ui.set_width(560.);
            ui.heading("Peripherals");
            ui.add_enabled_ui(!panel.preamps.busy(), |ui| {
                ui.horizontal(|ui| {
                    for (page, name) in [
                        (Page::Sync, "Synchronization"),
                        (Page::Machines, "Machine Control"),
                        (Page::Controllers, "MIDI Controllers"),
                        (Page::Preamps, "Mic Preamps"),
                    ] {
                        ui.selectable_value(&mut panel.page, page, name);
                    }
                });
            });
            ui.separator();
            if panel.page != Page::Preamps {
                panel.preamps.cancel();
            }
            match panel.page {
                Page::Preamps => {
                    panel.preamps.show(ui);
                    ui.separator();
                    close |= ui
                        .add_enabled(!panel.preamps.busy(), egui::Button::new("Close"))
                        .clicked();
                    close &= !panel.preamps.busy();
                    return;
                }
                Page::Sync => self.sync_page(ui, &panel.names),
                Page::Machines => self.machine_page(ui, &panel.names),
                Page::Controllers => {}
            }
            if panel.page != Page::Controllers {
                if !panel.error.is_empty() {
                    ui.colored_label(C::LIGHT_RED, &panel.error);
                }
                ui.separator();
                close |= ui.button("Close").clicked();
                return;
            }
            ui.label("Control surfaces");
            for (n, desk) in self.surfaces.desks.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button("Remove").clicked() {
                        remove = Some(n);
                    }
                    ui.strong(&desk.profile);
                    teaching::offer(ui, n, desk, &mut panel.lesson);
                    let troubles = match &desk.worker {
                        Ok(worker) => open(&worker.board)
                            .errors
                            .iter()
                            .flatten()
                            .cloned()
                            .collect(),
                        Err(e) => vec![e.clone()],
                    };
                    match troubles.first() {
                        Some(e) => ui.colored_label(C::LIGHT_RED, e),
                        None => ui.label("Ports open"),
                    };
                });
            }
            if self.surfaces.desks.len() < MOST {
                ui.separator();
                let shown = panel.profiles.get(panel.picked).map_or("", |p| &p.name);
                let before = panel.picked;
                egui::ComboBox::from_id_salt("surface")
                    .width(400.)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for (n, profile) in panel.profiles.iter().enumerate() {
                            ui.selectable_value(&mut panel.picked, n, &profile.name);
                        }
                    });
                if panel.picked != before {
                    panel.fit();
                }
                let profile = panel.profiles.get(panel.picked);
                let network = profile.is_some_and(|p| p.protocol == Protocol::Osc);
                let called = profile.is_some_and(|p| p.tcp.is_some());
                if let Some(note) = profile.map(|p| &p.note).filter(|n| !n.is_empty()) {
                    ui.label(note);
                }
                let own = panel.picked + 1 == panel.profiles.len();
                if own && let Err(e) = teaching::import(ui, &mut panel.profiles) {
                    panel.error = e;
                }
                if !network && !own && !called {
                    ui.horizontal(|ui| {
                        let mut units = panel.pairs.len();
                        let before = units;
                        ui.label("Units");
                        ui.add(egui::DragValue::new(&mut units).range(1..=16));
                        panel.pairs.resize(units, Pair::default());
                        if units != before {
                            panel.find();
                        }
                        panel.main = panel.main.min(units as u8 - 1);
                        let mut main = panel.main + 1;
                        ui.label("Transport on unit");
                        ui.add(egui::DragValue::new(&mut main).range(1..=units as u8));
                        panel.main = main - 1;
                    });
                }
                for (n, pair) in panel.pairs.iter_mut().enumerate() {
                    ui.push_id(n, |ui| {
                        ui.horizontal(|ui| {
                            if network {
                                ui.label("Listen on");
                                let edit = |text| egui::TextEdit::singleline(text);
                                ui.add(edit(&mut pair.input).desired_width(150.));
                                ui.label("Device address and port");
                                ui.add(edit(&mut pair.output).desired_width(150.));
                            } else if called {
                                ui.label("Address of the mixer");
                                let text = egui::TextEdit::singleline(&mut pair.output);
                                ui.add(text.desired_width(150.).hint_text("192.168.1.60"));
                                pair.input = pair.output.trim().to_owned();
                            } else {
                                ui.label(format!("Unit {}", n + 1));
                                port(ui, "Receive from", &mut pair.input, &panel.names.inputs);
                                port(ui, "Send to", &mut pair.output, &panel.names.outputs);
                            }
                        });
                    });
                }
                if network {
                    ui.label("Bro Tools listens to this device only.");
                }
                let free = network || own;
                let ready = |p: &Pair| !p.input.is_empty() && (free || !p.output.is_empty());
                let empty = |p: &Pair| p.output.is_empty();
                let profile = panel.profiles.get(panel.picked);
                let named = match profile.filter(|_| called && !panel.pairs.iter().any(empty)) {
                    Some(profile) => profile.name_ports(&panel.pairs),
                    None => Ok(panel.pairs.clone()),
                };
                let way = profile.map_or(Way::Midi, Way::of);
                let keyboards = self.inputs.on();
                let keyboards = if way == Way::Midi { keyboards } else { &[] };
                let clash = match named {
                    Ok(named) => clash(&named, &self.surfaces.desks, way)
                        .or_else(|| played(&named, keyboards)),
                    Err(e) => Some(e),
                };
                if let Some(e) = &clash {
                    ui.colored_label(C::LIGHT_RED, e);
                }
                let ready =
                    clash.is_none() && !panel.pairs.is_empty() && panel.pairs.iter().all(ready);
                ui.horizontal(|ui| {
                    add = ui
                        .add_enabled(ready, egui::Button::new("Connect"))
                        .clicked();
                    if ui.button("Refresh").clicked() {
                        panel.look(&mut self.surfaces.asked, ctx, Midi::scan);
                    }
                });
            }
            if !panel.error.is_empty() {
                ui.colored_label(C::LIGHT_RED, &panel.error);
            }
            ui.separator();
            close |= ui.button("Close").clicked();
        });
        // Ports open on another thread, so look again for the outcome.
        ctx.request_repaint_after(Duration::from_millis(250));
        if let Some(n) = remove {
            self.surfaces.desks.remove(n);
            self.surfaces.held.clear();
            self.surfaces.mains.clear();
            self.surfaces.reach.clear();
            let own = |hand| match hand {
                Hand::Window | Hand::Send(_) | Hand::Plugin(_) | Hand::Own(..) => false,
                Hand::Main(..)
                | Hand::Desk(..)
                | Hand::Knob(..)
                | Hand::Fader(..)
                | Hand::Turn(..) => true,
            };
            self.let_go(|hand, _| own(hand));
            self.surfaces.winding = None;
        }
        if add && let Some(profile) = panel.profiles.get(panel.picked) {
            let (name, pairs) = (profile.name.clone(), panel.pairs.clone());
            let own = panel.picked + 1 == panel.profiles.len();
            let desk = match own.then(|| profile.to_toml()) {
                Some(Ok(text)) => Desk::taught(name, text, pairs, &self.surfaces.desks, ctx),
                _ => Desk::new(name, panel.main, pairs, &self.surfaces.desks, ctx),
            };
            if own && profile.controls.is_empty() {
                panel.lesson = teaching::Lesson::new(self.surfaces.desks.len(), &desk);
            }
            self.surfaces.desks.push(desk);
            panel.profiles = teaching::profiles();
            panel.fit();
        }
        if (add || remove.is_some())
            && let Err(e) = self.surfaces.save()
        {
            panel.error = format!("This setup will not be remembered: {e}");
        }
        if !close {
            self.surfaces.panel = Some(panel);
        }
    }
}
/// Moves both sides of a strip together.
fn shift(track: &mut Track, step: f32) {
    let Some(pan) = &mut track.pan else {
        track.balance = (track.balance + step).clamp(-1., 1.);
        return;
    };
    pan.left = (pan.left + step).clamp(-1., 1.);
    if let Some(right) = &mut pan.right {
        *right = (*right + step).clamp(-1., 1.);
    }
}
/// Puts the middle of a strip at a place, with each side `apart` from it as
/// far as there is room.
fn place(track: &mut Track, at: f32, apart: f32) {
    let at = at.clamp(-1., 1.);
    let Some(pan) = &mut track.pan else {
        track.balance = at;
        return;
    };
    pan.left = at;
    if let Some(right) = &mut pan.right {
        let room = 1. - at.abs();
        let apart = apart.clamp(-room, room);
        (pan.left, *right) = (at - apart, at + apart);
    }
}
/// The first port of a setup that is used twice, by itself or by another desk.
fn clash(pairs: &[Pair], desks: &[Desk], way: Way) -> Option<String> {
    let all = pairs.iter().enumerate();
    all.clone().find_map(|(n, pair)| {
        let same = |p: &Pair| {
            let one = |a: &String, b: &String| !a.is_empty() && a == b;
            // Port zero asks the system for a free one each time.
            let any = |a: &String| {
                way == Way::Osc && a.parse().is_ok_and(|a: std::net::SocketAddr| a.port() == 0)
            };
            if one(&p.input, &pair.input) && !any(&p.input) {
                return Some(&pair.input);
            }
            one(&p.output, &pair.output).then_some(&pair.output)
        };
        let earlier = all.clone().take(n);
        let here = earlier
            .filter_map(|(k, p)| Some((same(p)?, format!("unit {}", k + 1))))
            .next();
        let mut others = desks.iter().filter(|d| d.way == way).filter_map(|d| {
            let port = d.pairs.iter().find_map(same)?;
            Some((port, d.profile.clone()))
        });
        let (port, user) = here.or_else(|| others.next())?;
        Some(format!("{port} is already used by {user}"))
    })
}
/// An input of a setup that already plays notes.
fn played(pairs: &[Pair], keyboards: &[String]) -> Option<String> {
    let input = pairs
        .iter()
        .map(|p| &p.input)
        .find(|i| keyboards.contains(i))?;
    Some(format!(
        "{input} is already used for notes. Switch it off in Setup > MIDI > Input Devices"
    ))
}
fn port(ui: &mut egui::Ui, label: &str, picked: &mut String, all: &[String]) {
    ui.label(label);
    let shown = if picked.is_empty() {
        "Choose…"
    } else {
        picked.as_str()
    }
    .to_owned();
    let unique: BTreeSet<_> = all.iter().collect();
    egui::ComboBox::from_id_salt(label)
        .width(150.)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for name in unique {
                ui.selectable_value(picked, name.clone(), name);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;

    fn studio() -> Studio {
        let names = ["Kick", "Vox", "Verb"];
        let doc = Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: 48_000,
            tracks: names.map(|n| Track::auxiliary(n.into())).into(),
        };
        let mut studio = Studio::default();
        let path = std::env::temp_dir().join("surfaces.brotools");
        studio.refresh(doc, path, MediaPool::default()).unwrap();
        studio
    }
    #[test]
    fn hui_function_keys_recall_only_on_a_free_press() {
        let mut studio = studio();
        studio.surfaces.desks.push(Desk {
            profile: "HUI".into(),
            hui: true,
            way: Way::Midi,
            own: None,
            main: 0,
            pairs: vec![],
            worker: Err("offline".into()),
        });
        let doc = studio.doc.as_mut().unwrap();
        studio.end = 48_000;
        doc.locations = (1..=8)
            .map(|number| brotools_engine::Location {
                number,
                name: format!("Place {number}"),
                start: u64::from(number) * 1000,
                end: None,
                comments: String::new(),
                general: Default::default(),
            })
            .collect();
        for (n, button) in [
            Button::F1,
            Button::F2,
            Button::F3,
            Button::F4,
            Button::F5,
            Button::F6,
            Button::F7,
            Button::F8,
        ]
        .into_iter()
        .enumerate()
        {
            let down = Event::Button { button, down: true };
            let at = studio.cursor;
            studio.heed(0, down, false);
            studio.heed(
                0,
                Event::Button {
                    button,
                    down: false,
                },
                true,
            );
            assert_eq!(studio.cursor, at);
            studio.heed(0, down, true);
            assert_eq!(studio.cursor, (n as u64 + 1) * 1000);
        }
    }
    fn vox(studio: &Studio) -> &Track {
        &studio.doc.as_ref().unwrap().tracks[1]
    }

    #[test]
    fn a_held_fader_is_one_edit_and_dialogs_keep_it_out() {
        let mut studio = studio();
        let id = studio.surfaces.ids[1];
        let on = Target::Track(id);
        let fader = |position| Event::Fader { on, position };
        studio.heed(0, Event::Touch { on, held: true }, true);
        for step in 1..=5 {
            studio.heed(0, fader(step as f32 / 10.), true);
        }
        assert!(studio.surfaces.holding());
        assert!((mix::throw(vox(&studio).gain) - 0.5).abs() < 1e-3);
        studio.heed(0, fader(0.9), false);
        assert!((mix::throw(vox(&studio).gain) - 0.5).abs() < 1e-3);
        // Letting go counts even while a dialog is open.
        studio.heed(0, Event::Touch { on, held: false }, false);
        assert!(!studio.surfaces.holding());
        studio.action(Action::Undo(false));
        assert_eq!(vox(&studio).gain, 1.);
        assert_eq!(studio.history.done(), 0);
    }
    #[test]
    fn the_buttons_of_a_board_give_its_knobs_and_faders_other_controls() -> Result<()> {
        use brotools_engine::{AutomationMode, plugins::Insert};
        let mut studio = studio();
        let mut doc = studio.doc.clone().unwrap();
        let send = |gain| brotools_engine::Send {
            bus: "Verb".into(),
            gain,
            ..Default::default()
        };
        doc.tracks[1].routing.sends = vec![send(1.), send(0.25)];
        doc.tracks[1].inserts = vec![Insert::new("trim"), Insert::new("eq7")];
        studio.refresh(doc, studio.path.clone(), MediaPool::default())?;
        studio.paste_target = Some(1);
        let profile = built_in().into_iter().find(|p| p.name == "Mackie Control");
        let mut board = brotools_surface::Surface::new(&profile.ok_or("no board")?)?;
        board.connect(0, Duration::ZERO);
        let mut now = Duration::from_secs(2);
        // What the board sends is carried out, and what it is shown then comes back.
        let mut press = |studio: &mut Studio, bytes: &[u8]| {
            board.receive(0, bytes, now);
            for event in board.events() {
                studio.heed(0, event, true);
            }
            now += Duration::from_millis(700);
            board.show(&studio.shown(), now);
            board.output(0)
        };
        let gains = |s: &Studio| [0, 1].map(|n| vox(s).routing.sends[n].gain);
        let holds = |out: &[u8], part: &[u8]| out.windows(part.len()).any(|w| w == part);
        press(&mut studio, &[]);
        // Sends: once for A, and once more for B, of the second strip.
        press(&mut studio, &[0x90, 0x29, 127, 0x90, 0x29, 0]);
        let out = press(&mut studio, &[0x90, 0x29, 127, 0x90, 0x29, 0]);
        assert!(holds(&out, b"-12.0"));
        press(&mut studio, &[0xb0, 0x11, 5]);
        let [a, b] = gains(&studio);
        assert!(a == 1. && b > 0.25, "{b}");
        assert_eq!(vox(&studio).pan, None);
        // Flipped, the fader has the send and its motor goes there. The knob has the
        // volume. A hold is one step.
        let out = press(&mut studio, &[0x90, 0x32, 127, 0x90, 0x32, 0]);
        assert!(holds(&out, &[0x90, 0x32, 127]) && out.contains(&0xe1));
        studio.commit_pending_mix();
        let steps = studio.history.done();
        press(&mut studio, &[0x90, 0x69, 127, 0xe1, 0, 0x10]);
        press(&mut studio, &[0xe1, 0, 0x20, 0x90, 0x69, 0]);
        let low = mix::gain_at(0x1000 as f32 / 16383.);
        assert!((gains(&studio)[1] - low).abs() < 1e-5 && vox(&studio).gain == 1.);
        studio.commit_pending_mix();
        assert_eq!(studio.history.done(), steps + 1);
        press(&mut studio, &[0xb0, 0x11, 0x41]);
        assert!(vox(&studio).gain < 1.);
        press(&mut studio, &[0x90, 0x32, 127, 0x90, 0x32, 0]);
        // The first EQ, whose controls lie on all eight knobs, with their names.
        let out = press(&mut studio, &[0x90, 0x2c, 127, 0x90, 0x2c, 0]);
        let first = studio.shown().knobs.ok_or("no knobs")?[0].clone();
        let name = first.name.chars().take(3).collect::<String>();
        assert!(holds(&out, name.as_bytes()), "{first:?}");
        let before = vox(&studio).inserts.clone();
        press(&mut studio, &[0xb0, 0x17, 3]);
        assert_eq!(vox(&studio).inserts[0], before[0]);
        assert_ne!(vox(&studio).inserts[1].params, before[1].params);
        // The mode of the selected track, with its lamp.
        let out = press(&mut studio, &[0x90, 0x4d, 127, 0x90, 0x4d, 0]);
        let mode = |s: &Studio| vox(s).props.automation.mode;
        assert_eq!(mode(&studio), AutomationMode::Touch);
        assert!(holds(&out, &[0x90, 0x4d, 127]) && holds(&out, &[0x90, 0x4a, 0]));
        // There is no second location to go to.
        press(&mut studio, &[0x90, 0x37, 127, 0x90, 0x37, 0]);
        assert_eq!(studio.status, "There is no memory location 2");
        Ok(())
    }
    #[test]
    fn digi_channel_controls_follow_the_selected_strip_and_window() -> Result<()> {
        use brotools_engine::plugins::Insert;
        use brotools_surface::On;
        let mut studio = studio();
        let mut doc = studio.doc.clone().unwrap();
        doc.tracks[1].routing.sends = (0..10)
            .map(|_| brotools_engine::Send {
                bus: "Verb".into(),
                gain: 0.25,
                ..Default::default()
            })
            .collect();
        doc.tracks[1].inserts = vec![Insert::new("trim"), Insert::new("eq7")];
        doc.tracks.push(Track::master_fader("Main", false, None));
        studio.refresh(doc, studio.path.clone(), MediaPool::default())?;
        studio.paste_target = Some(1);
        let press = |studio: &mut Studio, button| {
            studio.heed(0, Event::Button { button, down: true }, true)
        };
        press(&mut studio, Button::ChannelPanSend);
        let knobs = studio.shown().knobs.unwrap();
        assert_eq!(knobs.len(), 8);
        assert!(knobs[1].name.starts_with("A "));
        press(&mut studio, Button::Right);
        let knobs = studio.shown().knobs.unwrap();
        assert_eq!(knobs.len(), 4);
        assert!(knobs[3].name.starts_with("J "));
        let On::Bond(on) = knobs[3].on else {
            panic!("missing send")
        };
        studio.heed(0, Event::Turn { on, ticks: 4 }, true);
        assert!(vox(&studio).routing.sends[9].gain > 0.25);
        assert_eq!(vox(&studio).routing.sends[0].gain, 0.25);
        press(&mut studio, Button::ChannelInsert);
        press(&mut studio, Button::ChannelInsert);
        assert_eq!(studio.shown().assignment, "PB");
        press(&mut studio, Button::PluginWindow);
        assert!(
            studio.rack_at(1, 1).is_some() && studio.shown().lights.contains(&Button::PluginWindow)
        );
        press(&mut studio, Button::PluginWindow);
        assert!(studio.rack_at(1, 1).is_none());
        press(&mut studio, Button::MasterFaders);
        let view = studio.shown();
        assert_eq!(view.tracks.len(), 1);
        assert_eq!(view.tracks[0].name, "Main");
        assert_eq!(studio.shown_on(1).tracks.len(), 4);
        press(&mut studio, Button::MasterFaders);
        assert_eq!(studio.shown().tracks.len(), 4);
        Ok(())
    }
    #[test]
    fn strips_keep_their_numbers_when_tracks_move() {
        let mut studio = studio();
        let (vox_id, verb_id) = (studio.surfaces.ids[1], studio.surfaces.ids[2]);
        let mut next = studio.doc.clone().unwrap();
        next.tracks.remove(0);
        let path = studio.path.clone();
        studio.refresh(next, path, MediaPool::default()).unwrap();
        assert_eq!(studio.surfaces.ids, [vox_id, verb_id]);
        let key = StripKey::Mute;
        studio.heed(0, Event::Strip { track: vox_id, key }, true);
        let doc = studio.doc.as_ref().unwrap();
        assert_eq!(
            doc.tracks.iter().map(|t| t.mute).collect::<Vec<_>>(),
            [true, false]
        );
        let key = StripKey::Solo;
        for on in [true, true, false] {
            studio.heed(
                0,
                Event::Set {
                    track: verb_id,
                    key,
                    on,
                },
                true,
            );
            assert_eq!(studio.solo.has(1), on);
        }
    }
    #[test]
    fn a_track_of_notes_is_armed_and_disarmed() {
        let mut studio = studio();
        studio.add_midi(None).unwrap();
        let (i, key) = (3, StripKey::Arm);
        let track = studio.surfaces.ids[i];
        for on in [true, true, false, false] {
            studio.heed(0, Event::Set { track, key, on }, true);
            assert_eq!(studio.arm.keys().contains(&i), on);
            assert_eq!(studio.arm.ready(i), on);
            assert_eq!(studio.shown().tracks[i].arm, on);
        }
    }
    #[test]
    fn a_wide_strip_moves_both_sides_and_centers_apart() {
        let mut studio = studio();
        let id = studio.surfaces.ids[1];
        studio.doc.as_mut().unwrap().tracks[1].pan = Some(brotools_engine::Pan {
            left: -1.,
            right: Some(0.5),
            center: -3.,
        });
        studio.heed(
            0,
            Event::Pan {
                track: id,
                ticks: 10,
            },
            true,
        );
        let pan = vox(&studio).pan.unwrap();
        assert!((pan.left + 0.8).abs() < 1e-6 && (pan.right.unwrap() - 0.7).abs() < 1e-6);
        assert!(studio.surfaces.holding());
        let key = StripKey::Pot;
        studio.heed(0, Event::Strip { track: id, key }, true);
        let pan = vox(&studio).pan.unwrap();
        assert_eq!((pan.left, pan.right), (-1., Some(1.)));
    }
    #[test]
    fn a_pan_moves_from_where_it_rests_without_automation() -> Result<()> {
        let mut studio = studio();
        let id = studio.surfaces.ids[1];
        let mut doc = studio.doc.clone().unwrap();
        let point = |frame, left, right| brotools_engine::PanPoint {
            frame,
            left,
            right: Some(right),
            step: false,
        };
        doc.tracks[1].pan = Some(brotools_engine::Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        });
        doc.tracks[1].pan_points = vec![point(0, -0.5, 0.5), point(9_000, 0., 1.)].into();
        studio.refresh(doc, studio.path.clone(), MediaPool::default())?;
        let sides = |studio: &Studio| {
            let pan = groups::shown(studio.doc.as_ref().unwrap(), 1).pan.unwrap();
            (pan.left, pan.right.unwrap())
        };
        let turn = |studio: &mut Studio| {
            studio.heed(
                0,
                Event::Pan {
                    track: id,
                    ticks: 5,
                },
                true,
            )
        };
        let to = |studio: &mut Studio, at| studio.heed(0, Event::PanTo { track: id, at }, true);
        let before = studio.doc.clone();
        turn(&mut studio);
        to(&mut studio, 0.1);
        assert_eq!(studio.doc, before);
        studio.set_automation(1, brotools_engine::AutomationMode::Off)?;
        assert_eq!(sides(&studio), (-0.5, 0.5));
        // It keeps the width that it is heard with.
        to(&mut studio, 0.25);
        assert_eq!(sides(&studio), (-0.25, 0.75));
        // The knob shows that place too, and not the one of the automation.
        let pot = |studio: &Studio| {
            let state = studio.shown();
            state.tracks.into_iter().find(|t| t.id == id).unwrap().pot
        };
        assert_eq!(pot(&studio), Pot::Pan(0.25));
        turn(&mut studio);
        let (left, right) = sides(&studio);
        assert!((left + 0.15).abs() < 1e-6 && (right - 0.85).abs() < 1e-6);
        Ok(())
    }
    #[test]
    fn a_place_sent_twice_changes_nothing_more() {
        let mut studio = studio();
        let track = studio.surfaces.ids[1];
        studio.doc.as_mut().unwrap().tracks[1].pan = Some(brotools_engine::Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        });
        let sides = |studio: &Studio| {
            let pan = vox(studio).pan.unwrap();
            (pan.left, pan.right.unwrap())
        };
        let to = |at| Event::PanTo { track, at };
        for (at, both) in [(1., (1., 1.)), (0.5, (0., 1.)), (-0.75, (-1., -0.5))] {
            for _ in 0..3 {
                studio.heed(0, to(at), true);
                assert_eq!(sides(&studio), both);
            }
        }
        // Back in the middle the strip is as wide as before the move.
        studio.heed(0, to(0.), true);
        assert_eq!(sides(&studio), (-1., 1.));
        // An edit still open elsewhere does not bring back an older width.
        studio.heed(0, Event::Pan { track, ticks: 10 }, true);
        assert!(studio.mix_before.is_some());
        studio.heed(0, to(0.), true);
        let (left, right) = sides(&studio);
        assert!((left + 0.9).abs() < 1e-6 && (right - 0.9).abs() < 1e-6);
        studio.heed(
            0,
            Event::Strip {
                track,
                key: StripKey::Pot,
            },
            true,
        );
        // Undo brings the old width back for good.
        studio.commit_pending_mix();
        let before = sides(&studio);
        studio.heed(0, to(0.75), true);
        studio.action(Action::Undo(false));
        assert_eq!(sides(&studio), before);
        studio.doc.as_mut().unwrap().tracks[1]
            .pan
            .as_mut()
            .unwrap()
            .left = 0.;
        studio.heed(0, to(0.), true);
        assert_eq!(sides(&studio), (-0.5, 0.5));
        studio.heed(
            0,
            Event::Strip {
                track,
                key: StripKey::Pot,
            },
            true,
        );
        studio.heed(
            0,
            Event::Strip {
                track,
                key: StripKey::Pot,
            },
            true,
        );
        // The fader and the buttons leave a pan move alone.
        studio.heed(0, to(1.), true);
        let on = Target::Track(track);
        studio.heed(0, Event::Fader { on, position: 0.5 }, true);
        studio.heed(
            0,
            Event::Strip {
                track,
                key: StripKey::Mute,
            },
            true,
        );
        studio.heed(0, to(0.), true);
        assert_eq!(sides(&studio), (-1., 1.));
        // Coming back to the same place another way keeps the new width.
        studio.heed(0, to(1.), true);
        for ticks in [-50, 50] {
            studio.heed(0, Event::Pan { track, ticks }, true);
        }
        studio.heed(0, to(0.), true);
        assert_eq!(sides(&studio), (0., 0.));
        studio.commit_pending_mix();
        studio.doc.as_mut().unwrap().tracks[1]
            .pan
            .as_mut()
            .unwrap()
            .right = Some(1.);
        studio.heed(
            0,
            Event::Strip {
                track,
                key: StripKey::Pot,
            },
            true,
        );
        studio.commit_pending_mix();
        studio.heed(0, to(0.5), true);
        for _ in 0..2 {
            studio.action(Action::Undo(false));
        }
        assert_eq!(sides(&studio), (0., 1.));
        studio.heed(0, to(0.), true);
        assert_eq!(sides(&studio), (-0.5, 0.5));
        studio.heed(
            0,
            Event::Strip {
                track,
                key: StripKey::Pot,
            },
            true,
        );
        // A strip rests by itself, whatever turns elsewhere.
        studio.heed(0, to(0.5), true);
        let wide = studio.surfaces.wide.get_mut(&track).unwrap();
        wide.when = Instant::now().checked_sub(REST).unwrap();
        studio.surfaces.turned = Some(Instant::now());
        studio.heed(0, to(0.), true);
        assert_eq!(sides(&studio), (-0.5, 0.5));
        studio.heed(
            0,
            Event::Strip {
                track,
                key: StripKey::Pot,
            },
            true,
        );
        // A later move starts from what the last one left.
        studio.heed(0, to(0.5), true);
        studio.commit_pending_mix();
        studio.heed(0, to(0.5), true);
        assert_eq!(sides(&studio), (0., 1.));
    }
    #[test]
    fn a_tap_on_a_winding_button_moves_the_cursor() {
        let mut studio = studio();
        studio.end = 480_000;
        studio.cursor = 240_000;
        let tap = |studio: &mut Studio, button, free| {
            for down in [true, false] {
                studio.heed(0, Event::Button { button, down }, free);
            }
        };
        // One unit of the counter, like a click on the screen. First bars.
        tap(&mut studio, Button::Forward, true);
        assert_eq!(studio.cursor, 336_000);
        tap(&mut studio, Button::Rewind, true);
        assert_eq!(studio.cursor, 240_000);
        tap(&mut studio, Button::Forward, false);
        assert_eq!(studio.cursor, 240_000);
        studio.units = rulers::Units::Timecode;
        tap(&mut studio, Button::Forward, true);
        assert_eq!(studio.cursor, 241_600);
        // It can also last for some looks at the clock.
        let ctx = egui::Context::default();
        let turn = |down| Event::Button {
            button: Button::Forward,
            down,
        };
        studio.heed(0, turn(true), true);
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(5));
            studio.wind(&ctx, true);
        }
        assert_eq!(studio.cursor, 243_200);
        // Held for longer, it goes on.
        studio.surfaces.winding.as_mut().unwrap().2 = Instant::now();
        std::thread::sleep(Duration::from_millis(5));
        studio.wind(&ctx, true);
        assert!(studio.cursor > 245_000);
        studio.heed(0, turn(false), true);
        assert!(studio.surfaces.winding.is_none());
    }
    #[test]
    fn a_move_goes_on_while_any_mouse_button_is_down() {
        use egui::PointerButton::{Middle, Primary, Secondary};
        for button in [Primary, Secondary, Middle] {
            let mut studio = studio();
            studio.surfaces.desks.push(Desk {
                way: Way::Midi,
                hui: false,
                profile: "HUI".into(),
                own: None,
                main: 0,
                pairs: vec![],
                worker: Err("not started".into()),
            });
            studio.mix_before = studio.doc.clone();
            let ctx = egui::Context::default();
            for pressed in [true, false] {
                let events = vec![egui::Event::PointerButton {
                    pos: egui::Pos2::ZERO,
                    button,
                    pressed,
                    modifiers: Default::default(),
                }];
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| _ = studio.surfaces(ctx, true));
                assert_eq!(studio.mix_before.is_some(), pressed, "{button:?}");
            }
        }
    }
    #[test]
    fn a_knob_at_rest_lets_the_window_sleep() {
        let mut studio = studio();
        let desk = Desk {
            way: Way::Midi,
            hui: false,
            profile: "HUI".into(),
            own: None,
            main: 0,
            pairs: vec![],
            worker: Err("not started".into()),
        };
        studio.surfaces.desks.push(desk);
        let ctx = egui::Context::default();
        let look = |studio: &mut Studio| {
            let _ = ctx.run(Default::default(), |ctx| _ = studio.surfaces(ctx, true));
        };
        studio.surfaces.turned = Some(Instant::now());
        look(&mut studio);
        assert!(studio.surfaces.turned.is_some());
        studio.surfaces.turned = Instant::now().checked_sub(REST);
        look(&mut studio);
        assert!(studio.surfaces.turned.is_none());
    }
    #[test]
    fn a_slow_list_of_ports_does_not_hold_the_window() {
        let ctx = egui::Context::default();
        let (mut panel, mut asked) = (Panel::new(), None);
        let until = |panel: &mut Panel, asked: &mut Asked| {
            let end = Instant::now() + Duration::from_secs(20);
            while asked.is_some() {
                assert!(Instant::now() < end);
                panel.seen(asked);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let (go, wait) = std::sync::mpsc::channel::<()>();
        panel.look(&mut asked, &ctx, move || {
            let _ = wait.recv();
            Ok((
                Names {
                    inputs: vec!["Desk".into()],
                    outputs: vec![],
                },
                Some("Direct USB · unavailable".into()),
            ))
        });
        panel.seen(&mut asked);
        // Another click does not start another one, nor does another window.
        panel.look(&mut asked, &ctx, || panic!("asked twice"));
        assert!(asked.is_some() && panel.names.inputs.is_empty());
        let mut surfaces = Surfaces {
            asked,
            ..Default::default()
        };
        surfaces.open(&ctx);
        let (mut panel, mut asked) = (surfaces.panel.unwrap(), surfaces.asked);
        drop(go);
        until(&mut panel, &mut asked);
        assert_eq!(panel.names.inputs, ["Desk"]);
        assert_eq!(panel.error, "Direct USB · unavailable");
        panel.look(&mut asked, &ctx, || Ok((Names::default(), None)));
        until(&mut panel, &mut asked);
        assert!(panel.error.is_empty());
        panel.look(&mut asked, &ctx, || Err("no ports".into()));
        until(&mut panel, &mut asked);
        assert_eq!(panel.error, "no ports");
    }
    #[test]
    fn a_port_belongs_to_one_unit() {
        let pair = |input: &str, output: &str| Pair {
            input: input.into(),
            output: output.into(),
        };
        let one = [pair("A in", "A out"), pair("B in", "B out")];
        assert_eq!(clash(&one, &[], Way::Midi), None);
        let said = clash(
            &[pair("A in", "A out"), pair("A in", "B out")],
            &[],
            Way::Midi,
        );
        assert_eq!(said.unwrap(), "A in is already used by unit 1");
        let said = clash(
            &[pair("A in", "A out"), pair("B in", "A out")],
            &[],
            Way::Midi,
        );
        assert_eq!(said.unwrap(), "A out is already used by unit 1");
        let any = [
            pair("0.0.0.0:0", "10.0.0.2:10023"),
            pair("0.0.0.0:0", "10.0.0.3:10023"),
        ];
        assert_eq!(clash(&any, &[], Way::Osc), None);
        assert!(clash(&any, &[], Way::Midi).is_some());
        let fixed = [pair("0.0.0.0:9000", ""), pair("0.0.0.0:9000", "")];
        assert!(clash(&fixed, &[], Way::Osc).is_some());
        // Ports not chosen yet are no clash.
        assert_eq!(
            clash(&[Pair::default(), Pair::default()], &[], Way::Midi),
            None
        );
        let desk = Desk {
            way: Way::Midi,
            hui: false,
            profile: "HUI".into(),
            own: None,
            main: 0,
            pairs: one.to_vec(),
            worker: Err("not started".into()),
        };
        let said = clash(&[pair("C in", "B out")], &[desk], Way::Midi);
        assert_eq!(said.unwrap(), "B out is already used by HUI");
        // Nor does it serve a keyboard at the same time.
        let keyboards = ["B in".to_owned()];
        let said = played(&one, &keyboards).unwrap();
        assert!(said.starts_with("B in is already used for notes"), "{said}");
        assert_eq!(played(&one[..1], &keyboards), None);
    }
    #[test]
    fn setups_survive_a_restart() {
        let maker = String::from_utf8(vec![65, 118, 105, 100]).unwrap();
        for model in ["S1", "S3", "Dock", "Artist series"] {
            let old = format!("{maker} {model}");
            let saved = json!([{"profile":old,"ports":[["input","output"]]},{"profile":old,"ports":[],"own":"custom"}]);
            let read = understood(&saved);
            assert_eq!(read[0].0, model);
            assert_eq!(read[1].0, old);
            assert!(built_in().iter().any(|p| p.name == model));
        }
        let pairs = vec![Pair {
            input: "X-Touch in".into(),
            output: "X-Touch out".into(),
        }];
        let mut surfaces = Surfaces::default();
        surfaces.desks.push(Desk {
            way: Way::Midi,
            hui: false,
            profile: "HUI".into(),
            own: None,
            main: 2,
            pairs: pairs.clone(),
            worker: Err("not started".into()),
        });
        let read = understood(&surfaces.written());
        assert_eq!(read, [("HUI".to_owned(), 2, pairs, None)]);
        assert!(understood(&json!({"profile": 1})).is_empty());
        assert!(understood(&json!([{"profile": "HUI", "ports": [["one"]]}])).is_empty());
    }
    #[test]
    fn a_tablet_moves_a_fader_and_hears_back() -> Result<()> {
        let tablet = UdpSocket::bind("127.0.0.1:0")?;
        tablet.set_read_timeout(Some(Duration::from_millis(20)))?;
        // A port that was free a moment ago.
        let listen = UdpSocket::bind("127.0.0.1:0")?.local_addr()?;
        let pair = Pair {
            input: listen.to_string(),
            output: tablet.local_addr()?.to_string(),
        };
        let ctx = egui::Context::default();
        let mut studio = studio();
        let desk = Desk::new("OSC tablet".into(), 0, vec![pair], &[], &ctx);
        assert!(desk.worker.is_ok());
        studio.surfaces.desks.push(desk);
        let osc = |address: &str, value: f32| {
            let mut bytes = address.as_bytes().to_vec();
            bytes.resize((bytes.len() / 4 + 1) * 4, 0);
            bytes.extend(b",f\0\0");
            bytes.extend(value.to_be_bytes());
            bytes
        };
        let until = Instant::now() + Duration::from_secs(5);
        let mut buffer = [0; 2048];
        let mut named = false;
        while (mix::throw(vox(&studio).gain) - 0.25).abs() > 1e-3 || !named {
            assert!(
                Instant::now() < until,
                "gain {}, named {named}",
                vox(&studio).gain
            );
            let _ = ctx.run(Default::default(), |ctx| _ = studio.surfaces(ctx, true));
            // The screen shows the name of the second strip.
            if let Ok(size) = tablet.recv(&mut buffer) {
                named |= buffer[..size].windows(3).any(|w| w == b"Vox");
            }
            // A finger that is down before there are tracks holds none of them
            // until it lifts, so only say hello until the names are there.
            let address = if named { "/strip/2/fader" } else { "/hello" };
            tablet.send_to(&osc(address, 0.25), listen)?;
        }
        Ok(())
    }
    #[test]
    fn stop_takes_back_a_pressed_record() {
        let mut studio = studio();
        studio.button(Button::Record);
        assert!(studio.tape.ready);
        let stop = Event::Button {
            button: Button::Stop,
            down: true,
        };
        // A dialog holds the session.
        studio.heed(0, stop, false);
        assert!(!studio.tape.ready && studio.playback.is_none());
    }
}
