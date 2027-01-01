//! What the knobs of a control surface turn, and its faders once they are flipped.
//! All of it goes the way of the same controls in the windows.
use super::*;
use brotools_engine::{
    AutomationMode,
    plugins::{Insert, Param, Role, spec},
};
use brotools_hosting::wire;
use brotools_surface::{Bond, Knob, On};
use riding::What;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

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
    /// Pan plus the sends of one channel, in groups of seven.
    ChannelSends(bool),
    /// The controls of an insert of the selected track.
    Plugin,
}
/// How the knobs of one surface are given out.
#[derive(Clone, Copy, Default)]
pub(super) struct Reach {
    turns: Turns,
    flip: bool,
    masters: bool,
    channel_insert: bool,
    slot: usize,
    page: usize,
    /// The second line has the names of the sends.
    names: bool,
    /// A HUI shows the controls that its parameter knobs turn.
    edits: bool,
}
/// The controls of an insert that a surface can turn. It is another list, with a number
/// of its own, once anything of that changes.
struct Listed {
    /// The track, by the number that stays with it.
    id: u64,
    slot: usize,
    chain: Vec<(String, u64)>,
    /// Of a plug-in of somebody else.
    knobs: Option<Arc<Vec<wire::Knob>>>,
    /// Their places among all.
    all: Vec<usize>,
    number: u64,
}
#[derive(Default)]
pub(super) struct Lists {
    kept: RefCell<Vec<Rc<Listed>>>,
    next: Cell<u64>,
}
impl Surfaces {
    /// An insert that has moved or was replaced is no more what a hand has taken, also if
    /// another one of its kind is there now.
    pub fn follow_inserts(&mut self, trail: &plugins::Trail) {
        let ids = &self.ids;
        let track = |id| ids.iter().position(|own| *own == id);
        let stays = |l: &Rc<Listed>| track(l.id).is_some_and(|i| trail.stays(i, l.slot));
        self.lists.kept.get_mut().retain(stays);
    }
}
/// As many as are kept, which is more than all surfaces show.
const LISTS: usize = 32;

const VOLUME: u64 = 1;
const PAN: u64 = 2;
const SEND: u64 = 3;
const PLUGIN: u64 = 4;
/// What a bond stands for, as long as that is there.
enum Bound {
    Volume,
    Pan,
    Send(u8),
    /// A control of an insert by its place among all.
    Plugin(Rc<Listed>, usize),
}
#[derive(Clone, Copy)]
enum Move {
    Clicks(i32),
    To(f32),
    Push,
}
fn click(at: f32, ticks: i32) -> f32 {
    (at + ticks as f32 * CLICK).clamp(0., 1.)
}
impl Move {
    /// A level goes back to where the sound goes through as it is.
    fn level(self, gain: f32) -> f32 {
        match self {
            Self::Clicks(ticks) => mix::gain_at(click(mix::throw(gain), ticks)),
            Self::To(at) => mix::gain_at(at),
            Self::Push => 1.,
        }
    }
    /// A switch goes to its next place, and all else back to where it began.
    fn param(self, p: &Param, value: f32) -> f32 {
        match self {
            Self::To(at) => p.at(at),
            Self::Clicks(ticks) if p.choices.is_empty() => p.at(click(p.spot(value), ticks)),
            Self::Clicks(ticks) => (value + ticks as f32).clamp(p.min, p.max),
            Self::Push if p.choices.is_empty() => p.default,
            Self::Push if value >= p.max => p.min,
            Self::Push => value + 1.,
        }
    }
    fn hosted(self, k: &wire::Knob, value: f64) -> f64 {
        let [least, most] = k.range();
        let to = |at: f64| least * (1. - at) + most * at;
        k.fits(match self {
            Self::To(at) => to(at.into()),
            Self::Clicks(ticks) if k.kind.steps => {
                // A wide one goes on by more than one.
                let by = ((most / 100. - least / 100.).round()).max(1.);
                value + f64::from(ticks) * by
            }
            Self::Clicks(ticks) => to(click(part(k, value), ticks).into()),
            Self::Push if k.kind.steps && value >= most => least,
            Self::Push if k.kind.steps => value + 1.,
            Self::Push => k.start,
        })
    }
}
/// Where a value lies on the way from the least to the most. Both halves can be taken
/// from each other, however large they are.
fn part(k: &wire::Knob, value: f64) -> f32 {
    let [least, most] = k.range().map(|v| v / 2.);
    match most > least {
        true => ((value / 2. - least) / (most - least)).clamp(0., 1.) as f32,
        false => 0.,
    }
}
/// With the bounds and the beginning that it has in this insert, as in its window.
fn bounded(insert: &Insert, p: &Param) -> Param {
    Param {
        max: insert.highest(p),
        default: p.start(&insert.plugin),
        ..*p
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
    /// The insert that the knobs of this surface are for.
    fn reached(&self, desk: usize) -> Option<(usize, usize)> {
        let i = self.picked_strip()?;
        let last = self.doc.as_ref()?.tracks[i].inserts.len().checked_sub(1)?;
        Some((i, self.reach(desk).slot.min(last)))
    }
    /// As it shows, with what moves it.
    fn insert_now(&self, i: usize, slot: usize) -> Option<Insert> {
        let doc = self.doc.as_ref()?;
        let insert = doc.tracks.get(i)?.inserts.get(slot)?;
        match insert.moves.is_empty() {
            true => Some(insert.clone()),
            false => self.riding.insert_shown(doc, i, slot, self.cursor),
        }
    }
    fn hosting(&self, insert: &Insert) -> Option<Arc<brotools_hosting::Hosting>> {
        self.hosts
            .plugs()?
            .hosting(insert.foreign.as_ref()?.instance)
    }
    fn listed(&self, i: usize, slot: usize) -> Option<Rc<Listed>> {
        let track = self.doc.as_ref()?.tracks.get(i)?;
        let (id, insert) = (*self.surfaces.ids.get(i)?, track.inserts.get(slot)?);
        let own = |i: &Insert| {
            (
                i.plugin.clone(),
                i.foreign.as_ref().map_or(0, |f| f.instance),
            )
        };
        let knobs = self.hosting(insert).map(|h| h.knobs());
        let mut kept = self.surfaces.lists.kept.borrow_mut();
        let there = kept.iter().position(|l| (l.id, l.slot) == (id, slot));
        if let Some(old) = there.map(|n| &kept[n]) {
            let chain = old.chain.iter().cloned().eq(track.inserts.iter().map(own));
            let same = match (&old.knobs, &knobs) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if chain && same {
                return Some(old.clone());
            }
        }
        let all = match (&knobs, &insert.foreign) {
            (Some(knobs), _) => {
                let all = knobs.iter().enumerate();
                let all = all.filter(|(_, k)| !k.kind.hidden && !k.kind.shows);
                all.map(|(n, _)| n).collect()
            }
            (None, Some(_)) => vec![],
            (None, None) => {
                let params = spec(&insert.plugin).map_or(&[][..], |s| s.params);
                let all = params.iter().enumerate().filter(|(_, p)| p.moves());
                all.map(|(n, _)| n).collect()
            }
        };
        let number = self.surfaces.lists.next.get() + 1;
        self.surfaces.lists.next.set(number);
        let new = Rc::new(Listed {
            id,
            slot,
            chain: track.inserts.iter().map(own).collect(),
            knobs,
            all,
            number,
        });
        match there {
            Some(n) => kept[n] = new.clone(),
            None => {
                if kept.len() == LISTS {
                    kept.remove(0);
                }
                kept.push(new.clone());
            }
        }
        Some(new)
    }
    /// What this is and on which track, or nothing once it has gone or is another one.
    fn resolve(&self, bond: Bond) -> Option<(usize, Bound)> {
        let Bond([id, kind, which, place]) = bond;
        let i = self.surfaces.track(id)?;
        let track = self.doc.as_ref()?.tracks.get(i)?;
        let bound = match kind {
            VOLUME => Bound::Volume,
            PAN => Bound::Pan,
            SEND => {
                let mut all = track.routing.sends.iter();
                let n = all.position(|s| s.mark.id() == Some(which))?;
                Bound::Send(u8::try_from(n).ok()?)
            }
            _ => {
                let kept = self.surfaces.lists.kept.borrow();
                let slot = kept.iter().find(|l| l.number == which)?.slot;
                drop(kept);
                let now = self.listed(i, slot).filter(|l| l.number == which)?;
                Bound::Plugin(now, usize::try_from(place).ok()?)
            }
        };
        Some((i, bound))
    }
    /// The controls from this one on, of an insert as it shows.
    fn dials(&self, desk: usize, wide: usize, count: usize) -> Vec<Knob> {
        let Some((i, slot)) = self.reached(desk) else {
            return vec![];
        };
        let Some((list, insert)) = self.listed(i, slot).zip(self.insert_now(i, slot)) else {
            return vec![];
        };
        let hosting = self.hosting(&insert);
        let first = self.first(desk, list.all.len(), wide);
        let all = list.all.iter().skip(first).take(count);
        let all = all.filter_map(|&n| {
            let (name, value, at) = match &list.knobs {
                Some(knobs) => {
                    let k = knobs.get(n)?;
                    let value = hosted_now(&insert, hosting.as_deref()?, k);
                    (k.name.clone(), k.text(value), part(k, value))
                }
                None => {
                    let p = bounded(&insert, spec(&insert.plugin)?.params.get(n)?);
                    let value = insert.value(&p);
                    (p.name.to_owned(), faces::written(&p, value), p.spot(value))
                }
            };
            Some(Knob {
                name,
                value,
                pot: Pot::Level(at),
                fader: at,
                on: On::Bond(Bond([list.id, PLUGIN, list.number, n as u64])),
            })
        });
        all.collect()
    }
    /// The first control on the page, for this many of them.
    fn first(&self, desk: usize, count: usize, wide: usize) -> usize {
        self.reach(desk).page.min(count.saturating_sub(1) / wide) * wide
    }
    fn count(&self, desk: usize) -> usize {
        let list = self
            .reached(desk)
            .and_then(|(i, slot)| self.listed(i, slot));
        list.map_or(0, |l| l.all.len())
    }

    /// A hand took the fader that has this.
    pub(super) fn take_bond(&mut self, desk: usize, bond: Bond) {
        let Some((i, bound)) = self.resolve(bond) else {
            return;
        };
        let all = match bound {
            Bound::Volume => vec![What::Volume],
            Bound::Pan => vec![What::Pan(PanSide::Left), What::Pan(PanSide::Right)],
            Bound::Send(n) => vec![What::Send(n)],
            Bound::Plugin(list, n) => {
                let Some(doc) = &self.doc else { return };
                // Only what is enabled for automation is written.
                let all = riding::plugs::choices(&doc.tracks[i], list.slot);
                let id = match &list.knobs {
                    Some(knobs) => knobs.get(n).map(|k| k.id),
                    None => u32::try_from(n).ok(),
                };
                let own = |w: &What| matches!(w, What::Plugin(_, p) if Some(*p) == id);
                all.iter()
                    .filter(|c| c.2 && own(&c.0))
                    .map(|c| c.0)
                    .collect()
            }
        };
        self.by(Hand::Fader(desk, bond), |studio| {
            all.into_iter().for_each(|what| studio.touch(i, what));
        });
    }
    /// Does this to what the control has, unless that has gone.
    fn move_bond(&mut self, hand: Hand, bond: Bond, how: Move) {
        let Some((i, bound)) = self.resolve(bond) else {
            return;
        };
        let id = bond.0[0];
        self.by(hand, |studio| match bound {
            Bound::Volume => studio.turn(id, |t| t.gain = how.level(t.gain)),
            Bound::Pan => match how {
                Move::To(at) => studio.pan_to(id, at * 2. - 1.),
                Move::Clicks(ticks) => {
                    studio.turn_knob(id, true, |t| shift(t, ticks as f32 * 0.02));
                }
                Move::Push => studio.turn_knob(id, true, |t| place(t, 0., 1.)),
            },
            Bound::Send(n) => studio.turn_send_of(i, n, how),
            Bound::Plugin(list, n) => studio.turn_insert(i, &list, n, how),
        });
    }
    fn turn_send_of(&mut self, i: usize, n: u8, how: Move) {
        let Some(doc) = &self.doc else { return };
        let shown = self.riding.shown(doc, i, self.cursor);
        let Some(send) = shown.routing.sends.get(usize::from(n)) else {
            return;
        };
        let gain = how.level(send.gain);
        if gain == send.gain {
            return self.touch(i, What::Send(n));
        }
        let send = brotools_engine::Send {
            gain,
            ..send.clone()
        };
        self.answer(i, tracks::Ask::Send(n.into(), send));
    }
    /// As a hand on its window does.
    fn turn_insert(&mut self, i: usize, list: &Listed, n: usize, how: Move) {
        let Some(mut next) = self.insert_now(i, list.slot) else {
            return;
        };
        match &list.knobs {
            Some(knobs) => {
                let Some((k, hosting)) = knobs.get(n).zip(self.hosting(&next)) else {
                    return;
                };
                let value = how.hosted(k, hosted_now(&next, &hosting, k));
                if let Some(kept) = &mut next.foreign {
                    kept.values.insert(k.id, value);
                }
            }
            None => {
                let Some(own) = spec(&next.plugin).and_then(|s| s.params.get(n)) else {
                    return;
                };
                let p = bounded(&next, own);
                let value = how.param(&p, next.value(&p));
                next.turn(own, value);
            }
        }
        self.turn_plugs(i, list.slot, &next);
    }
    /// Takes an event of a knob or a fader that has a bond. Returns whether it was one.
    pub(super) fn heed_knobs(&mut self, desk: usize, event: Event) -> bool {
        let (on, how) = match event {
            Event::Fader {
                on: Target::Bond(on),
                position,
            } => {
                self.move_bond(Hand::Fader(desk, on), on, Move::To(position));
                return true;
            }
            Event::Turn { on, ticks } => (on, Move::Clicks(ticks)),
            Event::TurnTo { on, at } => (on, Move::To(at)),
            Event::Push { on } => (on, Move::Push),
            Event::Parameter { knob: 4, ticks } => {
                self.turn_page(desk, ticks.signum(), PARAMETERS);
                return true;
            }
            // The first click has them shown.
            Event::Parameter { .. } => {
                self.surfaces.reach.entry(desk).or_default().edits = true;
                return true;
            }
            _ => return false,
        };
        self.surfaces.turned = Some(Instant::now());
        self.move_bond(Hand::Turn(desk, on), on, how);
        true
    }
    fn turn_page(&mut self, desk: usize, by: i32, wide: usize) {
        let count = self.count(desk);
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
            Button::MasterFaders => {
                reach.masters ^= true;
                reach.turns = Turns::Pan;
                reach.flip = false;
            }
            Button::PluginWindow => {
                if let Some((i, slot)) = self.reached(desk) {
                    self.toggle_rack_at(i, slot);
                }
                return true;
            }
            Button::ChannelPanSend => {
                reach.turns = Turns::ChannelSends(false);
            }
            Button::Left | Button::Right if matches!(reach.turns, Turns::ChannelSends(_)) => {
                let more = track
                    .zip(self.doc.as_ref())
                    .is_some_and(|(i, doc)| doc.tracks[i].routing.sends.len() >= PAGE);
                reach.turns = Turns::ChannelSends(button == Button::Right && more);
            }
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
            Button::AssignPlugin | Button::ChannelInsert => {
                let channel = button == Button::ChannelInsert;
                let edits = edits && reach.channel_insert == channel;
                reach.channel_insert = channel;
                let next = (reach.slot + 1) % count.max(1);
                (reach.slot, reach.page) = (if edits { next } else { 0 }, 0);
                reach.turns = Turns::Plugin;
            }
            Button::AssignEq | Button::AssignDynamics | Button::AssignInstrument => {
                let (what, fits): (_, fn(&Insert) -> bool) = match button {
                    Button::AssignEq => ("EQ", |i| family(i) == "eq"),
                    Button::AssignDynamics => ("dynamics", |i| family(i) == "dynamics"),
                    _ => ("instrument", |i| i.role() == Some(Role::Instrument)),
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
                reach.channel_insert = false;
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
            Button::Parameter1 | Button::Parameter2 | Button::Parameter3 | Button::Parameter4 => {
                reach.edits = true
            }
            Button::ParameterBypass => {
                if let Some((i, slot)) = self.reached(desk)
                    && let Some(mut next) = self.insert_now(i, slot)
                {
                    next.bypass ^= true;
                    let bond = Bond([i as u64, PLUGIN, slot as u64, u64::MAX]);
                    self.surfaces.turned = Some(Instant::now());
                    self.by(Hand::Turn(desk, bond), |studio| {
                        studio.turn_plugs(i, slot, &next);
                    });
                }
                return true;
            }
            _ => return self.heed_modes(desk, button),
        }
        self.surfaces.reach.insert(desk, reach);
        true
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
            self.recall_number(&(n + 1).to_string(), true);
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
        if reach.masters {
            lit.push(Button::MasterFaders);
            state.tracks.retain(|t| {
                self.surfaces
                    .track(t.id)
                    .is_some_and(|i| doc.tracks[i].is_master())
            });
        }
        if !self.floats.hidden
            && self
                .reached(desk)
                .and_then(|(i, slot)| self.rack_at(i, slot))
                .is_some()
        {
            lit.push(Button::PluginWindow);
        }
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
        let insert = insert.and_then(|(i, n)| Some((n, doc.tracks[i].inserts.get(n)?)));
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
            Turns::ChannelSends(later) => {
                lit.push(Button::ChannelPanSend);
                state.knobs = Some(self.channel_sends(doc, later));
            }
            Turns::Plugin => {
                if reach.channel_insert {
                    lit.push(Button::ChannelInsert);
                }
                let slot = insert.map_or(0, |i| i.0);
                let letter = tracks::letter(slot).to_string().to_uppercase();
                state.assignment = format!("P{letter}");
                lit.push(match insert.map_or("", |i| family(i.1)) {
                    "eq" => Button::AssignEq,
                    _ => Button::AssignPlugin,
                });
                let units = self.surfaces.desks.get(desk).map_or(1, |d| d.pairs.len());
                state.knobs = Some(self.dials(desk, PAGE, units.max(1) * PAGE));
            }
        }
        if reach.flip || reach.turns != Turns::Pan {
            for shown in &mut state.tracks {
                self.show_strip(doc, reach, shown);
            }
        }
        if insert.is_some_and(|i| i.1.bypass) {
            lit.push(Button::ParameterBypass);
        }
        if self.is_hui(desk) && reach.edits {
            lit.push(Button::Parameter);
            let dials = self.dials(desk, PARAMETERS, PARAMETERS);
            state.parameters = [(Pot::Off, On::Nothing); PARAMETERS];
            for (own, dial) in state.parameters.iter_mut().zip(&dials) {
                *own = (dial.pot, dial.on);
            }
            // Each has a quarter of the line.
            let cell = |text: &str| format!("{text:<9.9} ");
            state.message = [
                dials.iter().map(|d| cell(&d.name)).collect(),
                dials.iter().map(|d| cell(&d.value)).collect(),
            ];
        }
        state.lights.extend(lit);
    }
    fn channel_sends(&self, doc: &Session, later: bool) -> Vec<Knob> {
        let Some(i) = self.picked_strip() else {
            return vec![];
        };
        let Some(&id) = self.surfaces.ids.get(i) else {
            return vec![];
        };
        let track = self.riding.shown(doc, i, self.cursor);
        let pair = self.riding.place(doc, i, self.cursor);
        let pan = pair.map_or(track.balance, |p| {
            p.right.map_or(p.left, |r| (p.left + r) / 2.)
        });
        let mut knobs = vec![if track.is_master() {
            Knob::default()
        } else {
            Knob {
                name: track.name.clone(),
                value: tracks::pan_text(pan),
                pot: Pot::Pan(pan),
                fader: (pan + 1.) / 2.,
                on: On::Bond(Bond([id, PAN, 0, 0])),
            }
        }];
        let sends = &track.routing.sends;
        let start = if later && sends.len() >= PAGE {
            PAGE - 1
        } else {
            0
        };
        for (n, send) in sends.iter().enumerate().skip(start).take(PAGE - 1) {
            let Some(mark) = send.mark.id() else {
                knobs.push(Knob::default());
                continue;
            };
            let level = mix::throw(send.gain);
            knobs.push(Knob {
                name: format!("{} {}", tracks::letter(n).to_uppercase(), send.bus),
                value: mix::written(send.gain),
                fader: level,
                pot: Pot::Level(level),
                on: On::Bond(Bond([id, SEND, mark, 0])),
            });
        }
        knobs
    }
    fn show_strip(&self, doc: &Session, reach: Reach, shown: &mut brotools_surface::Track) {
        let bond = |kind, which| On::Bond(Bond([shown.id, kind, which, 0]));
        let level = shown.fader;
        let (at, pot, on, value) = match reach.turns {
            Turns::Pan => {
                let at = match shown.pot {
                    Pot::Pan(at) => at,
                    _ => 0.,
                };
                let value = tracks::pan_text(at);
                ((at + 1.) / 2., shown.pot, bond(PAN, 0), value)
            }
            Turns::Send(n) => {
                let Some(i) = self.surfaces.track(shown.id) else {
                    return;
                };
                let track = self.riding.shown(doc, i, self.cursor);
                let send = track.routing.sends.get(usize::from(n));
                match send.and_then(|s| Some((s, s.mark.id()?))) {
                    Some((send, mark)) => {
                        let at = mix::throw(send.gain);
                        let value = match reach.names {
                            true => send.bus.clone(),
                            false => mix::written(send.gain),
                        };
                        (at, Pot::Level(at), bond(SEND, mark), value)
                    }
                    None => (0., Pot::Off, On::Nothing, String::new()),
                }
            }
            // Those lie over the strips.
            Turns::ChannelSends(_) | Turns::Plugin => {
                (0., shown.pot, On::Nothing, shown.value.clone())
            }
        };
        shown.value = value;
        if reach.flip {
            shown.pot_on = bond(VOLUME, 0);
            (shown.fader, shown.fader_on, shown.pot) = (at, on, Pot::Level(level));
        } else {
            (shown.pot, shown.pot_on) = (pot, on);
        }
    }
}
/// What a control of a plug-in of somebody else is set to, as far as it can be now.
fn hosted_now(insert: &Insert, hosting: &brotools_hosting::Hosting, k: &wire::Knob) -> f64 {
    let kept = insert.foreign.as_ref().and_then(|f| f.values.get(k.id));
    k.fits(kept.unwrap_or_else(|| hosting.value(k)))
}
