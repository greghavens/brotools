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
    pub const ALL: [Self; 19] = [
        Self::Alternates,
        Self::Media,
        Self::ClipGain,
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
}
impl SessionRow {
    /// Only such tracks can take each other's data.
    pub fn fits(&self, other: &Self) -> bool {
        (self.kind, self.width) == (other.kind, other.width)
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
    pub markers: bool,
    /// Memory locations with a selection.
    pub memory: bool,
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
                let mono = track.pan.is_some_and(|p| p.right.is_none());
                rows.push(SessionRow {
                    name: track.name.clone(),
                    kind,
                    width: if mono { Width::Mono } else { Width::Stereo },
                    tracks: vec![i],
                    lanes: vec![],
                    names: vec![track.name.clone()],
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
            let heard = lanes.iter().find(|(_, l)| l.iter().any(|&n| !shut[n]));
            let heard = heard.map_or(0, |(n, _)| *n);
            let tracks = lanes.remove(&heard).unwrap_or_default();
            let first = tracks.first().map_or(track, |&n| &self.tracks[n]);
            let mono = first.pan.is_some_and(|p| p.right.is_none());
            rows.push(SessionRow {
                name: names.first().map_or("", |n| stem(n).0).to_owned(),
                kind,
                width: match (tracks.len(), mono) {
                    (1, true) => Width::Mono,
                    (1, false) => Width::Stereo,
                    _ => Width::Split,
                },
                tracks,
                lanes: lanes.into_values().flatten().collect(),
                names,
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
                out.extend(clip.files().map(|(media, _)| media.to_owned()));
            }
            let own = track.inserts.iter().filter(|_| sounds);
            out.extend(own.filter_map(|i| Some(i.impulse.as_ref()?.media.clone())));
        }
        out
    }
    fn chosen_tracks(&self, what: &SessionData) -> BTreeSet<usize> {
        let lanes = what.alternates();
        let rows = self.session_rows().into_iter().zip(&what.to);
        let rows = rows.filter(|(_, to)| **to != Destination::None);
        rows.flat_map(|(row, _)| row.all(lanes).collect::<Vec<_>>())
            .collect()
    }
    /// Take these data of another session in, all of them or none. The paths of
    /// its recordings have to lead there from this session.
    pub fn import_session(&mut self, source: &Self, what: &SessionData) -> Result<Imported> {
        if source.sample_rate != self.sample_rate {
            return Err(format!(
                "The source session has {} Hz and this one {} Hz. Its sample rate has to be converted first.",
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
/// A name without its side, and that side.
fn stem(name: &str) -> (&str, &str) {
    let side = [" · L", " · R"].into_iter().find(|s| name.ends_with(s));
    let side = side.unwrap_or_default();
    (name.strip_suffix(side).unwrap_or(name), side)
}
/// Free names that stay recognizable as those of one track.
fn free(names: &[String], used: &mut BTreeSet<String>) -> Vec<String> {
    let numbered = |n: u32| {
        let one = |name: &String| match (n, stem(name)) {
            (1, _) => name.clone(),
            (n, (stem, side)) => format!("{stem} {n}{side}"),
        };
        names.iter().map(one).collect::<Vec<_>>()
    };
    let mut all = (1..).map(numbered);
    let out = all.find(|new| new.iter().all(|n| !used.contains(n)));
    let out = out.unwrap_or_default();
    used.extend(out.iter().cloned());
    out
}

struct Import<'a> {
    doc: &'a mut Session,
    src: Session,
    what: &'a SessionData,
    rows: Vec<SessionRow>,
    own: Vec<SessionRow>,
    /// All that comes along.
    chosen: BTreeSet<usize>,
    /// What each track of the source is called here.
    names: BTreeMap<String, String>,
    groups: BTreeMap<u8, u8>,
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
        let mut taken = BTreeSet::new();
        for (row, to) in rows.iter().zip(&what.to) {
            let Destination::Track(n) = to else { continue };
            let to = own.get(*n).ok_or("a destination track is missing")?;
            if !row.fits(to) {
                return Err(
                    format!("{} and {} are different kinds of track", row.name, to.name).into(),
                );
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
        }
        let chosen = src.chosen_tracks(what);
        if chosen.is_empty() && !(what.tempo || what.markers || what.memory) {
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
            folders: BTreeMap::new(),
            home,
            notes: vec![],
        })
    }
    fn has(&self, data: TrackData) -> bool {
        self.what.data.contains(&data)
    }
    fn run(mut self) -> Result<Imported> {
        self.leave_masters();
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
        self.time(lag)?;
        self.overlay()?;
        let chosen = &self.chosen;
        let tracks = self.src.tracks.iter_mut().enumerate();
        let clips = tracks.filter(|(i, _)| chosen.contains(i));
        self.doc
            .renew_groups(clips.flat_map(|(_, t)| &mut t.clips))?;
        self.group()?;
        let tracks = self.place()?;
        self.doc.check_mix()?;
        Ok(Imported {
            tracks,
            notes: self.notes,
        })
    }
    /// Name the masters and folders that change a track and stay behind.
    fn leave_masters(&mut self) {
        for (row, to) in self.rows.iter().zip(&self.what.to) {
            let Some(&i) = row.tracks.first().filter(|_| *to != Destination::None) else {
                continue;
            };
            let leads = self.src.masters(i);
            for m in self.src.reaching(i).union(&leads).copied() {
                let master = &self.src.tracks[m];
                let moved = leads.contains(&m) && (master.level() != 1. || master.is_ridden());
                let mutes = master.stays_mute() || master.is_switched();
                let kept = self.chosen.contains(&m)
                    && match master.kind() {
                        Kind::Vca => self.has(TrackData::Groups),
                        _ => *to == Destination::New,
                    };
                if m == i || kept || !(moved || mutes) {
                    continue;
                }
                self.notes.push(format!(
                    "{}: {} controls it in the source session and does not come along",
                    row.name, master.name
                ));
            }
        }
    }
    /// Without its playlist only the recordings of a track are of use.
    fn loosen(&mut self) {
        if self.what.main != MainPlaylist::Leave {
            return;
        }
        for &i in &self.chosen {
            for mut clip in std::mem::take(&mut self.src.tracks[i].clips) {
                let there = clip.files().all(|(m, _)| !self.what.missing.contains(m));
                if !self.what.data.contains(&TrackData::Media) || !there {
                    continue;
                }
                (clip.start, clip.muted) = (0, false);
                clip.props.groups.clear();
                clip.props.ungrouped.clear();
                clip.props.layer = 0;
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
        for mut spot in std::mem::take(&mut self.src.locations) {
            let wanted = match spot.end {
                Some(_) => self.what.memory,
                None => self.what.markers,
            };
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
    /// Bring the bars over, and the notes to the bars they will be in.
    fn time(&mut self, lag: i64) -> Result<()> {
        let leaves = self.what.main == MainPlaylist::Leave;
        let sheets = self.chosen.iter().copied();
        let sheets = sheets.filter(|&i| self.src.tracks[i].midi.is_some());
        let sheets = sheets.collect::<Vec<_>>();
        if sheets.is_empty() && !self.what.tempo {
            return Ok(());
        }
        let keyed = |t: &Track| {
            let mut all = t.midi.iter().flat_map(|m| m.events.iter());
            all.any(|e| match e.meta {
                Some(0x59) => e.data != [0, 0],
                Some(6 | 7) => true,
                _ => false,
            })
        };
        if self.src.tracks.iter().any(keyed) {
            self.notes
                .push("Key signatures and the markers of MIDI tracks are left out".into());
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
            // Of changes that fall together the last one counts.
            let all = std::mem::take(&mut song.events);
            for event in all {
                song.events
                    .retain(|e| (e.tick, e.meta) != (event.tick, event.meta));
                song.events.push(event);
            }
            song.ppq = ppq;
            self.doc.bar_offset = self.src.bar_offset;
            self.doc.put_song(song)?;
            0
        } else {
            if !leaves && before.tempos() != Score::compile(self.doc)?.tempos() {
                self.notes.push(
                    "The tempos differ: notes follow the bars of this session, and audio and automation keep their times"
                        .into(),
                );
            }
            let mut probe = self.doc.clone();
            if probe.ppq().is_none() {
                probe.song = Some(Box::new(Song {
                    start: 0,
                    ppq,
                    events: vec![],
                    spread: vec![],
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
        for i in sheets {
            let name = &self.src.tracks[i].name;
            let Some(sheet) = &self.src.tracks[i].midi else {
                continue;
            };
            let mut events = Vec::with_capacity(sheet.events.len());
            for event in sheet.events.iter() {
                let ends = event.meta == Some(0x2f);
                if tracks::conducts(event) || leaves && event.status != 0xff {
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
                event.tick = match leaves && ends {
                    true => 0,
                    false => u64::try_from(tick.max(0))?,
                };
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
            if let Some(sheet) = &mut self.src.tracks[i].midi {
                (sheet.format, sheet.ppq) = (1, ppq);
                sheet.events = Arc::new(events);
            }
        }
        for sheet in self.doc.tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
            sheet.format = 1;
        }
        Ok(())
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
        let mut used = self.doc.names();
        let takes = self.doc.tracks.iter().filter_map(|t| t.take);
        let mut group = takes.map(|t| t.group).max().unwrap_or(0);
        let mut folder = self.doc.free_folder()?;
        // Everything needs its name before anything refers to it.
        let mut called = BTreeMap::<usize, String>::new();
        for (row, to) in self.rows.iter().zip(&self.what.to) {
            let new = match to {
                Destination::None => continue,
                Destination::New if lanes => {
                    let mut new = vec![];
                    let mut sides = BTreeMap::<u32, Vec<usize>>::new();
                    for i in row.all(true) {
                        let lane = self.src.tracks[i].take.map_or(0, |t| t.lane);
                        sides.entry(lane).or_default().push(i);
                    }
                    for lane in sides.into_values() {
                        let names = lane.iter().map(|&i| self.src.tracks[i].name.clone());
                        let names = free(&names.collect::<Vec<_>>(), &mut used);
                        new.extend(lane.into_iter().zip(names));
                    }
                    new
                }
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
                    for &i in row.lanes.iter().filter(|_| lanes) {
                        let names = free(&[self.src.tracks[i].name.clone()], &mut used);
                        new.extend(names.into_iter().map(|name| (i, name)));
                    }
                    new
                }
            };
            if let Some((_, first)) = new.first() {
                // A take that stays behind is stood in for by the one that comes.
                for i in row.all(true).filter(|&i| !self.src.is_aside(i)) {
                    let old = &self.src.tracks[i].name;
                    self.names.insert(old.clone(), first.clone());
                }
            }
            // Nothing listens to a playlist that is not showing.
            for (i, name) in new.iter().filter(|(i, _)| !self.src.is_aside(*i)) {
                let old = &self.src.tracks[*i].name;
                self.names.insert(old.clone(), name.clone());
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
                        let mut new =
                            self.dressed(i, called.get(&i).ok_or("a name is missing")?)?;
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
                        made.push(new);
                        anchors.push(after);
                    }
                }
                Destination::Track(n) => {
                    let to = self.own[n].tracks.clone();
                    for (&i, &target) in row.tracks.iter().zip(&to) {
                        self.replace(i, target)?;
                    }
                    if !lanes || row.lanes.is_empty() {
                        continue;
                    }
                    // The others belong to the main lane, which need not be heard.
                    let own = self.doc.tracks[to[0]].take;
                    let main = own.and_then(|t| self.doc.lane_sides(t.group, 0).first().copied());
                    let main = main.unwrap_or(to[0]);
                    let home = self.doc.enroll(main)?.group;
                    group = group.max(home);
                    let within = self.doc.tracks[main].props.within;
                    let mut last = self.doc.last_playlist(main).unwrap_or(0);
                    let all = self.doc.tracks.iter().filter_map(|t| t.take);
                    let top = all.filter(|t| t.group == home).map(|t| t.lane).max();
                    let mut numbers = BTreeMap::new();
                    for &i in &row.lanes {
                        let mut new =
                            self.dressed(i, called.get(&i).ok_or("a name is missing")?)?;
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
        if count == 0 {
            let places = self.doc.arrange();
            return Ok(places.into_iter().collect());
        }
        Ok(self.doc.weave(count, &anchors))
    }
    /// The folder of a new track: the closest one around it that came along.
    fn around(&self, i: usize) -> Option<u32> {
        let chain = self.src.folder_chain(i).unwrap_or_default().into_iter();
        let ids = chain.filter_map(|f| Some(self.src.tracks[f].props.folder?.id));
        let mut ids = ids.filter_map(|id| self.folders.get(&id));
        ids.next().copied().or(self.home)
    }
    /// The bus or output that this one is here.
    fn bus(&self, name: &str) -> Option<String> {
        let own = |t: &&Track| t.name == name && t.routing.auxiliary;
        if self.src.tracks.iter().any(|t| own(&t))
            && let Some(new) = self.names.get(name)
        {
            return Some(new.clone());
        }
        let here = self.doc.tracks.iter().any(|t| own(&t))
            || self.doc.outputs.iter().any(|o| o.name == name);
        here.then(|| name.to_owned())
    }
    /// The files of a track that cannot be played.
    fn unusable<'t>(&'t self, t: &'t Track) -> impl Iterator<Item = &'t Path> {
        let clips = t.clips.iter().flat_map(|c| c.files().map(|(m, _)| m));
        let sounds = t.inserts.iter().filter_map(|i| i.impulse.as_ref());
        let files = clips.chain(sounds.map(|s| s.media.as_path()));
        files.filter(|m| self.what.missing.contains(*m))
    }
    /// A track of the source as a new one, with only what was asked for.
    fn dressed(&mut self, i: usize, name: &str) -> Result<Track> {
        let from = &self.src.tracks[i];
        let label = from.name.clone();
        let mut t = from.clone();
        name.clone_into(&mut t.name);
        t.origin = None;
        t.props.mark = Mark::default();
        t.props.hidden = false;
        if !self.has(TrackData::ClipGain) {
            for clip in &mut t.clips {
                (clip.gain, clip.props.line) = (1., Default::default());
            }
        }
        if t.props.aside {
            // It has nothing else.
            (t.props.color, t.props.inactive) = Default::default();
            if self.unusable(&t).next().is_some() {
                self.notes.push(format!(
                    "{label}: recordings of this playlist cannot be used"
                ));
            }
            return Ok(t);
        }
        if !self.has(TrackData::Volume) {
            (t.gain, t.gain_points) = (1., Default::default());
            if let Some(still) = &mut t.props.automation.still {
                still.gain = 1.;
            }
        }
        if !self.has(TrackData::Pan) {
            let wide = t.pan.is_some_and(|p| p.right.is_some());
            let side = t.take.map_or(0, |t| t.side);
            let left = match (side, wide) {
                (1, _) | (_, true) => -1.,
                (2, _) => 1.,
                _ => 0.,
            };
            let center = self.doc.pan_depth.decibels();
            t.balance = if t.pan.is_none() && side != 0 {
                left
            } else {
                0.
            };
            t.pan = t.pan.map(|_| Pan {
                left,
                right: wide.then_some(1.),
                center,
            });
            t.pan_points = Default::default();
            if let Some(still) = &mut t.props.automation.still {
                still.pan = t.pan;
            }
        }
        if !self.has(TrackData::Mute) {
            (t.mute, t.mute_points) = Default::default();
        }
        if !(self.has(TrackData::Groups) && self.has(TrackData::Volume)) {
            t.props.over.clear();
        }
        let groups = std::mem::take(&mut t.props.groups);
        t.props.groups = groups
            .iter()
            .filter_map(|g| self.groups.get(g).copied())
            .collect();
        if let Some(vca) = &mut t.props.vca {
            vca.group = vca.group.and_then(|g| self.groups.get(&g).copied());
        }
        if let Some(f) = &mut t.props.folder {
            f.id = self
                .folders
                .get(&f.id)
                .copied()
                .ok_or("a folder is missing")?;
        }
        if !self.has(TrackData::Input) {
            (t.input, t.props.listen) = Default::default();
        }
        if !self.has(TrackData::Comments) {
            t.props.comments.clear();
        }
        if !self.has(TrackData::Color) {
            t.props.color = None;
        }
        if !self.has(TrackData::Active) {
            t.props.inactive = false;
        }

        if !self.has(TrackData::Plugins) {
            t.inserts.clear();
        }
        let settings = self.has(TrackData::PluginSettings);
        if !settings && let Some(sheet) = &mut t.midi {
            sheet.patch = Default::default();
        }
        let mut lost = Vec::new();
        for insert in &mut t.inserts {
            if !settings {
                *insert = plugins::Insert {
                    plugin: std::mem::take(&mut insert.plugin),
                    key: insert.key.take(),
                    compatibility: insert.compatibility.take(),
                    ..Default::default()
                };
            }
            let Some(key) = insert.key.take().filter(|_| self.has(TrackData::SideChain)) else {
                continue;
            };
            let here = || self.doc.tracks.iter().any(|t| t.answers_to(&key));
            insert.key = self.names.get(&key).cloned();
            if insert.key.is_none() && here() {
                insert.key = Some(key);
            } else if insert.key.is_none() {
                lost.push(format!("{label}: the side-chain input from {key} is left out, as that track does not come along"));
            }
        }

        if !self.has(TrackData::Output) {
            t.routing.output = None;
        }
        if let Some(bus) = t.routing.output.take() {
            t.routing.output = self.bus(&bus);
            if t.routing.output.is_none() {
                t.props.inactive = true;
                lost.push(format!(
                    "{label}: comes in inactive, as its output {bus} is not in this session"
                ));
            }
        }
        if !self.has(TrackData::SendOutput) {
            t.keep_sends(|_| false);
        }
        let known = t
            .routing
            .sends
            .iter()
            .map(|s| (s.bus.clone(), self.bus(&s.bus)));
        let known = known.collect::<BTreeMap<_, _>>();
        t.keep_sends(|s| known[&s.bus].is_some());
        for (bus, new) in &known {
            if new.is_none() {
                lost.push(format!(
                    "{label}: the send to {bus} is left out, as that bus is not in this session"
                ));
            }
        }
        for send in &mut t.routing.sends {
            if let Some(Some(new)) = known.get(&send.bus) {
                send.bus.clone_from(new);
            }
            send.mark = Mark::default();
            if !self.what.data.contains(&TrackData::SendVolume) {
                (send.gain, send.gain_points) = (0., Default::default());
                if let Some(still) = &mut send.still {
                    still.gain = 0.;
                }
            }
            if !self.what.data.contains(&TrackData::SendPan) {
                (send.pan, send.pan_points) = Default::default();
                if let Some(still) = &mut send.still {
                    still.pan = None;
                }
            }
            if !self.what.data.contains(&TrackData::SendMute) {
                (send.mute, send.mute_points) = Default::default();
            }
        }

        let gone = self.unusable(&t).collect::<BTreeSet<_>>();
        if let Some(first) = gone.first() {
            let name = first.file_name().unwrap_or_default().to_string_lossy();
            let more = match gone.len() {
                1 => String::new(),
                n => format!(" and {} more", n - 1),
            };
            lost.push(format!(
                "{label}: comes in inactive, as its recordings cannot be used: {name}{more}"
            ));
            t.props.inactive = true;
        }
        self.notes.extend(lost);
        Ok(t)
    }
    /// Give a track that is here what was asked for of one of the source.
    fn replace(&mut self, i: usize, target: usize) -> Result<()> {
        // Automation that is off here is as useful as any other.
        self.src.tracks[i].set_mode(AutomationMode::Read, 0);
        let silent = self.notes.len();
        let was = self.doc.tracks[target].props.inactive;
        let new = self.dressed(i, &self.doc.tracks[target].name.clone())?;
        let unusable = self.unusable(&new).next().is_some();
        let from = &self.src.tracks[i];
        let mut t = self.doc.tracks[target].clone();
        let (mode, still) = (t.props.automation.mode, t.props.automation.still);
        t.set_mode(AutomationMode::Read, 0);
        let has = |d| self.what.data.contains(&d);

        match self.what.main {
            MainPlaylist::Leave => {}
            MainPlaylist::Overlay => t.clips.extend(new.clips),
            MainPlaylist::Replace => {
                t.clips = new.clips;
                if let (Some(own), Some(sheet)) = (&mut t.midi, &new.midi) {
                    // What rules the bars and the name of the track stay.
                    let stays = |e: &&midi::Event| tracks::conducts(e) || e.meta == Some(3);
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
        if has(TrackData::Volume) {
            (t.gain, t.gain_points) = (new.gain, new.gain_points);
            t.props.over.clear();
        }
        if has(TrackData::Pan) {
            (t.pan, t.balance, t.pan_points) = (new.pan, new.balance, new.pan_points);
            t.props.over.clear();
        }
        if has(TrackData::Mute) {
            (t.mute, t.mute_points) = (new.mute, new.mute_points);
        }
        // Without its output it keeps playing where it did.
        if has(TrackData::Output) && (new.routing.output.is_some() || from.routing.output.is_none())
        {
            t.routing.output = new.routing.output;
        }
        if has(TrackData::Plugins) {
            t.inserts = new.inserts;
            if let (Some(own), Some(sheet)) = (&mut t.midi, &new.midi)
                && has(TrackData::PluginSettings)
            {
                own.patch = sheet.patch;
            }
        }
        if has(TrackData::Input) {
            (t.input, t.props.listen) = (new.input, new.props.listen);
        }
        if has(TrackData::Comments) {
            t.props.comments = new.props.comments;
        }
        if has(TrackData::Color) {
            t.props.color = new.props.color;
        }
        t.props.groups.extend(new.props.groups);
        if let (Some(own), Some(vca)) = (&mut t.props.vca, new.props.vca)
            && vca.group.is_some()
        {
            own.group = vca.group;
        }
        let before = std::mem::take(&mut t.routing.sends);
        let (whole, levels) = match has(TrackData::SendOutput) {
            true => (new.routing.sends.clone(), &new.routing.sends),
            false => (before.clone(), &from.routing.sends),
        };
        t.routing.sends = whole;
        for (n, send) in t.routing.sends.iter_mut().enumerate() {
            let pick = |data| match has(data) {
                true => levels.get(n),
                false => before.get(n),
            };
            if let Some(level) = pick(TrackData::SendVolume) {
                (send.gain, send.gain_points) = (level.gain, level.gain_points.clone());
            }
            if let Some(place) = pick(TrackData::SendPan) {
                (send.pan, send.pan_points) = (place.pan, place.pan_points.clone());
            }
            if let Some(switch) = pick(TrackData::SendMute) {
                (send.mute, send.mute_points) = (switch.mute, switch.mute_points.clone());
            }
        }
        if t.routing.sends != before {
            t.props.over.clear();
        }
        t.set_mode(mode, 0);
        if let (Some(old), Some(now)) = (still, &mut t.props.automation.still) {
            // What did not change still rests where it was.
            if !has(TrackData::Volume) {
                now.gain = old.gain;
            }
            if !has(TrackData::Pan) {
                now.pan = old.pan;
            }
        }
        t.props.inactive = unusable
            || match has(TrackData::Active) {
                true => from.props.inactive,
                false => was,
            };
        // It is told what became of the output, which is another thing here.
        for note in &mut self.notes[silent..] {
            if note.contains("as its output") {
                *note = format!(
                    "{}: keeps its output, as that of the source is not in this session",
                    t.name
                );
            }
        }
        self.doc.tracks[target] = t;
        Ok(())
    }
}
