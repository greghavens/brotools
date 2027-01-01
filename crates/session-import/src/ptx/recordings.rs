//! Adds new recordings to the list of audio files. Much of a record is not
//! known. Those bytes come from a recording of the same kind in the same
//! session, and without one the recording is refused by name.
use super::{
    clips::{IDENTITY, cut, packed, random},
    document::Document,
    exactly,
    gain::NONE,
    identity,
    tree::{self, Node, Part},
};
use brotools_engine::{Result, broadcast, file_sha256, holds_aiff, inspect_wav, sha256};
use hound::SampleFormat;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LIST: u16 = 0x1004;
const NAMES: u16 = 0x103a;
const RECORD: u16 = 0x1003;
const CLIPS: u16 = 0x262a;
const CLIP: u16 = 0x2629;
const ALONE: &str = "new recording, the session has none of the same kind to go by";
/// A new clip is made after another one, and may not get the gain of that.
const RAISED: &str = "new recording, every clip it could be made after has clip gain";
pub(super) const LARGE: &str = "new recording, the session file would get too large";
/// Records and clips that new ones are made from are not larger. The records of
/// five real sessions take 329 bytes at most.
const LARGEST: usize = 1 << 14;
/// Names of files, next to those of folders and volumes.
const FILE: u8 = 2;
const WAVE: &[u8; 4] = b"EVAW";
/// No parent folder.
const TOP: u32 = u32::MAX;
/// SMPTE 330M label ahead of the two halves of a material number.
const LABEL: [u8; 16] = [
    0x06, 0x0a, 0x2b, 0x34, 1, 1, 1, 5, 1, 1, 0x0f, 0x10, 0x13, 0, 0, 0,
];
/// Seconds from 1601 to 1970.
const EPOCH: u64 = 11_644_473_600;

/// A recording that the document does not list yet.
#[derive(Clone)]
pub(super) struct New {
    pub sha256: Option<String>,
    /// Where the first clip of it would start with all of its material. Files
    /// that say nothing about their time are listed with this one.
    pub start: u64,
}
/// Where new recordings went in the list, and their contents.
pub(super) type Added = BTreeMap<PathBuf, (usize, String)>;
/// Recordings the session cannot have, and why.
pub(super) type Refused = Vec<(PathBuf, &'static str)>;
/// The files next to a session, and what is known of them.
pub(super) struct Shelf<'a> {
    /// The session can have mutes that move in its volumes.
    pub folded: bool,
    /// What of the file the session is without.
    pub bare: super::document::Unread,
    /// What media paths are relative to.
    pub home: &'a Path,
    /// By name in small letters.
    pub local: BTreeMap<String, Vec<PathBuf>>,
    /// The times that an earlier save gave to recordings, by their identity.
    pub times: BTreeMap<[u8; 16], u64>,
    /// Bytes the document may take.
    pub most: usize,
    /// Recordings whose clips stay as they are.
    pub held: BTreeSet<PathBuf>,
    /// What was found out about files. All attempts of a save share it.
    pub known: Known,
    pub limits: Limits<'a>,
}
/// What all attempts to write a session share.
#[derive(Default)]
pub(super) struct Limits<'a> {
    /// Whether one of them met a limit that all tracks share.
    pub met: Cell<bool>,
    /// It is a way back to what was saved before.
    pub back: Cell<bool>,
    pub budget: Option<&'a Budget>,
    /// All of the document is known, so that rows of tracks can go and move.
    pub ours: bool,
}
/// The attempts that are left for a whole save. Every one goes through the whole
/// session, and there are sessions in which most tracks have to be tried one by one.
pub(super) struct Budget(Cell<usize>);
impl Budget {
    pub fn new() -> Self {
        Self(Cell::new(2 * ATTEMPTS + RESERVE))
    }
}
/// The most for one search, and for one on the way back.
const ATTEMPTS: usize = 64;
const BACK: usize = 16;
/// What only ways back can take.
const RESERVE: usize = 6 * BACK;
impl Limits<'_> {
    pub fn most(&self) -> usize {
        if self.back.get() { BACK } else { ATTEMPTS }
    }
    /// Takes one more attempt, if there is any.
    pub fn take(&self) -> bool {
        let Some(Budget(left)) = self.budget else {
            return true;
        };
        let least = if self.back.get() { 0 } else { RESERVE };
        let more = left.get() > least;
        left.set(left.get() - usize::from(more));
        more
    }
}
impl Shelf<'_> {
    fn named(&self, name: &str) -> &[PathBuf] {
        self.local
            .get(&name.to_lowercase())
            .map_or(&[], Vec::as_slice)
    }
    /// The file, if opening the session again would find this one.
    fn find(&self, media: &Path) -> Option<&Path> {
        let name = media.file_name()?.to_str()?;
        let [one] = exactly(self.named(name), name)[..] else {
            return None;
        };
        let same = one.canonicalize().ok()? == self.home.join(media).canonicalize().ok()?;
        same.then_some(one)
    }
}

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}
fn text(name: &str) -> Vec<u8> {
    [&(name.len() as u32).to_le_bytes(), name.as_bytes()].concat()
}
/// Eight bytes that are the same for the same file.
fn mixed(part: u8, contents: &str, name: &str) -> [u8; 8] {
    let hash = sha256(format!("{part} {contents} {name}").as_bytes());
    let first = u64::from_str_radix(&hash[..16], 16);
    first.unwrap_or_default().to_be_bytes()
}
/// The date as the document has it, in steps of 100 ns.
pub(super) fn filed(at: SystemTime) -> Option<[u8; 8]> {
    let since = at.duration_since(UNIX_EPOCH).ok()?;
    let steps = (since.as_secs() + EPOCH).checked_mul(10_000_000)?;
    Some((steps + u64::from(since.subsec_nanos() / 100)).to_le_bytes())
}

/// Places in the record of a recording. None of them is taken for granted.
struct Layout {
    /// The originator of the file, behind the date of its last change.
    maker: usize,
    /// Behind the originator, which takes the room it needs.
    field: usize,
    /// Behind the second date.
    end: usize,
    /// The material number.
    label: usize,
}
impl Layout {
    /// None for records with anything out of place.
    fn of(record: &Node, number: usize) -> Option<Self> {
        let [
            Part::Bytes(at),
            Part::Node(form),
            Part::Node(empty),
            Part::Node(about),
            Part::Bytes(end),
        ] = &*record.parts
        else {
            return None;
        };
        let ([Part::Bytes(form)], 0x1001) = (&*form.parts, form.kind) else {
            return None;
        };
        // These are like this in all 266 records of five real sessions.
        if (empty.kind, empty.parts.len(), &**end) != (0x1033, 0, &[0; 4]) {
            return None;
        }
        let plain =
            form.len() == 31 && form[14..23] == [3, 0, 0, 0, 0, 0, 0, 0, 0x2a] && form[30] == 0;
        if !plain || word(at, 0)? as usize != number + 1 || about.kind != 0x2106 {
            return None;
        }
        let [Part::Bytes(head), Part::Node(blank), Part::Bytes(tail)] = &*about.parts else {
            return None;
        };
        let ([Part::Bytes(zeros)], 0x4301) = (&*blank.parts, blank.kind) else {
            return None;
        };
        if zeros.iter().any(|b| *b != 0) {
            return None;
        }
        // The third byte behind the date tells kinds of recordings apart.
        let marks = |at: &usize| {
            let ahead = head.get(at.checked_sub(20)?..*at)?;
            let known = ahead[8..11] == [1, 0, 0] && ahead[12..] == [0, 0, 0, 0, 0, 0, 0, 1];
            let size = Some(word(head, *at)? as usize).filter(|n| known && *n <= 32)?;
            let name = head.get(at + 4..at + 4 + size)?;
            let field = at + 4 + size;
            let about = head.get(field..field + 38)?;
            let plain = name.iter().all(|b| (32..127).contains(b))
                && about[..33].iter().all(|b| *b == 0)
                && about[33] == 1
                && matches!(
                    about[34],
                    0 | 0x10 | 0x20 | 0x30 | 0x40 | 0x50 | 0x60 | 0x70 | 0x80
                )
                && about[35..] == [0; 3];
            // The time of day in as few bytes as it needs, a zero and the date.
            let past = field + 38 + usize::from(about[34] >> 4);
            (plain && *head.get(past)? == 0).then_some((*at, field, past + 9))
        };
        let mut found = (20..head.len()).filter_map(|at| marks(&at));
        let (Some((maker, field, end)), None) = (found.next(), found.next()) else {
            return None;
        };
        if head.len() < end + 16 || !random(head.last_chunk()?) {
            return None;
        }
        let mut labels = tail.windows(16).enumerate().filter(|w| *w.1 == LABEL);
        let (Some((label, _)), None) = (labels.next(), labels.next()) else {
            return None;
        };
        let first = tail.get(label + 16..label + 32)?;
        (first[..8] == form[23..31]).then_some(Self {
            maker,
            field,
            end,
            label,
        })
    }
}

/// What is written about a file.
struct Facts {
    name: String,
    sha256: String,
    channels: u8,
    bits: u8,
    format: SampleFormat,
    frames: u64,
    /// That this is what the date in a record means is inferred. It is the time
    /// of the last change of 216 files in real sessions, to the second. The other
    /// 50 were copied since.
    date: [u8; 8],
    maker: String,
    time: u64,
    material: [[u8; 8]; 2],
    identity: [u8; 16],
}
impl Facts {
    fn of(
        media: &Path,
        new: &New,
        shelf: &Shelf,
        rate: u32,
    ) -> std::result::Result<Self, &'static str> {
        let nameless = "new recording, the name of the program that made it is not plain text";
        let foreign = "new recording, its material number is of an unknown kind";
        let odd = "new recording, not a WAV file that can be described";
        let away = "new recording, not in the folder with the recordings of the session";
        let file = shelf.find(media).ok_or(away)?;
        let name = file.file_name().and_then(|n| n.to_str()).ok_or(odd)?;
        if !name.to_ascii_lowercase().ends_with(".wav") || name.len() > 255 {
            return Err(odd);
        }
        if holds_aiff(file).map_err(|_| odd)? {
            return Err(odd);
        }
        let (spec, frames) = inspect_wav(file).map_err(|_| odd)?;
        if spec.sample_rate != rate {
            return Err("new recording, at another sample rate");
        }
        let date = std::fs::metadata(file).and_then(|m| m.modified());
        let date = date.ok().and_then(filed).ok_or(odd)?;
        let found = broadcast(file).map_err(|_| odd)?;
        let sha256 = match &new.sha256 {
            Some(sha256) => sha256.clone(),
            None => file_sha256(file).map_err(|_| odd)?,
        };
        let made = |part| mixed(part, &sha256, name);
        let mut own_id = [0; 16];
        own_id[..8].copy_from_slice(&made(2));
        own_id[8..].copy_from_slice(&made(3));
        own_id[6] = own_id[6] & 0x0f | 0x40;
        own_id[8] = own_id[8] & 0x3f | 0x80;
        // A file without a time keeps the one it was first saved with, wherever
        // its clips go afterwards.
        let guess = || *shelf.times.get(&own_id).unwrap_or(&new.start);
        let time = found.as_ref().map_or_else(guess, |f| f.time_reference);
        let umid = found.as_ref().map_or([0; 64], |f| f.umid);
        // Nothing is claimed about a file that does not say who made it. One
        // record of the five sessions is without a name as well.
        let maker = found.map_or(Some(String::new()), |f| f.originator);
        let plain = |m: &String| m.bytes().all(|b| (32..127).contains(&b));
        let maker = maker.filter(plain).ok_or(nameless)?;
        // A file without a material number gets a new one that stays the same.
        let mut material = [made(0), made(1)];
        material[0][7] = 0;
        if umid != [0; 64] {
            let half = |at: usize| umid[at..].first_chunk::<8>().copied();
            let own = umid[..16] == LABEL && umid[23] == 0 && umid[16..32] != [0; 16];
            let (true, Some(a), Some(b)) = (own, half(16), half(24)) else {
                return Err(foreign);
            };
            material = [a, b];
        }
        Ok(Self {
            name: name.into(),
            channels: spec.channels.try_into().map_err(|_| odd)?,
            bits: spec.bits_per_sample.try_into().map_err(|_| odd)?,
            format: spec.sample_format,
            frames,
            date,
            maker,
            time,
            material,
            identity: own_id,
            sha256,
        })
    }
    /// Whether a recording of the session has the same channels and samples. The
    /// file has the last word, as the record may not tell all formats apart.
    fn like(&self, doc: &Document, rows: &[&Node], n: usize, shelf: &Shelf) -> bool {
        let form = rows.get(n).and_then(|r| r.of(0x1001).next()?.parts.first());
        let Some(Part::Bytes(form)) = form else {
            return false;
        };
        if form.get(4..6) != Some(&[self.channels, self.bits]) {
            return false;
        }
        let media = &doc.media[n];
        let [file] = shelf.named(&media.name) else {
            return false;
        };
        inspect_wav(file).is_ok_and(|(spec, frames)| {
            // It has to be the file that the record is about.
            let own = (spec.channels, spec.sample_rate, frames)
                == (media.channels.into(), media.rate, media.frames);
            let same =
                (spec.bits_per_sample, spec.sample_format) == (self.bits.into(), self.format);
            own && media.rate == doc.rate && same
        })
    }
    /// A clip of the whole recording for each channel.
    fn clips(
        &self,
        model: &Node,
        number: usize,
        used: &HashSet<String>,
    ) -> Option<Vec<(String, Node)>> {
        let stem = &self.name[..self.name.len() - 4];
        let sides: &[&str] = match self.channels {
            1 => &[""],
            2 => &[".L", ".R"],
            _ => return None,
        };
        // Both sides share a name up to the side.
        let mut stems = (0..10_000).map(|n| match n {
            0 => stem.to_owned(),
            n => format!("{stem}-{n:02}"),
        });
        let free = |s: &String| !sides.iter().any(|e| used.contains(&format!("{s}{e}")));
        let stem = stems.find(free)?;
        let clip = |(side, end): (u32, &&str)| {
            let name = format!("{stem}{end}");
            let row = whole(model, &name, number, side, self)?;
            Some((name, row))
        };
        (0..).zip(sides).map(clip).collect()
    }
    /// A record for this file, from one of the same kind.
    fn record(&self, model: &Node, layout: &Layout, number: usize) -> Option<Node> {
        let mut out = model.clone();
        let [Part::Bytes(at), Part::Node(form), _, Part::Node(about), _] = &mut *out.parts else {
            return None;
        };
        at[..4].copy_from_slice(&u32::try_from(number + 1).ok()?.to_le_bytes());
        let form = form.head(31).ok()?;
        form[6..14].copy_from_slice(&self.frames.to_le_bytes());
        form[23..31].copy_from_slice(&self.material[0]);
        let [Part::Bytes(head), .., Part::Bytes(tail)] = &mut *about.parts else {
            return None;
        };
        let Layout {
            maker,
            field,
            end,
            label,
        } = *layout;
        let last = head.len() - 16;
        head[last..].copy_from_slice(&self.identity);
        head[maker - 20..maker - 12].copy_from_slice(&self.date);
        let time = packed(self.time);
        let mut about = head[field..field + 38].to_vec();
        about[34] = (time.len() as u8) << 4;
        let name = text(&self.maker);
        let all = [&name[..], &about, &time, &[0], &self.date];
        head.splice(maker..end, all.concat());
        tail[label + 16..label + 24].copy_from_slice(&self.material[0]);
        tail[label + 24..label + 32].copy_from_slice(&self.material[1]);
        Some(out)
    }
}

/// Why the list of a session cannot have this recording, whatever else is in it.
pub(super) fn refusal(media: &Path, home: &Path, rate: u32) -> Result<Option<&'static str>> {
    let shelf = Shelf {
        folded: false,
        bare: Default::default(),
        home,
        local: super::local_audio(home)?,
        times: BTreeMap::new(),
        most: 0,
        held: BTreeSet::new(),
        known: Known::default(),
        limits: Default::default(),
    };
    let new = New {
        sha256: None,
        start: 0,
    };
    Ok(match Facts::of(media, &new, &shelf, rate) {
        Err(why) => Some(why),
        Ok(f) if ![1, 2].contains(&f.channels) => Some("more than two channels"),
        Ok(f) => match (f.bits, f.format) {
            (16 | 24, SampleFormat::Int) | (32, SampleFormat::Float) => None,
            _ => Some("neither 16 or 24 bits nor 32 bit float"),
        },
    })
}
/// Adds the names behind the other files. Folders are named by the row they are
/// in, so those behind the new ones move on.
fn enlist(table: &mut Node, names: &[&str]) -> Option<()> {
    let body = table.flat().ok()?;
    let count = word(body, 0)?;
    let more = u32::try_from(names.len()).ok()?;
    let (mut at, mut place) = (4, None);
    let mut parents = Vec::new();
    for row in 0..count {
        let kind = *body.get(at)?;
        let parent = word(body, at + 1)?;
        let size = word(body, at + 5)? as usize;
        let name = body.get(at + 9..(at + 9).checked_add(size)?)?;
        let first = row == 0;
        if first != (kind == 1 && name == b"Audio Files") {
            return None;
        }
        let next = at + 13 + size;
        let end = body.get(next - 4..next)?;
        match kind {
            FILE if parent == 0 && end == WAVE => {
                // All files stand together.
                if row > 1 && place != Some((row, at)) {
                    return None;
                }
                place = Some((row + 1, next));
            }
            // A newly generated export begins with just its Audio Files folder.
            1 if first && count == 1 && parent == TOP => place = Some((1, next)),
            0 | 1 => parents.push((at + 1, parent)),
            _ => return None,
        }
        at = next;
    }
    let (row, place) = place?;
    if at != body.len() {
        return None;
    }
    for (at, parent) in parents {
        if parent != TOP && parent >= row {
            body[at..at + 4].copy_from_slice(&parent.checked_add(more)?.to_le_bytes());
        }
    }
    let new = names.iter().flat_map(|name| {
        let row = [&[FILE, 0, 0, 0, 0][..], &text(name), WAVE];
        row.concat()
    });
    let new = new.collect::<Vec<_>>();
    body.splice(place..place, new);
    body[..4].copy_from_slice(&count.checked_add(more)?.to_le_bytes());
    Some(())
}

/// A row for the whole of a new recording, from a clip of the same kind.
fn whole(model: &Node, name: &str, media: usize, side: u32, facts: &Facts) -> Option<Node> {
    let mut row = cut(model, name, 0, facts.frames, (Some(facts.time), None))?;
    let Some(Part::Bytes(tail)) = row.parts.iter_mut().find(|p| matches!(p, Part::Bytes(_))) else {
        return None;
    };
    let media = u32::try_from(media).ok()?.to_le_bytes();
    *tail.first_chunk_mut()? = media;
    tail.get_mut(4..8)?.copy_from_slice(&side.to_le_bytes());
    if row.version == 11
        && let Some(Part::Bytes(end)) = row.parts.last_mut()
    {
        end.get_mut(AGAIN..AGAIN + 4)?.copy_from_slice(&media);
    }
    Some(row)
}
/// Where newer clips have the number of their recording again, behind their last block.
const AGAIN: usize = 96;
/// Whether a clip has that number once, as the older real sessions, or twice and the same,
/// as all clips of the newer ones.
fn numbered(row: &Node) -> bool {
    let [Part::Node(_), Part::Bytes(tail), behind @ ..] = &*row.parts else {
        return false;
    };
    match (row.version, behind) {
        (7, []) => true,
        (7, [Part::Node(own), Part::Bytes(end)]) => own.kind == 0x4403 && end.len() == 2,
        (11, [Part::Node(own), Part::Bytes(end)]) => {
            own.kind == 0x4403
                && end.len() == AGAIN + 8
                && end[5..11] == *b"MdChun"
                && end[64..69] == *b"MdTEL"
                && end[AGAIN - 1] == 1
                && tail.starts_with(&end[AGAIN..AGAIN + 4])
                && end[AGAIN + 4..] == [0; 4]
        }
        _ => false,
    }
}
/// Whether a clip has nothing on it that belongs to its own recording. Those the
/// user cut are like that. Those that came with a recording are not, as they
/// repeat its material number.
fn ordinary(row: &Node) -> bool {
    if !numbered(row) {
        return false;
    }
    let [Part::Node(core), Part::Bytes(tail), ..] = &*row.parts else {
        return false;
    };
    let [Part::Bytes(core)] = &*core.parts else {
        return false;
    };
    let widths =
        word(core, 0).and_then(|n| core.get((n as usize).checked_add(4)?..)?.first_chunk());
    let Some([0 | 1, _, _, _, 8]) = widths else {
        return false;
    };
    let rest = tail.get(IDENTITY + 16..);
    rest.is_some_and(|r| r.iter().take(9).all(|b| *b == 0))
}

/// Only fresh exports use these independently generated models. Existing
/// sessions still require a matching recording from their own document.
fn export_model(facts: &Facts) -> Option<(usize, &'static Node, &'static Node)> {
    static MODELS: std::sync::OnceLock<Option<tree::Document>> = std::sync::OnceLock::new();
    let models = MODELS
        .get_or_init(|| tree::Document::read(super::export::SKELETONS[6]).ok())
        .as_ref()?;
    let list = |kind| models.tables.iter().find(|t| t.kind == kind);
    let format = match facts.bits {
        16 | 24 => SampleFormat::Int,
        32 => SampleFormat::Float,
        _ => return None,
    };
    if facts.format != format {
        return None;
    }
    let (index, record) = list(LIST)?.of(RECORD).enumerate().find(|(_, row)| {
        let form = row.of(0x1001).next().and_then(|n| n.parts.first());
        matches!(form, Some(Part::Bytes(bytes)) if bytes.get(4..6) == Some(&[facts.channels, facts.bits]))
    })?;
    let number = u32::try_from(index).ok()?;
    let clip = list(CLIPS)?.of(CLIP).find(|row| {
        ordinary(row)
            && matches!(row.parts.get(1), Some(Part::Bytes(bytes)) if word(bytes,0) == Some(number))
    })?;
    Some((index, record, clip))
}

/// Channels, bits, whether they are floats, and a recording of the session.
type Kind = (u8, u8, bool, usize);
/// Which recordings were found to be of which kind. Files are opened for that.
#[derive(Default)]
pub(super) struct Known(RefCell<HashMap<Kind, bool>>);

/// Puts recordings into the document, each with a clip for every channel. Gives
/// back where they went, and those it could not take with the reason. They take
/// up no more than `room` bytes.
pub(super) fn add(
    tree: &mut tree::Document,
    doc: &Document,
    new: &BTreeMap<PathBuf, New>,
    shelf: &Shelf,
    mut room: usize,
) -> (Added, Refused) {
    let mut refused = Refused::new();
    let mut taken = Vec::new();
    let mut names = HashSet::new();
    let mut files = HashSet::new();
    for media in &doc.media {
        names.insert(media.name.to_lowercase());
        files.extend(
            shelf
                .named(&media.name)
                .iter()
                .filter_map(|f| identity(f).ok()),
        );
    }
    for (media, new) in new {
        let mut no = |why| refused.push((media.clone(), why));
        match Facts::of(media, new, shelf, doc.rate) {
            Ok(facts) if !names.insert(facts.name.to_lowercase()) => {
                no("new recording, the session has one of that name");
            }
            Ok(facts) => match identity(shelf.find(media).unwrap_or(media)) {
                Ok(id) => match files.insert(id) {
                    true => taken.push((media, facts)),
                    false => no("new recording, the same file as another one"),
                },
                Err(_) => no("new recording, the same file as another one"),
            },
            Err(why) => no(why),
        }
    }
    let lists = |kind| tree.tables.iter().filter(move |t| t.kind == kind);
    let rows = lists(LIST).flat_map(|t| t.of(RECORD)).collect::<Vec<_>>();
    let cuts = lists(CLIPS).flat_map(|t| t.of(CLIP)).collect::<Vec<_>>();
    let clear = lists(LIST).count() == 1
        && lists(CLIPS).count() == 1
        && (rows.len(), cuts.len()) == (doc.media.len(), doc.clips.len());
    let mut added = Added::new();
    let mut records = Vec::new();
    let mut clips = Vec::new();
    let mut listed = Vec::new();
    let mut used = doc
        .clips
        .iter()
        .map(|c| c.name.clone())
        .collect::<HashSet<_>>();
    for (media, facts) in &taken {
        let number = doc.media.len() + added.len();
        // Each clip of a recording asks again, and every new one of its kind.
        let alike = |n: &usize| {
            let kind = (
                facts.channels,
                facts.bits,
                facts.format == SampleFormat::Float,
                *n,
            );
            let like = || facts.like(doc, &rows, *n, shelf);
            *shelf.known.0.borrow_mut().entry(kind).or_insert_with(like)
        };
        let mut why = ALONE;
        let mut made = || {
            if shelf.limits.ours {
                let (n, model, clip) = export_model(facts)?;
                let mut record = facts.record(model, &Layout::of(model, n)?, number)?;
                let form = record.child(0x1001).ok()?.head(4).ok()?;
                form[..4].copy_from_slice(&doc.rate.to_le_bytes());
                return Some((record, facts.clips(clip, number, &used)?));
            }
            // The last ones are the closest in time.
            let small = |n: &usize| rows[*n].size() <= LARGEST;
            let all = (0..rows.len()).rev().filter(small).filter(alike);
            let mut all = all.filter_map(|n| Some((n, Layout::of(rows[n], n)?)));
            let (n, layout) = all.next()?;
            let record = facts.record(rows[n], &layout, number)?;
            let fit = doc.clips.iter().zip(&cuts).enumerate();
            let mut fit = fit
                .filter(|(_, (c, row))| row.size() <= LARGEST && ordinary(row) && alike(&c.media));
            let first = fit.next()?;
            why = RAISED;
            let mut fit = std::iter::once(first).chain(fit);
            let (_, (_, model)) = fit.find(|(n, _)| doc.entry(*n) == Some(NONE))?;
            why = ALONE;
            let clips = facts.clips(model, number, &used)?;
            Some((record, clips))
        };
        match made().filter(|_| clear) {
            Some((record, rows)) => {
                let clips_size = rows.iter().map(|r| r.1.size()).sum::<usize>();
                let size = record.size() + clips_size + facts.name.len() + 13;
                let Some(left) = room.checked_sub(size) else {
                    refused.push((media.to_path_buf(), LARGE));
                    continue;
                };
                room = left;
                added.insert(media.to_path_buf(), (number, facts.sha256.clone()));
                records.push(record);
                listed.push(facts.name.as_str());
                for (name, row) in rows {
                    used.insert(name);
                    clips.push(row);
                }
            }
            None => refused.push((media.to_path_buf(), why)),
        }
    }
    if !added.is_empty() && put(tree, &listed, records, clips).is_none() {
        let why = "new recording, the list of recordings has an unknown layout";
        refused.extend(added.keys().map(|media| (media.clone(), why)));
        added.clear();
    }
    (added, refused)
}
/// Both lists take the new rows, or neither.
fn put(
    tree: &mut tree::Document,
    names: &[&str],
    records: Vec<Node>,
    clips: Vec<Node>,
) -> Option<()> {
    let mut list = tree.table(LIST).ok()?.clone();
    let mut cut = tree.table(CLIPS).ok()?.clone();
    enlist(list.child(NAMES).ok()?, names)?;
    let last = list
        .parts
        .iter()
        .rposition(|p| p.is(RECORD))
        .or_else(|| list.parts.iter().position(|p| p.is(NAMES)))?;
    let count = list.head(4).ok()?;
    let total = word(count, 0)?.checked_add(u32::try_from(records.len()).ok()?)?;
    count[..4].copy_from_slice(&total.to_le_bytes());
    let rows = records.into_iter().map(Part::Node);
    list.parts.splice(last + 1..last + 1, rows);
    cut.refill(0, CLIP, clips, false).ok()?;
    *tree.table(LIST).ok()? = list;
    *tree.table(CLIPS).ok()? = cut;
    Some(())
}

/// The places of a record that hold the date and the time.
fn stamps(record: &Node, number: usize) -> Option<(Layout, &Vec<u8>)> {
    let layout = Layout::of(record, number)?;
    let about = record.of(0x2106).next()?;
    match about.parts.first()? {
        Part::Bytes(head) => Some((layout, head)),
        Part::Node(_) => None,
    }
}
/// The time each recording is listed with, by its identity.
pub(super) fn times(raw: &[u8]) -> Result<BTreeMap<[u8; 16], u64>> {
    let tree = tree::Document::read(raw)?;
    let lists = tree.tables.iter().filter(|t| t.kind == LIST);
    let records = lists.flat_map(|t| t.of(RECORD).enumerate());
    let time = |(n, record): (usize, &Node)| {
        let (layout, head) = stamps(record, n)?;
        let mut time = [0; 8];
        let from = head.get(layout.field + 38..layout.end - 9)?;
        time.get_mut(..from.len())?.copy_from_slice(from);
        Some((*head.last_chunk()?, u64::from_le_bytes(time)))
    };
    Ok(records.filter_map(time).collect())
}
/// Gives the records behind the first `old` ones the dates that their files
/// have now. `files` has them by name.
pub(super) fn redate(raw: Vec<u8>, old: &[u8], files: &BTreeMap<&str, &Path>) -> Result<Vec<u8>> {
    let mut before = tree::Document::read(old)?;
    let old = before.table(LIST).map_or(0, |t| t.of(RECORD).count());
    let doc = Document::decode(&raw)?;
    if doc.media.len() == old {
        return Ok(raw);
    }
    let mut tree = tree::Document::read(&raw)?;
    let rows = tree.table(LIST)?.nodes().filter(|n| n.kind == RECORD);
    for (n, (row, media)) in rows.zip(&doc.media).enumerate().skip(old) {
        let unknown = || format!("the record of {} has an unknown layout", media.name);
        let file = files.get(&*media.name).ok_or_else(unknown)?;
        let date = filed(std::fs::metadata(file)?.modified()?).ok_or_else(unknown)?;
        let (Layout { maker, end, .. }, _) = stamps(row, n).ok_or_else(unknown)?;
        let head = row.child(0x2106)?.head(end)?;
        head[maker - 20..maker - 12].copy_from_slice(&date);
        head[end - 8..end].copy_from_slice(&date);
    }
    tree.write()
}
