//! Where the bytes travel. Codecs and tests know only [`Port`] and [`Connector`].
use crate::Result;
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::{
    collections::VecDeque,
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TrySendError, sync_channel},
    },
};

/// The connection has gone and must be opened again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lost;

pub trait Port: Send {
    /// The next message or datagram, without waiting.
    fn receive(&mut self) -> std::result::Result<Option<Vec<u8>>, Lost>;
    fn send(&mut self, bytes: &[u8]) -> std::result::Result<(), Lost>;
}

pub trait Connector: Send {
    fn open(&mut self) -> Result<Box<dyn Port>>;
    /// Asked every two seconds, because ports can vanish without an error.
    fn present(&mut self) -> bool {
        true
    }
}

const QUEUE: usize = 1024;
const CLIENT: &str = "Bro Tools";

/// One end of a pair of names. ALSA appends client and port numbers that change on
/// every replug, so they are not part of the name.
fn stable(name: &str) -> &str {
    match name.rsplit_once(' ') {
        Some((head, tail))
            if tail.split_once(':').is_some_and(|(a, b)| {
                let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                number(a) && number(b)
            }) =>
        {
            head
        }
        _ => name,
    }
}

fn labels(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut bases: Vec<String> = Vec::new();
    for name in names {
        let base = stable(&name).to_string();
        let same = bases.iter().filter(|b| **b == base).count();
        // Two equal units are told apart by order.
        out.push(if same == 0 {
            base.clone()
        } else {
            format!("{base} #{}", same + 1)
        });
        bases.push(base);
    }
    out
}

macro_rules! ports {
    ($io:expr) => {{
        let ports = $io.ports();
        // An unreadable port keeps its place under an empty name.
        let names = labels(ports.iter().map(|p| $io.port_name(p).unwrap_or_default()));
        names.into_iter().zip(ports)
    }};
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MidiPorts {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

/// Lists MIDI ports without opening one.
pub fn midi_ports() -> Result<MidiPorts> {
    let (input, output) = (MidiInput::new(CLIENT)?, MidiOutput::new(CLIENT)?);
    let named = |n: &String| !n.is_empty();
    Ok(MidiPorts {
        inputs: ports!(input).map(|p| p.0).filter(named).collect(),
        outputs: ports!(output).map(|p| p.0).filter(named).collect(),
    })
}

/// Names from [`midi_ports`].
pub struct Midi {
    input: String,
    output: String,
    scan: Option<(MidiInput, MidiOutput)>,
}

impl Midi {
    pub fn new(input: impl Into<String>, output: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            output: output.into(),
            scan: None,
        }
    }
}

struct MidiPort {
    // Dropping it closes the input.
    _input: MidiInputConnection<()>,
    output: MidiOutputConnection,
    queue: Receiver<Vec<u8>>,
    overflow: Arc<AtomicBool>,
}

impl Connector for Midi {
    fn open(&mut self) -> Result<Box<dyn Port>> {
        let mut input = MidiInput::new(CLIENT)?;
        input.ignore(Ignore::TimeAndActiveSense);
        let output = MidiOutput::new(CLIENT)?;
        let from = ports!(input)
            .find(|p| p.0 == self.input)
            .ok_or("MIDI input is not connected")?
            .1;
        let to = ports!(output)
            .find(|p| p.0 == self.output)
            .ok_or("MIDI output is not connected")?
            .1;
        let (tx, queue) = sync_channel(QUEUE);
        let overflow = Arc::new(AtomicBool::new(false));
        let full = overflow.clone();
        let output = output
            .connect(&to, "surface out")
            .map_err(|e| e.to_string())?;
        let input = input
            .connect(
                &from,
                "surface in",
                move |_, bytes, ()| {
                    if let Err(TrySendError::Full(_)) = tx.try_send(bytes.to_vec()) {
                        full.store(true, Ordering::Relaxed);
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        Ok(Box::new(MidiPort {
            _input: input,
            output,
            queue,
            overflow,
        }))
    }

    fn present(&mut self) -> bool {
        if self.scan.is_none() {
            self.scan = MidiInput::new(CLIENT)
                .ok()
                .zip(MidiOutput::new(CLIENT).ok());
        }
        // Without a scanner there is no evidence of loss.
        self.scan.as_ref().is_none_or(|(input, output)| {
            ports!(input).any(|p| p.0 == self.input) && ports!(output).any(|p| p.0 == self.output)
        })
    }
}

impl Port for MidiPort {
    fn receive(&mut self) -> std::result::Result<Option<Vec<u8>>, Lost> {
        // A lost release would leave a fader held, so start again.
        if self.overflow.load(Ordering::Relaxed) {
            return Err(Lost);
        }
        Ok(self.queue.try_recv().ok())
    }

    fn send(&mut self, bytes: &[u8]) -> std::result::Result<(), Lost> {
        self.output.send(bytes).map_err(|_| Lost)
    }
}

/// UDP for OSC. Loopback only, unless the user turns the network on and names the
/// device. Packets from any other address are ignored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Udp {
    port: u16,
    listen: IpAddr,
    peer: Option<SocketAddr>,
}

impl Udp {
    /// Programs on this computer. The first to speak receives the replies.
    pub fn loopback(port: u16) -> Self {
        Self {
            port,
            listen: Ipv4Addr::LOCALHOST.into(),
            peer: None,
        }
    }

    /// One device on the network. Call only after the user agrees. `listen` is the
    /// address of the chosen network interface.
    pub fn network(listen: IpAddr, port: u16, peer: SocketAddr) -> Result<Self> {
        if peer.ip().is_unspecified() || peer.ip().is_multicast() || peer.port() == 0 {
            return Err("name one device address and port".into());
        }
        if listen.is_ipv4() != peer.is_ipv4() {
            return Err("both addresses must be IPv4 or IPv6".into());
        }
        Ok(Self {
            port,
            listen,
            peer: Some(peer),
        })
    }
}

struct UdpPort {
    socket: UdpSocket,
    peer: Option<SocketAddr>,
    fixed: bool,
}

impl Connector for Udp {
    fn open(&mut self) -> Result<Box<dyn Port>> {
        let socket = UdpSocket::bind((self.listen, self.port))?;
        socket.set_nonblocking(true)?;
        Ok(Box::new(UdpPort {
            socket,
            peer: self.peer,
            fixed: self.peer.is_some(),
        }))
    }
}

impl Port for UdpPort {
    fn receive(&mut self) -> std::result::Result<Option<Vec<u8>>, Lost> {
        let mut buffer = [0; 8192];
        for _ in 0..64 {
            match self.socket.recv_from(&mut buffer) {
                // Tablets send from any port, and expect answers on a set one.
                Ok((_, from)) if self.fixed && self.peer.map(|p| p.ip()) != Some(from.ip()) => {}
                Ok((n, from)) => {
                    if !self.fixed {
                        self.peer = Some(from);
                    }
                    return Ok(Some(buffer[..n].to_vec()));
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                // Windows reports a closed peer or a long packet here. Neither ends UDP.
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionRefused
                            | ErrorKind::Interrupted
                    ) || e.raw_os_error() == Some(10040) => {}
                Err(_) => return Err(Lost),
            }
        }
        Ok(None)
    }

    fn send(&mut self, bytes: &[u8]) -> std::result::Result<(), Lost> {
        if let Some(peer) = self.peer {
            // UDP promises nothing. A failed packet is a lost packet.
            drop(self.socket.send_to(bytes, peer));
        }
        Ok(())
    }
}

/// A cable without hardware, for tests and demonstrations.
#[derive(Clone, Default)]
pub struct Simulated(Arc<Mutex<Cable>>);

#[derive(Default)]
struct Cable {
    unplugged: bool,
    epoch: u64,
    to_host: VecDeque<Vec<u8>>,
    from_host: Vec<Vec<u8>>,
}

struct SimulatedPort {
    cable: Simulated,
    epoch: u64,
}

impl Simulated {
    fn with<T>(&self, f: impl FnOnce(&mut Cable) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Bytes from the surface.
    pub fn play(&self, bytes: &[u8]) {
        self.with(|c| c.to_host.push_back(bytes.to_vec()));
    }

    /// Takes what the host has sent.
    pub fn sent(&self) -> Vec<Vec<u8>> {
        self.with(|c| std::mem::take(&mut c.from_host))
    }

    pub fn unplug(&self) {
        self.with(|c| {
            c.unplugged = true;
            c.to_host.clear();
        });
    }

    pub fn plug(&self) {
        self.with(|c| c.unplugged = false);
    }
}

impl Connector for Simulated {
    fn open(&mut self) -> Result<Box<dyn Port>> {
        let epoch = self.with(|c| {
            c.epoch += 1;
            (!c.unplugged).then_some(c.epoch)
        });
        Ok(Box::new(SimulatedPort {
            epoch: epoch.ok_or("unplugged")?,
            cable: self.clone(),
        }))
    }

    fn present(&mut self) -> bool {
        self.with(|c| !c.unplugged)
    }
}

impl SimulatedPort {
    fn live(&self, c: &Cable) -> std::result::Result<(), Lost> {
        if c.unplugged || c.epoch != self.epoch {
            Err(Lost)
        } else {
            Ok(())
        }
    }
}

impl Port for SimulatedPort {
    fn receive(&mut self) -> std::result::Result<Option<Vec<u8>>, Lost> {
        self.cable.with(|c| {
            self.live(c)?;
            Ok(c.to_host.pop_front())
        })
    }

    fn send(&mut self, bytes: &[u8]) -> std::result::Result<(), Lost> {
        self.cable.with(|c| {
            self.live(c)?;
            c.from_host.push(bytes.to_vec());
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_names_survive_a_replug() {
        assert_eq!(stable("X-Touch:X-Touch MIDI 1 24:0"), "X-Touch:X-Touch MIDI 1");
        assert_eq!(stable("Unit 4"), "Unit 4");
        assert_eq!(stable("Unit a:0"), "Unit a:0");
        assert_eq!(
            labels(["XT 20:0", "XT 24:0", "Main 28:0"].map(String::from).into_iter()),
            ["XT", "XT #2", "Main"]
        );
    }
}
