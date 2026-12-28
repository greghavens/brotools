//! Real MIDI ports through midir. All unsafe calls stay inside that crate.
use crate::{Names, Pair, Port, Ports, identity::Identity, wire::messages};
use midir::{
    Ignore, MidiIO, MidiInput, MidiInputConnection, MidiInputPort, MidiOutput,
    MidiOutputConnection, MidiOutputPort,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
};

/// Messages held between two polls. A unit cannot send this many in a second.
const WAITING: usize = 2048;
const CLIENT: &str = "Bro Tools surface";

/// The MIDI ports of this computer.
#[derive(Default)]
pub struct Midi {
    inputs: Identity,
    outputs: Identity,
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
        self.inputs = Identity::new(pairs.iter().map(|p| &*p.input));
        self.outputs = Identity::new(pairs.iter().map(|p| &*p.output));
    }
    fn names(&mut self) -> Result<Names, String> {
        Ok(Names {
            inputs: self.inputs.names(&list(&input()?, MidiInputPort::id).0),
            outputs: self.outputs.names(&list(&output()?, MidiOutputPort::id).0),
        })
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let (from, to) = (input()?, output()?);
        let (sources, sinks) = (
            list(&from, MidiInputPort::id),
            list(&to, MidiOutputPort::id),
        );
        let source = &sources.1[self.inputs.find(&pair.input, &sources.0)?];
        let sink = &sinks.1[self.outputs.find(&pair.output, &sinks.0)?];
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
        }))
    }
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
        let gone = input()?.find_port_by_id(&self.ids.0).is_none()
            || output()?.find_port_by_id(&self.ids.1).is_none();
        if gone {
            return Err("the unit was disconnected".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
