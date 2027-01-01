//! The numeric keypad: transport and record functions, and memory locations.
//!
//! Every window hands over the keys of the keypad that were pressed in it, and
//! `run_pads` does them once a frame. A field that is written in keeps them,
//! and Step Input comes first.
use super::*;
use brotools_surface::Button;
use egui::Key;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pad {
    Digit(u8),
    Point,
    Enter,
    /// These count only behind its point.
    Plus,
    Minus,
    Star,
    Slash,
}
/// What the keys mean, as `start` places them.
const PADS: [(Key, Pad); 12] = [
    (Key::F20, Pad::Digit(0)),
    (Key::F21, Pad::Digit(1)),
    (Key::F22, Pad::Digit(2)),
    (Key::F23, Pad::Digit(3)),
    (Key::F24, Pad::Digit(4)),
    (Key::F25, Pad::Digit(5)),
    (Key::F26, Pad::Digit(6)),
    (Key::F27, Pad::Digit(7)),
    (Key::F28, Pad::Digit(8)),
    (Key::F29, Pad::Digit(9)),
    (Key::F30, Pad::Point),
    (Key::F31, Pad::Enter),
];
/// The others, which are commands as long as no number waits for them.
const SIGNS: [(Key, Pad); 4] = [
    (Key::Plus, Pad::Plus),
    (Key::F32, Pad::Minus),
    (Key::F17, Pad::Star),
    (Key::F18, Pad::Slash),
];
/// What the next key belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Way {
    #[default]
    Idle,
    /// The number of a location, without a point ahead of it.
    Digits,
    Point,
    /// The same with a point.
    Number,
    /// From one location to the next.
    Walk,
}
impl Way {
    /// Whether this sign goes on with it.
    fn takes(self, pad: Pad) -> bool {
        match pad {
            Pad::Plus | Pad::Minus => matches!(self, Self::Point | Self::Number | Self::Walk),
            Pad::Star | Pad::Slash => matches!(self, Self::Point | Self::Number),
            _ => true,
        }
    }
    /// Behind this key. A second point ends it if a location was `recalled` before.
    fn after(self, pad: Pad, mode: Mode, recalled: bool) -> Self {
        match (self, pad) {
            (Self::Point | Self::Number, Pad::Digit(_)) => Self::Number,
            (_, Pad::Digit(_)) if mode == Mode::Classic => Self::Digits,
            (Self::Idle | Self::Walk, Pad::Point) => Self::Point,
            (Self::Point, Pad::Point) if !recalled => Self::Point,
            (own, Pad::Plus | Pad::Minus) if own.takes(pad) => Self::Walk,
            _ => Self::Idle,
        }
    }
}
const DIGITS: [Key; 10] = [
    Key::Num0,
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];
/// Numeric Keypad Mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    Classic,
    #[default]
    Transport,
    Shuttle,
}
impl Mode {
    pub const ALL: [(Self, &str); 3] = [
        (Self::Classic, "classic"),
        (Self::Transport, "transport"),
        (Self::Shuttle, "shuttle"),
    ];
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Choices {
    pub mode: Mode,
    /// Enter plays and 0 stops.
    pub apart: bool,
    pub lock_percent: u16,
}
impl Default for Choices {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            apart: false,
            lock_percent: 800,
        }
    }
}
#[derive(Default)]
pub(super) struct Keypad {
    pub choices: Choices,
    shuttle: Option<(f64, bool)>,
    /// The number of a location as far as it is typed, and when that was.
    typed: Option<(String, f64)>,
    /// What the keys so far have begun.
    way: Way,
    /// Plus and Minus were the last, and go on from there.
    walks: Option<f64>,
    /// A dialog was open as this frame began, or as the key at hand went down.
    /// What answers it is not for us, and it holds back a recording until the next
    /// frame. So was a take, which can land before its keys are heard.
    held: Held,
}
impl Keypad {
    /// Its point was pressed, and no digit since.
    pub fn pointed(&self, now: f64) -> bool {
        let open = self.typed.as_ref().filter(|t| now - t.1 <= REST);
        open.is_some_and(|t| t.0.is_empty())
    }
    fn way_at(&self, now: f64) -> Way {
        let typed = self.typed.as_ref().map(|t| t.1);
        let waits = typed.or(self.walks).is_some_and(|at| now - at <= REST);
        if waits { self.way } else { Way::Idle }
    }
    pub fn point_done(&mut self) {
        self.typed = None;
    }
}
/// How long a number waits for its next key.
const REST: f64 = 2.;

/// The key of the keypad that went down here. With Num Lock off the keys are
/// arrows and the like, and stay that.
fn pad(event: &egui::Event) -> Option<(Pad, bool)> {
    let egui::Event::Key {
        key,
        physical_key: Some(place),
        pressed: true,
        repeat,
        modifiers,
    } = event
    else {
        return None;
    };
    let pad = PADS.iter().find(|p| p.0 == *place)?.1;
    let means = match pad {
        Pad::Digit(n) => *key == DIGITS[usize::from(n)],
        // Which can be a comma.
        Pad::Point => *key != Key::Delete,
        Pad::Enter => true,
        Pad::Plus | Pad::Minus | Pad::Star | Pad::Slash => false,
    };
    (means && modifiers.is_none()).then_some((pad, *repeat))
}
/// One of the other keys there.
fn sign(event: &egui::Event) -> Option<(Pad, bool)> {
    let egui::Event::Key {
        physical_key: Some(place),
        pressed: true,
        repeat,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let pad = SIGNS.iter().find(|p| p.0 == *place)?.1;
    modifiers.is_none().then_some((pad, *repeat))
}
/// Star and Slash, which the window would take for those beside the letters.
pub(super) fn is_sign(place: Option<Key>, modifiers: egui::Modifiers) -> bool {
    modifiers.is_none() && matches!(place, Some(Key::F17 | Key::F18))
}
fn pressed_id() -> egui::Id {
    egui::Id::new("keys of the keypad")
}
/// What a key says to Shuttle Lock.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Stroke {
    /// Whether it came with the Start key, and can begin one.
    Digit(u8, bool),
    Forward,
    Back,
    End,
    /// A key that is held down says nothing new.
    Again,
}
fn lock_id() -> egui::Id {
    egui::Id::new("shuttle lock")
}
fn strokes_id() -> egui::Id {
    egui::Id::new("keys of the shuttle lock")
}
/// What this key says to a lock, or to begin one.
fn stroke(event: &egui::Event, locked: bool) -> Option<Stroke> {
    let egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat,
        modifiers,
    } = event
    else {
        return None;
    };
    let pad = PADS.iter().find(|p| Some(p.0) == *physical_key);
    let start = start::exact(*modifiers, start::START);
    let plain = locked && modifiers.is_none();
    let own = match (pad.map(|p| p.1), key) {
        (Some(Pad::Digit(n)), _) if start || plain => Stroke::Digit(n, start),
        (None, Key::Plus) if plain => Stroke::Forward,
        (None, Key::Minus) if plain => Stroke::Back,
        (None, Key::Space | Key::Escape) if plain => Stroke::End,
        _ => return None,
    };
    Some(if *repeat { Stroke::Again } else { own })
}
/// Takes them out of this window in the order in which they came. No other key of the
/// session has been looked at by then, and whatever is taken here goes nowhere else. Whether
/// a lock really begins shows in this frame, so the keys behind that come again in the next.
fn take_strokes(ctx: &egui::Context) {
    let mut locked = ctx.data(|d| d.get_temp(lock_id())).unwrap_or(false);
    let (mut new, mut later) = (vec![], vec![]);
    let (mut begins, mut guards) = (false, Guards::new(ctx));
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            if begins {
                let key = matches!(e, egui::Event::Key { .. } | egui::Event::Text(_));
                if key {
                    later.push((e.clone(), guards.of(e)));
                }
                return !key;
            }
            let own = stroke(e, locked);
            match own {
                Some(Stroke::Digit(..)) => begins = !locked,
                Some(Stroke::End) => locked = false,
                _ => {}
            }
            new.extend(own);
            own.is_none()
        });
    });
    if !new.is_empty() {
        ctx.data_mut(|d| {
            d.insert_temp(lock_id(), locked);
            d.get_temp_mut_or_default::<Vec<Stroke>>(strokes_id())
                .extend(new);
        });
    }
    if !later.is_empty() {
        let place = unsure_id(ctx);
        ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<Unsure>(place).extend(later);
        });
        ctx.request_repaint();
    }
}
/// Whether there is a lock, for the windows that look for its keys after this.
pub(super) fn tell_lock(ctx: &egui::Context, locked: bool) {
    ctx.data_mut(|d| d.insert_temp(lock_id(), locked));
}
/// Those of all windows since the last time.
pub(super) fn strokes(ctx: &egui::Context) -> Vec<Stroke> {
    let all = ctx.data_mut(|d| d.remove_temp(strokes_id()));
    all.unwrap_or_default()
}
/// What held the session as a key went down.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Held {
    asked: bool,
    took: bool,
}
impl Held {
    fn or(self, other: Self) -> Self {
        Self {
            asked: self.asked || other.asked,
            took: self.took || other.took,
        }
    }
}
fn held_id() -> egui::Id {
    egui::Id::new("what holds the session")
}
/// Keys that went down as something got the focus, with their text. What it is
/// shows once it has been drawn with that, so they come again in the next pass.
type Unsure = Vec<(egui::Event, Held)>;
fn unsure_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new("keys for a new focus").with(ctx.viewport_id())
}
/// Those that come again in this pass, with what held the session as they went
/// down.
fn again_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new("keys that come again").with(ctx.viewport_id())
}
fn focus_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new("focus as the pass began").with(ctx.viewport_id())
}
/// What had the keys as the pass began, and what has them now.
fn focus(ctx: &egui::Context) -> [Option<egui::Id>; 2] {
    // The closures hold the lock, so the places are found first.
    let id = focus_id(ctx);
    let before = ctx.data(|d| d.get_temp(id)).flatten();
    [before, ctx.memory(|m| m.focused())]
}
/// Whether anything has them, or had them as the pass began.
pub(super) fn had_focus(ctx: &egui::Context) -> bool {
    focus(ctx).iter().any(Option::is_some)
}
/// A button has no use for digits. A number that can be dragged is a field from
/// the first time on that it is drawn with the focus.
fn is_field(ctx: &egui::Context, id: egui::Id) -> bool {
    egui::TextEdit::load_state(ctx, id).is_some()
}
/// Whether a field in this window is written in. Ask once it is drawn.
pub(super) fn is_typed_in(ctx: &egui::Context) -> bool {
    let mut all = focus(ctx).into_iter().flatten();
    all.any(|id| is_field(ctx, id))
}
/// Something got the focus in this pass or gets it in the next one, and may be a
/// field.
pub(super) fn is_unsure(ctx: &egui::Context) -> bool {
    let [before, now] = focus(ctx);
    let turns = |e: &egui::Event| {
        let egui::Event::Key { key, pressed, .. } = e else {
            return false;
        };
        let around = [
            Key::Tab,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
        ];
        *pressed && (*key == Key::Tab || now.is_some() && around.contains(key))
    };
    let turns = ctx.input(|i| i.events.iter().any(turns));
    (turns || now.is_some() && now != before) && !is_typed_in(ctx)
}
/// Notes in every window what has the keys as a pass begins. Enter takes them
/// away from a field, and is not meant for anything else.
pub(super) fn note_typing(ctx: &egui::Context) {
    let note = |ctx: &egui::Context| {
        let (id, now) = (focus_id(ctx), ctx.memory(|m| m.focused()));
        let (unsure, again) = (unsure_id(ctx), again_id(ctx));
        let last = ctx.data_mut(|d| {
            d.insert_temp(id, now);
            // Those of a pass that never came to it.
            d.remove_temp::<Unsure>(again);
            let last = d.remove_temp::<Unsure>(unsure)?;
            d.insert_temp(again, last.clone());
            Some(last)
        });
        if let Some(last) = last {
            let events = last.into_iter().map(|e| e.0);
            ctx.input_mut(|i| drop(i.events.splice(0..0, events)));
        }
    };
    ctx.on_begin_pass("typing", std::sync::Arc::new(note));
}
/// Takes out the text that comes with the keys of the keypad, where no field
/// has them. Whatever takes the key after this must not find it typed as well.
pub(super) fn untype(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        let mut after = false;
        i.events.retain(|e| {
            let typed = after && matches!(e, egui::Event::Text(_));
            after = pad(e).is_some();
            !typed
        });
    });
}
/// Takes the keys of the keypad out of this window, for `run_pads`. A key that
/// is held down counts once.
pub(super) fn claim(ctx: &egui::Context) {
    take(ctx, true);
}
/// The same where a dialog is open, which keeps Enter.
pub(super) fn claim_beside_dialog(ctx: &egui::Context) {
    take(ctx, false);
}
/// Command and 4 open and close the Automation window, whatever has the keys.
fn is_automation(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Key {
        key: Key::Num4,
        physical_key: Some(Key::F24),
        pressed: true,
        modifiers,
        ..
    } if start::exact(*modifiers, egui::Modifiers::COMMAND))
}
fn automation_id() -> egui::Id {
    egui::Id::new("the key of the automation window")
}
/// What held the session as each key went down. Those that come again are ahead of
/// all others, in their order.
struct Guards {
    now: Held,
    again: std::iter::Peekable<std::vec::IntoIter<(egui::Event, Held)>>,
}
impl Guards {
    fn new(ctx: &egui::Context) -> Self {
        let again = again_id(ctx);
        let (now, again) = ctx.data(|d| (d.get_temp(held_id()), d.get_temp::<Unsure>(again)));
        Self {
            now: now.unwrap_or_default(),
            again: again.unwrap_or_default().into_iter().peekable(),
        }
    }
    fn of(&mut self, event: &egui::Event) -> Held {
        // Some of them can have been taken by others.
        let mut rest = self.again.clone();
        match rest.find(|e| e.0 == *event) {
            Some((_, held)) => {
                self.again = rest;
                self.now.or(held)
            }
            None => self.now,
        }
    }
}
/// Takes these keys and those of the keypad out of this pass, with the text that
/// follows them, and brings them again in the next one. All of them at once, as
/// they keep their order. To be asked while `is_unsure`.
pub(super) fn wait(ctx: &egui::Context, own: impl Fn(&egui::Event) -> bool) {
    let mut guards = Guards::new(ctx);
    let mut events = vec![];
    ctx.input_mut(|i| {
        let mut after = false;
        i.events.retain(|e| {
            // Enter presses a button, or ends what is typed.
            let key = own(e) || pad(e).is_some_and(|p| p.0 != Pad::Enter);
            let taken = key || after && matches!(e, egui::Event::Text(_));
            after = key;
            if taken {
                events.push((e.clone(), guards.of(e)));
            }
            !taken
        });
    });
    if !events.is_empty() {
        let place = unsure_id(ctx);
        ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<Unsure>(place).extend(events);
        });
        ctx.request_repaint();
    }
}
/// What the keypad has begun, for the windows that take its keys: that, its mode, whether
/// a location was recalled before, and the sign that was taken last.
type Begun = (Way, Mode, bool, Option<Pad>);
fn begun_id() -> egui::Id {
    egui::Id::new("what the keypad has begun")
}
fn shuttle_id() -> egui::Id {
    egui::Id::new("held shuttle digits")
}
fn rate(mask: u16) -> Option<(f64, bool)> {
    let held = |n: u8| mask & (1u16 << n) != 0;
    if held(0) {
        return Some((1., true));
    }
    for (middle, normal, slow) in [(2, 0.25, 0.0625), (5, 1., 0.5), (8, 4., 2.)] {
        let direction = match (held(middle - 1), held(middle + 1)) {
            (true, false) => -1.,
            (false, true) => 1.,
            _ => continue,
        };
        return Some((direction * if held(middle) { slow } else { normal }, false));
    }
    None
}
fn take(ctx: &egui::Context, enter: bool) {
    let window = ctx.input_mut(|i| {
        let new = |e: &egui::Event| matches!(e, egui::Event::Key { repeat: false, .. });
        let found = i.events.iter().any(|e| is_automation(e) && new(e));
        i.events.retain(|e| !is_automation(e));
        found
    });
    if window {
        ctx.data_mut(|d| d.insert_temp(automation_id(), true));
    }
    let shuttle = ctx
        .data(|d| d.get_temp::<Begun>(begun_id()))
        .is_some_and(|b| b.1 == Mode::Shuttle);
    if is_typed_in(ctx) {
        if shuttle {
            ctx.data_mut(|d| d.remove::<u16>(shuttle_id()));
        }
        return;
    }
    if !shuttle {
        take_strokes(ctx);
    }
    let [before, now] = focus(ctx);
    if is_unsure(ctx) {
        if shuttle {
            ctx.data_mut(|d| d.remove::<u16>(shuttle_id()));
        }
        wait(ctx, |e| {
            sign(e).is_some()
                || shuttle
                    && matches!(e,egui::Event::Key{physical_key:Some(place),pressed:false,..} if PADS[..10].iter().any(|p|p.0==*place))
        });
        return;
    }
    // A button that has the focus is pressed with it.
    let enter = enter && before.is_none() && now.is_none();
    let mut guards = Guards::new(ctx);
    let mut new = vec![];
    untype(ctx);
    // A number can begin and end in one frame.
    let begun = ctx.data(|d| d.get_temp::<Begun>(begun_id()));
    let (mut way, mode, recalled, mut last) = begun.unwrap_or_default();
    let mut typed = false;
    let mut mask = ctx
        .data(|d| d.get_temp::<u16>(shuttle_id()))
        .unwrap_or_default();
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            if shuttle {
                match e {
                    egui::Event::Key {
                        physical_key: Some(place),
                        pressed: false,
                        ..
                    } => {
                        if let Some((_, Pad::Digit(n))) = PADS.iter().find(|p| p.0 == *place) {
                            mask &= !(1u16 << n);
                            // A second claim in this frame must not replay an earlier release.
                            return false;
                        }
                    }
                    egui::Event::WindowFocused(false)
                    | egui::Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        ..
                    } => mask = 0,
                    _ => {}
                }
            }
            match pad(e) {
                // What it types goes with the key that was taken.
                _ if std::mem::take(&mut typed) && matches!(e, egui::Event::Text(_)) => false,
                Some((Pad::Digit(n), repeat))
                    if shuttle && !matches!(way, Way::Point | Way::Number) =>
                {
                    let held = guards.of(e);
                    if !repeat && !held.asked && !held.took {
                        mask |= 1u16 << n;
                    }
                    false
                }
                Some((Pad::Enter, _)) if !enter => true,
                Some((pad, repeat)) => {
                    if !repeat {
                        (way, last) = (way.after(pad, mode, recalled), None);
                        new.push((pad, guards.of(e)));
                    }
                    false
                }
                None => match sign(e) {
                    // It is still held down.
                    Some((pad, true)) if last == Some(pad) => {
                        typed = true;
                        false
                    }
                    Some((pad, false)) if way.takes(pad) => {
                        (way, last) = (way.after(pad, mode, recalled), Some(pad));
                        typed = true;
                        new.push((pad, guards.of(e)));
                        false
                    }
                    Some((_, false)) => {
                        last = None;
                        true
                    }
                    _ => true,
                },
            }
        });
    });
    if shuttle {
        ctx.data_mut(|d| d.insert_temp(shuttle_id(), mask));
    }
    ctx.data_mut(|d| d.insert_temp(begun_id(), (way, mode, recalled, last)));
    if !new.is_empty() {
        ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<Vec<(Pad, Held)>>(pressed_id())
                .extend(new);
        });
    }
}

impl Studio {
    /// Notes what holds the session as a frame begins, which may be over by
    /// the time the keys are heard.
    pub(super) fn note_pads(&mut self, ctx: &egui::Context) {
        self.keypad.held = Held {
            asked: self.dialog_open(),
            took: self.tape.live.is_some(),
        };
        ctx.data_mut(|d| d.insert_temp(held_id(), self.keypad.held));
        tell_lock(ctx, self.locked().is_some());
        let now = ctx.input(|i| i.time);
        let way = self.keypad.way_at(now);
        let (mode, recalled) = (self.keypad.choices.mode, self.memory.current.is_some());
        ctx.data_mut(|d| {
            let own = d.get_temp_mut_or_default::<Begun>(begun_id());
            *own = (way, mode, recalled, own.3);
        });
    }
    fn records_now(&self) -> bool {
        self.recording.is_some() || self.tape.live.is_some()
    }
    /// Does what the keys of the keypad ask for, from all windows. `free` is
    /// false while a dialog or a recording holds the session. Returns whether
    /// one of them stops a recording then.
    pub(super) fn run_pads(&mut self, ctx: &egui::Context, free: bool) -> bool {
        let active = self.keypad.choices.mode == Mode::Shuttle
            && free
            && !self.records_now()
            && !self.keypad.held.asked
            && !self.keypad.held.took;
        let mask = ctx.data_mut(|d| {
            if !active {
                d.remove::<u16>(shuttle_id());
            }
            d.get_temp::<u16>(shuttle_id()).unwrap_or_default()
        });
        let next = rate(mask);
        if self.keypad.shuttle != next {
            self.keypad.shuttle = next;
            self.held_shuttle(next);
        }
        if self.keypad.choices.mode != Mode::Shuttle {
            self.shuttle_keys(ctx);
        }
        let all = ctx.data_mut(|d| d.remove_temp::<Vec<(Pad, Held)>>(pressed_id()));
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(automation_id()))
            .is_some()
        {
            self.floats.automation = self.turned(self.floats.automation);
        }
        let now = ctx.input(|i| i.time);
        let mut stop = false;
        let begun = self.keypad.held;
        for (pad, held) in all.unwrap_or_default() {
            self.keypad.held = begun.or(held);
            stop |= self.run_pad(pad, now, free);
        }
        self.keypad.held = begun;
        stop
    }
    fn run_pad(&mut self, pad: Pad, now: f64, free: bool) -> bool {
        let Choices { mode, apart, .. } = self.keypad.choices;
        let way = self.keypad.way_at(now);
        if !way.takes(pad) {
            return false;
        }
        self.keypad.way = way.after(pad, mode, self.memory.current.is_some());
        let typed = self.keypad.typed.take();
        // Also where it leads nowhere, or its digits would do something else.
        let typed = typed.filter(|t| now - t.1 <= REST).map(|t| t.0);
        let walks = self.keypad.walks.take().is_some_and(|at| now - at <= REST);
        match (mode, pad, typed) {
            (Mode::Classic, Pad::Digit(n), typed) => {
                self.keep_typing(typed.unwrap_or_default(), n, now);
            }
            (Mode::Transport | Mode::Shuttle, Pad::Digit(n), Some(typed)) => {
                self.keep_typing(typed, n, now)
            }
            (Mode::Shuttle, Pad::Digit(_), None) => {}
            (Mode::Transport, Pad::Digit(n), None) => return self.transport_key(n, free),
            (_, Pad::Point, Some(typed)) if !typed.is_empty() => {
                self.recall_number(&typed, free);
            }
            // Once more for the one that was recalled last.
            (_, Pad::Point, Some(_)) if self.memory.current.is_some() => {
                let number = self.memory.current.unwrap_or_default();
                self.recall_number(&number.to_string(), free);
            }
            (_, Pad::Point, _) => {
                self.keypad.typed = Some((String::new(), now));
            }
            (_, Pad::Plus | Pad::Minus, typed) => {
                if let Some(typed) = &typed
                    && let Ok(number) = typed.parse()
                {
                    self.memory.current = Some(number);
                }
                if walks || typed.is_some() {
                    self.recall_beside(pad == Pad::Minus, free);
                    self.keypad.walks = Some(now);
                }
            }
            (_, Pad::Star | Pad::Slash, Some(typed)) if !typed.is_empty() => {
                // None of them has a longer number.
                let number = typed.parse::<u8>().unwrap_or(u8::MAX);
                if free {
                    self.configure(match (pad, number) {
                        (Pad::Slash, n) => configurations::Ask::Store(n),
                        (_, 0) => configurations::Ask::Undo,
                        (_, n) => configurations::Ask::Recall(n),
                    });
                }
            }
            (_, Pad::Star | Pad::Slash, _) => {}
            // A number was begun, and is given up.
            (_, Pad::Enter, Some(typed)) if !typed.is_empty() => {}
            (Mode::Transport, Pad::Enter, None) if apart => self.play_key(free),
            (_, Pad::Enter, _) => {
                if (free || self.tape.live.is_some())
                    && !self.keypad.held.asked
                    && !self.dialog_open()
                {
                    self.keypad_location();
                }
            }
        }
        false
    }
    fn keep_typing(&mut self, mut typed: String, digit: u8, now: f64) {
        typed.push(char::from(b'0' + digit));
        self.keypad.typed = Some((typed, now));
    }
    /// Says why if a dialog or a recording holds back memory locations.
    pub(super) fn holds_back(&mut self, free: bool) -> bool {
        let why = match self.records_now() {
            true => live::BUSY,
            false if free => return false,
            false => live::DIALOG,
        };
        self.status = format!("Error · {why}");
        true
    }
    pub(super) fn recall_number(&mut self, typed: &str, free: bool) {
        if self.holds_back(free) {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let number = typed.parse::<u32>().ok();
        let found = doc.locations.iter().find(|l| Some(l.number) == number);
        match found.cloned() {
            Some(location) => self.recall(&location),
            None => self.status = format!("There is no memory location {typed}"),
        }
    }
    /// Enter where it plays. It never stops.
    fn play_key(&mut self, free: bool) {
        let plays = self.playback.is_some() && !self.paused;
        let held = self.records_now() || self.keypad.held.took || self.keypad.held.asked;
        if !plays && !held && !self.waiting() {
            self.window_key(Action::Play, free);
        }
    }
    /// Whether this would begin a recording in the frame that a dialog ends in.
    fn refuse_pad(&mut self, a: &Action) -> bool {
        let refused = self.keypad.held.asked && !self.records_now() && self.records(a);
        if refused {
            self.status = format!("Error · {}", live::DIALOG);
        }
        refused || self.refuse_take(a)
    }
    /// A digit in Transport mode. Returns whether it stops a recording.
    fn transport_key(&mut self, digit: u8, free: bool) -> bool {
        let records = self.records_now();
        match digit {
            // It was meant for the take that has landed since.
            0 | 3 if self.keypad.held.took && !records => return false,
            0 if self.keypad.choices.apart && !records => {
                if free {
                    self.stop_key();
                }
                return false;
            }
            0 if self.refuse_pad(&Action::Play) => return false,
            0 => return self.window_key(Action::Play, free),
            3 if self.refuse_pad(&Action::Record) => return false,
            // At once, like F12.
            3 => return self.window_key(Action::Record, free),
            _ if !free => {}
            1 | 2 => {
                let at = self.whence();
                self.wind_to(at, self.nudged(at, digit == 2), digit == 2);
            }
            4 if !records => self.button(Button::Loop),
            5 if !records => self.turn_mode(live::Mode::Loop),
            6 if !records => self.turn_mode(live::Mode::Quick),
            7 => self.turn_click(),
            // It would turn Wait for Note off.
            8 if self.tape.wait.on && self.refuse_pad(&Action::Wait) => {}
            8 => self.turn_count(),
            9 => self.turn_merge(),
            _ => {}
        }
        false
    }
    /// The Stop button.
    fn stop_key(&mut self) {
        if self.drives_machine(&Action::Stop) {
            return;
        }
        self.sync.hand();
        self.tape.ready = false;
        self.quiet_auditions();
        if self.playback.is_some() || self.aside || self.waiting() {
            self.action(Action::Stop);
        }
    }
    fn turn_mode(&mut self, mode: live::Mode) {
        self.tape.mode = match self.tape.mode == mode {
            true => live::Mode::Normal,
            false => mode,
        };
    }
}

/// Its part of the Operation page.
pub(super) fn page(ui: &mut egui::Ui, all: Rect, own: &mut Choices) {
    let at =
        |top: f32, left: f32, w: f32| Rect::from_min_size(all.min + vec2(left, top), vec2(w, 20.));
    let head = at(104., 14., 200.).left_center();
    let ink = C::from_gray(225);
    skin::text(
        ui,
        head,
        Align2::LEFT_CENTER,
        11.,
        ink,
        "Numeric Keypad Mode",
    );
    for (n, (mode, name)) in [
        (Mode::Classic, "Classic"),
        (Mode::Transport, "Transport"),
        (Mode::Shuttle, "Shuttle"),
    ]
    .into_iter()
    .enumerate()
    {
        let place = at(104., 150. + n as f32 * 100., 96.);
        edit_dialogs::left(ui, place, |ui: &mut egui::Ui| {
            let press = ui.add(skin::Radio::new(mode == own.mode, name));
            if press.clicked() {
                own.mode = mode;
            }
            press
        });
    }
    ui.add_enabled_ui(own.mode == Mode::Transport, |ui| {
        let name = "Use Separate Play and Stop Keys";
        preferences::check(ui, at(124., 14., 235.), &mut own.apart, name);
    });
    let name = "Custom Shuttle Lock Speed";
    skin::text(
        ui,
        at(124., 260., 170.).left_center(),
        Align2::LEFT_CENTER,
        11.,
        ink,
        name,
    );
    let speed = egui::DragValue::new(&mut own.lock_percent)
        .range(50..=800)
        .suffix("%");
    ui.add_enabled_ui(own.mode != Mode::Shuttle, |ui| {
        ui.put(at(124., 435., 78.), speed)
    })
    .inner
    .on_hover_text("Shuttle Lock speed for keypad 9");
}

#[cfg(test)]
#[path = "keypad_tests.rs"]
pub(super) mod tests;
