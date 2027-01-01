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
    /// Only what was played from here on can begin it. Whatever blocks the app
    /// moves this on.
    from: Instant,
}
#[derive(Default)]
pub(super) struct Wait {
    pub on: bool,
    asked: Option<Asked>,
    /// The project it was asked for, and its Pro Tools file. Save As goes on in
    /// another one.
    project: (PathBuf, Option<PathBuf>),
    /// Where it was to record.
    place: live::Place,
    /// From when on something that was played could end the wait. A slower
    /// keyboard can still bring what came first. Any other take has none.
    pub first: Option<Instant>,
    /// Count Off has just turned it off.
    displaced: bool,
    /// Whether the app was blocked as this frame began.
    blocked: bool,
    /// From when to when others have lasted. Nobody knows how late something
    /// that was played in them can still arrive, so none is forgotten.
    past: Vec<(Instant, Instant)>,
}
impl Wait {
    fn end(&mut self, at: Instant) -> Option<Asked> {
        let asked = self.asked.take()?;
        self.past.push((asked.since, at));
        Some(asked)
    }
}
/// Letting go belongs to something that was struck before.
pub(super) fn begins(bytes: &[u8]) -> bool {
    match *bytes {
        [status, _, value] => match status >> 4 {
            8 => false,
            9 => value > 0,
            // The pedals that are either down or up.
            0xb => !(matches!(bytes[1], 64..=69) && value < 64),
            _ => true,
        },
        _ => true,
    }
}
/// When the first of these was played, from then on, that begins a recording.
pub(super) fn first(played: &[Message], from: Instant) -> Option<Instant> {
    let begin = played.iter().filter(|m| begins(m.bytes())).map(|m| m.at);
    begin.filter(|at| *at >= from).min()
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
        if self.tape.wait.end(Instant::now()).is_none() {
            return;
        }
        self.inputs.take.give_up();
        if self.transport_status == TOLD {
            self.transport_status = "Stopped".into();
        }
    }
    /// A recording is wanted. What is played is kept from here on, as the first
    /// note can be over before the take has begun.
    pub(super) fn begin_wait(&mut self, at_once: bool) -> Result<()> {
        // Looking for free names can take a while on a slow disk.
        let since = Instant::now();
        // It would lose what was played.
        if self.recording.is_some() || self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        if self.dialog_open() {
            return Err(live::DIALOG.into());
        }
        let doc = self.doc.clone().ok_or("open a session")?;
        // Better told now than after the first note.
        self.armed(&doc)?;
        if self.inputs.on().is_empty() {
            return Err("turn on a MIDI input before waiting for a note".into());
        }
        self.quiet_auditions();
        self.follow_output();
        self.make_way();
        self.tape.wait.end(since);
        self.inputs.take.begin();
        self.inputs.take.wait_from(since);
        // Step Input will not hear the keys go up that are down now.
        self.editing.steps.part(since);
        self.tape.wait.asked = Some(Asked {
            at_once,
            mode: self.tape.mode,
            since,
            from: since,
        });
        let file = self.original.as_ref().map(|o| o.path().to_owned());
        self.tape.wait.project = (self.path.clone(), file);
        self.tape.wait.place = self.place();
        self.tape.ready = true;
        self.transport_status = TOLD.into();
        Ok(())
    }
    /// Does what was played before the wait and is only heard now. It moves the
    /// cursor as if it had come in time, but never undoes a range.
    pub(super) fn before_wait(&mut self, act: impl FnOnce(&mut Self)) {
        let was = self.place();
        act(self);
        let now = self.place();
        let place = &mut self.tape.wait.place;
        if *place == was && was.1.is_none() && now.1.is_none() {
            *place = now;
        }
    }
    fn moved_on(&self) -> bool {
        let (path, file) = &self.tape.wait.project;
        *path != self.path || file.as_deref() != self.original.as_ref().map(|o| o.path())
    }
    /// A wait whose conditions have changed is over.
    fn check_wait(&mut self) -> Option<Asked> {
        let asked = self.tape.wait.asked?;
        if !self.tape.ready {
            self.drop_wait();
        } else if asked.mode != self.tape.mode || self.recording.is_some() || self.moved_on() {
            self.give_up_wait();
        } else if self.tape.wait.place != self.place() {
            // Many edits clear the selection, and with it the end of the take.
            // Loop Playback can turn one pass into many.
            self.give_up_wait();
            self.status =
                "Error · what would be recorded has changed, so nothing waits for a note any more"
                    .into();
        } else if self.inputs.on().is_empty() {
            self.give_up_wait();
            self.status = "Error · no MIDI input is on any more to wait for".into();
        }
        self.tape.wait.asked
    }
    /// Comes first in a frame, as what has done its work closes right after.
    pub(super) fn mark_blocked(&mut self) {
        self.tape.wait.blocked = self.dialog_open();
    }
    /// Whether the app was not free to record at any time since this was last
    /// asked, and then whether something may still be open. The one place that
    /// decides it. A dialog that egui or the system shows counts without being
    /// named here.
    fn was_blocked(&mut self, ctx: &egui::Context) -> Option<bool> {
        let began = std::mem::take(&mut self.tape.wait.blocked);
        // Each of them forgets what it tells.
        let [modal, system] = [window::modal_shown(ctx), picker::shown()];
        let open = modal || self.dialog_open();
        (began || system || open).then_some(open)
    }
    /// What was played since the last frame, for the wait and for the rest.
    /// What was played in a wait that is over is for neither.
    pub(super) fn part_played(&mut self, mut played: Vec<Message>) -> [Vec<Message>; 2] {
        let asked = self.check_wait();
        self.editing.steps.reach(played.iter().map(|m| m.at).max());
        let past = &self.tape.wait.past;
        played.retain(|m| !past.iter().any(|(a, b)| (*a..*b).contains(&m.at)));
        let any = asked.is_some() || !past.is_empty();
        let (first, mut rest): (Vec<_>, Vec<_>) = match asked {
            Some(asked) => played.into_iter().partition(|m| m.at >= asked.since),
            None => (vec![], played),
        };
        if any {
            rest.sort_by_key(|m| m.at);
        }
        [first, rest]
    }
    /// Comes last in a frame, so that a Stop in it still counts. Returns
    /// whether a recording has begun.
    pub(super) fn follow_wait(&mut self, ctx: &egui::Context, played: &[Message]) -> bool {
        let blocked = self.was_blocked(ctx);
        let Some(asked) = self.check_wait() else {
            return false;
        };
        if let Some(open) = blocked {
            // The next frame tells whether it is over, and must not wait for
            // the first note. What closes a dialog asks for a frame itself.
            match open {
                true => ctx.request_repaint_after(Duration::from_millis(250)),
                false => ctx.request_repaint(),
            }
            // Even if it has just closed, this was played while it was open.
            if let Some(asked) = &mut self.tape.wait.asked {
                asked.from = Instant::now();
                self.inputs.take.wait_from(asked.from);
            }
            return false;
        }
        // The wait may be another one than at the beginning of the frame.
        if first(played, asked.from).is_none() {
            return false;
        }
        self.tape.wait.end(Instant::now());
        if let Err(e) = self.begin_recording(asked.at_once, Some(asked.from)) {
            self.inputs.take.give_up();
            self.tape.ready = false;
            self.transport_status = "Stopped".into();
            self.status = format!("Error · {e}");
        }
        self.tape.live.is_some()
    }
}
