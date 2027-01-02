//! A helper process for tests, with plug-ins of its own. The real one is in the
//! crate `plugin-native`.
use brotools_hosting::{Result, clap::Found, helper, link};
use std::{
    io::{Read, Write},
    process::{Command, ExitCode, Stdio},
    thread,
    time::Duration,
};

fn sleep() -> ! {
    loop {
        thread::sleep(Duration::from_secs(1));
    }
}
/// What is behind the last line break of a file says what happens.
fn list(file: &str) -> Result<Vec<Found>> {
    let bytes = std::fs::read(file)?;
    let what = bytes.rsplit(|b| *b == b'\n').next().unwrap_or_default();
    // For the test to see which were opened.
    if let Some(log) = std::env::var_os("BROTOOLS_TEST_LOG") {
        let log = std::fs::File::options().append(true).create(true).open(log);
        let name = std::path::Path::new(file).file_name().unwrap_or_default();
        writeln!(log?, "{}", name.display())?;
    }
    let found = |id: &str| Found {
        id: id.into(),
        name: "Test".into(),
        vendor: "Bro Tools".into(),
        version: "1".into(),
        instrument: false,
        not: None,
    };
    match what {
        b"crash" => std::process::abort(),
        b"hang" => sleep(),
        b"exit" => std::process::exit(1),
        b"silent" => std::process::exit(0),
        b"refuse" => Err("not today".into()),
        b"many" => Ok(vec![found("org.many"); 2000]),
        // Somebody else holds the way to Bro Tools from here on.
        b"holds" => {
            Command::new(std::env::current_exe()?)
                .arg("--hold")
                .stdin(Stdio::inherit())
                .spawn()?;
            Ok(vec![found("org.holds")])
        }
        // The file changes while it is looked into.
        b"swap" => {
            let next = [&bytes[..bytes.len() - 4], b"crash"].concat();
            std::fs::write(file, next)?;
            std::process::abort()
        }
        _ => Ok(vec![found(&String::from_utf8_lossy(what))]),
    }
}
/// Reads this much, and then nothing any more.
struct Deaf(link::Stream, usize);
impl Read for Deaf {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        if self.1 == 0 {
            sleep();
        }
        let most = to.len().min(self.1);
        let n = self.0.read(&mut to[..most])?;
        self.1 -= n;
        Ok(n)
    }
}
fn run() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    if args.get(1).is_some_and(|a| a == "--hold") {
        thread::sleep(Duration::from_secs(20));
        return Ok(());
    }
    if std::env::var_os("BROTOOLS_TEST_UNBORN").is_some() {
        return Err("it does not even start".into());
    }
    let to = link::join()?;
    if let [_, what, file] = &args[..]
        && what == "--list"
    {
        return helper::tell(to, || list(file).map(brotools_hosting::clap::Told::Found));
    }
    // It ends with Bro Tools, even while a plug-in hangs.
    let gone = || std::process::exit(0);
    if let Some(dir) = std::env::var_os("BROTOOLS_TEST_OPEN_STEPS") {
        let dir = std::path::Path::new(&dir);
        for i in 0..3 {
            let hold = dir.join(format!("hold-{i}"));
            if hold.try_exists()? {
                std::fs::File::create_new(dir.join(format!("opening-{i}")))?;
                let start = std::time::Instant::now();
                while hold.try_exists()? {
                    if start.elapsed() > Duration::from_secs(10) {
                        return Err("open step timed out".into());
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                break;
            }
        }
    }
    let deaf = std::env::var("BROTOOLS_TEST_DEAF").ok();
    let deaf = deaf.map_or(Ok(usize::MAX), |n| n.parse())?;
    helper::run(Deaf(to.try_clone()?, deaf), to, gone)
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("brotools-test-helper: {e}");
            ExitCode::FAILURE
        }
    }
}
