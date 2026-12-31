//! The rows of the MIDI Event List: which events it shows, and how their
//! values are written and read.
use super::*;
use brotools_engine::{
    Controller,
    midi::{Event, Note, NoteEdit},
};
use rulers::{Bars, Units};

/// What an event is, as the View Filter tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Note,
    Bend,
    Mono,
    Poly,
    Program,
    Exclusive,
    Control(u8),
}
/// Those with a box of their own in the View Filter.
pub(super) const KINDS: [(Kind, &str); 6] = [
    (Kind::Note, "Notes"),
    (Kind::Bend, "Pitch Bend"),
    (Kind::Mono, "Mono Aftertouch"),
    (Kind::Poly, "Polyphonic Aftertouch"),
    (Kind::Program, "Program Change"),
    (Kind::Exclusive, "System Exclusive"),
];
/// Tempo, meter, names and the like belong to the rulers and the file.
pub(super) fn kind(event: &Event) -> Option<Kind> {
    Some(match event.status >> 4 {
        8 | 9 => Kind::Note,
        10 => Kind::Poly,
        11 => Kind::Control(event.data[0]),
        12 => Kind::Program,
        13 => Kind::Mono,
        14 => Kind::Bend,
        15 if event.meta.is_none() => Kind::Exclusive,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Way {
    #[default]
    All,
    Only,
    Except,
}
/// Which events the list shows. The others cannot be edited there either.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Filter {
    pub way: Way,
    /// In the order of `KINDS`.
    pub kinds: [bool; 6],
    pub controls: [(bool, u8); 8],
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            way: Way::All,
            kinds: [false; 6],
            controls: [1, 2, 4, 7, 10, 11, 64, 67].map(|n| (false, n)),
        }
    }
}
impl Filter {
    fn picks(&self, kind: Kind) -> bool {
        if let Kind::Control(n) = kind {
            return self.controls.contains(&(true, n));
        }
        let mut all = KINDS.iter().zip(self.kinds);
        all.any(|(k, on)| on && k.0 == kind)
    }
    pub fn shows(&self, kind: Kind) -> bool {
        match self.way {
            Way::All => true,
            Way::Only => self.picks(kind),
            Way::Except => !self.picks(kind),
        }
    }
    /// Notes that were just entered are always shown.
    pub fn admit_notes(&mut self) {
        match self.way {
            Way::All => {}
            Way::Only => self.kinds[0] = true,
            Way::Except => self.kinds[0] = false,
        }
    }
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    /// Its place among the events of the track.
    pub at: usize,
    /// Its place among the notes of the track, if it begins one.
    pub note: Option<usize>,
}
/// Every line, made once for each state of the track.
pub(super) struct Table {
    pub events: Arc<Vec<Event>>,
    pub filter: Filter,
    pub rows: Vec<Row>,
    /// How many there are without the filter.
    pub count: usize,
}
impl Table {
    pub fn new(events: &Arc<Vec<Event>>, notes: &[Note], filter: &Filter) -> Self {
        // The end of a note is part of its line.
        let mut ends = vec![false; events.len()];
        for off in notes.iter().filter_map(|n| n.off) {
            ends[off] = true;
        }
        let mut next = notes.iter().enumerate().peekable();
        let (mut rows, mut count) = (Vec::new(), 0);
        for (at, event) in events.iter().enumerate() {
            let note = next.next_if(|(_, n)| n.on == at).map(|(i, _)| i);
            let Some(kind) = kind(event).filter(|_| !ends[at]) else {
                continue;
            };
            count += 1;
            if filter.shows(kind) {
                rows.push(Row { at, note });
            }
        }
        Self {
            events: events.clone(),
            filter: filter.clone(),
            rows,
            count,
        }
    }
    /// The line of an event.
    pub fn find(&self, at: usize) -> Option<usize> {
        self.rows.binary_search_by_key(&at, |r| r.at).ok()
    }
    pub fn tick(&self, row: usize) -> Option<u64> {
        Some(self.events[self.rows.get(row)?.at].tick)
    }
    /// The first line at a tick or behind it, or else the last one.
    pub fn near(&self, tick: u64) -> Option<usize> {
        let before = |r: &Row| self.events[r.at].tick < tick;
        let at = self.rows.partition_point(before);
        Some(at.min(self.rows.len().checked_sub(1)?))
    }
    /// The last line that has come at a frame.
    pub fn reached(&self, frame: u64, bars: &Bars) -> Option<usize> {
        let come = |r: &Row| bars.frame(self.events[r.at].tick) <= frame;
        self.rows.partition_point(come).checked_sub(1)
    }
}

/// A value that can be typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Start,
    Key,
    Attack,
    Release,
    /// The length or the end, whichever is shown.
    Long,
    /// Of a controller, a bend or an aftertouch.
    Value,
}
pub(super) const NOTE: [Field; 5] = [
    Field::Start,
    Field::Key,
    Field::Attack,
    Field::Release,
    Field::Long,
];
/// What can be typed in a line. Nothing, where no command writes such events.
/// A note has to last for anything else about it to be written.
pub(super) fn fields(events: &[Event], at: usize, note: Option<&Note>) -> &'static [Field] {
    let off = note.and_then(|n| n.off).and_then(|off| events.get(off));
    match kind(&events[at]) {
        Some(Kind::Note) if off.is_some_and(|off| off.tick > events[at].tick) => &NOTE,
        Some(Kind::Note) if off.is_some() => &[Field::Long],
        Some(Kind::Bend | Kind::Mono | Kind::Control(_)) => &[Field::Start, Field::Value],
        _ => &[],
    }
}
/// The controller an event belongs to, and its value.
pub(super) fn controller(event: &Event) -> Option<(Controller, u8, u16)> {
    let channel = event.status & 15;
    let value = |n: usize| u16::from(event.data[n]);
    Some(match kind(event)? {
        Kind::Control(n) => (Controller::Number(n), channel, value(1)),
        Kind::Mono => (Controller::Pressure, channel, value(0)),
        Kind::Bend => (Controller::PitchBend, channel, value(1) << 7 | value(0)),
        _ => return None,
    })
}

/// A place in ticks, as the counter writes it.
pub(super) fn show_place(units: Units, tick: u64, bars: &Bars) -> String {
    if units != Units::Bars {
        return rulers::show(units, bars.frame(tick), bars);
    }
    let text = bars.written_tick(tick);
    let parts = text.split_once('|');
    let parts = parts.and_then(|(bar, rest)| Some((bar.parse().ok()?, rest)));
    match parts {
        Some((bar, rest)) => format!("{}|{rest}", bars.number(bar)),
        None => text,
    }
}
/// The tick of a place that is written like this.
pub(super) fn read_place(units: Units, text: &str, bars: &Bars) -> Result<u64> {
    if units == Units::Bars {
        let [bar, beat, tick] = beats::spot(text, bars)?;
        let tick = bars.read(&format!("{bar}|{beat}|{tick}"));
        return Ok(tick.ok_or("type bar|beat|tick")?);
    }
    let frame = rulers::read(units, text, bars).ok_or("this is no place on the time scale")?;
    if frame < bars.frame(0) {
        return Err("a note cannot begin ahead of the first bar".into());
    }
    let tick = bars.tick(frame);
    match bars.holds(tick) {
        true => Ok(tick),
        false => Err("this is too far away".into()),
    }
}
/// The time scale of a value, and whether notes show their ends instead of
/// their lengths. What is typed is read as it was when the field opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct How {
    pub units: Units,
    pub ends: bool,
}
/// How the end of a note is written, by its length or by its place.
pub(super) fn show_long(how: How, (tick, length): (u64, u64), bars: &Bars) -> String {
    let end = tick.saturating_add(length);
    match how.units {
        units if how.ends => show_place(units, end, bars),
        Units::Bars => bars.length_ticks(tick, end),
        units => rulers::show_length(units, bars.frame(tick), bars.frame(end), bars),
    }
}
/// The length of a note from this tick that is written like this.
pub(super) fn read_long(how: How, text: &str, tick: u64, bars: &Bars) -> Result<u64> {
    let end = match how.units {
        units if how.ends => read_place(units, text, bars)?,
        Units::Bars => {
            let parts = text.split('|').map(|p| p.trim().parse::<u64>().ok());
            let parts = parts.collect::<Option<Vec<_>>>().filter(|p| p.len() < 4);
            let mut parts = parts.ok_or("type a length as bars|beats|ticks")?;
            parts.resize(3, 0);
            let to = bars.on_ticks(tick, [parts[0], parts[1], parts[2]]);
            to.ok_or("this is too long")?
        }
        units => {
            let from = bars.frame(tick);
            let long = edit_dialogs::read_length(units, text, from, true, bars);
            let to = long.and_then(|l| from.checked_add(l));
            let end = bars.tick(to.ok_or("this is no length on the time scale")?);
            Some(end)
                .filter(|t| bars.holds(*t))
                .ok_or("this is too long")?
        }
    };
    let length = end.checked_sub(tick).filter(|l| *l > 0);
    Ok(length.ok_or("a note has to end after it begins")?)
}
pub(super) fn read_key(text: &str) -> Result<u8> {
    let key = midi_editor::key_number(text);
    Ok(key.ok_or("type a note as in C#3, or a number up to 127")?)
}
/// A velocity. A note cannot begin with none.
pub(super) fn read_velocity(text: &str, least: u8) -> Result<u8> {
    let value = text.trim().parse::<u8>().ok();
    let value = value.filter(|v| (least..=127).contains(v));
    value.ok_or_else(|| format!("type a velocity from {least} to 127").into())
}
/// Bends count from the middle, everything else from nothing.
pub(super) fn show_value(kind: Controller, value: u16) -> String {
    match kind {
        Controller::PitchBend => (i32::from(value) - 8192).to_string(),
        _ => value.to_string(),
    }
}
pub(super) fn read_value(kind: Controller, text: &str) -> Result<u16> {
    let (rest, most) = match kind {
        Controller::PitchBend => (8192, 16_383),
        _ => (0, i32::from(kind.most())),
    };
    let value = text.trim().parse::<i32>().ok();
    let value = value.and_then(|v| v.checked_add(rest));
    let value = value.filter(|v| (0..=most).contains(v));
    let wrong = || format!("type a value from {} to {}", -rest, most - rest);
    Ok(value.ok_or_else(wrong)? as u16)
}

/// What a line that is no note says under Event, and behind it.
pub(super) fn words(event: &Event) -> (String, String, String) {
    let word = |name: &str, value: String, info: &str| (name.into(), value, info.into());
    if let Some((kind, _, value)) = controller(event) {
        let (name, info) = match kind {
            Controller::Number(n) => (format!("CC {n}"), lanes::title(kind)),
            Controller::PitchBend => ("Bend".into(), lanes::title(kind)),
            Controller::Pressure => ("Touch".into(), lanes::title(kind)),
        };
        return (name, show_value(kind, value), info);
    }
    match (kind(event), event.data.as_slice()) {
        (Some(Kind::Poly), &[key, value]) => {
            let value = format!("{} {value}", midi_ops::key_name(key));
            word("Poly", value, "polyphonic aftertouch")
        }
        (Some(Kind::Program), &[number]) => word(
            "Prog",
            (u16::from(number) + 1).to_string(),
            "program change",
        ),
        (Some(Kind::Exclusive), data) => {
            word("SysEx", format!("{} bytes", data.len()), "system exclusive")
        }
        (_, &[key, _]) => word("Off", midi_ops::key_name(key), "note off without a note"),
        _ => word("", String::new(), ""),
    }
}

/// A note as its five values are written.
pub(super) fn show_note(
    field: Field,
    note: &NoteEdit,
    release: u8,
    how: How,
    bars: &Bars,
) -> String {
    match field {
        Field::Start => show_place(how.units, note.tick, bars),
        Field::Key => midi_ops::key_name(note.key),
        Field::Attack | Field::Value => note.velocity.to_string(),
        Field::Release => release.to_string(),
        Field::Long => show_long(how, (note.tick, note.length), bars),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::midi::Score;

    fn event(tick: u64, bytes: &[u8]) -> Event {
        Event {
            tick,
            status: bytes[0],
            meta: None,
            data: bytes[1..].to_vec(),
            was: None,
        }
    }
    /// One track at this resolution, at 48 kHz, with these events.
    fn session(ppq: u16, events: Vec<Event>) -> Session {
        let mut doc = blank();
        let mut track = brotools_engine::Track::auxiliary("Keys".into());
        track.routing.auxiliary = false;
        let mut midi = brotools_engine::midi::MidiTrack::empty(ppq, "Keys");
        let all = Arc::make_mut(&mut midi.events);
        let mut end = all.pop().unwrap();
        end.tick = events.last().map_or(0, |e| e.tick);
        all.extend(events);
        all.push(end);
        track.midi = Some(midi);
        doc.tracks.push(track);
        doc
    }
    fn table(doc: &Session, filter: &Filter) -> Table {
        let score = Score::compile(doc).unwrap();
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        Table::new(events, &score.notes[0], filter)
    }
    const LENGTH: How = How {
        units: Units::Bars,
        ends: false,
    };
    const END: How = How {
        ends: true,
        ..LENGTH
    };
    #[test]
    fn every_length_in_ticks_is_read_back_in_any_meter() {
        for ppq in [1, 7, 479, 481, 959, 960] {
            let meter = |tick: u64, beats: u8, unit: u8| Event {
                meta: Some(0x58),
                ..event(tick, &[0xff, beats, unit, 24, 8])
            };
            let q = u64::from(ppq);
            // The second one cuts a bar short.
            let doc = session(
                ppq,
                vec![meter(0, 3, 2), meter(5 * q, 7, 3), meter(12 * q, 4, 2)],
            );
            let score = Score::compile(&doc).unwrap();
            let bars = Bars::new(&doc, &score);
            for from in [0, 1, q / 2, 2 * q + 1, 5 * q, 9 * q] {
                for length in (1..q * 20).step_by((q as usize * 20 / 400).max(1)) {
                    for how in [LENGTH, END] {
                        let text = show_long(how, (from, length), &bars);
                        let read = read_long(how, &text, from, &bars).unwrap();
                        assert_eq!(read, length, "{ppq} {from} {text} {how:?}");
                    }
                }
            }
        }
    }
    #[test]
    fn a_length_in_beats_is_exact_where_ticks_are_finer_than_frames() {
        // A thousand beats a minute, more than five ticks to a frame.
        let tempo = Event {
            meta: Some(0x51),
            ..event(0, &[0xff, 0x00, 0xea, 0x60])
        };
        let doc = session(16_000, vec![tempo]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        for from in 0..12 {
            assert_eq!(read_long(LENGTH, "0|1|0", from, &bars).unwrap(), 16_000);
            assert_eq!(show_long(LENGTH, (from, 16_000), &bars), "0|1|000");
            assert_eq!(show_long(LENGTH, (from, 15_999), &bars), "0|0|959");
        }
    }
    #[test]
    fn a_note_without_a_length_can_only_be_given_one() {
        for off in [[0x80, 60, 0], [0x90, 60, 0]] {
            let doc = session(480, vec![event(5, &[0x90, 60, 9]), event(5, &off)]);
            let score = Score::compile(&doc).unwrap();
            let events = &doc.tracks[0].midi.as_ref().unwrap().events;
            let note = &score.notes[0][0];
            assert_eq!(fields(events, note.on, Some(note)), [Field::Long]);
        }
    }
    #[test]
    fn a_note_is_one_line_and_nothing_else_is_left_out() {
        let doc = session(
            480,
            vec![
                event(0, &[0x80, 50, 0]),
                event(0, &[0x90, 60, 90]),
                event(0, &[0x90, 64, 90]),
                event(10, &[0xb0, 64, 127]),
                event(20, &[0xa0, 60, 5]),
                event(30, &[0xc0, 7]),
                event(40, &[0xd0, 9]),
                event(50, &[0xe0, 0, 64]),
                event(60, &[0xf0, 1, 2, 0xf7]),
                event(100, &[0x80, 60, 0]),
                event(100, &[0x90, 67, 1]),
            ],
        );
        let all = table(&doc, &Filter::default());
        let events = &all.events;
        let said = |r: &Row| match r.note {
            Some(_) => "note".to_owned(),
            None => words(&events[r.at]).0,
        };
        let said: Vec<_> = all.rows.iter().map(said).collect();
        let wanted = [
            "Off", "note", "note", "CC 64", "Poly", "Prog", "Touch", "Bend", "SysEx", "note",
        ];
        assert_eq!((said, all.count), (wanted.map(String::from).to_vec(), 10));
        // The second and the last note never end.
        let score = Score::compile(&doc).unwrap();
        let typed = |r: &Row| {
            let note = r.note.map(|n| &score.notes[0][n]);
            fields(events, r.at, note).len()
        };
        let typed: Vec<_> = all.rows.iter().map(typed).collect();
        assert_eq!(typed, [0, 5, 0, 2, 0, 0, 2, 2, 0, 0]);
    }
    #[test]
    fn the_filter_hides_what_it_says() {
        let doc = session(
            480,
            vec![
                event(0, &[0x90, 60, 90]),
                event(5, &[0xb0, 64, 127]),
                event(6, &[0xb0, 1, 12]),
                event(9, &[0xd0, 12]),
                event(10, &[0x80, 60, 0]),
            ],
        );
        let shown = |f: &Filter| {
            let t = table(&doc, f);
            let ticks = t.rows.iter().map(|r| t.events[r.at].tick);
            (ticks.collect::<Vec<_>>(), t.count)
        };
        let mut filter = Filter::default();
        filter.kinds[2] = true;
        filter.controls[0].0 = true;
        assert_eq!(shown(&filter).0, [0, 5, 6, 9]);
        filter.way = Way::Only;
        assert_eq!(shown(&filter), (vec![6, 9], 4));
        filter.way = Way::Except;
        assert_eq!(shown(&filter).0, [0, 5]);
        filter.kinds[0] = true;
        assert_eq!(shown(&filter).0, [5]);
        filter.admit_notes();
        assert_eq!(shown(&filter).0, [0, 5]);
        filter.way = Way::Only;
        filter.admit_notes();
        assert_eq!(shown(&filter).0, [0, 6, 9]);
    }
    #[test]
    fn places_and_lengths_are_read_as_they_are_written() {
        let tempo = Event {
            meta: Some(0x51),
            ..event(1_000, &[0xff, 0x03, 0x0d, 0x41])
        };
        for ppq in [96, 480, 481, 960] {
            let mut doc = session(ppq, vec![tempo.clone()]);
            doc.bar_offset = 4;
            let score = Score::compile(&doc).unwrap();
            let bars = Bars::new(&doc, &score);
            for tick in [0, 1, 7, 95, 480, 999, 1_000, 1_001, 5_003] {
                let text = show_place(Units::Bars, tick, &bars);
                assert_eq!(read_place(Units::Bars, &text, &bars).unwrap(), tick);
                for units in [Units::Bars, Units::Samples] {
                    for length in [1, 30, 481, 2_000] {
                        let span = (tick, length);
                        for ends in [false, true] {
                            let how = How { units, ends };
                            let text = show_long(how, span, &bars);
                            let read = read_long(how, &text, tick, &bars).unwrap();
                            assert_eq!(read, length, "{ppq} {tick} {text}");
                        }
                    }
                }
            }
            // The first bar goes by another number.
            assert_eq!(show_place(Units::Bars, 0, &bars), "5|1|000");
            assert!(read_place(Units::Bars, "4|1|000", &bars).is_err());
        }
    }
    #[test]
    fn what_cannot_be_a_value_is_refused() {
        let doc = session(480, vec![]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        for text in ["", "x", "0|1|0", "1|0|0", "-1", "1|1|1|1", "1|1|x"] {
            assert!(read_place(Units::Bars, text, &bars).is_err(), "{text}");
        }
        for text in ["", "0|0|0", "x", "-1", "0|0|0|1"] {
            assert!(read_long(LENGTH, text, 480, &bars).is_err());
        }
        // It would end where it begins, or ahead of that.
        for text in ["1|2|0", "1|1|0"] {
            assert!(read_long(END, text, 480, &bars).is_err());
        }
        assert_eq!(read_key("c#3").unwrap(), 61);
        assert_eq!(read_key(" 127").unwrap(), 127);
        for text in ["128", "H3", "", "C99"] {
            assert!(read_key(text).is_err());
        }
        assert!(read_velocity("0", 1).is_err() && read_velocity("0", 0).is_ok());
        assert!(read_velocity("128", 0).is_err() && read_velocity("-1", 0).is_err());
        let bend = Controller::PitchBend;
        assert_eq!(read_value(bend, "-8192").unwrap(), 0);
        assert_eq!(read_value(bend, "8191").unwrap(), 16_383);
        assert!(read_value(bend, "8192").is_err() && read_value(bend, "2147483647").is_err());
        assert!(read_value(Controller::Pressure, "128").is_err());
        assert!(read_value(Controller::Pressure, "-1").is_err());
    }
}
