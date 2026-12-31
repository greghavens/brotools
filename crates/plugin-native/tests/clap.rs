//! Real plug-ins in a real helper process. Both are built from this repository.
use brotools_engine::plugins::{Foreign, State};
use brotools_hosting::{
    Helper, Hosting, Plugs, Result,
    clap::{Found, Told, name},
    scan::{List, Outcome, Scan, Which},
    wire::{Answer, Ask, BLOCK, Block, Kind, Knob, Saved, VERSION, greeted},
};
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
        Self::open_with(what, name, values, None)
    }
    fn open_with(
        what: &str,
        name: &str,
        values: &[(u32, f64)],
        state: Option<&[u8]>,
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
            state: state.map(Into::into),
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
    let all = serde_json::from_slice::<Told>(&out.stdout)?;
    let gain = Found {
        id: ID.into(),
        name: "Test Gain".into(),
        vendor: "Bro Tools".into(),
        version: "1.2".into(),
        instrument: false,
    };
    assert_eq!(all, Told::Found(vec![gain]));
    let dir = tempfile::tempdir()?;
    let other = dir.path().join("other.clap");
    std::fs::write(&other, "no plug-in")?;
    for wrong in [&other, &dir.path().join("none.clap"), &dir.path().into()] {
        let out = Command::new(HELPER).arg("--list").arg(wrong).output()?;
        assert_eq!(out.status.code(), Some(1));
        let told = serde_json::from_slice::<Told>(&out.stdout)?;
        assert!(matches!(told, Told::Refused(why) if !why.is_empty()));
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
        now: match id {
            7 => 1.,
            _ => start,
        },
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
/// A state of the plug-in for tests: how loud, of 65,536, and what it has learnt.
fn state(level: u32, learnt: u32) -> Vec<u8> {
    [&b"gain"[..], &level.to_le_bytes(), &learnt.to_le_bytes()].concat()
}
impl Talk {
    /// Asks for its state, and passes over the audio meanwhile.
    fn save(&mut self, number: u64) -> Result<Saved> {
        Ask::Save(number).write(self.to.as_mut().unwrap())?;
        loop {
            match Answer::read(&mut self.from)? {
                Answer::Saved(n, saved) if n == number => return Ok(saved),
                Answer::Saved(0, _) | Answer::Audio(_) => {}
                other => panic!("{other:?}"),
            }
        }
    }
}
#[test]
fn a_state_goes_to_another_helper_as_it_was() -> Result<()> {
    let own = name(ID, plugin())?;
    let (mut talk, _) = Talk::gain("");
    assert_eq!(talk.save(1)?, Saved::State(state(32_768, 0).into()));
    Ask::Set(7, 0.25).write(talk.to.as_mut().unwrap())?;
    talk.run(0)?;
    let saved = Saved::State(state(16_384, 0).into());
    assert_eq!(talk.save(2)?, saved);
    talk.end();
    // What is set counts more than the state, whatever the state says of it.
    let kept = state(8_192, 77);
    for (values, level) in [(&[][..], 8_192), (&[(7, 1.)], 65_536)] {
        let (mut talk, ready) = Talk::open_with("", &own, values, Some(&kept));
        ready?;
        let part = level as f32 / 65_536.;
        let got = audio(talk.run(0)?);
        assert_eq!(got[9], sample(0, 9).map(|x| x * part));
        assert_eq!(talk.save(1)?, Saved::State(state(level, 77).into()));
        // While it plays it takes another one too.
        Ask::Load(state(4_096, 5).into()).write(talk.to.as_mut().unwrap())?;
        let got = audio(talk.run(1)?);
        assert_eq!(got[9], sample(1, 9).map(|x| x / 16.));
        assert_eq!(talk.save(2)?, Saved::State(state(4_096, 5).into()));
        talk.end();
    }
    // It refuses what is not its own, instead of starting without it.
    for wrong in [&b""[..], b"pain1234", &[7; 100_000]] {
        let (talk, ready) = Talk::open_with("", &own, &[], Some(wrong));
        assert!(ready.unwrap_err().contains("load plugin state"));
        talk.end();
    }
    let (talk, ready) = Talk::open_with("forgets", &own, &[], Some(&kept));
    assert!(ready.unwrap_err().contains("takes back no state"));
    talk.end();
    Ok(())
}
#[test]
fn a_state_that_cannot_be_said_is_told() -> Result<()> {
    let (mut talk, _) = Talk::gain("forgets");
    assert_eq!(talk.save(1)?, Saved::Nothing);
    talk.end();
    // The second never stops, and says that all is well when nobody takes more.
    for (what, wanted) in [("full", "save plugin state"), ("huge", "too large")] {
        let (mut talk, _) = Talk::gain(what);
        match talk.save(1)? {
            Saved::Failed(why) => assert!(why.contains(wanted), "{why}"),
            other => panic!("{other:?}"),
        }
        audio(talk.run(0)?);
        talk.end();
    }
    Ok(())
}
#[test]
fn what_it_learns_is_said_by_itself() -> Result<()> {
    let (mut talk, _) = Talk::gain("learn");
    talk.run(0)?;
    // It is called on the main thread, changes there, and says so.
    let told = Answer::Saved(0, Saved::State(state(32_768, 3).into()));
    assert_eq!(Answer::read(&mut talk.from)?, told);
    talk.end();
    Ok(())
}
#[test]
fn a_scan_outlives_what_it_finds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("plug-ins");
    std::fs::create_dir(&folder)?;
    for file in ["a.clap", "crash.clap", "hang.clap", "z.clap"] {
        std::fs::copy(plugin(), folder.join(file))?;
    }
    let store = dir.path().join("list.json");
    let helper = Helper::new(HELPER);
    let scan = Scan {
        helper: &helper,
        folders: std::slice::from_ref(&folder),
        store: &store,
        limit: Duration::from_secs(5),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let outcomes = list.entries.iter().map(|e| &e.outcome).collect::<Vec<_>>();
    let [
        Outcome::Found(a),
        Outcome::Crashed,
        Outcome::Hung,
        Outcome::Found(z),
    ] = outcomes[..]
    else {
        panic!("{outcomes:?}");
    };
    assert!(a == z && a[0].id == ID);
    assert_eq!(List::load(&store), list);
    // What a session keeps leads to it.
    let mut kept = Foreign {
        format: "clap".into(),
        id: ID.into(),
        state: Some(State(state(16_384, 9).into())),
        ..Foreign::default()
    };
    let place = list.place(&kept).unwrap();
    assert_eq!(place, name(ID, &folder.join("a.clap"))?);
    let hosting = Hosting::open_kept(helper.clone(), &place, 48_000, &kept)?;
    let before = kept.clone();
    hosting.keep_in(&mut kept);
    assert_eq!(kept, before);
    Ok(())
}
#[test]
fn a_file_has_the_real_plug_in_in_it_or_is_not_written() -> Result<()> {
    use brotools_engine::{MediaPool, Session, plugins::Insert};
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("plug-ins");
    std::fs::create_dir(&folder)?;
    std::fs::copy(plugin(), folder.join("a.clap"))?;
    let store = dir.path().join("list.json");
    let mut helper = Helper::new(HELPER);
    let scan = Scan {
        helper: &helper,
        folders: std::slice::from_ref(&folder),
        store: &store,
        limit: Duration::from_secs(20),
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    let wav = dir.path().join("Voice.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut file = hound::WavWriter::create(&wav, spec)?;
    for x in (0..20_000).flat_map(|n| sample(0, n)) {
        file.write_sample(x)?;
    }
    file.finalize()?;
    let path = dir.path().join("Room.brotools");
    let plain = |e: Box<dyn std::error::Error>| e.to_string();
    let mut doc = Session::stems(&path, &[wav]).map_err(plain)?;
    doc.tracks[0].inserts = vec![Insert {
        foreign: Some(Foreign {
            format: "clap".into(),
            id: ID.into(),
            name: "Gain".into(),
            values: [(7, 0.25)].into(),
            ..Foreign::default()
        }),
        ..Insert::default()
    }];
    for (what, why) in [("late", None), ("crash", Some("Gain on Voice crashed"))] {
        helper.env = vec![(ASKED.into(), what.into())];
        let mut pool = MediaPool::default();
        pool.hosts = Some(std::sync::Arc::new(Plugs::new(
            helper.clone(),
            list.clone(),
        )));
        let out = dir.path().join(format!("{what}.wav"));
        let made = doc.printer(&path, &mut pool).and_then(|p| p.bounce(&out));
        assert_eq!(made.err().map(|e| e.to_string()).as_deref(), why);
        assert_eq!(out.exists(), why.is_none());
        if why.is_none() {
            let all = hound::WavReader::open(&out)?.into_samples::<f32>();
            let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
            for (n, x) in all.as_chunks::<2>().0.iter().take(20_000).enumerate() {
                let wanted = sample(0, n).map(|x| x / 4.);
                let near = (0..2).all(|c| (x[c] - wanted[c]).abs() < 1e-6);
                assert!(near, "{n} {x:?}");
            }
        }
    }
    Ok(())
}
