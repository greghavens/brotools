//! Single points of a curve: added, moved, taken away, or trimmed together.
use super::*;
use crate::Control;
use std::ops::Range;

/// One change to the points of a volume or of one side of a pan. Levels are
/// those of the whole control, with its fader.
#[derive(Clone, Debug, PartialEq)]
pub enum PointEdit {
    /// On the curve, or at this value.
    Add {
        frame: u64,
        at: Option<f32>,
    },
    /// It stays between the points beside it.
    Move {
        from: u64,
        to: u64,
        at: f32,
    },
    Remove {
        frame: u64,
    },
    /// A volume is multiplied and a pan is moved by this. Points at both ends
    /// keep the rest as it was, unless they are not wanted.
    Trim {
        range: Range<u64>,
        by: f32,
        anchors: bool,
    },
}
const GONE: &str = "this automation point is gone";
const WRONG: &str = "this automation cannot be edited";

/// What a control allows and how it is trimmed.
struct Rule<'a> {
    fits: &'a dyn Fn(f32) -> bool,
    trim: &'a dyn Fn(f32) -> f32,
}
/// `still` is where the control is without any points.
fn edited(line: &[Held], still: f32, edit: &PointEdit, rule: &Rule) -> Result<Vec<Held>> {
    let mut out = line.to_vec();
    let value = |line: &[Held], frame| match line.is_empty() {
        true => still,
        false => on_side(line, frame),
    };
    let find = |line: &[Held], frame| line.binary_search_by_key(&frame, |p| p.0.0);
    let put = |line: &mut Vec<Held>, frame, at: Option<f32>| {
        let own = [at.unwrap_or_else(|| value(line, frame)); 2];
        match find(line, frame) {
            Ok(n) => line[n].0.1 = own,
            // Between two points it goes on as it was, held or not.
            Err(n) => {
                let held = n.checked_sub(1).is_some_and(|n| line[n].1);
                line.insert(n, ((frame, own), held));
            }
        }
    };
    match *edit {
        PointEdit::Add { frame, at } => {
            if !at.is_none_or(rule.fits) {
                return Err(WRONG.into());
            }
            put(&mut out, frame, at);
        }
        PointEdit::Move { from, to, at } => {
            let n = find(&out, from).map_err(|_| GONE)?;
            if !(rule.fits)(at) {
                return Err(WRONG.into());
            }
            let low = n.checked_sub(1).map_or(0, |n| out[n].0.0 + 1);
            let high = out.get(n + 1).map_or(u64::MAX, |p| p.0.0 - 1);
            out[n].0 = (to.clamp(low, high), [at; 2]);
        }
        PointEdit::Remove { frame } => {
            out.remove(find(&out, frame).map_err(|_| GONE)?);
        }
        PointEdit::Trim {
            ref range,
            by,
            anchors,
        } => {
            if !by.is_finite() || range.is_empty() {
                return Err(WRONG.into());
            }
            if anchors {
                // Only the last frame ahead and the first one behind.
                if let Some(before) = range.start.checked_sub(1) {
                    put(&mut out, before, None);
                }
                put(&mut out, range.start, None);
                put(&mut out, range.end, None);
                put(&mut out, range.end - 1, None);
            }
            for ((_, at), _) in out.iter_mut().filter(|p| range.contains(&p.0.0)) {
                *at = [(rule.trim)(at[0]); 2];
            }
        }
    }
    Ok(out)
}
/// Changes the points of a volume.
pub fn edit_volume((own, old): &Volume, edit: &PointEdit) -> Result<Volume> {
    let line = |p: &GainPoint| ((p.frame, [p.gain; 2]), p.step);
    let line = old.iter().map(line).collect::<Vec<_>>();
    // The points multiply the fader. All the way down it leaves nothing to
    // multiply, so then they have the levels.
    let silent = *own <= 0.;
    let own = if silent { 1. } else { *own };
    let line = line
        .into_iter()
        .map(|((frame, at), step)| ((frame, if silent { [0.; 2] } else { at }), step))
        .collect::<Vec<_>>();
    let still = if silent { 0. } else { 1. };
    let edit = match edit.clone() {
        PointEdit::Add { frame, at } => PointEdit::Add {
            frame,
            at: at.map(|at| at / own),
        },
        PointEdit::Move { from, to, at } => PointEdit::Move {
            from,
            to,
            at: at / own,
        },
        other => other,
    };
    let by = match edit {
        PointEdit::Trim { by, .. } if by < 0. => return Err(WRONG.into()),
        PointEdit::Trim { by, .. } => by,
        _ => 1.,
    };
    // A little over is only what the division left.
    let most = MAX_GAIN / own;
    let out = edited(
        &line,
        still,
        &edit,
        &Rule {
            fits: &|at| (0.0..=most * (1. + 1e-6)).contains(&at),
            // One that is louder already is not pulled down by a push up.
            trim: &|at| (at * by).min(most.max(at)),
        },
    )?;
    if out.is_empty() {
        let last = line.first().map_or(still, |p| p.0.1[0]);
        return Ok(((own * last).min(MAX_GAIN), Points::default()));
    }
    let peak = out.iter().map(|p| p.0.1[0]).fold(0., f32::max);
    let share = (peak / MAX_GAIN).max(1.);
    let point = |&((frame, [at, _]), step): &Held| GainPoint {
        frame,
        gain: match share > 1. {
            true => (at / share).min(MAX_GAIN),
            false => at,
        },
        step,
    };
    Ok((own * share, out.iter().map(point).collect()))
}
/// Changes the points of one side of a pan. The other side stays where it is.
pub fn edit_pan(path: &Path, side: PanSide, edit: &PointEdit) -> Result<Path> {
    let (own, points) = path;
    let still = side.of(*own).filter(|_| own.valid()).ok_or(WRONG)?;
    if !valid_pans(points, Some(*own)) {
        return Err(WRONG.into());
    }
    let line = match points.is_empty() {
        true => Vec::new(),
        false => one_side(path, side).ok_or(WRONG)?,
    };
    let by = match *edit {
        PointEdit::Trim { by, .. } => by,
        _ => 0.,
    };
    let rule = Rule {
        fits: &|at| (-1.0..=1.).contains(&at),
        trim: &|at| (at + by).clamp(-1., 1.),
    };
    let mut out = edited(&line, still, edit, &rule)?;
    let bare = out.is_empty();
    if bare {
        let last = line.first().map_or(still, |p| p.0.1[0]);
        out.push(((0, [last; 2]), true));
    }
    let mut other = match points.is_empty() {
        // It has no point of its own, so it takes part in the first new one.
        true => side
            .other()
            .of(*own)
            .map(|at| vec![((out[0].0.0, [at; 2]), true)]),
        false => one_side(path, side.other()),
    };
    // Both sides have a point where one of them needs it. The one that went away
    // here goes there as well, if it changes nothing there.
    if let PointEdit::Move { from: gone, .. } | PointEdit::Remove { frame: gone } = *edit
        && let Some(other) = &mut other
        && let Ok(n) = other.binary_search_by_key(&gone, |p| p.0.0)
        && is_spare(other, n)
    {
        other.remove(n);
    }
    let all = join(side, &out, other.as_deref());
    let first = all[0].at(own.center);
    let alike = |p: &PanPoint| p.at(own.center) == first;
    match bare && all.iter().all(alike) {
        true => Ok((first, Default::default())),
        false => Ok((*own, all)),
    }
}
/// The line is the same without this point.
fn is_spare(line: &[Held], n: usize) -> bool {
    if line.len() < 2 {
        return false;
    }
    let mut less = line.to_vec();
    let ((at, _), _) = less.remove(n);
    let next = line.get(n + 1).map_or(at.saturating_add(1), |p| p.0.0 - 1);
    // All the way to a side is something else than nearly there.
    let same = |f| {
        let (a, b) = (on_side(line, f), on_side(&less, f));
        (a - b).abs() <= 5e-7 && (a.abs() == 1.) == (b.abs() == 1.)
    };
    [at.saturating_sub(1), at, next].into_iter().all(same)
}

impl Session {
    /// Changes the points of a control on a track, and those of the others in
    /// relation to it: a level by the same share, a pan by the same way. Only a
    /// point at the same place goes away or moves in time with it.
    pub fn edit_points(
        &mut self,
        track: usize,
        others: &BTreeSet<usize>,
        control: Control,
        edit: &PointEdit,
    ) -> Result<()> {
        let lead = self.tracks.get(track).ok_or("unknown track")?;
        let old = Own::of(lead, control).ok_or("this track has no such control")?;
        let new = old.edited(edit)?;
        // What each frame of the lead stood at, and stands at now.
        let turn = |at: f32, was: f32, now: f32| match control.attribute() {
            Attribute::Volume | Attribute::SendLevel(_) if was == now => at,
            Attribute::Volume | Attribute::SendLevel(_) if now == 0. => 0.,
            Attribute::Volume | Attribute::SendLevel(_) => {
                (at.max(FLOOR) * (now / was.max(FLOOR))).min(MAX_GAIN)
            }
            _ => (at + now - was).clamp(-1., 1.),
        };
        let mut done = vec![(track, new)];
        for &i in others.iter().filter(|&&i| i != track) {
            let Some(own) = self.tracks.get(i).and_then(|t| Own::of(t, control)) else {
                continue;
            };
            let edit = match *edit {
                PointEdit::Add { frame, at } => PointEdit::Add {
                    frame,
                    at: at.map(|at| turn(own.at(frame), old.at(frame), at)),
                },
                PointEdit::Move { from, .. } | PointEdit::Remove { frame: from }
                    if !own.has(from) =>
                {
                    continue;
                }
                PointEdit::Move { from, to, at } => PointEdit::Move {
                    from,
                    to,
                    at: turn(own.at(from), old.at(from), at),
                },
                ref same => same.clone(),
            };
            done.push((i, own.edited(&edit)?));
        }
        for (i, own) in done {
            own.put(&mut self.tracks[i], control);
        }
        Ok(())
    }
}
/// A level all the way down still knows how far it is from the others.
const FLOOR: f32 = 1e-7;
/// The points of one control.
enum Own {
    Level(Volume),
    Side(PanSide, Path),
}
impl Own {
    fn of(track: &Track, control: Control) -> Option<Self> {
        let send = |n: u8| track.routing.sends.get(usize::from(n));
        let side = |path: Option<Path>, side: PanSide| {
            let path = path.filter(|p| side.of(p.0).is_some())?;
            Some(Self::Side(side, path))
        };
        match control {
            Control::Volume => Some(Self::Level(track.volume())),
            Control::SendLevel(n) => Some(Self::Level(send(n)?.volume())),
            Control::Left => side(track.path(), PanSide::Left),
            Control::Right => side(track.path(), PanSide::Right),
            Control::SendLeft(n) => side(send(n)?.path(), PanSide::Left),
            Control::SendRight(n) => side(send(n)?.path(), PanSide::Right),
        }
    }
    fn edited(&self, edit: &PointEdit) -> Result<Self> {
        Ok(match self {
            Self::Level(own) => Self::Level(edit_volume(own, edit)?),
            Self::Side(side, own) => Self::Side(*side, edit_pan(own, *side, edit)?),
        })
    }
    fn at(&self, frame: u64) -> f32 {
        match self {
            Self::Level((own, points)) => level_at((*own, points), frame),
            Self::Side(side, (own, points)) => {
                let pan = pan_at(Some(*own), points, frame);
                pan.and_then(|p| side.of(p)).unwrap_or(0.)
            }
        }
    }
    fn has(&self, frame: u64) -> bool {
        match self {
            Self::Level((_, p)) => p.binary_search_by_key(&frame, |p| p.frame).is_ok(),
            Self::Side(_, (_, p)) => p.binary_search_by_key(&frame, |p| p.frame).is_ok(),
        }
    }
    fn put(self, track: &mut Track, control: Control) {
        let send = match control {
            Control::SendLevel(n) | Control::SendLeft(n) | Control::SendRight(n) => {
                track.routing.sends.get_mut(usize::from(n))
            }
            _ => None,
        };
        match (self, send) {
            (Self::Level(own), None) => (track.gain, track.gain_points) = own,
            (Self::Level(own), Some(send)) => (send.gain, send.gain_points) = own,
            (Self::Side(_, (pan, points)), None) => {
                (track.pan, track.pan_points) = (Some(pan), points);
            }
            (Self::Side(_, (pan, points)), Some(send)) => {
                (send.pan, send.pan_points) = (Some(pan), points);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(own: f32, all: &[(u64, f32, bool)]) -> Volume {
        let point = |&(frame, gain, step)| GainPoint { frame, gain, step };
        (own, all.iter().map(point).collect())
    }
    fn at(v: &Volume, frame: u64) -> f32 {
        level_at((v.0, &v.1), frame)
    }
    fn frames(v: &Volume) -> Vec<u64> {
        v.1.iter().map(|p| p.frame).collect()
    }
    fn add(frame: u64, at: Option<f32>) -> PointEdit {
        PointEdit::Add { frame, at }
    }
    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-5, "{a} {b}");
    }

    #[test]
    fn a_new_point_leaves_the_curve_as_it_is() -> Result<()> {
        // Held at first, then a ramp, and nothing moves behind it.
        let old = volume(0.5, &[(100, 1., true), (200, 0., false), (300, 2., false)]);
        for frame in [0, 50, 100, 150, 250, 300, 900] {
            let new = edit_volume(&old, &add(frame, None))?;
            assert!(frames(&new).contains(&frame));
            for f in 0..1_000 {
                close(at(&new, f), at(&old, f));
            }
        }
        // Without any points it stands where the fader is.
        let new = edit_volume(&volume(0.5, &[]), &add(70, None))?;
        assert_eq!(
            (frames(&new), at(&new, 0), at(&new, 99)),
            (vec![70], 0.5, 0.5)
        );
        // At a value of its own.
        let new = edit_volume(&old, &add(250, Some(0.25)))?;
        close(at(&new, 250), 0.25);
        close(at(&new, 200), 0.);
        Ok(())
    }
    #[test]
    fn a_moved_point_stays_between_the_ones_beside_it() -> Result<()> {
        let old = volume(1., &[(100, 1., false), (200, 0.5, false), (300, 1., false)]);
        for (to, lands) in [(150, 150), (0, 101), (100, 101), (900, 299), (299, 299)] {
            let new = edit_volume(
                &old,
                &PointEdit::Move {
                    from: 200,
                    to,
                    at: 0.2,
                },
            )?;
            assert_eq!(frames(&new), [100, lands, 300]);
            assert_eq!(
                (at(&new, lands), at(&new, 100), at(&new, 300)),
                (0.2, 1., 1.)
            );
        }
        let far = PointEdit::Move {
            from: 300,
            to: u64::MAX,
            at: 0.,
        };
        assert_eq!(frames(&edit_volume(&old, &far)?), [100, 200, u64::MAX]);
        let gone = PointEdit::Move {
            from: 201,
            to: 5,
            at: 1.,
        };
        assert_eq!(edit_volume(&old, &gone).unwrap_err().to_string(), GONE);
        for at in [f32::NAN, f32::INFINITY, -0.1, 4.1] {
            assert!(
                edit_volume(
                    &old,
                    &PointEdit::Move {
                        from: 200,
                        to: 200,
                        at
                    }
                )
                .is_err()
            );
            assert!(edit_volume(&old, &add(5, Some(at))).is_err());
        }
        Ok(())
    }
    #[test]
    fn a_level_above_what_points_can_do_moves_the_fader() -> Result<()> {
        let old = volume(0.1, &[(100, 1., false), (200, 2., false)]);
        let new = edit_volume(
            &old,
            &PointEdit::Move {
                from: 200,
                to: 200,
                at: 4.,
            },
        )?;
        assert!(new.1.iter().all(|p| p.gain <= MAX_GAIN));
        close(at(&new, 200), 4.);
        close(at(&new, 100), 0.1);
        // A fader that is all the way down still takes points.
        let new = edit_volume(&volume(0., &[(10, 3., false)]), &add(50, Some(1.)))?;
        assert_eq!((at(&new, 10), at(&new, 50)), (0., 1.));
        Ok(())
    }
    #[test]
    fn the_last_point_leaves_the_control_where_it_was() -> Result<()> {
        let old = volume(0.5, &[(100, 0.5, false), (200, 1., false)]);
        let one = edit_volume(&old, &PointEdit::Remove { frame: 200 })?;
        assert_eq!((frames(&one), at(&one, 999)), (vec![100], 0.25));
        let none = edit_volume(&one, &PointEdit::Remove { frame: 100 })?;
        assert_eq!(none, volume(0.25, &[]));
        assert!(edit_volume(&none, &PointEdit::Remove { frame: 100 }).is_err());
        Ok(())
    }
    #[test]
    fn a_trim_changes_its_range_and_nothing_else() -> Result<()> {
        let old = volume(
            1.,
            &[
                (100, 1., false),
                (200, 0., true),
                (300, 0.5, false),
                (400, 1., false),
            ],
        );
        let trim = |range, by, anchors| PointEdit::Trim { range, by, anchors };
        for range in [150..350, 0..250, 100..400, 220..240, 500..600] {
            let new = edit_volume(&old, &trim(range.clone(), 0.5, true))?;
            for f in 0..1_000 {
                let by = if range.contains(&f) { 0.5 } else { 1. };
                close(at(&new, f), at(&old, f) * by);
            }
        }
        // Without them only the points in it move.
        let new = edit_volume(&old, &trim(250..350, 0.5, false))?;
        assert_eq!((frames(&new), at(&new, 300)), (frames(&old), 0.25));
        // It ends at the loudest a control can be.
        let new = edit_volume(&old, &trim(0..1_000, 100., true))?;
        assert_eq!(at(&new, 400), MAX_GAIN);
        for (range, by) in [(5..5, 1.), (5..9, f32::NAN), (5..9, -1.)] {
            assert!(edit_volume(&old, &trim(range, by, true)).is_err());
        }
        Ok(())
    }
    #[test]
    fn one_side_of_a_pan_moves_and_the_other_stays() -> Result<()> {
        let own = Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        };
        let side =
            |p: &Path, side: PanSide, f| side.of(pan_at(Some(p.0), &p.1, f).unwrap()).unwrap();
        let (left, right) = (PanSide::Left, PanSide::Right);
        let mut path = (own, Default::default());
        for (frame, at) in [(100, -1.), (200, 0.), (300, 0.5)] {
            path = edit_pan(&path, left, &add(frame, Some(at)))?;
        }
        assert_eq!(
            path.1.iter().map(|p| p.frame).collect::<Vec<_>>(),
            [100, 200, 300]
        );
        // No point stays behind where it was.
        path = edit_pan(
            &path,
            left,
            &PointEdit::Move {
                from: 200,
                to: 250,
                at: 0.2,
            },
        )?;
        assert_eq!(
            path.1.iter().map(|p| p.frame).collect::<Vec<_>>(),
            [100, 250, 300]
        );
        assert!((0..400).all(|f| side(&path, right, f) == 1.));
        // The other side needs its own one, and keeps it.
        path = edit_pan(
            &path,
            right,
            &PointEdit::Move {
                from: 250,
                to: 250,
                at: 0.,
            },
        )?;
        let before = path.clone();
        path = edit_pan(
            &path,
            left,
            &PointEdit::Move {
                from: 250,
                to: 150,
                at: -0.5,
            },
        )?;
        for f in 0..400 {
            close(side(&path, right, f), side(&before, right, f));
        }
        assert_eq!(side(&path, left, 150), -0.5);
        let trim = PointEdit::Trim {
            range: 100..300,
            by: 5.,
            anchors: true,
        };
        let new = edit_pan(&path, left, &trim)?;
        assert_eq!(
            (side(&new, left, 200), side(&new, left, 300)),
            (1., side(&path, left, 300))
        );
        assert!(edit_pan(&path, left, &add(5, Some(1.5))).is_err());
        // Down to none of them.
        let one = edit_pan(&(own, Default::default()), right, &add(70, Some(0.25)))?;
        let none = edit_pan(&one, right, &PointEdit::Remove { frame: 70 })?;
        assert_eq!(
            none,
            (
                Pan {
                    right: Some(0.25),
                    ..own
                },
                Default::default()
            )
        );
        // A mono strip has one side.
        let mono = (Pan { right: None, ..own }, Default::default());
        assert!(edit_pan(&mono, right, &add(5, None)).is_err());
        assert_eq!(edit_pan(&mono, left, &add(5, None))?.1.len(), 1);
        Ok(())
    }
}
