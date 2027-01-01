//! The plug-in's own window. All of it happens on the main thread, which looks at it again
//! and again between its other work.
//!
//! The window is ours, and the plug-in puts its own into it, as most can do no other. One
//! that can only open a window by itself does so.
//!
//! What a hand does in there and the end of the window go to the thread of the audio in one
//! row, see `Talk`. That thread never waits for any of it, and only reads what is ready.
use super::{
    frame::Frame,
    gui::lock,
    host::{Make, Word},
};
use brotools_hosting::{
    Door, Result,
    helper::STANDS,
    wire::{Ask, HandMove, Pane as Told, Show},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::SeqCst},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

/// What is ready for the audio at once. The rest waits on the main thread.
const READY: usize = 1024;
/// So much of it is taken with one block.
pub const TAKES: usize = 256;
/// One that does not close in this time hangs, and the helper begins anew for that.
const HANGS: Duration = Duration::from_secs(5);
/// So many closings can wait at once, each with its own time.
const CLOSES: usize = 64;

/// One after the other, as it happened.
#[derive(Debug)]
pub enum Said {
    /// In the window with this number, or in none.
    Hand(u64, HandMove),
    /// With the number of the opening, or of the closing that asked for it.
    Pane(u64, Told),
}
struct Row {
    /// The window that is open. Nothing is said for it behind its end.
    window: u64,
    left: VecDeque<Said>,
    ring: Producer<Said>,
}
impl Row {
    /// Values are merged, and nothing else is ever left out.
    fn say(&mut self, said: Said) {
        if let Said::Pane(number, pane) = &said {
            self.window = if *pane == Told::Open { *number } else { 0 };
        }
        if let Said::Hand(_, HandMove::To(id, to)) = said {
            let last = self.left.iter_mut().rev().find(|s| match s {
                Said::Hand(_, HandMove::On(n) | HandMove::To(n, _) | HandMove::Off(n)) => *n == id,
                _ => true,
            });
            if let Some(Said::Hand(_, HandMove::To(_, old))) = last {
                *old = to;
                return;
            }
        }
        self.left.push_back(said);
    }
    fn flush(&mut self) {
        while !self.ring.is_full()
            && let Some(one) = self.left.pop_front()
        {
            let _ = self.ring.push(one);
        }
    }
}
/// The end of the main thread. Nobody else waits for its lock.
#[derive(Clone)]
pub struct Talk(Arc<Mutex<Row>>);
impl Talk {
    pub fn say(&self, said: Said) {
        let mut own = lock(&self.0);
        own.say(said);
        own.flush();
    }
    pub fn hand(&self, hand: HandMove) {
        let window = lock(&self.0).window;
        self.say(Said::Hand(window, hand));
    }
    /// Passes on what had no room. Returns whether anybody still listens.
    pub fn flush(&self) -> bool {
        let mut own = lock(&self.0);
        own.flush();
        !own.ring.is_abandoned()
    }
}
/// When each window was asked to close. Nobody locks it.
struct Clock {
    first: Instant,
    /// In milliseconds since then, by the end of the number.
    times: [AtomicU64; CLOSES],
    asked: AtomicU64,
    done: AtomicU64,
}
impl Clock {
    fn ask(&self) -> u64 {
        let own = self.asked.load(SeqCst) + 1;
        let now = self.first.elapsed().as_millis() as u64;
        self.times[own as usize % CLOSES].store(now, SeqCst);
        self.asked.store(own, SeqCst);
        own
    }
    /// Whether one of them takes too long.
    fn hangs(&self) -> bool {
        let (done, asked) = (self.done.load(SeqCst), self.asked.load(SeqCst));
        let now = self.first.elapsed().as_millis() as u64;
        let long = HANGS.as_millis() as u64;
        (done + 1..=asked).take(CLOSES).any(|n| {
            let then = self.times[n as usize % CLOSES].load(SeqCst);
            now.saturating_sub(then) > long
        })
    }
}
/// One closing, which is told once it is done.
pub struct Close {
    number: u64,
    own: u64,
    clock: Arc<Clock>,
    talk: Talk,
}
impl Close {
    pub fn done(self) {
        self.clock.done.fetch_max(self.own, SeqCst);
        self.talk.say(Said::Pane(self.number, Told::Closed));
    }
}
/// The end of the thread of the audio.
pub struct Line {
    told: Consumer<Said>,
    clock: Arc<Clock>,
    pub talk: Talk,
    /// The window is open, as far as this thread has heard.
    pub open: bool,
    window: u64,
}
impl Line {
    /// The main thread looks after it from now on.
    pub fn new(main: &Sender<Word>) -> Self {
        let (ring, told) = RingBuffer::new(READY);
        let left = VecDeque::new();
        let talk = Talk(Arc::new(Mutex::new(Row {
            window: 0,
            left,
            ring,
        })));
        let own = talk.clone();
        let _ = main.send(Word::Watch(Box::new(move || own.flush())));
        Self {
            told,
            talk,
            clock: Arc::new(Clock {
                first: Instant::now(),
                times: [const { AtomicU64::new(0) }; CLOSES],
                asked: AtomicU64::new(0),
                done: AtomicU64::new(0),
            }),
            open: false,
            window: 0,
        }
    }
    /// Takes what Bro Tools asks for the window, on the thread that reads it. `make` is for
    /// a plug-in that is not the one of the main thread itself.
    pub fn door(
        &self,
        main: &Sender<Word>,
        mut make: impl FnMut() -> Option<Make> + Send + 'static,
    ) -> Door {
        let (main, talk, clock) = (main.clone(), self.talk.clone(), self.clock.clone());
        Box::new(move |ask| {
            let word = match ask {
                Ask::Show(show) => Word::Show(show, make(), talk.clone()),
                Ask::Hide(number) => Word::Hide(Some(Close {
                    number,
                    own: clock.ask(),
                    clock: clock.clone(),
                    talk: talk.clone(),
                })),
                _ => return,
            };
            let _ = main.send(word);
        })
    }
    /// The next that counts. Those that do not are looked at for as long as there is
    /// `room`, like all others.
    pub fn said(&mut self, room: &mut usize) -> Option<Said> {
        loop {
            *room = room.checked_sub(1)?;
            let said = self.told.pop().ok()?;
            match &said {
                Said::Pane(number, pane) => {
                    self.open = *pane == Told::Open;
                    self.window = if self.open { *number } else { 0 };
                }
                // Without a window only values count, as what the plug-in does by itself.
                Said::Hand(0, HandMove::To(..)) => {}
                Said::Hand(window, _) if *window != 0 && *window == self.window => {}
                Said::Hand(..) => continue,
            }
            return Some(said);
        }
    }
    /// The sound goes on while a window does nothing, which may be a menu or a question of
    /// its own. Only once it is to close it has to answer.
    pub fn check(&self) -> Result<()> {
        match self.clock.hangs() {
            true => Err("its window hangs".into()),
            false => Ok(()),
        }
    }
}

/// How large it is, in the units of the system.
pub type Size = (u32, u32);
/// More than any screen has.
const MOST: u32 = 16_384;
/// So much of what happens to the window is looked at in one turn.
const EVENTS: usize = 64;
/// One takes a few milliseconds.
const LOOKS: u8 = 20;

/// What happens to a window of ours.
// Not every system has all of them.
#[allow(dead_code)]
pub enum Event {
    /// Somebody closes it, or the system has.
    Close,
    Size(Size),
    /// It is on a screen where all is this much larger than usual.
    Scale(f32),
}
/// What the window of a plug-in begins with.
pub struct Opened {
    /// None if it does not know that before it is there.
    pub size: Option<Size>,
    pub resizes: bool,
    /// It has a window by itself, and needs none of ours.
    pub floats: bool,
}
/// The window of a plug-in of any format. After `open`, `close` comes in any case.
pub trait View {
    fn open(&mut self, show: &Show) -> Result<Opened>;
    fn scale(&mut self, by: f32);
    /// Puts it into this window of ours, which stays until behind `close`.
    fn attach(&mut self, frame: &Frame) -> Result<()>;
    /// It is to be this large, as it has `asked` for itself or a hand wants it. Returns how
    /// large it is by then.
    fn fit(&mut self, size: Size, asked: bool) -> Size;
    /// The size that it has asked for since.
    fn wants(&mut self) -> Option<Size>;
    /// What it does all the time.
    fn turn(&mut self);
    /// It has closed by itself.
    fn is_gone(&mut self) -> bool {
        false
    }
    /// Brings one to the front that is a window by itself.
    fn raise(&mut self) {}
    fn close(&mut self);
}
pub struct Pane {
    frame: Option<Frame>,
    number: u64,
    talk: Talk,
    /// Turns until it looks where it is, which another one may begin with.
    looks: u8,
}
fn sound((wide, high): Size) -> Size {
    (wide.clamp(1, MOST), high.clamp(1, MOST))
}
/// The only way for any size: the plug-in says what it makes of it, and ours follows.
fn settle(frame: &mut Frame, view: &mut dyn View, size: Size, asked: bool) {
    let size = sound(size);
    let made = sound(view.fit(size, asked));
    if frame.size() != made {
        frame.set_size(made);
    }
}
impl Pane {
    /// Opens it. What goes wrong is told, and nothing of it is left then.
    pub fn open(view: &mut dyn View, show: &Show, talk: Talk) -> Option<Self> {
        // It has to be there until the plug-in has closed its own, whatever goes wrong.
        let mut frame = None;
        let made = (|| -> Result<()> {
            let opened = view.open(show)?;
            if opened.floats {
                return Ok(());
            }
            let size = sound(opened.size.unwrap_or((400, 300)));
            let own = frame.insert(Frame::open(show, size, opened.resizes)?);
            if let Some(by) = own.scale().filter(|s| *s != show.scale) {
                view.scale(by);
            }
            view.attach(own)?;
            let inside = || match opened.size {
                Some(_) => None,
                None => own.inside(),
            };
            if let Some(size) = view.wants().or_else(inside) {
                settle(own, view, size, true);
            }
            own.raise();
            Ok(())
        })();
        let number = show.number;
        match made {
            Ok(()) => {
                talk.say(Said::Pane(number, Told::Open));
                Some(Self {
                    frame,
                    number,
                    talk,
                    looks: 0,
                })
            }
            Err(e) => {
                view.close();
                drop(frame);
                talk.say(Said::Pane(number, Told::None(e.to_string())));
                None
            }
        }
    }
    pub fn raise(&mut self, view: &mut dyn View, number: u64) {
        match &mut self.frame {
            Some(frame) => frame.raise(),
            None => view.raise(),
        }
        self.number = number;
        self.talk.say(Said::Pane(number, Told::Open));
    }
    /// Returns whether it is still there.
    pub fn turn(&mut self, view: &mut dyn View) -> bool {
        let mut closes = view.is_gone();
        self.looks = (self.looks + 1) % LOOKS;
        if let Some(frame) = &self.frame
            && self.looks == 0
            && let Some(at) = frame.stands()
        {
            *lock(&STANDS) = Some(at);
        }
        if let Some(frame) = &mut self.frame {
            for _ in 0..EVENTS {
                match frame.next().filter(|_| !closes) {
                    None => break,
                    Some(Event::Close) => closes = true,
                    Some(Event::Size(size)) => settle(frame, view, size, false),
                    Some(Event::Scale(by)) => view.scale(by),
                }
            }
            if !closes && let Some(size) = view.wants() {
                settle(frame, view, size, true);
            }
        }
        if closes {
            self.close(view);
            let closed = Said::Pane(self.number, Told::Closed);
            self.talk.say(closed);
            return false;
        }
        view.turn();
        true
    }
    /// The plug-in takes its own window out of ours first.
    pub fn close(&mut self, view: &mut dyn View) {
        view.close();
        self.frame = None;
    }
}
