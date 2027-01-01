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
    // Also as the number of an IPv6 address alone, which may name an interface.
    let forms = [
        text.into(),
        format!("{text}:{port}"),
        format!("[{text}]:{port}"),
    ];
    let to = forms.iter().find_map(|f| f.parse::<SocketAddr>().ok());
    let to = to.ok_or_else(|| format!("{text:?} is not an address such as 192.168.1.60"))?;
    // One of IPv4 in the clothes of IPv6 is the same device.
    let to = match to.ip().to_canonical() {
        ip @ IpAddr::V4(_) => SocketAddr::new(ip, to.port()),
        IpAddr::V6(_) => to,
    };
    let ip = to.ip();
    let all = ip == IpAddr::from([255; 4]);
    if ip.is_unspecified() || ip.is_multicast() || all || to.port() == 0 {
        return Err(format!("{to} is not one device"));
    }
    Ok(to)
}
/// Calls devices on the network. In a [`Pair`] both names are the address of the device,
/// which may come with a port. Nobody can call in, and no other address is ever called.
pub struct Tcp {
    port: u16,
    asks: Question,
}
impl Tcp {
    /// For devices that listen on this port and answer this question. Use it only once the
    /// user has named one.
    pub fn new(port: u16, asks: Question) -> Self {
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
            asks: self.asks,
            asked: None,
            parser: Parser::default(),
            chosen: [None; 2],
        }))
    }
}

struct Open {
    stream: TcpStream,
    asks: Question,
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
}
impl Port for Open {
    fn read(&mut self, into: &mut Vec<u8>) -> Result<(), String> {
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
        // What would have to wait here would move faders late. So the connection is given
        // up, and the next one begins with how things stand.
        let mut rest = bytes;
        while !rest.is_empty() {
            match self.stream.write(rest) {
                Ok(0) => return Err("the device takes nothing any more".into()),
                Ok(n) => rest = &rest[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    return Err("the device is behind".into());
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
    fn check(&mut self) -> Result<(), String> {
        if self.asked.is_some_and(|at| at.elapsed() >= ANSWER) {
            return Err("the mixer does not answer. Is its MIDI channel 1?".into());
        }
        // A cable that was pulled ends no connection by itself.
        self.asked = self.asked.or_else(|| Some(Instant::now()));
        match self.asks {
            Question::AllenHeath => self.write(&ASK),
        }
    }
}
