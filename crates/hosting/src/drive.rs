//! Where the controls of a plug-in are to be that automation moves, on the side of Bro
//! Tools. What counts is the last place of each, and a block only takes along what has
//! changed since the plug-in was told. It is all made ahead of playback.
use super::wire::{MOVES, Rides};
use std::collections::VecDeque;

struct Target {
    id: u32,
    /// Nobody knows yet where it is to be while that is no number.
    spot: f32,
    /// The plug-in still has to be told.
    owed: bool,
    /// Its last move in the block that is being filled.
    last: Option<u8>,
}
#[derive(Default)]
pub(crate) struct Drive {
    all: Vec<Target>,
    /// Those that are owed, in the order in which they have waited. Each is in it once.
    queue: VecDeque<usize>,
    /// Whose the moves of the block are.
    whose: [usize; MOVES],
}
impl Drive {
    pub fn new(ids: &[u32]) -> Self {
        let target = |id: &u32| Target {
            id: *id,
            spot: f32::NAN,
            owed: false,
            last: None,
        };
        Self {
            all: ids.iter().map(target).collect(),
            queue: VecDeque::with_capacity(ids.len()),
            whose: [0; MOVES],
        }
    }
    fn owe(&mut self, n: usize) {
        let own = &mut self.all[n];
        if !own.spot.is_nan() && !std::mem::replace(&mut own.owed, true) {
            self.queue.push_back(n);
        }
    }
    /// The plug-in may stand anywhere by now.
    pub fn forget(&mut self) {
        (0..self.all.len()).for_each(|n| self.owe(n));
    }
    /// Whether the plug-in has been told all that it is to know.
    pub fn is_through(&self) -> bool {
        self.queue.is_empty()
    }
    fn add(&mut self, rides: &mut Rides, n: usize, at: usize) -> bool {
        let own = &mut self.all[n];
        if let Some(last) = own
            .last
            .filter(|last| rides.all()[usize::from(*last)].1 == at as u8)
        {
            rides.turn(last.into(), own.spot);
            return true;
        }
        let Some(place) = rides.add(own.id, at, own.spot) else {
            return false;
        };
        own.last = Some(place as u8);
        self.whose[place] = n;
        true
    }
    /// This one goes there from this sample of the block on.
    pub fn ride(&mut self, rides: &mut Rides, n: usize, at: usize, spot: f32) {
        self.all[n].spot = spot;
        // One that waits goes with the next block, with its place by then.
        if !self.all[n].owed && !self.add(rides, n, at) {
            self.owe(n);
        }
    }
    /// A block begins, with those that have waited longest.
    pub fn begin(&mut self, rides: &mut Rides) {
        while let Some(&n) = self.queue.front() {
            if !self.add(rides, n, 0) {
                break;
            }
            self.all[n].owed = false;
            self.queue.pop_front();
        }
    }
    /// The block is on its way, or goes nowhere.
    pub fn end(&mut self, rides: &mut Rides, taken: bool) {
        for place in 0..rides.all().len() {
            let n = self.whose[place];
            self.all[n].last = None;
            if !taken {
                self.owe(n);
            }
        }
        rides.clear();
    }
}
