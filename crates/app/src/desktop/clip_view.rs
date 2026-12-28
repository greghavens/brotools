//! What a clip shows on the timeline besides its waveform.
use super::*;
use brotools_engine::{Clip, Clips, GainPoint};

/// The name on a clip, or on the clip group it is in.
pub(super) fn name(clip: &Clip) -> String {
    let group = clip.props.groups.iter().find(|g| g.pass.is_none());
    match group.filter(|g| !g.name.is_empty()) {
        Some(group) => group.name.clone(),
        None => tracks::title(clip),
    }
}
/// Clips from the back to the front.
pub(super) fn order(clips: &[Clip]) -> Vec<usize> {
    let mut out = (0..clips.len()).collect::<Vec<_>>();
    out.sort_by_key(|&j| clips[j].props.layer);
    out
}
/// Every clip that moves along with the selected one.
pub(super) fn chosen(doc: &Session, selection: Option<(usize, usize)>) -> Clips {
    let one = selection.map(|s| Clips::from([s])).unwrap_or_default();
    doc.whole_clips(&one).unwrap_or(one)
}
fn decibels(clip: &Clip) -> Option<String> {
    let still = clip.props.line.is_empty();
    match clip.gain {
        // A line changes the level all along, so one number says nothing.
        _ if !still => Some("clip gain".into()),
        1. => None,
        gain if gain.abs() < 1e-7 => Some("−∞ dB".into()),
        gain => Some(format!("{:+.1} dB", 20. * gain.abs().log10())),
    }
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
/// The outline and name of every clip group.
pub(super) fn groups(p: &egui::Painter, clips: &[Clip], lane: Rect, x: impl Fn(u64) -> f32) {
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
        if group.pass.is_none() && seen.width() > 14. && seen.height() > 20. {
            let name = match group.name.is_empty() {
                true => format!("Group · {}", name(clip)),
                false => name(clip),
            };
            let label = p.layout_no_wrap(name, FontId::proportional(10.), C::WHITE);
            let size = label.size() + vec2(6., 0.);
            let at = pos2(seen.left() + 1., seen.bottom() - size.y - 1.);
            let p = p.with_clip_rect(seen.shrink(1.));
            p.rect_filled(Rect::from_min_size(at, size), 1., C::from_black_alpha(190));
            p.galley(at + vec2(3., 0.), label, C::WHITE);
        }
    }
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

/// Name, gain, locks and sync point. `rect` is the part of the clip in view.
pub(super) fn overlay(
    ui: &egui::Ui,
    p: &egui::Painter,
    clip: &Clip,
    rect: Rect,
    x: impl Fn(u64) -> f32,
) {
    if let Some(at) = clip.sync_point() {
        let line = Stroke::new(1_f32, C::from_gray(190));
        p.vline(x(at), rect.y_range(), line);
    }
    if rect.width() <= 14. || rect.height() <= 20. {
        return;
    }
    let plate = C::from_black_alpha(150);
    let write = |s: String| p.layout_no_wrap(s, FontId::proportional(10.), C::WHITE);
    // A clip group carries one name for all of its clips.
    let alone = clip.props.groups.iter().all(|g| g.pass.is_some());
    let mut left = rect.left() + 1.;
    let shown = alone.then(|| name(clip)).into_iter().chain(decibels(clip));
    for text in shown {
        let label = write(text);
        let size = label.size() + vec2(6., 0.);
        let place = Rect::from_min_size(pos2(left, rect.bottom() - size.y - 1.), size);
        p.rect_filled(place, 1., plate);
        p.galley(place.min + vec2(3., 0.), label, C::WHITE);
        left = place.right() + 2.;
    }
    let mut right = rect.right() - 2.;
    for (mark, icon) in marks(clip) {
        let label = write(if icon { String::new() } else { mark.into() });
        let wide = if icon { 14. } else { label.size().x + 6. };
        let size = vec2(wide, 12.);
        if right - wide < left {
            break;
        }
        let place = Rect::from_min_size(pos2(right - wide, rect.bottom() - 13.), size);
        p.rect_filled(place, 1., plate);
        if icon {
            icons::mark(ui, place, mark, C::WHITE);
        } else {
            p.galley(place.min + vec2(3., 0.), label, C::WHITE);
        }
        right = place.left() - 2.;
    }
}

#[cfg(test)]
mod tests {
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
            ("Vox".into(), None, vec![])
        );
        one.props.name = Some("Verse".into());
        one.props.lock.edit = true;
        one.gain = 0.5;
        assert_eq!(name(&one), "Verse");
        assert_eq!(decibels(&one).as_deref(), Some("-6.0 dB"));
        assert_eq!(marks(&one), [("Edit Lock", false)]);
        one.gain = 0.;
        assert_eq!(decibels(&one).as_deref(), Some("−∞ dB"));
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
}
