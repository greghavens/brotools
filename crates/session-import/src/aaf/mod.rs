//! AAF audio assembly for one audio composition with a common project sample rate.
mod media;
mod storage;

use brotools_engine::{Clip, ClipProps, Result, Session, Track};
use media::Materializer;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io,
    path::{Path, PathBuf},
};
use storage::{Container, Id, Object};

struct Slot {
    info: Object,
    segment: Object,
}
impl Slot {
    fn rate(&self) -> Result<u32> {
        if self.info.kind != 0x3b || self.info.frames(0x4b02)? != 0 || !self.segment.audio()? {
            return Err(format!(
                "expected zero-origin audio timeline slot at {}",
                self.info.path.display()
            )
            .into());
        }
        self.info.rate(0x4b01)
    }
}
struct Mob {
    info: Object,
    slots: Vec<Slot>,
    indices: BTreeMap<u32, usize>,
}
impl Mob {
    // AAF Edit Protocol 6.3–6.5. Only explicit usage codes distinguish
    // nested timelines from competing compositions.
    fn usage(&self) -> Result<Option<u8>> {
        if !self.info.has(0x4408) {
            return Ok(None);
        }
        Ok(match self.info.field(0x4408)? {
            [2, 1, 1, 13, 1, 1, 0, code, 6, 14, 43, 52, 4, 1, 1, 1] => Some(*code),
            _ => None,
        })
    }

    fn read(file: &mut Container, info: Object) -> Result<Self> {
        let mut slots = vec![];
        let mut indices = BTreeMap::new();
        for path in info.children(file, 0x4403)? {
            let info = Object::read(file, path)?;
            if indices.insert(info.number(0x4801)?, slots.len()).is_some() {
                return Err("duplicate AAF slot ID".into());
            }
            let segment = info.child(file, 0x4803)?;
            slots.push(Slot { info, segment });
        }
        Ok(Self {
            info,
            slots,
            indices,
        })
    }
}

// AAF Object Specification 1.1 §SourceReference. ChannelIDs is a one-based
// UInt32 array. Walk from the composition toward the file. Once a reference
// requests a channel, every lower reference must supply a stereo pair.
#[derive(Clone, Copy)]
enum Channels {
    Whole,
    Stereo,
    Reversed,
    Side(u8),
}

impl Channels {
    fn follow(self, reference: &Object) -> Result<Self> {
        if reference.has(0x1104) {
            return Err("AAF channel selection across separate mono slots is unsupported".into());
        }
        if !reference.has(0x1103) {
            return Ok(self);
        }
        let (ids, tail) = reference.field(0x1103)?.as_chunks::<4>();
        if tail.is_empty() {
            match ids {
                [left, right]
                    if u32::from_le_bytes(*left) == 1 && u32::from_le_bytes(*right) == 2 =>
                {
                    return Ok(match self {
                        Self::Whole => Self::Stereo,
                        other => other,
                    });
                }
                [right, left]
                    if u32::from_le_bytes(*right) == 2 && u32::from_le_bytes(*left) == 1 =>
                {
                    return Ok(match self {
                        Self::Whole | Self::Stereo => Self::Reversed,
                        Self::Reversed => Self::Stereo,
                        Self::Side(side) => Self::Side(1 - side),
                    });
                }
                [id] if matches!(self, Self::Whole) => match u32::from_le_bytes(*id) {
                    1 => return Ok(Self::Side(0)),
                    2 => return Ok(Self::Side(1)),
                    _ => (),
                },
                _ => (),
            }
        }
        Err("unsupported or inconsistent AAF channel selection".into())
    }

    fn select(&self, width: u16) -> Result<Option<u8>> {
        match self {
            Self::Whole => Ok(None),
            _ if width != 2 => Err("AAF channel selection requires stereo media".into()),
            Self::Stereo | Self::Reversed => Ok(None),
            Self::Side(side) => Ok(Some(*side)),
        }
    }
}

#[derive(Clone)]
struct Slice {
    hz: u32,
    frames: u64,
    offset: u64,
    channels: Channels,
    nested: bool,
    allow_group: bool,
    visited: BTreeSet<(Id, u32)>,
    depth: usize,
}

struct NestedChannel {
    index: usize,
    width: usize,
    mob: Id,
    slot: u32,
}

struct Source<'a> {
    at: u64,
    nested_side: Option<NestedChannel>,
    mob: &'a Mob,
    slot_id: u32,
    offset: u64,
    frames: u64,
    rate: u32,
    channels: Channels,
}

// Slot::rate guarantees positive integral rates. No rounding of edit boundaries.
fn units(position: u64, from: u32, to: u32) -> Result<u64> {
    let scaled = u128::from(position) * u128::from(to);
    let divisor = u128::from(from);
    if !scaled.is_multiple_of(divisor) {
        return Err(
            format!("mixed AAF edit rates: {position} at {from} is fractional at {to}").into(),
        );
    }
    u64::try_from(scaled / divisor).map_err(|_| "AAF position overflow".into())
}

#[derive(Default)]
struct Catalog {
    nested: BTreeSet<Id>,
    mobs: BTreeMap<Id, Mob>,
    streams: BTreeMap<Id, PathBuf>,
}
impl Catalog {
    fn read(file: &mut Container, warnings: &mut Vec<String>) -> Result<(Self, Mob)> {
        let root = Object::read(file, PathBuf::from("/"))?;
        let content = root.child(file, 2)?.child(file, 0x3b03)?;
        let mut data = Self::default();
        let mut compositions = vec![];
        for path in content.children(file, 0x1901)? {
            let info = Object::read(file, path)?;
            let id = info.id(0x4401)?;
            let mob = Mob::read(file, info)?;
            if mob.info.kind == 0x35 {
                let mut sound = false;
                for slot in &mob.slots {
                    sound |= slot.segment.audio()?;
                }
                if !sound {
                    let name = mob.info.name(0x4402)?;
                    let label = if name.trim().is_empty() {
                        mob.info.path.display().to_string()
                    } else {
                        name
                    };
                    warnings.push(format!("Omitted non-audio composition {label}"));
                } else {
                    compositions.push(id);
                }
            }
            if data.mobs.insert(id, mob).is_some() {
                return Err("duplicate AAF mob ID".into());
            }
        }
        if content.has(0x1902) {
            for path in content.children(file, 0x1902)? {
                let essence = Object::read(file, path)?;
                if data
                    .streams
                    .insert(essence.id(0x2701)?, essence.essence_path()?)
                    .is_some()
                {
                    return Err("duplicate essence ID".into());
                }
            }
        }
        let primary = match compositions.as_slice() {
            [] => return Err("missing AAF audio composition".into()),
            [id] => {
                let mob = &data.mobs[id];
                if mob.info.has(0x4408) && mob.usage()? != Some(7) {
                    return Err(
                        "AAF audio composition is not labeled as a top-level timeline".into(),
                    );
                }
                *id
            }
            _ => {
                let mut primary = None;
                for id in compositions {
                    match data.mobs[&id].usage()? {
                        Some(7) if primary.is_none() => primary = Some(id),
                        Some(5 | 8) => {
                            data.nested.insert(id);
                        }
                        _ => {
                            return Err(
                                "multiple AAF audio compositions, export one audio timeline".into(),
                            );
                        }
                    }
                }
                primary.ok_or("multiple AAF audio compositions without a top-level timeline")?
            }
        };
        let composition = data.mobs.remove(&primary).ok_or("unknown composition")?;
        Ok((data, composition))
    }

    // Two direct master slots can select opposite sides of the same
    // embedded recording. Each trim has already been resolved independently.
    // The composition's MonoSourceSlotIDs order determines output order.
    fn paired_pcm(
        &self,
        file: &mut Container,
        refs: &[Object],
        left: &Source<'_>,
        right: &Source<'_>,
    ) -> Result<Channels> {
        let order = match (left.channels, right.channels) {
            (Channels::Side(0), Channels::Side(1)) => Channels::Stereo,
            (Channels::Side(1), Channels::Side(0)) => Channels::Reversed,
            _ => return Err("AAF paired slots need complementary channel selectors".into()),
        };
        let id = left.mob.info.id(0x4401)?;
        if id != right.mob.info.id(0x4401)?
            || !self.streams.contains_key(&id)
            || left.slot_id == 0
            || left.slot_id != right.slot_id
            || left.offset != right.offset
            || left.frames != right.frames
            || left.rate != right.rate
            || left.mob.slots.len() != 1
            || left.mob.slots[0].info.has(0x4804)
        {
            return Err("AAF paired slots require one aligned embedded stereo recording".into());
        }
        let desc = left.mob.info.child(file, 0x4701)?;
        if !desc.plain_stereo_pcm()?
            || desc.frames(0x3002)? != left.mob.slots[0].segment.frames(0x0202)?
        {
            return Err("AAF paired slots require a plain stereo PCM descriptor".into());
        }
        for reference in refs {
            let master = self
                .mobs
                .get(&reference.id(0x1101)?)
                .ok_or("missing AAF master mob")?;
            let slot = &master.slots[*master
                .indices
                .get(&reference.number(0x1102)?)
                .ok_or("missing AAF master slot")?];
            if master.info.kind != 0x36
                || slot.info.has(0x4804)
                || slot.rate()? != left.rate
                || slot.segment.kind != 0x11
                || !slot.segment.has(0x1103)
                || slot.segment.id(0x1101)? != id
                || slot.segment.number(0x1102)? != left.slot_id
            {
                return Err("AAF paired slots must select the stereo file directly".into());
            }
        }
        Ok(order)
    }

    // Master edits address the intermediate slot. File essence starts at zero,
    // regardless of the physical tape history further up the source chain.
    fn resolve(
        &self,
        file: &mut Container,
        clip: &Object,
        part: Slice,
        used: &mut BTreeSet<Id>,
        budget: &mut usize,
    ) -> Result<Vec<Source<'_>>> {
        let Slice {
            mut hz,
            mut frames,
            mut offset,
            mut channels,
            nested: mut allow_nested,
            mut allow_group,
            mut visited,
            depth,
        } = part;
        let mut reference = clip;
        while visited.len() < 64 {
            *budget = budget
                .checked_sub(1)
                .ok_or("too many AAF source references")?;
            if reference.kind != 0x11 {
                return Err(format!(
                    "unsupported AAF audio operation at {}",
                    reference.path.display()
                )
                .into());
            }
            // Expand one group only. Every channel inherits the trim,
            // lower-level permission and visited slots of this composition.
            if allow_group && let Some(mut sides) = reference.mono_group()? {
                if matches!(channels, Channels::Side(_))
                    || (sides.len() > 2 && !matches!(channels, Channels::Whole))
                {
                    return Err("unsupported nested AAF mono group selection".into());
                }
                if matches!(channels, Channels::Reversed) {
                    sides.reverse();
                }
                let mut group = Vec::with_capacity(sides.len());
                for (side, child) in sides.iter().enumerate() {
                    let span = Slice {
                        hz,
                        frames,
                        offset,
                        channels: Channels::Whole,
                        nested: allow_nested,
                        allow_group: false,
                        visited: visited.clone(),
                        depth,
                    };
                    let mut sources = self.resolve(file, child, span, used, budget)?;
                    let [source] = sources.as_mut_slice() else {
                        return Err("nested AAF group requires continuous mono channels".into());
                    };
                    if source.at != 0
                        || source.frames != units(frames, hz, source.rate)?
                        || !matches!(source.channels, Channels::Whole)
                    {
                        return Err("unsupported nested AAF mono side mapping".into());
                    }
                    source.nested_side = Some(NestedChannel {
                        index: side,
                        width: sides.len(),
                        mob: child.id(0x1101)?,
                        slot: child.number(0x1102)?,
                    });
                    group.append(&mut sources);
                }
                return Ok(group);
            }
            channels = channels.follow(reference)?;
            if [0x1202, 0x1204]
                .into_iter()
                .any(|p| reference.has(p) && reference.frames(p).ok() != Some(0))
            {
                return Err("AAF clip fades require a rendered export".into());
            }
            if reference.has(0x1201) {
                offset = offset
                    .checked_add(reference.frames(0x1201)?)
                    .ok_or("AAF source position overflow")?;
            }
            let id = reference.id(0x1101)?;
            let index = reference.number(0x1102)?;
            if !visited.insert((id, index)) {
                return Err("cyclic AAF source reference".into());
            }
            let mob = self.mobs.get(&id).ok_or("missing AAF source mob")?;
            let slot = &mob.slots[*mob.indices.get(&index).ok_or("missing AAF source slot")?];
            // AAF Object Specification 1.1, SourceClip. StartTime and Length
            // use the owning slot's edit units, including on each master hop.
            let next_rate = slot.rate()?;
            offset = units(offset, hz, next_rate)?;
            frames = units(frames, hz, next_rate)?;
            hz = next_rate;
            let available = slot.segment.frames(0x0202)?;
            if offset.checked_add(frames).is_none_or(|end| end > available) {
                return Err("AAF clip exceeds source slot".into());
            }
            match mob.info.kind {
                0x37 => {
                    if slot.segment.kind != 0x11 {
                        return Err("unsupported AAF file source or channel mapping".into());
                    }
                    return Ok(vec![Source {
                        at: 0,
                        nested_side: None,
                        mob,
                        slot_id: index,
                        offset,
                        frames,
                        rate: hz,
                        channels,
                    }]);
                }
                0x35 if allow_nested && self.nested.contains(&id) => {
                    used.insert(id);
                    allow_nested = mob.usage()? == Some(8);
                    if slot.segment.kind == 0x0f {
                        if depth >= 8 {
                            return Err("nested AAF sequence limit reached".into());
                        }
                        let mut pos = 0u64;
                        let mut clips = Vec::new();
                        for path in slot.segment.children(file, 0x1001)? {
                            *budget = budget
                                .checked_sub(1)
                                .ok_or("too many nested AAF components")?;
                            let child = Object::read(file, path)?;
                            if !child.audio()? || !matches!(child.kind, 0x09 | 0x11) {
                                return Err("unsupported nested AAF operation".into());
                            }
                            let next = pos
                                .checked_add(child.frames(0x0202)?)
                                .ok_or("nested AAF duration overflow")?;
                            let start = offset.max(pos);
                            let end = (offset + frames).min(next);
                            if start < end && child.kind == 0x11 {
                                let inside = Slice {
                                    hz,
                                    frames: end - start,
                                    offset: start - pos,
                                    channels,
                                    nested: allow_nested,
                                    allow_group,
                                    visited: visited.clone(),
                                    depth: depth + 1,
                                };
                                let mut events =
                                    self.resolve(file, &child, inside, used, budget)?;
                                for event in &mut events {
                                    event.at = event
                                        .at
                                        .checked_add(units(start - offset, hz, event.rate)?)
                                        .ok_or("nested AAF position overflow")?;
                                }
                                clips.append(&mut events);
                            }
                            pos = next;
                        }
                        if pos != available {
                            return Err("nested AAF sequence duration mismatch".into());
                        }
                        return Ok(clips);
                    }
                    if slot.segment.kind != 0x11 {
                        return Err("unsupported nested AAF segment".into());
                    }
                    reference = &slot.segment;
                }
                0x36 => {
                    allow_nested = false;
                    allow_group = false;
                    reference = &slot.segment;
                }
                _ => return Err("unsupported nested AAF reference".into()),
            }
        }
        Err("AAF source chain exceeds 64 references".into())
    }
}

/// Lists are parallel, in the order given by MonoSourceSlotIDs. Output
/// tracks are one-based so they can be located even when names repeat.
#[derive(serde::Serialize)]
struct SplitEdit {
    composition_slot: u32,
    source_mob_id_le: Id,
    source_slots: Vec<u32>,
    output_tracks: Vec<usize>,
    start: u64,
}

pub(super) fn import(
    info: &Path,
    media: &Path,
    root: &Path,
    options: crate::AafOptions,
) -> Result<Session> {
    let target = options.rate;
    if target.is_some_and(|n| !(8_000..=192_000).contains(&n)) {
        return Err("choose an AAF project rate from 8000 to 192000 Hz".into());
    }
    let source = root.join("Source.aaf");
    let mut copy = File::create_new(&source)?;
    io::copy(&mut File::open(info)?, &mut copy)?;
    copy.sync_all()?;
    drop(copy);
    let mut file = cfb::open(&source)?;
    let mut warnings = vec![];
    let (catalog, composition) = Catalog::read(&mut file, &mut warnings)?;
    let mut files = Materializer {
        root,
        media,
        assets: vec![],
        origins: BTreeMap::new(),
        shared: BTreeMap::new(),
    };
    let mut resolved = BTreeMap::new();
    let mut reversed = BTreeMap::new();
    let mut regions = BTreeMap::new();
    let mut region_budget = 1u64 << 30;
    let mut budget = 1_000_000;
    let mut used = BTreeSet::new();
    let mut tracks = vec![];
    let mut splits = vec![];
    let mut rate = target;
    // Leading tracks may contain only fillers and tell us no media rate.
    let mut ends = vec![];
    for slot in composition.slots {
        let mut name = slot.info.name(0x4802)?;
        if name.trim().is_empty() {
            name = format!("Slot {}", slot.info.number(0x4801)?)
        }
        if !slot.segment.audio()? {
            warnings.push(format!("Omitted non-audio slot {name}"));
            continue;
        }
        let physical = slot
            .info
            .has(0x4804)
            .then(|| slot.info.number(0x4804))
            .transpose()?;
        let mut has_mono = false;
        let hz = slot.rate()?;
        let mut track = Track {
            props: Default::default(),
            frozen: None,
            take: None,
            routing: Default::default(),
            gain_points: Default::default(),
            mute_points: Default::default(),
            input: None,
            origin: None,
            pan_points: Default::default(),
            inserts: vec![],
            midi: None,
            name,
            gain: 1.,
            balance: 0.,
            pan: None,
            mute: false,
            clips: vec![],
        };
        let mut split_tracks = Vec::new();
        let mut split_width = None;
        let declared = slot.segment.frames(0x0202)?;
        let parts = if slot.segment.kind == 0x0f {
            slot.segment.children(&mut file, 0x1001)?
        } else {
            vec![slot.segment.path]
        };
        let mut start = 0u64;
        for path in parts {
            let part = Object::read(&mut file, path)?;
            let frames = part.frames(0x0202)?;
            if !part.audio()? {
                return Err("non-audio component in AAF audio sequence".into());
            }
            if part.kind != 0x09 {
                if frames == 0 {
                    return Err("empty AAF edit".into());
                }
                let group = part.mono_group()?;
                let references = group.as_deref().unwrap_or(std::slice::from_ref(&part));
                let mut recordings = BTreeSet::new();
                let mut filenames = BTreeSet::new();
                let part_span = Slice {
                    hz,
                    frames,
                    offset: 0,
                    channels: Channels::Whole,
                    // A group can address nested mono slots. Each side still
                    // has to resolve to one continuous recording below.
                    nested: true,
                    allow_group: group.is_none(),
                    visited: BTreeSet::new(),
                    depth: 0,
                };
                let mut first = None;
                let mut selected = None;
                for (side, reference) in references.iter().enumerate() {
                    let mut sources = catalog.resolve(
                        &mut file,
                        reference,
                        part_span.clone(),
                        &mut used,
                        &mut budget,
                    )?;
                    if group.is_some()
                        && (sources.len() != 1
                            || sources[0].at != 0
                            || sources[0].frames != units(frames, hz, sources[0].rate)?)
                    {
                        return Err("mono slot channel selection requires continuous edits".into());
                    }
                    // Only a two-slot group with an explicit selector on
                    // the first side can become a single shared stereo edit.
                    let (side, grouped) = if let Some(left) = selected.take() {
                        sources[0].channels =
                            catalog.paired_pcm(&mut file, references, &left, &sources[0])?;
                        (0, false)
                    } else if references.len() == 2
                        && side == 0
                        && matches!(sources[0].channels, Channels::Side(_))
                    {
                        selected = sources.pop();
                        continue;
                    } else {
                        (side, group.is_some())
                    };
                    let inner = sources
                        .iter()
                        .filter_map(|s| s.nested_side.as_ref())
                        .find(|side| side.width > 2);
                    let width = inner.map_or(references.len(), |side| side.width);
                    let wide = width > 2;
                    let width = if wide { width } else { 1 };
                    if *split_width.get_or_insert(width) != width {
                        return Err("inconsistent AAF mono group width within one track".into());
                    }
                    if wide && split_tracks.is_empty() {
                        if !options.split_mono {
                            return Err(crate::Trouble::SplitAaf.into());
                        }
                        for channel in 1..=width {
                            let mut output = track.clone();
                            output.name = format!("{} · ch {channel}", track.name);
                            output.mute = true;
                            split_tracks.push(output);
                        }
                        warnings.push(format!("Split {} into {width} numbered mono tracks in source channel order. Each starts muted and centered. Set routing and pan before unmuting.",track.name));
                    }
                    if wide && side == 0 {
                        let project_rate = rate.unwrap_or(sources[0].rate);
                        let first_frame = units(start, hz, project_rate)?;
                        let mut report = |mob, slots, at| -> Result<()> {
                            splits.push(SplitEdit {
                                composition_slot: slot.info.number(0x4801)?,
                                source_mob_id_le: mob,
                                source_slots: slots,
                                output_tracks: (1..=width).map(|n| tracks.len() + n).collect(),
                                start: first_frame
                                    .checked_add(at)
                                    .ok_or("AAF split position overflow")?,
                            });
                            Ok(())
                        };
                        if inner.is_some() {
                            // The resolver emits no sources for filler. Preserve the
                            // gap only when every channel in an edit shares both edges.
                            let limit = units(frames, hz, project_rate)?;
                            let mut previous_end = 0;
                            for event in sources.chunks(width) {
                                let first = event[0]
                                    .nested_side
                                    .as_ref()
                                    .ok_or("mixed nested AAF split")?;
                                let at = units(event[0].at, event[0].rate, project_rate)?;
                                let length = units(event[0].frames, event[0].rate, project_rate)?;
                                let mut slots = Vec::with_capacity(width);
                                for (i, source) in event.iter().enumerate() {
                                    let channel = source
                                        .nested_side
                                        .as_ref()
                                        .ok_or("missing nested AAF split channel")?;
                                    if channel.index != i
                                        || channel.width != width
                                        || channel.mob != first.mob
                                        || units(source.at, source.rate, project_rate)? != at
                                        || units(source.frames, source.rate, project_rate)?
                                            != length
                                    {
                                        return Err("partial or mixed nested AAF split".into());
                                    }
                                    slots.push(channel.slot);
                                }
                                if slots.len() != width || length == 0 {
                                    return Err("incomplete nested AAF split".into());
                                }
                                previous_end = at
                                    .checked_add(length)
                                    .filter(|&end| at >= previous_end && end <= limit)
                                    .ok_or("overlapping or out-of-bounds nested AAF split")?;
                                report(first.mob, slots, at)?;
                            }
                        } else {
                            let slots = references
                                .iter()
                                .map(|r| r.number(0x1102))
                                .collect::<Result<_>>()?;
                            report(part.id(0x1101)?, slots, 0)?;
                        }
                    }
                    let mut nested_left = None;
                    for Source {
                        at,
                        nested_side,
                        mob,
                        slot_id,
                        offset,
                        frames,
                        rate: media_rate,
                        channels,
                    } in sources
                    {
                        let project_rate = *rate.get_or_insert(media_rate);
                        if media_rate != project_rate && target.is_none() {
                            return Err(crate::Trouble::MixedRates(project_rate).into());
                        }
                        let at = units(at, media_rate, project_rate)?;
                        let offset = units(offset, media_rate, project_rate)?;
                        let frames = units(frames, media_rate, project_rate)?;
                        let id = mob.info.id(0x4401)?;
                        let key = (id, slot_id);
                        let (original, index) = match resolved.get(&key) {
                            Some(&index) => index,
                            None => {
                                let original = files.extract(
                                    &mut file,
                                    mob,
                                    slot_id,
                                    catalog.streams.get(&id),
                                    media_rate,
                                )?;
                                let index = if project_rate == media_rate {
                                    original
                                } else {
                                    let converted =
                                        files.resampled(original, media_rate, project_rate)?;
                                    warnings.push(format!("Converted {} from {media_rate} Hz to {project_rate} Hz in {}. Original kept.",files.assets[original].path.display(),files.assets[converted].path.display()));
                                    converted
                                };
                                resolved.insert(key, (original, index));
                                (original, index)
                            }
                        };
                        if wide {
                            // Each edit needs distinct channel recordings. The
                            // same sources may be reused after a cut.
                            if nested_side.as_ref().is_some_and(|c| c.index == 0) {
                                recordings.clear();
                                filenames.clear();
                            }
                            let source = &files.assets[original];
                            if mob.slots.len() != 1
                                || slot_id == 0
                                || source.channels != 1
                                || !matches!(channels, Channels::Whole)
                                || !recordings.insert(id)
                                || source
                                    .linked_name
                                    .as_ref()
                                    .is_some_and(|n| !filenames.insert(n.to_lowercase()))
                            {
                                return Err(
                                    "wide AAF groups require distinct single-slot mono recordings"
                                        .into(),
                                );
                            }
                        }
                        let side = nested_side.as_ref().map_or(side, |c| c.index);
                        if !wide && nested_side.is_some() {
                            let current = &files.assets[original];
                            if side == 0 {
                                nested_left = Some(original);
                            } else {
                                let previous = nested_left
                                    .take()
                                    .ok_or("missing nested AAF left channel")?;
                                let left = &files.assets[previous];
                                if original == previous
                                    || (left.mob_id_le != current.mob_id_le
                                        && left.linked_name.is_some()
                                        && left.linked_name == current.linked_name)
                                {
                                    return Err(
                                        "nested AAF pair requires distinct recordings".into()
                                    );
                                }
                            }
                        }
                        let channel = channels.select(files.assets[index].channels)?;
                        let index = if matches!(channels, Channels::Reversed) {
                            match reversed.entry(index) {
                                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                                std::collections::btree_map::Entry::Vacant(entry) => {
                                    let new = files.swapped(index)?;
                                    warnings.push(format!("Reversed stereo channels in {}. Original retained beside the swapped WAV.",files.assets[new].path.display()));
                                    *entry.insert(new)
                                }
                            }
                        } else {
                            index
                        };
                        let asset = &files.assets[index];
                        if grouped || nested_side.is_some() {
                            if asset.channels != 1 || channel.is_some() {
                                return Err(
                                    "mono slot channel selection requires mono recordings".into()
                                );
                            }
                        } else {
                            has_mono |= asset.channels == 1 || channel.is_some();
                        }
                        if frames == 0
                            || offset.checked_add(frames).is_none_or(|n| n > asset.frames)
                        {
                            return Err("AAF clip outside audio data".into());
                        }
                        if !wide && side == 1 {
                            let left = track
                                .clips
                                .last_mut()
                                .ok_or("missing left mono recording")?;
                            if left.frames != frames || left.media == asset.path {
                                return Err("mono slot channel selection requires distinct recordings of equal edit length".into());
                            }
                            let mut right = asset.path.clone();
                            if left.offset != offset {
                                let mut region = |index, from| -> Result<PathBuf> {
                                    use std::collections::btree_map::Entry;
                                    let key = (index, from, frames);
                                    let entry = match regions.entry(key) {
                                        Entry::Occupied(e) => e.into_mut(),
                                        Entry::Vacant(e) => e.insert(files.region(
                                            index,
                                            from,
                                            frames,
                                            &mut region_budget,
                                        )?),
                                    };
                                    Ok(entry.clone())
                                };
                                left.media =
                                    region(first.ok_or("missing left AAF asset")?, left.offset)?;
                                right = region(index, offset)?;
                                warnings.push(format!("Aligned separate mono offsets {} and {offset} on {} at frame {}. The clip uses trimmed copies without handles. Both original recordings are retained.",left.offset,track.name,left.start));
                                left.offset = 0;
                            }
                            left.right = Some(brotools_engine::Side {
                                media: right,
                                sha256: None,
                            });
                            continue;
                        }
                        first = Some(index);
                        let output = if wide {
                            &mut split_tracks[side]
                        } else {
                            &mut track
                        };
                        output.clips.push(Clip {
                            muted: false,
                            sha256: None,
                            media: asset.path.clone(),
                            right: None,
                            start: units(start, hz, project_rate)?
                                .checked_add(at)
                                .ok_or("AAF event position overflow")?,
                            offset,
                            frames,
                            gain: 1.,
                            fades: None,
                            props: Box::new(ClipProps {
                                channel,
                                ..Default::default()
                            }),
                        });
                    }
                }
            }
            start = start.checked_add(frames).ok_or("AAF timeline overflow")?;
        }
        if declared != start {
            if declared != 0 {
                return Err(format!("AAF sequence duration mismatch in {}", track.name).into());
            }
            warnings.push(format!(
                "Used component lengths for zero-length sequence {}",
                track.name
            ));
        }
        if has_mono {
            let detail = physical.map_or_else(String::new, |n| format!(" (physical track {n})"));
            warnings.push(format!("{}{} contains mono audio centered in both outputs. Check split stereo pairs and pan before mixing.",track.name,detail));
        }
        ends.push((start, hz));
        if split_tracks.is_empty() {
            tracks.push(track);
        } else {
            tracks.extend(split_tracks);
        }
    }
    if used != catalog.nested {
        return Err("multiple AAF audio compositions, disconnected timeline".into());
    }
    for id in used {
        let name = catalog.mobs[&id].info.name(0x4402)?;
        warnings.push(format!("Flattened referenced clips from nested composition {name}. Unreferenced material remains in Source.aaf."));
    }
    if resolved.is_empty() {
        return Err("no playable AAF audio events".into());
    }
    let sample_rate = rate.ok_or("no audio rate")?;
    let mut end = 0;
    for (length, hz) in ends {
        end = end.max(units(length, hz, sample_rate)?);
    }
    let mut session = Session {
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        version: 1,
        sample_rate,
        locations: vec![],
        minimum_frames: Some(end),
        tracks,
    };
    session.bind_media(&root.join("Session.brotools"))?;
    if files
        .assets
        .iter()
        .any(|asset| asset.physical_track.is_some())
    {
        warnings.push("Shared stereo stems contain samples only. Recording metadata remains in Source.aaf for embedded audio or in the retained shared_wave file for linked audio.".into());
    }
    let report = serde_json::json!({
        "composition":composition.info.name(0x4402)?,
        "limitations":"Audio assembly only. Unity mix. No automation, effects, plug-in state, routing, pan, timecode, markers or alternate takes applied. Original retained in Source.aaf.",
        "warnings":warnings,"assets":files.assets,"timeline":session,"split_mono_edits":splits
    });
    serde_json::to_writer_pretty(File::create_new(root.join("Import.json"))?, &report)?;
    Ok(session)
}
