//! Media identity and source-preserving collection. Control thread only.
use super::{Result, Session, parent};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

pub(super) fn transfer(path: &Path, to: impl Write) -> Result<String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    drain(&file, path, to)
}
/// All of an open file from its beginning. The path is only told.
pub(super) fn drain(mut file: &File, path: &Path, mut to: impl Write) -> Result<String> {
    file.seek(io::SeekFrom::Start(0))?;
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(format!("expected regular media: {}", path.display()).into());
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut total = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hash.update(&buf[..n]);
        to.write_all(&buf[..n])?;
    }
    let after = file.metadata()?;
    if total != before.len() || total != after.len() || before.modified()? != after.modified()? {
        return Err(format!("changed during read: {}", path.display()).into());
    }
    Ok(hex(&hash.finalize()))
}
/// How much of a file is verified at once.
pub(super) const BLOCK: usize = 1 << 18;
/// Copy the selected bytes, checking the whole recording including its headers.
pub(super) fn transfer_window(
    path: &Path,
    out: &mut File,
    span: std::ops::Range<u64>,
) -> Result<String> {
    struct Window<'a> {
        output: &'a mut File,
        span: std::ops::Range<u64>,
        cursor: u64,
    }
    impl Write for Window<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let end = self.cursor + bytes.len() as u64;
            let lo = self.cursor.max(self.span.start);
            let hi = end.min(self.span.end);
            if lo < hi {
                self.output
                    .write_all(&bytes[(lo - self.cursor) as usize..(hi - self.cursor) as usize])?;
            }
            self.cursor = end;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.output.flush()
        }
    }
    let mut window = Window {
        output: out,
        span,
        cursor: 0,
    };
    let hash = transfer(path, &mut window)?;
    if window.cursor < window.span.end {
        return Err("the print ended before the requested range".into());
    }
    Ok(hash)
}
/// Hashes every block of what is written to it.
#[derive(Default)]
struct Blocks {
    done: Vec<[u8; 32]>,
    hash: Sha256,
    filled: usize,
    len: u64,
}
impl Write for Blocks {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(BLOCK - self.filled);
        self.hash.update(&bytes[..n]);
        self.filled += n;
        self.len += n as u64;
        if self.filled == BLOCK {
            self.flush()?;
        }
        Ok(n)
    }
    /// Ends the block, which only the last one needs from outside.
    fn flush(&mut self) -> io::Result<()> {
        if self.filled > 0 {
            self.done.push(self.hash.finalize_reset().into());
            self.filled = 0;
        }
        Ok(())
    }
}
/// A file too large to hold. Every block read is the one that was hashed.
pub(super) struct Verified {
    file: File,
    len: u64,
    blocks: Vec<[u8; 32]>,
    held: Vec<u8>,
    block: Option<usize>,
    at: u64,
}
/// Passes everything on until it is told to `stop`.
struct Until<'a, W>(W, &'a dyn Fn() -> bool);
impl<W: Write> Write for Until<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.1() {
            true => Err(io::Error::other("no longer wanted")),
            false => self.0.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl Verified {
    /// The identity of the file, and its contents.
    pub fn new(file: File, path: &Path, stop: &dyn Fn() -> bool) -> Result<(String, Self)> {
        let mut blocks = Blocks::default();
        let hash = drain(&file, path, Until(&mut blocks, stop))?;
        blocks.flush()?;
        let verified = Self {
            // As many bytes as were hashed, whatever the file grew to since.
            len: blocks.len,
            file,
            blocks: blocks.done,
            held: Vec::new(),
            block: None,
            at: 0,
        };
        Ok((hash, verified))
    }
    pub fn blocks(&self) -> Vec<[u8; 32]> {
        self.blocks.clone()
    }
}
impl Read for Verified {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let block = (self.at / BLOCK as u64) as usize;
        let Some(expected) = self.blocks.get(block) else {
            return Ok(0);
        };
        if self.block != Some(block) {
            self.block = None;
            self.held.clear();
            let start = (block * BLOCK) as u64;
            self.file.seek(io::SeekFrom::Start(start))?;
            let mut rest = (&mut self.file).take(BLOCK as u64);
            rest.read_to_end(&mut self.held)?;
            if Sha256::digest(&self.held)[..] != expected[..] {
                return Err(io::Error::other("recording changed during read"));
            }
            self.block = Some(block);
        }
        let from = (self.at % BLOCK as u64) as usize;
        let n = (&self.held[from.min(self.held.len())..]).read(out)?;
        self.at += n as u64;
        Ok(n)
    }
}
impl Seek for Verified {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let at = match to {
            io::SeekFrom::Start(n) => Some(n),
            io::SeekFrom::End(n) => self.len.checked_add_signed(n),
            io::SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}
fn hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}
/// The identity a file with these contents has.
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Whole-file identity used to associate a saved project with its transfer snapshot.
pub fn file_sha256(path: &Path) -> Result<String> {
    transfer(path, io::sink())
}

pub(super) fn listed(doc: &Session) -> Result<BTreeMap<PathBuf, Option<String>>> {
    let mut files = BTreeMap::new();
    for (media, identity) in sources(doc) {
        if let Some(hash) = identity
            && (hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        {
            return Err(format!("invalid SHA-256 on {}", media.display()).into());
        }
        let entry = files.entry(media.to_owned()).or_insert(None);
        if let Some(hash) = identity {
            if entry.as_ref().is_some_and(|previous| previous != hash) {
                return Err(format!("conflicting identities for {}", media.display()).into());
            }
            *entry = Some(hash.to_owned());
        }
    }
    Ok(files)
}
/// Every media reference of a session with its identity.
pub(super) fn sources(doc: &Session) -> impl Iterator<Item = (&Path, Option<&str>)> {
    let tracks = doc.tracks.iter().flat_map(|t| {
        let clips = t.recordings().chain(t.at_home()).flat_map(|c| c.sources());
        let sounds = t.inserts.iter().filter_map(|i| i.impulse.as_ref());
        clips.chain(sounds.map(|i| (i.media.as_path(), i.sha256.as_deref())))
    });
    tracks.chain(doc.loose.iter().flat_map(|c| c.sources()))
}
/// The same, to change them.
pub(super) fn references(
    doc: &mut Session,
) -> impl Iterator<Item = (&mut PathBuf, &mut Option<String>)> {
    let tracks = doc.tracks.iter_mut().flat_map(|t| {
        let frozen = t.frozen.iter_mut().flat_map(|f| f.every_mut());
        let home = t.props.clips_home.iter_mut().flat_map(|h| h.clips_mut());
        let clips = t.clips.iter_mut().chain(frozen).chain(home);
        let clips = clips.flat_map(|c| c.sources_mut());
        let sounds = t.inserts.iter_mut().filter_map(|i| i.impulse.as_mut());
        clips.chain(sounds.map(|i| (&mut i.media, &mut i.sha256)))
    });
    tracks.chain(doc.loose.iter_mut().flat_map(|c| c.sources_mut()))
}
impl super::plugins::Impulse {
    /// Refer to a sound file from this project, and to what it holds now.
    pub fn new(project: &Path, file: &Path) -> Result<Self> {
        let full = file.canonicalize()?;
        let root = parent(project).canonicalize()?;
        Ok(Self {
            media: super::portable_path(&full, &root),
            sha256: Some(file_sha256(&full)?),
        })
    }
    /// Why the file cannot be used at this rate, as its header tells.
    pub fn check(&self, project: &Path, rate: u32) -> Result<()> {
        let file = parent(project).join(&self.media);
        if !file.try_exists()? {
            return Err("this file is missing".into());
        }
        let form = super::wav::open(&file)
            .map_err(|e| format!("this file cannot be read ({e})"))?
            .spec();
        if form.sample_rate != rate {
            return Err(format!(
                "this file has {} Hz and the session {rate} Hz",
                form.sample_rate
            )
            .into());
        }
        if form.channels > 2 {
            return Err("this file has more than two channels".into());
        }
        Ok(())
    }
}
#[derive(Serialize)]
struct Mapping {
    original: PathBuf,
    collected: PathBuf,
    sha256: String,
    relinked: bool,
    previously_verified: bool,
}

pub struct MediaCandidates {
    pub source: PathBuf,
    pub identified: bool,
    pub by_name: Option<PathBuf>,
    pub exact: Vec<PathBuf>,
}

fn inspect_folder(folder: &Path, mut visit: impl FnMut(String, PathBuf)) -> Result<()> {
    for item in fs::read_dir(folder)? {
        let item = item?;
        let path = item.path();
        if item.file_type()?.is_file()
            && path.extension().is_some_and(|e| {
                let audio = ["wav", "bwf", "aif", "aiff", "aifc"];
                audio.iter().any(|a| e.eq_ignore_ascii_case(a))
            })
        {
            let digest = transfer(&path, io::sink())?;
            visit(digest, path);
        }
    }
    Ok(())
}
fn index_folder(folder: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut index = BTreeMap::new();
    inspect_folder(folder, |digest, path| {
        index.entry(digest).or_insert(path);
    })?;
    Ok(index)
}
impl Session {
    /// Read-only report. Only exact content is eligible for collection.
    pub fn media_candidates(&self, project: &Path, folder: &Path) -> Result<Vec<MediaCandidates>> {
        let mut by_name = BTreeMap::new();
        let mut exact = BTreeMap::<String, Vec<PathBuf>>::new();
        inspect_folder(folder, |digest, path| {
            if let Some(name) = path.file_name() {
                by_name.insert(name.to_owned(), path.clone());
            }
            exact.entry(digest).or_default().push(path);
        })?;
        let mut reports = Vec::new();
        for (source, expected) in listed(self)? {
            let original = parent(project).join(&source);
            if original.is_file()
                && transfer(&original, io::sink())
                    .is_ok_and(|h| expected.as_ref().is_none_or(|s| *s == h))
            {
                continue;
            }
            let mut matches = expected
                .as_ref()
                .and_then(|h| exact.get(h))
                .cloned()
                .unwrap_or_default();
            matches.sort();
            reports.push(MediaCandidates {
                by_name: source
                    .file_name()
                    .and_then(|name| by_name.get(name))
                    .cloned(),
                identified: expected.is_some(),
                exact: matches,
                source,
            });
        }
        Ok(reports)
    }
}

impl Session {
    /// Set identities only when the original assets are still available.
    /// A pre-existing identity is never replaced, even for a matching name.
    pub fn bind_media(&mut self, project: &Path) -> Result<()> {
        let mut verified = BTreeMap::new();
        for (media, expected) in listed(self)? {
            let file = parent(project).join(&media);
            let actual = transfer(&file, io::sink())?;
            if expected.as_ref().is_some_and(|x| *x != actual) {
                return Err(format!("media SHA-256 mismatch: {}", file.display()).into());
            }
            verified.insert(media, actual);
        }
        for (media, sha256) in references(self) {
            *sha256 = Some(verified[media].clone());
        }
        Ok(())
    }

    /// Copy the current edit with complete sources. Search only the explicitly
    /// supplied directory and only for byte-identical copies of bound assets.
    pub fn collect_media(
        &self,
        project: &Path,
        destination: &Path,
        search: Option<&Path>,
    ) -> Result<PathBuf> {
        self.collect_with_pool(project, destination, search, None)
    }

    /// For an open session, compare staged legacy audio to the exact samples
    /// held by that window. Disk-only callers have no prior legacy identity.
    pub fn collect_with_pool(
        &self,
        project: &Path,
        destination: &Path,
        search: Option<&Path>,
        pool: Option<&super::MediaPool>,
    ) -> Result<PathBuf> {
        self.collect_as(project, destination, "Session.brotools", search, pool)
    }

    /// The same with another name for the session file. Nothing appears at the
    /// destination before every file has its final name.
    pub fn collect_as(
        &self,
        project: &Path,
        destination: &Path,
        name: &str,
        search: Option<&Path>,
        pool: Option<&super::MediaPool>,
    ) -> Result<PathBuf> {
        if Path::new(name).file_name() != Some(name.as_ref())
            || ["Audio", "Media.json"]
                .iter()
                .any(|n| n.eq_ignore_ascii_case(name))
        {
            return Err("this name cannot be used for the session file".into());
        }
        if destination.try_exists()? {
            return Err("choose a new project folder".into());
        }
        let mut candidates = None;
        let stage = tempfile::tempdir_in(parent(destination))?;
        // A folder inside, as the outer one is closed to other users.
        let root = &stage.path().join("Project");
        fs::create_dir_all(root.join("Audio"))?;
        let mut records = Vec::new();
        let mut paths = BTreeMap::new();
        let mut unique = BTreeMap::<String, PathBuf>::new();
        for (media, expected) in listed(self)? {
            let original = parent(project).join(&media);
            let actual = transfer(&original, io::sink());
            let missing = actual
                .as_ref()
                .map_or(true, |a| expected.as_ref().is_some_and(|h| h != a));
            let (file, hash) = if missing {
                let Some(hash) = expected.as_ref() else {
                    return Err(format!(
                        "{} is offline without a stored identity. Restore the original first.",
                        media.display()
                    )
                    .into());
                };
                let Some(folder) = search else {
                    return Err(format!(
                        "{} is offline or changed. Relink using an exact copy.",
                        media.display()
                    )
                    .into());
                };
                if candidates.is_none() {
                    candidates = Some(index_folder(folder)?);
                }
                let file = candidates
                    .as_ref()
                    .and_then(|c| c.get(hash))
                    .ok_or_else(|| format!("no exact match for {} ({hash})", media.display()))?;
                (file.clone(), hash.clone())
            } else {
                (original, actual?)
            };
            let target = if let Some(existing) = unique.get(&hash) {
                existing.clone()
            } else {
                let copy = PathBuf::from(format!("Audio/{:06}.copy", unique.len() + 1));
                let mut out = File::create_new(root.join(&copy))?;
                if transfer(&file, &mut out)? != hash {
                    return Err(
                        format!("source changed during collection: {}", file.display()).into(),
                    );
                }
                out.sync_all()?;
                drop(out);
                let target = super::aiff::name_copy(root, &copy)?;
                unique.insert(hash.clone(), target.clone());
                target
            };
            paths.insert(media.clone(), (target.clone(), hash.clone()));
            records.push(Mapping {
                original: media,
                collected: target,
                sha256: hash,
                relinked: missing,
                previously_verified: expected.is_some(),
            });
        }
        let mut next = self.clone();
        for (media, sha256) in references(&mut next) {
            let (target, digest) = &paths[media];
            *media = target.clone();
            *sha256 = Some(digest.clone());
        }
        // Validate graph, automation, MIDI and session metadata without
        // caching a second complete decoded copy of a large project.
        let mut control = next.clone();
        for track in &mut control.tracks {
            if track.routing.auxiliary && !track.clips.is_empty() {
                return Err("auxiliary contains clips".into());
            }
            track.clips.clear();
            if let Some(frozen) = &mut track.frozen {
                frozen.clips.clear();
                frozen.more.iter_mut().for_each(Vec::clear);
            }
        }
        let native = root.join(name);
        control.prepare(&native)?;
        let mut sizes = BTreeMap::new();
        // The recording behind a stretched clip need not have been played. Then there is
        // nothing to compare it with, and the copy just checked is its identity.
        let played = self.tracks.iter().flat_map(|t| t.recordings());
        let played = played.chain(&self.loose).flat_map(|c| c.needs());
        let played = played
            .map(|(media, _)| media)
            .collect::<std::collections::BTreeSet<_>>();
        for (hash, target) in unique {
            let (audio, _) = super::decode(&root.join(&target), next.sample_rate, Some(&hash))?;
            if let Some(pool) = pool {
                for record in records
                    .iter()
                    .filter(|r| !r.previously_verified && r.collected == target)
                {
                    let source = parent(project).join(&record.original);
                    if played.contains(record.original.as_path())
                        || pool.holds(&source, next.sample_rate)
                    {
                        pool.matches_source(&source, next.sample_rate, &audio)?;
                    }
                }
            }
            sizes.insert(target, audio.len() as u64);
        }
        for track in &next.tracks {
            for clip in track.recordings() {
                for (media, _) in clip.needs() {
                    super::validate_region(track, clip, sizes[media])?;
                }
            }
        }
        for clip in &next.loose {
            for (media, _) in clip.needs() {
                let length = clip.offset.checked_add(clip.frames);
                let long = clip.file_length(sizes[media])?;
                if length.is_none_or(|n| n > long) {
                    return Err(format!("{} is shorter than its clip", media.display()).into());
                }
            }
        }
        super::publish(&native, |f| {
            let mut out = std::io::BufWriter::new(f);
            serde_json::to_writer_pretty(&mut out, &next)?;
            Ok(out.flush()?)
        })?;
        let mut report = File::create_new(root.join("Media.json"))?;
        serde_json::to_writer_pretty(&mut report, &records)?;
        report.sync_all()?;
        // Windows moves no folder with an open file in it.
        drop(report);
        appear(root, destination)?;
        Ok(destination.join(name))
    }
}
/// Gives a complete folder its place in one step that cannot replace anything, or fails.
pub fn publish_folder(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
    }
    // Windows refuses a folder that is there.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fs::rename(from, to)
}
/// Gives a complete folder its place in one step. What is there stays.
fn appear(from: &Path, to: &Path) -> Result<()> {
    let taken = || Err("choose a new project folder".into());
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::{
            fs::{CWD, RenameFlags, renameat_with},
            io::Errno,
        };
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            Err(Errno::EXIST) => return taken(),
            // Not every disk can do that.
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {}
            Err(e) => return Err(io::Error::from(e).into()),
        }
    }
    // A folder never replaces a file or a folder with something in it.
    if to.symlink_metadata().is_ok() {
        return taken();
    }
    Ok(fs::rename(from, to)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_appears_whole_and_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|n| dir.path().join(n));
        fs::create_dir_all(from.join("Audio")).unwrap();
        fs::write(&to, "theirs").unwrap();
        assert!(appear(&from, &to).is_err());
        assert_eq!(fs::read(&to).unwrap(), b"theirs");
        fs::remove_file(&to).unwrap();
        // Not even an empty folder.
        fs::create_dir(&to).unwrap();
        assert!(appear(&from, &to).is_err());
        assert!(from.join("Audio").is_dir());
        fs::remove_dir(&to).unwrap();
        appear(&from, &to).unwrap();
        assert!(to.join("Audio").is_dir() && !from.exists());
    }
}
