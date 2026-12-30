//! Wait for Note: a recording begins with the first thing that is played.
use super::*;
use brotools_surface::keys::Message;

pub(super) const NAME: &str = "Wait for Note";
pub(super) const TOLD: &str = "Waiting for a note";

#[derive(Default)]
pub(super) struct Wait {
    pub on: bool,
    /// What begins then: a take at once, or a pass to punch into. It lasts for
    /// as long as Record stays pressed.
    asked: Option<bool>,
    /// When what ended the wait was played. Any other take has none.
    pub first: Option<Instant>,
}
/// Letting go belongs to something that was struck before.
fn begins(message: &Message) -> bool {
    match *message.bytes() {
        [status, _, value] => match status >> 4 {
            8 => false,
            9 => value > 0,
            0xb => !(matches!(message.bytes()[1], 64 | 66 | 69) && value < 64),
            _ => true,
        },
        _ => true,
    }
}
/// When the first of these was played that begins a recording.
pub(super) fn first(played: &[Message]) -> Option<Instant> {
    played.iter().filter(|m| begins(m)).map(|m| m.at).min()
}

impl Studio {
    pub(super) fn waiting(&self) -> bool {
        self.tape.wait.asked.is_some() && self.tape.ready
    }
    pub(super) fn turn_wait(&mut self) {
        let on = !self.tape.wait.on;
        self.tape.wait.on = on;
        if on {
            // Only one of them can hold back a recording.
            self.count.on = false;
        } else if self.waiting() {
            self.give_up_wait();
        }
    }
    pub(super) fn turn_count(&mut self) {
        self.count.on ^= true;
        if self.count.on && self.tape.wait.on {
            self.turn_wait();
        }
    }
    pub(super) fn give_up_wait(&mut self) {
        self.tape.ready = false;
        self.drop_wait();
    }
    /// Record, pressed again, does not take up a wait that was given up.
    pub(super) fn drop_wait(&mut self) {
        if self.tape.wait.asked.take().is_some() && self.transport_status == TOLD {
            self.transport_status = "Stopped".into();
        }
    }
    /// A recording is wanted. Anything that hears a take begin has to start
    /// listening here, or it misses what is let go of before that.
    pub(super) fn begin_wait(&mut self, at_once: bool) -> Result<()> {
        let doc = self.doc.clone().ok_or("open a session")?;
        // Better told now than after the first note.
        self.armed(&doc)?;
        if self.inputs.on().is_empty() {
            return Err("turn on a MIDI input before waiting for a note".into());
        }
        self.quiet_auditions();
        self.end_playback("Stopped");
        self.tape.wait.asked = Some(at_once);
        self.tape.ready = true;
        self.transport_status = TOLD.into();
        Ok(())
    }
    /// Looks at what was played since the last frame. Returns whether it is for
    /// the wait alone.
    pub(super) fn follow_wait(&mut self, played: &[Message]) -> bool {
        let Some(at_once) = self.tape.wait.asked else {
            return false;
        };
        if !self.tape.ready {
            self.drop_wait();
            return false;
        }
        let first = first(played);
        if first.is_some() && !self.asked() {
            self.tape.wait.asked = None;
            if let Err(e) = self.begin_recording(at_once, first) {
                self.tape.ready = false;
                self.transport_status = "Stopped".into();
                self.status = format!("Error · {e}");
            }
        }
        true
    }
}
