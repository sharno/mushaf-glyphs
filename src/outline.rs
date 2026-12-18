//! Vector outlines in font units, as TrueType stores them: closed contours of
//! lines and quadratic Béziers, filled with the nonzero rule.

use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y
    }
    pub fn cross(self, o: Self) -> f32 {
        self.x * o.y - self.y * o.x
    }
    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn perp(self) -> Self {
        Self::new(-self.y, self.x)
    }
    pub fn unit(self) -> Option<Self> {
        let l = self.len();
        (l > 1e-9).then(|| self * (1. / l))
    }
}
impl Add for Pt {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Pt {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for Pt {
    type Output = Self;
    fn mul(self, k: f32) -> Self {
        Self::new(self.x * k, self.y * k)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Seg {
    Line(Pt),
    /// Control point, end point.
    Quad(Pt, Pt),
}
impl Seg {
    pub fn end(self) -> Pt {
        match self {
            Self::Line(p) | Self::Quad(_, p) => p,
        }
    }
    pub fn map(self, f: impl Fn(Pt) -> Pt) -> Self {
        match self {
            Self::Line(p) => Self::Line(f(p)),
            Self::Quad(c, p) => Self::Quad(f(c), f(p)),
        }
    }
    /// Control and end points in drawing order.
    pub fn points(self) -> Vec<Pt> {
        match self {
            Self::Line(p) => vec![p],
            Self::Quad(c, p) => vec![c, p],
        }
    }
    /// Polyline from `a` (excluded) to the end, within `tol` of the curve.
    pub fn flatten(self, a: Pt, tol: f32) -> Vec<Pt> {
        let steps = |dev: f32| ((dev / tol).sqrt().ceil() as usize).max(1);
        match self {
            Self::Line(p) => vec![p],
            Self::Quad(k, p) => {
                let n = steps((a - k * 2. + p).len() / 4.);
                (1..=n).map(|i| { let t = i as f32 / n as f32; a * ((1. - t) * (1. - t)) + k * (2. * t * (1. - t)) + p * (t * t) }).collect()
            }
        }
    }
}

/// A closed contour. The last segment ends at `start`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contour {
    pub start: Pt,
    pub segs: Vec<Seg>,
}
impl Contour {
    pub fn map(&self, f: impl Fn(Pt) -> Pt + Copy) -> Self {
        Self {
            start: f(self.start),
            segs: self.segs.iter().map(|s| s.map(f)).collect(),
        }
    }
    /// Segments with their start point.
    pub fn pieces(&self) -> impl Iterator<Item = (Pt, Seg)> + '_ {
        self.segs.iter().scan(self.start, |from, &s| {
            let a = *from;
            *from = s.end();
            Some((a, s))
        })
    }
    /// Number of stored points: the start, each control point and each end.
    pub fn points(&self) -> usize {
        1 + self
            .segs
            .iter()
            .map(|s| s.points().len())
            .sum::<usize>()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Outline(pub Vec<Contour>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Pt,
    pub max: Pt,
}
impl Bounds {
    pub fn width(self) -> f32 {
        self.max.x - self.min.x
    }
    pub fn height(self) -> f32 {
        self.max.y - self.min.y
    }
    pub fn union(self, o: Self) -> Self {
        Self {
            min: Pt::new(self.min.x.min(o.min.x), self.min.y.min(o.min.y)),
            max: Pt::new(self.max.x.max(o.max.x), self.max.y.max(o.max.y)),
        }
    }
}

impl Outline {
    pub fn map(&self, f: impl Fn(Pt) -> Pt + Copy) -> Self {
        Self(self.0.iter().map(|c| c.map(f)).collect())
    }
    pub fn translate(&self, d: Pt) -> Self {
        self.map(|p| p + d)
    }
    /// Control-point bounds, which contain the curve.
    pub fn bounds(&self) -> Option<Bounds> {
        self.0
            .iter()
            .flat_map(|c| {
                std::iter::once(c.start).chain(c.segs.iter().flat_map(|s| match *s {
                    Seg::Line(p) => [p, p],
                    Seg::Quad(a, p) => [a, p],
                }))
            })
            .map(|p| Bounds { min: p, max: p })
            .reduce(Bounds::union)
    }
    pub fn points(&self) -> usize {
        self.0.iter().map(Contour::points).sum()
    }
    pub fn path(&self, f: impl Fn(Pt) -> Pt) -> Option<tiny_skia::Path> {
        let mut b = tiny_skia::PathBuilder::new();
        for c in &self.0 {
            let s = f(c.start);
            b.move_to(s.x, s.y);
            for seg in &c.segs {
                match *seg {
                    Seg::Line(p) => {
                        let p = f(p);
                        b.line_to(p.x, p.y)
                    }
                    Seg::Quad(a, p) => {
                        let (a, p) = (f(a), f(p));
                        b.quad_to(a.x, a.y, p.x, p.y)
                    }
                }
            }
            b.close();
        }
        b.finish()
    }
}

/// Collects a TrueType glyph into contours, shifted by `dx`.
pub struct Collector {
    pub dx: f32,
    pub contours: Vec<Contour>,
    open: Option<Contour>,
    pub cubic: bool,
}
impl Collector {
    pub fn new() -> Self {
        Self {
            dx: 0.,
            contours: Vec::new(),
            open: None,
            cubic: false,
        }
    }
    fn p(&self, x: f32, y: f32) -> Pt {
        Pt::new(x + self.dx, y)
    }
    fn push(&mut self, s: Seg) {
        if let Some(c) = &mut self.open {
            c.segs.push(s)
        }
    }
}
impl Default for Collector {
    fn default() -> Self {
        Self::new()
    }
}
impl ttf_parser::OutlineBuilder for Collector {
    fn move_to(&mut self, x: f32, y: f32) {
        self.open = Some(Contour {
            start: self.p(x, y),
            segs: Vec::new(),
        })
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.push(Seg::Line(p))
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        let (c, p) = (self.p(a, b), self.p(x, y));
        self.push(Seg::Quad(c, p))
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        self.cubic = true
    }
    fn close(&mut self) {
        if let Some(mut c) = self.open.take() {
            // ttf-parser emits an explicit closing line only when the last
            // point differs from the start; add it so every contour is closed.
            if c.segs.last().map(|s| s.end()) != Some(c.start) {
                c.segs.push(Seg::Line(c.start))
            }
            self.contours.push(c)
        }
    }
}

impl Outline {
    /// Polylines per contour, scaled to display pixels, within `tol` px.
    pub fn flatten(&self, scale: f32, tol: f32) -> Vec<Vec<Pt>> {
        self.0
            .iter()
            .map(|c| {
                std::iter::once(c.start * scale)
                    .chain(c.pieces().flat_map(|(a, seg)| seg.map(|p| p * scale).flatten(a * scale, tol)))
                    .collect()
            })
            .collect()
    }
}

/// What a stored point is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    On,
    /// A quadratic control; between two of them the curve passes their
    /// midpoint, as in TrueType.
    Quad,
}

impl Contour {
    /// Builds a contour from stored points, as a reader does: on-curve
    /// points are explicit, and between two quadratic controls the curve
    /// passes their midpoint (TrueType).
    pub fn from_points(pts: &[(Pt, Kind)]) -> Option<Self> {
        let n = pts.len();
        if n == 0 {
            return None;
        }
        let Some(first) = pts.iter().position(|&(_, k)| k == Kind::On) else {
            let ctrl: Vec<Pt> = pts.iter().map(|p| p.0).collect();
            let start = (ctrl[n - 1] + ctrl[0]) * 0.5;
            return Some(Self { start, segs: quad_run(&ctrl, start) });
        };
        let start = pts[first].0;
        // Rotate so the contour starts on-curve, then split into runs that
        // each end at an on-curve point (the last one at the start).
        let order: Vec<(Pt, Kind)> = (1..=n).map(|k| pts[(first + k) % n]).collect();
        let segs = order
            .split_inclusive(|p| p.1 == Kind::On)
            .flat_map(|run| {
                let (end, ctrl) = run.split_last().expect("split_inclusive yields non-empty runs");
                quad_run(&ctrl.iter().map(|p| p.0).collect::<Vec<_>>(), end.0)
            })
            .collect();
        Some(Self { start, segs })
    }
}

/// Quadratic segments to `b` through controls joined at their midpoints.
pub(crate) fn quad_run(ctrl: &[Pt], b: Pt) -> Vec<Seg> {
    if ctrl.is_empty() {
        return vec![Seg::Line(b)];
    }
    (0..ctrl.len()).map(|i| Seg::Quad(ctrl[i], ctrl.get(i + 1).map_or(b, |&next| (ctrl[i] + next) * 0.5))).collect()
}
