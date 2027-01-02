//! Lay a turn on the existing pan lanes. The written curves, including
//! boundary anchors, use the normal automation editing and undo paths.
use super::*;
use brotools_engine::{CurveOf, GainPoint, midi::Score};
use std::ops::Range;
#[derive(Clone, Copy, Default, PartialEq)]
enum Target {
    #[default]
    Orbit,
    Yaw,
    Pitch,
    Roll,
}
#[derive(Clone, Copy, Default, PartialEq)]
enum Period {
    #[default]
    Free,
    Note,
    Bar,
}
#[derive(Clone, Copy)]
pub(super) struct Spin {
    target: Target,
    period: Period,
    millis: u32,
    denominator: u8,
    rhythm: u8,
    percent: u32,
    bars: u32,
    reverse: bool,
}
impl Default for Spin {
    fn default() -> Self {
        Self {
            target: Target::Orbit,
            period: Period::Free,
            millis: 2000,
            denominator: 4,
            rhythm: 0,
            percent: 100,
            bars: 1,
            reverse: false,
        }
    }
}
impl Spin {
    pub(super) fn menu(&mut self, ui: &mut egui::Ui, ready: bool) -> bool {
        let mut write = false;
        ui.menu_button("Spin…",|ui|{
            self.controls(ui);
            let button=ui.add_enabled(ready,egui::Button::new("Write to selection"));
            let hint="Replace the target lanes inside the timeline selection. Stop playback and turn automation on first.";
            if button.on_hover_text(hint).clicked(){
                write=true;
                ui.close();
            }
        });
        write
    }
    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (target, label) in [
                (Target::Orbit, "Orbit"),
                (Target::Yaw, "Yaw"),
                (Target::Pitch, "Pitch"),
                (Target::Roll, "Roll"),
            ] {
                ui.selectable_value(&mut self.target, target, label);
            }
        });
        ui.horizontal(|ui| {
            for (period, label) in [
                (Period::Free, "Free"),
                (Period::Note, "Note"),
                (Period::Bar, "Bar"),
            ] {
                ui.selectable_value(&mut self.period, period, label);
            }
        });
        match self.period {
            Period::Free => {
                ui.add(
                    egui::DragValue::new(&mut self.millis)
                        .range(100..=60000)
                        .suffix(" ms per turn"),
                );
            }
            Period::Bar => {
                ui.add(
                    egui::DragValue::new(&mut self.bars)
                        .range(1..=32)
                        .suffix(" bars per turn"),
                );
            }
            Period::Note => {
                ui.horizontal(|ui| {
                    for d in [2, 4, 8] {
                        ui.selectable_value(&mut self.denominator, d, format!("1/{d}"));
                    }
                });
                ui.horizontal(|ui| {
                    for (n, label) in [(0, "Straight"), (1, "Dotted"), (2, "Triplet")] {
                        ui.selectable_value(&mut self.rhythm, n, label);
                    }
                });
            }
        }
        ui.add(
            egui::Slider::new(&mut self.percent, 1..=400)
                .suffix(" %")
                .text("Rate"),
        );
        ui.checkbox(&mut self.reverse, "Reverse");
    }
    fn phase(&self, doc: &Session, score: &Score, start: u64) -> impl Fn(u64) -> f64 + use<> {
        let rate = doc.sample_rate;
        let own = *self;
        let speed = f64::from(self.percent) / 100. * if self.reverse { -1. } else { 1. };
        let clock = score.beat_clock(rate);
        let note = 96. / f64::from(self.denominator)
            * match self.rhythm {
                1 => 1.5,
                2 => 2. / 3.,
                _ => 1.,
            };
        // Each meter starts at the accumulated phase of the preceding one,
        // including any partial bar up to a change of signature.
        let mut marks = vec![(0, clock.phase(0), 0., 96.)];
        if self.period == Period::Bar {
            let bars = rulers::Bars::new(doc, score);
            for meter in bars.meters.iter() {
                let at = bars.start(meter);
                let beat = clock.phase(at);
                let (_, last, base, length) = marks[marks.len() - 1];
                let next = 96. * f64::from(meter.beats.max(1)) / f64::from(meter.unit.max(1));
                marks.push((at, beat, base + (beat - last) / length, next));
            }
        }
        let count = move |frame: u64| match own.period {
            Period::Free => {
                (frame - start) as f64 * 1000. / (f64::from(rate) * f64::from(own.millis))
            }
            Period::Note => clock.phase(frame) / note,
            Period::Bar => {
                let i = marks.partition_point(|m| m.0 <= frame) - 1;
                let (_, beat, base, length) = marks[i];
                (base + (clock.phase(frame) - beat) / length) / f64::from(own.bars)
            }
        };
        let first = count(start);
        move |frame| (count(frame) - first) * speed
    }
    pub(super) fn write(&self, doc: &mut Session, source: Source, span: Range<u64>) -> Result<()> {
        if span.end.saturating_sub(span.start) < 2 {
            return Err("Select at least two frames to write a spin".into());
        }
        let origin = span.start;
        let score = Score::compile(doc)?;
        let phase = self.phase(doc, &score, origin);
        let axis = match self.target {
            Target::Yaw | Target::Orbit => Axis::Yaw,
            Target::Roll => Axis::Roll,
            Target::Pitch => Axis::Pitch,
        };
        for (i, slot) in sides(doc, source)? {
            let slot = slot.map(u8::try_from).transpose()?;
            let track = &doc.tracks[i];
            let (room, _) = riding::What::Room(slot, axis)
                .room(track)
                .ok_or("Place the track first")?;
            let orbit = self.target == Target::Orbit;
            if track.is_automation_off()
                || room.suspended.contains(&axis)
                || orbit
                    && [Axis::Front, Axis::Depth]
                        .iter()
                        .any(|a| room.suspended.contains(a))
            {
                return Err("Enable the target pan lanes first".into());
            }
            let first = room.now(origin);
            let angle = f64::from(first.spot(axis));
            let sample = |frame: u64| angle + phase(frame);
            let mut times = vec![(origin, angle)];
            let mut pending = vec![(span.end - 1, sample(span.end - 1))];
            while let Some((right, b)) = pending.pop() {
                let (left, a) = times[times.len() - 1];
                // Split wraps down to consecutive frames. Otherwise interpolation
                // would send the pan the long way round between two close points.
                if right - left > 1
                    && ((b - a).abs() > 1. / 72.
                        || a.floor() != b.floor()
                        || left == origin && angle == 1.)
                {
                    let mid = left + (right - left) / 2;
                    pending.push((right, b));
                    pending.push((mid, sample(mid)));
                } else {
                    if !b.is_finite() || (b - a).abs() > 0.25 || times.len() >= 16384 {
                        return Err("Use a slower spin or a shorter selection".into());
                    }
                    times.push((right, b));
                }
            }
            let mut axes = vec![axis];
            if orbit {
                axes.extend([Axis::Front, Axis::Depth]);
            }
            for target in axes {
                let mut points = Vec::with_capacity(times.len());
                for &(frame, raw) in &times {
                    let value = if target == axis {
                        if frame == origin {
                            angle as f32
                        } else {
                            raw.rem_euclid(1.) as f32
                        }
                    } else {
                        let delta = ((raw - angle) * std::f64::consts::TAU) as f32;
                        let (sin, cos) = delta.sin_cos();
                        let (x, y) = (first.at.x, first.at.y);
                        if target == Axis::Front {
                            (1. - (x * cos + y * sin).clamp(-1., 1.)) * 0.5
                        } else {
                            (1. + (y * cos - x * sin).clamp(-1., 1.)) * 0.5
                        }
                    };
                    points.push(GainPoint {
                        frame: frame - origin,
                        gain: value,
                        step: false,
                    });
                }
                doc.lay_curve(
                    i,
                    CurveOf::Room(slot, target),
                    (span.clone(), false),
                    &points,
                )?;
            }
        }
        Ok(())
    }
}

#[test]
fn spin_crosses_the_wrap_in_one_frame_and_stays_inside_the_range() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let mut pan = Surround {
        at: Position {
            x: 0.,
            y: 0.75,
            z: 0.25,
        },
        ..Default::default()
    };
    let i = 0;
    doc.tracks[i].pan = Some(brotools_engine::Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    });
    doc.mark_tracks();
    let id = (doc.tracks[i].props.mark.id().unwrap(), None);
    let second = u64::from(doc.sample_rate);
    let start = 100;
    let end = start + second * 2;
    pan.keep(Axis::Yaw, start, 0.5);
    pan.keep(Axis::Yaw, start + 20, 0.25);
    pan.keep(Axis::Yaw, end, 0.625);
    pan.keep(Axis::Yaw, end + 100, 0.75);
    doc.tracks[i].props.surround = Some(Box::new(pan.clone()));
    let spin = Spin::default();
    w.studio.put_curves(doc.clone())?;
    let prior = w.studio.doc.clone();
    w.studio.arrange("Spin panner across selection", |next| {
        spin.write(next, id, start..end)
    })?;
    doc = w.studio.doc.clone().unwrap();
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.doc, prior);
    let actual = doc.tracks[i].props.surround.as_ref().unwrap();
    assert_eq!(actual.now(start - 1).at, pan.at);
    assert_eq!(actual.now(end).at, pan.at);
    assert_eq!(actual.now(end).yaw, pan.now(end).yaw);
    assert_eq!(actual.now(end + 50).yaw, pan.now(end + 50).yaw);
    let quarter = actual.now(start + second / 2);
    assert!((quarter.at.x - 0.75).abs() < 0.001 && quarter.at.y.abs() < 0.001);
    assert!((quarter.yaw - 90.).abs() < 0.01);
    let mid = start + second;
    assert!(actual.now(mid - 1).yaw > 179.);
    assert!(actual.now(mid).yaw < -179.);
    assert!(actual.line(Axis::Height).is_empty());
    let reverse = Spin {
        target: Target::Pitch,
        reverse: true,
        ..spin
    };
    reverse.write(&mut doc, id, start..end)?;
    let at = doc.tracks[i]
        .props
        .surround
        .as_ref()
        .unwrap()
        .now(start + second / 2);
    assert_eq!(at.at, quarter.at);
    assert!((at.pitch + 90.).abs() < 0.01);
    let before = doc.clone();
    assert!(spin.write(&mut doc, id, 0..second * 10000).is_err());
    assert_eq!(before, doc);
    Ok(())
}
#[test]
fn spin_musical_rates_follow_tempo_and_meter_changes() -> Result<()> {
    let mut studio = Studio::default();
    studio.add_midi(None)?;
    let mut doc = studio.doc.take().unwrap();
    let midi = doc.tracks[0].midi.as_mut().unwrap();
    let quarter = u64::from(midi.ppq);
    let events = std::sync::Arc::make_mut(&mut midi.events);
    let n = events.len() - 1;
    events[n].tick = quarter * 12;
    events.insert(
        n,
        brotools_engine::midi::Event {
            tick: quarter * 4,
            status: 0xff,
            meta: Some(0x58),
            data: vec![3, 2, 24, 8],
            was: None,
        },
    );
    doc.set_tempo(0, Some(500000))?;
    doc.set_tempo(quarter * 4, Some(1000000))?;
    let score = Score::compile(&doc)?;
    let second = u64::from(doc.sample_rate);
    let mut spin = Spin {
        period: Period::Note,
        ..Spin::default()
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 0.001, "{a} {b}");
    near(spin.phase(&doc, &score, 0)(second * 3), 5.);
    spin.rhythm = 1;
    near(spin.phase(&doc, &score, 0)(second * 3 / 4), 1.);
    spin.rhythm = 2;
    near(spin.phase(&doc, &score, 0)(second), 3.);
    spin.period = Period::Bar;
    near(spin.phase(&doc, &score, 0)(second * 5), 2.);
    Ok(())
}
