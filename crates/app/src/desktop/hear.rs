//! The open devices, and which inputs are heard through them. While stopped,
//! armed tracks hear theirs. Tracks in Input Only hear nothing else at any
//! time. Playback and takes start and stop without closing anything, so that
//! nobody who plays loses the sound.
use super::*;
use brotools_engine::plugins::Use;
use brotools_engine::plugins::{Insert, Live, Role, spec};
use listen::Ear;
use multitrack::{Armed, Inputs, Multitrack};
use record::Passes;
use stage::{Channels, Gates, KEYS};
use std::collections::BTreeSet;

/// Long enough for the last fade before a stream closes.
const REST: Duration = Duration::from_millis(150);
/// Between two tries to make the same strips while something changes.
const AGAIN: Duration = Duration::from_millis(500);

/// What the output was opened for.
#[derive(Clone, PartialEq)]
pub(super) struct Route {
    pub device: Option<String>,
    /// What it has to be called.
    pub name: Option<String>,
    pub block: Option<u32>,
    pub pick: Option<audio_io::Pick>,
    pub rate: u32,
    /// The channels of outputs beside the master.
    pub reach: BTreeSet<u16>,
}
impl Route {
    /// The same on the system's default, which has channels of its own.
    fn usual(&self) -> Self {
        Self {
            device: None,
            name: None,
            block: None,
            pick: None,
            rate: self.rate,
            reach: self.reach.clone(),
        }
    }
    /// Whether an output that was opened for this will do for the other. More
    /// channels than it needs do no harm.
    fn serves(&self, other: &Self) -> bool {
        let mut own = self.clone();
        own.reach.clone_from(&other.reach);
        own == *other && other.reach.is_subset(&self.reach)
    }
}
/// What the input was opened for.
#[derive(Clone, PartialEq)]
pub(super) struct Want {
    pub device: Option<String>,
    /// What it has to be called.
    pub name: Option<String>,
    pub output: Option<String>,
    pub block: Option<u32>,
    pub rate: u32,
}
/// A track and its input.
#[derive(Clone, PartialEq)]
struct Listen {
    track: usize,
    inputs: Inputs,
}
/// All that decides whether and how the devices open.
#[derive(Clone, PartialEq)]
struct Tried {
    want: Want,
    route: Route,
    list: Vec<Listen>,
    /// The tracks to hear.
    on: BTreeSet<usize>,
    stopped: bool,
    scans: u64,
}
#[cfg(test)]
type OpenOut = dyn Fn(&Route) -> Result<Out>;
#[cfg(test)]
type OpenEar = dyn Fn(&Want, &[Inputs], &mut Out) -> Result<Ear>;
/// Stands in for the devices in tests.
#[cfg(test)]
pub(super) struct Ports {
    pub output: Box<OpenOut>,
    pub input: Box<OpenEar>,
}
/// What was heard through a strip, whatever has become of it since.
struct Levels {
    saturation: f32,
    track: usize,
    strip: [[f32; 2]; 2],
    /// Each with the mark of its send.
    sends: Vec<(Option<u64>, [f32; 2])>,
    /// The strip as it was made.
    made: brotools_engine::Track,
}
impl Levels {
    /// Where its track is in this session.
    fn place(&self, doc: &Session) -> Option<usize> {
        let same = |i: &usize| doc.tracks.get(*i).is_some_and(|t| t.is(&self.made));
        let other = || doc.tracks.iter().position(|t| t.is(&self.made));
        Some(self.track).filter(same).or_else(other)
    }
    /// The slots of its sends there.
    fn slots(&self, now: &brotools_engine::Track) -> Vec<(usize, [f32; 2])> {
        let sends = &now.routing.sends;
        let slot = |(n, (id, level)): (usize, &(Option<u64>, [f32; 2]))| {
            let same = |s: &brotools_engine::Send| s.mark.id() == *id;
            let slot = match id {
                Some(_) => sends.iter().position(same)?,
                None => Some(n).filter(|n| sends.get(*n).is_some_and(same))?,
            };
            Some((slot, *level))
        };
        self.sends.iter().enumerate().filter_map(slot).collect()
    }
}
/// The strips that inputs are heard through.
struct Sound {
    /// Tracks that are heard, or armed and about to be.
    tracks: BTreeSet<usize>,
    /// Those and the buses they lead to.
    reached: BTreeSet<usize>,
    routes: Vec<Channels>,
    gates: Gates,
    /// The way from the open input that these belong to.
    way: u64,
    /// See `Out::set`.
    set: u64,
    /// The part of the session they stand for.
    made: Session,
    live: brotools_engine::Handle,
    /// The set before, and what went on from there.
    kept: (u64, BTreeSet<usize>),
    stale: bool,
    /// The plug-ins that they were made with, see `hosts::Hosts::stamp`.
    stamp: brotools_engine::SourceStamp,
    raw: (bool, bool),
    /// What is still right while they are stale and others have to wait.
    right: BTreeSet<usize>,
}
impl Sound {
    fn spoil(&mut self) {
        self.stale = true;
        self.right.clear();
    }
    /// Whether this track or bus is still heard as it should be.
    fn holds(&self, i: usize) -> bool {
        !self.stale || self.right.contains(&i)
    }
    /// This one is not heard as it should be, and no others can take its place
    /// for now if they are `stale` already.
    fn lose(&mut self, i: usize) {
        match self.stale {
            true => _ = self.right.remove(&i),
            false => self.spoil(),
        }
    }
    /// What sounds in the same way through others, so it can go on there.
    fn same(
        &self,
        (made, reached): (&Session, &BTreeSet<usize>),
        (way, routes): (u64, &[Channels]),
        stamp: brotools_engine::SourceStamp,
    ) -> BTreeSet<usize> {
        let mut same = self.made.same_strips(made);
        if self.stamp != stamp {
            // Another one may play there by now, or the first.
            let other = |i: &Insert| i.foreign.is_some() || i.hardware.is_some();
            let foreign = |t: &brotools_engine::Track| t.inserts.iter().any(other);
            same.retain(|&i| !foreign(&made.tracks[i]));
        }
        let of = |routes: &[Channels], i| routes.iter().find(|r| r.0 == i).map(|r| r.1);
        same.retain(|i| {
            let (old, new) = (of(&self.routes, *i), of(routes, *i));
            let there = self.reached.contains(i) && reached.contains(i);
            // The same channels of another device are not the same.
            let inputs = old.is_some_and(|r| r != KEYS);
            there && old == new && (!inputs || self.way == way)
        });
        same
    }
    /// Follows the levels of `doc`, which is `heard` with the masters and folders
    /// above each track. If these are the strips in use, `used`, and any that was right
    /// does not fit any more, it returns false.
    fn level(&mut self, doc: &Session, heard: &Session, solo: &solo::Solo, used: bool) -> bool {
        let mixer = self.live.mixer.clone();
        let mut fit = true;
        let mut ear = BTreeSet::new();
        for i in self.reached.clone() {
            let Some(made) = self.made.tracks.get(i) else {
                continue;
            };
            // Strips that are to be replaced may be heard until then, and what
            // is still right may lead to them. Tracks can have moved meanwhile.
            let all = heard.tracks.iter().enumerate();
            let mut own = all.filter(|(_, t)| t.is(made));
            let own = match heard.tracks.get(i).filter(|t| t.is(made)) {
                Some(t) => Some((i, t)),
                None => own.next(),
            };
            let Some((n, t)) = own else { continue };
            if n >= doc.tracks.len() {
                // An output has no fader.
                continue;
            }
            if solo.is_listened(n) {
                ear.insert(i);
            }
            // An input does not follow automation, nor what that did to its controls.
            let live = doc.live(n, t);
            let t = &live;
            let mut level = t.clone();
            level.mute |= solo.hides(n, t);
            let holds = used && self.holds(i);
            let mut both = t.routing.sends.iter().zip(&made.routing.sends);
            let sends = both.all(|(a, b)| a.bus == b.bus);
            if !mixer.fits(i, t) || !holds && !sends {
                // It follows the fader all the same. Sends ahead of that go on with a
                // mute, if they are the same and still leave there.
                let (new, old) = (&t.routing.sends, &made.routing.sends);
                let mut both = new.iter().zip(old);
                let ahead = both.all(|(a, b)| a.pre_fader == b.pre_fader);
                match level.mute && !(sends && ahead && new.len() == old.len()) {
                    true => mixer.mute(i),
                    false => mixer.fade(i, &level),
                }
                if holds {
                    self.lose(i);
                    fit = false;
                }
                continue;
            }
            mixer.set(i, &level);
            if !holds {
                continue;
            }
            let made = &mut self.made.tracks[i];
            (made.gain, made.balance, made.pan) = (level.gain, t.balance, t.pan);
            made.mute = t.mute;
            // None are made for what is frozen.
            for (made, send) in made.routing.sends.iter_mut().zip(&t.routing.sends) {
                *made = send.unmoved();
            }
        }
        mixer.listen(&doc.grouping.listen, solo.any(), |i| ear.contains(&i));
        fit
    }
    /// Lets out the tracks in `on` that still come by these routes.
    fn open(&self, routes: &[Channels], on: &BTreeSet<usize>) {
        for (gate, route) in self.gates.iter().zip(&self.routes) {
            let right = self.holds(route.0) && routes.contains(route) && on.contains(&route.0);
            gate.store(right, Relaxed);
        }
    }
}
/// Strips that could not be made. They are tried again once the tracks, routes
/// or anything in the session change, but a fader on the move does not have
/// them made on every frame.
struct Unmade {
    request: (u64, BTreeSet<usize>, Vec<Channels>),
    when: Instant,
    changed: bool,
}
#[derive(Default)]
pub(super) struct Ears {
    /// The system's default output plays, as the chosen one is not there.
    stands_in: bool,
    ear: Option<(Want, Ear)>,
    /// Outlives the players on it while anything is heard.
    out: Option<(Route, Out)>,
    sound: Option<Sound>,
    /// Strips before those, which the output may still wait for or fade.
    past: Vec<Sound>,
    /// What no strips could be made for.
    unmade: Option<Unmade>,
    /// Tracks heard now.
    on: BTreeSet<usize>,
    /// Since when nothing was heard.
    quiet: Option<Instant>,
    /// What could not be opened. It is tried again once anything changes.
    refused: Option<Tried>,
    /// Tracks already said to have an input the device lacks.
    told: BTreeSet<usize>,
    /// Tracks whose recordings are silent for their inputs.
    only: BTreeSet<usize>,
    /// Read and not shown yet.
    levels: Vec<Levels>,
    #[cfg(test)]
    pub ports: Option<Ports>,
}
impl Ears {
    /// Closes the input alone. Playback goes on.
    pub fn close(&mut self) {
        (self.ear, self.quiet) = (None, None);
        self.on.clear();
    }
    fn shut(&mut self) {
        self.note();
        self.close();
        (self.out, self.sound, self.unmade) = (None, None, None);
        self.past.clear();
    }
    /// Whether the input and then the output has failed.
    fn lost(&self) -> [bool; 2] {
        let ear = self.ear.as_ref().is_some_and(|e| e.1.failed());
        [ear, self.out.as_ref().is_some_and(|o| o.1.failed())]
    }
    pub fn has_lost_output(&self) -> bool {
        self.lost()[1]
    }
    /// The next poll opens again what a take has lost, or says why not.
    pub fn renew(&mut self) {
        match self.lost() {
            [_, true] => self.shut(),
            [true, _] => self.close(),
            _ => {}
        }
    }
    /// Lets out nothing but these tracks, whichever strips are in use.
    fn hush(&mut self, on: &BTreeSet<usize>) {
        self.note();
        // The output gives back what it is done with.
        self.past.retain(|p| Arc::strong_count(&p.gates) > 1);
        for sound in self.past.iter().chain(&self.sound) {
            for (route, gate) in sound.routes.iter().zip(sound.gates.iter()) {
                if !on.contains(&route.0) {
                    gate.store(false, Relaxed);
                }
            }
        }
    }
    #[cfg(test)]
    pub fn ready(&self, track: usize) -> bool {
        self.sound
            .as_ref()
            .is_some_and(|s| s.tracks.contains(&track))
    }
    /// Whether the input of the track comes through as the callback sees it.
    #[cfg(test)]
    pub fn open(&self, track: usize) -> bool {
        let sound = self.sound.as_ref().unwrap();
        let mut all = sound.routes.iter().zip(sound.gates.iter());
        all.any(|(route, gate)| route.0 == track && gate.load(Relaxed))
    }
    pub fn hears(&self, track: usize) -> bool {
        self.on.contains(&track)
    }
    /// Those of the plug-ins that this track or bus is heard through.
    pub fn controls(&self, track: usize) -> Option<&Vec<Option<Arc<Live>>>> {
        let sound = self.sound.as_ref().filter(|s| s.holds(track))?;
        sound.live.controls.get(track)
    }
    /// No input is heard, nor about to be.
    pub fn is_quiet(&self) -> bool {
        self.on.is_empty() && self.past.is_empty()
    }
    /// The session changed, so its strips may have.
    pub fn stale(&mut self) {
        self.unmade = None;
        if let Some(sound) = &mut self.sound {
            sound.spoil();
        }
    }
    /// A level or a plug-in changed.
    pub fn retry(&mut self) {
        if let Some(unmade) = &mut self.unmade {
            unmade.changed = true;
        }
    }
    /// Follows faders, pans, mutes and solos, in all strips that may be heard.
    pub fn level(&mut self, doc: &Session, solo: &solo::Solo) {
        // With the masters and folders above each track.
        let Ok(heard) = doc.heard() else { return };
        for past in &mut self.past {
            past.level(doc, &heard, solo, false);
        }
        if let Some(sound) = &mut self.sound
            && !sound.level(doc, &heard, solo, true)
        {
            self.unmade = None;
        }
    }
    /// Sets the controls of plug-ins as they are in the session. Effects on notes
    /// have none, so strips are made anew for them. What moves by itself is where
    /// it is at this frame.
    pub fn rewire(&mut self, doc: &Session, frame: u64) {
        let Some(sound) = &mut self.sound else { return };
        let mut all = sound.reached.clone();
        // Others may not even have the same plug-ins.
        all.retain(|i| sound.holds(*i));
        for i in all {
            if let (Some(t), Some(made)) = (doc.tracks.get(i), sound.made.tracks.get_mut(i)) {
                if made.midi.is_some() && !same_notes(t, made) {
                    sound.lose(i);
                    self.unmade = None;
                    continue;
                }
                let now = t.inserts.iter().map(|n| t.insert_at(n, frame).into_owned());
                made.inserts = now.collect();
                let live = sound.live.controls.get(i).into_iter().flatten();
                for (insert, live) in made.inserts.iter().zip(live) {
                    if let Some(live) = live {
                        live.update(insert);
                    }
                }
            }
        }
    }
    /// Has plug-ins that move by themselves go along with the cursor.
    /// `staged` has them where hands hold them.
    fn ride(&mut self, doc: &Session, staged: &Session, held: bool, frame: u64) {
        let moves = |i: &usize| {
            doc.tracks
                .get(*i)
                .is_some_and(|t| held || t.has_moving_plugins())
        };
        if self
            .sound
            .as_ref()
            .is_some_and(|s| s.reached.iter().any(moves))
        {
            self.rewire(staged, frame);
        }
    }
    /// Stays the same for as long as the strips do.
    #[cfg(test)]
    pub fn gates(&self) -> Option<Gates> {
        self.sound.as_ref().map(|s| s.gates.clone())
    }
    #[cfg(test)]
    pub fn changes(&self) -> u64 {
        self.out.as_ref().unwrap().1.changes()
    }
    /// The number of these curves for the player, if the output has room for them.
    pub fn turn(&mut self, play: &Playback, curves: brotools_engine::Curves) -> Option<u64> {
        let out = self.out.as_mut().map(|o| &mut o.1);
        out.filter(|o| o.turns() > 0)?.turn(play, curves).ok()
    }
    /// Whether `turn` would be taken this many times from now on.
    pub fn room_for(&self, turns: usize) -> bool {
        self.out.as_ref().is_some_and(|o| o.1.turns() >= turns)
    }
    /// See `Out::change`.
    pub fn change(&self) -> Option<stage::Change> {
        self.out.as_ref().map(|o| o.1.change())
    }
    /// Reads the levels of all strips. The callback itself has left out what was
    /// not heard. Call it before anything changes about the strips, so that each
    /// level belongs to what made it.
    fn note(&mut self) {
        let mut all = vec![];
        for sound in self.past.iter().chain(&self.sound) {
            let mixer = &sound.live.mixer;
            for &track in &sound.reached {
                let strip = mixer.take_peaks(track);
                let saturation = mixer.take_saturation(track);
                let sends = mixer.take_send_peaks(track).collect::<Vec<_>>();
                let mut every = strip.iter().chain(&sends).flatten();
                let own = sound.made.tracks.get(track);
                let Some(made) = own.filter(|_| saturation > 0. || every.any(|x| *x > 0.)) else {
                    continue;
                };
                let marks = made.routing.sends.iter().map(|s| s.mark.id());
                all.push(Levels {
                    saturation,
                    track,
                    strip,
                    sends: marks.zip(sends).collect(),
                    made: brotools_engine::Track {
                        clips: vec![],
                        ..made.clone()
                    },
                });
            }
        }
        self.levels.extend(all);
    }
    /// Loudest sample of each side since the last call, if an output is open.
    pub fn peak(&self) -> Option<[f32; 2]> {
        self.out.as_ref().map(|o| o.1.take_peak())
    }
    /// How many channels the open output has.
    pub fn channels(&self) -> Option<usize> {
        self.out.as_ref().map(|o| o.1.channels)
    }
    /// How much of its time the open output takes, in thousandths.
    pub fn load(&self) -> Option<u64> {
        self.out.as_ref().map(|o| o.1.take_load())
    }
    #[cfg(not(test))]
    fn output(&self, route: &Route) -> Result<Out> {
        Out::open(
            route.device.as_deref(),
            route.name.as_deref(),
            route.rate,
            route.block,
            route.pick,
            &route.reach,
        )
    }
    #[cfg(not(test))]
    fn input(&self, want: &Want, list: &[Inputs], out: &mut Out) -> Result<Ear> {
        let mut setup = audio_io::Setup::default();
        (setup.input, setup.output) = (want.device.clone(), want.output.clone());
        setup.expect[0].clone_from(&want.name);
        setup.block = want.block;
        Ear::open(&setup, list, want.rate, out)
    }
    #[cfg(test)]
    pub fn unplug(&self) {
        self.ear.as_ref().unwrap().1.unplug();
    }
    #[cfg(test)]
    pub fn unplug_output(&self) {
        self.out.as_ref().unwrap().1.unplug();
    }
    // No test may open a device.
    #[cfg(test)]
    fn output(&self, route: &Route) -> Result<Out> {
        let ports = self.ports.as_ref().ok_or("no device in tests")?;
        (ports.output)(route)
    }
    #[cfg(test)]
    fn input(&self, want: &Want, list: &[Inputs], out: &mut Out) -> Result<Ear> {
        let ports = self.ports.as_ref().ok_or("no device in tests")?;
        (ports.input)(want, list, out)
    }
}

fn on_notes(track: &brotools_engine::Track) -> impl Iterator<Item = &Insert> {
    let role = |i: &&Insert| spec(&i.plugin).is_some_and(|s| s.role == Role::Notes);
    track.inserts.iter().filter(role)
}
fn same_notes(a: &brotools_engine::Track, b: &brotools_engine::Track) -> bool {
    let mut pairs = on_notes(a).zip(on_notes(b));
    on_notes(a).count() == on_notes(b).count() && pairs.all(|(a, b)| a.is_alike(b))
}
/// Every track with an input, so that arming one opens nothing anew.
fn all(doc: &Session) -> Vec<Listen> {
    let tracks = doc.tracks.iter().enumerate();
    let tracks = tracks.filter(|(i, _)| arm::able(doc, *i));
    let list = tracks.filter_map(|(track, t)| {
        let input = t.input?;
        let pick = audio_io::Pick {
            first: input.first,
            stereo: input.stereo,
        };
        let inputs = pick.into();
        Some(Listen { track, inputs })
    });
    list.collect()
}
/// Says which tracks are not heard because the device lacks their inputs.
fn missing(doc: &Session, tracks: &[usize], io: &audio_io::Setup) -> String {
    let device = io.called(true);
    let one = |&i: &usize| {
        let track = &doc.tracks[i];
        let pick = track.input.map_or(String::new(), |i| {
            let pick = audio_io::Pick {
                first: i.first,
                stereo: i.stereo,
            };
            pick.to_string()
        });
        format!("{} is not heard: {device} has no input {pick}", track.name)
    };
    let told = tracks.iter().map(one).collect::<Vec<_>>();
    format!("Error · {}", told.join(" · "))
}
fn unmixed(e: &dyn std::error::Error) -> String {
    format!("Error · inputs are not heard as they are mixed: {e}")
}
/// The last channel of one that is wider than stereo.
fn last_of(o: &brotools_engine::HardwareOutput) -> Option<u16> {
    let wide = o.wide?.speakers().len() as u16;
    Some(o.first.saturating_add(wide - 1))
}
/// The channels that it plays on.
fn spot(o: &brotools_engine::HardwareOutput) -> audio_io::Pick {
    audio_io::Pick {
        first: o.first,
        stereo: o.stereo,
    }
}
/// What these tracks sound through, with the plug-ins as they are at the cursor.
/// The first note may come before anybody could tell them.
fn bare(
    doc: &Session,
    heard: &BTreeSet<usize>,
    frame: u64,
    aligned: &BTreeSet<usize>,
) -> (Session, BTreeSet<usize>) {
    let (mut made, reached) = doc.monitor_strips(heard, aligned);
    for (own, track) in made.tracks.iter_mut().zip(&doc.tracks) {
        for (own, insert) in own.inserts.iter_mut().zip(&track.inserts) {
            *own = track.insert_at(insert, frame).into_owned();
        }
    }
    (made, reached)
}

impl Studio {
    fn route(&self, rate: u32) -> Route {
        Route {
            device: self.io.output.clone(),
            name: self.io.expect[1].clone(),
            block: self.io.block,
            pick: self.io.output_pick,
            rate,
            reach: self
                .doc
                .iter()
                .flat_map(|d| &d.outputs)
                // The pair that it is folded down to, if the device has no more.
                .flat_map(|o| last_of(o).into_iter().chain([spot(o).last()]))
                .chain(self.sync.code_output(self.io.output.as_ref()))
                .chain(self.gear_paths().iter().map(|(_, p)| p.last()))
                .collect(),
        }
    }
    fn want(&self, rate: u32) -> Want {
        Want {
            device: self.io.input.clone(),
            name: self.io.expect[0].clone(),
            output: self.io.output.clone(),
            block: self.io.block,
            rate,
        }
    }
    /// Hears `on`, through strips made for all of `ready`. Those in use stay
    /// if they still fit. Otherwise they fade as the new ones start.
    fn tune(
        &mut self,
        list: &[Listen],
        ready: BTreeSet<usize>,
        on: &BTreeSet<usize>,
    ) -> Result<()> {
        self.ears.hush(on);
        let (Some(doc), Some((_, out))) = (&self.doc, &mut self.ears.out) else {
            return Ok(());
        };
        let ear = self.ears.ear.as_ref().map(|e| &e.1);
        let reaches = |l: &Listen| ear.is_some_and(|e| e.reaches(l.inputs));
        let there = |l: &&Listen| ready.contains(&l.track) && reaches(l);
        let route = |l: &Listen| {
            let sides = match l.inputs {
                Inputs::Mono(n) => [n; 2],
                Inputs::Stereo(left, right) => [left, right],
            };
            (l.track, sides.map(usize::from))
        };
        let keys = ready.iter().filter(|&&i| arm::playable(doc, i));
        let keys = keys.map(|&i| (i, KEYS));
        let routes = list.iter().filter(there).map(route).chain(keys);
        let routes = routes.collect::<Vec<_>>();
        let request = (ear.map_or(0, |e| e.way), ready, routes);
        // Once anything else was asked for, this is worth another try.
        self.ears.unmade.take_if(|u| u.request != request);
        if let Some(unmade) = &self.ears.unmade
            && unmade.request == request
            && !(unmade.changed && unmade.when.elapsed() > AGAIN)
        {
            if let Some(old) = &self.ears.sound {
                old.open(&request.2, on);
            }
            return Ok(());
        }
        let (way, ready, routes) = request;
        let mut made = None;
        let stamp = self.hosts.stamp();
        if let Some(old) = &mut self.ears.sound
            && (old.way, &old.tracks, &old.routes) == (way, &ready, &routes)
        {
            if old.stale {
                let new = bare(doc, &ready, self.cursor, &self.arm.aligned);
                // Tracks that changed places can look the same.
                let mut both = new.0.tracks.iter().zip(&old.made.tracks);
                old.stale = new.0 != old.made || !both.all(|(a, b)| a.is(b));
                old.stale |=
                    old.stamp != stamp || old.raw != (self.pool.raw_keys, self.pool.raw_inputs);
                made = Some(new);
            }
            if !old.stale {
                for (gate, (track, _)) in old.gates.iter().zip(&old.routes) {
                    gate.store(on.contains(track), Relaxed);
                }
                if made.is_some() {
                    self.ears.level(&self.riding.staged(doc), &self.solo);
                }
                return Ok(());
            }
        }
        let (made, reached) =
            made.unwrap_or_else(|| bare(doc, &ready, self.cursor, &self.arm.aligned));
        // The last ones are still fading. The next poll comes back to this, and
        // until then nobody has to let go of what stays the same.
        if !out.keeps_up()[1] {
            if let Some(old) = self.ears.sound.as_mut().filter(|s| s.stale) {
                old.right = old.same((&made, &reached), (way, &routes), stamp);
                old.open(&routes, on);
                self.ears.level(&self.riding.staged(doc), &self.solo);
                self.ears.rewire(&self.riding.staged(doc), self.cursor);
            }
            return Ok(());
        }
        self.pool.how = Use::Play;
        let strips = made.live_strips(&self.path, &mut self.pool, &ready, overdub::CHUNK);
        self.pool.how = Use::Look;
        let mut strips = match strips {
            Ok(strips) => strips,
            Err(e) => {
                self.ears.note();
                // Those in use go on for as much as they are still right for.
                if let Some(old) = &mut self.ears.sound {
                    old.right = old.same((&made, &reached), (way, &routes), stamp);
                    old.open(&routes, on);
                }
                self.ears.level(&self.riding.staged(doc), &self.solo);
                self.ears.rewire(&self.riding.staged(doc), self.cursor);
                self.ears.unmade = Some(Unmade {
                    request: (way, ready, routes),
                    when: Instant::now(),
                    changed: false,
                });
                return Err(e);
            }
        };
        self.ears.unmade = None;
        let gate = |r: &Channels| AtomicBool::new(on.contains(&r.0));
        let gates = routes.iter().map(gate).collect::<Gates>();
        let mut kept = Default::default();
        if let Some(old) = &self.ears.sound {
            let same = old.same((&made, &reached), (way, &routes), stamp);
            kept = (old.set, strips.keep(&same, &old.live, old.set));
        }
        let sound = Sound {
            tracks: ready,
            reached,
            routes: routes.clone(),
            gates: gates.clone(),
            way,
            stamp,
            raw: (self.pool.raw_keys, self.pool.raw_inputs),
            set: 0,
            made,
            live: strips.handle(),
            kept,
            stale: false,
            right: BTreeSet::new(),
        };
        // What is heard until then follows the same change, as a mute can come
        // with the plug-ins that these are made for.
        self.ears.level(&self.riding.staged(doc), &self.solo);
        // Solos are in place before the first block.
        let last = self.ears.sound.replace(sound);
        self.ears.level(&self.riding.staged(doc), &self.solo);
        self.ears.rewire(&self.riding.staged(doc), self.cursor);
        let (_, out) = self.ears.out.as_mut().ok_or("no output")?;
        let sent = out.tune(strips, routes, gates, way);
        let set = out.set;
        if sent.is_err() {
            self.ears.sound = last;
            return sent;
        }
        if let Some(sound) = &mut self.ears.sound {
            sound.set = set;
        }
        if let Some(last) = last {
            self.ears.past.push(last);
        }
        sent
    }
    pub(super) fn connect_master_meter(&mut self) {
        if let Some((route, out)) = &mut self.ears.out {
            self.master_meter.bind(&mut out.meter, route.rate);
        } else if !self.master_meter.open {
            self.master_meter.worker = None;
        }
    }

    /// The output as now set up. One that is open already stays as it is.
    ///
    /// Without the chosen device the system's default plays, and goes on to until
    /// `come_back`.
    pub(super) fn open_out(&mut self, rate: u32) -> Result<&mut Out> {
        let route = self.route(rate);
        let fits = |o: &(Route, Out)| o.0.serves(&route) && !o.1.failed();
        if !self.ears.out.as_ref().is_some_and(fits) {
            // A device may allow one output stream only.
            self.retiring = None;
            self.ears.shut();
            let mut out = match self.io.doubts(false) {
                Some(doubt) => Err(doubt.into()),
                None => {
                    let out = self.ears.output(&route);
                    self.io.learn(false, &out);
                    out
                }
            };
            let doubt = out.as_ref().err().and_then(|e| audio_io::Doubt::of(&**e));
            self.ears.stands_in =
                route.device.is_some() && doubt.is_some() || self.io.doubts(false).is_some();
            if self.ears.stands_in {
                out = self.ears.output(&route.usual());
            }
            let mut out = out.map_err(|e| format!("{}: {e}", self.io.called(false)))?;
            self.inputs.thru.connect(out.wire.take());
            self.ears.out = Some((route, out));
        }
        // The callback knows of it before it gets anything that plays.
        self.reserve_code()?;
        self.connect_master_meter();
        Ok(&mut self.ears.out.as_mut().ok_or("no output")?.1)
    }
    /// Something is about to play or record that has nothing to do with what played
    /// before, so the chosen output may take over again.
    pub(super) fn come_back(&mut self, takes: bool) {
        if self.ears.stands_in && self.io.doubts(false).is_none() {
            self.retiring = None;
            self.ears.shut();
        }
        // No take should notice a scan. One without its input does not begin.
        if self.io.misses(true) || self.io.misses(false) && !takes {
            self.io.look();
        }
    }
    /// Says why a chosen device is not used, for as long as it is so.
    pub(super) fn missing_devices(&self) -> Vec<String> {
        let (io, ears) = (&self.io, &self.ears);
        let plays = ears.out.as_ref().is_some_and(|o| o.0.device == io.output);
        let stands = plays && ears.stands_in;
        let silent = io.doubts(false);
        let silent = silent.filter(|d| stands || *d != audio_io::Doubt::Unsure);
        let deaf = io.doubts(true).filter(|d| *d != audio_io::Doubt::Unsure);
        let told = |input, why, what| format!("{}. {what}", io.told(input, why));
        let heard = silent.map(|why| told(false, why, "You hear the system's default output"));
        let kept = deaf.map(|why| told(true, why, "Nothing is recorded from another input"));
        let back = (stands && io.doubts(false).is_none()).then(|| {
            format!(
                "Playback goes to {} from the next start on",
                io.called(false)
            )
        });
        heard.into_iter().chain(back).chain(kept).collect()
    }
    /// Names the outputs of the session that the open device has no channels for. The
    /// status line says so beside all else for as long as it is so.
    pub(super) fn silent_outputs(&self) -> Option<String> {
        let (_, out) = self.ears.out.as_ref()?;
        let lost =
            |o: &&brotools_engine::HardwareOutput| usize::from(spot(o).last()) >= out.channels;
        let lost = self.doc.iter().flat_map(|d| &d.outputs).filter(lost);
        let lost = lost.map(|o| {
            let (name, at) = (&o.name, spot(o));
            let device = match self.ears.stands_in {
                true => self.io.label(None, false),
                false => self.io.called(false),
            };
            format!("{name} is not heard: {device} has no output {at}")
        });
        let lost = lost.chain(self.silent_code());
        let lost = lost.collect::<Vec<_>>().join(" · ");
        (!lost.is_empty()).then_some(lost)
    }
    /// Whether the open input can go on for these tracks. It need not open anew
    /// for tracks that came or moved, only for channels it could reach.
    /// What the input has to have: those of the tracks, and the one with timecode.
    fn inputs_of(&self, list: &[Listen]) -> Vec<Inputs> {
        let code = self.sync.code_input().map(Inputs::Mono);
        let own = list.iter().map(|l| l.inputs).chain(code);
        own.chain(self.gear_inputs()).collect()
    }
    fn hears_all(&self, want: &Want, list: &[Listen]) -> bool {
        let inputs = self.inputs_of(list);
        let ear = self.ears.ear.as_ref();
        ear.is_some_and(|(open, ear)| open == want && !ear.failed() && ear.covers(&inputs))
    }
    /// Opens the input beside the open output.
    fn open_ear(&mut self, want: &Want, list: &[Listen]) -> Result<()> {
        self.ears.close();
        self.ears.told.clear();
        let (route, mut out) = self.ears.out.take().ok_or("no output")?;
        out.sweep();
        let inputs = self.inputs_of(list);
        // The choice in the setup may have changed since the output opened.
        // Nothing but the chosen input is ever heard or recorded.
        let mut beside = want.clone();
        if self.ears.stands_in {
            beside.output = None;
        }
        let (ear, name) = match out.keeps_up()[0] {
            true => (
                match self.io.doubts(true) {
                    Some(doubt) => Err(doubt.into()),
                    None => self.ears.input(&beside, &inputs, &mut out),
                },
                self.io.called(true),
            ),
            false => (
                Err("the device has stopped answering".into()),
                self.io.label(route.device.as_deref(), false),
            ),
        };
        self.ears.out = Some((route, out));
        self.io.learn(true, &ear);
        let ear = ear.map_err(|e| format!("{name}: {e}"))?;
        self.ears.ear = Some((want.clone(), ear));
        Ok(())
    }
    /// Has the player send what it plays to the key inputs of tracks that may be
    /// heard live. Playback goes on without that.
    pub(super) fn add_keys(&mut self, played: &Session, player: &mut Player) {
        let Some(doc) = &self.doc else { return };
        // Any of them can be armed while it plays.
        let plays = (0..doc.tracks.len()).filter(|&i| arm::playable(doc, i));
        let live = all(doc).iter().map(|l| l.track).chain(plays).collect();
        let sources = doc.key_sources(&live);
        let (path, pool) = (&self.path, &mut self.pool);
        if let Err(e) = played.add_keys(player, path, pool, &sources, overdub::CHUNK) {
            self.status = format!("Error · inputs do not hear their key tracks: {e}");
        }
    }
    /// Opens the output for a player that was just made. One of a surround session is
    /// for so many channels, and the device can have come back with others.
    fn open_made(&mut self, rate: u32) -> Result<()> {
        let there = self.open_out(rate)?.channels;
        match self.surround.made.is_some_and(|made| made != there) {
            true => Err("the interface has other channels now. Try again".into()),
            false => Ok(()),
        }
    }
    /// Plays from the next block on. Inputs heard meanwhile go on.
    /// A count-off comes first.
    pub(super) fn start_after(
        &mut self,
        player: Player,
        last: Option<&mut Playback>,
        count: stage::Count,
    ) -> Result<Playback> {
        self.open_made(player.sample_rate())?;
        // Normal follow retires the old player before rendering its successor.
        // Priming or blending here would process a shared helper twice.
        let edit = self.rack.editing_chain && !self.rack.serial_chain;
        let out = self.open_out(player.sample_rate())?;
        match last {
            Some(last) if edit => out.following(player, last, true),
            Some(last) => out.follow(player, last),
            None => out.play_cued(player, None, None, count),
        }
    }
    /// Records and plays from the next block on. Of the armed tracks, those in
    /// `heard` are heard from that block on, the others once they are punched.
    pub(super) fn start_take(
        &mut self,
        armed: &[Armed],
        player: Player,
        start: u64,
        passes: Option<Passes>,
        heard: &BTreeSet<usize>,
        around: multitrack::Around,
    ) -> Result<(Multitrack, Playback)> {
        if self.hosts.plugs().is_some_and(|p| p.lays_any()) {
            return Err("a plug-in still gets its settings. Record again in a moment".into());
        }
        self.open_made(player.sample_rate())?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (want, list) = (self.want(doc.sample_rate), all(doc));
        let mut on = self.arm.only().clone();
        let taken = armed.iter().map(|a| a.track).collect::<BTreeSet<_>>();
        on.extend(heard);
        let mut ready = list.iter().map(|l| l.track).collect::<BTreeSet<_>>();
        ready.retain(|i| on.contains(i) || taken.contains(i) || self.arm.has(*i));
        ready.extend(self.thru_ready());
        on.extend(self.thru_tracks().iter().map(|k| k.0));
        on.extend(self.own_keys());
        if !self.hears_all(&want, &list) {
            self.open_ear(&want, &list)?;
        }
        // The recording is dry, and does not depend on this.
        if let Err(e) = self.tune(&list, ready, &on) {
            self.status = unmixed(&*e);
        }
        self.connect_master_meter();
        let (Some((_, ear)), Some((_, out))) = (&mut self.ears.ear, &mut self.ears.out) else {
            return Err("no input".into());
        };
        let begun = Multitrack::overdub(armed, ear, out, player, start, passes, around);
        #[cfg(test)]
        if let Some(meddle) = TAKEN.take() {
            meddle();
        }
        begun
    }
    /// Keeps recordings silent on tracks in Input Only, and their inputs open.
    pub(super) fn poll_ears(&mut self, ctx: &egui::Context) {
        if self.doc.as_mut().is_some_and(|d| self.arm.keep(d)) {
            self.recovery.changed();
        }
        if self.ears.only != *self.arm.only() {
            self.ears.only = self.arm.only().clone();
            if let Some(live) = &self.tape.live {
                live.cue(self.arm.only());
            }
            self.mix();
        }
        #[cfg(test)]
        if self.ears.ports.is_none() {
            return;
        }
        if let Some((_, out)) = &mut self.ears.out {
            out.sweep();
        }
        if let Some((_, ear)) = &mut self.ears.ear {
            ear.sweep();
        }
        self.listen(ctx);
        let gear = self.ears.out.as_ref().map(|o| o.1.gear.clone());
        let heard = self.ears.sound.as_ref();
        let heard = heard.map(|s| s.tracks.iter().copied().filter(|i| s.holds(*i)));
        let heard = heard.into_iter().flatten();
        let heard = heard.filter(|i| self.ears.on.contains(i));
        let heard = heard.collect::<BTreeSet<_>>();
        self.assign_gear(gear, |track| heard.contains(&track));
        self.tap_code(ctx);
        if let Some(doc) = &self.doc {
            let held = self.riding.holds_plugins();
            let staged = self.riding.staged(doc);
            self.ears.ride(doc, &staged, held, self.cursor);
        }
        let quiet = self.ears.quiet.is_none_or(|q| q.elapsed() > REST);
        let idle = self.ears.ear.is_none() && !self.sounds() && self.thru_ready().is_empty();
        if idle && quiet {
            self.ears.out = None;
        } else if idle && let Some(since) = self.ears.quiet.filter(|_| self.ears.out.is_some()) {
            // Nothing else may bring the window back to close it.
            let left = REST.saturating_sub(since.elapsed());
            ctx.request_repaint_after(left + Duration::from_millis(1));
        }
        self.turn_thru();
    }
    /// Has the timecode read from its input, and generated on its output.
    /// Keeps the channel for the generated timecode free of all else, on the device that it
    /// was chosen for and on no other.
    fn reserve_code(&mut self) -> Result<()> {
        let clock = self.doc.as_ref().map(|d| (d.timecode, d.sample_rate));
        let Some((route, out)) = &mut self.ears.out else {
            return Ok(());
        };
        let own = self.sync.code_output(route.device.as_ref());
        let own = own.filter(|n| !self.ears.stands_in && usize::from(*n) < out.channels);
        out.encode(own.zip(clock).map(|(n, (code, hz))| (n, code, hz)))
    }
    /// Why the timecode that is to be generated goes nowhere.
    fn silent_code(&self) -> Option<String> {
        let (device, n) = self.sync.coded_output()?;
        let (route, out) = self.ears.out.as_ref()?;
        let why = match () {
            () if self.ears.stands_in || route.device != *device => "its device is not in use",
            () if usize::from(n) >= out.channels => "the device is open without that channel",
            () => return None,
        };
        Some(format!(
            "LTC is not generated on output {}: {why}",
            u32::from(n) + 1
        ))
    }
    fn tap_code(&mut self, ctx: &egui::Context) {
        let clock = self.doc.as_ref().map(|d| (d.timecode, d.sample_rate));
        if let Err(e) = self.reserve_code() {
            self.status = format!("Error · LTC is not generated: {e}");
        }
        let ear = self.ears.ear.as_mut().map(|e| &mut e.1);
        self.sync.tap(ear, clock.map(|c| c.1), ctx);
    }
    /// Tests without simulated devices make no sound.
    pub(super) fn deaf(&self) -> bool {
        #[cfg(test)]
        {
            self.ears.ports.is_none()
        }
        #[cfg(not(test))]
        {
            false
        }
    }
    /// Whether the output that this plays on is still the one that is open.
    pub(super) fn carries(&self, play: &Playback) -> bool {
        let out = self.ears.out.as_ref();
        out.is_some_and(|o| o.1.carries(play)) && !play.failed()
    }
    /// Whether anything still needs the output: the transport, a player that
    /// fades out, a note that is tried or a preview.
    pub(super) fn sounds(&self) -> bool {
        let transport = self.playback.is_some() || self.retiring.is_some();
        transport
            || !self.editors.ringing.is_empty()
            || self.suites.previews()
            || self.scrub.is_some()
            || self.freezer.is_heard()
    }
    /// The tracks that are heard while keyboards play on them, each once, and
    /// which keyboards. That is so at any time, as nothing else plays those notes.
    pub(super) fn thru_tracks(&self) -> Vec<(usize, brotools_engine::midi_heard::Listen)> {
        self.keyed(self.follows())
    }
    /// The same with those that only equipment plays.
    pub(super) fn played_tracks(&self) -> Vec<(usize, brotools_engine::midi_heard::Listen)> {
        self.played_on(self.follows())
    }
    /// Those whose strips are there for keyboards. The selected one keeps its own while
    /// Step Input has the keyboard, so that it can have it back at once.
    fn thru_ready(&self) -> BTreeSet<usize> {
        let all = self.keyed(self.selected_keys()).into_iter();
        all.map(|k| k.0).chain(self.own_keys()).collect()
    }
    /// Those with an instrument whose own window is open, which can have keys to play.
    fn own_keys(&self) -> BTreeSet<usize> {
        let doc = (self.doc.as_ref()).filter(|_| !self.deaf() && self.recording.is_none());
        let plays = |i: &Insert| {
            let own = i.foreign.as_ref().filter(|f| f.instrument);
            own.is_some_and(|f| self.rack.owns.shows(f.instance))
        };
        let all = doc.into_iter().flat_map(|d| {
            let all = d.tracks.iter().enumerate();
            let all = all.filter(move |(_, t)| t.inserts.iter().any(plays));
            all.map(|t| t.0).filter(|i| arm::playable(d, *i))
        });
        all.collect()
    }
    fn keyed(&self, selected: Option<usize>) -> Vec<(usize, brotools_engine::midi_heard::Listen)> {
        let mut all = self.played_on(selected);
        let alone = |i: usize| {
            self.doc
                .as_ref()
                .is_some_and(|d| d.tracks[i].speaks_alone())
        };
        all.retain(|k| !alone(k.0));
        all
    }
    fn played_on(
        &self,
        selected: Option<usize>,
    ) -> Vec<(usize, brotools_engine::midi_heard::Listen)> {
        let doc = self
            .doc
            .as_ref()
            .filter(|_| !self.inputs.thru_off && !self.deaf() && self.recording.is_none());
        let Some(doc) = doc else { return vec![] };
        let mut all = self.arm.played();
        all.extend(selected);
        all.into_iter()
            .filter(|&i| arm::playable(doc, i))
            .map(|i| (i, doc.tracks[i].props.listen.clone()))
            .collect()
    }
    /// Lets keyboards play on what is ready for them, and on nothing else.
    pub(super) fn monitor_settings(&self, i: usize) -> Option<crate::thru::Monitor> {
        let t = self.doc.as_ref()?.tracks.get(i)?;
        Some(if self.arm.keys().contains(&i) {
            let p = &t.props.midi_properties;
            let mut monitor = crate::thru::Monitor::from(p.clone());
            if matches!(p.pitch, brotools_engine::MidiPitch::InKey(_)) {
                let tick = self.score.tick_at_frame(self.cursor).unwrap_or(0);
                monitor.tonic = self.score.tonic_at(tick);
            }
            monitor
        } else {
            Default::default()
        })
    }
    fn turn_thru(&self) -> (Instant, Vec<brotools_engine::midi_heard::Listen>) {
        let out = self.ears.out.is_some();
        let sound = self.ears.sound.as_ref().filter(|_| out);
        let mut tracks = self.thru_tracks();
        let right = |s: &Sound, i| s.tracks.contains(&i) && s.holds(i);
        tracks.retain(|t| sound.is_some_and(|s| right(s, t.0)));
        let strips = sound.map(|s| crate::thru::Through {
            set: s.set,
            live: s.live.clone(),
            kept: s.kept.clone(),
        });
        let tracks = tracks
            .into_iter()
            .filter_map(|(i, listen)| Some((i, listen, self.monitor_settings(i)?)))
            .collect();
        self.inputs.thru.turn(strips, tracks, self.cursor)
    }
    /// Keyboards play on nothing until the next poll, and what they held ends.
    /// A recording to a file of its own does not poll until it is over.
    pub(super) fn end_thru(&self) {
        self.inputs.thru.turn(None, vec![], self.cursor);
    }
    /// Keyboards go where they belong at once, not only with the next poll. Returns which
    /// have gone from a track that heard them, and when.
    pub(super) fn turn_keys(&mut self) -> (Instant, Vec<brotools_engine::midi_heard::Listen>) {
        self.open_inputs();
        self.turn_thru()
    }
    /// The tracks whose inputs are to be heard.
    fn heard_now(&self, list: &[Listen]) -> BTreeSet<usize> {
        let (live, stopped) = (self.tape.live.as_ref(), self.stopped());
        let hears = |i: &usize| {
            let taken = live.is_some_and(|t| t.takes_over(*i));
            let cued = live.is_some_and(|t| t.cued(*i));
            let armed = stopped && !self.preferences.mutes && self.arm.has(*i);
            self.arm.only().contains(i) || taken || cued || armed
        };
        let keys = self.thru_tracks().into_iter().map(|k| k.0);
        let inputs = list.iter().map(|l| l.track).filter(hears);
        inputs.chain(keys).chain(self.own_keys()).collect()
    }
    /// Opens and closes the inputs of the strips in use at once. Whatever else
    /// has changed waits for the next poll.
    pub(super) fn open_inputs(&mut self) {
        let Some(doc) = &self.doc else { return };
        let on = self.heard_now(&all(doc));
        self.ears.hush(&on);
        if let Some(sound) = &self.ears.sound {
            for (gate, (track, _)) in sound.gates.iter().zip(&sound.routes) {
                // Strips about to be replaced let no more in.
                let may = !sound.stale || gate.load(Relaxed);
                gate.store(may && on.contains(track), Relaxed);
            }
        }
        self.ears.on = on;
    }
    /// The meters take in what was noted since the last time.
    fn show_levels(&mut self) {
        let levels = std::mem::take(&mut self.ears.levels);
        let Some(doc) = &self.doc else { return };
        for level in levels {
            if let Some(i) = level.place(doc) {
                self.meters.feed(i, level.strip);
                if let Some(meter) = self.meters.strips.get_mut(i) {
                    meter.saturation = meter.saturation.max(level.saturation);
                }
                self.meters.feed_sends(i, level.slots(&doc.tracks[i]));
            }
        }
    }
    fn listen(&mut self, ctx: &egui::Context) {
        self.ears.note();
        self.show_levels();
        let Some(doc) = self.doc.as_ref().filter(|_| self.recording.is_none()) else {
            return self.ears.close();
        };
        let live = self.tape.live.as_ref();
        let (taking, stopped) = (live.is_some(), self.stopped());
        let list = all(doc);
        let on = self.heard_now(&list);
        // An armed track is about to be heard, if not now.
        let soon = match self.tape.mode {
            live::Mode::Track => self.arm.punchable(),
            _ => BTreeSet::new(),
        };
        let ready = list.iter().map(|l| l.track);
        let held = |i| live.is_some_and(|t| t.holds(i));
        let ready = ready.filter(|&i| {
            // What a take records can be punched in at any time.
            on.contains(&i) || self.arm.has(i) || soon.contains(&i) || held(i)
        });
        let mut ready = ready.collect::<BTreeSet<_>>();
        let needed = taking || !ready.is_empty() || self.sync.code_input().is_some();
        let needed = needed || !self.gear_paths().is_empty();
        let keys = self.thru_ready();
        let plays = !keys.is_empty();
        ready.extend(keys);
        let now = Tried {
            want: self.want(doc.sample_rate),
            route: self.route(doc.sample_rate),
            list,
            on,
            stopped,
            scans: self.io.scans,
        };
        // A running take ends by itself first.
        if !taking && !self.reopen(&now, needed, plays) {
            return;
        }
        let Tried { list, on, .. } = now;
        let needed = needed || plays;
        if needed && let Err(e) = self.tune(&list, ready, &on) {
            self.status = unmixed(&*e);
        }
        let Some(doc) = &self.doc else { return };
        let ear = self.ears.ear.as_ref().map(|e| &e.1);
        let reaches = |l: &Listen| ear.is_none_or(|e| e.reaches(l.inputs));
        let lost = |l: &&Listen| on.contains(&l.track) && !reaches(l);
        let lacks = list.iter().filter(lost).map(|l| l.track);
        let lacks = lacks.filter(|i| self.ears.told.insert(*i));
        let lacks = lacks.collect::<Vec<_>>();
        if !lacks.is_empty() {
            self.status = missing(doc, &lacks, &self.io);
        }
        self.ears.on = on;
        ctx.request_repaint_after(Duration::from_millis(16));
        if needed {
            self.ears.quiet = None;
        } else {
            let quiet = *self.ears.quiet.get_or_insert_with(Instant::now);
            // Nothing is armed, so these only fade the last strips out.
            let none = BTreeSet::new();
            if let Err(e) = self.tune(&list, none.clone(), &none) {
                self.status = unmixed(&*e);
            }
            if quiet.elapsed() > REST {
                self.ears.close();
            }
        }
    }
    /// Closes what has failed or is not wanted now, and opens what is needed.
    /// Inputs may be `needed`, or only the output, if a keyboard `plays`.
    /// Returns whether something is open that can be heard.
    fn reopen(&mut self, now: &Tried, needed: bool, keyed: bool) -> bool {
        let lost = self.ears.lost();
        if lost != [false; 2] {
            // Whichever failed, not what is chosen by now.
            let (name, chosen) = match (lost[1], &self.ears.out, &self.ears.ear) {
                (true, Some((route, _)), _) => {
                    let name = self.io.label(route.device.as_deref(), false);
                    (name, route.serves(&now.route))
                }
                (_, _, Some((want, _))) => {
                    let name = self.io.label(want.device.as_deref(), true);
                    (name, *want == now.want)
                }
                _ => return false,
            };
            self.ears.renew();
            if needed || keyed {
                self.status = format!("Error · inputs are not heard: {name} stopped");
                self.ears.refused = chosen.then(|| now.clone());
            }
            return false;
        }
        let plays = self.playback.is_some();
        let moved = self
            .ears
            .out
            .as_ref()
            .is_some_and(|o| !o.0.serves(&now.route));
        if moved && !plays {
            if self.retiring.is_some() {
                return false;
            }
            self.ears.shut();
        }
        if self.ears.ear.is_some() && !self.hears_all(&now.want, &now.list) {
            self.ears.close();
        }
        let closed = self.ears.out.is_none();
        if !needed && (!keyed || !closed) {
            // An input that is wanted again is worth another try. An output
            // that keyboards still ask for is not.
            self.ears.refused = None;
        } else if needed && self.ears.ear.is_none() || closed {
            // Playback ends by itself if it has lost its output.
            let gone = plays && closed;
            if gone || self.ears.refused.as_ref() == Some(now) {
                // Keyboards need no input.
                return keyed && !closed;
            }
            let out = match plays {
                true => Ok(()),
                false => self.open_out(now.want.rate).map(|_| ()),
            };
            let ear = |s: &mut Self| match needed {
                true => s.open_ear(&now.want, &now.list),
                false => Ok(()),
            };
            if let Err(e) = out.and_then(|()| ear(self)) {
                self.ears.close();
                self.status = format!("Error · inputs are not heard: {e}");
                self.ears.refused = Some(now.clone());
                if self.io.misses(true) || self.io.misses(false) {
                    // What it finds is worth another try.
                    self.io.look();
                }
                return keyed && self.ears.out.is_some();
            }
            self.ears.refused = None;
        }
        // Strips that keyboards were heard through still have to fade.
        let keys = |s: &Sound| s.routes.iter().any(|r| r.1 == KEYS);
        let fades = self.ears.sound.as_ref().is_some_and(keys);
        self.ears.ear.is_some() || self.ears.out.is_some() && (keyed || fades)
    }
}
#[cfg(test)]
#[path = "hear_tests.rs"]
pub(super) mod tests;
