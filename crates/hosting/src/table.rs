//! The controls of a plug-in as the thread of its audio uses them. Whoever makes one is
//! another thread, which also keeps it until nobody else has it. So the audio takes up a
//! new one and lets go of the old one without any memory coming or going.
use super::{
    helper::News,
    wire::{Knob, listed},
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

/// When a table was made.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stamp {
    /// Grows from one table of a plug-in to the next.
    pub number: u64,
    /// The last edit that the plug-in had by then. What came later is not in the table.
    pub seen: u64,
}
#[derive(Debug)]
pub struct Table {
    pub stamp: Stamp,
    knobs: Vec<Knob>,
    /// Their places by their numbers.
    by: HashMap<u32, usize>,
    /// Where each stands by now.
    now: Box<[AtomicU64]>,
    /// The edit that put it there.
    edits: Box<[AtomicU64]>,
    /// How many make no sense.
    pub omitted: u32,
    /// What Bro Tools is told of them.
    pub(crate) body: Option<Arc<[u8]>>,
}
impl Table {
    pub fn new(knobs: Vec<Knob>, omitted: u32, stamp: Stamp) -> Self {
        let now = knobs.iter().map(|k| AtomicU64::new(k.now.to_bits()));
        Self {
            by: knobs.iter().enumerate().map(|(n, k)| (k.id, n)).collect(),
            now: now.collect(),
            edits: knobs.iter().map(|_| AtomicU64::new(0)).collect(),
            stamp,
            body: listed(&knobs),
            knobs,
            omitted,
        }
    }
    /// All of them as they stand by now.
    pub fn all(&self) -> Vec<Knob> {
        let all = self.knobs.iter().enumerate();
        let all = all.map(|(n, k)| Knob {
            now: self.now(n),
            ..k.clone()
        });
        all.collect()
    }
    pub fn get(&self, place: usize) -> Option<&Knob> {
        self.knobs.get(place)
    }
    pub fn place(&self, id: u32) -> Option<usize> {
        self.by.get(&id).copied()
    }
    pub fn now(&self, place: usize) -> f64 {
        f64::from_bits(self.now[place].load(Relaxed))
    }
    /// It stands there from this edit on.
    pub fn stand(&self, place: usize, value: f64, edit: u64) {
        self.edits[place].store(edit, Relaxed);
        self.now[place].store(value.to_bits(), Relaxed);
    }
    /// The place of a control that a hand sets, and what it takes of that. See
    /// `wire::accepted`.
    pub fn accepts(&self, id: u32, value: f64) -> Option<(usize, f64)> {
        let place = self.place(id)?;
        let knob = self.knobs.get(place).filter(|k| !k.kind.shows)?;
        Some((place, knob.fits(value)))
    }
    /// Takes the place of another one. Tells what is different by now.
    pub fn follow(self: &Arc<Self>, old: &Self, news: &mut Vec<News>) {
        let alike = |(a, b): (&Knob, &Knob)| {
            (a.id, a.least, a.most, a.start, a.kind) == (b.id, b.least, b.most, b.start, b.kind)
                && (&a.name, &a.group, &a.words) == (&b.name, &b.group, &b.words)
        };
        let both = self.knobs.iter().zip(&old.knobs);
        if self.knobs.len() != old.knobs.len() || !both.into_iter().all(alike) {
            news.push(News::Knobs(self.clone()));
        }
        for (n, knob) in self.knobs.iter().enumerate() {
            let Some(before) = old.place(knob.id) else {
                continue;
            };
            let edit = old.edits[before].load(Relaxed);
            if edit > self.stamp.seen {
                self.stand(n, knob.fits(old.now(before)), edit);
                continue;
            }
            let now = self.now(n);
            if old.now(before) != now {
                news.push(News::Moved(knob.id, now));
            }
        }
    }
}
