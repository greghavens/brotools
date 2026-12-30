//! Takes while plug-ins in helper processes fail. This program is the helper.
use super::*;
use brotools_hosting::{Helper, Hosting};

const ASKED: &str = "BROTOOLS_TEST_HELPER";

/// Not a test of its own, but what the others start.
#[test]
fn helper() {
    if std::env::var_os(ASKED).is_some() {
        let gone = || std::process::exit(0);
        let done = brotools_hosting::helper::run(std::io::stdin(), std::io::stdout(), gone);
        std::process::exit(i32::from(done.is_err()));
    }
}
fn open(id: &str) -> Result<Arc<Hosting>> {
    let mut helper = Helper::new(std::env::current_exe()?);
    let path = module_path!().split_once("::").ok_or("no path")?.1;
    helper.args = vec![
        format!("{path}::helper").into(),
        "--exact".into(),
        "--nocapture".into(),
        "--test-threads=1".into(),
    ];
    helper.env = vec![(ASKED.into(), "1".into())];
    Ok(Hosting::open(helper, id, RATE).map_err(|e| e.to_string())?)
}
/// Samples each take must reach, however slow the computer is.
const LONG: u64 = 30_000;
/// Only a take that stands still ever waits this long.
const LIMIT: Duration = Duration::from_secs(60);
#[test]
fn a_take_goes_on_whatever_a_plug_in_does() -> Result<()> {
    for (id, time, again) in [
        ("test/half", 600, false),
        ("test/crash/30", 1500, true),
        ("test/hang/30", 3500, true),
        ("test/slow/30/300", 900, false),
    ] {
        let mut desk = Desk::new()?;
        // One plays, and the other is on a track that records.
        let all = [open(id)?, open(id)?];
        let doc = desk.studio.doc.as_mut().unwrap();
        doc.minimum_frames = Some(60 * u64::from(RATE));
        doc.tracks[0].inserts = vec![all[0].insert()];
        doc.tracks[2].inserts = vec![all[1].insert()];
        desk.studio.ears.stale();
        desk.arm(&[1, 2, 3]);
        desk.studio.cursor = 5000;
        desk.record()?;
        let since = Instant::now();
        let mut heard = 0;
        // How much a turn takes depends on the computer, so each case waits for
        // what it needs. A crash is only seen once the system has let go of the
        // process, which can write a dump of it first.
        let ready = |desk: &Desk, heard: usize| {
            let Some(live) = &desk.studio.tape.live else {
                return true;
            };
            let playing = all[0].statuses();
            let done = playing.last().is_some_and(|p| {
                (id == "test/half" || p.missed() > 0) && (!again || p.restarts() > 0)
            });
            live.at >= 5000 + LONG && heard > 10 && done
        };
        while since.elapsed() < Duration::from_millis(time)
            || (!ready(&desk, heard) && since.elapsed() < LIMIT)
        {
            // A slow computer can leave a late answer enough time. Then blocks
            // come faster than any answer, for longer than one may take.
            let all = all[0].statuses();
            let none = id != "test/half" && all.last().is_some_and(|p| p.missed() == 0);
            let rush = none && since.elapsed() > Duration::from_millis(time);
            // The callbacks alone, as if the window hung as well.
            for _ in 0..if rush { 16 } else { 4 } {
                heard += usize::from(desk.turn() > 0.);
            }
            desk.poll();
            thread::sleep(Duration::from_millis(4));
        }
        let live = desk.studio.tape.live.as_ref();
        let at = live
            .ok_or_else(|| format!("{id} {}", desk.studio.status))?
            .at;
        assert!(at >= 5000 + LONG, "{id} stands still at {at}");
        assert!(heard > 10, "{id}");
        let playing = all[0].statuses();
        let playing = playing.last().ok_or("nobody plays it")?;
        if id != "test/half" {
            assert!(playing.missed() > 0 && playing.told().is_some(), "{id}");
        }
        assert_eq!(playing.restarts() > 0, again, "{id} {playing:?}");
        let given = desk.rig.now as u64;
        desk.studio.run(Action::Stop)?;
        desk.land();
        assert_eq!(desk.studio.status, "Recorded 3 tracks", "{id}");
        // Not one sample is missing or in another place.
        for (i, channels) in [(2, vec![3]), (3, vec![2, 3])] {
            let clip = desk.clips(i)[0].clone();
            assert_eq!(clip.start, 5000, "{id} {i}");
            // All that the inputs gave before the stop is there.
            let end = clip.offset + clip.frames;
            assert!(end >= given, "{id} {i} ends at {end} of {given}");
            let wanted = (0..clip.frames).flat_map(|n| {
                let at = (clip.offset + n) as usize;
                channels.iter().map(move |c| signal(*c, at))
            });
            assert!(desk.audio(&clip).into_iter().eq(wanted), "{id} {i}");
        }
    }
    Ok(())
}
