//! The helper process. Bro Tools starts it and speaks with it over its pipes.
//! With `--list FILE` it tells what plug-ins a file has instead.
use brotools_hosting::{Result, helper};
use brotools_plugin_native::{Main, keep_output, list};
use std::{io::Write, path::PathBuf, process::ExitCode, thread, time::Duration};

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
        serde_json::to_writer(&mut out, &list(&file)?)?;
        return Ok(out.flush()?);
    }
    let (main, door) = Main::new();
    let talk = thread::Builder::new().name("audio".into()).spawn(move || {
        // It ends with Bro Tools, even while a plug-in hangs.
        let gone = || {
            // One that is well has the time to end by itself.
            thread::sleep(Duration::from_secs(1));
            std::process::exit(0)
        };
        let open = move |name: &str,
                         rate,
                         values: &[(u32, f64)]|
              -> Result<Box<dyn brotools_hosting::Unit>> {
            Ok(Box::new(door.open(name, rate, values)?))
        };
        helper::serve(std::io::stdin(), out, gone, open)
    })?;
    main.serve();
    talk.join().map_err(|_| "the audio thread has failed")?
}
