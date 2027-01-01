//! Read-only interchange from the optional reference-host PTSL capture tool.
use super::Trouble;
use brotools_engine::{Clip, Result, Session, Track, file_sha256, inspect_wav};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: u64 = 128 * 1024 * 1024;

fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing bridge field {k}").into())
}
fn rows<'a>(v: &'a Value, k: &str) -> Result<&'a [Value]> {
    v[k].as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("missing bridge array {k}").into())
}
fn index<'a>(values: &'a [Value], key: &str) -> Result<BTreeMap<&'a str, &'a Value>> {
    let mut map = BTreeMap::new();
    for value in values {
        let id = text(value, key)?;
        if map.insert(id, value).is_some() {
            return Err(format!("duplicate {key} {id}").into());
        }
    }
    Ok(map)
}
fn kind(v: &Value, number: u64, names: &[&str]) -> bool {
    v.as_u64() == Some(number) || v.as_str().is_some_and(|s| names.contains(&s))
}
fn sample(v: &Value, timeline: bool) -> Result<u64> {
    let (key, unit) = if timeline {
        ("location", "TLType_Samples")
    } else {
        ("position", "BTType_Samples")
    };
    if !kind(&v["time_type"], 1, &[unit]) {
        return Err(format!("expected {unit} in transfer").into());
    }
    v[key]
        .as_u64()
        .or_else(|| v[key].as_str()?.parse().ok())
        .ok_or_else(|| format!("expected nonnegative sample {key}").into())
}

fn span(item: &Value, clip: &Value) -> Result<(u64, u64, u64)> {
    let start = sample(&item["start_time"], true)?;
    let end = sample(&item["end_time"], true)?;
    let frames = end
        .checked_sub(start)
        .filter(|n| *n > 0)
        .ok_or("invalid playlist interval")?;
    for (key, expected) in [("play_time", start), ("stop_time", end)] {
        if !item[key].is_null() && sample(&item[key], true)? != expected {
            return Err("nontrivial playlist playback boundaries require an audio print".into());
        }
    }
    let mut offset = None;
    for (a, b) in [
        ("src_start_point", "src_end_point"),
        ("start_point", "end_point"),
    ] {
        if clip[a].is_null() && clip[b].is_null() {
            continue;
        }
        let first = sample(&clip[a], false)?;
        if sample(&clip[b], false)?.checked_sub(first) != Some(frames)
            || offset.replace(first).is_some_and(|prior| prior != first)
        {
            return Err(
                "source duration or offset is ambiguous. Use AAF or an audio print.".into(),
            );
        }
    }
    Ok((start, offset.ok_or("no source interval")?, frames))
}

type Recordings = BTreeMap<String, Vec<PathBuf>>;
#[derive(Default)]
struct Local {
    files: Recordings,
    folders: BTreeMap<String, PathBuf>,
    opened: BTreeMap<String, Recordings>,
}

fn local_files(folder: &Path) -> Result<Local> {
    let mut local = Local::default();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("bwf"))
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
        {
            local
                .files
                .entry(name.to_lowercase())
                .or_default()
                .push(path);
        } else if entry.file_type()?.is_dir()
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
        {
            // A snapshot never supplies a path to open. Only names enumerated
            // directly in the chosen directory can select a child.
            local.folders.insert(name.to_owned(), path);
        }
    }
    Ok(local)
}

impl Local {
    fn recordings(&mut self, folder: Option<&str>) -> Result<&Recordings> {
        let Some(name) = folder else {
            return Ok(&self.files);
        };
        let path = self
            .folders
            .get(name)
            .ok_or("missing recording subfolder")?;
        if let std::collections::btree_map::Entry::Vacant(entry) =
            self.opened.entry(name.to_owned())
        {
            let parent = path
                .parent()
                .ok_or("missing recording folder")?
                .canonicalize()?;
            if !path.symlink_metadata()?.is_dir()
                || path.canonicalize()?.parent() != Some(parent.as_path())
            {
                return Err("recording subfolder must be inside the chosen folder".into());
            }
            entry.insert(local_files(path)?.files);
        }
        Ok(&self.opened[name])
    }
}

fn read_snapshot(input: &Path) -> Result<(Value, Vec<u8>)> {
    let paired = input
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ptx"));
    let snapshot = if paired {
        input.with_extension("ptbridge")
    } else {
        input.to_owned()
    };
    let mut bytes = Vec::new();
    File::open(&snapshot).map_err(|e|format!("{}: {e}. Use tools/capture_session.py on the reference host to create a companion snapshot.",snapshot.display()))?.take(LIMIT+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err("PTSL snapshot exceeds 128 MiB".into());
    }
    let data: Value = serde_json::from_slice(&bytes)?;
    if text(&data, "schema")? != "brotools.ptsl/1" {
        return Err("unsupported PTSL snapshot schema".into());
    }
    let hash = text(&data, "source_sha256")?;
    if hash.len() != 64
        || !hash.bytes().all(|x| x.is_ascii_hexdigit())
        || (paired && file_sha256(input)? != hash)
    {
        return Err(
            "PTX and PTSL snapshot identities disagree. Capture the saved session again.".into(),
        );
    }
    Ok((data, bytes))
}

struct Sources<'a> {
    local: Local,
    subfolders: Option<&'a serde_json::Map<String, Value>>,
    origins: BTreeMap<(Option<&'a str>, String), &'a str>,
    mapped: BTreeMap<PathBuf, PathBuf>,
    files: BTreeMap<&'a str, &'a Value>,
    clips: BTreeMap<&'a str, &'a Value>,
    root: &'a Path,
    rate: u32,
    hashes: Option<&'a serde_json::Map<String, Value>>,
    verified: BTreeMap<PathBuf, String>,
}

struct SourceEvent<'a> {
    clip: Clip,
    clip_id: &'a str,
    file_id: &'a str,
    leaf: &'a str,
}

impl<'a> Sources<'a> {
    fn resolve(
        &mut self,
        name: &str,
        item: &Value,
        channel: &'a Value,
        channels: u16,
    ) -> Result<SourceEvent<'a>> {
        if !channel["fade_info"].is_null() || channel["is_null"].as_bool() == Some(true) {
            return Err(format!("fade or null channel on {name}").into());
        }
        let cid = text(channel, "clip_id")?;
        let clip = self
            .clips
            .get(cid)
            .ok_or_else(|| format!("missing clip {cid}"))?;
        if !kind(&clip["clip_type"], 1, &["ClipType_Audio"])
            || ["transpose_semitones", "transpose_cents"]
                .iter()
                .any(|k| !clip[k].is_null() && clip[k].as_i64() != Some(0))
        {
            return Err(format!("grouped or transposed clip {cid} requires an audio print").into());
        }
        let (start, offset, frames) = span(item, clip)?;
        let fid = text(clip, "file_id")?;
        let file = self
            .files
            .get(fid)
            .ok_or_else(|| format!("missing file {fid}"))?;
        let origin = text(file, "path")?;
        let leaf = origin.rsplit(['/', '\\']).next().unwrap_or_default();
        let folder = self
            .subfolders
            .and_then(|m| m.get(fid))
            .and_then(Value::as_str);
        // Check selected IDs only, so an unavailable alternate can still
        // offer the user a separate main-only open.
        let expected = self.hashes.and_then(|m| m.get(fid)).and_then(Value::as_str);
        if (folder.is_some() || self.hashes.is_some()) && expected.is_none() {
            return Err(format!("missing source hash for {leaf}").into());
        }
        if self
            .origins
            .insert((folder, leaf.to_lowercase()), origin)
            .is_some_and(|old| old != origin)
        {
            return Err(format!("ambiguous original paths for {leaf}").into());
        }
        let local = self
            .local
            .recordings(folder)
            .map_err(|e| Trouble::Audio(format!("{leaf}: {e}")))?;
        let Some([src]) = local.get(&leaf.to_lowercase()).map(Vec::as_slice) else {
            return Err(Trouble::Audio(format!("missing or ambiguous source {leaf}")).into());
        };
        let next = self.mapped.len() + 1;
        let media = self
            .mapped
            .entry(src.clone())
            .or_insert_with(|| PathBuf::from(format!("Audio/{next:06}.wav")));
        let target = self.root.join(&*media);
        if !target.exists() {
            // Problems with the recording surface here, so a later failure on
            // the staged copy is a storage failure.
            let unusable =
                |e: Box<dyn std::error::Error>| Trouble::Audio(format!("{}: {e}", src.display()));
            inspect_wav(src).map_err(unusable)?;
            let mut out = File::create_new(&target)?;
            super::copy_recording(src, &mut out)?;
            out.sync_all()?;
        }
        if let Some(expected) = expected {
            let actual = match self.verified.entry(media.clone()) {
                std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
                std::collections::btree_map::Entry::Vacant(empty) => {
                    // The staged copy failed, not the recording.
                    empty.insert(
                        file_sha256(&target).map_err(|e| std::io::Error::other(e.to_string()))?,
                    )
                }
            };
            if expected != actual {
                return Err(
                    Trouble::Audio(format!("captured media identity mismatch for {leaf}")).into(),
                );
            }
        }
        let (spec, len) = inspect_wav(&target)?;
        if spec.channels != channels
            || spec.sample_rate != self.rate
            || offset.checked_add(frames).is_none_or(|n| n > len)
        {
            return Err(
                Trouble::Audio(format!("source format or bounds disagree for {leaf}")).into(),
            );
        }
        let muted = item["clip_instance_attributes"]["is_muted"]
            .as_bool()
            .unwrap_or(false);

        Ok(SourceEvent {
            clip_id: cid,
            file_id: fid,
            leaf,
            clip: Clip {
                muted,
                media: media.clone(),
                start,
                offset,
                frames,
                gain: 1.,
                fades: None,
                right: None,
                sha256: self.verified.get(media).cloned(),
                props: Default::default(),
            },
        })
    }
}

fn split_side(leaf: &str) -> Result<(String, usize)> {
    let stem = leaf
        .rsplit_once('.')
        .ok_or("missing extension on split WAV")?
        .0;
    let (base, side) = stem
        .rsplit_once('.')
        .filter(|(base, _)| !base.is_empty())
        .ok_or("split stereo requires a matching .L.wav and .R.wav pair")?;
    let index = match side.to_ascii_lowercase().as_str() {
        "l" => 0,
        "r" => 1,
        _ => return Err(format!("unknown channel designation on {leaf}").into()),
    };
    Ok((base.to_lowercase(), index))
}

fn audio_track(name: String, mute: bool, balance: f32) -> Track {
    Track {
        props: Default::default(),
        frozen: None,
        take: None,
        name,
        clips: vec![],
        gain: 1.,
        balance,
        pan: None,
        mute,
        midi: None,
        routing: Default::default(),
        gain_points: Default::default(),
        mute_points: Default::default(),
        input: None,
        origin: None,
        pan_points: Default::default(),
        inserts: vec![],
    }
}

pub(super) fn import(
    input: &Path,
    folder: &Path,
    root: &Path,
    takes: bool,
    strict: bool,
) -> Result<Session> {
    let (data, bytes) = read_snapshot(input)?;
    let rate = u32::try_from(
        data["sample_rate"]
            .as_u64()
            .ok_or("missing session sample rate")?,
    )?;
    let files = index(rows(&data, "files")?, "file_id")?;
    let clips = index(rows(&data, "clips")?, "clip_id")?;
    let hashes = data
        .get("source_media_sha256")
        .map(|map| map.as_object().ok_or("invalid capture media hash map"))
        .transpose()?;
    if strict && hashes.is_none() {
        return Err("verified transfer needs a reference capture with --audio-folder".into());
    }
    if let Some(identities) = hashes {
        for (id, hash) in identities {
            if !files.contains_key(id.as_str())
                || !hash.as_str().is_some_and(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
            {
                return Err(format!("malformed original media identity for {id}").into());
            }
        }
    }
    let subfolders = data
        .get("source_media_subfolders")
        .map(|map| map.as_object().ok_or("invalid recording subfolder map"))
        .transpose()?;
    if let Some(folders) = subfolders {
        for (id, name) in folders {
            let parent = files
                .get(id.as_str())
                .and_then(|f| f["path"].as_str())
                .and_then(|origin| origin.rsplit(['/', '\\']).nth(1));
            if !name
                .as_str()
                .is_some_and(|s| !s.is_empty() && Some(s) == parent)
            {
                return Err(format!("invalid recording subfolder for {id}").into());
            }
        }
    }
    let local =
        local_files(folder).map_err(|e| Trouble::Audio(format!("{}: {e}", folder.display())))?;
    let mut sources = Sources {
        local,
        subfolders,
        origins: Default::default(),
        mapped: Default::default(),
        hashes,
        verified: Default::default(),
        files,
        clips,
        root,
        rate,
    };
    let mut doc = Session {
        grouping: Default::default(),
        timecode: Default::default(),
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
        sample_rate: rate,
        locations: vec![],
        minimum_frames: None,
        tracks: vec![],
    };
    let mut playlist_ids = BTreeSet::new();
    let mut lanes = Vec::new();
    let mut ids = BTreeSet::new();
    let mut warnings = rows(&data, "warnings")?.to_vec();
    if let Some(text) = data["session_text"].as_str() {
        let (markers, notes) = super::locations::parse(text);
        doc.locations = markers;
        warnings.extend(notes.into_iter().map(Value::String));
    }
    if hashes.is_none() {
        warnings.push(json!("Source snapshot has no media hashes. Verify the selected WAV files against the reference session."));
    }
    let mut events = Vec::new();
    for t in rows(&data, "tracks")? {
        let id = text(t, "id")?;
        let name = text(t, "name")?;
        if !ids.insert(id) {
            return Err(format!("duplicate track ID {id}").into());
        }
        if !kind(&t["type"], 2, &["AudioTrack", "TT_Audio", "TType_Audio"]) {
            warnings.push(json!({"omitted_track":name,"type":t["type"],"id":id}));
            continue;
        }
        let channels = if kind(&t["format"], 1, &["TF_Mono", "TFormat_Mono"]) {
            1
        } else if kind(&t["format"], 2, &["TF_Stereo", "TFormat_Stereo"]) {
            2
        } else {
            return Err(format!("unsupported track format on {name}").into());
        };
        let attributes = &t["track_attributes"];
        let inactive = &attributes["is_inactive"];
        let mute = attributes["is_muted"].as_bool().unwrap_or(false)
            || kind(inactive, 2, &["SetExplicitly", "TAState_SetExplicitly"])
            || kind(inactive, 3, &["SetImplicitly", "TAState_SetImplicitly"])
            || kind(
                inactive,
                4,
                &[
                    "SetExplicitlyAndImplicitly",
                    "TAState_SetExplicitlyAndImplicitly",
                ],
            );
        let playlists = rows(&data["playlists"], id)?;
        let mut main = playlists
            .iter()
            .filter(|p| kind(&p["playlist_type"], 1, &["PType_Main"]));
        let primary = main
            .next()
            .ok_or_else(|| format!("no main playlist for {name}"))?;
        if main.next().is_some() {
            return Err(format!("ambiguous main playlist for {name}").into());
        }
        if !takes && playlists.len() > 1 {
            warnings
                .push(json!({"track":name,"alternate_playlists_preserved_only":playlists.len()-1}));
        }
        let mut selected = vec![primary];
        if takes {
            for playlist in playlists {
                if kind(&playlist["playlist_type"], 2, &["PType_Alternate"]) {
                    selected.push(playlist);
                } else if !kind(&playlist["playlist_type"], 1, &["PType_Main"]) {
                    return Err(format!("unknown playlist type on {name}").into());
                }
            }
        }
        let group = u32::try_from(doc.tracks.len() + 1)?;
        let linked = selected.len() > 1;
        let mut batches = Vec::new();
        let mut any_split = false;
        for playlist in selected {
            let pid = text(playlist, "playlist_id")?;
            let items = rows(&data["elements"], pid)?;
            let split = channels == 2
                && items.iter().any(|item| {
                    item["channel_clips"]
                        .as_array()
                        .is_some_and(|c| c.len() == 2)
                });
            any_split |= split;
            batches.push((playlist, items, split));
        }
        for (take, (playlist, items, has_pair)) in batches.into_iter().enumerate() {
            let pid = text(playlist, "playlist_id")?;
            if !playlist_ids.insert(pid) {
                return Err(format!("repeated playlist ID {pid}").into());
            }
            let title = playlist["playlist_name"]
                .as_str()
                .unwrap_or_default()
                .trim();
            let label = match (take, title) {
                (0, _) => name.to_owned(),
                (_, "") => format!("{name} · Take {take}"),
                _ => format!("{name} · Take {take} · {title}"),
            };
            let split = has_pair || (items.is_empty() && any_split);
            let muted = mute || take != 0;
            let first = doc.tracks.len();
            if split {
                doc.tracks
                    .push(audio_track(format!("{label} · L"), muted, -1.));
                doc.tracks
                    .push(audio_track(format!("{label} · R"), muted, 1.));
            } else {
                doc.tracks.push(audio_track(label, muted, 0.));
            }
            if linked || split {
                for (channel, track) in doc.tracks[first..].iter_mut().enumerate() {
                    track.take = Some(brotools_engine::Take {
                        group,
                        lane: take.try_into()?,
                        side: if split { (channel + 1) as u8 } else { 0 },
                    });
                }
            }
            lanes.push(json!({"track_id":id,"playlist_id":pid,"playlist_name":title,"alternate":take!=0,"muted":muted,"first_track_index":first,"track_count":doc.tracks.len()-first,"split_stereo":split}));
            // An unusable alternate must not cost the user the main playlist.
            let unfit = |why: String| -> Box<dyn std::error::Error> {
                if take != 0 {
                    Trouble::Takes(why).into()
                } else {
                    why.into()
                }
            };
            for item in items {
                let channels_in_event =
                    rows(item, "channel_clips").map_err(|e| unfit(e.to_string()))?;
                if channels_in_event.len() != if split { 2 } else { 1 } {
                    return Err(unfit(format!(
                        "inconsistent channel layout on {name} playlist {pid}"
                    )));
                }
                let mut pair = None;
                for channel in channels_in_event {
                    let source = sources
                        .resolve(name, item, channel, if split { 1 } else { channels })
                        .map_err(|e| -> Box<dyn std::error::Error> {
                            // Storage failures are not the session's fault.
                            let staged = matches!(
                                e.downcast_ref::<hound::Error>(),
                                Some(hound::Error::IoError(_))
                            );
                            if staged || e.is::<std::io::Error>() {
                                return e;
                            }
                            let why = format!("{name} playlist {pid}: {e}");
                            if take == 0 && e.is::<Trouble>() {
                                Trouble::Audio(why).into()
                            } else {
                                unfit(why)
                            }
                        })?;
                    let side = if split {
                        let (stem, side) =
                            split_side(source.leaf).map_err(|e| unfit(e.to_string()))?;
                        if let Some((other, prior)) = pair.replace((stem.clone(), side))
                            && (other != stem || prior == side)
                        {
                            return Err(unfit(format!(
                                "unpaired split stereo on {name} playlist {pid}"
                            )));
                        }
                        side
                    } else {
                        0
                    };
                    let index = first + side;
                    let clip = source.clip;
                    events.push(json!({"track_id":id,"playlist_id":pid,"clip_id":source.clip_id,"file_id":source.file_id,"media":clip.media,"muted":clip.muted,"start":clip.start,"offset":clip.offset,"frames":clip.frames,"track_index":index}));
                    doc.tracks[index].clips.push(clip);
                }
            }
        }
    }
    if events.is_empty() {
        return Err("no supported PTSL audio events".into());
    }
    doc.bind_media(&root.join("Session.brotools"))?;
    File::create_new(root.join("Source.ptbridge"))?.write_all(&bytes)?;
    let report = json!({"required_original_hashes":strict,"checked_capture_media":sources.verified,"playlists":lanes,"include_takes":takes,"source_sha256":data["source_sha256"],"events":events,"warnings":warnings,"sample_markers":doc.locations,
        "limitations":"Experimental playlist assembly. Selected alternates are muted independent tracks. Confirm split mono L/R assignments by filename. WAV names must be unique within each folder. Subfolders require captured media hashes. Verify against prints. Session text, plug-in metadata, unselected playlists, memory locations, folders and non-audio tracks remain in Source.ptbridge. No original effects, mix automation, pan, routing or clip gain inferred. Clip mute transfers independently of gain. Signed pre-roll, unequal playback boundaries, fades, grouped clips, mixed channel layouts and rate conversion require an alternate export."});
    serde_json::to_writer_pretty(File::create_new(root.join("Import.json"))?, &report)?;
    Ok(doc)
}

/// True when the snapshot records a content hash for its recordings.
pub(super) fn is_hashed(path: &Path) -> Result<bool> {
    Ok(read_snapshot(path)?
        .0
        .get("source_media_sha256")
        .and_then(Value::as_object)
        .is_some_and(|m| !m.is_empty()))
}
