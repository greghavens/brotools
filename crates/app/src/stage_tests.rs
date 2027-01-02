//! Players, takes and heard inputs on one pair of simulated streams.
use super::*;
use brotools_engine::{MediaPool, Pan, Track};
use listen::{Ear, Intake};
use multitrack::{
    Armed, Inputs, Multitrack,
    tests::{Rig, backing, signal},
};

struct Desk {
    rig: Rig,
    out: Out,
    ear: Ear,
    stage: Stage,
    intake: Intake,
    /// All inputs hold this in place of the signal.
    constant: Option<f32>,
    /// Of the tracks that hear the inputs.
    mixer: Mixer,
    gates: Gates,
    tracks: Vec<Track>,
    dir: tempfile::TempDir,
}
fn listen(inputs: Inputs, gain: f32) -> (Inputs, Track) {
    let mut track = Track::auxiliary(format!("{inputs:?}"));
    (track.routing.auxiliary, track.gain) = (false, gain);
    (inputs, track)
}
impl Desk {
    fn new(channels: usize, first: usize, block: usize, list: &[(Inputs, Track)]) -> Result<Self> {
        let mut rig = Rig::new(channels, 48000, block);
        rig.first = first;
        let (mut out, stage) = Out::prepare("one".into(), channels, first);
        let inputs = list.iter().map(|l| l.0).collect::<Vec<_>>();
        let (ear, intake) = Ear::prepare("one".into(), &inputs, channels, 48000, &mut out)?;
        let dir = tempfile::tempdir()?;
        let tracks = list.iter().map(|l| l.1.clone()).collect::<Vec<_>>();
        let doc = Session {
            sample_rate: 48000,
            version: 1,
            tracks: tracks.clone(),
            locations: vec![],
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            minimum_frames: None,
        };
        let all = (0..list.len()).collect();
        let strips = doc.stripped(&all).0;
        let strips = strips.live_strips(dir.path(), &mut MediaPool::default(), &all, CHUNK)?;
        let mixer = strips.mixer();
        let sides = |i: &Inputs| match *i {
            Inputs::Mono(n) => [n.into(); 2],
            Inputs::Stereo(l, r) => [l.into(), r.into()],
        };
        let routes = inputs.iter().map(sides).enumerate().collect::<Vec<_>>();
        let gates = routes.iter().map(|_| AtomicBool::new(true));
        let gates = gates.collect::<Gates>();
        out.tune(strips, routes, gates.clone(), ear.way)?;
        Ok(Self {
            rig,
            out,
            ear,
            stage,
            intake,
            constant: None,
            mixer,
            gates,
            tracks,
            dir,
        })
    }
    fn set(&mut self, i: usize, change: impl Fn(&mut Track)) {
        change(&mut self.tracks[i]);
        assert!(self.mixer.set(i, &self.tracks[i]));
    }
    /// Hears input 1 through track 0 of this.
    fn tune(&mut self, doc: &Session) -> Result<()> {
        let heard = [0].into_iter().collect();
        let bare = doc.stripped(&heard).0;
        let strips = bare.live_strips(self.dir.path(), &mut MediaPool::default(), &heard, CHUNK)?;
        let gates = [AtomicBool::new(true)].into_iter().collect();
        let routes = vec![(0, [1; 2])];
        self.out.tune(strips, routes, gates, self.ear.way)
    }
    fn step(&mut self) -> Vec<f32> {
        let constant = self.constant;
        let (stage, intake) = (&mut self.stage, &mut self.intake);
        self.rig.turn(
            |out, time, now| stage.render(out, time, now),
            |data, now, late| match constant {
                Some(x) => intake.push(&vec![x; data.len()], now, late),
                None => intake.push(data, now, late),
            },
        )
    }
    fn steps(&mut self, blocks: usize) -> Vec<f32> {
        (0..blocks).flat_map(|_| self.step()).collect()
    }
    fn arm(&self, name: &str, inputs: Inputs) -> Armed {
        Armed {
            track: 7,
            inputs,
            depth: Default::default(),
            right: None,
            path: self.dir.path().join(name),
        }
    }
    fn silence(&self, frames: u64) -> Result<Player> {
        let doc = Session {
            sample_rate: 48000,
            version: 1,
            tracks: vec![],
            locations: vec![],
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            minimum_frames: Some(frames),
        };
        doc.prepare(&self.dir.path().join("Silence.brotools"))
    }
}

#[test]
fn a_heard_input_never_stops_for_playback_or_a_take() -> Result<()> {
    for block in [32, 256, 1024] {
        let mut desk = Desk::new(4, 0, block, &[listen(Inputs::Stereo(2, 3), 1.)])?;
        // The strips fade in, and the first block finds its way out.
        desk.steps(12);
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
            let (take, playback) =
                Multitrack::overdub(&armed, ear, out, player, 0, None, Default::default())?;
            heard.extend(desk.steps(20));
            playback.ctrl.command.store(PAUSE, SeqCst);
            heard.extend(desk.steps(3));
            // As the window does, wait for what is still on its way in.
            let since = Instant::now();
            while !take.reached_out() {
                assert!(since.elapsed() < Duration::from_secs(20));
                heard.extend(desk.steps(1));
                std::thread::sleep(Duration::from_millis(1));
            }
            let done = take.finish();
            assert_eq!((done.takes.len(), done.errors.len()), (1, 0));
            assert!(!done.takes[0].partial);
            drop(playback);
            heard.extend(desk.steps(2));
        }
        // Every sample of both inputs, one constant delay late.
        let frames = heard.as_chunks::<4>().0;
        let late = (0..12 * block).find(|late| {
            let mut all = frames.iter().zip(12 * block - late..);
            all.all(|(f, n)| f[..2] == [signal(2, n), signal(3, n)])
        });
        assert!(late.is_some(), "blocks of {block}");
    }
    Ok(())
}
#[test]
fn a_change_reaches_playback_and_inputs_with_one_block() -> Result<()> {
    for punched in [true, false] {
        // The second one is never changed.
        let mut desks = Vec::new();
        for _ in 0..2 {
            let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
            desk.constant = Some(0.25);
            let (_, player) = backing(desk.dir.path(), 48000, 40000)?;
            let playing = desk.out.play(player, None)?;
            let doc = Session::stems(
                &desk.dir.path().join("Backing.brotools"),
                &[desk.dir.path().join("Backing.wav")],
            )?;
            let mut track = doc.tracks[0].clone();
            let mut set =
                move |desk: &Desk, mixer: &Mixer, on: Option<bool>, gate: Option<bool>| {
                    if let Some(on) = on {
                        track.mute = !on;
                        assert!(mixer.set(0, &track));
                    }
                    if let Some(open) = gate {
                        desk.gates[0].store(open, Relaxed);
                    }
                };
            set(&desk, &playing.mixer, Some(punched), Some(!punched));
            desk.steps(20);
            desks.push((desk, playing, set));
        }
        let [(desk, playing, set), (twin, ..)] = &mut desks[..] else {
            unreachable!()
        };
        let mixer = playing.mixer.clone();
        assert_eq!(desk.steps(4), twin.steps(4));
        let change = desk.out.change();
        set(desk, &mixer, Some(!punched), None);
        assert_eq!(desk.steps(4), twin.steps(4), "after the mute");
        set(desk, &mixer, None, Some(punched));
        assert_eq!(desk.steps(4), twin.steps(4), "after the gate");
        drop(change);
        let traded = desk.steps(1);
        assert_ne!(traded, twin.steps(1));
        // Both are on their way from this very block on.
        let (from, to) = (desk.steps(8), twin.steps(8));
        let input = |x: &f32| (*x - 0.25).abs() < 1e-6;
        let tail = &from[from.len() - 4 * 64..];
        let heard = tail
            .as_chunks::<4>()
            .0
            .iter()
            .all(|f| f[..2].iter().all(input));
        assert_eq!(heard, punched);
        assert_ne!(from, to);
    }
    Ok(())
}
#[test]
fn a_change_that_runs_into_a_look_waits_for_the_next_block() -> Result<()> {
    for punched in [true, false] {
        let mut desks = Vec::new();
        for _ in 0..2 {
            let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
            desk.constant = Some(0.25);
            let (_, player) = backing(desk.dir.path(), 48000, 40000)?;
            let playing = desk.out.play(player, None)?;
            let files = ["Backing.brotools", "Backing.wav"].map(|f| desk.dir.path().join(f));
            let track = Session::stems(&files[0], &files[1..])?.tracks.remove(0);
            let side = |on: bool| Track {
                mute: !on,
                ..track.clone()
            };
            assert!(playing.mixer.set(0, &side(punched)));
            desk.gates[0].store(!punched, Relaxed);
            desk.steps(20);
            desks.push((desk, playing, side(!punched)));
        }
        let [(desk, playing, other), (twin, ..)] = &mut desks[..] else {
            unreachable!()
        };
        assert_eq!(desk.steps(4), twin.steps(4));
        // All of the punch happens after the faders were read, however long
        // the callback was held up there, and before the gates are.
        let (out, mixer) = (desk.out.line.clone(), playing.mixer.clone());
        let (gates, other) = (desk.gates.clone(), other.clone());
        desk.stage.meddle = Some(Box::new(move || {
            let _together = Change::new(out);
            assert!(mixer.set(0, &other));
            gates[0].store(punched, Relaxed);
        }));
        assert_eq!(desk.steps(1), twin.steps(1));
        assert!(desk.stage.meddle.is_none());
        // The next one takes on both.
        assert_ne!(desk.steps(1), twin.steps(1));
        let tail = desk.steps(8).split_off(4 * 64 * 6);
        let input = |f: &[f32; 4]| f[..2].iter().all(|x| (x - 0.25).abs() < 1e-6);
        assert_eq!(tail.as_chunks::<4>().0.iter().all(input), punched);
    }
    Ok(())
}
#[test]
fn a_jump_waits_for_the_faders_that_belong_to_it() -> Result<()> {
    let mut desks = Vec::new();
    for _ in 0..2 {
        let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
        desk.constant = Some(0.);
        let (_, player) = backing(desk.dir.path(), 48000, 40000)?;
        let playing = desk.out.play(player, None)?;
        desk.steps(20);
        desks.push((desk, playing));
    }
    let [(desk, playing), (twin, other)] = &mut desks[..] else {
        unreachable!()
    };
    let files = ["Backing.brotools", "Backing.wav"].map(|f| desk.dir.path().join(f));
    let mut quiet = Session::stems(&files[0], &files[1..])?.tracks.remove(0);
    quiet.gain = 0.25;
    let at = playing.ctrl.cursor();
    // The block has read its faders, and has not looked for commands yet.
    let (line, mixer) = (desk.out.line.clone(), playing.mixer.clone());
    let (ctrl, track) = (playing.ctrl.clone(), quiet.clone());
    desk.stage.after = Some(Box::new(move || {
        let _together = Change::new(line);
        ctrl.seek(30_000);
        assert!(mixer.set(0, &track));
    }));
    assert_eq!(desk.step(), twin.step());
    assert!(desk.stage.after.is_none());
    assert_eq!(playing.ctrl.position.load(Relaxed), at + 64);
    // From here on both are as if it had come between two blocks.
    assert!(other.mixer.set(0, &quiet));
    other.ctrl.seek(30_000);
    assert_eq!(desk.steps(20), twin.steps(20));
    assert_eq!(playing.ctrl.cursor(), 30_000 + 20 * 64);
    Ok(())
}
#[test]
fn a_player_runs_into_its_loop_and_ends_where_told() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // With a graph and without.
    for wired in [false, true] {
        let make = || -> Result<_> {
            let (music, _) = backing(dir.path(), 48000, 4000)?;
            let files = ["Backing.brotools", "Backing.wav"].map(|f| dir.path().join(f));
            let doc = Session::stems(&files[0], &files[1..])?;
            let player = match wired {
                true => doc.metered(&files[0], &mut MediaPool::default())?,
                false => doc.prepare(&files[0])?,
            };
            Ok((music, player))
        };
        let render = |player: &mut Player, frames: usize| {
            let mut out = vec![[0.; 2]; frames];
            player.play();
            // Blocks that fit nothing.
            out.chunks_mut(77).for_each(|out| player.render(out));
            out
        };
        let (music, mut player) = make()?;
        player.set_loop(Some(1000..2500))?;
        player.approach(400);
        assert_eq!(player.position(), 400);
        let out = render(&mut player, 5100);
        assert_eq!(out[..2100], music[400..2500]);
        assert_eq!(out[2100..3600], music[1000..2500]);
        assert_eq!(out[3600..5100], music[1000..2500]);
        // Any other jump leads into the loop.
        player.seek(400);
        assert_eq!(player.position(), 1000);

        let (music, mut player) = make()?;
        player.end_at(2000);
        player.seek(1000);
        let out = render(&mut player, 1500);
        assert_eq!(out[..760], music[1000..1760]);
        for n in 760..1000 {
            let level = (1000 - n) as f32 / 240.;
            let wanted = music[1000 + n].map(|x| x * level);
            assert!((0..2).all(|s| (out[n][s] - wanted[s]).abs() < 1e-6), "{n}");
        }
        assert!(out[1000..].iter().all(|f| *f == [0.; 2]));
        assert!(player.finished() && player.position() == 2000);
        // The end of the session is left as it is.
        let (music, mut player) = make()?;
        player.end_at(9000);
        assert_eq!(render(&mut player, 4000), music);
    }
    Ok(())
}
#[test]
fn a_cue_never_jumps_however_short_its_parts_are() {
    for (before, own) in [
        (1, 1),
        (120, 24),
        (239, 241),
        (5000, 24),
        (5000, 5000),
        (0, 24),
    ] {
        let cue = Cue {
            tracks: Arc::from([]),
            open: before..before + own,
            gone: 0,
            fade: 240,
            wait: 0,
        };
        let level = |n: u64| cue.level(n as usize);
        let steps = |range: std::ops::Range<u64>, fade: u64| {
            let step = |n: u64| (level(n) - level(n + 1)).abs();
            range.into_iter().all(|n| step(n) < 1.01 / fade as f32)
        };
        if before > 0 {
            // Closed on the last frame before the take.
            assert_eq!(level(before - 1), 0.);
            assert!(steps(0..before - 1, before.min(240)));
        }
        assert!(steps(before..before + own + 1000, 240), "{before} {own}");
        assert_eq!(level(before + own + 240), 0.);
    }
}
#[test]
fn a_led_player_follows_its_faders_only_when_told() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (music, mut player) = backing(dir.path(), 48000, 4000)?;
    let files = ["Backing.brotools", "Backing.wav"].map(|f| dir.path().join(f));
    let mut track = Session::stems(&files[0], &files[1..])?.tracks.remove(0);
    // Nothing else has prepared it for a device.
    player.lead();
    player.play();
    track.mute = true;
    assert!(player.mixer().set(0, &track));
    let mut out = [[0.; 2]; 500];
    player.render(&mut out);
    assert_eq!(out[..], music[..500]);
    player.look();
    player.render(&mut out);
    assert_eq!(out[..], music[500..1000]);
    player.accept();
    player.render(&mut out);
    assert!(out[0] != [0.; 2] && out[240..].iter().all(|f| *f == [0.; 2]));
    Ok(())
}
#[test]
fn a_player_waits_for_faders_that_belong_to_the_gates() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
    desk.constant = Some(0.25);
    desk.steps(20);
    // The input closes as the recording is about to take over.
    let (_, player) = backing(desk.dir.path(), 48000, 40000)?;
    desk.gates[0].store(false, Relaxed);
    let playing = desk.out.play(player, None)?;
    let files = ["Backing.brotools", "Backing.wav"].map(|f| desk.dir.path().join(f));
    let mut muted = Session::stems(&files[0], &files[1..])?.tracks.remove(0);
    muted.mute = true;
    // A punch runs into the very first look.
    let (out, mixer, gates) = (
        desk.out.line.clone(),
        playing.mixer.clone(),
        desk.gates.clone(),
    );
    desk.stage.meddle = Some(Box::new(move || {
        let _together = Change::new(out);
        assert!(mixer.set(0, &muted));
        gates[0].store(true, Relaxed);
    }));
    // So the recording never sounds, and the input never stops.
    let heard = desk.steps(12);
    assert!(desk.stage.meddle.is_none() && desk.stage.now.is_some());
    for (n, f) in heard.as_chunks::<4>().0.iter().enumerate() {
        assert!(f[..2].iter().all(|x| (x - 0.25).abs() < 1e-6), "{n}: {f:?}");
    }
    Ok(())
}
#[test]
fn a_take_on_open_streams_is_in_time_with_what_was_heard() -> Result<()> {
    let mut desk = Desk::new(4, 0, 128, &[listen(Inputs::Mono(3), 0.)])?;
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
    let (take, playback) =
        Multitrack::overdub(&armed, ear, out, player, 900, None, Default::default())?;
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
    let mut worker = None;
    desk.out.meter.watch(48000, -48., &mut worker)?;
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
    // Only the final pass belongs in the two browsers. No callback samples
    // were changed and a restart resets both the time and the peak history.
    let worker = worker.unwrap();
    desk.out.meter.close()?;
    desk.step();
    desk.out.meter.close()?;
    let until = Instant::now() + Duration::from_secs(5);
    while !worker.finished() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(2));
    }
    let mut expected = brotools_engine::plugins::master_meter::Meter::new(48000, -48.)?;
    expected.push(start.as_chunks::<2>().0);
    expected.gap(0);
    let measured = worker.display.lock().unwrap();
    assert_eq!(measured.sample.events(), expected.sample.events());
    assert_eq!(
        measured.reconstructed.events(),
        expected.reconstructed.events()
    );
    assert_eq!(measured.sample.peak, expected.sample.peak);
    assert_eq!(worker.missed(), 0);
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
        let (take, playback) =
            Multitrack::overdub(&armed, ear, out, player, 0, None, Default::default())?;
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
        let told = done.errors.iter().map(|e| &e.1);
        assert!(
            told.into_iter()
                .all(|e| e.contains("the playback device failed"))
        );
        assert_eq!(
            (desk.ear.failed(), desk.out.failed()),
            (lost == 0, lost == 1)
        );
    }
    Ok(())
}
#[test]
fn a_failure_reaches_the_player_and_the_take() -> Result<()> {
    // Whichever fails first is the reason, whoever learns of it first.
    for (input_first, slow) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut desk = Desk::new(2, 0, 128, &[])?;
        let armed = [desk.arm("Take.wav", Inputs::Mono(1))];
        let player = desk.silence(48000)?;
        let (ear, out) = (&mut desk.ear, &mut desk.out);
        let (take, playback) =
            Multitrack::overdub(&armed, ear, out, player, 0, None, Default::default())?;
        desk.steps(4);
        take.shared().hold(slow);
        let pause = || thread::sleep(Duration::from_millis(if slow { 5 } else { 50 }));
        if input_first {
            desk.ear.unplug();
            pause();
            desk.out.unplug();
        } else {
            desk.out.unplug();
            pause();
            desk.ear.unplug();
        }
        // The writer sees only the output.
        pause();
        assert!(take.failed() && playback.failed());
        let cause = if input_first {
            "the input device stopped"
        } else {
            "the playback device failed"
        };
        assert!(take.trouble().contains(cause), "{}", take.trouble());
        // Nothing starts on it any more.
        let player = desk.silence(48000)?;
        assert!(desk.out.play(player, None).is_err());
        assert!(take.finish().takes.iter().all(|t| t.partial));
    }
    Ok(())
}
#[test]
fn trouble_after_a_take_is_none_of_its_business() -> Result<()> {
    let mut desk = Desk::new(2, 0, 128, &[])?;
    let armed = [desk.arm("Take.wav", Inputs::Mono(1))];
    let player = desk.silence(48000)?;
    let (ear, out) = (&mut desk.ear, &mut desk.out);
    let (take, playback) =
        Multitrack::overdub(&armed, ear, out, player, 0, None, Default::default())?;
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
    let list = [listen(Inputs::Mono(5), 0.), listen(Inputs::Mono(6), 1.)];
    let mut desk = Desk::new(8, 0, 64, &list)?;
    // Nobody sets a level in between.
    assert!(desk.steps(4).iter().any(|x| *x != 0.));
    assert!(desk.mixer.take_peaks(1)[1][0] > 0.);
    assert_eq!(desk.mixer.take_peaks(0)[1], [0.; 2]);
    assert!(desk.ear.reaches(Inputs::Mono(7)) && !desk.ear.reaches(Inputs::Stereo(0, 8)));
    Ok(())
}
/// The window can turn a gate while a block is under way with the other state.
#[test]
fn a_peak_belongs_to_the_gate_that_its_block_went_by() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(0), 1.)])?;
    desk.constant = Some(0.25);
    let turn = |desk: &mut Desk, on: bool| {
        let gates = desk.gates.clone();
        desk.stage.after = Some(Box::new(move || gates[0].store(on, Relaxed)));
    };
    desk.steps(20);
    let open = [[0.25; 2]; 2];
    desk.mixer.take_peaks(0);
    turn(&mut desk, false);
    desk.step();
    assert_eq!(desk.mixer.take_peaks(0), open);
    // From the next block on nothing of it is heard.
    desk.steps(8);
    assert_eq!(desk.mixer.take_peaks(0), [[0.; 2]; 2]);
    turn(&mut desk, true);
    desk.step();
    assert_eq!(desk.mixer.take_peaks(0), [[0.; 2]; 2]);
    desk.steps(8);
    assert_eq!(desk.mixer.take_peaks(0), open);
    Ok(())
}
#[test]
fn inputs_are_heard_as_they_are_panned_on_the_picked_pair_alone() -> Result<()> {
    let pan = |left, right| {
        let (right, center) = (Some(right), 0.);
        Some(Pan {
            left,
            right,
            center,
        })
    };
    let mut list = [
        listen(Inputs::Mono(5), 1.),
        listen(Inputs::Stereo(6, 7), 0.),
    ];
    (list[0].1.balance, list[1].1.pan) = (-0.5, pan(-1., 1.));
    let mut desk = Desk::new(8, 2, 64, &list)?;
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
    let [l, r] = desk.mixer.take_peaks(0)[1];
    assert!(l > 0. && r == l / 2. && desk.mixer.take_peaks(1)[1] == [0.; 2]);
    desk.set(0, |t| t.gain = 0.);
    // Each side is panned to the other one.
    desk.set(1, |t| (t.gain, t.pan) = (1., pan(1., -1.)));
    desk.steps(8);
    assert!(find(&desk.step(), [1.; 2], [7, 6]));
    // Both on the left.
    desk.set(1, |t| t.pan = pan(-1., -1.));
    desk.steps(8);
    let last = desk.step();
    let both = |f: &[f32; 8]| f[2] != 0. && f[3] == 0.;
    assert!(last.as_chunks::<8>().0.iter().all(both));
    desk.set(1, |t| t.mute = true);
    desk.steps(8);
    assert!(desk.step().iter().all(|x| *x == 0.));
    Ok(())
}
#[test]
fn trouble_belongs_to_the_player_that_was_taken_on() -> Result<()> {
    let mut desk = Desk::new(2, 0, 64, &[])?;
    let xrun = |desk: &Desk| desk.out.line.report(cpal::ErrorKind::Xrun);
    let count = |p: &Playback| p.ctrl.notices.xruns();
    let quiet = desk.silence(48000)?;
    let old = desk.out.play(quiet, None)?;
    desk.steps(4);
    // The next two wait, and a third is refused.
    let quiet = desk.silence(48000)?;
    let next = desk.out.play(quiet, None)?;
    let quiet = desk.silence(48000)?;
    let last = desk.out.play(quiet, None)?;
    let quiet = desk.silence(48000)?;
    assert!(desk.out.play(quiet, None).is_err());
    // It is passed on with the next block, even as that one takes over.
    xrun(&desk);
    desk.steps(1);
    assert_eq!([&old, &next, &last].map(count), [1, 0, 0]);
    xrun(&desk);
    desk.steps(1);
    assert_eq!([&old, &next, &last].map(count), [1, 1, 0]);
    desk.steps(20);
    xrun(&desk);
    desk.steps(1);
    assert_eq!([&old, &next, &last].map(count), [1, 1, 1]);
    Ok(())
}
#[test]
fn nothing_plays_for_a_take_that_hears_nothing() -> Result<()> {
    for failed in [true, false] {
        let mut desk = Desk::new(2, 0, 128, &[])?;
        let armed = [desk.arm("Take.wav", Inputs::Mono(1))];
        let player = desk.silence(48000)?;
        // As a real device, which now fails or goes quiet.
        desk.ear.runs = true;
        if failed {
            desk.ear.unplug();
        }
        let (ear, out) = (&mut desk.ear, &mut desk.out);
        let Err(e) = Multitrack::overdub(&armed, ear, out, player, 0, None, Default::default())
        else {
            panic!("it recorded");
        };
        let told = "recording could not start: the input delivers no audio";
        assert!(e.to_string().starts_with(told), "{e}");
        desk.steps(3);
        assert!(desk.stage.now.is_none());
    }
    Ok(())
}
/// An input on a bus with one insert-free fader, heard on blocks of 64.
fn bused() -> Result<(Desk, Session)> {
    let (inputs, mut track) = listen(Inputs::Mono(1), 1.);
    let mut desk = Desk::new(2, 0, 64, &[(inputs, track.clone())])?;
    track.routing.output = Some("Group".into());
    let bus = Track::auxiliary("Group".into());
    let doc = Session {
        sample_rate: 48000,
        version: 1,
        tracks: vec![track, bus],
        locations: vec![],
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        minimum_frames: Some(4800),
    };
    desk.tune(&doc)?;
    Ok((desk, doc))
}
#[test]
fn a_live_bus_is_heard_once_during_insert_handoffs() -> Result<()> {
    for command in [0, PAUSE, 501] {
        let (mut desk, mut doc) = bused()?;
        let project = desk.dir.path().join("Chain.brotools");
        doc.tracks[0].mute = true;
        desk.rig.late[1] = 0;
        desk.constant = Some(0.5);
        desk.steps(20);
        let mut pool = MediaPool::default();
        let mut old = desk.out.play(doc.metered(&project, &mut pool)?, None)?;
        desk.steps(15);
        let next = desk
            .out
            .following(doc.metered(&project, &mut pool)?, &mut old, true)?;
        next.ctrl.command.store(command, SeqCst);
        for x in desk.steps(12) {
            assert!((x - 0.5).abs() < 1e-4, "{command} {x}");
        }
    }
    Ok(())
}
#[test]
fn a_live_bus_keeps_its_level_through_any_change_of_players() -> Result<()> {
    let (mut desk, mut doc) = bused()?;
    let project = desk.dir.path().join("Bused.brotools");
    doc.tracks[0].mute = true;
    // What is written is heard at once, so nothing is left to drain.
    desk.rig.late[1] = 0;
    let mut pool = MediaPool::default();
    let mut player = || doc.metered(&project, &mut pool);
    desk.constant = Some(0.5);
    desk.steps(20);
    let level = |desk: &mut Desk, blocks: usize, what: &str| {
        for x in desk.steps(blocks) {
            assert!((x - 0.5).abs() < 1e-4, "{what}: {x}");
        }
    };
    level(&mut desk, 4, "alone");
    // One after another, each before the last one has settled.
    let mut all = Vec::new();
    for blocks in [1, 1, 2, 3, 20] {
        all.push(desk.out.play(player()?, None)?);
        level(&mut desk, blocks, "replaced");
    }
    level(&mut desk, 10, "replaced");
    let last = all.pop().unwrap();
    for (command, blocks) in [
        (PAUSE, 1),
        (PLAY, 1),
        (PAUSE, 2),
        (PLAY, 20),
        (100, 2),
        (900, 20),
    ] {
        last.ctrl.command.store(command, SeqCst);
        level(&mut desk, blocks, "moved");
    }
    // To its end, which comes in the middle of a block, and gone after it.
    while !last.ctrl.done.load(Relaxed) {
        assert!(desk.rig.now < 1_000_000);
        level(&mut desk, 1, "ended");
    }
    // It gave the input back before it let go.
    assert_eq!(desk.stage.now.as_ref().map(|p| p.share[0]), Some(0.));
    drop(last);
    level(&mut desk, 20, "alone again");
    Ok(())
}
#[test]
fn new_strips_wait_for_the_first_ones_to_come_in() -> Result<()> {
    let (mut desk, doc) = bused()?;
    desk.constant = Some(0.5);
    // The input flows before anything hears it.
    while desk.stage.voices.next().is_some() {}
    assert!(desk.steps(20).iter().all(|x| *x == 0.));
    // The first ones come in with the next ones already waiting.
    desk.tune(&doc)?;
    desk.tune(&doc)?;
    let mut out = Vec::new();
    out.extend(desk.steps(20));
    // No step from one frame to the next beyond that of the fade itself.
    let start = out.iter().position(|x| *x != 0.).unwrap();
    let frames = out[start..].as_chunks::<2>().0;
    let steps = frames.windows(2).map(|w| (w[1][0] - w[0][0]).abs());
    assert!(steps.fold(0., f32::max) < 0.5 / 200.);
    assert!((frames.last().unwrap()[0] - 0.5).abs() < 1e-4);
    Ok(())
}
#[test]
fn a_live_bus_keeps_its_level_while_delays_fill() -> Result<()> {
    use brotools_engine::plugins::Insert;
    // Look-ahead beside the bus, ahead of it, and on a second bus after it.
    for place in 0..3 {
        let (mut desk, mut doc) = bused()?;
        desk.constant = Some(0.5);
        let ahead = || {
            let mut gate = Insert::new("gate");
            // It only waits, and lets everything through.
            gate.params
                .extend([("look_ahead".into(), 1.), ("range".into(), 0.)]);
            vec![gate]
        };
        let mut quiet = listen(Inputs::Mono(0), 1.).1;
        (quiet.name, quiet.inserts) = ("Quiet".into(), ahead());
        if place > 0 {
            quiet.routing.output = Some("Group".into());
        }
        doc.tracks.push(quiet);
        if place == 2 {
            let mut last = Track::auxiliary("Last".into());
            last.inserts = ahead();
            doc.tracks[1].routing.output = Some("Last".into());
            doc.tracks.push(last);
            desk.steps(20);
            desk.tune(&doc)?;
        }
        doc.tracks[0].mute = true;
        let project = desk.dir.path().join("Ahead.brotools");
        let mut pool = MediaPool::default();
        desk.steps(20);
        let player = doc.metered(&project, &mut pool)?;
        assert!(player.latency() > 64, "{place}");
        let playback = desk.out.play(player, None)?;
        for (seek, blocks) in [(0, 40), (101, 1), (301, 2), (501, 4), (PAUSE, 3), (PLAY, 9)] {
            if seek > 0 {
                playback.ctrl.command.store(seek, SeqCst);
            }
            for x in desk.steps(blocks) {
                assert!((x - 0.5).abs() < 1e-4, "{place} {seek}: {x}");
            }
        }
        drop(playback);
        assert!(desk.steps(20).iter().all(|x| (x - 0.5).abs() < 1e-4));
    }
    Ok(())
}
/// Whatever the last one still plays before the next one starts.
#[test]
fn a_player_follows_the_last_one_to_the_frame() -> Result<()> {
    for retired in [false, true] {
        let mut desk = Desk::new(2, 0, 256, &[])?;
        let player = desk.silence(48_000)?;
        let mut last = desk.out.play(player, None)?;
        desk.steps(4);
        let seen = last.ctrl.position.load(Relaxed);
        assert!(seen > 0);
        // A change holds the next one back while the last one plays.
        let change = desk.out.change();
        let player = desk.silence(48_000)?;
        let next = desk.out.follow(player, &mut last)?;
        desk.step();
        let one = last.ctrl.position.load(Relaxed) - seen;
        assert!(one > 0);
        if retired {
            last.ctrl.retire.store(true, Relaxed);
            desk.step();
        }
        drop(change);
        desk.step();
        assert_eq!(next.ctrl.position.load(Relaxed), seen + 2 * one);
        assert!(last.ctrl.retire.load(Relaxed));
    }
    Ok(())
}
/// Two follow each other before either has started.
#[test]
fn what_is_heard_plays_until_the_next_one_starts() -> Result<()> {
    let mut desk = Desk::new(2, 0, 256, &[])?;
    let player = desk.silence(48_000)?;
    let mut a = desk.out.play(player, None)?;
    desk.steps(4);
    let first = a.ctrl.clone();
    let change = desk.out.change();
    let player = desk.silence(48_000)?;
    let mut b = desk.out.follow(player, &mut a)?;
    drop(a);
    let player = desk.silence(48_000)?;
    let c = desk.out.follow(player, &mut b)?;
    let second = b.ctrl.clone();
    drop(b);
    let mut at = first.position.load(Relaxed);
    for _ in 0..3 {
        desk.step();
        let now = first.position.load(Relaxed);
        assert!(now > at && !first.retire.load(Relaxed));
        at = now;
    }
    drop(change);
    desk.step();
    assert!(first.retire.load(Relaxed));
    assert!(second.position.load(Relaxed) > at);
    // The last one takes over once the first is silent.
    desk.steps(20);
    assert!(second.retire.load(Relaxed) && !c.ctrl.retire.load(Relaxed));
    let blocks = (c.ctrl.position.load(Relaxed) - at) / 256;
    assert_eq!(blocks, 21);
    Ok(())
}
/// Stop reaches what is heard, not only the last of those that wait.
#[test]
fn a_stop_ends_all_that_follow_each_other() -> Result<()> {
    let mut desk = Desk::new(2, 0, 256, &[])?;
    let player = desk.silence(48_000)?;
    let mut a = desk.out.play(player, None)?;
    desk.steps(4);
    let player = desk.silence(48_000)?;
    let mut b = desk.out.follow(player, &mut a)?;
    let player = desk.silence(48_000)?;
    let c = desk.out.follow(player, &mut b)?;
    let all = [&a, &b, &c].map(|p| p.ctrl.clone());
    drop((a, b));
    c.ctrl.end();
    drop(c);
    desk.step();
    // Whoever has stopped is back at the start.
    assert_eq!(all.each_ref().map(|c| c.position.load(Relaxed)), [0; 3]);
    desk.steps(40);
    assert!(all.iter().all(|c| c.done.load(Relaxed)));
    // The next one is none of them.
    let player = desk.silence(48_000)?;
    let next = desk.out.play(player, None)?;
    desk.steps(2);
    assert!(next.ctrl.position.load(Relaxed) > 0);
    Ok(())
}
/// The player starts right after the count-off, wherever that ends in a block,
/// and inputs are heard all along.
#[test]
fn a_count_off_ends_exact_to_the_sample() -> Result<()> {
    for (block, wait) in [(64, 1), (256, 1000), (1024, 4096), (480, 12_345)] {
        let mut desk = Desk::new(4, 0, block, &[listen(Inputs::Mono(3), 1.)])?;
        desk.constant = Some(0.25);
        let (music, player) = backing(desk.dir.path(), 48000, 40_000)?;
        desk.steps(20);
        let playing = desk.out.play_cued(player, None, None, wait.into())?;
        assert_eq!(playing.ctrl.waits.load(Relaxed), wait);
        let heard = desk.steps(20_000 / block);
        let left = heard.as_chunks::<4>().0.iter().map(|f| f[0]);
        let wanted = (0..wait).map(|_| 0.).chain(music.iter().map(|m| m[0]));
        let wanted = wanted.map(|x| (x + 0.25).clamp(-1., 1.));
        for (n, (a, b)) in left.zip(wanted).enumerate() {
            assert!((a - b).abs() < 1e-6, "{block} {wait} {n}: {a} {b}");
        }
        assert_eq!(playing.ctrl.waits.load(Relaxed), 0);
    }
    Ok(())
}
#[test]
fn a_pause_ends_the_count_off_and_a_seek_leaves_it() -> Result<()> {
    let mut desk = Desk::new(4, 0, 256, &[])?;
    let (_, player) = backing(desk.dir.path(), 48000, 40_000)?;
    let playing = desk.out.play_cued(player, None, None, 5000.into())?;
    desk.steps(4);
    playing.ctrl.seek(9000);
    desk.steps(4);
    assert_eq!(playing.ctrl.waits.load(Relaxed), 5000 - 8 * 256);
    assert_eq!(playing.ctrl.cursor(), 9000);
    playing.ctrl.command.store(PAUSE, SeqCst);
    // At once, not when its bars have passed.
    let mut heard = desk.steps(2);
    assert_eq!(playing.ctrl.waits.load(Relaxed), 0);
    heard.extend(desk.steps(40));
    assert!(heard.iter().all(|x| *x == 0.));
    assert_eq!(playing.ctrl.cursor(), 9000);
    Ok(())
}
#[test]
fn a_player_that_follows_goes_on_with_the_count_off() -> Result<()> {
    let mut desk = Desk::new(4, 0, 256, &[])?;
    let (music, player) = backing(desk.dir.path(), 48000, 40_000)?;
    let mut old = desk.out.play_cued(player, None, None, 5000.into())?;
    let mut heard = desk.steps(4);
    let (_, player) = backing(desk.dir.path(), 48000, 40_000)?;
    let next = desk.out.follow(player, &mut old)?;
    assert_eq!(next.ctrl.waits.load(Relaxed), 5000 - 4 * 256);
    heard.extend(desk.steps(40));
    let left = heard.as_chunks::<4>().0.iter().map(|f| f[0]);
    let wanted = (0..5000).map(|_| 0.).chain(music.iter().map(|m| m[0]));
    assert!(left.zip(wanted).all(|(a, b)| (a - b).abs() < 1e-6));
    Ok(())
}
#[test]
fn a_cue_hears_the_inputs_in_the_count_off() {
    let cue = |wait| Cue {
        tracks: Arc::from([]),
        open: 1000..2000,
        gone: 0,
        fade: 240,
        wait,
    };
    let (plain, late) = (cue(0), cue(700));
    assert!((0..700).all(|n| late.level(n) == 1.));
    assert!((0..4000).all(|n| late.level(n + 700) == plain.level(n)));
}
/// Input 1 through a compressor that hears the backing, which nobody else does.
#[test]
fn a_count_off_leaves_keys_and_live_buses_in_step() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let heard = |wait: u64| -> Result<Vec<f32>> {
        let (mut desk, mut doc) = bused()?;
        desk.constant = Some(0.5);
        backing(desk.dir.path(), 48000, 40_000)?;
        let path = desk.dir.path().join("Backing.brotools");
        let wav = desk.dir.path().join("Backing.wav");
        let mut key = Session::stems(&path, &[wav])?.tracks.remove(0);
        key.name = "Key".into();
        key.routing.output = Some("Nowhere".into());
        let mut nowhere = Track::auxiliary("Nowhere".into());
        nowhere.mute = true;
        doc.tracks.extend([key, nowhere]);
        let mut comp = Insert::new("comp");
        comp.params = [("threshold", -30.), ("ratio", 10.)]
            .map(|(n, x)| (n.to_owned(), x))
            .into();
        comp.key = Some("Key".into());
        doc.tracks[0].inserts = vec![comp];
        // The strips it came with are taken up first.
        desk.steps(8);
        desk.tune(&doc)?;
        desk.steps(60);
        let mut pool = MediaPool::default();
        let mut played = doc.clone();
        played.tracks[0].mute = true;
        let mut player = played.metered(&path, &mut pool)?;
        let sources = doc.key_sources(&[0].into_iter().collect());
        assert_eq!(sources.len(), 1);
        played.add_keys(&mut player, &path, &mut pool, &sources, CHUNK)?;
        let playing = desk.out.play_cued(player, None, None, wait.into())?;
        let quiet = desk.steps(wait as usize / 64);
        // Uncompressed, as nothing is played yet.
        assert!(quiet.iter().all(|x| (x - 0.5).abs() < 1e-4));
        let out = desk.steps(60);
        drop(playing);
        Ok(out)
    };
    let (plain, late) = (heard(0)?, heard(64 * 41)?);
    assert!(plain.iter().any(|x| *x < 0.4), "the key does nothing");
    let off = plain.iter().zip(&late).map(|(a, b)| (a - b).abs());
    assert!(off.fold(0., f32::max) < 1e-4);
    Ok(())
}
#[test]
fn a_change_within_another_ends_with_that() -> Result<()> {
    let desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
    let before = desk.out.changes();
    let whole = desk.out.change();
    for _ in 0..2 {
        drop(desk.out.change());
        // Blocks still keep to what they had.
        assert_eq!(desk.out.changes(), before + 1);
    }
    drop(whole);
    assert_eq!(desk.out.changes(), before + 2);
    Ok(())
}
/// A player of a session that is all ones.
fn steady(dir: &Path) -> Result<Player> {
    let [path, wav] = ["Steady.brotools", "Steady.wav"].map(|f| dir.join(f));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut file = hound::WavWriter::create(&wav, spec)?;
    (0..48_000).try_for_each(|_| file.write_sample(1f32))?;
    file.finalize()?;
    let doc = Session::stems(&path, &[wav])?;
    doc.metered(&path, &mut MediaPool::default())
}
fn flat(gain: f32) -> brotools_engine::Curves {
    let point = brotools_engine::GainPoint {
        frame: 0,
        gain,
        step: false,
    };
    brotools_engine::Curves::new(vec![vec![point].into()])
}
/// The curves of the last one must not cost one before it its own.
#[test]
fn players_that_follow_each_other_keep_their_own_curves() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
    desk.constant = Some(0.);
    let mut a = desk.out.play(steady(desk.dir.path())?, None)?;
    let full = desk.steps(40)[1];
    let change = desk.out.change();
    let mut b = desk.out.follow(steady(desk.dir.path())?, &mut a)?;
    desk.out.turn(&b, flat(0.2))?;
    let c = desk.out.follow(steady(desk.dir.path())?, &mut b)?;
    desk.out.turn(&c, flat(0.6))?;
    drop(change);
    let heard = desk.steps(100);
    let lowest = heard.chunks(4).map(|f| f[1]).fold(full, f32::min) / full;
    assert!((lowest - 0.2).abs() < 0.01, "{lowest}");
    let last = heard[heard.len() - 3] / full;
    assert!((last - 0.6).abs() < 0.01, "{last}");
    Ok(())
}
#[test]
fn curves_wait_until_the_last_ones_have_faded() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
    desk.constant = Some(0.);
    let player = steady(desk.dir.path())?;
    let playing = desk.out.play(player, None)?;
    let mut last = desk.steps(40)[1];
    // The second and the third come within the fade of the one before.
    for (gain, blocks) in [(0.2, 1), (0.8, 1), (0.4, 20)] {
        desk.out.turn(&playing, flat(gain))?;
        for f in desk.steps(blocks).as_chunks::<4>().0 {
            assert!((f[1] - last).abs() < 0.02, "from {last} to {}", f[1]);
            last = f[1];
        }
    }
    assert!((last - 0.4).abs() < 1e-4, "{last}");
    Ok(())
}
/// The curves that a jump has replaced must not be taken for new ones.
#[test]
fn a_jump_in_a_fade_keeps_the_curves_it_took_along() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
    desk.constant = Some(0.);
    let playing = desk.out.play(steady(desk.dir.path())?, None)?;
    let full = desk.steps(40)[1];
    desk.out.turn(&playing, flat(0.2))?;
    desk.step();
    {
        let _together = desk.out.change();
        desk.out.turn(&playing, flat(0.8))?;
        playing.ctrl.seek(1_000);
    }
    let heard = desk.steps(40);
    let last = heard[heard.len() - 3] / full;
    assert!((last - 0.8).abs() < 0.01, "{last}");
    Ok(())
}
/// What is heard of the first strip.
fn taken(play: &Playback) -> [u64; 3] {
    let mut out = [0; 3];
    let now = play
        .ctrl
        .moment_with(&mut |side| out = play.mixer.taken(0, side)[0]);
    assert!(now.is_some());
    out
}
#[test]
fn a_jump_takes_along_what_waits_for_a_fade() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[listen(Inputs::Mono(3), 1.)])?;
    desk.constant = Some(0.);
    let (_, player) = backing(desk.dir.path(), 48000, 40000)?;
    let playing = desk.out.play(player, None)?;
    desk.steps(20);
    // The second one comes while the first still fades in, but the jump leaves
    // nothing of that. The last one waits for the third.
    let jump = Some(30_000);
    for (gain, mark, jump) in [
        (0.2, 1, None),
        (0.8, 2, jump),
        (0.4, 3, None),
        (0.6, 4, None),
    ] {
        let at = playing.ctrl.cursor();
        {
            let _together = desk.out.change();
            desk.out.turn(&playing, flat(gain))?;
            playing.mixer.mark(0, mark);
            if let Some(to) = jump {
                playing.ctrl.seek(to);
            }
        }
        desk.step();
        let first = [mark, jump.unwrap_or(at), 0];
        assert_eq!(taken(&playing) == first, mark < 4, "{mark}");
    }
    desk.steps(8);
    let [mark, at, _] = taken(&playing);
    assert_eq!(mark, 4);
    assert!(at > 30_128, "{at}");
    // What is heard already is told of again wherever playback goes.
    playing.ctrl.seek(10_000);
    desk.step();
    assert_eq!(taken(&playing), [4, 10_000, 0]);
    Ok(())
}
#[test]
fn a_change_reaches_a_count_off_with_one_block() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[])?;
    let (_, sound) = backing(desk.dir.path(), 48000, 40_000)?;
    let files = ["Backing.brotools", "Backing.wav"].map(|f| desk.dir.path().join(f));
    let mut muted = Session::stems(&files[0], &files[1..])?.tracks.remove(0);
    muted.mute = true;
    let count = Count {
        silence: 0,
        due: None,
        frames: 20_000,
        player: Some(sound),
    };
    let playing = desk
        .out
        .play_cued(desk.silence(48_000)?, None, None, count)?;
    let loud = |heard: &[f32]| heard.iter().any(|x| x.abs() > 1e-3);
    assert!(loud(&desk.steps(20)));
    // It runs into the look, so this block keeps what it had.
    let out = desk.out.line.clone();
    let mixer = playing.count.as_ref().unwrap().0.clone();
    let held = Arc::new(std::sync::Mutex::new(None));
    let keep = held.clone();
    desk.stage.meddle = Some(Box::new(move || {
        *keep.lock().unwrap() = Some(Change::new(out));
        assert!(mixer.set(0, &muted));
    }));
    // As long as the change goes on, nothing of it is heard.
    assert!(loud(&desk.steps(40).split_off(30 * 64 * 4)));
    held.lock().unwrap().take();
    assert!(!loud(&desk.steps(40).split_off(30 * 64 * 4)));
    Ok(())
}

fn output(name: &str, first: u16, stereo: bool) -> brotools_engine::HardwareOutput {
    let name = name.into();
    brotools_engine::HardwareOutput {
        name,
        first,
        stereo,
        ..Default::default()
    }
}
/// A full level on one track that sends to these outputs, each at its gain.
fn sent(dir: &Path, to: &[(brotools_engine::HardwareOutput, f32)]) -> Result<Session> {
    drop(steady(dir)?);
    let mut doc = Session::stems(&dir.join("Steady.brotools"), &[dir.join("Steady.wav")])?;
    for (output, gain) in to {
        doc.tracks[0].routing.sends.push(brotools_engine::Send {
            bus: output.name.clone(),
            gain: *gain,
            ..Default::default()
        });
        doc.outputs.push(output.clone());
    }
    Ok(doc)
}
/// The largest step from one frame to the next on this channel.
fn step_of(heard: &[f32], channels: usize, channel: usize) -> f32 {
    let all = heard.chunks_exact(channels).map(|f| f[channel]);
    let all = all.collect::<Vec<_>>();
    let steps = all.windows(2).map(|w| (w[1] - w[0]).abs());
    steps.fold(0., f32::max)
}
#[test]
fn dedicated_audition_keeps_preview_off_master() -> Result<()> {
    for stereo in [true, false] {
        let mut desk = Desk::new(4, 0, 64, &[])?;
        let doc = sent(desk.dir.path(), &[])?;
        let path = desk.dir.path().join("Steady.brotools");
        let pick = |first| Some(audio_io::Pick { first, stereo });
        assert!(desk.out.audition(doc.prepare(&path)?, pick(4)).is_err());
        let preview = desk.out.audition(doc.prepare(&path)?, pick(2))?;
        for frame in desk.steps(8).as_chunks::<4>().0 {
            assert_eq!(frame, &[0., 0., 1., f32::from(stereo)]);
        }
        drop(preview);
        for frame in desk.steps(8).as_chunks::<4>().0 {
            assert_eq!(&frame[..2], &[0., 0.]);
        }
    }
    Ok(())
}
#[test]
fn each_output_plays_on_its_own_channels() -> Result<()> {
    for block in [32, 480, 4096] {
        let mut desk = Desk::new(8, 0, block, &[])?;
        let doc = sent(
            desk.dir.path(),
            &[
                (output("Cans", 2, true), 0.5),
                (output("Beside", 3, true), 0.125),
                (output("Wedge", 5, false), 0.25),
                // The device has no such channels.
                (output("Edge", 7, true), 1.),
                (output("Far", 60, true), 1.),
            ],
        )?;
        let path = desk.dir.path().join("Steady.brotools");
        let playing = desk.out.play(doc.prepare(&path)?, None)?;
        let heard = desk.steps(9600 / block);
        for (n, frame) in heard.as_chunks::<8>().0.iter().enumerate() {
            assert_eq!(
                *frame,
                [1., 1., 0.5, 0.625, 0.125, 0.25, 0., 0.],
                "{block} {n}"
            );
        }
        // The meter is that of the master.
        assert_eq!(desk.out.take_peak(), [1.; 2]);
        drop(playing);
    }
    Ok(())
}
fn delayed_player(desk: &Desk, inserts: usize, repeat: bool) -> Result<Player> {
    let path = desk.dir.path().join("Backing.brotools");
    let mut doc = Session::stems(&path, &[desk.dir.path().join("Backing.wav")])?;
    let mut quiet = listen(Inputs::Mono(0), 1.).1;
    quiet.name = "Quiet".into();
    let mut gate = brotools_engine::plugins::Insert::new("gate");
    gate.params
        .extend([("look_ahead".into(), 1.), ("range".into(), 0.)]);
    quiet.inserts = vec![gate; inserts];
    doc.tracks.push(quiet);
    let mut p = doc.prepare(&path)?;
    assert_eq!(p.latency(), 96 * inserts);
    if repeat {
        p.set_loop(Some(0..773))?;
    }
    Ok(p)
}
// Optional local timing probe. No clock reads or reporting in the actual callback.
fn time_handoffs() -> Result<()> {
    for block in [32, 64, 128] {
        let mut times = Vec::new();
        for round in 0..64 {
            let mut desk = Desk::new(2, 0, block, &[])?;
            drop(backing(desk.dir.path(), 48_000, 4800)?);
            let make = |count| -> Result<Player> {
                let path = desk.dir.path().join("Backing.brotools");
                let mut doc = Session::stems(&path, &[desk.dir.path().join("Backing.wav")])?;
                let mut gate = brotools_engine::plugins::Insert::new("gate");
                gate.params
                    .extend([("look_ahead".into(), 1.), ("range".into(), 0.)]);
                doc.tracks[0].inserts = vec![gate; count];
                for i in 1..24 {
                    let mut copy = doc.tracks[0].clone();
                    copy.name = format!("Layer {i}");
                    copy.inserts.clear();
                    copy.gain = 0.01;
                    doc.tracks.push(copy);
                }
                doc.prepare(&path)
            };
            let (old, new) = (make(0)?, make(3)?);
            assert_eq!(new.latency(), 288);
            let mut prior = desk.out.play(old, None)?;
            desk.steps(10);
            let next = desk.out.following(new, &mut prior, true)?;
            // A seek may wait for a 240-frame transition before 288 frames of warmup
            // and another 240-frame fade. Keep whole spare blocks at either end.
            for n in 0..(1024usize.div_ceil(block) + 4) {
                if n == 1 {
                    next.ctrl.seek(512);
                }
                let mut elapsed = std::time::Duration::ZERO;
                let samples = desk.rig.turn(
                    |out, time, now| {
                        let start = std::time::Instant::now();
                        desk.stage.render(out, time, now);
                        elapsed = start.elapsed();
                    },
                    |data, now, late| desk.intake.push(data, now, late),
                );
                assert!(samples.iter().all(|x| x.is_finite()));
                if round >= 4 {
                    times.push(elapsed.as_nanos());
                }
            }
            assert!(next.ctrl.begun.load(Acquire));
            assert_eq!(next.ctrl.pending_seek(), Ok(None));
            assert!(prior.ctrl.done.load(Acquire));
        }
        times.sort_unstable();
        let over = times
            .iter()
            .filter(|&&n| n * 48_000 > block as u128 * 1_000_000_000)
            .count();
        eprintln!(
            "handoff block={block} n={} p99_ns={} max_ns={} over={over}",
            times.len(),
            times[(times.len() * 99).div_ceil(100) - 1],
            times.last().unwrap()
        );
    }
    Ok(())
}

#[test]
fn compensated_insert_changes_do_not_repeat_or_skip_audio() -> Result<()> {
    if std::env::var_os("BROTOOLS_HANDOFF_TIMING").as_deref() == Some(std::ffi::OsStr::new("1")) {
        time_handoffs()?;
    }
    for (before, after, block, repeat) in [
        (0, 1, 64, false),
        (1, 0, 127, false),
        (2, 1, 32, true),
        (1, 3, 127, true),
        (1, 1, 255, false),
    ] {
        let mut desk = Desk::new(2, 0, block, &[])?;
        drop(backing(desk.dir.path(), 48_000, 48_000)?);
        let mut reference = delayed_player(&desk, 0, repeat)?;
        reference.play();
        let mut target = vec![[0.; 2]; 12_000];
        reference.render(&mut target);
        let old = delayed_player(&desk, before, repeat)?;
        let new = delayed_player(&desk, after, repeat)?;
        let mut prior = desk.out.play(old, None)?;
        let elapsed = desk.steps(18).len() / 2;
        let next = desk.out.following(new, &mut prior, true)?;
        let actual = desk.steps(16);
        let start = elapsed - before * 96;
        for (n, frame) in actual.as_chunks::<2>().0.iter().enumerate() {
            let wanted = target[start + n];
            assert!(
                frame.iter().zip(wanted).all(|(x, y)| (x - y).abs() < 1e-5),
                "{before}->{after} ({block}) at {n}: {frame:?} expected {wanted:?}"
            );
        }
        let at = start + actual.len() / 2 + after * 96;
        let pass = next.ctrl.moment().unwrap();
        assert_eq!(pass.at, if repeat { at as u64 % 773 } else { at as u64 });
        assert_eq!(pass.turns, if repeat { at as u64 / 773 } else { 0 });
    }
    Ok(())
}
#[test]
fn compensated_insert_warmup_feeds_live_buses_once_and_stops_both_players() -> Result<()> {
    for stop in [true, false] {
        let (mut desk, mut doc) = bused()?;
        desk.rig.late[1] = 0;
        let path = desk.dir.path().join("Live.brotools");
        doc.tracks[0].mute = true;
        desk.constant = Some(0.5);
        desk.steps(24);
        let mut pool = MediaPool::default();
        let mut prior = desk.out.play(doc.metered(&path, &mut pool)?, None)?;
        desk.steps(12);
        let mut gate = brotools_engine::plugins::Insert::new("gate");
        gate.params
            .extend([("look_ahead".into(), 1.), ("range".into(), 0.)]);
        doc.tracks[1].inserts = vec![gate; 3];
        let player = doc.metered(&path, &mut pool)?;
        assert_eq!(player.latency(), 288);
        let next = desk.out.following(player, &mut prior, true)?;
        let mut heard = desk.steps(2);
        assert!(!next.ctrl.begun.load(Acquire));
        if stop {
            next.ctrl.end();
        }
        heard.extend(desk.steps(16));
        for (n, x) in heard.into_iter().enumerate() {
            assert!((x - 0.5).abs() < 1e-4, "{stop} {n}: {x}");
        }
        assert!(prior.ctrl.done.load(Acquire));
        assert_eq!(next.ctrl.done.load(Acquire), stop);
    }
    Ok(())
}
#[test]
fn compensated_insert_warmup_keeps_alignment_when_resumed() -> Result<()> {
    let mut desk = Desk::new(2, 0, 32, &[])?;
    drop(backing(desk.dir.path(), 48_000, 48_000)?);
    let mut prior = desk.out.play(delayed_player(&desk, 0, false)?, None)?;
    desk.steps(10);
    let next = desk
        .out
        .following(delayed_player(&desk, 3, false)?, &mut prior, true)?;
    desk.steps(2);
    next.ctrl.command.store(PAUSE, SeqCst);
    desk.steps(5);
    assert_eq!(next.ctrl.reached(), 12 * 32);
    next.ctrl.command.store(PLAY, SeqCst);
    desk.steps(24);
    assert!(next.ctrl.begun.load(Acquire));
    assert_eq!(next.ctrl.reached(), 36 * 32 + 288);
    Ok(())
}
#[test]
fn compensated_insert_warmup_restarts_if_pause_prevents_the_trim_transfer() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let dir = tempfile::tempdir()?;
    drop(backing(dir.path(), 48000, 48000)?);
    let path = dir.path().join("Backing.brotools");
    let mut doc = Session::stems(&path, &[dir.path().join("Backing.wav")])?;
    let mut gate = Insert::new("gate");
    gate.params
        .extend([("look_ahead".into(), 1.), ("range".into(), 0.)]);
    let mut trim = Insert::new("trim");
    trim.moves.insert(
        "gain".into(),
        vec![brotools_engine::GainPoint {
            frame: 0,
            gain: 0.5,
            step: true,
        }]
        .into(),
    );
    let mut other = doc.tracks[0].clone();
    other.name = "Longer".into();
    other.inserts = vec![gate.clone(), gate.clone()];
    doc.tracks.push(other);
    doc.tracks[0].inserts = vec![gate, trim];
    let mut old = Renderer::new(doc.prepare(&path)?, Arc::default(), None);
    let mut incoming = doc.prepare(&path)?;
    let controls = old.player.controls();
    let live = controls[0][1].as_ref().unwrap();
    assert!(!incoming.plan_padded_trim_handoff(live, 0, 1, 192));
    assert!(incoming.plan_padded_trim_handoff(live, 0, 1, 96));
    let mut new = Renderer::new(incoming, Arc::default(), None);
    assert!(new.prime(&old));
    for n in [83, 13] {
        let mut block = [[0.; 2]; 83];
        new.warm_up(&mut block[..n], &[]);
        old.fill(&mut block[..n], &[]);
        if n == 83 {
            assert_eq!(new.warm, Some(109));
            assert_eq!(new.warm_span(&old, 109), 13);
        }
    }
    assert_eq!(new.warm, Some(96));
    // Pause arrived just after the stage collected commands.
    new.ctrl.command.store(PAUSE, SeqCst);
    new.warm_span(&old, 96);
    assert_eq!(new.warm, None);
    assert_eq!(new.ctrl.take(), (PAUSE, None));
    assert!(new.prime(&old));
    assert_eq!(new.warm, Some(192));
    Ok(())
}
#[test]
fn compensated_insert_warmup_tracks_pause_seek_and_replacement() -> Result<()> {
    let mut desk = Desk::new(2, 0, 32, &[])?;
    drop(backing(desk.dir.path(), 48_000, 48_000)?);
    let old = delayed_player(&desk, 0, false)?;
    let mut prior = desk.out.play(old, None)?;
    desk.steps(12);
    let mut next = desk
        .out
        .following(delayed_player(&desk, 3, false)?, &mut prior, true)?;
    desk.steps(2);
    let at = next.ctrl.reached();
    assert_eq!(at, prior.ctrl.reached());
    assert!(!next.ctrl.begun.load(Acquire));
    next.ctrl.command.store(PAUSE, SeqCst);
    desk.steps(3);
    assert_eq!(next.ctrl.reached(), at);
    next.ctrl.seek(2300);
    desk.step();
    assert_eq!(prior.ctrl.reached(), 2300);
    assert_eq!(next.ctrl.pending_seek(), Ok(None));
    next.ctrl.command.store(PLAY, SeqCst);
    desk.steps(10);
    let last = desk
        .out
        .following(delayed_player(&desk, 1, false)?, &mut next, true)?;
    desk.steps(15);
    assert!(last.ctrl.begun.load(Acquire));
    assert_eq!(last.ctrl.reached(), 2300 + 25 * 32 + 96);
    assert!(next.ctrl.done.load(Acquire));
    Ok(())
}
#[test]
fn insert_changes_fade_both_running_programs_on_every_output() -> Result<()> {
    for block in [32, 64, 480] {
        let mut desk = Desk::new(4, 0, block, &[])?;
        let mut doc = sent(desk.dir.path(), &[(output("Cans", 2, true), 0.5)])?;
        let path = desk.dir.path().join("Steady.brotools");
        let mut last = desk.out.play(doc.prepare(&path)?, None)?;
        desk.steps(10);
        let at = last.ctrl.reached();
        doc.tracks[0].gain = 0.25;
        let next = desk.out.following(doc.prepare(&path)?, &mut last, true)?;
        let heard = desk.steps(12);
        for (n, frame) in heard.as_chunks::<4>().0.iter().enumerate() {
            let gain = 1. - 0.75 * ((n + 1) as f32 / 240.).min(1.);
            for (&got, want) in frame.iter().zip([gain, gain, 0.5 * gain, 0.5 * gain]) {
                assert!(
                    (got - want).abs() < 1e-5,
                    "block {block} frame {n}: {got} vs {want}"
                );
            }
        }
        assert_eq!(next.ctrl.reached(), at + (heard.len() / 4) as u64);
        assert_eq!(last.ctrl.reached(), at);
    }
    // Remove both a compensated insert and its send. Only the retiring
    // player has this output, including when the ramp ends mid-block.
    for block in [32, 127, 480] {
        let mut desk = Desk::new(4, 0, block, &[])?;
        let mut doc = sent(desk.dir.path(), &[(output("Cue", 2, true), 0.5)])?;
        let path = desk.dir.path().join("Steady.brotools");
        let mut gate = brotools_engine::plugins::Insert::new("gate");
        gate.params
            .extend([("look_ahead".into(), 1.), ("range".into(), 0.)]);
        doc.tracks[0].inserts.push(gate);
        let old = doc.prepare(&path)?;
        assert_eq!(old.latency(), 96);
        let mut playing = desk.out.play(old, None)?;
        desk.steps(20);
        doc.tracks[0].inserts.clear();
        doc.tracks[0].routing.sends.clear();
        doc.outputs.clear();
        let next = desk
            .out
            .following(doc.prepare(&path)?, &mut playing, true)?;
        let heard = desk.steps(24);
        let mut ramp = 0;
        for frame in heard.as_chunks::<4>().0 {
            assert!((frame[0] - 1.).abs() < 1e-5 && (frame[1] - 1.).abs() < 1e-5);
            if ramp > 0 || frame[2] < 0.5 - 1e-5 {
                ramp += 1;
            }
            let want = 0.5 * (1. - (ramp as f32 / 240.).min(1.));
            for &got in &frame[2..] {
                assert!(
                    (got - want).abs() < 1e-5,
                    "block {block} ramp {ramp}: {got} vs {want}"
                );
            }
        }
        assert!(ramp > 240);
        assert!(next.ctrl.begun.load(Acquire));
    }
    Ok(())
}
#[test]
fn outputs_fade_with_their_player() -> Result<()> {
    let mut desk = Desk::new(4, 0, 64, &[])?;
    let doc = sent(desk.dir.path(), &[(output("Cans", 2, true), 0.5)])?;
    let path = desk.dir.path().join("Steady.brotools");
    let mut playing = desk.out.play(doc.prepare(&path)?, None)?;
    let last = |heard: &[f32]| heard[heard.len() - 4..].to_vec();
    let full = [1., 1., 0.5, 0.5];
    assert_eq!(last(&desk.steps(10)), full);
    let mut all = Vec::new();
    for (command, end) in [
        (PAUSE, [0.; 4]),
        (PLAY, full),
        (PAUSE, [0.; 4]),
        (PLAY, full),
    ] {
        playing.ctrl.command.store(command, SeqCst);
        all.extend(desk.steps(10));
        assert_eq!(last(&all), end);
    }
    // One takes the place of the other, and then nobody does.
    playing = desk.out.play(doc.prepare(&path)?, None)?;
    all.extend(desk.steps(10));
    assert_eq!(last(&all), full);
    // The new one begins at full level, so only the way out can be smooth.
    let from = all.len();
    drop(playing);
    all.extend(desk.steps(10));
    assert_eq!(last(&all), [0.; 4]);
    for channel in [0, 2] {
        let most = [1., 0., 0.5][channel] / 200.;
        assert!(step_of(&all[from - 4..], 4, channel) < most);
        assert!(step_of(&all[..4 * 64 * 10], 4, channel) < most);
    }
    Ok(())
}
#[test]
fn a_live_input_keeps_its_level_in_an_output_through_any_player() -> Result<()> {
    let (inputs, mut track) = listen(Inputs::Mono(1), 1.);
    let mut desk = Desk::new(4, 0, 64, &[(inputs, track.clone())])?;
    let mut doc = sent(desk.dir.path(), &[])?;
    doc.tracks.clear();
    track.routing.output = Some("Cans".into());
    doc.tracks.push(track);
    doc.outputs = vec![output("Cans", 2, true)];
    doc.minimum_frames = Some(4800);
    desk.rig.late[1] = 0;
    desk.constant = Some(0.5);
    let mut changing = desk.steps(20);
    desk.tune(&doc)?;
    changing.extend(desk.steps(20));
    assert!(step_of(&changing, 4, 2) < 0.5 / 200.);
    let level = |desk: &mut Desk, blocks: usize, what: &str| {
        for frame in desk.steps(blocks).as_chunks::<4>().0 {
            let near = |(a, b): (&f32, f32)| (a - b).abs() < 1e-4;
            let all = frame.iter().zip([0., 0., 0.5, 0.5]).all(near);
            assert!(all, "{what}: {frame:?}");
        }
    };
    level(&mut desk, 4, "alone");
    // Both are heard while they change over.
    desk.tune(&doc)?;
    level(&mut desk, 20, "tuned alone");
    // Its recording is silent, as the input is heard.
    let mut played = doc.clone();
    played.tracks[0].mute = true;
    let path = desk.dir.path().join("Live.brotools");
    let mut pool = MediaPool::default();
    let mut all = Vec::new();
    for blocks in [1, 1, 2, 20] {
        all.push(desk.out.play(played.metered(&path, &mut pool)?, None)?);
        level(&mut desk, blocks, "replaced");
    }
    // Nothing leads to the output in this one, as in the backing of a take. It has
    // buses all the same, so live inputs go through it.
    let mut other = played.clone();
    other.tracks[0].routing.output = None;
    other.tracks.push(Track::auxiliary("Hall".into()));
    for (blocks, own) in [(1, false), (20, false), (1, true), (1, false), (20, true)] {
        let doc = if own { &played } else { &other };
        let player = doc.metered(&path, &mut pool)?;
        assert!(player.takes_live());
        assert_eq!(player.placed().count(), usize::from(own));
        all.push(desk.out.play(player, None)?);
        level(&mut desk, blocks, "with or without the output");
    }
    let last = all.pop().unwrap();
    for (command, blocks) in [(PAUSE, 1), (PLAY, 2), (PAUSE, 20), (PLAY, 20), (100, 20)] {
        last.ctrl.command.store(command, SeqCst);
        level(&mut desk, blocks, "moved");
    }
    // Other strips for the same input.
    desk.tune(&doc)?;
    level(&mut desk, 20, "tuned");
    while !last.ctrl.done.load(Relaxed) {
        assert!(desk.rig.now < 1_000_000);
        level(&mut desk, 1, "ended");
    }
    drop(last);
    level(&mut desk, 20, "alone again");
    Ok(())
}
#[test]
fn clicks_of_a_count_off_reach_their_output_in_time() -> Result<()> {
    let mut desk = Desk::new(4, 0, 100, &[])?;
    let path = desk.dir.path().join("Steady.brotools");
    let mut click = sent(desk.dir.path(), &[(output("Cans", 2, true), 0.5)])?;
    click.tracks[0].gain = 0.5;
    let mut music = sent(desk.dir.path(), &[])?;
    let slow = brotools_engine::plugins::Insert::new("limiter");
    music.tracks[0].inserts = vec![slow];
    music.tracks[0].mute = true;
    let (click, music) = (click.prepare(&path)?, music.prepare(&path)?);
    let late = music.latency();
    assert!(late > 0 && late % 100 != 0, "{late}");
    let count = Count {
        silence: 0,
        due: None,
        frames: 9600,
        player: Some(click),
    };
    let playing = desk.out.play_cued(music, None, None, count)?;
    for (n, frame) in desk.steps(60).as_chunks::<4>().0.iter().enumerate() {
        let own = f32::from(n >= late);
        assert_eq!(*frame, [0.5, 0.5, 0.25, 0.25].map(|x| x * own), "{n}");
    }
    let mut heard = desk.steps(1);
    playing.ctrl.command.store(PAUSE, SeqCst);
    heard.extend(desk.steps(10));
    assert!(step_of(&heard, 4, 2) < 0.25 / 200.);
    assert!(heard[heard.len() - 400..].iter().all(|x| *x == 0.));
    Ok(())
}

/// A plug-in in another process that is not there yet, and makes silence once it is.
struct Slow(Arc<AtomicBool>);
impl brotools_engine::plugins::Host for Slow {
    fn latency(&self) -> usize {
        0
    }
    fn start(&self, _: u32) -> Box<dyn brotools_engine::plugins::Outside> {
        Box::new(Self(self.0.clone()))
    }
}
impl brotools_engine::plugins::Outside for Slow {
    fn run(&mut self, audio: &mut [[f32; 2]]) {
        // Nobody could take this for the music.
        let ready = self.0.load(Relaxed);
        audio.fill([if ready { 0. } else { 1. }; 2]);
    }
    fn reset(&mut self) {}
    fn ready(&self) -> bool {
        self.0.load(Relaxed)
    }
}
fn slow(ready: &Arc<AtomicBool>) -> brotools_engine::plugins::Insert {
    brotools_engine::plugins::Insert {
        outside: Some(brotools_engine::plugins::Hosted(Arc::new(Slow(
            ready.clone(),
        )))),
        ..brotools_engine::plugins::Insert::new("outside")
    }
}
/// The same music, through this plug-in.
fn through(desk: &Desk, ready: &Arc<AtomicBool>) -> Result<Player> {
    let project = desk.dir.path().join("Backing.brotools");
    let mut doc = Session::stems(&project, &[desk.dir.path().join("Backing.wav")])?;
    doc.tracks[0].inserts = vec![slow(ready)];
    doc.prepare(&project)
}
#[test]
fn what_plays_goes_on_until_the_plug_ins_of_the_next_can_be_heard() -> Result<()> {
    let mut desk = Desk::new(2, 0, 256, &[])?;
    let (music, player) = backing(desk.dir.path(), 48000, 40_000)?;
    let mut a = desk.out.play(player, None)?;
    let mut heard = desk.steps(4);
    let [one, two] = [(); 2].map(|()| Arc::new(AtomicBool::new(false)));
    let player = through(&desk, &one)?;
    let mut b = desk.out.follow(player, &mut a)?;
    heard.extend(desk.steps(10));
    // The next one is where the other has got to, for whoever looks.
    let at = a.ctrl.position.load(Relaxed);
    assert!(at.abs_diff(b.ctrl.position.load(Relaxed)) <= 256 && at > 3_000);
    // Another comes ahead of it, which follows the one that is heard.
    let player = through(&desk, &two)?;
    let c = desk.out.follow(player, &mut b)?;
    heard.extend(desk.steps(10));
    assert!(b.ctrl.done.load(Relaxed) && !a.ctrl.retire.load(Relaxed));
    let left = heard.as_chunks::<2>().0.iter().map(|f| f[0]);
    for (n, (x, m)) in left.zip(&music).enumerate() {
        assert!((x - m[0].clamp(-1., 1.)).abs() < 1e-6, "{n}");
    }
    // Nobody has to wait for the one that was left out.
    two.store(true, Relaxed);
    desk.steps(20);
    assert!(a.ctrl.done.load(Relaxed) && !c.ctrl.done.load(Relaxed));
    assert!(desk.steps(4).iter().all(|x| *x == 0.));
    assert_eq!(c.ctrl.position.load(Relaxed), 48 * 256);
    Ok(())
}
#[test]
fn nothing_waits_for_a_plug_in_for_ever() -> Result<()> {
    // Neither for one that never comes, nor if the user stops, pauses or jumps.
    for how in 0..4 {
        let mut desk = Desk::new(2, 0, 256, &[])?;
        let mut a = desk.out.play(desk.silence(480_000)?, None)?;
        desk.steps(4);
        backing(desk.dir.path(), 48000, 480)?;
        let never = Arc::new(AtomicBool::new(false));
        let player = through(&desk, &never)?;
        // It is asked for nothing once it starts, as its sound is over by then.
        let b = desk.out.follow(player, &mut a)?;
        desk.steps(10);
        assert!(!a.ctrl.retire.load(Relaxed), "{how}");
        match how {
            0 => _ = desk.steps(3 * 48_000 / 256),
            1 => b.ctrl.end(),
            2 => b.ctrl.command.store(PAUSE, SeqCst),
            _ => b.ctrl.seek(400),
        }
        desk.steps(2);
        assert!(a.ctrl.retire.load(Relaxed), "{how}");
    }
    Ok(())
}

#[test]
fn an_input_is_heard_as_before_until_its_plug_in_can_be() -> Result<()> {
    let mut desk = Desk::new(2, 0, 256, &[listen(Inputs::Mono(1), 1.)])?;
    desk.constant = Some(0.25);
    desk.steps(20);
    let ready = Arc::new(AtomicBool::new(false));
    let mut track = listen(Inputs::Mono(1), 1.).1;
    track.inserts = vec![slow(&ready)];
    let doc = Session {
        tracks: vec![track],
        ..crate::desktop::blank()
    };
    desk.tune(&doc)?;
    let near = |all: Vec<f32>, x: f32| all.iter().all(|y| (x - y).abs() < 1e-6);
    assert!(near(desk.steps(40), 0.25));
    ready.store(true, Relaxed);
    desk.steps(10);
    assert!(near(desk.steps(4), 0.));
    Ok(())
}
