//! Real plug-ins in a real helper process. Both are built from this repository.
use brotools_hosting::{
    Helper, Hosting, Result,
    wire::{Answer, Ask, BLOCK, Block, Kind, Knob, VERSION, greeted},
};
use brotools_plugin_native::{Found, name};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

const ID: &str = "org.brotools.test.gain";
const HELPER: &str = env!("CARGO_BIN_EXE_brotools-plugin-helper");
const ASKED: &str = "BROTOOLS_TEST_PLUGIN";

/// The plug-in for tests. Cargo builds examples only with all tests, so this
/// makes sure of it.
fn plugin() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        let folder = Path::new(HELPER).parent().unwrap();
        // Behind the folder for the target, if there is one.
        let release = folder.ends_with("release");
        let mut target = folder.parent().unwrap().to_path_buf();
        let mut cargo = Command::new(env!("CARGO"));
        cargo.args(["build", "--locked", "--offline", "--example", "gain"]);
        cargo.args(["-p", "brotools-plugin-native"]);
        if release {
            cargo.arg("--release");
        }
        let last = target.file_name().unwrap().to_string_lossy().into_owned();
        if last.matches('-').count() >= 2 {
            cargo.args(["--target", &last]);
            target.pop();
        }
        cargo.arg("--target-dir").arg(target);
        assert!(cargo.status().unwrap().success());
        let file = format!(
            "{}gain{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        );
        folder.join("examples").join(file)
    })
}
struct Talk {
    child: Child,
    to: Option<ChildStdin>,
    from: ChildStdout,
}
impl Talk {
    /// Opens it. Returns its delay, or why not.
    fn open(what: &str, name: &str) -> (Self, std::result::Result<u32, String>) {
        let (talk, ready) = Self::open_at(what, name, &[]);
        (talk, ready.map(|r| r.0))
    }
    /// The same with controls at these values. Returns all controls too.
    fn open_at(
        what: &str,
        name: &str,
        values: &[(u32, f64)],
    ) -> (Self, std::result::Result<(u32, Vec<Knob>), String>) {
        let mut child = Command::new(HELPER)
            .env(ASKED, what)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut talk = Self {
            to: child.stdin.take(),
            from: child.stdout.take().unwrap(),
            child,
        };
        let open = Ask::Open {
            version: VERSION,
            rate: 48_000,
            id: name.into(),
            values: values.into(),
        };
        open.write(talk.to.as_mut().unwrap()).unwrap();
        greeted(&mut talk.from).unwrap();
        let ready = match Answer::read(&mut talk.from).unwrap() {
            Answer::Ready { latency, knobs, .. } => Ok((latency, knobs)),
            Answer::Refused(why) => Err(why),
            other => panic!("{other:?}"),
        };
        (talk, ready)
    }
    fn gain(what: &str) -> (Self, u32) {
        let (talk, ready) = Self::open(what, &name(ID, plugin()).unwrap());
        (talk, ready.unwrap())
    }
    /// The block with this number: both sides count up through all of them.
    fn run(&mut self, number: u64) -> Result<Answer> {
        let mut block = Block {
            number,
            turn: 0,
            ..Block::default()
        };
        block.audio = std::array::from_fn(|n| sample(number, n));
        Ask::Audio(block).write(self.to.as_mut().unwrap())?;
        Answer::read(&mut self.from)
    }
    /// Ends it, and returns what it printed.
    fn end(mut self) -> String {
        drop(self.to.take());
        let mut all = String::new();
        let mut told = self.child.stderr.take().unwrap();
        told.read_to_string(&mut all).unwrap();
        let since = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(since.elapsed() < Duration::from_secs(10), "it does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
        all
    }
}
fn sample(number: u64, n: usize) -> [f32; 2] {
    let at = (number * BLOCK as u64 + n as u64 + 1) as f32 / 65_536.;
    [at, -at]
}
fn audio(answer: Answer) -> [[f32; 2]; BLOCK] {
    match answer {
        Answer::Audio(block) => block.audio,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_tells_what_it_has() -> Result<()> {
    let out = Command::new(HELPER).arg("--list").arg(plugin()).output()?;
    assert!(out.status.success());
    let all = serde_json::from_slice::<Vec<Found>>(&out.stdout)?;
    let gain = Found {
        id: ID.into(),
        name: "Test Gain".into(),
        vendor: "Bro Tools".into(),
        version: "1.2".into(),
        instrument: false,
    };
    assert_eq!(all, [gain]);
    let dir = tempfile::tempdir()?;
    let other = dir.path().join("other.clap");
    std::fs::write(&other, "no plug-in")?;
    for wrong in [&other, &dir.path().join("none.clap"), &dir.path().into()] {
        let out = Command::new(HELPER).arg("--list").arg(wrong).output()?;
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
    Ok(())
}
#[test]
fn a_plug_in_plays_as_late_as_it_says() -> Result<()> {
    for (what, late) in [("", 0), ("late", 64)] {
        let (mut talk, told) = Talk::gain(what);
        assert_eq!(told, late);
        // Longer than it waits to be called on the main thread.
        for number in 0..600 {
            let got = audio(talk.run(number)?);
            for (n, x) in got.iter().enumerate() {
                let at = (number as usize * BLOCK + n).checked_sub(late as usize);
                let at = at.map_or([0.; 2], |at| sample(0, at));
                assert_eq!(*x, at.map(|x| x / 2.), "{what} {number} {n}");
            }
            if number > 300 {
                std::thread::sleep(Duration::from_micros(100));
            }
        }
        // What it prints does not get in between.
        let printed = talk.end();
        assert!(printed.contains("hello") && printed.contains("first block"));
    }
    Ok(())
}
#[test]
fn controls_are_told_and_set() -> Result<()> {
    let own = name(ID, plugin())?;
    let (mut talk, ready) = Talk::open_at("", &own, &[(9, 48.), (7, 1.)]);
    let (late, knobs) = ready?;
    // Its delay is that of the value it begins with.
    assert_eq!(late, 48);
    let knob = |id, name: &str, most, start, kind| Knob {
        id,
        name: name.into(),
        group: "Main/Sound".into(),
        least: 0.,
        most,
        start,
        kind,
    };
    let [mut auto, mut steps, mut shows] = [Kind::default(); 3];
    (auto.automated, steps.steps, shows.shows) = (true, true, true);
    // The one with numbers that make no sense is left out.
    let all = [
        knob(7, "Level", 1., 0.5, auto),
        knob(9, "Late", 100., 0., steps),
        knob(11, "Shows", 1., 0., shows),
    ];
    assert_eq!(knobs, all);
    // Set ahead of a block, it counts from its first frame on.
    let mut level = 1.;
    for number in 0..20u64 {
        if number % 5 == 4 {
            level /= 2.;
            Ask::Set(7, level).write(talk.to.as_mut().unwrap())?;
            // Nobody has these, and nothing comes of it.
            Ask::Set(12_345, 1.).write(talk.to.as_mut().unwrap())?;
            Ask::Set(u32::MAX, 1.).write(talk.to.as_mut().unwrap())?;
        }
        let got = audio(talk.run(number)?);
        for (n, x) in got.iter().enumerate().skip(48) {
            let wanted = sample(number, n - 48).map(|x| x * level as f32);
            assert_eq!(*x, wanted, "{number} {n}");
        }
    }
    talk.end();
    Ok(())
}
#[test]
fn one_channel_gets_both_sides() -> Result<()> {
    let (mut talk, _) = Talk::gain("mono");
    let mut block = Block {
        number: 0,
        ..Block::default()
    };
    block.audio = [[0.5, 0.25]; BLOCK];
    Ask::Audio(block).write(talk.to.as_mut().unwrap())?;
    let got = audio(Answer::read(&mut talk.from)?);
    assert_eq!(got, [[0.1875; 2]; BLOCK]);
    Ok(())
}
#[test]
fn a_new_delay_is_told_and_nothing_follows() -> Result<()> {
    let (mut talk, late) = Talk::gain("restart");
    assert_eq!(late, 0);
    let mut number = 0;
    let told = loop {
        match talk.run(number)? {
            Answer::Audio(_) => number += 1,
            other => break other,
        }
        assert!(number < 100);
        // So that the main thread has called it before.
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!((told, number), (Answer::Latency(32), 60));
    talk.end();
    Ok(())
}
#[test]
fn what_cannot_be_opened_is_refused_with_a_reason() -> Result<()> {
    let there = |what: &str, name: &str| {
        let (talk, ready) = Talk::open(what, name);
        talk.end();
        ready.unwrap_err()
    };
    let own = name(ID, plugin())?;
    assert!(there("instrument", &own).contains("0 audio inputs"));
    assert!(!there("refuse", &own).is_empty());
    assert!(there("", &name("org.nobody", plugin())?).contains("org.nobody"));
    assert!(there("", &name(ID, Path::new("/none.clap"))?).contains("/none.clap"));
    assert!(there("", "test/half").contains("names no plug-in"));
    Ok(())
}
#[test]
fn a_block_that_fails_is_no_audio_and_a_crash_ends_the_talk() -> Result<()> {
    let (mut talk, _) = Talk::gain("fail");
    for number in 0..100 {
        let got = audio(talk.run(number)?);
        let failed = got.iter().flatten().all(|x| x.is_nan());
        assert_eq!(failed, number == 59, "{number}");
    }
    assert!(talk.end().contains("failed"));
    let (mut talk, _) = Talk::gain("crash");
    let last = (0..100).find(|&n| talk.run(n).is_err());
    assert_eq!(last, Some(59));
    Ok(())
}
#[test]
fn bro_tools_opens_it_as_any_other() -> Result<()> {
    let mut helper = Helper::new(HELPER);
    helper.env = vec![(ASKED.into(), "late".into())];
    let hosting = Hosting::open(helper, &name(ID, plugin())?, 48_000)?;
    assert!(hosting.insert().outside.is_some());
    assert_eq!(hosting.knobs().len(), 3);
    assert_eq!((hosting.set(7, 9.)?, hosting.set(9, 20.4)?), (1., 20.));
    assert!(hosting.set(11, 1.).is_err() && hosting.set(1, 1.).is_err());
    assert_eq!(hosting.values(), [(7, 1.), (9, 20.)]);
    let e = Hosting::open(Helper::new(HELPER), "clap\nx\n/none.clap", 48_000);
    assert!(e.err().unwrap().to_string().contains("none.clap"));
    Ok(())
}
