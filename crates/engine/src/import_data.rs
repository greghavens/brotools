//! Import Session Data: tracks, or parts of them, and the rulers of another
//! session. The source is only ever read.
use super::*;
use midi::Score;
use std::{collections::BTreeSet, path::Path};

/// What of a track comes along, as the Track Data to Import dialog lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrackData {
    Alternates,
    /// The recordings, for the Clip List, if the playlist itself stays behind.
    Media,
    ClipGain,
    ClipEffects,
    Volume,
    Pan,
    Mute,
    Output,
    SendVolume,
    SendPan,
    SendMute,
    SendOutput,
    Plugins,
    PluginSettings,
    Input,
    SideChain,
    Active,
    Comments,
    Color,
    Groups,
}
impl TrackData {
    pub const ALL: [Self; 20] = [
        Self::Alternates,
        Self::Media,
        Self::ClipGain,
        Self::ClipEffects,
        Self::Volume,
        Self::Pan,
        Self::Mute,
        Self::Output,
        Self::SendVolume,
        Self::SendPan,
        Self::SendMute,
        Self::SendOutput,
        Self::Plugins,
        Self::PluginSettings,
        Self::Input,
        Self::SideChain,
        Self::Active,
        Self::Comments,
        Self::Color,
        Self::Groups,
    ];
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MainPlaylist {
    #[default]
    Replace,
    /// Only what lies under the new clips goes.
    Overlay,
    Leave,
}
/// Where the start of the source goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeMap {
    #[default]
    Absolute,
    Relative,
    /// To this frame of timecode.
    Start(u64),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Destination {
    #[default]
    None,
    New,
    /// One of the rows of the session that takes it.
    Track(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Mono,
    Stereo,
    /// A track for each side.
    Split,
}
/// A track as the dialog lists it: with both sides and all takes.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    pub name: String,
    pub kind: Kind,
    pub width: Width,
    /// What is heard, the left side first.
    pub tracks: Vec<usize>,
    /// The other takes and playlists.
    pub lanes: Vec<usize>,
    /// Those of the main lane.
    names: Vec<String>,
    /// How many takes are heard at once.
    heard: usize,
    /// The surround format of a Master Fader, which goes with that of its path.
    wide: Option<Layout>,
}
impl SessionRow {
    /// Only such tracks can take each other's data.
    pub fn fits(&self, other: &Self) -> bool {
        (self.kind, self.width, self.wide) == (other.kind, other.width, other.wide)
    }
    fn all(&self, lanes: bool) -> impl Iterator<Item = usize> {
        let more = self.lanes.iter().filter(move |_| lanes);
        self.tracks.iter().chain(more).copied()
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionData {
    /// One for each row of the source.
    pub to: Vec<Destination>,
    pub data: BTreeSet<TrackData>,
    pub main: MainPlaylist,
    pub map: TimeMap,
    /// Tempos and meters, in place of those that are here.
    pub tempo: bool,
    pub harmony: bool,
    pub markers: bool,
    /// Memory locations with a selection.
    pub memory: bool,
    pub windows: bool,
    /// Replace master saturation and the individual settings on mapped tracks.
    pub saturation: bool,
    /// New tracks go behind this one, or else to the end.
    pub after: Option<usize>,
    /// Recordings that cannot be used. Their tracks are made inactive.
    pub missing: BTreeSet<PathBuf>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    /// Where the new tracks are.
    pub tracks: BTreeSet<usize>,
    /// What is different from the source, or could not come along.
    pub notes: Vec<String>,
}

impl SessionData {
    /// Whether the other takes and playlists of each track come along.
    fn alternates(&self) -> bool {
        self.main != MainPlaylist::Leave && self.data.contains(&TrackData::Alternates)
    }
}

impl Session {
    pub fn session_rows(&self) -> Vec<SessionRow> {
        let shut = takes::shut(&self.tracks);
        let mut done = BTreeSet::new();
        let mut rows = Vec::new();
        for (i, track) in self.tracks.iter().enumerate() {
            let kind = track.kind();
            let Some(take) = track.take else {
                let master = track.routing.master.as_ref();
                let mono = track.pan.is_some_and(|p| p.right.is_none());
                let mono = master.map_or(mono, |m| m.mono);
                rows.push(SessionRow {
                    name: track.name.clone(),
                    kind,
                    width: if mono { Width::Mono } else { Width::Stereo },
                    tracks: vec![i],
                    lanes: vec![],
                    names: vec![track.name.clone()],
                    heard: 1,
                    wide: track.routing.wide.filter(|_| master.is_some()),
                });
                continue;
            };
            if !done.insert(take.group) {
                continue;
            }
            let mut lanes = BTreeMap::<u32, Vec<usize>>::new();
            for (n, t) in self.tracks.iter().enumerate() {
                if let Some(own) = t.take.filter(|t| t.group == take.group) {
                    lanes.entry(own.lane).or_default().push(n);
                }
            }
            for lane in lanes.values_mut() {
                lane.sort_by_key(|&n| self.tracks[n].take.map(|t| t.side));
            }
            let names = lanes.get(&0).map_or(vec![], |main| {
                main.iter().map(|&n| self.tracks[n].name.clone()).collect()
            });
            let open = lanes.iter().filter(|(_, l)| l.iter().any(|&n| !shut[n]));
            let open = open.map(|(n, _)| *n).collect::<Vec<_>>();
            let heard = open.first().copied().unwrap_or(0);
            let title = lanes.get(&0).and_then(|l| l.first()).copied().unwrap_or(i);
            let tracks = lanes.remove(&heard).unwrap_or_default();
            let first = tracks.first().map_or(track, |&n| &self.tracks[n]);
            let mono = first.pan.is_some_and(|p| p.right.is_none());
            rows.push(SessionRow {
                name: self.title(title).to_owned(),
                heard: open.len(),
                kind,
                width: match (tracks.len(), mono) {
                    (1, true) => Width::Mono,
                    (1, false) => Width::Stereo,
                    _ => Width::Split,
                },
                tracks,
                lanes: lanes.into_values().flatten().collect(),
                names,
                wide: None,
            });
        }
        rows
    }
    /// The files that an import would use.
    pub fn session_media(&self, what: &SessionData) -> BTreeSet<PathBuf> {
        let has = |d| what.data.contains(&d);
        let clips = what.main != MainPlaylist::Leave || has(TrackData::Media);
        let sounds = has(TrackData::Plugins) && has(TrackData::PluginSettings);
        let mut out = BTreeSet::new();
        for i in self.chosen_tracks(what) {
            let track = &self.tracks[i];
            for clip in track.clips.iter().filter(|_| clips) {
                out.extend(clip.sources().map(|(media, _)| media.to_owned()));
            }
            let own = track.inserts.iter().filter(|_| sounds);
            out.extend(own.filter_map(|i| Some(i.impulse.as_ref()?.media.clone())));
        }
        out
    }
    pub(super) fn chosen_tracks(&self, what: &SessionData) -> BTreeSet<usize> {
        let lanes = what.alternates();
        let rows = self.session_rows().into_iter().zip(&what.to);
        let rows = rows.filter(|(_, to)| **to != Destination::None);
        rows.flat_map(|(row, _)| row.all(lanes).collect::<Vec<_>>())
            .collect()
    }
    /// This source with all of its places at another rate. Its recordings are still to be
    /// converted. What a tempo had moved is taken as it is now. Also tells what has become
    /// shorter than a frame, which is left out.
    ///
    /// Each time goes to the nearest frame, so what touched still does. What belongs to a
    /// recording goes there by its time as well, and counts from where the recording begins
    /// then. `frames_at` is never less than the last of these.
    pub fn at_rate(&self, rate: u32, what: &SessionData) -> Result<(Self, Vec<String>)> {
        let mut gone = vec![];
        let mut doc = self.without_note_clips();
        let (from, to) = (i128::from(self.sample_rate.max(1)), i128::from(rate));
        let turn = |at: i128| (at * to + from / 2).div_euclid(from);
        let go = |at: u64| Ok(u64::try_from(turn(at.into()))?);
        doc.sample_rate = rate;
        doc.video = None;
        doc.minimum_frames = doc.minimum_frames.map(go).transpose()?;
        for spot in &mut doc.locations {
            spot.start = go(spot.start)?;
            spot.end = spot.end.map(go).transpose()?;
            let general = &mut spot.general;
            general.rolls = match general.rolls {
                Some([a, b]) => Some([go(a)?, go(b)?]),
                None => None,
            };
            if let Some(zoom) = &mut general.zoom {
                zoom.frames *= f64::from(rate) / f64::from(self.sample_rate.max(1));
            }
        }
        doc.locations.retain(|spot| {
            let stays = spot.end.is_none_or(|end| end > spot.start);
            if !stays && what.memory {
                let name = &spot.name;
                gone.push(format!(
                    "Memory location {name}: shorter than a frame at {rate} Hz"
                ));
            }
            stays
        });
        if let Some(song) = &mut doc.song {
            let song = Arc::make_mut(song);
            song.start = go(song.start)?;
            song.was.clear();
        }
        for t in &mut doc.tracks {
            t.homeless();
        }
        for i in self.chosen_tracks(what) {
            let track = &mut doc.tracks[i];
            track.frozen = None;
            track.props.delay.offset = i64::try_from(turn(track.props.delay.offset.into()))?;
            track.each_line(&mut |line| timebase::shift_line(line, &go))?;
            for clip in &mut track.clips {
                let corners = clip.corners();
                let zero = i128::from(clip.start) - i128::from(clip.offset);
                let own = |at: u64| Ok(u64::try_from(turn(zero + i128::from(at)) - turn(zero))?);
                let end = go(clip.end())?;
                clip.offset = own(clip.offset)?;
                clip.start = go(clip.start)?;
                clip.frames = end - clip.start;
                if let Some(f) = &mut clip.fades {
                    let (rises, falls) = (own(f.first + f.fade_in)?, own(f.end - f.fade_out)?);
                    (f.first, f.end) = (own(f.first)?, own(f.end)?);
                    (f.fade_in, f.fade_out) = (rises - f.first, f.end - falls);
                }
                clip.fades = clip.fades.filter(|f| f.end > f.first);
                let all = corners.iter().map(|c| c.map(turn));
                clip.put_corners(&all.collect::<Vec<_>>())?;
                let props = &mut clip.props;
                props.ungrouped.clear();
                props.sync = props.sync.map(own).transpose()?;
                if let Some(warp) = &mut props.warp {
                    warp.change_rate(go, own)
                        .map_err(|e| format!("{}: Elastic Audio at {rate} Hz: {e}", track.name))?;
                }
                let events = props
                    .events
                    .iter()
                    .copied()
                    .map(own)
                    .collect::<Result<BTreeSet<_>>>()?;
                if events.len() != props.events.len() {
                    return Err(
                        format!("{}: analysis events coincide at {rate} Hz", track.name).into(),
                    );
                }
                props.events = events;
                props.moved = i64::try_from(turn(props.moved.into()))?;
                let kept = props.bypassed.iter_mut().map(|b| &mut b.line);
                for line in kept.chain([&mut props.line]) {
                    let places = line.iter().map(|p| p.frame).collect::<Vec<_>>();
                    let places = timebase::shift_line(&places, &own)?;
                    let points = line.iter().zip(places);
                    *line = points.map(|(p, frame)| GainPoint { frame, ..*p }).collect();
                }
            }
            let (name, all) = (&track.name, track.clips.len());
            track.clips.retain(|c| c.frames > 0);
            if all > track.clips.len() {
                let count = all - track.clips.len();
                gone.push(format!(
                    "{name}: {count} clips shorter than a frame at {rate} Hz"
                ));
            }
        }
        Ok((doc, gone))
    }
    /// Take these data of another session in, all of them or none. The paths of
    /// its recordings have to lead there from this session.
    pub fn import_session(&mut self, source: &Self, what: &SessionData) -> Result<Imported> {
        // Its notes come along, and get new clips where those show.
        let source = &source.without_note_clips();
        if source.sample_rate != self.sample_rate {
            return Err(format!(
                "The source session has {} Hz and this one {} Hz",
                source.sample_rate, self.sample_rate
            )
            .into());
        }
        source.check_tracks()?;
        self.staged(|doc| {
            // Which takes are heard stays, whatever happens to their mutes.
            takes::remember(&mut doc.tracks);
            Import::new(doc, source.clone(), what)?.run()
        })
    }
}
/// Free names for the sides of one lane, which stay recognizable as such.
fn free(names: &[String], used: &mut BTreeSet<String>) -> Vec<String> {
    let title = match names {
        [left, right] => playlists::shared(left, right),
        [one] => Some(one.as_str()),
        _ => None,
    };
    let Some(title) = title else {
        // They have nothing in common.
        return names
            .iter()
            .flat_map(|n| free(std::slice::from_ref(n), used))
            .collect();
    };
    let titles = (1..).map(|n| match n {
        1 => title.to_owned(),
        n => format!("{title} {n}"),
    });
    let title = playlists::free_title(names.len(), titles, used);
    playlists::sided(names.len(), &title)
}
/// Gives the level, the place or the mute of one track or send to another, with
/// where it rests while automation is off.
macro_rules! hand_over {
    ($to:expr, $from:expr, $($still:ident).+, $volume:expr, $pan:expr, $mute:expr) => {
        let (to, from) = ($to, $from);
        let mut still = to.$($still).+;
        if $volume {
            (to.gain, to.gain_points) = (from.gain, from.gain_points.clone());
 to.set_trim_points(from.trim_points().clone());
            if let (Some(to), Some(from)) = (&mut still, from.$($still).+) {
                to.gain = from.gain;
            }
        }
        if $pan {
            (to.pan, to.pan_points) = (from.pan, from.pan_points.clone());
            if let (Some(to), Some(from)) = (&mut still, from.$($still).+) {
                to.pan = from.pan;
            }
        }
        if $mute {
            (to.mute, to.mute_points) = (from.mute, from.mute_points.clone());
        }
        to.$($still).+ = still;
    };
}

/// Says that this bus or output has other channels here than in the source.
fn other_format(name: &str, there: Option<Layout>, here: Option<Layout>) -> Option<String> {
    let title = |wide: Option<Layout>| wide.map_or("stereo", Layout::name);
    let (there, here) = (title(there), title(here));
    (there != here).then(|| format!("{name} is {here} here, and {there} in the source session"))
}

/// What tells one kind of plug-in from another.
fn identity(i: &plugins::Insert) -> impl PartialEq {
    let foreign = i.foreign.as_ref();
    let foreign = foreign.map(|f| (f.format.clone(), f.id.clone()));
    (i.plugin.clone(), i.compatibility.clone(), foreign)
}
/// The plug-in without anything that was set on it.
fn bare(i: &plugins::Insert) -> plugins::Insert {
    plugins::Insert {
        plugin: i.plugin.clone(),
        compatibility: i.compatibility.clone(),
        foreign: i.foreign.clone().map(|f| plugins::Foreign {
            values: Default::default(),
            automated: Default::default(),
            state: None,
            ..f
        }),
        ..Default::default()
    }
}

struct Import<'a> {
    doc: &'a mut Session,
    src: Session,
    what: &'a SessionData,
    rows: Vec<SessionRow>,
    own: Vec<SessionRow>,
    /// All that comes along.
    chosen: BTreeSet<usize>,
    /// What each track of the source is called here. None if nothing stands for it.
    names: BTreeMap<String, Option<String>>,
    groups: BTreeMap<u8, u8>,
    /// How many memory locations were here before.
    places: usize,
    folders: BTreeMap<u32, u32>,
    home: Option<u32>,
    notes: Vec<String>,
}
impl<'a> Import<'a> {
    fn new(doc: &'a mut Session, src: Session, what: &'a SessionData) -> Result<Self> {
        let (rows, own) = (src.session_rows(), doc.session_rows());
        if rows.len() != what.to.len() {
            return Err("the tracks of the source session have changed".into());
        }
        let has = |d| what.data.contains(&d);
        if (has(TrackData::PluginSettings) || has(TrackData::SideChain)) && !has(TrackData::Plugins)
        {
            return Err(ALONE.into());
        }
        let mut taken = BTreeSet::new();
        for (row, to) in rows.iter().zip(&what.to) {
            let here = match to {
                Destination::None => continue,
                Destination::Track(n) => own.get(*n),
                Destination::New => None,
            };
            let kept = here.is_none() && what.alternates();
            for one in here.into_iter().chain((!kept).then_some(row)) {
                if one.heard > 1 {
                    return Err(format!(
                        "Several takes of {} are heard at once, which only a new track with its alternate playlists can take over. Choose one of the takes first.",
                        one.name
                    )
                    .into());
                }
            }
            let Destination::Track(n) = to else { continue };
            let to = own.get(*n).ok_or("a destination track is missing")?;
            if !row.fits(to) {
                return Err(
                    format!("{} and {} are different kinds of track", row.name, to.name).into(),
                );
            }
            // Its recordings are of certain speakers.
            let pair = |doc: &Session, row: &SessionRow| {
                let first = row.tracks.first().and_then(|i| doc.tracks.get(*i));
                first.and_then(|t| t.routing.pair)
            };
            if what.main != MainPlaylist::Leave && pair(&src, row) != pair(doc, to) {
                return Err(format!(
                    "{} and {} are for different speakers. Import the recordings as a new track.",
                    row.name, to.name
                )
                .into());
            }
            if !taken.insert(n) {
                return Err(format!("two source tracks go to {}", to.name).into());
            }
            for &i in to.tracks.iter() {
                doc.tracks[i].thawed()?;
            }
            if what.main == MainPlaylist::Overlay && row.kind == Kind::Instrument {
                return Err(format!(
                    "{} has notes, which replace those of a track or stay behind. Choose another main playlist option.",
                    row.name
                )
                .into());
            }
            if what.main == MainPlaylist::Overlay {
                let clips = |i: &usize| &src.tracks[*i].clips;
                let spans = |i| clips(i).iter().map(|c| (c.start, c.frames));
                if !row
                    .tracks
                    .iter()
                    .all(|i| spans(i).eq(spans(&row.tracks[0])))
                {
                    return Err(format!(
                        "The sides of {} have different clips, which cannot be laid over others. Choose another main playlist option.",
                        row.name
                    )
                    .into());
                }
                let mut files = row.tracks.iter().flat_map(clips).flat_map(|c| c.sources());
                if files.any(|(media, _)| what.missing.contains(media)) {
                    return Err(format!(
                        "Recordings of {} cannot be used, and laying them over {} would silence all of it. Choose another main playlist option.",
                        row.name, to.name
                    )
                    .into());
                }
            }
        }
        let chosen = src.chosen_tracks(what);
        let other = what.saturation
            || what.harmony
            || what.tempo
            || what.markers
            || what.memory
            || what.windows;
        if chosen.is_empty() && !other {
            return Err("choose a destination for a track first".into());
        }
        let after = what.after.and_then(|i| doc.tracks.get(i));
        let home = after.and_then(|t| match t.props.folder {
            Some(f) if !f.closed => Some(f.id),
            _ => t.props.within,
        });
        Ok(Self {
            doc,
            src,
            what,
            rows,
            own,
            chosen,
            names: BTreeMap::new(),
            groups: BTreeMap::new(),
            places: 0,
            folders: BTreeMap::new(),
            home,
            notes: vec![],
        })
    }
    fn has(&self, data: TrackData) -> bool {
        self.what.data.contains(&data)
    }
    fn run(mut self) -> Result<Imported> {
        if self.what.saturation {
            self.src.grouping.saturation.validate()?;
            self.doc.grouping.saturation = self.src.grouping.saturation;
        }
        for &i in &self.chosen {
            let track = &mut self.src.tracks[i];
            if track.frozen.take().is_some() {
                let name = &track.name;
                self.notes
                    .push(format!("{name}: was frozen and comes in unfrozen"));
            }
        }
        self.loosen();
        let lag = self.lag()?;
        self.shift(lag)?;
        self.locate(lag)?;
        let harmony = self.time(lag)?;
        self.overlay()?;
        let chosen = &self.chosen;
        let tracks = self.src.tracks.iter_mut().enumerate();
        let clips = tracks.filter(|(i, _)| chosen.contains(i));
        self.doc
            .renew_groups(clips.flat_map(|(_, t)| &mut t.clips))?;
        self.group()?;
        // What masters did in the source is compared with the result.
        let source = self.src.clone();
        let tracks = self.place()?;
        if self.what.harmony {
            self.replace_harmony(harmony)?;
        }
        self.views()?;
        self.compare(&source);
        self.doc.check_mix()?;
        Ok(Imported {
            tracks,
            notes: self.notes,
        })
    }
    /// Name the masters and folders that change a track there and not here.
    fn compare(&mut self, source: &Session) {
        let place = |name: &str| {
            let new = self.names.get(name)?.as_deref()?;
            self.doc.tracks.iter().position(|t| t.answers_to(new))
        };
        let mut notes = BTreeSet::new();
        for &i in self.chosen.iter().filter(|&&i| !source.is_aside(i)) {
            let Some(here) = place(&source.tracks[i].name) else {
                continue;
            };
            let mut kept = self.doc.masters(here);
            kept.extend(self.doc.reaching(here));
            kept.extend(self.doc.folder_chain(here).unwrap_or_default());
            let leads = source.masters(i);
            let mut all = source.reaching(i);
            all.extend(&leads);
            let folders = source.folder_chain(i).unwrap_or_default();
            all.extend(folders.iter().filter(|&&f| source.tracks[f].props.inactive));
            for m in all.into_iter().filter(|&m| m != i) {
                let master = &source.tracks[m];
                let moves = leads.contains(&m) && (master.level() != 1. || master.is_ridden());
                let mutes = master.stays_mute() || master.is_switched() || master.props.inactive;
                if (moves || mutes) && !place(&master.name).is_some_and(|m| kept.contains(&m)) {
                    notes.insert(format!(
                        "{}: {} controls it in the source session, and not here",
                        self.doc.title(here),
                        master.name
                    ));
                }
            }
        }
        self.notes.extend(notes);
    }
    /// Without its playlist only the recordings of a track are of use.
    fn loosen(&mut self) {
        if self.what.main != MainPlaylist::Leave {
            return;
        }
        for &i in &self.chosen {
            for mut clip in std::mem::take(&mut self.src.tracks[i].clips) {
                let there = clip.sources().all(|(m, _)| !self.what.missing.contains(m));
                if !self.what.data.contains(&TrackData::Media) || !there {
                    continue;
                }
                (clip.start, clip.muted) = (0, false);
                clip.props.groups.clear();
                clip.props.ungrouped.clear();
                clip.props.layer = 0;
                if !self.what.data.contains(&TrackData::ClipEffects) {
                    clip.props.effects = None;
                }
                if !self.what.data.contains(&TrackData::ClipGain) {
                    (clip.gain, clip.props.line) = (1., Default::default());
                }
                if !self.doc.loose.contains(&clip) {
                    self.doc.loose.push(clip);
                }
            }
        }
    }
    /// How much later everything goes than it was in the source.
    fn lag(&self) -> Result<i64> {
        let hz = self.doc.sample_rate;
        self.src.timecode.validate()?;
        let here = self.doc.timecode.origin(hz);
        let there = match self.what.map {
            TimeMap::Absolute => self.src.timecode.origin(hz),
            TimeMap::Relative => here,
            TimeMap::Start(frame) => self.doc.timecode.rate.sample_of(frame, hz),
        };
        Ok(i64::try_from(i128::from(there) - i128::from(here))?)
    }
    fn shift(&mut self, lag: i64) -> Result<()> {
        let by = lag.unsigned_abs();
        for &i in &self.chosen {
            let track = &mut self.src.tracks[i];
            for clip in &mut track.clips {
                let Some(start) = clip.start.checked_add_signed(lag) else {
                    return Err(match lag < 0 {
                        true => format!(
                            "A clip on {} would lie before the start of this session. Choose another timecode mapping.",
                            track.name
                        ),
                        false => format!("A clip on {} would lie beyond the timeline", track.name),
                    }
                    .into());
                };
                clip.start = start;
            }
        }
        match lag {
            0 => {}
            1.. => drop(self.src.open_automation(&self.chosen, 0, by)?),
            _ => drop(self.src.close_automation(&self.chosen, 0..by)?),
        }
        Ok(())
    }
    fn locate(&mut self, lag: i64) -> Result<()> {
        let numbers = self.doc.locations.iter().map(|l| l.number);
        let mut last = numbers.max().unwrap_or(0);
        self.places = self.doc.locations.len();
        for mut spot in std::mem::take(&mut self.src.locations) {
            let timeless = spot.general.timeless;
            let wanted = match spot.end.is_some() || timeless {
                true => self.what.memory,
                false => self.what.markers,
            };
            let lag = if timeless { 0 } else { lag };
            if !wanted {
                continue;
            }
            let Some(start) = spot.start.checked_add_signed(lag) else {
                self.notes.push(format!(
                    "Marker {} ({}) would lie outside this session and is left out",
                    spot.number, spot.name
                ));
                continue;
            };
            spot.start = start;
            spot.end = spot.end.and_then(|end| end.checked_add_signed(lag));
            last = last.checked_add(1).ok_or("too many memory locations")?;
            spot.number = last;
            self.doc.locations.push(spot);
        }
        Ok(())
    }
    /// Window configurations, and what the new memory locations recall, in the names and
    /// numbers that are in force here. What is not here is left out.
    fn views(&mut self) -> Result<()> {
        let mut numbers = BTreeMap::new();
        let all = std::mem::take(&mut self.src.grouping.configurations);
        for mut one in all.into_iter().filter(|_| self.what.windows) {
            let here = &mut self.doc.grouping.configurations;
            let free = |n: &u8| here.iter().all(|c| c.number != *n);
            let number = (1..=MOST_CONFIGURATIONS).find(free);
            let number = number.ok_or("too many window configurations")?;
            numbers.insert(one.number, number);
            one.number = number;
            here.push(one);
            here.sort_by_key(|c| c.number);
        }
        for place in &mut self.doc.locations[self.places..] {
            let general = &mut place.general;
            // A track that did not come along is none of those here, whatever its name.
            general.rename(|n| self.names.get(n).cloned().flatten());
            general.hidden.take_if(|all| all.is_empty());
            general.heights.take_if(|all| all.is_empty());
            general.windows = general.windows.and_then(|n| numbers.get(&n).copied());
            general.groups = general.groups.take().map(|on| {
                let here = |(id, on)| Some((*self.groups.get(&id)?, on));
                on.into_iter().filter_map(here).collect::<Enabled>()
            });
            general.groups.take_if(|on| on.is_empty());
        }
        Ok(())
    }
    fn replace_harmony(&mut self, changes: Vec<midi::Event>) -> Result<()> {
        if changes.is_empty() {
            return Err("the source has no key signatures or chord symbols".into());
        }
        let mut first = None;
        for (i, track) in self.doc.tracks.iter_mut().enumerate() {
            let Some(sheet) = track.midi.as_ref() else {
                continue;
            };
            for e in sheet.events.iter().filter(|e| midi::Harmony::tagged(e)) {
                if midi::Harmony::read(e).is_none() {
                    return Err("the destination contains an unknown key signature or chord".into());
                }
            }
            if sheet
                .events
                .iter()
                .any(|e| midi::Harmony::read(e).is_some())
            {
                track.thawed()?;
                let sheet = track.midi.as_mut().ok_or("missing MIDI sheet")?;
                Arc::make_mut(&mut sheet.events).retain(|e| midi::Harmony::read(e).is_none());
            }
            if track.frozen.is_none() {
                first.get_or_insert(i);
            }
        }
        let index =
            first.ok_or("create or import an unfrozen MIDI track for the key and chord map")?;
        let sheet = self.doc.tracks[index]
            .midi
            .as_mut()
            .ok_or("missing destination MIDI sheet")?;
        let rows = Arc::make_mut(&mut sheet.events);
        let mut end = rows.pop().ok_or("missing MIDI track end")?;
        rows.extend(changes);
        rows.sort_by_key(|e| e.tick);
        end.tick = end.tick.max(rows.last().map_or(0, |e| e.tick));
        rows.push(end);
        Score::compile(self.doc)?;
        Ok(())
    }
    /// Bring the bars over, and the notes to the bars they will be in.
    fn time(&mut self, lag: i64) -> Result<Vec<midi::Event>> {
        let leaves = self.what.main == MainPlaylist::Leave;
        let sheets = self.chosen.iter().copied();
        let sheets = sheets.filter(|&i| self.src.tracks[i].midi.is_some());
        let mut sheets = sheets.collect::<Vec<_>>();
        let new = |i: usize| {
            let mut all = self.rows.iter().zip(&self.what.to);
            all.any(|(r, to)| *to == Destination::New && r.tracks.contains(&i))
        };
        // Nothing of the others reaches a track that keeps its notes.
        sheets.retain(|&i| !leaves || new(i));
        let more = sheets.iter().any(|&i| new(i));
        if sheets.is_empty() && !self.what.tempo && !self.what.harmony {
            return Ok(vec![]);
        }
        let source = self
            .src
            .tracks
            .iter()
            .filter_map(|t| t.midi.as_ref())
            .flat_map(|m| m.events.iter());
        if !self.what.harmony
            && source
                .clone()
                .any(|e| e.meta == Some(0x59) || midi::Harmony::read(e).is_some())
        {
            self.notes
                .push("Key signatures and chord symbols are left out".into());
        }
        if source.clone().any(|e| matches!(e.meta, Some(6 | 7))) {
            self.notes.push("MIDI track markers are left out".into());
        }
        let before = Score::compile(&self.src)?;
        let from = self.src.ppq().unwrap_or(960);
        let song = self.src.gathered();
        // Notes that are here keep their ticks.
        let held = self
            .doc
            .tracks
            .iter()
            .find_map(|t| Some(t.midi.as_ref()?.ppq));
        let own = held.or(self.doc.ppq().filter(|_| !self.what.tempo));
        let ppq = own.unwrap_or(from);
        let scaled = |tick: u64| -> Result<u64> {
            let long = u128::from(tick) * u128::from(ppq) + u128::from(from) / 2;
            Ok(u64::try_from(long / u128::from(from))?)
        };
        let begins = i128::from(song.start) + i128::from(lag);
        let by = if self.what.tempo {
            self.doc.require_conductor()?;
            if self.src.manual_tempo().is_some() {
                return Err(
                    "Enable the Conductor in the source session before importing its tempo map"
                        .into(),
                );
            }
            let mut song = song.clone();
            song.start = u64::try_from(begins).map_err(|_| {
                "The first bar of the source session would lie before the start of this one. Choose another timecode mapping."
            })?;
            for event in &mut song.events {
                event.tick = scaled(event.tick)?;
            }
            for tick in &mut song.spread {
                *tick = scaled(*tick)?;
            }
            // A valid pair can still acquire another BPM if an unrelated
            // event lands on its endpoint before the last-change pass.
            if ppq < from && !self.src.grouping.tempo_links.is_empty() {
                let endpoints: BTreeSet<_> = self
                    .src
                    .grouping
                    .tempo_links
                    .iter()
                    .flatten()
                    .copied()
                    .collect();
                for pair in before.tempo_events().windows(2) {
                    let (a, b) = (pair[0].0, pair[1].0);
                    if scaled(a)? == scaled(b)?
                        && (endpoints.contains(&a) || endpoints.contains(&b))
                    {
                        return Err("The destination tick resolution would merge a continuous tempo endpoint with another tempo event".into());
                    }
                }
            }
            // Of changes that fall together the last one counts.
            let all = std::mem::take(&mut song.events);
            for event in all {
                song.events
                    .retain(|e| (e.tick, e.meta) != (event.tick, event.meta));
                song.events.push(event);
            }
            song.ppq = ppq;
            self.doc.bar_offset = self.src.bar_offset;
            self.doc.grouping.tempo_links = self
                .src
                .grouping
                .tempo_links
                .iter()
                .map(|&[from, to]| Ok([scaled(from)?, scaled(to)?]))
                .collect::<Result<Vec<_>>>()?;
            self.doc.put_song(song)?;
            0
        } else {
            if !leaves
                && (before.tempos() != Score::compile(self.doc)?.tempos()
                    || self.doc.grouping.tempo_links != self.src.grouping.tempo_links)
            {
                self.notes.push(
                    "The tempos differ: notes follow the bars of this session, and audio and automation keep their times"
                        .into(),
                );
            }
            let mut probe = self.doc.clone();
            if probe.ppq().is_none() {
                probe.song = Some(Arc::new(Song {
                    start: 0,
                    ppq,
                    events: vec![],
                    spread: vec![],
                    was: vec![],
                }));
            }
            let score = Score::compile(&probe)?;
            let start = i128::from(probe.song.as_ref().map_or(0, |s| s.start));
            match u64::try_from(begins) {
                Ok(frame) if begins >= start => i128::from(score.tick_at_frame(frame)?),
                _ => {
                    let tempo = score.tempo_events().first().map_or(500_000, |t| t.2);
                    let beat = i128::from(tempo) * i128::from(self.doc.sample_rate);
                    -(((start - begins) * i128::from(ppq) * 1_000_000 + beat / 2) / beat)
                }
            }
        };
        let mut harmony = Vec::new();
        if self.what.harmony {
            let mut seen = BTreeSet::new();
            for event in source {
                if midi::Harmony::read(event).is_none() {
                    if midi::Harmony::tagged(event) {
                        return Err("the source contains an unknown key signature or chord".into());
                    }
                    continue;
                }
                let mut change = event.clone();
                change.tick = u64::try_from(i128::from(scaled(event.tick)?) + by)
                    .map_err(|_| "a key or chord falls outside the destination timeline")?;
                if !seen.insert((change.tick, change.meta)) {
                    return Err("two key signatures or chords share a destination tick".into());
                }
                harmony.push(change);
            }
        }
        for i in sheets {
            let name = &self.src.tracks[i].name;
            let Some(sheet) = &self.src.tracks[i].midi else {
                continue;
            };
            let mut events = Vec::with_capacity(sheet.events.len());
            // Where the notes that still sound begin, there and here.
            let mut open = BTreeMap::<_, std::collections::VecDeque<(u64, u64)>>::new();
            let (mut last, mut early, mut late) = (0, 0, 0);
            for event in sheet.events.iter() {
                let ends = event.meta == Some(0x2f);
                if tracks::conducts(event)
                    || midi::Harmony::read(event).is_some()
                    || leaves && event.status != 0xff
                {
                    continue;
                }
                let mut event = event.clone();
                let tick = i128::from(scaled(event.tick)?) + by;
                if tick < 0 && matches!(event.status >> 4, 8 | 9) {
                    return Err(format!(
                        "Notes on {name} would lie before the start of this session. Choose another timecode mapping."
                    )
                    .into());
                }
                if tick < 0 && (event.status != 0xff || matches!(event.meta, Some(1 | 5))) {
                    early += 1;
                }
                let own = event.tick;
                let nearest = u64::try_from(tick.max(0))?;
                // Fewer ticks may not change the order, nor leave a note without length.
                let mut at = nearest.max(last);
                if matches!(event.status >> 4, 8 | 9) {
                    let key = (event.status & 15, event.data.first().copied());
                    let open = open.entry(key).or_default();
                    if event.on() {
                        open.push_back((own, at));
                    } else if let Some((from, on)) = open.pop_front()
                        && own > from
                    {
                        at = at.max(on + 1);
                    }
                }
                late += u64::from(at != nearest && !ends);
                if ends {
                    // Notes without an end of their own sound up to here.
                    let held = open.values().flatten().filter(|(from, _)| own > *from);
                    let held = held.map(|(_, on)| on + 1).max().unwrap_or(0);
                    late += u64::from(held > at);
                    at = at.max(held);
                }
                last = at;
                event.tick = if leaves && ends { 0 } else { at };
                if let Some(was) = &mut event.was {
                    let far = |ticks: i64| -> Result<i64> {
                        Ok(i64::try_from(scaled(ticks.unsigned_abs())?)? * ticks.signum())
                    };
                    was.start = was.start.map(far).transpose()?;
                    was.length = was
                        .length
                        .map(|l| Ok(scaled(l)?.max(1)) as Result<_>)
                        .transpose()?;
                }
                events.push(event);
            }
            if let Some(end) = events.pop() {
                let last = events.last().map_or(0, |e| e.tick);
                let tick = end.tick.max(last);
                events.push(midi::Event { tick, ..end });
            }
            if early > 0 {
                self.notes.push(format!(
                    "{name}: {early} MIDI events would lie ahead of the start and move to it"
                ));
            }
            if late > 0 {
                self.notes.push(format!(
                    "{name}: {late} MIDI events are too close together for the resolution of this session and come later"
                ));
            }
            if let Some(sheet) = &mut self.src.tracks[i].midi {
                (sheet.format, sheet.ppq) = (1, ppq);
                sheet.events = Arc::new(events);
            }
        }
        let all = self.doc.tracks.iter_mut().filter(|_| more);
        for sheet in all.filter_map(|t| t.midi.as_mut()) {
            sheet.format = 1;
        }
        Ok(harmony)
    }
    /// Make room for the clips that are laid over others.
    fn overlay(&mut self) -> Result<()> {
        if self.what.main != MainPlaylist::Overlay {
            return Ok(());
        }
        for (row, to) in self.rows.iter().zip(&self.what.to) {
            let Destination::Track(n) = to else { continue };
            let tracks = self.own[*n].tracks.iter().copied().collect();
            let all = row.tracks.iter().flat_map(|&i| &self.src.tracks[i].clips);
            for clip in all {
                self.doc
                    .clear_range(&tracks, clip.start..clip.end(), false)?;
            }
        }
        Ok(())
    }
    /// Groups that a track of the import is in, or a master leads.
    fn group(&mut self) -> Result<()> {
        if !self.has(TrackData::Groups) {
            return Ok(());
        }
        let tracks = self.chosen.iter().map(|&i| &self.src.tracks[i].props);
        let used = tracks.flat_map(|p| p.groups.iter().copied().chain(p.vca.and_then(|v| v.group)));
        for id in used.collect::<BTreeSet<_>>() {
            let Some(mut group) = self.src.group(id) else {
                continue;
            };
            let free = Some(id).filter(|&id| !self.doc.has_group(id));
            let Some(new) = free.or_else(|| self.doc.free_group()) else {
                self.notes.push(format!(
                    "Group {} is left out, as no letter is free",
                    group.name
                ));
                continue;
            };
            group.id = new;
            let list = &mut self.doc.grouping.groups;
            list.insert(list.partition_point(|g| g.id < new), group);
            self.groups.insert(id, new);
        }
        Ok(())
    }
    /// Put the tracks where they go. Returns the places of new ones.
    fn place(&mut self) -> Result<BTreeSet<usize>> {
        let lanes = self.what.alternates();
        let mut used = self.doc.titles();
        // Those that are here have their groups before new ones get theirs.
        let mut mains = BTreeMap::new();
        for (row, to) in self.rows.iter().zip(&self.what.to) {
            let Destination::Track(n) = to else { continue };
            if !lanes || row.lanes.is_empty() {
                continue;
            }
            // The others belong to the main lane, which need not be heard.
            let first = self.own[*n].tracks[0];
            let own = self.doc.tracks[first].take;
            let main = own.and_then(|t| self.doc.lane_sides(t.group, 0).first().copied());
            let main = main.unwrap_or(first);
            match row.lanes.iter().any(|&i| self.src.is_aside(i)) {
                true => self.doc.enroll_main(main)?,
                false => self.doc.lead_takes(main)?,
            };
            mains.insert(*n, main);
        }
        let takes = self.doc.tracks.iter().filter_map(|t| t.take);
        let mut group = takes.map(|t| t.group).max().unwrap_or(0);
        let mut folder = self.doc.free_folder()?;
        // Everything needs its name before anything refers to it.
        let mut called = BTreeMap::<usize, String>::new();
        for (row, to) in self.rows.iter().zip(&self.what.to) {
            let new = match to {
                Destination::None => continue,
                Destination::New if lanes => self.name_lanes(row.all(true), &mut used),
                Destination::New => {
                    let names = match row.names.len() == row.tracks.len() {
                        true => row.names.clone(),
                        false => row
                            .tracks
                            .iter()
                            .map(|&i| self.src.tracks[i].name.clone())
                            .collect(),
                    };
                    let names = free(&names, &mut used);
                    row.tracks.iter().copied().zip(names).collect()
                }
                Destination::Track(n) => {
                    let to = self.own[*n].tracks.iter();
                    let to = to.map(|&i| self.doc.tracks[i].name.clone());
                    let mut new = row.tracks.iter().copied().zip(to).collect::<Vec<_>>();
                    if lanes {
                        new.extend(self.name_lanes(row.lanes.iter().copied(), &mut used));
                    }
                    new
                }
            };
            // A take that stays behind is stood in for by the same side of what comes.
            let side = |i: usize| self.src.tracks[i].take.map_or(0, |t| t.side);
            for i in row.all(true).filter(|&i| !self.src.is_aside(i)) {
                let mut own = new.iter().filter(|(n, _)| row.tracks.contains(n));
                let same = own.find(|(n, _)| side(*n) == side(i));
                let old = self.src.tracks[i].name.clone();
                self.names.insert(old, same.map(|(_, name)| name.clone()));
            }
            // Nothing listens to a playlist that is not showing.
            for (i, name) in new.iter().filter(|(i, _)| !self.src.is_aside(*i)) {
                let old = &self.src.tracks[*i].name;
                self.names.insert(old.clone(), Some(name.clone()));
            }
            called.extend(new);
            let own = row
                .tracks
                .first()
                .and_then(|&i| self.src.tracks[i].props.folder);
            if let Some(f) = own {
                let id = match to {
                    Destination::Track(n) => {
                        let to = self.own[*n].tracks.first();
                        to.and_then(|&i| self.doc.tracks[i].props.folder)
                            .map_or(0, |f| f.id)
                    }
                    _ => {
                        folder = folder.checked_add(1).ok_or("folder limit")?;
                        folder - 1
                    }
                };
                self.folders.insert(f.id, id);
            }
        }

        let count = self.doc.tracks.len();
        let mut made = Vec::new();
        let mut anchors = Vec::new();
        // The Master Faders here, with those of the source that they get their paths from.
        let mut masters = Vec::new();
        let last = count.saturating_sub(1);
        let after = self.what.after.filter(|&i| i < count).unwrap_or(last);
        let after = self.doc.sides(after).last().copied().unwrap_or(after);
        let rows = self.rows.clone();
        for (row, to) in rows.iter().zip(&self.what.to) {
            match *to {
                Destination::None => {}
                Destination::New => {
                    // The main take goes ahead of the others, whichever is heard.
                    let all = row.all(lanes).collect::<BTreeSet<_>>();
                    let whole = lanes && !row.lanes.is_empty();
                    if whole || row.width == Width::Split {
                        group = group.checked_add(1).ok_or("take group limit")?;
                    }
                    let shut = takes::shut(&self.src.tracks);
                    for i in all {
                        let mut new = self.fresh(i, called.get(&i).ok_or("a name is missing")?)?;
                        let old = &self.src.tracks[i];
                        new.take = old.take.filter(|t| whole || t.side != 0).map(|t| Take {
                            group,
                            lane: if whole { t.lane } else { 0 },
                            ..t
                        });
                        new.props.chosen = whole && old.props.chosen;
                        if !whole {
                            new.props.playlist = None;
                        }
                        // Only this says which take is heard.
                        if whole && shut[i] && !old.props.aside {
                            new.mute = true;
                        }
                        new.props.within = self.around(i);
                        masters.push((count + made.len(), i));
                        made.push(new);
                        anchors.push(after);
                    }
                }
                Destination::Track(n) => {
                    let to = self.own[n].tracks.clone();
                    for (&i, &target) in row.tracks.iter().zip(&to) {
                        self.replace(i, target)?;
                        masters.push((target, i));
                    }
                    if !lanes || row.lanes.is_empty() {
                        continue;
                    }
                    let main = *mains.get(&n).ok_or("a track is missing")?;
                    let home = self.doc.tracks[main].take.map_or(0, |t| t.group);
                    let within = self.doc.tracks[main].props.within;
                    let mut last = self.doc.last_playlist(main).unwrap_or(0);
                    let all = self.doc.tracks.iter().filter_map(|t| t.take);
                    let top = all.filter(|t| t.group == home).map(|t| t.lane).max();
                    let mut numbers = BTreeMap::new();
                    for &i in &row.lanes {
                        let mut new = self.fresh(i, called.get(&i).ok_or("a name is missing")?)?;
                        let old = self.src.tracks[i].take.ok_or("a take is missing")?;
                        let next = top
                            .unwrap_or(0)
                            .checked_add(1 + u32::try_from(numbers.len())?);
                        let next = next.ok_or("take number limit")?;
                        if new.props.aside && !numbers.contains_key(&old.lane) {
                            last = last.checked_add(1).ok_or("playlist number limit")?;
                        }
                        new.take = Some(Take {
                            group: home,
                            lane: *numbers.entry(old.lane).or_insert(next),
                            side: old.side,
                        });
                        new.mute = !new.props.aside;
                        new.props.chosen = false;
                        // Takes get theirs with the first edit of playlists.
                        new.props.playlist = new.props.aside.then_some(last);
                        new.props.within = within;
                        made.push(new);
                        anchors.push(*to.last().ok_or("a track is missing")?);
                    }
                }
            }
        }
        self.doc.tracks.extend(made);
        for (to, from) in masters {
            self.lead(to, from);
        }
        if count == 0 {
            let places = self.doc.arrange();
            return Ok(places.into_iter().collect());
        }
        Ok(self.doc.weave(count, &anchors))
    }
    /// Gives a Master Fader the path that one of the source has, if that is free here and
    /// has its channels. Otherwise it keeps its own.
    fn lead(&mut self, to: usize, from: usize) {
        let Some(master) = &self.src.tracks[from].routing.master else {
            return;
        };
        if !self.has(TrackData::Output) {
            return;
        }
        let name = master.path.name();
        let path = match &master.path {
            MasterPath::To(name) => self.bus(name).map(MasterPath::To),
            path => Some(path.clone()),
        };
        let done = path
            .ok_or_else(|| format!("{name} is not here").into())
            .and_then(|path| self.doc.lead_path(to, path));
        if let Err(why) = done {
            let own = &self.doc.tracks[to];
            let kept = own.routing.master.as_ref().map_or("", |m| m.path.name());
            self.notes
                .push(format!("{}: its path stays {kept}, as {why}", own.name));
        }
    }
    /// Free names for whole lanes, with both sides of each together.
    fn name_lanes(
        &self,
        tracks: impl Iterator<Item = usize>,
        used: &mut BTreeSet<String>,
    ) -> Vec<(usize, String)> {
        let mut lanes = BTreeMap::<u32, Vec<usize>>::new();
        for i in tracks {
            let lane = self.src.tracks[i].take.map_or(0, |t| t.lane);
            lanes.entry(lane).or_default().push(i);
        }
        let mut out = vec![];
        for mut lane in lanes.into_values() {
            lane.sort_by_key(|&i| self.src.tracks[i].take.map(|t| t.side));
            let names = lane.iter().map(|&i| self.src.tracks[i].name.clone());
            let names = free(&names.collect::<Vec<_>>(), used);
            out.extend(lane.into_iter().zip(names));
        }
        out
    }
    /// The folder of a new track: the closest one around it that came along.
    fn around(&self, i: usize) -> Option<u32> {
        let chain = self.src.folder_chain(i).unwrap_or_default().into_iter();
        let ids = chain.filter_map(|f| Some(self.src.tracks[f].props.folder?.id));
        let mut ids = ids.filter_map(|id| self.folders.get(&id));
        ids.next().copied().or(self.home)
    }
    /// The bus or output that this one is here. One is never taken for the other.
    fn bus(&self, name: &str) -> Option<String> {
        let own = |t: &&Track| t.name == name && t.routing.auxiliary;
        if self.src.tracks.iter().any(|t| own(&t)) {
            let here = || self.doc.tracks.iter().any(|t| own(&t));
            return match self.names.get(name) {
                Some(new) => new.clone(),
                None => here().then(|| name.to_owned()),
            };
        }
        let output = |doc: &Session| doc.outputs.iter().find(|o| o.name == name).cloned();
        let (there, here) = (output(&self.src)?, output(self.doc)?);
        (there.stereo == here.stereo).then(|| name.to_owned())
    }
    /// Says that the bus or output by this name has other channels here, as `here`.
    fn format(&self, label: &str, name: &str, here: &str) -> Option<String> {
        let format = |doc: &Session, name: &str| {
            let own = |t: &&Track| t.routing.auxiliary && t.name == name;
            let bus = doc.tracks.iter().find(own).map(|t| t.routing.wide);
            let output = || doc.outputs.iter().find(|o| o.name == name).map(|o| o.wide);
            bus.or_else(output)
        };
        let (there, here) = (format(&self.src, name)?, format(self.doc, here)?);
        other_format(name, there, here).map(|told| format!("{label}: {told}"))
    }
    /// Says that an output of this name plays on other channels here.
    fn channels(&self, label: &str, name: &str) -> Option<String> {
        let first = |doc: &Session| {
            let output = doc.outputs.iter().find(|o| o.name == name)?;
            Some(u32::from(output.first) + 1)
        };
        if self
            .src
            .tracks
            .iter()
            .any(|t| t.routing.auxiliary && t.name == name)
        {
            return None;
        }
        let (there, here) = (first(&self.src)?, first(self.doc)?);
        (there != here).then(|| {
            format!("{label}: {name} begins at output channel {here} here, and at {there} in the source session")
        })
    }
    /// The track that a side-chain input listens to here.
    fn key(&self, name: &str) -> Option<String> {
        if let Some(new) = self.names.get(name) {
            return new.clone();
        }
        let find = |doc: &Session| {
            let track = doc.tracks.iter().find(|t| t.answers_to(name))?;
            Some((track.kind(), track.take.map_or(0, |t| t.side)))
        };
        (find(&self.src)? == find(self.doc)?).then(|| name.to_owned())
    }
    /// Files needed for playback or further editing that could not be imported.
    fn unusable<'t>(&'t self, t: &'t Track) -> impl Iterator<Item = &'t Path> {
        let clips = t.clips.iter().flat_map(|c| c.sources().map(|(m, _)| m));
        let sounds = t.inserts.iter().filter_map(|i| i.impulse.as_ref());
        let files = clips.chain(sounds.map(|s| s.media.as_path()));
        files.filter(|m| self.what.missing.contains(*m))
    }
    /// The clips of a track, with their gain if that was asked for.
    fn clips(&self, i: usize) -> Vec<Clip> {
        let mut clips = self.src.tracks[i].clips.clone();
        if !self.has(TrackData::ClipEffects) {
            for clip in &mut clips {
                clip.props.effects = None;
            }
        }
        if !self.has(TrackData::ClipGain) {
            for clip in &mut clips {
                (clip.gain, clip.props.line) = (1., Default::default());
            }
        }
        clips
    }
    /// A track of the source as a new one, with only what was asked for.
    fn fresh(&mut self, i: usize, name: &str) -> Result<Track> {
        let from = &self.src.tracks[i];
        let mut t = Track::blank(name);
        if from.clips.iter().any(|c| c.props.warp.is_some()) {
            t.props.elastic = from.props.elastic;
            t.props.real_time = from.props.real_time;
        }
        if from.props.aside {
            // It has nothing else.
            t.clips = self.clips(i);
            t.props.aside = true;
            t.props.playlist = from.props.playlist;
            if self.unusable(&t).next().is_some() {
                self.notes.push(format!(
                    "{}: recordings of this playlist cannot be used",
                    from.name
                ));
            }
            return Ok(t);
        }
        (t.routing.auxiliary, t.routing.wide) = (from.routing.auxiliary, from.routing.wide);
        t.routing.pair = from.routing.pair;
        t.routing.master = from.routing.master.clone().map(|m| MasterFader {
            path: MasterPath::Nothing,
            ..m
        });
        t.props.vca = from.props.vca.map(|_| Vca::default());
        t.props.playlist = from.props.playlist;
        if let Some(f) = from.props.folder {
            let id = self.folders.get(&f.id).copied();
            let id = id.ok_or("a folder is missing")?;
            t.props.folder = Some(Folder { id, ..f });
        }
        let wide = from.pan.is_some_and(|p| p.right.is_some());
        let left = match (from.take.map_or(0, |t| t.side), wide) {
            (1, _) | (_, true) => -1.,
            (2, _) => 1.,
            _ => 0.,
        };
        match from.pan {
            Some(_) => {
                t.pan = Some(Pan {
                    left,
                    right: wide.then_some(1.),
                    center: self.doc.pan_depth.decibels(),
                });
            }
            None => t.balance = left,
        }
        t.props.automation = Automated {
            mode: from.props.automation.mode,
            suspended: from.props.automation.suspended,
            still: from.is_automation_off().then_some(Still {
                gain: 1.,
                pan: t.pan,
            }),
            safe: from.props.automation.safe,
            trim: from.props.automation.trim,
            trim_points: Default::default(),
        };
        t.clips = self.clips(i);
        t.midi.clone_from(&from.midi);
        if let Some(sheet) = &mut t.midi {
            sheet.patch = Default::default();
        }
        self.merge(i, t, true)
    }
    /// Give a track that is here what was asked for of one of the source.
    fn replace(&mut self, i: usize, target: usize) -> Result<()> {
        let mut t = self.doc.tracks[target].clone();
        match self.what.main {
            MainPlaylist::Leave => {}
            MainPlaylist::Overlay => t.clips.extend(self.clips(i)),
            MainPlaylist::Replace => {
                t.clips = self.clips(i);
                if let (Some(own), Some(sheet)) = (&mut t.midi, &self.src.tracks[i].midi) {
                    // What rules the bars and the name of the track stay.
                    let stays = |e: &&midi::Event| {
                        tracks::conducts(e) || midi::Harmony::read(e).is_some() || e.meta == Some(3)
                    };
                    let mut events = own.events.iter().filter(stays).cloned().collect::<Vec<_>>();
                    events.extend(sheet.events.iter().filter(|e| e.meta != Some(3)).cloned());
                    // The end of the source stays behind all others.
                    let end = events.pop().ok_or("MIDI end event missing")?;
                    events.sort_by_key(|e| e.tick);
                    let tick = events.last().map_or(0, |e| e.tick).max(end.tick);
                    events.push(midi::Event { tick, ..end });
                    own.events = Arc::new(events);
                }
            }
        }
        self.doc.tracks[target] = self.merge(i, t, false)?;
        match self.what.main {
            MainPlaylist::Replace => self.doc.renew_note_clips(target),
            _ => Ok(()),
        }
    }
    /// Change only the controls of a strip that were asked for. All others keep
    /// every bit of what they are.
    fn merge(&mut self, i: usize, mut t: Track, new: bool) -> Result<Track> {
        let mut from = self.src.tracks[i].clone();
        let has = |d| self.what.data.contains(&d);
        let mut lost = Vec::new();
        let label = if new {
            from.name.clone()
        } else {
            t.name.clone()
        };
        if !new {
            lost.extend(other_format(&label, from.routing.wide, t.routing.wide));
        }
        // The source goes by the automation of the strip that takes it.
        match (from.is_automation_off(), t.is_automation_off()) {
            (true, false) => {
                let was = from.clone();
                from.rest();
                // Only what was asked for and has a place counts.
                let slots = match has(TrackData::SendOutput) {
                    true => usize::MAX,
                    false => t.routing.sends.len(),
                };
                let plugs = has(TrackData::Plugins) && has(TrackData::PluginSettings);
                let points = |t: &Track| {
                    let of = |data, count: usize| if has(data) { count } else { 0 };
                    // A send to a bus that is not here is left out as a whole.
                    let comes = |s: &&Send| slots != usize::MAX || self.bus(&s.bus).is_some();
                    let sends = t.routing.sends.iter().take(slots).filter(comes).map(|s| {
                        of(
                            TrackData::SendVolume,
                            s.gain_points.len() + s.trim_points.len(),
                        ) + of(TrackData::SendPan, s.pan_points.len())
                            + of(TrackData::SendMute, s.mute_points.len())
                    });
                    let moves = t.inserts.iter().filter(|_| plugs).map(|i| i.moves.len());
                    of(
                        TrackData::Volume,
                        t.gain_points.len() + t.trim_points().len(),
                    ) + of(TrackData::Pan, t.pan_points.len())
                        + of(TrackData::Mute, t.mute_points.len())
                        + sends.sum::<usize>()
                        + moves.sum::<usize>()
                };
                if points(&was) > points(&from) {
                    lost.push(format!(
                        "{label}: the automation is off in the source session, so only where its controls stand comes along"
                    ));
                }
            }
            (false, true) => from.set_mode(AutomationMode::Off, 0),
            _ => {}
        }
        let (volume, pan) = (has(TrackData::Volume), has(TrackData::Pan));
        hand_over!(
            &mut t,
            &from,
            props.automation.still,
            volume,
            pan,
            has(TrackData::Mute)
        );
        if pan {
            t.balance = from.balance;
            t.props.surround.clone_from(&from.props.surround);
        }
        if self.what.saturation && from.kind() == Kind::Audio && t.kind() == Kind::Audio {
            t.props.saturation = from.props.saturation;
        }
        if has(TrackData::Input) {
            (t.input, t.props.listen) = (from.input, from.props.listen.clone());
        }
        if has(TrackData::Comments) {
            t.props.comments.clone_from(&from.props.comments);
        }
        if has(TrackData::Color) {
            t.props.color = from.props.color;
        }
        // These are empty unless groups come along.
        let groups = from.props.groups.iter().filter_map(|g| self.groups.get(g));
        t.props.groups.extend(groups);
        let led = from.props.vca.and_then(|v| self.groups.get(&v.group?));
        if let (Some(vca), Some(group)) = (&mut t.props.vca, led) {
            vca.group = Some(*group);
        }

        if has(TrackData::Plugins) {
            let settings = has(TrackData::PluginSettings);
            let before = std::mem::take(&mut t.inserts);
            for (n, insert) in from.inserts.iter().enumerate() {
                let like = |o: &&plugins::Insert| identity(o) == identity(insert);
                let same = before.get(n).filter(like);
                let mut made = match same {
                    _ if settings => insert.clone(),
                    Some(same) => same.clone(),
                    None => bare(insert),
                };
                if let (Some(foreign), true) = (&mut made.foreign, settings || same.is_none()) {
                    // The number it had is one of the other session.
                    foreign.instance = 0;
                }
                made.key = match (&insert.key, has(TrackData::SideChain)) {
                    (_, false) => same.and_then(|s| s.key.clone()),
                    (None, true) => None,
                    (Some(key), true) => {
                        let here = self.key(key);
                        if here.is_none() {
                            lost.push(format!("{label}: the side-chain input from {key} is left out, as that track does not come along"));
                        }
                        here
                    }
                };
                t.inserts.push(made);
            }
            for (n, old) in before.iter().enumerate() {
                let stays = from
                    .inserts
                    .get(n)
                    .is_some_and(|i| identity(old) == identity(i));
                let bare = plugins::Insert {
                    key: old.key.clone(),
                    ..bare(old)
                };
                let set = !settings && *old != bare;
                let keyed = !has(TrackData::SideChain) && old.key.is_some();
                let what = match (set, keyed) {
                    _ if stays => continue,
                    (true, true) => "settings and side-chain input",
                    (true, false) => "settings",
                    (false, true) => "side-chain input",
                    (false, false) => continue,
                };
                lost.push(format!(
                    "{label}: the plug-in in insert {} ({}) goes, with its {what}",
                    n + 1,
                    old.title()
                ));
            }
            if let (Some(own), Some(sheet), true) = (&mut t.midi, &from.midi, settings) {
                own.patch = sheet.patch;
            }
        }

        let applied = self.merge_sends(&label, &from, &mut t, &mut lost);
        // Offsets go with the controls they belong to.
        let place = |n: u8| {
            let at = applied.iter().position(|(slot, _)| *slot == usize::from(n));
            at.and_then(|at| u8::try_from(at).ok())
        };
        let came = |control: Control| {
            let send = |n: u8, data| {
                let slot = usize::from(n);
                has(data) && applied.iter().any(|(s, new)| *s == slot && *new)
            };
            match control {
                Control::Volume => volume,
                Control::Left | Control::Right => pan,
                Control::SendLevel(n) => send(n, TrackData::SendVolume),
                Control::SendLeft(n) | Control::SendRight(n) => send(n, TrackData::SendPan),
            }
        };
        let mut over = std::mem::take(&mut t.props.over);
        over.retain(|o| !came(o.0));
        if new && has(TrackData::Groups) {
            over.extend(from.props.over.iter().filter(|o| came(o.0)));
        }
        let moved = |(control, to): (Control, f32)| Some((control.moved(place)?, to));
        t.props.over = over.into_iter().filter_map(moved).collect();

        let was = t.props.inactive;
        if has(TrackData::Active) {
            t.props.inactive = from.props.inactive;
        }
        if has(TrackData::Output) && !from.is_master() {
            let bus = from.routing.output.as_ref();
            let here = bus.and_then(|b| self.bus(b));
            match bus.filter(|_| here.is_none()) {
                None => {
                    lost.extend(bus.and_then(|b| self.channels(&label, b)));
                    let both = bus.zip(here.as_ref());
                    lost.extend(both.and_then(|(b, h)| self.format(&label, b, h)));
                    t.routing.output = here;
                }
                Some(bus) if new => {
                    t.props.inactive = true;
                    lost.push(format!(
                        "{label}: comes in inactive, as its output {bus} is not in this session"
                    ));
                }
                // It keeps playing where it did, and nothing starts to by itself.
                Some(bus) => {
                    t.props.inactive |= was;
                    lost.push(format!(
                        "{label}: keeps its output {}, as {bus} of the source is not in this session{}",
                        t.routing.output.as_deref().unwrap_or("Master"),
                        if t.props.inactive { ", and is inactive" } else { "" }
                    ));
                }
            }
        }
        // Only what came from the source, as the track may have files of the same name.
        let mut came = Track::blank("");
        if self.what.main != MainPlaylist::Leave {
            came.clips.clone_from(&from.clips);
        }
        if has(TrackData::Plugins) && has(TrackData::PluginSettings) {
            came.inserts = from.inserts;
        }
        let gone = self.unusable(&came).collect::<BTreeSet<_>>();
        if let Some(first) = gone.first() {
            let name = first.file_name().unwrap_or_default().to_string_lossy();
            let more = match gone.len() {
                1 => String::new(),
                n => format!(" and {} more", n - 1),
            };
            let how = if new { "comes in" } else { "becomes" };
            lost.push(format!(
                "{label}: {how} inactive, as its recordings cannot be used: {name}{more}"
            ));
            t.props.inactive = true;
        }
        self.notes.extend(lost);
        Ok(t)
    }
    /// Sends go by their slot. Returns the slots that are left in order, and
    /// whether each took something of the source.
    fn merge_sends(
        &self,
        label: &str,
        from: &Track,
        t: &mut Track,
        lost: &mut Vec<String>,
    ) -> Vec<(usize, bool)> {
        let has = |d| self.what.data.contains(&d);
        let (volume, pan) = (has(TrackData::SendVolume), has(TrackData::SendPan));
        let mute = has(TrackData::SendMute);
        let off = t.is_automation_off();
        let before = std::mem::take(&mut t.routing.sends);
        let mut applied = Vec::new();
        for n in 0..before.len().max(from.routing.sends.len()) {
            let old = before.get(n).cloned();
            let Some(source) = from.routing.sends.get(n) else {
                // Other assignments take the place of all that were here.
                if let Some(old) = old.filter(|_| !has(TrackData::SendOutput)) {
                    applied.push((n, false));
                    t.routing.sends.push(old);
                }
                continue;
            };
            let bus = &source.bus;
            let made = if !has(TrackData::SendOutput) {
                if old.is_none() && (volume || pan || mute) {
                    lost.push(format!(
                        "{label}: the settings of the send to {bus} are left out, as there is no send in that place"
                    ));
                }
                old
            } else if let Some(here) = self.bus(bus) {
                lost.extend(self.channels(label, bus));
                lost.extend(self.format(label, bus, &here));
                let mut send = old.unwrap_or_else(|| Send {
                    still: off.then_some(Still {
                        gain: 0.,
                        pan: None,
                    }),
                    ..Default::default()
                });
                if send.bus != here {
                    // It stood among the speakers of another one.
                    (send.mark, send.surround) = Default::default();
                }
                (send.bus, send.pre_fader) = (here, source.pre_fader);
                Some(send)
            } else {
                let stays = old.as_ref().map_or(String::new(), |o| {
                    format!(". The one to {} stays in its place", o.bus)
                });
                lost.push(format!(
                    "{label}: the send to {bus} is left out, as that bus is not in this session{stays}"
                ));
                if let Some(old) = old {
                    applied.push((n, false));
                    t.routing.sends.push(old);
                }
                continue;
            };
            if let Some(mut send) = made {
                hand_over!(&mut send, source, still, volume, pan, mute);
                if pan {
                    send.surround.clone_from(&source.surround);
                }
                applied.push((n, true));
                t.routing.sends.push(send);
            }
        }
        applied
    }
}
const ALONE: &str = "Plug-in settings and side-chain assignments come along only with the plug-in assignments. Choose those as well, or none of them.";
