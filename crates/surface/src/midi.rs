//! Real MIDI ports through midir. All unsafe calls stay inside that crate.
use crate::{
    Names, Pair, Port, Ports,
    identity::{Called, Identity, Inputs, Port as Listed},
    keys::{Found, Gate as Keys, Line, Source, Watch},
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
        atomic::{AtomicBool, AtomicU64, Ordering},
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

/// What the inputs and outputs are called, for surfaces and keyboards alike.
static CALLED: Mutex<Option<(Inputs, Called)>> = Mutex::new(None);
fn called<T>(ask: impl FnOnce(&mut (Inputs, Called)) -> T) -> T {
    ask(lock(&CALLED).get_or_insert_default())
}

/// Inputs in use, and what they serve. Some systems let
/// a port be opened twice, but notes must not move faders, nor faders play.
static TAKEN: Mutex<BTreeMap<Listed, &str>> = Mutex::new(BTreeMap::new());
struct Claim(Listed);
impl Claim {
    fn new(port: &Listed, user: &'static str) -> Result<Self, String> {
        let mut taken = lock(&TAKEN);
        if let Some(user) = taken.get(port) {
            return Err(format!("{} is already used {user}", port.0));
        }
        taken.insert(port.clone(), user);
        Ok(Self(port.clone()))
    }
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
struct List<P> {
    /// Lists are numbered in the order in which they were asked for.
    asked: u64,
    listed: Vec<Listed>,
    ports: Vec<P>,
}
fn list<T: MidiIO>(io: &T, id: fn(&T::Port) -> String) -> List<T::Port> {
    static ASKED: AtomicU64 = AtomicU64::new(1);
    let asked = ASKED.fetch_add(1, Ordering::Relaxed);
    let (mut listed, mut ports) = (vec![], vec![]);
    for port in io.ports() {
        // A port that vanishes while being listed has no name any more.
        let Ok(name) = io.port_name(&port) else {
            continue;
        };
        if name.starts_with(CLIENT) {
            continue;
        }
        listed.push((stable(&name).to_owned(), id(&port)));
        ports.push(port);
    }
    List {
        asked,
        listed,
        ports,
    }
}
/// Another list came first and says more.
const PASSED: &str = "the MIDI ports have just changed";

impl Ports for Midi {
    fn expect(&mut self, pairs: &[Pair]) {
        *lock(&self.known) = (
            Identity::new(pairs.iter().map(|p| &*p.input), REUSED),
            Identity::new(pairs.iter().map(|p| &*p.output), REUSED),
        );
    }
    fn names(&mut self) -> Result<Names, String> {
        let sources = list(&input()?, MidiInputPort::id);
        let sinks = list(&output()?, MidiOutputPort::id);
        Ok(called(|c| Names {
            inputs: c.0.look(sources.asked, &sources.listed).0,
            outputs: c.1.names(sinks.asked, &sinks.listed).0,
        }))
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let (from, to) = (input()?, output()?);
        let sources = list(&from, MidiInputPort::id);
        let sinks = list(&to, MidiOutputPort::id);
        // In one go, so no other list comes between finding and naming.
        let (at, out, claim) = called(|c| {
            let inputs = c.0.look(sources.asked, &sources.listed);
            let outputs = c.1.names(sinks.asked, &sinks.listed);
            if !inputs.1 || !outputs.1 {
                return Err(PASSED.to_owned());
            }
            let mut known = lock(&self.known);
            let at = known.0.locate(&pair.input, &sources.listed, &inputs.0)?;
            let claim = Claim::new(&sources.listed[at], "by a control surface")?;
            let out = known.1.locate(&pair.output, &sinks.listed, &outputs.0)?;
            c.0.called.rename(&sources.listed[at], &pair.input);
            c.1.rename(&sinks.listed[out], &pair.output);
            Ok((at, out, claim))
        })?;
        let (source, sink) = (&sources.ports[at], &sinks.ports[out]);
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
        let sources = list(&input()?, MidiInputPort::id);
        let sinks = list(&output()?, MidiOutputPort::id);
        called(|c| {
            c.0.look(sources.asked, &sources.listed);
            c.1.names(sinks.asked, &sinks.listed);
        });
        // Only this unit looks at these, one list after the other.
        let mut known = lock(&self.known);
        known.0.observe(&sources.listed);
        known.1.observe(&sinks.listed);
        let gone = !sources.listed.iter().any(|(_, id)| *id == self.ids.0)
            || !sinks.listed.iter().any(|(_, id)| *id == self.ids.1);
        if gone {
            return Err("the unit was disconnected".into());
        }
        Ok(())
    }
}

/// The same ports for keyboards. They need no output.
#[derive(Default)]
pub struct MidiKeys;
impl Source for MidiKeys {
    fn names(&self) -> Result<Vec<Found>, String> {
        let list = list(&input()?, MidiInputPort::id);
        let names = called(|c| c.0.look(list.asked, &list.listed).0);
        let all = names.into_iter().zip(list.listed);
        Ok(all.map(|(name, port)| Found { name, port }).collect())
    }
    fn expect(&self, names: &[String], seen: &[Found]) {
        called(|c| c.0.play(names, seen, REUSED));
    }
    fn open(&self, name: &str, gate: Keys) -> Result<Box<dyn Line>, String> {
        let from = input()?;
        let List {
            asked,
            listed,
            ports,
        } = list(&from, MidiInputPort::id);
        let at = called(|c| c.0.open(name, asked, &listed))?.ok_or(PASSED)?;
        let claim = Claim::new(&listed[at], "for notes")?;
        let arrive =
            |stamp, bytes: &[u8], gate: &mut Keys| gate.arrive(stamp, Instant::now(), bytes);
        let input = from
            .connect(&ports[at], "in", arrive, gate)
            .map_err(|e| e.to_string())?;
        Ok(Box::new(Played {
            _input: input,
            port: listed[at].clone(),
            _claim: claim,
        }))
    }
}
struct Played {
    _input: MidiInputConnection<Keys>,
    port: Listed,
    _claim: Claim,
}
impl Line for Played {
    fn watch(&self) -> Watch {
        let port = self.port.clone();
        Box::new(move || {
            let List { asked, listed, .. } = list(&input()?, MidiInputPort::id);
            called(|c| c.0.look(asked, &listed));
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
        let first = Claim::new(&port, "by a control surface").unwrap();
        let said = Claim::new(&port, "for notes").err().unwrap();
        assert_eq!(said, "Claimed twice is already used by a control surface");
        let other = Claim::new(&twin, "for notes").unwrap();
        drop(first);
        let _again = Claim::new(&port, "for notes").unwrap();
        assert!(Claim::new(&twin, "by a control surface").is_err());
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
