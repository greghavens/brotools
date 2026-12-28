//! Devices as data. A profile names a protocol and the ways a device departs
//! from it, in a TOML file anybody can edit.
use crate::Button;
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
    /// Groups of eight strips, each with its own pair of MIDI ports.
    pub units: u8,
    /// Which unit from the left has the master fader, transport and counter.
    /// The others are extenders. Every HUI unit has its own.
    #[serde(default)]
    pub main: u8,
    /// Whether the faders feel a hand. Without this a fader counts as held
    /// while it moves.
    #[serde(default = "yes")]
    pub touch: bool,
    /// Draw meters in the text display, on units that have no other.
    #[serde(default)]
    pub lcd_meters: bool,
    /// What a button does instead of what the protocol calls it.
    #[serde(default)]
    pub remap: BTreeMap<Button, Button>,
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
        Ok(())
    }
    /// Reads a profile. Errors name the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let profile: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        profile.check()?;
        Ok(profile)
    }
    pub fn to_toml(&self) -> Result<String, String> {
        self.check()?;
        toml::to_string(self).map_err(|e| e.to_string())
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let fail = |e: String| format!("{}: {e}", path.display());
        let file = fs::File::open(path).map_err(|e| fail(e.to_string()))?;
        let mut text = String::new();
        let read = file.take(LARGEST + 1).read_to_string(&mut text);
        read.map_err(|e| fail(e.to_string()))?;
        if text.len() as u64 > LARGEST {
            return Err(fail("too large for a profile".into()));
        }
        Self::parse(&text).map_err(fail)
    }
}

/// Profiles for devices with documented Mackie Control or HUI support. Save a
/// copy to edit one.
pub fn built_in() -> Vec<Profile> {
    // The test below reads every one of them.
    FILES
        .iter()
        .filter_map(|f| Profile::parse(f).ok())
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
    include_str!("../profiles/allen-heath-sq.toml"),
    include_str!("../profiles/allen-heath-qu.toml"),
    include_str!("../profiles/yamaha-dm3.toml"),
    include_str!("../profiles/avid-artist.toml"),
    include_str!("../profiles/avid-s1.toml"),
    include_str!("../profiles/avid-s3.toml"),
    include_str!("../profiles/avid-dock.toml"),
    include_str!("../profiles/v-control-pro.toml"),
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
        assert_eq!(all.len(), FILES.len());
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
