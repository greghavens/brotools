//! Playback through real helper processes that crash, hang and are late.
use brotools_engine::{
    MediaPool, Player, Session,
    plugins::{Foreign, State as PluginState},
};
use brotools_hosting::{
    Frame, Helper, Hosting, LEVEL, Result, State, Status,
    wire::{BLOCK, Block},
};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

const RATE: u32 = 48_000;
/// Frames of a callback.
const PART: usize = 256;

fn helper() -> Helper {
    Helper::new(env!("CARGO_BIN_EXE_brotools-test-helper"))
}
/// One at a time plays, or they make the helpers of each other late.
static ALONE: Mutex<()> = Mutex::new(());
struct Room {
    _alone: MutexGuard<'static, ()>,
    dir: tempfile::TempDir,
    doc: Session,
    music: Vec<Frame>,
}
impl Room {
    /// Noise on one track, never close to zero.
    fn new(seconds: usize) -> Self {
        let alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("Noise.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut file = hound::WavWriter::create(&wav, spec).unwrap();
        let mut seed = 1u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            0.1 + (seed >> 16) as f32 / 65_536. * 0.4
        };
        let music = (0..seconds * RATE as usize).map(|_| [next(), next()]);
        let music = music.collect::<Vec<Frame>>();
        for x in music.iter().flatten() {
            file.write_sample(*x).unwrap();
        }
        file.finalize().unwrap();
        let doc = Session::stems(&dir.path().join("Room.brotools"), &[wav]).unwrap();
        Self {
            _alone: alone,
            dir,
            doc,
            music,
        }
    }
    fn player(&mut self, hosting: &Arc<Hosting>) -> Player {
        self.doc.tracks[0].inserts = vec![hosting.insert()];
        let path = self.dir.path().join("Room.brotools");
        let mut player = self.doc.compile(&path, &mut MediaPool::default()).unwrap();
        player.play();
        player
    }
}
/// Renders as a device would that is this many times slower than real time.
/// Returns the longest that a callback took.
fn play(player: &mut Player, out: &mut Vec<Frame>, frames: usize, slow: f64) -> Duration {
    let begun = Instant::now();
    let mut longest = Duration::ZERO;
    for n in 0..frames.div_ceil(PART) {
        let mut part = [[0.; 2]; PART];
        let at = Instant::now();
        player.render(&mut part);
        longest = longest.max(at.elapsed());
        out.extend(part);
        let due = Duration::from_secs_f64((n + 1) as f64 * PART as f64 * slow / f64::from(RATE));
        thread::sleep(due.saturating_sub(begun.elapsed()));
    }
    longest
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Heard {
    /// Half as loud, as the plug-in makes it.
    Made,
    /// As it went in.
    Dry,
    /// On the way from one to the other.
    Between,
}
/// What was heard in each frame, from the first that can be. Nothing else may
/// be there: no gap, no repetition and nothing from another place.
fn heard(out: &[Frame], music: &[Frame], late: usize) -> Vec<Heard> {
    assert!(out[..late].iter().flatten().all(|x| *x == 0.));
    assert!(out.len() > late, "nothing can be heard yet");
    let all = out[late..].iter().zip(music);
    let each = all.enumerate().map(|(n, (x, m))| {
        let near = |part: f32| [0, 1].iter().all(|&c| (x[c] - m[c] * part).abs() < 1e-5);
        if near(0.5) {
            Heard::Made
        } else if near(1.) {
            Heard::Dry
        } else {
            // The step that fades is at most as large as both signals.
            assert!(x.iter().all(|x| x.is_finite() && x.abs() < 1.), "{n} {x:?}");
            Heard::Between
        }
    });
    let all = each.collect::<Vec<_>>();
    let mut run = 0;
    for h in &all {
        run = if *h == Heard::Between { run + 1 } else { 0 };
        // Two fades can follow each other, and no more.
        assert!(run <= 3 * BLOCK, "neither for {run} frames");
    }
    all
}
fn count(all: &[Heard], what: Heard) -> usize {
    all.iter().filter(|h| **h == what).count()
}
/// Waits until all of it can be heard. Returns how long that took.
fn until_ready(player: &Player) -> Duration {
    let since = Instant::now();
    while !player.ready() {
        assert!(
            since.elapsed() < Duration::from_secs(30),
            "it is never ready"
        );
        thread::sleep(Duration::from_millis(5));
    }
    since.elapsed()
}
/// Waits for a state, while nobody plays.
fn until(status: &Status, mut done: impl FnMut(&Status) -> bool) {
    let since = Instant::now();
    while !done(status) {
        assert!(since.elapsed() < Duration::from_secs(30), "{status:?}");
        thread::sleep(Duration::from_millis(5));
    }
}
/// A busy computer can make any helper late. `run` plays that many times slower
/// than real time, and returns how many blocks were late. Once none may be.
fn calm(mut run: impl FnMut(f64) -> u64) {
    let mut late = vec![];
    for slow in [2., 8., 32.] {
        late.push(run(slow));
        if late.last() == Some(&0) {
            return;
        }
    }
    panic!("so many blocks were late in each try: {late:?}");
}

#[test]
fn a_plug_in_is_heard_as_late_as_it_says() -> Result<()> {
    for (id, own) in [("test/half", 0), ("test/late/1000", 1000)] {
        calm(|slow| {
            let mut room = Room::new(1);
            let hosting = Hosting::open(helper(), id, RATE).unwrap();
            let mut player = room.player(&hosting);
            let late = player.latency();
            assert_eq!(late, brotools_hosting::LEAD * BLOCK + own);
            let status = hosting.statuses()[0].clone();
            let mut out = vec![];
            play(&mut player, &mut out, 40_000, slow);
            let all = heard(&out, &room.music, late);
            let missed = status.missed();
            if missed == 0 {
                assert_eq!(count(&all, Heard::Made), all.len());
                assert_eq!((status.state(), status.told()), (State::Running, None));
            }
            // Nobody plays it any more, so nobody hears of it either.
            drop(player);
            assert!(hosting.statuses().is_empty());
            missed
        });
    }
    Ok(())
}
#[test]
fn nothing_is_heard_from_before_a_jump() -> Result<()> {
    let mut room = Room::new(2);
    let hosting = Hosting::open(helper(), "test/late/300", RATE)?;
    let mut player = room.player(&hosting);
    let late = player.latency();
    let mut out = vec![];
    play(&mut player, &mut out, 10_000, 1.);
    // Again and again, also before anything came back.
    for (n, at) in [40_000, 0, 60_001, 30_000, 5].into_iter().enumerate() {
        player.seek(at as u64);
        out.clear();
        play(&mut player, &mut out, [300, 20_000][n % 2], 1.);
        if out.len() > late {
            heard(&out, &room.music[at..], late);
        }
    }
    Ok(())
}
#[test]
fn a_crash_leaves_playback_running() -> Result<()> {
    let mut room = Room::new(4);
    let hosting = Hosting::open(helper(), "test/crash/100", RATE)?;
    let mut player = room.player(&hosting);
    let (late, status) = (player.latency(), hosting.statuses()[0].clone());
    let mut out = vec![];
    play(&mut player, &mut out, 4 * RATE as usize, 1.);
    let all = heard(&out, &room.music, late);
    // It is started again, and heard again, until that is of no use.
    assert!(count(&all, Heard::Made) > 0 && count(&all, Heard::Dry) > 0);
    // Each new helper must process 100 blocks to trigger the next crash.
    // Waiting in silence after four seconds can strand a late restart.
    let since = Instant::now();
    while status.state() != State::Off {
        assert!(since.elapsed() < Duration::from_secs(30), "{status:?}");
        player.seek(0);
        player.play();
        out.clear();
        play(&mut player, &mut out, RATE as usize, 1.);
        heard(&out, &room.music, late);
    }
    assert!(status.missed() > 0 && status.restarts() > 0, "{status:?}");
    assert_eq!(status.restarts(), 3);
    assert!(status.told().unwrap().contains("off"));
    // Somebody asks for it once more.
    status.retry();
    until(&status, |s| {
        s.restarts() == 4 && s.state() == State::Running
    });
    Ok(())
}
#[test]
fn a_hang_leaves_playback_running() -> Result<()> {
    let mut room = Room::new(5);
    let hosting = Hosting::open(helper(), "test/hang/100", RATE)?;
    let mut player = room.player(&hosting);
    let (late, status) = (player.latency(), hosting.statuses()[0].clone());
    let mut out = vec![];
    play(&mut player, &mut out, 4 * RATE as usize, 1.);
    let all = heard(&out, &room.music, late);
    assert!(count(&all, Heard::Made) > 0 && count(&all, Heard::Dry) > 0);
    until(&status, |s| s.restarts() > 0);
    // The callback does not wait for it. This plays as fast as it can, and one
    // that waited for each block would take minutes.
    let begun = Instant::now();
    player.seek(0);
    let mut out = vec![];
    play(&mut player, &mut out, 4 * RATE as usize, 0.);
    assert!(begun.elapsed() < Duration::from_secs(20));
    heard(&out, &room.music, late);
    // It ends with its player, although it hangs.
    drop(player);
    assert!(hosting.statuses().is_empty());
    Ok(())
}
#[test]
fn a_late_block_is_replaced_and_told() -> Result<()> {
    let mut room = Room::new(2);
    let hosting = Hosting::open(helper(), "test/slow/100/400", RATE)?;
    let mut player = room.player(&hosting);
    let (late, status) = (player.latency(), hosting.statuses()[0].clone());
    let mut out = vec![];
    play(&mut player, &mut out, 2 * RATE as usize, 1.);
    let all = heard(&out, &room.music, late);
    assert!(count(&all, Heard::Made) > 0 && count(&all, Heard::Dry) > 0);
    // It was only late, and is heard again.
    assert_eq!((status.state(), status.restarts()), (State::Running, 0));
    assert!(status.missed() > 0 && status.told().unwrap().contains("late"));
    calm(|slow| {
        player.seek(0);
        let (mut out, before) = (vec![], status.missed());
        play(&mut player, &mut out, 20_000, slow);
        let all = heard(&out, &room.music, late);
        let missed = status.missed() - before;
        assert_eq!(missed == 0, count(&all, Heard::Made) == all.len());
        missed
    });
    Ok(())
}
#[test]
fn what_is_no_number_is_not_heard() -> Result<()> {
    calm(|slow| {
        let mut room = Room::new(1);
        let hosting = Hosting::open(helper(), "test/nonsense/50", RATE).unwrap();
        let mut player = room.player(&hosting);
        let (late, status) = (player.latency(), hosting.statuses()[0].clone());
        let mut out = vec![];
        play(&mut player, &mut out, 30_000, slow);
        let all = heard(&out, &room.music, late);
        // Only the one block, and the two fades around it.
        let missed = status.missed();
        assert!(missed > 0);
        if missed == 1 {
            assert_eq!(all.len() - count(&all, Heard::Made), 2 * BLOCK);
        }
        missed - 1
    });
    Ok(())
}
#[test]
fn another_delay_takes_a_new_start() -> Result<()> {
    let mut room = Room::new(1);
    let hosting = Hosting::open(helper(), "test/shift/50/77", RATE)?;
    let mut player = room.player(&hosting);
    let (late, status) = (player.latency(), hosting.statuses()[0].clone());
    let mut out = vec![];
    play(&mut player, &mut out, 40_000, 1.);
    let all = heard(&out, &room.music, late);
    // Nothing is heard from the block on that has another delay.
    assert_eq!(count(&all[50 * BLOCK..], Heard::Made), 0);
    let rest = &all[51 * BLOCK..];
    assert_eq!(count(rest, Heard::Dry), rest.len());
    until(&status, |s| s.state() == State::Changed);
    assert!(status.told().unwrap().contains("delay"));
    // The delay it was prepared with stays as it is meanwhile.
    assert_eq!(player.latency(), late);
    Ok(())
}
#[test]
fn one_that_is_always_too_slow_counts_as_hung() -> Result<()> {
    let mut room = Room::new(5);
    let hosting = Hosting::open(helper(), "test/drag/50/100", RATE)?;
    let mut player = room.player(&hosting);
    let (late, status) = (player.latency(), hosting.statuses()[0].clone());
    let mut out = vec![];
    // It answers again and again, but each time later.
    play(&mut player, &mut out, 4 * RATE as usize, 1.);
    heard(&out, &room.music, late);
    until(&status, |s| s.restarts() > 0);
    Ok(())
}
#[test]
fn a_delayed_plug_in_that_starts_again_brings_no_silence() -> Result<()> {
    let mut room = Room::new(3);
    let hosting = Hosting::open(helper(), "test/crash/100/1000", RATE)?;
    let mut player = room.player(&hosting);
    let late = player.latency();
    assert_eq!(late, brotools_hosting::LEAD * BLOCK + 1000);
    let mut out = vec![];
    play(&mut player, &mut out, 3 * RATE as usize, 1.);
    let all = heard(&out, &room.music, late);
    assert!(count(&all, Heard::Made) > 0 && count(&all, Heard::Dry) > 0);
    Ok(())
}
#[test]
fn a_session_with_one_is_not_saved_without_it() -> Result<()> {
    let mut room = Room::new(1);
    let hosting = Hosting::open(helper(), "test/half", RATE)?;
    let (path, before) = (room.dir.path().join("Room.brotools"), room.doc.clone());
    before.save_new(&path).map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&path)?;
    room.doc.tracks[0].inserts = vec![hosting.insert()];
    let (new, copy) = (
        path.with_file_name("New.brotools"),
        path.with_file_name("Copy.brotools"),
    );
    let mut pool = MediaPool::default();
    let all = [
        room.doc.save_new(&new).map_err(|e| e.to_string()),
        room.doc
            .save_recovery_copy(&path, &copy)
            .map_err(|e| e.to_string()),
        room.doc
            .save_revision(&path, &before, &mut pool)
            .map(drop)
            .map_err(|e| e.to_string()),
    ];
    for told in all {
        assert!(told.unwrap_err().contains("cannot be saved yet"));
    }
    assert!(!new.exists() && !copy.exists());
    assert_eq!(std::fs::read(&path)?, bytes);
    Ok(())
}
#[test]
fn what_cannot_be_opened_says_why() {
    let why = |helper, id: &str| match Hosting::open(helper, id, RATE) {
        Ok(_) => panic!("{id} opened"),
        Err(e) => e.to_string(),
    };
    assert!(why(helper(), "test/none").contains("no plug-in"));
    assert!(why(helper(), "other/half").contains("no plug-in"));
    assert!(why(helper(), "test/late/9999999").contains("too late"));
    let shift = format!("test/shift/0/{}", brotools_hosting::wire::LATEST + 1);
    assert!(why(helper(), &shift).contains("too late"));
    assert!(why(helper(), "test/stillborn").contains("failed"));
    assert!(why(helper(), "test/asleep").contains("in time"));
    assert!(why(Helper::new("/no/such/program"), "test/half").contains("cannot start"));
}
#[test]
fn a_helper_ends_with_bro_tools_even_if_it_hangs() -> Result<()> {
    use brotools_hosting::{
        link,
        wire::{Ask, VERSION},
    };
    for net in [false, true] {
        for id in ["test/half", "test/hang/0"] {
            let mut helper = helper();
            helper.net = net;
            let (mut child, mut way) = link::begin(&helper, &[], &|| Ok(()))?;
            let open = Ask::Open {
                version: VERSION,
                rate: RATE,
                offline: false,
                keyed: false,
                id: id.into(),
                state: None,
                values: vec![],
            };
            open.write(&mut way)?;
            Ask::Audio(Block::default()).write(&mut way)?;
            thread::sleep(Duration::from_millis(100));
            assert!(child.try_wait()?.is_none(), "{id} ended early");
            // Nothing says goodbye if Bro Tools itself is gone.
            drop(way);
            let since = Instant::now();
            while child.try_wait()?.is_none() {
                assert!(since.elapsed() < Duration::from_secs(20), "{id} goes on");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
    Ok(())
}
#[test]
fn it_plays_over_the_network_of_this_computer_as_well() -> Result<()> {
    let mut room = Room::new(1);
    let mut helper = helper();
    helper.net = true;
    let hosting = Hosting::open(helper, "test/learn/20", RATE)?;
    let mut player = room.player(&hosting);
    let mut out = vec![];
    play(&mut player, &mut out, 24_000, 4.);
    let late = player.latency();
    assert!(as_loud(&out, &room.music, late, late + 8_000, 0.25) > 8_000);
    drop(player);
    hosting.fetch(Duration::from_secs(10))?;
    assert_eq!(kept(&hosting).state, state(0.25));
    Ok(())
}
/// A helper that reads this many bytes, and then none any more.
fn deaf(bytes: usize) -> Helper {
    let mut helper = helper();
    helper.env = vec![("BROTOOLS_TEST_DEAF".into(), bytes.to_string().into())];
    helper
}
#[test]
fn one_that_does_not_read_ends_in_time() {
    // Far more than any way holds.
    let own = Foreign {
        state: Some(PluginState(vec![1; 8 << 20].into())),
        ..Foreign::default()
    };
    for bytes in [0, 100_000] {
        let since = Instant::now();
        let told = Hosting::open_kept(deaf(bytes), "test/large/8", RATE, &own);
        let told = told.err().unwrap().to_string();
        assert!(told.contains("in time"), "{told}");
        assert!(since.elapsed() < Duration::from_secs(13));
    }
}
#[test]
fn one_that_stops_reading_while_it_plays_counts_as_hung() -> Result<()> {
    let mut room = Room::new(5);
    // It takes what opens it and a few blocks.
    let hosting = Hosting::open(deaf(20_000), "test/half", RATE)?;
    let mut player = room.player(&hosting);
    let status = hosting.statuses()[0].clone();
    let mut out = vec![];
    play(&mut player, &mut out, 24_000, 1.);
    // Nothing but edits, more than any way holds, with hardly a block between them.
    for n in 0..40_000 {
        hosting.set(LEVEL, f64::from(n % 2))?;
    }
    until(&status, |s| s.restarts() > 0);
    Ok(())
}
#[test]
fn a_control_stays_where_it_was_set_behind_a_crash() -> Result<()> {
    let mut room = Room::new(3);
    let start = [(LEVEL, 0.25)];
    let hosting = Hosting::open_at(helper(), "test/crash/200", RATE, &start)?;
    let mut player = room.player(&hosting);
    let late = player.latency();
    let status = hosting.statuses()[0].clone();
    let near = |out: &[Frame], music: &[Frame], part: f32| {
        let all = out.iter().zip(music);
        let near = |(x, m): &(&Frame, &Frame)| (0..2).all(|c| (x[c] - m[c] * part).abs() < 1e-5);
        all.filter(near).count()
    };
    let mut out = vec![];
    play(&mut player, &mut out, 12_000, 2.);
    let first = near(&out[late..], &room.music, 0.25);
    assert_eq!(hosting.set(LEVEL, 0.75)?, 0.75);
    // It crashes behind 25,600 frames, and again as many later.
    until_played(&mut player, &mut out, &status);
    let from = out.len();
    play(&mut player, &mut out, from + 24_000, 4.);
    let again = near(&out[from..], &room.music[from - late..], 0.75);
    assert!(first > 6_000 && again > 6_000, "{first} {again}");
    assert_eq!(hosting.values(), [(LEVEL, 0.75)]);
    Ok(())
}
/// Plays on until it was started again.
fn until_played(player: &mut Player, out: &mut Vec<Frame>, status: &Status) {
    while status.restarts() == 0 {
        assert!(out.len() < 100_000);
        let more = out.len() + 2_000;
        play(player, out, more, 2.);
    }
}
/// Where a plug-in is as loud as this, of what was heard from there on.
fn as_loud(out: &[Frame], music: &[Frame], late: usize, from: usize, part: f32) -> usize {
    let all = out[from..].iter().zip(&music[from - late..]);
    let near = |(x, m): &(&Frame, &Frame)| (0..2).all(|c| (x[c] - m[c] * part).abs() < 1e-5);
    all.filter(near).count()
}
fn kept(hosting: &Hosting) -> Foreign {
    let mut kept = Foreign {
        format: "test".into(),
        id: "learn".into(),
        name: "Learn".into(),
        ..Foreign::default()
    };
    hosting.keep_in(&mut kept);
    kept
}
fn state(level: f64) -> Option<PluginState> {
    Some(PluginState(level.to_le_bytes().into()))
}
#[test]
fn what_a_plug_in_learns_survives_its_crash_and_the_session() -> Result<()> {
    let mut room = Room::new(3);
    // It changes by itself at block 50, and crashes 150 later.
    let hosting = Hosting::open(helper(), "test/learn/50/150", RATE)?;
    assert_eq!(kept(&hosting).state, state(0.5));
    let mut player = room.player(&hosting);
    let (late, status) = (player.latency(), hosting.statuses()[0].clone());
    let mut out = vec![];
    until_played(&mut player, &mut out, &status);
    let from = out.len();
    play(&mut player, &mut out, 24_000, 4.);
    let again = as_loud(&out, &room.music, late, from, 0.25);
    assert!(again > 6_000, "{again}");
    // It starts with the new state each time, so it learns and crashes no more.
    assert_eq!(status.restarts(), 1);
    assert_eq!(kept(&hosting).state, state(0.25));
    // The one that waited since before has it too.
    drop(player);
    let mut player = room.player(&hosting);
    until_ready(&player);
    let mut out = vec![];
    play(&mut player, &mut out, 24_000, 4.);
    assert!(as_loud(&out, &room.music, late, late, 0.25) > 12_000);
    assert_eq!(as_loud(&out, &room.music, late, late, 0.5), 0);
    // Through a session, and into a new one. The control counts more.
    let mut own = kept(&hosting);
    let text = serde_json::to_string(&own)?;
    assert_eq!(serde_json::from_str::<Foreign>(&text)?, own);
    for (values, part) in [(None, 0.25), (Some((LEVEL, 0.75)), 0.75)] {
        own.values = values.into_iter().collect();
        let hosting = Hosting::open_kept(helper(), "test/learn/50/150", RATE, &own)?;
        let mut again = own.clone();
        hosting.keep_in(&mut again);
        assert_eq!(again, own, "it is kept unchanged");
        let mut player = room.player(&hosting);
        let mut out = vec![];
        play(&mut player, &mut out, 24_000, 4.);
        assert!(as_loud(&out, &room.music, late, late, part) > 12_000);
        assert_eq!(hosting.statuses()[0].restarts(), 0);
    }
    Ok(())
}
#[test]
fn a_state_is_fetched_from_one_that_plays() -> Result<()> {
    let wait = Duration::from_secs(10);
    let mut room = Room::new(2);
    let hosting = Hosting::open(helper(), "test/learn/1000000", RATE)?;
    // Nothing plays, so what it said is all there is.
    hosting.fetch(wait)?;
    let mut player = room.player(&hosting);
    hosting.set(LEVEL, 0.75)?;
    let mut out = vec![];
    play(&mut player, &mut out, 8_000, 2.);
    hosting.fetch(wait)?;
    assert_eq!(kept(&hosting).state, state(0.75));
    assert_eq!(kept(&hosting).values, [(LEVEL, 0.75)].into());
    drop(player);
    // The largest there may be, one that is larger, and one without any.
    let most = brotools_hosting::wire::STATE;
    let hosting = Hosting::open(helper(), &format!("test/large/{most}"), RATE)?;
    let own = kept(&hosting);
    assert_eq!(own.state.as_ref().unwrap().0.len(), most);
    let mut player = room.player(&hosting);
    let mut out = vec![];
    play(&mut player, &mut out, 8_000, 2.);
    hosting.fetch(wait)?;
    assert_eq!(kept(&hosting), own);
    drop(player);
    Hosting::open_kept(helper(), &format!("test/large/{most}"), RATE, &own)?;
    let hosting = Hosting::open(helper(), &format!("test/large/{}", most + 1), RATE)?;
    assert_eq!(kept(&hosting).state, None);
    let mut player = room.player(&hosting);
    play(&mut player, &mut out, 2_000, 2.);
    let why = hosting.fetch(wait).unwrap_err().to_string();
    assert!(why.contains("too large"), "{why}");
    drop(player);
    let hosting = Hosting::open(helper(), "test/half", RATE)?;
    assert_eq!(kept(&hosting).state, None);
    // One that takes no state is not opened as if it had none.
    assert!(Hosting::open_kept(helper(), "test/half", RATE, &own).is_err());
    Ok(())
}
#[test]
fn a_plug_in_that_hangs_does_not_hold_up_who_asks() -> Result<()> {
    let mut room = Room::new(2);
    let hosting = Hosting::open(helper(), "test/hang/20", RATE)?;
    let mut player = room.player(&hosting);
    let mut out = vec![];
    play(&mut player, &mut out, 8_000, 1.);
    let since = Instant::now();
    assert!(hosting.fetch(Duration::from_millis(200)).is_err());
    assert!(since.elapsed() < Duration::from_secs(1));
    Ok(())
}
#[test]
fn a_state_is_whole_right_behind_the_end_of_playback() -> Result<()> {
    let mut room = Room::new(2);
    // It has learnt at block 30, and takes 300 ms to say so.
    let hosting = Hosting::open(helper(), "test/learn/30", RATE)?;
    let mut player = room.player(&hosting);
    let mut out = vec![];
    until_ready(&player);
    play(&mut player, &mut out, 48 * BLOCK, 2.);
    drop(player);
    assert!(hosting.statuses().is_empty());
    hosting.fetch(Duration::from_secs(10))?;
    assert_eq!(kept(&hosting).state, state(0.25));
    // One that cannot say it is told, also once it plays no more.
    let hosting = Hosting::open(helper(), "test/heavy/30000", RATE);
    assert!(hosting.err().unwrap().to_string().contains("in time"));
    let own = Foreign {
        state: state(0.5),
        ..Foreign::default()
    };
    let hosting = Hosting::open_kept(helper(), "test/heavy/30000", RATE, &own)?;
    let mut player = room.player(&hosting);
    play(&mut player, &mut out, 32 * BLOCK, 2.);
    let short = Duration::from_millis(100);
    let since = Instant::now();
    assert!(hosting.fetch(short).is_err() && since.elapsed() < short * 4);
    drop(player);
    let told = hosting.fetch(Duration::from_secs(10));
    assert!(told.unwrap_err().to_string().contains("in time"));
    assert!(hosting.fetch(short).is_err(), "it stays unknown");
    assert_eq!(kept(&hosting).state, state(0.5));
    Ok(())
}
#[test]
fn the_next_player_does_not_wait_for_the_state_of_the_last() -> Result<()> {
    let mut room = Room::new(3);
    // It says its state 700 ms later, which is far longer than audio can wait.
    let own = Foreign {
        state: state(0.5),
        ..Foreign::default()
    };
    let hosting = Hosting::open_kept(helper(), "test/heavy/700", RATE, &own)?;
    let mut player = room.player(&hosting);
    let mut out = vec![];
    play(&mut player, &mut out, 12_000, 2.);
    calm(|slow| {
        thread::sleep(Duration::from_millis(500));
        let mut next = room.player(&hosting);
        let status = hosting.statuses().pop().unwrap();
        // The one before is heard until the next has all that it said.
        let before = hosting.statuses()[0].missed();
        while !next.ready() {
            play(&mut player, &mut out, 256, slow);
        }
        let gap = hosting.statuses()[0].missed() - before;
        let (late, mut out) = (next.latency(), vec![]);
        play(&mut next, &mut out, 40_000, slow);
        let all = heard(&out, &room.music, late);
        let missed = status.missed();
        assert_eq!(missed == 0, count(&all, Heard::Made) == all.len());
        missed + gap
    });
    Ok(())
}
#[test]
fn a_large_state_does_not_hold_up_the_audio() -> Result<()> {
    let most = brotools_hosting::wire::STATE;
    let hosting = Hosting::open(helper(), &format!("test/large/{most}"), RATE)?;
    let mut room = Room::new(3);
    calm(|slow| {
        thread::sleep(Duration::from_millis(500));
        let mut player = room.player(&hosting);
        let status = hosting.statuses().pop().unwrap();
        let mut out = vec![];
        for _ in 0..4 {
            let hosting = hosting.clone();
            let ask = thread::spawn(move || {
                let told = hosting.fetch(Duration::from_secs(20));
                told.map_err(|e| e.to_string())
            });
            play(&mut player, &mut out, 24_000, slow);
            ask.join().unwrap().unwrap();
        }
        status.missed()
    });
    Ok(())
}
#[test]
fn one_that_cannot_go_on_is_started_again_and_then_stays_off() -> Result<()> {
    let mut room = Room::new(2);
    let hosting = Hosting::open(helper(), "test/fail/5", RATE)?;
    let mut player = room.player(&hosting);
    let status = hosting.statuses()[0].clone();
    let mut out = vec![];
    play(&mut player, &mut out, 40_000, 2.);
    until(&status, |s| {
        s.state() == State::Off || {
            play(&mut player, &mut out, 4_000, 1.);
            false
        }
    });
    let told = status.told().unwrap();
    assert!(told.contains("it has had enough"), "{told}");
    Ok(())
}
#[test]
fn what_it_moves_by_itself_stays_moved() -> Result<()> {
    let mut room = Room::new(2);
    let hosting = Hosting::open(helper(), "test/moves/20", RATE)?;
    hosting.set(LEVEL, 0.75)?;
    let mut player = room.player(&hosting);
    let mut out = vec![];
    play(&mut player, &mut out, 24_000, 4.);
    assert_eq!(hosting.values(), [(LEVEL, 0.125)]);
    // Its control goes only half as far by now, for hands as for sessions.
    assert_eq!(hosting.knobs()[0].most, 0.5);
    assert_eq!(hosting.set(LEVEL, 0.9)?, 0.5);
    hosting.follow(&[(LEVEL, 0.8)].into());
    assert_eq!(hosting.values(), [(LEVEL, 0.5)]);
    Ok(())
}
#[test]
fn values_of_a_session_are_held_to_the_controls() -> Result<()> {
    let own = Foreign {
        values: [(99, 1.), (LEVEL, 7.)].into(),
        ..Foreign::default()
    };
    let hosting = Hosting::open_kept(helper(), "test/half", RATE, &own)?;
    assert_eq!(hosting.values(), [(LEVEL, 1.)]);
    assert!(hosting.left_out().unwrap().starts_with("1 settings"));
    let mut room = Room::new(1);
    let mut player = room.player(&hosting);
    let mut out = vec![];
    play(&mut player, &mut out, 12_000, 4.);
    let late = player.latency();
    assert!(as_loud(&out, &room.music, late, late, 1.) > 8_000);
    // More than there may be is told, and nothing is started for it.
    let many = (0..9_000).map(|n| (n, 0.)).collect();
    let own = Foreign {
        values: many,
        ..Foreign::default()
    };
    let nobody = Helper::new("/no/such/program");
    let told = Hosting::open_kept(nobody, "test/half", RATE, &own);
    assert!(told.err().unwrap().to_string().contains("9000 controls"));
    Ok(())
}
#[test]
fn a_helper_that_has_ended_was_heard_to_its_last_word() -> Result<()> {
    let mut room = Room::new(1);
    // Far more than a pipe holds, and soon said by a slow computer too.
    let most = brotools_hosting::wire::STATE / 16;
    let hosting = Hosting::open(helper(), &format!("test/large/{most}"), RATE)?;
    for level in [0.75, 0.125, 0.25] {
        let mut player = room.player(&hosting);
        until_ready(&player);
        hosting.set(LEVEL, level)?;
        let mut out = vec![];
        play(&mut player, &mut out, 6_000, 2.);
        drop(player);
        // All of it arrives, although the helper is gone by the time it is read.
        hosting.fetch(Duration::from_secs(10))?;
        let state = kept(&hosting).state.unwrap();
        assert_eq!(state.0.len(), most);
        assert_eq!(state.0[..8], level.to_le_bytes());
    }
    Ok(())
}

#[test]
fn nobody_is_heard_with_settings_from_before() -> Result<()> {
    let mut room = Room::new(3);
    // A correctly opened instance may be ready whenever its settings match.
    // Force an edit while each of the first three launches is still pending.
    let steps = tempfile::tempdir()?;
    let dir = steps.path();
    let mut helper = helper();
    helper
        .env
        .push(("BROTOOLS_TEST_OPEN_STEPS".into(), dir.as_os_str().into()));
    let hosting = Hosting::open(helper, "test/half", RATE)?;
    hosting.set(LEVEL, 0.75)?;
    for i in 0..3 {
        std::fs::File::create_new(dir.join(format!("hold-{i}")))?;
    }
    let mut player = room.player(&hosting);
    for (i, level) in [0.125, 0.75, 0.25].into_iter().enumerate() {
        let since = Instant::now();
        let opening = dir.join(format!("opening-{i}"));
        while !opening.try_exists()? {
            assert!(!player.ready(), "stale instance ready before open {i}");
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "missing open {i}"
            );
            thread::sleep(Duration::from_millis(1));
        }
        hosting.set(LEVEL, level)?;
        assert!(!player.ready(), "pending helper {i} was heard");
        std::fs::remove_file(dir.join(format!("hold-{i}")))?;
    }
    assert!(until_ready(&player) < Duration::from_secs(5));
    let mut out = vec![];
    play(&mut player, &mut out, 12_000, 4.);
    let late = player.latency();
    assert!(as_loud(&out, &room.music, late, late, 0.25) > 8_000);
    for old in [0.75, 0.125] {
        assert_eq!(as_loud(&out, &room.music, late, late, old), 0);
    }
    Ok(())
}
