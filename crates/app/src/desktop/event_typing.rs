//! Values that are typed in the MIDI Event List: what a field holds, and the
//! input of one frame, which counts in the order it came.
use super::*;
use egui::{
    Event as E, Key as K, TextBuffer as _,
    text::{CCursor, CCursorRange},
    text_edit::TextEditState,
};
use event_rows::{Field, How};
use rulers::Bars;

/// What a field says. A counter rounds, so until somebody types the exact
/// ticks count and not the words.
#[derive(Clone, Default)]
pub(super) struct Typed {
    pub text: String,
    said: String,
    exact: Option<u64>,
}
impl Typed {
    pub fn new(text: String, exact: Option<u64>) -> Self {
        Self {
            said: text.clone(),
            text,
            exact,
        }
    }
    pub fn untouched(&self) -> bool {
        self.text.trim() == self.said
    }
    /// The ticks behind the words, as long as those are still the same.
    pub fn exact(&self) -> Option<u64> {
        self.exact.filter(|_| self.untouched())
    }
    /// The tick of a place.
    pub fn place(&self, how: How, bars: &Bars) -> Result<u64> {
        match self.exact() {
            Some(tick) => Ok(tick),
            None => event_rows::read_place(how.units, &self.text, bars),
        }
    }
    /// The length of a note from this tick.
    pub fn long(&self, how: How, tick: u64, bars: &Bars) -> Result<u64> {
        match self.exact().filter(|l| *l > 0) {
            Some(length) => Ok(length),
            None => event_rows::read_long(how, &self.text, tick, bars),
        }
    }
    /// One step up or down of a place, or of a length from `from`. Bars and
    /// beats go by single ticks. Every other scale goes on to the next tick
    /// that is written in another way.
    pub fn step(&self, field: Field, how: How, from: u64, by: i64, bars: &Bars) -> Option<Self> {
        let show = |to: u64| match field {
            Field::Long => event_rows::show_long(how, (from, to), bars),
            _ => event_rows::show_place(how.units, to, bars),
        };
        let (now, least) = match field {
            Field::Long => (self.exact().or_else(|| self.long(how, from, bars).ok())?, 1),
            _ => (self.place(how, bars).ok()?, 0),
        };
        let far = |to: u64| match field {
            Field::Long => from.checked_add(to).is_some_and(|end| bars.holds(end)),
            _ => bars.holds(to),
        };
        let go = |by_ticks: u64| match by < 0 {
            true => now.checked_sub(by_ticks).filter(|to| *to >= least),
            false => now.checked_add(by_ticks).filter(|to| far(*to)),
        };
        let to = match how.units {
            rulers::Units::Bars => go(1),
            _ => {
                let old = show(now);
                let (to, last) = next_shown(go, |to| show(to) != old);
                // Down there may be no other words left, but still a tick.
                to.or(last.filter(|_| by < 0))
            }
        };
        let to = to?;
        Some(Self::new(show(to), Some(to)))
    }
}
/// The closest place that is written in another way, if there is one, and the
/// last one ahead of that.
fn next_shown(
    go: impl Fn(u64) -> Option<u64>,
    other: impl Fn(u64) -> bool,
) -> (Option<u64>, Option<u64>) {
    // Places so near are written the same, and those so far are not, or are
    // not there.
    let (mut near, mut far) = (0, 1);
    while go(far).is_some_and(|to| !other(to)) {
        (near, far) = (far, far.saturating_mul(2));
    }
    while far - near > 1 {
        let middle = near + (far - near) / 2;
        match go(middle).is_some_and(|to| !other(to)) {
            true => near = middle,
            false => far = middle,
        }
    }
    (go(far), go(near).filter(|_| near > 0))
}

/// What a key asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    /// So many lines on, and whether the others stay selected.
    Step(i64, bool),
    Side(bool),
    Nudge(i64),
    Done,
    Edit,
    Leave,
    Delete,
    All,
    Insert(bool),
    Message(event_rows::Kind),
    Go,
    Filter,
    Close,
}
/// What a key means to the list at this moment. `typing` is whether a value has
/// the keyboard, and `entry` whether it is one of a new note.
pub(super) fn press_of(key: K, m: egui::Modifiers, typing: bool, entry: bool) -> Option<Press> {
    Some(match key {
        K::Equals if m.alt && !m.command && !m.ctrl => Press::Close,
        K::Escape if typing => Press::Leave,
        K::Enter if typing => Press::Done,
        K::Enter if m.command => Press::Edit,
        K::Tab if entry => Press::Side(!(m.shift || m.alt || m.command)),
        K::Tab if m.alt || m.command || m.ctrl => Press::Step(-1, m.shift),
        K::Tab => Press::Step(1, m.shift),
        K::ArrowUp if entry || m.alt && typing => Press::Nudge(1),
        K::ArrowDown if entry || m.alt && typing => Press::Nudge(-1),
        K::ArrowUp if !m.command && !m.alt => Press::Step(-1, m.shift),
        K::ArrowDown if !m.command && !m.alt => Press::Step(1, m.shift),
        K::ArrowLeft if typing && m.is_none() => Press::Side(false),
        K::ArrowRight if typing && m.is_none() => Press::Side(true),
        _ if typing => return None,
        K::Delete | K::Backspace if !m.command => Press::Delete,
        K::A if m.command => Press::All,
        K::N if m.command && !m.shift => Press::Insert(false),
        K::M if m.command && !m.shift && !m.alt => Press::Insert(true),
        K::G if m.command && !m.shift => Press::Go,
        K::F if m.command && !m.shift && !m.alt => Press::Filter,
        _ => return None,
    })
}
/// Whether the order of an event among others matters: a key that goes down,
/// or what it writes.
pub(super) fn ordered(event: &E) -> bool {
    let down = matches!(event, E::Key { pressed: true, .. });
    down || matches!(
        event,
        E::Text(_) | E::Paste(_) | E::Copy | E::Cut | E::Ime(_)
    )
}
/// What a key asks of the session, whatever window it is struck in. None within
/// that if it belongs to the session and does nothing now, as when it repeats.
pub(super) fn for_the_session(
    ctx: &egui::Context,
    event: &E,
    typing: bool,
) -> Option<Option<Action>> {
    let E::Key { modifiers, .. } = event else {
        return None;
    };
    let mut probe = ctx.input(|i| i.clone());
    (probe.events, probe.modifiers) = (vec![event.clone()], *modifiers);
    let action = window::session_key(&mut probe, typing);
    (action.is_some() || probe.events.is_empty()).then_some(action)
}
/// The font of every field.
fn font() -> FontId {
    FontId::proportional(11.)
}
fn everything(text: &str) -> CCursorRange {
    CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))
}
/// In place of what is selected.
fn write(text: &mut String, words: &str, range: &mut CCursorRange) {
    let mut at = text.delete_selected(range);
    text.insert_text_at(&mut at, words, usize::MAX);
    *range = CCursorRange::one(at);
}
/// Does to the words what the field would do, right now. The field itself only
/// sees the input when it is drawn, which is too late for what comes after.
pub(super) fn type_into(
    ctx: &egui::Context,
    id: egui::Id,
    text: &mut String,
    fresh: &mut bool,
    events: Vec<E>,
) {
    if events.is_empty() {
        return;
    }
    let fresh = std::mem::take(fresh);
    let mut state = match fresh {
        true => TextEditState::default(),
        false => TextEditState::load(ctx, id).unwrap_or_default(),
    };
    let last = text.chars().count();
    let mut range = match state.cursor.char_range().filter(|_| !fresh) {
        Some(r) => CCursorRange::two(
            CCursor::new(r.secondary.index.min(last)),
            CCursor::new(r.primary.index.min(last)),
        ),
        None if fresh => everything(text),
        None => CCursorRange::one(CCursor::new(last)),
    };
    let time = ctx.input(|i| i.time);
    for event in events {
        let galley = ctx.fonts_mut(|f| f.layout_no_wrap(text.clone(), font(), C::WHITE));
        if range.on_event(ctx.os(), &event, &galley, id) {
            continue;
        }
        match event {
            E::Text(words) | E::Ime(egui::ImeEvent::Commit(words)) => {
                if !words.is_empty() && words != "\n" && words != "\r" {
                    write(text, &words, &mut range);
                }
            }
            E::Paste(words) if !words.is_empty() => {
                write(text, &words.replace(['\r', '\n'], " "), &mut range);
            }
            E::Copy | E::Cut if !range.is_empty() => {
                ctx.copy_text(range.slice_str(text).to_owned());
                if event == E::Cut {
                    write(text, "", &mut range);
                }
            }
            E::Key {
                key: key @ (K::Backspace | K::Delete),
                modifiers: m,
                ..
            } => {
                let word = m.alt || m.ctrl;
                let at = match (range.single(), key) {
                    (None, _) => text.delete_selected(&range),
                    (Some(at), K::Backspace) if word => text.delete_previous_word(at),
                    (Some(at), K::Backspace) => text.delete_previous_char(at),
                    (Some(at), _) if word => text.delete_next_word(at),
                    (Some(at), _) => text.delete_next_char(at),
                };
                range = CCursorRange::one(at);
            }
            E::Key {
                key: key @ (K::Z | K::Y),
                modifiers: m,
                ..
            } if m.command => {
                let mut steps = state.undoer();
                let now = (range, text.clone());
                steps.feed_state(time, &now);
                let to = match key == K::Y || m.shift {
                    true => steps.redo(&now),
                    false => steps.undo(&now),
                };
                if let Some((old, words)) = to.cloned() {
                    (range, *text) = (old, words);
                }
                state.set_undoer(steps);
            }
            _ => {}
        }
    }
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}
/// A field over the list. All of a fresh one is selected.
pub(super) fn typed_field(
    ui: &mut egui::Ui,
    id: egui::Id,
    place: Rect,
    words: &mut String,
    ink: C,
    own: bool,
    fresh: bool,
) -> egui::Response {
    if fresh {
        select_all(ui.ctx(), id, words);
    }
    ui.painter().rect_filled(place, 0., skin::WELL);
    let edit = egui::TextEdit::singleline(words)
        .id(id)
        .frame(false)
        .margin(egui::Margin::symmetric(4, 0))
        .font(font())
        .text_color(ink);
    let edit = ui.put(place, edit);
    if own && ui.is_enabled() && !edit.has_focus() {
        edit.request_focus();
    }
    edit
}
pub(super) fn select_all(ctx: &egui::Context, id: egui::Id, words: &str) {
    let mut state = TextEditState::default();
    state.cursor.set_char_range(Some(everything(words)));
    state.store(ctx, id);
}
