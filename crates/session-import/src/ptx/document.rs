//! Field decoding for the records Bro Tools understands. No conversion here.
use super::{
    container::{Block, Container, Cursor},
    gain, looks,
    mixer::{BYPASS, Mixer, TAG},
};
use brotools_engine::Result;
use serde::Serialize;
use std::collections::BTreeSet;

/// Musical positions set this bit and count from TICK_ORIGIN.
const MUSICAL: u64 = 1 << 62;
pub(super) const TICK_ORIGIN: u64 = 1_000_000_000_000;
pub(super) const TICKS_PER_QUARTER: u64 = 960_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Position {
    Samples(u64),
    Ticks(i64),
}
impl Position {
    pub fn decode(raw: u64) -> Result<Self> {
        if raw & MUSICAL != 0 {
            Ok(Self::Ticks(musical(raw & !MUSICAL)?))
        } else if raw >> 60 == 0 {
            Ok(Self::Samples(raw))
        } else {
            Err("unrecognized session timebase".into())
        }
    }
    pub fn encode(self) -> Option<u64> {
        match self {
            Self::Samples(n) => (n >> 60 == 0).then_some(n),
            Self::Ticks(n) => {
                let raw = TICK_ORIGIN.checked_add_signed(n)?;
                (raw < MUSICAL).then_some(raw | MUSICAL)
            }
        }
    }
}
pub(super) fn musical(raw: u64) -> Result<i64> {
    i64::try_from(raw)
        .ok()
        .and_then(|n| n.checked_sub(TICK_ORIGIN as i64))
        .ok_or_else(|| "musical position overflow".into())
}

pub(super) struct Media {
    pub name: String,
    pub rate: u32,
    pub channels: u8,
    pub frames: u64,
}
pub(super) struct AudioClip {
    pub name: String,
    pub offset: u64,
    pub frames: u64,
    pub media: usize,
    pub channel: u32,
    pub gain: gain::Named,
}
pub(super) struct MidiClip {
    pub name: String,
    pub offset: i64,
    pub ticks: u64,
    pub chunk: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FadeKind {
    Cross,
    Out,
    In,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Fade {
    pub kind: FadeKind,
    /// Raw curve identifier. Meaning is not established by the test corpus.
    pub curve: u8,
    pub length: u64,
    /// Samples between the start of the ramp and its placement anchor.
    pub before: u64,
}
#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub index: usize,
    pub fade: bool,
    pub muted: bool,
    pub at: Position,
    /// The number of its color.
    pub color: i16,
}
pub(super) struct Playlist {
    pub name: String,
    pub events: Vec<Placement>,
}
pub(super) struct TrackRow {
    pub name: String,
    pub channels: Vec<usize>,
}
#[derive(Clone, Copy)]
pub(super) struct Note {
    pub at: i64,
    pub ticks: u64,
    pub key: u8,
    pub velocity: u8,
    pub release: u8,
}
/// A move of the sustain pedal or the modulation wheel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Control {
    pub at: i64,
    pub number: u8,
    pub value: u8,
}
/// What an earlier version did not read.
#[derive(Clone, Copy, Default)]
pub(crate) struct Unread {
    pub controllers: bool,
    pub comments: bool,
    pub folders: bool,
    pub colors: bool,
    pub groups: bool,
    /// The bypass of plug-ins, where it moves.
    pub bypasses: bool,
    /// The other controls of plug-ins, where they move.
    pub moves: bool,
    /// Master Faders as such.
    pub masters: bool,
}
/// The moves of a chunk of notes in time, and what is left out: other controllers by their
/// numbers, and None for anything else.
#[derive(Clone, Default)]
pub(super) struct Controls {
    pub moves: Vec<Control>,
    pub odd: BTreeSet<Option<u32>>,
}
/// The controllers that real sessions have: the modulation wheel and the sustain pedal.
pub(super) const CONTROLS: [u8; 2] = [1, 64];
#[derive(Clone, Copy, Debug)]
pub(super) struct Tempo {
    pub at: i64,
    pub bpm: f64,
}
pub(super) struct Marker {
    pub number: u32,
    pub name: String,
    pub at: Position,
}
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct PluginRef {
    pub name: String,
    pub manufacturer: String,
    pub product: String,
    pub variant: String,
    pub bundle: String,
}

pub(super) struct Document {
    pub rate: u32,
    pub media: Vec<Media>,
    pub clips: Vec<AudioClip>,
    pub midi_clips: Vec<MidiClip>,
    pub fades: Vec<Fade>,
    pub playlists: Vec<Playlist>,
    pub midi_playlists: Vec<Playlist>,
    pub tracks: Vec<TrackRow>,
    pub notes: Vec<Vec<Note>>,
    /// What belongs to the same notes.
    pub controls: Vec<Controls>,
    pub tempos: Vec<Tempo>,
    /// Original sample of a verified first tempo, even if MIDI starts earlier.
    pub first_tempo_sample: u64,
    /// Sample of the first bar when the signed musical positions can be rebased.
    pub song_start: u64,
    pub markers: Vec<Marker>,
    pub gains: bool,
    /// The list of clip gain, as far as clips name its entries.
    pub levels: gain::Levels,
    pub plugins: Vec<PluginRef>,
    /// The reason when the mixer could not be read. Edits still open.
    pub mixer: std::result::Result<Option<Mixer>, String>,
    /// The MIDI playlist that shows the tempo. It is the first one, unless the
    /// document was made from another one in which that has moved.
    pub conductor: usize,
}

impl Document {
    pub fn song_tick(&self) -> i64 {
        if self.song_start == 0 {
            0
        } else {
            self.tempos[0].at
        }
    }

    pub fn decode(raw: &[u8]) -> Result<Self> {
        let c = Container::parse(raw)?;
        let format = c.top(0x1028)?.ok_or("session lacks a format record")?;
        let mut format = c.read(format);
        format.skip(2)?;
        let rate = format.u32()?;
        if !(8_000..=768_000).contains(&rate) {
            return Err(format!("implausible session rate {rate}").into());
        }
        // Inserts point into the plug-in table, so a damaged one costs the mixer
        // and never the edits.
        let (plugins, mixer) = match rows(&c, 0x1018, 0x1017, plugin) {
            Ok(list) => (list, Mixer::decode(&c).map_err(|e| e.to_string())),
            Err(e) => (vec![], Err(e.to_string())),
        };
        let clips = rows(&c, 0x262a, 0x2629, audio_clip)?;
        let playlists = rows(&c, 0x1054, 0x1052, |c, b| playlist(c, b, 0x1050))?;
        let tracks = rows(&c, 0x1015, 0x1014, track)?;
        let (notes, controls) = notes(&c)?;
        let midi_playlists = rows(&c, 0x1058, 0x1057, |c, b| playlist(c, b, 0x1056))?;
        let (tempos, first_tempo_sample) = tempos(&c, rate)?;
        let mut song_start = first_tempo_sample;
        // Native event ticks cannot be negative. Keep the absolute clock if any
        // playlist starts before bar one, so a pickup stays audible.
        if song_start != 0
            && midi_playlists
                .iter()
                .flat_map(|p| &p.events)
                .any(|e| !matches!(e.at, Position::Ticks(tick) if tick >= tempos[0].at))
        {
            song_start = 0;
        }
        let doc = Self {
            rate,
            media: media(&c)?,
            gains: gain::any(&c),
            levels: gain::list(&c, &clips, &playlists, &tracks),
            clips,
            midi_clips: rows(&c, 0x2634, 0x2633, midi_clip)?,
            fades: rows(&c, 0x2630, 0x262f, fade)?,
            playlists,
            midi_playlists,
            tracks,
            notes,
            controls,
            tempos,
            first_tempo_sample,
            song_start,
            markers: markers(&c)?,
            plugins,
            mixer,
            conductor: 0,
        };
        doc.check()?;
        Ok(doc)
    }
    /// The same as an earlier version read it.
    pub fn read_before(mut self, unread: Unread) -> Self {
        if unread.controllers {
            self.controls.fill(Controls::default());
        }
        if let Ok(Some(mixer)) = &mut self.mixer {
            let looks = mixer.strips.iter_mut().map(|s| &mut s.look);
            for look in looks {
                if unread.comments {
                    look.comments.clear();
                }
                look.color = look.color.filter(|_| !unread.colors);
            }
            if unread.folders {
                mixer.folders.clear();
            }
            if unread.groups {
                (mixer.groups, mixer.ungrouped) = (None, None);
            }
            mixer.unled = unread.masters;
            // What is odd stays as it is, and is told.
            let slots = mixer.strips.iter_mut().flat_map(|s| &mut s.inserts);
            for (id, lane) in slots.flat_map(|s| &mut s.controls) {
                let unread = match id.as_str() {
                    BYPASS => unread.bypasses,
                    _ => unread.moves,
                };
                lane.odd |= unread && lane.moves();
            }
        }
        if unread.colors {
            let events = self.playlists.iter_mut().flat_map(|p| &mut p.events);
            events.for_each(|e| e.color = looks::NONE);
        }
        self
    }
    /// The MIDI tracks on which controllers show.
    pub fn controlled(&self) -> Vec<String> {
        let shows = |e: &Placement| {
            let clip = &self.midi_clips[e.index];
            let window = clip.offset..clip.offset.saturating_add_unsigned(clip.ticks);
            let mut moves = self.controls[clip.chunk].moves.iter();
            moves.any(|c| window.contains(&c.at))
        };
        let all = self.midi_playlists.iter();
        let all = all.filter(|l| l.events.iter().any(shows));
        all.map(|l| l.name.clone()).collect()
    }
    /// Every cross-reference must resolve before any edit is trusted.
    fn check(&self) -> Result<()> {
        for clip in &self.clips {
            let media = self
                .media
                .get(clip.media)
                .ok_or_else(|| format!("clip {} references unknown audio", clip.name))?;
            if clip.channel >= u32::from(media.channels)
                || clip
                    .offset
                    .checked_add(clip.frames)
                    .is_none_or(|n| n > media.frames)
            {
                return Err(format!("clip {} exceeds its source audio", clip.name).into());
            }
        }
        for clip in &self.midi_clips {
            if clip.chunk >= self.notes.len() {
                return Err(format!("MIDI clip {} references unknown notes", clip.name).into());
            }
        }
        for (lists, clips) in [
            (&self.playlists, self.clips.len()),
            (&self.midi_playlists, self.midi_clips.len()),
        ] {
            for list in lists {
                for e in &list.events {
                    let limit = if e.fade { self.fades.len() } else { clips };
                    if e.index >= limit {
                        return Err(
                            format!("playlist {} references an unknown clip", list.name).into()
                        );
                    }
                }
            }
        }
        for t in &self.tracks {
            if t.channels.iter().any(|&n| n >= self.playlists.len()) {
                return Err(format!("track {} references an unknown playlist", t.name).into());
            }
        }
        Ok(())
    }
}

fn rows<T>(
    c: &Container,
    list: u16,
    item: u16,
    read: impl Fn(&Container, &Block) -> Result<T>,
) -> Result<Vec<T>> {
    let Some(list) = c.top(list)? else {
        return Ok(vec![]);
    };
    c.list(list, item)?
        .into_iter()
        .map(|b| read(c, b))
        .collect()
}

fn media(c: &Container) -> Result<Vec<Media>> {
    let Some(list) = c.top(0x1004)? else {
        return Ok(vec![]);
    };
    let mut tables = list.of(0x103a);
    let table = tables.next().ok_or("session lacks audio names")?;
    // Sessions often carry a second, empty table. Names in it have no known role.
    for extra in tables {
        if c.read(extra).u32()? != 0 {
            return Err("session repeats its audio names".into());
        }
    }
    let mut r = c.read(table);
    let count = r.u32()?;
    let mut names = Vec::new();
    for _ in 0..count {
        let kind = r.u8()?;
        r.skip(4)?;
        let name = r.text()?;
        r.skip(4)?;
        // Other kinds describe volumes and folders.
        if kind == 2 {
            names.push(name);
        }
    }
    let records = c.list(list, 0x1003)?;
    if records.len() != names.len() {
        return Err("audio names and audio records disagree".into());
    }
    records
        .into_iter()
        .zip(names)
        .map(|(record, name)| {
            let mut r = c.read(record.only(0x1001)?);
            let rate = r.u32()?;
            let channels = r.u8()?;
            r.skip(1)?;
            Ok(Media {
                name,
                rate,
                channels,
                frames: r.u64()?,
            })
        })
        .collect()
}

/// Name, then source offset and length with widths packed into nibbles.
fn span(r: &mut Cursor) -> Result<(String, u64, u64)> {
    let name = r.text()?;
    let widths: [u8; 5] = r.take(5)?.try_into()?;
    let offset = r.uint(usize::from(widths[1] >> 4))?;
    let length = r.uint(usize::from(widths[2] >> 4))?;
    Ok((name, offset, length))
}
fn audio_clip(c: &Container, b: &Block) -> Result<AudioClip> {
    let core = b.only(0x2628)?;
    let (name, offset, frames) = span(&mut c.read(core))?;
    let mut tail = c.after(b, core);
    Ok(AudioClip {
        name,
        offset,
        frames,
        media: tail.u32()? as usize,
        channel: tail.u32()?,
        gain: gain::named(c, core),
    })
}
fn midi_clip(c: &Container, b: &Block) -> Result<MidiClip> {
    let core = b.only(0x2628)?;
    let (name, offset, ticks) = span(&mut c.read(core))?;
    Ok(MidiClip {
        name,
        offset: musical(offset)?,
        ticks,
        chunk: c.after(b, core).u32()? as usize,
    })
}
fn fade(c: &Container, b: &Block) -> Result<Fade> {
    let mut r = c.read(b);
    r.skip(4)?;
    let widths: [u8; 4] = r.take(4)?.try_into()?;
    if widths[2] != 0 || widths[3] != 0 {
        return Err("unsupported fade record".into());
    }
    let before = r.uint(usize::from(widths[1] & 15))?;
    let length = r.uint(usize::from(widths[1] >> 4))?;
    let kind = match r.u8()? {
        1 => FadeKind::Cross,
        2 => FadeKind::Out,
        3 => FadeKind::In,
        other => return Err(format!("unknown fade type {other}").into()),
    };
    let consistent = match kind {
        FadeKind::In => before == 0,
        FadeKind::Out => before == length,
        FadeKind::Cross => before <= length,
    };
    if !consistent {
        return Err("inconsistent fade geometry".into());
    }
    Ok(Fade {
        kind,
        length,
        before,
        curve: r.u8()?,
    })
}
fn playlist(c: &Container, b: &Block, item: u16) -> Result<Playlist> {
    let mut r = c.read(b);
    let name = r.text()?;
    let count = r.u32()? as usize;
    let rows = b.of(item).collect::<Vec<_>>();
    if rows.len() != count {
        return Err(format!("playlist {name} has an unexpected event count").into());
    }
    let events = rows
        .into_iter()
        .map(|row| {
            let core = row.only(0x104f)?;
            let mut r = c.read(core);
            r.skip(2)?;
            let index = r.u32()? as usize;
            r.skip(1)?;
            let at = Position::decode(r.u64()?)?;
            r.skip(1)?;
            let color = r.u16()?.cast_signed();
            // MIDI rows end with the core record and carry no fade or mute state.
            let (fade, muted) = if item == 0x1050 {
                let mut flags = c.after(row, core);
                match (flags.u8()?, flags.u8()?) {
                    (kind @ 0..=1, active @ 0..=1) => (kind == 1, active == 0),
                    _ => return Err(format!("playlist {name} has an unknown event type").into()),
                }
            } else {
                (false, false)
            };
            Ok(Placement {
                index,
                at,
                fade,
                muted,
                color,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Playlist { name, events })
}
fn track(c: &Container, b: &Block) -> Result<TrackRow> {
    let mut r = c.read(b);
    let name = r.text()?;
    r.skip(1)?;
    let count = r.u32()?;
    if count > 64 {
        return Err(format!("implausible channel count on {name}").into());
    }
    let channels = (0..count)
        .map(|_| Ok(usize::from(r.u16()?)))
        .collect::<Result<_>>()?;
    Ok(TrackRow { name, channels })
}

const NOTE_BYTES: usize = 35;
/// The notes of each clip, and the controllers with them.
type Sheets = (Vec<Vec<Note>>, Vec<Controls>);
fn notes(c: &Container) -> Result<Sheets> {
    let Some(block) = c.top(0x2000)? else {
        return Ok(Default::default());
    };
    let mut r = c.read(block);
    let count = r.u32()?;
    let (mut chunks, mut moves) = (Vec::new(), Vec::new());
    for _ in 0..count {
        if r.take(6)? != b"MdChun" {
            return Err("unrecognized MIDI chunk".into());
        }
        let chunk_version = r.u16()?;
        let size = r.u32()? as usize;
        let mut chunk = Cursor::new(r.take(size)?);
        if chunk.take(5)? != b"MdNLB" {
            return Err("unrecognized MIDI note list".into());
        }
        let list_version = chunk.u16()?;
        let size = chunk.u32()? as usize;
        let behind = chunk.rest();
        let count = chunk.u32()? as usize;
        if count > chunk.rest().len() / NOTE_BYTES {
            return Err("truncated MIDI note list".into());
        }
        // Behind the notes is how each was played. Only generated ones lack that and a size.
        moves.push(match size {
            0 if behind.len() == 4 + NOTE_BYTES * count => Controls::default(),
            n if n == 22 + (NOTE_BYTES + 12) * count => {
                controls(behind.get(size..).unwrap_or_default())
            }
            _ => controls(&[]),
        });
        let mut list = Vec::with_capacity(count);
        for _ in 0..count {
            let mut n = Cursor::new(chunk.take(NOTE_BYTES)?);
            let Position::Ticks(at) = Position::decode(n.u64()?)? else {
                return Err("sample-based MIDI notes are unsupported".into());
            };
            let key = n.u8()?;
            let ticks = n.u64()? & !MUSICAL;
            let velocity = n.u8()?;
            if key > 127 || velocity > 127 || ticks >> 48 != 0 {
                return Err("invalid MIDI note".into());
            }
            list.push(Note {
                at,
                ticks,
                key,
                velocity,
                // Only the layout used by our writer identifies this byte.
                release: match (chunk_version, list_version) {
                    (1, 3) => n.u8()?,
                    _ => 0,
                },
            });
        }
        // Clips look up their window by attack position.
        list.sort_by_key(|n| n.at);
        chunks.push(list);
    }
    Ok((chunks, moves))
}
/// The lists of controllers that follow the notes, each with its own name, version and
/// size. Those that are not known or do not add up are left out on their own.
fn controls(data: &[u8]) -> Controls {
    fn framed<'a>(r: &mut Cursor<'a>, name: &[u8]) -> Result<Cursor<'a>> {
        if r.take(name.len())? != name {
            return Err("unrecognized list of controllers".into());
        }
        let size = r.u32()? as usize;
        Ok(Cursor::new(r.take(size)?))
    }
    let list = |mut list: Cursor, out: &mut Controls| -> Result<()> {
        let mut kind = framed(&mut list, b"Mdss\x01\0")?;
        let (sort, n) = (kind.u8()?, kind.u32()?);
        let number = CONTROLS.into_iter().find(|c| u32::from(*c) == n);
        let Some(number) = number.filter(|_| sort == 2) else {
            out.odd.insert((sort == 2).then_some(n));
            return Ok(());
        };
        let mut rows = framed(&mut list, b"MdCD\x01\0")?;
        let mut own = Vec::new();
        for _ in 0..rows.u32()? {
            let (at, value) = (Position::decode(rows.u64()?)?, rows.u32()?);
            let (Position::Ticks(at), Ok(value @ 0..=127)) = (at, u8::try_from(value)) else {
                return Err("unknown move of a controller".into());
            };
            own.push(Control { at, number, value });
        }
        if [kind.rest(), rows.rest(), list.rest()].concat().is_empty() {
            out.moves.extend(own);
            return Ok(());
        }
        Err("a list of controllers does not add up".into())
    };
    let mut out = Controls::default();
    let mut r = Cursor::new(data);
    let mut all = || -> Result<()> {
        for _ in 0..r.u32()? {
            let own = framed(&mut r, b"MdCDS\x02\0")?;
            if list(own, &mut out).is_err() {
                out.odd.insert(None);
            }
        }
        // All real ones end like this, with a number of their own.
        let end = framed(&mut r, b"MdES\x01\0")?;
        let end = end.rest() == b"MdTEL\x01\0\x04\0\0\0\0\0\0\0";
        let end = end && r.take(8)? == [0, 0, 0, 0, TAG as u8, 0, 0, 0];
        r.skip(8)?;
        match end && r.rest() == [1] {
            true => Ok(()),
            false => Err("more than the lists of controllers".into()),
        }
    };
    if all().is_err() {
        out.odd.insert(None);
    }
    out.moves.sort_by_key(|c| c.at);
    out
}
fn tempos(c: &Container, rate: u32) -> Result<(Vec<Tempo>, u64)> {
    let Some(block) = c.top(0x2028)? else {
        return Ok((vec![], 0));
    };
    let mut start = 0;
    let data = c.read(block).rest();
    let mut out = Vec::<Tempo>::new();
    let mut at = 0;
    while let Some(found) = data[at..].windows(5).position(|w| w == b"TMS\x01\0") {
        let mut r = Cursor::new(&data[at + found..]);
        r.skip(5)?;
        let size = r.u32()?;
        let mark = r.take(2)?;
        let sample = r.u64()?;
        let tick = musical(r.uint(8)?)?;
        let second_mark = r.take(2)?;
        let bpm = f64::from_bits(r.u64()?);
        if !(5. ..=1000.).contains(&bpm) || out.last().is_some_and(|t| t.at >= tick) {
            return Err("unsupported tempo event".into());
        }
        // Accept only the known constant quarter-note layout when the sample
        // and tick describe the same instant to the nearest frame.
        if out.is_empty()
            && tick > 0
            && rate == 48_000
            && size == 20
            && data[..found].ends_with(b"Const\x01\0\x2e\0\0\0")
            && mark == [0, 1]
            && second_mark == mark
            && data.starts_with(b"Tempo\x02\0")
            && data.ends_with(&f64::from(rate).to_le_bytes())
            && r.rest().starts_with(&TICKS_PER_QUARTER.to_le_bytes())
            && sample <= super::MAX_FRAME
            && (tick as f64 / TICKS_PER_QUARTER as f64 * (60. / bpm) * f64::from(rate)).round()
                as u64
                == sample
        {
            start = sample;
        }
        out.push(Tempo { at: tick, bpm });
        at += found + 5;
    }
    Ok((out, start))
}
fn markers(c: &Container) -> Result<Vec<Marker>> {
    let Some(block) = c.top(0x2030)? else {
        return Ok(vec![]);
    };
    let mut out = Vec::new();
    for b in c.list(block, 0x2077)? {
        let mut r = c.read(b);
        let number = u32::from(r.u16()?);
        let flags: [u8; 4] = r.take(4)?.try_into()?;
        let name = r.text()?;
        // Other memory locations recall window layouts without a position.
        if flags[1] == 9 {
            out.push(Marker {
                number,
                name,
                at: Position::decode(r.u64()?)?,
            });
        }
    }
    Ok(out)
}
fn plugin(c: &Container, b: &Block) -> Result<PluginRef> {
    let mut r = c.read(b);
    r.skip(1)?;
    let name = r.text()?;
    let mut code =
        || -> Result<String> { Ok(r.take(4)?.iter().rev().map(|&b| char::from(b)).collect()) };
    let (manufacturer, product, variant) = (code()?, code()?, code()?);
    r.skip(7)?;
    Ok(PluginRef {
        name,
        manufacturer,
        product,
        variant,
        bundle: r.text()?,
    })
}
