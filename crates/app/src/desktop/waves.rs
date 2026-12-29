//! How the waveforms of clips are drawn.
use super::*;
use brotools_engine::Clip;

/// The choices of View > Waveforms.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Waves {
    /// Root mean square in place of the highest sample.
    pub power: bool,
    pub rectified: bool,
    pub outlines: bool,
    pub overlapped: bool,
}
/// The waveforms of every clip of every track, one per side.
pub(super) type Tiles = Vec<Vec<Vec<WaveTile>>>;

pub(super) fn tiles(
    doc: &Session,
    path: &Path,
    pool: &mut MediaPool,
    power: bool,
) -> Result<Tiles> {
    let mut all = Vec::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        let own = t.clips.iter().map(|c| {
            let tiles = match power {
                true => pool.power_tiles(path, doc.sample_rate, c, 8192),
                false => pool.peak_tiles(path, doc.sample_rate, c, 8192),
            };
            // What does not play may be missing.
            match doc.is_active(i) {
                true => tiles,
                false => Ok(tiles.unwrap_or_default()),
            }
        });
        all.push(own.collect::<Result<Vec<_>>>()?);
    }
    Ok(all)
}
/// The lowest and highest value of a waveform from one bin to another.
fn reach(tile: &[[f32; 2]], bins: std::ops::RangeInclusive<usize>, power: bool) -> [f32; 2] {
    let part = &tile[bins];
    if power {
        let sum = part.iter().map(|v| v[1] * v[1]).sum::<f32>();
        let mean = (sum / part.len() as f32).sqrt();
        return [-mean, mean];
    }
    part.iter()
        .fold([0.; 2], |[l, h], v| [l.min(v[0]), h.max(v[1])])
}
/// Both have a fade where one takes over from the other.
pub(super) fn crossed(a: &Clip, b: &Clip) -> bool {
    let (a, b) = if a.start <= b.start { (a, b) } else { (b, a) };
    let ends = |c: &Clip| c.start.saturating_add(c.frames);
    b.start < ends(a)
        && ends(a) < ends(b)
        && a.fades.is_some_and(|f| f.fade_out > 0)
        && b.fades.is_some_and(|f| f.fade_in > 0)
}

/// One clip as it lies on the timeline.
pub(super) struct Wave<'a> {
    pub clip: &'a Clip,
    pub sides: &'a [WaveTile],
    /// All of the clip, also what is out of view.
    pub whole: Rect,
    pub ink: C,
}
impl<'a> Wave<'a> {
    /// From the peaks or the powers of all clips, as the view asks for.
    pub fn new(
        [peaks, powers]: [&'a Tiles; 2],
        how: Waves,
        (track, clip): (usize, &'a Clip),
        at: usize,
        (whole, ink): (Rect, C),
    ) -> Self {
        let close = whole.width() >= clip.frames as f32;
        let from = if how.power && !close { powers } else { peaks };
        let sides = from.get(track).and_then(|t| t.get(at));
        Self {
            clip,
            sides: sides.map_or(&[], Vec::as_slice),
            whole,
            ink,
        }
    }
    /// Draw the part of the clip in `rect`.
    pub fn paint(&self, p: &egui::Painter, rect: Rect, how: Waves) {
        let (clip, whole) = (self.clip, self.whole);
        // Single samples always show as they are.
        let close = whole.width() >= clip.frames as f32;
        let how = if close { Waves::default() } else { how };
        let part = |px: f32| f64::from(((px - whole.left()) / whole.width()).clamp(0., 1.));
        let tall = rect.height() / self.sides.len().max(1) as f32;
        let fill = match how.outlines {
            true => self.ink.gamma_multiply(0.5),
            false => self.ink,
        };
        // Left lies above right.
        for (n, tile) in self.sides.iter().enumerate() {
            let top = rect.top() + n as f32 * tall;
            let (base, high) = match how.rectified {
                true => (top + tall - 1., tall - 4.),
                false => (top + tall / 2., tall / 2. - 2.),
            };
            p.hline(rect.x_range(), base, Stroke::new(1_f32, self.ink));
            let bin = |px: f32| ((part(px) * tile.len() as f64) as usize).min(tile.len() - 1);
            let mut edges = [Vec::new(), Vec::new()];
            for px in rect.left() as i32..rect.right().ceil() as i32 {
                let px = px as f32;
                let [lo, hi] = reach(tile, bin(px)..=bin(px + 1.), how.power);
                let into = (part(px) * clip.frames as f64) as u64;
                let source = clip.offset + into.min(clip.frames - 1);
                let gain = clip.gain.abs()
                    * clip_view::line(&clip.props.line, source)
                    * clip.fades.map_or(1., |f| f.level(source));
                let (lo, hi) = ((lo * gain).max(-1.), (hi * gain).min(1.));
                let (lo, hi) = match how.rectified {
                    true => (0., hi.max(-lo)),
                    false => (lo, hi),
                };
                let (upper, lower) = (base - hi * high, base - lo * high);
                p.vline(px, upper..=lower, Stroke::new(1_f32, fill));
                if how.outlines {
                    edges[0].push(pos2(px, upper));
                    edges[1].push(pos2(px, lower));
                }
            }
            for edge in edges.into_iter().filter(|e| e.len() > 1) {
                p.line(edge, Stroke::new(1_f32, self.ink));
            }
        }
    }
}

impl Studio {
    pub(super) fn waves_menu(&mut self, ui: &mut egui::Ui) {
        let was = self.waves.power;
        ui.radio_value(&mut self.waves.power, false, "Peak");
        ui.radio_value(&mut self.waves.power, true, "Power");
        ui.separator();
        ui.checkbox(&mut self.waves.rectified, "Rectified");
        ui.checkbox(&mut self.waves.outlines, "Outlines");
        ui.checkbox(&mut self.waves.overlapped, "Overlapped Crossfades");
        if self.waves.power != was {
            self.measure_power();
        }
    }
    /// Peaks are always at hand, as they show when looking at single samples.
    fn measure_power(&mut self) {
        self.powers.clear();
        let Some(doc) = self.doc.as_ref().filter(|_| self.waves.power) else {
            return;
        };
        match tiles(doc, &self.path, &mut self.pool, true) {
            Ok(tiles) => self.powers = tiles,
            Err(e) => {
                self.waves.power = false;
                self.status = format!("Power waveforms are not available: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::tests::Window;
    use super::*;
    use brotools_engine::Fades;

    #[test]
    fn pixels_take_the_highest_or_the_mean() {
        let tile = [[-0.8, 0.6], [-0.6, 0.8]];
        assert_eq!(reach(&tile, 0..=1, false), [-0.8, 0.8]);
        let [lo, hi] = reach(&tile, 0..=1, true);
        assert!((hi - 0.5_f32.sqrt()).abs() < 1e-6 && lo == -hi);
    }
    fn first(window: &Window, whole: Rect) -> Wave<'_> {
        let studio = &window.studio;
        let clip = &studio.doc.as_ref().unwrap().tracks[0].clips[0];
        let tiles = [&studio.peaks, &studio.powers];
        Wave::new(tiles, studio.waves, (0, clip), 0, (whole, C::RED))
    }
    /// Top and bottom of the lines that make up one waveform.
    fn drawn(window: &mut Window, how: Waves) -> (Vec<[f32; 2]>, usize) {
        window.studio.waves = how;
        window.studio.measure_power();
        let whole = Rect::from_min_size(pos2(0., 0.), vec2(100., 100.));
        let ctx = window.ctx.clone();
        let out = ctx.run(Default::default(), |ctx| {
            let p = ctx.debug_painter();
            first(window, whole).paint(&p, whole, how);
        });
        let (mut bars, mut lines) = (Vec::new(), 0);
        for s in out.shapes {
            match s.shape {
                egui::Shape::LineSegment { points: [a, b], .. } if a.x == b.x => {
                    bars.push([a.y.min(b.y), a.y.max(b.y)]);
                }
                egui::Shape::Path(_) => lines += 1,
                _ => {}
            }
        }
        (bars, lines)
    }
    #[test]
    fn every_view_draws_the_clip_its_own_way() -> Result<()> {
        // Every sample of the clip has the same positive value.
        let level = 8_000. / 32_768.;
        let mut window = Window::new()?;
        let near = |bars: &[[f32; 2]], top: f32, bottom: f32| {
            assert!(bars.len() >= 100);
            for [a, b] in bars {
                assert!((a - top).abs() < 0.1 && (b - bottom).abs() < 0.1, "{a} {b}");
            }
        };
        let mut how = Waves::default();
        let (bars, lines) = drawn(&mut window, how);
        near(&bars, 50. - 48. * level, 50.);
        assert_eq!(lines, 0);
        how.power = true;
        let (bars, _) = drawn(&mut window, how);
        near(&bars, 50. - 48. * level, 50. + 48. * level);
        how.rectified = true;
        let (bars, _) = drawn(&mut window, how);
        near(&bars, 99. - 96. * level, 99.);
        how.outlines = true;
        assert_eq!(drawn(&mut window, how).1, 2);
        Ok(())
    }
    #[test]
    fn power_follows_edits_and_single_samples_show_peaks() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.waves.power = true;
        window.studio.measure_power();
        window.studio.selection = Some((0, 0));
        window.studio.cursor = 12_000;
        window.studio.run(Action::Split)?;
        assert_eq!(window.studio.powers[0].len(), 2);
        window.frame(vec![]);
        let at = |wide| Rect::from_min_size(pos2(0., 0.), vec2(wide, 100.));
        let low = |wide| first(&window, at(wide)).sides[0][0][0];
        assert!(low(100.) < -0.2 && low(12_000.) == 0.);
        Ok(())
    }
    #[test]
    fn only_fades_into_each_other_are_crossfades() {
        let clip = |start: u64, fade_in, fade_out| {
            let clip = serde_json::json!({"media": "a.wav", "start": start, "offset": 0,
                "frames": 100, "gain": 1.});
            let mut clip = serde_json::from_value::<Clip>(clip).unwrap();
            clip.fades = Some(Fades {
                in_shape: Default::default(),
                out_shape: Default::default(),
                first: 0,
                end: 100,
                fade_in,
                fade_out,
            });
            clip
        };
        let (a, b) = (clip(0, 0, 20), clip(80, 20, 0));
        assert!(crossed(&a, &b) && crossed(&b, &a));
        assert!(!crossed(&a, &clip(80, 0, 0)));
        assert!(!crossed(&a, &clip(100, 20, 0)));
    }
}
