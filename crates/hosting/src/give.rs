//! Gives out the blocks of a player. One thread has the rings of the callback for as long as
//! that plays. It sends each block to the helper that plays and, while there is another one
//! to go on in its place, to that as well, and passes on the answers of one of them. So all
//! of a change happens in here, one step after the other:
//!
//! 1. The next one is connected and gets all blocks from then on.
//! 2. Only then the callback is asked for all places of its automated controls again. The
//!    first block by which all of them have come says so (`Block::told`).
//! 3. From that block on the answers of the next one are counted. Once there are enough in a
//!    row it is warm. Whatever is missing in between begins that anew.
//! 4. Then a block is chosen from which on it counts. The answers of the other one to this
//!    block and later ones are kept back.
//! 5. Its answer to that very block is the change. If it does not come, what was kept back
//!    is heard, and nothing has changed.
//!
//! Each that plays has a first block, and no answer to an earlier one counts. One that does not
//! get warm is given up after a while. How it ended is said once, in `Listener::stands`.
use super::{
    far::{Back, ROOM},
    keep::{LEAD, Listener, Status},
    settings::lock,
    wire::{BLOCK, Block},
};
use rtrb::{Consumer, Producer};
use std::{
    collections::VecDeque,
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::Ordering::Relaxed,
        mpsc::{Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::Duration,
};

/// How often it looks for blocks. It is not woken, as the callback would have to call the
/// system for that.
const LOOK: Duration = Duration::from_micros(500);
/// So many blocks before it is needed an answer is not kept back any more.
const SOON: u64 = 4;

/// One that has begun to count anew so often does not get warm.
const AGAIN: u32 = 50;
/// How it stands with a helper: it gets the blocks beside another, it is heard, or neither any
/// more.
pub(crate) const BESIDE: u8 = 0;
pub(crate) const PLAYS: u8 = 1;
pub(crate) const OVER: u8 = 2;
/// So many that played before still have a say.
const PAST: usize = 4;

/// The way to one helper. What does not fit is late for it, and nobody waits.
pub(crate) struct Way {
    pub own: Arc<Listener>,
    pub to: SyncSender<Block>,
    /// The wish that it is for, if any. Without that wish it is not heard.
    pub wish: Option<u64>,
}
pub(crate) enum Word {
    /// An answer to the helper of this generation, or that one is of no use.
    Back(u64, Option<Box<Back>>),
    /// This one plays from now on, as nobody else does.
    Play(Way),
    /// This one is to go on in the place of the one that plays.
    Next(Way),
    /// It is not to any more. Answers whether it does already.
    Drop(u64, SyncSender<bool>),
    /// The one that plays has failed. Answers whether the next one goes on, as it was warm. If
    /// not it is given up too, and the blocks wait for another.
    Fail(SyncSender<bool>),
}
struct Coming {
    way: Way,
    /// What the callback was asked for the places of its controls with.
    ticket: u64,
    /// The block by which it has them all, and what comes behind its last answer since.
    mark: Option<u64>,
    seen: u64,
    /// It is heard from this block on, if it has an answer to that.
    cut: Option<u64>,
    /// How many blocks it has been given, and how often it began anew.
    had: u64,
    again: u32,
}
pub(crate) struct Giver {
    pub to: Consumer<Block>,
    from: Producer<Back>,
    status: Arc<Status>,
    /// The last wish. Whoever has another one takes this lock, and so does a change, so one of
    /// them is first.
    wish: Arc<Mutex<u64>>,
    /// With the first block that is heard of it.
    plays: Option<(Way, u64)>,
    next: Option<Coming>,
    /// Whoever played before, and the blocks that were heard of it.
    past: VecDeque<(u64, Range<u64>)>,
    /// The most blocks that one gets until it is warm, beside those that it needs for that.
    most: u64,
    /// Behind the last answer that was passed on.
    given: u64,
    /// The block that would go on without a gap, with its turn.
    follows: Option<(u64, u32)>,
    /// Answers of the one that plays from `Coming::cut` on.
    held: VecDeque<Back>,
}
impl Giver {
    pub fn new(
        to: Consumer<Block>,
        from: Producer<Back>,
        status: Arc<Status>,
        wish: Arc<Mutex<u64>>,
        rate: u32,
    ) -> Self {
        Self {
            to,
            from,
            status,
            wish,
            plays: None,
            next: None,
            past: VecDeque::new(),
            most: 2 * u64::from(rate) / BLOCK as u64,
            given: 0,
            follows: None,
            held: VecDeque::with_capacity(ROOM),
        }
    }
    /// Until nobody has a word for it any more.
    pub fn run(mut self, words: &Receiver<Word>) {
        loop {
            // Windows wakes a thread that waits for a word with a limit only every 15 ms, and
            // one that sleeps in time.
            let wait = match cfg!(windows) {
                true => {
                    thread::sleep(LOOK);
                    Duration::ZERO
                }
                false => LOOK,
            };
            match words.recv_timeout(wait) {
                Ok(word) => {
                    self.heed(word);
                    while let Ok(word) = words.try_recv() {
                        self.heed(word);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            while self.plays.is_some()
                && let Ok(block) = self.to.pop()
            {
                self.give(block);
            }
            self.look();
        }
    }
    /// Drops what cannot be back in time any more, and nothing else.
    pub fn catch_up(&mut self, now: u64) {
        while let Ok(block) = self.to.peek()
            && block.number.saturating_add(LEAD as u64) <= now
        {
            let _ = self.to.pop();
        }
    }
    fn ask(&self) -> u64 {
        self.status.helper.fetch_add(1, Relaxed) + 1
    }
    fn pass(&mut self, back: Back) {
        self.given = self.given.max(back.block.number + 1);
        // Without room it is too late anyway.
        let _ = self.from.push(back);
    }
    /// The next one begins to count anew. If a block has not come to it, it also needs all
    /// controls again.
    fn anew(&mut self, lost: bool) {
        let ticket = lost.then(|| self.ask());
        if let Some(next) = &mut self.next {
            next.again += u32::from(next.mark.is_some());
            (next.mark, next.cut) = (None, None);
            next.ticket = ticket.unwrap_or(next.ticket);
        }
        while let Some(back) = self.held.pop_front() {
            self.pass(back);
        }
    }
    fn give(&mut self, block: Block) {
        let (number, turn) = (block.number, block.turn);
        if self.follows.replace((number + 1, turn)) != Some((number, turn)) {
            self.anew(false);
        }
        if let Some(next) = &mut self.next {
            next.had += 1;
            if next.mark.is_none() && block.told == next.ticket {
                (next.mark, next.seen) = (Some(number), number);
            }
            if next.way.to.try_send(block).is_err() {
                self.anew(true);
            }
        }
        if let Some((plays, _)) = &self.plays {
            let rides = self.status.kept_from(plays.own.laid, &block.rides);
            let _ = plays.to.try_send(Block { rides, ..block });
        }
        let over = |n: &mut Coming| {
            n.cut.is_none() && (n.had > self.most + n.way.own.needs || n.again > AGAIN)
        };
        if let Some(next) = self.next.take_if(over) {
            next.way.own.stands.store(OVER, Relaxed);
        }
    }
    fn heed(&mut self, word: Word) {
        match word {
            Word::Back(of, back) => self.hear(of, back.map(|b| *b)),
            Word::Play(way) => {
                self.catch_up(self.status.now.load(Relaxed));
                self.ask();
                way.own.stands.store(PLAYS, Relaxed);
                (self.plays, self.follows) = (Some((way, 0)), None);
            }
            Word::Next(way) => {
                self.next = Some(Coming {
                    way,
                    ticket: 0,
                    mark: None,
                    seen: 0,
                    cut: None,
                    had: 0,
                    again: 0,
                });
                self.anew(true);
            }
            Word::Drop(of, say) => {
                let plays = |w: &Way| w.own.generation == of;
                let there = self.plays.as_ref().is_some_and(|p| plays(&p.0));
                if self.next.take_if(|n| plays(&n.way)).is_some() {
                    self.anew(false);
                }
                let _ = say.send(there);
            }
            Word::Fail(say) => {
                let warm = self.next.as_ref().and_then(|n| n.cut);
                let goes = warm.is_some_and(|cut| self.change(cut));
                if !goes {
                    (self.plays, self.next) = (None, None);
                }
                let _ = say.send(goes);
            }
        }
    }
    /// The next one plays from this block on, unless it is not wished any more.
    fn change(&mut self, from: u64) -> bool {
        let Some(next) = self.next.take() else {
            return false;
        };
        {
            let wish = lock(&self.wish);
            let wished = next.way.wish.is_none_or(|w| w == *wish);
            let stands = if wished { PLAYS } else { OVER };
            next.way.own.stands.store(stands, Relaxed);
            if !wished {
                drop(wish);
                self.anew(false);
                return false;
            }
        }
        if let Some((old, first)) = self.plays.replace((next.way, from)) {
            old.own.stands.store(OVER, Relaxed);
            // Its answers to earlier ones may still be on their way.
            self.past.push_back((old.own.generation, first..from));
            if self.past.len() > PAST {
                self.past.pop_front();
            }
        }
        self.held.clear();
        true
    }
    fn hear(&mut self, of: u64, back: Option<Back>) {
        let is = |w: &Way| w.own.generation == of;
        if let Some((_, first)) = self.plays.as_ref().filter(|p| is(&p.0)) {
            let Some(back) = back.filter(|b| b.block.number >= *first) else {
                return;
            };
            let cut = self.next.as_ref().and_then(|n| n.cut);
            return match cut.is_some_and(|c| back.block.number >= c) {
                true => self.held.push_back(back),
                false => self.pass(back),
            };
        }
        let Some(next) = self.next.as_mut().filter(|n| is(&n.way)) else {
            let past = |b: &Back| {
                self.past
                    .iter()
                    .any(|p| p.0 == of && p.1.contains(&b.block.number))
            };
            if let Some(back) = back.filter(past) {
                self.pass(back);
            }
            return;
        };
        let Some(back) = back else {
            return self.anew(true);
        };
        let number = back.block.number;
        let Some(mark) = next.mark.filter(|m| number >= *m) else {
            return;
        };
        if number != next.seen {
            return self.anew(true);
        }
        next.seen += 1;
        if next.cut == Some(number) {
            if self.change(number) {
                self.pass(back);
            }
        } else if next.cut.is_none() && next.seen > mark + next.way.own.needs {
            next.cut = Some(next.seen.max(self.given));
        }
    }
    fn look(&mut self) {
        let now = self.status.now.load(Relaxed);
        let first = self.held.front().map(|b| b.block.number);
        if first.is_some_and(|n| n + LEAD as u64 <= now + SOON) {
            self.anew(false);
        }
        // Where nobody plays there is nothing that could be heard of the change.
        if let (Some((plays, _)), Some(_)) = (&self.plays, &self.next)
            && self.status.rests()
            && self.to.is_empty()
            && plays.own.is_through()
        {
            self.anew(false);
            self.change(self.follows.map_or(0, |f| f.0));
        }
    }
}
