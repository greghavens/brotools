//! Devices as data. A profile names a protocol and the ways a device departs
//! from it, in a TOML file anybody can edit.
use crate::{
    Button, Control, Map, Names, Pair, Question,
    codec::{MOST_STRIPS, STRIPS},
    console, generic, osc, tcp,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::Read, path::Path};

const SCHEMA: u32 = 1;
/// More than any profile needs.
const LARGEST: u64 = 64 * 1024;
const MOST_UNITS: u8 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    MackieControl,
    Hui,
    /// Digidesign Command|8 over its own USB port.
    Command8,
    /// The control port of a Digi 002 console.
    Digi002,
    /// The control port of a 003 console.
    Digi003,
    ProControl,
    Control24,
    /// Any controller, message by message, from `controls`.
    Midi,
    /// Tablets and network mixers, address by address, from `osc`.
    Osc,
}

/// Set by evidence only.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Nobody has measured it with the real device.
    #[default]
    Unverified,
    /// A user has.
    Reported,
    /// A recorded qualification run has.
    Qualified,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema: u32,
    pub name: String,
    #[serde(default)]
    pub status: Status,
    /// What the user has to set on the device.
    #[serde(default)]
    pub note: String,
    pub protocol: Protocol,
    /// Groups of strips, each with its own pair of ports.
    pub units: u8,
    /// Strips of a unit. Only for `midi` and `osc`; the others have eight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strips: Option<u8>,
    /// Which unit from the left has the master fader, transport and counter.
    /// The others are extenders. Every HUI unit has its own.
    #[serde(default)]
    pub main: u8,
    /// What the ports of each unit from the left are called, where a program on the
    /// computer makes them and its guide names them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<String>,
    /// Whether the faders feel a hand. Without this a fader counts as held
    /// while it moves, and one with a motor only when it moves away from where
    /// it was sent.
    #[serde(default = "yes")]
    pub touch: bool,
    /// Whether the faders move by themselves. Without this a fader changes
    /// nothing until it meets the value on the screen.
    #[serde(default = "yes")]
    pub motor: bool,
    /// Draw meters in the text display, on units that have no other.
    #[serde(default)]
    pub lcd_meters: bool,
    /// What a button does instead of what the protocol calls it.
    #[serde(default)]
    pub remap: BTreeMap<Button, Button>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc: Option<Map>,
    /// Accept MIDI Machine Control. Only for `midi`.
    #[serde(default)]
    pub mmc: bool,
    /// The port on which the device takes MIDI over TCP, if it is on the network. Only
    /// for `midi`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp: Option<u16>,
    /// What that device is asked now and then, to learn whether it is still there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<Question>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<Control>,
}
/// What is written can be read again.
fn fits(text: &str) -> Result<(), String> {
    match text.len() as u64 > LARGEST {
        true => Err("too large for a profile".into()),
        false => Ok(()),
    }
}
fn yes() -> bool {
    true
}

impl Profile {
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.schema != SCHEMA {
            return Err(format!("schema {} is not supported", self.schema));
        }
        if self.name.trim().is_empty() {
            return Err("the profile has no name".into());
        }
        if !(1..=MOST_UNITS).contains(&self.units) {
            return Err(format!("units must be from 1 to {MOST_UNITS}"));
        }
        if self.main >= self.units {
            return Err("the main unit is not one of the units".into());
        }
        if self
            .strips
            .is_some_and(|n| !(1..=MOST_STRIPS as u8).contains(&n))
        {
            return Err(format!("strips must be from 1 to {MOST_STRIPS}"));
        }
        let (midi, network) = (
            self.protocol == Protocol::Midi,
            self.protocol == Protocol::Osc,
        );
        if self.strips.is_some() && !midi && !network {
            return Err("this protocol has eight strips a unit".into());
        }
        if (self.mmc || !self.controls.is_empty()) && !midi {
            return Err("controls and mmc need the midi protocol".into());
        }
        if self.tcp.is_some() && (!midi || self.units != 1) {
            return Err("tcp needs the midi protocol and a single unit".into());
        }
        if self.asks.is_some() != self.tcp.is_some() {
            let why = "a device on tcp needs a question that it answers, as nothing else tells that it is gone. Name both tcp and asks";
            return Err(why.into());
        }
        if !self.ports.is_empty() && (network || self.tcp.is_some()) {
            return Err("port names need a midi connection".into());
        }
        if self.osc.is_some() != network {
            return Err("the osc protocol and an osc table need each other".into());
        }
        if let Some(map) = &self.osc {
            osc::check(map, self.width())?;
        }
        generic::check(&self.controls, self.width())
    }
    /// The same ports by the names under which two boards can be compared. For a device
    /// on TCP that is its whole address. What is none is an error.
    pub fn name_ports(&self, pairs: &[Pair]) -> Result<Vec<Pair>, String> {
        let Some(port) = self.tcp else {
            return Ok(pairs.to_vec());
        };
        let one = |p: &Pair| {
            let name = tcp::address(&p.output, port)?.to_string();
            Ok(Pair {
                input: name.clone(),
                output: name,
            })
        };
        pairs.iter().map(one).collect()
    }
    pub(crate) fn width(&self) -> usize {
        match self.protocol {
            Protocol::ProControl => 8,
            Protocol::Control24 => 24,
            _ => self.strips.map_or(STRIPS, usize::from),
        }
    }
    /// The ports of a unit, as far as the system has some by the names that its
    /// program gives them. A hyphen or a space more or less counts only where no port
    /// has the very name, and where several would do none is taken.
    pub fn find(&self, unit: usize, names: &Names) -> Pair {
        if matches!(self.protocol, Protocol::Digi002 | Protocol::Digi003) {
            let own = |n: &&String| console::serves(n, self.protocol);
            let own = names.inputs.iter().filter(own).collect::<Vec<_>>();
            return match own[..] {
                [one] if unit == 0 => Pair {
                    input: one.clone(),
                    output: one.clone(),
                },
                _ => Pair::default(),
            };
        }
        let plain = |name: &str| {
            let letters = name.chars().filter(|c| !" -".contains(*c));
            letters.collect::<String>().to_lowercase()
        };
        let wanted = self.ports.get(unit);
        let one = |all: &[String]| {
            let Some(wanted) = wanted else {
                return String::new();
            };
            // ALSA puts the name of the program and a colon ahead of that of the port.
            let port = |n: &str| n.split_once(':').map_or("", |n| n.1).to_owned();
            let forms: [&dyn Fn(&str) -> bool; 4] = [
                &|n| n == wanted,
                &|n| port(n) == *wanted,
                &|n| plain(n) == plain(wanted),
                &|n| plain(&port(n)) == plain(wanted),
            ];
            let found = |form: &&dyn Fn(&str) -> bool| {
                let own = all.iter().filter(|n| form(n)).collect::<Vec<_>>();
                (!own.is_empty()).then_some(own)
            };
            let own = forms.iter().find_map(found).unwrap_or_default();
            match own[..] {
                [one] => one.clone(),
                _ => String::new(),
            }
        };
        Pair {
            input: one(&names.inputs),
            output: one(&names.outputs),
        }
    }
    /// An empty profile for controls the user teaches with [`crate::Learn`].
    pub fn learned(name: &str, strips: u8) -> Self {
        Self {
            schema: SCHEMA,
            name: name.into(),
            status: Status::Unverified,
            note: String::new(),
            protocol: Protocol::Midi,
            units: 1,
            strips: Some(strips),
            main: 0,
            ports: vec![],
            touch: false,
            motor: false,
            lcd_meters: false,
            remap: BTreeMap::new(),
            osc: None,
            mmc: false,
            tcp: None,
            asks: None,
            controls: vec![],
        }
    }
    /// Adds a control in place of whatever did this or used its message.
    pub fn teach(&mut self, control: Control) {
        self.controls
            .retain(|c| c.does != control.does && !c.overlaps(&control));
        self.controls.push(control);
    }
    /// Reads a profile. Errors name the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        fits(text)?;
        let profile: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        profile.check()?;
        Ok(profile)
    }
    pub fn to_toml(&self) -> Result<String, String> {
        self.check()?;
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        fits(&text)?;
        Ok(text)
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let fail = |e: String| format!("{}: {e}", path.display());
        let file = fs::File::open(path).map_err(|e| fail(e.to_string()))?;
        let mut text = String::new();
        let read = file.take(LARGEST + 1).read_to_string(&mut text);
        read.map_err(|e| fail(e.to_string()))?;
        Self::parse(&text).map_err(fail)
    }
}

/// Profiles for devices whose protocol is documented. Save a
/// copy to edit one.
pub fn built_in() -> Vec<Profile> {
    // The test below reads every one of them.
    FILES
        .iter()
        .filter_map(|f| Profile::parse(f).ok())
        .filter(|p| {
            cfg!(target_os = "linux")
                || !matches!(p.protocol, Protocol::ProControl | Protocol::Control24)
        })
        .collect()
}
const FILES: &[&str] = &[
    include_str!("../profiles/mackie-control.toml"),
    include_str!("../profiles/hui.toml"),
    include_str!("../profiles/behringer-x-touch.toml"),
    include_str!("../profiles/mackie-mcu-pro.toml"),
    include_str!("../profiles/icon.toml"),
    include_str!("../profiles/presonus-faderport-8.toml"),
    include_str!("../profiles/presonus-faderport-16.toml"),
    include_str!("../profiles/ssl-uf8.toml"),
    include_str!("../profiles/ssl-uf1.toml"),
    include_str!("../profiles/ssl-uc1.toml"),
    include_str!("../profiles/softube-console-1-fader.toml"),
    include_str!("../profiles/behringer-x32.toml"),
    include_str!("../profiles/midas-m32.toml"),
    include_str!("../profiles/allen-heath-network.toml"),
    include_str!("../profiles/allen-heath-usb.toml"),
    include_str!("../profiles/allen-heath-sq.toml"),
    include_str!("../profiles/allen-heath-qu.toml"),
    include_str!("../profiles/yamaha-dm3.toml"),
    include_str!("../profiles/eucontrol-artist.toml"),
    include_str!("../profiles/eucontrol-s1.toml"),
    include_str!("../profiles/eucontrol-s3.toml"),
    include_str!("../profiles/eucontrol-dock.toml"),
    include_str!("../profiles/v-control-pro.toml"),
    include_str!("../profiles/control-24-direct.toml"),
    include_str!("../profiles/pro-control-direct.toml"),
    include_str!("../profiles/digidesign-control-24-bridge.toml"),
    include_str!("../profiles/digidesign-c24-bridge.toml"),
    include_str!("../profiles/digidesign-procontrol-bridge.toml"),
    include_str!("../profiles/digidesign-d-command-bridge.toml"),
    include_str!("../profiles/digidesign-d-command-24-bridge.toml"),
    include_str!("../profiles/digidesign-003-bridge.toml"),
    include_str!("../profiles/digidesign-command-8.toml"),
    include_str!("../profiles/digidesign-command-8-midi.toml"),
    include_str!("../profiles/digidesign-002.toml"),
    include_str!("../profiles/digidesign-003.toml"),
    include_str!("../profiles/digidesign-003-midi.toml"),
    include_str!("../profiles/osc-tablet.toml"),
    include_str!("../profiles/behringer-x32-osc.toml"),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_built_in_profile_reads_and_claims_nothing() {
        for file in FILES {
            Profile::parse(file).unwrap();
        }
        let all = built_in();
        assert_eq!(
            all.len(),
            FILES.len() - if cfg!(target_os = "linux") { 0 } else { 2 }
        );
        for p in &all {
            assert_eq!(p.status, Status::Unverified, "{}", p.name);
            assert!(!p.note.is_empty(), "{}", p.name);
            assert_eq!(&Profile::parse(&p.to_toml().unwrap()).unwrap(), p);
            assert_eq!(all.iter().filter(|q| q.name == p.name).count(), 1);
        }
        let shipped = fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/profiles"));
        assert_eq!(shipped.unwrap().count(), FILES.len());
    }
    #[test]
    fn remaps_survive_a_round_trip_and_mistakes_are_named() {
        let text = "schema=1\nname=\"Mine\"\nprotocol=\"hui\"\nunits=2\n[remap]\nf1=\"loop\"\nf2=\"nothing\"\n";
        let p = Profile::parse(text).unwrap();
        assert_eq!(p.remap[&Button::F1], Button::Loop);
        assert_eq!(p.remap[&Button::F2], Button::Nothing);
        assert!(p.touch && p.status == Status::Unverified);
        assert_eq!(Profile::parse(&p.to_toml().unwrap()).unwrap(), p);
        let error = Profile::parse(&text.replace("\"loop\"", "\"lop\"")).unwrap_err();
        assert!(error.contains("line 6"), "{error}");
        for (from, to) in [
            ("schema=1", "schema=2"),
            ("units=2", "units=0"),
            ("units=2", "units=17"),
            ("units=2", "units=2\nmain=2"),
            ("units=2", "units=2\nspeed=9"),
            ("Mine", " "),
            ("hui", "eucon"),
        ] {
            assert!(Profile::parse(&text.replace(from, to)).is_err(), "{to}");
        }
    }
    #[test]
    fn oversized_and_missing_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        assert!(Profile::load(&path).unwrap_err().contains("p.toml"));
        fs::write(&path, "#".repeat(LARGEST as usize + 1)).unwrap();
        assert!(Profile::load(&path).unwrap_err().contains("too large"));
        fs::write(&path, built_in()[0].to_toml().unwrap()).unwrap();
        assert_eq!(Profile::load(&path).unwrap(), built_in()[0]);
    }
}
