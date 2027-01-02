//! A Bro Tools session as a new PTX session. The writer needs a document to put
//! its edits into. That is a generated one with a mono and a stereo audio track and
//! nothing else of note, whose tracks go again.
use super::{
    buses::{self, Lead},
    desk::CENTER,
    document::Document,
    fresh, lanes, names, newcomers, notes,
    notice::{Notice, Owner, What},
    original::{Original, publish},
    recordings,
    save::{Origin, origin},
    simple, tree,
};
use brotools_engine::{
    Clip, Kind, MediaPool, Pan, Result, Session, Track, file_sha256, midi::Score, publish_folder,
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
#[cfg(test)]
pub(super) const DEPTHS: [u16; 3] = [16, 24, 32];
#[cfg(test)]
pub(super) const BLANK: u32 = 480;
/// When they were last changed, in seconds. The document says it too.
#[cfg(test)]
pub(super) const BLANK_DATE: u64 = 1_767_225_600;
/// The recordings that a skeleton lists, with their channels and depths. They are as long
/// as it says, and silent.
#[cfg(test)]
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
fn plainly(what: &What) -> String {
    match what {
        What::Whole(what) => format!("the whole track, {what}"),
        What::Refused(why) => format!("the whole track, because {why}"),
        What::Detail(what) => match what.as_str() {
            "active or inactive" => "whether it is active".into(),
            "shown or hidden" => "whether it is shown".into(),
            "Automation Safe" => what.clone(),
            "performance to restore" => "how its notes were played before they were changed".into(),
            _ => format!("its {what}"),
        },
    }
}
/// Puts what belongs to one track together, in the order of the tracks. The places of
/// the owners are those in `names`.
fn by_track(notices: Vec<Notice>, names: Vec<String>) -> Vec<(String, Vec<String>)> {
    let mut session = Vec::new();
    let mut tracks = vec![Vec::<What>::new(); names.len()];
    for notice in notices {
        match (&notice.owner, &notice.what) {
            (Some(Owner { at: Some(at), .. }), _) => tracks[*at].push(notice.what),
            // It has no place in the file, and the reason for that names its owner.
            (Some(_), What::Whole(_)) => {}
            _ => session.push(notice.to_string()),
        }
    }
    let tracks = tracks.into_iter().map(|own| {
        // Nothing else counts on a track that is not there at all.
        let whole = own.iter().find(|w| !matches!(w, What::Detail(_)));
        if let Some(whole) = whole {
            return vec![plainly(whole)];
        }
        let mut lines = Vec::new();
        for line in own.iter().map(plainly) {
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        lines
    });
    let all = [("Session".to_owned(), session)].into_iter();
    let all = all.chain(names.into_iter().zip(tracks));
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

/// Discard the generator's models before any real clips are numbered. This
/// only edits our bundled skeleton. No user file is matched by name or length.
pub(super) fn skeleton(rate: u32) -> Result<Vec<u8>> {
    let mut tree = tree::Document::read(SKELETONS[0])?;
    let format = tree.table(0x1028)?.flat()?;
    format[2..6].copy_from_slice(&rate.to_le_bytes());
    let list = tree.table(0x1004)?;
    list.head(4)?[..4].copy_from_slice(&0u32.to_le_bytes());
    list.parts.retain(|p| !p.is(0x1003));
    // Keep just the first name row, the root Audio Files folder.
    let names = list.child(0x103a)?.flat()?;
    let root = b"Audio Files";
    if names.get(13..13 + root.len()) != Some(root) {
        return Err("missing Audio Files folder in generated session".into());
    }
    names.truncate(13 + root.len() + 4);
    names[..4].copy_from_slice(&1u32.to_le_bytes());
    tree.table(0x262a)?.refill(0, 0x2629, vec![], true)?;
    tree.write()
}
/// The document with the name of each track as the title of its strip, which otherwise
/// keeps that of the one it was copied from.
fn titled(raw: &[u8]) -> Result<Vec<u8>> {
    let doc = Document::decode(raw)?;
    let mixer = doc.mixer?.ok_or("the file has no mixer")?;
    let mut tree = tree::Document::read(raw)?;
    for (row, strip) in tree.table(0x2624)?.nodes().zip(&mixer.strips) {
        let title = row.child(0x261b)?.child(0x102d)?.child(0x2619)?;
        let size = u32::from_le_bytes(title.head(4)?[..4].try_into()?) as usize;
        let name = strip.name.as_bytes();
        let count = u32::try_from(name.len())?.to_le_bytes();
        let head = title.head(4 + size)?;
        head.splice(..4 + size, [&count, name].concat());
    }
    tree.write()
}
fn direct_mono(source: &Session, staged: &Session, home: &Path) -> bool {
    let mut labels = BTreeSet::new();
    if source.tracks.len() != staged.tracks.len()
        || source.tracks.iter().all(|t| labels.insert(&t.name))
        || !source.tracks.iter().all(|t| {
            t.kind() == Kind::Audio
                && t.routing == Default::default()
                && t.take.is_none()
                && t.props.playlist.is_none()
                && t.input.is_none()
                && t.props.surround.is_none()
        })
    {
        return false;
    }
    // A stereo pair opens through a bus named for its strip. Neither
    // the bus nor its two generated channel labels can be ambiguous.
    let mut uses = BTreeMap::new();
    for t in &staged.tracks {
        *uses.entry(t.name.trim().to_lowercase()).or_insert(0usize) += 1;
    }
    let mut checked = BTreeSet::new();
    staged.tracks.iter().all(|t| {
        let Some(pan) = t.pan else { return false };
        let width = 1 + u16::from(pan.right.is_some());
        if width == 2 {
            let name = t.name.trim().to_lowercase();
            if t.name.trim() != t.name
                || name.is_empty()
                || name == "master"
                || t.name.len() > names::LONGEST
                || t.name.contains(char::is_control)
                || uses[&name] != 1
                || uses.contains_key(&format!("{name} · l"))
                || uses.contains_key(&format!("{name} · r"))
            {
                return false;
            }
        }
        t.clips.iter().all(|c| {
            c.right.is_none()
                && c.props.channel.is_none()
                && (!checked.insert((&c.media, width))
                    || brotools_engine::inspect_wav(&home.join(&c.media))
                        .is_ok_and(|(spec, _)| spec.channels == width))
        })
    })
}

/// Why an Aux Input cannot go along, if so. Those that do have two channels, as all that
/// were seen with a bus.
fn no_bus(t: &Track) -> Option<&'static str> {
    if t.routing.wide.is_some() {
        Some("as it is a bus with more than two channels")
    } else {
        let narrow = t.pan.is_some_and(|p| p.right.is_none());
        narrow.then_some("as it is an Aux Input with one channel")
    }
}
/// Instrument tracks are Aux Inputs here too, and nothing leads there.
fn has_bus(t: &Track) -> bool {
    t.routing.auxiliary && t.midi.is_none()
}
/// Gives every Aux Input a name that its strip and its bus can have, with all that leads
/// there. Returns the ones that changed, by their places.
fn name_buses(tracks: &mut [Track]) -> Vec<(usize, String)> {
    let buses = tracks.iter().filter(|t| has_bus(t));
    let buses = buses.map(|t| t.name.clone()).collect::<BTreeSet<_>>();
    // What leads to others must not lead to one that gets their name.
    let to = tracks.iter().map(|t| &t.routing);
    let to = to.flat_map(|r| r.output.iter().chain(r.sends.iter().map(|s| &s.bus)));
    let mut taken = to.filter(|t| !buses.contains(*t)).cloned().collect();
    let mut new = BTreeMap::new();
    let mut out = Vec::new();
    for (n, t) in tracks
        .iter_mut()
        .enumerate()
        .filter(|t| t.1.routing.auxiliary)
    {
        // Room for a number, and no blank at the end, which opening takes away.
        let wanted = t.name.replace(char::is_control, " ");
        let wanted = &wanted[..wanted.floor_char_boundary(names::LONGEST - 8)];
        let wanted = match wanted.trim() {
            // The main output goes by this.
            name if name.eq_ignore_ascii_case("master") => "Master Bus",
            name => name,
        };
        let name = simple::name(wanted, names::LONGEST, &mut taken);
        if name != t.name {
            out.push((n, name.clone()));
        }
        let bus = has_bus(t);
        let old = std::mem::replace(&mut t.name, name.clone());
        if bus {
            new.insert(old, name);
        }
    }
    for t in tracks {
        let sends = t.routing.sends.iter_mut().map(|s| &mut s.bus);
        for bus in t.routing.output.iter_mut().chain(sends) {
            if let Some(name) = new.get(bus) {
                bus.clone_from(name);
            }
        }
    }
    out
}
/// Takes the clips out whose recordings cannot come along, and names each of those.
fn part_with(
    session: &mut Session,
    (rows, missing): (&[usize], &mut Vec<Notice>),
    mut why: impl FnMut(&Path, Option<&str>) -> Result<Option<String>>,
) -> Result<()> {
    let mut known = BTreeMap::<PathBuf, Option<String>>::new();
    for (track, &row) in session.tracks.iter_mut().zip(rows) {
        let mut named = BTreeSet::new();
        for (media, sha256) in track.clips.iter().flat_map(Clip::files) {
            if !known.contains_key(media) {
                known.insert(media.to_owned(), why(media, sha256)?);
            }
            if let Some(Some(why)) = known.get(media) {
                named.insert(format!("clips of {}, {why}", media.display()));
            }
        }
        let fine = |c: &Clip| c.files().all(|(m, _)| matches!(known.get(m), Some(None)));
        track.clips.retain(fine);
        let named = named.into_iter();
        missing.extend(named.map(|what| Notice::detail(row, &track.name, what)));
    }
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
    let mut names = BTreeSet::new();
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

// The reader ends the track at its last move. For the implicit-clock
// fallback require the end and all moves to fit its tick resolution.
fn fits_default_clock(track: &Track) -> bool {
    let Some(midi) = &track.midi else {
        return false;
    };
    let mut last = None;
    for event in midi.events.iter().filter(|e| e.meta.is_none()) {
        if !(u128::from(event.tick) * u128::from(super::PPQ)).is_multiple_of(u128::from(midi.ppq)) {
            return false;
        }
        last = Some(event.tick);
    }
    last.is_some() && last == midi.events.last().map(|e| e.tick)
}

fn performance<'a>(score: &Score, track: &'a Track) -> Result<Vec<(u64, u8, &'a [u8])>> {
    let midi = track
        .midi
        .as_ref()
        .ok_or("missing instrument performance")?;
    midi.events
        .iter()
        .filter(|e| e.meta.is_none() || e.meta == Some(0x2f))
        .map(|e| Ok((score.frame_at_tick(e.tick)?, e.status, e.data.as_slice())))
        .collect()
}

/// Write the session into a hidden folder next to `to`, which must not exist. All that a
/// PTX session of ours cannot hold is named.
pub fn export(
    session: &Session,
    (project, pool): (&Path, &MediaPool),
    to: &Path,
) -> Result<Export> {
    if session.tracks.iter().any(|t| t.has_clip_properties()) {
        return Err("Write or clear MIDI clip properties before exporting PTX".into());
    }
    // A frozen track has the clips of its notes there, and not what it sounds like.
    let mut whole = session.clone();
    whole.tracks.iter_mut().for_each(|t| t.frozen = None);
    let mut session = session.without_note_clips();
    // Each track is known by this, whatever is joined or left out on the way.
    for (n, track) in (0..).zip(&mut session.tracks) {
        track.origin = Some(n);
    }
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
    let names = now
        .tracks
        .iter()
        .map(|t| t.name.clone())
        .collect::<Vec<_>>();
    let aside = aside.into_iter().map(|(i, [track, name])| {
        let own = now.tracks.iter().position(|t| t.origin == Some(i as u64));
        match own {
            Some(at) => Notice::detail(at, &track, format!("playlist {name}")),
            None => format!("{track}: playlist {name}").into(),
        }
    });
    let mut missing = aside.collect::<Vec<_>>();
    let stay = missing.len();
    // It is named here if it stays out.
    now.song = None;
    let tempos = fresh::tempos(&session).unwrap_or_else(|why| {
        missing.push(format!("Tempo map, {why}").into());
        vec![]
    });
    // Notes are at ticks, which are somewhere else without it.
    let timed = missing.len() == stay;
    let (plays, note_clips) = whole.as_played()?;
    let score = Score::compile(&plays)?;
    let repeated = timed && tempos.is_empty() && score.tempo_events().len() > 1;
    if repeated {
        missing.push(
            "Repeated 120 BPM tempo points. Playback uses the default 120 BPM throughout"
                .to_owned()
                .into(),
        );
    }
    let mut played = BTreeMap::new();
    if fresh::has_meters(&session) {
        missing.push("Meters".to_owned().into());
    }
    if timed && session.manual_tempo().is_some() && session.has_tempo_events() {
        missing.push("Inactive conductor tempo map".to_owned().into());
    }
    if !timed && session.manual_tempo().is_none() {
        // Already listed with the tempo map above.
        now.grouping.tempo_links.clear();
    }
    let views = super::without_views(&mut now)?.into_iter();
    missing.extend(views.map(Into::into));
    let mut markers = Vec::new();
    for mut place in std::mem::take(&mut now.locations) {
        let name = &place.name;
        if place.end.is_some() {
            missing.push(format!("Memory location {name}, as it has a selection").into());
            continue;
        }
        if !std::mem::take(&mut place.comments).is_empty() {
            missing.push(format!("Comments of marker {name}").into());
        }
        markers.push(place);
    }
    let heard = now.chosen();
    let mut n = 0;
    // The places that the remaining tracks had.
    let mut rows = Vec::new();
    now.tracks.retain_mut(|t| {
        n += 1;
        let what = match t.kind() {
            Kind::Audio => {
                // Other takes are tracks of their own there.
                if t.take.is_some() && !heard[n - 1] {
                    // Nothing that moves may open it there.
                    if !t.mute_points.is_empty() {
                        missing.push(Notice::detail(n - 1, &t.name, "mute automation"));
                    }
                    t.stand_mute(true);
                    // Ahead of the fader they would be heard all the same.
                    for send in t.routing.sends.drain(..) {
                        let what = format!("send to {}", send.bus);
                        missing.push(Notice::detail(n - 1, &t.name, what));
                    }
                }
                (t.take, t.origin) = (None, None);
                (t.props.chosen, t.props.playlist) = (false, None);
                rows.push(n - 1);
                return true;
            }
            Kind::Auxiliary | Kind::RoutingFolder => match no_bus(t) {
                None => {
                    if t.props.folder.take().is_some() {
                        let what = "folder. It is an Aux Input there";
                        missing.push(Notice::detail(n - 1, &t.name, what));
                    }
                    // Notes are what tells the others from these.
                    t.midi = None;
                    rows.push(n - 1);
                    return true;
                }
                Some(why) => why,
            },
            Kind::Instrument => {
                let narrow = t.pan.is_some_and(|p| p.right.is_none());
                let own = t.origin.and_then(|n| usize::try_from(n).ok());
                let part = |n: usize| notes::part((&whole, &plays), &score, &note_clips[n], n);
                let own = own.map(|row| (row, part(row)));
                match (timed, narrow, own) {
                    (false, ..) => "as the tempo map stays out, which its notes need",
                    (_, true, _) => "as it is an Instrument track with one channel",
                    (_, _, Some((row, _))) if repeated && !fits_default_clock(&plays.tracks[row]) => {
                        "as its MIDI events or track end cannot be kept exactly with the default clock"
                    }
                    (_, _, Some((row, Ok((part, lost))))) => {
                        let lost = lost.into_iter();
                        missing.extend(lost.map(|l| Notice::detail(n - 1, &t.name, l)));
                        played.insert(n - 1, (row, part));
                        // It is made like an Aux Input without a bus, and becomes what
                        // it is at the end.
                        t.routing.auxiliary = true;
                        rows.push(n - 1);
                        return true;
                    }
                    _ => "as its notes cannot be read",
                }
            }
            Kind::Folder => "as it is a folder",
            Kind::Vca => "as it is a VCA Master",
            Kind::Master => "as it is a Master Fader",
        };
        missing.push(Notice::of(n - 1, &t.name, What::Whole(what)));
        false
    });
    let own = project.parent().unwrap_or(Path::new(""));
    part_with(&mut now, (&rows, &mut missing), |media, sha256| {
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
    part_with(&mut now, (&rows, &mut missing), |media, _| {
        let why = recordings::refusal(media, &home, rate)?;
        Ok(why.map(|w| w.trim_start_matches("new recording, ").to_owned()))
    })?;
    // Places of their levels are those of the format from here on.
    if now.pan_depth != Default::default() {
        missing.push("Pan depth".to_owned().into());
        now.set_pan_depth(Default::default());
    }
    let path = home.join(name).with_added_extension("ptx");
    let project = path.with_extension("brotools");
    let mut raw = skeleton(rate)?;
    if !tempos.is_empty() {
        match fresh::write_tempos(&raw, &tempos, score.start(), (&home, &project)) {
            Ok(bytes) => {
                raw = bytes;
                now.song = super::song_origin(score.start());
            }
            // The notes would be somewhere else.
            Err(e) if !played.is_empty() => return Err(e),
            Err(e) => missing.push(format!("Tempo map, because {e}").into()),
        }
    }
    for (n, name) in name_buses(&mut now.tracks) {
        let what = format!("name, which is {name} there");
        missing.push(Notice::detail(rows[n], &names[rows[n]], what));
    }
    let is_bus = |t: &Track| t.routing.auxiliary;
    let names_of = now
        .tracks
        .iter()
        .filter(|t| is_bus(t))
        .map(|t| (t.name.clone(), has_bus(t)));
    let names_of = names_of.collect::<Vec<_>>();
    let mut made = match names_of.is_empty() {
        true => None,
        false => match buses::places(&raw, &names_of, &now) {
            Ok(made) => Some(made),
            Err(e) => {
                let what = "Aux Inputs, Instrument tracks, buses and sends";
                missing.push(format!("{what}, because {e}").into());
                played.clear();
                let gone = now.tracks.iter().map(is_bus).collect::<Vec<_>>();
                let mut gone = gone.into_iter();
                let mut stay = gone.clone();
                rows.retain(|_| !gone.next().unwrap_or_default());
                now.tracks.retain(|_| !stay.next().unwrap_or_default());
                None
            }
        },
    };
    let (own, all) = match &mut made {
        Some((bytes, own, all)) => {
            raw = std::mem::take(bytes);
            (std::mem::take(own), std::mem::take(all))
        }
        None => (vec![], vec![]),
    };
    // Bus identities depend on the bytes of the starting document.
    let mut tree = tree::Document::read(&raw)?;
    // All five reference sessions place the version 1 gain list between
    // 0x2511 and 0x2632. Start empty so the ordinary writer can append a
    // level for each distinct gain instead of moving it to the fader.
    tree.behind(0x2511, vec![tree::Node::new(0x2637, 1, vec![0; 4])])?;
    raw = tree.anew()?;
    let all_buses = all.clone();
    let own = own.into_iter().map(|strip| origin(Origin::Strip, strip));
    let own = own.collect::<Vec<_>>();
    let mut places = own.iter();
    let there = |bus: &String| all.iter().skip(1).any(|b| b.name == *bus);
    let mut leads = Vec::new();
    let mut faders = Vec::new();
    for (t, &row) in now.tracks.iter_mut().zip(&rows) {
        t.midi = None;
        let mut lost = Vec::new();
        let routing = std::mem::take(&mut t.routing);
        t.routing.auxiliary = routing.auxiliary;
        let mut lead = Lead {
            strip: String::new(),
            output: routing.output,
            sends: routing.sends,
        };
        if let Some(bus) = lead.output.take_if(|bus| !there(bus)) {
            lost.push(format!("output to {bus}. It plays into the main output"));
        }
        lead.sends.retain_mut(|send| {
            let stays = there(&send.bus);
            // Every bus made here is stereo. The native mixer uses this
            // separate position only for a destination wider than stereo.
            if stays && send.surround.take().is_some() {
                lost.push(format!("surround position of the send to {}", send.bus));
            }
            if !stays {
                lost.push(format!("send to {}", send.bus));
            }
            if stays && send.safe {
                lost.push(format!("Automation Safe of the send to {}", send.bus));
            }
            stays
        });
        if t.routing.auxiliary {
            t.origin = places.next().copied();
            if t.pan.is_none() {
                if std::mem::take(&mut t.balance) != 0. {
                    lost.push("balance".into());
                }
                t.pan = Some(Pan {
                    left: -1.,
                    right: Some(1.),
                    center: CENTER,
                });
            }
        }
        if t.frozen.take().is_some() {
            lost.push("frozen audio. Its clips are there instead".into());
        }
        let unread = std::mem::take(&mut t.props.comments_unread);
        if unread && t.props.comments.is_empty() {
            lost.push("comments, which could not be read".into());
        }
        if t.props.within.take().is_some() {
            lost.push("place in a folder".into());
        }
        faders.push(t.gain);
        if simple::place(t, &home, now.pan_depth.decibels()) {
            lost.push("balance".into());
        }
        leads.push(lead);
        let lost = lost.into_iter();
        missing.extend(lost.map(|what| Notice::detail(row, &t.name, what)));
    }
    // Bus and Instrument writers still address strips by name. Check
    // the source before stripping routing or dropping unsupported rows,
    // and the actual media after copying and resolving channel widths.
    let source = (missing.is_empty() && direct_mono(&whole, &now, &home))
        .then(|| brotools_engine::sha256(&raw));
    let mut out = Original::blank(&path, raw, &project).write_export(&now, source.is_some())?;
    let notices = std::mem::take(&mut out.notices);
    missing.extend(notices.into_iter().map(|mut notice| {
        if let Some(owner) = &mut notice.owner {
            let bus = now
                .tracks
                .iter()
                .position(|t| t.origin.is_some() && t.origin == owner.origin);
            owner.at = owner.at.or(bus).map(|at| rows[at]);
        }
        notice
    }));
    // Those that the document was made with go, as far as others take their places.
    let own = |t: &&Track| newcomers::is_new(t) || t.origin.is_some_and(|o| own.contains(&o));
    // Opening makes one up for a tempo that changes, which the file does not have.
    let all = out.reopened.tracks.iter();
    let all = all.filter(|t| t.origin.is_some()).collect::<Vec<_>>();
    match all.iter().copied().filter(own).count() {
        n if n == all.len() => {}
        0 => {
            let empty = "No audio track goes along, so the new session has an empty one";
            missing.push(empty.to_owned().into());
        }
        _ => missing.push(
            "The new session has an empty track beside yours"
                .to_owned()
                .into(),
        ),
    }
    let (mut instruments, mut places) = (Vec::new(), BTreeMap::new());
    if !all_buses.is_empty() {
        for (at, lead) in leads.iter_mut().enumerate() {
            let number = out.numbers.iter().find(|n| n.0 == at).map(|n| n.1);
            let number = number.or(now.tracks[at].origin);
            let file = out.reopened.tracks.iter().find(|t| t.origin == number);
            let Some(file) = file else {
                continue;
            };
            lead.strip.clone_from(&file.name);
            if let Some((source, part)) = played.remove(&rows[at]) {
                places.insert(file.name.clone(), (rows[at], source));
                instruments.push((file.name.clone(), part));
            }
            // The fader has a limit, and some of it does what the pan of the track needs.
            let mut own = now.tracks[at].clone();
            let more = lanes::louder(&own, file);
            own.gain = faders[at];
            let apart = lanes::louder(&own, file);
            lead.sends.retain_mut(|send| {
                let more = match (send.pre_fader, &send.pan) {
                    (true, _) => Some(1.),
                    (false, None) => more,
                    (false, Some(_)) => apart,
                };
                send.gain *= more.unwrap_or(1.);
                if more.is_none() {
                    let what = format!("send to {}", send.bus);
                    missing.push(Notice::detail(rows[at], &names[rows[at]], what));
                }
                more.is_some()
            });
        }
        // A track that did not get into the file has been named.
        let there = rows.iter().zip(leads).filter(|l| !l.1.strip.is_empty());
        let (at, mut leads): (Vec<&usize>, Vec<Lead>) = there.unzip();
        let place = (home.as_path(), project.as_path());
        match buses::write(&out.bytes, &mut leads, &all_buses, place) {
            Ok((bytes, lost)) => {
                out.bytes = bytes;
                let lost = lost.into_iter();
                missing.extend(lost.map(|(n, what)| Notice::detail(*at[n], &names[*at[n]], what)));
            }
            Err(e) => missing.push(format!("Outputs to buses and sends, because {e}").into()),
        }
    }
    out.bytes = titled(&out.bytes)?;
    if !instruments.is_empty() {
        match notes::write(&out.bytes, &mut instruments) {
            Ok(bytes) => out.bytes = bytes,
            Err(e) => {
                instruments.clear();
                let what = "Instrument tracks, which are empty Aux Inputs there";
                missing.push(format!("{what}, because {e}").into());
            }
        }
    }
    if !markers.is_empty() {
        match fresh::write_markers(&out.bytes, &markers) {
            Ok(bytes) => out.bytes = bytes,
            Err(e) => missing.push(format!("Markers, because {e}").into()),
        }
    }
    publish(&path, |f| Ok(f.write_all(&out.bytes)?), || Ok(()))?;
    // Nobody gets a file that we cannot read ourselves.
    let opened = crate::open(&path, &Default::default())?;
    if let Some(seed) = source {
        newcomers::verify_mono(&seed, &out, &opened.session)?;
    }
    if now.song.is_some() && Score::compile(&opened.session)?.start() != score.start() {
        return Err("the song start changed while assembling the session".into());
    }
    let implicit = repeated
        .then(|| Score::compile(&opened.session))
        .transpose()?;
    if let Some(clock) = &implicit
        && (opened.session.sample_rate != rate
            || clock.start() != 0
            || clock.tempo_events() != [(0, 0, 500_000)])
    {
        return Err("the default tempo changed while assembling the session".into());
    }
    for (name, part) in &instruments {
        let mut there = opened.session.tracks.iter();
        let there = there.position(|t| t.midi.is_some() && t.name == *name);
        let there = there.ok_or("an Instrument track does not open again")?;
        let (row, source) = places[name];
        if let Some(clock) = &implicit
            && performance(&score, &plays.tracks[source])?
                != performance(clock, &opened.session.tracks[there])?
        {
            return Err(
                format!("the MIDI performance of {name} changed with the default tempo").into(),
            );
        }
        let lost = notes::differences(&opened.session, there, part)?.into_iter();
        missing.extend(lost.map(|what| Notice::detail(row, &names[row], what)));
    }
    // Nothing goes along that the session does not use.
    let clips = opened.session.tracks.iter().flat_map(|t| &t.clips);
    let used = clips.flat_map(Clip::files).filter_map(|f| f.0.file_name());
    let used = used.map(|n| n.to_owned()).collect::<BTreeSet<_>>();
    for file in fs::read_dir(&audio)? {
        let name = file?.file_name();
        if !used.contains(&name) {
            fs::remove_file(audio.join(name))?;
        }
    }
    Ok(Export {
        stage,
        to: to.to_owned(),
        missing: by_track(missing, names),
    })
}
