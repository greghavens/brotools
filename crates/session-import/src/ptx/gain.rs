//! Which clip gain a clip has. A save must not give a clip that of another.
//!
//! That the list holds clip gain is inferred: the values fit in five real
//! sessions, and so do the clips that name them.
use super::{
    Placed,
    container::{Block, Container, Cursor},
    document::{AudioClip, Document, Playlist, TrackRow},
    levels::{self, Heard},
    save, tree,
};
use brotools_engine::{Clip, GainPoint, Result, Session, Track};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map::Entry},
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::Arc,
};

/// What a clip says about its gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Named {
    None,
    Row(u32),
    /// Its end has an unknown layout.
    Unread,
}
/// How long the end of a clip is that has no identity of its own.
pub(super) const PLAIN: [usize; 2] = [34, 35];
/// Every length seen, and where the number of the gain is in it.
pub(super) const ENDS: [usize; 3] = [34, 35, 51];
pub(super) const FIELD: usize = 29;
/// What a clip without a gain names.
pub(super) const NONE: u32 = u32::MAX;
/// The gain a clip names, from its core.
pub(super) fn named(c: &Container, core: &Block) -> Named {
    let read = || -> Result<Named> {
        let mut r = c.read(core);
        // A stretched clip has a block ahead of the end.
        let end = match core.of(0x2636).last() {
            Some(child) => c.after(core, child).rest(),
            None => {
                r.text()?;
                let widths = r.take(5)?;
                let sizes = widths[1..].iter().map(|w| (w >> 4) + (w & 15));
                // Two bytes of color and two more follow the numbers.
                r.skip(sizes.map(usize::from).sum::<usize>() + 4)?;
                r.rest()
            }
        };
        // One or two bytes follow, and then an identity in newer sessions.
        if !ENDS.contains(&end.len()) {
            return Ok(Named::Unread);
        }
        Ok(match Cursor::new(&end[FIELD..]).u32()? {
            NONE => Named::None,
            row => Named::Row(row),
        })
    };
    read().unwrap_or(Named::Unread)
}
/// Whether the session may have any. Only a list that is surely empty says no.
pub(super) fn any(c: &Container) -> bool {
    let empty = || -> Result<bool> {
        let Some(list) = c.top(0x2637)? else {
            return Ok(true);
        };
        let mut r = c.read(list);
        Ok(r.u32()? == 0 && r.rest().is_empty())
    };
    !empty().unwrap_or(false)
}
/// More points than any session needs, in the lines of all placed clips together.
/// Much of what is done with a session goes through those of every clip.
const MOST: u64 = 1 << 20;
/// The list of clip gain.
#[derive(Default)]
pub(super) struct Levels {
    /// The number of entries. None if there is no list that more can go into.
    rows: Option<u32>,
    /// Where an entry that a clip names starts, and what it sounds like.
    pub heard: HashMap<u32, (u64, Heard)>,
    /// The points of each line that a clip names.
    lines: HashMap<u32, u64>,
    /// How many clips play each entry.
    uses: HashMap<u32, u64>,
    /// How many more points there may be. None if a line had no room.
    left: Option<u64>,
}
impl Levels {
    /// Whether a line was left out for want of room. Any change to how often lines
    /// are played could then bring it back, or cost another one its place.
    pub fn is_short(&self) -> bool {
        self.left.is_none() && !self.lines.is_empty()
    }
}
/// What a line takes when this many clips play it. Even one that no track plays is
/// read once.
fn cost(points: u64, uses: u64) -> u64 {
    points.saturating_mul(uses.max(1))
}

/// The entries that clips name, if the whole list can be read. One that cannot be
/// read, or that takes too much, is not there.
pub(super) fn list(
    c: &Container,
    clips: &[AudioClip],
    playlists: &[Playlist],
    tracks: &[TrackRow],
) -> Levels {
    let mut uses = HashMap::<u32, u64>::new();
    clips.iter().filter_map(AudioClip::row).for_each(|n| {
        uses.entry(n).or_default();
    });
    // Each channel that plays a list has clips of its own.
    let mut plays = vec![0; playlists.len()];
    for &n in tracks.iter().flat_map(|t| &t.channels) {
        if let Some(count) = plays.get_mut(n) {
            *count += 1;
        }
    }
    for (list, &count) in playlists.iter().zip(&plays) {
        let placed = list.events.iter().filter(|e| !e.fade);
        let placed = placed.filter_map(|e| clips.get(e.index));
        // Opening leaves out those without a length.
        for n in placed.filter(|c| c.frames > 0).filter_map(AudioClip::row) {
            let uses = uses.entry(n).or_default();
            *uses = uses.saturating_add(count);
        }
    }
    let read = || -> Result<Levels> {
        let mut out = Levels::default();
        let Some(list) = c.top(0x2637)? else {
            return Ok(out);
        };
        let mut r = c.read(list);
        let (mut left, mut short) = (MOST, false);
        let count = r.u32()?;
        // With one more entry in the list, such a clip may have a gain.
        let mut whole = clips.iter().all(|c| match c.gain {
            Named::None => true,
            Named::Row(row) => row < count,
            Named::Unread => false,
        });
        for n in 0..count {
            let start = r.rest();
            r.skip(4)?;
            let size = r.u32()? as usize;
            r.skip(size)?;
            let row = || Cursor::new(&start[..8 + size]);
            whole &= levels::shape(&mut row()).is_ok();
            let Some(&uses) = uses.get(&n) else { continue };
            let Ok(level) = levels::entry(&mut row()) else {
                continue;
            };
            let points = level.points();
            if points > 0 {
                out.lines.insert(n, points);
            }
            match left.checked_sub(cost(points, uses)) {
                Some(rest) => {
                    left = rest;
                    out.heard.insert(n, (level.start(), level.heard()));
                }
                None => short = true,
            }
        }
        out.left = (!short).then_some(left);
        out.rows = whole.then_some(count);
        match r.rest().is_empty() {
            true => Ok(out),
            false => Err("the list of clip gain goes on".into()),
        }
    };
    let mut out = read().unwrap_or_default();
    out.uses = uses;
    out
}
/// Clips as text that shows every field, for comparing them. The color and what
/// Quantize did are reported on their own. A line is a number in there: many clips
/// can share a long one.
#[derive(Default)]
pub(super) struct Texts {
    /// By where they are. Each one is kept, so that no other can get its place.
    seen: HashMap<*const GainPoint, (Arc<[GainPoint]>, usize)>,
    lines: Vec<Arc<[GainPoint]>>,
    /// By what is in them.
    alike: HashMap<u64, Vec<usize>>,
}
/// A number for all that a line says. Others have another one, but for rare chance.
fn digest(line: &[GainPoint]) -> u64 {
    let mut hash = DefaultHasher::new();
    for p in line {
        // Both zeros are equal.
        (p.frame, (p.gain + 0.).to_bits(), p.step).hash(&mut hash);
    }
    hash.finish()
}
impl Texts {
    pub fn of(&mut self, clip: &Clip) -> String {
        let mut bare = clip.clone();
        (bare.props.color, bare.props.moved) = (None, 0);
        bare.props.file_color = None;
        bare.props.line = Arc::default();
        format!("{} {bare:?}", self.number(&clip.props.line, digest))
    }
    /// Lines with one digest are still compared.
    pub fn number(&mut self, line: &Arc<[GainPoint]>, digest: fn(&[GainPoint]) -> u64) -> usize {
        if line.is_empty() {
            return 0;
        }
        if let Some((_, n)) = self.seen.get(&line.as_ptr()) {
            return *n;
        }
        let alike = self.alike.entry(digest(line)).or_default();
        let equal = |n: &&usize| self.lines[**n - 1] == *line;
        let n = alike.iter().find(equal).copied().unwrap_or_else(|| {
            self.lines.push(line.clone());
            alike.push(self.lines.len());
            self.lines.len()
        });
        self.seen.insert(line.as_ptr(), (line.clone(), n));
        n
    }
}
/// Some clips of a track, whatever their order.
fn shown<'a>(texts: &mut Texts, track: &'a Track, some: impl Fn(&&'a Clip) -> bool) -> Vec<String> {
    let clips = track.clips.iter().filter(some);
    let mut clips = clips.map(|c| texts.of(c)).collect::<Vec<_>>();
    clips.sort_unstable();
    clips
}
impl AudioClip {
    /// The entry it names, wherever that is.
    fn row(&self) -> Option<u32> {
        match self.gain {
            Named::Row(row) => Some(row),
            _ => None,
        }
    }
}
impl Document {
    /// The entry a clip names. None if that cannot be read.
    pub(super) fn entry(&self, clip: usize) -> Option<u32> {
        match self.clips[clip].gain {
            Named::Row(row) => Some(row),
            Named::Unread if self.gains => None,
            _ => Some(NONE),
        }
    }
    /// What an entry sounds like.
    pub(super) fn sounds(&self, entry: u32) -> Option<Heard> {
        match entry {
            NONE => Some((1., Arc::default())),
            row => Some(self.levels.heard.get(&row)?.1.clone()),
        }
    }
    /// What to write into a copy of this clip so that it names an entry. Nothing
    /// if it has no known place for one, which only does without a list.
    pub(super) fn field(&self, clip: usize, entry: u32) -> Option<Option<u32>> {
        match self.clips.get(clip)?.gain {
            Named::Unread => (entry == NONE && !self.gains).then_some(None),
            _ => Some(Some(entry)),
        }
    }
    /// The gain this clip plays with. None if it has one that cannot be read.
    pub(super) fn heard(&self, clip: usize) -> Option<Heard> {
        self.sounds(self.entry(clip)?)
    }
}
/// The entries of the list that clips of a recording can name. No real clip begins
/// ahead of its entry, so none is given one that starts later.
pub(super) struct Entries<'a> {
    doc: &'a Document,
    /// The lines, so that each sound is a number.
    texts: Texts,
    /// Where an entry starts, and its sound.
    rows: HashMap<u32, (u64, Sound)>,
    /// By recording and sound, with the start. The one that starts first is last,
    /// and there is one for every key.
    pub same: HashMap<Key, Vec<(u64, u32)>>,
    /// Added ones, behind those of the list.
    new: Vec<(Key, Vec<u8>)>,
    /// How many clips play each entry, with the tracks written so far.
    uses: HashMap<u32, u64>,
    /// The room for more points, with the tracks written so far.
    left: Option<u64>,
}
/// The gain and the number of the line.
type Sound = (u32, usize);
type Key = (usize, Sound);
/// Of a clip without any.
const PLAINLY: Sound = (1f32.to_bits(), 0);
impl<'a> Entries<'a> {
    pub fn of(doc: &'a Document) -> Self {
        let mut texts = Texts::default();
        let mut sound = |heard: &Heard| (heard.0.to_bits(), texts.number(&heard.1, digest));
        let rows = doc.levels.heard.iter();
        let rows = rows.map(|(row, (start, heard))| (*row, (*start, sound(heard))));
        let rows = rows.collect::<HashMap<_, _>>();
        let mut same = HashMap::<_, Vec<_>>::new();
        for clip in &doc.clips {
            let Named::Row(row) = clip.gain else { continue };
            if let Some(&(start, sound)) = rows.get(&row) {
                let all = same.entry((clip.media, sound)).or_default();
                all.push((start, row));
            }
        }
        same.values_mut().for_each(|all| {
            all.sort_unstable_by(|a, b| b.cmp(a));
            all.dedup();
        });
        Self {
            doc,
            texts,
            rows,
            same,
            new: vec![],
            uses: doc.levels.uses.clone(),
            left: doc.levels.left,
        }
    }
    /// The entry for a clip that begins at this place of a recording. `own` is that
    /// of the clip it is made after. A gain that the list lacks gets a new one, but
    /// no line does.
    pub fn find(
        &mut self,
        (media, offset): (usize, u64),
        own: Option<u32>,
        gain: &Heard,
    ) -> Option<u32> {
        let sound = (gain.0.to_bits(), self.texts.number(&gain.1, digest));
        let found = own.and_then(|n| self.rows.get(&n));
        // Of entries that sound the same a clip keeps its own.
        if found.is_some_and(|&(start, its)| start <= offset && its == sound) {
            return own;
        }
        if sound == PLAINLY {
            return Some(NONE);
        }
        let key = (media, sound);
        let first = self.same.get(&key).and_then(|all| all.last());
        if let Some(&(_, row)) = first.filter(|e| e.0 <= offset) {
            return Some(row);
        }
        if sound.1 != 0 {
            return None;
        }
        let added = u32::try_from(self.new.len()).ok()?;
        let row = self.doc.levels.rows?.checked_add(added)?;
        let entry = levels::flat(offset, gain.0).filter(|_| row < NONE)?;
        self.same.entry(key).or_default().push((offset, row));
        self.new.push((key, entry));
        Some(row)
    }
    /// Takes note of what the clips of some playlists name from now on. Refused if
    /// opening the session would then read other lines than today: all of them
    /// together have a limit, and this can be a line of another track.
    pub fn play(&mut self, lists: &[(usize, Vec<u32>)]) -> bool {
        let doc = self.doc;
        let lines = &doc.levels.lines;
        // Only one channel plays each of them, and each is written once.
        let old = lists.iter().flat_map(|(n, _)| &doc.playlists[*n].events);
        let old = old.filter(|e| !e.fade).map(|e| &doc.clips[e.index]);
        let old = old.filter(|c| c.frames > 0).filter_map(AudioClip::row);
        let now = lists.iter().flat_map(|l| l.1.iter().copied());
        let mut change = HashMap::<u32, i64>::new();
        for (row, by) in old.map(|n| (n, -1)).chain(now.map(|n| (n, 1))) {
            if lines.contains_key(&row) {
                *change.entry(row).or_default() += by;
            }
        }
        change.retain(|_, by| *by != 0);
        if change.is_empty() {
            return true;
        }
        let Some(mut room) = self.left else {
            return false;
        };
        let mut need = 0_u64;
        for (row, by) in &change {
            let uses = self.uses.get(row).copied().unwrap_or(0);
            // What it took until now is part of the limit.
            room += cost(lines[row], uses);
            need = need.saturating_add(cost(lines[row], uses.saturating_add_signed(*by)));
        }
        let Some(left) = room.checked_sub(need) else {
            return false;
        };
        self.left = Some(left);
        for (row, by) in change {
            let uses = self.uses.entry(row).or_default();
            *uses = uses.saturating_add_signed(by);
        }
        true
    }
    /// Whether there is a limit to go by. Without one no change is taken at all.
    pub fn counts(&self) -> bool {
        self.left.is_some()
    }
    pub fn added(&self) -> usize {
        self.new.len()
    }
    /// Forgets the ones added after this count.
    pub fn rewind(&mut self, count: usize) {
        for (key, _) in self.new.drain(count..).rev() {
            if let Entry::Occupied(mut all) = self.same.entry(key) {
                all.get_mut().pop();
                if all.get().is_empty() {
                    all.remove();
                }
            }
        }
    }
    /// Puts the added ones behind the others.
    pub fn write(self, tree: &mut tree::Document) -> Result<()> {
        if self.new.is_empty() {
            return Ok(());
        }
        let list = tree.table(0x2637)?.flat()?;
        let count = list.first_chunk_mut::<4>().ok_or("no list of clip gain")?;
        let more = u32::try_from(self.new.len())?;
        let all = u32::from_le_bytes(*count).checked_add(more);
        *count = all.ok_or("too many clip gains")?.to_le_bytes();
        self.new.iter().for_each(|(_, row)| list.extend(row));
        Ok(())
    }
}
/// What the user has to know of the gain that is not applied, from the clips on
/// the tracks.
pub(super) fn unheard(doc: &Document, lanes: &[Placed]) -> Vec<Value> {
    let mut named = BTreeSet::new();
    let mut held = BTreeSet::new();
    // Where the clips of a lane start, with their numbers.
    let placed = |lane: &Placed| {
        let all = lane.events.iter().map(|&e| (lane.starts[e], e));
        let events = &doc.playlists[lane.list].events;
        all.map(|(at, e)| (at, events[e].index)).collect::<Vec<_>>()
    };
    for (n, lane) in lanes.iter().enumerate() {
        // Both sides of a stereo clip are one to the user, if both are not heard.
        let (other, own, its) = match (lane.width, lane.channel) {
            (2, 0) => (lanes.get(n + 1), ".L", ".R"),
            (2, _) => (lanes.get(n - 1), ".R", ".L"),
            _ => (None, "", ""),
        };
        let other = other.map_or(vec![], placed).into_iter();
        let other = other.filter(|(_, clip)| doc.heard(*clip).is_none());
        let other = other.map(|(at, clip)| (at, doc.clips[clip].name.as_str()));
        let other = other.collect::<HashSet<_>>();
        for (at, clip) in placed(lane) {
            if doc.heard(clip).is_some() {
                continue;
            }
            let c = &doc.clips[clip];
            held.insert(doc.media[c.media].name.as_str());
            let name = c.name.as_str();
            let bare = name.strip_suffix(own);
            let bare = bare.filter(|b| other.contains(&(at, &*format!("{b}{its}"))));
            named.insert(bare.unwrap_or(name));
        }
    }
    let mut out = Vec::new();
    if !named.is_empty() {
        out.push(json!({"clip_gain_unread":named}));
    }
    if !held.is_empty() {
        out.push(json!({"clip_gain_held":held}));
    }
    out
}
/// So many names go into one line.
const NAMES: usize = 12;
/// The line for one of these.
pub(super) fn describe(v: &Value) -> Option<String> {
    let list = |k: &str, what: &str| {
        let all = v[k].as_array()?;
        let some = all.iter().take(NAMES).filter_map(Value::as_str);
        let some = some.collect::<Vec<_>>().join(", ");
        let more = match all.len().saturating_sub(NAMES) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        Some(format!("{what}: {some}{more}"))
    };
    let clips = "The clip gain of these clips could not be read and is not applied";
    let held = "Because of unread clip gain, changes to clips of these recordings cannot be saved in the Pro Tools session yet";
    list("clip_gain_unread", clips).or_else(|| list("clip_gain_held", held))
}
/// The recordings that a clip shows whose gain cannot be read. No clip says that it
/// has one, so all clips of such a recording have to stay as they are.
pub(super) fn held(doc: &Document, lanes: &[Placed], session: &Session) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for lane in lanes {
        let Some(track) = save::find(&session.tracks, lane.origin) else {
            continue;
        };
        for (clip, &event) in track.clips.iter().zip(&lane.events) {
            let index = doc.playlists[lane.list].events[event].index;
            if doc.heard(index).is_none() {
                out.insert(clip.media.clone());
            }
        }
    }
    out
}
/// The mark shows that a clip can have come from elsewhere, though not that it had
/// a gain there which cannot be read. The rest of the track is written, so this is not about its clips.
const REPLACED: &str = "clip gain of colored or quantized clips";
/// Time that clips with a gain take, in order and without overlaps.
pub(super) fn spans<'a>(clips: impl Iterator<Item = &'a Clip>) -> Vec<(u64, u64)> {
    let mut all = clips
        .map(|c| (c.start, c.start.saturating_add(c.frames)))
        .collect::<Vec<_>>();
    all.sort_unstable();
    let mut out = Vec::<(u64, u64)>::new();
    for (start, end) in all {
        match out.last_mut() {
            Some(last) if start < last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}
/// The tracks on which such a clip is not in every field what it was on opening,
/// or anything that plays with it in another channel of the same track. They are
/// named, and keep their clips. `user` has the tracks as the user sees them,
/// with those that `now` has in two sides.
pub(super) fn touched(
    user: &Session,
    whole: &[(&Track, [Option<u64>; 2])],
    now: &Session,
    (before, lanes): (&Session, &[Placed]),
    held: &BTreeSet<PathBuf>,
) -> (Vec<save::Lost>, BTreeSet<u64>) {
    let (mut lost, mut locked) = (Vec::new(), BTreeSet::new());
    if held.is_empty() {
        return (lost, locked);
    }
    let mut joined = before.clone();
    joined.join_sides();
    // Channels that open apart from each other are still one track in the file.
    let mut rows = Vec::<Vec<u64>>::new();
    for lane in lanes {
        match rows.last_mut() {
            Some(row) if lane.channel > 0 => row.push(lane.origin),
            _ => rows.push(vec![lane.origin]),
        }
    }
    let raised = |c: &&Clip| c.files().any(|f| held.contains(f.0));
    let beside = |session: &Session, row: &[u64], origin: u64| {
        let others = row.iter().filter(|o| **o != origin);
        let others = others.filter_map(|o| save::find(&session.tracks, *o));
        spans(others.flat_map(|t| &t.clips).filter(raised))
    };
    let near = |c: &Clip, beside: &[(u64, u64)]| {
        let n = beside.partition_point(|s| s.0 < c.start.saturating_add(c.frames));
        n > 0 && c.start < beside[n - 1].1
    };
    let mut texts = Texts::default();
    for track in &user.tracks {
        let Some(origin) = track.origin else { continue };
        let pair = whole.iter().find(|w| std::ptr::eq(w.0, track)).map(|w| w.1);
        let opened = if pair.is_some() { &joined } else { before };
        let Some(old) = save::find(&opened.tracks, origin) else {
            continue;
        };
        let sides = match pair {
            Some(sides) => sides.into_iter().flatten().collect(),
            None => {
                let row = rows.iter().find(|r| r.contains(&origin));
                row.cloned().unwrap_or_default()
            }
        };
        let [new, was] = match pair {
            Some(_) => [vec![], vec![]],
            None => [user, before].map(|s| beside(s, &sides, origin)),
        };
        let clips = shown(&mut texts, track, |c| raised(c) || near(c, &new));
        let before = shown(&mut texts, old, |c| raised(c) || near(c, &was));
        if clips != before {
            for side in sides {
                let there = save::find(&now.tracks, side);
                if locked.insert(side)
                    && let Some(there) = there
                {
                    lost.push(save::Lost::of(there, "clips"));
                }
            }
        }
        let marked = |c: &Clip| c.props.color.is_some() || c.props.moved != 0;
        let mut clips = track.clips.iter();
        if clips.any(|c| marked(c) && (raised(&c) || near(c, &new))) {
            lost.push(save::Lost::of(track, REPLACED));
        }
    }
    (lost, locked)
}
