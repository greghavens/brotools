//! Feed-forward stereo graph. All storage and scheduling are prepared before playback.
use super::{
    Frame, GainPoint, Mixer, Result, Track,
    automation::{Curve, Trim},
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
    pub auxiliary: bool,
    /// None is the stereo master. Other names address unique auxiliary tracks.
    pub output: Option<String>,
    pub sends: Vec<Send>,
}
impl Routing {
    pub fn direct(&self) -> bool {
        !self.auxiliary && self.output.is_none() && self.sends.is_empty()
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    pub bus: String,
    pub gain: f32,
    pub pre_fader: bool,
}
impl Track {
    pub fn auxiliary(name: String) -> Self {
        Self {
            take: None,
            name,
            gain: 1.,
            balance: 0.,
            mute: false,
            midi: None,
            gain_points: Default::default(),
            clips: vec![],
            routing: Routing {
                auxiliary: true,
                ..Default::default()
            },
        }
    }
}
struct Edge {
    target: usize,
    gain: f32,
    pre: bool,
}
struct Node {
    auxiliary: bool,
    master: bool,
    edges: Vec<Edge>,
}
pub(super) struct Graph {
    pub direct_capture: bool,
    nodes: Vec<Node>,
    order: Vec<usize>,
    pub buffers: Vec<[Frame; TILE]>,
}
// Separate contiguous slices let LLVM vectorize common static strips. Keep
// multiplication order identical to the automated route for exact bypass.
fn add(input: &[Frame], output: &mut [Frame], gain: Frame, send: f32) {
    for (src, dst) in input.iter().zip(output) {
        dst[0] += src[0] * gain[0] * send;
        dst[1] += src[1] * gain[1] * send;
    }
}

impl Graph {
    pub fn compile(tracks: &[Track], capture: bool) -> Result<Option<Self>> {
        if !capture && tracks.iter().all(|t| t.routing.direct()) {
            return Ok(None);
        }
        let mut names = BTreeMap::new();
        for (i, t) in tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.routing.auxiliary)
        {
            if !t.clips.is_empty() || t.midi.is_some() {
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
        for t in tracks {
            let mut edges = Vec::new();
            let mut connect = |name: &String, gain: f32, pre: bool| -> Result<()> {
                let &target = names
                    .get(name)
                    .ok_or_else(|| format!("unknown bus {name} on {}", t.name))?;
                if !(0.0..=4.0).contains(&gain) {
                    return Err(format!("send level out of range on {}", t.name).into());
                }
                incoming[target] += 1;
                edges.push(Edge { target, gain, pre });
                Ok(())
            };
            if let Some(name) = &t.routing.output {
                connect(name, 1., false)?;
            }
            for send in &t.routing.sends {
                connect(&send.bus, send.gain, send.pre_fader)?;
            }
            nodes.push(Node {
                auxiliary: t.routing.auxiliary,
                master: t.routing.output.is_none(),
                edges,
            });
        }
        let mut ready: BTreeSet<_> = (0..tracks.len()).filter(|&i| incoming[i] == 0).collect();
        let mut order = Vec::with_capacity(tracks.len());
        while let Some(i) = ready.pop_first() {
            order.push(i);
            for edge in &nodes[i].edges {
                incoming[edge.target] -= 1;
                if incoming[edge.target] == 0 {
                    ready.insert(edge.target);
                }
            }
        }
        if order.len() != tracks.len() {
            return Err("feedback cycle in auxiliary outputs or sends".into());
        }
        Ok(Some(Self {
            direct_capture: capture && tracks.iter().all(|t| t.routing.direct()),
            nodes,
            order,
            buffers: vec![[[0.; 2]; TILE]; tracks.len()],
        }))
    }
    pub fn master_inputs(&self) -> impl Iterator<Item = usize> + '_ {
        self.order.iter().copied().filter(|&i| self.nodes[i].master)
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
        out: &mut [Frame],
        timeline: std::ops::Range<u64>,
        offset: usize,
        mixer: &Mixer,
        monitor: Option<&[[Trim; 2]]>,
        curves: &[Arc<[GainPoint]>],
    ) {
        for &i in &self.order {
            let node = &self.nodes[i];
            let [post, pre] = monitor.map_or_else(|| mixer.read(i).map(Trim::fixed), |m| m[i]);
            if curves[i].is_empty() && !post.active() && !pre.active() {
                if node.master {
                    add(&self.buffers[i], out, post.at(0), 1.);
                }
                for edge in &node.edges {
                    // A self-edge would have failed topological validation.
                    let (input, output) = if i < edge.target {
                        let (before, after) = self.buffers.split_at_mut(edge.target);
                        (&before[i], &mut after[0])
                    } else {
                        let (before, after) = self.buffers.split_at_mut(i);
                        (&after[0], &mut before[edge.target])
                    };
                    let gain = if edge.pre { pre.at(0) } else { post.at(0) };
                    add(input, &mut output[..out.len()], gain, edge.gain);
                }
                continue;
            }
            let mut curve = Curve::new(&curves[i], timeline.start);
            let period = (timeline.end - timeline.start) as usize;
            let held = (period == 1).then(|| curve.sample());
            let mut wrap = period;
            for (n, dst) in out.iter_mut().enumerate() {
                let src = self.buffers[i][n];
                let gain = post.at(offset + n + 1);
                let level = held.unwrap_or_else(|| {
                    if n == wrap {
                        curve = Curve::new(&curves[i], timeline.start);
                        wrap += period;
                    }
                    curve.sample()
                });
                let mixed = [src[0] * gain[0] * level, src[1] * gain[1] * level];
                if node.master {
                    dst[0] += mixed[0];
                    dst[1] += mixed[1];
                }
                for edge in &node.edges {
                    let signal = if edge.pre {
                        let gate = pre.at(offset + n + 1)[0];
                        [src[0] * gate, src[1] * gate]
                    } else {
                        mixed
                    };
                    let to = &mut self.buffers[edge.target][n];
                    to[0] += signal[0] * edge.gain;
                    to[1] += signal[1] * edge.gain;
                }
            }
        }
    }
}
