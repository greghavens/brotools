//! Real MIDI ports through midir. All unsafe calls stay inside that crate.
use crate::{
    Names, Pair, Port, Ports,
    identity::{Identity, Port as Listed},
    keys::{Gate as Keys, Line, Source, Watch},
    wire::messages,
};
use midir::{
    Ignore, MidiIO, MidiInput, MidiInputConnection, MidiInputPort, MidiOutput,
    MidiOutputConnection, MidiOutputPort,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    time::Instant,
};

/// Messages held between two polls. A unit cannot send this many in a second.
const WAITING: usize = 2048;
/// ALSA numbers its clients, and the next device gets a number that is free.
const REUSED: bool = cfg!(target_os = "linux");
const CLIENT: &str = "Bro Tools";

/// The MIDI ports of this computer.
#[derive(Default)]
pub struct Midi {
    /// Inputs and outputs. Open ports keep watch on them.
    known: Arc<Mutex<(Identity, Identity)>>,
}

/// Inputs in use, what they serve and what they are called there. Some systems let
/// a port be opened twice, but notes must not move faders, nor faders play.
static TAKEN: Mutex<BTreeMap<Listed, (&str, String)>> = Mutex::new(BTreeMap::new());
struct Claim(Listed);
impl Claim {
    fn new(port: &Listed, user: &'static str, name: &str) -> Result<Self, String> {
        let mut taken = lock(&TAKEN);
        if let Some((user, _)) = taken.get(port) {
            return Err(format!("{} is already used {user}", port.0));
        }
        taken.insert(port.clone(), (user, name.into()));
        Ok(Self(port.clone()))
    }
}
fn claimed() -> BTreeMap<Listed, String> {
    let taken = lock(&TAKEN);
    let all = taken.iter().map(|(p, (_, name))| (p.clone(), name.clone()));
    all.collect()
}
impl Drop for Claim {
    fn drop(&mut self) {
        lock(&TAKEN).remove(&self.0);
    }
}

fn input() -> Result<MidiInput, String> {
    let mut input = MidiInput::new(CLIENT).map_err(|e| e.to_string())?;
    input.ignore(Ignore::TimeAndActiveSense);
    Ok(input)
}
fn output() -> Result<MidiOutput, String> {
    MidiOutput::new(CLIENT).map_err(|e| e.to_string())
}

/// Names that survive a replug. ALSA ends them with numbers that change.
fn stable(name: &str) -> &str {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match name.rsplit_once(' ') {
        Some((stable, tail))
            if cfg!(target_os = "linux")
                && tail
                    .split_once(':')
                    .is_some_and(|(a, b)| number(a) && number(b)) =>
        {
            stable
        }
        _ => name,
    }
}
/// Ports with their stable names, without our own.
fn list<T: MidiIO>(io: &T, id: fn(&T::Port) -> String) -> (Vec<(String, String)>, Vec<T::Port>) {
    let mut found = (vec![], vec![]);
    for port in io.ports() {
        // A port that vanishes while being listed has no name any more.
        let Ok(name) = io.port_name(&port) else {
            continue;
        };
        if name.starts_with(CLIENT) {
            continue;
        }
        found.0.push((stable(&name).to_owned(), id(&port)));
        found.1.push(port);
    }
    found
}

impl Ports for Midi {
    fn expect(&mut self, pairs: &[Pair]) {
        *lock(&self.known) = (
            Identity::new(pairs.iter().map(|p| &*p.input), REUSED),
            Identity::new(pairs.iter().map(|p| &*p.output), REUSED),
        );
    }
    fn names(&mut self) -> Result<Names, String> {
        let sources = list(&input()?, MidiInputPort::id).0;
        let sinks = list(&output()?, MidiOutputPort::id).0;
        let mut known = lock(&self.known);
        known.0.claimed = claimed();
        Ok(Names {
            inputs: known.0.names(&sources),
            outputs: known.1.names(&sinks),
        })
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let (from, to) = (input()?, output()?);
        let (sources, sinks) = (
            list(&from, MidiInputPort::id),
            list(&to, MidiOutputPort::id),
        );
        let mut known = lock(&self.known);
        known.0.claimed = claimed();
        let at = known.0.find(&pair.input, &sources.0)?;
        let claim = Claim::new(&sources.0[at], "by a control surface", &pair.input)?;
        let source = &sources.1[at];
        let sink = &sinks.1[known.1.find(&pair.output, &sinks.0)?];
        let ids = (source.id(), sink.id());
        let (sender, received) = sync_channel(WAITING);
        let full = Arc::new(AtomicBool::new(false));
        let gate = (sender, full.clone());
        let input = from
            .connect(source, "in", arrive, gate)
            .map_err(|e| e.to_string())?;
        let output = to.connect(sink, "out").map_err(|e| e.to_string())?;
        Ok(Box::new(Open {
            _input: input,
            output,
            received,
            full,
            ids,
            known: self.known.clone(),
            _claim: claim,
        }))
    }
}

fn lock<T>(known: &Mutex<T>) -> MutexGuard<'_, T> {
    known.lock().unwrap_or_else(PoisonError::into_inner)
}

type Gate = (SyncSender<Vec<u8>>, Arc<AtomicBool>);
/// Runs on the MIDI library's thread.
fn arrive(_: u64, bytes: &[u8], (sender, full): &mut Gate) {
    if let Err(TrySendError::Full(_)) = sender.try_send(bytes.to_vec()) {
        full.store(true, Ordering::Release);
    }
}

struct Open {
    _input: MidiInputConnection<Gate>,
    output: MidiOutputConnection,
    received: Receiver<Vec<u8>>,
    full: Arc<AtomicBool>,
    ids: (String, String),
    known: Arc<Mutex<(Identity, Identity)>>,
    /// Last, so the port has closed before another can take it.
    _claim: Claim,
}
impl Port for Open {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        for message in self.received.try_iter().take(WAITING) {
            into.extend(message);
        }
        // A lost release would leave a fader held for good. Start afresh.
        if self.full.load(Ordering::Acquire) {
            return Err("too many messages arrived at once".into());
        }
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        for message in messages(bytes) {
            self.output.send(message).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    fn check(&mut self) -> Result<(), String> {
        // midir reports no removals, so ask for the same port again.
        let sources = list(&input()?, MidiInputPort::id).0;
        let sinks = list(&output()?, MidiOutputPort::id).0;
        let mut known = lock(&self.known);
        known.0.observe(&sources);
        known.1.observe(&sinks);
        let gone = !sources.iter().any(|(_, id)| *id == self.ids.0)
            || !sinks.iter().any(|(_, id)| *id == self.ids.1);
        if gone {
            return Err("the unit was disconnected".into());
        }
        Ok(())
    }
}

/// The same ports for keyboards. They need no output.
#[derive(Default)]
pub struct MidiKeys {
    known: Arc<Mutex<Identity>>,
}
impl Source for MidiKeys {
    fn names(&self) -> Result<Vec<String>, String> {
        let listed = list(&input()?, MidiInputPort::id).0;
        let mut known = lock(&self.known);
        known.claimed = claimed();
        Ok(known.names(&listed))
    }
    fn expect(&self, names: &[String]) {
        lock(&self.known).expect(names, REUSED);
    }
    fn open(&self, name: &str, gate: Keys) -> Result<Box<dyn Line>, String> {
        let from = input()?;
        let (listed, ports) = list(&from, MidiInputPort::id);
        let mut known = lock(&self.known);
        known.claimed = claimed();
        let at = known.find(name, &listed)?;
        drop(known);
        let claim = Claim::new(&listed[at], "for notes", name)?;
        let arrive =
            |stamp, bytes: &[u8], gate: &mut Keys| gate.arrive(stamp, Instant::now(), bytes);
        let input = from
            .connect(&ports[at], "in", arrive, gate)
            .map_err(|e| e.to_string())?;
        Ok(Box::new(Played {
            _input: input,
            port: listed[at].clone(),
            known: self.known.clone(),
            _claim: claim,
        }))
    }
}
struct Played {
    _input: MidiInputConnection<Keys>,
    port: Listed,
    known: Arc<Mutex<Identity>>,
    _claim: Claim,
}
impl Line for Played {
    fn watch(&self) -> Watch {
        let (known, port) = (self.known.clone(), self.port.clone());
        Box::new(move || {
            let listed = list(&input()?, MidiInputPort::id).0;
            lock(&known).observe(&listed);
            let here = listed.contains(&port);
            here.then_some(())
                .ok_or_else(|| "the keyboard was disconnected".into())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_port_serves_a_surface_or_a_keyboard() {
        let port = ("Claimed twice".to_owned(), "1:0".to_owned());
        let twin = (port.0.clone(), "2:0".to_owned());
        let first = Claim::new(&port, "by a control surface", "Claimed twice").unwrap();
        let said = Claim::new(&port, "for notes", "x").err().unwrap();
        assert_eq!(said, "Claimed twice is already used by a control surface");
        let other = Claim::new(&twin, "for notes", "Its twin").unwrap();
        assert_eq!(claimed()[&port], "Claimed twice");
        assert_eq!(claimed()[&twin], "Its twin");
        drop(first);
        let _again = Claim::new(&port, "for notes", "x").unwrap();
        assert!(Claim::new(&twin, "by a control surface", "x").is_err());
        drop(other);
    }
    #[test]
    fn port_names_do_not_depend_on_the_order_of_plugging_in() {
        let name = stable("X-Touch:X-Touch MIDI 1 24:0");
        if cfg!(target_os = "linux") {
            assert_eq!(name, "X-Touch:X-Touch MIDI 1");
        }
        assert_eq!(stable("nanoKONTROL 2"), "nanoKONTROL 2");
        assert_eq!(stable("Desk 1:a"), "Desk 1:a");
    }
}
