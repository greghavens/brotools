//! Bounded type 0 and synchronous type 1 Standard MIDI File interchange.
use brotools_engine::{
    Result, Session, Track,
    midi::{Event, MidiTrack, Score},
};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::Arc,
};
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_EVENTS: usize = 1_000_000;
const LIMITS: &str = "Native sine audition at 48 kHz. Tracks and channels are independent. Notes and sustain play. Programs, pitch bend, other controllers, channel expressions and system messages are retained but not applied. No original instruments, external routing or mixer settings inferred. Markers and tempo start at tick zero relative to the file. Equal-tick tempo changes use the last event in track order. Original kept in Source.mid.";

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (data, tail) = self.0.split_at_checked(n).ok_or("truncated MIDI data")?;
        self.0 = tail;
        Ok(data)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into()?))
    }
    fn chunk(&mut self, id: &[u8]) -> Result<Reader<'a>> {
        if self.take(4)? != id {
            return Err("unexpected MIDI chunk".into());
        }
        let len = u32::from_be_bytes(self.take(4)?.try_into()?);
        Ok(Reader(self.take(len as usize)?))
    }
    fn var(&mut self) -> Result<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let b = self.byte()?;
            value = value << 7 | u32::from(b & 127);
            if b < 128 {
                return Ok(value);
            }
        }
        Err("MIDI variable-length value exceeds four bytes".into())
    }
    fn events(&mut self, remaining: &mut usize) -> Result<Vec<Event>> {
        let mut tick = 0u64;
        let mut events = vec![];
        let mut running = None;
        while !self.0.is_empty() {
            *remaining = remaining.checked_sub(1).ok_or("too many MIDI events")?;
            tick += u64::from(self.var()?);
            let status = if *self.0.first().ok_or("missing MIDI message")? >= 128 {
                self.byte()?
            } else {
                running.ok_or("MIDI data without running status")?
            };
            running = (status < 0xf0).then_some(status);
            let meta = if status == 255 {
                Some(self.byte()?)
            } else {
                None
            };
            let length = match status {
                0xc0..=0xdf => 1,
                0x80..=0xef => 2,
                0xf0 | 0xf7 | 0xff => self.var()? as usize,
                _ => return Err(format!("invalid SMF status {status:#x}").into()),
            };
            let data = self.take(length)?.to_vec();
            let event = Event {
                tick,
                status,
                meta,
                data,
                was: None,
            };
            if !event.valid() {
                return Err(format!("malformed MIDI event at tick {tick}").into());
            }
            events.push(event);
        }
        Ok(events)
    }
}

fn parse(bytes: &[u8], rate: u32) -> Result<Session> {
    if bytes.len() > MAX_BYTES || rate == 0 {
        return Err("invalid MIDI source size or sample rate".into());
    }
    let mut input = Reader(bytes);
    let mut header = input.chunk(b"MThd")?;
    let format = header.word()?;
    let count = header.word()?;
    let ppq = header.word()?;
    if format > 1 || count == 0 || (format == 0 && count != 1) || !header.0.is_empty() {
        return Err("expected a type 0 or synchronous type 1 MIDI file".into());
    }
    if !(1..=32767).contains(&ppq) {
        return Err("MIDI requires metrical timing, SMPTE division unavailable".into());
    }
    let mut doc = Session {
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: brotools_engine::Depth::Int24,
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        version: 1,
        locations: vec![],
        minimum_frames: None,
        sample_rate: rate,
        tracks: vec![],
    };
    let mut remaining = MAX_EVENTS;
    for i in 1..=count {
        let events = input
            .chunk(b"MTrk")?
            .events(&mut remaining)
            .map_err(|e| format!("MIDI track {i}: {e}"))?;
        let name = events
            .iter()
            .find(|e| e.meta == Some(3) && !e.data.is_empty())
            .map(|e| String::from_utf8_lossy(&e.data).into_owned())
            .unwrap_or_else(|| format!("MIDI {i}"));
        doc.tracks.push(Track {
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
            name,
            gain: 1.,
            balance: 0.,
            pan: None,
            mute: false,
            clips: vec![],
            midi: Some(MidiTrack {
                patch: Default::default(),
                format,
                ppq,
                events: Arc::new(events),
            }),
        });
    }
    if !input.0.is_empty() {
        return Err("unexpected trailing SMF data".into());
    }
    Ok(doc)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Add a single MIDI timeline to a new session or an existing audio project.
pub fn read_midi(path: &Path, rate: u32) -> Result<Session> {
    let session = parse(&read(path)?, rate)?;
    Score::compile(&session)?;
    Ok(session)
}

pub(super) fn convert(path: &Path, root: &Path) -> Result<Session> {
    let bytes = read(path)?;
    let doc = parse(&bytes, 48000)?;
    let score = Score::compile(&doc)?;
    let tracks=doc.tracks.iter().enumerate().filter_map(|(index,track)|{
        let midi=track.midi.as_ref()?;
        let mut counts=std::collections::BTreeMap::new();
        for e in midi.events.iter(){
            let label=if let Some(meta)=e.meta{format!("meta {meta:02x}")}else{format!("status {:02x}",e.status)};
            *counts.entry(label).or_insert(0usize)+=1;
        }
        Some(serde_json::json!({"track":track.name,"format":midi.format,"ppq":midi.ppq,"events":counts,"notes":score.notes[index].len()}))
    }).collect::<Vec<_>>();
    let report = serde_json::json!({"limitations":LIMITS,"tracks":tracks,"sample_rate":doc.sample_rate,"end_frame":score.end,"markers":score.cues,"unmatched_note_events":score.unmatched,"zero_frame_notes":score.silent});
    File::create_new(root.join("Source.mid"))?.write_all(&bytes)?;
    serde_json::to_writer_pretty(File::create_new(root.join("Import.json"))?, &report)?;
    Ok(doc)
}

fn var(out: &mut Vec<u8>, value: u32) {
    for shift in [21, 14, 7, 0] {
        if shift == 0 || value >> shift != 0 {
            out.push(((value >> shift) as u8 & 127) | if shift > 0 { 128 } else { 0 });
        }
    }
}

/// Emit canonical explicit status bytes, retaining same-tick order and all payloads.
pub fn export_midi(doc: &Session, to: &Path) -> Result<()> {
    if doc.has_midi_properties() {
        return Err(
            "Write or clear MIDI Real-Time Properties before exporting a MIDI file.".into(),
        );
    }
    Score::compile(doc)?;
    if !doc.grouping.tempo_links.is_empty() {
        return Err("A MIDI file cannot store continuous tempo interpolation. Save the native session or replace the ramps with stepped events first.".into());
    }
    // A MIDI file has one active map. Supply a fixed event only if it
    // displaces no original tempo changes.
    let mut fixed;
    let doc = if let Some(micros) = doc.manual_tempo() {
        fixed = doc.clone();
        fixed.set_manual_tempo(None)?;
        let clock = Score::compile(&fixed)?;
        if clock
            .tempo_events()
            .iter()
            .any(|&(_, _, value)| value != micros)
        {
            if fixed.has_tempo_events() {
                return Err("Enable the Conductor before MIDI export to preserve the tempo map. A MIDI file cannot retain both that map and Manual Tempo.".into());
            }
            fixed.set_tempo(0, Some(micros))?;
        }
        &fixed
    } else {
        doc
    };
    let tracks = doc
        .tracks
        .iter()
        .filter_map(|t| t.midi.as_ref())
        .collect::<Vec<_>>();
    let first = tracks.first().ok_or("session has no MIDI tracks")?;
    if tracks.iter().any(|m| m.events.iter().any(|e| e.muted())) {
        return Err(
            "MIDI files cannot store muted notes. Unmute or remove them before export.".into(),
        );
    }
    // A tempo map of its own goes first. The file begins at bar 1.
    let song = doc.song.as_ref().map(|s| {
        let mut events = s.events.clone();
        events.push(Event {
            tick: events.last().map_or(0, |e| e.tick),
            status: 0xff,
            meta: Some(0x2f),
            data: vec![],
            was: None,
        });
        events
    });
    let count = tracks.len() + usize::from(song.is_some());
    let parent = to
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(b"MThd\0\0\0\x06")?;
    for n in [first.format, u16::try_from(count)?, first.ppq] {
        temp.write_all(&n.to_be_bytes())?
    }
    let mut remaining = MAX_EVENTS;
    for events in song.iter().chain(tracks.iter().map(|m| &*m.events)) {
        remaining = remaining
            .checked_sub(events.len())
            .ok_or("export exceeds MIDI event limit")?;
        let mut body = vec![];
        let mut last = 0;
        for e in events {
            let delta = u32::try_from(e.tick - last).ok().filter(|d| *d < 1 << 28);
            let delta = delta.ok_or("a gap between tempo changes is too long for a MIDI file")?;
            var(&mut body, delta);
            last = e.tick;
            body.push(e.status);
            if let Some(meta) = e.meta {
                body.push(meta)
            }
            if e.status >= 0xf0 {
                var(&mut body, e.data.len() as u32)
            }
            body.extend_from_slice(&e.data);
        }
        temp.write_all(b"MTrk")?;
        temp.write_all(&u32::try_from(body.len())?.to_be_bytes())?;
        temp.write_all(&body)?;
    }
    if temp.as_file().metadata()?.len() > MAX_BYTES as u64 {
        return Err("export exceeds 64 MiB MIDI import limit".into());
    }
    temp.as_file().sync_all()?;
    temp.persist_noclobber(to)?;
    Ok(())
}
