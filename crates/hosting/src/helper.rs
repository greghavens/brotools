//! The other side: what runs in the helper process.
use super::{
    Result, Unit,
    clap::Told,
    table::{Stamp, Table},
    units::{self, Door},
    wire::{
        Answer, Ask, GREETING, HandMove, KNOBS, Long, Pane, Rides, Saved, Show, VERSION, accepted,
    },
};
use brotools_engine::plugins::value_at;
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

/// How often it looks whether the plug-in changed, and has said its state.
const LOOK: Duration = Duration::from_millis(50);
const SOON: Duration = Duration::from_millis(2);
/// The same while a hand can move something.
const MOVES: Duration = Duration::from_millis(10);
/// A plug-in that changes all the time says its state this often.
const REST: Duration = Duration::from_secs(1);
/// How long the last state is waited for. Bro Tools waits a little longer before
/// it ends the helper.
pub(crate) const LAST: Duration = Duration::from_millis(1500);
/// Blocks that go ahead of a part of something long, while there are any.
const AHEAD: u32 = 4;
/// How long the audio waits for a state that is laid, so that no block is lost by that. Bro
/// Tools has blocks on their way for longer than this.
const BRIEF: Duration = Duration::from_millis(5);

/// What a plug-in tells by itself.
#[derive(Clone, Debug)]
pub enum News {
    /// What it wants to be given back is something else now.
    State,
    Tail(u32),
    /// It has moved a control.
    Moved(u32, f64),
    /// Its controls are others.
    Knobs(Arc<Table>),
    /// Its own window has come or gone.
    Window(u64, Pane),
    /// A hand has moved something in there.
    Hand(HandMove),
}
/// The controls that automation moves, on the side of the plug-in. Each stays where it was
/// told to last, whatever the plug-in does with it. What it does is no edit.
struct Driven {
    knobs: Arc<Table>,
    all: HashMap<u32, Aim>,
    /// Those that are to be set again with the next block.
    again: Vec<u32>,
}
struct Aim {
    spot: f32,
    /// To be set again, and noted for that.
    again: bool,
    noted: bool,
}
/// The place of a control that can be moved, and the value that it gets there.
fn aimed(knobs: &Table, id: u32, spot: f32) -> Option<(usize, f64)> {
    let place = knobs.place(id)?;
    let knob = knobs.get(place)?;
    let [least, most] = knob.range();
    let moves = knob.kind.automated && !knob.kind.shows;
    moves.then(|| (place, value_at(least, most, knob.kind.steps, spot)))
}
/// So much of its way apart counts as the same place for a hand.
const NEAR: f64 = 1e-4;
impl Driven {
    fn new(knobs: Arc<Table>) -> Self {
        // None is added in the midst of the audio that would need more room.
        Self {
            knobs,
            all: HashMap::with_capacity(KNOBS),
            again: Vec::with_capacity(KNOBS),
        }
    }
    /// It has these by now, so each is set again.
    fn renew(&mut self, knobs: Arc<Table>) {
        self.knobs = knobs;
        for (id, aim) in &mut self.all {
            Self::note(&mut self.again, *id, aim);
        }
    }
    /// Whoever moved them is gone, so each goes to where the session has it.
    fn leave(&mut self, unit: &mut dyn Unit, hands: &Hands) {
        self.again.clear();
        for (id, _) in self.all.drain() {
            if let Some(value) = hands.kept.get(&id) {
                unit.set(id, *value);
            }
        }
    }
    fn near(&self, place: usize) -> f64 {
        self.knobs.get(place).map_or(0., |k| k.most - k.least) * NEAR
    }
    fn note(list: &mut Vec<u32>, id: u32, aim: &mut Aim) {
        aim.again = true;
        if !std::mem::replace(&mut aim.noted, true) {
            list.push(id);
        }
    }
    /// The plug-in has this one there by now. Returns whether that is no edit.
    fn holds(&mut self, id: u32, value: f64) -> bool {
        let Some(aim) = self.all.get_mut(&id) else {
            return false;
        };
        aim.again = false;
        if let Some((place, wanted)) = aimed(&self.knobs, id, aim.spot) {
            let way = self.knobs.get(place).map_or(0., |k| k.most - k.least);
            if (wanted - value).abs() > 1e-6 * way {
                Self::note(&mut self.again, id, aim);
            }
        }
        true
    }
    /// Somebody has set this one where it stands without automation.
    fn was_set(&mut self, id: u32) {
        if let Some(aim) = self.all.get_mut(&id) {
            Self::note(&mut self.again, id, aim);
        }
    }
    /// Moves them for the next block.
    fn ride(&mut self, unit: &mut dyn Unit, rides: &Rides, hands: &mut Hands) {
        // One that a hand has is set again once that has let go.
        for at in (0..self.again.len()).rev() {
            let id = self.again[at];
            if let Some(aim) = self.all.get_mut(&id)
                && let Some((place, value)) = aimed(&self.knobs, id, aim.spot)
                && hands.keeps(id, value, self.near(place))
            {
                continue;
            }
            self.again.swap_remove(at);
            let Some(aim) = self.all.get_mut(&id) else {
                continue;
            };
            aim.noted = false;
            if std::mem::take(&mut aim.again)
                && let Some((place, value)) = aimed(&self.knobs, id, aim.spot)
            {
                unit.ride(place, 0, value);
            }
        }
        let within = unit.rides_within();
        for &(id, at, spot) in rides.all() {
            if self.all.len() >= KNOBS && !self.all.contains_key(&id) {
                continue;
            }
            let aim = self.all.entry(id).or_insert(Aim {
                spot,
                again: false,
                noted: false,
            });
            aim.spot = spot;
            let Some((place, value)) = aimed(&self.knobs, id, spot) else {
                continue;
            };
            let way = self.knobs.get(place).map_or(0., |k| k.most - k.least);
            let near = NEAR * way;
            if hands.keeps(id, value, near) {
                Self::note(&mut self.again, id, aim);
            } else if within || at == 0 {
                unit.ride(place, at.into(), value);
                aim.again = false;
            } else {
                // Not ahead of its time, so the next block begins with it.
                Self::note(&mut self.again, id, aim);
            }
        }
    }
}
/// How a plug-in is to be opened.
pub struct Opening<'a> {
    pub name: &'a str,
    pub rate: u32,
    /// For a file, where nobody waits for the audio.
    pub offline: bool,
    /// Its key input has a source.
    pub keyed: bool,
    /// What it wants to be given back, before its controls are set.
    pub state: Option<&'a [u8]>,
    /// As they were set, one after the other. See `wire::accepted`.
    pub values: &'a [(u32, f64)],
}
/// The same as `serve`, with the plug-ins for tests alone.
pub fn run(
    from: impl Read + Send + 'static,
    to: impl Write,
    gone: impl FnOnce() + Send + 'static,
) -> Result<()> {
    serve(from, to, gone, test_unit)
}
fn test_unit(how: Opening) -> Result<Box<dyn Unit>> {
    let mut unit = units::open(how.name)?;
    if let Some(state) = how.state {
        unit.load(state)?;
    }
    for (id, value) in accepted(&unit.knobs(), how.values) {
        unit.set(id, value);
    }
    Ok(unit)
}
/// Tells what a file has instead. `look` runs the code of the file, and whatever it
/// does to this process then is the fault of the file. It begins once the other end has
/// heard that this one is up, as a crash can take along what is still on its way.
pub fn tell(mut to: impl Read + Write, look: impl FnOnce() -> Result<Told>) -> Result<()> {
    to.write_all(&GREETING)?;
    to.flush()?;
    to.read_exact(&mut [0])?;
    let told = look().unwrap_or_else(|e| Told::Refused(e.to_string()));
    Answer::Told(serde_json::to_vec(&told)?.into()).write(&mut to)
}
/// A control that a hand is on in the window of the plug-in, or was a moment ago.
#[derive(Default)]
struct Held {
    /// Since when nobody is on it any more.
    off: Option<Instant>,
    /// Where the hand had it last.
    to: Option<f64>,
}
/// How long Bro Tools may take to answer what a hand did.
const ECHO: Duration = Duration::from_millis(400);
/// What comes from Bro Tools for a control that a hand is on is held back. It is older than
/// what the hand does, until Bro Tools has answered with the same value. If that does not
/// come in time, as the edit was refused, the plug-in gets what was held back. So in the end
/// it always stands where the session has it.
struct Hands {
    held: HashMap<u32, Held>,
    /// Where the session has every control, without automation.
    kept: HashMap<u32, f64>,
}
impl Hands {
    fn new(knobs: &Table) -> Self {
        // Nothing more is needed in the midst of the audio.
        let mut own = Self {
            held: HashMap::with_capacity(KNOBS),
            kept: HashMap::with_capacity(KNOBS),
        };
        own.renew(knobs);
        own
    }
    /// It has these by now.
    fn renew(&mut self, knobs: &Table) {
        for (place, knob) in (0..).map_while(|n| Some((n, knobs.get(n)?))) {
            self.keep(knob.id, knobs.now(place));
        }
    }
    fn keep(&mut self, id: u32, value: f64) {
        if self.kept.len() < KNOBS || self.kept.contains_key(&id) {
            self.kept.insert(id, value);
        }
    }
    fn heed(&mut self, hand: HandMove) {
        let now = Some(Instant::now());
        match hand {
            HandMove::On(id) | HandMove::To(id, _) | HandMove::Off(id) => {
                if self.held.len() >= KNOBS && !self.held.contains_key(&id) {
                    return;
                }
                let fresh = !self.held.contains_key(&id);
                let own = self.held.entry(id).or_default();
                match hand {
                    HandMove::On(_) => own.off = None,
                    HandMove::To(_, to) => {
                        own.to = Some(to);
                        // One that is only told of where it is has nobody on it.
                        if fresh || own.off.is_some() {
                            own.off = now;
                        }
                    }
                    _ => own.off = now,
                }
            }
            HandMove::AllOff => self.held.values_mut().for_each(|h| h.off = h.off.or(now)),
        }
    }
    /// Whether this is not to be set there now. `near` is how far off still is the same.
    fn keeps(&mut self, id: u32, value: f64, near: f64) -> bool {
        let Some(own) = self.held.get(&id) else {
            return false;
        };
        let answers = own.to.is_none_or(|to| (to - value).abs() <= near);
        if own.off.is_some() && answers {
            self.held.remove(&id);
            return false;
        }
        true
    }
    /// One that has waited for an answer for too long, which is over with that.
    fn late(&mut self) -> Option<u32> {
        let late = |h: &Held| h.off.is_some_and(|t| t.elapsed() > ECHO);
        let id = *self.held.iter().find(|h| late(h.1))?.0;
        self.held.remove(&id);
        Some(id)
    }
}
/// What is on its way to Bro Tools beside the audio, and is never waited for by it.
struct Desk {
    /// The plug-in was asked for its state, for this number.
    asked: Option<u64>,
    /// Asked for since then.
    next: Option<u64>,
    /// It changed by itself.
    changed: bool,
    last: Option<Instant>,
    long: VecDeque<Long>,
    /// Blocks since the last part of something long.
    blocks: u32,
    /// The last edit that the plug-in has.
    edit: u64,
    /// Where automation has its controls.
    driven: Driven,
    hands: Hands,
    /// The plug-in has its window open.
    open: bool,
    /// Used again for each look.
    news: Vec<News>,
}
impl Desk {
    fn ask(&mut self, unit: &mut dyn Unit, number: u64) {
        if self.asked.is_some() {
            self.next = self.next.max(Some(number));
        } else {
            // First of all it stands where the session has it.
            let mut held = std::mem::take(&mut self.hands.held);
            held.keys().for_each(|id| self.lay(unit, *id));
            held.retain(|_, h| h.off.is_none());
            self.hands.held = held;
            unit.save();
            (self.asked, self.changed) = (Some(number), false);
        }
    }
    /// Puts a control where the session has it, or its automation.
    fn lay(&self, unit: &mut dyn Unit, id: u32) {
        let aim = self.driven.all.get(&id);
        if let Some((place, value)) = aim.and_then(|a| aimed(&self.driven.knobs, id, a.spot)) {
            unit.ride(place, 0, value);
        } else if let Some(value) = self.hands.kept.get(&id) {
            unit.set(id, *value);
        }
    }
    fn queue(&mut self, answer: &Answer) -> Result<()> {
        // One that does not fit is left out, and the plug-in goes on.
        match answer.long() {
            Ok(long) => self.long.extend(long),
            Err(e) => eprintln!("brotools helper: {e}"),
        }
        Ok(())
    }
    /// Passes on what the plug-in has done by itself.
    fn hear(&mut self, unit: &mut dyn Unit, to: &mut impl Write) -> Result<()> {
        unit.news(&mut self.news);
        let mut all = std::mem::take(&mut self.news);
        for news in all.drain(..) {
            match news {
                News::State => self.changed = true,
                News::Tail(tail) => Answer::Tail(tail).write(to)?,
                News::Window(number, pane) => {
                    self.open = pane == Pane::Open;
                    Answer::Window(number, pane).write(to)?;
                }
                News::Hand(hand) => {
                    self.changed |= matches!(hand, HandMove::To(..));
                    self.hands.heed(hand);
                    Answer::Hand(hand).write(to)?;
                }
                // It echoes what it was told, or is brought back to that.
                News::Moved(id, value) if self.driven.holds(id, value) => {}
                News::Moved(id, value) => {
                    self.changed = true;
                    self.hands.keep(id, value);
                    Answer::Moved(id, value, self.edit).write(to)?;
                }
                News::Knobs(knobs) => {
                    match &knobs.body {
                        Some(body) => self.long.push_back(Long::listed(body.clone())),
                        None => eprintln!("brotools helper: the controls make no sense"),
                    }
                    self.hands.renew(&knobs);
                    self.driven.renew(knobs);
                }
            }
        }
        self.news = all;
        while let Some(id) = self.hands.late() {
            self.changed = true;
            self.lay(unit, id);
        }
        Ok(())
    }
    /// Takes what is there, and asks for what is due.
    fn look(&mut self, unit: &mut dyn Unit, to: &mut impl Write, rest: Duration) -> Result<()> {
        self.hear(unit, to)?;
        if let Some(number) = self.asked
            && let Some(saved) = unit.saved()
        {
            self.queue(&Answer::Saved(number, saved))?;
            (self.asked, self.last) = (None, Some(Instant::now()));
            if let Some(number) = self.next.take() {
                self.ask(unit, number);
            }
        }
        let rested = self.last.is_none_or(|t| t.elapsed() >= rest);
        // What a hand does is not settled yet.
        let rested = rested && self.hands.held.is_empty();
        // The one before has to be on its way first, or they would pile up.
        if self.changed && self.asked.is_none() && self.long.is_empty() && rested {
            self.ask(unit, 0);
        }
        Ok(())
    }
    /// Sends one part of what is long.
    fn step(&mut self, to: &mut impl Write) -> Result<()> {
        self.blocks = 0;
        if let Some(long) = self.long.front_mut()
            && long.step(to)?
        {
            self.long.pop_front();
        }
        Ok(())
    }
    /// Answers all requests that are there, and says the state a last time. No audio
    /// is taken any more.
    fn close(
        &mut self,
        unit: &mut dyn Unit,
        asks: &Receiver<Result<Ask>>,
        to: &mut impl Write,
    ) -> Result<()> {
        let until = Instant::now() + LAST;
        self.hear(unit, to)?;
        // What is being said by now can be from before the last change.
        self.ask(unit, self.asked.unwrap_or(0));
        self.changed = false;
        loop {
            while let Ok(next) = asks.try_recv() {
                match next {
                    Ok(Ask::Save(number)) => self.ask(unit, number),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            self.look(unit, to, Duration::ZERO)?;
            if !self.long.is_empty() {
                self.step(to)?;
            } else if self.asked.is_none() {
                break;
            } else if Instant::now() >= until {
                let why = "the plug-in does not say its state in time";
                let number = self.next.max(self.asked).unwrap_or(0);
                Answer::Saved(number, Saved::Failed(why.into())).write(to)?;
                break;
            } else {
                thread::sleep(SOON);
            }
        }
        Answer::Done.write(to)
    }
}
/// Serves one plug-in until `from` ends. That is noticed even while the plug-in
/// hangs, and `gone` is called then. `open` makes the plug-in.
pub fn serve(
    mut from: impl Read + Send + 'static,
    mut to: impl Write,
    gone: impl FnOnce() + Send + 'static,
    open: impl FnOnce(Opening) -> Result<Box<dyn Unit>>,
) -> Result<()> {
    to.write_all(&GREETING)?;
    to.flush()?;
    // Bro Tools has only so many blocks on their way.
    let (ask, asks) = sync_channel(256);
    let doors = Arc::new(Mutex::new(None::<Door>));
    let way = doors.clone();
    thread::Builder::new().name("asks".into()).spawn(move || {
        loop {
            let mut next = Ask::read(&mut from);
            // Neither the audio nor the plug-in waits for what that takes. All that the
            // other thread needs of it is its number.
            if let Ok(Ask::Show(_) | Ask::Hide(_)) = &next {
                let mut door = way.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(door) = &mut *door {
                    let (number, show) = match &next {
                        Ok(Ask::Show(s)) => (s.number, true),
                        Ok(Ask::Hide(n)) => (*n, false),
                        _ => (0, false),
                    };
                    let short = match show {
                        true => Ask::Show(Show {
                            number,
                            ..Show::default()
                        }),
                        false => Ask::Hide(number),
                    };
                    if let Ok(whole) = std::mem::replace(&mut next, Ok(short)) {
                        door(whole);
                    }
                }
            }
            let end = next.is_err();
            if ask.send(next).is_err() || end {
                break;
            }
        }
        gone();
    })?;
    // The plug-in is gone behind this.
    let end = play(&asks, &mut to, open, &doors);
    // Stays until Bro Tools has read the last word and cut the line. Windows can throw
    // away what was not read yet when the one who said it ends.
    let until = Instant::now() + Duration::from_secs(1);
    while let Ok(Ok(_)) = asks.recv_timeout(until.saturating_duration_since(Instant::now())) {}
    end
}
fn play(
    asks: &Receiver<Result<Ask>>,
    to: &mut impl Write,
    open: impl FnOnce(Opening) -> Result<Box<dyn Unit>>,
    doors: &Mutex<Option<Door>>,
) -> Result<()> {
    let Ask::Open {
        version,
        rate,
        offline,
        keyed,
        id,
        state,
        values,
    } = asks.recv()??
    else {
        return Err("audio came before a plug-in was opened".into());
    };
    let refuse = |to: &mut _, why: String| {
        Answer::Refused(why.clone()).write(to)?;
        Err(why.into())
    };
    if version != VERSION {
        let why = format!("the helper speaks version {VERSION}, not {version}");
        return refuse(to, why);
    }
    if rate == 0 {
        return refuse(to, "there is no rate of zero".into());
    }
    let mut unit = match open(Opening {
        name: &id,
        rate,
        offline,
        keyed,
        state: state.as_deref(),
        values: &values,
    }) {
        Ok(unit) => unit,
        Err(e) => return refuse(to, e.to_string()),
    };
    drop(state);
    let own = unit.door();
    let door = own.is_some();
    *doors.lock().unwrap_or_else(PoisonError::into_inner) = own;
    let (latency, mut tail) = (unit.latency(), unit.tail());
    Answer::Ready {
        version,
        latency,
        tail,
        omitted: unit.omitted(),
        key: unit.key(),
        knobs: unit.knobs(),
    }
    .write(to)?;
    let mut last = None;
    let table = Arc::new(Table::new(unit.knobs(), 0, Stamp::default()));
    let mut desk = Desk {
        asked: None,
        next: None,
        changed: false,
        last: None,
        // Room for what comes in the midst of the audio.
        long: VecDeque::with_capacity(64),
        blocks: 0,
        edit: 0,
        hands: Hands::new(&table),
        driven: Driven::new(table),
        open: false,
        news: Vec::with_capacity(KNOBS),
    };
    let mut played = false;
    // What it takes on by now, and since when. All that was asked behind that waits.
    let mut laying = None::<(u64, Instant)>;
    let mut later = VecDeque::<Ask>::new();
    loop {
        if let Err(e) = unit.check() {
            return refuse(to, e.to_string());
        }
        while let Some((number, since)) = laying {
            match unit.laid() {
                Some(Ok(())) => {
                    Answer::Laid(number).write(to)?;
                    laying = None;
                    // Its controls are others now, and automation has its own of them again.
                    desk.hear(&mut *unit, to)?;
                }
                Some(Err(e)) => return refuse(to, e.to_string()),
                None if since.elapsed() < BRIEF => thread::sleep(Duration::from_micros(100)),
                None => break,
            }
        }
        // Before it plays Bro Tools does not listen, but it can ask.
        if laying.is_some() {
            desk.hear(&mut *unit, to)?;
        } else if played || desk.asked.is_some() {
            desk.look(&mut *unit, to, REST)?;
        }
        let long = !desk.long.is_empty();
        if long && desk.blocks >= AHEAD {
            desk.step(to)?;
        }
        // What it says of before is on its way first.
        let rests = desk.asked.is_none() && !long;
        let free = |a: &mut Ask| laying.is_none() && (rests || !matches!(a, Ask::Lay(..)));
        let waited = later.pop_front_if(free);
        let behind = waited.is_none();
        let next = if let Some(next) = waited {
            Ok(next)
        } else if long {
            match asks.try_recv() {
                Ok(next) => next,
                Err(TryRecvError::Empty) => {
                    desk.step(to)?;
                    continue;
                }
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        } else {
            let wait = match desk.asked.is_some() || laying.is_some() {
                true => SOON,
                false if desk.open || !desk.hands.held.is_empty() => MOVES,
                false => LOOK,
            };
            match asks.recv_timeout(wait) {
                Ok(next) => next,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        };
        let next = next?;
        let waits = matches!(
            next,
            Ask::Set(..) | Ask::Save(_) | Ask::Fix(_) | Ask::Anew | Ask::Lay(..)
        );
        let now = behind && matches!(next, Ask::Lay(..));
        if now || waits && behind && (laying.is_some() || !later.is_empty()) {
            later.push_back(next);
            continue;
        }
        let mut block = match next {
            Ask::Audio(block) => block,
            Ask::Lay(number, state) => {
                desk.hands.held.clear();
                unit.lay(state);
                laying = Some((number, Instant::now()));
                continue;
            }
            Ask::Set(id, value, edit) => {
                desk.hands.keep(id, value);
                let near = desk.driven.knobs.place(id);
                let near = near.map_or(0., |n| desk.driven.near(n));
                if !desk.hands.keeps(id, value, near) {
                    unit.set(id, value);
                }
                desk.driven.was_set(id);
                desk.edit = edit;
                continue;
            }
            Ask::Save(number) => {
                desk.ask(&mut *unit, number);
                continue;
            }
            Ask::Show(show) => {
                // Bro Tools listens to it from now on, whether it plays or not.
                played = true;
                if !door && !unit.show(&show) {
                    let why = "the plug-in has no window of its own here";
                    Answer::Window(show.number, Pane::None(why.into())).write(to)?;
                }
                continue;
            }
            Ask::Hide(number) => {
                if !door {
                    unit.hide(number);
                }
                continue;
            }
            Ask::Fix(id) => {
                desk.hands.held.remove(&id);
                desk.lay(&mut *unit, id);
                desk.changed = true;
                continue;
            }
            Ask::Anew => {
                desk.driven.leave(&mut *unit, &desk.hands);
                continue;
            }
            Ask::End => {
                // One that it takes back is over first.
                let until = Instant::now() + LAST;
                while laying.is_some() && unit.laid().is_none() {
                    if Instant::now() >= until {
                        return refuse(to, "it does not take its settings in time".into());
                    }
                    thread::sleep(SOON);
                }
                return desk.close(&mut *unit, asks, to);
            }
            Ask::Open { .. } => return Err("a second plug-in was asked for".into()),
        };
        // Behind a jump or a gap nothing from before may come out.
        let follows = |(turn, number)| turn == block.turn && block.number == number;
        let next = (block.turn, block.number.wrapping_add(1));
        if last.replace(next).is_some_and(|l| !follows(l)) {
            unit.reset();
        }
        desk.driven.ride(&mut *unit, &block.rides, &mut desk.hands);
        unit.place(&block.places);
        unit.hear(block.key.as_ref());
        if let Err(e) = unit.run(&mut block.audio) {
            // It cannot go on. A new helper may, and else somebody reads why.
            return refuse(to, e.to_string());
        }
        (played, desk.blocks) = (true, desk.blocks + 1);
        if unit.latency() != latency {
            // From here on the audio is in another place than was prepared for,
            // so none of it goes back.
            Answer::Latency(unit.latency()).write(to)?;
            return desk.close(&mut *unit, asks, to);
        }
        // Ahead of the sound, so that whoever has the last of that knows of it.
        if unit.tail() != tail {
            tail = unit.tail();
            Answer::Tail(tail).write(to)?;
        }
        Answer::Audio(block).write(to)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{BLOCK, Block, Inbox, PART, greeted};

    fn block(number: u64, turn: u32) -> Ask {
        Ask::Audio(Block {
            number,
            turn,
            audio: [[(number + 1) as f32; 2]; BLOCK],
            ..Block::default()
        })
    }
    /// Hands out all that is asked, and then waits a moment before it ends.
    struct Slow(std::io::Cursor<Vec<u8>>, u64);
    impl Read for Slow {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(to)?;
            if n == 0 {
                thread::sleep(Duration::from_millis(self.1));
            }
            Ok(n)
        }
    }
    /// What the helper answers to these, which come all at once. `wait` milliseconds
    /// later nobody asks any more.
    fn say(id: &str, state: Option<&[u8]>, asks: &[Ask], wait: u64) -> Vec<Answer> {
        let mut all = vec![];
        open(id, state).write(&mut all).unwrap();
        asks.iter().for_each(|a| a.write(&mut all).unwrap());
        let mut out = vec![];
        let _ = run(Slow(std::io::Cursor::new(all), wait), &mut out, || {});
        let (mut from, mut inbox) = (&out[..], Inbox::default());
        greeted(&mut from).unwrap();
        std::iter::from_fn(|| inbox.read(&mut from).ok()).collect()
    }
    fn open(id: &str, state: Option<&[u8]>) -> Ask {
        Ask::Open {
            version: VERSION,
            rate: 48_000,
            offline: false,
            keyed: false,
            id: id.into(),
            state: state.map(Into::into),
            values: vec![],
        }
    }
    /// The same where all of them have been read before the first is answered.
    fn say_at_once(id: &str, asks: impl IntoIterator<Item = Ask>) -> Vec<Answer> {
        let (ask, all) = sync_channel(256);
        for next in [open(id, None)].into_iter().chain(asks) {
            ask.send(Ok(next)).unwrap();
        }
        let mut out = vec![];
        play(&all, &mut out, test_unit, &Default::default()).unwrap();
        let (mut from, mut inbox) = (&out[..], Inbox::default());
        std::iter::from_fn(|| inbox.read(&mut from).ok()).collect()
    }
    fn saves(all: &[Answer]) -> Vec<(u64, Saved)> {
        let saved = |a: &Answer| match a {
            Answer::Saved(number, saved) => Some((*number, saved.clone())),
            _ => None,
        };
        all.iter().filter_map(saved).collect()
    }
    fn level(x: f64) -> Saved {
        Saved::State(x.to_le_bytes().into())
    }
    #[test]
    fn nothing_comes_out_behind_a_gap_or_a_jump() {
        let id = format!("test/late/{BLOCK}");
        let places = [(0, 0), (1, 0), (3, 0), (4, 0), (5, 1), (6, 1)];
        let all = say(&id, None, &places.map(|(n, t)| block(n, t)), 0);
        let heard = all[1..].iter().map(|a| match a {
            Answer::Audio(b) => (b.number, b.audio[0][0]),
            _ => panic!("{a:?}"),
        });
        let wanted = [(0, 0.), (1, 0.5), (3, 0.), (4, 2.), (5, 0.), (6, 3.)];
        assert_eq!(heard.collect::<Vec<_>>(), wanted);
    }
    #[test]
    fn no_audio_follows_another_delay_but_every_answer_does() {
        let asks = [
            block(0, 0),
            block(1, 0),
            block(2, 0),
            Ask::Save(3),
            block(3, 0),
            Ask::Save(4),
        ];
        let all = say_at_once("test/shift/2/77", asks);
        assert!(matches!(&all[2], Answer::Audio(b) if b.number == 1));
        assert_eq!(all[3], Answer::Latency(77));
        assert!(!all[3..].iter().any(|a| matches!(a, Answer::Audio(_))));
        assert_eq!(saves(&all).last(), Some(&(4, Saved::Nothing)));
        assert_eq!(all.last(), Some(&Answer::Done));
        // It has also changed, and takes longer to say it than two looks.
        let asks = [block(0, 0), block(1, 0)];
        let all = say("test/slowshift/1/250", None, &asks, 0);
        assert_eq!(saves(&all), [(0, level(0.25))]);
        assert_eq!(all.last(), Some(&Answer::Done));
    }
    #[test]
    fn the_end_waits_for_the_last_state_but_not_for_ever() {
        let own = say("test/half", None, &[block(0, 0), Ask::Save(2), Ask::End], 0);
        assert!(saves(&own).contains(&(2, Saved::Nothing)), "{own:?}");
        assert_eq!(own.last(), Some(&Answer::Done));
        let own = say(
            "test/learn/1",
            None,
            &[block(0, 0), block(1, 0), Ask::End],
            0,
        );
        assert_eq!(saves(&own).last(), Some(&(0, level(0.25))));
        let since = Instant::now();
        let asks = [block(0, 0), Ask::Save(6), Ask::End];
        let own = say("test/heavy/60000", None, &asks, 0);
        assert!(since.elapsed() < LAST * 3);
        let [(6, Saved::Failed(why))] = &saves(&own)[..] else {
            panic!("{own:?}")
        };
        assert!(why.contains("in time"));
        assert_eq!(own.last(), Some(&Answer::Done));
    }
    #[test]
    fn a_state_that_is_given_back_is_in_the_first_block() {
        let quarter = 0.25f64.to_le_bytes();
        let own = say("test/learn/9", Some(&quarter), &[block(0, 0), Ask::End], 0);
        assert!(matches!(&own[1], Answer::Audio(b) if b.audio == [[0.25; 2]; BLOCK]));
        // One that cannot take it does not play as if nothing were wrong.
        let own = say("test/half", Some(&quarter), &[block(0, 0)], 0);
        assert!(matches!(&own[..], [Answer::Refused(_)]), "{own:?}");
        // One that has changed as it was opened keeps that to itself until it plays.
        assert_eq!(say("test/large/8", None, &[], 200).len(), 1);
        let own = say("test/large/8", None, &[block(0, 0)], 200);
        assert_eq!(saves(&own).len(), 1);
    }
    #[test]
    fn a_large_state_lets_audio_pass() {
        let size = 40 * PART;
        let mut asks = vec![block(0, 0), Ask::Save(1)];
        asks.extend((1..100).map(|n| block(n, 0)));
        asks.push(Ask::End);
        let own = say(&format!("test/large/{size}"), None, &asks, 0);
        let first = own.iter().position(|a| matches!(a, Answer::Saved(1, _)));
        let blocks = |all: &[Answer]| {
            let audio = |a: &&Answer| matches!(a, Answer::Audio(_));
            all.iter().filter(audio).count()
        };
        assert_eq!(blocks(&own), 100);
        // Forty parts take a while, and some blocks overtook them, on a busy computer too.
        assert!(blocks(&own[..first.unwrap()]) > 4, "{first:?}");
    }
    #[test]
    fn one_that_cannot_go_on_says_why() {
        let own = say(
            "test/fail/1",
            None,
            &[block(0, 0), block(1, 0), block(2, 0)],
            0,
        );
        assert!(matches!(&own[1], Answer::Audio(_)));
        assert_eq!(own[2..], [Answer::Refused("it has had enough".into())]);
    }
    #[test]
    fn what_a_plug_in_does_by_itself_is_told() {
        let own = say(
            "test/moves/1",
            None,
            &[block(0, 0), block(1, 0), Ask::End],
            0,
        );
        let told = |a: &Answer| own.contains(a);
        assert!(told(&Answer::Moved(units::LEVEL, 0.125, 0)));
        assert!(told(&Answer::Tail(4800)));
        let Some(Answer::Knobs(knobs)) = own.iter().find(|a| matches!(a, Answer::Knobs(_))) else {
            panic!("{own:?}")
        };
        assert_eq!((knobs[0].most, knobs[0].now), (0.5, 0.125));
        assert_eq!(saves(&own).last(), Some(&(0, level(0.125))));
    }
}
