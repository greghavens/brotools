//! Plug-ins that run elsewhere, as in a process of their own. The engine only
//! knows how late they are and hands them audio.
use super::{Frame, PLAIN, Process, Spec};
use std::{fmt, sync::Arc};

/// Audio-thread side. No allocation, locks, I/O or waiting.
pub trait Outside: Send {
    /// Replaces the audio with what was made of it, as late as `Host::latency`.
    fn run(&mut self, audio: &mut [Frame]);
    /// Playback jumped, and nothing from before may be heard.
    fn reset(&mut self);
}
/// Prepares them, on any thread but that of the audio.
pub trait Host: Send + Sync {
    /// Frames of delay. It never changes, so another one takes another host.
    fn latency(&self) -> usize;
    fn start(&self, rate: u32) -> Box<dyn Outside>;
}
/// What an insert is played by. It is not part of a session.
#[derive(Clone)]
pub struct Hosted(pub Arc<dyn Host>);
impl PartialEq for Hosted {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl fmt::Debug for Hosted {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Hosted({:p})", Arc::as_ptr(&self.0))
    }
}
/// Every way to write a session ends here.
pub(super) fn refuse<S: serde::Serializer>(_: &Option<Hosted>, _: S) -> Result<S::Ok, S::Error> {
    let why = "a session with a hosted plug-in cannot be saved yet";
    Err(serde::ser::Error::custom(why))
}

pub(super) static OUTSIDE: Spec = Spec {
    id: "outside",
    name: "Outside",
    ..PLAIN
};
pub(super) struct Far {
    pub own: Box<dyn Outside>,
    pub late: usize,
}
impl Process for Far {
    fn set(&mut self, _: &[f32]) {}
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        self.own.run(audio);
        0.
    }
    fn reset(&mut self) {
        self.own.reset();
    }
    fn latency(&self) -> usize {
        self.late
    }
}
