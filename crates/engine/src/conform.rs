//! Beat Detective after the cuts: clips on the bars and beats of the session.
use super::*;
use beat_detective::Passage;

/// How clips go to the bars and beats that they stand for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conform {
    /// How much of the way, in percent.
    pub strength: u8,
    /// Clips stay that are this near to their beat, in percent of half the way
    /// to the next one.
    pub exclude: Option<u8>,
    /// Every other 8th or 16th note comes later, at 100 percent as in a triplet.
    pub swing: Option<(u8, u8)>,
}
impl Session {
    /// How far each clip goes, by its sync point if it has one. `frame` tells
    /// where a place is in the session.
    pub fn conform_moves(
        &self,
        clips: &Clips,
        passage: &Passage,
        how: &Conform,
        frame: impl Fn(Place) -> u64,
    ) -> Result<ClipMoves> {
        if how.strength > 100 {
            return Err("choose a strength of up to 100 percent".into());
        }
        self.moves_to(clips, |at, ahead| {
            let (line, near) = passage.target(at, how.swing);
            if how.exclude.is_some_and(|p| near * 100. < f64::from(p)) {
                return Ok(at);
            }
            let to = frame(passage.place(line));
            Ok(quantize::toward(at, to, how.strength).max(ahead))
        })
    }
    pub fn conform_clips(&mut self, moves: &ClipMoves) -> Result<()> {
        self.displace(moves)
    }
}
