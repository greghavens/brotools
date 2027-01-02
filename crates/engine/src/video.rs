//! The video track: which movies show when. The files stay where they are, and nothing of
//! them is copied or changed.
use crate::{Result, Session, timecode::Rate};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Pictures in so many seconds, as a fraction.
pub type Pace = [u32; 2];

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Video {
    pub name: String,
    /// The later one covers those before it.
    pub clips: Vec<Shot>,
    /// It is not shown and not read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offline: bool,
    /// It shows pictures on the timeline, and not only blocks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pictures: bool,
    /// Older readers reject sessions with extra tracks instead of dropping them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<Secondary>,
}
/// The main track remains the only one that can be online. A secondary
/// track carries its own pictures and edits without nesting other tracks.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Secondary {
    pub name: String,
    pub clips: Vec<Shot>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pictures: bool,
}
impl Secondary {
    fn exchange(&mut self, main: &mut Video) {
        std::mem::swap(&mut self.name, &mut main.name);
        std::mem::swap(&mut self.clips, &mut main.clips);
        std::mem::swap(&mut self.pictures, &mut main.pictures);
    }
    fn from_main(video: Video) -> Self {
        Self {
            name: video.name,
            clips: video.clips,
            pictures: video.pictures,
        }
    }
}
/// Exact presentation boundaries in media ticks, including the end of the last frame.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    pub clock: u32,
    pub boundaries: Vec<u64>,
}
impl Timing {
    pub fn valid(&self, whole: u64) -> bool {
        self.clock != 0
            && self.boundaries.len() as u64 == whole.saturating_add(1)
            && self.boundaries.first() == Some(&0)
            && self.boundaries.windows(2).all(|pair| {
                pair[1].checked_sub(pair[0]).is_some_and(|d| {
                    d.saturating_mul(1000) >= u64::from(self.clock)
                        && d <= u64::from(self.clock) * 1000
                })
            })
    }
}
/// A part of a movie.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    pub media: PathBuf,
    /// In samples of the session.
    pub start: u64,
    /// The first picture, how many there are, and how many the movie has.
    pub first: u64,
    pub count: u64,
    pub whole: u64,
    pub pace: Pace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<std::sync::Arc<Timing>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
}
impl Shot {
    /// The first sample of a picture of the movie, counted from its first one.
    fn sample(&self, picture: u64, hz: u32) -> u64 {
        let [up, down] = self.pace.map(u128::from);
        let own = if let Some(times) = &self.timing {
            let ticks = times
                .boundaries
                .get(picture as usize)
                .copied()
                .unwrap_or(u64::MAX);
            (u128::from(ticks) * u128::from(hz)).div_ceil(u128::from(times.clock.max(1)))
        } else {
            (u128::from(picture) * u128::from(hz) * down).div_ceil(up.max(1))
        };
        u64::try_from(own).unwrap_or(u64::MAX)
    }
    /// The picture of the movie at a sample, counted in the same way.
    fn picture(&self, sample: u64, hz: u32) -> u64 {
        if let Some(times) = &self.timing {
            let ticks = u128::from(sample) * u128::from(times.clock) / u128::from(hz.max(1));
            return times
                .boundaries
                .partition_point(|&t| u128::from(t) <= ticks)
                .saturating_sub(1) as u64;
        }
        let [up, down] = self.pace.map(u128::from);
        let own = u128::from(sample) * up / (u128::from(hz) * down).max(1);
        u64::try_from(own).unwrap_or(u64::MAX)
    }
    /// Where a picture of the movie begins on the timeline. A cut moves none that stay.
    pub fn since(&self, picture: u64, hz: u32) -> u64 {
        let own = self
            .sample(picture, hz)
            .saturating_sub(self.sample(self.first, hz));
        self.start.saturating_add(own)
    }
    pub fn end(&self, hz: u32) -> u64 {
        self.since(self.first.saturating_add(self.count), hz)
    }
    /// Which picture of the movie shows here, and since which sample. None beside it.
    pub fn at(&self, sample: u64, hz: u32) -> Option<(u64, u64)> {
        let inside = sample.checked_sub(self.start)?;
        let own = self.picture(self.sample(self.first, hz).checked_add(inside)?, hz);
        (own < self.first + self.count).then(|| (own, self.since(own, hz)))
    }
    fn is_sound(&self) -> bool {
        let last = self.first.checked_add(self.count);
        let [up, down] = self.pace;
        // No movie has more than a thousand pictures in a second.
        let paced = down > 0 && up > 0 && up / down <= 1_000 && down / up <= 1_000;
        paced
            && self
                .timing
                .as_ref()
                .is_none_or(|times| times.valid(self.whole))
            && self.count > 0
            && last.is_some_and(|l| l <= self.whole)
            && self.start < 1 << 60
    }
}
/// What the video track is asked to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Cut {
    Add(Shot),
    /// Import as another main track, retaining the previous one.
    NewTrack(Shot),
    /// Lane zero is the main track. Other numbers start at one.
    Main(usize),
    Lane(usize, Box<Cut>),
    /// The clip with this number begins here.
    Move(usize, u64),
    /// Its first or its last picture is moved to here.
    Trim(usize, bool, u64),
    /// The clip there becomes two.
    Separate(u64),
    Mute(usize),
    Clear(usize),
    Offline,
    Pictures,
    Remove,
}
impl Video {
    pub fn shots(&self) -> impl Iterator<Item = &Shot> {
        self.clips
            .iter()
            .chain(self.others.iter().flat_map(|t| &t.clips))
    }
    pub(super) fn shots_mut(&mut self) -> impl Iterator<Item = &mut Shot> {
        self.clips
            .iter_mut()
            .chain(self.others.iter_mut().flat_map(|t| &mut t.clips))
    }
    /// A single lane for editing or display. Its offline state does not
    /// affect the visibility of the other lanes.
    pub fn lane(&self, index: usize) -> Option<Self> {
        let (name, clips, pictures) = if index == 0 {
            (&self.name, &self.clips, self.pictures)
        } else {
            let t = self.others.get(index - 1)?;
            (&t.name, &t.clips, t.pictures)
        };
        Some(Self {
            name: name.clone(),
            clips: clips.clone(),
            pictures,
            offline: index != 0 || self.offline,
            others: vec![],
        })
    }
    pub fn validate(&self) -> Result<()> {
        if self.others.iter().any(|t| t.name.len() > 1000) {
            return Err("video track name too long".into());
        }
        match self.shots().find(|c| !c.is_sound()) {
            Some(bad) => Err(format!("{}: invalid video clip", bad.media.display()).into()),
            None => Ok(()),
        }
    }
    pub fn end(&self, hz: u32) -> u64 {
        self.clips.iter().map(|c| c.end(hz)).max().unwrap_or(0)
    }
    /// The clip that shows at a sample, the picture of its movie, and since when.
    pub fn at(&self, sample: u64, hz: u32) -> Option<(usize, u64, u64)> {
        let mut all = self.clips.iter().enumerate().rev();
        let (n, own) = all.find_map(|(n, c)| Some((n, c.at(sample, hz)?)))?;
        (!self.clips[n].muted).then_some((n, own.0, own.1))
    }
}
impl Session {
    pub fn cut_video(&mut self, cut: &Cut) -> Result<&'static str> {
        let hz = self.sample_rate;
        if let Cut::Remove = cut {
            if let Some(video) = &mut self.video
                && !video.others.is_empty()
            {
                video.others.remove(0).exchange(video);
            } else {
                self.video = None;
            }
            return Ok("Video track removed");
        }
        if let Cut::Add(shot) | Cut::NewTrack(shot) = cut {
            if !shot.is_sound() {
                return Err("invalid video clip".into());
            }
            if let Some(video) = &mut self.video
                && matches!(cut, Cut::NewTrack(_))
            {
                let mut names = std::collections::BTreeSet::new();
                names.insert(video.name.as_str());
                names.extend(video.others.iter().map(|t| t.name.as_str()));
                let name = (1..=names.len() + 1)
                    .map(|n| format!("Video {n}"))
                    .find(|n| !names.contains(n.as_str()))
                    .ok_or("no free video track name")?;
                let mut next = Secondary {
                    name,
                    clips: vec![shot.clone()],
                    pictures: false,
                };
                next.exchange(video);
                video.others.insert(0, next);
                video.offline = false;
                return Ok("Imported a new main video track");
            }
            let video = self.video.get_or_insert_with(|| {
                Box::new(Video {
                    name: "Video 1".into(),
                    ..Video::default()
                })
            });
            video.clips.push(shot.clone());
            video.validate()?;
            return Ok("Video imported");
        }
        let video = self.video.as_mut().ok_or("there is no video track")?;
        match cut {
            Cut::Main(index) => {
                if *index != 0 {
                    let i = index - 1;
                    if i >= video.others.len() {
                        return Err("no such video track".into());
                    }
                    let mut next = video.others.remove(i);
                    next.exchange(video);
                    video.others.insert(i, next);
                }
                video.offline = false;
                Ok("Changed the main video track")
            }
            Cut::Lane(index, edit) if *index > 0 => {
                let i = index - 1;
                if i >= video.others.len() {
                    return Err("no such video track".into());
                }
                if matches!(**edit, Cut::Remove) {
                    video.others.remove(i);
                    return Ok("Video track removed");
                }
                if matches!(**edit, Cut::Offline) {
                    return Err("select the main track to take video offline".into());
                }
                let mut lane = video.lane(*index).ok_or("no such video track")?;
                let said = lane.edit(edit, hz)?;
                video.others[i] = Secondary::from_main(lane);
                Ok(said)
            }
            _ => video.edit(cut, hz),
        }
    }
}
impl Video {
    fn edit(&mut self, cut: &Cut, hz: u32) -> Result<&'static str> {
        let video = self;
        let none = "no such video clip";
        let said = match *cut {
            Cut::Move(n, start) => {
                video.clips.get_mut(n).ok_or(none)?.start = start;
                "Moved the video clip"
            }
            Cut::Trim(n, end, to) => {
                let own = video.clips.get_mut(n).ok_or(none)?;
                if end {
                    let most = own.whole - own.first;
                    let from = own.sample(own.first, hz);
                    let last = own.picture(from.saturating_add(to.saturating_sub(own.start)), hz);
                    own.count = last.saturating_sub(own.first).clamp(1, most);
                } else {
                    // In whole pictures, so that those that stay keep their place.
                    let from = own.sample(own.first, hz);
                    let last = own.first + own.count;
                    let to = from.saturating_add(to).saturating_sub(own.start);
                    let near = own.picture(to, hz);
                    let near = near + u64::from(to < from && own.sample(near, hz) < to);
                    let first = near.min(last - 1);
                    own.start = own
                        .start
                        .saturating_add(own.sample(first, hz))
                        .saturating_sub(from);
                    (own.first, own.count) = (first, last - first);
                }
                "Trimmed the video clip"
            }
            Cut::Separate(at) => {
                let found = video.clips.iter().rposition(|c| c.at(at, hz).is_some());
                let n = found.ok_or("there is no video clip at the insertion")?;
                let (picture, since) = video.clips[n].at(at, hz).ok_or("no such video clip")?;
                let own = &mut video.clips[n];
                let first = picture - own.first;
                if first == 0 {
                    return Err("the video clip begins there already".into());
                }
                let second = Shot {
                    start: since,
                    first: picture,
                    count: own.count - first,
                    ..own.clone()
                };
                own.count = first;
                video.clips.insert(n + 1, second);
                "Separated the video clip"
            }
            Cut::Mute(n) => {
                let own = video.clips.get_mut(n).ok_or(none)?;
                own.muted ^= true;
                "Muted or unmuted the video clip"
            }
            Cut::Clear(n) if n < video.clips.len() => {
                video.clips.remove(n);
                "Cleared the video clip"
            }
            Cut::Clear(_) => return Err(none.into()),
            Cut::Offline => {
                video.offline ^= true;
                "Video track online or offline"
            }
            Cut::Pictures => {
                video.pictures ^= true;
                "Changed the view of the video track"
            }
            Cut::Add(ref shot) => {
                video.clips.push(shot.clone());
                "Video imported"
            }
            Cut::NewTrack(_) | Cut::Main(_) | Cut::Lane(..) | Cut::Remove => {
                return Err("choose a video track first".into());
            }
        };
        video.validate()?;
        Ok(said)
    }
}
impl Session {
    /// The first video clip that runs at another pace than the timecode counts.
    pub fn uneven_video(&self) -> Option<&Shot> {
        let own = self.timecode.rate.pace();
        let video = self.video.as_ref()?;
        let same =
            |p: Pace| u64::from(p[0]) * u64::from(own[1]) == u64::from(own[0]) * u64::from(p[1]);
        video
            .clips
            .iter()
            .find(|c| c.timing.is_some() || !same(c.pace))
    }
}
/// Where the movie of a clip is: where it was, or beside the session.
pub fn movie_file(media: &Path, session: &Path) -> PathBuf {
    if media.starts_with(crate::shared::MOVIES)
        && let Some(folder) = session.parent()
    {
        return folder.join(media);
    }
    let beside = || Some(session.parent()?.join(media.file_name()?));
    match media.is_file() {
        true => media.into(),
        false => beside().filter(|p| p.is_file()).unwrap_or(media.into()),
    }
}
impl Rate {
    /// Its frames in so many seconds.
    pub fn pace(self) -> Pace {
        let hour = self.sample_of(3_600 * u64::from(self.count()), 1_000);
        match hour > 3_600_000 {
            true => [self.count() * 1_000, 1_001],
            false => [self.count(), 1],
        }
    }
}
