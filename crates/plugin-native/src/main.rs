//! The helper process, which loads one CLAP, VST3 or LV2 plug-in, or
//! on a Mac an Audio Unit. Bro Tools starts it and speaks with
//! it, see `link`. With `--list FILE` it tells instead what plug-ins a file has, or why
//! it cannot be opened.
//!
//! A plug-in is made, asked and ended on the main thread, which `Main::serve` keeps. Its
//! audio runs on the thread that speaks with Bro Tools.
#[cfg(target_os = "macos")]
mod au;
#[cfg(target_os = "macos")]
mod auc;
mod audio;
mod clap_presets;
mod com;
#[cfg_attr(windows, path = "frame_windows.rs")]
#[cfg_attr(target_os = "macos", path = "frame_mac.rs")]
mod frame;
mod gui;
mod host;
mod load;
mod lv2;
mod lv2c;
mod lv2u;
mod pane;
mod vst3;

#[cfg(target_os = "macos")]
use brotools_hosting::clap::AU;
use brotools_hosting::{
    Result, Unit,
    clap::{LV2, Told, VST3, format, parts_of},
    helper, link,
};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::Duration,
};

/// The longest that looking into one file may take.
const ALONE: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("brotools-plugin-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
fn run() -> Result<()> {
    // Before any code of a plug-in can read or print something.
    let to = link::join()?;
    #[cfg(unix)]
    rustix::stdio::dup2_stdin(std::fs::File::open("/dev/null")?)?;
    let mut args = std::env::args_os().skip(1);
    if let Some(what) = args.next() {
        let own = args.next();
        let names = own.as_ref().filter(|_| what == "--presets");
        let names = names.and_then(|n| n.to_str()).map(str::to_owned);
        let file = own.filter(|_| what == "--list");
        // Bro Tools ends one that takes too long. If Bro Tools itself is gone, this
        // does.
        thread::spawn(|| {
            thread::sleep(ALONE);
            std::process::abort()
        });
        if let Some(name) = names {
            let of = |format| parts_of(format, &name).map(|(id, file)| (id, Path::new(file)));
            return helper::tell(to, || {
                let all = if let Some((id, file)) = of(VST3) {
                    vst3::presets(id, file)?
                } else if let Some((id, file)) = of(LV2) {
                    brotools_hosting::lv2::presets(file, id)?
                } else if let Some((id, file)) = of(brotools_hosting::clap::CLAP) {
                    clap_presets::of(file, id)?
                } else {
                    #[cfg(target_os = "macos")]
                    if let Some((id, _)) = of(AU) {
                        return Ok(Told::Presets(au::presets(id)?));
                    }
                    vec![]
                };
                Ok(Told::Presets(all))
            });
        }
        let file = file.ok_or("usage: brotools-plugin-helper [--list FILE | --presets NAME]")?;
        let file = PathBuf::from(file);
        return helper::tell(to, || {
            let all = match format(&file) {
                VST3 => vst3::list(&file),
                LV2 => lv2::list(&file),
                #[cfg(target_os = "macos")]
                AU => au::list(&file),
                _ => load::list(&file),
            };
            all.map(Told::Found)
        });
    }
    #[cfg(windows)]
    frame::prepare();
    let from = to.try_clone()?;
    let (main, door) = host::Main::new();
    let talk = thread::Builder::new().name("audio".into()).spawn(move || {
        // It ends with Bro Tools, even while a plug-in hangs.
        let gone = || {
            // One that is well has the time to end by itself.
            thread::sleep(Duration::from_secs(1));
            std::process::exit(0)
        };
        let open = move |how: helper::Opening| -> Result<Box<dyn Unit>> {
            let is = |format| parts_of(format, how.name).is_some();
            if is(VST3) {
                return vst3::open(&how, door.0.clone());
            }
            if is(LV2) {
                return lv2::open(&how, door.0.clone());
            }
            #[cfg(target_os = "macos")]
            if is(AU) {
                return au::open(&how, door.0.clone());
            }
            Ok(Box::new(door.open(how)?))
        };
        helper::serve(from, to, gone, open)
    })?;
    main.serve();
    talk.join().map_err(|_| "the audio thread has failed")?
}
