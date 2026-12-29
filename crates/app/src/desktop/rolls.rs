//! What plays before a take or a selection, and after it.

#[derive(Default)]
pub(super) struct Rolls {
    /// Frames before and after.
    pub amounts: [u64; 2],
    pub on: [bool; 2],
}
impl Rolls {
    /// Frames that play before and after, as far as that is wanted.
    pub fn active(&self) -> [u64; 2] {
        [0, 1].map(|n| if self.on[n] { self.amounts[n] } else { 0 })
    }
}
