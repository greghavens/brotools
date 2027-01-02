use super::{
    Frame, Process, Rest, TILE,
    eq::{Seven, Trim},
    filter::{Cut, Line, Section, Shape, db, gain, narrow, pole, settle},
};

pub(super) fn peak(f: Frame) -> f64 {
    f64::from(f[0].abs().max(f[1].abs()))
}

/// Detector filters shared by the keyed processors.
pub(super) struct Key {
    rate: f64,
    /// Of the detector, and of what is listened to where that differs.
    cuts: [[Cut; 2]; 2],
    on: [bool; 2],
    pub listen: bool,
    average: f64,
    mean: f64,
    /// The same filters for other pairs of channels that count as well.
    more: Vec<[Cut; 2]>,
}
impl Key {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            cuts: Default::default(),
            on: [false; 2],
            listen: false,
            average: 0.,
            mean: 0.,
            more: vec![],
        }
    }
    // high pass Hz (20 is off), low pass Hz (20000 is off), listen
    pub fn set(&mut self, p: &[f32]) {
        self.on = [p[0] > 20., p[1] < 20_000.];
        for [high, low] in self.cuts.iter_mut().chain(&mut self.more) {
            high.design(true, p[0].into(), 2, self.rate);
            low.design(false, p[1].into(), 2, self.rate);
        }
        self.listen = p[2] > 0.5;
    }
    /// What the detector gets, and what there is to listen to. That is the
    /// same unless `own` says otherwise.
    pub fn run(&mut self, f: Frame, own: Option<Frame>) -> [Frame; 2] {
        let side = Self::filter(&mut self.cuts[0], self.on, f);
        let own = own.map(|own| Self::filter(&mut self.cuts[1], self.on, own));
        [side, own.unwrap_or(side)]
    }
    pub fn link(&mut self, others: usize) -> bool {
        // They are set like the others when it starts.
        self.more = vec![self.cuts[0]; others];
        true
    }
    /// The level of a sample, or of the loudest one beside it, which is turned up by
    /// this much first.
    pub fn level(&mut self, side: Frame, beside: Option<Rest<'_>>, i: usize, turn: f64) -> f64 {
        let Some(beside) = beside else {
            let level = peak(side);
            if self.average > 0. {
                self.mean = settle(self.mean + self.average * (level - self.mean));
                return self.mean;
            }
            self.mean = level;
            return level;
        };
        let others = self.more.iter_mut().zip(beside.at(i));
        others.fold(peak(side), |most, (cuts, x)| {
            let x = x.map(|x| narrow(f64::from(x) * turn));
            most.max(peak(Self::filter(cuts, self.on, x)))
        })
    }
    fn filter([high, low]: &mut [Cut; 2], on: [bool; 2], f: Frame) -> Frame {
        let mut out = f;
        for (ch, x) in out.iter_mut().enumerate() {
            let mut y = f64::from(*x);
            if on[0] {
                y = high.run(ch, y);
            }
            if on[1] {
                y = low.run(ch, y);
            }
            *x = narrow(y);
        }
        out
    }
    pub fn reset(&mut self) {
        self.mean = 0.;
        let all = self.cuts.iter_mut().chain(&mut self.more);
        all.flatten().for_each(Cut::reset);
    }
    /// Seconds the filters ring on while they are what plays.
    pub fn tail(&self) -> f64 {
        if !self.listen {
            return 0.;
        }
        let filters = self.cuts[0].iter().zip(self.on);
        filters.filter(|f| f.1).map(|f| f.0.ring()).sum::<f64>() / self.rate
    }
}

/// Envelopes in decibels stop once the remainder is inaudible.
pub(super) fn rest(x: f64) -> f64 {
    if x.abs() < 1e-7 { 0. } else { x }
}

/// Decibels of gain change above the threshold for a given knee width.
pub(super) fn over(level: f64, threshold: f64, slope: f64, knee: f64) -> f64 {
    let x = level - threshold;
    if x <= -knee / 2. {
        0.
    } else if x < knee / 2. {
        slope * (x + knee / 2.).powi(2) / (2. * knee)
    } else {
        slope * x
    }
}

pub struct Compressor {
    rate: f64,
    threshold: f64,
    slope: f64,
    knee: f64,
    attack: f64,
    release: f64,
    makeup: f64,
    depth: f64,
    /// What its input was turned up by ahead of it.
    pub(super) trim: f64,
    key: Key,
    peak: f64,
    held: f64,
}
impl Compressor {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            threshold: 0.,
            slope: 0.,
            knee: 0.,
            attack: 0.,
            release: 0.,
            makeup: 1.,
            depth: 100.,
            trim: 1.,
            key: Key::new(rate),
            peak: 0.,
            held: 0.,
        }
    }
}
impl Compressor {
    /// Reports each frame's reduction so several stages can be combined.
    fn each(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
        beside: Option<Rest<'_>>,
        mut log: impl FnMut(usize, f64),
    ) {
        for (i, f) in audio.iter_mut().enumerate() {
            let [side, heard] = (self.key).run(key.map_or(*f, |k| k[i]), own.map(|o| o[i]));
            let level = self.key.level(side, beside, i, self.trim);
            let want = over(db(level), self.threshold, self.slope, self.knee).max(-self.depth);
            // Release first, then attack. Between the peaks of a low note the
            // detector keeps riding the peaks instead of averaging the cycle.
            self.peak = rest(want.min(want + (self.peak - want) * self.release));
            self.held = rest(self.peak + (self.held - self.peak) * self.attack);
            log(i, self.held);
            let g = gain(self.held) * self.makeup;
            *f = if self.key.listen {
                heard
            } else {
                f.map(|x| narrow(f64::from(x) * g))
            };
        }
    }
}
impl Process for Compressor {
    // threshold, ratio, attack ms, release ms, knee, gain, depth, key filters
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.threshold = v(0);
        self.slope = 1. / v(1).max(1.) - 1.;
        self.attack = pole(v(2) / 1000., self.rate);
        self.release = pole(v(3) / 1000., self.rate);
        self.knee = v(4);
        self.makeup = gain(v(5));
        self.depth = v(6);
        self.key.set(&p[7..10]);
    }
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32 {
        self.run_apart(audio, key, None)
    }
    fn run_apart(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
    ) -> f32 {
        let mut most = 0f64;
        self.each(audio, key, own, None, |_, r| most = most.min(r));
        most as f32
    }
    fn link(&mut self, others: usize) -> bool {
        self.key.link(others)
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        let mut most = 0f64;
        self.each(audio, None, None, Some(beside), |_, r| most = most.min(r));
        most as f32
    }
    fn reset(&mut self) {
        self.peak = 0.;
        self.held = 0.;
        self.key.reset();
    }
    fn tail(&self) -> f64 {
        self.key.tail()
    }
}

pub struct Gate {
    rate: f64,
    hysteresis: f64,
    raised: bool,
    threshold: f64,
    slope: f64,
    knee: f64,
    range: f64,
    attack: f64,
    release: f64,
    hold: u32,
    key: Key,
    held: f64,
    /// Gain the current hit asked for, kept for the hold time.
    open: f64,
    wait: u32,
    ahead: usize,
    lines: [Line; 2],
    heard: [Line; 2],
}
/// Delay a gate adds so it can open before the sound arrives.
pub fn look_ahead_frames(rate: f64, on: bool) -> usize {
    if on {
        (rate * 0.002).round() as usize
    } else {
        0
    }
}
impl Gate {
    pub fn new(rate: f64, look_ahead: bool) -> Self {
        let ahead = look_ahead_frames(rate, look_ahead);
        Self {
            rate,
            hysteresis: 0.,
            raised: false,
            threshold: 0.,
            slope: 0.,
            knee: 0.,
            range: 0.,
            attack: 0.,
            release: 0.,
            hold: 0,
            key: Key::new(rate),
            held: 0.,
            open: 0.,
            wait: 0,
            ahead,
            lines: [Line::new(ahead), Line::new(ahead)],
            heard: [Line::new(ahead), Line::new(ahead)],
        }
    }
}
impl Gate {
    fn each(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
        beside: Option<Rest<'_>>,
        mut log: impl FnMut(usize, f64),
    ) {
        for (i, f) in audio.iter_mut().enumerate() {
            let [side, heard] = (self.key).run(key.map_or(*f, |k| k[i]), own.map(|o| o[i]));
            let level = db(self.key.level(side, beside, i, 1.));
            let rising = self.threshold + self.hysteresis;
            self.raised = level >= if self.raised { self.threshold } else { rising };
            let threshold = if self.raised { self.threshold } else { rising };
            // Mirror the level around the threshold to reuse the knee.
            let want =
                over(2. * threshold - level, threshold, self.slope, self.knee).max(self.range);
            if want >= self.open {
                self.open = want;
                self.wait = self.hold;
            } else if self.wait > 0 {
                self.wait -= 1;
            } else {
                self.open = want;
            }
            // A short hit still opens fully, because the hold keeps its target.
            let want = self.open;
            if want >= self.held {
                self.held = want + (self.held - want) * self.attack;
            } else {
                self.held = want + (self.held - want) * self.release;
            }
            self.held = rest(self.held);
            log(i, self.held);
            let g = gain(self.held);
            for ch in 0..2 {
                // The listened key takes the same delay, so its timing holds.
                self.lines[ch].push(f[ch].into());
                self.heard[ch].push(heard[ch].into());
                f[ch] = narrow(if self.key.listen {
                    self.heard[ch].tap(self.ahead)
                } else {
                    self.lines[ch].tap(self.ahead) * g
                });
            }
        }
    }
}
impl Process for Gate {
    // threshold, ratio, attack ms, hold ms, release ms, range, knee, look ahead, key
    fn set(&mut self, p: &[f32]) {
        let v = |i: usize| f64::from(p[i]);
        self.threshold = v(0);
        self.slope = 1. - v(1).max(1.);
        self.attack = pole(v(2) / 1000., self.rate);
        self.hold = (v(3) / 1000. * self.rate) as u32;
        self.release = pole(v(4) / 1000., self.rate);
        self.range = v(5);
        self.knee = v(6);
        self.key.set(&p[8..11]);
    }
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32 {
        self.run_apart(audio, key, None)
    }
    fn run_apart(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
    ) -> f32 {
        let mut most = 0f64;
        self.each(audio, key, own, None, |_, r| most = most.min(r));
        most as f32
    }
    fn link(&mut self, others: usize) -> bool {
        self.key.link(others)
    }
    fn run_linked(&mut self, audio: &mut [Frame], beside: Rest<'_>) -> f32 {
        let mut most = 0f64;
        self.each(audio, None, None, Some(beside), |_, r| most = most.min(r));
        most as f32
    }
    fn reset(&mut self) {
        self.held = 0.;
        self.open = 0.;
        self.raised = false;
        self.wait = 0;
        self.key.reset();
        self.lines.iter_mut().for_each(Line::reset);
        self.heard.iter_mut().for_each(Line::reset);
    }
    fn latency(&self) -> usize {
        self.ahead
    }
    fn tail(&self) -> f64 {
        self.key.tail()
    }
}

/// Reduces sibilance when the band above the frequency dominates the signal.
pub struct DeEsser {
    rate: f64,
    detect: Cut,
    low: Section,
    high: Section,
    range: f64,
    high_only: bool,
    listen: bool,
    band: f64,
    full: f64,
    held: f64,
    fall: f64,
    attack: f64,
    release: f64,
}
impl DeEsser {
    pub fn new(rate: f64) -> Self {
        Self {
            rate,
            detect: Cut::default(),
            low: Section::default(),
            high: Section::default(),
            range: 0.,
            high_only: false,
            listen: false,
            band: 0.,
            full: 0.,
            held: 0.,
            fall: pole(0.005, rate),
            attack: pole(0.0005, rate),
            release: pole(0.03, rate),
        }
    }
}
impl Process for DeEsser {
    // frequency, range, high frequencies only, listen
    fn set(&mut self, p: &[f32]) {
        self.detect.design(true, p[0].into(), 4, self.rate);
        // These two sum to a flat response once the high side is inverted.
        self.low.design(Shape::Low, p[0].into(), 0.5, 0., self.rate);
        self.high
            .design(Shape::High, p[0].into(), 0.5, 0., self.rate);
        self.range = p[1].into();
        self.high_only = p[2] > 0.5;
        self.listen = p[3] > 0.5;
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        let mut most = 0f64;
        for f in audio {
            let bright = [0, 1].map(|ch| self.detect.run(ch, f[ch].into()));
            let sibilant = bright[0].abs().max(bright[1].abs());
            self.band = sibilant.max(settle(self.band * self.fall));
            self.full = peak(*f).max(settle(self.full * self.fall));
            let share = db(self.band) - db(self.full);
            // Ordinary speech stays well below half the level above the split.
            // From there reduction deepens, reaching the range once nearly
            // everything is above it.
            let want = if self.full > 1e-5 {
                self.range * ((share + 6.) / 5.).clamp(0., 1.)
            } else {
                0.
            };
            let c = if want < self.held {
                self.attack
            } else {
                self.release
            };
            self.held = rest(want + (self.held - want) * c);
            most = most.min(self.held);
            let g = gain(self.held);
            for ch in 0..2 {
                let x = f64::from(f[ch]);
                let (low, high) = (self.low.run(ch, x), self.high.run(ch, x));
                f[ch] = narrow(if self.listen {
                    bright[ch]
                } else if self.high_only {
                    low - high * g
                } else {
                    x * g
                });
            }
        }
        most as f32
    }
    fn reset(&mut self) {
        self.detect.reset();
        self.low.reset();
        self.high.reset();
        (self.band, self.full, self.held) = (0., 0., 0.);
    }
    fn tail(&self) -> f64 {
        let frames = if self.listen {
            self.detect.ring()
        } else if self.high_only {
            self.low.ring().max(self.high.ring())
        } else {
            0.
        };
        frames / self.rate
    }
}

/// The first pair prepares these independent pre-dynamics filters for
/// the whole bus. No detector depends on a previously processed pair.
struct Probe {
    eq: Seven,
    focus: Section,
    key: Key,
}
fn focus_key(section: &mut Section, frames: &mut [Frame], band: bool) {
    for f in frames {
        for (ch, x) in f.iter_mut().enumerate() {
            let sample = f64::from(*x);
            let y = section.run(ch, sample);
            *x = narrow(if band { sample - y } else { y });
        }
    }
}
/// Trim, expander, compressor, filters and EQ in one insert.
pub struct Strip {
    seat: Option<usize>,
    lfe: Option<Box<Strip>>,
    probes: Vec<Probe>,
    source: u8,
    side: Key,
    focus: [Section; 2],
    filter: bool,
    band: bool,
    input: Trim,
    eq: Seven,
    gate: Gate,
    comp: Compressor,
    output: Trim,
    eq_first: bool,
    pre: bool,
    on: [bool; 3],
}
impl Strip {
    pub fn new(rate: f64) -> Self {
        Self {
            seat: None,
            lfe: None,
            probes: Vec::new(),
            source: 0,
            side: Key::new(rate),
            focus: Default::default(),
            filter: false,
            band: false,
            input: Trim::new(),
            eq: Seven::new(rate),
            gate: Gate::new(rate, false),
            comp: Compressor::new(rate),
            output: Trim::new(),
            eq_first: false,
            pre: false,
            on: [false; 3],
        }
    }
}
impl Process for Strip {
    // trim, invert, output, EQ first, EQ/gate/comp on, gate(7), comp(7), key(3), EQ(32)
    fn set(&mut self, p: &[f32]) {
        self.input.set(&[p[0], 2., p[1], 0.]);
        // Keep the existing output parameter as the fader level.
        self.output
            .set(&[if p[56] > 0.5 { p[2] } else { 0. }, 1., 0., 0.]);
        self.pre = p[57] > 0.5;
        self.gate.hysteresis = if p[8] >= 100. { p[58].into() } else { 0. };
        self.eq_first = p[3] > 0.5;
        self.on = [p[4] > 0.5, p[5] > 0.5, p[6] > 0.5];
        let (gate, comp, key) = (&p[7..14], &p[14..21], &p[21..24]);
        if let Some(lfe) = &mut self.lfe {
            lfe.set(p);
        }
        // The existing three source values and normalized lanes stay put.
        let linked = self.source == 3;
        self.source = if p[64] > 0.5 {
            if self.seat.is_some() && p[23] <= 0.5 {
                3
            } else {
                1
            }
        } else {
            p[59].round() as u8
        };
        // Previously independent envelopes must start together when linking.
        if linked != (self.source == 3) {
            self.gate.reset();
            self.comp.reset();
            for probe in &mut self.probes {
                probe.eq.reset();
                probe.focus.reset();
                probe.key.reset();
            }
        }
        let average = p[60] > 0.5;
        let response = if average {
            1. - pole(0.01, self.side.rate)
        } else {
            0.
        };
        self.gate.key.average = response;
        self.comp.key.average = response;
        self.filter = p[61] > 0.5;
        self.band = p[62].round() == 3.;
        let shape = match p[62].round() as u8 {
            0 => Shape::Low,
            1 => Shape::High,
            _ => Shape::Notch,
        };
        self.side.set(key);
        for filter in self
            .focus
            .iter_mut()
            .chain(self.probes.iter_mut().map(|p| &mut p.focus))
        {
            filter.design(
                shape,
                p[63].into(),
                std::f64::consts::FRAC_1_SQRT_2,
                0.,
                self.side.rate,
            );
            if !self.filter {
                filter.reset();
            }
        }
        let mut g = [0.; 11];
        g[..7].copy_from_slice(gate);
        g[8..].copy_from_slice(key);
        self.gate.set(&g);
        let mut c = [0.; 10];
        c[..7].copy_from_slice(comp);
        c[7..].copy_from_slice(key);
        self.comp.set(&c);
        let mut e = [0.; 35];
        e[3..].copy_from_slice(&p[24..56]);
        self.eq.set(&e);
        for probe in &mut self.probes {
            probe.eq.set(&e);
            probe.key.set(key);
        }
        if self.source == 3 {
            // Each pair was filtered before taking the maximum. Filtering
            // that rectified envelope again would change the detector.
            self.gate.key.on = [false; 2];
            self.comp.key.on = [false; 2];
        }
    }
    fn seat(&mut self, pair: usize) {
        self.seat = Some(pair);
    }
    fn link_with_key(&self) -> bool {
        true
    }
    fn link(&mut self, others: usize) -> bool {
        let rate = self.side.rate;
        if self.seat == Some(1) {
            self.lfe = Some(Box::new(Self::new(rate)));
        }
        if self.seat == Some(0) {
            self.probes = (0..=others)
                .map(|_| Probe {
                    eq: Seven::new(rate),
                    focus: Section::default(),
                    key: Key::new(rate),
                })
                .collect();
        }
        true
    }
    fn run_bus(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
        beside: Rest<'_>,
        tile: &mut [Frame],
    ) -> f32 {
        if self.source == 3 && beside.own == 0 {
            tile.fill([0.; 2]);
            let mut buffer = [[0.; 2]; TILE];
            let part = &mut buffer[..audio.len()];
            for (n, (probe, input)) in self.probes.iter_mut().zip(beside.all).enumerate() {
                part.copy_from_slice(&input[beside.from..beside.from + audio.len()]);
                self.input.run(part, None);
                if self.pre {
                    self.output.run(part, None);
                }
                if self.eq_first && self.on[0] {
                    probe.eq.run(part, None);
                }
                if self.filter {
                    focus_key(&mut probe.focus, part, self.band);
                }
                for (level, sample) in tile.iter_mut().zip(part.iter()) {
                    let [left, right] = probe.key.run(*sample, None)[0];
                    level[0] = level[0].max(left.abs());
                    if n != 1 {
                        level[0] = level[0].max(right.abs());
                    }
                }
            }
        }
        let mut bass = [[0.; 2]; TILE];
        let bass = &mut bass[..audio.len()];
        let split = self.lfe.is_some();
        let mut reduction = 0f32;
        if let Some(lfe) = &mut self.lfe {
            for (main, sub) in audio.iter_mut().zip(bass.iter_mut()) {
                sub[1] = std::mem::take(&mut main[1]);
            }
            reduction = lfe.run_apart(bass, key, own);
        }
        let gain = if self.source == 3 {
            self.run_apart(audio, Some(tile), None)
        } else {
            self.run_apart(audio, key, own)
        };
        if split {
            for (main, sub) in audio.iter_mut().zip(bass) {
                main[1] = sub[1];
            }
        }
        reduction.min(gain)
    }
    fn run(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) -> f32 {
        self.run_apart(audio, key, None)
    }
    fn run_apart(
        &mut self,
        audio: &mut [Frame],
        key: Option<&[Frame]>,
        own: Option<&[Frame]>,
    ) -> f32 {
        self.input.run(audio, None);
        if self.pre {
            self.output.run(audio, None);
        }
        if self.eq_first && self.on[0] {
            self.eq.run(audio, None);
        }
        // Auto keeps earlier sessions' per-stage internal detector behavior.
        // Explicit Internal taps the signal before either dynamics stage.
        let silence = [[0.; 2]; TILE];
        let mut signal = [[0.; 2]; TILE];
        let mut monitor = [[0.; 2]; TILE];
        let (mut key, mut own) = match self.source {
            1 => (None, None),
            2 => (Some(key.unwrap_or(&silence)), own),
            _ => (key, own),
        };
        if (self.filter && self.source != 3) || self.source == 1 {
            let source = key.unwrap_or(audio);
            signal[..audio.len()].copy_from_slice(&source[..audio.len()]);
            let process = |filter: &mut Section, frames: &mut [Frame]| {
                if self.filter {
                    focus_key(filter, frames, self.band);
                }
            };
            process(&mut self.focus[0], &mut signal[..audio.len()]);
            key = Some(&signal);
            if let Some(local) = own {
                monitor[..audio.len()].copy_from_slice(&local[..audio.len()]);
                process(&mut self.focus[1], &mut monitor[..audio.len()]);
                own = Some(&monitor);
            }
        }
        if self.side.listen && (self.filter || self.source != 0) {
            for (i, f) in audio.iter_mut().enumerate() {
                *f = self.side.run(key.map_or(*f, |k| k[i]), own.map(|o| o[i]))[1];
            }
            return 0.;
        }
        // The stages can act at different moments, so add them frame by frame.
        let mut both = [0f64; TILE];
        if self.on[1] {
            self.gate.each(audio, key, own, None, |i, r| both[i] += r);
        }
        if self.on[2] {
            self.comp.each(audio, key, own, None, |i, r| both[i] += r);
        }
        let most = both.iter().copied().fold(0., f64::min) as f32;
        if !self.eq_first && self.on[0] {
            self.eq.run(audio, None);
        }
        if !self.pre {
            self.output.run(audio, None);
        }
        most
    }
    fn reset(&mut self) {
        if let Some(lfe) = &mut self.lfe {
            lfe.reset();
        }
        for probe in &mut self.probes {
            probe.eq.reset();
            probe.focus.reset();
            probe.key.reset();
        }
        self.side.reset();
        self.focus.iter_mut().for_each(Section::reset);
        self.eq.reset();
        self.gate.reset();
        self.comp.reset();
    }
    fn tail(&self) -> f64 {
        if self.side.listen && (self.filter || self.source != 0) {
            let focus = if self.filter {
                self.focus[0].ring() / self.side.rate
            } else {
                0.
            };
            return self.side.tail()
                + focus
                + if self.eq_first && self.on[0] {
                    self.eq.tail()
                } else {
                    0.
                };
        }
        let stages: [&dyn Process; 3] = [&self.eq, &self.gate, &self.comp];
        let active = stages.into_iter().zip(self.on);
        active.filter(|s| s.1).map(|s| s.0.tail()).sum()
    }
}

#[test]
fn strip_bus_detectors_keep_lfe_independent_and_follow_external_keys() {
    use super::{Insert, Rack};
    let process =
        |pairs: usize, hot: usize, source: f32, linked: bool, block: usize, average: f32| {
            let mut strip = Insert::new("strip");
            strip.key = Some("Key".into());
            strip.params = [
                ("comp_on", 1.),
                ("comp_threshold", -30.),
                ("comp_ratio", 100.),
                ("comp_attack", 0.01),
                ("key_source", source),
                ("key_detection", average),
                ("all_linked", f32::from(u8::from(linked))),
            ]
            .map(|(k, v)| (k.into(), v))
            .into();
            let group = (0..pairs).collect::<Vec<_>>();
            let mut racks = group
                .iter()
                .map(|&seat| {
                    let mut rack = Rack::build(std::slice::from_ref(&strip), 48000, &mut 0, 0).0;
                    rack.link(pairs - 1, seat);
                    rack.reset(0);
                    rack
                })
                .collect::<Vec<_>>();
            let mut scratch = vec![[[0.; 2]; TILE]; pairs];
            let mut input = vec![[[0.001; 2]; TILE]; pairs];
            for f in &mut input[hot / 2] {
                f[hot % 2] = 0.9;
            }
            let ext = [[[0.6; 2]; TILE]];
            let mut out = input.clone();
            let mut from = 0;
            while from < TILE {
                let take = block.min(TILE - from);
                out.clone_from(&input);
                Rack::run_group(
                    &mut racks,
                    &group,
                    (&mut out, take),
                    &mut scratch,
                    (&ext, &[]),
                    (from as u64, None),
                );
                from += take;
            }
            let end = (TILE - 1) % block;
            (0..2 * pairs)
                .map(|i| out[i / 2][end][i % 2] / input[i / 2][end][i % 2])
                .collect::<Vec<_>>()
        };
    for pairs in [3, 4, 6] {
        let hot = pairs * 2 - 1;
        let same = process(pairs, hot, 1., true, TILE, 0.);
        assert_eq!(same, process(pairs, hot, 1., true, 7, 0.));
        // All-Linked overrides Key. LFE alone must never pull down the main channels.
        let only_bass = process(pairs, 3, 2., true, TILE, 0.);
        let center = process(pairs, 2, 1., false, TILE, 0.);
        let local = process(pairs, hot, 1., false, TILE, 0.);
        let external = process(pairs, hot, 2., false, TILE, 0.);
        let average = process(pairs, hot, 2., true, TILE, 1.);
        assert_eq!(average, process(pairs, hot, 2., true, 7, 1.));
        assert!(average[0] > same[0] * 2. && average[0] < 0.5);
        assert_eq!(average[3], 1.);
        assert!((average[0] - average[hot]).abs() < 1e-5);
        for i in 0..2 * pairs {
            assert_eq!(same[i] < 0.1, i != 3);
            if i != 3 {
                assert!((same[i] - same[hot]).abs() < 1e-5);
            }
            assert_eq!(only_bass[i] < 0.1, i == 3);
            assert_eq!(center[i] < 0.1, i == 2);
            assert_eq!(local[i] < 0.1, i / 2 == hot / 2);
            assert!(external[i] < 0.1);
        }
    }
    // One stereo pair is already linked internally. It must ignore an attached
    // loud external key, including when auditioning the detector.
    for listen in [0., 1.] {
        let mut strip = Insert::new("strip");
        strip.key = Some("Key".into());
        strip.params = [
            ("all_linked", 1.),
            ("key_source", 2.),
            ("key_listen", listen),
            ("comp_on", 1.),
            ("comp_threshold", -30.),
            ("comp_attack", 0.01),
        ]
        .map(|(k, v)| (k.into(), v))
        .into();
        let mut rack = Rack::build(&[strip], 48000, &mut 0, 0).0;
        rack.reset(0);
        let mut audio = [[0.001, 0.002]; TILE];
        rack.run(&mut audio, &[[[0.9; 2]; TILE]], &[], (0, None));
        assert_eq!(audio, [[0.001, 0.002]; TILE]);
    }
}
#[test]
fn strip_bus_detectors_filter_channels_before_taking_the_peak() {
    use super::{Insert, Rack};
    let mut strip = Insert::new("strip");
    strip.params = [
        ("all_linked", 1.),
        ("gate_on", 1.),
        ("gate_ratio", 100.),
        ("gate_threshold", -24.),
        ("gate_hold", 5.),
        ("gate_release", 5.),
        ("key_detection", 1.),
        ("focus_on", 1.),
        ("focus_type", 1.),
        ("focus_frequency", 2000.),
        ("key_hp", 120.),
    ]
    .map(|(k, v)| (k.into(), v))
    .into();
    let group = [0, 1, 2, 3, 4, 5];
    let mut racks = group.map(|seat| {
        let mut rack = Rack::build(std::slice::from_ref(&strip), 48000, &mut 0, 0).0;
        rack.link(5, seat);
        rack.reset(0);
        rack
    });
    let mut scratch = [[[0.; 2]; TILE]; 6];
    let mut audio = scratch;
    // The same absolute level throughout. Only the alternating signal passes
    // the two high-pass filters. It reaches the rear height input alone.
    for n in 0..80 {
        audio.fill([[0.01; 2]; TILE]);
        for (i, sample) in audio[5].iter_mut().enumerate() {
            sample[1] = if n < 40 && i % 2 == 0 { -0.9 } else { 0.9 };
        }
        Rack::run_group(
            &mut racks,
            &group,
            (&mut audio, TILE),
            &mut scratch,
            (&[], &[]),
            ((n * TILE) as u64, None),
        );
        if n == 39 {
            assert!(audio[0][TILE - 1][0] > 0.009);
            assert!(audio[1][TILE - 1][1] < 0.001);
        }
    }
    assert!(audio[0][TILE - 1][0] < 0.001);
}
