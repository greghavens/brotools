//! The tempo map and the markers of a new session. Both are laid out as real sessions
//! have them, byte for byte, and what was not seen in one is not written.
use super::{
    Clock,
    document::{Document, Position},
    tree::{self, Node},
};
use brotools_engine::{Location, Result, Session, midi::Score, sha256};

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
/// What opening counts a quarter note by.
const COARSE: u64 = 960;

/// Ticks of the format, and microseconds in a quarter note.
pub(super) type Tempos = Vec<(u64, u32)>;
/// The tempos of a session, or why the format cannot have them.
pub(super) fn tempos(session: &Session) -> std::result::Result<Tempos, &'static str> {
    let score = Score::compile(session).map_err(|_| "as it cannot be read")?;
    let all = score.tempo_events();
    let steady = matches!(all[..], [(0, _, 500_000)]);
    if score.start() > 0 {
        return Err("as the song starts later than the session");
    }
    if session.sample_rate != RATE {
        return match steady {
            true => Ok(vec![]),
            false => Err("as it is only known for sessions of 48 kHz"),
        };
    }
    let ppq = u64::from(session.ppq().unwrap_or(960));
    let place = |tick: u64| {
        let fits = tick.checked_mul(COARSE)?.is_multiple_of(ppq);
        let step = QUARTER.is_multiple_of(ppq).then_some(QUARTER / ppq)?;
        tick.checked_mul(step).filter(|_| fits)
    };
    let all = all.into_iter().map(|(tick, _, micros)| {
        let bpm = (5. ..=1000.).contains(&(60e6 / f64::from(micros)));
        place(tick).filter(|_| bpm).map(|tick| (tick, micros))
    });
    all.collect::<Option<Tempos>>()
        .ok_or("as it has tempos or places that the format cannot have")
}
/// Whether the session has any meter but four quarters.
pub(super) fn has_meters(session: &Session) -> bool {
    let tracks = session.tracks.iter().filter_map(|t| t.midi.as_ref());
    let events = tracks.flat_map(|m| m.events.iter());
    let mut events = session.song.iter().flat_map(|s| &s.events).chain(events);
    events.any(|e| e.meta == Some(METER) && !e.data.starts_with(&[4, 2]))
}
/// The whole table.
pub(super) fn tempo_table(all: &[(u64, f64)]) -> Result<Vec<u8>> {
    let mut rows = u32::try_from(all.len())?.to_le_bytes().to_vec();
    for (n, (tick, bpm)) in all.iter().enumerate() {
        rows.extend([0; 4]);
        rows.extend(b"Const\x01\0");
        rows.extend(46u32.to_le_bytes());
        rows.extend(b"TMS\x01\0");
        rows.extend(20u32.to_le_bytes());
        // The first one is marked twice, and also says its sample. That is the first of all.
        let mark = [0, u8::from(n == 0)];
        rows.extend(mark);
        rows.extend([0; 8]);
        rows.extend((super::document::TICK_ORIGIN + tick).to_le_bytes());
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
/// Puts the tempos into a document, or fails if they would not open as they are.
pub(super) fn write_tempos(raw: &[u8], all: &Tempos) -> Result<Vec<u8>> {
    let mut tree = tree::Document::read(raw)?;
    let own = all
        .iter()
        .map(|(tick, micros)| (*tick, 60e6 / f64::from(*micros)));
    let table = tempo_table(&own.collect::<Vec<_>>())?;
    *tree.table(TEMPOS)? = Node::new(TEMPOS, 3, table);
    let out = tree.write()?;
    let there = Document::decode(&out)?.tempos.into_iter();
    let there = there.map(|t| Some((u64::try_from(t.at).ok()?, (60e6 / t.bpm).round() as u32)));
    match there.collect::<Option<Tempos>>().as_ref() == Some(all) {
        true => Ok(out),
        false => Err("the tempo map does not open as it was written".into()),
    }
}

/// A marker on a musical place, as one real session has 22 of them. `id` is any
/// number of its own.
pub(super) fn marker(number: u16, name: &str, at: u64, tracks: usize, id: [u8; 16]) -> Node {
    let count = (tracks as u32).to_le_bytes();
    let mut head = number.to_le_bytes().to_vec();
    head.extend([1, 9, 0, 0]);
    head.extend((name.len() as u32).to_le_bytes());
    head.extend(name.bytes());
    head.extend(at.to_le_bytes());
    head.extend(at.to_le_bytes());
    // It has no end.
    head.extend((-1f64).to_le_bytes());
    head.extend([0xff; 6]);
    head.extend([0; 16]);
    head.extend([2f64.to_le_bytes(); 2].concat());
    head.extend([0xff; 4]);
    head.extend(count);
    head.extend(std::iter::repeat_n(0, tracks));
    head.push(9);
    head.extend([0; 24]);
    for part in [[0xff; 4], [0xff; 4]] {
        head.extend(part);
        head.extend([0; 12]);
    }
    head.extend((-2i16).to_le_bytes());
    head.extend(count);
    let mut node = Node::new(MARKER, 14, head);
    let row = || tree::Part::Node(Node::new(ROW, 3, [[0xff; 4], [0; 4]].concat()));
    node.parts.extend((0..tracks).map(|_| row()));
    let mut tail = vec![0; 21];
    tail.extend([0xff; 2]);
    tail.extend(id);
    tail.extend([0xff; 8]);
    node.parts.push(tree::Part::Bytes(tail));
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
    let clock = Clock::new(doc.rate, &doc.tempos);
    let mut all = all.iter().collect::<Vec<_>>();
    all.sort_by_key(|l| l.number);
    let rows = all.iter().map(|l| {
        let at = clock.tick(l.start).map(Position::Ticks);
        let at = at.and_then(Position::encode).ok_or("no musical place")?;
        let id = identifier(&format!("{} marker {} {}", sha256(raw), l.number, l.name));
        Ok(marker(u16::try_from(l.number)?, &l.name, at, strips, id))
    });
    let rows = rows.collect::<Result<Vec<_>>>()?;
    let mut tree = tree::Document::read(raw)?;
    let mut list = Node::new(MARKERS, 4, 0u32.to_le_bytes().to_vec());
    list.refill(0, MARKER, rows, true)?;
    *tree.table(MARKERS)? = list;
    let out = tree.write()?;
    let there = super::locations(&Document::decode(&out)?, &clock, &mut Default::default());
    match there.iter().eq(all) {
        true => Ok(out),
        false => Err("the markers do not open as they were written".into()),
    }
}
