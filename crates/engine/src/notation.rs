//! Notes as they are written on staves: which values, rests, ties, accidentals and
//! beams a bar has, and how a session wants its score to look.
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fmt::Write as _};

/// A whole note. Triplets down to 32nd notes and all plain values fit in.
pub const WHOLE: u32 = 192;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clef {
    #[default]
    Grand,
    Treble,
    Bass,
    Alto,
    Tenor,
}
impl Clef {
    pub const ALL: [(Self, &str); 5] = [
        (Self::Grand, "Grand Staff"),
        (Self::Treble, "Treble Clef"),
        (Self::Bass, "Bass Clef"),
        (Self::Alto, "Alto Clef"),
        (Self::Tenor, "Tenor Clef"),
    ];
    /// The step on its lowest line. The upper staff counts for a grand staff.
    pub fn lowest(self) -> i32 {
        match self {
            Self::Grand | Self::Treble => 37,
            Self::Bass => 25,
            Self::Alto => 31,
            Self::Tenor => 29,
        }
    }
}
/// How the notes of a track are shown. They stay as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Look {
    pub clef: Clef,
    /// Semitones that notes are written above where they sound.
    pub transpose: i8,
    /// The shortest value shown, as a part of a whole note.
    pub part: u8,
    pub triplet: bool,
    /// Notes last as long as they do, whatever begins meanwhile.
    pub overlap: bool,
    /// The lowest key on the upper staff.
    pub split: u8,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto_split: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub straighten: bool,
}
impl Default for Look {
    fn default() -> Self {
        Self {
            clef: Clef::Grand,
            transpose: 0,
            part: 16,
            triplet: false,
            overlap: false,
            split: 60,
            auto_split: false,
            straighten: false,
        }
    }
}
impl Look {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    /// Prefer a natural pitch gap near middle C. With no clear separation,
    /// leave the chosen manual split in force.
    pub fn for_keys(mut self, keys: impl Iterator<Item = u8>) -> Self {
        if !self.auto_split || self.clef != Clef::Grand {
            return self;
        }
        let mut present = [false; 128];
        for key in keys.filter(|k| *k < 128) {
            present[usize::from(key)] = true
        }
        let mut previous = None;
        let mut best = (0, 0);
        for high in (0..128u8).filter(|k| present[usize::from(*k)]) {
            if let Some(low) = previous {
                let middle = high - (high - low) / 2;
                let gap = high - low;
                let rank = (gap, 60u8.saturating_sub(middle.abs_diff(60)));
                if (48..=72).contains(&middle) && gap >= 4 && rank > best {
                    best = rank;
                    self.split = middle;
                }
            }
            previous = Some(high);
        }
        self
    }
    /// What places and lengths are rounded to: in groups of triplets, and without them.
    fn grids(&self) -> [u32; 2] {
        let part = match self.part {
            4 | 8 | 16 | 32 => u32::from(self.part),
            64 if !self.triplet => 64,
            _ => 16,
        };
        let plain = WHOLE / part;
        [plain * 2 / 3, plain]
    }
    /// How long a group of three is, if there are any.
    pub fn group(&self) -> Option<u32> {
        self.triplet.then_some(self.grids()[0] * 3)
    }
    /// The grid at this place. Only whole groups have triplets in them.
    fn grid(&self, off: u32, long: u32) -> (u32, u32) {
        let [three, plain] = self.grids();
        let first = self.group().map(|g| (off / g * g, g));
        match first.filter(|(first, g)| first + g <= long) {
            Some((first, _)) => (first, three),
            None => (0, plain),
        }
    }
    /// The nearest place in a bar of this length that can be written.
    pub fn nearest(&self, off: u32, long: u32) -> u32 {
        // Delayed offbeats of swung eighth pairs return to the halfway point.
        let off = if self.straighten
            && !self.triplet
            && self.part >= 8
            && (27..=35).contains(&(off % 48))
        {
            off / 48 * 48 + 24
        } else {
            off
        };
        let (first, grid) = self.grid(off, long);
        (first + (off - first + grid / 2) / grid * grid).min(long)
    }
    /// The next one behind a place.
    pub fn next(&self, off: u32, long: u32) -> u32 {
        (off + self.grid(off, long).1).min(long)
    }
}
/// What is on the pages beside the notes, and the pages themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScoreSetup {
    pub title: String,
    pub composer: String,
    /// The pages are A4, and otherwise Letter, unless they are `long`.
    pub a4: bool,
    pub landscape: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long: Option<Long>,
    #[serde(skip_serializing_if = "Spacing::is_plain")]
    pub spacing: Spacing,
}
/// Pages that are longer than the usual ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Long {
    Legal,
    Tabloid,
}
/// How large the staves are and how far all is apart, in hundredths of a point.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Spacing {
    /// From the lowest line of a staff to the highest.
    pub staff: u32,
    pub staves: u32,
    pub systems: u32,
    /// From the title and the composer to the first staff.
    pub title: u32,
    /// Top, bottom, left and right.
    pub margins: [u32; 4],
    /// They are entered in millimeters, and otherwise in inches.
    pub millimeters: bool,
}
impl Default for Spacing {
    fn default() -> Self {
        Self {
            staff: 2_400,
            staves: 4_200,
            systems: 6_600,
            title: 4_600,
            margins: [4_000; 4],
            millimeters: false,
        }
    }
}
impl Spacing {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}
impl ScoreSetup {
    /// The name of the pages, and how wide and high they are in points.
    pub fn page(&self) -> (&'static str, [f32; 2]) {
        let (name, [wide, high]) = match (self.long, self.a4) {
            (Some(Long::Legal), _) => ("Legal", [612., 1008.]),
            (Some(Long::Tabloid), _) => ("Tabloid", [792., 1224.]),
            (None, true) => ("A4", [595., 842.]),
            (None, false) => ("Letter", [612., 792.]),
        };
        let size = if self.landscape {
            [high, wide]
        } else {
            [wide, high]
        };
        (name, size)
    }
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

const NATURAL: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
/// The steps in the order in which sharps come. Flats come from the end.
pub const SHARPS: [usize; 7] = [3, 0, 4, 1, 5, 2, 6];
/// By how much a key signature changes each step from C on.
pub fn signature(sharps: i32) -> [i32; 7] {
    let mut out = [0; 7];
    let count = sharps.unsigned_abs().min(7) as usize;
    for n in 0..count {
        match sharps > 0 {
            true => out[SHARPS[n]] = 1,
            false => out[SHARPS[6 - n]] = -1,
        }
    }
    out
}
/// The signature for a part that is written so many semitones higher.
pub fn transposed(sharps: i32, by: i8) -> i32 {
    match (sharps + 7 * i32::from(by)).rem_euclid(12) {
        _ if by == 0 => sharps.clamp(-7, 7),
        n if n > 6 => n - 12,
        n => n,
    }
}
/// The step of a key, counted from the C of key 0, and by how much it is altered.
pub fn spell(key: i32, sharps: i32) -> (i32, i32) {
    let own = signature(sharps);
    let find = |alter: &dyn Fn(usize) -> i32| {
        (0..7).find_map(|n| {
            let away = key - NATURAL[n] - alter(n);
            (away.rem_euclid(12) == 0).then(|| (away.div_euclid(12) * 7 + n as i32, alter(n)))
        })
    };
    let near = if sharps < 0 { -1 } else { 1 };
    let found = find(&|n| own[n]).or_else(|| find(&|_| 0));
    let found = found.or_else(|| find(&|_| near));
    found.unwrap_or((key / 12 * 7, 0))
}
/// The key of a step as the signature has it.
pub fn sounded(step: i32, sharps: i32) -> i32 {
    let n = step.rem_euclid(7) as usize;
    step.div_euclid(7) * 12 + NATURAL[n] + signature(sharps)[n]
}

/// A note, from one place to another, and what it is to whoever asks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    pub start: i64,
    pub end: i64,
    pub key: u8,
    pub id: usize,
}
/// Sounds in their order. They end with the next chord unless they may overlap.
pub fn settle(sounds: &mut [Sound], overlap: bool) {
    sounds.sort_by_key(|s| (s.start, s.key));
    if overlap {
        return;
    }
    let mut next = i64::MAX;
    let mut last = sounds.len();
    while last > 0 {
        let start = sounds[last - 1].start;
        let first = sounds[..last].partition_point(|s| s.start < start);
        let chord = &mut sounds[first..last];
        chord.iter_mut().for_each(|s| s.end = s.end.min(next));
        (next, last) = (start, first);
    }
}
/// Sounds by their beginning, and the last end among those around each.
#[derive(Default)]
pub struct Spans {
    all: Vec<Sound>,
    most: Vec<i64>,
}
impl Spans {
    fn new(all: Vec<Sound>) -> Self {
        fn fill(all: &[Sound], most: &mut [i64]) -> i64 {
            let middle = all.len() / 2;
            let Some(own) = all.get(middle) else {
                return i64::MIN;
            };
            let (left, right) = most.split_at_mut(middle);
            let ends = fill(&all[..middle], left).max(fill(&all[middle + 1..], &mut right[1..]));
            right[0] = ends.max(own.end);
            right[0]
        }
        let mut most = vec![0; all.len()];
        fill(&all, &mut most);
        Self { all, most }
    }
    pub fn all(&self) -> &[Sound] {
        &self.all
    }
    /// All that sound in this part, counted from its beginning.
    pub fn within(&self, from: i64, to: i64) -> Vec<Sound> {
        fn find(all: &[Sound], most: &[i64], (from, to): (i64, i64), out: &mut Vec<Sound>) {
            let middle = all.len() / 2;
            if most.get(middle).is_none_or(|m| *m <= from) {
                return;
            }
            find(&all[..middle], &most[..middle], (from, to), out);
            let own = all[middle];
            if own.start < to {
                if own.end > from {
                    out.push(Sound {
                        start: own.start - from,
                        end: own.end - from,
                        ..own
                    });
                }
                find(&all[middle + 1..], &most[middle + 1..], (from, to), out);
            }
        }
        let mut out = Vec::new();
        find(&self.all, &self.most, (from, to), &mut out);
        out
    }
}
/// Two voices for sounds that were settled: a key that is struck again while it sounds
/// goes to the second one, and so do those of a chord that are not as long as its highest
/// key. Those that are the same in all are one there, and `twins`
/// tells the others of each.
pub fn voices(sounds: Vec<Sound>, twins: &mut HashMap<usize, Vec<usize>>) -> [Spans; 2] {
    let mut out = [Vec::<Sound>::new(), Vec::new()];
    let mut last = [[None::<usize>; 256]; 2];
    // The beginning of a chord, and the end of its highest key.
    let mut chord = (i64::MIN, 0);
    for n in 0..sounds.len() {
        let s = sounds[n];
        if s.start != chord.0 {
            let own = sounds[n..].iter().take_while(|o| o.start == s.start);
            chord = (s.start, own.last().map_or(s.end, |o| o.end));
        }
        let own = usize::from(s.end != chord.1);
        let key = usize::from(s.key);
        let held = |v: usize, out: &[Vec<Sound>; 2]| last[v][key].map(|n| out[v][n]);
        let same = (0..2).filter_map(|v| held(v, &out));
        let same = same
            .into_iter()
            .find(|h| (h.start, h.end) == (s.start, s.end));
        let free = [own, 1 - own]
            .into_iter()
            .find(|v| held(*v, &out).is_none_or(|h| h.end <= s.start));
        // A third one ends the first, unless both begin together.
        let first = held(0, &out).filter(|h| free.is_none() && h.start == s.start);
        if let Some(own) = same.or(first) {
            twins.entry(own.id).or_default().push(s.id);
            continue;
        }
        let voice = free.unwrap_or(0);
        if let (None, Some(n)) = (free, last[0][key]) {
            out[0][n].end = s.start;
        }
        last[voice][key] = Some(out[voice].len());
        out[voice].push(s);
    }
    out.map(Spans::new)
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub step: i32,
    /// A sharp, a flat or a natural before it.
    pub sign: Option<i32>,
    /// It goes on in the next one.
    pub tie: bool,
    /// It goes on from one before.
    pub tied: bool,
    pub key: u8,
    pub id: usize,
}
/// A chord, or a rest without heads.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub at: u32,
    pub long: u32,
    /// 1 is a whole note, 2 a half and so on.
    pub base: u8,
    pub dotted: bool,
    /// The beginning of its group of triplets.
    pub tuplet: Option<u32>,
    pub heads: Vec<Head>,
    /// All with one number share a beam.
    pub beam: Option<usize>,
}
/// The length of a bar and of its beats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Time {
    pub long: u32,
    pub beat: u32,
}
impl Time {
    /// `long` is another one where a bar is cut short. It is taken as whole 64th notes.
    pub fn new(beats: u8, unit: u32, long: u32) -> Self {
        let long = (long.saturating_add(1) / 3 * 3).max(3);
        let one = WHOLE / unit.clamp(1, 64);
        let three = beats.is_multiple_of(3) && unit >= 8;
        Self {
            long,
            beat: if three { one * 3 } else { one }.max(12),
        }
    }
}
const PLAIN: [(u32, u8, bool); 12] = [
    (192, 1, false),
    (144, 2, true),
    (96, 2, false),
    (72, 4, true),
    (48, 4, false),
    (36, 8, true),
    (24, 8, false),
    (18, 16, true),
    (12, 16, false),
    (9, 32, true),
    (6, 32, false),
    (3, 64, false),
];
/// The values that fill a stretch: length, base, dot and the group of triplets it is in.
/// What begins inside a beat ends with it at the latest. Places are whole 64th notes, or
/// within a `group`.
fn values(
    mut at: u32,
    end: u32,
    beat: u32,
    rest: bool,
    group: Option<u32>,
) -> Vec<(u32, u8, bool, Option<u32>)> {
    let mut out = Vec::new();
    while at < end {
        if let Some(group) = group {
            let first = at / group * group;
            let last = end.min(first + group);
            if !at.is_multiple_of(3) || !last.is_multiple_of(3) {
                // One or two of three, which are the next longer value.
                let long = last - at;
                let two = long > group / 3;
                let whole = if two { long / 2 } else { long } * 3 / 2;
                let base = (WHOLE / whole.max(3)) as u8;
                out.push((long, if two { base / 2 } else { base }, false, Some(first)));
                at = last;
                continue;
            }
        }
        // Up to the group that the end is in.
        let inside = group.filter(|_| !end.is_multiple_of(3));
        let left = inside.map_or(end, |g| end / g * g) - at;
        let off = at % beat;
        let room = if off == 0 { left } else { left.min(beat - off) };
        let fits = |&&(long, _, dot): &&(u32, u8, bool)| {
            if long > room {
                return false;
            }
            let plain = if dot { long * 2 / 3 * 2 } else { long };
            match long.cmp(&beat) {
                std::cmp::Ordering::Equal => true,
                std::cmp::Ordering::Less if rest => !dot && at.is_multiple_of(long),
                std::cmp::Ordering::Less => true,
                _ if beat.is_multiple_of(9) => long.is_multiple_of(beat) && at.is_multiple_of(long),
                _ if rest => !dot && at.is_multiple_of(plain),
                _ => at.is_multiple_of(plain),
            }
        };
        let near = room.min(beat);
        let own = PLAIN.iter().find(fits);
        let own = own.or_else(|| PLAIN.iter().find(|v| v.0 <= near));
        let (long, base, dot) = own.copied().unwrap_or((room, 64, false));
        out.push((long, base, dot, None));
        at += long;
    }
    out
}
/// One bar of one staff. Places count from its beginning, and sounds may come from
/// before it and go on after it. `group` is the length of a group of triplets.
pub fn engrave(
    sounds: &[Sound],
    time: Time,
    group: Option<u32>,
    sharps: i32,
    transpose: i8,
) -> Vec<Piece> {
    let long = i64::from(time.long);
    let mut edges = vec![0, long];
    for s in sounds {
        edges.extend([s.start, s.end].map(|x| x.clamp(0, long)));
    }
    edges.sort_unstable();
    edges.dedup();
    let mut out = Vec::new();
    for pair in edges.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let active = sounds.iter().filter(|s| s.start <= from && s.end >= to);
        let active = active.collect::<Vec<_>>();
        if active.is_empty() && (from, to) == (0, long) {
            out.push(Piece {
                at: 0,
                long: time.long,
                base: 1,
                dotted: false,
                tuplet: None,
                heads: vec![],
                beam: None,
            });
            break;
        }
        let mut at = from as u32;
        let all = values(at, to as u32, time.beat, active.is_empty(), group);
        let count = all.len();
        for (n, (long, base, dotted, tuplet)) in all.into_iter().enumerate() {
            let heads = active.iter().map(|s| {
                let tied = n > 0 || s.start < from;
                Head {
                    step: spell(i32::from(s.key) + i32::from(transpose), sharps).0,
                    sign: None,
                    tie: n + 1 < count || s.end > to,
                    tied,
                    key: s.key,
                    id: s.id,
                }
            });
            let mut heads = heads.collect::<Vec<_>>();
            heads.sort_by_key(|h| h.step);
            out.push(Piece {
                at,
                long,
                base,
                dotted,
                tuplet,
                heads,
                beam: None,
            });
            at += long;
        }
    }
    let short = |p: &Piece| p.base >= 8 && !p.heads.is_empty();
    let mut first = 0;
    while first < out.len() {
        let beat = out[first].at / time.beat;
        let same = out[first..].iter();
        let count = same
            .take_while(|p| short(p) && p.at / time.beat == beat)
            .count();
        if count > 1 {
            let own = &mut out[first..first + count];
            own.iter_mut().for_each(|p| p.beam = Some(first));
        }
        first += count.max(1);
    }
    signs(std::slice::from_mut(&mut out), sharps, transpose);
    out
}
/// The signs of a bar, for all voices of its staff in the order of time.
pub fn signs(voices: &mut [Vec<Piece>], sharps: i32, transpose: i8) {
    let own = signature(sharps);
    let pieces = voices.iter_mut().flatten();
    let heads = pieces.flat_map(|p| p.heads.iter_mut().map(|h| (p.at, h)));
    let mut heads = heads.filter(|(_, h)| !h.tied).collect::<Vec<_>>();
    heads.sort_by_key(|(at, h)| (*at, h.step, h.key));
    // Where they have brought each step. None if two at once left that open.
    let mut now = HashMap::new();
    for same in heads.chunk_by_mut(|a, b| (a.0, a.1.step) == (b.0, b.1.step)) {
        let step = same[0].1.step;
        let was = now.get(&step).copied();
        let was = was.unwrap_or(Some(own[step.rem_euclid(7) as usize]));
        let alter = |h: &Head| spell(i32::from(h.key) + i32::from(transpose), sharps).1;
        let first = alter(same[0].1);
        let one = same.iter().all(|(_, h)| alter(h) == first);
        for (_, head) in same {
            let alter = alter(head);
            head.sign = (was != Some(alter)).then_some(alter);
        }
        now.insert(step, one.then_some(first));
    }
}

/// A staff for another program.
pub struct Part {
    pub name: String,
    pub clef: Clef,
    pub transpose: i8,
}
/// Meter and signature of a bar.
pub type Measure = (u8, u32, i32);
/// The score as MusicXML, for programs that print and engrave. `engraved` gives the voices
/// of a part in a bar.
pub fn music_xml(
    setup: &ScoreSetup,
    parts: &[Part],
    bars: &[Measure],
    engraved: impl Fn(usize, usize) -> Vec<Vec<Piece>>,
) -> String {
    music_xml_with_chords(setup, parts, bars, engraved, |_| Vec::new())
}
/// Free-form concert-pitch labels over the first part, offset from the
/// beginning of each measure in the same divisions as the notes.
pub fn music_xml_with_chords<'a>(
    setup: &ScoreSetup,
    parts: &[Part],
    bars: &[Measure],
    engraved: impl Fn(usize, usize) -> Vec<Vec<Piece>>,
    chords: impl Fn(usize) -> Vec<(f64, &'a str)>,
) -> String {
    let safe = |text: &str| {
        let text = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        text.replace(|c: char| c.is_control(), " ")
    };
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 3.1 Partwise//EN\" \"http://www.musicxml.org/dtds/partwise.dtd\">\n<score-partwise version=\"3.1\">\n",
    );
    let _ = writeln!(
        out,
        "<work><work-title>{}</work-title></work>\n<identification><creator type=\"composer\">{}</creator></identification>\n<part-list>",
        safe(&setup.title),
        safe(&setup.composer)
    );
    for (n, part) in parts.iter().enumerate() {
        let name = safe(&part.name);
        let _ = writeln!(
            out,
            "<score-part id=\"P{n}\"><part-name>{name}</part-name></score-part>"
        );
    }
    out += "</part-list>\n";
    for (n, part) in parts.iter().enumerate() {
        let _ = writeln!(out, "<part id=\"P{n}\">");
        let mut last = None;
        for (i, bar) in bars.iter().enumerate() {
            let _ = writeln!(out, "<measure number=\"{}\">", i + 1);
            if last != Some(bar) {
                let (sign, line) = match part.clef {
                    Clef::Grand | Clef::Treble => ("G", 2),
                    Clef::Bass => ("F", 4),
                    Clef::Alto => ("C", 3),
                    Clef::Tenor => ("C", 4),
                };
                let fifths = transposed(bar.2, part.transpose);
                let _ = write!(
                    out,
                    "<attributes><divisions>{}</divisions><key><fifths>{fifths}</fifths></key><time><beats>{}</beats><beat-type>{}</beat-type></time><clef><sign>{sign}</sign><line>{line}</line></clef>",
                    WHOLE / 4,
                    bar.0,
                    bar.1,
                );
                if part.transpose != 0 {
                    let down = -i32::from(part.transpose);
                    let _ = write!(out, "<transpose><chromatic>{down}</chromatic></transpose>");
                }
                out += "</attributes>\n";
                last = Some(bar);
            }
            if n == 0 {
                for (offset, label) in chords(i) {
                    let _ = writeln!(
                        out,
                        r#"<direction placement="above"><direction-type><words>{}</words></direction-type><offset>{offset:.8}</offset></direction>"#,
                        safe(label)
                    );
                }
            }
            let sharps = transposed(bar.2, part.transpose);
            for (voice, pieces) in engraved(n, i).iter().enumerate() {
                if voice > 0 {
                    let long = pieces.iter().map(|p| p.long).sum::<u32>();
                    let _ = writeln!(out, "<backup><duration>{long}</duration></backup>");
                }
                let voice = format!("<voice>{}</voice>", voice + 1);
                for (at, piece) in pieces.iter().enumerate() {
                    let name = match piece.base {
                        1 => "whole",
                        2 => "half",
                        4 => "quarter",
                        8 => "eighth",
                        16 => "16th",
                        32 => "32nd",
                        _ => "64th",
                    };
                    let mut tail = format!("{voice}<type>{name}</type>");
                    if piece.dotted {
                        tail += "<dot/>";
                    }
                    if piece.tuplet.is_some() {
                        tail += "<time-modification><actual-notes>3</actual-notes><normal-notes>2</normal-notes></time-modification>";
                    }
                    let long = piece.long;
                    let beside = |n: Option<usize>| {
                        let own = n.and_then(|n| pieces.get(n)).map(|p| p.tuplet);
                        own == Some(piece.tuplet)
                    };
                    let mut group = String::new();
                    for (edge, on) in [
                        ("start", !beside(at.checked_sub(1))),
                        ("stop", !beside(Some(at + 1))),
                    ] {
                        if piece.tuplet.is_some() && on {
                            let _ = write!(group, "<tuplet type=\"{edge}\"/>");
                        }
                    }
                    if piece.heads.is_empty() {
                        let whole = piece.at == 0 && pieces.len() == 1;
                        let rest = match whole {
                            true => "<rest measure=\"yes\"/>",
                            false => "<rest/>",
                        };
                        let tail = if whole { &voice } else { &tail };
                        let _ = writeln!(
                            out,
                            "<note>{rest}<duration>{long}</duration>{tail}<notations>{group}</notations></note>"
                        );
                    }
                    for (n, head) in piece.heads.iter().enumerate() {
                        let group = if n == 0 { group.as_str() } else { "" };
                        let written = i32::from(head.key) + i32::from(part.transpose);
                        let (step, alter) = spell(written, sharps);
                        let letter =
                            ["C", "D", "E", "F", "G", "A", "B"][step.rem_euclid(7) as usize];
                        let chord = if n > 0 { "<chord/>" } else { "" };
                        let ties = [(head.tied, "stop"), (head.tie, "start")];
                        let ties = ties.into_iter().filter(|t| t.0).map(|t| t.1);
                        let tie = ties
                            .clone()
                            .map(|t| format!("<tie type=\"{t}\"/>"))
                            .collect::<String>();
                        let tied = ties
                            .map(|t| format!("<tied type=\"{t}\"/>"))
                            .collect::<String>();
                        let _ = writeln!(
                            out,
                            "<note>{chord}<pitch><step>{letter}</step><alter>{alter}</alter><octave>{}</octave></pitch><duration>{long}</duration>{tie}{tail}<notations>{tied}{group}</notations></note>",
                            step.div_euclid(7) - 1
                        );
                    }
                }
            }
            out += "</measure>\n";
        }
        out += "</part>\n";
    }
    out + "</score-partwise>\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bar of notes gets its values, rests, ties, accidentals and beams, and the next
    /// one goes on with what was tied.
    #[test]
    fn notation_options_are_optional_and_preserve_manual_choices() {
        let plain: Look = serde_json::from_str(r#"{"split":55}"#).unwrap();
        assert_eq!(plain.nearest(32, 192), 36);
        let own = Look {
            straighten: true,
            auto_split: true,
            ..plain
        };
        for start in [0, 48, 96, 144] {
            assert_eq!(own.nearest(start + 32, 192), start + 24);
            assert_eq!(own.nearest(start + 36, 192), start + 36);
        }
        assert_eq!(own.for_keys([42, 48, 72, 75].into_iter()).split, 60);
        assert_eq!(own.for_keys([60, 61, 62].into_iter()).split, 55);
        assert_eq!(own.split, 55);
        assert_eq!(
            serde_json::from_str::<Look>(&serde_json::to_string(&own).unwrap()).unwrap(),
            own
        );
    }
    #[test]
    fn a_short_and_a_long_note_that_begin_together_keep_their_values() {
        let note = |start, end, key, id| Sound {
            start,
            end,
            key,
            id,
        };
        let mut all = vec![
            note(0, 48, 36, 0),
            note(0, 24, 48, 1),
            note(96, 144, 50, 2),
            note(96, 144, 53, 3),
        ];
        settle(&mut all, false);
        let [first, second] = voices(all, &mut HashMap::new());
        let ends = |v: &Spans| v.all().iter().map(|s| (s.id, s.end)).collect::<Vec<_>>();
        assert_eq!(ends(&first), [(1, 24), (2, 144), (3, 144)]);
        assert_eq!(ends(&second), [(0, 48)]);
    }
    #[test]
    fn a_bar_is_written_with_its_values_rests_ties_and_accidentals() {
        let sound = |(start, end, key): (i64, i64, u8)| Sound {
            start,
            end,
            key,
            id: usize::from(key),
        };
        // In G: F sharp, F, a chord that ends early, and one that goes on.
        let all = [
            (0, 40, 66),
            (24, 48, 65),
            (48, 60, 60),
            (48, 60, 64),
            (96, 216, 67),
        ];
        let mut all = all.map(sound);
        settle(&mut all, false);
        let time = Time::new(4, 4, WHOLE);
        let bar = engrave(&all, time, None, 1, 0);
        let told = |bar: &[Piece]| {
            let each = bar.iter().map(|p| {
                let heads = p.heads.iter().map(|h| (h.step, h.sign, h.tie));
                (p.at, p.base, p.dotted, heads.collect::<Vec<_>>())
            });
            each.collect::<Vec<_>>()
        };
        assert_eq!(
            told(&bar),
            [
                (0, 8, false, vec![(38, None, false)]),
                (24, 8, false, vec![(38, Some(0), false)]),
                (48, 16, false, vec![(35, None, false), (37, None, false)]),
                (60, 16, false, vec![]),
                (72, 8, false, vec![]),
                (96, 2, false, vec![(39, None, true)]),
            ]
        );
        let beams = bar.iter().map(|p| p.beam).collect::<Vec<_>>();
        assert_eq!(beams, [Some(0), Some(0), None, None, None, None]);
        let next = all.map(|s| Sound {
            start: s.start - 192,
            end: s.end - 192,
            ..s
        });
        assert_eq!(
            told(&engrave(&next, time, None, 1, 0)),
            [
                (0, 8, false, vec![(39, None, false)]),
                (24, 8, false, vec![]),
                (48, 4, false, vec![]),
                (96, 2, false, vec![]),
            ]
        );
        // Triplets, a dot, a transposed part and an empty bar in three eighths.
        let three = [(0, 16, 60), (16, 48, 62), (96, 168, 64)].map(sound);
        let bar = engrave(&three, time, Some(48), 0, 2);
        let values = bar.iter().map(|p| (p.base, p.dotted, p.tuplet));
        assert_eq!(
            values.take(4).collect::<Vec<_>>(),
            [
                (8, false, Some(0)),
                (4, false, Some(0)),
                (4, false, None),
                (4, true, None)
            ]
        );
        assert_eq!((bar[3].heads[0].step, bar[3].heads[0].sign), (38, Some(1)));
        assert_eq!(engrave(&[], Time::new(3, 8, 72), None, 0, 0)[0].base, 1);
    }
}
