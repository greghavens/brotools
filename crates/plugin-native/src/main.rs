//! The helper process. Bro Tools starts it and speaks with it over its pipes.
//! With `--list FILE` it tells instead what plug-ins a file has, or why it cannot be
//! opened.
use brotools_hosting::{Result, clap::Told, helper};
use brotools_plugin_native::{Main, keep_output, list};
use std::{io::Write, path::PathBuf, process::ExitCode, thread, time::Duration};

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
    // Before any code of a plug-in can print something.
    let mut out = keep_output()?;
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
        let (told, end) = match list(&file) {
            Ok(all) => (Told::Found(all), Ok(())),
            Err(e) => (Told::Refused(e.to_string()), Err(e)),
        };
        out.write_all(&serde_json::to_vec(&told)?)?;
        out.flush()?;
        return end;
    }
    let (main, door) = Main::new();
    let talk = thread::Builder::new().name("audio".into()).spawn(move || {
        // It ends with Bro Tools, even while a plug-in hangs.
        let gone = || {
            // One that is well has the time to end by itself.
            thread::sleep(Duration::from_secs(1));
            std::process::exit(0)
        };
        let open = move |how: helper::Opening| -> Result<Box<dyn brotools_hosting::Unit>> {
            Ok(Box::new(door.open(how)?))
        };
        helper::serve(std::io::stdin(), out, gone, open)
    })?;
    main.serve();
    talk.join().map_err(|_| "the audio thread has failed")?
}
