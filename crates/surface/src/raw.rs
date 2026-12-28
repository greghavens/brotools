//! The control port of a Digi 002 or 003 console on Linux, byte for byte. The
//! sequencer that other MIDI goes through splits the pairs of bytes that move
//! the faders of a Digi 002.
use crate::Port;
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::Path,
};

/// The console is the second MIDI device of its card.
const DEVICE: u8 = 1;
const LABEL: &str = " console (direct)";
/// Bytes left waiting before the unit counts as gone. The driver empties its
/// own buffer as fast as the desk reads.
const WAITING: usize = 32 * 1024;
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
    Ok(Box::new(Raw {
        file,
        waiting: vec![],
    }))
}

struct Raw<F> {
    /// Never waits, neither to read nor to write.
    file: F,
    waiting: Vec<u8>,
}
impl<F: Read + Write> Raw<F> {
    fn flush(&mut self) -> Result<(), String> {
        while !self.waiting.is_empty() {
            match self.file.write(&self.waiting) {
                Ok(0) => break,
                Ok(n) => drop(self.waiting.drain(..n)),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
}
impl<F: Read + Write + Send> Port for Raw<F> {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        // What waits was sent before anything that is read now.
        self.flush()?;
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
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.waiting.extend(bytes);
        self.flush()?;
        if self.waiting.len() > WAITING {
            return Err("the unit takes nothing more".into());
        }
        Ok(())
    }
    /// Reading fails by itself when the unit is gone.
    fn check(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    #[test]
    fn only_consoles_of_this_family_are_listed() {
        let cards = " 0 [NVidia         ]: HDA-Intel - HDA NVidia\n                      HDA NVidia at 0xd1000000 irq 108\n 3 [Digi003        ]: Digi00x - Digi 003\n                      Digidesign Digi 003, GUID 00a07e0100000000 at fw1.0, S400\n";
        let name = "Digi 003 [Digi003] console (direct)".to_owned();
        assert!(owns(&name));
        assert_eq!(consoles(cards), [(name, 3)]);
        assert_eq!(consoles("--- no soundcards ---"), []);
    }
    /// Takes a few bytes at a time and then asks to wait.
    struct Slow(Vec<u8>, usize, bool);
    impl Read for Slow {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(if self.2 {
                io::Error::other("gone")
            } else {
                ErrorKind::WouldBlock.into()
            })
        }
    }
    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let n = bytes.len().min(self.1);
            if n == 0 {
                return Err(ErrorKind::WouldBlock.into());
            }
            self.1 -= n;
            self.0.extend(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn what_the_unit_cannot_take_yet_follows_in_order() {
        let mut port = Raw {
            file: Slow(vec![], 4, false),
            waiting: vec![],
        };
        port.write(&[1, 2, 3]).unwrap();
        port.write(&[4, 5, 6]).unwrap();
        assert_eq!(port.file.0, [1, 2, 3, 4]);
        port.file.1 = 9;
        port.read(&mut vec![]).unwrap();
        assert_eq!(port.file.0, [1, 2, 3, 4, 5, 6]);
        port.file.1 = 0;
        assert!(port.write(&[0; WAITING + 1]).is_err());
        port.file.2 = true;
        assert!(port.read(&mut vec![]).is_err());
    }
}
