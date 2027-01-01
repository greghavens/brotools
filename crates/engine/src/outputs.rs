//! Outputs beside the stereo master, such as the headphones of a musician. Tracks
//! and sends reach them by name, as they do a bus.
use super::{routing::Graph, *};
use std::{borrow::Cow, collections::BTreeSet};

/// Most of them in one session.
pub const MOST_OUTPUTS: usize = 64;

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HardwareOutput {
    /// Shares its names with the buses.
    pub name: String,
    /// The first channel of the device, counted from zero.
    pub first: u16,
    /// It has the next channel too. Otherwise it plays the average of both sides.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub stereo: bool,
    /// It has this many more channels, and all that plays into it stands among them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wide: Option<surround::Layout>,
    /// Its device has all of those channels. Otherwise it plays on two.
    #[serde(skip)]
    pub apart: bool,
}
fn yes() -> bool {
    true
}
fn is_yes(on: &bool) -> bool {
    *on
}
impl Session {
    /// Which outputs tracks play into. Inactive ones play nowhere.
    pub(super) fn reached(&self) -> BTreeSet<usize> {
        if self.outputs.is_empty() {
            return BTreeSet::new();
        }
        let active = self.tracks.iter().enumerate();
        let active = active.filter(|(i, _)| self.is_active(*i));
        let names = active.flat_map(|(_, t)| {
            let sends = t.routing.sends.iter().map(|s| &s.bus);
            t.routing.output.iter().chain(sends)
        });
        let names = names.collect::<BTreeSet<_>>();
        let all = self.outputs.iter().enumerate();
        all.filter(|(_, o)| names.contains(&o.name))
            .map(|(i, _)| i)
            .collect()
    }
    /// The same tracks, and behind them a strip for each output that is reached, or that
    /// soloed tracks can play into.
    pub(super) fn with_outputs<'a>(doc: Cow<'a, Self>) -> Cow<'a, Self> {
        let routing = || doc.tracks.iter().map(|t| &t.routing);
        let there = routing().any(|r| r.exit.is_some() || r.led_by.is_some());
        let buses = routing().enumerate();
        let buses = buses.filter_map(|(i, r)| Some((i, r.wide?)));
        let buses = buses.collect::<Vec<_>>();
        let pairs = routing().enumerate();
        let pairs = pairs.filter_map(|(i, r)| Some((i, r.pair?)));
        let pairs = pairs.collect::<Vec<_>>();
        let mut reached = doc.reached();
        reached.extend(doc.grouping.listen.output(&doc.outputs));
        if there || reached.is_empty() && buses.is_empty() && pairs.is_empty() {
            return doc;
        }
        let mut doc = doc.into_owned();
        let count = doc.tracks.len();
        let (mut wide, mut ways) = (BTreeMap::new(), Vec::new());
        for (i, pair) in pairs {
            ways.extend(doc.leave_pair(i, pair));
        }
        for &(i, _) in &buses {
            let name = &doc.tracks[i].name;
            let mut keys = doc.tracks.iter().flat_map(|t| &t.inserts);
            // With several by this name, whoever plays it says so.
            let all = doc.tracks[..count].iter().filter(|t| t.answers_to(name));
            if all.count() == 1 && keys.any(|insert| insert.key.as_ref() == Some(name)) {
                doc.lend_ear(i);
            }
        }
        for &(i, layout) in &buses {
            let (pairs, leave) = doc.widen_bus(i, layout);
            ways.extend(leave);
            wide.insert(doc.tracks[i].name.clone(), (layout, pairs));
        }
        for (i, layout) in buses {
            let name = doc.tracks[i].name.clone();
            doc.gather(&name, layout, &wide[&name].1, count);
        }
        for i in reached {
            if let Some(layout) = doc.outputs[i].wide {
                let pairs = doc.widen_output(i, layout, count);
                wide.insert(doc.outputs[i].name.clone(), (layout, pairs));
                continue;
            }
            let mut strip = Track::auxiliary(doc.outputs[i].name.clone());
            strip.routing.exit = Some(i);
            doc.tracks.push(strip);
        }
        for way in ways {
            doc.connect(way, &wide);
        }
        Cow::Owned(doc)
    }
    pub(super) fn check_outputs(&self) -> Result<()> {
        if self.outputs.len() > MOST_OUTPUTS {
            return Err("too many outputs".into());
        }
        let mut names = BTreeSet::new();
        for o in &self.outputs {
            let bus = |t: &Track| t.routing.auxiliary && t.routing.exit.is_none();
            let taken = self.tracks.iter().any(|t| bus(t) && t.name == o.name);
            let odd = o.name.is_empty()
                || o.name.trim() != o.name
                || o.name.eq_ignore_ascii_case("master");
            let last = o.wide.map_or(1, |w| w.speakers().len() as u16 - 1);
            if odd || taken || o.first.checked_add(last).is_none() || !names.insert(&o.name) {
                return Err(format!("invalid or taken output name {:?}", o.name).into());
            }
        }
        Ok(())
    }
    /// Give the session these outputs. Each comes with the place of the one it was
    /// before. What went to one that is gone stops there: sends are taken away, and
    /// tracks play into the master again.
    pub fn set_outputs(&mut self, new: Vec<(Option<usize>, HardwareOutput)>) -> Result<()> {
        let mut known = BTreeSet::new();
        let mut before = new.iter().filter_map(|(was, _)| *was);
        if before.any(|i| i >= self.outputs.len() || !known.insert(i)) {
            return Err("an output is unknown or named twice".into());
        }
        self.staged(|doc| {
            let old = std::mem::take(&mut doc.outputs);
            let names = old.iter().enumerate();
            let names = names.map(|(i, o)| (o.name.clone(), names_of(&new, i)));
            let names = names.collect::<BTreeMap<_, _>>();
            for t in &mut doc.tracks {
                if let Some(to) = t.routing.output.as_ref().and_then(|o| names.get(o)) {
                    t.routing.output = to.clone();
                }
                // It follows its own output, or ends with it.
                if let Some(master) = &mut t.routing.master
                    && let MasterPath::To(name) = &master.path
                    && let Some(to) = names.get(name)
                {
                    master.path = to.clone().map_or(MasterPath::Nothing, MasterPath::To);
                }
                t.keep_sends(|s| names.get(&s.bus).is_none_or(Option::is_some));
                for s in &mut t.routing.sends {
                    if let Some(Some(to)) = names.get(&s.bus) {
                        s.bus.clone_from(to);
                    }
                }
            }
            for path in [&mut doc.grouping.listen.path, &mut doc.grouping.audition] {
                if let Some(to) = path.as_ref().and_then(|p| names.get(p)) {
                    path.clone_from(to);
                }
            }
            doc.outputs = new.iter().map(|(_, o)| o.clone()).collect();
            doc.check_mix()
        })
    }
}
fn names_of(new: &[(Option<usize>, HardwareOutput)], i: usize) -> Option<String> {
    let now = new.iter().find(|(was, _)| *was == Some(i));
    now.map(|(_, o)| o.name.clone())
}
/// What one output plays in a block.
pub(super) struct Exit {
    pub output: usize,
    /// Its first channel, and whether it has the next one.
    pub place: (u16, bool),
    pub audio: Vec<Frame>,
    /// How many frames the last block had.
    pub filled: usize,
}
impl Graph {
    /// Gives soloed tracks a path of their own, if the session has one. On the control
    /// thread.
    pub(super) fn listen_to(
        &mut self,
        how: &Listen,
        all: &[HardwareOutput],
        rate: u32,
    ) -> Result<()> {
        let output = how.output(all);
        // One that is wider plays it on its front pair, or folded down.
        let wide = |i: &usize| all.get(*i).is_some_and(|o| o.wide.is_some() && o.apart);
        let apart = output.filter(wide);
        let output = apart.map(|i| i + surround::PAIRS).or(output);
        let exit = self.exits.iter().position(|e| Some(e.output) == output);
        if exit.is_some() || how.path.as_deref() == Some(Listen::MASTER) {
            let mut path = listen::Path::new(exit, &self.waits, rate)?;
            let all = self.exits.iter().enumerate();
            let rest = all.filter(|(n, e)| Some(*n) != exit && surround::is_part(e.output, apart));
            path.rest = rest.map(|(n, _)| n).collect();
            self.listen = Some(Box::new(path));
        }
        Ok(())
    }
    pub(super) fn place_outputs(&mut self, all: &[HardwareOutput]) {
        for exit in &mut self.exits {
            exit.place = surround::place(exit.output, all);
        }
    }
}
impl Player {
    /// Keep what plays into outputs beside the master, for blocks of up to `most`
    /// frames. Otherwise it is not heard. Call on the control thread.
    pub fn open_outputs(&mut self, most: usize) {
        if let Some(graph) = &mut self.graph {
            for exit in &mut graph.exits {
                exit.audio = vec![[0.; 2]; most];
                exit.filled = 0;
            }
        }
    }
    /// Make them ready for a block of this many frames.
    pub(super) fn clear_outputs(&mut self, count: usize) {
        for exit in self.graph.iter_mut().flat_map(|g| &mut g.exits) {
            exit.filled = count.min(exit.audio.len());
            exit.audio[..exit.filled].fill([0.; 2]);
        }
    }
    /// The outputs that something plays into, by their places in the session, with
    /// the first `count` frames of the last block.
    pub fn outputs(&self, count: usize) -> impl Iterator<Item = (usize, &[Frame])> {
        let exits = self.graph.iter().flat_map(|g| &g.exits);
        exits.filter_map(move |e| Some((e.output, e.audio[..e.filled].get(..count)?)))
    }
    /// The same with the first channel of each, and whether it has the next one,
    /// and all of the last block.
    pub fn placed(&self) -> impl Iterator<Item = (usize, (u16, bool), &[Frame])> {
        let exits = self.graph.iter().flat_map(|g| &g.exits);
        exits.map(|e| (e.output, e.place, &e.audio[..e.filled]))
    }
    /// The audio of those, in the same order.
    pub fn placed_mut(&mut self) -> impl Iterator<Item = &mut [Frame]> {
        let exits = self.graph.iter_mut().flat_map(|g| &mut g.exits);
        exits.map(|e| &mut e.audio[..e.filled])
    }
    /// This many frames in which nothing is rendered.
    pub fn rest_outputs(&mut self, count: usize) {
        self.clear_outputs(count);
    }
}
