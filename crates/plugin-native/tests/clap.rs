//! Real plug-ins in a real helper process. Both are built from this repository.
use brotools_engine::plugins::{Foreign, State};
use brotools_hosting::{
    Helper, Hosting, Plugs, Result,
    clap::{Found, Told, name},
    link::{self, Stream},
    scan::{List, Outcome, Scan, Which},
    wire::{Answer, Ask, BLOCK, Block, Inbox, Kind, Knob, Saved, VERSION, greeted},
};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command},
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
    way: Stream,
    inbox: Inbox,
    log: tempfile::NamedTempFile,
}
impl Talk {
    /// Opens it. Returns its delay, or why not.
    fn open(what: &str, name: &str) -> (Self, std::result::Result<u32, String>) {
        let (talk, ready) = Self::open_with(what, name, &[], None);
        (talk, ready.map(|r| r.0))
    }
    /// The same with controls at these values and a state. Returns its delay, its tail,
    /// how many controls it left out, and the others.
    #[allow(clippy::type_complexity)]
    fn open_with(
        what: &str,
        name: &str,
        values: &[(u32, f64)],
        state: Option<&[u8]>,
    ) -> (
        Self,
        std::result::Result<(u32, u32, u32, Vec<Knob>), String>,
    ) {
        let log = tempfile::NamedTempFile::new().unwrap();
        let mut helper = Helper::new(HELPER);
        helper.env = vec![(ASKED.into(), what.into())];
        helper.log = Some(log.path().into());
        let (child, way) = link::begin(&helper, &[], &|| Ok(())).unwrap();
        let mut talk = Self {
            child,
            way,
            inbox: Inbox::default(),
            log,
        };
        let open = Ask::Open {
            version: VERSION,
            rate: 48_000,
            offline: false,
            keyed: false,
            id: name.into(),
            state: state.map(Into::into),
            values: values.into(),
        };
        open.write(&mut talk.way).unwrap();
        greeted(&mut talk.way).unwrap();
        let ready = match talk.read().unwrap() {
            Answer::Ready {
                latency,
                tail,
                omitted,
                knobs,
                ..
            } => Ok((latency, tail, omitted, knobs)),
            Answer::Refused(why) => Err(why),
            other => panic!("{other:?}"),
        };
        (talk, ready)
    }
    fn read(&mut self) -> Result<Answer> {
        self.inbox.read(&mut self.way)
    }
    fn ask(&mut self, ask: &Ask) {
        ask.write(&mut self.way).unwrap();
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
        Ask::Audio(block).write(&mut self.way)?;
        self.read()
    }
    /// The same, passing over all that it says by itself. Returns that as well.
    fn play(&mut self, number: u64) -> Result<(Answer, Vec<Answer>)> {
        let mut said = vec![];
        let mut next = self.run(number)?;
        while !matches!(
            next,
            Answer::Audio(_) | Answer::Refused(_) | Answer::Latency(_)
        ) {
            said.push(next);
            next = self.read()?;
        }
        Ok((next, said))
    }
    /// Ends it, and returns what it printed.
    fn end(mut self) -> String {
        self.way.cut();
        let since = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(since.elapsed() < Duration::from_secs(10), "it does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::read_to_string(self.log.path()).unwrap()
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

/// What the helper says of a file.
fn told(file: &Path) -> Result<Told> {
    let args = ["--list".as_ref(), file.as_os_str()];
    let (mut child, mut way) = link::begin(&Helper::new(HELPER), &args, &|| Ok(()))?;
    greeted(&mut way)?;
    std::io::Write::write_all(&mut way, &[0])?;
    let answer = Inbox::default().read(&mut way);
    child.wait()?;
    match answer? {
        Answer::Told(all) => Ok(serde_json::from_slice(&all)?),
        other => panic!("{other:?}"),
    }
}
#[test]
fn a_file_tells_what_it_has() -> Result<()> {
    let gain = Found {
        id: ID.into(),
        name: "Test Gain".into(),
        vendor: "Bro Tools".into(),
        version: "1.2".into(),
        instrument: false,
        not: None,
    };
    assert_eq!(told(plugin())?, Told::Found(vec![gain]));
    let dir = tempfile::tempdir()?;
    let other = dir.path().join("other.clap");
    std::fs::write(&other, "no plug-in")?;
    for wrong in [&other, &dir.path().join("none.clap"), &dir.path().into()] {
        assert!(matches!(told(wrong)?, Told::Refused(why) if !why.is_empty()));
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
    // One of them is not there, one only shows something, and one is far too large.
    let values = [(9, 48.4), (77, 1.), (11, 1.), (7, 9.)];
    let (mut talk, ready) = Talk::open_with("", &own, &values, None);
    let (late, tail, omitted, knobs) = ready?;
    // Its delay is that of the value it begins with.
    assert_eq!((late, tail), (48, 100));
    let knob = |id, name: &str, most, now, start, kind| Knob {
        id,
        name: name.into(),
        group: "Main/Sound".into(),
        least: 0.,
        most,
        start,
        now,
        kind,
        words: Default::default(),
    };
    let [mut auto, mut steps, mut shows] = [Kind::default(); 3];
    (auto.automated, steps.steps, shows.shows) = (true, true, true);
    // One with numbers that make no sense is left out, and one that has the number of
    // another.
    let all = [
        knob(7, "Level", 1., 1., 0.5, auto),
        knob(9, "Late", 100., 0., 0., steps),
        knob(11, "Shows", 1., 0., 0., shows),
        knob(20, "Program", 16., 0., 0., steps),
    ];
    assert_eq!((omitted, &knobs[..]), (2, &all[..]));
    // Set ahead of a block, it counts from its first frame on.
    let mut level = 1.;
    for number in 0..20u64 {
        if number % 5 == 4 {
            level /= 2.;
            talk.ask(&Ask::Set(7, level, 1));
            // Nobody has these, and nothing comes of it.
            talk.ask(&Ask::Set(12_345, 1., 1));
            talk.ask(&Ask::Set(u32::MAX, 1., 1));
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
fn one_control_that_sets_another_counts_in_its_order() -> Result<()> {
    let own = name(ID, plugin())?;
    // A program sets the level: here first the program, and there the level.
    for (values, part) in [([(20, 8.), (7, 0.25)], 0.25), ([(7, 0.25), (20, 8.)], 0.5)] {
        let (mut talk, ready) = Talk::open_with("", &own, &values, None);
        ready?;
        assert_eq!(audio(talk.run(0)?)[9], sample(0, 9).map(|x| x * part));
        // The same with edits ahead of one block, also of one control twice.
        talk.ask(&Ask::Set(7, 1., 1));
        for (id, value) in values {
            talk.ask(&Ask::Set(id, value, 1));
        }
        assert_eq!(audio(talk.run(1)?)[9], sample(1, 9).map(|x| x * part));
        talk.end();
    }
    Ok(())
}
#[test]
fn what_it_moves_and_renews_by_itself_is_told() -> Result<()> {
    let (mut talk, _) = Talk::gain("moves");
    let mut said = vec![];
    for number in 0..100 {
        said.extend(talk.play(number)?.1);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(said.contains(&Answer::Moved(7, 0.125, 0)), "{said:?}");
    assert!(said.contains(&Answer::Tail(4_800)), "{said:?}");
    // It did not say that its state is another one, but it is.
    let state = state(8_192, 0);
    assert!(
        said.contains(&Answer::Saved(0, Saved::State(state.into()))),
        "{said:?}"
    );
    talk.end();
    let (mut talk, _) = Talk::gain("rescan");
    let mut said = vec![];
    for number in 0..200 {
        said.extend(talk.play(number)?.1);
        std::thread::sleep(Duration::from_micros(200));
    }
    assert!(said.contains(&Answer::Moved(7, 0.25, 0)), "{said:?}");
    let knobs = said.iter().find_map(|a| match a {
        Answer::Knobs(knobs) => Some(knobs),
        _ => None,
    });
    let knobs = knobs.expect("no new list");
    assert_eq!((knobs[0].most, knobs[0].now), (0.5, 0.25));
    // From here on the new list is the rule.
    talk.ask(&Ask::Set(7, 1., 1));
    let got = audio(talk.play(200)?.0);
    assert_eq!(got[9], sample(200, 9).map(|x| x / 2.));
    talk.end();
    Ok(())
}
#[test]
fn it_has_to_be_clear_which_port_the_track_goes_through() -> Result<()> {
    let own = name(ID, plugin())?;
    for (what, why) in [("two", "2 of its 2"), ("none", "0 of its 2")] {
        let (talk, ready) = Talk::open(what, &own);
        assert!(ready.unwrap_err().contains(why), "{what}");
        talk.end();
    }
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
    talk.ask(&Ask::Audio(block));
    let got = audio(talk.read()?);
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
    let dir = tempfile::tempdir()?;
    let none = dir.path().join("none.clap");
    assert!(there("", &name(ID, &none)?).contains("none.clap"));
    assert!(there("", "test/half").contains("names no plug-in"));
    Ok(())
}
#[test]
fn a_block_that_fails_is_no_audio_and_a_crash_ends_the_talk() -> Result<()> {
    let (mut talk, _) = Talk::gain("fail");
    for number in 0..100 {
        if number == 59 {
            // It has this with the block that fails, and not once more with the next.
            talk.ask(&Ask::Set(20, 16., 1));
        }
        if number == 60 {
            talk.ask(&Ask::Set(7, 0.25, 1));
        }
        let got = audio(talk.run(number)?);
        let failed = got.iter().flatten().all(|x| x.is_nan());
        assert_eq!(failed, number == 59, "{number}");
        if number > 59 {
            assert_eq!(got[9], sample(number, 9).map(|x| x / 4.));
        }
    }
    assert!(talk.end().contains("failed"));
    let (mut talk, _) = Talk::gain("crash");
    let last = (0..100).find(|&n| talk.run(n).is_err());
    assert_eq!(last, Some(59));
    Ok(())
}
#[test]
fn one_that_cannot_go_on_says_so_and_ends() -> Result<()> {
    // One fails with every block, and one does not start again as it has asked for.
    for (what, wanted) in [("ever", "it fails all the time"), ("restart,stuck", "")] {
        let (mut talk, _) = Talk::gain(what);
        let mut number = 0;
        let why = loop {
            match talk.play(number)?.0 {
                Answer::Audio(_) => number += 1,
                Answer::Refused(why) => break why,
                other => panic!("{what}: {other:?}"),
            }
            assert!(number < 200, "{what} goes on");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(!why.is_empty() && why.contains(wanted), "{what}: {why}");
        talk.end();
    }
    Ok(())
}
#[test]
fn bro_tools_opens_it_as_any_other() -> Result<()> {
    for net in [false, true] {
        let mut helper = Helper::new(HELPER);
        (helper.env, helper.net) = (vec![(ASKED.into(), "late".into())], net);
        let hosting = Hosting::open(helper, &name(ID, plugin())?, 48_000)?;
        assert!(hosting.insert().outside.is_some());
        assert_eq!(hosting.knobs().len(), 4);
        assert_eq!((hosting.set(7, 9.)?, hosting.set(9, 20.4)?), (1., 20.));
        assert!(hosting.set(11, 1.).is_err() && hosting.set(1, 1.).is_err());
        assert_eq!(hosting.values(), [(7, 1.), (9, 20.)]);
        assert!(hosting.left_out().unwrap().starts_with("2 of its controls"));
    }
    let dir = tempfile::tempdir()?;
    let none = name("x", &dir.path().join("none.clap"))?;
    let e = Hosting::open(Helper::new(HELPER), &none, 48_000);
    assert!(e.err().unwrap().to_string().contains("none.clap"));
    Ok(())
}
/// A state of the plug-in for tests: how loud, of 65,536, and what it has learnt.
fn state(level: u32, learnt: u32) -> Vec<u8> {
    [&b"gain"[..], &level.to_le_bytes(), &learnt.to_le_bytes()].concat()
}
impl Talk {
    /// Asks for its state, and passes over all else meanwhile.
    fn save(&mut self, number: u64) -> Result<Saved> {
        self.ask(&Ask::Save(number));
        loop {
            match self.read()? {
                Answer::Saved(n, saved) if n == number => return Ok(saved),
                Answer::Refused(why) => panic!("{why}"),
                _ => {}
            }
        }
    }
}
#[test]
fn a_state_goes_to_another_helper_as_it_was() -> Result<()> {
    let own = name(ID, plugin())?;
    let (mut talk, _) = Talk::gain("");
    assert_eq!(talk.save(1)?, Saved::State(state(32_768, 0).into()));
    talk.ask(&Ask::Set(7, 0.25, 1));
    talk.run(0)?;
    let saved = Saved::State(state(16_384, 0).into());
    assert_eq!(talk.save(2)?, saved);
    talk.end();
    // What is set counts more than the state, whatever the state says of it.
    let kept = state(8_192, 77);
    for (values, level) in [(&[][..], 8_192), (&[(7, 1.)], 65_536)] {
        let (mut talk, ready) = Talk::open_with("", &own, values, Some(&kept));
        // The list tells where it stands, and not where it would without a state.
        assert_eq!(ready?.3[0].now, f64::from(level) / 65_536.);
        let part = level as f32 / 65_536.;
        let got = audio(talk.run(0)?);
        assert_eq!(got[9], sample(0, 9).map(|x| x * part));
        assert_eq!(talk.save(1)?, Saved::State(state(level, 77).into()));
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
fn what_it_learns_is_said_by_itself_and_at_the_end() -> Result<()> {
    let (mut talk, _) = Talk::gain("learn");
    talk.run(0)?;
    // It is called on the main thread, changes there, and says so.
    let told = Answer::Saved(0, Saved::State(state(32_768, 3).into()));
    assert_eq!(talk.read()?, told);
    talk.ask(&Ask::Set(7, 1., 1));
    talk.run(1)?;
    talk.ask(&Ask::End);
    let last = Answer::Saved(0, Saved::State(state(65_536, 3).into()));
    assert_eq!((talk.read()?, talk.read()?), (last, Answer::Done));
    talk.end();
    Ok(())
}
#[test]
fn another_delay_after_an_edit_takes_another_opening() -> Result<()> {
    // Its control for the delay only counts as it starts.
    let own = name(ID, plugin())?;
    let hosting = Hosting::open(Helper::new(HELPER), &own, 48_000)?;
    hosting.set(9, 48.)?;
    let since = Instant::now();
    let mut kept = Foreign {
        format: "clap".into(),
        ..Foreign::default()
    };
    // One that has it is prepared once the control rests, and tells of the delay.
    std::thread::sleep(Duration::from_millis(400));
    while !hosting.is_outdated() {
        assert!(since.elapsed() < Duration::from_secs(10));
        hosting.tend();
        std::thread::sleep(Duration::from_millis(20));
    }
    hosting.keep_in(&mut kept);
    let late = brotools_engine::plugins::Host::latency(&*hosting);
    let next = Hosting::open_kept(Helper::new(HELPER), &own, 48_000, &kept)?;
    assert_eq!(brotools_engine::plugins::Host::latency(&*next), late + 48);
    Ok(())
}
#[test]
fn a_scan_outlives_what_it_finds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("plug-ins");
    std::fs::create_dir(&folder)?;
    for file in ["a.clap", "crash.clap", "hang.clap", "z.clap"] {
        // The same contents would be the same plug-in, whatever its name.
        let all = [&std::fs::read(plugin())?[..], file.as_bytes()].concat();
        std::fs::write(folder.join(file), all)?;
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
    let place = place.name(&|| Ok(()))?;
    assert_eq!(place, name(ID, &folder.join("a.clap"))?);
    let hosting = Hosting::open_kept(helper.clone(), &place, 48_000, &kept)?;
    let before = kept.clone();
    hosting.keep_in(&mut kept);
    assert_eq!(kept, before);
    Ok(())
}
/// A session can be there before the first search has ended.
#[test]
fn what_is_found_later_opens_by_itself() -> Result<()> {
    use brotools_engine::{MediaPool, Session, plugins::Insert};
    let dir = tempfile::tempdir()?;
    let (folder, file) = (dir.path().join("plug-ins"), dir.path().join("a.wav"));
    std::fs::create_dir(&folder)?;
    std::fs::copy(plugin(), folder.join("a.clap"))?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&file, spec)?;
    wav.write_sample(0_i16)?;
    wav.finalize()?;
    let helper = Helper::new(HELPER);
    let list = Scan {
        helper: &helper,
        folders: std::slice::from_ref(&folder),
        store: &dir.path().join("list.json"),
        limit: Duration::from_secs(5),
    }
    .run(Which::New, |_, _, _| true)?;
    let path = dir.path().join("Song.brotools");
    // The search ends once that is told, or while the plug-in is still looked for.
    for waits in [true, false] {
        let mut doc = Session::stems(&path, std::slice::from_ref(&file)).unwrap();
        doc.tracks[0].inserts = vec![Insert {
            foreign: Some(Foreign {
                format: "clap".into(),
                id: ID.into(),
                ..Foreign::default()
            }),
            ..Insert::default()
        }];
        let plugs = Plugs::new(helper.clone(), List::default());
        plugs.settle(&mut doc, None);
        let mut pool = MediaPool::default();
        pool.hosts = Some(std::sync::Arc::new(plugs.clone()));
        doc.audition(&path, &mut pool).unwrap();
        let own = doc.tracks[0].inserts[0].foreign.as_ref().unwrap().instance;
        let since = Instant::now();
        let until = |done: &dyn Fn() -> bool| {
            while !done() {
                assert!(since.elapsed() < Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        if waits {
            until(&|| !plugs.is_opening(own));
            assert!(plugs.trouble(own).unwrap().contains("not on this computer"));
        }
        plugs.set_list(list.clone());
        until(&|| plugs.hosting(own).is_some());
    }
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
        let made = doc.bounce_file(&path, &mut pool, &out, None);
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
