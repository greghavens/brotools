//! Send windows: the level, the pan and the switches of one send, beside the
//! main window. What is moved in one of them goes the way of every other fader.
use super::*;
use brotools_engine::{Pan, PanSide, Part, Send as BusSend, Track};
use riding::{Hand, What};
use skin::*;
use std::collections::BTreeMap;
use tracks::Ask;
use window::plate;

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
    /// Where the pan stood when the button went down.
    origin: Option<Pan>,
    /// How the two sides of each send go together.
    links: BTreeMap<Whose, Link>,
    #[cfg(test)]
    pub area: Option<Rect>,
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
        *self = Self {
            next,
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
                view.slot = had.min(has);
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
                    brotools_engine::Kind::Folder | brotools_engine::Kind::Vca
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
        let pre = Key::new("Pre-fader", "Ahead of the fader and the mute of the track");
        let pre = pre.lit(now.pre_fader, BLUE);
        if plate(ui, at(179., 26., 24., 17.), pre, "Pre").clicked() {
            let next = BusSend {
                pre_fader: !now.pre_fader,
                ..now.clone()
            };
            wish = Some(Wish::Do(Ask::Send(slot, next)));
        }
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
        let shown = now.pan.or(self.track.pan).unwrap_or(Pan {
            left: self.track.balance,
            right: None,
            center: 0.,
        });
        let both = shown.right.is_some() && !follows;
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
            for (n, (side, value)) in sides.into_iter().enumerate() {
                let Some(value) = value else { continue };
                let x = if alone { 41. } else { 12. + 58. * n as f32 };
                let name = match (alone, side) {
                    (true, _) => "Pan",
                    (_, PanSide::Left) => "Left pan",
                    (_, PanSide::Right) => "Right pan",
                };
                let held = mix::dial(ui, at(x + 4., 78., 40., 40.), name, value);
                let field = at(x, 122., 48., 16.);
                let typed = ui.put(field, tracks::pan_field(value));
                if held || typed.is_pointer_button_down_on() {
                    self.touch_pan(side, touched);
                }
            }
        });
        if pan != shown {
            let link = if both { self.link } else { Link::default() };
            link.join(self.origin.unwrap_or(shown), shown, &mut pan);
            next.pan = Some(pan);
        }
        let mute = Key::new("Mute send", "Mute").lit(now.mute, ORANGE);
        if plate(ui, at(41., 156., 48., 22.), mute, "M").clicked() {
            let slots = slot..slot + 1;
            let (every, on) = (false, !now.mute);
            wish = Some(Wish::Do(Ask::MuteSends { slots, every, on }));
        }
        ui.scope(|ui| {
            tracks::numbers(ui);
            let field = at(35., 200., 60., 17.);
            let typed = ui.put(field, mix::decibel_field(&mut next.gain));
            let held = mix::fader(ui, at(156., 74., 50., 278.), &mut next.gain);
            if (held || typed.is_pointer_button_down_on())
                && let Ok(slot) = u8::try_from(slot)
            {
                touched.push(What::Send(slot));
            }
        });
        let below = all.min + vec2(65., 226.);
        text(ui, below, Align2::CENTER_CENTER, 10., LABEL, "dB");
        if wish.is_none() && next != now {
            wish = Some(Wish::Do(Ask::Send(slot, next)));
        }
        wish
    }
    /// A linked side is held along with the one under the mouse.
    fn touch_pan(&self, side: PanSide, touched: &mut Vec<What>) {
        let Ok(slot) = u8::try_from(self.view.slot) else {
            return;
        };
        touched.push(What::SendPan(slot, side));
        if self.link.on {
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
    if let Some(Some(bus)) = chosen {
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
        let (mut down, mut escapes, mut alt) = (false, false, false);
        let mut released = false;
        let mut area = Rect::NOTHING;
        let (stays, key) = window::show(ctx, &shell, |ui| {
            down = !tools::let_go(ui.ctx());
            escapes = tools::gives_up(ui.ctx());
            (alt, released) = ui.input(|i| (i.modifiers.alt, i.pointer.any_released()));
            if spent {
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
        if escapes && (down || released) {
            // Escape came first, also when the button is up again by now.
            self.give_up_send();
            self.sends.spent = true;
        } else if free && !(spent && down) {
            let last = std::mem::replace(&mut self.riding.hand, hand);
            for what in touched {
                self.touch(view.track, what);
            }
            if let Some(wish) = wish {
                self.grant_send(view, mark, wish);
            }
            self.riding.hand = last;
        }
        if !stays {
            match alt {
                // Alt-click on the close box closes them all.
                true => self.sends.open.clear(),
                false => self.sends.close(view.id),
            }
        }
        if !(stays && down && free) {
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
