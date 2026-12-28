//! OSC for tablets and network mixers. The format follows the OSC 1.0
//! specification. Addresses come from the profile.
use crate::{
    Button, Pot, Profile, StripKey,
    codec::{Codec, Face, Holds, Input, Io, MASTER, Sent, Slot},
    generic::click,
    udp::LARGEST,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

const DEEPEST: usize = 4;
const MOST_MESSAGES: usize = 256;
const KEEP: Duration = Duration::from_secs(8);
/// A device asked every eight seconds has gone when it is silent this long.
const LOST_AFTER: Duration = Duration::from_secs(30);
/// A tablet that speaks again after this long may have lost its picture.
const QUIET: Duration = Duration::from_secs(10);
/// UDP loses packets, so a press ends by itself unless it is repeated. A
/// finger that moves its fader again takes hold of it again.
const LEASE: Duration = Duration::from_secs(10);

#[derive(Clone, PartialEq, Debug)]
enum Arg {
    Int(i32),
    Float(f32),
    Text(String),
    Bool(bool),
    /// Something no control sends.
    Other,
}
impl Arg {
    fn number(&self) -> Option<f32> {
        match *self {
            Self::Int(n) => Some(n as f32),
            Self::Float(n) => Some(n).filter(|n| n.is_finite()),
            Self::Bool(on) => Some(on.into()),
            Self::Text(_) | Self::Other => None,
        }
    }
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    fn word(&mut self) -> Option<[u8; 4]> {
        self.take(4)?.try_into().ok()
    }
    /// Ends with one to four zeros, so that its length is a multiple of four.
    fn text(&mut self) -> Option<&'a str> {
        let end = self.0.iter().position(|b| *b == 0)?;
        let padded = self.take((end / 4 + 1) * 4)?;
        if padded[end..].iter().any(|b| *b != 0) {
            return None;
        }
        std::str::from_utf8(&padded[..end]).ok()
    }
}

type Messages = Vec<(String, Vec<Arg>)>;
/// Reads a message or a bundle. A damaged packet gives nothing at all.
fn decode(packet: &[u8]) -> Option<Messages> {
    let mut out = vec![];
    read(packet, 0, &mut out)?;
    Some(out)
}
fn read(packet: &[u8], depth: usize, out: &mut Messages) -> Option<()> {
    let mut r = Reader(packet);
    let address = r.text()?;
    if address == "#bundle" {
        if depth == DEEPEST {
            return None;
        }
        // Controls act at once, whatever the time tag says.
        r.take(8)?;
        while !r.0.is_empty() {
            let size = u32::from_be_bytes(r.word()?) as usize;
            read(r.take(size)?, depth + 1, out)?;
        }
        return Some(());
    }
    if !address.starts_with('/') || out.len() == MOST_MESSAGES {
        return None;
    }
    let mut args = vec![];
    if r.0.is_empty() {
        // An old sender without arguments, or a packet that was cut.
        args.push(Arg::Other);
    } else {
        for tag in r.text()?.strip_prefix(',')?.bytes() {
            match tag {
                b'i' => args.push(Arg::Int(i32::from_be_bytes(r.word()?))),
                b'f' => args.push(Arg::Float(f32::from_be_bytes(r.word()?))),
                b's' | b'S' => args.push(Arg::Text(r.text()?.into())),
                b'T' => args.push(Arg::Bool(true)),
                b'F' => args.push(Arg::Bool(false)),
                b'd' => {
                    let wide = f64::from_be_bytes(r.take(8)?.try_into().ok()?);
                    args.push(Arg::Float(wide as f32));
                }
                b'h' => {
                    let wide = i64::from_be_bytes(r.take(8)?.try_into().ok()?);
                    args.push(Arg::Float(wide as f32));
                }
                b't' => {
                    r.take(8)?;
                    args.push(Arg::Other);
                }
                b'b' => {
                    let size = u32::from_be_bytes(r.word()?) as usize;
                    r.take(size.checked_next_multiple_of(4)?)?;
                    args.push(Arg::Other);
                }
                b'N' | b'I' => args.push(Arg::Other),
                _ => return None,
            }
        }
    }
    if !r.0.is_empty() {
        return None;
    }
    out.push((address.into(), args));
    Some(())
}

/// A message behind its length.
fn encode(address: &str, args: &[Arg]) -> Vec<u8> {
    fn text(out: &mut Vec<u8>, text: &str) {
        out.extend(text.bytes().filter(|b| *b != 0));
        out.push(0);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    // The length takes four bytes, so the padding still comes out right.
    let mut out = vec![0; 4];
    text(&mut out, address);
    let tag = |arg: &Arg| match arg {
        Arg::Int(_) => 'i',
        Arg::Float(_) => 'f',
        Arg::Text(_) => 's',
        Arg::Bool(true) => 'T',
        Arg::Bool(false) => 'F',
        Arg::Other => 'N',
    };
    let tags: String = args.iter().map(tag).collect();
    text(&mut out, &format!(",{tags}"));
    for arg in args {
        match arg {
            Arg::Int(n) => out.extend(n.to_be_bytes()),
            Arg::Float(n) => out.extend(n.to_be_bytes()),
            Arg::Text(t) => text(&mut out, t),
            Arg::Bool(_) | Arg::Other => {}
        }
    }
    let size = (out.len() - 4) as u32;
    out[..4].copy_from_slice(&size.to_be_bytes());
    out
}

/// The addresses of a device. In a strip's address `{n}` is its number from 1
/// and `{nn}` the same in two digits. Leave out what the device lacks.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Map {
    /// Send faders, lights and text to the device. Leave it off for a mixer
    /// until the user agrees, because writing changes its sound.
    pub write: bool,
    /// Solo and mute carry a state, as on mixers, instead of a press.
    pub states: bool,
    /// The mute address is on while the channel can be heard.
    pub mute_inverted: bool,
    /// Added to the address of a button for its light, so that a device that
    /// repeats what it hears presses nothing. Without it lights stay dark.
    /// Mixer states use their own address.
    pub lights: String,
    pub fader: String,
    pub touch: String,
    pub pan: String,
    /// A knob without ends, in clicks.
    pub turn: String,
    pub select: String,
    pub solo: String,
    pub mute: String,
    pub arm: String,
    pub name: String,
    pub value: String,
    /// Two peaks in dBFS.
    pub meter: String,
    pub master: String,
    pub jog: String,
    pub counter: String,
    /// Two addresses, one for each line of the message.
    pub message: Vec<String>,
    /// Lets the device ask for everything again.
    pub refresh: String,
    /// Sent when connecting and every eight seconds. One of them has to be
    /// answered, or the device counts as gone.
    pub keepalive: Vec<String>,
    pub buttons: BTreeMap<String, Button>,
}
impl Map {
    fn strips(&self) -> [(&str, Act); 8] {
        [
            (&self.fader, Act::Fader),
            (&self.touch, Act::Touch),
            (&self.pan, Act::Pan),
            (&self.turn, Act::Turn),
            (&self.select, Act::Key(StripKey::Select)),
            (&self.solo, Act::Key(StripKey::Solo)),
            (&self.mute, Act::Key(StripKey::Mute)),
            (&self.arm, Act::Key(StripKey::Arm)),
        ]
    }
}

fn expand(address: &str, strip: usize) -> String {
    let n = strip + 1;
    address
        .replace("{nn}", &format!("{n:02}"))
        .replace("{n}", &n.to_string())
}

#[derive(Clone, Copy)]
enum Act {
    Fader,
    Touch,
    Pan,
    Turn,
    Key(StripKey),
    Button(Button),
    Jog,
    Refresh,
}

/// What an address does, to which strip, and its own number.
type Actions = HashMap<String, (Act, usize, usize)>;
fn actions(map: &Map, strips: usize) -> Result<Actions, String> {
    let mut all = vec![];
    for (address, act) in map.strips() {
        all.extend((0..strips).map(|i| (expand(address, i), act, i)));
    }
    let button = |(a, b): (&String, &Button)| (a.clone(), Act::Button(*b), 0);
    all.extend(map.buttons.iter().map(button));
    all.push((map.master.clone(), Act::Fader, MASTER));
    all.push((map.jog.clone(), Act::Jog, 0));
    all.push((map.refresh.clone(), Act::Refresh, 0));
    let mut actions = Actions::new();
    for (address, act, strip) in all {
        if address.is_empty() {
            continue;
        }
        if !address.starts_with('/') {
            return Err(format!("the OSC address {address} does not start with /"));
        }
        if actions.contains_key(&address) {
            // Also what a strip's address without a number leads to.
            return Err(format!("the OSC address {address} is used twice"));
        }
        let source = actions.len();
        actions.insert(address, (act, strip, source));
    }
    Ok(actions)
}
pub(crate) fn check(map: &Map, strips: usize) -> Result<(), String> {
    let shown = [&map.name, &map.value, &map.meter, &map.counter];
    let shown = shown.into_iter().chain(&map.message).chain(&map.keepalive);
    if let Some(bad) = shown
        .into_iter()
        .find(|a| !a.is_empty() && !a.starts_with('/'))
    {
        return Err(format!("the OSC address {bad} does not start with /"));
    }
    if map.buttons.len() > 256 || map.keepalive.len() > 8 || map.message.len() > 2 {
        return Err("too many OSC addresses".into());
    }
    let single = [
        &map.lights,
        &map.master,
        &map.jog,
        &map.refresh,
        &map.counter,
    ];
    let single = single.into_iter().chain(&map.message).chain(&map.keepalive);
    if let Some(bad) = single.chain(map.buttons.keys()).find(|a| a.contains('{')) {
        return Err(format!("the OSC address {bad} belongs to no strip"));
    }
    let every = map.strips().map(|(a, _)| a).into_iter();
    let every = every.chain([&*map.name, &map.value, &map.meter, &map.lights]);
    let every = every.chain([&*map.master, &map.jog, &map.refresh, &map.counter]);
    let every = every.chain(map.message.iter().chain(&map.keepalive).map(|a| &**a));
    let mut every = every.chain(map.buttons.keys().map(|a| &**a));
    if let Some(bad) = every.find(|a| !a.bytes().all(|b| b.is_ascii_graphic())) {
        return Err(format!(
            "the OSC address {bad:?} has a character it cannot have"
        ));
    }
    let actions = actions(map, strips)?;
    if !map.lights.is_empty() {
        let keys = map.strips().into_iter();
        let keys = keys.filter(|(a, act)| matches!(act, Act::Key(_)) && !a.is_empty());
        let mut all: Vec<_> = map.buttons.keys().cloned().collect();
        for (address, _) in keys.filter(|_| !map.states) {
            all.extend((0..strips).map(|i| expand(address, i)));
        }
        let light = |address: &String| format!("{address}{}", map.lights);
        if let Some(bad) = all.iter().map(light).find(|a| actions.contains_key(a)) {
            return Err(format!("the OSC address {bad} is a light and a control"));
        }
    }
    Ok(())
}

pub(crate) struct Osc {
    map: Map,
    actions: Actions,
    strips: usize,
    /// Bytes of a packet that has not arrived in full.
    part: Vec<u8>,
    open: bool,
    up: bool,
    asked: Option<Duration>,
    heard: Duration,
    /// What the mixer last said. Its first word on a strip is not a change.
    states: HashMap<(usize, StripKey), bool>,
    holds: Holds,
}

impl Osc {
    /// Takes a checked profile.
    pub fn new(profile: &Profile) -> Self {
        let map = profile.osc.clone().unwrap_or_default();
        let strips = profile.width();
        Self {
            actions: actions(&map, strips).unwrap_or_default(),
            map,
            strips,
            part: vec![],
            open: false,
            up: false,
            asked: None,
            heard: Duration::ZERO,
            states: HashMap::new(),
            holds: Holds::default(),
        }
    }
    fn packet(&mut self, packet: &[u8], now: Duration, io: &mut Io) {
        let Some(messages) = decode(packet) else {
            return;
        };
        let quiet = now.saturating_sub(self.heard) >= QUIET;
        self.heard = now;
        if !std::mem::replace(&mut self.up, true) {
            io.inputs.push(Input::Up);
            if self.map.states {
                // An address without a value asks for it.
                for address in [&self.map.solo, &self.map.mute] {
                    for i in (0..self.strips).filter(|_| !address.is_empty()) {
                        io.bytes.extend(encode(&expand(address, i), &[]));
                    }
                }
            }
        } else if quiet && self.map.keepalive.is_empty() {
            io.inputs.push(Input::Assumed);
        }
        for (address, args) in messages {
            // A control has one value. More of them mean something else.
            if args.len() < 2 {
                self.act(&address, args.first(), now, io);
            }
        }
    }
    fn act(&mut self, address: &str, arg: Option<&Arg>, now: Duration, io: &mut Io) {
        let Some(&(act, strip, source)) = self.actions.get(address) else {
            return;
        };
        let value = arg.and_then(Arg::number);
        if arg.is_some() && value.is_none() {
            return;
        }
        // Without a value a button is a whole click and the rest is nothing.
        let down = value.is_none_or(|v| v > 0.);
        let at = value.map(|v| v.clamp(0., 1.));
        let ticks = value.map(|v| v.clamp(-127., 127.).round() as i32);
        let input = match act {
            Act::Fader => {
                // A move proves that the finger is still there.
                self.holds.renew(Input::Touch(strip, false), now);
                at.map(|at| Input::Fader(strip, at))
            }
            Act::Pan => at.map(|at| Input::Knob(strip, at)),
            Act::Touch => {
                let end = Input::Touch(strip, false);
                let new = value.is_some() && self.holds.set(source, end, down, now);
                new.then_some(Input::Touch(strip, down))
            }
            Act::Turn => ticks.map(|n| Input::Pot(strip, n)),
            Act::Jog => ticks.map(Input::Jog),
            Act::Refresh => down.then_some(Input::Assumed),
            Act::Key(key) if self.map.states => value.and_then(|_| {
                let on = down != (key == StripKey::Mute && self.map.mute_inverted);
                let old = self.states.insert((strip, key), on);
                old.is_some_and(|old| old != on)
                    .then_some(Input::Set(strip, key, on))
            }),
            Act::Key(key) => down.then_some(Input::Strip(strip, key)),
            Act::Button(button) if value.is_none() => {
                click(&self.holds, button, io);
                None
            }
            Act::Button(button) => {
                let end = Input::Button(button, false);
                let new = self.holds.set(source, end, down, now);
                new.then_some(Input::Button(button, down))
            }
        };
        io.inputs.extend(input);
    }
}

impl Codec for Osc {
    fn open(&mut self, now: Duration, io: &mut Io) {
        self.close();
        self.open = true;
        self.tick(now, io);
    }
    fn close(&mut self) {
        self.part.clear();
        self.states.clear();
        self.holds.clear();
        (self.open, self.up, self.asked) = (false, false, None);
    }
    fn receive(&mut self, bytes: &[u8], now: Duration, io: &mut Io) {
        let mut part = std::mem::take(&mut self.part);
        part.extend(bytes);
        let mut rest = &part[..];
        while let Some((size, tail)) = rest.split_first_chunk() {
            let size = u32::from_be_bytes(*size) as usize;
            if size > LARGEST {
                // The framing is lost, and with it everything that follows.
                return;
            }
            let Some((packet, tail)) = tail.split_at_checked(size) else {
                break;
            };
            self.packet(packet, now, io);
            rest = tail;
        }
        self.part = rest.to_vec();
    }
    fn tick(&mut self, now: Duration, io: &mut Io) {
        // A lost packet or a closed tablet must not leave anything down.
        io.inputs.extend(self.holds.expire(LEASE, now));
        if !self.open || self.map.keepalive.is_empty() {
            return;
        }
        if self.up && now.saturating_sub(self.heard) >= LOST_AFTER {
            self.up = false;
            self.states.clear();
            self.holds.clear();
            io.inputs.push(Input::Down);
        }
        if self.asked.is_none_or(|at| now.saturating_sub(at) >= KEEP) {
            self.asked = Some(now);
            for address in &self.map.keepalive {
                io.bytes.extend(encode(address, &[]));
            }
        }
    }
    fn ready(&self) -> bool {
        self.up && self.map.write
    }
    fn feels(&self, fader: usize) -> bool {
        // There is no touch address for the master.
        fader != MASTER && !self.map.touch.is_empty()
    }
    fn drives(&self, slot: Slot) -> bool {
        let address = match slot {
            Slot::Fader(MASTER) => &self.map.master,
            Slot::Fader(_) => &self.map.fader,
            _ => &self.map.pan,
        };
        self.map.write && !address.is_empty()
    }
    fn repeats(&self, _: Slot, at: f32) -> (f32, f32) {
        (at, 0.001)
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        // A console channel without a track belongs to somebody else. Send it
        // everything again once it has one.
        let skip = |i: usize| self.map.states && !face.strips[i].used;
        for i in (0..face.strips.len()).filter(|i| skip(*i)) {
            use StripKey::*;
            let keys = [Select, Solo, Mute, Arm].map(|key| Slot::Key(i, key));
            let rest = [
                Slot::Fader,
                Slot::Ring,
                Slot::Name,
                Slot::Value,
                Slot::Meter,
            ];
            for slot in keys.into_iter().chain(rest.map(|slot| slot(i))) {
                sent.forget(slot);
            }
        }
        let mut put = |slot, address: &str, strip: usize, args: &[Arg]| {
            if !address.is_empty() {
                sent.put(slot, &encode(&expand(address, strip), args), now, out);
            }
        };
        let map = &self.map;
        let flag = |on: bool| Arg::Float(on.into());
        let light = |address: &str| match (address, &*map.lights) {
            ("", _) | (_, "") => String::new(),
            (address, lights) => format!("{address}{lights}"),
        };
        for (i, strip) in face.strips.iter().enumerate() {
            if map.states && !strip.used {
                continue;
            }
            if let Some(at) = strip.fader {
                put(Slot::Fader(i), &map.fader, i, &[Arg::Float(at)]);
            }
            if let (Pot::Pan(at), false) = (strip.pot, strip.turning) {
                put(Slot::Ring(i), &map.pan, i, &[Arg::Float((at + 1.) / 2.)]);
            }
            let keys = [
                (StripKey::Select, &map.select, strip.select),
                (StripKey::Solo, &map.solo, strip.solo),
                (StripKey::Mute, &map.mute, strip.mute),
                (StripKey::Arm, &map.arm, strip.arm),
            ];
            for (key, address, on) in keys {
                if map.states {
                    let sent = on != (key == StripKey::Mute && map.mute_inverted);
                    put(Slot::Key(i, key), address, i, &[Arg::Int(sent.into())]);
                    self.states.insert((i, key), on);
                } else {
                    put(Slot::Key(i, key), &light(address), i, &[flag(on)]);
                }
            }
            put(
                Slot::Name(i),
                &map.name,
                i,
                &[Arg::Text(strip.name.clone())],
            );
            put(
                Slot::Value(i),
                &map.value,
                i,
                &[Arg::Text(strip.value.clone())],
            );
            // Whole decibels, so a steady sound does not flood the network.
            let db = |peak: f32| Arg::Float(peak.clamp(-120., 40.).round());
            put(Slot::Meter(i), &map.meter, i, &strip.peak.map(db));
        }
        if let Some(at) = face.master {
            put(Slot::Fader(MASTER), &map.master, 0, &[Arg::Float(at)]);
        }
        for (i, (address, button)) in map.buttons.iter().enumerate() {
            let lit = (face.lit)(*button);
            put(Slot::Control(i), &light(address), 0, &[flag(lit)]);
        }
        put(
            Slot::Counter,
            &map.counter,
            0,
            &[Arg::Text(face.counter.text())],
        );
        for (i, (address, line)) in map.message.iter().zip(face.message).enumerate() {
            put(Slot::Message(i), address, 0, &[Arg::Text(line.clone())]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_specification_examples_match_byte_by_byte() {
        // Both are printed in the OSC 1.0 examples.
        let one = b"/oscillator/4/frequency\0,f\0\0\x43\xdc\0\0";
        let address = "/oscillator/4/frequency";
        assert_eq!(encode(address, &[Arg::Float(440.)])[4..], one[..]);
        assert_eq!(
            decode(one).unwrap(),
            [(address.into(), vec![Arg::Float(440.)])]
        );
        let two = b"/foo\0\0\0\0,iisff\0\0\0\0\x03\xe8\xff\xff\xff\xffhello\0\0\0\x3f\x9d\xf3\xb6\x40\xb5\xb2\x2d";
        let args = [
            Arg::Int(1000),
            Arg::Int(-1),
            Arg::Text("hello".into()),
            Arg::Float(1.234),
            Arg::Float(5.678),
        ];
        assert_eq!(encode("/foo", &args)[4..], two[..]);
        assert_eq!(decode(two).unwrap(), [("/foo".into(), args.to_vec())]);
    }
    #[test]
    fn damaged_packets_give_nothing() {
        let good = b"/foo\0\0\0\0,iisff\0\0\0\0\x03\xe8\xff\xff\xff\xffhello\0\0\0\x3f\x9d\xf3\xb6\x40\xb5\xb2\x2d";
        for cut in (0..good.len()).filter(|n| *n != 8) {
            assert_eq!(decode(&good[..cut]), None, "{cut}");
        }
        for bad in [
            &b"foo\0"[..],
            b"/a\0\0,q\0\0",
            b"/a\0\0i\0\0\0\0\0\0\x01",
            b"/\xff\0\0",
            b"/a\0\0,b\0\0\xff\xff\xff\xff",
            b"#bundle\0\0\0\0\0\0\0\0\x01\xff\xff\xff\xff",
        ] {
            assert_eq!(decode(bad), None, "{bad:x?}");
        }
        // One bad message spoils its bundle, and bundles do not nest for ever.
        let wrap = |inner: &[u8]| {
            let mut out = b"#bundle\0\0\0\0\0\0\0\0\x01".to_vec();
            out.extend((inner.len() as u32).to_be_bytes());
            out.extend(inner);
            out
        };
        let mut nested = b"/a\0\0,T\0\0".to_vec();
        for _ in 0..DEEPEST {
            nested = wrap(&nested);
            assert_eq!(
                decode(&nested).unwrap(),
                [("/a".into(), vec![Arg::Bool(true)])]
            );
        }
        assert_eq!(decode(&wrap(&nested)), None);
        let mut both = wrap(b"/a\0\0,T\0\0");
        both.extend(*b"\0\0\0\x04bad\0");
        assert_eq!(decode(&both), None);
    }
}
