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
mod smf;
pub use smf::{export_midi, read_midi};
pub fn is_midi(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mid") || ext.eq_ignore_ascii_case("midi"))
}
use brotools_engine::{Result, Session, Track};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const LIMITS: &str = "Whole-file events or explicit source offsets in samples, static dB clip gain, clip mutes and supported sample markers. No processing, fades, automation, routing, MIDI, musical marker anchors, timecode or plug-in state applied. Full original text retained in Source.txt.";
#[derive(Serialize)]
struct Event {
    line: usize,
    offset: Option<u64>,
    muted: bool,
    gain: f32,
    clip: String,
    source: String,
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
    limitations: &'static str,
    markers: Vec<brotools_engine::Location>,
    marker_warnings: Vec<String>,
    sample_rate: u32,
    tracks: Vec<Playlist>,
    media: BTreeMap<String, PathBuf>,
}

fn label(s: &str) -> String {
    s.trim().trim_end_matches(':').to_ascii_uppercase()
}
fn parse(text: &str) -> Result<Report> {
    let mut tracks = Vec::<Playlist>::new();
    let mut rate = None;
    let mut declared = None;
    let mut columns = Vec::<String>::new();
    let mut source_map = BTreeMap::<String, String>::new();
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
            "TRACK NAME" | "SESSION NAME" | "SAMPLE RATE" | "# OF AUDIO TRACKS"
        ) {
            marker_rows = false;
        }
        if marker_rows {
            event_rows = false;
            clip_rows = false;
            continue;
        }
        let names = fields.iter().map(|v| label(v)).collect::<Vec<_>>();
        if names.iter().any(|x| x == "CLIP NAME" || x == "REGION NAME") {
            event_rows = names.iter().any(|x| x == "START TIME");
            clip_rows = !event_rows && names.iter().any(|x| x == "FILE NAME" || x == "SOURCE FILE");
            if !clip_rows && !event_rows {
                return Err(format!("line {number}: unknown clip table").into());
            }
            columns = names;
            continue;
        }
        match key.as_str() {
            "SAMPLE RATE" => {
                let (integer, decimal) = value.split_once('.').unwrap_or((value, ""));
                if decimal.chars().any(|c| c != '0') || rate.is_some() {
                    return Err("ambiguous sample rate".into());
                }
                rate = Some(integer.parse::<u32>()?);
            }
            "# OF AUDIO TRACKS" => declared = Some(value.parse::<usize>()?),
            "TRACK NAME" => {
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
            "STATE" if !event_rows => {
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
                let get = |aliases: &[&str]| {
                    columns
                        .iter()
                        .position(|v| aliases.contains(&v.as_str()))
                        .and_then(|i| fields.get(i))
                        .copied()
                };
                let name = get(&["CLIP NAME", "REGION NAME"])
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("line {number}: missing clip name"))?;
                if clip_rows {
                    let source = get(&["FILE NAME", "SOURCE FILE"])
                        .filter(|v| !v.is_empty())
                        .ok_or("missing source")?;
                    if source_map
                        .insert(name.into(), source.into())
                        .is_some_and(|s| s != source)
                    {
                        return Err(format!("line {number}: ambiguous source for {name}").into());
                    }
                    continue;
                }
                let position = |field: &str| -> Result<u64> {
                    get(&[field]).unwrap_or("").parse().map_err(|_| {
                        format!("line {number}: {field} requires integer samples").into()
                    })
                };
                let start = position("START TIME")?;
                let frames = position("DURATION")?;
                if frames == 0 || start.checked_add(frames) != Some(position("END TIME")?) {
                    return Err(format!("line {number}: inconsistent event boundaries").into());
                }
                let column = |aliases: &[&str]| -> Result<Option<&str>> {
                    let mut matches = columns
                        .iter()
                        .enumerate()
                        .filter(|(_, h)| aliases.contains(&h.as_str()));
                    let Some((index, _)) = matches.next() else {
                        return Ok(None);
                    };
                    if matches.next().is_some() {
                        return Err(format!("line {number}: ambiguous {}", aliases[0]).into());
                    }
                    Ok(Some(*fields.get(index).ok_or_else(|| {
                        format!("line {number}: missing {}", aliases[0])
                    })?))
                };
                let muted = match label(column(&["STATE", "CLIP STATE"])?.unwrap_or("")).as_str() {
                    "MUTE" | "MUTED" => true,
                    "" | "UNMUTED" | "ACTIVE" | "PLAY" => false,
                    _ => return Err(format!("line {number}: unsupported event state").into()),
                };
                let offset = column(&["SOURCE OFFSET", "SOURCE OFFSET (SAMPLES)"])?
                    .map(|v| {
                        v.parse::<u64>().map_err(|_| {
                            format!("line {number}: expected a source offset in samples")
                        })
                    })
                    .transpose()?;
                let gain = match column(&["CLIP GAIN", "CLIP GAIN (DB)", "CLIP GAIN DB"])? {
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
                if get(&["CHANNEL"]).is_some_and(|v| !matches!(v, "1" | "")) {
                    return Err(format!(
                        "line {number}: channel mapping requires an interleaved print"
                    )
                    .into());
                }
                let track = tracks.last_mut().ok_or("event before track header")?;
                track.events.push(Event {
                    line: number,
                    offset,
                    muted,
                    gain,
                    clip: name.into(),
                    source: String::new(),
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
    for event in tracks.iter_mut().flat_map(|t| &mut t.events) {
        event.source = source_map.get(&event.clip).unwrap_or(&event.clip).clone();
    }
    let (markers, marker_warnings) = locations::parse(text);
    Ok(Report {
        markers,
        marker_warnings,
        limitations: LIMITS,
        sample_rate: rate.ok_or("missing sample rate")?,
        tracks,
        media: BTreeMap::new(),
    })
}

/// Migrate into a fresh portable directory. Publish the playable session last.
pub fn migrate(info: &Path, media: &Path, destination: &Path) -> Result<PathBuf> {
    migrate_with_options(info, media, destination, false)
}

/// Expand alternate audio playlists into muted native tracks when requested.
pub fn migrate_with_options(
    info: &Path,
    media: &Path,
    destination: &Path,
    takes: bool,
) -> Result<PathBuf> {
    migrate_audio(info, media, destination, takes, false)
}

/// Import a companion with source-recorded digests required for every selected WAV.
pub fn migrate_verified(
    info: &Path,
    media: &Path,
    destination: &Path,
    takes: bool,
) -> Result<PathBuf> {
    migrate_audio(info, media, destination, takes, true)
}

fn migrate_audio(
    info: &Path,
    media: &Path,
    destination: &Path,
    takes: bool,
    strict: bool,
) -> Result<PathBuf> {
    let bridge = info
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ptbridge") || ext.eq_ignore_ascii_case("ptx"));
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
    let root = stage.path();
    fs::create_dir(root.join("Audio"))?;
    let (session, source) = if bridge {
        (
            bridge::import(info, media, root, takes, strict)?,
            "Source.ptbridge",
        )
    } else if is_aiff(info) {
        (aiff::import(info, root)?, "Source.aiff")
    } else if is_midi(info) {
        (smf::migrate(info, root)?, "Source.mid")
    } else if info
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("aaf"))
    {
        (aaf::import(info, media, root)?, "Source.aaf")
    } else {
        (import_text(info, media, root)?, "Source.txt")
    };
    session.save_new(&root.join("Session.brotools"))?;
    fs::create_dir(destination)?;
    for name in ["Audio", source, "Import.json", "Session.brotools"] {
        fs::rename(root.join(name), destination.join(name))?;
    }
    Ok(destination.join("Session.brotools"))
}

fn import_text(info: &Path, media: &Path, destination: &Path) -> Result<Session> {
    if info
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("ptx") || v.eq_ignore_ascii_case("ptf"))
    {
        return Err(
            "choose an AAF audio composition or UTF-8 Session Info as Text export with sample EDLs"
                .into(),
        );
    }
    let original = fs::read(info)?;
    let mut report = parse(std::str::from_utf8(&original)?)?;
    let mut lookup = BTreeMap::<String, Vec<PathBuf>>::new();
    for entry in fs::read_dir(media)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file()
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
        version: 1,
        locations: report.markers.clone(),
        minimum_frames: None,
        sample_rate: report.sample_rate,
        tracks: vec![],
    };
    let mut sources = BTreeMap::<PathBuf, PathBuf>::new();

    let mut origins = BTreeMap::new();
    for playlist in &report.tracks {
        let mut track = Track {
            take: None,
            routing: Default::default(),
            gain_points: Default::default(),
            midi: None,
            name: playlist.name.clone(),
            mute: playlist.muted,
            gain: 1.,
            balance: 0.,
            clips: vec![],
        };
        for event in &playlist.events {
            let key = event
                .source
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_lowercase();
            let Some([source]) = lookup.get(&key).map(Vec::as_slice) else {
                return Err(format!(
                    "line {}: missing or ambiguous WAV for {}",
                    event.line, event.source
                )
                .into());
            };
            if origins
                .insert(source, &event.source)
                .is_some_and(|older| older != &event.source)
            {
                return Err(
                    format!("line {}: conflicting original WAV references", event.line).into(),
                );
            }
            let meta = Session::stems(info, std::slice::from_ref(source))?;
            let mut clip = meta.tracks[0].clips[0].clone();
            if meta.sample_rate != session.sample_rate
                || match event.offset {
                    Some(offset) => offset
                        .checked_add(event.frames)
                        .is_none_or(|n| n > clip.frames),
                    None => clip.frames != event.frames,
                }
            {
                return Err(format!(
                    "line {}: check the rate, source offset or whole-file duration for {}.",
                    event.line, event.clip
                )
                .into());
            }
            let next = sources.len() + 1;
            let target = sources
                .entry(source.clone())
                .or_insert_with(|| PathBuf::from(format!("Audio/{next:06}.wav")));
            clip.media = target.clone();
            clip.start = event.start;
            clip.frames = event.frames;
            clip.offset = event.offset.unwrap_or(0);
            clip.muted = event.muted;
            clip.gain = event.gain;
            report.media.insert(event.source.clone(), target.clone());
            track.clips.push(clip);
        }
        session.tracks.push(track);
    }

    for (source, target) in sources {
        let mut out = fs::File::create_new(destination.join(target))?;
        std::io::copy(&mut fs::File::open(source)?, &mut out)?;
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
