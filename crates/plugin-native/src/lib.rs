//! Loads CLAP plug-ins, in the helper process and nowhere else. See
//! `private/notes/ARCHITECTURE.md` for why this takes unsafe code.
//!
//! A plug-in is made, asked and ended on the main thread, which `Main::serve`
//! keeps. Its audio runs on the thread that speaks with Bro Tools.
mod audio;
mod host;
mod output;
pub use audio::Clap;
pub use host::{Door, Main};
pub use output::keep_output;

use brotools_hosting::Result;
use clack_host::prelude::PluginEntry;
use serde::{Deserialize, Serialize};
use std::{ffi::CStr, path::Path};

/// Names begin with this. The id and the file follow, each behind a line break.
const KIND: &str = "clap";
/// The most plug-ins that are read from one file.
const MOST: usize = 1024;
/// The longest name of anything, in characters.
const LONG: usize = 200;

/// What `helper::serve` opens it by.
pub fn name(id: &str, file: &Path) -> Result<String> {
    let file = file.to_str().ok_or("the path of the plug-in is no text")?;
    if [id, file].iter().any(|s| s.is_empty() || s.contains('\n')) {
        return Err("a plug-in needs an id and a file, each in one line".into());
    }
    Ok(format!("{KIND}\n{id}\n{file}"))
}
/// The id and the file in such a name.
fn parts(name: &str) -> Option<(&str, &str)> {
    let mut all = name.split('\n');
    match (all.next()?, all.next()?, all.next()?, all.next()) {
        (KIND, id, file, None) => Some((id, file)),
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
fn load(file: &Path) -> Result<PluginEntry> {
    // On a Mac it is a folder, and elsewhere a file.
    let there = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let bundle = cfg!(target_os = "macos") && there.is_dir();
    if !there.is_file() && !bundle {
        return Err(format!("{} is no plug-in", file.display()).into());
    }
    // SAFETY: nothing can prove that a file keeps to the CLAP interface, and
    // opening it already runs its code. So this happens only in a process of its
    // own that has nothing to lose: Bro Tools goes on without it. The file was
    // chosen by the user, or lies in a folder for CLAP plug-ins.
    #[allow(unsafe_code)]
    let entry = unsafe { PluginEntry::load(file) };
    entry.map_err(|e| format!("{}: {e}", file.display()).into())
}
/// What a file has. Runs its code.
pub fn list(file: &Path) -> Result<Vec<Found>> {
    let entry = load(file)?;
    let factory = entry.get_plugin_factory();
    let factory = factory.ok_or("the file has no plug-ins")?;
    let text = |s: Option<&CStr>| -> String {
        let s = s.map(|s| s.to_string_lossy()).unwrap_or_default();
        let plain = s.chars().map(|c| if c.is_control() { ' ' } else { c });
        plain.take(LONG).collect()
    };
    let all = factory.plugin_descriptors().take(MOST);
    let all = all.filter_map(|d| {
        // One that cannot be named later is left out.
        let id = d.id()?.to_str().ok()?;
        let fits = !id.is_empty() && id.len() <= LONG && !id.contains(char::is_control);
        fits.then(|| Found {
            id: id.into(),
            name: text(d.name()),
            vendor: text(d.vendor()),
            version: text(d.version()),
            instrument: d.features().any(|f| f == c"instrument"),
        })
    });
    Ok(all.collect())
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
}
