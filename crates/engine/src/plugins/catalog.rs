//! Built-in processors, their controls and the identities they stand in for.
use super::{Identity, Process, dynamics, eq, pedals, space, vintage};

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
    /// Longest delay storage in seconds, all channels together.
    pub(super) storage: f64,
    pub(super) make: fn(f64, &[f32]) -> Box<dyn Process>,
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
    ($($first:expr),* $(,)?) => {
        &[$($first,)*
            HP_ON, HP_TYPE, HP_FREQ, HP_Q, HP_SLOPE, LP_ON, LP_TYPE, LP_FREQ, LP_Q, LP_SLOPE,
            LF_ON, LF_TYPE, LF_FREQ, LF_Q, LF_GAIN, HF_ON, HF_TYPE, HF_FREQ, HF_Q, HF_GAIN,
            LMF_ON, LMF_FREQ, LMF_Q, LMF_GAIN, MF_ON, MF_FREQ, MF_Q, MF_GAIN,
            HMF_ON, HMF_FREQ, HMF_Q, HMF_GAIN]
    };
}
const INVERT: Param = switch("invert", "Invert polarity", false);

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
            KEY_LISTEN,
        ],
        replaces: &[("AVID", "ChSt")],
        storage: 0.01,
        make: |rate, _| Box::new(dynamics::Strip::new(rate)),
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
        replaces: &[("AVID", "PrCm")],
        storage: 0.01,
        make: |rate, _| Box::new(vintage::Modern::new(rate)),
    },
    Spec {
        id: "fet",
        name: "Bro 76",
        family: "dynamics",
        keyed: false,
        params: &[
            knob("input", "Input", -60., 0., -30., "dB"),
            knob("output", "Output", -60., 0., -18., "dB"),
            sweep("attack", "Attack", 20., 800., 200., "us"),
            sweep("release", "Release", 50., 1_100., 200., "ms"),
            pick("ratio", "Ratio", &["4:1", "8:1", "12:1", "20:1", "All"], 0.),
        ],
        replaces: &[("BFD ", "1176"), ("BFD ", "MC77")],
        storage: 0.01,
        make: |rate, _| Box::new(vintage::Fet::new(rate)),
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
        make: |rate, p| Box::new(dynamics::Gate::new(rate, p[7] > 0.5)),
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
        ],
        replaces: &[("Avid", "mdl3")],
        storage: 10.1,
        make: |rate, _| Box::new(space::ModDelay::new(rate)),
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
        ],
        replaces: &[("Digi", "EcPl")],
        storage: 5.4,
        make: |rate, _| Box::new(pedals::Echo::new(rate)),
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
        ],
        replaces: &[("Digi", "LoFi")],
        storage: 0.01,
        make: |rate, _| Box::new(space::Crush::new(rate)),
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
    },
];

pub fn spec(id: &str) -> Option<&'static Spec> {
    CATALOG.iter().find(|s| s.id == id)
}
/// Codes identify a product. Names vary between versions and languages.
pub fn for_identity(identity: &Identity) -> Option<&'static Spec> {
    CATALOG.iter().find(|s| {
        s.replaces
            .iter()
            .any(|&(m, p)| m == identity.manufacturer && p == identity.product)
    })
}
