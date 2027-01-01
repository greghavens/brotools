//! What a clip shows on the timeline besides its waveform.
use super::*;
use brotools_engine::{Clip, GainPoint};

/// The name on a clip, or on the clip group it is in.
pub(super) fn name(clip: &Clip) -> String {
    let group = clip.props.groups.iter().find(|g| g.pass.is_none());
    match group.filter(|g| !g.name.is_empty()) {
        Some(group) => group.name.clone(),
        None => clip_list::title(clip),
    }
}
/// Clips from the back to the front.
pub(super) fn order(clips: &[Clip]) -> Vec<usize> {
    let mut out = (0..clips.len()).collect::<Vec<_>>();
    out.sort_by_key(|&j| clips[j].props.layer);
    out
}
/// The clip gain, unless a line changes it all along.
fn decibels(clip: &Clip) -> Option<String> {
    if clip.props.bypassed.is_some() {
        return Some("bypassed".into());
    }
    let still = clip.props.line.is_empty();
    still.then(|| match clip.gain.abs() {
        gain if gain < 1e-7 => "−∞ dB".into(),
        1. => "0 dB".into(),
        gain => format!("{:+.1} dB", 20. * gain.log10()),
    })
}
/// How high a gain lies on the clip gain line: 0 dB in the middle, +36 dB at
/// the top and −144 dB at the bottom, with the most room around 0 dB.
fn height(gain: f32) -> f32 {
    let db = 20. * gain.abs().max(1e-8).log10();
    let far = (db / if db > 0. { 36. } else { -144. }).min(1.);
    0.5 + far.powf(0.7).copysign(db) / 2.
}
/// The clip gain line at a frame of the recording.
pub(super) fn line(points: &[GainPoint], frame: u64) -> f32 {
    let next = points.partition_point(|p| p.frame <= frame);
    match (next.checked_sub(1).map(|n| points[n]), points.get(next)) {
        (None, None) => 1.,
        (Some(only), None) => only.gain,
        (None, Some(only)) => only.gain,
        (Some(a), Some(_)) if a.step => a.gain,
        (Some(a), Some(b)) => {
            let part = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
            a.gain + (b.gain - a.gain) * part as f32
        }
    }
}
/// How far the point that meets the grid lies behind the start of a clip.
pub(super) fn lead(clip: &Clip) -> i64 {
    let at = match clip.props.groups.is_empty() {
        true => clip.sync_point().unwrap_or(clip.start),
        // A group moves as one, from where it starts.
        false => clip.span().start,
    };
    let lead = i128::from(at) - i128::from(clip.start);
    i64::try_from(lead).unwrap_or_default()
}
/// The outline of every clip group, and its name when names are on.
pub(super) fn groups(
    p: &egui::Painter,
    clips: &[Clip],
    names: bool,
    lane: Rect,
    x: impl Fn(u64) -> f32,
) {
    let mut seen = std::collections::BTreeSet::new();
    for clip in clips {
        let Some(group) = clip.props.groups.first() else {
            continue;
        };
        let span = clip.span();
        if !seen.insert((group.id, span.start)) {
            continue;
        }
        let place = Rect::from_x_y_ranges(x(span.start)..=x(span.end), lane.y_range());
        let place = place.shrink2(vec2(0., 1.));
        let seen = place.intersect(lane);
        if !seen.is_positive() {
            continue;
        }
        let edge = Stroke::new(1_f32, C::from_gray(230));
        p.rect_stroke(place, 1., edge, egui::StrokeKind::Inside);
        if let Some((plate, label)) = caption(p, clip, lane, &x).filter(|_| names) {
            let p = p.with_clip_rect(seen.shrink(1.));
            p.rect_filled(plate, 1., C::from_black_alpha(190));
            p.galley(plate.min + vec2(3., 0.), label, C::WHITE);
        }
    }
}
/// Where the name of the clip group around a clip stands, at its lower left.
fn caption(
    p: &egui::Painter,
    clip: &Clip,
    lane: Rect,
    x: &dyn Fn(u64) -> f32,
) -> Option<(Rect, Arc<egui::Galley>)> {
    let group = clip.props.groups.first().filter(|g| g.pass.is_none())?;
    let span = clip.span();
    let place = Rect::from_x_y_ranges(x(span.start)..=x(span.end), lane.y_range());
    let seen = place.shrink2(vec2(0., 1.)).intersect(lane);
    if seen.width() <= 14. || seen.height() <= 20. {
        return None;
    }
    let name = match group.name.is_empty() {
        true => format!("Group · {}", name(clip)),
        false => name(clip),
    };
    let label = p.layout_no_wrap(name, FontId::proportional(10.), C::WHITE);
    let size = label.size() + vec2(6., 0.);
    let at = pos2(seen.left() + 1., seen.bottom() - size.y - 1.);
    Some((Rect::from_min_size(at, size), label))
}
/// Marks along the right end of the lower edge, the outermost first.
fn marks(clip: &Clip) -> Vec<(&'static str, bool)> {
    let groups = &clip.props.groups;
    let mut out = Vec::new();
    if groups.iter().any(|g| g.pass.is_some()) {
        out.push(("play-loop", true));
    }
    if clip.props.lock.time {
        out.push(("Time Lock", false));
    }
    if clip.props.lock.edit {
        out.push(("Edit Lock", false));
    }
    out
}

/// The choices of View > Clip.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Shows {
    pub name: bool,
    pub rating: bool,
    /// Start and end of the clip.
    pub times: bool,
    pub sync: bool,
    pub shadows: bool,
    /// A clip that is being moved shows its waveform.
    pub transparent: bool,
    pub gain_line: bool,
    pub gain_info: bool,
    pub effects: bool,
    /// How far its pitch is shifted.
    pub processed: bool,
    /// Everything appears on the right side of a stereo clip too.
    pub all_channels: bool,
}
impl Default for Shows {
    fn default() -> Self {
        Self {
            name: true,
            rating: true,
            times: false,
            sync: true,
            shadows: true,
            transparent: true,
            gain_line: false,
            gain_info: true,
            effects: true,
            processed: true,
            all_channels: false,
        }
    }
}
impl Studio {
    pub(super) fn clip_shows(&mut self, ui: &mut egui::Ui) {
        let show = &mut self.clip_show;
        ui.checkbox(&mut show.name, "Name");
        ui.checkbox(&mut show.sync, "Sync Point");
        ui.checkbox(&mut show.processed, "Processing State");
        ui.checkbox(&mut show.rating, "Rating");
        ui.checkbox(&mut show.shadows, "Overlap Shadows");
        ui.checkbox(&mut show.transparent, "Transparency");
        ui.checkbox(&mut show.gain_line, "Clip Gain Line");
        ui.checkbox(&mut show.gain_info, "Clip Gain Info");
        ui.checkbox(&mut show.effects, "Clip Effects Status");
        ui.checkbox(&mut show.all_channels, "Display on All Channels");
        ui.separator();
        skin::radio_value(ui, &mut show.times, false, "No Time");
        skin::radio_value(ui, &mut show.times, true, "Current Time");
        menus::later(ui, &["Original Time Stamp", "User Time Stamp"]);
    }
}

/// The lowest track that still shows the clip gain line.
const SMALL: f32 = 43.;
/// What the clips of a row have in common.
pub(super) struct Look<'a> {
    pub show: Shows,
    pub sight: &'a waves::Sight,
    pub lane: Rect,
    /// A place on the timeline in the units of the main counter.
    pub time: &'a dyn Fn(u64) -> String,
}
impl Look<'_> {
    /// The sync point and the clip gain line. `rect` is the part of the clip in view.
    pub fn paint(&self, p: &egui::Painter, clip: &Clip, rect: Rect, colors: (C, C), sides: usize) {
        if let Some(at) = clip.sync_point().filter(|_| self.show.sync) {
            let line = Stroke::new(1_f32, C::from_gray(190));
            p.vline(self.sight.x(at), rect.y_range(), line);
        }
        // The row stands out a point above and below its clips. Notes have no clip gain.
        if self.show.gain_line && rect.height() + 2. >= SMALL && !clip.holds_notes() {
            for part in self.parts(rect, sides) {
                self.gain_line(p, clip, part, colors);
            }
        }
    }
    fn parts(&self, rect: Rect, sides: usize) -> impl Iterator<Item = Rect> {
        let parts = if self.show.all_channels {
            sides.max(1)
        } else {
            1
        };
        let tall = rect.height() / parts as f32;
        (0..parts).map(move |n| {
            let top = rect.top() + n as f32 * tall;
            Rect::from_x_y_ranges(rect.x_range(), top..=top + tall)
        })
    }
    /// Whether a part of a clip has room for them.
    fn has_room(part: Rect) -> bool {
        part.width() > 14. && part.height() > 20.
    }
    pub fn has_labels(&self, rect: Rect, sides: usize) -> bool {
        self.parts(rect, sides).any(Self::has_room)
    }
    /// Name, times, gain and locks, where the clip is free. The end of a label whose
    /// beginning is under a take that runs is left out: each free part tells whether it
    /// comes right behind such a take. Returns where the clip gain icon can be seen.
    pub fn labels(
        &self,
        p: &egui::Painter,
        clip: &Clip,
        rect: Rect,
        sides: usize,
        free: &[(egui::Rangef, bool)],
    ) -> Vec<Rect> {
        let mut icons = Vec::new();
        for part in self.parts(rect, sides) {
            if !Self::has_room(part) || free.is_empty() {
                continue;
            }
            let (shapes, icon) = self.label(p, clip, part);
            let after = free.iter().any(|f| f.1);
            let bounds = shapes.iter().filter(|_| after);
            let bounds = bounds.map(egui::Shape::visual_bounding_rect);
            let bounds = bounds.collect::<Vec<_>>();
            for (free, after) in free {
                let free = Rect::from_x_y_ranges(*free, part.y_range());
                let p = p.with_clip_rect(free.intersect(rect.shrink(1.)).intersect(p.clip_rect()));
                let seen = icon.map(|icon| icon.intersect(p.clip_rect()));
                let seen = seen.filter(Rect::is_positive);
                if !after {
                    icons.extend(seen);
                    p.extend(shapes.iter().cloned());
                    continue;
                }
                // The plate of a label goes, and with it all that stands on it.
                let cut = bounds.iter().filter(|b| b.left() < free.left() - 0.5);
                let cut = cut.map(|b| b.expand(1.)).collect::<Vec<_>>();
                let whole = |b: &Rect| !cut.iter().any(|plate| plate.contains(b.center()));
                icons.extend(seen.filter(|_| icon.is_some_and(|icon| whole(&icon))));
                let whole = shapes.iter().zip(&bounds).filter(|(_, b)| whole(b));
                p.extend(whole.map(|(s, _)| s.clone()));
            }
        }
        icons
    }
    /// Over the waveform the line stands out by an edge in the clip's color.
    fn gain_line(&self, p: &egui::Painter, clip: &Clip, part: Rect, (ink, face): (C, C)) {
        let y = |gain: f32| part.bottom() - 2. - height(gain * clip.gain) * (part.height() - 4.);
        let end = clip.offset + clip.frames - 1;
        let points = &clip.props.line;
        let (mut path, mut handles) = (Vec::new(), Vec::new());
        if points.is_empty() {
            path.extend([part.left(), part.right()].map(|x| pos2(x, y(1.))));
            handles.push(pos2(self.sight.x(clip.start), y(1.)));
        } else {
            let gain = |x: f32| {
                let into = self.sight.frame(x) - clip.start as f64;
                let at = clip.offset + into.max(0.) as u64;
                y(line(points, at.min(end)))
            };
            let across = (0..=part.width().ceil() as usize).map(|n| part.left() + n as f32);
            let across = across.map(|x| x.min(part.right()));
            path.extend(across.map(|x| pos2(x, gain(x))));
            let own = points.partition_point(|p| p.frame < clip.offset);
            let own = points[own..].iter().take_while(|p| p.frame <= end);
            handles.extend(own.map(|point| {
                let x = self.sight.x(clip.start + (point.frame - clip.offset));
                pos2(x, y(point.gain))
            }));
        }
        handles.retain(|at| part.x_range().contains(at.x));
        for (wide, round, color) in [(4.5_f32, 3.5, face), (1.5, 2., ink)] {
            p.line(path.clone(), Stroke::new(wide, color));
            for &at in &handles {
                p.circle_filled(at, round, color);
            }
        }
    }
    fn label(
        &self,
        p: &egui::Painter,
        clip: &Clip,
        part: Rect,
    ) -> (Vec<egui::Shape>, Option<Rect>) {
        let (mut out, mut gain) = (Vec::new(), None);
        let gains = self.show.gain_info && !clip.holds_notes();
        let plate = C::from_black_alpha(150);
        let write = |s: String| p.layout_no_wrap(s, FontId::proportional(10.), C::WHITE);
        // Gain and locks take the lower edge, or share the only line.
        let single = part.height() < 28.;
        let lower = part.bottom() - 1.;
        let mut marks = marks(clip);
        if self.show.effects
            && let Some(fx) = clip.props.effects.as_ref()
        {
            marks.push((if fx.bypass { "FX off" } else { "FX" }, false));
        }
        // The pitch shift, in semitones.
        let cents = Some(clip.cents()).filter(|c| *c != 0 && self.show.processed);
        let pitch = cents.map(|c| format!("{:+.2}", f64::from(c) / 100.));
        // The name of a clip group comes first there.
        let group = caption(p, clip, self.lane, &|frame| self.sight.x(frame));
        let group = group.filter(|g| self.show.name && g.0.intersects(part));
        let corner = group
            .as_ref()
            .map_or(part.left() + 1., |g| g.0.right() + 2.);
        let corner = corner.max(part.left() + 1.);
        let below = gains || !marks.is_empty() || pitch.is_some() || group.is_some();
        let floor = if below && !single { lower - 13. } else { lower };
        // A clip group carries one name for all of its clips.
        let alone = clip.props.groups.iter().all(|g| g.pass.is_some());
        let named = (self.show.name && alone).then(|| name(clip));
        let times = self.show.times.then(|| {
            let end = clip.start.saturating_add(clip.frames);
            [(self.time)(clip.start), (self.time)(end)]
        });
        let start = if single { corner } else { part.left() + 1. };
        let mut at = pos2(start, part.top() + 1.);
        let (first, mut left, mut wide) = (at, corner, 0_f32);
        let rating = clip
            .props
            .rating
            .filter(|_| self.show.rating)
            .map(|n| format!("{n}/5"));
        for text in named
            .into_iter()
            .chain(rating)
            .chain(times.into_iter().flatten())
        {
            let label = write(text);
            let size = label.size() + vec2(6., 0.);
            if at.y + size.y > floor + 1. && at.y > first.y {
                // The rest goes beside what is there.
                at = pos2(at.x + wide + 2., first.y);
                wide = 0.;
            }
            let place = Rect::from_min_size(at, size);
            out.push(egui::Shape::rect_filled(place, 1., plate));
            out.push(egui::Shape::galley(
                place.min + vec2(3., 0.),
                label,
                C::WHITE,
            ));
            at.y += size.y + 1.;
            wide = wide.max(size.x);
            if single {
                left = place.right() + 2.;
            }
        }
        if gains && left + 13. <= part.right() {
            // Without room for all of it only the icon stands there.
            let fits = |l: &std::sync::Arc<egui::Galley>| left + 17. + l.size().x <= part.right();
            let label = decibels(clip).map(write).filter(fits);
            let wide = label.as_ref().map_or(0., |l| l.size().x + 4.);
            let place = Rect::from_min_size(pos2(left, lower - 12.), vec2(13. + wide, 12.));
            out.push(egui::Shape::rect_filled(place, 1., plate));
            gain = Some(place);
            let icon = Rect::from_min_size(place.min, vec2(12., 12.));
            out.extend(icons::mark_shape(p.ctx(), icon, "clip-gain", C::WHITE));
            if let Some(label) = label {
                out.push(egui::Shape::galley(
                    pos2(icon.right() + 1., place.top()),
                    label,
                    C::WHITE,
                ));
            }
            left = place.right() + 2.;
        }
        let mut right = part.right() - 2.;
        let marks = marks
            .into_iter()
            .map(|(mark, icon)| (mark.to_owned(), mark, icon));
        for (text, mark, icon) in marks.chain(pitch.map(|text| (text, "", false))) {
            let label = write(if icon { String::new() } else { text });
            let wide = if icon { 14. } else { label.size().x + 6. };
            if right - wide < left {
                break;
            }
            let place = Rect::from_min_size(pos2(right - wide, lower - 12.), vec2(wide, 12.));
            out.push(egui::Shape::rect_filled(place, 1., plate));
            if icon {
                out.extend(icons::mark_shape(p.ctx(), place, mark, C::WHITE));
            } else {
                out.push(egui::Shape::galley(
                    place.min + vec2(3., 0.),
                    label,
                    C::WHITE,
                ));
            }
            right = place.left() - 2.;
        }
        (out, gain)
    }
}

/// Covers a stretch, and tells what of it was free. What is covered is in order, and
/// touches nothing else in there.
pub(super) fn cover(
    covered: &mut Vec<egui::Rangef>,
    on: egui::Rangef,
    mut free: impl FnMut(egui::Rangef),
) {
    let from = covered.partition_point(|c| c.max < on.min);
    let to = covered.partition_point(|c| c.min <= on.max);
    let (mut at, mut whole) = (on.min, on);
    for c in &covered[from..to] {
        if c.min > at {
            free(egui::Rangef::new(at, c.min));
        }
        at = at.max(c.max);
        whole = egui::Rangef::new(whole.min.min(c.min), whole.max.max(c.max));
    }
    if at < on.max {
        free(egui::Rangef::new(at, on.max));
    }
    covered.splice(from..to, [whole]);
}
/// The shadows that clips above cast to both sides on the clip in `on`.
pub(super) fn shadows(p: &egui::Painter, above: impl Iterator<Item = Rect>, on: Rect) {
    const WIDE: f32 = 9.;
    let p = p.with_clip_rect(on.intersect(p.clip_rect()));
    // Clips stacked on one place share one shadow.
    let mut edges = std::collections::BTreeSet::new();
    for clip in above {
        if clip.left() > on.left() && clip.left() - WIDE < on.right() {
            edges.insert((clip.left().round() as i32, false));
        }
        if clip.right() < on.right() && clip.right() + WIDE > on.left() {
            edges.insert((clip.right().round() as i32, true));
        }
    }
    for (edge, right) in edges {
        let away = if right { WIDE } else { -WIDE };
        let mut mesh = egui::Mesh::default();
        for (x, dark) in [(edge as f32, 150), (edge as f32 + away, 0)] {
            for y in [on.top(), on.bottom()] {
                mesh.colored_vertex(pos2(x, y), C::from_black_alpha(dark));
            }
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
        p.add(mesh);
    }
}

/// The notes in a clip, as lines on the heights of their keys.
pub(super) fn sketch(p: &egui::Painter, clip: &Clip, place: Rect, ink: C) {
    let notes = clip.sketch();
    let low = notes.iter().map(|n| n.1).min().unwrap_or(0);
    let high = notes.iter().map(|n| n.1).max().unwrap_or(0);
    let tall = (place.height() - 4.) / f32::from(high - low + 1).max(12.);
    let middle = f32::from(low) + f32::from(high - low) / 2.;
    for ([from, to], key) in notes {
        let x = |part: f32| place.left() + part * place.width();
        let y = place.center().y + (middle - f32::from(key)) * tall;
        let line = Rect::from_x_y_ranges(
            x(from)..=x(to).max(x(from) + 1.),
            y - tall / 2.5..=y + tall / 2.5,
        );
        p.rect_filled(line, 0., ink);
    }
}
#[cfg(test)]
mod tests {
    use super::super::tools::tests::Window;
    use super::*;
    fn clip() -> Clip {
        let clip = serde_json::json!({"media": "a/Vox.wav", "start": 0, "offset": 0,
            "frames": 100, "gain": 1.});
        serde_json::from_value(clip).unwrap()
    }
    #[test]
    fn a_clip_tells_its_state() {
        let mut one = clip();
        assert_eq!(
            (name(&one), decibels(&one), marks(&one)),
            ("Vox".into(), Some("0 dB".into()), vec![])
        );
        one.props.name = Some("Verse".into());
        one.props.lock.edit = true;
        one.gain = 0.5;
        assert_eq!(name(&one), "Verse");
        assert_eq!(decibels(&one).as_deref(), Some("-6.0 dB"));
        assert_eq!(marks(&one), [("Edit Lock", false)]);
        one.gain = 0.;
        assert_eq!(decibels(&one).as_deref(), Some("−∞ dB"));
        one.props.line = Arc::new([GainPoint {
            frame: 0,
            gain: 2.,
            step: false,
        }]);
        assert_eq!(decibels(&one), None);
        let mut two = clip();
        two.props.layer = -1;
        let point = |frame, gain| GainPoint {
            frame,
            gain,
            step: false,
        };
        let curve = [point(10, 1.), point(20, 2.)];
        let read = [0, 10, 15, 20, 99].map(|at| line(&curve, at));
        assert_eq!((read, line(&[], 5)), ([1., 1., 1.5, 2., 2.], 1.));
        two.props.sync = Some(40);
        assert_eq!((lead(&one), lead(&two)), (0, 40));
        assert_eq!(order(&[one, two]), [1, 0]);
    }
    #[test]
    fn the_gain_line_has_its_scale() {
        let at = |db: f32| height(10_f32.powf(db / 20.));
        for (db, high) in [(0., 0.5), (36., 1.), (60., 1.), (-144., 0.), (4., 0.607)] {
            assert!((at(db) - high).abs() < 0.001, "{db} {}", at(db));
        }
        assert_eq!((height(0.), height(-1.)), (0., 0.5));
    }
    fn texts(shapes: &[egui::Shape]) -> Vec<String> {
        let text = |s: &egui::Shape| match s {
            egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        };
        shapes.iter().filter_map(text).collect()
    }
    #[test]
    fn clips_show_what_the_menu_says() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.show.clips = false;
        window.studio.units = rulers::Units::Samples;
        let clip = &mut window.studio.doc.as_mut().unwrap().tracks[0].clips[0];
        clip.props.name = Some("Lead take".into());
        clip.gain = 2.;
        clip.start = 1_234;
        let end = (clip.start + clip.frames).to_string();
        let mut count = |show: Shows, what: &str| {
            window.studio.clip_show = show;
            window.shapes(vec![]);
            let all = texts(&window.shapes(vec![]));
            all.iter().filter(|t| *t == what).count()
        };
        let all = Shows {
            times: true,
            ..Default::default()
        };
        for what in ["Lead take", "+6.0 dB", "1234", &end] {
            assert_eq!(count(all, what), 1, "{what}");
        }
        let none = Shows {
            name: false,
            gain_info: false,
            ..Default::default()
        };
        for what in ["Lead take", "+6.0 dB", "1234", &end] {
            assert_eq!(count(none, what), 0, "{what}");
        }
        Ok(())
    }
    /// What a clip of 100 by `tall` points draws.
    fn drawn(clip: &Clip, show: Shows, tall: f32, sides: usize) -> Vec<egui::Shape> {
        let ctx = egui::Context::default();
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |_| {
                let sight = waves::Sight {
                    start: 0.,
                    left: 0.,
                    scale: 1.,
                };
                let look = Look {
                    show,
                    sight: &sight,
                    lane: Rect::from_min_size(pos2(0., 0.), vec2(100., tall)),
                    time: &|at| at.to_string(),
                };
                let (rect, p) = (look.lane, ctx.debug_painter());
                look.paint(&p, clip, rect, (C::RED, C::BLUE), sides);
                look.labels(&p, clip, rect, sides, &[(rect.x_range(), false)]);
                let clips = std::slice::from_ref(clip);
                groups(&p, clips, show.name, rect, |frame| sight.x(frame));
            });
        });
        out.shapes.into_iter().map(|s| s.shape).collect()
    }
    #[test]
    fn every_channel_can_show_the_clip() {
        let mut clip = clip();
        clip.gain = 2.;
        let mut show = Shows {
            gain_line: true,
            ..Default::default()
        };
        let lines = |shapes: &[egui::Shape]| {
            let level = |s: &egui::Shape| match s {
                egui::Shape::Path(p) if p.stroke.width < 2. => Some(p.points[0].y),
                _ => None,
            };
            shapes.iter().filter_map(level).collect::<Vec<_>>()
        };
        let once = drawn(&clip, show, 100., 2);
        assert_eq!(texts(&once), ["Vox", "+6.0 dB"]);
        let high = height(2.);
        assert_eq!(lines(&once), [98. - 96. * high]);
        show.all_channels = true;
        let twice = drawn(&clip, show, 100., 2);
        assert_eq!(texts(&twice), ["Vox", "+6.0 dB", "Vox", "+6.0 dB"]);
        assert_eq!(lines(&twice), [48. - 46. * high, 98. - 46. * high]);
        // The lowest tracks have no room for the line.
        assert!(lines(&drawn(&clip, show, 21., 1)).is_empty());
    }
    #[test]
    fn a_moving_gain_line_bends_at_its_points() {
        let mut clip = clip();
        clip.offset = 50;
        let point = |frame, gain, step| GainPoint { frame, gain, step };
        clip.props.line = Arc::new([
            point(20, 9., false),
            point(80, 1., true),
            point(120, 4., false),
        ]);
        let show = Shows {
            gain_line: true,
            ..Default::default()
        };
        let shapes = drawn(&clip, show, 100., 1);
        let path = shapes.iter().find_map(|s| match s {
            egui::Shape::Path(p) => Some(&p.points),
            _ => None,
        });
        let path = path.unwrap();
        let y = |gain: f32| 98. - 96. * height(gain);
        assert_eq!(
            (path.len(), path[0], path[69].y),
            (101, pos2(0., y(5.)), y(1.))
        );
        assert_eq!((path[70].y, path[100].y), (y(4.), y(4.)));
        // Only points inside the clip have a handle.
        let handles = shapes.iter().filter_map(|s| match s {
            egui::Shape::Circle(c) if c.fill == C::RED => Some(c.center),
            _ => None,
        });
        let handles = handles.collect::<Vec<_>>();
        assert_eq!(handles, [pos2(30., y(1.)), pos2(70., y(4.))]);
        assert!(!texts(&shapes).iter().any(|t| t.contains("dB")));
    }
    #[test]
    fn a_clip_on_top_casts_a_shadow() -> Result<()> {
        let mut window = Window::new()?;
        let doc = window.studio.doc.as_mut().unwrap();
        let mut top = doc.tracks[0].clips[0].clone();
        top.start = doc.tracks[0].clips[0].start + 12_000;
        top.frames = 12_000;
        top.props.layer = 1;
        doc.tracks[0].clips.push(top);
        window.studio.peaks[0].push(Vec::new());
        let mut shadows = |on| {
            window.studio.clip_show.shadows = on;
            window.shapes(vec![]);
            let dark = C::from_black_alpha(150);
            let all = window.shapes(vec![]);
            let shade = |s: &&egui::Shape| match s {
                egui::Shape::Mesh(m) => m.vertices.len() == 4 && m.vertices[0].color == dark,
                _ => false,
            };
            all.iter().filter(shade).count()
        };
        assert_eq!((shadows(true), shadows(false)), (2, 0));
        Ok(())
    }
    #[test]
    fn a_clip_on_the_move_shows_its_waveform() -> Result<()> {
        let mut window = Window::new()?;
        for on in [true, false] {
            window.studio.clip_show.transparent = on;
            let (from, to) = (window.at(0.5, 0, 0.8), window.at(0.6, 0, 0.8));
            let press = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.frame(vec![press(from, true)]);
            window.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            let all = window.shapes(vec![egui::Event::PointerMoved(to)]);
            assert!(window.studio.drag.is_some());
            let ink = C::from_white_alpha(150);
            let wave = |s: &&egui::Shape| match s {
                egui::Shape::LineSegment { stroke, .. } => stroke.color == ink,
                _ => false,
            };
            assert_eq!(all.iter().filter(wave).count() > 100, on);
            // Back where it was, so nothing moves.
            window.frame(vec![egui::Event::PointerMoved(from)]);
            window.frame(vec![press(from, false)]);
            window.frame(vec![]);
        }
        Ok(())
    }
    #[test]
    fn times_find_room_beside_the_name() {
        let show = Shows {
            times: true,
            all_channels: true,
            ..Default::default()
        };
        let all = ["Vox", "0", "100", "0 dB"];
        // A clip on a small track, mono and with both sides shown.
        assert_eq!(texts(&drawn(&clip(), show, 41., 1)), all);
        // There the gain has no room, and only its icon is seen.
        let short = ["Vox", "0", "100"];
        assert_eq!(
            texts(&drawn(&clip(), show, 41., 2)),
            [short, short].concat()
        );
        for (tall, sides) in [(41., 1), (41., 2), (95., 1)] {
            let shapes = drawn(&clip(), show, tall, sides);
            let places = shapes.iter().filter_map(|s| match s {
                egui::Shape::Text(t) => Some(Rect::from_min_size(t.pos, t.galley.size())),
                _ => None,
            });
            let places = places.collect::<Vec<_>>();
            for (n, a) in places.iter().enumerate() {
                assert!(a.bottom() <= tall + 1., "{a:?}");
                let clear = places[n + 1..]
                    .iter()
                    .all(|b| !a.shrink(1.).intersects(b.shrink(1.)));
                assert!(clear, "{tall} {sides} {places:?}");
            }
        }
    }
    #[test]
    fn a_hidden_name_hides_that_of_a_group() -> Result<()> {
        let mut window = Window::new()?;
        let clips = &mut window.studio.doc.as_mut().unwrap().tracks[0].clips;
        let group = serde_json::json!({"id": 1, "name": "Verse", "start": 0, "frames": 48_000});
        clips[0].props.groups = vec![serde_json::from_value(group)?];
        for on in [true, false] {
            window.studio.clip_show.name = on;
            window.shapes(vec![]);
            let all = texts(&window.shapes(vec![]));
            assert_eq!(all.iter().any(|t| t == "Verse"), on);
        }
        Ok(())
    }
    #[test]
    fn a_stack_of_clips_casts_one_shadow() {
        let ctx = egui::Context::default();
        let on = Rect::from_min_size(pos2(0., 0.), vec2(100., 50.));
        let out = ctx.run(Default::default(), |ctx| {
            let same = std::iter::repeat_n(on, 500);
            let inner = std::iter::repeat_n(on.with_min_x(40.), 500);
            shadows(&ctx.debug_painter(), same.chain(inner), on);
        });
        let shade = |s: &&egui::epaint::ClippedShape| matches!(s.shape, egui::Shape::Mesh(_));
        assert_eq!(out.shapes.iter().filter(shade).count(), 1);
    }
    #[test]
    fn rating_display_is_independent_of_the_name() {
        let mut clip = clip();
        clip.props.rating = Some(4);
        for rating in [false, true] {
            let show = Shows {
                name: false,
                rating,
                ..Default::default()
            };
            let shapes = drawn(&clip, show, 95., 1);
            let printed = shapes
                .iter()
                .any(|s| matches!(s, egui::Shape::Text(t) if t.galley.text()=="4/5"));
            assert_eq!(printed, rating);
        }
    }
    #[test]
    fn labels_make_room_for_the_name_of_a_group() {
        let mut clip = clip();
        let group = serde_json::json!({"id": 1, "name": "Ab", "start": 0, "frames": 100});
        clip.props.groups = vec![serde_json::from_value(group).unwrap()];
        let show = Shows {
            times: true,
            all_channels: true,
            ..Default::default()
        };
        for (tall, sides) in [(23., 1), (41., 2), (41., 1), (95., 1)] {
            let shapes = drawn(&clip, show, tall, sides);
            let places = shapes.iter().filter_map(|s| match s {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    Rect::from_min_size(t.pos, t.galley.size()).shrink(1.),
                )),
                _ => None,
            });
            let places = places.collect::<Vec<_>>();
            let own = places.iter().find(|p| p.0 == "Ab").unwrap().1;
            assert!(places.iter().any(|p| p.0 == "100"));
            for (text, place) in &places {
                assert!(
                    text == "Ab" || !place.intersects(own),
                    "{tall} {sides} {places:?}"
                );
            }
        }
    }
    #[test]
    fn nothing_sticks_out_of_a_narrow_clip() {
        let mut clip = clip();
        clip.props.name = Some("A name that takes all the room".into());
        let shapes = drawn(&clip, Shows::default(), 21., 1);
        assert_eq!(texts(&shapes), ["A name that takes all the room"]);
    }
}

#[cfg(test)]
#[path = "note_clips_tests.rs"]
mod note_clips;
