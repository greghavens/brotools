mod audio_io;
mod desktop;
mod monitor;
mod notices;
mod record;
use brotools_engine::{Mixer, Player, Result, Session};
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use notices::Notices;
use std::{
    io::BufRead,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Relaxed, SeqCst},
        },
    },
    thread,
    time::{Duration, Instant},
};

const USAGE: &str = concat!(
    "studio [SESSION] | devices | ",
    "inspect-wav WAV... | inspect-ptx SESSION.ptx | import-midi PROJECT SONG.mid RATE | export-midi PROJECT OUT.mid | import PROJECT WAV... | spot-bwf PROJECT WAV... | check PROJECT | ",
    "collect PROJECT NEW_DIR | relink PROJECT AUDIO_DIR NEW_DIR | ",
    "play PROJECT [DEVICE_ID] | render PROJECT OUT.wav [IN OUT] | print-stems PROJECT NEW_DIR [IN OUT] | waveform PROJECT OUT.svg"
);

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [] => desktop::launch(None),
        [command] if command == "studio" => desktop::launch(None),
        [command, file] if command == "studio" => desktop::launch(Some(file.into())),
        [command] if command == "--help" || command == "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        [command] if command == "--version" || command == "-V" => {
            println!("Bro Tools {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [command] if command == "devices" => devices(),
        [command, files @ ..] if command == "inspect-wav" && !files.is_empty() => {
            let paths = files.iter().map(PathBuf::from).collect::<Vec<_>>();
            let batch = brotools_engine::WavBatch::inspect(&paths);
            serde_json::to_writer_pretty(std::io::stdout().lock(), &batch)?;
            println!();
            Ok(())
        }
        [command, file] if command == "inspect-ptx" => {
            let summary = brotools_session_import::inspect_ptx(Path::new(file))?;
            serde_json::to_writer_pretty(std::io::stdout().lock(), &summary)?;
            println!();
            Ok(())
        }
        [cmd, path, dest, bounds @ ..] if cmd == "print-stems" => {
            let range = match bounds {
                [] => None,
                [first, last] => Some(first.parse()?..last.parse()?),
                _ => return Err(USAGE.into()),
            };
            let from = Path::new(path);
            let saved = Session::load(from)?.print_stems(
                from,
                Path::new(dest),
                range,
                &mut Default::default(),
            )?;
            println!("Consolidated master inputs · {}", saved.display());
            Ok(())
        }
        [cmd, path, dest] if cmd == "collect" => {
            let from = Path::new(path);
            let new = Session::load(from)?.collect_media(from, Path::new(dest), None)?;
            println!("Collected {}", new.display());
            Ok(())
        }
        [cmd, path, folder, dest] if cmd == "relink" => {
            let from = Path::new(path);
            let new = Session::load(from)?.collect_media(
                from,
                Path::new(dest),
                Some(Path::new(folder)),
            )?;
            println!("Relinked {}", new.display());
            Ok(())
        }
        [command, path, source, rate] if command == "import-midi" => {
            let doc = brotools_session_import::read_midi(Path::new(source), rate.parse()?)?;
            doc.save_new(Path::new(path))?;
            println!(
                "Imported {} MIDI tracks. Native sine audition plays notes and sustain only. Other events preserved.",
                doc.tracks.len()
            );
            Ok(())
        }
        [command, path, out] if command == "export-midi" => {
            brotools_session_import::export_midi(&Session::load(Path::new(path))?, Path::new(out))?;
            println!("Exported MIDI events only. Audio and mixer controls remain in the project.");
            Ok(())
        }
        [command, path, files @ ..] if command == "import" || command == "spot-bwf" => {
            let path = Path::new(path);
            let files = files.iter().map(PathBuf::from).collect::<Vec<_>>();
            let (mut session, mode) = if command == "spot-bwf" {
                (
                    Session::broadcast_stems(path, &files)?,
                    "BWF sample positions",
                )
            } else {
                (Session::stems(path, &files)?, "frame zero")
            };
            session.bind_media(path)?;
            session.save_new(path)?;
            println!(
                "Imported {} WAV files at {} Hz using {mode}.",
                session.tracks.len(),
                session.sample_rate
            );
            println!("Original session edits, routing and processors unavailable.");
            Ok(())
        }
        [command, file, rest @ ..]
            if matches!(command.as_str(), "play" | "check" | "render" | "waveform") =>
        {
            let path = Path::new(file);
            let player = Session::load(path)?.prepare(path)?;
            match (command.as_str(), rest) {
                ("render", [out, start, end]) => {
                    player.bounce_range(Path::new(out), start.parse()?..end.parse()?)
                }
                ("render", [out]) => player.bounce(Path::new(out)),
                ("waveform", [out]) => player.waveform(Path::new(out)),
                ("check", []) => {
                    println!("{} frames at {} Hz", player.end(), player.sample_rate());
                    Ok(())
                }
                ("play", [] | [_]) => play(player, rest.first()),
                _ => Err(USAGE.into()),
            }
        }
        [file] if Path::new(file).is_file() => desktop::launch(Some(file.into())),
        _ => Err(USAGE.into()),
    }
}

fn devices() -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let host = cpal::default_host();
    for dev in host.devices()? {
        let Ok(id) = dev.id() else { continue };
        let description = dev
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| "(unnamed)".into());
        if let Err(e) = writeln!(out, "{id}  {description}") {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(e.into());
        }
    }
    let defaults = [
        ("input", host.default_input_device()),
        ("output", host.default_output_device()),
    ];
    for (role, dev) in defaults {
        if let Some(d) = dev {
            writeln!(out, "Default {role} {}", d.id()?)?;
        }
    }
    Ok(())
}

fn output(
    player: Player,
    id: Option<&str>,
    block: Option<u32>,
    pick: Option<audio_io::Pick>,
) -> Result<Playback> {
    let device = audio_io::resolve(id, false)?;
    let configs = device.supported_output_configs()?;
    let config = audio_io::choose_output(configs, player.sample_rate(), block, pick);
    let config = config.ok_or_else(|| {
        let pair = pick.map_or(String::new(), |p| format!(" on outputs {p}"));
        format!("device cannot play at the session rate and requested buffer size{pair}")
    })?;
    let first = pick.map_or(0, |p| usize::from(p.first));
    let format = config.sample_format();
    let config = audio_io::stream_config(config, block);
    println!("{} {format:?} {config:?}", device.id()?);
    match format {
        SampleFormat::F32 => stream::<f32>(player, device, config, first),
        SampleFormat::I32 => stream::<i32>(player, device, config, first),
        SampleFormat::I24 => stream::<cpal::I24>(player, device, config, first),
        SampleFormat::I16 => stream::<i16>(player, device, config, first),
        _ => unreachable!(),
    }
}

/// The desktop is in the middle of publishing a seek.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Contested;
#[derive(Default)]
struct Control {
    notices: Notices,
    position: AtomicU64,
    peak: AtomicU64,
    command: AtomicU64,
    seek_generation: AtomicU64,
    seek_target: AtomicU64,
    seek_applied: AtomicU64,
    retire: AtomicBool,
    failed: AtomicBool,
    done: AtomicBool,
    heartbeat: AtomicU64,
}
impl Control {
    // The desktop is the sole producer. Odd generations mean an update is
    // in flight. The callback defers a contested read instead of spinning.
    fn seek(&self, frame: u64) {
        self.seek_generation.fetch_add(1, SeqCst);
        self.seek_target.store(frame.min(STOP - 2), SeqCst);
        self.seek_generation.fetch_add(1, SeqCst);
    }
    fn requested_seek(&self) -> Option<(u64, u64)> {
        self.pending_seek().ok().flatten()
    }
    /// The seek not applied yet, or an error while one is being written.
    fn pending_seek(&self) -> std::result::Result<Option<(u64, u64)>, Contested> {
        let generation = self.seek_generation.load(SeqCst);
        if generation == self.seek_applied.load(SeqCst) {
            return Ok(None);
        }
        let target = self.seek_target.load(SeqCst);
        if generation % 2 == 1 || generation != self.seek_generation.load(SeqCst) {
            return Err(Contested);
        }
        Ok(Some((generation, target)))
    }
    /// The next command, and the seek to apply right after it. The two never
    /// come back in an order the desktop did not ask for.
    fn take(&self) -> (u64, Option<(u64, u64)>) {
        self.collect(|_| ())
    }
    /// `between` lets tests act as the desktop after each of the two reads.
    fn collect(&self, mut between: impl FnMut(u8)) -> (u64, Option<(u64, u64)>) {
        // One command per callback. The terminal queues its seeks in this slot,
        // so a second one could replace a Pause that was never applied.
        let command = self.command.swap(0, SeqCst);
        between(0);
        // Read after the command, so every seek made before Play is seen.
        let seek = self.pending_seek();
        between(1);
        if seek == Ok(None) {
            return (command, None);
        }
        // A command waiting now may be older than the seek, so both wait. Only
        // the desktop gets here, and its newer command replaces a held Play.
        let newer = self.command.load(SeqCst) != 0;
        match seek {
            Ok(seek) if !newer => (command, seek),
            _ if command == PLAY => {
                // Playing on would start at a place the desktop already left.
                let _ = self.command.compare_exchange(0, PLAY, SeqCst, SeqCst);
                (0, None)
            }
            _ => (command, None),
        }
    }
    fn cursor(&self) -> u64 {
        self.requested_seek()
            .map_or_else(|| self.position.load(Relaxed), |(_, frame)| frame)
    }
    fn publish_position(&self, frame: u64, applied: Option<u64>) {
        self.position.store(frame, Relaxed);
        if let Some(generation) = applied {
            self.seek_applied.store(generation, SeqCst);
        }
    }
}
const PLAY: u64 = u64::MAX;
const PAUSE: u64 = PLAY - 1;
const STOP: u64 = PLAY - 2;
struct Playback {
    _stream: cpal::Stream,
    ctrl: Arc<Control>,
    mixer: Mixer,
    inserts: brotools_engine::plugins::Controls,
}
// A natural end pauses the renderer, while play intent survives until
// the device drains. A seek can arrive during the transition itself.
fn transport_command(p: &mut Player, playing: &mut bool, cmd: u64) {
    match cmd {
        PLAY => {
            *playing = true;
            p.play()
        }
        PAUSE => {
            *playing = false;
            p.pause()
        }
        STOP => {
            *playing = false;
            p.stop()
        }
        0 => {}
        n => {
            p.seek(n - 1);
            if *playing {
                p.play()
            }
        }
    }
}
fn stream<T: SizedSample + FromSample<f32>>(
    mut p: Player,
    device: cpal::Device,
    config: cpal::StreamConfig,
    first: usize,
) -> Result<Playback> {
    let channels = usize::from(config.channels);
    p.enable_monitoring();
    let mixer = p.mixer();
    let inserts = p.controls();
    let ctrl = Arc::new(Control::default());
    ctrl.position.store(p.position(), Relaxed);
    let rt = ctrl.clone();
    let errors = ctrl.clone();
    p.play();
    let mut scratch = [[0.; 2]; 1024];
    let mut drain_until = None;
    let mut transition = monitor::Transition::default();
    let mut retiring = false;
    let mut playing = true;
    let stream = device.build_output_stream(
        config,
        move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
            rt.heartbeat.fetch_add(1, Relaxed);
            let mut applied = None;
            let commands = if !retiring && rt.retire.load(Relaxed) {
                retiring = true;
                [STOP, 0]
            } else if retiring || rt.done.load(Relaxed) {
                [0; 2]
            } else {
                let (command, seek) = rt.take();
                applied = seek.map(|s| s.0);
                [command, seek.map_or(0, |s| s.1 + 1)]
            };
            if commands != [0; 2] {
                transition.restart(p.sample_rate());
                drain_until = None;
            }
            for command in commands {
                transport_command(&mut p, &mut playing, command);
            }
            let time = info.timestamp();
            if drain_until.is_some_and(|end| time.callback >= end) {
                rt.done.store(true, Relaxed)
            }
            let mut peak = 0f32;
            for chunk in out.chunks_mut(scratch.len() * channels) {
                let frames = &mut scratch[..chunk.len() / channels];
                p.render(frames);
                transition.apply(frames);
                peak = peak.max(audio_io::place(chunk, channels, first, frames));
            }
            rt.publish_position(p.position(), applied);
            rt.peak.fetch_max(u64::from(peak.to_bits()), Relaxed);
            if (retiring || (playing && p.finished()))
                && transition.finished()
                && drain_until.is_none()
            {
                drain_until = time.playback.checked_add(Duration::from_secs_f64(
                    out.len() as f64 / (channels as f64 * p.sample_rate() as f64),
                ));
            }
        },
        move |error| {
            if !errors
                .notices
                .recoverable(error.kind(), errors.position.load(Relaxed))
            {
                errors.failed.store(true, Relaxed);
            }
        },
        None,
    )?;
    stream.play()?;
    Ok(Playback {
        _stream: stream,
        ctrl,
        mixer,
        inserts,
    })
}
fn play(player: Player, id: Option<&String>) -> Result<()> {
    let playback = output(player, id.map(String::as_str), None, None)?;
    let ctrl = &playback.ctrl;
    println!("Commands are pause, play, seek FRAME, stop (rewind), quit");
    let input = ctrl.clone();
    thread::spawn(move || {
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            let cmd = match line.trim() {
                "pause" => PAUSE,
                "play" => PLAY,
                "stop" => STOP,
                "quit" => {
                    input.done.store(true, Relaxed);
                    break;
                }
                s => match s
                    .strip_prefix("seek ")
                    .and_then(|n| n.parse::<u64>().ok())
                    .filter(|n| *n < STOP - 1)
                {
                    Some(n) => n + 1,
                    None => {
                        eprintln!("invalid command");
                        continue;
                    }
                },
            };
            while input
                .command
                .compare_exchange(0, cmd, Relaxed, Relaxed)
                .is_err()
            {
                thread::sleep(Duration::from_millis(5))
            }
        }
    });
    let mut last = Instant::now();
    let mut previous = String::new();
    while !ctrl.done.load(Relaxed) {
        let summary = ctrl.notices.summary();
        if summary != previous {
            eprintln!("{summary}");
            previous = summary;
        }
        if ctrl.failed.load(Relaxed) {
            return Err("output stream error".into());
        }
        if ctrl.heartbeat.swap(0, Relaxed) > 0 {
            last = Instant::now()
        }
        if last.elapsed() > Duration::from_secs(5) {
            return Err("output stalled".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_seek_survives_pause_and_late_acknowledgement() {
        let c = Control::default();
        c.publish_position(1000, None);
        c.seek(40000);
        assert_eq!(c.cursor(), 40000);
        let (first, _) = c.requested_seek().unwrap();
        c.seek(9000);
        c.publish_position(40128, Some(first));
        assert_eq!(c.cursor(), 9000);
        let (second, _) = c.requested_seek().unwrap();
        c.publish_position(9128, Some(second));
        assert_eq!(c.cursor(), 9128);
        c.done.store(true, Relaxed);
        c.seek(1);
        assert_eq!(c.cursor(), 1);
    }
    #[test]
    fn pause_and_seek_apply_before_the_next_sample() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = Session {
            grouping: Default::default(),
            sample_rate: 48000,
            version: 1,
            tracks: vec![],
            locations: vec![],
            minimum_frames: Some(512),
        };
        let mut p = doc.prepare(&dir.path().join("test.brotools"))?;
        let mut playing = true;
        p.play();
        let control = Control::default();
        control.command.store(PAUSE, SeqCst);
        control.seek(100);
        let (command, seek) = control.take();
        assert_eq!((command, seek.map(|s| s.1)), (PAUSE, Some(100)));
        transport_command(&mut p, &mut playing, command);
        transport_command(&mut p, &mut playing, 101);
        p.render(&mut [[0.; 2]; 64]);
        assert_eq!(p.position(), 100);
        assert_eq!(control.take().0, 0);
        // Another seek completes after Play was taken. Play starts there.
        control.seek(200);
        control.command.store(PLAY, SeqCst);
        let (command, seek) = control.collect(|step| {
            if step == 0 {
                control.seek(300);
            }
        });
        assert_eq!((command, seek.map(|s| s.1)), (PLAY, Some(300)));
        // A seek and Play land after the command slot was read as empty.
        let control = Control::default();
        control.seek(200);
        let first = control.collect(|step| {
            if step == 0 {
                control.seek(300);
                control.command.store(PLAY, SeqCst);
            }
        });
        assert_eq!(first, (0, None));
        let (command, seek) = control.take();
        assert_eq!((command, seek.map(|s| s.1)), (PLAY, Some(300)));
        // Pause and a seek land after a command was taken. The seek waits for
        // Pause, and a Play that Pause replaced never sounds.
        for before in [0, PLAY] {
            let control = Control::default();
            control.command.store(before, SeqCst);
            let first = control.collect(|step| {
                if step == 0 {
                    control.command.store(PAUSE, SeqCst);
                    control.seek(50);
                }
            });
            assert_eq!(first, (0, None));
            let (command, seek) = control.take();
            assert_eq!((command, seek.map(|s| s.1)), (PAUSE, Some(50)));
        }
        // The terminal posts `pause` then `seek 100` through the slot alone.
        let control = Control::default();
        control.command.store(PAUSE, SeqCst);
        let first = control.collect(|step| {
            if step == 0 {
                control.command.store(101, SeqCst);
            }
        });
        p.play();
        playing = true;
        transport_command(&mut p, &mut playing, first.0);
        transport_command(&mut p, &mut playing, control.take().0);
        p.render(&mut [[0.; 2]; 64]);
        assert_eq!((first, p.position()), ((PAUSE, None), 100));
        // A third seek starts while Play waits. Hold Play, but never Pause.
        let control = Control::default();
        control.seek(200);
        control.command.store(PLAY, SeqCst);
        let held = control.collect(|step| {
            if step == 0 {
                control.seek_generation.fetch_add(1, SeqCst);
            }
        });
        assert_eq!(held, (0, None));
        assert_eq!(control.command.load(SeqCst), PLAY);
        control.command.store(PAUSE, SeqCst);
        assert_eq!(control.take(), (PAUSE, None));
        p.play();
        playing = true;
        transport_command(&mut p, &mut playing, PAUSE);
        let before = p.position();
        p.render(&mut [[0.; 2]; 64]);
        assert_eq!(p.position(), before);
        control.command.store(PLAY, SeqCst);
        control.seek_generation.fetch_add(1, SeqCst);
        assert_eq!(control.take().0, PLAY);
        Ok(())
    }
    #[test]
    fn seek_after_last_sample_resumes_until_explicit_pause() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = Session {
            grouping: Default::default(),
            sample_rate: 48000,
            version: 1,
            tracks: vec![],
            locations: vec![],
            minimum_frames: Some(512),
        };
        let mut p = doc.prepare(&dir.path().join("test.brotools"))?;
        let mut playing = true;
        p.play();
        let mut block = [[0.; 2]; 64];
        transport_command(&mut p, &mut playing, 512);
        p.render(&mut block);
        assert_eq!(p.position(), 512);
        transport_command(&mut p, &mut playing, 1);
        p.render(&mut block);
        assert_eq!(p.position(), 64);
        for cmd in [PAUSE, STOP] {
            transport_command(&mut p, &mut playing, cmd);
            transport_command(&mut p, &mut playing, 4);
            p.render(&mut block);
            assert_eq!(p.position(), 3);
            transport_command(&mut p, &mut playing, PLAY);
            p.render(&mut block);
            assert_eq!(p.position(), 67);
        }
        Ok(())
    }
}
