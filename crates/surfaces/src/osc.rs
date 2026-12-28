//! OSC over UDP for tablets and network mixers.
//!
//! Addresses come from an editable [`Map`]. `{n}` is a strip number from 1 and `{nn}`
//! the same with two digits. Source for the format: OSC 1.0 specification. Source for
//! the X32 map: Patrick-Gilles Maillot, Unofficial X32/M32 OSC Remote Protocol.
use crate::{
    Button, Codec, Input, Key, Layout, Light, Output, Result,
    midi::{Every, unit},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, time::Duration};

const SCHEMA: u32 = 1;
const MAX_DEPTH: usize = 4;
const MAX_MESSAGES: usize = 256;
/// A silent device that speaks again may have lost its display.
const QUIET: Duration = Duration::from_secs(10);
const LOST: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Int(i32),
    Float(f32),
    Text(String),
    Bool(bool),
}

impl Arg {
    fn number(&self) -> Option<f32> {
        match *self {
            Self::Int(v) => Some(v as f32),
            Self::Float(v) if v.is_finite() => Some(v),
            Self::Bool(v) => Some(v.into()),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub address: String,
    pub args: Vec<Arg>,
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

    /// Ends with one to four zeros on a four-byte boundary.
    fn text(&mut self) -> Option<&'a str> {
        let len = self.0.iter().position(|&b| b == 0)?;
        let padded = self.take((len / 4 + 1) * 4)?;
        std::str::from_utf8(&padded[..len]).ok()
    }
}

/// Reads a message or bundle. A malformed packet yields None, never a part of itself.
pub fn decode(packet: &[u8]) -> Option<Vec<Message>> {
    fn read(packet: &[u8], depth: usize, out: &mut Vec<Message>) -> Option<()> {
        let mut r = Reader(packet);
        let address = r.text()?;
        if address == "#bundle" {
            if depth == MAX_DEPTH {
                return None;
            }
            // Time tags are ignored. Controls act at once.
            r.take(8)?;
            while !r.0.is_empty() {
                let size = u32::from_be_bytes(r.word()?);
                read(r.take(size.try_into().ok()?)?, depth + 1, out)?;
            }
            return Some(());
        }
        if !address.starts_with('/') || out.len() == MAX_MESSAGES {
            return None;
        }
        let mut args = Vec::new();
        if !r.0.is_empty() {
            for tag in r.text()?.strip_prefix(',')?.bytes() {
                match tag {
                    b'i' => args.push(Arg::Int(i32::from_be_bytes(r.word()?))),
                    b'f' => args.push(Arg::Float(f32::from_be_bytes(r.word()?))),
                    b's' | b'S' => args.push(Arg::Text(r.text()?.into())),
                    b'T' => args.push(Arg::Bool(true)),
                    b'F' => args.push(Arg::Bool(false)),
                    b'd' => args.push(Arg::Float(
                        f64::from_be_bytes(r.take(8)?.try_into().ok()?) as f32,
                    )),
                    b'h' | b't' => drop(r.take(8)?),
                    b'b' => {
                        let size = u32::from_be_bytes(r.word()?) as usize;
                        r.take(size.checked_next_multiple_of(4)?)?;
                    }
                    b'N' | b'I' => {}
                    _ => return None,
                }
            }
        }
        out.push(Message {
            address: address.into(),
            args,
        });
        Some(())
    }
    let mut out = Vec::new();
    read(packet, 0, &mut out)?;
    Some(out)
}

pub fn encode(address: &str, args: &[Arg]) -> Vec<u8> {
    fn text(out: &mut Vec<u8>, s: &str) {
        out.extend(s.bytes().filter(|&b| b != 0));
        out.push(0);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    let mut out = Vec::new();
    text(&mut out, address);
    let tags: String = args
        .iter()
        .map(|a| match a {
            Arg::Int(_) => 'i',
            Arg::Float(_) => 'f',
            Arg::Text(_) => 's',
            Arg::Bool(true) => 'T',
            Arg::Bool(false) => 'F',
        })
        .collect();
    text(&mut out, &format!(",{tags}"));
    for arg in args {
        match arg {
            Arg::Int(v) => out.extend(v.to_be_bytes()),
            Arg::Float(v) => out.extend(v.to_be_bytes()),
            Arg::Text(v) => text(&mut out, v),
            Arg::Bool(_) => {}
        }
    }
    out
}

/// Empty addresses are unused.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Map {
    pub schema: u32,
    pub name: String,
    pub strips: u8,
    /// Send positions, lamps and text. Leave off for a mixer until the user agrees,
    /// because writing changes its sound.
    pub write: bool,
    pub fader: String,
    pub touch: String,
    pub pan: String,
    /// Relative turns, in steps.
    pub encoder: String,
    pub select: String,
    pub solo: String,
    pub mute: String,
    /// Solo and mute messages carry a state, as mixers do, instead of a press.
    pub states: bool,
    /// The mute address is on while the channel sounds.
    pub mute_inverted: bool,
    pub arm: String,
    pub track_name: String,
    pub value: String,
    pub meter: String,
    pub master: String,
    pub jog: String,
    pub timecode: String,
    pub message: String,
    /// Asks for everything again.
    pub refresh: String,
    pub buttons: Vec<(String, Button)>,
    /// Sent without arguments on connecting and every eight seconds.
    pub keepalive: Vec<String>,
}

impl Map {
    /// Layout for TouchOSC, Open Stage Control and similar.
    pub fn tablet(strips: u8) -> Self {
        let strip = |s: &str| format!("/strip/{{n}}/{s}");
        let buttons = [
            ("play", Button::Play),
            ("stop", Button::Stop),
            ("record", Button::Record),
            ("rewind", Button::Rewind),
            ("forward", Button::Forward),
            ("start", Button::Start),
            ("end", Button::End),
            ("loop", Button::Loop),
            ("punch", Button::Punch),
            ("click", Button::Click),
            ("bank_left", Button::BankLeft),
            ("bank_right", Button::BankRight),
            ("channel_left", Button::ChannelLeft),
            ("channel_right", Button::ChannelRight),
            ("undo", Button::Undo),
            ("save", Button::Save),
        ];
        Self {
            schema: SCHEMA,
            name: "Tablet".into(),
            strips,
            write: true,
            fader: strip("fader"),
            touch: strip("touch"),
            pan: strip("pan"),
            encoder: strip("turn"),
            select: strip("select"),
            solo: strip("solo"),
            mute: strip("mute"),
            arm: strip("arm"),
            track_name: strip("name"),
            value: strip("value"),
            meter: strip("meter"),
            master: "/master/fader".into(),
            jog: "/jog".into(),
            timecode: "/timecode".into(),
            message: "/message".into(),
            refresh: "/refresh".into(),
            buttons: buttons.map(|(a, b)| (format!("/button/{a}"), b)).into(),
            ..Self::default()
        }
    }

    /// Behringer X32 and Midas M32, UDP port 10023. Reads only, until `write` is set.
    pub fn x32() -> Self {
        Self {
            schema: SCHEMA,
            name: "Behringer X32 / Midas M32".into(),
            strips: 32,
            fader: "/ch/{nn}/mix/fader".into(),
            pan: "/ch/{nn}/mix/pan".into(),
            solo: "/-stat/solosw/{nn}".into(),
            mute: "/ch/{nn}/mix/on".into(),
            states: true,
            mute_inverted: true,
            track_name: "/ch/{nn}/config/name".into(),
            master: "/main/st/mix/fader".into(),
            // /info always answers. /xremote lasts ten seconds and answers nothing.
            keepalive: vec!["/xremote".into(), "/info".into()],
            ..Self::default()
        }
    }

    pub fn from_json(text: &str) -> Result<Self> {
        if text.len() > 1024 * 1024 {
            return Err("OSC map too large".into());
        }
        let map: Self = serde_json::from_str(text)?;
        map.validate()?;
        Ok(map)
    }

    pub fn to_json(&self) -> Result<String> {
        self.validate()?;
        Ok(serde_json::to_string_pretty(self)?)
    }

    fn strip_addresses(&self) -> [(&String, Act); 8] {
        [
            (&self.fader, Act::Fader),
            (&self.touch, Act::Touch),
            (&self.pan, Act::Pan),
            (&self.encoder, Act::Encoder),
            (&self.select, Act::Key(Key::Select)),
            (&self.solo, Act::Key(Key::Solo)),
            (&self.mute, Act::Key(Key::Mute)),
            (&self.arm, Act::Key(Key::Arm)),
        ]
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA {
            return Err(format!("unsupported OSC map schema {}", self.schema).into());
        }
        if !(1..=64).contains(&self.strips) || self.buttons.len() > 256 || self.keepalive.len() > 8
        {
            return Err("an OSC map needs 1 to 64 strips and at most 256 buttons".into());
        }
        let shown = [&self.track_name, &self.value, &self.meter];
        for a in self.strip_addresses().map(|a| a.0).into_iter().chain(shown) {
            if !a.is_empty() && !(a.starts_with('/') && (a.contains("{n}") || a.contains("{nn}"))) {
                return Err(format!("OSC strip address {a} needs {{n}} or {{nn}}").into());
            }
        }
        Ok(())
    }
}

fn expand(address: &str, strip: u8) -> String {
    let n = u16::from(strip) + 1;
    address
        .replace("{nn}", &format!("{n:02}"))
        .replace("{n}", &n.to_string())
}

#[derive(Clone, Copy)]
enum Act {
    Fader,
    Touch,
    Pan,
    Encoder,
    Key(Key),
    Button(Button),
    Jog,
    Refresh,
}

pub struct Osc {
    map: Map,
    actions: HashMap<String, (Act, u8)>,
    heard: Option<Duration>,
    online: bool,
    keep: Every,
    /// Last mixer states. The first report is a baseline, never a change.
    states: HashMap<(u8, Key), bool>,
}

impl Osc {
    pub fn new(map: Map) -> Result<Self> {
        map.validate()?;
        let mut actions = HashMap::new();
        let mut add = |address: String, act, strip| {
            if address.is_empty() {
                return Ok(());
            }
            match actions.insert(address.clone(), (act, strip)) {
                None => Ok(()),
                Some(_) => Err(format!("OSC address {address} is used twice")),
            }
        };
        for strip in 0..map.strips {
            for (address, act) in map.strip_addresses() {
                add(expand(address, strip), act, strip)?;
            }
        }
        for (address, button) in &map.buttons {
            add(address.clone(), Act::Button(*button), 0)?;
        }
        add(map.master.clone(), Act::Fader, map.strips)?;
        add(map.jog.clone(), Act::Jog, 0)?;
        add(map.refresh.clone(), Act::Refresh, 0)?;
        Ok(Self {
            map,
            actions,
            heard: None,
            online: false,
            keep: Every::default(),
            states: HashMap::new(),
        })
    }

    fn act(&mut self, m: &Message, input: &mut Vec<Input>) {
        let Some(&(act, strip)) = self.actions.get(&m.address) else {
            return;
        };
        let value = match m.args.first() {
            None => None,
            Some(arg) => match arg.number() {
                Some(v) => Some(v),
                None => return,
            },
        };
        let on = value.is_none_or(|v| v > 0.);
        let turns = value.map(|v| v.clamp(-127., 127.).round() as i32);
        // A button sent without a value is a whole click.
        let click = value.is_none();
        match act {
            Act::Fader => input.extend(value.map(|v| Input::Fader {
                strip,
                value: unit(v),
            })),
            Act::Pan => input.extend(value.map(|v| Input::Knob {
                strip,
                value: unit(v),
            })),
            Act::Encoder => input.extend(turns.map(|delta| Input::Encoder { strip, delta })),
            Act::Jog => input.extend(turns.map(|delta| Input::Jog { delta })),
            Act::Touch => input.extend(value.map(|_| Input::Touch { strip, on })),
            Act::Refresh => input.push(Input::Online),
            Act::Key(key) if self.map.states => {
                if value.is_some() {
                    let on = on != (key == Key::Mute && self.map.mute_inverted);
                    if self
                        .states
                        .insert((strip, key), on)
                        .is_some_and(|old| old != on)
                    {
                        input.push(Input::Set { strip, key, on });
                    }
                }
            }
            Act::Key(key) => {
                input.push(Input::Key { strip, key, on });
                if click {
                    input.push(Input::Key {
                        strip,
                        key,
                        on: false,
                    });
                }
            }
            Act::Button(button) => {
                input.push(Input::Button { button, on });
                if click {
                    input.push(Input::Button { button, on: false });
                }
            }
        }
    }
}

impl Codec for Osc {
    fn layout(&self) -> Layout {
        Layout {
            strips: self.map.strips,
            master: !self.map.master.is_empty(),
            motor: self.map.write,
            touch: !self.map.touch.is_empty(),
            ..Layout::default()
        }
    }

    fn connect(&mut self, _now: Duration, input: &mut Vec<Input>, _out: &mut Vec<Vec<u8>>) {
        self.heard = None;
        self.keep = Every::default();
        self.states.clear();
        self.online = self.map.keepalive.is_empty();
        if self.online {
            input.push(Input::Online);
        }
    }

    fn receive(
        &mut self,
        bytes: &[u8],
        now: Duration,
        input: &mut Vec<Input>,
        out: &mut Vec<Vec<u8>>,
    ) {
        let Some(messages) = decode(bytes) else {
            return;
        };
        let back = self
            .heard
            .replace(now)
            .is_none_or(|t| now.saturating_sub(t) > QUIET);
        if !self.online {
            self.online = true;
            input.push(Input::Online);
            // An address without a value asks for it.
            let solo = expand_all(&self.map.solo, self.map.strips);
            let mute = expand_all(&self.map.mute, self.map.strips);
            out.extend(solo.chain(mute));
            if !self.map.write {
                out.extend(expand_all(&self.map.fader, self.map.strips));
                out.extend(expand_all(&self.map.master, 1));
            }
        } else if back && self.map.keepalive.is_empty() {
            input.push(Input::Online);
        }
        for m in &messages {
            self.act(m, input);
        }
    }

    fn send(&mut self, output: &Output, out: &mut Vec<Vec<u8>>) {
        if !self.map.write {
            return;
        }
        let states = self.map.states;
        let flag = |on: bool| {
            if states {
                Arg::Int(on.into())
            } else {
                Arg::Float(on.into())
            }
        };
        let db = |v: f32| Arg::Float(v.clamp(-120., 40.));
        let (address, strip, args) = match *output {
            Output::Fader { strip, value } if strip == self.map.strips => {
                (&self.map.master, 0, vec![Arg::Float(unit(value))])
            }
            Output::Fader { strip, value } => {
                (&self.map.fader, strip, vec![Arg::Float(unit(value))])
            }
            Output::Ring {
                strip,
                value: Some(value),
            } => (&self.map.pan, strip, vec![Arg::Float(unit(value))]),
            Output::Key { strip, key, light } => {
                let lit = light != Light::Off;
                let (address, lit) = match key {
                    Key::Select => (&self.map.select, lit),
                    Key::Solo => (&self.map.solo, lit),
                    Key::Mute => (&self.map.mute, lit != self.map.mute_inverted),
                    Key::Arm => (&self.map.arm, lit),
                    Key::Encoder => return,
                };
                if states {
                    self.states.insert((strip, key), light != Light::Off);
                }
                (address, strip, vec![flag(lit)])
            }
            Output::Button { button, light } => {
                let Some((address, _)) = self.map.buttons.iter().find(|b| b.1 == button) else {
                    return;
                };
                (address, 0, vec![flag(light != Light::Off)])
            }
            Output::Text { strip, row, text } => {
                let address = if row == 0 {
                    &self.map.track_name
                } else {
                    &self.map.value
                };
                (address, strip, vec![Arg::Text(text.into())])
            }
            Output::Meter { strip, level } => (&self.map.meter, strip, level.map(db).to_vec()),
            Output::Timecode(text) => (&self.map.timecode, 0, vec![Arg::Text(text.into())]),
            Output::Message(text) => (&self.map.message, 0, vec![Arg::Text(text.into())]),
            Output::Ring { .. } => return,
        };
        if !address.is_empty() {
            out.push(encode(&expand(address, strip), &args));
        }
    }

    fn tick(&mut self, now: Duration, input: &mut Vec<Input>, out: &mut Vec<Vec<u8>>) {
        if self.map.keepalive.is_empty() {
            return;
        }
        if self.online
            && self
                .heard
                .is_some_and(|t| now.saturating_sub(t) > LOST)
        {
            self.online = false;
            self.states.clear();
            input.push(Input::Offline);
        }
        if self.keep.due(now, Duration::from_secs(8)) {
            out.extend(self.map.keepalive.iter().map(|a| encode(a, &[])));
        }
    }
}

fn expand_all(address: &str, strips: u8) -> impl Iterator<Item = Vec<u8>> + '_ {
    (0..if address.is_empty() { 0 } else { strips }).map(|n| encode(&expand(address, n), &[]))
}
