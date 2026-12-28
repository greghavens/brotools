//! The open devices, and which inputs are heard through them. While stopped,
//! armed tracks hear theirs. Tracks in Input Only hear nothing else at any
//! time. Playback and takes start and stop without closing anything, so that
//! nobody who plays loses the sound.
use super::*;
use listen::{Ear, Listen};
use multitrack::{Armed, Inputs, Multitrack};
use overdub::MonitorIn;
use record::Passes;
use std::collections::BTreeSet;

/// Long enough for the last fade before a stream closes.
const REST: Duration = Duration::from_millis(150);

/// What the output was opened for.
#[derive(Clone, PartialEq)]
pub(super) struct Route {
    pub device: Option<String>,
    pub block: Option<u32>,
    pub pick: Option<audio_io::Pick>,
    pub rate: u32,
}
/// What the input was opened for.
#[derive(Clone, PartialEq)]
pub(super) struct Want {
    pub device: Option<String>,
    pub output: Option<String>,
    pub block: Option<u32>,
    pub rate: u32,
    /// Every track that has an input, without gains.
    pub list: Vec<Listen>,
}
/// Both of them, the tracks to hear, whether stopped, and the scans so far.
type Tried = (Want, Route, BTreeSet<usize>, bool, u64);
#[cfg(test)]
type OpenOut = dyn Fn(&Route) -> Result<Out>;
#[cfg(test)]
type OpenEar = dyn Fn(&Want, &[Listen], MonitorIn) -> Result<Ear>;
/// Stands in for the devices in tests.
#[cfg(test)]
pub(super) struct Ports {
    pub output: Box<OpenOut>,
    pub input: Box<OpenEar>,
}
#[derive(Default)]
pub(super) struct Ears {
    ear: Option<(Want, Ear)>,
    /// Outlives the players on it while anything is heard.
    out: Option<(Route, Out)>,
    /// Since when nothing was heard.
    quiet: Option<Instant>,
    /// What could not be opened. It is tried again once anything changes.
    refused: Option<Tried>,
    /// Tracks already said to have an input the device lacks.
    told: BTreeSet<usize>,
    /// Tracks whose recordings are silent for their inputs.
    only: BTreeSet<usize>,
    #[cfg(test)]
    pub ports: Option<Ports>,
}
impl Ears {
    /// Closes the input alone. Playback goes on.
    pub fn close(&mut self) {
        (self.ear, self.quiet) = (None, None);
    }
    fn shut(&mut self) {
        self.close();
        self.out = None;
    }
    /// Whether the input and then the output has failed.
    fn lost(&self) -> [bool; 2] {
        let ear = self.ear.as_ref().is_some_and(|e| e.1.failed());
        [ear, self.out.as_ref().is_some_and(|o| o.1.failed())]
    }
    /// The next poll opens again what a take has lost, or says why not.
    pub fn renew(&mut self) {
        if self.lost() != [false; 2] {
            self.shut();
        }
    }
    /// Loudest sample since the last call, if an output is open.
    pub fn peak(&self) -> Option<f32> {
        self.out.as_ref().map(|o| o.1.take_peak())
    }
    #[cfg(not(test))]
    fn output(&self, route: &Route) -> Result<Out> {
        Out::open(route.device.as_deref(), route.rate, route.block, route.pick)
    }
    #[cfg(not(test))]
    fn input(&self, want: &Want, list: &[Listen], out: MonitorIn) -> Result<Ear> {
        let setup = audio_io::Setup {
            input: want.device.clone(),
            output: want.output.clone(),
            block: want.block,
            ..Default::default()
        };
        Ear::open(&setup, list, want.rate, out)
    }
    #[cfg(test)]
    pub fn unplug(&self) {
        self.ear.as_ref().unwrap().1.unplug();
    }
    // No test may open a device.
    #[cfg(test)]
    fn output(&self, route: &Route) -> Result<Out> {
        let ports = self.ports.as_ref().ok_or("no device in tests")?;
        (ports.output)(route)
    }
    #[cfg(test)]
    fn input(&self, want: &Want, list: &[Listen], out: MonitorIn) -> Result<Ear> {
        let ports = self.ports.as_ref().ok_or("no device in tests")?;
        (ports.input)(want, list, out)
    }
}

/// Every track with an input, so that arming one opens nothing anew.
fn all(doc: &Session) -> Vec<Listen> {
    let tracks = doc.tracks.iter().enumerate();
    let tracks = tracks.filter(|(_, t)| arm::records(t));
    let list = tracks.filter_map(|(track, t)| {
        let input = t.input?;
        let pick = audio_io::Pick {
            first: input.first,
            stereo: input.stereo,
        };
        let inputs = pick.into();
        Some(Listen {
            track,
            inputs,
            gains: Default::default(),
        })
    });
    list.collect()
}
fn stereo(listen: &Listen) -> bool {
    matches!(listen.inputs, Inputs::Stereo(..))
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
impl Studio {
    fn route(&self, rate: u32) -> Route {
        Route {
            device: self.io.output.clone(),
            block: self.io.block,
            pick: self.io.output_pick,
            rate,
        }
    }
    fn want(&self, doc: &Session) -> Want {
        Want {
            device: self.io.input.clone(),
            output: self.io.output.clone(),
            block: self.io.block,
            rate: doc.sample_rate,
            list: all(doc),
        }
    }
    /// The inputs of a list, with the way to the outputs for those in `on`.
    fn routed(&self, doc: &Session, list: &[Listen], on: &BTreeSet<usize>) -> Vec<Listen> {
        let route = |l: &Listen| {
            let track = &doc.tracks[l.track];
            let gains = match on.contains(&l.track) {
                true => live::heard(track, stereo(l), self.solo.hides(l.track, track)),
                false => Default::default(),
            };
            Listen { gains, ..*l }
        };
        list.iter().map(route).collect()
    }
    /// The output as now set up. One that is open already stays as it is.
    fn open_out(&mut self, rate: u32) -> Result<&mut Out> {
        let route = self.route(rate);
        let fits = |o: &(Route, Out)| o.0 == route && !o.1.failed();
        if !self.ears.out.as_ref().is_some_and(fits) {
            // A device may allow one output stream only.
            self.retiring = None;
            self.ears.shut();
            let out = self.ears.output(&route);
            let out = out.map_err(|e| format!("{}: {e}", self.io.called(false)))?;
            self.ears.out = Some((route, out));
        }
        Ok(&mut self.ears.out.as_mut().ok_or("no output")?.1)
    }
    /// Opens the input beside the open output. `list` is heard at once.
    fn open_ear(&mut self, want: &Want, list: &[Listen]) -> Result<()> {
        self.ears.close();
        self.ears.told.clear();
        let (route, out) = self.ears.out.as_mut().ok_or("no output")?;
        // The choice in the setup may have changed since this one opened.
        let name = self.io.label(route.device.as_deref(), false);
        let way = out.hear(want.rate).map_err(|e| format!("{name}: {e}"))?;
        let ear = self.ears.input(want, list, way);
        let ear = ear.map_err(|e| format!("{}: {e}", self.io.called(true)))?;
        self.ears.ear = Some((want.clone(), ear));
        Ok(())
    }
    /// Plays from the next block on. Inputs heard meanwhile go on.
    pub(super) fn start(&mut self, player: Player) -> Result<Playback> {
        self.open_out(player.sample_rate())?.play(player, None)
    }
    /// Records and plays from the next block on.
    pub(super) fn start_take(
        &mut self,
        armed: &[Armed],
        player: Player,
        start: u64,
        passes: Option<Passes>,
    ) -> Result<(Multitrack, Playback)> {
        self.open_out(player.sample_rate())?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let want = self.want(doc);
        let fits = |e: &(Want, Ear)| e.0 == want && !e.1.failed();
        if !self.ears.ear.as_ref().is_some_and(fits) {
            let mut on = self.arm.only().clone();
            on.extend(armed.iter().map(|a| a.track));
            let list = self.routed(doc, &want.list, &on);
            self.open_ear(&want, &list)?;
        }
        let (Some((_, ear)), Some((_, out))) = (&mut self.ears.ear, &mut self.ears.out) else {
            return Err("no input".into());
        };
        Multitrack::overdub(armed, ear, out, player, start, passes)
    }
    /// Keeps recordings silent on tracks in Input Only, and their inputs open.
    pub(super) fn poll_ears(&mut self, ctx: &egui::Context) {
        if self.ears.only != *self.arm.only() {
            self.ears.only = self.arm.only().clone();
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
        let plays = self.playback.is_some() || self.retiring.is_some();
        if self.ears.ear.is_none() && !plays {
            self.ears.out = None;
        }
    }
    fn listen(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc.as_ref().filter(|_| self.recording.is_none()) else {
            return self.ears.close();
        };
        let live = self.tape.live.as_ref();
        let (taking, stopped) = (live.is_some(), self.stopped());
        let on = |l: &&Listen| {
            let taken = live.is_some_and(|t| t.records(l.track));
            self.arm.only().contains(&l.track) || taken || stopped && self.arm.has(l.track)
        };
        let want = self.want(doc);
        let tracks = want.list.iter().filter(on).map(|l| l.track);
        let tracks = tracks.collect::<BTreeSet<_>>();
        // An armed track is about to be heard, if not now.
        let needed = |l: &Listen| tracks.contains(&l.track) || self.arm.has(l.track);
        let needed = taking || want.list.iter().any(needed);
        let route = self.route(want.rate);
        let routed = self.routed(doc, &want.list, &tracks);
        let now = (want, route, tracks, stopped, self.io.scans);
        // A running take ends by itself first.
        if !taking {
            let lost = self.ears.lost();
            if lost != [false; 2] {
                let name = self.io.called(lost[0]);
                self.ears.shut();
                if needed {
                    self.status = format!("Error · inputs are not heard: {name} stopped");
                    self.ears.refused = Some(now);
                }
                return;
            }
            let plays = self.playback.is_some();
            let moved = self.ears.out.as_ref().is_some_and(|o| o.0 != now.1);
            if moved && !plays {
                if self.retiring.is_some() {
                    return;
                }
                self.ears.shut();
            }
            if self.ears.ear.as_ref().is_some_and(|e| e.0 != now.0) {
                self.ears.close();
            }
            if !needed {
                self.ears.refused = None;
            } else if self.ears.ear.is_none() {
                if self.ears.refused.as_ref() == Some(&now) {
                    return;
                }
                let out = match plays {
                    true => Ok(()),
                    false => self.open_out(now.0.rate).map(|_| ()),
                };
                if let Err(e) = out.and_then(|()| self.open_ear(&now.0, &routed)) {
                    self.ears.close();
                    self.status = format!("Error · inputs are not heard: {e}");
                    self.ears.refused = Some(now);
                    return;
                }
                self.ears.refused = None;
            }
        }
        let tracks = now.2;
        let Some((_, ear)) = &self.ears.ear else {
            return;
        };
        let mut lacks = Vec::new();
        for (n, l) in routed.iter().enumerate() {
            ear.levels.set(n, l.gains);
            let levels = ear.levels.take(n);
            if tracks.contains(&l.track) {
                self.meters.feed(l.track, levels);
                if !ear.reaches(l.inputs) && self.ears.told.insert(l.track) {
                    lacks.push(l.track);
                }
            }
        }
        if let Some(doc) = self.doc.as_ref().filter(|_| !lacks.is_empty()) {
            self.status = missing(doc, &lacks, &self.io);
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        if needed {
            self.ears.quiet = None;
        } else if self.ears.quiet.get_or_insert_with(Instant::now).elapsed() > REST {
            self.ears.close();
        }
    }
}
#[cfg(test)]
#[path = "hear_tests.rs"]
mod tests;
