//! Edit and mix groups, and the VCA masters that control mix groups. Tracks
//! carry the numbers of their groups, so copies and moves need no upkeep.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// What the tracks of a mix group share. Inserts and sends count from zero.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Attribute {
    Volume,
    Mute,
    Pan,
    Solo,
    Record,
    Input,
    AutomationMode,
    Plugin(u8),
    Bypass(u8),
    SendLevel(u8),
    SendPan(u8),
    SendMute(u8),
}
impl Attribute {
    /// VCA masters look after these.
    fn is_led(self) -> bool {
        matches!(
            self,
            Self::Volume | Self::Mute | Self::Solo | Self::Record | Self::Input
        )
    }
}
/// A fader or knob that keeps its distance to the others of its group.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Volume,
    /// The left or only knob, or the balance.
    Left,
    Right,
    SendLevel(u8),
    SendLeft(u8),
    SendRight(u8),
}
impl Control {
    pub fn attribute(self) -> Attribute {
        match self {
            Self::Volume => Attribute::Volume,
            Self::Left | Self::Right => Attribute::Pan,
            Self::SendLevel(n) => Attribute::SendLevel(n),
            Self::SendLeft(n) | Self::SendRight(n) => Attribute::SendPan(n),
        }
    }
    fn is_level(self) -> bool {
        matches!(self, Self::Volume | Self::SendLevel(_))
    }
    fn ends(self) -> (f32, f32) {
        if self.is_level() {
            (0., automation::MAX_GAIN)
        } else {
            (-1., 1.)
        }
    }
    /// It is a pan that automation moves, so that no hand should. Levels can be
    /// set below their automation.
    fn is_led(self, track: &Track) -> bool {
        match self {
            Self::Volume | Self::SendLevel(_) => false,
            Self::Left => track.moving_sides()[0],
            Self::Right => track.moving_sides()[1],
            Self::SendLeft(n) | Self::SendRight(n) => {
                let send = track.routing.sends.get(usize::from(n));
                let side = usize::from(self == Self::SendRight(n));
                send.is_some_and(|s| s.moving_sides()[side])
            }
        }
    }
    /// The control as it is now, which rests elsewhere without automation.
    fn of(self, track: &mut Track) -> Option<&mut f32> {
        let bare = track.is_control();
        let still = track.props.automation.still.as_mut();
        let (gain, pan) = match still {
            Some(still) => (&mut still.gain, &mut still.pan),
            None => (&mut track.gain, &mut track.pan),
        };
        match self {
            Self::Volume => return Some(gain),
            Self::Left | Self::Right if bare => return None,
            Self::Left => {
                let balance = &mut track.balance;
                return Some(pan.as_mut().map_or(balance, |p| &mut p.left));
            }
            Self::Right => return pan.as_mut()?.right.as_mut(),
            _ => {}
        }
        let (Self::SendLevel(n) | Self::SendLeft(n) | Self::SendRight(n)) = self else {
            return None;
        };
        let send = track.routing.sends.get_mut(usize::from(n))?;
        let (gain, pan) = match &mut send.still {
            Some(still) => (&mut still.gain, &mut still.pan),
            None => (&mut send.gain, &mut send.pan),
        };
        match self {
            Self::SendLevel(_) => Some(gain),
            Self::SendLeft(_) => Some(&mut pan.as_mut()?.left),
            _ => pan.as_mut()?.right.as_mut(),
        }
    }
    /// The same control after its send went to the slot that `place` tells.
    pub(super) fn moved(self, place: impl Fn(u8) -> Option<u8>) -> Option<Self> {
        Some(match self {
            Self::SendLevel(n) => Self::SendLevel(place(n)?),
            Self::SendLeft(n) => Self::SendLeft(place(n)?),
            Self::SendRight(n) => Self::SendRight(place(n)?),
            own => own,
        })
    }
}
impl Track {
    /// Takes sends away. Those that stay move up, with their group offsets.
    pub fn keep_sends(&mut self, mut keep: impl FnMut(&Send) -> bool) {
        let mut slots = vec![];
        // No control reaches a send beyond these.
        let mut next = 0..=u8::MAX;
        self.routing.sends.retain(|send| {
            let kept = keep(send);
            slots.push(if kept { next.next() } else { None });
            kept
        });
        let place = |n: u8| slots.get(usize::from(n)).copied().flatten();
        let old = std::mem::take(&mut self.props.over);
        let moved = |(control, to): (Control, f32)| Some((control.moved(place)?, to));
        self.props.over = old.into_iter().filter_map(moved).collect();
    }
    pub fn remove_send(&mut self, slot: usize) {
        let mut at = 0..;
        self.keep_sends(|_| at.next() != Some(slot));
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Group {
    /// 1 to 104 for a to z, 2a to 2z and so on. Zero holds every track.
    pub id: u8,
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mix: bool,
    /// Switched on for editing and for mixing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit_on: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mix_on: bool,
    /// Its own attributes. Without them it follows the global ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<BTreeSet<Attribute>>,
}
const LAST: u8 = 104;
impl Group {
    /// An edit and mix group, switched on.
    pub fn new(id: u8, name: &str) -> Self {
        Self {
            id,
            name: name.into(),
            edit: true,
            mix: true,
            edit_on: true,
            mix_on: true,
            attributes: None,
        }
    }
    fn all() -> Self {
        Self {
            edit_on: false,
            mix_on: false,
            ..Self::new(0, "All")
        }
    }
    /// The letter in front of the name.
    pub fn letter(&self) -> String {
        let Some(n) = self.id.checked_sub(1) else {
            return "!".into();
        };
        let letter = char::from(b'a' + n % 26);
        match n / 26 {
            0 => letter.into(),
            bank => format!("{}{letter}", bank + 1),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Grouping {
    #[serde(skip_serializing_if = "crate::saturation::Master::is_plain")]
    pub saturation: crate::saturation::Master,
    /// By number. The All group is listed once it was changed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    pub globals: BTreeSet<Attribute>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub suspended: bool,
    /// Members of a VCA master also follow their group. Off is the standard.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub led_follow: bool,
    /// What Solo buttons do, and the AFL/PFL path.
    #[serde(skip_serializing_if = "is_unused")]
    pub listen: Listen,
    /// Preview audio uses the master when no dedicated output is selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audition: Option<String>,
    /// Delay Compensation is off.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub uncompensated: bool,
    /// Others work on this session too, by way of a folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<shared::Member>,
    /// What the pages of the score say, and how large they are.
    #[serde(skip_serializing_if = "notation::ScoreSetup::is_plain")]
    pub score: notation::ScoreSetup,
    /// What gives tracks and clips their colors.
    #[serde(skip_serializing_if = "Coding::is_plain")]
    pub coding: Coding,
    /// Inputs with names, and the paths of hardware inserts.
    #[serde(skip_serializing_if = "Hardware::is_plain")]
    pub hardware: Hardware,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beat_collection: Option<Arc<BeatCollection>>,
    /// Window configurations, by number.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub configurations: Vec<Configuration>,
    /// Free-form notes for this version of the session.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub project_notes: Arc<str>,
    /// Position and pace of the Feet+Frames ruler.
    #[serde(skip_serializing_if = "crate::timecode::Film::is_plain")]
    pub film: crate::timecode::Film,
    #[serde(skip_serializing_if = "crate::midi::ManualTempo::is_plain")]
    pub manual_tempo: crate::midi::ManualTempo,
    /// Tick pairs of consecutive tempo events joined by linear BPM.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tempo_links: Vec<[u64; 2]>,
}
/// What colors a track that was given none by hand.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrackCoding {
    None,
    #[default]
    Tracks,
    Groups,
    Kind,
}
/// The same for a clip.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ClipCoding {
    None,
    Tracks,
    Groups,
    /// As its track, also where that was given a color by hand.
    #[default]
    Track,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Coding {
    pub tracks: TrackCoding,
    pub clips: ClipCoding,
}
impl Coding {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}
fn is_unused(listen: &Listen) -> bool {
    *listen == Listen::default()
}
impl Default for Grouping {
    fn default() -> Self {
        use Attribute::*;
        Self {
            saturation: Default::default(),
            groups: vec![],
            globals: BTreeSet::from([Volume, Mute, Solo, AutomationMode]),
            suspended: false,
            led_follow: false,
            listen: Listen::default(),
            audition: None,
            uncompensated: false,
            shared: None,
            score: Default::default(),
            coding: Coding::default(),
            hardware: Hardware::default(),
            beat_collection: None,
            project_notes: Default::default(),
            film: Default::default(),
            manual_tempo: Default::default(),
            tempo_links: vec![],
            configurations: vec![],
        }
    }
}
impl Grouping {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    /// Without what only colors tracks and clips, and without windows.
    pub fn uncolored(&self) -> Self {
        Self {
            coding: Coding::default(),
            configurations: vec![],
            ..self.clone()
        }
    }
    pub(super) fn validate(&self) -> Result<()> {
        if let Some(saved) = &self.beat_collection {
            saved.validate()?;
        }
        self.saturation.validate()?;
        self.manual_tempo.validate()?;
        if self.film.rate.drops() {
            return Err("Feet+Frames needs a continuous count of film frames".into());
        }
        self.hardware.validate()?;
        Configuration::validate(&self.configurations)?;
        let ordered = self.groups.windows(2).all(|w| w[0].id < w[1].id);
        let fits = |g: &Group| {
            let named = !g.name.trim().is_empty();
            // Only what a group is for can be switched on.
            let stray = g.edit_on && !g.edit || g.mix_on && !g.mix;
            g.id <= LAST && named && (g.edit || g.mix) && !stray
        };
        match self.groups.iter().find(|g| !fits(g)) {
            Some(g) => Err(format!("group {:?} is invalid", g.name).into()),
            None if !ordered => Err("two groups share a letter".into()),
            None => Ok(()),
        }
    }
}

impl Session {
    /// A group by number. The All group always exists.
    pub fn group(&self, id: u8) -> Option<Group> {
        let found = self.grouping.groups.iter().find(|g| g.id == id).cloned();
        found.or_else(|| (id == 0).then(Group::all))
    }
    pub(super) fn has_group(&self, id: u8) -> bool {
        self.grouping.groups.iter().any(|g| g.id == id)
    }
    pub fn group_members(&self, id: u8) -> BTreeSet<usize> {
        let all = self.tracks.iter().enumerate();
        let all = all.filter(|(_, t)| !t.props.aside);
        all.filter(|(_, t)| id == 0 || t.props.groups.contains(&id))
            .map(|(i, _)| i)
            .collect()
    }
    /// The number a new group gets.
    pub fn free_group(&self) -> Option<u8> {
        (1..=LAST).find(|&id| !self.has_group(id))
    }

    /// Create a group or replace the one with this number. Tracks that leave a
    /// VCA master keep its level with `coalesce`.
    pub fn put_group(
        &mut self,
        group: Group,
        tracks: &BTreeSet<usize>,
        vca: Option<usize>,
        coalesce: bool,
    ) -> Result<()> {
        self.staged(|doc| {
            let id = group.id;
            let mut members = BTreeSet::new();
            if id == 0 {
                if vca.is_some() {
                    return Err("the All group cannot have a VCA master".into());
                }
            } else if !tracks.is_empty() {
                members = doc.strips(tracks)?;
            }
            doc.detach(coalesce, &BTreeSet::new(), |doc| {
                let list = &mut doc.grouping.groups;
                let at = list.partition_point(|g| g.id < id);
                if list.get(at).is_some_and(|g| g.id == id) {
                    list[at] = group;
                } else {
                    list.insert(at, group);
                }
                if id == 0 {
                    return Ok(());
                }
                for (i, track) in doc.tracks.iter_mut().enumerate() {
                    if members.contains(&i) && !track.props.aside {
                        track.props.groups.insert(id);
                    } else {
                        track.props.groups.remove(&id);
                    }
                    if let Some(master) = &mut track.props.vca {
                        if vca == Some(i) {
                            master.group = Some(id);
                        } else if master.group == Some(id) {
                            master.group = None;
                        }
                    }
                }
                match vca.map(|v| doc.tracks.get(v).and_then(|t| t.props.vca)) {
                    Some(None) => Err("choose a VCA master track".into()),
                    _ => Ok(()),
                }
            })?;
            doc.check_mix()
        })
    }
    pub fn delete_groups(&mut self, ids: &BTreeSet<u8>, coalesce: bool) -> Result<()> {
        if ids.contains(&0) {
            return Err("the All group cannot be deleted".into());
        }
        if let Some(id) = ids.iter().find(|&&id| !self.has_group(id)) {
            return Err(format!("unknown group {id}").into());
        }
        self.staged(|doc| {
            let before = doc.clone();
            doc.detach(coalesce, &BTreeSet::new(), |doc| {
                doc.grouping.groups.retain(|g| !ids.contains(&g.id));
                for props in doc.tracks.iter_mut().map(|t| &mut t.props) {
                    props.groups.retain(|g| !ids.contains(g));
                    if let Some(vca) = &mut props.vca {
                        vca.group = vca.group.filter(|g| !ids.contains(g));
                    }
                }
                Ok(())
            })?;
            doc.check_less(&before)
        })
    }
    /// Switch a group on or off for editing, for mixing or for both.
    pub fn switch_group(&mut self, id: u8, edit: Option<bool>, mix: Option<bool>) -> Result<()> {
        let mut group = self.group(id).ok_or("unknown group")?;
        group.edit_on = group.edit && edit.unwrap_or(group.edit_on);
        group.mix_on = group.mix && mix.unwrap_or(group.mix_on);
        let list = &mut self.grouping.groups;
        let at = list.partition_point(|g| g.id < id);
        if list.get(at).is_some_and(|g| g.id == id) {
            list[at] = group;
        } else {
            list.insert(at, group);
        }
        Ok(())
    }

    /// The tracks an edit reaches: shown members of the edit groups that are
    /// on, and everything in folders that is not hidden.
    pub fn edit_tracks(&self, tracks: &BTreeSet<usize>) -> BTreeSet<usize> {
        let known = tracks.iter().copied().filter(|&i| i < self.tracks.len());
        let mut out = known.collect::<BTreeSet<_>>();
        if !self.grouping.suspended {
            for i in out.clone() {
                let on = self.groups_of(i).filter(|g| g.edit_on);
                let others = on.flat_map(|g| self.group_peers(&g, i));
                out.extend(others.filter(|&n| self.is_shown(n)));
            }
        }
        for i in out.clone() {
            let inside = self.members(i).into_iter();
            out.extend(inside.filter(|&n| self.is_shown(n)));
        }
        out
    }
    fn groups_of(&self, i: usize) -> impl Iterator<Item = Group> {
        let own = self.tracks[i].props.groups.iter().copied();
        own.chain([0]).filter_map(|id| self.group(id))
    }
    fn group_peers(&self, group: &Group, i: usize) -> BTreeSet<usize> {
        let mut out = self.group_members(group.id);
        if group.id == 0 {
            // All stands for all tracks of one kind.
            let kind = self.tracks[i].kind();
            out.retain(|&n| self.tracks[n].kind() == kind);
        }
        out
    }
    /// The tracks whose automation is edited with that of this one: shown members
    /// of its edit groups unless it goes `alone`, and the other side of a pair
    /// unless it is a pan.
    pub fn point_followers(&self, track: usize, what: Attribute, alone: bool) -> BTreeSet<usize> {
        let mut out = BTreeSet::from([track]);
        if track < self.tracks.len() && !self.grouping.suspended && !alone {
            let on = self.groups_of(track).filter(|g| g.edit_on);
            let others = on.flat_map(|g| self.group_peers(&g, track));
            out.extend(others.filter(|&n| self.is_shown(n)));
        }
        if !matches!(what, Attribute::Pan | Attribute::SendPan(_)) {
            out.extend(self.linked(out.iter().copied()));
        }
        out.remove(&track);
        out
    }
    /// The tracks whose control moves with that of this one, itself included.
    /// Of several mix groups the largest decides.
    pub fn followers(&self, track: usize, what: Attribute) -> BTreeSet<usize> {
        self.all_followers(&BTreeSet::from([track]), what)
    }
    /// The same for each of these tracks, all together. Looks a group up once.
    fn all_followers(&self, tracks: &BTreeSet<usize>, what: Attribute) -> BTreeSet<usize> {
        let led = |id: u8| {
            let mut all = self.tracks.iter().filter_map(|t| t.props.vca);
            all.any(|v| v.group == Some(id))
        };
        let shares = |g: &Group| {
            let own = g.attributes.as_ref().unwrap_or(&self.grouping.globals);
            let free = self.grouping.led_follow || !what.is_led() || !led(g.id);
            g.mix_on && own.contains(&what) && free
        };
        // The members of a group, or none if it does not share this. All has
        // others for each kind of track.
        let mut known = BTreeMap::<(u8, u8), Option<BTreeSet<usize>>>::new();
        let mut used = BTreeSet::new();
        let tracks = tracks.iter().filter(|&&i| i < self.tracks.len());
        let tracks = tracks.copied().collect::<BTreeSet<_>>();
        for &i in tracks.iter().filter(|_| !self.grouping.suspended) {
            let mut largest = None::<(usize, (u8, u8))>;
            for id in self.tracks[i].props.groups.iter().copied().chain([0]) {
                let kind = if id == 0 {
                    self.tracks[i].kind() as u8
                } else {
                    0
                };
                let members = known.entry((id, kind)).or_insert_with(|| {
                    let group = self.group(id).filter(shares)?;
                    Some(self.group_peers(&group, i))
                });
                let Some(count) = members.as_ref().map(BTreeSet::len) else {
                    continue;
                };
                // Of equal ones the last.
                if largest.is_none_or(|l| l.0 <= count) {
                    largest = Some((count, (id, kind)));
                }
            }
            used.extend(largest.map(|l| l.1));
        }
        let mut out = BTreeSet::new();
        for members in used.iter().filter_map(|key| known.remove(key).flatten()) {
            out.extend(members);
        }
        if what == Attribute::Record {
            out.retain(|&i| self.is_shown(i));
        }
        out.extend(tracks);
        // The two sides of a pair have knobs of their own.
        if !matches!(what, Attribute::Pan | Attribute::SendPan(_)) {
            let pairs = self.linked(out.iter().copied());
            out.extend(pairs);
        }
        out
    }
    /// The tracks that sound when this one is soloed.
    pub fn solo_reach(&self, track: usize) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        let mut open = vec![track];
        while let Some(i) = open.pop() {
            if i >= self.tracks.len() || !out.insert(i) {
                continue;
            }
            open.extend(self.sides(i));
            open.extend(self.members(i));
            if let Some(group) = self.tracks[i].props.vca.and_then(|v| v.group) {
                open.extend(self.group_members(group));
            }
        }
        out
    }

    /// Where the fader of a track stands, with what VCA masters add to it.
    pub fn fader(&self, track: usize) -> f32 {
        let own = self.tracks[track].level();
        own * self.lift(track)
    }
    fn lift(&self, track: usize) -> f32 {
        let masters = self.masters(track);
        masters.iter().map(|&m| self.tracks[m].level()).product()
    }
    /// Move a fader or knob to a value, with its group. The others keep their
    /// distance, also after one of them ran into its end. With `absolute` they
    /// all go to the same pan. Faders count from what `fader` shows.
    pub fn turn(
        &mut self,
        track: usize,
        control: Control,
        value: f32,
        absolute: bool,
    ) -> Result<()> {
        /// Faders at the bottom still know how far apart they are.
        const FLOOR: f32 = 1e-7;
        let (low, high) = control.ends();
        if !value.is_finite() {
            return Err("invalid value".into());
        }
        let mut goal = value.clamp(low, high);
        let lead = self.tracks.get_mut(track).ok_or("unknown track")?;
        let old = *control.of(lead).ok_or("this track has no such control")?;
        if control == Control::Volume {
            let lift = self.lift(track);
            if lift <= 0. {
                return Err("its VCA master is all the way down".into());
            }
            goal = (goal / lift).min(high);
        }
        for i in self.followers(track, control.attribute()) {
            let t = &mut self.tracks[i];
            if i != track && control.is_led(t) {
                continue;
            }
            let Some(at) = control.of(t).map(|v| *v) else {
                continue;
            };
            let place = t.props.over.iter().position(|(c, _)| *c == control);
            let kept = place.map(|n| t.props.over.swap_remove(n).1);
            if i == track || absolute && !control.is_level() {
                *control.of(t).ok_or("control missing")? = goal;
                continue;
            }
            // An offset counts until someone moves the control by itself.
            let end = |v: f32| match control.is_level() {
                true if v <= FLOOR => 0.,
                _ => v.clamp(low, high),
            };
            let down = |k: f32| control.is_level() && at == 0. && k < 1.;
            let from = kept.filter(|&k| end(k) == at || down(k)).unwrap_or(at);
            let to = if goal == old {
                from
            } else if control.is_level() {
                (if from == 0. { FLOOR } else { from }) * (goal.max(FLOOR) / old.max(FLOOR))
            } else {
                from + (goal - old)
            };
            // At the bottom the whole group is silent.
            let shut = control.is_level() && goal == 0.;
            let set = if shut { 0. } else { end(to) };
            *control.of(t).ok_or("control missing")? = set;
            if set != to {
                t.props.over.push((control, to));
            }
        }
        Ok(())
    }
    /// Mute a track with its group. Of several takes the chosen ones return.
    pub fn set_mute(&mut self, track: usize, on: bool) -> Result<()> {
        self.tracks.get(track).ok_or("unknown track")?;
        let own = self.sides(track);
        let shut = takes::shut(&self.tracks);
        let all = self.followers(track, Attribute::Mute).into_iter();
        let all = all.filter(|i| on || own.contains(i) || !shut[*i]);
        let mutes = all.map(|i| (i, on)).collect::<Vec<_>>();
        let own = own.into_iter().collect::<Vec<_>>();
        takes::press(&mut self.tracks, &mutes, &own);
        Ok(())
    }
    /// Mute every track, or open them with the take that each had.
    pub fn set_mutes(&mut self, on: bool) {
        takes::remember(&mut self.tracks);
        let shut = takes::shut(&self.tracks);
        let all = self.tracks.iter_mut().zip(shut);
        for (track, shut) in all.filter(|(t, _)| !t.props.aside) {
            track.mute = on || shut;
        }
    }
    /// Mute these sends of these tracks, and what their groups have in the same
    /// slots. Slots without a send stay empty.
    pub fn mute_sends(
        &mut self,
        tracks: &BTreeSet<usize>,
        slots: std::ops::Range<usize>,
        on: bool,
    ) -> Result<()> {
        if tracks.iter().any(|&i| i >= self.tracks.len()) {
            return Err("unknown track".into());
        }
        let count = |i: &usize| self.tracks[*i].routing.sends.len();
        let most = tracks.iter().map(count).max().unwrap_or(0);
        for slot in slots.start..slots.end.min(most) {
            let own = tracks.iter().copied();
            let own = own.filter(|&i| self.tracks[i].routing.sends.len() > slot);
            let own = own.collect::<BTreeSet<_>>();
            let reached = match u8::try_from(slot) {
                Ok(n) => self.all_followers(&own, Attribute::SendMute(n)),
                Err(_) => own,
            };
            for i in reached {
                if let Some(send) = self.tracks[i].routing.sends.get_mut(slot) {
                    send.mute = on;
                }
            }
        }
        Ok(())
    }
    /// Bypass an insert, and what its group has in the same slot.
    pub fn set_bypass(&mut self, track: usize, slot: usize, on: bool) -> Result<()> {
        self.staged(|doc| {
            doc.each_insert(track, slot, Attribute::Bypass, |i| i.bypass = on)?;
            doc.check_mix()
        })
    }
    /// Set a control of a plug-in, and of the same one in its group.
    pub fn set_param(&mut self, track: usize, slot: usize, id: &str, value: f32) -> Result<()> {
        if !value.is_finite() {
            return Err("invalid value".into());
        }
        let lead = self.tracks.get(track).and_then(|t| t.inserts.get(slot));
        let mut lead = lead.ok_or("no plug-in in this slot")?.clone();
        let plugin = lead.plugin.clone();
        if plugin.is_empty() {
            return Err("this plug-in is not available".into());
        }
        lead.params.insert(id.into(), value);
        lead.validate(&self.tracks[track].name)?;
        self.staged(|doc| {
            doc.each_insert(track, slot, Attribute::Plugin, |i| {
                if i.plugin == plugin {
                    i.params.insert(id.into(), value);
                    let mark = i.mark(id).map(|m| (m.into(), 1.));
                    i.params.extend(mark);
                }
            })?;
            doc.check_mix()
        })
    }
    fn each_insert(
        &mut self,
        track: usize,
        slot: usize,
        what: fn(u8) -> Attribute,
        mut set: impl FnMut(&mut plugins::Insert),
    ) -> Result<()> {
        let lead = self.tracks.get(track).ok_or("unknown track")?;
        lead.inserts.get(slot).ok_or("no plug-in in this slot")?;
        for i in self.followers(track, what(u8::try_from(slot)?)) {
            // Frozen audio already has the settings of its plug-ins.
            if i != track && self.tracks[i].holds_insert(slot) {
                continue;
            }
            if let Some(insert) = self.tracks[i].inserts.get_mut(slot) {
                set(insert);
            }
        }
        Ok(())
    }

    /// Active VCA masters whose group this track is in.
    pub(super) fn vcas(&self, i: usize) -> impl Iterator<Item = usize> {
        let groups = &self.tracks[i].props.groups;
        let all = self.tracks.iter().enumerate();
        all.filter(move |(_, t)| {
            let group = t.props.vca.and_then(|v| v.group);
            group.is_some_and(|g| groups.contains(&g))
        })
        .map(|(n, _)| n)
        .filter(|&n| self.is_active(n))
    }
    /// Every master above this track, each of them once.
    pub(super) fn masters(&self, i: usize) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        let mut open = vec![i];
        while let Some(i) = open.pop() {
            open.extend(self.vcas(i).filter(|&n| out.insert(n)));
        }
        out
    }
    /// Inactive masters count as well, since they can return.
    pub(super) fn controls_itself(&self, vca: usize) -> bool {
        let mut seen = BTreeSet::new();
        let mut open = vec![vca];
        while let Some(i) = open.pop() {
            let Some(group) = self.tracks[i].props.vca.and_then(|v| v.group) else {
                continue;
            };
            for n in self.group_members(group) {
                if n == vca {
                    return true;
                }
                if seen.insert(n) {
                    open.push(n);
                }
            }
        }
        false
    }
    /// Give a master another group, or none.
    pub fn assign_vca(&mut self, vca: usize, group: Option<u8>, coalesce: bool) -> Result<()> {
        self.staged(|doc| {
            doc.detach(coalesce, &BTreeSet::new(), |doc| {
                let track = doc.tracks.get_mut(vca).ok_or("unknown track")?;
                let master = track.props.vca.as_mut();
                master.ok_or("choose a VCA master track")?.group = group;
                Ok(())
            })?;
            doc.check_mix()
        })
    }
    /// Write the level, automation and mute of a master into its members, and
    /// set it back to unity.
    pub fn coalesce_vca(&mut self, vca: usize) -> Result<()> {
        let track = self.tracks.get(vca).ok_or("unknown track")?;
        track.props.vca.ok_or("choose a VCA master track")?;
        self.staged(|doc| {
            let before = doc.clone();
            let lost = |i| before.masters(i).contains(&vca);
            let lost = (0..doc.tracks.len()).map(|i| match lost(i) {
                true => BTreeSet::from([vca]),
                false => BTreeSet::new(),
            });
            let lost = lost.collect::<Vec<_>>();
            let track = &mut doc.tracks[vca];
            track.gain = 1.;
            track.stand(1.);
            track.set_trim_points(Default::default());
            (track.mute, track.mute_points) = (false, Default::default());
            doc.bake(&before, lost, &BTreeSet::from([vca]))?;
            doc.check_less(&before)
        })
    }
    /// Run an edit that can take tracks away from their masters. With
    /// `coalesce` they sound as before, but for those that are `gone` next. The
    /// edit moves no tracks.
    pub(super) fn detach(
        &mut self,
        coalesce: bool,
        gone: &BTreeSet<usize>,
        edit: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let before = self.clone();
        edit(self)?;
        if !coalesce {
            return Ok(());
        }
        let lost = (0..self.tracks.len()).map(|i| &before.masters(i) - &self.masters(i));
        let lost = lost.collect::<Vec<_>>();
        self.bake(&before, lost, gone)
    }
    /// Write what each track lost into it, unless a master that lost the same
    /// already passes it on. What was silent stays so. Nothing is written
    /// into the tracks of `skip`.
    fn bake(
        &mut self,
        before: &Self,
        mut lost: Vec<BTreeSet<usize>>,
        skip: &BTreeSet<usize>,
    ) -> Result<()> {
        skip.iter().for_each(|&i| lost[i].clear());
        let above = (0..lost.len()).map(|i| self.masters(i));
        let above = above.collect::<Vec<_>>();
        let all = &lost;
        let own = lost.iter().zip(&above).map(|(lost, above)| {
            let passed = above.iter().flat_map(|&m| &all[m]);
            lost - &passed.copied().collect()
        });
        let own = own.collect::<Vec<_>>();
        for (i, track) in self.tracks.iter().enumerate() {
            let twice = |m| above[i].iter().filter(|&&a| own[a].contains(m)).count() > 1;
            if lost[i].iter().any(twice) {
                return Err(format!(
                    "{} is under several masters that follow the same one. Remove it from one of them first.",
                    track.name
                )
                .into());
            }
        }
        // Mutes that come from there are written into the tracks below.
        takes::remember(&mut self.tracks);
        let shut = takes::shut(&self.tracks);
        let mut made = automation::Products::default();
        for (track, own) in self.tracks.iter_mut().zip(&own) {
            before.apply(track, own, &mut made)?;
        }
        // Mutes also come from the folders that masters are in.
        let quiet = |doc: &Self, i| &before.muters(i) - &doc.muters(i);
        let mut quiet = (0..lost.len()).map(|i| quiet(self, i)).collect::<Vec<_>>();
        skip.iter().for_each(|&i| quiet[i].clear());
        let own = quiet.iter().enumerate().filter(|(i, own)| {
            let passed = self.mutes(*i).into_iter().flat_map(|n| &quiet[n]);
            !own.is_subset(&passed.copied().collect())
        });
        let own = own.map(|(i, _)| i).collect::<Vec<_>>();
        // Those that move are found while nothing is written yet.
        let moved = |i| &before.switchers(i) - &self.switchers(i);
        let mut moved = (0..lost.len()).map(moved).collect::<Vec<_>>();
        skip.iter().for_each(|&i| moved[i].clear());
        for i in own {
            self.tracks[i].silence()?;
        }
        // Masters and folders around each other pass everything in a ring.
        for (i, quiet) in quiet.iter().enumerate() {
            if !quiet.is_empty() && !self.is_muted(i) {
                self.tracks[i].silence()?;
            }
        }
        let mut given = vec![BTreeSet::new(); moved.len()];
        for (i, own) in moved.iter().enumerate() {
            let passed = self.mutes(i).into_iter().flat_map(|n| &moved[n]);
            if !own.is_subset(&passed.copied().collect()) {
                given[i] = own.clone();
            }
        }
        for (i, own) in moved.into_iter().enumerate() {
            let passed = self.reaching(i).into_iter().flat_map(|n| &given[n]);
            if !own.is_subset(&passed.copied().collect()) {
                given[i] = own;
            }
        }
        for (i, own) in given.iter().enumerate() {
            self.tracks[i].take_mutes(before.joined_mutes(own), shut[i])?;
        }
        self.tidy_playlists();
        Ok(())
    }
}
