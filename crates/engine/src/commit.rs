//! Tracks made from the sound of others, and tracks written to files.
use super::*;
use render::{Depth, Job, Mode, Watch};
use std::{collections::BTreeSet, ops::Range};

/// What becomes of a track once its sound is on another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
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
    /// Together behind the last source, instead of each behind its own.
    pub after_last: bool,
    pub source: Source,
}
/// The new tracks and the files they play.
#[derive(Debug, Default)]
pub struct Committed {
    pub tracks: BTreeSet<usize>,
    pub files: Vec<PathBuf>,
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
        if options.volume {
            (track.gain, track.gain_points, track.mute) = (1., Default::default(), false);
        }
        let mono = self.pan.is_some_and(|p| p.right.is_none());
        let sends = &mut track.routing.sends;
        sends.retain(|send| {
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
        watch: &Watch,
    ) -> Result<Committed> {
        let range = self.audible(options.range.as_ref())?;
        let mut jobs = Vec::new();
        for &i in &options.tracks {
            let track = self.tracks.get(i).ok_or("unknown track")?;
            jobs.push(Job {
                volume: options.volume,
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
        let mut files = Vec::new();
        let made = self
            .render(project, pool, &jobs, &root, "cm", watch, &mut files)
            .and_then(|clips| self.placed(options, &jobs, clips, last));
        match made {
            Ok((doc, tracks)) => {
                *self = doc;
                Ok(Committed { tracks, files })
            }
            Err(e) => {
                render::discard(&files);
                Err(e)
            }
        }
    }
    /// The part of a selection that lies inside the session.
    fn audible(&self, range: Option<&Range<u64>>) -> Result<Option<Range<u64>>> {
        let Some(range) = range else {
            return Ok(None);
        };
        let range = range.start..range.end.min(self.extent()?);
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
        let mut names = self
            .tracks
            .iter()
            .map(|t| t.name.clone())
            .collect::<BTreeSet<_>>();
        let mut made = jobs.iter().zip(clips).map(|(job, clips)| {
            let source = &self.tracks[job.track];
            let mut tries = (1..).map(|n| match n {
                1 => format!("{}.cm", source.name),
                n => format!("{}.cm{n}", source.name),
            });
            let name = tries.find(|n| !names.contains(n)).ok_or("no name left")?;
            names.insert(name.clone());
            Ok(source.committed(name, options, job.inserts, clips))
        });
        let mut doc = self.clone();
        doc.tracks.clear();
        let (mut places, mut waiting) = (BTreeSet::new(), Vec::new());
        for (i, track) in self.tracks.iter().enumerate() {
            if options.tracks.contains(&i) {
                let new = made.next().ok_or("missing render")?;
                waiting.push(new.map_err(|e: &str| e)?);
                let mut old = track.clone();
                old.mute |= options.source == Source::Mute;
                if options.source != Source::Delete {
                    doc.tracks.push(old);
                }
            } else {
                doc.tracks.push(track.clone());
            }
            if i == last || !options.after_last {
                for new in waiting.drain(..) {
                    places.insert(doc.tracks.len());
                    doc.tracks.push(new);
                }
            }
        }
        if options.source == Source::Delete {
            self.unneeded(&doc, &options.tracks)?;
        }
        Ok((doc, places))
    }
    /// Refuse to delete tracks that others still play through or listen to.
    fn unneeded(&self, next: &Self, gone: &BTreeSet<usize>) -> Result<()> {
        for name in gone.iter().map(|&i| &self.tracks[i].name) {
            if next.tracks.iter().any(|t| t.name == *name) {
                continue;
            }
            let uses = |t: &&Track| {
                let r = &t.routing;
                r.output.as_ref() == Some(name)
                    || r.sends.iter().any(|s| s.bus == *name)
                    || t.inserts.iter().any(|i| i.key.as_ref() == Some(name))
            };
            if let Some(user) = next.tracks.iter().find(uses) {
                return Err(format!(
                    "{} still goes to {name}, so it cannot be deleted",
                    user.name
                )
                .into());
            }
        }
        let tempos =
            |doc: &Self| Ok::<_, Box<dyn std::error::Error>>(midi::Score::compile(doc)?.tempos());
        if tempos(self)? != tempos(next)? {
            return Err(
                "a source track holds the tempo of the session, so it cannot be deleted".into(),
            );
        }
        Ok(())
    }

    /// Write each track to files of its own. Existing files are never touched.
    pub fn bounce_tracks(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        options: &Bounce,
        watch: &Watch,
    ) -> Result<Vec<PathBuf>> {
        let base = options.name.trim();
        let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
        if base.is_empty() || base.starts_with('.') || base.contains(odd) {
            return Err("this name cannot be used for a file".into());
        }
        let range = self.audible(options.range.as_ref())?;
        let mut jobs = Vec::new();
        for (n, &i) in options.tracks.iter().enumerate() {
            let track = self.tracks.get(i).ok_or("unknown track")?;
            let name = match options.tracks.len() {
                1 => base.to_owned(),
                _ => format!("{base}_{}_{}", render::safe(&track.name), n + 1),
            };
            let paths =
                [".wav", ".L.wav", ".R.wav"].map(|end| options.folder.join(name.clone() + end));
            if let Some(path) = paths.iter().find(|p| p.symlink_metadata().is_ok()) {
                return Err(format!("{} already exists", path.display()).into());
            }
            let job = Job {
                volume: options.volume,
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
        let mut files = Vec::new();
        let done = std::fs::create_dir_all(&options.folder)
            .map_err(Into::into)
            .and_then(|()| {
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
                        let file =
                            piece.copy(&options.folder, self.sample_rate, mode, options.depth)?;
                        file.as_file().sync_all()?;
                        file.persist_noclobber(path)
                            .map_err(|e| format!("{}: {}", path.display(), e.error))?;
                        files.push(path.clone());
                    }
                }
                watch.reach(1.)
            });
        match done {
            Ok(()) => Ok(files),
            Err(e) => {
                render::discard(&files);
                Err(e)
            }
        }
    }
}
