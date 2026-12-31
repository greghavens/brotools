//! Plays a plug-in into files. Nothing hurries here: every block is waited for, and
//! where one does not come, the file fails and says why.
use super::{
    Frame, Helper,
    keep::{Ear, Ready, Settings, seconds, start},
    wire::{Answer, Ask, BLOCK, Block},
};
use brotools_engine::plugins::{Absent, Foreign, Host, Hosted, Outside};
use std::{
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, sync_channel},
    },
    time::{Duration, Instant},
};

/// How long one block may take.
const PATIENCE: Duration = Duration::from_secs(10);

/// It is opened once somebody needs it, since a file seldom needs all plug-ins of
/// a session.
pub(crate) struct Print {
    helper: Helper,
    /// What the helper opens, or why there is nothing.
    name: Result<String, String>,
    /// The plug-in and its track, for whoever reads what went wrong.
    label: String,
    rate: u32,
    first: bool,
    settings: Arc<Settings>,
    open: OnceLock<Result<Open, String>>,
}
struct Open {
    latency: u32,
    tail: f64,
    spare: Mutex<Option<Ready>>,
}
impl Print {
    pub fn hosted(
        helper: Helper,
        name: Result<String, String>,
        kept: &Foreign,
        track: &str,
        rate: u32,
    ) -> Hosted {
        Hosted(Arc::new(Self {
            helper,
            name,
            label: format!("{} on {track}", kept.name),
            rate,
            first: kept.state.is_none(),
            settings: Settings::of(kept),
            open: OnceLock::new(),
        }))
    }
    fn begin(&self, first: bool) -> Result<Ready, String> {
        let name = self.name.as_ref().map_err(|why| self.tell(why))?;
        let ready = start(&self.helper, name, self.rate, &self.settings, first);
        ready.map_err(|e| self.tell(&format!("cannot be opened: {e}")))
    }
    fn tell(&self, why: &str) -> String {
        format!("{} {why}", self.label)
    }
    fn open(&self) -> &Result<Open, String> {
        self.open.get_or_init(|| {
            let ready = self.begin(self.first)?;
            Ok(Open {
                latency: ready.latency,
                tail: seconds(ready.tail, self.rate),
                spare: Mutex::new(Some(ready)),
            })
        })
    }
    fn prepare(&self) -> Result<Near, String> {
        let open = self.open().as_ref().map_err(Clone::clone)?;
        let spare = open.spare.lock().unwrap_or_else(PoisonError::into_inner);
        let spare = { spare }.take();
        let ready = match spare {
            Some(ready) => ready,
            None => self.begin(false)?,
        };
        if ready.latency != open.latency {
            return Err(self.tell("has another delay each time"));
        }
        let (say, answers) = sync_channel(4);
        let ear = ready.play.send(Ear::Straight(say));
        ear.map_err(|_| self.tell("crashed"))?;
        Ok(Near {
            ready,
            answers,
            label: self.label.clone(),
            fill: Block {
                number: 0,
                ..Block::default()
            },
            at: 0,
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
        self.open().as_ref().map_or(0., |o| o.tail)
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
struct Near {
    ready: Ready,
    answers: Receiver<Answer>,
    label: String,
    fill: Block,
    at: usize,
    /// What came back for the block before.
    made: [Frame; BLOCK],
    failed: Option<String>,
}
impl Near {
    fn exchange(&mut self) -> Result<[Frame; BLOCK], &'static str> {
        const CRASHED: &str = "crashed";
        let ask = self.ready.ask.as_mut().ok_or(CRASHED)?;
        Ask::Audio(self.fill).write(ask).map_err(|_| CRASHED)?;
        let since = Instant::now();
        loop {
            let left = PATIENCE.saturating_sub(since.elapsed());
            return match self.answers.recv_timeout(left) {
                Ok(Answer::Saved(..)) => continue,
                Ok(Answer::Audio(block)) => {
                    let own = (self.fill.number, self.fill.turn);
                    if (block.number, block.turn) != own {
                        return Err("answers what nobody asked");
                    }
                    match block.audio.iter().flatten().all(|x| x.is_finite()) {
                        true => Ok(block.audio),
                        false => Err("returned no audio"),
                    }
                }
                Ok(Answer::Latency(_)) => Err("changed its delay. Try again"),
                Ok(_) => Err("answers what nobody asked"),
                Err(RecvTimeoutError::Timeout) => Err("does not answer"),
                Err(RecvTimeoutError::Disconnected) => Err(CRASHED),
            };
        }
    }
}
impl Outside for Near {
    fn run(&mut self, audio: &mut [Frame]) {
        for frame in audio {
            self.fill.audio[self.at] = *frame;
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
        }
    }
    fn reset(&mut self) {
        self.fill.turn = self.fill.turn.wrapping_add(1);
        self.fill.number += 1;
        (self.at, self.made) = (0, [[0.; 2]; BLOCK]);
    }
    fn failed(&self) -> Option<String> {
        self.failed.clone()
    }
}
