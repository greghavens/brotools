//! A simulated interface in virtual time. No audio device is ever opened.
use super::*;
use cpal::{ErrorKind, I24, OutputStreamTimestamp, StreamInstant};

const RATES: [u32; 6] = [44100, 48000, 88200, 96000, 176400, 192000];

/// Names its channel and frame, exactly, for up to 64 channels.
fn signal(channel: usize, frame: usize) -> f32 {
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
        path: dir.join(format!("Track {i}.wav")),
        monitor: [0.; 2],
    };
    inputs.iter().enumerate().map(arm).collect()
}
fn samples(path: &Path) -> Vec<f32> {
    let mut wav = hound::WavReader::open(path).unwrap();
    wav.samples().collect::<hound::Result<_>>().unwrap()
}
fn check(path: &Path, inputs: Inputs, frames: std::ops::Range<usize>) {
    let list = inputs.list();
    let wanted = frames.flat_map(|n| list.iter().map(move |c| signal(usize::from(*c), n)));
    assert!(samples(path).into_iter().eq(wanted), "{inputs:?}");
}
fn takes(done: Finished) -> Vec<TrackTake> {
    assert_eq!(done.errors, []);
    done.takes
}
fn push(capture: &mut Capture, data: &[f32]) {
    capture.push(data, Instant::now(), Duration::ZERO);
}

/// An interface whose first two outputs are cabled to its first two inputs.
struct Rig {
    channels: usize,
    /// Picked output, cabled with its neighbour.
    first: usize,
    rate: u32,
    block: usize,
    /// Converter and driver delays in frames.
    late: [usize; 2],
    epoch: Instant,
    now: usize,
    cable: Vec<[f32; 2]>,
}
impl Rig {
    fn new(channels: usize, rate: u32, block: usize) -> Self {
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
        let (from, to) = (self.now, self.now + self.block);
        let mut out = vec![0.; self.block * self.channels];
        if let Some(renderer) = renderer {
            let callback = StreamInstant::ZERO + self.time(from);
            let time = OutputStreamTimestamp {
                callback,
                playback: callback + self.time(self.late[1]),
            };
            renderer.render(&mut out, time, self.epoch + self.time(from));
        }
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
        capture.push(&data, self.epoch + self.time(done), latency);
        self.now = to;
        out
    }
}

/// A session with one stereo recording, and a player for it.
fn backing(dir: &Path, rate: u32, frames: usize) -> Result<(Vec<[f32; 2]>, Player)> {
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
    mut player: Player,
    start: u64,
    passes: Option<Passes>,
) -> Result<(Multitrack, Capture, Renderer)> {
    player.seek(start);
    let clock = Arc::new(Clock::new(rig.rate, player.latency() as u64));
    let (sender, monitor) = overdub::monitor(rig.rate);
    let link = Some((clock.clone(), sender));
    let (mut take, capture) =
        Multitrack::prepare(armed, rig.channels, rig.rate, start, passes, link)?;
    let renderer = Renderer::new(
        player,
        rig.channels,
        rig.first,
        Some(Tap { clock, monitor }),
    );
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
            check(&take.path, inputs[i], 0..total);
        }
        assert_eq!(takes.len(), 34);
    }
    Ok(())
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
    let take = takes(take.finish()).remove(0);
    let placed = take.placements(u64::MAX);
    assert_eq!((placed[0].start, placed[0].frames), (0, 81 * 128));
    Ok(())
}

#[test]
fn monitoring_follows_each_track_and_reaches_only_the_picked_pair() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, mut player) = backing(dir.path(), 48000, 100)?;
    player.seek(100);
    let mut rig = Rig::new(8, 48000, 64);
    rig.first = 2;
    let mut armed = arm(dir.path(), &[Inputs::Mono(5), Inputs::Stereo(6, 7)]);
    armed[0].monitor = [1., 0.5];
    let (take, mut capture, mut renderer) = duplex(&armed, &rig, player, 100, None)?;
    for _ in 0..20 {
        rig.step(&mut capture, Some(&mut renderer));
    }
    let find = |out: &[f32], scale: [f32; 2], inputs: [usize; 2]| {
        // Whole blocks of the input, a short and constant time later.
        (0..4096).any(|from| {
            out.as_chunks::<8>().0.iter().enumerate().all(|(n, f)| {
                let wanted = [0, 1].map(|s| signal(inputs[s], from + n) * scale[s]);
                f[2..4] == wanted && f[..2] == [0.; 2] && f[4..] == [0.; 4]
            })
        })
    };
    let out = rig.step(&mut capture, Some(&mut renderer));
    assert!(find(&out, [1., 0.5], [5, 5]));
    take.monitor(0, [0.; 2]);
    take.monitor(1, [1.; 2]);
    let mut last = vec![];
    for _ in 0..8 {
        last = rig.step(&mut capture, Some(&mut renderer));
    }
    assert!(
        last.as_chunks::<8>()
            .0
            .iter()
            .all(|f| f[2] != 0. && f[3] > f[2])
    );
    take.monitor(1, [0.; 2]);
    for _ in 0..8 {
        last = rig.step(&mut capture, Some(&mut renderer));
    }
    assert!(last.iter().all(|x| *x == 0.));
    takes(take.finish());
    Ok(())
}

fn queued(armed: &[Armed], frames: usize) -> (Capture, Consumer<f32>, Arc<Shared>, Vec<File>) {
    let width = armed.iter().map(|a| a.inputs.list().len()).sum::<usize>();
    let (sender, queue) = RingBuffer::new(frames * width);
    let shared = Arc::new(Shared::new(armed, None, None));
    let capture = Capture::new(armed, 4, shared.clone(), sender, None);
    let file = |a: &Armed| File {
        temp: tempfile::NamedTempFile::new_in(a.path.parent().unwrap()).unwrap(),
        path: a.path.clone(),
        channels: a.inputs.list().len() as u16,
    };
    (capture, queue, shared, armed.iter().map(file).collect())
}

#[test]
fn overload_cuts_every_track_at_the_same_frame() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let inputs = [Inputs::Mono(3), Inputs::Stereo(0, 2)];
    let armed = arm(dir.path(), &inputs);
    let (mut capture, mut queue, shared, files) = queued(&armed, 10);
    push(&mut capture, &block(4, 0..8));
    assert!(!shared.failed.load(Acquire));
    push(&mut capture, &block(4, 8..16));
    push(&mut capture, &block(4, 16..17));
    assert!(shared.failed.load(Acquire));
    assert_eq!(shared.frames.load(Relaxed), 8);
    let (frames, written) = write(&mut queue, &shared, files, 48000);
    assert_eq!(frames, 8);
    for (path, inputs) in written.into_iter().zip(inputs) {
        check(&path?, inputs, 0..8);
    }
    // A writer stalled for 1.5 seconds loses nothing at the real size.
    let armed = arm(&dir.path().join("."), &[Inputs::Mono(1); 32]);
    let (mut capture, _queue, shared, _files) = queued(&armed, capacity(48000, 32) / 32);
    for n in 0..150 {
        push(&mut capture, &block(4, n * 480..(n + 1) * 480));
    }
    assert!(!shared.failed.load(Acquire));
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
        track: 0,
        path: "x.wav".into(),
        start: 1000,
        lead: -40,
        span: u64::MAX,
        rate: 48000,
        passes: None,
        partial: false,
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
    (take.passes, take.lead) = (None, 500);
    assert_eq!(take.placements(500), []);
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
    };
    files.insert(0, read_only);
    push(&mut capture, &block(4, 0..9000));
    let (_, written) = write(&mut queue, &shared, files, 48000);
    assert!(shared.failed.load(Acquire));
    let error = written[0].as_ref().unwrap_err();
    assert!(error.contains(&*kept.to_string_lossy()) && kept.is_file());
    check(written[1].as_ref().unwrap(), Inputs::Mono(1), 0..9000);
    Ok(())
}

#[test]
fn a_picked_input_becomes_one_track() {
    let pick = |first, stereo| Inputs::from(audio_io::Pick { first, stereo });
    assert_eq!(pick(7, false), Inputs::Mono(7));
    assert_eq!(pick(2, true), Inputs::Stereo(2, 3));
}
