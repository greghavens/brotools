//! Scans of folders that the tests make. No plug-in of this computer is touched.
use brotools_engine::plugins::Foreign;
use brotools_hosting::{
    Helper, Result,
    clap::name,
    scan::{List, Outcome, Scan, Which},
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The beginning of a library for this computer.
fn head() -> Vec<u8> {
    let mut head = vec![0; 256];
    if cfg!(windows) {
        head[..2].copy_from_slice(b"MZ");
        head[0x3c] = 200;
        head[200..206].copy_from_slice(b"PE\0\0\x64\x86");
    } else if cfg!(target_os = "macos") {
        let own = if cfg!(target_arch = "aarch64") { 12 } else { 7 };
        head[..8].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe, own, 0, 0, 1]);
    } else {
        head[..6].copy_from_slice(b"\x7fELF\x02\x01");
        head[18] = 62;
    }
    head
}
struct Room {
    dir: tempfile::TempDir,
    helper: Helper,
    folders: Vec<PathBuf>,
    limit: Duration,
}
impl Room {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut helper = Helper::new(env!("CARGO_BIN_EXE_brotools-test-helper"));
        let log = dir.path().join("log");
        helper.env = vec![("BROTOOLS_TEST_LOG".into(), log.into())];
        let folders = vec![dir.path().join("own"), dir.path().join("none")];
        fs::create_dir(&folders[0]).unwrap();
        Self {
            dir,
            helper,
            folders,
            limit: Duration::from_secs(20),
        }
    }
    /// A file that does this when it is opened, or else has a plug-in of this id.
    fn put(&self, file: &str, what: &str) -> PathBuf {
        let path = self.folders[0].join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, [&head()[..], b"\n", what.as_bytes()].concat()).unwrap();
        path
    }
    fn store(&self) -> PathBuf {
        self.dir.path().join("list.json")
    }
    fn try_scan(
        &self,
        which: Which,
        each: impl FnMut(&Path, usize, usize) -> bool,
    ) -> Result<List> {
        let scan = Scan {
            helper: &self.helper,
            folders: &self.folders,
            store: &self.store(),
            limit: self.limit,
        };
        scan.run(which, each)
    }
    /// What each file has come to, and which were opened for that.
    fn scan(&self, which: Which) -> (Vec<(String, Outcome)>, Vec<String>) {
        let log = self.dir.path().join("log");
        fs::write(&log, "").unwrap();
        let list = self.try_scan(which, |_, _, _| true).unwrap();
        assert_eq!(List::load(&self.store()), list);
        let opened = fs::read_to_string(&log).unwrap();
        let all = list.entries.into_iter().filter(|e| e.here);
        let short = |file: &str| {
            let file = Path::new(file).strip_prefix(&self.folders[0]).unwrap();
            file.to_string_lossy().replace('\\', "/")
        };
        let all = all.map(|e| (short(&e.file), e.outcome));
        (all.collect(), opened.lines().map(Into::into).collect())
    }
}
fn ids(all: &[(String, Outcome)]) -> Vec<(&str, &str)> {
    let what = |outcome: &Outcome| match outcome {
        Outcome::Found(all) => all[0].id.clone().leak(),
        Outcome::Foreign => "foreign",
        Outcome::Refused(_) => "refused",
        Outcome::Crashed => "crashed",
        Outcome::Hung => "hung",
    };
    all.iter().map(|(f, o)| (&**f, what(o))).collect()
}

#[test]
fn only_what_is_new_is_opened_again() -> Result<()> {
    let room = Room::new();
    room.put("a.clap", "org.a");
    let b = room.put("deep/er/b.CLAP", "org.b");
    room.put("c.clap", "refuse");
    room.put("d.so", "org.d");
    fs::write(room.folders[0].join("e.clap"), "a script")?;
    let (all, opened) = room.scan(Which::New);
    let wanted = [
        ("a.clap", "org.a"),
        ("c.clap", "refused"),
        ("deep/er/b.CLAP", "org.b"),
        ("e.clap", "foreign"),
    ];
    assert_eq!(ids(&all), wanted);
    assert_eq!(all[1].1, Outcome::Refused("not today".into()));
    assert_eq!(opened, ["a.clap", "c.clap", "b.CLAP"]);
    // The next only asks the one that could not.
    let (again, opened) = room.scan(Which::New);
    assert_eq!((again, opened), (all, vec!["c.clap".into()]));
    // One changes, without another size, and one goes.
    room.put("a.clap", "org.z");
    fs::remove_file(&b)?;
    let (all, opened) = room.scan(Which::New);
    assert_eq!(opened, ["a.clap", "c.clap"]);
    assert_eq!(ids(&all)[0], ("a.clap", "org.z"));
    assert_eq!(all.len(), 3);
    assert_eq!(room.scan(Which::All).1, ["a.clap", "c.clap"]);
    Ok(())
}
#[test]
fn a_bad_file_is_opened_once_until_it_changes_or_somebody_asks() -> Result<()> {
    let mut room = Room::new();
    room.limit = Duration::from_secs(3);
    let bad = ["crash", "exit", "flood", "hang", "silent"];
    let files = bad.map(|what| room.put(&format!("{what}.clap"), what));
    room.put("z.clap", "org.z");
    let since = Instant::now();
    let (first, opened) = room.scan(Which::New);
    assert!(since.elapsed() < Duration::from_secs(30));
    let wanted = [
        ("crash.clap", "crashed"),
        ("exit.clap", "crashed"),
        ("flood.clap", "crashed"),
        ("hang.clap", "hung"),
        ("silent.clap", "crashed"),
        ("z.clap", "org.z"),
    ];
    assert_eq!(ids(&first), wanted);
    assert_eq!(opened.len(), 6);
    let (again, opened) = room.scan(Which::New);
    assert_eq!((&again, opened), (&first, vec![]));
    // Gone for a while it is still remembered, but not offered.
    let away = room.dir.path().join("away");
    fs::rename(&files[0], &away)?;
    let (all, _) = room.scan(Which::New);
    assert_eq!(all.len(), 5);
    fs::rename(&away, &files[0])?;
    assert_eq!(room.scan(Which::New), (first, vec![]));
    assert_eq!(room.scan(Which::Bad).1.len(), 5);
    // Somebody asks for one, and only that one is opened.
    assert_eq!(room.scan(Which::Again(&files[1])).1, ["exit.clap"]);
    room.put("crash.clap", "org.crash");
    let (all, opened) = room.scan(Which::New);
    assert_eq!(opened, ["crash.clap"]);
    assert_eq!(ids(&all)[0], ("crash.clap", "org.crash"));
    Ok(())
}
#[test]
fn a_scan_can_stop_and_go_on() -> Result<()> {
    let room = Room::new();
    for n in 0..4 {
        room.put(&format!("{n}.clap"), &format!("org.{n}"));
    }
    room.put("crash.clap", "crash");
    room.scan(Which::New);
    room.put("1.clap", "org.new");
    let mut heard = vec![];
    let list = room.try_scan(Which::New, |file, n, of| {
        heard.push((file.file_name().unwrap().to_owned(), n, of));
        n < 1
    })?;
    assert_eq!(heard, [("0.clap".into(), 0, 5), ("1.clap".into(), 1, 5)]);
    // All that was known still is.
    assert_eq!(list.entries.len(), 5);
    let (all, opened) = room.scan(Which::New);
    assert_eq!((ids(&all)[1], opened.len()), (("1.clap", "org.new"), 1));
    // Two at once do not get in the way of each other.
    let mut other = None;
    room.try_scan(Which::New, |_, _, _| {
        let second = room.try_scan(Which::New, |_, _, _| true);
        other = second.err().map(|e| e.to_string());
        false
    })?;
    assert!(other.unwrap().contains("another window"));
    Ok(())
}
#[test]
fn a_helper_that_does_not_start_blames_no_file() -> Result<()> {
    let mut room = Room::new();
    room.put("a.clap", "org.a");
    let good = std::mem::replace(&mut room.helper, Helper::new("/no/such/helper"));
    let e = room.try_scan(Which::New, |_, _, _| true).unwrap_err();
    assert!(e.to_string().contains("cannot start"));
    assert_eq!(List::load(&room.store()), List::default());
    room.helper = good;
    assert_eq!(room.scan(Which::New).0.len(), 1);
    // A list that is damaged is made anew.
    for damaged in ["", "{", r#"{"version":9,"entries":[],"cut":false}"#] {
        fs::write(room.store(), damaged)?;
        assert_eq!(List::load(&room.store()), List::default());
        assert_eq!(room.scan(Which::New).1, ["a.clap"]);
    }
    Ok(())
}
#[test]
fn a_session_finds_its_plug_in_wherever_it_is() -> Result<()> {
    let room = Room::new();
    let a = room.put("a.clap", "org.a");
    let list = room.try_scan(Which::New, |_, _, _| true)?;
    let mut kept = Foreign {
        format: "clap".into(),
        id: "org.a".into(),
        ..Foreign::default()
    };
    assert_eq!(list.place(&kept), Some(name("org.a", &a)?));
    kept.format = "vst3".into();
    assert_eq!(list.place(&kept), None);
    (kept.format, kept.id) = ("clap".into(), "org.b".into());
    assert_eq!(list.place(&kept), None);
    Ok(())
}
#[cfg(unix)]
#[test]
fn links_and_pipes_do_not_hold_it_up() -> Result<()> {
    use std::os::unix::fs::symlink;
    let room = Room::new();
    let folder = &room.folders[0];
    let a = room.put("in/a.clap", "org.a");
    symlink(folder, folder.join("in/again"))?;
    symlink(&a, folder.join("in/b.clap"))?;
    symlink(folder.join("nowhere"), folder.join("c.clap"))?;
    let made = std::process::Command::new("mkfifo")
        .arg(folder.join("d.clap"))
        .status()?;
    assert!(made.success());
    // The same file is found once, and the pipe is no file.
    let (all, opened) = room.scan(Which::New);
    assert_eq!(ids(&all), [("in/a.clap", "org.a")]);
    assert_eq!(opened, ["a.clap"]);
    Ok(())
}
