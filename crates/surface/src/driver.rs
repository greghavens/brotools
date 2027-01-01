//! Keeps a surface connected to its ports.
use crate::{Event, State, Surface};
use std::time::Duration;

/// Ports a unit can use, as the operating system names them.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Names {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}
/// The two ports of one unit.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Pair {
    pub input: String,
    pub output: String,
}

/// An open connection to one unit. An error means it is gone.
pub trait Port: Send {
    /// Appends what has arrived. Never waits.
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String>;
    /// Sends one or more complete messages.
    fn write(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// Asks the system whether the device is still attached. May be slow.
    fn check(&mut self) -> Result<(), String>;
}
pub trait Ports {
    /// Whether a pair can carry the messages of this protocol unchanged.
    fn carries(&self, protocol: crate::Protocol, _pair: &Pair) -> bool {
        !matches!(
            protocol,
            crate::Protocol::ProControl | crate::Protocol::Control24
        )
    }
    /// Learns every pair that will be opened, before the first one is.
    fn expect(&mut self, _pairs: &[Pair]) {}
    fn names(&mut self) -> Result<Names, String>;
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String>;
}

const RETRY: Duration = Duration::from_secs(2);
/// Listing ports is slow on Windows, so it is done sparingly.
const CHECK: Duration = Duration::from_secs(5);
/// A unit with an open port that stays silent this long gets a new port. A
/// device plugged back in can look unchanged to the system.
const REOPEN: Duration = Duration::from_secs(6);
/// A Digi 002 taken again while it is still falling asleep hears nothing until
/// it is switched off.
const ASLEEP: Duration = Duration::from_secs(10);

struct Line {
    pair: Pair,
    port: Option<Box<dyn Port>>,
    /// When to look at the system again.
    next: Duration,
    /// Time to wait from the next poll on. Opening a port can take a while,
    /// so nothing is measured from before it.
    wait: Option<Duration>,
    /// The surface does not know of the port yet.
    joins: bool,
    answered: Duration,
    error: Option<String>,
}

/// Calls what it is given, or does not.
pub type Gate<'a> = &'a dyn Fn(&mut dyn FnMut());
/// A surface with its ports. Times are measured from any fixed start.
pub struct Driver<P> {
    ports: P,
    surface: Surface,
    lines: Vec<Line>,
    reopen: bool,
    /// Time a unit needs between two connections.
    pause: Option<Duration>,
    /// How often a port was opened or lost.
    changes: usize,
}
/// Nothing is driven and lit where nothing can be sent.
fn heard_only(profile: &crate::Profile, mut outputs: impl Iterator<Item = bool>) -> crate::Profile {
    let mut profile = profile.clone();
    if profile.protocol == crate::Protocol::Midi && outputs.any(|there| !there) {
        profile.motor = false;
        profile.controls.iter_mut().for_each(|c| c.feedback = false);
    }
    profile
}
impl<P: Ports> Driver<P> {
    /// Takes one pair of ports for each unit, in order from the left.
    pub fn new(mut ports: P, profile: &crate::Profile, pairs: Vec<Pair>) -> Result<Self, String> {
        let outputs = pairs.iter().map(|p| !p.output.is_empty());
        let surface = Surface::new(&heard_only(profile, outputs))?;
        if pairs.len() != surface.units() {
            let (want, got) = (surface.units(), pairs.len());
            return Err(format!(
                "{want} units need {want} pairs of ports, not {got}"
            ));
        }
        if !pairs.iter().all(|p| ports.carries(profile.protocol, p)) {
            return Err(
                "this port cannot reach the board. Choose the one that the note names".into(),
            );
        }
        ports.expect(&pairs);
        let pause = (profile.protocol == crate::Protocol::Digi002).then_some(ASLEEP);
        let line = |pair| Line {
            pair,
            port: None,
            next: Duration::ZERO,
            // An earlier driver may just have closed the ports.
            wait: pause,
            joins: false,
            answered: Duration::ZERO,
            error: pause.map(|_| "waits until the console can be woken".into()),
        };
        Ok(Self {
            ports,
            surface,
            pause,
            changes: 0,
            lines: pairs.into_iter().map(line).collect(),
            // Only these answer all the time, so only there is silence a sign.
            reopen: matches!(
                profile.protocol,
                crate::Protocol::Hui | crate::Protocol::Command8
            ),
        })
    }
    pub fn surface(&mut self) -> &mut Surface {
        &mut self.surface
    }
    /// Why a unit has no port, if it has none.
    pub fn error(&self, unit: usize) -> Option<&str> {
        self.lines[unit].error.as_deref()
    }
    /// Closes and opens a unit's ports at the next poll.
    pub fn reconnect(&mut self, unit: usize) {
        self.lose(unit, Duration::ZERO, None);
    }

    /// What the units send while the user teaches them, and what ends with that. None of
    /// it does anything. None if a port was opened or lost meanwhile.
    pub fn listen(&mut self, now: Duration) -> (Option<Vec<u8>>, Vec<Event>) {
        let (mut heard, before) = (vec![], self.changes);
        for unit in 0..self.lines.len() {
            self.surface.disconnect(unit);
        }
        let events = self.take(now, Some(&mut heard), &|heed| heed());
        ((self.changes == before).then_some(heard), events)
    }
    /// Goes on with what the units were taught. Their ports stay open.
    pub fn take_up(&mut self, profile: &crate::Profile, now: Duration) -> Result<(), String> {
        let outputs = self.lines.iter().map(|l| !l.pair.output.is_empty());
        let mut surface = Surface::new(&heard_only(profile, outputs))?;
        if surface.units() != self.lines.len() {
            return Err("the number of units has changed".into());
        }
        if !self
            .lines
            .iter()
            .all(|line| self.ports.carries(profile.protocol, &line.pair))
        {
            return Err("choose compatible ports before changing the desk protocol".into());
        }
        surface.follow(&mut self.surface);
        surface.events();
        self.surface = surface;
        for unit in 0..self.lines.len() {
            if self.lines[unit].port.is_some() {
                self.surface.connect(unit, now);
            }
        }
        Ok(())
    }
    /// Opens missing ports and collects what the units have done.
    pub fn poll(&mut self, now: Duration) -> Vec<Event> {
        self.take(now, None, &|heed| heed())
    }
    /// The same, but `gate` is asked about each batch right before that does anything, and
    /// calls what it is given if it may.
    pub fn poll_through(&mut self, now: Duration, gate: Gate) -> Vec<Event> {
        self.take(now, None, gate)
    }
    fn take(&mut self, now: Duration, mut heard: Option<&mut Vec<u8>>, gate: Gate) -> Vec<Event> {
        for unit in 0..self.lines.len() {
            let line = &mut self.lines[unit];
            if let Some(wait) = line.wait.take() {
                line.next = now + wait;
            }
            if line.port.is_none() && now >= line.next {
                line.next = now + RETRY;
                line.answered = now;
                match self.ports.open(&line.pair) {
                    Ok(port) => {
                        line.port = Some(port);
                        line.next = now + CHECK;
                        line.error = None;
                        self.changes += 1;
                        line.joins = true;
                    }
                    Err(e) => {
                        line.error = Some(e);
                        // Half of it may have been open for a moment.
                        line.wait = self.pause;
                    }
                }
                if self.pause.is_some() {
                    continue;
                }
            }
            let line = &mut self.lines[unit];
            if std::mem::take(&mut line.joins) {
                self.surface.connect(unit, now);
            }
            let Some(port) = &mut line.port else { continue };
            let mut bytes = vec![];
            let mut state = port.read(&mut bytes);
            if state.is_ok() && now >= line.next {
                line.next = now + CHECK;
                state = port.check();
            }
            // What arrived before a fault still counts.
            match &mut heard {
                Some(heard) => heard.extend(&bytes),
                None => {
                    gate(&mut || self.surface.receive(unit, &bytes, now));
                    // An answer to that does not wait for the next drawing.
                    let answer = self.surface.output(unit);
                    if state.is_ok() && !answer.is_empty() {
                        state = port.write(&answer);
                    }
                }
            }
            if self.surface.answered(unit) {
                line.answered = now;
            } else if self.reopen && now.saturating_sub(line.answered) >= REOPEN {
                state = Err("the unit does not answer".into());
            }
            if let Err(e) = state {
                self.lose(unit, now, Some(e));
            }
        }
        self.surface.events()
    }
    /// Brings the units up to date.
    pub fn show(&mut self, state: &State, now: Duration) {
        self.surface.show(state, now);
        for unit in 0..self.lines.len() {
            let bytes = self.surface.output(unit);
            let Some(port) = &mut self.lines[unit].port else {
                continue;
            };
            if !bytes.is_empty()
                && let Err(e) = port.write(&bytes)
            {
                self.lose(unit, now + RETRY, Some(e));
            }
        }
    }
    fn lose(&mut self, unit: usize, next: Duration, error: Option<String>) {
        let line = &mut self.lines[unit];
        line.port = None;
        line.joins = false;
        line.next = next;
        line.wait = self.pause;
        line.error = error;
        self.changes += 1;
        self.surface.disconnect(unit);
    }
}
