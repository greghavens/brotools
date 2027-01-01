//! Where the samples lie that a block is filled with. Both ends that fill blocks use it.
use super::wire::{BLOCK, Places};
use brotools_engine::plugins::Now;

/// The last that was told, and how many samples came since.
#[derive(Default)]
pub(crate) struct Tale(Option<(Now, u32)>);
impl Tale {
    /// The next samples lie here. The first of them has this place in the block.
    pub fn tell(&mut self, now: Option<&Now>, at: usize, places: &mut Places) {
        let goes_on = match (&self.0, now) {
            (Some((old, after)), Some(now)) => old.leads_to(now, *after),
            (old, now) => old.is_none() && now.is_none(),
        };
        self.0 = now.map(|n| (*n, 0));
        // At the start of a block `step` does it.
        if at > 0
            && !goes_on
            && let Some(now) = now
        {
            places.note(at, now.spot(0));
        }
    }
    /// One sample more, for this place in the block.
    pub fn step(&mut self, at: usize, places: &mut Places) {
        debug_assert!(at < BLOCK);
        if at == 0 {
            places.clear();
            if let Some((now, after)) = &self.0 {
                places.note(0, now.spot(*after));
            }
        }
        if let Some((_, after)) = &mut self.0 {
            *after = after.saturating_add(1);
        }
    }
}
