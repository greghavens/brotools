//! The PTX file an open session came from, and goes back into.
use super::notice::Notice;
use super::{
    Before, Earlier, FileId, Place, Sources, container,
    document::{Document, Unread},
    exactly, identity,
    links::Links,
    local_audio, newcomers, read, recordings,
    seconds::{Answers, Seconds},
    stale::Stale,
};
use brotools_engine::{Result, Session, file_sha256, replace_keeping, sha256};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;

/// The track numbers in the mixer strips of a rewritten document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Strips {
    /// Nothing to say about them.
    Fine,
    /// They look wrong and are still as they were. Without `tracks`, only those of
    /// other playlists do.
    Repairable { tracks: bool },
    /// They looked wrong and follow the order of the strips now.
    Repaired,
    /// They are wrong, and the right ones cannot be told.
    Wrong,
}
/// A document with the edits of a session in it. Nothing is on disk yet.
pub struct Rewritten {
    pub bytes: Vec<u8>,
    /// The same as `missing`, with the tracks that they are about.
    pub(super) notices: Vec<Notice>,
    /// Edits the document could not take, one per line. A reason can follow them.
    pub missing: Vec<String>,
    /// How many of those lines are edits.
    pub edits: usize,
    /// MIDI tracks whose controllers the session is without, as an earlier version read
    /// it, and which have them again when the file is opened.
    pub returning: Vec<String>,
    pub strips: Strips,
    /// Controls whose second value looks like an earlier version left it behind.
    pub seconds: Seconds,
    /// What earlier versions left behind and cannot be repaired.
    pub stale: Stale,
    /// What opening the document shows.
    pub reopened: Session,
    /// The same with the sides of stereo tracks apart, as the document has them.
    pub(super) parted: Session,
    /// Tracks of the session that the opened file does not have, by their place, with
    /// the origin that they have from now on. Only for when the file is written.
    pub numbers: Vec<(usize, u64)>,
    /// The first number that none of them ever had.
    pub(super) next: u64,
}
impl Rewritten {
    /// Repairs the second values that the user was asked about, or leaves them.
    pub fn answer_seconds(&mut self, repair: bool) -> Result<()> {
        self.seconds.answer(&mut self.bytes, repair)
    }
}
/// The recordings that a save to another folder takes along.
#[derive(Default)]
pub struct Copies {
    files: Vec<Recording>,
    /// Recordings the document lists that cannot be copied, and why.
    pub absent: Vec<String>,
}
struct Recording {
    /// As the document has it.
    name: String,
    from: PathBuf,
    to: PathBuf,
    sha256: String,
}
impl Recording {
    fn foreign(&self) -> Box<dyn std::error::Error> {
        let to = self.to.display();
        format!("{to} is not the recording of this session").into()
    }
}
/// Size, times of the last change, and which file it is.
type Stamp = (u64, std::time::SystemTime, (i64, i64), FileId);
fn stamp(path: &Path) -> Result<Stamp> {
    let id = identity(path)?;
    let about = fs::metadata(path)?;
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        (about.ctime(), about.ctime_nsec())
    };
    #[cfg(not(unix))]
    let changed = (0, 0);
    Ok((about.len(), about.modified()?, changed, id))
}
/// Opening refuses two recordings in one stored file, so a save does as well.
fn apart<'a>(files: impl Iterator<Item = &'a Path>) -> Result<()> {
    let mut seen = HashMap::new();
    for file in files {
        if let Some(other) = seen.insert(identity(file)?, file)
            && other != file
        {
            let (a, b) = (other.display(), file.display());
            return Err(format!("{a} and {b} are one file, but two recordings").into());
        }
    }
    Ok(())
}
/// A session after its file was written to another place.
pub struct Moved {
    pub original: Original,
    pub session: Session,
    /// What opening the new file shows.
    pub reopened: Session,
    /// Folders before and after, unless the session stayed in its folder.
    away: Option<(PathBuf, PathBuf)>,
    copies: Copied,
}
/// Where each recording went, and its identity.
type Copied = BTreeMap<PathBuf, (PathBuf, String)>;
impl Moved {
    pub fn left_folder(&self) -> bool {
        self.away.is_some()
    }
    /// Whether a path that the session used before still leads to the same
    /// recording.
    pub fn keeps(&self, media: &Path, sha256: Option<&str>) -> bool {
        let Some((old, new)) = &self.away else {
            return true;
        };
        if media.is_absolute() {
            return true;
        }
        let Ok(from) = old.join(media).canonicalize() else {
            return false;
        };
        let copy = self.copies.get(&from);
        copy.is_some_and(|(to, is)| *to == new.join(media) && sha256 == Some(is))
    }
}
#[derive(Clone)]
pub struct Original {
    path: PathBuf,
    /// The document as it was opened. Tracks know their place in this one, so
    /// every save starts from it.
    raw: Arc<Vec<u8>>,
    /// What this session last read from the file or wrote to it. Missing when
    /// the file held something else by the time a session was recovered.
    disk: Option<Arc<Vec<u8>>>,
    /// The session that `disk` was written from, if this one wrote it.
    last: Option<Arc<Session>>,
    /// Folder the user picked for the recordings.
    audio: Option<PathBuf>,
    /// The native project that media paths are relative to.
    project: PathBuf,
    /// The user wants to keep track numbers that look wrong.
    kept: bool,
    /// What the user decided about old second values, in saves that are done. Every
    /// save starts from `raw`, which has them again.
    answers: Answers,
    /// The session came from an autosave of an earlier version, which showed mutes
    /// that move as part of the volume.
    folded: bool,
    /// What the version that it came from did not read. It keeps what it plays.
    bare: Unread,
    /// The number for the next track that `raw` does not have. None is used twice, also
    /// if its track is gone.
    next: u64,
    /// The document is made here, and all of it is known.
    ours: bool,
}
/// Where a recovered session belongs.
#[derive(Serialize, Deserialize)]
struct Note {
    path: PathBuf,
    audio: Option<PathBuf>,
    project: PathBuf,
    opened: String,
    disk: Option<String>,
    /// The session that the file was written from.
    #[serde(default)]
    last: Option<Session>,
    /// Mutes that move are apart from the volume. Earlier versions do not say this.
    #[serde(default)]
    mutes_apart: bool,
    /// Controllers were read. Earlier versions do not say this.
    #[serde(default)]
    controllers: bool,
    /// The same for comments of tracks.
    #[serde(default)]
    comments: bool,
    #[serde(default)]
    folders: bool,
    /// And for the numbers of colors.
    #[serde(default)]
    colors: bool,
    /// For groups of tracks.
    #[serde(default)]
    groups: bool,
    /// And for the moves of a bypass.
    #[serde(default)]
    bypasses: bool,
    /// For those of other controls of plug-ins.
    #[serde(default)]
    moves: bool,
    /// And for Master Faders.
    #[serde(default)]
    masters: bool,
    #[serde(default)]
    next: u64,
}

fn folder(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
/// Writes a file that must not exist yet, whole or not at all. The check runs
/// last, when only the name is missing.
pub(super) fn publish(
    path: &Path,
    write: impl FnOnce(&mut NamedTempFile) -> Result<()>,
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut temp = NamedTempFile::new_in(folder(path))?;
    write(&mut temp)?;
    temp.as_file().sync_all()?;
    check()?;
    temp.persist_noclobber(path)
        .map_err(|e| format!("{}: {}", path.display(), e.error))?;
    Ok(())
}

impl Copies {
    /// Copies what is not there yet.
    pub(super) fn carry_out(&self, home: &Path) -> Result<()> {
        for Recording {
            from, to, sha256, ..
        } in &self.files
        {
            if !to.starts_with(home) {
                return Err("the copies were planned for another folder".into());
            }
            if !to.try_exists()? {
                if !folder(to).is_dir() {
                    fs::create_dir(folder(to))?;
                }
                let write = |file: &mut NamedTempFile| {
                    let changed = fs::metadata(from)?.modified()?;
                    crate::copy_recording(from, file)?;
                    // The document holds the date of the recording.
                    file.as_file().set_modified(changed)?;
                    match file_sha256(file.path())? == *sha256 {
                        true => Ok(()),
                        false => Err(format!("{} changed, save again", from.display()).into()),
                    }
                };
                publish(to, write, || Ok(()))?;
            }
        }
        Ok(())
    }
    /// Looks the recordings up the way opening the new file will. Each name has
    /// to lead to the planned one. Returns how the files look on disk.
    fn look(&self, home: &Path) -> Result<Vec<Stamp>> {
        let there = local_audio(home)?;
        let look = |r: &Recording| {
            let name = r.to.file_name().unwrap_or_default().to_string_lossy();
            let all = there.get(&name.to_lowercase());
            let found = exactly(all.map_or(&[][..], Vec::as_slice), &name);
            if found != [&r.to] {
                return Err(r.foreign());
            }
            stamp(&r.to)
        };
        let stamps = self.files.iter().map(look).collect::<Result<_>>()?;
        apart(self.files.iter().map(|r| r.to.as_path()))?;
        Ok(stamps)
    }
    /// Fails if anything changed since these stamps were taken.
    pub(super) fn unchanged(&self, home: &Path, stamps: &[Stamp]) -> Result<()> {
        let now = self.look(home)?;
        let mut pairs = self.files.iter().zip(now.iter().zip(stamps));
        match pairs.find(|(_, (a, b))| a != b) {
            Some((file, _)) => Err(file.foreign()),
            None => Ok(()),
        }
    }
    /// Checks the contents of every recording. The stamps are older than that,
    /// so a change in between shows as well.
    pub(super) fn confirm(&self, home: &Path) -> Result<Vec<Stamp>> {
        let stamps = self.look(home)?;
        for file in &self.files {
            if file_sha256(&file.to)? != file.sha256 {
                return Err(file.foreign());
            }
        }
        self.unchanged(home, &stamps)?;
        Ok(stamps)
    }
    /// Where each file goes.
    fn places(&self) -> Copied {
        let place = |r: &Recording| (r.from.clone(), (r.to.clone(), r.sha256.clone()));
        self.files.iter().map(place).collect()
    }
}

impl Original {
    pub(crate) fn new(path: &Path, raw: Vec<u8>, audio: Option<&Path>, project: &Path) -> Self {
        let raw = Arc::new(raw);
        Self {
            path: path.to_owned(),
            disk: Some(raw.clone()),
            last: None,
            raw,
            audio: audio.map(Path::to_owned),
            project: project.to_owned(),
            kept: false,
            answers: Answers::new(),
            folded: false,
            bare: Default::default(),
            next: 0,
            ours: false,
        }
    }
    /// For a document that an export begins with.
    pub(super) fn blank(path: &Path, raw: Vec<u8>, project: &Path) -> Self {
        Self {
            ours: true,
            ..Self::new(path, raw, None, project)
        }
    }
    /// A clip and its hidden notes travel together. Locks and group membership
    /// must never be bypassed by moving the complete performance to another row.
    fn exchangeable(t: &brotools_engine::Track) -> bool {
        t.frozen.is_none()
            && t.midi.is_some()
            && !t.props.sheet_rules
            && t.props.notes_end.is_none()
            && t.clips.iter().all(|c| {
                c.holds_notes()
                    && !c.props.lock.edit
                    && !c.props.lock.time
                    && c.props.groups.is_empty()
                    && c.props.ungrouped.is_empty()
            })
    }

    /// Resolve candidates only on request. Switching checks event compatibility again.
    pub fn instrument_choices(&self, doc: &Session, at: usize) -> Result<Vec<usize>> {
        let mut rows = std::collections::BTreeMap::new();
        for (i, t) in doc.tracks.iter().enumerate() {
            if let Some(origin) = t.origin {
                let row = Self::exchangeable(t).then_some(i);
                rows.entry(origin).and_modify(|v| *v = None).or_insert(row);
            }
        }
        let mut choices = Vec::new();
        for (main, alt) in super::playlists::instrument_pairs(&self.raw)? {
            if let (Some(Some(a)), Some(Some(b))) = (rows.get(&main), rows.get(&alt))
                && doc.tracks[*a].props.note_clips == doc.tracks[*b].props.note_clips
            {
                if *a == at {
                    choices.push(*b);
                } else if *b == at {
                    choices.push(*a);
                }
            }
        }
        Ok(choices)
    }

    /// Exchange the performances, never strip identity, patches or conductor events.
    pub fn switch_instrument(&self, doc: &mut Session, a: usize, b: usize) -> Result<()> {
        let origin = |i: usize| -> Result<u64> {
            let t = doc.tracks.get(i).ok_or("missing instrument")?;
            let id = t.origin.ok_or("not an imported instrument")?;
            if !Self::exchangeable(t)
                || doc
                    .tracks
                    .iter()
                    .filter(|other| other.origin == Some(id))
                    .count()
                    != 1
            {
                return Err(
                    "select unique unfrozen instrument rows with unlocked, ungrouped MIDI clips and standard track ends".into(),
                );
            }
            Ok(id)
        };
        super::playlists::instrument_pair(&self.raw, origin(a)?, origin(b)?)?;
        if doc.tracks[a].props.note_clips != doc.tracks[b].props.note_clips {
            return Err("show the same MIDI view on both instrument rows".into());
        }
        let first = doc.tracks[a].midi.as_ref().ok_or("missing MIDI")?;
        let second = doc.tracks[b].midi.as_ref().ok_or("missing MIDI")?;
        if first.ppq != second.ppq || first.format != second.format {
            return Err("the MIDI clocks differ".into());
        }
        use brotools_engine::midi::{Event, MidiTrack};
        let combine = |own: &MidiTrack, other: &MidiTrack| -> Result<Arc<Vec<Event>>> {
            let mut events = own
                .events
                .iter()
                .filter(|e| e.meta.is_some() && e.meta != Some(47))
                .cloned()
                .collect::<Vec<_>>();
            for event in other.events.iter().filter(|e| e.meta.is_none()) {
                if !matches!(event.status >> 4, 8 | 9 | 11) {
                    return Err("unsupported instrument playlist events".into());
                }
                events.push(event.clone());
            }
            events.sort_by_key(|e| e.tick);
            let mut end = other
                .events
                .last()
                .filter(|e| e.meta == Some(47))
                .cloned()
                .ok_or("missing MIDI end")?;
            // PTX import ends each sheet on its last event. A later tempo
            // change belongs to the conductor, never to the exchanged take.
            if end.tick != other.events.iter().rev().nth(1).map_or(0, |e| e.tick) {
                return Err("a custom MIDI end cannot be exchanged".into());
            }
            end.tick = events.last().map_or(0, |e| e.tick);
            events.push(end);
            Ok(Arc::new(events))
        };
        let exchange = |next: &mut Session| -> Result<()> {
            let [first, second] = next
                .tracks
                .get_disjoint_mut([a, b])
                .map_err(|_| "select two different tracks")?;
            let left = first.midi.as_mut().ok_or("missing MIDI")?;
            let right = second.midi.as_mut().ok_or("missing MIDI")?;
            let events = (combine(left, right)?, combine(right, left)?);
            (left.events, right.events) = events;
            std::mem::swap(&mut first.clips, &mut second.clips);
            Ok(())
        };
        if [a, b]
            .iter()
            .all(|&i| doc.tracks[i].clips.is_empty() && !doc.tracks[i].props.note_clips)
        {
            return exchange(doc);
        }
        // The new sheet can have different event indices because conductor
        // metadata stays on its track. Settle them before publication, and
        // verify that the inverse restores every item, even outside a trim.
        let switched = |before: &Session| -> Result<Session> {
            let mut next = before.clone();
            exchange(&mut next)?;
            let sheets = [a, b].map(|i| next.tracks[i].midi.clone());
            next.settle_note_clips(Some(before))?;
            if [a, b].map(|i| next.tracks[i].midi.clone()) != sheets {
                return Err("MIDI clip edits would change the exchanged events".into());
            }
            Ok(next)
        };
        let next = switched(doc)?;
        // A newly displayed clip acquires its source identity on the
        // first settle. Compare against the same native windows, including
        // every event outside the visible range, without editing the source.
        let score = brotools_engine::midi::Score::compile(doc)?;
        let mut expected = doc.clone();
        for i in [a, b] {
            for clip in &mut expected.tracks[i].clips {
                clip.props.notes = Some(clip.note_window(&score)?);
            }
        }
        if switched(&next)? != expected {
            return Err(
                "MIDI clip edits cannot be exchanged without changing their contents".into(),
            );
        }
        *doc = next;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn project(&self) -> &Path {
        &self.project
    }
    /// Folder the user picked for the recordings.
    pub fn audio(&self) -> Option<&Path> {
        self.audio.as_deref()
    }
    /// False if the file is not the version this session knows. It can only be
    /// saved under another name then.
    pub fn replaceable(&self) -> bool {
        self.disk.is_some()
    }
    /// Whether both know the file with the same contents.
    pub fn same_version(&self, other: &Self) -> bool {
        self.disk.is_some() && self.disk == other.disk
    }
    /// Gives the tracks of a session that belongs to `other` the places that they
    /// have in this document. Both come from the same file.
    pub fn adopt(&self, session: &mut Session, other: &Self) -> Result<()> {
        if self.raw != other.raw {
            let (from, to) = (Document::decode(&other.raw)?, Document::decode(&self.raw)?);
            let new = newcomers::places(&other.raw, session, &to);
            Links::between(&from, &to).with(new).carry(session);
        }
        Ok(())
    }
    fn recordings(&self) -> &Path {
        self.audio.as_deref().unwrap_or(folder(&self.path))
    }
    /// The user keeps track numbers that look wrong, until the file is opened again.
    pub fn keep_numbers(&mut self) {
        self.kept = true;
    }
    pub fn numbers_kept(&self) -> bool {
        self.kept
    }
    /// Puts the edits of a session into the document and reads the result. Track
    /// numbers that look wrong stay.
    pub fn rewrite(&self, session: &Session) -> Result<Rewritten> {
        self.write(session, false, false)
    }
    pub(super) fn write_export(&self, session: &Session, direct_mono: bool) -> Result<Rewritten> {
        self.write(session, false, self.ours && direct_mono)
    }
    /// The same, and puts track numbers right that look wrong. Another program can
    /// have meant them, so the user has to decide this.
    pub fn rewrite_repaired(&self, session: &Session) -> Result<Rewritten> {
        self.write(session, true, false)
    }
    /// A split, clip mute, or edit beyond a trim can leave every event on
    /// the sheet unchanged. Compare to the windows the sheet itself makes
    /// so only irreproducible native details keep recovery active.
    fn omitted_layouts(session: &Session, sheet: &Session) -> Result<Vec<Notice>> {
        let mut layouts = Vec::new();
        let rows = session
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.clips.iter().any(|c| c.holds_notes()) || t.props.notes_end.is_some())
            .collect::<Vec<_>>();
        if !rows.is_empty() {
            let mut generated = sheet.clone();
            for &(at, _) in &rows {
                generated.tracks[at].props.note_clips = true;
            }
            generated.settle_note_clips(None)?;
            let score = brotools_engine::midi::Score::compile(&generated)?;
            for (at, track) in rows {
                let fresh = &mut generated.tracks[at];
                let mut differs = false;
                // The first trim or tempo change initializes an otherwise
                // lazy source identity even on an untouched window.
                if track.clips.iter().any(|c| c.holds_notes()) {
                    differs = track.clips.len() != fresh.clips.len();
                    for (clip, window) in track.clips.iter().zip(&mut fresh.clips) {
                        if clip != window {
                            window.props.notes = Some(window.note_window(&score)?);
                            differs |= clip != window;
                        }
                    }
                }
                if differs {
                    let detail = "Native MIDI clip positions, names and mutes require a native session to retain the edited layout";
                    layouts.push(Notice::detail(at, &track.name, detail));
                }
                if track.props.notes_end != fresh.props.notes_end {
                    let detail = "The original MIDI end before clip extensions is omitted. Save a native session to keep it";
                    layouts.push(Notice::detail(at, &track.name, detail));
                }
            }
        }
        if session.loose.iter().any(|clip| clip.holds_notes()) {
            layouts.push(Notice::from(
                "Unplaced MIDI clips are omitted. Save a native session to keep them".to_owned(),
            ));
        }
        Ok(layouts)
    }

    // Bent(0) is exactly x + 0*x*(1-x) on both sides. Only normalize
    // this native setting on the write copy. Keep all the usual checks
    // for cut ramps, overlapping clips and unknown original curve IDs.
    fn straight_fades(sheet: &mut Session, omitted: &mut Vec<Notice>) {
        use brotools_engine::FadeShape;
        for (at, track) in sheet.tracks.iter_mut().enumerate() {
            let mut changed = false;
            for fade in track.clips.iter_mut().filter_map(|c| c.fades.as_mut()) {
                for (length, shape) in [
                    (fade.fade_in, &mut fade.in_shape),
                    (fade.fade_out, &mut fade.out_shape),
                ] {
                    if length > 0 && *shape == FadeShape::Bent(0) {
                        *shape = FadeShape::Linear;
                        changed = true;
                    }
                }
            }
            if changed {
                let detail = "neutral bend settings on fades. PTX stores straight fades. Save a native session to keep the adjustable shape";
                omitted.push(Notice::detail(at, &track.name, detail));
            }
        }
    }

    fn write(&self, session: &Session, repair: bool, direct_mono: bool) -> Result<Rewritten> {
        if session.tracks.iter().any(|t| t.has_clip_properties()) {
            return Err("Write or clear MIDI clip properties before saving PTX".into());
        }
        let picked = self.audio.is_some();
        // The file gets the event sheet, not native clip windows. Merely
        // displaying that sheet as clips is reproducible on reopening.
        let mut sheet = session.without_note_clips();
        let mut omitted = Self::omitted_layouts(session, &sheet)?;
        Self::straight_fades(&mut sheet, &mut omitted);
        let session = &sheet;
        let last = match (&self.last, &self.disk) {
            (Some(last), _) => Before::Known(last),
            (None, Some(disk)) if disk != &self.raw => Before::File(disk),
            _ => Before::Nothing,
        };
        let audio = self.recordings();
        let disk = self.disk.as_ref().filter(|d| **d != self.raw);
        let earlier = Earlier {
            disk: disk.map(|d| d.as_slice()),
            repair,
            folded: self.folded,
            bare: self.bare,
            next: self.next,
            ours: self.ours,
            direct_mono,
            ..last.into()
        };
        let mut out = super::save(&self.raw, audio, picked, &self.project, session, earlier)?;
        if !omitted.is_empty() {
            let reasons = out.notices.split_off(out.edits);
            out.notices.extend(omitted);
            out.edits = out.notices.len();
            out.notices.extend(reasons);
            out.missing = out.notices.iter().map(Notice::to_string).collect();
        }
        out.seconds = Seconds::settle(&mut out.bytes, &self.answers)?;
        out.stale = Stale::of(&out.bytes);
        if self.bare.controllers {
            out.returning = Document::decode(&out.bytes)?.controlled();
        }
        Ok(out)
    }
    /// Replaces the file, if it still is what it was. Returns the backup of it,
    /// or nothing if the file already holds these bytes.
    pub fn replace(&mut self, out: Rewritten) -> Result<Option<PathBuf>> {
        self.replace_keeping(out, 0)
    }
    /// The same, and only so many newest backups stay. Zero is for all.
    pub fn replace_keeping(&mut self, out: Rewritten, most: usize) -> Result<Option<PathBuf>> {
        let answers = out.seconds.answers();
        let bytes = out.bytes;
        let known = self
            .disk
            .as_ref()
            .ok_or("the file changed on disk, use Save As")?;
        if bytes == **known && read(&self.path)? == bytes {
            self.last = Some(Arc::new(out.parted));
            self.answers.extend(answers);
            self.next = out.next;
            return Ok(None);
        }
        let backup = replace_keeping(&self.path, known, &bytes, ".ptx", most)?;
        self.disk = Some(Arc::new(bytes));
        self.last = Some(Arc::new(out.parted));
        self.answers.extend(answers);
        self.next = out.next;
        Ok(Some(backup))
    }
    fn stays(&self, home: &Path) -> bool {
        let old = folder(&self.project).canonicalize();
        old.is_ok_and(|old| old == home)
    }
    /// Writes the document to a new file. In another folder, the recordings of
    /// the plan come along into Audio Files.
    pub fn save_as(
        &self,
        path: &Path,
        out: Rewritten,
        plan: &Copies,
        session: &Session,
    ) -> Result<Moved> {
        self.save_as_while(path, out, plan, session, || ())
    }
    /// `meanwhile` runs between the last change to the document and the check of
    /// the files it lists.
    pub(super) fn save_as_while(
        &self,
        path: &Path,
        out: Rewritten,
        plan: &Copies,
        session: &Session,
        meanwhile: impl FnOnce(),
    ) -> Result<Moved> {
        if path.symlink_metadata().is_ok() {
            return Err(format!("{} exists already, choose a new name", path.display()).into());
        }
        let home = folder(path).canonicalize()?;
        let project = path.with_extension("brotools");
        let mut session = session.clone();
        let mut answers = self.answers.clone();
        answers.extend(out.seconds.answers());
        let Rewritten {
            mut bytes,
            mut reopened,
            mut parted,
            next,
            ..
        } = out;
        let mut away = None;
        let mut copies = Copied::new();
        let mut audio = self.audio.clone();
        if !self.stays(&home) {
            plan.carry_out(&home)?;
            // The dates in the document are not older than these stamps.
            let seen = plan.look(&home)?;
            copies = plan.places();
            // Files that were there already have dates of their own.
            let files = plan.files.iter().map(|r| (r.name.as_str(), r.to.as_path()));
            bytes = recordings::redate(bytes, &self.raw, &files.collect())?;
            away = Some((folder(&self.project).canonicalize()?, home.clone(), seen));
            for session in [&mut session, &mut reopened, &mut parted] {
                *session = session.rebase(&self.project, &project)?;
                let clips = session.tracks.iter_mut().flat_map(|t| &mut t.clips);
                for (media, _) in clips.flat_map(|c| c.files_mut()) {
                    if let Some((copy, _)) = copies.get(&home.join(&*media)) {
                        *media = copy.strip_prefix(&home).unwrap_or(copy).to_owned();
                    }
                }
            }
            audio = None;
        }
        let write = |file: &mut NamedTempFile| Ok(file.write_all(&bytes)?);
        meanwhile();
        publish(path, write, || match &away {
            Some((.., seen)) => {
                plan.confirm(&home)?;
                plan.unchanged(&home, seen)
            }
            None => Ok(()),
        })?;
        let original = Self {
            path: path.to_owned(),
            raw: self.raw.clone(),
            disk: Some(Arc::new(bytes)),
            last: Some(Arc::new(parted)),
            audio,
            project,
            kept: self.kept,
            answers,
            folded: self.folded,
            bare: self.bare,
            next,
            ours: self.ours,
        };
        Ok(Moved {
            original,
            session,
            reopened,
            away: away.map(|(from, to, _)| (from, to)),
            copies,
        })
    }
    /// Which recordings a save to this file copies, and which it cannot. The
    /// recordings must be the ones that `out` was made with. Writes nothing.
    pub fn plan_copies(&self, path: &Path, out: &Rewritten) -> Result<Copies> {
        let home = &folder(path).canonicalize()?;
        if self.stays(home) {
            return Ok(Copies::default());
        }
        let mut heard = HashMap::new();
        let clips = out.parted.tracks.iter().flat_map(|t| &t.clips);
        for (media, sha256) in clips.flat_map(|c| c.files()) {
            if let Some(sha256) = sha256 {
                heard.insert(folder(&self.project).join(media).canonicalize()?, sha256);
            }
        }
        // The new recordings are in there as well.
        let doc = Document::decode(&out.bytes)?;
        let sources = Sources {
            doc: &doc,
            local: local_audio(self.recordings())?,
            place: Place::Keep(&self.project),
            chosen: self.audio.is_some(),
            claimed: HashMap::new(),
            mapped: BTreeMap::new(),
        };
        let target = home.join("Audio Files");
        // A name that is taken would leave two recordings to choose from.
        let there = local_audio(home)?;
        let mut plan = Copies::default();
        for (n, media) in doc.media.iter().enumerate() {
            let from = match sources.locate(n) {
                Ok(from) => from.canonicalize()?,
                Err(e) => {
                    plan.absent.push(format!("{e}, not copied"));
                    continue;
                }
            };
            // Names come from the document. None may lead out of the folder.
            if Path::new(&media.name).file_name() != Some(media.name.as_ref()) {
                return Err(format!("{} is not a file name", media.name).into());
            }
            let sha256 = file_sha256(&from)?;
            if heard.get(&from).is_some_and(|h| *h != sha256) {
                return Err(format!("{} changed, save again", from.display()).into());
            }
            let all = there.get(&media.name.to_lowercase());
            let all = all.map_or(&[][..], Vec::as_slice);
            // Names that differ only in capitals can both be in the session.
            let listed = |p: &PathBuf| {
                let mut names = doc.media.iter().map(|m| &m.name);
                names.any(|n| p.file_name() == Some(n.as_ref()))
            };
            let exact = exactly(all, &media.name);
            let to = match exact.as_slice() {
                [] if all.iter().all(listed) => target.join(&media.name),
                [one] if file_sha256(one)? == sha256 => one.to_path_buf(),
                _ => {
                    let name = &media.name;
                    return Err(format!("another {name} is in {}", home.display()).into());
                }
            };
            let name = media.name.clone();
            plan.files.push(Recording {
                name,
                from,
                to,
                sha256,
            });
        }
        let there = plan.files.iter().map(|r| r.to.as_path());
        apart(there.filter(|to| to.exists()))?;
        Ok(plan)
    }

    fn beside(snapshot: &Path) -> [PathBuf; 2] {
        [
            snapshot.with_extension("ptx"),
            snapshot.with_extension("ptx.json"),
        ]
    }
    /// Keeps the document next to an autosave, so that a recovered session can
    /// still be saved to its own file. Returns what was written.
    pub fn keep_beside(&self, snapshot: &Path) -> Result<Vec<PathBuf>> {
        let [document, note] = Self::beside(snapshot);
        publish(&document, |f| Ok(f.write_all(&self.raw)?), || Ok(()))?;
        let about = Note {
            path: std::path::absolute(&self.path)?,
            audio: self.audio.as_ref().map(std::path::absolute).transpose()?,
            project: std::path::absolute(&self.project)?,
            opened: sha256(&self.raw),
            disk: self.disk.as_ref().map(|d| sha256(d)),
            last: self.last.as_deref().cloned(),
            mutes_apart: !self.folded,
            controllers: !self.bare.controllers,
            comments: !self.bare.comments,
            folders: !self.bare.folders,
            colors: !self.bare.colors,
            groups: !self.bare.groups,
            bypasses: !self.bare.bypasses,
            moves: !self.bare.moves,
            masters: !self.bare.masters,
            next: self.next,
        };
        publish(
            &note,
            |f| Ok(serde_json::to_writer_pretty(f, &about)?),
            || Ok(()),
        )?;
        Ok(vec![document, note])
    }
    /// The file an autosaved session belongs to, if it is a PTX session.
    pub fn of_snapshot(snapshot: &Path) -> Result<Option<Self>> {
        let [document, note] = Self::beside(snapshot);
        if !note.try_exists()? {
            return Ok(None);
        }
        let about: Note = serde_json::from_slice(&fs::read(&note)?)?;
        let raw = read(&document)?;
        if sha256(&raw) != about.opened {
            return Err(format!("{} changed", document.display()).into());
        }
        // Another program may have saved the file since. Only the version that
        // the autosave knew can be replaced.
        let disk = read(&about.path).ok();
        let disk = disk.filter(|d| Some(sha256(d)) == about.disk).map(Arc::new);
        container::Container::parse(&raw)?;
        Ok(Some(Self {
            path: about.path,
            raw: Arc::new(raw),
            last: about.last.filter(|_| disk.is_some()).map(Arc::new),
            disk,
            audio: about.audio,
            project: about.project,
            kept: false,
            answers: Answers::new(),
            folded: !about.mutes_apart,
            bare: Unread {
                controllers: !about.controllers,
                comments: !about.comments,
                folders: !about.folders,
                colors: !about.colors,
                groups: !about.groups,
                bypasses: !about.bypasses,
                moves: !about.moves,
                masters: !about.masters,
            },
            next: about.next,
            ours: false,
        }))
    }
}
