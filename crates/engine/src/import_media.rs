//! The recordings of a session whose data are imported: found, checked and, if
//! asked for, copied. The source files are only read.
use super::*;
use render::Watch;
use std::collections::BTreeSet;

/// The source with paths that lead to its recordings from the other session.
#[derive(Debug)]
pub struct Fetched {
    pub session: Session,
    /// Those that cannot be used, by their new paths, and why.
    pub missing: BTreeMap<PathBuf, String>,
    /// Copies that were made.
    pub files: Vec<NewFile>,
}
impl Session {
    /// Find these recordings of the session at `from` for the one at `to`. With a
    /// folder they are copied into it. Names in `reserved` belong to files that
    /// may come back.
    pub fn fetch_media(
        &self,
        places: (&Path, &Path),
        wanted: &BTreeSet<PathBuf>,
        folder: Option<&Path>,
        rest: (&Reserved, &Watch),
    ) -> Result<Fetched> {
        self.fetch_converted(places, wanted, folder, rest, None)
    }
    /// The same, where recordings at another rate get a converted copy in the folder. They
    /// may all have to be at one certain rate.
    pub fn fetch_converted(
        &self,
        places: (&Path, &Path),
        wanted: &BTreeSet<PathBuf>,
        folder: Option<&Path>,
        rest: (&Reserved, &Watch),
        convert: Option<(Option<u32>, Quality)>,
    ) -> Result<Fetched> {
        self.fetch_in_format(places, wanted, folder, rest, convert, None)
    }
    /// With an explicit target, matching media are copied byte for byte.
    /// Other recordings are rewritten, preserving their time references but
    /// leaving format-specific metadata behind on a container change.
    pub fn fetch_in_format(
        &self,
        (from, to): (&Path, &Path),
        wanted: &BTreeSet<PathBuf>,
        folder: Option<&Path>,
        (reserved, watch): (&Reserved, &Watch),
        convert: Option<(Option<u32>, Quality)>,
        target: Option<(Container, Depth)>,
    ) -> Result<Fetched> {
        if target.is_some() && !wanted.is_empty() && folder.is_none() {
            return Err("choose a folder for the converted recordings".into());
        }
        let root = editor::whole(parent(to));
        let known = assets::listed(self)?;
        let mut out = Fetched {
            session: self.clone(),
            missing: BTreeMap::new(),
            files: vec![],
        };
        let mut found = BTreeMap::<PathBuf, (PathBuf, Option<String>)>::new();
        // Two names can lead to one file, which is copied once.
        let mut copied = BTreeMap::<String, (PathBuf, String)>::new();
        for (n, media) in wanted.iter().enumerate() {
            let part = |n: usize| n as f32 / wanted.len().max(1) as f32;
            let step = watch.reach(part(n));
            let fetched = step.and_then(|()| {
                let full = editor::whole(&parent(from).join(media));
                let identity = known.get(media).cloned().flatten();
                let form = packed::glance(&full).ok().map(|f| f.0);
                // What is packed becomes a file that plays as it is, at any rate.
                let packed = matches!(Packing::of(&full), Ok(Some(_)));
                let other = form.filter(|hz| packed || *hz != self.sample_rate);
                let fits = |known: Option<u32>| known.is_none_or(|k| form == Some(k));
                let quality = convert
                    .filter(|c| other.is_some() && fits(c.0))
                    .map(|c| c.1);
                let quality = quality.filter(|_| folder.is_some());
                let rate = form
                    .filter(|_| quality.is_some())
                    .unwrap_or(self.sample_rate);
                let expected = target
                    .and_then(|_| convert.and_then(|c| c.0))
                    .unwrap_or(rate);
                let checked = check(&full, identity.as_deref(), expected, watch);
                watch.go_on()?;
                let (path, identity) = match checked {
                    Err(e) => {
                        let path = portable_path(&full, &root);
                        out.missing.insert(path.clone(), e.to_string());
                        (path, identity)
                    }
                    Ok(hash) => {
                        let (path, hash) = match folder {
                            None => (full, hash),
                            Some(folder) => match copied.get(&hash) {
                                Some(made) => made.clone(),
                                None if quality.is_some()
                                    || requires_conversion(&full, target)? =>
                                {
                                    let how = (self.sample_rate, quality.unwrap_or_default());
                                    let span = (watch, [part(n), part(n + 1)]);
                                    let made = resample::convert_as(
                                        &full, how, folder, reserved, span, target,
                                    )?;
                                    let new = (made.file.to_path_buf(), made.sha256);
                                    out.files.push(made.file);
                                    copied.insert(hash, new.clone());
                                    new
                                }
                                None => {
                                    let made = copy(&full, &hash, folder, (reserved, watch))?;
                                    let path = match made {
                                        Copied::There(path) => path,
                                        Copied::New(file) => {
                                            let path = file.to_path_buf();
                                            out.files.push(file);
                                            path
                                        }
                                    };
                                    copied.insert(hash.clone(), (path.clone(), hash.clone()));
                                    (path, hash)
                                }
                            },
                        };
                        (portable_path(&path, &root), Some(hash))
                    }
                };
                found.insert(media.clone(), (path, identity));
                Ok(())
            });
            if let Err(e) = fetched {
                return Err(discard(&out.files, e));
            }
        }
        // It can have been given up during the last one.
        if let Err(e) = watch.go_on() {
            return Err(discard(&out.files, e));
        }
        for (media, sha256) in assets::references(&mut out.session) {
            if let Some((path, hash)) = found.get(media) {
                (*media, *sha256) = (path.clone(), hash.clone());
            }
        }
        Ok(out)
    }
}
/// Match the actual encoding, including integer versus floating-point samples.
fn requires_conversion(file: &Path, target: Option<(Container, Depth)>) -> Result<bool> {
    let Some((container, depth)) = target else {
        return Ok(false);
    };
    let spec = wav::open(file)?.spec();
    Ok(Packing::of(file)?.is_some()
        || wav::holds_aiff(file)? != (container == Container::Aiff)
        || u32::from(spec.bits_per_sample) != depth.bytes() * 8
        || (spec.sample_format == hound::SampleFormat::Float) != (depth == Depth::Float))
}

/// The identity of a recording that can be played in a session of this rate.
fn check(path: &Path, identity: Option<&str>, rate: u32, watch: &Watch) -> Result<String> {
    if !path.try_exists()? {
        return Err("missing".into());
    }
    packed::learn(path, &|| watch.go_on().is_err()).map_err(|e| format!("cannot be read ({e})"))?;
    let form = wav::open(path)
        .map_err(|e| format!("cannot be read ({e})"))?
        .spec();
    if form.sample_rate != rate {
        return Err(format!("has {} Hz", form.sample_rate).into());
    }
    if form.channels > 2 {
        return Err("has more than two channels".into());
    }
    let hash = watch.hash(path)?;
    match identity.is_some_and(|i| i != hash) {
        true => Err("changed since the source session was saved".into()),
        false => Ok(hash),
    }
}
/// Writes until the import is given up.
struct Heeding<'a>(&'a mut File, &'a Watch);
impl Write for Heeding<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.1
            .go_on()
            .map_err(|_| std::io::Error::other("cancelled"))?;
        self.0.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
enum Copied {
    There(PathBuf),
    New(NewFile),
}
fn copy(
    from: &Path,
    hash: &str,
    folder: &Path,
    (reserved, watch): (&Reserved, &Watch),
) -> Result<Copied> {
    let folder = folder.canonicalize()?;
    let stem = from.file_stem().unwrap_or_default().to_string_lossy();
    let ending = from.extension().unwrap_or_default().to_string_lossy();
    let long = from.metadata()?.len();
    let mut ready = None;
    for n in 1..100_000 {
        watch.go_on()?;
        let path = folder.join(match n {
            1 => format!("{stem}.{ending}"),
            n => format!("{stem}-{n:02}.{ending}"),
        });
        // A link leads to a file of somebody else, and only takes the name.
        if let Ok(there) = path.symlink_metadata() {
            let same = there.is_file() && there.len() == long;
            if same && watch.hash(&path)? == hash {
                return Ok(Copied::There(path));
            }
            continue;
        }
        if reserved.contains(&path) {
            continue;
        }
        let file = match ready.take() {
            Some(file) => file,
            None => {
                let mut file = tempfile::NamedTempFile::new_in(&folder)?;
                let made = assets::transfer(from, Heeding(file.as_file_mut(), watch));
                watch.go_on()?;
                let made = made?;
                if made != hash {
                    return Err(format!("{} changed while it was copied", from.display()).into());
                }
                file.as_file().sync_all()?;
                watch.go_on()?;
                file
            }
        };
        match NewFile::publish(file, path) {
            Ok(made) => return Ok(Copied::New(made)),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => ready = Some(e.file),
            Err(e) => return Err(e.error.into()),
        }
    }
    Err("no free file name".into())
}
