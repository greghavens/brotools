//! What plug-ins bring along to choose from, and the files that other programs keep their
//! settings in.
use super::{
    Helper, Result,
    clap::{LONG, Told},
    scan::{Looked, look},
    wire::{KNOBS, STATE},
};
pub use brotools_engine::plugins::State;
use brotools_engine::plugins::Values;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Settings that a plug-in brings itself. One that is opened anew with these has them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
}
/// More than this are of no use in a menu.
pub const MOST: usize = 2048;
/// How long a plug-in may take to name them.
const LIMIT: Duration = Duration::from_secs(20);

impl Preset {
    fn is_sound(&self) -> bool {
        let long = self.state.as_ref().map_or(0, |s| s.0.len());
        !self.name.trim().is_empty()
            && self.name.chars().count() <= LONG
            && !self.name.contains(char::is_control)
            && self.values.are_sound()
            && self.values.all().len() <= KNOBS
            && long <= STATE
    }
}
/// Asks a helper of its own, which opens the plug-in for that and ends. Takes a while.
pub(crate) fn of(helper: &Helper, name: &str) -> Result<Vec<Preset>> {
    let told = match look(helper, &["--presets".as_ref(), name.as_ref()], LIMIT)? {
        Looked::Told(all) => serde_json::from_slice(&all)?,
        Looked::Hung => return Err("the plug-in did not name its presets in time".into()),
        Looked::Crashed => return Err("the plug-in crashed as it was to name its presets".into()),
    };
    match told {
        Told::Presets(mut all) => {
            all.retain(Preset::is_sound);
            all.truncate(MOST);
            Ok(all)
        }
        Told::Refused(why) => Err(why.into()),
        Told::Found(_) => Err("the plug-in answers what nobody asked".into()),
    }
}

/// How a state of VST3 is kept here: the one of the component, and that of its controller.
pub const VST: &[u8; 4] = b"VST3";
pub fn vst_state(own: &[u8], more: &[u8]) -> Vec<u8> {
    let long = (own.len() as u32).to_le_bytes();
    [&VST[..], &long, own, more].concat()
}
pub fn vst_parts(state: &[u8]) -> Option<(&[u8], &[u8])> {
    let (long, rest) = state.strip_prefix(VST)?.split_first_chunk::<4>()?;
    rest.split_at_checked(u32::from_le_bytes(*long) as usize)
}
/// Ahead of everything in a `.vstpreset`: `VST3`, its version, the class in 32 letters and
/// where the list of its parts is. That has the name, the place and the length of each.
const HEADER: usize = 48;
const ENTRY: usize = 20;
/// The state in a `.vstpreset`, which has to be for this class.
pub fn read_vst(file: &[u8], class: &str) -> Result<Vec<u8>> {
    let damaged = "the file is no VST3 preset, or is damaged";
    let number = |at: usize| -> Option<usize> {
        let own = file.get(at..)?.first_chunk::<8>()?;
        usize::try_from(i64::from_le_bytes(*own)).ok()
    };
    let list = number(40)
        .filter(|_| file.starts_with(VST))
        .ok_or(damaged)?;
    let own = file.get(8..40).ok_or(damaged)?;
    if !own.eq_ignore_ascii_case(class.as_bytes()) {
        return Err("the preset is for another plug-in".into());
    }
    let entries = file.get(list..).and_then(|l| l.strip_prefix(b"List"));
    let (count, entries) = entries
        .and_then(|l| l.split_first_chunk::<4>())
        .ok_or(damaged)?;
    let count = u32::from_le_bytes(*count) as usize;
    let part = |name: &[u8; 4]| -> Result<&[u8]> {
        let mut all = entries
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .take(count)
            .enumerate();
        let Some((n, _)) = all.find(|(_, e)| e.starts_with(name)) else {
            return Ok(&[]);
        };
        let at = list + 8 + n * ENTRY + 4;
        let place = number(at).zip(number(at + 8));
        let place = place.and_then(|(from, long)| file.get(from..from.checked_add(long)?));
        place.ok_or_else(|| damaged.into())
    };
    let (own, more) = (part(b"Comp")?, part(b"Cont")?);
    if own.is_empty() && more.is_empty() {
        return Err(damaged.into());
    }
    Ok(vst_state(own, more))
}
pub fn write_vst(state: &[u8], class: &str) -> Result<Vec<u8>> {
    let (own, more) = vst_parts(state).ok_or("these are no settings of a VST3 plug-in")?;
    if class.len() != 32 || !class.is_ascii() {
        return Err("this names no VST3 plug-in".into());
    }
    let mut parts = vec![(b"Comp", own)];
    if !more.is_empty() {
        parts.push((b"Cont", more));
    }
    let list = HEADER + own.len() + more.len();
    let mut file = [&VST[..], &1i32.to_le_bytes(), class.as_bytes()].concat();
    file.extend((list as i64).to_le_bytes());
    parts.iter().for_each(|p| file.extend(p.1));
    file.extend(b"List");
    file.extend((parts.len() as i32).to_le_bytes());
    let mut at = HEADER;
    for (name, part) in parts {
        file.extend(name);
        file.extend((at as i64).to_le_bytes());
        file.extend((part.len() as i64).to_le_bytes());
        at += part.len();
    }
    Ok(file)
}

/// Ahead of a state of an Audio Unit, which is a property list as in an `.aupreset`.
pub const AU: &[u8; 4] = b"AU\0\x01";
/// The same for one of the presets that a unit brings, by its number.
pub const AU_OWN: &[u8; 4] = b"AU\0\x02";
/// The state in an `.aupreset`. One that is text has to name this unit, and of any other the
/// unit itself knows whether it is its own.
pub fn read_au(file: &[u8], id: &str) -> Result<Vec<u8>> {
    if !file.starts_with(b"bplist") {
        let text = std::str::from_utf8(file).map_err(|_| "the file is no Audio Unit preset")?;
        let codes = id.as_bytes();
        for (key, from) in [("type", 0), ("subtype", 5), ("manufacturer", 10)] {
            let own = text.split_once(&format!("<key>{key}</key>"));
            let own = own.and_then(|o| o.1.trim_start().strip_prefix("<integer>"));
            let own = own.and_then(|o| o.split_once('<')?.0.trim().parse::<i64>().ok());
            let own = own.ok_or("the file is no Audio Unit preset")?;
            let wanted = codes.get(from..).and_then(|c| c.first_chunk::<4>());
            if wanted.map(|w| u32::from_be_bytes(*w)) != Some(own as u32) {
                return Err("the preset is for another plug-in".into());
            }
        }
    }
    Ok([&AU[..], file].concat())
}
pub fn write_au(state: &[u8]) -> Result<Vec<u8>> {
    let own = state.strip_prefix(AU);
    Ok(own.ok_or("these are no settings of an Audio Unit")?.into())
}
