//! Live inputs through the strips of their tracks, beside any playback.
use super::{Frame, MediaPool, Mixer, Player, Result, Session, Track, plugins, routing::TILE};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Plug-ins, faders, sends and buses of some tracks. It has no timeline, so
/// nothing of it is disturbed when playback starts, stops or jumps.
pub struct Strips {
    player: Player,
    tracks: Vec<usize>,
    /// Frames rendered, for plug-ins that move by themselves.
    at: u64,
}
impl Session {
    /// The same session with nothing but what these tracks sound through, and
    /// the numbers of all that takes part. Every track keeps its number.
    pub fn stripped(&self, heard: &BTreeSet<usize>) -> (Self, BTreeSet<usize>) {
        let named = self.tracks.iter().enumerate();
        let named = named.filter(|(_, t)| t.routing.auxiliary);
        let buses = named.map(|(i, t)| (&t.name, i)).collect::<BTreeMap<_, _>>();
        let mut reached = heard.clone();
        let mut next = heard.iter().copied().collect::<Vec<_>>();
        while let Some(i) = next.pop() {
            let Some(routing) = self.tracks.get(i).map(|t| &t.routing) else {
                continue;
            };
            let names = routing.sends.iter().map(|s| &s.bus);
            let found = names.chain(&routing.output).filter_map(|n| buses.get(n));
            next.extend(found.copied().filter(|&bus| reached.insert(bus)));
        }
        let strip = |(i, track): (usize, &Track)| {
            let mut strip = Track {
                routing: track.routing.clone(),
                gain: track.gain,
                balance: track.balance,
                pan: track.pan,
                mute: track.mute,
                inserts: track.inserts.clone(),
                ..Track::auxiliary(track.name.clone())
            };
            if !reached.contains(&i) {
                strip.inserts.clear();
                (strip.routing.output, strip.routing.sends) = (None, vec![]);
            }
            // An input has no place on the timeline, so nothing can move there.
            for send in &mut strip.routing.sends {
                (send.gain_points, send.pan_points) = Default::default();
            }
            strip
        };
        let bare = Self {
            version: self.version,
            sample_rate: self.sample_rate,
            minimum_frames: None,
            locations: vec![],
            tracks: self.tracks.iter().enumerate().map(strip).collect(),
        };
        (bare, reached)
    }
    /// Prepares what `stripped` returned, for inputs on these tracks.
    pub fn strips(
        &self,
        path: &Path,
        pool: &mut MediaPool,
        heard: &BTreeSet<usize>,
    ) -> Result<Strips> {
        let mut player = self.metered(path, pool)?;
        player.enable_monitoring();
        let there = |i: &usize| *i < self.tracks.len();
        Ok(Strips {
            player,
            tracks: heard.iter().copied().filter(there).collect(),
            at: 0,
        })
    }
}
impl Strips {
    pub fn mixer(&self) -> Mixer {
        self.player.mixer()
    }
    /// Tracks of the session, heard or not.
    pub fn count(&self) -> usize {
        self.player.curves.len()
    }
    pub fn sample_rate(&self) -> u32 {
        self.player.rate
    }
    pub fn controls(&self) -> plugins::Controls {
        self.player.controls()
    }
    /// `input` fills in one track from this frame of the block on. Safe to call
    /// while the device plays.
    pub fn render(&mut self, out: &mut [Frame], mut input: impl FnMut(usize, usize, &mut [Frame])) {
        out.fill([0.; 2]);
        let player = &mut self.player;
        let (Some(graph), Some(trims)) = (&mut player.graph, &mut player.monitor) else {
            return;
        };
        for (i, trim) in trims.iter_mut().enumerate() {
            for (t, level) in trim.iter_mut().zip(player.mixer.read(i)) {
                t.retarget(level, (player.rate / 200).max(1));
            }
        }
        for (n, tile) in out.chunks_mut(TILE).enumerate() {
            let count = tile.len();
            graph.clear(count);
            for &i in &self.tracks {
                input(i, n * TILE, &mut graph.buffers[i][..count]);
            }
            let next = self.at + count as u64;
            graph.sum(
                tile,
                self.at..next,
                0,
                &player.mixer,
                Some(trims),
                &player.curves,
            );
            self.at = next;
            for trim in trims.iter_mut().flatten() {
                trim.advance(count);
            }
        }
    }
}
