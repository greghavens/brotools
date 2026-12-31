//! What Bro Tools has to know of CLAP plug-ins without loading one: how they are
//! named, what they tell, and which files can be some for this system.
use super::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The name of the format, in sessions and ahead of what a helper opens.
pub const CLAP: &str = "clap";
/// The most plug-ins that are read from one file.
pub const MOST: usize = 1024;
/// The longest name of anything, in characters.
pub const LONG: usize = 200;

/// What a helper opens a plug-in by. The id and the file follow the format, each
/// behind a line break.
pub fn name(id: &str, file: &Path) -> Result<String> {
    let file = file.to_str().ok_or("the path of the plug-in is no text")?;
    if [id, file].iter().any(|s| s.is_empty() || s.contains('\n')) {
        return Err("a plug-in needs an id and a file, each in one line".into());
    }
    Ok(format!("{CLAP}\n{id}\n{file}"))
}
/// The id and the file in such a name.
pub fn parts(name: &str) -> Option<(&str, &str)> {
    let mut all = name.split('\n');
    match (all.next()?, all.next()?, all.next()?, all.next()) {
        (CLAP, id, file, None) => Some((id, file)),
        _ => None,
    }
}
/// A plug-in that a file has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub instrument: bool,
}
impl Found {
    /// Whether it keeps to the limits. Whoever says so ran the code of a plug-in.
    pub(crate) fn is_sound(&self) -> bool {
        let names = [&self.name, &self.vendor, &self.version];
        !self.id.is_empty()
            && self.id.len() <= LONG
            && names.iter().all(|s| s.chars().count() <= LONG)
            && !names.iter().any(|s| s.contains(char::is_control))
            && !self.id.contains(char::is_control)
    }
}
/// What a helper says of a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Told {
    Found(Vec<Found>),
    /// It cannot be opened, and this is why.
    Refused(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Linux,
    Windows,
    Mac,
}
impl System {
    pub const HERE: Self = if cfg!(target_os = "macos") {
        Self::Mac
    } else if cfg!(windows) {
        Self::Windows
    } else {
        Self::Linux
    };
}
/// How much of a file `fits` wants to see.
pub(crate) const HEAD: usize = 1 << 16;
/// Whether a file that begins like this is a library for the system and the
/// processor, which is an Intel one or that of newer Macs.
pub(crate) fn fits(head: &[u8], system: System, arm: bool) -> bool {
    let four = |at: usize| Some(*head.get(at..)?.first_chunk::<4>()?);
    let little = |at| four(at).map(u32::from_le_bytes);
    let big = |at| four(at).map(u32::from_be_bytes);
    let own = if arm { 0x0100_000c } else { 0x0100_0007 };
    match system {
        // 64 bits, little end first, for x86-64.
        System::Linux => {
            head.starts_with(b"\x7fELF\x02\x01") && head.get(18..20) == Some(&[62, 0]) && !arm
        }
        System::Windows => {
            let at = little(0x3c).and_then(|at| usize::try_from(at).ok());
            let two = at.and_then(|at| head.get(at..)?.first_chunk::<6>());
            head.starts_with(b"MZ") && two == Some(b"PE\0\0\x64\x86") && !arm
        }
        // One for each processor, or for one alone.
        System::Mac => match big(0) {
            Some(0xcffa_edfe) => little(4) == Some(own),
            Some(magic @ (0xcafe_babe | 0xcafe_babf)) => {
                let each = if magic & 1 == 0 { 20 } else { 32 };
                let count = big(4).unwrap_or(0).min(32) as usize;
                (0..count).any(|n| big(8 + n * each) == Some(own))
            }
            _ => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_taken_apart_as_it_was_made() {
        let made = name("org.a.b", Path::new("/a b/ä.clap")).unwrap();
        assert_eq!(parts(&made), Some(("org.a.b", "/a b/ä.clap")));
        for wrong in [
            "",
            "clap",
            "clap\na",
            "test/half",
            "clap\na\nb\nc",
            "vst\na\nb",
        ] {
            assert_eq!(parts(wrong), None, "{wrong}");
        }
        assert!(name("a\nb", Path::new("/c")).is_err());
        assert!(name("", Path::new("/c")).is_err());
    }
    #[test]
    fn only_a_library_for_this_computer_fits() {
        let mut elf = [0; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[18] = 62;
        let mut pe = [0; 256];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 200;
        pe[200..206].copy_from_slice(b"PE\0\0\x64\x86");
        let mach = |own: u8| [0xcf, 0xfa, 0xed, 0xfe, own, 0, 0, 1];
        let fat = |own: &[u8]| {
            let mut all = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, own.len() as u8];
            for own in own {
                all.extend([1, 0, 0, *own]);
                all.extend([0; 16]);
            }
            all
        };
        use System::*;
        let (intel, arm) = (mach(7), mach(12));
        let (both, one) = (fat(&[7, 12]), fat(&[7]));
        let all: [(&[u8], _); 6] = [
            (&elf, [Some(Linux), None]),
            (&pe, [Some(Windows), None]),
            (&intel, [Some(Mac), None]),
            (&arm, [None, Some(Mac)]),
            (&both, [Some(Mac), Some(Mac)]),
            (&one, [Some(Mac), None]),
        ];
        for (n, (head, on)) in all.iter().enumerate() {
            for system in [Linux, Windows, Mac] {
                for is_arm in [false, true] {
                    let wanted = on[usize::from(is_arm)] == Some(system);
                    assert_eq!(fits(head, system, is_arm), wanted, "{n} {system:?}");
                    // Cut short it is nothing, and does not end anything either.
                    for end in 0..head.len().min(210) {
                        fits(&head[..end], system, is_arm);
                    }
                    assert!(!fits(&head[..4], system, is_arm));
                }
            }
        }
        // Another processor, 32 bits, and a script.
        elf[18] = 183;
        assert!(!fits(&elf, Linux, false));
        (elf[18], elf[4]) = (62, 1);
        assert!(!fits(&elf, Linux, false) && !fits(b"#!/bin/sh\n", Linux, false));
    }
}
