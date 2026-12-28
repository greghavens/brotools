//! Writes edits back into the session they came from. Only the records of
//! what changed are touched, and the result is read again before it counts.
use super::{
    mixer::Mixer,
    tree::{Document, Node, Part},
};
use brotools_engine::{Pan, Result, Session, Track};
use std::collections::BTreeMap;

/// Which track shows each strip of the mixer.
pub(super) type Homes = Vec<(usize, usize)>;

/// Faders move in tenths of a decibel and stop here.
const SILENT: i32 = -1440;
const LOUDEST: i32 = 120;

fn tenths(gain: f32) -> i32 {
    if gain <= 0. {
        return SILENT;
    }
    ((200. * f64::from(gain).log10()).round() as i32).clamp(SILENT, LOUDEST)
}
fn hundredths(at: f32) -> i32 {
    (at * 100.).round() as i32
}

impl Node {
    fn child(&mut self, kind: u16) -> Result<&mut Self> {
        let own = self.kind;
        let mut found = self.nodes().filter(|n| n.kind == kind);
        found
            .next()
            .ok_or_else(|| format!("session block {own:#x} lacks {kind:#x}").into())
    }
    fn nodes(&mut self) -> impl Iterator<Item = &mut Self> {
        self.parts.iter_mut().filter_map(|p| match p {
            Part::Node(n) => Some(n),
            Part::Bytes(_) => None,
        })
    }
    /// The bytes ahead of any child, long enough to hold `size`.
    fn head(&mut self, size: usize) -> Result<&mut Vec<u8>> {
        match self.parts.first_mut() {
            Some(Part::Bytes(b)) if b.len() >= size => Ok(b),
            _ => Err(format!("session block {:#x} is too short", self.kind).into()),
        }
    }
}
/// Rests a lane at one value. Lanes that move belong to automation.
fn rest(lane: &mut Node, value: i32) -> Result<()> {
    let wrong = || "a resting control has an unknown layout";
    let head = lane.head(18)?;
    let count = u32::from_le_bytes(head[10..14].try_into()?);
    let width = usize::from(u16::from_le_bytes(head[14..16].try_into()?));
    let mut more = u16::from_le_bytes(head[16..18].try_into()?);
    if !matches!(width, 2 | 4) {
        return Err(wrong().into());
    }
    let value = &value.to_le_bytes()[..width];
    // Several points can hold one value. Runs start with a full position and
    // go on with short ones, then say how long the next run is.
    let (mut at, mut left) = (18, count);
    while left > 0 {
        for place in std::iter::once(8).chain((0..more).map(|_| 4)) {
            let spot = head.get_mut(at + place..at + place + width);
            spot.ok_or_else(wrong)?.copy_from_slice(value);
            at += place + width;
            left = left.checked_sub(1).ok_or_else(wrong)?;
        }
        let next = head.get(at..at + 2).ok_or_else(wrong)?;
        more = u16::from_le_bytes(next.try_into()?);
        at += 2;
    }
    Ok(())
}
fn set(values: &mut Node, at: usize, value: i32) -> Result<()> {
    values.head(79)?[at..at + 4].copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// What changed about the main output of a strip.
#[derive(Default)]
struct Main {
    volume: Option<i32>,
    mute: Option<bool>,
    left: Option<i32>,
    right: Option<i32>,
}
impl Main {
    fn between(before: &Track, now: &Track) -> Self {
        let side = |pan: Option<Pan>, right: bool| {
            let pan = pan?;
            let at = if right { pan.right? } else { pan.left };
            Some(hundredths(at))
        };
        let moved = |right| side(now.pan, right).filter(|p| Some(*p) != side(before.pan, right));
        Self {
            volume: (before.gain != now.gain).then(|| tenths(now.gain)),
            mute: (before.mute != now.mute).then_some(now.mute),
            left: moved(false),
            right: moved(true),
        }
    }
    fn write(&self, feed: &mut Node) -> Result<()> {
        let values = feed.child(0x1029)?;
        for (at, value) in [
            (1, self.volume),
            (5, self.mute.map(i32::from)),
            (13, self.left),
            (41, self.right),
        ] {
            if let Some(value) = value {
                set(values, at, value)?;
            }
        }
        let mut lanes = feed.nodes().filter(|n| n.kind == 0x260a);
        for value in [self.volume, self.mute.map(i32::from)] {
            if let (Some(lane), Some(value)) = (lanes.next(), value) {
                rest(lane, value)?;
            }
        }
        drop(lanes);
        let sides = feed.nodes().filter(|n| n.kind == 0x260c);
        for (side, value) in sides.zip([self.left, self.right]) {
            if let Some(value) = value {
                rest(side.child(0x260a)?, value)?;
            }
        }
        Ok(())
    }
}

/// The session with these edits in it. Whatever has no record yet stays as it
/// was, so compare the result with `unwritten`.
pub(super) fn rewrite(
    raw: &[u8],
    mixer: Option<&Mixer>,
    homes: &Homes,
    before: &Session,
    now: &Session,
) -> Result<Vec<u8>> {
    let mut doc = Document::read(raw)?;
    let mut edits = BTreeMap::new();
    for &(strip, track) in homes {
        let (Some(a), Some(b)) = (before.tracks.get(track), now.tracks.get(track)) else {
            continue;
        };
        if a != b && a.name == b.name {
            edits.insert(strip, Main::between(a, b));
        }
    }
    if let Some(mixer) = mixer.filter(|_| !edits.is_empty()) {
        let table = doc.tables.iter_mut().find(|t| t.kind == 0x2624);
        let table = table.ok_or("the session has no mixer")?;
        for (n, row) in table.nodes().enumerate() {
            let Some(edit) = edits.get(&n) else { continue };
            let strip = mixer.strips.get(n).ok_or("unknown strip")?;
            let body = match row.kind {
                0x2621 => row,
                _ => row.child(0x261b)?,
            };
            let feed = body.child(0x260d)?;
            edit.write(feed)
                .map_err(|e| format!("{}: {e}", strip.name))?;
        }
    }
    doc.write()
}

/// Edits that a reopened session does not show, one per line.
pub(super) fn unwritten(now: &Session, reopened: &Session) -> Vec<String> {
    let mut out = Vec::new();
    if now.locations != reopened.locations {
        out.push("Markers".into());
    }
    if now.minimum_frames != reopened.minimum_frames {
        out.push("Session length".into());
    }
    if now.tracks.len() != reopened.tracks.len() {
        out.push("Added or removed tracks".into());
        return out;
    }
    for (a, b) in now.tracks.iter().zip(&reopened.tracks) {
        let mut b = b.clone();
        // The original format is coarser than ours. Half a step is no loss.
        if tenths(a.gain) == tenths(b.gain) {
            b.gain = a.gain;
        }
        if let (Some(x), Some(y)) = (a.pan, &mut b.pan) {
            let same = |x: f32, y: f32| hundredths(x) == hundredths(y);
            let both = match (x.right, y.right) {
                (Some(p), Some(q)) => same(p, q),
                (p, q) => p == q,
            };
            if same(x.left, y.left) && both && x.center == y.center {
                *y = x;
            }
        }
        for (what, same) in [
            ("name", a.name == b.name),
            ("fader", a.gain == b.gain),
            ("mute", a.mute == b.mute),
            ("pan", (a.pan, a.balance) == (b.pan, b.balance)),
            ("volume automation", a.gain_points == b.gain_points),
            ("pan automation", a.pan_points == b.pan_points),
            ("clips", a.clips == b.clips && a.take == b.take),
            ("notes", a.midi == b.midi),
            ("output and sends", a.routing == b.routing),
            ("plug-ins", a.inserts == b.inserts),
        ] {
            if !same {
                out.push(format!("{}: {what}", a.name));
            }
        }
    }
    out
}
