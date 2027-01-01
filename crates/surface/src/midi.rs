//! Real MIDI ports through midir. All unsafe calls stay inside that crate.
use crate::{
    Names, Pair, Port, Ports, Protocol, console,
    identity::{Called, Identity, Port as Listed},
    inputs::Inputs,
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
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};

/// Messages held between two polls. A unit cannot send this many in a second.
const WAITING: usize = 2048;
/// ALSA numbers its clients, and the next device gets a number that is free.
const REUSED: bool = cfg!(target_os = "linux");
const CLIENT: &str = "Bro Tools";

/// The MIDI ports of this computer, and those of Digi 002 and 003 consoles. These have
/// the same name for both directions.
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
    listed: Vec<Listed>,
    ports: Vec<P>,
}
fn list<T: MidiIO>(io: &T, id: fn(&T::Port) -> String) -> List<T::Port> {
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
    List { listed, ports }
}
/// Held from asking for a list until the register knows it, so none can
/// overtake another. The window never waits for this, only for the register.
/// Nor does a port that is open: the system may never answer the one before.
static TURN: Mutex<()> = Mutex::new(());
fn turn() -> MutexGuard<'static, ()> {
    lock(&TURN)
}
fn free_turn() -> Option<MutexGuard<'static, ()>> {
    match TURN.try_lock() {
        Ok(turn) => Some(turn),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}
/// For the thread that also serves the surfaces that are open.
fn turn_soon() -> Result<MutexGuard<'static, ()>, String> {
    let begun = Instant::now();
    loop {
        if let Some(turn) = free_turn() {
            return Ok(turn);
        }
        if begun.elapsed() >= SOON {
            return Err("the MIDI system is busy".into());
        }
        std::thread::sleep(SOON / 20);
    }
}
const SOON: Duration = Duration::from_millis(100);
/// Lists the inputs and tells the register at once, before anything else can
/// fail: it has to know what was missing. Only with the turn.
fn inputs<T>(
    from: &MidiInput,
    look: impl FnOnce(&mut Inputs, &[Listed]) -> T,
) -> (List<MidiInputPort>, T) {
    let list = list(from, MidiInputPort::id);
    let seen = called(|c| look(&mut c.0, &list.listed));
    (list, seen)
}
fn outputs(to: &MidiOutput) -> (List<MidiOutputPort>, Vec<String>) {
    let list = list(to, MidiOutputPort::id);
    let names = called(|c| c.1.names(&list.listed));
    (list, names)
}

impl Ports for Midi {
    fn carries(&self, protocol: Protocol, pair: &Pair) -> bool {
        let console = matches!(protocol, Protocol::Digi002 | Protocol::Digi003);
        console == console::owns(&pair.input) && console == console::owns(&pair.output)
    }
    fn expect(&mut self, pairs: &[Pair]) {
        *lock(&self.known) = (
            Identity::new(pairs.iter().map(|p| &*p.input), REUSED),
            Identity::new(
                pairs.iter().map(|p| &*p.output).filter(|o| !o.is_empty()),
                REUSED,
            ),
        );
    }
    fn names(&mut self) -> Result<Names, String> {
        let _turn = turn();
        let mut names = Names {
            inputs: inputs(&input()?, Inputs::look).1,
            outputs: outputs(&output()?).1,
        };
        for name in console::names() {
            names.inputs.push(name.clone());
            names.outputs.push(name);
        }
        Ok(names)
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        if console::owns(&pair.input) {
            return match pair.input == pair.output {
                true => console::open(&pair.input),
                false => Err("a console needs the same port for both directions".into()),
            };
        }
        let turn = turn_soon()?;
        let (from, to) = (input()?, output()?);
        let (sources, inputs) = inputs(&from, Inputs::look);
        let (sinks, outputs) = outputs(&to);
        let (at, out, claim) = called(|c| {
            let mut known = lock(&self.known);
            let at = known.0.locate(&pair.input, &sources.listed, &inputs)?;
            let claim = Claim::new(&sources.listed[at], "by a control surface")?;
            c.0.called.rename(&sources.listed[at], &pair.input);
            // A controller without lights or motors need not be sent anything.
            let out = match pair.output.is_empty() {
                true => None,
                false => {
                    let out = known.1.locate(&pair.output, &sinks.listed, &outputs)?;
                    c.1.rename(&sinks.listed[out], &pair.output);
                    Some(out)
                }
            };
            Ok::<_, String>((at, out, claim))
        })?;
        drop(turn);
        let (source, sink) = (&sources.ports[at], out.map(|out| &sinks.ports[out]));
        let ids = (source.id(), sink.map(MidiOutputPort::id));
        let (sender, received) = sync_channel(WAITING);
        let full = Arc::new(AtomicBool::new(false));
        let gate = (sender, full.clone());
        let input = from
            .connect(source, "in", arrive, gate)
            .map_err(|e| e.to_string())?;
        let output = sink.map(|sink| to.connect(sink, "out").map_err(|e| e.to_string()));
        let output = output.transpose()?;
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
    output: Option<MidiOutputConnection>,
    received: Receiver<Vec<u8>>,
    full: Arc<AtomicBool>,
    ids: (String, Option<String>),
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
        let Some(output) = &mut self.output else {
            return Ok(());
        };
        for message in messages(bytes) {
            output.send(message).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    fn check(&mut self) -> Result<(), String> {
        // midir reports no removals, so ask for the same port again.
        let Some(turn) = free_turn() else {
            return Ok(());
        };
        let sources = inputs(&input()?, Inputs::look).0;
        let sinks = outputs(&output()?).0;
        drop(turn);
        // Only this unit looks at these, one list after the other.
        let mut known = lock(&self.known);
        known.0.observe(&sources.listed);
        known.1.observe(&sinks.listed);
        let sent = self.ids.1.as_ref();
        let gone = !sources.listed.iter().any(|(_, id)| *id == self.ids.0)
            || sent.is_some_and(|sent| !sinks.listed.iter().any(|(_, id)| id == sent));
        if gone {
            return Err("the unit was disconnected".into());
        }
        Ok(())
    }
}

type Tell = Box<dyn FnMut(Instant, &[u8]) + Send>;
/// An input that hears time code too, which all others leave out.
pub(crate) struct Taken {
    _input: MidiInputConnection<Tell>,
    /// Last, so the port has closed before another can take it.
    _claim: Claim,
}
pub(crate) type Said = MidiOutputConnection;
pub(crate) fn hear(
    name: &str,
    tell: impl FnMut(Instant, &[u8]) + Send + 'static,
) -> Result<Taken, String> {
    let turn = turn_soon()?;
    let mut from = input()?;
    from.ignore(Ignore::ActiveSense);
    let (all, names) = inputs(&from, Inputs::look);
    drop(turn);
    let at = names.iter().position(|n| n == name);
    let at = at.ok_or_else(|| format!("{name} is not there"))?;
    let claim = Claim::new(&all.listed[at], "for timecode")?;
    let tell: Tell = Box::new(tell);
    let arrive = |_, bytes: &[u8], tell: &mut Tell| {
        tell(Instant::now(), bytes);
    };
    let input = from.connect(&all.ports[at], "in", arrive, tell);
    Ok(Taken {
        _input: input.map_err(|e| e.to_string())?,
        _claim: claim,
    })
}
pub(crate) fn say(name: &str) -> Result<Said, String> {
    let turn = turn_soon()?;
    let to = output()?;
    let (all, names) = outputs(&to);
    drop(turn);
    let at = names.iter().position(|n| n == name);
    let at = at.ok_or_else(|| format!("{name} is not there"))?;
    to.connect(&all.ports[at], "out").map_err(|e| e.to_string())
}

/// The same ports for keyboards. They need no output.
#[derive(Default)]
pub struct MidiKeys;
impl Source for MidiKeys {
    fn names(&self) -> Result<Vec<Found>, String> {
        let _turn = turn();
        Ok(inputs(&input()?, Inputs::found).1)
    }
    fn expect(&self, names: &[String], seen: &[Found]) {
        called(|c| c.0.play(names, seen, REUSED));
    }
    fn open(&self, name: &str, gate: Keys) -> Result<Box<dyn Line>, String> {
        let turn = turn();
        let from = input()?;
        let (List { listed, ports }, found) = inputs(&from, |all, listed| {
            let at = all.open(name, listed)?;
            Ok::<_, String>((at, all.since(&listed[at])))
        });
        let (at, since) = found?;
        drop(turn);
        let claim = Claim::new(&listed[at], "for notes")?;
        let arrive =
            |stamp, bytes: &[u8], gate: &mut Keys| gate.arrive(stamp, Instant::now(), bytes);
        let input = from
            .connect(&ports[at], "in", arrive, gate)
            .map_err(|e| e.to_string())?;
        Ok(Box::new(Played {
            _input: input,
            port: listed[at].clone(),
            since,
            _claim: claim,
        }))
    }
}
struct Played {
    _input: MidiInputConnection<Keys>,
    port: Listed,
    /// Since when it has been there. If it comes back, that is another time,
    /// and this connection is dead.
    since: Option<u64>,
    _claim: Claim,
}
impl Line for Played {
    fn watch(&self) -> Watch {
        let (port, since) = (self.port.clone(), self.since);
        Box::new(move || still(&port, since))
    }
}
fn still(port: &Listed, since: Option<u64>) -> Result<(), String> {
    // Whoever has the turn brings the next list.
    if let Some(_turn) = free_turn() {
        inputs(&input()?, Inputs::look);
    }
    match called(|c| c.0.since(port)) == since {
        true => Ok(()),
        false => Err("the keyboard was disconnected".into()),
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
    /// A scan that never comes back has the turn. Nothing that is open waits
    /// for it, but what other lists have shown still counts.
    #[test]
    fn a_system_that_does_not_answer_stops_no_open_port() {
        let port = ("Still there".to_owned(), "7:0".to_owned());
        let since = called(|c| {
            c.0.look(std::slice::from_ref(&port));
            c.0.since(&port)
        });
        assert!(since.is_some());
        let stalled = turn();
        let (to, done) = sync_channel(1);
        let watched = port.clone();
        std::thread::spawn(move || to.send((still(&watched, since), turn_soon().err())));
        let (watch, open) = done.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(watch, Ok(()));
        assert_eq!(open.unwrap(), "the MIDI system is busy");
        // It was away for one list and came back.
        called(|c| {
            c.0.look(&[]);
            c.0.look(std::slice::from_ref(&port));
        });
        assert!(still(&port, since).is_err());
        drop(stalled);
        assert!(turn_soon().is_ok());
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
