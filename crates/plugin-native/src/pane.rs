//! The plug-in's own window. All of it happens on the main thread, which looks at it again
//! and again between its other work.
//!
//! The window is ours, and the plug-in puts its own into it, as most can do no other. One
//! that can only open a window by itself does so.
use super::{
    frame::{Event, Frame},
    gui::lock,
    host::Word,
};
use brotools_hosting::{
    Result,
    wire::{Pane as Told, Show},
};

use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{Arc, Mutex, mpsc::Sender},
    time::{Duration, Instant},
};

/// How large it is, in the units of the system.
pub type Size = (u32, u32);
/// More than any screen has.
const MOST: u32 = 16_384;

/// What the window of a plug-in begins with.
pub struct Opened {
    /// None if it does not know that before it is there.
    pub size: Option<Size>,
    pub resizes: bool,
    /// It has a window by itself, and needs none of ours.
    pub floats: bool,
}
/// The window of a plug-in of any format.
pub trait View {
    fn open(&mut self, show: &Show) -> Result<Opened>;
    /// Puts it into this window of ours.
    fn attach(&mut self, frame: &Frame) -> Result<()>;
    /// It is this large by now. Returns what it makes of that.
    fn fit(&mut self, size: Size) -> Size;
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
/// The window comes and goes no more often than this between two looks.
const PANES: usize = 64;
/// One that does not close in this time hangs, and the helper begins anew for that.
const HANGS: Duration = Duration::from_secs(5);
/// What the thread of the audio knows of the window.
pub struct Line {
    told: Consumer<Told>,
    tell: Arc<Mutex<Producer<Told>>>,
    /// Since when it is to close.
    closes: Option<Instant>,
}
impl Default for Line {
    fn default() -> Self {
        let (tell, told) = RingBuffer::new(PANES);
        Self {
            told,
            tell: Arc::new(Mutex::new(tell)),
            closes: None,
        }
    }
}
impl Line {
    /// How the main thread tells of a window that is opened now.
    pub fn show(&mut self) -> Tell {
        let to = self.tell.clone();
        Box::new(move |pane| {
            let _ = lock(&to).push(pane);
        })
    }
    pub fn hide(&mut self, main: &Sender<Word>) {
        let (now, tell) = (Instant::now(), self.show());
        self.closes.get_or_insert(now);
        let _ = main.send(Word::Hide);
        // Also if there is none to close.
        let call = Box::new(move || tell(Told::Closed));
        let _ = main.send(Word::Call(call));
    }
    pub fn said(&mut self) -> Option<Told> {
        let pane = self.told.pop().ok()?;
        if pane != Told::Open {
            self.closes = None;
        }
        Some(pane)
    }
    /// The sound goes on while a window does nothing, which may be a menu or a question of
    /// its own. Only once it is to close it has to answer.
    pub fn check(&self) -> Result<()> {
        match self.closes.is_some_and(|t| t.elapsed() > HANGS) {
            true => Err("its window hangs".into()),
            false => Ok(()),
        }
    }
}
/// Tells Bro Tools how it stands with the window.
pub type Tell = Box<dyn Fn(Told) + Send>;
pub struct Pane {
    frame: Option<Frame>,
    tell: Tell,
}
fn sound((wide, high): Size) -> Size {
    (wide.clamp(1, MOST), high.clamp(1, MOST))
}
impl Pane {
    /// Opens it. What goes wrong is told, and nothing of it is left then.
    pub fn open(view: &mut dyn View, show: &Show, tell: Tell) -> Option<Self> {
        let made = (|| {
            let opened = view.open(show)?;
            if opened.floats {
                return Ok(None);
            }
            let size = sound(opened.size.unwrap_or((400, 300)));
            let mut frame = Frame::open(show, size, opened.resizes)?;
            view.attach(&frame)?;
            if let Some(size) = view.wants().or_else(|| match opened.size {
                Some(_) => None,
                None => frame.inside(),
            }) {
                frame.set_size(sound(size));
            }
            frame.raise();
            Ok(Some(frame))
        })();
        match made {
            Ok(frame) => {
                tell(Told::Open);
                Some(Self { frame, tell })
            }
            Err(e) => {
                let e: Box<dyn std::error::Error + Send + Sync> = e;
                view.close();
                tell(Told::None(e.to_string()));
                None
            }
        }
    }
    pub fn raise(&mut self, view: &mut dyn View) {
        match &mut self.frame {
            Some(frame) => frame.raise(),
            None => view.raise(),
        }
    }
    /// Returns whether it is still there.
    pub fn turn(&mut self, view: &mut dyn View) -> bool {
        let mut closes = view.is_gone();
        if let Some(frame) = &mut self.frame {
            while let Some(event) = frame.next() {
                match event {
                    Event::Close => closes = true,
                    Event::Size(size) => {
                        let made = sound(view.fit(size));
                        if made != size {
                            frame.set_size(made);
                        }
                    }
                }
            }
            if let Some(size) = view.wants() {
                let size = sound(size);
                frame.set_size(size);
                view.fit(size);
            }
        }
        view.turn();
        if closes {
            self.close(view);
        }
        !closes
    }
    pub fn close(&mut self, view: &mut dyn View) {
        // The plug-in takes its own window out of ours first.
        view.close();
        self.frame = None;
        (self.tell)(Told::Closed);
    }
}
