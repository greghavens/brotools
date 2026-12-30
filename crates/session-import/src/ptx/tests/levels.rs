//! What an entry in the list of clip gain says.
use super::super::{container::Cursor, levels::entry};
use brotools_engine::GainPoint;

/// Written down apart from the code.
pub(super) fn raw(first: u64, points: &[(u32, f32)]) -> Vec<u8> {
    let n = points.len();
    let mut row = vec![1, 0x46, 1, 0];
    row.extend((14 + 8 * n as u32).to_le_bytes());
    row.extend([0, 0]);
    row.extend((n as u32).to_le_bytes());
    row.extend([4, 0]);
    row.extend((n as u16 - 1).to_le_bytes());
    row.extend(first.to_le_bytes());
    row.extend(points[0].1.to_le_bytes());
    for (at, db) in &points[1..] {
        row.extend(at.to_le_bytes());
        row.extend(db.to_le_bytes());
    }
    row
}
fn heard(row: &[u8]) -> (f32, Vec<GainPoint>) {
    let (gain, line) = entry(&mut Cursor::new(row))
        .unwrap()
        .heard(1 << 20)
        .unwrap();
    (gain, line.to_vec())
}
/// Decibels of a line at a place, the way the engine plays it.
fn at(line: &[GainPoint], frame: u64) -> f64 {
    let after = line.partition_point(|p| p.frame <= frame);
    let level = match (after.checked_sub(1).map(|n| line[n]), line.get(after)) {
        (Some(a), Some(b)) => {
            let part = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
            f64::from(a.gain) + f64::from(b.gain - a.gain) * part
        }
        (Some(p), None) => p.gain.into(),
        (None, Some(p)) => p.gain.into(),
        (None, None) => 1.,
    };
    20. * level.log10()
}

#[test]
fn one_gain_is_no_line() {
    let same = [(0, 6.), (900, 6.)];
    for points in [&same[..1], &same] {
        let (gain, line) = heard(&raw(5_000, points));
        assert!((gain - 1.995_262_3).abs() < 1e-6);
        assert_eq!(line, []);
    }
    assert_eq!(heard(&raw(0, &[(0, 0.)])).0, 1.);
}
#[test]
fn a_ramp_is_straight_in_decibels() {
    let points = [
        (0, 0.),
        (1, -11.3),
        (4_000, -11.3),
        (6_650, 3.),
        (9_000, -90.),
    ];
    let (gain, line) = heard(&raw(70_000, &points));
    assert_eq!(gain, 1.);
    assert!(line.windows(2).all(|w| w[0].frame < w[1].frame));
    for frame in 69_000..80_000u64 {
        let n = points.partition_point(|p| 70_000 + u64::from(p.0) <= frame);
        let want = match (n.checked_sub(1), points.get(n)) {
            (Some(a), Some(b)) => {
                let a = points[a];
                let part = (frame - 70_000 - u64::from(a.0)) as f64 / f64::from(b.0 - a.0);
                f64::from(a.1) + f64::from(b.1 - a.1) * part
            }
            (Some(a), None) => points[a].1.into(),
            _ => points[0].1.into(),
        };
        assert!((at(&line, frame) - want).abs() < 0.05, "{frame}");
    }
}
#[test]
fn two_values_at_one_place_are_a_jump() {
    let (_, line) = heard(&raw(10, &[(0, 0.), (5, 0.), (5, 6.), (9, 6.)]));
    assert!(at(&line, 14).abs() > -1e-6 && (at(&line, 15) - 6.).abs() < 1e-3);
    assert!(line.windows(2).all(|w| w[0].frame < w[1].frame));
}
#[test]
fn unknown_forms_are_refused() {
    let good = raw(10, &[(0, 0.), (5, 1.)]);
    let refused = |row: &[u8]| entry(&mut Cursor::new(row)).is_err();
    assert!(!refused(&good));
    // Each byte of the head has one form, the high half of the count included.
    for n in 0..18 {
        let mut row = good.clone();
        row[n] ^= 1;
        assert!(refused(&row), "{n}");
    }
    assert!(refused(&good[..good.len() - 1]));
    assert!(refused(&raw(0, &[(0, 0.), (5, 1.), (4, 1.)])));
    for db in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -101., 36.1] {
        assert!(refused(&raw(0, &[(0, db)])));
    }
    assert!(refused(&raw(u64::MAX, &[(0, 0.), (5, 1.)])));
}
#[test]
fn lines_take_no_more_points_than_are_left() {
    let level = |row: &[u8]| entry(&mut Cursor::new(row)).unwrap();
    // Ten steps up, and one point ahead of them.
    let ramp = level(&raw(0, &[(0, 0.), (1_000, 10.)]));
    let takes = ramp.heard(100).unwrap().1.len();
    assert!(ramp.heard(takes).is_some() && ramp.heard(takes - 1).is_none());
    let steps = level(&raw(0, &[(0, 0.), (1, 6.), (2, 0.), (3, 6.)]));
    assert!(steps.heard(4).is_some() && steps.heard(3).is_none());
    // A jump at the very start is one point.
    let jump = level(&raw(0, &[(0, 0.), (0, 6.)]));
    assert!(jump.heard(1).is_some() && jump.heard(0).is_none());
    // One gain takes none.
    assert!(level(&raw(0, &[(0, 6.)])).heard(0).is_some());
}
