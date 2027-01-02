//! What the files of an LV2 bundle say of its plug-ins, without loading one.
use super::{
    Result,
    clap::{LONG, MOST, is_here},
    presets::Preset,
    turtle::{Facts, Literal, Term},
    wire::{Room, STEP, Words},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Component, Path, PathBuf},
};

pub const CORE: &str = "http://lv2plug.in/ns/lv2core#";
/// The features that every plug-in is given.
pub const URID_MAP: &str = "http://lv2plug.in/ns/ext/urid#map";
pub const URID_UNMAP: &str = "http://lv2plug.in/ns/ext/urid#unmap";
pub const OPTIONS: &str = "http://lv2plug.in/ns/ext/options#options";
pub const WORKER: &str = "http://lv2plug.in/ns/ext/worker#schedule";
pub const FIXED: &str = "http://lv2plug.in/ns/ext/buf-size#fixedBlockLength";
/// Ahead of all that is about windows.
pub const UI: &str = "http://lv2plug.in/ns/extensions/ui#";
/// Those that say how it is used, and hold here.
pub const KEPT: [&str; 4] = [
    "http://lv2plug.in/ns/lv2core#hardRTCapable",
    "http://lv2plug.in/ns/lv2core#inPlaceBroken",
    "http://lv2plug.in/ns/ext/buf-size#boundedBlockLength",
    "http://lv2plug.in/ns/ext/buf-size#powerOf2BlockLength",
];
/// The most bytes in the files of one bundle, files, and ports of a plug-in.
const BYTES: u64 = 16 << 20;
const FILES: usize = 256;
const PORTS: usize = 4096;
/// The most room for events that a port can ask for, and all of them, in bytes.
const EVENTS: usize = 1 << 20;
const ROOM: usize = 16 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Control,
    /// Control at the rate of audio, which stays at zero here.
    Voltage,
    /// Events, with so much room. Only places in the session come. Without room it is left alone.
    Events(usize),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub kind: Kind,
    pub input: bool,
    pub symbol: String,
    /// By which a control is known, see `number`.
    pub id: u32,
    pub name: String,
    /// It is for the left side before it, or for the right one behind it.
    pub side: i8,
    /// It is beside the way of the track.
    pub aside: bool,
    /// The group that it is in, and what that is called.
    pub group: Option<(String, String)>,
    /// It says how late the plug-in is.
    pub latency: bool,
    /// Its events can say where the session is.
    pub place: bool,
    /// Its events can be notes.
    pub notes: bool,
    pub least: f64,
    pub most: f64,
    pub start: f64,
    /// These three are times the sample rate.
    pub rated: bool,
    pub steps: bool,
    pub hidden: bool,
    pub words: Words,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub uri: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub library: PathBuf,
    pub instrument: bool,
    /// It rings on for a time that nobody tells.
    pub rings: bool,
    pub ports: Vec<Port>,
    /// Its window, or why it has none here.
    pub face: std::result::Result<Face, String>,
    /// Why it cannot be played here, if so.
    pub not: Option<String>,
}
/// The window of a plug-in.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub uri: String,
    pub library: PathBuf,
    /// Nobody can make it larger.
    pub fixed: bool,
}
impl Plugin {
    /// The one or two ports that the track goes through, the left one first.
    pub fn main(&self, input: bool) -> Vec<usize> {
        let all = self.ports.iter().enumerate();
        let own = all.filter(|(_, p)| p.kind == Kind::Audio && p.input == input && !p.aside);
        // Of more outputs of an instrument the first two are heard.
        let most = if self.instrument && !input { 2 } else { PORTS };
        let mut own = own.take(most).map(|(n, p)| (p.side, n)).collect::<Vec<_>>();
        own.sort_by_key(|p| p.0);
        own.into_iter().map(|p| p.1).collect()
    }
}
impl Plugin {
    /// The one or two ports of its key input, the left one first, and what that is called.
    /// Of several inputs beside the way of the track it is the first.
    pub fn key(&self) -> Option<(Vec<usize>, &str)> {
        let all = self.ports.iter().enumerate();
        let own = all.filter(|(_, p)| p.kind == Kind::Audio && p.input && p.aside);
        let mut own = own.collect::<Vec<_>>();
        let first = own.first()?.1;
        // Two belong together by one group, or as a left and a right one without any.
        let pair = own.iter().skip(1).position(|(_, p)| match &first.group {
            Some(_) => p.group == first.group,
            None => p.group.is_none() && p.side * first.side == -1,
        });
        own = [Some(0), pair.map(|n| n + 1)]
            .into_iter()
            .flatten()
            .map(|n| own[n])
            .collect();
        own.sort_by_key(|p| p.1.side);
        let group = first.group.as_ref().map(|g| &*g.1);
        let name = group.filter(|g| !g.is_empty()).unwrap_or(&first.name);
        Some((own.into_iter().map(|p| p.0).collect(), name))
    }
}
/// A number for these bytes. A control has that of its symbol, which stays the same from
/// one version of a plug-in to the next. Its place among the ports does not.
pub fn number(all: &[u8]) -> u32 {
    let next = |n: u32, b: &u8| (n ^ u32::from(*b)).wrapping_mul(0x0100_0193);
    all.iter().fold(0x811c_9dc5, next)
}

fn core(name: &str) -> String {
    format!("{CORE}{name}")
}
struct Bundle {
    folder: PathBuf,
    facts: Facts,
    read: BTreeSet<PathBuf>,
    remaining: AssetBudget,
}
impl Bundle {
    fn open(folder: &Path) -> Result<Self> {
        let mut own = Self {
            folder: folder.canonicalize()?,
            facts: Facts::default(),
            read: BTreeSet::new(),
            remaining: AssetBudget {
                files: FILES,
                bytes: BYTES,
            },
        };
        own.file("manifest.ttl")?;
        Ok(own)
    }
    /// Where this name in the folder leads, which can be anywhere else if it is a link.
    fn named(&self, name: &str) -> Option<PathBuf> {
        let mut plain = vec![];
        let mut rest = name.as_bytes();
        while let [first, more @ ..] = rest {
            rest = more;
            plain.push(match (first, more) {
                (b'%', [a, b, after @ ..]) => {
                    rest = after;
                    let two = [*a, *b];
                    u8::from_str_radix(std::str::from_utf8(&two).ok()?, 16).ok()?
                }
                _ => *first,
            });
        }
        let path = PathBuf::from(String::from_utf8(plain).ok()?);
        let inside = |c: Component| matches!(c, Component::Normal(_) | Component::CurDir);
        let fits = !path.as_os_str().is_empty() && path.components().all(inside);
        let there = self.folder.join(path).canonicalize();
        there.ok().filter(|_| fits)
    }
    /// A file in the folder, wherever links lead. None if that is anywhere else.
    fn place(&self, name: &str) -> Option<PathBuf> {
        let there = self.named(name);
        there.filter(|p| p.starts_with(&self.folder))
    }
    fn file(&mut self, name: &str) -> Result<()> {
        let path = self
            .place(name)
            .ok_or("one of its files is not in the bundle")?;
        if self.remaining.files == 0 || !self.read.insert(path.clone()) {
            return Ok(());
        }
        self.remaining.files -= 1;
        // Whoever opens a pipe waits for the other end.
        if !std::fs::metadata(&path)?.is_file() {
            return Err(format!("{name} is no file").into());
        }
        let mut text = String::new();
        let left = self.remaining.bytes;
        let file = std::fs::File::open(&path)?;
        file.take(left + 1).read_to_string(&mut text)?;
        self.remaining.bytes = left.saturating_sub(text.len() as u64);
        if text.len() as u64 > left {
            return Err("its files are too large".into());
        }
        let read = self.facts.read(name, &text);
        read.map_err(|e| format!("{name}, {e}").into())
    }
    fn indexed_sheet(
        &mut self,
        folder: &Path,
        file: &str,
        preset: &Term,
        uri: &str,
    ) -> Option<Sheet> {
        let parent = folder.parent()?;
        let bundle = folder.file_name()?.to_str()?;
        if !direct(bundle, 255, 1) || !bundle.ends_with(".lv2") || bundle == ".lv2" {
            return None;
        }
        regular(folder, Path::new("manifest.ttl"))?;
        // Re-read this one declaration on its own, charging it and the
        // final sheet to the same limits as ordinary bundle documents.
        let index = self.remaining.sheet(parent, bundle, file).ok()??;
        self.remaining
            .forwarded(parent, bundle, index, preset, uri, None)
            .ok()?
    }
    /// It may be a link out of the bundle, as the program of any other format may. What
    /// that leads to is part of what the bundle is known by.
    fn library(&self, of: &Term) -> Option<PathBuf> {
        let binary = core("binary");
        let mut all = self.facts.of(of, &binary);
        match all.next()? {
            Term::Name(name) => self.named(name),
            _ => None,
        }
    }
}
/// A library of the bundle for this computer, or else any, by which it is told that it is
/// for another one.
pub fn library(folder: &Path) -> Result<PathBuf> {
    let own = Bundle::open(folder)?;
    let all = own.facts.all_of(&core("Plugin"));
    let all = all.iter().filter_map(|p| own.library(p));
    let all = all.collect::<BTreeSet<_>>();
    let here = all.iter().find(|p| is_here(p).unwrap_or(false));
    let one = here.or(all.first()).ok_or("the bundle has no plug-ins")?;
    Ok(one.clone())
}
/// All that the bundle has.
pub fn read(folder: &Path) -> Result<Vec<Plugin>> {
    let mut own = Bundle::open(folder)?;
    let all = own.facts.all_of(&core("Plugin"));
    let see = "http://www.w3.org/2000/01/rdf-schema#seeAlso";
    for plugin in all.iter().take(MOST) {
        let more = own.facts.of(plugin, see).cloned().collect::<Vec<_>>();
        for file in more {
            // What lies elsewhere is about something else.
            if let Term::Name(file) = file
                && !file.contains(':')
            {
                own.file(&file)?;
            }
        }
        let ui = format!("{UI}ui");
        let faces = own.facts.of(plugin, &ui).cloned();
        for face in faces.collect::<Vec<_>>() {
            let more = own.facts.of(&face, see).cloned().collect::<Vec<_>>();
            for file in more {
                // Without it there are still the sliders.
                if let Term::Name(file) = file
                    && !file.contains(':')
                {
                    let _ = own.file(&file);
                }
            }
        }
    }
    // All of them share it, as the same steps can belong to many ports.
    let mut room = Room::default();
    let known = all.iter().take(MOST);
    let known = known.filter_map(|p| plugin(&own, p, &mut room));
    Ok(known.collect())
}
/// A state property with its key, atom type, flags and payload.
pub type Property = (String, String, u32, Vec<u8>);

fn scalar(value: &Term) -> Option<(&'static str, Vec<u8>)> {
    let Term::Text(text, kind) = value else {
        return None;
    };
    let kind = match kind {
        Literal::Typed(uri) => uri.strip_prefix("http://www.w3.org/2001/XMLSchema#")?,
        Literal::Plain => "string",
        Literal::Bare if matches!(&**text, "true" | "false") => "boolean",
        // Do not guess the width of an untyped number.
        _ => return None,
    };
    Some(match kind {
        "int" => ("Int", text.parse::<i32>().ok()?.to_le_bytes().to_vec()),
        "long" => ("Long", text.parse::<i64>().ok()?.to_le_bytes().to_vec()),
        "float" => (
            "Float",
            text.parse::<f32>()
                .ok()
                .filter(|n| n.is_finite())?
                .to_le_bytes()
                .to_vec(),
        ),
        "double" => (
            "Double",
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())?
                .to_le_bytes()
                .to_vec(),
        ),
        "boolean" => {
            let bit = match &**text {
                "false" | "0" => 0i32,
                "true" | "1" => 1,
                _ => return None,
            };
            ("Bool", bit.to_le_bytes().to_vec())
        }
        "string" => (
            "String",
            std::ffi::CString::new(text.as_bytes())
                .ok()?
                .into_bytes_with_nul(),
        ),
        _ => return None,
    })
}

// Check both the declaring document and asset. No links even if the link
// target happens to be in the bundle today. LV2 receives a filename so the
// installed bundle must still remain stable while loading the preset.
#[cfg(unix)]
fn parent_dir(folder: &Path, path: &Path) -> Option<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut dir = open(folder, flags, Mode::empty()).ok()?;
    for part in path.parent()?.components() {
        dir = openat(&dir, part.as_os_str(), flags, Mode::empty()).ok()?;
    }
    Some(dir)
}
#[cfg(unix)]
fn regular(folder: &Path, path: &Path) -> Option<()> {
    use rustix::fs::{AtFlags, FileType, statat};
    let dir = parent_dir(folder, path)?;
    let info = statat(&dir, path.file_name()?, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    (FileType::from_raw_mode(info.st_mode) == FileType::RegularFile).then_some(())
}
#[cfg(not(unix))]
fn regular(folder: &Path, path: &Path) -> Option<()> {
    let mut at = folder.to_owned();
    let mut files = std::iter::once(std::ffi::OsStr::new(""))
        .chain(path.iter())
        .peekable();
    while let Some(next) = files.next() {
        if !next.is_empty() {
            at.push(next);
        }
        let meta = at.symlink_metadata().ok()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const REPARSE_POINT: u32 = 0x400;
            if meta.file_attributes() & REPARSE_POINT != 0 {
                return None;
            }
        }
        let matches = if files.peek().is_none() {
            meta.is_file()
        } else {
            meta.is_dir()
        };
        if meta.is_symlink() || !matches {
            return None;
        }
    }
    Some(())
}
fn direct(text: &str, bytes: usize, parts: usize) -> bool {
    text.len() <= bytes
        && text.split('/').count() <= parts
        && !text.contains([':', '\\', '?', '#', '%'])
        && !text.chars().any(char::is_control)
        && text.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

// A same-bundle reference begins with hexadecimal digits. Older readers
// will reject a sibling reference rather than mistake it for a local path.
const SIBLING: &[u8] = b":sibling:";
// A position among unique preset subjects in the installed manifest, never
// a filename supplied by the session. The digest also binds that position.
const INDEXED: &[u8] = b":indexed:";

/// Parsed separately so a declaration cannot borrow a subject, link or
/// target from another document in the catalog's accumulated graph.
struct Sheet {
    file: String,
    text: String,
    facts: Facts,
}

/// Shared across one preset listing or state restore.
pub struct AssetBudget {
    bytes: u64,
    files: usize,
}
impl Default for AssetBudget {
    fn default() -> Self {
        Self {
            bytes: 64 << 20,
            files: FILES,
        }
    }
}
impl AssetBudget {
    fn open(&mut self, folder: &Path, relative: &str) -> Result<Option<(std::fs::File, u64)>> {
        if !direct(relative, 8192, 63) || relative.split('/').any(|s| s.ends_with([' ', '.'])) {
            return Err("invalid LV2 bundle asset name".into());
        }
        let Some(files) = self.files.checked_sub(1) else {
            return Ok(None);
        };
        self.files = files;
        let path = Path::new(relative);
        regular(folder, path).ok_or("missing or linked LV2 bundle asset")?;
        #[cfg(unix)]
        let file = {
            use rustix::fs::{Mode, OFlags, openat};
            let dir = parent_dir(folder, path).ok_or("invalid LV2 asset directory")?;
            let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
            std::fs::File::from(openat(
                dir,
                path.file_name().ok_or("no asset name")?,
                flags,
                Mode::empty(),
            )?)
        };
        #[cfg(not(unix))]
        let file = std::fs::File::open(folder.join(path))?;
        let info = file.metadata()?;
        if !info.is_file() {
            return Err("invalid LV2 bundle asset".into());
        }
        let Some(left) = self.bytes.checked_sub(info.len()) else {
            return Ok(None);
        };
        self.bytes = left;
        Ok(Some((file, info.len())))
    }

    fn digest(&mut self, folder: &Path, relative: &str) -> Result<Option<String>> {
        let Some((mut file, size)) = self.open(folder, relative)? else {
            return Ok(None);
        };
        Ok(Some(crate::scan::asset_hash(&mut file, size)?))
    }

    fn metadata(&mut self, parent: &Path, bundle: &str, name: &str) -> Result<Option<String>> {
        let Some((mut file, size)) = self.open(parent, &format!("{bundle}/{name}"))? else {
            return Ok(None);
        };
        if size > BYTES {
            return Ok(None);
        }
        let mut text = String::new();
        if (&mut file).take(size).read_to_string(&mut text)? as u64 != size
            || file.metadata()?.len() != size
        {
            return Err("LV2 preset declaration changed during verification".into());
        }
        Ok(Some(text))
    }

    fn sheet(&mut self, parent: &Path, bundle: &str, file: &str) -> Result<Option<Sheet>> {
        let Some(text) = self.metadata(parent, bundle, file)? else {
            return Ok(None);
        };
        let mut facts = Facts::default();
        facts.read(file, &text)?;
        Ok(Some(Sheet {
            file: file.to_owned(),
            text,
            facts,
        }))
    }

    // Read one unambiguous chain within the listing or restore budget.
    // Each index has its own subject and relative path context. Bind every
    // intermediate document, in order, before the final sheet and asset.
    fn forwarded(
        &mut self,
        parent: &Path,
        bundle: &str,
        mut index: Sheet,
        preset: &Term,
        uri: &str,
        mut digest: Option<&mut sha2::Sha256>,
    ) -> Result<Option<Sheet>> {
        use sha2::Digest;
        let mut seen = BTreeSet::from([index.file.to_ascii_lowercase()]);
        loop {
            let Some(next) = forwarding_link(&index.facts, preset, uri) else {
                return Ok(None);
            };
            let file = match index.file.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{next}"),
                None => next.to_string(),
            };
            if !direct(&file, 4096, 32) || !seen.insert(file.to_ascii_lowercase()) {
                return Ok(None);
            }
            if let Some(hash) = digest.as_deref_mut() {
                hash.update((index.text.len() as u64).to_le_bytes());
                hash.update(index.text.as_bytes());
            }
            let Some(sheet) = self.sheet(parent, bundle, &file)? else {
                return Ok(None);
            };
            if sheet.facts.of(preset, SEE_ALSO).next().is_some() {
                index = sheet;
                continue;
            }
            let facts = &sheet.facts;
            if facts.explicit_base
                || !facts.is_a(preset, PRESET)
                || !applies(facts, preset, uri)
                || !labelled(facts, preset)
                || !matches!(single(facts.of(preset, STATE)), Some(Term::Blank(_)))
            {
                return Ok(None);
            }
            return Ok(Some(sheet));
        }
    }

    // The manifest ordinal alone can select a forwarding index. Keep
    // unindexed sessions restricted to their original single document.
    fn sibling(
        &mut self,
        root: &Path,
        uri: &str,
        key: &str,
        path: &str,
        slot: Option<u32>,
    ) -> Result<Option<String>> {
        use sha2::{Digest, Sha256};
        let Some((bundle, relative)) = path.split_once('/') else {
            return Ok(None);
        };
        if !direct(bundle, 255, 1)
            || !bundle.ends_with(".lv2")
            || bundle == ".lv2"
            || root.file_name() == Some(bundle.as_ref())
            || !direct(relative, 4096, 32)
        {
            return Ok(None);
        }
        let parent = root.parent().ok_or("missing LV2 installation")?;
        let Some(text) = self.metadata(parent, bundle, "manifest.ttl")? else {
            return Ok(None);
        };
        let mut facts = Facts::default();
        facts.read("manifest.ttl", &text)?;
        let mut hash = Sha256::new();
        let sheet = if let Some(index) = slot {
            let mut subjects = facts.all_of(PRESET);
            let i = index as usize;
            if i >= subjects.len() {
                return Ok(None);
            }
            let subject = subjects.swap_remove(i);
            hash.update(INDEXED);
            hash.update(index.to_le_bytes());
            if declares_state(&facts, &subject, uri, key, relative, "manifest.ttl") {
                if !labelled(&facts, &subject) {
                    return Ok(None);
                }
                None
            } else {
                let Some(info) = one_sheet(&facts, uri, vec![subject]) else {
                    return Ok(None);
                };
                Some(info)
            }
        } else if declares(&facts, uri, key, relative) {
            None
        } else {
            let Some(info) = preset_sheet(&facts, uri) else {
                return Ok(None);
            };
            Some(info)
        };
        if let Some((presets, name)) = sheet {
            let Some(mut selected) = self.sheet(parent, bundle, &name)? else {
                return Ok(None);
            };
            if let (Some(_), [preset]) = (slot, presets.as_slice())
                && selected.facts.of(preset, SEE_ALSO).next().is_some()
            {
                if forwarding_link(&facts, preset, uri).is_none() {
                    return Ok(None);
                }
                let Some(leaf) =
                    self.forwarded(parent, bundle, selected, preset, uri, Some(&mut hash))?
                else {
                    return Ok(None);
                };
                selected = leaf;
            }
            let body = &selected.facts;
            if !presets.iter().any(|preset| {
                (slot.is_none() || labelled(&facts, preset) || labelled(body, preset))
                    && declares_state(body, preset, uri, key, relative, &selected.file)
            }) {
                return Ok(None);
            }
            // Leave direct and single-sheet digests byte-compatible.
            hash.update((selected.text.len() as u64).to_le_bytes());
            hash.update(selected.text.as_bytes());
        }
        let Some(asset) = self.digest(parent, path)? else {
            return Ok(None);
        };
        for field in [uri, key, path, &text, &asset] {
            hash.update((field.len() as u64).to_le_bytes());
            hash.update(field.as_bytes());
        }
        Ok(Some(
            hash.finalize().iter().map(|b| format!("{b:02x}")).collect(),
        ))
    }

    /// Paths without a verified declaration and over-budget files remain local.
    pub fn capture_preset(
        &mut self,
        folder: &Path,
        uri: &str,
        key: &str,
        name: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        self.capture_declared(folder, uri, key, name, None)
    }

    /// Supply the manifest slot passed by presets_with_origin for this property.
    /// Direct bundle paths and sessions with the original tags remain readable.
    pub fn capture_declared(
        &mut self,
        folder: &Path,
        uri: &str,
        key: &str,
        name: &[u8],
        slot: Option<u32>,
    ) -> Result<Option<Vec<u8>>> {
        let root = folder.canonicalize()?;
        let file = Path::new(std::ffi::CStr::from_bytes_with_nul(name)?.to_str()?);
        if file.starts_with(&root) {
            return self.capture(folder, name);
        }
        if regular(folder, Path::new("manifest.ttl")).is_none() {
            return Ok(None);
        }
        let Some(parent) = root.parent() else {
            return Ok(None);
        };
        let Ok(local) = file.strip_prefix(parent) else {
            return Ok(None);
        };
        let path = local
            .to_str()
            .ok_or("invalid LV2 path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let Some(mark) = self.sibling(&root, uri, key, &path, slot)? else {
            return Ok(None);
        };
        let prefix = match slot {
            Some(i) => [INDEXED, &i.to_le_bytes()].concat(),
            None => SIBLING.to_vec(),
        };
        Ok(Some(
            [&prefix[..], mark.as_bytes(), path.as_bytes()].concat(),
        ))
    }

    /// Resolve only in the original sibling basename beside the scanned plug-in.
    pub fn resolve_preset(
        &mut self,
        folder: &Path,
        uri: &str,
        key: &str,
        saved: &[u8],
    ) -> Result<Vec<u8>> {
        let (slot, rest) = if let Some(rest) = saved.strip_prefix(INDEXED) {
            let (index, rest) = rest
                .split_first_chunk::<4>()
                .ok_or("missing LV2 preset index")?;
            (Some(u32::from_le_bytes(*index)), rest)
        } else if let Some(rest) = saved.strip_prefix(SIBLING) {
            (None, rest)
        } else {
            return self.resolve(folder, saved);
        };
        let (expected, name) = rest
            .split_at_checked(64)
            .ok_or("missing LV2 sibling digest")?;
        let path = std::str::from_utf8(name)?;
        regular(folder, Path::new("manifest.ttl")).ok_or("missing or linked LV2 plug-in bundle")?;
        let root = folder.canonicalize()?;
        let mark = self
            .sibling(&root, uri, key, path, slot)?
            .ok_or("unverified LV2 sibling preset or verification limit exceeded")?;
        if mark.as_bytes() != expected {
            return Err("the installed LV2 sibling preset or asset changed".into());
        }
        absolute(
            root.parent().ok_or("missing LV2 installation")?.to_owned(),
            path,
        )
    }

    /// Capture a file in the plug-in's own bundle.
    pub fn capture(&mut self, folder: &Path, name: &[u8]) -> Result<Option<Vec<u8>>> {
        let name = std::ffi::CStr::from_bytes_with_nul(name)?.to_str()?;
        let root = folder.canonicalize()?;
        let Ok(local) = Path::new(name).strip_prefix(&root) else {
            return Ok(None);
        };
        let relative = local
            .to_str()
            .ok_or("invalid LV2 path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let Some(mark) = self.digest(folder, &relative)? else {
            return Ok(None);
        };
        Ok(Some([mark.as_bytes(), relative.as_bytes()].concat()))
    }

    /// The host supplies the scanned installation. State supplies only a
    /// digest and slash-separated path; never search for a replacement file.
    pub fn resolve(&mut self, folder: &Path, saved: &[u8]) -> Result<Vec<u8>> {
        let (expected, name) = saved
            .split_at_checked(64)
            .ok_or("missing LV2 asset digest")?;
        let relative = std::str::from_utf8(name)?;
        let mark = self
            .digest(folder, relative)?
            .ok_or("LV2 asset verification exceeds its limit")?;
        if expected != mark.as_bytes() {
            return Err("the installed LV2 preset file has changed".into());
        }
        absolute(folder.canonicalize()?, relative)
    }
}

fn absolute(mut full: PathBuf, relative: &str) -> Result<Vec<u8>> {
    full.extend(relative.split('/'));
    if full.canonicalize()? != full {
        return Err("invalid LV2 asset path".into());
    }
    Ok(std::ffi::CString::new(full.to_str().ok_or("invalid LV2 path")?)?.into_bytes_with_nul())
}

const SEE_ALSO: &str = "http://www.w3.org/2000/01/rdf-schema#seeAlso";
const PRESET: &str = "http://lv2plug.in/ns/ext/presets#Preset";
const STATE: &str = "http://lv2plug.in/ns/ext/state#state";

fn single<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

fn labelled(facts: &Facts, preset: &Term) -> bool {
    facts
        .text(preset, "http://www.w3.org/2000/01/rdf-schema#label")
        .is_some_and(|name| !name.trim().is_empty())
}

fn applies(facts: &Facts, preset: &Term, uri: &str) -> bool {
    matches!(single(facts.of(preset, &core("appliesTo"))), Some(Term::Name(n)) if &**n == uri)
}

fn preset_sheet(facts: &Facts, uri: &str) -> Option<(Vec<Term>, std::sync::Arc<str>)> {
    let mut presets = facts.all_of(PRESET);
    let target = core("appliesTo");
    presets.retain(|subject| {
        facts
            .of(subject, &target)
            .any(|value| matches!(value, Term::Name(n) if &**n == uri))
    });
    one_sheet(facts, uri, presets)
}

fn one_sheet(
    facts: &Facts,
    uri: &str,
    presets: Vec<Term>,
) -> Option<(Vec<Term>, std::sync::Arc<str>)> {
    let mut sheet = None;
    for preset in &presets {
        if !matches!(preset, Term::Name(_))
            || !applies(facts, preset, uri)
            || facts.of(preset, STATE).next().is_some()
        {
            return None;
        }
        let Term::Name(name) = single(facts.of(preset, SEE_ALSO))? else {
            return None;
        };
        // Never probe a series of files to find a match. Establish the
        // common bank document before opening it once under the shared cap.
        if sheet.is_some_and(|previous| previous != name) {
            return None;
        }
        sheet = Some(name);
    }
    let name = sheet?.clone();
    let leaf = name.rsplit('/').next()?;
    (direct(&name, 4096, 32)
        && direct(leaf, 255, 1)
        && leaf.ends_with(".ttl")
        && leaf != ".ttl"
        && !leaf.eq_ignore_ascii_case("manifest.ttl"))
    .then_some((presets, name))
}

fn forwarding_link(facts: &Facts, preset: &Term, uri: &str) -> Option<std::sync::Arc<str>> {
    // Relative subject names could name different presets in each folder.
    let Term::Name(id) = preset else { return None };
    let (scheme, rest) = id.split_once(':')?;
    if !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        || rest.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        || facts.explicit_base
        || !facts.is_a(preset, PRESET)
        || facts.of(preset, &core("port")).next().is_some()
    {
        return None;
    }
    one_sheet(facts, uri, vec![preset.clone()]).map(|(_, file)| file)
}

fn declares(facts: &Facts, uri: &str, key: &str, path: &str) -> bool {
    facts
        .all_of(PRESET)
        .iter()
        .any(|preset| declares_state(facts, preset, uri, key, path, "manifest.ttl"))
}

fn declares_state(
    facts: &Facts,
    preset: &Term,
    uri: &str,
    key: &str,
    path: &str,
    file: &str,
) -> bool {
    if !facts.is_a(preset, PRESET)
        || !applies(facts, preset, uri)
        || facts.of(preset, SEE_ALSO).next().is_some()
    {
        return false;
    }
    let Some(node @ Term::Blank(_)) = single(facts.of(preset, STATE)) else {
        return false;
    };
    let Some(Term::Text(name, Literal::LocalPath(doc))) = single(facts.of(node, key)) else {
        return false;
    };
    // Use the same document-relative spelling as local_file, before opening
    // the payload. Both strings must consist solely of normal components.
    if &**doc != file || !direct(name, 4096, 32) {
        return false;
    }
    match file.rsplit_once('/') {
        Some((dir, _)) => {
            path.strip_prefix(dir)
                .and_then(|tail| tail.strip_prefix('/'))
                == Some(&**name)
        }
        None => path == &**name,
    }
}

#[test]
fn sibling_assets_require_the_same_declared_preset_and_payload() -> Result<()> {
    use std::{ffi::CString, fs};
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("Before");
    let plugin = base.join("Unit.lv2");
    let bank = base.join("Bank.lv2");
    fs::create_dir_all(&plugin)?;
    fs::write(plugin.join("manifest.ttl"), "")?;
    fs::create_dir_all(bank.join("Media"))?;
    let declaration = r#"<urn:test:bank> a <http://lv2plug.in/ns/ext/presets#Preset> ;
      <http://lv2plug.in/ns/lv2core#appliesTo> <urn:test:unit> ;
      <http://lv2plug.in/ns/ext/state#state> [ <urn:test:wave> "Media/tone.wav"^^<http://lv2plug.in/ns/ext/atom#Path> ] ."#;
    fs::write(bank.join("manifest.ttl"), declaration)?;
    fs::write(bank.join("Media/tone.wav"), b"wave")?;
    let absolute_path = |bank: &Path| -> Result<Vec<u8>> {
        let full = bank.join("Media/tone.wav").canonicalize()?;
        Ok(CString::new(full.to_str().ok_or("non-UTF8 fixture")?)?.into_bytes_with_nul())
    };
    let (uri, key) = ("urn:test:unit", "urn:test:wave");
    let name = absolute_path(&bank)?;
    let mut budget = AssetBudget::default();
    for (id, property) in [("urn:other", key), (uri, "urn:other")] {
        assert!(
            budget
                .capture_preset(&plugin, id, property, &name)?
                .is_none()
        );
    }
    for unsupported in [
        declaration.replace("<urn:test:unit>", "<urn:test:unit>, <urn:test:other>"),
        declaration.replace("<urn:test:wave>", "<urn:test:wave> 1 ; <urn:test:wave>"),
        declaration.replace("Media/tone.wav", "Media/../Media/tone.wav"),
        format!(
            "{declaration}\n<urn:test:bank> <http://www.w3.org/2000/01/rdf-schema#seeAlso> <other.ttl> ."
        ),
        format!("@base <http://example.org/> .\n{declaration}"),
    ] {
        fs::write(bank.join("manifest.ttl"), unsupported)?;
        assert!(budget.capture_preset(&plugin, uri, key, &name)?.is_none());
    }
    fs::write(bank.join("manifest.ttl"), declaration)?;
    let saved = budget
        .capture_preset(&plugin, uri, key, &name)?
        .ok_or("missing sibling reference")?;
    for mut tiny in [
        AssetBudget {
            files: 1,
            bytes: 1 << 20,
        },
        AssetBudget {
            files: 3,
            bytes: declaration.len() as u64,
        },
    ] {
        assert!(tiny.capture_preset(&plugin, uri, key, &name)?.is_none());
        assert!(tiny.resolve_preset(&plugin, uri, key, &saved).is_err());
    }
    let after = temp.path().join("After");
    fs::rename(&base, &after)?;
    assert!(!base.exists());
    let plugin = after.join("Unit.lv2");
    let bank = after.join("Bank.lv2");
    let restore = |id, property, data: &[u8]| {
        AssetBudget::default().resolve_preset(&plugin, id, property, data)
    };
    assert_eq!(restore(uri, key, &saved)?, absolute_path(&bank)?);
    assert!(restore("urn:other", key, &saved).is_err());
    assert!(restore(uri, "urn:other", &saved).is_err());
    // A separate preset file must be tied to the same manifest subject.
    let manifest = bank.join("manifest.ttl");
    let sheet = bank.join("tone.ttl");
    let index = r#"<urn:test:bank> a <http://lv2plug.in/ns/ext/presets#Preset> ;
      <http://lv2plug.in/ns/lv2core#appliesTo> <urn:test:unit> ;
      <http://www.w3.org/2000/01/rdf-schema#seeAlso> <tone.ttl> ."#;
    fs::write(&sheet, declaration)?;
    fs::write(&manifest, index)?;
    let indirect = AssetBudget::default()
        .capture_preset(&plugin, uri, key, &absolute_path(&bank)?)?
        .ok_or("missing separate preset declaration")?;
    assert_eq!(restore(uri, key, &indirect)?, absolute_path(&bank)?);
    assert!(restore(uri, key, &saved).is_err());
    for invalid in [
        declaration.replace("urn:test:bank", "urn:test:another"),
        declaration.replace(uri, "urn:test:another"),
        declaration.replace("Media/tone.wav", "../Media/tone.wav"),
        format!("{declaration}\n# different"),
        format!("{declaration}\n{index}"),
    ] {
        fs::write(&sheet, invalid)?;
        assert!(restore(uri, key, &indirect).is_err());
    }
    fs::write(&sheet, declaration)?;
    for invalid in [
        index.replace("tone.ttl", "../tone.ttl"),
        index.replace("tone.ttl", "tone.ttl>, <other.ttl"),
        index.replace(uri, "urn:test:another"),
        format!("{index}\n# different"),
    ] {
        fs::write(&manifest, invalid)?;
        assert!(restore(uri, key, &indirect).is_err());
    }
    // Two presets can share a file. Only the second names this asset.
    let chorus = declaration
        .replace("urn:test:bank", "urn:test:chorus")
        .replace("tone.wav", "other.wav");
    let other = index.replace("urn:test:bank", "urn:test:chorus");
    let bank_index = format!("{other}\n{index}");
    fs::write(&manifest, &bank_index)?;
    fs::write(&sheet, format!("{chorus}\n{declaration}"))?;
    let grouped = AssetBudget::default()
        .capture_preset(&plugin, uri, key, &absolute_path(&bank)?)?
        .ok_or("missing second preset in a shared document")?;
    assert_eq!(restore(uri, key, &grouped)?, absolute_path(&bank)?);
    // A state on an undeclared subject cannot supply the missing property.
    fs::write(
        &sheet,
        format!(
            "{chorus}\n{}",
            declaration.replace("urn:test:bank", "urn:test:ghost")
        ),
    )?;
    assert!(
        AssetBudget::default()
            .capture_preset(&plugin, uri, key, &absolute_path(&bank)?)?
            .is_none()
    );
    fs::write(&sheet, format!("{chorus}\n{declaration}"))?;
    fs::write(
        &manifest,
        bank_index.replacen("<urn:test:unit>", "<urn:test:unit>, <urn:test:other>", 1),
    )?;
    assert!(
        AssetBudget::default()
            .capture_preset(&plugin, uri, key, &absolute_path(&bank)?)?
            .is_none()
    );
    fs::write(&manifest, bank_index.replacen("tone.ttl", "other.ttl", 1))?;
    assert!(
        AssetBudget::default()
            .capture_preset(&plugin, uri, key, &absolute_path(&bank)?)?
            .is_none()
    );
    // Without a catalog identity, a path cannot choose between documents.
    // With one, only the selected subject can claim its own payload.
    let named = declaration.replace(
        " a ",
        " <http://www.w3.org/2000/01/rdf-schema#label> \"Named\" ; a ",
    );
    let installed = bank_index.replacen("tone.ttl", "other.ttl", 1);
    let capture_slot = |index| {
        AssetBudget::default().capture_declared(
            &plugin,
            uri,
            key,
            &absolute_path(&bank)?,
            Some(index),
        )
    };
    assert!(capture_slot(1)?.is_none());
    fs::write(&sheet, &named)?;
    let slot = capture_slot(1)?.ok_or("missing named slot")?;
    let mut changed = slot.clone();
    changed[INDEXED.len()..INDEXED.len() + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(restore(uri, key, &changed).is_err());
    let other = bank.join("other.ttl");
    fs::write(&other, named.replace("urn:test:bank", "urn:test:chorus"))?;
    assert_eq!(restore(uri, key, &slot)?, absolute_path(&bank)?);
    changed[INDEXED.len()..INDEXED.len() + 4].fill(0);
    assert!(restore(uri, key, &changed).is_err());
    fs::write(&manifest, format!("{installed}\n# revised"))?;
    assert!(restore(uri, key, &slot).is_err());
    fs::remove_file(&other)?;
    // The same spelling beside the manifest and beside the actual sheet
    // identifies different files. Even matching bytes must not cross-bind.
    let sub = bank.join("Tones");
    fs::create_dir_all(sub.join("Media"))?;
    fs::write(sub.join("tone.ttl"), declaration)?;
    fs::write(sub.join("Media/tone.wav"), b"wave")?;
    fs::write(&manifest, index.replace("tone.ttl", "Tones/tone.ttl"))?;
    let inner = absolute_path(&sub)?;
    let nested = AssetBudget::default()
        .capture_preset(&plugin, uri, key, &inner)?
        .ok_or("missing nested preset sheet")?;
    assert_eq!(restore(uri, key, &nested)?, inner);
    assert!(
        AssetBudget::default()
            .capture_preset(&plugin, uri, key, &absolute_path(&bank)?)?
            .is_none()
    );
    fs::write(
        sub.join("tone.ttl"),
        declaration.replace("Media/tone.wav", "../Media/tone.wav"),
    )?;
    assert!(
        AssetBudget::default()
            .capture_preset(&plugin, uri, key, &absolute_path(&bank)?)?
            .is_none()
    );
    assert!(restore(uri, key, &nested).is_err());
    fs::write(&manifest, index)?;
    fs::write(&sheet, declaration)?;
    let mut limit = AssetBudget {
        files: 2,
        bytes: 1 << 20,
    };
    assert!(limit.resolve_preset(&plugin, uri, key, &indirect).is_err());
    fs::remove_file(&sheet)?;
    assert!(restore(uri, key, &indirect).is_err());
    fs::write(&manifest, declaration)?;
    for path in [
        "",
        "../Bank.lv2/Media/tone.wav",
        "Bank.lv2//Media/tone.wav",
        "Bank.lv2/./Media/tone.wav",
        "Bank.lv2/../Media/tone.wav",
        "Bank.lv2/Media/%74one.wav",
        "/Bank.lv2/Media/tone.wav",
        "Bank.lv2/Media\\tone.wav",
        "Bank.lv2/Media/tone.wav:extra",
        "Bank.lv2/Media",
        "Bank.lv2/Media/tone.wav/",
    ] {
        let malformed = [&saved[..SIBLING.len() + 64], path.as_bytes()].concat();
        assert!(restore(uri, key, &malformed).is_err());
    }
    for changed in [
        declaration.replace(uri, "urn:different"),
        declaration.replace(key, "urn:different"),
        declaration.replace("Media/tone.wav", "Media/other.wav"),
        format!("{declaration}\n# changed"),
    ] {
        fs::write(&manifest, changed)?;
        assert!(restore(uri, key, &saved).is_err());
    }
    fs::write(&manifest, declaration)?;
    let file = bank.join("Media/tone.wav");
    fs::write(&file, b"wAve")?;
    assert!(restore(uri, key, &saved).is_err());
    fs::remove_file(&file)?;
    assert!(restore(uri, key, &saved).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let other = bank.join("Media/copy.wav");
        fs::write(&other, b"wave")?;
        symlink(other, &file)?;
        assert!(restore(uri, key, &saved).is_err());
        fs::remove_file(&file)?;
        fs::write(&file, b"wave")?;
        let other = bank.join("copy.ttl");
        fs::rename(&manifest, &other)?;
        symlink(&other, &manifest)?;
        assert!(restore(uri, key, &saved).is_err());
        fs::remove_file(&manifest)?;
        fs::rename(other, &manifest)?;
        let alias = after.join("Alias.lv2");
        fs::rename(&bank, &alias)?;
        symlink(alias, &bank)?;
        assert!(restore(uri, key, &saved).is_err());
    }
    Ok(())
}

#[test]
fn indexed_sibling_verifies_every_forwarding_sheet() -> Result<()> {
    use std::{ffi::CString, fs};
    let home = tempfile::tempdir()?;
    let plugin = home.path().join("Unit.lv2");
    let bank = home.path().join("Voices.lv2");
    fs::create_dir_all(&plugin)?;
    fs::write(plugin.join("manifest.ttl"), "")?;
    fs::create_dir_all(bank.join("Bank/Tones"))?;
    let target = bank.join("Bank/Tones/tone.bin");
    fs::write(&target, b"asset")?;
    let full = CString::new(
        target
            .canonicalize()?
            .to_str()
            .ok_or("invalid fixture path")?,
    )?;
    let uri = "urn:test:unit";
    let key = "urn:test:wave";
    let header = r#"<urn:test:choice> a <http://lv2plug.in/ns/ext/presets#Preset> ;
        <http://lv2plug.in/ns/lv2core#appliesTo> <urn:test:unit> ;"#;
    let link = |name: &str| format!("{header} <{SEE_ALSO}> <{name}> .");
    let state = format!(
        r#"{header} <http://www.w3.org/2000/01/rdf-schema#label> "Wave" ;
        <{STATE}> [ <{key}> "tone.bin"^^<http://lv2plug.in/ns/ext/atom#Path> ] ."#
    );
    let manifest = link("Bank/index.ttl");
    let index = link("Tones/state.ttl");
    let middle = bank.join("Bank/index.ttl");
    let leaf = bank.join("Bank/Tones/state.ttl");
    fs::write(bank.join("manifest.ttl"), &manifest)?;
    fs::write(&middle, &index)?;
    fs::write(&leaf, &state)?;
    let capture = |b: &mut AssetBudget| {
        b.capture_declared(&plugin, uri, key, full.as_bytes_with_nul(), Some(0))
    };
    let bytes = (manifest.len() + index.len() + state.len() + 5) as u64;
    let mut exact = AssetBudget { files: 4, bytes };
    let saved = capture(&mut exact)?.ok_or("missing indexed chain")?;
    assert_eq!((exact.files, exact.bytes), (0, 0));
    let restore = |b: &mut AssetBudget| b.resolve_preset(&plugin, uri, key, &saved);
    assert_eq!(
        restore(&mut AssetBudget::default())?,
        full.as_bytes_with_nul()
    );
    assert!(
        AssetBudget::default()
            .capture_preset(&plugin, uri, key, full.as_bytes_with_nul())?
            .is_none()
    );
    for (files, bytes) in [(3, bytes), (4, bytes - 1)] {
        assert!(capture(&mut AssetBudget { files, bytes })?.is_none());
        assert!(restore(&mut AssetBudget { files, bytes }).is_err());
    }
    for wrong in [
        link("index.ttl"),
        link("../state.ttl"),
        link("Tones/state.ttl>, <extra.ttl"),
        link("https://example.org/other.ttl"),
        index.replace("urn:test:choice", "urn:test:other"),
        index.replace(uri, "urn:test:another"),
        index.replace("<urn:test:unit>", "<urn:test:unit>, <urn:test:other>"),
        format!("{index}\n{state}"),
        format!("@base <Tones/> .\n{}", link("state.ttl")),
    ] {
        fs::write(&middle, &wrong)?;
        assert!(capture(&mut AssetBudget::default())?.is_none(), "{wrong}");
        assert!(restore(&mut AssetBudget::default()).is_err());
    }
    fs::write(&middle, &index)?;
    for wrong in [
        state.replace("urn:test:choice", "urn:test:other"),
        state.replace(uri, "urn:test:another"),
        state.replace("Wave", " "),
        state.replace("tone.bin", "../tone.bin"),
        format!("{state}\n<urn:test:choice> <{SEE_ALSO}> <next.ttl> ."),
    ] {
        fs::write(&leaf, &wrong)?;
        assert!(capture(&mut AssetBudget::default())?.is_none(), "{wrong}");
        assert!(restore(&mut AssetBudget::default()).is_err());
    }
    fs::write(&leaf, &state)?;
    // Changing just the route invalidates the previous record even when
    // it still ends at exactly the same document and audio.
    let group = bank.join("Bank/group.ttl");
    let next = link("group.ttl");
    fs::write(&middle, &next)?;
    fs::write(&group, &index)?;
    let total = bytes + next.len() as u64;
    let mut complete = AssetBudget {
        files: 5,
        bytes: total,
    };
    let nested = capture(&mut complete)?.ok_or("missing nested bank")?;
    assert_eq!((complete.files, complete.bytes), (0, 0));
    assert!(restore(&mut AssetBudget::default()).is_err());
    let reopen = |b: &mut AssetBudget| b.resolve_preset(&plugin, uri, key, &nested);
    assert_eq!(
        reopen(&mut AssetBudget::default())?,
        full.as_bytes_with_nul()
    );
    for (files, bytes) in [(4, total), (5, total - 1)] {
        assert!(capture(&mut AssetBudget { files, bytes })?.is_none());
        assert!(reopen(&mut AssetBudget { files, bytes }).is_err());
    }
    for wrong in [
        link("index.ttl"),
        link("GROUP.ttl"),
        format!("{next}\n{state}"),
        index.replace(uri, "urn:test:another"),
    ] {
        fs::write(&group, wrong)?;
        assert!(capture(&mut AssetBudget::default())?.is_none());
        assert!(reopen(&mut AssetBudget::default()).is_err());
    }
    fs::write(&group, format!("{index}\n# changed"))?;
    assert!(reopen(&mut AssetBudget::default()).is_err());
    fs::write(&middle, &index)?;
    #[cfg(unix)]
    for path in [&middle, &leaf] {
        let actual = path.with_extension("original");
        fs::rename(path, &actual)?;
        std::os::unix::fs::symlink(&actual, path)?;
        assert!(capture(&mut AssetBudget::default()).is_err());
        assert!(restore(&mut AssetBudget::default()).is_err());
        fs::remove_file(path)?;
        fs::rename(actual, path)?;
    }
    assert_eq!(
        restore(&mut AssetBudget::default())?,
        full.as_bytes_with_nul()
    );
    Ok(())
}

#[test]
fn exhausted_asset_budgets_only_allow_local_discovery() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let file = root.join("asset");
    std::fs::write(&file, b"data")?;
    let full = file.canonicalize()?;
    let name = std::ffi::CString::new(full.to_str().ok_or("non-UTF8 fixture")?)?;
    let name = name.to_bytes_with_nul();
    for mut budget in [
        AssetBudget { files: 1, bytes: 8 },
        AssetBudget { files: 3, bytes: 4 },
    ] {
        let reference = budget.capture(root, name)?.ok_or("missing reference")?;
        assert!(budget.capture(root, name)?.is_none());
        assert!(budget.resolve(root, &reference).is_err());
    }
    Ok(())
}

fn local_file(folder: &Path, document: &str, value: &str) -> Option<Vec<u8>> {
    if !direct(document, 4096, 32) || !direct(value, 4096, 32) {
        return None;
    }
    let doc = Path::new(document);
    let path = doc.parent()?.join(value);
    regular(folder, doc)?;
    regular(folder, &path)?;
    let root = folder.canonicalize().ok()?;
    let full = root.join(&path);
    if full.canonicalize().ok()? != full {
        return None;
    }
    Some(
        std::ffi::CString::new(full.to_str()?)
            .ok()?
            .into_bytes_with_nul(),
    )
}
fn properties(
    facts: &Facts,
    node: &Term,
    folder: &Path,
    files: &mut usize,
) -> Option<Vec<Property>> {
    let Term::Blank(_) = node else { return None };
    let fields = facts.properties(node);
    if fields.is_empty() || fields.len() > super::wire::KNOBS {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut room = super::wire::SAYS / 2;
    let mut all = Vec::new();
    for (key, term) in fields {
        if !seen.insert(key) {
            return None;
        }
        let (kind, bytes, flags) = if let Term::Text(value, Literal::LocalPath(source)) = term {
            *files = files.checked_sub(1)?;
            // A native absolute path is POD, never portable state.
            ("Path", local_file(folder, source, value)?, 1)
        } else {
            let (kind, bytes) = scalar(term)?;
            (kind, bytes, 3)
        };
        let atom = format!("http://lv2plug.in/ns/ext/atom#{kind}");
        room = room.checked_sub(key.len() + atom.len() + bytes.len() + 20)?;
        all.push((key.to_string(), atom, flags, bytes));
    }
    Some(all)
}

/// Presets that need only controls.
pub fn presets(folder: &Path, uri: &str) -> Result<Vec<Preset>> {
    presets_with_state(folder, uri, |_| None)
}

/// Presets in the plug-in bundle and its neighbors. The helper checks and packages
/// the properties with the same codec it uses to save a session.
pub fn presets_with_state(
    folder: &Path,
    uri: &str,
    mut encode: impl FnMut(Vec<Property>) -> Option<super::presets::State>,
) -> Result<Vec<Preset>> {
    presets_with_origin(folder, uri, |_, properties| encode(properties))
}

/// Pass the ordinal from manifest.ttl before reading any separate preset
/// sheets. Catalog sorting and labels have no role in that identity.
pub fn presets_with_origin(
    folder: &Path,
    uri: &str,
    mut encode: impl FnMut(u32, Vec<Property>) -> Option<super::presets::State>,
) -> Result<Vec<Preset>> {
    presets_with_references(folder, uri, |slot, values, _| encode(slot, values))
}

/// The final argument requires verified references for a preset reached
/// through an index. Never fall back to a captured absolute path there.
pub fn presets_with_references(
    folder: &Path,
    uri: &str,
    mut encode: impl FnMut(u32, Vec<Property>, bool) -> Option<super::presets::State>,
) -> Result<Vec<Preset>> {
    let mut room = super::wire::SAYS - 64;
    let mut assets = FILES;
    const SETS: &str = "http://lv2plug.in/ns/ext/presets#";
    let plugin = read(folder)?.into_iter().find(|p| p.uri == uri);
    let ports = plugin.ok_or("the bundle has no such plug-in")?.ports;
    let controls = ports.iter().filter(|p| p.input && p.kind == Kind::Control);
    let controls = controls
        .map(|p| (&*p.symbol, p.id))
        .collect::<BTreeMap<_, _>>();
    let around = folder.parent().and_then(|p| std::fs::read_dir(p).ok());
    let around = around.into_iter().flatten().flatten().map(|e| e.path());
    let others = around.take(MOST).filter(|p| p != folder);
    let (mut made, kind) = (vec![], format!("{SETS}Preset"));
    for (which, folder) in std::iter::once(folder.to_path_buf())
        .chain(others)
        .enumerate()
    {
        if made.len() == super::presets::MOST {
            break;
        }
        let Ok(mut own) = Bundle::open(&folder) else {
            continue;
        };
        let mut bad = BTreeSet::new();
        // Preserve the manifest's link before a shared document contributes
        // links for other entries. Those names are relative to that document.
        let subjects = own
            .facts
            .all_of(&kind)
            .into_iter()
            .map(|one| {
                let link = if which > 0 {
                    forwarding_link(&own.facts, &one, uri)
                } else {
                    None
                };
                (one, link)
            })
            .collect::<Vec<_>>();
        for (n, (one, link)) in subjects.into_iter().enumerate() {
            let is = |t: &Term| matches!(t, Term::Name(n) if **n == *uri);
            if !own.facts.of(&one, &core("appliesTo")).any(is) {
                continue;
            }
            let files = match &link {
                Some(file) => vec![Term::Name(file.clone())],
                None => own.facts.of(&one, SEE_ALSO).cloned().collect::<Vec<_>>(),
            };
            let mut reads = |file: Term| {
                let Term::Name(file) = file else { return false };
                let good = !bad.contains(&file) && own.file(&file).is_ok();
                // One more than a bundle may have is not read either.
                let good = good && own.place(&file).is_some_and(|p| own.read.contains(&p));
                if !good {
                    bad.insert(file);
                }
                good
            };
            if !files.into_iter().all(&mut reads) {
                continue;
            }
            let leaf = if let Some(index) = link
                && own.facts.of(&one, SEE_ALSO).nth(1).is_some()
            {
                let Some(sheet) = own.indexed_sheet(&folder, &index, &one, uri) else {
                    continue;
                };
                Some(sheet)
            } else {
                None
            };
            let facts = leaf.as_ref().map_or(&own.facts, |s| &s.facts);
            let name = facts.text(&one, "http://www.w3.org/2000/01/rdf-schema#label");
            let Some(name) = name else { continue };
            let mut states = facts.of(&one, STATE);
            let state = match (states.next(), states.next()) {
                (None, None) => None,
                (Some(node), None) => {
                    let Some(saved) = properties(facts, node, &folder, &mut assets)
                        .and_then(|values| encode(n as u32, values, leaf.is_some()))
                    else {
                        continue;
                    };
                    Some(saved)
                }
                _ => continue,
            };
            let mut seen = BTreeSet::new();
            let (number, symbol) = (format!("{SETS}value"), core("symbol"));
            let value = |port: &Term| {
                // Of two nobody knows which one is meant.
                let only = |what| {
                    let mut all = facts.of(port, what);
                    match (all.next(), all.next()) {
                        (Some(Term::Text(own, _)), None) => Some(own),
                        _ => None,
                    }
                };
                let value = only(&number)?.parse::<f64>().ok();
                let value = value.filter(|x| x.is_finite())?;
                let id = *controls.get(&**only(&symbol)?)?;
                seen.insert(id).then_some((id, value))
            };
            let port = core("port");
            let values = facts.of(&one, &port).map(value).collect::<Option<Vec<_>>>();
            if let Some(values) = values
                .filter(|v| v.len() <= super::wire::KNOBS && (!v.is_empty() || state.is_some()))
            {
                let preset = Preset {
                    name: name.chars().filter(|c| !c.is_control()).collect(),
                    values: values.into_iter().collect(),
                    state,
                };
                let needed = serde_json::to_vec(&preset)?.len() + 1;
                if needed > room {
                    continue;
                }
                room -= needed;
                made.push(preset);
                if made.len() == super::presets::MOST {
                    break;
                }
            }
        }
    }
    made.sort_by_key(|p| p.name.to_lowercase());
    Ok(made)
}
/// The window for this system.
fn face(own: &Bundle, of: &Term) -> std::result::Result<Face, String> {
    let facts = &own.facts;
    let ui = |name: &str| format!("{UI}{name}");
    let kind = ui(match () {
        () if cfg!(windows) => "WindowsUI",
        () if cfg!(target_os = "macos") => "CocoaUI",
        () => "X11UI",
    });
    let all = ui("ui");
    let all = facts.of(of, &all).collect::<Vec<_>>();
    if all.is_empty() {
        return Err("the plug-in has no window of its own".into());
    }
    let mut why = "the window of the plug-in is not for this system".to_owned();
    for face in all.into_iter().filter(|f| facts.is_a(f, &kind)) {
        let names = |what: &str| {
            let all = facts.of(face, what).filter_map(|t| match t {
                Term::Name(name) => Some(name.to_string()),
                _ => None,
            });
            all.collect::<Vec<_>>()
        };
        let needs = names(&core("requiredFeature"));
        let known = ["parent", "resize", "touch", "idleInterface"].map(ui);
        let kept = ["noUserResize", "fixedSize"].map(ui);
        let missing = |n: &&String| {
            let plain = [URID_MAP, URID_UNMAP, OPTIONS].contains(&n.as_str());
            !plain && !known.contains(n) && !kept.contains(n)
        };
        if let Some(missing) = needs.iter().find(missing) {
            let missing = missing.chars().take(LONG).collect::<String>();
            why = format!("its window needs {missing}, which Bro Tools does not offer");
            continue;
        }
        let binary = [ui("binary"), core("binary")];
        let library = binary.iter().find_map(|b| names(b).into_iter().next());
        let library = library.and_then(|l| own.named(&l));
        let library = library.filter(|l| is_here(l).unwrap_or(false));
        let (Term::Name(uri), Some(library)) = (face, library) else {
            continue;
        };
        let may = names(&core("optionalFeature"));
        return Ok(Face {
            uri: uri.to_string(),
            library,
            fixed: needs.iter().chain(&may).any(|n| kept.contains(n)),
        });
    }
    Err(why)
}
fn plugin(own: &Bundle, of: &Term, room: &mut Room) -> Option<Plugin> {
    let Term::Name(uri) = of else { return None };
    let facts = &own.facts;
    let text = |of: &Term, what: &str| -> Option<String> {
        let text = facts.text(of, what)?;
        let plain = text.chars().map(|c| if c.is_control() { ' ' } else { c });
        Some(plain.take(LONG).collect())
    };
    let doap = |name: &str| format!("http://usefulinc.com/ns/doap#{name}");
    let maker = || {
        let project = facts.of(of, "http://lv2plug.in/ns/lv2core#project");
        let all = std::iter::once(of).chain(project);
        let all = all.flat_map(|p| {
            ["maintainer", "developer"].map(|w| facts.of(p, &doap(w)).next().cloned())
        });
        let name = "http://xmlns.com/foaf/0.1/name";
        all.flatten().find_map(|m| text(&m, name))
    };
    let number = |what: &str| text(of, &core(what)).unwrap_or_else(|| "0".into());
    let ports = ports(facts, of, room);
    let needs = core("requiredFeature");
    let needs = facts.of(of, &needs).filter_map(|t| match t {
        Term::Name(name) => Some(&**name),
        _ => None,
    });
    let needs = needs.collect::<Vec<_>>();
    let offered = [URID_MAP, URID_UNMAP, OPTIONS, FIXED, WORKER];
    let missing = |n: &&&str| !offered.contains(n) && !KEPT.contains(n);
    let missing = needs.iter().find(missing);
    let is = |kind: &str| facts.is_a(of, &core(kind));
    let library = own.library(of);
    let here = library
        .as_ref()
        .is_some_and(|l| is_here(l).unwrap_or(false));
    let mut made = Plugin {
        uri: uri.to_string(),
        name: text(of, &doap("name")).unwrap_or_default(),
        vendor: maker().unwrap_or_default(),
        version: format!("{}.{}", number("minorVersion"), number("microVersion")),
        library: library.unwrap_or_default(),
        instrument: is("InstrumentPlugin"),
        rings: is("ReverbPlugin") || is("DelayPlugin"),
        ports: vec![],
        face: face(own, of),
        not: missing.map(|m| {
            let m = m.chars().take(LONG).collect::<String>();
            format!("it needs {m}, which Bro Tools does not offer")
        }),
    };
    if !here {
        made.not = Some("it has nothing for this computer".into());
    }
    match ports {
        Ok(ports) => made.ports = ports,
        Err(e) => made.not = made.not.or(Some(e.to_string())),
    }
    for (input, name) in [(true, "inputs"), (false, "outputs")] {
        let count = made.main(input).len();
        // An instrument sounds without one.
        let plays = input && made.ports.iter().any(|p| p.notes);
        let least = if plays { 0 } else { 1 };
        if made.not.is_none() && !(least..=2).contains(&count) {
            made.not = Some(format!("it has {count} audio {name}, not one or two"));
        }
    }
    Some(made)
}
/// The unit of a port and what its steps are called.
fn words(facts: &Facts, port: &Term, room: &mut Room) -> Words {
    let label = "http://www.w3.org/2000/01/rdf-schema#label";
    let plain = |s: String| -> String {
        let mut s = s.replace(char::is_control, "");
        s.truncate(s.floor_char_boundary(STEP));
        s.shrink_to_fit();
        s
    };
    let units = "http://lv2plug.in/ns/extensions/units#";
    let unit = facts.of(port, &format!("{units}unit")).next().cloned();
    let unit = unit.and_then(|own| {
        let known = match &own {
            Term::Name(name) => name.strip_prefix(units).and_then(|n| {
                let known = UNITS.iter().find(|u| u.0 == n);
                known.map(|u| u.1.to_owned())
            }),
            _ => None,
        };
        known.or_else(|| facts.text(&own, &format!("{units}symbol")))
    });
    let point = core("scalePoint");
    // Also those that are of no use count, as they take time.
    let all = facts.of(port, &point).take_while(|_| room.takes(STEP));
    let names = all.filter_map(|p| {
        let value = facts.text(p, "http://www.w3.org/1999/02/22-rdf-syntax-ns#value")?;
        let value = value.parse::<f64>().ok().filter(|x| x.is_finite())?;
        Some((value, plain(facts.text(p, label)?)))
    });
    Words {
        names: names.collect(),
        unit: unit.map(plain).unwrap_or_default(),
    }
}
/// The units that LV2 has, as they are written.
const UNITS: [(&str, &str); 26] = [
    ("bar", "bars"),
    ("beat", "beats"),
    ("bpm", "BPM"),
    ("cent", "ct"),
    ("cm", "cm"),
    ("coef", ""),
    ("db", "dB"),
    ("degree", "°"),
    ("frame", "frames"),
    ("hz", "Hz"),
    ("inch", "in"),
    ("khz", "kHz"),
    ("km", "km"),
    ("m", "m"),
    ("mhz", "MHz"),
    ("midiNote", "MIDI note"),
    ("mile", "mi"),
    ("min", "min"),
    ("mm", "mm"),
    ("ms", "ms"),
    ("oct", "oct"),
    ("pc", "%"),
    ("s", "s"),
    ("semitone12TET", "semitones"),
    ("volts", "V"),
    ("dbfs", "dBFS"),
];
fn ports(facts: &Facts, of: &Term, names: &mut Room) -> Result<Vec<Port>> {
    let what = core("port");
    let all = facts.of(of, &what).collect::<Vec<_>>();
    if all.len() > PORTS {
        return Err("it has too many ports".into());
    }
    let mut made = vec![None; all.len()];
    let (mut symbols, mut ids, mut rooms) = (BTreeSet::new(), BTreeSet::new(), 0);
    for port in all {
        let number = |what: &str| facts.text(port, what)?.parse::<f64>().ok();
        let index = facts.text(port, &core("index"));
        let index = index.and_then(|n| n.parse::<usize>().ok());
        let place = index.and_then(|n| made.get_mut(n));
        let place = place.filter(|p| p.is_none());
        let place = place.ok_or("its ports are not numbered one by one")?;
        let named = |what: &str, name: &str| {
            let mut all = facts.of(port, what);
            all.any(|t| matches!(t, Term::Name(n) if **n == *name))
        };
        let property = core("portProperty");
        let is = |name: &str| named(&property, &core(name));
        let meant = core("designation");
        let for_host = |name: &str| named(&meant, &core(name));
        let room = number("http://lv2plug.in/ns/ext/resize-port#minimumSize");
        let room = (room.unwrap_or(0.) as usize).max(1 << 16);
        let a = |kind: &str| facts.is_a(port, kind);
        let kinds = [
            (core("AudioPort"), Kind::Audio),
            (core("CVPort"), Kind::Voltage),
            (core("ControlPort"), Kind::Control),
            (
                "http://lv2plug.in/ns/ext/atom#AtomPort".into(),
                Kind::Events(room),
            ),
        ];
        let kind = kinds.into_iter().find(|k| a(&k.0)).map(|k| k.1);
        let (input, output) = (a(&core("InputPort")), a(&core("OutputPort")));
        let symbol = facts.text(port, &core("symbol"));
        let fits = |s: &String| !s.is_empty() && s.len() <= LONG;
        let symbol = symbol.filter(fits).ok_or("a port has no symbol")?;
        if !symbols.insert(symbol.clone()) {
            return Err(format!("two of its ports are called {symbol}").into());
        }
        let optional = is("connectionOptional");
        let takes = |what: &str| named("http://lv2plug.in/ns/ext/atom#supports", what);
        let position = takes("http://lv2plug.in/ns/ext/time#Position");
        let notes = takes("http://lv2plug.in/ns/ext/midi#MidiEvent");
        let wanted = (position || notes) && input && room <= EVENTS;
        let kind = match kind {
            // It is left alone, wherever it leads.
            None | Some(Kind::Events(_)) if optional && !(wanted && kind.is_some()) => {
                Kind::Events(0)
            }
            Some(Kind::Events(room)) if room > EVENTS => {
                return Err(format!("its port {symbol} asks for {room} bytes").into());
            }
            Some(kind) if input != output => kind,
            _ => return Err(format!("nobody knows what its port {symbol} is for").into()),
        };
        if let Kind::Events(room) = kind {
            rooms += room;
        }
        let id = self::number(symbol.as_bytes());
        if kind == Kind::Control && input && !ids.insert(id) {
            return Err(format!("its control {symbol} cannot be told from another").into());
        }
        let steps = ["toggled", "integer", "enumeration"].map(is);
        let least = number(&core("minimum")).filter(|x| x.is_finite());
        let most = number(&core("maximum")).filter(|x| x.is_finite());
        let start = number(&core("default")).filter(|x| x.is_finite());
        let least = least.unwrap_or(0f64.min(start.unwrap_or(0.)));
        let most = most.unwrap_or(1f64.max(start.unwrap_or(0.)));
        let props = "http://lv2plug.in/ns/ext/port-props#notOnGUI";
        let group = |name: &str| format!("http://lv2plug.in/ns/ext/port-groups#{name}");
        let (member, of) = (group("group"), group("sideChainOf"));
        let mut groups = facts.of(port, &member);
        let aside = groups.any(|g| facts.of(g, &of).next().is_some());
        let [left, right] = ["left", "right"].map(|s| named(&meant, &group(s)));
        let name = facts
            .text(port, &core("name"))
            .unwrap_or_else(|| symbol.clone());
        *place = Some(Port {
            kind,
            input,
            symbol,
            id,
            side: i8::from(right) - i8::from(left),
            name: name
                .chars()
                .filter(|c| !c.is_control())
                .take(LONG)
                .collect(),
            aside: is("isSideChain") || aside,
            group: facts.of(port, &member).next().map(|g| {
                let name = facts.text(g, &core("name")).unwrap_or_default();
                (format!("{g:?}"), name)
            }),
            place: position,
            notes: notes && input,
            latency: is("reportsLatency") || for_host("latency"),
            least,
            most,
            start: start.unwrap_or(least),
            rated: is("sampleRate"),
            // What is counted out needs not be whole.
            steps: steps[0] || steps[1],
            hidden: named(&property, props) || for_host("enabled") || for_host("freeWheeling"),
            words: match kind == Kind::Control && input {
                true => words(facts, port, names),
                false => Words::default(),
            },
        });
    }
    if rooms > ROOM {
        return Err(format!("its ports ask for {rooms} bytes").into());
    }
    made.into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "its ports have a gap".into())
}
