//! Optional Command|8 transport on Linux. Only the selected interface is claimed.
//! All device work runs on the surface worker, never on an audio callback.
use crate::{Port, wire::messages};
use nusb::{
    DeviceInfo, Endpoint, MaybeFuture,
    transfer::{Buffer, Bulk, In, Out},
};
use std::time::Duration;

const VENDOR: u16 = 0x0dba;
const PRODUCT: u16 = 0x8000;
const INTERFACE: u8 = 1;
const OUT: u8 = 0x01;
const IN: u8 = 0x81;
const PACKET: usize = 64;
/// Reads kept waiting, and writes the unit may leave waiting.
const READS: usize = 4;
const WRITES: usize = 64;
/// Reads taken in one poll.
const BATCH: usize = 256;
const LABEL: &str = "Command|8 (direct USB ";

/// Every attached unit, named for the socket it is plugged into.
fn list() -> Result<Vec<(String, DeviceInfo)>, String> {
    let devices = nusb::list_devices().wait().map_err(|e| e.to_string())?;
    let ours = devices.filter(|d| (d.vendor_id(), d.product_id()) == (VENDOR, PRODUCT));
    let name = |d: DeviceInfo| {
        let sockets: Vec<_> = d.port_chain().iter().map(u8::to_string).collect();
        let name = format!("{LABEL}{}-{})", d.bus_id(), sockets.join("."));
        (name, d)
    };
    Ok(ours.map(name).collect())
}
pub(crate) fn owns(name: &str) -> bool {
    name.starts_with(LABEL)
}
pub(crate) fn names() -> Vec<String> {
    // Without USB there is still MIDI.
    let found = list().unwrap_or_default();
    found.into_iter().map(|(name, _)| name).collect()
}
pub(crate) fn open(name: &str) -> Result<Box<dyn Port>, String> {
    let found = list()?.into_iter().find(|(n, _)| n == name);
    let (_, device) = found.ok_or_else(|| format!("{name} is not connected"))?;
    let device = device.open().wait().map_err(|e| e.to_string())?;
    // Leave busy interfaces and kernel drivers alone.
    let interface = device.claim_interface(INTERFACE).wait();
    let interface = interface.map_err(|e| e.to_string())?;
    let output = interface.endpoint(OUT).map_err(|e| e.to_string())?;
    let mut input: Endpoint<Bulk, In> = interface.endpoint(IN).map_err(|e| e.to_string())?;
    for _ in 0..READS {
        input.submit(Buffer::new(PACKET));
    }
    Ok(Box::new(Open { input, output }))
}

struct Open {
    input: Endpoint<Bulk, In>,
    output: Endpoint<Bulk, Out>,
}
impl Open {
    fn written(&mut self) -> Result<(), String> {
        while self.output.pending() > 0 {
            let Some(done) = self.output.wait_next_complete(Duration::ZERO) else {
                break;
            };
            done.status.map_err(|e| e.to_string())?;
            if done.actual_len != done.buffer.len() {
                return Err("incomplete USB feedback".into());
            }
        }
        Ok(())
    }
}
impl Port for Open {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        for _ in 0..BATCH {
            let Some(done) = self.input.wait_next_complete(Duration::ZERO) else {
                break;
            };
            done.status.map_err(|e| e.to_string())?;
            unpack(&done.buffer[..done.actual_len], into);
            self.input.submit(Buffer::new(PACKET));
        }
        self.written()
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.written()?;
        let mut packets = vec![];
        for message in messages(bytes) {
            pack(message, &mut packets);
        }
        for chunk in packets.chunks(PACKET) {
            if self.output.pending() >= WRITES {
                return Err("the unit takes nothing more".into());
            }
            self.output.submit(chunk.to_vec().into());
        }
        Ok(())
    }
    /// A pending read fails by itself when the unit is gone.
    fn check(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// One complete message as USB MIDI packets on the first cable: a code that
/// tells the length, then three bytes.
fn pack(message: &[u8], out: &mut Vec<u8>) {
    let Some(status) = message.first() else {
        return;
    };
    let mut packet = |code, part: &[u8]| {
        let byte = |i: usize| part.get(i).copied().unwrap_or(0);
        out.extend([code, byte(0), byte(1), byte(2)]);
    };
    match status {
        0xf0 => {
            let mut parts = message.chunks(3).peekable();
            while let Some(part) = parts.next() {
                let last = 4 + part.len() as u8;
                packet(if parts.peek().is_some() { 4 } else { last }, part);
            }
        }
        0x80..=0xef => packet(status >> 4, message),
        _ => {}
    }
}
/// A note without its number, which may have been any release.
const CUT: [u8; 2] = [0x90, 0xf7];
/// The bytes of whole packets from the first cable. The others are the MIDI
/// sockets at the back. A packet that was cut becomes a note that was cut, as
/// it may have been a release.
fn unpack(packets: &[u8], out: &mut Vec<u8>) {
    let (packets, cut) = packets.as_chunks::<4>();
    for packet in packets {
        let length = match packet[0] {
            0x05 | 0x0f => 1,
            0x02 | 0x06 | 0x0c | 0x0d => 2,
            0x03 | 0x04 | 0x07..=0x0b | 0x0e => 3,
            _ => 0,
        };
        if length == 0 {
            continue;
        }
        let bytes = &packet[1..=length];
        // The code repeats what the bytes say.
        let data = |bytes: &[u8]| bytes.iter().all(|b| *b < 0x80);
        let whole = match packet[0] {
            code @ 0x08..=0x0e => bytes[0] >> 4 == code && data(&bytes[1..]),
            // Inside a long message, and its end.
            0x04 => (bytes[0] == 0xf0 || data(&bytes[..1])) && data(&bytes[1..]),
            0x06 | 0x07 => {
                let (end, rest) = bytes.split_last().unwrap_or((&0, &[]));
                *end == 0xf7 && (data(rest) || rest[0] == 0xf0 && data(&rest[1..]))
            }
            0x02 => matches!(bytes[0], 0xf1 | 0xf3) && data(&bytes[1..]),
            0x03 => bytes[0] == 0xf2 && data(&bytes[1..]),
            0x05 => matches!(bytes[0], 0xf6 | 0xf7),
            0x0f => bytes[0] >= 0xf8,
            _ => true,
        };
        out.extend(if whole { bytes } else { &CUT });
    }
    if !cut.is_empty() {
        out.extend(CUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packets_follow_the_usb_midi_table() {
        use crate::{Midi, Pair, Ports, Protocol};
        let mut midi = Midi::default();
        let name = format!("{LABEL}1-1)");
        let mut pair = Pair {
            input: name.clone(),
            output: name,
        };
        assert!(midi.carries(Protocol::Command8, &pair));
        assert!(!midi.carries(Protocol::Hui, &pair));
        pair.output = "MIDI controller".into();
        assert!(!midi.carries(Protocol::Command8, &pair));
        assert!(midi.open(&pair).is_err());
        pair.input = pair.output.clone();
        assert!(midi.carries(Protocol::Command8, &pair));

        let packed = |message: &[u8]| {
            let mut out = vec![];
            pack(message, &mut out);
            out
        };
        assert_eq!(packed(&[0x90, 0, 0x7f]), [9, 0x90, 0, 0x7f]);
        assert_eq!(packed(&[0xb0, 1, 2]), [0x0b, 0xb0, 1, 2]);
        let ring = [0xf0, 0x13, 1, 0, 5, 0x20, 0xf7];
        let packets = [4, 0xf0, 0x13, 1, 4, 0, 5, 0x20, 5, 0xf7, 0, 0];
        assert_eq!(packed(&ring), packets);
        assert_eq!(packed(&[0xf0, 1, 0xf7]), [7, 0xf0, 1, 0xf7]);
        assert_eq!(packed(&[0xf0, 0xf7]), [6, 0xf0, 0xf7, 0]);
        assert!(packed(&[]).is_empty());
        let mut back = vec![];
        unpack(&packets, &mut back);
        assert_eq!(back, ring);
    }
    #[test]
    fn other_cables_and_broken_packets_are_left_out() {
        let mut out = vec![];
        let bytes = [0x19, 0x90, 1, 2, 0, 1, 2, 3, 0x0f, 0xf8, 0, 0, 9, 0x90, 1];
        unpack(&bytes, &mut out);
        assert_eq!(out, [0xf8, 0x90, 0xf7]);
        for bytes in [
            [2, 0x90, 0x01, 0],
            [0x0f, 0x90, 0, 0],
            [9, 0x10, 0x0a, 0x0e],
            [9, 0x90, 0x8a, 0x0e],
            [9, 0x80, 1, 2],
            [7, 0x10, 0x0a, 0x0e],
            [4, 0x10, 0x8a, 0x0e],
        ] {
            let mut out = vec![];
            unpack(&bytes, &mut out);
            assert_eq!(out, CUT, "{bytes:x?}");
        }
    }
}
