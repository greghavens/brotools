//! What the clip list of a written file holds. Clips that are on no track are
//! compared with this, as a session that was read again does not show them.
use super::{document::Document, levels};
use brotools_engine::Clip;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

/// Recording, channel, offset and length.
type Part<'a> = (&'a Path, u32, u64, u64);
struct Entry {
    name: String,
    /// None if it cannot be read.
    gain: Option<levels::Heard>,
}
#[derive(Default)]
pub(super) struct List {
    /// How many channels each recording has.
    files: HashMap<PathBuf, u8>,
    clips: HashMap<(PathBuf, u32, u64, u64), Vec<Entry>>,
    /// How many clips have a name, offset and length, whatever they play.
    named: HashMap<(String, u64, u64), usize>,
}
impl List {
    /// The paths of recordings are known from tracks of the file, or of the one
    /// it was made from. Clips of any others are left out.
    pub fn of(
        (written, paths): (&Document, &BTreeMap<usize, PathBuf>),
        (opened, older): (&Document, &BTreeMap<usize, PathBuf>),
    ) -> Self {
        let mut named = HashMap::<&str, Option<&PathBuf>>::new();
        for (&n, path) in older {
            let place = named.entry(&opened.media[n].name);
            // Two files of one name say nothing about which is meant.
            place.and_modify(|p| *p = None).or_insert(Some(path));
        }
        let mut twice = HashMap::<&str, usize>::new();
        for media in &written.media {
            *twice.entry(&media.name).or_default() += 1;
        }
        let path = |n: usize| {
            let name = written.media[n].name.as_str();
            let known = || named.get(name).copied().flatten();
            paths
                .get(&n)
                .or_else(|| known().filter(|_| twice[name] == 1))
        };
        let mut out = Self::default();
        for (n, clip) in written.clips.iter().enumerate() {
            let named = (clip.name.clone(), clip.offset, clip.frames);
            *out.named.entry(named).or_default() += 1;
            let Some(path) = path(clip.media) else {
                continue;
            };
            let channels = written.media[clip.media].channels;
            out.files.insert(path.clone(), channels);
            let part = (path.clone(), clip.channel, clip.offset, clip.frames);
            out.clips.entry(part).or_default().push(Entry {
                name: clip.name.clone(),
                gain: written.heard(n),
            });
        }
        out
    }
    fn alike(&self, part: Part, clip: &Clip) -> Vec<&str> {
        let (path, channel, offset, frames) = part;
        let all = self.clips.get(&(path.to_owned(), channel, offset, frames));
        let level = |entry: &&Entry| {
            entry.gain.as_ref().is_some_and(|(gain, line)| {
                // It goes through decibels there.
                let kept = *gain == clip.gain || levels::kept(clip.gain) == Some(*gain);
                kept && *line == clip.props.line
            })
        };
        let all = all.into_iter().flatten().filter(level);
        all.map(|entry| entry.name.as_str()).collect()
    }
    /// Whether the file has this very clip: its part of the same recordings, with
    /// its gain. The sides of a stereo clip have to be there under one name, each
    /// on its side, and only once. A name that the user gave has to be the one in the file.
    pub fn holds(&self, clip: &Clip) -> bool {
        let mut rest = clip.props.clone();
        (rest.name, rest.channel, rest.line) = Default::default();
        // It has no color there.
        rest.file_color = None;
        // Nothing else that belongs to a clip is written into the list.
        if !rest.is_plain() || clip.muted || clip.fades.is_some() {
            return false;
        }
        let channels = |path: &Path| self.files.get(path).copied();
        let part = |path, channel| (path, channel, clip.offset, clip.frames);
        let own = clip.props.name.as_deref();
        let one = |part| {
            let names = self.alike(part, clip);
            names.into_iter().any(|n| own.is_none_or(|own| own == n))
        };
        let two = |left, right| {
            let sides = self.alike(right, clip);
            let sides = sides.into_iter().filter_map(|n| n.strip_suffix(".R"));
            let sides = sides.collect::<std::collections::HashSet<_>>();
            // Names alone make two of them a pair, so no other may have them.
            let only = |name: String| {
                let named = (name, clip.offset, clip.frames);
                self.named.get(&named) == Some(&1)
            };
            let mut names = self.alike(left, clip).into_iter();
            names.any(|n| {
                let name = n.strip_suffix(".L").filter(|n| sides.contains(n));
                name.is_some_and(|n| {
                    let pair = only(format!("{n}.L")) && only(format!("{n}.R"));
                    pair && own.is_none_or(|own| own == n)
                })
            })
        };
        let left = clip.media.as_path();
        match (&clip.right, clip.props.channel, channels(left)) {
            (Some(_), ..) if clip.sides_agree() == Some(false) => false,
            (Some(right), None, Some(1)) => {
                let right = right.media.as_path();
                channels(right) == Some(1) && two(part(left, 0), part(right, 0))
            }
            (None, None, Some(1)) => one(part(left, 0)),
            (None, None, Some(2)) => two(part(left, 0), part(left, 1)),
            (None, Some(side), Some(2)) => one(part(left, side.into())),
            _ => false,
        }
    }
}
