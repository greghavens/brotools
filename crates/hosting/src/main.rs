//! A helper process for tests, with plug-ins of its own. The real one is in the
//! crate `plugin-native`.
use std::process::ExitCode;

fn main() -> ExitCode {
    // It ends with Bro Tools, even while a plug-in hangs.
    let gone = || std::process::exit(0);
    match brotools_hosting::helper::run(std::io::stdin(), std::io::stdout(), gone) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("brotools-test-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
