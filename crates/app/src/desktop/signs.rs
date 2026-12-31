//! The signs of notation, painted from plain lines and shapes. Places are in spaces
//! between two lines of a staff, with y upwards.
use super::*;
use brotools_engine::notation::Clef;
use egui::{Color32, Painter, Pos2, Shape, Stroke, epaint::PathShape};

/// Where a sign stands, how large a space is, and its color.
#[derive(Clone, Copy)]
pub(super) struct Pen<'a> {
    pub p: &'a Painter,
    pub at: Pos2,
    pub space: f32,
    pub ink: Color32,
}
impl Pen<'_> {
    pub fn to(self, at: Pos2) -> Self {
        Self { at, ..self }
    }
    fn spot(&self, (x, y): (f32, f32)) -> Pos2 {
        self.at + vec2(x, -y) * self.space
    }
    pub fn line(&self, from: (f32, f32), to: (f32, f32), wide: f32) {
        let stroke = Stroke::new(wide * self.space, self.ink);
        self.p
            .line_segment([self.spot(from), self.spot(to)], stroke);
    }
    /// A convex shape.
    pub fn fill(&self, points: &[(f32, f32)]) {
        let points = points.iter().map(|p| self.spot(*p)).collect();
        let shape = PathShape::convex_polygon(points, self.ink, Stroke::NONE);
        self.p.add(shape);
    }
    /// A smooth line through all of these.
    fn curve(&self, all: &[(f32, f32)], wide: f32) {
        let at = |n: usize| all[n.min(all.len() - 1)];
        let mut out = Vec::new();
        for n in 0..all.len() - 1 {
            let (a, b, c, d) = (at(n.saturating_sub(1)), at(n), at(n + 1), at(n + 2));
            for step in 0..8 {
                let t = step as f32 / 8.;
                let one = |a: f32, b: f32, c: f32, d: f32| {
                    let (m, k) = ((c - a) / 2., (d - b) / 2.);
                    let bend = 3. * (c - b) - 2. * m - k;
                    b + t * (m + t * (bend + t * (2. * (b - c) + m + k)))
                };
                out.push(self.spot((one(a.0, b.0, c.0, d.0), one(a.1, b.1, c.1, d.1))));
            }
        }
        out.push(self.spot(at(all.len())));
        let stroke = Stroke::new(wide * self.space, self.ink);
        self.p.add(Shape::line(out, stroke));
    }
    fn oval(&self, (x, y): (f32, f32), (wide, high): (f32, f32), turn: f32) {
        let (sin, cos) = turn.sin_cos();
        let points = (0..20).map(|n| {
            let (b, a) = (n as f32 * std::f32::consts::TAU / 20.).sin_cos();
            let (a, b) = (a * wide, b * high);
            (x + a * cos - b * sin, y + a * sin + b * cos)
        });
        self.fill(&points.collect::<Vec<_>>());
    }
    pub fn dot(&self, at: (f32, f32), size: f32) {
        self.p
            .circle_filled(self.spot(at), size * self.space, self.ink);
    }
    /// The head of a note of this value. It begins at the pen.
    pub fn head(&self, base: u8, paper: Color32) {
        let hole = Self {
            ink: paper,
            ..*self
        };
        match base {
            1 => {
                self.oval((HEAD_WIDE / 2. + 0.1, 0.), (0.78, 0.5), 0.);
                hole.oval((HEAD_WIDE / 2. + 0.1, 0.), (0.3, 0.4), 0.5);
            }
            2 => {
                self.oval((HEAD_WIDE / 2., 0.), (0.65, 0.46), 0.4);
                hole.oval((HEAD_WIDE / 2., 0.), (0.56, 0.23), 0.55);
            }
            _ => self.oval((HEAD_WIDE / 2., 0.), (0.65, 0.46), 0.4),
        }
    }
    /// The flags at the end of a stem, which is where the pen is.
    pub fn flags(&self, base: u8, up: bool) {
        let way = if up { -1. } else { 1. };
        for n in 0..beams(base) {
            let y = n as f32 * 0.8 * way;
            let all = [(0., 0.), (0.25, 0.7), (0.95, 1.4), (0.75, 2.5)];
            self.curve(&all.map(|(x, off)| (x, y + off * way)), 0.2);
        }
    }
    /// A rest of this value. The pen is on the middle line.
    pub fn rest(&self, base: u8) {
        let block =
            |low: f32, high: f32| self.fill(&[(0., low), (1.2, low), (1.2, high), (0., high)]);
        match base {
            1 => block(0.5, 1.),
            2 => block(0., 0.5),
            4 => {
                let all = [(0.25, 1.5), (0.85, 0.6), (0.3, 0.05), (0.85, -0.7)];
                self.p.add(Shape::line(
                    all.map(|p| self.spot(p)).to_vec(),
                    Stroke::new(0.3 * self.space, self.ink),
                ));
                self.curve(
                    &[(0.85, -0.7), (0.2, -0.6), (0.2, -1.05), (0.55, -1.45)],
                    0.2,
                );
            }
            _ => {
                let count = beams(base);
                let top = 0.5 + (count - 1) as f32 / 2.;
                self.line(
                    (1., top + 0.15),
                    (0.5, top - 1.6 - (count - 1) as f32 * 0.7),
                    0.14,
                );
                for n in 0..count {
                    let y = top - n as f32;
                    let x = -0.25 * n as f32;
                    self.dot((0.2 + x, y), 0.24);
                    self.curve(
                        &[(0.2 + x, y - 0.1), (0.6 + x, y - 0.15), (1. + x, y + 0.1)],
                        0.12,
                    );
                }
            }
        }
    }
    /// A sharp, a flat or a natural, which begins at the pen.
    pub fn sign(&self, alter: i32) {
        match alter {
            1 => {
                for x in [0.3, 0.65] {
                    self.line((x, -1.35), (x, 1.35), 0.1);
                }
                for y in [-0.45, 0.45] {
                    self.line((0.02, y - 0.12), (0.93, y + 0.12), 0.24);
                }
            }
            -1 => {
                self.line((0.15, -0.6), (0.15, 1.7), 0.12);
                self.curve(
                    &[(0.15, 0.3), (0.55, 0.45), (0.75, 0.15), (0.15, -0.6)],
                    0.17,
                );
            }
            _ => {
                self.line((0.15, -0.6), (0.15, 1.4), 0.1);
                self.line((0.65, -1.4), (0.65, 0.6), 0.1);
                for y in [-0.45, 0.45] {
                    self.line((0.1, y - 0.1), (0.7, y + 0.1), 0.22);
                }
            }
        }
    }
    /// The pen is at the left end of the lowest line.
    pub fn clef(&self, clef: Clef) {
        match clef {
            Clef::Grand | Clef::Treble => {
                let own = self.to(self.spot((1.3, 1.)));
                let loops = [
                    (0.3, -0.45),
                    (-0.35, -0.3),
                    (-0.35, 0.4),
                    (0.25, 0.7),
                    (0.95, 0.2),
                    (0.75, -0.7),
                    (0., -1.),
                    (-0.95, -0.55),
                    (-1.1, 0.4),
                    (-0.5, 1.5),
                    (0.3, 2.4),
                    (0.6, 3.4),
                    (0.35, 4.1),
                    (0., 3.7),
                    (-0.1, 2.8),
                    (0.2, 0.5),
                    (0.5, -1.7),
                    (0.25, -2.5),
                    (-0.35, -2.4),
                ];
                own.curve(&loops, 0.2);
                own.dot((-0.4, -2.1), 0.3);
            }
            Clef::Bass => {
                let own = self.to(self.spot((0.5, 3.)));
                own.dot((0.05, 0.), 0.3);
                let arc = [
                    (-0.15, 0.1),
                    (0.1, 0.8),
                    (0.85, 0.95),
                    (1.45, 0.3),
                    (1.3, -0.9),
                    (0.6, -1.8),
                    (-0.3, -2.4),
                ];
                own.curve(&arc, 0.24);
                own.dot((1.95, 0.5), 0.17);
                own.dot((1.95, -0.5), 0.17);
            }
            Clef::Alto | Clef::Tenor => {
                let middle = if clef == Clef::Alto { 2. } else { 3. };
                let own = self.to(self.spot((0.1, middle)));
                own.line((0.15, -2.), (0.15, 2.), 0.35);
                own.line((0.55, -2.), (0.55, 2.), 0.1);
                for way in [1., -1.] {
                    let arc = [
                        (0.6, 0.),
                        (1., 0.35),
                        (1.7, 0.6),
                        (2.1, 1.2),
                        (1.6, 1.95),
                        (0.95, 1.6),
                    ];
                    own.curve(&arc.map(|(x, y)| (x, y * way)), 0.24);
                }
            }
        }
    }
    /// A bow from the pen to another place, bent up or down.
    pub fn tie(&self, to: Pos2, up: bool) {
        let across = (to.x - self.at.x) / self.space;
        let down = (self.at.y - to.y) / self.space;
        let way = if up { 1. } else { -1. };
        let bend = [(0., 0.), (0.25, 0.45), (0.75, 0.45), (1., 0.)];
        let bow = bend.map(|(x, y)| (x * across, x * down + (y + 0.6) * way));
        self.curve(&bow, 0.14);
    }
}
pub(super) const HEAD_WIDE: f32 = 1.25;
/// How many flags or beams a value has.
pub(super) fn beams(base: u8) -> usize {
    match base {
        64 => 4,
        32 => 3,
        16 => 2,
        8 => 1,
        _ => 0,
    }
}
