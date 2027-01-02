//! Bounce Mix: what the master, outputs and buses carry, or each track that plays
//! into them, written to files in one pass.
use super::{
    Quality,
    adm::Pick,
    commit::Format,
    printing::{self, Device},
    render::{self, Mode},
    resample, *,
};
use std::{
    io::{BufReader, Read},
    ops::Range,
};

/// Most of them in one bounce.
pub const MOST_SOURCES: usize = 16;
/// Most stems in one bounce, as all of their files are open at once.
const MOST_STEMS: usize = 200;

/// What a file is made of.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MixSource {
    Master,
    /// An output beside the master, by its place in the session.
    Output(usize),
    /// All that is sent to the bus of this track, ahead of its plug-ins.
    Bus(usize),
    /// A single channel in device order. Names survive changes of layout
    /// without accidentally treating a side speaker as a rear speaker.
    OutputSpeaker(usize, &'static str),
    BusSpeaker(usize, &'static str),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Mixdown {
    pub sources: Vec<MixSource>,
    /// Exactly this time, also past the end, instead of everything with its echoes.
    pub range: Option<Range<u64>>,
    pub name: String,
    pub folder: PathBuf,
    pub format: Format,
    pub depth: Depth,
    /// As FLAC, in 16 or 24 bits.
    pub flac: bool,
    /// A file for each track that plays into a source, in place of one for all.
    pub stems: bool,
    /// The sample rate of the files, if that is not the one of the session.
    pub rate: Option<(u32, Quality)>,
}
impl Mixdown {
    fn output_frames(&self, source: u32, length: u64) -> Result<u64> {
        let rate = self.rate.map_or(source, |r| r.0);
        if source.min(rate) == 0 || u64::from(source.max(rate)) > 64 * u64::from(source.min(rate)) {
            return Err("this sample rate cannot be converted".into());
        }
        let frames = frames_at(length, source, rate);
        if self.flac && frames >= 1 << 36 {
            return Err("too many frames for FLAC".into());
        }
        if frames > i64::MAX as u64 / 8 {
            return Err("the resampled stereo reel is too long".into());
        }
        Ok(frames)
    }
    fn shape<'a>(
        &self,
        rate: u32,
        frames: u64,
        mask: Option<u32>,
        path: &'a Path,
    ) -> adm::Shape<'a> {
        adm::Shape {
            rate,
            frames,
            depth: self.depth,
            mask,
            flac: self.flac.then_some(path),
            chunks: vec![],
        }
    }
}

struct Reel {
    file: tempfile::TempPath,
    writer: BufWriter<File>,
}
impl Reel {
    fn write_sample(&mut self, sample: f32) -> Result<()> {
        self.writer.write_all(&sample.to_le_bytes())?;
        Ok(())
    }
}

/// Stereo floats in little endian, with the length checked before any conversion.
pub(super) struct ReelInput(BufReader<File>);
impl ReelInput {
    pub fn new(path: &Path, frames: u64) -> Result<Self> {
        let file = File::open(path)?;
        if frames.checked_mul(8) != Some(file.metadata()?.len()) {
            return Err("wrong length for a stereo render".into());
        }
        Ok(Self(BufReader::new(file)))
    }
    pub fn stereo(&mut self) -> Result<Frame> {
        let mut pair = [[0u8; 4]; 2];
        self.0.read_exact(pair.as_flattened_mut())?;
        Ok(pair.map(f32::from_le_bytes))
    }
}
#[test]
fn long_surround_reels_can_start_and_cancel_past_riff_capacity() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let project = folder.path().join("Long.brotools");
    let stem = folder.path().join("Short.wav");
    let mut writer = hound::WavWriter::create(&stem, render::float(2, 48_000))?;
    for _ in 0..32 {
        writer.write_sample(0f32)?;
    }
    writer.finalize()?;
    let doc = Session::stems(&project, &[stem])?;
    let watch = Watch::default();
    watch.cancel();
    let error = doc
        .reels(
            &project,
            &mut MediaPool::default(),
            &[None],
            (Some(0..(1 << 30)), folder.path()),
            (&watch, None),
        )
        .unwrap_err();
    assert!(error.is::<Cancelled>(), "{error}");
    assert_eq!(folder.path().read_dir()?.count(), 1);
    Ok(())
}

impl Session {
    /// Everything that can be bounced now, with its name.
    pub fn mix_sources(&self) -> Vec<(MixSource, String)> {
        let reached = self.reached();
        let outputs = self.outputs.iter().enumerate();
        let outputs = outputs.filter(|(i, _)| reached.contains(i));
        let outputs = outputs.map(|(i, o)| (MixSource::Output(i), o.name.clone()));
        let buses = self.tracks.iter().enumerate();
        let buses = buses.filter(|(i, t)| t.routing.auxiliary && self.is_active(*i));
        let buses = buses.map(|(i, t)| (MixSource::Bus(i), t.name.clone()));
        let master = std::iter::once((MixSource::Master, "Master".to_owned()));
        master.chain(outputs).chain(buses).collect()
    }
    /// Individual speaker paths are additional bounce choices. Ordinary
    /// stem sessions and existing scripts continue to see complete routes.
    pub fn bounce_sources(&self) -> Vec<(MixSource, String)> {
        let mut paths = self.mix_sources();
        let mut singles = Vec::new();
        for (path, name) in &paths {
            let (layout, index) = match *path {
                MixSource::Output(i) => (self.outputs[i].wide, i),
                MixSource::Bus(i) => (self.tracks[i].routing.wide, i),
                _ => continue,
            };
            let Some(layout) = layout else { continue };
            for speaker in layout.speakers() {
                let (kind, from) = if matches!(path, MixSource::Bus(_)) {
                    ("Bus", MixSource::BusSpeaker(index, speaker.name))
                } else {
                    ("Output", MixSource::OutputSpeaker(index, speaker.name))
                };
                singles.push((
                    from,
                    format!("{kind} · {name} · {} · {}", layout.name(), speaker.name),
                ));
            }
        }
        paths.extend(singles);
        paths
    }
    /// A name that nothing in the session has.
    fn unused(&self, like: &str) -> String {
        let taken = |name: &str| {
            let outputs = self.outputs.iter().map(|o| &o.name);
            let mut names = self.tracks.iter().map(|t| &t.name).chain(outputs);
            names.any(|n| n.eq_ignore_ascii_case(name))
        };
        let mut names = (1u32..).map(|n| format!("{like} bounce {n}"));
        names.find(|n| !taken(n)).unwrap_or_default()
    }
    /// Note what goes to the bus of this track under this number, ahead of its plug-ins.
    fn note(&mut self, track: usize, number: usize) {
        if self.tracks[track].frozen.is_none() {
            self.tracks[track].routing.noted = Some(number);
            return;
        }
        // Nothing reaches a frozen bus, so a plain strip gets it in its place.
        let bus = self.tracks[track].name.clone();
        let behind = self.unused(&bus);
        self.tracks[track].name.clone_from(&behind);
        // Detectors listen to the strip itself.
        let inserts = self.tracks.iter_mut().flat_map(|t| &mut t.inserts);
        for key in inserts.filter_map(|i| i.key.as_mut()) {
            if *key == bus {
                key.clone_from(&behind);
            }
        }
        let mut plain = Track::auxiliary(bus);
        plain.routing.output = Some(behind);
        plain.routing.noted = Some(number);
        plain.routing.wide = self.tracks[track].routing.wide;
        plain.routing.stand_in = plain.routing.wide.is_none();
        self.tracks.push(plain);
    }

    /// Have each track that plays or sends into a source go through a strip of its
    /// own on the way there, and note what arrives, under numbers from this one on.
    /// Returns the numbers with the names of the tracks. `base` is this session
    /// before anything was added to it.
    fn part_out(
        &mut self,
        base: &Self,
        source: &MixSource,
        first: usize,
        wide: Option<Layout>,
    ) -> Result<Vec<(usize, String)>> {
        let bus = match *source {
            MixSource::Master => None,
            MixSource::Output(i) => Some(&base.outputs[i].name),
            MixSource::Bus(i) => Some(&base.tracks[i].name),
            MixSource::BusSpeaker(..) | MixSource::OutputSpeaker(..) => {
                return Err(
                    "For stems select the whole bus or output and choose Multiple Mono".into(),
                );
            }
        };
        let mut out = Vec::new();
        for (i, track) in base.tracks.iter().enumerate() {
            let plays = track.routing.output.as_ref() == bus;
            let mut sends = track.routing.sends.iter();
            let into = plays || sends.any(|s| Some(&s.bus) == bus);
            if !into || !base.gives_stem(i) {
                continue;
            }
            if first + out.len() >= MOST_OUTPUTS + MOST_STEMS {
                return Err(format!("choose sources with up to {MOST_STEMS} stems in all").into());
            }
            // The name of a track need not be one for a strip.
            let own = self.unused("Stem");
            let routing = &mut self.tracks[i].routing;
            if plays {
                routing.output = Some(own.clone());
            }
            for send in routing.sends.iter_mut().filter(|s| Some(&s.bus) == bus) {
                send.bus.clone_from(&own);
            }
            let mut plain = Track::auxiliary(own);
            plain.routing.output = bus.cloned();
            plain.routing.noted = Some(first + out.len());
            plain.routing.stand_in = wide.is_none();
            plain.routing.wide = wide;
            self.tracks.push(plain);
            out.push((first + out.len(), track.name.clone()));
        }
        Ok(out)
    }

    /// Write each source to files of its own, or each track that plays into it. Existing files are never touched.
    pub fn bounce_mix(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Mixdown,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let own = self.hosted(pool, plugins::Use::Print);
        render::whole(Some(watch), || {
            own.mix_once(project, pool, options, reserved, (watch, None))
        })
    }
    /// The same at the pace of a device, which is heard meanwhile. `device` plays it.
    pub fn bounce_heard(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Mixdown,
        reserved: &Reserved,
        (watch, device): (&Watch, Device),
    ) -> Result<Vec<NewFile>> {
        // Each pair of speakers by itself, where the device has all of them.
        let shown = self.for_width(Some(device.channels));
        let own = printing::once_open(watch, || {
            let own = shown.hosted(pool, plugins::Use::Play);
            let all = own.tracks.iter().flat_map(|t| &t.inserts);
            let mut all = all.filter_map(|i| i.outside.as_ref());
            let opens = all.any(|h| h.0.opens());
            (own, opens)
        })?;
        own.mix_once(project, pool, options, reserved, (watch, Some(device)))
    }
    fn mix_once(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Mixdown,
        reserved: &Reserved,
        (watch, start): (&Watch, Option<Device>),
    ) -> Result<Vec<NewFile>> {
        let base = render::base(&options.name)?;
        let count = options.sources.len();
        if count == 0 || count > MOST_SOURCES {
            return Err(format!("choose between 1 and {MOST_SOURCES} sources").into());
        }
        if options.range.as_ref().is_some_and(Range::is_empty) {
            return Err("select a range first".into());
        }
        let ending = render::ending(options.flac);
        let known = self.bounce_sources();
        // All taps of a bus share its one pre-insert meter, including frozen buses.
        let mut noted = std::collections::BTreeMap::new();
        let mut doc = self.clone();
        // Where each one plays, the master for none, and the files it becomes.
        let mut jobs = Vec::new();
        // Those of a wide output: the first one, and what the files are called.
        let mut wides = Vec::new();
        // Each of them counts once, however many channels it has.
        let mut stems = 0;
        for (n, source) in options.sources.iter().enumerate() {
            if options.sources[..n].contains(source) {
                return Err("a source is chosen twice".into());
            }
            // Of the session itself, before anything is added to it.
            let own = known.iter().find(|k| k.0 == *source);
            let (_, title) = own.ok_or("nothing plays into one of the sources any more")?;
            let (wide, speaker) = match *source {
                MixSource::Output(i) => (self.outputs[i].wide, None),
                MixSource::Bus(i) => (self.tracks[i].routing.wide, None),
                MixSource::OutputSpeaker(i, s) => (self.outputs[i].wide, Some(s)),
                MixSource::BusSpeaker(i, s) => (self.tracks[i].routing.wide, Some(s)),
                MixSource::Master => (None, None),
            };
            // A file for each channel, or one for all, of what is noted from this number on.
            let mut spread = |jobs: &mut Vec<_>, from: usize, layout: Layout, name, paths| {
                if adm::split(options.format)? {
                    for s in layout.speakers() {
                        let [path, ..] =
                            render::paths(&options.folder, &format!("{name}.{}", s.name), ending);
                        render::claim(&path, reserved)?;
                    }
                }
                wides.push((jobs.len(), layout, name));
                let pairs = 1..=layout.speakers().len() / 2;
                let pairs = pairs.map(|k| Some(from + k * surround::PAIRS));
                jobs.extend(pairs.map(|from| (from, None, Clone::clone(&paths))));
                Result::Ok(())
            };
            if options.stems {
                let mono = matches!(*source, MixSource::Output(i) if !self.outputs[i].stereo);
                let first = MOST_OUTPUTS + stems;
                for (from, track) in doc.part_out(self, source, first, wide)? {
                    let (path, track) = (render::safe(title), render::safe(&track));
                    stems += 1;
                    let name = render::labeled(base, [&path, &track], stems)?;
                    let paths = render::paths(&options.folder, &name, ending);
                    match wide {
                        Some(layout) => spread(&mut jobs, from, layout, name, paths)?,
                        None => jobs.push((Some(from), mono.then_some(Mode::Mean), paths)),
                    }
                }
                continue;
            }
            let (from, mono) = match *source {
                MixSource::Master => (None, None),
                MixSource::Output(i) | MixSource::OutputSpeaker(i, _) => {
                    (Some(i), (!self.outputs[i].stereo).then_some(Mode::Mean))
                }
                MixSource::Bus(i) | MixSource::BusSpeaker(i, _) => {
                    let address = *noted.entry(i).or_insert_with(|| {
                        doc.note(i, MOST_OUTPUTS + n);
                        MOST_OUTPUTS + n
                    });
                    (Some(address), None)
                }
            };
            let name = match count {
                1 => base.to_owned(),
                _ => render::labeled(base, [&render::safe(title), ""], n + 1)?,
            };
            let paths = render::paths(&options.folder, &name, ending);
            if let Some((layout, from)) = wide.zip(from) {
                if let Some(label) = speaker {
                    // Bus pairs use the internal speaker order, not the
                    // channel-mask order of an interleaved WAV.
                    let k = layout
                        .speakers()
                        .iter()
                        .position(|s| s.name == label)
                        .ok_or("the speaker layout changed")?;
                    let slot = from + (1 + k / 2) * surround::PAIRS;
                    let side = if k % 2 == 0 { Mode::Left } else { Mode::Right };
                    jobs.push((Some(slot), Some(side), paths));
                } else {
                    spread(&mut jobs, from, layout, name, paths)?;
                }
                continue;
            }
            jobs.push((from, mono, paths));
        }
        if jobs.is_empty() {
            return Err("no track plays into these sources".into());
        }
        if options.flac {
            if options.depth == Depth::Float {
                return Err("FLAC takes 16 or 24 bits".into());
            }
            if options.format == Format::Interleaved
                && wides
                    .iter()
                    .any(|(_, layout, _)| layout.speakers().len() > 8)
            {
                return Err(
                    "FLAC holds up to eight channels. Choose Multiple Mono or WAV for 7.1.4."
                        .into(),
                );
            }
        }
        let count = jobs.len();
        let froms = jobs.iter().map(|j| j.0).collect::<Vec<_>>();
        let other = options.rate.filter(|r| r.0 != self.sample_rate);
        if let Some(range) = &options.range {
            options.output_frames(self.sample_rate, range.end - range.start)?;
        }
        let range = (options.range.clone(), &*options.folder);
        let (mut reels, range) = doc.reels(project, pool, &froms, range, (watch, start))?;
        let source_frames = range.end - range.start;
        let played = if start.is_some() {
            printing::SHARE
        } else {
            0.5
        };
        // Ahead of the last rounding, so that is done once.
        let rate = other.map_or(self.sample_rate, |r| r.0);
        let frames = options.output_frames(self.sample_rate, source_frames)?;
        if let Some(how) = other {
            for (n, reel) in reels.iter_mut().enumerate() {
                let done = played + n as f32 / count as f32 * (1. - played) / 2.;
                watch.reach(done)?;
                let file = tempfile::NamedTempFile::new_in(&options.folder)?;
                resample::stereo_reel(
                    reel,
                    file.as_file(),
                    source_frames,
                    self.sample_rate,
                    how,
                    watch,
                )?;
                *reel = file.into_temp_path();
            }
        }
        let mut ready = Vec::new();
        let mut apart = Vec::new();
        for (first, layout, name) in wides.into_iter().rev() {
            // Those behind it are done, or have no such reels.
            let own = first..first + layout.speakers().len() / 2;
            jobs.drain(own.clone());
            let own = reels.drain(own).collect::<Vec<_>>();
            let all = layout.speakers().iter().enumerate();
            let files = match adm::split(options.format)? {
                true => all
                    .map(|(n, s)| {
                        (
                            format!("{name}.{}", s.name),
                            vec![Pick::Side(n / 2, n % 2)],
                            None,
                        )
                    })
                    .collect::<Vec<_>>(),
                false => {
                    // 5.1 and 7.1 use the same order in FLAC, with rear before side.
                    let (order, mask) = adm::wave_order(layout);
                    let picks = order.into_iter().map(|n| Pick::Side(n / 2, n % 2));
                    vec![(name, picks.collect(), Some(mask))]
                }
            };
            let mut done = Vec::new();
            for (name, picks, mask) in files {
                let [path, ..] = render::paths(&options.folder, &name, ending);
                render::claim(&path, reserved)?;
                let file = adm::combine(
                    &options.folder,
                    &own,
                    &picks,
                    &options.shape(rate, frames, mask, &path),
                    watch,
                )?;
                done.push((file.into_temp_path(), path, false));
            }
            apart.push(done);
        }
        ready.extend(apart.into_iter().rev().flatten());
        for (n, (reel, (_, mono, paths))) in reels.into_iter().zip(jobs).enumerate() {
            watch.reach(played + n as f32 / count as f32 * (1. - played))?;
            let [whole, left, right] = paths;
            let wanted = match (mono, options.format) {
                (Some(mode), _) => vec![(mode, whole)],
                (_, Format::Interleaved) => vec![(Mode::Stereo, whole)],
                (_, Format::Mono) => vec![(Mode::Sum, whole)],
                (_, Format::MultipleMono) => vec![(Mode::Left, left), (Mode::Right, right)],
            };
            let sides = wanted.len();
            for (n, (mode, path)) in wanted.into_iter().enumerate() {
                render::claim(&path, reserved)?;
                let halved = sides == 2 && n == 0;
                let picks: &[Pick] = match mode {
                    Mode::Stereo => &[Pick::Side(0, 0), Pick::Side(0, 1)],
                    Mode::Left => &[Pick::Side(0, 0)],
                    Mode::Right => &[Pick::Side(0, 1)],
                    Mode::Sum => &[Pick::Sum],
                    Mode::Mean => &[Pick::Mean],
                };
                let shape = options.shape(rate, frames, None, &path);
                let file = adm::combine(
                    &options.folder,
                    std::slice::from_ref(&reel),
                    picks,
                    &shape,
                    watch,
                )?;
                ready.push((file.into_temp_path(), path, halved));
            }
        }
        watch.reach(1.)?;
        render::publish_all(ready, watch)
    }
    /// A strip whose sound is noted under this number, and its name.
    pub(super) fn aside(&mut self, number: usize) -> String {
        let name = self.unused("Object");
        let mut plain = Track::auxiliary(name.clone());
        plain.routing.noted = Some(number);
        self.tracks.push(plain);
        name
    }
    /// What the master and these other exits play, each in a file of two channels in
    /// float, and from when to when.
    pub(super) fn reels(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        froms: &[Option<usize>],
        (range, folder): (Option<Range<u64>>, &Path),
        (watch, start): (&Watch, Option<Device>),
    ) -> Result<(Vec<tempfile::TempPath>, Range<u64>)> {
        if range.as_ref().is_some_and(Range::is_empty) {
            return Err("select a range first".into());
        }
        std::fs::create_dir_all(folder)?;
        let mut player = self.compile(project, pool)?;
        player.open_outputs(BLOCK);
        // Settle live controls first, since they decide how long tails last.
        player.silence();
        player.whole = range.is_none();
        let whole = 0..player.end + player.tail_of(|output| froms.contains(&output), true);
        let range = range.unwrap_or(whole);
        if range.is_empty() {
            return Err("there is nothing to write".into());
        }
        let frames = range.end - range.start;
        if frames > i64::MAX as u64 / 8 {
            return Err("the stereo reel is too long".into());
        }
        // Nothing shows in the folder before all of it is there.
        let reel = |_| -> Result<Reel> {
            // All of them are open at once, each only here.
            let (open, file) = tempfile::NamedTempFile::new_in(folder)?.into_parts();
            let writer = BufWriter::new(open);
            Ok(Reel { file, writer })
        };
        let mut reels = froms.iter().map(reel).collect::<Result<Vec<_>>>()?;
        // Echoes depend on all that comes before the range, and go on past the end.
        let processed = player.processed();
        let first = if processed { 0 } else { range.start };
        // Copying them out takes about as long again.
        let reach = |at: u64| {
            let all = (range.end - first).max(1);
            watch.reach((at - first) as f32 / all as f32 / 2.)
        };
        let sounding = match processed {
            true => range.clone(),
            false => range.start..range.end.min(player.end),
        };
        let rest = range.end - sounding.end.max(range.start);
        let write = |at: u64, master: &[Frame], player: &Player| {
            reach(at)?;
            for (reel, from) in reels.iter_mut().zip(froms) {
                let beside = |i: usize| player.outputs(master.len()).find(|o| o.0 == i);
                let audio = match from {
                    None => Some(master),
                    Some(i) => beside(*i).map(|o| o.1),
                };
                for n in 0..master.len() {
                    // Nothing plays into an output that is not there.
                    let frame = audio.map_or([0.; 2], |a| a[n]);
                    if !frame.iter().all(|x| x.is_finite()) {
                        return Err("the mix is too loud to render".into());
                    }
                    reel.write_sample(frame[0])?;
                    reel.write_sample(frame[1])?;
                }
            }
            Ok(())
        };
        match start {
            _ if sounding.is_empty() => {}
            None => player.blocks_beside(sounding, reach, write)?,
            Some(start) => {
                printing::at_pace(player, &sounding, froms, start, watch, |n, x| {
                    if !x.is_finite() {
                        return Err("the mix is too loud to render".into());
                    }
                    reels[n].write_sample(x)
                })?;
            }
        }
        for reel in &mut reels {
            for n in 0..rest {
                if n.is_multiple_of(BLOCK as u64) {
                    watch.go_on()?;
                }
                reel.write_sample(0f32)?;
                reel.write_sample(0f32)?;
            }
        }
        let done = reels.into_iter().map(|mut reel| {
            reel.writer.flush()?;
            Ok(reel.file)
        });
        Ok((done.collect::<Result<_>>()?, range))
    }
}
/// Frames at a time, at least as many as the player ever hands over.
const BLOCK: usize = 1024;
