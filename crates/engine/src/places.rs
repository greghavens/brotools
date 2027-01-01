//! What memory locations recall beside their place, and window configurations. Nothing of
//! it is heard, so a session plays the same with them and without.
use super::*;
use std::collections::BTreeSet;

/// Most window configurations of a session.
pub const MOST_CONFIGURATIONS: u8 = 99;

/// The general properties of a memory location. Those that are missing stay as they are
/// when it is recalled.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    /// It recalls no place, only the rest of this.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub timeless: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<Zoom>,
    /// Frames before and after.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rolls: Option<[u64; 2]>,
    /// The names of the tracks that do not show.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<BTreeSet<String>>,
    /// The heights of tracks by their names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heights: Option<BTreeMap<String, f32>>,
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
/// The groups that are on, by their numbers.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Enabled {
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub edit: BTreeSet<u8>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub mix: BTreeSet<u8>,
}
impl General {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    pub(super) fn valid(&self) -> bool {
        let zoom = self.zoom.is_none_or(|z| z.frames > 0. && z.tall > 0.);
        let finite = |z: Zoom| z.frames.is_finite() && z.tall.is_finite();
        let mut high = self.heights.iter().flat_map(|h| h.values());
        zoom && self.zoom.is_none_or(finite) && high.all(|h| h.is_finite() && *h > 0.)
    }
    /// Tracks have other names now, or are gone where there is none.
    pub(super) fn rename(&mut self, new: impl Fn(&str) -> Option<String>) {
        if let Some(hidden) = &mut self.hidden {
            *hidden = hidden.iter().filter_map(|n| new(n)).collect();
        }
        if let Some(heights) = &mut self.heights {
            let all = std::mem::take(heights).into_iter();
            *heights = all.filter_map(|(n, h)| Some((new(&n)?, h))).collect();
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
    /// What is switched on now of the groups.
    pub fn enabled_groups(&self) -> Enabled {
        let all = || self.grouping.groups.iter();
        Enabled {
            edit: all().filter(|g| g.edit_on).map(|g| g.id).collect(),
            mix: all().filter(|g| g.mix_on).map(|g| g.id).collect(),
        }
    }
    /// Switches these groups on and all others off.
    pub fn enable_groups(&mut self, on: &Enabled) -> Result<()> {
        let all = self.grouping.groups.iter().map(|g| g.id);
        let all = all.chain(on.edit.iter().chain(&on.mix).copied());
        for id in all.collect::<BTreeSet<_>>() {
            if self.group(id).is_some() {
                let wanted = [&on.edit, &on.mix].map(|s| s.contains(&id));
                self.switch_group(id, Some(wanted[0]), Some(wanted[1]))?;
            }
        }
        Ok(())
    }
    /// At the end of an edit: memory locations forget tracks and groups that are gone, so
    /// that others that come by the same name or number are left alone.
    pub(super) fn end_views(&mut self) {
        let own = self.locations.iter().filter(|l| !l.general.is_plain());
        if own.count() == 0 {
            return;
        }
        let names = self.tracks.iter().map(|t| t.name.clone());
        let names = names.collect::<BTreeSet<_>>();
        let ids = self.grouping.groups.iter().map(|g| g.id).chain([0]);
        let ids = ids.collect::<BTreeSet<_>>();
        for general in self.locations.iter_mut().map(|l| &mut l.general) {
            general.rename(|n| names.contains(n).then(|| n.to_owned()));
            if let Some(on) = &mut general.groups {
                on.edit.retain(|id| ids.contains(id));
                on.mix.retain(|id| ids.contains(id));
            }
        }
    }
    /// Hides these tracks and shows all others.
    pub fn hide_named(&mut self, names: &BTreeSet<String>) {
        for t in self.tracks.iter_mut().filter(|t| !t.props.aside) {
            t.props.hidden = names.contains(&t.name);
        }
    }
}
