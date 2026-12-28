//! Players, takes and heard inputs on one pair of simulated streams.
use super::*;
use listen::{Ear, Gains, Intake, Listen};
use multitrack::{
    Armed, Inputs, Multitrack,
    tests::{Rig, backing, signal},
};

const THROUGH: Gains = [[1., 0.], [0., 1.]];
struct Desk {
    rig: Rig,
    out: Out,
    ear: Ear,
    stage: Stage,
    intake: Intake,
    dir: tempfile::TempDir,
}
fn listen(inputs: Inputs, gains: Gains) -> Listen {
    Listen {
        track: 0,
        inputs,
        gains,
    }
}
impl Desk {
    fn new(channels: usize, first: usize, block: usize, list: &[Listen]) -> Result<Self> {
        let mut rig = Rig::new(channels, 48000, block);
        rig.first = first;
        let (mut out, stage) = Out::prepare("one".into(), channels, first);
        let way = out.hear(48000)?;
        let (ear, intake) = Ear::prepare("one".into(), list, channels, way);
        let dir = tempfile::tempdir()?;
        Ok(Self {
            rig,
            out,
            ear,
            stage,
            intake,
            dir,
        })
    }
    fn step(&mut self) -> Vec<f32> {
        let (stage, intake) = (&mut self.stage, &mut self.intake);
        self.rig.turn(
            |out, time, now| stage.render(out, time, now),
            |data, now, late| intake.push(data, now, late),
        )
    }
    fn steps(&mut self, blocks: usize) -> Vec<f32> {
        (0..blocks).flat_map(|_| self.step()).collect()
    }
    fn arm(&self, name: &str, inputs: Inputs) -> Armed {
        Armed {
            track: 7,
            inputs,
            path: self.dir.path().join(name),
        }
    }
    fn silence(&self, frames: u64) -> Result<Player> {
        let doc = Session {
            sample_rate: 48000,
            version: 1,
            tracks: vec![],
            locations: vec![],
            minimum_frames: Some(frames),
        };
        doc.prepare(&self.dir.path().join("Silence.brotools"))
    }
}

#[test]
fn a_heard_input_never_stops_for_playback_or_a_take() -> Result<()> {
    for block in [32, 256, 1024] {
        let mut desk = Desk::new(4, 0, block, &[listen(Inputs::Stereo(2, 3), THROUGH)])?;
        // The gains reach their level, and the first block its way out.
        desk.steps(6);
        let mut heard = desk.steps(3);
        let first = desk.silence(48000)?;
        let playing = desk.out.play(first, None)?;
        heard.extend(desk.steps(5));
        drop(playing);
        heard.extend(desk.steps(1));
        for take in 0..3 {
            let armed = [desk.arm(&format!("{take}.wav"), Inputs::Mono(2))];
            let player = desk.silence(48000)?;
            let (ear, out) = (&mut desk.ear, &mut desk.out);
            let (take, playback) = Multitrack::overdub(&armed, ear, out, player, 0, None)?;
            heard.extend(desk.steps(20));
            playback.ctrl.command.store(PAUSE, SeqCst);
            heard.extend(desk.steps(3));
            let done = take.finish();
            assert_eq!((done.takes.len(), done.errors.len()), (1, 0));
            assert!(!done.takes[0].partial);
            drop(playback);
            heard.extend(desk.steps(2));
        }
        // Every sample of both inputs, one constant delay late.
        let frames = heard.as_chunks::<4>().0;
        let late = (0..6 * block).find(|late| {
            let mut all = frames.iter().zip(6 * block - late..);
            all.all(|(f, n)| f[..2] == [signal(2, n), signal(3, n)])
        });
        assert!(late.is_some(), "blocks of {block}");
    }
    Ok(())
}
#[test]
fn a_take_on_open_streams_is_in_time_with_what_was_heard() -> Result<()> {
    let mut desk = Desk::new(4, 0, 128, &[listen(Inputs::Mono(3), Gains::default())])?;
    let (music, player) = backing(desk.dir.path(), 48000, 40000)?;
    // The streams have long been running, and another player with them.
    let other = desk.silence(48000)?;
    let playing = desk.out.play(other, None)?;
    desk.steps(77);
    drop(playing);
    let armed = [
        desk.arm("Cable.wav", Inputs::Stereo(0, 1)),
        desk.arm("Other.wav", Inputs::Mono(3)),
    ];
    let from = desk.rig.now;
    let (ear, out) = (&mut desk.ear, &mut desk.out);
    let (take, playback) = Multitrack::overdub(&armed, ear, out, player, 900, None)?;
    desk.steps(100);
    playback.ctrl.command.store(PAUSE, SeqCst);
    desk.steps(5);
    let done = take.finish();
    let place = done.takes[0].placements(u64::MAX >> 1)[0];
    let wav = hound::WavReader::open(&done.takes[0].path)?;
    let taken = wav
        .into_samples::<f32>()
        .collect::<hound::Result<Vec<_>>>()?;
    let taken = &taken.as_chunks::<2>().0[place.offset as usize..];
    // It holds the music from the frame where it was asked to begin.
    assert!((900..902).contains(&place.start));
    let music = &music[place.start as usize..];
    assert!(
        taken
            .iter()
            .zip(music)
            .skip(300)
            .take(12000)
            .all(|(a, b)| a == b)
    );
    // The other track began with the same block.
    let wav = hound::WavReader::open(&done.takes[1].path)?;
    let other = wav
        .into_samples::<f32>()
        .collect::<hound::Result<Vec<_>>>()?;
    let wanted = (from..).map(|n| signal(3, n));
    assert!(other.len() > 12000 && other.into_iter().zip(wanted).all(|(a, b)| a == b));
    Ok(())
}
#[test]
fn the_next_player_starts_at_once_while_the_last_one_fades() -> Result<()> {
    let mut desk = Desk::new(2, 0, 64, &[])?;
    let (music, player) = backing(desk.dir.path(), 48000, 40000)?;
    let old = desk.out.play(player, None)?;
    desk.steps(10);
    let quiet = desk.silence(48000)?;
    let next = desk.out.play(quiet, None)?;
    let tail = desk.steps(10);
    // Nothing but the last sample of the old one, on its way to silence.
    let last = music[639];
    let tail = tail.as_chunks::<2>().0;
    for (n, f) in tail.iter().enumerate() {
        let left = (1. - (n + 1) as f32 / 240.).max(0.);
        assert!((0..2).all(|s| (f[s] - last[s] * left).abs() < 1e-5), "{n}");
    }
    assert_eq!(next.ctrl.cursor(), 640);
    desk.steps(20);
    assert!(old.ctrl.done.load(Relaxed) && !next.ctrl.done.load(Relaxed));
    // The callback let go of it, and it is freed out here.
    let ctrl = Arc::downgrade(&old.ctrl);
    drop(old);
    assert!(ctrl.upgrade().is_some());
    desk.out.sweep();
    assert!(ctrl.upgrade().is_none());
    // A player that starts anew sounds from its first sample.
    let project = desk.dir.path().join("Backing.brotools");
    let wav = desk.dir.path().join("Backing.wav");
    let player = Session::stems(&project, &[wav])?.prepare(&project)?;
    let _playing = desk.out.play(player, None)?;
    let start = desk.steps(4);
    assert!(start.as_chunks::<2>().0.iter().eq(&music[..256]));
    Ok(())
}
#[test]
fn a_callback_keeps_what_it_could_not_give_back() -> Result<()> {
    let mut desk = Desk::new(2, 0, 64, &[])?;
    // Nobody sweeps, so the way back fills up.
    let mut players = Vec::new();
    for _ in 0..40 {
        let player = desk.silence(48000)?;
        let ctrl = Arc::default();
        players.push(Arc::downgrade(&ctrl));
        let program = Box::new(Renderer::new(player, ctrl, None));
        let _ = desk.out.programs.fresh.push(program);
        desk.steps(20);
    }
    let kept = |players: &[std::sync::Weak<Control>]| {
        players.iter().filter(|p| p.upgrade().is_some()).count()
    };
    // Those refused at the door were freed here, and none in the callback.
    let taken = kept(&players);
    assert!((8..=10).contains(&taken), "{taken}");
    desk.out.sweep();
    desk.steps(60);
    desk.out.sweep();
    assert_eq!(kept(&players), 1);
    Ok(())
}
#[test]
fn a_failed_device_ends_what_runs_on_it() -> Result<()> {
    for lost in [0, 1] {
        let mut desk = Desk::new(2, 0, 128, &[])?;
        let armed = [desk.arm("Take.wav", Inputs::Mono(1))];
        let player = desk.silence(48000)?;
        let (ear, out) = (&mut desk.ear, &mut desk.out);
        let (take, playback) = Multitrack::overdub(&armed, ear, out, player, 0, None)?;
        desk.steps(40);
        assert!(!take.failed() && !playback.failed());
        match lost {
            0 => desk.ear.unplug(),
            _ => desk.out.unplug(),
        }
        assert_eq!(playback.failed(), lost == 1);
        let since = Instant::now();
        while !take.failed() {
            assert!(since.elapsed() < Duration::from_secs(10));
            desk.steps(1);
            thread::sleep(Duration::from_millis(1));
        }
        let done = take.finish();
        // By this computer's clock, the simulated output was never heard.
        let kept = done.takes.first().is_some_and(|t| t.partial);
        assert_eq!((kept, done.errors.len()), (lost == 0, lost));
        assert_eq!(
            (desk.ear.failed(), desk.out.failed()),
            (lost == 0, lost == 1)
        );
    }
    Ok(())
}
#[test]
fn a_failure_ahead_of_the_player_or_take_still_reaches_it() -> Result<()> {
    let mut desk = Desk::new(2, 0, 128, &[])?;
    let armed = [desk.arm("Take.wav", Inputs::Mono(1))];
    let player = desk.silence(48000)?;
    let (ear, out) = (&mut desk.ear, &mut desk.out);
    let (take, playback) = Multitrack::overdub(&armed, ear, out, player, 0, None)?;
    desk.steps(4);
    // Reported while the desktop held the name of the next one.
    desk.ear.fail_unseen();
    desk.out.watch.line.failed.store(true, Relaxed);
    assert!(take.failed() && playback.failed());
    assert!(take.notices().contains("playback device failed"));
    // Nothing starts on it any more.
    let player = desk.silence(48000)?;
    assert!(desk.out.play(player, None).is_err());
    assert!(take.finish().takes.iter().all(|t| t.partial));
    Ok(())
}
#[test]
fn trouble_after_a_take_is_none_of_its_business() -> Result<()> {
    let mut desk = Desk::new(2, 0, 128, &[])?;
    let armed = [desk.arm("Take.wav", Inputs::Mono(1))];
    let player = desk.silence(48000)?;
    let (ear, out) = (&mut desk.ear, &mut desk.out);
    let (take, playback) = Multitrack::overdub(&armed, ear, out, player, 0, None)?;
    desk.steps(40);
    playback.ctrl.command.store(PAUSE, SeqCst);
    desk.steps(4);
    let shared = take.shared();
    let done = take.finish();
    desk.ear.unplug();
    assert!(!shared.failed() && !done.takes[0].partial);
    Ok(())
}

#[test]
fn an_input_is_heard_from_the_first_block() -> Result<()> {
    let list = [
        listen(Inputs::Mono(5), Gains::default()),
        listen(Inputs::Mono(6), [[1.; 2], [0.; 2]]),
    ];
    let mut desk = Desk::new(8, 0, 64, &list)?;
    // Nobody sets a level in between.
    assert!(desk.steps(4).iter().any(|x| *x != 0.));
    assert!(desk.ear.levels.take(1)[1][0] > 0.);
    assert_eq!(desk.ear.levels.take(0)[1], [0.; 2]);
    assert!(desk.ear.reaches(Inputs::Mono(7)) && !desk.ear.reaches(Inputs::Stereo(0, 8)));
    Ok(())
}
#[test]
fn inputs_are_heard_as_they_are_panned_on_the_picked_pair_alone() -> Result<()> {
    let left = [[1., 0.5], [0.; 2]];
    let list = [
        listen(Inputs::Mono(5), left),
        listen(Inputs::Stereo(6, 7), Gains::default()),
    ];
    let mut desk = Desk::new(8, 2, 64, &list)?;
    let levels = desk.ear.levels.clone();
    let find = |out: &[f32], scale: [f32; 2], inputs: [usize; 2]| {
        // Whole blocks of the input, a short and constant time later.
        (0..4096).any(|from| {
            out.as_chunks::<8>().0.iter().enumerate().all(|(n, f)| {
                let wanted = [0, 1].map(|s| signal(inputs[s], from + n) * scale[s]);
                f[2..4] == wanted && f[..2] == [0.; 2] && f[4..] == [0.; 4]
            })
        })
    };
    desk.steps(20);
    assert!(find(&desk.step(), [1., 0.5], [5, 5]));
    let [l, r] = levels.take(0)[1];
    assert!(l > 0. && r == l / 2. && levels.take(1)[1] == [0.; 2]);
    levels.set(0, Gains::default());
    // Each side is panned to the other one.
    levels.set(1, [[0., 1.], [1., 0.]]);
    desk.steps(8);
    assert!(find(&desk.step(), [1.; 2], [7, 6]));
    // Both on the left.
    levels.set(1, [[1., 0.]; 2]);
    desk.steps(8);
    let last = desk.step();
    let both = |f: &[f32; 8]| f[2] != 0. && f[3] == 0.;
    assert!(last.as_chunks::<8>().0.iter().all(both));
    levels.set(1, Gains::default());
    desk.steps(8);
    assert!(desk.step().iter().all(|x| *x == 0.));
    Ok(())
}
