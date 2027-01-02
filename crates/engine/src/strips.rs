//! Live inputs through the strips of their tracks, beside any playback.
use super::{
    Feed, Frame, MediaPool, Mixer, Player, Result, Session, Track,
    automation::{Levels, Trim},
    midi, plugins,
    routing::{Link, Shape, Shown, TILE},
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
    scales: Vec<(u64, u16)>,
    /// Where the timeline is, for effects that follow its keys.
    pub now: u64,
    /// Where the next frames lie there, if it plays. To be told ahead of each `render`.
    pub rolls: Option<super::Rolling>,
    /// See `Player::records`.
    pub records: (u64, u64),
    /// Where plug-ins that follow the tempo go on while nothing plays, and the place of
    /// the timeline that they began at.
    rests: Option<[u64; 2]>,
    /// The first set that messages for each track may be from, if that is not
    /// the one of these strips.
    since: Since,
    shapes: Arc<Vec<Shape>>,
    names: Arc<[String]>,
    plan: Option<Plan>,
    /// Nothing gets out of these for as long as `wait` lasts.
    shut: Vec<bool>,
    /// The gates that the last block went by, and those of the last look.
    open: [Vec<bool>; 2],
    /// See `share_buses`.
    share: Vec<f32>,
    /// Frames until all that was shut is silent behind every delay, or until
    /// what is new has come through them and opens.
    wait: usize,
    leaving: bool,
}
type Since = Arc<[Option<u64>]>;
/// What the control thread knows about strips, wherever they are by now.
#[derive(Clone)]
pub struct Handle {
    pub mixer: Mixer,
    pub controls: plugins::Controls,
    pub cuts: Cuts,
    since: Since,
    shapes: Arc<Vec<Shape>>,
    names: Arc<[String]>,
    hands: Arc<[usize]>,
}
impl Handle {
    /// The first set that messages for this track may be from, if that is not
    /// the one of these strips. It went on ever since.
    pub fn since(&self, track: usize) -> Option<u64> {
        self.since.get(track).copied().flatten()
    }
}
/// How strips go on from others, worked out ahead of the callback.
struct Plan {
    /// The set of those others.
    set: u64,
    steps: Vec<Step>,
    /// Lines from strips that do not stay to the key inputs of some that do, as
    /// strip and line, here and there.
    keys: Vec<[(usize, usize); 2]>,
    /// What goes on without a gap.
    stays: Vec<bool>,
    /// Whether anything that was heard does not, so it has to fade first.
    parts: bool,
}
struct Step {
    strip: usize,
    /// Pairs of lines whose delays go on. Without them, it goes on from silence.
    lines: Option<Vec<(usize, usize)>>,
    /// The hand here and the hand there.
    hands: Option<(usize, usize)>,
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
        // So do plug-ins that go by the tempo and the meter.
        let timed = |i: &usize| {
            let track = self.tracks.get(*i).filter(|t| t.frozen.is_none());
            track.is_some_and(|t| t.inserts.iter().any(|i| i.follows_tempo() || i.is_told()))
        };
        let keys = heard.iter().any(tuned) || reached.iter().any(timed);
        let strip = |(i, track): (usize, &Track)| {
            let midi = track.midi.as_ref();
            let midi = midi.filter(|_| keys || heard.contains(&i));
            // Without the automation that heard() may have put into it.
            let track = &self.live(i, track);
            let mut strip = Track {
                routing: track.routing.clone(),
                gain: track.gain,
                balance: track.balance,
                pan: track.pan,
                mute: track.mute,
                inserts: track.inserts.clone(),
                midi: midi.map(|m| m.bare(&track.name, keys)),
                ..Track::auxiliary(track.name.clone())
            };
            // Who plays by hand is told where the controls are.
            strip.inserts.iter_mut().for_each(|i| i.calm());
            strip.props.mark = track.props.mark;
            strip.props.saturation = track.props.saturation;
            // A MIDI track without a live input can lose its MIDI here.
            if track.kind() != crate::Kind::Audio || !reached.contains(&i) {
                strip.props.saturation.bypass = true;
            }
            strip.props.delay = track.props.delay;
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
            grouping: Box::new(super::Grouping {
                listen: self.grouping.listen.clone(),
                saturation: self.grouping.saturation,
                uncompensated: self.grouping.uncompensated,
                ..Default::default()
            }),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: self.song.clone().filter(|_| keys),
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: self.outputs.clone(),
            loose: vec![],
            video: None,
            tracks: all.tracks.iter().enumerate().map(strip).collect(),
        };
        (bare, reached)
    }
    /// Select direct live monitoring on the stripped session only.
    pub fn monitor_strips(
        &self,
        heard: &BTreeSet<usize>,
        aligned: &BTreeSet<usize>,
    ) -> (Self, BTreeSet<usize>) {
        let (mut made, reached) = self.stripped(heard);
        if self.is_compensated() {
            for &i in heard.difference(aligned) {
                if let Some(t) = made.tracks.get_mut(i)
                    && !t.routing.auxiliary
                {
                    t.routing.raw_input = true;
                }
            }
        }
        (made, reached)
    }
    /// The tracks and buses that sound through the same plug-ins and go the same
    /// way in both of what `stripped` returned. What controls reach may differ,
    /// such as levels, pans and most of what plug-ins are set to.
    pub fn same_strips(&self, other: &Self) -> BTreeSet<usize> {
        let whole = |d: &Self| (d.sample_rate, d.tracks.len(), d.is_compensated());
        if whole(self) != whole(other) || self.grouping.saturation != other.grouping.saturation {
            return BTreeSet::new();
        }
        let pan = |p: Option<super::Pan>| p.map(|p| (p.center, p.right.is_some()));
        let sends = |t: &Track| {
            let all = t.routing.sends.iter().cloned();
            let bare = all.map(|s| (s.bus, s.pre_fader, pan(s.pan)));
            bare.collect::<Vec<_>>()
        };
        let same = |(a, b): (&Track, &Track)| {
            a.is(b)
                && a.name == b.name
                && a.inserts.len() == b.inserts.len()
                && a.inserts.iter().zip(&b.inserts).all(|(a, b)| a.reaches(b))
                && a.midi.as_ref().map(|m| m.patch) == b.midi.as_ref().map(|m| m.patch)
                && a.props.delay == b.props.delay
                && a.props.saturation == b.props.saturation
                && a.routing.raw_input == b.routing.raw_input
                && pan(a.pan) == pan(b.pan)
                && (a.routing.auxiliary, a.routing.frozen)
                    == (b.routing.auxiliary, b.routing.frozen)
                && a.routing.output == b.routing.output
                && a.routing.exit == b.routing.exit
                && sends(a) == sends(b)
        };
        let both = self.tracks.iter().zip(&other.tracks).enumerate();
        both.filter(|(_, t)| same(*t)).map(|(i, _)| i).collect()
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
        let mut direct;
        let session = if pool.raw_inputs && self.is_compensated() {
            direct = self.clone();
            for &i in heard {
                if let Some(track) = direct.tracks.get_mut(i)
                    && track.midi.is_none()
                    && !track.routing.auxiliary
                {
                    track.routing.raw_input = true;
                }
            }
            &direct
        } else {
            self
        };
        let mut player = session.metered(path, pool)?;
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
        let mut hands = hands.collect::<Vec<_>>();
        let waves = Arc::new(instrument);
        hands.iter_mut().for_each(|h| h.waves = waves.clone());
        let tracks = heard.iter().copied().filter(there).collect::<Vec<_>>();
        let shapes = player.graph.as_ref().map(|g| g.shapes(&tracks));
        if let Some(graph) = &mut player.graph {
            graph.shown = Some(Shown {
                strips: vec![true; self.tracks.len()],
                buses: [1.; TILE],
            });
        }
        let scales = player.score.scales(self)?;
        Ok(Strips {
            hands,
            cuts: self.tracks.iter().map(|_| AtomicU64::new(0)).collect(),
            scales,
            now: 0,
            rolls: None,
            records: (0, 0),
            rests: None,
            since: vec![None; self.tracks.len()].into(),
            shapes: shapes.unwrap_or_default().into(),
            names: self.tracks.iter().map(|t| t.name.clone()).collect(),
            plan: None,
            shut: vec![false; self.tracks.len()],
            open: [true, true].map(|on| vec![on; self.tracks.len()]),
            share: vec![1.; most],
            wait: 0,
            leaving: false,
            feed: Feed::new(&self.tracks, &fed.collect(), most),
            player,
            tracks,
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
    pub fn placed(&self) -> impl Iterator<Item = (usize, (u16, bool), &[Frame])> {
        self.player.placed()
    }
    pub fn placed_mut(&mut self) -> impl Iterator<Item = &mut [Frame]> {
        self.player.placed_mut()
    }
    /// Tracks of the session, heard or not.
    pub fn count(&self) -> usize {
        self.player.curves.len()
    }
    /// See `Player::ready`.
    pub fn ready(&self) -> bool {
        self.player.ready()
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
    /// What the control thread needs once these are in use.
    pub fn handle(&self) -> Handle {
        Handle {
            mixer: self.mixer(),
            controls: self.controls(),
            cuts: self.cuts(),
            since: self.since.clone(),
            shapes: self.shapes.clone(),
            names: self.names.clone(),
            hands: self.hands.iter().map(|h| h.track).collect(),
        }
    }
    /// Lets these tracks and buses go on from the strips of that `set`, which
    /// come right before, and returns those that can. They keep their faders and
    /// plug-in controls as they are, so whoever sets those from now on sets what
    /// is heard at any time.
    /// Call it before anything else knows of these strips.
    pub fn keep(&mut self, strips: &BTreeSet<usize>, old: &Handle, set: u64) -> BTreeSet<usize> {
        let count = self.shut.len();
        let (shapes, was) = (self.shapes.clone(), &old.shapes);
        if [shapes.len(), was.len(), old.cuts.len()] != [count; 3] {
            return BTreeSet::new();
        }
        let hand = |i| {
            let own = self.hands.iter().position(|h| h.track == i);
            (own, old.hands.iter().position(|h| *h == i))
        };
        let mut kept = strips.clone();
        kept.retain(|&i| {
            let (own, its) = hand(i);
            i < count && own.is_some() == its.is_some() && shapes[i].alike(&was[i])
        });
        // All channels of a wide bus go on together, or none.
        let lead = |i: usize| self.player.mixer.lead(i);
        for first in (0..count).filter(|i| (i + 1..count).any(|n| lead(n) == *i)) {
            let group = (first + 1..count).filter(|n| lead(*n) == first);
            let same = group.clone().all(|n| {
                old.mixer.lead(n) == first
                    && shapes[n].alike(&was[n])
                    && self.names[n] == old.names[n]
            });
            match same && kept.contains(&first) {
                true => kept.extend(group),
                false => kept.retain(|n| lead(*n) != first),
            }
        }
        if kept.is_empty() {
            return kept;
        }
        let step = |&i: &usize| Step {
            strip: i,
            lines: shapes[i].lines(
                &was[i],
                |i| kept.contains(&i),
                |i| self.names[i] != old.names[i],
            ),
            hands: match hand(i) {
                (Some(own), Some(its)) => Some((own, its)),
                _ => None,
            },
        };
        let mut steps = kept.iter().map(step).collect::<Vec<_>>();
        let cut = steps.iter().filter(|s| s.lines.is_none());
        let cut = cut.map(|s| lead(s.strip)).collect::<BTreeSet<_>>();
        for step in steps.iter_mut().filter(|s| cut.contains(&lead(s.strip))) {
            step.lines = None;
        }
        let mut stays = vec![false; count];
        for step in steps.iter().filter(|s| s.lines.is_some()) {
            stays[step.strip] = true;
        }
        let from = |i: usize| {
            let its = old.names.iter().position(|n| *n == self.names[i])?;
            let keys = shapes[i].keys(&was[its], |t| stays[t]);
            Some(keys.into_iter().map(move |(a, b)| [(i, a), (its, b)]))
        };
        let left = (0..count).filter(|&i| !stays[i]);
        let keys = left.filter_map(from).flatten().collect();
        let parts = was.iter().zip(&stays).any(|(s, stays)| s.reached && !stays);
        self.plan = Some(Plan {
            set,
            steps,
            keys,
            stays,
            parts,
        });
        let since = |i| kept.contains(&i).then(|| old.since[i].unwrap_or(set));
        self.since = (0..count).map(since).collect();
        self.cuts = old.cuts.clone();
        self.player.mixer = self.player.mixer.sharing(&old.mixer, &kept);
        let mut controls = (*self.player.controls).clone();
        for &i in &kept {
            if let (Some(own), Some(its)) = (controls.get_mut(i), old.controls.get(i)) {
                own.clone_from(its);
                if let Some(graph) = &mut self.player.graph {
                    graph.share(i, its);
                }
            }
        }
        self.player.controls = Arc::new(controls);
        kept
    }
    /// Whether these go on from the strips of that set.
    pub fn follows(&self, set: u64) -> bool {
        self.plan.as_ref().is_some_and(|p| p.set == set)
    }
    /// Whether messages for this track that were sent to strips of the `item`
    /// set are for these, which are of the `own` set.
    pub fn heeds(&self, track: usize, item: u64, own: u64) -> bool {
        item >= self.since.get(track).copied().flatten().unwrap_or(own)
    }
    /// Whether nothing waits to fall silent or to be heard.
    pub fn settled(&self) -> bool {
        self.wait == 0
    }
    /// Has all fall silent that does not go on in the `next`, and returns
    /// whether that is done. Only one of them is ever heard, as a strip can
    /// lead to others that stay, and those have to process all they get at once.
    pub fn make_way(&mut self, next: &Self) -> bool {
        let Some(plan) = &next.plan else { return true };
        if !plan.parts {
            return true;
        }
        if !self.leaving {
            for (shut, stays) in self.shut.iter_mut().zip(&plan.stays) {
                *shut = !stays;
            }
            let glide = self.player.rate / 200;
            self.wait = glide.max(1) as usize + self.latency();
            self.leaving = true;
        }
        self.wait == 0
    }
    /// Goes on with all that is kept of these, right after `start`, once they
    /// have made way. What is new comes in from silence.
    pub fn take_over(&mut self, old: &mut Self) {
        let (Some(graph), Some(before)) = (&mut self.player.graph, &mut old.player.graph) else {
            return;
        };
        let (Some(plan), Some(trims), Some(last)) =
            (&self.plan, &mut self.player.monitor, &old.player.monitor)
        else {
            return;
        };
        for step in &plan.steps {
            graph.trade(before, step.strip, step.lines.as_deref());
            if let Some((own, its)) = step.hands {
                std::mem::swap(&mut self.hands[own], &mut old.hands[its]);
            }
        }
        for lines in &plan.keys {
            graph.trade_key(before, *lines);
        }
        for (i, stays) in plan.stays.iter().enumerate() {
            trims[i] = match stays {
                true => last[i],
                false => shut(trims[i].map(|t| t.at(0))).map(Trim::fixed),
            };
            self.shut[i] = !stays;
        }
        (self.at, self.rests) = (old.at, old.rests);
        self.wait = graph.latency;
    }
    /// See `Player::lead`. That goes for which tracks are open as well, so
    /// `start` and `render` do not ask any more.
    pub fn lead(&mut self, open: impl Fn(usize) -> bool) {
        self.player.lead();
        self.look(open);
        self.accept();
    }
    pub fn look(&mut self, open: impl Fn(usize) -> bool) {
        for &i in &self.tracks {
            self.open[1][i] = open(i);
        }
        self.player.look();
        let next = self.player.seen.iter_mut().flat_map(|s| &mut s.next);
        for (i, next) in next.enumerate() {
            // As it was read above. It can have turned since.
            if self.tracks.contains(&i) && !self.open[1][i] {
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
            hand.play(port, bytes, now, scales, |others, act| {
                graph.cue(track, others, act)
            });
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
            hand.leave(port, |others, act| graph.cue(track, others, act));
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
        let [now, next] = &mut self.open;
        now.copy_from_slice(next);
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
    /// How much of its buses is heard in each frame of the next block. It is all of
    /// them until somebody says so. Only the peaks go by that. Safe to call while the
    /// device plays.
    pub fn share_buses(&mut self, share: impl Fn(usize) -> f32) {
        let frames = self.share.iter_mut().enumerate();
        frames.for_each(|(n, own)| *own = share(n));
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
        player.aim_solo();
        let (Some(graph), Some(trims)) = (&mut player.graph, &mut player.monitor) else {
            return;
        };
        graph.aim();
        for (i, trim) in trims.iter_mut().enumerate() {
            // One look for the levels and for what is shown of them.
            let open = match &player.seen {
                Some(_) => self.open[0][i],
                None => !self.tracks.contains(&i) || open(i),
            };
            if let Some(shown) = &mut graph.shown {
                shown.strips[i] = open && !self.shut[i];
            }
            let mut levels = levels(&player.mixer, player.seen.as_deref(), i, || !open);
            if self.shut[i] {
                levels = shut(levels);
            }
            for (t, level) in trim.iter_mut().zip(levels) {
                t.retarget(level, glide);
            }
        }
        graph.align(trims);
        let rests = match self.rolls {
            Some(_) => None,
            None => Some(
                self.rests
                    .filter(|r| r[0] == self.now)
                    .unwrap_or([self.now; 2]),
            ),
        };
        let cycle = self.rolls.and_then(|r| r.wraps);
        graph.stand(self.rolls.is_some(), self.records, cycle, self.now);
        let tiles = out.chunks_mut(TILE).zip(buses.chunks_mut(TILE));
        for (n, (tile, bus)) in tiles.enumerate() {
            let count = tile.len();
            graph.clear(count);
            if let Some(shown) = &mut graph.shown {
                for (k, share) in shown.buses[..count].iter_mut().enumerate() {
                    *share = self.share.get(n * TILE + k).copied().unwrap_or(1.);
                }
            }
            for &i in &self.tracks {
                input(i, n * TILE, &mut graph.buffers[i][..count]);
            }
            for hand in &mut self.hands {
                hand.mix(&mut graph.buffers[hand.track][..count]);
            }
            let next = self.at + count as u64;
            let rolls = self.rolls;
            let frames = (n * TILE..n * TILE + count).map(move |k| match (rolls, rests) {
                (Some(rolls), _) => rolls.frame(k) as i64,
                (None, rests) => (rests.map_or(0, |r| r[1]) + k as u64) as i64,
            });
            graph.place(frames);
            graph.sum(
                (tile, n * TILE),
                self.at..next,
                0,
                (&player.mixer, Some(trims)),
                crate::automation::Moving {
                    curves: &player.curves,
                    fades: &player.fades,
                    places: None,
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
        self.rests = rests.map(|[at, on]| [at, on + out.len() as u64]);
        self.wait = self.wait.saturating_sub(out.len());
        if self.wait == 0 && !self.leaving {
            self.shut.fill(false);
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
