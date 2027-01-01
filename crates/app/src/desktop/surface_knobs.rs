//! What the knobs of a control surface turn, and its faders once they are flipped.
//! All of it goes the way of the same controls in the windows.
use super::*;
use brotools_engine::{
    AutomationMode,
    plugins::{Insert, Role, spec},
};
use brotools_surface::Knob;
use riding::What;

/// Controls of a plug-in on one page, and of a HUI, which has knobs for those.
const PAGE: usize = 8;
const PARAMETERS: usize = 4;
/// What one click moves a level or a control of a plug-in, of all the way.
const CLICK: f32 = 0.01;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Turns {
    #[default]
    Pan,
    /// The level of the send in this slot of every strip.
    Send(u8),
    /// The controls of an insert of the selected track.
    Plugin,
}
/// How the knobs of one surface are given out.
#[derive(Clone, Copy, Default)]
pub(super) struct Reach {
    turns: Turns,
    flip: bool,
    slot: usize,
    page: usize,
    /// The second line has the names of the sends.
    names: bool,
    /// A HUI shows the controls that its parameter knobs turn.
    edits: bool,
}
/// A control of a plug-in, from 0 to 1.
struct Dial {
    name: String,
    value: String,
    at: f32,
    /// Places of a switch, or none.
    places: Option<usize>,
    /// Where it stands at first. Only its plug-in knows that of one from elsewhere.
    rest: Option<f32>,
}
impl Dial {
    /// So many clicks on.
    fn on(&self, ticks: i32) -> f32 {
        let step = match self.places {
            Some(n) => 1. / n.saturating_sub(1).max(1) as f32,
            None => CLICK,
        };
        (self.at + ticks as f32 * step).clamp(0., 1.)
    }
    /// A switch goes to its next place, and all else back to where it began.
    fn pressed(&self) -> Option<f32> {
        match self.places {
            Some(_) if self.at >= 1. => Some(0.),
            Some(_) => Some(self.on(1)),
            None => self.rest,
        }
    }
    fn knob(&self) -> Knob {
        Knob {
            name: self.name.clone(),
            value: self.value.clone(),
            pot: Pot::Level(self.at),
            fader: self.at,
        }
    }
}
fn family(insert: &Insert) -> &'static str {
    spec(&insert.plugin).map_or("", |s| s.family)
}

impl Studio {
    fn reach(&self, desk: usize) -> Reach {
        self.surfaces.reach.get(&desk).copied().unwrap_or_default()
    }
    fn is_hui(&self, desk: usize) -> bool {
        self.surfaces.desks.get(desk).is_some_and(|d| d.hui)
    }
    /// The track whose button is lit on a surface.
    pub(super) fn picked_strip(&self) -> Option<usize> {
        let doc = self.doc.as_ref()?;
        let picked = self.selection.map(|s| s.0).or(self.paste_target);
        picked.filter(|i| *i < doc.tracks.len())
    }
    /// The insert that the knobs of this surface are for, as it shows.
    fn reached(&self, desk: usize) -> Option<(usize, usize, Insert)> {
        let (doc, i) = (self.doc.as_ref()?, self.picked_strip()?);
        let last = doc.tracks[i].inserts.len().checked_sub(1)?;
        let slot = self.reach(desk).slot.min(last);
        let insert = self.riding.insert_shown(doc, i, slot, self.cursor)?;
        Some((i, slot, insert))
    }
    fn dials(&self, insert: &Insert) -> Vec<Dial> {
        if let Some(kept) = &insert.foreign {
            let plugs = self.hosts.plugs();
            let Some(hosting) = plugs.and_then(|p| p.hosting(kept.instance)) else {
                return vec![];
            };
            let knobs = hosting.knobs();
            let knobs = knobs.iter().filter(|k| !k.kind.hidden && !k.kind.shows);
            let dial = |k: &brotools_hosting::wire::Knob| {
                let value = kept.values.get(k.id);
                let value = value.unwrap_or_else(|| hosting.value(k));
                let wide = k.most - k.least;
                Dial {
                    name: k.name.clone(),
                    value: format!("{value:.2}"),
                    at: if wide > 0. {
                        ((value - k.least) / wide) as f32
                    } else {
                        0.
                    },
                    places: k.kind.steps.then_some(wide as usize + 1),
                    rest: None,
                }
            };
            return knobs.map(dial).collect();
        }
        let params = spec(&insert.plugin).map_or(&[][..], |s| s.params);
        let params = params.iter().filter(|p| p.moves());
        let dial = |p: &brotools_engine::plugins::Param| {
            let value = insert.params.get(p.id).copied().unwrap_or(p.default);
            Dial {
                name: p.name.into(),
                value: faces::written(p, value),
                at: p.spot(value),
                places: (!p.choices.is_empty()).then_some((p.max - p.min) as usize + 1),
                rest: Some(p.spot(p.default)),
            }
        };
        params.map(dial).collect()
    }
    /// The first control on the page, for this many of them.
    fn first(&self, desk: usize, count: usize, wide: usize) -> usize {
        self.reach(desk).page.min(count.saturating_sub(1) / wide) * wide
    }
    /// Sets a control of the insert as a hand on its window does.
    fn dial(&mut self, desk: usize, n: usize, to: impl FnOnce(&Dial) -> Option<f32>) {
        let Some((i, slot, mut next)) = self.reached(desk) else {
            return;
        };
        let dials = self.dials(&next);
        let Some(at) = dials.get(n).and_then(to) else {
            return;
        };
        if let Some(kept) = &mut next.foreign {
            let plugs = self.hosts.plugs();
            let Some(hosting) = plugs.and_then(|p| p.hosting(kept.instance)) else {
                return;
            };
            let knobs = hosting.knobs();
            let mut knobs = knobs.iter().filter(|k| !k.kind.hidden && !k.kind.shows);
            let Some(k) = knobs.nth(n) else { return };
            let value = k.least + (k.most - k.least) * f64::from(at);
            kept.values.insert(k.id, k.fits(value));
        } else {
            let params = spec(&next.plugin).map_or(&[][..], |s| s.params);
            let Some(p) = params.iter().filter(|p| p.moves()).nth(n) else {
                return;
            };
            next.params.insert(p.id.into(), p.at(at));
        }
        self.turn_plugs(i, slot, &next);
    }
    /// The control of the insert behind a knob or a flipped fader of a strip.
    fn nth(&self, desk: usize, knob: usize) -> Option<usize> {
        let (.., insert) = self.reached(desk)?;
        Some(self.first(desk, self.dials(&insert).len(), PAGE) + knob)
    }
    /// The same for the knobs a HUI has for it.
    fn nth_parameter(&self, desk: usize, knob: usize) -> Option<usize> {
        let (.., insert) = self.reached(desk)?;
        Some(self.first(desk, self.dials(&insert).len(), PARAMETERS) + knob)
    }
    fn turn_send_of(&mut self, id: u64, n: u8, to: impl FnOnce(f32) -> f32) {
        let slot = usize::from(n);
        let Some((i, doc)) = self.surfaces.track(id).zip(self.doc.as_ref()) else {
            return;
        };
        if i >= doc.tracks.len() {
            return;
        }
        let shown = self.riding.shown(doc, i, self.cursor);
        let Some(mut send) = shown.routing.sends.get(slot).cloned() else {
            return;
        };
        let gain = to(send.gain);
        if gain != send.gain {
            send.gain = gain;
            self.answer(i, tracks::Ask::Send(slot, send));
        } else {
            self.touch(i, What::Send(n));
        }
    }

    /// This control of the insert, if its automation is on.
    fn written(&self, desk: usize, n: usize) -> Option<(usize, What)> {
        let (i, slot, insert) = self.reached(desk)?;
        let params = spec(&insert.plugin)?.params.iter().enumerate();
        let place = params.filter(|p| p.1.moves()).nth(n)?.0;
        let what = What::Plugin(u8::try_from(slot).ok()?, u8::try_from(place).ok()?);
        let all = riding::plugs::choices(&self.doc.as_ref()?.tracks[i], slot);
        all.iter().any(|c| c.0 == what && c.2).then_some((i, what))
    }
    /// A hand took this fader.
    pub(super) fn take_fader(&mut self, desk: usize, on: Target, free: bool) {
        let (hand, all) = match on {
            Target::Track(id) => (Hand::Desk(desk, id), vec![What::Volume]),
            Target::Pot(id) => {
                let all = match self.reach(desk).turns {
                    Turns::Pan => vec![What::Pan(PanSide::Left), What::Pan(PanSide::Right)],
                    Turns::Send(n) => vec![What::Send(n)],
                    Turns::Plugin => vec![],
                };
                (Hand::Desk(desk, id), all)
            }
            Target::Knob(n) => {
                let what = self
                    .nth(desk, n)
                    .and_then(|n| Some((n, self.written(desk, n)?)));
                if let Some((n, (i, what))) = what.filter(|_| free) {
                    self.by(Hand::Dial(desk, n), |studio| studio.touch(i, what));
                }
                return;
            }
            Target::Master => return,
        };
        let (Hand::Desk(_, id), true) = (hand, free) else {
            return;
        };
        let Some(i) = self.surfaces.track(id) else {
            return;
        };
        for what in all {
            self.by(hand, |studio| studio.touch(i, what));
        }
    }
    /// Takes an event of a knob, or of a fader that has what a knob has otherwise.
    /// Returns whether that was all.
    pub(super) fn heed_knobs(&mut self, desk: usize, event: Event) -> bool {
        let reach = self.reach(desk);
        let click = |at: f32, ticks: i32| (at + ticks as f32 * CLICK).clamp(0., 1.);
        let louder = |gain: f32, ticks| mix::gain_at(click(mix::throw(gain), ticks));
        match event {
            Event::Fader {
                on: Target::Pot(id),
                position,
            } => {
                self.by(Hand::Desk(desk, id), |studio| match reach.turns {
                    Turns::Pan => studio.pan_to(id, position * 2. - 1.),
                    Turns::Send(n) => studio.turn_send_of(id, n, |_| mix::gain_at(position)),
                    Turns::Plugin => {}
                });
                return true;
            }
            Event::Fader {
                on: Target::Knob(n),
                position,
            } => {
                if let Some(n) = self.nth(desk, n) {
                    self.by(Hand::Dial(desk, n), |studio| {
                        studio.dial(desk, n, |_| Some(position));
                    });
                }
                return true;
            }
            _ => {}
        }
        let own = reach.flip || reach.turns != Turns::Pan;
        let hand = |id| Hand::Knob(desk, id);
        match event {
            Event::Pan { track, ticks } if own => {
                self.by(hand(track), |studio| match reach.turns {
                    _ if reach.flip => studio.turn(track, |t| t.gain = louder(t.gain, ticks)),
                    Turns::Send(n) => studio.turn_send_of(track, n, |gain| louder(gain, ticks)),
                    _ => {}
                })
            }
            Event::PanTo { track, at } if own => self.by(hand(track), |studio| {
                let to = mix::gain_at((at + 1.) / 2.);
                match reach.turns {
                    _ if reach.flip => studio.turn(track, |t| t.gain = to),
                    Turns::Send(n) => studio.turn_send_of(track, n, |_| to),
                    _ => {}
                }
            }),
            // Back to where the sound goes through as it is.
            Event::Strip {
                track,
                key: StripKey::Pot,
            } if own => self.by(hand(track), |studio| match reach.turns {
                _ if reach.flip => studio.turn(track, |t| t.gain = 1.),
                Turns::Send(n) => studio.turn_send_of(track, n, |_| 1.),
                _ => {}
            }),
            Event::Knob { knob, .. } | Event::KnobTo { knob, .. } | Event::KnobPress { knob } => {
                let Some(n) = self.nth(desk, knob) else {
                    return true;
                };
                self.by(Hand::Dial(desk, n), |studio| {
                    studio.dial(desk, n, |d| match event {
                        Event::Knob { ticks, .. } => Some(d.on(ticks)),
                        Event::KnobTo { at, .. } => Some(at),
                        _ => d.pressed(),
                    });
                });
            }
            Event::Parameter { knob: 4, ticks } => {
                self.turn_page(desk, ticks.signum(), PARAMETERS);
                return true;
            }
            Event::Parameter { knob, ticks } => {
                self.surfaces.reach.entry(desk).or_default().edits = true;
                if let Some(n) = self.nth_parameter(desk, knob.into()) {
                    self.by(Hand::Dial(desk, n), |studio| {
                        studio.dial(desk, n, |d| Some(d.on(ticks)));
                    });
                }
            }
            _ => return false,
        }
        self.surfaces.turned = Some(Instant::now());
        true
    }
    fn turn_page(&mut self, desk: usize, by: i32, wide: usize) {
        let count = self.reached(desk).map_or(0, |r| self.dials(&r.2).len());
        let now = self.first(desk, count, wide) / wide;
        let last = count.saturating_sub(1) / wide;
        let reach = self.surfaces.reach.entry(desk).or_default();
        reach.page = now.saturating_add_signed(by as isize).min(last);
    }
    /// The buttons that give out the knobs, those of the automation and the function
    /// keys. Returns whether it was one.
    pub(super) fn heed_button(&mut self, desk: usize, button: Button) -> bool {
        let mut reach = self.reach(desk);
        let track = self.picked_strip();
        let count = {
            let track = self
                .doc
                .as_ref()
                .zip(track)
                .and_then(|(d, i)| d.tracks.get(i));
            track.map_or(0, |t| t.inserts.len())
        };
        let edits = reach.turns == Turns::Plugin;
        match button {
            Button::AssignPan => reach.turns = Turns::Pan,
            // Once more goes on to the next one.
            Button::AssignSend => {
                reach.turns = Turns::Send(match reach.turns {
                    Turns::Send(n) => (n + 1) % 10,
                    _ => 0,
                });
            }
            Button::SendA | Button::SendB | Button::SendC | Button::SendD | Button::SendE => {
                let all = [Button::SendA, Button::SendB, Button::SendC, Button::SendD];
                let n = all.iter().position(|b| *b == button).unwrap_or(4) as u8;
                // There is one button for A and F, and so on.
                let again = reach.turns == Turns::Send(n);
                reach.turns = Turns::Send(if again { n + 5 } else { n });
            }
            Button::AssignPlugin => {
                let next = (reach.slot + 1) % count.max(1);
                (reach.slot, reach.page) = (if edits { next } else { 0 }, 0);
                reach.turns = Turns::Plugin;
            }
            Button::AssignEq | Button::AssignDynamics | Button::AssignInstrument => {
                let (what, fits): (_, fn(&Insert) -> bool) = match button {
                    Button::AssignEq => ("EQ", |i| family(i) == "eq"),
                    Button::AssignDynamics => ("dynamics", |i| family(i) == "dynamics"),
                    _ => ("instrument", |i| {
                        spec(&i.plugin).is_some_and(|s| s.role == Role::Instrument)
                    }),
                };
                let doc = self.doc.as_ref();
                let track = doc.zip(track).and_then(|(d, i)| d.tracks.get(i));
                let Some(track) = track else {
                    self.status = "Error · select a track first".into();
                    return true;
                };
                let Some(slot) = track.inserts.iter().position(fits) else {
                    self.status = format!("Error · {} has no {what} plug-in", track.name);
                    return true;
                };
                (reach.turns, reach.slot, reach.page) = (Turns::Plugin, slot, 0);
            }
            Button::Flip => reach.flip ^= true,
            Button::NameValue => reach.names ^= true,
            Button::Parameter => reach.edits ^= true,
            Button::Left | Button::Right if edits => {
                let by = if button == Button::Right { 1 } else { -1 };
                self.turn_page(desk, by, PAGE);
                return true;
            }
            Button::Up | Button::Down if edits || reach.edits => {
                let last = count.saturating_sub(1);
                let now = reach.slot.min(last);
                reach.slot = match button {
                    Button::Up => now.saturating_sub(1),
                    _ => (now + 1).min(last),
                };
                reach.page = 0;
            }
            Button::Parameter1
            | Button::Parameter2
            | Button::Parameter3
            | Button::Parameter4
            | Button::ParameterBypass => {
                self.press_parameter(desk, button);
                return true;
            }
            _ => return self.heed_modes(desk, button),
        }
        self.surfaces.reach.insert(desk, reach);
        true
    }
    fn press_parameter(&mut self, desk: usize, button: Button) {
        self.surfaces.turned = Some(Instant::now());
        let knob = match button {
            Button::Parameter1 => 0,
            Button::Parameter2 => 1,
            Button::Parameter3 => 2,
            Button::Parameter4 => 3,
            _ => {
                if let Some((i, slot, mut next)) = self.reached(desk) {
                    next.bypass ^= true;
                    self.by(Hand::Dial(desk, usize::MAX), |studio| {
                        studio.turn_plugs(i, slot, &next);
                    });
                }
                return;
            }
        };
        if let Some(n) = self.nth_parameter(desk, knob) {
            self.by(Hand::Dial(desk, n), |studio| {
                studio.dial(desk, n, Dial::pressed);
            });
        }
    }
    fn heed_modes(&mut self, desk: usize, button: Button) -> bool {
        let keys = [
            Button::F1,
            Button::F2,
            Button::F3,
            Button::F4,
            Button::F5,
            Button::F6,
            Button::F7,
            Button::F8,
        ];
        if let Some(n) = keys.iter().position(|k| *k == button) {
            // Nothing says what those of a HUI are for.
            if !self.is_hui(desk) {
                self.recall_number(&(n + 1).to_string(), true);
            }
            return true;
        }
        let doc = self.doc.as_ref();
        let own = self.picked_strip().zip(doc);
        let now = own.map(|(i, d)| (i, d.tracks[i].props.automation.clone()));
        let mode = match button {
            // A Mackie Control has no button of its own for off.
            Button::AutoRead
                if !self.is_hui(desk)
                    && now
                        .as_ref()
                        .is_some_and(|n| n.1.mode == AutomationMode::Read) =>
            {
                Some(AutomationMode::Off)
            }
            Button::AutoRead => Some(AutomationMode::Read),
            Button::AutoWrite => Some(AutomationMode::Write),
            Button::AutoTouch => Some(AutomationMode::Touch),
            Button::AutoLatch => Some(AutomationMode::Latch),
            Button::AutoOff => Some(AutomationMode::Off),
            Button::AutoTrim => None,
            _ => return false,
        };
        let Some((i, now)) = now else {
            self.status = "Error · select a track first".into();
            return true;
        };
        self.answer(
            i,
            match mode {
                Some(mode) => tracks::Ask::Automation(mode),
                None => tracks::Ask::Trim(!now.trim),
            },
        );
        true
    }
    /// What this surface shows of all that.
    pub(super) fn show_knobs(&self, desk: usize, state: &mut State) {
        let reach = self.reach(desk);
        let Some(doc) = &self.doc else { return };
        state.flip = reach.flip;
        let mut lit = vec![];
        if let Some(own) = self.picked_strip().map(|i| &doc.tracks[i].props.automation) {
            lit.extend(match own.mode {
                AutomationMode::Off => vec![Button::AutoOff],
                AutomationMode::Read => vec![Button::AutoRead],
                AutomationMode::Touch => vec![Button::AutoTouch],
                AutomationMode::Latch => vec![Button::AutoLatch],
                AutomationMode::TouchLatch => vec![Button::AutoTouch, Button::AutoLatch],
                AutomationMode::Write => vec![Button::AutoWrite],
            });
            lit.extend(own.trim.then_some(Button::AutoTrim));
        }
        lit.extend(reach.flip.then_some(Button::Flip));
        lit.extend(reach.names.then_some(Button::NameValue));
        let insert = self.reached(desk);
        let dials = insert.as_ref().map_or(vec![], |r| self.dials(&r.2));
        match reach.turns {
            Turns::Pan => lit.push(Button::AssignPan),
            Turns::Send(n) => {
                let letter = tracks::letter(n.into()).to_string().to_uppercase();
                state.assignment = format!("S{letter}");
                let all = [
                    Button::SendA,
                    Button::SendB,
                    Button::SendC,
                    Button::SendD,
                    Button::SendE,
                ];
                lit.extend([Button::AssignSend, all[usize::from(n) % 5]]);
            }
            Turns::Plugin => {
                let slot = insert.as_ref().map_or(0, |r| r.1);
                let letter = tracks::letter(slot).to_string().to_uppercase();
                state.assignment = format!("P{letter}");
                lit.push(match insert.as_ref().map_or("", |r| family(&r.2)) {
                    "eq" => Button::AssignEq,
                    _ => Button::AssignPlugin,
                });
                let first = self.first(desk, dials.len(), PAGE);
                state.knobs = Some(dials.iter().skip(first).map(Dial::knob).collect());
            }
        }
        for shown in &mut state.tracks {
            let Some(track) = self.surfaces.track(shown.id).and_then(|i| {
                let track = self.riding.shown(doc, i, self.cursor);
                (i < doc.tracks.len()).then_some(track)
            }) else {
                continue;
            };
            let level = shown.fader;
            let (at, pot, value) = match reach.turns {
                Turns::Pan => {
                    let at = match shown.pot {
                        Pot::Pan(at) => at,
                        _ => 0.,
                    };
                    let value = match reach.flip {
                        true => tracks::pan_text(at),
                        false => shown.value.clone(),
                    };
                    ((at + 1.) / 2., shown.pot, value)
                }
                Turns::Send(n) => match track.routing.sends.get(usize::from(n)) {
                    Some(send) => {
                        let at = mix::throw(send.gain);
                        let value = match reach.names {
                            true => send.bus.clone(),
                            false => mix::written(send.gain),
                        };
                        (at, Pot::Level(at), value)
                    }
                    None => (0., Pot::Off, String::new()),
                },
                Turns::Plugin => (0., shown.pot, shown.value.clone()),
            };
            (shown.pot, shown.value) = (pot, value);
            if reach.flip {
                (shown.fader, shown.pot) = (at, Pot::Level(level));
            }
        }
        if self.is_hui(desk) {
            let first = self.first(desk, dials.len(), PARAMETERS);
            for (pot, dial) in state.parameters.iter_mut().zip(dials.iter().skip(first)) {
                *pot = Pot::Level(dial.at);
            }
            if insert.as_ref().is_some_and(|r| r.2.bypass) {
                lit.push(Button::ParameterBypass);
            }
            if reach.edits {
                lit.push(Button::Parameter);
                let all = || dials.iter().skip(first).take(PARAMETERS);
                // Each has a quarter of the line.
                let cell = |text: &str| format!("{text:<9.9} ");
                state.message = [
                    all().map(|d| cell(&d.name)).collect(),
                    all().map(|d| cell(&d.value)).collect(),
                ];
            }
        }
        state.lights.extend(lit);
    }
}
