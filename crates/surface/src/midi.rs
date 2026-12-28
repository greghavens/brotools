//! Real MIDI ports through midir. All unsafe calls stay inside that crate.
use crate::{Names, Pair, Port, Ports, wire::messages};
use midir::{Ignore, MidiIO, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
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
pub struct Midi;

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
/// Ports by name, without our own. Identical devices are numbered in the
/// order the system lists them.
fn list<T: MidiIO>(io: &T) -> Vec<(String, T::Port)> {
    let mut found: Vec<(String, T::Port)> = vec![];
    for port in io.ports() {
        // A port that vanishes while being listed has no name any more.
        let Ok(name) = io.port_name(&port) else {
            continue;
        };
        if name.starts_with(CLIENT) {
            continue;
        }
        found.push((unique(stable(&name), found.iter().map(|f| &*f.0)), port));
    }
    found
}
fn unique<'a>(name: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let free = |n: &String| taken.clone().all(|t| t != n);
    let mut names = (2..).map(|n| format!("{name} #{n}"));
    Some(name.to_owned())
        .filter(free)
        .unwrap_or_else(|| names.find(free).unwrap_or_default())
}
fn find<T: MidiIO>(io: &T, name: &str) -> Result<T::Port, String> {
    let found = list(io).into_iter().find(|(n, _)| n == name);
    found
        .map(|(_, port)| port)
        .ok_or_else(|| format!("{name} is not connected"))
}

impl Ports for Midi {
    fn names(&mut self) -> Result<Names, String> {
        fn names<T: MidiIO>(io: &T) -> Vec<String> {
            list(io).into_iter().map(|(name, _)| name).collect()
        }
        Ok(Names {
            inputs: names(&input()?),
            outputs: names(&output()?),
        })
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let (from, to) = (input()?, output()?);
        let source = find(&from, &pair.input)?;
        let sink = find(&to, &pair.output)?;
        let ids = (source.id(), sink.id());
        let (sender, received) = sync_channel(WAITING);
        let full = Arc::new(AtomicBool::new(false));
        let gate = (sender, full.clone());
        let input = from
            .connect(&source, "in", arrive, gate)
            .map_err(|e| e.to_string())?;
        let output = to.connect(&sink, "out").map_err(|e| e.to_string())?;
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
        let taken = ["Unit", "Unit #2"];
        assert_eq!(unique("Unit", taken.into_iter()), "Unit #3");
        assert_eq!(unique("Other", taken.into_iter()), "Other");
    }
}
