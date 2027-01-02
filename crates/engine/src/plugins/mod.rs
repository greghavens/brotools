//! Track inserts. Processors are original designs identified by a Bro Tools id.
//! A compatibility identity records which PTX plug-in an insert stands for.
mod beats;
mod catalog;
mod channels;
pub mod downmix;
mod dynamics;
mod eq;
mod feed;
mod filter;
mod foreign;
mod harmonic;
pub(crate) use harmonic::Warmth;
mod impulse;
mod level;
pub mod master_meter;
mod motion;
mod moves;
mod notes;
mod outside;
mod pedals;
mod room;
mod space;
mod synth;
mod tempo;
mod tools;
mod tuner;
mod vintage;
use super::{Frame, Result, routing::TILE};
pub(crate) use beats::sequenced;
pub use beats::{CHOICE, PATTERNS, Row, STEPS, Sequence};
use catalog::PLAIN;
pub use catalog::{CATALOG, Param, Role, Spec, for_identity, spec};
/// Four-byte manufacturer codes in PTX plug-in records. Both cases occur on disk.
pub const PTX_MAKER: &str = match str::from_utf8(&0x4156_4944_u32.to_be_bytes()) {
    Ok(id) => id,
    Err(_) => panic!("invalid manufacturer code"),
};
pub const PTX_MAKER_MIXED: &str = match str::from_utf8(&0x4176_6964_u32.to_be_bytes()) {
    Ok(id) => id,
    Err(_) => panic!("invalid manufacturer code"),
};
pub use channels::{Act, BEND, Channels, Key, MIDDLE, PRESSURE, SET};
pub use feed::RELEASE;
pub(super) use feed::{Both, Cues, beats, cues};
use feed::{Feed, NONE, Times};
pub use foreign::{Control, Foreign, Settings, State, Values, at as value_at};
use moves::Lines;
pub use moves::{BYPASS, Paths};
pub use notes::TOGETHER;
pub(super) use notes::{ROOM, Touch, perform};
pub use outside::{Absent, Host, Hosted, Hosts, Outside, Place, Use};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ops::RangeInclusive,
    sync::{
        Arc,
        atomic::{
            AtomicBool, AtomicU32,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
};
pub(super) use tempo::{Map, Meter, Stretch};
pub use tempo::{Now, Spot};

pub const MAX_INSERTS: usize = 10;

pub(super) fn clip_strip(rate: u32, settings: &super::ClipEffects) -> impl FnMut(&mut [Frame]) {
    let mut processor = dynamics::Strip::new(f64::from(rate));
    let values = super::ClipEffects::parameters()
        .iter()
        .map(|p| settings.value(p))
        .collect::<Vec<_>>();
    processor.set(&values);
    move |frames| {
        for block in frames.chunks_mut(TILE) {
            processor.run(block, None);
        }
    }
}

/// The plug-in a foreign session asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub name: String,
    pub manufacturer: String,
    pub product: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub variant: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bundle: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Impulse {
    pub media: std::path::PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Insert {
    /// Catalog id. Empty when nothing stands in for the original yet.
    pub plugin: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bypass: bool,
    /// Only values that differ from the default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, f32>,
    /// Controls that move over time, by their ids.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moves: Paths,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub suspended: std::collections::BTreeSet<String>,
    /// No automation mode writes its controls.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub safe: bool,
    /// Track whose signal drives the detector, or goes to the key input of a plug-in of
    /// somebody else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Sound file a convolution plays through, relative to the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impulse: Option<Impulse>,
    /// The patterns of the drum machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<Box<Sequence>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<Identity>,
    /// Original settings, kept byte for byte in hexadecimal until understood.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_state: Option<String>,
    /// A plug-in of somebody else. Without `outside` it stays in place and passes
    /// audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreign: Option<Foreign>,
    /// The path in I/O Setup to equipment outside that stands here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware: Option<String>,
    /// Plays it in place of a plug-in of the catalog. A session with one cannot
    /// be written yet, as it would come back without it.
    #[serde(
        skip_deserializing,
        skip_serializing_if = "Option::is_none",
        serialize_with = "outside::refuse"
    )]
    pub outside: Option<Hosted>,
}
impl Insert {
    pub(super) fn spec(&self) -> Option<&'static Spec> {
        match self.outside {
            Some(_) => Some(&outside::OUTSIDE),
            None => spec(&self.plugin),
        }
    }
    /// Frames of delay this insert adds, known without building it.
    fn latency(&self, spec: &Spec, rate: u32) -> usize {
        if let Some(outside) = &self.outside {
            return outside.0.latency();
        }
        (spec.late)(f64::from(rate), &self.values(spec))
    }
    fn values(&self, spec: &Spec) -> Vec<f32> {
        if self.outside.is_some() {
            // Where they stand between their least and their most, if anybody knows.
            let own = self.others().into_iter();
            let own = own.map(|id| self.resting(&id.to_string()));
            return own.map(|spot| spot.unwrap_or(f32::NAN)).collect();
        }
        spec.params.iter().map(|p| self.value(p)).collect()
    }
    /// Whether both are the same but for Automation Safe, which changes no sound.
    pub fn is_alike(&self, other: &Self) -> bool {
        let same = || Self {
            safe: self.safe,
            ..other.clone()
        };
        self == other || self.safe != other.safe && *self == same()
    }
    /// Whether one that was prepared as the other can be set to this by its
    /// controls alone.
    pub fn reaches(&self, other: &Self) -> bool {
        if let (Some(own), Some(old)) = (&self.foreign, &other.foreign) {
            let same = (&own.format, &own.id, own.instance) == (&old.format, &old.id, old.instance);
            // Its controls go to it another way.
            return same
                && self.key == other.key
                && (own.instance != 0 || own == old)
                && (&self.outside, &self.moves) == (&other.outside, &other.moves);
        }
        // Effects on notes have no controls.
        let live = self.spec().filter(|s| s.role != Role::Notes);
        let Some(spec) = live.filter(|_| self.outside == other.outside) else {
            return self.is_alike(other);
        };
        let mut fixed = spec.params.iter().filter(|p| p.structural);
        (&self.plugin, &self.key, &self.impulse) == (&other.plugin, &other.key, &other.impulse)
            && self.sequence == other.sequence
            && self.hardware == other.hardware
            && self.moves == other.moves
            && fixed.all(|p| self.value(p) == other.value(p))
    }
    pub fn new(plugin: &str) -> Self {
        Self {
            plugin: plugin.into(),
            ..Self::default()
        }
    }
    /// The same as a new one begins, which can differ from the defaults.
    pub fn fresh(plugin: &str) -> Self {
        let mut own = Self::new(plugin);
        for p in spec(plugin).map_or(&[][..], |s| s.params) {
            own.set(p, p.start(plugin));
        }
        own
    }
    /// The knob shown and edited on the face. Keep the saved values and
    /// automation on the other side intact until it is unlinked.
    pub fn linked_control<'a>(&self, p: &'a Param) -> &'a Param {
        if self.plugin == "pitch"
            && let Some(suffix) = p.id.strip_prefix("r_")
        {
            let link = match suffix {
                "coarse" | "fine" | "formant" => "link_pitch",
                "delay" | "feedback" | "low_pass" | "mix" => "link_fx",
                _ => return p,
            };
            if self.params.get(link).is_none_or(|x| *x > 0.5)
                && let Some(s) = self.spec()
                && let Some(left) = s.params.iter().find(|q| q.id == suffix)
            {
                return left;
            }
        }
        if self.plugin == "moddelay"
            && self.params.get("link").is_some_and(|x| *x > 0.5)
            && !matches!(p.id, "r_invert" | "r_gain")
            && let Some(suffix) = p.id.strip_prefix("r_")
            && let Some(s) = self.spec()
            && let Some(left) = s
                .params
                .iter()
                .find(|q| q.id.strip_prefix("l_") == Some(suffix))
        {
            return left;
        }
        p
    }
    /// Sets a control by hand.
    pub fn turn(&mut self, p: &Param, value: f32) {
        let p = self.linked_control(p);
        if self.plugin == "limiter"
            && matches!(p.id, "threshold" | "ceiling")
            && self.params.get("link").is_some_and(|v| *v > 0.5)
            && let Some(s) = self.spec()
        {
            let peer = &s.params[usize::from(p.id == "threshold")];
            let (own, other) = (self.value(p), self.value(peer));
            let change = (p.tidy(value) - own).clamp(peer.min - other, peer.max - other);
            self.set(peer, other + change);
            self.set(p, own + change);
            return;
        }
        self.set(p, value);
        if let Some(mark) = self.mark(p.id) {
            self.params.insert(mark.into(), 1.);
        }
    }
    /// The hidden control that one of before gets once this one is turned.
    pub fn mark(&self, id: &str) -> Option<&'static str> {
        let own = [
            "mode",
            "limit",
            "limit_low",
            "limit_high",
            "randomize",
            "amount",
        ];
        (self.plugin == "velocitycontrol" && own.contains(&id)).then_some("alone")
    }
    /// The highest value of a control that has an effect with the others as they are.
    pub fn highest(&self, p: &Param) -> f32 {
        let low = self.plugin == "trim" && p.id == "gain";
        let low = low && self.params.get("range").is_none_or(|r| *r < 0.5);
        if low { 6. } else { p.max }
    }
    /// Resolve a foreign identity. Unknown ones stay in place and pass audio.
    pub fn standing_in(identity: Identity) -> Self {
        Self {
            plugin: for_identity(&identity).map_or("", |s| s.id).into(),
            compatibility: Some(identity),
            ..Self::default()
        }
    }
    pub fn role(&self) -> Option<Role> {
        match &self.foreign {
            Some(own) if own.instrument => Some(Role::Instrument),
            _ => self.spec().map(|s| s.role),
        }
    }
    /// Those of others get the notes of their track as they are written, effects too, as some
    /// go by them.
    pub(super) fn hears_all(&self) -> bool {
        self.foreign.as_ref().is_some_and(|f| {
            f.instrument || self.outside.as_ref().is_some_and(|o| o.0.accepts_notes())
        })
    }
    /// Sounds the notes of its track, even while bypassed.
    pub(super) fn plays(&self) -> bool {
        self.role() == Some(Role::Instrument)
    }
    pub(super) fn convolves(&self) -> bool {
        spec(&self.plugin).is_some_and(|s| s.impulse)
    }
    pub fn title(&self) -> &str {
        if let Some(foreign) = &self.foreign {
            return &foreign.name;
        }
        if let Some(path) = &self.hardware {
            return path;
        }
        match (spec(&self.plugin), &self.compatibility) {
            (Some(s), _) => s.name,
            (None, Some(c)) => &c.name,
            _ => &self.plugin,
        }
    }
    pub fn value(&self, p: &Param) -> f32 {
        self.params.get(p.id).copied().unwrap_or(p.default)
    }
    pub fn set(&mut self, p: &Param, value: f32) {
        let value = p.tidy(value);
        if value == p.default {
            self.params.remove(p.id);
        } else {
            self.params.insert(p.id.into(), value);
        }
    }
    pub(super) fn validate(&self, track: &str) -> Result<()> {
        if self.foreign.is_some() && !self.plugin.is_empty()
            || self.hardware.is_some() != (self.plugin == crate::HARDWARE)
        {
            return Err(format!("an insert on {track} has two plug-ins").into());
        }
        let sound = |f: &Foreign| {
            let mut all = f.automated.values();
            f.values.are_sound() && all.all(|c| c.least <= c.most)
        };
        if self.foreign.as_ref().is_some_and(|f| !sound(f)) {
            return Err(
                format!("{} on {track} has a control without a number", self.title()).into(),
            );
        }
        if self.plugin.is_empty() {
            return if self.compatibility.is_some() || self.foreign.is_some() {
                Ok(())
            } else {
                Err(format!("unnamed insert on {track}").into())
            };
        }
        let spec = self
            .spec()
            .ok_or_else(|| format!("unknown plug-in {} on {track}", self.plugin))?;
        if self.key.is_some() && !spec.keyed {
            return Err(format!("{} on {track} has no key input", spec.name).into());
        }
        if self.impulse.is_some() && !spec.impulse {
            return Err(format!("{} on {track} takes no sound file", spec.name).into());
        }
        if self
            .sequence
            .as_ref()
            .is_some_and(|s| spec.id != "drums" || !s.is_sound())
        {
            return Err(format!("invalid patterns of {} on {track}", spec.name).into());
        }
        self.check_moves(track)?;
        for (id, value) in &self.params {
            let p = spec
                .params
                .iter()
                .find(|p| p.id == id)
                .ok_or_else(|| format!("{} on {track} has no control {id}", spec.name))?;
            // Selectors hold whole numbers only.
            let whole = p.choices.is_empty() || value.fract() == 0.;
            if !whole || !(p.min..=p.max).contains(value) {
                return Err(format!("{} {} out of range on {track}", spec.name, p.name).into());
            }
        }
        Ok(())
    }
}

/// Fades out what a plug-in makes by itself where playback ends early.
#[derive(Clone, Copy)]
pub(super) struct Ending {
    left: u64,
    fade: u64,
}
impl Default for Ending {
    fn default() -> Self {
        Self {
            left: u64::MAX,
            fade: 1,
        }
    }
}
impl Ending {
    /// Level of the next sample.
    pub fn step(&mut self) -> f64 {
        if self.left == u64::MAX {
            return 1.;
        }
        let level = self.left.min(self.fade) as f64 / self.fade as f64;
        self.left = self.left.saturating_sub(1);
        level
    }
}

/// What the other pairs of channels of a wide bus have at the same time.
#[derive(Clone, Copy)]
pub(super) struct Rest<'a> {
    /// All pairs, of which this one is not meant.
    all: &'a [[Frame; TILE]],
    own: usize,
    from: usize,
}
impl Rest<'_> {
    /// One sample of each.
    fn at(&self, i: usize) -> impl Iterator<Item = Frame> + '_ {
        let all = self.all.iter().enumerate();
        let others = all.filter(|(n, _)| *n != self.own);
        others.map(move |(_, x)| x[self.from + i])
    }
}
/// Audio-thread side of one processor. No allocation, locks or I/O after new.
pub(super) trait Process: Send {
    /// Values in catalog order.
    fn set(&mut self, params: &[f32]);
    fn sequence(&mut self, _: &Sequence) {}
    fn live(&mut self, act: Act) {
        self.cue(act);
    }
    fn release_live(&mut self) {
        self.hush();
    }
    /// See `Outside::ride`.
    fn ride(&mut self, _n: usize, _spot: f32) {}
    /// Returns the largest gain reduction in dB, zero or negative.
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32;
    /// The same, but whoever listens to the key hears `own` instead.
    fn run_apart(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        _own: Option<&[Frame]>,
    ) -> f32 {
        self.run(audio, key)
    }
    /// Get ready for so many more pairs of channels whose levels count as well. Returns
    /// whether it listens to them at all. Call ahead of playback.
    fn link(&mut self, _others: usize) -> bool {
        false
    }
    /// Some effects choose between an external key and linked channels during playback.
    fn link_with_key(&self) -> bool {
        false
    }
    /// Which pair of the channels of a wide bus it gets. Call ahead of playback.
    fn seat(&mut self, _pair: usize) {}
    /// The same as `run` with those.
    fn run_linked(&mut self, audio: &mut [Frame], _: Rest<'_>) -> f32 {
        self.run(audio, None)
    }
    /// Pairs run in order. The first can fill the tile once for all of them.
    fn run_bus(
        &mut self,
        audio: &mut [Frame],
        _key: Option<&[Frame]>,
        _own: Option<&[Frame]>,
        beside: Rest<'_>,
        _tile: &mut [Frame],
    ) -> f32 {
        self.run_linked(audio, beside)
    }
    fn reset(&mut self);
    fn latency(&self) -> usize {
        0
    }
    /// Where the next samples lie in the session, for what follows its tempo. Nothing
    /// if no audio has arrived yet.
    fn pace(&mut self, _: Option<&tempo::Place>) {}
    /// See `Outside::tell`.
    fn tell(&mut self, _: Option<&Now>) {}
    /// Something the session plays: a note, a bend or a beat.
    fn cue(&mut self, _: Act) {}
    /// Whether notes that began before a jump sound again behind it.
    fn sustains(&self) -> bool {
        true
    }
    /// Where the next samples lie before an early end. Only matters to what
    /// sounds without any input.
    fn ending(&mut self, _: Ending) {}
    /// Playback jumped. Let go of every note.
    fn hush(&mut self) {}
    /// Take a sound file, ahead of playback.
    fn load(&mut self, _: &[Frame]) {}
    /// Why what it returned cannot go into a file, if so.
    fn failed(&self) -> Option<String> {
        None
    }
    /// See `Outside::fault`.
    fn fault(&self) -> Option<&str> {
        None
    }
    /// Whether it can run no faster than the audio is heard.
    fn keeps_pace(&self) -> bool {
        false
    }
    /// See `Outside::rest`.
    fn rest(&mut self, _: bool) {}
    /// Seconds of sound after the input stops. May be infinite.
    fn tail(&self) -> f64 {
        0.
    }
    /// Whether that is more by now than it was at the start.
    fn rings_longer(&self) -> bool {
        false
    }
    /// Whether it can be heard by now.
    fn ready(&self) -> bool {
        true
    }
}

/// Leaves audio alone.
struct Idle;
impl Process for Idle {
    fn set(&mut self, _: &[f32]) {}
    fn run(&mut self, _: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        0.
    }
    fn reset(&mut self) {}
}

/// Immutable proof of what a running Trim actually reads. A live edit
/// can leave the session with different points from those in the player.
#[derive(PartialEq)]
struct TrimRide {
    // Fixed parameter order. No curve lookup or comparison at handoff.
    points: [Option<crate::automation::Points>; 4],
    delay: usize,
    slot: usize,
}
impl Insert {
    /// The stereo Balance processor reads Position at each delayed frame.
    /// No other control or bypass trajectory has that guarantee.
    pub fn can_pass_balance_automation(&self) -> bool {
        self.plugin == "balance"
            && !self.bypass
            && self.suspended.is_empty()
            && self.moves.len() == 1
            && self.moves.get("position").is_some_and(|p| !p.is_empty())
    }
    /// Which moving Trim controls can follow a live mix without carrying
    /// bypass history or changing the range of the gain knob.
    pub fn can_pass_trim_automation(&self) -> bool {
        self.plugin == "trim"
            && !self.bypass
            && self.suspended.is_empty()
            && !self.moves.is_empty()
            && self.moves.iter().all(|(id, points)| {
                matches!(id.as_str(), "gain" | "invert" | "mute") && !points.is_empty()
            })
    }
}

#[test]
fn moving_trim_respects_live_changes_on_either_player() {
    let mut trim = Insert::new("trim");
    trim.moves.insert(
        "gain".into(),
        vec![crate::GainPoint {
            frame: 0,
            gain: 0.5,
            step: true,
        }]
        .into(),
    );
    let build = || Rack::build(std::slice::from_ref(&trim), 48000, &mut 0, 1536).0;
    for outgoing in [false, true] {
        let mut old = build();
        let mut next = build();
        old.slots[0].current[0] = -12.;
        old.slots[0].clock = 19;
        let a = &old.slots[0].live;
        let b = &next.slots[0].live;
        assert!(b.same_trim_automation(a, 0, 1536));
        assert!(!b.same_trim_automation(a, 0, 3072));
        let mut changed = trim.clone();
        Arc::make_mut(changed.moves.get_mut("gain").unwrap())[0].gain = 0.75;
        let other = Rack::build(&[changed], 48000, &mut 0, 1536).0;
        assert!(!b.same_trim_automation(&other.slots[0].live, 0, 1536));
        let mut matched = build();
        matched.slots[0].want[2] = 1.;
        assert_ne!(matched.slots[0].current[0], old.slots[0].current[0]);
        matched.resume_trim(&old, 0);
        assert_eq!(matched.slots[0].current[0], -12.);
        assert_eq!(matched.slots[0].clock, 19);
        assert_eq!(matched.slots[0].want[2], 1.);
        for bypass in [true, false] {
            let mut manual = trim.clone();
            manual.bypass = bypass;
            if !bypass {
                manual.moves.clear();
            }
            let source = if outgoing { &old } else { &next };
            source.slots[0].live.update(&manual);
            next.resume_trim(&old, 0);
            assert_eq!(next.slots[0].clock, 0);
            assert_eq!(next.slots[0].current[0], 0.);
        }
    }
}

#[test]
fn moving_trim_respects_switch_overrides_and_stale_points() {
    let points = vec![crate::GainPoint {
        frame: 0,
        gain: 1.,
        step: true,
    }];
    let mut trim = Insert::new("trim");
    for id in ["invert", "mute"] {
        trim.moves.insert(id.into(), points.clone().into());
    }
    let build = |i: &Insert| Rack::build(std::slice::from_ref(i), 48000, &mut 0, 1536).0;
    let mut old = build(&trim);
    old.slots[0].clock = 17;
    old.slots[0].current.copy_from_slice(&[0., 0., 1., 1.]);
    old.slots[0].want.copy_from_slice(&[0., 0., 1., 1.]);
    let mut next = build(&trim);
    assert!(
        next.slots[0]
            .live
            .same_trim_automation(&old.slots[0].live, 0, 1536)
    );
    next.slots[0].current[0] = -7.;
    next.slots[0].want[0] = -9.;
    next.resume_trim(&old, 0);
    assert_eq!(next.slots[0].clock, 17);
    assert_eq!(&next.slots[0].current[..], &[-7., 0., 1., 1.]);
    assert_eq!(&next.slots[0].want[..], &[-9., 0., 1., 1.]);
    for lane in ["invert", "mute"] {
        let mut changed = trim.clone();
        Arc::make_mut(changed.moves.get_mut(lane).unwrap())[0].gain = 0.;
        assert!(
            !build(&changed).slots[0]
                .live
                .same_trim_automation(&old.slots[0].live, 0, 1536)
        );
        changed.moves.remove(lane);
        for outgoing in [false, true] {
            let old = build(&trim);
            let mut next = build(&trim);
            let source = if outgoing { &old } else { &next };
            source.slots[0].live.update(&changed);
            next.slots[0].clock = 11;
            next.resume_trim(&old, 0);
            assert_eq!(next.slots[0].clock, 11);
        }
    }
}
#[test]
fn balance_position_only_accepts_the_prepared_lane() {
    let mut insert = Insert::new("balance");
    insert.moves.insert(
        "position".into(),
        vec![crate::GainPoint {
            frame: 7,
            gain: 0.25,
            step: true,
        }]
        .into(),
    );
    for fault in ["edited", "bypass", "other", "suspended", "manual", "empty"] {
        let rack = Rack::build(std::slice::from_ref(&insert), 48000, &mut 0, 1536).0;
        let live = &rack.slots[0].live;
        live.update(&insert);
        assert!(live.unchanged_scalar_at(&insert, 1536));
        assert!(!live.unchanged_scalar_at(&insert, 3072));
        assert!(!live.fixed_scalar(&insert));
        let mut changed = insert.clone();
        match fault {
            "edited" => Arc::make_mut(changed.moves.get_mut("position").unwrap())[0].gain = 0.5,
            "bypass" => changed.bypass = true,
            "other" => {
                changed
                    .moves
                    .insert(BYPASS.into(), insert.moves["position"].clone());
            }
            "suspended" => {
                changed.suspended.insert("position".into());
            }
            "manual" => changed.moves.clear(),
            _ => {
                changed.moves.insert("position".into(), Default::default());
            }
        }
        assert!(!live.unchanged_scalar_at(&changed, 1536));
        live.update(&changed);
        live.update(&insert);
        assert!(!live.unchanged_scalar_at(&insert, 1536));
    }
}
#[test]
fn paired_trim_needs_its_prepared_slot_and_a_continuous_read() {
    let mut moving = Insert::new("trim");
    moving.moves.insert(
        "gain".into(),
        vec![crate::GainPoint {
            frame: 0,
            gain: 0.5,
            step: false,
        }]
        .into(),
    );
    let slots = [Insert::new("trim"), moving.clone()];
    for fault in ["bypass", "manual", "replaced", "switch"] {
        let rack = Rack::build(&slots, 48000, &mut 0, 1536).0;
        let fixed = &rack.slots[0].live;
        let ride = &rack.slots[1].live;
        ride.update(&moving);
        assert!(ride.reads_trim_at(&moving, 1, 1536));
        assert!(!ride.reads_trim_at(&moving, 0, 1536));
        assert!(!ride.reads_trim_at(&moving, 1, 3072));
        assert!(!fixed.reads_trim_at(&moving, 1, 1536));
        assert!(!ride.unchanged_scalar_at(&slots[0], 1536));
        let mut change = moving.clone();
        match fault {
            "bypass" => change.bypass = true,
            "manual" => change.moves.clear(),
            "replaced" => Arc::make_mut(change.moves.get_mut("gain").unwrap())[0].gain = 0.25,
            _ => {
                change.params.insert("invert".into(), 1.);
            }
        }
        assert!(!ride.reads_trim_at(&change, 1, 1536));
        ride.update(&change);
        ride.update(&moving);
        assert!(!ride.reads_trim_at(&moving, 1, 1536));
    }
}
#[test]
fn fixed_scalar_requires_uninterrupted_settings() {
    for (plugin, id) in [("trim", "gain"), ("balance", "position")] {
        let slot = Insert::new(plugin);
        for bypass in [true, false] {
            let rack = Rack::build(std::slice::from_ref(&slot), 48000, &mut 0, 1536).0;
            let active = &rack.slots[0].live;
            active.update(&slot);
            assert!(active.fixed_scalar_at(&slot, 1536));
            assert!(!active.fixed_scalar_at(&slot, 3072));
            let mut altered = slot.clone();
            if bypass {
                altered.bypass = true;
            } else {
                altered.params.insert(id.into(), 0.5);
            }
            assert!(!active.fixed_scalar(&altered));
            active.update(&altered);
            assert!(!active.fixed_scalar(&altered));
            active.update(&slot);
            assert!(!active.fixed_scalar(&slot));
        }
    }
}
/// Lock-free controls shared with the interface.
pub struct Live {
    spec: &'static Spec,
    bypass: AtomicBool,
    values: Box<[AtomicU32]>,
    reduction: AtomicU32,
    tuning: Option<tuner::Meter>,
    trim: Option<Box<TrimRide>>,
    /// The same immutable lane as Lines::new. A replacement curve
    /// invalidates the handoff even if it has the same parameter ID.
    balance: Option<crate::automation::Points>,
    /// A knob can return to the old setting before its glide ends.
    /// Only a freshly prepared rack can establish this again.
    steady_scalar: AtomicBool,
    /// Compiled arrival at this insert, before any master alignment pad.
    input_delay: usize,
    /// Which controls go by their points if they have any, and the bypass last.
    rides: Box<[AtomicBool]>,
    /// The controls of a plug-in of others that `values` are for.
    others: Box<[u32]>,
}
impl Live {
    fn new(insert: &Insert, spec: &'static Spec, rate: u32, delay: usize, slot: usize) -> Self {
        let trim = if spec.id == "trim"
            && insert.can_pass_trim_automation()
            && spec
                .params
                .iter()
                .map(|p| p.id)
                .eq(["gain", "range", "invert", "mute"])
        {
            Some(Box::new(TrimRide {
                points: std::array::from_fn(|n| insert.moves.get(spec.params[n].id).cloned()),
                delay,
                slot,
            }))
        } else {
            None
        };
        let balance = (spec.id == "balance"
            && matches!(spec.params,[p] if p.id=="position")
            && insert.can_pass_balance_automation())
        .then(|| insert.moves["position"].clone());
        Self {
            spec,
            input_delay: delay,
            steady_scalar: AtomicBool::new(
                matches!(spec.id, "trim" | "balance")
                    && !insert.bypass
                    && (insert.moves.is_empty() || balance.is_some() || trim.is_some())
                    && insert.suspended.is_empty(),
            ),
            trim,
            balance,
            bypass: AtomicBool::new(insert.bypass),
            values: (insert.values(spec).iter())
                .map(|v| AtomicU32::new(v.to_bits()))
                .collect(),
            reduction: AtomicU32::new(0),
            tuning: (spec.id == "tuner").then(|| tuner::Meter::new(rate)),
            rides: Self::ridden(insert, spec, &insert.others())
                .map(AtomicBool::new)
                .collect(),
            others: insert.others().into(),
        }
    }
    fn reading_trim(&self) -> bool {
        self.trim.as_ref().is_some_and(|ride| {
            !self.bypass.load(Relaxed)
                && self.holds(None)
                && ride
                    .points
                    .iter()
                    .enumerate()
                    .all(|(n, line)| line.is_none() == self.holds(Some(n)))
        })
    }
    /// Control thread only. Identify one moving Trim beside a fixed
    /// processor, even when they have the same plug-in ID.
    pub fn reads_trim_at(&self, insert: &Insert, slot: usize, delay: usize) -> bool {
        let Some(ride) = &self.trim else { return false };
        self.steady_scalar.load(Acquire)
            && ride.slot == slot
            && ride.delay == delay
            && self.reading_trim()
            && insert.can_pass_trim_automation()
            && self.spec.params.iter().enumerate().all(|(n, p)| {
                match (&ride.points[n], insert.moves.get(p.id)) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => self.values[n].load(Relaxed) == insert.value(p).to_bits(),
                    _ => false,
                }
            })
    }
    /// Compare the curves on the control thread, never while rendering.
    pub(super) fn same_trim_automation(&self, old: &Self, slot: usize, delay: usize) -> bool {
        let Some(ride) = &self.trim else {
            return false;
        };
        ride.slot == slot
            && ride.delay == delay
            && old.trim == self.trim
            && self.reading_trim()
            && old.reading_trim()
            && self.values.len() == 4
            && old.values.len() == 4
            && self
                .values
                .iter()
                .zip(&old.values)
                .enumerate()
                .all(|(n, (a, b))| ride.points[n].is_some() || a.load(Relaxed) == b.load(Relaxed))
    }
    fn ridden(insert: &Insert, spec: &'static Spec, others: &[u32]) -> impl Iterator<Item = bool> {
        let own = spec.params.iter().map(|p| p.id.to_owned());
        let own = own.chain(others.iter().map(u32::to_string));
        let ids = own.chain([BYPASS.to_owned()]);
        ids.map(|id| insert.moves.get(&id).is_some_and(|p| !p.is_empty()))
    }
    /// Whether this control goes by its setting, or the bypass without one.
    fn holds(&self, place: Option<usize>) -> bool {
        let place = place.unwrap_or(self.values.len());
        !self.rides[place].load(Acquire)
    }
    /// Control thread only. The active processor must have been prepared
    /// at the unchanged setting, with no intervening glide or bypass fade.
    pub fn fixed_scalar_at(&self, insert: &Insert, delay: usize) -> bool {
        self.input_delay == delay && self.fixed_scalar(insert)
    }
    /// Whether this setting has stayed unchanged since preparation.
    pub fn fixed_scalar(&self, insert: &Insert) -> bool {
        self.balance.is_none() && self.unchanged_scalar(insert)
    }
    /// Control thread only. Balance reads the delayed Position lane
    /// sample by sample, with no glide state to copy at entry.
    pub fn unchanged_scalar_at(&self, insert: &Insert, delay: usize) -> bool {
        self.input_delay == delay && self.unchanged_scalar(insert)
    }
    fn unchanged_scalar(&self, insert: &Insert) -> bool {
        self.trim.is_none()
            && self.steady_scalar.load(Acquire)
            && self.spec.id == insert.plugin
            && !insert.bypass
            && match &self.balance {
                Some(points) => {
                    insert.can_pass_balance_automation()
                        && Arc::ptr_eq(points, &insert.moves["position"])
                        && !self.holds(Some(0))
                        && self.holds(None)
                }
                None => insert.moves.is_empty(),
            }
            && insert.suspended.is_empty()
            && self.values.iter().map(|v| v.load(Relaxed)).eq(self
                .spec
                .params
                .iter()
                .map(|p| insert.value(p).to_bits()))
    }
    /// Publish new settings. Another plug-in's settings are ignored, and
    /// controls that change latency wait until the session is prepared again.
    /// So do new points. What has none here goes by its setting at once.
    pub fn update(&self, insert: &Insert) {
        let own = insert.plugin == self.spec.id;
        let others = insert.foreign.is_some() || insert.hardware.is_some();
        if !own && (!others || self.spec.id != outside::OUTSIDE.id) {
            return;
        }
        if self.steady_scalar.load(Relaxed) {
            let same = match &self.trim {
                Some(ride) => self.reads_trim_at(insert, ride.slot, ride.delay),
                None => self.unchanged_scalar(insert),
            };
            if !same {
                self.steady_scalar.store(false, Release);
            }
        }
        self.bypass.store(insert.bypass, Relaxed);
        for (slot, p) in self.values.iter().zip(self.spec.params) {
            if p.structural {
                continue;
            }
            slot.store(p.tidy(insert.value(p)).to_bits(), Relaxed);
        }
        for (slot, id) in self.values.iter().zip(&self.others) {
            let spot = insert.resting(&id.to_string()).unwrap_or(f32::NAN);
            slot.store(spot.to_bits(), Relaxed);
        }
        // Behind the settings, so that none is read before it is there.
        for (own, rides) in self
            .rides
            .iter()
            .zip(Self::ridden(insert, self.spec, &self.others))
        {
            own.store(rides, Release);
        }
    }
    /// UI thread only. Number of input frames published and detected pitch in Hz.
    pub fn tuning(&self) -> Option<(usize, Option<f32>)> {
        self.tuning.as_ref().map(tuner::Meter::read)
    }
    /// Largest gain reduction in dB since the last call.
    pub fn take_reduction(&self) -> f32 {
        -f32::from_bits(self.reduction.swap(0, Relaxed))
    }
}
/// Controls by track, then by insert. Unavailable inserts have none.
pub type Controls = Arc<Vec<Vec<Option<Arc<Live>>>>>;

/// A plug-in, whether it has a key input, and what only applies once it is
/// prepared again.
pub(super) type Kind = (&'static str, bool, Vec<u32>);

/// What a rack needs, worked out before any of it exists.
#[derive(Default)]
pub(super) struct Plan {
    pub latency: usize,
    /// Key track, buffer index and latency ahead of the insert.
    pub keys: Vec<(String, usize, usize)>,
    /// Whether any insert is available.
    pub active: bool,
    /// Whether any insert follows notes or beats.
    pub fed: bool,
    /// How many follow the tempo, and so need to know which frame they get.
    pub paced: usize,
    /// Bytes of delay memory.
    pub bytes: f64,
}
impl Plan {
    /// `keys` counts key buffers across the graph.
    pub fn new(inserts: &[Insert], track: &str, rate: u32, keys: &mut usize) -> Result<Self> {
        if inserts.len() > MAX_INSERTS {
            return Err(format!("more than {MAX_INSERTS} inserts on {track}").into());
        }
        let mut plan = Self::default();
        for insert in inserts {
            insert.validate(track)?;
            let Some(spec) = insert.spec() else {
                continue;
            };
            if spec.role == Role::Notes {
                continue;
            }
            if !RATES.contains(&rate) {
                return Err(format!("plug-ins do not run at {rate} Hz").into());
            }
            if let Some(name) = &insert.key {
                plan.keys.push((name.clone(), *keys, plan.latency));
                *keys += 1;
            }
            if insert.is_ridden() {
                plan.bytes += plan.latency as f64 * size_of::<u64>() as f64;
            }
            let late = insert.latency(spec, rate);
            plan.latency += late;
            plan.active = true;
            plan.fed |= spec.role != Role::Audio;
            plan.paced += usize::from(insert.follows_tempo() || insert.outside.is_some());
            if spec.id == "pitch" && insert.params.get("audio_type").is_some_and(|v| *v > 0.5) {
                plan.bytes += crate::warped::Voice::storage(rate) as f64;
            }
            plan.bytes += spec.storage * f64::from(rate) * size_of::<f64>() as f64;
            plan.bytes += late as f64 * size_of::<Frame>() as f64;
        }
        Ok(plan)
    }
}
impl crate::Track {
    /// Number of speaker controls available at this insert, including
    /// stereo-only slots downstream of a surround fold.
    pub fn insert_channels(&self, slot: usize, rate: u32) -> usize {
        match self.routing.wide {
            Some(layout) if slot < self.wide_slots(rate).len() => layout.speakers().len(),
            _ => 2,
        }
    }

    /// The first stereo-only processor immediately after Down Mixer marks
    /// the boundary. Existing chains such as Down Mixer then EQ still run
    /// on every pair, including during bypass.
    pub(super) fn wide_slots(&self, rate: u32) -> &[Insert] {
        self.checked_wide_slots(rate).unwrap_or(&self.inserts)
    }
    fn checked_wide_slots(&self, rate: u32) -> std::result::Result<&[Insert], &Insert> {
        let all = &self.inserts[..];
        if let Some(prefix) = self.routing.frozen_wide {
            return Ok(&all[..prefix.min(all.len())]);
        }
        if (self.routing.wide.is_none() && self.routing.led_by.is_none())
            || !self.routing.auxiliary
            || self.routing.master.is_some()
            || !RATES.contains(&rate)
        {
            return Ok(all);
        }
        let Some(fold) = all.windows(2).position(|pair| {
            let mix = &pair[0];
            mix.plugin == "fold"
                && mix.outside.is_none()
                && mix.foreign.is_none()
                && mix.hardware.is_none()
                && pair[1].spec().is_some_and(|s| !s.plays_wide())
        }) else {
            return Ok(all);
        };
        let (wide, stereo) = all.split_at(fold + 1);
        // This suffix runs once on the front rack, whose plan owns
        // the key buffers and checks the route like an ordinary stereo aux.
        let effect = |insert: &Insert| {
            insert.foreign.is_none()
                && insert.outside.is_none()
                && insert.hardware.is_none()
                && insert.spec().is_some_and(|s| {
                    s.role == Role::Audio
                        && !s.impulse
                        && !matches!(s.id, "fold" | "signal")
                        && insert.latency(s, rate) == 0
                })
        };
        if let Some(bad) = stereo.iter().find(|slot| !effect(slot)) {
            return Err(bad);
        }
        Ok(wide)
    }
}
/// Whether every insert supports the speaker pairs of a surround bus.
pub(super) fn check_wide(track: &crate::Track, rate: u32) -> Result<()> {
    let bus = &track.name;
    let inserts=track.checked_wide_slots(rate).map_err(|bad|format!("{} cannot follow the stereo transition on {bus}. Use a built-in audio effect with zero latency, or route to a separate stereo aux.",bad.title()))?;
    let ours = |i: &Insert| i.foreign.is_none() && i.hardware.is_none();
    let fits = |i: &&Insert| ours(i) && i.spec().is_none_or(|s| s.plays_wide());
    let Some(insert) = inserts.iter().find(|i| !fits(i)) else {
        return Ok(());
    };
    let name = match &insert.foreign {
        Some(own) => own.name.as_str(),
        None if insert.hardware.is_some() => insert.title(),
        None => insert.spec().map_or(insert.plugin.as_str(), |s| s.name),
    };
    Err(format!("{name} cannot play on a surround bus such as {bus}").into())
}
pub(super) fn check_storage(bytes: f64) -> Result<()> {
    if bytes > MAX_STORAGE {
        return Err("plug-in delays need more than 2 GB of memory".into());
    }
    Ok(())
}

/// Whole-sample delay for alignment.
pub(super) struct Pad {
    data: Vec<Frame>,
    at: usize,
    /// Entries written since the last reset, so clearing takes constant time.
    valid: usize,
    /// What the others count as.
    rest: Frame,
    /// Nothing says yet what they count as.
    fresh: bool,
}
impl Pad {
    pub fn new(frames: usize) -> Self {
        Self {
            data: vec![[0.; 2]; frames],
            at: 0,
            valid: 0,
            rest: [0.; 2],
            fresh: true,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    #[inline]
    pub fn step(&mut self, x: Frame) -> Frame {
        if self.data.is_empty() {
            return x;
        }
        let old = std::mem::replace(&mut self.data[self.at], x);
        self.at += 1;
        if self.at == self.data.len() {
            self.at = 0;
        }
        if self.valid < self.data.len() {
            self.valid += 1;
            return self.rest;
        }
        old
    }
    pub fn reset(&mut self) {
        self.fill([0.; 2]);
        self.fresh = true;
    }
    /// The same for automation, whose first value also holds for what comes ahead.
    #[inline]
    pub fn hold(&mut self, x: Frame) -> Frame {
        if std::mem::take(&mut self.fresh) {
            self.rest = x;
        }
        self.step(x)
    }
    /// As if it had held this all the time.
    pub fn fill(&mut self, x: Frame) {
        (self.valid, self.rest, self.fresh) = (0, x, false);
    }
}

/// Frames between control updates, counted on the slot's own clock so block
/// sizes and loop points cannot change how a control moves.
const TICK: usize = 32;
/// Working rates of the processors.
const RATES: std::ops::RangeInclusive<u32> = 8_000..=768_000;
/// Delay memory one session may prepare, in bytes.
const MAX_STORAGE: f64 = 2e9;
/// Longest tail rendered after the session ends, in seconds.
pub(super) const MAX_TAIL: f64 = 30.;

/// What follows the tempo and the meter of the session.
struct Paced {
    map: Option<Arc<Map>>,
    times: Times,
    echoes: Vec<tempo::Echo>,
    /// `times` has been told already where the next samples lie.
    told: bool,
    /// The last sample, and its stretch.
    last: Option<(i64, usize)>,
}
/// Frames can lie ahead of the session, and `Times` only has whole numbers.
const ZERO: u64 = 1 << 62;
fn counted(frame: i64) -> u64 {
    ZERO.wrapping_add_signed(frame)
}
fn frame_of(count: u64) -> Option<i64> {
    (count != NONE).then(|| count.wrapping_sub(ZERO) as i64)
}
/// What one of others is told of the session. Whether it plays and records there, and the
/// loop, belong to each sample as its frame does, and come as late.
struct Told {
    map: Option<Arc<Map>>,
    times: Times,
    /// See `Paced::told`.
    placed: bool,
    /// By these the next samples are marked.
    plays: bool,
    still: i64,
    records: (u64, u64),
    cycle: Option<(u64, u64)>,
    /// The last loops, of which this is the newest.
    loops: [Option<[(i64, f64); 2]>; 4],
    newest: usize,
}
const MARKS: u32 = 5;
/// Further away than any session goes.
const FAR: i64 = 1 << 57;
impl Told {
    fn new(late: usize) -> Self {
        Self {
            map: None,
            times: Times::new(late),
            placed: false,
            plays: true,
            still: 0,
            records: (0, 0),
            cycle: None,
            loops: [None; 4],
            newest: 0,
        }
    }
    fn enter(&mut self, frames: impl Iterator<Item = i64>, hand: bool) {
        let (plays, still, (from, to)) = (self.plays, self.still, self.records);
        let marks = u64::from(plays) | u64::from(hand) << 2 | (self.newest as u64) << 3;
        self.times.take(frames.map(|frame| {
            let frame = if plays { frame } else { still }.clamp(-FAR, FAR);
            let on = plays && u64::try_from(frame).is_ok_and(|f| (from..to).contains(&f));
            ((frame + FAR) as u64) << MARKS | marks | u64::from(on) << 1
        }));
    }
    /// How many of these samples can be told of at once, and what. See `Paced::run`.
    fn run(&self, map: &Map, now: &[u64]) -> (usize, Option<Now>) {
        if now[0] == NONE {
            return (now.iter().take_while(|n| **n == NONE).count(), None);
        }
        let marks = now[0] & ((1 << MARKS) - 1);
        let is = |n: u32| marks >> n & 1 == 1;
        let frame = |own: u64| (own >> MARKS) as i64 - FAR;
        let mut all = [NONE; TILE];
        let mut count = 0;
        for (to, own) in all.iter_mut().zip(now) {
            let alike = *own != NONE && own & ((1 << MARKS) - 1) == marks;
            if !alike || !is(0) && *own != now[0] {
                break;
            }
            *to = counted(frame(*own));
            count += 1;
        }
        let here = match is(0) {
            true => {
                let here;
                (count, here) = Paced::run(map, &all[..count]);
                here
            }
            false => Some((frame(now[0]), map.place(frame(now[0]), 0))),
        };
        let cycle = self.loops[(marks >> 3) as usize];
        let here = here.map(|here| map.now(here, [is(0), is(1), is(2)], cycle));
        (count, here)
    }
}
impl Paced {
    /// Delay times as they are at this frame.
    fn set(&self, frame: i64, params: &[Param], set: &mut [f32]) {
        let Some(map) = &self.map else { return };
        let on = &map.place(frame, 0).on;
        for echo in &self.echoes {
            let p = &params[echo.time];
            set[echo.time] = p.tidy(echo.time(set, on, p.max));
        }
    }
    /// How many of these samples follow each other in one stretch, by the same step, and
    /// where they are. Before any have arrived they are nowhere.
    fn run(map: &Map, now: &[u64]) -> (usize, Option<(i64, tempo::Place)>) {
        let Some(first) = frame_of(now[0]) else {
            let empty = now.iter().take_while(|n| **n == NONE);
            return (empty.count(), None);
        };
        let next = |n: usize| now.get(n).and_then(|f| frame_of(*f));
        let step = next(1).map(|b| b - first);
        let step = step.filter(|d| (-1..=1).contains(d));
        let on = map.stretch(first);
        // The first frames of this stretch and of the one behind it.
        let from = if on == 0 { None } else { map.first(on) };
        let to = map.first(on + 1);
        let inside = |f: i64| from.is_none_or(|a| f >= a) && to.is_none_or(|b| f < b);
        let follows = |n: &usize| {
            let wanted = step.map(|d| first + d * *n as i64);
            next(*n).is_some_and(|f| Some(f) == wanted && inside(f))
        };
        let count = 1 + (1..now.len()).take_while(follows).count();
        (count, Some((first, map.place(first, step.unwrap_or(1)))))
    }
}
struct Slot {
    process: Box<dyn Process>,
    /// Where it comes from, if from outside.
    own: Option<u64>,
    spec: &'static Spec,
    role: Role,
    /// See `Insert::hears_all`.
    hears_all: bool,
    live: Arc<Live>,
    /// What the controls were at the start of the block.
    want: Vec<f32>,
    on: bool,
    /// What moves by itself instead.
    lines: Lines,
    /// The session frames of its input, if anything moves.
    times: Option<Box<Times>>,
    pace: Option<Box<Paced>>,
    told: Option<Box<Told>>,
    last: u64,
    /// How long it rings on behind the end with what moves in it, and whether
    /// its key can be heard then.
    rings: f64,
    listens: bool,
    /// Something was set by hand since that was worked out.
    turned: bool,
    current: Vec<f32>,
    /// Index into the graph's key buffers.
    key: Option<usize>,
    /// It goes by the level of all channels of a wide bus.
    linked: bool,
    feed: Option<Box<Feed>>,
    dry: Pad,
    held: [Frame; TILE],
    /// Zero is bypassed, one is processed. Moves over a few milliseconds.
    blend: f32,
    fade: f32,
    /// Frames until the next control update.
    clock: usize,
    /// How far its input trails the timeline, and where that ends early.
    late: u64,
    until: u64,
    /// Frames the fade ahead of an early end takes, as in the player.
    ramp: u64,
}
#[derive(Default)]
pub(super) struct Rack {
    slots: Vec<Slot>,
    /// Active slots before the front pair becomes an independent stereo rack.
    pub(super) wide_count: Option<usize>,
    /// A non-front speaker pair which ends before the stereo effects.
    pub(super) fold_into_front: Option<[Frame; 2]>,
}
impl Rack {
    /// Build what `Plan::new` accepted. Key buffers count up in the same order.
    /// `late` is how far the strip's audio trails the timeline.
    pub fn build(
        inserts: &[Insert],
        rate: u32,
        keys: &mut usize,
        mut late: usize,
    ) -> (Self, Vec<Option<Arc<Live>>>) {
        let mut rack = Self::default();
        let mut controls = Vec::new();
        for insert in inserts {
            // Notes are changed before playback, so nothing here runs.
            let heard = insert.spec().filter(|s| s.role != Role::Notes);
            let Some(spec) = heard else {
                controls.push(None);
                continue;
            };
            let values = insert.values(spec);
            let mut process = match &insert.outside {
                Some(outside) => {
                    let mut own = outside.0.start(rate);
                    own.drive(&insert.others());
                    Box::new(outside::Far {
                        own,
                        late: outside.0.latency(),
                        tail: outside.0.tail(),
                    })
                }
                None => (spec.make)(f64::from(rate), &values),
            };
            process.set(&values);
            if let Some(steps) = insert.sequence.as_deref().filter(|s| s.on) {
                process.sequence(steps);
            }
            let key = insert.key.as_ref().map(|_| {
                *keys += 1;
                *keys - 1
            });
            let live = Arc::new(Live::new(insert, spec, rate, late, rack.slots.len()));
            controls.push(Some(live.clone()));
            let own = process.latency();
            debug_assert_eq!(own, insert.latency(spec, rate));
            let from = insert.outside.as_ref();
            let role = insert.role().unwrap_or(spec.role);
            let hears_all = insert.hears_all();
            rack.slots.push(Slot {
                process,
                own: from.map(|o| Arc::as_ptr(&o.0).cast::<()>() as usize as u64),
                spec,
                role,
                hears_all,
                live,
                want: values.clone(),
                on: !insert.bypass,
                times: (insert.is_ridden()).then(|| Box::new(Times::new(late))),
                pace: insert.follows_tempo().then(|| {
                    Box::new(Paced {
                        map: None,
                        times: Times::new(late),
                        echoes: tempo::Echo::all(spec),
                        told: false,
                        last: None,
                    })
                }),
                told: from.map(|_| Box::new(Told::new(late))),
                lines: Lines::new(insert, spec),
                last: NONE,
                rings: 0.,
                listens: false,
                turned: false,
                // One of others may stand anywhere by now.
                current: match from {
                    Some(_) => vec![f32::NAN; values.len()],
                    None => values,
                },
                key,
                linked: false,
                feed: (role != Role::Audio || hears_all).then(|| Box::new(Feed::new(late))),
                dry: Pad::new(own),
                held: [[0.; 2]; TILE],
                blend: if insert.bypass { 0. } else { 1. },
                fade: 1. / (rate as f32 * 0.005).max(1.),
                clock: 0,
                late: late as u64,
                until: u64::MAX,
                ramp: u64::from(rate / 200).max(1),
            });
            late += own;
        }
        (rack, controls)
    }
    /// Read the controls, for all of the next block.
    pub fn aim(&mut self) {
        for slot in &mut self.slots {
            let live = &slot.live;
            slot.lines.hold(|place| live.holds(place));
            if !slot.lines.has(None) {
                let on = !slot.live.bypass.load(Relaxed);
                slot.turned |= on != slot.on;
                slot.on = on;
            }
            let pace = slot.pace.as_deref();
            for (n, (want, live)) in slot.want.iter_mut().zip(&slot.live.values).enumerate() {
                if !slot.lines.has(Some(n)) && !Slot::is_paced(pace, n) {
                    let now = f32::from_bits(live.load(Relaxed));
                    slot.turned |= now != *want;
                    *want = now;
                }
            }
        }
    }
    /// Take what the same inserts elsewhere have read.
    pub fn follow(&mut self, other: &Self) {
        for (slot, other) in self.slots.iter_mut().zip(&other.slots) {
            // What moves by itself does so in both.
            slot.lines.follow(&other.lines);
            slot.turned = other.turned;
            if !slot.lines.has(None) {
                slot.on = other.on;
            }
            let pace = slot.pace.as_deref();
            for (n, (want, other)) in slot.want.iter_mut().zip(&other.want).enumerate() {
                if !slot.lines.has(Some(n)) && !Slot::is_paced(pace, n) {
                    *want = *other;
                }
            }
        }
    }
    /// Hand over what the session plays.
    pub fn attach(&mut self, [notes, all]: &Both, beats: &Cues) {
        for slot in &mut self.slots {
            let cues = match slot.role {
                _ if slot.hears_all => all,
                Role::Beats => beats,
                _ => notes,
            };
            if let Some(feed) = &mut slot.feed {
                feed.attach(cues);
            }
        }
    }
    /// The tempo and the meter, for those that follow them.
    pub fn attach_tempo(&mut self, map: &Arc<Map>) {
        for pace in self.slots.iter_mut().filter_map(|s| s.pace.as_mut()) {
            pace.map = Some(map.clone());
        }
        for told in self.slots.iter_mut().filter_map(|s| s.told.as_mut()) {
            (told.map, told.cycle) = (Some(map.clone()), None);
            (told.loops, told.newest) = ([None; 4], 0);
        }
    }
    /// What goes on in the session by the next `run`, for the plug-ins of others: whether
    /// it plays, which frames are recorded, its loop, and the frame where it is.
    pub fn stand(&mut self, plays: bool, records: (u64, u64), cycle: Option<(u64, u64)>, at: u64) {
        for told in self.slots.iter_mut().filter_map(|s| s.told.as_mut()) {
            (told.plays, told.records, told.still) = (plays, records, at as i64);
            if told.cycle != cycle {
                told.cycle = cycle;
                told.newest = (told.newest + 1) % told.loops.len();
                let map = told.map.as_ref();
                told.loops[told.newest] = cycle.and_then(|c| Some(map?.bounds(c)));
            }
        }
    }
    /// The samples of the next `run` are these frames of the session, whatever they are
    /// counted by there.
    pub fn place(&mut self, frames: impl Iterator<Item = i64> + Clone) {
        for pace in self.slots.iter_mut().filter_map(|s| s.pace.as_mut()) {
            pace.times.take(frames.clone().map(counted));
            pace.told = true;
        }
        for told in self.slots.iter_mut().filter_map(|s| s.told.as_mut()) {
            told.enter(frames.clone(), false);
            told.placed = true;
        }
    }
    /// How long it is heard behind its last input, in seconds, if the next frame is this
    /// one of the session and time goes on by this step. For one plug-in that nothing
    /// but the tempo moves.
    pub fn rings_from(&mut self, next: i64, step: i64, rate: u32) -> f64 {
        // Counted from far enough ahead for what was set shortly before.
        let way = (next - i64::from(rate) * step, step);
        let slots = self.slots.iter_mut();
        slots.map(|s| s.foresee(rate.into(), 0., rate, way)).sum()
    }
    /// Which plug-ins it is made of, and how they were prepared.
    pub fn kinds(&self) -> Vec<Kind> {
        let kind = |s: &Slot| {
            let fixed = s.spec.params.iter().zip(&s.current);
            let fixed = fixed.filter(|(p, _)| p.structural);
            let fixed = fixed.map(|(_, x)| x.to_bits());
            // Two of others are only alike if they are the same.
            let own = s.own.iter().flat_map(|n| [*n as u32, (*n >> 32) as u32]);
            let own = own.chain(s.live.others.iter().copied());
            (s.spec.id, s.key.is_some(), fixed.chain(own).collect())
        };
        self.slots.iter().map(kind).collect()
    }
    /// Follows these controls from now on.
    pub fn share(&mut self, controls: &[Option<Arc<Live>>]) {
        for (slot, live) in self.slots.iter_mut().zip(controls.iter().flatten()) {
            slot.live = live.clone();
        }
    }
    /// Goes on with all that sounds in one of the same `kinds`, which gets what
    /// is here. Each keeps its place in its graph.
    pub fn trade(&mut self, other: &mut Self) {
        for (a, b) in self.slots.iter_mut().zip(&mut other.slots) {
            std::mem::swap(a, b);
            std::mem::swap(&mut a.key, &mut b.key);
            std::mem::swap(&mut a.feed, &mut b.feed);
            std::mem::swap(&mut a.lines, &mut b.lines);
            std::mem::swap(&mut a.times, &mut b.times);
            std::mem::swap(&mut a.pace, &mut b.pace);
            std::mem::swap(&mut a.told, &mut b.told);
            if let (Some(a), Some(b)) = (&mut a.told, &mut b.told)
                && a.times.is_like(&b.times)
            {
                // What is still on its way goes along with the sound.
                std::mem::swap(&mut a.times, &mut b.times);
                std::mem::swap(&mut a.loops, &mut b.loops);
                std::mem::swap(&mut a.newest, &mut b.newest);
                std::mem::swap(&mut a.cycle, &mut b.cycle);
            }
            std::mem::swap(&mut a.last, &mut b.last);
            std::mem::swap(&mut a.late, &mut b.late);
            std::mem::swap(&mut a.until, &mut b.until);
        }
    }
    /// Something is played by hand, now: for ours, or for those of others.
    pub fn cue(&mut self, others: bool, act: Act) {
        let all = self.players().filter(|s| s.hears_all == others);
        all.for_each(|s| s.process.live(act));
    }
    /// Lets go of every note.
    pub fn hush(&mut self) {
        self.players().for_each(|s| s.process.release_live());
    }
    fn players(&mut self) -> impl Iterator<Item = &mut Slot> {
        let all = self.slots.iter_mut();
        all.filter(|s| s.role == Role::Instrument || s.hears_all)
    }
    /// No note or beat starts from this frame on, and generators are silent.
    pub fn end_at(&mut self, frame: u64) {
        for slot in &mut self.slots {
            slot.until = frame;
            if let Some(feed) = &mut slot.feed {
                feed.until = frame;
            }
        }
    }
    /// The same for all but the beats, unless they end before.
    pub fn rest_at(&mut self, frame: u64) {
        let rests = |s: &&mut Slot| s.role != Role::Beats;
        for slot in self.slots.iter_mut().filter(rests) {
            slot.until = slot.until.min(frame);
            if let Some(feed) = &mut slot.feed {
                feed.until = feed.until.min(frame);
            }
        }
    }
    /// Hand over the sound files, in the order of the inserts using them.
    pub fn load(&mut self, mut files: impl Iterator<Item = Option<Arc<Vec<Frame>>>>) {
        for slot in self.slots.iter_mut().filter(|s| s.spec.impulse) {
            if let Some(file) = files.next().flatten() {
                slot.process.load(&file);
            }
        }
    }
    /// `from` is the session frame of the first sample, and of each if a hand moves
    /// them. `own` has what there is
    /// to listen to in each key, or nothing if that is the key itself.
    pub fn run(
        &mut self,
        audio: &mut [Frame],
        keys: &[[Frame; TILE]],
        own: &[[Frame; TILE]],
        from: (u64, Option<&[u64]>),
    ) {
        for slot in &mut self.slots {
            slot.run(audio, keys, own, from, None);
        }
    }
    /// The strip has so many more pairs of channels beside it, and is this one of them.
    /// Call ahead of playback.
    pub fn link(&mut self, others: usize, own: usize) {
        let wide = self.wide_count.unwrap_or(self.slots.len());
        for slot in &mut self.slots[..wide] {
            slot.process.seat(own);
            // A key is the same for all of them.
            slot.linked =
                (slot.key.is_none() || slot.process.link_with_key()) && slot.process.link(others);
            if slot.linked && slot.process.link_with_key() {
                // Configure the filters allocated by link, even if no knob moves.
                slot.process.set(&slot.current);
            }
        }
    }
    /// Process the shared prefix one insert at a time across every pair.
    /// Any stereo effects remaining on the front pair receive one folded mix.
    pub fn run_group(
        racks: &mut [Self],
        group: &[usize],
        (buffers, count): (&mut [[Frame; TILE]], usize),
        spare: &mut [[Frame; TILE]],
        (keys, own): (&[[Frame; TILE]], &[[Frame; TILE]]),
        from: (u64, Option<&[u64]>),
    ) {
        let front = group[0];
        let wide = racks[front].wide_count.unwrap_or(racks[front].slots.len());
        for n in 0..wide {
            let linked = racks[group[0]].slots[n].linked;
            if linked {
                for (to, i) in spare.iter_mut().zip(group) {
                    let own = to[..count].iter_mut().zip(&buffers[*i]);
                    own.for_each(|(to, x)| *to = x.map(bounded));
                }
            }
            let mut tile = [[0.; 2]; TILE];
            for (own_place, &i) in group.iter().enumerate() {
                let rest = linked.then_some(Rest {
                    all: &spare[..group.len()],
                    own: own_place,
                    from: 0,
                });
                if let Some(slot) = racks[i].slots.get_mut(n) {
                    slot.run(
                        &mut buffers[i][..count],
                        keys,
                        own,
                        from,
                        rest.map(|r| (r, &mut tile)),
                    );
                }
            }
        }
        if wide < racks[front].slots.len() {
            // Active Down Mixer cleared the other pairs. During bypass and
            // its fade, mix the remaining dry signal as a stereo Aux would.
            for &i in &group[1..] {
                if let Some(matrix) = racks[i].fold_into_front
                    && let Ok([left_right, pair]) = buffers.get_disjoint_mut([front, i])
                {
                    for (output, input) in left_right[..count].iter_mut().zip(pair) {
                        let [l, r] = crate::pan::place(std::mem::take(input), matrix);
                        output[0] += l;
                        output[1] += r;
                    }
                }
            }
            for slot in &mut racks[front].slots[wide..] {
                slot.run(&mut buffers[front][..count], keys, own, from, None);
            }
        }
    }
    /// One preselected Trim, immediately before the first audible frame.
    /// The two delayed timelines have already reached the same point.
    pub(super) fn resume_trim(&mut self, old: &Self, n: usize) {
        let (Some(next), Some(prior)) = (self.slots.get_mut(n), old.slots.get(n)) else {
            return;
        };
        // A control may have been taken over by hand during warm-up.
        // Never overwrite a newer override, bypass fade or switch.
        if !next.live.reading_trim() || !prior.live.reading_trim() {
            return;
        }
        let Some(ride) = next.live.trim.as_ref() else {
            return;
        };
        // All Trim lanes share the same tick. Keep manual values on the
        // incoming side, even if they changed during warm-up.
        for (n, line) in ride.points.iter().enumerate() {
            if line.is_some() {
                next.current[n] = prior.current[n];
                next.want[n] = prior.want[n];
            }
        }
        next.clock = prior.clock;
        next.last = prior.last;
        next.process.set(&next.current);
    }
    /// Return to a freshly prepared state at the settings last read, and those
    /// that what moves has at this frame.
    pub fn reset(&mut self, frame: u64) {
        for slot in &mut self.slots {
            if let Some(times) = &mut slot.times {
                // First of all, as some start out from where they are set to.
                times.reset();
                slot.last = NONE;
                slot.look(frame);
                slot.keep_pace(frame as i64);
                slot.steer(1.);
            }
            if let Some(pace) = &mut slot.pace {
                pace.times.reset();
                pace.last = None;
            }
            if let Some(told) = &mut slot.told {
                told.times.reset();
            }
            slot.keep_pace(frame as i64);
            slot.process.reset();
            slot.dry.reset();
            if let Some(feed) = &mut slot.feed {
                feed.reset();
            }
            slot.clock = 0;
            slot.steer(1.);
            slot.blend = slot.target();
        }
    }
    /// Why this must not go into a file, if so. What is bypassed does not matter.
    pub fn failed(&self) -> Option<String> {
        let mut heard = self.slots.iter().filter(|s| s.sounds());
        heard.find_map(|s| s.process.failed())
    }
    pub fn fault(&self) -> Option<&str> {
        let mut heard = self.slots.iter().filter(|s| s.sounds());
        heard.find_map(|s| s.process.fault())
    }
    pub fn keeps_pace(&self) -> bool {
        // One that is off can still be turned on by its automation.
        let mut heard = self.slots.iter();
        heard.any(|s| (s.sounds() || !s.lines.is_empty()) && s.process.keeps_pace())
    }
    pub fn rest(&mut self, on: bool) {
        self.slots.iter_mut().for_each(|s| s.process.rest(on));
    }
    /// Whether all of it can be heard by now.
    pub fn ready(&self) -> bool {
        self.slots.iter().all(|s| s.process.ready())
    }
    /// Whether any rings on for longer by now than was reckoned with.
    pub fn rings_longer(&self) -> bool {
        let mut heard = self.slots.iter().filter(|s| s.sounds());
        heard.any(|s| s.process.rings_longer())
    }
    pub fn moves(&self) -> bool {
        let moves = |s: &Slot| s.pace.is_some() || !s.lines.is_empty();
        self.slots.iter().any(moves)
    }
    /// Work out how long what moves rings on, if input reaches this rack for
    /// `more` seconds behind the end. Not for the audio thread. The rack has to
    /// be reset afterwards.
    pub fn foresee(&mut self, end: u64, more: f64, rate: u32) -> f64 {
        let mut more = more;
        for slot in &mut self.slots {
            if slot.lines.is_empty() && slot.pace.is_none() {
                more += if slot.sounds() {
                    slot.process.tail()
                } else {
                    0.
                };
                continue;
            }
            slot.rings = slot.foresee(end, more, rate, (0, 1));
            more += slot.rings;
        }
        more
    }
    /// Whether keys can be heard behind the end, for the same.
    pub fn foresee_keys(&mut self, end: u64, rate: u32) {
        for slot in self.slots.iter_mut().filter(|s| !s.lines.is_empty()) {
            let span = Self::near(end, rate)..=u64::MAX;
            let listen = slot.spec.params.iter().position(|p| p.id == "key_listen");
            let on = |i: usize| match slot.lines.reach(Some(i), &span) {
                // As playback reads it.
                Some([_, most]) => slot.spec.params[i].at(most) > 0.5,
                None => slot.want[i] > 0.5,
            };
            slot.listens = slot.opens(&span) && listen.is_some_and(on);
        }
    }
    /// What was set from here on can still be under way at the end.
    fn near(end: u64, rate: u32) -> u64 {
        end.saturating_sub(u64::from(rate / 4))
    }
    pub fn tail(&self) -> f64 {
        let now = |s: &Slot| if s.sounds() { s.process.tail() } else { 0. };
        let own = |s: &Slot| match (s.lines.is_empty() && s.pace.is_none(), s.turned) {
            (true, _) => now(s),
            (false, true) => s.rings.max(now(s)),
            (false, false) => s.rings,
        };
        self.slots.iter().map(own).sum()
    }
    /// Whether the insert reading this key buffer passes it on as audio, or
    /// will by the end of the block. If that moves, at the end of the session.
    pub fn hears(&self, key: usize) -> bool {
        self.slots.iter().filter(|s| s.key == Some(key)).any(|s| {
            let listen = s.spec.params.iter().position(|p| p.id == "key_listen");
            let on = |i: usize| s.current[i].max(s.want[i]) > 0.5;
            let now = || s.sounds() && listen.is_some_and(on);
            match s.lines.is_empty() {
                true => now(),
                false => s.listens || s.turned && now(),
            }
        })
    }
}
/// The nearest finite sample.
fn bounded(x: f32) -> f32 {
    if x.is_nan() {
        0.
    } else {
        x.clamp(f32::MIN, f32::MAX)
    }
}
impl Slot {
    /// It is not bypassed all through this block.
    fn sounds(&self) -> bool {
        self.on || self.blend > 0.
    }
    fn target(&self) -> f32 {
        if self.on { 1. } else { 0. }
    }
    /// Read what moves by itself, for input from this frame.
    fn look(&mut self, frame: u64) {
        let (want, on) = (&mut self.want, &mut self.on);
        self.lines.read(frame, self.spec.params, want, on);
    }
    /// This control goes by the tempo instead.
    fn is_paced(pace: Option<&Paced>, n: usize) -> bool {
        pace.is_some_and(|p| p.map.is_some() && p.echoes.iter().any(|e| e.time == n))
    }
    /// The same for what the tempo sets.
    fn keep_pace(&mut self, frame: i64) {
        if let Some(pace) = &self.pace {
            pace.set(frame, self.spec.params, &mut self.want);
        }
    }
    /// Whether it is ever not bypassed there.
    fn opens(&self, span: &RangeInclusive<u64>) -> bool {
        match self.lines.reach(None, span) {
            Some([least, _]) => least <= 0.5,
            None => self.on,
        }
    }
    /// How long it can be heard behind its last input, which comes `more` seconds
    /// after the end. Goes through the settings as playback has them, one moment
    /// after the other. For the tempo, they begin at this frame of the session and go
    /// on by this step.
    fn foresee(&mut self, end: u64, more: f64, rate: u32, (from, step): (i64, i64)) -> f64 {
        if self.own.is_some() {
            // It tells by itself how long it rings on, however it is moved.
            let open = self.opens(&(Rack::near(end, rate)..=u64::MAX));
            return if open {
                self.process.tail().min(MAX_TAIL)
            } else {
                0.
            };
        }
        let frames = |seconds: f64| (seconds * f64::from(rate)).ceil() as u64;
        let input = end.saturating_add(frames(more));
        let last = input.saturating_add(frames(MAX_TAIL));
        // Notes keep what they were struck with.
        let first = match self.spec.role {
            Role::Instrument => 0,
            _ => Rack::near(end, rate),
        };
        let mut set = self.current.clone();
        let mut on = self.on;
        // What is inside can be let out later, so it counts as if it was let out
        // all along.
        let mixes = self.spec.params.iter().enumerate();
        let mixes = mixes.filter(|(_, p)| p.id == "mix" || p.id.ends_with("_mix"));
        let mixes = mixes.map(|(n, _)| {
            let most = self.lines.reach(Some(n), &(first..=last));
            (
                n,
                most.map_or(set[n], |[_, most]| self.spec.params[n].at(most)),
            )
        });
        let mixes = mixes.collect::<Vec<_>>();
        // The settings, those with all let out, and how long either rings.
        let mut known: Option<(Vec<f32>, Vec<f32>, [f64; 2])> = None;
        // Controls glide, so what is shut or turned down is there for a while.
        let glide = u64::from(rate / 4);
        // A delay that takes nothing back holds what came in, and only once.
        let backs = |p: &Param| p.id == "feedback" || p.id.ends_with("_feedback");
        let backs = (0..set.len()).filter(|&n| backs(&self.spec.params[n]));
        let backs = backs.collect::<Vec<_>>();
        let once = |set: &[f32]| {
            let delays = self.spec.family == "delay" && !backs.is_empty();
            delays && backs.iter().all(|&n| set[n] == 0.)
        };
        // When it last took anything back.
        let mut round = None::<u64>;
        // Until when anything is left inside.
        let mut reach = 0f64;
        let (mut heard, mut open) = (0f64, false);
        // When it was last let out, and last not bypassed.
        let mut last_two = [None::<u64>; 2];
        let mut moments = self.lines.moments(first..=last, input);
        if let Some(map) = self.pace.as_ref().and_then(|p| p.map.as_ref()) {
            // Backwards, the frame ahead of it is the first that differs.
            let all = map.changes().map(|f| if step < 0 { f - 1 } else { f });
            let all = all.filter_map(|f| u64::try_from((f - from) * step).ok());
            let all = all.flat_map(|f| [f.saturating_sub(1), f]);
            moments.extend(all.filter(|f| (first..=last).contains(f)));
            moments.sort_unstable();
            moments.dedup();
        }
        for frame in moments {
            self.lines.read(frame, self.spec.params, &mut set, &mut on);
            if let Some(pace) = &self.pace {
                pace.set(from + frame as i64 * step, self.spec.params, &mut set);
            }
            let same = known.as_ref().filter(|k| k.0 == set[..]).map(|k| k.2);
            // Whether what is inside rings in another way from here on.
            let mut turns = false;
            let [own, full] = same.unwrap_or_else(|| {
                self.process.set(&set);
                let own = self.process.tail();
                let mut wide = set.to_vec();
                mixes.iter().for_each(|&(n, most)| wide[n] = most);
                self.process.set(&wide);
                let full = own.max(self.process.tail());
                if let Some((_, old, [_, was])) = &known {
                    // Two that make up for each other still count, such as a longer
                    // line that takes less of it back.
                    turns = *was != full;
                    let mut one = old.clone();
                    for n in 0..one.len() {
                        if !turns && old[n] != wide[n] {
                            one[n] = wide[n];
                            self.process.set(&one);
                            turns = self.process.tail() != *was;
                            one[n] = old[n];
                        }
                    }
                }
                known = Some((set.to_vec(), wide, [own, full]));
                [own, full]
            });
            let behind = |frame: u64| frame.saturating_sub(input) as f64 / f64::from(rate);
            let at = behind(frame);
            if open {
                // Controls glide, so what is shut here is still heard for a while.
                heard = heard.max(behind(frame + glide).min(reach));
            }
            // What is left goes on as it is set now, however short that is. While
            // it glides there, some still goes the way it did.
            if once(&set) {
                // The last of it was written then, and is read once more.
                let wrote = round.map_or(0., |frame| behind(frame + glide).min(reach));
                if at < wrote + full {
                    reach = reach.max(wrote + full);
                }
            } else {
                round = Some(frame);
                if at <= reach && turns {
                    let more = if at > 0. { behind(input + glide) } else { 0. };
                    reach = reach.max(at + full + more);
                }
                if at < full {
                    reach = reach.max(full);
                }
            }
            open = on && own > 0. && at <= reach;
            for (last, now) in last_two.iter_mut().zip([own > 0., on]) {
                *last = if now { Some(frame) } else { *last };
            }
            // One opens as the other shuts.
            let both = last_two
                .iter()
                .all(|t| t.is_some_and(|t| t + glide >= frame));
            if both && at <= reach {
                heard = heard.max(behind(frame + glide).min(reach));
            }
        }
        if open {
            heard = heard.max(reach);
        }
        self.process.set(&self.current);
        heard.min(MAX_TAIL)
    }
    /// Tells a plug-in of others which of its controls go elsewhere.
    fn ride(&mut self) {
        let all = self.current.iter_mut().zip(&self.want).enumerate();
        for (n, (now, want)) in all.filter(|(_, (now, want))| *now != *want && !want.is_nan()) {
            self.process.ride(n, *want);
            *now = *want;
        }
    }
    /// Move the controls part of the way to their live values.
    fn steer(&mut self, share: f32) {
        if self.own.is_some() {
            return self.ride();
        }
        let mut changed = false;
        for ((now, want), p) in self
            .current
            .iter_mut()
            .zip(&self.want)
            .zip(self.spec.params)
        {
            let want = *want;
            if *now == want || p.structural {
                continue;
            }
            changed = true;
            // Glide continuous controls so a moving knob does not click.
            let gap = want - *now;
            *now = if p.choices.is_empty() && share < 1. && gap.abs() > (p.max - p.min) * 1e-4 {
                *now + gap * share
            } else {
                want
            };
        }
        if changed {
            self.process.set(&self.current);
        }
    }
    fn run(
        &mut self,
        mut audio: &mut [Frame],
        keys: &[[Frame; TILE]],
        own: &[[Frame; TILE]],
        (frame, places): (u64, Option<&[u64]>),
        mut beside: Option<(Rest<'_>, &mut [Frame; TILE])>,
    ) {
        let mut from = 0;
        if let Some(times) = &mut self.times {
            match places {
                Some(places) => times.take(places.iter().copied().take(audio.len())),
                None => times.enter(frame, audio.len()),
            }
        }
        if let Some(pace) = &mut self.pace {
            let count = audio.len();
            match places {
                _ if std::mem::take(&mut pace.told) => {}
                Some(places) => pace
                    .times
                    .take(places.iter().take(count).map(|f| counted(*f as i64))),
                None => pace.times.enter(counted(frame as i64), count),
            }
        }
        if let Some(told) = &mut self.told {
            let count = audio.len();
            match places {
                _ if std::mem::take(&mut told.placed) => {}
                Some(places) => told.enter(places.iter().take(count).map(|f| *f as i64), true),
                None => told.enter((frame as i64..).take(count), false),
            }
        }
        if let Some(feed) = &mut self.feed {
            feed.enter(frame, audio.len());
        }
        // Stereo balance automation is a gain envelope. Apply each point
        // at its exact frame, including after a held point or a transport
        // jump. Manual knob changes retain the usual glide.
        let balance = self.spec.id == "balance" && self.lines.has(Some(0));
        if balance {
            self.clock = 0;
        }
        while !audio.is_empty() {
            let mut count = if balance { 1 } else { audio.len() };
            let (mut place, mut jumps) = (None, false);
            if let Some(pace) = &self.pace
                && let Some(map) = &pace.map
            {
                let now = &pace.times.now[from..from + count];
                (count, place) = Paced::run(map, now);
                if let Some((frame, _)) = place {
                    let last = pace.last;
                    jumps = last.is_none_or(|l| (frame - l.0).abs() > 1);
                    if jumps || last.is_some_and(|l| l.1 != map.stretch(frame)) {
                        // Between two looks at the controls as well.
                        self.clock = 0;
                    }
                }
            }
            if let Some(told) = &self.told
                && let Some(map) = &told.map
            {
                let now;
                (count, now) = told.run(map, &told.times.now[from..from + count]);
                self.process.tell(now.as_ref());
            }
            if let Some(times) = &self.times {
                let now = &times.now[from..from + count];
                // Under a hand no two have to be neighbours.
                let follows = |a: u64, b: u64| {
                    let hand = places.is_some() && a != NONE && b != NONE;
                    hand || b == if a == NONE { NONE } else { a + 1 }
                };
                // What moves is read afresh where the audio jumps. Until any
                // arrives, it stays where it will be then.
                if !follows(self.last, now[0]) {
                    self.clock = 0;
                }
                let jump = now.windows(2).position(|w| !follows(w[0], w[1]));
                count = jump.map_or(count, |n| n + 1);
                if self.clock == 0 && now[0] != NONE {
                    self.look(now[0]);
                }
            }
            if let Some((frame, _)) = place.filter(|_| self.clock == 0) {
                self.keep_pace(frame);
                if jumps {
                    // Only what plays on glides to its new length.
                    let echoes = self.pace.iter().flat_map(|p| &p.echoes);
                    echoes.for_each(|e| self.current[e.time] = self.want[e.time]);
                    self.process.set(&self.current);
                }
            }
            if self.clock == 0 {
                self.steer(if balance { 1. } else { 0.2 });
                self.clock = if balance { 1 } else { TICK };
            }
            count = count.min(self.clock);
            if let Some(feed) = &mut self.feed {
                feed.play(from, &mut *self.process);
                count = count.min(feed.quiet(from, count));
            }
            if self.until != u64::MAX {
                let end = self.until.saturating_add(self.late);
                self.process.ending(Ending {
                    left: end.saturating_sub(frame + from as u64),
                    fade: self.ramp,
                });
            }
            if self.pace.as_ref().is_some_and(|p| p.map.is_some()) {
                self.process.pace(place.as_ref().map(|p| &p.1));
            }
            let (part, rest) = audio.split_at_mut(count);
            let place = self.key;
            let [key, own] = [keys, own].map(|all| Some(&all.get(place?)?[from..from + count]));
            let linked = beside
                .as_mut()
                .map(|(all, tile)| (Rest { from, ..*all }, &mut tile[from..from + count]));
            self.part(part, key, own, linked);
            if let Some(times) = &self.times {
                self.last = times.now[from + count - 1];
            }
            if let Some(pace) = &mut self.pace
                && let Some(map) = &pace.map
                && let Some(frame) = frame_of(pace.times.now[from + count - 1])
            {
                pace.last = Some((frame, map.stretch(frame)));
            }
            self.clock -= count;
            from += count;
            audio = rest;
        }
    }
    fn part(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
        beside: Option<(Rest<'_>, &mut [Frame])>,
    ) {
        for x in audio.iter_mut().flatten() {
            *x = bounded(*x);
        }
        let held = &mut self.held[..audio.len()];
        for (h, x) in held.iter_mut().zip(audio.iter()) {
            *h = self.dry.step(*x);
        }
        if let Some(meter) = &self.live.tuning {
            meter.capture(audio);
        }
        let reduction = match beside {
            Some((beside, tile)) => self.process.run_bus(audio, key, own, beside, tile),
            None => self.process.run_apart(audio, key, own),
        };
        // Processors work in double precision, so only the result can leave
        // the range. Hold it at the limit, sample by sample.
        let mut broken = false;
        for x in audio.iter_mut().flatten() {
            broken |= x.is_nan();
            *x = bounded(*x);
        }
        if broken {
            self.process.reset();
        }
        let target = self.target();
        if self.blend == target {
            if target == 0. {
                audio.copy_from_slice(&self.held[..audio.len()]);
            }
        } else {
            for (x, dry) in audio.iter_mut().zip(self.held.iter()) {
                self.blend += (target - self.blend).clamp(-self.fade, self.fade);
                let wet = f64::from(self.blend);
                for ch in 0..2 {
                    let mix = f64::from(dry[ch]) * (1. - wet) + f64::from(x[ch]) * wet;
                    x[ch] = mix as f32;
                }
            }
        }
        if target > 0. && reduction < 0. {
            // Positive floats order like their bits, so an integer maximum works.
            self.live
                .reduction
                .fetch_max((-reduction).to_bits(), Relaxed);
        }
    }
}
