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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<Clip>,
}

impl Track {
    /// The clips on the timeline and those of the frozen audio.
    pub(super) fn recordings(&self) -> impl Iterator<Item = &Clip> {
        self.clips.iter().chain(self.heard_frozen())
    }
    fn heard_frozen(&self) -> &[Clip] {
        self.frozen.as_ref().map_or(&[], |f| &f.clips)
    }
    pub(super) fn recordings_mut(&mut self) -> impl Iterator<Item = &mut Clip> {
        let frozen = self.frozen.iter_mut().flat_map(|f| &mut f.clips);
        self.clips.iter_mut().chain(frozen)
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
    fn same_source(&self, other: &Self, inserts: usize) -> bool {
        let notes = |t: &Self| t.midi.as_ref().map(|m| (m.events.clone(), m.ppq, m.patch));
        self.clips == other.clips
            && notes(self) == notes(other)
            && self.inserts.get(..inserts) == other.inserts.get(..inserts)
    }
}

impl Session {
    /// The end of everything on the timeline, frozen or not.
    pub(super) fn extent(&self) -> Result<u64> {
        let clips = self.tracks.iter().flat_map(Track::recordings);
        let ends = clips.map(|c| c.start.checked_add(c.frames).ok_or("timeline overflow"));
        let last = ends.collect::<std::result::Result<Vec<_>, _>>()?;
        let last = last.into_iter().max().unwrap_or_default();
        let score = midi::Score::compile(self)?.end;
        Ok(last.max(score).max(self.minimum_frames.unwrap_or_default()))
    }
    /// The session with every frozen track as it plays, on the same tracks and
    /// insert slots. The same session if nothing is frozen.
    pub(super) fn played(&self) -> Result<Cow<'_, Self>> {
        if self.tracks.iter().all(|t| t.frozen.is_none()) {
            return Ok(Cow::Borrowed(self));
        }
        let mut doc = self.clone();
        doc.minimum_frames = Some(self.extent()?);
        for track in &mut doc.tracks {
            let Some(frozen) = track.frozen.take() else {
                continue;
            };
            let slots = track.inserts.get_mut(..frozen.inserts);
            let slots = slots.ok_or_else(|| format!("invalid frozen audio on {}", track.name))?;
            // An unavailable plug-in keeps its slot and passes the audio on.
            slots.fill(plugins::Insert::standing_in(Default::default()));
            track.clips = frozen.clips;
            track.routing.frozen = true;
            if let Some(midi) = &mut track.midi {
                // The tempo stays, the notes are in the audio.
                Arc::make_mut(&mut midi.events).retain(|e| !matches!(e.status >> 4, 8 | 9));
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
        Ok(())
    }
    /// Render these tracks, each through its inserts or up to the one named,
    /// and play the audio in their place. Returns the new files.
    pub fn freeze_tracks(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &[(usize, Option<usize>)],
        watch: &Watch,
    ) -> Result<Vec<PathBuf>> {
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let stamp = u64::try_from(stamp.as_nanos())?;
        let mut jobs = Vec::new();
        let mut seen = BTreeSet::new();
        for &(i, up_to) in tracks {
            let track = self.tracks.get(i).ok_or("unknown track")?;
            if track.frozen.is_some() || !seen.insert(i) {
                return Err(format!("{} is already frozen", track.name).into());
            }
            let inserts = track.reach(up_to)?;
            jobs.push(Job {
                // Its input is only known by listening.
                detect: track.routing.auxiliary,
                ..Job::new(i, inserts)
            });
        }
        if jobs.is_empty() {
            return Err("select a track first".into());
        }
        let root = parent(project).canonicalize()?.join(FOLDER);
        let mut files = Vec::new();
        let made = self.render(project, pool, &jobs, &root, "freeze", watch, &mut files);
        let made = match made {
            Ok(made) => made,
            Err(e) => {
                render::discard(&files);
                return Err(e);
            }
        };
        for (n, (job, clips)) in jobs.iter().zip(made).enumerate() {
            self.tracks[job.track].frozen = Some(Box::new(Frozen {
                made: stamp + n as u64,
                inserts: job.inserts,
                clips,
            }));
        }
        Ok(files)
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
