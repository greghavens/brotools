//! How the waveforms of clips are drawn.
use super::*;
use brotools_engine::{Clip, Sound};
use std::{collections::HashMap, ops::Range};

/// The choices of View > Waveforms.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Waves {
    /// Root mean square in place of the highest sample.
    pub power: bool,
    pub rectified: bool,
    pub outlines: bool,
    pub overlapped: bool,
}
/// The sides of every clip of every track.
pub(super) type Sounds = Vec<Vec<Vec<Sound>>>;

pub(super) fn load(doc: &Session, path: &Path, pool: &MediaPool) -> Result<Sounds> {
    let mut all = Vec::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        let own = t.sounding().iter().map(|c| {
            let sides = pool.sounds(path, doc.sample_rate, c);
            // What does not play may be missing.
            match doc.is_active(i) {
                true => sides,
                false => Ok(sides.unwrap_or_default()),
            }
        });
        all.push(own.collect::<Result<Vec<_>>>()?);
    }
    Ok(all)
}

/// How the window looks at the session.
pub(super) struct Sight {
    /// This frame of the session is at `left`.
    pub start: f64,
    pub left: f32,
    /// Points to a frame.
    pub scale: f64,
}
impl Sight {
    /// The frame at a point, exact also far into a long session.
    pub fn frame(&self, x: f32) -> f64 {
        self.start + f64::from(x - self.left) / self.scale
    }
    pub fn x(&self, frame: u64) -> f32 {
        self.left + ((frame as f64 - self.start) * self.scale) as f32
    }
    pub fn frames(&self, place: Rect) -> Range<u64> {
        self.frame(place.left()) as u64..self.frame(place.right()).ceil() as u64
    }
}

/// Of these overlaps, those that are crossfades: the clips below each clip.
pub(super) fn crossings(clips: &[Clip], pairs: &[(usize, usize)]) -> HashMap<usize, Vec<usize>> {
    let mut out = HashMap::<_, Vec<_>>::new();
    for &(above, below) in pairs {
        if clips[above].crossfades(&clips[below]) {
            out.entry(above).or_default().push(below);
        }
    }
    out
}
/// Of these overlaps, those that hide a part: the clips above each clip.
pub(super) fn covers(clips: &[Clip], pairs: &[(usize, usize)]) -> HashMap<usize, Vec<usize>> {
    let mut out = HashMap::<_, Vec<_>>::new();
    for &(above, below) in pairs {
        if !clips[above].crossfades(&clips[below]) {
            out.entry(below).or_default().push(above);
        }
    }
    out
}
/// Every clip in view that lies on another, with the one below it.
pub(super) fn overlaps(clips: &[Clip], order: &[usize], view: Range<u64>) -> Vec<(usize, usize)> {
    let end = |c: &Clip| c.start.saturating_add(c.frames);
    let layers = order.iter().enumerate();
    let seen = layers.filter(|&(_, &j)| clips[j].start < view.end && view.start < end(&clips[j]));
    let mut seen = seen
        .map(|(layer, &j)| (clips[j].start, layer, j))
        .collect::<Vec<_>>();
    seen.sort_unstable();
    let mut out = Vec::new();
    for (n, &(_, layer, j)) in seen.iter().enumerate() {
        let near = seen[n + 1..].iter();
        for &(_, other, k) in near.take_while(|o| o.0 < end(&clips[j])) {
            out.push(if layer > other { (j, k) } else { (k, j) });
        }
    }
    out
}

/// One clip as it lies on the timeline.
pub(super) struct Wave<'a> {
    pub clip: &'a Clip,
    pub sides: &'a [Sound],
    pub ink: C,
    /// How much it is drawn out.
    pub tall: f32,
}
impl Wave<'_> {
    /// Draw the part of the clip in `rect`.
    pub fn paint(&self, p: &egui::Painter, rect: Rect, how: Waves, sight: &Sight) {
        let clip = self.clip;
        let per = 1. / sight.scale;
        // Single samples always show as they are.
        let how = if per <= 1. { Waves::default() } else { how };
        let frame = |px: f32| {
            let at = sight.frame(px) - clip.start as f64;
            at.clamp(0., clip.frames as f64) as usize
        };
        let tall = rect.height() / self.sides.len().max(1) as f32;
        let fill = match how.outlines {
            true => self.ink.gamma_multiply(0.5),
            false => self.ink,
        };
        // Left lies above right.
        for (n, side) in self.sides.iter().enumerate() {
            let top = rect.top() + n as f32 * tall;
            let (base, high) = match how.rectified {
                true => (top + tall - 1., tall - 4.),
                false => (top + tall / 2., tall / 2. - 2.),
            };
            p.hline(rect.x_range(), base, Stroke::new(1_f32, self.ink));
            let mut edges = [Vec::new(), Vec::new()];
            for px in rect.left() as i32..rect.right().ceil() as i32 {
                let px = px as f32;
                let from = frame(px).min(clip.frames as usize - 1);
                let to = frame(px + 1.).max(from + 1);
                let [lo, hi] = match how.power {
                    true => {
                        let power = side.power(from..to);
                        [-power, power]
                    }
                    false => side.peak(from..to),
                };
                let source = clip.offset + from as u64;
                let gain = clip.gain.abs()
                    * clip_view::line(&clip.props.line, source)
                    * clip.fades.map_or(1., |f| f.level(source))
                    * self.tall;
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
        skin::radio_value(ui, &mut self.waves.power, false, "Peak");
        skin::radio_value(ui, &mut self.waves.power, true, "Power");
        ui.separator();
        ui.checkbox(&mut self.waves.rectified, "Rectified");
        ui.checkbox(&mut self.waves.outlines, "Outlines");
        ui.checkbox(&mut self.waves.overlapped, "Overlapped Crossfades");
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::tests::Window;
    use super::*;
    use brotools_engine::Fades;

    /// A window over a session whose first recording has these samples.
    fn window(samples: &[i16]) -> Result<Window> {
        let mut window = Window::new()?;
        let file = window.studio.path.with_file_name("one.wav");
        let spec = hound::WavReader::open(&file)?.spec();
        let mut wav = hound::WavWriter::create(&file, spec)?;
        for &s in samples {
            wav.write_sample(s)?;
        }
        wav.finalize()?;
        let doc = window.studio.doc.as_mut().unwrap();
        doc.tracks[0].clips[0].frames = samples.len() as u64;
        doc.tracks[0].clips[0].media = "one.wav".into();
        let (doc, path) = (doc.clone(), window.studio.path.clone());
        let mut pool = MediaPool::default();
        doc.compile(&path, &mut pool)?;
        window.studio.peaks = load(&doc, &path, &pool)?;
        Ok(window)
    }
    /// How far each point of the clip reaches down and up, and the outlines.
    fn drawn(window: &Window, how: Waves, scale: f64) -> (Vec<[f32; 2]>, usize) {
        let studio = &window.studio;
        let clip = &studio.doc.as_ref().unwrap().tracks[0].clips[0];
        let wide = (clip.frames as f64 * scale).min(2_000.) as f32;
        let whole = Rect::from_min_size(pos2(0., 0.), vec2(wide, 100.));
        let out = window.ctx.run(Default::default(), |ctx| {
            let sight = Sight {
                start: clip.start as f64,
                left: 0.,
                scale,
            };
            let wave = Wave {
                clip,
                sides: &studio.peaks[0][0],
                ink: C::RED,
                tall: studio.zooming.tall,
            };
            wave.paint(&ctx.debug_painter(), whole, how, &sight);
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
        // From the parts, and from the recording itself.
        for scale in [100. / 48_000., 0.01] {
            let mut how = Waves::default();
            let (bars, lines) = drawn(&window, how, scale);
            near(&bars, 50. - 48. * level, 50.);
            assert_eq!(lines, 0);
            // Drawn out, but never past its lane.
            window.studio.zooming.tall = 2.;
            near(&drawn(&window, how, scale).0, 50. - 96. * level, 50.);
            window.studio.zooming.tall = 64.;
            near(&drawn(&window, how, scale).0, 2., 50.);
            window.studio.zooming.tall = 1.;
            how.power = true;
            near(
                &drawn(&window, how, scale).0,
                50. - 48. * level,
                50. + 48. * level,
            );
            how.rectified = true;
            near(&drawn(&window, how, scale).0, 99. - 96. * level, 99.);
            how.outlines = true;
            assert_eq!(drawn(&window, how, scale).1, 2);
        }
        Ok(())
    }
    #[test]
    fn a_single_sample_shows_in_one_place() -> Result<()> {
        let mut samples = vec![0; 48_000];
        samples[202] = i16::MAX;
        let window = window(&samples)?;
        let all = Waves {
            power: true,
            rectified: true,
            outlines: true,
            ..Default::default()
        };
        let tall = |how, scale| {
            let (bars, lines) = drawn(&window, how, scale);
            let tall = bars.iter().map(|[a, b]| b - a);
            let tall = tall.enumerate().filter(|b| b.1 > 1.).collect::<Vec<_>>();
            (tall, lines)
        };
        // One point to a sample always shows plain peaks.
        let (bars, lines) = tall(all, 1.);
        assert!(
            bars.len() == 1 && bars[0].0 == 202 && lines == 0,
            "{bars:?}"
        );
        assert!((bars[0].1 - 48.).abs() < 0.1);
        // Two samples to a point: the mean of a one and a zero.
        let power = Waves {
            power: true,
            ..Default::default()
        };
        let (bars, _) = tall(power, 0.5);
        assert!(bars.len() == 1 && bars[0].0 == 101, "{bars:?}");
        assert!((bars[0].1 - 96. * 0.5_f32.sqrt()).abs() < 0.1, "{bars:?}");
        Ok(())
    }
    #[test]
    fn uneven_parts_count_by_their_length() -> Result<()> {
        let samples = (0..12_000).map(|n| (n % 7 * 4_000) as i16);
        let samples = samples.collect::<Vec<_>>();
        let window = window(&samples)?;
        let how = Waves {
            power: true,
            ..Default::default()
        };
        // All in view at 200 frames to a point.
        let (bars, _) = drawn(&window, how, 1. / 200.);
        let square = |s: &i16| (f64::from(*s) / 32_768.).powi(2);
        for (n, [a, b]) in bars.iter().enumerate() {
            let part = &samples[n * 200..(n + 1) * 200];
            let mean = part.iter().map(square).sum::<f64>() / 200.;
            assert!((f64::from(b - a) / 96. - mean.sqrt()).abs() < 0.01);
        }
        Ok(())
    }
    #[test]
    fn an_impulse_far_out_stays_in_its_own_point() -> Result<()> {
        let mut samples = vec![0; 600_000];
        samples[1_100] = i16::MAX;
        let window = window(&samples)?;
        let mut how = Waves::default();
        for power in [false, true] {
            how.power = power;
            let (bars, _) = drawn(&window, how, 1. / 256.);
            let tall = bars.iter().enumerate().filter(|(_, [a, b])| b - a > 1.);
            let tall = tall.map(|(n, [a, b])| (n, b - a)).collect::<Vec<_>>();
            let height = if power { 96. / 16. } else { 48. };
            assert!(tall.len() == 1 && tall[0].0 == 4, "{tall:?}");
            assert!((tall[0].1 - height).abs() < 0.1, "{tall:?}");
        }
        Ok(())
    }
    #[test]
    fn an_edit_brings_the_waveforms_along() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.selection = Some((1, 0));
        window.studio.cursor = 12_000;
        window.studio.run(Action::Split)?;
        let sides = window.studio.peaks[1].iter().map(Vec::len);
        assert_eq!(sides.collect::<Vec<_>>(), [1, 1]);
        window.frame(vec![]);
        Ok(())
    }
    #[test]
    fn long_clips_draw_the_right_sample() {
        // Half an hour into a session, a point is still one frame.
        let sight = Sight {
            start: 86_400_000.,
            left: 100.,
            scale: 2.,
        };
        assert_eq!(sight.frame(101.), 86_400_000.5);
        assert_eq!(
            sight.frames(Rect::from_x_y_ranges(100.0..=104.0, 0.0..=1.0)),
            86_400_000..86_400_002
        );
    }
    #[test]
    fn crossings_are_those_the_engine_joins() {
        let clip = |start: u64, offset: u64, frames: u64, first, end, fade_in, fade_out| {
            let clip = serde_json::json!({"media": "a.wav", "start": start, "offset": offset,
                "frames": frames, "gain": 1.});
            let mut clip = serde_json::from_value::<Clip>(clip).unwrap();
            clip.fades = Some(Fades {
                in_shape: Default::default(),
                out_shape: Default::default(),
                first,
                end,
                fade_in,
                fade_out,
            });
            clip
        };
        let out = clip(0, 0, 100, 0, 100, 0, 20);
        // The clip that comes in was cut in two during the crossfade.
        let first = clip(80, 0, 10, 0, 100, 20, 0);
        let second = clip(90, 10, 90, 0, 100, 20, 0);
        let mut clips = vec![out.clone(), first, second];
        let found = |clips: &[Clip], view| {
            crossings(clips, &overlaps(clips, &clip_view::order(clips), view))
        };
        let all = found(&clips, 0..200);
        assert_eq!((all.len(), &all[&1], &all[&2]), (2, &vec![0], &vec![0]));
        assert!(found(&clips, 0..70).is_empty());
        // The clip on top shows both, wherever it starts.
        clips[0].props.layer = 1;
        assert_eq!(found(&clips, 0..200)[&0], [1, 2]);
        // Fades that do not belong together are no crossfade.
        let other = clip(80, 0, 100, 0, 100, 5, 0);
        assert!(found(&[out, other], 0..200).is_empty());
    }
}
