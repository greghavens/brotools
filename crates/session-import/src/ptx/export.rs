//! A Bro Tools session as a new Pro Tools session. The writer needs a document to put
//! its edits into. That is a generated one with a mono and a stereo audio track and
//! nothing else of note, whose tracks go again.
use super::{
    exactly, local_audio,
    original::{Original, publish},
    tree,
};
use brotools_engine::{Clip, Kind, Pan, Result, Session, inspect_wav};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Made by the generator of the tests, never by another program.
const SKELETON: &[u8] = include_bytes!("skeleton.ptx");
/// Recordings that it lists. They are as long as it says, and silent.
pub(super) const BLANKS: [(&str, u16); 2] = [("Blank mono.wav", 1), ("Blank stereo.wav", 2)];
pub(super) const BLANK: u32 = 480;
const RATE: u32 = 48_000;

/// A finished session in a hidden folder, until it is known whether it is wanted.
pub struct Export {
    stage: tempfile::TempDir,
    to: PathBuf,
    /// What it does not have, one per line.
    pub missing: Vec<String>,
}
impl Export {
    /// Gives it its name. What is there stays. Returns the session file.
    pub fn finish(self) -> Result<PathBuf> {
        let name = self.to.file_name().ok_or("choose a name")?;
        if self.to.symlink_metadata().is_ok() {
            return Err(taken(&self.to));
        }
        fs::rename(self.stage.path().join("Session"), &self.to)?;
        Ok(self.to.join(name).with_added_extension("ptx"))
    }
}
fn taken(to: &Path) -> Box<dyn std::error::Error> {
    format!("{} exists already, choose a new name", to.display()).into()
}

/// The skeleton at another sample rate.
fn skeleton(rate: u32) -> Result<Vec<u8>> {
    if rate == RATE {
        return Ok(SKELETON.to_vec());
    }
    let mut tree = tree::Document::read(SKELETON)?;
    let format = tree.table(0x1028)?.flat()?;
    format[2..6].copy_from_slice(&rate.to_le_bytes());
    for record in tree.table(0x1004)?.nodes().filter(|n| n.kind == 0x1003) {
        record.child(0x1001)?.flat()?[..4].copy_from_slice(&rate.to_le_bytes());
    }
    tree.write()
}
/// A silent recording with 16 bits.
fn silence(channels: u16, rate: u32) -> Vec<u8> {
    let size = BLANK * u32::from(channels) * 2;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    out.extend(channels.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * u32::from(channels) * 2).to_le_bytes());
    out.extend((channels * 2).to_le_bytes());
    out.extend(b"\x10\0data");
    out.extend(size.to_le_bytes());
    out.resize(44 + size as usize, 0);
    out
}

/// Copies every recording of the session next to the new file, each under a name of its
/// own. Those that are gone are named with the reason.
fn collect(session: &mut Session, project: &Path, audio: &Path) -> Result<Vec<String>> {
    let home = project.parent().unwrap_or(Path::new(""));
    let mut names = BLANKS
        .map(|b| b.0.to_lowercase())
        .into_iter()
        .collect::<BTreeSet<_>>();
    let mut done = BTreeMap::<PathBuf, PathBuf>::new();
    let mut gone = Vec::new();
    let clips = session.tracks.iter_mut().flat_map(|t| &mut t.clips);
    for (media, _) in clips.flat_map(|c| c.files_mut()) {
        if let Some(to) = done.get(media) {
            media.clone_from(to);
            continue;
        }
        let from = home.join(&*media);
        let stem = from.file_stem().unwrap_or_default().to_string_lossy();
        let ending = from.extension().unwrap_or_default().to_string_lossy();
        let mut all = (1..).map(|n| match n {
            1 => format!("{stem}.{ending}"),
            n => format!("{stem}-{n:02}.{ending}"),
        });
        let name = all.find(|n| names.insert(n.to_lowercase()));
        let name = name.ok_or("no free file name")?;
        let write = |file: &mut tempfile::NamedTempFile| {
            crate::copy_recording(&from, file)?;
            Ok(file
                .as_file()
                .set_modified(fs::metadata(&from)?.modified()?)?)
        };
        if let Err(e) = publish(&audio.join(&name), write, || Ok(())) {
            gone.push(e.to_string());
        }
        let to = Path::new("Audio Files").join(name);
        done.insert(std::mem::replace(media, to.clone()), to);
    }
    Ok(gone)
}

/// Write the session into a hidden folder next to `to`, which must not exist. All that a
/// Pro Tools session of ours cannot hold is named.
pub fn export(session: &Session, project: &Path, to: &Path) -> Result<Export> {
    if to.symlink_metadata().is_ok() {
        return Err(taken(to));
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
    for (name, channels) in BLANKS {
        publish(
            &audio.join(name),
            |f| Ok(f.write_all(&silence(channels, rate))?),
            || Ok(()),
        )?;
    }

    let (now, aside) = session.without_playlists()?;
    let mut now = now.into_owned();
    now.join_sides();
    let mut missing = aside
        .iter()
        .map(|[track, name]| format!("{track}: alternate playlist {name}"))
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
            Kind::Folder | Kind::RoutingFolder => "folder",
            Kind::Vca => "VCA master",
        };
        missing.push(format!("{}: {what}", t.name));
        false
    });
    missing.extend(collect(&mut now, project, &audio)?);
    for t in &mut now.tracks {
        if let Some(bus) = t.routing.output.take() {
            missing.push(format!(
                "{}: output to {bus}, so it plays into the main output",
                t.name
            ));
        }
        if t.frozen.take().is_some() {
            missing.push(format!(
                "{}: frozen audio, so its clips are there instead",
                t.name
            ));
        }
        if t.props.within.take().is_some() {
            missing.push(format!("{}: its folder", t.name));
        }
        if t.pan.is_none() {
            place(t, &home, now.pan_depth.decibels(), &mut missing);
        }
    }

    let path = home.join(name).with_added_extension("ptx");
    let project = path.with_extension("brotools");
    let raw = skeleton(rate)?;
    let blank = super::open(&raw, &home, false, &project)?.0;
    // These say how new recordings are made, which each program asks anew.
    now.bit_depth = blank.bit_depth;
    now.container = blank.container;
    now.split_stereo = blank.split_stereo;
    now.minimum_frames = blank.minimum_frames;
    let out = Original::new(&path, raw, None, &project).rewrite(&now)?;
    missing.extend(out.missing);
    publish(&path, |f| Ok(f.write_all(&out.bytes)?), || Ok(()))?;
    // Nobody gets a file that we cannot read ourselves.
    let opened = crate::open(&path, &Default::default())?;
    let there = local_audio(&home)?;
    let files = opened.session.tracks.iter().flat_map(|t| &t.clips);
    for (media, _) in files.flat_map(|c| c.files()) {
        let name = media.file_name().unwrap_or_default().to_string_lossy();
        let all = there.get(&name.to_lowercase());
        if exactly(all.map_or(&[][..], Vec::as_slice), &name).len() != 1 {
            return Err(format!("{name} is not in the new session").into());
        }
    }
    Ok(Export {
        stage,
        to: to.to_owned(),
        missing,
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
        missing.push(format!("{}: balance", t.name));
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
