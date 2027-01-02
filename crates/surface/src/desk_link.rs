//! Dedicated user-selected socket. The workstation never opens a packet socket.
use crate::{Pair, Port, Protocol};
use std::{
    io::{ErrorKind, Read, Write},
    os::unix::{fs::FileTypeExt, net::UnixStream},
    path::PathBuf,
};
const LABEL: &str = "DigiNet (local desk helper)";
fn path() -> Option<PathBuf> {
    std::env::var_os("BROTOOLS_DIGINET_SOCKET")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}
pub(super) fn names() -> Option<String> {
    path()
        .filter(|p| {
            p.symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket())
        })
        .map(|_| LABEL.to_owned())
}
pub(super) fn owns(pair: &Pair) -> bool {
    pair.input == LABEL || pair.output == LABEL
}
pub(super) fn carries(protocol: Protocol, pair: &Pair) -> bool {
    matches!(protocol, Protocol::ProControl | Protocol::Control24)
        && pair.input == LABEL
        && pair.output == LABEL
}
pub(super) fn open(pair: &Pair) -> Result<Box<dyn Port>, String> {
    if pair.input != LABEL || pair.output != LABEL {
        return Err("Choose the same DigiNet helper on both ports".into());
    }
    let path = path().ok_or("Set BROTOOLS_DIGINET_SOCKET to the local desk helper socket")?;
    let stream = UnixStream::connect(path).map_err(|e| format!("Desk helper: {e}"))?;
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(Box::new(Link(stream)))
}
struct Link(UnixStream);
impl Port for Link {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        // The existing codec reassembles frames split across polls.
        let mut buf = [0; 16384];
        match self.0.read(&mut buf) {
            Ok(0) => Err("Desk helper disconnected".into()),
            Ok(n) => {
                into.extend_from_slice(&buf[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        // Any incomplete send drops the connection. The next handshake
        // starts with an empty stream instead of appending to a partial frame.
        self.0.write_all(bytes).map_err(|e| {
            let _ = self.0.shutdown(std::net::Shutdown::Both);
            e.to_string()
        })
    }
    fn check(&mut self) -> Result<(), String> {
        match self.0.take_error().map_err(|e| e.to_string())? {
            Some(e) => Err(e.to_string()),
            None => Ok(()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_blocked_writer_cannot_append_another_frame() {
        let (desk, mut peer) = UnixStream::pair().unwrap();
        desk.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let mut port = Link(desk);
        let block = [0; 4096];
        assert!((0..4096).any(|_| port.write(&block).is_err()));
        let mut all = Vec::new();
        peer.read_to_end(&mut all).unwrap();
        assert!(!all.is_empty());
        assert!(port.write(&[0; 16]).is_err());
    }
    #[test]
    fn separate_from_midi_and_reports_disconnect() -> Result<(), String> {
        let mut pair = Pair {
            input: LABEL.into(),
            output: LABEL.into(),
        };
        assert!(carries(Protocol::Control24, &pair) && carries(Protocol::ProControl, &pair));
        assert!(!carries(Protocol::Hui, &pair));
        pair.output = "MIDI".into();
        assert!(!carries(Protocol::Control24, &pair));
        let (desk, mut peer) = UnixStream::pair().unwrap();
        desk.set_nonblocking(true).unwrap();
        let mut port = Link(desk);
        let mut received = Vec::new();
        port.read(&mut received)?;
        assert!(received.is_empty());
        peer.write_all(&[0, 16]).unwrap();
        port.read(&mut received)?;
        peer.write_all(&[0; 14]).unwrap();
        port.read(&mut received)?;
        assert_eq!(received.len(), 16);
        port.write(&received)?;
        let mut copy = [0; 16];
        peer.read_exact(&mut copy).unwrap();
        assert_eq!(received, copy);
        drop(peer);
        assert!(port.read(&mut received).is_err());
        Ok(())
    }
}
