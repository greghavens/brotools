//! MIDI ports through midir, with output notifications on Linux, macOS and Windows.
#[cfg(target_os = "linux")]
mod announce;
#[cfg(target_os = "macos")]
#[path = "midi/apple.rs"]
mod announce;
#[cfg(target_os = "windows")]
#[path = "midi/windows.rs"]
mod announce;
use crate::{
    Names, Pair, Port, Ports, Protocol, console,
    identity::{Identity, Port as Listed},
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
        Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak,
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
static CALLED: Mutex<Option<(Inputs, Inputs)>> = Mutex::new(None);
fn called<T>(ask: impl FnOnce(&mut (Inputs, Inputs)) -> T) -> T {
    ask(lock(&CALLED).get_or_insert_default())
}

const NOTES: &str = "for notes";
const CODE: &str = "for timecode";
/// Inputs in use, and what they serve. Notes must not move faders, nor faders play. Only
/// a keyboard and timecode go together, as no message is meant for both.
static TAKEN: Mutex<BTreeMap<Listed, Vec<&str>>> = Mutex::new(BTreeMap::new());
/// The same for outputs. One that has notes has nothing else.
static SPOKEN: Mutex<BTreeMap<Listed, Vec<&str>>> = Mutex::new(BTreeMap::new());
type Users = &'static Mutex<BTreeMap<Listed, Vec<&'static str>>>;
struct Claim(Listed, &'static str, Users);
impl Claim {
    fn output(port: &Listed, user: &'static str) -> Result<Self, String> {
        let mut taken = lock(&SPOKEN);
        let users = taken.entry(port.clone()).or_default();
        if let Some(other) = users.iter().find(|u| (**u == NOTES) != (user == NOTES)) {
            return Err(format!("{} is already used {other}", port.0));
        }
        users.push(user);
        Ok(Self(port.clone(), user, &SPOKEN))
    }
    fn new(port: &Listed, user: &'static str) -> Result<Self, String> {
        let mut taken = lock(&TAKEN);
        let users = taken.entry(port.clone()).or_default();
        let fits = |other: &&str| [[NOTES, CODE], [CODE, NOTES]].contains(&[user, other]);
        if let Some(user) = users.iter().find(|u| !fits(u)) {
            return Err(format!("{} is already used {user}", port.0));
        }
        users.push(user);
        Ok(Self(port.clone(), user, &TAKEN))
    }
}
impl Drop for Claim {
    fn drop(&mut self) {
        let mut taken = lock(self.2);
        if let Some(users) = taken.get_mut(&self.0) {
            if let Some(own) = users.iter().position(|u| *u == self.1) {
                users.remove(own);
            }
            if users.is_empty() {
                taken.remove(&self.0);
            }
        }
    }
}

type Tell = Box<dyn FnMut(u64, Instant, &[u8]) + Send>;
type Ears = Arc<Mutex<BTreeMap<&'static str, Tell>>>;
/// A port that is open once for a keyboard and for timecode, as some systems open none
/// twice. It closes with the last of them.
#[derive(Default)]
struct Shared {
    input: Mutex<Option<MidiInputConnection<Ears>>>,
    ears: Ears,
}
/// One that was away is another port, as its connection is dead.
type Lasting = (Listed, Option<u64>);
static SHARED: Mutex<BTreeMap<Lasting, Weak<Shared>>> = Mutex::new(BTreeMap::new());
/// One of those that hear it.
struct Ear {
    port: Arc<Shared>,
    user: &'static str,
    /// Last, so the port has closed before another can take it.
    _claim: Claim,
}
impl Ear {
    fn open(
        from: MidiInput,
        port: &MidiInputPort,
        (listed, since): Lasting,
        user: &'static str,
        tell: Tell,
    ) -> Result<Self, String> {
        let claim = Claim::new(&listed, user)?;
        let shared = {
            let mut all = lock(&SHARED);
            all.retain(|_, own| own.strong_count() > 0);
            let own = all.entry((listed, since)).or_default();
            own.upgrade().unwrap_or_else(|| {
                let new = Arc::new(Shared::default());
                *own = Arc::downgrade(&new);
                new
            })
        };
        // Only who wants this same port waits while it opens.
        let mut input = lock(&shared.input);
        if input.is_none() {
            let arrive = |stamp, bytes: &[u8], ears: &mut Ears| {
                let now = Instant::now();
                lock(ears)
                    .values_mut()
                    .for_each(|tell| tell(stamp, now, bytes));
            };
            let own = from.connect(port, "in", arrive, shared.ears.clone());
            *input = Some(own.map_err(|e| e.to_string())?);
        }
        lock(&shared.ears).insert(user, tell);
        drop(input);
        Ok(Self {
            port: shared,
            user,
            _claim: claim,
        })
    }
}
impl Drop for Ear {
    fn drop(&mut self) {
        let mut input = lock(&self.port.input);
        let last = {
            let mut ears = lock(&self.port.ears);
            ears.remove(self.user);
            ears.is_empty()
        };
        if last {
            // It can wait for a message that is on its way, which needs the ears.
            *input = None;
        }
    }
}

fn input() -> Result<MidiInput, String> {
    let mut input = MidiInput::new(CLIENT).map_err(|e| e.to_string())?;
    input.ignore(Ignore::TimeAndActiveSense);
    Ok(input)
}
/// One that hears time code too, which others leave out.
fn coded_input() -> Result<MidiInput, String> {
    let mut input = input()?;
    input.ignore(Ignore::ActiveSense);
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
    #[cfg(target_os = "windows")]
    let list = list(to, MidiOutputPort::id);
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        #[cfg(target_os = "windows")]
        let gone = announce::departures(&list.listed);
        #[cfg(not(target_os = "windows"))]
        let gone = announce::departures();
        if !gone.is_empty() {
            called(|c| c.1.departed(&gone));
        }
    }
    #[cfg(not(target_os = "windows"))]
    let list = list(to, MidiOutputPort::id);
    let names = called(|c| c.1.look(&list.listed));
    (list, names)
}

fn choices(
    inputs: Result<Vec<String>, String>,
    outputs: Result<Vec<String>, String>,
    direct: Result<Vec<String>, String>,
    consoles: Vec<String>,
) -> Result<(Names, Option<String>), String> {
    let mut errors = vec![];
    let mut available = |label: &str, result: Result<Vec<String>, String>| {
        result.unwrap_or_else(|e| {
            errors.push(format!("{label} · {e}"));
            Vec::new()
        })
    };
    let mut names = Names {
        inputs: available("MIDI input", inputs),
        outputs: available("MIDI output", outputs),
    };
    for name in available("Direct USB", direct).into_iter().chain(consoles) {
        names.inputs.push(name.clone());
        names.outputs.push(name);
    }
    if errors.is_empty() {
        return Ok((names, None));
    }
    let warning = errors.join(" · ");
    if names.inputs.is_empty() && names.outputs.is_empty() {
        return Err(warning);
    }
    Ok((names, Some(warning)))
}

impl Midi {
    /// Enumerate on the controller worker. Partial results carry a diagnostic
    /// without discarding the other devices.
    pub fn scan() -> Result<(Names, Option<String>), String> {
        let _turn = turn();
        #[cfg(target_os = "linux")]
        let direct = crate::usb::names();
        #[cfg(not(target_os = "linux"))]
        let direct = Ok(Vec::new());
        let consoles = console::names();
        #[cfg(target_os = "linux")]
        let consoles = consoles
            .into_iter()
            .chain(crate::desk_link::names())
            .collect();
        choices(
            input().map(|from| inputs(&from, Inputs::look).1),
            output().map(|to| outputs(&to).1),
            direct,
            consoles,
        )
    }
}
impl Ports for Midi {
    fn carries(&self, protocol: Protocol, pair: &Pair) -> bool {
        #[cfg(target_os = "linux")]
        if crate::desk_link::owns(pair) {
            return crate::desk_link::carries(protocol, pair);
        }
        #[cfg(target_os = "linux")]
        if crate::usb::owns(&pair.input) || crate::usb::owns(&pair.output) {
            return protocol == Protocol::Command8 && pair.input == pair.output;
        }
        match protocol {
            Protocol::ProControl | Protocol::Control24 => false,
            Protocol::Digi002 | Protocol::Digi003 => {
                pair.input == pair.output && console::serves(&pair.input, protocol)
            }
            _ => !console::owns(&pair.input) && !console::owns(&pair.output),
        }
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
        Self::scan().map(|(names, _)| names)
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        #[cfg(target_os = "linux")]
        if crate::desk_link::owns(pair) {
            return crate::desk_link::open(pair);
        }
        #[cfg(target_os = "linux")]
        if crate::usb::owns(&pair.input) || crate::usb::owns(&pair.output) {
            if pair.input != pair.output {
                return Err("choose the same direct USB device for both ports".into());
            }
            return crate::usb::open(&pair.input);
        }
        if console::owns(&pair.input) {
            return console::open(&pair.input);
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
                    c.1.called.rename(&sinks.listed[out], &pair.output);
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
        let said = out.map(|out| Claim::output(&sinks.listed[out], "by a control surface"));
        let said = said.transpose()?;
        let output = sink.map(|sink| to.connect(sink, "out").map_err(|e| e.to_string()));
        let output = output.transpose()?;
        Ok(Box::new(Open {
            _input: input,
            output,
            received,
            full,
            ids,
            known: self.known.clone(),
            _claims: (claim, said),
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
    _claims: (Claim, Option<Claim>),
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

/// An input that hears time code.
pub(crate) struct Taken(#[allow(dead_code)] Ear);
/// An output that is open for one user.
pub(crate) struct Said {
    to: MidiOutputConnection,
    pub port: Listed,
    pub since: Option<u64>,
    /// Last, so the port has closed before another can take it.
    _claim: Claim,
}
impl Said {
    pub fn send(&mut self, message: &[u8]) -> Result<(), String> {
        self.to.send(message).map_err(|e| e.to_string())
    }
}
/// An output of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speaks {
    pub name: String,
    /// What the system calls it. Another device has another one, as far as the system goes.
    pub port: (String, String),
    pub since: Option<u64>,
    /// The input of the same device, if that is sure.
    pub twin: Option<String>,
    pub possible_inputs: Vec<String>,
}
impl Speaks {
    /// Called only by the Event List Send button, outside the audio thread.
    pub fn send_exclusive(&self, data: &[u8]) -> Result<(), String> {
        if data.is_empty()
            || data.len() > 4096
            || data.iter().any(|&b| b > 127)
            || (data[0] == 0 && data.len() < 3)
        {
            return Err("invalid system exclusive payload".into());
        }
        let mut line = say(&self.name, true)?;
        if line.port != self.port || line.since != self.since {
            return Err("the selected output changed. Scan outputs again".into());
        }
        let mut bytes = Vec::with_capacity(data.len() + 2);
        bytes.push(0xf0);
        bytes.extend_from_slice(data);
        bytes.push(0xf7);
        line.send(&bytes)
    }
}
/// All outputs, with what belongs to them.
pub fn speakers() -> Result<Vec<Speaks>, String> {
    let _turn = turn();
    let (sources, heard) = inputs(&input()?, Inputs::look);
    let (sinks, names) = outputs(&output()?);
    let count = |all: &[Listed], name: &str| all.iter().filter(|p| p.0 == name).count();
    let all = sinks.listed.iter().zip(names).map(|(port, name)| {
        let mut known = sources.listed.iter().zip(&heard);
        // ALSA has one number for both ways. Elsewhere a name that only one device has will do.
        let twin = known.find(|(own, _)| match cfg!(target_os = "linux") {
            true => own.0 == port.0 && own.1 == port.1,
            false => {
                own.0 == port.0
                    && count(&sources.listed, &own.0) == 1
                    && count(&sinks.listed, &own.0) == 1
            }
        });
        Speaks {
            name,
            since: called(|c| c.1.since(port)),
            port: port.clone(),
            possible_inputs: sources
                .listed
                .iter()
                .zip(&heard)
                .filter(|(p, _)| p.0 == port.0)
                .map(|(_, n)| n.clone())
                .collect(),
            twin: twin.map(|t| t.1.clone()),
        }
    });
    Ok(all.collect())
}
pub(crate) fn hear(
    name: &str,
    mut tell: impl FnMut(Instant, &[u8]) + Send + 'static,
) -> Result<Taken, String> {
    let turn = turn_soon()?;
    let from = coded_input()?;
    let (all, names) = inputs(&from, Inputs::look);
    drop(turn);
    let at = names.iter().position(|n| n == name);
    let at = at.ok_or_else(|| format!("{name} is not there"))?;
    let port = all.listed[at].clone();
    let since = called(|c| c.0.since(&port));
    let tell: Tell = Box::new(move |_, now, bytes| tell(now, bytes));
    Ear::open(from, &all.ports[at], (port, since), CODE, tell).map(Taken)
}
pub(crate) fn say(name: &str, notes: bool) -> Result<Said, String> {
    let turn = turn_soon()?;
    let to = output()?;
    let (all, names) = outputs(&to);
    let at = names.iter().position(|n| n == name);
    let at = at.ok_or_else(|| format!("{name} is not there"))?;
    let port = all.listed[at].clone();
    let since = called(|c| c.1.since(&port));
    drop(turn);
    let claim = Claim::output(
        &port,
        if notes {
            NOTES
        } else {
            "for timecode or machines"
        },
    )?;
    let to = to
        .connect(&all.ports[at], "out")
        .map_err(|e| e.to_string())?;
    Ok(Said {
        since,
        to,
        port,
        _claim: claim,
    })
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
        let from = coded_input()?;
        let (List { listed, ports }, found) = inputs(&from, |all, listed| {
            let at = all.open(name, listed)?;
            Ok::<_, String>((at, all.since(&listed[at])))
        });
        let (at, since) = found?;
        drop(turn);
        let port = listed[at].clone();
        // It takes the messages of channels alone.
        let tell: Tell = Box::new(move |stamp, now, bytes| gate.arrive(stamp, now, bytes));
        let ear = Ear::open(from, &ports[at], (port.clone(), since), NOTES, tell)?;
        Ok(Box::new(Played {
            _ear: ear,
            port,
            since,
        }))
    }
}
struct Played {
    _ear: Ear,
    port: Listed,
    /// Since when it has been there. If it comes back, that is another time,
    /// and this connection is dead.
    since: Option<u64>,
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
    fn output_generation_survives_refresh_but_not_replacement() {
        let mut register = Inputs::default();
        let port = ("Synth".to_owned(), "1:0".to_owned());
        let ports = std::slice::from_ref(&port);
        register.look(ports);
        let original = register.since(&port).unwrap();
        register.look(ports);
        assert_eq!(register.since(&port), Some(original));
        register.look(&[]);
        register.look(ports);
        assert_ne!(register.since(&port).unwrap(), original);
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            let before = register.since(&port);
            register.departed(&[port.1.clone()].into());
            register.look(ports);
            assert_ne!(register.since(&port), before);
        }
    }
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
        let good = Ok(vec!["MIDI".to_string()]);
        let bad = Err("unavailable".to_string());
        let usb = Ok(vec!["USB".to_string()]);
        let (found, warning) =
            super::choices(good.clone(), bad.clone(), usb.clone(), vec![]).unwrap();
        assert_eq!(found.inputs, ["MIDI", "USB"]);
        assert!(warning.unwrap().contains("MIDI output"));
        let (found, _) = super::choices(bad.clone(), good.clone(), usb, vec![]).unwrap();
        assert_eq!(found.outputs, ["MIDI", "USB"]);
        let (found, warning) = super::choices(good.clone(), good, bad.clone(), vec![]).unwrap();
        assert_eq!(found.inputs, ["MIDI"]);
        assert_eq!(found.outputs, ["MIDI"]);
        assert_eq!(warning.as_deref(), Some("Direct USB · unavailable"));
        assert!(super::choices(bad.clone(), bad.clone(), bad, vec![]).is_err());
        let name = stable("X-Touch:X-Touch MIDI 1 24:0");
        if cfg!(target_os = "linux") {
            assert_eq!(name, "X-Touch:X-Touch MIDI 1");
        }
        assert_eq!(stable("nanoKONTROL 2"), "nanoKONTROL 2");
        assert_eq!(stable("Desk 1:a"), "Desk 1:a");
    }
}
