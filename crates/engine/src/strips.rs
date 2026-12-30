//! Live inputs through the strips of their tracks, beside any playback.
use super::{
    Feed, Frame, MediaPool, Mixer, Player, Result, Session, Track,
    automation::{Levels, Trim},
    midi, plugins,
    routing::{Link, TILE},
    thru,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Acquire},
    },
};

/// Counts for each track of the session how often it had to let go of all that
/// is played on it. What was played before the last time is over, wherever it
/// still waits.
pub type Cuts = Arc<[AtomicU64]>;

/// Plug-ins, faders, sends and buses of some tracks. It has no timeline, so
/// nothing of it is disturbed when playback starts, stops or jumps.
pub struct Strips {
    player: Player,
    tracks: Vec<usize>,
    /// What was sent to the buses in the last block.
    pub feed: Feed,
    /// Frames rendered, for plug-ins that move by themselves.
    at: u64,
    /// What is played on tracks of notes.
    hands: Vec<thru::Hand>,
    cuts: Cuts,
    instrument: midi::Instrument,
    scales: Vec<(u64, u16)>,
    /// Where the timeline is, for effects that follow its keys.
    pub now: u64,
}
impl Session {
    /// The same session with nothing but what these tracks sound through, and
    /// the numbers of all that takes part. Every track keeps its number.
    pub fn stripped(&self, heard: &BTreeSet<usize>) -> (Self, BTreeSet<usize>) {
        // With the masters and folders above each track, as far as they are sound.
        let all = self.heard().unwrap_or(Cow::Borrowed(self));
        let named = all.tracks.iter().enumerate();
        let named = named.filter(|(_, t)| t.routing.auxiliary);
        let buses = named.map(|(i, t)| (&t.name, i)).collect::<BTreeMap<_, _>>();
        let mut reached = heard.clone();
        let mut next = heard.iter().copied().collect::<Vec<_>>();
        while let Some(i) = next.pop() {
            // Nothing gets into what is frozen, so nothing goes on from there.
            let open = all.tracks.get(i).filter(|t| t.frozen.is_none());
            let Some(routing) = open.map(|t| &t.routing) else {
                continue;
            };
            let names = routing.sends.iter().map(|s| &s.bus);
            let found = names.chain(&routing.output).filter_map(|n| buses.get(n));
            next.extend(found.copied().filter(|&bus| reached.insert(bus)));
        }
        // Only notes that follow a scale need to know the keys of the song.
        let tuned = |i: &usize| {
            let track = self.tracks.get(*i).filter(|t| t.midi.is_some());
            track.is_some_and(|t| t.inserts.iter().any(|i| i.plugin == "pitchcontrol"))
        };
        let keys = heard.iter().any(tuned);
        let strip = |(i, track): (usize, &Track)| {
            let midi = track.midi.as_ref();
            let midi = midi.filter(|_| keys || heard.contains(&i));
            let mut strip = Track {
                routing: track.routing.clone(),
                // Without the automation that heard() may have put into it.
                gain: if i < self.tracks.len() {
                    self.fader(i)
                } else {
                    1.
                },
                balance: track.balance,
                pan: track.pan,
                mute: track.mute,
                inserts: track.inserts.clone(),
                midi: midi.map(|m| m.bare(&track.name, keys)),
                ..Track::auxiliary(track.name.clone())
            };
            strip.routing.frozen = track.frozen.is_some();
            if !reached.contains(&i) || strip.routing.frozen {
                strip.inserts.clear();
                (strip.routing.output, strip.routing.sends) = (None, vec![]);
            }
            for send in &mut strip.routing.sends {
                *send = send.unmoved();
            }
            strip
        };
        let bare = Self {
            version: self.version,
            sample_rate: self.sample_rate,
            minimum_frames: None,
            locations: vec![],
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: self.song.clone().filter(|_| keys),
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: self.outputs.clone(),
            tracks: all.tracks.iter().enumerate().map(strip).collect(),
        };
        (bare, reached)
    }
    /// Prepares what `stripped` returned, for inputs on these tracks and blocks
    /// of `most` frames.
    pub fn live_strips(
        &self,
        path: &Path,
        pool: &mut MediaPool,
        heard: &BTreeSet<usize>,
        most: usize,
    ) -> Result<Strips> {
        let mut player = self.metered(path, pool)?;
        player.enable_monitoring();
        let there = |i: &usize| *i < self.tracks.len();
        let buses = self.tracks.iter().enumerate();
        let buses = buses.filter(|(_, t)| t.routing.auxiliary).map(|(i, _)| i);
        let fed = heard.iter().copied().chain(buses.filter(|i| {
            // Only what the heard tracks lead to can receive anything.
            let name = &self.tracks[*i].name;
            let leads = |t: &Track| {
                let mut sends = t.routing.sends.iter();
                t.routing.output.as_ref() == Some(name) || sends.any(|s| s.bus == *name)
            };
            heard.iter().filter_map(|h| self.tracks.get(*h)).any(leads)
        }));
        let mut instrument = midi::Instrument::default();
        let own = |i: &usize| Some((*i, self.tracks.get(*i)?));
        let own = heard.iter().filter_map(own);
        let own = own.filter(|(_, t)| t.midi.is_some());
        let hands = own.map(|(i, t)| thru::Hand::new(i, t, self.sample_rate, &mut instrument));
        let hands = hands.collect();
        let scales = player.score.scales(self)?;
        Ok(Strips {
            hands,
            cuts: self.tracks.iter().map(|_| AtomicU64::new(0)).collect(),
            instrument,
            scales,
            now: 0,
            feed: Feed::new(&self.tracks, &fed.collect(), most),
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
    /// See the same of `Player`.
    pub fn open_outputs(&mut self, most: usize) {
        self.player.open_outputs(most);
    }
    pub fn outputs(&self, count: usize) -> impl Iterator<Item = (usize, &[Frame])> {
        self.player.outputs(count)
    }
    /// Tracks of the session, heard or not.
    pub fn count(&self) -> usize {
        self.player.curves.len()
    }
    /// Frames between an input and what is heard of it.
    pub fn latency(&self) -> usize {
        self.player.latency()
    }
    pub fn sample_rate(&self) -> u32 {
        self.player.rate
    }
    pub fn controls(&self) -> plugins::Controls {
        self.player.controls()
    }
    pub fn cuts(&self) -> Cuts {
        self.cuts.clone()
    }
    /// See `Player::lead`. That goes for which tracks are open as well, so
    /// `start` and `render` do not ask any more.
    pub fn lead(&mut self, open: impl Fn(usize) -> bool) {
        self.player.lead();
        self.look(open);
        self.accept();
    }
    pub fn look(&mut self, open: impl Fn(usize) -> bool) {
        self.player.look();
        let next = self.player.seen.iter_mut().flat_map(|s| &mut s.next);
        for (i, next) in next.enumerate() {
            if self.tracks.contains(&i) && !open(i) {
                *next = shut(*next);
            }
        }
    }
    /// A message of one channel from this keyboard, for one track. Safe to call
    /// while the device plays, like all that follows. Returns how many notes
    /// that was work for.
    pub fn play(&mut self, track: usize, port: u16, bytes: [u8; 3]) -> usize {
        let (now, scales) = (self.now, &self.scales);
        let mut work = 0;
        let Some(graph) = &mut self.player.graph else {
            return work;
        };
        for hand in self.hands.iter_mut().filter(|h| h.track == track) {
            let before = hand.work;
            hand.play(port, bytes, now, scales, |act| graph.cue(track, act));
            work += hand.work - before;
        }
        work
    }
    /// The keyboard has gone, and holds nothing on this track any more. Returns
    /// how many notes that was work for.
    pub fn leave(&mut self, track: usize, port: u16) -> usize {
        let mut work = 0;
        let Some(graph) = &mut self.player.graph else {
            return work;
        };
        for hand in self.hands.iter_mut().filter(|h| h.track == track) {
            let before = hand.work;
            hand.leave(port, |act| graph.cue(track, act));
            work += hand.work - before;
        }
        work
    }
    /// Every track lets go that was told to.
    pub fn cut(&mut self) {
        for i in 0..self.hands.len() {
            let track = self.hands[i].track;
            let cut = self.cuts.get(track).map_or(0, |c| c.load(Acquire));
            self.reaches(track, cut);
        }
    }
    /// Whether what was played on this track after so many cuts still counts.
    /// It can bring the news of a cut itself.
    pub fn reaches(&mut self, track: usize, cut: u64) -> bool {
        let Some(hand) = self.hands.iter_mut().find(|h| h.track == track) else {
            return false;
        };
        if cut > hand.cut {
            hand.cut = cut;
            self.hush(|t| t != track);
            return true;
        }
        cut == hand.cut
    }
    /// Ends every note and pedal of the tracks that are not to go `on`.
    pub fn hush(&mut self, on: impl Fn(usize) -> bool) {
        let Some(graph) = &mut self.player.graph else {
            return;
        };
        for hand in self.hands.iter_mut().filter(|h| !on(h.track)) {
            hand.hush();
            graph.hush(hand.track);
        }
    }
    pub fn accept(&mut self) {
        self.player.accept();
    }
    /// Starts with these tracks open and the others closed.
    pub fn start(&mut self, open: impl Fn(usize) -> bool) {
        let Player {
            mixer,
            seen,
            monitor,
            ..
        } = &mut self.player;
        for (i, trims) in monitor.iter_mut().flatten().enumerate() {
            let closed = || self.tracks.contains(&i) && !open(i);
            *trims = levels(mixer, seen.as_deref(), i, closed).map(Trim::fixed);
        }
        self.player.draw_sends(None);
    }
    /// `input` fills in one track from this frame of the block on. A track that
    /// is not open is processed too, but nothing of it gets out of its strip.
    /// The buses sound apart from the tracks. `keys` is what a player adds to
    /// the key inputs in the same block. Safe to call while the device
    /// plays.
    pub fn render(
        &mut self,
        out: &mut [Frame],
        buses: &mut [Frame],
        keys: Option<&Feed>,
        open: impl Fn(usize) -> bool,
        mut input: impl FnMut(usize, usize, &mut [Frame]),
    ) {
        out.fill([0.; 2]);
        buses.fill([0.; 2]);
        self.feed.clear();
        let player = &mut self.player;
        player.clear_outputs(out.len());
        let glide = (player.rate / 200).max(1);
        player.draw_sends(Some(glide));
        let (Some(graph), Some(trims)) = (&mut player.graph, &mut player.monitor) else {
            return;
        };
        graph.aim();
        for (i, trim) in trims.iter_mut().enumerate() {
            let closed = || self.tracks.contains(&i) && !open(i);
            let levels = levels(&player.mixer, player.seen.as_deref(), i, closed);
            for (t, level) in trim.iter_mut().zip(levels) {
                t.retarget(level, glide);
            }
        }
        let tiles = out.chunks_mut(TILE).zip(buses.chunks_mut(TILE));
        for (n, (tile, bus)) in tiles.enumerate() {
            let count = tile.len();
            graph.clear(count);
            for &i in &self.tracks {
                input(i, n * TILE, &mut graph.buffers[i][..count]);
            }
            for hand in &mut self.hands {
                hand.mix(&self.instrument, &mut graph.buffers[hand.track][..count]);
            }
            let next = self.at + count as u64;
            graph.sum(
                (tile, n * TILE),
                self.at..next,
                0,
                (&player.mixer, Some(trims)),
                crate::automation::Moving {
                    curves: &player.curves,
                    fades: &player.fades,
                    now: player.clock,
                    length: 1,
                },
                Link::Give(&mut self.feed, n * TILE, bus, keys),
            );
            self.at = next;
            for trim in trims.iter_mut().flatten() {
                trim.advance(count);
            }
            graph.advance(count);
        }
    }
}
/// Levels of a strip, with nothing let out if it is shut.
fn levels(
    mixer: &Mixer,
    seen: Option<&super::Seen>,
    i: usize,
    closed: impl Fn() -> bool,
) -> Levels {
    match seen {
        Some(seen) => seen.now[i],
        None if closed() => shut(mixer.read(i)),
        None => mixer.read(i),
    }
}
/// A strip that is not heard never has a level to lose.
fn shut([_, _, left, right, _]: Levels) -> Levels {
    [[0.; 2], [0.; 2], left, right, [0.; 2]]
}
