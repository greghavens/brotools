//! The plug-in's own window, on the side of Bro Tools. The helper that plays the insert
//! opens it. If none does, the one that waits opens it, and the next to play takes that
//! very helper. So a window never moves, nor does any sound for it.
//!
//! All that a hand does in there and how it stands with the window come in one row. What is
//! behind the end of a window in it is of no use to anybody, and is not taken up.
use super::{
    keep::Status,
    settings::lock,
    wire::{Ask, HandMove, Pane, Show},
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// So many wait for somebody to look, who may be busy with a question to the user.
const MOST: usize = 4096;
/// For so long the owner of the settings is preferred to others that play.
const FIRST: Duration = Duration::from_millis(200);

/// One after the other, as it happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Hand(HandMove),
    /// Anything but `Open` is its end. `Coming` means that it can be opened again at once,
    /// as the plug-in was only replaced.
    Pane(Pane),
}
#[derive(Default)]
struct Inner {
    /// Who has it, or is to open it.
    host: Option<Arc<Status>>,
    /// For the helper of that one.
    asks: Vec<Ask>,
    row: VecDeque<Event>,
    pane: Pane,
    /// Counts every opening and closing.
    number: u64,
    /// Where it was last, for the one that is opened in its place.
    at: Option<[i32; 2]>,
    /// The last opening, and when that was.
    opened: (u64, Option<Instant>),
}
#[derive(Default)]
pub(crate) struct Window {
    inner: Mutex<Inner>,
    /// It was asked for, and has not ended.
    live: AtomicBool,
    asked: AtomicBool,
}
impl Inner {
    fn is_host(&self, own: &Arc<Status>) -> bool {
        self.host.as_ref().is_some_and(|h| Arc::ptr_eq(h, own))
    }
    /// Of a hand on this control, the place of what came last.
    fn last(&self, id: u32) -> Option<usize> {
        self.row.iter().rposition(|e| match e {
            Event::Hand(HandMove::On(n) | HandMove::To(n, _) | HandMove::Off(n)) => *n == id,
            _ => true,
        })
    }
}
impl Window {
    pub fn is_live(&self) -> bool {
        self.live.load(Relaxed)
    }
    pub fn show(&self, show: Show) {
        let mut own = lock(&self.inner);
        own.number += 1;
        own.opened = (own.number, Some(Instant::now()));
        own.pane = Pane::Coming;
        let number = own.number;
        let at = own.at;
        own.asks.push(Ask::Show(Show { number, at, ..show }));
        self.asked.store(true, Relaxed);
        self.live.store(true, Relaxed);
    }
    /// Its end is in the row once everything before that is.
    pub fn hide(&self) {
        let mut own = lock(&self.inner);
        if !self.is_live() {
            return;
        }
        own.number += 1;
        let number = own.number;
        if own.host.is_some() {
            own.asks.push(Ask::Hide(number));
            self.asked.store(true, Relaxed);
        } else {
            self.end(&mut own, Pane::Closed);
        }
    }
    pub fn refuse(&self, id: u32) {
        let mut own = lock(&self.inner);
        if own.host.is_some() {
            own.asks.push(Ask::Fix(id));
            self.asked.store(true, Relaxed);
        }
    }
    fn end(&self, own: &mut Inner, pane: Pane) {
        if self.live.swap(false, Relaxed) {
            own.asks.clear();
            own.row.push_back(Event::Pane(pane.clone()));
            own.pane = pane;
        }
    }
    /// Nobody here can open it, but another one soon.
    pub fn wait(&self) {
        let mut own = lock(&self.inner);
        if own.host.is_none() {
            self.end(&mut own, Pane::Coming);
        }
    }
    /// What the helper that has it says of it.
    pub fn tell(&self, number: u64, pane: Pane) {
        let mut own = lock(&self.inner);
        if !self.is_live() || number < own.opened.0 {
            return;
        }
        if pane == Pane::Open {
            own.pane = Pane::Open;
            own.row.push_back(Event::Pane(Pane::Open));
        } else {
            self.end(&mut own, pane);
        }
    }
    /// It has ended together with its helper.
    pub fn lose(&self, host: &Arc<Status>, pane: Pane) {
        let mut own = lock(&self.inner);
        if own.is_host(host) {
            self.end(&mut own, pane);
        }
    }
    pub fn stands(&self, at: [i32; 2]) {
        lock(&self.inner).at = Some(at);
    }
    pub fn hand(&self, hand: HandMove) {
        let mut own = lock(&self.inner);
        if !self.is_live() {
            return;
        }
        let full = own.row.len() >= MOST;
        let last = match hand {
            HandMove::On(id) | HandMove::To(id, _) | HandMove::Off(id) => own.last(id),
            HandMove::AllOff => None,
        };
        let last = last.and_then(|n| own.row.get_mut(n));
        match (hand, last) {
            // Only where a control came to counts.
            (HandMove::To(_, to), Some(Event::Hand(HandMove::To(_, old)))) => *old = to,
            // Without room one more touch goes on with the one before.
            (HandMove::On(_), Some(last)) if full && matches!(last, Event::Hand(_)) => {
                if let Event::Hand(HandMove::Off(id)) = *last {
                    *last = Event::Hand(HandMove::On(id));
                }
            }
            _ => own.row.push_back(Event::Hand(hand)),
        }
    }
    pub fn take(&self) -> Vec<Event> {
        lock(&self.inner).row.drain(..).collect()
    }
    pub fn pane(&self) -> Pane {
        lock(&self.inner).pane.clone()
    }
    pub fn take_asks(&self) -> Vec<Ask> {
        match self.asked.swap(false, Relaxed) {
            true => std::mem::take(&mut lock(&self.inner).asks),
            false => vec![],
        }
    }
    /// This one plays, and takes it if nobody has it yet. `first` prefers it to others.
    pub fn claim(&self, host: &Arc<Status>, first: bool) {
        let mut own = lock(&self.inner);
        let waits = own.opened.1.is_none_or(|t| t.elapsed() < FIRST);
        if self.is_live() && own.host.is_none() && (first || !waits) {
            host.hosts.store(true, Relaxed);
            own.host = Some(host.clone());
        }
    }
    /// One that nobody plays yet, for a window that nobody else could open.
    pub fn seat(&self, host: &Arc<Status>) -> bool {
        let mut own = lock(&self.inner);
        let free = self.is_live() && own.host.is_none();
        if free {
            host.hosts.store(true, Relaxed);
            own.host = Some(host.clone());
        }
        free
    }
    /// Whether another place has it.
    pub fn is_elsewhere(&self, than: &Arc<Status>) -> bool {
        let own = lock(&self.inner);
        own.host.is_some() && !own.is_host(than)
    }
    pub fn has_host(&self) -> bool {
        lock(&self.inner).host.is_some()
    }
    /// This one has it no more. Without a window to care for it may end, if nobody plays
    /// it. Returns whether that is so.
    pub fn leave(&self, host: &Arc<Status>, force: bool) -> bool {
        let mut own = lock(&self.inner);
        if own.is_host(host) {
            if self.is_live() && !force {
                return false;
            }
            own.host = None;
            own.asks.clear();
            host.hosts.store(false, Relaxed);
        }
        host.gone.load(Relaxed)
    }
    /// The place with the window, if nobody plays it right now. Whoever asks plays it from
    /// here on.
    pub fn take_seat(&self) -> Option<Arc<Status>> {
        let own = lock(&self.inner);
        let host = own.host.as_ref()?;
        host.take_over().then(|| host.clone())
    }
}
