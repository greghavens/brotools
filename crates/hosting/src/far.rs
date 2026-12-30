//! The end that the audio callback holds. It takes and frees no memory, and it
//! never waits.
use super::{
    Frame,
    keep::Status,
    wire::{BLOCK, Block},
};
use brotools_engine::plugins::Outside;
use rtrb::{Consumer, Producer};
use std::sync::{Arc, atomic::Ordering::Relaxed};

/// Blocks that can be on their way at once.
pub const ROOM: usize = 64;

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
    from: Consumer<Block>,
    status: Arc<Status>,
    /// How many blocks later one has to be back.
    lead: u64,
    /// The block that is being filled, and how far it is.
    fill: Block,
    at: usize,
    /// The number of the first block since the last jump.
    first: u64,
    /// What came back, by the end of its number.
    back: Box<[Block]>,
    /// What is heard now, or nothing if the dry signal is.
    heard: Option<Block>,
    dry: Dry,
    last: Frame,
    /// Where one of them follows the other, the step between them fades.
    step: Frame,
    fade: f32,
}
impl Far {
    /// `lead` is in blocks, and `late` all of the delay in frames.
    pub fn new(
        to: Producer<Block>,
        from: Consumer<Block>,
        status: Arc<Status>,
        lead: usize,
        late: usize,
    ) -> Self {
        Self {
            to,
            from,
            status,
            lead: lead as u64,
            fill: Block {
                number: 0,
                ..Block::default()
            },
            at: 0,
            first: 0,
            back: vec![Block::default(); ROOM].into(),
            heard: None,
            dry: Dry {
                line: vec![[0.; 2]; late].into(),
                at: 0,
                valid: 0,
            },
            last: [0.; 2],
            step: [0.; 2],
            fade: 0.,
        }
    }
    /// Chooses what is heard for the next block.
    fn turn_over(&mut self) {
        for _ in 0..ROOM {
            let Ok(block) = self.from.pop() else { break };
            self.back[(block.number % ROOM as u64) as usize] = block;
        }
        let was = self.heard.is_some();
        // Until the first can be back there is nothing to hear.
        let due = self.fill.number.checked_sub(self.lead);
        let due = due.filter(|n| *n >= self.first);
        self.heard = due.and_then(|number| {
            let block = self.back[(number % ROOM as u64) as usize];
            (block.number == number && block.turn == self.fill.turn).then_some(block)
        });
        if due.is_some() && self.heard.is_none() {
            self.status.missed.fetch_add(1, Relaxed);
        }
        // The very first follows silence, which it does not have to come out of.
        let follows = due.is_some_and(|n| n > self.first);
        if follows && was != self.heard.is_some() {
            self.fade = 1.;
        }
    }
}
impl Outside for Far {
    fn run(&mut self, audio: &mut [Frame]) {
        for frame in audio {
            if self.at == 0 {
                self.turn_over();
            }
            self.fill.audio[self.at] = *frame;
            let dry = self.dry.step(*frame);
            let mut new = self.heard.as_ref().map_or(dry, |b| b.audio[self.at]);
            if self.fade > 0. {
                if self.fade == 1. {
                    self.step = [0, 1].map(|ch| self.last[ch] - new[ch]);
                }
                for (x, step) in new.iter_mut().zip(self.step) {
                    *x += step * self.fade;
                }
                self.fade = (self.fade - 1. / BLOCK as f32).max(0.);
            }
            self.last = new;
            *frame = new;
            self.at += 1;
            if self.at == BLOCK {
                self.at = 0;
                // Without room it counts as late when its time comes.
                let _ = self.to.push(self.fill);
                self.fill.number += 1;
            }
        }
    }
    fn reset(&mut self) {
        // What was begun is not sent, and what is on its way not heard.
        self.fill.turn = self.fill.turn.wrapping_add(1);
        self.fill.number += 1;
        self.first = self.fill.number;
        (self.at, self.heard) = (0, None);
        (self.dry.at, self.dry.valid) = (0, 0);
        (self.last, self.fade) = ([0.; 2], 0.);
    }
}
impl Drop for Far {
    fn drop(&mut self) {
        self.status.gone.store(true, Relaxed);
    }
}
