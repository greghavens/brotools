//! Send windows: the level, the pan and the switches of one send, beside the
//! main window. What is moved in one of them goes the way of every other fader.
use super::*;
use brotools_engine::{Pan, PanSide, Part, Send as BusSend, Track};
use riding::{Hand, What};
use skin::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use tracks::Ask;
use window::plate;

#[path = "send_views.rs"]
pub(super) mod views;

/// Copy a strip to an existing send, leaving routing and pre/post status intact.
#[derive(Clone, Copy)]
pub(super) struct CopyMix {
    pub number: usize,
    pub level: bool,
    pub mute: bool,
    pub pan: bool,
    pub automation: bool,
}
impl Studio {
    pub(super) fn copy_mix(&mut self, options: CopyMix) -> Result<()> {
        if self.tape.live.is_some() || self.recording.is_some() || self.playback.is_some() {
            return Err("stop before copying to sends".into());
        }
        let CopyMix {
            number,
            level,
            mute,
            pan,
            automation,
        } = options;
        if !level && !mute && !pan {
            return Err("choose at least one control".into());
        }
        let slot = number.checked_sub(1).ok_or("choose a send")?;
        let mut next = self.doc.clone().ok_or("open a session")?;
        let (tracks, at) = self.landing(&next)?;
        for i in tracks {
            let track = &mut next.tracks[i];
            let gain = track.level_at(at);
            let muted = track.mute_at(at);
            let place = track.place_at(at);
            let send = track
                .routing
                .sends
                .get_mut(slot)
                .ok_or_else(|| format!("{} has no send {number}", track.name))?;
            if send.safe
                || track.frozen.is_some()
                || send.is_automation_off()
                || track.props.automation.still.is_some()
            {
                return Err(
                    format!("{} needs a writable send and active automation", track.name).into(),
                );
            }
            if level {
                if automation {
                    send.gain = track.gain;
                    send.gain_points = track.gain_points.clone();
                } else {
                    send.hold(gain);
                }
            }
            if mute {
                if automation {
                    send.mute = track.mute;
                    send.mute_points = track.mute_points.clone();
                } else {
                    send.stand_mute(muted);
                }
            }
            if pan {
                if track.props.surround.is_some() || send.surround.is_some() {
                    return Err("surround pan cannot be copied to a send".into());
                }
                let from = place.ok_or("the source needs a panner")?;
                if send
                    .pan
                    .is_some_and(|p| p.right.is_some() != from.right.is_some())
                {
                    return Err("send pan width differs".into());
                }
                if automation {
                    send.pan = track.pan;
                    send.pan_points = track.pan_points.clone();
                } else {
                    send.pan = Some(from);
                    send.pan_points = Default::default();
                }
            }
        }
        self.commit_pending_mix();
        self.status = if self.put_curves(next)? {
            format!("Copied to send {number}")
        } else {
            "Send settings already match".into()
        };
        Ok(())
    }
}

const SIZE: egui::Vec2 = vec2(236., 360.);
/// What stands above the controls.
const HEADER: f32 = 68.;

/// The open Send windows. One of them is the target, whose place the next
/// send takes.
#[derive(Default)]
pub(super) struct Sends {
    open: Vec<View>,
    target: Option<u64>,
    next: u64,
    /// A button is down in one of them.
    held: bool,
    /// What it moved is gone. It moves nothing more until it is let go.
    spent: bool,
    /// The same for a button that went down after the last one was let go, all in
    /// one frame.
    refused: bool,
    /// Where the pan stood when the button went down.
    origin: Option<Pan>,
    /// How the two sides of each send go together.
    links: BTreeMap<Whose, Link>,
    /// The slots whose controls stand in the racks of the main window.
    expanded: BTreeSet<usize>,
    main: Grip,
    #[cfg(test)]
    pub area: Option<Rect>,
}
/// The same for a send that is held in the main window.
#[derive(Clone, Copy, Default)]
struct Grip {
    held: bool,
    spent: bool,
    refused: bool,
    origin: Option<Pan>,
}
/// The marks of a track and of its send. A copy of a track has sends with the
/// same marks.
type Whose = (u64, u64);
#[derive(Clone, Copy)]
struct View {
    id: u64,
    track: usize,
    slot: usize,
}
/// Whether one side of a pan takes the other along, and which way.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Link {
    on: bool,
    inverse: bool,
}
impl Link {
    /// One side was moved from where it is shown. The other goes as far from
    /// where both stood at first, so that nothing is lost at the ends.
    fn join(self, origin: Pan, shown: Pan, to: &mut Pan) {
        let (Some(first), Some(right)) = (origin.right, to.right) else {
            return;
        };
        if !self.on {
            return;
        }
        let sign = if self.inverse { -1. } else { 1. };
        if to.left != shown.left {
            let there = first + sign * (to.left - origin.left);
            to.right = Some(there.clamp(-1., 1.));
        } else if shown.right != to.right {
            to.left = (origin.left + sign * (right - first)).clamp(-1., 1.);
        }
    }
}
impl Sends {
    /// In the window that is the target, or in a new one.
    pub fn show(&mut self, track: usize, slot: usize) {
        let old = self.open.iter().find(|v| Some(v.id) == self.target);
        let id = old.map(|v| v.id).unwrap_or_else(|| {
            self.next += 1;
            self.next
        });
        self.open
            .retain(|v| v.id != id && (v.track, v.slot) != (track, slot));
        self.open.push(View { id, track, slot });
        self.target = Some(id);
    }
    /// One more window, which is not the target.
    pub fn beside(&mut self, track: usize, slot: usize) {
        if !self.open.iter().any(|v| (v.track, v.slot) == (track, slot)) {
            self.next += 1;
            let id = self.next;
            self.open.push(View { id, track, slot });
        }
    }
    fn close(&mut self, id: u64) {
        self.open.retain(|v| v.id != id);
        self.target = self.target.filter(|&t| t != id);
    }
    /// Another session begins.
    pub fn clear(&mut self) {
        let next = self.next;
        self.overtake();
        *self = Self {
            next,
            expanded: std::mem::take(&mut self.expanded),
            main: self.main,
            ..Self::default()
        };
    }
    /// The windows go along with their sends, and close with them.
    pub fn follow(&mut self, places: &[Option<usize>], old: &Session, new: &Session) {
        self.open.retain_mut(|view| {
            let Some(to) = places.get(view.track).copied().flatten() else {
                return false;
            };
            let (was, now) = (&old.tracks[view.track], &new.tracks[to]);
            view.track = to;
            let (had, has) = (was.routing.sends.len(), now.routing.sends.len());
            if view.slot >= had {
                // The free slot, which shows a send that was added there.
                let slot = had.min(has);
                let what = u8::try_from(slot).ok().map(What::Send);
                // One that was there before has only moved, and the free slot with it.
                let moved = what.and_then(|w| w.after(now, was)).is_some();
                view.slot = if moved { has } else { slot };
                return true;
            }
            let what = u8::try_from(view.slot).ok().map(What::Send);
            let after = what.and_then(|w| w.after(was, now)?.slot());
            view.slot = after.unwrap_or(view.slot);
            after.is_some()
        });
        self.target = self.target.filter(|&t| self.open.iter().any(|v| v.id == t));
    }
    #[cfg(test)]
    pub fn any(&self) -> bool {
        !self.open.is_empty()
    }
    pub fn holding(&self) -> bool {
        self.held
    }
    /// What a drag in one of them moved is gone. The control does not set it
    /// again.
    pub fn overtake(&mut self) {
        self.spent |= self.held;
        self.main.spent |= self.main.held;
    }
    /// A button went down on a send in the main window, where its pan is this.
    /// Returns false if what it moved is gone.
    pub fn grip(&mut self, holds: bool, pan: Option<Pan>) -> bool {
        if !self.main.spent && holds && !self.main.refused {
            self.main.held = true;
            self.main.origin = self.main.origin.or(pan);
        }
        !self.main.spent
    }
    /// Escape came while a button was down there. A send that was only just taken
    /// hold of is not held after that either.
    pub fn give_up(&mut self, given: tools::GivenUp) {
        self.main.spent |= given.old;
        self.main.refused = given.new;
    }
    /// What the main window held is gone, though the button is still down.
    pub fn gone(&self) -> bool {
        self.main.held && self.main.spent
    }
    /// Whether Escape came after the press of this frame, which holds nothing then.
    pub fn refuses(&self) -> bool {
        self.main.refused
    }
    /// At the end of a frame. Once the main window has `let_go` it holds nothing any
    /// more. A button that Escape followed stays without effect until it is up.
    pub fn end_frame(&mut self, let_go: bool) {
        let refused = std::mem::take(&mut self.main.refused);
        if let_go {
            self.main = Grip::default();
        }
        self.main.spent |= refused;
    }
}

/// What was asked for in a Send window.
enum Wish {
    Track(usize),
    Slot(usize),
    Target,
    Link(Link),
    Do(Ask),
}
struct Look<'a> {
    doc: &'a Session,
    view: View,
    /// As it is heard at this moment.
    track: &'a Track,
    paths: &'a paths::Names,
    link: Link,
    origin: Option<Pan>,
    target: bool,
    /// Armed tracks are being recorded.
    taking: bool,
}
impl Look<'_> {
    /// Also notes the controls that a button is down on.
    fn show(&self, ui: &mut egui::Ui, all: Rect, touched: &mut Vec<What>) -> Option<Wish> {
        let slot = self.view.slot;
        let sends = &self.track.routing.sends;
        let now = sends.get(slot).map(groups::resting);
        let at = |x: f32, y: f32, wide: f32, high: f32| {
            Rect::from_min_size(all.min + vec2(x, y), vec2(wide, high))
        };
        ui.painter().rect_filled(all, 0., BAR);
        ui.painter().rect_filled(
            Rect::from_min_size(all.min, vec2(all.width(), HEADER)),
            0.,
            SHADE,
        );
        let mut wish = None;
        let press = tracks::field(ui, at(7., 6., 130., 17.), "Track", &self.track.name, true);
        window::choices(&press, |ui| {
            for n in self.doc.rows() {
                let t = &self.doc.tracks[n];
                let silent = matches!(
                    t.kind(),
                    brotools_engine::Kind::Folder
                        | brotools_engine::Kind::Vca
                        | brotools_engine::Kind::Master
                );
                if silent {
                    continue;
                }
                if ui.selectable_label(n == self.view.track, &t.name).clicked() {
                    wish = Some(Wish::Track(n));
                }
            }
        });
        let letter = tracks::letter(slot);
        let press = tracks::field(ui, at(141., 6., 34., 17.), "Send View", &letter, true);
        window::choices(&press, |ui| {
            for n in 0..=sends.len() {
                let name = sends.get(n).map_or("no send", |s| s.bus.as_str());
                let line = format!("{}   {name}", tracks::letter(n));
                if ui.selectable_label(n == slot, line).clicked() {
                    wish = Some(Wish::Slot(n));
                }
            }
        });
        let place = at(212., 6., 17., 17.);
        let help = "Target: the next send opens in this window";
        if key(ui, place, Key::new("Target", help).lit(self.target, PICKED)).clicked() {
            wish = Some(Wish::Target);
        }
        let ink = if self.target { C::WHITE } else { LABEL };
        icons::mark(ui, place, "plugin-target", ink);
        let bus = now.as_ref().map_or("no send", |s| s.bus.as_str());
        let press = tracks::field(
            ui,
            at(7., 26., 168., 17.),
            "Output Path",
            bus,
            now.is_some(),
        );
        window::choices(&press, |ui| {
            if let Some(ask) = path_menu(ui, self.track, slot, now.as_ref(), self.paths) {
                wish = Some(Wish::Do(ask));
            }
        });
        ui.add_enabled_ui(!self.taking, |ui| {
            if let Some(ask) = tracks::automated(ui, at(7., 46., 96., 17.), self.track, None) {
                wish = Some(Wish::Do(ask));
            }
        });
        let part = Part::Send(slot);
        let on = self.track.is_safe(part);
        let help = "Automation Safe: no mode writes the level, the pan or the mute of this send";
        let safe = Key::new("Automation Safe", help).lit(on, RED);
        let usable = now.is_some() && !self.taking;
        if plate(ui, at(107., 46., 32., 17.), safe.enabled(usable), "Safe").clicked() {
            wish = Some(Wish::Do(Ask::Safe(part, !on)));
        }
        let Some(now) = now else {
            let middle = pos2(all.center().x, all.top() + 200.);
            let line = "Choose a path above";
            text(ui, middle, Align2::CENTER_CENTER, 11., LABEL, line);
            return wish;
        };
        let follows = now.pan.is_none();
        let help = "Follow Main Pan: the pan of the track counts. \
            Switching it on removes the pan automation of this send. \
            A pre-fader send leaves both sides in place then.";
        let main = Key::new("Follow Main Pan", help).lit(follows, PICKED);
        if plate(ui, at(205., 26., 24., 17.), main, "FMP").clicked() {
            let pan = self.track.pan.unwrap_or(routes::wide(self.doc.pan_depth));
            // Its level goes by the session and not by what is heard now.
            let own = &self.doc.tracks[self.view.track].routing.sends[slot];
            let next = BusSend {
                pan: follows.then_some(pan),
                pan_points: Default::default(),
                ..groups::resting(own)
            };
            let wire = mix::Wire::Change(usize::MAX, slot, next);
            wish = Some(Wish::Do(Ask::Wire(wire)));
        }
        let both = !follows && placed(&now, self.track).right.is_some();
        for (x, name, help, on, next) in [
            (
                190.,
                "Link",
                "Link: both sides move together",
                self.link.on,
                Link {
                    on: !self.link.on,
                    ..self.link
                },
            ),
            (
                212.,
                "Inverse Pan",
                "Inverse: linked sides move as mirror images",
                self.link.inverse,
                Link {
                    inverse: !self.link.inverse,
                    ..self.link
                },
            ),
        ] {
            let place = at(x, 46., 17., 17.);
            let usable = both && (name == "Link" || self.link.on);
            let face = Key::new(name, help).lit(on && usable, PICKED);
            if key(ui, place, face.enabled(usable)).clicked() {
                wish = Some(Wish::Link(next));
            }
            let ink = match (usable, on) {
                (false, _) => LABEL.gamma_multiply(0.45),
                (true, true) => C::WHITE,
                (true, false) => LABEL,
            };
            let art = if name == "Link" {
                "pan-link"
            } else {
                "pan-inverse"
            };
            icons::mark(ui, place, art, ink);
        }
        let controls = Controls {
            track: self.track,
            slot,
            now: &now,
            link: Some(self.link),
            origin: self.origin,
        };
        let side = |x: f32| (at(x + 4., 78., 40., 40.), Some(at(x, 122., 48., 16.)));
        let places = Places {
            fader: at(156., 74., 50., 278.),
            level: Some(at(35., 200., 60., 17.)),
            mute: at(41., 156., 48., 22.),
            pre: (at(179., 26., 24., 17.), "Pre"),
            knob: side(41.),
            knobs: [side(12.), side(70.)],
        };
        let moved = controls.show(ui, &places, touched);
        let below = all.min + vec2(65., 226.);
        text(ui, below, Align2::CENTER_CENTER, 10., LABEL, "dB");
        wish.or(moved.map(Wish::Do))
    }
}
/// The pan that a send goes by.
fn placed(send: &BusSend, track: &Track) -> Pan {
    send.pan.or(track.pan).unwrap_or(Pan {
        left: track.balance,
        right: None,
        center: 0.,
    })
}
/// Where the controls of a send stand. The number below a knob and the level can
/// be left out.
struct Places {
    fader: Rect,
    level: Option<Rect>,
    mute: Rect,
    pre: (Rect, &'static str),
    /// The only knob, or the left and the right one.
    knob: (Rect, Option<Rect>),
    knobs: [(Rect, Option<Rect>); 2],
}
/// The controls of a send, in whatever window they are.
struct Controls<'a> {
    /// As it is heard at this moment.
    track: &'a Track,
    slot: usize,
    now: &'a BusSend,
    link: Option<Link>,
    /// Where the pan stood when the button went down.
    origin: Option<Pan>,
}
impl Controls<'_> {
    /// Also notes the controls that a button is down on.
    fn show(&self, ui: &mut egui::Ui, places: &Places, touched: &mut Vec<What>) -> Option<Ask> {
        let (now, slot) = (self.now, self.slot);
        let mut ask = None;
        let mut view = None;
        let mut show = |response: &egui::Response, kind: fn(u8) -> What| {
            if let Ok(n) = u8::try_from(slot) {
                view = tracks::reveal_control(response, self.track, kind(n)).or(view.take());
            }
        };
        let pre = Key::new("Pre-fader", "Ahead of the fader and the mute of the track");
        let (place, word) = places.pre;
        if plate(ui, place, pre.lit(now.pre_fader, BLUE), word).clicked() {
            let next = BusSend {
                pre_fader: !now.pre_fader,
                ..now.clone()
            };
            ask = Some(Ask::Send(slot, next));
        }
        let follows = now.pan.is_none();
        let shown = placed(now, self.track);
        let mut next = now.clone();
        let mut pan = shown;
        // What cannot be moved here still shows where it is.
        ui.add_enabled_ui(!follows, |ui| {
            tracks::numbers(ui);
            let sides = [
                (PanSide::Left, Some(&mut pan.left)),
                (PanSide::Right, pan.right.as_mut()),
            ];
            let alone = shown.right.is_none();
            for ((side, value), place) in sides.into_iter().zip(places.knobs) {
                let Some(value) = value else { continue };
                let (knob, field) = if alone { places.knob } else { place };
                let name = match (alone, side) {
                    (true, _) => "Pan",
                    (_, PanSide::Left) => "Left pan",
                    (_, PanSide::Right) => "Right pan",
                };
                let mut held = mix::dial(ui, knob, name, value);
                let what: fn(u8) -> What = match side {
                    PanSide::Left => |n| What::SendPan(n, PanSide::Left),
                    PanSide::Right => |n| What::SendPan(n, PanSide::Right),
                };
                if let Some(r) = ui.ctx().read_response(ui.id().with(name)) {
                    show(&r, what);
                }
                if let Some(field) = field {
                    let typed = ui.put(field, tracks::pan_field(value));
                    held |= typed.is_pointer_button_down_on();
                    show(&typed, what);
                }
                if held && !mix::view_keys(ui) {
                    self.touch_pan(side, touched);
                }
            }
        });
        if pan != shown {
            let both = !follows && shown.right.is_some();
            let link = self.link.filter(|_| both).unwrap_or_default();
            link.join(self.origin.unwrap_or(shown), shown, &mut pan);
            next.pan = Some(pan);
        }
        let mute = Key::new("Mute send", "Mute").lit(now.mute, ORANGE);
        let button = plate(ui, places.mute, mute, "M");
        show(&button, What::SendMute);
        if button.clicked()
            && !start::exact(
                window::click_keys(&button),
                egui::Modifiers::COMMAND | start::START,
            )
        {
            let slots = slot..slot + 1;
            let (every, on) = (false, !now.mute);
            ask = Some(Ask::MuteSends { slots, every, on });
        }
        ui.scope(|ui| {
            tracks::numbers(ui);
            let typed = places
                .level
                .map(|at| ui.put(at, mix::decibel_field(&mut next.gain)));
            if let Some(r) = &typed {
                show(r, What::Send);
            }
            let typed = typed.is_some_and(|t| t.is_pointer_button_down_on());
            let held = mix::fader(
                ui,
                places.fader,
                &mut next.gain,
                self.track.props.automation.trim,
            );
            if let Some(r) = ui.ctx().read_response(ui.id().with("fader")) {
                show(&r, What::Send);
            }
            if (held || typed)
                && !mix::view_keys(ui)
                && let Ok(slot) = u8::try_from(slot)
            {
                touched.push(What::Send(slot));
            }
        });
        view.or(ask)
            .or((next != *now).then_some(Ask::Send(slot, next)))
    }
    /// A linked side is held along with the one under the mouse.
    fn touch_pan(&self, side: PanSide, touched: &mut Vec<What>) {
        let Ok(slot) = u8::try_from(self.slot) else {
            return;
        };
        touched.push(What::SendPan(slot, side));
        if self.link.is_some_and(|l| l.on) {
            let other = match side {
                PanSide::Left => PanSide::Right,
                PanSide::Right => PanSide::Left,
            };
            touched.push(What::SendPan(slot, other));
        }
    }
}
/// Where a send can go, or a new one in a slot that is free.
pub(super) fn path_menu(
    ui: &mut egui::Ui,
    track: &Track,
    slot: usize,
    now: Option<&BusSend>,
    paths: &paths::Names,
) -> Option<Ask> {
    let mut ask = None;
    // The master takes no sends.
    let chosen = paths.menu(ui, track, now.map(|s| Some(s.bus.as_str())), false);
    let track = paths.track_menu(ui, track, now.map(|s| s.bus.as_str()));
    if let Some(bus) = chosen.flatten().or(track) {
        ask = Some(match now {
            Some(now) => Ask::Send(slot, BusSend { bus, ..now.clone() }),
            None => Ask::Wire(mix::Wire::Send(usize::MAX, bus)),
        });
    }
    ui.separator();
    if now.is_some() {
        if ui.button("no send").clicked() {
            ask = Some(Ask::Wire(mix::Wire::Unsend(usize::MAX, slot)));
            ui.close();
        }
    } else if ui.button("New auxiliary").clicked() {
        ask = Some(Ask::Wire(mix::Wire::Bus(usize::MAX)));
        ui.close();
    }
    if ui.button("New Track…").clicked() {
        ask = Some(Ask::Wire(mix::Wire::NewAux(
            usize::MAX,
            now.map(|_| slot),
            None,
        )));
        ui.close();
    }
    ask
}

impl Studio {
    /// Every open Send window. Returns a key pressed in one of them.
    pub(super) fn send_windows(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        let ids = self.sends.open.iter().map(|v| v.id).collect::<Vec<_>>();
        let (mut pressed, mut down) = (None, false);
        for id in ids {
            // An answer to one of them may have moved or closed others.
            let view = self.sends.open.iter().find(|v| v.id == id).copied();
            if let Some(view) = view {
                let (held, key) = self.send_window(ctx, free, view);
                down |= held;
                pressed = pressed.or(key);
            }
        }
        self.sends.held = down;
        if !down {
            (self.sends.spent, self.sends.origin) = (false, None);
        }
        // Escape came after the button went down.
        self.sends.spent |= std::mem::take(&mut self.sends.refused);
        pressed
    }
    /// Returns whether a button is down in it.
    fn send_window(
        &mut self,
        ctx: &egui::Context,
        free: bool,
        mut view: View,
    ) -> (bool, Option<Action>) {
        let hand = Hand::Send(view.id);
        let Some(doc) = self.doc.as_ref().filter(|d| view.track < d.tracks.len()) else {
            self.sends.close(view.id);
            return (false, None);
        };
        // The slot after the last send takes a new one.
        view.slot = view.slot.min(doc.tracks[view.track].routing.sends.len());
        let track = self.riding.shown(doc, view.track, self.cursor);
        let sent = track.routing.sends.get(view.slot);
        let mark = track.props.mark.id().zip(sent.and_then(|s| s.mark.id()));
        let whose = (mark, mark.is_none().then_some((view.track, view.slot)));
        let link = mark.and_then(|m| self.sends.links.get(&m)).copied();
        let look = Look {
            doc,
            view,
            track: &track,
            paths: &paths::Names::of(doc),
            link: link.unwrap_or_default(),
            origin: self.sends.origin,
            target: self.sends.target == Some(view.id),
            taking: self.tape.live.is_some(),
        };
        let own = track.routing.sends.get(view.slot).map(groups::resting);
        let origin = own.and_then(|s| s.pan);
        let title = format!("{} · Send {}", track.name, tracks::letter(view.slot));
        let shell = window::Shell {
            id: egui::Id::new("send").with(view.id),
            title: &title,
            size: SIZE,
            least: SIZE,
        };
        let spent = self.sends.spent;
        let (mut wish, mut touched) = (None, Vec::new());
        let (mut down, mut alt) = (false, false);
        let mut given = tools::GivenUp::default();
        let mut released = false;
        let mut area = Rect::NOTHING;
        let (stays, key) = window::show(ctx, &shell, |ui| {
            down = !tools::let_go(ui.ctx());
            given = tools::gives_up(ui.ctx());
            (alt, released) = ui.input(|i| (i.modifiers.alt, i.pointer.any_released()));
            // Another drag may begin in the frame in which that one ends.
            if spent && down {
                ui.ctx().stop_dragging();
            }
            (area, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
            // An open menu or a button that is down belongs to this send alone.
            ui.push_id(whose, |ui| {
                ui.add_enabled_ui(free, |ui| wish = look.show(ui, area, &mut touched))
            });
        });
        #[cfg(test)]
        {
            self.sends.area = Some(area);
        }
        if down && self.sends.origin.is_none() {
            self.sends.origin = origin;
        }
        // A button that Escape followed holds nothing. What was clicked before counts.
        self.sends.refused |= given.new;
        if given.new {
            touched.clear();
        }
        if given.old && (down || released) {
            // Escape came first, also when the button is up again by now.
            self.give_up_send();
            self.sends.spent = true;
        } else if free && !(spent && down) {
            let last = std::mem::replace(&mut self.riding.hand, hand);
            let old = self.riding.isolated;
            self.riding.isolated = start::exact(start::pressed_with(ctx), start::START);
            for what in touched {
                self.touch(view.track, what);
            }
            if let Some(wish) = wish {
                self.grant_send(view, mark, wish);
            }
            self.riding.hand = last;
            self.riding.isolated = old;
        }
        if !stays {
            match alt {
                // Alt-click on the close box closes them all.
                true => self.sends.open.clear(),
                false => self.sends.close(view.id),
            }
        }
        // After Escape or an undo no hand is on it, though the button is still down.
        if !(stays && down && free) || self.sends.spent {
            self.let_go(|h, _| h == hand);
        }
        if !stays && alt {
            self.let_go(|h, _| matches!(h, Hand::Send(_)));
        }
        (stays && down && free, key)
    }
    fn grant_send(&mut self, view: View, mark: Option<Whose>, wish: Wish) {
        let (track, slot) = match wish {
            Wish::Do(ask) => return self.answer(view.track, ask),
            Wish::Target => {
                let on = self.sends.target != Some(view.id);
                self.sends.target = on.then_some(view.id);
                return;
            }
            Wish::Link(link) => {
                if let Some(mark) = mark {
                    self.sends.links.insert(mark, link);
                }
                return;
            }
            Wish::Track(track) => {
                let there = self.doc.as_ref().and_then(|d| d.tracks.get(track));
                let sends = there.map_or(0, |t| t.routing.sends.len());
                (track, view.slot.min(sends))
            }
            Wish::Slot(slot) => (view.track, slot),
        };
        // One window for each send.
        let there = |v: &View| v.id != view.id && (v.track, v.slot) == (track, slot);
        if let Some(other) = self.sends.open.iter().find(|v| there(v)).map(|v| v.id) {
            self.sends.close(other);
        }
        if let Some(own) = self.sends.open.iter_mut().find(|v| v.id == view.id) {
            (own.track, own.slot) = (track, slot);
        }
    }
}

#[cfg(test)]
#[path = "sends_tests.rs"]
mod tests;
