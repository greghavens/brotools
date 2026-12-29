//! How the waveforms of clips are drawn.
use super::*;
use brotools_engine::{Clip, Sound};
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

/// The choices of View > Waveforms.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Waves {
    /// Root mean square in place of the highest sample.
    pub power: bool,
    pub rectified: bool,
    pub outlines: bool,
    pub overlapped: bool,
}
/// So many parts of a clip have a peak and a power of their own.
const BINS: usize = 8192;
/// Up to so many frames to a point, the recording itself is read.
const DIRECT: f64 = 128.;

/// One side of a clip. Its power takes longer, so it comes when it is needed.
pub(super) struct Side {
    sound: Sound,
    /// The mean squares of the first parts.
    power: RefCell<Vec<f64>>,
}
/// Of every clip of every track.
pub(super) type Sides = Vec<Vec<Vec<Rc<Side>>>>;

pub(super) fn load(doc: &Session, path: &Path, pool: &mut MediaPool, old: &Sides) -> Result<Sides> {
    // What was measured already stays with the parts an edit did not touch.
    let old = old.iter().flatten().flatten();
    let old = old.map(|s| (Arc::as_ptr(&s.sound.peaks), s));
    let old = old.collect::<HashMap<_, _>>();
    let mut all = Vec::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        let own = t.clips.iter().map(|c| {
            let sides = pool.sounds(path, doc.sample_rate, c, BINS);
            // What does not play may be missing.
            let sides = match doc.is_active(i) {
                true => sides?,
                false => sides.unwrap_or_default(),
            };
            let kept = |sound: Sound| match old.get(&Arc::as_ptr(&sound.peaks)) {
                Some(side) if side.sound.same(&sound) => Rc::clone(side),
                _ => Rc::new(Side {
                    sound,
                    power: Default::default(),
                }),
            };
            Ok(sides.into_iter().map(kept).collect())
        });
        all.push(own.collect::<Result<Vec<_>>>()?);
    }
    Ok(all)
}
impl Side {
    /// Frames of the clip in one of its parts.
    fn part(&self, n: usize, frames: u64) -> Range<usize> {
        let bins = self.sound.peaks.len() as u64;
        let at = |n: usize| (n as u64 * frames / bins) as usize;
        at(n)..at(n + 1)
    }
    /// Go on measuring until the time is up. True once all is there.
    fn measure(&self, frames: u64, sight: &Sight) -> bool {
        let mut power = self.power.borrow_mut();
        let bins = self.sound.peaks.len();
        while power.len() < bins {
            if sight.late() {
                return false;
            }
            let next = (power.len() + 64).min(bins);
            for n in power.len()..next {
                power.push(self.sound.power(self.part(n, frames)));
            }
        }
        true
    }
    /// The lowest and highest value between two frames of the clip.
    fn reach(&self, from: Range<usize>, frames: u64, how: Waves, direct: bool) -> [f32; 2] {
        let both = |mean: f64| [-(mean.sqrt() as f32), mean.sqrt() as f32];
        match (how.power, direct) {
            (true, true) => return both(self.sound.power(from)),
            (false, true) => return self.sound.peak(from),
            _ => {}
        }
        // Every part belongs to one point only, unless they are larger.
        let bins = self.sound.peaks.len();
        let bin = |at: usize| (at as u64 * bins as u64 / frames) as usize;
        let first = bin(from.start).min(bins - 1);
        let last = bin(from.end).clamp(first + 1, bins);
        if how.power {
            let power = self.power.borrow();
            let parts = (first..last).map(|n| (power[n], self.part(n, frames).len() as f64));
            let [sum, count] = parts.fold([0.; 2], |[s, c], (p, n)| [s + p * n, c + n]);
            return both(sum / count.max(1.));
        }
        self.sound.peaks[first..last]
            .iter()
            .fold([0.; 2], |[l, h], v| [l.min(v[0]), h.max(v[1])])
    }
}

/// How the window looks at the session, and how long drawing may measure.
pub(super) struct Sight {
    /// This frame of the session is at `left`.
    pub start: f64,
    pub left: f32,
    /// Points to a frame.
    pub scale: f64,
    until: Instant,
    ctx: egui::Context,
}
impl Sight {
    pub fn new(ctx: &egui::Context, start: f64, left: f32, scale: f64) -> Self {
        Self {
            start,
            left,
            scale,
            until: Instant::now() + Duration::from_millis(8),
            ctx: ctx.clone(),
        }
    }
    /// The frame at a point, exact also far into a long session.
    fn frame(&self, x: f32) -> f64 {
        self.start + f64::from(x - self.left) / self.scale
    }
    pub fn frames(&self, place: Rect) -> Range<u64> {
        self.frame(place.left()) as u64..self.frame(place.right()).ceil() as u64
    }
    /// The rest waits for the next repaint.
    fn late(&self) -> bool {
        let late = Instant::now() >= self.until;
        if late {
            self.ctx.request_repaint();
        }
        late
    }
}

/// For the clips in view, those below them that they cross with.
pub(super) fn crossings(
    clips: &[Clip],
    order: &[usize],
    view: Range<u64>,
) -> HashMap<usize, Vec<usize>> {
    let end = |c: &Clip| c.start.saturating_add(c.frames);
    let layers = order.iter().enumerate();
    let seen = layers.filter(|&(_, &j)| clips[j].start < view.end && view.start < end(&clips[j]));
    let mut seen = seen
        .map(|(layer, &j)| (clips[j].start, layer, j))
        .collect::<Vec<_>>();
    seen.sort_unstable();
    let mut out = HashMap::<_, Vec<_>>::new();
    for (n, &(_, layer, j)) in seen.iter().enumerate() {
        let near = seen[n + 1..].iter();
        for &(_, other, k) in near.take_while(|o| o.0 < end(&clips[j])) {
            if clips[j].crossfades(&clips[k]) {
                let (above, below) = if layer > other { (j, k) } else { (k, j) };
                out.entry(above).or_default().push(below);
            }
        }
    }
    out
}

/// One clip as it lies on the timeline.
pub(super) struct Wave<'a> {
    pub clip: &'a Clip,
    pub sides: &'a [Rc<Side>],
    pub ink: C,
}
impl Wave<'_> {
    /// Draw the part of the clip in `rect`.
    pub fn paint(&self, p: &egui::Painter, rect: Rect, how: Waves, sight: &Sight) {
        let clip = self.clip;
        let per = 1. / sight.scale;
        // Single samples always show as they are.
        let how = if per <= 1. { Waves::default() } else { how };
        let direct = per <= DIRECT;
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
            if how.power && !direct && !side.measure(clip.frames, sight) {
                continue;
            }
            let mut edges = [Vec::new(), Vec::new()];
            for px in rect.left() as i32..rect.right().ceil() as i32 {
                let px = px as f32;
                let from = frame(px).min(clip.frames as usize - 1);
                let to = frame(px + 1.).max(from + 1);
                let [lo, hi] = side.reach(from..to, clip.frames, how, direct);
                let source = clip.offset + from as u64;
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
        ui.radio_value(&mut self.waves.power, false, "Peak");
        ui.radio_value(&mut self.waves.power, true, "Power");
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
        window.studio.peaks = load(&doc, &path, &mut pool, &Vec::new())?;
        Ok(window)
    }
    /// How far each point of the clip reaches down and up, and the outlines.
    fn drawn(window: &Window, how: Waves, scale: f64) -> (Vec<[f32; 2]>, usize) {
        let studio = &window.studio;
        let clip = &studio.doc.as_ref().unwrap().tracks[0].clips[0];
        let wide = (clip.frames as f64 * scale).min(2_000.) as f32;
        let whole = Rect::from_min_size(pos2(0., 0.), vec2(wide, 100.));
        let out = window.ctx.run(Default::default(), |ctx| {
            let sight = Sight::new(ctx, clip.start as f64, 0., scale);
            let wave = Wave {
                clip,
                sides: &studio.peaks[0][0],
                ink: C::RED,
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
        let window = Window::new()?;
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
    fn edits_keep_what_was_measured() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.waves.power = true;
        window.studio.zoom = 1.;
        window.frame(vec![]);
        let measured = |w: &Window, t: usize| w.studio.peaks[t][0][0].power.borrow().len();
        let wide = drawn(&window, window.studio.waves, 1. / 200.);
        assert!(!wide.0.is_empty() && measured(&window, 0) == BINS);
        let kept = window.studio.peaks[0][0][0].clone();
        window.studio.selection = Some((1, 0));
        window.studio.cursor = 12_000;
        window.studio.run(Action::Split)?;
        assert_eq!(window.studio.peaks[1].len(), 2);
        assert!(Rc::ptr_eq(&kept, &window.studio.peaks[0][0][0]));
        Ok(())
    }
    #[test]
    fn measuring_stops_when_time_is_up_and_goes_on_later() -> Result<()> {
        let window = Window::new()?;
        let side = &window.studio.peaks[0][0][0];
        let mut sight = Sight::new(&window.ctx, 0., 0., 1.);
        sight.until = Instant::now();
        assert!(!side.measure(48_000, &sight) && side.power.borrow().is_empty());
        sight.until += Duration::from_secs(60);
        assert!(side.measure(48_000, &sight) && side.power.borrow().len() == BINS);
        Ok(())
    }
    #[test]
    fn long_clips_draw_the_right_sample() {
        // Half an hour into a session, a point is still one frame.
        let sight = Sight::new(&Default::default(), 86_400_000., 100., 2.);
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
        let found = |clips: &[Clip], view| crossings(clips, &clip_view::order(clips), view);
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
