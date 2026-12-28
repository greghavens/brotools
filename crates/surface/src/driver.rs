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
    /// Whether a pair can carry the messages of this protocol unchanged. Those
    /// with a network frame of their own need ports that say so.
    fn carries(&self, protocol: crate::Protocol, _pair: &Pair) -> bool {
        use crate::Protocol::{Control24, ProControl};
        !matches!(protocol, ProControl | Control24)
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

/// A surface with its ports. Times are measured from any fixed start.
pub struct Driver<P> {
    ports: P,
    surface: Surface,
    lines: Vec<Line>,
    reopen: bool,
    /// Time a unit needs between two connections.
    pause: Duration,
}
impl<P: Ports> Driver<P> {
    /// Takes one pair of ports for each unit, in order from the left.
    pub fn new(mut ports: P, profile: &crate::Profile, pairs: Vec<Pair>) -> Result<Self, String> {
        let surface = Surface::new(profile)?;
        if !pairs.iter().all(|p| ports.carries(profile.protocol, p)) {
            return Err("these ports cannot reach this device. See the profile's note".into());
        }
        if pairs.len() != surface.units() {
            let (want, got) = (surface.units(), pairs.len());
            return Err(format!(
                "{want} units need {want} pairs of ports, not {got}"
            ));
        }
        ports.expect(&pairs);
        let pause = match profile.protocol {
            crate::Protocol::Digi002 => ASLEEP,
            _ => Duration::ZERO,
        };
        let line = |pair| Line {
            pair,
            port: None,
            next: Duration::ZERO,
            // An earlier driver may just have closed the ports.
            wait: Some(pause),
            joins: false,
            answered: Duration::ZERO,
            error: None,
        };
        Ok(Self {
            ports,
            surface,
            lines: pairs.into_iter().map(line).collect(),
            pause,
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
    /// Closes a unit's ports and opens them as soon as it allows.
    pub fn reconnect(&mut self, unit: usize, now: Duration) {
        self.lose(unit, now, None);
    }

    /// Opens missing ports and collects what the units have done.
    pub fn poll(&mut self, now: Duration) -> Vec<Event> {
        for unit in 0..self.lines.len() {
            let line = &mut self.lines[unit];
            if let Some(wait) = line.wait.take() {
                line.next = now + wait;
            }
            if line.port.is_none() && now >= line.next {
                line.answered = now;
                match self.ports.open(&line.pair) {
                    Ok(port) => {
                        line.port = Some(port);
                        line.next = now + CHECK;
                        line.error = None;
                        line.joins = true;
                    }
                    Err(e) => {
                        line.error = Some(e);
                        line.next = now + RETRY;
                        // Half of it may have been open for a moment.
                        if !self.pause.is_zero() {
                            line.wait = Some(self.pause);
                        }
                    }
                }
                if !self.pause.is_zero() {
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
            self.surface.receive(unit, &bytes, now);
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
        if !self.pause.is_zero() {
            line.wait = Some(self.pause);
        }
        line.error = error;
        self.surface.disconnect(unit);
    }
}
