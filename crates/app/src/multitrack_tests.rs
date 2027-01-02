//! A simulated interface in virtual time. No audio device is ever opened.
use super::*;
use cpal::{ErrorKind, I24, OutputStreamTimestamp, StreamInstant};

const RATES: [u32; 6] = [44100, 48000, 88200, 96000, 176400, 192000];

/// Names its channel and frame, exactly, for up to 64 channels.
pub(crate) fn signal(channel: usize, frame: usize) -> f32 {
    (channel * 4096 + frame % 4096) as f32 / 262_144.
}
fn block(channels: usize, frames: std::ops::Range<usize>) -> Vec<f32> {
    frames
        .flat_map(|n| (0..channels).map(move |c| signal(c, n)))
        .collect()
}
fn arm(dir: &Path, inputs: &[Inputs]) -> Vec<Armed> {
    let arm = |(i, inputs): (usize, &Inputs)| Armed {
        track: 100 + i,
        inputs: *inputs,
        depth: Default::default(),
        right: None,
        path: dir.join(format!("Track {i}.wav")),
    };
    inputs.iter().enumerate().map(arm).collect()
}
fn samples(path: &Path) -> Vec<f32> {
    let mut wav = brotools_engine::open_audio(path).unwrap();
    wav.samples().collect::<hound::Result<_>>().unwrap()
}
fn check(path: &Path, inputs: Inputs, frames: std::ops::Range<usize>) {
    let list = inputs.list();
    let wanted = frames.flat_map(|n| list.iter().map(move |c| signal(usize::from(*c), n)));
    assert!(samples(path).into_iter().eq(wanted), "{inputs:?}");
}
impl Multitrack {
    pub(crate) fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }
}
impl Shared {
    /// The writer waits, as for a slow disk.
    pub(crate) fn hold(&self, held: bool) {
        self.held.store(held, Release);
    }
}
impl Renderer {
    /// A player alone on an output of so many channels, from the second number
    /// on.
    fn render(
        &mut self,
        out: &mut [f32],
        [channels, first]: [usize; 2],
        time: OutputStreamTimestamp,
        now: Instant,
    ) {
        let count = out.len() / channels;
        let mut frames = vec![[0.; 2]; count];
        self.begin(count, time, now);
        // As the device would ask for it.
        frames.chunks_mut(1024).for_each(|f| self.fill(f, &[]));
        audio_io::place(out, channels, first, &frames);
        self.end(count, time);
    }
}
fn takes(done: Finished) -> Vec<TrackTake> {
    assert_eq!(done.errors, []);
    done.takes
}
/// The capture time in a file, if it has one.
pub(crate) fn time(path: &Path) -> Option<u64> {
    brotools_engine::WavBatch::inspect(&[path.to_owned()]).files[0].spot_frame
}
fn push(capture: &mut Capture, data: &[f32]) {
    capture.push(data, Instant::now(), Duration::ZERO);
}

/// An interface whose first two outputs are cabled to its first two inputs.
pub(crate) struct Rig {
    channels: usize,
    /// Picked output, cabled with its neighbour.
    pub(crate) first: usize,
    rate: u32,
    block: usize,
    /// Converter and driver delays in frames.
    pub(crate) late: [usize; 2],
    pub(crate) epoch: Instant,
    pub(crate) now: usize,
    cable: Vec<[f32; 2]>,
}
impl Rig {
    pub(crate) fn new(channels: usize, rate: u32, block: usize) -> Self {
        Self {
            channels,
            first: 0,
            rate,
            block,
            late: [37, 211],
            epoch: Instant::now() + Duration::from_secs(1),
            now: 0,
            cable: vec![],
        }
    }
    fn time(&self, frames: usize) -> Duration {
        Duration::from_secs_f64(frames as f64 / f64::from(self.rate))
    }
    fn step(&mut self, capture: &mut Capture, renderer: Option<&mut Renderer>) -> Vec<f32> {
        let wide = [self.channels, self.first];
        self.turn(
            |out, time, now| {
                if let Some(renderer) = renderer {
                    renderer.render(out, wide, time, now);
                }
            },
            |data, now, late| capture.push(data, now, late),
        )
    }
    /// One block through the output callback, then through the input's.
    pub(crate) fn turn(
        &mut self,
        play: impl FnOnce(&mut [f32], OutputStreamTimestamp, Instant),
        hear: impl FnOnce(&[f32], Instant, Duration),
    ) -> Vec<f32> {
        let (from, to) = (self.now, self.now + self.block);
        let mut out = vec![0.; self.block * self.channels];
        let callback = StreamInstant::ZERO + self.time(from);
        let time = OutputStreamTimestamp {
            callback,
            playback: callback + self.time(self.late[1]),
        };
        play(&mut out, time, self.epoch + self.time(from));
        self.cable.resize(from + self.late[1], [0.; 2]);
        let heard = out.chunks_exact(self.channels);
        self.cable
            .extend(heard.map(|f| [f[self.first], f[self.first + 1]]));
        let mut data = block(self.channels, from..to);
        let frames = data.chunks_exact_mut(self.channels);
        for (frame, cable) in frames.zip(&self.cable[from..to]) {
            frame[..2].copy_from_slice(cable);
        }
        let done = to + self.late[0];
        let latency = self.time(done - from);
        hear(&data, self.epoch + self.time(done), latency);
        self.now = to;
        out
    }
}

/// A session with one stereo recording, and a player for it.
pub(crate) fn backing(dir: &Path, rate: u32, frames: usize) -> Result<(Vec<[f32; 2]>, Player)> {
    let path = dir.join("Backing.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(&path, spec)?;
    let mut noise = 1u32;
    let audio = (0..frames)
        .map(|_| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            [(noise >> 9) as f32 / 1e7, -((noise >> 11) as f32) / 1e7]
        })
        .collect::<Vec<_>>();
    for x in audio.iter().flatten() {
        wav.write_sample(*x)?;
    }
    wav.finalize()?;
    let project = dir.join("Backing.brotools");
    let player = Session::stems(&project, &[path])?.prepare(&project)?;
    Ok((audio, player))
}
fn duplex(
    armed: &[Armed],
    rig: &Rig,
    player: Player,
    start: u64,
    passes: Option<Passes>,
) -> Result<(Multitrack, Capture, Renderer)> {
    rolled(armed, rig, player, start, passes, [0; 2], false)
}
/// The same, with frames that play before the take and after it.
fn rolled(
    armed: &[Armed],
    rig: &Rig,
    mut player: Player,
    start: u64,
    passes: Option<Passes>,
    rolls: [u64; 2],
    independent: bool,
) -> Result<(Multitrack, Capture, Renderer)> {
    player.approach(start - rolls[0]);
    let mut clock = Clock::new(rig.rate, player.latency() as u64, independent);
    clock.rolls = rolls;
    let clock = Arc::new(clock);
    let tied = Some(clock.clone());
    let (mut take, capture) =
        Multitrack::prepare(armed, rig.channels, rig.rate, start, passes, tied)?;
    let renderer = Renderer::new(player, Arc::default(), Some(clock));
    take.playback = Some(renderer.ctrl.clone());
    Ok((take, capture, renderer))
}
/// Play a take back from the session it would be placed in.
fn replay(take: &TrackTake, dir: &Path, from: u64, frames: usize) -> Result<Vec<[f32; 2]>> {
    let project = dir.join("Replay.brotools");
    let mut player = take.session(&project)?.prepare(&project)?;
    player.seek(from);
    player.play();
    let mut out = vec![[0.; 2]; frames];
    player.render(&mut out);
    Ok(out)
}

#[test]
fn what_plays_around_a_take_is_no_part_of_it() -> Result<()> {
    for rate in [44100, 192000] {
        for looped in [false, true] {
            let dir = tempfile::tempdir()?;
            let mut rig = Rig::new(4, rate, 256);
            let (music, mut player) = backing(dir.path(), rate, 60_000)?;
            let (start, frames) = (20_000, 9000);
            if looped {
                player.set_loop(Some(start..start + frames))?;
            }
            let passes = Passes {
                frames,
                count: 1 + 2 * u32::from(looped),
            };
            let armed = arm(dir.path(), &[Inputs::Stereo(0, 1)]);
            let rolls = [7001, 3000 * u64::from(!looped)];
            let (take, mut capture, mut renderer) =
                rolled(&armed, &rig, player, start, Some(passes), rolls, false)?;
            assert_eq!(
                take.pass_position(),
                (start - 7001, Some((1, passes.count)))
            );
            let mut seen = BTreeSet::new();
            let since = Instant::now();
            while !take.reached_out() {
                assert!(since.elapsed() < Duration::from_secs(20));
                rig.step(&mut capture, Some(&mut renderer));
                seen.insert(take.pass_position().0 / 1000);
                thread::sleep(Duration::from_millis(1));
            }
            // It came from before, and went past the end only without a loop.
            assert!(seen.contains(&13) && seen.contains(&28));
            assert_eq!(seen.contains(&30), !looped);
            let take = takes(take.finish()).remove(0);
            assert!(!take.partial && take.start == start && take.span == passes.total());
            let total = samples(&take.path).len() as u64 / 2;
            let places = take.placements(total);
            assert_eq!(places.len(), passes.count as usize);
            let taken = samples(&take.path);
            for place in places {
                assert_eq!((place.start, place.frames), (start, frames));
                let own = &taken.as_chunks::<2>().0[place.offset as usize..][..frames as usize];
                let wanted = &music[start as usize..][..frames as usize];
                let off = own.iter().zip(wanted).filter(|(a, b)| a != b).count();
                assert!(off < 3, "{rate} {looped}: {off}");
            }
            // The file itself begins before all that was played.
            assert_eq!(time(&take.path), Some(start - take.lead as u64));
        }
    }
    Ok(())
}

#[test]
fn report_a_full_second_of_digital_silence_after_signal_without_cutting_the_take() -> Result<()> {
    let rate = 48_000;
    for (case, quiet, start, resumed, expect) in [
        ("rest", 47_999, true, true, false),
        ("lost and resumed", 48_000, true, true, true),
        ("lost to end", 57_793, true, false, true),
        ("lead in", 48_001, false, true, false),
    ] {
        let dir = tempfile::tempdir()?;
        let armed = arm(dir.path(), &[Inputs::Stereo(0, 1)]);
        let (take, mut capture) = Multitrack::prepare(&armed, 2, rate, 0, None, None)?;
        let mut data = vec![0.; (quiet + 2) * 2];
        if start {
            data[1] = 0.25;
        }
        if resumed {
            data[2 * (quiet + 1)] = -0.5;
        }
        for chunk in data.chunks(3062) {
            push(&mut capture, chunk);
        }
        let done = takes(take.finish());
        let take = &done[0];
        assert!(!take.partial);
        assert_eq!(samples(&take.path), data, "{case}");
        assert_eq!(
            take.notices.contains("all inputs silent"),
            expect,
            "{case}: {}",
            take.notices
        );
    }
    Ok(())
}

#[test]
fn thirty_two_inputs_stay_aligned_at_every_rate() -> Result<()> {
    for rate in RATES {
        let dir = tempfile::tempdir()?;
        let mut inputs = (0..32).map(Inputs::Mono).collect::<Vec<_>>();
        inputs.extend([Inputs::Stereo(4, 17), Inputs::Stereo(31, 0)]);
        let armed = arm(dir.path(), &inputs);
        let (take, mut capture) = Multitrack::prepare(&armed, 32, rate, 7000, None, None)?;
        let total = rate as usize / 8;
        let mut at = 0;
        for size in [16, 1, 333, 1024, 64].into_iter().cycle() {
            let to = (at + size).min(total);
            push(&mut capture, &block(32, at..to));
            at = to;
            if at == total {
                break;
            }
        }
        assert_eq!(take.frames(), total as u64);
        assert_eq!(take.peaks(9), [signal(9, 4095), 0.]);
        assert_eq!(take.peaks(32), [signal(4, 4095), signal(17, 4095)]);
        assert_eq!(take.peaks(32), [0.; 2]);
        let takes = takes(take.finish());
        for (i, take) in takes.iter().enumerate() {
            assert_eq!((take.track, take.start, take.lead), (100 + i, 7000, 0));
            assert!(!take.partial);
            assert_eq!(time(&take.path), Some(7000));
            check(&take.path, inputs[i], 0..total);
        }
        assert_eq!(takes.len(), 34);
    }
    Ok(())
}

#[test]
fn takes_play_back_at_each_bit_depth() -> Result<()> {
    let kinds = Depth::ALL.map(|depth| Container::ALL.map(|kind| (depth, kind)));
    for (depth, kind) in kinds.into_iter().flatten() {
        let dir = tempfile::tempdir()?;
        let mut armed = arm(dir.path(), &[Inputs::Mono(3), Inputs::Stereo(1, 2)]);
        for one in &mut armed {
            one.depth = depth;
            one.path.set_extension(kind.ending());
        }
        let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 7000, None, None)?;
        push(&mut capture, &block(4, 0..5001));
        for (take, sides) in takes(take.finish()).iter().zip([[3, 3], [1, 2]]) {
            assert!(!take.partial, "{}", take.notices);
            assert_eq!(take.notices, "", "{depth:?} {kind:?}");
            assert_eq!(time(&take.path), Some(7000), "{depth:?} {kind:?}");
            assert_eq!(Container::of(&take.path), Some(kind));
            let aiff = std::fs::read(&take.path)?.starts_with(b"FORM");
            assert_eq!(aiff, kind == Container::Aiff);
            let bits = brotools_engine::open_audio(&take.path)?
                .spec()
                .bits_per_sample;
            assert_eq!(u32::from(bits), 8 * depth.bytes());
            // The signal fits 24 bits exactly.
            let near = if depth == Depth::Int16 {
                2f32.powi(-16)
            } else {
                0.
            };
            let heard = replay(take, dir.path(), 7000, 5001)?;
            for (n, frame) in heard.iter().enumerate() {
                for (x, c) in frame.iter().zip(sides) {
                    assert!((x - signal(c, n)).abs() <= near, "{depth:?} {n}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn a_split_track_has_a_file_for_each_side() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut armed = arm(
        dir.path(),
        &[Inputs::Stereo(1, 2), Inputs::Mono(3), Inputs::Stereo(0, 3)],
    );
    let right = dir.path().join("Track 0.R.wav");
    armed[0].path = dir.path().join("Track 0.L.wav");
    armed[0].right = Some(right.clone());
    let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 7000, None, None)?;
    push(&mut capture, &block(4, 0..5000));
    assert_eq!(take.peaks(0), [signal(1, 4095), signal(2, 4095)]);
    assert_eq!(take.peaks(1)[0], signal(3, 4095));
    let takes = takes(take.finish());
    let tracks = takes.iter().map(|t| t.track).collect::<Vec<_>>();
    assert_eq!(tracks, [100, 101, 102]);
    assert_eq!(takes[0].right.as_ref(), Some(&right));
    check(&takes[0].path, Inputs::Mono(1), 0..5000);
    check(&right, Inputs::Mono(2), 0..5000);
    assert_eq!(time(&takes[0].path), Some(7000));
    assert_eq!(time(&right), Some(7000));
    check(&takes[1].path, Inputs::Mono(3), 0..5000);
    check(&takes[2].path, Inputs::Stereo(0, 3), 0..5000);
    // Both sides are one clip of one track.
    let doc = takes[0].session(&dir.path().join("one.brotools"))?;
    assert_eq!((doc.tracks.len(), doc.tracks[0].clips.len()), (1, 1));
    assert_eq!(doc.tracks[0].name, "Track 0");
    let heard = replay(&takes[0], dir.path(), 7000, 5000)?;
    let sent = (0..5000).map(|n| [signal(1, n), signal(2, n)]);
    assert!(heard.into_iter().eq(sent));
    // A saved position keeps both.
    let saved = Session::load(&takes[0].recover()?)?;
    assert!(saved.tracks[0].clips[0].right.is_some());
    // No file is there twice, and mono has one side.
    let (left, mono) = (dir.path().join("a.wav"), Inputs::Mono(0));
    let mut again = arm(dir.path(), &[Inputs::Stereo(0, 1)]);
    (again[0].path, again[0].right) = (left.clone(), Some(left));
    assert!(Multitrack::prepare(&again, 4, 48000, 0, None, None).is_err());
    again[0].right = Some(dir.path().join("b.wav"));
    again[0].inputs = mono;
    assert!(Multitrack::prepare(&again, 4, 48000, 0, None, None).is_err());
    Ok(())
}

#[test]
fn an_unwanted_split_track_loses_both_files_and_no_other() -> Result<()> {
    for unwanted in 0..3 {
        let dir = tempfile::tempdir()?;
        let list = [Inputs::Stereo(1, 2), Inputs::Mono(3), Inputs::Stereo(0, 3)];
        let mut armed = arm(dir.path(), &list);
        for n in [0, 2] {
            armed[n].right = Some(dir.path().join(format!("Right {n}.wav")));
        }
        let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
        push(&mut capture, &block(4, 0..5000));
        let gone = std::collections::BTreeSet::from([armed[unwanted].track]);
        let takes = takes(take.finish_without(&gone));
        let mut files = 0;
        for (n, armed) in armed.iter().enumerate() {
            let take = takes.iter().find(|t| t.track == armed.track);
            assert_eq!(take.is_some(), n != unwanted);
            for (path, _) in armed.files() {
                assert_eq!(path.exists(), n != unwanted);
                files += usize::from(n != unwanted);
            }
            let Some(take) = take else { continue };
            assert_eq!((&take.path, &take.right), (&armed.path, &armed.right));
            match (&take.right, list[n]) {
                (Some(right), Inputs::Stereo(a, b)) => {
                    check(&take.path, Inputs::Mono(a), 0..5000);
                    check(right, Inputs::Mono(b), 0..5000);
                }
                _ => check(&take.path, list[n], 0..5000),
            }
        }
        // No spool is left behind either.
        assert_eq!(std::fs::read_dir(dir.path())?.count(), files);
    }
    Ok(())
}

#[test]
fn one_side_alone_is_no_take() {
    let kept = |name: &str| Ok((PathBuf::from(name), None));
    let two = together(vec![kept("a.L.wav"), kept("a.R.wav")]);
    assert_eq!(two.unwrap().len(), 2);
    let told = together(vec![kept("a.L.wav"), Err("disk full".into())]);
    let told = told.err().unwrap();
    assert!(told.contains("disk full") && told.contains("a.L.wav"));
}

#[test]
fn every_driver_format_becomes_float() -> Result<()> {
    fn one<T: SizedSample + FromSample<f32>>() -> Result<Vec<f32>>
    where
        f32: FromSample<T>,
    {
        let dir = tempfile::tempdir()?;
        let armed = arm(dir.path(), &[Inputs::Stereo(1, 2)]);
        let (take, mut capture) = Multitrack::prepare(&armed, 3, 48000, 0, None, None)?;
        let data = [0.9, 0.5, -0.25, 0.9, 0., 0.125].map(T::from_sample);
        capture.push(&data, Instant::now(), Duration::ZERO);
        Ok(samples(&takes(take.finish())[0].path))
    }
    let wanted = [0.5, -0.25, 0., 0.125];
    assert_eq!(one::<f32>()?, wanted);
    assert_eq!(one::<f64>()?, wanted);
    assert_eq!(one::<i32>()?, wanted);
    assert_eq!(one::<I24>()?, wanted);
    assert_eq!(one::<i16>()?, wanted);
    Ok(())
}

#[test]
fn an_overdub_of_the_session_itself_lands_on_the_same_samples() -> Result<()> {
    let shapes = [(64, 0), (256, 2), (128, 16), (480, 5), (1024, 0), (32, 8)];
    for (rate, (size, first)) in RATES.into_iter().zip(shapes) {
        let dir = tempfile::tempdir()?;
        let (audio, player) = backing(dir.path(), rate, 40000)?;
        let mut rig = Rig::new(18, rate, size);
        rig.first = first;
        let armed = arm(dir.path(), &[Inputs::Mono(9), Inputs::Stereo(0, 1)]);
        let (take, mut capture, mut renderer) = duplex(&armed, &rig, player, 5000, None)?;
        // Capture runs before playback starts.
        for _ in 0..3 {
            rig.step(&mut capture, None);
        }
        let early = rig.now + rig.late[1];
        // Record on past the end of the session.
        while rig.now < 45000 {
            rig.step(&mut capture, Some(&mut renderer));
        }
        assert!(!renderer.ctrl.done.load(Relaxed) && !take.reached_out());
        assert_eq!(take.pass_position().0, 5000 + (rig.now - early) as u64);
        let takes = takes(take.finish());
        assert!(takes.iter().all(|t| t.lead == early as i64), "{takes:?}");
        // From before the start, by all that was captured ahead of it.
        let first = 5000u64.checked_sub(early as u64);
        assert!(takes.iter().all(|t| time(&t.path) == first), "{early}");
        let looped = replay(&takes[1], dir.path(), 5000, 35000)?;
        assert!(looped == audio[5000..], "{rate} Hz is not sample exact");
        // The other input was captured at the same instants.
        check(&takes[0].path, Inputs::Mono(9), 0..rig.now);
    }
    Ok(())
}

#[test]
fn looped_overdub_stops_itself_and_every_pass_lines_up() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (audio, mut player) = backing(dir.path(), 48000, 30000)?;
    player.set_loop(Some(2000..14000))?;
    let passes = Passes {
        frames: 12000,
        count: 3,
    };
    let mut rig = Rig::new(2, 48000, 128);
    let armed = arm(dir.path(), &[Inputs::Stereo(0, 1)]);
    let (take, mut capture, mut renderer) = duplex(&armed, &rig, player, 2000, Some(passes))?;
    rig.step(&mut capture, None);
    while !take.reached_out() {
        assert!(rig.now < 60000);
        rig.step(&mut capture, Some(&mut renderer));
        // The writer thread sets the limit once the start is known.
        thread::sleep(Duration::from_micros(200));
    }
    assert_eq!(take.pass_position(), (14000, Some((3, 3))));
    let take = takes(take.finish()).remove(0);
    // One file holds every pass, so its time is that of the first.
    assert_eq!(time(&take.path), Some(2000 - take.lead as u64));
    let placed = take.placements(take.lead as u64 + 36000);
    assert_eq!(placed.len(), 3);
    for (i, p) in placed.iter().enumerate() {
        let offset = take.lead as u64 + 12000 * i as u64;
        assert_eq!((p.pass, p.start), (i as u32, 2000));
        assert_eq!((p.offset, p.frames), (offset, 12000));
        let file = samples(&take.path);
        let pass = file
            .as_chunks::<2>()
            .0
            .iter()
            .skip(offset as usize)
            .take(12000);
        assert!(pass.eq(audio[2000..14000].iter().map(|f| &f[..])));
    }
    Ok(())
}

#[test]
fn a_seek_ends_the_take_where_the_timeline_broke() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, player) = backing(dir.path(), 48000, 40000)?;
    let mut rig = Rig::new(2, 48000, 128);
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture, mut renderer) = duplex(&armed, &rig, player, 0, None)?;
    for _ in 0..80 {
        rig.step(&mut capture, Some(&mut renderer));
    }
    renderer.ctrl.command.store(PLAY, SeqCst);
    rig.step(&mut capture, Some(&mut renderer));
    renderer.ctrl.seek(30000);
    while !take.reached_out() {
        assert!(rig.now < 40000);
        rig.step(&mut capture, Some(&mut renderer));
        thread::sleep(Duration::from_micros(200));
    }
    let captured = take.frames();
    let take = takes(take.finish()).remove(0);
    let placed = take.placements(u64::MAX);
    assert_eq!((placed[0].start, placed[0].frames), (0, 81 * 128));
    // Its first sample lies before the timeline, which no time can tell. All
    // of the audio stays.
    assert!(take.lead > 0 && take.notices.is_empty());
    assert_eq!(time(&take.path), None);
    assert_eq!(samples(&take.path).len() as u64, captured);
    Ok(())
}

fn queued(armed: &[Armed], frames: usize) -> (Capture, Consumer<f32>, Arc<Shared>, Vec<File>) {
    let width = armed.iter().map(|a| a.inputs.list().len()).sum::<usize>();
    let (sender, queue) = RingBuffer::new(frames * width);
    let shared = Arc::new(Shared::new(armed, 48000, None, None));
    let capture = Capture::new(armed, 4, shared.clone(), sender);
    let file = |a: &Armed| File {
        temp: tempfile::NamedTempFile::new_in(a.path.parent().unwrap()).unwrap(),
        path: a.path.clone(),
        channels: a.inputs.list().len() as u16,
        depth: a.depth,
    };
    (capture, queue, shared, armed.iter().map(file).collect())
}

fn finish(
    capture: Capture,
    queue: &mut Consumer<f32>,
    shared: &Shared,
    files: Vec<File>,
) -> (u64, Written) {
    drop(capture);
    shared.stop.store(true, SeqCst);
    write(queue, shared, files, 48000)
}

#[test]
fn overload_cuts_every_track_at_the_same_frame() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let inputs = [Inputs::Mono(3), Inputs::Stereo(0, 2)];
    let armed = arm(dir.path(), &inputs);
    let (mut capture, mut queue, shared, files) = queued(&armed, 10);
    push(&mut capture, &block(4, 0..8));
    assert!(!shared.failed());
    push(&mut capture, &block(4, 8..16));
    push(&mut capture, &block(4, 16..17));
    assert!(shared.failed());
    assert_eq!(shared.frames.load(Relaxed), 8);
    let (frames, written) = finish(capture, &mut queue, &shared, files);
    assert_eq!(frames, 8);
    for (path, inputs) in written.into_iter().zip(inputs) {
        check(&path?.0, inputs, 0..8);
    }
    // A writer stalled for 1.5 seconds loses nothing at the real size.
    let armed = arm(&dir.path().join("."), &[Inputs::Mono(1); 32]);
    let (mut capture, _queue, shared, _files) = queued(&armed, capacity(48000, 32) / 32);
    for n in 0..150 {
        push(&mut capture, &block(4, n * 480..(n + 1) * 480));
    }
    assert!(!shared.failed());
    assert_eq!(shared.high_water.load(Relaxed), 72000 * 32);
    assert!(capacity(192_000, 256) <= 16384 * 1024);
    Ok(())
}

#[test]
fn disconnection_keeps_every_track_up_to_that_moment() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let inputs = [Inputs::Mono(2), Inputs::Stereo(0, 1)];
    let armed = arm(dir.path(), &inputs);
    let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 24000, None, None)?;
    push(&mut capture, &block(4, 0..3000));
    capture.shared.fault(ErrorKind::Xrun);
    push(&mut capture, &block(4, 3000..5000));
    assert!(!take.failed());
    capture.shared.fault(ErrorKind::DeviceNotAvailable);
    assert!(take.failed());
    push(&mut capture, &block(4, 5000..6000));
    let takes = takes(take.finish());
    for (take, inputs) in takes.iter().zip(inputs) {
        assert!(take.partial && take.notices.contains("near frame 3000"));
        check(&take.path, inputs, 0..5000);
        let saved = take.recover()?;
        let session = Session::load(&saved)?;
        assert!(session.tracks[0].name.contains("[partial]"));
        let clip = &session.tracks[0].clips[0];
        assert_eq!((clip.start, clip.offset, clip.frames), (24000, 0, 5000));
        assert_eq!(session.prepare(&saved)?.end(), 29000);
        assert_ne!(take.recover()?, saved);
    }
    Ok(())
}

#[test]
fn a_bad_sample_stops_all_tracks_together() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let inputs = [Inputs::Mono(0), Inputs::Mono(1)];
    let armed = arm(dir.path(), &inputs);
    let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
    let mut data = block(4, 0..10);
    // Unarmed inputs may carry anything.
    data[2] = f32::NAN;
    data[6 * 4 + 1] = f32::INFINITY;
    push(&mut capture, &data);
    assert!(take.failed());
    for (take, inputs) in takes(take.finish()).iter().zip(inputs) {
        assert!(take.partial);
        check(&take.path, inputs, 0..6);
    }
    Ok(())
}

/// Waits for something that must come, and fails if it does not.
pub(crate) fn await_that(mut done: impl FnMut() -> bool) {
    let since = Instant::now();
    while !done() {
        assert!(since.elapsed() < Duration::from_secs(5));
        std::hint::spin_loop();
    }
}

/// Holds back the input callback where its block cannot be seen yet.
pub(crate) fn hold(shared: &Shared, held: bool) {
    shared.midway.store(held.into(), SeqCst);
}
/// A block was queued, but not counted.
pub(crate) fn midway(shared: &Shared) -> bool {
    shared.midway.load(SeqCst) == 2
}
pub(crate) fn break_off(shared: &Shared) {
    shared.fail(Cause::File);
}

/// Whoever sees the end must find the whole take.
#[test]
fn a_bad_sample_ends_the_take_only_once_what_came_before_is_counted() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Many meters lie between the queue and the end of the block.
    let armed = arm(dir.path(), &[Inputs::Stereo(0, 1); 64]);
    let mut data = block(2, 0..4);
    data[3 * 2] = f32::NAN;
    for _ in 0..500 {
        let shared = Arc::new(Shared::new(&armed, 48000, None, None));
        let (sender, queue) = RingBuffer::new(1024);
        let mut capture = Capture::new(&armed, 2, shared.clone(), sender);
        let looks = thread::spawn(move || {
            await_that(|| queue.slots() > 0);
            await_that(|| shared.failed());
            shared.frames.load(Relaxed)
        });
        push(&mut capture, &data);
        assert_eq!(looks.join().unwrap(), 3);
    }
    Ok(())
}

#[test]
fn all_that_failed_is_named_whatever_came_first() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let told = |causes: &[Cause]| {
        let shared = Shared::new(&armed, 48000, None, None);
        causes.iter().for_each(|c| shared.fail(*c));
        shared.why()
    };
    assert_eq!(told(&[]), "");
    assert_eq!(told(&[Cause::Disk; 2]), WHY[Cause::Disk as usize]);
    let two = "the input device stopped and a file could not be written";
    assert_eq!(told(&[Cause::File, Cause::Input]), two);
    assert_eq!(told(&[Cause::Input, Cause::File]), two);
    assert_eq!(
        told(&[Cause::Full, Cause::Input, Cause::Output]),
        "the playback device failed, the input device stopped and the file reached its largest size"
    );
    Ok(())
}

#[test]
fn planned_passes_end_inside_a_block() -> Result<()> {
    for total in [5, 9] {
        let dir = tempfile::tempdir()?;
        let passes = Passes {
            frames: 3,
            count: 3,
        };
        let armed = arm(dir.path(), &[Inputs::Mono(1), Inputs::Stereo(2, 3)]);
        let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 250, Some(passes), None)?;
        push(&mut capture, &block(4, 0..2));
        push(&mut capture, &block(4, 2..total));
        if total == 9 {
            push(&mut capture, &[f32::NAN; 16]);
            capture.shared.fault(ErrorKind::DeviceNotAvailable);
        }
        assert_eq!((take.failed(), take.reached_out()), (false, total == 9));
        for take in takes(take.finish()) {
            let session = Session::load(&take.recover()?)?;
            assert_eq!(session.tracks.len(), total.div_ceil(3));
            for (i, track) in session.tracks.iter().enumerate() {
                let c = &track.clips[0];
                assert_eq!((track.mute, track.take.unwrap().lane), (i != 0, i as u32));
                assert_eq!((c.start, c.offset), (250, 3 * i as u64));
                assert_eq!(c.frames, (total - 3 * i).min(3) as u64);
            }
        }
    }
    Ok(())
}

#[test]
fn late_capture_starts_later_and_an_unheard_take_is_empty() {
    let mut take = TrackTake {
        warp: None,
        track: 0,
        right: None,
        path: "x.wav".into(),
        original: None,
        start: 1000,
        lead: -40,
        span: u64::MAX,
        rate: 48000,
        passes: None,
        partial: false,
        cause: String::new(),
        kept: 0,
        notices: String::new(),
    };
    let place = |pass, start, offset, frames| Placement {
        pass,
        start,
        offset,
        frames,
    };
    assert_eq!(take.placements(500), [place(0, 1040, 0, 500)]);
    take.passes = Some(Passes {
        frames: 100,
        count: 4,
    });
    take.span = 400;
    let placed = [
        place(0, 1040, 0, 60),
        place(1, 1000, 60, 100),
        place(2, 1000, 160, 90),
    ];
    assert_eq!(take.placements(250), placed);
    assert_eq!(take.held(250), 250);
    (take.passes, take.lead) = (None, 500);
    assert_eq!(take.placements(500), []);
    assert_eq!(take.held(500), 0);
}

#[test]
fn a_checkpoint_is_readable_before_stop() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(3), Inputs::Mono(1)]);
    let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
    push(&mut capture, &block(4, 0..48010));
    let since = Instant::now();
    loop {
        let ready = std::fs::read_dir(dir.path())?
            .filter_map(|f| hound::WavReader::open(f.ok()?.path()).ok())
            .filter(|wav| wav.duration() == 48000);
        if ready.count() == 2 {
            break;
        }
        assert!(since.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(samples(&takes(take.finish())[0].path).len(), 48010);
    Ok(())
}

#[test]
fn files_are_never_replaced_and_empty_ones_never_kept() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (take, _capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
    let done = take.finish();
    assert_eq!((done.takes.len(), done.errors.len()), (0, 2));
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
    let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
    push(&mut capture, &block(4, 0..10));
    std::fs::write(&armed[1].path, b"other")?;
    let takes = takes(take.finish());
    assert_eq!(takes[0].path, armed[0].path);
    assert_eq!(takes[1].path, dir.path().join("Track 1 2.wav"));
    assert_eq!(std::fs::read(&armed[1].path)?, b"other");
    check(&takes[1].path, Inputs::Mono(1), 0..10);
    // A taken name, a repeated name, no tracks and a mapping off the device.
    assert!(Multitrack::prepare(&armed, 4, 48000, 0, None, None).is_err());
    let twice = [armed[0].clone(), armed[0].clone()];
    assert!(Multitrack::prepare(&twice, 4, 48000, 0, None, None).is_err());
    assert!(Multitrack::prepare(&[], 4, 48000, 0, None, None).is_err());
    let wide = arm(&dir.path().join("."), &[Inputs::Mono(4)]);
    assert!(Multitrack::prepare(&wide, 4, 48000, 0, None, None).is_err());
    Ok(())
}

#[test]
fn a_name_that_undo_still_needs_stays_free() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
    // The missing file of a cleared insert, and one that appears meanwhile.
    let folder = dir.path().canonicalize()?;
    take.reserve([folder.join("TRACK 0 2.wav")].into_iter().collect());
    push(&mut capture, &block(4, 0..10));
    std::fs::write(&armed[0].path, b"other")?;
    let takes = takes(take.finish());
    assert_eq!(takes[0].path, dir.path().join("Track 0 3.wav"));
    check(&takes[0].path, Inputs::Mono(0), 0..10);
    Ok(())
}

#[test]
fn a_cancelled_take_is_deleted_even_when_the_driver_returns_late() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
    push(&mut capture, &block(4, 0..100));
    // The driver is in the middle of a block and does not come back.
    let shared = take.shared.clone();
    shared.busy.store(true, SeqCst);
    let left = take.cancel();
    assert!(left.len() == 2 && left[0].ends_with("once the driver answers again"));
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
    shared.busy.store(false, SeqCst);
    let since = Instant::now();
    while std::fs::read_dir(dir.path())?.count() > 0 {
        assert!(since.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[test]
fn a_take_told_to_be_kept_stays_when_the_driver_returns_late() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, player) = backing(dir.path(), 48000, 96_000)?;
    let mut rig = Rig::new(2, 48000, 480);
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture, mut renderer) =
        rolled(&armed, &rig, player, 48_000, None, [24_000, 0], false)?;
    for _ in 0..10 {
        rig.step(&mut capture, Some(&mut renderer));
    }
    // Stopped in the pre-roll, and the driver does not come back.
    let shared = take.shared.clone();
    shared.busy.store(true, SeqCst);
    take.leave();
    take.lapse();
    assert!(take.early());
    let spool = take.spools[0].clone();
    let done = take.finish();
    assert!(done.takes.is_empty() && done.lapsed.is_none());
    assert!(done.errors[0].1.contains(&*spool.to_string_lossy()));
    shared.busy.store(false, SeqCst);
    drop((capture, renderer));
    await_that(|| Arc::strong_count(&shared) == 1);
    assert!(spool.is_file());
    Ok(())
}

#[test]
fn a_file_that_cannot_be_written_spares_the_others() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (mut capture, mut queue, shared, mut files) = queued(&armed, 9000);
    let (_, path) = files.remove(0).temp.into_parts();
    let kept = path.to_path_buf();
    let read_only = File {
        temp: tempfile::NamedTempFile::from_parts(std::fs::File::open(&path)?, path),
        path: armed[0].path.clone(),
        channels: 1,
        depth: armed[0].depth,
    };
    files.insert(0, read_only);
    push(&mut capture, &block(4, 0..9000));
    let (_, written) = finish(capture, &mut queue, &shared, files);
    // Capture was over by then.
    assert!(!shared.failed());
    let error = written[0].as_ref().unwrap_err();
    assert!(error.contains(&*kept.to_string_lossy()) && kept.is_file());
    check(&written[1].as_ref().unwrap().0, Inputs::Mono(1), 0..9000);
    Ok(())
}

#[test]
fn a_picked_input_becomes_one_track() {
    let pick = |first, stereo| Inputs::from(audio_io::Pick { first, stereo });
    assert_eq!(pick(7, false), Inputs::Mono(7));
    assert_eq!(pick(2, true), Inputs::Stereo(2, 3));
}

#[test]
fn a_block_added_while_another_track_fails_is_kept() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (mut capture, mut queue, shared, files) = queued(&armed, 9000);
    push(&mut capture, &block(4, 0..100));
    let status = shared.clone();
    let writer = thread::spawn(move || write(&mut queue, &status, files, 48000));
    // The callback is past its own check when the failure is raised.
    shared.causes.store(1 << Cause::Disk as u32, SeqCst);
    thread::sleep(Duration::from_millis(30));
    shared.causes.store(0, SeqCst);
    push(&mut capture, &block(4, 100..200));
    shared.causes.store(1 << Cause::Disk as u32, SeqCst);
    drop(capture);
    shared.stop.store(true, Release);
    let (frames, written) = writer.join().unwrap();
    assert_eq!(frames, 200);
    for (i, path) in written.into_iter().enumerate() {
        check(&path?.0, armed[i].inputs, 0..200);
    }
    Ok(())
}

#[test]
fn the_callback_refuses_what_a_wav_cannot_hold() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Stereo(0, 1)]);
    let (_, _, shared, files) = queued(&armed, 1);
    assert_eq!(shared.ceiling, record::riff_limit(2));
    let mut small = Shared::new(&armed, 48000, None, None);
    (small.ceiling, small.limit) = (150, AtomicU64::new(150));
    let shared = Arc::new(small);
    let (sender, mut queue) = RingBuffer::new(18000);
    let mut capture = Capture::new(&armed, 4, shared.clone(), sender);
    push(&mut capture, &block(4, 0..100));
    assert!(!shared.failed());
    push(&mut capture, &block(4, 100..200));
    assert!(shared.failed());
    // An exact fit is no planned end either.
    let mut exact = Shared::new(&armed, 48000, None, None);
    (exact.ceiling, exact.limit) = (100, AtomicU64::new(100));
    let exact = Arc::new(exact);
    let mut other = Capture::new(&armed, 4, exact.clone(), RingBuffer::new(18000).0);
    push(&mut other, &block(4, 0..100));
    assert!(exact.failed() && exact.frames.load(Relaxed) == 100);
    let (frames, written) = finish(capture, &mut queue, &shared, files);
    assert_eq!(frames, 150);
    check(
        &written[0].as_ref().unwrap().0,
        Inputs::Stereo(0, 1),
        0..150,
    );
    // Passes that just fit leave no room for an overdub's start.
    let passes = Some(Passes {
        frames: record::riff_limit(2),
        count: 1,
    });
    let armed = [Armed {
        depth: Default::default(),
        right: None,
        path: dir.path().join("Long.wav"),
        ..armed[0].clone()
    }];
    let link = Arc::new(Clock::new(48000, 0, false));
    assert!(Multitrack::prepare(&armed, 2, 48000, 0, passes, Some(link)).is_err());
    assert!(Multitrack::prepare(&armed, 2, 48000, 0, passes, None).is_ok());
    Ok(())
}

#[test]
fn audio_is_kept_when_playback_cannot_start() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, player) = backing(dir.path(), 48000, 4000)?;
    let mut rig = Rig::new(2, 48000, 128);
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (take, mut capture, _) = duplex(&armed, &rig, player, 0, None)?;
    rig.step(&mut capture, None);
    let error = take.abandon("unplugged").to_string();
    for a in &armed {
        assert_eq!(samples(&a.path).len(), 128);
        assert!(error.contains(&*a.path.to_string_lossy()), "{error}");
    }
    Ok(())
}

#[test]
fn a_lost_output_ends_an_overdub_as_partial() -> Result<()> {
    // A bad block may come as well, just before that or behind it.
    for bad in [None, Some(false), Some(true)] {
        let dir = tempfile::tempdir()?;
        let (_, player) = backing(dir.path(), 48000, 40000)?;
        let mut rig = Rig::new(2, 48000, 128);
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let (take, mut capture, mut renderer) = duplex(&armed, &rig, player, 0, None)?;
        for _ in 0..80 {
            rig.step(&mut capture, Some(&mut renderer));
        }
        let lost = rig.now;
        let clock = take.shared.clock.clone().unwrap();
        // The writer learns of nothing until both have happened.
        take.shared.hold(bad.is_some());
        let since = Instant::now();
        while bad.is_some() && !take.shared.waits.load(Acquire) {
            assert!(since.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
        if bad == Some(false) {
            push(&mut capture, &[0.; 3]);
        }
        clock.lose(rig.epoch + rig.time(lost));
        if bad == Some(true) {
            push(&mut capture, &[0.; 3]);
        }
        take.shared.hold(false);
        while !take.failed() {
            assert!(rig.now < 40000);
            rig.step(&mut capture, None);
            thread::sleep(Duration::from_micros(200));
        }
        let take = takes(take.finish()).remove(0);
        let first = bad == Some(false);
        let wanted = if first { "incomplete block" } else { WHY[0] };
        assert!(
            take.partial && take.cause.contains(wanted),
            "{}",
            take.cause
        );
        let placed = take.placements(samples(&take.path).len() as u64);
        assert_eq!(placed[0].frames, take.kept);
        if bad.is_none() {
            // Playback was heard `late` frames after each block was asked for.
            assert_eq!(take.kept, (lost - rig.late[1]) as u64);
        }
    }
    Ok(())
}

#[test]
fn a_short_pass_with_large_blocks_stops_soon() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, mut player) = backing(dir.path(), 48000, 40000)?;
    player.set_loop(Some(0..4800))?;
    let passes = Passes {
        frames: 4800,
        count: 1,
    };
    let mut rig = Rig::new(2, 48000, 1024);
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture, mut renderer) = duplex(&armed, &rig, player, 0, Some(passes))?;
    while !take.reached_out() {
        assert!(rig.now < 4800 + 211 + 4800 + 3 * 1024);
        rig.step(&mut capture, Some(&mut renderer));
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(take.pass_position(), (4800, Some((1, 1))));
    let take = takes(take.finish()).remove(0);
    assert!(!take.partial);
    assert_eq!(take.placements(u64::MAX >> 1)[0].frames, 4800);
    Ok(())
}

#[test]
fn a_take_that_missed_a_whole_pass_can_be_recovered() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, None, None)?;
    push(&mut capture, &block(2, 0..160));
    let mut take = takes(take.finish()).remove(0);
    take.passes = Some(Passes {
        frames: 100,
        count: 3,
    });
    (take.lead, take.span) = (-140, 300);
    let path = take.recover()?;
    let doc = Session::load(&path)?;
    let lanes = doc.tracks.iter().map(|t| (t.take.unwrap().lane, t.mute));
    assert_eq!(lanes.collect::<Vec<_>>(), [(0, false), (1, true)]);
    assert!(doc.tracks[0].name.ends_with("Pass 2"));
    Ok(())
}

/// Input and output on converters that differ by `ppm`.
fn drifted(ppm: f64, passes: Option<Passes>, gap: Option<u32>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Stereo(0, 1)]);
    let clock = Arc::new(Clock::new(48000, 0, true));
    let link = Some(clock.clone());
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, passes, link)?;
    let (_, mut player) = backing(dir.path(), 48000, 480_000)?;
    if let Some(p) = passes {
        player.set_loop(Some(0..p.frames))?;
    }
    let mut renderer = Renderer::new(player, Arc::default(), Some(clock.clone()));
    // Playback times a tone, and the input captures it at its own rate.
    let real = 48000. * (1. + ppm * 1e-6);
    let tone = |s: f64| (s * 440. * std::f64::consts::TAU).sin() as f32 * 0.5;
    let epoch = Instant::now() + Duration::from_secs(1);
    let mut out = vec![0.; 960];
    let zero = StreamInstant::ZERO;
    for n in 0..1200 {
        if gap == Some(n) {
            take.shared.fault(ErrorKind::Xrun);
        }
        let from = f64::from(n) * 480.;
        let data = (0..480)
            .flat_map(|i| [tone((from + f64::from(i)) / real); 2])
            .collect::<Vec<_>>();
        let done = Duration::from_secs_f64((from + 480.) / real);
        capture.push(&data, epoch + done, Duration::from_secs_f64(480. / real));
        let time = OutputStreamTimestamp {
            callback: zero,
            playback: zero + Duration::from_millis(10),
        };
        let now = Duration::from_secs_f64(from / 48000.);
        // The input has a little more to tell after playback stopped.
        match n {
            0..1190 => renderer.render(&mut out, [2, 0], time, epoch + now),
            1190 => clock.moved(),
            _ => {}
        }
        thread::sleep(Duration::from_micros(200));
        // In real time the writer keeps the queue near empty, and sets the end
        // long before capture gets there. It may have hardly run yet here.
        let since = Instant::now();
        let room = capture.queue.buffer().capacity() / 2;
        let ending = passes.is_some() && n >= 1010;
        while capture.queue.slots() < room || ending && take.shared.limit() == take.shared.ceiling {
            assert!(since.elapsed() < Duration::from_secs(60));
            thread::sleep(Duration::from_millis(1));
        }
    }
    await_that(|| take.reached_out());
    let takes = takes(take.finish());
    for take in &takes {
        if gap.is_some_and(|n| n < 1000) {
            assert!(take.notices.contains("not corrected"), "{}", take.notices);
            assert_eq!(take.original, None);
            continue;
        }
        if ppm > 2000. {
            assert!(
                take.notices
                    .starts_with("input and output ran at different")
            );
            assert_eq!(time(&take.path), None);
            assert_eq!(take.original, None);
            continue;
        }
        // What was put right is no cause for a message.
        assert_eq!(take.notices, "");
        assert!(!take.partial && take.original.as_ref().unwrap().is_file());
        let channels = if take.track == 100 { 1 } else { 2 };
        let data = samples(&take.path);
        let placed = take.placements((data.len() / channels) as u64);
        let total = placed[0].frames as usize;
        match passes {
            Some(p) => assert_eq!(placed[0].frames, p.frames, "{ppm} ppm"),
            None => assert!(total > 570_000),
        }
        // Playback frame j was heard 10 ms after the epoch.
        let mut worst = 0f32;
        // The filter has nothing past the last frame of an open take, and
        // spare audio after a planned one.
        let last = if passes.is_some() {
            total - 1
        } else {
            total - 33
        };
        for j in (1000..total - 100).step_by(997).chain([last]) {
            let at = (j as i64 + take.lead) as usize * channels;
            worst = worst.max((data[at] - tone(0.01 + j as f64 / 48000.)).abs());
        }
        // Two frames of a 440 Hz tone. Uncorrected, it would slip 96 or more.
        assert!(worst < 0.06, "{ppm} ppm: {worst}");
        // What was captured at a moment is placed where it is now.
        for captured in [1000u32, 200_000, 470_000] {
            let heard = f64::from(captured) / real - 0.01;
            let off = take.place(captured.into()) as f64 - heard * 48000.;
            assert!(off.abs() < 3., "{ppm} ppm: {off}");
        }
    }
    Ok(())
}

#[test]
fn a_writer_held_up_across_the_punch_out_leaves_the_take_as_planned() -> Result<()> {
    let passes = Some(Passes {
        frames: 48_000,
        count: 1,
    });
    let armed = [Inputs::Stereo(0, 1)];
    for independent in [false, true] {
        let dir = tempfile::tempdir()?;
        let (audio, player) = backing(dir.path(), 48000, 96_000)?;
        let mut rig = Rig::new(2, 48000, 480);
        let (take, mut capture, mut renderer) = rolled(
            &arm(dir.path(), &armed),
            &rig,
            player,
            2000,
            passes,
            [0; 2],
            independent,
        )?;
        // In real time, as an interface runs.
        let began = Instant::now();
        while !take.reached_out() {
            assert!(rig.now < 960_000);
            rig.step(&mut capture, Some(&mut renderer));
            let held = (36_000..120_000).contains(&rig.now);
            take.shared.held.store(held, Release);
            // From here on it sets no end.
            let since = Instant::now();
            while held && !take.shared.waits.load(Acquire) {
                assert!(since.elapsed() < Duration::from_secs(20));
                thread::sleep(Duration::from_micros(100));
            }
            thread::sleep(rig.time(rig.now).saturating_sub(began.elapsed()));
        }
        // Nobody told the input where to end, so it ran on for long.
        assert!(take.frames() >= 120_000);
        let take = takes(take.finish()).remove(0);
        assert!(!take.partial && take.notices.is_empty());
        // The window places a single pass like this, so only the span ends it.
        let take = TrackTake {
            passes: None,
            ..take
        };
        let placed = take.placements(120_000);
        assert_eq!((placed[0].start, placed[0].frames), (2000, 48_000));
        let heard = replay(&take, dir.path(), 0, 60_000)?;
        let silent = |frames: &[[f32; 2]]| frames.iter().all(|f| *f == [0.; 2]);
        assert!(silent(&heard[..2000]) && silent(&heard[50_000..]));
        assert!(heard[2000..50_000] == audio[2000..50_000]);
    }
    Ok(())
}

/// A planned take of ten seconds on two devices, up to where the writer set its
/// end, with frames that play before. Playback comes 30 ms late, and the input
/// tells its time so many seconds late. It may lose 10 ms ahead of a block.
const RAMP: f32 = 1048576.;
struct Ended {
    take: Multitrack,
    capture: Capture,
    renderer: Renderer,
    epoch: Instant,
    n: u32,
    /// Frames ahead of the take, and in it.
    before: u64,
    own: u64,
    /// Milliseconds until playback is heard.
    heard: u64,
    end: u64,
}
impl Ended {
    fn new(dir: &Path, before: u64, late: impl Fn(u32) -> f64, gap: Option<u32>) -> Result<Self> {
        let mut new = Self::start(dir, before, 480_000, 30)?;
        new.until_end(late, gap);
        Ok(new)
    }
    fn start(dir: &Path, before: u64, own: u64, heard: u64) -> Result<Self> {
        let passes = Some(Passes {
            frames: own,
            count: 1,
        });
        let mut clock = Clock::new(48000, 0, true);
        clock.rolls = [before, 0];
        let clock = Arc::new(clock);
        let armed = arm(dir, &[Inputs::Mono(0)]);
        // Late enough for the first sample to have a time.
        let start = before + 48_000;
        let (take, capture) =
            Multitrack::prepare(&armed, 2, 48000, start, passes, Some(clock.clone()))?;
        let (_, player) = backing(dir, 48000, (own + before) as usize)?;
        Ok(Self {
            take,
            capture,
            renderer: Renderer::new(player, Arc::default(), Some(clock)),
            epoch: Instant::now() + Duration::from_secs(1),
            n: 0,
            before,
            own,
            heard,
            end: 0,
        })
    }
    /// Runs until the end of the take is set.
    fn until_end(&mut self, late: impl Fn(u32) -> f64, gap: Option<u32>) {
        let since = Instant::now();
        while self.end == 0 {
            assert!(since.elapsed() < Duration::from_secs(60));
            if gap == Some(self.n) {
                self.take.shared.fault(ErrorKind::Xrun);
            }
            let lost = gap.is_some_and(|gap| self.n >= gap);
            let late = late(self.n);
            self.step(if lost { late + 0.01 } else { late }, true);
            self.drain();
            // It looks once more after the queue is empty.
            let given = u64::from(self.n) * 480 >= self.before + self.own;
            thread::sleep(Duration::from_millis(if given { 10 } else { 0 }));
            let shared = &self.take.shared;
            let limit = shared.limit();
            self.end = if limit < shared.ceiling { limit } else { 0 };
        }
    }
    fn drain(&self) {
        let (queue, since) = (&self.capture.queue, Instant::now());
        while queue.slots() < queue.buffer().capacity() {
            assert!(since.elapsed() < Duration::from_secs(60));
            thread::sleep(Duration::from_micros(100));
        }
    }
    /// The writer waits from here on.
    fn hold(&self) {
        let (shared, since) = (&self.take.shared, Instant::now());
        shared.waits.store(false, Release);
        shared.held.store(true, Release);
        while !shared.waits.load(Acquire) {
            assert!(since.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
    }
    /// Goes on until capture came up to that end.
    fn until_shut(&mut self, late: f64) {
        while self.take.shared.limit.load(Acquire) & SHUT == 0 {
            assert!(u64::from(self.n) * 480 < self.end + 48_000);
            self.step(late, true);
        }
    }
    /// A block of both devices. Without its audio only the times are told.
    fn step(&mut self, late: f64, audio: bool) {
        let from = f64::from(self.n) / 100.;
        let block = Duration::from_millis(10);
        let done = self.epoch + Duration::from_secs_f64(from + late) + block;
        if audio {
            // Every sample says when it sounded, in frames.
            let first = u64::from(self.n) * 480 + (late * 48000.).round() as u64;
            let sample = |n: usize| (first + n as u64 / 2) as f32 / RAMP;
            self.capture
                .push(&std::array::from_fn::<_, 960, _>(sample), done, block);
        } else {
            let clock = self.take.shared.clock.as_ref().unwrap();
            clock.captured(u64::from(self.n) * 480, done, block);
        }
        let time = OutputStreamTimestamp {
            callback: StreamInstant::ZERO,
            playback: StreamInstant::ZERO + Duration::from_millis(self.heard),
        };
        let now = self.epoch + Duration::from_secs_f64(from);
        self.renderer.render(&mut [0.; 960], [2, 0], time, now);
        self.n += 1;
    }
    /// Frames the take needs by what is known now.
    fn needed(&self) -> u64 {
        let clock = self.take.shared.clock.as_ref().unwrap();
        clock.warp().unwrap().needed(self.own + self.before)
    }
}
#[test]
fn an_estimate_that_moves_after_the_end_was_set_shortens_nothing() -> Result<()> {
    for (held, before) in [(false, 0), (true, 0), (false, 96_000), (true, 96_000)] {
        let dir = tempfile::tempdir()?;
        let mut run = Ended::new(dir.path(), before, |_| 0.007, None)?;
        let lead = run.take.shared.lead() + before as i64;
        run.take.shared.held.store(held, Release);
        for _ in 0..90 {
            run.step(0., true);
        }
        run.take.shared.held.store(false, Release);
        // By now more would be needed than capture was asked for.
        assert!(run.needed() > run.end && run.take.frames() == run.end);
        let take = takes(run.take.finish()).remove(0);
        assert!(!take.partial && take.notices.is_empty());
        // Where it was when the end was set.
        assert_eq!(take.lead, lead);
        let placed = take.placements(samples(&take.path).len() as u64);
        assert_eq!(placed[0].frames, 480_000);
    }
    Ok(())
}
#[test]
fn a_gap_that_moves_across_the_start_leaves_no_time() -> Result<()> {
    // Frame 243360 is captured 50 ms after the take began. There the part
    // behind a gap just about places the take. Heard earlier, the part ahead of
    // it does, and the other way round.
    for (late, heard, first) in [(0.01, 25, false), (0.0101, 45, true)] {
        let dir = tempfile::tempdir()?;
        // A drift of 0.01 %, which would be corrected.
        let late = |n: u32| late + (f64::from(n) - 500.) * 1e-6;
        let mut run = Ended::new(dir.path(), 240_000, late, Some(507))?;
        let shared = run.take.shared.clone();
        let clock = shared.clock.as_ref().unwrap();
        let still = || clock.still(&shared.ended().unwrap());
        assert_eq!((still(), clock.unbroken()), (true, first));
        run.heard = heard;
        for _ in 0..90 {
            run.step(0.02, true);
        }
        assert_eq!(clock.unbroken(), !first);
        // Heard earlier, the part ahead of the gap needs more than there is.
        // Heard later, the part behind it has all it needs and the take moves.
        assert!(first || !still());
        let take = takes(run.take.finish()).remove(0);
        assert_eq!((time(&take.path), take.original.is_none()), (None, true));
    }
    Ok(())
}
#[test]
fn devices_that_disagree_at_last_are_told_of() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = Ended::new(dir.path(), 0, |_| 0.007, None)?;
    assert!(run.take.shared.ended().is_some());
    for _ in 0..90 {
        run.step(0.04, true);
    }
    let take = takes(run.take.finish()).remove(0);
    let odd = "input and output ran at different speeds";
    assert!(take.notices.starts_with(odd), "{}", take.notices);
    assert_eq!((time(&take.path), take.original.is_none()), (None, true));
    let placed = take.placements(samples(&take.path).len() as u64);
    assert!(!take.partial && placed[0].frames == 480_000);
    Ok(())
}
/// 50 ms, all of it handed out before the estimates settle. After five blocks
/// they move by more than was allowed for. A slow writer tells only once capture
/// has come up to the first end. Returns that end, and the take.
fn put_off(dir: &Path, slow: bool) -> Result<(u64, Multitrack)> {
    let armed = arm(dir, &[Inputs::Mono(0)]);
    let passes = Some(Passes {
        frames: 2400,
        count: 1,
    });
    let clock = Arc::new(Clock::new(48000, 0, false));
    let (take, mut capture) =
        Multitrack::prepare(&armed, 2, 48000, 0, passes, Some(clock.clone()))?;
    let (_, player) = backing(dir, 48000, 48_000)?;
    let mut renderer = Renderer::new(player, Arc::default(), Some(clock));
    let epoch = Instant::now() + Duration::from_secs(1);
    let shared = take.shared.clone();
    let until = |done: &dyn Fn() -> bool| {
        let since = Instant::now();
        while !done() {
            assert!(since.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
    };
    let mut first = shared.ceiling;
    for n in 0..60u32 {
        let now = epoch + Duration::from_millis(10) * n;
        let block = Duration::from_millis(10);
        capture.push(&[0.25; 960], now + block, block);
        let time = OutputStreamTimestamp {
            callback: StreamInstant::ZERO,
            playback: StreamInstant::ZERO + Duration::from_millis(if n < 5 { 20 } else { 140 }),
        };
        renderer.render(&mut [0.; 960], [2, 0], time, now);
        if n == 4 {
            until(&|| shared.limit() < shared.ceiling);
            first = shared.limit();
            shared.held.store(slow, Release);
            until(&|| shared.waits.load(Acquire) == slow);
        }
        // Capture would come up to it with the 17th block.
        if n == 14 && !slow {
            until(&|| shared.limit() != first);
        }
        if n == 20 {
            shared.held.store(false, Release);
            thread::sleep(Duration::from_millis(100));
        }
    }
    Ok((first, take))
}
#[test]
fn a_first_end_is_put_off_until_capture_comes_up_to_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (first, take) = put_off(dir.path(), false)?;
    assert_eq!(first, 2400 + 960 + 4800);
    assert!(take.reached_out() && take.shared.limit.load(Acquire) & SHUT != 0);
    let take = takes(take.finish()).remove(0);
    let placed = take.placements(samples(&take.path).len() as u64);
    assert!(!take.partial && placed[0].frames == 2400);
    Ok(())
}
#[test]
fn nothing_is_added_behind_what_was_left_out() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (first, take) = put_off(dir.path(), true)?;
    assert_eq!(take.shared.limit.load(Acquire), first | SHUT);
    assert_eq!(take.frames(), first);
    // Too little was captured, and it says so.
    assert!(takes(take.finish()).remove(0).partial);
    Ok(())
}
#[test]
fn an_end_and_its_estimate_follow_the_devices_until_capture_is_there() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Heard long after it was handed out, so there is time for that.
    let mut run = Ended::start(dir.path(), 288_000, 4800, 900)?;
    run.until_end(|_| 0.01, None);
    let shared = run.take.shared.clone();
    let lead = shared.lead();
    for _ in 0..70 {
        run.step(0.002, true);
    }
    let since = Instant::now();
    let latest = || shared.clock.as_ref().unwrap().lead().unwrap();
    while shared.lead() != latest() {
        assert!(since.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(1));
    }
    assert!(shared.limit.load(Acquire) & SHUT == 0);
    assert!(shared.limit() > run.end + 48 && shared.lead() > lead + 48);
    run.until_shut(0.002);
    let take = takes(run.take.finish()).remove(0);
    let placed = take.placements(samples(&take.path).len() as u64);
    assert!(!take.partial && placed[0].frames == 4800);
    Ok(())
}
#[test]
fn an_end_put_off_during_a_block_is_not_shut() {
    let clock = Arc::new(Clock::new(48000, 0, false));
    let armed = arm(Path::new(""), &[Inputs::Mono(0)]);
    let shared = Shared::new(&armed, 48000, None, Some(clock));
    // The callback saw 8160, but the writer was quicker.
    shared.limit.store(10_080, Release);
    assert_eq!(shared.room(8160, 7680, 480), 2400);
    assert_eq!(shared.limit.load(Acquire), 10_080);
    assert_eq!(shared.room(10_080, 8160, 480), 1920);
    assert_eq!(shared.limit.load(Acquire), 10_080);
    assert_eq!(shared.room(10_080, 9840, 480), 240);
    assert_eq!(shared.limit.load(Acquire), 10_080 | SHUT);
    assert_eq!(shared.room(10_080 | SHUT, 10_080, 480), 0);
    // Less was heard since the callback looked. Audio was left out already.
    shared.limit.store(9000 | SHUT, Release);
    assert_eq!(shared.room(10_080 | SHUT, 10_080, 480), 0);
    assert_eq!(shared.limit.load(Acquire), 9000 | SHUT);
    // Moved within the block, either way. A full queue has no room for more.
    for (saw, now) in [(7780, 7900), (7900, 7780), (7780, 8159)] {
        shared.limit.store(now, Release);
        assert_eq!(shared.room(saw, 7680, 480), now - 7680);
        assert_eq!(shared.limit.load(Acquire), now | SHUT);
    }
}
#[test]
fn only_drift_that_matters_is_corrected() {
    let clock = Arc::new(Clock::new(48000, 0, true));
    let armed = arm(Path::new(""), &[Inputs::Mono(0)]);
    let shared = Shared::new(&armed, 48000, None, Some(clock));
    // Half a millisecond over ten seconds is 24 frames of 480000.
    for (step, corrects) in [
        (1.00004, false),
        (1.00006, true),
        (1.0019, true),
        (1.003, false),
    ] {
        let warp = retime::Warp {
            origin: 480.,
            lead: 480,
            step,
        };
        assert_eq!(shared.corrects(&warp, 480_000), corrects, "{step}");
    }
}
#[test]
fn a_corrected_take_is_held_to_its_last_frame() {
    let mut clock = Clock::new(48000, 0, true);
    clock.rolls = [240_000, 0];
    let armed = arm(Path::new(""), &[Inputs::Mono(0)]);
    let passes = Some(Passes {
        frames: 100,
        count: 1,
    });
    let shared = Shared::new(&armed, 48000, passes, Some(Arc::new(clock)));
    let warp = retime::Warp {
        origin: 1200.1,
        lead: 1200,
        step: 0.999,
    };
    // The last frame lies just behind the captured frame 241059.
    assert!(!shared.holds(960, Some(warp), 241_060));
    assert!(shared.holds(960, Some(warp), 241_061));
    assert!(shared.holds(960, None, 241_060) && !shared.holds(960, None, 241_059));
}
#[test]
fn a_gap_that_rules_out_correction_needs_no_room_for_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = Ended::new(dir.path(), 240_000, |_| 0.011, Some(507))?;
    run.until_shut(0.021);
    let shared = run.take.shared.clone();
    let clock = shared.clock.as_ref().unwrap();
    let (kept, most) = (shared.lead(), shared.limit());
    run.hold();
    // The take begins later, so that the gap comes in its first 50 ms.
    run.heard = 46;
    for _ in 0..90 {
        run.step(0.021, true);
    }
    let (lead, fit) = clock.ending().unwrap();
    let warp = fit.unwrap().warp;
    let corrected = warp.length(most) as i64 - warp.lead;
    assert!(most as i64 - lead >= 720_000 && corrected < 720_000);
    assert!((lead - kept).abs() > 48);
    shared.held.store(false, Release);
    let take = takes(run.take.finish()).remove(0);
    assert_eq!((take.lead, take.original.is_none()), (lead + 240_000, true));
    let audio = samples(&take.path);
    let placed = take.placements(audio.len() as u64);
    assert!(!take.partial && placed[0].frames == 480_000);
    // Behind the gap the input is 21 ms late.
    let end = placed[0].offset + placed[0].frames - 1;
    assert_eq!(audio[end as usize] * RAMP, (end + 1008) as f32);
    Ok(())
}
#[test]
fn a_take_may_move_to_all_that_was_captured() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut run = Ended::start(dir.path(), 480_000, 240_000, 30)?;
    let shared = run.take.shared.clone();
    while run.n < 1512 {
        if run.n == 1007 {
            shared.fault(ErrorKind::Xrun);
        }
        // From before the last block is handed out until well after it.
        match run.n {
            ..1480 => run.drain(),
            1480 => run.hold(),
            _ => (),
        }
        run.step(if run.n < 1007 { 0.011 } else { 0.021 }, true);
    }
    assert_eq!(shared.limit(), shared.ceiling);
    shared.held.store(false, Release);
    let since = Instant::now();
    while shared.limit() == shared.ceiling {
        assert!(since.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(1));
    }
    run.hold();
    let (kept, end) = (shared.lead(), shared.limit());
    assert!(end < 722_000 && run.take.frames() == 725_760);
    run.heard = 57;
    for _ in 0..200 {
        run.step(0.021, true);
    }
    // More than up to that end, but all of it is there.
    let clock = shared.clock.as_ref().unwrap();
    let lead = clock.lead().unwrap();
    let least = 720_000 + lead as u64;
    assert!(
        lead - kept > 48 && least > end,
        "{kept} {lead} {end} {least}"
    );
    shared.held.store(false, Release);
    let take = takes(run.take.finish()).remove(0);
    assert_eq!((take.lead, take.original.is_none()), (lead + 480_000, true));
    let audio = samples(&take.path);
    let placed = take.placements(audio.len() as u64)[0];
    assert!(!take.partial && placed.frames == 240_000);
    // The input is 11 ms late ahead of the gap, and 21 ms behind it.
    let sounded = |n: u64| audio[n as usize] * RAMP;
    let last = placed.offset + placed.frames - 1;
    assert_eq!(sounded(placed.offset), (placed.offset + 528) as f32);
    assert_eq!(sounded(last), (last + 1008) as f32);
    Ok(())
}
#[test]
fn a_gap_just_before_the_take_moves_it() -> Result<()> {
    // The writer sees it at once, or only after capture has ended.
    for (held, before) in [(false, 240_000), (true, 240_000), (true, 480_000)] {
        let dir = tempfile::tempdir()?;
        let mut run = Ended::start(dir.path(), before, 4800, 300)?;
        // The last block is handed out long before it is heard.
        run.until_end(|_| 0.01, None);
        let shared = run.take.shared.clone();
        let (lead, at) = (shared.lead(), before as u32 / 480);
        assert!(run.n < at + 15 && shared.ended().is_some());
        while run.n < at + 20 {
            run.step(0.01, true);
        }
        if held {
            run.hold();
        }
        // 20 ms of the input are missing.
        shared.fault(ErrorKind::Xrun);
        for _ in 0..80 {
            run.step(0.03, true);
            thread::sleep(Duration::from_millis(1));
        }
        if held {
            assert_eq!(shared.limit.load(Acquire), run.end | SHUT);
            assert_eq!(run.take.frames(), run.end);
        }
        shared.held.store(false, Release);
        let take = takes(run.take.finish()).remove(0);
        let moved = lead + before as i64 - take.lead;
        assert!((958..=962).contains(&moved), "{held} {before} {moved}");
        let audio = samples(&take.path);
        let placed = take.placements(audio.len() as u64);
        assert!(!take.partial && placed[0].frames == 4800);
        // It holds what sounded while the take was heard, from end to end.
        let first = placed[0].offset as usize;
        for (n, want) in [(first, 0), (first + 4799, 4799)] {
            let sounded = f64::from(audio[n] * RAMP);
            let heard = (before + 14_400 + want) as f64;
            assert!((sounded - heard).abs() < 3., "{sounded} {heard}");
        }
        assert_eq!(time(&take.path), None);
    }
    Ok(())
}
#[test]
fn a_short_take_is_not_early_once_its_end_is_set() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // 2 ms after six seconds.
    let mut run = Ended::start(dir.path(), 288_000, 96, 500)?;
    run.until_end(|_| 0.01, None);
    let shared = run.take.shared.clone();
    run.until_shut(0.01);
    for _ in 0..50 {
        run.step(0.002, true);
    }
    // By the latest estimate the take itself would not have begun.
    let latest = shared.clock.as_ref().unwrap().lead().unwrap();
    assert!(run.take.frames() as i64 - latest <= 288_000);
    assert!(run.take.reached_out() && !run.take.early());
    let take = takes(run.take.finish()).remove(0);
    let placed = take.placements(samples(&take.path).len() as u64);
    assert!(!take.partial && placed[0].frames == 96);
    Ok(())
}
#[test]
fn an_end_once_reached_moves_only_if_less_was_heard() -> Result<()> {
    for (late, before) in [(0., 0), (0., 240_000), (0.02, 240_000)] {
        let dir = tempfile::tempdir()?;
        let mut run = Ended::new(dir.path(), before, |_| 0.007, None)?;
        let shared = run.take.shared.clone();
        run.until_shut(0.007);
        let end = shared.limit();
        // The times go on after that.
        for _ in 0..90 {
            run.step(late, false);
        }
        let told = run.needed();
        assert!(if late == 0. {
            told > end
        } else {
            told < end - 300
        });
        thread::sleep(Duration::from_millis(100));
        assert_eq!(shared.limit(), end);
        // The output is lost a tenth of a second before the end was heard.
        let clock = shared.clock.as_ref().unwrap();
        clock.lose(run.epoch + Duration::from_millis(9930 + before / 48));
        let since = Instant::now();
        while shared.limit() == end {
            assert!(since.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
        let less = end - shared.limit();
        assert!((4300..5300).contains(&less), "{less}");
    }
    Ok(())
}

#[test]
fn separate_converters_are_brought_back_together() -> Result<()> {
    let passes = Passes {
        frames: 480_000,
        count: 1,
    };
    drifted(200., None, None)?;
    // As much as ordinary interfaces differ.
    drifted(60., None, None)?;
    // One of them runs at another rate than it says.
    drifted(5000., None, None)?;
    drifted(200., Some(passes), None)?;
    drifted(-200., Some(passes), None)?;
    // A dropout counts only if the take needs what was lost.
    drifted(200., Some(passes), Some(700))?;
    drifted(200., Some(passes), Some(1100))
}

#[test]
fn one_failed_correction_leaves_every_track_as_captured() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, None, None)?;
    push(&mut capture, &block(2, 0..5000));
    let good = takes(take.finish()).remove(0).path;
    let warp = retime::Warp {
        origin: 0.,
        lead: 0,
        step: 1.0001,
    };
    let unwritten = Err("disk full".to_owned());
    let none = Reserved::default();
    let fixed = correct(
        &[(0, unwritten), (1, Ok(vec![(good.clone(), None)]))],
        warp,
        &none,
    )
    .unwrap();
    assert!(fixed[0].is_none() && fixed[1].as_ref().unwrap()[0].0.0.is_file());
    let before = std::fs::read_dir(dir.path())?.count();
    let missing = dir.path().join("Missing.wav");
    assert!(
        correct(
            &[(0, Ok(vec![(good, None)])), (1, Ok(vec![(missing, None)]))],
            warp,
            &none
        )
        .is_none()
    );
    assert_eq!(std::fs::read_dir(dir.path())?.count(), before);
    Ok(())
}

#[test]
fn a_stop_waits_for_the_block_in_flight() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, None, None)?;
    push(&mut capture, &block(2, 0..100));
    let shared = take.shared.clone();
    shared.busy.store(true, SeqCst);
    let done = thread::spawn(move || take.finish().takes);
    thread::sleep(Duration::from_millis(400));
    assert!(shared.stop.load(SeqCst) && !done.is_finished());
    capture.commit(&block(2, 100..200));
    shared.busy.store(false, SeqCst);
    // Any later block is refused.
    push(&mut capture, &block(2, 200..300));
    let takes = done.join().unwrap();
    assert!(!takes[0].partial);
    check(&takes[0].path, Inputs::Mono(0), 0..200);

    // A driver that never returns cannot hang the program or lose the file.
    let armed = [Armed {
        depth: Default::default(),
        right: None,
        path: dir.path().join("Stuck.wav"),
        ..armed[0].clone()
    }];
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, None, None)?;
    push(&mut capture, &block(2, 0..100));
    let (shared, spool) = (take.shared.clone(), take.spools[0].clone());
    shared.busy.store(true, SeqCst);
    let done = take.finish();
    assert!(done.takes.is_empty());
    assert!(done.errors[0].1.contains(&*spool.to_string_lossy()));
    check(&spool, Inputs::Mono(0), 0..100);
    // If it does return, its last block joins the file where it was reported.
    capture.commit(&block(2, 100..200));
    shared.busy.store(false, SeqCst);
    let since = Instant::now();
    // The writer lets go of its state when it is done.
    drop(capture);
    while Arc::strong_count(&shared) > 1 {
        assert!(since.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(1));
    }
    check(&spool, Inputs::Mono(0), 0..200);
    assert!(!armed[0].path.exists());
    Ok(())
}

#[test]
fn a_lost_output_is_seen_after_the_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let passes = Passes {
        frames: 4800,
        count: 1,
    };
    for lost in [50, 200] {
        let clock = Arc::new(Clock::new(48000, 0, false));
        let shared = Shared::new(&armed, 48000, Some(passes), Some(clock.clone()));
        let (_, player) = backing(dir.path(), 48000, 9600)?;
        let mut renderer = Renderer::new(player, Arc::default(), Some(clock.clone()));
        let epoch = Instant::now() + Duration::from_secs(1);
        clock.captured(0, epoch, Duration::ZERO);
        let time = OutputStreamTimestamp {
            callback: StreamInstant::ZERO,
            playback: StreamInstant::ZERO,
        };
        renderer.render(&mut vec![0.; 19200], [2, 0], time, epoch);
        clock.lose(epoch + Duration::from_millis(lost));
        // Capture got to its end before the writer looked.
        shared.limit.store(9600, Release);
        shared.frames.store(9600, Release);
        shared.bound();
        // Losing the output after the take was heard costs nothing.
        assert_eq!(shared.failed(), lost == 50);
    }
    Ok(())
}

#[test]
fn every_track_tells_what_ended_the_take() -> Result<()> {
    type End = fn(&mut Capture);
    let cases: [(&str, u64, End); 5] = [
        ("largest size", 1500, |c| {
            c.shared.limit.store(1500, Release);
            push(c, &block(4, 1000..2000));
        }),
        ("disk was too slow", 1000, |c| {
            c.shared.held.store(true, Release);
            while !c.shared.waits.load(Acquire) {
                thread::sleep(Duration::from_millis(1));
            }
            // More than the queue holds.
            push(c, &vec![0.; 4 * 480_001]);
            c.shared.held.store(false, Release);
        }),
        ("device stopped", 1000, |c| {
            c.shared.fault(ErrorKind::DeviceNotAvailable)
        }),
        ("incomplete block", 1000, |c| push(c, &[0.; 3])),
        ("no sound", 1001, |c| {
            let mut data = block(4, 1000..1010);
            data[4 + 1] = f32::NAN;
            push(c, &data);
        }),
    ];
    for (cause, kept, end) in cases {
        for inputs in [
            vec![Inputs::Mono(1)],
            vec![Inputs::Mono(0), Inputs::Stereo(1, 2)],
        ] {
            let dir = tempfile::tempdir()?;
            let armed = arm(dir.path(), &inputs);
            let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, None, None)?;
            push(&mut capture, &block(4, 0..1000));
            end(&mut capture);
            assert!(take.failed() && take.trouble().contains(cause));
            capture.shared.fail(Cause::File);
            let takes = takes(take.finish());
            assert_eq!(takes.len(), inputs.len());
            for (take, inputs) in takes.iter().zip(inputs) {
                assert!(take.partial && take.cause.contains(cause), "{}", take.cause);
                assert_eq!(take.kept, kept);
                check(&take.path, inputs, 0..kept as usize);
            }
        }
    }
    // Without any audio the message still says why.
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, None, None)?;
    push(&mut capture, &[f32::NAN; 2]);
    let told = &take.finish().errors[0].1;
    assert!(
        told.starts_with("capture stopped") && told.ends_with("no sound"),
        "{told}"
    );
    Ok(())
}

#[test]
fn a_queue_that_fills_behind_the_end_leaves_a_whole_take() -> Result<()> {
    // With two seconds planned it does, with twenty it does not.
    // What comes before the start is not part of what was kept.
    for (before, own, whole) in [
        (0, 96_000, true),
        (48_000, 96_000, true),
        (48_000, 960_000, false),
    ] {
        let dir = tempfile::tempdir()?;
        let mut run = Ended::start(dir.path(), before, own, 30)?;
        for _ in 0..20 {
            run.step(0., true);
        }
        run.drain();
        run.hold();
        while !run.take.failed() {
            assert!(run.n < 1100);
            run.step(0., true);
        }
        let shared = run.take.shared();
        assert!(shared.why().contains("disk") && run.take.frames() > 480_000);
        // The rest plays, as the take has to have been heard.
        while !shared.clock.as_ref().unwrap().given(before + own) {
            run.step(0., false);
        }
        shared.held.store(false, Release);
        let take = takes(run.take.finish()).remove(0);
        assert_eq!(take.partial, !whole);
        assert_eq!(take.cause.contains("disk"), !whole);
        let kept = if whole { 96_000 } else { take.kept };
        assert!(take.kept == kept && (whole || (470_000..490_000).contains(&(kept + before))));
        let file = samples(&take.path).len() as u64;
        assert_eq!(take.placements(file)[0].frames, kept);
    }
    Ok(())
}

#[test]
fn a_planned_take_that_came_up_short_is_partial() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let passes = Passes {
        frames: 1000,
        count: 1,
    };
    for limit in [900, 1000] {
        let armed = [Armed {
            depth: Default::default(),
            right: None,
            path: dir.path().join(format!("{limit}.wav")),
            ..armed[0].clone()
        }];
        let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, Some(passes), None)?;
        take.shared.limit.store(limit, Release);
        push(&mut capture, &block(2, 0..1200));
        assert!(take.reached_out() && !take.failed());
        let take = takes(take.finish()).remove(0);
        assert_eq!((take.partial, take.kept), (limit == 900, limit));
        assert_eq!(take.cause.contains("timing"), limit == 900);
    }
    Ok(())
}

#[test]
fn an_output_gap_counts_when_capture_began_late() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let passes = Passes {
        frames: 480_000,
        count: 1,
    };
    // The input starts 100 ms late and runs 1000 ppm fast, so the whole pass
    // takes fewer captured frames than it has.
    for (gap, counts) in [(996, true), (1000, false)] {
        let armed = [Armed {
            depth: Default::default(),
            right: None,
            path: dir.path().join(format!("{gap}.wav")),
            ..armed[0].clone()
        }];
        let clock = Arc::new(Clock::new(48000, 0, true));
        let link = Some(clock.clone());
        let (take, mut capture) = Multitrack::prepare(&armed, 1, 48000, 0, Some(passes), link)?;
        let epoch = Instant::now() + Duration::from_secs(1);
        for n in 0..1100 {
            if n == gap {
                clock.missed_output();
            }
            clock.playing(480, epoch + Duration::from_millis(n * 10), Duration::ZERO);
            // The input is ten blocks behind, as in real time.
            if let Some(n) = n.checked_sub(10) {
                let late = Duration::from_secs_f64(0.1 + (n * 480) as f64 / 48048.);
                capture.push(&[0.25; 480], epoch + late, Duration::ZERO);
            }
            // In real time the writer sets the end long before capture gets
            // there. It may have hardly run yet here.
            let since = Instant::now();
            while n >= 999 && take.shared.limit() == take.shared.ceiling {
                assert!(since.elapsed() < Duration::from_secs(60));
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(take.reached_out() && take.frames() < 478_080);
        let take = takes(take.finish()).remove(0);
        assert_eq!(take.notices.ends_with("not corrected"), counts);
        assert_eq!(take.original.is_none(), counts);
    }
    Ok(())
}

#[test]
fn capture_waits_for_playback_that_stalls_in_a_short_pass() -> Result<()> {
    let passes = Passes {
        frames: 2400,
        count: 1,
    };
    for resumes in [true, false] {
        let dir = tempfile::tempdir()?;
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let clock = Arc::new(Clock::new(48000, 0, false));
        let link = Some(clock.clone());
        let (take, mut capture) = Multitrack::prepare(&armed, 1, 48000, 0, Some(passes), link)?;
        let epoch = Instant::now() + Duration::from_secs(1);
        // Playback stands still for 75 blocks, or for good, after 64.
        for n in 0..400u64 {
            let now = epoch + Duration::from_secs_f64((n * 32) as f64 / 48000.);
            if n == 64 {
                clock.missed_output();
            }
            if n < 64 || resumes && n >= 139 {
                clock.playing(32, now, Duration::ZERO);
            }
            let from = n as usize * 32;
            capture.push(&block(1, from..from + 32), now, Duration::ZERO);
            thread::sleep(Duration::from_millis(1));
            assert!(n >= 139 || !take.reached_out());
        }
        assert_eq!(take.reached_out(), resumes);
        let take = takes(take.finish()).remove(0);
        assert_eq!(take.partial, !resumes);
        assert_eq!(take.cause.contains("playback stopped"), !resumes);
        assert_eq!(take.lead, if resumes { 2400 } else { 0 });
        let held = samples(&take.path).len() as u64;
        assert_eq!(take.placements(held)[0].frames, 2400);
    }
    Ok(())
}

#[test]
fn each_file_of_a_drifting_take_has_its_own_time() -> Result<()> {
    let cases = [(None, 48048.), (Some(5), 48048.), (Some(900), 48048.)];
    // The last one runs at another rate than it says, so nothing is sure.
    for (gap, real) in cases.into_iter().chain([(None, 48240.)]) {
        let dir = tempfile::tempdir()?;
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let clock = Arc::new(Clock::new(48000, 0, true));
        let link = Some(clock.clone());
        let (take, mut capture) = Multitrack::prepare(&armed, 1, 48000, 90_000, None, link)?;
        let epoch = Instant::now() + Duration::from_secs(1);
        // The input runs fast, from a second before playback.
        for n in 0..1100u64 {
            if gap == Some(n) {
                take.shared.fault(ErrorKind::Xrun);
            }
            let at = epoch + Duration::from_secs_f64((n * 480) as f64 / real);
            capture.push(&[0.25; 480], at, Duration::ZERO);
            if n >= 100 {
                clock.playing(480, epoch + Duration::from_millis(n * 10), Duration::ZERO);
            }
            thread::sleep(Duration::from_micros(100));
        }
        let take = takes(take.finish()).remove(0);
        // What was lost ahead of the take makes its first sample older than
        // the rest tells. A later loss does not.
        let known = gap != Some(5) && real < 48100.;
        let near = |path: &Path| match time(path) {
            Some(at) => {
                // The copy has some silence ahead of the first sound.
                let quiet = samples(path).iter().take_while(|x| **x < 0.125).count();
                known && (at + quiet as u64).abs_diff(42_000) < 2
            }
            None => !known,
        };
        // Capture began a second ahead, however fast it ran.
        assert!(near(&take.path), "{gap:?} {:?}", time(&take.path));
        assert_eq!(take.original.is_none(), gap == Some(900) || real > 48100.);
        if let Some(raw) = &take.original {
            assert!(near(raw), "{:?}", time(raw));
        }
    }
    Ok(())
}

#[test]
fn both_files_of_a_drifting_take_are_corrected_alike() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Stereo(0, 1)]);
    armed[1].path = dir.path().join("Wide.L.wav");
    armed[1].right = Some(dir.path().join("Wide.R.wav"));
    let clock = Arc::new(Clock::new(48000, 0, true));
    let link = Some(clock.clone());
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 90_000, None, link)?;
    let epoch = Instant::now() + Duration::from_secs(1);
    let data = [0.25, 0.5].repeat(480);
    for n in 0..1110u64 {
        let at = epoch + Duration::from_secs_f64((n * 480) as f64 / 48048.);
        capture.push(&data, at, Duration::ZERO);
        // The input has a little more to tell after playback stopped.
        match n {
            100..1100 => clock.playing(480, epoch + Duration::from_millis(n * 10), Duration::ZERO),
            1100 => clock.moved(),
            _ => {}
        }
        thread::sleep(Duration::from_micros(100));
    }
    let takes = takes(take.finish());
    let (mono, wide) = (&takes[0], &takes[1]);
    assert!(mono.original.is_some() && wide.original.is_some());
    let right = wide.right.as_ref().unwrap();
    assert!(right.ends_with("Wide.R in time.wav"));
    // Left and mono heard the same input, and right was twice as loud.
    let (left, right_side) = (samples(&wide.path), samples(right));
    assert!(left == samples(&mono.path) && left.len() == right_side.len());
    assert!(
        left.iter()
            .zip(&right_side)
            .all(|(l, r)| (2. * l - r).abs() < 1e-6)
    );
    assert_eq!(time(&wide.path), time(right));
    let doc = wide.session(&dir.path().join("one.brotools"))?;
    assert_eq!(doc.tracks[0].name, "Wide in time");
    assert_eq!(both_sides("Mr.Lee"), "Mr.Lee");
    assert!(doc.tracks[0].clips[0].right.is_some());
    Ok(())
}

#[test]
fn a_side_without_the_other_is_not_corrected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut armed = arm(dir.path(), &[Inputs::Stereo(0, 1), Inputs::Mono(1)]);
    armed[0].right = Some(dir.path().join("Right.wav"));
    let (take, mut capture) = Multitrack::prepare(&armed, 2, 48000, 0, None, None)?;
    push(&mut capture, &block(2, 0..5000));
    let takes = takes(take.finish());
    let (left, mono) = (takes[0].path.clone(), takes[1].path.clone());
    // The right side never reached the disk.
    let sides = together(vec![Ok((left.clone(), None)), Err("lost".into())]);
    let list = [(7, sides), (8, together(vec![Ok((mono, None))]))];
    let warp = retime::Warp {
        origin: 0.,
        lead: 0,
        step: 1.0005,
    };
    let fixed = correct(&list, warp, &Reserved::default()).unwrap();
    assert!(fixed[0].is_none() && fixed[1].as_ref().is_some_and(|f| f.len() == 1));
    // Both raw files are still there, and only the whole take has a copy.
    assert!(left.exists() && armed[0].right.as_ref().unwrap().exists());
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 4);
    Ok(())
}

#[test]
fn split_files_are_limited_as_the_mono_files_they_are() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut armed = arm(dir.path(), &[Inputs::Stereo(0, 1), Inputs::Mono(1)]);
    let long = Some(Passes {
        frames: 4 * 3600 * 48000,
        count: 1,
    });
    assert_eq!(widest(&armed), 2);
    assert!(Multitrack::prepare(&armed, 2, 48000, 0, long, None).is_err());
    armed[0].right = Some(dir.path().join("Right.wav"));
    assert_eq!(widest(&armed), 1);
    let shared = Shared::new(&armed, 48000, None, None);
    assert_eq!(shared.ceiling, record::riff_limit(1));
    let (take, _) = Multitrack::prepare(&armed, 2, 48000, 0, long, None)?;
    take.cancel();
    Ok(())
}

#[test]
fn a_time_lies_within_the_first_day() -> Result<()> {
    let day = 86_400 * 48000;
    for (start, own) in [(day - 1, Some(day - 1)), (day, None)] {
        let dir = tempfile::tempdir()?;
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let (take, mut capture) = Multitrack::prepare(&armed, 1, 48000, start, None, None)?;
        push(&mut capture, &block(1, 0..500));
        let take = takes(take.finish()).remove(0);
        assert_eq!((time(&take.path), take.notices.as_str()), (own, ""));
        // Not even one that no reader would take.
        let named = std::fs::read(&take.path)?[12..16] == *b"bext";
        assert_eq!(named, own.is_some());
        check(&take.path, Inputs::Mono(0), 0..500);
    }
    Ok(())
}

#[test]
fn a_writer_that_failed_once_writes_no_more() -> Result<()> {
    /// Its seeks fail once told to.
    struct Stuck<'a>(std::io::Cursor<Vec<u8>>, &'a std::cell::Cell<bool>);
    impl Write for Stuck<'_> {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.write(data)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Seek for Stuck<'_> {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            if self.1.get() {
                return Err(std::io::ErrorKind::Other.into());
            }
            self.0.seek(to)
        }
    }
    let (good, bad) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
    let take = |stuck| WavTake::new(Stuck(Default::default(), stuck), 1, 48000);
    let mut writers = [Some(take(&bad)?), Some(take(&good)?)];
    let mut faults = [None, None];
    flush(&mut writers, &mut faults, || ());
    assert!(writers.iter().all(Option::is_some) && faults == [None, None]);
    bad.set(true);
    flush(&mut writers, &mut faults, || ());
    // Gone before another sample can land in the header.
    assert!(writers[0].is_none() && writers[1].is_some());
    let told = faults[0].take().unwrap();
    assert!(told.contains("header was not updated"), "{told}");
    assert_eq!(faults[1], None);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_file_that_fails_halfway_ends_the_take_at_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (mut capture, mut queue, shared, mut files) = queued(&armed, 45_000);
    push(&mut capture, &block(4, 0..45_000));
    // Whoever reads the second one goes away after its first bytes. The rest
    // is more than a pipe holds.
    let (mut reader, writer) = std::io::pipe()?;
    let bad = files.pop().unwrap();
    let file = std::fs::File::from(std::os::fd::OwnedFd::from(writer));
    let temp = tempfile::NamedTempFile::from_parts(file, bad.temp.into_temp_path());
    files.push(File { temp, ..bad });
    let reads = thread::spawn(move || std::io::Read::read_exact(&mut reader, &mut [0; 64]));
    assert!(!shared.failed());
    let own = shared.clone();
    let writes = thread::spawn(move || write(&mut queue, &own, files, 48000));
    // Nobody has stopped the take.
    let since = Instant::now();
    while !shared.failed() {
        assert!(since.elapsed() < Duration::from_secs(20) || shared.stop.swap(true, SeqCst));
        thread::sleep(Duration::from_millis(1));
    }
    assert!(!shared.stop.swap(true, SeqCst));
    let (frames, written) = writes.join().unwrap();
    reads.join().unwrap()?;
    assert_eq!(frames, 45_000);
    assert!(written[0].is_ok() && written[1].is_err());
    assert_eq!(shared.why(), WHY[Cause::File as usize]);
    Ok(())
}

#[test]
#[cfg(unix)]
fn a_file_that_cannot_begin_is_the_reason_before_the_next_begins() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (_capture, mut queue, shared, files) = queued(&armed, 9000);
    let line = Arc::new(Line::default());
    assert!(shared.input.set(line.clone()).is_ok());
    // The first one cannot be written, and the second one takes its time.
    let (reader, pipe) = std::io::pipe()?;
    let mut full = pipe.try_clone()?;
    let fills = thread::spawn(move || while full.write_all(&[0; 4096]).is_ok() {});
    thread::sleep(Duration::from_millis(50));
    let mut slow = Some(std::fs::File::from(std::os::fd::OwnedFd::from(pipe)));
    let mut swapped = Vec::new();
    for (n, file) in files.into_iter().enumerate() {
        let path = file.temp.into_temp_path();
        let out = match n {
            0 => std::fs::File::open(&path)?,
            _ => slow.take().unwrap(),
        };
        let temp = tempfile::NamedTempFile::from_parts(out, path);
        swapped.push(File { temp, ..file });
    }
    let own = shared.clone();
    let writes = thread::spawn(move || write(&mut queue, &own, swapped, 48000));
    let since = Instant::now();
    while !shared.failed() && since.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(1));
    }
    line.report(cpal::ErrorKind::DeviceNotAvailable);
    shared.stop.store(true, SeqCst);
    drop(reader);
    fills.join().unwrap();
    let (_, written) = writes.join().unwrap();
    assert!(written.iter().all(|w| w.is_err()));
    assert_eq!(shared.why(), WHY[Cause::File as usize]);
    Ok(())
}

/// Nothing can be synced to the null device, though it takes all that is
/// written.
#[test]
#[cfg(target_os = "linux")]
fn a_file_that_fails_as_it_is_closed_is_no_reason_for_the_others() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let (mut capture, mut queue, shared, mut files) = queued(&armed, 9000);
    let bad = files.pop().unwrap();
    let path = bad.temp.into_temp_path();
    let null = std::fs::File::options().write(true).open("/dev/null")?;
    let temp = tempfile::NamedTempFile::from_parts(null, path);
    files.push(File { temp, ..bad });
    push(&mut capture, &block(4, 0..500));
    let (_, written) = finish(capture, &mut queue, &shared, files);
    assert!(written[0].is_ok() && written[1].is_err());
    assert!(!shared.failed());
    Ok(())
}

#[test]
fn a_fault_of_an_unwanted_file_is_told_and_the_file_deleted() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0), Inputs::Mono(1)]);
    let shared = Shared::new(&armed, 48000, None, None);
    let file = |(n, armed): (usize, &Armed)| {
        let temp = tempfile::NamedTempFile::new_in(dir.path())?;
        // The second one cannot be written.
        let temp = match n {
            0 => temp,
            _ => {
                let path = temp.into_temp_path();
                tempfile::NamedTempFile::from_parts(std::fs::File::open(&path)?, path)
            }
        };
        Ok(File {
            temp,
            path: armed.path.clone(),
            channels: 1,
            depth: armed.depth,
        })
    };
    let files = armed.iter().enumerate().map(file);
    let files = files.collect::<Result<Vec<_>>>()?;
    let spool = files[1].temp.path().to_owned();
    let (mut sender, mut queue) = RingBuffer::new(1024);
    for sample in block(2, 0..100) {
        sender.push(sample)?;
    }
    let _ = shared.unwanted.set(vec![false, true]);
    shared.stop.store(true, SeqCst);
    let (frames, written) = write(&mut queue, &shared, files, 48000);
    assert!(frames == 100 && shared.failed());
    assert!(written[0].is_ok());
    let told = written[1].as_ref().err().unwrap();
    assert!(
        told.starts_with("recording write failed for Track 1.wav: "),
        "{told}"
    );
    assert!(!spool.exists() && !armed[1].path.exists());
    Ok(())
}

#[test]
fn a_pause_after_a_failure_does_not_hide_it() -> Result<()> {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Stop {
        Never,
        /// Playback had not heard of it.
        Asked,
        Heard,
    }
    for planned in [false, true] {
        for stop in [Stop::Never, Stop::Asked, Stop::Heard] {
            let dir = tempfile::tempdir()?;
            let (_, player) = backing(dir.path(), 48000, 96_000)?;
            let mut rig = Rig::new(2, 48000, 480);
            // Everything that was asked for has come in.
            rig.late = [0, 0];
            let armed = arm(dir.path(), &[Inputs::Mono(0)]);
            let passes = planned.then_some(Passes {
                frames: 90_000,
                count: 1,
            });
            let (take, mut capture, mut renderer) =
                rolled(&armed, &rig, player, 0, passes, [0; 2], false)?;
            for _ in 0..40 {
                rig.step(&mut capture, Some(&mut renderer));
            }
            let pause = || renderer.ctrl.command.store(PAUSE, SeqCst);
            match stop {
                Stop::Never => {}
                Stop::Asked => take.leave(),
                Stop::Heard => {
                    take.leave();
                    pause();
                    rig.step(&mut capture, Some(&mut renderer));
                }
            }
            // Half a frame.
            capture.push(&[0.; 3], Instant::now(), Duration::ZERO);
            assert!(take.failed());
            // As the window does.
            renderer.ctrl.command.store(PAUSE, SeqCst);
            rig.step(&mut capture, Some(&mut renderer));
            let take = takes(take.finish()).remove(0);
            let cause = match stop {
                Stop::Never => "the input sent an incomplete block",
                _ => "",
            };
            let told = (take.partial, take.cause);
            assert_eq!(
                told,
                (stop == Stop::Never, cause.into()),
                "{planned} {stop:?}"
            );
            assert_eq!(take.kept, 40 * 480);
        }
    }
    Ok(())
}

#[test]
fn a_failure_before_playback_answers_goes_by_what_was_asked_first() -> Result<()> {
    // Playback stands still while the input goes on, or both keep up. If it
    // stands still, it may still hear of the pause.
    for (stalled, asked, heard) in [
        (true, false, true),
        (true, false, false),
        (false, false, false),
        (false, true, false),
    ] {
        let dir = tempfile::tempdir()?;
        let (_, player) = backing(dir.path(), 48000, 96_000)?;
        let mut rig = Rig::new(2, 48000, 480);
        rig.late = [0, 0];
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let passes = stalled.then_some(Passes {
            frames: 19_440,
            count: 1,
        });
        let (take, mut capture, mut renderer) =
            rolled(&armed, &rig, player, 0, passes, [0; 2], false)?;
        for _ in 0..40 {
            rig.step(&mut capture, Some(&mut renderer));
        }
        if stalled {
            rig.step(&mut capture, None);
            rig.step(&mut capture, None);
            assert!(take.frames() > 19_440);
        }
        if asked {
            take.leave();
        }
        capture.push(&[0.; 3], Instant::now(), Duration::ZERO);
        // Only a stop that was asked for is waited for.
        assert!(take.failed() && take.broken() != asked);
        if heard {
            renderer.ctrl.command.store(PAUSE, SeqCst);
            rig.step(&mut capture, Some(&mut renderer));
        }
        let take = takes(take.finish()).remove(0);
        let cause = if asked {
            ""
        } else {
            "the input sent an incomplete block"
        };
        // Without an answer, more than what was played may have been kept.
        let kept = if stalled && !heard { 19_440 } else { 40 * 480 };
        let told = (take.partial, take.cause, take.kept);
        assert_eq!(told, (!asked, cause.into(), kept), "{stalled} {heard}");
    }
    Ok(())
}

#[test]
fn a_take_without_its_beginning_is_not_whole() -> Result<()> {
    // The input comes a block late, which a pre-roll makes up for.
    let missed = 480 - 211;
    for (count, before, missed) in [(1, 0, missed), (3, 0, missed), (1, 2400, 0)] {
        let dir = tempfile::tempdir()?;
        let (_, mut player) = backing(dir.path(), 48000, 96_000)?;
        let mut rig = Rig::new(2, 48000, 480);
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let passes = Passes {
            frames: 4800,
            count,
        };
        if count > 1 {
            player.set_loop(Some(9600..14_400))?;
        }
        let rolls = [before, 0];
        let (take, mut capture, mut renderer) =
            rolled(&armed, &rig, player, 9600, Some(passes), rolls, false)?;
        rig.turn(
            |out, time, now| renderer.render(out, [2, 0], time, now),
            |_, _, _| (),
        );
        let since = Instant::now();
        while !take.reached_out() {
            assert!(since.elapsed() < Duration::from_secs(10));
            rig.step(&mut capture, Some(&mut renderer));
            // The writer sets the end.
            thread::sleep(Duration::from_millis(1));
        }
        let take = takes(take.finish()).remove(0);
        let cause = match missed {
            0 => "",
            _ => "the input began too late",
        };
        let told = (take.partial, &*take.cause, take.kept);
        assert_eq!(told, (missed > 0, cause, passes.total() - missed));
    }
    Ok(())
}

#[test]
fn an_input_lost_after_the_last_frame_is_no_trouble() -> Result<()> {
    let passes = Some(Passes {
        frames: 1000,
        count: 1,
    });
    for (captured, whole) in [(999, false), (1000, true)] {
        let dir = tempfile::tempdir()?;
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, 0, passes, None)?;
        let line = Arc::new(Line::default());
        assert!(take.shared.input.set(line.clone()).is_ok());
        push(&mut capture, &block(4, 0..captured));
        line.report(ErrorKind::DeviceNotAvailable);
        assert_eq!(take.failed(), !whole);
        let take = takes(take.finish()).remove(0);
        let cause = if whole {
            ""
        } else {
            WHY[Cause::Input as usize]
        };
        let told = (take.partial, take.cause, take.kept);
        assert_eq!(told, (!whole, cause.into(), captured as u64));
    }
    Ok(())
}

#[test]
fn an_output_lost_in_the_post_roll_takes_nothing_from_the_take() -> Result<()> {
    let (before, own) = (4800, 24_000);
    for arrives in [true, false] {
        let dir = tempfile::tempdir()?;
        let (_, player) = backing(dir.path(), 48000, 96_000)?;
        let mut rig = Rig::new(2, 48000, 480);
        rig.late[0] = 2400;
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let passes = Some(Passes {
            frames: own,
            count: 1,
        });
        let rolls = [before, 48_000];
        let (take, mut capture, mut renderer) =
            rolled(&armed, &rig, player, 10_000, passes, rolls, false)?;
        // Blocks arrive as late as they say.
        let mut coming = std::collections::VecDeque::new();
        let end = (before + own) as usize;
        let lost = end + 1440;
        while !take.reached_out() && rig.now < 96_000 {
            let plays = rig.now < lost;
            let wide = [2, 0];
            rig.turn(
                |out, time, now| {
                    if plays {
                        renderer.render(out, wide, time, now);
                    }
                },
                |data, now, late| coming.push_back((data.to_vec(), now, late)),
            );
            let now = rig.epoch + rig.time(rig.now);
            if rig.now == lost {
                assert!(take.frames() < end as u64);
                take.shared.clock.as_ref().unwrap().lose(now);
                assert!(!take.failed());
            }
            while coming.front().is_some_and(|b| b.1 <= now) && (arrives || rig.now < lost) {
                let (data, now, late) = coming.pop_front().unwrap();
                capture.push(&data, now, late);
            }
            // The writer sets the end.
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(take.reached_out(), arrives);
        let take = takes(take.finish()).remove(0);
        let cause = if arrives {
            ""
        } else {
            "the last of the input never came in"
        };
        assert_eq!((take.partial, &*take.cause), (!arrives, cause));
        assert!(!arrives || take.kept == own);
    }
    Ok(())
}

#[test]
fn drift_too_small_to_correct_still_tells_when_capture_began() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let clock = Arc::new(Clock::new(48000, 0, true));
    let link = Some(clock.clone());
    let (take, mut capture) = Multitrack::prepare(&armed, 1, 48000, 48_000, None, link)?;
    let epoch = Instant::now() + Duration::from_secs(1);
    for n in 0..400u64 {
        let at = epoch + Duration::from_secs_f64((n * 480) as f64 / 48004.8);
        capture.push(&[0.25; 480], at, Duration::ZERO);
        if n >= 100 {
            clock.playing(480, epoch + Duration::from_millis(n * 10), Duration::ZERO);
        }
    }
    let take = takes(take.finish()).remove(0);
    // The first estimates alone would place it before the timeline.
    assert!(take.lead > 48_000 && take.original.is_none());
    assert_eq!((time(&take.path), take.notices.as_str()), (Some(0), ""));
    Ok(())
}

#[test]
fn capture_times_count_from_midnight_and_not_from_the_session_start() -> Result<()> {
    let rate = brotools_engine::timecode::Rate::default();
    let hour = |h: u64| Timecode {
        rate,
        start: rate.day() / 24 * h,
    };
    // The second one is recorded past midnight.
    for (code, start, told) in [
        (hour(1), 500, 172_800_500),
        (hour(23), 172_800_500, 500),
        (hour(0), 500, 500),
    ] {
        let dir = tempfile::tempdir()?;
        let armed = arm(dir.path(), &[Inputs::Mono(0)]);
        let (take, mut capture) = Multitrack::prepare(&armed, 4, 48000, start, None, None)?;
        take.clock(code);
        push(&mut capture, &block(4, 0..100));
        let take = takes(take.finish()).remove(0);
        assert_eq!(time(&take.path), Some(told));
        // So a spotted import puts it back where it was.
        assert_eq!(code.place(told, 48000)?, start);
    }
    Ok(())
}

#[test]
fn the_time_goes_to_the_recording_and_not_to_its_name() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Mono(0)]);
    let (mut capture, mut queue, shared, files) = queued(&armed, 9000);
    push(&mut capture, &block(4, 0..500));
    let (_, mut written) = finish(capture, &mut queue, &shared, files);
    let (path, file) = written.remove(0)?;
    // Meanwhile another recording gets the name.
    let moved = dir.path().join("Moved.wav");
    std::fs::rename(&path, &moved)?;
    std::fs::copy(&moved, &path)?;
    brotools_engine::stamp(&file.unwrap(), 700)?;
    assert_eq!((time(&path), time(&moved)), (None, Some(700)));
    check(&moved, Inputs::Mono(0), 0..500);
    Ok(())
}
#[test]
fn what_leads_in_leaves_room_for_an_open_take() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let armed = arm(dir.path(), &[Inputs::Stereo(0, 1)]);
    let most = record::riff_limit(2);
    for (before, fits) in [(most, false), (most - 48000 * 5, false), (most / 2, true)] {
        let (_, player) = backing(dir.path(), 48000, 4000)?;
        let mut clock = Clock::new(48000, player.latency() as u64, false);
        clock.rolls = [before, 0];
        let made = Multitrack::prepare(&armed, 4, 48000, 0, None, Some(Arc::new(clock)));
        assert_eq!(made.is_ok(), fits, "{before}");
        drop(made);
    }
    Ok(())
}
