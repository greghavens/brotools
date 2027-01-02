//! Tracks made from the sound of others, and tracks written to files.
use super::*;
use render::{Depth, Job, Mode, Watch};
use std::{collections::BTreeSet, ops::Range};

/// What becomes of a track once its sound is on another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    HideInactive,
    Inactive,
    Mute,
    Delete,
    #[default]
    Keep,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub tracks: BTreeSet<usize>,
    /// The last insert to go through, or all of them.
    pub up_to: Option<usize>,
    /// Exactly this time, instead of the whole tracks.
    pub range: Option<Range<u64>>,
    pub consolidate: bool,
    /// Fader, its automation and the mute.
    pub volume: bool,
    pub pan: bool,
    pub sends: bool,
    /// Without them the new tracks keep the level their VCA masters gave.
    pub groups: bool,
    /// Together behind the last source, instead of each behind its own.
    pub after_last: bool,
    pub source: Source,
}
/// The new tracks and the files they play.
#[derive(Debug, Default)]
pub struct Committed {
    pub tracks: BTreeSet<usize>,
    pub files: Vec<NewFile>,
    /// Those files for the Clip List.
    pub clips: Vec<Clip>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Interleaved,
    MultipleMono,
    /// Both sides summed.
    Mono,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Bounce {
    pub tracks: BTreeSet<usize>,
    pub range: Option<Range<u64>>,
    pub volume: bool,
    pub pan: bool,
    pub name: String,
    pub folder: PathBuf,
    pub format: Format,
    pub depth: Depth,
    /// As FLAC, in 16 or 24 bits.
    pub flac: bool,
}

struct LiveBus<'a> {
    original: &'a Track,
    inputs: Vec<usize>,
}

enum Print<'a> {
    Normal,
    Split(BTreeSet<i64>, Option<LiveBus<'a>>),
    Stereo,
}
impl Track {
    fn folds_to_stereo(&self, rate: u32) -> bool {
        if self.frozen.is_some() || plugins::check_wide(self, rate).is_err() {
            return false;
        }
        // The stereo rack sums and clears all remaining pairs before
        // running its first slot, even during a Down Mixer bypass fade.
        // Without that rack, the last wide slot must always do the fold.
        let wide = self.wide_slots(rate);
        wide.len() < self.inserts.len()
            || wide.last().is_some_and(|slot| {
                slot.plugin == "fold"
                    && slot.foreign.is_none()
                    && slot.outside.is_none()
                    && slot.hardware.is_none()
                    && !slot.bypass
                    && slot
                        .moves
                        .get(plugins::BYPASS)
                        .is_none_or(|line| line.is_empty())
            })
    }

    /// One immediate destination shared by the strip and its taps.
    fn print_destination(&self) -> Option<&String> {
        self.routing
            .output
            .as_ref()
            .or_else(|| self.routing.sends.first().map(|s| &s.bus))
    }

    fn simple_split_feed(&self) -> bool {
        if self.kind() == Kind::Audio && self.inserts.is_empty() && self.routing.sends.is_empty() {
            return !self.clips.is_empty();
        }
        let allowed = match self.kind() {
            Kind::Audio => !self.clips.is_empty() && self.only_static_gains(),
            Kind::Auxiliary => {
                self.clips.is_empty()
                    && self.midi.is_none()
                    && self.only_static_gains()
                    && self.pan.is_none_or(|p| p.right.is_some())
                    && self.routing.output.is_some()
                    && self.routing.wide.is_none()
            }
            _ => false,
        };
        let Some(parent) = self.print_destination() else {
            return false;
        };
        // Every tap must reach the same immediate destination. A separate
        // dry master route is diverted in the render copy.
        self.routing.sends.iter().all(|send| {
            &send.bus == parent
                && !send.rides()
                && send.surround.is_none()
                && send.still.is_none()
                && send.suspended.is_empty()
        }) && allowed
            && self.routing.pair.is_none()
            && self.take.is_none()
            && self.props.groups.is_empty()
            && self.props.within.is_none()
            && self.props.elastic.is_none()
            && self.input.is_none()
            && !self.props.input_only.0
    }
    /// A strip of its own that keeps what the render left out.
    fn committed(&self, name: String, options: &Commit, inserts: usize, clips: Vec<Clip>) -> Self {
        let mut track = self.clone();
        track.name = name;
        (track.origin, track.take, track.midi, track.frozen) = (None, None, None, None);
        track.props.playlist = None;
        track.clips = clips;
        track.inserts.drain(..inserts);
        track.routing.auxiliary = false;
        track.props.mark = Mark::default();
        track.props.folder = None;
        if options.volume {
            track.set_trim_points(Default::default());
            (track.gain, track.gain_points) = (1., Default::default());
            (track.mute, track.mute_points) = (false, Default::default());
            if let Some(still) = &mut track.props.automation.still {
                still.gain = 1.;
            }
        }
        let mono = self.pan.is_some_and(|p| p.right.is_none());
        track.keep_sends(|send| {
            // Their place ahead of the fader, or beside the pan, is gone.
            let moved =
                options.volume && send.pre_fader || options.pan && mono && send.pan.is_some();
            options.sends && !moved
        });
        if options.pan {
            (track.balance, track.pan_points) = (0., Default::default());
            track.pan = self.pan.map(|p| Pan {
                left: -1.,
                right: Some(1.),
                center: p.center,
            });
            if let Some(still) = &mut track.props.automation.still {
                still.pan = track.pan;
            }
        }
        track
    }
    /// Its clips are this much later than their sound was. That part of the offset is
    /// in their places now, and what no offset brings into the session goes.
    fn take_lead(&mut self, lead: u64, on: bool, led: bool) -> Result<()> {
        if lead == 0 {
            return Ok(());
        }
        let delay = &mut self.props.delay;
        let offset = match on && !delay.offset_off {
            true => u64::try_from(delay.offset).unwrap_or(0),
            false => 0,
        };
        let kept = lead.min(offset);
        delay.offset -= kept as i64;
        let gone = lead - kept;
        for clip in &mut self.clips {
            let cut = gone.saturating_sub(clip.start).min(clip.frames);
            clip.start = (clip.start + cut).saturating_sub(gone);
            clip.offset += cut;
            clip.frames -= cut;
        }
        self.clips.retain(|c| c.frames > 0);
        let still = !led
            && self.gain_points.is_empty()
            && self.mute_points.is_empty()
            && self.pan_points.is_empty()
            && !self.has_moving_plugins()
            && !self.props.surround.as_ref().is_some_and(|s| s.is_ridden())
            && !self.routing.sends.iter().any(Send::rides);
        match kept == 0 || still {
            true => Ok(()),
            false => Err(format!(
                "{} has sound from ahead of the session, which its automation cannot follow. Set its user offset to 0 first.",
                self.name
            )
            .into()),
        }
    }
}

impl Session {
    /// A delay baked into one file would restart at the loop boundary instead
    /// of finishing the previous pass. Each distinct timing needs its own
    /// output track. Only move delays across a static bus when they fit.
    fn input_offsets(&self, job: &Job) -> Option<BTreeSet<i64>> {
        let bus = &self.tracks[job.track];
        // The warning compares complete paths. An ordinary whole-bus print
        // can keep one offset when every leaf has the same cumulative total,
        // even if no two strips have the same individual delay.
        if !job.split
            && bus.routing.auxiliary
            && job.range.is_none()
            && self
                .feeding(job, false)
                .iter()
                .any(|&i| i != job.track && self.tracks[i].routing.auxiliary)
        {
            let grouped = Job {
                split: true,
                ..job.clone()
            };
            return self.offsets_through(&grouped, bus).filter(|s| s.len() == 1);
        }
        self.offsets_through(job, bus)
    }

    /// Walk the proven one-destination graph from the selected Aux.
    /// Repeated taps at one stage are parallel audio paths, not extra delays.
    pub(super) fn split_feeds(
        &self,
        bus: usize,
        needed: &BTreeSet<usize>,
    ) -> Option<std::collections::BTreeMap<usize, i64>> {
        let mut children = std::collections::BTreeMap::<_, Vec<usize>>::new();
        for &i in needed {
            if i != bus {
                children
                    .entry(self.tracks[i].print_destination()?)
                    .or_default()
                    .push(i);
            }
        }
        let mut feeds = std::collections::BTreeMap::new();
        let mut todo = vec![(bus, 0i64)];
        while let Some((i, parent_offset)) = todo.pop() {
            let name = &self.tracks[i].name;
            let paths = children.remove(name)?;
            for child in paths {
                let t = &self.tracks[child];
                let offset = parent_offset.checked_add(t.props.delay.offset)?;
                if t.routing.auxiliary {
                    todo.push((child, offset));
                } else {
                    feeds.insert(child, offset);
                }
            }
        }
        children.is_empty().then_some(feeds)
    }

    fn offsets_through(&self, job: &Job, bus: &Track) -> Option<BTreeSet<i64>> {
        if !bus.routing.auxiliary
            || !self.is_compensated()
            || job.range.is_some()
            || bus.props.delay.offset_off
            || bus.frozen.is_some()
            || !bus.inserts.is_empty()
            || !bus.gain_points.is_empty()
            || !bus.trim_points().is_empty()
            || !bus.pan_points.is_empty()
            || !bus.mute_points.is_empty()
            || bus.props.surround.as_ref().is_some_and(|s| s.is_ridden())
            || bus.routing.sends.iter().any(Send::rides)
            || !self.masters(job.track).is_empty()
            || self.switchers(job.track).iter().any(|&i| i != job.track)
        {
            return None;
        }
        let limit = delays::delay_limit(self.sample_rate) as u64;
        if bus.props.delay.offset.unsigned_abs() > limit {
            return None;
        }
        if job.split
            && (bus.routing.wide.is_some()
                || !bus.routing.sends.is_empty()
                || bus.props.surround.is_some()
                || self.grouping.saturation.active(bus)
                || !bus.clips.is_empty()
                || bus.midi.is_some()
                || !bus.props.groups.is_empty()
                || bus.kind() != crate::Kind::Auxiliary)
        {
            return None;
        }
        let needed = self.feeding(job, false);
        for &i in &needed {
            if i == job.track {
                continue;
            }
            let t = &self.tracks[i];
            let delay = t.props.delay;
            if t.routing.auxiliary && !job.split
                || t.frozen.is_some()
                || !job.split && !t.inserts.is_empty()
                || t.routing
                    .sends
                    .iter()
                    .any(|s| s.bus == bus.name && s.rides())
                || delay.offset_off
                || delay.offset.unsigned_abs() > limit
                || job.split
                    && (!t.simple_split_feed()
                        || (t.routing.auxiliary
                            || !t.inserts.is_empty()
                            || !t.routing.sends.is_empty())
                            && bus.routing.output.is_some()
                        || self.source(i).is_err()
                        || self.grouping.saturation.active(t)
                        || !t.gain_points.is_empty()
                        || !t.trim_points().is_empty()
                        || !t.pan_points.is_empty()
                        || !t.mute_points.is_empty()
                        || t.props.surround.is_some()
                        || !self.masters(i).is_empty()
                        || self.switchers(i).iter().any(|&n| n != i))
            {
                return None;
            }
        }
        let offsets = if job.split {
            self.split_feeds(job.track, &needed)?
                .into_values()
                .collect::<BTreeSet<_>>()
        } else {
            needed
                .iter()
                .filter(|&&i| i != job.track)
                .map(|&i| self.tracks[i].props.delay.offset)
                .collect::<BTreeSet<_>>()
        };
        if !job.split && offsets.len() > 1 {
            return None;
        }
        for &offset in &offsets {
            if offset.unsigned_abs() > limit
                || bus.props.delay.offset.checked_add(offset)?.unsigned_abs() > limit
            {
                return None;
            }
        }
        Some(offsets)
    }
    /// One complete bus with simple inputs. No automatic change to
    /// the number of tracks in an ordinary commit.
    fn split_offsets(&self, options: &Commit) -> Option<BTreeSet<i64>> {
        let &i = options.tracks.first()?;
        self.source(i).ok()?;
        if options.up_to.is_some()
            || options.range.is_some()
            || options.tracks.len() != 1
            || self.sides(i).len() != 1
        {
            return None;
        }
        self.input_offsets(&Job {
            split: true,
            ..Job::new(i, 0)
        })
        .filter(|set| set.len() > 1)
    }
    /// How many output tracks a split commit would make, when available.
    pub fn split_commit_count(&self, options: &Commit) -> Option<usize> {
        self.split_offsets(options).map(|set| set.len())
    }
    /// Render only the dry sum. Keep a single copy of the original
    /// processor chain, including its state across seeks and loop turns.
    fn live_bus_inputs(&self, options: &Commit) -> Option<(LiveBus<'_>, BTreeSet<i64>)> {
        let &bus = options.tracks.first()?;
        if options.tracks.len() != 1 || options.up_to.is_some() || options.range.is_some() {
            return None;
        }
        // Require the same complete, independently routed source graph as
        // Freeze Inputs Instead. The confirmation needs only the strips
        // that actually change on the final hop into the selected bus.
        self.freezable_bus_inputs(bus)?;
        let original = &self.tracks[bus];
        let job = Job {
            split: true,
            ..Job::new(bus, 0)
        };
        let dry = Track::auxiliary(original.name.clone());
        let offsets = self.offsets_through(&job, &dry)?;
        let inputs = self
            .feeding(&job, false)
            .into_iter()
            .filter(|&i| i != bus && self.tracks[i].print_destination() == Some(&original.name))
            .collect();

        (offsets.len() > 1).then_some((LiveBus { original, inputs }, offsets))
    }

    /// The exact strips the user agrees to replace and the number of dry sums.
    pub fn bus_input_commit(&self, options: &Commit) -> Option<(Vec<usize>, usize)> {
        let (live, offsets) = self.live_bus_inputs(options)?;
        Some((live.inputs, offsets.len()))
    }

    /// Whether a single whole auxiliary bus can become an ordinary stereo
    /// track without losing outgoing routing or carrying over a dormant pan curve.
    pub fn can_commit_stereo(&self, options: &Commit) -> bool {
        let Some(&i) = options.tracks.first() else {
            return false;
        };
        let Ok(t) = self.source(i) else { return false };
        options.tracks.len() == 1
            && options.up_to.is_none()
            && options.range.is_none()
            && self.sides(i).len() == 1
            && t.kind() == Kind::Auxiliary
            && t.routing.wide.is_some()
            && t.routing.output.is_none()
            && t.routing.sends.is_empty()
            && t.props.surround.is_none()
            && t.pan_points.is_empty()
            && t.folds_to_stereo(self.sample_rate)
            && !self
                .tracks
                .iter()
                .flat_map(|track| &track.inserts)
                .any(|slot| slot.key.as_ref() == Some(&t.name))
    }
    /// Commit just the folded pair, retaining the usual source and automation choices.
    pub fn commit_stereo(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Commit,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Committed> {
        if !self.can_commit_stereo(options) {
            return Err("Select one whole surround aux routed directly to the stereo master without pan automation, sends or sidechain destinations. Put a stereo-only effect immediately after Down Mixer or leave Down Mixer active last without bypass automation.".into());
        }
        self.commit_jobs(project, pool, options, reserved, watch, Print::Stereo)
    }
    /// Put the sound of these tracks on new audio tracks.
    pub fn commit_tracks(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Commit,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Committed> {
        self.commit_jobs(project, pool, options, reserved, watch, Print::Normal)
    }
    /// Print one track per input delay, refusing unsupported mixes before
    /// creating files. The original track is handled once for all groups.
    pub fn commit_split_offsets(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Commit,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Committed> {
        let offsets = self
            .split_offsets(options)
            .ok_or("Select a whole static stereo bus with different audio input offsets")?;
        self.commit_jobs(
            project,
            pool,
            options,
            reserved,
            watch,
            Print::Split(offsets, None),
        )
    }

    /// Replace only the input routes approved in the Commit dialog.
    pub fn commit_bus_inputs(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Commit,
        expected: &[usize],
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Committed> {
        let (live, offsets) = self
            .live_bus_inputs(options)
            .filter(|(p, _)| p.inputs == expected)
            .ok_or("Bus inputs changed. Start Commit again.")?;
        let mut dry = self.clone();
        let bus = *options.tracks.first().ok_or("select a bus first")?;
        dry.tracks[bus] = Track::auxiliary(live.original.name.clone());
        let options = Commit {
            consolidate: true,
            volume: false,
            pan: false,
            sends: false,
            groups: true,
            after_last: false,
            source: Source::Keep,
            ..options.clone()
        };
        let made = dry.commit_jobs(
            project,
            pool,
            &options,
            reserved,
            watch,
            Print::Split(offsets, Some(live)),
        )?;
        *self = dry;
        Ok(made)
    }
    fn commit_jobs(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Commit,
        reserved: &Reserved,
        watch: &Watch,
        print: Print<'_>,
    ) -> Result<Committed> {
        // Both sides of a linked pair are one track.
        let mut options = options.clone();
        for i in options.tracks.clone() {
            self.source(i)?.check_not_master("committed")?;
            options.tracks.extend(self.sides(i));
        }
        let options = &options;
        let range = self.audible(options.range.as_ref(), pool.midi_offset)?;
        let mut jobs = Vec::new();
        for &i in &options.tracks {
            let track = self.source(i)?;
            let mut job = Job {
                volume: options.volume,
                masters: !options.groups,
                mute: options.volume,
                pan: options.pan,
                range: range.clone(),
                whole: options.consolidate,
                front_only: matches!(print, Print::Stereo),
                ..Job::new(i, track.reach(options.up_to)?)
            };
            if track.routing.wide.is_some()
                && job.inserts < track.inserts.len()
                && track.wide_slots(self.sample_rate).len() < track.inserts.len()
            {
                return Err(format!("Commit {} through its last stereo insert to avoid copying the stereo chain to every surround pair.",track.name).into());
            }
            if let Print::Split(offsets, _) = &print {
                for &input_offset in offsets {
                    jobs.push(Job {
                        split: true,
                        input_offset,
                        ..job.clone()
                    });
                }
            } else {
                job.input_offset = self
                    .input_offsets(&job)
                    .and_then(|s| s.first().copied())
                    .unwrap_or(0);
                jobs.push(job);
            }
        }
        let last = *options.tracks.last().ok_or("select a track first")?;
        let wide = |j: &&Job| self.tracks[j.track].routing.wide.is_some();
        if let Some(job) = jobs.iter().filter(wide).find(|j| {
            let inserts = &self.tracks[j.track].inserts;
            j.inserts < inserts.len()
        }) {
            let name = &self.tracks[job.track].name;
            return Err(format!("{name} is a surround bus, whose channels share their plug-ins. Commit it with all of them.").into());
        }
        // Refuse before rendering what could not be put in place.
        let silent = jobs.iter().map(|j| (vec![vec![]; self.pairs_of(j)], 0));
        let silent = silent.collect();
        let live = match &print {
            Print::Split(_, live) => live.as_ref(),
            _ => None,
        };
        self.placed(options, &jobs, silent, last, live)?;
        let root = parent(project).canonicalize()?;
        let made = self.render(project, pool, &jobs, &root, "cm", (reserved, watch))?;
        match self.placed(options, &jobs, made.clips, last, live) {
            Ok((doc, tracks)) => {
                *self = doc;
                Ok(Committed {
                    tracks,
                    files: made.files,
                    clips: vec![],
                })
            }
            Err(e) => Err(render::discard(&made.files, e)),
        }
    }
    /// The part of a selection that lies inside the session.
    fn audible(&self, range: Option<&Range<u64>>, later: i64) -> Result<Option<Range<u64>>> {
        let Some(range) = range else {
            return Ok(None);
        };
        let range = range.start..range.end.min(self.heard_end(later)?);
        if range.is_empty() {
            return Err("select a range inside the session first".into());
        }
        Ok(Some(range))
    }
    fn placed(
        &self,
        options: &Commit,
        jobs: &[Job],
        clips: Vec<(Vec<Vec<Clip>>, u64)>,
        last: usize,
        live: Option<&LiveBus<'_>>,
    ) -> Result<(Self, BTreeSet<usize>)> {
        let mut doc = self.clone();
        let count = self.tracks.len();
        let mut names = self.names();
        let mut lanes = automation::Products::default();
        let shut = takes::shut(&self.tracks);
        let mut anchors = Vec::new();
        let sides = jobs.iter().zip(clips).flat_map(|(job, (sides, lead))| {
            let sides = sides.into_iter().enumerate();
            sides.map(move |(k, clips)| (job, k, clips, lead))
        });
        for (job, k, clips, lead) in sides {
            let i = job.track;
            let source = &self.tracks[i];
            // A surround bus becomes a track for each pair of its channels.
            let pair = source
                .routing
                .wide
                .filter(|_| !job.front_only)
                .map(|w| (w, k as u8));
            let title = match pair {
                Some((wide, _)) => format!("{} {}", source.name, wide.pair_name(k)),
                None => source.name.clone(),
            };
            let mut tries = (1..).map(|n| match n {
                1 => format!("{title}.cm"),
                n => format!("{title}.cm{n}"),
            });
            let name = tries.find(|n| !names.contains(n)).ok_or("no name left")?;
            names.insert(name.clone());
            let mut new = source.committed(name, options, job.inserts, clips);
            // This audio strip must not acquire a stage its instrument or
            // bus never had, or process saturation already in its waveform.
            let pre = source.props.saturation.pre;
            let through = pre || job.inserts == source.inserts.len();
            let baked = through && self.grouping.saturation.active(source);
            let converted =
                source.kind() != crate::Kind::Audio && self.grouping.saturation.active(&new);
            if baked || converted || (pre && source.frozen.is_some()) {
                new.props.saturation.bypass = true;
            }
            if source.routing.wide.is_some() {
                (new.routing.wide, new.routing.pair) = (None, pair);
            }
            if job.front_only {
                // A wide bus ignores its strip pan. Start the new stereo fader
                // fully open even when the bus was originally a mono aux.
                new.balance = 0.;
                new.pan = Some(Pan {
                    left: -1.,
                    right: Some(1.),
                    center: self.pan_depth.decibels(),
                });
                if let Some(still) = &mut new.props.automation.still {
                    still.pan = new.pan;
                }
            }
            if shut[i] {
                // A lane that is not chosen is silent, and stays so without the
                // others. A mute alone would let its sends sound.
                new.props.inactive |= new.mute || source.is_switched();
            } else if options.source == Source::Mute {
                // The source goes on with these, all along the timeline.
                new.keep_sends(|s| !s.pre_fader);
            }
            new.props.chosen = false;
            if !options.groups {
                if !options.volume {
                    self.apply(&mut new, &self.masters(i), &mut lanes)?;
                    new.take_mutes(self.led_mutes(i), shut[i])?;
                    if self.is_led_mute(i) {
                        new.silence()?;
                    }
                }
                new.props.groups.clear();
            }
            if options.volume || options.pan || !options.groups {
                new.props.over.clear();
            }
            // Masters that it keeps move it as well, and so do mutes of its folders.
            let ridden = self.masters(i).iter().any(|&m| self.tracks[m].is_ridden());
            let switched = self.switchers(i).iter().any(|&n| n != i);
            let led = options.groups && ridden || switched;
            new.props.delay.offset += job.input_offset;
            new.take_lead(lead, self.is_compensated(), led)?;
            doc.tracks.push(new);
            let near = if options.after_last { last } else { i };
            anchors.push(self.sides(near).last().copied().unwrap_or(near));
        }
        if let Some(bus) = live {
            doc.tracks[last] = bus.original.clone();
            for track in &mut doc.tracks[count..] {
                track.routing.output = Some(bus.original.name.clone());
            }
            for &i in &bus.inputs {
                let t = &mut doc.tracks[i];
                if t.routing.output.is_some() {
                    t.props.inactive = true;
                } else {
                    // The dry master feed still needs the original track.
                    t.keep_sends(|s| s.bus != bus.original.name);
                }
            }
        }
        let old = &options.tracks;
        match options.source {
            Source::HideInactive => {
                doc.set_active(old, false)?;
                doc.set_hidden(old, true)?;
            }
            Source::Inactive => doc.set_active(old, false)?,
            Source::Mute => {
                takes::remember(&mut doc.tracks);
                for &i in old {
                    doc.tracks[i].set_aside(shut[i])?;
                }
            }
            Source::Delete => {
                // Finds them again wherever they end up.
                doc.mark_tracks();
                let id = |t: &Track| t.props.mark.id();
                let ids = |doc: &Self, new: bool| {
                    let all = doc.tracks.iter().enumerate();
                    let all = all.filter(|(i, _)| if new { *i >= count } else { old.contains(i) });
                    all.map(|(_, t)| id(t)).collect::<BTreeSet<_>>()
                };
                let (gone, made) = (ids(&doc, false), ids(&doc, true));
                let places = |doc: &Self, ids: &BTreeSet<_>| {
                    let all = doc.tracks.iter().enumerate();
                    let all = all.filter(|(_, t)| ids.contains(&id(t)));
                    all.map(|(i, _)| i).collect::<BTreeSet<_>>()
                };
                doc.weave(count, &anchors);
                doc.delete_tracks(&places(&doc, &gone), false)?;
                doc.check_mix()?;
                let new = places(&doc, &made);
                return Ok((doc, new));
            }
            Source::Keep => {}
        }
        let new = doc.weave(count, &anchors);
        doc.check_mix()?;
        Ok((doc, new))
    }

    /// Buses reached by paths with different cumulative user offsets.
    /// A single printed file cannot reset those paths independently on seek.
    pub fn mixed_offset_buses(&self) -> BTreeSet<usize> {
        if !self.is_compensated() {
            return BTreeSet::new();
        }
        let active = self.chosen();
        let rows = self.tracks.iter().enumerate();
        let active = rows
            .filter(|(i, _)| active[*i] && self.is_active(*i))
            .collect::<Vec<_>>();
        let names = active
            .iter()
            .filter(|(_, t)| t.routing.auxiliary && t.frozen.is_none())
            .map(|(i, t)| (&t.name, *i))
            .collect::<std::collections::BTreeMap<_, _>>();
        let n = self.tracks.len();
        let mut next = vec![Vec::new(); n];
        let mut incoming = vec![0usize; n];
        for &(i, t) in &active {
            let sends = t.routing.sends.iter().map(|s| &s.bus);
            for &j in sends
                .chain(&t.routing.output)
                .filter_map(|name| names.get(name))
            {
                next[i].push(j);
                incoming[j] += 1;
            }
        }
        // A range suffices to detect divergence, even when a source
        // reaches the same destination through many nested sends.
        let mut offsets = vec![None::<(i64, i64)>; n];
        let mut ready = Vec::new();
        for &(i, t) in &active {
            if incoming[i] == 0 {
                ready.push(i);
                if !t.routing.auxiliary || t.frozen.is_some() || !t.inserts.is_empty() {
                    offsets[i] = Some((0, 0));
                }
            }
        }
        let mut mixed = BTreeSet::new();
        while let Some(i) = ready.pop() {
            let by = delays::Lag::of(&self.tracks[i], 0, self.sample_rate, false).offset;
            if offsets[i].is_some_and(|(lo, hi)| lo != hi) {
                mixed.insert(i);
            }
            for &j in &next[i] {
                if let Some((lo, hi)) = offsets[i] {
                    let (lo, hi) = (lo.saturating_add(by), hi.saturating_add(by));
                    let (a, b) = offsets[j].unwrap_or((lo, hi));
                    offsets[j] = Some((a.min(lo), b.max(hi)));
                }
                incoming[j] -= 1;
                if incoming[j] == 0 {
                    ready.push(j);
                }
            }
        }
        mixed
    }
    /// Write each track to files of its own. Existing files are never touched.
    pub fn bounce_tracks(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Bounce,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let base = render::base(&options.name)?;
        // Exactly this time, also past the end, as the mix has it.
        let range = options.range.clone();
        if range.as_ref().is_some_and(Range::is_empty) {
            return Err("select a range first".into());
        }
        let mut jobs = Vec::new();
        for (n, &i) in options.tracks.iter().enumerate() {
            let track = self.source(i)?;
            let front_only = track.routing.wide.is_some();
            if front_only && !track.folds_to_stereo(self.sample_rate) {
                return Err(format!("{} is a surround bus. Use Bounce Mix, or unfreeze and put a stereo-only effect immediately after Down Mixer or leave Down Mixer active last without bypass automation.",track.name).into());
            }
            let name = match options.tracks.len() {
                1 => base.to_owned(),
                _ => format!("{base}_{}_{}", render::safe(&track.name), n + 1),
            };
            let paths = render::paths(&options.folder, &name, render::ending(options.flac));
            let job = Job {
                volume: options.volume,
                // A mute button does not empty the file, but moves belong to the mix.
                switched: options.volume,
                masters: true,
                pan: options.pan,
                range: range.clone(),
                whole: true,
                from_start: range.is_none(),
                front_only,
                exact: false,
                ..Job::new(i, track.inserts.len())
            };
            jobs.push((job, paths));
        }
        if jobs.is_empty() {
            return Err("select a track first".into());
        }
        if options.flac && options.depth == Depth::Float {
            return Err("FLAC takes mono and stereo in 16 or 24 bits".into());
        }
        std::fs::create_dir_all(&options.folder)?;
        // Nothing shows in the folder before all of it is there.
        let mut ready = Vec::new();
        let count = jobs.len() as f32;
        for (n, (job, paths)) in jobs.iter().enumerate() {
            let progress = |share: f32| watch.reach((n as f32 + share) / count);
            let made = self
                .print_track(project, pool, job, &options.folder, progress)?
                .0;
            let Some(piece) = made.into_iter().next() else {
                let name = &self.tracks[job.track].name;
                return Err(format!("there is no audio on {name}").into());
            };
            let [whole, left, right] = paths;
            let both = [(Mode::Left, left), (Mode::Right, right)];
            let wide = piece.wide || job.pan || job.front_only;
            let wanted = match options.format {
                _ if !wide => vec![(Mode::Left, whole)],
                Format::Interleaved => vec![(Mode::Stereo, whole)],
                Format::Mono => vec![(Mode::Sum, whole)],
                Format::MultipleMono => both.to_vec(),
            };
            let sides = wanted.len();
            for (n, (mode, path)) in wanted.into_iter().enumerate() {
                render::claim(path, reserved)?;
                let halved = sides == 2 && n == 0;
                let (rate, depth) = (self.sample_rate, options.depth);
                let file = piece.copy(&options.folder, rate, mode, depth, watch)?;
                file.as_file().sync_all()?;
                ready.push((file.into_temp_path(), path.clone(), halved));
            }
        }
        watch.reach(1.)?;
        if options.flac {
            ready = packed::pack(ready, &options.folder, options.depth, watch)?;
        }
        render::publish_all(ready, watch)
    }
}
