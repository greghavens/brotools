//! UDP for OSC. Packets carry their length in front, as OSC 1.0 frames them
//! on a stream, so the driver can treat them like any other bytes.
use crate::{Names, Pair, Port, Ports};
use std::{
    io::ErrorKind,
    net::{SocketAddr, UdpSocket},
};

/// Longest packet accepted.
pub(crate) const LARGEST: usize = 8192;
/// Packets taken in one poll.
const BATCH: usize = 1024;

/// Reaches OSC devices. In a [`Pair`], `input` is the address and port to
/// listen on and `output` the address and port of the device. There is
/// nothing to list.
pub struct Udp {
    network: bool,
}
impl Udp {
    /// Programs on this computer only. An empty `output` answers whoever spoke
    /// last.
    pub fn loopback() -> Self {
        Self { network: false }
    }
    /// Devices on the network. Use it only once the user has agreed. Each pair
    /// has to name its device, and nobody else is listened to.
    pub fn network() -> Self {
        Self { network: true }
    }
}

impl Ports for Udp {
    fn names(&mut self) -> Result<Names, String> {
        Ok(Names::default())
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let address = |text: &str| {
            let address = text.parse::<SocketAddr>();
            address.map_err(|_| format!("{text} is not an address and port"))
        };
        let listen = address(&pair.input)?;
        let device = match pair.output.trim() {
            "" => None,
            text => Some(address(text)?),
        };
        if let Some(d) = device
            && (d.ip().is_unspecified() || d.ip().is_multicast() || d.port() == 0)
        {
            return Err(format!("{d} is not one device"));
        }
        if !self.network {
            let local = |a: &SocketAddr| a.ip().is_loopback();
            if !local(&listen) || !device.as_ref().is_none_or(local) {
                return Err("the network is switched off for control surfaces".into());
            }
        } else if device.is_none() {
            return Err("name the address of the device".into());
        }
        let socket = UdpSocket::bind(listen).map_err(|e| e.to_string())?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Box::new(Open {
            socket,
            device,
            named: device.is_some(),
        }))
    }
}

struct Open {
    socket: UdpSocket,
    device: Option<SocketAddr>,
    named: bool,
}
impl Port for Open {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        let mut packet = [0; LARGEST + 1];
        for _ in 0..BATCH {
            match self.socket.recv_from(&mut packet) {
                Ok((size, from)) => {
                    // Tablets send from any port but listen on a fixed one.
                    let stranger = self.named && self.device.is_none_or(|d| d.ip() != from.ip());
                    if stranger || size == 0 || size > LARGEST {
                        continue;
                    }
                    if !self.named {
                        self.device = Some(from);
                    }
                    into.extend((size as u32).to_be_bytes());
                    into.extend(&packet[..size]);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // Windows reports a closed device or a long packet here.
                // Neither ends the socket.
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionRefused
                            | ErrorKind::Interrupted
                    ) || (cfg!(windows) && e.raw_os_error() == Some(10040)) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let Some(device) = self.device else {
            return Ok(());
        };
        let mut rest = bytes;
        while let Some((size, tail)) = rest.split_first_chunk() {
            let size = u32::from_be_bytes(*size) as usize;
            let Some((packet, tail)) = tail.split_at_checked(size) else {
                break;
            };
            // A packet that cannot be sent is a lost packet, as on any network.
            let _ = self.socket.send_to(packet, device);
            rest = tail;
        }
        Ok(())
    }
    fn check(&mut self) -> Result<(), String> {
        Ok(())
    }
}
