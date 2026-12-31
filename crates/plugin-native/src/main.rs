//! The helper process, which loads one CLAP or VST3 plug-in. Bro Tools starts it and speaks with
//! it, see `link`. With `--list FILE` it tells instead what plug-ins a file has, or why
//! it cannot be opened.
//!
//! A plug-in is made, asked and ended on the main thread, which `Main::serve` keeps. Its
//! audio runs on the thread that speaks with Bro Tools.
mod audio;
mod com;
mod host;
mod load;
mod vst3;

use brotools_hosting::{
    Result, Unit,
    clap::{VST3, format, parts_of},
    helper, link,
};
use std::{path::PathBuf, process::ExitCode, thread, time::Duration};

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
        let file = args.next().filter(|_| what == "--list");
        let file = PathBuf::from(file.ok_or("usage: brotools-plugin-helper [--list FILE]")?);
        // Bro Tools ends one that takes too long. If Bro Tools itself is gone, this
        // does.
        thread::spawn(|| {
            thread::sleep(ALONE);
            std::process::abort()
        });
        return helper::tell(to, || match format(&file) == VST3 {
            true => vst3::list(&file),
            false => load::list(&file),
        });
    }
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
            match parts_of(VST3, how.name) {
                Some(_) => vst3::open(&how, door.0.clone()),
                None => Ok(Box::new(door.open(how)?)),
            }
        };
        helper::serve(from, to, gone, open)
    })?;
    main.serve();
    talk.join().map_err(|_| "the audio thread has failed")?
}
