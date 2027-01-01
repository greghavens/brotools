//! The plug-in's own window, on the side of Bro Tools. It belongs to a helper that stays
//! for as long as the window does, whether anything plays or not.
//!
//! That helper is the one of a place like any other, and owns the settings of the insert.
//! Whatever plays the insert is its *guest*: the blocks of the guest are passed on to it, so
//! the window shows what is heard. Without a guest it gets silence, as many plug-ins only
//! tell of what was moved while they play. Who plays when there is a guest already has a
//! helper of its own, until this one is free.
use super::{
    far::{Back, ROOM},
    keep::{Ends, Status},
    settings::lock,
    wire::{Ask, BLOCK, Block, HandMove, Pane},
};
use rtrb::{Consumer, Producer};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

/// Silence goes out in steps of this.
const STEP: Duration = Duration::from_millis(10);
/// A guest that says nothing for so long rests.
const PAUSE: Duration = Duration::from_millis(100);
/// More than anybody does between two looks. What is beyond that is of no use any more.
const MOST: usize = 4096;

/// A place whose blocks are to be passed on.
pub(crate) struct Guest {
    pub ends: Ends,
    pub status: Arc<Status>,
}
/// What the window and everybody else say to each other.
#[derive(Default)]
pub(crate) struct Window {
    /// For the helper, and whether there is anything.
    asks: Mutex<Vec<Ask>>,
    asked: AtomicBool,
    pane: Mutex<Pane>,
    /// What a hand did in the window.
    hands: Mutex<VecDeque<HandMove>>,
    /// There is a helper for it, or one is on the way. It owns the insert.
    pub there: AtomicBool,
    /// That one runs, and has no guest.
    free: AtomicBool,
    guest: Mutex<Option<Guest>>,
}
impl Window {
    pub fn ask(&self, ask: Ask) {
        if matches!(ask, Ask::Show(_)) {
            *lock(&self.pane) = Pane::Coming;
        }
        lock(&self.asks).push(ask);
        self.asked.store(true, Relaxed);
    }
    pub fn take_asks(&self) -> Vec<Ask> {
        match self.asked.swap(false, Relaxed) {
            true => std::mem::take(&mut lock(&self.asks)),
            false => vec![],
        }
    }
    pub fn pane(&self) -> Pane {
        lock(&self.pane).clone()
    }
    pub fn tell(&self, pane: Pane) {
        *lock(&self.pane) = pane;
    }
    /// Its helper is gone, and the next one begins without a window.
    pub fn lose(&self) {
        let _ = self.take_asks();
        let mut pane = lock(&self.pane);
        if matches!(*pane, Pane::Open | Pane::Coming) {
            *pane = Pane::None("The plug-in has failed, so its window was closed".into());
        }
        drop(pane);
        lock(&self.hands).push_back(HandMove::AllOff);
    }
    pub fn hand(&self, hand: HandMove) {
        let mut all = lock(&self.hands);
        // Only where a control came to counts.
        if let (HandMove::To(id, _), Some(HandMove::To(last, _))) = (hand, all.back())
            && id == *last
        {
            all.pop_back();
        }
        if all.len() >= MOST {
            // Nothing stays held for that.
            all.clear();
            all.push_back(HandMove::AllOff);
        }
        all.push_back(hand);
    }
    pub fn take_hands(&self) -> Vec<HandMove> {
        lock(&self.hands).drain(..).collect()
    }
    /// Has this place heard by way of the window, if that is free. Gives it back if not.
    pub fn attach(&self, guest: Guest) -> Result<(), Guest> {
        let mut own = lock(&self.guest);
        if own.is_some() || !self.free.load(Relaxed) {
            return Err(guest);
        }
        *own = Some(guest);
        self.free.store(false, Relaxed);
        Ok(())
    }
    pub fn is_free(&self) -> bool {
        self.free.load(Relaxed)
    }
}
/// Numbers the blocks of everybody in one row.
struct Row {
    block: Block,
    /// What was sent, and which block of the guest that was.
    sent: VecDeque<(u64, Option<(u64, u32)>)>,
}
impl Row {
    fn send(&mut self, to: &mut Producer<Block>, guest: Option<(u64, u32)>) -> bool {
        let taken = to.push(self.block).is_ok();
        if taken {
            self.sent.push_back((self.block.number, guest));
            if self.sent.len() > 2 * ROOM {
                self.sent.pop_front();
            }
        }
        self.block.number += 1;
        taken
    }
    /// Which block of the guest this one was.
    fn find(&mut self, number: u64) -> Option<(u64, u32)> {
        while let Some((own, guest)) = self.sent.pop_front() {
            if own == number {
                return guest;
            }
            if own > number {
                self.sent.push_front((own, guest));
                break;
            }
        }
        None
    }
}
/// Passes on blocks until nobody wants the window any more. `status` is that of its own
/// place. Returns a guest that is still there.
pub(crate) fn serve(
    window: &Window,
    (mut to, mut from): (Producer<Block>, Consumer<Back>),
    status: &Status,
    wanted: impl Fn() -> bool,
) -> Option<Guest> {
    let silence = Block {
        number: 0,
        ..Block::default()
    };
    let mut row = Row {
        block: silence,
        sent: VecDeque::new(),
    };
    let mut guest: Option<Guest> = None;
    // The block of the guest that would go on from the last one.
    let mut next = None;
    let (mut last, mut silent) = (Instant::now(), Instant::now());
    while (wanted() || guest.is_some()) && !status.has_ended() {
        if guest.is_none() {
            guest = lock(&window.guest).take();
            // What plays is only moved for a window that is really there.
            let ready = status.is_running() && *lock(&window.pane) == Pane::Open;
            (next, last) = (None, Instant::now());
            window.free.store(guest.is_none() && ready, Relaxed);
        }
        if let Some(own) = &mut guest {
            own.status.follow(status);
            while let Ok(block) = own.ends.to.pop() {
                let (number, turn) = (block.number, block.turn);
                if next != Some((number, turn)) {
                    // Nothing from before it may be heard in it.
                    row.block.turn = row.block.turn.wrapping_add(1);
                }
                next = Some((number.wrapping_add(1), turn));
                row.block = Block {
                    number: row.block.number,
                    turn: row.block.turn,
                    ..block
                };
                if !row.send(&mut to, Some((number, turn))) {
                    next = None;
                }
                last = Instant::now();
            }
        }
        while let Ok(back) = from.pop() {
            let number = back.block.number;
            let to = row.find(number).zip(guest.as_mut());
            if let Some(((own, turn), guest)) = to {
                let block = Block {
                    number: own,
                    turn,
                    ..back.block
                };
                // As many blocks ahead of it as in the row of the window.
                let from = own.saturating_sub(number.saturating_sub(back.from));
                let _ = guest.ends.from.push(Back { block, from });
            }
        }
        if guest.as_ref().is_some_and(|g| g.status.is_gone()) {
            if let Some(old) = guest.take() {
                old.status.end();
            }
            row.block.turn = row.block.turn.wrapping_add(1);
        }
        let rests = guest.is_none() || last.elapsed() > PAUSE;
        if rests && silent.elapsed() >= STEP {
            silent = Instant::now();
            (row.block.audio, row.block.rides) = ([[0.; 2]; BLOCK], Default::default());
            row.block.places.clear();
            for _ in 0..4 {
                row.send(&mut to, None);
            }
        }
        status.now.store(row.block.number, Relaxed);
        thread::sleep(Duration::from_micros(500));
    }
    window.free.store(false, Relaxed);
    guest.or_else(|| lock(&window.guest).take())
}
