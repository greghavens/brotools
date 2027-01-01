//! Elastic Audio: clips that play a stretched copy of their recording. Warp markers
//! hold moments of the recording at places of the copy, and what lies between two of
//! them is stretched or squeezed to fit. The copy is a file of its own, made ahead of
//! playback, or on tracks that stretch in real time it is made while it plays and never
//! written. The recording is only ever read. The pitch of a clip is shifted in the same
//! pass: it is stretched further, and played that much faster.
use super::*;
use render::{NewFile, Watch};
use std::collections::{BTreeMap, BTreeSet};
use stereo::Side;
use warped::Sounds;

/// How the time of a sound changes.
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case")]
pub enum Elastic {
    /// Long grains, for chords and mixes.
    #[default]
    Polyphonic,
    /// Short grains, for drums.
    Rhythmic,
    /// Grains in between, for one voice.
    Monophonic,
    /// Like a tape: the pitch changes with the speed.
    Varispeed,
}
impl Elastic {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Polyphonic, "Polyphonic"),
        (Self::Rhythmic, "Rhythmic"),
        (Self::Monophonic, "Monophonic"),
        (Self::Varispeed, "Varispeed"),
    ];
    /// Milliseconds of a grain, and how far it may be put off to fit the last one.
    pub(super) fn grain(self) -> (u32, u32) {
        match self {
            Self::Polyphonic => (90, 18),
            Self::Rhythmic => (30, 6),
            _ => (50, 14),
        }
    }
}
/// A frame of the recording, and the one of the clip's file where it is heard.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(deny_unknown_fields)]
pub struct WarpMark {
    pub source: u64,
    pub at: u64,
}
/// What a warped clip was made from. Until something is stretched, the clip plays the
/// recording itself.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Warp {
    pub how: Elastic,
    pub media: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<Side>,
    /// In order. Ahead of the first and behind the last one nothing is stretched.
    pub marks: Vec<WarpMark>,
    /// Editable anchors after a marker-only drag. Playback keeps using marks
    /// until an actual timing edit consumes the new positions.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_handles"
    )]
    handles: Vec<WarpMark>,
    /// How much higher it sounds, in hundredths of a semitone.
    #[serde(default, skip_serializing_if = "is_unshifted")]
    pub cents: i32,
    /// Target spectral envelope relative to the recording, in cents.
    /// None follows the pitch. Zero holds the original formant positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formants: Option<i32>,
    /// It is stretched while it plays. The clip then has its recording where it would
    /// have its file, and all of its places are those of the file that is not written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    /// The recordings that were cut at the same places, if it is more than one. All of
    /// them have a say in where that is, also once a clip plays only one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<Side>,
}
fn read_handles<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Vec<WarpMark>, D::Error> {
    use serde::de::Error;
    let handles = Vec::<WarpMark>::deserialize(input)?;
    if handles.iter().any(|m| m.source > 1 << 40 || m.at > 1 << 40) {
        return Err(D::Error::custom("warp marker beyond the recording"));
    }
    Map::of(&handles).check().map_err(D::Error::custom)?;
    Ok(handles)
}
/// A file that is made while it plays.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Live {
    /// How long it is.
    pub frames: u64,
}
/// What makes the sound of a clip that is stretched while it plays, beside its recordings.
/// Those that differ in this are different sounds, whatever their files are.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stretched {
    how: Elastic,
    marks: Vec<WarpMark>,
    cents: i32,
    formants: Option<i32>,
    frames: u64,
    cuts: Vec<PathBuf>,
}
fn is_unshifted(cents: &i32) -> bool {
    *cents == 0
}
/// Two octaves, up or down.
pub const MOST_CENTS: i32 = 2_400;
pub(super) fn is_shift(cents: i32) -> bool {
    (-MOST_CENTS..=MOST_CENTS).contains(&cents)
}
impl Clip {
    /// How long its file is, if that is made while it plays.
    pub(super) fn live(&self) -> Option<(&Warp, &Live)> {
        let warp = self.props.warp.as_deref()?;
        Some((warp, warp.live.as_ref()?))
    }
    /// None if it plays its files as they are.
    pub fn stretched(&self) -> Option<Stretched> {
        let (warp, live) = self.live()?;
        Some(Stretched {
            how: warp.how,
            marks: warp.marks.clone(),
            cents: warp.cents,
            formants: warp.formants,
            frames: live.frames,
            cuts: warp.cuts.iter().map(|c| c.media.clone()).collect(),
        })
    }
    /// How long the file is that it plays, where the shortest recording behind it has so
    /// many frames. That of one that is stretched while it plays has to lie within them.
    pub(super) fn file_length(&self, shortest: u64) -> Result<u64> {
        let Some((warp, live)) = self.live() else {
            return Ok(shortest);
        };
        let far = |m: &WarpMark| m.source > 1 << 40 || m.at > live.frames;
        let tape = warp.how == Elastic::Varispeed && (warp.cents != 0 || warp.formants.is_some());
        let odd = warp.marks.is_empty() || warp.marks.iter().any(far);
        let long = (1..=u64::from(u32::MAX)).contains(&live.frames);
        let map = Map::of(&warp.marks);
        // So far a place can be off once it is rounded.
        let inside = |at: u64| (-FAR..=shortest as f64 + FAR).contains(&map.source(at as f64));
        let fits = !tape
            && !odd
            && long
            && is_shift(warp.cents)
            && warp.formants.is_none_or(is_shift)
            && map.check().is_ok();
        match fits && inside(0) && inside(live.frames) {
            true => Ok(live.frames),
            false => Err(format!("{}: damaged warp markers", self.title()).into()),
        }
    }
    /// The places of its file, if that is made while it plays.
    pub(super) fn live_map(&self) -> Option<Map> {
        self.live().map(|(warp, _)| Map::of(&warp.marks))
    }
    /// What is heard at a place of its file, as a place of the file that is searched
    /// for sounds. That is another one where it is stretched while it plays.
    pub fn searched(&self, at: u64) -> u64 {
        let map = self.live_map();
        map.map_or(at, |map| map.source(at as f64).round().max(0.) as u64)
    }
    /// The other way.
    pub fn found(&self, at: u64) -> u64 {
        let map = self.live_map();
        map.map_or(at, |map| map.place(at as f64).round().max(0.) as u64)
    }
    /// How much higher it sounds than its recording, in hundredths of a semitone.
    pub fn cents(&self) -> i32 {
        self.props.warp.as_ref().map_or(0, |w| w.cents)
    }
    /// Formant shift relative to the recording. None follows pitch.
    pub fn formants(&self) -> Option<i32> {
        self.props.warp.as_ref().and_then(|w| w.formants)
    }
    /// How many frames of its recording it plays.
    pub fn recorded(&self) -> f64 {
        let marks = self.props.warp.as_ref().map_or(&[][..], |w| &w.marks);
        let map = Map::of(marks);
        map.source((self.offset + self.frames) as f64) - map.source(self.offset as f64)
    }
}
impl Warp {
    /// Original recordings start at frame zero. Positions in the stretched file
    /// use the same rounding as its clip, including the clip's timeline offset.
    pub(super) fn change_rate(
        &mut self,
        recording: impl Fn(u64) -> Result<u64>,
        file: impl Fn(u64) -> Result<u64>,
    ) -> Result<()> {
        for marks in [&mut self.marks, &mut self.handles] {
            for m in marks.iter_mut() {
                m.source = recording(m.source)?;
                m.at = file(m.at)?;
                if m.source > 1 << 40 || m.at > 1 << 40 {
                    return Err("warp marker beyond the recording".into());
                }
            }
            // Rounding cannot silently combine two markers or reverse a segment.
            Map::of(marks).check()?;
        }
        if let Some(live) = &mut self.live {
            live.frames = file(live.frames)?;
            if !(1..=u64::from(u32::MAX)).contains(&live.frames) {
                return Err("unsupported real-time stretch length".into());
            }
        }
        Ok(())
    }

    pub fn handles(&self) -> &[WarpMark] {
        if self.handles.is_empty() {
            &self.marks
        } else {
            &self.handles
        }
    }

    fn relocate(&mut self, from: Option<u64>, to: u64) -> Result<()> {
        let mut handles = self.handles().to_vec();
        let source = Map::of(&self.marks).source(to as f64).round();
        if source < 0. || source > (1u64 << 40) as f64 {
            return Err("marker beyond the recording".into());
        }
        let next = WarpMark {
            source: source as u64,
            at: to,
        };
        if let Some(at) = from {
            let i = handles
                .binary_search_by_key(&at, |m| m.at)
                .map_err(|_| "no warp marker there")?;
            handles[i] = next;
        } else if let Err(i) = handles.binary_search_by_key(&to, |m| m.at) {
            handles.insert(i, next);
        }
        Map::of(&handles).check()?;
        self.handles = if handles == self.marks {
            vec![]
        } else {
            handles
        };
        Ok(())
    }
    /// Every recording it was made from, without those that only share its cuts.
    pub(super) fn files(&self) -> impl Iterator<Item = (&Path, Option<&str>)> {
        let right = self.right.iter();
        let right = right.map(|r| (r.media.as_path(), r.sha256.as_deref()));
        std::iter::once((self.media.as_path(), self.sha256.as_deref())).chain(right)
    }
    /// The same with those that share its cuts.
    pub(super) fn files_mut(
        &mut self,
    ) -> impl Iterator<Item = (&mut PathBuf, &mut Option<String>)> {
        let more = self.right.iter_mut().chain(&mut self.cuts);
        let more = more.map(|r| (&mut r.media, &mut r.sha256));
        std::iter::once((&mut self.media, &mut self.sha256)).chain(more)
    }
    /// Those that share its cuts, in their order.
    pub(super) fn cut_files(&self) -> impl Iterator<Item = (&Path, Option<&str>)> {
        let own = self.cuts.iter();
        own.map(|r| (r.media.as_path(), r.sha256.as_deref()))
    }
}
/// What a hand does to the warp markers of a clip, on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WarpEdit {
    Add(u64),
    Remove(u64),
    /// From where to where. Without a marker there, a new one is moved. The ends of the
    /// clip hold still.
    Move(u64, u64),
    /// Change only the position of an existing interior handle.
    Relocate(u64, u64),
    /// Add or remove a manually marked transient in Analysis view.
    Event(u64, bool),
    /// The start, or the end, goes there, and all of the clip is stretched.
    Stretch(bool, u64),
    /// It sounds so many hundredths of a semitone higher than its recording, and has
    /// this many frames.
    Tune(i32, u64),
    /// Tune and set a separate formant shift, or let it follow pitch again.
    Envelope(i32, u64, Option<i32>),
    /// No marker is left, and nothing is stretched or shifted.
    Clear,
    /// All of it is made again like this.
    How(Elastic),
}
/// Most and least that a part can be stretched.
pub(super) const FAR: f64 = 8.;

/// What becomes of the warp markers of a clip.
#[derive(Clone, Copy)]
enum Change<'a> {
    Edit(WarpEdit),
    /// Several at once, from where to where.
    Moves(&'a [(u64, u64)]),
    /// None moves. What the clip plays is written, or made while it plays, as the track
    /// has it now.
    Keep,
    Bend(Bend<'a>),
}
/// All places of a file move, as the tempo has it, and the clip with them.
#[derive(Clone, Copy)]
pub(super) struct Bend<'a> {
    /// Where the clip begins then. Its file counts from there as before.
    pub start: u64,
    /// Where a place of the file goes.
    pub goes: &'a dyn Fn(i64) -> i64,
    /// The place where the session begins. Nothing is stretched ahead of it.
    pub zero: i64,
    /// The frames from there on between which all goes evenly, in order.
    pub turns: &'a [u64],
    /// Where sounds begin in the recordings. Each is held, as what lies between two
    /// markers is only as exact as its grains are.
    pub sounds: &'a [u64],
}
/// Warp markers of clips that move, those of each clip from where to where.
pub type WarpMoves = BTreeMap<(usize, usize), Vec<(u64, u64)>>;
/// Places in the file of a clip, which can lie ahead of it while it is planned, and
/// what is heard there.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Map(pub Vec<(i64, i64)>);
impl Map {
    pub fn of(marks: &[WarpMark]) -> Self {
        let own = marks.iter().map(|m| (m.source as i64, m.at as i64));
        Self(own.collect())
    }
    /// What is heard at a place.
    pub fn source(&self, at: f64) -> f64 {
        Self::through(&self.0, at, |m| (m.1, m.0))
    }
    /// Where something is heard.
    pub fn place(&self, source: f64) -> f64 {
        Self::through(&self.0, source, |m| *m)
    }
    fn through(all: &[(i64, i64)], x: f64, way: impl Fn(&(i64, i64)) -> (i64, i64)) -> f64 {
        let n = all.partition_point(|m| way(m).0 as f64 <= x);
        let beside = |m: &(i64, i64)| way(m).1 as f64 + x - way(m).0 as f64;
        match (n.checked_sub(1).and_then(|n| all.get(n)), all.get(n)) {
            (Some(a), Some(b)) => {
                let ((x0, y0), (x1, y1)) = (way(a), way(b));
                y0 as f64 + (x - x0 as f64) * (y1 - y0) as f64 / (x1 - x0) as f64
            }
            (Some(one), None) | (None, Some(one)) => beside(one),
            (None, None) => x,
        }
    }
    fn plain(&self) -> bool {
        self.0.windows(2).all(Self::straight)
    }
    /// Nothing is stretched between two markers.
    pub fn straight(m: &[(i64, i64)]) -> bool {
        m[1].0 - m[0].0 == m[1].1 - m[0].1
    }
    /// Why two of them cannot be neighbors.
    pub fn wrong(m: &[(i64, i64)]) -> Option<&'static str> {
        let (source, place) = (m[1].0 - m[0].0, m[1].1 - m[0].1);
        if source < 1 || place < 1 {
            return Some("a warp marker cannot pass another one");
        }
        let ratio = place as f64 / source as f64;
        // A frame or two are no matter.
        let far = source > 8 && !(1. / FAR..=FAR).contains(&ratio);
        far.then_some("this is further than the audio can be stretched")
    }
    pub fn check(&self) -> Result<()> {
        match self.0.windows(2).find_map(Self::wrong) {
            Some(why) => Err(why.into()),
            None => Ok(()),
        }
    }
    /// As the tempo has it, from the start of the session on and as far beside these ends of
    /// a clip as its file goes. The ends come first, and what would fall on the frame of
    /// another one goes.
    fn bent(&self, ends: [i64; 2], bend: Bend, (length, more): (u64, u64)) -> Self {
        let ([first, last], more) = (ends, more as i64);
        let (least, most) = (self.place(0.).ceil(), self.place(length as f64));
        let from = (least as i64).max(first - more).max(bend.zero).min(first);
        let to = (most as i64).min(last.saturating_add(more)).max(last);
        let within = |all: &'_ [u64], [from, to]: [i64; 2]| {
            let at = |x: i64| all.partition_point(|n| (*n as i64) < x);
            at(from)..at(to).max(at(from))
        };
        let turns = &bend.turns[within(bend.turns, [from, to].map(|at| at - bend.zero))];
        let heard = [from, to].map(|at| self.source(at as f64).round() as i64);
        let sounds = bend.sounds[within(bend.sounds, heard)].iter();
        let sounds = sounds.map(|s| self.place(*s as f64).round() as i64);
        let mut all = turns
            .iter()
            .map(|t| *t as i64 + bend.zero)
            .collect::<BTreeSet<_>>();
        all.extend(sounds.filter(|at| (from..to).contains(at)));
        all.extend([from, to, first, last]);
        all.extend(self.0.iter().map(|m| m.1));
        let point = |at: i64| {
            let known = self
                .0
                .binary_search_by_key(&at, |m| m.1)
                .map(|n| self.0[n].0);
            let source = known.unwrap_or_else(|_| self.source(at as f64).round() as i64);
            // Nothing is stretched beside that.
            let near = at.clamp(from, to);
            (
                source.clamp(0, length as i64),
                (bend.goes)(near) + at - near,
            )
        };
        let ahead = |a: (i64, i64), b: (i64, i64)| a.0 < b.0 && a.1 < b.1;
        let held = ends.map(|at| (at, point(at)));
        let mut out = Vec::<(i64, i64)>::new();
        for at in all {
            let new = point(at);
            let clear = held.iter().all(|(end, own)| match at.cmp(end) {
                std::cmp::Ordering::Less => ahead(new, *own),
                std::cmp::Ordering::Equal => true,
                std::cmp::Ordering::Greater => ahead(*own, new),
            });
            let free = out.last().is_none_or(|own| ahead(*own, new));
            if ends.contains(&at) || clear && free {
                out.push(new);
            }
        }
        Self(out)
    }
    /// With markers at these ends of a clip, which hold still, and with these places moved.
    pub fn moved(&self, ends: [i64; 2], moves: &BTreeMap<i64, i64>) -> Self {
        let known = |at: &i64| self.0.binary_search_by_key(at, |m| m.1).is_ok();
        let new = ends.iter().chain(moves.keys()).collect::<BTreeSet<_>>();
        let new = new.into_iter().filter(|at| !known(at));
        let new = new.map(|at| (self.source(*at as f64).round() as i64, *at));
        let mut all = self.0.iter().copied().chain(new).collect::<Vec<_>>();
        all.sort_by_key(|m| m.1);
        for m in &mut all {
            m.1 = moves.get(&m.1).copied().unwrap_or(m.1);
        }
        Self(all)
    }
}

/// The clips of all sides as they will be, and what their new files have in common.
struct Plan {
    clips: Vec<Clip>,
    map: Map,
    /// How long those files are. None if the clips need no new ones.
    length: Option<u64>,
}
/// `length` is that of the shortest recording, and `more` what a file holds beside the
/// clips. All sides have the same place and the same markers.
fn plan(sides: &[&Clip], change: Change, how: Elastic, length: u64, more: u64) -> Result<Plan> {
    let clip = *sides.first().ok_or("choose an audio clip")?;
    let bent = match change {
        Change::Bend(bend) => Some(bend),
        _ => None,
    };
    for side in sides.iter().filter(|_| bent.is_none()) {
        side.editable()?;
        if !side.props.groups.is_empty() {
            return Err("ungroup the clip first".into());
        }
    }
    let apply = matches!(
        change,
        Change::Moves(_) | Change::Edit(WarpEdit::Move(..) | WarpEdit::Remove(_))
    );
    let marks = clip
        .props
        .warp
        .as_ref()
        .map_or(&[][..], |w| if apply { w.handles() } else { &w.marks });
    let cents = match change {
        Change::Edit(WarpEdit::Tune(cents, _) | WarpEdit::Envelope(cents, _, _)) => cents,
        Change::Edit(WarpEdit::Clear) => 0,
        _ => clip.cents(),
    };
    let formants = match change {
        Change::Edit(WarpEdit::Envelope(_, _, target)) => target,
        Change::Edit(WarpEdit::Clear) => None,
        _ => clip.formants(),
    }
    .filter(|&target| cents != 0 || target != 0);
    if !formants.is_none_or(is_shift) {
        return Err("the formant shift is limited to two octaves".into());
    }
    if !is_shift(cents) {
        return Err("the pitch goes up or down by two octaves at most".into());
    }
    if (cents != 0 || formants.is_some()) && how == Elastic::Varispeed {
        let why = "with Varispeed the pitch follows the length. Reset pitch and formants, \
                   or choose another kind of Elastic Audio";
        return Err(why.into());
    }
    let old = Map::of(marks);
    let (first, last) = (clip.offset as i64, (clip.offset + clip.frames) as i64);
    let place = |at: u64| at as i64 - clip.start as i64 + first;
    let mut map = old.clone();
    let mark = |map: &mut Map, at: i64| {
        let n = map.0.partition_point(|m| m.1 < at);
        if map.0.get(n).is_none_or(|m| m.1 != at) {
            let source = old.source(at as f64).round() as i64;
            map.0.insert(n, (source, at));
        }
    };
    let inside = |at: i64| match first < at && at < last {
        true => Ok(()),
        false => Err("the ends of a clip hold still. Choose a place inside it"),
    };
    let mut start = clip.start;
    let one;
    let (edit, moves) = match change {
        Change::Edit(WarpEdit::Move(from, to)) => {
            one = [(from, to)];
            (None, &one[..])
        }
        Change::Edit(edit) => (Some(edit), &[][..]),
        Change::Moves(all) => (None, all),
        Change::Keep | Change::Bend(_) => (None, &[][..]),
    };
    match edit {
        _ if bent.is_some() => {}
        Some(WarpEdit::Relocate(..) | WarpEdit::Event(..)) => {
            return Err("relocation needs an existing marker".into());
        }
        Some(WarpEdit::Add(at)) => {
            inside(place(at))?;
            mark(&mut map, place(at));
        }
        Some(WarpEdit::Remove(at)) => {
            inside(place(at))?;
            for at in [first, last] {
                mark(&mut map, at);
            }
            map.0.retain(|m| m.1 != place(at));
        }
        None | Some(WarpEdit::Move(..)) => {
            // What lies outside of the clip stays, and so do its ends.
            let mut all = BTreeMap::new();
            for (from, to) in moves {
                inside(place(*from))?;
                inside(place(*to))?;
                all.insert(place(*from), place(*to));
            }
            map = old.moved([first, last], &all);
        }
        Some(WarpEdit::Tune(_, frames) | WarpEdit::Envelope(_, frames, _))
            if frames == clip.frames => {}
        Some(edit @ (WarpEdit::Stretch(..) | WarpEdit::Tune(..) | WarpEdit::Envelope(..))) => {
            let end = clip.start + clip.frames;
            let (ahead, to) = match edit {
                WarpEdit::Stretch(ahead, to) => (ahead, to),
                WarpEdit::Tune(_, frames) | WarpEdit::Envelope(_, frames, _) => {
                    (false, clip.start.saturating_add(frames))
                }
                _ => (false, end),
            };
            let frames = match ahead {
                true => end.checked_sub(to),
                false => to.checked_sub(clip.start),
            };
            let frames = frames.filter(|n| *n > 0).ok_or("nothing would be left")?;
            for at in [first, last] {
                mark(&mut map, at);
            }
            let scale = frames as f64 / clip.frames as f64;
            let by = frames as i64 - clip.frames as i64;
            for m in &mut map.0 {
                m.1 = match m.1 {
                    at if at <= first => at,
                    at if at >= last => at + by,
                    at => first + ((at - first) as f64 * scale).round() as i64,
                };
            }
            start = if ahead { to } else { start };
        }
        Some(WarpEdit::Clear) => map.0.clear(),
        Some(WarpEdit::How(_)) => {}
    }
    if let Some(bend) = bent {
        start = bend.start;
        map = old.bent([first, last], bend, (length, more));
    }
    map.check()?;
    if (cents != 0 || formants.is_some()) && map.0.is_empty() {
        // It says where the file begins.
        mark(&mut map, first);
    }
    let stretched = !old.plain()
        || clip
            .props
            .warp
            .iter()
            .any(|w| w.media != clip.media || w.live.is_some());
    let quiet = matches!(edit, Some(WarpEdit::Add(_))) && stretched;
    let plain = map.plain() && !quiet && cents == 0 && formants.is_none();
    // Where anything of a clip goes that is heard with a moment of the recording.
    let along = |at: i64| match edit {
        _ if bent.is_some() => bent.map_or(at, |bend| (bend.goes)(at)),
        Some(WarpEdit::Add(_) | WarpEdit::How(_)) => at,
        _ => map.place(old.source(at as f64)).round() as i64,
    };
    let (begin, end) = (along(first), along(last));
    // A file can hold what the recordings do, and no more.
    let reach = (
        map.place(0.).round() as i64,
        map.place(length as f64).round() as i64,
    );
    if begin < reach.0 || end > reach.1 || end <= begin {
        return Err("the recording does not reach that far".into());
    }
    let ramps = |f: &Fades| {
        [
            f.first,
            f.first + f.fade_in,
            f.end.saturating_sub(f.fade_out),
            f.end,
        ]
    };
    // They all begin at one place, whatever only one of them has.
    let mut far = (begin - more as i64, end + more as i64);
    for at in sides.iter().flat_map(|side| {
        let stored = side.props.bypassed.iter().flat_map(|b| b.line.iter());
        let line = side.props.line.iter().chain(stored).map(|p| p.frame);
        let fades = side.fades.iter().flat_map(ramps);
        line.chain(side.props.sync).chain(fades).collect::<Vec<_>>()
    }) {
        far = (far.0.min(along(at as i64)), far.1.max(along(at as i64)));
    }
    for m in &map.0 {
        far = (far.0.min(m.1), far.1.max(m.1));
    }
    let far = match (quiet, plain) {
        (true, _) => (0, 0),
        (_, true) => reach,
        _ => (far.0.max(reach.0), far.1.min(reach.1)),
    };
    let settle = |at: u64| u64::try_from(along(at as i64) - far.0).unwrap_or(0);
    let line = |line: &[GainPoint]| -> Arc<[GainPoint]> {
        let mut line = line.to_vec();
        line.iter_mut().for_each(|p| p.frame = settle(p.frame));
        // Of several that meet the last one counts on.
        line.dedup_by(|next, last| {
            let meet = next.frame <= last.frame;
            if meet {
                *last = GainPoint {
                    frame: last.frame,
                    ..*next
                };
            }
            meet
        });
        line.into()
    };
    let made = Map(map.0.iter().map(|m| (m.0, m.1 - far.0)).collect());
    let length = (!plain && !quiet).then_some((far.1 - far.0) as u64);
    let (first, last) = ((begin - far.0) as u64, (end - far.0) as u64);
    let mut marks = Vec::new();
    for m in &made.0 {
        marks.push(WarpMark {
            source: u64::try_from(m.0)?,
            at: u64::try_from(m.1)?,
        });
    }
    // Ends alone say nothing where nothing is stretched.
    if plain && marks.iter().all(|m| m.at == first || m.at == last) {
        marks.clear();
    }
    let turn = |side: &&Clip| {
        let mut new = (*side).clone();
        let mut warp = side.props.warp.as_deref().cloned().unwrap_or(Warp {
            how,
            media: side.media.clone(),
            sha256: side.sha256.clone(),
            right: side.right.clone(),
            marks: vec![],
            handles: vec![],
            cents,
            formants,
            live: None,
            cuts: vec![],
        });
        if apply || matches!(edit, Some(WarpEdit::Clear)) {
            warp.handles.clear();
        } else {
            for handle in &mut warp.handles {
                handle.at = settle(handle.at);
            }
        }
        warp.formants = formants;
        (warp.how, warp.marks, warp.cents) = (how, marks.clone(), cents);
        (new.start, new.offset, new.frames) = (start, first, last - first);
        new.fades = side.fades.map(|f| {
            let [from, high, low, to] = ramps(&f).map(settle);
            let ramp = |was: u64, now: u64| if was == 0 { 0 } else { now.max(1) };
            let to = to.min(length.unwrap_or(u64::MAX)).max(from + 1);
            Fades {
                first: from,
                end: to,
                fade_in: ramp(f.fade_in, high - from).min(to - from),
                fade_out: ramp(f.fade_out, to - low.min(to)).min(to - from),
                ..f
            }
        });
        // One that is heard stays inside, and another one outside.
        new.props.sync = side.props.sync.and_then(|at| match side.sync_point() {
            Some(_) => Some(settle(at).clamp(first, last - 1)),
            None if at < side.offset => Some(settle(at).min(first.checked_sub(1)?)),
            None => Some(settle(at).max(last)),
        });
        new.props.events = side.props.events.iter().copied().map(settle).collect();
        new.props.line = line(&side.props.line);
        if let Some(stored) = &mut new.props.bypassed {
            stored.line = line(&stored.line);
        }
        if plain {
            (new.media, new.sha256) = (warp.media.clone(), warp.sha256.clone());
            new.right.clone_from(&warp.right);
            warp.live = None;
            warp.cuts.clear();
        }
        new.props.warp = (!marks.is_empty()).then(|| Box::new(warp));
        new
    };
    let clips: Vec<_> = sides.iter().map(turn).collect();
    for warp in clips.iter().filter_map(|c| c.props.warp.as_ref()) {
        Map::of(warp.handles()).check()?;
    }
    Ok(Plan {
        clips,
        map: made,
        length,
    })
}

impl Session {
    /// Turns Elastic Audio on for these tracks, changes how it sounds, or turns it
    /// off. Then what is stretched stays as it is heard now, and can no longer be
    /// changed. Clips keep their files, which `warp_clips` makes anew.
    pub fn set_elastic(&mut self, tracks: &BTreeSet<usize>, how: Option<Elastic>) -> Result<()> {
        self.staged(|doc| {
            for t in doc.linked(tracks.iter().copied()) {
                let track = &mut doc.tracks[t];
                if track.midi.is_some() || track.routing.auxiliary {
                    return Err("only audio tracks can be Elastic Audio tracks".into());
                }
                track.thawed()?;
                track.props.elastic = how;
                if how.is_none() {
                    if track.clips.iter().any(|c| c.live().is_some()) {
                        return Err("choose Rendered Processing for this track first".into());
                    }
                    track.props.real_time = false;
                    track.clips.iter_mut().for_each(|c| c.props.warp = None);
                }
            }
            Ok(())
        })
    }
    /// Has what these tracks stretch from now on made while it plays, or written into
    /// files as it is. `elastic_clips` tells what was stretched until now.
    pub fn stretch_live(&mut self, tracks: &BTreeSet<usize>, on: bool) -> Result<()> {
        self.staged(|doc| {
            for t in doc.linked(tracks.iter().copied()) {
                let track = &mut doc.tracks[t];
                if track.props.elastic.is_none() {
                    return Err("choose a kind of Elastic Audio for this track first".into());
                }
                track.thawed()?;
                track.props.real_time = on;
            }
            Ok(())
        })
    }
    /// The clips of a track that have warp markers or another pitch.
    pub fn elastic_clips(&self, track: usize) -> Vec<(usize, usize)> {
        let clips = self.tracks.get(track).into_iter().flat_map(|t| &t.clips);
        let clips = clips.enumerate().filter(|(_, c)| c.props.warp.is_some());
        clips.map(|(c, _)| (track, c)).collect()
    }
    /// The clip and those that go with it on the other sides of its track.
    pub(super) fn sides_of(&self, (t, c): (usize, usize)) -> Result<Vec<(usize, usize)>> {
        let own = self.tracks.get(t).and_then(|t| t.clips.get(c));
        let own = own.ok_or("choose an audio clip")?;
        let place = |c: &Clip| (c.start, c.frames, c.offset, c.props.layer);
        let marks = |c: &Clip| {
            c.props
                .warp
                .as_ref()
                .map(|w| (w.marks.clone(), w.handles.clone(), w.cents, w.formants))
        };
        let mut all = vec![(t, c)];
        for other in self.paired([t]).into_iter().filter(|o| *o != t) {
            let mut clips = self.tracks[other].clips.iter();
            let same = |c: &Clip| place(c) == place(own) && marks(c) == marks(own);
            let n = clips.position(same);
            all.push((other, n.ok_or("both sides of the clip have to be alike")?));
        }
        Ok(all)
    }
    /// Changes the warp markers of clips. New files go beside the recordings. This
    /// goes through all of the audio, so it is nothing for a window, but where a track
    /// stretches in real time. Then nothing is written.
    pub fn warp_clips(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        edits: &[((usize, usize), WarpEdit)],
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let edits = edits.iter().map(|(own, e)| (*own, Change::Edit(*e)));
        self.warp_all(project, pool, &edits.collect::<Vec<_>>(), (reserved, watch))
    }
    /// Makes the audio that these tracks have in a range last that many frames from its start
    /// on. All clips keep their places within it, and who covers whom. What lay where it is
    /// longer now gives way. Other tracks stay as they are.
    pub fn fit_range(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        (tracks, range, frames): (&BTreeSet<usize>, std::ops::Range<u64>, u64),
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let length = range.end.saturating_sub(range.start);
        if length == 0 || frames == 0 {
            return Err("select a range first".into());
        }
        let last = range.start.checked_add(frames);
        let last = last.ok_or("the selection would leave the session")?;
        let mut files = vec![];
        self.staged(|doc| {
            let mut tracks = doc.linked(tracks.iter().copied());
            tracks.retain(|&t| {
                let track = &doc.tracks[t];
                track.kind() == Kind::Audio && track.clips.iter().any(|c| c.overlaps(&range))
            });
            if tracks.is_empty() {
                return Err("select audio clips first".into());
            }
            if tracks.iter().any(|&t| doc.elastic(t).0.is_some()) {
                return Err("tracks with Elastic Audio are warped instead".into());
            }
            // Both sides of a pair have the same clips, or nothing is moved.
            doc.lanes(&tracks)?;
            doc.separate_range(&tracks, range.clone())?;
            if last > range.end {
                doc.clear_range(&tracks, range.end..last, false)?;
            }
            let to = |at: u64| {
                let by = u128::from(at - range.start) * u128::from(frames);
                let by = (by + u128::from(length) / 2) / u128::from(length);
                range.start + by as u64
            };
            let (mut layers, mut edits) = (vec![], vec![]);
            for &t in &tracks {
                let upper = doc.linked([t]).first() == Some(&t);
                for (c, clip) in doc.tracks[t].clips.iter_mut().enumerate() {
                    let end = clip.start + clip.frames;
                    if clip.start < range.start || end > range.end {
                        continue;
                    }
                    if !clip.props.groups.is_empty() {
                        return Err("ungroup the clips first".into());
                    }
                    if to(clip.start) != clip.start {
                        clip.movable()?;
                    }
                    clip.start = to(clip.start);
                    layers.push(((t, c), clip.props.layer));
                    if upper {
                        edits.push(((t, c), WarpEdit::Stretch(false, to(end))));
                    }
                }
            }
            files = doc.warp_clips(project, pool, &edits, reserved, watch)?;
            for ((t, c), layer) in layers {
                doc.tracks[t].clips[c].props.layer = layer;
            }
            Ok(())
        })?;
        Ok(files)
    }
    /// The same for several warp markers of each clip at once.
    pub fn move_warps(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        moves: &WarpMoves,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let edits = moves.iter().map(|(own, all)| (*own, Change::Moves(all)));
        self.warp_all(project, pool, &edits.collect::<Vec<_>>(), (reserved, watch))
    }
    /// Has these clips written into files, or made while they play, as their tracks have it
    /// by now. They sound as they did.
    pub fn process_clips(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        clips: &[(usize, usize)],
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Vec<NewFile>> {
        let edits = clips.iter().map(|own| (*own, Change::Keep));
        let edits = edits.collect::<Vec<_>>();
        self.stay_at_home(|doc| doc.warp_all(project, pool, &edits, (reserved, watch)))
    }
    /// Lets a clip go along with the tempo. It is stretched while it plays, whatever its
    /// track has.
    pub(super) fn bend_clip(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        own: (usize, usize),
        bend: Bend,
    ) -> Result<()> {
        let (reserved, watch) = (Reserved::default(), Watch::default());
        let edit = Change::Bend(bend);
        self.warp_one(project, pool, own, edit, (&reserved, &watch), &mut vec![])
    }
    fn warp_all(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        edits: &[((usize, usize), Change)],
        (reserved, watch): (&Reserved, &Watch),
    ) -> Result<Vec<NewFile>> {
        let mut files = Vec::new();
        let done = self.staged(|doc| {
            for (n, (own, edit)) in edits.iter().enumerate() {
                watch.reach(n as f32 / edits.len() as f32)?;
                doc.warp_one(project, pool, *own, *edit, (reserved, watch), &mut files)?;
            }
            Ok(())
        });
        match done {
            Ok(()) => Ok(files),
            Err(e) => Err(render::discard(&files, e)),
        }
    }
    fn warp_one(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        own: (usize, usize),
        edit: Change,
        (reserved, watch): (&Reserved, &Watch),
        files: &mut Vec<NewFile>,
    ) -> Result<()> {
        let rate = self.sample_rate;
        let root = parent(project).canonicalize()?;
        let bends = matches!(edit, Change::Bend(_));
        let places = match self.sides_of(own) {
            // The tempo takes along what no hand could, and files follow that.
            Err(_) if bends || matches!(edit, Change::Keep) => vec![own],
            places => places?,
        };
        for (t, _) in &places {
            self.tracks[*t].thawed()?;
        }
        if let Change::Edit(WarpEdit::Event(at, on)) = edit {
            for (t, c) in places {
                let clip = &mut self.tracks[t].clips[c];
                clip.editable()?;
                if !clip.props.groups.is_empty() || clip.holds_notes() {
                    return Err("choose an ungrouped audio clip".into());
                }
                let rel = at
                    .checked_sub(clip.start)
                    .filter(|v| *v < clip.frames)
                    .ok_or("choose a point on the clip")?;
                let pos = clip
                    .offset
                    .checked_add(rel)
                    .ok_or("event beyond the recording")?;
                if on {
                    clip.props.events.insert(pos);
                } else {
                    clip.props.events.remove(&pos);
                }
            }
            return Ok(());
        }
        let only = match edit {
            Change::Edit(WarpEdit::Relocate(from, to)) => Some((Some(from), to)),
            Change::Edit(WarpEdit::Add(to))
                if self.tracks[own.0].clips[own.1]
                    .props
                    .warp
                    .as_ref()
                    .is_some_and(|w| !w.handles.is_empty()) =>
            {
                Some((None, to))
            }
            _ => None,
        };
        if let Some((from, to)) = only {
            for (t, c) in places {
                let clip = &mut self.tracks[t].clips[c];
                clip.editable()?;
                if !clip.props.groups.is_empty() {
                    return Err("ungroup the clip first".into());
                }
                let file = |at: u64| {
                    let rel = at
                        .checked_sub(clip.start)
                        .filter(|n| *n > 0 && *n < clip.frames)
                        .ok_or("choose a place inside the clip")?;
                    clip.offset.checked_add(rel).ok_or("marker beyond the file")
                };
                let from = from.map(file).transpose()?;
                let to = file(to)?;
                clip.props
                    .warp
                    .as_mut()
                    .ok_or("no warp marker there")?
                    .relocate(from, to)?;
            }
            return Ok(());
        }
        let sides = places.iter().map(|(t, c)| &self.tracks[*t].clips[*c]);
        let sides = sides.collect::<Vec<_>>();
        let (kind, stays_live) = self.elastic(own.0);
        let real_time = stays_live || bends;
        let keeps = match (edit, &self.tracks[own.0].clips[own.1].props.warp) {
            (Change::Keep, Some(warp)) if (warp.live.is_some()) != real_time => Some(warp),
            (Change::Keep, _) => return Ok(()),
            _ => None,
        };
        let how = match (edit, keeps) {
            (_, Some(warp)) => warp.how,
            (Change::Edit(WarpEdit::How(how)), _) => how,
            _ => kind.unwrap_or_default(),
        };
        // The recordings of all sides, each once, which are stretched as one.
        let mut heard = Vec::<Heard>::new();
        for (n, clip) in sides.iter().enumerate() {
            let two = clip.props.warp.as_ref().is_some_and(|w| w.right.is_some());
            if two && clip.right.is_none() {
                return Err("this clip has one side and was stretched from two".into());
            }
            let from = match &clip.props.warp {
                Some(warp) => warp.files().map(owned).collect::<Vec<_>>(),
                None => clip.files().map(owned).collect(),
            };
            for (side, (media, sha256)) in from.into_iter().enumerate() {
                let path = root.join(&media).canonicalize()?;
                if let Some(known) = heard.iter_mut().find(|h| h.path == path) {
                    known.used.push((n, side));
                    match (&known.sha256, sha256) {
                        (Some(own), Some(other)) if *own != other => {
                            let shown = path.display();
                            return Err(format!("conflicting identities for {shown}").into());
                        }
                        (None, Some(given)) => {
                            known.audio = pool.open(path, rate, Some(&given), true)?;
                            known.sha256 = Some(given);
                        }
                        _ => {}
                    }
                    continue;
                }
                let audio = pool.open(path.clone(), rate, sha256.as_deref(), true)?;
                heard.push(Heard {
                    used: vec![(n, side)],
                    wide: pool.is_wide(path.clone(), rate)?,
                    path,
                    media,
                    sha256,
                    audio,
                });
            }
        }
        // Those that are only cut with them, which may have gone to other tracks.
        let known = keeps.or(sides[0].props.warp.as_ref().filter(|_| bends));
        let cuts = known.map_or(&[][..], |w| &w.cuts);
        for Side { media, sha256 } in cuts {
            let path = root.join(media).canonicalize()?;
            if heard.iter().all(|h| h.path != path) {
                heard.push(Heard {
                    used: vec![],
                    wide: false,
                    audio: pool.open(path.clone(), rate, sha256.as_deref(), true)?,
                    path,
                    media: media.clone(),
                    sha256: sha256.clone(),
                });
            }
        }
        heard.sort_by_key(|h| cuts.iter().position(|c| c.media == h.media));
        let marks = sides[0].props.warp.as_ref().map_or(&[][..], |w| &w.marks);
        let mut sounds = Vec::new();
        for h in heard.iter().filter(|_| bends && how != Elastic::Varispeed) {
            sounds.push(pool.begins(&h.audio, rate, &Default::default())?);
        }
        let mut sounds = match &sounds[..] {
            // Only where the clip can reach.
            [] => vec![],
            all => {
                let (map, more) = (Map::of(marks), i64::from(rate) * 600);
                let ends = [sides[0].offset, sides[0].offset + sides[0].frames];
                let [from, to] = ends.map(|at| map.source(at as f64) as i64);
                let near = |x: &&u64| (from - more..=to + more).contains(&(**x as i64));
                let first = |own: &[u64]| own.partition_point(|x| (*x as i64) < from - more);
                let own = all
                    .iter()
                    .flat_map(|own| own[first(own)..].iter().take_while(near));
                own.copied().collect()
            }
        };
        sounds.sort_unstable();
        transients::apart(&mut sounds, rate, |at| *at);
        // One that has its marker goes with it.
        sounds.retain(|at| {
            let n = marks.partition_point(|m| m.source < *at);
            let mut beside = marks[n.saturating_sub(1)..].iter().take(2);
            beside.all(|m| m.source.abs_diff(*at) > u64::from(rate) / 50)
        });
        let edit = match edit {
            Change::Bend(bend) => Change::Bend(Bend {
                sounds: &sounds,
                ..bend
            }),
            edit => edit,
        };
        let least = heard.iter().map(|h| h.audio.len() as u64).min();
        let Plan {
            mut clips,
            map,
            length,
        } = match keeps {
            None => {
                // Where no file is written, there is room for longer trims.
                let more = if bends && stays_live { 600 } else { 5 };
                plan(
                    &sides,
                    edit,
                    how,
                    least.unwrap_or(0),
                    u64::from(rate) * more,
                )?
            }
            Some(warp) => {
                let clip = sides[0];
                if warp.live.is_none() && warp.media == clip.media {
                    return Ok(());
                }
                let file = root.join(&clip.media).canonicalize()?;
                let length = match &warp.live {
                    Some(live) => live.frames,
                    None => pool.open(file, rate, clip.sha256.as_deref(), true)?.len() as u64,
                };
                Plan {
                    clips: sides.iter().map(|c| (*c).clone()).collect(),
                    map: Map::of(&warp.marks),
                    length: Some(length),
                }
            }
        };
        if let Some(frames) = length.filter(|_| real_time) {
            for clip in &mut clips {
                let warp = clip.props.warp.as_mut().ok_or("missing warp markers")?;
                warp.live = Some(Live { frames });
                warp.cuts = shared(&heard);
                clip.media.clone_from(&warp.media);
                clip.sha256.clone_from(&warp.sha256);
                clip.right.clone_from(&warp.right);
            }
        } else if let Some(length) = length {
            for h in heard.iter_mut().filter(|h| h.sha256.is_none()) {
                // From now on only this says which recording it was.
                let found = file_sha256(&h.path)?;
                h.audio = pool.open(h.path.clone(), rate, Some(&found), true)?;
                h.sha256 = Some(found);
            }
            let audio = heard.iter().map(|h| h.audio.clone()).collect();
            let long = usize::try_from(length)?;
            let how = (
                how,
                clips.first().map_or(0, Clip::cents),
                clips.first().and_then(Clip::formants),
            );
            let sounds = Sounds::new(audio, &map, long, how, rate, &mut Default::default());
            let made = sounds.whole(watch)?;
            for (h, audio) in heard.iter().zip(made).filter(|(h, _)| !h.used.is_empty()) {
                let stem = clips[h.used[0].0].stem_of(&h.path);
                let file = write(h, &stem, &audio, rate, (reserved, watch))?;
                let media = portable_path(&file.canonicalize()?, &root);
                let sha256 = file_sha256(&file);
                files.push(file);
                let sha256 = Some(sha256?);
                for (n, side) in &h.used {
                    let (clip, media, sha256) = (&mut clips[*n], media.clone(), sha256.clone());
                    let warp = clip.props.warp.as_mut().ok_or("missing warp markers")?;
                    warp.live = None;
                    warp.cuts = shared(&heard);
                    match (side, &mut warp.right) {
                        (0, _) => {
                            warp.sha256.clone_from(&h.sha256);
                            (clip.media, clip.sha256) = (media, sha256);
                        }
                        (_, Some(right)) => {
                            right.sha256.clone_from(&h.sha256);
                            clip.right = Some(Side { media, sha256 });
                        }
                        _ => return Err("the sides of the clip do not fit".into()),
                    }
                    if warp.right.is_none() {
                        clip.right = None;
                    }
                }
            }
        }
        for ((t, c), clip) in places.into_iter().zip(clips) {
            self.tracks[t].clips[c] = clip;
        }
        Ok(())
    }
}
/// A recording that is stretched, and which side of which clip plays it.
struct Heard {
    used: Vec<(usize, usize)>,
    wide: bool,
    path: PathBuf,
    media: PathBuf,
    sha256: Option<String>,
    audio: disk::Media,
}
/// Those that share their cuts, if it is more than one.
fn shared(heard: &[Heard]) -> Vec<Side> {
    let cuts = heard.iter().filter(|_| heard.len() > 1);
    let cuts = cuts.map(|h| Side {
        media: h.media.clone(),
        sha256: h.sha256.clone(),
    });
    cuts.collect()
}
/// The new file, beside the recording.
fn write(
    from: &Heard,
    stem: &str,
    audio: &[Frame],
    rate: u32,
    (reserved, watch): (&Reserved, &Watch),
) -> Result<NewFile> {
    let folder = parent(&from.path);
    let temp = tempfile::NamedTempFile::new_in(folder)?;
    let channels = if from.wide { 2 } else { 1 };
    let out = BufWriter::new(temp.as_file());
    let mut out = hound::WavWriter::new(out, render::float(channels, rate))?;
    for x in audio.iter().flat_map(|f| &f[..usize::from(channels)]) {
        out.write_sample(*x)?;
    }
    out.finalize()?;
    temp.as_file().sync_all()?;
    render::keep(temp, folder, &format!("{stem} Elastic"), (reserved, watch))
}
fn owned((media, sha256): (&Path, Option<&str>)) -> (PathBuf, Option<String>) {
    (media.to_owned(), sha256.map(str::to_owned))
}
