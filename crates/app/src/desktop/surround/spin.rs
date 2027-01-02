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
    pub(super) fn menu(
        &mut self,
        ui: &mut egui::Ui,
        ready: bool,
        audition: bool,
    ) -> (bool, Option<bool>) {
        let (mut write, mut press) = (false, None);
        ui.menu_button("Spin…", |ui| {
            self.controls(ui);
            let button = egui::Button::new("Hold Spin").sense(egui::Sense::drag());
            let hold = ui
                .add_enabled(audition, button)
                .on_hover_text("Hold during playback in Read. Release to return to the mix.");
            if hold.dragged() && hold.enabled() && ui.input(|i| i.focused) {
                press = Some(hold.drag_started());
                ui.ctx().request_repaint();
            }
            let button = ui.add_enabled(ready, egui::Button::new("Write to selection"));
            let hint = "Replace the target lanes in the selection with playback stopped.";
            if button.on_hover_text(hint).clicked() {
                write = true;
                ui.close();
            }
        });
        (write, press)
    }
    fn axis(&self) -> Axis {
        match self.target {
            Target::Yaw | Target::Orbit => Axis::Yaw,
            Target::Roll => Axis::Roll,
            Target::Pitch => Axis::Pitch,
        }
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
        let axis = self.axis();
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

// Bound to one pass of one playback. The audition never goes through a
// fader touch, the automation recorder, the session or a new player's setup.
pub(super) struct Hold {
    source: Source,
    player: std::sync::Weak<crate::Control>,
    first: crate::Moment,
    phase: Box<dyn Fn(u64) -> f64>,
    spin: Spin,
    anchors: Vec<(usize, Option<usize>, Surround)>,
}
impl Hold {
    fn begin(studio: &Studio, source: Source) -> Result<Self> {
        let doc = studio.doc.as_ref().ok_or("Open a session")?;
        let play = studio.playback.as_ref().ok_or("Start playback")?;
        let first = play.ctrl.moment().ok_or("Wait for playback")?;
        let spin = studio.surround.spin;
        let mut anchors = Vec::new();
        for (i, slot) in sides(doc, source)? {
            let what = riding::What::Room(slot.map(u8::try_from).transpose()?, spin.axis());
            let (pan, _) = what.room(&doc.tracks[i]).ok_or("Place the track first")?;
            anchors.push((i, slot, pan.now(first.at)));
        }
        let score = Score::compile(doc)?;
        Ok(Self {
            source,
            first,
            spin,
            anchors,
            player: std::sync::Arc::downgrade(&play.ctrl),
            phase: Box::new(spin.phase(doc, &score, first.at)),
        })
    }
    pub(super) fn turns(&self, studio: &Studio) -> Option<f64> {
        let play = studio.playback.as_ref()?;
        let doc = studio.doc.as_ref()?;
        let now = play.ctrl.moment()?;
        if !studio.spin_ready()
            || !studio.surround.open
            || studio.surround.source != Some(self.source)
            || !std::sync::Arc::ptr_eq(&self.player.upgrade()?, &play.ctrl)
            || self.first.began != now.began
            || self.first.turns != now.turns
            || now.at < self.first.at
            || !can_hold(doc, self.source, self.spin)
            || !sides(doc, self.source)
                .ok()?
                .into_iter()
                .eq(self.anchors.iter().map(|(i, s, _)| (*i, *s)))
        {
            return None;
        }
        Some((self.phase)(now.at).rem_euclid(1.))
    }
    pub(super) fn draw(&self, source: Source, turns: f64, pan: &mut Surround) {
        if source == self.source
            && let Some((_, _, anchor)) = self.anchors.first()
        {
            self.place(anchor, turns, pan);
        }
    }
    fn place(&self, anchor: &Surround, turns: f64, to: &mut Surround) {
        let axis = self.spin.axis();
        let angle = f64::from(anchor.spot(axis)) + turns;
        to.set_line(axis, Default::default());
        to.set_spot(axis, angle.rem_euclid(1.) as f32);
        if self.spin.target == Target::Orbit {
            let (sin, cos) = (turns * std::f64::consts::TAU).sin_cos();
            let (x, y) = (f64::from(anchor.at.x), f64::from(anchor.at.y));
            to.set_line(Axis::Front, Default::default());
            to.set_line(Axis::Depth, Default::default());
            to.at.x = (x * cos + y * sin).clamp(-1., 1.) as f32;
            to.at.y = (y * cos - x * sin).clamp(-1., 1.) as f32;
        }
    }
}
pub(super) fn can_hold(doc: &Session, source: Source, spin: Spin) -> bool {
    let Ok(all) = sides(doc, source) else {
        return false;
    };
    !all.is_empty()
        && all.into_iter().all(|(i, slot)| {
            let t = &doc.tracks[i];
            let pan = match slot {
                None => t.props.surround.as_deref(),
                Some(n) => t.routing.sends[n].surround.as_deref(),
            };
            let Some(pan) = pan else { return false };
            doc.is_active(i)
                && t.can_anchor()
                && (t.routing.wide.is_some() && pan.bed_anchor
                    || t.has_place() && t.pan.is_none_or(|p| p.right.is_some()))
                && t.props.automation.mode == brotools_engine::AutomationMode::Read
                && !t.props.automation.trim
                && !pan.suspended.contains(&spin.axis())
                && (spin.target != Target::Orbit
                    || ![Axis::Front, Axis::Depth]
                        .iter()
                        .any(|a| pan.suspended.contains(a)))
        })
}
impl Studio {
    pub(super) fn spin_ready(&self) -> bool {
        self.playback.as_ref().is_some_and(|p| {
            !p.let_go && !p.ctrl.done.load(Acquire) && p.ctrl.waits.load(Relaxed) == 0
        }) && !self.paused
            && self.tape.live.is_none()
            && self.alone.is_none()
            && !self.riding.memory.enabled
            && !self.riding.memory.sounds()
            && !self.riding.writes_now(|_| true)
    }
    pub(in crate::desktop) fn stop_spin(&mut self) {
        if self.surround.hold.take().is_some() && self.playback.is_some() {
            self.mix();
        }
    }
    pub(super) fn hold_spin(&mut self, press: Option<(Source, bool)>) -> Result<()> {
        let Some((source, start)) = press else {
            self.stop_spin();
            return Ok(());
        };
        if start {
            self.stop_spin();
            if !self.spin_ready()
                || !self
                    .doc
                    .as_ref()
                    .is_some_and(|d| can_hold(d, source, self.surround.spin))
            {
                return Ok(());
            }
            self.surround.hold = Some(Hold::begin(self, source)?);
        }
        let Some(held) = self.surround.hold.as_ref() else {
            return Ok(());
        };
        if held.source != source || held.turns(self).is_none() {
            self.stop_spin();
        } else {
            self.mix();
        }
        Ok(())
    }
    /// Overlay only the requested axes on a staged copy for the current mixer.
    pub(in crate::desktop) fn audition_spin(&self, staged: &mut std::borrow::Cow<'_, Session>) {
        let Some(held) = &self.surround.hold else {
            return;
        };
        let Some(turns) = held.turns(self) else {
            return;
        };
        let doc = staged.to_mut();
        for (i, slot, anchor) in &held.anchors {
            let track = &mut doc.tracks[*i];
            let pan = match slot {
                None => track.props.surround.as_deref_mut(),
                Some(n) => track.routing.sends[*n].surround.as_deref_mut(),
            };
            if let Some(pan) = pan {
                held.place(anchor, turns, pan);
            }
        }
    }
}

#[test]
fn hold_spin_starts_on_the_press_without_pointer_motion() {
    use egui::{Event, PointerButton};
    let ctx = egui::Context::default();
    let mut spin = Spin::default();
    let mut time = 0.;
    let mut frame = |events| {
        time += 1. / 60.;
        let mut press = None;
        let output = ctx.run(
            egui::RawInput {
                events,
                focused: true,
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800., 600.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    press = spin.menu(ui, false, true).1;
                });
            },
        );
        let text = |caption: &str| {
            output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == caption => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
        };
        (press, text("Hold Spin"), text("Spin…"))
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let menu = frame(vec![]).2.expect("Spin menu");
    frame(vec![Event::PointerMoved(menu)]);
    frame(vec![button(menu, true)]);
    frame(vec![button(menu, false)]);
    frame(vec![]);
    let hold = frame(vec![]).1.expect("Hold Spin in the open popup");
    frame(vec![Event::PointerMoved(hold)]);
    assert_eq!(frame(vec![button(hold, true)]).0, Some(true));
    assert_eq!(frame(vec![]).0, Some(false));
    assert_eq!(frame(vec![button(hold, false)]).0, None);
}

#[cfg(test)]
fn spinning_room() -> Result<(hear::tests::Room, Source)> {
    let mut room = hear::tests::Room::new()?;
    let mut doc = room.studio.doc.clone().unwrap();
    let mut aux = brotools_engine::Track::auxiliary("Space".into());
    aux.routing.wide = Some(Layout::Five);
    let mut pan = Surround {
        width: 0.,
        center: 0.,
        ..Default::default()
    };
    pan.keep(Axis::Yaw, 0, 0.5);
    pan.keep(Axis::Yaw, 48000, 0.75);
    doc.tracks[0].routing.output = Some(aux.name.clone());
    doc.tracks[0].props.surround = Some(Box::new(pan));
    doc.tracks[1].mute = true;
    doc.tracks.push(aux);
    doc.mark_tracks();
    let id = (doc.tracks[0].props.mark.id().unwrap(), None);
    room.studio.put_curves(doc)?;
    room.studio.surround.open = true;
    room.studio.surround.source = Some(id);
    room.studio.surround.spin.millis = 320;
    room.play()?;
    room.step(6);
    Ok((room, id))
}
#[test]
fn hold_spin_moves_the_playing_mix_only_and_releases_without_a_write() -> Result<()> {
    let (mut room, id) = spinning_room()?;
    let before = room.studio.doc.clone();
    let revision = room.studio.history.revision();
    let levels = |samples: Vec<f32>| {
        let mut sum = [0f32; 2];
        for (i, s) in samples.iter().enumerate() {
            sum[i % 2] += s.abs();
        }
        sum
    };
    let centered = |[l, r]: [f32; 2]| assert!(l > 0.1 && (l - r).abs() < 0.001, "{l}, {r}");
    centered(levels(room.step(3)));
    room.studio.hold_spin(Some((id, true)))?;
    assert!(room.studio.surround.hold.is_some());
    // 15 blocks of 256 frames advance 80 ms, exactly a quarter turn.
    room.step(15);
    room.studio.hold_spin(Some((id, false)))?;
    let [l, r] = levels(room.step(4));
    assert!(r > 0.1 && l < r * 0.01, "{l}, {r}");
    assert_eq!(room.studio.doc, before);
    assert!(!room.studio.riding.memory.captured());
    assert!(!room.studio.riding.memory.previewed());
    assert!(!room.studio.riding.writes_now(|_| true));
    room.studio.hold_spin(None)?;
    centered(levels(room.step(4)));
    assert!(room.studio.surround.hold.is_none());
    assert_eq!(room.studio.doc, before);
    assert_eq!(room.studio.history.revision(), revision);
    Ok(())
}
#[test]
fn hold_spin_rejects_write_modes_and_ends_on_seek_pause_close_and_stop() -> Result<()> {
    let (mut room, id) = spinning_room()?;
    let spin = room.studio.surround.spin;
    let mut copy = room.studio.doc.clone().unwrap();
    for mode in brotools_engine::AutomationMode::ALL {
        copy.tracks[0].props.automation.mode = mode.0;
        assert_eq!(
            can_hold(&copy, id, spin),
            mode.0 == brotools_engine::AutomationMode::Read
        );
    }
    let before = room.studio.doc.clone();
    let engage = |studio: &mut Studio| -> Result<()> {
        studio.hold_spin(Some((id, true)))?;
        assert!(studio.surround.hold.is_some());
        Ok(())
    };
    engage(&mut room.studio)?;
    room.studio.run(Action::Seek(12000))?;
    room.step(4);
    room.studio.hold_spin(Some((id, false)))?;
    assert!(room.studio.surround.hold.is_none());
    engage(&mut room.studio)?;
    room.studio.run(Action::Pause)?;
    assert!(room.studio.surround.hold.is_none());
    room.step(3);
    room.studio.run(Action::Pause)?;
    room.step(4);
    engage(&mut room.studio)?;
    room.studio.surround.open = false;
    room.studio.surround_window(&egui::Context::default(), true);
    assert!(room.studio.surround.hold.is_none());
    room.studio.surround.open = true;
    room.studio.surround.source = Some(id);
    engage(&mut room.studio)?;
    room.studio.run(Action::Stop)?;
    assert!(room.studio.surround.hold.is_none());
    assert_eq!(room.studio.doc, before);
    Ok(())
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
