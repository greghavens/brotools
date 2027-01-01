//! Delay compensation. What the inserts of a track report is made up for on all the
//! others, and a track can be put earlier or later than that by hand.
use super::{plugins::Plan, *};

/// What a track does about its delay.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct DelayProps {
    /// Frames it plays later, or earlier below zero.
    #[serde(skip_serializing_if = "is_zero")]
    pub offset: i64,
    /// The offset is kept but not in force.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub offset_off: bool,
    /// The delay of its inserts is not made up for.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unreported: bool,
}
fn is_zero(offset: &i64) -> bool {
    *offset == 0
}
impl DelayProps {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}
/// How many frames can be made up for on one track.
pub fn delay_limit(rate: u32) -> usize {
    match rate {
        0..=48_000 => 16_383,
        48_001..=96_000 => 32_767,
        _ => 65_534,
    }
}
/// The delays of a session as it plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Timing {
    /// How late all of it is.
    pub system: usize,
    pub tracks: Vec<Waits>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Waits {
    /// Frames its inserts take.
    pub own: usize,
    /// Frames it is held back to be in time with the others.
    pub held: usize,
}
/// How a strip stands to its delay in playback.
#[derive(Clone, Copy, Default)]
pub(super) struct Lag {
    /// What the others make up for, of the inserts that still play.
    pub told: usize,
    /// How late frozen audio has to sound for what was not told of its inserts.
    pub printed: usize,
    pub offset: i64,
    /// Frames it sounds ahead of its fader beyond what the others wait for.
    pub over: usize,
}
impl Lag {
    pub fn of(track: &Track, own: usize, rate: u32, off: bool) -> Self {
        let (props, spent) = (&track.props.delay, track.routing.spent);
        let exact = track.routing.exact;
        let told = |all: usize| match exact {
            true => all,
            false if off || props.unreported => 0,
            false => all.min(delay_limit(rate)),
        };
        let most = delay_limit(rate) as i64;
        let offset = match exact || off || props.offset_off {
            true => 0,
            // A file can say anything.
            false => props.offset.clamp(-most, most),
        };
        let all = own + spent;
        Self {
            told: told(all) - told(spent),
            printed: spent - told(spent),
            offset,
            over: all - told(all),
        }
    }
    /// When its sound is due elsewhere, for one that is this late.
    pub fn leaves(&self, late: usize) -> i64 {
        late as i64 - self.offset
    }
}
/// The first of these frames at which something that leaves then can arrive.
pub(super) fn later(arrive: usize, leaves: i64) -> usize {
    arrive.max(usize::try_from(leaves).unwrap_or(0))
}
/// How long what leaves then waits for what is due.
pub(super) fn wait(due: usize, leaves: i64) -> usize {
    usize::try_from(due as i64 - leaves).unwrap_or(0)
}

impl Session {
    /// What the Delay Compensation view shows.
    pub fn timing(&self, pool: &MediaPool) -> Result<Timing> {
        let own = self.hosted(pool, pool.how);
        let heard = own.heard()?;
        let played = heard.played()?;
        let mut timing = played.graph_timing()?;
        timing.tracks.resize(self.tracks.len(), Waits::default());
        for (i, waits) in timing.tracks.iter_mut().enumerate() {
            let t = &heard.tracks[i];
            waits.own = Plan::new(&t.inserts, &t.name, self.sample_rate, &mut 0)?.latency;
        }
        Ok(timing)
    }
    /// Turns compensation on or off for the whole session.
    pub fn compensate(&mut self, on: bool) {
        self.grouping.uncompensated = !on;
    }
    pub fn is_compensated(&self) -> bool {
        !self.grouping.uncompensated
    }
    /// For a track with its other side.
    pub fn set_delay(&mut self, track: usize, mut to: DelayProps) -> Result<()> {
        self.tracks.get(track).ok_or("choose a track")?;
        let most = delay_limit(self.sample_rate) as i64;
        to.offset = to.offset.clamp(-most, most);
        let mut next = self.clone();
        for i in self.sides(track) {
            next.tracks[i].props.delay = to;
        }
        next.check_less(self)?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_prefs_are_independent_and_leave_the_session_alone() -> Result<()> {
        let mut doc: Session =
            serde_json::from_str(r#"{"version":1,"sample_rate":48000,"tracks":[]}"#)?;
        doc.tracks = vec![
            Track::blank("Source"),
            Track::blank("Target"),
            Track::blank("Direct"),
        ];
        let mut gate = plugins::Insert::new("gate");
        gate.key = Some("Source".into());
        doc.tracks[0].inserts = vec![plugins::Insert::new("limiter")];
        doc.tracks[1].inserts = vec![gate, plugins::Insert::new("limiter")];
        let before = doc.clone();
        let mut pool = MediaPool::default();
        let timing = doc.timing(&pool)?;
        let delay = timing.tracks[0].own;
        assert!(delay > 0);
        assert_eq!(timing.system, 2 * delay);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("monitor.brotools");
        let heard = [0, 1, 2].into();
        for force in [false, true] {
            let aligned_tracks = if force {
                [2].into()
            } else {
                Default::default()
            };
            let (bare, _) = doc.monitor_strips(&heard, &aligned_tracks);
            for keys in [true, false] {
                for inputs in [true, false] {
                    pool.raw_keys = !keys;
                    pool.raw_inputs = !inputs;
                    let aligned = if keys { delay * 2 } else { delay };
                    assert_eq!(doc.timing(&pool)?.system, aligned);
                    let count = delay * 3 + 128;
                    let mut strips = bare.live_strips(&path, &mut pool, &heard, count)?;
                    strips.start(|_| true);
                    let mut out = vec![[0.; 2]; count];
                    let mut buses = out.clone();
                    strips.render(
                        &mut out,
                        &mut buses,
                        None,
                        |_| true,
                        |i, from, part| {
                            part.fill([0.; 2]);
                            if i == 2 && from == 0 {
                                part[0] = [0.5; 2];
                            }
                        },
                    );
                    let first = out.iter().position(|s| s[0].abs() > 0.01);
                    assert_eq!(
                        first,
                        Some(if inputs && force { aligned } else { 0 }),
                        "keys={keys} inputs={inputs}"
                    );
                }
            }
        }
        assert_eq!(doc, before);
        doc.compensate(false);
        assert_eq!(doc.timing(&pool)?.system, 0);
        Ok(())
    }
    /// Two tracks click at once, one of them through a plug-in that takes its time.
    #[test]
    fn playback_bounce_and_freeze_agree_on_delays() -> Result<()> {
        const AT: usize = 6_000;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.json");
        let files = ["Dry", "Late"].map(|name| dir.path().join(format!("{name}.wav")));
        for (file, x) in files.iter().zip([0.25f32, 0.5]) {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(file, spec)?;
            (0..24_000).try_for_each(|n| w.write_sample(if n == AT { x } else { 0. }))?;
            w.finalize()?;
        }
        let mut doc = Session::stems(&path, &files)?;
        doc.tracks[1].inserts = vec![plugins::Insert::new("limiter")];
        let mut pool = MediaPool::default();
        let timing = doc.timing(&pool)?;
        let own = timing.tracks[1].own;
        assert!(own > 20);
        assert_eq!((timing.system, timing.tracks[0].held), (own, own));
        // Where the clicks are, in a file and as they are played.
        let loud = |all: Vec<f32>, late: usize| {
            let all = all.into_iter().enumerate();
            all.filter(|(_, x)| *x > 0.1)
                .map(|(n, _)| n - late)
                .collect::<Vec<_>>()
        };
        let mut count = 0;
        let mut heard = |doc: &Session| -> Result<Vec<usize>> {
            count += 1;
            let out = dir.path().join(format!("out{count}.wav"));
            doc.compile(&path, &mut pool)?.bounce(&out)?;
            let all = hound::WavReader::open(&out)?
                .into_samples::<f32>()
                .step_by(2)
                .collect::<std::result::Result<_, _>>()?;
            let mut player = doc.metered(&path, &mut pool)?;
            player.play();
            let mut live = vec![[0.; 2]; 12_000];
            live.chunks_mut(512).for_each(|c| {
                player.render(c);
            });
            let live = live.into_iter().map(|x| x[0]).collect();
            let found = loud(all, 0);
            assert_eq!(found, loud(live, player.latency()));
            Ok(found)
        };
        let mut pool = MediaPool::default();
        let mut freeze = |doc: &Session| -> Result<Session> {
            let mut doc = doc.clone();
            let rest = (Reserved::default(), Watch::default());
            doc.freeze_tracks(&path, &mut pool, &[(1, None)], &rest.0, &rest.1)?;
            Ok(doc)
        };
        let early = freeze(&doc)?;
        let set = |offset, unreported| DelayProps {
            offset,
            unreported,
            offset_off: false,
        };
        for (props, on, wanted) in [
            (set(0, false), true, vec![AT]),
            (set(300, false), true, vec![AT, AT + 300]),
            (set(-300, false), true, vec![AT - 300, AT]),
            (set(0, true), true, vec![AT, AT + own]),
            (set(-300, false), false, vec![AT, AT + own]),
        ] {
            let change = |doc: &Session| -> Result<Session> {
                let mut doc = doc.clone();
                doc.set_delay(1, props)?;
                doc.compensate(on);
                Ok(doc)
            };
            let now = change(&doc)?;
            for doc in [&now, &freeze(&now)?, &change(&early)?] {
                assert_eq!(heard(doc)?, wanted, "{props:?} {on}");
            }
        }
        Ok(())
    }
}
