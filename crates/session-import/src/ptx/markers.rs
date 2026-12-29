//! Puts markers back into the list of memory locations.
use super::{
    Clock,
    document::Position,
    tree::{self, Node},
};
use brotools_engine::{Location, Result, Session};
use std::collections::BTreeMap;

const LIST: u16 = 0x2030;
const ROW: u16 = 0x2077;
/// The ruler of the markers can hold the list a second time.
const RULER: u16 = 0x271a;
/// Says that a location has a position. Others recall windows and views.
const PLACED: u8 = 9;
/// Follows the two positions of every known marker.
const NO_RANGE: f64 = -1.;

/// What a row starts with. The rest is kept as it is.
struct Row {
    number: u32,
    name: usize,
    /// Both positions lie here, one after the other.
    at: usize,
    place: Position,
}
impl Row {
    /// None for locations without a position.
    fn of(node: &mut Node) -> Result<Option<Self>> {
        let bytes = node.head(10)?;
        if bytes[3] != PLACED {
            return Ok(None);
        }
        let name = u32::from_le_bytes(bytes[6..10].try_into()?) as usize;
        let at = name.checked_add(10).ok_or("oversized marker name")?;
        let bytes = node.head(at.saturating_add(24))?;
        let word = |n: usize| -> Result<[u8; 8]> { Ok(bytes[at + n..at + n + 8].try_into()?) };
        let position = Position::decode(u64::from_le_bytes(word(0)?))?;
        // Selections and other kinds of markers are not known.
        if word(0)? != word(8)? || f64::from_le_bytes(word(16)?) != NO_RANGE {
            return Err("a marker has an unknown layout".into());
        }
        Ok(Some(Self {
            number: u16::from_le_bytes([bytes[0], bytes[1]]).into(),
            name,
            at,
            place: position,
        }))
    }
    /// Whether opening made this marker of the row. Others can have its number.
    fn shows(&self, node: &mut Node, marker: &Location, clock: &Clock) -> Result<bool> {
        let name = &node.head(self.at)?[10..self.at];
        let start = clock.frame(self.place);
        Ok(name == marker.name.as_bytes() && start.is_ok_and(|s| s == marker.start))
    }
    fn write(&self, node: &mut Node, to: &Location, clock: &Clock, moved: bool) -> Result<()> {
        let bytes = node.head(self.at + 24)?;
        if moved {
            let place = match self.place {
                Position::Ticks(_) => clock.tick(to.start).map(Position::Ticks),
                Position::Samples(_) => Some(Position::Samples(to.start)),
            };
            // Opening has to find it right there again.
            let found = |p: &Position| clock.frame(*p).is_ok_and(|f| f == to.start);
            let place = place.filter(found).and_then(Position::encode);
            let place = place.ok_or("no place for a marker")?.to_le_bytes();
            bytes[self.at..self.at + 8].copy_from_slice(&place);
            bytes[self.at + 8..self.at + 16].copy_from_slice(&place);
        }
        bytes.splice(10..10 + self.name, to.name.bytes());
        bytes[6..10].copy_from_slice(&u32::try_from(to.name.len())?.to_le_bytes());
        bytes[..2].copy_from_slice(&u16::try_from(to.number)?.to_le_bytes());
        Ok(())
    }
}

/// Writes all markers, or leaves the list alone if one of them has no place.
/// The comparison afterwards tells.
pub(super) fn write(tree: &mut tree::Document, clock: &Clock, before: &Session, now: &Session) {
    if before.locations == now.locations {
        return;
    }
    let Ok(list) = tree.table(LIST) else {
        return;
    };
    let old = list.clone();
    let mut new = old.clone();
    if rebuild(&mut new, clock, &before.locations, &now.locations).is_err() {
        return;
    }
    let mut copy = None;
    if let Ok(ruler) = tree.table(RULER)
        && let Ok(list) = ruler.child(LIST)
        && list.nodes().next().is_some()
    {
        // Two lists that differ would leave open which one counts.
        if *list != old {
            return;
        }
        copy = Some(list);
    }
    if let Some(copy) = copy {
        copy.clone_from(&new);
    }
    if let Ok(list) = tree.table(LIST) {
        *list = new;
    }
}
fn rebuild(list: &mut Node, clock: &Clock, before: &[Location], now: &[Location]) -> Result<()> {
    let plain = |l: &Location| l.end.is_none() && l.comments.is_empty() && l.name.len() <= 255;
    if !now.iter().all(plain) {
        return Err("a marker has more than a name and a position".into());
    }
    let mut old = before
        .iter()
        .map(|l| (l.number, l))
        .collect::<BTreeMap<_, _>>();
    let mut left = now
        .iter()
        .map(|l| (l.number, l))
        .collect::<BTreeMap<_, _>>();
    let mut rows = Vec::new();
    let mut model = None;
    for node in list.nodes().filter(|n| n.kind == ROW) {
        let mut node = node.clone();
        let number = {
            let head = node.head(2)?;
            u32::from(u16::from_le_bytes([head[0], head[1]]))
        };
        let Some(row) = Row::of(&mut node)? else {
            rows.push((number, node));
            continue;
        };
        model.get_or_insert_with(|| node.clone());
        // Markers that did not open stay.
        let shown = match old.get(&row.number) {
            Some(was) => row.shows(&mut node, was, clock)?,
            None => false,
        };
        let Some(was) = shown.then(|| old.remove(&row.number)).flatten() else {
            rows.push((number, node));
            continue;
        };
        if let Some(to) = left.remove(&row.number) {
            if to != was {
                row.write(&mut node, to, clock, to.start != was.start)?;
            }
            rows.push((number, node));
        }
    }
    if !old.is_empty() {
        return Err("a marker has no row".into());
    }
    for (number, to) in left {
        if rows.iter().any(|r| r.0 == number) {
            return Err("the number belongs to another location".into());
        }
        // A row holds much that is not known, so a new one starts as a copy.
        let mut node = model.clone().ok_or("no marker to go by")?;
        let row = Row::of(&mut node)?.ok_or("no marker to go by")?;
        row.write(&mut node, to, clock, true)?;
        let place = rows.iter().take_while(|r| r.0 < number).count();
        rows.insert(place, (number, node));
    }
    let rows = rows.into_iter().map(|r| r.1).collect();
    list.refill(0, ROW, rows, true)
}
