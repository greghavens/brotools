//! A Bro Tools session as a new Pro Tools session. The writer needs a document to put
//! its edits into. That is a generated one with a mono and a stereo audio track and
//! nothing else of note, whose tracks go again.
use super::{
    newcomers,
    original::{Original, publish},
    recordings, tree,
};
use brotools_engine::{
    Clip, Kind, MediaPool, Pan, Result, Session, file_sha256, inspect_wav, publish_folder,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Made by the generator of the tests, never by another program. Each has recordings of
/// some depths to go by: the first bit stands for 16 bits, the next for 24, the last for
/// 32 bit float.
pub(super) const SKELETONS: [&[u8]; 7] = [
    include_bytes!("skeleton-1.dat"),
    include_bytes!("skeleton-2.dat"),
    include_bytes!("skeleton-3.dat"),
    include_bytes!("skeleton-4.dat"),
    include_bytes!("skeleton-5.dat"),
    include_bytes!("skeleton-6.dat"),
    include_bytes!("skeleton-7.dat"),
];
pub(super) const DEPTHS: [u16; 3] = [16, 24, 32];
pub(super) const BLANK: u32 = 480;
const RATE: u32 = 48_000;
/// The recordings that a skeleton lists, with their channels and depths. They are as long
/// as it says, and silent.
pub(super) fn blanks(depths: usize) -> Vec<(String, u16, u16)> {
    let own = DEPTHS.into_iter().enumerate();
    let own = own.filter(|(n, _)| depths & (1 << n) != 0);
    own.flat_map(|(_, bits)| {
        [("mono", 1), ("stereo", 2)]
            .map(|(width, channels)| (format!("Blank {width} {bits}.wav"), channels, bits))
    })
    .collect()
}

/// A finished session in a hidden folder, until it is known whether it is wanted.
pub struct Export {
    stage: tempfile::TempDir,
    to: PathBuf,
    /// What it does not have: the name of each track, and what of it. What concerns
    /// the whole session stands first, under "Session".
    pub missing: Vec<(String, Vec<String>)>,
}
/// What is lost, in words for somebody who never saw the file format.
fn plainly(what: &str) -> String {
    let whole = match what {
        "aux input" => "the whole track, as it is an Aux Input",
        "instrument track" => "the whole track, as it is an Instrument track",
        "VCA master" => "the whole track, as it is a VCA Master",
        "folder track" => "the whole track, as it is a folder",
        "new track" => "the whole track",
        "active or inactive" => "whether it is active",
        "shown or hidden" => "whether it is shown",
        "Automation Safe" => "Automation Safe",
        "performance to restore" => "how its notes were played before they were changed",
        _ => return format!("its {what}"),
    };
    whole.into()
}
/// Puts what belongs to one track together, in the order of the tracks.
fn by_track(lines: Vec<String>, names: &[String]) -> Vec<(String, Vec<String>)> {
    const ADDED: &str = " is not added, because ";
    let mut session = Vec::new();
    let mut tracks = vec![(Vec::new(), None::<String>); names.len()];
    for line in lines {
        // A name may begin with another one.
        let owner = names.iter().enumerate().filter_map(|(n, name)| {
            let rest = line.strip_prefix(name.as_str())?;
            let named = rest.starts_with(": ") || rest.starts_with(ADDED);
            named.then_some((n, rest, name.len()))
        });
        let Some((n, rest, _)) = owner.max_by_key(|o| o.2) else {
            session.push(line);
            continue;
        };
        if let Some(why) = rest.strip_prefix(ADDED) {
            tracks[n].1 = Some(format!("the whole track, because {why}"));
            continue;
        }
        let what = plainly(&rest[2..]);
        if what.starts_with("the whole track") {
            tracks[n].1.get_or_insert(what);
        } else if !tracks[n].0.contains(&what) {
            tracks[n].0.push(what);
        }
    }
    let session = Some(("Session".to_owned(), session));
    // Nothing else counts on a track that is not there at all.
    let tracks = tracks.into_iter().map(|(own, whole)| match whole {
        Some(whole) => vec![whole],
        None => own,
    });
    let all = session.into_iter().chain(names.iter().cloned().zip(tracks));
    all.filter(|(_, what)| !what.is_empty()).collect()
}
impl Export {
    /// Gives it its name. What is there stays. Returns the session file.
    pub fn finish(self) -> Result<PathBuf> {
        let name = self.to.file_name().ok_or("choose a name")?;
        let file = Path::new(name).with_added_extension("ptx");
        // In one step, and never in place of anything.
        publish_folder(&self.stage.path().join("Session"), &self.to)
            .map_err(|e| format!("{}: {e}", self.to.display()))?;
        Ok(self.to.join(file))
    }
}
fn taken(to: &Path) -> Box<dyn std::error::Error> {
    format!("{} exists already, choose a new name", to.display()).into()
}

/// The skeleton at another sample rate.
fn skeleton(depths: usize, rate: u32) -> Result<Vec<u8>> {
    let own = SKELETONS[depths - 1];
    if rate == RATE {
        return Ok(own.to_vec());
    }
    let mut tree = tree::Document::read(own)?;
    let format = tree.table(0x1028)?.flat()?;
    format[2..6].copy_from_slice(&rate.to_le_bytes());
    for record in tree.table(0x1004)?.nodes().filter(|n| n.kind == 0x1003) {
        record.child(0x1001)?.flat()?[..4].copy_from_slice(&rate.to_le_bytes());
    }
    tree.write()
}
/// A silent recording.
fn silence(channels: u16, bits: u16, rate: u32) -> Vec<u8> {
    let frame = channels * bits / 8;
    let size = BLANK * u32::from(frame);
    let mut out = b"RIFF".to_vec();
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0");
    out.extend((if bits == 32 { 3u16 } else { 1 }).to_le_bytes());
    out.extend(channels.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * u32::from(frame)).to_le_bytes());
    out.extend(frame.to_le_bytes());
    out.extend(bits.to_le_bytes());
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.resize(44 + size as usize, 0);
    out
}

/// Takes the clips out whose recordings cannot come along, and names each of those.
fn part_with(
    session: &mut Session,
    missing: &mut Vec<String>,
    mut why: impl FnMut(&Path, Option<&str>) -> Result<Option<String>>,
) -> Result<()> {
    let mut known = BTreeMap::<PathBuf, Option<String>>::new();
    let mut named = BTreeSet::new();
    for track in &mut session.tracks {
        for (media, sha256) in track.clips.iter().flat_map(Clip::files) {
            if !known.contains_key(media) {
                known.insert(media.to_owned(), why(media, sha256)?);
            }
            if let Some(Some(why)) = known.get(media) {
                named.insert(format!(
                    "{}: clips of {}, {why}",
                    track.name,
                    media.display()
                ));
            }
        }
        let fine = |c: &Clip| c.files().all(|(m, _)| matches!(known.get(m), Some(None)));
        track.clips.retain(fine);
    }
    missing.extend(named);
    Ok(())
}
/// Collects every recording of the session next to the new file, under names of their
/// own. They are what the session plays, or this fails.
fn collect(
    session: &mut Session,
    (project, pool): (&Path, &MediaPool),
    (stage, audio): (&Path, &Path),
) -> Result<()> {
    if session.tracks.iter().all(|t| t.clips.is_empty()) {
        return Ok(());
    }
    let folder = stage.join("Collected");
    // Only the recordings matter here.
    let mut plain = session.clone();
    for t in &mut plain.tracks {
        let clips = std::mem::take(&mut t.clips);
        *t = super::track(t.name.clone(), 0., clips);
    }
    plain.loose.clear();
    let made = plain.collect_with_pool(project, &folder, None, Some(pool))?;
    let made = Session::load(&made)?;
    let home = project.parent().unwrap_or(Path::new(""));
    let mut names = blanks(7).into_iter().map(|b| b.0.to_lowercase());
    let mut names = names.by_ref().collect::<BTreeSet<_>>();
    let mut done = BTreeMap::<PathBuf, PathBuf>::new();
    // Equal files are collected once, but each one is a recording of its own.
    let mut staged = BTreeMap::<PathBuf, PathBuf>::new();
    let copies = made
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .flat_map(Clip::files);
    let clips = session.tracks.iter_mut().flat_map(|t| &mut t.clips);
    for ((media, sha256), (copy, hash)) in clips.flat_map(|c| c.files_mut()).zip(copies) {
        *sha256 = hash.map(Into::into);
        let named = home.join(&*media);
        let from = named.canonicalize()?;
        if let Some(to) = done.get(&from) {
            media.clone_from(to);
            continue;
        }
        // The name is the one it goes by here, wherever a link leads.
        let stem = named.file_stem().unwrap_or_default().to_string_lossy();
        let ending = named.extension().unwrap_or_default().to_string_lossy();
        let mut all = (1..).map(|n| match n {
            1 => format!("{stem}.{ending}"),
            n => format!("{stem}-{n:02}.{ending}"),
        });
        let name = all.find(|n| names.insert(n.to_lowercase()));
        let name = name.ok_or("no free file name")?;
        match staged.get(copy) {
            Some(first) => {
                fs::copy(first, audio.join(&name))?;
            }
            None => fs::rename(folder.join(copy), audio.join(&name))?,
        }
        staged.insert(copy.to_owned(), audio.join(&name));
        // The document holds the date of the recording.
        let changed = fs::metadata(&from)?.modified()?;
        fs::File::options()
            .write(true)
            .open(audio.join(&name))?
            .set_modified(changed)?;
        let to = Path::new("Audio Files").join(name);
        done.insert(from, to.clone());
        *media = to;
    }
    Ok(())
}

/// Write the session into a hidden folder next to `to`, which must not exist. All that a
/// Pro Tools session of ours cannot hold is named.
pub fn export(
    session: &Session,
    (project, pool): (&Path, &MediaPool),
    to: &Path,
) -> Result<Export> {
    let session = &session.without_note_clips();
    match to.symlink_metadata() {
        Ok(_) => return Err(taken(to)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let name = to.file_name().ok_or("choose a name")?;
    let parent = to.parent().filter(|p| !p.as_os_str().is_empty());
    let stage = tempfile::Builder::new()
        .prefix(".brotools-")
        .tempdir_in(parent.unwrap_or(Path::new(".")))?;
    let home = stage.path().join("Session");
    let audio = home.join("Audio Files");
    fs::create_dir_all(&audio)?;
    let rate = session.sample_rate;
    let (now, aside) = session.without_playlists()?;
    let mut now = now.into_owned();
    now.join_sides();
    let mut names = Vec::<String>::new();
    for track in now.tracks.iter().chain(&session.tracks) {
        if !names.contains(&track.name) {
            names.push(track.name.clone());
        }
    }
    let mut missing = aside
        .iter()
        .map(|[track, name]| format!("{track}: playlist {name}"))
        .collect::<Vec<_>>();
    let heard = now.chosen();
    let mut n = 0;
    now.tracks.retain_mut(|t| {
        n += 1;
        let what = match t.kind() {
            Kind::Audio => {
                // Other takes are tracks of their own there.
                t.mute |= t.take.is_some() && !heard[n - 1];
                (t.take, t.origin) = (None, None);
                (t.props.chosen, t.props.playlist) = (false, None);
                return true;
            }
            Kind::Auxiliary => "aux input",
            Kind::Instrument => "instrument track",
            Kind::Folder | Kind::RoutingFolder => "folder track",
            Kind::Vca => "VCA master",
        };
        missing.push(format!("{}: {what}", t.name));
        false
    });
    let own = project.parent().unwrap_or(Path::new(""));
    part_with(&mut now, &mut missing, |media, sha256| {
        let file = own.join(media);
        Ok(match file.try_exists()? {
            false => Some("which is missing".into()),
            true if sha256.is_some_and(|s| file_sha256(&file).map_or(true, |f| f != s)) => {
                Some("which was changed".into())
            }
            true => None,
        })
    })?;
    collect(&mut now, (project, pool), (stage.path(), &audio))?;
    part_with(&mut now, &mut missing, |media, _| {
        let why = recordings::refusal(media, &home, rate)?;
        Ok(why.map(|w| w.trim_start_matches("new recording, ").to_owned()))
    })?;
    let mut depths = 0;
    for (media, _) in now
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .flat_map(Clip::files)
    {
        let (spec, _) = inspect_wav(&home.join(media))?;
        let n = DEPTHS.iter().position(|b| *b == spec.bits_per_sample);
        depths |= 1 << n.ok_or("a recording has an unknown depth")?;
    }
    let depths = depths.max(1);
    for (name, channels, bits) in blanks(depths) {
        let silent = silence(channels, bits, rate);
        publish(&audio.join(name), |f| Ok(f.write_all(&silent)?), || Ok(()))?;
    }
    for t in &mut now.tracks {
        if let Some(bus) = t.routing.output.take() {
            missing.push(format!(
                "{}: output to {bus}. It plays into the main output",
                t.name
            ));
        }
        if t.frozen.take().is_some() {
            missing.push(format!(
                "{}: frozen audio. Its clips are there instead",
                t.name
            ));
        }
        if t.props.within.take().is_some() {
            missing.push(format!("{}: place in a folder", t.name));
        }
        if t.pan.is_none() {
            place(t, &home, now.pan_depth.decibels(), &mut missing);
        }
    }

    let path = home.join(name).with_added_extension("ptx");
    let project = path.with_extension("brotools");
    let raw = skeleton(depths, rate)?;
    let out = Original::blank(&path, raw, &project).rewrite(&now)?;
    missing.extend(out.missing);
    // Those that the document was made with go, as far as others take their places.
    let own = |t: &&brotools_engine::Track| newcomers::is_new(t);
    let all = &out.reopened.tracks;
    match all.iter().filter(own).count() {
        n if n == all.len() => {}
        0 => missing.push("No audio track goes along, so the new session has an empty one".into()),
        _ => missing.push("The new session has an empty track beside yours".into()),
    }
    publish(&path, |f| Ok(f.write_all(&out.bytes)?), || Ok(()))?;
    // Nobody gets a file that we cannot read ourselves.
    let opened = crate::open(&path, &Default::default())?;
    // Nothing goes along that the session does not use.
    let clips = opened.session.tracks.iter().flat_map(|t| &t.clips);
    let used = clips.flat_map(Clip::files).filter_map(|f| f.0.file_name());
    let used = used.map(|n| n.to_owned()).collect::<BTreeSet<_>>();
    let blank = blanks(depths);
    for file in fs::read_dir(&audio)? {
        let name = file?.file_name();
        if !used.contains(&name) && !blank.iter().any(|b| name == *b.0) {
            fs::remove_file(audio.join(name))?;
        }
    }
    Ok(Export {
        stage,
        to: to.to_owned(),
        missing: by_track(missing, &names),
    })
}
/// A track without a pan plays its recordings as they are. Here it gets one that sounds
/// the same.
fn place(t: &mut brotools_engine::Track, home: &Path, center: f32, missing: &mut Vec<String>) {
    let wide = |c: &Clip| {
        let two = || inspect_wav(&home.join(&c.media)).is_ok_and(|(s, _)| s.channels == 2);
        c.right.is_some() || c.props.channel.is_none() && two()
    };
    let stereo = t.clips.iter().any(wide);
    if std::mem::take(&mut t.balance) != 0. {
        missing.push(format!("{}: pan. It plays in the center", t.name));
    }
    t.pan = Some(Pan {
        left: if stereo { -1. } else { 0. },
        right: stereo.then_some(1.),
        center,
    });
    if !stereo {
        // The center of a pan is quieter than no pan.
        t.gain *= 10f32.powf(-center / 20.);
    }
}
