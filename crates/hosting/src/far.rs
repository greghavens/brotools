//! The end that the audio callback holds. It takes and frees no memory, and it
//! never waits.
use super::{
    Frame,
    drive::Drive,
    keep::{Status, seconds},
    notes::Player,
    told::Tale,
    wire::{BLOCK, Block},
};
use brotools_engine::plugins::{Act, Now, Outside};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{Arc, atomic::Ordering::Relaxed};

/// Blocks that can be on their way at once.
pub const ROOM: usize = 64;

/// A block that came back.
#[derive(Clone, Copy, Default)]
pub(crate) struct Back {
    pub block: Block,
    /// The first of those that the plug-in got without a gap up to this one.
    pub from: u64,
}
/// What went in, as late as the plug-in and its way take together. It is heard
/// in place of a block that did not come back in time.
struct Dry {
    line: Box<[Frame]>,
    at: usize,
    /// Written since the last jump.
    valid: usize,
}
impl Dry {
    fn step(&mut self, x: Frame) -> Frame {
        let Some(place) = self.line.get_mut(self.at) else {
            return x;
        };
        let old = std::mem::replace(place, x);
        self.at = (self.at + 1) % self.line.len();
        if self.valid < self.line.len() {
            self.valid += 1;
            return [0.; 2];
        }
        old
    }
}
pub struct Far {
    to: Producer<Block>,
    from: Consumer<Back>,
    status: Arc<Status>,
    /// How many blocks later one has to be back.
    lead: u64,
    /// Behind a gap, how many blocks the delay of the plug-in itself still hides.
    warm: u64,
    /// The block that is being filled, and how far it is.
    fill: Block,
    at: usize,
    tale: Tale,
    /// The number of the first block since the last jump.
    first: u64,
    /// What came back, by the end of its number.
    back: Box<[Back]>,
    /// What is heard now, or nothing if the dry signal is.
    heard: Option<Block>,
    dry: Dry,
    /// How far the last frame heard was from the dry one.
    apart: Frame,
    /// What is left of the one that was heard before, from one down to nothing.
    fade: f32,
    rate: u32,
    rests: bool,
    drive: Drive,
    notes: Player,
    /// Which request for the places of all controls it has heard last.
    helper: u64,
    /// The sound for its key input goes along.
    pub keyed: bool,
    /// Its helper is still open as it was before its key input changed.
    pub old: bool,
}
impl Far {
    /// `lead` is in blocks, and `late` all of the delay in frames.
    pub fn new(
        to: Producer<Block>,
        from: Consumer<Back>,
        status: Arc<Status>,
        lead: usize,
        late: usize,
        rate: u32,
    ) -> Self {
        Self {
            to,
            from,
            status,
            lead: lead as u64,
            warm: late.saturating_sub(lead * BLOCK).div_ceil(BLOCK) as u64,
            fill: Block {
                number: 0,
                ..Block::default()
            },
            at: 0,
            tale: Tale::default(),
            first: 0,
            back: vec![Back::default(); ROOM].into(),
            heard: None,
            dry: Dry {
                line: vec![[0.; 2]; late].into(),
                at: 0,
                valid: 0,
            },
            apart: [0.; 2],
            fade: 0.,
            rate,
            rests: false,
            drive: Drive::default(),
            notes: Player::default(),
            helper: 0,
            keyed: false,
            old: false,
        }
    }
    /// Goes on with the helper that another has played, if there are these from that.
    pub fn go_on(&mut self, turn: u32, number: u64) {
        (self.fill.turn, self.fill.number) = (turn, number);
        self.begin();
    }
    /// What was begun is not sent, and what is on its way not heard.
    fn begin(&mut self) {
        self.fill.turn = self.fill.turn.wrapping_add(1);
        self.fill.number += 1;
        self.first = self.fill.number;
        // Whatever was on its way may be lost.
        self.drive.end(&mut self.fill.rides, false);
        self.drive.forget();
        self.notes.reset(&mut self.fill.notes, self.first);
        (self.at, self.heard) = (0, None);
        (self.apart, self.fade) = ([0.; 2], 0.);
    }
    /// Chooses what is heard for the next block.
    fn turn_over(&mut self) {
        self.status.now.store(self.fill.number, Relaxed);
        let helper = self.status.helper.load(Relaxed);
        if std::mem::replace(&mut self.helper, helper) != helper {
            self.drive.forget();
            self.notes.again();
        }
        for _ in 0..ROOM {
            let Ok(back) = self.from.pop() else { break };
            if back.block.turn == self.fill.turn {
                self.notes.heard(back.from);
            }
            self.back[(back.block.number % ROOM as u64) as usize] = back;
        }
        let was = self.heard.is_some();
        // Until the first can be back there is nothing to hear.
        let due = self.fill.number.checked_sub(self.lead);
        let due = due.filter(|n| *n >= self.first);
        self.heard = due.and_then(|number| {
            let Back { block, from } = self.back[(number % ROOM as u64) as usize];
            // Behind a gap the plug-in first gives what it has not heard.
            let whole = from == self.first || number >= from.saturating_add(self.warm);
            (block.number == number && block.turn == self.fill.turn && whole).then_some(block)
        });
        if due.is_some() && self.heard.is_none() {
            self.status.miss();
            self.drive.forget();
        }
        // The very first follows silence, which it does not have to come out of.
        let follows = due.is_some_and(|n| n > self.first);
        if follows && was != self.heard.is_some() {
            self.fade = 1.;
        }
    }
}
/// What the key input gets with this sample of the block.
pub(crate) fn heed(block: &mut Block, at: usize, key: Option<&Frame>) {
    if let (Some(all), Some(key)) = (&mut block.key, key) {
        all[at] = key.map(|x| if x.is_finite() { x } else { 0. });
    }
}
impl Outside for Far {
    fn run(&mut self, audio: &mut [Frame]) {
        self.run_keyed(audio, None);
    }
    fn run_keyed(&mut self, audio: &mut [Frame], key: Option<&[Frame]>) {
        if self.rests {
            audio.iter_mut().for_each(|x| *x = self.dry.step(*x));
            return;
        }
        for (n, frame) in audio.iter_mut().enumerate() {
            if self.at == 0 {
                self.fill.key = self.keyed.then_some([[0.; 2]; BLOCK]);
                self.turn_over();
                self.drive.begin(&mut self.fill.rides);
                self.notes.begin(&mut self.fill.notes, self.fill.number);
                let through = self.drive.is_through() && self.notes.is_through();
                self.fill.told = if through { self.helper } else { 0 };
            }
            self.tale.step(self.at, &mut self.fill.places);
            self.fill.audio[self.at] = *frame;
            heed(&mut self.fill, self.at, key.and_then(|k| k.get(n)));
            let dry = self.dry.step(*frame);
            *frame = match &self.heard {
                // Both are there, and one goes over into the other.
                Some(block) => {
                    let new = block.audio[self.at];
                    let new = [0, 1].map(|c| new[c] + (dry[c] - new[c]) * self.fade);
                    self.apart = [0, 1].map(|c| new[c] - dry[c]);
                    new
                }
                // Only how far apart they were is known, and that fades.
                None => [0, 1].map(|c| dry[c] + self.apart[c] * self.fade),
            };
            self.fade = (self.fade - 1. / BLOCK as f32).max(0.);
            self.at += 1;
            if self.at == BLOCK {
                self.at = 0;
                // Without room it counts as late when its time comes.
                let taken = self.to.push(self.fill).is_ok();
                self.drive.end(&mut self.fill.rides, taken);
                self.notes.end(&mut self.fill.notes, taken);
                self.fill.number += 1;
            }
        }
    }
    fn drive(&mut self, ids: &[u32]) {
        self.drive = Drive::new(ids);
    }
    fn ride(&mut self, n: usize, spot: f32) {
        self.drive.ride(&mut self.fill.rides, n, self.at, spot);
    }
    fn cue(&mut self, act: Act) {
        self.notes.cue(act, self.at, &mut self.fill.notes);
    }
    fn hush(&mut self) {
        self.notes.hush(self.at, &mut self.fill.notes);
    }
    fn tell(&mut self, now: Option<&Now>) {
        self.tale.tell(now, self.at, &mut self.fill.places);
    }
    fn ready(&self) -> bool {
        self.status.is_ready()
    }
    fn tail(&self) -> Option<f64> {
        let tail = self.status.tail.load(Relaxed);
        (tail > 0).then(|| seconds(tail, self.rate))
    }
    fn keeps_pace(&self) -> bool {
        true
    }
    fn rest(&mut self, on: bool) {
        if std::mem::replace(&mut self.rests, on) && !on {
            // The dry signal goes on, and the plug-in begins with the next block.
            self.begin();
        }
    }
    fn fault(&self) -> Option<&str> {
        let late = self.status.missed() > 0;
        match self.old {
            true => Some("a plug-in is still open as it was before its key input changed"),
            false => late.then_some("a plug-in did not answer in time"),
        }
    }
    fn failed(&self) -> Option<String> {
        // It leaves out what is late, which no file may.
        Some("a plug-in was prepared to be heard, not to be written".into())
    }
    fn reset(&mut self) {
        self.begin();
        (self.dry.at, self.dry.valid) = (0, 0);
    }
}
impl Drop for Far {
    fn drop(&mut self) {
        // For the next to play, if the helper stays for its window.
        let to = std::mem::replace(&mut self.to, RingBuffer::new(1).0);
        let from = std::mem::replace(&mut self.from, RingBuffer::new(1).1);
        self.status
            .put_down(to, from, (self.fill.turn, self.fill.number));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAD: usize = 2;
    struct Desk {
        far: Far,
        asked: Consumer<Block>,
        answer: Producer<Back>,
    }
    impl Desk {
        fn new(own: usize) -> Self {
            let (to, asked) = RingBuffer::new(ROOM);
            let (answer, from) = RingBuffer::new(ROOM);
            let far = Far::new(to, from, Arc::default(), LEAD, LEAD * BLOCK + own, 48_000);
            Self { far, asked, answer }
        }
        /// Plays a block and answers it with `made`, if there is something.
        fn turn(&mut self, x: [Frame; BLOCK], made: Option<([Frame; BLOCK], u64)>) -> Vec<f32> {
            let mut audio = x;
            self.far.run(&mut audio);
            let mut block = self.asked.pop().unwrap();
            if let Some((audio, from)) = made {
                block.audio = audio;
                assert!(self.answer.push(Back { block, from }).is_ok());
            }
            audio.iter().map(|f| f[0]).collect()
        }
    }
    fn impulse(level: f32) -> [Frame; BLOCK] {
        let mut all = [[0.; 2]; BLOCK];
        all[0] = [level; 2];
        all
    }
    #[test]
    fn a_change_between_the_two_leaves_no_trace_of_a_click() {
        let mut desk = Desk::new(0);
        let silent = [[0.; 2]; BLOCK];
        // Heard, missing with an impulse, and heard again with an impulse.
        let ins = [silent, impulse(1.), impulse(1.), silent, silent, silent];
        let made = [
            Some(silent),
            None,
            Some(impulse(0.5)),
            Some(silent),
            None,
            None,
        ];
        let out = (0..6).flat_map(|n| desk.turn(ins[n], made[n].map(|m| (m, 0))));
        let out = out.collect::<Vec<_>>();
        for (n, x) in out.iter().enumerate() {
            let wanted = if n == 3 * BLOCK || n == 4 * BLOCK {
                1.
            } else {
                0.
            };
            assert_eq!(*x, wanted, "{n}");
        }
    }
    #[test]
    fn a_steady_signal_moves_smoothly_both_ways() {
        let mut desk = Desk::new(0);
        let mut out = vec![];
        for n in 0..9 {
            let made = (n != 3 && n != 4).then_some(([[0.5; 2]; BLOCK], 0));
            out.extend(desk.turn([[1.; 2]; BLOCK], made));
        }
        let out = &out[LEAD * BLOCK..];
        for (n, pair) in out.windows(2).enumerate() {
            assert!((pair[1] - pair[0]).abs() < 0.005, "{n} {pair:?}");
        }
        assert!(out.contains(&1.) && out[6 * BLOCK] == 0.5);
    }
    #[test]
    fn behind_a_gap_it_is_heard_once_its_own_delay_is_filled() {
        // Late by one block and one frame, so by two.
        let mut desk = Desk::new(BLOCK + 1);
        let made = |from| Some(([[0.5; 2]; BLOCK], from));
        for n in 0..12_u64 {
            // Block 4 is lost on the way, and 5 begins anew.
            let answer = if n == 4 {
                None
            } else {
                made(if n < 4 { 0 } else { 5 })
            };
            desk.turn([[1.; 2]; BLOCK], answer);
            let heard = desk.far.heard.is_some();
            let due = n.checked_sub(LEAD as u64);
            let wanted = due.is_some_and(|d| !(4..7).contains(&d));
            assert_eq!(heard, wanted, "{n}");
        }
        assert_eq!(desk.far.status.missed(), 3);
    }
}
