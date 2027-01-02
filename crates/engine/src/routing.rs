//! Feed-forward stereo graph. All storage and scheduling are prepared before playback.
use super::{
    Frame, GainPoint, Mixer, MutePoint, Pan, PanPoint, Result, Session, Still, Track,
    automation::{Curve, Drawn, Lane, Lanes, Levels, MAX_GAIN, Moving, Path, Tail, Trim, Trims},
    delays::{Lag, Timing, Waits, later, wait},
    keys,
    pan::place,
    plugins::{self, Both, Controls, Cues, MAX_TAIL, Pad, Plan, Rack},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) const TILE: usize = 128;

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Routing {
    /// Transient flags on playback copies only. These never enter a session file.
    #[serde(skip)]
    pub(super) raw_keys: bool,
    #[serde(skip)]
    pub(super) raw_input: bool,
    pub auxiliary: bool,
    /// None is the stereo master. Other names address unique auxiliary tracks.
    pub output: Option<String>,
    pub sends: Vec<Send>,
    /// A bus with these channels in place of two, and all that plays into it stands
    /// among them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wide: Option<crate::Layout>,
    /// It is no source but the Master Fader of a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master: Option<crate::MasterFader>,
    /// Its inserts come behind its fader. Only set for playback.
    #[serde(skip)]
    pub(super) behind: bool,
    /// Its sound is that of these two channels of a surround bus, which go to the same
    /// speakers. Set by a commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<(crate::Layout, u8)>,
    /// Frozen audio of the other channels of a wide bus. Only set for playback.
    #[serde(skip)]
    pub(super) more: Vec<Vec<crate::Clip>>,
    /// Only what key inputs hear of this wide bus, on two channels, under its fader. Only
    /// set for playback.
    #[serde(skip)]
    pub(super) ear: Option<usize>,
    /// The channels of this wide bus leave under this number, and go nowhere else. Only
    /// set to write them to files.
    #[serde(skip)]
    pub(super) apart: Option<usize>,
    /// It is two more channels of this strip, and goes by the controls of that. Only
    /// set for playback.
    #[serde(skip)]
    pub(super) led_by: Option<usize>,
    /// It brings this wide bus to the master or to a narrower one. Only set for playback.
    #[serde(skip)]
    pub(super) folds: Option<usize>,
    /// Where one that is led plays if there are two channels. Only set for playback.
    #[serde(skip)]
    pub(super) fold: [Frame; 2],
    /// Width boundary retained before frozen inserts become placeholders.
    #[serde(skip)]
    pub(super) frozen_wide: Option<usize>,
    /// Plays audio of its own and takes no input. Only set for playback.
    #[serde(skip)]
    pub(super) frozen: bool,
    /// How late the live sound would be where the frozen audio ends. What
    /// comes after it moves with the clock, so it must not hear it sooner.
    #[serde(skip)]
    pub(super) printed: usize,
    /// Frames that the inserts took which are in its frozen audio.
    #[serde(skip)]
    pub(super) spent: usize,
    /// All of its delay is made up for, as it goes into a file that has to be in time.
    #[serde(skip)]
    pub(super) exact: bool,
    /// Frames of its frozen audio from ahead of the session.
    #[serde(skip)]
    pub(super) lead: usize,
    /// How much later than on the timeline frozen audio is read, which its strip then
    /// does not wait for. A loop so comes round with it where it did with its source.
    #[serde(skip)]
    pub(super) shift: i64,
    /// It is no track but this output of the session. Only set for playback.
    #[serde(skip)]
    pub(super) exit: Option<usize>,
    /// What arrives at this strip is noted under this number, beside the outputs.
    /// Only set to write it to a file.
    #[serde(skip)]
    pub(super) noted: Option<usize>,
    /// It gets what goes to the frozen bus it plays into, which takes nothing itself.
    #[serde(skip)]
    pub(super) stand_in: bool,
    /// A take lane that is not chosen, or a strip with something else heard in its
    /// place. Nothing leaves it, while a track that is only muted still feeds its
    /// sends ahead of the fader. Only set for playback.
    #[serde(skip)]
    pub(super) shut: bool,
    /// Where a mute that moves lets key inputs hear the strip. The fader has it too,
    /// but keys are taken ahead of that. Only set for playback.
    #[serde(skip)]
    pub(super) gate: crate::Points,
}
impl Track {
    /// For the live mixer: nothing leaves this strip, also not ahead of the fader,
    /// as something else is heard in its place.
    pub fn shut_off(&mut self) {
        self.routing.shut = true;
    }
}
impl Routing {
    pub fn direct(&self) -> bool {
        !self.auxiliary && self.output.is_none() && self.sends.is_empty() && self.master.is_none()
    }
}
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    pub bus: String,
    pub gain: f32,
    /// Silences the send and keeps its level.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    pub pre_fader: bool,
    /// None follows the strip after the fader and leaves both sides in place
    /// ahead of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<Pan>,
    /// Multiplies the gain over time.
    #[serde(default, skip_serializing_if = "<[GainPoint]>::is_empty")]
    pub gain_points: Arc<[GainPoint]>,
    #[serde(default, skip_serializing_if = "<[GainPoint]>::is_empty")]
    pub trim_points: Arc<[GainPoint]>,
    /// Mutes over time, in place of the mute button.
    #[serde(default, skip_serializing_if = "<[MutePoint]>::is_empty")]
    pub mute_points: Arc<[MutePoint]>,
    /// Moves the pan over time, in place of its positions.
    #[serde(default, skip_serializing_if = "<[PanPoint]>::is_empty")]
    pub pan_points: Arc<[PanPoint]>,
    /// Where it stands among the speakers of a bus or an output with more than two, in
    /// place of its pan. Without that it plays on the front pair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surround: Option<Box<crate::Surround>>,
    /// Where it is while the automation of its track is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub still: Option<Still>,
    #[serde(default, skip_serializing_if = "crate::Suspended::is_empty")]
    pub suspended: crate::Suspended,
    /// No automation mode writes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub safe: bool,
    /// Tells it from others of its track that play into the same bus.
    #[serde(skip)]
    pub mark: crate::Mark,
}
impl Track {
    pub fn auxiliary(name: String) -> Self {
        Self {
            take: None,
            name,
            gain: 1.,
            balance: 0.,
            origin: None,
            pan: None,
            pan_points: Default::default(),
            mute: false,
            midi: None,
            gain_points: Default::default(),
            mute_points: Default::default(),
            input: None,
            inserts: vec![],
            props: Default::default(),
            clips: vec![],
            frozen: None,
            routing: Routing {
                auxiliary: true,
                ..Default::default()
            },
        }
    }
}
/// Where a curve reaches zero for good.
pub(super) fn silent_from(points: &[GainPoint]) -> u64 {
    let silent = points.iter().rev().take_while(|p| p.gain == 0.);
    silent.last().map_or(u64::MAX, |p| p.frame)
}
impl Send {
    /// Whether anything of it moves by itself.
    pub(super) fn rides(&self) -> bool {
        let still = self.gain_points.is_empty()
            && self.pan_points.is_empty()
            && self.trim_points.is_empty();
        !still
            || !self.mute_points.is_empty()
            || self.surround.as_ref().is_some_and(|s| s.is_ridden())
    }
    /// A single point holds everywhere, so it is part of the level.
    pub(super) fn curve(&self) -> &[GainPoint] {
        match &*self.gain_points {
            [_] => &[],
            points => points,
        }
    }
    /// What the level is before anything moves it. Nothing moves a muted one.
    pub(super) fn start(&self) -> f32 {
        if self.mute {
            return 0.;
        }
        let held = match &*self.gain_points {
            [point] => point.gain,
            _ => 1.,
        };
        // Anything else is refused when a session is prepared.
        let fine = |gain| (0.0..=MAX_GAIN).contains(&gain);
        if fine(self.gain) && fine(held) {
            self.gain * held
        } else {
            0.
        }
    }
    /// The same for an input, which has no place on the timeline, so nothing
    /// can move there.
    pub fn unmoved(&self) -> Self {
        let mut send = self.clone();
        if !send.curve().is_empty() {
            send.gain_points = Default::default();
        }
        send.pan_points = Default::default();
        send
    }
}
struct Edge {
    target: usize,
    /// Which of all sends it is, if any.
    send: Option<usize>,
    /// The level of a send and its place, on their way.
    drawn: [Trim; 3],
    pre: bool,
    /// Feeds a detector buffer instead of the target strip.
    key: Option<usize>,
    /// That of a bus.
    bus: bool,
    pad: Pad,
    /// The same for what a player plays into a key.
    played: Pad,
    /// A send that does not follow its strip.
    placed: bool,
    /// That pan has two sides.
    wide: bool,
    /// It goes to its next level and place at once, as its curves have changed.
    turned: bool,
    /// Automation of the level, which acts where it arrives, and of the place.
    level: Path,
    path: Path,
    /// Frames its audio trails the timeline behind the pad.
    due: usize,
    /// The loudest samples of the block at hand, if strips are metered.
    peak: Frame,
    /// From this frame on nothing goes through any more, by what is written.
    shut: u64,
}
impl Edge {
    fn new(target: usize) -> Self {
        Self {
            target,
            send: None,
            drawn: [[1.; 2]; 3].map(Trim::fixed),
            pre: false,
            key: None,
            bus: false,
            pad: Pad::new(0),
            played: Pad::new(0),
            placed: false,
            wide: false,
            turned: false,
            level: Path::default(),
            path: Path::default(),
            due: 0,
            peak: [0.; 2],
            shut: u64::MAX,
        }
    }
    fn moves(&self) -> bool {
        self.glides() || !self.level.is_empty() || !self.path.is_empty()
    }
    fn glides(&self) -> bool {
        self.drawn.iter().any(Trim::active) || self.level.fades() || self.path.fades()
    }
    fn place(&self, offset: usize) -> Option<[Frame; 2]> {
        let [_, left, right] = &self.drawn;
        self.placed.then(|| [left.at(offset), right.at(offset)])
    }
}
struct Node {
    saturation: Option<Box<crate::saturation::Processor>>,
    /// The numbers of its sends, with those to frozen buses.
    sends: std::ops::Range<usize>,
    auxiliary: bool,
    /// The strip places each side itself.
    placed: bool,
    /// Its plug-ins come behind its fader.
    behind: bool,
    /// That pan has two sides.
    wide: bool,
    /// Frames its input trails the timeline.
    arrive: usize,
    /// Seconds it can sound beyond what the others wait for.
    over: f64,
    /// Seconds it is put later behind its fader.
    offset: f64,
    /// Holds local audio until the slowest input of the strip arrives.
    entry: Pad,
    // Last frames of the empty entry delay when starting at session zero.
    prefix: Vec<Frame>,
    prefix_left: usize,
    /// Automation travels with the audio it belongs to, through loops too.
    level: Pad,
    /// Automation of the placement, in place of the live pan.
    path: Path,
    /// The mute that key inputs hear, late like the audio.
    gate: Path,
    master: Option<Pad>,
    /// It plays into this one of the exits in place of the master.
    exit: Option<usize>,
    /// What arrives goes into this one of the exits too, in time with the master.
    noted: Option<(usize, Pad)>,
    /// From this frame on its fader lets nothing through, by what is written.
    shut: u64,
    edges: Vec<Edge>,
    /// The strips of a wide bus from this one on, all of which it leads.
    group: Vec<usize>,
    /// It is led by another one, and plays like this where there are two channels.
    fold: Option<[Frame; 2]>,
    /// What the mixer said for the last tile, if nobody reads it for a block.
    read: Levels,
}
/// Where an edge goes, whether to a key input, and how long it waits.
#[derive(Clone, Copy, PartialEq)]
struct Line {
    target: usize,
    key: bool,
    wait: usize,
}
impl Line {
    fn of(edge: &Edge) -> Self {
        Self {
            target: edge.target,
            key: edge.key.is_some(),
            wait: edge.pad.len(),
        }
    }
    fn way(&self) -> (usize, bool) {
        (self.target, self.key)
    }
}
/// All that another strip must have in common to go on with what sounds here.
pub(super) struct Shape {
    kinds: Vec<plugins::Kind>,
    entry: usize,
    master: Option<usize>,
    lines: Vec<Line>,
    /// Something that is heard live gets there.
    pub reached: bool,
}
impl Shape {
    /// The key lines here and there that lead to the same plug-ins, which `stay`,
    /// and wait as long. What plays into those goes on, whatever becomes of the
    /// strip it comes from.
    pub fn keys(&self, old: &Self, stay: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
        let to = |shape: &Self| {
            let all = shape.lines.iter().copied().enumerate();
            all.filter(|(_, l)| l.key && stay(l.target))
                .collect::<Vec<_>>()
        };
        let mut left = to(old);
        let pair = |(n, line): (usize, Line)| {
            let found = left.iter().position(|(_, l)| l.way() == line.way())?;
            let (its, old) = left.remove(found);
            (old == line).then_some((n, its))
        };
        to(self).into_iter().filter_map(pair).collect()
    }
    /// Whether the plug-ins can go on.
    pub fn alike(&self, old: &Self) -> bool {
        self.kinds == old.kinds
    }
    /// The lines here and there that belong together, if all delays are the
    /// same. A line that only one of them has may lead to what is not `kept`, and
    /// so has one to a number that was `moved` to another strip.
    pub fn lines(
        &self,
        old: &Self,
        kept: impl Fn(usize) -> bool,
        moved: impl Fn(usize) -> bool,
    ) -> Option<Vec<(usize, usize)>> {
        let mut left = old.lines.iter().map(Some).collect::<Vec<_>>();
        let mut pairs = vec![];
        for (n, line) in self.lines.iter().enumerate() {
            // Those that go the same way are in the same order in both.
            let same = |l: &Option<&Line>| l.is_some_and(|l| l.way() == line.way());
            let found = left.iter().position(same);
            let Some(found) = found.filter(|_| !moved(line.target)) else {
                if kept(line.target) {
                    return None;
                }
                continue;
            };
            if left[found].take() != Some(line) {
                return None;
            }
            pairs.push((n, found));
        }
        let lost = left.iter().flatten().any(|l| kept(l.target));
        let same = (self.entry, self.master) == (old.entry, old.master);
        (same && !lost).then_some(pairs)
    }
}
impl Node {
    /// Frames that its audio trails the timeline at its fader, if it does by `late`
    /// behind its plug-ins.
    fn faded(&self, late: usize) -> usize {
        if self.behind { self.arrive } else { late }
    }
    /// The level of a strip whose plug-ins come behind its fader, which others have
    /// behind theirs. `n` is its place among the curves.
    fn ride(
        &mut self,
        n: usize,
        audio: &mut [Frame],
        post: Trim,
        offset: usize,
        (timeline, moving): (&std::ops::Range<u64>, &Moving<'_>),
    ) {
        let (curve, fade) = (&moving.curves[n], &moving.fades[n]);
        let past = fade.was.map(|was| {
            let entry = Entry {
                since: moving.now - fade.start,
                length: moving.length,
            };
            (&fade.curve, was[0], entry)
        });
        let past = past.filter(|p| p.2.at(0, self.arrive) < 1.);
        if curve.is_empty() && past.is_none() && !post.active() {
            let gain = post.at(0);
            return audio
                .iter_mut()
                .for_each(|x| *x = [x[0] * gain[0], x[1] * gain[1]]);
        }
        let from = |at| (Curve::new(curve, at), past.map(|p| Curve::new(p.0, at)));
        let period = (timeline.end - timeline.start) as usize;
        let (mut now, mut old) = from(timeline.start);
        for (n, x) in audio.iter_mut().enumerate() {
            match moving.places {
                Some(places) => (now, old) = from(places[n]),
                None if n.is_multiple_of(period) => (now, old) = from(timeline.start),
                None => {}
            }
            let level = now.sample();
            // What enters the delay after the fade belongs to the next one.
            let fades = past.is_some_and(|p| p.2.at(n, 0) < 1.);
            let was = old.as_mut().filter(|_| fades).map_or(level, Curve::sample);
            let [level, old] = match curve.is_empty() && past.is_none() {
                true => [1.; 2],
                false => self.level.hold([level, was]),
            };
            let gain = post.at(offset + n + 1);
            let share = past.map_or(1., |p| p.2.at(n + 1, self.arrive));
            let before = past.map_or(gain, |p| p.1);
            for ch in 0..2 {
                x[ch] *= match share {
                    1. => gain[ch] * level,
                    _ => gain[ch] * level * share + before[ch] * old * (1. - share),
                };
            }
        }
    }
    /// Goes on with what is under way in the delays of another, given the pairs
    /// of lines that belong together.
    fn trade(&mut self, other: &mut Self, lines: &[(usize, usize)]) {
        std::mem::swap(&mut self.entry, &mut other.entry);
        std::mem::swap(&mut self.prefix_left, &mut other.prefix_left);
        std::mem::swap(&mut self.master, &mut other.master);
        for &(own, its) in lines {
            let (own, its) = (&mut self.edges[own], &mut other.edges[its]);
            std::mem::swap(&mut own.pad, &mut its.pad);
            std::mem::swap(&mut own.played, &mut its.played);
            own.drawn = its.drawn;
        }
    }
    /// Point all automation at this frame of the session.
    fn seek(&mut self, frame: u64) {
        self.path.seek(frame);
        for edge in &mut self.edges {
            edge.level.seek(frame);
            edge.path.seek(frame);
        }
    }
}
/// What is heard of a graph for live inputs, for its peaks.
pub(super) struct Shown {
    /// Strips that are open.
    pub strips: Vec<bool>,
    /// How much of the buses in each frame of a tile. A player has the rest on its
    /// own.
    pub buses: [f32; TILE],
}
/// Prepared on the control thread and borrowed at the start of the
/// crossfade. Both slots are on the same side of the same output pad.
struct TrimHandoff {
    track: usize,
    slots: Vec<(usize, Arc<plugins::Live>)>,
}

pub(super) struct Graph {
    pub direct_capture: bool,
    /// Plug-ins are present, so output depends on earlier audio.
    pub processed: bool,
    /// Strips report their peaks to the mixer.
    pub metered: bool,
    /// If not all of what it renders is heard, how much of it is.
    pub shown: Option<Shown>,
    /// Bytes of all delay lines.
    pub storage: f64,
    /// There is room in that for other pans.
    roomy: bool,
    pub latency: usize,
    /// Frames each strip trails the timeline after its inserts.
    pub late: Vec<usize>,
    rate: u32,
    /// Frames each strip waits from there to be in time with the master.
    pub waits: Vec<usize>,
    /// Frames each strip was put later by hand.
    pub offsets: Vec<i64>,
    nodes: Vec<Node>,
    order: Vec<usize>,
    /// Each strip that another one leads, and that one, which comes before it.
    led: Vec<[usize; 2]>,
    racks: Vec<Rack>,
    trim_handoff: Option<TrimHandoff>,
    keys: Vec<[Frame; TILE]>,
    /// What live strips let a listener have of each key.
    own: Vec<[Frame; TILE]>,
    /// The mute that moves of the strip at hand, for its keys.
    gates: [f32; TILE],
    pub buffers: Vec<[Frame; TILE]>,
    /// Where soloed tracks go in the modes AFL and PFL.
    pub listen: Option<Box<crate::listen::Path>>,
    /// What all strips of a wide bus have ahead of a plug-in, for its detector.
    spare: Vec<[Frame; TILE]>,
    /// The outputs beside the master, in the order of their strips.
    pub exits: Vec<crate::outputs::Exit>,
    /// Of each strip.
    addresses: Vec<Address>,
    /// Scratch for the longest tail reaching each strip, in seconds.
    reach: Vec<f64>,
    /// What is silent from here on adds nothing to that.
    end: Option<u64>,
}
/// What live inputs send to the buses and key inputs of a session, so that a
/// player of it can process each bus once, with both.
#[derive(Default)]
pub struct Feed {
    /// Where the audio of each track lies, if it takes part.
    places: Vec<Option<usize>>,
    /// The same of each output. Their strips stand behind the tracks, which can be
    /// more or fewer in the mix that takes this over.
    outs: Vec<Option<usize>>,
    /// Of a bus what the inputs send there, of others what they play ahead of
    /// the fader.
    audio: Vec<Frame>,
    most: usize,
}
impl Feed {
    /// For these of the tracks that a graph is made of.
    pub(super) fn new(all: &[Track], tracks: &BTreeSet<usize>, most: usize) -> Self {
        let mut places = vec![None; all.len()];
        let mut outs = vec![None; crate::outputs::MOST_OUTPUTS];
        let there = tracks.iter().filter(|&&i| i < all.len());
        for (n, &i) in there.enumerate() {
            let place = match Address::of(i, &all[i]) {
                Address::Output(output) => outs.get_mut(output),
                Address::Track(i) => places.get_mut(i),
            };
            if let Some(place) = place {
                *place = Some(n);
            }
        }
        Self {
            places,
            outs,
            audio: vec![[0.; 2]; tracks.len() * most],
            most,
        }
    }
    pub(super) fn clear(&mut self) {
        self.audio.fill([0.; 2]);
    }
    fn place(&self, strip: Address) -> Option<usize> {
        match strip {
            Address::Track(i) => *self.places.get(i)?,
            Address::Output(i) => *self.outs.get(i)?,
        }
    }
    pub(super) fn part(
        &mut self,
        strip: Address,
        from: usize,
        count: usize,
    ) -> Option<&mut [Frame]> {
        let at = self.place(strip)? * self.most;
        let end = (from + count).min(self.most);
        self.audio.get_mut(at + from.min(end)..at + end)
    }
    fn read(&self, strip: Address, from: usize, count: usize) -> &[Frame] {
        let Some(n) = self.place(strip) else {
            return &[];
        };
        let end = (from + count).min(self.most);
        let own = n * self.most + from.min(end)..n * self.most + end;
        self.audio.get(own).unwrap_or(&[])
    }
    /// Multiplies each frame of the block by its own gain.
    pub fn scale(&mut self, gain: impl Fn(usize) -> f32) {
        if self.most == 0 {
            return;
        }
        for part in self.audio.chunks_mut(self.most) {
            for (n, x) in part.iter_mut().enumerate() {
                *x = x.map(|x| x * gain(n));
            }
        }
    }
}
/// Which strip this is, in any mix of the session.
#[derive(Clone, Copy)]
pub(super) enum Address {
    Track(usize),
    Output(usize),
}
impl Address {
    /// The strips that lead to the channels of a wide output are known by their places.
    fn of(i: usize, t: &Track) -> Self {
        let output = t.routing.exit.filter(|o| *o < crate::outputs::MOST_OUTPUTS);
        output.map_or(Self::Track(i), Self::Output)
    }
}
/// How live inputs come into a graph that was silent. They enter each bus along
/// with the first local audio, so all of them reach the output together.
#[derive(Clone, Copy)]
pub(super) struct Entry {
    /// Frames rendered since the silence.
    pub since: u64,
    pub length: usize,
}
impl Entry {
    /// Level after `n` more frames, where audio arrives `late` frames late.
    pub fn at(&self, n: usize, late: usize) -> f32 {
        let gone = (self.since + n as u64).saturating_sub(late as u64);
        gone.min(self.length as u64) as f32 / self.length as f32
    }
}
/// How a graph works together with that of live inputs.
pub(super) enum Link<'a> {
    None,
    /// Adds what these hold from this frame on.
    Take(&'a [&'a Feed], usize, Entry),
    /// Notes what goes to the buses and keys from this frame on. The buses
    /// themselves sound apart from the rest. What a player has for the keys
    /// comes along.
    Give(&'a mut Feed, usize, &'a mut [Frame], Option<&'a Feed>),
    /// Notes what the tracks in it play into keys from this frame on.
    Tap(&'a mut Feed, usize),
}
fn louder(peak: &mut Frame, x: Frame) {
    peak[0] = peak[0].max(x[0].abs());
    peak[1] = peak[1].max(x[1].abs());
}
// Separate contiguous slices let LLVM vectorize common static strips. Keep
// multiplication order identical to the automated route for exact bypass.
fn add(input: &[Frame], output: &mut [Frame], gain: Frame, send: f32) {
    for (src, dst) in input.iter().zip(output) {
        dst[0] += src[0] * gain[0] * send;
        dst[1] += src[1] * gain[1] * send;
    }
}

fn lay(input: &[Frame], output: &mut [Frame], spot: Option<[Frame; 2]>, gain: Frame, send: f32) {
    let Some(spot) = spot else {
        return add(input, output, gain, send);
    };
    for (src, dst) in input.iter().zip(output) {
        let x = place(*src, spot);
        dst[0] += x[0] * gain[0] * send;
        dst[1] += x[1] * gain[1] * send;
    }
}

/// Rendering runs past the end by the latency and the longest tail.
pub fn fits(end: u64, latency: usize, rate: u32) -> Result<()> {
    let extra = latency as u64 + (f64::from(rate) * MAX_TAIL) as u64;
    end.checked_add(extra).ok_or("timeline overflow")?;
    Ok(())
}

/// How sound comes to a track and goes on from it. The furthest way counts.
#[derive(Clone, Copy, Default)]
pub struct Passage {
    /// How late it gets there, ahead of the inserts.
    pub arrive: usize,
    /// How far offsets have it ahead of where it is on the timeline.
    pub ahead: i64,
    /// How much later offsets have it on the way out. All that a file is made of counts.
    pub pushed: i64,
}
pub fn arrivals(tracks: &[Track], rate: u32, off: bool) -> Result<Vec<Passage>> {
    let mut keys = 0;
    let plan = |(t, asleep): (&Track, bool)| match asleep {
        true => Ok(Plan::default()),
        false => Plan::new(&t.inserts, &t.name, rate, &mut keys),
    };
    let plans = tracks.iter().zip(crate::takes::asleep(tracks)).map(plan);
    let plans = plans.collect::<Result<Vec<_>>>()?;
    let lag = |(t, p): (&Track, &Plan)| Lag::of(t, p.latency, rate, off);
    let lags = tracks.iter().zip(&plans).map(lag).collect::<Vec<_>>();
    let mut edges = Vec::new();
    for (i, t) in tracks.iter().enumerate() {
        let buses = t.routing.sends.iter().map(|s| &s.bus);
        for bus in t.routing.output.iter().chain(buses) {
            let found = tracks
                .iter()
                .position(|t| t.routing.auxiliary && t.name == *bus);
            edges.extend(found.map(|to| (i, to, true)));
        }
        for (key, ..) in plans[i].keys.iter().filter(|_| !t.routing.raw_keys) {
            let found = tracks.iter().position(|t| t.answers_to(key));
            edges.extend(found.map(|from| (from, i, false)));
        }
    }
    let mut arrive = vec![0usize; tracks.len()];
    let plays = |t: &Track| t.midi.is_some() || t.recordings().next().is_some();
    let sounds = |t: &Track| (!t.routing.auxiliary && plays(t)).then_some(0);
    let mut ahead = tracks.iter().map(sounds).collect::<Vec<Option<i64>>>();
    let ends = |(t, l): (&Track, &Lag)| match t.routing.exact {
        true => Some(i64::MAX / 2),
        // What is noted at a strip is ahead of its own offset.
        false => (t.routing.output.is_none().then_some(l.offset)).max(t.routing.noted.map(|_| 0)),
    };
    let mut pushed = tracks.iter().zip(&lags).map(ends).collect::<Vec<_>>();
    for _ in 0..=tracks.len() {
        let mut settled = true;
        for &(from, to, heard) in &edges {
            // Frozen audio has its input already.
            let on = pushed[to].filter(|_| !heard || tracks[to].frozen.is_none());
            let on = on.map(|p| p + lags[from].offset);
            if !tracks[from].routing.exact && pushed[from] < on {
                (pushed[from], settled) = (on, false);
            }
            // A key input is not heard.
            let early = ahead[from].map(|a| a - lags[from].offset);
            if heard && ahead[to] < early {
                (ahead[to], settled) = (early, false);
            }
            let leaves = lags[from].leaves(arrive[from] + lags[from].told);
            let late = later(arrive[to], leaves);
            if arrive[to] < late {
                (arrive[to], settled) = (late, false);
            }
        }
        if settled {
            let all = arrive.into_iter().zip(ahead).zip(pushed);
            let all = all.map(|((arrive, ahead), pushed)| Passage {
                arrive,
                ahead: ahead.unwrap_or(0),
                pushed: pushed.unwrap_or(0),
            });
            return Ok(all.collect());
        }
    }
    Err("feedback cycle in auxiliary outputs, sends or key inputs".into())
}
/// How late these inserts are.
pub fn latency(inserts: &[plugins::Insert], name: &str, rate: u32) -> Result<usize> {
    Ok(Plan::new(inserts, name, rate, &mut 0)?.latency)
}

impl Session {
    pub(super) fn graph_timing(&self) -> Result<Timing> {
        let mut timing = Timing::default();
        let how = (self.sample_rate, self.grouping.uncompensated);
        Graph::assemble(
            &self.tracks,
            false,
            how,
            self.grouping.saturation,
            Some(0),
            &mut timing,
        )?;
        Ok(timing)
    }
}
impl crate::Player {
    /// Validate the shorter path on the control thread. The replacement
    /// warms for the whole mix delay, including this strip's master pad.
    pub fn aligned_scalar_path(&self, track: usize, input_delay: usize) -> bool {
        let Some(graph) = &self.graph else {
            return false;
        };
        let Some(node) = graph.nodes.get(track) else {
            return false;
        };
        let Some(pad) = &node.master else {
            return false;
        };
        self.repeat.is_none()
            && graph.latency > 0
            && graph.offsets.get(track) == Some(&0)
            && graph.late.get(track) == Some(&input_delay)
            && graph.waits.get(track) == Some(&pad.len())
            && input_delay.checked_add(pad.len()) == Some(graph.latency)
            && node.entry.is_empty()
            && node.edges.is_empty()
            && node.exit.is_none()
            && node.saturation.is_none()
    }
    /// Select a read-mode Trim on the longest path for transfer at entry.
    pub fn plan_trim_handoff(
        &mut self,
        old: &Arc<plugins::Live>,
        track: usize,
        slot: usize,
    ) -> bool {
        self.plan_padded_trim_handoff(old, track, slot, self.latency())
    }
    /// On the control thread, select one unchanged read-mode Trim. Both
    /// racks must read the same timeline before any final master pad.
    /// Callers must transfer the tick before this pad begins filling.
    pub fn plan_padded_trim_handoff(
        &mut self,
        old: &Arc<plugins::Live>,
        track: usize,
        slot: usize,
        delay: usize,
    ) -> bool {
        self.plan_trim_slots(track, delay, &[(slot, old.clone())])
    }

    /// Prepare all moving Trim inserts on one peer as one transfer. Do
    /// not install part of a plan if a later lane was manually replaced.
    pub fn plan_trim_slots(
        &mut self,
        track: usize,
        delay: usize,
        slots: &[(usize, Arc<plugins::Live>)],
    ) -> bool {
        if !matches!(slots.len(), 1 | 2)
            || !slots.is_sorted_by_key(|(slot, _)| *slot)
            || slots.len() == 2 && slots[0].0 == slots[1].0
            || !self.aligned_scalar_path(track, delay)
        {
            return false;
        }
        let Some(controls) = self.controls.get(track) else {
            return false;
        };
        if !slots.iter().all(|(slot, old)| {
            controls
                .get(*slot)
                .and_then(Option::as_ref)
                .is_some_and(|live| live.same_trim_automation(old, *slot, delay))
        }) {
            return false;
        }
        let Some(graph) = self.graph.as_mut() else {
            return false;
        };
        graph.trim_handoff = Some(TrimHandoff {
            track,
            slots: slots.to_vec(),
        });
        true
    }
    /// Remaining warm-up at the first valid Trim input. Zero means
    /// transfer at entry or no planned transfer.
    pub fn trim_handoff_pad(&self) -> usize {
        let Some(graph) = &self.graph else { return 0 };
        let Some(plan) = &graph.trim_handoff else {
            return 0;
        };
        graph.waits[plan.track]
    }
    /// Carry only the selected tick and smoothing state. Keep time rings
    /// separate and leave all owned references with their players.
    pub fn resume_trim_handoff(&mut self, old: &Self) {
        let (Some(graph), Some(prior)) = (&mut self.graph, &old.graph) else {
            return;
        };
        let Some(plan) = &graph.trim_handoff else {
            return;
        };
        let track = plan.track;
        let (Some(rack), Some(controls)) = (prior.racks.get(track), old.controls.get(track)) else {
            return;
        };
        // A queued player may have been replaced. Check every identity
        // before touching either insert.
        if prior.waits.get(track) != graph.waits.get(track)
            || prior.late.get(track) != graph.late.get(track)
            || !plan.slots.iter().all(|(slot, source)| {
                controls
                    .get(*slot)
                    .and_then(Option::as_ref)
                    .is_some_and(|live| Arc::ptr_eq(source, live))
            })
        {
            return;
        }
        for (slot, _) in &plan.slots {
            graph.racks[track].resume_trim(rack, *slot);
        }
    }
}
impl Graph {
    pub fn compile(
        tracks: &[Track],
        capture: bool,
        rate: u32,
        off: bool,
    ) -> Result<(Option<Self>, Controls)> {
        Self::with_saturation(tracks, capture, rate, off, Default::default())
    }
    pub fn with_saturation(
        tracks: &[Track],
        capture: bool,
        rate: u32,
        off: bool,
        master: crate::saturation::Master,
    ) -> Result<(Option<Self>, Controls)> {
        master.validate()?;
        let made = Self::assemble(
            tracks,
            capture,
            (rate, off),
            master,
            None,
            &mut Timing::default(),
        )?;
        Ok(made.ok_or("missing routing graph")?)
    }
    /// Whether these tracks can play up to this end, without the memory for it.
    pub fn check(tracks: &[Track], rate: u32, end: u64, off: bool) -> Result<()> {
        let told = &mut Timing::default();
        Self::assemble(
            tracks,
            false,
            (rate, off),
            Default::default(),
            Some(end),
            told,
        )
        .map(|_| ())
    }
    fn assemble(
        tracks: &[Track],
        capture: bool,
        (rate, off): (u32, bool),
        master: crate::saturation::Master,
        dry: Option<u64>,
        timing: &mut Timing,
    ) -> Result<Option<(Option<Self>, Controls)>> {
        let mut key_count = 0;
        let asleep = crate::takes::asleep(tracks);
        let slots = |t: &Track| {
            if t.routing.led_by.is_some() {
                t.wide_slots(rate).len()
            } else {
                t.inserts.len()
            }
        };
        let plan = |(t, asleep): (&Track, &bool)| {
            if *asleep {
                // It only has to be sound, for when the lane is chosen.
                Plan::new(&t.inserts[..slots(t)], &t.name, rate, &mut 0)?;
                return Ok(Plan::default());
            }
            Plan::new(&t.inserts[..slots(t)], &t.name, rate, &mut key_count)
        };
        let plans = tracks.iter().zip(&asleep).map(plan);
        let plans = plans.collect::<Result<Vec<_>>>()?;
        let lag = |(t, p): (&Track, &Plan)| Lag::of(t, p.latency, rate, off);
        let lags = tracks.iter().zip(&plans).map(lag).collect::<Vec<_>>();
        let moved = |l: &Lag| l.offset != 0 || l.printed > 0;
        let led = tracks
            .iter()
            .any(|t| t.routing.lead > 0 || t.routing.shift != 0);
        let saturated = tracks
            .iter()
            .zip(&asleep)
            .any(|(t, &asleep)| !asleep && master.active(t));
        let processed =
            saturated || plans.iter().any(|p| p.active) || lags.iter().any(moved) || led;
        let build = |arrive: &[usize]| {
            let mut keys = 0;
            let built = tracks
                .iter()
                .zip(arrive)
                .zip(&asleep)
                .map(|((t, &late), &asleep)| match asleep {
                    true => (Rack::default(), vec![None; t.inserts.len()]),
                    false => Rack::build(&t.inserts[..slots(t)], rate, &mut keys, late),
                });
            let (mut racks, mut live): (Vec<_>, Vec<_>) = built.unzip();
            for (i, t) in tracks.iter().enumerate() {
                if let Some(lead) = t.routing.led_by {
                    if slots(t) < t.inserts.len() {
                        racks[i].fold_into_front = Some(t.routing.fold);
                    }
                    live[i] = live[lead].clone();
                    racks[i].share(&live[lead]);
                }
                let lead = t.routing.led_by.unwrap_or(i);
                if tracks[lead].routing.wide.is_some() {
                    if i == lead {
                        let wide = t.wide_slots(rate).len();
                        if wide < t.inserts.len() {
                            // Missing and frozen slots have controls placeholders
                            // but no processors in the compact rack.
                            racks[i].wide_count = Some(live[i][..wide].iter().flatten().count());
                        }
                    }
                    let others = tracks.iter().enumerate();
                    let others = others.filter(|(_, t)| t.routing.led_by == Some(lead));
                    let before = others.clone().filter(|o| o.0 < i).count();
                    let own = before + usize::from(lead != i);
                    racks[i].link(others.count(), own);
                }
            }
            (racks, Controls::new(live))
        };
        let direct = !processed && tracks.iter().all(|t| t.routing.direct() && t.pan.is_none());
        if !capture && direct {
            if dry.is_some() {
                return Ok(None);
            }
            // Nothing here is processed, so this only lists absent controls.
            return Ok(Some((None, build(&vec![0; tracks.len()]).1)));
        }
        let mut names = BTreeMap::new();
        for (i, t) in tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.routing.auxiliary)
        {
            if !t.routing.frozen && (!t.clips.is_empty() || t.midi.is_some()) {
                return Err(format!("auxiliary {} cannot contain source regions", t.name).into());
            }
            if t.name.trim().is_empty()
                || t.name.trim() != t.name
                || t.name.eq_ignore_ascii_case("master")
                || names.insert(&t.name, i).is_some()
            {
                return Err(
                    format!("invalid, reserved or duplicate auxiliary name {:?}", t.name).into(),
                );
            }
        }
        let mut incoming = vec![0usize; tracks.len()];
        let mut nodes = Vec::with_capacity(tracks.len());
        let mut lanes = Lanes::default();
        let mut sends = 0;
        let mut exits = vec![];
        let mut leave = |output| {
            exits.push(crate::outputs::Exit {
                output,
                place: (0, true),
                audio: vec![],
                filled: 0,
            });
            exits.len() - 1
        };
        for t in tracks {
            let mut edges = Vec::new();
            let find = |name: &String| {
                let found = names.get(name).copied();
                found.ok_or_else(|| format!("unknown bus {name} on {}", t.name))
            };
            if let Some(name) = &t.routing.output {
                edges.push(Edge::new(find(name)?));
            }
            for send in &t.routing.sends {
                if !(0.0..=4.0).contains(&send.gain) {
                    return Err(format!("send level out of range on {}", t.name).into());
                }
                edges.push(Edge {
                    send: Some(sends),
                    pre: send.pre_fader,
                    placed: send.pan.is_some(),
                    wide: send.pan.is_some_and(|p| p.right.is_some()),
                    level: Path::from(lanes.gain(send.curve())?),
                    path: Path::from(
                        lanes.pan(&send.pan_points, send.pan.map_or(0., |p| p.center))?,
                    ),
                    ..Edge::new(find(&send.bus)?)
                });
                sends += 1;
            }
            for edge in &edges {
                incoming[edge.target] += 1;
            }
            let saturation = if dry.is_some() || !saturated || asleep[nodes.len()] {
                None
            } else {
                master.build(t, rate)
            };
            nodes.push(Node {
                saturation,
                sends: sends - t.routing.sends.len()..sends,
                auxiliary: t.routing.auxiliary && !t.routing.frozen,
                placed: t.pan.is_some(),
                behind: t.routing.behind,
                wide: t.pan.is_some_and(|p| p.right.is_some()),
                arrive: 0,
                over: 0.,
                offset: 0.,
                entry: Pad::new(0),
                prefix: Vec::new(),
                prefix_left: 0,
                level: Pad::new(0),
                path: Path::from(lanes.pan(&t.pan_points, t.pan.map_or(0., |p| p.center))?),
                gate: Path::from(lanes.gain(&t.routing.gate)?),
                master: t.routing.output.is_none().then(|| Pad::new(0)),
                exit: t.routing.exit.map(&mut leave),
                noted: t.routing.noted.map(|n| (leave(n), Pad::new(0))),
                shut: u64::MAX,
                edges,
                group: vec![],
                fold: t.routing.led_by.map(|_| t.routing.fold),
                read: Default::default(),
            });
        }
        let mut ahead = vec![0; key_count];
        let wanted = plans.iter().enumerate();
        let wanted = wanted.flat_map(|(i, p)| p.keys.iter().map(move |k| (i, k)));
        for (target, &(ref name, key, before)) in wanted {
            let own = tracks.iter().enumerate();
            let own = own.filter(|(_, t)| t.routing.exit.is_none());
            let mut found = own.filter(|(_, t)| t.answers_to(name));
            let (Some((source, _)), None) = (found.next(), found.next()) else {
                return Err(format!(
                    "key input {name:?} on {} needs exactly one track with that name",
                    tracks[target].name
                )
                .into());
            };
            if !tracks[target].routing.raw_keys {
                ahead[key] = before;
            }
            incoming[target] += 1;
            nodes[source].edges.push(Edge {
                pre: true,
                key: Some(key),
                bus: tracks[target].routing.auxiliary,
                ..Edge::new(target)
            });
        }
        // All strips of a wide bus run together, so each of them waits for the others.
        let lead = |i: usize| tracks[i].routing.led_by.unwrap_or(i);
        for (i, node) in nodes.iter_mut().enumerate() {
            let led = |n: &usize| tracks[*n].routing.led_by == Some(i);
            if tracks[i].routing.wide.is_some() {
                node.group = std::iter::once(i)
                    .chain((0..tracks.len()).filter(led))
                    .collect();
            }
        }
        for i in (0..tracks.len()).filter(|&i| lead(i) != i) {
            incoming[lead(i)] += std::mem::take(&mut incoming[i]);
        }
        // A stand-in goes right ahead of its bus, so that all others are still added
        // up in the same order.
        let place = |i: usize| match nodes[i].edges.first() {
            Some(bus) if tracks[i].routing.stand_in => (bus.target, 0, i),
            _ => (i, 1, i),
        };
        let first = (0..tracks.len()).filter(|&i| incoming[lead(i)] == 0);
        let mut ready: BTreeSet<_> = first.map(place).collect();
        let mut order = Vec::with_capacity(tracks.len());
        while let Some((.., i)) = ready.pop_first() {
            order.push(i);
            for edge in &nodes[i].edges {
                let target = lead(edge.target);
                incoming[target] -= 1;
                if incoming[target] == 0 {
                    ready.insert(place(target));
                    let group = nodes[target].group.iter().skip(1);
                    ready.extend(group.map(|n| place(*n)));
                }
            }
        }
        if order.len() != tracks.len() {
            return Err("feedback cycle in auxiliary outputs, sends or key inputs".into());
        }
        // What goes to a frozen auxiliary is in its audio already.
        for node in &mut nodes {
            node.edges
                .retain(|e| e.key.is_some() || !tracks[e.target].routing.frozen);
        }
        // Delay the early arrivals so parallel paths stay in phase.
        let mut arrive = vec![0usize; tracks.len()];
        if processed {
            let printed = arrive.iter_mut().zip(tracks);
            printed.for_each(|(a, t)| *a = t.routing.printed);
        }
        let mut late = vec![0usize; tracks.len()];
        for &i in &order {
            late[i] = arrive[i] + lags[i].told;
            for edge in &nodes[i].edges {
                if edge.key.is_none() || !tracks[edge.target].routing.raw_keys {
                    arrive[edge.target] = later(arrive[edge.target], lags[i].leaves(late[i]));
                }
            }
        }
        let leaves = lags.iter().zip(&late).map(|(l, &late)| l.leaves(late));
        let leaves = leaves.collect::<Vec<_>>();
        let latency = (0..nodes.len())
            .filter(|&i| nodes[i].master.is_some())
            .map(|i| later(0, leaves[i]))
            .chain(
                (0..nodes.len())
                    .filter(|&i| nodes[i].noted.is_some())
                    .map(|i| arrive[i]),
            )
            .max()
            .unwrap_or(0);
        // Disable only the extra alignment delay. Keep the edge itself for
        // signal delivery, feedback detection and processing order.
        let pad = |i: usize, e: &Edge| {
            if tracks[i].routing.raw_input || e.key.is_some() && tracks[e.target].routing.raw_keys {
                0
            } else {
                wait(arrive[e.target], leaves[i])
            }
        };
        let waits = leaves.iter().enumerate().map(|(i, &l)| {
            if tracks[i].routing.raw_input {
                0
            } else {
                wait(latency, l)
            }
        });
        let waits = waits.collect::<Vec<_>>();
        timing.system = latency;
        let held = |(i, n): (usize, &Node)| match n.edges.iter().find(|e| e.key.is_none()) {
            Some(e) if n.master.is_none() => pad(i, e),
            _ if n.master.is_none() => 0,
            _ => waits[i],
        };
        let held = nodes.iter().enumerate().map(held);
        let held = held.map(|held| Waits { own: 0, held });
        timing.tracks = held.collect();
        // Automation of a send counts from the audio that it comes with.
        let due = |i: usize, e: &Edge| late[i] + pad(i, e);
        // What frozen audio is read later by does not wait again.
        let enters = |i: usize, arrive: usize| {
            let own = &tracks[i].routing;
            if own.raw_input {
                0
            } else {
                wait(arrive + lags[i].printed - own.lead, own.shift)
            }
        };
        // Add up every delay line before allocating the first one.
        let mut frames = 0f64;
        for (i, node) in nodes.iter().enumerate() {
            if !node.auxiliary {
                frames += enters(i, arrive[i]) as f64;
            }
            if !tracks[i].gain_points.is_empty() {
                frames += late[i] as f64;
            }
            if node.master.is_some() {
                frames += waits[i] as f64;
            }
            if node.noted.is_some() {
                frames += (latency - arrive[i]) as f64;
            }
            if plans[i].fed {
                // Notes wait as long as the audio beside them.
                frames += (tracks[i].inserts.len() * late[i]) as f64;
            }
            // So do the numbers of the frames for what follows the tempo.
            frames += (plans[i].paced * late[i]) as f64;
            let lanes = node.edges.iter().map(|e| e.path.lane());
            let lanes = lanes
                .chain([node.path.lane(), node.gate.lane()])
                .filter(|l| !l.is_empty());
            frames += (lanes.count() * 2 * late[i]) as f64;
            let levels = node.edges.iter().filter(|e| !e.level.is_empty());
            frames += levels.map(|e| 2 * due(i, e)).sum::<usize>() as f64;
            for edge in &node.edges {
                let extra = edge.key.map_or(0, |k| ahead[k]);
                // A key has a second line, for what is played into it.
                let lines = 1 + usize::from(edge.key.is_some());
                frames += (lines * (pad(i, edge) + extra)) as f64;
            }
        }
        let lines = plans.iter().map(|p| p.bytes).sum::<f64>();
        let storage = lines + frames * size_of::<Frame>() as f64;
        plugins::check_storage(storage)?;
        if let Some(end) = dry {
            if processed {
                fits(end, latency, rate)?;
            }
            return Ok(None);
        }
        let (racks, controls) = build(&arrive);
        let widest = nodes.iter().map(|n| n.group.len()).max().unwrap_or(0);
        for (i, (node, &late)) in nodes.iter_mut().zip(&late).enumerate() {
            node.arrive = arrive[i];
            node.over = lags[i].over as f64 / f64::from(rate);
            node.offset = lags[i].offset as f64 / f64::from(rate);
            if !node.auxiliary {
                node.entry = Pad::new(enters(i, arrive[i]));
            }
            if !tracks[i].gain_points.is_empty() {
                node.level = Pad::new(node.faded(late));
            }
            if let Some(pad) = &mut node.master {
                *pad = Pad::new(waits[i]);
            }
            if let Some((_, pad)) = &mut node.noted {
                *pad = Pad::new(latency - arrive[i]);
            }
            node.path.delay(late);
            node.gate.delay(late);
            for edge in &mut node.edges {
                let wait = pad(i, edge);
                edge.due = late + wait;
                edge.level.delay(edge.due);
                edge.path.delay(late);
                let extra = edge.key.map_or(0, |k| ahead[k]);
                edge.pad = Pad::new(wait + extra);
                if edge.key.is_some() {
                    edge.played = Pad::new(wait + extra);
                }
            }
        }
        Ok(Some((
            Some(Self {
                direct_capture: capture && direct,
                processed,
                metered: false,
                shown: None,
                storage,
                roomy: false,
                latency,
                late,
                rate,
                waits,
                offsets: lags.iter().map(|l| l.offset).collect(),
                nodes,
                order,
                led: (tracks.iter().enumerate())
                    .filter_map(|(i, t)| Some([i, t.routing.led_by.or(t.routing.ear)?]))
                    .collect(),
                racks,
                trim_handoff: None,
                keys: vec![[[0.; 2]; TILE]; key_count],
                own: vec![[[0.; 2]; TILE]; key_count],
                buffers: vec![[[0.; 2]; TILE]; tracks.len()],
                gates: [1.; TILE],
                listen: None,
                spare: vec![[[0.; 2]; TILE]; widest],
                exits,
                addresses: (tracks.iter().enumerate())
                    .map(|(i, t)| Address::of(i, t))
                    .collect(),
                reach: vec![0.; tracks.len()],
                end: None,
            }),
            controls,
        )))
    }
    /// Read the controls of all plug-ins, for all of the next block.
    pub fn aim(&mut self) {
        for (rack, node) in self.racks.iter_mut().zip(&self.nodes) {
            if node.fold.is_none() {
                rack.aim();
            }
        }
        // One reading for all channels of a wide bus.
        for &[i, lead] in &self.led {
            let (before, after) = self.racks.split_at_mut(i);
            after[0].follow(&before[lead]);
        }
    }
    /// Has all channels of a wide bus take the levels of the one that leads them.
    pub fn align(&self, trims: &mut [Trims]) {
        for &[i, lead] in &self.led {
            trims[i] = trims[lead];
        }
    }
    /// Take what another graph of the same tracks has read.
    pub fn follow(&mut self, other: &Self) {
        for (rack, other) in self.racks.iter_mut().zip(&other.racks) {
            rack.follow(other);
        }
        for (node, other) in self.nodes.iter_mut().zip(&other.nodes) {
            // It may have more of them. Both are in the same order.
            let mut others = other.edges.iter().filter(|e| e.send.is_some()).peekable();
            for edge in node.edges.iter_mut().filter(|e| e.send.is_some()) {
                while others.next_if(|e| e.send < edge.send).is_some() {}
                if let Some(other) = others.peek().filter(|e| e.send == edge.send) {
                    edge.drawn = other.drawn;
                }
            }
        }
    }
    /// These are what is left of the sends of a mixer, by their numbers there.
    pub fn name_sends(&mut self, numbers: &[usize]) {
        for edge in self.nodes.iter_mut().flat_map(|n| &mut n.edges) {
            edge.send = edge.send.map(|n| numbers[n]);
        }
    }
    /// Has all sends go to these levels and places, at once without a `length`.
    pub fn draw(&mut self, length: Option<u32>, read: impl Fn(usize) -> Drawn) {
        let own = self.nodes.iter_mut().filter(|n| n.fold.is_none());
        for edge in own.flat_map(|n| &mut n.edges) {
            let Some(to) = edge.send.map(&read) else {
                continue;
            };
            let turned = std::mem::take(&mut edge.turned);
            match length.filter(|_| !turned) {
                None => edge.drawn = to.map(Trim::fixed),
                Some(length) => {
                    let all = edge.drawn.iter_mut().zip(to);
                    all.for_each(|(trim, to)| trim.retarget(to, length));
                }
            }
        }
        for &[i, lead] in &self.led {
            let (before, after) = self.nodes.split_at_mut(i);
            let sends = |n: &&Edge| n.send.is_some();
            let from = before[lead].edges.iter().filter(sends);
            let to = after[0].edges.iter_mut().filter(|e| e.send.is_some());
            for (to, from) in to.zip(from) {
                (to.drawn, to.turned) = (from.drawn, false);
            }
        }
    }
    /// A send is on its way to another level or place, or a strip from one pan
    /// to another.
    pub fn glides(&self) -> bool {
        let moves = |n: &Node| n.path.fades() || n.edges.iter().any(Edge::glides);
        self.nodes.iter().any(moves)
    }
    /// Whether this strip still changes from one pan to another.
    pub fn pans_over(&self, strip: usize) -> bool {
        self.nodes.get(strip).is_some_and(|n| n.path.fades())
    }
    /// Whether each strip has a pan of its own, and that has two sides.
    pub fn sides(&self) -> Vec<Option<bool>> {
        let sides = |n: &Node| n.placed.then_some(n.wide);
        self.nodes.iter().map(sides).collect()
    }
    /// See `Path::turn`.
    pub fn turn_pan(&mut self, strip: usize, new: &mut Lane, was: Option<[Frame; 2]>, start: u64) {
        if let Some(node) = self.nodes.get_mut(strip).filter(|n| n.placed) {
            node.path.turn(new, was, start);
        }
    }
    /// Whether key inputs still hear this strip change from one mute to another.
    pub fn gate_turns(&self, strip: usize) -> bool {
        self.nodes.get(strip).is_some_and(|n| n.gate.fades())
    }
    /// The same as `turn_pan` for the mute that key inputs hear. `was` is what
    /// the button let through.
    pub fn turn_gate(&mut self, strip: usize, new: &mut Lane, was: Option<f32>, start: u64) {
        if let Some(node) = self.nodes.get_mut(strip) {
            node.gate.turn(new, was.map(|on| [[on; 2]; 2]), start);
        }
    }
    /// How many sends each strip has, with those to frozen buses.
    pub fn counts(&self) -> Vec<usize> {
        self.nodes.iter().map(|n| n.sends.len()).collect()
    }
    /// All sends, with what `Curves::sends` has to know of them.
    pub fn tails(&self) -> Vec<Tail> {
        let nodes = self.nodes.iter().zip(&self.late).enumerate();
        let edges = nodes.flat_map(|(i, (n, &late))| {
            let edges = n.edges.iter().enumerate();
            edges.map(move |(k, e)| ([i, k], e, n.sends.start, late))
        });
        let tail = |(at, e, first, late): ([usize; 2], &Edge, usize, usize)| {
            Some(Tail {
                number: e.send?,
                at,
                place: e.send? - first,
                late: [e.due, late],
                wide: e.placed.then_some(e.wide),
            })
        };
        edges.filter_map(tail).collect()
    }
    /// Whether this send still changes from one curve or pan to another.
    pub fn send_turns(&self, [strip, place]: [usize; 2]) -> bool {
        let edge = self.nodes.get(strip).and_then(|n| n.edges.get(place));
        edge.is_some_and(|e| e.level.fades() || e.path.fades())
    }
    /// The same as `turn_pan` for the level and the pan of a send. What it was
    /// heard with until now fades out if anything is heard.
    pub fn turn_send(
        &mut self,
        [strip, place]: [usize; 2],
        new: &mut [Lane; 2],
        heard: bool,
        start: u64,
    ) {
        let node = self.nodes.get_mut(strip);
        let Some(edge) = node.and_then(|n| n.edges.get_mut(place)) else {
            return;
        };
        let [gain, left, right] = edge.drawn.each_ref().map(|t| t.at(0));
        let [level, path] = new;
        edge.level.turn(level, heard.then_some([gain; 2]), start);
        if edge.placed {
            edge.path.turn(path, heard.then_some([left, right]), start);
        }
        edge.turned = true;
    }
    /// Forgets the pans and the curves of sends that have faded by this time.
    pub fn settle(&mut self, clock: u64, length: usize) {
        for (node, &late) in self.nodes.iter_mut().zip(&self.late) {
            let edges = node.edges.iter_mut();
            let sends = edges.flat_map(|e| [(&mut e.level, e.due), (&mut e.path, late)]);
            let own = [(&mut node.path, late), (&mut node.gate, late)];
            for (path, late) in sends.chain(own) {
                if clock - path.start >= (late + length) as u64 {
                    path.settle();
                }
            }
        }
    }
    /// Nothing is left that could fade.
    pub fn rest_pans(&mut self) {
        for node in &mut self.nodes {
            let edges = node.edges.iter_mut();
            let sends = edges.flat_map(|e| [&mut e.level, &mut e.path]);
            let own = [&mut node.path, &mut node.gate];
            sends.chain(own).for_each(Path::settle);
        }
    }
    pub fn advance(&mut self, frames: usize) {
        let edges = self.nodes.iter_mut().flat_map(|n| &mut n.edges);
        for trim in edges.flat_map(|e| &mut e.drawn) {
            trim.advance(frames);
        }
    }
    /// Notes of each strip and the beats of the session.
    pub fn attach(&mut self, notes: &[Both], beats: &Cues) {
        for (rack, notes) in self.racks.iter_mut().zip(notes) {
            rack.attach(notes, beats);
        }
    }
    /// The tempo and the meter of the session.
    pub fn attach_tempo(&mut self, map: &Arc<plugins::Map>) {
        self.racks.iter_mut().for_each(|r| r.attach_tempo(map));
    }
    /// See `Rack::stand`.
    pub fn stand(&mut self, plays: bool, records: (u64, u64), cycle: Option<(u64, u64)>, at: u64) {
        let racks = self.racks.iter_mut();
        racks.for_each(|r| r.stand(plays, records, cycle, at));
    }
    /// See `Rack::place`.
    pub fn place(&mut self, frames: impl Iterator<Item = i64> + Clone) {
        let racks = self.racks.iter_mut();
        racks.for_each(|r| r.place(frames.clone()));
    }
    /// How each strip was prepared, and whether anything of these tracks gets
    /// there.
    pub fn shapes(&self, tracks: &[usize]) -> Vec<Shape> {
        let shape = |(node, rack): (&Node, &plugins::Rack)| Shape {
            kinds: rack.kinds(),
            entry: node.entry.len(),
            master: node.master.as_ref().map(Pad::len),
            lines: node.edges.iter().map(Line::of).collect(),
            reached: false,
        };
        let shapes = self.nodes.iter().zip(&self.racks).map(shape);
        let mut shapes = shapes.collect::<Vec<_>>();
        let mut next = tracks.to_vec();
        while let Some(i) = next.pop() {
            if !std::mem::replace(&mut shapes[i].reached, true) {
                next.extend(shapes[i].lines.iter().map(|l| l.target));
            }
        }
        shapes
    }
    /// See `Rack::share`.
    pub fn share(&mut self, strip: usize, controls: &[Option<Arc<plugins::Live>>]) {
        self.racks[strip].share(controls);
    }
    /// Goes on with what sounds on this strip of the other, and with what is
    /// under way in its delays, if they were found to be the same.
    pub fn trade(&mut self, other: &mut Self, strip: usize, lines: Option<&[(usize, usize)]>) {
        self.racks[strip].trade(&mut other.racks[strip]);
        std::mem::swap(
            &mut self.nodes[strip].saturation,
            &mut other.nodes[strip].saturation,
        );
        if let Some(lines) = lines {
            self.nodes[strip].trade(&mut other.nodes[strip], lines);
        }
    }
    /// Goes on with what a player plays into one key input.
    pub fn trade_key(&mut self, other: &mut Self, [own, its]: [(usize, usize); 2]) {
        let own = &mut self.nodes[own.0].edges[own.1];
        let its = &mut other.nodes[its.0].edges[its.1];
        std::mem::swap(&mut own.played, &mut its.played);
    }
    /// Something is played by hand on this strip.
    pub fn cue(&mut self, strip: usize, others: bool, act: plugins::Act) {
        self.racks[strip].cue(others, act);
    }
    pub fn hush(&mut self, strip: usize) {
        self.racks[strip].hush();
    }
    /// Any strip can get a curve while it plays.
    pub fn expect_curves(&mut self) -> Result<()> {
        let bare = |n: &Node| n.level.is_empty();
        let more = self.nodes.iter().zip(&self.late);
        let more = more.filter(|(n, _)| bare(n)).map(|(_, &late)| late);
        let mut more = more.sum::<usize>();
        if !std::mem::replace(&mut self.roomy, true) {
            // Two paths for each side, while one takes the place of the other.
            let placed = self.nodes.iter().zip(&self.late);
            more += placed
                .map(|(n, late)| usize::from(n.placed) * 4 * late)
                .sum::<usize>();
            // The same for the mutes that key inputs hear.
            let keyed = self.nodes.iter().zip(&self.late);
            let keyed = keyed.filter(|(n, _)| n.edges.iter().any(|e| e.key.is_some()));
            more += keyed.map(|(_, late)| 4 * late).sum::<usize>();
            // The same for the level and the pan of each send.
            let tails = self.tails();
            let each = |t: &Tail| 4 * (t.late[0] + t.wide.map_or(0, |_| t.late[1]));
            more += tails.iter().map(each).sum::<usize>();
        }
        self.storage += (more * size_of::<Frame>()) as f64;
        plugins::check_storage(self.storage)?;
        for (node, &late) in self.nodes.iter_mut().zip(&self.late) {
            if bare(node) {
                node.level = Pad::new(node.faded(late));
            }
        }
        Ok(())
    }
    /// This strip had no curve and gets one, so what is under way in its delay
    /// has to count as one that did nothing.
    pub fn fill(&mut self, strip: usize) {
        self.nodes[strip].level.fill([1.; 2]);
    }
    pub fn end_at(&mut self, frame: u64) {
        self.racks.iter_mut().for_each(|r| r.end_at(frame));
    }
    pub fn rest_at(&mut self, frame: u64) {
        self.racks.iter_mut().for_each(|r| r.rest_at(frame));
    }
    pub fn load(&mut self, strip: usize, files: impl Iterator<Item = Option<Arc<Vec<Frame>>>>) {
        self.racks[strip].load(files);
    }
    /// Why this must not go into a file, if so.
    pub fn failed(&self) -> Option<String> {
        self.racks.iter().find_map(Rack::failed)
    }
    pub fn fault(&self) -> Option<&str> {
        self.racks.iter().find_map(Rack::fault)
    }
    pub fn keeps_pace(&self) -> bool {
        self.racks.iter().any(Rack::keeps_pace)
    }
    pub fn rest(&mut self, on: bool) {
        self.racks.iter_mut().for_each(|r| r.rest(on));
    }
    /// Whether all plug-ins can be heard by now.
    pub fn ready(&self) -> bool {
        self.racks.iter().all(Rack::ready)
    }
    /// Whether a plug-in rings on for longer by now than was reckoned with.
    pub fn rings_longer(&self) -> bool {
        self.racks.iter().any(Rack::rings_longer)
    }
    /// Whether anything moves by itself in a plug-in.
    pub fn moves(&self) -> bool {
        self.racks.iter().any(Rack::moves)
    }
    /// Work out how long what moves by itself rings on behind this end, for a
    /// graph that has not played yet.
    pub fn foresee(&mut self, end: u64, rate: u32) {
        let racks = self.racks.iter_mut();
        racks.for_each(|r| r.foresee_keys(end, rate));
        self.ring(|_| true, |rack, more| rack.foresee(end, more, rate));
    }
    /// Notes from which frame on each strip, and each send by its number, lets
    /// nothing through any more. Not for the audio thread.
    pub fn see_shut(&mut self, strip: impl Fn(usize) -> u64, is_down: impl Fn(usize) -> bool) {
        for (i, node) in self.nodes.iter_mut().enumerate() {
            node.shut = strip(i);
            for edge in &mut node.edges {
                edge.shut = match edge.send {
                    Some(n) if is_down(n) => 0,
                    Some(_) => edge.level.silent_from(),
                    None => u64::MAX,
                };
            }
        }
    }
    /// Seconds of sound after the last source, limited for endless settings, in
    /// the outputs that count, by their numbers, and none for the master.
    /// With `shut` it leaves out what is silent from that frame on.
    pub fn tail(&mut self, counts: impl Fn(Option<usize>) -> bool, shut: Option<u64>) -> f64 {
        self.end = shut;
        self.ring(counts, |rack, more| more + rack.tail())
    }
    /// The longest way out, given what a rack makes of the seconds for which it
    /// still gets input. All racks are asked, also those that do not count.
    fn ring(
        &mut self,
        counts: impl Fn(Option<usize>) -> bool,
        mut through: impl FnMut(&mut Rack, f64) -> f64,
    ) -> f64 {
        self.reach.fill(0.);
        let mut longest = 0f64;
        // What came through before a fader closed still plays out behind it.
        let (end, rate) = (self.end, f64::from(self.rate));
        let admitted = |here: f64, shut: u64| match end.filter(|&end| shut <= end) {
            Some(end) => here.min(-((end - shut) as f64) / rate),
            None => here,
        };
        for &i in &self.order {
            let node = &self.nodes[i];
            let come = match node.behind {
                true => admitted(self.reach[i], node.shut),
                false => self.reach[i],
            };
            let (pre, post) = match &node.saturation {
                Some(s) if s.pre => (s.tail(), 0.),
                Some(s) => (0., s.tail()),
                None => (0., 0.),
            };
            let here = (through(&mut self.racks[i], come + pre) + post).min(MAX_TAIL);
            let here = here + node.over;
            let out = match node.behind {
                true => here,
                false => admitted(here, node.shut),
            };
            if node.master.is_some() && counts(node.exit.map(|n| self.exits[n].output)) {
                longest = longest.max(out + node.offset);
            }
            // Its own way can end here, where all it plays into is frozen.
            if (node.noted.as_ref()).is_some_and(|n| counts(Some(self.exits[n.0].output))) {
                longest = longest.max(self.reach[i]);
            }
            for edge in &self.nodes[i].edges {
                // A detector only carries sound while someone listens to it.
                if edge.key.is_some_and(|k| !self.racks[edge.target].hears(k)) {
                    continue;
                }
                // What goes ahead of the fader goes on beside it.
                let sent = if edge.pre || edge.key.is_some() {
                    here
                } else {
                    out
                };
                let sent = admitted(sent, edge.shut) + node.offset;
                self.reach[edge.target] = self.reach[edge.target].max(sent);
            }
        }
        longest
    }
    /// Plan-time access to the sound that preceded timeline zero.
    pub fn prefix(&mut self, track: usize, len: usize) -> Result<&mut [Frame]> {
        let node = &mut self.nodes[track];
        if len > node.entry.len() {
            return Err("frozen prefix exceeds input delay".into());
        }
        node.prefix.resize(len, [0.; 2]);
        node.prefix_left = node.entry.len();
        Ok(&mut node.prefix)
    }
    /// Silence every delay and envelope. The cost does not depend on delay length.
    /// What moves by itself starts out from this frame.
    pub fn reset(&mut self, frame: u64) {
        if !self.processed {
            return;
        }
        self.racks.iter_mut().for_each(|r| r.reset(frame));
        self.listen.iter_mut().for_each(|path| path.reset());
        for node in &mut self.nodes {
            if let Some(saturation) = &mut node.saturation {
                saturation.reset();
            }
            node.entry.reset();
            node.prefix_left = if frame == 0 && !node.prefix.is_empty() {
                node.entry.len()
            } else {
                0
            };
            node.level.reset();
            node.path.reset();
            node.gate.reset();
            if let Some(pad) = &mut node.master {
                pad.reset();
            }
            if let Some((_, pad)) = &mut node.noted {
                pad.reset();
            }
            for edge in &mut node.edges {
                edge.pad.reset();
                edge.played.reset();
                edge.level.reset();
                edge.path.reset();
            }
        }
    }
    pub fn master_inputs(&self) -> impl Iterator<Item = usize> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|&i| self.nodes[i].master.is_some() && self.nodes[i].exit.is_none())
    }
    pub fn clear(&mut self, len: usize) {
        for strip in &mut self.buffers {
            strip[..len].fill([0.; 2]);
        }
    }
    // Called only after a complete short source cycle in a single tile.
    // A source cannot receive bus audio, so its pre-fader sum is reusable.
    // Every return must be summed afresh as monitor trims advance.
    pub fn repeat_sources(&mut self, period: usize, len: usize) {
        for (node, strip) in self.nodes.iter().zip(&mut self.buffers) {
            if node.auxiliary {
                strip[..len].fill([0.; 2]);
            } else if period == 1 {
                let sample = strip[0];
                strip[..len].fill(sample);
            } else {
                let mut copied = period;
                while copied < len {
                    let n = copied.min(len - copied);
                    strip.copy_within(..n, copied);
                    copied += n;
                }
            }
        }
    }
    pub fn sum(
        &mut self,
        // These frames, and their place in what the exits hold.
        (out, first): (&mut [Frame], usize),
        timeline: std::ops::Range<u64>,
        offset: usize,
        (mixer, monitor): (&Mixer, Option<&[Trims]>),
        moving: Moving<'_>,
        mut link: Link<'_>,
    ) {
        let Self {
            listen,
            exits,
            addresses,
            spare,
            nodes,
            order,
            racks,
            keys: detectors,
            own: heard,
            buffers,
            metered,
            shown,
            late,
            gates,
            ..
        } = self;
        if let Link::Take(feeds, from, gain) = &link {
            for (i, node) in nodes.iter().enumerate().filter(|(_, n)| n.auxiliary) {
                for feed in feeds.iter() {
                    let sent = feed.read(addresses[i], *from, out.len());
                    for (n, (x, own)) in buffers[i].iter_mut().zip(sent).enumerate() {
                        let g = gain.at(n + 1, node.arrive);
                        *x = [x[0] + own[0] * g, x[1] + own[1] * g];
                    }
                }
            }
        }
        // At this point the strips hold local audio only.
        for (node, strip) in nodes.iter_mut().zip(buffers.iter_mut()) {
            if !node.entry.is_empty() {
                for x in &mut strip[..out.len()] {
                    *x = node.entry.step(*x);
                    if node.prefix_left > 0 {
                        if node.prefix_left <= node.prefix.len() {
                            *x = node.prefix[node.prefix.len() - node.prefix_left];
                        }
                        node.prefix_left -= 1;
                    }
                }
            }
        }
        if let Some(path) = listen {
            path.begin(out.len());
        }
        // Buses that a player can take over leave by a way of their own.
        let apart = matches!(link, Link::Give(..));
        for &i in order.iter() {
            let own = match &link {
                Link::Give(..) => &heard[..],
                _ => &[],
            };
            let mut note = |node: &mut Node, input: &[Frame]| {
                if let Some((n, pad)) = &mut node.noted {
                    let to = exits.get_mut(*n).and_then(|e| e.audio.get_mut(first..));
                    for (to, x) in to.unwrap_or_default().iter_mut().zip(input) {
                        *to = pad.step(*x);
                    }
                }
            };
            let from = (timeline.start, moving.places);
            let behind = nodes[i].behind;
            let fader = |n: usize, node: &mut Node, audio: &mut [Frame]| {
                let post = monitor.map_or_else(|| Trim::fixed(mixer.read(i)[0]), |m| m[i][0]);
                node.ride(n, audio, post, offset, (&timeline, &moving));
            };
            if nodes[i].group.is_empty() {
                // One that is led has run with its leader.
                if nodes[i].fold.is_none() {
                    note(&mut nodes[i], &buffers[i][..out.len()]);
                    if behind {
                        fader(i, &mut nodes[i], &mut buffers[i][..out.len()]);
                    }
                    // Wide groups below are buses or masters. Saturation belongs
                    // only to individual audio tracks.
                    let audio = &mut buffers[i][..out.len()];
                    let saturation = &mut nodes[i].saturation;
                    let mut change = 0.;
                    if let Some(s) = saturation
                        && s.pre
                    {
                        change = s.run(audio, *metered);
                    }
                    racks[i].run(audio, detectors, own, from);
                    if let Some(s) = saturation
                        && !s.pre
                    {
                        change = s.run(audio, *metered);
                    }
                    if *metered && saturation.is_some() {
                        let open = shown.as_ref().is_none_or(|s| s.strips[i]);
                        mixer.show_saturation(i, if open { change } else { 0. });
                    }
                }
            } else {
                let group = std::mem::take(&mut nodes[i].group);
                for &n in &group {
                    note(&mut nodes[n], &buffers[n][..out.len()]);
                    if behind {
                        fader(n, &mut nodes[n], &mut buffers[n][..out.len()]);
                    }
                }
                let sound = (&mut buffers[..], out.len());
                Rack::run_group(racks, &group, sound, spare, (detectors, own), from);
                nodes[i].group = group;
            }
            if monitor.is_none() && nodes[i].fold.is_none() {
                let read = mixer.read(i);
                nodes[i].read = read;
                for k in 1..nodes[i].group.len() {
                    let n = nodes[i].group[k];
                    nodes[n].read = read;
                }
            }
            let node = &mut nodes[i];
            let [mut before, mut after] = [[0.; 2]; 2];
            // Peaks tell only of what is heard.
            let (shown, auxiliary) = (shown.as_ref(), node.auxiliary);
            let told = |n: usize| match shown {
                None => 1.,
                Some(shown) if auxiliary => shown.buses[n],
                Some(shown) => f32::from(u8::from(shown.strips[i])),
            };
            if *metered {
                let strip = buffers[i][..out.len()].iter().enumerate();
                strip.for_each(|(n, x)| louder(&mut before, x.map(|x| x * told(n))));
            }
            // `open` holds the gate of sends ahead of the fader, and the fader
            // without the balance. Keys have a gate of their own.
            let [post, open, left, right, keyed] =
                monitor.map_or_else(|| node.read.map(Trim::fixed), |m| m[i]);
            // That fader has done its part.
            let (post, open) = match behind {
                true => (Trim::fixed([1.; 2]), Trim::fixed([1.; 2])),
                false => (post, open),
            };
            // One reading for all that listen to it, on either way.
            let gated = !node.gate.is_empty();
            let ear = listen.as_mut().filter(|_| node.exit.is_none());
            let mut ear = ear.and_then(|path| Some((path.wants(i)?, path)));
            let bus = apart && node.auxiliary;
            let come = Entry {
                since: moving.now.saturating_sub(node.gate.start),
                length: moving.length,
            };
            if gated {
                let round = (timeline.end - timeline.start) as usize;
                for (n, gate) in gates[..out.len()].iter_mut().enumerate() {
                    match moving.places {
                        Some(places) => node.gate.seek(places[n]),
                        None if n.is_multiple_of(round) => node.gate.seek(timeline.start),
                        None => {}
                    }
                    let share = match node.gate.fades() {
                        true => come.at(n + 1, late[i]),
                        false => 1.,
                    };
                    *gate = node.gate.gate(keyed.at(offset + n + 1)[0], share);
                }
            }
            // Faders, automation and pan of a resting strip are constant.
            let noted = match &mut link {
                Link::Give(feed, from, ..) if !node.auxiliary => {
                    feed.part(addresses[i], *from, out.len())
                }
                Link::Tap(feed, from) => feed.part(addresses[i], *from, out.len()),
                _ => None,
            };
            if let Some(to) = noted {
                // The button is in the gate already.
                let keyed = if gated { Trim::fixed([1.; 2]) } else { keyed };
                keys::tap(to, &buffers[i], keyed, offset);
                if gated {
                    let all = to.iter_mut().zip(&gates[..]);
                    all.for_each(|(x, gate)| *x = x.map(|x| x * gate));
                }
            }
            // Curves that others are taking the place of, with their faders.
            let fade = &moving.fades[i];
            let curve = if behind { &[][..] } else { &moving.curves[i] };
            let past = fade
                .was
                .filter(|_| !behind)
                .map(|was| {
                    let entry = Entry {
                        since: moving.now - fade.start,
                        length: moving.length,
                    };
                    (&fade.curve, was, entry)
                })
                .filter(|p| p.2.at(0, late[i]) < 1.);
            let still = [post, open, left, right, keyed];
            let still = !still.iter().any(Trim::active) && past.is_none();
            let aligned = node.master.as_ref().is_none_or(Pad::is_empty)
                && node
                    .edges
                    .iter()
                    .all(|e| e.key.is_none() && e.pad.is_empty() && !e.moves());
            if aligned && curve.is_empty() && node.path.is_empty() && still {
                let spot = node.placed.then(|| [left.at(0), right.at(0)]);
                if *metered {
                    let gain = post.at(0);
                    for (n, x) in buffers[i][..out.len()].iter().enumerate() {
                        let x = spot.map_or(*x, |spot| place(*x, spot));
                        let shown = told(n);
                        louder(&mut after, [0, 1].map(|ch| x[ch] * gain[ch] * shown));
                    }
                    mixer.meter(i, [before, after]);
                }
                if let Some((pre, path)) = &mut ear {
                    let gain = if *pre { [open.at(0)[0]; 2] } else { post.at(0) };
                    let spot = spot.filter(|_| !*pre);
                    for (n, x) in buffers[i][..out.len()].iter().enumerate() {
                        let x = spot.map_or(*x, |spot| place(*x, spot));
                        let x = [x[0] * gain[0], x[1] * gain[1]];
                        path.put(i, bus, n, node.fold.map_or(x, |spot| place(x, spot)));
                    }
                }
                if node.master.is_some() {
                    let own = match &mut link {
                        _ if node.exit.is_some() => {
                            let exit = node.exit.and_then(|n| exits.get_mut(n));
                            let to = exit.and_then(|e| e.audio.get_mut(first..first + out.len()));
                            to.unwrap_or_default()
                        }
                        Link::Give(_, _, buses, _) if node.auxiliary => &mut **buses,
                        _ => &mut *out,
                    };
                    lay(&buffers[i], own, spot, post.at(0), 1.);
                }
                for edge in &node.edges {
                    // A self-edge would have failed topological validation.
                    let (input, output) = if i < edge.target {
                        let (before, after) = buffers.split_at_mut(edge.target);
                        (&before[i], &mut after[0])
                    } else {
                        let (before, after) = buffers.split_at_mut(i);
                        (&after[0], &mut before[edge.target])
                    };
                    let [gate, fader] = open.at(0);
                    let gain = match (edge.pre, edge.placed) {
                        (true, _) => [gate; 2],
                        (_, true) => [fader; 2],
                        _ => post.at(0),
                    };
                    let spot = edge.place(0).or(spot.filter(|_| !edge.pre));
                    let drawn = edge.drawn[0].at(0)[0];
                    if *metered && let Some(send) = edge.send {
                        let mut peak = [0.; 2];
                        for (n, x) in input[..out.len()].iter().enumerate() {
                            let x = spot.map_or(*x, |spot| place(*x, spot));
                            let shown = told(n);
                            let sent = [0, 1].map(|ch| x[ch] * gain[ch] * drawn * shown);
                            louder(&mut peak, sent);
                        }
                        mixer.meter_send(send, peak);
                    }
                    lay(input, &mut output[..out.len()], spot, gain, drawn);
                    if let Link::Give(feed, from, ..) = &mut link
                        && !node.auxiliary
                        && let Some(sent) = feed.part(addresses[edge.target], *from, out.len())
                    {
                        lay(input, sent, spot, gain, drawn);
                    }
                }
                continue;
            }
            let from = |at| {
                let old = past.as_ref().map(|p| Curve::new(p.0, at));
                (Curve::new(curve, at), old)
            };
            let both = || from(timeline.start);
            // What enters the delay after the fade already belongs to the next
            // changeover, which finds the new curve in both places.
            let fades = |n: usize| past.is_some_and(|p| p.2.at(n, 0) < 1.);
            let sample = |(now, old): &mut (Curve<'_>, Option<Curve<'_>>), n: usize| {
                let now = now.sample();
                let old = old.as_mut().map_or(now, Curve::sample);
                [now, if fades(n) { old } else { now }]
            };
            let mut run = both();
            let period = (timeline.end - timeline.start) as usize;
            let held = (period == 1 && moving.places.is_none()).then(|| both().0.sample());
            let mut wrap = period;
            let panned = node.path.fades().then(|| Entry {
                since: moving.now - node.path.start,
                length: moving.length,
            });
            node.seek(timeline.start);
            for n in 0..out.len() {
                let src = buffers[i][n];
                if n > 0 && n.is_multiple_of(period) {
                    node.seek(timeline.start);
                }
                if let Some(places) = moving.places {
                    node.seek(places[n]);
                    run = from(places[n]);
                }
                let gain = post.at(offset + n + 1);
                let was = past.filter(|_| held.is_some() && fades(n));
                let was = was.map(|p| Curve::new(p.0, timeline.start).sample());
                let level = held.map(|now| [now, was.unwrap_or(now)]);
                let level = level.unwrap_or_else(|| {
                    if n == wrap {
                        run = both();
                        wrap += period;
                    }
                    sample(&mut run, n)
                });
                // Its delay holds nothing yet.
                let bare = curve.is_empty() && past.is_none();
                let [level, old] = match bare {
                    true => level,
                    false => node.level.hold(level),
                };
                let at = offset + n + 1;
                // How much of the new curve has come through.
                let share = past.map_or(1., |p| p.2.at(n + 1, late[i]));
                let over = |now: f32, was: f32| match share {
                    1. => now * level,
                    _ => now * level * share + was * old * (1. - share),
                };
                let set = match node.placed {
                    true => {
                        let share = panned.map_or(1., |p| p.at(n + 1, late[i]));
                        let live = [left.at(at), right.at(at)];
                        place(src, node.path.sample(live, share))
                    }
                    false => src,
                };
                let whole = past.map_or([gain, [0., open.at(at)[1]]], |p| p.1);
                let mixed = [0, 1].map(|ch| set[ch] * over(gain[ch], whole[0][ch]));
                let shown = told(n);
                louder(&mut after, mixed.map(|x| x * shown));
                if let Some((pre, path)) = &mut ear {
                    let gate = open.at(at)[0];
                    let x = if *pre { src.map(|x| x * gate) } else { mixed };
                    path.put(i, bus, n, node.fold.map_or(x, |spot| place(x, spot)));
                }
                if let Some(pad) = &mut node.master {
                    let mixed = pad.step(mixed);
                    let dst = match &mut link {
                        _ if node.exit.is_some() => {
                            let exit = node.exit.and_then(|n| exits.get_mut(n));
                            exit.and_then(|e| e.audio.get_mut(first + n))
                        }
                        Link::Give(_, _, buses, _) if node.auxiliary => Some(&mut buses[n]),
                        _ => Some(&mut out[n]),
                    };
                    if let Some(dst) = dst {
                        dst[0] += mixed[0];
                        dst[1] += mixed[1];
                    }
                }
                for edge in &mut node.edges {
                    // How much of a change of its own has come through.
                    let come = |path: &Path, late: usize| match path.fades() {
                        true => Entry {
                            since: moving.now - path.start,
                            length: moving.length,
                        }
                        .at(n + 1, late),
                        false => 1.,
                    };
                    let share = come(&edge.path, late[i]);
                    let spot = edge.place(at).map(|live| edge.path.sample(live, share));
                    let own = spot.map(|spot| place(src, spot));
                    let [gate, fader] = open.at(at);
                    let gate = match edge.key {
                        Some(_) if gated => gates[n],
                        Some(_) => keyed.at(at)[0],
                        None => gate,
                    };
                    let signal = if edge.pre {
                        own.unwrap_or(src).map(|x| x * gate)
                    } else {
                        own.map_or(mixed, |x| x.map(|x| x * over(fader, whole[1][1])))
                    };
                    let mut signal = signal;
                    if let Link::Take(feeds, from, gain) = &link
                        && edge.key.is_some()
                        && !node.auxiliary
                    {
                        // What it plays live. A bus has that in it already.
                        let g = gain.at(n + 1, late[i]);
                        let taps = feeds
                            .iter()
                            .filter_map(|f| f.read(addresses[i], from + n, 1).first());
                        for tap in taps {
                            signal = [signal[0] + tap[0] * g, signal[1] + tap[1] * g];
                        }
                    }
                    let mut signal = edge.pad.step(signal);
                    if let Some(key) = edge.key {
                        if let Link::Give(_, from, _, played) = &link {
                            let x = played.and_then(|p| p.read(addresses[i], from + n, 1).first());
                            // It goes on moving while nothing plays.
                            let x = edge.played.step(x.copied().unwrap_or_default());
                            let both = [signal[0] + x[0], signal[1] + x[1]];
                            // What a bus lets one listen to of a played key is in
                            // what the player notes for that bus.
                            heard[key][n] = if edge.bus { signal } else { both };
                            signal = both;
                        }
                        detectors[key][n] = signal;
                        continue;
                    }
                    let to = &mut buffers[edge.target][n];
                    let gain = edge.drawn[0].at(at)[0];
                    let share = come(&edge.level, edge.due);
                    let level = edge.level.level(gain, share);
                    let sent = signal.map(|x| x * level[0] * level[1]);
                    if *metered {
                        louder(&mut edge.peak, sent.map(|x| x * shown));
                    }
                    to[0] += sent[0];
                    to[1] += sent[1];
                    if let Link::Give(feed, from, ..) = &mut link
                        && !node.auxiliary
                        && let Some([to]) = feed.part(addresses[edge.target], *from + n, 1)
                    {
                        to[0] += sent[0];
                        to[1] += sent[1];
                    }
                }
            }
            for edge in &mut node.edges {
                let peak = std::mem::take(&mut edge.peak);
                if *metered && let Some(send) = edge.send {
                    mixer.meter_send(send, peak);
                }
            }
            if *metered {
                mixer.meter(i, [before, after]);
            }
        }
        if let Some(path) = listen {
            if let Some(n) = path.exit {
                let exit = exits.get_mut(n);
                let to = exit.and_then(|e| e.audio.get_mut(first..first + out.len()));
                path.end(to.unwrap_or_default(), None);
                for n in &path.rest {
                    let to = exits.get_mut(*n).and_then(|e| e.audio.get_mut(first..));
                    let to = to.unwrap_or_default().iter_mut().take(out.len());
                    to.zip(&path.dry)
                        .for_each(|(x, dry)| *x = x.map(|x| x * dry));
                }
            } else {
                let buses = match link {
                    Link::Give(_, _, buses, _) => Some(buses),
                    _ => None,
                };
                path.end(out, buses);
            }
        }
    }
}
