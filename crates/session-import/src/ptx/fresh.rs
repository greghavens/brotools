//! The tempo map and the markers of a new session. Both are laid out as real sessions
//! have them, byte for byte, and what was not seen in one is not written.
use super::{
    Clock, PPQ, Place, REDUCE,
    container::{Container, MAX_BLOCKS, MAX_BYTES},
    document::{Document, Position},
    tree::{self, Node, Part},
};
use brotools_engine::{Location, Result, Session, midi::Score, sha256};
use std::path::Path;

const TEMPOS: u16 = 0x2028;
const MARKERS: u16 = 0x2030;
const MARKER: u16 = 0x2077;
/// The marker has one of these for each track.
const ROW: u16 = 0x2506;
const METER: u8 = 0x58;
/// The only sample rate of the real sessions. Their tempo maps end with it, or with
/// something that is the same there.
const RATE: u32 = 48_000;
const QUARTER: u64 = 960_000;
/// Opening makes events of the tempos, and two of them cannot be further apart.
const GAP: u64 = 0x0fff_ffff;

/// Ticks of the format, and microseconds in a quarter note.
pub(super) type Tempos = Vec<(u64, u32)>;
/// The tempos of a session, or why the format cannot have them.
pub(super) fn tempos(session: &Session) -> std::result::Result<Tempos, &'static str> {
    let score = Score::compile(session).map_err(|_| "as it cannot be read")?;
    if score.interpolates() {
        return Err("as continuous tempo interpolation cannot be represented by stepped events");
    }
    let all = score.tempo_events();
    if session.sample_rate != RATE {
        // The reader's empty-table clock is exactly half a second per
        // quarter. Repeated points can use it only for the entire song.
        let steady = matches!(all.first(), Some((0, _, 500_000)))
            && all.iter().all(|&(_, _, micros)| micros == 500_000);
        if steady && score.start() == 0 && all.len() > 1 {
            // The engine inserts a default at tick zero even if the first
            // authored point is later. Only collapse an explicit full map.
            let tracks = session.tracks.iter().filter_map(|t| t.midi.as_ref());
            let song = session.song.iter().flat_map(|s| &s.events);
            let points = song
                .chain(tracks.flat_map(|m| m.events.iter()))
                .filter(|e| e.meta == Some(0x51));
            let mut initial = false;
            for event in points {
                if event.data != 500_000u32.to_be_bytes()[1..] {
                    return Err("as its tempo points do not all specify 120 BPM");
                }
                initial |= event.tick == 0;
            }
            if !initial {
                return Err(
                    "as the first tempo point is after tick zero and the map is only known at 48 kHz",
                );
            }
        }
        return match (steady, score.start()) {
            (true, 0) => Ok(vec![]),
            (_, 0) => Err("as it is only known for sessions of 48 kHz"),
            _ => Err("including the song start, as the offset is only known at 48 kHz"),
        };
    }
    if score.start() > super::MAX_FRAME {
        return Err("as the song starts beyond the supported timeline");
    }
    let ppq = u64::from(session.ppq().unwrap_or(960));
    let place = |tick: u64| {
        let fits = tick.checked_mul(PPQ.into())?.is_multiple_of(ppq);
        let step = QUARTER.is_multiple_of(ppq).then_some(QUARTER / ppq)?;
        tick.checked_mul(step).filter(|_| fits)
    };
    let all = all.into_iter().map(|(tick, _, micros)| {
        let bpm = (5. ..=1000.).contains(&(60e6 / f64::from(micros)));
        place(tick).filter(|_| bpm).map(|tick| (tick, micros))
    });
    let all = all.collect::<Option<Tempos>>();
    let all = all.ok_or("as it has tempos or places that the format cannot have")?;
    let near = |w: &[(u64, u32)]| w[1].0 / REDUCE - w[0].0 / REDUCE <= GAP;
    match all.windows(2).all(near) {
        true => Ok(all),
        false => Err("as two of its tempos are too far apart"),
    }
}
/// Whether the session has any meter but four quarters.
pub(super) fn has_meters(session: &Session) -> bool {
    let tracks = session.tracks.iter().filter_map(|t| t.midi.as_ref());
    let events = tracks.flat_map(|m| m.events.iter());
    let mut events = session.song.iter().flat_map(|s| &s.events).chain(events);
    events.any(|e| e.meta == Some(METER) && !e.data.starts_with(&[4, 2]))
}
/// The whole table.
pub(super) fn tempo_table(all: &[(u64, f64)], start: u64) -> Result<Vec<u8>> {
    let mut rows = u32::try_from(all.len())?.to_le_bytes().to_vec();
    for (n, (tick, bpm)) in all.iter().enumerate() {
        rows.extend([0; 4]);
        rows.extend(b"Const\x01\0");
        rows.extend(46u32.to_le_bytes());
        rows.extend(b"TMS\x01\0");
        rows.extend(20u32.to_le_bytes());
        // Only the first row carries the sample anchor. All ticks are absolute.
        let mark = [0, u8::from(n == 0)];
        rows.extend(mark);
        rows.extend(if n == 0 { start } else { 0 }.to_le_bytes());
        let absolute = super::document::TICK_ORIGIN
            .checked_add(*tick)
            .ok_or("tempo tick overflow")?;
        rows.extend(absolute.to_le_bytes());
        rows.extend(mark);
        rows.extend(bpm.to_le_bytes());
        rows.extend(QUARTER.to_le_bytes());
        rows.push(0);
    }
    let mut out = b"Tempo\x02\0".to_vec();
    out.extend(u32::try_from(rows.len())?.to_le_bytes());
    out.extend(rows);
    out.extend([0; 9]);
    out.extend(f64::from(RATE).to_le_bytes());
    Ok(out)
}
/// Whether the document can take so much more and still be opened. Nothing is made yet.
fn fits(raw: &[u8], bytes: Option<usize>, blocks: Option<usize>) -> Result<()> {
    let bytes = bytes.and_then(|n| n.checked_add(raw.len()));
    let blocks = blocks.and_then(|n| n.checked_add(Container::parse(raw).ok()?.count()));
    let small =
        bytes.is_some_and(|n| n as u64 <= MAX_BYTES) && blocks.is_some_and(|n| n < MAX_BLOCKS);
    small
        .then_some(())
        .ok_or_else(|| "the file would get too large".into())
}
/// Puts the tempos into a document, or fails if they would not open and play as they are.
/// `place` is its folder and its project.
pub(super) fn write_tempos(
    raw: &[u8],
    all: &Tempos,
    start: u64,
    place: (&Path, &Path),
) -> Result<Vec<u8>> {
    let row = tempo_table(&[(0, 120.)], 0)?.len();
    fits(raw, all.len().checked_mul(row), Some(0))?;
    let mut tree = tree::Document::read(raw)?;
    // The opening tempo governs the lead-in. Round only the first tick,
    // preserving the exact sample and every interval in the source map.
    let first = all.first().ok_or("missing opening tempo")?.1;
    let step = u128::from(first) * u128::from(RATE);
    let scaled = u128::from(start) * u128::from(QUARTER) * 1_000_000;
    let origin = u64::try_from((scaled + step / 2) / step)?;
    let own = all
        .iter()
        .map(|(tick, micros)| {
            let absolute = origin.checked_add(*tick).ok_or("tempo position overflow")?;
            Ok((absolute, 60e6 / f64::from(*micros)))
        })
        .collect::<Result<Vec<_>>>()?;
    let table = tempo_table(&own, start)?;
    *tree.table(TEMPOS)? = Node::new(TEMPOS, 3, table);
    let out = tree.write()?;
    let doc = Document::decode(&out)?;
    let there = super::assemble(&doc, place.0, true, Place::Keep(place.1))?;
    let score = Score::compile(&there.session)?;
    let there = score.tempo_events().into_iter();
    let there = there.map(|(tick, _, micros)| (tick * REDUCE, micros));
    match score.start() == start && there.eq(all.iter().copied()) {
        true => Ok(out),
        false => Err("the tempo map does not open as it was written".into()),
    }
}

/// A color of markers: its number in a palette, and what it is.
pub(super) type Color = (i16, [u8; 7]);
/// One that several real markers have. Each has some color.
const COLOR: Color = (-44, [1, 0, 44, 0, 230, 0, 228]);
/// A marker at a sample, as the newer real sessions have them. `id` is any number of its
/// own.
pub(super) fn marker(
    number: u16,
    (name, at): (&str, u64),
    tracks: usize,
    id: [u8; 16],
    color: Color,
) -> Node {
    let count = (tracks as u32).to_le_bytes();
    let mut head = number.to_le_bytes().to_vec();
    head.extend([3, 9, 0, 0]);
    head.extend((name.len() as u32).to_le_bytes());
    head.extend(name.bytes());
    head.extend(at.to_le_bytes());
    head.extend(at.to_le_bytes());
    // It has no end.
    head.extend((-1f64).to_le_bytes());
    head.extend([0xff; 6]);
    head.extend([(-2f64).next_up().to_le_bytes(); 2].concat());
    head.extend([2f64.to_le_bytes(); 2].concat());
    head.extend([0xff; 4]);
    head.extend(count);
    head.extend(std::iter::repeat_n(0, tracks));
    head.push(1);
    head.extend([0; 16]);
    for part in [[0xff; 4], [0xff; 4]] {
        head.extend(part);
        head.extend([0; 12]);
    }
    head.extend(color.0.to_le_bytes());
    head.extend(count);
    let mut node = Node::new(MARKER, 18, head);
    let part = |kind, version, bytes| Part::Node(Node::new(kind, version, bytes));
    let row = || part(ROW, 3, [[0xff; 4], [0; 4]].concat());
    node.parts.extend((0..tracks).map(|_| row()));
    let mut tail = vec![0; 21];
    tail.extend([0xff; 2]);
    tail.extend(id);
    tail.extend([0xff; 12]);
    node.parts.extend([
        Part::Bytes(tail),
        part(0x4826, 1, color.1.to_vec()),
        part(0x4826, 1, vec![0; 7]),
        part(0x4827, 1, vec![0; 28]),
        Part::Bytes(vec![0; 8]),
    ]);
    node
}
/// An identifier as the real ones are, which any program may choose at random.
fn identifier(seed: &str) -> [u8; 16] {
    let hash = sha256(seed.as_bytes());
    let byte = |n: usize| u8::from_str_radix(&hash[2 * n..2 * n + 2], 16).unwrap_or_default();
    let mut out = std::array::from_fn(byte);
    out[6] = out[6] & 15 | 0x40;
    out[8] = out[8] & 63 | 0x80;
    out
}
/// Puts the markers into a document that has none, or fails if they would not open as
/// they are. Each has a name and a place and nothing else.
pub(super) fn write_markers(raw: &[u8], all: &[Location]) -> Result<Vec<u8>> {
    let doc = Document::decode(raw)?;
    if !doc.markers.is_empty() {
        return Err("there are markers already".into());
    }
    // Every kind of track counts, in the order of the mixer.
    let strips = match &doc.mixer {
        Ok(Some(mixer)) => mixer.strips.len(),
        _ => return Err("the file has no mixer".into()),
    };
    let models = [0, 1].map(|n| marker(1, ("", 0), n, [0; 16], COLOR));
    let rows = |[bare, one]: [usize; 2]| {
        let each = strips.checked_mul(one - bare)?.checked_add(bare)?;
        each.checked_mul(all.len())
    };
    let all_rows = rows(models.each_ref().map(Node::size));
    let mut names = all.iter().map(|l| l.name.len());
    let bytes = all_rows.and_then(|n| names.try_fold(n, usize::checked_add));
    let blocks = |m: &Node| {
        1 + m
            .parts
            .iter()
            .filter(|p| matches!(p, Part::Node(_)))
            .count()
    };
    let blocks = rows(models.each_ref().map(blocks));
    fits(raw, bytes, blocks)?;
    let own = sha256(raw);
    let clock = Clock::new(doc.rate, &doc.tempos);
    let mut all = all.iter().collect::<Vec<_>>();
    all.sort_by_key(|l| l.number);
    let rows = all.iter().map(|l| {
        let at = Position::Samples(l.start).encode().ok_or("no place")?;
        let id = identifier(&format!("{own} marker {} {}", l.number, l.name));
        let number = u16::try_from(l.number)?;
        Ok(marker(number, (&l.name, at), strips, id, COLOR))
    });
    let rows = rows.collect::<Result<Vec<_>>>()?;
    let mut tree = tree::Document::read(raw)?;
    tree.table(MARKERS)?.refill(0, MARKER, rows, true)?;
    let out = tree.write()?;
    // Tracks can be added, taken out and moved later only if their rows are found.
    super::marks::places(&Container::parse(&out)?, strips)?;
    let there = super::locations(&Document::decode(&out)?, &clock, &mut Default::default());
    match there.iter().eq(all) {
        true => Ok(out),
        false => Err("the markers do not open as they were written".into()),
    }
}
