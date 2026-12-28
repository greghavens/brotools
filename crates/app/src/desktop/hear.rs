//! Inputs heard and metered without a take. While stopped, armed tracks hear
//! theirs. Tracks in Input Only hear nothing else at any time.
use super::*;
use listen::{Ear, Listen};
use multitrack::{Gains, Inputs};
use overdub::MonitorIn;
use std::collections::BTreeSet;

/// Long enough for the last fade before a stream closes.
const REST: Duration = Duration::from_millis(150);

/// What an open input was opened for.
#[derive(Clone, PartialEq)]
struct Want {
    input: Option<String>,
    output: Prepared,
    rate: u32,
    list: Vec<Listen>,
}
/// The same with the tracks to hear, whether stopped, and the scans so far.
type Tried = (Want, BTreeSet<usize>, bool, u64);
#[derive(Default)]
pub(super) struct Ears {
    ear: Option<Ear>,
    want: Option<Want>,
    /// The output stream that the open input is heard through.
    carrier: Option<Arc<Control>>,
    /// Carries the inputs while there is no playback.
    idle: Option<Playback>,
    /// Since when nothing was heard.
    quiet: Option<Instant>,
    /// What could not be opened. It is tried again once anything changes.
    refused: Option<Tried>,
    /// Tracks already said to have an input the device lacks.
    told: BTreeSet<usize>,
    /// Tracks whose recordings are silent for their inputs.
    only: BTreeSet<usize>,
    peak: f32,
}
impl Ears {
    pub fn close(&mut self) {
        (self.ear, self.idle) = (None, None);
        (self.want, self.carrier, self.quiet) = (None, None, None);
        self.peak = 0.;
    }
}

/// Every track with an input, so that arming one opens nothing anew.
pub(super) fn all(doc: &Session) -> Vec<Listen> {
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
            gains: Gains::default(),
        })
    });
    list.collect()
}
pub(super) fn stereo(listen: &Listen) -> bool {
    matches!(listen.inputs, Inputs::Stereo(..))
}
/// Says that a track is not heard because the device lacks its input.
pub(super) fn missing(track: &brotools_engine::Track, io: &audio_io::Setup) -> String {
    let device = io.called(true);
    let pick = track.input.map_or(String::new(), |i| {
        let pick = audio_io::Pick {
            first: i.first,
            stereo: i.stereo,
        };
        pick.to_string()
    });
    format!(
        "Error · {} is not heard: {device} has no input {pick}",
        track.name
    )
}
impl Studio {
    /// Keeps recordings silent on tracks in Input Only, and their inputs open.
    pub(super) fn poll_ears(&mut self, ctx: &egui::Context) {
        if self.ears.only != *self.arm.only() {
            self.ears.only = self.arm.only().clone();
            self.mix();
        }
        // No test may open a device.
        if cfg!(test) {
            return;
        }
        self.listen_with(
            ctx,
            |player, want| {
                let (_, id, block, pick) = &want.output;
                output(player, id.as_deref(), *block, *pick)
            },
            |want, out| {
                let setup = audio_io::Setup {
                    input: want.input.clone(),
                    output: want.output.1.clone(),
                    block: want.output.2,
                    ..Default::default()
                };
                Ear::open(&setup, &want.list, want.rate, out)
            },
        );
    }
    fn listen_with(
        &mut self,
        ctx: &egui::Context,
        idle: impl FnOnce(Player, &Want) -> Result<Playback>,
        open: impl FnOnce(&Want, MonitorIn) -> Result<Ear>,
    ) {
        let taken = self.recording.is_some() || self.tape.live.is_some();
        let Some(doc) = self.doc.as_ref().filter(|_| !taken) else {
            return self.ears.close();
        };
        let list = all(doc);
        let stopped = self.stopped();
        let on =
            |l: &Listen| self.arm.only().contains(&l.track) || stopped && self.arm.has(l.track);
        let heard = list.iter().filter(|l| on(l)).copied().collect::<Vec<_>>();
        let tracks = heard.iter().map(|l| l.track).collect::<BTreeSet<_>>();
        // The loop is no concern of an input.
        let output = (
            None,
            self.io.output.clone(),
            self.io.block,
            self.io.output_pick,
        );
        let want = Want {
            input: self.io.input.clone(),
            output,
            rate: doc.sample_rate,
            list,
        };
        let same = |a: &Option<Arc<Control>>, b: &Arc<Control>| {
            a.as_ref().is_some_and(|a| Arc::ptr_eq(a, b))
        };
        let lost = [
            self.ears
                .ear
                .as_ref()
                .is_some_and(|e| e.failed.load(Relaxed)),
            self.ears
                .idle
                .as_ref()
                .is_some_and(|i| i.ctrl.failed.load(Relaxed)),
        ];
        let now = (want, tracks, stopped, self.io.scans);
        if lost != [false; 2] {
            let name = self.io.called(lost[0]);
            self.ears.close();
            self.ears.refused = Some(now);
            self.status = format!("Error · inputs are not heard: {name} stopped");
            return;
        }
        let (want, tracks, ..) = &now;
        match &self.playback {
            Some(p) => {
                if !same(&self.ears.carrier, &p.ctrl) {
                    self.ears.close();
                }
            }
            None if self.ears.idle.is_none() => self.ears.close(),
            None => {}
        }
        if self.ears.ear.is_some() && self.ears.want.as_ref() != Some(want) {
            // The input goes first, and playback stays.
            self.ears.close();
        }
        if heard.is_empty() {
            self.ears.refused = None;
        } else if self.ears.ear.is_none() && self.retiring.is_none() {
            if self.ears.refused.as_ref() == Some(&now) {
                return;
            }
            if let Err(e) = self.open_ear(want, idle, open) {
                self.ears.close();
                self.ears.refused = Some(now);
                self.status = format!("Error · inputs are not heard: {e}");
                return;
            }
            self.ears.want = Some(want.clone());
            self.ears.refused = None;
            self.ears.told.clear();
        }
        let (Some(ear), Some(want), Some(doc)) = (&self.ears.ear, &self.ears.want, &self.doc)
        else {
            return;
        };
        for (n, listen) in want.list.iter().enumerate() {
            let on = tracks.contains(&listen.track);
            let track = &doc.tracks[listen.track];
            ear.levels.set(
                n,
                match on {
                    true => {
                        live::heard(track, stereo(listen), self.solo.hides(listen.track, track))
                    }
                    false => Gains::default(),
                },
            );
            let levels = ear.levels.take(n);
            if on {
                self.meters.feed(listen.track, levels);
            }
        }
        let lacks = |l: &&Listen| !ear.reaches(l.inputs) && !self.ears.told.contains(&l.track);
        if let Some(l) = heard.iter().find(lacks) {
            self.ears.told.insert(l.track);
            self.status = missing(&doc.tracks[l.track], &self.io);
        }
        if let Some(idle) = &self.ears.idle {
            let fresh = f32::from_bits(idle.ctrl.peak.swap(0, Relaxed) as u32);
            self.ears.peak = (self.ears.peak * 0.9).max(fresh);
            self.peak = self.ears.peak;
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        if !tracks.is_empty() {
            self.ears.quiet = None;
        } else if self.ears.quiet.get_or_insert_with(Instant::now).elapsed() > REST {
            self.ears.close();
        }
    }
    fn open_ear(
        &mut self,
        want: &Want,
        idle: impl FnOnce(Player, &Want) -> Result<Playback>,
        open: impl FnOnce(&Want, MonitorIn) -> Result<Ear>,
    ) -> Result<()> {
        if self.playback.is_none() {
            let silence = Session {
                version: 1,
                locations: vec![],
                minimum_frames: None,
                sample_rate: want.rate,
                tracks: vec![],
            };
            let player = silence.audition(&self.path, &mut MediaPool::default())?;
            let playback = idle(player, want);
            let playback = playback.map_err(|e| format!("{}: {e}", self.io.called(false)))?;
            self.ears.idle = Some(playback);
        }
        let carrier = self.playback.as_mut().or(self.ears.idle.as_mut());
        let carrier = carrier.ok_or("no output")?;
        self.ears.carrier = Some(carrier.ctrl.clone());
        let out = carrier.plug.insert(want.rate)?;
        let ear = open(want, out).map_err(|e| format!("{}: {e}", self.io.called(true)))?;
        self.ears.ear = Some(ear);
        Ok(())
    }
}
#[cfg(test)]
#[path = "hear_tests.rs"]
mod tests;
