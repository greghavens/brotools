//! Saved plug-in controls, translated into the controls of our own processors.
use super::mixer::Slot;
use brotools_engine::plugins::{Insert, PTX_MAKER, Param, spec};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

/// How far a control of a real plug-in goes, in the unit that ours has. The ends come from
/// the settings and the positions that real sessions have of it: at least three that
/// differ, all on one line to more than ten digits. Nothing else is in the list.
pub(super) struct Scale {
    /// The name that its automation goes by, and ours.
    pub id: &'static str,
    pub to: &'static str,
    low: f64,
    high: f64,
    /// Even octaves.
    log: bool,
    param: &'static Param,
}
type Row = (&'static str, &'static str, f64, f64, bool);
const STRIP: &[Row] = &[
    ("Cmp Attack Time", "comp_attack", 0.1, 1_000., true),
    ("Cmp Release Time", "comp_release", 1., 10_000., true),
    ("Cmp Gain Makeup", "comp_gain", 0., 30., false),
    ("Cmp Knee", "comp_knee", 0., 30., false),
    ("Cmp Threshold", "comp_threshold", -60., 0., false),
    ("EQ Low Frequency", "lf_freq", 20., 21_000., true),
    ("EQ Low Gain", "lf_gain", -24., 24., false),
    ("EQ Low Q", "lf_q", 0.2, 100., true),
    ("EQ Low-Mid Frequency", "lmf_freq", 20., 21_000., true),
    ("EQ Low-Mid Gain", "lmf_gain", -24., 24., false),
    ("EQ Low-Mid Q", "lmf_q", 0.2, 100., true),
    ("EQ High-Mid Frequency", "hmf_freq", 20., 21_000., true),
    ("EQ High-Mid Gain", "hmf_gain", -24., 24., false),
    ("EQ High-Mid Q", "hmf_q", 0.2, 100., true),
    ("EQ High Frequency", "hf_freq", 20., 21_000., true),
    ("EQ High Gain", "hf_gain", -24., 24., false),
    ("EQ High Q", "hf_q", 0.2, 100., true),
];
const COMPRESSOR: &[Row] = &[("sldC", "threshold", -60., 0., false)];
const AMPLIFIER: &[Row] = &[
    ("sld7", "gain1", 0., 10., false),
    ("sldA", "treble", 0., 10., false),
    ("sldB", "middle", 0., 10., false),
    ("sldC", "bass", 0., 10., false),
    ("sldD", "presence", 0., 10., false),
];
/// That of one control of the plug-in that this stands in for, if it is known.
pub(super) fn scale(to: &Insert, is: impl Fn(&Scale) -> bool) -> Option<Scale> {
    let who = to.compatibility.as_ref()?;
    let rows = match (who.manufacturer.as_str(), who.product.as_str()) {
        (PTX_MAKER, "ChSt") => STRIP,
        ("Digi", "dn3c") => COMPRESSOR,
        ("Digi", "Elmk") => AMPLIFIER,
        _ => return None,
    };
    let params = spec(&to.plugin)?.params;
    let mut all = rows.iter().filter_map(|&(id, to, low, high, log)| {
        let param = params.iter().find(|p| p.id == to)?;
        // A line on one kind of scale is none on the other.
        let fits = param.moves() && param.choices.is_empty() && param.log == log;
        fits.then_some(Scale {
            id,
            to,
            low,
            high,
            log,
            param,
        })
    });
    all.find(is)
}
/// Positions go from here up to one less than the opposite of it.
const BOTTOM: i32 = -(1 << 30);
impl Scale {
    /// Both ends of ours, as parts of the way along the real one.
    fn ends(&self) -> [f64; 2] {
        let on = |v: f64| if self.log { v.ln() } else { v };
        let [low, high] = [self.low, self.high].map(on);
        [self.param.min, self.param.max].map(|v| (on(f64::from(v)) - low) / (high - low))
    }
    /// Where a position is on ours. None beyond its ends.
    pub fn spot(&self, at: i32) -> Option<f64> {
        let part = (f64::from(at) - f64::from(BOTTOM)) / f64::from(i32::MAX);
        let [low, high] = self.ends();
        let spot = (part - low) / (high - low);
        let near = (-1e-6..=1. + 1e-6).contains(&spot) && (0. ..=1.).contains(&part);
        near.then(|| spot.clamp(0., 1.))
    }
    /// The position of a place on ours. None beyond the ends of the real one.
    pub fn position(&self, spot: f32) -> Option<i32> {
        let [low, high] = self.ends();
        let part = low + f64::from(spot) * (high - low);
        let near = (-1e-6..=1. + 1e-6).contains(&part);
        let at = part.clamp(0., 1.) * f64::from(i32::MAX) + f64::from(BOTTOM);
        near.then(|| at.round() as i32)
    }
}

type Values = BTreeMap<String, f64>;

/// Every chunk of a saved state by its code.
fn chunks(state: &[u8]) -> BTreeMap<&[u8], &[u8]> {
    split(state).0
}
/// The head of the first chunk, its data and whatever is behind it. The size at its
/// start counts all of the chunk, as in every state of five real sessions.
pub(super) fn chunk(state: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let size = u32::from_be_bytes(*state.first_chunk()?) as usize;
    let (own, behind) = state.split_at_checked(size)?;
    let (head, data) = own.split_at_checked(56)?;
    Some((head, data, behind))
}
/// The chunks, and whatever follows the last whole one.
fn split(state: &[u8]) -> (BTreeMap<&[u8], &[u8]>, &[u8]) {
    let mut out = BTreeMap::new();
    // Chunks follow a version and a size.
    let mut rest = state.get(8..).unwrap_or_default();
    while let Some((head, data, behind)) = chunk(rest) {
        out.entry(&head[20..24]).or_insert(data);
        rest = behind;
    }
    (out, rest)
}
/// Named controls: an identifier padded to four bytes, then a big-endian double
/// for `d_` or integer for `l_`. Also tells whether all of them could be read.
fn named(state: &[u8]) -> (Vec<(String, f64)>, bool) {
    let mut out = vec![];
    let (chunks, after) = split(state);
    let rest = chunks.get(&b"elck"[..]).map(|b| controls(b, &mut out));
    // Four zeros close the state.
    let whole = rest.is_none_or(<[u8]>::is_empty) && (state.is_empty() || after == [0; 4]);
    (out, whole)
}
/// Older plug-ins store positions alone, from the lowest integer to the highest.
fn positions(state: &[u8], code: &[u8], skip: usize) -> Vec<f64> {
    let chunks = chunks(state);
    let body = chunks.get(code).and_then(|b| b.get(skip..));
    let (words, _) = body.unwrap_or_default().as_chunks::<4>();
    let place = |w: &[u8; 4]| (f64::from(i32::from_be_bytes(*w)) / 2f64.powi(31) + 1.) / 2.;
    words.iter().map(place).collect()
}
/// A position on a scale with even octaves.
fn sweep(at: f64, low: f64, high: f64) -> f64 {
    low * (high / low).powf(at)
}

fn controls<'a>(mut body: &'a [u8], out: &mut Vec<(String, f64)>) -> &'a [u8] {
    body = body.strip_prefix(&[1; 4]).unwrap_or(body);
    while let Some(end) = body.iter().position(|&b| b == 0) {
        let id = String::from_utf8_lossy(&body[..end]).into_owned();
        let Some(value) = body.get((end / 4 + 1) * 4..) else {
            return body;
        };
        if id.starts_with("d_")
            && let Some((v, rest)) = value.split_first_chunk::<8>()
        {
            out.push((id, f64::from_be_bytes(*v)));
            body = rest;
        } else if id.starts_with("l_")
            && let Some((v, rest)) = value.split_first_chunk::<4>()
        {
            out.push((id, i32::from_be_bytes(*v).into()));
            body = rest;
        } else {
            return body;
        }
    }
    body
}

/// Collects translated controls and names the ones without a counterpart.
struct Reader<'a> {
    from: Values,
    /// Names something asked for.
    seen: RefCell<BTreeSet<String>>,
    /// Values of plug-ins that leave the names out, in the order of their controls.
    row: Vec<f64>,
    to: &'a mut Insert,
    unread: Vec<String>,
}
impl Reader<'_> {
    fn get(&self, id: &str) -> Option<f64> {
        self.seen.borrow_mut().insert(id.into());
        self.from.get(id).copied().filter(|v| v.is_finite())
    }
    /// Leaves out what only concerns the window or a part that is off.
    fn skip(&self, ids: &[&str]) {
        let ids = ids.iter().map(|&id| id.to_owned());
        self.seen.borrow_mut().extend(ids);
    }
    /// Reports a switch that is missing.
    fn switch(&mut self, id: &str) -> Option<bool> {
        let on = self.get(id).map(|v| v != 0.);
        let name = id[2..].trim_end();
        if on.is_none() && !self.unread.iter().any(|u| u == name) {
            self.unread.push(name.into());
        }
        on
    }
    /// Turns a control on if all of these are. Without them it keeps its default.
    fn both(&mut self, ids: [&str; 2], control: &str) -> Option<bool> {
        let on = self.all(ids)?;
        self.put(control, f64::from(u8::from(on)));
        Some(on)
    }
    /// Whether all of these are on, if the saved state tells.
    fn all(&mut self, ids: [&str; 2]) -> Option<bool> {
        match ids.map(|id| self.switch(id)) {
            [Some(false), _] | [_, Some(false)] => Some(false),
            [Some(true), Some(true)] => Some(true),
            _ => None,
        }
    }
    fn put(&mut self, control: &str, value: f64) {
        let known = spec(&self.to.plugin)
            .and_then(|s| s.params.iter().find(|p| p.id == control))
            .expect("translated controls exist");
        self.to.set(known, value as f32);
        // Ratios run up to a limiter, which ours reaches at its own maximum.
        let kept = f64::from(self.to.value(known));
        let limits = ["ratio", "comp_ratio", "gate_ratio"].contains(&control)
            && known.unit == ":1"
            && value >= f64::from(known.max);
        if (kept - value).abs() > 0.01 * value.abs().max(1.) && !limits {
            self.unread.push(known.name.into());
        }
    }
    fn copy(&mut self, pairs: &[(&str, &str, f64)]) {
        for (id, control, scale) in pairs {
            match self.get(id) {
                Some(v) => self.put(control, v * scale),
                None => self.unread.push((*id).into()),
            }
        }
    }
    /// Copies values without names, scaled from their place in the row.
    fn line(&mut self, places: &[(usize, &str, f64, f64)]) {
        for &(n, control, low, high) in places {
            match self.row.get(n).copied().filter(|v| v.is_finite()) {
                Some(v) => self.put(control, low + v * (high - low)),
                None => self.unread.push(control.into()),
            }
        }
    }
    /// Report a value without a name when it is away from this one.
    fn expect_at(&mut self, n: usize, name: &str, value: f64) {
        if self.row.get(n).is_some_and(|v| (v - value).abs() > 1e-6) {
            self.unread.push(name.into());
        }
    }
    fn tell(&mut self, names: &[&str]) {
        self.unread.extend(names.iter().map(|&n| n.into()));
    }
    /// Report a control we do not act on when it is away from this value.
    fn expect(&mut self, id: &str, name: &str, value: f64) {
        if self.get(id).is_some_and(|v| v != value) {
            self.unread.push(name.into());
        }
    }
}

/// Fills in the controls and returns the names of those that were not applied.
pub(super) fn apply(slot: &Slot, to: &mut Insert) -> Vec<String> {
    let plugin = to.plugin.clone();
    let (from, whole) = named(&slot.state);
    let row = from.iter().filter(|v| v.0 == "d_").map(|v| v.1).collect();
    let mut r = Reader {
        from: from.into_iter().collect(),
        seen: RefCell::default(),
        row,
        to,
        unread: vec![],
    };
    let bare = r.from.is_empty();
    // One of our processors can cover several models, whatever else is known.
    let who = r.to.compatibility.as_ref();
    let who = who.map(|c| (c.manufacturer.as_str(), c.product.as_str()));
    match (plugin.as_str(), who) {
        ("drive", Some(("Digi", "BkOp"))) => r.put("voice", 1.),
        ("opto", Some(("BFD ", "LA3A"))) => r.put("speed", 1.),
        _ => {}
    }
    match plugin.as_str() {
        "moddelay" => delay(&mut r, slot),
        "verb" if bare => reverb(&mut r, slot),
        "lofi" => crush(&mut r, slot),
        "fet" => fet(&mut r, slot),
        "opto" => opto(&mut r, slot),
        "program" => program(&mut r, slot),
        "hall" => hall(&mut r, slot),
        "modular" => modular(&mut r, slot),
        "ladder" if bare => ladder(&mut r, slot),
        "layers" => layers(&mut r, slot),
        _ if bare => r.unread.push("all settings".into()),
        "strip" => channel_strip(&mut r),
        "eq7" => seven_band(&mut r),
        "eq1" => one_band(&mut r),
        "verb" => studio_reverb(&mut r),
        "chorus" => {
            r.copy(&[
                ("d_Mix", "mix", 100.),
                ("l_Mode", "mode", 1.),
                ("d_ChIn", "intensity", 1.),
                ("d_VbDp", "depth", 1.),
                ("d_VbRt", "rate", 1.),
            ]);
            r.expect("l_Sync", "Sync", 0.);
        }
        "flanger" => {
            r.copy(&[
                ("d_Mix", "mix", 100.),
                ("d_Sped", "speed", 1.),
                ("d_Dpth", "depth", 1.),
                ("d_Fdbk", "feedback", 1.),
                ("d_PDly", "pre_delay", 1.),
            ]);
            r.expect("l_Sync", "Sync", 0.);
        }
        "tapeecho" => tape_echo(&mut r),
        "drive" => drive(&mut r),
        "procomp" => modern(&mut r),
        "tape" => tape(&mut r),
        "amp" => amp(&mut r),
        "bus" => bus(&mut r),
        "autopan" => auto_pan(&mut r),
        "grand" if r.row.len() == 8 => {
            r.line(&[(3, "room", 0., 100.), (5, "dynamics", 0., 100.)]);
            r.tell(&["Level", "Model", "Room Type"]);
            r.expect_at(4, "Tuning", 0.);
            r.expect_at(6, "Eco Mode", 0.);
            r.expect_at(7, "Max Polyphony", 1.);
        }
        "organ" if r.row.len() >= 32 => organ(&mut r),
        "notestack" => note_stack(&mut r),
        "pitchcontrol" => pitch_control(&mut r),
        "velocitycontrol" => velocity_control(&mut r),
        "comp" | "gate" => dynamics(&mut r, plugin == "gate"),
        _ => r.unread.push("all settings".into()),
    }
    // A state that was not read at all is already reported whole.
    if !whole && !r.unread.iter().any(|u| u == "all settings") {
        r.tell(&["unrecognized data"]);
    }
    if !r.unread.iter().any(|u| u == "all settings") {
        // Whatever nobody asked for was not applied either.
        let seen = r.seen.take();
        let left = r
            .from
            .keys()
            .filter(|id| *id != "d_" && !seen.contains(*id));
        let left = left.map(|id| id[2..].trim_end().to_owned());
        r.unread.extend(left);
    }
    r.unread
}

fn seven_band(r: &mut Reader) {
    for id in ["l_hak1", "l_hak2", "l_hak3"] {
        r.expect(id, &id[2..], 0.);
    }
    r.copy(&[
        ("d_inpt", "input", 1.),
        ("d_outp", "output", 1.),
        ("l_Phse", "invert", 1.),
        ("l_in 1", "hp_on", 1.),
        ("d_frq1", "hp_freq", 1.),
        ("d_hpfq", "hp_q", 1.),
        ("l_hpfs", "hp_slope", 1.),
        ("l_in 7", "lp_on", 1.),
        ("d_frq7", "lp_freq", 1.),
        ("d_lpfq", "lp_q", 1.),
        ("l_lpfs", "lp_slope", 1.),
        ("l_in 2", "lf_on", 1.),
        ("d_frq2", "lf_freq", 1.),
        ("d_bnd2", "lf_q", 1.),
        ("d_gai2", "lf_gain", 1.),
        ("l_in 3", "lmf_on", 1.),
        ("d_frq3", "lmf_freq", 1.),
        ("d_bnd3", "lmf_q", 1.),
        ("d_gai3", "lmf_gain", 1.),
        ("l_in 4", "mf_on", 1.),
        ("d_frq4", "mf_freq", 1.),
        ("d_bnd4", "mf_q", 1.),
        ("d_gai4", "mf_gain", 1.),
        ("l_in 5", "hmf_on", 1.),
        ("d_frq5", "hmf_freq", 1.),
        ("d_bnd5", "hmf_q", 1.),
        ("d_gai5", "hmf_gain", 1.),
        ("l_in 6", "hf_on", 1.),
        ("d_frq6", "hf_freq", 1.),
        ("d_bnd6", "hf_q", 1.),
        ("d_gai6", "hf_gain", 1.),
    ]);
    // These four count the usual shape as one.
    for (id, control) in [
        ("l_hprg", "hp_type"),
        ("l_lprg", "lp_type"),
        ("l_lfrg", "lf_type"),
        ("l_hfrg", "hf_type"),
    ] {
        if let Some(usual) = r.switch(id) {
            r.put(control, if usual { 0. } else { 1. });
        }
    }
}

fn one_band(r: &mut Reader) {
    r.expect("l_hak1", "hak1", 0.);
    r.copy(&[
        ("l_type", "type", 1.),
        ("d_ctrf", "freq", 1.),
        ("d_bndw", "q", 1.),
        ("d_gain", "gain", 1.),
        ("l_slop", "slope", 1.),
        ("d_trim", "input", 1.),
        ("l_Phse", "invert", 1.),
    ]);
}

fn dynamics(r: &mut Reader, gate: bool) {
    r.copy(&[
        ("d_sldC", "threshold", 1.),
        ("d_sld2", "ratio", 1.),
        ("d_sld1", "attack", 1000.),
        ("d_sld3", "release", 1000.),
    ]);
    if gate {
        r.copy(&[
            ("d_sldG", "range", 1.),
            ("d_sldD", "hold", 1000.),
            ("l_LkAh", "look_ahead", 1.),
        ]);
    } else {
        r.copy(&[("d_sldG", "knee", 1.), ("d_sldD", "gain", 1.)]);
    }
    // Without its switch a filter stays off, and what belongs to it is reported.
    match r.switch("l_HiFE") {
        Some(true) => {
            key_filter(r, "d_HiFF", "key_lp");
            r.expect("l_HiRG", "High Filter Type", 1.);
        }
        Some(false) => r.skip(&["d_HiFF", "l_HiRG"]),
        None => {}
    }
    match r.switch("l_LoFE") {
        Some(true) => {
            key_filter(r, "d_LoFF", "key_hp");
            r.expect("l_LoRG", "Low Filter Type", 1.);
        }
        Some(false) => r.skip(&["d_LoFF", "l_LoRG"]),
        None => {}
    }
    r.expect("l_Phse", "Phase Invert", 0.);
    r.expect("l_sldE", "Side Chain", 0.);
}

fn channel_strip(r: &mut Reader) {
    r.copy(&[
        ("d_Input Trim", "trim", 1.),
        ("l_Phase Switch In/Out", "invert", 1.),
        ("d_Cmp Ratio", "comp_ratio", 1.),
        ("d_Cmp Knee", "comp_knee", 1.),
        ("d_Cmp Attack Time", "comp_attack", 1000.),
        ("d_Cmp Release Time", "comp_release", 1000.),
        ("d_Cmp Gain Makeup", "comp_gain", 1.),
        ("d_Cmp Threshold", "comp_threshold", 1.),
        ("d_Cmp Depth", "comp_depth", -1.),
        ("d_EQ Low Gain", "lf_gain", 1.),
        ("d_EQ Low Frequency", "lf_freq", 1.),
        ("d_EQ Low Q", "lf_q", 1.),
        ("l_EQ Low Type", "lf_type", 1.),
        ("d_EQ Low-Mid Gain", "lmf_gain", 1.),
        ("d_EQ Low-Mid Frequency", "lmf_freq", 1.),
        ("d_EQ Low-Mid Q", "lmf_q", 1.),
        ("d_EQ High-Mid Gain", "hmf_gain", 1.),
        ("d_EQ High-Mid Frequency", "hmf_freq", 1.),
        ("d_EQ High-Mid Q", "hmf_q", 1.),
        ("d_EQ High Gain", "hf_gain", 1.),
        ("d_EQ High Frequency", "hf_freq", 1.),
        ("d_EQ High Q", "hf_q", 1.),
        ("l_EQ High Type", "hf_type", 1.),
    ]);
    // The saved level is useful even when the fader is disabled.
    // Without a valid enable flag we cannot safely apply that level.
    match r.get("l_Fader Volume On/Off") {
        Some(enabled @ (0. | 1.)) => {
            r.put("fader_on", enabled);
            match r.get("d_Fader Volume") {
                Some(level @ -96.0..=12.0) => r.put("output", level),
                _ if enabled == 1. || r.from.contains_key("d_Fader Volume") => {
                    r.unread.push("d_Fader Volume".into())
                }
                _ => {}
            }
        }
        _ => r.unread.push("Fader Volume On/Off".into()),
    }
    r.both(["l_Dynamics On/Off", "l_Cmp In/Out"], "comp_on");
    // A ratio of one leaves the audio alone, so its other controls do not matter.
    let mut expand = r.both(["l_Dynamics On/Off", "l_Exp In/Out"], "gate_on");
    if expand == Some(true) && r.get("d_Exp Ratio").is_some_and(|n| n <= 1.) {
        expand = Some(false);
        r.put("gate_on", 0.);
    }
    if expand == Some(true) {
        r.copy(&[
            ("d_Exp Ratio", "gate_ratio", 1.),
            ("d_Exp Knee", "gate_knee", 1.),
            ("d_Exp Attack Time", "gate_attack", 1000.),
            ("d_Exp Release Time", "gate_release", 1000.),
            ("d_Exp Hold Time", "gate_hold", 1000.),
            ("d_Exp Threshold", "gate_threshold", 1.),
            ("d_Exp Depth", "gate_range", 1.),
        ]);
    } else if expand == Some(false) {
        r.skip(&[
            "d_Exp Ratio",
            "d_Exp Knee",
            "d_Exp Attack Time",
            "d_Exp Release Time",
            "d_Exp Hold Time",
            "d_Exp Threshold",
            "d_Exp Depth",
        ]);
    }
    // This field is a continuous differential in dB. Reject even tiny
    // excursions outside the supported range before f32 rounding.
    match r.get("d_Exp Hysteresis") {
        Some(level @ 0.0..=30.0) => r.put("gate_hysteresis", level),
        _ if r.from.contains_key("d_Exp Hysteresis") => r.unread.push("Exp Hysteresis".into()),
        _ => {}
    }
    if let Some(listen) = r.get("l_Sc Listen In/Out") {
        match listen {
            0. | 1. => r.put("key_listen", listen),
            _ => r.unread.push("Sc Listen In/Out".into()),
        }
    }
    for (id, control) in [
        ("l_EQ Low In/Out", "lf_on"),
        ("l_EQ Low-Mid In/Out", "lmf_on"),
        ("l_EQ High-Mid In/Out", "hmf_on"),
        ("l_EQ High In/Out", "hf_on"),
    ] {
        r.both(["l_EQ On/Off", id], control);
    }
    r.put("mf_on", 0.);
    let filters = ["1", "2"].map(|n| r.all(["l_Filters On/Off", &format!("l_Filter {n} In/Out")]));
    for (n, on) in ["1", "2"].into_iter().zip(filters) {
        if on == Some(false) {
            r.skip(&[
                &format!("d_Filter {n} Frequency"),
                &format!("l_Filter {n} Slope 12/24dB"),
                &format!("l_Filter {n} Type"),
                &format!("d_Filter {n} Q"),
            ]);
        }
    }
    for part in [
        "EQ Low",
        "EQ Low-Mid",
        "EQ High-Mid",
        "EQ High",
        "Filter 1",
        "Filter 2",
    ] {
        let name = format!("{part} Listen In/Out");
        r.expect(&format!("l_{name}"), &name, 0.);
    }
    r.skip(&[
        "l_Meters Tab",
        "l_Order Tab",
        "l_EQ Tab",
        "l_EQ Range",
        "l_EQ Reveal",
        "l_Dynamics Tab",
        "l_Dynamics Range",
        "l_Dynamics Reveal",
    ]);
    match r.switch("l_Sc Filter In/Out") {
        Some(false) => r.skip(&["l_Sc Filter Type"]),
        // Even at its resting frequency an enabled filter affects the key.
        Some(true) => r.unread.push("Sc Filter In/Out".into()),
        None => {}
    }
    let mut used = [false; 2];
    for (n, on) in ["1", "2"].into_iter().zip(filters) {
        if on != Some(true) {
            continue;
        }
        // High pass and low pass. Band pass and notch have no counterpart.
        let side = match r.get(&format!("l_Filter {n} Type")) {
            Some(0.) => 0,
            Some(1.) => 1,
            _ => 2,
        };
        if side != 2 {
            // These two have no width.
            r.skip(&[&format!("d_Filter {n} Q")]);
        }
        if side == 2 || std::mem::replace(&mut used[side], true) {
            r.unread.push(format!("Filter {n}"));
            continue;
        }
        let name = ["hp", "lp"][side];
        r.put(&format!("{name}_on"), 1.);
        if let Some(steep) = r.switch(&format!("l_Filter {n} Slope 12/24dB")) {
            r.put(&format!("{name}_slope"), if steep { 3. } else { 1. });
        }
        let freq = format!("d_Filter {n} Frequency");
        r.copy(&[(&freq, &format!("{name}_freq"), 1.)]);
    }
    r.expect("l_Process Order", "Process Order", 0.);
    r.expect("l_Fader Volume Pre/Post", "Fader Volume Pre/Post", 0.);
    r.expect("d_Sc Filter Frequency", "Sc Filter", 20.);
    r.expect("l_Sc Source", "Sc Source", 0.);
    r.expect("l_Sc Detector Type Avg/Pk", "Sc Detector Type", 0.);
}

/// The order was found by comparing the positions with the named controls that
/// some sessions store next to them. The low-pass pair runs right to left.
fn delay(r: &mut Reader, slot: &Slot) {
    let at = positions(&slot.state, b"MD_3", 0);
    if at.len() < 14 {
        r.unread.push("all settings".into());
        return;
    }
    for (side, out) in ["l", "r"].into_iter().enumerate() {
        for (first, control, low, high) in [
            (2, "rate", 0., 20.),
            (6, "delay", 0., 5_000.),
            (8, "mix", 0., 100.),
            (10, "depth", 0., 100.),
            (12, "feedback", -100., 100.),
        ] {
            r.put(
                &format!("{out}_{control}"),
                low + at[first + side] * (high - low),
            );
        }
        r.put(&format!("{out}_lpf"), sweep(at[5 - side], 10., 22_000.));
        // Only the top of this scale is certain.
        if at[side] < 0.9999 {
            r.unread.push("Output".into());
        }
        let id = ["Invert Left", "Invert Right"][side];
        if slot.control(id).is_some_and(|v| v != 0) {
            r.put(&format!("{out}_invert"), 1.);
        }
    }
}

fn reverb(r: &mut Reader, slot: &Slot) {
    let at = positions(&slot.state, b"All ", 0);
    if at.len() < 9 {
        r.unread.push("all settings".into());
        return;
    }
    r.put("algorithm", (at[0] * 6.).round());
    r.put("size", (at[1] * 2.).round());
    r.put("gain", (at[2] - 1.) * 24.);
    r.put("mix", at[3] * 100.);
    r.put("diffusion", at[4] * 100.);
    r.put("decay", sweep(at[5], 0.1, 60.));
    r.put("hf_cut", sweep(at[6], 200., 20_000.));
    r.put("low_pass", sweep(at[7], 200., 20_000.));
    r.put("pre_delay", at[8] * 300.);
}

fn crush(r: &mut Reader, slot: &Slot) {
    let at = positions(&slot.state, b"All ", 0);
    if at.len() < 8 {
        r.unread.push("all settings".into());
        return;
    }
    r.put("bits", (2. + at[2] * 22.).round());
    r.put("distortion", at[6] * 100.);
    r.put("saturation", at[7] * 100.);
    // Two positions remain, and nothing tells which one is the sample rate.
    if at[0].min(at[1]) < 0.999 {
        r.unread.push("Sample Rate and Anti-Alias Filter".into());
    }
    if at[3] > 0. || at[4] > 0. {
        r.unread.push("Noise".into());
    }
}

/// The ends of our key filters switch them off, so an active one stays just inside.
fn key_filter(r: &mut Reader, id: &str, control: &str) {
    match r.get(id) {
        Some(hz) => {
            let kept = hz.clamp(20.01, 19_999.);
            r.put(control, kept);
            if (kept - hz).abs() > 0.01 * hz.abs().max(1.) {
                r.unread.push(id.trim_start_matches("d_").into());
            }
        }
        None => r.unread.push(id.into()),
    }
}

fn modern(r: &mut Reader) {
    r.copy(&[
        ("d_Input Trim", "input", 1.),
        ("d_Output Level", "output", 1.),
        ("d_Dry Mix", "dry", 1.),
        ("d_Ratio", "ratio", 1.),
        ("d_Knee", "knee", 1.),
        ("d_Attack Time", "attack", 1000.),
        ("d_Release Time", "release", 1000.),
        ("d_Gain Makeup", "gain", 1.),
        ("d_Threshold", "threshold", 1.),
        ("d_Depth", "depth", -1.),
        ("l_Sc Listen In/Out", "key_listen", 1.),
    ]);
    match r.switch("l_Sc Filter In/Out") {
        Some(true) => match r.get("l_Sc Filter Type") {
            Some(0.) => key_filter(r, "d_Sc Filter Frequency", "key_hp"),
            Some(1.) => key_filter(r, "d_Sc Filter Frequency", "key_lp"),
            _ => r.unread.push("Sc Filter".into()),
        },
        Some(false) => r.skip(&["l_Sc Filter Type", "d_Sc Filter Frequency", "d_Sc Filter Q"]),
        None => {}
    }
    r.skip(&["l_Meters Tab"]);
    r.expect("l_Compression Solo", "Compression Solo", 0.);
    // Our detector follows peaks.
    r.expect("l_Sc Detector Type", "Sc Detector Type", 4.);
}

fn studio_reverb(r: &mut Reader) {
    r.copy(&[
        ("d_Dcay", "decay", 1.),
        ("d_RMix", "mix", 10.),
        ("d_PDly", "pre_delay", 1.),
    ]);
    r.put("gain", 0.);
    // The rooms and the tone scale of this one are not known.
    r.unread.extend(["Type".into(), "Tone".into()]);
}

fn tape_echo(r: &mut Reader) {
    r.copy(&[
        ("d_InpG", "input", 1.),
        ("d_OutG", "output", 1.),
        ("d_Vol ", "mix", 100. / 9.),
        ("d_Sust", "feedback", 1.),
        ("d_Rec ", "record", 1.),
        ("d_Wow ", "wow", 100.),
        ("d_Tilt", "tilt", 1.),
        ("l_Hiss", "hiss", 1.),
    ]);
    // Without it the length of the delay is not known.
    if let Some(longer) = r.switch("l_4X  ") {
        let scale = if longer { 4000. } else { 1000. };
        r.copy(&[("d_EDly", "delay", scale)]);
    }
    // The saved time already fits the tempo it was saved at.
    r.expect("l_Sync", "Sync", 0.);
}

fn drive(r: &mut Reader) {
    r.copy(&[
        ("d_Driv", "drive", 1.),
        ("d_Mix", "mix", 100.),
        ("d_Tone", "tone", 1.),
        ("d_Levl", "level", 1.),
        ("d_InpG", "input", 1.),
        ("d_OutG", "output", 1.),
    ]);
}

/// Knob marks sit at even distances on the panel.
fn mark(at: f64) -> f64 {
    let marks = [-60., -48., -36., -30., -24., -18., -12., -6., 0.];
    let place = at.clamp(0., 1.) * 8.;
    let n = (place as usize).min(7);
    marks[n] + (marks[n + 1] - marks[n]) * (place - n as f64)
}

fn fet(r: &mut Reader, slot: &Slot) {
    let at = positions(&slot.state, b"All ", 0);
    if at.len() < 5 {
        r.unread.push("all settings".into());
        return;
    }
    r.put("input", mark(at[0]));
    r.put("output", mark(at[1]));
    // Both times shorten as the knobs turn up.
    r.put("attack", sweep(1. - at[2], 20., 800.));
    r.put("release", sweep(1. - at[3], 50., 1_100.));
    r.put("ratio", (at[4] * 4.).round());
}

fn opto(r: &mut Reader, slot: &Slot) {
    let product = r.to.compatibility.as_ref().map(|c| c.product.as_str());
    let later = product == Some("LA3A");
    let at = positions(&slot.state, b"All ", 0);
    if at.len() < 4 {
        r.unread.push("all settings".into());
        return;
    }
    r.put("gain", at[0] * 100.);
    r.put("reduction", at[1] * 100.);
    r.put("limit", at[3].round());
    if later {
        // The resting place of this control is not known for the later model.
        r.unread.push("Sidechain Filter".into());
    } else {
        r.put("emphasis", (1. - at[2]) * 100.);
    }
}

fn program(r: &mut Reader, slot: &Slot) {
    let at = positions(&slot.state, b"All ", 0);
    if at.len() < 8 {
        r.unread.push("all settings".into());
        return;
    }
    for (n, control) in [
        (0, "low_boost"),
        (1, "low_cut"),
        (2, "high_boost"),
        (3, "high_cut"),
        (5, "bandwidth"),
    ] {
        r.put(control, at[n] * 10.);
    }
    r.put("low_freq", (at[4] * 3.).round());
    r.put("high_freq", (at[6] * 6.).round());
    r.put("cut_freq", (at[7] * 2.).round());
}

/// The order was found by comparing the state with the named controls that some
/// sessions store next to it. Times are in seconds, sizes in meters.
fn hall(r: &mut Reader, slot: &Slot) {
    let product = r.to.compatibility.as_ref().map(|c| c.product.as_str());
    let chunks = chunks(&slot.state);
    let body = chunks.get(&b"All "[..]).copied().unwrap_or_default();
    // Another product of this family orders its state in a way we do not know.
    if product != Some("rvb1") || body.len() < 88 * 4 {
        r.tell(&["all settings"]);
        return;
    }
    let word = |n: usize| {
        body[n * 4..]
            .first_chunk()
            .map_or(0, |b| i32::from_be_bytes(*b))
    };
    let real = |n: usize| {
        body[n * 4..]
            .first_chunk()
            .map_or(0., |b| f64::from_be_bytes(*b))
    };
    let mut places = vec![
        (6, "mix".to_string(), 100.),
        (8, "width".into(), 100.),
        (10, "level".into(), 100.),
        (12, "time".into(), 1.),
        (14, "attack".into(), 100.),
        (16, "spread".into(), 100.),
        (18, "size".into(), 1.),
        (20, "diffusion".into(), 100.),
        (22, "pre_delay".into(), 1000.),
        (24, "hf_cut".into(), 1.),
        (26, "damping".into(), 1.),
        (29, "er_level".into(), 100.),
        (31, "er_spread".into(), 100.),
        (33, "er_delay".into(), 1000.),
        (36, "ratio".into(), 1.),
        (38, "threshold".into(), 1.),
        (40, "chorus".into(), 100.),
        (42, "chorus_rate".into(), 1.),
        (44, "eq_low".into(), 1.),
        (46, "eq_high".into(), 1.),
        (48, "low_gain".into(), 1.),
        (50, "mid_gain".into(), 1.),
        (52, "high_gain".into(), 1.),
        (54, "color_low".into(), 1.),
        (56, "color_high".into(), 1.),
        (58, "low_decay".into(), 1.),
        (60, "mid_decay".into(), 1.),
        (62, "high_decay".into(), 1.),
    ];
    for n in 0..6 {
        places.push((64 + n * 2, format!("er_{}_level", n + 1), 1.));
        places.push((76 + n * 2, format!("er_{}_time", n + 1), 1000.));
    }
    for (n, control, scale) in places {
        if real(n).is_finite() {
            r.put(&control, real(n) * scale);
        } else {
            r.unread.push(control);
        }
    }
    r.put("er_on", f64::from(u8::from(word(35) != 0)));
    if word(5) != 0 {
        r.tell(&["100% Wet Mix"]);
    }
}

/// Named controls of one session confirm the order.
fn modular(r: &mut Reader, slot: &Slot) {
    let at = positions(&slot.state, b"All ", 0);
    if at.len() < 7 {
        r.tell(&["all settings"]);
        return;
    }
    r.put("input", (at[0] - 1.) * 12.);
    r.put("effect", (at[1] * 3.).round());
    r.put("amount", at[3] * 100.);
    r.put("modulation", (at[4] * 3.).round());
    r.put("depth", at[5] * 100.);
    // The scales of these two are not known.
    r.tell(&["Effect Frequency", "Mod Rate/Slew/Thresh"]);
}

/// One session names the first position. The top leaves the filter open.
fn ladder(r: &mut Reader, slot: &Slot) {
    match positions(&slot.state, b"All ", 0).first() {
        Some(&at)
            if r.to
                .compatibility
                .as_ref()
                .is_some_and(|c| c.product == "LOWP") =>
        {
            // Only the top of this scale is certain. Sessions name it 1.0 and
            // store the word below the highest.
            if at >= 1. - 0.5f64.powi(31) {
                r.put("cutoff", 20_000.);
            } else {
                r.tell(&["Filter Cutoff"]);
            }
            r.tell(&["Resonance", "Envelope", "Drive", "Mix", "Slope", "Response"]);
        }
        _ => r.tell(&["all settings"]),
    }
}

/// Only the noise control reaches this far down. Nothing tells the others apart.
fn tape(r: &mut Reader) {
    r.skip(&[
        "d_sld1", "l_sld2", "d_sld4", "d_sld5", "l_sld6", "l_sld7", "l_sld8",
    ]);
    r.copy(&[("d_sld3", "noise", 1.)]);
    r.tell(&[
        "Drive",
        "Output",
        "Bias",
        "Speed",
        "Machine",
        "Formula",
        "Cal Adjust",
    ]);
}

/// Named controls of three sessions confirm the order and the scales.
fn amp(r: &mut Reader) {
    for (id, control) in [("d_sld1", "input"), ("d_sld2", "output")] {
        match r.get(id).filter(|v| *v >= 0.) {
            Some(v) => r.put(control, (20. * v.log10()).max(-60.)),
            None => r.unread.push(control.into()),
        }
    }
    r.copy(&[
        ("d_sld3", "gate", 1.),
        ("d_sld4", "gate_release", 1000.),
        ("d_sld7", "gain1", 1.),
        ("d_sld8", "gain2", 1.),
        ("d_sld9", "master", 1.),
        ("d_sldA", "treble", 1.),
        ("d_sldB", "middle", 1.),
        ("d_sldC", "bass", 1.),
        ("d_sldD", "presence", 1.),
        ("l_sldE", "bright", 1.),
        ("d_sldF", "tremolo", 1.),
        ("d_sldG", "tremolo_rate", 1.),
        ("d_sldN", "breakup", 1.),
    ]);
    for (id, control) in [("l_sld5", "amp_on"), ("l_sldJ", "cab_on")] {
        // These say what is left out.
        match r.get(id) {
            Some(v) => r.put(control, f64::from(u8::from(v == 0.))),
            None => r.unread.push(control.into()),
        }
    }
    // The models behind these numbers are not known.
    r.skip(&["l_sld6", "l_sldK", "l_sldL"]);
    r.tell(&["Amp Type", "Cab Type", "Mic Type"]);
    r.expect("l_sldM", "Mic Axis", 0.);
    r.expect("d_sldO", "Frequency", 1.);
    r.expect("l_sldP", "sldP", 1.);
}

/// The letters mean the same as in the other compressor of this maker.
fn bus(r: &mut Reader) {
    r.copy(&[
        ("d_sldC", "threshold", 1.),
        ("d_sld1", "attack", 1000.),
        ("l_sld2", "ratio", 1.),
        ("d_sld3", "release", 1000.),
        ("d_sldD", "makeup", 1.),
    ]);
    r.expect("l_sldE", "sldE", 0.);
    r.expect("l_sldF", "sldF", 0.);
}

fn auto_pan(r: &mut Reader) {
    r.copy(&[
        ("d_outg", "output", 1.),
        ("d_wdth", "width", 1.),
        ("d_temp", "tempo", 1.),
        ("l_ones", "single", 1.),
        ("l_etrg", "trigger", 1.),
        ("d_thrs", "threshold", 1.),
        ("d_attk", "attack", 1.),
        ("d_rels", "release", 1.),
    ]);
    r.skip(&["l_vers"]);
    // Selectors are only certain where they rest.
    r.expect("l_mods", "Mod Source", 0.);
    r.expect("l_dirn", "Direction", 0.);
    r.expect("l_wave", "Waveform", 0.);
    r.expect("l_dura", "Duration", 4.);
    r.expect("l_mtrg", "MIDI Trigger", 0.);
    r.expect("l_mbck", "MIDI Beat Clock", 0.);
    r.expect("l_ukey", "Key Input", 0.);
    r.expect("d_offs", "Offset", 50.);
    r.expect("d_angl", "Angle", 0.);
    r.expect("d_posi", "Position", 100.);
    r.expect("d_sprd", "Spread", 75.);
}

/// Sounds are not ours to play, so the nearest of our own takes the place of the
/// one the saved description names.
fn layers(r: &mut Reader, slot: &Slot) {
    let chunks = chunks(&slot.state);
    let of = |code: &[u8]| chunks.get(code).copied().unwrap_or_default();
    if r.row.len() >= 107 {
        // The knobs around zero, then twenty-five controls for each part.
        r.line(&[
            (0, "attack", -100., 100.),
            (1, "decay", -100., 100.),
            (2, "release", -100., 100.),
            (3, "cutoff", -100., 100.),
            (4, "envelope", -100., 100.),
            (14, "a_pan", -100., 100.),
            (15, "a_on", 0., 1.),
            (20, "a_low", 0., 127.),
            (21, "a_high", 0., 127.),
        ]);
        let up = (r.row[18] * 72.).round() - 36.;
        r.put("a_transpose", up);
        r.expect_at(5, "Fine Tune", 0.5);
        r.expect_at(19, "Part A Fine Tune", 0.5);
        r.expect_at(28, "Part A Arp On", 0.);
        r.tell(&[
            "Master Level",
            "Part A Level",
            "Part A Edit",
            "Part B, C and D",
            "Effects",
        ]);
    } else {
        r.tell(&["all settings"]);
    }
    // The description is found by its own chunk, whatever became of the controls.
    let about = if chunks.contains_key(&b"Wzoo"[..]) {
        let text = of(b"Wzoo").get(626..).unwrap_or_default();
        text.split(|&b| b == 0).next().unwrap_or_default()
    } else {
        let key = b"\"blob\":\"";
        let body = of(b"juce");
        let at = body.windows(key.len()).position(|w| w == key);
        let text = at.map_or(&[][..], |at| &body[at + key.len()..]);
        text.split(|&b| b == b'"').next().unwrap_or_default()
    };
    let about = String::from_utf8_lossy(about).to_lowercase();
    // The last word counts, as in "strings pad".
    let sounds = [
        ("pad", 0.),
        ("string", 1.),
        ("brass", 2.),
        ("lead", 3.),
        ("bass", 4.),
        ("pluck", 5.),
        ("dulcimer", 5.),
        ("guitar", 5.),
        ("piano", 6.),
        ("vibraphone", 7.),
        ("celeste", 7.),
        ("bell", 7.),
        ("organ", 8.),
    ];
    let first = about.split('.').next().unwrap_or_default();
    let found = sounds.iter().filter_map(|s| Some((first.rfind(s.0)?, s.1)));
    if let Some((_, sound)) = found.max_by_key(|f| f.0) {
        r.put("a_sound", sound);
    }
    r.tell(&["Sound"]);
}

/// Named controls of one session confirm the order.
fn organ(r: &mut Reader) {
    for n in 0..9 {
        let bar = (r.row[3 + n] * 8.).round();
        r.put(&format!("bar_{}", n + 1), bar);
    }
    r.line(&[
        (13, "percussion", 0., 1.),
        (17, "key_click", 0., 100.),
        (28, "balance", -100., 100.),
        (29, "spread", 0., 100.),
    ]);
    if r.row[13] > 0.5 {
        r.tell(&["Perc. Level", "Perc. Decay", "Perc. Harm."]);
    }
    r.tell(&[
        "Scanner",
        "Tonewheels",
        "Ext. Level",
        "Drive",
        "Character",
        "High Cut",
        "Crossover",
        "Speed",
    ]);
    r.expect_at(2, "Organ Input", 0.5);
    r.expect_at(25, "Slow Rate", 0.5);
    r.expect_at(26, "Fast Rate", 0.5);
    r.expect_at(30, "Output", 0.5);
    r.expect_at(31, "Acc / Dec", 0.5);
}

fn note_stack(r: &mut Reader) {
    for n in 1..=9 {
        let id = |what: &str| format!("l_Note_Control_{n}_{what}");
        r.copy(&[
            (&id("Enabled"), &format!("note_{n}"), 1.),
            (&id("NoteOffset"), &format!("note_{n}_offset"), 1.),
            (&id("Velocity"), &format!("note_{n}_velocity"), 1.),
            (&id("Probability"), &format!("note_{n}_chance"), 1.),
        ]);
        let active = r.switch(&id("Active"));
        if active.is_some_and(|on| r.get(&id("Enabled")) != Some(f64::from(u8::from(on)))) {
            r.unread.push(format!("Note {n} Active"));
        }
    }
}

fn pitch_control(r: &mut Reader) {
    r.copy(&[
        ("l_SelByPitch_ID", "key_on", 1.),
        ("l_SelByPitch_Filter_ID", "key_side", 1.),
        ("l_SelByPitch_RangeMin_ID", "key_low", 1.),
        ("l_SelByPitch_RangeMax_ID", "key_high", 1.),
        ("l_SelByVel_ID", "vel_on", 1.),
        ("l_SelByVel_Filter_ID", "vel_side", 1.),
        ("l_SelByVel_RangeMin_ID", "vel_low", 1.),
        ("l_SelByVel_RangeMax_ID", "vel_high", 1.),
        ("l_PitchTrans_Type_ID", "mode", 1.),
        ("l_PitchTrans_ByOctaves_ID", "octaves", 1.),
        ("l_PitchTrans_BySemitones_ID", "semitones", 1.),
        ("l_PitchTrans_ByRangeMin_ID", "from", 1.),
        ("l_PitchTrans_ByRangeMax_ID", "to", 1.),
        ("l_PitchTrans_AllNotesToPitch_ID", "all", 1.),
        ("l_PitchTrans_InKeyScaleSteps_ID", "steps", 1.),
    ]);
}

fn velocity_control(r: &mut Reader) {
    r.copy(&[
        ("l_VelSelByPitch_ID", "key_on", 1.),
        ("l_VelSelByPitch_Filter_ID", "key_side", 1.),
        ("l_VelSelByPitch_RangeMin_ID", "key_low", 1.),
        ("l_VelSelByPitch_RangeMax_ID", "key_high", 1.),
        ("l_VelSelByVel_ID", "vel_on", 1.),
        ("l_VelSelByVel_Filter_ID", "vel_side", 1.),
        ("l_VelSelByVel_RangeMin_ID", "vel_low", 1.),
        ("l_VelSelByVel_RangeMax_ID", "vel_high", 1.),
        ("l_VelCtrl_Type_ID", "mode", 1.),
        ("l_VelCtrl_SetAllTo_ID", "set", 1.),
        ("l_VelCtrl_Add_ID", "add", 1.),
        ("l_VelCtrl_Subtract_ID", "subtract", 1.),
        ("d_VelCtrl_ScaleBy_ID", "scale", 100.),
        ("l_VelCtrl_EnableLimit_ID", "limit", 1.),
        ("l_VelCtrl_LimitMin_ID", "limit_low", 1.),
        ("l_VelCtrl_LimitMax_ID", "limit_high", 1.),
        ("l_VelCtrl_EnableRandomize_ID", "randomize", 1.),
        ("d_VelCtrl_Randomize_ID", "amount", 100.),
    ]);
    r.expect("l_VelCtrl_ApplyNoteType_ID", "Apply to", 0.);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(records: &[(&str, f64)]) -> Vec<u8> {
        let mut body = vec![1; 4];
        for (id, value) in records {
            body.extend(id.as_bytes());
            body.resize(body.len() + 4 - id.len() % 4, 0);
            if id.starts_with("d_") {
                body.extend(value.to_be_bytes());
            } else {
                body.extend((*value as i32).to_be_bytes());
            }
        }
        let size = body.len() as u32 + 56;
        let mut out = [[1, 0, 0, 0], size.to_le_bytes(), size.to_be_bytes()].concat();
        out.extend([255; 4]);
        out.extend(b"TESTTESTTESTelck");
        out.extend([0; 32]);
        out.extend(body);
        out.extend([0; 4]);
        out
    }
    fn slot(records: &[(&str, f64)]) -> Slot {
        Slot {
            plugin: 0,
            active: true,
            key: None,
            state: state(records),
            controls: BTreeMap::new(),
        }
    }
    fn near(insert: &Insert, id: &str, want: f32) {
        let p = spec(&insert.plugin).unwrap();
        let p = p.params.iter().find(|p| p.id == id).unwrap();
        let got = insert.value(p);
        assert!((got - want).abs() < 1e-3 * want.abs().max(1.), "{id} {got}");
    }
    #[test]
    fn saved_controls_reach_the_right_knobs_in_our_units() {
        let mut comp = Insert::new("comp");
        let saved = slot(&[
            ("d_sldG", 11.25),
            ("d_sld2", 4.),
            ("d_sld1", 0.006),
            ("d_sld3", 0.175),
            ("d_sldD", 8.),
            ("d_sldC", -30.),
            ("l_LoFE", 0.),
            ("d_LoFF", 200.),
            ("l_HiFE", 0.),
        ]);
        assert!(apply(&saved, &mut comp).is_empty());
        for (id, want) in [
            ("knee", 11.25),
            ("ratio", 4.),
            ("attack", 6.),
            ("release", 175.),
            ("gain", 8.),
            ("threshold", -30.),
            ("key_hp", 20.),
        ] {
            near(&comp, id, want);
        }
        // An unknown layout keeps the defaults and says so.
        let mut comp = Insert::new("comp");
        let odd = Slot {
            state: vec![9; 90],
            ..saved
        };
        assert_eq!(apply(&odd, &mut comp), ["all settings"]);
        assert!(comp.params.is_empty());
    }
    /// Built by hand as real files have it: the size of a chunk counts its own head,
    /// and the description is not in the first one.
    #[test]
    fn a_sound_in_a_later_chunk_is_found() {
        // Too few controls to be read, or none, leave the description as it is.
        for controls in [Some(120), Some(106), None] {
            a_described_sound_is_found(controls);
        }
    }
    fn a_described_sound_is_found(controls: Option<usize>) {
        let chunk = |code: &[u8; 4], name: &[u8], data: &[u8]| {
            let mut head = (56 + data.len() as u32).to_be_bytes().to_vec();
            head.extend([[0; 4], *b"Wzoo", *b"WSL1", *b"WSL1", *code].concat());
            head.extend(name);
            head.resize(56, 0);
            [&head, data].concat()
        };
        let mut words = vec![0; 758];
        let about = b"Natural Grand Piano.\0ar With Light Reverb";
        words[626..626 + about.len()].copy_from_slice(about);
        let row = |n| chunk(b"elck", b"Complete Controls State", &unnamed(&vec![0.; n]));
        let chunks = [
            controls.map(row).unwrap_or_default(),
            chunk(b"Wzoo", b"", &words),
            chunk(b"midi", b"", &[0; 9]),
            chunk(b"ArUI", b"", &[0; 76]),
        ];
        let chunks = chunks.concat();
        let size = (chunks.len() as u32).to_le_bytes();
        let saved = Slot {
            state: [&[1, 0, 0, 0][..], &size, &chunks, &[0; 4]].concat(),
            ..slot(&[])
        };
        let mut insert = stand_in("Wzoo", "WSL1");
        let unread = apply(&saved, &mut insert);
        near(&insert, "a_sound", 6.);
        assert!(!told(&unread, "unrecognized data"));
        assert_eq!(told(&unread, "all settings"), controls != Some(120));
    }
    #[test]
    fn stored_positions_become_settings() {
        let state = |code: &[u8; 4], skip: usize, at: &[f64]| {
            let mut body = vec![0; skip];
            for v in at {
                let word = ((v * 2. - 1.) * 2f64.powi(31)).clamp(-(2f64.powi(31)), 2147483647.);
                body.extend((word as i32).to_be_bytes());
            }
            state_of(&[(code, body)])
        };
        // 631.6 ms is a quarter note at 95 BPM, the tempo of the measured session.
        let at = [
            1., 1., 0., 0.1, 1., 0.5, 0.12632, 0.09474, 0.25, 1., 0., 0., 0.5, 1.,
        ];
        let mut delay = Insert::new("moddelay");
        assert!(apply(&state(b"MD_3", 0, &at), &mut delay).is_empty());
        near(&delay, "l_delay", 631.6);
        near(&delay, "r_delay", 473.7);
        near(&delay, "r_rate", 2.);
        near(&delay, "l_mix", 25.);
        near(&delay, "r_feedback", 100.);
        near(&delay, "l_lpf", (10f32 * 22_000.).sqrt());
        near(&delay, "r_lpf", 22_000.);
        let at = [1. / 3., 1., 1., 0.25, 0.79, 0.5, 1., 1., 0.02];
        let mut verb = Insert::new("verb");
        assert!(apply(&state(b"All ", 0, &at), &mut verb).is_empty());
        near(&verb, "algorithm", 2.);
        near(&verb, "size", 2.);
        near(&verb, "gain", 0.);
        near(&verb, "mix", 25.);
        near(&verb, "pre_delay", 6.);
        let at = [1., 1., 14. / 22., 0., 0., 0.5, 0.19, 0.04];
        let mut crush = Insert::new("lofi");
        assert!(apply(&state(b"All ", 0, &at), &mut crush).is_empty());
        near(&crush, "bits", 16.);
        near(&crush, "distortion", 19.);
        // Values one session stores both as positions and as named controls.
        let mut fet = Insert::new("fet");
        let at = [0.375, 0.625, 0., 1., 0.25, 1., 0.5];
        assert!(apply(&state(b"All ", 0, &at), &mut fet).is_empty());
        near(&fet, "input", -30.);
        near(&fet, "output", -18.);
        near(&fet, "attack", 800.);
        near(&fet, "release", 50.);
        near(&fet, "ratio", 1.);
        let mut opto = Insert::new("opto");
        let at = [0.502, 0.405, 1., 1., 0., 0.5];
        assert!(apply(&state(b"All ", 0, &at), &mut opto).is_empty());
        near(&opto, "gain", 50.2);
        near(&opto, "reduction", 40.5);
        near(&opto, "limit", 1.);
        near(&opto, "emphasis", 0.);
        let mut eq = Insert::new("program");
        let at = [0.465, 0.047, 0.44, 0.115, 2. / 3., 0.517, 0.5, 0., 0.5];
        assert!(apply(&state(b"All ", 0, &at), &mut eq).is_empty());
        near(&eq, "low_boost", 4.65);
        near(&eq, "high_cut", 1.15);
        near(&eq, "low_freq", 2.);
        near(&eq, "high_freq", 3.);
        near(&eq, "bandwidth", 5.17);
        near(&eq, "cut_freq", 0.);
    }
    #[test]
    fn a_modern_compressor_keeps_its_depth_and_filter() {
        let mut comp = Insert::new("procomp");
        let mut saved = vec![
            ("d_Input Trim", -3.),
            ("d_Output Level", 2.),
            ("d_Dry Mix", 25.),
            ("d_Ratio", 3.),
            ("d_Knee", 15.),
            ("d_Attack Time", 0.0659),
            ("d_Release Time", 0.1),
            ("d_Gain Makeup", 1.),
            ("d_Threshold", -13.6),
            ("d_Depth", -36.1),
            ("l_Sc Filter In/Out", 1.),
            ("l_Sc Filter Type", 0.),
            ("d_Sc Filter Frequency", 54.227),
            ("l_Sc Listen In/Out", 0.),
            ("l_Sc Detector Type", 4.),
        ];
        assert!(apply(&slot(&saved), &mut comp).is_empty());
        near(&comp, "attack", 65.9);
        near(&comp, "depth", 36.1);
        near(&comp, "key_hp", 54.227);
        near(&comp, "dry", 25.);
        saved[14].1 = 3.;
        assert_eq!(apply(&slot(&saved), &mut comp), ["Sc Detector Type"]);
    }
    #[test]
    fn pedals_keep_their_panels() {
        let mut echo = Insert::new("tapeecho");
        let mut saved = vec![
            ("d_Vol ", 9.),
            ("l_LIns", 1.),
            ("d_InpG", 1.),
            ("d_OutG", 0.5),
            ("d_Sust", 4.86),
            ("l_4X  ", 0.),
            ("d_EDly", 0.375),
            ("l_Sync", 0.),
            ("d_Rec ", 3.),
            ("d_Wow ", 0.0035),
            ("d_Tilt", 7.),
            ("l_Hiss", 0.),
        ];
        assert_eq!(apply(&slot(&saved), &mut echo), ["LIns"]);
        near(&echo, "mix", 100.);
        near(&echo, "output", 0.5);
        near(&echo, "delay", 375.);
        near(&echo, "wow", 0.35);
        saved[5].1 = 1.;
        saved[7].1 = 6.;
        assert_eq!(apply(&slot(&saved), &mut echo), ["Sync", "LIns"]);
        near(&echo, "delay", 1500.);
        let pedal = slot(&[
            ("d_Driv", 1.68),
            ("d_Mix", 1.),
            ("d_Tone", 8.),
            ("d_Levl", 6.85),
            ("d_InpG", 1.),
            ("d_OutG", 1.),
        ]);
        for (product, voice) in [("GJRC", 0.), ("BkOp", 1.)] {
            let mut drive = Insert::standing_in(brotools_engine::plugins::Identity {
                manufacturer: "Digi".into(),
                product: product.into(),
                ..Default::default()
            });
            assert!(apply(&pedal, &mut drive).is_empty());
            near(&drive, "voice", voice);
            near(&drive, "tone", 8.);
        }
        let mut flanger = Insert::new("flanger");
        let saved = [
            ("d_Mix", 1.),
            ("d_Sped", 2.05),
            ("d_Dpth", 8.9),
            ("d_Fdbk", 24.5),
            ("d_PDly", 2.4),
            ("l_Sync", 0.),
        ];
        assert!(apply(&slot(&saved), &mut flanger).is_empty());
        near(&flanger, "speed", 2.05);
        near(&flanger, "feedback", 24.5);
        let mut verb = Insert::new("verb");
        let saved = [("d_Dcay", 2.25), ("d_RMix", 10.), ("d_PDly", 27.5)];
        assert_eq!(apply(&slot(&saved), &mut verb), ["Type", "Tone"]);
        near(&verb, "decay", 2.25);
        near(&verb, "mix", 100.);
        near(&verb, "pre_delay", 27.5);
    }
    #[test]
    fn active_key_filters_never_land_on_their_off_positions() {
        for (kind, hz, control, want, moved) in [
            (0., 20., "key_hp", 20.01, false),
            (0., 5., "key_hp", 20.01, true),
            (1., 20_000., "key_lp", 19_999., false),
            (1., 24_000., "key_lp", 19_999., true),
        ] {
            let mut comp = Insert::new("procomp");
            let saved = [
                ("l_Sc Filter In/Out", 1.),
                ("l_Sc Filter Type", kind),
                ("d_Sc Filter Frequency", hz),
            ];
            let unread = apply(&slot(&saved), &mut comp);
            let told = unread.iter().any(|u| u == "Sc Filter Frequency");
            assert_eq!(told, moved, "{hz} Hz");
            near(&comp, control, want);
            assert!(comp.params.contains_key(control), "{control} is off");
        }
    }
    fn state_of(chunks: &[(&[u8; 4], Vec<u8>)]) -> Slot {
        let sizes = chunks.iter().map(|c| c.1.len() as u32 + 56);
        let size = sizes.sum::<u32>();
        let mut out = [[1, 0, 0, 0], size.to_le_bytes()].concat();
        for (code, body) in chunks {
            out.extend((body.len() as u32 + 56).to_be_bytes());
            out.extend([0; 16]);
            out.extend(*code);
            out.extend([0; 32]);
            out.extend(body);
        }
        out.extend([0; 4]);
        Slot {
            state: out,
            ..slot(&[])
        }
    }
    fn positions_of(at: &[f64]) -> Vec<u8> {
        let word = |v: f64| ((v * 2. - 1.) * 2f64.powi(31)).clamp(-(2f64.powi(31)), 2147483647.);
        at.iter()
            .flat_map(|v| (word(*v) as i32).to_be_bytes())
            .collect()
    }
    fn unnamed(values: &[f64]) -> Vec<u8> {
        let one = |v: &f64| [&b"d_\0\0"[..], &v.to_be_bytes()].concat();
        [vec![1; 4], values.iter().flat_map(one).collect()].concat()
    }
    fn stand_in(maker: &str, product: &str) -> Insert {
        Insert::standing_in(brotools_engine::plugins::Identity {
            manufacturer: maker.into(),
            product: product.into(),
            ..Default::default()
        })
    }
    fn told(unread: &[String], name: &str) -> bool {
        unread.iter().any(|u| u == name)
    }
    #[test]
    fn channel_strip_keeps_disabled_volume_hysteresis_and_listen() {
        let mut strip = stand_in(PTX_MAKER, "ChSt");
        let saved = slot(&[
            ("l_Fader Volume On/Off", 0.),
            ("d_Fader Volume", -7.),
            ("l_Dynamics On/Off", 1.),
            ("l_Exp In/Out", 1.),
            ("d_Exp Ratio", 100.),
            ("d_Exp Hysteresis", 9.),
            ("l_Sc Listen In/Out", 1.),
            ("l_Sc Source", 7.),
            ("l_Sc Filter In/Out", 1.),
            ("d_Sc Filter Frequency", 20.),
            ("l_Fader Volume Pre/Post", 1.),
        ]);
        let unread = apply(&saved, &mut strip);
        for (name, value) in [
            ("fader_on", 0.),
            ("output", -7.),
            ("gate_hysteresis", 9.),
            ("key_listen", 1.),
        ] {
            near(&strip, name, value);
        }
        for name in ["Sc Source", "Fader Volume Pre/Post", "Sc Filter In/Out"] {
            assert!(told(&unread, name));
        }
        for name in ["Fader Volume On/Off", "Exp Hysteresis", "Sc Listen In/Out"] {
            assert!(!told(&unread, name));
        }
        for hysteresis in [-0.001, 30.001, f64::NAN, f64::INFINITY] {
            let mut invalid = stand_in(PTX_MAKER, "ChSt");
            let failed = apply(
                &slot(&[
                    ("d_Exp Hysteresis", hysteresis),
                    ("l_Fader Volume On/Off", 1.),
                    ("d_Fader Volume", 12.001),
                ]),
                &mut invalid,
            );
            assert!(told(&failed, "Exp Hysteresis") && told(&failed, "d_Fader Volume"));
            near(&invalid, "gate_hysteresis", 0.);
            near(&invalid, "output", 0.);
        }
        let mut incomplete = stand_in(PTX_MAKER, "ChSt");
        let missing = apply(
            &slot(&[("d_Fader Volume", -8.), ("l_Sc Listen In/Out", 2.)]),
            &mut incomplete,
        );
        assert!(told(&missing, "Fader Volume On/Off") && told(&missing, "Sc Listen In/Out"));
        near(&incomplete, "output", 0.);
        near(&incomplete, "key_listen", 0.);
    }
    #[test]
    fn a_hall_reads_seconds_meters_and_reflections() {
        let mut body = vec![0; 95 * 4];
        let mut real = |n: usize, v: f64| body[n * 4..n * 4 + 8].copy_from_slice(&v.to_be_bytes());
        for (n, v) in [
            (6, 0.5),
            (8, 1.),
            (10, 1.),
            (12, 2.5),
            (14, 0.4),
            (16, 0.7),
            (18, 30.),
            (20, 0.8),
            (22, 0.025),
            (24, 3000.),
            (26, 4000.),
            (29, 0.6),
            (31, 1.),
            (36, 1.),
            (38, -12.),
            (42, 1.),
            (44, 400.),
            (46, 3000.),
            (52, -6.),
            (54, 400.),
            (56, 3000.),
            (58, 1.5),
            (60, 1.),
            (62, 1.),
            (64, -3.),
            (86, 0.45),
        ] {
            real(n, v);
        }
        body[35 * 4 + 3] = 1;
        let mut insert = stand_in("Digi", "rvb1");
        let saved = state_of(&[(b"All ", body.clone())]);
        assert_eq!(apply(&saved, &mut insert), Vec::<String>::new());
        for (id, want) in [
            ("mix", 50.),
            ("time", 2.5),
            ("size", 30.),
            ("pre_delay", 25.),
            ("hf_cut", 3000.),
            ("damping", 4000.),
            ("er_on", 1.),
            ("er_1_level", -3.),
            ("er_6_time", 450.),
            ("high_gain", -6.),
            ("low_decay", 1.5),
        ] {
            near(&insert, id, want);
        }
        // The other hall keeps its state in an order nobody has shown.
        let mut other = stand_in("Digi", "svrb");
        assert_eq!(apply(&saved, &mut other), ["all settings"]);
        assert!(other.params.is_empty());
        body.truncate(300);
        let mut short = stand_in("Digi", "rvb1");
        assert_eq!(
            apply(&state_of(&[(b"All ", body)]), &mut short),
            ["all settings"]
        );
    }
    #[test]
    fn effects_tell_what_they_cannot_read() {
        let at = positions_of(&[1., 2. / 3., 0.4, 0.25, 1., 0.2, 0.35]);
        let mut insert = stand_in("Digi", "SciF");
        let unread = apply(&state_of(&[(b"All ", at)]), &mut insert);
        assert_eq!(unread, ["Effect Frequency", "Mod Rate/Slew/Thresh"]);
        near(&insert, "effect", 2.);
        near(&insert, "modulation", 3.);
        near(&insert, "amount", 25.);
        near(&insert, "depth", 20.);
        let mut insert = stand_in("BFD ", "LOWP");
        let unread = apply(
            &state_of(&[(b"All ", positions_of(&[1., 0.]))]),
            &mut insert,
        );
        near(&insert, "cutoff", 20_000.);
        assert!(told(&unread, "Resonance") && !told(&unread, "Filter Cutoff"));
        let saved = slot(&[("d_sld1", 6.), ("d_sld3", -60.), ("d_sld4", 3.)]);
        let mut insert = stand_in("Digi", "TpSt");
        let unread = apply(&saved, &mut insert);
        near(&insert, "noise", -60.);
        near(&insert, "drive", 0.);
        assert!(told(&unread, "Drive") && !told(&unread, "Noise"));
        // Numbers without names or proof of their order stay unread.
        for (maker, product) in [("BFD ", "PSA1"), ("Wzoo", "Chor"), ("Wzoo", "FrqS")] {
            let mut insert = stand_in(maker, product);
            let saved = state_of(&[(b"elck", unnamed(&[0.1; 8])), (b"All ", vec![9; 32])]);
            assert_eq!(apply(&saved, &mut insert), ["all settings"], "{product}");
            assert!(insert.params.is_empty());
        }
    }
    #[test]
    fn an_amplifier_reads_gains_as_factors() {
        let mut saved = vec![
            ("d_sld1", 0.5),
            ("d_sld2", 1.),
            ("d_sld3", -40.),
            ("d_sld4", 0.25),
            ("l_sld5", 0.),
            ("d_sld7", 4.),
            ("d_sld8", 6.),
            ("d_sld9", 5.),
            ("d_sldA", 7.),
            ("d_sldB", 3.),
            ("d_sldC", 2.),
            ("d_sldD", 8.),
            ("l_sldE", 1.),
            ("l_sld6", 7.),
            ("d_sldF", 0.),
            ("d_sldG", 5.),
            ("l_sldJ", 1.),
            ("l_sldK", 4.),
            ("l_sldP", 1.),
            ("l_sldL", 0.),
            ("l_sldM", 0.),
            ("d_sldN", 2.),
            ("d_sldO", 1.),
        ];
        let mut insert = stand_in("Digi", "Elmk");
        let names = ["Amp Type", "Cab Type", "Mic Type"];
        assert_eq!(apply(&slot(&saved), &mut insert), names);
        for (id, want) in [
            ("input", -6.0206),
            ("output", 0.),
            ("gate", -40.),
            ("gate_release", 250.),
            ("treble", 7.),
            ("middle", 3.),
            ("bass", 2.),
            ("bright", 1.),
            ("amp_on", 1.),
            ("cab_on", 0.),
        ] {
            near(&insert, id, want);
        }
        saved[20].1 = 1.;
        assert!(told(&apply(&slot(&saved), &mut insert), "Mic Axis"));
        let saved = [
            ("d_sldC", -18.),
            ("d_sld1", 0.01),
            ("l_sld2", 2.),
            ("d_sld3", 0.05),
            ("d_sldD", 3.),
            ("l_sldE", 0.),
            ("l_sldF", 0.),
        ];
        let mut insert = stand_in("Digi", "mpct");
        assert!(apply(&slot(&saved), &mut insert).is_empty());
        near(&insert, "threshold", -18.);
        near(&insert, "attack", 10.);
        near(&insert, "ratio", 2.);
        near(&insert, "makeup", 3.);
    }
    #[test]
    fn instruments_take_the_nearest_sound_and_say_so() {
        let mut row = vec![0.5; 148];
        (row[15], row[18], row[20], row[21], row[28]) = (1., 48. / 72., 0., 1., 0.);
        for (about, sound) in [
            (&b"Wide Strings Pad. More bass"[..], 0.),
            (b"Round Bass.", 4.),
            (b"Nothing we know.", 0.),
        ] {
            let mut text = vec![0; 626];
            text.extend(about);
            text.extend([0; 40]);
            let mut insert = stand_in("Wzoo", "WSL1");
            let saved = state_of(&[(b"elck", unnamed(&row)), (b"Wzoo", text)]);
            let unread = apply(&saved, &mut insert);
            assert!(told(&unread, "Sound") && told(&unread, "Part A Level"));
            near(&insert, "a_sound", sound);
            near(&insert, "a_transpose", 12.);
            near(&insert, "a_high", 127.);
            near(&insert, "attack", 0.);
        }
        let mut insert = stand_in(PTX_MAKER, "AVPC");
        let text = b"{\"dependencies\":{\"blob\":\"Tiny_Pluck.blob\"}}".to_vec();
        let unread = apply(&state_of(&[(b"juce", text)]), &mut insert);
        assert!(told(&unread, "all settings"));
        let mut row = vec![0.; 32];
        (row[3], row[6], row[11], row[17]) = (1., 0.375, 0.5, 0.75);
        (row[2], row[25], row[26], row[28], row[29]) = (0.5, 0.5, 0.5, 0.75, 0.3);
        (row[30], row[31]) = (0.5, 0.5);
        let mut insert = stand_in("Wzoo", "DB33");
        let unread = apply(&state_of(&[(b"elck", unnamed(&row))]), &mut insert);
        assert!(told(&unread, "Drive") && !told(&unread, "Output"));
        for (id, want) in [
            ("bar_1", 8.),
            ("bar_4", 3.),
            ("bar_9", 4.),
            ("balance", 50.),
        ] {
            near(&insert, id, want);
        }
    }
    #[test]
    fn note_effects_read_every_control() {
        // Serialized state prefixes distinguish integer from floating-point fields.
        let pitch = [
            ("l_SelByPitch_ID", 1., "key_on", 1.),
            ("l_SelByPitch_Filter_ID", 1., "key_side", 1.),
            ("l_SelByPitch_RangeMin_ID", 13., "key_low", 13.),
            ("l_SelByPitch_RangeMax_ID", 87., "key_high", 87.),
            ("l_SelByVel_ID", 1., "vel_on", 1.),
            ("l_SelByVel_Filter_ID", 1., "vel_side", 1.),
            ("l_SelByVel_RangeMin_ID", 7., "vel_low", 7.),
            ("l_SelByVel_RangeMax_ID", 92., "vel_high", 92.),
            ("l_PitchTrans_Type_ID", 3., "mode", 3.),
            ("l_PitchTrans_ByOctaves_ID", -2., "octaves", -2.),
            ("l_PitchTrans_BySemitones_ID", 4., "semitones", 4.),
            ("l_PitchTrans_ByRangeMin_ID", 35., "from", 35.),
            ("l_PitchTrans_ByRangeMax_ID", 61., "to", 61.),
            ("l_PitchTrans_AllNotesToPitch_ID", 65., "all", 65.),
            ("l_PitchTrans_InKeyScaleSteps_ID", -3., "steps", -3.),
        ];
        let velocity = [
            ("l_VelSelByPitch_ID", 1., "key_on", 1.),
            ("l_VelSelByPitch_Filter_ID", 1., "key_side", 1.),
            ("l_VelSelByPitch_RangeMin_ID", 18., "key_low", 18.),
            ("l_VelSelByPitch_RangeMax_ID", 84., "key_high", 84.),
            ("l_VelSelByVel_ID", 1., "vel_on", 1.),
            ("l_VelSelByVel_Filter_ID", 1., "vel_side", 1.),
            ("l_VelSelByVel_RangeMin_ID", 9., "vel_low", 9.),
            ("l_VelSelByVel_RangeMax_ID", 97., "vel_high", 97.),
            ("l_VelCtrl_Type_ID", 4., "mode", 4.),
            ("l_VelCtrl_SetAllTo_ID", 107., "set", 107.),
            ("l_VelCtrl_Add_ID", 14., "add", 14.),
            ("l_VelCtrl_Subtract_ID", 32., "subtract", 32.),
            ("d_VelCtrl_ScaleBy_ID", 1.27, "scale", 127.),
            ("l_VelCtrl_EnableLimit_ID", 1., "limit", 1.),
            ("l_VelCtrl_LimitMin_ID", 5., "limit_low", 5.),
            ("l_VelCtrl_LimitMax_ID", 121., "limit_high", 121.),
            ("l_VelCtrl_EnableRandomize_ID", 1., "randomize", 1.),
            ("d_VelCtrl_Randomize_ID", 0.29, "amount", 29.),
        ];
        for (product, controls) in [("PtCt", &pitch[..]), ("VlCr", &velocity[..])] {
            let mut effect = stand_in(PTX_MAKER, product);
            let mut saved = controls
                .iter()
                .map(|&(id, x, _, _)| (id, x))
                .collect::<Vec<_>>();
            if product == "VlCr" {
                saved.push(("l_VelCtrl_ApplyNoteType_ID", 0.));
            }
            let unread = apply(&slot(&saved), &mut effect);
            assert!(unread.is_empty(), "{unread:?}");
            for &(_, _, key, value) in controls {
                near(&effect, key, value);
            }
            if product == "VlCr" {
                saved.last_mut().unwrap().1 = 1.;
                assert!(told(&apply(&slot(&saved), &mut effect), "Apply to"));
            }
            let mode = saved
                .iter_mut()
                .find(|(id, _)| id.ends_with("_Type_ID"))
                .unwrap();
            mode.1 = 99.;
            let label = if product == "VlCr" {
                "Change"
            } else {
                "Transpose"
            };
            assert!(told(&apply(&slot(&saved), &mut effect), label));
        }
        let mut names = vec![];
        for n in 1..=9 {
            let on = f64::from(u8::from(n < 3));
            for (what, value) in [
                ("NoteOffset", if n == 2 { -12. } else { 0. }),
                ("Enabled", on),
                ("Active", on),
                ("Velocity", 50.),
                ("Probability", 75.),
            ] {
                names.push((format!("l_Note_Control_{n}_{what}"), value));
            }
        }
        let saved = names
            .iter()
            .map(|(n, v)| (n.as_str(), *v))
            .collect::<Vec<_>>();
        let mut insert = stand_in(PTX_MAKER, "NtSt");
        assert!(apply(&slot(&saved), &mut insert).is_empty());
        for (id, want) in [
            ("note_2", 1.),
            ("note_3", 0.),
            ("note_2_offset", -12.),
            ("note_2_velocity", 50.),
            ("note_2_chance", 75.),
        ] {
            near(&insert, id, want);
        }
    }
    #[test]
    fn whatever_is_left_over_is_reported() {
        let mut saved = vec![
            ("d_sldC", -18.),
            ("d_sld1", 0.01),
            ("l_sld2", 1.),
            ("d_sld3", 0.05),
            ("d_sldD", 0.),
            ("d_Novel", 3.),
        ];
        let mut insert = stand_in("Digi", "mpct");
        assert_eq!(apply(&slot(&saved), &mut insert), ["Novel"]);
        // A selector beyond ours is no limiter.
        saved.pop();
        saved[2].1 = 9.;
        assert_eq!(apply(&slot(&saved), &mut insert), ["Ratio"]);
        // A record of an unknown kind stops the reading.
        saved[2].1 = 1.;
        let records = state(&saved);
        let records = &records[8 + 56..records.len() - 4];
        let odd = [records, b"x_New\0\0\0\0\0\0\x01"].concat();
        let unread = apply(&state_of(&[(b"elck", odd)]), &mut insert);
        assert_eq!(unread, ["unrecognized data"]);
        // The chunks behind it are no part of it.
        let two = state_of(&[(b"elck", records.to_vec()), (b"midi", vec![7; 9])]);
        assert!(apply(&two, &mut insert).is_empty());
        for cut in 1..4 {
            let mut two = state_of(&[(b"elck", records.to_vec()), (b"midi", vec![7; 9])]);
            two.state.truncate(two.state.len() - cut);
            assert_eq!(apply(&two, &mut insert), ["unrecognized data"]);
        }
        // Missing switches keep our defaults.
        let saved = [("l_Note_Control_1_NoteOffset", 3.)];
        let mut stack = stand_in(PTX_MAKER, "NtSt");
        let unread = apply(&slot(&saved), &mut stack);
        near(&stack, "note_1", 1.);
        assert!(told(&unread, "l_Note_Control_1_Enabled"));
        assert!(told(&unread, "Note_Control_1_Active"));
        let mut amp = stand_in("Digi", "Elmk");
        assert!(told(&apply(&slot(&[("d_sld1", 1.)]), &mut amp), "amp_on"));
        near(&amp, "amp_on", 1.);
        // A name decides here, so the code of another maker's model must not.
        let mut click = Insert::standing_in(brotools_engine::plugins::Identity {
            name: "Click".into(),
            manufacturer: "Digi".into(),
            product: "LA3A".into(),
            ..Default::default()
        });
        assert_eq!(click.plugin, "click");
        assert_eq!(apply(&slot(&[]), &mut click), ["all settings"]);
        let mut ladder = stand_in("BFD ", "LOWP");
        for word in [0, 0x7fff_fffdi32] {
            let below = state_of(&[(b"All ", word.to_be_bytes().to_vec())]);
            assert!(told(&apply(&below, &mut ladder), "Filter Cutoff"));
            assert!(ladder.params.is_empty());
        }
        for word in [0x7fff_fffei32, i32::MAX] {
            let top = state_of(&[(b"All ", word.to_be_bytes().to_vec())]);
            assert!(!told(&apply(&top, &mut ladder), "Filter Cutoff"));
            near(&ladder, "cutoff", 20_000.);
        }
        // A damaged end does not hide behind a whole beginning.
        let mut insert = stand_in("Digi", "mpct");
        let saved = [
            ("d_sldC", -18.),
            ("d_sld1", 0.01),
            ("l_sld2", 1.),
            ("d_sld3", 0.05),
            ("d_sldD", 0.),
        ];
        let whole = state(&saved);
        let mut body = [0; 57];
        body[3] = 200;
        for (more, told) in [(0, false), (20, true), (57, true)] {
            let torn = Slot {
                state: [&whole[..], &body[..more]].concat(),
                ..slot(&[])
            };
            let unread = apply(&torn, &mut insert);
            assert_eq!(!unread.is_empty(), told, "{more} bytes more: {unread:?}");
        }
        // Equalizer bands stay on when nothing says otherwise.
        let mut strip = stand_in(PTX_MAKER, "ChSt");
        let unread = apply(&slot(&[("d_EQ Low Gain", 3.)]), &mut strip);
        assert!(told(&unread, "EQ On/Off") && told(&unread, "EQ Low In/Out"));
        for on in ["lf_on", "comp_on", "gate_on"] {
            assert!(!strip.params.contains_key(on), "{on}");
        }
        let mut echo = Insert::new("tapeecho");
        let unread = apply(&slot(&[("d_EDly", 0.5)]), &mut echo);
        assert!(told(&unread, "4X") && !echo.params.contains_key("delay"));
        assert!(told(&unread, "EDly"));
        // Shapes and filters whose switches are missing are named, never chosen.
        let mut eq = Insert::new("eq7");
        let unread = apply(&slot(&[("l_in 2", 1.), ("d_gai2", 6.)]), &mut eq);
        for id in ["hprg", "lprg", "lfrg", "hfrg"] {
            assert!(told(&unread, id), "{id}");
        }
        assert!(!eq.params.contains_key("lf_type"));
        let mut eq = Insert::new("eq7");
        let unread = apply(&slot(&[("l_lfrg", 0.)]), &mut eq);
        assert!(!told(&unread, "lfrg"));
        near(&eq, "lf_type", 1.);
        let mut strip = stand_in(PTX_MAKER, "ChSt");
        let loose = [("d_Filter 1 Frequency", 80.), ("d_Filter 1 Q", 2.)];
        let unread = apply(&slot(&loose), &mut strip);
        assert!(told(&unread, "Filter 1 Q"));
        for id in ["Filters On/Off", "Filter 1 In/Out", "Filter 2 In/Out"] {
            assert!(told(&unread, id), "{id}");
        }
        assert!(told(&unread, "Filter 1 Frequency"));
        let half = [
            ("l_Filters On/Off", 1.),
            ("l_Filter 1 In/Out", 1.),
            ("l_Filter 1 Type", 0.),
            ("d_Filter 1 Q", 2.),
            ("l_Filter 2 In/Out", 0.),
            ("d_Filter 2 Q", 2.),
        ];
        let unread = apply(&slot(&half), &mut strip);
        assert!(!told(&unread, "Filter 1 Q") && !told(&unread, "Filter 2 Q"));
        near(&strip, "hp_on", 1.);
        assert!(told(&unread, "d_Filter 1 Frequency") && told(&unread, "Filter 1 Slope 12/24dB"));
        assert!(!strip.params.contains_key("hp_freq"));
        let mut comp = Insert::new("comp");
        let unread = apply(&slot(&[("d_HiFF", 900.)]), &mut comp);
        assert!(told(&unread, "HiFE") && told(&unread, "HiFF"));
    }
    #[test]
    fn models_without_a_state_still_get_their_character() {
        let empty = Slot {
            state: vec![],
            ..slot(&[])
        };
        for (maker, product, control) in [("BFD ", "LA3A", "speed"), ("Digi", "BkOp", "voice")] {
            let mut insert = Insert::standing_in(brotools_engine::plugins::Identity {
                manufacturer: maker.into(),
                product: product.into(),
                ..Default::default()
            });
            assert_eq!(apply(&empty, &mut insert), ["all settings"]);
            near(&insert, control, 1.);
        }
    }
}
