//! Control-side document preparation and deterministic stereo rendering.
mod adm;
mod aiff;
pub use aiff::{AiffFormat, name_copy as name_audio_copy, taken as aiff_take};
mod alternates;
pub use alternates::{Alternate, MatchCriteria, MatchTime};
mod arrange;
pub use arrange::{ClipMoves, Snap};
mod assets;
pub mod audiosuite;
pub use assets::{MediaCandidates, file_sha256, publish_folder, sha256};
mod automation;
mod backups;
pub use automation::{Curves, Delays, GainPoint, MutePoint, PanPoint, Points};
pub use backups::Revision;
mod carry;
mod clip_gain;
pub use clip_gain::{Bypassed, CopiedGain};
mod clips;
pub use carry::Carry;
pub use clips::{ClipEffects, ClipProps, Clips, Lock, Locked, MAX_CLIP_GAIN, Pedal};
mod commit;
pub use commit::{Bounce, Commit, Committed, Format, Source as CommitSource};
mod masters;
pub use masters::{MasterFader, MasterPath, MasterWay};
mod mixdown;
pub use mixdown::{MOST_SOURCES, MixSource, Mixdown};
mod compact;
mod consolidate;
mod crossfade;
pub use crossfade::FadeShape;
mod delays;
pub use delays::{DelayProps, Timing, Waits, delay_limit};
mod disk;
pub use disk::{audio_cache_directory, hold_recordings};
/// Components are compared independently, including on simultaneous changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceStamp {
    pub plugins: u64,
    pub hardware: u32,
}
mod editor;
mod elastic;
mod events;
pub use elastic::{Elastic, Live, MOST_CENTS, Stretched, Warp, WarpEdit, WarpMark, WarpMoves};
mod folders;
mod follow;
pub use follow::Moved;
mod field;
pub use field::FieldMatches;
mod freeze;
pub use freeze::Frozen;
mod grouping;
pub use grouping::{Attribute, ClipCoding, Coding, Control, Group, Grouping, TrackCoding};
mod groups;
pub use groups::{ClipGroup, LoopTo, Origin, Pass, Unloop};
mod import_data;
mod import_media;
mod key_names;
pub use key_names::{MiddleC, call_middle_c, key_name, lowest_octave};
mod keys;
pub use import_data::{
    Destination, Imported, MainPlaylist, SessionData, SessionRow, TimeMap, TrackData, Width,
};
pub use import_media::Fetched;
mod latest;
mod listen;
mod loose;
pub use listen::{Listen, SoloMode};
pub use loose::{LATEST, Laying, Listed, Plan, Row, Seat};
pub mod midi;
pub mod midi_heard;
pub mod midi_take;
pub mod notation;
mod note_clips;
mod notes;
pub use note_clips::{HeardClip, NoteClip, NotePass, NoteRange};
pub use notes::{Controller, NoteChange, NoteWrite, Past, Release};
mod hardware;
mod naming;
mod outputs;
pub use hardware::{HARDWARE, Hardware, HardwarePath, HardwareUse, MOST_OFFSET, MOST_PATHS};
mod packed;
pub use naming::{BatchRename, Extend, Numbers, Replace, Shorten, SortBy, Spot};
pub use outputs::{HardwareOutput, MOST_OUTPUTS};
pub use packed::{FlacTake, Packing, glance, is_learned, learn, told};
mod groove;
mod pan;
mod places;
pub use places::{Configuration, Enabled, General, HEIGHTS, MOST_CONFIGURATIONS, Zoom};
mod printing;
pub use printing::{Device, Pace, Printing};
mod performance;
mod realtime;
pub use groove::{COMMENT as GROOVE_COMMENT, Feel, Groove, GrooveOptions};
pub use realtime::{MidiDynamics, MidiLength, MidiPitch, MidiProperties};
mod quantize;
pub use performance::{Duration, Length, Level, Notes, Pitch, Ramp, Velocity};
pub use quantize::{Lines, Quantize, Shape};
mod phrases;
mod picking;
pub use phrases::{Close, Paste, Phrase};
pub use picking::{Criteria, Pick, Split};
mod playlists;
pub use playlists::Playlist;
pub mod plugins;
mod ranges;
pub use pan::{Pan, PanDepth};
mod render;
mod resample;
pub use render::{Cancelled, Depth, NewFile, Noted, Watch, base as file_base, discard};
pub use resample::{Converted, Quality, Resampler, convert_file, convert_tracks, frames_at};
pub use speak::{MOST_OUTLETS, Outlet, Program, Spoken, What};
mod routing;
pub use routing::{Routing, Send, latency as insert_latency};
mod restore;
pub use restore::Performed;
mod safe;
pub use safe::Part;
pub mod saturation;
mod schedule;
mod scrub;
pub mod shared;
mod silence;
pub use silence::{Naming, Quiet, Silence, Strip};
mod smooth;
mod sound;
pub use sound::Sound;
mod speak;
mod start;
pub use start::Along;
mod stems;
pub mod stepping;
mod steps;
mod stereo;
mod surround;
pub use surround::{Axis, Layout, Position, Speaker, Surround, SurroundPoint, WideStrips};
mod stretch;
mod strips;
pub use routing::Feed;
pub use stereo::Side;
mod bars;
mod timebase;
pub use timebase::{Home, Placed, Tempo, Timebase};
mod beat_detective;
mod conform;
pub use beat_detective::{
    Attack, ChordBeat, Heard, Passage, Pulse, beat_cuts, beats_later, beats_of,
};
pub use conform::Conform;
mod song;
pub use bars::{Reach, Realign, Shifts};
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use song::SONGS_COMPARED;
pub use song::{Beat, Meter, Place, Song};
pub use stretch::{Automation, Beats, Missing, Moves, Thin};
pub use strips::{Cuts, Handle, Strips};
mod takes;
mod thru;
pub use takes::Take;
pub mod timecode;
mod tracks;
pub use scrub::{Aim, MOST as MOST_SHUTTLE};
pub use tracks::{Duplicate, Folder, InputOnly, Kind, Mark, TrackProps, Vca};
mod transcribe;
pub use transcribe::Extraction;
mod transients;
pub use transients::{Emphasis, Recorded, Transient, apart};
mod triggers;
pub use triggers::{BeatCollection, Line, Triggers};
mod trim;
pub use trim::{Edge, Trim};
pub mod video;
pub use video::{Cut, Shot, Video};
mod warped;
mod wav;
pub use editor::print_set::{PRINT_SET_EXCHANGE, PrintPatch, replace_print_set};
pub use editor::{
    History, MediaPool, Mixer, Reserved, Step, replace_file, replace_keeping, replace_wav,
    replace_wav_parts,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{
            AtomicU64,
            Ordering::{self, Relaxed},
        },
    },
};
mod writing;
pub use wav::{
    Broadcast, Container, HEAD, WavBatch, WavInspection, WavTake, broadcast, day, holds_aiff,
    inspect as inspect_wav, open as open_audio, outline, stamp, time_reference,
};
pub use writing::{
    Automated, AutomationMode, MuteRide, Mutes, PanRide, PanSide, Path as PanPath, Ride, Still,
    Suspended, Volume,
    breakpoints::pieces::{BYPASS_PLACE, CurveOf, Piece, lay_trim},
    breakpoints::{PointEdit, edit_pan, edit_spots, edit_volume},
    level_at, muted_at, pan_at, trim, write, write_mutes, write_pan,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Frame = [f32; 2];

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Session {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_frames: Option<u64>,
    pub version: u32,
    pub sample_rate: u32,
    pub tracks: Vec<Track>,
    #[serde(default, skip_serializing_if = "Grouping::is_plain")]
    pub grouping: Box<Grouping>,
    #[serde(default, skip_serializing_if = "timecode::Timecode::is_plain")]
    pub timecode: timecode::Timecode,
    /// Where pans have their center. Each pan holds the level itself.
    #[serde(default, skip_serializing_if = "PanDepth::is_plain")]
    pub pan_depth: PanDepth,
    /// What new recordings are written in. A session that does not say so
    /// was made when all of them were in float.
    #[serde(default, skip_serializing_if = "Depth::is_plain")]
    pub bit_depth: Depth,
    /// The tempo map, unless it is on MIDI tracks alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song: Option<Arc<Song>>,
    /// How much higher the bars are numbered than they are counted.
    #[serde(default, skip_serializing_if = "start::is_zero")]
    pub bar_offset: i64,
    /// New stereo recordings get a mono file for each side.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub split_stereo: bool,
    /// What new recordings are written as.
    #[serde(default, skip_serializing_if = "Container::is_plain")]
    pub container: Container,
    /// Outputs beside the stereo master.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<HardwareOutput>,
    /// Clips of the Clip List that are on no track.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loose: Vec<Clip>,
    /// The one video track there can be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Box<Video>>,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub number: u32,
    pub name: String,
    pub start: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comments: String,
    /// What it recalls beside its place.
    #[serde(default, skip_serializing_if = "General::is_plain")]
    pub general: Box<General>,
}

impl Location {
    pub fn validate(list: &[Self]) -> Result<()> {
        let mut numbers = std::collections::BTreeSet::new();
        for loc in list {
            if loc.number == 0
                || !numbers.insert(loc.number)
                || loc.name.trim().is_empty()
                || loc.end.is_some_and(|end| end <= loc.start)
                || !loc.general.valid()
                || loc.general.timeless && (loc.start, loc.end) != (0, None)
            {
                return Err(format!("invalid or duplicate memory location {}", loc.number).into());
            }
        }
        Ok(())
    }
}

// A direct master route can still carry the speaker pair of a committed
// surround bus. Only omit routing when no channel assignment would be lost.
fn plain_routing(routing: &Routing) -> bool {
    routing.direct() && routing.pair.is_none() && routing.wide.is_none()
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// What this track is in the file it was opened from. It outlives renaming
    /// and reordering, so that edits find their way back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take: Option<Take>,
    #[serde(default, skip_serializing_if = "plain_routing")]
    pub routing: Routing,
    #[serde(default, skip_serializing_if = "<[GainPoint]>::is_empty")]
    pub gain_points: Arc<[GainPoint]>,
    /// Mutes over time, in place of the mute button.
    #[serde(default, skip_serializing_if = "<[MutePoint]>::is_empty")]
    pub mute_points: Arc<[MutePoint]>,
    /// Processed in order ahead of the fader and every send.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inserts: Vec<plugins::Insert>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi: Option<midi::MidiTrack>,
    pub name: String,
    pub gain: f32,
    pub balance: f32,
    /// Places each side on its own, in place of the balance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<Pan>,
    /// Moves the pan over time, in place of its positions.
    #[serde(default, skip_serializing_if = "<[PanPoint]>::is_empty")]
    pub pan_points: Arc<[PanPoint]>,
    /// Where the track records from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Input>,
    pub mute: bool,
    pub clips: Vec<Clip>,
    #[serde(default, skip_serializing_if = "TrackProps::is_plain")]
    pub props: Box<TrackProps>,
    /// Audio that plays in place of the clips, the notes and some inserts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<Box<Frozen>>,
}
/// Channels of an audio interface, counted from zero.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub first: u16,
    pub stereo: bool,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub media: PathBuf,
    /// Its own recording for the right side. Otherwise the media fills both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<Side>,
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
    pub gain: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fades: Option<Fades>,
    #[serde(default, skip_serializing_if = "ClipProps::is_plain")]
    pub props: Box<ClipProps>,
}

/// Source-anchored ramps survive clip splits without moving the gain curve.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fades {
    #[serde(default, skip_serializing_if = "FadeShape::linear")]
    pub in_shape: FadeShape,
    #[serde(default, skip_serializing_if = "FadeShape::linear")]
    pub out_shape: FadeShape,
    pub first: u64,
    pub end: u64,
    pub fade_in: u64,
    pub fade_out: u64,
}
impl Fades {
    fn valid(self, frames: u64) -> bool {
        self.end <= frames
            && self.end > self.first
            && self.fade_in.max(self.fade_out) <= self.end - self.first
    }
    pub fn level(self, frame: u64) -> f32 {
        fn ramp(index: u64, length: u64) -> f32 {
            if length == 0 || index >= length {
                1.
            } else {
                index as f32 / length.saturating_sub(1).max(1) as f32
            }
        }
        self.in_shape
            .scale(ramp(frame.saturating_sub(self.first), self.fade_in))
            * self.out_shape.reversed().scale(ramp(
                self.end.saturating_sub(1).saturating_sub(frame),
                self.fade_out,
            ))
    }
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Publish completed outputs only. Refuse to replace any existing file.
fn publish(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(parent(path))?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    Ok(())
}

impl Session {
    pub fn stems(project: &Path, paths: &[PathBuf]) -> Result<Self> {
        let root = parent(project).canonicalize()?;
        let mut tracks = Vec::new();
        let mut rate = None;
        for path in paths {
            let full = path.canonicalize()?;
            let reader = wav::open(&full)?;
            let hz = reader.spec().sample_rate;
            if *rate.get_or_insert(hz) != hz {
                return Err("mixed sample rates".into());
            }
            tracks.push(Track {
                take: None,
                routing: Default::default(),
                gain_points: Default::default(),
                mute_points: Default::default(),
                input: None,
                origin: None,
                pan_points: Default::default(),
                inserts: vec![],
                midi: None,
                name: path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .ok_or("invalid track name")?
                    .into(),
                gain: 1.,
                balance: 0.,
                pan: None,
                mute: false,
                frozen: None,
                clips: vec![Clip {
                    muted: false,
                    sha256: None,
                    media: portable_path(&full, &root),
                    right: None,
                    start: 0,
                    offset: 0,
                    frames: reader.duration().into(),
                    fades: None,
                    gain: 1.,
                    props: Default::default(),
                }],
                props: Default::default(),
            });
        }
        Ok(Self {
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: rate.ok_or("provide one or more WAV stems")?,
            tracks,
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
        })
    }
    pub fn load(path: &Path) -> Result<Self> {
        let is = |ext: &str| {
            path.extension()
                .is_some_and(|v| v.eq_ignore_ascii_case(ext))
        };
        if is("ptf") {
            return Err("PTF sessions cannot be read yet. Save a .ptx copy or export AAF.".into());
        }
        if is("ptx") {
            return Err("This is not a Bro Tools project. Open it from the app.".into());
        }
        let session: Self =
            match serde_json::from_reader(std::io::BufReader::new(File::open(path)?)) {
                Ok(s) => s,
                Err(err) => places::legacy(path)?.ok_or(err)?,
            };
        if session.version != 1 {
            return Err("unsupported session version".into());
        }
        Ok(session)
    }
    pub fn save_new(&self, path: &Path) -> Result<()> {
        self.save_new_cached(path, &mut MediaPool::default())
    }
    pub fn save_new_cached(&self, path: &Path, pool: &mut MediaPool) -> Result<()> {
        self.compile(path, pool)?;
        publish(path, |file| {
            // Unbuffered, every number and brace is a write of its own.
            let mut out = BufWriter::new(file);
            serde_json::to_writer_pretty(&mut out, self)?;
            Ok(out.flush()?)
        })
    }
    pub fn prepare(&self, path: &Path) -> Result<Player> {
        self.compile(path, &mut MediaPool::default())
    }
    /// Revalidate disk identities before publication, export or starting a new session.
    pub fn compile(&self, path: &Path, pool: &mut MediaPool) -> Result<Player> {
        self.plan(path, pool, false)
    }
    /// Audition immutable verified audio during edits. Same-stamp external
    /// replacements cannot enter this plan. Use compile() for fresh disk checks.
    pub fn audition(&self, path: &Path, pool: &mut MediaPool) -> Result<Player> {
        self.plan(path, pool, true)
    }
    /// As `audition`, for a player whose strips report their levels.
    pub fn metered(&self, path: &Path, pool: &mut MediaPool) -> Result<Player> {
        let stamp = pool.sources();
        let own = self.hosted(pool, pool.how);
        let mut player = own.plan(path, pool, true)?;
        player.stamp = stamp;
        if player.graph.is_none() {
            let heard = own.heard()?;
            let tracks = &heard.played()?.tracks;
            let off = self.grouping.uncompensated;
            (player.graph, _) = routing::Graph::compile(tracks, true, self.sample_rate, off)?;
        }
        if let Some(graph) = &mut player.graph {
            graph.direct_capture = false;
            graph.metered = true;
            graph.listen_to(&self.grouping.listen, &self.outputs, self.sample_rate)?;
        }
        Ok(player)
    }
    fn plan(&self, path: &Path, pool: &mut MediaPool, audition: bool) -> Result<Player> {
        // Read ahead of them. If one opens meanwhile the player is an old one already.
        let stamp = pool.sources();
        if let std::borrow::Cow::Owned(doc) = self.hosted(pool, pool.how) {
            let mut player = doc.plan(path, pool, audition)?;
            player.stamp = stamp;
            return Ok(player);
        }
        if self.version != 1 || self.sample_rate == 0 {
            return Err("invalid version or rate".into());
        }
        self.check_tracks()?;
        if let Some(video) = &self.video {
            video.validate()?;
        }
        // An inactive clip may be the one that knows the identity of a file.
        let files = assets::listed(self)?;
        // What is inactive still takes its time.
        let end = self.heard_end(pool.midi_offset)?;
        let heard = self.heard()?;
        let mut player = heard.plan_heard(path, pool, audition, &files, end)?;
        if let std::borrow::Cow::Owned(_) = self.hushed()? {
            // Notes in muted clips are still there to be seen.
            player.score = midi::Score::compile(self)?;
        }
        // Inactive clips are still drawn, as far as their files can be found.
        for (i, track) in self.tracks.iter().enumerate() {
            if !self.is_active(i) {
                for (media, _) in track.recordings().flat_map(Clip::files) {
                    if let Ok(full) = parent(path).join(media).canonicalize() {
                        let _ = pool.open(full, self.sample_rate, files[media].as_deref(), true);
                    }
                }
            }
        }
        Ok(player)
    }
    fn plan_heard(
        &self,
        path: &Path,
        pool: &mut MediaPool,
        audition: bool,
        identities: &BTreeMap<PathBuf, Option<String>>,
        end: u64,
    ) -> Result<Player> {
        Location::validate(&self.locations)?;
        let long = |l: &&Location| !l.general.fits(self.sample_rate);
        if let Some(l) = self.locations.iter().find(long) {
            return Err(format!("memory location {} has too long a roll", l.number).into());
        }
        self.check_number()?;
        self.timecode.validate()?;
        self.check_strips()?;
        if let std::borrow::Cow::Owned(doc) = self.played()? {
            let mut player = doc.plan_heard(path, pool, audition, identities, end)?;
            // Frozen notes are still there to be seen.
            player.score = midi::Score::compile(self)?;
            return Ok(player);
        }
        let (mut graph, controls) = routing::Graph::with_saturation(
            &self.tracks,
            false,
            self.sample_rate,
            self.grouping.uncompensated,
            self.grouping.saturation,
        )?;
        if let Some(graph) = &mut graph {
            graph.place_outputs(&self.outputs);
        }
        let mixer = Mixer::new(&self.tracks);
        let later = pool.midi_offset;
        let mut regions = Vec::new();
        // Resolve each logical path once per plan. Repeated edits share one
        // snapshot even when a source changes during a later compile.
        let mut resolved = HashMap::<PathBuf, disk::Media>::new();
        pool.turn();
        let mut open = |pool: &mut MediaPool, media: &Path| -> Result<disk::Media> {
            if let Some(audio) = resolved.get(media) {
                return Ok(audio.clone());
            }
            let source = parent(path).join(media);
            let key = source
                .canonicalize()
                .map_err(|e| format!("{}: {e}", source.display()))?;
            let identity = identities[media].as_deref();
            let data = pool.open(key, self.sample_rate, identity, audition)?;
            resolved.insert(media.into(), data.clone());
            Ok(data)
        };
        let score = midi::Score::compile(self)?;
        let mut instrument = midi::Instrument::default();
        let scales = score.scales(self)?;
        let mut room = plugins::ROOM;
        let mut parts = Vec::with_capacity(self.tracks.len());
        let mut end = end;
        for (index, t) in self.tracks.iter().enumerate() {
            let (notes, cues) = self.perform(index, &score, &scales, &mut room, later)?;
            parts.push(cues);
            for note in &notes {
                let Some((place, age)) = moved(note, later) else {
                    continue;
                };
                regions.push(Region {
                    source: Source::Synth(instrument.voice(
                        note,
                        self.sample_rate,
                        t.midi.as_ref().ok_or("instrument missing")?.patch,
                    )),
                    start: place.start,
                    stop: place.end,
                    offset: age,
                    track: index,
                    gain: 1.,
                    fades: None,
                    line: Default::default(),
                    channel: None,
                });
            }
            let layers = clips::Layers::new(&t.clips);
            let sounds = t.clips.iter().enumerate();
            for (n, c) in sounds.filter(|(_, c)| !c.holds_notes()) {
                let mut of =
                    |pool: &mut MediaPool, media: &Path, _: Option<&str>| open(pool, media);
                let mut sides = pool.sound_of(c, self.sample_rate, &mut of)?.into_iter();
                let audio = sides.next().ok_or("a clip without a recording")?;
                let right = sides.next();
                let length = right
                    .as_ref()
                    .map_or(audio.len(), |r| r.len().min(audio.len()));
                let stop = validate_played(t, c, length as u64)?;
                let (audio, right) = match c.props.effects.as_deref() {
                    Some(fx) if !fx.bypass => (
                        pool.processed_clip(
                            &audio,
                            right.as_ref(),
                            c.props.channel,
                            self.sample_rate,
                            fx,
                        )?,
                        None,
                    ),
                    _ => (audio, right),
                };
                // A group or loop may go on in silence after its last clip.
                let last = stop.max(c.span().end);
                end = end.max(last.saturating_sub(t.routing.lead as u64));
                for part in layers.audible(n) {
                    let shift = t.routing.shift;
                    let last = part.end.checked_add(shift.max(0) as u64);
                    last.ok_or("timeline overflow")?;
                    let at = |frame: u64| frame.saturating_add_signed(shift);
                    // What would play ahead of the session is left out.
                    let cut = shift.saturating_add_unsigned(part.start).min(0);
                    if cut < 0
                        && t.routing.auxiliary
                        && !c.muted
                        && let Some(graph) = &mut graph
                    {
                        let len = usize::try_from(shift.unsigned_abs())?;
                        let first = usize::try_from(part.start)?;
                        let stop = usize::try_from(part.end.min(len as u64))?;
                        let start = usize::try_from(c.offset + (part.start - c.start))?;
                        let range = start..start + (stop - first);
                        let left = audio.part(range.clone())?;
                        let other = right.as_ref().map(|r| r.part(range)).transpose()?;
                        let right = other.as_deref().unwrap_or(&left);
                        let prefix = graph.prefix(index, len)?;
                        let mut line = automation::Curve::new(&c.props.line, start as u64);
                        for (n, frame) in prefix[first..stop].iter_mut().enumerate() {
                            let level = c.gain
                                * line.sample()
                                * c.fades.map_or(1., |f| f.level((start + n) as u64));
                            let ch = c.props.channel.map(usize::from);
                            *frame = [
                                left[n][ch.unwrap_or(0)] * level,
                                right[n][ch.unwrap_or(1)] * level,
                            ];
                        }
                    }
                    if at(part.end) == 0 {
                        continue;
                    }
                    regions.push(Region {
                        source: Source::Audio(audio.clone(), right.clone()),
                        start: at(part.start),
                        stop: at(part.end),
                        offset: c.offset + (part.start - c.start) + cut.unsigned_abs(),
                        track: index,
                        gain: if c.muted { 0. } else { c.gain },
                        fades: c.fades,
                        line: c.props.line.clone(),
                        channel: c.props.channel.map(usize::from),
                    });
                }
            }
        }

        if let Some(graph) = graph.as_mut().filter(|g| g.processed) {
            let beats = self.beats(&score, end)?;
            graph.attach(&parts, &plugins::beats(&beats));
            if self.follows_tempo() || self.hosts_others() {
                graph.attach_tempo(&Arc::new(score.tempo_map(self)));
            }
            for (i, t) in self.tracks.iter().enumerate() {
                let files = t.inserts.iter().filter(|i| i.convolves());
                let files = files
                    .map(|i| {
                        i.impulse
                            .as_ref()
                            .map(|m| open(pool, &m.media)?.whole())
                            .transpose()
                    })
                    .collect::<Result<Vec<_>>>()?;
                graph.load(i, files.into_iter());
            }
        }

        if let Some(graph) = graph.as_ref().filter(|g| g.processed) {
            routing::fits(end, graph.latency, self.sample_rate)?;
        }
        let mut player = Player {
            early: 0,
            graph,
            controls,
            monitor: None,
            repeat: None,
            curves: self.tracks.iter().map(|t| t.gain_points.clone()).collect(),
            score,
            instrument,
            schedule: schedule::Schedule::compile(&regions),
            mixer,
            regions,
            end,
            pos: 0,
            playing: false,
            records: Arc::default(),
            rate: self.sample_rate,
            fed: false,
            live: false,
            drained: 0,
            over: false,
            since: u64::MAX / 2,
            keys: None,
            tap: None,
            aimed: false,
            rest: 0,
            fresh: false,
            seen: None,
            fades: vec![Default::default(); self.tracks.len()],
            clock: 0,
            turns: 0,
            ahead: false,
            until: None,
            whole: false,
            stamp: pool.sources(),
            head: None,
            room: Default::default(),
            lost: Default::default(),
            gaps: 0,
            reader: None,
            reach: 0,
        };
        let held = |r: &Region| match &r.source {
            Source::Audio(a, b) => a.is_held() && b.as_ref().is_none_or(|b| b.is_held()),
            Source::Synth(_) => true,
        };
        if !player.regions.iter().all(held) {
            player.room = [(); 2].map(|_| vec![[0.; 2]; disk::PIECE]);
        }
        player.foresee();
        Ok(player)
    }

    fn has_clicks(&self) -> bool {
        let beating = |i: &plugins::Insert| i.role() == Some(plugins::Role::Beats);
        self.tracks.iter().flat_map(|t| &t.inserts).any(beating)
    }
    /// Whether any plug-in goes by the tempo and the meter.
    fn follows_tempo(&self) -> bool {
        let mut all = self.tracks.iter().flat_map(|t| &t.inserts);
        all.any(plugins::Insert::follows_tempo)
    }
    /// Whether any plug-in of others plays in it.
    fn hosts_others(&self) -> bool {
        let mut all = self.tracks.iter().flat_map(|t| &t.inserts);
        all.any(|i| i.outside.is_some())
    }
    /// What clicks follow, where there are any.
    fn beats(&self, score: &midi::Score, end: u64) -> Result<Vec<midi::ClickSpot>> {
        match self.has_clicks() {
            true => score.beats(self, end),
            false => Ok(vec![]),
        }
    }
    /// Everything about strips and clips that shows without their files.
    fn check_strips(&self) -> Result<()> {
        takes::validate_lanes(&self.tracks)?;
        for t in &self.tracks {
            if !(-1.0..=1.0).contains(&t.balance) || !t.gain.is_finite() {
                return Err("invalid mixer settings".into());
            }
            if t.routing.wide.is_some() {
                if !t.routing.auxiliary && !t.is_master() {
                    return Err(format!("{} cannot be a surround bus", t.name).into());
                }
                plugins::check_wide(t, self.sample_rate)?;
            }
            let places = t.routing.sends.iter().map(|s| &s.surround);
            let mut places = places.chain([&t.props.surround]).flatten();
            if places.any(|s| !s.valid()) {
                return Err(format!("invalid surround position on {}", t.name).into());
            }
            // A strip that places each side has no balance as well.
            let sends = t.routing.sends.iter().filter_map(|s| s.pan);
            let mut pans = t.pan.into_iter().chain(sends);
            if (t.pan.is_some() && t.balance != 0.) || !pans.all(Pan::valid) {
                return Err(format!("invalid pan on {}", t.name).into());
            }
            let sends = &t.routing.sends;
            let mut fine = sends.iter().map(|s| (&s.pan_points, s.pan));
            if !automation::valid_pans(&t.pan_points, t.pan)
                || !fine.all(|(points, pan)| automation::valid_pans(points, pan))
            {
                return Err(format!("invalid pan automation in {}", t.name).into());
            }
            if !sends
                .iter()
                .all(|s| automation::valid(&s.gain_points, automation::MAX_GAIN))
            {
                return Err(format!("invalid send automation in {}", t.name).into());
            }
            if !automation::valid(&t.gain_points, automation::MAX_GAIN) {
                return Err(format!("invalid gain automation in {}", t.name).into());
            }
            let still = |s: &Send| s.still.is_none_or(|own| own.valid(s.pan));
            let own = t.props.automation.still;
            let off = t.props.automation.mode == AutomationMode::Off;
            if off != own.is_some()
                || !own.is_none_or(|own| own.valid(t.pan))
                || !sends.iter().all(still)
            {
                return Err(format!("invalid controls without automation in {}", t.name).into());
            }
            for clip in &t.clips {
                validate_region(t, clip, u64::MAX)?;
            }
        }
        Ok(())
    }
    /// The notes of a track as they are played, where they are written.
    fn played_notes(
        &self,
        track: usize,
        score: &midi::Score,
        scales: &[(u64, u16)],
        room: &mut usize,
    ) -> Result<Vec<midi::Note>> {
        if !self.is_active(track) {
            return Ok(vec![]);
        }
        let inserts = &self.tracks[track].inserts;
        let notes = plugins::perform(inserts, &score.notes[track], scales, room)?;
        plugins::sequenced(inserts, notes, score, room)
    }
    /// Where the notes of each track sound if they come so many frames later, or
    /// earlier below zero.
    fn note_places(&self, later: i64) -> Result<Vec<Vec<std::ops::Range<u64>>>> {
        let score = midi::Score::compile(self)?;
        let scales = score.scales(self)?;
        let mut room = plugins::ROOM;
        let places = |i| {
            let notes = self.played_notes(i, &score, &scales, &mut room)?;
            let places = notes.iter().filter_map(|n| moved(n, later));
            Ok(places.map(|p| p.0).collect())
        };
        (0..self.tracks.len()).map(places).collect()
    }
    /// Where the session ends, or the last of its notes if they come so much later.
    pub fn heard_end(&self, later: i64) -> Result<u64> {
        let mut end = self.end()?;
        if self.has_midi_properties() {
            end = end.max(self.hushed()?.end()?);
        }
        if later <= 0 {
            return Ok(end);
        }
        let notes = self.heard()?.played()?.note_places(later)?;
        Ok(notes.iter().flatten().map(|n| n.end).fold(end, u64::max))
    }
    /// Notes for the built-in voice of a track, or cues for its own instrument, which
    /// come so many frames later, or earlier below zero.
    fn perform(
        &self,
        track: usize,
        score: &midi::Score,
        scales: &[(u64, u16)],
        room: &mut usize,
        later: i64,
    ) -> Result<(Vec<midi::Note>, plugins::Both)> {
        if !self.is_active(track) {
            return Ok(Default::default());
        }
        let inserts = &self.tracks[track].inserts;
        let notes = self.played_notes(track, score, scales, room)?;
        let both = [false, true].map(|others| {
            let mut own = inserts.iter().filter(|i| i.hears_all() == others);
            let plays = own.clone().any(plugins::Insert::plays);
            if own.next().is_none() || !others && !plays {
                return Ok(Default::default());
            }
            match plugins::cues(self, track, &notes, score, later, others) {
                // What an effect of others may go by does not keep the track from playing.
                Err(_) if !plays => Ok(Default::default()),
                cues => cues,
            }
        });
        let [ours, others] = both;
        let plays = inserts.iter().any(plugins::Insert::plays);
        let notes = if plays || self.tracks[track].speaks_alone() {
            vec![]
        } else {
            notes
        };
        Ok((notes, [ours?, others?]))
    }
    /// After edits that take something away. That can ask for more as well, but
    /// a session that was too much already may only get lighter.
    fn check_less(&self, before: &Self) -> Result<()> {
        match self.check_mix() {
            Err(e) if before.check_mix().is_ok() => Err(e),
            _ => self.check_tracks(),
        }
    }
    /// After edits that can put more to work than fits. Opens no files.
    fn check_mix(&self) -> Result<()> {
        if let Some(l) = self
            .locations
            .iter()
            .find(|l| !l.general.fits(self.sample_rate))
        {
            return Err(format!("memory location {} has too long a roll", l.number).into());
        }
        self.check_tracks()?;
        let heard = self.heard()?;
        heard.check_strips()?;
        let heard = heard.played()?;
        let end = self.end()?;
        routing::Graph::check(
            &heard.tracks,
            self.sample_rate,
            end,
            self.grouping.uncompensated,
        )?;
        let score = midi::Score::compile(&heard)?;
        let scales = score.scales(&heard)?;
        heard.beats(&score, end)?;
        let mut room = plugins::ROOM;
        for i in 0..heard.tracks.len() {
            heard.perform(i, &score, &scales, &mut room, 0)?;
        }
        Ok(())
    }
}

/// Where a note sounds that comes so many frames later, and how much of it is over by
/// then. None for one that ends ahead of the session.
fn moved(note: &midi::Note, later: i64) -> Option<(std::ops::Range<u64>, u64)> {
    let place = note.start.saturating_add_signed(later)..note.stop.saturating_add_signed(later);
    let ahead = later.min(0).unsigned_abs();
    (!place.is_empty()).then_some((place, ahead.saturating_sub(note.start)))
}

/// Whether a clip fits into what it plays, where the shortest recording behind it has so
/// many frames.
fn validate_region(t: &Track, c: &Clip, shortest: u64) -> Result<u64> {
    validate_played(t, c, c.file_length(shortest)?)
}
/// The same for how long that is itself.
fn validate_played(t: &Track, c: &Clip, len: u64) -> Result<u64> {
    if let Some(fx) = &c.props.effects {
        fx.validate()?;
    }
    let gain = t.gain * c.gain;
    if !gain.is_finite()
        || c.frames == 0
        || c.fades.is_some_and(|f| !f.valid(len))
        || !automation::valid(&c.props.line, MAX_CLIP_GAIN * 1.0001)
        || c.props.channel.is_some_and(|n| n > 1 || c.right.is_some())
        || c.offset.checked_add(c.frames).is_none_or(|n| n > len)
        || !elastic::is_shift(c.cents())
        || c.formants()
            .is_some_and(|target| !elastic::is_shift(target))
    {
        return Err(format!("invalid clip in {}", t.name).into());
    }
    Ok(c.start.checked_add(c.frames).ok_or("timeline overflow")?)
}

/// The samples, and whether the file has two channels.
fn decode(path: &Path, hz: u32, identity: Option<&str>) -> Result<(Vec<Frame>, bool)> {
    decode_staging(path, hz, identity, STAGED)
}
/// Files up to this size are held in memory while they are decoded.
const STAGED: u64 = 256 << 20;
fn decode_staging(
    path: &Path,
    hz: u32,
    identity: Option<&str>,
    staged: u64,
) -> Result<(Vec<Frame>, bool)> {
    let Some(expected) = identity else {
        return samples(wav::open(path)?, hz, &|| false);
    };
    let verify = |actual: String| match actual == expected {
        true => Ok(()),
        false => Err(mismatch(path)),
    };
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Decode the bytes we hashed. Never reopen by path between verification
    // and decode. Only one additional source file is staged at a time.
    if file.metadata()?.len() <= staged {
        let mut bytes = Vec::new();
        verify(assets::drain(&file, path, &mut bytes)?)?;
        return samples(wav::stream(std::io::Cursor::new(bytes))?, hz, &|| false);
    }
    // A large one is read from the open file, each block verified again.
    let (hash, verified) = assets::Verified::new(file, path, &|| false)?;
    verify(hash)?;
    samples(wav::stream(verified)?, hz, &|| false)
}
fn mismatch(path: &Path) -> String {
    format!(
        "media SHA-256 mismatch: {}. Relink from an unchanged copy.",
        path.display()
    )
}
fn samples<R: std::io::Read>(
    r: hound::WavReader<R>,
    hz: u32,
    stop: &dyn Fn() -> bool,
) -> Result<(Vec<Frame>, bool)> {
    let mut frames = Vec::new();
    let wide = sample_frames(r, hz, stop, |frame| {
        frames.push(frame);
        Ok(())
    })?;
    Ok((frames, wide))
}
fn sample_frames<R: std::io::Read>(
    mut r: hound::WavReader<R>,
    hz: u32,
    stop: &dyn Fn() -> bool,
    mut output: impl FnMut(Frame) -> Result<()>,
) -> Result<bool> {
    let s = r.spec();
    if s.sample_rate != hz || !(1..=2).contains(&s.channels) {
        return Err("expected mono or stereo audio at the rate of the session".into());
    }
    let mut left = None;
    let mut push = |i: usize, x: f32| -> Result<()> {
        if i.is_multiple_of(1 << 16) && stop() {
            return Err("no longer wanted".into());
        }
        if !x.is_finite() {
            return Err("non-finite WAV sample".into());
        }
        if s.channels == 1 {
            output([x, x])?;
        } else if let Some(first) = left.take() {
            output([first, x])?;
        } else {
            left = Some(x);
        }
        Ok(())
    };
    match s.sample_format {
        hound::SampleFormat::Float => {
            for (i, x) in r.samples::<f32>().enumerate() {
                push(i, x?)?
            }
        }
        hound::SampleFormat::Int => {
            let scale = 2f32.powi(1 - i32::from(s.bits_per_sample));
            for (i, x) in r.samples::<i32>().enumerate() {
                push(i, x? as f32 * scale)?
            }
        }
    }
    if left.is_some() {
        return Err("incomplete stereo frame".into());
    }
    Ok(s.channels == 2)
}

enum Source {
    /// The second one, if any, supplies the right side.
    Audio(disk::Media, Option<disk::Media>),
    Synth(midi::Voice),
}
struct Region {
    source: Source,
    start: u64,
    stop: u64,
    offset: u64,
    track: usize,
    gain: f32,
    fades: Option<Fades>,
    /// Clip gain by frame of the recording.
    line: Arc<[GainPoint]>,
    /// Plays this channel of the recording on both sides.
    channel: Option<usize>,
}
/// The frames of the session that a take records, which can change while it plays.
#[derive(Default)]
pub struct TakeSpan(AtomicU64, AtomicU64);
impl TakeSpan {
    /// From this frame on.
    pub fn begin(&self, from: u64) {
        // None are between the two.
        self.0.store(from, Ordering::Relaxed);
        self.1.store(u64::MAX, Ordering::Release);
    }
    /// Up to this frame.
    pub fn end(&self, to: u64) {
        self.1.store(to, Ordering::Release);
    }
    fn now(&self) -> (u64, u64) {
        let to = self.1.load(Ordering::Acquire);
        (self.0.load(Ordering::Relaxed), to)
    }
}
/// Frames of the session one after the other, which go round in a loop.
#[derive(Clone, Copy, Debug)]
pub struct Rolling {
    at: u64,
    wraps: Option<(u64, u64)>,
}
impl Rolling {
    /// The frame that is played so many samples later.
    pub fn frame(&self, later: usize) -> u64 {
        let at = self.at + later as u64;
        match self.wraps {
            Some((from, to)) if self.at < to && at >= to => from + (at - to) % (to - from),
            _ => at,
        }
    }
}
pub struct Player {
    /// Frames to render ahead of the session.
    early: u64,
    graph: Option<routing::Graph>,
    controls: plugins::Controls,
    monitor: Option<Vec<automation::Trims>>,
    repeat: Option<std::ops::Range<u64>>,
    curves: Vec<Arc<[GainPoint]>>,
    score: midi::Score,
    instrument: midi::Instrument,
    mixer: Mixer,
    regions: Vec<Region>,
    schedule: schedule::Schedule,
    end: u64,
    pos: u64,
    playing: bool,
    /// What is recorded to it, for plug-ins that want to know.
    records: Arc<TakeSpan>,
    rate: u32,
    /// Audio has entered the plug-ins since they were last silenced.
    fed: bool,
    /// Live inputs were played in the last block, be it after the end.
    live: bool,
    /// Frames rendered past the end to let plug-ins finish.
    drained: u64,
    /// All of that has sounded. A pause before that holds on to the rest.
    over: bool,
    /// Frames rendered since all plug-ins and delays were silent.
    since: u64,
    /// Plays the key inputs of live strips ahead of the rest.
    keys: Option<Box<keys::Keys>>,
    /// Notes what the tracks in it play into keys.
    tap: Option<Feed>,
    /// The faders and controls were read for the next block.
    aimed: bool,
    /// Frames that sound after the end, as known when they were read.
    rest: u64,
    /// The next reading of the faders is not to be faded to.
    fresh: bool,
    /// The faders, if its owner tells when to read them.
    seen: Option<Box<Seen>>,
    /// The curves it had before, for each strip.
    fades: Vec<automation::Fade>,
    /// Frames rendered while it played, for those.
    clock: u64,
    /// How often the loop has come round.
    turns: u64,
    /// It runs into the loop from before it.
    ahead: bool,
    /// The end was moved here, away from that of the session.
    until: Option<u64>,
    /// What it plays goes into a file with all that rings on.
    whole: bool,
    /// What the plug-ins of others were when it was made, see `plugins::Hosts::stamp`.
    stamp: SourceStamp,
    /// Tells the thread that reads recordings where this is. Without it whatever plays
    /// waits for the disk.
    head: Option<Arc<disk::Head>>,
    /// Where both sides of a recording are put that is not held.
    room: [Vec<Frame>; 2],
    lost: disk::Lost,
    /// How often something was not there in time.
    gaps: u64,
    /// A hand moves it, no further than to here.
    reader: Option<Box<scrub::Reader>>,
    reach: u64,
}
/// So many marks of a strip are remembered. Whoever sets a new one looks first,
/// so no more than two are ever new.
pub const HEARD: usize = 4;
/// All faders as they were at one moment, and as they are being read.
struct Seen {
    now: Vec<automation::Levels>,
    next: Vec<automation::Levels>,
    /// The same for all sends.
    sends: [Vec<automation::Drawn>; 2],
    /// The marks that came with each.
    marks: Vec<[u64; 2]>,
    /// The last ones that were heard, and the frame and turn since when.
    told: Vec<[[u64; 3]; HEARD]>,
}
impl Player {
    /// From here on it reads its faders only by `look`, and follows them only
    /// by `accept`. Call on the control thread.
    pub fn lead(&mut self) {
        if self.monitor.is_none() {
            self.enable_monitoring();
        }
        self.aim_solo();
        let now = (0..self.curves.len()).map(|i| self.mixer.read(i));
        let now = now.collect::<Vec<_>>();
        let next = now.clone();
        let marks = (0..now.len()).map(|i| [self.mixer.marked(i); 2]);
        let sends = (0..self.mixer.sends()).map(|n| self.mixer.send(n));
        let sends = sends.collect::<Vec<_>>();
        self.seen = Some(Box::new(Seen {
            sends: [sends.clone(), sends],
            marks: marks.collect(),
            told: vec![Default::default(); now.len()],
            now,
            next,
        }));
        // The first block starts right there.
        self.fresh = true;
    }
    /// Makes room to change over to other curves, which `turn_over` needs. Call
    /// on the control thread, and before it plays if monitoring is not enabled:
    /// nobody has noted what was heard until then.
    pub fn expect_curves(&mut self) -> Result<()> {
        if self.monitor.is_none() && self.clock > 0 {
            return Err("other curves have to be expected before playback".into());
        }
        if let Some(keys) = &mut self.keys {
            keys.expect_curves()?;
        }
        // What was heard last is what a change fades from.
        if self.monitor.is_none() {
            self.enable_monitoring();
        }
        match self.graph.as_mut().filter(|g| g.processed) {
            Some(graph) => graph.expect_curves(),
            None => Ok(()),
        }
    }
    /// Reads all faders. Safe to call while the device plays.
    pub fn look(&mut self) {
        let seen = self.seen.iter_mut();
        let next = seen.flat_map(|s| s.next.iter_mut().zip(&mut s.marks));
        for (i, (next, marks)) in next.enumerate() {
            *next = self.mixer.read(i);
            marks[1] = self.mixer.marked(i);
        }
        if let Some(seen) = &mut self.seen {
            for (n, next) in seen.sends[1].iter_mut().enumerate() {
                *next = self.mixer.send(n);
            }
        }
        self.look_solo();
    }
    fn look_solo(&mut self) {
        let path = self.graph.as_mut().and_then(|g| g.listen.as_mut());
        if let Some(path) = path {
            path.look(&self.mixer);
        }
    }
    /// For whoever has no `look`: what the mixer says now counts for a block.
    fn aim_solo(&mut self) {
        if self.seen.is_none() {
            self.look_solo();
            self.accept();
        }
    }
    /// What was read last counts from the next block on. Without this, all
    /// stays as it was.
    pub fn accept(&mut self) {
        if let Some(seen) = &mut self.seen {
            let Seen {
                now,
                next,
                marks,
                sends: [sends, new],
                ..
            } = &mut **seen;
            now.copy_from_slice(next);
            sends.copy_from_slice(new);
            marks.iter_mut().for_each(|m| m[0] = m[1]);
        }
        if let Some(path) = self.graph.as_mut().and_then(|g| g.listen.as_mut()) {
            path.accept();
        }
    }
    /// What `accept` took on since the last call is heard from this frame on, in
    /// this turn of the loop. If nothing is played by now, it waits for the next
    /// call. The mixer tells whoever set it, on this side of the two that it has.
    pub fn tell_taken(&mut self, from: Option<(u64, u64)>, side: usize) {
        let seen = self.seen.iter_mut();
        let strips = seen.flat_map(|s| s.marks.iter().zip(&mut s.told));
        for (i, ([now, _], told)) in strips.enumerate() {
            if let Some((at, turns)) = from
                && *now != told[0][0]
            {
                told.rotate_right(1);
                told[0] = [*now, at, turns];
            }
            self.mixer.take(i, side, *told);
        }
    }
    /// It goes on elsewhere, so what is heard is told of once more.
    pub fn tell_again(&mut self) {
        let told = self.seen.iter_mut().flat_map(|s| &mut s.told);
        told.for_each(|t| *t = Default::default());
    }
    /// The same as `turn_over` and `accept` right ahead of a seek, which leaves
    /// nothing that could fade. So nothing waits.
    pub fn cut_over(&mut self, new: &mut Curves) {
        self.stop_fades();
        self.turn_over(new);
        self.accept();
    }
    /// Has all strips play by these curves from the next block on, with the
    /// faders that are accepted for it. Both change over within one fade. While
    /// a strip that gets another curve still fades from an older one, none of
    /// them is taken, so that all that was set together is heard together. Call
    /// this before every block until it returns true, and accept no faders until
    /// then. Safe while the device plays.
    pub fn turn_over(&mut self, new: &mut Curves) -> bool {
        if new.own.curves.len() != self.curves.len() {
            return true;
        }
        self.settle();
        let keys = self.keys.as_ref().map(|k| k.player());
        if self.is_busy(&new.own) || keys.is_some_and(|k| k.is_busy(&new.keys)) {
            return false;
        }
        // One answer for both, as only this one knows what still sounds on.
        let heard = self.is_heard();
        for i in 0..self.curves.len() {
            if !Arc::ptr_eq(&self.curves[i], &new.own.curves[i]) {
                self.change_curve(i, &mut new.own.curves[i], heard);
                if let Some(keys) = &mut self.keys {
                    // These come through no later than its own.
                    keys.change_curve(i, &mut new.keys.curves[i], heard);
                }
            }
        }
        self.change_pans(&mut new.own.paths, heard);
        self.change_sends(&mut new.own.sends, heard);
        self.change_gates(&mut new.own.gates, heard);
        if let Some(keys) = &mut self.keys {
            keys.change_pans(&mut new.keys.paths, heard);
            keys.change_sends(&mut new.keys.sends, heard);
            keys.change_gates(&mut new.keys.gates, heard);
        }
        true
    }
    /// A strip that this changes still fades from an older change. A pause holds
    /// on to that, and what clears all sound ends it.
    fn is_busy(&self, new: &automation::Turn) -> bool {
        let mut curves = self.curves.iter().zip(&new.curves).zip(&self.fades);
        let mut paths = new.paths.iter();
        let mut sends = new.sends.iter();
        let mut gates = new.gates.iter();
        curves.any(|((old, new), fade)| fade.was.is_some() && !Arc::ptr_eq(old, new))
            || self.graph.as_ref().is_some_and(|g| {
                paths.any(|&(i, _)| g.pans_over(i))
                    || sends.any(|s| g.send_turns(s.0))
                    || gates.any(|&(i, _)| g.gate_turns(i))
            })
    }
    fn stop_fades(&mut self) {
        self.fades.iter_mut().for_each(|f| f.was = None);
        self.graph.iter_mut().for_each(routing::Graph::rest_pans);
        if let Some(keys) = &mut self.keys {
            keys.player_mut().stop_fades();
        }
    }
    /// The same as `change_curve` for pans.
    fn change_pans(&mut self, new: &mut [(usize, automation::Lane)], heard: bool) {
        let Some(graph) = &mut self.graph else { return };
        let trims = self.monitor.as_ref().filter(|_| heard);
        for (i, lane) in new {
            let was = trims.and_then(|t| t.get(*i));
            let was = was.map(|t| [t[2].at(0), t[3].at(0)]);
            graph.turn_pan(*i, lane, was, self.clock);
            if let Some(fade) = self.fades.get_mut(*i) {
                fade.moved = true;
            }
        }
    }
    /// The same for the levels and pans of sends.
    fn change_sends(&mut self, new: &mut [([usize; 2], [automation::Lane; 2])], heard: bool) {
        let heard = heard && self.monitor.is_some();
        if let Some(graph) = &mut self.graph {
            for (at, lanes) in new {
                graph.turn_send(*at, lanes, heard, self.clock);
            }
        }
    }
    /// The same for the mutes that key inputs hear.
    fn change_gates(&mut self, new: &mut [(usize, automation::Lane)], heard: bool) {
        let Some(graph) = &mut self.graph else { return };
        let trims = self.monitor.as_ref().filter(|_| heard);
        for (i, lane) in new {
            let was = trims.and_then(|t| t.get(*i)).map(|t| t[4].at(0)[0]);
            graph.turn_gate(*i, lane, was, self.clock);
        }
    }
    /// What `Curves::pans` and `Curves::sends` have to know of this player.
    pub fn delays(&self) -> automation::Delays {
        let late = |p: &Self| p.graph.as_ref().map_or(vec![], |g| g.late.clone());
        automation::Delays {
            own: late(self),
            keys: self.keys.as_ref().map(|k| late(k.player())),
            sides: self.graph.as_ref().map_or(vec![], |g| g.sides()),
            counts: self.graph.as_ref().map_or(vec![], |g| g.counts()),
            sends: [Some(self), self.keys.as_ref().map(|k| k.player())].map(|p| {
                p.and_then(|p| p.graph.as_ref())
                    .map_or(vec![], |g| g.tails())
            }),
        }
    }
    /// Whether a change could be heard as a jump.
    fn is_heard(&self) -> bool {
        self.playing || self.fed || self.live
    }
    /// Leaves in `new` what is needed no more. `heard` is whether anything sounds.
    fn change_curve(&mut self, i: usize, new: &mut Points, heard: bool) {
        let fade = &mut self.fades[i];
        std::mem::swap(&mut self.curves[i], new);
        fade.fresh = true;
        if fade.was.is_some() {
            // What fades is older still, and nothing is heard meanwhile.
            return;
        }
        std::mem::swap(&mut fade.curve, new);
        let trims = self.monitor.as_ref().filter(|_| heard);
        fade.was = trims.map(|t| [t[i][0].at(0), t[i][1].at(0)]);
        fade.start = self.clock;
        if fade.was.is_some()
            && fade.curve.is_empty()
            && let Some(graph) = self.graph.as_mut().filter(|g| g.processed)
        {
            graph.fill(i);
        }
    }
    fn fade_length(&self) -> usize {
        (self.rate / 200).max(1) as usize
    }
    /// Forgets the curves that have faded.
    fn settle(&mut self) {
        let length = self.fade_length();
        for (i, fade) in self.fades.iter_mut().enumerate() {
            let late = self.graph.as_ref().map_or(0, |g| g.late[i]);
            if self.clock - fade.start >= (late + length) as u64 {
                fade.was = None;
            }
        }
        if let Some(graph) = &mut self.graph {
            graph.settle(self.clock, length);
        }
        if let Some(keys) = &mut self.keys {
            keys.player_mut().settle();
        }
    }
    /// The loop that it plays.
    pub fn repeats(&self) -> Option<std::ops::Range<u64>> {
        self.repeat.clone()
    }
    /// How often the loop has come round since the player was made.
    pub fn turns(&self) -> u64 {
        self.turns
    }
    pub fn into_score(self) -> midi::Score {
        self.score
    }
    pub fn mixer(&self) -> Mixer {
        self.mixer.clone()
    }
    /// Live plug-in controls, safe to use while the device plays.
    pub fn controls(&self) -> plugins::Controls {
        self.controls.clone()
    }
    /// Frames by which plug-ins delay the output.
    pub fn latency(&self) -> usize {
        self.graph.as_ref().map_or(0, |g| g.latency)
    }
    /// An error once a plug-in has left something out of what goes into a file.
    fn sound(&self) -> Result<()> {
        if let Some(why) = &self.lost.fault {
            return Err(why.as_str().into());
        }
        match self.graph.as_ref().and_then(|g| g.failed()) {
            Some(why) => Err(why.into()),
            None => Ok(()),
        }
    }
    /// The plug-ins of others that it was made with. Another number in the pool by now
    /// means that it is to be made anew.
    pub fn stamp(&self) -> u64 {
        self.stamp.plugins
    }
    pub fn sources(&self) -> SourceStamp {
        self.stamp
    }
    /// Whether all that it plays through can be heard by now. For the callback: whatever
    /// plays goes on until then.
    pub fn ready(&self) -> bool {
        let own = self.graph.as_ref().is_none_or(|g| g.ready());
        own && self.keys.as_ref().is_none_or(|k| k.player().ready())
    }
    /// An error if there would be more to write by now than there was at the start.
    fn rung_out(&self) -> Result<()> {
        let longer = |g: &routing::Graph| g.rings_longer();
        match self.whole && self.graph.as_ref().is_some_and(longer) {
            true => Err(render::Longer.into()),
            false => Ok(()),
        }
    }
    fn processed(&self) -> bool {
        self.graph.as_ref().is_some_and(|g| g.processed)
    }
    /// Frames after the end in which delays and reverbs still sound.
    pub fn tail(&mut self) -> u64 {
        self.tail_of(|_| true, false)
    }
    /// The same of the stereo master alone, for files.
    fn master_tail(&mut self) -> u64 {
        self.tail_of(|output| output.is_none(), true)
    }
    /// Of the outputs that count, by their numbers, and none for the master. A `file`
    /// leaves out what is shut, while playback can still have that opened.
    fn tail_of(&mut self, counts: impl Fn(Option<usize>) -> bool, file: bool) -> u64 {
        let rate = f64::from(self.rate);
        let shut = file.then_some(self.end);
        let mut graph = self.graph.as_mut().filter(|g| g.processed);
        if let Some(g) = graph.as_mut().filter(|_| file) {
            // A file ends by the levels and curves as they are now.
            let (mixer, curves) = (&self.mixer, &self.curves);
            let strip = |i: usize| match mixer.read(i)[0] == [0.; 2] {
                true => 0,
                false => routing::silent_from(&curves[i]),
            };
            g.see_shut(strip, |n| mixer.send(n)[0] == [0.; 2]);
        }
        graph.map_or(0, |g| (g.tail(counts, shut) * rate).ceil() as u64)
    }
    /// Plug-ins that follow the tempo go by that of this session, from this frame on,
    /// as what is played here is a part of it. Call before it plays.
    pub fn follow_tempo_of(&mut self, doc: &Session, from: u64) -> Result<()> {
        if let Some(graph) = &mut self.graph {
            let map = midi::Score::compile(doc)?.tempo_map(doc);
            graph.attach_tempo(&Arc::new(map.from(i64::try_from(from)?)));
        }
        self.foresee();
        Ok(())
    }
    /// Where the next frames lie in the session, if it plays.
    pub fn rolls(&self) -> Option<Rolling> {
        let plays = self.playing && self.reader.is_none();
        let wraps = self.repeat.as_ref().map(|r| (r.start, r.end));
        plays.then_some(Rolling {
            at: self.pos,
            wraps,
        })
    }
    /// Work out ahead of playback how long what moves in plug-ins rings on.
    fn foresee(&mut self) {
        let moves = |g: &&mut routing::Graph| g.moves();
        if let Some(graph) = self.graph.as_mut().filter(moves) {
            graph.foresee(self.end, self.rate);
            graph.reset(self.pos);
        }
    }
    /// Playback reached the end and every plug-in has finished sounding.
    pub fn finished(&self) -> bool {
        self.pos == self.end && !self.playing
    }
    /// Recordings that are not held come from a cache from here on, and nothing waits
    /// for the disk any more. What the place needs where it is, and the start of its
    /// loop, are read before this returns. Call on the control thread, after the last
    /// change of the loop and ahead of the device.
    pub fn stream(&mut self) -> Result<()> {
        if let Some(keys) = &mut self.keys {
            keys.player_mut().stream()?;
        }
        let parts = self.regions.iter().filter_map(|r| match &r.source {
            Source::Audio(left, right) => Some((r, std::iter::once(left).chain(right))),
            Source::Synth(_) => None,
        });
        let parts = parts.flat_map(|(r, both)| both.map(|m| (r.start..r.stop, r.offset, m)));
        let hand = self.reader.as_ref().map(|r| r.at());
        let at = hand.unwrap_or_else(|| self.locate(self.pos));
        let start = self.repeat.as_ref().map_or(at, |r| r.start);
        self.head = disk::Head::new(self.rate, (at, start), hand.is_some(), parts);
        self.head.as_ref().map_or(Ok(()), |head| head.follow())
    }
    /// Has everything there for a seek to this frame, which then waits for nothing. For
    /// the control thread.
    pub fn seeker(&self) -> impl Fn(u64) + use<> {
        let keys = self.keys.as_ref().and_then(|k| k.player().head.as_ref());
        // Nothing is read for a player that is gone.
        let own = [self.head.as_ref(), keys].map(|h| h.map(Arc::downgrade));
        move |frame| {
            for head in own.iter().flatten().filter_map(std::sync::Weak::upgrade) {
                head.next.store(frame, Relaxed);
                head.prime();
            }
        }
    }
    /// How often since the last time a recording was not there when it had to sound.
    pub fn take_gaps(&mut self) -> u64 {
        std::mem::take(&mut self.gaps)
    }
    fn silence(&mut self) {
        if let Some(head) = &self.head {
            head.at.store(self.pos, Relaxed);
        }
        (self.fed, self.live) = (false, false);
        self.drained = 0;
        self.over = false;
        // Nothing is left that could fade.
        self.stop_fades();
        if self.monitor.is_some() {
            self.since = 0;
        }
        if let Some(graph) = &mut self.graph {
            if self.tap.is_none() {
                graph.aim();
            }
            graph.reset(self.pos);
        }
        if let Some(keys) = &mut self.keys {
            keys.follow(self.graph.as_ref(), self.monitor.as_deref());
            match self.ahead {
                true => keys.approach(self.pos),
                false => keys.seek(self.pos),
            }
        }
    }
    /// Read the faders and controls. A block keeps to what they are here, and a
    /// player for keys to what its owner has read.
    fn aim(&mut self) {
        if self.tap.is_some() {
            return;
        }
        self.aim_solo();
        let fresh = std::mem::take(&mut self.fresh);
        if let Some(trims) = &mut self.monitor {
            for (i, trim) in trims.iter_mut().enumerate() {
                let levels = match &self.seen {
                    Some(seen) => seen.now[i],
                    None => self.mixer.read(i),
                };
                let turned = std::mem::take(&mut self.fades[i].fresh);
                let moved = std::mem::take(&mut self.fades[i].moved);
                if fresh {
                    *trim = levels.map(automation::Trim::fixed);
                    continue;
                }
                if turned {
                    // They fade together with their curve.
                    trim[0] = automation::Trim::fixed(levels[0]);
                    trim[1] = automation::Trim::fixed(levels[1]);
                }
                if moved {
                    trim[2] = automation::Trim::fixed(levels[2]);
                    trim[3] = automation::Trim::fixed(levels[3]);
                }
                for (t, level) in trim.iter_mut().zip(levels) {
                    t.retarget(level, (self.rate / 200).max(1));
                }
            }
            self.graph.iter().for_each(|g| g.align(trims));
        }
        if let Some(graph) = &mut self.graph {
            graph.aim();
            let glide = self.monitor.as_ref().filter(|_| !fresh);
            let length = glide.map(|_| (self.rate / 200).max(1));
            self.draw_sends(length);
        }
        // Nothing sounds on if it starts at the end.
        self.rest = match self.fed || self.processed() && self.pos < self.end {
            true => self.latency() as u64 + self.tail(),
            false => 0,
        };
    }
    /// Has all sends go to where they were set, at once without a `length`.
    fn draw_sends(&mut self, length: Option<u32>) {
        if let Some(graph) = &mut self.graph {
            graph.draw(length, |n| match &self.seen {
                Some(seen) => seen.sends[0][n],
                None => self.mixer.send(n),
            });
        }
    }
    fn locate(&self, frame: u64) -> u64 {
        match &self.repeat {
            Some(range) if self.ahead && frame < range.start => frame,
            Some(range) if !range.contains(&frame) => range.start,
            _ => frame.min(self.end),
        }
    }
    /// Offline rendering of at most one tile, past the session end if needed.
    fn step(&mut self, out: &mut [Frame]) {
        out.fill([0.; 2]);
        self.clear_outputs(out.len());
        self.aim();
        self.render_span(out, 0, &[], 0);
    }
    pub fn sample_rate(&self) -> u32 {
        self.rate
    }
    pub fn position(&self) -> u64 {
        self.pos
    }
    pub fn end(&self) -> u64 {
        self.end
    }
    /// Call on the control thread before handing the player to the device.
    pub fn enable_monitoring(&mut self) {
        self.fresh = false;
        // The inputs come over from their own buses while the player starts.
        self.since = 0;
        if let Some(keys) = &mut self.keys {
            keys.enable_monitoring();
        }
        self.monitor = Some(
            (0..self.curves.len())
                .map(|i| self.mixer.read(self.mixer.lead(i)))
                .map(|levels| levels.map(automation::Trim::fixed))
                .collect(),
        );
        if let Some(graph) = &mut self.graph {
            graph.draw(None, |n| self.mixer.send(n));
        }
    }
    pub fn set_loop(&mut self, range: Option<std::ops::Range<u64>>) -> Result<()> {
        if range
            .as_ref()
            .is_some_and(|r| r.is_empty() || r.end > self.end)
        {
            return Err("loop must be a nonempty range inside the session".into());
        }
        if let Some(keys) = &mut self.keys {
            keys.set_loop(range.clone());
        }
        self.repeat = range;
        self.seek(self.pos);
        Ok(())
    }
    /// A take records these frames of the session. Call it ahead of playback.
    pub fn record(&mut self, what: &Arc<TakeSpan>) {
        self.records = what.clone();
        if let Some(keys) = &mut self.keys {
            keys.player_mut().records = what.clone();
        }
    }
    /// The first frame that is recorded by now, and the one behind the last.
    pub fn records(&self) -> (u64, u64) {
        self.records.now()
    }
    /// Continue from the current position. Echoes in flight carry on.
    pub fn play(&mut self) {
        let at = self.locate(self.pos);
        if at != self.pos {
            self.seek(at);
        }
        self.turn(true);
    }
    fn turn(&mut self, playing: bool) {
        self.playing = playing;
        if let Some(keys) = &mut self.keys {
            keys.turn(playing);
        }
    }
    pub fn pause(&mut self) {
        self.turn(false);
    }
    pub fn stop(&mut self) {
        self.pause();
        self.pos = 0;
        self.silence();
    }
    pub fn seek(&mut self, frame: u64) {
        self.ahead = false;
        self.pos = self.locate(frame);
        self.silence();
    }
    /// The same, but a loop only begins once it is reached.
    pub fn approach(&mut self, frame: u64) {
        // The place is settled first, as plug-ins start out from there.
        self.ahead = true;
        self.pos = self.locate(frame);
        self.silence();
    }
    /// Goes on from where another player is. One that has not reached the loop
    /// yet plays up to it.
    pub fn go_on(&mut self, frame: u64) {
        match self.repeat.as_ref().is_some_and(|r| frame < r.start) {
            true => self.approach(frame),
            false => self.seek(frame),
        }
    }
    /// Ends here instead of at the end of the session. What sounds then fades
    /// quickly, and only plug-ins ring on. Call before it plays.
    pub fn end_at(&mut self, frame: u64) {
        if frame < self.end {
            (self.end, self.until) = (frame, Some(frame));
            self.pos = self.pos.min(frame);
            if let Some(graph) = &mut self.graph {
                graph.end_at(frame);
            }
            if let Some(keys) = &mut self.keys {
                keys.end_at(frame);
            }
            self.foresee();
        }
    }
    /// Only the beats go on from here, up to the end. Call before it plays.
    pub fn rest_at(&mut self, frame: u64) {
        if let Some(graph) = &mut self.graph {
            graph.rest_at(frame);
        }
        if let Some(keys) = &mut self.keys {
            keys.rest_at(frame);
        }
    }
    /// Render into caller storage. Trailing frames and paused blocks are silent.
    pub fn render(&mut self, out: &mut [Frame]) {
        self.render_with(out, &[]);
    }
    /// Whether it can process what live inputs send to the buses.
    pub fn takes_live(&self) -> bool {
        self.graph.is_some()
    }
    /// The same with live inputs on its buses. Those go on after the end.
    pub fn render_with(&mut self, out: &mut [Frame], live: &[&Feed]) {
        if let Some(reader) = &self.reader {
            // It never comes to the end, wherever the hand is.
            let last = self.end.saturating_sub(out.len() as u64 + 1);
            self.pos = reader.at().min(last);
        }
        // Delays stand still while it is paused.
        if self.mix(out, live) {
            self.since = self.since.saturating_add(out.len() as u64);
        }
        self.lost.keys = false;
    }
    fn entry(&self) -> routing::Entry {
        routing::Entry {
            since: self.since,
            length: (self.rate / 200).max(1) as usize,
        }
    }
    /// How much of the live inputs its output holds in each frame of the next
    /// block, counted from 0. They take as long as plug-ins delay all else.
    pub fn live_level(&self) -> impl Fn(usize) -> f32 + use<> {
        let (entry, late) = (self.entry(), self.latency());
        move |n| entry.at(n + 1, late)
    }
    /// Returns whether anything was rendered.
    fn mix(&mut self, out: &mut [Frame], live: &[&Feed]) -> bool {
        out.fill([0.; 2]);
        self.clear_outputs(out.len());
        let aimed = std::mem::take(&mut self.aimed);
        self.live = !live.is_empty() && (self.playing || self.finished());
        if !self.playing && !self.live {
            if self.over {
                // The clock stands still, also after live inputs have gone.
                self.stop_fades();
            }
            return false;
        }
        if !aimed {
            self.aim();
        }
        self.settle();
        let length = self.fade_length();
        let fading = |fades: &[automation::Fade]| fades.iter().any(|f| f.was.is_some());
        let mut ramping = self
            .monitor
            .as_ref()
            .is_some_and(|trims| trims.iter().flatten().any(automation::Trim::active));
        ramping |= fading(&self.fades) || self.graph.as_ref().is_some_and(|g| g.glides());
        let processed = self.processed();
        // Nothing may be copied that has to be noted.
        let bare = self.graph.as_ref().is_none_or(|g| g.exits.is_empty());
        let bare = bare && self.graph.as_ref().is_none_or(|g| g.listen.is_none());
        let plain = live.is_empty() && self.tap.is_none() && bare;
        let mut offset = 0;
        let boundary = self.repeat.as_ref().map_or(self.end, |r| r.end);
        while offset < out.len() && self.pos < boundary {
            // Each iteration consumes at least one frame.
            let count = (boundary - self.pos).min((out.len() - offset) as u64) as usize;
            let from = self.pos;
            if self.graph.is_some() {
                for (i, tile) in out[offset..offset + count]
                    .chunks_mut(routing::TILE)
                    .enumerate()
                {
                    let i = i * routing::TILE;
                    self.render_span(tile, i, live, offset + i);
                }
            } else {
                self.render_span(&mut out[offset..offset + count], 0, &[], 0);
            }
            offset += count;
            let mut advanced = count;
            if self.pos == boundary
                && let Some(range) = &self.repeat
            {
                self.pos = range.start;
                self.turns += 1;
                // A full stateless cycle with stable faders is periodic. Copy
                // within this block instead of rescheduling very short loops.
                if plain && !processed && !ramping && from == range.start && offset < out.len() {
                    let remaining = out.len() - offset;
                    let base = offset - count;
                    while offset < out.len() {
                        let n = (offset - base).min(out.len() - offset);
                        out.copy_within(base..base + n, offset);
                        offset += n;
                    }
                    self.pos += (remaining % count) as u64;
                    self.turns += (remaining / count) as u64;
                } else if plain
                    && !processed
                    && ramping
                    && from == range.start
                    && count <= routing::TILE / 2
                    && let Some(graph) = &mut self.graph
                {
                    // Keep tile starts on a cycle boundary. The last tile
                    // can end partway through the cycle. The fader clock
                    // advances independently of the repeating source clock.
                    let tile_len = (routing::TILE / count) * count;
                    let remaining = out.len() - offset;
                    for tile in out[offset..].chunks_mut(tile_len) {
                        graph.repeat_sources(count, tile.len());
                        graph.sum(
                            (tile, 0),
                            range.clone(),
                            advanced,
                            (&self.mixer, self.monitor.as_deref()),
                            automation::Moving {
                                curves: &self.curves,
                                fades: &self.fades,
                                places: None,
                                now: self.clock + advanced as u64,
                                length,
                            },
                            routing::Link::None,
                        );
                        advanced += tile.len();
                    }
                    self.pos += (remaining % count) as u64;
                    self.turns += (remaining / count) as u64;
                    offset = out.len();
                }
            }
            self.clock += advanced as u64;
            if ramping && let Some(trims) = &mut self.monitor {
                ramping = fading(&self.fades);
                for trim in trims.iter_mut().flatten() {
                    trim.advance(advanced);
                    ramping |= trim.active();
                }
                if let Some(graph) = &mut self.graph {
                    graph.advance(advanced);
                    ramping |= graph.glides();
                }
            }
        }
        if self.pos == self.end && self.repeat.is_none() {
            self.drain(out, offset, live);
        }
        true
    }
    /// Let latency and tails sound after the last source, then stop.
    fn drain(&mut self, out: &mut [Frame], mut from: usize, live: &[&Feed]) {
        // The owner of a player for keys tells when it is over.
        let total = match (&self.tap, self.fed) {
            (Some(_), _) => u64::MAX,
            // The last frames of the session may have opened up a reverb.
            (_, true) => self.rest.max(self.latency() as u64 + self.tail()),
            _ => self.rest,
        };
        for tile in out[from..].chunks_mut(routing::TILE) {
            let count = match live.is_empty() {
                true => total.saturating_sub(self.drained).min(tile.len() as u64),
                false => tile.len() as u64,
            };
            if count == 0 {
                break;
            }
            self.pos = self.end + self.drained;
            self.render_span(&mut tile[..count as usize], 0, live, from);
            self.pos = self.end;
            self.drained += count;
            from += count as usize;
            for trim in self.monitor.iter_mut().flatten().flatten() {
                trim.advance(count as usize);
            }
            if let Some(graph) = &mut self.graph {
                graph.advance(count as usize);
            }
            self.clock += count;
        }
        // A plug-in that was changed since may have more to say.
        self.over = self.drained >= total;
        if self.over {
            self.pause();
            if live.is_empty() {
                // It may be played again from here, which moves no clock.
                self.stop_fades();
            }
        }
    }
    /// `from` is the place of these frames in what the inputs send.
    fn render_span(
        &mut self,
        master: &mut [Frame],
        tile_offset: usize,
        live: &[&Feed],
        from: usize,
    ) {
        if let Some(graph) = &mut self.graph {
            self.fed |= graph.processed;
            graph.clear(master.len());
            // A player for a file never rolls.
            let plays = self.playing || !self.live;
            let cycle = self.repeat.as_ref().map(|r| (r.start, r.end));
            graph.stand(plays, self.records.now(), cycle, self.pos);
        }
        let out = &mut *master;
        let next = self.pos + out.len() as u64;
        let mut heard = self.pos..next;
        if let (Some(reader), Some(graph)) = (&mut self.reader, &mut self.graph) {
            let how = (&self.regions[..], &self.schedule);
            let from = (&mut self.room, &mut self.lost, self.head.is_some());
            let ends = (self.rate, self.reach);
            reader.fill(how, &mut graph.buffers, out.len(), ends, from);
            heard = 0..0;
        }
        for r in self
            .schedule
            .candidates(&self.regions, heard.start, heard.end)
        {
            let first = r.start.max(self.pos);
            let last = r.stop.min(next);
            if first >= last {
                continue;
            }
            let (out, mut trim, points): (&mut [Frame], _, &[GainPoint]) =
                if let Some(graph) = &mut self.graph {
                    if graph.direct_capture {
                        (
                            &mut graph.buffers[r.track],
                            automation::Trim::fixed(self.mixer.read(r.track)[0]),
                            &self.curves[r.track],
                        )
                    } else {
                        (
                            &mut graph.buffers[r.track],
                            automation::Trim::fixed([1.; 2]),
                            &[],
                        )
                    }
                } else {
                    let trim = self.monitor.as_ref().map_or_else(
                        || automation::Trim::fixed(self.mixer.read(r.track)[0]),
                        |trims| trims[r.track][0],
                    );
                    (&mut *out, trim, &self.curves[r.track])
                };
            let src = (r.offset + (first - r.start)) as usize;
            let dst = (first - self.pos) as usize;
            let n = (last - first) as usize;
            trim.advance(dst);
            let mut curve = automation::Curve::new(points, first);
            let (audio, right) = match &r.source {
                Source::Audio(audio, right) => (audio, right),
                Source::Synth(voice) => {
                    self.instrument
                        .mix(voice, src as u64, trim, curve, &mut out[dst..dst + n]);
                    continue;
                }
            };
            let mut line = automation::Curve::new(&r.line, src as u64);
            let held = audio.is_held() && right.as_ref().is_none_or(|r| r.is_held());
            let piece = if held { n } else { disk::PIECE };
            let [first, second] = &mut self.room;
            let live = self.head.is_some();
            for done in (0..n).step_by(piece) {
                let n = piece.min(n - done);
                let (src, dst) = (src + done, dst + done);
                let audio = audio.take(src..src + n, live, first, &mut self.lost);
                let right = right.as_ref().map_or(audio, |r| {
                    r.take(src..src + n, live, second, &mut self.lost)
                });
                let sides = audio.iter().zip(right);
                // Keep the common static path vectorizable. Curves, fades and
                // live fader transitions only incur per-sample work when active.
                if r.fades.is_none() && r.line.is_empty() && points.is_empty() && !trim.active() {
                    let gains = trim.at(0).map(|g| r.gain * g);
                    if let Some(ch) = r.channel {
                        for (o, (x, _)) in out[dst..dst + n].iter_mut().zip(sides) {
                            o[0] += x[ch] * gains[0];
                            o[1] += x[ch] * gains[1];
                        }
                        continue;
                    }
                    for (o, (l, r)) in out[dst..dst + n].iter_mut().zip(sides) {
                        o[0] += l[0] * gains[0];
                        o[1] += r[1] * gains[1];
                    }
                    continue;
                }
                let [from_left, from_right] = r.channel.map_or([0, 1], |ch| [ch; 2]);
                for (index, (o, (left, right))) in
                    out[dst..dst + n].iter_mut().zip(sides).enumerate()
                {
                    let level =
                        curve.sample() * r.fades.map_or(1., |f| f.level((src + index) as u64));
                    let level = level * line.sample();
                    let gains = trim.at(done + index + 1);
                    o[0] += left[from_left] * (r.gain * gains[0]) * level;
                    o[1] += right[from_right] * (r.gain * gains[1]) * level;
                }
            }
        }
        // One that goes on counts once.
        let gap = std::mem::take(&mut self.lost.gap) || self.lost.keys;
        self.gaps += u64::from(gap && !self.lost.lacked);
        self.lost.lacked = gap;
        let fade = u64::from(self.rate / 200).max(1);
        if let Some(until) = self.until
            && next + fade > until
        {
            let first = self.pos;
            let level = |n: usize| until.saturating_sub(first + n as u64).min(fade) as f32;
            let close = |all: &mut [Frame]| {
                for (n, x) in all.iter_mut().enumerate() {
                    *x = x.map(|x| x * (level(n) / fade as f32));
                }
            };
            match &mut self.graph {
                Some(graph) => {
                    let all = graph.buffers.iter_mut();
                    all.for_each(|b| close(&mut b[..master.len()]));
                }
                None => close(master),
            }
        }
        let entry = self.entry();
        let length = self.fade_length();
        let tile = master.len();
        if let Some(graph) = &mut self.graph
            && !graph.direct_capture
        {
            graph.sum(
                (master, from),
                self.pos..next,
                tile_offset,
                (&self.mixer, self.monitor.as_deref()),
                automation::Moving {
                    curves: &self.curves,
                    fades: &self.fades,
                    places: self.reader.as_ref().map(|r| r.frames(tile)),
                    now: self.clock + tile_offset as u64,
                    length,
                },
                match (&mut self.tap, live.is_empty()) {
                    (Some(tap), _) => routing::Link::Tap(tap, from),
                    (None, true) => routing::Link::None,
                    (None, false) => {
                        let since = entry.since + from as u64;
                        routing::Link::Take(live, from, routing::Entry { since, ..entry })
                    }
                },
            );
        }
        self.pos = next;
        if let Some(head) = &self.head {
            let hand = self.reader.as_ref().map(|r| r.at());
            head.at.store(hand.unwrap_or(next), Relaxed);
        }
    }
    fn blocks(self, consume: impl FnMut(u64, &[Frame]) -> Result<()>) -> Result<()> {
        let end = self.end;
        self.blocks_in(0..end, consume)
    }
    fn blocks_in(
        self,
        range: std::ops::Range<u64>,
        mut consume: impl FnMut(u64, &[Frame]) -> Result<()>,
    ) -> Result<()> {
        self.blocks_beside(range, |_| Ok(()), |at, frames, _| consume(at, frames))
    }
    /// The same, with the player for what it has in its outputs. What has to be
    /// played ahead of the range is passed by.
    fn blocks_beside(
        self,
        range: std::ops::Range<u64>,
        mut pass: impl FnMut(u64) -> Result<()>,
        mut consume: impl FnMut(u64, &[Frame], &Self) -> Result<()>,
    ) -> Result<()> {
        let mut print = printing::Print::new(self, &range)?;
        let mut buf = [[0.; 2]; 1024];
        while let Some((at, len, counts)) = print.next(&mut buf) {
            print.player.sound()?;
            match counts {
                true => consume(at, &buf[..len], &print.player)?,
                false => pass(at)?,
            }
        }
        print.over()
    }
    /// The whole session, including delay and reverb tails after its end. With plug-ins
    /// of others use `Session::bounce_file`.
    pub fn bounce(mut self, path: &Path) -> Result<()> {
        // Settle live controls first, since they decide how long tails last.
        self.silence();
        self.whole = true;
        let end = self.end + self.master_tail();
        self.write(path, 0..end)
    }
    /// Exactly the chosen frames.
    pub fn bounce_range(self, path: &Path, range: std::ops::Range<u64>) -> Result<()> {
        if range.start > range.end || range.end > self.end || (range.is_empty() && self.end != 0) {
            return Err("range must be inside the session".into());
        }
        self.write(path, range)
    }
    fn write(self, path: &Path, range: std::ops::Range<u64>) -> Result<()> {
        if range.end - range.start > (u32::MAX as u64 - 128) / 8 {
            return Err("mix exceeds RIFF capacity".into());
        }
        publish(path, |file| {
            let mut w = hound::WavWriter::new(
                BufWriter::new(file),
                hound::WavSpec {
                    channels: 2,
                    sample_rate: self.rate,
                    bits_per_sample: 32,
                    sample_format: hound::SampleFormat::Float,
                },
            )?;
            self.blocks_in(range, |_, frames| {
                for x in frames.iter().flatten() {
                    if !x.is_finite() {
                        return Err("mix overflow".into());
                    }
                    w.write_sample(*x)?
                }
                Ok(())
            })?;
            w.finalize()?;
            Ok(())
        })
    }
    pub fn waveform(self, path: &Path) -> Result<()> {
        let mut peaks = [[[0f32; 2]; 1200]; 2];
        let len = self.end.max(1);
        self.blocks(|start, block| {
            for (i, frame) in block.iter().enumerate() {
                let col = (u128::from(start + i as u64) * 1200 / u128::from(len)) as usize;
                for ch in 0..2 {
                    let p = &mut peaks[ch][col];
                    p[0] = p[0].min(frame[ch]);
                    p[1] = p[1].max(frame[ch]);
                }
            }
            Ok(())
        })?;
        publish(path, |file| {
            let mut w = BufWriter::new(file);
            writeln!(
                w,
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 320"><rect width="1200" height="320" fill="#101821"/>"##
            )?;
            for (ch, row) in peaks.iter().enumerate() {
                let y = 80. + 160. * ch as f32;
                writeln!(w, r##"<path stroke="#34505a" d="M0 {y}h1200"/>"##)?;
                for (x, [lo, hi]) in row.iter().enumerate() {
                    let color = if *lo < -1. || *hi > 1. {
                        "#ff8060"
                    } else {
                        "#53dfc4"
                    };
                    writeln!(
                        w,
                        r#"<path stroke="{color}" d="M{x} {:.2}V{:.2}"/>"#,
                        y - hi.min(1.) * 76.,
                        y - lo.max(-1.) * 76.
                    )?;
                }
            }
            writeln!(w, "</svg>")?;
            w.flush()?;
            Ok(())
        })
    }
}

fn portable_path(full: &Path, root: &Path) -> PathBuf {
    match full.strip_prefix(root) {
        Ok(relative) if cfg!(windows) => {
            PathBuf::from(relative.to_string_lossy().replace('\\', "/"))
        }
        Ok(relative) => relative.to_owned(),
        Err(_) => full.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_large_file_is_verified_without_being_held() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Long.wav");
        let mut wav = WavTake::new(File::create_new(&path)?, 2, 48_000)?;
        (0..9000).try_for_each(|n| wav.write_sample((n % 97) as f32 / 97.))?;
        wav.finalize()?;
        drop(wav);
        let hash = file_sha256(&path)?;
        let staged = decode_staging(&path, 48_000, Some(&hash), STAGED)?;
        let read = decode_staging(&path, 48_000, Some(&hash), 0)?;
        assert_eq!((read.0.len(), read.1), (4500, true));
        assert!(read == staged);
        // Longer than a block, and changed once it was verified.
        let long = dir.path().join("Blocks.wav");
        let mut wav = WavTake::new(File::create_new(&long)?, 1, 48_000)?;
        (0..700_000).try_for_each(|n| wav.write_sample((n % 89) as f32 / 89.))?;
        wav.finalize()?;
        drop(wav);
        let original = std::fs::read(&long)?;
        // It ends where the hashed bytes end, whatever is added to the file.
        let (_, mut verified) = assets::Verified::new(File::open(&long)?, &long, &|| false)?;
        std::fs::write(&long, [&original[..], &[0; 9]].concat())?;
        let end = std::io::Seek::seek(&mut verified, std::io::SeekFrom::End(0))?;
        assert_eq!(end, original.len() as u64);
        for at in [None, Some(1000), Some(2_000_000), Some(original.len() - 1)] {
            std::fs::write(&long, &original)?;
            let (hash, verified) = assets::Verified::new(File::open(&long)?, &long, &|| false)?;
            assert_eq!(hash, file_sha256(&long)?);
            if let Some(at) = at {
                let mut changed = original.clone();
                changed[at] ^= 1;
                std::fs::write(&long, changed)?;
            }
            let read = wav::stream(verified).and_then(|r| samples(r, 48_000, &|| false));
            assert_eq!(read.is_ok(), at.is_none(), "{at:?}");
            if let Ok((frames, _)) = read {
                assert!(frames == decode(&long, 48_000, Some(&hash))?.0);
            }
        }
        // Another sample is another file, held or not.
        let mut bytes = std::fs::read(&path)?;
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, bytes)?;
        for size in [0, STAGED] {
            let error = decode_staging(&path, 48_000, Some(&hash), size).unwrap_err();
            assert!(error.to_string().contains("SHA-256 mismatch"));
        }
        Ok(())
    }
}
