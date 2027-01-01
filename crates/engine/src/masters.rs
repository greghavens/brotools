//! Master Fader tracks. Each sets the level of one path, which is the stereo master, an
//! output or a bus, and has its inserts behind the fader. While the session plays it is a
//! strip ahead of that path, and all that plays or sends into the path goes through it.
//! Without one a path plays all that gets there as it is.
use super::*;
use std::borrow::Cow;

/// The path of a Master Fader. One that is not here, has other channels or has another
/// Master Fader ahead of this one in the session is as good as none.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MasterPath {
    #[default]
    Nothing,
    /// The stereo master.
    Main,
    /// An output or a bus by this name.
    To(String),
}
impl MasterPath {
    /// What tracks have as their output that play there.
    fn output(&self) -> Option<Option<&str>> {
        match self {
            Self::Nothing => None,
            Self::Main => Some(None),
            Self::To(name) => Some(Some(name)),
        }
    }
    pub fn name(&self) -> &str {
        match self {
            Self::Nothing => "No output",
            Self::Main => "Master",
            Self::To(name) => name,
        }
    }
    /// The output or the bus that it needs.
    pub(super) fn bus(&self) -> Option<&String> {
        match self {
            Self::To(name) => Some(name),
            _ => None,
        }
    }
    pub(super) fn name_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::To(name) => Some(name),
            _ => None,
        }
    }
}
/// What makes a track a Master Fader. Its surround format is that of its routing.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct MasterFader {
    pub path: MasterPath,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mono: bool,
}
/// A path that a Master Fader can have.
#[derive(Clone, Debug)]
pub struct MasterWay {
    pub path: MasterPath,
    format: Format,
    /// One is for it already.
    pub led: bool,
}
impl MasterWay {
    /// Whether it has the channels of this Master Fader.
    pub fn fits(&self, track: &Track) -> bool {
        let own = track.routing.master.as_ref();
        own.is_some_and(|m| (m.mono, track.routing.wide) == self.format)
    }
}
/// How many channels a path has: one, two, or those of a layout.
type Format = (bool, Option<Layout>);

impl Track {
    /// A Master Fader without a path.
    pub fn master_fader(name: &str, mono: bool, wide: Option<Layout>) -> Self {
        let mut track = Self::blank(name);
        track.routing.wide = wide;
        track.routing.master = Some(MasterFader {
            mono,
            ..Default::default()
        });
        track
    }
    pub fn is_master(&self) -> bool {
        self.routing.master.is_some()
    }
    /// A Master Fader has no mute. Whatever put one there, be it a group, a folder or a
    /// VCA master, it goes once all of them are together.
    pub(super) fn stay_open(&mut self) {
        if self.is_master() || self.routing.behind {
            (self.mute, self.mute_points) = (false, Default::default());
        }
    }
    /// Its place is behind all others of its path, so nothing of it goes on a track.
    pub(super) fn check_not_master(&self, what: &str) -> Result<()> {
        match self.is_master() {
            true => Err(format!("{} is a Master Fader, which cannot be {what}", self.name).into()),
            false => Ok(()),
        }
    }
    /// It has nothing but its fader and its inserts.
    pub(super) fn check_master(&self) -> Result<()> {
        let bare = Self {
            name: String::new(),
            routing: Routing {
                master: None,
                wide: None,
                ..self.routing.clone()
            },
            ..self.clone()
        };
        let holds = !bare.clips.is_empty() || bare.midi.is_some() || bare.take.is_some();
        if self.is_master() && (holds || !bare.routing.direct() || bare.is_around()) {
            return Err(format!("{} cannot hold audio", self.name).into());
        }
        Ok(())
    }
}
impl Session {
    fn format_of(&self, path: &MasterPath) -> Option<Format> {
        match path {
            MasterPath::Nothing => None,
            MasterPath::Main => Some((false, None)),
            MasterPath::To(name) => {
                let mut outputs = self.outputs.iter().filter(|o| o.name == *name);
                let output = outputs
                    .next()
                    .map(|o| (!o.stereo && o.wide.is_none(), o.wide));
                let bus = |t: &&Track| t.routing.auxiliary && t.name == *name;
                let bus = self.tracks.iter().find(bus);
                let bus = bus.map(|t| (surround::is_mono(t), t.routing.wide));
                output.or(bus)
            }
        }
    }
    /// The Master Fader in charge of this path, whether it is active or not.
    pub fn master_of(&self, path: &MasterPath) -> Option<usize> {
        let format = self.format_of(path)?;
        let own = |t: &Track| {
            let master = t.routing.master.as_ref();
            master.is_some_and(|m| m.path == *path && (m.mono, t.routing.wide) == format)
        };
        self.tracks.iter().position(own)
    }
    /// At the end of an edit: a Master Fader whose path is gone or has other channels has
    /// none any more, so that it never gets another path that comes by the same name.
    pub fn end_masters(&mut self) {
        let all = self.tracks.iter().enumerate();
        let idle = all.filter_map(|(i, t)| {
            let path = &t.routing.master.as_ref()?.path;
            (self.master_of(path) != Some(i)).then_some(i)
        });
        for i in idle.collect::<Vec<_>>() {
            if let Some(master) = &mut self.tracks[i].routing.master {
                master.path = MasterPath::Nothing;
            }
        }
    }
    /// The stereo master, all outputs and all buses.
    pub fn master_ways(&self) -> Vec<MasterWay> {
        let outputs = self.outputs.iter().map(|o| &o.name);
        let buses = self.tracks.iter().filter(|t| t.routing.auxiliary);
        let named = outputs.chain(buses.map(|t| &t.name));
        let all = named.map(|n| MasterPath::To(n.clone()));
        let all = std::iter::once(MasterPath::Main).chain(all);
        let way = |path: MasterPath| {
            Some(MasterWay {
                format: self.format_of(&path)?,
                led: self.master_of(&path).is_some(),
                path,
            })
        };
        all.filter_map(way).collect()
    }
    /// Gives a Master Fader its path, or none.
    pub fn set_master_path(&mut self, track: usize, path: MasterPath) -> Result<()> {
        self.staged(|doc| {
            doc.lead_path(track, path)?;
            doc.check_mix()
        })
    }
    /// The same as a part of another edit. Without success nothing changes.
    pub(super) fn lead_path(&mut self, track: usize, path: MasterPath) -> Result<()> {
        let own = self.tracks.get(track).ok_or("choose a track")?;
        let name = path.name();
        if let Some(has) = self.master_of(&path).filter(|has| *has != track) {
            let has = &self.tracks[has].name;
            return Err(format!("{has} is the Master Fader of {name} already").into());
        }
        let ways = self.master_ways();
        let fits = ways.iter().any(|w| w.path == path && w.fits(own));
        if path != MasterPath::Nothing && !fits {
            return Err(format!("{name} has other channels than the Master Fader").into());
        }
        let own = &mut self.tracks[track].routing.master;
        own.as_mut().ok_or("choose a Master Fader")?.path = path;
        Ok(())
    }
    /// The tracks as they play with each Master Fader ahead of its path. Afterwards they
    /// are strips like those of buses.
    pub(super) fn led_paths(doc: Cow<'_, Self>) -> Cow<'_, Self> {
        if !doc.tracks.iter().any(Track::is_master) {
            return doc;
        }
        let mut doc = doc.into_owned();
        let places = 0..doc.tracks.len();
        let ways = places.filter_map(|i| {
            let path = &doc.tracks[i].routing.master.as_ref()?.path;
            let leads = doc.is_active(i) && doc.master_of(path) == Some(i);
            let to = path.output().filter(|_| leads);
            Some((i, to.map(|to| to.map(str::to_owned))))
        });
        for (i, to) in ways.collect::<Vec<_>>() {
            let own = &mut doc.tracks[i];
            (own.pan, own.balance, own.pan_points) = (None, 0., Default::default());
            (own.routing.master, own.input) = (None, None);
            let Some(to) = to else {
                // Its plug-ins rest as well.
                (own.mute, own.routing.wide) = (true, None);
                own.inserts.clear();
                continue;
            };
            let taken = |name: &str| {
                let mut outputs = doc.outputs.iter();
                doc.tracks.iter().any(|t| t.name == name) || outputs.any(|o| o.name == name)
            };
            let names = (1..).map(|n| format!("Master Fader · {n}"));
            let name = names.into_iter().find(|n| !taken(n)).unwrap_or_default();
            for t in &mut doc.tracks {
                if t.routing.output == to && t.routing.exit.is_none() {
                    t.routing.output = Some(name.clone());
                }
                for send in &mut t.routing.sends {
                    if Some(&send.bus) == to.as_ref() {
                        send.bus.clone_from(&name);
                    }
                }
            }
            let own = &mut doc.tracks[i];
            own.name = name;
            (own.routing.auxiliary, own.routing.behind) = (true, true);
            own.stay_open();
            own.routing.output = to;
        }
        Cow::Owned(doc)
    }
}
