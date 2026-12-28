//! Saved plug-in controls, translated into the controls of our own processors.
use super::mixer::Slot;
use brotools_engine::plugins::{Insert, spec};
use std::collections::BTreeMap;

type Values = BTreeMap<String, f64>;

/// Every chunk of a saved state by its code.
fn chunks(state: &[u8]) -> BTreeMap<&[u8], &[u8]> {
    let mut out = BTreeMap::new();
    // Chunks follow a version and a size.
    let mut rest = state.get(8..).unwrap_or_default();
    while let Some((head, tail)) = rest.split_at_checked(56) {
        let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        // The size leaves itself out.
        let Some(body) = size.checked_sub(52).and_then(|n| tail.get(..n)) else {
            break;
        };
        out.insert(&head[20..24], body);
        rest = &tail[body.len()..];
    }
    out
}
/// Named controls: an identifier padded to four bytes, then a big-endian double
/// for `d_` or integer for `l_`.
fn named(state: &[u8]) -> Values {
    let mut out = Values::new();
    if let Some(body) = chunks(state).get(&b"elck"[..]) {
        controls(body, &mut out);
    }
    out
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

fn controls(mut body: &[u8], out: &mut Values) {
    body = body.strip_prefix(&[1; 4]).unwrap_or(body);
    while let Some(end) = body.iter().position(|&b| b == 0) {
        let id = String::from_utf8_lossy(&body[..end]).into_owned();
        let Some(value) = body.get((end / 4 + 1) * 4..) else {
            return;
        };
        if id.starts_with("d_")
            && let Some((v, rest)) = value.split_first_chunk::<8>()
        {
            out.insert(id, f64::from_be_bytes(*v));
            body = rest;
        } else if id.starts_with("l_")
            && let Some((v, rest)) = value.split_first_chunk::<4>()
        {
            out.insert(id, i32::from_be_bytes(*v).into());
            body = rest;
        } else {
            return;
        }
    }
}

/// Collects translated controls and names the ones without a counterpart.
struct Reader<'a> {
    from: Values,
    to: &'a mut Insert,
    unread: Vec<String>,
}
impl Reader<'_> {
    fn get(&self, id: &str) -> Option<f64> {
        self.from.get(id).copied().filter(|v| v.is_finite())
    }
    fn on(&self, id: &str) -> bool {
        self.get(id).is_some_and(|v| v != 0.)
    }
    fn put(&mut self, control: &str, value: f64) {
        let known = spec(&self.to.plugin)
            .and_then(|s| s.params.iter().find(|p| p.id == control))
            .expect("translated controls exist");
        self.to.set(known, value as f32);
        // Ratios run up to a limiter, which ours reaches at its own maximum.
        let kept = f64::from(self.to.value(known));
        if (kept - value).abs() > 0.01 * value.abs().max(1.) && !control.ends_with("ratio") {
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
    let from = named(&slot.state);
    let mut r = Reader {
        from,
        to,
        unread: vec![],
    };
    let bare = r.from.is_empty();
    // One of our processors can cover several models, whatever else is known.
    match r.to.compatibility.as_ref().map(|c| c.product.as_str()) {
        Some("BkOp") => r.put("voice", 1.),
        Some("LA3A") => r.put("speed", 1.),
        _ => {}
    }
    match plugin.as_str() {
        "moddelay" => delay(&mut r, slot),
        "verb" if bare => reverb(&mut r, slot),
        "lofi" => crush(&mut r, slot),
        "fet" => fet(&mut r, slot),
        "opto" => opto(&mut r, slot),
        "program" => program(&mut r, slot),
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
        "comp" | "gate" => dynamics(&mut r, plugin == "gate"),
        _ => r.unread.push("all settings".into()),
    }
    r.unread
}

fn seven_band(r: &mut Reader) {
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
        let other = r.get(id) == Some(0.);
        r.put(control, if other { 1. } else { 0. });
    }
}

fn one_band(r: &mut Reader) {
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
    if r.on("l_HiFE") {
        key_filter(r, "d_HiFF", "key_lp");
        r.expect("l_HiRG", "High Filter Type", 1.);
    }
    if r.on("l_LoFE") {
        key_filter(r, "d_LoFF", "key_hp");
        r.expect("l_LoRG", "Low Filter Type", 1.);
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
    if r.on("l_Fader Volume On/Off") {
        r.copy(&[("d_Fader Volume", "output", 1.)]);
    }
    let dynamics = r.on("l_Dynamics On/Off");
    let compress = dynamics && r.on("l_Cmp In/Out");
    r.put("comp_on", f64::from(u8::from(compress)));
    // A ratio of one leaves the audio alone, so its other controls do not matter.
    let expand = dynamics && r.on("l_Exp In/Out") && r.get("d_Exp Ratio").is_some_and(|n| n > 1.);
    r.put("gate_on", f64::from(u8::from(expand)));
    if expand {
        r.copy(&[
            ("d_Exp Ratio", "gate_ratio", 1.),
            ("d_Exp Knee", "gate_knee", 1.),
            ("d_Exp Attack Time", "gate_attack", 1000.),
            ("d_Exp Release Time", "gate_release", 1000.),
            ("d_Exp Hold Time", "gate_hold", 1000.),
            ("d_Exp Threshold", "gate_threshold", 1.),
            ("d_Exp Depth", "gate_range", 1.),
        ]);
        r.expect("d_Exp Hysteresis", "Exp Hysteresis", 0.);
    }
    let equalize = r.on("l_EQ On/Off");
    for (id, control) in [
        ("l_EQ Low In/Out", "lf_on"),
        ("l_EQ Low-Mid In/Out", "lmf_on"),
        ("l_EQ High-Mid In/Out", "hmf_on"),
        ("l_EQ High In/Out", "hf_on"),
    ] {
        let on = equalize && r.on(id);
        r.put(control, f64::from(u8::from(on)));
    }
    r.put("mf_on", 0.);
    if r.on("l_Filters On/Off") {
        let mut used = [false; 2];
        for n in ["1", "2"] {
            if !r.on(&format!("l_Filter {n} In/Out")) {
                continue;
            }
            // High pass and low pass. Band pass and notch have no counterpart.
            let side = match r.get(&format!("l_Filter {n} Type")) {
                Some(0.) => 0,
                Some(1.) => 1,
                _ => 2,
            };
            if side == 2 || std::mem::replace(&mut used[side], true) {
                r.unread.push(format!("Filter {n}"));
                continue;
            }
            let name = ["hp", "lp"][side];
            let steep = r.on(&format!("l_Filter {n} Slope 12/24dB"));
            r.put(&format!("{name}_on"), 1.);
            r.put(&format!("{name}_slope"), if steep { 3. } else { 1. });
            let freq = r.get(&format!("d_Filter {n} Frequency")).unwrap_or(1_000.);
            r.put(&format!("{name}_freq"), freq);
        }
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
    if r.on("l_Sc Filter In/Out") {
        match r.get("l_Sc Filter Type") {
            Some(0.) => key_filter(r, "d_Sc Filter Frequency", "key_hp"),
            Some(1.) => key_filter(r, "d_Sc Filter Frequency", "key_lp"),
            _ => r.unread.push("Sc Filter".into()),
        }
    }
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
    let longer = if r.on("l_4X  ") { 4. } else { 1. };
    r.copy(&[("d_EDly", "delay", 1000. * longer)]);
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
        let mut out = vec![1, 0, 0, 0, 0, 0, 0, 0];
        out.extend((body.len() as u32 + 52).to_be_bytes());
        out.extend([255; 4]);
        out.extend(b"TESTTESTTESTelck");
        out.extend([0; 32]);
        out.extend(body);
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
    #[test]
    fn stored_positions_become_settings() {
        let state = |code: &[u8; 4], skip: usize, at: &[f64]| {
            let mut body = vec![0; skip];
            for v in at {
                let word = ((v * 2. - 1.) * 2f64.powi(31)).clamp(-(2f64.powi(31)), 2147483647.);
                body.extend((word as i32).to_be_bytes());
            }
            let mut out = vec![0; 8];
            out.extend((body.len() as u32 + 52).to_be_bytes());
            out.extend([0; 16]);
            out.extend(code);
            out.extend([0; 32]);
            out.extend(body);
            Slot {
                state: out,
                ..slot(&[])
            }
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
        assert!(apply(&slot(&saved), &mut echo).is_empty());
        near(&echo, "mix", 100.);
        near(&echo, "output", 0.5);
        near(&echo, "delay", 375.);
        near(&echo, "wow", 0.35);
        saved[5].1 = 1.;
        saved[7].1 = 6.;
        assert_eq!(apply(&slot(&saved), &mut echo), ["Sync"]);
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
