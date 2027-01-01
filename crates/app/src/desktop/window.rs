//! The shell of every window that stays open beside the main one, and the
//! controls their layouts share.
use super::*;
use skin::*;
use std::collections::{HashMap, HashSet};

pub(super) struct Shell<'a> {
    pub id: egui::Id,
    pub title: &'a str,
    pub size: egui::Vec2,
    pub least: egui::Vec2,
}

/// The floating windows, by what was asked for in the last picture and in this one.
#[derive(Clone, Default)]
struct Floating {
    /// They are hidden: these, until one is opened that is none of them.
    hides: bool,
    known: HashSet<egui::Id>,
    asked: HashSet<egui::Id>,
    /// Where each is, with the size that it asked for.
    places: HashMap<egui::Id, (egui::Vec2, egui::Pos2, egui::Vec2)>,
    /// The same as they were hidden, to open there again.
    kept: HashMap<egui::Id, (egui::Vec2, egui::Pos2, egui::Vec2)>,
}
fn floating<T>(ctx: &egui::Context, with: impl FnOnce(&mut Floating) -> T) -> T {
    let id = egui::Id::new("floating windows");
    ctx.data_mut(|d| with(d.get_temp_mut_or_default(id)))
}
/// Before the windows of a picture. They show again if a command asked for one of them.
/// Returns whether they are hidden.
pub(super) fn begin(ctx: &egui::Context, asked_for: bool) -> bool {
    floating(ctx, |f| {
        f.hides &= !asked_for;
        let asked = std::mem::take(&mut f.asked);
        match f.hides {
            // One that was closed meanwhile shows when it is opened again.
            true => f.known.retain(|id| asked.contains(id)),
            false => f.known = asked,
        }
        f.hides &= !f.known.is_empty();
        f.hides
    })
}
pub(super) fn hides(ctx: &egui::Context) -> bool {
    floating(ctx, |f| f.hides)
}
pub(super) fn any_floats(ctx: &egui::Context) -> bool {
    floating(ctx, |f| !f.known.is_empty())
}
/// Hides all floating windows, or shows them again.
pub(super) fn turn_floats(ctx: &egui::Context) {
    floating(ctx, |f| {
        f.hides = !f.hides && !f.known.is_empty();
        if f.hides {
            f.kept = f.places.clone();
        }
    });
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}
/// The keys for that, in every window.
pub(super) fn float_keys(ctx: &egui::Context) -> bool {
    use egui::{Key, Modifiers};
    let held = Modifiers::COMMAND | Modifiers::ALT | start::START;
    let mut first = false;
    let mut any = false;
    ctx.input_mut(|i| {
        i.events.retain(|event| match event {
            egui::Event::Key {
                key: Key::W,
                pressed: true,
                repeat,
                modifiers,
                ..
            } if start::exact(*modifiers, held) => {
                any = true;
                first |= !repeat;
                false
            }
            _ => true,
        });
    });
    if first {
        turn_floats(ctx);
    }
    any
}
/// A floating window on its place, or none while they are hidden.
pub(super) fn placed(
    ctx: &egui::Context,
    id: egui::Id,
    size: egui::Vec2,
    builder: egui::ViewportBuilder,
) -> Option<egui::ViewportBuilder> {
    floating(ctx, |f| {
        f.asked.insert(id);
        if f.hides && f.known.contains(&id) {
            return None;
        }
        f.hides = false;
        let Some((asked, at, inner)) = f.kept.get(&id) else {
            return Some(builder);
        };
        let builder = builder.with_position(*at);
        Some(match *asked == size {
            true => builder.with_inner_size(*inner),
            false => builder,
        })
    })
}
/// Where a floating window is, with the size that it asked for ahead and the one it has
/// behind.
type Placed = (egui::Vec2, egui::Pos2, egui::Vec2);
pub(super) fn place_of(ctx: &egui::Context, id: egui::Id) -> Option<Placed> {
    floating(ctx, |f| f.places.get(&id).copied())
}
/// Hides all floating windows, with these, which are about to open.
pub(super) fn conceal(ctx: &egui::Context, open: Vec<egui::Id>) {
    floating(ctx, |f| {
        f.known.extend(&open);
        f.asked.extend(open);
        f.hides = !f.known.is_empty();
    });
}
/// Puts one there, which may be open already. Otherwise it opens there.
pub(super) fn put(ctx: &egui::Context, id: egui::Id, (asked, at, size): Placed) {
    let (at, size) = reachable(ctx, (at, size), vec2(160., 100.));
    let now = floating(ctx, |f| {
        let now = f
            .places
            .get(&id)
            .filter(|_| !f.hides && f.known.contains(&id));
        let same = now.map(|p| p.0 == asked);
        let home = at.or(f.places.get(&id).map(|p| p.1));
        let home = home.unwrap_or(pos2(40., 40.));
        f.kept.insert(id, (asked, home, size));
        same
    });
    if let Some(same) = now {
        put_at(ctx, egui::ViewportId(id), (at, same.then_some(size)));
    }
}
pub(super) fn put_main(ctx: &egui::Context, own: (egui::Pos2, egui::Vec2)) {
    let (at, size) = reachable(ctx, own, vec2(960., 540.));
    put_at(ctx, egui::ViewportId::ROOT, (at, Some(size)));
}
fn put_at(
    ctx: &egui::Context,
    id: egui::ViewportId,
    (at, size): (Option<egui::Pos2>, Option<egui::Vec2>),
) {
    let at = at.map(egui::ViewportCommand::OuterPosition);
    let size = size.map(egui::ViewportCommand::InnerSize);
    for command in at.into_iter().chain(size) {
        ctx.send_viewport_cmd_to(id, command);
    }
}
/// The same on a screen that is there, where its title can be taken hold of, and no larger
/// than that. No place if nothing tells where the screens are.
fn reachable(
    ctx: &egui::Context,
    (at, size): (egui::Pos2, egui::Vec2),
    least: egui::Vec2,
) -> (Option<egui::Pos2>, egui::Vec2) {
    /// How much of a title has to show.
    const GRIP: egui::Vec2 = vec2(80., 24.);
    let scale = ctx.pixels_per_point();
    let screens = start::screens().into_iter().map(|s| s / scale);
    let screens = screens.filter(|s| s.width() >= 1. && s.height() >= 1.);
    let screens = screens.collect::<Vec<_>>();
    let shows = |s: &&Rect| {
        let size = size.clamp(least, s.size().max(least));
        let title = Rect::from_min_size(at, vec2(size.x, GRIP.y));
        let both = s.intersect(title);
        both.width() >= GRIP.x.min(size.x) && both.height() >= GRIP.y / 2. && at.y >= s.top() - 1.
    };
    let own = screens.iter().find(shows);
    let Some(screen) = own.or(screens.first()) else {
        return (None, size.clamp(least, vec2(8_000., 8_000.)));
    };
    let most = screen.size().max(least);
    let at = own.map_or(screen.min + vec2(40., 40.), |_| at);
    (Some(at), size.clamp(least, most))
}
/// From within it, where it is now.
pub(super) fn note_place(ctx: &egui::Context, id: egui::Id, size: egui::Vec2) {
    let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
    if let (Some(outer), Some(inner)) = (outer, inner) {
        floating(ctx, |f| {
            f.places.insert(id, (size, outer.min, inner.size()))
        });
    }
}

/// Show a window of its own, or one inside the main window where the system
/// has no others. Returns whether it stays open and a key meant for the session.
pub(super) fn show(
    ctx: &egui::Context,
    shell: &Shell<'_>,
    mut add: impl FnMut(&mut egui::Ui),
) -> (bool, Option<Action>) {
    let builder = egui::ViewportBuilder::default()
        .with_title(shell.title)
        .with_app_id("brotools")
        .with_inner_size(shell.size)
        .with_min_inner_size(shell.least)
        .with_always_on_top();
    let Some(builder) = placed(ctx, shell.id, shell.size, builder) else {
        return (true, None);
    };
    let id = egui::ViewportId(shell.id);
    ctx.show_viewport_immediate(id, builder, |ctx, class| {
        if class == egui::ViewportClass::Embedded {
            let mut open = true;
            egui::Window::new(shell.title)
                .id(shell.id)
                .open(&mut open)
                .default_size(shell.size)
                .min_size(shell.least)
                .show(ctx, |ui| add(ui));
            return (open, None);
        }
        start::tell_window(ctx);
        note_place(ctx, shell.id, shell.size);
        float_keys(ctx);
        // Help wraps in a narrow window, and is not cut off at its edge.
        let style = ctx.style();
        let room = ctx.content_rect().width() - 24.;
        let narrow = room < style.spacing.tooltip_width;
        if narrow {
            ctx.style_mut(|s| s.spacing.tooltip_width = room.max(60.));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(LIST))
            .show(ctx, |ui| add(ui));
        if narrow {
            ctx.set_style(style);
        }
        keypad::claim(ctx);
        let (typing, place) = (ctx.wants_keyboard_input(), place_key(ctx));
        ctx.input_mut(|i| {
            let key = session_key(i, typing).or(place);
            (!i.viewport().close_requested(), key)
        })
    })
}
/// The keys that every such window has for the session. Letters typed into a
/// field are not commands.
pub(super) fn session_key(i: &mut egui::InputState, typing: bool) -> Option<Action> {
    let key = tape_key(i);
    if key.is_some() || typing {
        return key;
    }
    start::drop_rest(i);
    if live::play_key(i) {
        Some(Action::Play)
    } else {
        let undo = struck(i, egui::Key::Z).filter(|m| m.command);
        undo.map(|held| Action::Undo(held.shift))
    }
}
/// The end of the session, for who does not know where that is.
const END: u64 = u64::MAX;
/// The keys that send the cursor to either end, for every window of its own. Enter
/// belongs to a question, and to what had the keys as it went down.
pub(super) fn place_key(ctx: &egui::Context) -> Option<Action> {
    let asked = ctx.memory(|m| m.top_modal_layer().is_some());
    match asked || keypad::had_focus(ctx) {
        true => None,
        false => ctx.input(place_struck),
    }
}
fn place_struck(i: &egui::InputState) -> Option<Action> {
    let enter = struck(i, egui::Key::Enter);
    if presses(i, egui::Key::Enter) > 0 {
        Some(Action::Seek(0))
    } else if enter.is_some_and(|m| start::exact(m, egui::Modifiers::COMMAND)) {
        Some(Action::Seek(END))
    } else {
        (presses(i, egui::Key::Home) > 0).then_some(Action::Home)
    }
}
/// The keys for recording, which every window of its own hears, also while
/// something is typed.
pub(super) fn tape_key(i: &mut egui::InputState) -> Option<Action> {
    if live::cancel_key(i) {
        Some(Action::Cancel)
    } else if let Some(records) = live::online_key(i) {
        Some(Action::Online(records))
    } else if live::pause_key(i) {
        // Before the windows look for Space, whatever is held with it.
        Some(Action::Pause)
    } else if live::record_key(i) {
        Some(Action::Record)
    } else {
        (presses(i, egui::Key::F11) > 0).then_some(Action::Wait)
    }
}
impl Studio {
    /// Does what a key asks for. `free` is false while a dialog or a recording
    /// holds the session. Returns whether the key stops a recording then.
    pub(super) fn window_key(&mut self, key: Action, free: bool) -> bool {
        // Only F11 asks for that here.
        if matches!(key, Action::Wait) && !self.preferences.usual.f11 {
            return false;
        }
        if self.refuse_take(&key) {
            return false;
        }
        let key = match key {
            Action::Online(records) => {
                if free {
                    self.go_online(records);
                }
                return false;
            }
            Action::Seek(END) => Action::Seek(self.end),
            key => key,
        };
        let live = self.tape.live.is_some();
        // Cancel works even while a dialog holds the session.
        if free || live && matches!(key, Action::Record) || matches!(key, Action::Cancel) {
            self.action(key);
            return false;
        }
        matches!(key, Action::Play | Action::Record)
    }
}
/// Space counts once while it is held down, in every window and dialog, also
/// for a button that has the focus, which egui presses with every repeat. A
/// field gets its blanks as text and keeps them all. Enter goes on repeating,
/// as Step Input walks with it, until a button has the focus or Tab moves it.
/// From then on it has to go down again.
pub(super) fn space_once(ctx: &egui::Context) {
    use egui::{Event, Key};
    let drop = |ctx: &egui::Context| {
        let id = egui::Id::new("enter is spent").with(ctx.viewport_id());
        let mut spent = ctx.data(|d| d.get_temp(id)).unwrap_or(false);
        let focused = ctx.memory(|m| m.focused());
        let button = focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_none());
        ctx.input_mut(|i| {
            // The next button gets the focus later in this pass or in the next.
            let tab = |e: &Event| {
                matches!(
                    e,
                    Event::Key {
                        key: Key::Tab,
                        pressed: true,
                        ..
                    }
                )
            };
            let ends = button || i.events.iter().any(tab);
            spent |= ends;
            i.events.retain(|e| match e {
                Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat,
                    ..
                } => {
                    spent &= *repeat || ends;
                    !(*repeat && spent)
                }
                Event::Key {
                    key: Key::Space,
                    pressed: true,
                    repeat,
                    ..
                } => !repeat,
                _ => true,
            });
        });
        ctx.data_mut(|d| d.insert_temp(id, spent));
    };
    ctx.on_begin_pass("space once", std::sync::Arc::new(drop));
}
fn modal_id() -> egui::Id {
    egui::Id::new("something modal was open")
}
/// Notes in every window whether anything modal was drawn in its last pass, so
/// that a new dialog needs nothing of its own for it.
pub(super) fn note_modals(ctx: &egui::Context) {
    let note = |ctx: &egui::Context| {
        if ctx.memory(|m| m.top_modal_layer().is_some()) {
            ctx.data_mut(|d| d.insert_temp(modal_id(), true));
        }
    };
    ctx.on_begin_pass("modals", std::sync::Arc::new(note));
}
/// Keeps a list that opens from a dialog above it. A click that goes down and up in
/// one pass raises both, and then the one that was seen first in the program would
/// stay below.
pub(super) fn lists_first(ctx: &egui::Context) {
    let raise = |ctx: &egui::Context| {
        ctx.memory_mut(|m| {
            let Some(dialog) = m.top_modal_layer() else {
                return;
            };
            let areas = m.areas_mut();
            if !areas.visible_last_frame(&dialog) {
                return;
            }
            let new = |l: &egui::LayerId| l.order == dialog.order && !areas.visible_last_frame(l);
            let new = areas.visible_layer_ids().into_iter().filter(new);
            for list in new.collect::<Vec<_>>() {
                areas.set_sublayer(dialog, list);
            }
        });
    };
    ctx.on_end_pass("lists first", std::sync::Arc::new(raise));
}
/// Whether there was one in any window since this was last asked.
pub(super) fn modal_shown(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(modal_id()))
        .is_some()
}
/// Space as it goes down, or as it repeats, which egui itself tells.
#[cfg(test)]
pub(super) fn space_event() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}
/// How often a key alone went down in this frame. Holding it adds nothing.
pub(super) fn presses(i: &egui::InputState, key: egui::Key) -> usize {
    let down = |e: &&egui::Event| {
        matches!(e, egui::Event::Key { key: this, pressed: true, repeat: false, modifiers, .. }
            if *this == key && modifiers.is_none())
    };
    i.events.iter().filter(down).count()
}

/// What was held as this key went down. A quick hand has let go of everything
/// by the time the frame is drawn, so the frame's own state would mislead.
pub(super) fn struck(i: &egui::InputState, key: egui::Key) -> Option<egui::Modifiers> {
    i.events.iter().find_map(|event| match event {
        egui::Event::Key {
            key: this,
            pressed: true,
            modifiers,
            ..
        } if *this == key => Some(*modifiers),
        _ => None,
    })
}
/// The same by the window.
pub(super) fn mouse_keys_of(ctx: &egui::Context) -> egui::Modifiers {
    ctx.input(mouse_keys)
}
/// What was held as the left button went down or up in this frame, or else is held now.
pub(super) fn mouse_keys(i: &egui::InputState) -> egui::Modifiers {
    let own = |event: &egui::Event| match event {
        egui::Event::PointerButton {
            button: egui::PointerButton::Primary,
            modifiers,
            ..
        } => Some(*modifiers),
        _ => None,
    };
    i.events.iter().rev().find_map(own).unwrap_or(i.modifiers)
}
/// What was held as this was clicked. The mouse goes by its own button, as the keys
/// can be up again by the time the frame is drawn. A click by the keyboard goes by
/// the frame, whatever the mouse did elsewhere.
pub(super) fn click_keys(press: &egui::Response) -> egui::Modifiers {
    let clicked = press.clicked_by(egui::PointerButton::Primary);
    let own = |event: &egui::Event| match event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        } => Some((*pos, *modifiers)),
        _ => None,
    };
    press.ctx.input(|i| {
        let mut ups = i.events.iter().rev().filter_map(own);
        let last = ups.clone().next();
        let here = ups.find(|up| press.interact_rect.contains(up.0));
        let up = here.or(last).filter(|_| clicked);
        up.map_or(i.modifiers, |up| up.1)
    })
}
/// The choices of a pop-up, which scroll where the window is low.
pub(super) fn choices(press: &egui::Response, add: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::menu(press).show(|ui| scrolled(ui, add));
}
/// Whether a window inside of the main one has the keys: it has just opened, or was clicked
/// last. What pops up, as a menu, changes nothing of that.
pub(super) fn leads(
    ctx: &egui::Context,
    own: Option<egui::LayerId>,
    front: &mut Option<bool>,
) -> bool {
    let at = ctx.input(|i| i.pointer.interact_pos().filter(|_| i.pointer.any_pressed()));
    let over = at.and_then(|at| ctx.layer_id_at(at));
    let over = over.filter(|l| l.order <= egui::Order::Middle);
    if let (Some(over), Some(front)) = (over, front.as_mut()) {
        *front = Some(over) == own;
    }
    *front.get_or_insert(true)
}
/// Content of a pop-up that is never higher than its window.
pub(super) fn scrolled(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let room = (ui.ctx().content_rect().height() - 24.).max(16.);
    egui::ScrollArea::vertical()
        .max_height(room)
        // It grows again with its window.
        .min_scrolled_height(room)
        .show(ui, |ui| {
            // A line of a menu never breaks, however narrow its window is.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            add(ui)
        });
}
/// A lettered button at an exact place.
pub(super) fn plate(ui: &mut egui::Ui, at: Rect, face: Key<'_>, word: &str) -> egui::Response {
    let ink = match (face.enabled && ui.is_enabled(), face.lit) {
        (false, _) => LABEL.gamma_multiply(0.45),
        (_, Some(_)) => C::WHITE,
        _ => C::from_gray(225),
    };
    let touch = key(ui, at, face);
    text(ui, at.center(), Align2::CENTER_CENTER, 10., ink, word);
    touch
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Pos2;

    /// The press and the release of a quick click come in one pass.
    #[test]
    fn a_list_opens_above_a_dialog_that_was_closed_before() {
        let ctx = egui::Context::default();
        prepare(&ctx);
        let mut place = Pos2::ZERO;
        let mut pass = |open: bool, click: Option<Pos2>| {
            let button = |pressed| egui::Event::PointerButton {
                pos: click.unwrap_or_default(),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let moved = click.map(egui::Event::PointerMoved);
            let click = click.map(|_| [button(true), button(false)]);
            let events = moved.into_iter().chain(click.into_iter().flatten());
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 400.))),
                events: events.collect(),
                ..Default::default()
            };
            _ = ctx.run(input, |ctx| {
                if open {
                    egui::Modal::new("dialog".into()).show(ctx, |ui| {
                        let list = egui::ComboBox::from_id_salt("list").selected_text("One");
                        let list = list.show_ui(ui, |ui| _ = ui.button("Two"));
                        place = list.response.rect.center();
                    });
                }
            });
            place
        };
        for _ in 0..2 {
            pass(true, None);
            let at = pass(true, None);
            pass(true, Some(at));
            pass(true, None);
            let order = ctx.memory(|m| {
                let front = |l: &egui::LayerId| l.order == egui::Order::Foreground;
                let areas = m.areas();
                let seen = m
                    .layer_ids()
                    .filter(|l| front(l) && areas.visible_last_frame(l));
                seen.map(|l| Some(l) == m.top_modal_layer())
                    .collect::<Vec<_>>()
            });
            assert_eq!(order, [true, false]);
            pass(true, Some(pos2(590., 390.)));
            pass(false, None);
            pass(false, None);
        }
    }
}
