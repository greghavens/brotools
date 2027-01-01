//! Instrument tracks of a new session, with the clips of their notes. All of it is laid
//! out as real sessions have it. What was not seen in one is not written: there are notes,
//! and neither controllers nor anything else that MIDI can say.
use super::{
    buses::{bytes, lane, node, text},
    clips::packed,
    container::Container,
    document::{Document, Position, TICK_ORIGIN, TICKS_PER_QUARTER},
    mixer::{Id, Kind, TAG},
    numbers::Numbers,
    tree::{self, Node, Part},
};
use brotools_engine::{Result, Session, midi::Score, sha256};

/// A note in a clip, in ticks of the format from where the clip begins.
#[derive(Clone)]
struct Note {
    at: u64,
    ticks: u64,
    key: u8,
    velocity: u8,
    release: u8,
}
/// A clip of notes.
pub(super) struct Phrase {
    name: String,
    at: u64,
    ticks: u64,
    notes: Vec<Note>,
}

/// The clips of a track with its notes, and what of them the file will not have.
pub(super) fn phrases(
    session: &Session,
    score: &Score,
    track: usize,
) -> Result<(Vec<Phrase>, Vec<String>)> {
    let t = &session.tracks[track];
    let midi = t.midi.as_ref().ok_or("the track has no notes")?;
    let ppq = u64::from(session.ppq().unwrap_or(midi.ppq));
    let tick = |tick: u64| {
        let fine = u128::from(tick) * u128::from(TICKS_PER_QUARTER) + u128::from(ppq / 2);
        u64::try_from(fine / u128::from(ppq))
    };
    // Where each clip begins and ends, whether it is silent, and its name.
    let mut spans = Vec::new();
    for c in t.clips.iter().filter(|c| c.holds_notes()) {
        let [from, to] = [c.start, c.start + c.frames].map(|at| score.tick_at_frame(at));
        spans.push((tick(from?)?, tick(to?)?, c.muted, c.props.name.clone()));
    }
    spans.sort_by_key(|s| s.0);
    if spans.is_empty() || !t.shows_note_clips() {
        spans = vec![(0, 0, false, None)];
    }
    let mut found = vec![vec![]; spans.len()];
    let (mut stuck, mut cut, mut channels) = (0, 0, std::collections::BTreeSet::new());
    for note in &score.notes[track] {
        let Some(off) = note.off.map(|off| &midi.events[off]) else {
            stuck += 1;
            continue;
        };
        let (from, to) = (tick(midi.events[note.on].tick)?, tick(off.tick)?);
        channels.insert(note.channel);
        let own = spans.partition_point(|s| s.0 <= from).saturating_sub(1);
        let (key, velocity, release) = (note.key, note.velocity, off.data[1]);
        found[own].push(Note {
            at: from,
            ticks: (to - from).max(1),
            key,
            velocity,
            release,
        });
    }
    let mut out = Vec::new();
    for (n, mut notes) in found.into_iter().enumerate() {
        let (from, to, silent, name) = &spans[n];
        let next = spans.get(n + 1).map_or(u64::MAX, |s| s.0);
        let from = notes.iter().map(|n| n.at).min().unwrap_or(*from).min(*from);
        let end = notes.iter().map(|n| n.at + n.ticks).max().unwrap_or(0);
        let end = end.max(*to).min(next);
        // Nothing of a silent one plays, and the format has no word for that here.
        if *silent || end <= from {
            continue;
        }
        cut += notes.iter().filter(|n| n.at + n.ticks > end).count();
        notes.iter_mut().for_each(|n| n.at -= from);
        notes.sort_by_key(|n| n.at);
        let own = format!("{}-{:02}", t.name, n + 1);
        out.push(Phrase {
            name: name.clone().unwrap_or(own).replace(char::is_control, " "),
            at: from,
            ticks: end - from,
            notes,
        });
    }
    let kinds = |of: &[u8]| {
        let mut all = midi.events.iter().filter(|e| e.meta.is_none());
        all.any(|e| of.contains(&(e.status >> 4)))
    };
    let other = |m: u8| matches!(m, 1 | 2 | 4..=7 | 0x54 | 0x59 | 0x7f);
    let silent = spans.iter().filter(|s| s.2).count();
    let played = midi.events.iter().any(|e| e.was.is_some());
    let lost = [
        (true, "instrument. It is silent there until you insert one"),
        (kinds(&[11]), "controllers, like the sustain pedal"),
        (kinds(&[14]), "pitch bend"),
        (kinds(&[12]), "program changes"),
        (kinds(&[10, 13]), "aftertouch"),
        (kinds(&[15]), "system exclusive data"),
        (
            midi.events.iter().any(|e| e.meta.is_some_and(other)),
            "texts, cues and key signatures",
        ),
        (channels.len() > 1, "MIDI channels, which are one there"),
        (played, "performance as it was played before it was changed"),
    ];
    let lost = lost.into_iter().filter(|l| l.0).map(|l| l.1.to_owned());
    let counted = [
        (stuck, "notes without an end, which are left out"),
        (cut, "notes that ring into the next clip, which end there"),
        (silent, "muted MIDI clips, which are left out"),
    ];
    let counted = counted.into_iter().filter(|c| c.0 > 0);
    let counted = counted.map(|(n, what)| format!("{what} ({n})"));
    Ok((out, lost.chain(counted).collect()))
}

/// A place in the format, or a length, which looks the same but for where it counts from.
fn musical(tick: u64) -> [u8; 8] {
    (tick | 1 << 62).to_le_bytes()
}
/// The notes of a clip, which real sessions have one after the other in one table.
fn chunk(notes: &[Note], id: &Id) -> Result<Vec<u8>> {
    let count = u32::try_from(notes.len())?.to_le_bytes();
    let mut list = count.to_vec();
    for n in notes {
        list.extend(musical(TICK_ORIGIN + n.at));
        list.push(n.key);
        list.extend(musical(n.ticks));
        list.extend([n.velocity, n.release]);
        // Nothing moved since it was played.
        list.extend([musical(0), musical(0)].concat());
    }
    // How they were played.
    list.extend(count);
    list.extend(11u32.to_le_bytes());
    for n in notes {
        list.push(n.key);
        list.extend(musical(n.ticks));
        list.extend([n.velocity, n.release]);
    }
    list.extend(count);
    list.extend([1, 0, 1, 0, 0, 0]);
    list.resize(list.len() + notes.len(), 0);
    let framed = |name: &[u8], version: u8, body: Vec<u8>| -> Result<Vec<u8>> {
        let size = u32::try_from(body.len())?.to_le_bytes();
        Ok([name, &[version, 0], &size, &body].concat())
    };
    // No controllers, and no name of a patch.
    let end = framed(b"MdTEL", 1, vec![0; 4])?;
    let all = [
        framed(b"MdNLB", 3, list)?,
        vec![0; 4],
        framed(b"MdES", 1, end)?,
        vec![0; 4],
        TAG.to_le_bytes().to_vec(),
        id.to_vec(),
        vec![1],
    ];
    framed(b"MdChun", 1, all.concat())
}
/// The row of a clip with these notes.
fn clip(phrase: &Phrase, chunk: usize) -> Result<Node> {
    let (long, place) = (packed(phrase.ticks), packed(phrase.at));
    let mut core = text(&phrase.name);
    let width = place.len() as u8;
    core.extend([1, 0x51, (long.len() as u8) << 4, width << 4 | width, 0]);
    core.extend(&TICK_ORIGIN.to_le_bytes()[..5]);
    core.extend([long, place.clone(), place].concat());
    core.extend([0xfe, 0xff, 0, 0, 0, 0, 0xff, 0xff, 4, 0, 4, 0]);
    core.extend([0; 21]);
    core.extend([0xff, 0xff, 0xff, 0xff, 0, 0]);
    let parts = vec![
        Part::Node(Node::new(0x2628, 4, core)),
        bytes(u32::try_from(chunk)?.to_le_bytes()),
    ];
    Ok(node(0x2633, 1, parts))
}
/// The row of a track with its clips, which count from `first` on.
fn playlist(name: &str, phrases: &[Phrase], first: usize) -> Result<Node> {
    let mut head = text(name);
    head.extend(u32::try_from(phrases.len())?.to_le_bytes());
    let mut parts = vec![bytes(head)];
    for (n, phrase) in (first..).zip(phrases) {
        let mut core = vec![0; 2];
        core.extend(u32::try_from(n)?.to_le_bytes());
        core.push(0);
        core.extend(musical(TICK_ORIGIN + phrase.at));
        core.extend([3, 0xfe, 0xff, 0, 0, 1, 0]);
        core.extend([0xff; 8]);
        core.extend([0; 5]);
        let core = Part::Node(Node::new(0x104f, 10, core));
        parts.push(Part::Node(node(0x1056, 1, vec![core])));
    }
    // How the notes show and what new ones are like, as almost all real tracks have it.
    let mut own = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 0, 0x4c, 0x0d, 0x41];
    own.extend([0, 0, 0, 0, 0, 0x4c, 0xfd, 0x40]);
    for (number, zeros) in [(5u32, 0), (3, 0), (2, 8), (100, 4), (100, 4)] {
        own.extend(number.to_le_bytes());
        own.resize(own.len() + zeros, 0);
    }
    own.extend([1, 0, 0]);
    let rest = [
        0, 0, 100, 0, 100, 0, 0, 0, 0, 0, 0, 1, 0, 166, 14, 0, 0, 0, 0, 0, 192, 3, 0, 0, 0, 0, 0,
        0, 0, 0, 1, 0, 100, 0, 0, 232, 3, 0, 0, 0, 0, 0, 0, 0, 0, 50, 170, 5, 0, 0, 0, 0, 1, 0, 0,
        0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100, 0, 0, 0, 1, 0, 127, 0, 0, 0, 0, 60, 0, 0,
    ];
    let look = vec![
        bytes([1, 1, 0, 1]),
        Part::Node(Node::new(0x103d, 4, own)),
        bytes(rest),
    ];
    parts.extend([Part::Node(node(0x2502, 2, look)), bytes([2])]);
    Ok(node(0x1057, 3, parts))
}
/// How the track shows in the Edit window, without a color and comments.
fn view(place: u32) -> Node {
    let box_of = |on: u8| {
        let none = Part::Node(node(0x2037, 1, vec![]));
        Part::Node(node(0x203a, 1, vec![none, bytes([on])]))
    };
    let mut own = vec![0, 1, 0, 0, 0, 0, 36, 0, 0, 0, 0, 0, 0];
    own.extend([0x1e, 0x1e, 0x1e, 0x1e, 0x1e, 0x1e, 0xde, 0x3f]);
    own.extend([0, 2, 0xfe, 0xff, 1, 0, 0x35, 0x0c, 0, 0, 1, 43, 0, 0, 0, 3]);
    own.extend([0, 0, 0, 0x35, 0x0c]);
    own.extend([0; 11]);
    own.extend([7, 0, 0, 0, 0, 0, 0, 0, 1]);
    let gap = [
        0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff,
    ];
    let inner = vec![bytes([0]), box_of(3), bytes(gap), box_of(3)];
    let lines = vec![
        box_of(1),
        bytes(own),
        Part::Node(Node::new(0x2434, 1, vec![4, 0, 0, 0, 0, 0, 0, 60, 0])),
        bytes(place.to_le_bytes()),
        box_of(1),
        bytes([0, 1, 0, 0, 0]),
        Part::Node(node(0x2580, 3, inner)),
        bytes([0; 8]),
    ];
    let all = vec![
        Part::Node(node(0x2015, 21, lines)),
        bytes([0; 2]),
        box_of(1),
        bytes([19, 0, 0, 0xd4, 0x30, 0, 23, 0, 0xff, 0xff, 0xff, 0xff]),
        box_of(1),
        bytes([2, 0, 0, 0]),
        box_of(1),
        box_of(1),
    ];
    let mut rest = vec![0, 0, 0, 0, 1, 0, 0x60, 0x40, 0, 0, 0, 0];
    rest.extend([0, 0, 0xf0, 0xbf, 0, 0, 0, 0, 0, 0, 0xf0, 0xbf]);
    node(
        0x2010,
        3,
        vec![Part::Node(node(0x200a, 10, all)), bytes(rest)],
    )
}
/// The strip of an Aux Input without a bus, as that of an Instrument track. `place` is
/// that among all tracks and `row` that among those with notes, both from 0.
fn strip(aux: &mut Node, place: usize, row: usize) -> Result<Node> {
    let wrong = "a strip has an unknown layout";
    let mut parts = std::mem::take(&mut aux.child(0x261b)?.parts);
    let Some(Part::Bytes(tail)) = parts.pop() else {
        return Err(wrong.into());
    };
    let feeds = parts.iter().filter(|p| p.is(0x260d)).count();
    // Where the numbers of ten sends begin, and their identities end.
    let numbers = if feeds == 1 { 6 } else { 4 };
    let ids = tail.len().checked_sub(27).ok_or(wrong)?;
    let (head, ids) = tail
        .get(..numbers + 40)
        .zip(tail.get(ids.wrapping_sub(160)..ids))
        .filter(|(head, _)| head[numbers - 2..numbers] == [10, 0])
        .ok_or(wrong)?;
    let own = u32::try_from(row)?.to_le_bytes();
    let mut ahead = head.to_vec();
    ahead.extend([0; 8]);
    ahead.extend([&own[..], &[1, 0], &own, &[1]].concat());
    // A port of its own. In two sessions with other versions all of them lead nowhere.
    let mut port = vec![0x60, 0, 0, 0, 0, 0, 0, 0, 0x40, 0, 0, 0];
    port.extend(u32::try_from(row + 1)?.to_le_bytes());
    port.extend([0x80, 0xff, 0, 0xc0, 1, 0, 0x60]);
    port.extend([0, 0, 0, 0, 0, 0, 0, 0x40]);
    port.resize(67, 0);
    let out = vec![
        Part::Node(Node::new(0x2036, 7, port)),
        bytes([1]),
        Part::Node(lane(0, true)),
    ];
    let mut behind = vec![0; 28];
    behind.extend([0xff, 0xff, 0xff, 0xff, 0, 0, 0xff, 0x7f, 10, 0]);
    behind.extend(ids);
    behind.push(1);
    behind.extend(own);
    behind.extend([1, 0, 1]);
    behind.extend([0; 20]);
    parts.extend([
        bytes(ahead),
        Part::Node(view(u32::try_from(place + 1)?)),
        bytes([0; 8]),
        Part::Node(Node::new(0x206f, 2, vec![1, 0, 0, 0])),
        Part::Node(node(0x2611, 1, out)),
        bytes(behind),
    ]);
    Ok(node(0x2621, 12, parts))
}
/// Makes the track with this identifier one of instruments in both lists of all tracks.
fn listed(tree: &mut tree::Document, id: &Id) -> Result<()> {
    const INSTRUMENT: u8 = 7;
    let wrong = || "the list of tracks has an unknown layout";
    let has = |b: &[u8]| b.windows(id.len()).any(|w| w == id);
    let list = tree.table(0x2519)?;
    let head = list.head(20)?;
    let mut at = 20;
    loop {
        // The kind, the name, and its identifier ten bytes behind that.
        let size = head.get(at + 2..at + 6).ok_or_else(wrong)?;
        let size = u32::from_le_bytes(size.try_into()?) as usize;
        let next = at + 6 + size + 21;
        if has(head.get(next - 21..next).ok_or_else(wrong)?) {
            head[at] = INSTRUMENT;
            break;
        }
        at = next;
    }
    for row in list.nodes().filter(|n| n.kind == 0x251a) {
        let own = row.head(1)?;
        if has(own) {
            own[0] = INSTRUMENT;
            let Some(Part::Bytes(end)) = row.parts.last_mut() else {
                return Err(wrong().into());
            };
            *end.get_mut(6).ok_or_else(wrong)? = 1;
        }
    }
    let every = tree.table(0x2107)?.nodes();
    let own = every.map(|row| row.head(4)).collect::<Result<Vec<_>>>()?;
    for row in own.into_iter().filter(|r| has(r)) {
        row[3] = INSTRUMENT;
    }
    Ok(())
}
/// Makes Aux Inputs without a bus into Instrument tracks with these clips, by the names of
/// their strips, or fails if they do not open as they were written.
pub(super) fn write(raw: &[u8], tracks: &mut [(String, Vec<Phrase>)]) -> Result<Vec<u8>> {
    let doc = Document::decode(raw)?;
    let mixer = doc.mixer?.ok_or("the file has no mixer")?;
    let mut tree = tree::Document::read(raw)?;
    let seed = sha256(raw);
    // In the order of the mixer.
    let place = |name: &String| mixer.strips.iter().position(|s| s.name == *name);
    tracks.sort_by_key(|t| place(&t.0));
    let (mut chunks, mut clips, mut lists) = (vec![], vec![], vec![]);
    for (row, (name, phrases)) in tracks.iter().enumerate() {
        let n = place(name).ok_or("a strip has no name of its own")?;
        let own = tree.table(0x2624)?.nodes().nth(n);
        let own = own.ok_or("a strip is missing")?;
        *own = strip(own, n, row)?;
        listed(&mut tree, &mixer.strips[n].id)?;
        lists.push(playlist(name, phrases, clips.len())?);
        for phrase in phrases {
            let n = clips.len();
            let id = super::add::identifier(&format!("{seed} notes {n}"));
            chunks.push(chunk(&phrase.notes, &id)?);
            clips.push(clip(phrase, n)?);
        }
    }
    let list = |kind, rows: Vec<Node>| -> Result<Node> {
        let count = bytes(u32::try_from(rows.len())?.to_le_bytes());
        let rows = rows.into_iter().map(Part::Node);
        Ok(node(kind, 1, std::iter::once(count).chain(rows).collect()))
    };
    let count = u32::try_from(chunks.len())?.to_le_bytes().to_vec();
    let notes = Node::new(0x2000, 1, [vec![count], chunks].concat().concat());
    tree.behind(0x1022, vec![notes, list(0x2634, clips)?])?;
    tree.behind(0x1055, vec![list(0x1058, lists)?])?;
    let out = tree.anew()?;
    let there = Document::decode(&out)?;
    Numbers::read(&Container::parse(&out)?, &there)?;
    let strips = there.mixer?.ok_or("the file has no mixer")?.strips;
    let instruments = strips.iter().filter(|s| s.kind == Kind::Instrument);
    let named = instruments.map(|s| &s.name).eq(tracks.iter().map(|t| &t.0));
    let same = |(list, (_, phrases)): (&super::Playlist, &(String, Vec<Phrase>))| {
        let same = |(e, p): (&super::Placement, &Phrase)| {
            let clip = &there.midi_clips[e.index];
            let notes = there.notes[clip.chunk].iter();
            let notes = notes.map(|n| (n.at, n.ticks, n.key, n.velocity));
            let own = p.notes.iter();
            matches!(e.at, Position::Ticks(at) if at as u64 == p.at)
                && (clip.offset, clip.ticks) == (0, p.ticks)
                && notes.eq(own.map(|n| (n.at as i64, n.ticks, n.key, n.velocity)))
        };
        list.events.len() == phrases.len() && list.events.iter().zip(phrases).all(same)
    };
    let all = &there.midi_playlists;
    match named && all.len() == tracks.len() && all.iter().zip(&*tracks).all(same) {
        true => Ok(out),
        false => Err("the notes do not open as they were written".into()),
    }
}
