//! Commands on chosen notes and time. The MIDI Editor windows and the
//! instrument tracks of the Edit window give the same ones.
use super::*;
use brotools_engine::{
    NoteChange, NoteWrite, Past, Release,
    midi::{Event, NoteEdit, Played, Score},
};
use roll::{Did, Edits, Hand, Id, Value, trimmed};
use rulers::Bars;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Notes and controllers on their way to another place. Ticks count from
/// where the copied part began.
#[derive(Clone, Default)]
pub(super) struct Held {
    /// Every track that was copied from, silent ones too.
    tracks: BTreeSet<usize>,
    notes: Vec<(usize, NoteEdit, Kin)>,
    controllers: Vec<(usize, Vec<Event>)>,
    length: u64,
    /// Time was copied, not only notes.
    timed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Do {
    Clear,
    Cut,
    Copy,
    Paste,
    Merge,
    Duplicate,
    All,
    Separate,
    Consolidate,
    /// Rows up or down, and whether the notes themselves stay.
    Transpose(i8, bool),
    Octave(i8, bool),
    /// Steps of the scale of the key signature.
    InKey(i8, bool),
    Louder(i32),
    Nudge(bool),
    Mute(bool),
    /// Move the end, or else the start, one grid step or the next larger one.
    Trim {
        end: bool,
        later: bool,
        large: bool,
    },
    /// Go to the next or the previous note, and whether the others stay chosen.
    Step(bool, bool),
}

/// Where a command works.
pub(super) struct Reach<'a> {
    pub tracks: &'a [usize],
    pub pencil: &'a [usize],
    pub grid: Value,
    /// The rows a semitone moves along, highest first.
    pub keys: &'a [u8],
}

/// The spot dialog of one note.
pub(super) struct Spot {
    /// The window that asked, or none for the main one.
    pub owner: Option<u64>,
    id: Id,
    end: Option<bool>,
    text: String,
    error: String,
    /// The place as it was shown, and the exact tick behind it.
    from: (String, u64),
    /// The track as it was, since the note is known by its event.
    seen: Arc<Vec<Event>>,
}
impl Spot {
    #[cfg(test)]
    pub fn pretend() -> Self {
        Self {
            owner: None,
            id: Default::default(),
            end: None,
            text: String::new(),
            error: String::new(),
            from: Default::default(),
            seen: Default::default(),
        }
    }
    fn current(&self, doc: &Session) -> bool {
        let midi = doc.tracks.get(self.id.0).and_then(|t| t.midi.as_ref());
        midi.is_some_and(|m| Arc::ptr_eq(&m.events, &self.seen))
    }
}

/// The command a key stands for while notes have the focus.
pub(super) fn key_command(i: &egui::InputState, any: bool) -> Option<Do> {
    use egui::Event as E;
    i.events.iter().find_map(|event| match event {
        E::Copy => any.then_some(Do::Copy),
        E::Cut => any.then_some(Do::Cut),
        E::Paste(_) => Some(Do::Paste),
        E::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => struck(*key, *modifiers, any),
        _ => None,
    })
}
/// The same for one key, with what was held as it went down.
fn struck(key: egui::Key, m: egui::Modifiers, any: bool) -> Option<Do> {
    use egui::Key;
    let start = start::is_held(m);
    if start && any && !m.alt && !m.shift && matches!(key, Key::C | Key::X) {
        return Some(if key == Key::C { Do::Copy } else { Do::Cut });
    }
    if m.command && !m.alt && !m.shift && !start {
        match key {
            Key::V => return Some(Do::Paste),
            Key::E => return Some(Do::Separate),
            Key::C if any => return Some(Do::Copy),
            Key::X if any => return Some(Do::Cut),
            Key::B if any => return Some(Do::Clear),
            Key::D if any => return Some(Do::Duplicate),
            _ => {}
        }
    }
    if !any {
        return None;
    }
    match key {
        Key::Delete | Key::Backspace if !m.command && !start => Some(Do::Clear),
        Key::ArrowUp | Key::ArrowDown if start && (m.command || m.shift) => None,
        Key::ArrowUp | Key::ArrowDown => {
            let up = if key == Key::ArrowUp { 1 } else { -1 };
            if start {
                return Some(Do::InKey(up, m.alt));
            }
            Some(match (m.command, m.shift) {
                (true, large) => Do::Louder(i32::from(up) * if large { 15 } else { 5 }),
                (_, true) => Do::Octave(up, m.alt),
                _ => Do::Transpose(up, m.alt),
            })
        }
        Key::ArrowLeft | Key::ArrowRight if !m.command => {
            let later = key == Key::ArrowRight;
            match (m.alt, start) {
                (true, true) => None,
                (false, false) => Some(Do::Step(later, m.shift)),
                _ => Some(Do::Trim {
                    end: !start,
                    later,
                    large: m.shift,
                }),
            }
        }
        _ => None,
    }
}

impl Studio {
    /// One change of MIDI, as one undo step. Returns the notes it wrote.
    pub(super) fn edit_midi(
        &mut self,
        edit: impl FnOnce(&mut Session) -> Result<BTreeSet<Id>>,
    ) -> Result<BTreeSet<Id>> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let written = edit(&mut next)?;
        if next != before {
            // The track stays the target, although its content is new.
            let target = self.paste_target;
            self.refresh(next, self.path.clone(), self.pool.clone())?;
            self.paste_target = target;
            self.history.record(before);
            self.status.clear();
        }
        Ok(written)
    }
    /// Carry out what the mouse did. What concerns the view comes back.
    pub(super) fn obey(&mut self, hand: &mut Hand, owner: Option<u64>, did: Vec<Did>) -> Vec<Did> {
        let mut left = Vec::new();
        for did in did {
            match did {
                Did::Edit(_) | Did::Draw(_) | Did::Copy(_) => {
                    match self.edit_midi(|doc| match did {
                        Did::Copy(all) => copy(doc, all),
                        Did::Edit(edits) | Did::Draw(edits) => write(doc, edits),
                        _ => Ok(BTreeSet::new()),
                    }) {
                        Ok(written) => {
                            hand.time(None);
                            if let (Some(doc), false) = (&self.doc, written.is_empty()) {
                                hand.choose(doc, written);
                            }
                        }
                        Err(e) => self.status = format!("Error · {e}"),
                    }
                }
                Did::Seek(tick) => {
                    let Some(doc) = &self.doc else { continue };
                    let frame = Bars::new(doc, &self.score).frame(tick);
                    self.seek_exactly(tick, frame);
                }
                Did::Sound(track, key, velocity) | Did::Preview(track, key, velocity) => {
                    self.sound_note(track, key, velocity)
                }
                Did::Endless => {
                    self.status =
                        "Error · This note has no end, so it can only be looked at.".into();
                }
                Did::Crowd => {
                    self.status = format!(
                        "Error · One stroke draws up to {} notes. Choose a wider grid or draw less.",
                        roll::ROW
                    );
                }
                Did::Spot(id, end) => {
                    let Some(doc) = &self.doc else { continue };
                    let Some(note) = roll::read(doc, &self.score, id) else {
                        continue;
                    };
                    let after = if end == Some(true) { note.length } else { 0 };
                    let tick = note.tick + after;
                    let text = Bars::new(doc, &self.score).written_tick(tick);
                    let midi = doc.tracks[id.0].midi.as_ref();
                    let Some(seen) = midi.map(|m| m.events.clone()) else {
                        continue;
                    };
                    self.editors.spot = Some(Spot {
                        owner,
                        id,
                        end,
                        from: (text.clone(), tick),
                        text,
                        error: String::new(),
                        seen,
                    });
                }
                other => left.push(other),
            }
        }
        left
    }
    /// Send the cursor to a tick, whose frame this is. New notes go to that very
    /// tick for as long as the cursor stays there.
    pub(super) fn seek_exactly(&mut self, tick: u64, frame: u64) {
        self.action(Action::Place(frame));
        // A recording or a loop does not let it go anywhere.
        if self.insertion() == frame.min(self.end) {
            self.editors.mark = Some((tick, self.insertion()));
        }
    }
    /// Returns whether the command was carried out.
    pub(super) fn note_command(&mut self, hand: &mut Hand, reach: &Reach, act: Do) -> bool {
        let done = self.try_note_command(hand, reach, act);
        if let Err(e) = &done {
            self.status = format!("Error · {e}");
        }
        done.is_ok()
    }
    pub(super) fn try_note_command(
        &mut self,
        hand: &mut Hand,
        reach: &Reach,
        act: Do,
    ) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        hand.watch(doc);
        hand.fill(doc, &self.score, reach.tracks);
        // What chosen time covers, where the command is about that time.
        let covered = hand.covered(reach.tracks);
        let bars = Bars::new(doc, &self.score);
        let score = &self.score;
        let span = hand.span.clone();
        let notes: Vec<(Id, NoteEdit)> = hand
            .chosen
            .iter()
            .filter_map(|id| Some((*id, roll::read(doc, score, *id)?)))
            .collect();
        if notes.len() < hand.chosen.len() && !matches!(act, Do::All | Do::Step(..)) {
            return Err("a chosen note has no end, so it can only be looked at".into());
        }
        let cursor = self.editors.insertion(self.insertion(), &bars);
        let mut edits: Vec<(usize, NoteWrite)> = Vec::new();
        match act {
            Do::All => {
                let ids = |&t: &usize| {
                    let notes = score.notes.get(t).into_iter().flatten();
                    notes.map(move |n| (t, n.on))
                };
                let all = reach.tracks.iter().flat_map(ids).collect();
                let ends = reach
                    .tracks
                    .iter()
                    .filter_map(|&t| roll::events(doc, t).last());
                let end = ends.map(|e| e.tick).max().unwrap_or(0);
                hand.choose(doc, all);
                hand.time(Some(0..end + 1));
                return Ok(());
            }
            Do::Step(later, more) => {
                let mut all: Vec<(u64, u8, Id)> = Vec::new();
                for &t in reach.tracks {
                    let events = roll::events(doc, t);
                    for n in score.notes.get(t).into_iter().flatten() {
                        all.push((events[n.on].tick, n.key, (t, n.on)));
                    }
                }
                all.sort_unstable();
                let mut at = all.iter().enumerate();
                let now = |(_, n): &(usize, &(u64, u8, Id))| hand.chosen.contains(&n.2);
                let next = match later {
                    true => at.rfind(now).map(|(n, _)| n + 1),
                    false => at.find(now).and_then(|(n, _)| n.checked_sub(1)),
                };
                let Some(&(_, key, id)) = next.and_then(|n| all.get(n)) else {
                    return Ok(());
                };
                let mut chosen = BTreeSet::from([id]);
                if more {
                    chosen.extend(&hand.chosen);
                }
                hand.choose(doc, chosen);
                hand.time(None);
                let velocity = roll::read(doc, score, id).map_or(90, |n| n.velocity);
                self.sound_note(id.0, key, velocity);
                return Ok(());
            }
            Do::Copy | Do::Cut => {
                let held = take(doc, score, &covered, &notes, span.clone())?;
                if act == Do::Cut {
                    self.clear_notes(hand, &covered, span)?;
                }
                // There is one clipboard, whatever is in it.
                self.editors.held = Some(held);
                self.clipboard = None;
                return Ok(());
            }
            Do::Clear => return self.clear_notes(hand, &covered, span),
            Do::Duplicate => {
                let held = take(doc, score, &covered, &notes, span.clone())?;
                let first = notes.iter().map(|n| n.1.tick).min().unwrap_or(0);
                let at = span.map_or(first + held.length, |s| s.end);
                let same = held.tracks.iter().map(|t| (*t, *t)).collect();
                return self.put(hand, &held, &same, at, held.timed);
            }
            Do::Paste | Do::Merge => {
                let held = self.editors.held.clone();
                let held = held.ok_or("copy some notes first")?;
                let to = held.places(reach)?;
                let at = span.map_or(cursor, |s| s.start);
                return self.put(hand, &held, &to, at, act == Do::Paste);
            }
            Do::Separate => {
                let cuts = span.map_or(vec![cursor], |s| vec![s.start, s.end]);
                let mut all = Vec::new();
                for &t in &covered {
                    for n in score.notes.get(t).into_iter().flatten() {
                        let id = (t, n.on);
                        if hand.chosen.is_empty()
                            || hand.span.is_some()
                            || hand.chosen.contains(&id)
                        {
                            all.extend(roll::read(doc, score, id).map(|n| (id, n)));
                        }
                    }
                }
                for ((t, on), note) in all {
                    let end = note.tick + note.length;
                    let mut at = note.tick;
                    let mut old = Some(on);
                    let inside = cuts.iter().filter(|c| (note.tick + 1..end).contains(c));
                    let stops: Vec<u64> = inside.copied().chain([end]).collect();
                    if stops.len() < 2 {
                        continue;
                    }
                    let (ends, was) = part_of(doc, score, (t, on));
                    for stop in stops {
                        let part = NoteEdit {
                            tick: at,
                            length: stop - at,
                            ..note
                        };
                        let past = Past::Of(was.clone());
                        edits.push((t, ((old.take(), Some(part)), ends, past)));
                        at = stop;
                    }
                }
                if edits.is_empty() {
                    return Err("no note crosses this place".into());
                }
            }
            Do::Consolidate => {
                let mut runs: BTreeMap<_, Vec<(usize, NoteEdit)>> = BTreeMap::new();
                for ((t, on), note) in notes {
                    let run = runs.entry((t, note.channel, note.key)).or_default();
                    run.push((on, note));
                }
                runs.retain(|_, run| run.len() > 1);
                for ((t, ..), mut run) in runs {
                    run.sort_by_key(|n| n.1.tick);
                    let end = run.iter().map(|n| n.1.tick + n.1.length).max();
                    let first = run[0].1;
                    let whole = NoteEdit {
                        length: end.unwrap_or(0) - first.tick,
                        ..first
                    };
                    let past = Past::Of(part_of(doc, score, (t, run[0].0)).1);
                    edits.push((t, ((Some(run[0].0), Some(whole)), None, past)));
                    let rest = run[1..].iter();
                    edits.extend(rest.map(|n| (t, plain((Some(n.0), None)))));
                }
                if edits.is_empty() {
                    return Err("choose two or more notes of one pitch".into());
                }
            }
            Do::Transpose(by, copy) | Do::Octave(by, copy) | Do::InKey(by, copy) => {
                let octave = matches!(act, Do::Octave(..));
                let in_key = matches!(act, Do::InKey(..)).then(|| doc.steps_in_key());
                let goes = |key: u8, tick: u64| -> Option<u8> {
                    if let Some(steps) = &in_key {
                        let to = steps(key.into(), tick, by.into());
                        return u8::try_from(to).ok().filter(|k| *k < 128);
                    }
                    if octave {
                        let to = i16::from(key) + i16::from(by) * 12;
                        return u8::try_from(to).ok().filter(|k| *k < 128);
                    }
                    let at = reach.keys.iter().position(|k| *k == key)?;
                    reach
                        .keys
                        .get(at.checked_add_signed(-isize::from(by))?)
                        .copied()
                };
                for ((t, on), note) in notes {
                    let key =
                        goes(note.key, note.tick).ok_or("the notes are at the last key already")?;
                    let new = Some(NoteEdit { key, ..note });
                    let write = match copy {
                        true => copied(new, kin(doc, score, (t, on))),
                        false => plain((Some(on), new)),
                    };
                    edits.push((t, write));
                }
                if in_key.is_some() && clash(doc, score, &edits) {
                    return Err("two notes would be at one pitch at once".into());
                }
            }
            Do::Louder(by) => edits.extend(
                notes
                    .into_iter()
                    .map(|((t, on), n)| (t, plain((Some(on), Some(roll::louder(n, by)))))),
            ),
            Do::Mute(on) => {
                let written = self.edit_midi(|d| d.mute_notes(&hand.chosen, on))?;
                if let Some(doc) = &self.doc {
                    hand.choose(doc, written);
                }
                return Ok(());
            }
            Do::Nudge(later) => {
                let Some(first) = notes.iter().map(|(_, n)| n.tick).min() else {
                    return Ok(());
                };
                let frame = score.frame_at_tick(first)?;
                let to = self
                    .nudge_value()
                    .from(frame, later, &bars)
                    .filter(|f| *f >= score.start())
                    .ok_or("the nudge leaves the MIDI timeline")?;
                let delta =
                    i128::from(score.tick_at_frame(to)?) - i128::from(score.tick_at_frame(frame)?);
                if delta == 0 || (delta > 0) != later {
                    return Err("choose a nudge of at least one MIDI tick".into());
                }
                for ((t, on), mut note) in notes {
                    note.tick = u64::try_from(i128::from(note.tick) + delta)?;
                    note.tick
                        .checked_add(note.length)
                        .filter(|v| *v <= Bars::LAST)
                        .ok_or("the nudge leaves the MIDI timeline")?;
                    edits.push((t, plain((Some(on), Some(note)))));
                }
            }
            Do::Trim { end, later, large } => {
                let grid = match large {
                    true => reach.grid.step(true),
                    false => reach.grid,
                };
                for ((t, on), note) in notes {
                    let step = i64::try_from(grid.ticks(&bars, note.tick)).unwrap_or(i64::MAX);
                    let by = if later { step } else { -step };
                    edits.push((t, plain((Some(on), Some(trimmed(note, end, by))))));
                }
            }
        }
        if edits.is_empty() {
            return Ok(());
        }
        let sound = matches!(act, Do::Transpose(..) | Do::Octave(..) | Do::InKey(..))
            .then(|| edits.first().and_then(|e| Some((e.0, e.1.0.1?))))
            .flatten();
        let written = self.edit_midi(|doc| write_all(doc, edits))?;
        if let Some(doc) = &self.doc {
            if matches!(act, Do::Nudge(_)) {
                hand.keep(doc, &self.score, reach.tracks, written);
            } else {
                hand.choose(doc, written);
            }
        }
        if let Some((track, note)) = sound {
            self.sound_note(track, note.key, note.velocity);
        }
        Ok(())
    }
    /// Chosen time loses its controllers too.
    fn clear_notes(
        &mut self,
        hand: &mut Hand,
        tracks: &[usize],
        span: Option<Range<u64>>,
    ) -> Result<()> {
        let chosen = hand.chosen.clone();
        self.edit_midi(|doc| {
            write(
                doc,
                chosen.iter().map(|n| (n.0, (Some(n.1), None))).collect(),
            )?;
            for &t in tracks {
                if let Some(span) = &span {
                    doc.clear_events(t, span.clone())?;
                }
            }
            Ok(BTreeSet::new())
        })?;
        if let Some(doc) = &self.doc {
            hand.choose(doc, BTreeSet::new());
        }
        hand.span = span;
        Ok(())
    }
    /// Lay held notes down at a tick, in place of what is there or with it.
    fn put(
        &mut self,
        hand: &mut Hand,
        held: &Held,
        to: &BTreeMap<usize, usize>,
        at: u64,
        replace: bool,
    ) -> Result<()> {
        let end = at.checked_add(held.length).ok_or("tick overflow")?;
        let written = self.edit_midi(|doc| {
            let tracks: BTreeSet<usize> = to.values().copied().collect();
            let known = |t: &usize| doc.tracks.get(*t).is_some_and(|t| t.midi.is_some());
            if !tracks.iter().all(known) {
                return Err("the tracks these notes came from are gone".into());
            }
            if replace {
                let score = Score::compile(doc)?;
                let mut old = Edits::new();
                for &t in &tracks {
                    let events = roll::events(doc, t);
                    for n in &score.notes[t] {
                        if (at..end).contains(&events[n.on].tick) {
                            old.push((t, (Some(n.on), None)));
                        }
                    }
                }
                write(doc, old)?;
                for &t in tracks.iter().filter(|_| held.timed) {
                    doc.clear_events(t, at..end)?;
                }
            }
            for (t, events) in &held.controllers {
                let moved = events.iter().map(|e| Event {
                    tick: at + e.tick,
                    ..e.clone()
                });
                doc.add_events(to[t], moved.collect())?;
            }
            let notes = held.notes.iter().map(|(t, n, kin)| {
                let tick = at + n.tick;
                (to[t], copied(Some(NoteEdit { tick, ..*n }), kin.clone()))
            });
            write_all(doc, notes)
        })?;
        if let Some(doc) = &self.doc {
            hand.choose(doc, written);
        }
        // Tracks beside the ones written on are no part of it.
        hand.time(held.timed.then_some(at..end));
        hand.scope = held.timed.then(|| to.values().copied().collect());
        Ok(())
    }

    /// Let one note of an instrument be heard, outside of playback.
    pub(super) fn sound_note(&mut self, track: usize, key: u8, velocity: u8) {
        if self.editors.silent || self.playback.is_some() && !self.paused {
            return;
        }
        if let Err(e) = self.try_sound(&[(track, 0, key, velocity)]) {
            self.status = format!("Error · This note cannot be heard: {e}");
        }
    }
    /// Play this beside the transport, which goes on later from where it was
    /// paused. The output has room for one of them.
    pub(super) fn start_audition(&mut self, player: Player) -> Result<Playback> {
        self.lend_output();
        self.open_out(player.sample_rate())?.audition(player, None)
    }
    pub(super) fn preview_audio(&mut self, player: Player) -> Result<Playback> {
        let Some((doc, name)) = self
            .doc
            .as_ref()
            .and_then(|d| d.grouping.audition.as_ref().map(|n| (d, n)))
        else {
            return self.start_audition(player);
        };
        let path = doc
            .outputs
            .iter()
            .find(|o| &o.name == name && o.wide.is_none())
            .ok_or("choose a mono or stereo audition path in I/O Setup")?;
        let pick = audio_io::Pick {
            first: path.first,
            stereo: path.stereo,
        };
        self.lend_output();
        self.open_out(player.sample_rate())?
            .audition(player, Some(pick))
    }
    /// End the transport's stream for a preview. A pause goes on afterwards,
    /// also one that an earlier preview ended.
    pub(super) fn lend_output(&mut self) {
        if let Some(play) = &self.playback {
            if !self.paused {
                return self.leave_off("Stopped");
            }
            let ctrl = play.ctrl.clone();
            self.follow_output();
            self.release("Paused");
            self.set_aside();
            self.landing = Some((ctrl, self.cursor));
        }
    }
    pub(super) fn scrub_notes(&mut self, ids: &[Id]) {
        self.editors.hush();
        if self.playback.is_some() && !self.paused
            || self.tape.live.is_some()
            || self.recording.is_some()
        {
            return;
        }
        if ids.is_empty() || self.editors.silent {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let notes = ids
            .iter()
            .filter_map(|&id| {
                let note = roll::read(doc, &self.score, id)?;
                Some((id.0, note.channel, note.key, note.velocity))
            })
            .collect::<Vec<_>>();
        if !notes.is_empty()
            && let Err(e) = self.try_sound(&notes)
        {
            self.status = format!("Error · MIDI Scrubber · {e}");
        }
    }
    fn try_sound(&mut self, notes: &[(usize, u8, u8, u8)]) -> Result<()> {
        let Some(doc) = &self.doc else { return Ok(()) };
        let mut grouped = BTreeMap::<usize, Vec<NoteChange>>::new();
        for &(track, channel, key, velocity) in notes {
            let Some(midi) = doc.tracks.get(track).and_then(|t| t.midi.as_ref()) else {
                continue;
            };
            let note = NoteEdit {
                channel,
                key,
                velocity,
                tick: 0,
                length: (u64::from(midi.ppq) * 3 / 5).max(1),
            };
            grouped.entry(track).or_default().push((None, Some(note)));
        }
        if grouped.is_empty() {
            return Ok(());
        }
        let mut small = Session {
            tracks: vec![],
            locations: vec![],
            minimum_frames: None,
            grouping: Default::default(),
            ..doc.clone()
        };
        for &track in grouped.keys() {
            let own = &doc.tracks[track];
            let mut one = brotools_engine::Track {
                clips: vec![],
                routing: Default::default(),
                gain_points: Default::default(),
                mute_points: Default::default(),
                pan_points: Default::default(),
                mute: false,
                take: None,
                frozen: None,
                props: Default::default(),
                ..own.clone()
            };
            // Side chains and buses are not there, and no beats are counted.
            let beats = Some(brotools_engine::plugins::Role::Beats);
            one.inserts.retain(|i| i.key.is_none() && i.role() != beats);
            let old = own.midi.as_ref().ok_or("missing instrument")?;
            let mut midi = brotools_engine::midi::MidiTrack::empty(old.ppq, &one.name);
            // The song counts in the same clock.
            midi.format = old.format;
            midi.patch = old.patch;
            one.midi = Some(midi);
            small.tracks.push(one);
        }
        for (i, changes) in grouped.values().enumerate() {
            small.edit_notes(i, changes)?;
        }
        let player = self.sounding(|s| small.audition(&s.path, &mut s.pool))?;
        self.editors.heard += notes.len();
        self.quiet_auditions();
        if self.deaf() {
            return Ok(());
        }
        let ring = self.start_audition(player)?;
        self.editors.ringing.push((ring, Instant::now()));
        Ok(())
    }

    /// Ask where a note goes in Spot mode.
    pub(super) fn spot_note(&mut self, ctx: &egui::Context, owner: Option<u64>, hand: &mut Hand) {
        if self.editors.spot.as_ref().is_none_or(|s| s.owner != owner) {
            return;
        }
        let Some(mut spot) = self.editors.spot.take() else {
            return;
        };
        if !self.doc.as_ref().is_some_and(|d| spot.current(d)) {
            self.status = "Error · The track changed, so the Spot dialog was closed.".into();
            return;
        }
        let mut done = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("spot note".into()).show(ctx, |ui| {
            ui.set_width(220.);
            ui.heading("Spot Dialog");
            ui.horizontal(|ui| {
                ui.label(if spot.end == Some(true) {
                    "End"
                } else {
                    "Start"
                });
                let field = egui::TextEdit::singleline(&mut spot.text).desired_width(110.);
                ui.add(field).request_focus();
            });
            ui.weak("Bars|Beats|Ticks");
            if !spot.error.is_empty() {
                ui.colored_label(C::LIGHT_RED, &spot.error);
            }
            ui.horizontal(|ui| {
                close |= ui.button("Cancel").clicked();
                done |= ui.button("OK").clicked();
            });
        });
        if close {
            return;
        }
        if done {
            match self.spot_to(&spot, hand) {
                Ok(()) => return,
                Err(e) => spot.error = e.to_string(),
            }
        }
        self.editors.spot = Some(spot);
    }
    fn spot_to(&mut self, spot: &Spot, hand: &mut Hand) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if !spot.current(doc) {
            return Err("this note is gone".into());
        }
        if spot.text.trim() == spot.from.0 {
            // The counter rounds, the note stays exactly where it is.
            return Ok(());
        }
        let to = Bars::new(doc, &self.score)
            .read(&spot.text)
            .ok_or("Type bars, beats and ticks, as in 2|1|000.")?;
        let note = roll::read(doc, &self.score, spot.id).ok_or("this note is gone")?;
        let edge = note.tick
            + if spot.end == Some(true) {
                note.length
            } else {
                0
            };
        let by = i64::try_from(to)? - i64::try_from(edge)?;
        let new = match spot.end {
            None => NoteEdit { tick: to, ..note },
            Some(end) => {
                let last = note.tick + note.length;
                if end && to <= note.tick || !end && to >= last {
                    return Err("A note has to end after it begins.".into());
                }
                trimmed(note, end, by)
            }
        };
        let (track, on) = spot.id;
        let written = self.edit_midi(|doc| write(doc, vec![(track, (Some(on), Some(new)))]))?;
        if let Some(doc) = &self.doc {
            hand.choose(doc, written);
        }
        Ok(())
    }
}
impl Held {
    pub(super) fn from_audio(notes: Vec<NoteEdit>) -> Self {
        let length = notes.iter().map(|n| n.tick + n.length).max().unwrap_or(0);
        Self {
            tracks: BTreeSet::from([0]),
            length,
            notes: notes.into_iter().map(|n| (0, n, (None, None))).collect(),
            ..Default::default()
        }
    }
    /// Where the copied tracks go: one to the track of the pencil, several
    /// to themselves while they are in view, or else to as many others.
    fn places(&self, reach: &Reach) -> Result<BTreeMap<usize, usize>> {
        let from = self.tracks.iter().copied();
        if self.tracks.len() == 1 {
            let to = reach.pencil.iter().find(|t| reach.tracks.contains(t));
            let to = to.ok_or("choose a track with the pencil to paste on")?;
            return Ok(from.map(|t| (t, *to)).collect());
        }
        if self.tracks.iter().all(|t| reach.tracks.contains(t)) {
            return Ok(from.map(|t| (t, t)).collect());
        }
        if self.tracks.len() == reach.tracks.len() {
            return Ok(from.zip(reach.tracks.iter().copied()).collect());
        }
        let count = self.tracks.len();
        Err(
            format!("these notes come from {count} tracks, so show {count} tracks to paste on")
                .into(),
        )
    }
}
/// Apply edits track by track. Returns where each written note begins.
pub(super) fn write(doc: &mut Session, edits: Edits) -> Result<BTreeSet<Id>> {
    write_all(doc, edits.into_iter().map(|(t, change)| (t, plain(change))))
}
/// Write notes that are copies of these.
fn copy(doc: &mut Session, all: Vec<(Id, NoteEdit)>) -> Result<BTreeSet<Id>> {
    let score = Score::compile(doc)?;
    let write = |(id, new): (Id, _)| (id.0, copied(Some(new), kin(doc, &score, id)));
    let all: Vec<_> = all.into_iter().map(write).collect();
    write_all(doc, all)
}
/// What a copy of a note takes along: how it ends and how it was played.
type Kin = (Option<Release>, Option<Box<Played>>);
fn kin(doc: &Session, score: &Score, (t, on): Id) -> Kin {
    let all = score.notes.get(t).map_or(&[][..], |n| n);
    let at = all.binary_search_by_key(&on, |n| n.on);
    let off = at.ok().and_then(|n| all[n].off);
    let midi = doc.tracks.get(t).and_then(|t| t.midi.as_ref());
    let ends = midi.zip(off).and_then(|(m, off)| m.release(off));
    let event = midi.and_then(|m| m.events.get(on));
    (ends, event.and_then(|e| e.was.clone()))
}
/// The same for a part of a note, or a whole made of several. Its length is
/// its own.
fn part_of(doc: &Session, score: &Score, id: Id) -> Kin {
    let (ends, was) = kin(doc, score, id);
    let was = was.map(|w| Played { length: None, ..*w });
    (ends, was.filter(|w| *w != Played::default()).map(Box::new))
}
fn copied(new: Option<NoteEdit>, (ends, was): Kin) -> NoteWrite {
    ((None, new), ends, Past::Of(was))
}
fn plain(change: NoteChange) -> NoteWrite {
    (change, None, Past::Own)
}
/// Whether a note that is written sounds at once with another of its pitch and channel, be
/// that written as well or there already.
fn clash(doc: &Session, score: &Score, edits: &[(usize, NoteWrite)]) -> bool {
    let gone = edits.iter().filter_map(|(t, w)| Some((*t, w.0.0?)));
    let gone = gone.collect::<BTreeSet<Id>>();
    let tracks = edits.iter().map(|e| e.0).collect::<BTreeSet<_>>();
    let rest = tracks.into_iter().flat_map(|t| {
        let all = score.notes.get(t).into_iter().flatten();
        all.map(move |n| (t, n.on))
    });
    let rest = rest.filter(|id| !gone.contains(id));
    let rest = rest.filter_map(|id| Some((id.0, roll::read(doc, score, id)?, false)));
    let new = edits.iter().filter_map(|(t, w)| Some((*t, w.0.1?, true)));
    let all = new.chain(rest).map(|(t, n, new)| {
        let end = n.tick + n.length.max(1);
        ((t, n.channel, n.key), n.tick, end, new)
    });
    let mut all = all.collect::<Vec<_>>();
    all.sort_unstable();
    // The last end so far of any note, and of a written one.
    let mut last = [0; 2];
    let mut pitch = None;
    all.into_iter().any(|(own, start, end, new)| {
        if pitch.replace(own) != Some(own) {
            last = [0; 2];
        }
        let hit = start < last[usize::from(!new)];
        last[0] = last[0].max(end);
        if new {
            last[1] = last[1].max(end);
        }
        hit
    })
}
fn write_all(
    doc: &mut Session,
    edits: impl IntoIterator<Item = (usize, NoteWrite)>,
) -> Result<BTreeSet<Id>> {
    let mut tracks: BTreeMap<usize, Vec<_>> = BTreeMap::new();
    for (track, change) in edits {
        tracks.entry(track).or_default().push(change);
    }
    let mut written = BTreeSet::new();
    for (track, changes) in tracks {
        let on = doc.write_notes(track, &changes)?;
        written.extend(on.into_iter().map(|on| (track, on)));
    }
    Ok(written)
}
pub(super) fn take(
    doc: &Session,
    score: &Score,
    tracks: &[usize],
    notes: &[(Id, NoteEdit)],
    span: Option<Range<u64>>,
) -> Result<Held> {
    if notes.iter().any(|n| n.1.length == 0) {
        let text = "a chosen note begins and ends at one tick, so it could not be pasted";
        return Err(text.into());
    }
    let first = notes.iter().map(|n| n.1.tick).min();
    let last = notes.iter().map(|n| n.1.tick + n.1.length).max();
    let range = match (&span, first, last) {
        (Some(span), ..) => span.clone(),
        (_, Some(first), Some(last)) => first..last,
        _ => return Err("choose some notes first".into()),
    };
    let mut held = Held {
        tracks: match span {
            Some(_) => tracks.iter().copied().collect(),
            None => notes.iter().map(|n| n.0.0).collect(),
        },
        length: range.end - range.start,
        timed: span.is_some(),
        ..Held::default()
    };
    for ((t, on), n) in notes {
        let tick = n.tick.checked_sub(range.start);
        let tick = tick.ok_or("a chosen note begins ahead of the selection")?;
        let kin = kin(doc, score, (*t, *on));
        held.notes.push((*t, NoteEdit { tick, ..*n }, kin));
    }
    for &t in tracks.iter().filter(|_| held.timed) {
        let mut events = doc.copy_events(t, range.clone());
        events.iter_mut().for_each(|e| e.tick -= range.start);
        if !events.is_empty() {
            held.controllers.push((t, events));
        }
    }
    Ok(held)
}
