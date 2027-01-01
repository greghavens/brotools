//! Audio at another sample rate: the sum of a windowed sinc (Kaiser) around each new frame, cut
//! off below the lower of both limits. From the theory of sampling alone, in blocks that stay
//! the same size however long the file is.
use super::*;
use render::Watch;
use std::{
    collections::{BTreeMap, VecDeque},
    f64::consts::PI,
    io::Write,
};

/// How much work goes into it. The usual names, from the fastest to the best.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Low,
    Good,
    #[default]
    Better,
    Best,
    TweakHead,
}
impl Quality {
    pub const ALL: [(Self, &str); 5] = [
        (Self::Low, "Low (Fastest)"),
        (Self::Good, "Good"),
        (Self::Better, "Better"),
        (Self::Best, "Best"),
        (Self::TweakHead, "Tweak Head (Slowest)"),
    ];
    /// How far below the audio everything stays that does not belong there, in dB, and up to
    /// which part of the lower limit nothing of the audio is lost.
    fn aims(self) -> (f64, f64) {
        match self {
            Self::Low => (80., 0.8),
            Self::Good => (100., 0.88),
            Self::Better => (125., 20. / 22.05),
            Self::Best => (145., 20. / 22.05),
            Self::TweakHead => (160., 0.95),
        }
    }
}
/// Rows of the table for rates that have no small ratio. In between lies a straight line, which
/// is off by less than -140 dB.
const ROWS: usize = 4096;

/// Turns frames at one rate into frames at another, whatever the two are.
pub struct Resampler {
    /// Frames that come in for so many that go out, without a common divisor.
    from: u64,
    to: u64,
    channels: usize,
    /// Taps on either side of a place.
    half: usize,
    table: Vec<f64>,
    rows: usize,
    /// What is still needed, a queue for each channel, and the frame it begins with.
    held: Vec<VecDeque<f32>>,
    first: i64,
    /// Frames that came in and went out.
    read: u64,
    made: u64,
}
fn divisor(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { divisor(b, a % b) }
}
/// The Bessel function that the window of Kaiser is made of.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1., 1.);
    for n in 1..200 {
        term *= (x / 2. / f64::from(n)).powi(2);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}
/// So many frames hold all of these. Any frame gives at least one, and a clip of them still
/// fits where both of its ends go to the nearest frame.
pub fn frames_at(frames: u64, from: u32, to: u32) -> u64 {
    let (from, to) = (u128::from(from.max(1)), u128::from(to));
    u64::try_from((u128::from(frames) * to).div_ceil(from)).unwrap_or(u64::MAX)
}
/// The frame nearest to this time.
fn place_at(frame: u64, from: u32, to: u32) -> u64 {
    let (from, to) = (u128::from(from.max(1)), u128::from(to));
    u64::try_from((u128::from(frame) * to + from / 2) / from).unwrap_or(u64::MAX)
}
/// The most numbers that a table has, which take 64 MB.
const TABLE: usize = 1 << 23;
impl Resampler {
    pub fn new(
        from: u32,
        to: u32,
        channels: usize,
        quality: Quality,
        watch: &Watch,
    ) -> Result<Self> {
        let most = 64 * u64::from(from.min(to));
        if from == 0 || to == 0 || channels == 0 || u64::from(from.max(to)) > most {
            return Err("this sample rate cannot be converted".into());
        }
        let common = divisor(from.into(), to.into());
        let (from, to) = (u64::from(from) / common, u64::from(to) / common);
        let (deep, pass) = quality.aims();
        // In parts of the rate that comes in, as all that follows.
        let low = (to as f64 / from as f64).min(1.);
        let (cut, wide) = ((1. + pass) / 2. * low, (1. - pass) * low);
        let half = ((deep - 7.95) / (2.285 * PI * wide) / 2.).ceil() as usize + 1;
        let beta = 0.1102 * (deep - 8.7);
        let rows = usize::try_from(to)?;
        let rows = if rows <= ROWS { rows } else { ROWS };
        if (rows + 1).saturating_mul(2 * half) > TABLE {
            return Err("these two sample rates are too far apart for this conversion quality. Choose a lower one".into());
        }
        let most = bessel(beta);
        let mut table = Vec::with_capacity((rows + 1) * 2 * half);
        for row in 0..=rows {
            watch.go_on()?;
            let begin = table.len();
            for tap in 0..2 * half {
                let x = tap as f64 - (half - 1) as f64 - row as f64 / rows as f64;
                let turn = PI * x * cut;
                let sinc = if x == 0. { 1. } else { turn.sin() / turn };
                let edge = 1. - (x / half as f64).powi(2);
                table.push(match edge > 0. {
                    true => sinc * bessel(beta * edge.sqrt()) / most,
                    false => 0.,
                });
            }
            // Silence at a steady level stays at that level.
            let sum = table[begin..].iter().sum::<f64>();
            table[begin..].iter_mut().for_each(|t| *t /= sum);
        }
        let ahead = half - 1;
        Ok(Self {
            from,
            to,
            channels,
            half,
            table,
            rows,
            held: vec![VecDeque::from(vec![0.; ahead]); channels],
            first: -(ahead as i64),
            read: 0,
            made: 0,
        })
    }
    /// Takes whole frames, one channel after the other in each, and gives what they decide.
    pub fn push(&mut self, frames: &[f32], out: &mut Vec<f32>) {
        for frame in frames.chunks_exact(self.channels) {
            for (queue, x) in self.held.iter_mut().zip(frame) {
                queue.push_back(*x);
            }
            self.read += 1;
        }
        self.make(u64::MAX, out);
    }
    /// The rest, so that all of it lasts as long as what came in.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let all = u128::from(self.read) * u128::from(self.to);
        let all = all.div_ceil(u128::from(self.from)) as u64;
        for queue in &mut self.held {
            queue.extend(std::iter::repeat_n(0., 2 * self.half));
        }
        self.make(all, out);
    }
    fn make(&mut self, most: u64, out: &mut Vec<f32>) {
        let wide = 2 * self.half;
        while self.made < most {
            let at = u128::from(self.made) * u128::from(self.from);
            let whole = (at / u128::from(self.to)) as i64;
            let rest = (at % u128::from(self.to)) as u64;
            let begin = (whole - (self.half - 1) as i64 - self.first) as usize;
            if begin + wide > self.held[0].len() {
                break;
            }
            let place = rest as f64 * self.rows as f64 / self.to as f64;
            let row = place as usize;
            let blend = if self.rows as u64 == self.to {
                0.
            } else {
                place.fract()
            };
            let (low, high) = self.table[row * wide..(row + 2) * wide].split_at(wide);
            for queue in &mut self.held {
                let held = &queue.make_contiguous()[begin..begin + wide];
                let mut sum = tapped(held, low);
                if blend > 0. {
                    sum += (tapped(held, high) - sum) * blend;
                }
                out.push(sum as f32);
            }
            self.made += 1;
            // Nothing ahead of this is needed again.
            if begin > 1 << 14 {
                self.held.iter_mut().for_each(|q| _ = q.drain(..begin));
                self.first += begin as i64;
            }
        }
    }
}
/// In eight sums side by side, which the processor can do at once.
fn tapped(held: &[f32], taps: &[f64]) -> f64 {
    let (held, last) = held.as_chunks::<8>();
    let (taps, rest) = taps.as_chunks::<8>();
    let mut sums = [0.; 8];
    for (x, t) in held.iter().zip(taps) {
        for n in 0..8 {
            sums[n] += f64::from(x[n]) * t[n];
        }
    }
    let rest = last.iter().zip(rest).map(|(x, t)| f64::from(*x) * t);
    sums.iter().sum::<f64>() + rest.sum::<f64>()
}

/// What was made of a file, and what it is now.
pub struct Converted {
    pub comments: String,
    pub file: NewFile,
    pub sha256: String,
    pub frames: u64,
}
/// Frames that are read at once.
const BLOCK: usize = 1 << 14;
/// A copy of a file at another rate in this folder, under a name that nothing has. It is as
/// long, and its time stamp, its markers and its loops are at the same times. Whole numbers
/// get 24 bits, and floating point if a peak in between is above full scale. `span` is the
/// part of all the work that this is.
pub fn convert_file(
    from: &Path,
    (rate, quality): (u32, Quality),
    folder: &Path,
    reserved: &Reserved,
    (watch, span): (&Watch, [f32; 2]),
) -> Result<Converted> {
    convert_as(from, (rate, quality), folder, reserved, (watch, span), None)
}

/// An explicit destination format must never silently fall back to a different depth.
pub(super) fn convert_as(
    from: &Path,
    rate: (u32, Quality),
    folder: &Path,
    reserved: &Reserved,
    span: (&Watch, [f32; 2]),
    target: Option<(Container, Depth)>,
) -> Result<Converted> {
    let mut converted = convert_inner(from, rate, folder, reserved, span, false, target)?;
    converted.pop().ok_or_else(|| "no audio converted".into())
}
/// Import a wide FLAC as one independent mono file per channel in stream order.
pub fn convert_tracks(
    from: &Path,
    rate: (u32, Quality),
    folder: &Path,
    reserved: &Reserved,
    span: (&Watch, [f32; 2]),
) -> Result<Vec<Converted>> {
    convert_inner(from, rate, folder, reserved, span, true, None)
}
fn convert_inner(
    from: &Path,
    (rate, quality): (u32, Quality),
    folder: &Path,
    reserved: &Reserved,
    (watch, span): (&Watch, [f32; 2]),
    split: bool,
    target: Option<(Container, Depth)>,
) -> Result<Vec<Converted>> {
    let folder = folder.canonicalize()?;
    let seen = |path: &Path| -> Result<_> {
        let now = path.metadata()?;
        Ok((now.len(), now.modified()?))
    };
    let before = seen(from)?;
    packed::learn(from, &|| watch.go_on().is_err())?;
    let spec = wav::open(from)?.spec();
    let original = match wav::holds_aiff(from)? {
        true => Container::Aiff,
        false => Container::Wav,
    };
    let container = target.map_or(original, |t| t.0);
    let packed = Packing::of(from)?;
    let comments = packed.map(|_| packed::comments(from)).unwrap_or_default();
    let outputs = if split && packed == Some(Packing::Flac) && spec.channels > 2 {
        usize::from(spec.channels)
    } else {
        1
    };
    let whole = spec.sample_format == hound::SampleFormat::Int && spec.bits_per_sample <= 24;
    // What was lost in an MP3 is more than that rounds.
    let whole = whole || packed == Some(Packing::Mp3);
    let same = spec.sample_rate == rate && spec.bits_per_sample <= 16;
    let mut made = None;
    for depth in [Depth::Int16, Depth::Int24, Depth::Float] {
        let fits = match depth {
            Depth::Int16 => same,
            Depth::Int24 => whole && !same,
            Depth::Float => true,
        };
        if made.is_none() && target.map_or(fits, |t| depth == t.1) {
            let file = (0..outputs)
                .map(|_| tempfile::NamedTempFile::new_in(&folder))
                .collect::<std::io::Result<Vec<_>>>()?;
            let files = file.iter().map(|f| f.as_file()).collect::<Vec<_>>();
            let frames = write_outputs(
                from,
                &files,
                (container, depth),
                (rate, quality),
                (watch, span),
            )?;
            made = frames.map(|frames| (file, frames));
        }
    }
    let (file, frames) = made.ok_or_else(|| format!("{} exceeds full scale at the target depth. Choose a floating-point format or copy the source media.",from.display()))?;
    if packed.is_none() {
        let rates = (spec.sample_rate, rate);
        notes::carry(
            from,
            file[0].as_file(),
            rates,
            frames,
            watch,
            original == container,
        )?;
    }
    if seen(from)? != before {
        return Err(format!("{} changed while it was converted", from.display()).into());
    }
    let base = from.file_stem().unwrap_or_default().to_string_lossy();
    let publish = |i: usize, file: tempfile::NamedTempFile| -> Result<Converted> {
        file.as_file().sync_all()?;
        let sha256 = watch.hash(file.path())?;
        let stem = if outputs > 1 {
            format!("{base}-ch{:02}", i + 1)
        } else {
            base.to_string()
        };
        let mut ready = file;
        for n in 1..100_000 {
            watch.go_on()?;
            let path = folder.join(match n {
                1 => format!("{stem}.{}", container.ending()),
                n => format!("{stem}-{n:02}.{}", container.ending()),
            });
            if path.symlink_metadata().is_ok() || reserved.contains(&path) {
                continue;
            }
            match NewFile::publish(ready, path) {
                Ok(file) => {
                    return Ok(Converted {
                        comments: comments.clone(),
                        file,
                        sha256,
                        frames,
                    });
                }
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => ready = e.file,
                Err(e) => return Err(e.error.into()),
            }
        }
        Err("no free file name".into())
    };
    let mut out: Vec<Converted> = vec![];
    for (i, temp) in file.into_iter().enumerate() {
        match publish(i, temp) {
            Ok(made) => out.push(made),
            Err(e) => {
                return Err(discard(
                    &out.iter().map(|m| m.file.clone()).collect::<Vec<_>>(),
                    e,
                ));
            }
        }
    }
    Ok(out)
}
/// Convert a stereo float mix reel without a container size limit.
pub(super) fn stereo_reel(
    from: &Path,
    to: &File,
    frames: u64,
    source: u32,
    (rate, quality): (u32, Quality),
    watch: &Watch,
) -> Result<()> {
    let mut reader = mixdown::ReelInput::new(from, frames)?;
    let mut writer = BufWriter::new(to);
    let mut turn = Resampler::new(source, rate, 2, quality, watch)?;
    let mut held = Vec::with_capacity(BLOCK * 2);
    let mut ready = Vec::new();
    let mut left = frames;
    while left > 0 {
        watch.go_on()?;
        let count = left.min(BLOCK as u64);
        held.clear();
        for _ in 0..count {
            held.extend(reader.stereo()?);
        }
        left -= count;
        turn.push(&held, &mut ready);
        if left == 0 {
            turn.finish(&mut ready);
        }
        for sample in ready.drain(..) {
            if !sample.is_finite() {
                return Err("non-finite sample".into());
            }
            writer.write_all(&sample.to_le_bytes())?;
        }
    }
    writer.flush()?;
    Ok(())
}
fn write_outputs(
    from: &Path,
    to: &[&File],
    (container, depth): (Container, Depth),
    (rate, quality): (u32, Quality),
    (watch, [begin, end]): (&Watch, [f32; 2]),
) -> Result<Option<u64>> {
    let mut reader = wav::open(from)?;
    let (spec, frames) = (reader.spec(), u64::from(reader.duration()));
    let channels = usize::from(spec.channels);
    if !(if to.len() == 1 {
        (1..=2).contains(&channels)
    } else {
        (3..=8).contains(&channels) && to.len() == channels
    }) || frames == 0
    {
        return Err("expected mono or stereo audio".into());
    }
    let mut samples: Box<dyn Iterator<Item = hound::Result<f32>>> = match spec.sample_format {
        hound::SampleFormat::Float => Box::new(reader.samples::<f32>()),
        hound::SampleFormat::Int => {
            let scale = 2f32.powi(1 - i32::from(spec.bits_per_sample));
            Box::new(reader.samples::<i32>().map(move |x| Ok(x? as f32 * scale)))
        }
    };
    let mut turn = match spec.sample_rate == rate {
        true => None,
        false => Some(Resampler::new(
            spec.sample_rate,
            rate,
            channels,
            quality,
            watch,
        )?),
    };
    let mut read = 0;
    let width = if to.len() == 1 { spec.channels } else { 1 };
    let mut out = to
        .iter()
        .map(|&file| WavTake::within(container, file, width, rate, depth))
        .collect::<Result<Vec<_>>>()?;
    let (mut held, mut ready) = (Vec::with_capacity(BLOCK * channels), Vec::new());
    loop {
        held.clear();
        for x in samples.by_ref().take(BLOCK * channels) {
            held.push(x?);
        }
        if held.iter().any(|x| !x.is_finite()) {
            return Err("non-finite sample".into());
        }
        let last = held.len() < BLOCK * channels;
        read += (held.len() / channels) as u64;
        match &mut turn {
            None => ready.extend_from_slice(&held),
            Some(turn) => {
                turn.push(&held, &mut ready);
                if last {
                    turn.finish(&mut ready);
                }
            }
        }
        for (n, x) in ready.drain(..).enumerate() {
            if depth != Depth::Float && x.abs() > 1. {
                return Ok(None);
            }
            out[n % to.len()].write_sample(x)?;
        }
        watch.reach(begin + (end - begin) * (read as f32 / frames as f32).min(1.))?;
        if last {
            break;
        }
    }
    for file in &mut out {
        file.finalize()?;
    }
    Ok(Some(turn.map_or(read, |t| t.made)))
}

/// What a file says about places in it.
mod notes {
    use super::*;
    use std::io::{Read, Seek, SeekFrom};

    /// Bytes that all notes of a file can have together.
    const MOST: u64 = 1 << 24;
    /// Chunks of a file by their names, none of which is its audio.
    fn chunks(path: &Path, aiff: bool, watch: &Watch) -> Result<Vec<([u8; 4], Vec<u8>)>> {
        let mut file = File::open(path)?;
        let mut size = [0; 4];
        file.seek(SeekFrom::Start(4))?;
        file.read_exact(&mut size)?;
        let told = match aiff {
            true => u32::from_be_bytes(size),
            false => u32::from_le_bytes(size),
        };
        let long = file.metadata()?.len().min(u64::from(told) + 8);
        let (mut at, mut left, mut out) = (12, MOST, vec![]);
        while at + 8 <= long {
            watch.go_on()?;
            file.seek(SeekFrom::Start(at))?;
            let mut head = [0; 8];
            file.read_exact(&mut head)?;
            let size = [head[4], head[5], head[6], head[7]];
            let len = u64::from(match aiff {
                true => u32::from_be_bytes(size),
                false => u32::from_le_bytes(size),
            });
            let name = [head[0], head[1], head[2], head[3]];
            let known: &[&[u8; 4]] = match aiff {
                true => &[
                    b"MARK", b"INST", b"COMT", b"NAME", b"AUTH", b"(c) ", b"ANNO",
                ],
                false => &[b"bext", b"cue ", b"smpl", b"LIST", b"inst"],
            };
            if known.contains(&&name) && at + 8 + len <= long {
                // With its head, and what it takes to keep it.
                left = left.checked_sub(len + 64).ok_or(
                    "the file has more than 16 MB of markers and notes, which cannot be converted",
                )?;
                let mut body = vec![0; len as usize];
                file.read_exact(&mut body)?;
                out.push((name, body));
            }
            at += 8 + len + len % 2;
        }
        Ok(out)
    }
    /// Writes them behind the audio, and the time stamp into its room.
    pub fn carry(
        from: &Path,
        mut to: &File,
        (old, new): (u32, u32),
        frames: u64,
        watch: &Watch,
        same_container: bool,
    ) -> Result<()> {
        let aiff = wav::holds_aiff(from)?;
        // No place lies behind the audio.
        let end = u32::try_from(frames).unwrap_or(u32::MAX);
        let go = |at: u32| (place_at(at.into(), old, new) as u32).min(end);
        let on = |at: u32| go(at).min(end - 1);
        let little = |b: &mut [u8], at: usize, go: &dyn Fn(u32) -> u32| {
            if let Some(b) = b.get_mut(at..at + 4) {
                let now = go(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                b.copy_from_slice(&now.to_le_bytes());
            }
        };
        let found = chunks(from, aiff, watch)?;
        let mut stamps = found.iter().filter(|c| &c.0 == b"bext");
        if stamps.next().is_some_and(|c| c.1.len() < 602) || stamps.next().is_some() {
            return Err("duplicate or incomplete bext".into());
        }
        // That of an AIFF is at its beginning.
        let time = match aiff {
            true => wav::time_reference(from)?,
            false => found.iter().find(|c| &c.0 == b"bext").and_then(|(_, b)| {
                let told = b.get(338..346)?;
                Some(u64::from_le_bytes(told.try_into().ok()?))
            }),
        };
        if let Some(time) = time {
            // The last moment of a day is still of that day.
            let late = time < wav::day(old);
            let now = place_at(time, old, new);
            stamp(
                to,
                if late {
                    now.min(wav::day(new) - 1)
                } else {
                    now
                },
            )?;
        }
        // The time reference has an encoding in either format. Other chunks
        // are container-specific, including the byte order of marker tables.
        if !same_container {
            return Ok(());
        }
        let four = |b: &[u8], at: usize| {
            let b = b.get(at..at + 4)?;
            Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        // Where each marker is, for the regions that begin there.
        let cues = found.iter().filter(|c| &c.0 == b"cue ").flat_map(|(_, b)| {
            let all = (4..b.len()).step_by(24);
            all.filter_map(|at| Some((four(b, at)?, four(b, at + 20)?)))
        });
        let cues = cues.collect::<BTreeMap<_, _>>();
        let mut all = vec![];
        for (name, mut body) in found {
            watch.go_on()?;
            match &name {
                // Who made it and when. The material number is that of the other file.
                b"bext" => {
                    if let Some(told) = body.get(..338) {
                        to.seek(SeekFrom::Start(20))?;
                        to.write_all(told)?;
                    }
                    continue;
                }
                b"cue " => {
                    for at in (4..body.len()).step_by(24) {
                        little(&mut body, at + 4, &on);
                        little(&mut body, at + 20, &on);
                    }
                }
                b"smpl" => {
                    little(&mut body, 8, &|_| (1e9 / f64::from(new)).round() as u32);
                    for at in (36..body.len()).step_by(24) {
                        little(&mut body, at + 8, &on);
                        // The last frame of the loop, which has at least one.
                        let first = four(&body, at + 8).unwrap_or(0);
                        let last = |at: u32| go(at.saturating_add(1)).saturating_sub(1).max(first);
                        little(&mut body, at + 12, &last);
                    }
                }
                b"LIST" if body.starts_with(b"adtl") => {
                    let mut at = 4;
                    while let Some(head) = body.get(at..at + 8) {
                        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
                        if &head[..4] == b"ltxt" {
                            let cue = four(&body, at + 8).and_then(|id| cues.get(&id));
                            let cue = cue.copied().unwrap_or(0);
                            let wide = |n: u32| (go(cue.saturating_add(n)) - on(cue)).max(n.min(1));
                            little(&mut body, at + 12, &wide);
                        }
                        at += 8 + len as usize + len as usize % 2;
                    }
                }
                b"MARK" => {
                    let mut at = 2;
                    while let Some(b) = body.get_mut(at + 2..at + 7) {
                        let now = go(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
                        b[..4].copy_from_slice(&now.to_be_bytes());
                        // A name with its length ahead of it, in whole words.
                        at += 6 + (usize::from(b[4]) + 2) / 2 * 2;
                    }
                }
                _ => {}
            }
            all.extend(name);
            let long = body.len() as u32;
            all.extend(if aiff {
                long.to_be_bytes()
            } else {
                long.to_le_bytes()
            });
            all.append(&mut body);
            if all.len() % 2 == 1 {
                all.push(0);
            }
        }
        let held = to.seek(SeekFrom::End(0))?;
        if all.is_empty() {
            return Ok(());
        }
        let size = u32::try_from(held + all.len() as u64 - 8)
            .map_err(|_| "the converted file has no room for its markers and notes")?;
        to.write_all(&all)?;
        to.seek(SeekFrom::Start(4))?;
        to.write_all(&match aiff {
            true => size.to_be_bytes(),
            false => size.to_le_bytes(),
        })?;
        Ok(())
    }
}
