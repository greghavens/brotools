//! Plug-ins of a session in everything that is written to files, and in a session
//! that is open for a while.
use brotools_engine::{
    Bounce, Commit, CommitSource, Depth, Format, MediaPool, MixSource, Mixdown, Result, Session,
    Watch,
    plugins::{Foreign, Insert, State as PluginState, Use},
};
use brotools_hosting::{Frame, Helper, LEVEL, Plugs, Told};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const RATE: u32 = 48_000;
const LONG: usize = 20_000;

fn plugs() -> Plugs {
    let helper = Helper::new(env!("CARGO_BIN_EXE_brotools-test-helper"));
    Plugs::for_tests(helper)
}
fn echo(id: &str) -> Insert {
    Insert {
        foreign: Some(Foreign {
            format: "test".into(),
            id: id.into(),
            name: "Echo".into(),
            ..Foreign::default()
        }),
        ..Insert::default()
    }
}
fn kept(doc: &Session, track: usize) -> &Foreign {
    doc.tracks[track].inserts[0].foreign.as_ref().unwrap()
}
struct Room {
    dir: tempfile::TempDir,
    path: PathBuf,
    doc: Session,
    pool: MediaPool,
    plugs: Plugs,
}
impl Room {
    /// Two tracks with the same steady sound, never close to zero.
    fn new(ids: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let files = ["One", "Two"].map(|name| {
            let file = dir.path().join(format!("{name}.wav"));
            let mut wav = hound::WavWriter::create(&file, spec).unwrap();
            for x in music().iter().flatten() {
                wav.write_sample(*x).unwrap();
            }
            wav.finalize().unwrap();
            file
        });
        let path = dir.path().join("Room.brotools");
        let mut doc = Session::stems(&path, &files).unwrap();
        for (track, id) in doc.tracks.iter_mut().zip(ids) {
            track.inserts = vec![echo(id)];
        }
        let plugs = plugs();
        plugs.settle(&mut doc, None);
        let mut pool = MediaPool::default();
        pool.hosts = Some(Arc::new(plugs.clone()));
        Self {
            dir,
            path,
            doc,
            pool,
            plugs,
        }
    }
    /// Every way to write the first track into files. Returns those.
    fn ways(&mut self) -> Vec<(&'static str, Result<Vec<PathBuf>>)> {
        let out = self.dir.path().join("Out");
        std::fs::create_dir_all(&out).unwrap();
        let (path, pool, watch) = (&self.path, &mut self.pool, Watch::default());
        let none = Default::default();
        let mut doc = self.doc.clone();
        doc.tracks[1].mute = true;
        let mix = Mixdown {
            sources: vec![MixSource::Master],
            range: None,
            name: "Mix".into(),
            folder: out.clone(),
            format: Format::Interleaved,
            depth: Depth::Float,
            flac: false,
            stems: false,
            rate: None,
        };
        let bounce = Bounce {
            tracks: [0].into(),
            range: None,
            volume: false,
            pan: false,
            name: "Track".into(),
            folder: out.clone(),
            format: Format::Interleaved,
            depth: Depth::Float,
            flac: false,
        };
        let commit = Commit {
            tracks: [0].into(),
            up_to: None,
            range: None,
            consolidate: true,
            volume: false,
            pan: false,
            sends: true,
            groups: true,
            after_last: false,
            source: CommitSource::Mute,
        };
        let whole = |r: Result<Vec<brotools_engine::NewFile>>| {
            r.map(|all| all.iter().map(|f| f.to_path_buf()).collect::<Vec<_>>())
        };
        let mut frozen = doc.clone();
        let mut committed = doc.clone();
        let stems = out.join("Stems");
        let range = out.join("Range.wav");
        let all = out.join("All.wav");
        vec![
            (
                "mix",
                whole(doc.bounce_mix(path, pool, &mix, &none, &watch)),
            ),
            (
                "track",
                whole(doc.bounce_tracks(path, pool, &bounce, &none, &watch)),
            ),
            (
                "commit",
                whole(
                    committed
                        .commit_tracks(path, pool, &commit, &none, &watch)
                        .map(|c| c.files),
                ),
            ),
            (
                "freeze",
                whole(frozen.freeze_tracks(path, pool, &[(0, None)], &none, &watch)),
            ),
            (
                "stems",
                doc.print_stems(path, &stems, None, pool)
                    .map(|_| vec![stems.join("Audio/000001.wav")]),
            ),
            (
                "range",
                doc.bounce_file(path, pool, &range, Some(0..LONG as u64))
                    .map(|()| vec![range.clone()]),
            ),
            (
                "all",
                doc.bounce_file(path, pool, &all, None)
                    .map(|()| vec![all.clone()]),
            ),
        ]
    }
    fn files(&self) -> usize {
        let count = |p: &str| {
            let all = std::fs::read_dir(self.dir.path().join(p));
            all.map_or(0, |all| all.count())
        };
        count(".") + count("Out") + count("Rendered Files")
    }
    /// Waits until there is news of a plug-in.
    fn news(&mut self) -> Told {
        let since = Instant::now();
        loop {
            let told = self.plugs.poll(&self.doc);
            if told.anew {
                return told;
            }
            assert!(since.elapsed() < Duration::from_secs(30), "no news");
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn player(&mut self) -> brotools_engine::Player {
        self.pool.how = Use::Play;
        let mut player = self.doc.compile(&self.path, &mut self.pool).unwrap();
        self.pool.how = Use::Look;
        player.play();
        player
    }
}
fn music() -> Vec<Frame> {
    let mut seed = 7u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        0.1 + (seed >> 16) as f32 / 65_536. * 0.4
    };
    (0..LONG).map(|_| [next(), next()]).collect()
}
fn read(file: &Path) -> Vec<Frame> {
    let mut wav = hound::WavReader::open(file).unwrap();
    let all = wav.samples::<f32>().map(|x| x.unwrap()).collect::<Vec<_>>();
    all.as_chunks::<2>().0.to_vec()
}
/// Plays as fast as a device would, or a little slower.
fn play(player: &mut brotools_engine::Player, frames: usize) -> Vec<Frame> {
    let mut out = vec![[0.; 2]; frames];
    for part in out.chunks_mut(256) {
        player.render(part);
        thread::sleep(Duration::from_millis(8));
    }
    out
}

#[test]
fn every_file_has_the_plug_in_in_it() {
    for id in ["test/half", "test/late/1000", "test/slow/5/700"] {
        let mut room = Room::new(&[id]);
        for (way, files) in room.ways() {
            let files = files.unwrap_or_else(|e| panic!("{id} {way}: {e}"));
            let got = read(&files[0]);
            assert!(got.len() >= LONG, "{id} {way} {}", got.len());
            for (n, (x, m)) in got.iter().zip(music()).enumerate() {
                let near = (0..2).all(|c| (x[c] - m[c] / 2.).abs() < 1e-6);
                assert!(near, "{id} {way} {n}: {x:?} {m:?}");
            }
        }
    }
}
#[test]
fn a_file_without_the_plug_in_is_never_written() {
    for (id, why) in [
        ("test/crash/20", "crashed"),
        ("test/nonsense/20", "returned no audio"),
        ("test/shift/20/64", "changed its delay"),
        ("test/stillborn", "cannot be opened"),
        ("test/none", "cannot be opened"),
    ] {
        let mut room = Room::new(&[id]);
        let before = room.files();
        for (way, files) in room.ways() {
            let told = files.err().unwrap_or_else(|| panic!("{id} {way}"));
            let told = told.to_string();
            assert!(told.starts_with("Echo on One "), "{id} {way}: {told}");
            assert!(told.contains(why), "{id} {way}: {told}");
        }
        // The two folders are there, and nothing is in them.
        let empty = ["Out", "Rendered Files"].map(|f| room.dir.path().join(f));
        let made = empty.iter().filter(|f| f.is_dir()).count();
        assert_eq!(room.files(), before + made, "{id}");
    }
    // Nor without anybody who could open it.
    let mut room = Room::new(&["test/half"]);
    room.pool.hosts = None;
    for (way, files) in room.ways() {
        let told = files.err().unwrap().to_string();
        assert!(told.contains("is not available here"), "{way}: {told}");
    }
}
#[test]
fn one_that_hangs_ends_the_render_in_time() {
    let mut room = Room::new(&["test/hang/20"]);
    let since = Instant::now();
    let player = room.doc.printer(&room.path, &mut room.pool).unwrap();
    let file = room.dir.path().join("Out.wav");
    let told = player.bounce(&file).unwrap_err().to_string();
    assert_eq!(told, "Echo on One does not answer");
    assert!(since.elapsed() < Duration::from_secs(15) && !file.exists());
}
#[test]
fn only_what_is_heard_in_a_file_can_fail_it() -> Result<()> {
    // The other track has nothing to do with a freeze of this one.
    let mut room = Room::new(&["test/half", "test/none"]);
    let ways = room.ways();
    for (way, files) in ways {
        let alone = ["track", "commit", "freeze"].contains(&way);
        assert_eq!(files.is_ok(), alone, "{way}");
    }
    // What is bypassed leaves nothing out.
    let mut room = Room::new(&["test/none"]);
    room.doc.tracks[0].inserts[0].bypass = true;
    let (_, files) = room.ways().swap_remove(0);
    assert_eq!(read(&files?[0])[..LONG], music());
    // One that is frozen is in the audio, whatever becomes of it.
    let mut room = Room::new(&["test/half"]);
    let none = Default::default();
    let tracks = [(0, None)];
    let watch = Watch::default();
    room.doc
        .freeze_tracks(&room.path, &mut room.pool, &tracks, &none, &watch)?;
    room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap().id = "test/none".into();
    let (_, files) = room.ways().swap_remove(0);
    let got = read(&files?[0]);
    assert!((got[99][0] - music()[99][0] / 2.).abs() < 1e-6);
    Ok(())
}
#[test]
fn a_player_to_listen_to_writes_no_file() -> Result<()> {
    let mut room = Room::new(&["test/half"]);
    let file = room.dir.path().join("Out.wav");
    for how in [Use::Look, Use::Play] {
        room.pool.how = how;
        for _ in 0..2 {
            let player = room.doc.compile(&room.path, &mut room.pool)?;
            assert!(player.bounce(&file).is_err() && !file.exists());
        }
        if how == Use::Look {
            assert_eq!(room.news().now, Vec::<String>::new());
        }
    }
    Ok(())
}
#[test]
fn a_file_waits_for_what_rings_on() -> Result<()> {
    let mut room = Room::new(&["test/ring/4800"]);
    let (_, files) = room.ways().swap_remove(0);
    let long = read(&files?[0]).len();
    assert!((LONG + 4800..LONG + 6000).contains(&long), "{long}");
    Ok(())
}
#[test]
fn an_open_session_plays_its_plug_ins_and_follows_undo() {
    let mut room = Room::new(&["test/half"]);
    let instance = kept(&room.doc, 0).instance;
    assert_ne!(instance, 0);
    // The first look opens it, and does not wait.
    let since = Instant::now();
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    assert!(since.elapsed() < Duration::from_secs(1));
    room.news();
    let hosting = room.plugs.hosting(instance).unwrap();
    // Nothing starts that nobody hears.
    let quiet = room.doc.audition(&room.path, &mut room.pool).unwrap();
    assert!(hosting.statuses().is_empty());
    let mut player = room.player();
    assert_eq!(quiet.latency(), player.latency());
    assert_eq!(hosting.statuses().len(), 1);
    room.doc.tracks[1].mute = true;
    player.mixer().set(1, &room.doc.tracks[1]);
    let late = player.latency();
    let near = |out: &[Frame], from: usize, part: f32| {
        let (music, out) = (music(), &out[from + late..]);
        let near = |(x, m): &(&Frame, &Frame)| (x[0] - m[0] * part).abs() < 1e-5;
        out.iter().zip(&music[from..]).filter(near).count()
    };
    let before = room.doc.clone();
    let out = play(&mut player, 8_000);
    assert!(near(&out, 1000, 0.5) > 3_000);
    // A control moves, and undo moves it back, also in the session that is kept.
    let own = room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 1.);
    room.plugs.follow(&room.doc);
    assert_eq!(hosting.values(), [(LEVEL, 1.)]);
    room.doc = before;
    room.plugs.settle(&mut room.doc, None);
    assert_eq!(hosting.values(), [(LEVEL, 0.5)]);
    assert_eq!(kept(&room.doc, 0).values, [(LEVEL, 0.5)].into());
    // Once it is gone from the session, it ends.
    room.doc.tracks[0].inserts.clear();
    room.plugs.poll(&room.doc);
    assert!(room.plugs.hosting(instance).is_none());
}
#[test]
fn a_copy_goes_its_own_way() {
    let mut room = Room::new(&["test/learn/1000000"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    room.doc.tracks[1].inserts = room.doc.tracks[0].inserts.clone();
    room.plugs.settle(&mut room.doc, None);
    let [a, b] = [0, 1].map(|n| kept(&room.doc, n).clone());
    assert_ne!(a.instance, b.instance);
    assert_eq!((a.state.is_some(), &a.state), (true, &b.state));
    // Settled once, it stays as it is.
    let same = room.doc.clone();
    room.plugs.settle(&mut room.doc, None);
    assert_eq!(room.doc, same);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    let own = room.doc.tracks[1].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 0.125);
    room.plugs.follow(&room.doc);
    let values = |n| {
        room.plugs
            .hosting(kept(&room.doc, n).instance)
            .unwrap()
            .values()
    };
    assert_eq!((values(0), values(1)), (vec![], vec![(LEVEL, 0.125)]));
}
#[test]
fn the_state_is_fetched_from_what_plays() {
    let mut room = Room::new(&["test/learn/1000000", "test/hang/3"]);
    let open = |room: &mut Room| {
        room.doc.audition(&room.path, &mut room.pool).unwrap();
        while [0, 1]
            .iter()
            .any(|&n| room.plugs.hosting(kept(&room.doc, n).instance).is_none())
        {
            thread::sleep(Duration::from_millis(10));
        }
    };
    open(&mut room);
    let mut player = room.player();
    let own = room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 0.75);
    room.plugs.follow(&room.doc);
    play(&mut player, 4_000);
    // The one that hangs is told, and does not hold up the other.
    let since = Instant::now();
    let mut doc = room.doc.clone();
    let silent = room
        .plugs
        .pin(&doc)
        .fetch(&mut doc, Duration::from_millis(500), &|| Ok(()));
    assert!(since.elapsed() < Duration::from_secs(2));
    assert_eq!(silent, ["Echo on Two"]);
    let state = PluginState(0.75f64.to_le_bytes().into());
    assert_eq!(kept(&doc, 0).state, Some(state));
    // Right behind the end of playback there is still something to wait for, and
    // later it is still known that one never answered.
    drop(player);
    assert!(!room.plugs.is_quiet(&room.doc));
    for _ in 0..2 {
        let silent = room
            .plugs
            .pin(&doc)
            .fetch(&mut doc, Duration::from_secs(10), &|| Ok(()));
        assert_eq!(silent, ["Echo on Two"]);
    }
}
#[test]
fn what_it_learned_last_goes_on_in_the_next_player() {
    let mut room = Room::new(&["test/learn/60"]);
    room.doc.tracks[1].mute = true;
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    let mut player = room.player();
    // It changes at block 60, and playback stops right behind that.
    play(&mut player, 62 * 128);
    drop(player);
    let mut player = room.player();
    let since = Instant::now();
    while !player.ready() {
        assert!(since.elapsed() < Duration::from_secs(5), "never ready");
        thread::sleep(Duration::from_millis(5));
    }
    let late = player.latency();
    let out = play(&mut player, 16_000);
    let music = music();
    let part = |part: f32| {
        let all = out[late..].iter().zip(&music);
        all.filter(|(x, m)| (x[0] - m[0] * part).abs() < 1e-5)
            .count()
    };
    // What was known before is not heard at all.
    assert_eq!(part(0.5), 0);
    assert!(part(0.25) > 12_000, "{}", part(0.25));
}
#[test]
fn one_that_changes_its_delay_again_and_again_stays_off() {
    let mut room = Room::new(&["test/shift/5/64"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    let instance = kept(&room.doc, 0).instance;
    let first = room.plugs.hosting(instance).unwrap();
    let mut players = 0;
    // As the window does it: whenever there is news, playback goes on anew.
    let told = loop {
        let stamp = room.plugs.stamp();
        let mut player = room.player();
        play(&mut player, 4_000);
        players += 1;
        assert!(players < 10);
        let told = room.news();
        assert_ne!(room.plugs.stamp(), stamp);
        if room.plugs.hosting(instance).is_none() && !told.now[0].contains("being opened") {
            break told;
        }
    };
    assert_eq!(players, 4);
    assert!(told.now[0].contains("changes its delay again and again"));
    assert!(room.plugs.hosting(instance).is_none());
    drop(first);
    // Until somebody asks.
    room.plugs.retry();
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    // One that cannot be opened stays on show.
    let mut room = Room::new(&["test/none"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    let told = room.news();
    let why = "Echo on One: The plug-in cannot be opened";
    assert!(told.now[0].starts_with(why), "{told:?}");
    let told = room.plugs.poll(&room.doc);
    assert!(!told.anew && told.now[0].starts_with(why));
}
#[test]
fn a_tail_that_grows_while_it_plays_is_in_the_file() -> Result<()> {
    // It rings for 4,800 frames, but only says so at block 20.
    let mut room = Room::new(&["test/moves/20"]);
    for (way, files) in room.ways() {
        let long = read(&files?[0]).len();
        let wanted = match way {
            "range" => LONG..LONG + 1,
            // Silence behind the last sound is left out of these.
            "track" | "commit" | "freeze" => LONG..LONG + 6000,
            _ => LONG + 4800..LONG + 6000,
        };
        assert!(wanted.contains(&long), "{way}: {long}");
    }
    Ok(())
}
#[test]
fn a_cancelled_file_waits_for_nobody() {
    for id in ["test/hang/5", "test/asleep"] {
        let mut room = Room::new(&[id]);
        let watch = Arc::new(Watch::default());
        room.pool.watch = Some(watch.clone());
        let since = Instant::now();
        let stop = thread::spawn(move || {
            thread::sleep(Duration::from_millis(700));
            watch.cancel();
        });
        let out = room.dir.path().join("Out.wav");
        let told = room.doc.bounce_file(&room.path, &mut room.pool, &out, None);
        assert!(told.unwrap_err().is::<brotools_engine::Cancelled>(), "{id}");
        assert!(
            since.elapsed() < Duration::from_secs(4) && !out.exists(),
            "{id}"
        );
        stop.join().unwrap();
    }
}
#[test]
fn another_session_has_plug_ins_of_its_own() {
    let mut room = Room::new(&["test/learn/1000000"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    let mut player = room.player();
    let own = room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 0.75);
    room.plugs.follow(&room.doc);
    play(&mut player, 2_000);
    let mut now = room.doc.clone();
    room.plugs
        .pin(&now)
        .fetch(&mut now, Duration::from_secs(10), &|| Ok(()));
    // The other file was saved from this one, so its numbers are the same.
    let mut other = now.clone();
    let own = other.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.state = Some(PluginState(0.25f64.to_le_bytes().into()));
    let before = other.clone();
    let fresh = room.plugs.fresh();
    fresh.settle(&mut other, None);
    assert_eq!(other, before);
    assert_ne!(fresh.stamp(), room.plugs.stamp());
    // A different plug-in with the same number is not mixed up in one session either.
    let own = other.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.id = "test/late/64".into();
    let before = other.clone();
    room.plugs.settle(&mut other, None);
    assert_eq!(other, before);
}
#[test]
fn a_frozen_copy_does_not_move_the_controls_of_the_original() {
    let mut room = Room::new(&["test/half"]);
    let none = Default::default();
    let watch = Watch::default();
    room.doc
        .freeze_tracks(&room.path, &mut room.pool, &[(0, None)], &none, &watch)
        .unwrap();
    // A copy of a frozen track, and one of the two is thawed.
    let copy = room.doc.tracks[0].clone();
    room.doc.tracks[1].inserts = copy.inserts.clone();
    room.doc.tracks[1].frozen = copy.frozen.clone();
    let old = room.doc.clone();
    room.doc.unfreeze_tracks(&[0].into());
    room.plugs.settle(&mut room.doc, Some(&old));
    let [a, b] = [0, 1].map(|n| kept(&room.doc, n).instance);
    assert_ne!(a, b);
    assert_eq!(a, copy.inserts[0].foreign.as_ref().unwrap().instance);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    while room.plugs.hosting(a).is_none() {
        thread::sleep(Duration::from_millis(5));
    }
    let own = room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 1.);
    room.plugs.follow(&room.doc);
    room.plugs.settle(&mut room.doc, None);
    assert_eq!(room.plugs.hosting(a).unwrap().values(), [(LEVEL, 1.)]);
    assert!(kept(&room.doc, 1).values.is_empty());
}
#[test]
fn what_is_moved_while_it_opens_is_not_lost() {
    let mut room = Room::new(&["test/half"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    // It opens beside this, and has it by the time it is there.
    let own = room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 0.125);
    room.plugs.follow(&room.doc);
    room.news();
    let hosting = room.plugs.hosting(kept(&room.doc, 0).instance).unwrap();
    assert_eq!(hosting.values(), [(LEVEL, 0.125)]);
}
#[test]
fn an_inactive_track_asks_for_no_plug_in() -> Result<()> {
    let mut room = Room::new(&["test/none"]);
    room.doc.set_active(&[0].into(), false)?;
    room.doc.audition(&room.path, &mut room.pool)?;
    let instance = kept(&room.doc, 0).instance;
    assert!(room.plugs.trouble(instance).is_none());
    let out = room.dir.path().join("Out.wav");
    room.doc
        .bounce_file(&room.path, &mut room.pool, &out, None)?;
    assert_eq!(read(&out)[..LONG], music());
    Ok(())
}
#[test]
fn a_late_plug_in_is_told_for_a_while() {
    let mut room = Room::new(&["test/slow/20/300"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    let mut player = room.player();
    play(&mut player, 24_000);
    let told = room.plugs.poll(&room.doc);
    assert!(told.now[0].starts_with("Echo on One: The plug-in was late"));
}

#[test]
fn every_copy_has_what_was_said_last() {
    let mut room = Room::new(&["test/learn/60"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    let before = room.doc.clone();
    let mut player = room.player();
    // Some blocks can come late on a slow computer, and do not count for it.
    play(&mut player, 90 * 128);
    // Another takes over at this moment, and the first one is asked all the same.
    let next = room.player();
    drop(player);
    let level = |doc: &Session| kept(doc, 0).state.clone().unwrap().0.to_vec();
    let learnt = 0.25f64.to_le_bytes();
    let mut first = before.clone();
    let wait = Duration::from_secs(10);
    let old = room.plugs.pin(&first).fetch(&mut first, wait, &|| Ok(()));
    assert_eq!((old, level(&first)), (vec![], learnt.to_vec()));
    drop(next);
    let since = Instant::now();
    while !room.plugs.is_quiet(&room.doc) {
        assert!(since.elapsed() < wait);
        thread::sleep(Duration::from_millis(5));
    }
    // Nobody plays it any more, and whoever reads takes nothing from the others.
    for _ in 0..3 {
        let mut copy = before.clone();
        let old = room
            .plugs
            .pin(&copy)
            .fetch(&mut copy, Duration::from_secs(1), &|| Ok(()));
        assert_eq!((old, level(&copy)), (vec![], learnt.to_vec()));
    }
    let mut copy = before.clone();
    assert!(room.plugs.note(&mut copy) && !room.plugs.note(&mut copy));
}
#[test]
fn undo_while_it_opens_opens_it_again() {
    let mut room = Room::new(&["test/half"]);
    room.doc.tracks[1].mute = true;
    let own = room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(LEVEL, 0.125);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    // The one that opens begins with a control that the session does not set any more.
    let own = room.doc.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values = [].into();
    room.plugs.follow(&room.doc);
    // It may have been open by then, and is opened again in either case.
    let instance = kept(&room.doc, 0).instance;
    let since = Instant::now();
    while let Some(why) = room.plugs.trouble(instance) {
        assert!(since.elapsed() < Duration::from_secs(30), "{why}");
        thread::sleep(Duration::from_millis(5));
    }
    let hosting = room.plugs.hosting(instance).unwrap();
    assert!(hosting.values().is_empty());
    let mut player = room.player();
    while !player.ready() {
        thread::sleep(Duration::from_millis(5));
    }
    let late = player.latency();
    let out = play(&mut player, 12_000);
    let music = music();
    let all = out[late..]
        .iter()
        .zip(&music)
        .filter(|(x, m)| (x[0] - m[0] / 2.).abs() < 1e-5);
    assert!(all.count() > 9_000);
}
#[test]
fn waiting_for_a_state_ends_when_told() {
    let mut room = Room::new(&["test/hang/5"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    room.news();
    let mut player = room.player();
    play(&mut player, 3_000);
    let since = Instant::now();
    let stop = || match since.elapsed() < Duration::from_millis(200) {
        true => Ok(()),
        false => Err("enough".into()),
    };
    let mut copy = room.doc.clone();
    let old = room
        .plugs
        .pin(&copy)
        .fetch(&mut copy, Duration::from_secs(30), &stop);
    assert_eq!(old, ["Echo on One"]);
    assert!(since.elapsed() < Duration::from_secs(1));
}
#[test]
fn a_player_from_before_is_without_what_opens_later() {
    let mut room = Room::new(&["test/half"]);
    let player = room.player();
    room.news();
    assert_eq!(
        room.plugs.missing(&room.doc, player.stamp()),
        ["Echo on One"]
    );
    let next = room.player();
    assert!(next.stamp() > player.stamp());
    assert!(room.plugs.missing(&room.doc, next.stamp()).is_empty());
}

#[test]
fn a_captured_session_is_answered_by_the_plug_ins_it_had() {
    let mut room = Room::new(&["test/learn/60", "test/heavy/600"]);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    while [0, 1].map(|n| room.plugs.hosting(kept(&room.doc, n).instance).is_none()) != [false; 2] {
        thread::sleep(Duration::from_millis(5));
    }
    let mut player = room.player();
    while !player.ready() {
        thread::sleep(Duration::from_millis(5));
    }
    play(&mut player, 62 * 128);
    let pinned = room.plugs.pin(&room.doc);
    let mut copy = room.doc.clone();
    play(&mut player, 2_000);
    // One is taken out, and another comes back under its number.
    let instance = kept(&room.doc, 0).instance;
    let insert = room.doc.tracks[0].inserts.pop().unwrap();
    room.plugs.poll(&room.doc);
    assert!(room.plugs.hosting(instance).is_none());
    room.doc.tracks[0].inserts = vec![insert];
    room.plugs.settle(&mut room.doc, None);
    room.doc.audition(&room.path, &mut room.pool).unwrap();
    let old = pinned.fetch(&mut copy, Duration::from_secs(10), &|| Ok(()));
    assert_eq!(old, Vec::<String>::new());
    let state = kept(&copy, 0).state.clone().unwrap();
    assert_eq!(state.0[..], 0.25f64.to_le_bytes());
}
