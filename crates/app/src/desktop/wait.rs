//! Wait for Note: a recording begins with the first thing that is played.
use super::*;
use brotools_surface::keys::Message;

pub(super) const NAME: &str = "Wait for Note";
pub(super) const TOLD: &str = "Waiting for a note";

/// What begins with the first note. It lasts for as long as Record stays
/// pressed.
#[derive(Clone, Copy)]
struct Asked {
    /// A take at once, or else a pass to punch into.
    at_once: bool,
    mode: live::Mode,
    /// What was played before belongs to something else.
    since: Instant,
}
#[derive(Default)]
pub(super) struct Wait {
    pub on: bool,
    asked: Option<Asked>,
    /// When what ended the wait was played. Any other take has none.
    pub first: Option<Instant>,
    /// Count Off has just turned it off.
    displaced: bool,
}
/// Letting go belongs to something that was struck before.
fn begins(message: &Message) -> bool {
    match *message.bytes() {
        [status, _, value] => match status >> 4 {
            8 => false,
            9 => value > 0,
            // The pedals that are either down or up.
            0xb => !(matches!(message.bytes()[1], 64..=69) && value < 64),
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
        if self.count.on {
            self.tape.wait.displaced = self.tape.wait.on;
            if self.tape.wait.on {
                self.turn_wait();
            }
        }
    }
    /// Two clicks on Count Off open its options and change neither.
    pub(super) fn keep_wait(&mut self) {
        let displaced = std::mem::take(&mut self.tape.wait.displaced);
        self.tape.wait.on |= displaced && !self.count.on;
    }
    /// Whether what begins with the first note records at once.
    pub(super) fn waits_to_record(&self) -> bool {
        self.tape.wait.asked.is_none_or(|a| a.at_once)
    }
    pub(super) fn give_up_wait(&mut self) {
        if self.waiting() {
            self.tape.ready = false;
            self.drop_wait();
        }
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
        // It will not hear them go up.
        self.editing.steps.let_go();
        self.tape.wait.asked = Some(Asked {
            at_once,
            mode: self.tape.mode,
            since: Instant::now(),
        });
        self.tape.ready = true;
        self.transport_status = TOLD.into();
        Ok(())
    }
    /// A wait whose conditions have changed is over.
    fn check_wait(&mut self) -> Option<Asked> {
        let asked = self.tape.wait.asked?;
        if !self.tape.ready {
            self.drop_wait();
        } else if asked.mode != self.tape.mode || self.recording.is_some() {
            self.give_up_wait();
        } else if self.inputs.on().is_empty() {
            self.give_up_wait();
            self.status = "Error · no MIDI input is on any more to wait for".into();
        }
        self.tape.wait.asked
    }
    /// What was played since the last frame, for the wait and for the rest.
    pub(super) fn part_played(&mut self, played: Vec<Message>) -> [Vec<Message>; 2] {
        match self.check_wait() {
            Some(asked) => played.into_iter().partition(|m| m.at >= asked.since).into(),
            None => [vec![], played],
        }
    }
    /// Comes last in a frame, so that a Stop in it still counts. Returns
    /// whether a recording has begun.
    pub(super) fn follow_wait(&mut self, played: &[Message]) -> bool {
        let Some(asked) = self.check_wait() else {
            return false;
        };
        // The wait may be another one than at the beginning of the frame.
        let first = first(played).filter(|at| *at >= asked.since);
        if first.is_none() || self.asked() || self.asks_elsewhere() {
            return false;
        }
        self.tape.wait.asked = None;
        if let Err(e) = self.begin_recording(asked.at_once, first) {
            self.tape.ready = false;
            self.transport_status = "Stopped".into();
            self.status = format!("Error · {e}");
        }
        self.tape.live.is_some()
    }
    /// The questions that hold only a window of their own.
    fn asks_elsewhere(&self) -> bool {
        self.editors.spot.is_some() || self.rack.asks() || self.setup.asks()
    }
}
