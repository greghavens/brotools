//! Plays a plug-in into files. Nothing hurries here: every block is waited for, and
//! where one does not come, the file fails and says why.
use super::{
    Frame, Helper, Result as Done,
    drive::Drive,
    far::heed,
    keep::{Ear, Line, Ready, seconds, start},
    notes::Player,
    plugs::Finder,
    settings::{Base, lock},
    told::Tale,
    wire::{Answer, Ask, BLOCK, Block, Saved},
};
use brotools_engine::{
    Watch,
    plugins::{Absent, Act, Foreign, Host, Hosted, Now, Outside, Place},
};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

/// How long one block may take, from before it is written until it is back.
const PATIENCE: Duration = Duration::from_secs(10);

/// It is opened once somebody needs it, since a file seldom needs all plug-ins of
/// a session.
pub(crate) struct Print {
    helper: Helper,
    /// What the helper opens, or why there is nothing. Asked once, as it can take a
    /// while.
    name: Finder,
    /// The plug-in and its track, for whoever reads what went wrong.
    label: String,
    rate: u32,
    base: Base,
    watch: Option<Arc<Watch>>,
    open: OnceLock<Result<Open, String>>,
    /// The longest tail in frames that any of its helpers has told.
    tail: Arc<AtomicU32>,
}
struct Open {
    name: String,
    /// The same for each place that plays into the file.
    base: Base,
    latency: u32,
    spare: Mutex<Option<Ready>>,
}
impl Print {
    pub fn hosted(helper: Helper, name: Finder, kept: &Foreign, place: &Place) -> Hosted {
        Hosted(Arc::new(Self {
            helper,
            name,
            label: format!("{} on {}", kept.name, place.track),
            rate: place.rate,
            base: Base {
                state: kept.state.as_ref().map(|s| s.0.clone()),
                values: kept.values.all().to_vec(),
                keyed: place.keyed,
                ..Base::default()
            },
            watch: place.watch.cloned(),
            open: OnceLock::new(),
            tail: Arc::default(),
        }))
    }
    fn begin(&self, name: &str, base: &Base, first: bool) -> Result<Ready, String> {
        let ready = start(
            &self.helper,
            name,
            self.rate,
            base.clone(),
            (first, true),
            &|| self.go_on(),
        );
        let ready = ready.map_err(|e| self.tell(&format!("cannot be opened: {e}")))?;
        self.tail.fetch_max(ready.tail, Relaxed);
        Ok(ready)
    }
    fn go_on(&self) -> Done<()> {
        match &self.watch {
            Some(watch) => watch.go_on().map_err(|e| e.to_string().into()),
            None => Ok(()),
        }
    }
    fn tell(&self, why: &str) -> String {
        format!("{} {why}", self.label)
    }
    fn open(&self) -> &Result<Open, String> {
        self.open.get_or_init(|| {
            // Also reading the file can take long, and ends as soon as anybody wants.
            let name = (self.name)(&|| self.go_on()).map_err(|why| self.tell(&why))?;
            let mut base = self.base.clone();
            let mut ready = self.begin(&name, &base, base.state.is_none())?;
            match ready.saved.take() {
                Some(Saved::Failed(why)) => return Err(self.tell(&why)),
                Some(Saved::State(state)) => base.state = Some(state),
                _ => {}
            }
            Ok(Open {
                name,
                base,
                latency: ready.latency,
                spare: Mutex::new(Some(ready)),
            })
        })
    }
    fn prepare(&self) -> Result<Near, String> {
        let open = self.open().as_ref().map_err(Clone::clone)?;
        let spare = lock(&open.spare).take();
        let ready = match spare {
            Some(ready) => ready,
            None => self.begin(&open.name, &open.base, false)?,
        };
        if ready.latency != open.latency {
            return Err(self.tell("has another delay each time"));
        }
        let (say, answers) = sync_channel(4);
        let ear = ready.play.send(Ear::Straight(say));
        ear.map_err(|_| self.tell("crashed"))?;
        let guard = Arc::new(Guard {
            line: ready.line.clone(),
            until: Mutex::new(None),
            watch: self.watch.clone(),
        });
        let failed = |e: &dyn ToString| self.tell(&e.to_string());
        let ask = ready.line.stream().map_err(|e| failed(&e))?;
        Guard::watch(&guard).map_err(|e| failed(&e))?;
        Ok(Near {
            keyed: ready.base.keyed && ready.key.is_some(),
            _ready: ready,
            guard,
            ask,
            answers,
            label: self.label.clone(),
            tail: self.tail.clone(),
            known: self.tail.load(Relaxed),
            fill: Block {
                number: 0,
                ..Block::default()
            },
            drive: Drive::default(),
            notes: Player::default(),
            at: 0,
            tale: Tale::default(),
            made: [[0.; 2]; BLOCK],
            failed: None,
        })
    }
}
impl Host for Print {
    fn latency(&self) -> usize {
        // One that does not open fails once it is to play.
        let open = self.open().as_ref();
        open.map_or(0, |o| BLOCK + o.latency as usize)
    }
    fn tail(&self) -> f64 {
        seconds(self.tail.load(Relaxed), self.rate)
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        if rate != self.rate {
            return Box::new(Absent(self.tell("was opened for another rate")));
        }
        match self.prepare() {
            Ok(near) => Box::new(near),
            Err(why) => Box::new(Absent(why)),
        }
    }
}
/// Cuts the way to a helper that takes too long, or once nobody wants the file any
/// more. Whoever waits for it then hears that it is gone.
struct Guard {
    line: Arc<Line>,
    until: Mutex<Option<Instant>>,
    watch: Option<Arc<Watch>>,
}
impl Guard {
    fn watch(own: &Arc<Self>) -> Done<()> {
        let own = Arc::downgrade(own);
        let guard = thread::Builder::new().name("plug-in guard".into());
        guard.spawn(move || {
            while let Some(own) = own.upgrade() {
                if own.is_late() || own.is_cancelled() {
                    return own.line.cut();
                }
                drop(own);
                thread::sleep(Duration::from_millis(20));
            }
        })?;
        Ok(())
    }
    fn is_late(&self) -> bool {
        lock(&self.until).is_some_and(|t| Instant::now() >= t)
    }
    fn is_cancelled(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| w.go_on().is_err())
    }
}
struct Near {
    _ready: Ready,
    guard: Arc<Guard>,
    ask: super::link::Stream,
    answers: Receiver<Answer>,
    label: String,
    /// See `Print`, and what of that the end of the file goes by.
    tail: Arc<AtomicU32>,
    known: u32,
    fill: Block,
    /// The sound for its key input goes along.
    keyed: bool,
    drive: Drive,
    notes: Player,
    at: usize,
    tale: Tale,
    /// What came back for the block before.
    made: [Frame; BLOCK],
    failed: Option<String>,
}
impl Near {
    fn exchange(&mut self) -> Result<[Frame; BLOCK], String> {
        *lock(&self.guard.until) = Some(Instant::now() + PATIENCE);
        let made = self.pass();
        let late = self.guard.is_late();
        *lock(&self.guard.until) = None;
        made.map_err(|why| match (self.guard.is_cancelled(), late) {
            (true, _) => "was cancelled".into(),
            (_, true) => "does not answer".into(),
            _ => why,
        })
    }
    fn pass(&mut self) -> Result<[Frame; BLOCK], String> {
        let gone = || "crashed".to_owned();
        let sent = Ask::Audio(self.fill).write(&mut self.ask);
        loop {
            // One that has refused to go on said why before it left.
            let answer = self.answers.recv().map_err(|_| gone())?;
            return match answer {
                Answer::Tail(tail) => {
                    self.tail.fetch_max(tail, Relaxed);
                    continue;
                }
                Answer::Saved(..) | Answer::Moved(..) | Answer::Knobs(_) => continue,
                Answer::Audio(block) => {
                    sent.map_err(|_| gone())?;
                    if (block.number, block.turn) != (self.fill.number, self.fill.turn) {
                        return Err("answers what nobody asked".into());
                    }
                    match block.audio.iter().flatten().all(|x| x.is_finite()) {
                        true => Ok(block.audio),
                        false => Err("returned no audio".into()),
                    }
                }
                Answer::Latency(_) => Err("changed its delay. Try again".into()),
                Answer::Refused(why) => Err(format!("failed: {why}")),
                _ => Err("answers what nobody asked".into()),
            };
        }
    }
}
impl Outside for Near {
    fn run(&mut self, audio: &mut [Frame]) {
        self.run_keyed(audio, None);
    }
    fn run_keyed(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) {
        for (n, frame) in audio.iter_mut().enumerate() {
            if self.at == 0 {
                self.fill.key = self.keyed.then_some([[0.; 2]; BLOCK]);
                self.drive.begin(&mut self.fill.rides);
                self.notes.begin(&mut self.fill.notes, self.fill.number);
            }
            self.tale.step(self.at, &mut self.fill.places);
            self.fill.audio[self.at] = *frame;
            heed(&mut self.fill, self.at, key.and_then(|k| k.get(n)));
            *frame = self.made[self.at];
            self.at += 1;
            if self.at < BLOCK {
                continue;
            }
            self.at = 0;
            self.made = [[0.; 2]; BLOCK];
            if self.failed.is_none() {
                match self.exchange() {
                    Ok(made) => self.made = made,
                    Err(why) => self.failed = Some(format!("{} {why}", self.label)),
                }
            }
            self.fill.number += 1;
            self.drive.end(&mut self.fill.rides, true);
            self.notes.end(&mut self.fill.notes, true);
        }
    }
    fn drive(&mut self, ids: &[u32]) {
        self.drive = Drive::new(ids);
    }
    fn ride(&mut self, n: usize, spot: f32) {
        self.drive.ride(&mut self.fill.rides, n, self.at, spot);
    }
    fn cue(&mut self, act: Act) {
        self.notes.cue(act, self.at, &mut self.fill.notes);
    }
    fn hush(&mut self) {
        self.notes.hush(self.at, &mut self.fill.notes);
    }
    fn tell(&mut self, now: Option<&Now>) {
        self.tale.tell(now, self.at, &mut self.fill.places);
    }
    fn reset(&mut self) {
        self.fill.turn = self.fill.turn.wrapping_add(1);
        self.fill.number += 1;
        self.drive.end(&mut self.fill.rides, false);
        self.drive.forget();
        self.notes.reset(&mut self.fill.notes, self.fill.number);
        (self.at, self.made) = (0, [[0.; 2]; BLOCK]);
    }
    fn failed(&self) -> Option<String> {
        self.failed.clone()
    }
    fn rings_longer(&self) -> bool {
        self.tail.load(Relaxed) > self.known
    }
}
