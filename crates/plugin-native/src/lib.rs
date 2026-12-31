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

use brotools_hosting::{
    Result,
    clap::{Found, LONG, MOST},
};
use clack_host::prelude::PluginEntry;
use std::{ffi::CStr, path::Path};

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
