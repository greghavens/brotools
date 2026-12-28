//! Selected-device recording. The producer owns no file handles or blocking primitives.
use super::*;
use cpal::Sample;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::Ordering::{Acquire, Release};
type Frame = [f32; 2];
/// One continuous recording, cut into a fixed number of equal timeline passes.
#[derive(Clone, Copy, Debug)]
pub struct Passes {
    pub frames: u64,
    pub count: u32,
}

impl Passes {
    fn limit(self, channels: u16) -> Result<u64> {
        let total = self
            .frames
            .checked_mul(u64::from(self.count))
            .ok_or("loop take length overflow")?;
        if self.frames == 0
            || !(1..=128).contains(&self.count)
            || !(1..=2).contains(&channels)
            || total > riff_limit(channels)
        {
            return Err("choose 1–128 passes fitting a single WAV recording".into());
        }
        Ok(total)
    }
}

fn riff_limit(channels: u16) -> u64 {
    (u64::from(u32::MAX) - 128) / (4 * u64::from(channels))
}

#[derive(Default)]
struct Progress {
    passes: Option<Passes>,
    limit: Option<u64>,
    start: u64,
    notices: Notices,
    high_water: AtomicU64,
    published: AtomicBool,
    frames: AtomicU64,
    peak: AtomicU64,
    failed: AtomicBool,
    stop: AtomicBool,
}
struct Capture {
    queue: Producer<Frame>,
    state: Arc<Progress>,
    /// Width of the device, and the two channels that fill a frame.
    channels: usize,
    keep: [usize; 2],
}
impl Capture {
    fn push<T: SizedSample>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        if self
            .state
            .limit
            .is_some_and(|limit| self.state.frames.load(Relaxed) >= limit)
        {
            return;
        }
        if !data.len().is_multiple_of(self.channels) {
            self.state.failed.store(true, Release);
            return;
        }
        let data = if let Some(limit) = self.state.limit {
            let remaining = limit.saturating_sub(self.state.frames.load(Relaxed));

            let cap = usize::try_from(remaining)
                .unwrap_or(usize::MAX)
                .saturating_mul(self.channels);
            &data[..data.len().min(cap)]
        } else {
            data
        };
        let count = data.len() / self.channels;
        if self.state.failed.load(Relaxed) {
            return;
        }
        let free = self.queue.slots();
        let used = self.queue.buffer().capacity() - free;
        self.state
            .high_water
            .fetch_max((used + count) as u64, Relaxed);
        if count > free {
            self.state.failed.store(true, Release);
            return;
        }
        let mut peak = 0f32;
        for samples in data.chunks_exact(self.channels) {
            let pair = [
                f32::from_sample(samples[self.keep[0]]),
                f32::from_sample(samples[self.keep[1]]),
            ];
            if !pair[0].is_finite() || !pair[1].is_finite() || self.queue.push(pair).is_err() {
                self.state.failed.store(true, Release);
                return;
            }
            peak = peak.max(pair[0].abs()).max(pair[1].abs());
        }
        self.state
            .peak
            .fetch_max(u64::from(peak.to_bits()), Relaxed);
        self.state.frames.fetch_add(count as u64, Relaxed);
    }
}

fn drain(
    queue: &mut Consumer<Frame>,
    state: &Progress,
    mut temp: tempfile::NamedTempFile,
    path: &Path,
    spec: hound::WavSpec,
) -> Result<()> {
    // Never unlink a recoverable take on an I/O error. A failed flush may
    // leave an incomplete WAV, so preserve the path for inspection.
    temp.disable_cleanup(true);
    let write = write_take(queue, state, temp.as_file_mut(), spec).and_then(|frames| {
        temp.as_file().sync_all()?;
        Ok(frames)
    });
    match write {
        Ok(0) => {
            temp.disable_cleanup(false);
            return Err("capture stopped before receiving any audio".into());
        }
        Ok(_) => {}
        Err(error) => {
            return Err(format!(
                "recording write failed: {error}. Unfinished take retained at {}",
                temp.path().display()
            )
            .into());
        }
    }
    if let Err(e) = temp.persist_noclobber(path) {
        let (_, recovery) = e.file.keep()?;
        let take = Take {
            path: recovery,
            start: state.start,
            rate: spec.sample_rate,
            passes: state.passes,
            partial: state.failed.load(Acquire),
            notices: state.notices.summary(),
        };
        let message = match take.recover_at(path) {
            Ok(target) => format!("open {}", target.display()),
            Err(error) => format!("could not write timeline position: {error}"),
        };
        return Err(format!(
            "destination unavailable, take retained at {} at frame {}, {message}",
            take.path.display(),
            take.start
        )
        .into());
    }
    state.published.store(true, Release);
    if state.failed.load(Acquire) {
        return Err(format!("capture interrupted, partial take at {}", path.display()).into());
    }
    Ok(())
}

fn write_take(
    queue: &mut Consumer<Frame>,
    state: &Progress,
    file: impl std::io::Write + std::io::Seek,
    spec: hound::WavSpec,
) -> Result<u64> {
    let mut w = hound::WavWriter::new(std::io::BufWriter::new(file), spec)?;
    let limit = riff_limit(spec.channels);
    let mut frames = 0;
    loop {
        let stopped = state.stop.load(Acquire) || state.failed.load(Acquire);
        while let Ok(pair) = queue.pop() {
            if frames == limit {
                state.failed.store(true, Release);
                break;
            }
            for x in &pair[..spec.channels as usize] {
                w.write_sample(*x)?;
            }
            frames += 1;
            if frames.is_multiple_of(u64::from(spec.sample_rate)) {
                w.flush()?;
            }
        }
        if frames == limit && state.limit != Some(limit) {
            state.failed.store(true, Release);
        }
        if stopped || frames == limit {
            break;
        }
        thread::sleep(Duration::from_millis(4));
    }
    w.finalize()?;
    Ok(frames)
}

fn capacity(rate: u32) -> usize {
    (rate as usize).saturating_mul(10).clamp(16384, 1_920_000)
}
pub struct Take {
    pub path: PathBuf,
    pub start: u64,
    pub rate: u32,
    pub passes: Option<Passes>,
    pub partial: bool,
    pub notices: String,
}
impl Take {
    pub fn session(&self, project: &Path) -> Result<Session> {
        let mut doc = Session::stems(project, std::slice::from_ref(&self.path))?;
        if doc.sample_rate != self.rate {
            return Err("recorded sample rate changed".into());
        }
        doc.bind_media(project)?;
        doc.tracks[0].clips[0].start = self.start;
        if self.partial {
            doc.tracks[0].name.push_str(" [partial]");
        }
        if !self.notices.is_empty() {
            doc.tracks[0].name.push_str(&format!(" [{}]", self.notices));
        }
        if let Some(passes) = self.passes {
            let source = doc.tracks.pop().ok_or("no recorded source")?;
            let clip = &source.clips[0];
            let total = clip.frames;
            if total > passes.limit(1)? {
                return Err("capture exceeds the selected range".into());
            }
            for (i, offset) in (0..passes.count).map(|n| (n, u64::from(n) * passes.frames)) {
                if offset >= total {
                    break;
                }
                let mut track = source.clone();
                track.mute = i != 0;
                track.name = format!("{} · Pass {}", track.name, i + 1);
                track.take = Some(brotools_engine::Take {
                    group: 1,
                    lane: i,
                    side: 0,
                });
                track.clips[0].offset = offset;
                track.clips[0].frames = (total - offset).min(passes.frames);
                doc.tracks.push(track);
            }
        }
        Ok(doc)
    }
    pub fn recover(&self) -> Result<PathBuf> {
        self.recover_at(&self.path)
    }
    fn recover_at(&self, base: &Path) -> Result<PathBuf> {
        for i in 0..1024 {
            let target = if i == 0 {
                base.with_added_extension("recovery.brotools")
            } else {
                base.with_added_extension(format!("{i}.recovery.brotools"))
            };
            if target.try_exists()? {
                continue;
            }
            match self.session(&target)?.save_new(&target) {
                Ok(()) => return Ok(target),
                Err(_) if target.try_exists()? => continue,
                Err(e) => return Err(e),
            }
        }
        Err("recovery filenames occupied".into())
    }
}
pub struct Recording {
    pub input_label: String,
    stream: Option<cpal::Stream>,
    state: Arc<Progress>,
    path: PathBuf,
    writer: Option<thread::JoinHandle<std::result::Result<(), String>>>,
    pub start: u64,
    pub rate: u32,
}
impl Recording {
    pub fn begin(
        path: PathBuf,
        hz: Option<u32>,
        start: u64,
        setup: &audio_io::Setup,
        passes: Option<Passes>,
    ) -> Result<Self> {
        if path.try_exists()? {
            return Err("choose a new take filename".into());
        }
        let device = audio_io::resolve(setup.input.as_deref(), true)?;
        let input_label = device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| {
                setup
                    .input
                    .clone()
                    .unwrap_or_else(|| "System input".to_string())
            });
        let default = device.default_input_config()?;
        let rate = hz.unwrap_or(default.sample_rate());
        let config = device.supported_input_configs()?;
        let natural = default.channels();
        let chosen = audio_io::choose_input(config, rate, setup.block, setup.input_pick, natural);
        let (config, pick) =
            chosen.ok_or("input cannot record at the project rate and requested buffer size")?;
        let spec = hound::WavSpec {
            channels: 1 + u16::from(pick.stereo),
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let (queue, mut reader) = RingBuffer::new(capacity(rate));
        let state = Arc::new(Progress {
            passes,
            limit: passes.map(|p| p.limit(spec.channels)).transpose()?,
            start,
            ..Progress::default()
        });
        let capture = Capture {
            queue,
            state: state.clone(),
            channels: usize::from(config.channels()),
            keep: [pick.first, pick.last()].map(usize::from),
        };
        let format = config.sample_format();
        let config = audio_io::stream_config(config, setup.block);
        let stream = match format {
            SampleFormat::F32 => input::<f32>(&device, config, capture)?,
            SampleFormat::I16 => input::<i16>(&device, config, capture)?,
            SampleFormat::I32 => input::<i32>(&device, config, capture)?,
            SampleFormat::I24 => input::<cpal::I24>(&device, config, capture)?,
            _ => unreachable!(),
        };
        let temp = tempfile::Builder::new()
            .prefix(&format!(".brotools-take-{rate}Hz-start-{start}-"))
            .suffix(".wav")
            .tempfile_in(path.parent().ok_or("no take directory")?)?;
        let dest = path.clone();
        let status = state.clone();
        let writer = thread::Builder::new()
            .name("capture-writer".into())
            .spawn(move || {
                let result =
                    drain(&mut reader, &status, temp, &dest, spec).map_err(|e| e.to_string());
                if result.is_err() {
                    status.failed.store(true, Release)
                }
                result
            })?;
        let take = Self {
            input_label: format!("{input_label} · In {pick} · {format:?}"),
            stream: Some(stream),
            state,
            writer: Some(writer),
            path,
            start,
            rate,
        };
        take.stream.as_ref().unwrap().play()?;
        Ok(take)
    }
    pub fn frames(&self) -> u64 {
        self.state.frames.load(Relaxed)
    }
    pub fn reached_out(&self) -> bool {
        self.state.limit.is_some_and(|n| self.frames() >= n)
    }
    pub fn pass_position(&self) -> (u64, Option<(u32, u32)>) {
        let frames = self.frames();
        if let Some(p) = self.state.passes {
            let pass = (frames / p.frames).min(u64::from(p.count - 1));
            (
                self.start.saturating_add(frames - pass * p.frames),
                Some((pass as u32 + 1, p.count)),
            )
        } else {
            (self.start.saturating_add(frames), None)
        }
    }
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.state.peak.swap(0, Relaxed) as u32)
    }
    pub fn failed(&self) -> bool {
        self.state.failed.load(Acquire)
    }
    fn close(&mut self) -> Result<()> {
        drop(self.stream.take());
        self.state.stop.store(true, Release);
        if let Some(writer) = self.writer.take() {
            writer
                .join()
                .map_err(|_| "capture writer stopped unexpectedly")??;
        }
        Ok(())
    }
    pub fn notices(&self) -> String {
        self.state.notices.summary()
    }
    pub fn high_water_percent(&self) -> u64 {
        self.state.high_water.load(Relaxed) * 100 / capacity(self.rate) as u64
    }
    pub fn finish(mut self) -> Result<Take> {
        let result = self.close();
        if !self.state.published.load(Acquire) {
            let cause = result
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no output".into());
            return Err(format!(
                "{} at frame {} ({} Hz): {cause}",
                self.path.display(),
                self.start,
                self.rate
            )
            .into());
        }
        Ok(Take {
            path: self.path.clone(),
            start: self.start,
            rate: self.rate,
            passes: self.state.passes,
            partial: result.is_err() || self.failed(),
            notices: self.notices(),
        })
    }
}
impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
fn input<T: SizedSample>(
    dev: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: Capture,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let errors = capture.state.clone();
    Ok(dev.build_input_stream(
        config,
        move |data: &[T], _| capture.push(data),
        move |error| {
            if errors
                .limit
                .is_some_and(|end| errors.frames.load(Acquire) >= end)
            {
                return;
            }
            if !errors
                .notices
                .recoverable(error.kind(), errors.frames.load(Relaxed))
            {
                errors.failed.store(true, Release);
            }
        },
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec() -> hound::WavSpec {
        hound::WavSpec {
            sample_rate: 48000,
            channels: 2,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        }
    }

    #[test]
    fn checkpoint_header_is_readable_before_stop() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("checkpoint.wav");
        let file = std::fs::File::create(&path)?;
        let (mut sender, mut reader) = RingBuffer::new(48000);
        for _ in 0..48000 {
            sender.push([0.5, -0.25]).unwrap();
        }
        let state = Arc::new(Progress::default());
        let worker = state.clone();
        let handle = thread::spawn(move || {
            write_take(&mut reader, &worker, file, spec()).map_err(|e| e.to_string())
        });
        let start = Instant::now();
        let observed = loop {
            if let Ok(mut wav) = hound::WavReader::open(&path)
                && wav.duration() == 48000
                && wav.seek(47999).is_ok()
            {
                break wav.samples::<f32>().collect::<hound::Result<Vec<_>>>().ok();
            }
            if start.elapsed() > Duration::from_secs(5) || handle.is_finished() {
                break None;
            }
            thread::sleep(Duration::from_millis(10));
        };
        state.stop.store(true, Release);
        assert_eq!(handle.join().unwrap()?, 48000);
        assert_eq!(observed, Some(vec![0.5, -0.25]));
        Ok(())
    }
    #[test]
    fn destination_collision_keeps_audio_and_original_frame() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dest = dir.path().join("take.wav");
        std::fs::write(&dest, b"other file")?;
        let previous = dest.with_added_extension("recovery.brotools");
        std::fs::write(&previous, b"other session")?;
        let temp = tempfile::Builder::new()
            .suffix(".wav")
            .tempfile_in(dir.path())?;
        let (mut sender, mut reader) = RingBuffer::new(1);
        sender.push([0.5, -0.25]).unwrap();
        let state = Progress {
            start: 24000,
            ..Progress::default()
        };
        state.stop.store(true, Release);
        let err = drain(&mut reader, &state, temp, &dest, spec()).unwrap_err();
        assert!(err.to_string().contains("recovery.brotools"));
        assert_eq!(std::fs::read(&dest)?, b"other file");
        assert_eq!(std::fs::read(&previous)?, b"other session");
        let path = dest.with_added_extension("1.recovery.brotools");
        let mut player = Session::load(&path)?.prepare(&path)?;
        player.seek(24000);
        player.play();
        let mut last = [[0.; 2]; 1];
        player.render(&mut last);
        assert_eq!(last[0], [0.5, -0.25]);
        Ok(())
    }
    #[test]
    fn writer_failure_retains_the_recovery_path() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let temp = tempfile::NamedTempFile::new_in(dir.path())?;
        let recovery = temp.path().to_owned();
        let (_, temp_path) = temp.into_parts();
        let read_only = std::fs::File::open(&recovery)?;
        let temp = tempfile::NamedTempFile::from_parts(read_only, temp_path);
        let (mut sender, mut reader) = RingBuffer::new(1);
        sender.push([0.5, 0.25]).unwrap();
        let state = Progress::default();
        state.stop.store(true, Release);
        let dest = dir.path().join("take.wav");
        let error = drain(&mut reader, &state, temp, &dest, spec()).unwrap_err();
        assert!(error.to_string().contains(&*recovery.to_string_lossy()));
        assert!(recovery.is_file());
        assert!(!dest.exists());
        Ok(())
    }
    #[test]
    fn checkpoint_keeps_interleaved_samples_and_empty_stop_leaves_no_take() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dest = dir.path().join("take.wav");
        let (mut sender, mut reader) = RingBuffer::new(48001);
        let state = Progress::default();
        state.stop.store(true, Release);
        assert!(
            drain(
                &mut reader,
                &state,
                tempfile::NamedTempFile::new_in(dir.path())?,
                &dest,
                spec()
            )
            .is_err()
        );
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        for i in 0..48001 {
            sender.push([i as f32, -(i as f32)]).unwrap();
        }
        drain(
            &mut reader,
            &state,
            tempfile::NamedTempFile::new_in(dir.path())?,
            &dest,
            spec(),
        )?;
        let mut wav = hound::WavReader::open(&dest)?;
        assert_eq!(wav.duration(), 48001);
        wav.seek(48000)?;
        assert_eq!(
            wav.samples::<f32>().collect::<hound::Result<Vec<_>>>()?,
            [48000., -48000.]
        );
        Ok(())
    }
    #[test]
    fn pass_capture_clamps_inside_input_block_and_recovers_early_stop() -> Result<()> {
        for total in [5, 9] {
            let passes = Passes {
                frames: 3,
                count: 3,
            };
            let limit = passes.limit(2)?;
            let (queue, mut reader) = RingBuffer::new(9);
            let state = Arc::new(Progress {
                start: 250,
                limit: Some(limit),
                passes: Some(passes),
                ..Default::default()
            });
            let mut capture = Capture {
                queue,
                state: state.clone(),
                channels: 2,
                keep: [0, 1],
            };
            let input = (0..total)
                .flat_map(|i| [i as f32 / 16., -(i as f32) / 16.])
                .collect::<Vec<_>>();
            capture.push(&input[..4]);
            capture.push(&input[4..]);
            if total == 9 {
                capture.push(&[f32::NAN; 8]);
            }
            assert!(!state.failed.load(Acquire));
            assert_eq!(state.frames.load(Relaxed), total);
            state.stop.store(true, Release);
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("passes.wav");
            drain(
                &mut reader,
                &state,
                tempfile::NamedTempFile::new_in(dir.path())?,
                &path,
                spec(),
            )?;
            let take = Take {
                passes: Some(passes),
                path: path.clone(),
                rate: 48000,
                start: 250,
                partial: false,
                notices: String::new(),
            };
            let saved = take.recover()?;
            let mut session = Session::load(&saved)?;
            assert_eq!(session.tracks.len() as u64, total.div_ceil(3));
            for i in 0..session.tracks.len() {
                assert_eq!(session.tracks[i].mute, i != 0);
                let c = &session.tracks[i].clips[0];
                assert_eq!(
                    (c.start, c.offset, c.frames),
                    (250, 3 * i as u64, (total - 3 * i as u64).min(3))
                );
                session.select_take(i)?;
                let mut player = session.prepare(&saved)?;
                player.seek(250);
                player.play();
                let mut buf = [[0.; 2]; 3];
                player.render(&mut buf);
                for (j, frame) in buf.iter().enumerate() {
                    let pos = 3 * i + j;
                    assert_eq!(
                        *frame,
                        if pos < total as usize {
                            [input[2 * pos], input[2 * pos + 1]]
                        } else {
                            [0.; 2]
                        }
                    );
                }
                session.select_take(0)?;
            }
            assert_eq!(hound::WavReader::open(path)?.duration(), total as u32);
        }
        Ok(())
    }
    #[test]
    fn planned_pass_length_obeys_wav_and_count_limits() {
        for (frames, count) in [
            (0, 1),
            (1, 0),
            (1, 129),
            (u64::MAX, 2),
            (riff_limit(2) + 1, 1),
        ] {
            assert!(Passes { frames, count }.limit(2).is_err());
        }
        assert_eq!(
            Passes {
                frames: riff_limit(2),
                count: 1
            }
            .limit(2)
            .unwrap(),
            riff_limit(2)
        );
    }

    #[test]
    fn capture_holds_a_stalled_writer_backlog() {
        let rate = 48000;
        let (queue, reader) = RingBuffer::new(capacity(rate));
        let state = Arc::new(Progress::default());
        let mut capture = Capture {
            queue,
            state: state.clone(),
            channels: 2,
            keep: [0, 1],
        };
        // Leave the consumer idle for the equivalent of 1.5 seconds at 48 kHz.
        for _ in 0..150 {
            capture.push(&[0.25f32; 960]);
        }
        assert!(!state.failed.load(Acquire));
        assert_eq!(reader.slots(), 72000);
        assert_eq!(state.high_water.load(Relaxed), 72000);
        assert_eq!(capacity(384000), 1_920_000);
    }
    #[test]
    fn only_the_picked_inputs_of_a_wide_interface_are_recorded() {
        for (keep, expected) in [
            ([2, 3], [[2., 3.], [6., 7.]]),
            ([1, 1], [[1., 1.], [5., 5.]]),
        ] {
            let (queue, mut reader) = RingBuffer::new(8);
            let state = Arc::new(Progress {
                limit: Some(2),
                ..Default::default()
            });
            let mut capture = Capture {
                queue,
                state: state.clone(),
                channels: 4,
                keep,
            };
            let input = (0..12).map(|n| n as f32).collect::<Vec<_>>();
            capture.push(&input);
            assert_eq!([reader.pop().unwrap(), reader.pop().unwrap()], expected);
            assert!(reader.pop().is_err() && !state.failed.load(Acquire));
            assert_eq!(
                f32::from_bits(state.peak.load(Relaxed) as u32),
                expected[1][1]
            );
        }
    }
    #[test]
    fn paired_capture_and_overrun() -> Result<()> {
        let (queue, mut reader) = RingBuffer::new(2);
        let state = Arc::new(Progress::default());
        let mut cap = Capture {
            queue,
            state: state.clone(),
            channels: 2,
            keep: [0, 1],
        };
        cap.push(&[16384i16, -8192, 0, 4096]);
        assert_eq!(state.frames.load(Relaxed), 2);
        cap.push(&[1f32, 2.]);
        assert!(state.failed.load(Acquire));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("partial.wav");
        let spec = hound::WavSpec {
            sample_rate: 48000,
            channels: 2,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        assert!(
            drain(
                &mut reader,
                &state,
                tempfile::NamedTempFile::new_in(dir.path())?,
                &path,
                spec
            )
            .is_err()
        );
        let values = hound::WavReader::open(path)?
            .samples::<f32>()
            .collect::<hound::Result<Vec<_>>>()?;
        assert_eq!(values, [0.5, -0.25, 0., 0.125]);
        Ok(())
    }
}
