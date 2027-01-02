mod audio_io;
mod desktop;
mod gear;
mod listen;
mod ltc;
mod monitor;
mod movie;
mod multitrack;
mod notices;
mod overdub;
mod record;
mod retime;
mod stage;
mod thru;
use brotools_engine::{Mixer, Player, Result, Session};
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use notices::Notices;
use stage::{Out, Playback};
use std::{
    io::BufRead,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Acquire, Relaxed, Release, SeqCst},
        },
    },
    thread,
    time::{Duration, Instant},
};

const USAGE: &str = concat!(
    "studio [SESSION] | devices | script FILE | send JSON... | ",
    "inspect-wav WAV... | inspect-ptx SESSION.ptx | import-midi PROJECT SONG.mid RATE | export-midi PROJECT OUT.mid | import PROJECT WAV... | spot-bwf PROJECT WAV... | check PROJECT | ",
    "downmix PLAN.json OUT.wav | ",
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
        [command, lines @ ..] if command == "send" && !lines.is_empty() => {
            desktop::send_script(lines.iter().cloned().map(Ok))
        }
        [command, file] if command == "script" => {
            let from: Box<dyn BufRead> = match file.as_str() {
                "-" => Box::new(std::io::stdin().lock()),
                file => Box::new(std::io::BufReader::new(std::fs::File::open(file)?)),
            };
            desktop::send_script(from.lines().map(|line| Ok(line?)))
        }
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
        [cmd, plan, dest] if cmd == "downmix" => {
            let source = Path::new(plan);
            let recipe: brotools_engine::plugins::downmix::Plan =
                serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(source)?))?;
            let peaks = recipe.render(
                source
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
                Path::new(dest),
                &brotools_engine::Watch::default(),
            )?;
            serde_json::to_writer_pretty(std::io::stdout().lock(), &peaks)?;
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
                &mut desktop::pool(),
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
            let doc = Session::load(path)?;
            let player = match command.as_str() {
                "render" | "waveform" => doc.printer(path, &mut desktop::pool())?,
                _ => doc.prepare(path)?,
            };
            match (command.as_str(), rest) {
                ("render", [out, start, end]) => {
                    player.bounce_range(Path::new(out), start.parse()?..end.parse()?)
                }
                ("render", [out]) => player.bounce(Path::new(out)),
                ("waveform", [out]) => player.waveform(Path::new(out)),
                ("check", []) => {
                    println!("{} frames at {} Hz", player.end(), player.sample_rate());
                    match doc.check_loose(path) {
                        bad if bad.is_empty() => Ok(()),
                        bad => Err(format!("Clip List: {}", bad.join(", ")).into()),
                    }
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
    for dev in audio_io::enumerate()?.endpoints {
        if let Err(e) = writeln!(out, "{}  {}", dev.id, dev.name) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(e.into());
        }
    }
    let host = cpal::default_host();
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

#[cfg(test)]
thread_local! {
    /// Runs once the callbacks have the player of the next take.
    static TAKEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Runs right after the next seek.
    static SOUGHT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Runs once a frame of the window has the cursor.
    static LOOKED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}
/// The desktop is in the middle of publishing a seek.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Contested;
#[derive(Default)]
struct Control {
    notices: Notices,
    position: AtomicU64,
    command: AtomicU64,
    seek_generation: AtomicU64,
    seek_target: AtomicU64,
    seek_applied: AtomicU64,
    retire: AtomicBool,
    /// One more than the frame it was told to retire at, once it has seen that.
    left: AtomicU64,
    /// Ends this one, those it follows and those that follow it.
    halt: Arc<AtomicBool>,
    done: AtomicBool,
    heartbeat: AtomicU64,
    /// Frames of the count-off that are left.
    waits: AtomicU64,
    /// How often the callback has told where it is.
    moment: AtomicU64,
    /// What it told last and the time before, each as in `Moment`.
    moments: [[AtomicU64; 3]; 2],
    /// The number of the last curves that its player took.
    turned: AtomicU64,
    /// What it goes on from, and whether it has done so.
    prior: Option<std::sync::Weak<Self>>,
    begun: AtomicBool,
    /// When its last block began, by `nanos`, the frame that is heard this much later, and
    /// how often the loop had come round by then. Then the rest of `Beat`.
    beat: [AtomicU64; 10],
    /// The number of the start or the seek that it plays from, which those that go on from
    /// it keep.
    run: AtomicU64,
    /// How often that was written, twice each time, so that nobody takes half of it.
    beats: AtomicU64,
    /// The turns that it goes on counting from.
    inherited: AtomicU64,
    /// Reads what its player needs from a frame on.
    seeker: Option<Box<dyn Fn(u64) + Send + Sync>>,
}
/// Where a stream is, and how it got there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Moment {
    /// Its first frame since the last command.
    began: u64,
    at: u64,
    /// How often the loop came round in between.
    turns: u64,
}
/// Since the first time that anybody asked, which is ahead of any callback, as every
/// stream begins with that. Never zero.
fn nanos(at: Instant) -> u64 {
    static FIRST: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let first = FIRST.get_or_init(Instant::now);
    at.saturating_duration_since(*first).as_nanos() as u64 + 1
}
/// What the callback told of its last block.
#[derive(Clone, Copy, Debug)]
struct Beat {
    frame: i64,
    /// How often the loop had come round by then.
    turns: u64,
    /// The first frame since the last command, and the number of that.
    began: u64,
    run: u64,
    /// The loop, empty if there is none, and where all of it ends.
    round: [u64; 2],
    end: u64,
    /// The end was reached, and nothing else has stopped it.
    over: bool,
}
impl Control {
    fn beats(&self, own: [u64; 10]) {
        let count = self.beats.load(Relaxed);
        self.beats.store(count + 1, Relaxed);
        std::sync::atomic::fence(Release);
        for (to, own) in self.beat.iter().zip(own) {
            to.store(own, Relaxed);
        }
        self.beats.store(count + 2, Release);
    }
    /// The frame that is heard at this moment, below zero ahead of the first. None before
    /// the first block, in a pause and behind the end.
    fn heard_at(&self, at: Instant, rate: u32) -> Option<f64> {
        self.heard_in(at, rate).map(|h| h.0)
    }
    /// The same as if there was no loop, with the rounds of it that were over as the block
    /// began.
    fn heard_in(&self, at: Instant, rate: u32) -> Option<(f64, u64)> {
        let (beat, since) = self.beat(at, rate)?;
        let since = since?;
        Some((beat.frame as f64 + since, beat.turns))
    }
    /// The last block, and how many frames are heard by now since it began. That is none in
    /// a pause and behind the end.
    fn beat(&self, at: Instant, rate: u32) -> Option<(Beat, Option<f64>)> {
        let own = (0..100).find_map(|_| {
            let count = self.beats.load(Acquire);
            let own = self.beat.each_ref().map(|n| n.load(Relaxed));
            std::sync::atomic::fence(Acquire);
            let whole = count.is_multiple_of(2) && self.beats.load(Relaxed) == count;
            whole.then_some(own)
        })?;
        let [began, frame, late, turns, from, run, start, stop, end, over] = own;
        let since = nanos(at) as f64 - began as f64 - late as f64;
        let beat = Beat {
            frame: frame as i64,
            turns,
            began: from,
            run,
            round: [start, stop],
            end,
            over: over > 0,
        };
        Some((beat, (began > 0).then(|| since / 1e9 * f64::from(rate))))
    }
    /// The same for who follows it from one player to the next. None once it was ended.
    fn beat_on(&self, at: Instant, rate: u32) -> Option<(Beat, Option<f64>)> {
        if self.retire.load(Relaxed) || self.halt.load(Relaxed) {
            return None;
        }
        // Until its first block the one before it is heard.
        if self.beats.load(Acquire) == 0
            && let Some(prior) = self.prior.as_ref().and_then(std::sync::Weak::upgrade)
        {
            return prior.beat(at, rate);
        }
        self.beat(at, rate)
    }
    /// Has everything there that sounds after a jump to this frame. Call it ahead of
    /// that, and never in the callback.
    fn prepare(&self, frame: u64) {
        if let Some(seeker) = &self.seeker {
            seeker(frame);
        }
    }
    /// None while a seek is on its way. Until it goes on from another one, that
    /// of the other.
    fn moment(&self) -> Option<Moment> {
        self.moment_with(&mut |_| ())
    }
    /// The same, with all that `read` finds on this side of the mixer by then. It
    /// may have to read more than once.
    fn moment_with(&self, read: &mut dyn FnMut(usize)) -> Option<Moment> {
        if self.requested_seek().is_some() {
            // It begins there, and not where the other one is.
            return None;
        }
        if let Some(prior) = &self.prior
            && !self.begun.load(Acquire)
        {
            // This one may begin right now, so nothing of it belongs to that.
            return prior.upgrade()?.moment();
        }
        self.told_with(read)
            .filter(|_| self.requested_seek().is_none())
    }
    /// What the callback has told of this very one, wherever it goes next.
    fn told_with(&self, read: &mut dyn FnMut(usize)) -> Option<Moment> {
        // Only a callback that ends meanwhile could have changed any of this.
        (0..1_000).find_map(|_| {
            let count = self.moment.load(Acquire);
            let side = (count % 2) as usize;
            let now = self.moments[side].each_ref().map(|n| n.load(Relaxed));
            read(side);
            std::sync::atomic::fence(Acquire);
            let whole = self.moment.load(Relaxed) == count;
            let [began, at, turns] = now;
            whole.then_some(Moment { began, at, turns })
        })
    }
    /// The callback's end. `tell` leaves in the mixer what belongs to it, on the
    /// side it is given. Until all is there, the other side tells of the block
    /// before, even if the system holds up the callback right here.
    fn publish(&self, now: Moment, applied: Option<u64>, tell: impl FnOnce(usize)) {
        let count = self.moment.load(Relaxed).wrapping_add(1);
        let side = (count % 2) as usize;
        // Whoever sees any of this knows that the last one was told.
        std::sync::atomic::fence(Release);
        let all = [now.began, now.at, now.turns];
        for (to, from) in self.moments[side].iter().zip(all) {
            to.store(from, Relaxed);
        }
        tell(side);
        self.moment.store(count, Release);
        // A seek is on its way until that tells of it.
        self.publish_position(now.at, applied);
    }
    /// Ends the playback, whichever of its players is heard by now.
    fn end(&self) {
        self.retire.store(true, Relaxed);
        self.halt.store(true, Relaxed);
    }
    // The desktop is the sole producer. Odd generations mean an update is
    // in flight. The callback defers a contested read instead of spinning.
    fn seek(&self, frame: u64) {
        self.seek_generation.fetch_add(1, SeqCst);
        self.seek_target.store(frame.min(STOP - 2), SeqCst);
        self.seek_generation.fetch_add(1, SeqCst);
        #[cfg(test)]
        if let Some(meddle) = SOUGHT.take() {
            meddle();
        }
    }
    // A request can arrive after Stage relays commands but before entry.
    // An unacknowledged or contested seek must leave Trim on its own phase.
    fn can_pass_trim(&self) -> bool {
        !self.halt.load(Relaxed)
            && self.command.load(SeqCst) == 0
            && self.pending_seek() == Ok(None)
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
    #[cfg(test)]
    fn take(&self) -> (u64, Option<(u64, u64)>) {
        self.collect(|_| ())
    }
    #[cfg(test)]
    fn collect(&self, between: impl FnMut(u8)) -> (u64, Option<(u64, u64)>) {
        self.collect_if(between, || true)
    }
    /// `between` lets tests act as the desktop after each of the two reads.
    /// Unless all is `settled` after both, they wait for the next block, as
    /// they belong to faders that this one has not read.
    fn collect_if(
        &self,
        mut between: impl FnMut(u8),
        settled: impl Fn() -> bool,
    ) -> (u64, Option<(u64, u64)>) {
        // One command per callback. The terminal queues its seeks in this slot,
        // so a second one could replace a Pause that was never applied.
        let command = self.command.swap(0, SeqCst);
        between(0);
        // Read after the command, so every seek made before Play is seen.
        let seek = self.pending_seek();
        between(1);
        if !settled() {
            if command != 0 {
                // A newer one replaces it.
                let _ = self.command.compare_exchange(0, command, SeqCst, SeqCst);
            }
            return (0, None);
        }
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
    /// How far it has played, or is to go on from. Between two blocks this is
    /// exact, for a player that takes its place.
    fn reached(&self) -> u64 {
        let played = || match self.left.load(Relaxed) {
            0 => self.position.load(Relaxed),
            left => left - 1,
        };
        self.requested_seek().map_or_else(played, |s| s.1)
    }
    /// Where it was asked to end, once the callback has heard of that.
    fn stopped(&self) -> Option<u64> {
        (self.left.load(Relaxed) > 0).then(|| self.reached())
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
/// How much of the time that the audio lasts is spent on it. Callbacks can be
/// as short as one frame, where any interruption would look like an overload,
/// so they are taken together until they last long enough.
#[derive(Default)]
struct Gauge {
    spent: Duration,
    samples: u64,
}
impl Gauge {
    const SPAN: u64 = 100;
    /// Thousandths, each time a hundredth of a second is complete. A stream
    /// has `second` samples in a second.
    fn add(&mut self, spent: Duration, samples: usize, second: u64) -> Option<u64> {
        self.spent = self.spent.saturating_add(spent);
        self.samples = self.samples.saturating_add(samples as u64);
        if self.samples.saturating_mul(Self::SPAN) < second {
            return None;
        }
        let done = std::mem::take(self);
        let spent = done.spent.as_micros().saturating_mul(second.into());
        let load = spent / u128::from(done.samples).saturating_mul(1000).max(1);
        Some(u64::try_from(load).unwrap_or(u64::MAX))
    }
}
#[test]
fn callbacks_are_measured_against_the_time_they_have() {
    let mut gauge = Gauge::default();
    let ms = Duration::from_millis;
    // 480 stereo frames at 48 kHz last 10 ms.
    assert_eq!(gauge.add(ms(5), 960, 96_000), Some(500));
    assert_eq!(gauge.add(ms(20), 960, 96_000), Some(2000));
    // Rates that are no whole thousands count in full.
    let spent = Duration::from_micros(9010);
    assert_eq!(gauge.add(spent, 882, 88_200), Some(901));
    // One slow frame among many quick ones is no overload.
    let mut heard = vec![];
    for n in 0..480 {
        let spent = Duration::from_micros(if n == 7 { 1000 } else { 2 });
        heard.extend(gauge.add(spent, 2, 96_000));
    }
    assert_eq!(heard, [195]);
    assert!(gauge.add(Duration::MAX, 0, 0).is_some());
}
/// The clicks of a count-off. They ring on into what follows, and go along to
/// each player that goes on with the count-off.
struct Clicks {
    player: Player,
    /// Frames until it starts, so that plug-ins delay it no less than the rest.
    late: u64,
    /// Stopped, and never heard again but for a fade.
    over: bool,
    fade: monitor::Transition,
    beside: monitor::Beside,
    /// Where its outputs begin in the last chunk.
    from: usize,
    spare: [[f32; 2]; overdub::CHUNK],
}
impl Clicks {
    fn new(mut player: Player, late: u64) -> Self {
        let beside = monitor::Beside::new(&mut player, overdub::CHUNK);
        player.play();
        Self {
            player,
            beside,
            from: 0,
            late,
            over: false,
            fade: monitor::Transition::default(),
            spare: [[0.; 2]; overdub::CHUNK],
        }
    }
    /// What was heard last fades, and nothing else begins meanwhile.
    fn stop(&mut self) {
        if !self.over {
            self.over = true;
            self.fade.restart(self.player.sample_rate());
            self.beside.restart(self.player.sample_rate());
        }
    }
    fn add(&mut self, frames: &mut [[f32; 2]]) {
        self.from = 0;
        if self.over && self.fade.finished() {
            self.player.rest_outputs(0);
            return;
        }
        let own = &mut self.spare[..frames.len()];
        own.fill([0.; 2]);
        self.player.rest_outputs(own.len());
        if !self.over {
            let from = self.late.min(own.len() as u64) as usize;
            self.late -= from as u64;
            self.from = from;
            self.player.render(&mut own[from..]);
            self.over = self.player.finished();
        }
        self.fade.apply(own);
        self.beside.apply(&mut self.player);
        for (x, own) in frames.iter_mut().flatten().zip(own.iter().flatten()) {
            *x += own;
        }
    }
}
/// One player on the output stage.
struct Renderer {
    player: Player,
    ctrl: Arc<Control>,
    /// Ties a take to what is heard.
    clock: Option<Arc<overdub::Clock>>,
    /// It goes on from where this one is when it starts.
    follows: Option<Arc<Control>>,
    /// A running insert edit can hand over while both timelines advance.
    edit: bool,
    blend: Option<monitor::Blend>,
    /// While the old player leads the transport, the replacement may run
    /// muted until the first aligned sample emerges from its delay lines.
    priming: bool,
    warm: Option<usize>,
    forwarded: Option<[u64; 2]>,
    drain_until: Option<cpal::StreamInstant>,
    transition: monitor::Transition,
    beside: monitor::Beside,
    retiring: bool,
    /// Its frames are not those of the session.
    aside: bool,
    preview_out: Option<audio_io::Pick>,
    /// See `stage::Stage::coded`.
    coded: u64,
    playing: bool,
    applied: Option<u64>,
    /// Live inputs sound through its buses in this block.
    carries: bool,
    /// They did in the last one.
    fed: bool,
    /// How much of them its output holds, now and when it last changed over.
    share: [f32; 2],
    /// When its take lets the inputs in, if not all the time.
    cue: Option<stage::Cue>,
    /// When its first frame is to be heard, if that matters.
    due: Option<Instant>,
    /// Frames of a count-off before the player starts.
    wait: u64,
    /// Where the pass began, and what its player counted then.
    began: (u64, u64),
    /// The same for the current block.
    start: (u64, u64),
    clicks: Option<Box<Clicks>>,
}
/// A number that no other start or seek has.
fn next_run() -> u64 {
    static RUNS: AtomicU64 = AtomicU64::new(1);
    RUNS.fetch_add(1, Relaxed)
}
impl Renderer {
    fn new(mut player: Player, ctrl: Arc<Control>, clock: Option<Arc<overdub::Clock>>) -> Self {
        player.enable_monitoring();
        let beside = monitor::Beside::new(&mut player, overdub::CHUNK);
        player.play();
        let began = (player.position(), player.turns());
        ctrl.run.store(next_run(), Relaxed);
        ctrl.publish(
            Moment {
                began: began.0,
                at: began.0,
                turns: 0,
            },
            None,
            |_| (),
        );
        Self {
            player,
            ctrl,
            clock,
            follows: None,
            edit: false,
            blend: None,
            priming: false,
            warm: None,
            forwarded: None,
            drain_until: None,
            transition: monitor::Transition::default(),
            beside,
            retiring: false,
            aside: false,
            preview_out: None,
            coded: 0,
            playing: true,
            applied: None,
            carries: false,
            fed: false,
            share: [0.; 2],
            cue: None,
            due: None,
            wait: 0,
            began,
            start: began,
            clicks: None,
        }
    }
    fn count(&mut self, count: stage::Count) {
        self.wait = count.frames;
        self.due = count.due;
        self.clicks = count.player.map(|player| {
            let late = self.player.latency().saturating_sub(player.latency());
            Box::new(Clicks::new(player, late as u64 + count.silence))
        });
    }
    /// All that reads faders for it.
    fn players(&mut self) -> impl Iterator<Item = &mut Player> {
        let clicks = self.clicks.iter_mut().map(|c| &mut c.player);
        std::iter::once(&mut self.player).chain(clicks)
    }
    /// The next input sample at the same audible time, counting complete
    /// turns before mapping back into the loop. Do not synthesize pre-roll
    /// from audio before the current play or seek.
    fn aligned(&self, old: &Self) -> Option<Moment> {
        let mut point = old.now();
        let shift = self.player.latency() as i128 - old.player.latency() as i128;
        let mut at = i128::from(point.at) + shift;
        if let Some(range) = old.player.repeats() {
            let width = i128::from(range.end - range.start);
            at = at.checked_add(width.checked_mul(point.turns.into())?)?;
            if at < i128::from(point.began) {
                return None;
            }
            point.turns = 0;
            if at >= i128::from(range.end) {
                let inside = at - i128::from(range.start);
                point.turns = u64::try_from(inside / width).ok()?;
                at = i128::from(range.start) + inside % width;
            }
        } else if at < i128::from(point.began) || at >= i128::from(self.player.end()) {
            return None;
        }
        point.at = u64::try_from(at).ok()?;
        Some(point)
    }
    /// Begin once, then render only as much as the active player does. A
    /// seek invalidates the saved position, a pause preserves the count.
    fn prime(&mut self, old: &Self) -> bool {
        if !old.playing
            || old.retiring
            || old.wait != 0
            || (self.warm.is_none() && !old.transition.finished())
            || !self.player.ready()
            || old.player.finished()
        {
            return false;
        }
        if self.warm.is_none() {
            let Some(point) = self.aligned(old) else {
                return false;
            };
            self.player.go_on(point.at);
            self.player.play();
            self.began = (point.began, self.player.turns().wrapping_sub(point.turns));
            self.warm = Some(self.player.latency());
        }
        true
    }
    fn inherit_trim(&mut self, old: &Self) -> bool {
        if old.player.latency() == self.player.latency()
            && old.player.position() == self.player.position()
            && old.ctrl.can_pass_trim()
            && self.ctrl.can_pass_trim()
        {
            self.player.resume_trim_handoff(&old.player);
            true
        } else {
            false
        }
    }
    /// The first Trim sample to reach the master at entry is processed
    /// one pad length earlier. Split at most once during warm-up so the
    /// incoming processor already has the old read tick and gain then.
    fn warm_span(&mut self, old: &Self, left: usize) -> usize {
        let pad = self.player.trim_handoff_pad();
        if left > pad {
            return left - pad;
        }
        if left == pad && pad > 0 && !self.inherit_trim(old) {
            // Pause or Play can arrive after relay. Normally those
            // preserve warm-up, but this pad would miss its first tick.
            // Keep the old player running and prime afresh once settled.
            self.warm = None;
        }
        left
    }
    fn warm_up(&mut self, spare: &mut [[f32; 2]], live: &[&brotools_engine::Feed]) {
        let Some(left) = &mut self.warm else { return };
        let _ = self.player.render_keys(spare.len());
        self.player.render_with(spare, live);
        *left = left.saturating_sub(spare.len());
    }
    fn enter(&mut self, old: &Self) {
        self.priming = false;
        // A pause followed by Play starts a new transport run, even though
        // the two audio histories continued without a seek.
        if let Some(point) = self.aligned(old) {
            self.began = (point.began, self.player.turns().wrapping_sub(point.turns));
        }
        self.ctrl.run.store(old.ctrl.run.load(Relaxed), Relaxed);
        let at = self.now();
        self.ctrl.inherited.store(at.turns, Relaxed);
        self.player.tell_again();
        self.ctrl.publish(at, self.applied.take(), |_| ());
        self.ctrl.begun.store(true, Release);
        self.ctrl.waits.store(0, Relaxed);
    }
    /// Goes on with the count-off of the last one, or with what rings of it.
    fn take_over(&mut self, old: &mut Self) {
        let goes_on = |last: &Arc<Control>| Arc::ptr_eq(last, &old.ctrl);
        if self.follows.as_ref().is_some_and(goes_on) {
            std::mem::swap(&mut self.clicks, &mut old.clicks);
            let warmed = self.warm.take() == Some(0);
            let aligned = warmed
                || (old.player.latency() == 0
                    && self.player.latency() == 0
                    && self.player.position() == old.player.position()
                    && self.ctrl.pending_seek() == Ok(None)
                    && self.ctrl.command.load(Relaxed) == 0);
            if self.edit
                && aligned
                && old.playing
                && !old.retiring
                && old.wait == 0
                && old.clock.is_none()
                && old.transition.finished()
                && !self.ctrl.halt.load(Relaxed)
            {
                if warmed && self.player.trim_handoff_pad() == 0 {
                    self.inherit_trim(old);
                }
                let [into, out] = monitor::Blend::pair(self.player.sample_rate());
                self.blend = Some(into);
                old.blend = Some(out);
                // The new player owns the transport now. The old one keeps
                // rendering the same timeline for exactly the outgoing ramp.
                old.retiring = true;
                old.ctrl.left.store(old.player.position() + 1, Relaxed);
            } else if self.edit {
                // The old renderer enters its ordinary stop ramp. Match it
                // with a fade from zero when transport commands supersede
                // the aligned handoff. No live input is fed to the old one.
                self.change();
            }
        }
    }
    /// Between two blocks, before its first one.
    fn catch_up(&mut self) {
        if let Some(old) = self.follows.clone() {
            // The pass goes on, unless a seek ends it.
            let pass = old.moment();
            self.player.go_on(old.reached());
            self.player.play();
            self.begins();
            self.ctrl.run.store(old.run.load(Relaxed), Relaxed);
            if let Some(pass) = pass {
                self.began = (pass.began, self.began.1.wrapping_sub(pass.turns));
                self.ctrl.inherited.store(pass.turns, Relaxed);
            }
            self.ctrl.publish(self.now(), None, |_| ());
            self.ctrl.begun.store(true, Release);
            self.wait = old.waits.load(Relaxed);
            self.ctrl.waits.store(self.wait, Relaxed);
        }
    }
    fn begins(&mut self) {
        self.ctrl.run.store(next_run(), Relaxed);
        self.began = (self.player.position(), self.player.turns());
        self.player.tell_again();
    }
    fn now(&self) -> Moment {
        Moment {
            began: self.began.0,
            at: self.player.position(),
            turns: self.player.turns().wrapping_sub(self.began.1),
        }
    }
    /// Asked to end, and silent by now.
    fn faded(&self) -> bool {
        self.retiring && self.transition.finished() && self.blend.is_none_or(|b| b.left == 0)
    }
    /// The device skipped or changed since the last block.
    fn trouble(&self, kind: cpal::ErrorKind, count: u64) {
        if kind == cpal::ErrorKind::Xrun
            && let Some(clock) = &self.clock
        {
            clock.missed_output();
        }
        let at = self.ctrl.position.load(Relaxed);
        self.ctrl.notices.add(kind, count, at);
    }
    #[cfg(test)]
    fn begin(&mut self, count: usize, time: cpal::OutputStreamTimestamp, now: Instant) {
        self.begin_if(count, time, now, || true, None);
    }
    /// Before the first sample of a block of `count` frames. Commands are only
    /// taken while all is `settled` since the faders were read.
    /// Returns whether it has used up the curves that wait for it.
    fn begin_if(
        &mut self,
        count: usize,
        time: cpal::OutputStreamTimestamp,
        now: Instant,
        settled: impl Fn() -> bool,
        turning: Option<&mut brotools_engine::Curves>,
    ) -> bool {
        let rt = &self.ctrl;
        rt.heartbeat.fetch_add(1, Relaxed);
        self.applied = None;
        let commands = if !self.retiring && (rt.retire.load(Relaxed) || rt.halt.load(Relaxed)) {
            self.retiring = true;
            // Stopping goes back to the start.
            rt.left.store(self.player.position() + 1, Relaxed);
            [STOP, 0]
        } else if self.retiring || rt.done.load(Relaxed) {
            [0; 2]
        } else if let Some(commands) = self.forwarded.take() {
            commands
        } else {
            let (command, seek) = rt.collect_if(|_| (), settled);
            self.applied = seek.map(|s| s.0);
            [command, seek.map_or(0, |s| s.1 + 1)]
        };
        if let Some(clock) = &self.clock {
            // Playing on is the only command that leaves a take in place.
            if commands != [0; 2] && !(commands == [PLAY, 0] && self.playing) {
                clock.moved();
            }
            clock.playing(count, now, time.playback.duration_since(time.callback));
        }
        if commands != [0; 2] {
            // Whatever is asked for now takes the place of a start in time.
            self.due = None;
            self.change();
            self.drain_until = None;
        }
        let was = self.playing;
        // A seek is heard with all that was set by then.
        let moves = commands.iter().any(|c| !matches!(*c, 0 | PLAY | PAUSE));
        let turning = turning.filter(|_| moves);
        let cut = turning.is_some();
        if let Some(curves) = turning {
            self.player.cut_over(curves);
        }
        for command in commands {
            transport_command(&mut self.player, &mut self.playing, command);
        }
        // Playing on does not begin anything.
        if commands != [0; 2] && !(commands == [PLAY, 0] && was) {
            self.begins();
        }
        let late = time.playback.duration_since(time.callback);
        let rate = f64::from(self.player.sample_rate());
        let late = late + Duration::from_secs_f64(self.player.latency() as f64 / rate);
        if let Some(due) = self.due.take() {
            // Whatever the device needs to start, its first frame comes in time, or
            // those that are too late are left out.
            let heard = now + late;
            self.wait = (due.saturating_duration_since(heard).as_secs_f64() * rate).round() as u64;
            self.ctrl.waits.store(self.wait, Relaxed);
            let gone = (heard.saturating_duration_since(due).as_secs_f64() * rate).round() as u64;
            if let Some(clock) = &self.clock {
                // What a take has missed can still wait in its input.
                clock.wait(self.wait as i64 - gone as i64);
                if let Some(cue) = &mut self.cue {
                    cue.wait = self.wait;
                }
            }
            if gone > 0 {
                self.player
                    .seek(self.player.position().saturating_add(gone));
                self.player.play();
                self.begins();
            }
        }
        let frame = self.player.position() as i64 - self.wait as i64;
        // What rings on behind the end, or a pause, has no place of its own.
        let runs = self.playing && !self.retiring && self.player.position() < self.player.end();
        let began = if runs { nanos(now) } else { 0 };
        let now = self.now();
        let round = self.player.repeats().unwrap_or_default();
        let end = self.player.end();
        let over = self.playing && !self.retiring && self.player.position() >= end;
        self.ctrl.beats([
            began,
            frame as u64,
            late.as_nanos() as u64,
            now.turns,
            now.began,
            self.ctrl.run.load(Relaxed),
            round.start,
            round.end,
            end,
            over.into(),
        ]);
        self.start = (self.player.position(), self.player.turns());
        if self.wait > 0 && (self.retiring || !self.playing) {
            self.wait = 0;
            self.ctrl.waits.store(0, Relaxed);
        }
        if self.drain_until.is_some_and(|end| time.callback >= end) {
            // Whoever sees this also sees how far it got.
            self.ctrl.done.store(true, Release)
        }
        // Past the end the inputs go back to their own buses.
        let goes_on = self.playing && !self.retiring && !self.player.finished();
        let outgoing = self.blend.is_some_and(|b| b.outgoing);
        if self.fed && !goes_on && !outgoing {
            if commands == [0; 2] {
                self.change();
            }
            self.fed = false;
        }
        self.carries =
            (goes_on || outgoing && !self.faded()) && self.wait == 0 && self.takes_live();
        cut
    }
    /// Whether the buses of the live inputs are in it too. What is only tried has
    /// others, which know nothing of the inputs or of their key tracks.
    fn takes_live(&self) -> bool {
        !self.aside && self.player.takes_live()
    }
    /// At most this many frames before it changes from waiting to playing.
    fn run(&self) -> usize {
        match self.wait {
            0 => usize::MAX,
            wait => usize::try_from(wait).unwrap_or(usize::MAX),
        }
    }
    fn change(&mut self) {
        self.transition.restart(self.player.sample_rate());
        self.beside.restart(self.player.sample_rate());
        self.share[1] = self.share[0];
    }
    /// What the next `count` frames hold for the key inputs of live strips, and
    /// when those strips hear their inputs.
    fn beside(&mut self, count: usize) -> (Option<&brotools_engine::Feed>, Option<&stage::Cue>) {
        let keys = match self.carries {
            true => self.player.render_keys(count),
            false => None,
        };
        (keys, self.cue.as_ref())
    }
    /// Notes in `taken` how much of the live inputs each frame of the next chunk
    /// holds, so that their own buses can make up for the rest. Call it once ahead
    /// of `fill`.
    fn take(&mut self, taken: &mut [f32]) {
        if self.wait > 0 {
            return;
        }
        // Plug-ins may hold them back for a while after a seek.
        let level = self.player.live_level();
        for (n, taken) in taken.iter_mut().enumerate() {
            let level = if self.carries { level(n) } else { 0. };
            let old = self.transition.left(n);
            self.share[0] = self.share[1] * old + level * (1. - old);
            *taken += self.share[0] * self.blend.map_or(1., |b| b.gain(n));
        }
    }
    fn fill(&mut self, frames: &mut [[f32; 2]], live: &[&brotools_engine::Feed]) {
        if self.wait > 0 {
            let count = frames.len() as u64;
            frames.fill([0.; 2]);
            self.transition.apply(frames);
            self.player.rest_outputs(frames.len());
            self.beside.apply(&mut self.player);
            self.click(frames);
            if let Some(cue) = &mut self.cue {
                cue.gone += count;
            }
            self.wait = self.wait.saturating_sub(count);
            self.ctrl.waits.store(self.wait, Relaxed);
            // The next chunk is the first of the player.
            self.carries = self.wait == 0 && self.takes_live();
            return;
        }
        if self.blend.is_some_and(|b| b.outgoing && b.left == 0) {
            frames.fill([0.; 2]);
            self.player.rest_outputs(frames.len());
            return;
        }
        let live = if self.carries { live } else { &[] };
        self.fed |= !live.is_empty();
        let at = self.player.position();
        self.player.render_with(frames, live);
        let gaps = self.player.take_gaps();
        if gaps > 0 {
            self.ctrl.notices.lack(gaps, at);
        }
        if let Some(cue) = self.cue.as_mut().filter(|_| self.playing) {
            cue.gone += frames.len() as u64;
        }
        self.transition.apply(frames);
        self.beside.apply(&mut self.player);
        if let Some(blend) = &mut self.blend {
            blend.apply(frames);
            for side in self.player.placed_mut() {
                blend.apply(side);
            }
            blend.left = blend.left.saturating_sub(frames.len());
            if blend.left == 0 && !blend.outgoing {
                self.blend = None;
            }
        }
        self.click(frames);
    }
    /// What it plays into outputs beside the master, and from which frame on.
    fn placed(&self) -> impl Iterator<Item = ((u16, bool), usize, &[[f32; 2]])> {
        let clicks = self.clicks.iter();
        let clicks = clicks.flat_map(|c| c.player.placed().map(|(_, to, x)| (to, c.from, x)));
        let own = self.player.placed().map(|(_, to, x)| (to, 0, x));
        own.chain(clicks)
    }
    /// Whether live inputs that go to this output of the session can go through it.
    fn reaches(&self, output: usize) -> bool {
        self.player.placed().any(|(own, ..)| own == output)
    }
    /// They fade by themselves, as another player may go on with them.
    fn click(&mut self, frames: &mut [[f32; 2]]) {
        if let Some(clicks) = &mut self.clicks {
            if !self.playing || self.retiring {
                clicks.stop();
            }
            clicks.add(frames);
        }
    }
    /// After the last sample of the block.
    fn end(&mut self, count: usize, time: cpal::OutputStreamTimestamp) {
        let (now, player) = (self.now(), &mut self.player);
        if self.retiring {
            // It plays nothing any more. What it has told of its strips stays,
            // as the window may not have looked at that yet.
            self.ctrl.publish_position(now.at, self.applied);
        } else {
            let turns = self.start.1.wrapping_sub(self.began.1);
            // At the end, or in a pause, nobody hears where the faders are.
            let played = (player.position(), player.turns()) != self.start;
            let from = played.then_some((self.start.0, turns));
            let tell = |side| player.tell_taken(from, side);
            self.ctrl.publish(now, self.applied, tell);
        }
        // An overdub may run past the last clip, so only retiring ends it.
        let ended = self.clock.is_none() && self.playing && self.player.finished();
        if (self.retiring || ended && !self.fed)
            && self.transition.finished()
            && self.blend.is_none_or(|b| b.left == 0)
            && self.drain_until.is_none()
        {
            self.drain_until = time.playback.checked_add(Duration::from_secs_f64(
                count as f64 / f64::from(self.player.sample_rate()),
            ));
        }
    }
}
fn play(player: Player, id: Option<&String>) -> Result<()> {
    let reach = player
        .placed()
        .map(|(_, (first, stereo), _)| first.saturating_add(stereo.into()));
    let reach = reach.collect();
    let id = id.map(String::as_str);
    let mut out = Out::open(id, None, player.sample_rate(), None, None, &reach)?;
    let playback = out.play(player, None)?;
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
                "stop" => {
                    // It goes back to the start.
                    input.prepare(0);
                    STOP
                }
                "quit" => {
                    input.done.store(true, Relaxed);
                    break;
                }
                s => match s
                    .strip_prefix("seek ")
                    .and_then(|n| n.parse::<u64>().ok())
                    .filter(|n| *n < STOP - 1)
                {
                    Some(n) => {
                        input.prepare(n);
                        n + 1
                    }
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
        if playback.failed() {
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
    fn trim_transfer_checks_after_collection_and_late_acknowledgement() {
        let c = Control::default();
        assert!(c.can_pass_trim());
        let collected = c.collect(|step| {
            if step == 1 {
                c.seek(1025)
            }
        });
        assert_eq!(collected, (0, None));
        assert!(!c.can_pass_trim());
        let (first, _) = c.requested_seek().unwrap();
        c.seek(2563);
        c.publish_position(1281, Some(first));
        assert!(!c.can_pass_trim());
        let (last, _) = c.requested_seek().unwrap();
        c.publish_position(2819, Some(last));
        assert!(c.can_pass_trim());
        let collected = c.collect(|step| {
            if step == 1 {
                c.command.store(PAUSE, SeqCst)
            }
        });
        assert_eq!(collected, (0, None));
        assert!(!c.can_pass_trim());
        c.take();
        c.seek_generation.fetch_add(1, SeqCst);
        assert!(!c.can_pass_trim());
    }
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
    fn commands_wait_for_the_faders_they_came_with() {
        let control = Control::default();
        for command in [PLAY, PAUSE] {
            control.command.store(command, SeqCst);
            control.seek(100);
            let early = control.collect_if(|_| (), || false);
            assert_eq!((early, control.cursor()), ((0, None), 100));
            let (taken, seek) = control.take();
            assert_eq!((taken, seek.map(|s| s.1)), (command, Some(100)));
            control.publish_position(100, seek.map(|s| s.0));
        }
        // One that came meanwhile is newer.
        control.command.store(PLAY, SeqCst);
        let between = |step| {
            if step == 1 {
                control.command.store(PAUSE, SeqCst);
            }
        };
        assert_eq!(control.collect_if(between, || false), (0, None));
        assert_eq!(control.take(), (PAUSE, None));
    }
    #[test]
    fn seek_after_last_sample_resumes_until_explicit_pause() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = Session {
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
