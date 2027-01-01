//! MIDI over TCP, as network mixers by Allen & Heath have it: the plain bytes of MIDI
//! in both directions.
use crate::{
    Names, Pair, Port, Ports,
    wire::{Message, Parser},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{ErrorKind, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

/// How long a device may take to answer a call. Only the thread of its board waits.
const PATIENCE: Duration = Duration::from_secs(2);
/// How long one may take to answer a question. It is asked whenever the port is checked.
const ANSWER: Duration = Duration::from_secs(10);
/// Moves that wait longer than a motor takes are old by then. The connection is given up,
/// and the next one begins with how things stand.
const STALE: Duration = Duration::from_millis(500);
/// Bytes that may wait for a device that takes none.
const MOST_WAITING: usize = 1 << 16;
/// Ahead of an address, so that no other kind of port has the same name.
const KIND: &str = "tcp:";

/// What a device can be asked without changing anything, to learn whether it is there.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Question {
    /// An SQ or a Qu on MIDI channel 1 whether matrix 3 is muted.
    AllenHeath,
}
/// The number of that mute, and controllers 99 and 98, which choose a number.
const MUTE: [u8; 2] = [0x00, 0x57];
const ASK: [u8; 9] = [0xb0, 99, MUTE[0], 0xb0, 98, MUTE[1], 0xb0, 96, 0x7f];

/// One device by its address, which may come with a port and else gets this one.
pub(crate) fn address(text: &str, port: u16) -> Result<SocketAddr, String> {
    let text = text.trim();
    let text = text.strip_prefix(KIND).unwrap_or(text);
    let whole = text.parse::<SocketAddr>();
    let whole = whole.or_else(|_| Ok(SocketAddr::new(text.parse::<IpAddr>()?, port)));
    let to = whole.map_err(|_: std::net::AddrParseError| {
        format!("{text:?} is not an address such as 192.168.1.60")
    })?;
    let ip = to.ip().to_canonical();
    let all = ip == IpAddr::from([255; 4]);
    if ip.is_unspecified() || ip.is_multicast() || all || to.port() == 0 {
        return Err(format!("{to} is not one device"));
    }
    Ok(SocketAddr::new(ip, to.port()))
}
/// The one name of that device, however it was typed.
pub(crate) fn name(text: &str, port: u16) -> Result<String, String> {
    address(text, port).map(|to| format!("{KIND}{to}"))
}

/// Calls devices on the network. In a [`Pair`] both names are the address of the device,
/// which may come with a port. Nobody can call in, and no other address is ever called.
pub struct Tcp {
    port: u16,
    asks: Option<Question>,
}
impl Tcp {
    /// For devices that listen on this port. Use it only once the user has named one.
    /// Without a question, nothing is sent but what the board shows.
    pub fn new(port: u16, asks: Option<Question>) -> Self {
        Self { port, asks }
    }
}
impl Ports for Tcp {
    fn names(&mut self) -> Result<Names, String> {
        Ok(Names::default())
    }
    fn open(&mut self, pair: &Pair) -> Result<Box<dyn Port>, String> {
        let to = address(&pair.output, self.port)?;
        let fail = |e: std::io::Error| format!("{to}: {e}");
        let stream = TcpStream::connect_timeout(&to, PATIENCE).map_err(fail)?;
        stream.set_nodelay(true).map_err(fail)?;
        stream.set_nonblocking(true).map_err(fail)?;
        Ok(Box::new(Open {
            stream,
            waiting: vec![],
            since: None,
            asks: self.asks,
            asked: None,
            parser: Parser::default(),
            chosen: [None; 2],
        }))
    }
}

struct Open {
    stream: TcpStream,
    waiting: Vec<u8>,
    /// When that began to wait.
    since: Option<Instant>,
    asks: Option<Question>,
    /// When the oldest question without an answer was sent.
    asked: Option<Instant>,
    parser: Parser,
    /// The number that the device last chose on MIDI channel 1.
    chosen: [Option<u8>; 2],
}
impl Open {
    /// Looks for an answer, in however many parts it comes.
    fn hear(&mut self, bytes: &[u8]) {
        let (chosen, asked) = (&mut self.chosen, &mut self.asked);
        for byte in bytes {
            self.parser.feed(*byte, &mut |message| match message {
                Message::Short(0xb0, 99, high) => chosen[0] = Some(high),
                Message::Short(0xb0, 98, low) => chosen[1] = Some(low),
                Message::Short(0xb0, 6 | 38, _) if *chosen == MUTE.map(Some) => *asked = None,
                _ => {}
            });
        }
    }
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
        self.since = match self.waiting.is_empty() {
            true => None,
            false => Some(self.since.unwrap_or_else(Instant::now)),
        };
        match self.since.is_some_and(|at| at.elapsed() >= STALE) {
            true => Err("the device is too slow".into()),
            false => Ok(()),
        }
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
                    self.hear(&part[..n]);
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
        let Some(Question::AllenHeath) = self.asks else {
            return Ok(());
        };
        if self.asked.is_some_and(|at| at.elapsed() >= ANSWER) {
            return Err("the mixer does not answer. Is its MIDI channel 1?".into());
        }
        // A cable that was pulled ends no connection by itself.
        self.asked = self.asked.or_else(|| Some(Instant::now()));
        self.write(&ASK)
    }
}
