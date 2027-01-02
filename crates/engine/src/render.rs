//! Offline rendering of single tracks into new files: the track with all that
//! feeds it, cut into the pieces its clips ask for.
use super::*;
use std::{
    collections::BTreeSet,
    ops::Range,
    sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    time::SystemTime,
};

/// How far a render has come, and the way to stop it.
#[derive(Default)]
pub struct Watch {
    stop: AtomicBool,
    done: AtomicU32,
}
impl Watch {
    pub fn cancel(&self) {
        self.stop.store(true, Relaxed);
    }
    /// From zero to one.
    pub fn share(&self) -> f32 {
        f32::from_bits(self.done.load(Relaxed))
    }
    pub(super) fn reach(&self, share: f32) -> Result<()> {
        self.done.store(share.clamp(0., 1.).to_bits(), Relaxed);
        self.go_on()
    }
    /// An error once the render is cancelled.
    pub fn go_on(&self) -> Result<()> {
        match self.stop.load(Relaxed) {
            true => Err(Cancelled.into()),
            false => Ok(()),
        }
    }
    pub(super) fn hash(&self, path: &Path) -> Result<String> {
        let made = assets::transfer(path, Listening(self));
        self.go_on()?;
        made
    }
}
/// Takes everything until the render is cancelled.
struct Listening<'a>(&'a Watch);
impl Write for Listening<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match self.0.stop.load(Relaxed) {
            true => Err(std::io::Error::other("cancelled")),
            false => Ok(bytes.len()),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
/// A plug-in rings on for longer than was known when the end was set. The next try
/// knows it.
#[derive(Debug)]
pub(super) struct Longer;
impl std::fmt::Display for Longer {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a plug-in rings on for longer each time")
    }
}
impl std::error::Error for Longer {}
/// Does this until the end of what plug-ins let ring is known. They stay the same all
/// the while, so they have to be in place before.
pub(super) fn whole<T>(watch: Option<&Watch>, mut work: impl FnMut() -> Result<T>) -> Result<T> {
    for _ in 0..4 {
        match work() {
            Err(e) if e.is::<Longer>() => {}
            // Whatever went wrong then came of that.
            Err(e) => return Err(watch.and_then(|w| w.go_on().err()).unwrap_or(e)),
            done => return done,
        }
    }
    work()
}
/// The render was stopped on request.
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}
impl std::error::Error for Cancelled {}

/// One track to render.
#[derive(Clone)]
pub(super) struct Job {
    pub track: usize,
    /// How many inserts, from the top, to go through.
    pub inserts: usize,
    /// Freeze stops before the post-insert mixer stage even with every slot frozen.
    pub freezing: bool,
    pub volume: bool,
    /// The fader and mute include those of VCA masters.
    pub masters: bool,
    pub mute: bool,
    /// Only the mutes that move, and not one that is on all the time.
    pub switched: bool,
    pub pan: bool,
    /// Exactly this time, instead of everything with its echoes.
    pub range: Option<Range<u64>>,
    /// One piece from the first clip to the last.
    pub whole: bool,
    /// Begin with the session, not with the first clip.
    pub from_start: bool,
    /// Let only the sound tell where pieces begin.
    pub detect: bool,
    /// In time, as its delay and offset come back where the file plays.
    pub exact: bool,
    /// A shared input offset reapplied by the committed track.
    pub input_offset: i64,
    /// Print only direct inputs with this offset, including zero.
    pub split: bool,
    /// A final Down Mixer leaves only the front pair for Track Bounce.
    pub front_only: bool,
}
impl Job {
    pub fn new(track: usize, inserts: usize) -> Self {
        Self {
            track,
            inserts,
            freezing: false,
            volume: false,
            masters: false,
            mute: false,
            switched: false,
            pan: false,
            range: None,
            whole: false,
            from_start: false,
            detect: false,
            exact: true,
            input_offset: 0,
            split: false,
            front_only: false,
        }
    }
}

/// Frames at a time, at least as many as a player ever hands over.
const BLOCK: usize = 1024;
/// -144 dB. Anything quieter is silence.
const QUIET: f32 = 6.309_573e-8;
/// An echo may take this long to come back, in seconds.
const HOLD: u64 = 60;
/// Frames in one stereo float file, at most.
pub(super) const LONGEST: u64 = (u32::MAX as u64 - 128) / 8;

/// A stereo float file in the making, and what the timeline shows of it.
pub(super) struct Piece {
    pub file: tempfile::NamedTempFile,
    /// The other pairs of channels of a surround bus, each just as long.
    pub more: Vec<tempfile::NamedTempFile>,
    pub start: u64,
    pub parts: Vec<Range<u64>>,
    /// The sides differ.
    pub wide: bool,
}
struct Reel {
    piece: Piece,
    /// One for each pair of channels.
    writers: Vec<hound::WavWriter<BufWriter<File>>>,
    written: u64,
    /// Silence that only counts if sound follows, one pair after the other.
    pending: Vec<Frame>,
    /// Where the latest clip ends without its echoes.
    edge: u64,
}
impl Reel {
    /// A frame of all pairs of channels.
    fn write(&mut self, all: &[Frame]) -> Result<()> {
        if self.written == LONGEST {
            return Err("the render is too long for one WAV file".into());
        }
        for (writer, x) in self.writers.iter_mut().zip(all) {
            if !x[0].is_finite() || !x[1].is_finite() {
                return Err("the track is too loud to render".into());
            }
            self.piece.wide |= x[0].to_bits() != x[1].to_bits();
            writer.write_sample(x[0])?;
            writer.write_sample(x[1])?;
        }
        self.written += 1;
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        let mut pending = std::mem::take(&mut self.pending);
        let mut all = pending.chunks(self.writers.len());
        all.try_for_each(|all| self.write(all))?;
        pending.clear();
        self.pending = pending;
        Ok(())
    }
}
struct Tape<'a> {
    root: &'a Path,
    /// Pairs of channels.
    pairs: usize,
    rate: u32,
    whole: bool,
    /// Sound outside the clips counts too.
    loose: bool,
    /// Whatever comes first, the file begins with the session.
    from_start: bool,
    spans: Vec<Range<u64>>,
    next: usize,
    reel: Option<Reel>,
    done: Vec<Piece>,
}
impl Tape<'_> {
    fn open(&mut self, at: u64, end: u64) -> Result<()> {
        let (mut files, mut writers) = (vec![], vec![]);
        for _ in 0..self.pairs {
            let file = tempfile::NamedTempFile::new_in(self.root)?;
            let to = BufWriter::new(file.reopen()?);
            writers.push(hound::WavWriter::new(to, float(2, self.rate))?);
            files.push(file);
        }
        let more = files.split_off(1);
        self.reel = Some(Reel {
            piece: Piece {
                file: files.remove(0),
                more,
                start: at,
                parts: std::iter::once(at..end).collect(),
                wide: false,
            },
            writers,
            written: 0,
            pending: Vec::new(),
            edge: end,
        });
        Ok(())
    }
    fn close(&mut self) -> Result<()> {
        if let Some(reel) = self.reel.take() {
            for writer in reel.writers {
                writer.finalize()?;
            }
            self.done.push(reel.piece);
        }
        Ok(())
    }
    /// The next frame of the track, in all of its pairs. Frames arrive in order.
    fn take(&mut self, at: u64, x: &[Frame]) -> Result<()> {
        if let Some(span) = self.spans.get(self.next).filter(|s| s.start == at) {
            let end = span.end;
            self.next += 1;
            let near = u64::from(self.rate / 100);
            match &mut self.reel {
                None => self.open(at, end)?,
                Some(reel) => {
                    reel.flush()?;
                    let last = reel.piece.parts.last_mut().ok_or("empty render")?;
                    // Echoes that run into the next clip join the two.
                    let rings = last.end > reel.edge && at - last.end <= near;
                    if self.whole || rings {
                        last.end = end;
                    } else {
                        reel.piece.parts.push(at..end);
                    }
                    reel.edge = end;
                }
            }
        }
        // Unusable numbers are refused by the writer, not skipped here.
        let loud = |x: &f32| x.abs() >= QUIET || x.is_nan();
        let loud = x.iter().flatten().any(loud);
        let Some(reel) = &mut self.reel else {
            if self.loose && loud {
                let start = if self.from_start { 0 } else { at };
                self.open(start, at + 1)?;
                let reel = self.reel.as_mut().ok_or("empty render")?;
                reel.edge = at;
                let silence = vec![[0.; 2]; self.pairs];
                (start..at).try_for_each(|_| reel.write(&silence))?;
                reel.write(x)?;
            }
            return Ok(());
        };
        if at < reel.edge {
            return reel.write(x);
        }
        if loud {
            reel.flush()?;
            reel.write(x)?;
            reel.piece.parts.last_mut().ok_or("empty render")?.end = at + 1;
            return Ok(());
        }
        reel.pending.extend(x);
        if (reel.pending.len() / self.pairs) as u64 >= HOLD * u64::from(self.rate) {
            match self.whole {
                true => reel.flush()?,
                false => self.close()?,
            }
        }
        Ok(())
    }
}
pub(super) fn float(channels: u16, rate: u32) -> hound::WavSpec {
    hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    }
}

/// Cut a set of clips into neighbours at every start, without overlaps.
fn neighbours(mut spans: Vec<Range<u64>>) -> Vec<Range<u64>> {
    spans.retain(|s| !s.is_empty());
    spans.sort_unstable_by_key(|s| (s.start, s.end));
    let mut out = Vec::<Range<u64>>::new();
    for span in spans {
        match out.last_mut().filter(|last| span.start < last.end) {
            Some(last) if span.start == last.start => last.end = last.end.max(span.end),
            Some(last) => {
                let end = last.end.max(span.end);
                last.end = span.start;
                out.push(span.start..end);
            }
            None => out.push(span),
        }
    }
    out
}

impl Session {
    /// A track that has sound to render.
    pub(super) fn source(&self, i: usize) -> Result<&Track> {
        let track = self.tracks.get(i).ok_or("unknown track")?;
        if track.is_control() {
            return Err(format!("{} has no audio of its own", track.name).into());
        }
        if self.is_aside(i) {
            return Err(format!("the playlist {} is not showing", track.name).into());
        }
        if !self.is_active(i) {
            return Err(format!("{} is inactive", track.name).into());
        }
        Ok(track)
    }
    /// The track and everything that reaches it, through keys too if wanted.
    pub(super) fn feeding(&self, job: &Job, keys: bool) -> BTreeSet<usize> {
        let mut all = BTreeSet::from([job.track]);
        let mut open = vec![job.track];
        while let Some(to) = open.pop() {
            let target = &self.tracks[to];
            let bus = target.routing.auxiliary && !target.routing.frozen;
            let count = match to == job.track {
                true => job.inserts,
                false => target.inserts.len(),
            };
            let heard = &target.inserts[..count];
            for (i, t) in self.tracks.iter().enumerate() {
                let sends = t.routing.sends.iter().any(|s| s.bus == target.name);
                let feeds = bus && (sends || t.routing.output.as_ref() == Some(&target.name));
                let mut wanted = heard.iter().filter_map(|i| i.key.as_ref());
                let key = keys && wanted.any(|k| t.answers_to(k));
                if (feeds || key) && all.insert(i) {
                    open.push(i);
                }
            }
        }
        all
    }
    /// The same tracks in the same places, with only this one going to the
    /// master and nothing playing that does not reach it.
    fn alone(&self, job: &Job, later: i64) -> Result<Self> {
        // What a track prints does not depend on where it goes.
        let mut doc = self.heard_strips()?.into_owned();
        let own = &self.tracks[job.track];
        // The strip as it is rendered, with its fader and its mute or without.
        let mut line = own.clone();
        line.rest();
        line.routing.sends.clear();
        line.coalesce_trim()?;
        line.mute = line.stays_mute() && job.mute;
        let mut made = automation::Products::default();
        if job.masters {
            self.apply(&mut line, &self.masters(job.track), &mut made)?;
            if self.is_led_mute(job.track) && job.mute {
                (line.mute, line.mute_points) = (true, Default::default());
            }
            // This strip is only for the file, so it takes them in any mode.
            let led = match (job.mute, job.switched) {
                (true, _) if !line.stays_mute() => self.led_mutes(job.track),
                (false, true) => self.led_moves(job.track),
                _ => Default::default(),
            };
            if !led.is_empty() {
                line.mute_points = automation::any_mute(&[&line.mute_points, &led]);
            }
        }
        if !job.volume {
            (line.gain, line.gain_points) = (1., Default::default());
        }
        if !job.mute && !job.switched {
            line.mute_points = Default::default();
        }
        line.stay_open();
        line.fold_mutes(self.sample_rate, false, &mut made)?;
        let track = &mut doc.tracks[job.track];
        track.mute = line.mute;
        (track.gain, track.gain_points) = (line.gain, line.gain_points);
        // Folders, groups and masters have done their part.
        *doc.grouping = Grouping {
            saturation: self.grouping.saturation,
            uncompensated: self.grouping.uncompensated,
            ..Grouping::default()
        };
        for (i, t) in doc.tracks.iter_mut().enumerate() {
            *t.props = TrackProps {
                saturation: t.props.saturation,
                inactive: !self.is_active(i),
                delay: t.props.delay,
                // What plays into a surround bus stands among its speakers.
                surround: t.props.surround.take(),
                ..TrackProps::default()
            };
            if self.is_aside(i) {
                // It is a silent track here, which no key input may take for another.
                t.name.clear();
            }
        }
        if doc.tracks[job.track]
            .frozen
            .as_ref()
            .is_some_and(|f| f.inserts > job.inserts)
        {
            doc.tracks[job.track].frozen = None;
        }
        // The rendered lane is awake, the others sleep as they do in playback.
        doc.tracks[job.track].take = None;
        doc.tracks[job.track].routing.shut = false;
        doc.tracks[job.track].routing.exact = job.exact;
        let asleep = takes::asleep(&doc.tracks);
        for (t, _) in doc.tracks.iter_mut().zip(asleep).filter(|(_, a)| *a) {
            t.inserts.clear();
            t.clips.clear();
            t.frozen = None;
        }
        let end = self.heard_end(later)?;
        // It goes straight to the master, which frozen audio has to know.
        doc.tracks[job.track].routing.output = None;
        doc.tracks[job.track].routing.sends.clear();
        let mut doc = doc.played()?.into_owned();
        doc.minimum_frames = Some(end);
        doc.locations.clear();
        let mut needed = doc.feeding(job, true);
        if job.split {
            let feeds = doc
                .split_feeds(job.track, &needed)
                .ok_or("input routes changed during delay split")?;
            needed.retain(|i| {
                feeds
                    .get(i)
                    .is_none_or(|offset| *offset == job.input_offset)
            });
        }
        let taken = |name: &str| doc.tracks.iter().any(|t| t.name == name);
        let mut names = (0..).map(|n| format!("elsewhere {n}"));
        let nowhere = names.find(|n| !taken(n)).ok_or("no name left")?;
        let buses = needed.iter().map(|&i| &doc.tracks[i]);
        let buses = buses.filter(|t| t.routing.auxiliary);
        let buses = buses.map(|t| t.name.clone()).collect::<BTreeSet<_>>();
        for (i, t) in doc.tracks.iter_mut().enumerate() {
            t.take = None;
            if t.routing.shut && i != job.track {
                // Without its take it would be a track that is only muted.
                t.clips.clear();
                t.routing.sends.clear();
            }
            if i == job.track {
                // All of a surround bus is wanted, and two channels as they are.
                t.routing.pair = None;
                t.routing.apart = t.routing.wide.map(|_| MOST_OUTPUTS);
                // A partial commit leaves post saturation behind the remaining
                // slots on the new track. Freeze always leaves that stage live.
                if !t.props.saturation.pre && (job.freezing || job.inserts < t.inserts.len()) {
                    t.props.saturation.bypass = true;
                }
                t.inserts.truncate(job.inserts);
                if !job.pan {
                    (t.balance, t.pan, t.pan_points) = (0., None, Default::default());
                }
                continue;
            }
            if job.split || needed.contains(&i) && job.input_offset != 0 {
                t.props.delay.offset = 0;
            }
            if !needed.contains(&i) {
                t.routing.wide = None;
                t.props.saturation.bypass = true;
                t.clips.clear();
                t.inserts.clear();
                if let Some(midi) = &mut t.midi {
                    // The tempo may be on any track.
                    midi.hush();
                }
            }
            t.routing.sends.retain(|s| buses.contains(&s.bus));
            if t.routing.output.as_ref().is_none_or(|o| !buses.contains(o)) {
                t.routing.output = Some(nowhere.clone());
            }
        }
        let mut nowhere = Track::auxiliary(nowhere);
        nowhere.mute = true;
        doc.tracks.push(nowhere);
        // Nothing goes there any more, so their names are free.
        doc.outputs.clear();
        Ok(doc)
    }
    /// Where the clips of one track play, its notes counting as one clip.
    /// For one piece, the silence inside clip groups counts as well.
    fn clip_spans(&self, i: usize, notes: &[Range<u64>], whole: bool) -> Vec<Range<u64>> {
        let track = &self.tracks[i];
        let layers = clips::Layers::new(&track.clips);
        let sounds = |c: &&Clip| !c.muted && !c.holds_notes();
        let heard = track.clips.iter().enumerate();
        let heard = heard.filter(|(_, c)| sounds(c));
        let mut spans = heard
            .flat_map(|(n, _)| layers.audible(n))
            .collect::<Vec<_>>();
        if whole {
            spans.extend(track.clips.iter().filter(sounds).map(Clip::span));
        }
        let first = notes.iter().map(|n| n.start).min();
        let last = notes.iter().map(|n| n.end).max();
        spans.extend(first.zip(last).map(|(from, to)| from..to));
        spans
    }
    fn spans(&self, job: &Job, later: i64) -> Result<Vec<Range<u64>>> {
        if job.detect {
            return Ok(vec![]);
        }
        let notes = self.note_places(later)?;
        let sources = self.feeding(job, false);
        let sources = sources.into_iter();
        let shut = takes::shut(&self.tracks);
        let ahead = |t: &Track| t.routing.sends.iter().any(|s| s.pre_fader);
        let heard = sources.filter(|&i| {
            let track = &self.tracks[i];
            i == job.track || !shut[i] && (!track.stays_mute() || ahead(track))
        });
        let spans = heard.flat_map(|i| self.clip_spans(i, &notes[i], job.whole));
        let spans = spans.collect();
        let mut spans = neighbours(spans);
        if let Some(range) = &job.range {
            for span in &mut spans {
                *span = span.start.max(range.start)..span.end.min(range.end);
            }
            spans.retain(|s| !s.is_empty());
            // The selection has the first and the last word.
            match spans.first_mut() {
                Some(first) => first.start = range.start,
                None => spans.push(range.clone()),
            }
            if let Some(last) = spans.last_mut() {
                last.end = range.end;
            }
        }
        if (job.whole || job.from_start)
            && let (Some(first), Some(last)) = (spans.first(), spans.last())
        {
            let start = if job.from_start { 0 } else { first.start };
            spans = std::iter::once(start..last.end).collect();
        }
        Ok(spans)
    }
    /// Play one track on its own into files under `root`. What an advance brought ahead
    /// of the session comes along, and all pieces are later by the frames returned.
    pub(super) fn print_track(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        job: &Job,
        root: &Path,
        progress: impl Fn(f32) -> Result<()>,
    ) -> Result<(Vec<Piece>, u64)> {
        let own = self.hosted(pool, plugins::Use::Print);
        whole(None, || own.track_once(project, pool, job, root, &progress))
    }
    fn track_once(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        job: &Job,
        root: &Path,
        progress: &impl Fn(f32) -> Result<()>,
    ) -> Result<(Vec<Piece>, u64)> {
        let doc = self.alone(job, pool.midi_offset)?;
        let spans = doc.spans(job, pool.midi_offset)?;
        let track = &doc.tracks[job.track];
        let pairs = track.routing.wide.map_or(1, |w| w.speakers().len() / 2);
        // Where each pair of a surround bus leaves.
        let exits = (0..pairs).filter(|_| track.routing.wide.is_some());
        let exits = exits.map(|k| MOST_OUTPUTS + (k + 1) * surround::PAIRS);
        let exits = exits.collect::<Vec<_>>();
        // Read all the exits, even when only the front is expected to
        // remain. Never silently discard a signal from any other channel.
        let printed = self.pairs_of(job);
        let mut tape = Tape {
            root,
            pairs: printed,
            rate: doc.sample_rate,
            whole: job.whole,
            // Plug-ins can sound without a clip to play.
            loose: job.range.is_none()
                && (track.routing.auxiliary
                    || track.midi.is_some()
                    || !track.inserts.is_empty()
                    || doc.grouping.saturation.active(track)),
            from_start: job.from_start,
            spans,
            next: 0,
            reel: None,
            done: vec![],
        };
        if tape.spans.is_empty() && !tape.loose {
            return Ok((vec![], 0));
        }
        progress(0.)?;
        let mut player = doc.audition(project, pool)?;
        player.silence();
        player.whole = job.range.is_none();
        if !exits.is_empty() {
            player.open_outputs(BLOCK);
        }
        let end = match &job.range {
            Some(range) => range.end,
            None => player.end() + player.tail(),
        };
        let begin = job.range.as_ref().map_or(0, |r| r.start);
        // The offset of a bus can bring back what comes ahead of the session.
        let early = match job.exact && begin == 0 && track.routing.auxiliary {
            true => player.latency() as u64,
            false => 0,
        };
        if early > 0 {
            tape.loose = true;
            for span in &mut tape.spans {
                *span = span.start + early..span.end + early;
            }
        }
        let end = end.checked_add(early).ok_or("timeline overflow")?;
        player.early = early;
        // What came before still sounds in the plug-ins, so they hear it all.
        let first = tape.spans.first().map_or(0, |s| s.start);
        let from = if player.processed() { 0 } else { first };
        let all = (end - from).max(1) as f32;
        let mut frame = vec![[0.; 2]; pairs];
        // Without echoes there is only silence behind the end of the session.
        let sounds = match job.range.is_none() || player.processed() {
            true => end,
            false => end.min(player.end() + early).max(from),
        };
        if from < sounds {
            player.blocks_beside(
                from..sounds,
                |_| Ok(()),
                |start, frames, player| {
                    progress((start - from) as f32 / all)?;
                    for (n, (at, x)) in (start..).zip(frames).enumerate() {
                        if at < begin {
                            continue;
                        }
                        frame[0] = *x;
                        for (x, exit) in frame.iter_mut().zip(&exits) {
                            let mut all = player.outputs(frames.len());
                            let own = all.find(|o| o.0 == *exit).map(|o| o.1[n]);
                            *x = own.ok_or("a pair of channels is missing")?;
                        }
                        if frame[printed..].iter().any(|pair| *pair != [0.;2]) {
                            return Err("Audio remains outside the front pair. Use Bounce Mix for all channels.".into());
                        }
                        tape.take(at, &frame[..printed])?;
                    }
                    Ok(())
                },
            )?;
        }
        let silence = vec![[0.; 2]; printed];
        for at in sounds.max(begin)..end {
            if at.is_multiple_of(BLOCK as u64) {
                progress((at - from) as f32 / all)?;
            }
            tape.take(at, &silence)?;
        }
        tape.close()?;
        let first = tape.done.iter().map(|p| p.start).min();
        let lead = first.map_or(0, |first| early.saturating_sub(first));
        for piece in &mut tape.done {
            let place = |at: u64| at + lead - early;
            piece.start = place(piece.start);
            for part in &mut piece.parts {
                *part = place(part.start)..place(part.end);
            }
        }
        Ok((tape.done, lead))
    }
    /// How many pairs of channels this job writes.
    pub(super) fn pairs_of(&self, job: &Job) -> usize {
        let wide = self.tracks[job.track]
            .routing
            .wide
            .filter(|_| !job.front_only);
        wide.map_or(1, |w| w.speakers().len() / 2)
    }
    /// Render tracks into new float files. None of them shows before all are
    /// done.
    pub(super) fn render(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        jobs: &[Job],
        root: &Path,
        suffix: &str,
        (reserved, watch): (&Reserved, &Watch),
    ) -> Result<Rendered> {
        std::fs::create_dir_all(root)?;
        // As the names that undo needs are written.
        let root = &root.canonicalize()?;
        let home = parent(project).canonicalize()?;
        let count = jobs.len() as f32;
        let mut ready = Vec::new();
        let mut leads = Vec::new();
        for (n, job) in jobs.iter().enumerate() {
            let progress = |share: f32| watch.reach((n as f32 + share) / count);
            let (pieces, lead) = self.print_track(project, pool, job, root, progress)?;
            leads.push(lead);
            for mut piece in pieces {
                let (start, parts) = (piece.start, piece.parts.clone());
                let more = std::mem::take(&mut piece.more);
                let mode = match piece.wide || job.pan || job.front_only || !more.is_empty() {
                    true => Mode::Stereo,
                    false => Mode::Left,
                };
                let first = piece.encode(root, self.sample_rate, mode, watch)?;
                for (k, file) in std::iter::once(first).chain(more).enumerate() {
                    file.as_file().sync_all()?;
                    let sha256 = watch.hash(file.path())?;
                    ready.push(((n, k), file, sha256, start, parts.clone()));
                }
            }
        }
        watch.reach(1.)?;
        let mut out = Rendered {
            clips: (jobs.iter().zip(leads))
                .map(|(job, lead)| (vec![vec![]; self.pairs_of(job)], lead))
                .collect(),
            files: Vec::new(),
        };
        for ((n, k), file, sha256, start, parts) in ready {
            let track = &self.tracks[jobs[n].track];
            let name = match track.routing.wide.filter(|_| !jobs[n].front_only) {
                Some(wide) => format!("{}-{suffix} {}", track.name, wide.pair_name(k)),
                None => format!("{}-{suffix}", track.name),
            };
            let file = match keep(file, root, &name, (reserved, watch)) {
                Ok(file) => file,
                Err(e) => return Err(discard(&out.files, e)),
            };
            out.clips[n].0[k].extend(parts.into_iter().map(|part| Clip {
                muted: false,
                sha256: Some(sha256.clone()),
                media: portable_path(&file, &home),
                right: None,
                start: part.start,
                offset: part.start - start,
                frames: part.end - part.start,
                gain: 1.,
                fades: None,
                props: Default::default(),
            }));
            out.files.push(file);
        }
        Ok(out)
    }
}
/// The clips of each job, for each pair of its channels, how much later they are than their sound was, and the files
/// they play.
pub(super) struct Rendered {
    pub clips: Vec<(Vec<Vec<Clip>>, u64)>,
    pub files: Vec<NewFile>,
}

/// What a file takes from both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Stereo,
    Left,
    Right,
    Sum,
    /// What an output with one channel plays.
    Mean,
}
/// Size of the samples in a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Depth {
    #[serde(rename = "16")]
    Int16,
    #[serde(rename = "24")]
    Int24,
    #[default]
    #[serde(rename = "32f")]
    Float,
}
impl Depth {
    pub const ALL: [Self; 3] = [Self::Int16, Self::Int24, Self::Float];

    pub(super) fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    /// Of one sample.
    pub fn bytes(self) -> u32 {
        match self {
            Self::Int16 => 2,
            Self::Int24 => 3,
            Self::Float => 4,
        }
    }
    /// A sample as an integer, without dither and limited to full scale. None
    /// in float.
    pub fn whole(self, x: f32) -> Option<i32> {
        if self == Self::Float {
            return None;
        }
        let full = f64::from(1u32 << (8 * self.bytes() - 1));
        Some((f64::from(x) * full).round().clamp(-full, full - 1.) as i32)
    }
}
impl Piece {
    pub fn encode(
        self,
        root: &Path,
        rate: u32,
        mode: Mode,
        watch: &Watch,
    ) -> Result<tempfile::NamedTempFile> {
        if mode == Mode::Stereo {
            return Ok(self.file);
        }
        self.copy(root, rate, mode, Depth::Float, watch)
    }
    /// Another file with these samples.
    pub fn copy(
        &self,
        root: &Path,
        rate: u32,
        mode: Mode,
        depth: Depth,
        watch: &Watch,
    ) -> Result<tempfile::NamedTempFile> {
        let file = tempfile::NamedTempFile::new_in(root)?;
        let channels = if mode == Mode::Stereo { 2 } else { 1 };
        let mut spec = float(channels, rate);
        if depth != Depth::Float {
            spec.bits_per_sample = 8 * depth.bytes() as u16;
            spec.sample_format = hound::SampleFormat::Int;
        }
        let mut writer = hound::WavWriter::new(BufWriter::new(file.reopen()?), spec)?;
        let mut put = |x: f32| match depth.whole(x) {
            Some(n) => writer.write_sample(n),
            None => writer.write_sample(x),
        };
        let mut reader = hound::WavReader::open(self.file.path())?;
        let mut samples = reader.samples::<f32>();
        let mut count = 0u32;
        while let Some(left) = samples.next() {
            count = count.wrapping_add(1);
            if count.is_multiple_of(1 << 16) {
                watch.go_on()?;
            }
            let (left, right) = (left?, samples.next().ok_or("odd render")??);
            match mode {
                Mode::Stereo => {
                    put(left)?;
                    put(right)?;
                }
                Mode::Left => put(left)?,
                Mode::Right => put(right)?,
                // Both sides at -3 dB reach full scale together.
                Mode::Sum => put((left + right) * std::f32::consts::FRAC_1_SQRT_2)?,
                Mode::Mean => put((left + right) * 0.5)?,
            }
        }
        writer.finalize()?;
        Ok(file)
    }
}

pub(super) fn ending(flac: bool) -> &'static str {
    if flac { "flac" } else { "wav" }
}
pub(super) fn paths(folder: &Path, name: &str, ending: &str) -> [PathBuf; 3] {
    ["", ".L", ".R"].map(|side| folder.join(format!("{name}{side}.{ending}")))
}
pub(super) fn claim(path: &Path, reserved: &Reserved) -> Result<()> {
    if path.file_name().is_some_and(|n| n.len() > 255) {
        return Err(LONG.into());
    }
    if path.symlink_metadata().is_ok() {
        return Err(format!("{} already exists", path.display()).into());
    }
    if reserved.contains(&editor::whole(path)) {
        return Err(format!("{} is still needed by this session", path.display()).into());
    }
    Ok(())
}
/// A name that a user chose for files.
pub fn base(name: &str) -> Result<&str> {
    let base = name.trim();
    let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    if base.is_empty() || base.starts_with('.') || base.contains(odd) {
        return Err("this name cannot be used for a file".into());
    }
    if base.len() > LONGEST_NAME {
        return Err(LONG.into());
    }
    Ok(base)
}
const LONG: &str = "this name is too long for a file";
/// Bytes of a file name, with room for the longest ending.
const LONGEST_NAME: usize = 255 - ".L.wav".len();
/// The chosen name with what the file is of and its number. What it is of is cut
/// short where the whole would be too long.
pub(super) fn labeled(base: &str, labels: [&str; 2], number: usize) -> Result<String> {
    let cut = |text: &str, most: usize| {
        let ends = text.char_indices().map(|(at, c)| at + c.len_utf8());
        let end = ends.take_while(|end| *end <= most).last();
        text[..end.unwrap_or(0)].trim_end().to_owned()
    };
    let number = format!("_{number}");
    let [first, second] = labels;
    // Each label that there is has a separator, and keeps its first character.
    let least = |l: &str| l.chars().next().map_or(0, char::len_utf8);
    let lines = labels.iter().filter(|l| !l.is_empty()).count();
    let room = LONGEST_NAME.checked_sub(base.len() + lines + number.len());
    let room = room.filter(|r| *r >= least(first) + least(second));
    let room = room.ok_or(LONG)?;
    let most = room.saturating_sub(second.len()).max(room / 2);
    let first = cut(first, most.clamp(least(first), room - least(second)));
    let second = cut(second, room - first.len());
    let labels = [first, second].into_iter().filter(|l| !l.is_empty());
    let labels = labels.map(|l| format!("_{l}")).collect::<String>();
    Ok(format!("{base}{labels}{number}"))
}
/// Put finished files in their places, all of them or none. They can be many, so
/// none is open meanwhile. Each one tells
/// whether the next is the right side of the same sound.
pub(super) fn publish_all(
    ready: Vec<(tempfile::TempPath, PathBuf, bool)>,
    watch: &Watch,
) -> Result<Vec<NewFile>> {
    let mut files = Vec::new();
    for (file, path, halved) in ready {
        let made = watch.go_on().and_then(|()| {
            let made = NewFile::publish_closed(file, path.clone());
            Ok(made.map_err(|e| format!("{}: {}", path.display(), e.error))?)
        });
        match made {
            Ok(made) => files.push(NewFile { halved, ..made }),
            Err(e) => return Err(discard(&files, e)),
        }
    }
    Ok(files)
}

/// Characters every system takes in a file name.
pub(super) fn safe(name: &str) -> String {
    let safe = |c: char| match c.is_alphanumeric() || " -_".contains(c) {
        true => c,
        false => '_',
    };
    let name = name.chars().take(80).map(safe).collect::<String>();
    match name.trim() {
        "" => "Audio".into(),
        name => name.into(),
    }
}
/// A file that was just made. It tells itself from any other that takes its
/// place later.
#[derive(Clone, Debug)]
pub struct NewFile {
    path: PathBuf,
    id: Option<Arc<Id>>,
    /// The next file made with it is the right side of the same sound.
    pub(super) halved: bool,
}
/// Kept open where it can be, so that no other file can get the same identity.
#[derive(Debug)]
struct Id {
    handle: Option<same_file::Handle>,
    mark: Mark,
    length: u64,
    changed: SystemTime,
}
/// What tells a file from others while nobody has it open: when it was made, and
/// where the disk has it, if the system says so.
type Mark = (Option<SystemTime>, Option<(u64, u64)>);
pub(super) fn mark(now: &std::fs::Metadata, path: &Path) -> Mark {
    #[cfg(unix)]
    let place = Some({
        use std::os::unix::fs::MetadataExt;
        (now.dev(), now.ino())
    });
    #[cfg(windows)]
    let place = File::open(path)
        .and_then(winapi_util::file::information)
        .ok()
        .map(|i| (i.volume_serial_number(), i.file_index()));
    #[cfg(not(windows))]
    let _ = path;
    (now.created().ok(), place)
}
impl Id {
    fn closed(now: &std::fs::Metadata, path: &Path) -> Result<Self> {
        Ok(Self {
            handle: None,
            mark: mark(now, path),
            length: now.len(),
            changed: now.modified()?,
        })
    }
    fn of(file: File, path: &Path) -> Result<Self> {
        let now = file.metadata()?;
        let own = Self::closed(&now, path)?;
        Ok(Self {
            handle: Some(same_file::Handle::from_file(file)?),
            ..own
        })
    }
    /// The same file, and nobody has written to it.
    fn is(&self, path: &Path) -> Result<bool> {
        let now = path.symlink_metadata()?;
        if !now.is_file() {
            return Ok(false);
        }
        let own = mark(&now, path);
        // Without a place on the disk it could be any other.
        let same = own.1.is_some()
            && (now.len(), now.modified()?) == (self.length, self.changed)
            && own == self.mark;
        Ok(same
            && match &self.handle {
                Some(own) => same_file::Handle::from_path(path)? == *own,
                None => true,
            })
    }
}
/// A file as it was at one moment.
#[derive(Debug)]
pub struct Noted(PathBuf, Id);
impl Noted {
    pub fn now(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let id = Id::closed(&path.symlink_metadata()?, &path)?;
        Ok(Self(path, id))
    }
    /// An error that names it if it is another one by now, or was written to.
    pub fn check(&self) -> Result<()> {
        match self.1.is(&self.0).unwrap_or(false) {
            true => Ok(()),
            false => Err(format!("{} was changed meanwhile", self.0.display()).into()),
        }
    }
}
impl std::ops::Deref for NewFile {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}
impl AsRef<Path> for NewFile {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}
impl PartialEq<PathBuf> for NewFile {
    fn eq(&self, path: &PathBuf) -> bool {
        self.path == *path
    }
}
impl NewFile {
    /// A file that was just made there, still open.
    pub fn made(path: PathBuf, file: Option<File>) -> Self {
        let id = file.and_then(|f| Id::of(f, &path).ok()).map(Arc::new);
        Self {
            path,
            id,
            halved: false,
        }
    }
    /// Move a finished file to this path, unless there is one.
    pub(super) fn publish(
        file: tempfile::NamedTempFile,
        path: PathBuf,
    ) -> std::result::Result<Self, tempfile::PersistError> {
        let file = file.persist_noclobber(&path)?;
        let id = Id::of(file, &path).ok().map(Arc::new);
        Ok(Self {
            path,
            id,
            halved: false,
        })
    }
    /// The same with one that is closed, and stays so.
    fn publish_closed(
        file: tempfile::TempPath,
        path: PathBuf,
    ) -> std::result::Result<Self, tempfile::PathPersistError> {
        // Moving changes none of it.
        let now = file.metadata().ok();
        let id = now.and_then(|now| Id::closed(&now, &file).ok());
        let id = id.map(Arc::new);
        file.persist_noclobber(&path)?;
        Ok(Self {
            path,
            id,
            halved: false,
        })
    }
    /// Why it is still there, if it is.
    fn remove(&self) -> Option<String> {
        let gone = self.path.symlink_metadata();
        if gone.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            return None;
        }
        let shown = self.path.display();
        match self.ours(&self.path) {
            true => self.take_away().err().map(|e| e.to_string()),
            false => Some(format!("{shown} was changed meanwhile and stays")),
        }
    }
    /// Whether this is still that file, and nobody has written to it.
    pub fn ours(&self, path: &Path) -> bool {
        let id = self.id.as_ref();
        id.is_some_and(|id| id.is(path).unwrap_or(false))
    }
    /// Another file can take the place at any moment, so this one is moved to
    /// where nobody else looks before it is known to be the right one.
    fn take_away(&self) -> Result<()> {
        let shown = self.path.display();
        let failed = |e: std::io::Error| format!("Could not remove {shown} ({e})");
        let aside = tempfile::Builder::new()
            .prefix(".brotools-")
            .tempdir_in(parent(&self.path))
            .map_err(failed)?;
        // It may hold the only copy of a file, so it never cleans itself up.
        let aside = aside.keep();
        let name = self.path.file_name().unwrap_or_default();
        let moved = aside.join(name);
        let done = match std::fs::rename(&self.path, &moved) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(failed(e).into()),
            Ok(()) if self.ours(&moved) => std::fs::remove_file(&moved).map_err(|e| {
                let place = moved.display();
                format!("Could not remove {place} ({e})").into()
            }),
            Ok(()) => Err(match put_back(&moved, &self.path) {
                Ok(()) => format!("{shown} was changed meanwhile and stays").into(),
                Err(e) => {
                    let place = moved.display();
                    format!("{shown} was changed meanwhile and is now {place} ({e})").into()
                }
            }),
        };
        // Only an empty one goes.
        let _ = std::fs::remove_dir(&aside);
        done
    }
}
/// Move a file, unless there is another one by now.
fn put_back(from: &Path, to: &Path) -> Result<()> {
    let back = tempfile::TempPath::try_from_path(from)?;
    match back.persist_noclobber(to) {
        Ok(()) => Ok(()),
        Err(e) => {
            e.path.keep()?;
            Err(e.error.into())
        }
    }
}
/// Publish a finished file under the first free name.
pub(super) fn keep(
    mut file: tempfile::NamedTempFile,
    root: &Path,
    name: &str,
    (reserved, watch): (&Reserved, &Watch),
) -> Result<NewFile> {
    let name = safe(name);
    for n in 1..100_000 {
        watch.go_on()?;
        let path = root.join(format!("{name}-{n:02}.wav"));
        if reserved.contains(&path) {
            continue;
        }
        match NewFile::publish(file, path) {
            Ok(made) => return Ok(made),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
            Err(e) => return Err(e.error.into()),
        }
    }
    Err("no free file name".into())
}
/// Remove files that were just made and that nothing refers to, because of this
/// error. It also names those that stay.
pub fn discard(files: &[NewFile], error: Box<dyn std::error::Error>) -> Box<dyn std::error::Error> {
    match files.iter().filter_map(NewFile::remove).collect::<Vec<_>>() {
        left if left.is_empty() => error,
        left => format!("{error}. {}", left.join(". ")).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_only_refuses_a_late_height_sample() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let project = dir.path().join("Room.brotools");
        let path = dir.path().join("source.wav");
        let mut wave = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for _ in 0..2 * BLOCK {
            wave.write_sample(0f32)?;
        }
        wave.write_sample(0.25f32)?;
        wave.finalize()?;
        let mut doc = Session::stems(&project, &[path])?;
        let mut bus = Track::auxiliary("Bed".into());
        bus.routing.wide = Some(Layout::Dome);
        doc.tracks[0].routing.output = Some(bus.name.clone());
        doc.tracks[0].props.surround = Some(Box::new(Surround {
            at: Layout::Dome.speakers()[11].position().unwrap(),
            width: 0.,
            ..Default::default()
        }));
        doc.tracks.push(bus);
        // Deliberately bypass the eligibility check. Even a bad render plan
        // must not throw away the signal on the last height channel.
        let job = Job {
            front_only: true,
            whole: true,
            ..Job::new(1, 0)
        };
        let result = doc.print_track(
            &project,
            &mut MediaPool::default(),
            &job,
            dir.path(),
            |_| Ok(()),
        );
        let error = result.err().expect("accepted a non-silent height pair");
        assert!(
            error.to_string().contains("outside the front pair"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn a_file_that_comes_in_the_last_moment_is_put_back() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("a.wav");
        let make = || -> Result<NewFile> {
            let mut file = tempfile::NamedTempFile::new_in(dir.path())?;
            file.write_all(b"ours")?;
            Ok(NewFile::publish(file, path.clone())?)
        };
        let names = || {
            let all = std::fs::read_dir(dir.path()).unwrap();
            all.map(|f| f.unwrap().file_name()).collect::<Vec<_>>()
        };
        let made = make()?;
        // As long and as old, but not the same.
        std::fs::remove_file(&path)?;
        std::fs::write(&path, b"them")?;
        let changed = made.id.as_ref().unwrap().changed;
        File::options()
            .write(true)
            .open(&path)?
            .set_modified(changed)?;
        assert!(made.remove().unwrap().ends_with("stays"));
        // The same after the last look.
        assert!(made.take_away().unwrap_err().to_string().ends_with("stays"));
        assert_eq!(std::fs::read(&path)?, b"them");
        assert_eq!(names(), ["a.wav"]);
        std::fs::remove_file(&path)?;
        let made = make()?;
        assert!(made.remove().is_none() && names().is_empty());
        assert!(made.remove().is_none() && made.take_away().is_ok());
        assert!(names().is_empty());
        Ok(())
    }

    #[test]
    fn inactive_tracks_stay_inactive_in_a_render() -> Result<()> {
        let mut doc = Session {
            version: 1,
            locations: vec![],
            minimum_frames: Some(100),
            sample_rate: 48_000,
            tracks: ["A", "B", "C"].map(Track::blank).into(),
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
        };
        // One by itself, the other through its folder.
        doc.set_active(&BTreeSet::from([1]), false)?;
        let folder = doc.move_to_new_folder(&BTreeSet::from([2]), "F", false, false)?;
        doc.set_active(&BTreeSet::from([folder]), false)?;
        let alone = doc.alone(&Job::new(0, 0), 0)?;
        let active = (0..doc.tracks.len()).filter(|&i| alone.is_active(i));
        assert_eq!(active.collect::<Vec<_>>(), [0]);
        Ok(())
    }
}
