//! Mixer strips as the session stores them. Nothing is converted here.
use super::{
    container::{Block, Container, Cursor},
    document::{Position, musical},
    grouped,
    looks::{self, Look},
    order,
};
use brotools_engine::Result;
use std::collections::{BTreeMap, BTreeSet};

/// Identifies tracks and signal paths across tables.
pub(super) type Id = [u8; 8];
/// Marks an identifier.
pub(super) const TAG: u32 = 0x2a;
/// The control of a plug-in that bypasses it.
pub(super) const BYPASS: &str = "MasterBypassID";
const NO_PATH: u16 = u16::MAX;
/// Lanes repeat across hundreds of plug-in controls, but stay far below this.
const MAX_POINTS: usize = 4_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Audio,
    Auxiliary,
    Instrument,
    Master,
    Folder,
    Vca,
}
/// A signal path. Buses and outputs share one set of channel numbers.
#[derive(Clone, Debug)]
pub(super) struct Path {
    pub channels: Vec<u16>,
    /// Reaches an audio interface.
    pub hardware: bool,
}
#[derive(Clone, Debug)]
pub(super) struct PathRef {
    pub id: Id,
    pub name: String,
}
/// Breakpoints of one control. A single point means it never moves.
#[derive(Clone, Debug, Default)]
pub(super) struct Lane {
    pub control: Option<usize>,
    /// False where the document has no record for it, or none that can take points.
    pub present: bool,
    /// There is a record, and its values have a width nothing is known about.
    pub odd: bool,
    /// Values have four bytes.
    pub long: bool,
    /// Points are musical, even if there is none yet.
    pub musical: bool,
    pub points: Vec<(Position, i32)>,
}
impl Lane {
    pub fn moves(&self) -> bool {
        self.points.windows(2).any(|w| w[0].1 != w[1].1)
    }
}
/// The main output of a strip, or one of its sends.
#[derive(Clone, Debug)]
pub(super) struct Feed {
    pub to: Vec<PathRef>,
    pub post: bool,
    /// Tenths of a decibel, with the offset of any VCA master included.
    pub volume: i32,
    /// The same without that offset. Each control is stored twice, and only the
    /// volume can differ. None if the strip ends before it.
    pub own: Option<i32>,
    pub mute: bool,
    /// The send takes its pan from the strip.
    pub follows: bool,
    /// -100 to 100 for each side. Mono signals have no right side.
    pub left: Option<i32>,
    pub right: Option<i32>,
    pub volumes: Lane,
    pub mutes: Lane,
    /// Left and right position over time. Empty for a side without a panner.
    pub lefts: Lane,
    pub rights: Lane,
}
#[derive(Clone, Debug)]
pub(super) struct Slot {
    /// Row in the plug-in table.
    pub plugin: usize,
    pub active: bool,
    pub key: Option<PathRef>,
    pub state: Vec<u8>,
    /// Position of each control by its identifier.
    pub controls: BTreeMap<String, Lane>,
}
impl Slot {
    pub fn control(&self, id: &str) -> Option<i32> {
        self.controls.get(id)?.points.first().map(|p| p.1)
    }
}
#[derive(Clone, Debug)]
pub(super) struct Strip {
    pub id: Id,
    pub kind: Kind,
    pub name: String,
    pub active: bool,
    /// One channel wide.
    pub mono: bool,
    pub input: Option<Id>,
    pub inserts: Vec<Slot>,
    pub main: Option<Feed>,
    pub sends: Vec<Feed>,
    pub look: Look,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Mixer {
    pub paths: BTreeMap<Id, Path>,
    /// In the order of the mixer window.
    pub strips: Vec<Strip>,
    /// Folders and the strips right inside, if all of them can be told.
    pub folders: Vec<order::Folder>,
    /// Otherwise the names of them and of what is in them, as far as there are some.
    pub unfolded: Vec<String>,
    /// Groups of tracks. None if they cannot be read, or an earlier version did not.
    pub groups: Option<Vec<grouped::Row>>,
    /// The names of those that cannot be read, as far as there are some.
    pub ungrouped: Option<Vec<String>>,
    /// The numbers that the session calls them by, for their identifiers.
    pub numbers: BTreeMap<Id, u32>,
    /// Master Faders are Aux Inputs, as an earlier version had them.
    pub unled: bool,
}

impl Mixer {
    /// None when the session has no mixer tables.
    pub fn decode(c: &Container) -> Result<Option<Self>> {
        let (Some(names), Some(tree)) = (c.top(0x2519)?, c.top(0x2624)?) else {
            return Ok(None);
        };
        let paths = match c.top(0x2603)? {
            Some(list) => c
                .list(list, 0x2602)?
                .into_iter()
                .map(|b| path(c, b))
                .collect::<Result<_>>()?,
            None => BTreeMap::new(),
        };
        let mut head = c.read(names);
        head.skip(16)?;
        let count = head.u32()? as usize;
        let rows = names.of(0x251a).take(count).collect::<Vec<_>>();
        if rows.len() != count
            || tree.children.len() != count
            || c.read(tree).u32()? as usize != count
        {
            return Err("track list and mixer have different sizes".into());
        }
        let mut budget = MAX_POINTS;
        let strips = rows
            .into_iter()
            .zip(&tree.children)
            .map(|(row, block)| {
                let mut r = c.read(row);
                r.skip(2)?;
                let name = r.text()?;
                r.skip(6)?;
                let id = tagged(&mut r)?;
                strip(c, block, name.clone(), id, &mut budget)
                    .map_err(|e| format!("{name}: {e}").into())
            })
            .collect::<Result<Vec<_>>>()?;
        // The list says the colors twice. One that is not the same there is not known.
        let mut strips: Vec<Strip> = strips;
        if count == 0 && names.of(0x251a).next().is_some() {
            return Err("track list and mixer have different sizes".into());
        }
        for (n, row) in names.of(0x251a).enumerate() {
            let look = &mut strips[n % count].look;
            look.color = look.color.filter(|_| looks::agrees(c, row, look.color));
        }
        let ids = strips.iter().map(|s| s.id).collect::<Vec<_>>();
        let folders = order::folders(c, &ids).ok().filter(|all| {
            let is = |n: &usize, kinds: &[Kind]| kinds.contains(&strips[*n].kind);
            let held = |n: usize| all.iter().any(|f| f.0 == n);
            let mut basic = (0..count).filter(|n| is(n, &[Kind::Folder]));
            ids.iter().collect::<BTreeSet<_>>().len() == count
                && order::nested(count, all).is_some()
                && all
                    .iter()
                    .all(|f| is(&f.0, &[Kind::Folder, Kind::Auxiliary]))
                && basic.all(held)
        });
        let unfolded = match folders {
            Some(_) => vec![],
            None => order::in_folders(c, &strips),
        };
        let folders = folders.unwrap_or_default();
        let numbers = numbers(folders.iter().map(|f| ids[f.0]).collect());
        let groups = grouped::read(c, count).ok();
        let ungrouped = groups.is_none().then(|| grouped::names(c));
        Ok(Some(Self {
            paths,
            strips,
            folders,
            unfolded,
            groups,
            ungrouped,
            numbers,
            unled: false,
        }))
    }
}

/// Numbers that fit into a session. They are made from the identifiers, so that they are
/// the same in every file with the same ones, and no two are the same.
fn numbers(mut ids: Vec<Id>) -> BTreeMap<Id, u32> {
    ids.sort_unstable();
    let mut taken = BTreeSet::new();
    let number = |id: Id| {
        let hash = u64::from_le_bytes(id).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut number = (hash >> 33) as u32;
        while number == 0 || !taken.insert(number) {
            number = (number + 1) & 0x7fff_ffff;
        }
        (id, number)
    };
    ids.into_iter().map(number).collect()
}
fn tagged(r: &mut Cursor) -> Result<Id> {
    if r.u32()? != TAG {
        return Err("missing identifier in the mixer".into());
    }
    Ok(r.take(8)?.try_into()?)
}
fn path(c: &Container, b: &Block) -> Result<(Id, Path)> {
    let mut r = c.read(b);
    r.skip(2)?;
    r.text()?;
    let count = r.u32()?;
    if count > 64 {
        return Err("implausible path width".into());
    }
    let channels = (0..count).map(|_| r.u16()).collect::<Result<_>>()?;
    r.skip(8)?;
    let id = tagged(&mut r)?;
    let hardware = b.only(0x2601)?.of(0x2600).next().is_some();
    Ok((id, Path { channels, hardware }))
}
/// None for an unassigned or inactive path.
fn reference(c: &Container, b: &Block) -> Result<Option<PathRef>> {
    let mut r = c.read(b);
    let index = r.u16()?;
    r.skip(1)?;
    let active = r.u8()? != 0;
    if index == NO_PATH {
        return Ok(None);
    }
    r.skip(4)?;
    let id = tagged(&mut r)?;
    r.skip(16)?;
    let name = r.text()?;
    Ok(active.then_some(PathRef { id, name }))
}

fn strip(c: &Container, block: &Block, name: String, id: Id, budget: &mut usize) -> Result<Strip> {
    let kind = match block.kind {
        0x261c => Kind::Audio,
        0x261e => Kind::Auxiliary,
        0x2621 => Kind::Instrument,
        0x261d => Kind::Master,
        0x263b => Kind::Folder,
        0x261f => Kind::Vca,
        other => return Err(format!("unknown strip kind {other:#x}").into()),
    };
    let mut out = Strip {
        id,
        kind,
        name,
        active: true,
        mono: false,
        input: None,
        inserts: vec![],
        main: None,
        sends: vec![],
        look: looks::read(c, block),
    };
    if matches!(kind, Kind::Folder | Kind::Vca) {
        return Ok(out);
    }
    let body = match kind {
        Kind::Instrument => block,
        _ => block.only(0x261b)?,
    };
    let title = body.only(0x102d)?;
    let mut r = c.read(title.only(0x2619)?);
    r.text()?;
    r.skip(7)?;
    if tagged(&mut r)? != id {
        return Err("strip does not match its track".into());
    }
    let rack = body.only(0x2627)?;
    let mut r = c.between(title, rack)?;
    out.mono = r.u8()? == 0;
    let input = r.u16()?;
    out.active = r.u8()? != 0;
    for slot in rack.of(0x2616) {
        out.inserts.push(insert(c, slot, budget)?);
    }
    let mut feeds = body
        .of(0x260d)
        .map(|b| feed(c, b, budget))
        .collect::<Result<Vec<_>>>()?;
    if feeds.is_empty() {
        return Err("strip has no main output".into());
    }
    out.main = Some(feeds.remove(0));
    // Empty send slots can hold a level without going anywhere.
    feeds.retain(|f| !f.to.is_empty());
    out.sends = feeds;
    if kind == Kind::Auxiliary && input != NO_PATH {
        let last = body.of(0x260d).last().ok_or("strip has no main output")?;
        let mut r = c.after(body, last);
        // The number of sends sits ahead of the first one.
        r.skip(if body.of(0x260d).count() == 1 { 4 } else { 2 })?;
        let ids = r.u16()?;
        r.skip(usize::from(ids) * 4 + 9)?;
        r.text()?;
        r.skip(4)?;
        out.input = Some(tagged(&mut r)?);
    }
    Ok(out)
}

fn feed(c: &Container, b: &Block, budget: &mut usize) -> Result<Feed> {
    let mut r = c.read(b.only(0x1029)?);
    let post = r.u8()? != 0;
    let volume = r.i32()?;
    let mute = r.i32()? != 0;
    r.skip(4)?;
    let left = r.i32()?;
    r.skip(24)?;
    let right = r.i32()?;
    r.skip(33)?;
    let follows = r.u8()? != 0;
    // The second copy counts only if all of it is there.
    let values = b.only(0x1029)?;
    let own = match values.children.first() {
        None if values.body.len() >= 172 => r.skip(8).and_then(|()| r.i32()).ok(),
        _ => None,
    };
    let mut levels = b.of(0x260a).map(|b| lane(c, b, budget));
    let mut next = || levels.next().transpose().map(Option::unwrap_or_default);
    let (volumes, mutes) = (next()?, next()?);
    // Each side lists its surround axes. The first one is left to right.
    let mut sides = b.of(0x260c).map(|side| {
        side.of(0x260a)
            .next()
            .map(|b| lane(c, b, budget))
            .transpose()
    });
    let mut next = || sides.next().transpose().map(Option::flatten);
    let (a, b2) = (next()?, next()?);
    Ok(Feed {
        to: b
            .of(0x260e)
            .filter_map(|b| reference(c, b).transpose())
            .collect::<Result<_>>()?,
        post,
        volume,
        own,
        mute,
        follows,
        left: a.as_ref().map(|_| left),
        right: b2.as_ref().map(|_| right),
        lefts: a.unwrap_or_default(),
        rights: b2.unwrap_or_default(),
        volumes,
        mutes,
    })
}

fn insert(c: &Container, b: &Block, budget: &mut usize) -> Result<Slot> {
    let holder = b.only(0x2615)?;
    let first = holder.children.first().ok_or("empty insert")?;
    let plugin = c.after(holder, first).u16()?.into();
    let core = holder.only(0x2613)?;
    let key = core.only(0x260e)?;
    let state = match core.of(0x1038).next() {
        Some(b) => c.read(b).rest().to_vec(),
        None => vec![],
    };
    let mut controls = BTreeMap::new();
    let mut index = 0;
    for set in b.of(0x2614) {
        for control in set.of(0x260f) {
            let points = control.only(0x260b)?;
            let mut r = c.after(control, points);
            r.text()?;
            r.skip(12)?;
            let name = r.text()?;
            let mut next = lane(c, points, budget)?;
            if controls.contains_key(&name) {
                next.odd = true;
            } else {
                next.control = Some(index);
            }
            index += 1;
            controls.insert(name, next);
        }
    }
    Ok(Slot {
        plugin,
        active: c.after(core, key).u8()? != 0,
        key: reference(c, key)?,
        state,
        controls,
    })
}

/// A base position with a value, then more points relative to that base.
fn lane(c: &Container, b: &Block, budget: &mut usize) -> Result<Lane> {
    let mut r = c.read(b);
    r.skip(4)?;
    // The size leaves out the two bytes of the timebase.
    if (r.u32()? as usize).checked_add(2) != Some(r.rest().len()) {
        return Err("automation lane has a wrong size".into());
    }
    let ticks = match r.u16()? {
        0 => false,
        1 => true,
        _ => return Err("automation lane has an unknown timebase".into()),
    };
    let count = r.u32()? as usize;
    let width = r.u16()?;
    let mut more = r.u16()?;
    *budget = budget
        .checked_sub(count)
        .filter(|_| count <= r.rest().len())
        .ok_or("session holds too much automation")?;
    let value = |r: &mut Cursor| -> Result<i32> {
        match width {
            2 => Ok(i32::from(r.u16()? as i16)),
            4 => r.i32(),
            _ => Err("automation lane has an unknown value size".into()),
        }
    };
    let place = |at: u64| -> Result<Position> {
        Ok(if ticks {
            Position::Ticks(musical(at)?)
        } else {
            Position::Samples(at)
        })
    };
    let mut points = Vec::with_capacity(count);
    while points.len() < count {
        let base = r.u64()?;
        points.push((place(base)?, value(&mut r)?));
        for _ in 0..more {
            let at = base
                .checked_add(r.u32()?.into())
                .ok_or("automation lane overflow")?;
            points.push((place(at)?, value(&mut r)?));
        }
        more = r.u16()?;
    }
    if points.len() != count || !r.rest().is_empty() {
        return Err("automation lane has a wrong point count".into());
    }
    Ok(Lane {
        control: None,
        // Without points any width gets by, and only these two can be written.
        present: matches!(width, 2 | 4),
        odd: !matches!(width, 2 | 4),
        long: width == 4,
        musical: ticks,
        points,
    })
}
