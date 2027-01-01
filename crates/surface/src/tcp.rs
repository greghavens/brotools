//! MIDI over TCP, as network mixers by Allen & Heath have it: the plain bytes of MIDI
//! in both directions.
use crate::{Names, Pair, Port, Ports};
use std::{
    io::{ErrorKind, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

/// How long a device may take to answer a call. Only the thread of its board waits.
const PATIENCE: Duration = Duration::from_secs(2);
/// One that has answered before and is silent this long has gone. It is asked every time
/// the port is checked.
const LOST_AFTER: Duration = Duration::from_secs(16);
/// Bytes that may wait for a device that takes none.
const MOST_WAITING: usize = 1 << 16;
/// Asks an SQ or a Qu on MIDI channel 1 whether matrix 3 is muted. It changes nothing.
/// The answer begins with the same numbers.
const ASK: [u8; 9] = [0xb0, 0x63, 0x00, 0xb0, 0x62, 0x57, 0xb0, 0x60, 0x7f];

/// Calls devices on the network. In a [`Pair`] both names are the address of the device,
/// which may come with a port. Nobody can call in, and no other address is ever called.
pub struct Tcp {
    port: u16,
}
impl Tcp {
    /// For devices that listen on this port. Use it only once the user has named one.
    pub fn new(port: u16) -> Self {
        Self { port }
    }
}
impl Ports for Tcp {
    fn names(&mut self) -> Result<Names, String> {
        Ok(Names::default())
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let text = pair.output.trim();
        let whole = text.parse::<SocketAddr>();
        let whole = whole.or_else(|_| Ok(SocketAddr::new(text.parse::<IpAddr>()?, self.port)));
        let to = whole.map_err(|_: std::net::AddrParseError| {
            format!("{text:?} is not an address such as 192.168.1.60")
        })?;
        let ip = to.ip();
        let all = ip == IpAddr::from([255; 4]);
        if ip.is_unspecified() || ip.is_multicast() || all || to.port() == 0 {
            return Err(format!("{to} is not one device"));
        }
        let fail = |e: std::io::Error| format!("{to}: {e}");
        let stream = TcpStream::connect_timeout(&to, PATIENCE).map_err(fail)?;
        stream.set_nodelay(true).map_err(fail)?;
        stream.set_nonblocking(true).map_err(fail)?;
        Ok(Box::new(Open {
            stream,
            waiting: vec![],
            heard: None,
            answers: false,
        }))
    }
}

struct Open {
    stream: TcpStream,
    waiting: Vec<u8>,
    /// When anything last came from it.
    heard: Option<Instant>,
    /// It has answered a question. One on another MIDI channel never does.
    answers: bool,
}
impl Open {
    fn flush(&mut self) -> Result<(), String> {
        while !self.waiting.is_empty() {
            match self.stream.write(&self.waiting) {
                Ok(0) => return Err("the device takes nothing any more".into()),
                Ok(n) => drop(self.waiting.drain(..n)),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
}
impl Port for Open {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
        self.flush()?;
        let mut part = [0; 4096];
        for _ in 0..16 {
            match self.stream.read(&mut part) {
                Ok(0) => return Err("the device has ended the connection".into()),
                Ok(n) => {
                    self.heard = Some(Instant::now());
                    self.answers |= part[..n].windows(6).any(|w| *w == ASK[..6]);
                    into.extend(&part[..n]);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.waiting.len() + bytes.len() > MOST_WAITING {
            return Err("the device takes nothing any more".into());
        }
        self.waiting.extend(bytes);
        self.flush()
    }
    fn check(&mut self) -> Result<(), String> {
        if self.answers && self.heard.is_some_and(|at| at.elapsed() >= LOST_AFTER) {
            return Err("the device does not answer any more".into());
        }
        // A cable that was pulled ends no connection by itself.
        self.write(&ASK)
    }
}
