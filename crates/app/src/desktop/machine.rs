//! What a machine is asked for by MIDI Machine Control. A tape that is recorded over is
//! lost, so nothing else writes to one: `Deck` knows what it was asked for in this run, and
//! `Mail` holds that for the thread that sends it. A machine never answers.
use brotools_surface::timecode::{Kind, Label, Machine, command};
use std::time::{Duration, Instant};

/// A Record that could not go out by then stays here.
const LATE: Duration = Duration::from_millis(250);

/// What ends a run. It is kept until it has gone out.
#[derive(Clone, Copy, Debug, Default)]
struct Ends {
    exit: bool,
    how: Option<Machine>,
}
/// Waits for the thread that has the port. All of it is for one machine on that port.
#[derive(Debug, Default)]
pub(super) struct Mail {
    id: u8,
    /// The port is there.
    pub open: bool,
    /// The number of the run that this belongs to. Each end begins another.
    run: u64,
    ends: Ends,
    place: Option<(Label, Kind)>,
    play: bool,
    /// Of which run it is, and until when it may go out.
    record: Option<(u64, Instant)>,
    /// It was told to play or record, and not yet to stop.
    runs: bool,
    /// A Record has gone out, and its end has not.
    records: bool,
    /// The last run that failed, until the deck has heard of it.
    broke: Option<u64>,
    /// Something of this run was lost, which nobody has been told.
    lost: bool,
}
impl Mail {
    pub fn new(id: u8) -> Self {
        Self {
            id,
            ..Default::default()
        }
    }
    /// What goes out next, with its run. What ends one goes ahead of all else, and stays
    /// until it is `done`.
    pub fn next(&mut self, now: Instant) -> Option<(u64, Machine, Vec<u8>)> {
        let ends = self.ends.exit.then_some(Machine::RecordEnd);
        let mut kind = 0;
        let what = if let Some(what) = ends.or(self.ends.how) {
            what
        } else if let Some((label, own)) = self.place.take() {
            kind = own;
            Machine::Locate(label)
        } else if std::mem::take(&mut self.play) {
            self.runs = true;
            Machine::Deferred
        } else {
            let (run, until) = self.record.take()?;
            if run != self.run || now > until {
                self.fail();
                return self.next(now);
            }
            (self.runs, self.records) = (true, true);
            Machine::Record
        };
        Some((self.run, what, command(self.id, what, kind)))
    }
    /// It has gone out. An end that was asked for meanwhile goes out as well.
    pub fn done(&mut self, run: u64, what: Machine) {
        if run != self.run {
            return;
        }
        match what {
            Machine::RecordEnd => (self.ends.exit, self.records) = (false, false),
            Machine::Stop | Machine::Pause => (self.ends.how, self.runs) = (None, false),
            _ => {}
        }
    }
    /// The port is not there, or has failed just now.
    pub fn absent(&mut self) {
        let was = std::mem::take(&mut self.open);
        match was || self.play || self.record.is_some() {
            true => self.fail(),
            false => self.place = None,
        }
    }
    /// Something did not go out. Nothing of it comes later but the end.
    fn fail(&mut self) {
        self.broke = Some(self.run);
        self.lost |= self.play || self.record.is_some() || self.owes() || self.runs;
        match self.runs {
            true => self.end(Machine::Stop),
            false => {
                self.clear();
                self.ends = Ends::default();
            }
        }
    }
    fn clear(&mut self) {
        (self.place, self.play, self.record) = (None, false, None);
    }
    fn end(&mut self, how: Machine) {
        self.clear();
        self.run += 1;
        (self.ends.exit, self.ends.how) = (true, Some(how));
    }
    pub fn owes(&self) -> bool {
        self.ends.exit || self.ends.how.is_some()
    }
    /// Once for all that was lost: whether the machine may still run.
    pub fn told(&mut self) -> Option<bool> {
        std::mem::take(&mut self.lost).then(|| self.owes())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum State {
    #[default]
    Rests,
    Rolls,
    Records,
}
/// The machine, as it was asked for last.
#[derive(Debug, Default)]
pub(super) struct Deck {
    /// The transport drives it in place of the session.
    pub on: bool,
    pub state: State,
    /// Record is down for the next Play.
    pub ready: bool,
    /// It was told to stop while the session followed it, which goes on until it has.
    pub halts: bool,
    /// The run that this is about.
    run: u64,
}
impl Deck {
    pub fn records(&self) -> bool {
        self.state == State::Records
    }
    /// A failure ends what was asked for by then, and nothing that began since. Whatever
    /// begins hears of it first, while it has the mail to itself.
    pub fn hear(&mut self, mail: &mut Mail) {
        if mail.broke.take().is_some_and(|run| run >= self.run) {
            (self.state, self.ready) = (State::Rests, false);
        }
        self.run = mail.run;
    }
    pub fn locate(&mut self, mail: &mut Mail, label: Label, kind: Kind) {
        self.end_record(mail);
        // There it stops, whatever it did before.
        self.state = State::Rests;
        mail.clear();
        mail.place = Some((label, kind));
    }
    pub fn play(&mut self, mail: &mut Mail) {
        self.hear(mail);
        (mail.play, self.state, self.halts) = (true, State::Rolls, false);
    }
    /// Right now, wherever it is. One that rests begins to play with it.
    pub fn record(&mut self, mail: &mut Mail) {
        self.hear(mail);
        mail.record = Some((mail.run, Instant::now() + LATE));
        (self.state, self.ready, self.halts) = (State::Records, false, false);
    }
    pub fn end_record(&mut self, mail: &mut Mail) {
        self.hear(mail);
        mail.record = None;
        if self.records() {
            self.state = State::Rolls;
            mail.ends.exit = true;
        }
        if mail.records || mail.ends.exit {
            mail.ends.exit = true;
            mail.run += 1;
            self.run = mail.run;
        }
    }
    pub fn stop(&mut self, mail: &mut Mail, how: Machine) {
        // One that is still owed stays so.
        let exit = mail.ends.exit || mail.records || self.records();
        mail.end(how);
        mail.ends.exit = exit;
        (self.state, self.ready) = (State::Rests, false);
    }
    /// Every way out but the hand on Stop. It tells one that runs.
    pub fn leave(&mut self, mail: &mut Mail) {
        mail.clear();
        self.ready = false;
        if self.state != State::Rests || mail.records {
            self.stop(mail, Machine::Stop);
        }
    }
}
