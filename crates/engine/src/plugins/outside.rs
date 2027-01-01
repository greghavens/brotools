//! Plug-ins that run elsewhere, as in a process of their own. The engine only
//! knows how late they are and hands them audio.
use super::{Act, Foreign, Frame, Now, PLAIN, Process, Spec};
use crate::{HardwarePath, MediaPool, Result, Session, Watch};
use std::{borrow::Cow, fmt, sync::Arc};

/// Audio-thread side. No allocation, locks, I/O or waiting.
pub trait Outside: Send {
    /// Replaces the audio with what was made of it, as late as `Host::latency`.
    fn run(&mut self, audio: &mut [Frame]);
    /// The same with the sound of its key input at the same samples, if that has a source.
    fn run_keyed(&mut self, audio: &mut [Frame], _key: Option<&[Frame]>) {
        self.run(audio);
    }
    /// The controls that `ride` counts. Called once, ahead of the audio.
    fn drive(&mut self, _ids: &[u32]) {}
    /// Has this one of them go to this place between its least and its most value, from the
    /// next sample on, and stay there until it is told another.
    fn ride(&mut self, _n: usize, _spot: f32) {}
    /// Something of the notes of its track happens at the next sample.
    fn cue(&mut self, _: Act) {}
    /// Every note ends there, and what its controllers have moved goes back.
    fn hush(&mut self) {}
    /// Where the samples of the next `run` lie in the session, one after the other in the
    /// same tempo. Nothing if they come from nowhere in it.
    fn tell(&mut self, _: Option<&Now>) {}
    /// Playback jumped, and nothing from before may be heard.
    fn reset(&mut self);
    /// Why what it returned cannot go into a file, if so. Only asked where nobody
    /// waits for the audio.
    fn failed(&self) -> Option<String> {
        None
    }
    /// Seconds for which it rings on, if it has told that since it began to play.
    fn tail(&self) -> Option<f64> {
        None
    }
    /// Whether it can run no faster than the audio is heard.
    fn keeps_pace(&self) -> bool {
        false
    }
    /// Lets audio pass as late as ever while this is on, at any pace.
    fn rest(&mut self, _: bool) {}
    /// Why not all that it gave so far was what it should have made, at the pace of a
    /// device. Also for the callback.
    fn fault(&self) -> Option<&str> {
        None
    }
    /// Whether what it makes can be heard by now. If not, whatever was heard before should
    /// go on for a moment.
    fn ready(&self) -> bool {
        true
    }
    /// Whether it rings on for longer by now than `Host::tail` said as it began.
    fn rings_longer(&self) -> bool {
        false
    }
}
/// Prepares them, on any thread but that of the audio.
pub trait Host: Send + Sync {
    fn accepts_notes(&self) -> bool {
        false
    }
    /// Frames of delay. It never changes, so another one takes another host.
    fn latency(&self) -> usize;
    fn start(&self, rate: u32) -> Box<dyn Outside>;
    /// Seconds of sound after the input stops. May be infinite.
    fn tail(&self) -> f64 {
        0.
    }
    /// It only stands for one that is not there yet.
    fn opens(&self) -> bool {
        false
    }
}
/// What a plug-in is prepared for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Use {
    /// Only its delay counts, and nothing plays.
    #[default]
    Look,
    /// It is heard, and does not hold up the audio.
    Play,
    /// It goes into a file. That waits for it, and fails with it.
    Print,
}
/// Where a plug-in is to play.
pub struct Place<'a> {
    pub track: &'a str,
    pub rate: u32,
    pub how: Use,
    /// Its key input has a source.
    pub keyed: bool,
    /// Whoever waits for the file can give up on it.
    pub watch: Option<&'a Arc<Watch>>,
}
/// Where the plug-ins come from that a session keeps in `Insert::foreign`.
pub trait Hosts: Send + Sync {
    /// The one that plays this on this track. Does not wait. One that is not there
    /// is `Absent`.
    fn host(&self, kept: &Foreign, place: &Place) -> Hosted;
    /// The same for equipment outside. There is none without an open interface.
    fn hardware(&self, path: &HardwarePath, place: &Place) -> Hosted {
        Absent::hosted(no_hardware(&path.name, place.track))
    }
    /// Interface generation, independent of the plug-in host.
    fn hardware_stamp(&self) -> u32 {
        0
    }
    /// Changes with the plug-ins that require a player to be made anew.
    fn stamp(&self) -> u64 {
        0
    }
}
/// Why equipment outside is in no file that is written faster than it plays.
fn no_hardware(path: &str, track: &str) -> String {
    format!(
        "the hardware insert {path} on {track} only plays in real time. Use Bounce Mix without Offline, or bypass it"
    )
}
/// Stands for a plug-in that cannot play. Audio passes, but into no file.
pub struct Absent(pub String);
impl Absent {
    pub fn hosted(why: String) -> Hosted {
        Hosted(Arc::new(Self(why)))
    }
    /// The same for one that will be there soon.
    pub fn opening(why: String) -> Hosted {
        Hosted(Arc::new(Opening(Self(why))))
    }
}
struct Opening(Absent);
impl Host for Opening {
    fn latency(&self) -> usize {
        0
    }
    fn start(&self, rate: u32) -> Box<dyn Outside> {
        self.0.start(rate)
    }
    fn opens(&self) -> bool {
        true
    }
}
impl Host for Absent {
    fn latency(&self) -> usize {
        0
    }
    fn start(&self, _: u32) -> Box<dyn Outside> {
        Box::new(Self(self.0.clone()))
    }
}
impl Outside for Absent {
    fn run(&mut self, _: &mut [Frame]) {}
    fn reset(&mut self) {}
    fn failed(&self) -> Option<String> {
        Some(self.0.clone())
    }
    fn fault(&self) -> Option<&str> {
        Some(&self.0)
    }
}
impl Session {
    /// The session with the plug-ins of others in place, which every way of playing
    /// it begins with.
    pub(crate) fn hosted(&self, pool: &MediaPool, how: Use) -> Cow<'_, Self> {
        // An inactive track has none that plays, and keeps it as it is.
        let open = |i: usize| {
            let mut all = self.tracks[i].inserts.iter();
            let theirs = |i: &super::Insert| i.foreign.is_some() || i.hardware.is_some();
            self.is_active(i) && all.any(|i| theirs(i) && i.outside.is_none())
        };
        let raw_keys = pool.raw_keys && self.is_compensated();
        let keyed = |t: &crate::Track| t.inserts.iter().any(|i| i.key.is_some());
        let changed = self
            .tracks
            .iter()
            .any(|t| keyed(t) && t.routing.raw_keys != raw_keys);
        if !changed && !(0..self.tracks.len()).any(open) {
            return Cow::Borrowed(self);
        }
        let mut doc = self.clone();
        if changed {
            for track in &mut doc.tracks {
                track.routing.raw_keys = raw_keys && keyed(track);
            }
        }
        for one in self.hardware_used() {
            let insert = &mut doc.tracks[one.track].inserts[one.slot];
            let track = &self.tracks[one.track];
            let place = Place {
                track: &track.name,
                rate: self.sample_rate,
                how,
                keyed: false,
                watch: pool.watch.as_ref(),
            };
            insert
                .outside
                .get_or_insert_with(|| match (one.path, &pool.hosts) {
                    (Err(why), _) => Absent::hosted(why),
                    (Ok(path), _) if how == Use::Print => {
                        Absent::hosted(no_hardware(&path.name, &track.name))
                    }
                    (Ok(path), Some(hosts)) => hosts.hardware(&path, &place),
                    (Ok(path), None) => Absent::hosted(no_hardware(&path.name, &track.name)),
                });
        }
        for (i, track) in doc.tracks.iter_mut().enumerate() {
            if !self.is_active(i) {
                continue;
            }
            // Of what is frozen only the delay matters.
            let frozen = track.frozen.as_ref().map_or(0, |f| f.inserts);
            for (n, insert) in track.inserts.iter_mut().enumerate() {
                if let (Some(kept), None) = (&insert.foreign, &insert.outside) {
                    let how = match how {
                        Use::Play if n < frozen => Use::Look,
                        how => how,
                    };
                    insert.outside = Some(match &pool.hosts {
                        Some(hosts) => hosts.host(
                            kept,
                            &Place {
                                track: &track.name,
                                rate: self.sample_rate,
                                how,
                                keyed: insert.key.is_some(),
                                watch: pool.watch.as_ref(),
                            },
                        ),
                        None => Absent::hosted(format!(
                            "{} on {} is not available here",
                            kept.name, track.name
                        )),
                    });
                }
            }
        }
        Cow::Owned(doc)
    }
    /// A player for files. It waits for every plug-in, and writing fails with it.
    pub fn printer(&self, path: &std::path::Path, pool: &mut MediaPool) -> Result<crate::Player> {
        self.hosted(pool, Use::Print).compile(path, pool)
    }
    /// The stereo master in a new file, all of it or exactly these frames.
    pub fn bounce_file(
        &self,
        path: &std::path::Path,
        pool: &mut MediaPool,
        out: &std::path::Path,
        range: Option<std::ops::Range<u64>>,
    ) -> Result<()> {
        let own = self.hosted(pool, Use::Print);
        let watch = pool.watch.clone();
        crate::render::whole(watch.as_deref(), || {
            let player = own.compile(path, pool)?;
            match range.clone() {
                Some(range) => player.bounce_range(out, range),
                None => player.bounce(out),
            }
        })
    }
}
/// What an insert is played by. It is not part of a session.
#[derive(Clone)]
pub struct Hosted(pub Arc<dyn Host>);
impl PartialEq for Hosted {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl fmt::Debug for Hosted {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Hosted({:p})", Arc::as_ptr(&self.0))
    }
}
/// Every way to write a session ends here.
pub(super) fn refuse<S: serde::Serializer>(
    _: &Option<Hosted>,
    _: S,
) -> std::result::Result<S::Ok, S::Error> {
    let why = "a session with a hosted plug-in cannot be saved yet";
    Err(serde::ser::Error::custom(why))
}

pub(super) static OUTSIDE: Spec = Spec {
    id: "outside",
    name: "Outside",
    keyed: true,
    ..PLAIN
};
pub(super) struct Far {
    pub own: Box<dyn Outside>,
    pub late: usize,
    pub tail: f64,
}
impl Process for Far {
    fn set(&mut self, _: &[f32]) {}
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32 {
        self.own.run_keyed(audio, key);
        0.
    }
    fn ride(&mut self, n: usize, spot: f32) {
        self.own.ride(n, spot);
    }
    fn tell(&mut self, now: Option<&Now>) {
        self.own.tell(now);
    }
    fn cue(&mut self, act: Act) {
        self.own.cue(act);
    }
    fn hush(&mut self) {
        self.own.hush();
    }
    fn reset(&mut self) {
        self.own.reset();
    }
    fn latency(&self) -> usize {
        self.late
    }
    fn tail(&self) -> f64 {
        self.own.tail().map_or(self.tail, |t| t.max(self.tail))
    }
    fn rest(&mut self, on: bool) {
        self.own.rest(on);
    }
    fn failed(&self) -> Option<String> {
        self.own.failed()
    }
    fn fault(&self) -> Option<&str> {
        self.own.fault()
    }
    fn keeps_pace(&self) -> bool {
        self.own.keeps_pace()
    }
    fn rings_longer(&self) -> bool {
        self.own.rings_longer()
    }
    fn ready(&self) -> bool {
        self.own.ready()
    }
}
