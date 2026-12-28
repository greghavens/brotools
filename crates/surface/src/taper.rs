//! Fader travel to decibels, from positions measured on Pro Tools with a D-Command.
//! Source: Legacy-Controller-Bridge, docs/protocol-dcommand.md, capture S7.

const POINTS: [(f32, f32); 10] = [
    (4., -127.),
    (63., -71.4),
    (126., -45.2),
    (237., -25.4),
    (383., -15.7),
    (700., -2.9),
    (772., 0.),
    (895., 5.7),
    (960., 8.9),
    (1023., 12.),
];

fn line(x: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    a.1 + (x - a.0) / (b.0 - a.0) * (b.1 - a.1)
}

/// Bottom of travel is silence.
pub fn to_db(position: f32) -> f32 {
    let x = position.clamp(0., 1.) * 1023.;
    if x.is_nan() || x < POINTS[0].0 {
        return f32::NEG_INFINITY;
    }
    let i = POINTS[1..9].iter().take_while(|p| p.0 < x).count();
    line(x, POINTS[i], POINTS[i + 1])
}

pub fn from_db(db: f32) -> f32 {
    if db.is_nan() || db < POINTS[0].1 {
        return 0.;
    }
    let i = POINTS[1..9].iter().take_while(|p| p.1 < db).count();
    let (a, b) = (POINTS[i], POINTS[i + 1]);
    (line(db, (a.1, a.0), (b.1, b.0)) / 1023.).clamp(0., 1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_positions_round_trip() {
        for (x, db) in POINTS {
            assert!((to_db(x / 1023.) - db).abs() < 0.01);
            assert!((from_db(db) * 1023. - x).abs() < 0.01);
        }
        assert_eq!(to_db(0.), f32::NEG_INFINITY);
        assert_eq!(from_db(f32::NEG_INFINITY), 0.);
        assert_eq!(from_db(f32::NAN), 0.);
        assert_eq!(from_db(40.), 1.);
    }
}
