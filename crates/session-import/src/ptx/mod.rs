//! Independent PTX session import. The source document is never modified.
mod add;
mod buses;
mod clips;
mod container;
mod desk;
mod document;
pub(crate) mod export;
mod fresh;
mod gain;
mod grouped;
mod index;
mod lanes;
mod levels;
mod links;
mod listed;
mod looks;
mod markers;
mod marks;
mod mixer;
mod names;
mod newcomers;
mod notes;
mod notice;
mod numbers;
mod order;
pub(crate) mod original;
pub(crate) mod playlists;
mod recordings;
mod remove;
mod save;
pub(crate) mod seconds;
mod seen;
mod settings;
mod simple;
pub(crate) mod stale;
#[cfg(test)]
use stale::Stale;
#[cfg(test)]
mod tests;
mod tree;
use brotools_engine::{
    Clip, ClipProps, FadeShape, Fades, Location, Result, Session, Take, Track, inspect_wav,
    midi::{Event, MidiTrack},
};
pub use document::PluginRef;
use document::{Document, Fade, FadeKind, Placement, Playlist, Position, TICKS_PER_QUARTER, Tempo};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Native MIDI division. Thirty session ticks map to one native tick.
const PPQ: u16 = 32_000;
const REDUCE: u64 = TICKS_PER_QUARTER / PPQ as u64;
/// Ceilings on work a compact document can request through repeated references.
const MAX_EVENTS: usize = 2_000_000;
/// Positions stay exact in f64 and leave headroom for edge arithmetic.
const MAX_FRAME: u64 = 1 << 53;

/// Each lane costs this much on top of its events, which bounds empty lanes.
const LANE_COST: usize = 256;
/// Listed omissions of one kind. The rest are counted.
const MAX_WARNINGS: u64 = 5_000;
/// Decoded stereo audio one session may ask for, in frames. 64 GiB in memory.
const MAX_AUDIO: u64 = 8 << 30;

/// Omissions, bounded so repeated references cannot multiply them.
#[derive(Default)]
struct Warnings {
    list: Vec<Value>,
    /// Entries seen, entries withheld and the edits those stood for.
    kinds: BTreeMap<String, [u64; 3]>,
}
impl Warnings {
    /// Harmless kinds cannot crowd out refused edits.
    fn push(&mut self, value: Value) {
        let kind = value["applied"].as_str().map_or_else(
            || {
                value
                    .as_object()
                    .and_then(|m| {
                        m.keys().find(|k| {
                            !matches!(k.as_str(), "track" | "midi_track" | "inserts" | "controls")
                        })
                    })
                    .cloned()
                    .unwrap_or_default()
            },
            |applied| format!("fade_{applied}"),
        );
        // Counting notices stand for several edits, all others for one.
        let edits = value[&kind].as_u64().unwrap_or(1);
        let [seen, withheld, affected] = self.kinds.entry(kind).or_default();
        *seen += 1;
        if *seen <= MAX_WARNINGS {
            self.list.push(value);
        } else {
            *withheld += 1;
            *affected += edits;
        }
    }
    fn finish(mut self) -> Vec<Value> {
        self.kinds.retain(|_, n| n[1] > 0);
        for (kind, [_, withheld, affected]) in self.kinds {
            self.list
                .push(json!({"unlisted": kind, "count": withheld, "affected": affected}));
        }
        self.list
    }
}

/// Says which playlists became tracks.
pub(crate) const AS_TRACKS: &str = "Alternate playlists opened as muted tracks: ";
/// One line per omission for the person opening the session.
fn describe(v: &Value) -> String {
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    if v.get("unlisted").is_some() {
        format!("{} more of the kind {}", v["affected"], text("unlisted"))
    } else if v["applied"] == "no" {
        format!(
            "{}: {} fade at sample {} not applied",
            text("track"),
            text("fade"),
            v["at"]
        )
    } else if v["applied"] == "linear" {
        format!(
            "{}: {} fade at sample {} uses a linear curve",
            text("track"),
            text("fade"),
            v["at"]
        )
    } else if v.get("omitted_empty_clips").is_some() {
        format!(
            "{}: {} empty clips left out",
            text("track"),
            v["omitted_empty_clips"]
        )
    } else if v.get("inactive_fades").is_some() {
        format!(
            "{}: {} inactive fades left out",
            text("track"),
            v["inactive_fades"]
        )
    } else if v.get("omitted_notes").is_some() {
        format!(
            "{}: {} notes left out",
            text("midi_track"),
            v["omitted_notes"]
        )
    } else if v.get("omitted_controllers").is_some() {
        let all = v["omitted_controllers"].as_array().into_iter().flatten();
        let all = all.map(|clip| {
            let kinds = clip["controllers"].as_array().into_iter().flatten();
            let kinds = kinds.map(|n| match n.as_u64() {
                Some(n) => n.to_string(),
                None => "of an unknown kind".into(),
            });
            let kinds = kinds.collect::<Vec<_>>().join(", ");
            let name = clip["clip"].as_str().unwrap_or_default();
            format!("{kinds} in {name} at quarter note {}", clip["quarter"])
        });
        let all = all.collect::<Vec<_>>().join("; ");
        format!("{}: controllers left out: {all}", text("midi_track"))
    } else if v.get("clip_edge_slivers").is_some() {
        format!(
            "{}: {} notes under one tick at a clip edge left out",
            text("midi_track"),
            v["clip_edge_slivers"]
        )
    } else if v.get("lengthened_notes").is_some() {
        format!(
            "{}: {} very short notes lengthened to one tick",
            text("midi_track"),
            v["lengthened_notes"]
        )
    } else if v.get("approximate_note_lengths").is_some() {
        format!(
            "{}: {} overlapping notes have approximate lengths",
            text("midi_track"),
            v["approximate_note_lengths"]
        )
    } else if v.get("omitted_marker").is_some() {
        format!("Marker {} ({}) left out", v["omitted_marker"], text("name"))
    } else if v.get("layout").is_some() {
        format!(
            "{}: {} channels became separate centred tracks",
            text("track"),
            v["channels"]
        )
    } else if v.get("unlinked_stereo").is_some() {
        format!(
            "{}: left and right edits differ, so the tracks are not linked",
            text("unlinked_stereo")
        )
    } else if let Some(line) = describe_mixer(v).or_else(|| gain::describe(v)) {
        line
    } else if v.get("letter_case").is_some() {
        format!("{} was used for {}", text("letter_case"), text("requested"))
    } else if let Some(names) = v["playlists_without_tracks"].as_array() {
        format!("{} playlists without a track left out", names.len())
    } else if v.get("song_start_unresolved").is_some() {
        "Song start left at the session beginning to keep the original MIDI timeline".into()
    } else if v.get("midi_tempo_rounding_samples").is_some() {
        format!(
            "MIDI can sit up to {} samples from the audio grid",
            v["midi_tempo_rounding_samples"]
        )
    } else {
        v.to_string()
    }
}

fn describe_mixer(v: &Value) -> Option<String> {
    let list = |k: &str| {
        let names = v[k].as_array()?.iter().filter_map(Value::as_str);
        Some(names.collect::<Vec<_>>().join(", "))
    };
    let track = v["track"].as_str().unwrap_or_default();
    let count = |k: &str| v[k].as_u64();
    Some(if let Some(reason) = v["mixer_not_applied"].as_str() {
        format!("Mixer settings were not applied: {reason}")
    } else if let Some(names) = list("folders_unread") {
        format!("Folders and what is in them, which cannot be told apart: {names}")
    } else if let Some(names) = list("folders_partly_read") {
        format!("Whether these folders are muted, soloed or inactive is not known: {names}")
    } else if let Some(names) = list("groups_unread") {
        let all = if names.is_empty() { "all" } else { &names };
        format!("Groups, which cannot be read and stay in the file: {all}")
    } else if let Some(names) = list("groups_partly_read") {
        format!(
            "These groups are switched off. Whether they were on, whether they are for editing \
             or mixing, and what they link is not known: {names}"
        )
    } else if let Some(why) = v["comments_unread"].as_str() {
        format!("{track}: comments, which {why} and stay in the file")
    } else if let Some(names) = list("alternate_playlists") {
        format!("{AS_TRACKS}{names}")
    } else if let Some(names) = list("outputs_in_stereo") {
        format!("These outputs play through the stereo master: {names}")
    } else if let Some(names) = list("inactive_tracks") {
        format!("Inactive tracks stay inactive: {names}")
    } else if let Some(names) = list("inputs_from_plugins") {
        format!("Fed by extra outputs of an instrument plug-in, so silent for now: {names}")
    } else if let Some(names) = list("vca_automation") {
        format!("Volume automation leaves out moves of the VCA masters: {names}")
    } else if let Some(names) = list("sends_without_listener") {
        format!("{track}: sends to {names} reach no track and were left out")
    } else if let Some(name) = v["plugin_without_counterpart"].as_str() {
        format!(
            "{name}: no counterpart yet, so {} inserts pass audio through",
            v["inserts"]
        )
    } else if let Some(name) = v["plugin_controls"].as_str() {
        let controls = list("controls").unwrap_or_default();
        format!(
            "{name}: {} inserts keep default values for {controls}",
            v["inserts"]
        )
    } else if let Some(n) = count("inactive_inserts") {
        format!("{track}: {n} inactive inserts opened bypassed")
    } else if let Some(n) = count("plugin_automation") {
        format!("{track}: automation of {n} plug-in controls not applied")
    } else if v.get("mute_automation_runs_backwards").is_some() {
        format!("{track}: points of its mute automation run backwards, so some were left out")
    } else if let Some(bus) = v["feedback_send"].as_str() {
        format!("{track}: the send to {bus} made a feedback loop and was left out")
    } else if let Some(key) = v["feedback_key"].as_str() {
        format!("{track}: the key input {key} made a feedback loop and was left out")
    } else {
        let bus = v["feedback_output"].as_str()?;
        format!("{track}: muted, because its output {bus} made a feedback loop")
    })
}

fn spend(budget: &mut usize, amount: usize) -> Result<()> {
    *budget = budget
        .checked_sub(amount)
        .ok_or("session places too many events")?;
    Ok(())
}

const LIMITS: &str = "Audio and MIDI edits, stereo pairs, clip mutes, fade lengths, tempo and markers are read directly from the PTX. Fade curves are applied as linear. What holds clip gain is inferred from the document corpus, and its lines are taken as straight in decibels. Clip mute flags are inferred from the document corpus and need confirmation against the reference application. Mixer strips, faders, pan, mutes, volume, mute, pan and send automation, buses, sends, master faders, inserts and the settings of plug-ins with a counterpart are applied. The pan law is assumed to sit at -3 dB in the center, and the knob scales of older delays, reverbs and hardware models are estimates. Plug-in automation is limited to supported bypass and mapped continuous controls. Group membership, folders, track comments and colors depend on available mixer data. Solo, group purposes and links, VCA masters, surround positions, controllers but the sustain pedal and the modulation wheel, MIDI channels, meter and video are not applied. Alternate playlists open as muted tracks. The complete original is retained in Source.ptx.";

pub(super) fn is_document(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["ptx", "ptxt"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

pub(super) fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .take(container::MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Structural summary for inspection without any media.
pub fn inspect(path: &Path) -> Result<Value> {
    let doc = Document::decode(&read(path)?)?;
    Ok(json!({
        "sample_rate": doc.rate,
        "audio_files": doc.media.iter().map(|m| json!({
            "name": m.name, "sample_rate": m.rate, "channels": m.channels, "frames": m.frames,
        })).collect::<Vec<_>>(),
        "tracks": doc.tracks.iter().map(|t| json!({
            "name": t.name, "channels": t.channels.len(),
            "events": t.channels.iter().map(|&n| doc.playlists[n].events.len()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "midi_tracks": doc.midi_playlists.iter().map(|t| json!({
            "name": t.name, "events": t.events.len(),
        })).collect::<Vec<_>>(),
        "clips": doc.clips.len(), "midi_clips": doc.midi_clips.len(),
        "fades": doc.fades.len(), "notes": doc.notes.iter().map(Vec::len).sum::<usize>(),
        "first_tempo_sample":doc.first_tempo_sample,
        "song_start_sample":doc.song_start,
        "tempos": doc.tempos.iter().map(|t| json!({"tick":t.at,"bpm":t.bpm})).collect::<Vec<_>>(),
        "markers": doc.markers.iter().map(|m| json!({"number":m.number,"name":m.name,"at":m.at})).collect::<Vec<_>>(),
        "plugins": doc.plugins,
    }))
}

/// Tempo map from session ticks to absolute samples.
struct Clock {
    rate: f64,
    segments: Vec<(i64, f64, f64)>,
}
impl Clock {
    fn new(rate: u32, tempos: &[Tempo]) -> Self {
        let mut segments = Vec::<(i64, f64, f64)>::new();
        for t in tempos {
            let quarter = 60. / t.bpm;
            // The first tempo also governs the bars ahead of it.
            let (tick, seconds) = segments.last().map_or((0, 0.), |&(tick, at, q)| {
                (t.at, at + beats(t.at - tick) * q)
            });
            segments.push((tick, seconds, quarter));
        }
        if segments.is_empty() {
            segments.push((0, 0., 0.5));
        }
        Self {
            rate: rate.into(),
            segments,
        }
    }
    fn exact(&self, tick: i64) -> f64 {
        let index = self
            .segments
            .partition_point(|s| s.0 <= tick)
            .saturating_sub(1);
        let (base, seconds, quarter) = self.segments[index];
        (seconds + (tick as f64 - base as f64) / TICKS_PER_QUARTER as f64 * quarter) * self.rate
    }
    fn frame(&self, at: Position) -> Result<u64> {
        let tick = match at {
            Position::Samples(n) if n <= MAX_FRAME => return Ok(n),
            Position::Samples(_) => return Err("event lies beyond the supported timeline".into()),
            Position::Ticks(n) => n,
        };
        let frame = self.exact(tick);
        if frame < -0.5 {
            return Err("event precedes the session start".into());
        }
        if frame > MAX_FRAME as f64 {
            return Err("event lies beyond the supported timeline".into());
        }
        Ok(frame.max(0.).round() as u64)
    }
    /// The plainest musical position that lands on this sample.
    fn tick(&self, frame: u64) -> Option<i64> {
        let at = |tick| self.frame(Position::Ticks(tick)).ok();
        let (mut low, mut high) = (0, 1i64 << 52);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.exact(middle) < frame as f64 {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let grid = GRID.iter().map(|step| (low + step / 2) / step * step);
        grid.chain([low, low - 1])
            .find(|&t| t >= 0 && at(t) == Some(frame))
    }
}
/// Divisions of a quarter note that edits snap to, and finally the smallest
/// step shown in the source application.
const GRID: [i64; 8] = [
    960_000, 480_000, 320_000, 240_000, 160_000, 120_000, 60_000, 1_000,
];
fn beats(ticks: i64) -> f64 {
    ticks as f64 / TICKS_PER_QUARTER as f64
}

#[derive(Clone, Copy)]
enum Place<'a> {
    /// Copy recordings into a new portable folder.
    Copy(&'a Path),
    /// Reference recordings where they are, relative to this project file.
    Keep(&'a Path),
}

/// Resolves each referenced source once and checks it against the session record.
struct Sources<'a> {
    doc: &'a Document,
    /// Lowercase name to every local file spelled that way.
    local: BTreeMap<String, Vec<PathBuf>>,
    claimed: HashMap<FileId, usize>,
    place: Place<'a>,
    /// The user chose the folder, so a name differing in letter case will do.
    chosen: bool,
    mapped: BTreeMap<usize, PathBuf>,
}
impl Sources<'_> {
    fn locate(&self, index: usize) -> Result<&Path> {
        let name = &self.doc.media[index].name;
        let all = self
            .local
            .get(&name.to_lowercase())
            .map_or(&[][..], Vec::as_slice);
        let exact = exactly(all, name);
        // Copies between volumes can change letter case. Accept a single variant
        // only from a folder the user picked for this session.
        match (exact.as_slice(), all) {
            ([one], _) => Ok(one),
            ([], [one]) if self.chosen => Ok(one),
            ([], []) => Err(needs_audio(format!("missing audio file {name}"))),
            ([], [_]) => Err(needs_audio(format!(
                "missing audio file {name}. One with different letter case exists"
            ))),
            _ => Err(needs_audio(format!(
                "more than one local audio file is named {name}"
            ))),
        }
    }
    fn resolve(&mut self, index: usize, warnings: &mut Warnings) -> Result<PathBuf> {
        if let Some(path) = self.mapped.get(&index) {
            return Ok(path.clone());
        }
        let from = self.locate(index)?.to_owned();
        let want = &self.doc.media[index];
        let id = identity(&from).map_err(|e| needs_audio(format!("{}: {e}", want.name)))?;
        if let Some(other) = self.claimed.insert(id, index) {
            return Err(needs_audio(format!(
                "{} and {} are different recordings but only one matching file exists",
                self.doc.media[other].name, want.name
            )));
        }
        let (spec, frames) =
            inspect_wav(&from).map_err(|e| needs_audio(format!("{}: {e}", want.name)))?;
        if spec.sample_rate != want.rate
            || spec.channels != u16::from(want.channels)
            || frames != want.frames
        {
            return Err(needs_audio(format!(
                "{} does not match the recording referenced by the session",
                want.name
            )));
        }
        if want.rate != self.doc.rate {
            return Err(format!("{} needs sample rate conversion", want.name).into());
        }
        let found = from.file_name().unwrap_or_default().to_string_lossy();
        if found != want.name.as_str() {
            warnings.push(json!({"letter_case":found,"requested":want.name}));
        }
        let target = match self.place {
            Place::Copy(root) => {
                let copy = PathBuf::from(format!("Audio/{:06}.copy", self.mapped.len() + 1));
                let mut out = File::create_new(root.join(&copy))?;
                super::copy_recording(&from, &mut out)?;
                out.sync_all()?;
                drop(out);
                brotools_engine::name_audio_copy(root, &copy)?
            }
            Place::Keep(project) => {
                kept(project, &from).map_err(|e| super::source_error(&from, e))?
            }
        };
        self.mapped.insert(index, target.clone());
        Ok(target)
    }
}

/// How a session names a recording that stays where it is.
fn kept(project: &Path, file: &Path) -> std::io::Result<PathBuf> {
    let file = file.canonicalize()?;
    let home = project.parent().unwrap_or(Path::new("")).canonicalize();
    let inside = home.ok().and_then(|home| {
        let inside = file.strip_prefix(home).ok()?;
        Some(inside.to_owned())
    });
    Ok(inside.unwrap_or(file))
}
/// Gives recordings the paths that opening the session again will. Those that
/// are not there keep theirs.
fn settle_paths(session: &mut Session, project: &Path) {
    let home = project.parent().unwrap_or(Path::new(""));
    let mut known = HashMap::new();
    let clips = session.tracks.iter_mut().flat_map(|t| &mut t.clips);
    let clips = clips.chain(&mut session.loose);
    for (media, _) in clips.flat_map(|c| c.files_mut()) {
        let path = known.entry(media.clone()).or_insert_with(|| {
            let found = kept(project, &home.join(&*media));
            found.unwrap_or_else(|_| media.clone())
        });
        media.clone_from(path);
    }
}

/// Two names for one stored file count as one recording.
#[cfg(unix)]
type FileId = (u64, u64);
#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}
/// Compares volume and file index. The open handle keeps the index valid.
#[cfg(windows)]
type FileId = same_file::Handle;
#[cfg(windows)]
fn identity(path: &Path) -> std::io::Result<FileId> {
    same_file::Handle::from_path(path)
}

fn needs_audio(why: String) -> Box<dyn std::error::Error> {
    super::Trouble::Audio(why).into()
}

/// The files that are spelled like this, capitals included.
fn exactly<'a>(all: &'a [PathBuf], name: &str) -> Vec<&'a PathBuf> {
    let same = |p: &&PathBuf| p.file_name().is_some_and(|n| n == name);
    all.iter().filter(same).collect()
}
fn local_audio(folder: &Path) -> Result<BTreeMap<String, Vec<PathBuf>>> {
    let mut found = BTreeMap::<String, Vec<PathBuf>>::new();
    let nested = folder.join("Audio Files");
    let mut folders = vec![folder.to_owned()];
    if nested.is_dir() {
        folders.push(nested);
    }
    for folder in folders {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && let Some(name) = entry.file_name().to_str()
            {
                found
                    .entry(name.to_lowercase())
                    .or_default()
                    .push(entry.path());
            }
        }
    }
    Ok(found)
}

/// Samples by which independently rounded edges may miss each other.
const TOUCH: u64 = 2;
struct Ramp {
    event: usize,
    at: u64,
    /// Switched off in the original, so it only gets looked up.
    inactive: bool,
    fade: Fade,
}

/// A fade of a playlist and the clips it was found to touch.
struct Held {
    event: usize,
    kind: FadeKind,
    inactive: bool,
    clips: Vec<usize>,
    applied: bool,
}
/// Which events of a playlist the clips of a track came from.
struct Placed {
    list: usize,
    channel: usize,
    /// Channels of the whole track.
    width: usize,
    origin: u64,
    /// The event behind each clip.
    events: Vec<usize>,
    /// Sample position of every event.
    starts: Vec<u64>,
    ramps: Vec<Held>,
}

/// Place clips, then attach ramps to the edges they anchor to.
fn lane(
    origin: u64,
    place: usize,
    (channel, width): (usize, usize),
    clock: &Clock,
    sources: &mut Sources,
    warnings: &mut Warnings,
    budget: &mut usize,
) -> Result<(Vec<Clip>, Placed)> {
    let doc = sources.doc;
    let list = &doc.playlists[place];
    let mut placed = Placed {
        list: place,
        channel,
        width,
        origin,
        events: vec![],
        starts: Vec::with_capacity(list.events.len()),
        ramps: vec![],
    };
    let mut clips = Vec::new();
    let mut limits = Vec::new();
    let mut ramps = Vec::new();
    let (mut empty, mut inactive) = (0u64, 0u64);
    for (event, row) in list.events.iter().enumerate() {
        let Placement {
            index,
            fade,
            muted,
            at,
            color,
        } = row;
        let start = clock
            .frame(*at)
            .map_err(|e| format!("{}: {e}", list.name))?;
        placed.starts.push(start);
        spend(budget, 1)?;
        if *fade {
            inactive += u64::from(*muted);
            ramps.push(Ramp {
                event,
                inactive: *muted,
                at: start,
                fade: doc.fades[*index],
            });
            continue;
        }
        let source = &doc.clips[*index];
        if source.frames == 0 {
            empty += 1;
            continue;
        }
        let channels = doc.media[source.media].channels;
        // Hard balance selects one side of an interleaved stereo source.
        if channels > 2 || (channels == 2 && (width != 2 || source.channel as usize != channel)) {
            return Err(format!(
                "clip {} uses a channel layout that cannot be placed without loss",
                source.name
            )
            .into());
        }
        if start
            .checked_add(source.frames)
            .is_none_or(|n| n > MAX_FRAME)
        {
            return Err(format!("clip {} lies beyond the supported timeline", source.name).into());
        }
        limits.push(doc.media[source.media].frames);
        placed.events.push(event);
        // What cannot be read is named when all tracks are there.
        let (gain, line) = doc.heard(*index).unwrap_or((1., Default::default()));
        clips.push(Clip {
            muted: *muted,
            sha256: None,
            media: sources.resolve(source.media, warnings)?,
            right: None,
            start,
            offset: source.offset,
            frames: source.frames,
            gain,
            fades: None,
            props: Box::new(ClipProps {
                line,
                file_color: Some(*color).filter(|n| *n != looks::NONE),
                ..Default::default()
            }),
        });
    }
    if empty > 0 {
        warnings.push(json!({"track":list.name,"omitted_empty_clips":empty}));
    }
    if inactive > 0 {
        warnings.push(json!({"track":list.name,"inactive_fades":inactive}));
    }
    // Clip starts, lengths and anchors round to samples independently. Edges
    // that touch musically can therefore sit up to two samples apart.
    let edges = |edge: fn(&Clip) -> u64| {
        let mut list = clips
            .iter()
            .enumerate()
            .map(|(i, c)| (edge(c), i))
            .collect::<Vec<_>>();
        list.sort_unstable();
        list
    };
    let starts = edges(|c| c.start);
    let ends = edges(|c| c.start + c.frames);
    let nearest = |edges: &[(u64, usize)], at: u64| {
        let from = edges.partition_point(|e| e.0 < at.saturating_sub(TOUCH));
        // Coincident edges share a distance, so one per sample offset is enough.
        let mut best = None::<(u64, usize)>;
        let mut next = from;
        while let Some(&(edge, i)) = edges.get(next).filter(|e| e.0 <= at.saturating_add(TOUCH)) {
            let gap = edge.abs_diff(at);
            if best.is_none_or(|b| gap < b.0) {
                best = Some((gap, i));
            }
            next += edges[next..].partition_point(|e| e.0 == edge);
        }
        best.map(|b| b.1)
    };
    for Ramp {
        event,
        at,
        inactive,
        fade,
    } in ramps
    {
        let incoming = matches!(fade.kind, FadeKind::In | FadeKind::Cross)
            .then(|| nearest(&starts, at))
            .flatten();
        let outgoing = matches!(fade.kind, FadeKind::Out | FadeKind::Cross)
            .then(|| nearest(&ends, at))
            .flatten();
        let mut held = Held {
            event,
            kind: fade.kind,
            inactive,
            clips: incoming.into_iter().chain(outgoing).collect(),
            applied: false,
        };
        if inactive {
            placed.ramps.push(held);
            continue;
        }
        let expected = match fade.kind {
            FadeKind::In => incoming.is_some(),
            FadeKind::Out => outgoing.is_some(),
            FadeKind::Cross => incoming.is_some() && outgoing.is_some(),
        };
        let applied = expected
            && match (fade.kind, incoming, outgoing) {
                (FadeKind::Cross, Some(i), Some(o)) => {
                    crossfade(&mut clips, &limits, (i, o), at, fade)
                }
                (FadeKind::In, Some(i), _) => ramp(&mut clips[i], fade.length, true),
                (FadeKind::Out, _, Some(o)) => ramp(&mut clips[o], fade.length, false),
                _ => false,
            };
        held.applied = applied;
        placed.ramps.push(held);
        if !applied || fade.curve != 2 {
            warnings.push(json!({
                "track": list.name, "channel": channel, "fade": fade.kind, "at": at,
                "length": fade.length, "curve": fade.curve,
                "applied": if applied { "linear" } else { "no" },
            }));
        }
    }
    // Edges move independently above. Re-anchor each envelope to its clip.
    for clip in &mut clips {
        if let Some(f) = &mut clip.fades {
            f.first = clip.offset;
            f.end = clip.offset + clip.frames;
        }
    }
    Ok((clips, placed))
}

/// Give both clips the full ramp, or leave both untouched. Handles extend the
/// clips. Rounding can instead need up to TOUCH samples trimmed.
fn crossfade(
    clips: &mut [Clip],
    limits: &[u64],
    (i, o): (usize, usize),
    at: u64,
    fade: Fade,
) -> bool {
    if i == o {
        return false;
    }
    let fit = || -> Option<(Clip, Clip)> {
        let first = at.checked_sub(fade.before)?;
        let last = first.checked_add(fade.length)?;
        let (mut next, mut prior) = (clips[i].clone(), clips[o].clone());
        let stop = prior.start.checked_add(prior.frames)?;
        if first > next.start.checked_add(TOUCH)? || last.checked_add(TOUCH)? < stop {
            return None;
        }
        let end = next.start.checked_add(next.frames)?;
        next.offset = next.offset.checked_add(first)?.checked_sub(next.start)?;
        next.start = first;
        next.frames = end.checked_sub(first)?;
        prior.frames = last.checked_sub(prior.start)?;
        if prior.offset.checked_add(prior.frames)? > limits[o] {
            return None;
        }
        (ramp(&mut next, fade.length, true) && ramp(&mut prior, fade.length, false))
            .then_some((next, prior))
    };
    let Some((next, prior)) = fit() else {
        return false;
    };
    clips[i] = next;
    clips[o] = prior;
    true
}

fn ramp(clip: &mut Clip, length: u64, incoming: bool) -> bool {
    if length > clip.frames {
        return false;
    }
    let fades = clip.fades.get_or_insert(Fades {
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: clip.offset,
        end: clip.offset + clip.frames,
        fade_in: 0,
        fade_out: 0,
    });
    if incoming {
        fades.fade_in = length;
    } else {
        fades.fade_out = length;
    }
    true
}

fn track(name: String, balance: f32, clips: Vec<Clip>) -> Track {
    Track {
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
        balance,
        pan: None,
        mute: false,
        clips,
    }
}

/// The conductor track carries the tempo events. Song holds the first bar.
fn song_origin(start: u64) -> Option<std::sync::Arc<brotools_engine::Song>> {
    (start > 0).then(|| {
        std::sync::Arc::new(brotools_engine::Song {
            start,
            ppq: PPQ,
            events: Vec::new(),
            spread: Vec::new(),
            was: Vec::new(),
        })
    })
}

fn midi(
    list: &Playlist,
    doc: &Document,
    conductor: bool,
    warnings: &mut Warnings,
    budget: &mut usize,
) -> Result<Track> {
    // Order note releases ahead of attacks that share a tick.
    let mut events = Vec::<(u64, u8, Event)>::new();
    let mut push = |tick: u64, order: u8, status: u8, meta: Option<u8>, data: Vec<u8>| {
        events.push((
            tick,
            order,
            Event {
                tick,
                status,
                meta,
                data,
                was: None,
            },
        ));
    };
    push(0, 0, 0xff, Some(3), list.name.as_bytes().to_vec());
    if conductor {
        for (i, t) in doc.tempos.iter().enumerate() {
            let tick = if i == 0 {
                0
            } else {
                reduce(t.at - doc.song_tick())?
            };
            let micros = ((60e6 / t.bpm).round() as u32).min(0xff_ffff);
            push(tick, 1, 0xff, Some(0x51), micros.to_be_bytes()[1..].into());
        }
    }
    let mut dropped = 0u64;
    let mut slivers = 0u64;
    let mut lengthened = 0u64;
    let mut unread = Vec::new();
    let mut moves = Vec::new();
    let mut invalid_releases = 0u64;
    let mut held = Vec::new();
    for placed in &list.events {
        spend(budget, 1)?;
        let clip = &doc.midi_clips[placed.index];
        let Position::Ticks(at) = placed.at else {
            return Err(format!("{}: sample-based MIDI tracks are unsupported", list.name).into());
        };
        let at = at
            .checked_sub(doc.song_tick())
            .ok_or("MIDI origin overflow")?;
        let end = clip
            .offset
            .checked_add(i64::try_from(clip.ticks)?)
            .ok_or("MIDI clip overflow")?;
        // A clip exposes attacks inside its window and cuts held notes.
        let all = &doc.controls[clip.chunk];
        if !all.odd.is_empty() {
            let quarter = at.div_euclid(TICKS_PER_QUARTER as i64) + 1;
            unread.push(json!({"clip":clip.name,"quarter":quarter,"controllers":all.odd}));
        }
        let from = all.moves.partition_point(|c| c.at < clip.offset);
        let to = all.moves.partition_point(|c| c.at < end).max(from);
        spend(budget, to - from)?;
        for c in &all.moves[from..to] {
            let to = at.checked_add(c.at - clip.offset);
            let to = to.ok_or("MIDI position overflow")?;
            if to >= 0 {
                moves.push((reduce(to)?, vec![c.number, c.value]));
            }
        }
        let notes = &doc.notes[clip.chunk];
        let from = notes.partition_point(|n| n.at < clip.offset);
        let to = notes.partition_point(|n| n.at < end).max(from);
        spend(budget, to - from)?;
        for note in &notes[from..to] {
            let start = at
                .checked_add(note.at - clip.offset)
                .ok_or("MIDI position overflow")?;
            let room = end - note.at;
            let stop = start
                .checked_add((note.ticks as i64).min(room))
                .ok_or("MIDI position overflow")?;
            if start < 0 || note.velocity == 0 || note.ticks == 0 {
                dropped += 1;
                continue;
            }
            let on = reduce(start)?;
            let mut off = reduce(stop)?;
            if off == on {
                // Shorter than one native tick. Lengthen only inside the clip.
                if reduce(start.checked_add(room).ok_or("MIDI position overflow")?)? == on {
                    slivers += 1;
                    continue;
                }
                off += 1;
                lengthened += 1;
            }
            // A clip edge can stop the note before its recorded release.
            let lift = if note.ticks as i64 > room {
                0
            } else if note.release > 127 {
                invalid_releases += 1;
                0
            } else {
                note.release
            };
            held.push((on, off, note.key, note.velocity, lift));
        }
    }
    // The engine pairs releases first in, first out within a channel and key.
    // A note that ends inside a longer one of the same key needs its own channel.
    held.sort_by_key(|n| (n.0, n.1));
    let mut release = vec![[0u64; 16]; 128];
    let (mut crowded, mut channels) = (0u64, 1);
    for (on, off, key, velocity, lift) in held {
        let lanes = &mut release[usize::from(key)];
        let channel = lanes
            .iter()
            .position(|&last| off >= last)
            .unwrap_or_else(|| {
                crowded += 1;
                0
            });
        lanes[channel] = lanes[channel].max(off);
        channels = channels.max(channel + 1);
        push(on, 4, 0x90 | channel as u8, None, vec![key, velocity]);
        push(off, 2, 0x80 | channel as u8, None, vec![key, lift]);
    }
    // They are for all notes of the track.
    spend(budget, moves.len().saturating_mul(channels - 1))?;
    for (tick, data) in moves {
        for channel in 0..channels {
            push(tick, 3, 0xb0 | channel as u8, None, data.clone());
        }
    }
    if !unread.is_empty() {
        warnings.push(json!({"midi_track":list.name,"omitted_controllers":unread}));
    }
    if invalid_releases > 0 {
        warnings
            .push(json!({"midi_track":list.name,"invalid_release_velocities":invalid_releases}));
    }
    if crowded > 0 {
        warnings.push(json!({"midi_track":list.name,"approximate_note_lengths":crowded}));
    }
    if slivers > 0 {
        warnings.push(json!({"midi_track":list.name,"clip_edge_slivers":slivers}));
    }
    if lengthened > 0 {
        warnings.push(json!({"midi_track":list.name,"lengthened_notes":lengthened}));
    }
    if dropped > 0 {
        warnings.push(json!({"midi_track":list.name,"omitted_notes":dropped}));
    }
    events.sort_by_key(|e| (e.0, e.1));
    let end = events.last().map_or(0, |e| e.0);
    let mut events = events.into_iter().map(|e| e.2).collect::<Vec<_>>();
    events.push(Event {
        tick: end,
        status: 0xff,
        meta: Some(0x2f),
        data: vec![],
        was: None,
    });
    let mut out = track(list.name.clone(), 0., vec![]);
    out.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: PPQ,
        events: events.into(),
    });
    Ok(out)
}
fn reduce(tick: i64) -> Result<u64> {
    Ok((u64::try_from(tick)? + REDUCE / 2) / REDUCE)
}

/// MIDI files hold whole microseconds per quarter. Audio placements use the exact
/// tempo. Returns the largest resulting offset of the MIDI grid, if audible at all.
fn tempo_drift(doc: &Document, session: &Session, exact: &Clock) -> Option<f64> {
    let last = session
        .tracks
        .iter()
        .filter_map(|t| t.midi.as_ref()?.events.last())
        .map(|e| e.tick * REDUCE)
        .max()?;
    let rounded = doc
        .tempos
        .iter()
        .map(|t| Tempo {
            at: t.at,
            bpm: 60e6 / (60e6 / t.bpm).round(),
        })
        .collect::<Vec<_>>();
    let rounded = Clock::new(doc.rate, &rounded);
    let samples = doc
        .tempos
        .iter()
        .map(|t| t.at)
        .chain([i64::try_from(last).ok()?.checked_add(doc.song_tick())?])
        .map(|at| (rounded.exact(at) - exact.exact(at)).abs())
        .fold(0., f64::max);
    (samples >= 1.).then(|| (samples * 10.).round() / 10.)
}

fn locations(doc: &Document, clock: &Clock, warnings: &mut Warnings) -> Vec<Location> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for m in &doc.markers {
        match clock.frame(m.at) {
            Ok(start) if m.number > 0 && !m.name.trim().is_empty() && seen.insert(m.number) => {
                out.push(Location {
                    number: m.number,
                    name: m.name.clone(),
                    start,
                    end: None,
                    comments: String::new(),
                    general: Default::default(),
                });
            }
            _ => warnings.push(json!({"omitted_marker":m.number,"name":m.name})),
        }
    }
    out
}

use order::Order;
use original::Strips;
use save::{Homes, Origin};

/// Read a session against its original recordings without writing anything.
pub(super) fn open(
    raw: &[u8],
    folder: &Path,
    chosen: bool,
    project: &Path,
) -> Result<(Session, Vec<String>)> {
    let doc = Document::decode(raw)?;
    let Assembled {
        mut session,
        warnings,
        ..
    } = assemble(&doc, folder, chosen, Place::Keep(project))?;
    // Nothing is staged here, so any failure comes from the user's recordings.
    session
        .bind_media(project)
        .map_err(|e| needs_audio(e.to_string()))?;
    Ok((session, warnings.iter().map(describe).collect()))
}

/// What an earlier save put into the file.
#[derive(Clone, Copy)]
pub(super) enum Before<'a> {
    Nothing,
    Known(&'a Session),
    File(&'a [u8]),
}
#[derive(Clone, Copy)]
pub(super) struct Earlier<'a> {
    pub last: Before<'a>,
    /// The file as that save left it.
    pub disk: Option<&'a [u8]>,
    /// Bytes the document may take.
    pub most: usize,
    /// Puts wrong track numbers in strips right. Only the user can decide that.
    pub repair: bool,
    /// The volumes of these sessions can have mutes that move in them.
    pub folded: bool,
    /// These sessions are without this of the file.
    pub bare: document::Unread,
    /// The number for the next track that the opened file does not have.
    pub next: u64,
    /// The document is made here, and all of it is known.
    pub ours: bool,
    /// A direct audio export has repeated mono labels and no stereo name conflicts.
    pub direct_mono: bool,
    /// Made where a save begins.
    pub(in crate::ptx) budget: Option<&'a recordings::Budget>,
}
impl<'a> From<Before<'a>> for Earlier<'a> {
    fn from(last: Before<'a>) -> Self {
        Self {
            last,
            disk: None,
            most: container::MAX_BYTES as usize,
            repair: false,
            folded: false,
            bare: Default::default(),
            next: 0,
            ours: false,
            direct_mono: false,
            budget: None,
        }
    }
}
pub(super) use newcomers::save_all as save;
/// The same for a session that has only tracks of the document.
fn write_edits(
    raw: &[u8],
    folder: &Path,
    chosen: bool,
    project: &Path,
    now: &Session,
    earlier: Earlier,
) -> Result<original::Rewritten> {
    let Earlier {
        last,
        disk,
        most,
        repair,
        folded,
        bare,
        next,
        ours,
        direct_mono: _,
        budget,
    } = earlier;
    let doc = Document::decode(raw)?.read_before(bare);
    let shown = |doc: &Document| assemble(doc, folder, chosen, Place::Keep(project));
    let mut before = shown(&doc)?;
    before.session.bind_media(project)?;
    let state = numbers::state(raw, &doc);
    // The user can have had the file put right by an earlier save.
    let right = |bytes| -> Result<bool> { Ok(numbers::right(bytes, &Document::decode(bytes)?)) };
    let (base, strips) = match &state {
        numbers::State::Fine => (raw, Strips::Fine),
        numbers::State::Wrong => (raw, Strips::Wrong),
        numbers::State::Mended(new, _) if disk.map_or(Ok(false), right)? => {
            (&new[..], Strips::Fine)
        }
        numbers::State::Mended(new, _) if repair => (&new[..], Strips::Repaired),
        numbers::State::Mended(_, tracks) => (raw, Strips::Repairable { tracks: *tracks }),
    };
    let user_tracks = &now.tracks;
    // A file made from this one, with every track known for what it was here.
    let again = |bytes: &[u8]| -> Result<(Session, listed::List)> {
        // What the user wrote since counts, also where an earlier version saw nothing.
        let unread = document::Unread {
            comments: false,
            ..bare
        };
        let mut written = Document::decode(bytes)?.read_before(unread);
        if let (Ok(Some(new)), Ok(Some(old))) = (&mut written.mixer, &doc.mixer) {
            new.numbers.extend(&old.numbers);
        }
        let links = links::Links::between(&written, &doc);
        links.conduct(&mut written);
        let Assembled {
            mut session, media, ..
        } = shown(&written)?;
        links.carry(&mut session);
        for t in session.tracks.iter_mut().filter(|_| bare.comments) {
            let mut all = user_tracks.iter().filter(|u| u.origin == t.origin);
            if all.all(|u| u.props.comments.is_empty()) {
                t.props.comments.clear();
            }
        }
        recognize(&mut session, &before.session, project)?;
        let list = listed::List::of((&written, &media), (&doc, &before.media));
        Ok((session, list))
    };
    // Playlists that the document has are tracks of its own reading. New ones are named,
    // and stay open.
    let mut now = now.clone();
    let mut joined = before.session.clone();
    joined.join_sides();
    playlists::unfold(&mut now, &joined, &doc)?;
    let (now, aside) = now.without_playlists()?;
    let mut user = now.into_owned();
    let views = without_views(&mut user)?;
    settle_paths(&mut user, project);
    // The document keeps the sides of a stereo track apart.
    let whole = user.whole_tracks(&before.session);
    let mut now = user.part_sides(&before.session);
    save::follow(&mut now, &before.session);
    // The document cannot take another depth. Its pans go by their positions.
    let depth = now.pan_depth;
    now.set_pan_depth(before.session.pan_depth);
    now.pan_depth = depth;
    let now = &now;
    let clock = Clock::new(doc.rate, &doc.tempos);
    let from = (&before.homes, before.lanes.as_slice());
    let shelf = recordings::Shelf {
        folded,
        bare,
        home: project.parent().unwrap_or(Path::new("")),
        local: local_audio(folder)?,
        times: disk.map_or(Ok(Default::default()), recordings::times)?,
        most,
        held: gain::held(&doc, &before.lanes, &before.session),
        known: Default::default(),
        limits: recordings::Limits {
            ours,
            budget,
            ..Default::default()
        },
    };
    type Read = (Session, listed::List);
    type Written = (Vec<u8>, Read, Vec<save::Lost>, Option<save::Stuck>);
    // What the user did to clips that can have a gain shows only before anything
    // is taken apart, rounded or left out.
    let (doubtful, locked) = gain::touched(
        &user,
        &whole,
        now,
        (&before.session, &before.lanes),
        &shelf.held,
    );
    let none = BTreeSet::new();
    let was = save::Was {
        opened: &before.session,
        last: match last {
            Before::Known(last) => Some(last),
            _ => None,
        },
    };
    let write = |now: &Session, order: &Order, first: bool| -> Result<Written> {
        // Later the tracks in question have their last saved clips.
        shelf.limits.back.set(!first);
        let (locked, doubtful) = match first {
            true => (&locked, &doubtful[..]),
            false => (&none, &[][..]),
        };
        let (bytes, mut refused, stuck) = save::rewrite(
            base,
            &doc,
            &clock,
            from,
            &before.session,
            (now, order, locked),
            &shelf,
        )?;
        refused.extend_from_slice(doubtful);
        let (mut reopened, list) = again(&bytes)?;
        unnamed(&mut refused, &reopened);
        save::settle(&mut reopened, now, was, &refused);
        Ok((bytes, (reopened, list), refused, stuck))
    };
    let (mut bytes, (mut parted, list), refused, mut why) = write(now, &Order::of(now), true)?;
    let mut lost = save::with_refused(save::unwritten(now, (&parted, &list), was), &refused);
    let mut undone = vec![];
    let mut hint = None;
    let held;
    let last = match last {
        _ if lost.is_empty() => None,
        Before::Nothing => None,
        Before::Known(last) => Some(last),
        Before::File(bytes) => {
            held = again(bytes)?.0;
            Some(&held)
        }
    };
    if let Some(last) = last {
        let known = save::Was {
            last: Some(last),
            ..was
        };
        // What such a file lacks of this session and of the last save.
        let order = save::Lost::from("Track order");
        let judge = |(parted, list): &Read, again: &[save::Lost], stuck: bool| {
            let mut all = refused.clone();
            // Recordings of the earlier save can be gone by now.
            let files = again.iter().filter(|l| l.file.is_some());
            let files = files.filter(|l| !refused.contains(l));
            all.extend(files.cloned());
            unnamed(&mut all, parted);
            let mut lost = save::with_refused(save::unwritten(now, (parted, list), was), &all);
            let undone = save::unwritten(last, (parted, list), known);
            let undone = save::with_refused(undone, again);
            // Not even the last order can be written any more. The tracks that are
            // left need not show that.
            if stuck && undone.contains(&order) && !lost.contains(&order) {
                lost.push(order.clone());
            }
            (lost, undone)
        };
        let mut held = save::fall_back(now, last, &lost, &before.homes);
        let table = refused.contains(&save::GROUPS.into());
        grouped::fall_back(&mut held, last, &parted, table);
        let gone = save::only_saved(now, last, &before.session);
        let (mut wish, after) = (Order::of(last), Order::after(now, last));
        // An order that cannot be written must not undo the one before it. With
        // the tracks that stay, that can show only now.
        let round = match lost.contains(&order) {
            true => None,
            false => write(&held, &after, false).ok(),
        };
        why = why.or(round.as_ref().and_then(|r| r.3));
        let round = match round.filter(|r| r.3.is_none()) {
            Some(round) => {
                wish = after;
                Ok(round)
            }
            None => write(&held, &wish, false),
        };
        match round {
            Ok((new, read, again, stuck)) => {
                (lost, undone) = judge(&read, &again, stuck.is_some());
                (bytes, parted) = (new, read.0);
            }
            // Without the recordings that are in the way, or the first result stays, with
            // all that it takes out of the file named.
            Err(e) => {
                match write(&save::without_files(held.clone(), &gone), &wish, false) {
                    Ok((new, read, again, stuck)) => {
                        (lost, undone) = judge(&read, &again, stuck.is_some());
                        (bytes, parted) = (new, read.0);
                    }
                    Err(_) => {
                        undone = save::unwritten(last, (&parted, &list), known);
                        undone = save::with_refused(undone, &refused);
                    }
                }
                let files = gone.iter().map(|f| f.file_name().unwrap_or_default());
                let files = files.map(|f| f.to_string_lossy()).collect::<Vec<_>>();
                let files = match files.is_empty() {
                    true => String::new(),
                    false => format!(
                        ". It has recordings that this session lacks: {}",
                        files.join(", ")
                    ),
                };
                hint = Some(format!(
                    "What was saved before cannot be written again: {e}{files}"
                ));
            }
        }
        // All tracks share some limits, so a new edit can take the place of a saved
        // one, in any attempt. Then no new edit of clips goes in. Only recordings that
        // turn out to be gone are left out of what was saved.
        let mut calm = save::without_new_clips(&held, last, &before.session);
        if shelf.limits.met.get() && save::clips_undone(&lost, &parted, &calm) > 0 {
            for _ in 0..2 {
                let round = write(&calm, &wish, false);
                let lacks = match &round {
                    Ok(round) => round.2.iter().filter_map(|l| l.file.clone()).collect(),
                    Err(_) => gone.clone(),
                };
                calm = save::without_files(calm, &lacks);
                let left = save::clips_undone(&lost, &parted, &calm);
                if let Ok((new, read, again, stuck)) = round
                    && let (less, still) = judge(&read, &again, stuck.is_some())
                    && save::clips_undone(&less, &read.0, &calm) < left
                {
                    (lost, undone) = (less, still);
                    (bytes, parted) = (new, read.0);
                }
                if lacks.is_empty() || save::clips_undone(&lost, &parted, &calm) == 0 {
                    break;
                }
            }
            hint.get_or_insert(
                "The new edits of clips need more than one save can hold. Undo some of them \
                 to have the others saved"
                    .into(),
            );
        }
        if !grouped::stays(&parted, &held, last) {
            let why = "The groups that were saved before cannot be written any more. Undo the \
                       last change of a group";
            return Err(why.into());
        }
    }
    if ours {
        // Those that the session lacks are the ones that the document was made with.
        lost.retain(|l| !save::is_removed(l));
    }
    // Tracks of an own document are none that the user knows.
    let why = match ours {
        true => None,
        false => save::why_tracks_stay(raw, &doc, &before.homes, now, &lost, why),
    };
    let mut notices = save::notices(&save::unite(lost, &whole), &undone);
    let aside = aside.iter();
    let aside = aside.map(|(_, [track, name])| format!("{track}: alternate playlist {name}"));
    notices.extend(aside.map(Into::into));
    notices.extend(views.into_iter().map(Into::into));
    let edits = notices.len();
    let why = why.map(|w| w.to_string());
    notices.extend(why.into_iter().chain(hint).map(Into::into));
    let mut reopened = parted.clone();
    reopened.join_sides();
    playlists::fold(&mut reopened, raw);
    Ok(original::Rewritten {
        bytes,
        notices,
        missing: vec![],
        returning: vec![],
        edits,
        strips,
        seconds: Default::default(),
        stale: Default::default(),
        reopened,
        parted,
        numbers: vec![],
        next,
    })
}
/// Takes out what windows look like and what memory locations recall beside their place,
/// which no file here was seen to have, and names it.
fn without_views(session: &mut Session) -> Result<Vec<String>> {
    let mut out = Vec::new();
    session.locations.retain_mut(|place| {
        let name = &place.name;
        let general = std::mem::take(&mut place.general);
        if general.timeless {
            out.push(format!("Memory location {name}, as it has no place"));
        } else if !general.is_plain() {
            let what = "What is recalled beside its place by memory location";
            out.push(format!("{what} {name}"));
        }
        !general.timeless
    });
    let mut ids = false;
    let mut rigs = false;
    let report_at = out.len();
    let mut omitted = false;
    for clip in &mut session.loose {
        ids |= clip.props.recorded_on.take().is_some();
        rigs |= clip.props.amp.take().is_some();
        rigs |= !std::mem::take(&mut clip.props.pedals).is_empty();
        omitted |= clip.props.effects.take().is_some();
    }
    if omitted {
        out.push("Clip Effects in the Clip List".into());
    }
    for track in &mut session.tracks {
        let mut omitted = false;
        ids |= track.props.recording_id.take().is_some();
        for clip in &mut track.clips {
            ids |= clip.props.recorded_on.take().is_some();
            rigs |= clip.props.amp.take().is_some();
            rigs |= !std::mem::take(&mut clip.props.pedals).is_empty();
            omitted |= clip.props.effects.take().is_some();
        }
        if omitted {
            out.push(format!(
                "Clip Effects on {} (render first to include the sound)",
                track.name
            ));
        }
        if std::mem::take(&mut track.props.saturation) != Default::default() {
            out.push(format!(
                "Mixer Saturation placement and bypass on {}",
                track.name
            ));
        }
        if !std::mem::take(&mut track.props.midi_properties).is_plain() {
            out.push(format!("MIDI Real-Time Properties on {}", track.name));
        }
        if track.has_trim() {
            track.coalesce_trim()?;
            out.push(format!(
                "Separate Trim automation on {} (coalesced)",
                track.name
            ));
        }
        if track.has_suspended_lanes() {
            out.push(format!("Suspended automation lanes on {}", track.name));
            track.resume_lanes();
        }
    }
    if std::mem::take(&mut session.grouping.saturation) != Default::default() {
        out.push(
            "Mixer Saturation master settings and processing (bounce the mix to include the sound)"
                .into(),
        );
    }
    if !std::mem::take(&mut session.grouping.project_notes).is_empty() {
        out.push("Project Notes".into());
    }
    if !std::mem::take(&mut session.grouping.film).is_plain() {
        out.push("Feet+Frames rate and offset".into());
    }
    if !std::mem::take(&mut session.grouping.tempo_links).is_empty() {
        out.push("Continuous tempo interpolation".into());
    }
    if !std::mem::take(&mut session.grouping.manual_tempo).is_plain() {
        out.push("Manual Tempo mode and remembered BPM".into());
    }
    if !std::mem::take(&mut session.grouping.configurations).is_empty() {
        out.push("Window configurations".into());
    }
    if rigs {
        out.insert(report_at, "Bro Amp clip settings".into());
    }
    if ids {
        out.insert(report_at, "Native recording track IDs".into());
    }
    Ok(out)
}
/// Some recordings were only refused next to others that are not written now.
/// Those that are in the session are not named as lost.
fn unnamed(refused: &mut Vec<save::Lost>, session: &Session) {
    let clips = session.tracks.iter().flat_map(|t| &t.clips);
    let there = clips.flat_map(|c| c.files()).map(|f| f.0);
    let there = there.collect::<BTreeSet<_>>();
    refused.retain(|l| l.file.as_deref().is_none_or(|f| !there.contains(f)));
}
/// Gives recordings the identities that were just found for the same files.
fn recognize(session: &mut Session, known: &Session, project: &Path) -> Result<()> {
    let clips = known.tracks.iter().flat_map(|t| &t.clips);
    let files = clips.flat_map(|c| c.files());
    let files = files.collect::<HashMap<_, _>>();
    let mut all = true;
    let clips = session.tracks.iter_mut().flat_map(|t| &mut t.clips);
    for (media, sha256) in clips.flat_map(|c| c.files_mut()) {
        *sha256 = files
            .get(media.as_path())
            .copied()
            .flatten()
            .map(Into::into);
        all &= sha256.is_some();
    }
    if !all {
        session.bind_media(project)?;
    }
    Ok(())
}

pub(super) fn import(input: &Path, folder: &Path, root: &Path) -> Result<Session> {
    let bytes = read(input)?;
    let doc = Document::decode(&bytes)?;
    let Assembled {
        mut session,
        media,
        warnings,
        ..
    } = assemble(&doc, folder, true, Place::Copy(root))?;
    // A converted session stands on its own.
    session.tracks.iter_mut().for_each(|t| t.origin = None);
    session.bind_media(&root.join("Session.brotools"))?;
    File::create_new(root.join("Source.ptx"))?.write_all(&bytes)?;
    let report = json!({
        "format": "ptx",
        "source_sha256": brotools_engine::file_sha256(&root.join("Source.ptx"))?,
        "limitations": LIMITS,
        "media": media.iter().map(|(&n, p)| json!({"original":doc.media[n].name,"copy":p})).collect::<Vec<_>>(),
        "session_plugins": doc.plugins,
        "first_tempo_sample":doc.first_tempo_sample,
        "song_start_sample":doc.song_start,
        "tempos": doc.tempos.iter().map(|t| json!({"tick":t.at,"bpm":t.bpm})).collect::<Vec<_>>(),
        "tracks": session.tracks.iter().map(|t| json!({"name":t.name,"clips":t.clips.len()})).collect::<Vec<_>>(),
        "warnings": warnings,
    });
    serde_json::to_writer_pretty(File::create_new(root.join("Import.json"))?, &report)?;
    Ok(session)
}

/// Puts the edits onto their mixer strips, or lists them plainly without a mixer.
fn strips(
    doc: &Document,
    mut audio: Vec<desk::Source>,
    mut score: Vec<desk::Source>,
    clock: &Clock,
    warnings: &mut Warnings,
    budget: &mut usize,
) -> Result<(Vec<Track>, Homes)> {
    use desk::Source;
    let plain = |sources: Vec<Source>| {
        sources.into_iter().flat_map(|s| match s {
            Source::Audio(lanes) => lanes,
            Source::Midi(track) => vec![*track],
        })
    };
    let refused = match &doc.mixer {
        Ok(None) => return Ok((plain(audio).chain(plain(score)).collect(), vec![])),
        Ok(Some(mixer)) if desk::matches(mixer, doc) => {
            let count = |kind| mixer.strips.iter().filter(|s| s.kind == kind).count();
            // Rows past the visible tracks are playlists the session keeps aside.
            let spare = audio.split_off(count(mixer::Kind::Audio));
            let resting = score.split_off(count(mixer::Kind::Instrument));
            let mut aside = plain(spare).chain(plain(resting)).collect::<Vec<_>>();
            let hidden = aside
                .iter()
                .map(|t| t.name.clone())
                .collect::<BTreeSet<_>>();
            if !hidden.is_empty() {
                warnings.push(json!({"alternate_playlists":hidden}));
            }
            aside.iter_mut().for_each(|t| t.mute = true);
            // Edits arrive by kind, strips in the order of the mixer.
            let (mut audio, mut score) = (audio.into_iter(), score.into_iter());
            let ordered = mixer
                .strips
                .iter()
                .filter_map(|s| match s.kind {
                    mixer::Kind::Audio => audio.next(),
                    mixer::Kind::Instrument => score.next(),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let plugins = &doc.plugins;
            let built = desk::build(mixer, plugins, &ordered, hidden, clock, warnings, budget);
            match built {
                Ok((mut tracks, homes)) => {
                    tracks.extend(aside);
                    return Ok((tracks, homes));
                }
                Err(e) => {
                    warnings.push(json!({"mixer_not_applied":e.to_string()}));
                    return Ok((plain(ordered).chain(aside).collect(), vec![]));
                }
            }
        }
        Ok(Some(_)) => "the mixer lists different tracks",
        Err(e) => e.as_str(),
    };
    warnings.push(json!({"mixer_not_applied":refused}));
    Ok((plain(audio).chain(plain(score)).collect(), vec![]))
}

struct Assembled {
    session: Session,
    media: BTreeMap<usize, PathBuf>,
    warnings: Vec<Value>,
    homes: Homes,
    lanes: Vec<Placed>,
}
fn assemble(doc: &Document, folder: &Path, chosen: bool, place: Place) -> Result<Assembled> {
    let clock = Clock::new(doc.rate, &doc.tempos);
    let mut warnings = Warnings::default();
    let mut sources = Sources {
        doc,
        local: local_audio(folder)
            .map_err(|e| needs_audio(format!("{}: {e}", folder.display())))?,
        place,
        chosen,
        claimed: HashMap::new(),
        mapped: BTreeMap::new(),
    };
    // Check the expanded size before walking any playlist on behalf of a track.
    let mut lanes = 0usize;
    let mut placed = BTreeSet::new();
    for &n in doc.tracks.iter().flat_map(|t| &t.channels) {
        lanes = lanes.saturating_add(LANE_COST + doc.playlists[n].events.len());
        placed.insert(n);
    }
    if lanes > MAX_EVENTS {
        return Err("session places too many events".into());
    }
    // Report every missing recording at once, before copying anything.
    let needed = placed
        .iter()
        .flat_map(|&n| &doc.playlists[n].events)
        // Empty clips are left out later and need no recording.
        .filter(|e| !e.fade && doc.clips[e.index].frames > 0)
        .map(|e| doc.clips[e.index].media)
        .collect::<BTreeSet<_>>();
    let audio = needed
        .iter()
        .fold(0u64, |n, &m| n.saturating_add(doc.media[m].frames));
    if audio > MAX_AUDIO {
        return Err("session needs more than 64 GiB of audio in memory".into());
    }
    let missing = needed
        .iter()
        .filter_map(|&n| sources.locate(n).err())
        .map(|e| e.to_string())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(needs_audio(format!(
            "{} of {} recordings unavailable, starting with {}",
            missing.len(),
            needed.len(),
            missing[0]
        )));
    }
    let mut session = Session {
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: song_origin(doc.song_start),
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        version: 1,
        locations: locations(doc, &clock, &mut warnings),
        minimum_frames: None,
        sample_rate: doc.rate,
        tracks: vec![],
    };
    let mut budget = MAX_EVENTS;
    let mut used = BTreeSet::new();
    let mut audio = Vec::new();
    let mut placed_tracks = 0usize;
    let mut origins = Vec::new();
    for row in &doc.tracks {
        let width = row.channels.len();
        if width > 2 {
            warnings.push(json!({"track":row.name,"channels":width,"layout":"Each channel became a separate centred track. Surround positions are not applied."}));
        }
        // Take groups were numbered by the first track they hold.
        let group = u32::try_from(placed_tracks + 1)?;
        placed_tracks += width;
        let mut lanes = Vec::with_capacity(width);
        for (channel, &index) in row.channels.iter().enumerate() {
            used.insert(index);
            let (clips, placed) = lane(
                save::origin(Origin::Audio, origins.len()),
                index,
                (channel, width),
                &clock,
                &mut sources,
                &mut warnings,
                &mut budget,
            )?;
            let (name, balance) = match (width, channel) {
                (2, 0) => (format!("{} · L", row.name), -1.),
                (2, _) => (format!("{} · R", row.name), 1.),
                (1, _) => (row.name.clone(), 0.),
                _ => (format!("{} · {}", row.name, channel + 1), 0.),
            };
            let mut lane = track(name, balance, clips);
            lane.origin = Some(placed.origin);
            origins.push(placed);
            lanes.push(lane);
        }
        if width == 2 {
            let (l, r) = (&lanes[0].clips, &lanes[1].clips);
            // Linked edits need the same clip boundaries on both sides.
            let level = l.len() == r.len()
                && l.iter()
                    .zip(r)
                    .all(|(a, b)| (a.start, a.frames) == (b.start, b.frames));
            if level {
                for (side, lane) in (1..).zip(&mut lanes) {
                    lane.take = Some(Take {
                        group,
                        lane: 0,
                        side,
                    });
                }
            } else {
                warnings.push(json!({"unlinked_stereo":row.name}));
            }
        }
        audio.push(desk::Source::Audio(lanes));
    }
    let unlisted = doc
        .playlists
        .iter()
        .enumerate()
        .filter(|(n, _)| !used.contains(n))
        .map(|(_, p)| p.name.as_str())
        .collect::<Vec<_>>();
    if !unlisted.is_empty() {
        warnings.push(json!({"playlists_without_tracks":unlisted}));
    }
    let unheard = gain::unheard(doc, &origins);
    unheard.into_iter().for_each(|w| warnings.push(w));
    let mut score = Vec::new();
    for (i, list) in doc.midi_playlists.iter().enumerate() {
        let mut track = midi(list, doc, i == doc.conductor, &mut warnings, &mut budget)?;
        track.origin = Some(save::origin(Origin::Midi, i));
        score.push(desk::Source::Midi(Box::new(track)));
    }
    let homes;
    (session.tracks, homes) = strips(doc, audio, score, &clock, &mut warnings, &mut budget)?;
    // Without the mixer nobody knows who is in them.
    if let (Ok(Some(mixer)), false) = (&doc.mixer, homes.is_empty()) {
        let rows = mixer.groups.iter().flatten();
        for row in rows {
            session.grouping.groups.push(row.shown());
            let inside = homes.iter().filter(|h| row.tracks.contains(&h.strip));
            for home in inside {
                let mut tracks = session.tracks.iter_mut();
                if let Some(t) = tracks.find(|t| t.origin == Some(home.origin)) {
                    t.props.groups.insert(row.number);
                }
            }
        }
        let names = session.grouping.groups.iter().map(|g| &g.name);
        let names = names.collect::<Vec<_>>();
        if !names.is_empty() {
            warnings.push(json!({"groups_partly_read":names}));
        }
        if let Some(names) = &mixer.ungrouped {
            warnings.push(json!({"groups_unread":names}));
        }
    }
    let steady = matches!(doc.tempos.as_slice(), [] | [Tempo { bpm: 120., .. }]);
    if doc.midi_playlists.is_empty() && !steady {
        // Keep the grid on the session tempo when there is no MIDI to carry it.
        let conductor = Playlist {
            name: "Tempo".into(),
            events: vec![],
        };
        session
            .tracks
            .push(midi(&conductor, doc, true, &mut warnings, &mut budget)?);
    }
    if doc.song_start == 0
        && let Some(t) = doc.tempos.first().filter(|t| t.at > 0)
    {
        warnings.push(json!({"song_start_unresolved":t.at}));
    }
    if let Some(samples) = tempo_drift(doc, &session, &clock) {
        warnings.push(json!({"midi_tempo_rounding_samples":samples}));
    }
    Ok(Assembled {
        session,
        media: sources.mapped,
        warnings: warnings.finish(),
        homes,
        lanes: origins,
    })
}
