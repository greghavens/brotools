//! Short transitions on explicit transport commands. Offline bounces bypass this.
#[derive(Default)]
pub(crate) struct Transition {
    last: [f32; 2],
    origin: [f32; 2],
    length: usize,
    remaining: usize,
}

/// Far beyond anything that is mixed, but a fade from it still ends smoothly.
const MOST: f32 = 16.;
impl Transition {
    pub fn restart(&mut self, rate: u32) {
        self.origin = self.last;
        self.length = (rate / 200).max(1) as usize;
        self.remaining = self.length;
    }

    pub fn finished(&self) -> bool {
        self.remaining == 0
    }

    /// How much of what was before is in this frame from now.
    pub fn left(&self, frame: usize) -> f32 {
        self.remaining.saturating_sub(frame + 1) as f32 / self.length.max(1) as f32
    }

    pub fn apply(&mut self, frames: &mut [[f32; 2]]) {
        for sample in frames.iter_mut().take(self.remaining) {
            self.remaining -= 1;
            let fraction = self.remaining as f32 / self.length as f32;
            for (v, origin) in sample.iter_mut().zip(self.origin) {
                *v = origin * fraction + *v * (1. - fraction);
            }
        }
        if let Some(last) = frames.last() {
            // Not at full scale: only what the device gets in the end is held there,
            // and that can be less once sides or outputs come together.
            self.last = last.map(|x| {
                if x.is_finite() {
                    x.clamp(-MOST, MOST)
                } else {
                    0.
                }
            });
        }
    }
}

/// The same for the outputs of a player beside the master, one for each.
#[derive(Default)]
pub(crate) struct Beside(Vec<Transition>);
impl Beside {
    /// Has the player keep them for blocks of up to `most` frames.
    pub fn new(player: &mut brotools_engine::Player, most: usize) -> Self {
        player.open_outputs(most);
        Self(player.placed().map(|_| Transition::default()).collect())
    }
    pub fn restart(&mut self, rate: u32) {
        self.0.iter_mut().for_each(|t| t.restart(rate));
    }
    pub fn apply(&mut self, player: &mut brotools_engine::Player) {
        for (own, frames) in self.0.iter_mut().zip(player.placed_mut()) {
            own.apply(frames);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sides_beyond_full_scale_fade_from_where_they_were() {
        let mut f = Transition::default();
        // A device with one channel for both hears a level of 0.5.
        f.apply(&mut [[1.5, -0.5]]);
        f.restart(48000);
        let mut silence = [[0.; 2]; 240];
        f.apply(&mut silence);
        let heard = silence.map(|x| (x[0] + x[1]) / 2.);
        assert!((heard[0] - 0.5).abs() < 0.01);
        assert!(heard.windows(2).all(|w| (w[1] - w[0]).abs() < 0.01));
        assert_eq!(heard[239], 0.);
        f.apply(&mut [[f32::INFINITY, f32::NAN]]);
        f.restart(48000);
        let mut silence = [[0.; 2]; 240];
        f.apply(&mut silence);
        assert_eq!(silence, [[0.; 2]; 240]);
    }
    #[test]
    fn crossfade_preserves_progress_through_repeated_commands() {
        let mut f = Transition::default();
        f.apply(&mut [[1., -1.]]);
        f.restart(48000);
        let mut silence = [[0.; 2]; 120];
        f.apply(&mut silence);
        assert_eq!(silence[119], [0.5, -0.5]);
        assert!(!f.finished());
        f.restart(48000);
        let mut next = [[-0.5, 0.5]; 260];
        for part in next.chunks_mut(13) {
            f.apply(part);
        }
        assert_eq!(next[119], [0., 0.]);
        assert_eq!(next[239], [-0.5, 0.5]);
        assert!(f.finished());
    }
}
