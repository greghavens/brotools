//! What a track is besides its audio, how folders and VCA masters change what
//! is heard of it, and the commands that add, copy and remove tracks.
use super::*;
use std::{borrow::Cow, collections::BTreeSet};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct TrackProps {
    /// Assigned on the first native recording, independently of the track's name,
    /// import origin and transient edit marks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_id: Option<[u32; 4]>,
    #[serde(skip_serializing_if = "crate::saturation::Channel::is_plain")]
    pub saturation: crate::saturation::Channel,
    /// The track is a folder. As an auxiliary it also routes audio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
    /// Number of the folder this track is in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub within: Option<u32>,
    /// The track controls others and has no audio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vca: Option<Vca>,
    /// Numbers of the edit and mix groups it belongs to.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub groups: BTreeSet<u8>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inactive: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The take lane is one of those that are heard, but for mutes. No lane has this
    /// if that is only the main one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chosen: bool,
    /// The take lane is a playlist that is not showing. It has a name and clips, and
    /// everything else is on the main lane.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub aside: bool,
    /// Which playlist of the track this lane holds. Edit groups go by it.
    /// The original has 0. Takes have none until an edit of playlists, and neither
    /// does a track with just one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist: Option<u32>,
    /// Where grouped controls would be if they had no ends.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub over: Vec<(Control, f32)>,
    /// Red, green and blue, once one was chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    /// The number of its color in the PTX file it came from. What that looks like is
    /// not known, so it is only kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_color: Option<i16>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub comments: String,
    /// The PTX file it came from has some that could not be read.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub comments_unread: bool,
    /// How its notes are shown in the Score Editor.
    #[serde(skip_serializing_if = "notation::Look::is_plain")]
    pub notation: notation::Look,
    #[serde(skip_serializing_if = "MidiProperties::is_plain")]
    pub midi_properties: MidiProperties,
    #[serde(skip_serializing_if = "delays::DelayProps::is_plain")]
    pub delay: delays::DelayProps,
    /// A MIDI track shows its clips, which take the edits, and not its notes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub note_clips: bool,
    /// Where its notes ended before clips reached further. It ends there again without
    /// them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes_end: Option<u64>,
    /// An edit of time has moved the notes and the windows of the clips over them, so
    /// the clips take up what is on the sheet. Only until they have.
    #[serde(skip)]
    pub sheet_rules: bool,
    /// The keyboard and channel that a MIDI track records.
    #[serde(skip_serializing_if = "midi_heard::Listen::is_all")]
    pub listen: midi_heard::Listen,
    /// The equipment that plays its notes, and the sound it is to play them with.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outlets: Vec<speak::Outlet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<speak::Program>,
    #[serde(skip_serializing_if = "Automated::is_plain")]
    pub automation: Automated,
    #[serde(skip_serializing_if = "InputOnly::is_off")]
    pub input_only: InputOnly,
    /// It has Elastic Audio, of this kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elastic: Option<elastic::Elastic>,
    /// What it stretches is made while it plays, and not written into files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub real_time: bool,
    /// Others have this track too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<Box<shared::Stake>>,
    /// Whether it goes by samples or by ticks, if that is not what is usual for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timebase: Option<timebase::Timebase>,
    /// Its places before the tempo changed, until an edit gives it others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<Box<timebase::Home>>,
    /// The same for its clips of audio, which go along with them to another playlist.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clips_home: Option<Box<timebase::Home>>,
    /// An edit of time has put it where it belongs, so it does not go along with the tempo
    /// once more. Only until the edit is settled.
    #[serde(skip)]
    pub placed: timebase::Placed,
    /// Where it stands in an output that is wider than stereo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surround: Option<Box<surround::Surround>>,
    #[serde(skip)]
    pub mark: Mark,
}
/// The track hears its input and never its recording. It is saved, but no edit and
/// no step of undo, so all are equal here.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default)]
#[serde(transparent)]
pub struct InputOnly(pub bool);
impl InputOnly {
    fn is_off(&self) -> bool {
        !self.0
    }
}
impl PartialEq for InputOnly {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
/// Tells which track or send this is while the program runs, whatever its name
/// and place. Copies of a session keep it, so undo does too. It is never saved, and
/// all marks are equal, as they are no part of what a session holds.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mark(Option<std::num::NonZeroU64>);
impl PartialEq for Mark {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Mark {
    pub(super) fn fresh() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(std::num::NonZeroU64::new(next))
    }
    /// None for one that nobody has marked yet.
    pub fn id(self) -> Option<u64> {
        self.0.map(Into::into)
    }
}
impl Track {
    /// Whether this is the same track in another state of the session. One that
    /// nobody has marked goes by its name. An output is never a track.
    pub fn is(&self, other: &Self) -> bool {
        if self.routing.exit.is_some() != other.routing.exit.is_some() {
            return false;
        }
        match [self, other].map(|t| t.props.mark.id()) {
            [Some(a), Some(b)] => a == b,
            _ => self.name == other.name,
        }
    }
}
impl Track {
    /// Where key inputs hear it, if its mute moves. Only `heard` knows.
    pub fn key_gate(&self) -> &Points {
        &self.routing.gate
    }
    /// Mute it all the time, as a master that it leaves did. Moves of its own would
    /// open it again, and are not thrown away.
    pub(super) fn silence(&mut self) -> Result<()> {
        if !self.mute_points.is_empty() {
            return Err(format!(
                "{} has mute automation and cannot take over the mute of its master as well. Unmute the master first.",
                self.name
            )
            .into());
        }
        self.mute = true;
        Ok(())
    }
    /// Its channels are those of a layout, and there is frozen audio for all of them.
    fn check_channels(&self) -> Result<()> {
        let (wide, pair) = (self.routing.wide, self.routing.pair);
        let known = pair.is_none_or(|(w, n)| 2 * usize::from(n) < w.speakers().len());
        let bus = self.routing.auxiliary && !self.is_control() || self.is_master();
        if !known || wide.is_some() && (!bus || pair.is_some()) {
            return Err(format!("{} has channels that it cannot have", self.name).into());
        }
        let pairs = wide.map_or(1, |w| w.speakers().len() / 2);
        match &self.frozen {
            Some(f) if f.more.len() + 1 != pairs => {
                Err(format!("{} is frozen. Unfreeze it to edit it.", self.name).into())
            }
            _ => Ok(()),
        }
    }
    /// Mute it with its button. Moves that would open it are kept with automation off,
    /// which must not hold a send still that goes on without the track. Nothing goes on
    /// from a take that is not chosen, which is `shut`.
    pub(super) fn set_aside(&mut self, shut: bool) -> Result<()> {
        if self.is_switched() {
            let mut sends = self.routing.sends.iter();
            if !shut && sends.any(|s| s.pre_fader && s.rides()) {
                return Err(format!(
                    "{} has mute automation, and a pre-fader send with automation that would stop. Choose something else than Mute for the source tracks.",
                    self.name
                )
                .into());
            }
            self.set_mode(AutomationMode::Off, 0);
        }
        self.mute = true;
        Ok(())
    }
    /// Mute it where these do as well. The button of a take that is not chosen, which is
    /// `shut`, only says so, and does not count once it is.
    pub(super) fn take_mutes(&mut self, moving: Arc<[MutePoint]>, shut: bool) -> Result<()> {
        if moving.is_empty() {
            return Ok(());
        }
        if self.stays_mute() && !shut {
            return Err(format!(
                "{} is muted and cannot take over mutes that move. Unmute it first.",
                self.name
            )
            .into());
        }
        if self.suspended().mute {
            return Err(format!(
                "Resume mute automation on {} before taking over moving mutes.",
                self.name
            )
            .into());
        }
        if self.is_automation_off() {
            return Err(format!(
                "{} has its automation off and cannot take over mutes that move. Set it to read first.",
                self.name
            )
            .into());
        }
        self.mute_points = match self.is_switched() {
            true => automation::any_mute(&[&self.mute_points, &moving]),
            false => moving,
        };
        Ok(())
    }
    /// Have the volume close where the mutes do, for the track and its sends. Sends
    /// ahead of the fader do not follow the mute of the track.
    /// Keys that listen to it, if it is `keyed`, follow the mute and not the volume.
    pub(super) fn fold_mutes(
        &mut self,
        rate: u32,
        keyed: bool,
        made: &mut automation::Products,
    ) -> Result<()> {
        // Five milliseconds do not click.
        let glide = u64::from(rate / 200).max(1);
        let mut fold = |mutes: Arc<[MutePoint]>, gain: &mut f32, line: &mut automation::Points| {
            if mutes.is_empty() {
                return Ok::<_, Box<dyn std::error::Error>>(());
            }
            let gate = automation::gate(&mutes, glide)?;
            let lanes = [line.clone(), gate].into_iter().filter(|l| !l.is_empty());
            let (share, points) = made.of(lanes.collect())?;
            *gain *= share;
            *line = points;
            Ok(())
        };
        let mutes = std::mem::take(&mut self.mute_points);
        if keyed && !mutes.is_empty() {
            self.routing.gate = automation::gate(&mutes, glide)?;
        }
        fold(mutes, &mut self.gain, &mut self.gain_points)?;
        for send in &mut self.routing.sends {
            let mutes = std::mem::take(&mut send.mute_points);
            if !mutes.is_empty() {
                send.mute = false;
            }
            fold(mutes, &mut send.gain, &mut send.gain_points)?;
        }
        Ok(())
    }
}
impl TrackProps {
    pub fn is_plain(&self) -> bool {
        *self == Self::default() && self.input_only.is_off()
    }
    /// Nothing here has to do with the sound.
    fn is_silent(&self) -> bool {
        *self
            == Self {
                recording_id: self.recording_id,
                saturation: self.saturation,
                color: self.color,
                comments: self.comments.clone(),
                delay: self.delay,
                note_clips: self.note_clips,
                notes_end: self.notes_end,
                listen: self.listen.clone(),
                mark: self.mark,
                input_only: self.input_only,
                shared: self.shared.clone(),
                chosen: self.chosen,
                playlist: self.playlist,
                automation: Automated {
                    mode: self.automation.mode,
                    suspended: Default::default(),
                    still: None,
                    safe: self.automation.safe,
                    trim: self.automation.trim,
                    trim_points: Default::default(),
                },
                ..Self::default()
            }
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    /// Outlives renaming and moving. Never zero.
    pub id: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Vca {
    /// The mix group it controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u8>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Auxiliary,
    Instrument,
    Folder,
    RoutingFolder,
    Vca,
    Master,
}
impl Track {
    /// It is a folder or a VCA master.
    pub(super) fn is_around(&self) -> bool {
        self.props.folder.is_some() || self.props.vca.is_some()
    }
    pub fn kind(&self) -> Kind {
        match (&self.props.folder, self.routing.auxiliary) {
            _ if self.props.vca.is_some() => Kind::Vca,
            _ if self.is_master() => Kind::Master,
            (Some(_), true) => Kind::RoutingFolder,
            (Some(_), false) => Kind::Folder,
            (None, true) => Kind::Auxiliary,
            _ if self.midi.is_some() => Kind::Instrument,
            _ => Kind::Audio,
        }
    }
    /// Carries no audio of its own or of others.
    pub(super) fn is_control(&self) -> bool {
        matches!(self.kind(), Kind::Folder | Kind::Vca)
    }
    pub(super) fn blank(name: &str) -> Self {
        let mut track = Self::auxiliary(name.into());
        track.routing.auxiliary = false;
        track
    }
}

/// What the Duplicate Tracks dialog offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Duplicate {
    pub copies: usize,
    pub alternates: bool,
    pub automation: bool,
    pub inserts: bool,
    pub sends: bool,
    pub groups: bool,
    pub members: bool,
    pub after_last: bool,
}
impl Default for Duplicate {
    fn default() -> Self {
        Self {
            copies: 1,
            alternates: true,
            automation: true,
            inserts: true,
            sends: true,
            groups: true,
            members: true,
            after_last: true,
        }
    }
}
const MAX_COPIES: usize = 256;
/// Tempo, meter, key, markers and cues belong to the session.
pub(super) fn conducts(e: &midi::Event) -> bool {
    e.status == 0xff && matches!(e.meta, Some(0x51 | 0x58 | 0x59 | 6 | 7))
}
pub(super) fn defaults(e: &midi::Event) -> bool {
    e.tick == 0
        && match e.meta {
            Some(0x51) => e.data == [0x07, 0xa1, 0x20],
            Some(0x58) => e.data.starts_with(&[4, 2]),
            _ => false,
        }
}

impl Session {
    /// Assign the same recording identity to every pass on a track and
    /// both channels of a linked pair. Existing clips keep their provenance.
    pub fn identify_take(&mut self, track: usize, clips: &mut [Clip]) {
        use std::hash::{BuildHasher, RandomState};
        let sides = self.linked([track]);
        if clips.is_empty()
            || sides.is_empty()
            || sides.iter().any(|&t| self.tracks[t].kind() != Kind::Audio)
        {
            return;
        }
        let mut known = sides
            .iter()
            .filter_map(|&t| self.tracks[t].props.recording_id);
        let id = known
            .next()
            .filter(|id| known.all(|other| other == *id))
            .unwrap_or_else(|| std::array::from_fn(|n| RandomState::new().hash_one(n) as u32));
        for t in sides {
            self.tracks[t].props.recording_id = Some(id);
        }
        for clip in clips {
            clip.props.recorded_on = Some(id);
        }
    }
    /// Mark the tracks that are new, and the new sends of each. Of several with
    /// one mark the first is the one that had it.
    pub fn mark_tracks(&mut self) {
        let mut seen = BTreeSet::new();
        for t in &mut self.tracks {
            if t.props.mark.id().is_none_or(|id| !seen.insert(id)) {
                t.props.mark = Mark::fresh();
            }
            // A copy of a track may share the marks of its sends.
            let mut own = BTreeSet::new();
            for send in &mut t.routing.sends {
                if send.mark.id().is_none_or(|id| !own.insert(id)) {
                    send.mark = Mark::fresh();
                }
            }
        }
    }
    /// Mark the clips on tracks that are new. An edit hands the mark of a clip on
    /// to all that it makes of it, by moving, trimming, cutting or naming. Only
    /// the first of those keeps it here, so the next edit can tell them apart.
    pub fn mark_clips(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for clip in self.tracks.iter_mut().flat_map(|t| &mut t.clips) {
            if clip.props.mark.id().is_none_or(|id| !seen.insert(id)) {
                clip.props.mark = crate::clips::ClipMark::fresh();
            }
        }
    }
    /// Where each marked track of the session before is now. None if nothing
    /// tells, as nobody has marked these tracks.
    pub fn places_since(&self, before: &Self) -> Option<Vec<Option<usize>>> {
        let ids = |d: &Self| {
            let ids = d.tracks.iter().map(|t| t.props.mark.id());
            ids.collect::<Vec<_>>()
        };
        let now = ids(self);
        let known = before.tracks.is_empty() || now.iter().any(Option::is_some);
        let place = |id: Option<u64>| now.iter().position(|n| id.is_some() && *n == id);
        known.then(|| ids(before).into_iter().map(place).collect())
    }
    /// The tracks as they play, in the same order, and behind them the outputs
    /// that they reach: without what is inactive,
    /// and with the faders and mutes of VCA masters and folders applied. Hand
    /// these tracks to the live mixer.
    pub fn heard(&self) -> Result<Cow<'_, Self>> {
        Ok(Self::with_outputs(self.heard_strips()?))
    }
    /// The same without what is laid out behind the tracks.
    pub(super) fn heard_strips(&self) -> Result<Cow<'_, Self>> {
        // Muted clips of notes first, as what they take away is on the sheet.
        let doc = match self.hushed()? {
            Cow::Borrowed(doc) => doc.heard_tracks()?,
            Cow::Owned(doc) => Cow::Owned(doc.heard_tracks()?.into_owned()),
        };
        // Ways are laid out for the outputs, so they have to be sound before.
        let odd = |t: &&Track| {
            let sends = t.routing.sends.iter().map(|s| &s.surround);
            let mut all = sends.chain([&t.props.surround]).flatten();
            all.any(|s| !s.valid())
        };
        if let Some(track) = doc.tracks.iter().find(odd) {
            return Err(format!("invalid surround position on {}", track.name).into());
        }
        doc.tracks.iter().try_for_each(Track::check_channels)?;
        Ok(Self::led_paths(doc))
    }
    fn heard_tracks(&self) -> Result<Cow<'_, Self>> {
        let shut = takes::shut(&self.tracks);
        let known = shut.iter().zip(&self.tracks);
        let switched = |t: &Track| {
            let mut sends = t.routing.sends.iter();
            !t.mute_points.is_empty() || sends.any(|s| !s.mute_points.is_empty())
        };
        let mut known = known.map(|(&s, t)| {
            s == t.routing.shut
                && t.props.is_silent()
                && !t.has_suspended_lanes()
                && !t.has_trim()
                && !switched(t)
        });
        if known.all(|same| same) {
            return Ok(Cow::Borrowed(self));
        }
        let keys = self.tracks.iter().flat_map(|t| &t.inserts);
        let keys = keys.filter_map(|i| i.key.as_deref());
        let keys = keys.collect::<BTreeSet<_>>();
        let mut out = self.clone();
        for (track, shut) in out.tracks.iter_mut().zip(shut) {
            track.routing.shut = shut;
        }
        let mut made = automation::Products::default();
        for (i, track) in out.tracks.iter_mut().enumerate() {
            if !self.is_active(i) {
                track.mute = true;
                track.clips.clear();
                track.frozen = None;
                track.inserts.clear();
                track.routing.sends.clear();
                track.routing.output = None;
                track.gain_points = Default::default();
                track.set_trim_points(Default::default());
                track.pan_points = Default::default();
                track.mute_points = Default::default();
                continue;
            }
            track.rest();
            track.merge_trims(&mut made)?;
            // The mutes of a take that is not chosen do not open it.
            track.mute = track.routing.shut || self.is_muted(i);
            let masters = self.masters(i);
            self.apply(track, &masters, &mut made)?;
            track.mute_points = match track.mute {
                true => Default::default(),
                false => self.joined_mutes(&self.reaching(i)),
            };
            let keyed = keys.contains(track.name.as_str());
            track.stay_open();
            track.fold_mutes(self.sample_rate, keyed, &mut made)?;
        }
        Ok(Cow::Owned(out))
    }
    /// Multiply the faders and automation of these masters into a track.
    pub(super) fn apply(
        &self,
        track: &mut Track,
        masters: &BTreeSet<usize>,
        made: &mut automation::Products,
    ) -> Result<()> {
        if masters.is_empty() {
            return Ok(());
        }
        let masters = masters.iter().map(|&m| &self.tracks[m]);
        let level = masters.clone().map(|m| m.level()).product::<f32>();
        // Playback has already removed suspended curves. A persistent merge
        // would otherwise hide the master's moves along with this member's.
        if track.suspended().volume && masters.clone().any(|m| m.is_ridden()) {
            return Err(format!(
                "Resume volume automation on {} before taking over moving levels.",
                track.name
            )
            .into());
        }
        if let Some(still) = &mut track.props.automation.still {
            if let Some(master) = masters.clone().find(|m| m.is_ridden()) {
                return Err(format!(
                    "{} has its automation off and cannot take over the moves of {}. Set it to read first.",
                    track.name, master.name
                )
                .into());
            }
            still.gain *= level;
        }
        track.gain *= level;
        let moving = masters
            .filter(|m| m.is_ridden())
            .flat_map(|m| [&m.gain_points, m.trim_points()]);
        let lanes = std::iter::once(&track.gain_points).chain(moving);
        let lanes = lanes.filter(|l| !l.is_empty()).cloned().collect();
        let (share, points) = made.of(lanes)?;
        track.gain *= share;
        track.gain_points = points;
        Ok(())
    }
    /// Neither the track nor a folder around it was made inactive. A playlist that
    /// is not showing does not play either.
    pub fn is_active(&self, i: usize) -> bool {
        !self
            .with_folders(i)
            .any(|t| t.props.inactive || t.props.aside)
    }
    /// Silent by its own mute, or by that of a basic folder or VCA master.
    pub fn is_muted(&self, i: usize) -> bool {
        !self.tracks[i].is_master() && !self.muters(i).is_empty()
    }
    /// A track of what `heard` returned, for an input. That has no place on the
    /// timeline, so its fader and mutes are where the controls stand, whatever
    /// automation does to the rest.
    pub fn live(&self, i: usize, heard: &Track) -> Track {
        let mut out = heard.clone();
        if i >= self.tracks.len() {
            // An output comes after the tracks and has no controls.
            return out;
        }
        out.gain = self.fader(i);
        // What plays into its key inputs has been through this already.
        out.routing.gate = Default::default();
        out.mute |= self.reaching(i).iter().any(|&n| self.tracks[n].mute);
        out.stay_open();
        for (to, own) in out
            .routing
            .sends
            .iter_mut()
            .zip(&self.tracks[i].routing.sends)
        {
            // With automation off there are none left, and it rests where it was.
            if own.is_switched() {
                (to.mute, to.gain) = (own.mute, own.gain);
                if own.is_ridden() {
                    to.gain_points = own.gain_points.clone();
                    to.trim_points = own.trim_points.clone();
                    // These same curves were validated and mixed by heard().
                    if to.merge_trim(&mut automation::Products::default()).is_err() {
                        to.mute = true;
                    }
                } else {
                    to.gain_points = Default::default();
                }
            }
        }
        out
    }
    /// The tracks with a mute of their own that reaches this one.
    pub(super) fn muters(&self, i: usize) -> BTreeSet<usize> {
        let mut seen = self.reaching(i);
        seen.retain(|&n| self.tracks[n].stays_mute());
        seen
    }
    /// The track itself and all others whose mute reaches it.
    pub(super) fn reaching(&self, i: usize) -> BTreeSet<usize> {
        let mut seen = BTreeSet::from([i]);
        let mut open = vec![i];
        while let Some(i) = open.pop() {
            open.extend(self.mutes(i).into_iter().filter(|&n| seen.insert(n)));
        }
        seen
    }
    /// Those that reach it through a VCA master, and not only through a folder
    /// both are in.
    fn leading(&self, i: usize) -> BTreeSet<usize> {
        let own = self.folder_chain(i).unwrap_or_default();
        let by = self.vcas(i).flat_map(|v| self.reaching(v));
        by.filter(|m| !own.contains(m)).collect()
    }
    /// Where mutes that move silence what all of these reach. Nothing if one of
    /// them is muted all the time.
    pub(super) fn joined_mutes(&self, by: &BTreeSet<usize>) -> Arc<[MutePoint]> {
        if by.iter().any(|&n| self.tracks[n].stays_mute()) {
            return Default::default();
        }
        self.moving_mutes(by)
    }
    /// The same whatever the buttons of the others say.
    fn moving_mutes(&self, by: &BTreeSet<usize>) -> Arc<[MutePoint]> {
        let by = by.iter().map(|&n| &self.tracks[n]);
        let moving = by.filter(|t| t.is_switched()).map(|t| &*t.mute_points);
        automation::any_mute(&moving.collect::<Vec<_>>())
    }
    /// Silent by a VCA master, and not only by a folder both are in.
    pub(super) fn is_led_mute(&self, i: usize) -> bool {
        self.leading(i).iter().any(|&m| self.tracks[m].stays_mute())
    }
    /// Where the mutes of VCA masters move, for a track that leaves them.
    pub(super) fn led_mutes(&self, i: usize) -> Arc<[MutePoint]> {
        self.joined_mutes(&self.leading(i))
    }
    /// The same for a file that no button empties.
    pub(super) fn led_moves(&self, i: usize) -> Arc<[MutePoint]> {
        self.moving_mutes(&self.leading(i))
    }
    /// The tracks whose mute moves and reaches this one.
    pub(super) fn switchers(&self, i: usize) -> BTreeSet<usize> {
        let mut seen = self.reaching(i);
        seen.retain(|&n| self.tracks[n].is_switched());
        seen
    }
    /// The masters and basic folders whose mute reaches this track. Routing
    /// folders mute what plays through them, not what is in them.
    pub(super) fn mutes(&self, i: usize) -> BTreeSet<usize> {
        let folders = self.folder_chain(i).unwrap_or_default().into_iter();
        let basic = folders.filter(|&f| self.tracks[f].kind() == Kind::Folder);
        self.vcas(i).chain(basic).collect()
    }

    /// Everything a saved document has to keep about folders, groups and VCAs.
    pub(super) fn check_tracks(&self) -> Result<()> {
        takes::validate(&self.tracks)?;
        self.grouping.validate()?;
        self.check_outputs()?;
        let mut folders = BTreeSet::new();
        for t in &self.tracks {
            // Checked here, as inactive clips never reach the player.
            let stray = |c: &Clip| {
                c.start.checked_add(c.frames).is_none()
                    || c.props.channel.is_some_and(|n| n > 1 || c.right.is_some())
                    || c.props.notes.as_ref().is_some_and(|n| !n.valid())
            };
            if t.recordings().any(stray) {
                return Err(format!("invalid clip in {}", t.name).into());
            }
            let trims = std::iter::once(t.trim_points())
                .chain(t.routing.sends.iter().map(Send::trim_points));
            if !trims
                .into_iter()
                .all(|points| automation::valid(points, automation::MAX_GAIN))
            {
                return Err(format!("invalid Trim automation in {}", t.name).into());
            }
            // These are part of the volume by the time it is checked.
            let mut mutes = t.routing.sends.iter().map(|s| &s.mute_points);
            let valid = automation::valid_mutes(&t.mute_points);
            if !valid || !mutes.all(|points| automation::valid_mutes(points)) {
                return Err(format!("invalid mute automation in {}", t.name).into());
            }
            if let Some(frozen) = &t.frozen
                && (t.is_control() || frozen.inserts > t.inserts.len())
            {
                return Err(format!("invalid frozen audio on {}", t.name).into());
            }
            t.check_channels()?;
            t.props.check_outlets()?;
            t.check_master()?;
            // They count again once the track is active or its automation is on.
            t.inserts.iter().try_for_each(|i| i.check_moves(&t.name))?;
            if let Some(f) = t.props.folder
                && (f.id == 0 || !folders.insert(f.id))
            {
                return Err(format!("folder {} has an invalid number", t.name).into());
            }
        }
        let stray = |c: &Clip| {
            c.frames == 0
                || c.start.checked_add(c.frames).is_none()
                || c.props.channel.is_some_and(|n| n > 1 || c.right.is_some())
                || c.props.notes.as_ref().is_some_and(|n| !n.valid())
        };
        if self.loose.iter().any(stray) {
            return Err("invalid clip in the Clip List".into());
        }
        let mut led = BTreeSet::new();
        for (i, t) in self.tracks.iter().enumerate() {
            let p = &t.props;
            let audio = !t.clips.is_empty() || t.midi.is_some() || t.take.is_some();
            if (p.folder.is_some() || p.vca.is_some()) && audio
                || p.folder.is_some() && p.vca.is_some()
                || t.is_control()
                    && (!t.inserts.is_empty()
                        || !t.routing.direct()
                        || t.pan.is_some()
                        || t.balance != 0.)
            {
                return Err(format!("{} cannot hold audio", t.name).into());
            }
            if p.within.is_some_and(|f| !folders.contains(&f)) {
                return Err(format!("the folder of {} is missing", t.name).into());
            }
            if p.folder.is_some() && self.folder_chain(i).is_none() {
                return Err(format!("folder {} contains itself", t.name).into());
            }
            if let Some(id) = p.groups.iter().find(|&&g| g == 0 || !self.has_group(g)) {
                return Err(format!("{} is in unknown group {id}", t.name).into());
            }
            if p.over.iter().any(|(_, v)| !v.is_finite()) {
                return Err(format!("invalid group offset on {}", t.name).into());
            }
            if p.listen.channel.is_some_and(|c| c > 15) {
                return Err(format!("invalid MIDI input on {}", t.name).into());
            }
            let Some(group) = p.vca.and_then(|v| v.group) else {
                continue;
            };
            if !self.group(group).is_some_and(|g| g.id != 0 && g.mix) {
                return Err(format!("{} needs a mix group to control", t.name).into());
            }
            if !led.insert(group) {
                return Err("a group follows two VCA masters".into());
            }
            if self.controls_itself(i) {
                return Err(format!("{} cannot control a group it is in", t.name).into());
            }
        }
        Ok(())
    }

    /// The track, the other side of its pair, and all takes with a main lane.
    pub(super) fn strips(&self, tracks: &BTreeSet<usize>) -> Result<BTreeSet<usize>> {
        if tracks.is_empty() {
            return Err("select a track first".into());
        }
        let mut out = tracks.clone();
        for &i in tracks {
            let track = self.tracks.get(i).ok_or("unknown track")?;
            out.extend(self.sides(i));
            if let Some(main) = track.take.filter(|t| t.lane == 0) {
                let all = self.tracks.iter().enumerate();
                let lanes = all.filter(|(_, t)| t.take.is_some_and(|t| t.group == main.group));
                out.extend(lanes.map(|(i, _)| i));
            }
        }
        Ok(out)
    }
    /// The track and the other side of its pair, also of a playlist that is not
    /// showing.
    pub fn sides(&self, i: usize) -> BTreeSet<usize> {
        let mut out = self.paired([i]);
        out.insert(i);
        out
    }
    /// Names that a new track cannot have.
    pub(super) fn names(&self) -> BTreeSet<String> {
        let outputs = self.outputs.iter().map(|o| o.name.clone());
        let tracks = self.tracks.iter().map(|t| t.name.clone());
        tracks.chain(outputs).collect()
    }

    pub fn set_active(&mut self, tracks: &BTreeSet<usize>, on: bool) -> Result<()> {
        self.staged(|doc| {
            let before = doc.clone();
            for i in doc.strips(tracks)? {
                doc.tracks[i].props.inactive = !on;
            }
            match on {
                true => doc.check_mix(),
                false => doc.check_less(&before),
            }
        })
    }
    /// A folder takes its members along without marking them.
    pub fn set_hidden(&mut self, tracks: &BTreeSet<usize>, on: bool) -> Result<()> {
        for i in self.strips(tracks)? {
            self.tracks[i].props.hidden = on;
        }
        Ok(())
    }
    pub fn show_only(&mut self, tracks: &BTreeSet<usize>) -> Result<()> {
        let mut shown = self.strips(tracks)?;
        for i in shown.clone() {
            shown.extend(self.folder_chain(i).unwrap_or_default());
        }
        for (i, track) in self.tracks.iter_mut().enumerate() {
            track.props.hidden = !shown.contains(&i);
        }
        Ok(())
    }
    /// Without a color the tracks look like others of their kind.
    pub fn set_color(&mut self, tracks: &BTreeSet<usize>, color: Option<[u8; 3]>) -> Result<()> {
        for i in self.strips(tracks)? {
            self.tracks[i].props.color = color;
        }
        Ok(())
    }
    /// Not hidden itself or by a folder, and no playlist kept aside. A closed folder does not count.
    pub fn is_shown(&self, i: usize) -> bool {
        !self
            .with_folders(i)
            .any(|t| t.props.hidden || t.props.aside)
    }

    /// All that goes when these tracks are deleted.
    pub(super) fn deleted(
        &self,
        tracks: &BTreeSet<usize>,
        members: bool,
    ) -> Result<BTreeSet<usize>> {
        let mut gone = self.strips(tracks)?;
        if members {
            for i in gone.clone() {
                gone.extend(self.members(i));
            }
            gone = self.strips(&gone)?;
        }
        Ok(gone)
    }
    /// Remove tracks, and the members of folders or only the folders. Members
    /// of a VCA master keep the level it gave them.
    pub fn delete_tracks(&mut self, tracks: &BTreeSet<usize>, members: bool) -> Result<()> {
        self.staged(|doc| {
            let before = doc.clone();
            let gone = doc.deleted(tracks, members)?;
            for i in 0..doc.tracks.len() {
                if gone.contains(&i) {
                    continue;
                }
                let chain = doc.folder_chain(i).unwrap_or_default();
                let kept = chain.into_iter().find(|f| !gone.contains(f));
                let kept = kept.and_then(|f| doc.tracks[f].props.folder);
                doc.tracks[i].props.within = kept.map(|f| f.id);
            }
            doc.free_of(&gone)?;
            doc.detach(true, &gone, |doc| {
                for &i in &gone {
                    if let Some(vca) = &mut doc.tracks[i].props.vca {
                        vca.group = None;
                    }
                }
                Ok(())
            })?;
            doc.keep_conductor(&gone)?;
            // One of them may hold the only identity of a file that stays.
            let known = assets::listed(doc)?;
            let takes = gone.iter().filter_map(|&i| Some(doc.tracks[i].take?.group));
            let takes = takes.collect::<BTreeSet<_>>();
            let mut n = 0;
            doc.tracks.retain(|_| {
                n += 1;
                !gone.contains(&(n - 1))
            });
            for (media, sha256) in assets::references(doc) {
                sha256.clone_from(&known[media]);
            }
            doc.settle_takes(&takes);
            doc.arrange();
            doc.check_less(&before)
        })
    }
    /// Nothing that stays may still play into these.
    fn free_of(&self, gone: &BTreeSet<usize>) -> Result<()> {
        // Only auxiliaries are buses. Keys listen to any track.
        let gone_tracks = || gone.iter().map(|&i| &self.tracks[i]);
        let rows = gone_tracks().filter(|t| !t.props.aside);
        let names = rows.map(|t| &t.name).collect::<BTreeSet<_>>();
        let buses = gone_tracks().filter(|t| t.routing.auxiliary);
        let buses = buses.map(|t| &t.name).collect::<BTreeSet<_>>();
        for (i, t) in self.tracks.iter().enumerate() {
            let sends = t.routing.sends.iter().map(|s| &s.bus);
            let uses = t.routing.output.iter().chain(sends);
            let mut keys = t.inserts.iter().filter_map(|i| i.key.as_ref());
            let mut uses = uses.filter(|n| buses.contains(n));
            if !gone.contains(&i)
                && let Some(bus) = uses.next().or(keys.find(|n| names.contains(n)))
            {
                return Err(format!("{} still uses {bus}. Disconnect it first.", t.name).into());
            }
        }
        Ok(())
    }
    /// Hand tempo, meter and markers to a MIDI track that stays.
    fn keep_conductor(&mut self, gone: &BTreeSet<usize>) -> Result<()> {
        let plays = |i: &usize| self.tracks[*i].midi.is_some();
        let Some(heir) = (0..self.tracks.len()).find(|i| !gone.contains(i) && plays(i)) else {
            for t in gone.iter().map(|&i| &self.tracks[i]) {
                let mut events = t.midi.iter().flat_map(|m| m.events.iter());
                if events.any(|e| conducts(e) && !defaults(e)) {
                    return Err(format!(
                        "{} holds the tempo map. Add another MIDI track first.",
                        t.name
                    )
                    .into());
                }
            }
            return Ok(());
        };
        let old = self.clone();
        let before = old.conductor();
        for &i in gone {
            let Some(from) = &self.tracks[i].midi else {
                continue;
            };
            let moved = from.events.iter().filter(|e| conducts(e));
            let moved = moved.cloned().collect::<Vec<_>>();
            if moved.is_empty() {
                continue;
            }
            let to = self.tracks[heir]
                .midi
                .as_mut()
                .ok_or("MIDI track missing")?;
            let events = Arc::make_mut(&mut to.events);
            let mut end = events.pop().ok_or("MIDI end event missing")?;
            end.tick = end.tick.max(moved.last().map_or(0, |e| e.tick));
            // Of two changes at one place the later track wins.
            if i > heir {
                events.extend(moved);
            } else {
                events.splice(0..0, moved);
            }
            events.sort_by_key(|e| e.tick);
            events.push(end);
        }
        let mut next = self.clone();
        for &i in gone {
            next.tracks[i].midi = None;
        }
        midi::Score::compile(&next)?;
        if next.conductor() != before {
            return Err(
                "tracks disagree on the tempo, meter or key. Clear the double changes first."
                    .into(),
            );
        }
        Ok(())
    }
    /// Tempo, meter and key changes in force. Of two at one place the later
    /// track wins.
    pub(super) fn conductor(&self) -> BTreeMap<(u8, u64), &[u8]> {
        let events = self.tracks.iter().filter_map(|t| t.midi.as_ref());
        let events = events.flat_map(|m| m.events.iter());
        let events = self.song.iter().flat_map(|s| &s.events).chain(events);
        let signs = events.filter_map(|e| Some((e.meta?, e.tick, e.data.as_slice())));
        signs
            // Keys of any other length are not read.
            .filter(|s| matches!(s.0, 0x51 | 0x58) || s.0 == 0x59 && s.2.len() == 2)
            .map(|(kind, tick, data)| ((kind, tick), data))
            .collect()
    }

    /// Copy tracks with what the dialog asked for. Returns the new ones.
    pub fn duplicate_tracks(
        &mut self,
        tracks: &BTreeSet<usize>,
        what: &Duplicate,
    ) -> Result<BTreeSet<usize>> {
        if !(1..=MAX_COPIES).contains(&what.copies) {
            return Err(format!("choose 1 to {MAX_COPIES} duplicates").into());
        }
        self.staged(|doc| {
            // Tracks that are copied together, by the first of them.
            let mut units = Vec::<BTreeSet<usize>>::new();
            let mut last = 0;
            let covered = |doc: &Self, i| {
                let chain = doc.folder_chain(i).unwrap_or_default();
                what.members && chain.iter().any(|f| tracks.contains(f))
            };
            for &i in tracks {
                doc.tracks.get(i).ok_or("unknown track")?;
                if covered(doc, i) || units.iter().any(|u| u.contains(&i)) {
                    continue;
                }
                let mut unit = doc.sides(i);
                if what.alternates {
                    unit = doc.strips(&unit)?;
                }
                if what.members {
                    unit.extend(doc.members(i));
                    if what.alternates {
                        unit = doc.strips(&unit)?;
                    } else {
                        let lane = |i: &usize| doc.tracks[*i].take.is_none_or(|t| t.lane == 0);
                        unit.retain(|n| *n == i || doc.sides(i).contains(n) || lane(n));
                    }
                }
                units.push(unit);
                last = i;
            }
            // An alternate take also comes along with its main lane.
            let all = units.clone();
            units.retain(|u| !all.iter().any(|o| o != u && u.is_subset(o)));
            if units.is_empty() {
                return Err("select a track first".into());
            }
            let home = doc.tracks[last].props.within;
            let mut lanes = automation::Products::default();
            let mut names = doc.names();
            // Copies may get mutes of their own.
            takes::remember(&mut doc.tracks);
            let count = doc.tracks.len();
            let mut anchors = Vec::new();
            let mut silent = Vec::new();
            let mut turns = Vec::new();
            for unit in &units {
                let first = *unit.first().ok_or("select a track first")?;
                let near = if what.after_last { last } else { first };
                let near = doc.sides(near).last().copied().unwrap_or(near);
                for turn in 0..what.copies {
                    let mut made = doc.copy_unit(unit, what, &mut names, &mut lanes)?;
                    for (track, &i) in made.iter_mut().zip(unit) {
                        let inside = doc.folder_chain(i).unwrap_or_default();
                        if what.after_last && !inside.iter().any(|f| unit.contains(f)) {
                            track.props.within = home;
                        }
                    }
                    // What masters muted is written into copies that leave them.
                    let first = doc.tracks.len();
                    let new = |m| unit.iter().position(|&i| i == m).map_or(m, |n| first + n);
                    for (n, &i) in unit.iter().enumerate().filter(|_| !what.groups) {
                        let by = doc.vcas(i).flat_map(|m| doc.muters(m));
                        silent.push((first + n, by.map(new).collect::<BTreeSet<_>>()));
                    }
                    anchors.extend(made.iter().map(|_| near));
                    turns.extend(made.iter().map(|_| turn));
                    // The next copy numbers its groups past these.
                    doc.tracks.extend(made);
                }
            }
            // Clip groups go across tracks, so each round of copies has its own.
            let mut made = doc.tracks.split_off(count);
            let mut numbers = groups::Numbers::new(doc);
            for turn in 0..what.copies {
                let round = made.iter_mut().zip(&turns).filter(|(_, t)| **t == turn);
                numbers.renew(round.flat_map(|(t, _)| &mut t.clips))?;
            }
            doc.tracks.append(&mut made);
            for (n, by) in silent {
                if !by.is_subset(&doc.muters(n)) {
                    doc.tracks[n].silence()?;
                }
            }
            if doc.tracks[count..].iter().any(|t| t.midi.is_some()) {
                for m in doc.tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
                    m.format = 1;
                }
                // Without the tempo changes a gap can get too long to write.
                midi::Score::compile(doc)?;
            }
            let new = doc.weave(count, &anchors);
            doc.tidy_playlists();
            doc.check_mix()?;
            Ok(new)
        })
    }
    fn copy_unit(
        &mut self,
        unit: &BTreeSet<usize>,
        what: &Duplicate,
        names: &mut BTreeSet<String>,
        lanes: &mut automation::Products,
    ) -> Result<Vec<Track>> {
        let top = |m: Option<u32>| m.unwrap_or_default().checked_add(1);
        let takes = self.tracks.iter().filter_map(|t| t.take.map(|t| t.group));
        let mut take = top(takes.max()).ok_or("take group limit")?;
        let mut folder = self.free_folder()?;
        let mut stamp = self.free_stamp()?;
        let (mut takes, mut folders) = (BTreeMap::new(), BTreeMap::new());
        let (mut renamed, mut buses) = (BTreeMap::new(), BTreeMap::new());
        let mut out = Vec::new();
        let shut = takes::shut(&self.tracks);
        for &i in unit {
            let mut t = self.tracks[i].clone();
            t.origin = None;
            t.props.recording_id = None;
            t.props.mark = Mark::default();
            t.name = copy_name(&t.name, names);
            if !t.props.aside {
                renamed.insert(self.tracks[i].name.clone(), t.name.clone());
            }
            if t.routing.auxiliary {
                buses.insert(self.tracks[i].name.clone(), t.name.clone());
            }
            if !what.groups {
                if what.automation {
                    self.apply(&mut t, &self.masters(i), lanes)?;
                    t.take_mutes(self.led_mutes(i), shut[i])?;
                } else {
                    t.set_level(self.fader(i));
                }
                t.props.groups.clear();
            }
            if !what.automation {
                // Frozen audio has the moves of its plug-ins, and they come back
                // with them. Those of a track whose automation is off do not.
                let held = t.frozen.as_ref().filter(|_| !t.is_automation_off());
                let held = held.map_or(0, |f| f.inserts);
                t.rest();
                t.set_trim_points(Default::default());
                t.gain_points = Default::default();
                t.pan_points = Default::default();
                t.mute_points = Default::default();
                let open = t.inserts.iter_mut().skip(held);
                open.for_each(|i| i.moves.clear());
                t.props.surround.iter_mut().for_each(|s| s.rest());
                for send in &mut t.routing.sends {
                    send.surround.iter_mut().for_each(|s| s.rest());
                    send.trim_points = Default::default();
                    send.gain_points = Default::default();
                    send.pan_points = Default::default();
                    send.mute_points = Default::default();
                }
            }
            if !what.inserts {
                // The frozen audio has them in it.
                t.inserts.clear();
                t.frozen = None;
            }
            t.restamp(&mut stamp)?;
            if !what.sends {
                t.keep_sends(|_| false);
            }
            // One path has one Master Fader.
            if let Some(master) = &mut t.routing.master {
                master.path = MasterPath::Nothing;
            }
            // One group has one master.
            if let Some(vca) = &mut t.props.vca {
                vca.group = None;
            }
            if let Some(f) = &mut t.props.folder {
                folders.insert(f.id, folder);
                f.id = folder;
                folder = folder.checked_add(1).ok_or("folder limit")?;
            }
            if let Some(old) = t.take {
                let whole = self.tracks.iter().enumerate();
                let mut whole = whole.filter(|(_, t)| t.take.is_some_and(|t| t.group == old.group));
                let whole = what.alternates && whole.all(|(i, _)| unit.contains(&i));
                if !whole && old.lane != 0 {
                    // An alternate take was silent only next to the others.
                    t.mute = false;
                }
                t.props.chosen &= whole;
                if !whole {
                    t.props.playlist = None;
                }
                let group = *takes.entry(old.group).or_insert_with(|| {
                    take = take.saturating_add(1);
                    take - 1
                });
                t.take = (whole || old.side != 0).then_some(Take {
                    group,
                    lane: if whole { old.lane } else { 0 },
                    ..old
                });
            }
            if let Some(m) = &mut t.midi
                && m.events.iter().any(conducts)
            {
                Arc::make_mut(&mut m.events).retain(|e| !conducts(e));
            }
            out.push(t);
        }
        for t in &mut out {
            if let Some(id) = &mut t.props.within
                && let Some(new) = folders.get(id)
            {
                *id = *new;
            }
            if folders.is_empty() {
                continue;
            }
            // Inside a copied folder everything feeds the copies.
            let sends = t.routing.sends.iter_mut().map(|s| &mut s.bus);
            let uses = t.routing.output.iter_mut().chain(sends);
            let keys = t.inserts.iter_mut().filter_map(|i| i.key.as_mut());
            let uses = uses.map(|n| (n, &buses)).chain(keys.map(|n| (n, &renamed)));
            for (name, new) in uses {
                if let Some(new) = new.get(name) {
                    name.clone_from(new);
                }
            }
        }
        Ok(out)
    }

    /// Put each side of stereo tracks on a mono track of its own, next to the
    /// source, which stays. Returns the new tracks.
    pub fn split_to_mono(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &BTreeSet<usize>,
    ) -> Result<BTreeSet<usize>> {
        if tracks.is_empty() {
            return Err("select a track first".into());
        }
        self.staged(|doc| {
            let mut names = doc.names();
            let count = doc.tracks.len();
            let mut anchors = Vec::new();
            let mut done = BTreeSet::new();
            for &i in tracks {
                if i >= count {
                    return Err("unknown track".into());
                }
                if done.contains(&i) {
                    continue;
                }
                let track = &doc.tracks[i];
                if track.kind() != Kind::Audio {
                    return Err(format!("{} is not an audio track", track.name).into());
                }
                let sides = doc.sides(i);
                if sides.iter().any(|&s| doc.tracks[s].frozen.is_some()) {
                    return Err(format!("{} is frozen. Unfreeze it to split it.", track.name).into());
                }
                let mut made = if sides.len() == 2 {
                    let mut pair = sides.iter().map(|&s| doc.tracks[s].clone());
                    let mut pair = [pair.next(), pair.next()].map(|t| t.ok_or("side missing"));
                    pair.sort_by_key(|t| t.as_ref().ok().and_then(|t| t.take.map(|t| t.side)));
                    let [l, r] = pair;
                    [l?, r?]
                } else {
                    // A mono strip plays its left input alone, whatever the files hold.
                    let mono = track.pan.is_some_and(|p| p.right.is_none());
                    let mut wide = track.pan.is_some();
                    let mut files = BTreeMap::new();
                    for c in &track.clips {
                        wide |= c.right.is_some();
                        for (media, sha256) in c.files() {
                            if !files.contains_key(media) {
                                let two = doc.is_wide(project, pool, media, sha256)?;
                                files.insert(media, two);
                            }
                        }
                    }
                    wide |= files.values().any(|w| *w);
                    if mono || !wide || track.clips.iter().any(|c| c.props.channel.is_some()) {
                        return Err(format!("{} is already mono", track.name).into());
                    }
                    let sends = &track.routing.sends;
                    if track.balance != 0. && sends.iter().any(|s| !s.pre_fader && s.pan.is_some())
                    {
                        return Err(format!(
                            "{} has a send with its own pan, which the balance does not reach. Center the balance first.",
                            track.name
                        )
                        .into());
                    }
                    // A mono strip hears one side of each plug-in.
                    for sound in track.inserts.iter().filter_map(|i| i.impulse.as_ref()) {
                        let hash = sound.sha256.as_deref();
                        if doc.is_wide(project, pool, &sound.media, hash)? {
                            return Err(format!(
                                "{} runs through a stereo impulse response, which a mono track cannot use. Remove it first.",
                                track.name
                            )
                            .into());
                        }
                    }
                    one_sided(track, &files, doc.pan_depth)
                };
                let name = made[0].name.trim_end_matches(" · L").to_owned();
                for (t, side) in made.iter_mut().zip(["L", "R"]) {
                    t.name = free_name(&format!("{name}.{side}"), &mut names);
                    t.take = None;
                    t.props.playlist = None;
                    t.origin = None;
                    t.props.recording_id = None;
                    t.props.mark = Mark::default();
                }
                anchors.extend([sides.last().copied().unwrap_or(i); 2]);
                doc.tracks.extend(made);
                done.extend(sides);
            }
            let mut made = doc.tracks.split_off(count);
            doc.renew_groups(made.iter_mut().flat_map(|t| &mut t.clips))?;
            doc.tracks.append(&mut made);
            let new = doc.weave(count, &anchors);
            doc.check_mix()?;
            Ok(new)
        })
    }
}

/// Both sides of a stereo track as mono tracks. Without plug-ins they sum to
/// the same sound. Plug-ins become their mono versions.
fn one_sided(track: &Track, files: &BTreeMap<&Path, bool>, depth: PanDepth) -> [Track; 2] {
    [0u8, 1].map(|side| {
        let right = side == 1;
        let own = if right { 1. } else { -1. };
        let pick = |pan: Pan| Pan {
            left: if right {
                pan.right.unwrap_or(own)
            } else {
                pan.left
            },
            right: None,
            ..pan
        };
        let hard = Pan {
            left: own,
            right: None,
            center: depth.decibels(),
        };
        let points = |points: &[PanPoint]| {
            let one = |p: &PanPoint| PanPoint {
                left: if right {
                    p.right.unwrap_or(own)
                } else {
                    p.left
                },
                right: None,
                ..*p
            };
            points.iter().map(one).collect::<Arc<[_]>>()
        };
        let mut out = track.clone();
        for clip in &mut out.clips {
            let halves = clip.halves();
            *clip = halves[usize::from(side)].clone();
            let wide = files.get(clip.media.as_path()).copied();
            clip.props.channel = wide.unwrap_or(true).then_some(side);
        }
        let share = if right {
            1. + track.balance.min(0.)
        } else {
            1. - track.balance.max(0.)
        };
        out.gain *= share;
        if let Some(still) = &mut out.props.automation.still {
            still.gain *= share;
            still.pan = Some(still.pan.map_or(hard, pick));
        }
        out.balance = 0.;
        out.pan = Some(track.pan.map_or(hard, pick));
        out.pan_points = points(&track.pan_points);
        for send in &mut out.routing.sends {
            // It never took the right side. Keep its slot.
            if right && send.pan.is_some_and(|p| p.right.is_none()) {
                send.gain = 0.;
                send.gain_points = Default::default();
                send.trim_points = Default::default();
                if let Some(still) = &mut send.still {
                    still.gain = 0.;
                }
            }
            send.pan_points = points(&send.pan_points);
            // Without a pan it leaves ahead of the pan of the track.
            let ahead = send.pre_fader.then_some(hard);
            send.pan = send.pan.map(pick).or(ahead);
            if let Some(still) = &mut send.still {
                still.pan = still.pan.map(pick).or(ahead);
            }
        }
        out
    })
}

pub(super) fn free_name(name: &str, names: &mut BTreeSet<String>) -> String {
    let more = (2..).map(|n| format!("{name} {n}"));
    let mut all = std::iter::once(name.to_owned()).chain(more);
    let free = all.find(|n| !names.contains(n)).unwrap_or_default();
    names.insert(free.clone());
    free
}
/// "Bass" becomes "Bass.dup1", and the sides of a pair stay recognizable.
fn copy_name(name: &str, names: &mut BTreeSet<String>) -> String {
    let side = [" · L", " · R"].into_iter().find(|s| name.ends_with(s));
    let side = side.unwrap_or_default();
    let stem = name.strip_suffix(side).unwrap_or(name);
    let stem = match stem.rsplit_once(".dup") {
        Some((stem, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => stem,
    };
    let mut all = (1..).map(|n| format!("{stem}.dup{n}{side}"));
    let free = all.find(|n| !names.contains(n)).unwrap_or_default();
    names.insert(free.clone());
    free
}
