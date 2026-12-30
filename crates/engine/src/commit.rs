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
}

impl Track {
    /// A strip of its own that keeps what the render left out.
    fn committed(&self, name: String, options: &Commit, inserts: usize, clips: Vec<Clip>) -> Self {
        let mut track = self.clone();
        track.name = name;
        (track.origin, track.take, track.midi, track.frozen) = (None, None, None, None);
        track.clips = clips;
        track.inserts.drain(..inserts);
        track.routing.auxiliary = false;
        track.props.mark = Mark::default();
        track.props.folder = None;
        if options.volume {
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
}

impl Session {
    /// Put the sound of these tracks on new audio tracks.
    pub fn commit_tracks(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Commit,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Committed> {
        // Both sides of a linked pair are one track.
        let mut options = options.clone();
        for i in options.tracks.clone() {
            self.source(i)?;
            options.tracks.extend(self.sides(i));
        }
        let options = &options;
        let range = self.audible(options.range.as_ref())?;
        let mut jobs = Vec::new();
        for &i in &options.tracks {
            let track = self.source(i)?;
            jobs.push(Job {
                volume: options.volume,
                masters: !options.groups,
                mute: options.volume,
                pan: options.pan,
                range: range.clone(),
                whole: options.consolidate,
                ..Job::new(i, track.reach(options.up_to)?)
            });
        }
        let last = *options.tracks.last().ok_or("select a track first")?;
        // Refuse before rendering what could not be put in place.
        let silent = vec![vec![]; jobs.len()];
        self.placed(options, &jobs, silent, last)?;
        let root = parent(project).canonicalize()?;
        let made = self.render(project, pool, &jobs, &root, "cm", (reserved, watch))?;
        match self.placed(options, &jobs, made.clips, last) {
            Ok((doc, tracks)) => {
                *self = doc;
                Ok(Committed {
                    tracks,
                    files: made.files,
                })
            }
            Err(e) => Err(render::discard(&made.files, e)),
        }
    }
    /// The part of a selection that lies inside the session.
    fn audible(&self, range: Option<&Range<u64>>) -> Result<Option<Range<u64>>> {
        let Some(range) = range else {
            return Ok(None);
        };
        let range = range.start..range.end.min(self.end()?);
        if range.is_empty() {
            return Err("select a range inside the session first".into());
        }
        Ok(Some(range))
    }
    fn placed(
        &self,
        options: &Commit,
        jobs: &[Job],
        clips: Vec<Vec<Clip>>,
        last: usize,
    ) -> Result<(Self, BTreeSet<usize>)> {
        let mut doc = self.clone();
        let count = self.tracks.len();
        let mut names = self.names();
        let mut lanes = automation::Products::default();
        let shut = takes::shut(&self.tracks);
        let mut anchors = Vec::new();
        for (job, clips) in jobs.iter().zip(clips) {
            let i = job.track;
            let source = &self.tracks[i];
            let mut tries = (1..).map(|n| match n {
                1 => format!("{}.cm", source.name),
                n => format!("{}.cm{n}", source.name),
            });
            let name = tries.find(|n| !names.contains(n)).ok_or("no name left")?;
            names.insert(name.clone());
            let mut new = source.committed(name, options, job.inserts, clips);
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
            doc.tracks.push(new);
            let near = if options.after_last { last } else { i };
            anchors.push(self.sides(near).last().copied().unwrap_or(near));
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

    /// Write each track to files of its own. Existing files are never touched.
    pub fn bounce_tracks(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Bounce,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let base = options.name.trim();
        let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
        if base.is_empty() || base.starts_with('.') || base.contains(odd) {
            return Err("this name cannot be used for a file".into());
        }
        let range = self.audible(options.range.as_ref())?;
        let mut jobs = Vec::new();
        for (n, &i) in options.tracks.iter().enumerate() {
            let track = self.source(i)?;
            let name = match options.tracks.len() {
                1 => base.to_owned(),
                _ => format!("{base}_{}_{}", render::safe(&track.name), n + 1),
            };
            let paths =
                [".wav", ".L.wav", ".R.wav"].map(|end| options.folder.join(name.clone() + end));
            if let Some(path) = paths.iter().find(|p| p.symlink_metadata().is_ok()) {
                return Err(format!("{} already exists", path.display()).into());
            }
            let needed = |p: &&PathBuf| reserved.contains(&editor::whole(p));
            if let Some(path) = paths.iter().find(needed) {
                return Err(format!("{} is still needed by this session", path.display()).into());
            }
            let job = Job {
                volume: options.volume,
                // A mute button does not empty the file, but moves belong to the mix.
                switched: options.volume,
                masters: true,
                pan: options.pan,
                range: range.clone(),
                whole: true,
                from_start: range.is_none(),
                ..Job::new(i, track.inserts.len())
            };
            jobs.push((job, paths));
        }
        if jobs.is_empty() {
            return Err("select a track first".into());
        }
        std::fs::create_dir_all(&options.folder)?;
        // Nothing shows in the folder before all of it is there.
        let mut ready = Vec::new();
        let count = jobs.len() as f32;
        for (n, (job, paths)) in jobs.iter().enumerate() {
            let progress = |share: f32| watch.reach((n as f32 + share) / count);
            let made = self.print_track(project, pool, job, &options.folder, progress)?;
            let Some(piece) = made.into_iter().next() else {
                let name = &self.tracks[job.track].name;
                return Err(format!("there is no audio on {name}").into());
            };
            let [whole, left, right] = paths;
            let both = [(Mode::Left, left), (Mode::Right, right)];
            let wide = piece.wide || job.pan;
            let wanted = match options.format {
                _ if !wide => vec![(Mode::Left, whole)],
                Format::Interleaved => vec![(Mode::Stereo, whole)],
                Format::Mono => vec![(Mode::Sum, whole)],
                Format::MultipleMono => both.to_vec(),
            };
            for (mode, path) in wanted {
                let (rate, depth) = (self.sample_rate, options.depth);
                let file = piece.copy(&options.folder, rate, mode, depth, watch)?;
                file.as_file().sync_all()?;
                ready.push((file, path));
            }
        }
        watch.reach(1.)?;
        let mut files = Vec::new();
        for (file, path) in ready {
            let made = watch.go_on().and_then(|()| {
                let made = NewFile::publish(file, path.clone());
                Ok(made.map_err(|e| format!("{}: {}", path.display(), e.error))?)
            });
            match made {
                Ok(made) => files.push(made),
                Err(e) => return Err(render::discard(&files, e)),
            }
        }
        Ok(files)
    }
}
