//! Built-in processors, their controls and the identities they stand in for.
use super::{
    Identity, PTX_MAKER, PTX_MAKER_MIXED, Process, dynamics, eq, harmonic, impulse, level, motion,
    pedals, room, space, synth, tools, vintage,
};

/// What a plug-in works on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Audio,
    /// Plays the notes of its track.
    Instrument,
    /// Changes notes before an instrument plays them.
    Notes,
    /// Sounds on the beats of the session.
    Beats,
}

pub struct Param {
    pub id: &'static str,
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
    /// Named values for switches and selectors. Empty for continuous controls.
    pub choices: &'static [&'static str],
    /// Frequency and time controls feel even on a logarithmic scale.
    pub log: bool,
    /// Changes latency, so it takes effect when the session is prepared again.
    pub structural: bool,
    /// Not shown. Tells sessions of before, which have to sound as they did.
    pub hidden: bool,
}
impl Param {
    pub fn tidy(&self, value: f32) -> f32 {
        let value = if value.is_finite() {
            value.clamp(self.min, self.max)
        } else {
            self.default
        };
        if self.choices.is_empty() {
            value
        } else {
            value.round()
        }
    }
}
pub struct Spec {
    pub id: &'static str,
    pub name: &'static str,
    /// Matches artwork in assets/plugins.
    pub family: &'static str,
    pub keyed: bool,
    pub params: &'static [Param],
    /// Manufacturer and product codes of the plug-ins this can replace.
    pub replaces: &'static [(&'static str, &'static str)],
    /// Names of plug-ins whose codes are not known, matched for one maker only.
    pub names: &'static [&'static str],
    pub role: Role,
    /// Plays through a sound file chosen by the user.
    pub impulse: bool,
    /// Frames of delay at a rate and settings.
    pub(super) late: fn(f64, &[f32]) -> usize,
    /// Longest delay storage in seconds, all channels together.
    pub(super) storage: f64,
    pub(super) make: fn(f64, &[f32]) -> Box<dyn Process>,
}
/// Processors that handle each channel, share a detector, or explicitly
/// combine the speaker pairs of a native surround bus.
const WIDE: &[&str] = &[
    "eq7",
    "eq1",
    "fold",
    "speakertrim",
    "strip",
    "program",
    "trim",
    "comp",
    "procomp",
    "fet",
    "opto",
    "gate",
    "expander",
    "limiter",
    "bus",
    "chorus",
    "flanger",
    "phaser",
    "ensemble",
    "shifter",
    "pitch",
    "drive",
    "lofi",
    "preamp",
    "warmth",
    "rectifier",
    "adjuster",
    "dither",
];
impl Spec {
    /// Whether it can play on a bus with more than two channels.
    pub fn plays_wide(&self) -> bool {
        WIDE.contains(&self.id)
    }
}
/// Goes by the tempo and the meter of the session. Off in sessions of before.
const FOLLOW: Param = Param {
    structural: true,
    ..switch(super::tempo::SYNC, "Follow tempo", false)
};
const NOTES: &[&str] = &["1/1", "1/2", "1/4", "1/8", "1/16"];
const FEELS: &[&str] = &["Straight", "Dotted", "Triplet"];
/// The usual answers, for entries to build on.
pub(super) const PLAIN: Spec = Spec {
    id: "",
    name: "",
    family: "utility",
    keyed: false,
    params: &[],
    replaces: &[],
    names: &[],
    role: Role::Audio,
    impulse: false,
    late: |_, _| 0,
    storage: 0.01,
    make: |_, _| Box::new(super::Idle),
};

/// Equipment outside, which is in no list of plug-ins.
static EQUIPMENT: Spec = Spec {
    id: crate::HARDWARE,
    name: "Hardware Insert",
    ..PLAIN
};

const fn speaker_levels(output: f32) -> [Param; 37] {
    [
        knob("l_level", "Left level", -45., 12., 0., "dB"),
        switch("l_mute", "Left mute", false),
        switch("l_invert", "Left invert", false),
        knob("r_level", "Right level", -45., 12., 0., "dB"),
        switch("r_mute", "Right mute", false),
        switch("r_invert", "Right invert", false),
        knob("output", "Output", -45., 12., output, "dB"),
        knob("c_level", "Center level", -45., 12., 0., "dB"),
        switch("c_mute", "Center mute", false),
        switch("c_invert", "Center invert", false),
        knob("lfe_level", "LFE level", -45., 12., 0., "dB"),
        switch("lfe_mute", "LFE mute", false),
        switch("lfe_invert", "LFE invert", false),
        knob("ls_level", "Left surround level", -45., 12., 0., "dB"),
        switch("ls_mute", "Left surround mute", false),
        switch("ls_invert", "Left surround invert", false),
        knob("rs_level", "Right surround level", -45., 12., 0., "dB"),
        switch("rs_mute", "Right surround mute", false),
        switch("rs_invert", "Right surround invert", false),
        knob("lsr_level", "Left rear level", -45., 12., 0., "dB"),
        switch("lsr_mute", "Left rear mute", false),
        switch("lsr_invert", "Left rear invert", false),
        knob("rsr_level", "Right rear level", -45., 12., 0., "dB"),
        switch("rsr_mute", "Right rear mute", false),
        switch("rsr_invert", "Right rear invert", false),
        knob("ltf_level", "Left top front level", -45., 12., 0., "dB"),
        switch("ltf_mute", "Left top front mute", false),
        switch("ltf_invert", "Left top front invert", false),
        knob("rtf_level", "Right top front level", -45., 12., 0., "dB"),
        switch("rtf_mute", "Right top front mute", false),
        switch("rtf_invert", "Right top front invert", false),
        knob("ltr_level", "Left top rear level", -45., 12., 0., "dB"),
        switch("ltr_mute", "Left top rear mute", false),
        switch("ltr_invert", "Left top rear invert", false),
        knob("rtr_level", "Right top rear level", -45., 12., 0., "dB"),
        switch("rtr_mute", "Right top rear mute", false),
        switch("rtr_invert", "Right top rear invert", false),
    ]
}

const fn knob(
    id: &'static str,
    name: &'static str,
    min: f32,
    max: f32,
    default: f32,
    unit: &'static str,
) -> Param {
    Param {
        id,
        name,
        min,
        max,
        default,
        unit,
        choices: &[],
        log: false,
        structural: false,
        hidden: false,
    }
}
const fn sweep(
    id: &'static str,
    name: &'static str,
    min: f32,
    max: f32,
    default: f32,
    unit: &'static str,
) -> Param {
    Param {
        log: true,
        ..knob(id, name, min, max, default, unit)
    }
}
const fn pick(
    id: &'static str,
    name: &'static str,
    choices: &'static [&'static str],
    default: f32,
) -> Param {
    Param {
        choices,
        ..knob(id, name, 0., choices.len() as f32 - 1., default, "")
    }
}
const OFF_ON: &[&str] = &["Off", "On"];
const fn switch(id: &'static str, name: &'static str, on: bool) -> Param {
    pick(id, name, OFF_ON, if on { 1. } else { 0. })
}
const SLOPES: &[&str] = &["6 dB/oct", "12 dB/oct", "18 dB/oct", "24 dB/oct"];

const KEY_HP: Param = sweep("key_hp", "Key high pass", 20., 20_000., 20., "Hz");
const KEY_LP: Param = sweep("key_lp", "Key low pass", 20., 20_000., 20_000., "Hz");
const KEY_LISTEN: Param = switch("key_listen", "Key listen", false);

const HP_ON: Param = switch("hp_on", "High pass", false);
const HP_TYPE: Param = pick("hp_type", "Low cut type", &["High pass", "Notch"], 0.);
const HP_FREQ: Param = sweep("hp_freq", "High pass frequency", 20., 8_000., 20., "Hz");
const HP_Q: Param = sweep("hp_q", "Low notch Q", 0.1, 10., 1., "");
const HP_SLOPE: Param = pick("hp_slope", "High pass slope", SLOPES, 1.);
const LP_ON: Param = switch("lp_on", "Low pass", false);
const LP_TYPE: Param = pick("lp_type", "High cut type", &["Low pass", "Notch"], 0.);
const LP_FREQ: Param = sweep(
    "lp_freq",
    "Low pass frequency",
    120.,
    20_000.,
    20_000.,
    "Hz",
);
const LP_Q: Param = sweep("lp_q", "High notch Q", 0.1, 10., 1., "");
const LP_SLOPE: Param = pick("lp_slope", "Low pass slope", SLOPES, 1.);
const LF_ON: Param = switch("lf_on", "Low band", true);
const LF_TYPE: Param = pick("lf_type", "Low type", &["Shelf", "Peak"], 0.);
const LF_FREQ: Param = sweep("lf_freq", "Low frequency", 20., 500., 100., "Hz");
const LF_Q: Param = sweep("lf_q", "Low Q", 0.1, 10., 1., "");
const LF_GAIN: Param = knob("lf_gain", "Low gain", -18., 18., 0., "dB");
const HF_ON: Param = switch("hf_on", "High band", true);
const HF_TYPE: Param = pick("hf_type", "High type", &["Shelf", "Peak"], 0.);
const HF_FREQ: Param = sweep("hf_freq", "High frequency", 1_800., 20_000., 6_000., "Hz");
const HF_Q: Param = sweep("hf_q", "High Q", 0.1, 10., 1., "");
const HF_GAIN: Param = knob("hf_gain", "High gain", -18., 18., 0., "dB");
const LMF_ON: Param = switch("lmf_on", "Low mid band", true);
const LMF_FREQ: Param = sweep("lmf_freq", "Low mid frequency", 40., 1_000., 200., "Hz");
const LMF_Q: Param = sweep("lmf_q", "Low mid Q", 0.1, 10., 1., "");
const LMF_GAIN: Param = knob("lmf_gain", "Low mid gain", -18., 18., 0., "dB");
const MF_ON: Param = switch("mf_on", "Mid band", true);
const MF_FREQ: Param = sweep("mf_freq", "Mid frequency", 125., 8_000., 1_000., "Hz");
const MF_Q: Param = sweep("mf_q", "Mid Q", 0.1, 10., 1., "");
const MF_GAIN: Param = knob("mf_gain", "Mid gain", -18., 18., 0., "dB");
const HMF_ON: Param = switch("hmf_on", "High mid band", true);
const HMF_FREQ: Param = sweep(
    "hmf_freq",
    "High mid frequency",
    200.,
    18_000.,
    2_000.,
    "Hz",
);
const HMF_Q: Param = sweep("hmf_q", "High mid Q", 0.1, 10., 1., "");
const HMF_GAIN: Param = knob("hmf_gain", "High mid gain", -18., 18., 0., "dB");

macro_rules! with_bands {
    ($($first:expr),* $(,)? $(; $($last:expr),* $(,)?)?) => {
        &[$($first,)*
            HP_ON, HP_TYPE, HP_FREQ, HP_Q, HP_SLOPE, LP_ON, LP_TYPE, LP_FREQ, LP_Q, LP_SLOPE,
            LF_ON, LF_TYPE, LF_FREQ, LF_Q, LF_GAIN, HF_ON, HF_TYPE, HF_FREQ, HF_Q, HF_GAIN,
            LMF_ON, LMF_FREQ, LMF_Q, LMF_GAIN, MF_ON, MF_FREQ, MF_Q, MF_GAIN,
            HMF_ON, HMF_FREQ, HMF_Q, HMF_GAIN,
            $($($last,)*)?]
    };
}
const INVERT: Param = switch("invert", "Invert polarity", false);

const BAR: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7", "8"];
const MULTIBAND: &[Param] = &[
    knob("input", "Input", -36., 36., 0., "dB"),
    knob("output", "Output", -36., 12., 0., "dB"),
    sweep("split_1", "First split", 20., 20000., 120., "Hz"),
    sweep("split_2", "Second split", 20., 20000., 1000., "Hz"),
    sweep("split_3", "Third split", 20., 20000., 6000., "Hz"),
    switch("low_on", "Low active", true),
    switch("low_solo", "Low solo", false),
    knob("low_threshold", "Low threshold", -60., 0., -20., "dB"),
    knob("low_slope", "Low slope", 0., 100., 50., "%"),
    knob("low_knee", "Low knee", 0., 30., 6., "dB"),
    sweep("low_attack", "Low attack", 0.05, 200., 30., "ms"),
    sweep("low_release", "Low release", 5., 4000., 200., "ms"),
    knob("low_gain", "Low gain", -24., 24., 0., "dB"),
    knob("low_depth", "Low depth", -36., 36., 0., "dB"),
    switch("low_flip", "Low acts below", false),
    switch("lowmid_on", "Low mid active", true),
    switch("lowmid_solo", "Low mid solo", false),
    knob(
        "lowmid_threshold",
        "Low mid threshold",
        -60.,
        0.,
        -20.,
        "dB",
    ),
    knob("lowmid_slope", "Low mid slope", 0., 100., 50., "%"),
    knob("lowmid_knee", "Low mid knee", 0., 30., 6., "dB"),
    sweep("lowmid_attack", "Low mid attack", 0.05, 200., 20., "ms"),
    sweep("lowmid_release", "Low mid release", 5., 4000., 150., "ms"),
    knob("lowmid_gain", "Low mid gain", -24., 24., 0., "dB"),
    knob("lowmid_depth", "Low mid depth", -36., 36., 0., "dB"),
    switch("lowmid_flip", "Low mid acts below", false),
    switch("highmid_on", "High mid active", true),
    switch("highmid_solo", "High mid solo", false),
    knob(
        "highmid_threshold",
        "High mid threshold",
        -60.,
        0.,
        -20.,
        "dB",
    ),
    knob("highmid_slope", "High mid slope", 0., 100., 50., "%"),
    knob("highmid_knee", "High mid knee", 0., 30., 6., "dB"),
    sweep("highmid_attack", "High mid attack", 0.05, 200., 10., "ms"),
    sweep("highmid_release", "High mid release", 5., 4000., 100., "ms"),
    knob("highmid_gain", "High mid gain", -24., 24., 0., "dB"),
    knob("highmid_depth", "High mid depth", -36., 36., 0., "dB"),
    switch("highmid_flip", "High mid acts below", false),
    switch("high_on", "High active", true),
    switch("high_solo", "High solo", false),
    knob("high_threshold", "High threshold", -60., 0., -20., "dB"),
    knob("high_slope", "High slope", 0., 100., 50., "%"),
    knob("high_knee", "High knee", 0., 30., 6., "dB"),
    sweep("high_attack", "High attack", 0.05, 200., 5., "ms"),
    sweep("high_release", "High release", 5., 4000., 80., "ms"),
    knob("high_gain", "High gain", -24., 24., 0., "dB"),
    knob("high_depth", "High depth", -36., 36., 0., "dB"),
    switch("high_flip", "High acts below", false),
];
const SOUNDS: &[&str] = &[
    "Pad", "Strings", "Brass", "Lead", "Bass", "Pluck", "Keys", "Bell", "Organ",
];
const LAYERS: &[Param] = &[
    knob("attack", "Attack", -100., 100., 0., ""),
    knob("decay", "Decay", -100., 100., 0., ""),
    knob("release", "Release", -100., 100., 0., ""),
    knob("cutoff", "Cutoff", -100., 100., 0., ""),
    knob("envelope", "Envelope to cutoff", -100., 100., 0., ""),
    knob("level", "Level", -48., 12., 0., "dB"),
    knob("bend", "Bend range", 0., 24., 2., "st"),
    switch("a_on", "Part A", true),
    pick("a_sound", "Sound A", SOUNDS, 0.),
    knob("a_level", "Level A", -48., 12., 0., "dB"),
    knob("a_pan", "Pan A", -100., 100., 0., ""),
    knob("a_transpose", "Transpose A", -36., 36., 0., "st"),
    knob("a_low", "Lowest key A", 0., 127., 0., ""),
    knob("a_high", "Highest key A", 0., 127., 127., ""),
    switch("b_on", "Part B", false),
    pick("b_sound", "Sound B", SOUNDS, 0.),
    knob("b_level", "Level B", -48., 12., 0., "dB"),
    knob("b_pan", "Pan B", -100., 100., 0., ""),
    knob("b_transpose", "Transpose B", -36., 36., 0., "st"),
    knob("b_low", "Lowest key B", 0., 127., 0., ""),
    knob("b_high", "Highest key B", 0., 127., 127., ""),
    switch("c_on", "Part C", false),
    pick("c_sound", "Sound C", SOUNDS, 0.),
    knob("c_level", "Level C", -48., 12., 0., "dB"),
    knob("c_pan", "Pan C", -100., 100., 0., ""),
    knob("c_transpose", "Transpose C", -36., 36., 0., "st"),
    knob("c_low", "Lowest key C", 0., 127., 0., ""),
    knob("c_high", "Highest key C", 0., 127., 127., ""),
    switch("d_on", "Part D", false),
    pick("d_sound", "Sound D", SOUNDS, 0.),
    knob("d_level", "Level D", -48., 12., 0., "dB"),
    knob("d_pan", "Pan D", -100., 100., 0., ""),
    knob("d_transpose", "Transpose D", -36., 36., 0., "st"),
    knob("d_low", "Lowest key D", 0., 127., 0., ""),
    knob("d_high", "Highest key D", 0., 127., 127., ""),
];
const HITS: &[&str] = &[
    "Empty",
    "Kick",
    "Snare",
    "Clap",
    "Rim",
    "Closed hat",
    "Open hat",
    "Low tom",
    "Middle tom",
    "High tom",
    "Crash",
    "Ride",
    "Cowbell",
    "Shaker",
    "Conga",
];
const DRUMS: &[Param] = &[
    knob("level", "Level", -48., 12., 0., "dB"),
    pick("pad_1", "Pad 1", HITS, 1.),
    knob("pad_1_level", "Level 1", -48., 12., 0., "dB"),
    knob("pad_1_tune", "Tuning 1", -24., 24., 0., "st"),
    knob("pad_1_length", "Length 1", 10., 400., 100., "%"),
    knob("pad_1_pan", "Pan 1", -100., 100., 0., ""),
    pick("pad_2", "Pad 2", HITS, 4.),
    knob("pad_2_level", "Level 2", -48., 12., 0., "dB"),
    knob("pad_2_tune", "Tuning 2", -24., 24., 0., "st"),
    knob("pad_2_length", "Length 2", 10., 400., 100., "%"),
    knob("pad_2_pan", "Pan 2", -100., 100., 0., ""),
    pick("pad_3", "Pad 3", HITS, 2.),
    knob("pad_3_level", "Level 3", -48., 12., 0., "dB"),
    knob("pad_3_tune", "Tuning 3", -24., 24., 0., "st"),
    knob("pad_3_length", "Length 3", 10., 400., 100., "%"),
    knob("pad_3_pan", "Pan 3", -100., 100., 0., ""),
    pick("pad_4", "Pad 4", HITS, 3.),
    knob("pad_4_level", "Level 4", -48., 12., 0., "dB"),
    knob("pad_4_tune", "Tuning 4", -24., 24., 0., "st"),
    knob("pad_4_length", "Length 4", 10., 400., 100., "%"),
    knob("pad_4_pan", "Pan 4", -100., 100., 0., ""),
    pick("pad_5", "Pad 5", HITS, 1.),
    knob("pad_5_level", "Level 5", -48., 12., 0., "dB"),
    knob("pad_5_tune", "Tuning 5", -24., 24., 0., "st"),
    knob("pad_5_length", "Length 5", 10., 400., 100., "%"),
    knob("pad_5_pan", "Pan 5", -100., 100., 0., ""),
    pick("pad_6", "Pad 6", HITS, 5.),
    knob("pad_6_level", "Level 6", -48., 12., 0., "dB"),
    knob("pad_6_tune", "Tuning 6", -24., 24., 0., "st"),
    knob("pad_6_length", "Length 6", 10., 400., 100., "%"),
    knob("pad_6_pan", "Pan 6", -100., 100., 0., ""),
    pick("pad_7", "Pad 7", HITS, 7.),
    knob("pad_7_level", "Level 7", -48., 12., 0., "dB"),
    knob("pad_7_tune", "Tuning 7", -24., 24., 0., "st"),
    knob("pad_7_length", "Length 7", 10., 400., 100., "%"),
    knob("pad_7_pan", "Pan 7", -100., 100., 0., ""),
    pick("pad_8", "Pad 8", HITS, 5.),
    knob("pad_8_level", "Level 8", -48., 12., 0., "dB"),
    knob("pad_8_tune", "Tuning 8", -24., 24., 0., "st"),
    knob("pad_8_length", "Length 8", 10., 400., 100., "%"),
    knob("pad_8_pan", "Pan 8", -100., 100., 0., ""),
    pick("pad_9", "Pad 9", HITS, 8.),
    knob("pad_9_level", "Level 9", -48., 12., 0., "dB"),
    knob("pad_9_tune", "Tuning 9", -24., 24., 0., "st"),
    knob("pad_9_length", "Length 9", 10., 400., 100., "%"),
    knob("pad_9_pan", "Pan 9", -100., 100., 0., ""),
    pick("pad_10", "Pad 10", HITS, 6.),
    knob("pad_10_level", "Level 10", -48., 12., 0., "dB"),
    knob("pad_10_tune", "Tuning 10", -24., 24., 0., "st"),
    knob("pad_10_length", "Length 10", 10., 400., 100., "%"),
    knob("pad_10_pan", "Pan 10", -100., 100., 0., ""),
    pick("pad_11", "Pad 11", HITS, 9.),
    knob("pad_11_level", "Level 11", -48., 12., 0., "dB"),
    knob("pad_11_tune", "Tuning 11", -24., 24., 0., "st"),
    knob("pad_11_length", "Length 11", 10., 400., 100., "%"),
    knob("pad_11_pan", "Pan 11", -100., 100., 0., ""),
    pick("pad_12", "Pad 12", HITS, 10.),
    knob("pad_12_level", "Level 12", -48., 12., 0., "dB"),
    knob("pad_12_tune", "Tuning 12", -24., 24., 0., "st"),
    knob("pad_12_length", "Length 12", 10., 400., 100., "%"),
    knob("pad_12_pan", "Pan 12", -100., 100., 0., ""),
    pick("pad_13", "Pad 13", HITS, 11.),
    knob("pad_13_level", "Level 13", -48., 12., 0., "dB"),
    knob("pad_13_tune", "Tuning 13", -24., 24., 0., "st"),
    knob("pad_13_length", "Length 13", 10., 400., 100., "%"),
    knob("pad_13_pan", "Pan 13", -100., 100., 0., ""),
    pick("pad_14", "Pad 14", HITS, 12.),
    knob("pad_14_level", "Level 14", -48., 12., 0., "dB"),
    knob("pad_14_tune", "Tuning 14", -24., 24., 0., "st"),
    knob("pad_14_length", "Length 14", 10., 400., 100., "%"),
    knob("pad_14_pan", "Pan 14", -100., 100., 0., ""),
    pick("pad_15", "Pad 15", HITS, 13.),
    knob("pad_15_level", "Level 15", -48., 12., 0., "dB"),
    knob("pad_15_tune", "Tuning 15", -24., 24., 0., "st"),
    knob("pad_15_length", "Length 15", 10., 400., 100., "%"),
    knob("pad_15_pan", "Pan 15", -100., 100., 0., ""),
    pick("pad_16", "Pad 16", HITS, 14.),
    knob("pad_16_level", "Level 16", -48., 12., 0., "dB"),
    knob("pad_16_tune", "Tuning 16", -24., 24., 0., "st"),
    knob("pad_16_length", "Length 16", 10., 400., 100., "%"),
    knob("pad_16_pan", "Pan 16", -100., 100., 0., ""),
];
const STACK: &[Param] = &[
    switch("note_1", "Note 1", true),
    knob("note_1_offset", "Offset 1", -24., 24., 0., "st"),
    knob("note_1_velocity", "Velocity 1", 1., 200., 100., "%"),
    knob("note_1_chance", "Probability 1", 0., 100., 100., "%"),
    switch("note_2", "Note 2", false),
    knob("note_2_offset", "Offset 2", -24., 24., 0., "st"),
    knob("note_2_velocity", "Velocity 2", 1., 200., 100., "%"),
    knob("note_2_chance", "Probability 2", 0., 100., 100., "%"),
    switch("note_3", "Note 3", false),
    knob("note_3_offset", "Offset 3", -24., 24., 0., "st"),
    knob("note_3_velocity", "Velocity 3", 1., 200., 100., "%"),
    knob("note_3_chance", "Probability 3", 0., 100., 100., "%"),
    switch("note_4", "Note 4", false),
    knob("note_4_offset", "Offset 4", -24., 24., 0., "st"),
    knob("note_4_velocity", "Velocity 4", 1., 200., 100., "%"),
    knob("note_4_chance", "Probability 4", 0., 100., 100., "%"),
    switch("note_5", "Note 5", false),
    knob("note_5_offset", "Offset 5", -24., 24., 0., "st"),
    knob("note_5_velocity", "Velocity 5", 1., 200., 100., "%"),
    knob("note_5_chance", "Probability 5", 0., 100., 100., "%"),
    switch("note_6", "Note 6", false),
    knob("note_6_offset", "Offset 6", -24., 24., 0., "st"),
    knob("note_6_velocity", "Velocity 6", 1., 200., 100., "%"),
    knob("note_6_chance", "Probability 6", 0., 100., 100., "%"),
    switch("note_7", "Note 7", false),
    knob("note_7_offset", "Offset 7", -24., 24., 0., "st"),
    knob("note_7_velocity", "Velocity 7", 1., 200., 100., "%"),
    knob("note_7_chance", "Probability 7", 0., 100., 100., "%"),
    switch("note_8", "Note 8", false),
    knob("note_8_offset", "Offset 8", -24., 24., 0., "st"),
    knob("note_8_velocity", "Velocity 8", 1., 200., 100., "%"),
    knob("note_8_chance", "Probability 8", 0., 100., 100., "%"),
    switch("note_9", "Note 9", false),
    knob("note_9_offset", "Offset 9", -24., 24., 0., "st"),
    knob("note_9_velocity", "Velocity 9", 1., 200., 100., "%"),
    knob("note_9_chance", "Probability 9", 0., 100., 100., "%"),
];

pub static CATALOG: &[Spec] = &[
    Spec {
        id: "strip",
        name: "Bro Strip",
        family: "dynamics",
        keyed: true,
        params: with_bands![
            knob("trim", "Input trim", -36., 36., 0., "dB"),
            INVERT,
            knob("output", "Output", -96., 12., 0., "dB"),
            pick("order", "Order", &["Dynamics first", "EQ first"], 0.),
            switch("eq_on", "EQ", true),
            switch("gate_on", "Expander", false),
            switch("comp_on", "Compressor", false),
            knob("gate_threshold", "Expander threshold", -96., 0., -48., "dB"),
            sweep("gate_ratio", "Expander ratio", 1., 100., 2., ":1"),
            sweep("gate_attack", "Expander attack", 0.01, 300., 2., "ms"),
            sweep("gate_hold", "Expander hold", 5., 4_000., 50., "ms"),
            sweep("gate_release", "Expander release", 5., 4_000., 100., "ms"),
            knob("gate_range", "Expander depth", -96., 0., -40., "dB"),
            knob("gate_knee", "Expander knee", 0., 30., 0., "dB"),
            knob(
                "comp_threshold",
                "Compressor threshold",
                -60.,
                0.,
                -24.,
                "dB"
            ),
            sweep("comp_ratio", "Compressor ratio", 1., 100., 3., ":1"),
            sweep("comp_attack", "Compressor attack", 0.01, 300., 10., "ms"),
            sweep("comp_release", "Compressor release", 5., 4_000., 80., "ms"),
            knob("comp_knee", "Compressor knee", 0., 30., 0., "dB"),
            knob("comp_gain", "Compressor gain", 0., 40., 0., "dB"),
            knob("comp_depth", "Most reduction", 0., 100., 100., "dB"),
            KEY_HP,
            KEY_LP,
            KEY_LISTEN;
            switch("fader_on","Fader",true),
            pick("fader_position","Fader position",&["Post","Pre"],0.),
            knob("gate_hysteresis","Expander hysteresis",0.,30.,0.,"dB"),
            pick("key_source","Key source",&["Auto","Internal","Key"],0.),
            pick("key_detection","Key detection",&["Peak","Average"],0.),
            switch("focus_on","Sidechain filter",false),
            pick("focus_type","Sidechain filter type",&["Low pass","High pass","Notch","Band pass"],0.),
            sweep("focus_frequency","Sidechain filter frequency",20.,20_000.,1000.,"Hz"),
            switch("all_linked","All-Linked",false),
        ],
        replaces: &[(PTX_MAKER, "ChSt")],
        storage: 0.01,
        make: |rate, _| Box::new(dynamics::Strip::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "eq7",
        name: "Bro EQ 7",
        family: "eq",
        keyed: false,
        params: with_bands![
            knob("input", "Input", -36., 12., 0., "dB"),
            knob("output", "Output", -36., 12., 0., "dB"),
            INVERT,
        ],
        replaces: &[("Digi", "47e3")],
        storage: 0.01,
        make: |rate, _| Box::new(eq::Seven::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "eq1",
        name: "Bro EQ 1",
        family: "eq",
        keyed: false,
        params: &[
            pick(
                "type",
                "Type",
                &[
                    "High pass",
                    "Notch",
                    "High shelf",
                    "Low shelf",
                    "Peak",
                    "Low pass",
                ],
                4.,
            ),
            sweep("freq", "Frequency", 20., 20_000., 1_000., "Hz"),
            sweep("q", "Q", 0.1, 10., 1., ""),
            knob("gain", "Gain", -18., 18., 0., "dB"),
            pick("slope", "Slope", SLOPES, 1.),
            knob("input", "Input", -36., 12., 0., "dB"),
            INVERT,
        ],
        replaces: &[("Digi", "1be3")],
        storage: 0.01,
        make: |rate, _| Box::new(eq::Single::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "comp",
        name: "Bro Comp",
        family: "dynamics",
        keyed: true,
        params: &[
            knob("threshold", "Threshold", -60., 0., -24., "dB"),
            sweep("ratio", "Ratio", 1., 100., 3., ":1"),
            sweep("attack", "Attack", 0.01, 300., 10., "ms"),
            sweep("release", "Release", 5., 4_000., 80., "ms"),
            knob("knee", "Knee", 0., 30., 0., "dB"),
            knob("gain", "Gain", 0., 40., 0., "dB"),
            knob("depth", "Most reduction", 0., 100., 100., "dB"),
            KEY_HP,
            KEY_LP,
            KEY_LISTEN,
        ],
        replaces: &[("Digi", "dn3c")],
        storage: 0.01,
        make: |rate, _| Box::new(dynamics::Compressor::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "procomp",
        name: "Bro Pro Comp",
        family: "dynamics",
        keyed: true,
        params: &[
            knob("input", "Input", -36., 36., 0., "dB"),
            knob("output", "Output", -36., 36., 0., "dB"),
            knob("dry", "Dry mix", 0., 100., 0., "%"),
            knob("threshold", "Threshold", -60., 0., -24., "dB"),
            sweep("ratio", "Ratio", 1., 100., 3., ":1"),
            sweep("attack", "Attack", 0.01, 300., 10., "ms"),
            sweep("release", "Release", 5., 4_000., 80., "ms"),
            knob("knee", "Knee", 0., 30., 15., "dB"),
            knob("gain", "Makeup gain", 0., 40., 0., "dB"),
            knob("depth", "Most reduction", 0., 100., 100., "dB"),
            KEY_HP,
            KEY_LP,
            KEY_LISTEN,
        ],
        replaces: &[(PTX_MAKER, "PrCm")],
        storage: 0.01,
        make: |rate, _| Box::new(vintage::Modern::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "fet",
        name: "Bro 76",
        family: "dynamics",
        keyed: false,
        params: &[
            knob("input", "Input", -60., 0., -30., "dB"),
            knob("output", "Output", -60., 0., -18., "dB"),
            sweep("attack", "Attack", 20., 800., 200., "µs"),
            sweep("release", "Release", 50., 1_100., 200., "ms"),
            pick("ratio", "Ratio", &["4:1", "8:1", "12:1", "20:1", "All"], 0.),
        ],
        replaces: &[("BFD ", "1176"), ("BFD ", "MC77")],
        storage: 0.01,
        make: |rate, _| Box::new(vintage::Fet::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "opto",
        name: "Bro Opto",
        family: "dynamics",
        keyed: false,
        params: &[
            knob("reduction", "Peak reduction", 0., 100., 30., ""),
            knob("gain", "Gain", 0., 100., 40., ""),
            pick("limit", "Mode", &["Compress", "Limit"], 0.),
            knob("emphasis", "Less lows in the detector", 0., 100., 0., "%"),
            pick("speed", "Speed", &["Tube", "Solid state"], 0.),
        ],
        replaces: &[("BFD ", "LA2A"), ("BFD ", "LA3A")],
        storage: 0.01,
        make: |rate, _| Box::new(vintage::Opto::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "program",
        name: "Bro Program EQ",
        family: "eq",
        keyed: false,
        params: &[
            pick(
                "low_freq",
                "Low frequency",
                &["20 Hz", "30 Hz", "60 Hz", "100 Hz"],
                2.,
            ),
            knob("low_boost", "Low boost", 0., 10., 0., ""),
            knob("low_cut", "Low cut", 0., 10., 0., ""),
            pick(
                "high_freq",
                "High frequency",
                &[
                    "3 kHz", "4 kHz", "5 kHz", "8 kHz", "10 kHz", "12 kHz", "16 kHz",
                ],
                3.,
            ),
            knob("bandwidth", "Bandwidth", 0., 10., 5., ""),
            knob("high_boost", "High boost", 0., 10., 0., ""),
            knob("high_cut", "High cut", 0., 10., 0., ""),
            pick(
                "cut_freq",
                "High cut frequency",
                &["5 kHz", "10 kHz", "20 kHz"],
                1.,
            ),
        ],
        replaces: &[("BFD ", "EQP1")],
        storage: 0.01,
        make: |rate, _| Box::new(vintage::Program::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "gate",
        name: "Bro Gate",
        family: "dynamics",
        keyed: true,
        params: &[
            knob("threshold", "Threshold", -96., 0., -48., "dB"),
            sweep("ratio", "Ratio", 1., 100., 2., ":1"),
            sweep("attack", "Attack", 0.01, 300., 2., "ms"),
            sweep("hold", "Hold", 5., 4_000., 50., "ms"),
            sweep("release", "Release", 5., 4_000., 100., "ms"),
            knob("range", "Range", -96., 0., -40., "dB"),
            knob("knee", "Knee", 0., 30., 0., "dB"),
            Param {
                structural: true,
                ..switch("look_ahead", "Look ahead", false)
            },
            KEY_HP,
            KEY_LP,
            KEY_LISTEN,
        ],
        replaces: &[("Digi", "dn3e")],
        storage: 0.01,
        late: |rate, p| dynamics::look_ahead_frames(rate, p[7] > 0.5),
        make: |rate, p| Box::new(dynamics::Gate::new(rate, p[7] > 0.5)),
        ..PLAIN
    },
    Spec {
        id: "deesser",
        name: "Bro De-Esser",
        family: "dynamics",
        keyed: false,
        params: &[
            sweep("freq", "Frequency", 500., 16_000., 5_000., "Hz"),
            knob("range", "Range", -40., 0., -12., "dB"),
            switch("high_only", "High frequencies only", true),
            switch("listen", "Listen", false),
        ],
        replaces: &[("Digi", "dn3d")],
        storage: 0.01,
        make: |rate, _| Box::new(dynamics::DeEsser::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "verb",
        name: "Bro Verb",
        family: "reverb",
        keyed: false,
        params: &[
            knob("gain", "Input", -24., 0., -4., "dB"),
            knob("mix", "Mix", 0., 100., 100., "%"),
            pick(
                "algorithm",
                "Algorithm",
                &[
                    "Hall",
                    "Church",
                    "Plate",
                    "Room 1",
                    "Room 2",
                    "Ambient",
                    "Nonlinear",
                ],
                0.,
            ),
            pick("size", "Size", &["Small", "Medium", "Large"], 2.),
            knob("diffusion", "Diffusion", 0., 100., 87., "%"),
            sweep("decay", "Decay (60 s holds)", 0.1, 60., 2.3, "s"),
            knob("pre_delay", "Pre-delay", 0., 300., 0., "ms"),
            sweep("hf_cut", "High frequency cut", 200., 20_000., 15_000., "Hz"),
            sweep("low_pass", "Low pass", 200., 20_000., 20_000., "Hz"),
        ],
        replaces: &[("Digi", "Rvrb"), ("Digi", "SRvb")],
        storage: 4.,
        make: |rate, _| Box::new(space::Reverb::new(rate)),
        names: &["AIR Reverb"],
        ..PLAIN
    },
    Spec {
        id: "moddelay",
        name: "Bro Mod Delay",
        family: "delay",
        keyed: false,
        params: &[
            knob("l_delay", "Left delay", 0., 5_000., 250., "ms"),
            knob("l_feedback", "Left feedback", -100., 100., 0., "%"),
            sweep("l_lpf", "Left low pass", 10., 22_000., 22_000., "Hz"),
            knob("l_rate", "Left rate", 0., 20., 0., "Hz"),
            knob("l_depth", "Left depth", 0., 100., 0., "%"),
            knob("l_mix", "Left mix", 0., 100., 50., "%"),
            knob("l_gain", "Left output", -24., 12., 0., "dB"),
            knob("r_delay", "Right delay", 0., 5_000., 250., "ms"),
            knob("r_feedback", "Right feedback", -100., 100., 0., "%"),
            sweep("r_lpf", "Right low pass", 10., 22_000., 22_000., "Hz"),
            knob("r_rate", "Right rate", 0., 20., 0., "Hz"),
            knob("r_depth", "Right depth", 0., 100., 0., "%"),
            knob("r_mix", "Right mix", 0., 100., 50., "%"),
            knob("r_gain", "Right output", -24., 12., 0., "dB"),
            switch("l_invert", "Left invert", false),
            switch("r_invert", "Right invert", false),
            FOLLOW,
            pick("l_note", "Left note", NOTES, 2.),
            pick("l_feel", "Left value", FEELS, 0.),
            knob("l_groove", "Left groove", -100., 100., 0., "%"),
            pick("r_note", "Right note", NOTES, 2.),
            pick("r_feel", "Right value", FEELS, 0.),
            knob("r_groove", "Right groove", -100., 100., 0., "%"),
            switch("link", "Link", false),
        ],
        replaces: &[(PTX_MAKER_MIXED, "mdl3")],
        storage: 10.1,
        make: |rate, _| Box::new(space::ModDelay::new(rate)),
        names: &[
            "Mod Delay II",
            "AIR Dynamic Delay",
            "moogerfooger Analog Delay",
        ],
        ..PLAIN
    },
    Spec {
        id: "chorus",
        name: "Bro Chorus",
        family: "modulation",
        keyed: false,
        params: &[
            knob("mix", "Mix", 0., 100., 50., "%"),
            pick("mode", "Mode", &["Chorus", "Vibrato"], 0.),
            knob("intensity", "Chorus intensity", 0., 10., 5., ""),
            knob("depth", "Vibrato depth", 0., 10., 5., ""),
            knob("rate", "Vibrato rate", 0., 10., 5., ""),
        ],
        replaces: &[("Digi", "Chor")],
        storage: 0.05,
        make: |rate, _| Box::new(pedals::Chorus::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "flanger",
        name: "Bro Flanger",
        family: "modulation",
        keyed: false,
        params: &[
            knob("mix", "Mix", 0., 100., 100., "%"),
            knob("speed", "Speed", 0., 10., 0.5, "Hz"),
            knob("depth", "Depth", 0., 10., 5., ""),
            knob("feedback", "Feedback", -99., 99., 25., "%"),
            knob("pre_delay", "Pre-delay", 0., 30., 1., "ms"),
        ],
        replaces: &[("Digi", "Flng")],
        storage: 0.09,
        make: |rate, _| Box::new(pedals::Flanger::new(rate)),
        names: &["AIR Flanger"],
        ..PLAIN
    },
    Spec {
        id: "tapeecho",
        name: "Bro Tape Echo",
        family: "delay",
        keyed: false,
        params: &[
            knob("input", "Input trim", 0., 4., 1., "x"),
            knob("output", "Output trim", 0., 4., 1., "x"),
            knob("mix", "Mix", 0., 100., 30., "%"),
            sweep("delay", "Delay", 10., 2_600., 375., "ms"),
            knob("feedback", "Feedback", 0., 10., 4., ""),
            knob("record", "Record level", 0., 10., 3., ""),
            knob("wow", "Wow and flutter", 0., 2., 0.35, "%"),
            knob("tilt", "Tone", 0., 10., 5., ""),
            switch("hiss", "Tape hiss", false),
            FOLLOW,
            pick(
                "note",
                "Note",
                &["1/1", "1/2", "1/4", "1/8", "1/16", "1/32"],
                2.,
            ),
            pick("feel", "Value", FEELS, 0.),
        ],
        replaces: &[("Digi", "EcPl")],
        storage: 5.4,
        make: |rate, _| Box::new(pedals::Echo::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "drive",
        name: "Bro Drive",
        family: "harmonic",
        keyed: false,
        params: &[
            pick("voice", "Voice", &["Warm", "Hard"], 0.),
            knob("drive", "Drive", 0., 10., 4., ""),
            knob("tone", "Tone", 0., 10., 5., ""),
            knob("level", "Level", 0., 10., 5., ""),
            knob("mix", "Mix", 0., 100., 100., "%"),
            knob("input", "Input trim", 0., 4., 1., "x"),
            knob("output", "Output trim", 0., 4., 1., "x"),
        ],
        replaces: &[("Digi", "GJRC"), ("Digi", "BkOp")],
        storage: 0.01,
        make: |rate, _| Box::new(pedals::Drive::new(rate)),
        names: &["AIR Distortion"],
        ..PLAIN
    },
    Spec {
        id: "lofi",
        name: "Bro Lo-Fi",
        family: "harmonic",
        keyed: false,
        params: &[
            sweep("rate", "Sample rate", 700., 192_000., 192_000., "Hz"),
            knob("bits", "Bits", 2., 24., 24., ""),
            switch("anti_alias", "Anti-alias", true),
            knob("distortion", "Distortion", 0., 100., 0., "%"),
            knob("saturation", "Saturation", 0., 100., 0., "%"),
            knob("noise", "Noise", 0., 100., 0., "%"),
        ],
        replaces: &[("Digi", "LoFi")],
        storage: 0.01,
        make: |rate, _| Box::new(space::Crush::new(rate)),
        names: &["AIR Lo-Fi"],
        ..PLAIN
    },
    Spec {
        id: "trim",
        name: "Bro Trim",
        family: "utility",
        keyed: false,
        params: &[
            knob("gain", "Gain", -96., 12., 0., "dB"),
            pick("range", "Range", &["+6 dB", "+12 dB"], 0.),
            INVERT,
            switch("mute", "Mute", false),
        ],
        replaces: &[("Digi", "Trim")],
        storage: 0.01,
        make: |_, _| Box::new(eq::Trim::new()),
        ..PLAIN
    },
    Spec {
        id: "tape",
        name: "Bro Tape",
        family: "harmonic",
        params: &[
            knob("drive", "Drive", -12., 12., 0., "dB"),
            knob("output", "Output", -12., 12., 0., "dB"),
            pick("machine", "Machine", &["Round", "Clear", "Narrow"], 1.),
            pick("formula", "Formula", &["Classic", "High output"], 0.),
            pick("speed", "Speed", &["7.5 ips", "15 ips", "30 ips"], 1.),
            knob("noise", "Noise", -84., -24., -84., "dB"),
            knob("bias", "Bias", -6., 6., 0., "dB"),
            pick(
                "calibration",
                "Calibration",
                &["+3 dB", "+6 dB", "+9 dB"],
                1.,
            ),
        ],
        replaces: &[("Digi", "TpSt")],
        make: |rate, _| Box::new(harmonic::Tape::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "preamp",
        name: "Bro Preamp",
        family: "harmonic",
        params: &[
            knob("preamp", "Preamp", 0., 10., 5., ""),
            knob("buzz", "Buzz", 0., 10., 5., ""),
            knob("punch", "Punch", 0., 10., 5., ""),
            knob("crunch", "Crunch", 0., 10., 5., ""),
            knob("drive", "Drive", 0., 10., 3., ""),
            knob("low", "Low", -12., 12., 0., "dB"),
            knob("high", "High", -12., 12., 0., "dB"),
            knob("level", "Level", 0., 10., 5., ""),
        ],
        replaces: &[("BFD ", "PSA1")],
        make: |rate, _| Box::new(harmonic::Preamp::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "amp",
        name: "Bro Amp",
        family: "harmonic",
        params: &[
            knob("input", "Input", -60., 18., 0., "dB"),
            knob("output", "Output", -60., 18., 0., "dB"),
            knob("gate", "Gate threshold (-90 is off)", -90., 0., -90., "dB"),
            sweep("gate_release", "Gate release", 1., 3000., 100., "ms"),
            switch("amp_on", "Amplifier", true),
            pick("voice", "Voice", &["Clean", "Edge", "Crunch", "Lead"], 1.),
            knob("gain1", "Gain 1", 0., 10., 5., ""),
            knob("gain2", "Gain 2", 0., 10., 5., ""),
            knob("bass", "Bass", 0., 10., 5., ""),
            knob("middle", "Middle", 0., 10., 5., ""),
            knob("treble", "Treble", 0., 10., 5., ""),
            knob("presence", "Presence", 0., 10., 5., ""),
            knob("master", "Master", 0., 10., 5., ""),
            switch("bright", "Bright", false),
            knob("tremolo", "Tremolo depth", 0., 10., 0., ""),
            knob("tremolo_rate", "Tremolo rate", 0., 10., 5., ""),
            switch("cab_on", "Cabinet", true),
            pick(
                "cabinet",
                "Cabinet type",
                &[
                    "1 x 12",
                    "2 x 12 open",
                    "4 x 12 closed",
                    "4 x 12 bright",
                    "4 x 10 bass",
                ],
                1.,
            ),
            knob("breakup", "Speaker breakup", 0., 10., 0., ""),
        ],
        replaces: &[("Digi", "Elmk")],
        names: &["Eleven", "Eleven Lite", "Eleven Free"],
        make: |rate, _| Box::new(harmonic::Amp::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "warmth",
        name: "Bro Warmth",
        family: "harmonic",
        params: &[
            knob("drive", "Drive", -6., 6., 0., ""),
            knob("tone", "Tone", -6., 6., 0., ""),
        ],
        replaces: &[("Digi", "pcok")],
        make: |rate, _| Box::new(harmonic::Warmth::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "rectifier",
        name: "Bro Rectifier",
        family: "harmonic",
        params: &[
            sweep("pre", "Pre filter", 43., 22000., 22000., "Hz"),
            pick(
                "kind",
                "Rectify",
                &["Positive", "Negative", "Alternating", "Alternating peak"],
                0.,
            ),
            knob("gain", "Gain", -18., 18., 0., "dB"),
            sweep("post", "Post filter", 43., 22000., 22000., "Hz"),
            knob("mix", "Mix", 0., 100., 100., "%"),
        ],
        names: &["Recti-Fi"],
        make: |rate, _| Box::new(harmonic::Rectifier::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "ensemble",
        name: "Bro Ensemble",
        family: "modulation",
        params: &[
            sweep("rate", "Rate", 0.01, 10., 1., "Hz"),
            knob("depth", "Depth", 0., 24., 4., "ms"),
            pick("wave", "Wave", &["Sine", "Triangle"], 0.),
            knob("phase", "Phase between the sides", 0., 180., 90., "deg"),
            knob("feedback", "Feedback", 0., 95., 0., "%"),
            knob("pre_delay", "Pre-delay", 0., 24., 8., "ms"),
            knob("mix", "Mix", 0., 100., 50., "%"),
        ],
        replaces: &[("Wzoo", "Chor")],
        storage: 0.13,
        make: |rate, _| Box::new(motion::Ensemble::new(rate)),
        names: &["AIR Ensemble", "AIR Multi-Chorus"],
        ..PLAIN
    },
    Spec {
        id: "shifter",
        name: "Bro Shifter",
        family: "pitch",
        params: &[
            pick("mode", "Mode", &["Up", "Down", "Up and down", "Stereo"], 0.),
            sweep("freq", "Frequency", 0.01, 10000., 0.316, "Hz"),
            knob("feedback", "Feedback", 0., 100., 0., "%"),
            knob("mix", "Mix", 0., 100., 100., "%"),
        ],
        replaces: &[("Wzoo", "FrqS")],
        make: |rate, _| Box::new(motion::Shifter::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "width",
        name: "Bro Width",
        family: "spatial",
        params: &[
            pick("mode", "Mode", &["Widen", "Comb", "Phase"], 0.),
            knob("width", "Width", 0., 200., 100., "%"),
            knob("low", "Low", 0., 200., 100., "%"),
            knob("mid", "Mid", 0., 200., 100., "%"),
            knob("high", "High", 0., 200., 100., "%"),
            knob("delay", "Side delay", 0., 8., 0., "ms"),
            knob("level", "Level", -60., 12., 0., "dB"),
            knob("pan", "Pan", -100., 100., 0., ""),
        ],
        replaces: &[("Wzoo", "Wdth")],
        storage: 0.02,
        make: |rate, _| Box::new(motion::Width::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "autopan",
        name: "Bro Auto Pan",
        family: "spatial",
        keyed: true,
        params: &[
            knob("output", "Output", -24., 12., 0., "dB"),
            knob("width", "Width", 0., 100., 100., "%"),
            knob("manual", "Manual", 0., 100., 50., "%"),
            pick("source", "Source", &["Oscillator", "Envelope"], 0.),
            pick("path", "Path", &["Left to right", "Right to left"], 0.),
            sweep("tempo", "Tempo", 20., 300., 120., "BPM"),
            pick(
                "duration",
                "Duration",
                &[
                    "1/16", "1/8", "1 beat", "2 beats", "1 bar", "2 bars", "4 bars",
                ],
                4.,
            ),
            pick(
                "wave",
                "Wave",
                &[
                    "Sine",
                    "Triangle",
                    "Ramp up",
                    "Ramp down",
                    "Square",
                    "Random",
                ],
                0.,
            ),
            switch("single", "Single sweep", false),
            switch("trigger", "Envelope trigger", false),
            knob("threshold", "Threshold", -60., 0., -20., "dB"),
            sweep("attack", "Attack", 0.1, 1000., 10., "ms"),
            sweep("release", "Release", 1., 5000., 20., "ms"),
            FOLLOW,
            switch("restart", "Manual trigger", false),
        ],
        replaces: &[("TrLn", "APan")],
        make: |rate, _| Box::new(motion::AutoPan::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "modular",
        name: "Bro Modular",
        family: "modulation",
        params: &[
            knob("input", "Input", -12., 0., 0., "dB"),
            pick(
                "effect",
                "Effect",
                &["Ring", "Freak", "Resonator +", "Resonator -"],
                0.,
            ),
            sweep("freq", "Frequency", 1., 22050., 440., "Hz"),
            knob("amount", "Amount", 0., 100., 50., "%"),
            pick(
                "modulation",
                "Modulation",
                &[
                    "Oscillator",
                    "Envelope",
                    "Sample and hold",
                    "Trigger and hold",
                ],
                0.,
            ),
            knob("depth", "Modulation depth", 0., 100., 0., "%"),
            sweep("rate", "Modulation rate", 0.1, 20., 1., "Hz"),
            knob("threshold", "Trigger threshold", -95., 0., -40., "dB"),
            knob("slewing", "Slewing", 0., 100., 30., "%"),
        ],
        replaces: &[("Digi", "SciF")],
        storage: 0.06,
        make: |rate, _| Box::new(motion::Modular::new(rate)),
        names: &["moogerfooger Ring Mod", "moogerfooger Ring Modulator"],
        ..PLAIN
    },
    Spec {
        id: "ladder",
        name: "Bro Ladder",
        family: "modulation",
        params: &[
            sweep("cutoff", "Cutoff", 20., 20000., 2000., "Hz"),
            knob("resonance", "Resonance", 0., 10., 2., ""),
            pick("poles", "Slope", &["2 poles", "4 poles"], 1.),
            knob("envelope", "Envelope", 0., 10., 0., ""),
            pick("response", "Response", &["Smooth", "Fast"], 0.),
            knob("drive", "Drive", -12., 36., 0., "dB"),
            knob("mix", "Mix", 0., 100., 100., "%"),
        ],
        replaces: &[("BFD ", "LOWP"), ("Wzoo", "VFlt")],
        make: |rate, _| Box::new(motion::Ladder::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "phaser",
        name: "Bro Phaser",
        family: "modulation",
        params: &[
            sweep("rate", "Rate", 0.01, 20., 0.5, "Hz"),
            knob("depth", "Depth", 0., 100., 50., "%"),
            sweep("center", "Center", 50., 8000., 800., "Hz"),
            knob("feedback", "Feedback", -95., 95., 30., "%"),
            pick("stages", "Stages", &["4", "6", "8", "12"], 0.),
            knob("spread", "Phase between the sides", 0., 180., 0., "deg"),
            knob("mix", "Mix", 0., 100., 100., "%"),
        ],
        names: &[
            "AIR Phaser",
            "moogerfooger 12-Stage Phaser",
            "moogerfooger Phaser",
        ],
        make: |rate, _| Box::new(motion::Phaser::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "rotor",
        name: "Bro Rotor",
        family: "modulation",
        params: &[
            pick("speed", "Speed", &["Stop", "Slow", "Fast"], 1.),
            sweep("slow", "Slow rate", 0.1, 3., 0.8, "Hz"),
            sweep("fast", "Fast rate", 3., 10., 6.8, "Hz"),
            sweep("change", "Time to change", 0.1, 10., 1.2, "s"),
            knob("spread", "Microphone spread", 0., 100., 60., "%"),
            knob("balance", "Drum to horn", -100., 100., 0., ""),
            knob("drive", "Drive", 0., 36., 0., "dB"),
            knob("mix", "Mix", 0., 100., 100., "%"),
        ],
        names: &["Voce Spin"],
        make: |rate, _| Box::new(motion::Rotor::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "expander",
        name: "Bro Expander",
        family: "dynamics",
        keyed: true,
        params: &[
            knob("input", "Input", -36., 36., 0., "dB"),
            knob("output", "Output", -96., 12., 0., "dB"),
            knob("dry", "Dry mix", 0., 100., 0., "%"),
            knob("threshold", "Threshold", -96., 0., -40., "dB"),
            sweep("ratio", "Ratio (100 gates)", 1., 100., 2., ":1"),
            knob("knee", "Knee", 0., 30., 0., "dB"),
            sweep("attack", "Attack", 0.01, 300., 1., "ms"),
            sweep("release", "Release", 5., 4000., 100., "ms"),
            sweep("hold", "Hold", 0.1, 4000., 10., "ms"),
            knob("depth", "Depth", 0., 96., 40., "dB"),
            pick(
                "mode",
                "Mode",
                &["Expand below", "Expand above", "Duck"],
                0.,
            ),
            knob("hysteresis", "Hysteresis", 0., 24., 0., "dB"),
            Param {
                structural: true,
                ..knob("look_ahead", "Look ahead", 0., 10., 0., "ms")
            },
            KEY_HP,
            KEY_LP,
            KEY_LISTEN,
        ],
        names: &["Pro Expander"],
        late: |rate, p| level::ahead(rate, p[12]),
        storage: 0.05,
        make: |rate, p| Box::new(level::Expander::new(rate, p[12])),
        ..PLAIN
    },
    Spec {
        id: "limiter",
        name: "Bro Limiter",
        family: "dynamics",
        params: &[
            knob("threshold", "Threshold", -30., 0., 0., "dB"),
            knob("ceiling", "Ceiling", -30., 0., 0., "dB"),
            knob("character", "Character", 0., 100., 0., "%"),
            sweep("release", "Release", 0.1, 1000., 50., "ms"),
            switch("auto", "Automatic release", false),
            knob("mix", "Mix", 0., 100., 100., "%"),
            switch("listen", "Listen to the reduction", false),
            switch("link", "Link levels", false),
            switch("dither", "Dither", false),
            switch("shaping", "Noise shaping", false),
            pick(
                "bits",
                "Resolution",
                &["16 bit", "18 bit", "20 bit", "24 bit"],
                0.,
            ),
        ],
        names: &["Pro Limiter", "Maxim"],
        late: |rate, _| level::limiter_frames(rate),
        storage: 0.02,
        make: |rate, _| Box::new(level::Limiter::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "bus",
        name: "Bro Bus Comp",
        family: "dynamics",
        keyed: true,
        params: &[
            knob("threshold", "Threshold", -70., 0., -20., "dB"),
            pick("ratio", "Ratio", &["2:1", "4:1", "10:1", "20:1"], 1.),
            sweep("attack", "Attack", 0.1, 30., 10., "ms"),
            sweep("release", "Release", 20., 2500., 200., "ms"),
            knob("makeup", "Make-up", 0., 40., 0., "dB"),
            KEY_HP,
            KEY_LP,
            KEY_LISTEN,
        ],
        replaces: &[("Digi", "mpct")],
        names: &["Impact"],
        make: |rate, _| Box::new(level::Bus::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "multiband",
        name: "Bro Multiband",
        family: "dynamics",
        params: MULTIBAND,
        names: &["Pro Multiband Dynamics"],
        make: |rate, _| Box::new(level::Multiband::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "hall",
        name: "Bro Hall",
        family: "reverb",
        params: &[
            knob("mix", "Mix", 0., 100., 100., "%"),
            knob("width", "Width", 0., 100., 100., "%"),
            knob("level", "Late level", 0., 100., 100., "%"),
            sweep("time", "Time (60 s holds)", 0.1, 60., 2., "s"),
            knob("attack", "Attack", 0., 100., 40., "%"),
            knob("spread", "Spread", 0., 100., 60., "%"),
            knob("size", "Size", 4., 40., 25., "m"),
            knob("diffusion", "Diffusion", 0., 100., 80., "%"),
            knob("pre_delay", "Pre-delay", 0., 200., 10., "ms"),
            sweep("hf_cut", "High cut", 120., 24000., 24000., "Hz"),
            sweep("damping", "High damping", 120., 24000., 8000., "Hz"),
            switch("er_on", "Early reflections", true),
            knob("er_level", "Early level", 0., 100., 60., "%"),
            knob("er_spread", "Early spread", 0., 100., 100., "%"),
            knob("er_delay", "Early delay", 0., 300., 0., "ms"),
            knob("er_1_level", "Reflection 1 level", -54., 0., -3., "dB"),
            knob("er_2_level", "Reflection 2 level", -54., 0., -5., "dB"),
            knob("er_3_level", "Reflection 3 level", -54., 0., -7., "dB"),
            knob("er_4_level", "Reflection 4 level", -54., 0., -9., "dB"),
            knob("er_5_level", "Reflection 5 level", -54., 0., -11., "dB"),
            knob("er_6_level", "Reflection 6 level", -54., 0., -14., "dB"),
            knob("er_1_time", "Reflection 1 time", 0., 500., 11., "ms"),
            knob("er_2_time", "Reflection 2 time", 0., 500., 19., "ms"),
            knob("er_3_time", "Reflection 3 time", 0., 500., 27., "ms"),
            knob("er_4_time", "Reflection 4 time", 0., 500., 38., "ms"),
            knob("er_5_time", "Reflection 5 time", 0., 500., 51., "ms"),
            knob("er_6_time", "Reflection 6 time", 0., 500., 67., "ms"),
            sweep("ratio", "Decay ratio", 0.05, 20., 1., ""),
            knob("threshold", "Decay threshold", -48., 0., -12., "dB"),
            knob("chorus", "Chorus depth", 0., 100., 0., "%"),
            sweep("chorus_rate", "Chorus rate", 0.05, 30., 1., "Hz"),
            sweep("eq_low", "Low split", 60., 22500., 430., "Hz"),
            sweep("eq_high", "High split", 64., 24000., 3000., "Hz"),
            knob("low_gain", "Low gain", -24., 12., 0., "dB"),
            knob("mid_gain", "Mid gain", -24., 12., 0., "dB"),
            knob("high_gain", "High gain", -24., 12., 0., "dB"),
            sweep("color_low", "Low decay split", 60., 22500., 430., "Hz"),
            sweep("color_high", "High decay split", 64., 24000., 3000., "Hz"),
            sweep("low_decay", "Low decay", 0.125, 8., 1., "x"),
            sweep("mid_decay", "Mid decay", 0.125, 8., 1., "x"),
            sweep("high_decay", "High decay", 0.125, 8., 1., "x"),
        ],
        replaces: &[("Digi", "rvb1"), ("Digi", "svrb")],
        names: &["Reverb One", "ReVibe", "ReVibe II"],
        storage: 4.,
        make: |rate, _| Box::new(room::Hall::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "space",
        name: "Bro Space",
        family: "reverb",
        params: &[
            knob("mix", "Mix", 0., 100., 50., "%"),
            knob("level", "Level", -48., 24., 0., "dB"),
            knob("pre_delay", "Pre-delay", 0., 500., 0., "ms"),
            sweep("low_cut", "Low cut", 20., 2000., 20., "Hz"),
            sweep("high_cut", "High cut", 500., 20000., 20000., "Hz"),
        ],
        names: &["Space"],
        impulse: true,
        late: |rate, _| impulse::part_frames(rate),
        storage: 82.,
        make: |rate, _| Box::new(impulse::Space::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "adjuster",
        name: "Bro Time Adjuster",
        family: "delay",
        params: &[
            knob("delay", "Left delay", 0., 8192., 0., "samples"),
            knob("gain", "Left gain", -24., 24., 0., "dB"),
            switch("invert", "Left invert polarity", false),
            switch("split", "Separate right", false),
            knob("r_delay", "Right delay", 0., 8192., 0., "samples"),
            knob("r_gain", "Right gain", -24., 24., 0., "dB"),
            switch("r_invert", "Right invert polarity", false),
        ],
        names: &[
            "Time Adjuster",
            "TimeAdjuster",
            "Time Adjuster Short",
            "Time Adjuster Medium",
            "Time Adjuster Long",
        ],
        storage: 2.1,
        make: |rate, _| Box::new(tools::Adjuster::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "signal",
        name: "Bro Signal",
        family: "utility",
        params: &[
            sweep("freq", "Frequency", 20., 20000., 1000., "Hz"),
            knob("level", "Level (-95 is off)", -95., 0., -20., "dB"),
            pick(
                "wave",
                "Signal",
                &[
                    "Sine",
                    "Square",
                    "Sawtooth",
                    "Triangle",
                    "White noise",
                    "Pink noise",
                ],
                0.,
            ),
            pick("reference", "Reference", &["Peak", "RMS"], 0.),
        ],
        names: &["Signal Generator"],
        make: |rate, _| Box::new(tools::Signal::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "dither",
        name: "Bro Dither",
        family: "utility",
        params: &[
            pick(
                "bits",
                "Word length",
                &["16 bits", "18 bits", "20 bits", "24 bits"],
                0.,
            ),
            pick(
                "shaping",
                "Noise shaping",
                &["None", "Gentle", "Steep", "Curved"],
                0.,
            ),
        ],
        names: &["Dither", "POW-r Dither", "POWr Dither"],
        make: |_, _| Box::new(tools::Dither::new()),
        ..PLAIN
    },
    Spec {
        id: "fold",
        name: "Bro Down Mixer",
        family: "spatial",
        params: &speaker_levels(-6.),
        names: &["Down Mixer"],
        make: |_, _| Box::new(tools::Fold::new()),
        ..PLAIN
    },
    Spec {
        id: "tuner",
        name: "Chromatic Tuner",
        family: "pitch",
        params: &[
            knob("a440", "A4 reference", 400., 480., 440., "Hz"),
            switch("auto", "Automatic", true),
            knob("target", "Locked note", 12., 119., 69., ""),
            pick(
                "tone",
                "Test tone",
                &["Off", "Sine", "Triangle", "Audible"],
                0.,
            ),
            switch("playing", "Play tone", false),
            knob("volu", "Tone level", -90., 0., -18., "dB"),
            pick("mode", "Meter", &["Needle", "Strobe"], 0.),
            switch("chrm", "Chromatic", true),
            switch("soct", "Single octave", false),
            switch("flat", "Display flats", false),
            knob("octave", "Octave", 0., 8., 4., ""),
            // A0 to G7. A value below A0 leaves the button blank.
            knob("in01", "Note 1", 20., 103., 20., ""),
            knob("in02", "Note 2", 20., 103., 20., ""),
            knob("in03", "Note 3", 20., 103., 20., ""),
            knob("in04", "Note 4", 20., 103., 20., ""),
            knob("in05", "Note 5", 20., 103., 20., ""),
            knob("in06", "Note 6", 20., 103., 20., ""),
            knob("in07", "Note 7", 20., 103., 20., ""),
            knob("in08", "Note 8", 20., 103., 20., ""),
            knob("in09", "Note 9", 20., 103., 20., ""),
            knob("in10", "Note 10", 20., 103., 20., ""),
            knob("in11", "Note 11", 20., 103., 20., ""),
            knob("in12", "Note 12", 20., 103., 20., ""),
        ],
        storage: 0.65,
        make: |rate, _| Box::new(super::tuner::Tone::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "pitch",
        name: "Bro Pitch",
        family: "pitch",
        params: &[
            knob("input", "Input", -6., 0., 0., "dB"),
            knob("coarse", "Left semitones", -24., 24., 0., ""),
            knob("fine", "Left fine", -50., 50., 0., "cents"),
            Param {
                structural: true,
                ..knob("window", "Grain", 6., 42., 30., "ms")
            },
            knob("delay", "Left delay", 0., 1000., 0., "ms"),
            knob("feedback", "Left feedback", -95., 95., 0., "%"),
            sweep("low_pass", "Left low pass", 10., 20000., 20000., "Hz"),
            knob("mix", "Left mix", 0., 100., 100., "%"),
            switch("link_pitch", "Link pitch", true),
            switch("link_fx", "Link effects", true),
            knob("r_coarse", "Right semitones", -24., 24., 0., ""),
            knob("r_fine", "Right fine", -50., 50., 0., "cents"),
            knob("r_delay", "Right delay", 0., 1000., 0., "ms"),
            knob("r_feedback", "Right feedback", -95., 95., 0., "%"),
            sweep("r_low_pass", "Right low pass", 10., 20000., 20000., "Hz"),
            knob("r_mix", "Right mix", 0., 100., 100., "%"),
            switch("l_invert", "Left invert", false),
            switch("r_invert", "Right invert", false),
            knob(
                "threshold",
                "Transient threshold (-41 is off)",
                -41.,
                0.,
                -41.,
                "dB",
            ),
            switch("follow", "Follow envelope", false),
            pick("range", "Range", &["Wide", "Low", "Mid", "High"], 0.),
            Param {
                structural: true,
                ..pick("audio_type", "Audio type", &["Standard", "Voice"], 0.)
            },
            knob("formant", "Left formant", -24., 24., 0., "st"),
            knob("r_formant", "Right formant", -24., 24., 0., "st"),
        ],
        names: &["Pitch II", "Pitch"],
        late: |rate, p| tools::grain_frames(rate, p[3]) + tools::voice_frames(rate, p),
        storage: 2.3,
        make: |rate, p| Box::new(tools::Pitch::new(rate, p[3], tools::voice_frames(rate, p))),
        ..PLAIN
    },
    Spec {
        id: "click",
        name: "Bro Click",
        family: "instruments",
        params: &[
            knob("accent", "Accent level (-60 is off)", -60., 0., 0., "dB"),
            knob("beat", "Beat level (-60 is off)", -60., 0., -6., "dB"),
            pick(
                "accent_sound",
                "Accent sound",
                &["Beep", "Block", "Stick", "Click", "Bell"],
                0.,
            ),
            pick(
                "beat_sound",
                "Beat sound",
                &["Beep", "Block", "Stick", "Click", "Bell"],
                0.,
            ),
            knob("accent_pitch", "Accent pitch", -12., 12., 5., "st"),
            knob("output", "Output", -48., 12., 0., "dB"),
            Param {
                structural: true,
                ..switch("meter", "Follow meter", true)
            },
            pick("accent_note", "Accent note", NOTES, 0.),
            pick("accent_feel", "Accent value", FEELS, 0.),
            pick("beat_note", "Beat note", NOTES, 2.),
            pick("beat_feel", "Beat value", FEELS, 0.),
        ],
        replaces: &[("Digi", "clik")],
        names: &["Click II", "Click", "TL Metro"],
        role: Role::Beats,
        make: |rate, _| Box::new(tools::Click::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "grand",
        name: "Bro Grand",
        family: "instruments",
        params: &[
            knob("level", "Level", -48., 12., 0., "dB"),
            knob("bright", "Brightness", -100., 100., 0., ""),
            knob("dynamics", "Dynamics", 0., 100., 70., "%"),
            knob("length", "Length", 10., 200., 100., "%"),
            sweep("release", "Release", 20., 3000., 200., "ms"),
            knob("room", "Room", 0., 100., 20., "%"),
            pick("room_size", "Room size", &["Small", "Medium", "Large"], 1.),
        ],
        replaces: &[("Wzoo", "MiGr")],
        role: Role::Instrument,
        storage: 4.,
        make: |rate, _| Box::new(synth::Grand::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "layers",
        name: "Bro Layers",
        family: "instruments",
        params: LAYERS,
        replaces: &[("Wzoo", "WSL1"), (PTX_MAKER, "AVPC")],
        role: Role::Instrument,
        storage: 0.02,
        make: |rate, _| Box::new(synth::Layers::new(rate)),
        names: &["SynthCell"],
        ..PLAIN
    },
    Spec {
        id: "solo",
        name: "Bro Solo",
        family: "instruments",
        params: &[
            knob("saw", "Saw", 0., 100., 70., "%"),
            knob("pulse", "Pulse", 0., 100., 30., "%"),
            knob("sine", "Sine", 0., 100., 0., "%"),
            knob("detune", "Detune", 0., 100., 6., "cents"),
            knob("cutoff", "Cutoff above the key", -2., 8., 2., "oct"),
            knob("resonance", "Resonance", 0., 100., 20., "%"),
            knob("sweep", "Envelope to cutoff", -4., 8., 2., "oct"),
            sweep("attack", "Attack", 1., 10000., 3., "ms"),
            sweep("decay", "Decay", 5., 10000., 400., "ms"),
            knob("sustain", "Sustain", 0., 100., 70., "%"),
            sweep("release", "Release", 5., 10000., 120., "ms"),
            knob("glide", "Glide", 0., 2000., 0., "ms"),
            knob("level", "Level", -48., 12., 0., "dB"),
            knob("bend", "Bend range", 0., 24., 2., "st"),
        ],
        replaces: &[("Wzoo", "Vacu")],
        role: Role::Instrument,
        make: |rate, _| Box::new(synth::Solo::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "drums",
        name: "Bro Drums",
        family: "instruments",
        params: DRUMS,
        replaces: &[(PTX_MAKER_MIXED, "GVCL")],
        role: Role::Instrument,
        make: |rate, _| Box::new(synth::Kit::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "organ",
        name: "Bro Organ",
        family: "instruments",
        params: &[
            pick("bar_1", "Drawbar 16", BAR, 8.),
            pick("bar_2", "Drawbar 5 1/3", BAR, 8.),
            pick("bar_3", "Drawbar 8", BAR, 8.),
            pick("bar_4", "Drawbar 4", BAR, 0.),
            pick("bar_5", "Drawbar 2 2/3", BAR, 0.),
            pick("bar_6", "Drawbar 2", BAR, 0.),
            pick("bar_7", "Drawbar 1 3/5", BAR, 0.),
            pick("bar_8", "Drawbar 1 1/3", BAR, 0.),
            pick("bar_9", "Drawbar 1", BAR, 0.),
            switch("percussion", "Percussion", false),
            knob("perc_level", "Percussion level", 0., 100., 60., "%"),
            pick("perc_decay", "Percussion decay", &["Slow", "Fast"], 1.),
            pick(
                "perc_harmonic",
                "Percussion harmonic",
                &["Second", "Third"],
                1.,
            ),
            knob("key_click", "Key click", 0., 100., 40., "%"),
            switch("rotor", "Turning speaker", true),
            pick("speed", "Speed", &["Stop", "Slow", "Fast"], 1.),
            knob("drive", "Drive", 0., 36., 0., "dB"),
            knob("balance", "Drum to horn", -100., 100., 0., ""),
            knob("spread", "Microphone spread", 0., 100., 60., "%"),
            knob("level", "Level", -48., 12., 0., "dB"),
        ],
        replaces: &[("Wzoo", "DB33")],
        role: Role::Instrument,
        make: |rate, _| Box::new(synth::Organ::new(rate)),
        ..PLAIN
    },
    Spec {
        id: "notestack",
        name: "Bro Note Stack",
        family: "utility",
        params: STACK,
        replaces: &[(PTX_MAKER, "NtSt")],
        role: Role::Notes,
        ..PLAIN
    },
    Spec {
        id: "pitchcontrol",
        name: "Bro Pitch Control",
        family: "utility",
        params: &[
            switch("key_on", "Choose by key", false),
            pick("key_side", "Apply by key", &["Inside", "Outside"], 0.),
            knob("key_low", "Lowest key", 0., 127., 0., ""),
            knob("key_high", "Highest key", 0., 127., 127., ""),
            switch("vel_on", "Choose by velocity", false),
            pick("vel_side", "Apply by velocity", &["Inside", "Outside"], 0.),
            knob("vel_low", "Lowest velocity", 1., 127., 1., ""),
            knob("vel_high", "Highest velocity", 1., 127., 127., ""),
            pick(
                "mode",
                "Transpose",
                &[
                    "By interval",
                    "From key to key",
                    "All to one key",
                    "In the scale",
                ],
                0.,
            ),
            knob("octaves", "Octaves", -10., 10., 0., ""),
            knob("semitones", "Semitones", -12., 12., 0., ""),
            knob("from", "From key", 0., 127., 60., ""),
            knob("to", "To key", 0., 127., 60., ""),
            knob("all", "All to key", 0., 127., 60., ""),
            knob("steps", "Scale steps", -14., 14., 0., ""),
        ],
        replaces: &[(PTX_MAKER, "PtCt")],
        role: Role::Notes,
        ..PLAIN
    },
    Spec {
        id: "velocitycontrol",
        name: "Bro Velocity Control",
        family: "utility",
        params: &[
            switch("key_on", "Choose by key", false),
            pick("key_side", "Apply by key", &["Inside", "Outside"], 0.),
            knob("key_low", "Lowest key", 0., 127., 0., ""),
            knob("key_high", "Highest key", 0., 127., 127., ""),
            switch("vel_on", "Choose by velocity", false),
            pick("vel_side", "Apply by velocity", &["Inside", "Outside"], 0.),
            knob("vel_low", "Lowest velocity", 1., 127., 1., ""),
            knob("vel_high", "Highest velocity", 1., 127., 127., ""),
            pick(
                "mode",
                "Change",
                &["None", "Set all to", "Add", "Subtract", "Scale by"],
                0.,
            ),
            knob("set", "Set to", 1., 127., 80., ""),
            knob("add", "Add", 1., 127., 1., ""),
            knob("subtract", "Subtract", 1., 127., 1., ""),
            knob("scale", "Scale", 1., 400., 100., "%"),
            switch("limit", "Limit", false),
            knob("limit_low", "Lowest", 1., 127., 1., ""),
            knob("limit_high", "Highest", 1., 127., 127., ""),
            switch("randomize", "Randomize", false),
            knob("amount", "Random amount", 0., 100., 10., "%"),
            Param {
                hidden: true,
                ..switch("alone", "Limit and randomize without a change", false)
            },
            pick("apply", "Apply to", &["Note On", "Note Off", "Both"], 0.),
        ],
        replaces: &[(PTX_MAKER, "VlCr")],
        role: Role::Notes,
        ..PLAIN
    },
    Spec {
        id: "balance",
        name: "Bro Balance",
        params: &[knob("position", "Position", -1., 1., 0., "")],
        make: |_, _| Box::new(eq::Balance::new()),
        ..PLAIN
    },
    Spec {
        id: "speakertrim",
        name: "Bro Speaker Trim",
        family: "spatial",
        params: &speaker_levels(0.),
        make: |_, _| Box::new(tools::SpeakerTrim::new()),
        ..PLAIN
    },
];

/// Where controls of a new insert stand, if not at their default. Inserts only keep what
/// differs from that, so a default can never change without a change of old sessions.
const STARTS: &[(&str, &[(&str, f32)])] = &[
    (
        "multiband",
        &[
            ("low_depth", -6.),
            ("lowmid_depth", -6.),
            ("highmid_depth", -6.),
            ("high_depth", -6.),
        ],
    ),
    ("velocitycontrol", &[("alone", 1.)]),
];
impl Param {
    /// Where it stands in a new insert of this plug-in.
    pub fn start(&self, plugin: &str) -> f32 {
        let own = STARTS
            .iter()
            .find(|s| s.0 == plugin)
            .map_or(&[][..], |s| s.1);
        let own = own.iter().find(|s| s.0 == self.id);
        own.map_or(self.default, |s| s.1)
    }
}
pub fn spec(id: &str) -> Option<&'static Spec> {
    let mut all = CATALOG.iter().chain([&EQUIPMENT]);
    all.find(|s| s.id == id)
}
/// Codes identify a product. Names vary between versions and languages, so they
/// only decide for bundled plug-ins whose codes are not known.
pub fn for_identity(identity: &Identity) -> Option<&'static Spec> {
    let code = |s: &&Spec| {
        s.replaces
            .iter()
            .any(|&(m, p)| m == identity.manufacturer && p == identity.product)
    };
    let bundled = [PTX_MAKER, PTX_MAKER_MIXED, "Digi", "Wzoo", "BFD ", "TrLn"];
    let bundled = bundled.contains(&identity.manufacturer.as_str());
    let same = |n: &&str| n.eq_ignore_ascii_case(&identity.name);
    let prefixed_fold = identity.name.split_once(' ').is_some_and(|(prefix, name)| {
        prefix.eq_ignore_ascii_case(PTX_MAKER) && name.eq_ignore_ascii_case("Down Mixer")
    });
    let name =
        |s: &&Spec| bundled && (s.names.iter().any(same) || (s.id == "fold" && prefixed_fold));
    CATALOG
        .iter()
        .find(code)
        .or_else(|| CATALOG.iter().find(name))
}
