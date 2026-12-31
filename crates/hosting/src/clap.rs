//! What Bro Tools has to know of CLAP plug-ins without loading one: how they are
//! named, what they tell, and which files can be some for this system.
use super::Result;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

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
/// Reads this many bytes at this place. An error if the file ends before.
fn at<const N: usize>(file: &mut (impl Read + Seek), place: u64) -> Result<[u8; N]> {
    let mut all = [0; N];
    file.seek(SeekFrom::Start(place))?;
    let read = file.read_exact(&mut all);
    read.map_err(|_| "the file is cut short")?;
    Ok(all)
}
/// Whether a file of this length is a library for the system and the processor, which
/// is an Intel one or that of newer Macs. One that is cut short is an error, since
/// nothing can be said of it.
pub(crate) fn fits(
    file: &mut (impl Read + Seek),
    long: u64,
    system: System,
    arm: bool,
) -> Result<bool> {
    let own: u32 = if arm { 0x0100_000c } else { 0x0100_0007 };
    if long < 4 {
        return Ok(false);
    }
    let magic = at::<4>(file, 0)?;
    match system {
        // 64 bits, little end first, for x86-64.
        System::Linux if magic == *b"\x7fELF" => {
            let head = at::<20>(file, 0)?;
            Ok(head[4..6] == [2, 1] && head[18..20] == [62, 0] && !arm)
        }
        System::Windows if magic.starts_with(b"MZ") => {
            let place = u64::from(u32::from_le_bytes(at(file, 0x3c)?));
            Ok(at::<6>(file, place)? == *b"PE\0\0\x64\x86" && !arm)
        }
        // One for each processor, or for one alone.
        System::Mac if magic == [0xcf, 0xfa, 0xed, 0xfe] => {
            let head = at::<32>(file, 0)?;
            Ok(head[4..8] == own.to_le_bytes())
        }
        System::Mac if matches!(magic, [0xca, 0xfe, 0xba, 0xbe | 0xbf]) => {
            let wide = magic[3] == 0xbf;
            let count = u32::from_be_bytes(at(file, 4)?);
            // A class for Java begins alike, with its version here.
            if count == 0 || count > 32 {
                return Ok(false);
            }
            let mut any = false;
            for n in 0..u64::from(count) {
                let four = |all: &[u8]| {
                    let all = all.first_chunk().copied().unwrap_or_default();
                    u32::from_be_bytes(all)
                };
                let (cpu, from, size) = if wide {
                    let one = at::<32>(file, 8 + n * 32)?;
                    let eight = |all: &[u8]| {
                        let all = all.first_chunk().copied().unwrap_or_default();
                        u64::from_be_bytes(all)
                    };
                    (four(&one), eight(&one[8..]), eight(&one[16..]))
                } else {
                    let one = at::<20>(file, 8 + n * 20)?;
                    let two = [four(&one[8..]), four(&one[12..])];
                    (four(&one), two[0].into(), two[1].into())
                };
                if size == 0 || from.checked_add(size).is_none_or(|end| end > long) {
                    return Err("the file is cut short".into());
                }
                any |= cpu == own;
            }
            Ok(any)
        }
        _ => Ok(false),
    }
}
/// The program of a bundle, which its Info.plist names, or else its own name.
pub(crate) fn program(bundle: &Path) -> Result<PathBuf> {
    let about = std::fs::read(bundle.join("Contents/Info.plist")).unwrap_or_default();
    let about = String::from_utf8_lossy(&about);
    let named = about.split_once("<key>CFBundleExecutable</key>");
    let named = named.and_then(|(_, rest)| rest.trim_start().strip_prefix("<string>"));
    let named = named.and_then(|rest| Some(rest.split_once("</string>")?.0.trim()));
    let own = bundle.file_stem().map(|s| s.to_string_lossy());
    let name = named.map(str::to_owned).or(own.map(Into::into));
    let name = name.filter(|n| !n.is_empty() && !n.contains(['/', '&']));
    let program = bundle
        .join("Contents/MacOS")
        .join(name.ok_or("the bundle names no program")?);
    match program.is_file() {
        true => Ok(program),
        false => Err("the bundle has no program".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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
    fn look(file: &[u8], system: System, arm: bool) -> Result<bool> {
        fits(&mut Cursor::new(file), file.len() as u64, system, arm)
    }
    /// A file for these processors, each with a slice of ten bytes.
    fn fat(own: &[u8], wide: bool) -> Vec<u8> {
        let mut all = vec![0xca, 0xfe, 0xba, if wide { 0xbf } else { 0xbe }];
        all.extend((own.len() as u32).to_be_bytes());
        let head = 8 + own.len() * if wide { 32 } else { 20 };
        for (n, own) in own.iter().enumerate() {
            let from = head + n * 10;
            all.extend([1, 0, 0, *own, 0, 0, 0, 0]);
            if wide {
                all.extend((from as u64).to_be_bytes());
                all.extend(10u64.to_be_bytes());
                all.extend([0; 8]);
            } else {
                all.extend((from as u32).to_be_bytes());
                all.extend(10u32.to_be_bytes());
                all.extend([0; 4]);
            }
        }
        all.resize(head + own.len() * 10, 1);
        all
    }
    #[test]
    fn only_a_library_for_this_computer_fits() {
        let mut elf = [0; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[18] = 62;
        // What says for whom it is can lie far behind the beginning.
        let pe = |place: usize| {
            let mut pe = vec![0; place + 6];
            pe[..2].copy_from_slice(b"MZ");
            pe[0x3c..0x40].copy_from_slice(&(place as u32).to_le_bytes());
            pe[place..].copy_from_slice(b"PE\0\0\x64\x86");
            pe
        };
        let mach = |own: u8| {
            let mut all = vec![0xcf, 0xfa, 0xed, 0xfe, own, 0, 0, 1];
            all.resize(32, 0);
            all
        };
        use System::*;
        let all: [(Vec<u8>, _); 8] = [
            (elf.to_vec(), [Some(Linux), None]),
            (pe(200), [Some(Windows), None]),
            (pe(100_000), [Some(Windows), None]),
            (mach(7), [Some(Mac), None]),
            (mach(12), [None, Some(Mac)]),
            (fat(&[7, 12], false), [Some(Mac), Some(Mac)]),
            (fat(&[7], false), [Some(Mac), None]),
            (fat(&[7, 12], true), [Some(Mac), Some(Mac)]),
        ];
        for (n, (file, on)) in all.iter().enumerate() {
            for system in [Linux, Windows, Mac] {
                for arm in [false, true] {
                    let wanted = on[usize::from(arm)] == Some(system);
                    let got = look(file, system, arm).unwrap();
                    assert_eq!(got, wanted, "{n} {system:?} {arm}");
                    // Cut short it never fits.
                    let ends = (0..file.len()).step_by(1 + file.len() / 300);
                    for end in ends {
                        let part = look(&file[..end], system, arm);
                        let whole = [0, 3, 4].contains(&n) && end >= [20, 32][n.min(1)];
                        assert!(whole || !part.unwrap_or(false), "{n} {end}");
                    }
                }
            }
        }
        // One that is cut short is not taken for one of another system.
        assert!(look(&pe(100_000)[..90_000], Windows, false).is_err());
        assert!(look(&fat(&[7, 12], false)[..60], Mac, false).is_err());
        // Another processor, 32 bits, and a script.
        elf[18] = 183;
        assert!(!look(&elf, Linux, false).unwrap());
        (elf[18], elf[4]) = (62, 1);
        assert!(!look(&elf, Linux, false).unwrap());
        assert!(!look(b"#!/bin/sh\n", Linux, false).unwrap());
    }
    #[test]
    fn a_bundle_goes_by_its_own_program() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("Echo.clap");
        let inside = bundle.join("Contents/MacOS");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("tool"), "").unwrap();
        assert!(program(&bundle).is_err());
        std::fs::write(inside.join("Echo"), "").unwrap();
        assert_eq!(program(&bundle).unwrap(), inside.join("Echo"));
        let plist = "<plist><dict><key>CFBundleExecutable</key>\n <string>tool</string>";
        std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
        assert_eq!(program(&bundle).unwrap(), inside.join("tool"));
    }
}
