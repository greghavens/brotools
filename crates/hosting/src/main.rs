//! A helper process for tests, with plug-ins of its own. The real one is in the
//! crate `plugin-native`.
use brotools_hosting::clap::{Found, Told};
use std::process::ExitCode;

/// What is behind the last line break of a file says what happens.
fn list(file: &str) -> ExitCode {
    let bytes = std::fs::read(file).unwrap_or_default();
    let what = bytes.rsplit(|b| *b == b'\n').next().unwrap_or_default();
    // For the test to see which were opened.
    if let Some(log) = std::env::var_os("BROTOOLS_TEST_LOG") {
        use std::io::Write;
        let log = std::fs::File::options().append(true).create(true).open(log);
        let name = std::path::Path::new(file).file_name().unwrap_or_default();
        let _ = writeln!(log.unwrap(), "{}", name.display());
    }
    let told = match what {
        b"crash" => std::process::abort(),
        b"hang" => loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        },
        b"flood" => loop {
            use std::io::Write;
            if std::io::stdout().write_all(&[b' '; 1 << 16]).is_err() {
                return ExitCode::SUCCESS;
            }
        },
        b"silent" => return ExitCode::SUCCESS,
        b"exit" => return ExitCode::FAILURE,
        b"refuse" => Told::Refused("not today".into()),
        _ => Told::Found(vec![Found {
            id: String::from_utf8_lossy(what).into(),
            name: "Test".into(),
            vendor: "Bro Tools".into(),
            version: "1".into(),
            instrument: false,
        }]),
    };
    print!("{}", serde_json::to_string(&told).unwrap());
    match told {
        Told::Found(_) => ExitCode::SUCCESS,
        Told::Refused(_) => ExitCode::FAILURE,
    }
}
fn main() -> ExitCode {
    let args = std::env::args().collect::<Vec<_>>();
    if let [_, what, file] = &args[..]
        && what == "--list"
    {
        return list(file);
    }
    // It ends with Bro Tools, even while a plug-in hangs.
    let gone = || {
        // One that is well has the time to end by itself.
        std::thread::sleep(std::time::Duration::from_secs(1));
        std::process::exit(0)
    };
    match brotools_hosting::helper::run(std::io::stdin(), std::io::stdout(), gone) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("brotools-test-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
