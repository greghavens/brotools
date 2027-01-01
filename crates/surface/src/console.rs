//! The control port of a Digi 002 or 003 console on Linux, byte for byte. The
//! sequencer that other MIDI goes through splits the pairs of bytes that move
//! the faders of a Digi 002.
use crate::{Port, Protocol};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::Path,
};

/// The console is the second MIDI device of its card.
const DEVICE: u8 = 1;
const LABEL: &str = " console (direct)";
/// Bytes taken in one poll.
const BATCH: usize = 16 * 1024;

/// Names and card numbers of the consoles in the system's list of cards.
fn consoles(cards: &str) -> Vec<(String, u32)> {
    let console = |line: &str| {
        let (number, rest) = line.split_once('[')?;
        let (id, model) = rest.split_once("]: Digi00x - ")?;
        let name = format!("{} [{}]{LABEL}", model.trim(), id.trim());
        Some((name, number.trim().parse().ok()?))
    };
    cards.lines().filter_map(console).collect()
}
fn list() -> Vec<(String, String)> {
    // Without ALSA there is no such file.
    let cards = fs::read_to_string("/proc/asound/cards").unwrap_or_default();
    let path = |(name, card)| (name, format!("/dev/snd/midiC{card}D{DEVICE}"));
    let found = consoles(&cards).into_iter().map(path);
    // A rack has no such device.
    found.filter(|(_, path)| Path::new(path).exists()).collect()
}

pub(crate) fn owns(name: &str) -> bool {
    name.ends_with(LABEL)
}
/// Whether this is the port of a console that speaks so. Only its model counts, and not
/// what the system calls its card.
pub(crate) fn serves(name: &str, protocol: Protocol) -> bool {
    let card = name.strip_suffix(LABEL).and_then(|n| n.rsplit_once(" ["));
    card.is_some_and(|(model, _)| match protocol {
        Protocol::Digi002 => model.contains("002"),
        Protocol::Digi003 => model.contains("003"),
        _ => false,
    })
}
pub(crate) fn names() -> Vec<String> {
    list().into_iter().map(|(name, _)| name).collect()
}
pub(crate) fn open(name: &str) -> Result<Box<dyn Port>, String> {
    let found = list().into_iter().find(|(n, _)| n == name);
    let (_, path) = found.ok_or_else(|| format!("{name} is not connected"))?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0o4000;
        options.custom_flags(O_NONBLOCK);
    }
    let file = options.open(&path).map_err(|e| format!("{path}: {e}"))?;
    Ok(Box::new(Raw { file }))
}

struct Raw {
    /// Never waits, neither to read nor to write.
    file: File,
}
impl Port for Raw {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        let mut part = [0; 1024];
        let mut left = BATCH;
        while left > 0 {
            match self.file.read(&mut part) {
                Ok(0) => break,
                Ok(n) => {
                    into.extend(&part[..n]);
                    left = left.saturating_sub(n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
    /// The system keeps 4096 bytes, several times what a whole drawing takes.
    /// A desk that lets them fill up is gone, and what it missed must not
    /// reach a motor later.
    fn write(&mut self, mut bytes: &[u8]) -> Result<(), String> {
        while !bytes.is_empty() {
            match self.file.write(bytes) {
                Ok(n) if n > 0 => bytes = &bytes[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() != ErrorKind::WouldBlock => return Err(e.to_string()),
                _ => return Err("the unit takes nothing more".into()),
            }
        }
        Ok(())
    }
    /// Reading fails by itself when the unit is gone.
    fn check(&mut self) -> Result<(), String> {
        Ok(())
    }
}
