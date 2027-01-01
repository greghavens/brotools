//! Inputs of the interface that have names, and equipment outside that stands in an insert.
//! It gets audio on outputs, and gives it back on the inputs with the same numbers.
use super::*;
use std::collections::BTreeSet;

/// Most of each in one session.
pub const MOST_PATHS: usize = 64;
/// The plug-in id of an insert that leads to one of the paths.
pub const HARDWARE: &str = "hardware";
/// The longest delay of equipment, in microseconds.
pub const MOST_OFFSET: u32 = 500_000;

fn yes() -> bool {
    true
}
fn is_yes(on: &bool) -> bool {
    *on
}
fn is_nothing(n: &u32) -> bool {
    *n == 0
}
/// Channels of the interface with a name.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HardwarePath {
    pub name: String,
    /// The first channel, counted from zero, and whether it has the next one too.
    pub first: u16,
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub stereo: bool,
    /// It is switched off in I/O Setup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// How late the equipment itself is, in microseconds. Only for inserts.
    #[serde(default, skip_serializing_if = "is_nothing")]
    pub offset: u32,
}
impl HardwarePath {
    pub fn last(&self) -> u16 {
        self.first.saturating_add(self.stereo.into())
    }
    pub fn meets(&self, first: u16, last: u16) -> bool {
        self.first <= last && first <= self.last()
    }
    /// The delay of the equipment in frames.
    pub fn late(&self, rate: u32) -> usize {
        ((u64::from(self.offset) * u64::from(rate) + 500_000) / 1_000_000) as usize
    }
    /// Its channels as they are numbered on the interface.
    pub fn channels(&self) -> String {
        match self.stereo {
            true => format!(
                "{}-{}",
                u32::from(self.first) + 1,
                u32::from(self.first) + 2
            ),
            false => (u32::from(self.first) + 1).to_string(),
        }
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Hardware {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<HardwarePath>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inserts: Vec<HardwarePath>,
}
impl Hardware {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    pub(super) fn validate(&self) -> Result<()> {
        for all in [&self.inputs, &self.inserts] {
            if all.len() > MOST_PATHS {
                return Err("too many paths".into());
            }
            let mut names = BTreeSet::new();
            for p in all {
                let odd = p.name.is_empty() || p.name.trim() != p.name;
                let far = p.first == u16::MAX || p.offset > MOST_OFFSET;
                if odd || far || !names.insert(&p.name) {
                    return Err(format!("invalid or taken path name {:?}", p.name).into());
                }
            }
        }
        Ok(())
    }
    /// What these channels are called as an input, if they have a name.
    pub fn input(&self, first: u16, stereo: bool) -> Option<&str> {
        let mut all = self.inputs.iter().filter(|p| !p.off);
        let own = all.find(|p| (p.first, p.stereo) == (first, stereo));
        own.map(|p| p.name.as_str())
    }
}
/// An insert on equipment outside, on a track that is active.
pub struct HardwareUse {
    pub track: usize,
    pub slot: usize,
    /// Where it leads, or why it leads nowhere and passes audio.
    pub path: std::result::Result<HardwarePath, String>,
}
impl Session {
    /// All of them, in the order of the tracks. Of several on the same channels the first
    /// one has them.
    pub fn hardware_used(&self) -> Vec<HardwareUse> {
        let mut taken = Vec::<(HardwarePath, &str)>::new();
        let mut out = vec![];
        for (track, t) in self.tracks.iter().enumerate() {
            let gone = t.frozen.as_ref().map_or(0, |f| f.inserts);
            for (slot, insert) in t.inserts.iter().enumerate() {
                let Some(name) = insert.hardware.as_ref().filter(|_| self.is_active(track)) else {
                    continue;
                };
                let all = &self.grouping.hardware.inserts;
                let path = all.iter().find(|p| p.name == *name);
                let named = |why: String| Err(format!("{name} on {} {why}", t.name));
                let path = match path {
                    None => named("is not in I/O Setup, and passes audio".into()),
                    Some(p) if p.off => named("is inactive, and passes audio".into()),
                    // What is frozen sends nothing.
                    Some(p) if slot < gone => Ok(p.clone()),
                    Some(p) => match taken.iter().find(|o| o.0.meets(p.first, p.last())) {
                        Some((own, other)) => named(format!(
                            "is inactive, as {} on {other} has the same channels",
                            own.name
                        )),
                        None => {
                            taken.push((p.clone(), &t.name));
                            Ok(p.clone())
                        }
                    },
                };
                out.push(HardwareUse { track, slot, path });
            }
        }
        out
    }
    /// Gives the session these paths. Each insert path comes with the place of the one it
    /// was before, as inserts go on with it under its new name. Those on one that is gone
    /// keep its name and pass audio.
    pub fn set_hardware(
        &mut self,
        inputs: Vec<HardwarePath>,
        inserts: Vec<(Option<usize>, HardwarePath)>,
    ) -> Result<()> {
        let mut next = self.clone();
        let old = &self.grouping.hardware.inserts;
        for insert in next.tracks.iter_mut().flat_map(|t| &mut t.inserts) {
            let Some(name) = &mut insert.hardware else {
                continue;
            };
            let was = old.iter().position(|p| p.name == *name);
            let now = inserts
                .iter()
                .find(|(from, _)| from.is_some() && *from == was);
            if let Some((_, now)) = now {
                name.clone_from(&now.name);
            }
        }
        let inserts = inserts.into_iter().map(|(_, p)| p).collect();
        next.grouping.hardware = Hardware { inputs, inserts };
        next.grouping.hardware.validate()?;
        *self = next;
        Ok(())
    }
}
impl plugins::Insert {
    /// One that leads to this path.
    pub fn to_hardware(path: &str) -> Self {
        Self {
            hardware: Some(path.into()),
            ..Self::new(HARDWARE)
        }
    }
}
