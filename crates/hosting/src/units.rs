//! What a helper can run by itself: plug-ins for tests, in safe Rust. Their
//! names begin with `test/`, and numbers follow.
use super::{
    Frame, Result,
    helper::News,
    table::{Stamp, Table},
    wire::{Ask, BLOCK, HandMove, Kind, Knob, Pane, Places, STATE, Saved, Show},
};
use std::{
    collections::VecDeque,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
/// Opens and closes the window of a plug-in.
pub type Door = Box<dyn FnMut(Ask) + Send>;

/// A plug-in inside the helper.
pub trait Unit: Send {
    fn latency(&self) -> u32 {
        0
    }
    /// Frames of sound after the input stops. `u32::MAX` is forever.
    fn tail(&self) -> u32 {
        0
    }
    /// All its controls. Each can be set, and no two have the same number.
    fn knobs(&self) -> Vec<Knob> {
        vec![]
    }
    /// Controls that it has and that make no sense.
    fn omitted(&self) -> u32 {
        0
    }
    /// Sets one of them, from the next block on. Called just ahead of one.
    fn set(&mut self, _id: u32, _value: f64) {}
    /// Automation sets the control at this place among `knobs` from this sample of the next
    /// block on, in the order of those. The value is one that it can have. Called in the
    /// midst of the audio.
    fn ride(&mut self, _knob: usize, _at: usize, _value: f64) {}
    /// Whether it takes them within a block. If not it only gets those for the first sample.
    fn rides_within(&self) -> bool {
        true
    }
    /// Where the next block lies in the session. Called ahead of each.
    fn place(&mut self, _: &Places) {}
    /// An error is the end of it. If only this block has failed, it is no number.
    fn run(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()>;
    fn reset(&mut self) {}
    /// Opens its own window, or brings it to the front. `news` tells what comes of it. False
    /// if there never is one.
    fn show(&mut self, _: &Show) -> bool {
        false
    }
    /// `news` tells once it is closed, with this number.
    fn hide(&mut self, _number: u64) {}
    /// What its key input is called, if it has one. Of several that is the first.
    fn key(&self) -> Option<String> {
        None
    }
    /// What the key input gets with the next `run`. Nothing is silence.
    fn hear(&mut self, _: Option<&[Frame; BLOCK]>) {}
    /// Why it cannot go on, whether it plays or not. It is asked again and again.
    fn check(&self) -> Result<()> {
        Ok(())
    }
    /// Takes `Ask::Show` and `Ask::Hide` instead, on another thread than all else.
    fn door(&mut self) -> Option<Door> {
        None
    }
    /// Begins to say what it wants to be given back. `saved` has it later.
    fn save(&mut self) {}
    fn saved(&mut self) -> Option<Saved> {
        Some(Saved::Nothing)
    }
    /// Begins to take back this state while it plays. `laid` tells once it has, and `news` has
    /// its controls then. What was set ahead of that does not count any more.
    fn lay(&mut self, _state: Arc<[u8]>) {}
    fn laid(&mut self) -> Option<Result<()>> {
        Some(Err("it takes back no state while it plays".into()))
    }
    /// Adds what it has done by itself since this was asked last.
    fn news(&mut self, _to: &mut Vec<News>) {}
}
/// What happens at a block, counted from zero.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Nothing,
    Crash,
    Hang,
    /// It takes this long.
    Slow(Duration),
    /// Each takes this long from then on.
    Drag(Duration),
    /// It returns what is no number, this once.
    Nonsense,
    /// It wants to be this late from now on.
    Shift(u32),
    /// It changes its level by itself, once and for all, and crashes this many
    /// blocks later.
    Learn(u64),
    /// It moves its control, rings longer and halves what can be set.
    Move,
    /// It fails for good.
    Fail,
    /// It has a window of its own.
    Window,
}
/// Halves the level, and fails as it is told to.
pub(crate) struct Test {
    late: VecDeque<Frame>,
    latency: u32,
    when: u64,
    at: At,
    count: u64,
    /// What it multiplies by, and what it will from these samples of the next block on.
    level: f64,
    rides: VecDeque<(usize, f64)>,
    /// It is as large as this, if it says its state.
    state: Option<usize>,
    news: Vec<News>,
    tail: u32,
    /// The most that can be set.
    most: f64,
    /// How long it takes to say its state, and since when it does.
    slow: Duration,
    since: Option<Instant>,
    /// The block at which a hand came into its window.
    hand: Option<u64>,
    /// What came of the last state that it was given.
    laid: Option<Result<()>>,
}
/// The only control of a plug-in for tests.
pub const LEVEL: u32 = 5;
impl Unit for Test {
    fn knobs(&self) -> Vec<Knob> {
        vec![Knob {
            id: LEVEL,
            name: "Level".into(),
            group: String::new(),
            least: 0.,
            most: self.most,
            start: 0.5f64.min(self.most),
            now: self.level,
            kind: Kind {
                automated: true,
                ..Kind::default()
            },
            words: Default::default(),
        }]
    }
    fn set(&mut self, id: u32, value: f64) {
        if id == LEVEL {
            self.level = value;
        }
    }
    fn ride(&mut self, _: usize, at: usize, value: f64) {
        self.rides.push_back((at, value));
    }
    fn latency(&self) -> u32 {
        self.latency
    }
    fn tail(&self) -> u32 {
        self.tail
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()> {
        if let At::Drag(time) = self.at
            && self.count >= self.when
        {
            thread::sleep(time);
        }
        if let At::Learn(more) = self.at
            && more > 0
            && self.count == self.when + more
        {
            std::process::abort();
        }
        if self.count == self.when {
            match self.at {
                At::Nothing | At::Drag(_) | At::Window => {}
                At::Crash => std::process::abort(),
                At::Hang => loop {
                    thread::sleep(Duration::from_secs(1));
                },
                At::Slow(time) => thread::sleep(time),
                At::Nonsense => {
                    self.count += 1;
                    audio.fill([f32::NAN; 2]);
                    return Ok(());
                }
                At::Shift(late) => {
                    self.latency = late;
                    self.late.resize(late as usize, [0.; 2]);
                    if !self.slow.is_zero() {
                        self.level = 0.25;
                        self.news.push(News::State);
                    }
                }
                At::Fail => return Err("it has had enough".into()),
                At::Learn(_) => {
                    self.level = 0.25;
                    self.news.push(News::State);
                }
                At::Move => {
                    (self.level, self.most, self.tail) = (0.125, 0.5, 4800);
                    self.news = vec![
                        News::Moved(LEVEL, self.level),
                        News::Tail(self.tail),
                        News::Knobs(Arc::new(Table::new(self.knobs(), 0, Stamp::default()))),
                    ];
                }
            }
        }
        // Half a second after it was opened, and for a fifth of a second.
        match self.hand.map(|from| self.count.saturating_sub(from)) {
            Some(200) => self.news.push(News::Hand(HandMove::On(LEVEL))),
            Some(n @ 201..280) => {
                self.level = 0.5 + 0.25 * (n - 200) as f64 / 79.;
                self.news.push(News::Hand(HandMove::To(LEVEL, self.level)));
            }
            Some(280) => self.news.push(News::Hand(HandMove::Off(LEVEL))),
            _ => {}
        }
        self.count += 1;
        for (n, frame) in audio.iter_mut().enumerate() {
            while let Some(ride) = self.rides.pop_front_if(|r| r.0 <= n) {
                self.level = ride.1;
            }
            self.late.push_back(frame.map(|x| x * self.level as f32));
            *frame = self.late.pop_front().unwrap_or_default();
        }
        Ok(())
    }
    /// In its window a hand turns the control up bit by bit, and lets go of it.
    fn show(&mut self, show: &Show) -> bool {
        let has = self.at == At::Window;
        if has {
            self.news.push(News::Window(show.number, Pane::Open));
            self.hand = Some(self.count);
        }
        has
    }
    /// It is moved once more a moment before, and no hand ever lets go of it.
    fn hide(&mut self, number: u64) {
        if self.hand.take().is_some() {
            self.level = 0.9;
            self.news.push(News::Hand(HandMove::On(LEVEL)));
            self.news.push(News::Hand(HandMove::To(LEVEL, 0.9)));
        }
        self.news.push(News::Window(number, Pane::Closed));
    }
    fn reset(&mut self) {
        self.late.iter_mut().for_each(|f| *f = [0.; 2]);
    }
    fn save(&mut self) {
        self.since = Some(Instant::now());
    }
    fn saved(&mut self) -> Option<Saved> {
        self.since.take_if(|t| t.elapsed() >= self.slow)?;
        let Some(size) = self.state else {
            return Some(Saved::Nothing);
        };
        if size > STATE {
            return Some(Saved::Failed("the state is too large".into()));
        }
        let mut all = vec![7; size.max(8)];
        all[..8].copy_from_slice(&self.level.to_le_bytes());
        Some(Saved::State(all.into()))
    }
    fn lay(&mut self, state: Arc<[u8]>) {
        self.laid = Some(self.load(&state));
        let table = Table::new(self.knobs(), 0, Stamp::default());
        self.news.push(News::Knobs(Arc::new(table)));
    }
    fn laid(&mut self) -> Option<Result<()>> {
        self.laid.take()
    }
    fn news(&mut self, to: &mut Vec<News>) {
        to.append(&mut self.news);
    }
}
impl Test {
    pub fn load(&mut self, state: &[u8]) -> Result<()> {
        let level = state.first_chunk().filter(|_| self.state.is_some());
        self.level = f64::from_le_bytes(*level.ok_or("the plug-in takes back no state")?);
        if matches!(self.at, At::Learn(_)) {
            // It has learnt already.
            self.at = At::Nothing;
        }
        Ok(())
    }
}
pub(crate) fn open(id: &str) -> Result<Box<Test>> {
    let mut words = id.split('/');
    if words.next() != Some("test") {
        return Err(format!("there is no plug-in {id}").into());
    }
    let what = words.next().unwrap_or_default();
    let numbers = words
        .map(str::parse)
        .collect::<std::result::Result<Vec<u64>, _>>()?;
    let number = |n: usize| numbers.get(n).copied().unwrap_or(0);
    let (mut latency, mut at) = (0, At::Nothing);
    match what {
        "half" => {}
        "late" => latency = u32::try_from(number(0))?,
        "crash" => (at, latency) = (At::Crash, u32::try_from(number(1))?),
        "hang" => at = At::Hang,
        "slow" => at = At::Slow(Duration::from_millis(number(1))),
        "drag" => at = At::Drag(Duration::from_millis(number(1))),
        "nonsense" => at = At::Nonsense,
        "shift" => at = At::Shift(u32::try_from(number(1))?),
        "learn" => at = At::Learn(number(1)),
        "large" | "ring" | "heavy" => {}
        "moves" => at = At::Move,
        "fail" => at = At::Fail,
        "window" => at = At::Window,
        // Late by 64 frames from then on, and takes this many milliseconds to say
        // what it has learnt.
        "slowshift" => at = At::Shift(64),
        // Before it says that it is ready.
        "stillborn" => std::process::abort(),
        "asleep" => loop {
            thread::sleep(Duration::from_secs(1));
        },
        _ => return Err(format!("there is no plug-in {id}").into()),
    }
    let shifted = if let At::Shift(late) = at { late } else { 0 };
    if latency.max(shifted) > super::wire::LATEST {
        return Err("it is too late".into());
    }
    Ok(Box::new(Test {
        late: vec![[0.; 2]; latency as usize].into(),
        latency,
        when: number(0),
        at,
        count: 0,
        level: 0.5,
        rides: VecDeque::new(),
        state: match what {
            "learn" | "moves" | "slowshift" | "heavy" => Some(8),
            "large" => Some(usize::try_from(number(0))?),
            _ => None,
        },
        news: match what {
            "large" => vec![News::State],
            _ => vec![],
        },
        tail: if what == "ring" {
            u32::try_from(number(0))?
        } else {
            0
        },
        most: 1.,
        slow: Duration::from_millis(match what {
            "slowshift" => number(1),
            "heavy" => number(0),
            _ => 0,
        }),
        since: None,
        hand: None,
        laid: None,
    }))
}
