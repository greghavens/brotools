//! What a processor does to level and frequency, worked out from its controls
//! for the displays in its window. Tests hold these against the engine.
use brotools_engine::plugins::{Insert, Param, Spec};

/// One part of an equalizer and the controls that move it.
pub(super) struct Band {
    shape: Shape,
    hz: f64,
    q: f64,
    db: f64,
    pub on: bool,
    pub freq: &'static Param,
    pub gain: Option<&'static Param>,
}
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// A cut that keeps what lies above, with its order.
    Above(u8),
    Below(u8),
    Notch,
    Peak,
    LowShelf,
    HighShelf,
}

pub(super) fn find(s: &Spec, id: &str) -> Option<&'static Param> {
    s.params.iter().find(|p| p.id == id)
}
/// The bands of the equalizers whose response is known here.
pub(super) fn bands(s: &Spec, insert: &Insert) -> Option<Vec<Band>> {
    let get = |id: &str| find(s, id).map(|p| f64::from(insert.value(p)));
    let gain = |id: &str| find(s, id);
    if s.id == "eq1" {
        let order = get("slope")? as u8 + 1;
        let shape = match get("type")? as u8 {
            0 => Shape::Above(order),
            1 => Shape::Notch,
            2 => Shape::HighShelf,
            3 => Shape::LowShelf,
            4 => Shape::Peak,
            _ => Shape::Below(order),
        };
        let lifts = matches!(shape, Shape::Peak | Shape::LowShelf | Shape::HighShelf);
        return Some(vec![Band {
            shape,
            hz: get("freq")?,
            q: get("q")?,
            db: get("gain")?,
            on: true,
            freq: find(s, "freq")?,
            gain: gain("gain").filter(|_| lifts),
        }]);
    }
    if !["eq7", "strip"].contains(&s.id) {
        return None;
    }
    let all = get("eq_on").is_none_or(|on| on > 0.5);
    let outer = |name: &str, above: bool| {
        let of = |part: &str| get(&format!("{name}_{part}"));
        let order = of("slope")? as u8 + 1;
        Some(Band {
            shape: match (of("type")? > 0.5, above) {
                (true, _) => Shape::Notch,
                (_, true) => Shape::Above(order),
                _ => Shape::Below(order),
            },
            hz: of("freq")?,
            q: of("q")?,
            db: 0.,
            on: all && of("on")? > 0.5,
            freq: find(s, &format!("{name}_freq"))?,
            gain: None,
        })
    };
    let inner = |name: &str, shelf: Shape| {
        let of = |part: &str| get(&format!("{name}_{part}"));
        Some(Band {
            shape: match of("type") {
                Some(peak) if peak < 0.5 => shelf,
                _ => Shape::Peak,
            },
            hz: of("freq")?,
            q: of("q")?,
            db: of("gain")?,
            on: all && of("on")? > 0.5,
            freq: find(s, &format!("{name}_freq"))?,
            gain: Some(find(s, &format!("{name}_gain"))?),
        })
    };
    Some(vec![
        outer("hp", true)?,
        outer("lp", false)?,
        inner("lf", Shape::LowShelf)?,
        inner("lmf", Shape::Peak)?,
        inner("mf", Shape::Peak)?,
        inner("hmf", Shape::Peak)?,
        inner("hf", Shape::HighShelf)?,
    ])
}
/// The filters go no higher than this.
pub(super) fn highest(rate: f64) -> f64 {
    rate * 0.49
}
impl Band {
    /// Where it works at this rate, which can be lower than its figure.
    pub fn place(&self, rate: f64) -> (f64, f64) {
        (self.hz.min(highest(rate)), self.db)
    }
    /// Decibels at a frequency, with the warp of the filters at this rate.
    pub fn response(&self, hz: f64, rate: f64) -> f64 {
        let warp = |hz: f64| (std::f64::consts::PI * hz.clamp(1., highest(rate)) / rate).tan();
        let section = |shape: Shape, q: f64| {
            let (mut g, mut k) = (warp(self.hz), 1. / q.max(0.01));
            let a = 10f64.powf(self.db / 40.);
            // Parts of the input, the band pass and the low pass.
            let mix = match shape {
                Shape::Below(_) => [0., 0., 1.],
                Shape::Above(_) => [1., -k, -1.],
                Shape::Notch => [1., -k, 0.],
                Shape::Peak => {
                    k /= a;
                    [1., k * (a * a - 1.), 0.]
                }
                Shape::LowShelf => {
                    g /= a.sqrt();
                    [1., k * (a - 1.), a * a - 1.]
                }
                Shape::HighShelf => {
                    g *= a.sqrt();
                    [a * a, k * (1. - a) * a, 1. - a * a]
                }
            };
            let w = warp(hz) / g;
            let (re, im) = (1. - w * w, k * w);
            let below = re * re + im * im;
            let up = (mix[0] * re + mix[2], mix[0] * im + mix[1] * w);
            10. * ((up.0 * up.0 + up.1 * up.1) / below).max(1e-30).log10()
        };
        let first = |above: bool| {
            let w = warp(hz) / warp(self.hz);
            let up = if above { w * w } else { 1. };
            10. * (up / (1. + w * w)).max(1e-30).log10()
        };
        match self.shape {
            Shape::Above(order) | Shape::Below(order) => {
                let above = matches!(self.shape, Shape::Above(_));
                match order {
                    0 | 1 => first(above),
                    2 => section(self.shape, std::f64::consts::FRAC_1_SQRT_2),
                    3 => section(self.shape, 1.) + first(above),
                    _ => section(self.shape, 0.541_196_1) + section(self.shape, 1.306_563),
                }
            }
            shape => section(shape, self.q),
        }
    }
}
/// The level that leaves a dynamics processor for each steady level that
/// enters, in decibels.
pub(super) struct Law {
    stages: Vec<Stage>,
    /// Trims before and after, and how much of the sound goes past.
    input: f64,
    output: f64,
    dry: f64,
}
struct Stage {
    threshold: f64,
    slope: f64,
    knee: f64,
    most: f64,
    makeup: f64,
    /// Turns down what lies below the threshold.
    below: bool,
}
impl Law {
    pub fn new(s: &Spec, insert: &Insert) -> Option<Self> {
        let get = |id: &str| find(s, id).map(|p| f64::from(insert.value(p)));
        let gate = |lead: &str| {
            let of = |part: &str| get(&format!("{lead}{part}"));
            Some(Stage {
                threshold: of("threshold")?,
                slope: 1. - of("ratio")?.max(1.),
                knee: of("knee")?,
                most: of("range")?,
                makeup: 0.,
                below: true,
            })
        };
        let comp = |lead: &str| {
            let of = |part: &str| get(&format!("{lead}{part}"));
            Some(Stage {
                threshold: of("threshold")?,
                slope: 1. / of("ratio")?.max(1.) - 1.,
                knee: of("knee")?,
                most: -of("depth")?,
                makeup: of("gain")?,
                below: false,
            })
        };
        let on = |id: &str| get(id).is_some_and(|v| v > 0.5);
        let stages = match s.id {
            "comp" | "procomp" => vec![comp("")?],
            "gate" => vec![gate("")?],
            "strip" => {
                let gate = on("gate_on").then(|| gate("gate_")).flatten();
                let comp = on("comp_on").then(|| comp("comp_")).flatten();
                gate.into_iter().chain(comp).collect()
            }
            _ => return None,
        };
        let mut input = get("input").or(get("trim")).unwrap_or(0.);
        let mut output = get("output").unwrap_or(0.);
        if s.id == "strip" {
            if !on("fader_on") {
                output = 0.;
            }
            if on("fader_position") {
                input += output;
                output = 0.;
            }
        }
        Some(Self {
            stages,
            input,
            output,
            dry: get("dry").unwrap_or(0.) / 100.,
        })
    }
    pub fn out(&self, level: f64) -> f64 {
        let level = level + self.input;
        let wet = self.stages.iter().fold(level, |level, s| {
            let x = match s.below {
                true => s.threshold - level,
                false => level - s.threshold,
            };
            let turn = if x <= -s.knee / 2. {
                0.
            } else if x < s.knee / 2. {
                s.slope * (x + s.knee / 2.).powi(2) / (2. * s.knee)
            } else {
                s.slope * x
            };
            level + turn.max(s.most) + s.makeup
        });
        let size = |db: f64| 10f64.powf(db / 20.);
        let mix = size(wet) * (1. - self.dry) + size(level) * self.dry;
        20. * mix.max(1e-12).log10() + self.output
    }
    /// The thresholds, to mark them.
    pub fn thresholds(&self) -> impl Iterator<Item = f64> {
        self.stages.iter().map(|s| s.threshold - self.input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::{MediaPool, Session, plugins::spec};

    /// Send this through the engine with one insert on the track.
    fn through(insert: &Insert, sound: &[f32]) -> brotools_engine::Result<Vec<f32>> {
        let dir = tempfile::tempdir()?;
        let form = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let wav = dir.path().join("in.wav");
        let mut file = hound::WavWriter::create(&wav, form)?;
        sound.iter().try_for_each(|x| file.write_sample(*x))?;
        file.finalize()?;
        let path = dir.path().join("s.brotools");
        let mut doc = Session::stems(&path, &[wav])?;
        doc.tracks[0].inserts.push(insert.clone());
        let mut player = doc.compile(&path, &mut MediaPool::default())?;
        player.play();
        let mut out = vec![[0.; 2]; sound.len()];
        out.chunks_mut(512).for_each(|part| player.render(part));
        Ok(out.into_iter().map(|f| f[0]).collect())
    }
    fn with(id: &str, settings: &[(&str, f32)]) -> (&'static Spec, Insert) {
        let s = spec(id).unwrap();
        let mut insert = Insert::new(id);
        for (id, value) in settings {
            insert.set(find(s, id).unwrap(), *value);
        }
        (s, insert)
    }
    fn level(sound: &[f32], hz: f64) -> f64 {
        let (mut re, mut im) = (0., 0.);
        for (n, x) in sound.iter().enumerate() {
            let turn = std::f64::consts::TAU * hz * n as f64 / 48_000.;
            re += f64::from(*x) * turn.cos();
            im += f64::from(*x) * turn.sin();
        }
        10. * (re * re + im * im).log10()
    }
    #[test]
    fn the_graph_of_an_equalizer_is_what_it_does() -> brotools_engine::Result<()> {
        let all = [
            ("hp_on", 1.),
            ("hp_freq", 80.),
            ("hp_slope", 2.),
            ("lp_on", 1.),
            ("lp_freq", 9_000.),
            ("lp_slope", 3.),
            ("lf_gain", 6.),
            ("lmf_gain", -9.),
            ("lmf_q", 3.),
            ("mf_gain", 5.),
            ("hmf_on", 0.),
            ("hmf_gain", 12.),
            ("hf_gain", -7.),
        ];
        let mut cases = vec![with("eq7", &all), with("strip", &all)];
        cases.push(with(
            "eq7",
            &[("hp_on", 1.), ("hp_type", 1.), ("hp_freq", 700.)],
        ));
        cases.extend((0..6).map(|kind| with("eq1", &[("type", kind as f32), ("gain", 9.)])));
        let mut click = vec![0f32; 16_384];
        click[0] = 0.5;
        let dry = through(&with("trim", &[]).1, &click)?;
        for (s, insert) in cases {
            let wet = through(&insert, &click)?;
            let bands = bands(s, &insert).unwrap();
            for hz in [40., 90., 250., 1_100., 3_300., 8_000., 16_000.] {
                let real = level(&wet, hz) - level(&dry, hz);
                let on = bands.iter().filter(|b| b.on);
                let shown = on.map(|b| b.response(hz, 48_000.)).sum::<f64>();
                assert!(
                    (real - shown).abs() < 0.1 || real.max(shown) < -60.,
                    "{} {hz}: {real} is not {shown}",
                    s.id
                );
            }
        }
        Ok(())
    }
    #[test]
    fn the_graph_of_a_compressor_is_what_it_does() -> brotools_engine::Result<()> {
        let comp = [
            ("ratio", 4.),
            ("knee", 12.),
            ("gain", 5.),
            ("attack", 1.),
            ("release", 5.),
        ];
        let gate = [("ratio", 3.), ("range", -30.), ("hold", 5.), ("knee", 6.)];
        let strip = [
            ("comp_on", 1.),
            ("gate_on", 1.),
            ("comp_gain", 4.),
            ("trim", 3.),
            ("output", -5.),
            ("eq_on", 0.),
        ];
        for (s, insert) in [
            with("comp", &comp),
            with("procomp", &comp),
            with(
                "procomp",
                &[("dry", 100.), ("ratio", 4.), ("output", -3.), ("knee", 0.)],
            ),
            with("procomp", &[("dry", 35.), ("input", 6.), ("ratio", 8.)]),
            with("gate", &gate),
            with("strip", &strip),
        ] {
            let law = Law::new(s, &insert).unwrap();
            for at in [-70., -54., -40., -26., -20., -6.] {
                // A steady level, since the detector follows peaks.
                let sound = vec![10f32.powf(at as f32 / 20.); 48_000];
                let bare = through(&with("trim", &[]).1, &sound)?;
                let wet = through(&insert, &sound)?;
                let real = 20. * f64::from(wet[47_000] / bare[47_000]).log10();
                let shown = law.out(at) - at;
                assert!(
                    (real - shown).abs() < 0.1,
                    "{} at {at}: {real} is not {shown}",
                    s.id
                );
            }
        }
        assert!(Law::new(spec("fet").unwrap(), &Insert::new("fet")).is_none());
        Ok(())
    }
}
