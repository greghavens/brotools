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
        // As the system writes it.
        let path = self.folders[0].join(file.split('/').collect::<PathBuf>());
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
    let bad = ["crash", "exit", "hang", "silent"];
    let files = bad.map(|what| room.put(&format!("{what}.clap"), what));
    room.put("z.clap", "org.z");
    let since = Instant::now();
    let (first, opened) = room.scan(Which::New);
    assert!(since.elapsed() < Duration::from_secs(30));
    let wanted = [
        ("crash.clap", "crashed"),
        ("exit.clap", "crashed"),
        ("hang.clap", "hung"),
        ("silent.clap", "crashed"),
        ("z.clap", "org.z"),
    ];
    assert_eq!(ids(&first), wanted);
    assert_eq!(opened.len(), 5);
    let (again, opened) = room.scan(Which::New);
    assert_eq!((&again, opened), (&first, vec![]));
    // Gone for a while it is still remembered, but not offered.
    let away = room.dir.path().join("away");
    fs::rename(&files[0], &away)?;
    let (all, _) = room.scan(Which::New);
    assert_eq!(all.len(), 4);
    fs::rename(&away, &files[0])?;
    assert_eq!(room.scan(Which::New), (first, vec![]));
    assert_eq!(room.scan(Which::Bad).1.len(), 4);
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
    // Neither does one that starts and fails before it turns to the file.
    let before = List::load(&room.store());
    room.helper
        .env
        .push(("BROTOOLS_TEST_UNBORN".into(), "1".into()));
    let e = room.try_scan(Which::All, |_, _, _| true).unwrap_err();
    assert!(e.to_string().contains("does not start"), "{e}");
    assert_eq!(List::load(&room.store()), before);
    room.helper.env.pop();
    // A list that is damaged is made anew, and put aside.
    let all = ["", "{", r#"{"version":1,"entries":7}"#];
    for (n, damaged) in all.into_iter().enumerate() {
        fs::write(room.store(), damaged)?;
        assert_eq!(List::load(&room.store()), List::default());
        assert_eq!(room.scan(Which::New).1, ["a.clap"]);
        // Each has a name of its own, so none replaces the one before.
        let aside = room.dir.path().join(format!("list.json.damaged-{}", n + 1));
        assert_eq!(fs::read_to_string(aside)?, damaged);
    }
    // One that is too large to be read may be whole, and has files to be left alone.
    let whole = room.scan(Which::New).0;
    let large = fs::File::options().write(true).open(room.store())?;
    large.set_len((256 << 20) + 1)?;
    let e = room.try_scan(Which::New, |_, _, _| true).unwrap_err();
    assert!(e.to_string().contains("too large"), "{e}");
    assert_eq!(fs::metadata(room.store())?.len(), (256 << 20) + 1);
    drop((large, whole));
    // One of a newer Bro Tools, or that cannot be read, stays as it is.
    let newer = r#"{"version":99,"what":"nobody knows"}"#;
    fs::write(room.store(), newer)?;
    let e = room.try_scan(Which::New, |_, _, _| true).unwrap_err();
    assert!(e.to_string().contains("newer"));
    assert_eq!(fs::read_to_string(room.store())?, newer);
    fs::remove_file(room.store())?;
    fs::create_dir(room.store())?;
    assert!(room.try_scan(Which::New, |_, _, _| true).is_err());
    assert!(room.store().is_dir());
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
    let place = list.place(&kept).unwrap();
    assert_eq!(place.name(&|| Ok(()))?, name("org.a", &a)?);
    // Whoever has given up does not wait until all of it is read.
    let told = place.name(&|| Err("enough".into())).unwrap_err();
    assert_eq!(told.to_string(), "enough");
    // Another file in its place is not opened under its name.
    room.put("a.clap", "crash");
    assert!(
        place
            .name(&|| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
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
    // One that crashed is known by whatever link leads there.
    room.put("in/a.clap", "crash");
    room.scan(Which::New);
    fs::rename(folder.join("in"), folder.join("out"))?;
    symlink(folder.join("out/a.clap"), folder.join("b.clap"))?;
    let (all, opened) = room.scan(Which::New);
    assert_eq!(ids(&all), [("b.clap", "crashed")]);
    assert_eq!(opened, Vec::<String>::new());
    Ok(())
}
#[test]
fn the_first_folder_comes_first() -> Result<()> {
    let mut room = Room::new();
    let (z, a) = (
        room.put("z/one.clap", "org.a"),
        room.put("a/two.clap", "org.a\n"),
    );
    fs::write(&a, [&fs::read(&a)?[..], b"org.a"].concat())?;
    let own = room.folders[0].clone();
    room.folders = vec![own.join("z"), own.join("a")];
    let list = room.try_scan(Which::New, |_, _, _| true)?;
    let kept = Foreign {
        format: "clap".into(),
        id: "org.a".into(),
        ..Foreign::default()
    };
    for list in [list, List::load(&room.store())] {
        let files = list.found().map(|f| f.1.to_path_buf()).collect::<Vec<_>>();
        assert_eq!(files, [z.clone(), a.clone()]);
        assert_eq!(
            list.place(&kept).unwrap().name(&|| Ok(()))?,
            name("org.a", &z)?
        );
    }
    Ok(())
}
#[test]
fn a_scan_that_stops_early_forgets_nothing_and_vouches_for_nothing() -> Result<()> {
    let room = Room::new();
    let b = room.put("b.clap", "org.b");
    room.put("a.clap", "org.a");
    room.scan(Which::New);
    // Another file by now, and the scan never gets there.
    room.put("b.clap", "crash");
    let list = room.try_scan(Which::New, |_, n, _| n < 1)?;
    assert!(list.cut && list.entries.len() == 2);
    let kept = Foreign {
        format: "clap".into(),
        id: "org.b".into(),
        ..Foreign::default()
    };
    assert!(list.place(&kept).unwrap().name(&|| Ok(())).is_err());
    // One that cannot be read keeps what was known, and is not offered.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        room.put("b.clap", "org.b");
        room.scan(Which::New);
        fs::set_permissions(&b, fs::Permissions::from_mode(0o000))?;
        if fs::File::open(&b).is_err() {
            for which in [Which::New, Which::All] {
                let list = room.try_scan(which, |_, _, _| true)?;
                assert_eq!(list.entries.len(), 2);
                assert!(!list.entries[1].here && list.place(&kept).is_none());
                assert!(matches!(&list.entries[1].outcome, Outcome::Found(_)));
            }
        }
        fs::set_permissions(&b, fs::Permissions::from_mode(0o644))?;
        assert_eq!(room.scan(Which::New).1, Vec::<String>::new());
    }
    let _ = b;
    Ok(())
}
#[test]
fn a_crash_belongs_to_the_file_that_crashed() -> Result<()> {
    let room = Room::new();
    room.put("a.clap", "swap");
    let (all, opened) = room.scan(Which::New);
    // It was another one when it crashed, so that says nothing of either.
    assert_eq!((ids(&all)[0], opened.len()), (("a.clap", "refused"), 1));
    let (all, _) = room.scan(Which::New);
    assert_eq!(ids(&all)[0], ("a.clap", "crashed"));
    Ok(())
}
#[test]
fn the_lock_empties_nothing() -> Result<()> {
    let room = Room::new();
    room.put("a.clap", "org.a");
    let store = room.dir.path().join("list.lock");
    let beside = room.dir.path().join("list.lock.lock");
    fs::write(&beside, "of somebody else")?;
    let scan = Scan {
        helper: &room.helper,
        folders: &room.folders,
        store: &store,
        limit: room.limit,
    };
    let list = scan.run(Which::New, |_, _, _| true)?;
    scan.run(Which::New, |_, _, _| {
        assert!(scan.run(Which::New, |_, _, _| true).is_err());
        assert_eq!(List::load(&store), list);
        true
    })?;
    assert_eq!(List::load(&store), list);
    assert_eq!(fs::read_to_string(&beside)?, "of somebody else");
    Ok(())
}
#[test]
fn nobody_else_can_hold_a_scan_up() -> Result<()> {
    let room = Room::new();
    for n in 0..5 {
        room.put(&format!("{n}.clap"), "holds");
    }
    room.put("many.clap", "many");
    let threads = || fs::read_dir("/proc/self/task").map_or(0, |all| all.count());
    let (before, since) = (threads(), Instant::now());
    let (all, _) = room.scan(Which::New);
    assert!(since.elapsed() < Duration::from_secs(10));
    assert!(ids(&all)[..5].iter().all(|f| f.1 == "org.holds"), "{all:?}");
    assert_eq!(ids(&all)[5].1, "refused");
    // Whoever read there has ended, although the other end is still held.
    let since = Instant::now();
    while threads() > before + 3 {
        assert!(since.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
#[test]
fn what_crashed_is_left_alone_with_a_list_from_before() -> Result<()> {
    let room = Room::new();
    let a = room.put("a.clap", "crash");
    room.put("b.clap", "org.b");
    // For a folder, which only a Mac has, the first version had another number than now.
    // There the size has to do, as it does here.
    let c = room.put("c.clap", "crash");
    let gone = room.folders[0].join("gone.clap");
    let entry = |file: &Path, size: u64, sha256: &str, outcome: &str| {
        serde_json::json!({
            "file": file, "size": size, "sha256": sha256, "here": true,
            "outcome": serde_json::from_str::<serde_json::Value>(outcome).unwrap(),
        })
    };
    let own = brotools_engine::file_sha256(&a).map_err(|e| e.to_string())?;
    let list = serde_json::json!({
        "version": 1,
        "cut": false,
        "entries": [
            entry(&a, fs::metadata(&a)?.len(), &own, r#""crashed""#),
            entry(&room.folders[0].join("b.clap"), 1, "", r#"{"found":[]}"#),
            entry(&c, fs::metadata(&c)?.len(), "another", r#""crashed""#),
            entry(&gone, 5, "gone", r#""hung""#),
        ],
    });
    fs::write(room.store(), list.to_string())?;
    // The window has them at once, and nothing is put aside.
    assert_eq!(List::load(&room.store()).entries.len(), 3);
    for _ in 0..2 {
        let (all, opened) = room.scan(Which::New);
        let wanted = [
            ("a.clap", "crashed"),
            ("b.clap", "org.b"),
            ("c.clap", "crashed"),
        ];
        assert_eq!(ids(&all), wanted);
        assert!(!opened.iter().any(|o| o != "b.clap"), "{opened:?}");
    }
    assert!(!room.dir.path().join("list.json.damaged-1").exists());
    let list = List::load(&room.store());
    let bad = list.entries.iter().filter(|e| e.outcome.is_bad());
    assert_eq!(bad.count(), 3);
    // Whoever asks for them has them opened, and so does a change.
    room.put("a.clap", "org.other");
    assert_eq!(room.scan(Which::New).1, ["a.clap"]);
    assert_eq!(room.scan(Which::Bad).1.len(), 1);
    Ok(())
}
