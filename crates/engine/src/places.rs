//! What memory locations recall beside their place, and window configurations. Nothing of
//! it is heard, so a session plays the same with them and without.
use super::*;
use std::{collections::BTreeSet, ops::RangeInclusive};

/// Older locations listed only hidden tracks and enabled groups. Expand them
/// before later edits can add tracks to the session.
pub(super) fn legacy(path: &Path) -> Result<Option<Session>> {
    use serde_json::Value;
    #[derive(Deserialize, Default)]
    #[serde(default, deny_unknown_fields)]
    struct Sets {
        edit: BTreeSet<u8>,
        mix: BTreeSet<u8>,
    }
    let mut doc: Value = serde_json::from_reader(std::io::BufReader::new(File::open(path)?))?;
    let Some(locations) = doc.get_mut("locations").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let mut old = vec![];
    for (i, l) in locations.iter_mut().enumerate() {
        let Some(g) = l.get_mut("general") else {
            continue;
        };
        let hidden = if g["hidden"].is_array() {
            Some(serde_json::from_value::<BTreeSet<String>>(
                g["hidden"].take(),
            )?)
        } else {
            None
        };
        let groups = if g["groups"].get("edit").is_some() || g["groups"].get("mix").is_some() {
            Some(serde_json::from_value::<Sets>(g["groups"].take())?)
        } else {
            None
        };
        if hidden.is_some() || groups.is_some() {
            old.push((i, hidden, groups));
        }
    }
    if old.is_empty() {
        return Ok(None);
    }
    let mut session: Session = serde_json::from_value(doc)?;
    for (i, hidden, groups) in old {
        let g = &mut session.locations[i].general;
        if let Some(names) = hidden {
            g.hidden = Some(
                session
                    .tracks
                    .iter()
                    .filter(|t| !t.props.aside)
                    .map(|t| (t.name.clone(), names.contains(&t.name)))
                    .collect(),
            );
        }
        if let Some(on) = groups {
            g.groups = Some(
                session
                    .grouping
                    .groups
                    .iter()
                    .map(|g| g.id)
                    .chain([0])
                    .map(|id| (id, [on.edit.contains(&id), on.mix.contains(&id)]))
                    .collect(),
            );
        }
    }
    Ok(Some(session))
}
/// Most window configurations of a session.
pub const MOST_CONFIGURATIONS: u8 = 99;
/// How high a track can be drawn.
pub const HEIGHTS: RangeInclusive<f32> = 8. ..=4_096.;
/// A pre-roll or a post-roll is no longer than a day.
const DAY: u64 = 86_400;
/// Far beyond what any window can show.
const SPREAD: RangeInclusive<f64> = 1e-6..=1e15;
const TALL: RangeInclusive<f32> = 1e-3..=1e3;

/// The general properties of a memory location. Those that are missing stay as they are
/// when it is recalled.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    /// It recalls no place, only the rest of this.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub timeless: bool,
    /// Optional local display scope. Follows track names like stored heights.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker_folder: Option<String>,
    /// A marker drawn only on this track, not on the session ruler.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker_track: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<Zoom>,
    /// Frames before and after.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rolls: Option<[u64; 2]>,
    /// Which of the tracks that were there do not show, by their names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<BTreeMap<String, bool>>,
    /// The heights of tracks by their names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heights: Option<BTreeMap<String, f32>>,
    /// Whether the groups that were there are on for editing and for mixing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<Enabled>,
    /// The number of a window configuration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows: Option<u8>,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Zoom {
    /// Frames to a point of the screen.
    pub frames: f64,
    /// How much the waveforms are drawn out.
    pub tall: f32,
}
/// By the numbers of the groups.
pub type Enabled = BTreeMap<u8, [bool; 2]>;
impl General {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    pub(super) fn valid(&self) -> bool {
        let fits = |z: Zoom| SPREAD.contains(&z.frames) && TALL.contains(&z.tall);
        let mut high = self.heights.iter().flat_map(|h| h.values());
        let window = self
            .windows
            .iter()
            .all(|n| (1..=MOST_CONFIGURATIONS).contains(n));
        !(self.marker_folder.is_some() && self.marker_track.is_some())
            && self.zoom.is_none_or(fits)
            && high.all(|h| HEIGHTS.contains(h))
            && window
    }
    pub(super) fn fits(&self, rate: u32) -> bool {
        let most = DAY * u64::from(rate);
        self.rolls.iter().flatten().all(|r| *r <= most)
    }
    /// Tracks have other names now, or are gone where there is none.
    pub(super) fn rename(&mut self, new: impl Fn(&str) -> Option<String>) {
        fn named<T>(all: &mut BTreeMap<String, T>, new: impl Fn(&str) -> Option<String>) {
            let old = std::mem::take(all).into_iter();
            *all = old.filter_map(|(n, v)| Some((new(&n)?, v))).collect();
        }
        self.marker_folder = self.marker_folder.as_deref().and_then(&new);
        self.marker_track = self.marker_track.as_deref().and_then(&new);
        self.hidden.iter_mut().for_each(|all| named(all, &new));
        self.heights.iter_mut().for_each(|all| named(all, &new));
    }
    /// As others get it in a shared session: without what it says about the tracks, groups
    /// and windows of this one.
    pub(super) fn bare(&self) -> Self {
        Self {
            timeless: self.timeless,
            zoom: self.zoom,
            rolls: self.rolls,
            ..Default::default()
        }
    }
}

/// Which windows are open and where, and what they show. Each part is left as it is where
/// it is missing.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    /// 1 to 99.
    pub number: u8,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comments: String,
    /// What each part has, by its name. Only the program with the windows knows more.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<String, serde_json::Value>,
}
impl Configuration {
    pub(super) fn validate(all: &[Self]) -> Result<()> {
        let mut numbers = BTreeSet::new();
        for one in all {
            let known = (1..=MOST_CONFIGURATIONS).contains(&one.number);
            if !known || one.name.trim().is_empty() || !numbers.insert(one.number) {
                let name = &one.name;
                return Err(
                    format!("window configuration {} ({name}) is invalid", one.number).into(),
                );
            }
        }
        Ok(())
    }
}
impl Session {
    /// Which of the groups are on now, and of the tracks hidden.
    pub fn general_now(&self) -> General {
        let ids = self.grouping.groups.iter().map(|g| g.id).chain([0]);
        let groups = ids.filter_map(|id| self.group(id));
        let tracks = self.tracks.iter().filter(|t| !t.props.aside);
        General {
            hidden: Some(tracks.map(|t| (t.name.clone(), t.props.hidden)).collect()),
            groups: Some(groups.map(|g| (g.id, [g.edit_on, g.mix_on])).collect()),
            ..Default::default()
        }
    }
    /// Hides or shows the tracks and switches the groups that this knows. Others stay.
    pub fn recall_general(&mut self, general: &General) -> Result<()> {
        for t in self.tracks.iter_mut().filter(|t| !t.props.aside) {
            let own = general.hidden.as_ref().and_then(|h| h.get(&t.name));
            t.props.hidden = own.copied().unwrap_or(t.props.hidden);
        }
        for (&id, on) in general.groups.iter().flatten() {
            let now = self.group(id).map(|g| [g.edit_on, g.mix_on]);
            if now.is_some_and(|now| now != *on) {
                self.switch_group(id, Some(on[0]), Some(on[1]))?;
            }
        }
        Ok(())
    }
    /// Memory locations go on knowing tracks that got these names, all at once.
    pub(super) fn carry_names(&mut self, new: &BTreeMap<String, String>) {
        for place in &mut self.locations {
            let now = |n: &str| Some(new.get(n).cloned().unwrap_or_else(|| n.into()));
            place.general.rename(now);
        }
    }
    /// Puts a window configuration in its place. Memory locations that had the `old` one
    /// have this from now on.
    pub fn put_configuration(&mut self, new: Configuration, old: Option<u8>) -> Result<()> {
        let mut all = self.grouping.configurations.clone();
        all.retain(|c| c.number != new.number && Some(c.number) != old);
        let own = self.locations.iter_mut().map(|l| &mut l.general.windows);
        let number = new.number;
        all.push(new);
        all.sort_by_key(|c| c.number);
        Configuration::validate(&all)?;
        for windows in own.filter(|w| w.is_some() && **w == old) {
            *windows = Some(number);
        }
        self.grouping.configurations = all;
        Ok(())
    }
    /// Takes the others away, also out of memory locations.
    pub fn keep_configurations(&mut self, keep: impl Fn(u8) -> bool) {
        let all = &mut self.grouping.configurations;
        all.retain(|c| keep(c.number));
        for place in &mut self.locations {
            let windows = &mut place.general.windows;
            windows.take_if(|n| !all.iter().any(|c| c.number == *n));
        }
    }
    /// At the end of an edit: memory locations forget tracks and groups that are gone, so
    /// that others that come by the same name or number are left alone.
    pub(super) fn end_views(&mut self) {
        let own = self.locations.iter().filter(|l| !l.general.is_plain());
        if own.count() == 0 {
            return;
        }
        let folders = self
            .tracks
            .iter()
            .filter(|t| t.props.folder.is_some())
            .map(|t| t.name.as_str())
            .collect::<BTreeSet<_>>();
        let names = self.tracks.iter().filter(|t| !t.props.aside);
        let names = names.map(|t| t.name.clone());
        let names = names.collect::<BTreeSet<_>>();
        let ids = self.grouping.groups.iter().map(|g| g.id).chain([0]);
        let ids = ids.collect::<BTreeSet<_>>();
        for general in self.locations.iter_mut().map(|l| &mut l.general) {
            general.rename(|n| names.contains(n).then(|| n.to_owned()));
            general
                .marker_folder
                .take_if(|n| !folders.contains(n.as_str()));
            if let Some(on) = &mut general.groups {
                on.retain(|id, _| ids.contains(id));
            }
        }
    }
}
