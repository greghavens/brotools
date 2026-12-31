//! Notes as they are written on staves: which values, rests, ties, accidentals and
//! beams a bar has, and how a session wants its score to look.
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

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
        }
    }
}
impl Look {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    /// What places and lengths are rounded to.
    pub fn grid(&self) -> u32 {
        let part = match self.part {
            4 | 8 | 16 | 32 => u32::from(self.part),
            64 if !self.triplet => 64,
            _ => 16,
        };
        let plain = WHOLE / part;
        if self.triplet { plain * 2 / 3 } else { plain }
    }
}
/// What is on the pages beside the notes, and the pages themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScoreSetup {
    pub title: String,
    pub composer: String,
    /// The pages are A4, and otherwise Letter.
    pub a4: bool,
    pub landscape: bool,
}
impl ScoreSetup {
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
/// One line of rhythm: chords end together, and with the next one unless they may
/// overlap.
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
        let end = chord.iter().map(|s| s.end).max().unwrap_or(start).min(next);
        chord.iter_mut().for_each(|s| s.end = end);
        (next, last) = (start, first);
    }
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
    pub triplet: bool,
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
    /// `long` is another one where a bar is cut short.
    pub fn new(beats: u8, unit: u32, long: u32) -> Self {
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
const TRIPLET: [(u32, u8, bool); 5] = [
    (64, 2, false),
    (32, 4, false),
    (16, 8, false),
    (8, 16, false),
    (4, 32, false),
];
/// The values that fill a stretch: length, base, dot and whether it is of a triplet. What
/// begins inside a beat ends with it at the latest.
fn values(mut at: u32, end: u32, beat: u32, rest: bool) -> Vec<(u32, u8, bool, bool)> {
    let mut out = Vec::new();
    while at < end {
        let (left, off) = (end - at, at % beat);
        let near = left.min(beat - off);
        let whole = off == 0 && left.is_multiple_of(3);
        let room = if whole { left } else { near };
        if !at.is_multiple_of(3) || !room.is_multiple_of(3) {
            let own = TRIPLET.iter().find(|v| v.0 <= room);
            let (long, base, _) = own.copied().unwrap_or((room, 64, false));
            out.push((long, base, false, true));
            at += long;
            continue;
        }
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
        let own = PLAIN.iter().find(fits);
        let own = own.or_else(|| PLAIN.iter().find(|v| v.0 <= near));
        let (long, base, dot) = own.copied().unwrap_or((near, 64, false));
        out.push((long, base, dot, false));
        at += long;
    }
    out
}
/// One bar of one staff. Places count from its beginning, and sounds may come from
/// before it and go on after it.
pub fn engrave(sounds: &[Sound], time: Time, sharps: i32, transpose: i8) -> Vec<Piece> {
    let long = i64::from(time.long);
    let mut edges = vec![0, long];
    for s in sounds {
        edges.extend([s.start, s.end].map(|x| x.clamp(0, long)));
    }
    edges.sort_unstable();
    edges.dedup();
    // Where the signs that stand in this bar have brought each step.
    let own = signature(sharps);
    let mut signs = std::collections::BTreeMap::new();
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
                triplet: false,
                heads: vec![],
                beam: None,
            });
            break;
        }
        let mut at = from as u32;
        let all = values(at, to as u32, time.beat, active.is_empty());
        let count = all.len();
        for (n, (long, base, dotted, triplet)) in all.into_iter().enumerate() {
            let heads = active.iter().map(|s| {
                let tied = n > 0 || s.start < from;
                let (step, alter) = spell(i32::from(s.key) + i32::from(transpose), sharps);
                let now = signs
                    .entry(step)
                    .or_insert(own[step.rem_euclid(7) as usize]);
                let sign = (!tied && *now != alter).then_some(alter);
                if !tied {
                    *now = alter;
                }
                Head {
                    step,
                    sign,
                    tie: n + 1 < count || s.end > to,
                    tied,
                    key: s.key,
                    id: s.id,
                }
            });
            let mut heads = heads.collect::<Vec<_>>();
            heads.sort_by_key(|h| h.step);
            heads.dedup_by_key(|h| (h.step, h.key));
            out.push(Piece {
                at,
                long,
                base,
                dotted,
                triplet,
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
    out
}

/// A staff for another program: its name, its clef, its transposition and its bars.
pub struct Part {
    pub name: String,
    pub clef: Clef,
    pub transpose: i8,
    pub bars: Vec<Vec<Piece>>,
}
/// Meter and signature of a bar.
pub type Measure = (u8, u32, i32);
/// The score as MusicXML, for programs that print and engrave.
pub fn music_xml(setup: &ScoreSetup, parts: &[Part], bars: &[Measure]) -> String {
    let safe = |text: &str| {
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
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
        for (i, (pieces, bar)) in part.bars.iter().zip(bars).enumerate() {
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
            let sharps = transposed(bar.2, part.transpose);
            for piece in pieces {
                let name = match piece.base {
                    1 => "whole",
                    2 => "half",
                    4 => "quarter",
                    8 => "eighth",
                    16 => "16th",
                    32 => "32nd",
                    _ => "64th",
                };
                let mut tail = format!("<type>{name}</type>");
                if piece.dotted {
                    tail += "<dot/>";
                }
                if piece.triplet {
                    tail += "<time-modification><actual-notes>3</actual-notes><normal-notes>2</normal-notes></time-modification>";
                }
                let long = piece.long;
                if piece.heads.is_empty() {
                    let whole = piece.at == 0 && pieces.len() == 1;
                    let rest = match whole {
                        true => "<rest measure=\"yes\"/>",
                        false => "<rest/>",
                    };
                    let tail = if whole { "" } else { &tail };
                    let _ = writeln!(out, "<note>{rest}<duration>{long}</duration>{tail}</note>");
                }
                for (n, head) in piece.heads.iter().enumerate() {
                    let written = i32::from(head.key) + i32::from(part.transpose);
                    let (step, alter) = spell(written, sharps);
                    let letter = ["C", "D", "E", "F", "G", "A", "B"][step.rem_euclid(7) as usize];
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
                        "<note>{chord}<pitch><step>{letter}</step><alter>{alter}</alter><octave>{}</octave></pitch><duration>{long}</duration>{tie}{tail}<notations>{tied}</notations></note>",
                        step.div_euclid(7) - 1
                    );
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
        let bar = engrave(&all, time, 1, 0);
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
            told(&engrave(&next, time, 1, 0)),
            [
                (0, 8, false, vec![(39, None, false)]),
                (24, 8, false, vec![]),
                (48, 4, false, vec![]),
                (96, 2, false, vec![]),
            ]
        );
        // Triplets, a dot, a transposed part and an empty bar in three eighths.
        let three = [(0, 16, 60), (16, 48, 62), (96, 168, 64)].map(sound);
        let bar = engrave(&three, time, 0, 2);
        let values = bar.iter().map(|p| (p.base, p.dotted, p.triplet));
        assert_eq!(
            values.take(4).collect::<Vec<_>>(),
            [
                (8, false, true),
                (4, false, true),
                (4, false, false),
                (4, true, false)
            ]
        );
        assert_eq!((bar[3].heads[0].step, bar[3].heads[0].sign), (38, Some(1)));
        assert_eq!(engrave(&[], Time::new(3, 8, 72), 0, 0)[0].base, 1);
    }
}
