//! The helper process. Bro Tools starts it and speaks with it over its pipes.
use std::process::ExitCode;

fn main() -> ExitCode {
    // It ends with Bro Tools, even while a plug-in hangs.
    let gone = || std::process::exit(0);
    match brotools_hosting::helper::run(std::io::stdin(), std::io::stdout(), gone) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("brotools-plugin-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
