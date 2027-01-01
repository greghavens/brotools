//! Driver-native capture mixer levels. No playback, power or switch controls.
use crate::clock_source::card;
use alsa::{
    Ctl, Mixer,
    mixer::{Selem, SelemChannelId as Channel, SelemId},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    endpoint: String,
    identity: String,
    name: String,
    index: u32,
    bounds: (i64, i64),
    values: Vec<(Channel, i64)>,
}
impl Level {
    pub fn label(&self) -> String {
        format!("{} #{} · {} ch", self.name, self.index, self.values.len())
    }
    pub fn value(&self) -> i64 {
        self.values[0].1
    }
    pub fn bounds(&self) -> std::ops::RangeInclusive<i64> {
        self.bounds.0..=self.bounds.1
    }
    fn read(endpoint: &str, mixer: &Mixer) -> Result<Vec<Self>> {
        let name = card(endpoint).ok_or("choose a named ALSA card")?;
        let info = Ctl::new(&format!("hw:{name}"), true)?.card_info()?;
        let identity = format!("{} {}", info.get_id()?, info.get_longname()?);
        let mut levels = Vec::new();
        for control in mixer.iter().filter_map(Selem::new) {
            if !control.has_capture_volume()
                || control.has_playback_volume()
                || control.is_enumerated()
            {
                continue;
            }
            let id = control.get_id();
            let label = id.get_name()?;
            let bounds = control.get_capture_volume_range();
            if bounds.0 >= bounds.1
                || i32::try_from(bounds.0).is_err()
                || i32::try_from(bounds.1).is_err()
            {
                continue;
            }
            let mut values = Vec::new();
            for &ch in Channel::all() {
                if !matches!(ch, Channel::Unknown | Channel::Last)
                    && control.has_capture_channel(ch)
                {
                    values.push((ch, control.get_capture_volume(ch)?));
                }
            }
            let Some(&(_, v)) = values.first() else {
                continue;
            };
            // A single group slider must never collapse a pre-existing balance.
            if values.iter().any(|&(_, x)| x != v) || !(bounds.0..=bounds.1).contains(&v) {
                continue;
            }
            levels.push(Self {
                endpoint: endpoint.into(),
                identity: identity.clone(),
                name: label.into(),
                index: id.get_index(),
                bounds,
                values,
            });
        }
        Ok(levels)
    }
    pub fn query(endpoint: &str) -> Result<Vec<Self>> {
        let name = card(endpoint).ok_or("choose a named ALSA card")?;
        Self::read(endpoint, &Mixer::new(&format!("hw:{name}"), true)?)
    }
    fn validate(&self, current: &[Self], next: i64) -> Result<()> {
        if !self.bounds().contains(&next) {
            return Err("capture level outside driver range".into());
        }
        let mut matching = current
            .iter()
            .filter(|v| v.name == self.name && v.index == self.index);
        if matching.next() != Some(self) || matching.next().is_some() {
            return Err("capture level or device changed, read again".into());
        }
        Ok(())
    }
    pub fn apply(&self, next: i64) -> Result<Vec<Self>> {
        let endpoint = &self.endpoint;
        let name = card(endpoint).ok_or("choose a named ALSA card")?;
        let mixer = Mixer::new(&format!("hw:{name}"), true)?;
        let before = Self::read(endpoint, &mixer)?;
        self.validate(&before, next)?;
        let control = mixer
            .find_selem(&SelemId::new(&self.name, self.index))
            .ok_or("capture control unavailable")?;
        control.set_capture_volume_all(next)?;
        let after = Self::query(endpoint)?;
        let mut expected = self.clone();
        for (_, value) in &mut expected.values {
            *value = next;
        }
        expected
            .validate(&after, next)
            .map_err(|_| "capture change not confirmed, check the interface")?;
        Ok(after)
    }
}

#[test]
fn capture_levels_require_one_unchanged_driver_control() {
    let level = Level {
        endpoint: "alsa:hw:CARD=Box".into(),
        identity: "Box".into(),
        name: "Mic".into(),
        index: 0,
        bounds: (-12, 20),
        values: vec![(Channel::FrontLeft, 3)],
    };
    let current = std::slice::from_ref(&level);
    assert!(level.validate(current, -12).is_ok());
    assert!(level.validate(current, 21).is_err());
    assert!(level.validate(&[level.clone(), level.clone()], 4).is_err());
    let mut altered = level.clone();
    altered.values[0].1 = 5;
    assert!(level.validate(&[altered], 4).is_err());
}
