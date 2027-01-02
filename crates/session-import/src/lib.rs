//! Import AAF audio compositions and tab-delimited session information.
mod aaf;
mod aiff;
pub fn is_aiff(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["aif", "aiff", "aifc"]
            .iter()
            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
    })
}
mod bridge;
mod locations;
mod ptx;
mod smf;
mod text_source;
mod text_time;
pub use ptx::{
    PluginRef,
    export::{Export, export as export_ptx},
    inspect as inspect_ptx,
    original::{Copies, Moved, Original, Rewritten, Strips},
    seconds::{Second, Seconds},
    stale::Stale,
};
pub use smf::{export_midi, read_midi};
pub fn is_midi(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mid") || ext.eq_ignore_ascii_case("midi"))
}
/// Session documents from other applications that open directly.
pub const FOREIGN: &[&str] = &[
    "ptx", "ptxt", "ptbridge", "aaf", "txt", "aif", "aiff", "aifc",
];
pub fn is_foreign(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| FOREIGN.iter().any(|known| ext.eq_ignore_ascii_case(known)))
}
/// A problem the user can settle by answering a question.
#[derive(Debug)]
pub enum Trouble {
    /// The recordings need to come from a folder the user picks.
    Audio(String),
    /// Alternate takes cannot be resolved. The main playlists may still open.
    Takes(String),
    /// Mixed media rates need approval to convert to the proposed project rate.
    MixedRates(u32),
    /// A wider AAF mono group requires permission to change the track layout.
    SplitAaf,
}
impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Audio(why) | Self::Takes(why) => f.write_str(why),
            Self::SplitAaf => f.write_str(
                "wide AAF mono groups require approval to split into separate muted tracks",
            ),
            Self::MixedRates(rate) => write!(
                f,
                "mixed AAF media sample rates require approval to convert to {rate} Hz"
            ),
        }
    }
}
impl std::error::Error for Trouble {}

/// A recording that cannot be listed or read calls for another folder.
pub(crate) fn source_error(path: &Path, e: impl std::fmt::Display) -> Trouble {
    Trouble::Audio(format!("{}: {e}", path.display()))
}
/// Copy one recording. Read failures concern the source, write failures do not.
pub(crate) fn copy_recording(source: &Path, out: &mut impl Write) -> Result<()> {
    let mut input = fs::File::open(source).map_err(|e| source_error(source, e))?;
    let mut block = vec![0; 1 << 18];
    loop {
        match std::io::Read::read(&mut input, &mut block) {
            Ok(0) => return Ok(()),
            Ok(n) => out.write_all(&block[..n])?,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(source_error(source, e).into()),
        }
    }
}

#[derive(Default)]
pub struct Choices {
    /// Folder the user picked for the recordings.
    pub audio: Option<PathBuf>,
    /// The user agreed to open a snapshot without its alternate takes.
    pub main_only: bool,
}
/// Each AAF conversion requires an independent affirmative choice.
#[derive(Default, Clone, Copy)]
pub struct AafOptions {
    /// Resample into a new project at this rate, keeping original media.
    pub rate: Option<u32>,
    /// Split wider mono slot groups into numbered muted tracks.
    pub split_mono: bool,
}

pub struct Opened {
    pub session: Session,
    /// Where the native project lives, or would be saved for in-place opens.
    pub project: PathBuf,
    /// False while the project exists only in memory.
    pub saved: bool,
    pub note: String,
    /// Edits in this session that did not come across, one per line.
    pub left_out: Vec<String>,
    /// The PTX file this session is saved to.
    pub original: Option<Original>,
}
fn reject_omf(info: &Path) -> Result<()> {
    // OMF and AAF are distinct containers. Never send OMF through the text fallback.
    if info
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("omf") || ext.eq_ignore_ascii_case("omfi"))
    {
        return Err("OMF import is unsupported. Export an AAF audio composition or aligned WAV stems from the source application.".into());
    }
    Ok(())
}

/// Open another application's session, converting whatever it needs.
///
/// PTX documents open in memory against their original recordings. Formats
/// that embed or need rewritten audio convert into a new folder alongside.
pub fn open(path: &Path, choices: &Choices) -> Result<Opened> {
    open_with_aaf_rate(path, choices, None)
}

/// Supplying a rate authorizes resampling of AAF recordings into separate files.
pub fn open_with_aaf_rate(path: &Path, choices: &Choices, rate: Option<u32>) -> Result<Opened> {
    open_with_aaf_options(
        path,
        choices,
        AafOptions {
            rate,
            ..Default::default()
        },
    )
}

/// Open with explicit AAF approvals. Other formats use the ordinary defaults.
pub fn open_with_aaf_options(
    path: &Path,
    choices: &Choices,
    options: AafOptions,
) -> Result<Opened> {
    reject_omf(path)?;
    if (options.rate.is_some() || options.split_mono)
        && !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("aaf"))
    {
        return Err("expected an AAF file".into());
    }
    let has = |ext: &str| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let picked = choices.audio.as_deref();
    if ptx::is_document(path) {
        let project = path.with_extension("brotools");
        let raw = ptx::read(path)?;
        let (mut session, mut left_out) =
            ptx::open(&raw, picked.unwrap_or(parent), picked.is_some(), &project)?;
        session.join_sides();
        let tracks = ptx::playlists::fold(&mut session, &raw);
        left_out.retain(|l| !l.starts_with(ptx::AS_TRACKS));
        if !tracks.is_empty() {
            left_out.push(format!("{}{}", ptx::AS_TRACKS, tracks.join(", ")));
        }
        return Ok(Opened {
            session,
            original: Some(Original::new(path, raw, picked, &project)),
            project,
            saved: false,
            note:
                "plug-in automation is limited to supported bypass and mapped continuous controls"
                    .into(),
            left_out,
        });
    }
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut folder = parent.join(format!("{name} - Bro Tools"));
    let mut copy = 2;
    while folder.try_exists()? {
        folder = parent.join(format!("{name} - Bro Tools {copy}"));
        copy += 1;
    }
    // These formats copy recordings found by file name. Without a content hash
    // a stale file with the same name would pass, so the user picks the folder.
    let nested = parent.join("Audio Files");
    let nothing = tempfile::tempdir()?;
    let mut strict = false;
    let audio = match picked {
        Some(folder) => folder,
        None if has("ptbridge") && bridge::is_hashed(path)? => {
            // The conversion reads the file again, so it must insist on hashes.
            strict = true;
            if nested.is_dir() { &nested } else { parent }
        }
        None if has("ptbridge") || has("txt") => {
            return Err(Trouble::Audio("this session keeps its audio separately".into()).into());
        }
        // Embedded audio converts without any folder.
        None => nothing.path(),
    };
    let takes = has("ptbridge") && !choices.main_only;
    let project = convert_audio(path, audio, &folder, takes, strict, options)?;
    let mut note = format!("project created in {}", folder.display());
    if choices.main_only {
        note.push_str(" · alternate takes left out");
    }
    Ok(Opened {
        session: Session::load(&project)?,
        project,
        saved: true,
        note,
        left_out: vec![],
        original: None,
    })
}
use brotools_engine::{Result, Session, Track};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const LIMITS: &str = "Whole-file events or explicit source offsets in samples, static dB clip gain, clip mutes and supported sample markers. No processing, fades, automation, routing, MIDI, musical marker anchors or plug-in state applied. Timecode settings are applied only for timecode EDLs. Full original text retained in Source.txt.";
#[derive(Serialize)]
struct Event {
    line: usize,
    #[serde(flatten)]
    source: text_source::Source,
    muted: bool,
    gain: f32,
    clip: String,
    start: u64,
    frames: u64,
}
#[derive(Serialize)]
struct Playlist {
    name: String,
    muted: bool,
    events: Vec<Event>,
}
#[derive(Serialize)]
struct Report {
    encoding: &'static str,
    time_base: text_time::Scale,
    limitations: &'static str,
    markers: Vec<brotools_engine::Location>,
    marker_warnings: Vec<String>,
    sample_rate: u32,
    tracks: Vec<Playlist>,
    media: BTreeMap<String, PathBuf>,
    #[serde(skip)]
    listed_sources: BTreeSet<String>,
}

fn label(s: &str) -> String {
    s.trim().trim_end_matches(':').to_ascii_uppercase()
}
/// Decode a text export without guessing a legacy code page or byte order.
/// Only the parsing copy is normalized. Source.txt keeps the original bytes.
fn session_text(original: &[u8]) -> Result<(std::borrow::Cow<'_, str>, &'static str)> {
    use std::borrow::Cow;
    let (text, encoding): (Cow<'_, str>, _) = match original {
        [0xff, 0xfe, 0, 0, ..] | [0, 0, 0xfe, 0xff, ..] => {
            return Err("UTF-32 session text is unsupported".into());
        }
        [0xff, 0xfe, bytes @ ..] | [0xfe, 0xff, bytes @ ..] => {
            let little = original[0] == 0xff;
            let read = if little {
                u16::from_le_bytes
            } else {
                u16::from_be_bytes
            };
            let (pairs, remainder) = bytes.as_chunks::<2>();
            if !remainder.is_empty() {
                return Err("truncated UTF-16 session text".into());
            }
            let units = pairs.iter().copied().map(read);
            let text = char::decode_utf16(units)
                .collect::<std::result::Result<String, _>>()
                .map_err(|_| "invalid UTF-16 session text")?;
            (
                Cow::Owned(text),
                if little { "UTF-16LE" } else { "UTF-16BE" },
            )
        }
        _ => (
            Cow::Borrowed(
                std::str::from_utf8(original)
                    .map_err(|_| "session text requires UTF-8 or UTF-16 with a byte-order mark")?,
            ),
            "UTF-8",
        ),
    };
    if text.contains('\0') {
        return Err("unexpected NUL in session text. UTF-16 needs a byte-order mark".into());
    }
    let text = if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    };
    Ok((text, encoding))
}

fn parse(text: &str, encoding: &'static str) -> Result<Report> {
    let mut tracks = Vec::<Playlist>::new();
    let mut rate = None;
    let mut header = text_time::Header::default();
    let mut time_base = None;
    let mut declared = None;
    let mut columns = Vec::<String>::new();
    let mut source_map = BTreeMap::<String, text_source::Source>::new();
    let mut event_rows = false;
    let mut clip_rows = false;
    let mut marker_rows = false;
    for (n, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let number = n + 1;
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').map(str::trim).collect();
        let key = label(fields[0]);
        let value = fields.get(1).copied().unwrap_or("");
        let compact = key.replace(' ', "");
        if fields[1..].iter().all(|s| s.is_empty())
            && (compact.ends_with("LISTING") || compact.ends_with("LIST"))
        {
            marker_rows = locations::heading(&key);
        }
        if matches!(
            key.as_str(),
            "TRACK NAME"
                | "SESSION NAME"
                | "SAMPLE RATE"
                | "# OF AUDIO TRACKS"
                | "TIME FORMAT"
                | "TIMECODE FORMAT"
                | "SESSION START TIMECODE"
        ) {
            marker_rows = false;
        }
        if marker_rows {
            event_rows = false;
            clip_rows = false;
            continue;
        }
        // A declaration only occupies the first two columns. A full
        // playlist event or source-list row may have a literal header
        // name in the first cell and a time or source trim farther along.
        let has_data = fields.iter().skip(2).any(|v| !v.is_empty());
        let data_row = (event_rows || clip_rows) && has_data;
        let title = !has_data && matches!(key.as_str(), "TRACK NAME" | "SESSION NAME");
        // A comment can also contain a column label. Let the event
        // parser diagnose invalid signed times instead of losing the row.
        let positioned = data_row
            && columns.iter().zip(&fields).any(|(heading, cell)| {
                matches!(
                    heading.as_str(),
                    "START TIME"
                        | "END TIME"
                        | "DURATION"
                        | "SOURCE OFFSET"
                        | "SOURCE OFFSET (SAMPLES)"
                ) && (cell.starts_with(['+', '-'])
                    || cell.as_bytes().first().is_some_and(u8::is_ascii_digit))
            });
        let names = fields.iter().map(|v| label(v)).collect::<Vec<_>>();
        if !title && !positioned && names.iter().any(|x| x == "CLIP NAME" || x == "REGION NAME") {
            event_rows = names.iter().any(|x| x == "START TIME");
            clip_rows = !event_rows && names.iter().any(|x| x == "FILE NAME" || x == "SOURCE FILE");
            if !clip_rows && !event_rows {
                return Err(format!("line {number}: unknown clip table").into());
            }
            columns = names;
            continue;
        }
        match key.as_str() {
            "TIME FORMAT" | "TIMECODE FORMAT" | "SESSION START TIMECODE"
                if !event_rows && !clip_rows =>
            {
                if time_base.is_some() {
                    return Err(format!("line {number}: late {key} declaration").into());
                }
                header
                    .set(&key, value)
                    .map_err(|e| format!("line {number}: {e}"))?;
            }
            "SAMPLE RATE" if !data_row => {
                let (integer, decimal) = value.split_once('.').unwrap_or((value, ""));
                if decimal.chars().any(|c| c != '0') || rate.is_some() {
                    return Err("ambiguous sample rate".into());
                }
                let hz = integer.parse::<u32>()?;
                if hz == 0 {
                    return Err("sample rate must be positive".into());
                }
                rate = Some(hz);
            }
            "# OF AUDIO TRACKS" if !data_row => {
                let count = value.parse::<usize>()?;
                if declared.is_some_and(|earlier| earlier != count) {
                    return Err(format!("line {number}: conflicting audio track count").into());
                }
                declared = Some(count);
            }
            "TRACK NAME" if !data_row => {
                if value.is_empty() {
                    return Err(format!("line {number}: missing track name").into());
                }
                tracks.push(Playlist {
                    name: value.into(),
                    muted: false,
                    events: vec![],
                });
                clip_rows = false;
                event_rows = false;
            }
            "STATE" if !event_rows && !data_row => {
                if let Some(track) = tracks.last_mut() {
                    track.muted = value
                        .split_whitespace()
                        .any(|v| matches!(label(v).as_str(), "MUTED" | "MUTE" | "INACTIVE"));
                }
            }
            _ if fields[1..].iter().all(|v| v.is_empty())
                && (key.replace(' ', "").ends_with("LISTING")
                    || key.contains("LISTING ")
                    || key.ends_with(" LIST")) =>
            {
                clip_rows = false;
                event_rows = false;
            }
            _ if event_rows || clip_rows => {
                let row = text_source::Row {
                    line: number,
                    columns: &columns,
                    fields: &fields,
                };
                let name = row
                    .column(&["CLIP NAME", "REGION NAME"])?
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("line {number}: missing clip name"))?;
                let source = row.source()?;
                if clip_rows {
                    if let Some(earlier) = source_map.insert(name.into(), source.clone())
                        && earlier != source
                    {
                        return Err(format!("line {number}: ambiguous source for {name}").into());
                    }
                    continue;
                }
                let hz = rate
                    .ok_or_else(|| format!("line {number}: missing sample rate before events"))?;
                let first = row
                    .column(&["START TIME"])?
                    .ok_or_else(|| format!("line {number}: missing START TIME"))?;
                let scale = match time_base {
                    Some(scale) => scale,
                    None => {
                        let scale = header
                            .scale(first, hz)
                            .map_err(|e| format!("line {number}: {e}"))?;
                        time_base = Some(scale);
                        scale
                    }
                };
                let start = scale
                    .samples(first, hz, false)
                    .map_err(|e| format!("line {number}: START TIME {e}"))?;
                let position = |field: &str| -> Result<Option<u64>> {
                    row.column(&[field])?
                        .filter(|v| !v.is_empty())
                        .map(|v| {
                            scale
                                .samples(v, hz, field == "DURATION")
                                .map_err(|e| format!("line {number}: {field} {e}").into())
                        })
                        .transpose()
                };
                let end = position("END TIME")?;
                let duration = position("DURATION")?;
                let frames = duration
                    .or_else(|| end?.checked_sub(start))
                    .filter(|&length| {
                        length > 0
                            && start
                                .checked_add(length)
                                .is_some_and(|to| end.is_none_or(|e| e == to))
                    })
                    .ok_or_else(|| {
                        format!("line {number}: missing or inconsistent event boundaries")
                    })?;
                let muted =
                    match label(row.column(&["STATE", "CLIP STATE"])?.unwrap_or("")).as_str() {
                        "MUTE" | "MUTED" => true,
                        "" | "UNMUTED" | "ACTIVE" | "PLAY" => false,
                        _ => return Err(format!("line {number}: unsupported event state").into()),
                    };
                let gain = match row.column(&["CLIP GAIN", "CLIP GAIN (DB)", "CLIP GAIN DB"])? {
                    None | Some("") => 1.,
                    Some(v) => {
                        let raw = v.trim_end_matches(|c: char| c.is_ascii_whitespace());
                        let db = if raw.to_ascii_lowercase().ends_with("db") {
                            raw[..raw.len() - 2].trim()
                        } else {
                            if columns.iter().any(|h| h == "CLIP GAIN") {
                                return Err(
                                    format!("line {number}: clip gain needs a dB unit").into()
                                );
                            }
                            raw
                        };
                        let db = db
                            .parse::<f32>()
                            .map_err(|_| format!("line {number}: invalid clip gain"))?;
                        if !(-144.0..=36.0).contains(&db) {
                            return Err(format!("line {number}: invalid static dB gain").into());
                        }
                        10f32.powf(db / 20.)
                    }
                };
                let track = tracks.last_mut().ok_or("event before track header")?;
                track.events.push(Event {
                    line: number,
                    source,
                    muted,
                    gain,
                    clip: name.into(),
                    start,
                    frames,
                });
            }
            _ if fields[0].parse::<usize>().is_ok() && !tracks.is_empty() => {
                return Err(format!("line {number}: unrecognized event table").into());
            }
            _ => {}
        }
    }
    if tracks.iter().all(|t| t.events.is_empty()) {
        return Err("no track EDL events found".into());
    }
    if declared.is_some_and(|count| count != tracks.len()) {
        return Err("audio track count mismatch".into());
    }
    let sample_rate = rate.ok_or("missing sample rate")?;
    let time_base = time_base.ok_or("missing event time scale")?;
    for event in tracks.iter_mut().flat_map(|t| &mut t.events) {
        event.source.resolve(
            &event.clip,
            source_map.get(&event.clip),
            time_base,
            event.line,
        )?;
    }
    let (markers, marker_warnings) =
        locations::parse_positions(text, |v| time_base.samples(v, sample_rate, false).ok());
    Ok(Report {
        encoding,
        time_base,
        markers,
        marker_warnings,
        limitations: LIMITS,
        sample_rate,
        tracks,
        media: BTreeMap::new(),
        listed_sources: source_map.into_values().map(|source| source.file).collect(),
    })
}

/// Convert into a fresh portable directory. Publish the playable session last.
pub fn convert(info: &Path, media: &Path, destination: &Path) -> Result<PathBuf> {
    convert_with_options(info, media, destination, false)
}

/// Expand alternate audio playlists into muted native tracks when requested.
pub fn convert_with_options(
    info: &Path,
    media: &Path,
    destination: &Path,
    takes: bool,
) -> Result<PathBuf> {
    convert_audio(
        info,
        media,
        destination,
        takes,
        false,
        AafOptions::default(),
    )
}

/// Import a companion with source-recorded digests required for every selected WAV.
pub fn convert_verified(
    info: &Path,
    media: &Path,
    destination: &Path,
    takes: bool,
) -> Result<PathBuf> {
    convert_audio(info, media, destination, takes, true, AafOptions::default())
}

/// Make a new project at the requested rate, retaining original AAF media.
pub fn convert_aaf_at(info: &Path, media: &Path, destination: &Path, rate: u32) -> Result<PathBuf> {
    convert_aaf(
        info,
        media,
        destination,
        AafOptions {
            rate: Some(rate),
            ..Default::default()
        },
    )
}

/// Convert only AAF audio with the supplied independent approvals.
pub fn convert_aaf(
    info: &Path,
    media: &Path,
    destination: &Path,
    options: AafOptions,
) -> Result<PathBuf> {
    if !info
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("aaf"))
    {
        return Err("expected an AAF file".into());
    }
    convert_audio(info, media, destination, false, false, options)
}

fn convert_audio(
    info: &Path,
    media: &Path,
    destination: &Path,
    takes: bool,
    strict: bool,
    options: AafOptions,
) -> Result<PathBuf> {
    reject_omf(info)?;
    // A companion beside the PTX stays authoritative. It carries host-reported
    // state and identities that the document reader does not decode.
    let native = ptx::is_document(info)
        && !strict
        && !takes
        && !info.with_extension("ptbridge").try_exists()?;
    let bridge = !native
        && info.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("ptbridge") || ext.eq_ignore_ascii_case("ptx")
        });
    if strict && !bridge {
        return Err("verified transfer requires an audio-bound PTSL companion".into());
    }
    if takes && !bridge {
        return Err("alternate playlists require a PTSL snapshot".into());
    }
    if destination.try_exists()? {
        return Err("choose a new destination folder".into());
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::tempdir_in(parent)?;
    let root = &stage.path().join("Project");
    fs::create_dir(root)?;
    fs::create_dir(root.join("Audio"))?;
    let (session, source) = if native {
        (ptx::import(info, media, root)?, "Source.ptx")
    } else if bridge {
        (
            bridge::import(info, media, root, takes, strict)?,
            "Source.ptbridge",
        )
    } else if is_aiff(info) {
        (aiff::import(info, root)?, "Source.aiff")
    } else if is_midi(info) {
        (smf::convert(info, root)?, "Source.mid")
    } else if info
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("aaf"))
    {
        (aaf::import(info, media, root, options)?, "Source.aaf")
    } else {
        (import_text(info, media, root)?, "Source.txt")
    };
    session.save_new(&root.join("Session.brotools"))?;
    debug_assert!(root.join(source).is_file());
    // One rename publishes everything or nothing. It cannot replace a folder
    // that holds files.
    fs::rename(root, destination)?;
    Ok(destination.join("Session.brotools"))
}

fn import_text(info: &Path, media: &Path, destination: &Path) -> Result<Session> {
    if info
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("ptx") || v.eq_ignore_ascii_case("ptf"))
    {
        return Err(
            "choose an AAF audio composition or Session Info as Text export with track EDLs".into(),
        );
    }
    let original = fs::read(info)?;
    let (text, encoding) = session_text(&original)?;
    let mut report = parse(&text, encoding)?;
    let mut lookup = BTreeMap::<String, Vec<PathBuf>>::new();
    let listing = fs::read_dir(media).map_err(|e| source_error(media, e))?;
    for entry in listing {
        let entry = entry.map_err(|e| source_error(media, e))?;
        let path = entry.path();
        if !entry
            .file_type()
            .map_err(|e| source_error(media, e))?
            .is_file()
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
        {
            continue;
        }
        for key in [path.file_name(), path.file_stem()].into_iter().flatten() {
            if let Some(k) = key.to_str() {
                lookup
                    .entry(k.to_lowercase())
                    .or_default()
                    .push(path.clone());
            }
        }
    }
    let mut session = Session {
        grouping: Default::default(),
        timecode: report.time_base.clock(),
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
        locations: report.markers.clone(),
        minimum_frames: None,
        sample_rate: report.sample_rate,
        tracks: vec![],
    };
    let mut sources = BTreeMap::<PathBuf, PathBuf>::new();

    let resolve = |original: &str| {
        let key = original
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_lowercase();
        match lookup.get(&key).map(Vec::as_slice) {
            Some([source]) => Some(source),
            _ => None,
        }
    };
    // An unused take in another folder can have the exact same filename.
    // Only block a collision if the timeline actually uses that recording.
    let mut origins = BTreeMap::<_, BTreeSet<_>>::new();
    for original in &report.listed_sources {
        if let Some(source) = resolve(original) {
            origins.entry(source).or_default().insert(original);
        }
    }
    for playlist in &report.tracks {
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
            name: playlist.name.clone(),
            mute: playlist.muted,
            gain: 1.,
            balance: 0.,
            pan: None,
            clips: vec![],
        };
        for event in &playlist.events {
            let Some(source) = resolve(&event.source.file) else {
                return Err(Trouble::Audio(format!(
                    "line {}: missing or ambiguous WAV for {}",
                    event.line, event.source.file
                ))
                .into());
            };
            let references = origins.entry(source).or_default();
            references.insert(&event.source.file);
            if references.len() > 1 {
                return Err(
                    format!("line {}: conflicting original WAV references", event.line).into(),
                );
            }
            let (spec, length) =
                brotools_engine::inspect_wav(source).map_err(|e| source_error(source, e))?;
            if spec.sample_rate != session.sample_rate {
                return Err(Trouble::Audio(format!(
                    "line {}: sample rate mismatch for {}",
                    event.line, event.clip
                ))
                .into());
            }
            let offset = match event.source.offset {
                Some(offset)
                    if offset
                        .checked_add(event.frames)
                        .is_some_and(|end| end <= length) =>
                {
                    offset
                }
                Some(_) => {
                    return Err(Trouble::Audio(format!(
                        "line {}: source trim exceeds the recording for {}",
                        event.line, event.clip
                    ))
                    .into());
                }
                None if length == event.frames => 0,
                None => {
                    return Err(Trouble::Audio(format!(
                        "line {}: {} has {} samples, but the event uses {}. Supply SOURCE OFFSET (SAMPLES) or a matching whole-file print",
                        event.line, event.source.file, length, event.frames
                    )).into());
                }
            };
            let channel = event.source.channel(spec.channels, event.line)?;
            let next = sources.len() + 1;
            let target = sources
                .entry(source.clone())
                .or_insert_with(|| PathBuf::from(format!("Audio/{next:06}.wav")));
            report
                .media
                .insert(event.source.file.clone(), target.clone());
            track.clips.push(brotools_engine::Clip {
                media: target.clone(),
                sha256: None,
                right: None,
                start: event.start,
                frames: event.frames,
                offset,
                muted: event.muted,
                gain: event.gain,
                fades: None,
                props: Box::new(brotools_engine::ClipProps {
                    name: Some(event.clip.clone()),
                    channel,
                    ..Default::default()
                }),
            });
        }
        session.tracks.push(track);
    }

    for (source, target) in sources {
        let mut out = fs::File::create_new(destination.join(target))?;
        copy_recording(&source, &mut out)?;
        out.sync_all()?;
    }
    session.bind_media(&destination.join("Session.brotools"))?;
    fs::File::create_new(destination.join("Source.txt"))?.write_all(&original)?;
    serde_json::to_writer_pretty(
        fs::File::create_new(destination.join("Import.json"))?,
        &report,
    )?;
    Ok(session)
}
