//! Frozen tracks. The rendered audio plays in place of the source and the
//! inserts it holds. The source stays in the session, untouched, so that
//! unfreezing brings back exactly what was there.
use super::*;
use render::{Job, Watch};
use std::{borrow::Cow, collections::BTreeSet, time::SystemTime};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Frozen {
    /// Tells one freeze from every other.
    pub made: u64,
    /// How many inserts, from the top, the audio already went through.
    pub inserts: usize,
    /// How far ahead of the session the audio begins. The clips are that much later.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lead: u64,
    /// How much further than that offsets had what went into it ahead of the timeline.
    /// Below zero if something else sounded even earlier.
    #[serde(default, skip_serializing_if = "is_even")]
    pub shift: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<Clip>,
    /// The same of the other pairs of channels of a surround bus, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<Vec<Clip>>,
}
impl Frozen {
    /// All clips, of whatever channels.
    pub(super) fn every(&self) -> impl Iterator<Item = &Clip> {
        self.clips.iter().chain(self.more.iter().flatten())
    }
    pub(super) fn every_mut(&mut self) -> impl Iterator<Item = &mut Clip> {
        self.clips.iter_mut().chain(self.more.iter_mut().flatten())
    }
}

fn is_zero(frames: &u64) -> bool {
    *frames == 0
}
fn is_even(shift: &i64) -> bool {
    *shift == 0
}
impl Track {
    /// No effect memory or control changes can cross an input delay.
    /// Native Trim and Balance at fixed settings multiply each channel
    /// independently, without filters, latency, or a time-varying envelope.
    pub(super) fn only_static_gains(&self) -> bool {
        self.inserts.iter().all(|s| {
            matches!(s.plugin.as_str(), "trim" | "balance")
                && s.foreign.is_none()
                && s.outside.is_none()
                && s.hardware.is_none()
                && s.key.is_none()
                && s.moves.is_empty()
        })
    }
    /// The clips on the timeline and those of the frozen audio.
    pub(super) fn recordings(&self) -> impl Iterator<Item = &Clip> {
        let frozen = self.frozen.iter().flat_map(|f| f.every());
        self.clips.iter().chain(frozen)
    }
    /// Where the last of these ends. Frozen audio can have a start ahead of the session.
    pub(super) fn last(&self) -> u64 {
        // Notes end where the last of them does, whatever their clips show.
        let end = |clips: &[Clip]| {
            let sounds = clips.iter().filter(|c| !c.holds_notes());
            sounds.map(|c| c.span().end).max().unwrap_or(0)
        };
        let own = end(&self.clips).saturating_sub(self.routing.lead as u64);
        let lead = self.frozen.as_ref().map_or(0, |f| f.lead);
        own.max(end(self.heard_frozen()).saturating_sub(lead))
    }
    fn heard_frozen(&self) -> &[Clip] {
        self.frozen.as_ref().map_or(&[], |f| &f.clips)
    }
    /// What plays: the frozen audio, or else the clips.
    pub fn sounding(&self) -> &[Clip] {
        match &self.frozen {
            Some(frozen) => &frozen.clips,
            None => &self.clips,
        }
    }
    /// The insert at this place is part of the frozen audio.
    pub fn holds_insert(&self, slot: usize) -> bool {
        self.frozen.as_ref().is_some_and(|f| slot < f.inserts)
    }
    /// How many inserts a render up to this one goes through. An instrument
    /// has to be among them, as nothing after it gets the notes.
    pub(super) fn reach(&self, up_to: Option<usize>) -> Result<usize> {
        let count = match up_to {
            Some(slot) if slot < self.inserts.len() => slot + 1,
            Some(_) => return Err(format!("choose an insert on {}", self.name).into()),
            None => self.inserts.len(),
        };
        if self.inserts[count..].iter().any(plugins::Insert::plays) {
            return Err(format!("choose the instrument on {} or a later insert", self.name).into());
        }
        Ok(count)
    }
    /// Refuse to touch the clips of a frozen track.
    pub(super) fn thawed(&self) -> Result<()> {
        match self.frozen {
            Some(_) => Err(format!("{} is frozen. Unfreeze it to edit it.", self.name).into()),
            None => Ok(()),
        }
    }
    /// A copy is frozen for itself.
    pub(super) fn restamp(&mut self, stamp: &mut u64) -> Result<()> {
        if let Some(frozen) = &mut self.frozen {
            frozen.made = *stamp;
            *stamp = stamp.checked_add(1).ok_or("freeze limit")?;
        }
        Ok(())
    }
    fn same_source(&self, other: &Self, inserts: usize) -> bool {
        let notes = |t: &Self| t.midi.as_ref().map(|m| (m.events.clone(), m.ppq, m.patch));
        // Nothing is rendered anew for what is safe.
        let sources = |t: &Self| t.unguarded().inserts.get(..inserts).map(<[_]>::to_vec);
        self.clips == other.clips
            && self.props.saturation == other.props.saturation
            && self.routing.wide == other.routing.wide
            && notes(self) == notes(other)
            && (self.inserts.get(..inserts) == other.inserts.get(..inserts)
                || sources(self) == sources(other))
    }
}

impl Session {
    /// The session with every frozen track as it plays, on the same tracks and
    /// insert slots. The same session if nothing is frozen.
    pub(super) fn played(&self) -> Result<Cow<'_, Self>> {
        if self.tracks.iter().all(|t| t.frozen.is_none()) {
            return Ok(Cow::Borrowed(self));
        }
        let ways = routing::arrivals(&self.tracks, self.sample_rate, self.grouping.uncompensated)?;
        // A lane nobody hears holds nothing up.
        let asleep = takes::asleep(&self.tracks);
        let mut doc = self.clone();
        doc.minimum_frames = Some(self.end()?);
        for ((track, way), asleep) in doc.tracks.iter_mut().zip(ways).zip(asleep) {
            let Some(frozen) = track.frozen.take() else {
                continue;
            };
            let wide = track.wide_slots(self.sample_rate).len();
            if wide < track.inserts.len() {
                track.routing.frozen_wide = Some(wide.max(frozen.inserts));
            }
            let slots = track.inserts.get_mut(..frozen.inserts);
            let slots = slots.ok_or_else(|| format!("invalid frozen audio on {}", track.name))?;
            let late = match asleep {
                true => 0,
                false => routing::latency(slots, &track.name, self.sample_rate)?,
            };
            // An unavailable plug-in keeps its slot and passes the audio on.
            slots.fill(plugins::Insert::standing_in(Default::default()));
            (track.clips, track.routing.more) = (frozen.clips, frozen.more);
            (track.routing.frozen, track.routing.spent) = (true, late);
            let lag = delays::Lag::of(track, 0, self.sample_rate, self.grouping.uncompensated);
            // The strip has to wait for what comes ahead of the session.
            track.routing.lead = usize::try_from(frozen.lead)?;
            // A file can say anything. All offsets on the way together may be long.
            let later = usize::try_from(frozen.shift.max(0))?;
            let least = track.routing.lead.checked_add(later);
            let least = least.ok_or("timeline overflow")?;
            plugins::check_storage(least as f64 * size_of::<Frame>() as f64)?;
            // What is read earlier loses its start, so only what is never heard may go.
            let kept = (way.pushed - track.routing.lead as i64).min(0);
            track.routing.shift = if track.routing.auxiliary && frozen.shift == 0 && way.ahead < 0 {
                // Read the delayed material at its source time. The routing delay
                // then carries it over a loop turn just as the live input does.
                // Never discard an earlier sound generated by the bus itself.
                let first = track
                    .clips
                    .iter()
                    .chain(track.routing.more.iter().flatten())
                    .map(|clip| clip.start)
                    .min()
                    .unwrap_or(0);
                way.ahead.max(-i64::try_from(first).unwrap_or(i64::MAX))
            } else if track.routing.auxiliary && frozen.shift < 0 && way.pushed > 0 {
                // The input pad plays the portion before zero on initial roll.
                // At a seek or loop turn, read the aligned source instead.
                frozen.shift.max(-(track.routing.lead as i64))
            } else {
                frozen.shift.max(kept)
            };
            track.routing.printed = (way.arrive + late - lag.printed).max(least);
            if let Some(midi) = &mut track.midi {
                // The tempo stays, the notes are in the audio.
                midi.hush();
            }
        }
        Ok(Cow::Owned(doc))
    }
    /// Refuse an edit that reaches the source of a frozen track, or the tempo
    /// that was in force when it was rendered.
    pub fn check_frozen(&self, next: &Self) -> Result<()> {
        let mut kept = false;
        for track in &next.tracks {
            let Some(frozen) = &track.frozen else {
                continue;
            };
            let held = |t: &&Track| t.frozen.as_ref().is_some_and(|f| f.made == frozen.made);
            let mut before = self.tracks.iter().filter(held).peekable();
            if before.peek().is_none() {
                continue;
            }
            kept = true;
            if !before.any(|t| t.frozen == track.frozen && t.same_source(track, frozen.inserts)) {
                return Err(format!("{} is frozen. Unfreeze it to edit it.", track.name).into());
            }
        }
        if kept && midi::Score::compile(self)?.tempos() != midi::Score::compile(next)?.tempos() {
            return Err("the tempo cannot change while tracks are frozen".into());
        }
        if kept && (self.has_clicks() || next.has_clicks()) && self.accents() != next.accents() {
            return Err("the meter cannot change while a click may be frozen".into());
        }
        if kept && (self.follows_tempo() || next.follows_tempo()) {
            let map = |doc: &Self| -> Result<plugins::Map> {
                Ok(midi::Score::compile(doc)?.tempo_map(doc))
            };
            if map(self)? != map(next)? {
                let why = "the meter cannot change while a plug-in that follows it may be frozen";
                return Err(why.into());
            }
        }
        Ok(())
    }
    /// A number no frozen track has.
    pub(super) fn free_stamp(&self) -> Result<u64> {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let now = u64::try_from(now.as_nanos())?;
        let used = self.tracks.iter().filter_map(|t| t.frozen.as_ref());
        let used = used.map(|f| f.made).max().unwrap_or_default();
        Ok(now.max(used.checked_add(1).ok_or("freeze limit")?))
    }
    /// The audio inputs of a mixed-delay stereo aux, including parallel taps. Freezing them
    /// separately keeps their delay lines and the actual bus processing live.
    /// Offer the entire input set or none, never just the eligible subset.
    pub fn freezable_bus_inputs(&self, bus: usize) -> Option<Vec<usize>> {
        let aux = self.source(bus).ok()?;
        let simple = |i: usize, t: &Track| {
            self.is_shown(i)
                && t.frozen.is_none()
                && t.take.is_none()
                && t.routing.pair.is_none()
                && t.routing.wide.is_none()
                && t.props.surround.is_none()
                && t.props.groups.is_empty()
                && t.props.within.is_none()
                && t.input.is_none()
                && !t.props.input_only.0
        };
        if !self.is_compensated()
            || aux.kind() != Kind::Auxiliary
            || !simple(bus, aux)
            || !aux.routing.sends.is_empty()
            || aux.pan.is_some_and(|p| p.right.is_none())
            || !aux.clips.is_empty()
            || aux.inserts.iter().any(|s| s.key.is_some())
        {
            return None;
        }
        // Both input-only operations leave the selected bus and all its
        // output processing intact. Its immediate destination can be a
        // live stereo return as well as the main mix.
        if let Some(name) = &aux.routing.output {
            let out = self.tracks.iter().position(|t| &t.name == name)?;
            let destination = self.source(out).ok()?;
            if out == bus
                || destination.routing.output.is_some()
                || !destination.routing.sends.is_empty()
                || destination.kind() != Kind::Auxiliary
                || !simple(out, destination)
                || destination.pan.is_some_and(|p| p.right.is_none())
            {
                return None;
            }
        }
        if !self.mixed_offset_buses().contains(&bus) {
            return None;
        }
        // Follow the same edges as the delay warning, backwards. A stereo
        // return keeps its own processing and delay line through the freeze.
        let mut feeds = std::collections::BTreeMap::<_, Vec<usize>>::new();
        for (i, t) in self.tracks.iter().enumerate() {
            let sends = t.routing.sends.iter().map(|s| &s.bus);
            for dest in sends.chain(&t.routing.output) {
                feeds.entry(dest).or_default().push(i);
            }
        }
        let mut todo = vec![bus];
        let mut names = BTreeSet::new();
        let mut buses = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut inputs = Vec::new();
        while let Some(index) = todo.pop() {
            let name = &self.tracks[index].name;
            if !names.insert(name) {
                return None;
            }
            buses.insert(name);
            // A main route and any number of taps can reach this bus via
            // different parents. Only the source audio itself is printed.
            for i in feeds.remove(name)? {
                if !visited.insert(i) {
                    continue;
                }
                let t = self.source(i).ok()?;
                let sends = &t.routing.sends;
                let delay = t.props.delay;
                if !simple(i, t)
                    || delay.offset_off
                    || delay.unreported
                    || delay.offset.unsigned_abs() > delay_limit(self.sample_rate) as u64
                {
                    return None;
                }
                if sends
                    .iter()
                    .any(|s| s.surround.is_some() || s.still.is_some() || !s.suspended.is_empty())
                {
                    return None;
                }
                match t.kind() {
                    Kind::Auxiliary
                        if t.clips.is_empty()
                            && t.pan.is_none_or(|p| p.right.is_some())
                            && t.inserts.iter().all(|s| s.key.is_none()) =>
                    {
                        todo.push(i)
                    }
                    Kind::Audio
                        if !t.clips.is_empty()
                            && t.props.elastic.is_none()
                            && !self.grouping.saturation.active(t)
                            && t.inserts.iter().all(|slot| {
                                !slot.plays()
                                    && slot.hardware.is_none()
                                    && slot.key.is_none()
                                    && slot.foreign.is_none()
                                    && slot.outside.is_none()
                            }) =>
                    {
                        names.insert(&t.name);
                        inputs.push(i);
                    }
                    _ => return None,
                }
            }
        }
        // Check all destinations only after finding the complete graph.
        // A direct master feed has no bus name and stays live as before.
        for i in visited {
            let routing = &self.tracks[i].routing;
            let sends = routing.sends.iter().map(|s| &s.bus);
            if sends
                .chain(&routing.output)
                .any(|name| !buses.contains(name))
            {
                return None;
            }
        }
        inputs.sort_unstable();
        if self
            .tracks
            .iter()
            .flat_map(|t| &t.inserts)
            .filter_map(|s| s.key.as_ref())
            .any(|name| names.contains(name))
        {
            return None;
        }
        (!inputs.is_empty()).then_some(inputs)
    }
    /// Freeze the original sources of a delayed bus, rechecking the exact set
    /// shown in the warning. Stateful effects must continue to process across
    /// loop boundaries and seeks, so freeze only their input audio.
    pub fn freeze_bus_inputs(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        bus: usize,
        expected: &[usize],
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        if self.freezable_bus_inputs(bus).as_deref() != Some(expected) {
            return Err("Inputs changed. Start Freeze again.".into());
        }
        let jobs = expected.iter().map(|&i| (i, None)).collect::<Vec<_>>();
        self.freeze_sources(project, pool, &jobs, reserved, watch, true)
    }

    /// Render these tracks, each through its inserts or up to the one named,
    /// and play the audio in their place. Names in `reserved` belong to files
    /// that undo may still need. Returns the new files.
    pub fn freeze_tracks(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &[(usize, Option<usize>)],
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        self.freeze_sources(project, pool, tracks, reserved, watch, false)
    }

    fn freeze_sources(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &[(usize, Option<usize>)],
        reserved: &Reserved,
        watch: &Watch,
        bus_inputs: bool,
    ) -> Result<Vec<NewFile>> {
        let stamp = self.free_stamp()?;
        stamp
            .checked_add(tracks.len() as u64)
            .ok_or("freeze limit")?;
        let mut jobs = Vec::new();
        let mut seen = BTreeSet::new();
        for &(i, up_to) in tracks {
            let track = self.source(i)?;
            track.check_not_master("frozen")?;
            if !self.is_shown(i) {
                return Err(format!("{} is hidden. Show it to freeze it.", track.name).into());
            }
            if track.frozen.is_some() || !seen.insert(i) {
                return Err(format!("{} is already frozen", track.name).into());
            }
            let inserts = if bus_inputs && !track.only_static_gains() {
                0
            } else {
                track.reach(up_to)?
            };
            jobs.push(Job {
                // Its input is only known by listening.
                freezing: true,
                detect: track.routing.auxiliary,
                ..Job::new(i, inserts)
            });
        }
        if jobs.is_empty() {
            return Err("select a track first".into());
        }
        let root = parent(project).canonicalize()?.join(FOLDER);
        let heard = self.heard()?;
        let off = self.grouping.uncompensated;
        let ways = routing::arrivals(&heard.tracks, self.sample_rate, off)?;
        let made = self.render(project, pool, &jobs, &root, "freeze", (reserved, watch))?;
        let mut doc = self.clone();
        for (n, (job, (mut sides, lead))) in jobs.iter().zip(made.clips).enumerate() {
            let more = sides.split_off(1);
            let clips = sides.remove(0);
            doc.tracks[job.track].frozen = Some(Box::new(Frozen {
                made: stamp + n as u64,
                inserts: job.inserts,
                lead,
                shift: match clips.is_empty() {
                    true => 0,
                    false => ways[job.track].ahead.max(0) - lead as i64,
                },
                clips,
                more,
            }));
        }
        if let Err(e) = doc.check_less(self) {
            return Err(render::discard(&made.files, e));
        }
        *self = doc;
        Ok(made.files)
    }
    /// Bring back the source and the inserts. Returns whether any was frozen.
    pub fn unfreeze_tracks(&mut self, tracks: &BTreeSet<usize>) -> bool {
        let chosen = self.tracks.iter_mut().enumerate();
        let chosen = chosen.filter(|(i, _)| tracks.contains(i));
        chosen.fold(false, |any, (_, t)| t.frozen.take().is_some() | any)
    }
}
/// Frozen audio is kept apart from recordings, beside the session.
const FOLDER: &str = "Rendered Files";
