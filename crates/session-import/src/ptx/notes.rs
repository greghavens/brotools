//! Instrument tracks of a new session, with the clips of their notes. All of it is laid
//! out as real sessions have it. What was not seen in one is not written: there are notes,
//! the sustain pedal or the modulation wheel, and nothing else that MIDI can say.
use super::{
    buses::{bytes, lane, node, text},
    clips::packed,
    container::Container,
    document::{CONTROLS, Control, Document, TICK_ORIGIN, TICKS_PER_QUARTER},
    looks,
    mixer::{Id, Kind, TAG},
    numbers::Numbers,
    tree::{self, Node, Part as Piece},
};
use brotools_engine::{
    HeardClip, Result, Session,
    midi::{MidiTrack, Score},
    sha256,
};
use std::collections::{BTreeMap, BTreeSet};

/// The controllers that the format is known to have.
const WHEEL: u8 = CONTROLS[0];
const PEDAL: u8 = CONTROLS[1];
/// A note as it plays, in ticks of the format.
#[derive(Clone)]
pub(super) struct Note {
    at: u64,
    end: u64,
    key: u8,
    velocity: u8,
    release: u8,
    channel: u8,
    /// Sounding interval of a playlist note, in actual playback frames.
    start: u64,
    /// The frame where it is silent, which is later with the sustain pedal.
    stop: u64,
}
/// A clip of notes.
#[derive(Clone)]
pub(super) struct Phrase {
    name: String,
    at: u64,
    end: u64,
    notes: Vec<Note>,
    /// Only those of one kind, as no real session has two.
    controls: Vec<Control>,
}
/// What a track has in the file, and all notes that the engine plays.
pub(super) struct Part {
    phrases: Vec<Phrase>,
    /// Rows in the clip list only. No playlist may refer to them.
    unplaced: Vec<Phrase>,
    muted: usize,
    played: Vec<Note>,
    controls: Vec<Control>,
}
fn fine(tick: u64, ppq: u64) -> Result<u64> {
    let fine = u128::from(tick) * u128::from(TICKS_PER_QUARTER) + u128::from(ppq / 2);
    Ok(u64::try_from(fine / u128::from(ppq))?)
}
/// The notes of a track, each with the tick where it begins. Those without any length are
/// counted, as they are not heard.
fn heard(session: &Session, score: &Score, track: usize) -> Result<(Vec<(u64, Note)>, usize)> {
    let midi = session.tracks[track].midi.as_ref();
    let midi = midi.ok_or("the track has no notes")?;
    let ppq = u64::from(session.ppq().unwrap_or(midi.ppq));
    let last = midi.events.last().ok_or("the track has no end")?;
    let all = score.notes[track].iter().map(|n| {
        let on = midi.events[n.on].tick;
        // One without an end rings until the track ends.
        let off = n.off.map_or(last, |off| &midi.events[off]);
        let note = Note {
            at: fine(on, ppq)?,
            end: fine(off.tick, ppq)?,
            key: n.key,
            velocity: n.velocity,
            release: n.off.map_or(0, |off| midi.events[off].data[1]),
            channel: n.channel,
            start: n.start,
            stop: n.stop,
        };
        Ok((on, note))
    });
    let mut all = all.collect::<Result<Vec<_>>>()?;
    let count = all.len();
    all.retain(|(_, n)| n.at < n.end);
    let short = count - all.len();
    Ok((all, short))
}

/// A move of a controller and its tick.
type Moves = Vec<(u64, Control)>;
/// The moves of a controller that are the same for all channels with notes, or for all
/// that have any if there are no notes, and whether others are left out.
fn stream(midi: &MidiTrack, number: u8, ppq: u64) -> Result<(Moves, bool)> {
    let all = midi.events.iter().filter(|e| e.meta.is_none());
    let all = all.collect::<Vec<_>>();
    let (mut own, mut notes) = (BTreeMap::<u8, Moves>::new(), BTreeSet::new());
    let mut early = Vec::new();
    for (n, e) in all.iter().enumerate() {
        let channel = e.status & 15;
        match e.status >> 4 {
            9 if e.data[1] > 0 => _ = notes.insert(channel),
            11 if e.data[0] == number => {
                let at = i64::try_from(fine(e.tick, ppq)?)?;
                let mut later = all[n + 1..].iter().take_while(|l| l.tick == e.tick);
                let held = later.any(|l| {
                    let up = l.status >> 4 == 8 || l.status >> 4 == 9 && l.data[1] == 0;
                    up && l.status & 15 == channel
                });
                if number == PEDAL && held {
                    early.push((e.tick, channel));
                }
                let value = e.data[1];
                let own = own.entry(channel).or_default();
                own.push((e.tick, Control { at, number, value }));
            }
            _ => {}
        }
    }
    if notes.is_empty() {
        notes.extend(own.keys().copied());
    }
    let mut all = notes
        .iter()
        .map(|c| own.get(c).cloned().unwrap_or_default());
    let first = all.next().unwrap_or_default();
    let same = all.all(|o| o == first);
    let mut first = if same { first } else { vec![] };
    let left = own.values().any(|o| *o != first);
    // Opening lets go of keys ahead of all moves at the same tick. A pedal that was there
    // before a key went up gets there one tick earlier, on all channels.
    let early = early.into_iter().filter(|e| notes.contains(&e.1));
    let early = early.map(|e| e.0).collect::<BTreeSet<_>>();
    let one = super::REDUCE as i64;
    for (_, c) in first
        .iter_mut()
        .filter(|m| m.1.at >= one && early.contains(&m.0))
    {
        c.at -= one;
    }
    Ok((first, left))
}
/// What the file has of the controllers of a track, and what not.
fn streams(session: &Session, track: usize) -> Result<(Moves, Vec<String>)> {
    let midi = session.tracks[track].midi.as_ref();
    let midi = midi.ok_or("the track has no notes")?;
    let ppq = u64::from(session.ppq().unwrap_or(midi.ppq));
    let (wheel, apart) = stream(midi, WHEEL, ppq)?;
    let (mut pedal, others) = stream(midi, PEDAL, ppq)?;
    let lost = [
        (
            others,
            "sustain pedal of some MIDI channels, which is not that of all",
        ),
        (
            apart,
            "modulation wheel of some MIDI channels, which is not that of all",
        ),
    ];
    let lost = lost.into_iter().filter(|l| l.0).map(|l| l.1.to_owned());
    // A track may have several clips. Decide what fits only after notes
    // that ring across boundaries have joined their playback clips.
    pedal.extend(wheel);
    pedal.sort_by_key(|m| m.1.at);
    Ok((pedal, lost.collect()))
}

/// A muted clip can be stored without placing it on a playlist. Read its
/// own window so a different layer cannot supply its notes. If any visible
/// event cannot be stored faithfully, leave the clip out and explain why.
fn unplaced(
    clip: &brotools_engine::Clip,
    fallback: String,
    ppq: u64,
    score: &Score,
) -> Result<Vec<Phrase>> {
    let source = clip.note_window(score)?;
    let ticks = source.window_ticks();
    let (at, end) = (fine(ticks.start, ppq)?, fine(ticks.end, ppq)?);
    let name = clip
        .props
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or(fallback);
    if name.len() > 255 || name.chars().any(char::is_control) {
        return Err("unsupported clip name".into());
    }
    if at >= end || end >= 1 << 48 {
        return Err("unsupported clip range".into());
    }
    let mut notes = Vec::new();
    let mut controls = Vec::<Control>::new();
    for item in source.window_events() {
        let (event, off) = item?;
        if event.muted() {
            return Err("individually muted notes".into());
        }
        if event.has_performance() {
            return Err("stored performance edits".into());
        }
        let on = fine(event.tick, ppq)?;
        match (event.status, event.data.as_slice(), off) {
            (0x90, [key, velocity], Some(off)) if *velocity > 0 => {
                let stop = fine(off.tick, ppq)?;
                if stop <= on || stop > end {
                    return Err("a note has no length or rings past the clip".into());
                }
                notes.push(Note {
                    at: on,
                    end: stop,
                    key: *key,
                    velocity: *velocity,
                    release: off.data[1],
                    channel: 0,
                    // A muted source has no playback interval. Separation
                    // checks key releases in ticks and the pedal state.
                    start: 0,
                    stop: 0,
                });
            }
            (0xb0, [number, value], None) if CONTROLS.contains(number) => {
                controls.push(Control {
                    at: i64::try_from(on)?,
                    number: *number,
                    value: *value,
                });
            }
            _ => return Err("unsupported MIDI events or channels".into()),
        }
    }
    notes.sort_by_key(|n| n.at);
    controls.sort_by_key(|c| c.at);
    let mut copies = vec![Phrase {
        name,
        at,
        end,
        notes,
        controls,
    }];
    separate_controls(&mut copies, score, ppq)
        .ok_or("sustain and modulation cannot be separated safely")?;
    number_copies(&mut copies)?;
    Ok(copies)
}

// Without a playlist to order these copies, keep the original name
// on the first and identify each continuation explicitly.
fn number_copies(copies: &mut [Phrase]) -> Result<()> {
    let (first, rest) = copies.split_first_mut().ok_or("missing MIDI clip")?;
    for (i, piece) in rest.iter_mut().enumerate() {
        piece.name = format!("{}-{:02}", first.name, i + 2);
        if piece.name.len() > 255 {
            return Err("unsupported continuation name".into());
        }
    }
    Ok(())
}

/// Every verified playback chunk carries at most one controller list.
/// Start each run at an attack or a controller pickup in a rest, after
/// all earlier releases including pedal tails. Plan the whole track first
/// so one unsafe switch cannot leave a partial wheel stream or needless cut.
fn separate_controls(phrases: &mut Vec<Phrase>, score: &Score, ppq: u64) -> Option<usize> {
    let mut cuts = Vec::new();
    let (mut pedal, mut wheel) = (false, false);
    let mut sounding = 0;
    for (index, phrase) in phrases.iter().enumerate() {
        let mut note = 0;
        let mut first = 0;
        let mut released = phrase.at;
        for (i, control) in phrase.controls.iter().enumerate() {
            if i > 0 && phrase.controls[i - 1].number != control.number {
                if pedal || wheel {
                    return None;
                }
                let after = phrase.controls[i - 1].at as u64;
                loop {
                    let attack = phrase.notes.get(note)?;
                    let change = u64::try_from(control.at).ok()?;
                    if attack.at > change {
                        // A controller can precede a chunk's first attack.
                        // Keep a note on each side and require an exact
                        // rest on both the source and reopened clocks.
                        let scaled = u128::from(change) * u128::from(ppq);
                        let quarter = u128::from(TICKS_PER_QUARTER);
                        if note == first
                            || !scaled.is_multiple_of(quarter)
                            || !change.is_multiple_of(super::REDUCE)
                            || change.saturating_sub(after) < super::REDUCE
                            || attack.at - change < super::REDUCE
                        {
                            return None;
                        }
                        let tick = u64::try_from(scaled / quarter).ok()?;
                        let frame = score.frame_at_tick(tick).ok()?;
                        // Opening keeps a release exactly at the clip edge and
                        // orders it before controllers. A pedal move before a
                        // same-tick release has already moved earlier in stream().
                        // Muted windows have no playback frames to prove this.
                        let at_release = control.number == PEDAL
                            && control.value == 0
                            && change == released
                            && frame == sounding
                            && attack.start > frame;
                        if !at_release
                            && (change.saturating_sub(released) < super::REDUCE
                                || frame <= sounding)
                            || (attack.start != 0 && frame >= attack.start)
                        {
                            return None;
                        }
                        cuts.push((index, note, i, change));
                        first = note;
                        break;
                    }
                    if note > first
                        && attack.at > after
                        && attack.at >= released
                        && attack.start >= sounding
                    {
                        cuts.push((index, note, i, attack.at));
                        first = note;
                        break;
                    }
                    released = released.max(attack.end);
                    sounding = sounding.max(attack.stop);
                    note += 1;
                }
            }
            match control.number {
                PEDAL => pedal = control.value >= 64,
                WHEEL => wheel = control.value != 0,
                _ => return None,
            }
        }
        for n in &phrase.notes[note..] {
            sounding = sounding.max(n.stop);
        }
    }
    let count = cuts.len();
    if count != 0 {
        let mut out = Vec::with_capacity(phrases.len() + count);
        // Work backwards so each note and controller moves at most once.
        for (index, mut phrase) in phrases.drain(..).enumerate().rev() {
            while let Some(&(p, n, c, at)) = cuts.last()
                && p == index
            {
                cuts.pop();
                out.push(Phrase {
                    name: String::new(),
                    at,
                    end: phrase.end,
                    notes: phrase.notes.split_off(n),
                    controls: phrase.controls.split_off(c),
                });
                phrase.end = at;
            }
            out.push(phrase);
        }
        out.reverse();
        *phrases = out;
    }
    Some(count)
}

fn mixed(phrase: &Phrase) -> bool {
    phrase
        .controls
        .windows(2)
        .any(|w| w[0].number != w[1].number)
}

/// A joined playback phrase can include other windows' releases and pedal
/// tails. Only split a Clip List copy where playback also makes that cut.
/// Keep its outer trims, even if the last release lies beyond the right edge.
fn split_ringing(
    phrases: &mut Vec<Phrase>,
    copies: &mut Vec<Phrase>,
    score: &Score,
    ppq: u64,
) -> Option<usize> {
    let mut playback = phrases.clone();
    let count = separate_controls(&mut playback, score, ppq)?;
    let mut staged = Vec::with_capacity(copies.len());
    let mut names = copies
        .iter()
        .map(|p| p.name.clone())
        .collect::<BTreeSet<_>>();
    for copy in copies.iter() {
        if !mixed(copy) {
            staged.push(copy.clone());
            continue;
        }
        let mut pieces = vec![copy.clone()];
        pieces[0].notes.sort_by_key(|note| note.at);
        pieces[0].controls.sort_by_key(|control| control.at);
        separate_controls(&mut pieces, score, ppq)?;
        number_copies(&mut pieces).ok()?;
        let mut edge = copy.at;
        for (index, piece) in pieces.into_iter().enumerate() {
            if piece.at != edge
                || piece.end <= edge
                || piece.end > copy.end
                || piece
                    .notes
                    .iter()
                    .any(|n| !(edge..piece.end).contains(&n.at))
            {
                return None;
            }
            if index > 0
                && (!names.insert(piece.name.clone())
                    || playback.binary_search_by_key(&edge, |p| p.at).is_err())
            {
                return None;
            }
            edge = piece.end;
            staged.push(piece);
        }
        if edge != copy.end {
            return None;
        }
    }
    *phrases = playback;
    *copies = staged;
    Some(count)
}

/// What the file has of a track, and what not. `parts` are its clips as they are heard.
pub(super) fn part(
    (session, plays): (&Session, &Session),
    score: &Score,
    parts: &[HeardClip],
    track: usize,
) -> Result<(Part, Vec<String>)> {
    let t = &session.tracks[track];
    let midi = plays.tracks[track].midi.as_ref();
    let midi = midi.ok_or("the track has no notes")?;
    let ppq = u64::from(plays.ppq().unwrap_or(midi.ppq));
    let (mut left, short) = heard(plays, score, track)?;
    let played = left.iter().map(|n| n.1.clone()).collect::<Vec<_>>();
    let (mut moves, unmoved) = streams(plays, track)?;
    let mut controls = moves.iter().map(|m| m.1).collect::<Vec<_>>();
    let mut all = Vec::new();
    for (clip, ticks) in parts {
        let (own, rest) = left.into_iter().partition(|n| ticks.contains(&n.0));
        left = rest;
        let (moved, rest) = moves.into_iter().partition(|m| ticks.contains(&m.0));
        moves = rest;
        let clip = &t.clips[*clip];
        let span = (fine(ticks.start, ppq)?, fine(ticks.end, ppq)?);
        all.push((
            phrase(clip.props.name.clone(), span, own, moved),
            Some(span),
        ));
    }
    // What is in no clip, which is all of a track without any.
    if !left.is_empty() || !moves.is_empty() {
        let clips = t.clips.iter().any(|c| c.holds_notes());
        let first = left.iter().map(|n| n.1.at);
        let first = first.chain(moves.iter().map(|m| m.1.at as u64)).min();
        let from = first.filter(|_| clips).unwrap_or(0);
        all.push((phrase(None, (from, from), left, moves), None));
    }
    all.sort_by_key(|(p, _)| p.at);
    // The playlist clips releases at the end of each entry. Keep the
    // sounding run there and its individual windows in the Clip List.
    // Each window owns only the onsets heard within it, with their full
    // durations in the source chunk, even beyond its visible end.
    let mut unplaced_clips = Vec::new();
    let mut phrases = Vec::<Phrase>::new();
    let mut joined = 0;
    let mut all = all.into_iter().enumerate().peekable();
    while let Some((index, (mut next, span))) = all.next() {
        let inside = phrases.last().is_some_and(|last| last.end > next.at);
        let overlaps = all
            .peek()
            .is_some_and(|(_, (after, _))| next.end > after.at);
        if let Some((at, end)) = span
            && (inside || overlaps || next.end > end)
            && at < end
        {
            let mut original = next.clone();
            original.at = at;
            original.end = end;
            if original.name.is_empty() {
                original.name = format!("{}-{:02}", t.name, index + 1);
            }
            original.name = original.name.replace(char::is_control, " ");
            original
                .controls
                .retain(|c| (at..end).contains(&(c.at as u64)));
            unplaced_clips.push(original);
            if !inside {
                next.name = format!("{}-{:02} (playlist)", t.name, index + 1);
            }
        }
        match phrases.last_mut() {
            // A clip ends its notes, and these ring on.
            Some(last) if last.end > next.at => {
                joined += 1;
                last.end = last.end.max(next.end);
                last.notes.extend(next.notes);
                last.controls.extend(next.controls);
            }
            _ => phrases.push(next),
        }
    }
    // Opening ends a track with its last move, and a pedal holds its notes to the end.
    let tail = controls
        .iter()
        .rev()
        .find(|c| c.number == PEDAL)
        .filter(|c| c.value >= 64);
    let tail = tail.copied().zip(phrases.last_mut());
    let tail = match tail.zip(midi.events.last()) {
        Some(((down, last), end)) => {
            let at = i64::try_from(fine(end.tick, ppq)?)?;
            let up = Control {
                at,
                value: 0,
                ..down
            };
            last.controls.push(up);
            last.end = last.end.max(at as u64 + 1);
            controls.push(up);
            true
        }
        None => false,
    };
    // Only one controller list per chunk has been verified. Keep the pedal
    // if they collide, including a final generated pedal-up. Dropping just
    // part of the wheel stream could leave it raised through later clips.
    for phrase in &mut phrases {
        phrase.notes.sort_by_key(|n| n.at);
        phrase.controls.sort_by_key(|c| c.at);
    }
    let windows = unplaced_clips.len();
    let separated = if unplaced_clips.iter().any(mixed) {
        split_ringing(&mut phrases, &mut unplaced_clips, score, ppq)
    } else if phrases.iter().any(mixed) {
        separate_controls(&mut phrases, score, ppq)
    } else {
        Some(0)
    };
    let conflict = separated.is_none();
    if conflict {
        controls.retain(|c| c.number == PEDAL);
        for phrase in &mut phrases {
            phrase.controls.retain(|c| c.number == PEDAL);
        }
        for copy in unplaced_clips.iter_mut().filter(|p| mixed(p)) {
            copy.controls.retain(|c| c.number == PEDAL);
        }
    }
    for (n, p) in phrases.iter_mut().enumerate() {
        if p.name.is_empty() {
            p.name = format!("{}-{:02}", t.name, n + 1);
        }
        p.name = p.name.replace(char::is_control, " ");
    }
    let kinds = |of: &[u8]| {
        let mut all = midi.events.iter().filter(|e| e.meta.is_none());
        all.any(|e| of.contains(&(e.status >> 4)))
    };
    let unknown = midi.events.iter().filter(|e| e.meta.is_none());
    let unknown = unknown
        .filter(|e| e.status >> 4 == 11)
        .any(|e| !CONTROLS.contains(&e.data[0]));
    let other = |m: u8| matches!(m, 1 | 2 | 4..=7 | 0x54 | 0x59 | 0x7f);
    let changed = midi.events.iter().any(|e| e.has_performance());
    let lost = [
        (
            t.midi
                .as_ref()
                .is_some_and(|m| m.events.iter().any(|e| e.muted())),
            "muted MIDI notes, which are left out",
        ),
        (true, "instrument. It is silent there until you insert one"),
        (
            unknown,
            "controllers but the sustain pedal and the modulation wheel",
        ),
        (
            tail,
            "sustain pedal, which goes up there where the track ends",
        ),
        (
            conflict,
            "modulation wheel for the track, as one playback clip also needs the sustain pedal",
        ),
        (kinds(&[14]), "pitch bend"),
        (kinds(&[12]), "program changes"),
        (kinds(&[10, 13]), "aftertouch"),
        (kinds(&[15]), "system exclusive data"),
        (
            midi.events.iter().any(|e| e.meta.is_some_and(other)),
            "texts, cues and key signatures",
        ),
        (
            changed,
            "performance as it was played before it was changed",
        ),
    ];
    let lost = lost.into_iter().filter(|l| l.0).map(|l| l.1.to_owned());
    let mut unlisted = Vec::new();
    let ringing_cuts = unplaced_clips.len() - windows;
    let (mut muted, mut muted_cuts) = (0, 0);
    for (index, clip) in t
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.muted && c.holds_notes())
    {
        let label = format!("{}-{:02}", t.name, index + 1);
        match unplaced(clip, label, ppq, score) {
            Ok(copies) => {
                muted += 1;
                muted_cuts += copies.len() - 1;
                unplaced_clips.extend(copies);
            }
            Err(why) => unlisted.push(format!(
                "muted MIDI clip {} left out because of {why}",
                index + 1
            )),
        }
    }
    let counted = [
        (short, "notes without any length, which are left out"),
        (
            ringing_cuts,
            "extra Clip List boundaries in ringing MIDI clips to keep sustain and modulation separate",
        ),
        (
            muted_cuts,
            "extra Clip List boundaries in muted MIDI clips to keep sustain and modulation separate",
        ),
        (
            separated.unwrap_or_default(),
            "extra MIDI clip boundaries to keep sustain and modulation separate",
        ),
        (
            joined,
            "edges between MIDI clips that a note rings across on the playlist",
        ),
        (
            windows,
            "MIDI clip boundaries stored separately in the Clip List to preserve ringing notes on the playlist",
        ),
    ];
    let lost = lost
        .chain(unmoved)
        .chain(counts(&counted))
        .chain(unlisted)
        .collect();
    let part = Part {
        phrases,
        muted,
        unplaced: unplaced_clips,
        played,
        controls,
    };
    Ok((part, lost))
}
fn phrase(
    name: Option<String>,
    (at, end): (u64, u64),
    notes: Vec<(u64, Note)>,
    controls: Vec<(u64, Control)>,
) -> Phrase {
    let controls = controls.into_iter().map(|c| c.1).collect::<Vec<_>>();
    // The end is not in the clip any more.
    let last = controls.iter().map(|c| c.at as u64 + 1).max().unwrap_or(0);
    let notes = notes.into_iter().map(|n| n.1).collect::<Vec<_>>();
    Phrase {
        name: name.unwrap_or_default(),
        at: controls.iter().map(|c| c.at as u64).fold(at, u64::min),
        end: notes.iter().map(|n| n.end).fold(end.max(last), u64::max),
        notes,
        controls,
    }
}
fn counts(all: &[(usize, &str)]) -> Vec<String> {
    let all = all.iter().filter(|c| c.0 > 0);
    all.map(|(n, what)| format!("{what} ({n})")).collect()
}
/// What of these notes does not come back from the file as it was played.
pub(super) fn differences(opened: &Session, track: usize, part: &Part) -> Result<Vec<String>> {
    let score = Score::compile(opened)?;
    let (there, _) = heard(opened, &score, track)?;
    let back = streams(opened, track)?.0.into_iter().map(|c| c.1);
    let back = back.collect::<Vec<_>>();
    let all = |all: &[Control]| {
        let all = all.iter();
        let all = all.map(|c| Ok((super::reduce(c.at)?, c.number, c.value)));
        all.collect::<Result<Vec<_>>>()
    };
    let (moved, back) = (all(&part.controls)?, all(&back)?);
    let strays = moved.iter().zip(&back).filter(|(a, b)| a != b).count();
    let strays = strays + moved.len().abs_diff(back.len());
    // Places are as fine as opening has them, and tell which notes are the same.
    let sorted = |notes: Vec<Note>| -> Result<BTreeMap<_, Vec<_>>> {
        let mut all = BTreeMap::<_, Vec<_>>::new();
        for n in notes {
            let [at, end] = [n.at, n.end].map(|t| super::reduce(t as i64));
            let rest = [n.velocity, n.release, n.channel];
            let rest = (rest, score.tick_at_frame(n.stop)?);
            all.entry((at?, n.key, end?)).or_default().push(rest);
        }
        all.values_mut().for_each(|all| all.sort_unstable());
        Ok(all)
    };
    let own = sorted(part.played.clone())?;
    let mut there = sorted(there.into_iter().map(|n| n.1).collect())?;
    let (mut missing, mut sounding, mut differ) = (0, 0, [0; 3]);
    for (place, own) in own {
        let back = there.remove(&place).unwrap_or_default();
        missing += own.len().saturating_sub(back.len());
        for (a, b) in own.iter().zip(back) {
            (0..3).for_each(|n| differ[n] += usize::from(a.0[n] != b.0[n]));
            // Frames and ticks are not the same places.
            sounding += usize::from(a.1.abs_diff(b.1) > 2);
        }
    }
    Ok(counts(&[
        (
            part.muted,
            "muted MIDI clip placements and mute states. These clips are in the Clip List only",
        ),
        (missing, "notes, which are missing or end elsewhere there"),
        (
            sounding,
            "notes that sound for another time, by the sustain pedal",
        ),
        (differ[0], "notes with another velocity"),
        (differ[1], "release velocities, which do not come back"),
        (differ[2], "MIDI channels"),
        (strays, "moves of controllers"),
    ]))
}

/// A place in the format, or a length, which looks the same but for where it counts from.
fn musical(tick: u64) -> [u8; 8] {
    (tick | 1 << 62).to_le_bytes()
}
/// The notes of a clip, which real sessions have one after the other in one table.
fn chunk(phrase: &Phrase, id: &Id) -> Result<Vec<u8>> {
    let notes = &phrase.notes;
    let count = u32::try_from(notes.len())?.to_le_bytes();
    let mut list = count.to_vec();
    for n in notes {
        list.extend(musical(TICK_ORIGIN + n.at - phrase.at));
        list.push(n.key);
        list.extend(musical(n.end - n.at));
        list.extend([n.velocity, n.release]);
        // Nothing moved since it was played.
        list.extend([musical(0), musical(0)].concat());
    }
    // How they were played.
    list.extend(count);
    list.extend(11u32.to_le_bytes());
    for n in notes {
        list.push(n.key);
        list.extend(musical(n.end - n.at));
        list.extend([n.velocity, n.release]);
    }
    list.extend(count);
    list.extend([1, 0, 1, 0, 0, 0]);
    list.resize(list.len() + notes.len(), 0);
    let framed = |name: &[u8], version: u8, body: Vec<u8>| -> Result<Vec<u8>> {
        let size = u32::try_from(body.len())?.to_le_bytes();
        Ok([name, &[version, 0], &size, &body].concat())
    };
    let rows = phrase.controls.iter().map(|c| {
        let at = musical(TICK_ORIGIN + c.at as u64 - phrase.at);
        [&at[..], &u32::from(c.value).to_le_bytes()].concat()
    });
    let count = u32::try_from(phrase.controls.len())?.to_le_bytes();
    let rows = [count.to_vec(), rows.collect::<Vec<_>>().concat()].concat();
    let moves = match phrase.controls.first() {
        None => vec![0; 4],
        Some(c) => {
            if phrase.controls.iter().any(|other| other.number != c.number) {
                return Err("a MIDI clip has more than one controller type".into());
            }
            let kind = framed(b"Mdss", 1, vec![2, c.number, 0, 0, 0])?;
            let list = [kind, framed(b"MdCD", 1, rows)?].concat();
            [vec![1, 0, 0, 0], framed(b"MdCDS", 2, list)?].concat()
        }
    };
    let end = framed(b"MdTEL", 1, vec![0; 4])?;
    let all = [
        framed(b"MdNLB", 3, list)?,
        moves,
        framed(b"MdES", 1, end)?,
        vec![0; 4],
        TAG.to_le_bytes().to_vec(),
        id.to_vec(),
        vec![1],
    ];
    framed(b"MdChun", 1, all.concat())
}
/// The row of a clip with these notes.
fn clip(phrase: &Phrase, chunk: usize, origin: u64) -> Result<Node> {
    let at = origin
        .checked_add(phrase.at)
        .ok_or("MIDI clip position overflow")?;
    let (long, place) = (packed(phrase.end - phrase.at), packed(at));
    let mut core = text(&phrase.name);
    let width = place.len() as u8;
    core.extend([1, 0x51, (long.len() as u8) << 4, width << 4 | width, 0]);
    core.extend(&TICK_ORIGIN.to_le_bytes()[..5]);
    core.extend([long, place.clone(), place].concat());
    core.extend([0xfe, 0xff, 0, 0, 0, 0, 0xff, 0xff, 4, 0, 4, 0]);
    core.extend([0; 21]);
    core.extend([0xff, 0xff, 0xff, 0xff, 0, 0]);
    let parts = vec![
        Piece::Node(Node::new(0x2628, 4, core)),
        bytes(u32::try_from(chunk)?.to_le_bytes()),
    ];
    Ok(node(0x2633, 1, parts))
}
/// The row of a track with its clips, which count from `first` on.
fn playlist(name: &str, phrases: &[Phrase], first: usize, origin: u64) -> Result<Node> {
    let mut head = text(name);
    head.extend(u32::try_from(phrases.len())?.to_le_bytes());
    let mut parts = vec![bytes(head)];
    for (n, phrase) in (first..).zip(phrases) {
        let mut core = vec![0; 2];
        core.extend(u32::try_from(n)?.to_le_bytes());
        core.push(0);
        let at = TICK_ORIGIN
            .checked_add(origin)
            .and_then(|t| t.checked_add(phrase.at))
            .ok_or("MIDI placement overflow")?;
        core.extend(musical(at));
        core.extend([3, 0xfe, 0xff, 0, 0, 1, 0]);
        core.extend([0xff; 8]);
        core.extend([0; 5]);
        let core = Piece::Node(Node::new(0x104f, 10, core));
        parts.push(Piece::Node(node(0x1056, 1, vec![core])));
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
        Piece::Node(Node::new(0x103d, 4, own)),
        bytes(rest),
    ];
    parts.extend([Piece::Node(node(0x2502, 2, look)), bytes([2])]);
    Ok(node(0x1057, 3, parts))
}
/// How the track shows in the Edit window, without a color and comments.
fn view(place: u32) -> Node {
    let box_of = |on: u8| {
        let none = Piece::Node(node(0x2037, 1, vec![]));
        Piece::Node(node(0x203a, 1, vec![none, bytes([on])]))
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
        Piece::Node(Node::new(0x2434, 1, vec![4, 0, 0, 0, 0, 0, 0, 60, 0])),
        bytes(place.to_le_bytes()),
        box_of(1),
        bytes([0, 1, 0, 0, 0]),
        Piece::Node(node(0x2580, 3, inner)),
        bytes([0; 8]),
    ];
    let all = vec![
        Piece::Node(node(0x2015, 21, lines)),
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
        vec![Piece::Node(node(0x200a, 10, all)), bytes(rest)],
    )
}
/// The strip of an Aux Input without a bus, as that of an Instrument track. `place` is
/// that among all tracks and `row` that among those with notes, both from 0.
fn strip(aux: &mut Node, place: usize, row: usize) -> Result<Node> {
    let wrong = "a strip has an unknown layout";
    let mut parts = std::mem::take(&mut aux.child(0x261b)?.parts);
    let Some(Piece::Bytes(tail)) = parts.pop() else {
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
        Piece::Node(Node::new(0x2036, 7, port)),
        bytes([1]),
        Piece::Node(lane(0, true)),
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
        Piece::Node(view(u32::try_from(place + 1)?)),
        bytes([0; 8]),
        Piece::Node(Node::new(0x206f, 2, vec![1, 0, 0, 0])),
        Piece::Node(node(0x2611, 1, out)),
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
            let Some(Piece::Bytes(end)) = row.parts.last_mut() else {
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
pub(super) fn write(raw: &[u8], tracks: &mut [(String, Part)]) -> Result<Vec<u8>> {
    let doc = Document::decode(raw)?;
    let origin = u64::try_from(doc.song_tick())?;
    let mixer = doc.mixer?.ok_or("the file has no mixer")?;
    let mut tree = tree::Document::read(raw)?;
    let seed = sha256(raw);
    // In the order of the mixer.
    let place = |name: &String| mixer.strips.iter().position(|s| s.name == *name);
    tracks.sort_by_key(|t| place(&t.0));
    let (mut chunks, mut clips, mut lists) = (vec![], vec![], vec![]);
    for (
        row,
        (
            name,
            Part {
                phrases, unplaced, ..
            },
        ),
    ) in tracks.iter().enumerate()
    {
        let n = place(name).ok_or("a strip has no name of its own")?;
        let own = tree.table(0x2624)?.nodes().nth(n);
        let own = own.ok_or("a strip is missing")?;
        *own = strip(own, n, row)?;
        let look = &mixer.strips[n].look;
        let color = look.color.unwrap_or(looks::NONE);
        looks::put(own, Some(&look.comments), Some(color))?;
        listed(&mut tree, &mixer.strips[n].id)?;
        lists.push(playlist(name, phrases, clips.len(), origin)?);
        for phrase in phrases.iter().chain(unplaced) {
            let n = clips.len();
            let id = super::add::identifier(&format!("{seed} notes {n}"));
            chunks.push(chunk(phrase, &id)?);
            clips.push(clip(phrase, n, origin)?);
        }
    }
    let list = |kind, rows: Vec<Node>| -> Result<Node> {
        let count = bytes(u32::try_from(rows.len())?.to_le_bytes());
        let rows = rows.into_iter().map(Piece::Node);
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
    match named {
        true => Ok(out),
        false => Err("the tracks do not open as they were written".into()),
    }
}
